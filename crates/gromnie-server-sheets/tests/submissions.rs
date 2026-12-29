use gromnie_server_core::sheets::{Sheet, Value};
use gromnie_server_sheets::{CheckError, Key, PublicKey, Submission, record_key};
use serde_json::json;

const PLAYER: &str = "did:plc:cmmrmkuarp5krum2ykk2q5j6";
const SERVER: &str = "did:web:site.example.org:servers:play.example.org";

fn sheet() -> Sheet {
    Sheet {
        character_id: 1342177281,
        name: "Drudge Tester".into(),
        level: 42,
        heritage: "Aluvian".into(),
        gender: "Female".into(),
        title: None,
        attributes: vec![Value {
            name: "Strength".into(),
            value: 100,
        }],
        vitals: vec![],
        skills: vec![],
    }
}

fn signed() -> (Submission, Key) {
    let key = Key::generate().unwrap();
    let submission = Submission::sign(sheet(), PLAYER, SERVER, 7, &key).unwrap();
    (submission, key)
}

#[tokio::test]
async fn a_signed_sheet_checks_out() {
    let (it, key) = signed();
    let checked = it.check(SERVER, &key.public().unwrap()).await.unwrap();
    assert_eq!(checked.sheet, sheet());
    assert_eq!(checked.snapshot, 7);
    assert_eq!(checked.rkey, record_key(SERVER, 1342177281));
    // Hosts limit what a record key can be.
    let allowed = |c: char| c.is_ascii_alphanumeric() || ".-_:~".contains(c);
    assert!(checked.rkey.len() <= 512 && checked.rkey.chars().all(allowed));
}

#[tokio::test]
async fn whatever_was_changed_is_refused() {
    let changes: [fn(&mut Submission); 9] = [
        |it| it.record["level"] = json!(275),
        |it| it.record["snapshot"] = json!(8),
        |it| it.record["attributes"][0]["value"] = json!(290),
        |it| it.record["attributes"][0]["more"] = json!(1),
        |it| it.record["location"] = json!("Holtburg"),
        |it| it.record["version"] = json!(1),
        |it| it.did = "did:plc:hn3zl2nn47n62tzs2bakjbvs".into(),
        |it| it.did = "bob".into(),
        |it| it.record["signatures"] = json!([]),
    ];
    for (index, change) in changes.iter().enumerate() {
        let (mut it, key) = signed();
        change(&mut it);
        let checked = it.check(SERVER, &key.public().unwrap()).await;
        assert!(checked.is_err(), "{index}: {checked:?}");
    }
}

#[tokio::test]
async fn only_the_key_of_the_server_counts() {
    let (it, key) = signed();
    let other = Key::generate().unwrap().public().unwrap();
    let checked = it.check(SERVER, &other).await;
    assert!(matches!(checked, Err(CheckError::BadSignature(_))));
    let checked = it.check("did:web:other", &key.public().unwrap()).await;
    assert!(matches!(checked, Err(CheckError::OtherServer)));
}

#[test]
fn keys_can_be_written_down() {
    let key = Key::generate().unwrap();
    let public = key.public().unwrap().to_string();
    let again = Key::from_secret(&format!("{}\n", key.secret())).unwrap();
    assert_eq!(again.public().unwrap().to_string(), public);
    assert_eq!(PublicKey::parse(&public).unwrap().to_string(), public);
    assert!(Key::from_secret(&format!("did:key:{public}")).is_err());
    assert!(PublicKey::parse("z123").is_err());
}
