//! Game actions about how an allegiance is run.

use std::io::Cursor;

use asheron_rs::enums::GameAction;
use asheron_rs::readers::{read_bool, read_u32};

use crate::charter::Order;
use crate::protocol::read_short_string;

/// Parse an order. `None` if it isn't one or is malformed.
pub(super) fn parse_order(opcode: u32, data: &[u8]) -> Option<Order> {
    let mut cursor = Cursor::new(data);
    let cursor = &mut cursor;
    Some(match GameAction::try_from(opcode).ok()? {
        GameAction::AllegianceQueryAllegianceName => Order::ShowName,
        GameAction::AllegianceSetAllegianceName => Order::SetName(read_short_string(cursor)?),
        GameAction::AllegianceClearAllegianceName => Order::ClearName,
        GameAction::AllegianceQueryMotd => Order::ShowMotd,
        GameAction::AllegianceSetMotd => Order::SetMotd(read_short_string(cursor)?),
        GameAction::AllegianceClearMotd => Order::ClearMotd,
        GameAction::AllegianceListAllegianceOfficers => Order::ListOfficers,
        GameAction::AllegianceSetAllegianceOfficer => Order::SetOfficer {
            name: read_short_string(cursor)?,
            level: read_u32(cursor).ok()?,
        },
        GameAction::AllegianceRemoveAllegianceOfficer => {
            Order::RemoveOfficer(read_short_string(cursor)?)
        }
        GameAction::AllegianceClearAllegianceOfficers => Order::ClearOfficers,
        GameAction::AllegianceListAllegianceOfficerTitles => Order::ListTitles,
        GameAction::AllegianceSetAllegianceOfficerTitle => Order::SetTitle {
            level: read_u32(cursor).ok()?,
            title: read_short_string(cursor)?,
        },
        GameAction::AllegianceClearAllegianceOfficerTitles => Order::ClearTitles,
        GameAction::AllegianceDoAllegianceLockAction => match read_u32(cursor).ok()? {
            1 => Order::SetLock(Some(false)),
            2 => Order::SetLock(Some(true)),
            3 => Order::SetLock(None),
            4 => Order::ShowLock,
            5 => Order::ShowApproved,
            6 => Order::ClearApproved,
            _ => return None,
        },
        GameAction::AllegianceSetAllegianceApprovedVassal => {
            Order::Approve(read_short_string(cursor)?)
        }
        GameAction::AllegianceAllegianceChatGag => Order::Gag {
            name: read_short_string(cursor)?,
            on: read_bool(cursor).ok()?,
        },
        // This also has a reason.
        GameAction::AllegianceAllegianceChatBoot => Order::BootFromChat(read_short_string(cursor)?),
        GameAction::AllegianceBreakAllegianceBoot => Order::Boot {
            name: read_short_string(cursor)?,
            account: read_bool(cursor).ok()?,
        },
        GameAction::AllegianceAddAllegianceBan => Order::Ban(read_short_string(cursor)?),
        GameAction::AllegianceRemoveAllegianceBan => Order::Unban(read_short_string(cursor)?),
        GameAction::AllegianceListAllegianceBans => Order::ListBans,
        _ => return None,
    })
}
