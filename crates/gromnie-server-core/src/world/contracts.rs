//! The contracts that the world knows.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use tokio::sync::OnceCell;

use super::World;
use crate::contracts::Contracts;
use crate::store::{Store, StoreError};

/// All contracts. They're loaded once, and don't change after that.
///
/// A panic can't leave this half set, so it's fine to use after one.
#[derive(Default)]
pub(super) struct Known(AssertUnwindSafe<OnceCell<Contracts>>);

impl World {
    /// All contracts. Loads them unless the world has them already. Also returns what's
    /// wrong with those that are left out, as lines for the log.
    pub(crate) async fn contracts(
        &self,
        store: &dyn Store,
    ) -> Result<(&Contracts, Vec<String>), StoreError> {
        let mut problems = Vec::new();
        let load = async {
            let mut contracts = Contracts::new();
            for record in store.contracts().await? {
                let id = record.id;
                match record.contract() {
                    Some(contract) => {
                        contracts.insert(id, Arc::new(contract));
                    }
                    None => problems.push(format!("UNKNOWN_CONTRACT {id}")),
                }
            }
            Ok(contracts)
        };
        let contracts = self.contracts.0.get_or_try_init(|| load).await?;
        Ok((contracts, problems))
    }
}
