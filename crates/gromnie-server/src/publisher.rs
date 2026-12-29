//! Sends character sheets to a site that publishes them, and reports about the server.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gromnie_server_core::links::check_did;
use gromnie_server_core::sheets::{Owned, Sheets};
use gromnie_server_sheets::{Key, PATH, REPORTS_PATH, Report, Submission};
use gromnie_server_storage::SqliteStore;
use tokio::sync::mpsc;
use tracing::warn;

/// How many sheets can wait. If the site is slower than that, the rest is lost until those
/// characters hand out their next one.
const MAX_WAITING: usize = 1_000;
/// The site asks the player's provider before it answers.
const PATIENCE: Duration = Duration::from_secs(60);

/// How often the server reports.
const REPORT_INTERVAL: Duration = Duration::from_secs(15 * 60);

/// What talks to a site.
pub fn client(patience: Duration) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(patience)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|err| format!("couldn't get ready to talk to a site: {err}"))
}

pub fn read_key(path: &Path) -> Result<Key, String> {
    let secret = std::fs::read_to_string(path);
    let secret = secret.map_err(|err| format!("couldn't read {}: {err}", path.display()))?;
    Key::from_secret(&secret)
}

/// Where this sends things, and as whom.
#[derive(Clone)]
pub struct Site {
    http: reqwest::Client,
    url: reqwest::Url,
    /// The DID that the site has for this server.
    server: String,
    key: Arc<Key>,
}

impl Site {
    pub fn new(url: &str, server: String, key: Key) -> Result<Self, String> {
        check_did(&server)?;
        let parsed = reqwest::Url::parse(url.trim_end_matches('/'));
        let url = parsed.map_err(|err| format!("{url:?} is no URL: {err}"))?;
        Ok(Self {
            http: client(PATIENCE)?,
            url,
            server,
            key: Arc::new(key),
        })
    }

    /// Returns what takes the sheets. They're sent one after the other, so that an older one
    /// can't overtake a newer one.
    pub fn sheets(&self) -> Sheets {
        let (tx, mut rx) = mpsc::channel::<Owned>(MAX_WAITING);
        let site = self.clone();
        tokio::spawn(async move {
            let mut last = 0;
            while let Some(owned) = rx.recv().await {
                // The site only takes newer ones, so two can't have the same time.
                last = now_secs().max(last + 1);
                let id = owned.sheet.character_id;
                if let Err(err) = site.send_sheet(last, owned).await {
                    warn!("couldn't send the sheet of character {id}: {err}");
                }
            }
        });
        Arc::new(move |owned| {
            if tx.try_send(owned).is_err() {
                warn!("too many character sheets are waiting, so one is lost");
            }
        })
    }

    async fn send_sheet(&self, snapshot: u64, Owned { did, sheet }: Owned) -> Result<(), String> {
        let submission = Submission::sign(sheet, &did, &self.server, snapshot, &self.key);
        let submission = submission.map_err(|err| err.to_string())?;
        self.send(PATH, &serde_json::json!(submission)).await
    }

    /// Report now and then. Only say how many accounts there are with `count_accounts`.
    pub fn report(&self, store: Arc<SqliteStore>, count_accounts: bool) {
        let site = self.clone();
        tokio::spawn(async move {
            let mut times = tokio::time::interval(REPORT_INTERVAL);
            loop {
                times.tick().await;
                if let Err(err) = site.send_report(&store, count_accounts).await {
                    warn!("couldn't send a report: {err}");
                }
            }
        });
    }

    async fn send_report(&self, store: &SqliteStore, count_accounts: bool) -> Result<(), String> {
        let summary = store.summary().map_err(|err| err.to_string())?;
        let report = Report {
            since: summary.since,
            accounts: count_accounts.then_some(summary.accounts),
            snapshot: now_secs(),
        };
        let signed = report.sign(&self.server, &self.key);
        let signed = signed.map_err(|err| err.to_string())?;
        self.send(REPORTS_PATH, &signed).await
    }

    async fn send(&self, path: &str, body: &serde_json::Value) -> Result<(), String> {
        let url = format!("{}{path}", self.url.as_str().trim_end_matches('/'));
        let answer = self.http.post(url).json(body).send().await;
        let answer = answer.map_err(|err| err.to_string())?;
        if answer.status().is_success() {
            Ok(())
        } else {
            Err(format!("the site said {}", answer.status()))
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_secs()
}
