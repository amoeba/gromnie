//! The moment when an arrow leaves the bow. `world::shots` does the rest.

use asheron_rs::enums::PropertyInt;

use super::Connection;

impl Connection {
    /// Take an arrow from the others and shoot it, if it's time for that. Returns what the
    /// client is told, in the order of retail captures from January 2017.
    pub(super) async fn shoot(&mut self) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let arrows = self.presence.as_ref().and_then(|it| it.draw_arrow(now));
        let Some(arrows) = arrows else {
            return Vec::new();
        };
        let outputs = self.use_up_arrow(arrows).await;
        // Nothing flies that isn't stored.
        outputs.unwrap_or_else(|| {
            self.release_arrow(None);
            self.drain_mailbox()
        })
    }

    async fn use_up_arrow(&mut self, arrows: u32) -> Option<Vec<Vec<u8>>> {
        let _locks = self.lock_items(None).await?;
        if self.is_traded(arrows) {
            return None;
        }
        let (own, _) = self.actor_identity();
        let inventory = self.load_items(own).await?;
        let mut exchange = inventory.shoot(arrows).ok()?;
        let moved = match self.store.make_deal(own, &exchange.deal).await {
            Ok(Some(moved)) => moved,
            other => {
                self.log(&match other {
                    Err(err) => format!("STORE_ERROR make_deal({own}): {err}"),
                    Ok(_) => format!("OUTDATED_ARROWS of {own}"),
                });
                return None;
            }
        };
        let left = exchange.taken.iter().map(|it| it.stack.amount).sum();
        // The last arrow has to fly before the character doesn't wear any.
        self.release_arrow(Some(left));
        let mut outputs = self.drain_mailbox();
        let settled = self.settle_exchange("Shot", own, &inventory, &mut exchange, moved);
        let (settled, old) = settled;
        outputs.extend(settled);
        let burden = self.flow.load.burden();
        if burden != old.burden() {
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        outputs.extend(self.build_used_up(&exchange.taken));
        outputs.extend(self.drain_mailbox());
        Some(outputs)
    }

    fn release_arrow(&self, left: Option<u16>) {
        if let Some(presence) = &self.presence {
            presence.release((self.now_fn)(), left);
        }
    }
}
