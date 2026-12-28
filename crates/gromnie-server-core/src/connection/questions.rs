//! Describing an item again to a client that asks about it.
//!
//! The real client asks once when an item that it knew is described to it as being somewhere
//! else, and every 20 seconds about something that it hears of but was never told about. In
//! the captures of January 2017, retail servers described the item again as it was then, and
//! said nothing about what the player didn't see.
//!
//! TODO: Creatures, which 2 of 50 answers were about. What someone offers in a trade, and what
//! vendors sell: the captures that we checked have no such question.

use asheron_rs::messages::c2s::ObjectSendForceObjdesc;

use super::Connection;
use super::items::{Place, burdens, parse};
use crate::items::is_item_id;
use crate::protocol;
use crate::world::shown_items::ShownItem;

impl Connection {
    pub(super) async fn handle_item_question(&mut self, payload: &[u8]) -> Vec<Vec<u8>> {
        let Some(question) = parse::<ObjectSendForceObjdesc>(payload) else {
            self.log(&format!("UNPARSEABLE_QUESTION size={}", payload.len()));
            return Vec::new();
        };
        let id = question.object_id.0;
        let shown = self.presence.as_ref().and_then(|it| it.shown_item(id));
        let object = match shown {
            Some(ShownItem::Lying(item, spot)) => {
                self.describe_item(&item, Place::At(spot, self.item_spot(id)), 0)
            }
            Some(ShownItem::Held(held)) => self.describe_held(&held, self.item_spot(id)),
            Some(ShownItem::Inside {
                container,
                item,
                contents,
            }) => self.describe_own(container, &item, contents),
            None => {
                let now = (self.now_fn)();
                let presence = self.presence.as_ref();
                // Each of these reads all of the player's items.
                if !is_item_id(id) || presence.and_then(|it| it.may_examine(now)) != Some(true) {
                    return Vec::new();
                }
                let (character_id, _) = self.actor_identity();
                let Some(inventory) = self.load_items(character_id).await else {
                    return Vec::new();
                };
                let Some(item) = inventory.items().iter().find(|it| it.id == id) else {
                    return Vec::new();
                };
                let contents = burdens(inventory.contents(id)).fold(0, u32::saturating_add);
                self.describe_own(character_id, item, contents)
            }
        };
        let payload = protocol::encode_message(&object);
        self.build_object_message(protocol::OPCODE_ITEM_CREATE_OBJECT, &payload)
    }
}
