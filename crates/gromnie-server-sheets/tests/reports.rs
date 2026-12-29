use gromnie_server_sheets::{CheckError, Key, Report, Submission};
use serde_json::{Value, json};

const SERVER: &str = "did:web:site.example.org:servers:play.example.org";

fn report() -> Report {
    Report {
        since: 5,
        accounts: Some(3),
        snapshot: 7,
    }
}

#[tokio::test]
async fn a_signed_report_checks_out() {
    let key = Key::generate().unwrap();
    let public = key.public().unwrap();
    let uncounted = Report {
        accounts: None,
        ..report()
    };
    for report in [report(), uncounted] {
        let signed = report.sign(SERVER, &key).unwrap();
        assert_eq!(
            Report::check(&signed, SERVER, &public).await.unwrap(),
            report
        );
        assert_eq!(signed.get("accounts").is_some(), report.accounts.is_some());
    }
}

#[tokio::test]
async fn whatever_was_changed_is_refused() {
    let changes: [fn(&mut Value); 6] = [
        |it| it["since"] = json!(6),
        |it| it["accounts"] = json!(4),
        |it| it["snapshot"] = json!(8),
        |it| it["more"] = json!(1),
        |it| it["server"] = json!("did:web:other"),
        |it| it["signatures"] = json!([]),
    ];
    let key = Key::generate().unwrap();
    let public = key.public().unwrap();
    for (index, change) in changes.iter().enumerate() {
        let mut signed = report().sign(SERVER, &key).unwrap();
        change(&mut signed);
        let checked = Report::check(&signed, SERVER, &public).await;
        assert!(checked.is_err(), "{index}: {checked:?}");
    }
    let other = Key::generate().unwrap().public().unwrap();
    let signed = report().sign(SERVER, &key).unwrap();
    let checked = Report::check(&signed, SERVER, &other).await;
    assert!(matches!(checked, Err(CheckError::BadSignature(_))));
}

/// Both are signed with the same key.
#[tokio::test]
async fn a_report_is_no_sheet() {
    let key = Key::generate().unwrap();
    let public = key.public().unwrap();
    let submission = Submission {
        did: SERVER.into(),
        record: report().sign(SERVER, &key).unwrap(),
    };
    let checked = submission.check(SERVER, &public).await;
    assert!(matches!(checked, Err(CheckError::UnknownFormat)));
}
