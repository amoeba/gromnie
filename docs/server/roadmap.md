# gromnie-server: roadmap

Plans for mechanics that take several steps. So far, that's only loot.

**A phase in here isn't a decision to build it, and nothing in here is scheduled.**
[`mechanics.md`](mechanics.md) says what's in scope, and only the maintainer changes that.

## Loot

**Random loot is planned for a later phase of the project** (the maintainer's decision of
2026-12-27). Phases 3 to 5, 7 and 8 below are random loot. Of those, 3, 4 and 7 are in scope since
2026-12-29, for tier 1 only, and so is one chest of phase 5. All of these are done. Don't start the others
until the maintainer says so. The recommendations in them are for
when that time comes. Phases 1 and 6 aren't random loot, and are done too.

Written on 2026-12-27.

Where a claim is from:

| Mark | Source |
| --- | --- |
| **C** | Retail captures of January 2017: 207 of them, from three servers, unless it says otherwise |
| **T** | Retail's treasure table, as it came with GDLE (`treasureTables.json`). It only has tiers 1 to 6, so it's older than the captures. That it's Turbine's own is a conclusion from GDLE's code, which reads it from a packed file with fields that nobody could name |
| **A** | ACE's code or ACE World. For loot, much of that was worked out by its authors from players' logs |
| **W** | The wikis loresraat.org and drunkenfell.com |

### How it worked in retail

- **Two kinds of loot.** *Trophies* are fixed: this monster leaves that item with this chance.
  *Random treasure* is made up on the spot. Trophies aren't part of the treasure system (W, A).
- **Treasure types.** Each monster and most chests have one. It gives a tier, how many plain
  items, magic items and mundane things there are, and how likely each kind is (T, A).
- **Tiers** go from 1 to 8 and decide how good things are. Stronger monsters mostly have higher
  ones, but it's set for each monster, and doesn't follow from its level (A, W).
- **A random item** gets its class first, then a material, workmanship, color, gems, damage or
  armor level, burden, value and what's needed to wield it. Magic items also get spells, mana
  and an Arcane Lore requirement (T, A).
- **Mundane things** are pyreals, food, potions, healing kits, lockpicks, peas (spell components) and
  mana stones. Nothing about them is random but which one it is, and how many pyreals (T, A).

**How well the rules fit.** In 3,909 corpses of monsters with the Drudge Skulker's treasure
type, on all nine servers, there were this many of each kind per 100 corpses:

| | Weapons | Armor | Scrolls | Clothing | Jewelry | Gems | Tableware | Summoning essences | Each mundane kind |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Captured (C) | 65 | 66 | 32 | 21 | 20 | 13 | 10 | 22 | 8 to 9 |
| ACE's rules (A) | 75 | 75 | 45 | 23 | 23 | 15 | 13 | 30 | 8 |

- **Workmanship** also fits, for tiers 1 to 6 (C, T).
- **What doesn't fit:** retail's corpses had fewer items. With this type, it was always one plain item
  instead of one or two. With the Mud Golem's, it was one magic item instead of two or three. With
  these numbers, all kinds fit. An earlier count had taken tableware for weapons.
- **What isn't confirmed:** ACE's formula for an item's value. In a quick
  check of 80 plain weapons, only 22 had a value that ACE's could give. Mana and Arcane Lore are checked for
  tier 1, where a third of the items need less Arcane Lore: see [`ace-differences.md`](ace-differences.md).

**What changed over the years (W).** The system is from before 2004 and was redone that year.
Later, level 7 spells, tier 7 and tier 8 came. The captures are from after all of that,
so T is right only where they agree with it.

### Where we are

| Part of loot | Retail | We have | Gap |
| --- | --- | --- | --- |
| Fixed drops | Each with a chance (A) | The same: each row of `monster_drops` has a chance (`monsters.rs`, `leaves`) | A Muddy Towel, a Whole Chicken |
| Random treasure | See above | The mundane part for tier 1, twelve classes of plain items, five of magic ones, and scrolls | More plain and magic items, higher tiers, ten kinds of food and potions |
| Coins | Tier 1: 5 to 50 (C, A) | The same, as part of random treasure (`treasure.rs`) | Higher tiers |
| Corpses of monsters | The killer opens it first. Everyone can after it was closed, or 2 minutes. Gone after 5 (C, A) | The same (`world/corpses.rs`) | Corpses with rare items |
| Sharing in a fellowship | Two fellows may open each other's kills if both have the option on. They read about it when someone joins (C) | The same (#517) | Corpses with rare items |
| Corpses of players | The owner opens it first, or whoever has a permission (`/permit`, C) | The owner, and who killed a Player Killer (`corpses.rs`, `items/losses.rs`). `/permit` and `/consent` (#411) | |
| Chests with a key | New contents with each key (C) | The Pathwarden chest, always with the same eight items (`chests.rs`) | Random contents |
| Open chests | 2 to 4 random items (78 looks, C). After someone took something, they get more, about every 10 minutes (C, A) | One in the Cave of Alabree, with random treasure of tier 1 (`chests.rs`, `world/chests.rs`) | More plain and magic items, tier 2, more chests |
| Picking locks | Skill, lockpicks with uses, chance shown when examining. 508 picked, 316 failed (C) | A door and a sarcophagus in the Holtburg Dungeon, and three lockpicks (`lockpicks.rs`) | Other locks and lockpicks |
| Items on the ground | No random loot, since a patch took it away (W) | Those of Brogord's Axe (`items/placements.rs`) | None |
| Quest rewards | Fixed items (C) | The same (`npc_emotes.rs`) | None for loot |
| Items with values of their own | Everything that's random about it | Value, burden, color, armor level, damage, damage variance, damage modifier, speed, melee defense, attack skill, material, workmanship, spells and what they need, Mana Conversion, how much mana fits and how much is left (`items/own.rs`) | Protections, gems, wield requirements |
| Wield requirements | Mostly a weapon skill of 250 or more, or level 150 from tier 7 on (C) | Level, a skill with or without spells, or an attribute, for four items (`items/requirements.rs`) | Values of their own for each item |
| Spells on items | On most of the examined ones (C), using up their mana | On the Pathwarden armor, robe and trinket: examining shows them, they use up mana, a mana charge or a mana stone fills it up, and all of their spells work. In scope since 2026-12-27 for items that are always the same. Also on five classes of items that monsters leave, different each time: see phase 7. Mana stones drain items since 2026-12-31 | More classes and spells |
| Selling it | Each vendor takes some kinds of items (C, A) | Vendors buy it by its own value, if they take that kind (`items/deals.rs`) | What each vendor takes |
| Salvage | From anything with workmanship (C) | From items of steel and pine (`salvage.rs`). Tinkering also takes granite and fire opal (`tinkering.rs`), which no loot is made of | Other materials |

The messages for opening, looking and taking are all there, and so are those about items' mana.

### Phases

Each one is useful alone. The last column marks those that need a decision by the maintainer,
mostly because random loot is for later, or because they touch something else that
`mechanics.md` calls undecided.

| # | Phase | Size | Needs | Decision |
| --- | --- | --- | --- | --- |
| 1 | Drops with a chance: done (#555) | Small, 1 PR | #410 | |
| 2 | Sharing loot in a fellowship: done (#517) | Small, 1 PR | | |
| 3 | Mundane treasure, tier 1: done | Medium, 1 PR | 1 | |
| 4 | Random plain items, tier 1: done | Large, 3 PRs | 3 | Decided |
| 5 | Open chests that refill: done for one, with tier 1 | Medium, 1 PR | 3, better with 4 | Decided |
| 6 | Picking locks: done (#579) | Medium, 1 PR | | |
| 7 | Magic items: done with five classes, and with mana stones | Large, 4 to 5 PRs | 4, more spells | Decided |
| 8 | A higher tier | Medium, 2 PRs | 4, a stronger monster | Yes |
| 9 | Cloaks | Small, 1 PR | 7, [cloaks](mechanics.md#cloaks) that work | Wanted, but put off on 2026-12-31 |

#### 1. Drops with a chance

Done in #555. Most chances of trophies are ACE World's. Counted at the first look into each corpse, on
all nine servers:

| Monster | Corpses | With pyreals, and how many | Trophies, and ACE World's chance |
| --- | --- | --- | --- |
| Drudge Skulker | 307 | 36, 8 to 48 | 29 Peppermint Sticks (10%), 7 Drudge Charms (2%), 6 Academy Stamps (3%) |
| Shreths, both kinds | 185 | 16, 7 to 50 | 4 and 4 of the two kinds of Little Green Seeds (1% each) |
| Mud Golem | 54 | 27, 8 to 48 | 4 Mud Golem Hearts (5%), 1 Muddy Towel (3%), no Pyreal Mote (0.5%) |
| Mud Golem Sludge Lord | 9 | 5, 10 to 48 | 1 Mud Golem Heart (5%), the others as for the Mud Golem |
| Small Shadow Child | 45 | 1, 19 | 7 Dark Specks (1%, so here it's the captured 7 of 45) |
| Small Fledgling Mukkir | 31 | 1, 40 | None, nor in ACE World |
| Chicken | 26 | 0 | 20 Chickens (75%), no Whole Chicken (5%) |
| The Chicken | 5 | 0 | None, nor in ACE World |
| Tan Rat | 1 | 0 | No Tan Rat Tail (15%) |

- **Left out:** what trophies are for, such as NPCs who collect them, the Muddy Towel and the Whole
  Chicken.
- **Pyreals** are part of random treasure, so they come from phase 3 now.

#### 2. Sharing loot in a fellowship

Done in #517. Corpses with rare items, which retail didn't share (A), are left out until there are any.

#### 3. Mundane treasure

Done, for tier 1: see [Random treasure](mechanics.md#random-treasure). The numbers are captured, and
fit T. Pyreals are part of it now, and so are lockpicks, as there are locks to pick since phase 6.

- **How it's stored:** treasure types and lists of chances are tables in the world database, and how many
  things there are is such a list too. Phase 4 adds lists for plain items.
- **Left out:** ten kinds of food and potions, Coalesced Mana, and splitting peas.

#### 4. Random plain items, tier 1

- **Players notice:** each corpse is a surprise: weapons and armor that differ in material, damage or armor
  level, workmanship, color and value. There's something to compare, sell and salvage.
- **Evidence:** kinds, materials and workmanship (T, C agrees). Damage and armor level (A, from players' logs,
  C agrees). Colors of metal armor, burden and the number of items (C). No source has a formula for the value that fits,
  so that's our own fit to C.
- **Data:** materials and colors by tier; which classes can come out: twelve, not the
  hundreds that retail had. More keys in `own_values`.
- **PRs:** the lists, and a Chainmail Girth with all of it: done, see [Plain items](mechanics.md#plain-items).
  Weapons (Light Crossbow, Spine Glaive, War Axe), armor and clothes (Studded Leather Girth, Chainmail
  Leggings and Breastplate, Steel Toed Boots, Cloth Gloves, Shoes, Doublet): done as well, and the plain Staff
  with the first PR of phase 7.
- **Leaves out:** spells, gems on items, jewelry's use, summoning essences (only vendors and new characters have them), tableware.
  Those corpses get fewer items, rather than something else instead.
- **Decided on 2026-12-29:** ACE's formulas where they fit the captures, and otherwise the captured numbers. The value
  is our own fit, and marked as that. The number of items is the captured one. Each class is as likely as in
  retail, and the ones that are missing leave nothing. The two fixed items of #410 are gone since
  2026-12-31: Drudge Skulkers only leave trophies and random treasure.

#### 5. Open chests that refill

Done for one chest, with tier 1: see
[A chest that fills up again](mechanics.md#a-chest-that-fills-up-again).

- **Evidence:** 78 looks into chests of three classes with the same treasure type show how many things of which
  kinds were in them (C). That they keep what's left and get more in front of it is captured too. The 10 minutes
  are A, and fit C.
- **Decided on 2026-12-29:** one chest in the Cave of Alabree, with the treasure of tier 1 that's there, as tier 2
  belongs to phase 8. It's still empty about half of the time, as
  most classes of items and most of their spells are missing.
- **Then:** its treasure type in ACE World is 457, which has the same lists as 459, but tier 2. So with phase 8,
  only its row in `chest_refills` has to change.
- **Left out:** the cave's other three chests. One of them doesn't fit its treasure type: it had 15 weapons in 13
  looks, and by T and A it can't have any. Also chests that give things of quests, and those of casinos.

#### 6. Picking locks

Done in #579, for a door and a chest: see [Locks](mechanics.md#locks). What a lockpick adds is ACE
World's number, which fits 833 uses in the captures.

- **Left out:** keys that others can make.

#### 7. Magic items

- **Players notice:** most of retail's better loot: items with spells that work while worn, use up
  mana, and need Arcane Lore. Mana stones get their use, and scrolls come as loot.
- **Evidence:** which spells at which tier (T), 5,702 examined ones of tier 1 (C), the formulas (A). Mana, spellcraft and
  Arcane Lore are checked against those, for tier 1.
- **Data:** spells and mana of single items: done, in `own_values` (`items/own.rs`).
- **PRs:** spells and requirements on items; mana that runs out; mana stones; magic items as loot;
  scrolls as loot, which is done: see [Plain items](mechanics.md#plain-items). Magic items as loot are done too, for
  a Light Crossbow, a War Axe, a Chainmail Girth, a Doublet and a Staff: see [Magic items](mechanics.md#magic-items).
- **Leaves out:** cantrips, items that cast on others apart from the Staff, imbues (part of tinkering).
- **Decided on 2026-12-29:** random items may have spells of levels I to III, as in the captures, as far as the
  server has them already. If an item would have another one, there's nothing instead. So this gets better with each
  spell that Spellcasting adds. Items that are always the same are in since 2026-12-27, with the
  spells that they had in retail.

#### 8. A higher tier

- **Players notice:** a stronger monster has visibly better loot, some of which they can't wield yet.
- **Evidence:** T up to tier 6, and between 100 and 1,100 captured items for each of tiers 2 to 6 (C).
- **Data:** rows for one more tier. What someone needs to wield an item, which is new for all
  items.
- **PRs:** wield requirements, if they aren't there yet (they're in scope on their own since 2026-12-28); tier 3, where about one examined item in four has them (C).
- **Leaves out:** the tiers in between, unless they're only rows.
- **To decide:** which monster? That belongs to Monsters. *Recommended: wait until there's one of
  level 40 or more.*

#### 9. Cloaks

- **Players notice:** now and then, a monster or a chest leaves a cloak.
- **Evidence:** 1,711 examined cloaks from corpses (C): highest levels by tier, effects, sets and looks. How often there's a cloak at
  all is from ACE (A). All numbers are in [Cloaks as loot, later](mechanics.md#cloaks-as-loot-later).
- **Data:** the rolls are there already, as 1% of magic items, and leave nothing. Cloaks also need values of their own for their set
  and effect, if more than the two examples come.
- **Changes:** Shopkeeper Renald the Elder, who sells cloaks until then, stops doing so.
- **Decided on 2026-12-31:** not yet, but it's wanted. What's missing is also in [`left-out.md`](left-out.md#loot).
- **To decide:** what a roll for a Shroud of Darkness or a ring leaves, as the server has neither. *Recommended: nothing, as
  for other missing spells.*

### What it costs the database

Contents are only stored when somebody opens a corpse. By the code, not measured, that's 12 to 20
written rows for a corpse with three items. Cloudflare's free plan has 100,000 a day, so about
5,000 corpses. Size isn't a problem. What could be is the script that fills the world database,
which was too long for D1 once before. That's one more reason for a dozen classes instead of hundreds.

### What these phases leave out

| What | Why |
| --- | --- |
| Rare items | One in 2,500 kills of monsters above one's level (A, W), and about 290 items, many with effects of their own. Hardly anyone here would ever see one |
| Tiers 7 and 8, with item sets, ratings and epic cantrips | For levels 150 and 180. T doesn't have them, so all numbers would be ACE's |
| Aetheria, and summoning essences as loot | Each is a mechanic of its own. Loot is only where they came from. Players get their essences from vendors, or start with one |
| Armor of societies, slag for Olthoi players, casinos | They need societies, more play for Olthoi, or gambling |
| "Quality" of a treasure type | Nobody knows exactly what it did |
| Loot lying around | Retail took it away itself (W) |
| Limits on farming | The maintainer doesn't want any, for crafting or for monsters |
