//! What NPCs sell, and what they pay for.
//!
//! An NPC whose class has a row in `npc_vendors` is a vendor, and `vendor_goods`
//! has what it sells. Both are in the world database, and the server reads them
//! with the NPCs, once. Vendors never run out of these. What players sell to them is in
//! `items::stock`.
//!
//! What players pay and get is in `items::deals`.

use std::collections::HashMap;
use std::sync::Arc;

use asheron_rs::enums::ItemType;
use serde::Deserialize;

use crate::bows::{TRAINING_ARROW, TRAINING_SHORTBOW};
use crate::items::deals::{PYREAL, Terms};
use crate::items::definitions::{
    ARMOR_TAILORING_KIT, CHEVRON_CLOAK, HENNACIN_DYE_POT, LAPYAN_DYE_POT, MUD_GOLEM_ESSENCE,
    PLAIN_CLOAK,
};
use crate::items::{Definition, TRADE_NOTE};
use crate::npcs::{CLASS, Column, NpcRecord, table, table_name};
use crate::salvage::UST;

/// The IDs of what vendors sell. Items that someone has are never in this range,
/// and neither are NPCs. Each good has its own while the server runs.
const FIRST_GOODS_ID: u32 = 0x7F00_0000;
const LAST_GOODS_ID: u32 = 0x7FFF_FFFF;

/// Far more than any vendor's in the retail captures, which was 50.
const MAX_RATE: f32 = 1000.0;

/// What makes an NPC a vendor, as it's stored: a row of `npc_vendors` with its
/// goods.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ShopRecord {
    /// `ItemType`: what the vendor buys.
    pub kinds: u32,
    /// The lowest and highest value of what it buys. Trade notes can be worth more.
    pub min_value: u32,
    pub max_value: u32,
    /// How much of an item's value the vendor pays: at most 1. As `sell_rate`
    /// is at least 1, nobody can make money by selling what they bought, also
    /// not from another vendor, and not with how prices are rounded. Trade notes have
    /// rates of their own, see `items::deals`.
    pub buy_rate: f32,
    /// How much of an item's value players pay: at least 1.
    pub sell_rate: f32,
    /// The class of what players pay with, which can't be packs. 0 is pyreals. Whatever it is, the
    /// vendor pays in pyreals.
    pub currency: u32,
    /// The classes of what it sells, in order.
    pub goods: Vec<u32>,
}

/// A shop that clients can be told about.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shop {
    pub(crate) kinds: ItemType,
    pub(crate) min_value: u32,
    pub(crate) max_value: u32,
    pub(crate) buy_rate: f32,
    pub(crate) sell_rate: f32,
    /// What players pay with, if it isn't pyreals.
    pub(crate) currency: Option<Arc<Definition>>,
    pub(crate) goods: Vec<Good>,
}

impl Shop {
    pub(crate) fn terms(&self) -> Terms {
        Terms {
            rate: self.buy_rate,
            kinds: self.kinds.bits(),
            min_value: self.min_value,
            max_value: self.max_value,
        }
    }
}

/// Something that a vendor sells.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Good {
    pub(crate) id: u32,
    pub(crate) definition: Arc<Definition>,
}

/// Gives each good its ID.
pub(crate) struct GoodsIds(std::ops::RangeInclusive<u32>);

impl Default for GoodsIds {
    fn default() -> Self {
        Self(FIRST_GOODS_ID..=LAST_GOODS_ID)
    }
}

impl ShopRecord {
    /// Fails with the reason, for the log, if the rates or the currency are impossible. Also returns
    /// the classes of goods that are left out, as they have no definition.
    pub(crate) fn shop(
        self,
        definitions: &HashMap<u32, Arc<Definition>>,
        ids: &mut GoodsIds,
    ) -> Result<(Shop, Vec<u32>), String> {
        let is_possible =
            (0.0..=1.0).contains(&self.buy_rate) && (1.0..=MAX_RATE).contains(&self.sell_rate);
        if !is_possible {
            return Err("its rates are impossible".into());
        }
        let currency = match self.currency {
            0 | PYREAL => None,
            // Without its definition, the client couldn't say what things cost, and they shouldn't
            // cost pyreals instead.
            class => match definitions.get(&class) {
                None => return Err(format!("there's no item {class} to pay with")),
                // They could have something in them.
                Some(pack) if pack.items_capacity.is_some() => {
                    return Err(format!("nobody can pay with a pack, such as {class}"));
                }
                Some(currency) => Some(currency.clone()),
            },
        };
        let mut goods = Vec::new();
        let mut unknown = Vec::new();
        for class in self.goods {
            // There can't be so many that the IDs run out, but if they do, the
            // rest isn't for sale.
            match definitions.get(&class).cloned().zip(ids.0.next()) {
                Some((definition, id)) => goods.push(Good { id, definition }),
                None => unknown.push(class),
            }
        }
        let shop = Shop {
            kinds: ItemType::from_bits_retain(self.kinds),
            min_value: self.min_value,
            max_value: self.max_value,
            buy_rate: self.buy_rate,
            sell_rate: self.sell_rate,
            currency,
            goods,
        };
        Ok((shop, unknown))
    }
}

/// TODO: This is temporary, like the NPC that has it. The rates are those of
/// Shopkeeper Renald the Elder (0x7A9B4021, class 718), who also sold apples, flour,
/// water and baking pans, in the retail captures from January 2017, such as
/// Thistledown's from the 15th. ACE-World has the same rates for that vendor.
pub(crate) fn temporary() -> ShopRecord {
    ShopRecord {
        kinds: (ItemType::FOOD | ItemType::CONTAINER).bits(),
        min_value: 0,
        max_value: 100_000,
        buy_rate: 0.9,
        sell_rate: 1.35,
        currency: 0,
        goods: vec![
            258,  // Apple
            259,  // Bread
            166,  // Sack
            4761, // Flour
            4746, // Water
            4754, // Baking Pan
            // Retail's healers sold these.
            377, // Potion of Healing
            378, // Stamina Potion
            379, // Mana Potion
            628, // Handy Healing Kit
            // The archmages in ACE-World sell these.
            15268, // Foci of Enchantment
            15269, // Foci of Artifice
            15270, // Foci of Verdancy
            15271, // Foci of Strife
            // The Academy Quartermaster in ACE-World sells this bow.
            TRAINING_SHORTBOW,
            // Nobody sells these there, but bowyers sell others for 1 pyreal.
            TRAINING_ARROW,
            // Shopkeeper Renald sells these in ACE-World.
            UST,
            // Shopkeeper Renald the Elder sells the first of these in ACE-World, and Gemm the
            // Smith both.
            513, // Plain Lockpick
            514, // Excellent Lockpick
        ],
    }
}

/// What the first five scriveners near Holtburg sell, in retail's order. In the captures from
/// January 2017, the first three had a focus or two and all scrolls of level I of their schools: 57,
/// 55 and 131. The Journeyman had those of level III, and some without a level. The others can be
/// added here once their spells work. What the nine for levels II to IV sell is in `npcs`: they had
/// 45 scrolls of Item and War Magic, 35 of War Magic, 55 of Life Magic or 131 of Creature
/// Enchantment.
pub(crate) const ITEM_AND_WAR: [u32; 24] = [
    15269, // Foci of Artifice
    15271, // Foci of Strife
    1588,  // Aura of Blood Drinker Self
    1880,  // Aura of Defender Self
    1885,  // Aura of Heartseeker Self
    1896,  // Aura of Hermetic Link Self
    28002, // Aura of Spirit Drinker Self
    1895,  // Aura of Swift Killer Self
    1552,  // Scroll of Blade Bane
    1589,  // Scroll of Blood Loather
    1879,  // Scroll of Brittlemail
    1887,  // Scroll of Impenetrability
    1891,  // Scroll of Lure Blade
    1894,  // Scroll of Strengthen Lock
    1898,  // Scroll of Weaken Lock
    1638,  // Scroll of Acid Stream
    1569,  // Scroll of Flame Bolt
    8920,  // Scroll of Flame Streak
    21302, // Scroll of Flame Arc I
    1639,  // Scroll of Force Bolt
    1573,  // Scroll of Frost Bolt
    1640,  // Scroll of Lightning Bolt
    1641,  // Scroll of Shock Wave
    1642,  // Scroll of Whirling Blade
];
pub(crate) const LIFE: [u32; 16] = [
    15270, // Foci of Verdancy
    1549,  // Scroll of Armor Other
    1550,  // Scroll of Armor Self
    1554,  // Scroll of Harm Other
    1555,  // Scroll of Heal Other
    1556,  // Scroll of Heal Self
    1778,  // Scroll of Imperil Other
    1785,  // Scroll of Revitalize Self
    1577,  // Scroll of Fire Protection Self
    1578,  // Scroll of Fire Vulnerability Other
    1857,  // Scroll of Fester Other
    1658,  // Scroll of Regenerate Self
    1859,  // Scroll of Drain Health Other I
    1862,  // Scroll of Health to Mana Self
    1872,  // Scroll of Stamina to Health Self
    1874,  // Scroll of Stamina to Mana Self
];
pub(crate) const CREATURE: [u32; 7] = [
    15268, // Foci of Enchantment
    1776,  // Scroll of Focus Self
    1559,  // Scroll of Weakness Other
    1837,  // Scroll of Willpower Self
    1584,  // Scroll of Invulnerability Other
    1585,  // Scroll of Invulnerability Self
    3725,  // Scroll of Magic Yield Other
];

/// For the Scrivener of Void Magic, who had levels I to IV of eight spells, and III and IV of
/// Nether Blast.
pub(crate) const VOID: [u32; 9] = [
    43173, // Foci of Shadow
    43310, // Scroll of Nether Bolt
    43302, // Scroll of Nether Arc
    43318, // Scroll of Nether Streak
    43286, // Scroll of Corrosion
    43294, // Scroll of Corruption
    43320, // Scroll of Destructive Curse
    43329, // Scroll of Festering Curse
    43338, // Scroll of Weakening Curse
];

/// For the Journeyman Scrivener of Item Magic.
pub(crate) const ITEM: [u32; 9] = [
    15269, // Foci of Artifice
    2783,  // Aura of Blood Drinker Self III
    2903,  // Scroll of Lifestone Recall
    20618, // Scroll of Lifestone Tie
    1564,  // Scroll of Portal Recall
    1565,  // Scroll of Primary Portal Tie
    20619, // Scroll of Secondary Portal Tie
    20620, // Scroll of Primary Portal Recall
    20621, // Scroll of Secondary Portal Recall
];

/// For the Scrivener of Item Magic, who had those of level IV.
pub(crate) const ITEM_IV: [u32; 4] = [
    15269, // Foci of Artifice
    2784,  // Aura of Blood Drinker Self IV
    2904,  // Scroll of Summon Primary Portal I
    20622, // Scroll of Summon Secondary Portal I
];

/// What Novedion the Gem Seller sells, on the terms that he had in all 32 captured windows. He
/// also had seven more such gems, for other kinds of protection, and the orb Benevolent Calm.
pub(crate) fn gem_seller() -> ShopRecord {
    ShopRecord {
        kinds: (ItemType::GEM | ItemType::JEWELRY).bits(),
        min_value: 0,
        max_value: 25_000,
        buy_rate: 0.9,
        sell_rate: 1.35,
        currency: 0,
        goods: vec![
            9426, // Armor Diamond
            9432, // Sharp Topaz
        ],
    }
}

/// What Shopkeeper Renald the Elder sells, in retail's order and on the terms of all 150 captured
/// windows. He had 53 wares there, and what players had sold him. The other 42 are weapons, leather
/// armor, arrows, books, tools, and parts for crafting that don't exist here.
pub(crate) fn shopkeeper() -> ShopRecord {
    let kinds = ItemType::MELEE_WEAPON
        | ItemType::MISSILE_WEAPON
        | ItemType::ARMOR
        | ItemType::CLOTHING
        | ItemType::FOOD
        | ItemType::MISC
        | ItemType::CONTAINER
        | ItemType::USELESS
        | ItemType::WRITABLE
        | ItemType::KEY
        | ItemType::PROMISSORY_NOTE
        | ItemType::CRAFT_FLETCHING_INTERMEDIATE
        | ItemType::TINKERING_MATERIAL;
    ShopRecord {
        kinds: kinds.bits(),
        min_value: 0,
        max_value: 1_000_000,
        buy_rate: 0.9,
        sell_rate: 1.35,
        currency: 0,
        goods: vec![
            115,  // Leather Boots
            119,  // Cowl
            44,   // Buckler
            258,  // Apple
            4761, // Flour
            4746, // Water
            4754, // Baking Pan
            365,  // Parchment
            513,  // Plain Lockpick
            545,  // Reliable Lockpick
            UST,
            // TEMPORARY, until monsters leave cloaks: he had none of his own in the captures. Nobody
            // in Holtburg did. In three of the windows, he had one that a player had sold him.
            PLAIN_CLOAK,
            CHEVRON_CLOAK,
        ],
    }
}

/// What Archmage Cindrue sells, in retail's order and on the terms of all 197 captured windows.
/// There were 109 wares. Better scarabs were only for sale elsewhere.
pub(crate) fn archmage() -> ShopRecord {
    let kinds = ItemType::SPELL_COMPONENTS
        | ItemType::WRITABLE
        | ItemType::CASTER
        | ItemType::PROMISSORY_NOTE
        | ItemType::MANA_STONE;
    ShopRecord {
        kinds: kinds.bits(),
        min_value: 0,
        max_value: 1_000_000,
        buy_rate: 0.9,
        sell_rate: 1.35,
        currency: 0,
        goods: vec![
            691,   // Lead Scarab
            689,   // Iron Scarab
            686,   // Copper Scarab
            688,   // Silver Scarab
            20631, // Prismatic Taper
            8180,  // Evaporate All Magic Other
            8181,  // Extinguish All Magic Other
            8182,  // Cleanse All Magic Other
            2621,  // Trade Note (100)
            2622,  // Trade Note (500)
            2623,  // Trade Note (1,000)
            2624,  // Trade Note (5,000)
            2625,  // Trade Note (10,000)
            2626,  // Trade Note (50,000)
            2627,  // Trade Note (100,000)
            20628, // Trade Note (150,000)
            20629, // Trade Note (200,000)
            TRADE_NOTE, 8976, // Holtburg Portal Gem
        ],
    }
}

/// What Jeeves sells, from ACE World alone: no capture shows him. There, he has 200 more wares, and
/// also buys things for twice their value, which can't be right. Here, he buys nothing.
pub(crate) fn jeeves() -> ShopRecord {
    ShopRecord {
        kinds: 0,
        min_value: 0,
        max_value: 0,
        buy_rate: 0.0,
        sell_rate: 1.0,
        currency: 0,
        goods: vec![HENNACIN_DYE_POT, LAPYAN_DYE_POT],
    }
}

/// The shop of one of the scriveners, who sells `goods`. All of them had these terms, whenever their
/// windows opened in the captures. A scroll of level I is worth 1 pyreal, so it costs 50.
pub(crate) fn scrivener(goods: &[u32]) -> ShopRecord {
    ShopRecord {
        kinds: (ItemType::MISC | ItemType::WRITABLE | ItemType::PROMISSORY_NOTE).bits(),
        min_value: 0,
        max_value: 100_000,
        buy_rate: 0.5,
        sell_rate: 50.0,
        currency: 0,
        goods: goods.to_vec(),
    }
}

/// What Ianto sells. In the captures, all his windows had these terms, and also three reduction tools,
/// two layering tools and a kit for weapons, which are left out here.
pub(crate) fn ianto() -> ShopRecord {
    ShopRecord {
        kinds: 0,
        min_value: 0,
        max_value: 100_000,
        buy_rate: 1.0,
        sell_rate: 1.0,
        currency: TRADE_NOTE,
        goods: vec![ARMOR_TAILORING_KIT],
    }
}

/// What Asenala sells. In the captures, all 59 of her windows had these terms, and also the essences
/// of six more golems, which are left out here.
pub(crate) fn asenala() -> ShopRecord {
    let kinds = ItemType::MISC
        | ItemType::GEM
        | ItemType::CASTER
        | ItemType::MANA_STONE
        | ItemType::MAGIC_WIELDABLE;
    ShopRecord {
        kinds: kinds.bits(),
        min_value: 0,
        max_value: 1_000_000,
        buy_rate: 0.9,
        sell_rate: 20.0,
        currency: 0,
        goods: vec![MUD_GOLEM_ESSENCE],
    }
}

/// The columns of both tables, apart from `temporary`.
const VENDORS: [(&str, Column); 7] = [
    ("class", CLASS),
    ("kinds", Column::Number(0, u32::MAX)),
    ("min_value", Column::Number(0, u32::MAX)),
    ("max_value", Column::Number(0, u32::MAX)),
    ("buy_rate", Column::Real(0, 1)),
    ("sell_rate", Column::Real(1, MAX_RATE as i32)),
    ("currency", CLASS),
];
const GOODS: [(&str, Column); 3] = [
    ("vendor", CLASS),
    ("item", Column::Number(0, u32::MAX)),
    ("place", Column::Number(0, u32::MAX)),
];

/// The tables, with the shops of these NPCs as temporary rows. Temporary goods that a vendor
/// doesn't have anymore are gone.
pub(crate) fn schema(prefix: Option<&str>, npcs: &[NpcRecord]) -> String {
    let shops = npcs
        .iter()
        .filter_map(|npc| npc.shop.as_ref().map(|shop| (npc.class, shop)));
    let vendors = shops.clone().map(|(class, shop)| {
        let ShopRecord {
            kinds,
            min_value,
            max_value,
            buy_rate,
            sell_rate,
            currency,
            ..
        } = shop;
        format!(
            "{class}, {kinds}, {min_value}, {max_value}, {buy_rate:?}, {sell_rate:?}, {currency}"
        )
    });
    let sold = shops.clone().flat_map(|(class, shop)| {
        let goods = shop.goods.iter();
        goods.map(move |item| format!("({class}, {item})"))
    });
    let sold = sold.collect::<Vec<_>>().join(", ");
    let goods = shops.flat_map(|(class, shop)| {
        let goods = shop.goods.iter().enumerate();
        goods.map(move |(place, item)| format!("{class}, {item}, {place}"))
    });
    let [vendors, goods] = [vendors.collect::<Vec<_>>(), goods.collect()];
    let of_goods = table_name(prefix, "vendor_goods");
    let [vendors, goods] = [
        table(&table_name(prefix, "npc_vendors"), &VENDORS, 1, &vendors),
        table(&of_goods, &GOODS, 2, &goods),
    ];
    format!(
        "{vendors} {goods} DELETE FROM {of_goods} WHERE temporary = 1 AND (vendor, item) NOT IN (VALUES {sold});"
    )
}

/// An expression: the `ShopRecord` of the class that `class` is, as JSON, or
/// null.
pub(crate) fn select(prefix: Option<&str>, class: &str) -> String {
    let [vendors, goods] = ["npc_vendors", "vendor_goods"].map(|name| table_name(prefix, name));
    let fields = VENDORS[1..]
        .iter()
        .map(|(name, _)| format!("'{name}', v.{name}"));
    let fields = fields.collect::<Vec<_>>().join(", ");
    format!(
        "json((SELECT json_object({fields}, 'goods', json((SELECT json_group_array(item) FROM (SELECT item FROM {goods} WHERE vendor = {class} ORDER BY place, item)))) FROM {vendors} v WHERE v.class = {class}))"
    )
}
