//! Deleting characters on character select, and restoring them.
//!
//! A deleted character stays for a while. Nothing runs when its time is up:
//! `remove_deleted` does the rest whenever it could matter.

use asheron_rs::enums::{CharacterErrorType, GameMessageGroup};
use asheron_rs::messages::s2c::CharacterCharacterDelete;

use super::Connection;
use crate::protocol::{
    OPCODE_CHARACTER_DELETE, encode_message, parse_character_delete, parse_character_restore,
};

/// How long a deleted character can be restored, in seconds. It's ACE's
/// default.
const GRACE_PERIOD: f64 = 3600.0;

/// What a character list says about a character with this deadline: how many
/// seconds are left, or 0 if it isn't deleted. ACE always says 1 second.
pub(super) fn seconds_left(delete_at: Option<f64>, now: f64) -> u32 {
    delete_at.map_or(0, |at| (at - now).ceil().max(1.0) as u32)
}

impl Connection {
    /// Remove the characters of all accounts whose time has come. If that fails,
    /// they still can't be used, and it happens the next time.
    pub(super) async fn remove_deleted(&self) {
        let now = (self.now_fn)();
        if let Err(err) = self.world.remove_deleted(&*self.store, now).await {
            self.log(&format!("STORE_ERROR remove_deleted: {err}"));
        }
    }

    /// Delete the character that the client chose. Returns what it's told.
    pub(super) async fn handle_character_delete(&mut self, payload: &[u8]) -> Vec<Vec<u8>> {
        let account = self.flow.account.clone().unwrap_or_default();
        match self.delete_character(&account, payload).await {
            Ok(id) => self.log(&format!("CHARACTER_DELETED account={account} id={id}")),
            Err(reason) => {
                self.log(&format!("DELETE_REJECTED account={account}: {reason}"));
                return self.build_character_error(CharacterErrorType::Delete);
            }
        }
        let payload = encode_message(&CharacterCharacterDelete {});
        let mut outputs = self.build_s2c_message_in_group(
            OPCODE_CHARACTER_DELETE,
            &payload,
            GameMessageGroup::UIQueue,
        );
        match self.build_login_character_set(&account).await {
            Ok(roster) => outputs.extend(roster),
            Err(err) => {
                self.log(&format!("STORE_ERROR list_characters({account}): {err}"));
                outputs.extend(self.build_character_error(CharacterErrorType::AccountLogin));
            }
        }
        outputs
    }

    /// Returns the ID of the character, or why it isn't deleted.
    async fn delete_character(&self, account: &str, payload: &[u8]) -> Result<u32, String> {
        let (named, slot) = parse_character_delete(payload).ok_or("unparseable")?;
        if named != account {
            return Err("the request is for another account".into());
        }
        // The list may have changed since the client got it.
        let slot = usize::try_from(slot).ok();
        let (id, _) = slot
            .and_then(|slot| self.flow.roster.get(slot))
            .ok_or("there's nothing in that slot")?;
        let now = (self.now_fn)();
        if !self.world.may_delete(now, account) {
            return Err("too often".into());
        }
        // Until this is dropped, it can't enter the world.
        let hold = self.world.hold(account, now);
        let _hold = hold.ok_or("the account is busy")?;
        if self.world.has(*id) {
            return Err(format!("{id} is in the world"));
        }
        let deleted = self
            .store
            .delete_character(account, *id, now + GRACE_PERIOD);
        match deleted.await {
            Ok(true) => Ok(*id),
            Ok(false) => Err(format!("{id} is deleted already")),
            Err(err) => Err(format!("STORE_ERROR delete_character({id}): {err}")),
        }
    }

    /// Restore the character that the client chose. Returns what it's told.
    pub(super) async fn handle_character_restore(&mut self, payload: &[u8]) -> Vec<Vec<u8>> {
        let account = self.flow.account.clone().unwrap_or_default();
        let chosen = parse_character_restore(payload);
        let listed = self.flow.roster.iter().find(|(id, _)| Some(*id) == chosen);
        let Some((id, name)) = listed.cloned() else {
            self.log(&format!("RESTORE_REJECTED account={account} id={chosen:?}"));
            return self.build_character_error(CharacterErrorType::EnterGameCharacterNotOwned);
        };
        let now = (self.now_fn)();
        if !self.world.may_delete(now, &account) {
            self.log(&format!("RESTORE_REJECTED account={account}: too often"));
            return self.build_character_error(CharacterErrorType::EnterGameCouldntPlaceCharacter);
        }
        match self.store.restore_character(&account, id, now).await {
            Ok(true) => {
                self.log(&format!("CHARACTER_RESTORED account={account} id={id}"));
                self.build_char_gen_verification_response(id, &name)
            }
            Ok(false) => {
                self.log(&format!("RESTORE_REJECTED account={account} id={id}"));
                self.build_character_error(CharacterErrorType::EnterGameCharacterNotOwned)
            }
            Err(err) => {
                self.log(&format!("STORE_ERROR restore_character({id}): {err}"));
                self.build_character_error(CharacterErrorType::EnterGameCouldntPlaceCharacter)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deleted_character_never_looks_like_it_is_not() {
        assert_eq!(seconds_left(None, 100.0), 0);
        assert_eq!(seconds_left(Some(110.0), 100.0), 10);
        assert_eq!(seconds_left(Some(100.1), 100.0), 1);
        assert_eq!(seconds_left(Some(90.0), 100.0), 1);
        assert_eq!(seconds_left(Some(f64::MAX), 100.0), u32::MAX);
    }
}
