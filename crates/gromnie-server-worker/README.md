# gromnie-server-worker

The gromnie server on Cloudflare Workers. Each client's UDP flow invokes the
worker, which relays its datagrams to one Durable Object. That object runs every
connection and has the world, so players can meet. Accounts and characters are
in D1.

The world is only in memory: when the object restarts, for example because of a
deploy, everyone has to log in again and fellowships end.

Build it first:

```bash
cargo install worker-build@0.9.0
worker-build --release --panic-unwind
```

## Run it on Cloudflare

See the comments in [`wrangler.toml`](wrangler.toml) for the databases. Public
UDP traffic also needs a
[Spectrum application](https://developers.cloudflare.com/spectrum/how-to/route-traffic-to-a-worker/)
on a paid zone.

## Run it on your own machine

[workerd](https://workerd.dev) is the open source runtime of Cloudflare Workers:

```bash
mkdir -p data
npx workerd serve --experimental --verbose workerd.capnp --directory-path=data="$PWD/data"
```

It listens on UDP port 9000 and keeps the databases in `data`. workerd considers
its D1 and on-disk storage experimental, so back that directory up.

If you don't need Cloudflare's runtime, the native `gromnie-server` is simpler.

## What players look like

Until you import what they can choose from, everyone has the plain body of their
heritage and gender. It comes from your own game client, using the native
server:

```bash
cargo run -p gromnie-server -- import-looks "path/to/client_portal.dat" --sql looks.sql
wrangler d1 execute gromnie-world --remote --file looks.sql
```

Do this before anyone creates a character: only characters created after it get the
clothes that they chose. The others have the face, hair, eyes and skin that they chose the
next time they enter the world. The file is made from the game's own, so don't publish it.

## What players see in dungeons

Until you import which rooms can be seen from which, players miss objects in
dungeons, as [mechanics.md](../../docs/server/mechanics.md#dungeons) explains.
The lists come from your own game client too:

```bash
cargo run --release -p gromnie-server -- import-rooms "path/to/client_cell_1.dat" --sql rooms.sql
wrangler d1 execute gromnie-world --remote --file rooms.sql
```

The world reads the lists of a dungeon when someone goes in, and then keeps them,
so do this while nobody plays, or deploy again afterwards. The file is made from
the game's own, so don't publish it. It's about 42 MB. In D1, the lists take 22 MB
and 3,481 rows. Going into a dungeon that nobody visited since the world started
reads one row, or up to 4 for the largest.

## Databases from another version

The world database (`gromnie-world`) has what the server comes with, such as NPCs and
kinds of items. If a new version needs other columns there, it refuses the old
database. Then nobody can log in, and this is in the Worker's log and in the `error`
of its web page:

> the world database is from another version: some of its tables have other columns.
> Delete that database to start with a new one. What characters have isn't in it

The server changed nothing by then. Accounts, characters and all they have are in the
other two databases, `gromnie-auth` and `gromnie-shard`: don't touch those. Replace
only `gromnie-world`:

1. Save what you changed in it or added to it, as that will be gone. This writes all of
   it to a file: `wrangler d1 export gromnie-world --remote --output world.sql`
2. Delete it: `wrangler d1 delete gromnie-world`
3. Create a new one: `wrangler d1 create gromnie-world`
4. Put the new `database_id` under the `WORLD` binding in `wrangler.toml`.
5. Run `wrangler deploy`. The server fills the new database when it starts.
6. Import the [looks](#what-players-look-like) and the
   [rooms](#what-players-see-in-dungeons) again, and make your own changes again.
   The old file doesn't fit the new columns, so don't import all of it.

On your own machine, stop workerd and delete only the file in `data` that has the
world database, with those next to it that have the same name and end in `-wal` or
`-shm`. This finds it:

```bash
grep -rl npc_definitions data
```

## Passwords

Passwords are stored as Argon2id hashes. Each login makes one, which takes about
40 ms of CPU time and holds up everyone else in the world for as long.

Older versions stored passwords as plain text, and this one refuses to use their
databases. To start over, delete the databases for accounts (`gromnie-auth`) and
characters (`gromnie-shard`) and create them again, as in `wrangler.toml`. On
your own machine, delete `data` instead.

## Login tickets

Players can also log in with a ticket that something else signed, such as a website where
they sign in. [experiments.md](../../docs/server/experiments.md#login-tickets) explains
them. To try it, make a key, and keep the file with the private one off Cloudflare:

```bash
cargo run -p gromnie-server -- make-ticket-key ticket.key
```

Put the public key that this prints into `wrangler.toml` as `TICKET_KEY`, and a name for the
server as `TICKET_SERVER`. This makes a ticket, which logs in once within a minute:

```bash
cargo run -p gromnie-server -- make-ticket --key ticket.key --server THAT_NAME \
  --did did:web:me.example.org --create ACCOUNT
```

The DID says who it's for. With `--create`, logging in creates the account if there's none with
that name, and links it to them. Without it, they're refused then. Accounts that already exist
need this first, with the exact name:

```bash
wrangler d1 execute gromnie-auth --remote --command \
  "INSERT OR REPLACE INTO linked_accounts SELECT name, created_at, 'did:plc:THEIR-ID' FROM accounts WHERE name = 'their-account'"
```

To only take tickets, set `PASSWORDS` to `"off"`.

If one of the other variables is wrong, tickets don't work, and the log says why.

## Items

What new characters start with is in
[mechanics.md](../../docs/server/mechanics.md#new-characters). They only have the clothes
that they chose if you imported the [looks](#what-players-look-like) before. Apart from
that and what NPCs, monsters and chests have, only you can create items, one stack at a
time. This gives a character 5 apples, which they see the next time they enter the world:

```bash
wrangler d1 execute gromnie-shard --remote --command \
  "INSERT INTO items (class, amount, owner) SELECT 258, 5, id FROM characters WHERE name = 'Their Character' COLLATE NOCASE ORDER BY id LIMIT 1"
```

These are the items so far, each group in alphabetical order:

Food, potions and ingredients:

- Apple (258)
- Apple Pie (4709)
- Baking Pan (4754)
- Bread (259)
- Cooking Pot (4759) (what's left of a Dye Pot)
- Dough (4760)
- Flour (4761)
- Hennacin Dye Pot (8044), which dyes armor
- Lapyan Dye Pot (8650), the same in another color
- Mana Potion (379)
- Potion of Healing (377)
- Stamina Potion (378)
- Tasty Pudding (27260) (Aun Akuarea gives it)
- Viamont Toast (4745)
- Water (4746)

Tools, money and what holds other items:

- Adept Healing Kit (629)
- Armor Tailoring Kit (41956) (from Ianto)
- Excellent Lockpick (514)
- High-Stakes Gambling Token (44717) (from Monty the Munificent, without any use)
- Handy Healing Kit (628)
- Lesser Mana Stone (2434)
- Minor Mana Stone (27331)
- Mud Golem Essence (48886) (from Asenala, and for new characters with Summoning)
- Plain Lockpick (513)
- Pyreal (273)
- Reliable Lockpick (545)
- Sack (166)
- Salvage (29575) (a full bag of fire opal, which nobody else gives)
- Salvage (33620) (a full bag of granite, from Pathwarden Thorolf)
- Salvage (33621) (a full bag of steel, from Pathwarden Thorolf)
- Salvaged Pine (20990) (a bag from the Ust)
- Salvaged Steel (20993) (a bag from the Ust)
- Storage Key (14436) (from a quest)
- Trade Note (100) (2621)
- Trade Note (500) (2622)
- Trade Note (1,000) (2623)
- Trade Note (5,000) (2624)
- Trade Note (10,000) (2625)
- Trade Note (50,000) (2626)
- Trade Note (100,000) (2627)
- Trade Note (150,000) (20628)
- Trade Note (200,000) (20629)
- Trade Note (250,000) (20630), also for Monty the Munificent and Ianto
- Ust (20646) for salvaging
- Yoroi Girth (42409), what an Armor Tailoring Kit makes of a girth, whose name and look it has

Books and letters:

- A Cryptic Note (14445) (from a quest)
- Book (364), which players can write in
- Guide to Chat (29328)
- Letter From Home (30985 to 30988, 43018 and 43019)
- Letter to Ryndya (30492) (from a quest)
- Parchment (365), which players can write in
- Sir Rylanan's Letter to Sir Tenshin (14439) (from a quest)

Weapons and what they shoot:

- Arrow (31717) for the Training Shortbow
- Atlatl Dart (31715) for the Training Atlatl
- Brogord's Axe (5027) (from a quest)
- Light Crossbow (312) (monsters can leave it)
- Light Training Crossbow (12749)
- Lugian Axe (540) (needs a skill, an attribute or a level)
- Quarrel (31716) for the Light Training Crossbow
- Spine Glaive (31779) (monsters can leave it)
- Throwing Dagger (315)
- Training Atlatl (12746)
- Training Shortbow (12741)
- Training Spadone (41512)
- War Axe (31769) (monsters can leave it)

The 21 training weapons for one hand:

- Bastone (45549)
- Battle Axe (12740)
- Broad Sword (45554)
- Budiaq (45545)
- Cestus (12742)
- Club (45542)
- Dabus (45541)
- Dagger (45538)
- Dirk (12739)
- Hand Axe (45534)
- Handwraps (45557)
- Ken (12747)
- Knife (45537)
- Knuckles (45558)
- Mace (12744)
- Short Sword (45553)
- Spear (45546)
- Staff (45550)
- Stick (12743)
- Trident (12745)
- Tungi (45533)

Armor and clothes:

- Chainmail Breastplate (414) (monsters can leave it)
- Chainmail Girth (415) (monsters can leave it)
- Chainmail Leggings (80) (monsters can leave it)
- Cloth Gloves (121) (monsters can leave them)
- Greater Celdon Shadow Girth (14838) (needs a skill, an attribute or a level)
- Jaleh's Chain Shirt (24174) (needs a skill, an attribute or a level)
- Renegade Hauberk (27453) (needs a skill, an attribute or a level)
- Round Shield (93)
- Steel Toed Boots (7897) (monsters can leave them)
- Studded Leather Girth (63) (monsters can leave it)
- The clothes that new characters can choose, whose classes are in
  `crates/gromnie-server-core/src/items/definitions.rs`

Wands and orbs:

- Hieromancer's Orb (9064)
- Searing Orb (27881)
- Staff (2547) (monsters can leave it), a wand that can have spells of its own

What spells need:

- Chorizite (7581)
- Copper Scarab (686)
- Diamond Scarab (7299)
- Foci of Artifice (15269)
- Foci of Enchantment (15268)
- Foci of Shadow (43173)
- Foci of Strife (15271)
- Foci of Verdancy (15270)
- Gold Scarab (687)
- Iron Scarab (689)
- Lead Pea (8329)
- Lead Scarab (691)
- Mana Scarab (37155)
- Platinum Scarab (8897)
- Prismatic Taper (20631)
- Pyreal Scarab (690)
- Silver Scarab (688)

Scrolls:

- Aura of Blood Drinker Self (1588)
- Aura of Blood Drinker Self II to IV (2782 to 2784)
- Aura of Defender Self (1880)
- Aura of Heartseeker Self (1885)
- Aura of Hermetic Link Self (1896)
- Aura of Spirit Drinker Self (28002)
- Aura of Swift Killer Self (1895)
- Inscription of Flame Bolt (37777)
- Inscription of Focus Self (37787)
- Inscription of Nullify Creature Magic Self (37721)
- Inscription of Nullify Life Magic Other (37723)
- Inscription of Nullify Life Magic Self (37724)
- Scroll of Acid Stream (1638)
- Scroll of Armor Other (1549)
- Scroll of Armor Self (1550)
- Scroll of Blade Bane (1552)
- Scroll of Blood Loather (1589)
- Scroll of Brittlemail (1879)
- Scroll of Corrosion (43286)
- Scroll of Corruption (43294)
- Scroll of Destructive Curse (43320)
- Scroll of Drain Health Other I (1859)
- Scroll of Eradicate Creature Magic Self (27234)
- Scroll of Eradicate Life Magic Other (27236)
- Scroll of Eradicate Life Magic Self (27237)
- Scroll of Fester Other (1857)
- Scroll of Festering Curse (43329)
- Scroll of Fire Protection Self (1577)
- Scroll of Fire Vulnerability Other (1578)
- Scroll of Flame Arc I (21302)
- Scroll of Flame Blast III (5492)
- Scroll of Flame Blast VI (2927)
- Scroll of Flame Bolt (1569)
- Scroll of Flame Bolt II to VI (5998 to 6002)
- Scroll of Flame Streak (8920)
- Scroll of Flame Volley III (2135)
- Scroll of Flame Volley VI (2930)
- Scroll of Focus Self (1776)
- Scroll of Focus Self II to VI (1782, 1783 and 2679 to 2681)
- Scroll of Force Bolt (1639)
- Scroll of Frost Bolt (1573)
- Scroll of Gossamer Flesh (20246)
- Scroll of Harm Other (1554)
- Scroll of Heal Other (1555)
- Scroll of Heal Self (1556)
- Scroll of Health to Mana Self (1862)
- Scroll of Ilservian's Flame (20440)
- Scroll of Impenetrability (1887)
- Scroll of Imperil Other (1778)
- Scroll of Imperil Other II to VI (2702 to 2706)
- Scroll of Inner Calm (20241)
- Scroll of Invulnerability Other (1584)
- Scroll of Invulnerability Self (1585)
- Scroll of Lifestone Recall (2903)
- Scroll of Lifestone Tie (20618)
- Scroll of Lightning Bolt (1640)
- Scroll of Lure Blade (1891)
- Scroll of Magic Yield Other (3725)
- Scroll of Nether Arc (43302)
- Scroll of Nether Bolt (43310)
- Scroll of Nether Streak (43318)
- Scroll of Portal Recall (1564)
- Scroll of Primary Portal Recall (20620)
- Scroll of Primary Portal Tie (1565)
- Scroll of Regenerate Self (1658)
- Scroll of Revitalize Self (1785)
- Scroll of Secondary Portal Recall (20621)
- Scroll of Secondary Portal Tie (20619)
- Scroll of Shock Wave (1641)
- Scroll of Stamina to Health Self (1872)
- Scroll of Stamina to Mana Self (1874)
- Scroll of Strengthen Lock (1894)
- Scroll of Summon Primary Portal I (2904)
- Scroll of Summon Primary Portal II and III (2905 and 2906)
- Scroll of Summon Secondary Portal I (20622)
- Scroll of Summon Secondary Portal II and III (20623 and 20624)
- Scroll of Weaken Lock (1898)
- Scroll of Weaken Lock VI (2902)
- Scroll of Weakening Curse (43338)
- Scroll of Weakness Other (1559)
- Scroll of Whirling Blade (1642)
- Scroll of Willpower Self (1837)

Contracts, which whoever uses them gets:

- Contract for Drudge Hideout (44900)
- Contract for Facilty Hub (44907, spelled as in retail)
- Contract for Golem Hunters: Mud Golem Sludge Lord (51222)
- Contract for Holtburg Redoubt (44902)

Gems:

- Armor Diamond (9426), which casts a spell on whoever uses it
- Blackmoor's Favor (31000), which casts a spell on whoever uses it
- Gem of Stillness (9193), which ends harmful spells on whoever uses it
- Holtburg Portal Gem (8976), which opens a portal
- Sharp Topaz (9432), which casts a spell on whoever uses it

Gems that change a character, which only you can give:

- Enduring Enchantment (29271), which keeps the character's good spells when it dies, for 4,000,000,000 experience
- Gem of Lowering Strength (22942) and Gem of Raising Coordination (22943), which make the next one together
- Might of the Seventh Mule (29268), which lets the character carry more, for 1,000,000,000 experience, up to five times
- Strength To Coordination Gem (23070), which moves 10 points from one attribute to the other
- Summoning Gem of Enlightenment (49484), which specializes the skill
- Summoning Gem of Forgetfulness (49481), which makes it trained if it's specialized, or untrained if it's trained

Services, which a vendor casts on whoever buys them. Nobody can have one, so never add them to `items`:

- Cleanse All Magic Other (8182)
- Evaporate All Magic Other (8180)
- Extinguish All Magic Other (8181)

Trophies of a quest:

- Glass Spherule (14424)
- Wood Heart (3673)

What Olthoi start with:

- Acidic Infusion (43634)
- Olthoi Fibrous Healing Tissue (43701)

For newcomers:

- Great Mana Charge (4616)
- Pathwarden Gauntlets (33606)
- Pathwarden Helm (33607)
- Pathwarden Plate Hauberk (33597)
- Pathwarden Plate Leggings (33601)
- Pathwarden Robe (40439)
- Pathwarden Sollerets (33605)
- Pathwarden Supply Key (33608)
- Pathwarden Token (33613)
- Pathwarden Trinket (41513)

Titles:

- Mudslinger Title Token (27273) (Aun Akuarea gives it)

A stack has at most 25,000 pyreals, 250 Trade Notes of a kind, 25 Holtburg Portal Gems, 25 Gems of Stillness, 10 Tasty Puddings, or 100 of any other
food, potion, ingredient or token;
sacks, books, baking pans, cooking pots, healing kits, lockpicks, mana stones, foci, scrolls, contracts, Blackmoor's Favor, Armor Diamonds, Sharp Topazes and Mudslinger Title Tokens don't stack. The main pack has room for 7 packs
and 102 other items. This command doesn't check any of that. For the native
server, it's
`gromnie-server give-item "Their Character" apple 5`, which does check.
It also takes the class instead of the name. That tells the two items called Staff apart: 2547 is the
wand, and 45550 the training weapon.

One item can also differ from others of its class: put that in its `own_values`, such as
`value=697;armor=87;material=57;workmanship=4`. It can have any of those, `burden` and `damage`, all
whole numbers. Weapons can also have `weapon_time`, and `damage_variance` and `damage_factor` in hundredths:
`damage_factor=220` is 2.2. `material` is retail's number for it, such as 57 for brass. `mana` is how much
mana it has left, if its definition has a `max_mana`: without it, the item has
as much as a new one. For a mana stone, it's how much the stone gives, and the stone is empty without it: `mana=300`.
Single items can also have magic of their own, with or without any in their definition: `own_spells` is
the numbers of the spells that work while someone wears or holds it, with spaces between them, `spellcraft` and
`difficulty` are how strong they are and how much Arcane Lore they need, `magic_skill` and
`magic_skill_level` the other skill that they need, `max_mana` is how much mana the item can have,
and `mana_time` how many seconds they take to use up a point of it, rounded up to a multiple of 5 as in retail if it's more than that. Wands can have a `spell` that whoever holds them casts with
them, and `mana_conversion` in percent. The spell only works if the class has a `gesture` in `item_definitions`, and of the
wands that come with the server, only the Staff has one. `description` is the text that players read about the item, which can't have a semicolon. The
Staff of Frost is the Staff (2547) with
`value=1398;melee_defense=4;mana_conversion=1;spell=28;spellcraft=103;difficulty=103;max_mana=521;mana_time=40;own_spells=1477 558 3254;description=Staff of Frost`.
For the native server, `give-item` takes that after `--values`.
Cloaks can have a `max_level` from 1 to 5, which also decides which level someone needs to wear it, and
`item_experience`: at most as much as that level takes, which is 1, 3, 7, 15 or 31 billion. `max_level=3;item_experience=1000000000`
is one of level 1 that can get to level 3. Without `item_experience`, a cloak has 750 million if it can only get to level 1, and else none.
While someone wears a cloak, it also has `since_experience`: how much its wearer had earned in all when the cloak had that much. That's
the `item_experience` in the character's stats, and what they had earned by then that wasn't stored there yet. Don't write that by hand, and have the character take the cloak off before you change its experience.
`since` is how many seconds the character had been played when it had that much. Only items that
someone wears have that, while their spells use mana, so to change the mana of such an item, have
the character take it off first.
`spells` and `clock_spells` are the spells that someone cast on it, and when they end. Don't
write these by hand. The first is for items that a character has, and counts how many seconds that one has been played.
The other is for the rest, such as what lies on the ground or in a chest, and counts seconds since 1970.
The rest is as in its definition. Items that come in stacks can't have any, and players don't
see an item whose `own_values` make no sense, but keep it.

In `item_definitions`, `spells` has the numbers of an item's spells, with spaces between
them: `1482 1328`. `spellcraft` and `difficulty` are how strong they are and how much Arcane
Lore they need, `max_mana` is how much mana the item can have, or how much a mana charge gives (a `kind` with 0x80000), `mana` how much a new one has, if that's less, and `mana_rate` how much of it
they use each second. For mana stones and charges, `efficiency` is the part of an item's mana that an empty one takes, from 0 to 1000:
0.25 is a quarter, and without a number it takes none and leaves the item alone. `break_chance` is how likely one breaks when it gives its mana, from 0 to 1, and it always does without a number. When a player puts the item on, those spells work that make its armor
better, or that change an attribute or skill of the player, how well they protect themselves, their weapons or their
experience. Such a spell has to be in `spells`. Players only see the others so far. If the spells need another skill, too, `magic_skill` is its number (`SkillId`), and
`magic_skill_level` how much of it.

For a gem that changes a skill, `alteration` is 1 to specialize it or 2 to lower it by one step, and `altered_skill` is
the number of the skill (`SkillId`). For one that moves points between attributes, `lowers_attribute` and `raises_attribute` are the
numbers of these (`AttributeId`). A gem with only one of them does nothing by itself.
For one that gives an augmentation, `augmentation` is 13 for Might of the Seventh Mule or 15 for
Enduring Enchantment, as in ACE's `AugmentationType`, and `augmentation_cost` is how much experience it takes.
All of these ask the player first.

`requirements` is what someone needs to wear or hold the item: up to four groups of three
numbers, with spaces between them all. The first is the kind (`WieldRequirement`), the second
which skill or attribute, and the third how much of it. So `7 1 30` is level 30, for which the
second doesn't matter, and `1 35 170` is 170 in Leadership. The kinds so far are 1 (a skill), 2 (a
skill without spells), 4 (an attribute without spells) and 7 (a level). Nobody can wear or hold an
item with another kind, or whose `requirements` make no sense.

Bags of salvage also have `items`, which is how many items went into them. Their
`workmanship` is then that of all these items together, and the column `uses` has the
units, up to 100: `value=1681;material=64;workmanship=6;items=1` with 5 `uses` is
"Salvage (5)". The full bags from Pathwarden Thorolf are only called "Salvage", and have no `uses`. Granite (33620)
is `material=67;workmanship=50;items=10`, and steel (33621) has 64 as its `material`. The one of fire opal (29575), which
only you can give, is `material=22;workmanship=100;items=10`. A bag without `own_values` can't be combined with others, or used on anything.

Monsters rarely leave anything of steel or pine, so this is how to get something for trying Salvaging and
Tinkering on the native server: a girth of steel, an axe of pine, and a full bag of each material. The bags
have an average workmanship of 8. All new characters but Olthoi already have an Ust.

```bash
gromnie-server give-item "Their Character" "chainmail girth" --values "value=2030;armor=130;material=64;workmanship=3"
gromnie-server give-item "Their Character" "war axe" --values "value=583;burden=700;damage=16;melee_defense=2;attack=4;material=76;workmanship=5"
gromnie-server give-item "Their Character" "salvaged steel" --values "value=5000;material=64;workmanship=80;items=10"
gromnie-server give-item "Their Character" "salvaged pine" --values "value=5000;material=76;workmanship=80;items=10"
```

Tinkered items also have `tinkers`, which is how often that was done, and `tinkerer`, the
name of whoever did it last: `armor=150;workmanship=3;tinkers=1;tinkerer=Ari`. If that was with granite,
`tinkered_variance` is the damage variance since then, such as `0.744`, and counts instead of
`damage_variance`. Fire opal leaves `imbue`, which is always 2 for Crippling Blow, and `imbuer`, the name of whoever did
it, instead of `tinkerer`: `workmanship=5;tinkers=1;imbue=2;imbuer=Ari`.

Tailored armor also has the `name`, `setup` and `clothing` file of the armor whose look it has, besides the three values
of its color: `palette=4;icon=4849;setup=33554647;clothing=268435528;shade=0.5;name=Studded Leather Girth`. If that armor's class
has a `base_palette`, it's there too. The `description` of its own class doesn't show anymore. The Yoroi Girth
(42409) that a kit makes has only these values. If one lacks any of the six above, it can't be used on anything.

What kinds of items there are is in the `item_definitions` table of the
`gromnie-world` database. The rows with `temporary` = 1 come with the server,
which corrects them when it starts, and adds them again if they're gone. To change
one for good, also set `temporary` to 0. Players don't see items that have no
definition, but keep them, and see them again once there is one.

What books say is in `book_pages`, in the same database: a row for each page, with
the `class` of the book. Pages have at most 1000 characters. Once a book has a
page of yours, with `temporary` = 0, the pages that came with the server are
removed from it. What players write is in `item_pages` in the `gromnie-shard`
database, by the ID of the book.

Some items lie in the same place for anyone who finds them. `item_placements`, also in
`gromnie-world`, says which `class` lies where, and how many seconds after someone
took it another one appears (`respawn`). If the item's definition has a `quest`, also for
one in the corpse of a monster or in a chest,
`quest_definitions` says how many seconds someone has to wait until they can take
the next one (`min_delta`). `max_solves` is how often someone can ever do the quest,
or 0 for no limit. Only NPCs and portals respect that so far. An item whose quest isn't in there
doesn't appear on the ground, and nobody can take it from a corpse or chest. The server reads these when the first player enters, so changes need a
restart. Who took what, and when, is in `character_stamps` in the shard database.

## NPCs

They're in the world database: `npc_definitions` has what they're like and say,
and `npc_placements` where they stand. The server reads both once, when the first
player enters, so changes need a restart. Those that are there are temporary: a
restart puts them back, unless you set `temporary` to 0 on the rows you change.
`crates/gromnie-server-core/src/npcs.rs` says what the columns mean.

`npc_palettes`, `npc_textures` and `npc_parts` have an NPC's colors, textures and parts
of the body, by its class. An NPC without any rows there looks like the bare body of its
heritage and gender. `npc_bodies` has the whole body of those that no player's character
could look like, such as a Tumerok. Their `heritage` and `gender` don't count. `crates/gromnie-server-core/src/npc_looks.rs` says what the columns
mean.

An NPC is a vendor if its class has a row in `npc_vendors`. What it sells is in
`vendor_goods`, by the class of the item. `buy_rate` is how much of an item's value
the vendor pays, and can't be more than 1. `sell_rate` is how much players pay, and
can't be less than 1. So nobody can make money by selling what they just bought.
`currency` is the class of what players pay with, such as 20630 for Trade Notes (250,000), or 0 for pyreals. Each one
counts as 1, whatever its value or state, and it can't be a kind of pack. For what it buys, the vendor pays in pyreals all the same.
Trade notes, whose `kind` is 262144, ignore both, and `max_value`: every vendor sells them for 1.15 times
their value, and those that buy that `kind` pay all of it.
If the item's `kind` in `item_definitions` is 1048576, with no other bit set, it's a service: the vendor casts its `spell` on
whoever buys it, who gets no item. So far, that only works if the spell's `effect` in `spells` is 24.

Vendors sell what players sold to them. That's in `items` in the `gromnie-shard` database, with the ID of the NPC as
the `owner`. It's gone after a restart, or when the vendor clears it. An item is destroyed instead if its
`destroyed_on_sale` in `item_definitions` is 1, if it's attuned, or if it's as good as new and the vendor
has its class in `vendor_goods`.

`npc_emotes` says what an NPC does, by its class, when it gets an item that it wants
or when a player uses it. Each row is one `step` of that, `delay` seconds after the
one before. `category` and `action` are the numbers of `EmoteCategory` and `EmoteType`
in asheron-rs. These categories work so far:

- 6: it gets the `item`.
- 1: it only looks at the `item`, and the player keeps it. This goes before 6, if there are both for an item.
- 2: a player uses it, and it's a vendor. Each row has a chance, `percent`, where 1 is always. With
  action 12, that's how often it turns to the player and says its `greeting`, which it always does without
  such a row. With action 5, it's a gesture, and the vendor makes one of them at most. The gestures can't
  have more than 1 together; the greeting doesn't count for that. `delay` doesn't count.
- 7: a player uses it. Without any rows for that, it says its `greeting`.
- 12 and 13: what it does after it asked about the `quest`. 12 is for players who
  can't do that now, as they did it already, and 13 for all others.
- 22 and 23: what it does after a yes or a no to 75, 76 or 36, whose `text` is the `quest` here.

And these actions:

- 12: turn to the player. The next step waits until it looks there. In the rows that come with the
  server, this is step 0 if it comes first.
- 5: make the gesture `amount`. Only four work: 135 for a wave, 125 for a bow, 134 for a shrug and 131 for a
  nod. These are numbers of `Command` in asheron-rs.
- 10: say `text` to the player.
- 18: show `text` as a message of the server, or 68, as a pop-up.
- 62: give `amount` experience.
- 3: give `amount` of the item `gift`.
- 74: take `amount` of the item `gift`, out of all that the player has. They're gone at once,
  even if it says something before. If the player has less, the NPC takes, gives and says
  nothing, and the client is told that the action was cancelled (`ActionCancelled`), so ask with 76 first.
- 76: ask whether the player has `amount` of the item `gift`, and go on with 22 or 23. `text` can
  be any name for the question. Like the other questions, this has to be the last step. It can't count an
  item that the NPC took or gave just before, unless the player answered a question since: the server
  leaves out such a set and those that lead to it, and says so in its log (`UNUSABLE_EMOTES`).
- 75: have the player answer `text` with yes or no, and go on with 22 or 23. After 10 seconds without
  an answer, it's a no.
- 36: ask whether a number of the player is at least `min` and at most `max`, and go on with 22 or 23. `stat` says which
  one: 25 for their level, or 362 for their mastery of Summoning, which is 0 without one. These are numbers of
  `PropertyInt` in asheron-rs. `text` can be any name for the question. This has to be the last step. As with 76, the server leaves
  out a set that asks for a number that it changed just before: the mastery, or the level by giving experience.
- 53: give the player the mastery of Summoning `amount`: 1 for Primalist, 2 for Necromancer and 3 for Naturalist. `stat` has to be 362.
- 21: ask whether the player can do the quest in `text`, and go on with 12 or 13. This
  has to be the last step. After the name of the quest, there can be an `@` and more
  text: then it goes on with the rows that have all of that as their `quest`.
- 22: stamp the player for the quest in `text`. There can be two different ones at
  most in one talk, also after a question. 70 and 31 count as well.
- 30: ask whether the player did the quest in `text` at least `min` and at most `max` times,
  and go on like 21, with 12 if they did.
- 70: from now on, the player did the quest in `text` this `amount` of times. With 0, a
  quest that counts kills begins.
- 31: erase the stamp for the quest in `text`.
- 49: give experience for the player's level: `percent` of what there is between it and the
  next one, where 1 is all of that, at least `min` and at most `max`. 0 is no limit.
- 34: give the player the title with the number `amount`.
- 119: give the player the contract with the number `amount`, if it's in
  `contract_definitions`.

After a question about a quest, `%tqt` in `text` stands for how long the player has to wait
until they can do it again, `%tqc` for how often they did it, and `%tqm` for its limit.

If a step can't work, the server leaves out everything that leads to it and logs that
(`UNUSABLE_EMOTES`), with the first row that's wrong. At most 20 steps can follow each other. A vendor can't do
anything but what category 2 has: the client never offers it items, and using it opens the shop. `quests` and
`character_quests`, which a database from before can still have, aren't used anymore.

`contract_definitions` has the contracts that players can get. `id` is the number of
the contract in the client's data, which also has everything that players read about
it. `started` and `finished` are the quests whose stamps show that a player is working
on it, or done. `progress` is a quest that counts something, and the client shows how
often the player did that. Each can be empty. `contract` in `item_definitions` is the number of
the one that an item gives. Who has which is in `character_contracts` in the shard database.

Monsters work the same way as NPCs, with `monster_definitions` and `monster_placements`:
see `crates/gromnie-server-core/src/monsters.rs`. A monster can't have the ID of an
NPC. `monster_attacks` has the ways in which each class attacks. Without any, a monster
doesn't fight back. `melee_attack` is how good it is at that, with a third of its `strength`
and `coordination` in it, so a spell that takes strength lowers it too. `monster_drops` has what each class leaves in its corpse: from `least`
to `most` of an `item`, by its class. `chance` is how likely that's there, from 0 to 1, for each
row by itself. `own_values` makes such an item different from others of
its class, in the same way as in `items`. It's empty for all others, and only works if
`most` is 1. `experience` is what killing one gives, all in all, and `respawn` is
after how many seconds it comes back, see [below](#getting-monsters-back-sooner).
`monster_spells` has what a monster casts instead of an attack: `spell` is a number in
`spells`, of one that throws a bolt or drains stamina, but no curse, and `chance` how likely that is each time, from 0 to 1.
The spell works after `lands` seconds, and the monster goes on after `lasts`. `war_magic` is
how good it is at that, also for the drain. Each spell takes its `mana` in `spells` from the
`mana` in `monster_definitions`, and a monster that doesn't have enough left does something else.
`stamina` is how much of that a monster can have. It only matters for how much a drain takes.
`translucency` is how transparent the monster is, from 0 to 1. `monster_textures` has the textures that a monster has instead of
those of its setup: on this `part` of the body, `new` takes the place of `old`. The IDs are
without the 0x05000000 that they start with. `monster_models` has the `model` of each `part` of the body that isn't its setup's,
without the 0x01000000.
A pet that an essence summons has a definition too, but no placement: `pet` in `item_definitions` is its class.
`monster_holds` has what a monster has in its hands, by the class of the `item`: a bow (no
crossbow or atlatl), and arrows for it. It shoots with those instead of its attacks, and never leaves them in its
corpse. Then, `melee_attack` is how good it is with the bow, `strength` is its coordination,
and `home_radius` is how far away a player can get before it gives them up, as it never
leaves its place.
`treasure` is the number of its random treasure, which is `type` in `treasure_types`, or 0. That has the `tier`, and
names six lists in `treasure_chances`: `mundane_amounts` for how many mundane things there are,
`mundane_kinds` for what each of them is, `plain_amounts` and `plain_kinds` for items such as armor, and `magic_amounts` and `magic_kinds` for those with spells. In `treasure_chances`, `list` is the name of a list, and `chance` how likely
`result` is, from 0 to 1. In a list of the first sort, `result` is how many things there are, and in one of the second,
it's a kind: 1 is pyreals, 2 gems, 3 jewelry, 4 tableware, 5 weapons, 6 armor, 7 clothing, 8 scrolls,
10 mana stones, 11 food and potions, 12 healing kits, 13 lockpicks, 14 peas, 25 cloaks, 26 pet devices and 27 encapsulated spirits.
`treasure_items` has what each `kind` can be in each `tier`: from `least` to `most` of the class `item`, with
this `chance` among those of the kind. In each list, and
among the items of a kind, the chances have to add up to 1. There can be at most 32 things, and
`least` can't be more than `most`. Otherwise, all monsters with that type are
left out, and the server logs the type (`UNUSABLE_TREASURE`) and each of them (`UNUSABLE_MONSTER`).
An item without a definition is no error: there's nothing instead. The `item` 0 is all those of a kind that
the server doesn't have.
`treasure_details` makes each item of a class different when it comes as treasure of this `tier`. There's always
a single one then. `workmanships`, `materials` and `armors` name lists in `treasure_chances`, whose results are the
workmanship from 1 to 10, the number of the material, and the armor level, which is up to 5 more or less
then. `colors` names a list in `treasure_colors`: for each `material`, the `palette`s in the clothing file of the item, whose
chances add up to 1. `armors` and `colors` can be empty, and then the item has its usual ones. The value is around
`worth`, from 0.56 to 1.5 times that. If `lighter` is 1, half of them are 5 to 15% lighter than usual. `magic` names a list in `treasure_spells`, or is empty if
the class never comes as a magic item. If a row
makes no sense, there's nothing instead of the item, and the server logs its tier and class
(`UNUSABLE_TREASURE_ITEM`).
`treasure_weapons` has what else is different about a weapon, for the same `tier` and `item`. The other columns
but `faster` each name a list in `treasure_chances`, or are empty for what's always as usual: `damages` for the most damage,
`variances` for its variance in hundredths, `attacks` and `defenses` for the two bonuses in percent,
`factors` for the damage modifier of a bow or crossbow, also in hundredths, and `mana_conversions` for the bonus
of a wand in percent. If `faster` is 1, half of them are
2.5 to 7.5% faster than usual. For weapons, and for anything else without `armors`, `worth` is the usual value of
the class, and the workmanship and material change the value too. So these can only be of brass, bronze, copper, gold,
iron, silver, steel, pine, oak, mahogany, linen or wool.
`treasure_spells` has the spells of magic items. An item has at most one `spell` of all that have the same `slot` in a
`list`, each with its `chance`. Together, those can be less than 1, and then an item can have none of them. `level` counts for the value, and `name` is what the text
about the item calls it: "Defender" is for "War Axe of Defender". An item never has two with the same name. A wand's spell of War Magic is for its holder to cast, so only one slot can have such spells, and
no other item can have one. If a roll lands on a spell that isn't in `spells`, such as 0, or on none at all, there's no
item.
Rows that came with the server are there again after a restart if you delete them. To take one out of a list,
set its `chance` to 0 and spread its share over the others. Set `temporary` to 0 in each row that you change, or
the server changes it back.

`monster_quests` has the quests that count how many of a class someone killed. It counts for
players who have a stamp for the `quest`, up to its `max_solves` in `quest_definitions`. If
`silent` is 1, it also counts for all others, as the first one, and nobody reads about it. A
monster whose quest isn't there, or has no limit, doesn't appear.
`missile_defense` is how good it is at evading arrows, and `magic_defense` at resisting
spells. `height` is that of its setup in meters, before `scale`, and bolts and arrows fly to
two thirds of it, but arcs to five sixths. `fire_resistance`, `cold_resistance`, `acid_resistance`,
`electric_resistance` and those for slashing, piercing and bludgeoning are what damage of that
kind is multiplied by: 0 for none, and more than 1 for a weakness.
`monster_parts` has what protects each part of the body: `part` is its number in ACE's
`CombatBodyPart`, and `armor` its armor, which `fire_armor`, `slash_armor` and the others in
`monster_definitions` multiply against that kind of damage. `high`, `medium` and `low` are how
likely an attack at that height lands on the part, compared to the others, from 0 to 1.
`high_behind`, `medium_behind` and `low_behind` are the same for attacks from behind. A
monster without any parts has no armor. Bolts ignore the armor.

`awareness` is from how far away a monster notices players, and `home_radius` how far it
goes from where it was placed. The server doesn't know where walls, trees and hills are, so
only use a circle that's flat and open, and look at it in the client. With 0, the monster
stays where it is, unless it's in a dungeon and `floor` isn't 0. That's the number of a floor in
`monster_floors`, which the monster doesn't leave, and which several can share. Each row there
is the part of one in a room (`cell`), from `west` to `east` and from `south` to `north`, in
meters. All parts of a floor together have to be a rectangle without holes, flat and without
walls or anything big in it. `walk_speed` and `run_speed` are those of its animations, in m/s, before
`scale` and its skill in `run`. `radius` is that of its setup, and `stops_at` how much space
it leaves between itself and a player. `turn_speed` is how fast it turns in its animation, in
radians per second. A monster with 1 as `peaceful` only fights those who attacked it.

`monster_idles` has what each class does while it's calm, about every `idles_every` seconds: a
second more or less. `chance` is how likely that is, and with what's left of 1, it does
nothing. `kind` is 5 for a gesture, with its `command`, 11 for a turn to a `heading` in
degrees, and 6 for a walk toward the point that's `x` and `y` meters away from its home, seen
in the direction in which it was placed. Both can be up to 5. It stops about 2 m before that
point. If it's more than 17 m away, plus the monster's radius, and both are up to 20, the
monster runs there instead, and back the next time. The place where it stops, 2.55 m before
the point, has to be within `home_radius`.

So do portals, with `portal_definitions` and `portal_placements`. One without a placement
stands nowhere, but a gem can open a portal that leads to the same place. A definition also
says where the portal leads (`to_cell` and so on), and from which level to which
players may use it. 0 is for no limit. `restrictions` has the bits of `PortalBitmask` in
asheron-rs: 1 for none, 16 for a portal that can't be summoned, and 32 for one that spells
can't tie anyone to or take them through. Clients show all of them, but the server itself only
heeds those two so far. With a `quest`, it only takes players who did that and can't do it
again now, by its `min_delta` and `max_solves` in `quest_definitions`. If the quest isn't in there, the
portal doesn't appear. Spells don't check the quest yet, so also give such a portal the restrictions 16 and 32,
or players could get through with them. A portal can't have the ID of an NPC or a
monster, and its `setup` has to be one of `SETUPS` in
`crates/gromnie-server-core/src/portals.rs`.

Signs, doors, lifestones, chests, altars and houses work the same way, with
`fixture_definitions` and `fixture_placements`. `kind` is 0 for a sign, 1 for a door, 2
for the object that stands for a house, 3 for the crystal that sells one, 4 for a
lifestone, 5 for a chest with treasure, 6 for a chest that keeps what players put in, 7 for
an altar that makes Player Killers, 8 for one that takes that away, and 9 to 12 for a hook
on a wall, on the floor, on the ceiling and in the yard. `text` is what a sign or an altar
says when players examine it. `sounds` is the sound table of a door or a chest, and `state` the
physics state of a door while it's closed. `resistance` is how hard the lock of a door is to
pick, or 0 if it has none: chests have theirs in `chests`. `sounds`, `state` and `resistance` are 0
for the others. `scale` is how big a chest is, compared to its setup, and 1.0 for the others.
`clothing_id` is the file in the client's data that gives something other textures and parts, as in
`item_definitions`, or 0. The server only knows it after `import-looks`. Chests of kind 6 and hooks
belong to the house whose cells they're in: its owner's account can use both, and guests who may use the storage only the
chests. `hooks` in `item_definitions` says which hooks an item can hang on,
as the sum of the client's numbers: 1 for floors, 2 for walls, 4 for ceilings and 8 for
yards. The client knows each house's object
by its ID, and lets nobody in without it, so keep retail's IDs.
A `cell` indoors has to be the room that has these coordinates in the last client's
`client_cell_1.dat`, or players see nothing there. ACE-World has outdated numbers for
some dungeons.
`chests` has the lock of each class of chest with one: it opens with items that have the
same in `unlocks` in `item_definitions`. `resistance` is how hard the lock is to pick,
which players see when they examine it. `chest_contents` has what's in it whenever
someone unlocks it, in the order of `place`. The items have to be in `item_definitions`.
`chest_refills` has each class of chest without a lock: `treasure` is the number of its random treasure, as for
monsters, and `every` how often it gets more, in seconds, if someone took something. A chest of kind 5
has to be in one of the two tables.
`houses` says which house a crystal sells, by retail's number. `house_terms` and
`house_costs` have the level that a buyer needs and what the house costs, for all
crystals of a class. The items have to be in `item_definitions`.
`house_objects` says which house an object stands for, and where those go who have to
leave it. `house_cells` has the cells of the house and its yard. Those are the ones
that the client's own data reserves for it, so there's no point in changing them.

`owned_houses` in the shard database says who owns a house, and `house_purchases` when
each account last bought one: it can't buy another for 30 days. To free a house, stop
the server and delete its row in `owned_houses`. What's in its chest and on its hooks are the
rows of `items` with the ID of the chest or the hook as their `owner`. The next purchase deletes them.
`rent_since` in there is when the current 30 days of rent started, in seconds, and
`rent_paid` how many pyreals of it are paid. `lost_houses` has the owners who lost
theirs and haven't read so yet.

`player_corpses` has the corpses of players. What's in one is in `items`, with the
corpse's ID as its `owner`. If a player killed a Player Killer, `looter` is the ID of the
character that may open it too.

## Spells

`spells` in the world database has the spells that players can know. `id` is the
spell's number in the client, and `skill` the number of its school. New characters
know those with a `place` above 0, if they trained the school as far as `training`
says: 2 is trained, 3 is specialized. `place` is also the order on their first spell
bar. Changes to these apply to the next character that's created.

`effect` says what casting the spell does: 1 gives the caster points of `vital`, 7 moves them there from the caster's `from_vital`, 2 takes health from the
target, 3 also gives it to the caster, and 4 throws a `bolt`: the number of one of those
in `crates/gromnie-server-core/src/bolts.rs`. It does from `least` to `most` damage, or takes health like a curse of 6 if `stat_key` says so. If `bolts` is more than 1, that many fly at once, up to 5, and each hits whoever is in its way. 3 and 5 of them spread evenly over the degrees that `spread` says, up to 180, such as 90. With 2 or 4, as in ACE, the one farthest to the right of those is missing. If `spread` is 0, they fly side by side, 1.2 m apart, and it's the left one that's missing. The target of 2, 3, 4 and 6 is a monster, or
another player if both are Player Killers, or both Player Killers Lite. 5 changes one of the caster's skills or attributes, or the
damage, speed, attack or Melee Defense of any weapon that they hold (bare hands only get slower, see below), what a wand that they hold adds to war spells and Mana Conversion, their armor, what one kind of damage does to them, or how fast their health comes back, by `points` for as many seconds as `lasts` says.
6 changes one of the last three for the target, or their Strength or Magic Defense, or takes `points` of health from them about every 5 seconds. 8 does the same as 1, and 9 the same as 5, for any player whom the caster may help, or the caster. 10 takes a `share` of a player's stamina, up to `most`, and gives the caster `returns` times as much, but no more than it lacks. Only monsters can cast it. 11 ties the caster to a lifestone, and 12 takes them to it. 13 and 14 tie them to a portal, as the first and the second one, and 15 and 16 take them where that leads. 17 takes them where the portal leads that they went through last. 18 and 19 open a gateway for `lasts` seconds, which leads where the first or the second tie does. 20 changes how hard the lock of a door or a chest is to pick by `points`, for `lasts` seconds. 21 does the same for the armor level of armor and clothes, or for how well these protect from one kind of damage: on oneself, that's everything that the caster wears, and on another player only the shield. 22 changes an item in the hands of the target, who is as for 6: the shield if it's about armor, or else the weapon, or a wand if it's about Melee Defense. The target can also be one item of the caster or on the ground. 23 ends spells on the caster that do them no good: from `least` to `most` of them, or all if `most` is 0, out of those with a `power` of up to `dispel_limit` whose `skill` is `dispels`, or any if that's 0. 24 does the same for any player whom the caster may help, or the caster. If `ends_good` is 1, they also end those that do good. `stat` and `stat_key`
say what changes, and `category` which spells are of the same sort: they're the numbers that
clients get, as in ACE. For a skill, `stat_key` is its number, for an attribute 1 to 6 (Strength, Endurance, Quickness, Coordination, Focus and Self), for weapons it's
360 (`WeaponAuraDamage`), 361 (`WeaponAuraSpeed`), 168 (`WeaponAuraOffense`) or 169 (`WeaponAuraDefense`). For the last two, `points` of 0.03 are 3%. For the speed, points above 0 make a weapon faster, unlike in ACE World, where they're below 0. Points below 0 make it slower, and bare hands too. For wands, it's also 170 (`WeaponAuraElemental`), where `points` of 0.03 are 3% more damage by war spells of the wand's kind, or 171 (`WeaponAuraManaConv`), where `points` multiply what the wand adds to Mana Conversion. For locks, it's 38 (`ResistLockpick`), for armor levels 28 (`ArmorLevel`), for the damage of one weapon 44 (`Damage`), for its factor for Melee Defense 29 (`WeaponDefense`), and for what armor protects from 13 to 19 (`ArmorModVsSlash` to `ArmorModVsElectric`). For health that a curse takes again and again, it's 330 (`NetherOverTime`), and the `points` are above 0. For how much less healing gives, it's 317 (`HealingResistRating`), and for how much less damage someone does, 329 (`WeaknessRating`): `points` of 5 leave 100 / 105. Of several spells of a `category`, only the one with the most `power` works. `vital` and `from_vital` are 2 for health, 4 for stamina and 6 for mana. With an `effect` of 0, nobody can cast the spell, but items can have it: then `stat`, `stat_key` and `points` say what it does. The other columns
only matter for the rest: what it costs (`mana`, and `mana_per_piece` more for each piece of armor or clothes that the target wears), how hard it is (`power`), its `range` in
meters and how much farther that is for each point of skill (`range_per_skill`), the `words`, `gesture` and `script` that everyone near hears and sees, the seconds
until it works (`lands`) and until the next one (`recovers`), and how much it does (`least`,
`most`, `share` and `returns`). Each cast also needs the focus of the school, a scarab and
some Prismatic Tapers. `scarab` is the scarab's number in the client: 1 for lead, 2 for iron,
3 for copper, 4 for silver, 5 for gold, 6 for pyreal, 112 for platinum and 193 for mana. It decides how many tapers it takes, which gesture comes before
the spell's own, unless `quick` is 1, and how strong the effect looks: see
`crates/gromnie-server-core/src/components.rs`. With any other number, nobody can cast the
spell, but gems still can. `second_scarab` is another one that it takes, with its own gesture: 110 for diamond, or 0 for none. `chorizite` is 1 if it also takes a Chorizite. `loss`, from 0 to 1, is how likely someone whose skill isn't above `power` uses up each
taper or Chorizite. With more skill it's less, and for the scarab it's a tenth, 3% for platinum and mana, or 1% for diamond. Changes need a restart. `name` is what players read.

The spells that are there are temporary, like the NPCs: the server puts them back
when it starts. To keep a change to one, also set its `temporary` to 0. If new
characters shouldn't get it, set `place` to 0 as well, as a deleted row comes back.
`crates/gromnie-server-core/src/spells.rs` says where they come from.

Players also learn a spell from an item whose `spell` in `item_definitions` is its
number. That uses the item up. If the item's `kind` is 2048, it's a gem, which casts the spell on
whoever uses it instead. That uses it up too, unless its `unlimited_use` is 1. So far, it only
works if the spell's `effect` is 5 or 23, or 18 for a gem that opens a portal. Where that one leads is
in `portal`: the class of a portal in `portal_definitions`. Either way, the spell has to be in `spells`. Such a
gem with a `cooldown_id` and a `cooldown` can't be used again for that many seconds, and neither can
others with the same `cooldown_id`. That also works for items that give a contract and for essences,
see below. For other items, these two don't do anything yet, although clients show them.

If the item has a `pet`, it's an essence, which summons the pet of that class. Its name can have up to 29 letters, as the
owner's comes before it. The essence has as many charges as its `max_uses`, and each pet takes one. It stays
when none is left, but then summons nothing. If it has a `use_skill` and a `use_skill_level`, only those whose skill is
at least that high can use it.

If the item's `kind` is 1048576, it's a service. Nobody learns its spell: a vendor casts it, see above.

If the item's `kind` is 32768, it's a wand, whose holder can cast the spell on a monster or a
player in magic mode, with the item's own mana. That needs a `gesture`, the number of the
`Command` that the holder makes: only 224 (`UseMagicStaff`) works so far.

What spells tied characters to is in `ties` of `character_played` in the shard database: the ID of
a lifestone, the classes of two portals and that of the last portal that they went through, or 0 for
none.

## Recipes

`recipes` in the world database says what players can make: using the item `source`
on the item `target` makes `amount` of the item `result`, and tells the player
`text`. All three are classes of items. `source_used` and `target_used` are how many
of each that uses up, or 0 to keep them. `skill` is the number of the skill that it
needs, such as 39 for Cooking, and `difficulty` how hard it is. If either is 0, it
always works. If it fails, `failed_source_used` and `failed_target_used` are used up
instead, and the player is told `failed_text`. It doesn't work the other way around,
unless there's a recipe for that too. The server reads them once, when someone first
crafts, so changes need a restart. The five that are there are temporary, like the
NPCs: three for cooking, and two for the same pair of gems, which works both ways. `crates/gromnie-server-core/src/recipes.rs` says where they come from.

## Trying quests again

What a character did is in `character_stamps` in the shard database: the `quest`, how many `times`, and when
they last did. For a quest that counts kills, `times` is how many. This lists them:

```bash
wrangler d1 execute gromnie-shard --remote --command \
  "SELECT quest, times, datetime(stamped_at, 'unixepoch') AS last FROM character_stamps WHERE character_id = (SELECT id FROM characters WHERE name = 'Their Character' COLLATE NOCASE ORDER BY id LIMIT 1) ORDER BY quest"
```

To let a character do a quest again without waiting, reset its stamp. The name has to be exactly
as in the list:

```bash
wrangler d1 execute gromnie-shard --remote --command \
  "DELETE FROM character_stamps WHERE character_id = (SELECT id FROM characters WHERE name = 'Their Character' COLLATE NOCASE ORDER BY id LIMIT 1) AND quest = 'AxeBrogordQuest'"
```

Without the last part, it resets all that they have:

```bash
wrangler d1 execute gromnie-shard --remote --command \
  "DELETE FROM character_stamps WHERE character_id = (SELECT id FROM characters WHERE name = 'Their Character' COLLATE NOCASE ORDER BY id LIMIT 1)"
```

If they're in the world, have them leave and enter it again. For the native server, it's
`gromnie-server list-stamps "Their Character"`, `gromnie-server reset-stamp "Their Character" AxeBrogordQuest`
and `gromnie-server reset-stamp "Their Character" --all`.
[mechanics.md](../../docs/server/mechanics.md#trying-quests-again) says which stamps belong together.

## Giving a character experience

This leaves experience for a character, 1,000,000,000 here, which it gets when it enters the world
the next time:

```bash
wrangler d1 execute gromnie-shard --remote --command \
  "INSERT INTO waiting_experience (character_id, experience) SELECT id, amount FROM characters, (SELECT 1000000000 AS amount) WHERE name = 'Their Character' COLLATE NOCASE AND typeof(amount) = 'integer' AND amount BETWEEN 1 AND 4294967295 ORDER BY id LIMIT 1 ON CONFLICT (character_id) DO UPDATE SET experience = experience + excluded.experience WHERE experience + excluded.experience <= 4294967295 RETURNING experience"
```

It says how much waits now. If it says nothing, then nothing changed: there's no such character, or
the amount isn't a whole number from 1 on, or it would be more than 4,294,967,295, which is all that can
wait at once. For more, have the player enter the world in between.

It goes the way of what vassals earn while someone is away, because SQL can't work out levels. So the
player reads that it came from their vassals, it doesn't help them to recover from their deaths, and
what's more than the highest level takes is lost. For the native server, it's
`gromnie-server give-experience "Their Character" 1000000000`, which has none of these limits.

## Taking augmentations away

This takes all [augmentations](../../docs/server/mechanics.md#augmentations) away from a character, so that it can
buy them again:

```bash
wrangler d1 execute gromnie-shard --remote --command \
  "UPDATE character_stats SET stats = json_remove(stats, '$.augmentations') WHERE character_id = (SELECT id FROM characters WHERE name = 'Their Character' COLLATE NOCASE ORDER BY id LIMIT 1) AND json_extract(stats, '$.augmentations') IS NOT NULL"
```

They don't get the experience for them back. If they're in the world, have them leave and enter it again. For the
native server, it's `gromnie-server reset-augmentations "Their Character"`.

## Getting monsters back sooner

Monsters come back after [as long as in retail](../../docs/server/mechanics.md#when-monsters-come-back),
which is up to half an hour. If that takes too long while you try something, there are two ways:

- **Restart the server.** All monsters are there again then, as which ones are dead is only in memory. On
  Cloudflare, `wrangler deploy` restarts it. Everyone has to log in again.
- **Change the time,** also for good. `respawn` in `monster_placements` in the world database is in
  seconds, from 1 on. Set `temporary` to 0 too, or the server changes it back when it starts. The server
  only reads it when it starts, so restart it afterwards.

This has the Mud Golem Sludge Lord come back after 5 seconds. In the native server's folder
(`DATA_DIR`, or `gromnie-data`), while it's stopped:

```bash
sqlite3 gromnie-data/world.db \
  "UPDATE monster_placements SET respawn = 5, temporary = 0 WHERE class = 27255"
```

On Cloudflare, before you deploy again:

```bash
wrangler d1 execute gromnie-world --remote --command \
  "UPDATE monster_placements SET respawn = 5, temporary = 0 WHERE class = 27255"
```

With `temporary` = 1, the next start puts the usual time back. These are the classes and their names:

```sql
SELECT class, name, respawn FROM monster_placements JOIN monster_definitions USING (class) GROUP BY class, name, respawn
```

## Moderators

Nobody is a moderator until you say so. Have them log in once, then run this
with the exact name of their account:

```bash
wrangler d1 execute gromnie-auth --remote --command \
  "INSERT OR REPLACE INTO account_roles SELECT name, created_at, 'moderator' FROM accounts WHERE name = 'their-account'"
```

If it's `admin` instead, they can act on moderators too. The role counts from
their next login. For the native server, it's
`gromnie-server set-role their-account moderator`.

Advocates can only use some of the channels below. They're in another table,
where a higher role in `account_roles` counts instead:

```bash
wrangler d1 execute gromnie-auth --remote --command \
  "INSERT OR REPLACE INTO advocates SELECT name, created_at FROM accounts WHERE name = 'their-account'"
```

For the native server, it's `gromnie-server set-role their-account advocate`.

An account can be in both tables. To take every role away, delete it from both:

```bash
wrangler d1 execute gromnie-auth --remote --command \
  "DELETE FROM account_roles WHERE account = 'their-account'; DELETE FROM advocates WHERE account = 'their-account'"
```

Moderators type these in local chat, where nobody else sees them. All but the
last are about the account of the character that they name:

| Command | |
| --- | --- |
| `@boot character[, reason]` | End their connections |
| `@ban character, time[, reason]` | Keep them out for a time like `30m`, `12h` or `7d`, or `forever` |
| `@unban character` | |
| `@gag character[, time[, reason]]` | Keep them from talking and using commands, for 5 minutes by default |
| `@ungag character` | |
| `@reports` | Read the latest reports by players |

What moderators did is in the table `moderation_log`, and `sanctions` has the
bans and gags. Changes that you make there count from the next login.

### Channels

| Type | To talk to |
| --- | --- |
| `@abuse`, `@av1`, `@av2`, `@av3` | Advocates, moderators and admins |
| `@audit`, `@sentinel` | Moderators and admins. What moderators do shows on Audit |
| `@admin` | Admins |

`@index` shows the channels that you have, `@clist abuse` who is on one, and
`@off abuse` and `@on abuse` leave and join it. That's remembered for each
character. Nobody else can hear or find out about any of this, and losing a role
counts at once.

## Test it

```bash
worker-build --release --panic-unwind  # again after each change
cargo test --test e2e_d1 -- --ignored --test-threads=1                             # wrangler dev
GROMNIE_E2E_WORKER=workerd cargo test --test e2e_d1 -- --ignored --test-threads=1  # workerd
```
