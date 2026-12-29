use gromnie_server_sheets::{Challenge, Key, Registration};
use serde_json::{Value, json};

fn registration() -> Registration {
    Registration {
        site: "https://site.example.org".into(),
        name: "Here".into(),
        host: "play.example.org".into(),
        port: 9000,
        snapshot: 7,
    }
}

#[tokio::test]
async fn a_signed_registration_says_whose_it_is() {
    let key = Key::generate().unwrap();
    let signed = registration().sign(&key).unwrap();
    let (checked, from) = Registration::check(&signed).await.unwrap();
    assert_eq!(checked, registration());
    assert_eq!(from.to_string(), key.public().unwrap().to_string());
}

#[tokio::test]
async fn whatever_was_changed_is_refused() {
    let other = Key::generate().unwrap().public().unwrap().to_string();
    let changes: [&dyn Fn(&mut Value); 6] = [
        &|it| it["name"] = json!("There"),
        &|it| it["host"] = json!("other.example.org"),
        &|it| it["site"] = json!("https://other.example.org"),
        &|it| it["key"] = json!(other),
        &|it| it["key"] = json!("z123"),
        &|it| it["more"] = json!(1),
    ];
    for (index, change) in changes.iter().enumerate() {
        let mut signed = registration().sign(&Key::generate().unwrap()).unwrap();
        change(&mut signed);
        let checked = Registration::check(&signed).await;
        assert!(checked.is_err(), "{index}");
    }
}

#[test]
fn only_the_right_server_can_answer_and_only_once() {
    let key = Key::generate().unwrap();
    let public = key.public().unwrap();
    let challenge = Challenge::new([1; 32]);
    let answer = key.answer(&challenge.question()).unwrap();
    assert!(challenge.is_answer(&answer, &public));
    assert!(!Challenge::new([2; 32]).is_answer(&answer, &public));
    let other = Key::generate().unwrap().answer(&challenge.question());
    assert!(!challenge.is_answer(&other.unwrap(), &public));
    assert!(!challenge.is_answer(b"", &public));
    // A client's login, for example.
    assert_eq!(key.answer(&[0; 32]), None);
    assert_eq!(key.answer(&challenge.question()[1..]), None);
    assert_eq!(key.answer(&[challenge.question(), vec![0]].concat()), None);
}
