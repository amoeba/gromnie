# gromnie-server: roadmap

Plans for mechanics that take several steps. So far, that's only loot.

**A phase in here isn't a decision to build it, and nothing in here is scheduled.**
[`mechanics.md`](mechanics.md) says what's in scope, and only the maintainer changes that.

## Loot

**Random loot is planned for a later phase of the project** (the maintainer's decision of
2026-12-27). Phases 3 to 5, 7 and 8 below are random loot, so
don't start any of them until the maintainer says so. The recommendations in them are for
when that time comes. Phases 1 and 6 aren't random loot, and are in scope since 2026-12-28.
Phase 1 is done.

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

**How well the rules fit.** In 521 corpses of monsters with the Drudge Skulker's treasure
type, there were this many of each kind per 100 corpses:

| | Weapons | Armor | Scrolls | Clothing | Jewelry | Gems | Tableware | Summoning essences | Each mundane kind |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Captured (C) | 74 | 69 | 35 | 24 | 14 | 11 | 1 | 22 | 5 to 9 |
| ACE's rules (A) | 75 | 75 | 45 | 23 | 23 | 15 | 13 | 30 | 8 |

- **Workmanship** also fits, for tiers 1 to 6 (C, T).
- **What doesn't fit:** retail's corpses had fewer items, 3.1 on average instead of 3.5, and
  almost no tableware. Some other treasure types are further off. Nobody knows why.
- **What isn't confirmed:** ACE's formulas for an item's value, mana and Arcane Lore. In a quick
  check of 80 plain weapons, only 22 had a value that ACE's could give.

**What changed over the years (W).** The system is from before 2004 and was redone that year.
Later, level 7 spells, tier 7 and tier 8 came. The captures are from after all of that,
so T is right only where they agree with it.

### Where we are

| Part of loot | Retail | We have | Gap |
| --- | --- | --- | --- |
| Fixed drops | Each with a chance (A) | The same: each row of `monster_drops` has a chance (`monsters.rs`, `leaves`) | A Muddy Towel, a Whole Chicken |
| Random treasure | See above | None, only two captured items that every Drudge Skulker leaves (#410) | All of it |
| Coins | Tier 1: 5 to 50 (A); 5 to 185, half of them up to 32 (C) | As many and as often as in the captures: 8 to 48 from a Drudge Skulker, in 14 of 107 corpses. A later count of all servers gave 36 of 307 (C) | They don't depend on a treasure type yet |
| Corpses of monsters | The killer opens it first. Everyone can after it was closed, or 2 minutes. Gone after 5 (C, A) | The same (`world/corpses.rs`) | Corpses with rare items |
| Sharing in a fellowship | Two fellows may open each other's kills if both have the option on. They read about it when someone joins (C) | The same (#517) | Corpses with rare items |
| Corpses of players | The owner opens it first, or whoever has a permission (`/permit`, C) | The owner, and who killed a Player Killer (`corpses.rs`, `items/losses.rs`). `/permit` and `/consent` (#411) | |
| Chests with a key | New contents with each key (C) | The Pathwarden chest, always with the same eight items (`chests.rs`) | Random contents |
| Open chests | 2 to 4 random items (90 looks, C). They refill after 10 minutes (A) | None. Those in houses only keep what players put in | All of it |
| Picking locks | Skill, lockpicks with uses, chance shown when examining. 66 picked, 41 failed (C) | None. A chest's difficulty is stored and shown | All of it. In scope since 2026-12-28 |
| Items on the ground | No random loot, since a patch took it away (W) | Those of Brogord's Axe (`items/placements.rs`) | None |
| Quest rewards | Fixed items (C) | The same (`npc_emotes.rs`) | None for loot |
| Items with values of their own | Everything that's random about it | Value, armor level, damage, melee defense, attack skill, material, workmanship, the mana that's left (`items/own.rs`) | Color, burden, speed, variance, protections, gems, wield requirements, spells, how much mana fits |
| Wield requirements | Mostly a weapon skill of 250 or more, or level 150 from tier 7 on (C) | Level, a skill with or without spells, or an attribute, for four items (`items/requirements.rs`) | Values of their own for each item |
| Spells on items | On most of the examined ones (C), using up their mana | On the Pathwarden armor, robe and trinket: examining shows them, they use up mana, a mana charge fills it up, and all of their spells work. In scope since 2026-12-27 for items that are always the same | Mana stones |
| Selling it | Each vendor takes some kinds of items (C, A) | Vendors buy it by its own value, if they take that kind (`items/deals.rs`) | What each vendor takes |
| Salvage | From anything with workmanship (C) | From items of steel and pine (`salvage.rs`) | Other materials |

The messages for opening, looking and taking are all there, and so are those about items' mana.

### Phases

Each one is useful alone. The last column marks those that need a decision by the maintainer,
mostly because random loot is for later, or because they touch something else that
`mechanics.md` calls undecided.

| # | Phase | Size | Needs | Decision |
| --- | --- | --- | --- | --- |
| 1 | Drops with a chance: done (#555) | Small, 1 PR | #410 | |
| 2 | Sharing loot in a fellowship: done (#517) | Small, 1 PR | | |
| 3 | Mundane treasure | Medium, 1 to 2 PRs | 1 | Yes |
| 4 | Random plain items, tier 1 | Large, 3 to 4 PRs | 3 | Yes |
| 5 | Open chests that refill | Medium, 1 to 2 PRs | 3, better with 4 | Yes |
| 6 | Picking locks | Medium, 1 to 2 PRs | Better with 5 | In scope since 2026-12-28 |
| 7 | Magic items | Large, 4 to 5 PRs | 4, more spells | Yes |
| 8 | A higher tier | Medium, 2 PRs | 4, a stronger monster | Yes |

#### 1. Drops with a chance

Done in #555. How often there are pyreals is from the captures, and most chances of trophies are ACE
World's. Counted at the first look into each corpse, on all nine servers:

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
- **Pyreals** are part of random treasure, so phase 3 replaces these.

#### 2. Sharing loot in a fellowship

Done in #517. Corpses with rare items, which retail didn't share (A), are left out until there are any.

#### 3. Mundane treasure

- **Players notice:** corpses also hold crude healing kits, food, potions, peas or mana stones, a
  bit differently each time.
- **Evidence:** the best of all phases: which kinds (T, and C agrees), which item of each kind at
  each tier (T).
- **Data:** treasure types and the chances of each kind and item, as tables in the world database, for tier 1.
  About ten items. The roll itself, which 4 and 5 use too.
- **Leaves out:** lockpicks until 6. Mana stones and peas can only be sold at first: the
  maintainer left filling up mana with stones out for now, and splitting peas is a recipe that we
  don't have.
- **To decide:** when to start with random loot, which is for later, and with which tiers.
  *Recommended: only tier 1, as T has the numbers.*

#### 4. Random plain items, tier 1

- **Players notice:** each corpse is a surprise: weapons and armor that differ in material, damage or armor
  level, workmanship, color and value. There's something to compare, sell and salvage.
- **Evidence:** kinds, materials, colors and workmanship (T, C agrees). Damage and armor level (A, from
  players' logs), which can be checked against 143 weapons and 230 pieces of armor (C). Missing: a formula for the value that fits.
- **Data:** materials and colors by tier; which classes can come out: a dozen, not the
  hundreds that retail had. More keys in `own_values`, at least color and burden.
- **PRs:** colors and burden of single items; weapons; armor and clothes; perhaps jewelry.
- **Leaves out:** spells, gems on items, jewelry's use, summoning essences (they'd need pets), tableware.
  Those corpses get fewer items, rather than something else instead.
- **Replaces** the two fixed items of #410, unless they should stay for testing.
- **To decide:**
  1. ACE's formulas where nothing else is known? *Recommended: yes, marked as ACE's.*
  2. Items' value: first find out what fits the captures? *Recommended: yes. It decides how much
     money players make.*
  3. The number of items: ACE's rules or the captured average? *Recommended: the captured counts
     of the Skulker's type, as they're measured.*
  4. Which classes? *Recommended: those that the captured Skulkers left most.*

#### 5. Open chests that refill

- **Players notice:** a chest in a dungeon that anyone can open, with 2 to 4 random things in it, and that
  is full again some time after it was emptied.
- **Evidence:** the Cave of Alabree, which we have, had four such chests: unlocked, tier 2, and refilled
  after 10 minutes (A). 25 looks into chests of the same four classes show what was in them (C). For
  one class, that doesn't fit its treasure type: it had 15 weapons in 13 looks, and by T and A it can't have any.
  Missing: the time in captures. One player saw another chest still empty after 13.6 minutes.
- **Data:** the treasure type and the time for refilling of a chest class, tier 2 for the tables of
  3 and 4, and the chests' places.
- **Leaves out:** chests that also give things of quests, and those of casinos.
- **To decide:** which chests, as filling them is random loot, which is for later.
  *Recommended: those in the Cave of Alabree.*

#### 6. Picking locks

- **Players notice:** the Lockpick skill does something: they use a lockpick on a locked chest, and
  see their chance when they examine it.
- **Evidence:** texts and 107 tries (C), the curve for the chance (A), which other skills share.
  Missing: what a lockpick adds. ACE's own comment doubts its reading, but the chances shown
  in the captures can settle it.
- **Data:** one or two lockpicks with a bonus and uses, like healing kits; a locked chest with a
  difficulty that can be picked.
- **Doors** too: they're in scope as well.
- **Leaves out:** keys that others can make, practice for the skill.
- **Decided:** it's in scope (the maintainer's decision of 2026-12-28), and doesn't have to wait for 5.

#### 7. Magic items

- **Players notice:** most of retail's better loot: items with spells that work while worn, use up
  mana, and need Arcane Lore. Mana stones get their use, and scrolls come as loot.
- **Evidence:** which spells at which tier (T), about 500 examined ones of tier 1 (C), the formulas (A). Missing: a check of
  mana, spellcraft and Arcane Lore against those.
- **Data:** spells and mana of single items. The mana that's left is in `own_values` already
  (`items/own.rs`).
- **PRs:** spells and requirements on items; mana that runs out; mana stones; magic items as loot;
  scrolls as loot.
- **Leaves out:** cantrips, items that cast on others, imbues (part of tinkering).
- **To decide:** which spells random items may have. *Recommended: only those of level I that
  players can cast here already.* Most of tier 1's spells are others, so this gets better with each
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
| Aetheria, cloaks, summoning essences | Each is a mechanic of its own. Loot is only where they came from |
| Armor of societies, slag for Olthoi players, casinos | They need societies, more play for Olthoi, or gambling |
| "Quality" of a treasure type | Nobody knows exactly what it did |
| Loot lying around | Retail took it away itself (W) |
| Limits on farming | The maintainer doesn't want any, for crafting or for monsters |
