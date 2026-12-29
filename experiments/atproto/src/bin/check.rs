//! Finds the characters that a player published, and checks who signed them.
//! It only knows the player's handle, as an armory site would.
//!
//! Usage: `check HANDLE`

use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use atproto_client::{
    client::Auth,
    com::atproto::repo::{ListRecordsParams, list_records},
};
use atproto_identity::key::IdentityDocumentKeyResolver;
use gromnie_atproto_experiment::{
    profile::{COLLECTION, check},
    server::{http_client, identities},
};
use serde_json::Value;

const MAX_PAGES: u32 = 100;

#[tokio::main]
async fn main() -> Result<()> {
    let handle = std::env::args().nth(1).context("usage: check HANDLE")?;
    let http = http_client()?;
    let identities = identities(&http);
    let player = identities.resolve_verified(&handle).await?;
    let pds = (*player.pds_endpoints_validated().first().context("no PDS")?).to_owned();
    let keys = IdentityDocumentKeyResolver::new(Arc::new(identities));

    let mut records = Vec::new();
    let mut params = ListRecordsParams::default();
    // The PDS could go on forever.
    for page in 0.. {
        ensure!(page < MAX_PAGES, "{handle} has too many records");
        let list = list_records::<Value>(
            &http,
            &Auth::None,
            &pds,
            player.id.clone(),
            COLLECTION.to_owned(),
            params,
        )
        .await?;
        records.extend(list.records);
        if list.cursor.is_none() {
            break;
        }
        params = ListRecordsParams {
            cursor: list.cursor,
            ..Default::default()
        };
    }

    println!("{handle} has {} character(s)", records.len());
    for record in records {
        let rkey = record.uri.rsplit('/').next().unwrap_or_default();
        match check(&record.value, &player.id, rkey, &keys).await {
            Ok(checked) => println!(
                "VALID, signed by {:?}: {:?}",
                checked.server, checked.profile
            ),
            Err(error) => {
                // One line, whatever the record or a library put in there.
                let error = format!("{:#}", anyhow::Error::from(error));
                println!("REFUSED: {}: {:?}", error.escape_debug(), record.uri);
            }
        }
    }
    Ok(())
}
