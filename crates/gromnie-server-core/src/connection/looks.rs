//! What a character looks like when it enters the world.

use std::sync::Arc;

use super::Connection;
use crate::appearance::CharacterSetup;
use crate::looks::Looks;
use crate::looks::tables::Look;

impl Connection {
    /// The look that the player chose. `None` if they didn't, if nobody can
    /// choose it, or if the operator didn't import what players can choose from.
    /// None of these keep anyone out of the world.
    pub(super) async fn load_look(
        &self,
        setup: CharacterSetup,
        looks: Option<&Looks>,
    ) -> Option<Arc<Look>> {
        let looks = looks?;
        let (heritage, gender) = (setup.heritage_group, setup.gender);
        let table = self.store.look_table(heritage, gender).await;
        let table = table.unwrap_or_else(|err| {
            self.log(&format!(
                "STORE_ERROR look_table({heritage}, {gender}): {err}"
            ));
            None
        })?;
        let look = table.look(looks);
        if look.is_none() {
            let (id, _) = self.actor_identity();
            self.log(&format!("character {id} has a look that nobody can choose"));
        }
        look.map(Arc::new)
    }
}
