//! Finds the characters that a player published, and checks who signed them.
//! It only knows the player's handle, as an armory site would.
//!
//! Usage: `check HANDLE`

use std::sync::Arc;

use anyhow::{Context, Result};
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

#[tokio::main]
async fn main() -> Result<()> {
    let handle = std::env::args().nth(1).context("usage: check HANDLE")?;
    let http = http_client()?;
    let identities = identities(&http);
    let player = identities.resolve_verified(&handle).await?;
    let pds = (*player.pds_endpoints_validated().first().context("no PDS")?).to_owned();
    let keys = IdentityDocumentKeyResolver::new(Arc::new(identities));

    let params = ListRecordsParams::default();
    let list = list_records::<Value>(
        &http,
        &Auth::None,
        &pds,
        player.id.clone(),
        COLLECTION.to_owned(),
        params,
    )
    .await?;
    println!("{handle} has {} character(s)", list.records.len());
    for record in list.records {
        let rkey = record.uri.rsplit('/').next().unwrap_or_default();
        match check(&record.value, &player.id, rkey, &keys).await {
            Ok(checked) => println!("VALID, signed by {}: {:?}", checked.server, checked.profile),
            Err(error) => println!("REFUSED: {:#}: {}", anyhow::Error::from(error), record.uri),
        }
    }
    Ok(())
}
