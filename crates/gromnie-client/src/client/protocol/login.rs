use std::error::Error;
use std::io::Cursor;

use asheron_rs::enums::AuthFlags;
use asheron_rs::types::{LoginRequestHeader, LoginRequestHeaderType2, String32L};

/// The last version of the retail client, which ACE expects.
const CLIENT_VERSION: &str = "1802";

/// The version in front, and the length itself, aren't included in the length.
const BYTES_BEFORE_LENGTH_COUNTS: usize = 12;

/// The payload of a login with a password. `timestamp` is in Unix time.
pub fn encode_login_request(
    account: &str,
    password: &str,
    timestamp: u32,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut request = LoginRequestHeaderType2 {
        client_version: CLIENT_VERSION.to_string(),
        length: 0,
        flags: AuthFlags::None,
        sequence: timestamp,
        account: account.to_string(),
        account_to_login_as: String::new(),
        password: String32L(password.to_string()),
    };
    let length = encode(&request)?.len() - BYTES_BEFORE_LENGTH_COUNTS;
    request.length = u32::try_from(length)?;
    encode(&request)
}

fn encode(request: &LoginRequestHeaderType2) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut writer = Cursor::new(Vec::new());
    LoginRequestHeader::Type2(request.clone()).write(&mut writer)?;
    Ok(writer.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(account: &str, password: &str) -> (LoginRequestHeaderType2, usize) {
        let bytes = encode_login_request(account, password, 7).unwrap();
        let mut reader = Cursor::new(&bytes);
        let read = LoginRequestHeader::read(&mut reader)
            .unwrap_or_else(|error| panic!("{} characters: {error}", password.len()));
        assert_eq!(reader.position(), bytes.len() as u64);
        let LoginRequestHeader::Type2(read) = read else {
            panic!("expected a login with a password");
        };
        (read, bytes.len())
    }

    /// Lengths from 128 take 2 bytes, in passwords too
    #[test]
    fn passwords_of_any_length_are_read_back() {
        for length in [0, 1, 127, 128, 200, 255, 256] {
            let password = "p".repeat(length);
            let (read, size) = round_trip("account", &password);
            assert_eq!(read.password.0, password);
            assert_eq!(read.length as usize, size - 12);
        }
    }

    /// ACE reads one byte per character
    #[test]
    fn accented_passwords_are_read_back() {
        assert_eq!(round_trip("account", "pâté").0.password.0, "pâté");
    }

    #[test]
    fn the_other_fields_are_what_ace_reads() {
        let (read, _) = round_trip("account", "secret");
        assert_eq!(
            (&*read.client_version, &*read.account, read.sequence),
            ("1802", "account", 7)
        );
        assert_eq!(read.account_to_login_as, "");
    }
}
