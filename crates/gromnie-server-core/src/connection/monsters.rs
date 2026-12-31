//! Showing monsters to the client, and how healthy they and others are.
//!
//! All of this is what retail servers sent in January 2017. In the captures from
//! WintersEbb, about 330 kinds of monsters looked the same to the client, apart
//! from what's in `Monster`.

use asheron_rs::enums::{GameEvent, ObjectDescriptionFlag, PhysicsState, RadarBehavior, Usable};
use asheron_rs::gameevents::CombatQueryHealthResponse;
use asheron_rs::messages::s2c::ItemCreateObject;
use asheron_rs::types::{AnimPartChange, ObjDesc, ObjectId, Subpalette, TextureMapChange};

use super::Connection;
use super::npcs::{Creature, TRANSLUCENCY, describe_creature};
use crate::looks::tables::{plain_description, without_type};
use crate::monsters::Monster;
use crate::movement::Sequences;
use crate::protocol;
use crate::world::chases::Bearing;

pub(super) fn looks(monster: &Monster) -> ObjDesc {
    let changes = monster.textures.iter().map(|texture| TextureMapChange {
        part_index: texture.part,
        old_tex_id: without_type(texture.old),
        new_tex_id: without_type(texture.new),
    });
    let changes: Vec<_> = changes.collect();
    let models = monster.models.iter().map(|it| AnimPartChange {
        part_index: it.part,
        part_id: without_type(it.model),
    });
    let models: Vec<_> = models.collect();
    let plain = ObjDesc {
        texture_count: changes.len() as u8, // `MAX_TEXTURES` fits.
        model_count: models.len() as u8,    // So does `MAX_MODELS`.
        tm_changes: changes,
        ap_changes: models,
        ..plain_description()
    };
    let Some([base_palette, palette]) = monster.colors else {
        return plain;
    };
    // Retail sent 0 and 0 for monsters in one color. It replaces all of the
    // palette.
    let dye = Subpalette {
        palette: without_type(palette),
        offset: 0,
        num_colors: 0,
    };
    ObjDesc {
        palette_count: 1,
        palette: Some(without_type(base_palette)),
        subpalettes: vec![dye],
        ..plain
    }
}

/// Unlike retail, this leaves out how it moves. In a fight, the client sees that with its
/// next swing.
pub(super) fn describe(monster: &Monster, sequences: &Sequences) -> ItemCreateObject {
    let mut object = describe_creature(Creature {
        id: monster.id,
        class: monster.class,
        name: &monster.name,
        icon: monster.icon,
        looks: looks(monster),
        setup: monster.setup,
        motions: monster.motions,
        sounds: monster.sounds,
        effects: Some(monster.effects),
        // Retail left it out for those that are as big as their setup.
        scale: Some(monster.scale).filter(|scale| *scale != 1.0),
        position: &monster.position,
        motions_before: sequences.movement,
        positions_before: sequences.position,
        state: PhysicsState::REPORT_COLLISION | PhysicsState::GRAVITY,
        behavior: ObjectDescriptionFlag::STUCK | ObjectDescriptionFlag::ATTACKABLE,
        useability: Usable::SOURCE_UNUSABLE,
        use_radius: None,
        // Some kinds were always on the radar, not only while they moved.
        radar: RadarBehavior::ShowMovement,
        radar_color: None,
    });
    if monster.translucency > 0.0 {
        let body = &mut object.physics_description;
        body.flags |= TRANSLUCENCY;
        body.translucency = Some(monster.translucency);
    }
    object
}

impl Connection {
    /// Have the world know its monsters. As with NPCs, the next player to enter
    /// tries again if that fails.
    pub(super) async fn load_monsters(&self) {
        match self.world.load_monsters(&*self.store).await {
            Ok(problems) => problems.iter().for_each(|problem| self.log(problem)),
            Err(err) => self.log(&format!("STORE_ERROR monsters: {err}")),
        }
    }

    pub(super) fn build_monster(&mut self, monster: &Monster, bearing: Bearing) -> Vec<Vec<u8>> {
        self.build_creature(bearing, |sequences| describe(monster, sequences))
    }

    /// Show the client a monster or a pet, and where it goes.
    pub(super) fn build_creature(
        &mut self,
        bearing: Bearing,
        describe: impl FnOnce(&Sequences) -> ItemCreateObject,
    ) -> Vec<Vec<u8>> {
        let Bearing { state, course } = bearing;
        let mut sequences = state.sequences;
        if course.is_some() {
            // The client only accepts it if it's newer than the monster.
            sequences.movement = sequences.movement.wrapping_sub(1);
        }
        let object = describe(&sequences);
        let id = object.object_id.0;
        let payload = protocol::encode_message(&object);
        let mut outputs = self.build_object_message(protocol::OPCODE_ITEM_CREATE_OBJECT, &payload);
        if let Some(course) = course {
            outputs.extend(self.build_course(id, &state, course));
        }
        outputs
    }

    /// Tell the client how healthy someone is. Retail didn't answer about anyone
    /// that the player couldn't see either.
    pub(super) fn handle_query_health(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(target) = protocol::parse_query_health(action_data) else {
            self.log(&format!(
                "UNPARSEABLE_QUERY_HEALTH size={}",
                action_data.len()
            ));
            return Vec::new();
        };
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        // The client asks for 0 when nothing is selected.
        let Some(health) = presence.and_then(|p| p.select(now, target)) else {
            return Vec::new();
        };
        self.build_health(target, health)
    }

    pub(super) fn build_health(&mut self, target: u32, health: f32) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let payload = protocol::encode_message(&CombatQueryHealthResponse {
            object_id: ObjectId(target),
            health,
        });
        self.build_ordered_game_event(id, GameEvent::CombatQueryHealthResponse as u32, &payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_have_the_numbers_of_retail_captures() {
        assert_eq!(protocol::GAME_ACTION_QUERY_HEALTH, 0x1BF);
        assert_eq!(GameEvent::CombatQueryHealthResponse as u32, 0x1C0);
        assert_eq!(RadarBehavior::ShowMovement as u8, 2);
        assert_eq!(Usable::SOURCE_UNUSABLE.bits(), 1);
    }
}
