# gromnie-server: left out for now

These are parts of mechanics that are in scope, where we built only some. This list isn't a decision
to build the rest, and nothing in it is scheduled. The maintainer decides:
[`mechanics.md`](mechanics.md) has the status of each mechanic, and
[`roadmap.md`](roadmap.md) has the plan for loot.

- Whoever builds only part of something adds an entry here in the same pull request.
- Whoever fills a gap removes its entry, or shortens it to what's still missing.
- Give the real reason, as it decides when the rest makes sense. "Only drops in higher loot tiers"
  is something else than "the captures don't show it".

Collected on 2026-12-31 from the other documents in this folder.

In the **Why** column:

- **Not recorded** means that the docs don't give a reason.
- **One or two examples** means that the maintainer approved the mechanic with that many, see
  [In, but not built yet](mechanics.md#in-but-not-built-yet).
- **Works the same** means that what's there already shows how the rest works.
- **Undecided** means that the maintainer has to decide first.
- **Later** and **out for now** are statuses that only the maintainer changes.

Links to [In](mechanics.md#in) lead to the large table there. The row's name follows the link.

## Sessions and characters

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| Character sheets and reports to a site | The same in the Cloudflare version | Not recorded | [In](mechanics.md#in), Character sheets |
| New characters, in their town, with starting items | The Training Academy, its Calling Stone, what came with Fletching, Alchemy and Lockpick, Gearknight tools, what Olthoi spit with | Retail used the Academy: they skip it here. Items: mostly their use isn't supported yet | [New characters](mechanics.md#new-characters) |
| Barber with `@barber` | A barber who stands in a town. A new body for those already near | The second: captures don't show it | [In](mechanics.md#in), Barber and Seeing players |

## Items and mana

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| Minor and Lesser Mana Stones in corpses, which vendors buy | Using them: taking an item's mana, filling items. What examining one shows | The maintainer left them out for now (2026-12-27) | [Random treasure](mechanics.md#random-treasure), [phase 7](roadmap.md#7-magic-items) |
| Temporary data for the items that are needed, one color and one armor layer each | More items and starting items, jewelry, colors of single items, layered armor, hiding a cloak | Temporary data. No jewelry data, no layered armor or cloaks yet | [In](mechanics.md#in), Carrying items and Wearing |
| Items with values of their own, and level, skill and attribute requirements for four items | Own protections, gems and requirements. Trained skills, vitals, kinds of creatures, heritage, owner, rank, using items | Not recorded | [Item requirements](mechanics.md#item-requirements), [Where we are](roadmap.md#where-we-are) |
| Books, and examining that shows value, burden, text and weapon numbers | Books anyone may change, more books, reading them on the ground or on hooks, how to use most items | Not recorded | [In](mechanics.md#in), Books and inscriptions |
| Empty packs can be moved and traded. Our own limits on how fast players act | Packs that aren't empty, and decisions on the limits for speed and for items on the ground | Undecided | [In](mechanics.md#in), Carrying items, Player trade, Simple quests |
| Food, drink and healing kits for health | Food that casts a spell or takes something, cooldowns, kits for stamina and mana | Not recorded | [In](mechanics.md#in), Food and drink, Healing kits |
| A few gems that cast a spell, and the Holtburg Portal Gem | Other portal gems, Asheron's Benediction, other dispel gems and sweets | Benediction: no spell here raises maximum health. Dispels: work the same | [In](mechanics.md#in), Gems that cast a spell, [Dispels](mechanics.md#dispels) |
| Staffs and the Staff of Frost cast a spell | Other such wands, the three spells for whoever holds the Staff of Frost, monsters that leave it | The server lacks the three spells. Else not recorded | [In](mechanics.md#in), Wands with a spell of their own |

## Loot

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| Random treasure of tier 1 | Tiers 2 to 8, item sets, ratings, epic cantrips | Later. Tiers 7 and 8 are for levels 150 and 180 | [Phase 8](roadmap.md#8-a-higher-tier), [Left out](roadmap.md#what-these-phases-leave-out) |
| Twelve classes of plain items | Retail's other classes. A roll for one leaves nothing | The plan was about a dozen classes, not hundreds | [Plain items](mechanics.md#plain-items): a definition and value fit for each |
| Magic items of five classes, spells of levels I to III | More classes, the missing spells, cantrips | A roll with a missing spell leaves nothing, so each new spell helps | [Magic items](mechanics.md#magic-items) |
| Weapons, armor, clothing and scrolls | Jewelry, gems, tableware, pet devices, cloaks, spirit items, gems set on items | Not recorded | [Phase 4](roadmap.md#4-random-plain-items-tier-1) |
| Some food, potions and Lead Peas | Ten foods and potions, Coalesced Mana, other peas, splitting peas | Ten: no definitions yet. Coalesced Mana: its effect is unknown | [Random treasure](mechanics.md#random-treasure) |
| Trophies that monsters leave | What they're for. The Muddy Towel and the Whole Chicken | Uses: not recorded. Those two: the server can't describe their colors | [In](mechanics.md#in), Corpses of monsters, [phase 1](roadmap.md#1-drops-with-a-chance) |
| Every Drudge Skulker leaves the same girth and axe (#410) | Retail rolled which items, and what they were like | Kept as the practical source for Salvaging and Tinkering | [Plain items](mechanics.md#plain-items) |
| Loot from normal monsters | Big monsters' treasure, rare items, Aetheria, cloaks, society armor, Olthoi slag, casinos, treasure "quality" | Later, rare enough to hardly matter, or mechanics of their own | [What these phases leave out](roadmap.md#what-these-phases-leave-out) |

## Crafting and tinkering

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| Recipes for bread and apple pie | More recipes, ones that make something on failure. Alchemy and Fletching | Temporary data. ACE World has no recipes with both ingredients here | [In](mechanics.md#in), Basic crafting, [In, but not built yet](mechanics.md#in-but-not-built-yet) |
| Salvaging steel and pine. Tinkering with these, granite and fire opal | Other materials, rest of Magic Item Tinkering. A way to find more granite, or any fire opal | Later: needs materials from random loot | [In, but not built yet](mechanics.md#in-but-not-built-yet), [Loot](roadmap.md#loot) |
| Crippling Blow, the one imbue | All other imbues | Later: needs materials from random loot | [Crippling Blow](mechanics.md#crippling-blow) |
| Salvaging and tinkering without extras | Augmentations (more units, better imbues) and foolproof bags | Undecided | [In, but not built yet](mechanics.md#in-but-not-built-yet) |

## Tailoring and dyes

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| Tailoring two kinds of girths | Other armor and clothes, weapon kit, layering and reduction tools | One or two examples. The weapon kit: later (the maintainer, 2026-12-30) | [Tailoring](mechanics.md#tailoring) |
| Two dyes for armor that monsters leave | Other dyes, clothes, Pathwarden armor, making dye from plants | The maintainer chose two colors, for armor | [Dyes for armor](mechanics.md#dyes-for-armor) |

## Spells

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| 98 spells, with levels II to VIII for only a few | All other spells and levels, and their scrolls | One or two examples. Other levels work the same | [In](mechanics.md#in), Casting spells |
| Bolts, and streaks, arcs, volleys and blasts of some damage types | The other types and levels | Works the same | [In](mechanics.md#in), Casting spells, [Volleys and blasts](mechanics.md#volleys-and-blasts) |
| Bolts, volleys and blasts | Rings, walls and other spells that throw several bolts | Not recorded | [Volleys and blasts](mechanics.md#volleys-and-blasts) |
| A few protections, attribute spells, vital spells and spells for others. Casting with a focus | Other attributes, skills, damage types and vitals. Casting without a focus | Works the same. Without a focus: not recorded | [In](mechanics.md#in), Casting spells |
| Four plain wands, and spells on some items | Orbs for other damage types, most wands that add war damage, more kinds of magic items, item spells that don't work yet | Missing requirements, spells or effects. More magic items: later | [In](mechanics.md#in), Casting spells, [Spells on items](mechanics.md#spells-on-items) |
| A few spells that help armor or harm weapons and shields | Other levels, banes and lures, Turn Blade, Leaden Weapon, Hermetic Void, Spirit Loather. Spells on thrown weapons | Works the same. Items in stacks can't have spells | [On armor](mechanics.md#spells-on-armor), [harm items](mechanics.md#spells-that-harm-items) |
| Six dispels | Lower levels, Creature dispels on others, fellowship and item dispels, dispels of helpful or all spells | Works the same. No capture has players cast some of these | [Dispels](mechanics.md#dispels) |
| Void Magic of level I | Higher levels. A Weakening Curse on the caster doesn't weaken their curses | Works the same. The second: not recorded | [Void Magic](mechanics.md#void-magic) |
| Spellbook, spell bars, scrolls of levels I to IV for sale | Removing spells, component amounts, starting Item Enchantment spells, vendors for levels V and VI | Starting spells: undecided. Else not recorded | [In](mechanics.md#in), Spellbook, [`protocol.md`](protocol.md#in-scope-not-supported-yet) |

## Combat

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| Weapons for one hand, a Training Spadone for two, bare hands | Spears, weapons that strike more than twice, fist weapons that slash, weapons that lower attack skill | There are none here. Spadone: one or two examples | [In](mechanics.md#in), Fighting in melee, Weapons for two hands |
| Changing weapons in a stance, hit sounds, kicks | A stance change when held items are dropped or given (now at once), sounds on armored monsters, shoe and glove damage | Stance and shoes: captures don't show enough. Sounds: not recorded | [In](mechanics.md#in), Fighting monsters in melee |
| A few bows, a crossbow, an atlatl and Throwing Daggers | Other bows, ammunition and thrown things, buying quarrels and darts, wielding part of a stack | One or two examples. Else not recorded | [In](mechanics.md#in), Bows and Thrown weapons |
| Arrows and daggers always arrive | Picking up missed ones, aiming ahead of moving targets | There's no physics | [In](mechanics.md#in), Bows |
| Regeneration with rest and Regeneration Self I | Other spells, augmentations, other rates for other monsters | Not recorded | [In](mechanics.md#in), Passive regeneration |
| Player Killer Lite, and Player Killers with two altars | A corpse for a Lite loser, other refusals after a fight, other altars, kills without a line for all | Corpse and line: captures aren't clear. Else not recorded | [In](mechanics.md#in), Player Killer Lite, Player Killers |
| PvP on normal servers | Servers where everyone is a player killer | Undecided | [In, but not built yet](mechanics.md#in-but-not-built-yet) |
| Corpses of players | Looks after a restart, the place of a death indoors | Indoors: as in ACE. Restart: not recorded | [In](mechanics.md#in), Corpses of players |

## Monsters

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| A few monsters, mostly around Holtburg | More monsters and detailed looks, what Assess Creature shows | Temporary data. Looks and Assess: undecided | [In](mechanics.md#in), Seeing monsters |
| Chasing within a circle or a floor, calling others | Chasing as far as retail, on hills and between rooms. Help from peaceful monsters | Needs ground heights and walls. ACE and GDLE disagree on peaceful ones | [In](mechanics.md#in), Monsters that chase |
| A monster picks anyone in reach each time | Keeping a target, preferring who is close or hurts most | Not recorded | `world/foes.rs` in `gromnie-server-core` |
| Monsters that cast, gesture or take a few steps | Turning again as a bolt leaves, aiming ahead, patrols further away, what they say | Not recorded | [In](mechanics.md#in), Monsters that cast and that pass the time |
| A shadow child with a bow | Changing to fists, elemental bows, more spells, crossbows, thrown weapons | Fists: rule unknown. Elemental: damage unknown. Else not recorded | [In](mechanics.md#in), Monsters that shoot |
| Experience for kills | Luminance | Not recorded | [In](mechanics.md#in), Monsters that die |

## Summoning

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| One essence, the Mud Golem, with 50 charges | Other essences, such as the six that Asenala also sold. Refilling | One or two examples. Refilling: out for now | [Summoning](mechanics.md#summoning) |
| A golem that fights from where it appeared | Pets that follow their owner, elemental pets | Out for now | [In, but not built yet](mechanics.md#in-but-not-built-yet) |
| Essences from a vendor or for new characters | Essences as random loot. Those rolls leave nothing | Out for now | [In, but not built yet](mechanics.md#in-but-not-built-yet) |
| Pets fight inside monsters' circles | Going where no monster lives, up to 58 m away | The server ignores hills, walls and trees | [Summoning](mechanics.md#summoning) |
| Three masteries at statues, stored and shown | Changing a mastery, essences that need one, the Necromancer's Flaming Hatchet | The only essence here needs none. Else not recorded | [Masteries](mechanics.md#masteries) |

## NPCs and vendors

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| About 30 NPCs that stand and speak, with scripts | Looks of some, Assess Creature, players using NPC names, sounds, speaking to all near | Undecided | [In](mechanics.md#in), NPCs that stand in one place, Simple quests |
| Vendors that buy and sell some of retail's wares | The other wares, what other vendors sell and at what rates, buying into other packs | Wares: not recorded. Else undecided | [In](mechanics.md#in), Vendors |
| One greeting per vendor | Other greetings, and lines when players buy, sell, come or go | Undecided | [Gestures](mechanics.md#npcs-that-turn-and-make-gestures) |
| Ianto takes one kind of note | Other currencies, his other six wares | One or two examples | [Vendors that take something else](mechanics.md#vendors-that-take-something-else) |
| Ten kinds of trade notes | Notes of 15,000, 20,000, 25,000 and 75,000 | The archmage we copy didn't sell them | [Trade notes](mechanics.md#trade-notes) |
| Walking up to things | Walking back to a vendor to buy, turning to near things, pickup animation, walking to use a carried item | Not recorded | [In](mechanics.md#in), Walking up to things |

## Quests and contracts

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| A few example quests, with stamps from items, kills and NPCs | Other quests, stamps from doors, a lifetime limit on taking an item | Quests and doors: undecided. Limit: not recorded | [In](mechanics.md#in), Simple quests, [Brogord's Axe](mechanics.md#brogords-axe) |
| Brogord's Axe | Flinrala's clothes, other lines and portal gem, Worcer, the axe's inscription | Not recorded | [Brogord's Axe](mechanics.md#brogords-axe) |
| First steps in Holtburg | Thorolf taking back other armor for a second chest, other towns, more starting items, NPC clothes | Not recorded | [First steps](mechanics.md#first-steps-in-holtburg) |
| Mukkir quest with two Mukkirs | A contract, the other 25, their spells, other plurals, other Royal Guards | It's the one example. Else not recorded | [Mukkirs](mechanics.md#mukkirs-for-the-royal-guard) |
| One golem hunter contract | Its sale, the other hunters, both rewards in one use, eating the pudding | It's the one example. Else not recorded | [Sludge Lords](mechanics.md#sludge-lords-for-aun-akuarea) |
| Holtburg part of Regicide | Other towns' parts, the fleeing bandit, other monsters, minion treasure, doors, chests | It's the one example. Minion treasure: tiers that are missing | [Regicide](mechanics.md#the-holtburg-part-of-regicide) |
| Monty takes 20 notes | His gamblers, and his trades for smaller notes | One or two examples | [Twenty notes](mechanics.md#twenty-notes-for-monty) |
| Three contracts from items, and part of the Holtburg starters | Doing their quests, their sale, the other starters, those of other towns | Sales wait for the quests. Other towns: undecided | [In, but not built yet](mechanics.md#in-but-not-built-yet) |
| Contracts that can be done once, at most 100 | Contracts that can be done again after a time, and other ones that count | Not recorded. Other counting ones are out | [In](mechanics.md#in), Contracts, [In, but not built yet](mechanics.md#in-but-not-built-yet) |

## Chests, locks and doors

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| One chest that fills up, with tier 1 | The cave's other chests, casino and quest chests, tier 2: it's empty half the time | One example. Tier 2 is phase 8. Items and spells are missing | [A chest that fills up](mechanics.md#a-chest-that-fills-up-again), [phase 5](roadmap.md#5-open-chests-that-refill) |
| Chests with a key and fixed contents, chests and doors | Random contents, the time the lid takes to move, keys for doors | Not recorded | [Chests](mechanics.md#chests) |
| Signs, and doors at cottages, cave and dungeon | Other doors and signs | Undecided | [In](mechanics.md#in), Signs, doors and houses |
| A locked door and sarcophagus, three lockpicks, in an empty dungeon | Other locks and picks, keys that others make, house door locks, the dungeon's monsters | One or two examples. Dungeon: not recorded | [Locks](mechanics.md#locks) |
| Picking costs 2 stamina | Tries that took 3, stopping the exhausted, Chorizite chests that resist | 3 and Chorizite: not clear why. Nobody in captures was exhausted | [Locks](mechanics.md#locks) |

## Housing

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| The 8 cottages of Evensong Settlement, guests by name | Villas, mansions, apartments, access for allegiances | Undecided | [In, but not built yet](mechanics.md#in-but-not-built-yet), [`protocol.md`](protocol.md#undecided) |
| Buying with pyreals, Writ and Iron Heart | Paying with trade notes, getting a Writ without the operator, the deed | Not recorded | [Houses](mechanics.md#houses) |
| Hooks for a few items, and a chest | Items that work on hooks, ceiling items, most hangable items, telling who loses chest access | No ceiling item here. Captures don't show the notice. Else not recorded | [Houses](mechanics.md#houses) |
| A rent warning when entering the world | Retail's repeated warnings | When retail sent them isn't known | [Houses](mechanics.md#houses) |

## Portals and travel

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| A few portals with level limits, two lifestones | Other portals and lifestones, retail's other portal limits | Undecided | [In](mechanics.md#in), Portals and Lifestones |
| One portal that needs a quest | Spells on such portals, the "done too long ago" text | The one quest here needs neither | [Regicide](mechanics.md#the-holtburg-part-of-regicide) |
| `/lifestone` and `/house recall` | Other recall commands, such as to the allegiance hometown | Not recorded | [In](mechanics.md#in), Recall commands, [`protocol.md`](protocol.md#in-scope-not-supported-yet) |

## Players and social

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| Experience for using some skills | Other skills | Later, with those mechanics | [In](mechanics.md#in), Experience for using skills |
| Fellows share experience for kills | Sharing NPC rewards, the invitation error after 30 seconds | No quest here has such a reward. Captures don't show enough | [In](mechanics.md#in), Fellowships |
| Logging off, squelches, others seeing a new level | What else retail allowed while logging off, refusing gifts from the squelched, what others see at a new level | Logoff: not recorded. Else undecided | [In](mechanics.md#in), Logout, Carrying items, Simple quests |
| Running and moderation tools | Others seeing the overloaded run slower. Advocate teleport, plugin queries, admin server version | Not recorded | [In](mechanics.md#in), Carrying items, [`protocol.md`](protocol.md#in-scope-not-supported-yet) |

## Unknown

Facts that the captures don't show, where we follow ACE or ACE World, make our own choice, or leave
something out. These are only the ones that players could notice most.
[`ace-differences.md`](ace-differences.md) has the differences from ACE.

- How monsters fight, their armor and where hits land come from ACE: [In](mechanics.md#in).
- How often monsters cast is mostly from ACE: [In](mechanics.md#in).
- How much damage the summoned golem does: [Summoning](mechanics.md#summoning).
- Whether retail let players sell an essence while its pet is out: [Summoning](mechanics.md#summoning).
- Fellows far away get less or no experience, only from ACE: [In](mechanics.md#in).
- How near fellows must be for a kill to count is from ACE:
  [Mukkirs](mechanics.md#mukkirs-for-the-royal-guard).
- The Regicide drops and 20 hour waits are from ACE World:
  [Regicide](mechanics.md#the-holtburg-part-of-regicide).
- How retail set the value of random items, so we fit our own: [Plain items](mechanics.md#plain-items).
- The factor of Crippling Blow at lower skills: [Crippling Blow](mechanics.md#crippling-blow).
- When exactly a looted chest gets new things: [Chests](mechanics.md#a-chest-that-fills-up-again).
- When vendors clear what players sold to them: [Sold items](mechanics.md#what-players-sold-to-vendors).
- How long an empty corpse stays if nobody opens it (#388): [In](mechanics.md#in).
- When a walk to something far gives up, after 15 seconds as ACE guesses: [In](mechanics.md#in).
- In which order a mana charge filled items: [Spells on items](mechanics.md#spells-on-items).
- Most rules of `/permit` beyond the client's help and texts are from ACE: [In](mechanics.md#in).
- Which attribute a bow or thrown weapon uses, and how much it counts, is from ACE: [In](mechanics.md#in).
- Void Magic fizzles right after War Magic, which is only from ACE: [Void Magic](mechanics.md#void-magic).
- Spells on items go on running out wherever the item is, mostly from ACE:
  [Spells on armor](mechanics.md#spells-on-armor).
