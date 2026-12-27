//! Letting others loot one's corpse, with `/permit` and `/consent`.
//!
//! The texts about giving a permission are from the retail captures of January 2017, where
//! players on seven servers did it 120 times. Nobody there took one back, or looked at
//! their own, so those texts are ACE's (`Player_Death.cs`). No source has a text for
//! someone who squelched the player or who has too many permissions: they read the same as
//! for someone who doesn't accept any.

use asheron_rs::enums::CharacterOptions1;

use super::Connection;
use super::friends::MAX_NAME_LENGTH;
use crate::experience::CharacterStats;
use crate::protocol;
use crate::world::permits::NoPermit;

/// `AcceptCorpseLootingPermissions` in ACE's CharacterOption, which asheron-rs has no name
/// for.
const ACCEPT_PERMITS: u32 = 0x10;

/// What a player wants to do about permissions.
pub(super) enum Wish {
    /// Let someone with this name loot a corpse.
    Give(String),
    /// Don't let them anymore.
    Revoke(String),
    /// Give up what someone with this name gave the player.
    Remove(String),
    /// Read whose corpses the player can loot.
    List,
    /// Give up all of it.
    Clear,
}

impl Wish {
    pub(super) fn with_name(action_data: &[u8], wish: fn(String) -> Self) -> Option<Self> {
        let name = protocol::parse_name(action_data)?;
        // Longer ones don't exist, and can be said back to the player.
        Some(wish(name.trim().chars().take(MAX_NAME_LENGTH).collect()))
    }
}

/// The first set of all of a player's options, with only the one about permissions. It's
/// off at first, as in ACE.
pub(super) fn to_client_options(stats: &CharacterStats) -> CharacterOptions1 {
    let mut all = CharacterOptions1::empty();
    all.set(
        CharacterOptions1::ACCEPT_LOOT_PERMITS,
        stats.accepts_permits,
    );
    all
}

impl Connection {
    /// Returns what the client is told.
    pub(super) fn handle_permits(&mut self, wish: Option<Wish>) -> Vec<Vec<u8>> {
        let (Some(wish), Some(presence)) = (wish, &self.presence) else {
            self.log("UNPARSEABLE_PERMIT");
            return Vec::new();
        };
        let now = (self.now_fn)();
        let text = match wish {
            Wish::Give(name) => {
                let given = presence.permit(now, &name, |owner| {
                    format!(
                        "{owner} has given you permission to loot one of his or her corpses. \
                         This permission will last one hour."
                    )
                });
                match given {
                    Ok(name) => format!(
                        "You have given permission to {name} to loot one of your corpses. This \
                         permission will last one hour."
                    ),
                    Err(NoPermit::Own) => {
                        return self.build_status("You can always loot your own corpse!");
                    }
                    Err(reason) => refusal(reason),
                }
            }
            Wish::Revoke(name) => {
                let revoked = presence.revoke_permit(now, &name, |owner| {
                    format!("{owner} has revoked permission to loot one of his or her corpses.")
                });
                match revoked {
                    Ok(name) => {
                        format!("{name}'s permission to loot your corpse has been revoked.")
                    }
                    Err(reason) => refusal(reason),
                }
            }
            Wish::Remove(name) => match presence.remove_permit(now, &name) {
                Ok(name) => format!("You have removed your permissions to loot {name}'s corpse."),
                Err(NoPermit::Without(name)) => {
                    format!("You don't have permission to loot {name}'s corpse.")
                }
                Err(reason) => refusal(reason),
            },
            Wish::List => match &presence.permits(now)[..] {
                [] => NO_PERMITS.into(),
                names => format!(
                    "You have permissions to loot a corpse from these players:\n{}",
                    names.join("\n")
                ),
            },
            Wish::Clear if presence.clear_permits(now) => {
                "You have cleared your consent list. Players will have to permit you again to \
                 allow you access to their corpse."
                    .into()
            }
            Wish::Clear => NO_PERMITS.into(),
        };
        self.build_textbox_string(&text)
    }

    /// Change the option to accept permissions, if it's that one. Returns whether it is.
    pub(super) async fn handle_permit_option(&self, option: u32, on: bool) -> bool {
        if option == ACCEPT_PERMITS {
            self.accept_permits(on).await;
        }
        option == ACCEPT_PERMITS
    }

    pub(super) async fn set_permit_option(&self, all: CharacterOptions1) {
        self.accept_permits(all.contains(CharacterOptions1::ACCEPT_LOOT_PERMITS))
            .await;
    }

    async fn accept_permits(&self, on: bool) {
        let presence = self.presence.as_ref();
        if presence.is_some_and(|presence| presence.accept_permits(on)) {
            self.save(|stats| stats.accepts_permits = on).await;
        }
    }
}

const NO_PERMITS: &str = "You do not have permission to loot anyone's corpse.";

fn refusal(reason: NoPermit) -> String {
    match reason {
        NoPermit::Own => "You always have permission to loot your corpse.".into(),
        NoPermit::Unavailable => "That person is not available right now.".into(),
        NoPermit::Refused(name) => {
            format!("{name} is not accepting permissions at this time.")
        }
        NoPermit::Unused(name) => format!(
            "{name} has not yet looted your corpse. Please wait until {name} has looted one of \
             your corpses before you @permit him or her again."
        ),
        NoPermit::Without(name) => {
            format!("{name} doesn't have permission to loot your corpse.")
        }
    }
}
