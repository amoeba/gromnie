//! Sends character sheets to a site that publishes them.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gromnie_server_core::links::check_did;
use gromnie_server_core::sheets::{Owned, Sheets};
use gromnie_server_sheets::{Key, PATH, Submission};
use tokio::sync::mpsc;
use tracing::warn;

/// How many sheets can wait. If the site is slower than that, the rest is lost until those
/// characters hand out their next one.
const MAX_WAITING: usize = 1_000;
/// The site asks the player's provider before it answers.
const PATIENCE: Duration = Duration::from_secs(60);

/// Returns what takes the sheets. They're sent one after the other, so that an older one can't
/// overtake a newer one.
pub fn start(site: &str, server: String, key: &Path) -> Result<Sheets, String> {
    check_did(&server)?;
    let secret = std::fs::read_to_string(key)
        .map_err(|err| format!("couldn't read {}: {err}", key.display()))?;
    let key = Key::from_secret(&secret)?;
    let url = format!("{}{PATH}", site.trim_end_matches('/'));
    let url = reqwest::Url::parse(&url).map_err(|err| format!("{site:?} is no URL: {err}"))?;
    let http = reqwest::Client::builder()
        .timeout(PATIENCE)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|err| format!("couldn't get ready to send sheets: {err}"))?;

    let (tx, mut rx) = mpsc::channel::<Owned>(MAX_WAITING);
    tokio::spawn(async move {
        let mut last = 0;
        while let Some(owned) = rx.recv().await {
            // The site only takes newer ones, so two can't have the same time.
            last = now_secs().max(last + 1);
            let id = owned.sheet.character_id;
            if let Err(err) = send(&http, &url, &server, &key, last, owned).await {
                warn!("couldn't send the sheet of character {id}: {err}");
            }
        }
    });
    Ok(Arc::new(move |owned| {
        if tx.try_send(owned).is_err() {
            warn!("too many character sheets are waiting, so one is lost");
        }
    }))
}

fn now_secs() -> u64 {
    SystemTime::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_secs()
}

async fn send(
    http: &reqwest::Client,
    url: &reqwest::Url,
    server: &str,
    key: &Key,
    snapshot: u64,
    Owned { did, sheet }: Owned,
) -> Result<(), String> {
    let submission = Submission::sign(sheet, &did, server, snapshot, key);
    let submission = submission.map_err(|err| err.to_string())?;
    let answer = http.post(url.clone()).json(&submission).send();
    let answer = answer.await.map_err(|err| err.to_string())?;
    if answer.status().is_success() {
        Ok(())
    } else {
        Err(format!("the site said {}", answer.status()))
    }
}
