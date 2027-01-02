use atproto_identity::{
    key::{identify_key, to_public},
    model::Document,
};
use gromnie_atproto_experiment::server::Server;

#[test]
fn the_public_files_only_have_public_keys() {
    let server = Server::generate().unwrap();
    let [(_, metadata), (_, document)] = server.public_files().unwrap();

    let jwk = &metadata["jwks"]["keys"][0];
    assert_eq!(jwk["alg"], "ES256");
    assert!(jwk["x"].is_string() && jwk.get("d").is_none(), "{jwk}");

    let document: Document = serde_json::from_value(document).unwrap();
    let listed = document.verification_method_multibase("zefir").unwrap();
    let listed = identify_key(&format!("did:key:{listed}")).unwrap();
    let expected = to_public(&server.record_key().unwrap()).unwrap();
    assert_eq!(listed.to_string(), expected.to_string());
}

/// The narrow scope is what keeps the server out of the rest of an account.
#[test]
fn the_client_only_asks_for_character_records() {
    let [(_, metadata), _] = Server::generate().unwrap().public_files().unwrap();
    assert_eq!(metadata["scope"], "atproto repo:net.treestats.zefir.character");
}
