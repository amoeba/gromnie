# gromnie-server: game mechanics in and out of scope

This file decides what gromnie-server is for. [`protocol.md`](protocol.md) lists
the messages that belong to each mechanic, under the same names.

| Status | What it means |
| --- | --- |
| **In** | Build it, fix it, extend it. Some of it isn't built yet. |
| **Undecided** | Ask the maintainer first. The decision goes in this file. |
| **Out** | Don't build it, not even as a stub. |

A mechanic that isn't listed is **undecided**.

## In

| Mechanic | Works today | Still to do |
| --- | --- | --- |
| Sessions | Log in, connect, acknowledge, answer pings, disconnect | Resending lost packets (#179) |
| Character select | List, create and enter with characters; logging off to character select | |
| World entry | New characters start in the town chosen at creation: Holtburg, Shoushi, Yaraq or Sanamar, and Olthoi in their lair. These are the places where retail's Training Academy let players out. After that, characters enter the world where they left it, even if they lost the connection. If that was in the air, it's where they were last on the ground, as the server doesn't work out where they would land. The server stores the place when they leave, and every 5 minutes, like ACE and GDLE. If a stored place makes no sense, they enter in their town | The Training Academy, where retail's new characters started: they skip it here. Places that retail didn't let characters come back to, such as some dungeons: none of them can be reached yet |
| Seeing players | Players appear and disappear for others who are near, with the face, hair, eyes, skin and clothes that they chose, if the operator [imported those](#looks). These clothes aren't items, so nobody can take them off, but clothes that are go in their place. In dungeons, players see each other if their [rooms](#dungeons) are in view | A new body for those already near when the barber changes it |
| Local chat | Speech and emotes, heard within 96 m | |
| Emote animations | Poses and gestures from chat emotes, such as `*dance*` and `*wave*`, seen by others who are near. Poses last until the player does something else | |
| Tells | Tells by name, and to the selected player; the client can reply to the last one | |
| Chat channels | General, Trade, LFG, Roleplay; joining and leaving. Lines are cut at 255 UTF-16 units (an emoji takes two), here and in allegiance chat, as the client doesn't show longer ones | |
| Squelches | By character, by account and for everyone; offline players too | |
| AFK | AFK mode and message | |
| Fellowships | Create, recruit, dismiss, quit, leader, openness, chat; members who join and vitals that are raised show up for the others | |
| Attribute training | Spend experience on attributes and vitals | |
| Movement | Walking, running, sidestepping, turning and jumping, seen by others who are near. The server checks that what clients report is plausible, then passes it on. It doesn't simulate it, so it can't stop players from walking through walls. It tells clients which of their positions it accepted, up to 5 times a second, or they'd hold their character back after 50 m. Others see everyone run as fast as their Run skill allows | |
| Recall commands | `/lifestone` goes to where the character used a [lifestone](#lifestones) last, or to the town where it started if it never did, and `/house recall` to the crystal of the account's house. As in retail, both take 15 seconds, everyone near sees the motion and reads about it, and `/lifestone` takes half of the mana right away, rounded down. Nobody can do anything else that takes time during it, get ready to fight or recall again. Someone who's more than 5 m from where they started by then stays there: that's GDLE's limit, which fits the captures. All others go to the town where the character started, at once. `/house recall` is refused without a house, as in retail | Places for the others |
| Lifestones | Players see the [lifestones](#lifestones) of Holtburg and Hotel Swank, on the radar too, can examine them, and use one to come back there after dying and with `/lifestone`, across logins | Undecided: other lifestones |
| Teleport and training effects | Only these and those of fights, chosen by the server. Characters are hidden, with the effect for that, from entering the world or recalling until their client has loaded; those left behind see them vanish. Raising an attribute, vital or skill makes a sound for the player, and at the maximum, fireworks that others who are near see too. Logging off has none, as retail only had an animation for it: see Logout animation | |
| Logout animation | A character that logs off, or whose player loses the connection, plays the animation for that and leaves the world after 5 seconds. After closing the client, it first stands still for up to 30 seconds, as anyone could have sent that goodbye. Until then, the player can only talk in local chat. Boots, bans and logging in again with the character end it at once.<br>Within 2 minutes after a hit between players, the character stands frozen for 20 seconds before the animation, as in retail, and the player reads that this is a delayed logoff. Others can still attack it. If it dies, it comes back first, still frozen, and logs off from there, as in ACE. If it dies during the animation, it's gone once it fell, and is back the next time. Until the animation starts, nobody can enter the world with it, as in ACE | Find out if retail allowed anything besides local chat, such as emotes and tells |
| System messages | Text and error messages from the server | Pop-ups |
| Friends list | Adding by name, also offline characters; removing, clearing; who comes online or leaves; appearing offline | |
| Titles | One title, from the template chosen at creation; choosing which one to show | |
| Allegiances | Swear to someone within 5 m, with their consent; break, info for leaders, login notices, allegiance chat, names, message of the day, officers and titles, boots, bans, locks, chat gags | |
| Character deletion | Deleting characters, restoring them for an hour | |
| Skill training | Choosing skills at creation, training them with credits and spending experience on them | |
| Character info | `/age` and `/birth`, about the player's own character | |
| Examining players | The panel shows the level, heritage, gender, title, attributes, vitals, fellowship and allegiance of a player in sight, or of the player's own character. Players choose whether it also shows their age, birthday and number of titles, and whether to use Deception against Assess Person | The number of deaths, and chess rank and fishing skill, which the server doesn't have |
| Admin and moderation | Boots, bans and gags by moderators, whom only the operator can appoint; abuse reports; a log; advocates, whom only the operator can appoint too; chat channels for all of these: Abuse, Admin, Audit, Advocate 1 to 3 and Sentinel | |
| Carrying items | Players see the items that they have, and how much they weigh. They can order them, put them in packs, and merge and split stacks. They can drop them, and whoever is near can pick them up, up to three times what the character can carry without slowing down. They can give all or some of a stack to a player, unless that player turned gifts off or can't carry it. After 10 minutes on the ground, items disappear. The shortcut bar holds up to 18 of a player's items, or the player, and is kept across logins. New characters start with 5 apples, 5 loaves of bread and 100 pyreals, all but Olthoi with a [Pathwarden Token](#first-steps-in-holtburg), mages with what their spells need, see Casting spells, and archers with a bow, see Bows. Foci take the place of a pack, as in retail. Apart from that and what NPCs, monsters and chests have, only the operator can create items, outside of the game. What kinds of items there are is in the database: Apple, Bread, Pyreal, Sack, Guide to Chat, Book, Parchment, Letter to Ryndya, Water, Flour, Dough, Baking Pan, Apple Pie, Writ of Refuge, Iron Heart (the last two are for buying a house later), Pathwarden Token, Pathwarden Supply Key, Great Mana Charge and those that players can wear or hold so far | Data for more kinds of items, as those are temporary; the starting items that retail gave each profession; how fast players may move items (undecided: 30 at once, then 1 a second), or change shortcuts (undecided: 60 at once, then 1 a second); how many can lie on the ground (undecided: 100 in sight of each other and 2,000 in total, and players see up to 200); cheap items disappearing sooner, as in retail; dropping and giving packs that aren't empty (undecided); whether a gift from someone who's squelched should be refused (undecided); the sound for getting something; slower running for others who carry too much, which only their own client shows |
| Wearing and holding items | Players can wear clothes, and hold a weapon in one hand and a shield in the other, or a bow, see Bows, which leaves no hand for either. Each kind of item has its slots. Only one item fits in a slot, except that clothes can share one if they cover different parts of the body, like a shirt and pants. Worn items weigh as much as carried ones, and players can drop, give, trade and sell them right away, or hand them to an NPC who wants them. Everyone near sees what a player holds, and can examine it. Clothes change the look of whoever wears them, for everyone near, if the operator [imported looks](#looks). They replace what the player chose at creation for the same place, which comes back when they're taken off. The only such items so far are Dagger, Buckler, Cloth Cap, Shirt, Pants, Shoes, Training Shortbow, Arrow, Training Wand, Brogord's Axe, Chainmail Girth, War Axe, and the Pathwarden armor, robe and trinket. They're temporary, and only the operator can hand them out, except for Brogord's Axe, which is part of a [quest](#brogords-axe), the girth and the War Axe, which Drudge Skulkers leave, and what's from the Pathwardens' [chest](#chests) | The skills and levels that retail items need; what items do for whoever wears them, apart from armor; two-handed weapons and other jewelry, which have no data yet; the layers of armor; colors of single items: each kind has one for now, and those that are held or lie on the ground have none; clothes from creation as real items; the options that hide a helmet or cloak |
| Player trade | A player can ask another to trade, which opens the trade window for both. They can offer up to 50 items each and swap them. The swap happens when both agreed to exactly the same items, completely or not at all. Any change needs both to agree again, and nobody can agree within a second after one, as in retail. Players can also offer what they wear or hold, and both can examine what's offered. Offered items can't be moved, put on, merged, split, dropped, given away, inscribed, written in, sold or paid with. Both need room for what they get, and can't carry more than for picking something up. The trade ends when someone closes it, goes more than 5 m away, logs off or loses the connection. Players can ignore trade requests, and those whom they squelched can't ask. Five requests at once, then one every 10 seconds | Trading packs that aren't empty (undecided); how fast players may offer items and agree (undecided: 60 at once, then 2 a second, both together) |
| Books and inscriptions | Players can open a book that they carry, and turn its pages. What Guide to Chat says is in the database, the same for everyone. In a Book (50 pages) or a Parchment (1 page), whoever carries it can add pages of up to 1000 characters, and change and remove the ones that they wrote. Pages stay with their book. Only the operator can hand out books, except for Letter to Ryndya, which is part of a [quest](#brogords-axe). Examining an item that they carry or wear, that a player in sight holds, that lies on the ground in sight, that their partner offers in a trade, or that a vendor in sight sells shows its value, its burden, how many pages a book has, and what's inscribed on it. Players can add and change 10 pages at once, then one every 3 seconds. They can inscribe items that allow it, which are Sack, Book, Parchment, Baking Pan, Iron Heart and those to wear and hold so far. Items of quests also show a description, and that they're bound to whoever has them. Weapons show their damage, speed and skill, and a bow also what it does to the damage of its arrows and how far it shoots. While someone holds one, the damage includes what spells on them add, and is marked as better. Only who wrote an inscription can change or remove it, while they carry or wear the item | How fast players may inscribe items (undecided: 10 at once, then one every 3 seconds); keeping gagged players from writing and inscribing; books in which anyone may change every page; what players see if a page can't be given to them, such as while the database fails (undecided: a page without text, which the client asks for again when they turn back to it), or if they can't add one (undecided: the client loads the book again, or shows it without pages until they open it again); the other things that retail showed about items, such as how to use them; more books; reading books that lie on the ground or hang on hooks |
| Walking up to things | A player who uses an NPC, a vendor, a portal, a door, a lifestone, a chest or a house's crystal, picks up an item, uses a key on a chest, gives something to an NPC or a player, asks a player to trade, or uses a healing kit on one, from too far away walks there first, as in retail, and everyone near sees that. The client does the walking: it goes up to 3 m from an NPC or a crystal, 2 m from a door or a lifestone, 1 m from a chest, 0.6 m from an item, or from whoever gets something or is asked to trade, and right up to whoever is healed, or into a portal. The server doesn't know how wide things are, so it adds 1.5 m to that. Someone who stands still for 2 seconds within 5 m can do it from there, such as those who stop a bit too early, and clients that can't walk. On arrival, it checks again whether the player can do that. The walk ends when the player moves or jumps, attacks, gets ready to fight or stops that, crafts, uses `/pklite`, recalls, goes through a portal or has to leave a house, or wants to do another of these things. As in retail, the player reads that they can't get there, or that it was cancelled. It also ends after 15 seconds. That's a guess of ACE's, not from retail | Walking to a vendor who's too far away to buy or sell, after the window opened. Those who come near during the walk, or saw the player jump just before it, see the character move without walking. Left out: turning to something that's near already, the animation for picking something up, and walking to something in the world to use a carried item on it, apart from healing kits and keys |
| NPCs that stand still and speak | Characters that the server runs. Players near them see them, on the radar too, and can examine them. One that's used says its line to that player alone, or more, if it's part of a quest: see Simple quests. They come from the world database, which is read once: changes need a restart. The five in Holtburg are temporary | Undecided: NPCs that turn to the player and wave or nod, their looks and clothes, what Assess Creature shows of them, and whether players can have the name of an NPC |
| Seeing monsters | Players near them see them, on the radar too, and can select and examine them. They see how much health a selected monster or player has. The client shows none for NPCs. Monsters come from the world database, which is read once: changes need a restart. The four around Holtburg, a Drudge Skulker, a Tan Rat, a Mud Golem and a Chicken, are temporary | Undecided: what Assess Creature shows of them, more detailed looks, and what they hold |
| Fighting monsters in melee | A monster attacks players within 4 m of it, unless their client is still loading. It turns to someone in reach at random and swings, then waits up to a second. The server decides whether it hits, from the monster's attack skill against Melee Defense, and how much damage it does. The player reads about hits and evaded attacks and sees their health go down, and everyone near sees the swings and the blood and hears the hits. Lost health is stored. Players can switch to melee mode with empty hands or with a weapon for one hand, with or without a shield, which everyone near sees, and attack a monster within 15 m at one of three heights. If it's more than 4 m away, their client walks them up to it, which everyone near sees. The character swings again until the player stops, or once if they turned off repeating attacks. A longer power bar takes longer and does more damage. The server decides whether a swing hits, from the weapon's skill against the monster's defense, and how much damage it does, from the weapon, the player's Strength, and the monster's armor and resistance to slashing, piercing or bludgeoning. The Dagger thrusts, which pierces, with less than 33% of the power bar, and otherwise slashes. With a shield, it always thrusts. In the captures, thrusts always pierced and slashes never did, and the limit was between 30% and 33%. That it's exactly 33%, the thrusts with a shield, and that the Dagger does more damage with Strength are only from ACE. Bare hands punch, or kick with more than 75% of the power bar, as in the captures. A kick does as much damage as a punch would with that much power. Bare hands use the best of Heavy, Light and Finesse Weapons. Slower weapons make slower swings. Each swing costs stamina when it starts: 2 with the whole power bar, or 3 if what the player holds has a burden of 700 or more, as Brogord's Axe does with or without a shield, and 1 with a third of the bar or less. Being attacked in a fighting stance costs 1, whether it hits or not. Endurance makes swings cheaper, and for those who trained Melee Defense, some attacks on them cost nothing. Players without any stamina read that they're exhausted. They go on swinging, but hit as with an empty power bar, and hardly evade melee attacks. Armor protects the parts of the body that it covers, better against some kinds of damage than others. A shield protects a player in a fighting stance from what's in front of them, up to half of their Shield skill, or all of it if they specialized. More than 200 points of Strength and Endurance together make the damage of melee attacks and War Magic less, but not what Harm Other and Drain Health Other take. Examining armor and shields shows how well they protect. The attacker reads about hits, critical hits and misses, and everyone near sees the swings and the blood and hears the hits. Whoever selected a monster or another player sees their health go down, within 5 seconds as in retail. Changing to a weapon, putting it away or taking a shield ends the fight, and nobody can make things out of items while ready to fight. How well monsters fight, how they attack, and what weapons do is in the world database. The weapons to fight with so far are Brogord's Axe, the Dagger, and the War Axe that Drudge Skulkers leave | Double strikes: the Dagger strikes once with each swing, where retail's struck twice, so it does about half the damage. Weapons that only thrust or strike more than twice, weapons that use Finesse Weapons, weapons for two hands, one in each hand, a shield without a weapon, going on fighting with another weapon, and what weapons add to the wielder's skills. The sounds and sparks of hits on armor; the twitch of a monster that's hit; armor for each part of its body. In ACE, shoes and gloves with damage of their own change what kicks and punches do |
| Monsters that chase | A monster that notices a player gets ready to fight, runs straight to them, and swings. The skulker notices players within 10 m and the rat within 16, as in ACE World. If the player gets away, it runs after them again. They're as fast as in the captures: the skulker runs 5.4 m/s, and the rat 10.7. The server doesn't know where walls, trees or hills are, so each monster stays within a circle of open, flat ground around its home, of 24 m for these two, 12 m for the golem and 5 m for the chicken, and only goes after players in it. Once it has lost everyone, it goes home, at a walk if that's less than 15 m, and calms down there. It can notice someone on the way. Near walls and in dungeons, monsters stay where they are, with a circle of 0 m. The two live about 290 m from where new characters arrive, so they leave those alone. To get there, head north-northwest (126 m west and 263 m north), down to the flat ground before the lake. That's about two minutes at a walk, and nothing is in the way. They're on the radar from about 50 m away | Chasing further, as in retail, and on hills, which needs the heights of the ground. Monsters can stand inside each other. During a swing, they stay where they are, while in retail they stuck to the player. Fleeing, and calling others for help |
| Monsters that cast | A Mud Golem lives about 1.8 km west-southwest of where new characters arrive in Holtburg, at 39.7N, 26.3E, where captures show one. It notices players within 13 m, and stays within 12 m of its home. Most of the time, it runs to them and hits them with its fists. Instead of any of these attacks, it can cast Shock Wave I, from wherever it stands: it holds out its arms, and the bolt leaves 0.43 seconds later, from two thirds of its height, as in the captures. When the bolt arrives, the server decides whether the player resists, from the golem's War Magic against Magic Defense, and how much it hurts. The player reads the same texts as from another player's bolt, and that the golem was too far away if they got out of the spell's range meanwhile, as in retail. How often the golem casts is from ACE: 6% for each attack. Up close, 14% of the attacks in the captures were spells, but those were four kinds, and ACE has 19% for all of them. Its War Magic of 60 is from ACE too, as captures don't show it. There, its bolts did 10 damage three times, and those of all monsters 6 to 37. Which monster casts what and how often is in the world database, for now only spells that throw a bolt | The golem's other spells: Acid Stream I, Shock Wave II and Drain Stamina Other I. Mana: here, monsters never run out of it, while in ACE, the golem's would last for about 20 spells. Turning to the target before casting: here, the golem faces it at once. Aiming ahead of players who move. Its corpse is empty |
| Monsters that pass the time | While no player is near enough to fight, monsters do something now and then, every 4 to 6 seconds as in the captures: a gesture of their own, a turn, or a walk of a few steps. Players near them see it. What each kind does, and how often, comes from ACE World. The skulker, the rat and the golem only have gestures. The chicken scratches and pecks half of the time, turns one time in ten, and three times in ten, it heads for a point up to 3 m from its home and looks north afterwards, as in retail. If that point is less than about 2.6 m away, it only turns. In the captures, chickens did that a bit less often, one time in four. It only fights those who attacked it, even in vain, and forgets them once it has calmed down after a fight. It lives where one lived in retail, 273 m straight south of where new characters arrive. That's about two minutes at a walk, across the road and up to the trees before a house with torches, and nothing is in the way | Monsters that walk around further away, as on patrol, and what they say |
| Monsters that die | A monster without any health left falls down, which everyone near sees, and leaves its corpse a moment later. It comes back after a while, at its home and as good as new. For the four around Holtburg, that's a minute, for testing: in ACE World, it's from 10 seconds to 40 minutes. Whoever killed it reads one of retail's texts for that kind of damage, or for a critical hit. Everyone who hurt it gets experience for their share of the damage. What the monster healed in between counts against everyone alike. The shares of those who left are lost. The experience is stored right away, or later if the store fails, and the client shows it and new levels, without a line about it in the chat, as in retail | Sharing the experience with fellows, and with patrons. Luminance, and quests that count kills |
| Corpses of monsters | Players can look into the corpse of a monster, see what's in it and take that, all or a part of a stack, or wear it right away. They walk up to it first. Only whoever hurt the monster most can open it at first. Once they've closed it, or after 2 minutes, everyone can. One player at a time can look into it. Whoever can't yet reads why, as in retail. A corpse is gone after 5 minutes with what's left in it, but not while someone looks into it, or 6 seconds after it was closed empty. Examining it shows who killed the monster. What each monster leaves is in the world database: a Drudge Skulker from 1 to 46 pyreals, as in the captures, although only some of them had any there, and a Chainmail Girth and a War Axe with workmanship. Those two are from captures, where nearly every Skulker left one to three such items. Retail rolled which, and what they were like, but here they're always the same. The corpses of a Tan Rat, a Mud Golem and a Chicken are empty, and gone after 6 seconds. After a restart, all corpses of monsters are gone | For loot, see the [roadmap](roadmap.md#loot). Random treasure, and quest items. Sharing loot in a fellowship. The burden of what's in the corpse. Corpses with treasure from big monsters, and rare items |
| Players who die | A player without any health left falls down, which everyone near sees. They read one of retail's texts about what killed them, and so does everyone near. Until they're back, they can't move, fight, cast spells, recall, trade, or use or move items, and monsters leave them alone. What they were doing ends, such as eating, healing, casting a spell, reading a scroll, using a lifestone or recalling, and nothing is used up. After 1.1 seconds, they're where they used a [lifestone](#lifestones) last, or in the town where they started if they never did, at peace, with 75% of their health, stamina and mana. The lifestone protects them for a minute: attacks do nothing, except that the player reads about it and everyone near sees a shield. That ends when they attack, start to cast a spell, or go through a portal or recall. Whoever logs off or loses the connection while they fall comes back like that too | The protection doesn't last if the player leaves the world. Whoever is killed while logging off is gone before they'd get up, and comes back the next time |
| Corpses of players | Players lose some of what they have when they die, following the rules that Turbine published. Up to level 5, that's nothing. After that, it's half of their pyreals, rounded up as in the captures. From level 11 on, it's an item too, as in all of the captures, and from level 21 on, there can be more of them, up to 14: the most valuable ones, where all but the best of a kind count half, and only one of a stack. What they wear or hold is safe until level 35. Packs and bonded items always are. They read what they lost and where their corpse is, as on the map. It lies where they died, looks like them, and has all of it. Players can always open their own corpse. Others read that they can't yet, until its owner has opened and closed it. It's there for an hour, or 5 minutes for each level if that's longer, also after a restart, and gone 6 seconds after it was closed empty. Whoever loses nothing leaves no corpse, and neither does a Player Killer Lite whom another one kills. For Player Killers whom another player kills, there are other rules: see Player Killers. Whoever logs off while they fall leaves one too.<br>With `/permit`, players let someone open one of their corpses, now or later, but never one of a Player Killer whom a player killed. The other one has to accept that in the client's options or with `/consent`, which is off at first, as in ACE. A permission ends after an hour, once it's used, when either of them ends it, or when whoever has it logs off. Nobody has more than 20. That's what the client's help says, and the texts are from the captures. Only from ACE are taking one back, looking at one's own or ending those, and that whoever used one can open the same corpse again. Everyone else still waits for the owner then. No source has a text for someone who squelched the player or has 20 already: they read that the other one isn't accepting permissions | After a restart, it looks like someone without clothes and with a plain face, and others have to wait for its owner once more. Where it is isn't told for deaths indoors, as in ACE |
| Vitae | Whoever dies is weaker for a while: they lose 5% of their skills and of their highest health, stamina and mana. More deaths add up, to 40% at most, and to less below level 15. All experience that they earn, from monsters and from NPCs, gives it back bit by bit, as fast as in the captures: a percent costs more at higher levels. The player reads when it does, and the client shows the vitae among the spells. It's kept across logins. Player Killers Lite lose nothing when another one kills them | When the last death was, which the client gets as just now. Showing the number of deaths when examining players |
| Passive regeneration | Health, stamina and mana come back over time, every 5 seconds. For someone with nothing special, that's 0.3 health, 3 stamina and 1 mana each time. Those with a lot of strength and endurance get more health, and those who fight or run get half as much health and stamina. The player sees it at once, and so do their fellows and whoever selected them. Nothing comes back while a character isn't in the world. Monsters get health back too, 1 in about 75 seconds | Resting, which gave more, spells and augmentations, and other rates for other monsters |
| Player Killer Lite | Players become one with `/pklite`. Everyone near sees the motion and reads that they're looking for a fight, and 15 seconds later sees the new status: on the radar, and when examining them. It doesn't work for someone who's more than 5 m from where they started by then, and nobody can recall, craft or get ready to fight during it. It ends when they log off, or when another player kills them.<br>They can attack each other in melee and with bows like they attack monsters, and it's the same calculation. Both read about each hit, critical hit and evaded attack. Harm Other I, Drain Health Other I and Shock Wave I work on them too, and both read what the spell did, or that it was resisted. Whoever wins reads one of retail's texts about the kill, but gets no experience. The other one comes back like everyone who dies, isn't a killer anymore, and loses nothing. Nobody can attack a player who isn't one, or attack players without being one: the attacker reads why. Spells are cast anyway, and refused when they'd work.<br>After a hit in melee, with an arrow or with a spell, neither of the two can start to recall or go through a portal for 20 seconds. A recall that started before the hit goes on. Portals did that in retail. For recalls, it's from ACE: the captures don't show one that soon after a hit. Evaded and resisted attacks don't count, and whoever dies doesn't have to wait. For 2 minutes after a hit, logging off or losing the connection takes 20 seconds longer: see Logout animation | Imperil Other I on players. A corpse for whoever loses: the captures aren't clear about it. What else ACE refuses after a fight, such as some spells, and making every melee hit on someone who logs off a critical one. Whether retail let players recall during the 15 seconds: as in ACE, it's refused |
| Player Killers | Two altars in Hotel Swank make players Player Killers and take that away again. Holtburg has a portal there, and another one leads back outside. Where the first one stands is this server's own choice, as no source says it. Bael'Zharon's altar takes 10 seconds and Asheron's 5.6, with retail's texts and motion, also for someone who's that already. The client asks whether they're sure. Players can walk away meanwhile, but do nothing else that takes a while, and don't attack, as in ACE: they stay ready to fight, and a swing that began ends. An altar serves one player at a time, and stays silent for a Player Killer Lite, as in ACE. Everyone near sees the new status, on the radar and when examining them, and it's kept across logins. Player Killers fight each other like Player Killers Lite do, but not those, and nobody gets experience for it. <br>If a player strikes the last blow against a Player Killer, everyone in the world reads who defeated whom, and where on the map if it's outdoors, unless they turn that off in the client's options. The dead lose more than to a monster: half of their pyreals at any level, and an item for each 10 levels and up to 2 more, 14 at most, also of what they wear, as Turbine's rules say and the captures show. Only they and whoever did them the most damage can open the corpse, until one of them has closed it, and others read why. What they healed in between counts against everyone alike. From when they're back, they have a respite of 5 minutes, when they're no Player Killer: nobody can attack them, and they can't use an altar or become a Player Killer Lite, as in ACE. It only runs while they're in the world. Then they read that they're a Player Killer again. Whoever did the most damage can't go back to Asheron for 15 minutes: his altar shudders, and does nothing. That's from ACE and ACE World, as no capture shows it | The line that retail left out for about 3 of 10 kills, without a reason that the captures show: here, there always is one. All other altars |
| Portals | Players near a portal see it, on the radar too, and can examine it: where it leads, and from which level to which it takes players. Walking or jumping into it takes them to its destination, and so does using it, which walks them into it, if their level fits, they didn't go through another in the last 10 seconds, and no fight with another player keeps them from it, as in retail. A trade ends then. They come from the world database, which is read once: changes need a restart. The first two lead into the Cave of Alabree, west of Holtburg, for levels 1 to 20, and back out. The others lead to Hotel Swank and out of it: see Player Killers | Undecided: other portals, and all other limits that retail's had, such as quests. Summoning portals and recalling to one are part of spellcasting |
| Signs, doors and houses | The 8 cottages of Evensong Settlement, 1.7 km east of Holtburg, can be [bought](#houses). Until then, anyone can walk in. Using a cottage's crystal shows what it costs, how much its rent is and which level a buyer needs, as in retail. Players can open and close its door, which everyone near sees. An open door closes after 5 minutes, as in retail; after a restart, all are closed. Signs, doors, crystals and houses can be examined. They come from the world database, which is read once: changes need a restart | Undecided: other doors and signs, and how hard a lock is to pick when examining a door |
| Chests | Holtburg has a [locked chest](#chests), which the key from Pathwarden Thorolf opens once. One player at a time can look into it and take things out. When they close it, it locks again, and the next key finds everything in it again. The chests in houses keep [what players put in](#houses), and so do their hooks | Keys for doors, other chests that stay unlocked or fill up over time, and the time that the lid takes to move. Picking locks is undecided. For what loot could be in chests, see the [roadmap](roadmap.md#loot) |
| Vendors | An NPC can be a vendor. Using one also shows what it sells, at which prices, and what it would buy. Players can buy any amount, for pyreals from any of their packs, if it fits in their main pack and isn't too heavy: up to three times what the character can carry without slowing down. Prices are rounded up. They can also sell what they carry, in whole or in part, if the vendor buys that kind of item, except for coins and packs that aren't empty. The vendor pays in pyreals, rounded down, but at least 1. All of that comes from the world database, with the NPCs. The one in Holtburg sells apples, bread, sacks, flour, water, baking pans, the three potions, Handy Healing Kits, Lead Scarabs, Prismatic Tapers, four foci, Training Shortbows and their arrows, and is temporary. It sells for 1.35 times the value and pays 0.9 times, like Shopkeeper Renald the Elder, who sold the same ingredients in the retail captures. Potions and kits were for sale at healers there, and ACE's archmages sell scarabs, tapers and foci | Undecided: what vendors should sell and at which rates, vendors that run out of things, resell what players sold them or take something else than pyreals, services, promissory notes, buying into other packs when the main one is full, whether players who carry too much can sell things (retail refused a few times, but it isn't clear from which burden on), and what vendors say or do when players buy, come and go |
| Simple quests | An NPC can want an item. It takes one from a player who gives it, says a few lines to that player alone, with pauses, and gives experience. The experience is safe at once, even if the player leaves before the NPC mentions it. While an NPC talks, it takes nothing else, from anyone, as in retail. It leaves whatever it doesn't want with the player. How often someone can do that isn't limited, but quests can limit how often they get the item.<br><br>An NPC can also have a script for players who use it. Besides saying lines, scripts can show server texts and pop-ups, and give experience, items and coins. What an NPC does can depend on whether the player did a quest, and it can give them the stamp for one. A quest can have a wait, and a limit to how often someone can ever do it. Everything that the player gets is saved at once, together with the stamp. If an item doesn't fit or is too heavy, the player reads that the NPC "tries to give" it and never gets it, but the rest counts. Most likely, that's what retail did. Using an NPC that's still talking does nothing. What NPCs want and do is in the world database (`npc_emotes`), in the shape of ACE's data. A vendor can't do any of this, as the client sells what players drop on one. The quests so far are [Brogord's Axe](#brogords-axe) and the [first steps in Holtburg](#first-steps-in-holtburg) | Undecided: which other quests there should be, taking packs that aren't empty (now refused), how fast players may hand in items (now the limit for moving items: 30 at once, then 1 a second), quests that want more than one item at once, what others see when someone reaches a level, and what else NPCs do when they get something, such as turning to the player, playing a sound or speaking to everyone near |
| Contracts | NPCs can give players a contract, which the client shows on its list with how far they got. That follows from their stamps, so other NPCs move it on. Players can abandon a contract, and keep the others when they log in again. Two come from Alcott and Buckminster: see [First steps in Holtburg](#first-steps-in-holtburg). Three more come from items that are used up for them: Contract for Drudge Hideout, Contract for Holtburg Redoubt and Contract for Facilty Hub, as retail spelled it. As in retail, an item is also used up if the player has its contract already. Only the operator can hand these items out, and nobody can do their quests yet. Players can have 100 contracts at most, as in retail. After that, an item stays, and an NPC does everything else that it would, without the contract. What retail did then isn't known | Contracts that count something, such as monsters killed, or that can be done again after a time; the 2 seconds that retail's players had to wait between two such items. For what's still to come, see [below](#in-but-not-built-yet) |
| Spellbook, spell bars and scrolls | New characters know spells if they trained War Magic, Life Magic or Creature Enchantment, as in retail. There are 19 such spells, all of level I. How many a character gets depends on its schools, and on whether it specialized them. The spells are in the spellbook and on the first spell bar. Players can arrange them on all eight bars, and choose what the spellbook shows. Both are kept across logins. Which spells there are comes from the world database. Players learn a spell by reading its scroll, which is used up, unless they know the spell already. Everyone near sees them read. The scrolls so far are Scroll of Harm Other and Aura of Blood Drinker Self, whose spell nobody starts with. They're temporary, and only the operator can hand them out | All other scrolls, and the skill that retail's scrolls of higher levels needed. Undecided: how fast players may change spell bars (300 changes at once, then one a second; more than anyone did in the retail captures). Whether those who train a school later get its spells; removing spells from the spellbook; the starting spells of Item Enchantment and Void Magic; how many of each component to buy |
| Casting spells | Players who hold a wand can switch to magic mode and cast seven spells: Heal Self I, Harm Other I, Drain Health Other I, which gives the caster health that the target loses, Shock Wave I, a bolt of War Magic, Invulnerability Self I, which adds 10 to the caster's Melee Defense for half an hour, Imperil Other I, which takes 20 from a monster's armor for a minute, and Aura of Blood Drinker Self I, which adds 2 to the damage of any weapon that the caster holds for half an hour, but not of bare hands. Casting the last three again starts their time over. Spells on the character are kept across logins, only run out while it's in the world, and end when it dies. The bolt flies to its target, and it's decided there whether the target resists, and how much the bolt hurts it. Skill makes it stronger. The character turns to the target, says the words and makes the gesture, which everyone near sees. Then the spell works, and the next one has to wait a moment, as long as in retail. Spells cost mana. They also need the focus of their school, a Lead Scarab and a Prismatic Taper, or the client doesn't cast them. Now and then, a scarab or taper is used up, also by a spell that fizzles: more often by hard spells, and less often the better the character is. Invulnerability Self I and Aura of Blood Drinker Self I never do that, as in the client's data. The player reads which. New characters who trained a school start with a Training Wand and its focus, and 5 scarabs and 25 tapers for each school, as in ACE, and the vendor in Holtburg sells all but the wand. The better the character is at the school, the less often a spell fizzles, and it always does without the training. Monsters and players can resist, from their Magic Defense, and die from a spell, as from a weapon. Between players, that's only for Player Killers Lite, see above. The target has to be within the spell's range. A spell also fizzles if the player puts the wand away meanwhile. The one wand so far is Training Wand. What each spell does is in the world database | All other spells, which the server says that it doesn't have. Bolts go through walls and whatever else is in their way, as there's no physics, and do nothing if the caster died or left meanwhile. Also left out: several spells of one category at once, of which only the strongest works, as no two of the spells so far share one; spells that change attributes; Mana Conversion, which makes spells cheaper; the gestures before those of higher levels; casting without a focus, which takes other components; other scarabs, for higher levels; spells for other players, such as Heal Other; spells from items; what wands add to spells |
| Bows | Players can hold a bow in the left hand and wear a stack of arrows, which nobody sees at peace. With both, they can switch to missile mode: they raise the bow and take an arrow into the right hand, which everyone near sees. Quickness makes that faster. Without arrows, they read that they're out of ammunition and stay at peace. The arrow goes away when they stop, eat, or put the bow or the arrows away. They shoot at a monster or player up to 51.7 m away, and go on until they stop, as in melee. A longer accuracy bar takes longer, and is better: with a full one, the skill counts 1.6 times, and with an empty one 0.6 times. The character turns to the target first if it has to, aims as high as the arrow has to fly, and shoots, and everyone near sees all that and the arrow on its way. The next arrow is on the bow a moment later. When an arrow gets there, the server decides whether it hits, from Missile Weapons against Missile Defense, and how much damage it does, from the arrow, the bow, Coordination, and the target's armor and resistance to piercing. Each shot takes one arrow from the stack, and 2 stamina or less with a high Endurance, whatever the accuracy. After the last arrow, the player reads that they're out of ammunition, and stands at peace. Between players, the rules of Player Killer Lite are the same as in melee. New characters who trained Missile Weapons start with a Training Shortbow and 250 of its arrows, if they're Aluvian or Sho, as in ACE. All others start without a weapon for that skill for now. The vendor in Holtburg sells both | Crossbows, atlatls and thrown weapons, and with them what the other heritages start with; other bows and arrows; wearing only a part of a stack. Arrows always get to their target, through walls too, and nobody can dodge them, as there's no physics. They're gone then, also if they miss: in retail, some could be picked up again. Shots at high and low targets go to the same place as others. Archers don't aim ahead of targets that move, which retail had an option for |
| Basic crafting | Players can use one item that they carry on another, and make something else if there's a recipe: Flour on Water makes Dough, a Baking Pan on Dough makes Bread and stays, and Dough on an Apple makes an Apple Pie. As in retail, it only works that way around, each result is a new stack. The character claps first, which others see too, and the result comes when that's over, after a second. Until then, using another item on something is refused. Whoever drops, gives away or offers the items while clapping, or leaves, makes nothing and keeps everything. Whatever is used up and made changes completely or not at all. The result has to fit in the main pack, or nothing is used up, and not be too heavy: up to three times what the character can carry without slowing down. Items that the player wears or holds work too, as in ACE, and come off if they're used up. Offered items can't be used. Apart from the clap, there's no limit on how often players craft, and there won't be measures against making money with it. Recipes are in the world database, which is read once: changes need a restart. Recipes can need a skill, which has to be trained, and fail: the better the character is at it, the less often. These three need Cooking, with difficulties of 1, 5 and 20. Failing uses up the same items, so the pan stays. Players who turn on the option to see the chance of success first get a dialog after the clap, and can still say no. Until they answer, they can't use another item on something. Then everything is checked again | Left out: data for more recipes, as those are temporary; recipes that make something when they fail, or only use things up sometimes; experience for using the skill, which retail gave. Undecided: whether anything interrupts the clap (now nothing, as in ACE; retail did so a few times, mostly right after a portal), and whether the dialog ends without an answer (now it doesn't; ACE gives up after 30 seconds) |
| Food and drink | Players can eat and drink what they carry, and get some health, stamina or mana back: 4 stamina from an Apple or Water, 6 from Bread, 9 from an Apple Pie, and 25 health, stamina or mana from a Potion of Healing, Stamina Potion or Mana Potion. The character eats first, which others near see and then hear, and after 0.76 seconds the item is used up. As in retail, that also happens if there's nothing to restore, and drinks have the same motion as food. Someone who's ready to fight lowers their hands first and raises them again after it, and stops attacking. Until it's all over, players can't eat, drink or use an item on another. Whoever drops or gives away the food in the meantime, offers it in a trade, or leaves, gets nothing and keeps it. The item and what it restores change together or not at all. What each item restores is in the world database | Left out: food that casts spells or takes something instead, and cooldowns |
| Healing kits | Players who trained Healing can use a healing kit that they carry on themselves, and on other players. If one is too far away, the character walks right up to them first. Healing takes 1.5 seconds on oneself and 2.08 on others, or 2.36 and 3.09 for someone who's ready to fight, whose hands stay up, but who stops attacking. It works more often with a higher skill, and less often the more health is missing, or in a fighting stance. The amount depends on the skill, on whether it's specialized, on the kit and on chance, and about every fifth heal is an expert one, which gives 6.5% more. Each 5 points cost one of stamina, and someone with less stamina heals less. Each try takes one of the kit's uses, and after the last one the kit is gone. The uses that are left stay with a kit, whoever has it, and it's worth less the fewer it has. As in ACE, only player killers have to stay near where they started, and whoever isn't one can't heal one. Whoever drops the kit in the meantime, offers it in a trade, or leaves, keeps it as it was. The kit and the vitals of whoever uses it change together or not at all. There's one so far, the Handy Healing Kit with 20 uses, and the vendor in Holtburg sells it, as retail's healers did. What a kit does is in the world database | Left out: practice for the skill, and kits for stamina and mana |
| Barber | `@barber` opens the client's barber, where players change their hair, face and colors, if the operator [imported the looks](#looks). Umbraen and Penumbraen can also turn off their crown, Undead their flames, and Empyreans can walk instead of floating. The server only accepts what the client offers for the heritage and gender. Everyone near sees the new look. Each visit is for one change. Three visits at once, then one every 20 seconds | A barber who stands somewhere |

### Brogord's Axe

This is the quest that the server is meant to have as it was in retail. Players
find two items, Brogord's Axe and Letter to Ryndya, and bring them to Flinrala Ryndmad:

- The items lie in the Cave of Alabree west of Holtburg, where they were in retail,
  until someone takes them. 25 seconds later, another one is there.
- Whoever takes one can't take the next one of the same kind for 20 hours, counted
  from then. The server keeps that as a stamp, as ACE does. Someone who's too early
  is told how long they still have to wait.
- Both are attuned: players can't drop them, or give or trade them to other players.
- Flinrala is in the inn at Holtburg, where she was in retail. She takes either item,
  says what she said in retail, and gives 15,000 experience for it. Others in the
  fellowship don't get any of it.
- The world database says which items lie where (`item_placements`), and how long
  the wait for a quest is (`quest_definitions`).

What's still missing:

- Flinrala turning to the player before she speaks, and her clothes. To someone who
  uses her, she only says the first of the four lines that she had, and doesn't give
  them a Facility Hub Portal Gem.
- Worcer, whose own quest led players to the cave.
- The cave's monsters (Blood Shreths and a Hunter Shreth), its four chests, and the
  Armory Door in front of the axe. The way to the axe is open.
- The axe's inscription by its maker, and its colors.
- Bound items staying with someone who dies, as nobody loses items when they die yet:
  see Death below.
- What other quests need: a limit to how often someone can ever take an item, stamps
  from anything else than taking an item or an NPC, such as doors, portals and killing
  monsters. NPCs also did more than their scripts can do so far: see `crates/gromnie-server-core/src/npc_emotes.rs`.

### First steps in Holtburg

Three NPCs send new players from one to the next, as in retail. Each gives a reward
once, and says something else after that:

1. Alcott, next to the lifestone, explains it and gives 7,000 experience and the
   contract Find the Barkeeper.
2. Buckminster, in the inn, talks about contracts and finishes that one. He gives 9,300
   experience, 500 pyreals and the contract Find the Pathwarden.
3. Pathwarden Thorolf finishes that one and gives 12,500 experience. He sends those who
   didn't see Buckminster to him, but takes their token too, and that counts the same.

Every new character starts with a Pathwarden Token, except for Olthoi. Thorolf takes it
for a key to [the chest beside him](#chests). After that, all three have something else
to say. Players can't drop the token, the key or the armor, or give or trade them to
others.

What's still missing:

- Thorolf taking back the armor, for salvage or the key to another chest.
- The spells on the armor, the robe and the trinket, and what the Great Mana Charge is for.
- The Pathwardens of the other towns, with their chests.
- Which other items new characters had in retail.
- A new token for characters from before there were any.
- The NPCs turning to the player, their clothes, and the sound of getting something.

### Chests

This is about chests with something in them. Those in houses keep what players put in,
see [Houses](#houses).

There's one, beside Pathwarden Thorolf in Holtburg. It's locked. His key opens it once,
and is used up. In the chest are a hauberk, leggings, sollerets, gauntlets, a helm, a
robe, a trinket and a Great Mana Charge. Players look into it and take things out in the
same way as from a corpse, one player at a time. When they close it, go away or leave the
world, it locks again, and what they left in it is gone: the next key finds all eight
again. Everyone near sees and hears that. After a restart, it's locked too.

All of that, the texts and the chest's looks are from retail captures of January 2017, in
which 23 players used their key on it. These aren't in the captures, and are as in ACE:

- For 10 seconds, only whoever unlocked the chest can open it. After that, anyone can. It
  stays unlocked until somebody has opened and closed it.
- Why a key does nothing: it's for another lock, or the chest is open or unlocked already.
  The key isn't used up then.

What's in a chest and which key fits is in the world database (`chests` and
`chest_contents`), which is read once: changes need a restart.

What's still missing: the time that the lid takes to move, others hearing when someone
tries a locked chest, keys for doors, and chests that stay unlocked or fill up over time.
Picking locks is undecided, see Advanced crafting below.

### Lifestones

Holtburg's lifestone stands where retail had it, next to Alcott, and the one in Hotel
Swank where ACE-World has it. Everything here is
from 204 uses in retail captures of January 2017, unless it says otherwise.

- **Using it:** the player walks up to 2 m from it, and raises their arms. Everyone
  near sees that and hears the stone. 5.7 seconds later, the player reads that their
  spirit is attuned, and has half of their stamina left, rounded down. It costs nothing
  else.
- **What it's for:** the server stores where the player stood. `/lifestone` and death
  lead there from then on. Using it again replaces the place. Those who never used one
  go to the town where they started. Alcott says the same about it. How `/lifestone`
  works is under Recall commands [above](#in).
- **When it doesn't work:** for someone who's more than 5.1 m away by the end, or who's
  busy with something else. Nobody in the captures was refused: the furthest was 5.06 m
  away. The text for being too far away is ACE's. Someone who's ready to fight stops
  that first, also as in ACE.

ACE refuses `/lifestone` to those who never used one. The server doesn't, as they'd have
no other way back to their town.

### Houses

Players can own the 8 cottages of Evensong Settlement:

- **Buying:** a cottage costs what it did in retail: 300,000 pyreals, a Writ of
  Refuge and an Iron Heart. The buyer has to be level 20 and stand within 5 m of its
  crystal. An account can own one house, and has to wait 30 days after buying one
  before it can buy another, even if it gave up the first. Paying and getting the
  house happens completely or not at all, so two players can't buy the same one.
  Retail also took trade notes, which this server doesn't have. Only the operator can
  hand out Writs so far.
- **Owner:** everyone sees whose cottage it is by its crystal, which sparkles and has
  the owner's name. As in retail, those who are near already only see the new name
  once they come back.
- **Who can go in:** only the characters of the owner's account and the guests, or
  everyone if the owner opened the house to the public. As in retail, that's also true
  for the yard, which is 24 m wide. The client keeps others out. When the house is sold,
  and when they enter the world in there, the server puts them in the middle of the
  settlement, on the spot that ACE's data has for that. It also does that to clients
  that walk in anyway.
- **Guests:** the owner can add up to 128 characters by name, as in ACE, also those who
  aren't in the world, see the list, and remove one or all. Those who are in the world
  read that. The owner can also open the house to everyone, and close it again. The next
  owner starts without guests.
- **Booting:** the owner can move one player or everyone out of the house and its yard.
  They can come back if they're welcome. Guests who are removed are booted, too, and so is
  everyone but the guests when the house is closed. Retail's captures show that for
  removing all guests, and ACE does it in the other cases.
- **Chest:** there's one in each cellar, where the retail captures of January 2017 have
  it. It holds 26 items and one pack, also as in retail, and is never locked. Players
  look into it in the same way as into a corpse, one at a time, and can put items in,
  take them out, and split and merge stacks across it. What's in it stays there, also
  after a restart, until the house has a new owner. Attuned items can't go in.
- **Who can use the chest:** the characters of the owner's account, and the guests who the
  owner lets. The owner can give and take that right by name, or for all guests at
  once. Someone who isn't a guest yet becomes one that way, as in ACE. An open house
  doesn't open the chest. Whoever loses the right while they look into it can't move
  anything anymore.
- **Hooks:** each cottage has 50, on its walls, floors and ceilings and in its yard, where
  retail had them. The owner's account can use one to hang an item on it, which everyone
  sees, and to take it off again. Guests can't, whatever else they may use. Daggers and
  Bucklers go on walls, and potions of healing, stamina and mana also on floors and in the
  yard, a whole stack on each. Examining a hook says whose it is and what's on it. No more
  than 25 hooks of a cottage can be in use, which is ACE's limit: no cottage in the
  captures had more than 9 in use. What's on them stays there, also after a restart, until
  someone else owns the house.
- **Rent:** 30,000 pyreals every 30 days, as in retail. The first period starts when the
  house is bought. Anyone who gets to the crystal can pay, also in parts, but not for
  the next period yet. An account whose rent isn't paid is warned whenever it enters the
  world. After 30 days, the rent is collected, or the owner loses the house and
  what's in its chest and on its hooks, and reads about that at once or at the next login. That also counts
  for the time when the server was off. There's no timer: the server checks it when
  someone enters the world, uses or examines a crystal, or does something else about a
  house.
- **Giving it up:** the owner can do that with `/house abandon`. The price isn't
  returned, and what's in the chest and on the hooks is lost. A house is also free again when its owner's
  character is removed for good.
- **Going home:** `/house recall` takes all of the account's characters to the
  crystal.

Retail also warned a few players again after they had entered, some of them every hour.
When it did that isn't known, so it's left out. The deed that retail gave to buyers is
left out.

What's still missing about the hooks:

- Items that do something when they're used on a hook, such as those that cast a spell, and
  books that others can write in. Retail had limits for how many of these a house can have.
- `@house hooks off`, which hides empty hooks. Retail also hid them while the limit of
  hooks in use was reached.
- Something to hang on ceilings: players can see those hooks, but no item fits.
- Armor, clothes and most other things that retail let players hang up.
- The colors and textures of items: they hang there in the plain colors of their model.
- The time that a character takes to reach for a hook.
- Hooks on roofs, which these cottages don't have.

What's still missing about the chest:

- Packs that aren't empty can't go in. In retail, they could.
- Whoever examines it doesn't see how much its contents weigh.
- The client isn't told when a player loses the right to use it while they look into it.
  It still shows the contents until they close it, but they can't move anything.

### Looks

What players can look like is in the game's files, which gromnie-server doesn't
come with. Import it from your own client:

```bash
gromnie-server import-looks "path/to/client_portal.dat"
```

This also has what armor and other clothes look like on players. After an update that adds
more of those, import it again.

The server can be running: players look the way they chose the next time they
enter the world. Until then, and for characters whose choices don't exist,
everyone has the plain body of their heritage and gender. Clothes that don't
exist are left out. For a server on
Cloudflare, see
[its README](../../crates/gromnie-server-worker/README.md#what-players-look-like).

### Dungeons

Clients drop an object that was in none of the rooms in view for 25 seconds, and
don't say so. So servers have to know which rooms can be seen from which, and
send the object again when its room comes back into view. Those lists are in the
game's files, which gromnie-server doesn't come with. Import them from your own
client, and start the server again if it was running:

```bash
gromnie-server import-rooms "path/to/client_cell_1.dat"
```

- **In dungeons**, players are then told about items, portals, doors, NPCs, monsters
  and other players when the room that these are in comes into view, as in retail.
  That goes for all rooms from which the outside can't be seen. After 21 seconds out of
  view, an object is sent again when it comes back, also as in retail.
- **Outdoors, and in rooms from which the outside can be seen**, such as Holtburg's
  inn, nothing changes: players see what's within 192 m. What retail did there isn't
  clear. That can include what's in a room of the first kind. In its own landblock,
  that ends when someone goes into one of these rooms, as the server reads the
  lists then.
- **Without the import**, that goes for dungeons too, and players miss objects that
  their client has dropped. The server says so when it starts.

This only decides what clients are told about. It isn't line of sight: whether a
wall is in the way of a fight, a spell or a use is part of Physics, which is out.
Hearing others goes by distance, as before. For a server on Cloudflare, see
[its README](../../crates/gromnie-server-worker/README.md#what-players-see-in-dungeons).

## In, but not built yet

The maintainer approved these on 2026-12-26. Each is meant to work as in retail, but
with one or two real examples instead of everything that retail had. When a pull
request delivers a part, it moves that part to the table above. The undecided parts
need the maintainer first.

| Mechanic | What's in | Undecided |
| --- | --- | --- |
| Combat | Players fight monsters with melee weapons, bows, crossbows and thrown weapons. Bows work already, see above. Resistances, and the stances, sounds and blood of these fights. Bare hands, armor and shields, a first weapon, monsters that fight back, stamina that melee attacks cost, and passive regeneration of health, stamina and mana over time work already, see above. Shots always reach their target after the time that they'd take, as there's no physics. Monsters that cast work already too, see above. Monsters that shoot, with one example: the maintainer approved both on 2026-12-27 | |
| Spellcasting | More than the seven spells that work already, see above: spells of level I of War Magic, Life Magic and Creature Enchantment, and the gestures and effects of these | Higher levels, Item Enchantment other than Aura of Blood Drinker Self I, Void Magic, dispels, portal magic, spells from items |
| Death | Monsters and players die already, players get vitae, and all of them leave corpses, see above | `/die` |
| PvP | Player Killers and Player Killers Lite can fight each other already, see above. Nobody gets experience for killing players | Servers where everyone is a player killer |
| Advanced crafting | Tinkering, salvage and imbues, with the chance shown first. Skill checks, failures and the dialog work already, see Basic crafting above. A single item can also have its own value, armor level, damage, material and workmanship already. Players see these when they examine it, and they count in fights, for vendors and when someone dies. Drudge Skulkers leave two of them, see Corpses of monsters. Their War Axe also gave 2% melee defense in retail, which isn't shown or counted yet. Items that come in stacks can't have any | Random loot (see the [roadmap](roadmap.md#loot)), augmentations, dyes, tailoring, lockpicking |
| Contracts | The rest of retail's starter contracts in Holtburg. Left out until players can do the first of their quests: contracts for sale, and Barkeeper Wilomine, who sold the three above in Holtburg | The starter contracts of the other towns, all other contracts |
| Housing | What the [hooks](#houses) in the cottages of Evensong Settlement still lack. Everything else about these works already | Villas, mansions, apartments, access for allegiances |
| Monsters that move | Monsters that run after whoever attacks them from further away than they notice players. Chasing players who are near, and what monsters do while they're calm, [work already](#in) | Fleeing, and calling others for help |

## Out

| Mechanic | Includes |
| --- | --- |
| Animations | Motions and stances that no mechanic above needs |
| Physics | Collision, gravity, line of sight, simulating projectiles and other objects |
| Data file patching | Sending data files to clients; the "up to date" check at login is in |
| Items and inventory | Using items other than for the mechanics above, and giving them to anyone but players and NPCs. Carrying, dropping, giving, trading, wearing, holding and examining items, examining players, and food, potions and healing kits are in |
| Monsters and NPCs | NPCs that move. NPCs that say more than one line are only in for quests and contracts. NPCs that stand still and speak, vendors, simple quests, and monsters that stand still or move are in |
| Chess | The board game |
| Sounds and visual effects | All that no mechanic above needs, such as weather and portal storms (portals are in) |
