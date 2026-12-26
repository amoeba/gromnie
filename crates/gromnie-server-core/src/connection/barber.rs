//! The barber, who changes what a character looks like.

use asheron_rs::enums::{GameEvent, HeritageGroup, PropertyDataId};
use asheron_rs::gameevents::CharacterStartBarber;
use asheron_rs::messages::s2c::{ItemObjDescEvent, QualitiesPrivateUpdateDataId};
use asheron_rs::types::ObjectId;

use super::Connection;
use crate::appearance::{Appearance, body_for};
use crate::looks::barber::Form;
use crate::movement::INSTANCE_SEQUENCE;
use crate::protocol::{
    OPCODE_ITEM_OBJ_DESC_EVENT, OPCODE_QUALITIES_PRIVATE_UPDATE_DATA_ID, encode_message,
    parse_finish_barber,
};

/// What a player says, after `@` or `/`, to go to the barber.
///
/// TODO: in retail, players used a barber who stood in a town. Do that instead
/// once there are NPCs: `handle_barber` is all that using one has to call.
pub(super) const BARBER: &str = "barber";

const TOO_OFTEN: &str = "The barber needs a break. Try again in a moment.";
const NO_BARBER: &str = "The barber isn't available, as this server has no looks to choose from. Its operator can import them.";
const NOT_NOW: &str = "The barber isn't here right now. Try again.";
const REFUSED: &str = "The barber can't do that.";
const NOT_SAVED: &str = "Your new look couldn't be saved. Try again.";
const NOT_SHOWN: &str = "Your new look is saved, but it can't be shown.";
const NOT_SHOWN_YET: &str = "Your new look is saved, but it can't be shown yet.";

impl Connection {
    /// Show the client's barber, with what the character looks like now. The
    /// player can finish once. Returns what the client is told.
    pub(super) async fn handle_barber(&mut self) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let allowed = self.presence.as_ref().and_then(|p| p.may_get_haircut(now));
        match allowed {
            None => return Vec::new(),
            Some(false) => return self.say_at_barber(TOO_OFTEN),
            Some(true) => {}
        }
        let (id, _) = self.actor_identity();
        let setup = self.flow.character_setup;
        let table = match self.load_look_table(setup).await {
            Ok(Some(table)) => table,
            Ok(None) => return self.say_at_barber(NO_BARBER),
            Err(()) => return self.say_at_barber(NOT_NOW),
        };
        let looks = match self.store.get_stats(id).await {
            Ok(stats) => stats.and_then(|stats| stats.looks),
            Err(err) => {
                self.log(&format!("STORE_ERROR get_stats({id}): {err}"));
                return self.say_at_barber(NOT_NOW);
            }
        };
        let looks = table.valid_looks(looks.as_ref(), setup);
        let Some(form) = looks.and_then(|looks| table.form(&looks, setup)) else {
            return self.say_at_barber(NO_BARBER);
        };
        if !self.has_character() {
            return Vec::new();
        }
        self.flow.at_barber = true;
        let payload = encode_message(&CharacterStartBarber::from(form));
        self.build_ordered_game_event(id, GameEvent::CharacterStartBarber as u32, &payload)
    }

    /// Give the character the look that the player chose at the barber, if it's
    /// one that they could choose. Returns what the client is told.
    pub(super) async fn handle_finish_barber(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let (id, name) = self.actor_identity();
        if !std::mem::take(&mut self.flow.at_barber) {
            self.log(&format!("BARBER_IGNORED {name} ({id}) isn't there"));
            return Vec::new();
        }
        let Some(message) = parse_finish_barber(action_data) else {
            self.log(&format!("UNPARSEABLE_BARBER size={}", action_data.len()));
            return Vec::new();
        };
        let form = Form::from(&message);
        let setup = self.flow.character_setup;
        let Ok(table) = self.load_look_table(setup).await else {
            return self.say_at_barber(NOT_SAVED);
        };
        let Some(table) = table else {
            return self.say_at_barber(NO_BARBER);
        };
        // `train` doesn't change anything for someone who's replaced meanwhile. As
        // with everything that it stores, someone who's replaced right while it
        // does shows what was there before until they enter the world again.
        let restyled = self.train(id, |stats| {
            let old = table.valid_looks(stats.looks.as_ref(), setup)?;
            let new = table.restyle(&old, &form, setup)?;
            stats.looks = Some(new.clone());
            Some(new)
        });
        let new = match restyled.await {
            Some((_, Some(new))) => new,
            Some((_, None)) => {
                self.log(&format!("BARBER_REFUSED {name} ({id}): {message:?}"));
                return self.say_at_barber(REFUSED);
            }
            None => return self.say_at_barber(NOT_SAVED),
        };
        self.log(&format!("New look of {name} ({id})"));

        let Some(look) = self.look_from(&table, setup, &new).await else {
            return self.say_at_barber(NOT_SHOWN);
        };
        if self.flow.look_is_outdated {
            // The store failed to load the clothes.
            self.show_look_later();
            let mut outputs = self.say_at_barber(NOT_SHOWN_YET);
            if self.has_character() {
                let look = Some(look);
                outputs.extend(self.build_motion_table(&Appearance { setup, look }));
            }
            return outputs;
        }
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        let restyled = presence.and_then(|p| p.restyle(now, look.clone()));
        let look = Some(look);
        let appearance = Appearance { setup, look };
        let Some(number) = restyled else {
            // If a swap took clothes, the look comes with the news of that.
            self.flow.look_is_outdated = true;
            return match self.has_character() {
                true => self.build_motion_table(&appearance),
                false => Vec::new(),
            };
        };
        // The client may have another one than what was stored, if the look
        // couldn't be loaded when the character entered.
        let mut outputs = self.build_motion_table(&appearance);
        outputs.extend(self.build_look(id, &appearance, number));
        outputs
    }

    /// Tell the player something, unless another connection plays the character
    /// now.
    fn say_at_barber(&mut self, text: &str) -> Vec<Vec<u8>> {
        match self.has_character() {
            true => self.build_textbox_string(text),
            false => Vec::new(),
        }
    }

    /// Tell the client how its character moves now, if the heritage has more than
    /// one way.
    pub(super) fn build_motion_table(&mut self, appearance: &Appearance) -> Vec<Vec<u8>> {
        let setup = appearance.setup;
        if setup.heritage_group != HeritageGroup::Empyrean as u32 {
            return Vec::new();
        }
        let usual = body_for(setup.heritage_group, setup.gender).motion_table_id;
        let look = appearance.look.as_ref();
        self.flow.has_no_look = false;
        let motion_table_id = look.and_then(|look| look.motion_table_id).unwrap_or(usual);
        let sequence = self.flow.motion_table_sequence.wrapping_add(1);
        self.flow.motion_table_sequence = sequence;
        let payload = encode_message(&QualitiesPrivateUpdateDataId {
            sequence,
            key: PropertyDataId::MotionTable,
            value: motion_table_id,
        });
        self.build_ui_message(OPCODE_QUALITIES_PRIVATE_UPDATE_DATA_ID, &payload)
    }

    /// Tell the client that a character that it knows looks different.
    ///
    /// TODO: this message has no setup or motion table, so others see someone who
    /// changed between skeleton and zombie, or whose crown, flames or floating
    /// changed, in the old body until they meet again. ACE does the same, and says
    /// that nobody has a capture of what retail did.
    pub(super) fn build_look(
        &mut self,
        id: u32,
        appearance: &Appearance,
        number: u16,
    ) -> Vec<Vec<u8>> {
        let payload = encode_message(&ItemObjDescEvent {
            object_id: ObjectId(id),
            object_description: appearance.description(),
            instance_sequence: INSTANCE_SEQUENCE,
            visual_desc_sequence: number,
        });
        self.build_object_message(OPCODE_ITEM_OBJ_DESC_EVENT, &payload)
    }
}
