//! Regression test for parsing a retail Asheron's Call login request
//! (captured from a real client). The captured datagram's checksum is read
//! but not verified: parsing is what we care about here.

use gromnie_server_core::protocol::{ParsedLoginRequest, Secret};

/// Byte-for-byte capture of a 65-byte retail LoginRequest from the Thwarg
/// launcher / retail client (account "root", password "root").
const CAPTURED: [u8; 65] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0xe7, 0xd2, 0x59, 0xb1, 0x00, 0x00, 0x00, 0x00,
    0x2d, 0x00, 0x00, 0x00, 0x04, 0x00, 0x31, 0x38, 0x30, 0x32, 0x00, 0x00, 0x21, 0x00, 0x00, 0x00,
    0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x27, 0x6b, 0x04, 0x00, 0x72, 0x6f,
    0x6f, 0x74, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00, 0x04, 0x72, 0x6f, 0x6f,
    0x74,
];

#[test]
fn parses_retail_login_request() {
    let req = ParsedLoginRequest::parse(&CAPTURED).expect("should parse");
    assert_eq!(req.client_version, "1802");
    assert_eq!(req.length, 0x21);
    assert_eq!(req.login_type, 2, "NetAuthType.AccountPassword");
    assert_eq!(req.account, "root");
    assert!(req.secret == Some(Secret::Password("root".into())));
}

/// From the final client, started with `-a tickettest -glsticketdirect made-up.TICKET_123-abc`.
const TICKET: &[u8] = b"\x00\x00\x00\x00\x00\x00\x01\x00VZ\xf0\xf6\x00\x00\x00\x00C\x00\x00\x00\x04\x001802\x00\x007\x00\x00\x00\x02\x00\x00@\x00\x00\x00\x00\xac\x1c3k\n\x00tickettest\x00\x00\x00\x00\x17\x00\x00\x00\x16made-up.TICKET_123-abc";

#[test]
fn parses_a_login_with_a_ticket() {
    let req = ParsedLoginRequest::parse(TICKET).expect("should parse");
    assert_eq!(req.login_type, 0x4000_0002, "NetAuthType.GlsTicket");
    assert_eq!(req.account, "tickettest");
    assert!(req.secret == Some(Secret::Ticket("made-up.TICKET_123-abc".into())));
}
