//! Lists the server of anyone who asks for it. gromnie-server has no command
//! for that yet.

use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use gromnie_server_sheets::Registration;
use serde_json::{Value, json};

use crate::{
    Shared, broken,
    oauth::SignIn,
    reach, refuse,
    servers::{Refused, check},
    sessions::now,
};

/// How many servers can be asked at once if they're at their addresses.
pub const MAX_CHALLENGES: usize = 16;
/// How far the clock of a server can be off, in seconds.
const MAX_AGE: u64 = 5 * 60;

/// Take a registration. The answer has the server's DID, and the public key of the tickets
/// that players log in with there.
pub async fn register<S: SignIn>(State(app): Shared<S>, Json(signed): Json<Value>) -> Response {
    let (registration, key) = match Registration::check(&signed).await {
        Ok(checked) => checked,
        Err(err) => return refuse(StatusCode::FORBIDDEN, &err.to_string()),
    };
    if registration.site != format!("https://{}", app.host) {
        return refuse(StatusCode::FORBIDDEN, "that's for another site");
    }
    let now = now().unwrap_or_default().unsigned_abs();
    if registration.snapshot.abs_diff(now) > MAX_AGE {
        return refuse(
            StatusCode::BAD_REQUEST,
            "the clock of your computer is wrong",
        );
    }
    let done = async {
        let registration = check(registration)?;
        let needs_challenge = app.servers.needs_challenge(&registration, &key)?;
        if needs_challenge {
            let Ok(_place) = app.challenges.try_acquire() else {
                return Err(Refused::Because("this site is busy, try again soon".into()));
            };
            let (host, port) = (&registration.host, registration.port);
            let reached = reach::challenge(host, port, &key, app.allow_private).await;
            reached.map_err(Refused::Because)?;
        }
        app.servers.save(&registration, &key, needs_challenge)
    };
    match done.await {
        Ok(server) => Json(json!({
            "did": server.did(&app.host),
            "ticket_key": app.ticket_key.public(),
            "page": format!("https://{}/servers/{}", app.host, server.id),
        }))
        .into_response(),
        Err(Refused::Because(why)) => refuse(StatusCode::CONFLICT, &why),
        Err(Refused::Broken(err)) => broken("register a server", &err),
    }
}
