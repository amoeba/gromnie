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

Links to [In](mechanics.md#in) lead to the large table there. The names of its rows follow the link,
in italics.

## Sessions and characters

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| Character sheets and reports to a site | The same in the Cloudflare version | Not recorded | [In](mechanics.md#in) *Character sheets* |
| The operator can give experience to a character | All of that in the Cloudflare version: more than 4,294,967,295 at once, without a text about vassals, with less vitae for it, and refused beyond the highest level | SQL can't work out levels, so it goes the way of experience from vassals | A command that reaches the worker: [its README](../../crates/gromnie-server-worker/README.md#giving-a-character-experience) |
| New characters start in their town, others where they left | The Training Academy. Places that retail didn't let characters come back to | Academy: retail started there, they skip it here. Places: none can be reached yet | [In](mechanics.md#in) *World entry* |
| Starting items for most skills | What came with Fletching, Alchemy and Lockpick, Gearknight tools, what Olthoi spit with, the Calling Stone | Mostly their use isn't supported yet | [New characters](mechanics.md#new-characters) |
| Barber with `@barber` | A barber who stands in a town | Not recorded | [In](mechanics.md#in) *Barber* |
| New looks from the barber | A new body for those already near | Captures don't show what retail did | [In](mechanics.md#in) *Seeing players* |
| Text and error messages from the server | Pop-ups as system messages (NPC scripts can show some) | Not recorded | [In](mechanics.md#in) *System messages* |

## Items and mana

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| Minor and Lesser Mana Stones, which drain items and fill others | The Mana Stone, and the Moderate, Greater and Major ones | They only drop in higher loot tiers, from 2 to 5 on. The captures do show them | A row each and loot of these tiers. Their numbers are in [Mana stones](mechanics.md#mana-stones) |
| The Great Mana Charge | The seven other mana charges | Nothing here leaves or sells them | A row each, and something that leaves or sells them: [Mana stones](mechanics.md#mana-stones) |
| The same stones | Refusing to drain items that are Retained | Nothing here is Retained | A flag in the item's definition, and a check: [Mana stones](mechanics.md#mana-stones) |
| The same stones | Aetheria, Adjanite, Aligned, Enchanted and Unstable Mana Stones | Nobody has looked into what they do | [Mana stones](mechanics.md#mana-stones) |
| Temporary data for the items that are needed, one color and one armor layer each | More items and starting items, jewelry, colors of single items, layered armor | Temporary data. No jewelry data, no layered armor yet | [In](mechanics.md#in) *Carrying items*, *Wearing and holding items* |
| How often the effects of cloaks come | Retail's own formula, and what small hits do: they made cloaks take damage away more often than ours predicts | Nobody knows it. Ours is an estimate from 233 captured effects, and two players account for 122 of these | More captures, or a source. All of it is in `chance` in `cloaks.rs`: [Cloaks](mechanics.md#cloaks) |
| A cloak takes 100 from a tick of curses by players and monsters together, and 200 if they're all from monsters | How retail counted a mixed tick | No capture shows one | A capture of one: [Cloaks](mechanics.md#cloaks) |
| The same two: Cloak and Chevron Cloak, both with the set for Melee Defense | Nine more common classes (44849, and 44851 to 44858), 37 more sets, the three Shrouds of Darkness and the rings as effects, and each class with any effect and set | One or two examples. The Shrouds and rings also need spells with many projectiles at once, which we don't have | A row for each class, and values of each item for its set and effect: [Cloaks](mechanics.md#cloaks) |
| The same two | The 258 of 2,666 captured cloaks that need level 180: 251 have a rating, and 7 don't | We have no ratings, and don't know why the 7 need that level | Ratings in fights: [Cloaks](mechanics.md#cloaks) |
| Items with values of their own | Own protections, gems and wield requirements | Not recorded | [Where we are](roadmap.md#where-we-are) |
| Level, skill and attribute requirements for four items | Trained or specialized skills, vitals, attributes with spells, creature kinds, heritage, owner, allegiance rank | Not recorded | [Item requirements](mechanics.md#item-requirements) |
| The same | Requirements for using items, such as some gems | Approved, not built yet | [In, but not built yet](mechanics.md#in-but-not-built-yet) |
| Refusing to wield | Telling the client where an item is after other refusals, such as of attuned items | Not recorded | [Item requirements](mechanics.md#item-requirements) |
| Players inscribe items and write in books | Decisions on how fast they may inscribe, and what they see if a page can't be given or added | Undecided | [In](mechanics.md#in) *Books and inscriptions* |
| Books, and examining that shows value, burden, text and weapon numbers | Books anyone may change, more books, reading them on the ground or on hooks, how to use most items | Not recorded | [In](mechanics.md#in) *Books and inscriptions* |
| Empty packs can be moved, traded and handed in | The same with packs that aren't empty | Undecided | [In](mechanics.md#in) *Carrying items*, *Player trade*, *Simple quests* |
| Our own limits on how fast players act and on items on the ground | Decisions on moving items, shortcuts, offering and agreeing in trades, handing in, and the ground limits | Undecided | [In](mechanics.md#in) *Carrying items*, *Player trade*, *Simple quests* |
| Items on the ground disappear as in retail, mostly | Why some items without a value disappeared within a minute. Here they stay 10 | Not known | [In](mechanics.md#in) *Carrying items* |
| Food and drink that give vitals | Food that casts a spell or takes something, cooldowns, eating a Tasty Pudding | Not recorded | [In](mechanics.md#in) *Food and drink* |
| Healing kits for health | Kits for stamina and mana | Not recorded | [In](mechanics.md#in) *Healing kits* |
| A few gems that cast a spell, and the Holtburg Portal Gem | Other portal gems, such as to the Town Network, Asheron's Benediction, other dispel gems and sweets | Benediction: no spell here raises maximum health. Dispels: work the same. Portals: not recorded | [In](mechanics.md#in) *Gems that cast a spell*, [Dispels](mechanics.md#dispels) |
| Staffs and the Staff of Frost cast a spell | Other such wands, the three spells for whoever holds the Staff of Frost, monsters that leave it | The server lacks the three spells. Else not recorded | [In](mechanics.md#in) *Wands with a spell of their own* |

## Loot

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| Random treasure of tier 1 | Tiers 2 to 8 | Later | [Phase 8](roadmap.md#8-a-higher-tier) |
| The same | Item sets, ratings and epic cantrips of tiers 7 and 8 | For levels 150 and 180. The old treasure table lacks them | [Left out](roadmap.md#what-these-phases-leave-out) |
| Twelve classes of plain items | Retail's other classes. A roll for one leaves nothing | The plan was about a dozen classes, not hundreds | [Plain items](mechanics.md#plain-items): a definition and value fit for each |
| Magic items of five classes, spells of levels I to III | More classes, the missing spells, cantrips | A roll with a missing spell leaves nothing, so each new spell helps | [Magic items](mechanics.md#magic-items) |
| Weapons, armor, clothing and scrolls | Jewelry, gems, tableware, pet devices, spirit items, gems set on items | Not recorded | [Phase 4](roadmap.md#4-random-plain-items-tier-1) |
| Cloaks, only from a vendor or the operator | Monsters and chests that leave cloaks | Put off by the maintainer on 2026-12-31, and wanted later. The vendor, Shopkeeper Renald the Elder, is the stand-in | The rolls are there: 1% of magic items, and they leave nothing. It takes the highest level by tier, the effect, set and look of each, what a roll for a Shroud or a ring leaves, and no cloaks at the vendor anymore. All numbers are in [Cloaks as loot, later](mechanics.md#cloaks-as-loot-later), and the plan is [phase 9](roadmap.md#9-cloaks) |
| Some food, potions and Lead Peas | Ten foods and potions, Coalesced Mana, other peas, splitting peas | Ten: no definitions yet. Coalesced Mana: no source says what it did. Peas: not recorded | [Random treasure](mechanics.md#random-treasure) |
| Trophies that monsters leave | What they're for. The Muddy Towel and the Whole Chicken | Uses: nobody wants them yet. Those two: the server can't describe their colors | [In](mechanics.md#in) *Corpses of monsters*, [phase 1](roadmap.md#1-drops-with-a-chance) |
| Corpses of normal monsters | Treasure from big monsters, rare items and their corpses | Later | [In](mechanics.md#in) *Corpses of monsters* |
| Loot from monsters and chests | Aetheria, society armor, Olthoi slag, casinos, treasure "quality" | Own mechanics, or nobody knows what quality did | [What these phases leave out](roadmap.md#what-these-phases-leave-out) |

## Crafting and tinkering

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| Recipes for bread and apple pie | More recipes, ones that make something on failure or only use things up sometimes | Temporary data | [In](mechanics.md#in) *Basic crafting* |
| No Alchemy or Fletching | Recipes for them | ACE World has none where players could get both ingredients here | [In, but not built yet](mechanics.md#in-but-not-built-yet) |
| The clap | Whether anything interrupts it | Undecided | [In](mechanics.md#in) *Basic crafting* |
| Salvaging steel and pine | Other materials | Not recorded | [In](mechanics.md#in) *Salvaging* |
| Tinkering with steel, pine, granite and fire opal | Other materials for weapons, the rest of Magic Item Tinkering | Later: needs materials from random loot | [In, but not built yet](mechanics.md#in-but-not-built-yet), [Loot](roadmap.md#loot) |
| Granite from Thorolf, one bag for each character. Fire opal only from the operator | More granite, and any fire opal in the world | Not recorded. No loot is made of them | [In](mechanics.md#in) *Tinkering*, [Where we are](roadmap.md#where-we-are) |
| Crippling Blow, the one imbue | All other imbues | Later: needs materials from random loot | [Crippling Blow](mechanics.md#crippling-blow) |
| Salvaging and tinkering without extras | Augmentations (more units, better imbues) and foolproof bags | Undecided | [In, but not built yet](mechanics.md#in-but-not-built-yet) |

## Tailoring and dyes

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| Tailoring two kinds of girths | Other armor and clothes, the layering and reduction tools | One or two examples | [Tailoring](mechanics.md#tailoring) |
| The same | The kit for weapons | Later | [Tailoring](mechanics.md#tailoring) |
| Two dyes for armor that monsters leave | Dyes for anything but armor, such as clothes | Undecided | [In, but not built yet](mechanics.md#in-but-not-built-yet) |
| The same | Other colors, the Pathwarden armor, making dye from plants | The maintainer chose two colors for armor. Else not recorded | [Dyes for armor](mechanics.md#dyes-for-armor) |

## Spells

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| 98 spells, with levels II to VIII for only a few | All other spells and levels, and their scrolls | One or two examples. Other levels work the same | [In](mechanics.md#in) *Casting spells*, *Spellbook, spell bars and scrolls* |
| Bolts, and streaks, arcs, volleys and blasts of some damage types | The other types and levels | Works the same | [In](mechanics.md#in) *Casting spells*, [Volleys and blasts](mechanics.md#volleys-and-blasts) |
| Bolts, volleys and blasts | Rings, walls and other spells that throw several bolts | Not recorded | [Volleys and blasts](mechanics.md#volleys-and-blasts) |
| A bolt on its way | Its hit after the caster died or left | Not recorded | [In](mechanics.md#in) *Casting spells* |
| A few protections, attribute spells, vital spells and spells for others | Other attributes, skills, damage types, vitals and spells for others | Works the same | [In](mechanics.md#in) *Casting spells* |
| Casting with a focus | Casting without one, which takes other components | Not recorded | [In](mechanics.md#in) *Casting spells* |
| Spells that change attributes | Showing them in green or red when examining a player | Not recorded | [In](mechanics.md#in) *Casting spells* |
| Four plain wands | Six orbs like the Searing Orb, and most wands that add war damage | Orbs: not recorded. Most wands need requirements or effects that don't work | [In](mechanics.md#in) *Casting spells* |
| Spells on some worn and held items | Item spells that don't work yet, such as War Magic Mastery Self VI | The server doesn't have those spells | [Spells on items](mechanics.md#spells-on-items) |
| Magic items of a few kinds | More kinds of magic items | Later | [In](mechanics.md#in) *Spells on items* |
| Two spells that help armor | Other levels and other banes. Items that someone else offers in a trade as targets | Levels and banes: work the same. Trade: not recorded | [Spells on armor](mechanics.md#spells-on-armor) |
| Three spells that harm items | Other levels, Turn Blade, Leaden Weapon, Hermetic Void, Spirit Loather, lures. Spells on thrown weapons | Works the same. Items in stacks can't have spells | [Spells that harm items](mechanics.md#spells-that-harm-items) |
| Six dispels | Levels I to VI, Creature dispels on others, dispels for a fellowship, for items, and of helpful or all spells | Levels and Creature: work the same. Items, helpful, all: no player cast them. Fellowship: not recorded | [Dispels](mechanics.md#dispels) |
| Dispels name what ended | A spell that was cast again, named in its old place | Not recorded | [Dispels](mechanics.md#dispels) |
| Void Magic of level I | Higher levels | Works the same | [Void Magic](mechanics.md#void-magic) |
| Curses of Void Magic | A Weakening Curse on the caster making their curses weaker | Not recorded | [Void Magic](mechanics.md#void-magic) |
| Spellbook and spell bars | Removing spells, how many components to buy, spells of Item Enchantment at creation and of schools trained later, how fast bars change | Undecided | [In](mechanics.md#in) *Spellbook, spell bars and scrolls*, [`protocol.md`](protocol.md#in-scope-not-supported-yet) |
| Scrolls of levels I to IV for sale | Vendors for levels V and VI, and for Summon Portal II and III | Not recorded | [In, but not built yet](mechanics.md#in-but-not-built-yet) |

## Combat

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| Weapons for one hand and bare hands | Weapons that strike more than twice, or both once and several times, fist weapons that slash and pierce | Not recorded | [In](mechanics.md#in) *Fighting monsters in melee* |
| The same | Weapons that lower attack skill | There are none here | [In](mechanics.md#in) *Fighting monsters in melee* |
| A Training Spadone for two hands | Spears and other two-handed weapons, which hit one target | One or two examples | [In](mechanics.md#in) *Weapons for two hands* |
| A weapon in each hand | The exact limit of the power bar between thrusts and slashes | Captures have one swing in the range | [In](mechanics.md#in) *One weapon in each hand* |
| Changing weapons in a fighting stance | A stance change when held items are dropped, given or put in a chest. Now it's at once | Captures don't show how it was | [In](mechanics.md#in) *Fighting monsters in melee* |
| Hit sounds, kicks, gloves | Sounds of hits on armored monsters, damage of shoes and gloves | Shoes: no source shows it well enough. Else not recorded | [In](mechanics.md#in) *Fighting monsters in melee* |
| A few bows, a crossbow, an atlatl and Throwing Daggers | Other bows, ammunition and things to throw, such as spell phials. Buying quarrels and darts, part of a stack | One or two examples for thrown. Else not recorded | [In](mechanics.md#in) *Bows*, *Thrown weapons* |
| Arrows and daggers that are used up | Picking up missed ones, aiming ahead of moving targets, other aim at high and low targets | Not recorded | [In](mechanics.md#in) *Bows*, *Thrown weapons* |
| Regeneration with rest and Regeneration Self I | Other spells, the [augmentation](#augmentations) for it, other rates for other monsters | Not recorded | [In](mechanics.md#in) *Passive regeneration* |
| Player Killer Lite | A corpse for the loser, other refusals after a fight, recall during the 15 seconds | Captures aren't clear on the corpse. Recall: as in ACE. Else not recorded | [In](mechanics.md#in) *Player Killer Lite* |
| Player Killers with two altars | All other altars, kills without a line for everyone | Line: captures show no reason for it. Altars: not recorded | [In](mechanics.md#in) *Player Killers* |
| PvP on normal servers | Servers where everyone is a player killer | Undecided | [In, but not built yet](mechanics.md#in-but-not-built-yet) |
| Corpses of players, lifestone protection | After a restart: the look, the owner's opening, the protection. The place of a death indoors | Indoors: as in ACE. Restart: not recorded | [In](mechanics.md#in) *Corpses of players*, *Players who die* |
| Vitae | The time of the last death, which the client gets as now | Not recorded | [In](mechanics.md#in) *Vitae* |

## Monsters

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| A few monsters, mostly around Holtburg, with temporary data | What Assess Creature shows, and more detailed looks | Undecided | [In](mechanics.md#in) *Seeing monsters* |
| The same | Data for more monsters | Temporary data | [In](mechanics.md#in) *Seeing monsters* |
| Chasing within a circle or a floor, calling others | Chasing as far as retail, on hills and between rooms | Needs the heights of the ground. The server knows no walls | [In](mechanics.md#in) *Monsters that chase* |
| The same | Help from peaceful monsters, and monsters that stay when others are attacked | ACE and GDLE disagree on peaceful ones. Why some stayed isn't known | [In](mechanics.md#in) *Monsters that chase* |
| A monster picks anyone in reach each time | Keeping a target, preferring who is close or hurts most | Not recorded | `world/foes.rs` in `gromnie-server-core` |
| Monsters that cast | Turning again as a bolt leaves, aiming ahead of players | Not recorded | [In](mechanics.md#in) *Monsters that cast* |
| Monsters that come back after a time of their own | Another monster in the same place. Outdoors, retail put one of another kind there at the next look, mostly after a minute: 60.0 seconds after a Chicken, a Black Rabbit stood there, or the other way round. The first kind only came back once its own delay was over, and by chance | Needs places that pick from many kinds, up to 54 in ACE World, and data for all of those | [When monsters come back](mechanics.md#when-monsters-come-back) |
| The same | A common beat for a group: whoever died later than the first took up to one look longer | Each monster has its own time here. The other monsters of most groups are missing anyway | [When monsters come back](mechanics.md#when-monsters-come-back) |
| A Mud Golem and a Mud Golem Sludge Lord, far apart | The up to 8 Mud Golems around each Sludge Lord, which fell with it in the captures | One or two examples. Falling together needs a link between monsters | `monsters/sludge_lord.rs` in `gromnie-server-core` |
| Monsters that gesture or take a few steps | Patrols further away, and what they say | Not recorded | [In](mechanics.md#in) *Monsters that pass the time* |
| A shadow child with a bow | Changing to fists, elemental bows, more spells, crossbows, thrown weapons, the rest of its random treasure | Fists: rule unknown, and nothing stops arrows. Elemental: damage unknown. Else not recorded | [In](mechanics.md#in) *Monsters that shoot* |
| Experience for kills | Luminance | Not recorded | [In](mechanics.md#in) *Monsters that die* |

## Changing skills and attributes

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| Five [gems](mechanics.md#changing-skills-and-attributes) from the operator | The temples where players got them | The maintainer wants them only from the operator for now | [The temples](#the-temples) |
| Gems for Summoning, and from Strength to Coordination | Those for the other skills and attributes | Works the same. One or two examples | A row each in `items/definitions.rs`, and for attributes two recipes each |
| Lowering Summoning | Skills that everyone has for free: Arcane Lore, Jump, Loyalty, Magic Defense, Run and Salvaging | No gem here is for one. No capture shows it | In ACE, they stay trained, and only the experience comes back, with the text 0x4D9 (`CannotUntrainSkillButRecoveredXP`). Now, it's refused |
| The same | Skills specialized by an augmentation, such as tinkering | There are no such [augmentations](#augmentations) here | In ACE, only the experience comes back, with the text 0x55C |
| Gems that stay until they're used | Volatile gems for attributes, which are gone after 15 minutes | They came from Asheron's Castle, far from Holtburg, which isn't here | Items that end after a time |

### The temples

What someone needs to know to build them. **ACE World** marks what no capture shows. If they're built, the maintainer wants
retail's waiting times, and all 15 herbs and riddles.

- **The way in:** the Guardian of the Temple of Forgetfulness (class 22754) stands at 88.8N, 0.1E (cell 7FEE001C), and that of Enlightenment
  (22753) in cell 7F15001F. Using one, players read a riddle such as "Bring me the essence of Malar and I will let you
  pass." Whoever gives the right herb is teleported inside, so NPCs have to be able to teleport players, which they can't yet. For a wrong
  one they say "That is not what I asked for! Try again!" ACE World asks for level 25.
- **Seven riddles from the captures:** Cruath is Ginseng, Jevak Myrrh, Malar Hyssop, Puish Saffron, Roiga Yarrow, Volae Eyebright and Zojak
  Hawthorn. The other eight herbs are only in ACE World: Bistort, Comfrey, Damiana, Dragonsblood, Mandrake, Mugwort, Vervain and
  Wormwood.
- **Getting there from Holtburg:** Jeeves in Hotel Swank sells all 15 herbs (ACE World). The hotel's portal called Surface that we have
  (22760) leads next to the Guardian of Forgetfulness, and another one (22756, in cell 018A0201) next to that of Enlightenment (ACE World).
- **Inside,** in the dungeons 5D48 and 5D47, Servants give a Token of Modification (32399), and wardens take one and give a gem. The Wardens of
  Enlightenment want no token, and nobody has to wait for them.
- **Waiting times:** Gems of Forgetfulness come four at once, then one after 6 days each, which the wardens call a week, from the 9th on after two
  weeks and from the 17th on after three. Gems of Lowering and of Raising come nine of each at once, then one a week, and from the 19th on every two
  weeks. The operator can [reset stamps](mechanics.md#trying-quests-again), which makes these times testable if they're kept as stamps.
- **Asheron's Castle,** through a portal (35293) about 10.7 km from Holtburg, also had Wardens of Enlightenment and the volatile gems, but no
  Forgetfulness.

## Augmentations

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| Two [gems](mechanics.md#augmentations) from the operator | The trainers who had them, and the blank gems that they took | The maintainer wants them only from the operator for now | [The trainers](#the-trainers) |
| Might of the Seventh Mule and Enduring Enchantment | All others, such as those for attributes, resistances, skills, spells that last longer, or fewer items lost at death | One or two examples | A row in `items/definitions.rs`, a kind in `augmentations.rs`, and what it does. In ACE, all six for attributes share a limit of 10, and all for resistances one of 2, with the refusal 0x558 (`AugmentationTypeUsedTooManyTimes`). The highest sums in the captures were the same |
| Paying with experience | Augmentations that cost luminance | Luminance is out | Other numbers (`PropertyInt` from 333 on) and texts |
| `reset-augmentations` takes all of them away | Taking away a single one, or a refund | Not needed for trying them out | `give-experience` gives back what they cost |

### The trainers

What someone needs to know to build them:

- **Each gem had one trainer,** who takes a Blank Augmentation Gem (29295) and gives their own gem at once. In the
  captures, that happened within seconds of buying the augmentation.
- **Might of the Seventh Mule:** Husoon (28689) in cell 8090000F, about 10.5 km from Holtburg. **Enduring
  Enchantment:** Erik Festus (28690) in cell 11340147, about 38 km away. The places are ACE World's. None was in
  Holtburg. The nearest were in Cragstone, about 5 km away, for tinkering and salvaging.
- **Blank gems** came from other NPCs, all known only from ACE World apart from Fiun Rehlyun (28698), who took a
  token for one in a capture. The others are Sir Bellas (28716), Donatello Linante (34259), three Operations
  Specialists and Marid. Nalicana gave them for luminance, which is out.

## Summoning

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| One essence, the Mud Golem, with 50 charges | Other essences, such as the six that Asenala also sold | One or two examples | [Summoning](mechanics.md#summoning) |
| Essences that run out | Refilling them | Out for now | [Summoning](mechanics.md#summoning) |
| A golem that fights from where it appeared | Pets that follow their owner, elemental pets | Out for now | [In, but not built yet](mechanics.md#in-but-not-built-yet) |
| Essences from a vendor or for new characters | Essences as random loot. Those rolls leave nothing | Out for now | [In, but not built yet](mechanics.md#in-but-not-built-yet) |
| Pets fight inside monsters' circles | Going where no monster lives, up to 58 m away | The server ignores hills, walls and trees | [Summoning](mechanics.md#summoning) |
| A golem that others see | Its stance, which retail sent | Left out as for monsters | [Summoning](mechanics.md#summoning) |
| Three masteries at statues, stored and shown | Changing a mastery, the Necromancer's Flaming Hatchet | Not recorded | [Masteries](mechanics.md#masteries) |
| The same | Essences that need a mastery | The only essence here needs none | [Masteries](mechanics.md#masteries) |

## NPCs and vendors

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| About 30 NPCs that stand and speak | Looks of some, Assess Creature, players using NPC names | Undecided | [In](mechanics.md#in) *NPCs that stand in one place and speak* |
| Scripts that speak, give, take and ask | Other things NPCs did when given something, such as sounds or speaking to all near | Undecided | [In](mechanics.md#in) *Simple quests* |
| Vendors that buy and sell | What other vendors sell and at what rates, buying into other packs | Undecided | [In](mechanics.md#in) *Vendors* |
| Some of retail's wares | The rest, such as old components, portal gems, weapons, tools and wands | Not recorded | [In](mechanics.md#in) *Vendors* |
| One greeting per vendor | Lines when players buy, sell, come or go | Undecided | [In](mechanics.md#in) *Vendors*, [Gestures](mechanics.md#npcs-that-turn-and-make-gestures) |
| The same | Other greetings | Not recorded | [Gestures](mechanics.md#npcs-that-turn-and-make-gestures) |
| Ianto takes one kind of note | Other currencies, his other six wares | One or two examples | [Vendors that take something else](mechanics.md#vendors-that-take-something-else) |
| Ten kinds of trade notes | Notes of 15,000, 20,000, 25,000 and 75,000 | The archmage we copy didn't sell them | [Trade notes](mechanics.md#trade-notes) |
| Walking up to things | A walk to a vendor who's too far away to buy or sell after the window opened | Not recorded | [In](mechanics.md#in) *Walking up to things* |
| The same | Turning to near things, pickup animation, walking to use a carried item (apart from healing kits, keys and lockpicks) | Not recorded | [In](mechanics.md#in) *Walking up to things* |
| The same | Showing the walk to those who come near during it, or just saw a jump | Not recorded | [In](mechanics.md#in) *Walking up to things* |

## Quests and contracts

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| A few example quests | Which other quests there should be | Undecided | [In](mechanics.md#in) *Simple quests* |
| Stamps from items, kills and NPCs | Stamps from doors and other things, a lifetime limit on taking an item, other things NPC scripts did | Doors: undecided (`stamps.rs`). Else not recorded | [Brogord's Axe](mechanics.md#brogords-axe) |
| Brogord's Axe | Flinrala's clothes, other lines and portal gem, Worcer, the axe's inscription | Not recorded | [Brogord's Axe](mechanics.md#brogords-axe) |
| First steps in Holtburg | Thorolf taking back other armor and the robe, for a second chest | Left out, reason not recorded | [First steps](mechanics.md#first-steps-in-holtburg) |
| The same | Other towns' Pathwardens, more starting items, new tokens for old characters, NPC clothes | Not recorded | [First steps](mechanics.md#first-steps-in-holtburg) |
| Mukkir quest with two Mukkirs | A contract, the other 25, their spells, other plurals, other Royal Guards | It's the one example. Else not recorded | [Mukkirs](mechanics.md#mukkirs-for-the-royal-guard) |
| One golem hunter contract | Its sale, the other hunters, both rewards in one use, eating the pudding | It's the one example. Else not recorded | [Sludge Lords](mechanics.md#sludge-lords-for-aun-akuarea) |
| Holtburg part of Regicide | Other towns' parts, the fleeing bandit, other monsters, doors and chests | It's the one example. Else not recorded | [Regicide](mechanics.md#the-holtburg-part-of-regicide) |
| The same | The minions' random treasure | Its types and tiers are missing | [Regicide](mechanics.md#the-holtburg-part-of-regicide) |
| The same | Sleeping Hollow Minions, the spherule's glow on the ground | Not recorded | [Regicide](mechanics.md#the-holtburg-part-of-regicide) |
| Monty takes 20 notes | His gamblers, and his trades for smaller notes | One or two examples | [Twenty notes](mechanics.md#twenty-notes-for-monty) |
| Three contracts from items | Doing their quests. Contracts for sale, and Barkeeper Wilomine who sold them | Sales wait until players can do the first quest | [In, but not built yet](mechanics.md#in-but-not-built-yet) |
| Part of the Holtburg starter contracts | The rest of them | Approved, not built yet | [In, but not built yet](mechanics.md#in-but-not-built-yet) |
| The same | Starter contracts of other towns | Undecided | [In, but not built yet](mechanics.md#in-but-not-built-yet) |
| Contracts that can be done once, at most 100 | Contracts done again after a time | Not recorded. Other contracts that count something are out | [In](mechanics.md#in) *Contracts*, [In, but not built yet](mechanics.md#in-but-not-built-yet) |

## Chests, locks and doors

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| One chest that fills up, with tier 1 | Tier 2 and more items: it's empty half the time | Tier 2 is phase 8. Items and spells are missing | [A chest that fills up](mechanics.md#a-chest-that-fills-up-again) |
| The same | The cave's other chests, casino and quest chests | One chest is the example | [Phase 5](roadmap.md#5-open-chests-that-refill) |
| Chests with a key and fixed contents | Random contents, as retail's sarcophagus had | Not recorded | [Where we are](roadmap.md#where-we-are) |
| Chests and doors | More chests that stay unlocked, the time the lid takes to move, keys for doors | Not recorded | [In](mechanics.md#in) *Chests* |
| Signs, and doors at cottages, cave and dungeon | Other doors and signs | Undecided | [In](mechanics.md#in) *Signs, doors and houses* |
| A locked door and sarcophagus, three lockpicks, in an empty dungeon | Other locks and picks, keys that others make, house door locks, the dungeon's monsters | One or two examples. Dungeon: not recorded | [Locks](mechanics.md#locks) |
| Weaken Lock I and VI, Strengthen Lock I | The other levels | Works the same | [Locks](mechanics.md#locks) |
| Picking costs 2 stamina | Tries that took 3, stopping the exhausted, Chorizite chests that resist | 3 and Chorizite: not clear why. Nobody in captures was exhausted | [Locks](mechanics.md#locks) |

## Housing

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| The 8 cottages of Evensong Settlement, guests by name | Villas, mansions, apartments, access for allegiances | Undecided | [In, but not built yet](mechanics.md#in-but-not-built-yet), [`protocol.md`](protocol.md#undecided) |
| Buying with pyreals, Writ and Iron Heart | Paying with trade notes, getting a Writ without the operator, the deed | Not recorded | [Houses](mechanics.md#houses) |
| Hooks for a few items | Items that work on hooks, ceiling items, most hangable items, hooks on roofs | No ceiling item here, these cottages have no roof hooks. Else not recorded | [Houses](mechanics.md#houses) |
| A house chest | Telling a player who loses the right while looking in | Captures don't show it, and ACE has none | [Houses](mechanics.md#houses) |
| A rent warning when entering the world | Retail's repeated warnings | When retail sent them isn't known | [Houses](mechanics.md#houses) |

## Portals and travel

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| A few portals with level limits, two lifestones | Other portals and lifestones, retail's other portal limits | Undecided | [In](mechanics.md#in) *Portals*, *Lifestones* |
| One portal that needs a quest | Spells on such portals, the "done too long ago" text | The one quest here needs neither | [Regicide](mechanics.md#the-holtburg-part-of-regicide) |
| `/lifestone` and `/house recall` | Other recall commands, such as to the allegiance hometown | Not recorded | [In](mechanics.md#in) *Recall commands*, [`protocol.md`](protocol.md#in-scope-not-supported-yet) |

## Players and social

| What we have | What's missing | Why | What it would take / where to read more |
| --- | --- | --- | --- |
| Experience for using some skills | Other skills | Later, with those mechanics | [In](mechanics.md#in) *Experience for using skills* |
| Fellows share experience for kills | Sharing NPC rewards, the invitation error after 30 seconds | No quest here has such a reward. Captures don't show enough | [In](mechanics.md#in) *Fellowships* |
| Logging off | What else retail allowed meanwhile, such as tells | Not recorded | [In](mechanics.md#in) *Logout animation* |
| Squelches, and new levels of fellows | Refusing gifts from the squelched, what others near see at a new level | Undecided | [In](mechanics.md#in) *Carrying items*, *Simple quests* |
| Examining players | The fishing skill | The server doesn't have it | [In](mechanics.md#in) *Examining players* |
| Running and moderation tools | Others seeing the overloaded run slower. Advocate teleport, plugin queries, admin server version | Not recorded | [In](mechanics.md#in) *Carrying items*, [`protocol.md`](protocol.md#in-scope-not-supported-yet) |

## Unknown

Facts that the captures don't show, where we follow ACE or ACE World, make our own choice, or leave
something out. These are only the ones that players could notice most.
[`ace-differences.md`](ace-differences.md) has the differences from ACE.

- Monsters' armor on each body part, and where hits land, are from ACE World, and used as in ACE:
  [In](mechanics.md#in) *Fighting monsters in melee*.
- How often the golems cast is from ACE, and the shadow child from ACE World:
  [In](mechanics.md#in) *Monsters that cast*, *Monsters that shoot*.
- How much damage the summoned golem does: [Summoning](mechanics.md#summoning).
- Whether retail let players drop, give or sell an essence while its pet is out:
  [Summoning](mechanics.md#summoning).
- How long retail waited for an answer about changing a skill or an attribute, and what it did with a skill that a worn item
  needs: [Changing skills and attributes](mechanics.md#changing-skills-and-attributes).
- What retail told players who had too little experience for an augmentation, or had it already:
  [Augmentations](mechanics.md#augmentations).
- Fellows far away get less or no experience, only from ACE: [In](mechanics.md#in) *Fellowships*.
- How near fellows must be for a kill to count is from ACE:
  [Mukkirs](mechanics.md#mukkirs-for-the-royal-guard).
- The Regicide drops and 20 hour waits are from ACE World:
  [Regicide](mechanics.md#the-holtburg-part-of-regicide).
- How retail set the value of random items, so we fit our own:
  [Plain items](mechanics.md#plain-items).
- The factor of Crippling Blow at lower skills: [Crippling Blow](mechanics.md#crippling-blow).
- When exactly a looted chest gets new things: [Chests](mechanics.md#a-chest-that-fills-up-again).
- When vendors clear what players sold to them:
  [Sold items](mechanics.md#what-players-sold-to-vendors).
- How long an empty corpse stays if nobody opens it (#388):
  [In](mechanics.md#in) *Corpses of monsters*.
- When a walk to something far gives up, after 15 seconds as ACE guesses:
  [In](mechanics.md#in) *Walking up to things*.
- In which order mana stones and charges filled worn items, and what they did for a full one:
  [Mana stones](mechanics.md#mana-stones).
- What a mana stone did to an item that somebody wore, which is from ACE, and to one with too little
  mana to give it any: [Mana stones](mechanics.md#mana-stones).
- Whether a mana stone took one of a stack, as in ACE and here:
  [Mana stones](mechanics.md#mana-stones).
- Most rules of `/permit` beyond the client's help and texts are from ACE:
  [In](mechanics.md#in) *Corpses of players*.
- Which attribute a bow or thrown weapon uses, and how much it counts, is from ACE:
  [In](mechanics.md#in) *Bows*, *Thrown weapons*.
- Void Magic fizzles right after War Magic, which is only from ACE:
  [Void Magic](mechanics.md#void-magic).
- Spells on items go on running out wherever the item is, mostly from ACE:
  [Spells on armor](mechanics.md#spells-on-armor).
