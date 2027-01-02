# gromnie-server: game mechanics in and out of scope

This file decides what gromnie-server is for. [`protocol.md`](protocol.md) lists
the messages that belong to each mechanic, under the same names.

| Status | What it means |
| --- | --- |
| **In** | Build it, fix it, extend it. Some of it isn't built yet. |
| **Later** | Planned for a later phase. Don't start it until the maintainer says so. |
| **Undecided** | Ask the maintainer first. The decision goes in this file. |
| **Out** | Don't build it, not even as a stub. |

A mechanic that isn't listed is **undecided**.

Many mechanics have only one or two examples of what retail had. [`left-out.md`](left-out.md) lists
what's still missing, and why.

## In

| Mechanic | Works today | Still to do |
| --- | --- | --- |
| Sessions | Log in with a password, or with a [signed ticket](experiments.md#signed-tickets) if a site lists the server or the operator turned those on, or only with a ticket if they turned passwords off, connect, acknowledge packets every two seconds, answer pings, disconnect, send lost packets again when the client asks for them, or say that they're gone, ask the client for its own lost packets, and handle them in order. What still waits for a lost one counts when the session ends, or before another connection takes the character over, for up to 5 seconds | |
| Character sheets | If a [site](https://github.com/amoeba/zefir#servers) lists the server, which `gromnie-server setup` does, send it a signed [sheet](experiments.md#character-sheets) of each linked character when it leaves the world, and every 15 minutes before that if it changed or every 4 hours if not, and the site publishes it. A signed report every 15 minutes says since when the world exists, and how many accounts it has, unless the operator hides that | Sheets and reports in the Cloudflare version |
| Character select | List, create and enter with characters; logging off to character select | |
| World entry | New characters start in the town chosen at creation: Holtburg, Shoushi, Yaraq or Sanamar, and Olthoi in their lair. These are the places where retail's Training Academy let players out. After that, characters enter the world where they left it, even if they lost the connection. If that was in the air, it's where they were last on the ground, as the server doesn't work out where they would land. The server stores the place when they leave, and every 5 minutes, like ACE and GDLE. If a stored place makes no sense, they enter in their town. The server keeps all of a player's options, also those that only matter to the client. New characters have the same ones as in the captures, where they were always the same, so they share experience in fellowships that they create. One differs: they listen to Roleplay | The Training Academy, where retail's new characters started: they skip it here. Places that retail didn't let characters come back to, such as some dungeons: none of them can be reached yet |
| Seeing players | Players appear and disappear for others who are near, with the face, hair, eyes, skin and clothes that they chose, if the operator [imported those](#looks). The clothes are items, see [New characters](#new-characters). In dungeons, players see each other if their [rooms](#dungeons) are in view | A new body for those already near when the barber changes it, such as from skeleton to zombie: they see the old one until the player appears again. What retail did isn't known: the captures have three visits to a barber, none with a new body, and only from the player's own client. ACE and GDLE only send others the new look (`ItemObjDescEvent`), and with that the client can't change the body of someone it knows. It would need a new object. If a source ever shows it, the player could go and appear again at once for the others |
| Local chat | Speech and emotes, heard within 96 m | |
| Emote animations | Poses and gestures from chat emotes, such as `*dance*` and `*wave*`, seen by others who are near. Poses last until the player does something else | |
| Tells | Tells by name, and to the selected player; the client can reply to the last one | |
| Chat channels | General, Trade, LFG, Roleplay; joining and leaving. Lines are cut at 255 UTF-16 units (an emoji takes two), here and in allegiance chat, as the client doesn't show longer ones | |
| Squelches | By character, by account and for everyone; offline players too | |
| AFK | AFK mode and message | |
| Fellowships | Create, recruit, dismiss, quit, leader, openness, chat; members who join, new levels and vitals that are raised show up for the others, who also read about a new level. Fellows can share the experience for monsters (the maintainer's decision of 2026-12-27): evenly if everyone is within 5 levels of the leader or has at least level 50, by level if everyone is within 10, and not at all otherwise. That's decided when someone joins or leaves, or someone else leads. Evenly, each of two gets 75%, each of three 60%, then 55%, 50%, 45%, 40%, 35%, and 31.1% with nine. By level, everyone gets a part of the whole as large as what their next level takes. All of that is as in the captures. So is that nobody shares what NPCs give: in fellowships that shared experience, players got the same amounts from them as alone, 100,000 for example 9 times. It's only from ACE that fellows more than 600 m away get less, and nothing from 1200 m, or if one is indoors and the other outdoors or in another dungeon. Players can ignore invitations, and new characters do, as in the captures, until they turn that option off. Invitations from someone whom they squelched are always ignored, as the client's help for the option says. No source has a text for that, so the inviter reads the same as if all were ignored. Players can also accept all invitations, and then join without being asked. Whoever invites someone who ignores invitations, is in a fellowship already or is busy reads that in retail's words. Players are busy while they do something that takes a while, such as recalling, casting or crafting, and while they have another invitation to answer. They have 15 seconds for that, and the inviter can't invite anyone else until then. Both read it if the time runs out, and the inviter also if they decline. All of that is as in the captures, except that only ACE says what makes someone busy. Two fellows can open the corpses of each other's kills right away if both had the option to share loot on when they joined, whoever founded the fellowship. It's off for new characters. Everyone reads whose kills they can loot, and whose not anymore, in retail's words | Rewards from NPCs that fellows share: ACE has a second kind for that, which none of the quests here has, and the captures don't show for sure how retail split it. What retail did about a question that ended after 30 seconds, with an error (0x4DC): that's in the captures once |
| Attribute training | New characters have the attributes that they chose at creation, up to 330 points in all and 10 to 100 for each. Their health, stamina and mana follow from these alone, and start full. Olthoi can't choose, and have their own. All of that is as in the captures. Players can spend experience on attributes and vitals | |
| Movement | Walking, running, sidestepping, turning and jumping, seen by others who are near. The server checks that what clients report is plausible, then passes it on. It doesn't simulate it, so it can't stop players from walking through walls. It tells clients which of their positions it accepted, up to 5 times a second, or they'd hold their character back after 50 m. Others see everyone run as fast as their Run skill allows | |
| Recall commands | `/lifestone` goes to where the character used a [lifestone](#lifestones) last, or to the town where it started if it never did, and `/house recall` to the crystal of the account's house. As in retail, both take 15 seconds, everyone near sees the motion and reads about it, and `/lifestone` takes half of the mana right away, rounded down. Nobody can do anything else that takes time during it, get ready to fight or recall again. Someone who's more than 5 m from where they started by then stays there: that's GDLE's limit, which fits the captures. All others go to the town where the character started, at once. `/house recall` is refused without a house, as in retail | Places for the others |
| Lifestones | Players see the [lifestones](#lifestones) of Holtburg and Hotel Swank, on the radar too, can examine them, and use one to come back there after dying and with `/lifestone`, across logins. Spells tie players to one and take them there, which is something else: see [Portal magic](#portal-magic) | Undecided: other lifestones |
| Teleport and training effects | Only these and those of fights, chosen by the server. Characters are hidden, with the effect for that, from entering the world or recalling until their client has loaded; those left behind see them vanish. Whoever still sees them at the new place hears of that place before they're hidden, as in ACE and mostly in the captures. Known problem: the real client may still draw them at the old place until they move or the watcher turns to the new one (#594). Raising an attribute, vital or skill makes a sound for the player, and at the maximum, fireworks that others who are near see too. Logging off has none, as retail only had an animation for it: see Logout animation | |
| Logout animation | A character that logs off, or whose player loses the connection, plays the animation for that and leaves the world after 5 seconds. After closing the client, it first stands still for up to 30 seconds, as anyone could have sent that goodbye. Until then, the player can only talk in local chat. A swing that had begun goes on to its end and can still hit, as in the captures. They don't show that for bows, so there, an arrow that's still on the bow isn't shot. Until the character is gone, kills give it experience and count for its quests, also those by its fellows and by an arrow that was on its way. In the captures, players who were logging off still got shares of what their fellows killed. None shows it for their own kills or for quests, where it's as in ACE. They can also open the corpse first when they come back. If the connection is already gone, what such a kill gives is only stored when the character comes back, so a restart of the server before that loses it. Boots, bans and logging in again with the character end it at once. As in ACE, the time until it's gone counts as played, but that's only stored when the character comes back.<br>Until then, others can still attack it, and every hit with a weapon or the body is a critical one, also those of monsters, but not spells, see [ACE differences](ace-differences.md#less-certain). It can still evade them. Lasting spells of others that harm it, such as Imperil Other I and curses, work too, and are still there when it comes back. Those that help don't. Curses that it has go on, as in the captures.<br>Within 2 minutes after a hit between players, the character stands frozen for 20 seconds before the animation, as in retail, and the player reads that this is a delayed logoff. All of the above goes for this time too: for lasting spells that's from ACE, as the captures don't show any. If it dies, it comes back first, still frozen, and logs off from there, as in ACE. If it dies during the animation, it's gone once it fell, and is back the next time. Until the animation starts, nobody can enter the world with it, as in ACE | Find out if retail allowed anything besides local chat, such as emotes and tells |
| System messages | Text and error messages from the server | Pop-ups |
| Friends list | Adding by name, also offline characters; removing, clearing; who comes online or leaves; appearing offline | |
| Titles | One title, from the template chosen at creation; NPCs can give more, so far one for [killing Mukkirs](#mukkirs-for-the-royal-guard); choosing which one to show | |
| Allegiances | Swear to someone within 5 m, with their consent; break, info for leaders, login notices, allegiance chat, names, message of the day, officers and titles, boots, bans, locks, chat gags. Patrons get some of all experience that their vassals earn, and so on up to the monarch. Loyalty and Leadership raise that, and so do the time since the oath, the time played since then and the number of vassals. In a fellowship, everyone's own share counts. Vassals of a higher level than their patron pass up nothing until the patron reaches it. The panel shows how much each vassal has passed up. What vassals earn while their patron isn't in the world waits for them, which the panel shows too. Patrons get it as soon as they enter the world, and read how much it was. If the store fails then, they get it the next time | |
| Character deletion | Deleting characters, restoring them for an hour | |
| Skill training | Choosing skills at creation, training them with credits and spending experience on them | |
| Changing skills and attributes | Gems specialize or lower a skill, or move 10 points from one attribute to another, after the player said yes, see [below](#changing-skills-and-attributes). Only the operator can hand them out | Gems for other skills and attributes, and the temples where players got them |
| Augmentations | Two gems take experience for something that the character keeps for good: Might of the Seventh Mule lets it carry more, and Enduring Enchantment keeps its good spells when it dies, see [below](#augmentations). Only the operator can hand them out | All other augmentations, and the trainers who had the gems |
| Experience for using skills | The maintainer's decision of 2026-12-27. Whoever tinkers, heals or makes something from a recipe that can fail gets experience for the skill, as much as it was hard. So does whoever casts a spell and makes it cheaper with Mana Conversion, if the easier of its two chances worked. A failure gives nothing. Something harder than the last use that counted gives all of it at once. Anything else gives nothing for 2 minutes, and then more and more until it's all of it again after 15, also if they log off in between. ACE gives nothing at all for those 15 minutes, and less for something harder. The experience goes right into the skill, and there's a tenth more to spend, which fellows share like the experience for monsters. All of it counts towards the level. Skills at their highest rank give nothing. All of this is as in the captures, apart from what others in a fellowship get, which is inferred. There's no other limit on how often players do it. If the store fails, only the experience is lost | Later, with those mechanics: other skills |
| Character info | `/age` and `/birth`, about the player's own character | |
| Examining players | The panel shows the level, heritage, gender, title, attributes, vitals, fellowship and allegiance of a player in sight, or of the player's own character. Players choose whether it also shows their age, birthday, number of titles and number of deaths, and whether to use Deception against Assess Person | Chess rank and fishing skill, which the server doesn't have |
| Admin and moderation | Boots, bans and gags by moderators, whom only the operator can appoint; abuse reports; a log; advocates, whom only the operator can appoint too; chat channels for all of these: Abuse, Admin, Audit, Advocate 1 to 3 and Sentinel | |
| Carrying items | Players see the items that they have, and how much they weigh. They can order them, put them in packs, and merge and split stacks. They can drop them, and whoever is near can pick them up, up to three times what the character can carry without slowing down, which [Might of the Seventh Mule](#augmentations) raises. They can give all or some of a stack to a player, unless that player turned gifts off or can't carry it. After 10 minutes on the ground, items disappear, and cheap ones sooner, as in retail: half a minute and a second for each pyreal that all of a stack is worth, if that's 250 or less. When someone gets an item from a player or NPC, takes one off the ground or out of a corpse or chest, or drops one, they and those who are near hear it. As in retail, dropping a part of a stack is silent. The shortcut bar holds up to 18 of a player's items, or the player, and is kept across logins. What characters start with depends on their heritage and skills, see [New characters](#new-characters). Foci take the place of a pack, as in retail. Apart from that and what NPCs, monsters and chests have, only the operator can create items, outside of the game. What kinds of items there are is in the database: Apple, Bread, Pyreal, Sack, Guide to Chat, Book, Parchment, Letter to Ryndya, Water, Flour, Dough, Baking Pan, Apple Pie, Writ of Refuge, Iron Heart (the last two are for buying a house later), Pathwarden Token, Pathwarden Supply Key, Great Mana Charge, Viamont Toast, six kinds of Letter From Home, Olthoi Fibrous Healing Tissue, Acidic Infusion and those that players can wear or hold so far | Data for more kinds of items, as those are temporary; [some starting items](#new-characters) that retail gave; how fast players may move items (undecided: 30 at once, then 1 a second), or change shortcuts (undecided: 60 at once, then 1 a second); how many can lie on the ground (undecided: 100 in sight of each other and 2,000 in total, and players see up to 200); dropping and giving packs that aren't empty (undecided); whether a gift from someone who's squelched should be refused (undecided); why some items without a value disappeared within about a minute in the captures, as all of them stay for 10 here; slower running for others who carry too much, which only their own client shows |
| Cloaks | Players can wear a Cloak or a Chevron Cloak over everything else, from level 30 on, or a higher one for better cloaks. Everyone near sees it, if the operator [imported looks](#looks) again since cloaks were added. With the option to show the cloak off, nobody does, from the moment that the player changes it. Examining one shows its level, its experience, the set that it belongs to and its effect, see [below](#cloaks). While someone wears it, it gains all experience that they get for kills and quests, and reaches levels. Each level makes Melee Defense 2 better. From level 1 on, a hit now and then sets off the effect: a Cloak takes up to 200 of the damage away, and a Chevron Cloak makes all skills 20 better for 20 seconds. Shopkeeper Renald the Elder in Holtburg sells both, as a stand-in | No monster leaves a cloak: they're [wanted later](#cloaks-as-loot-later). All other kinds of cloaks, sets and effects. How often the effects come is our own estimate |
| Wearing and holding items | Players can wear clothes, and hold a weapon in one hand and a shield in the other, or a bow, crossbow or atlatl, see Bows, which leaves no hand for either, or something to throw, see Thrown weapons, which leaves one for a shield, or a weapon that takes both, see Weapons for two hands, or a weapon in each, see One weapon in each hand. Each kind of item has its slots. Only one item fits in a slot, except that clothes can share one if they cover different parts of the body, like a shirt and pants. Worn items weigh as much as carried ones, and players can drop, give, trade and sell them right away, or hand them to an NPC who wants them. Everyone near sees what a player holds, and can examine it. They hear when someone puts something on or takes it off, clothes too, and whenever something that was worn or held goes elsewhere, such as in a trade, into the corpse of whoever wore it, or with the last arrow. Entering the world makes none of these sounds. No armor so far can be worn over other armor, only over a Doublet, which has an armor level of 0, so it's always clear which piece a hit lands on. Items that are held, or lie on the ground, have the colors, textures and models that they had in retail, if the operator [imported looks](#looks), and so do arrows on their way. When the client asks about an item that it knew and that's somewhere else now, it's told again what that item is like, as in retail. Clothes change the look of whoever wears them, for everyone near, if the operator [imported looks](#looks). The clothes that a player chose at creation are such items, too, with the colors that they chose, see [New characters](#new-characters). With the option to show the helmet off, nobody sees what someone wears only on their head, from the moment they change it. The hood of a robe still shows. The only such items so far are the two [cloaks](#cloaks), Dagger, Training Spadone, the 21 training weapons for one hand that [new characters](#new-characters) can have, Buckler, Cloth Cap, Shirt, Pants, Shoes, 32 more hats, shirts, trousers and shoes that new characters can choose, Round Shield, Training Shortbow, Arrow, Light Training Crossbow, Quarrel, Training Atlatl, Atlatl Dart, Throwing Dagger, Training Wand, Hieromancer's Orb, Searing Orb, Staff, Brogord's Axe, Chainmail Girth, War Axe, Light Crossbow, Spine Glaive, Studded Leather Girth, Chainmail Leggings, Chainmail Breastplate, Steel Toed Boots, Cloth Gloves, Lugian Axe, Jaleh's Chain Shirt, Renegade Hauberk, Greater Celdon Shadow Girth, and the Pathwarden armor, robe and trinket. They're temporary, and only the operator can hand them out, except for what new characters start with, what the vendors in Holtburg sell, see Bows, Brogord's Axe, which is part of a [quest](#brogords-axe), the twelve classes of [plain items](#plain-items) that monsters leave, and what's from the Pathwardens' [chest](#chests). Some have spells, see [Spells on items](#spells-on-items) | Other jewelry, which has no data yet; which layer of armor counts and is seen, once there are items that go over each other; colors of single items that aren't from creation: each kind has one for now. Some of what retail items need, see [Item requirements](#item-requirements) |
| Item requirements | Some items can only be worn or held by those who have what they need: a skill, with or without spells, an attribute without spells, or a level. Everyone can see that when they examine the item. Others are refused, and the item stays where it is, see [below](#item-requirements) | Other kinds of requirements. There's a list [below](#item-requirements) |
| Spells on items | An item protects or strengthens whoever wears it, or gives them more experience, for as long as its mana lasts: the Pathwarden armor, robe and trinket, and the [magic items](#magic-items) that monsters leave. Those of Pathwarden are the spells that the items had in retail, also if players can't cast them here. Examining these items, using up their mana, and filling it up again with a Great Mana Charge or a [mana stone](#mana-stones) work too, see [below](#spells-on-items). In scope for mana stones since 2026-12-31 | The four stronger mana stones and the other mana charges, for now: see [Mana stones](#mana-stones). **Later:** more kinds of magic items |
| Player trade | A player can ask another to trade, which opens the trade window for both. They can offer up to 50 items each and swap them. The swap happens when both agreed to exactly the same items, completely or not at all. Any change needs both to agree again, and nobody can agree within a second after one, as in retail. Players can also offer what they wear or hold, and both can examine what's offered. Offered items can't be moved, put on, merged, split, dropped, given away, inscribed, written in, sold or paid with. Both need room for what they get, and can't carry more than for picking something up. The trade ends when someone closes it, goes more than 5 m away, logs off or loses the connection. Players can ignore trade requests, and those whom they squelched can't ask. Five requests at once, then one every 10 seconds | Trading packs that aren't empty (undecided); how fast players may offer items and agree (undecided: 60 at once, then 2 a second, both together) |
| Books and inscriptions | Players can open a book that they carry, and turn its pages. What Guide to Chat says is in the database, the same for everyone. In a Book (50 pages) or a Parchment (1 page), whoever carries it can add pages of up to 1000 characters, and change and remove the ones that they wrote. Pages stay with their book. Only the operator can hand out books, except for Letter to Ryndya, which is part of a [quest](#brogords-axe), A Cryptic Note and Sir Rylanan's Letter to Sir Tenshin, which are part of [another](#the-holtburg-part-of-regicide), the Letters From Home that [new characters](#new-characters) have, and Shopkeeper Renald the Elder in Holtburg sells Parchments. Examining an item that they carry or wear, that a player in sight holds, that lies on the ground in sight, that their partner offers in a trade, or that a vendor in sight sells shows its value, its burden, how many pages a book has, and what's inscribed on it. Players can add and change 100 pages at once, then one every second. That limit is our own, not retail's. They can inscribe items that allow it, which are Sack, Book, Parchment, Baking Pan, Iron Heart and those to wear and hold so far. Items of quests also show a description, and that they're bound to whoever has them. Weapons show their damage, speed and skill, and a bow also what it does to the damage of its arrows and how far it shoots. While someone holds one, its damage, speed, attack and Melee Defense include what spells on them change, and are marked as better. Only who wrote an inscription can change or remove it, while they carry or wear the item. Gagged players can still write and inscribe, as in ACE: its gags are only for chat, and no capture shows one | How fast players may inscribe items (undecided: 10 at once, then one every 3 seconds); books in which anyone may change every page; what players see if a page can't be given to them, such as while the database fails (undecided: a page without text, which the client asks for again when they turn back to it), or if they can't add one (undecided: the client loads the book again, or shows it without pages until they open it again); the other things that retail showed about items, such as how to use them; more books; reading books that lie on the ground or hang on hooks |
| Walking up to things | A player who uses an NPC, a vendor, a portal, a door, a lifestone, a chest or a house's crystal, picks up an item, uses a key on a chest or a lockpick on a lock, gives something to an NPC or a player, asks a player to trade, or uses a healing kit on one, from too far away walks there first, as in retail, and everyone near sees that. The client does the walking: it goes up to 3 m from an NPC or a crystal, 2 m from a door or a lifestone, 1 m from a chest, 2 m from a corpse, 0.6 m from an item, or from whoever gets something or is asked to trade, and right up to whoever is healed, or into a portal. Chests and corpses open right away only if there's no more than their distance between them and the player, as the client closes them otherwise: 1 m for a chest and 2 m for a corpse. The same goes for a house's hooks, with 10 m. If something hangs there, the server doesn't know how wide that is, so players may walk a bit further than they'd have to. It goes for vendors too, with 3 m, as the client closes their shops otherwise, and for other NPCs. For everything else, the server doesn't know how wide it is, so it adds 1.5 m. Someone who stands still for 2 seconds on the way reads that they can't get there, as in retail. A chest, corpse or shop stays closed then, and nobody loses a key. For everything else, 5 m are near enough then, which isn't from retail: it's for those who stop a bit too early, as the server doesn't know how wide things are, and for clients that can't walk. On arrival, it checks again whether the player can do that. The walk ends when the player moves or jumps, attacks, gets ready to fight or stops that, takes another fighting stance because of what they hold, crafts, uses `/pklite`, recalls, goes through a portal or has to leave a house, or wants to do another of these things. As in retail, the player reads that they can't get there, or that it was cancelled. It also ends after 15 seconds. That's a guess of ACE's, not from retail | Walking to a vendor who's too far away to buy or sell, after the window opened. Those who come near during the walk, or saw the player jump just before it, see the character move without walking. Left out: turning to something that's near already, which retail had players do unless they stood within a container's distance from its center, the animation for picking something up, and walking to something in the world to use a carried item on it, apart from healing kits, keys and lockpicks |
| NPCs that stand in one place and speak | Characters that the server runs. Players near them see them, on the radar too, and can examine them. One that's used says its line to that player alone, or more, if it's part of a quest: see Simple quests. As in the captures, most NPCs [turn to the player](#npcs-that-turn-and-make-gestures) first, and some bow, wave, shrug or nod. They come from the world database, which is read once: changes need a restart. NPCs can have looks and clothes of their own. The fifteen scriveners near Holtburg have those from the captures, and so do Sir Rylanan, the Reformed Bandit, Monty the Munificent and Aun Akuarea, a Tumerok far southwest of it, with a body that no player can have, and in Holtburg Novedion the Gem Seller, a Lugian, Archmage Cindrue, Shopkeeper Renald the Elder and Ianto. The five others in and around Holtburg and the Royal Guard east of it have none yet. All 30 are temporary | Undecided: the looks and clothes of other NPCs, what Assess Creature shows of them, and whether players can have the name of an NPC |
| Seeing monsters | Players near them see them, on the radar too, and can select and examine them. They see how much health a selected monster or player has. The client shows none for NPCs. Monsters come from the world database, which is read once: changes need a restart. The nine around Holtburg, a Drudge Skulker, a Tan Rat, a Mud Golem, a Mud Golem Sludge Lord, a Chicken, The Chicken, a Small Shadow Child and two Small Fledgling Mukkirs, are temporary. The [Cave of Alabree](#the-cave-of-alabree) has the 18 that it had in retail. Two Hollow Minions belong to [a quest](#the-holtburg-part-of-regicide) | Undecided: what Assess Creature shows of them, and more detailed looks |
| Fighting monsters in melee | A monster attacks players and their [golems](#summoning) within 4 m of it, but no player whose client is still loading. It turns to someone in reach at random and swings, then waits up to a second. The server decides whether it hits, from the monster's attack skill against Melee Defense, and how much damage it does. The player reads about hits and evaded attacks and sees their health go down, and everyone near sees the swings and the blood and hears the hits. Lost health is stored. Players can switch to melee mode with empty hands or with a weapon for one hand, both with or without a shield, which everyone near sees, and attack a monster that they see at one of three heights. If it's more than 4 m away, their client runs them up to it, which everyone near sees. With the option to charge, which new characters have on, they run faster, but only 15 m: after that, the attack ends, and they read that they charged too far. Without it, they run as far as they have to. If they don't get any closer, such as in front of a closed door or after a monster that's faster, the attack ends too, about 1.5 to 4 seconds later. They have to attack again then. All that is as in the captures, where being stuck mostly ended attacks after 1 to 3 seconds. The rule for that is the one of the client for its own movement, and as this server doesn't know about walls, it goes by where the client says that the character is. Attacks that repeat by themselves only go on within 15 m of the target, which fits the captures, but isn't certain. The character swings again until the player stops, or once if they turned off repeating attacks. A longer power bar takes longer and does more damage. The server decides whether a swing hits, from the weapon's skill against the monster's defense, and how much damage it does, from the weapon, the player's Strength, or Coordination with Finesse Weapons, and the monster's armor and resistance to that kind of damage. Any weapon makes it 5% more, see [Damage rating](#damage-rating). Each part of a monster's body has its own armor: at each height, a hit lands on one of the parts there by chance. Those parts, their armor and chances are from ACE World, and that they're used like this is from ACE. The captures can't tell, as hardly anyone attacked the same monster at more than one height. Swords, staffs and most daggers thrust with less than a quarter of the power bar, make a backhand slash with up to three quarters, and a full slash with more. Axes and maces make a backhand slash with less than half of it, and spears always thrust, except for the Spine Glaive, which thrusts and slashes like a sword: all 219 captured hits at about 0.15 to 0.2 of the power bar pierced, and of 175 from about 0.25 on, 159 slashed and 16 did fire damage. Weapons for the fists punch, weakly with less than half, also with a shield, and never kick. Thrusts pierce, slashes do slashing damage, and blunt weapons bludgeon either way. All that is as in the captures, and the times are the client's own. That Finesse Weapons use Coordination is only from ACE. The Dagger strikes twice with each swing, and each strike hits or misses by itself. It slashes, or thrusts, which pierces, if the player holds a shield, whatever the power bar. With another weapon in the left hand, see One weapon in each hand. Such swings cost no more stamina than others, but take longer. In the captures, examining this kind of Dagger showed that it only strikes twice, weapons did that with little power too, thrusts always pierced and slashes never did. That this kind of Dagger thrusts with a shield and slashes without one, and that it does more damage with Strength, are only from ACE. Examining a weapon shows whether it strikes more than once. Bare hands punch, or kick with more than 75% of the power bar, as in the captures. A kick does as much damage as a punch would with that much power. Bare hands use the best of Heavy, Light and Finesse Weapons. Slower weapons make slower swings. Each swing costs stamina when it starts: 2 with the whole power bar, or 3 if what the player holds has a burden of 700 or more, as Brogord's Axe does with or without a shield, and 1 with a third of the bar or less. Being attacked in a fighting stance costs 1, whether it hits or not. Endurance makes swings cheaper, and for those who trained Melee Defense, some attacks on them cost nothing. Players without any stamina read that they're exhausted. They go on swinging, but hit as with an empty power bar, and hardly evade melee attacks. Armor protects the parts of the body that it covers, better against some kinds of damage than others. A shield protects a player in a fighting stance from what's in front of them, up to half of their Shield skill, or all of it if they specialized. More than 200 points of Strength and Endurance together make the damage of melee attacks and War Magic less, but not what Harm Other and Drain Health Other take. Examining armor and shields shows how well they protect. The attacker reads about hits, critical hits and misses, and everyone near sees the swings and the blood and hears the hits. Whoever selected a monster or another player sees their health go down, within 5 seconds as in retail. Players who take, change or put away a weapon, shield, bow or wand in a fighting stance stay ready to fight, in the stance and mode for what they hold then, as in the captures, but stop attacking. If that's another stance, they get into it first, and the item follows when they stand like that: after 1.1 to 1.3 seconds, or up to about 3 with a bow or crossbow, as they get an arrow ready first. Until then, they can't attack, move other items, eat, craft or cast. With a bow but no arrows, they stand at peace. Nobody can make things out of items while ready to fight. Hits on armor sound like leather, chain or metal, and hits that do nothing give sparks instead of blood. The more of the health a hit took, and the less is left, the stronger the blood. A hit that would take a fifth of the health without the target's resistance makes it cry out, and harder ones do so louder. All that is as in the captures, for players and monsters. Monsters don't twitch when they're hit: in the captures, retail sent no motion for that. What weapons add to their wielder's Melee Defense counts, such as the 5% of training weapons for the fists, and so does what a War Axe can add to the attack skill, see Advanced crafting. How well monsters fight, how they attack, and what weapons do is in the world database. The weapons for one hand so far are Brogord's Axe, the Dagger, the War Axe and the Spine Glaive that monsters leave, and the training weapons that [new characters](#new-characters) have | Weapons that strike more than twice, or both once and several times, and weapons for the fists that slash and pierce: in the captures, their weak punches pierced and the strong ones slashed. Weapons that take from their wielder's attack skill: there are none here. Whoever drops or gives away what they hold in a fighting stance, or puts it in a chest, changes it and the stance at once, as the captures don't show how that was. The sounds of hits on the few monsters that wear armor. Shoes don't count for kicks here, as no source shows well enough what they did, see the [ACE differences](ace-differences.md#less-certain). No gloves here have damage of their own |
| Monsters that chase | A monster that notices a player, or a [golem](#summoning) that one summoned, gets ready to fight, runs straight to them, and swings. The skulker notices players within 10 m and the rat within 16, as in ACE World. During the first second of a swing it stays with the player, however they move, as in the captures, but it never leaves its circle, see below. If the player gets away, it runs after them again. It also goes after whoever attacks it from further away, even in vain, as in the captures, where they came from up to 80 m away. They're as fast as in the captures: the skulker runs 5.4 m/s, and the rat 10.7. The server doesn't know where walls, trees or hills are, so each monster stays within a circle of open, flat ground around its home, of 24 m for these two, 12 m for the golem, 15 m for the Sludge Lord, 5 m for the Chicken and 16 m for The Chicken, and only goes after players and golems in it. It still hits whoever is outside but in its reach, which is up to 4 m from where it stands. Whoever attacks from further away is left alone, as the server can't tell whether the monster would get there: the monster stays or goes home, and forgets them, as in ACE when a target is too far away. Only the two chickens still know who attacked them if they come near later. If someone attacks a monster that's calm, others of the same type of creature that are calm too go after the attacker with it, without a sound or a text, as in the captures. They come from as far as they notice players, which is from ACE and fits the captures, but not out of their own circles. A monster that only notices someone, or that's awake already when it's attacked, calls nobody. So of the four shreths in the low hall of the Cave of Alabree, a shot at one from far away brings those near it too. Once it has lost everyone, it goes home, at a walk if that's less than 15 m, and calms down there. It can notice someone on the way. Near walls, monsters stay where they are, with a circle of 0 m. In dungeons, each can have a rectangle of floor instead: see the [Cave of Alabree](#the-cave-of-alabree). The two live about 290 m from where new characters arrive, so they leave those alone. To get there, head north-northwest (126 m west and 263 m north), down to the flat ground before the lake. That's about two minutes at a walk, and nothing is in the way. They're on the radar from about 50 m away | Chasing further, as in retail, and on hills, which needs the heights of the ground. Monsters can stand inside each other. In the captures, some monsters didn't come when others were attacked, for reasons that we don't know: here, all do. Peaceful ones never come, as ACE and GDLE disagree about them. Fleeing isn't missing: in the captures, no monster of any kind was ever sent away from someone, in about 5 million moves, and neither ACE nor GDLE has it |
| Monsters that cast | A Mud Golem lives about 1.8 km west-southwest of where new characters arrive in Holtburg, at 39.7N, 26.3E, where captures show one. It notices players and their [golems](#summoning) within 13 m, treats both alike, and stays within 12 m of its home. Most of the time, it runs to them and hits them with its fists. Instead of any of these attacks, it can cast Shock Wave I, Acid Stream I, Shock Wave II or Drain Stamina Other I, from wherever it stands: it turns to the player unless it looks at them already, holds out its arms, and the bolt leaves 0.43 seconds later, from two thirds of its height, as in the captures. When the bolt arrives, the server decides whether the player resists, from the golem's War Magic against Magic Defense, and how much it hurts. The player reads the same texts as from another player's bolt, and that the golem was too far away if they got out of the spell's range meanwhile, as in retail. The drain works right after the gesture, within 10 m, and takes a tenth of the player's stamina, but no more than half of what the golem has lost. That's mostly nothing, and then the player reads "You fail to affect your  stamina due to Mud Golem casting Drain Stamina Other I on you", as 8 of 9 players did in the captures. Players can't learn or cast it. How often the golem casts is from ACE: 6% for each of these spells, and 2% for Shock Wave II. Up close, 14% of the attacks in the captures were spells, and ACE has 19%. Each spell costs as much mana as for players, 5 or 10, when it works, and 1 comes back every 5 seconds, as in the captures. A monster that doesn't have enough for a spell attacks in another way, as in ACE. The golem has 100 mana, so that takes a long fight: in the captures, none ever missed more than 16. Monsters also lose stamina: 1 for each swing and each attack on them, and 2 for a shot, and 2 or 3 come back every 5 seconds. Its War Magic of 60 is from ACE too, as captures don't show it. There, its bolts did 10 damage three times, and those of all monsters 6 to 37. The Mud Golem Sludge Lord, about 2.3 km north of where new characters arrive, at 51.5N, 32.1E, where a capture shows one, is twice as big and much stronger. It casts Shock Wave II and Acid Stream II, which do 26 to 52 damage, as in the captures. How often is from ACE, which has 6% for the same bolts of level I. In the captures, it never cast those. ACE World also gives it Drain Stamina Other I, but no capture shows that: 16 of its 17 casts threw a bolt, and a player resisted the other one. So it doesn't cast it here. Which monster casts what and how often is in the world database, for now only spells that throw a bolt, and that drain | Turning once more when the bolt leaves, which monsters did after about half of the casts in the captures. Aiming ahead of players who move |
| Monsters that pass the time | While no player is near enough to fight, monsters do something now and then, every 4 to 6 seconds as in the captures: a gesture of their own, a turn, or a walk of a few steps. Players near them see it. What each kind does, and how often, comes from ACE World. The skulker, the rat, the golem and the Sludge Lord only have gestures, and the shadow child does nothing. The chicken scratches and pecks half of the time, turns one time in ten, and three times in ten, it heads for a point up to 3 m from its home and looks north afterwards, as in retail. If that point is less than about 2.6 m away, it only turns. In the captures, chickens did that a bit less often, one time in four. It only fights those who attacked it, even in vain, and forgets them once it has calmed down after a fight. It lives where one lived in retail, 273 m straight south of where new characters arrive. That's about two minutes at a walk, across the road and up to the trees before a house with torches, and nothing is in the way.<br>Another one, The Chicken, crosses the road in Holtburg, where it did in retail: about 100 m southwest of where new characters arrive. About every 10 seconds, it either scratches or, one time in three, runs 15 m across the road, turns around, and later comes back, as often as in the captures. In retail, it stopped a bit further on or less far each time. That it always stops at the same two places is this server's simplification, so that it never gets away from its road. It leaves players alone in the same way as the other one | Monsters that walk around further away, as on patrol, and what they say |
| Monsters that shoot | A Small Shadow Child with a bow, a Yumi, stands about 1.2 km north-northeast of where new characters arrive in Holtburg, at 46.7N, 35.3E, where captures show one. It notices players within 17 m, as in ACE World. It raises its bow, takes an arrow into its hand, turns to the player, aims as high as the arrow has to fly, and shoots, and everyone near sees all that and the arrow on its way. Its shots are about 2 seconds apart, as in the captures. When an arrow gets there, the server decides whether it hits, from the child's skill of 120 against Missile Defense, and how much damage it does, as for a player's arrow. The player reads the same texts as in melee. It never runs after anyone, and shoots at players right in front of it too, as in the captures. A player who comes no closer than 17 m is left alone unless they attack it, although its bow reaches further. Once it's fighting someone, it goes on until they're more than 30 m away: in the captures, most gave up at 25 to 30 m. Then it puts the arrow away and calms down where it stands. It never runs out of arrows: in the captures, the stack in its hand kept its number. Instead of a shot, it can cast Flame Bolt I, Frost Bolt I, Lightning Bolt I, Force Bolt I or Whirling Blade I, with the arrow still in its hand. Each has 3%, as in ACE World. The bolt leaves after 1.9 seconds, and it aims again 3.8 seconds later, as in the captures. It's half transparent, as all 334 were there, but not its bow. Players can neither get nor hold its bow. What a monster holds is in the world database, for now only a bow with arrows for it. In the captures, 17 of 38 had this bow with an Arrow, class 47057, which ACE World doesn't have, so its damage isn't known. The child here shoots an Arrow of class 31717 instead, the one that players have too: it has the same name, model and icon. Its attributes and health were the same in the captures as in ACE World, so its skills are from there, although ACE World gives it no bow | Changing to its fists. In the captures, 17 children did that soon after one of their arrows had hit something else than the player, but after 2 shots or only after 14, so the rule isn't known. Here, nothing stops arrows, so it can't happen. Elemental bows: how much damage their arrows did isn't known. A few more spells that ACE World has for it. Its arrows get through walls and hills, like those of players. Crossbows and thrown weapons. The rest of the [random treasure](#random-treasure) in its corpse |
| Monsters that die | A monster without any health left falls down, which everyone near sees, and leaves its corpse a moment later. It comes back after a while, at its home and as good as new: see [When monsters come back](#when-monsters-come-back). Whoever killed it reads one of retail's texts for that kind of damage, or for a critical hit. Everyone who hurt it gets experience for their share of the damage, and shares that with their fellows, see Fellowships above. What the monster healed in between counts against everyone alike. The shares of those who left are lost. The experience is stored right away, or later if the store fails, and the client shows it and new levels, without a line about it in the chat, as in retail | Luminance. For quests that count kills, see [Mukkirs for the Royal Guard](#mukkirs-for-the-royal-guard) and [Sludge Lords for Aun Akuarea](#sludge-lords-for-aun-akuarea) |
| Players who die | A player without any health left falls down, which everyone near sees. They read one of retail's texts about what killed them, and so does everyone near. Until they're back, they can't move, fight, cast spells, recall, trade, or use or move items, and monsters leave them alone. What they were doing ends, such as eating, healing, casting a spell, reading a scroll, using a lifestone or recalling, and nothing is used up. After 1.1 seconds, they're where they used a [lifestone](#lifestones) last, or in the town where they started if they never did, at peace, with 75% of their health, stamina and mana. The lifestone protects them for a minute: attacks do nothing, except that the player reads about it and everyone near sees a shield. That ends when they attack, start to cast a spell, or go through a portal or recall. If they leave the world, it goes on when they come back, for as long as was left, as in the captures. Whoever logs off or loses the connection while they fall comes back like that too.<br>With `/die`, players kill themselves: they say five lines, 3 seconds apart, and die 3 seconds after the last. They read that they killed themselves, and the corpse says so too. The lines, the times and the messages are those of 21 uses in the captures. The rest is from ACE, as no capture shows it. Meanwhile, players can't attack, cast, recall, move or give items, eat, heal, or do anything else that takes a while, but they can walk. If they were already on their way to pick up or give something, they still do. It goes on while they log off, unless they're gone first. Whoever hurt a Player Killer most still counts as the killer: only they and the owner can loot the corpse, and the dead have their respite. But nobody reads who defeated them, and the killer can go back to Asheron. A Player Killer Lite whom another one hurt loses nothing | After a restart, the protection of those who weren't in the world is gone. Whoever is killed while logging off is gone before they'd get up, and comes back the next time |
| Corpses of monsters | Players can look into the corpse of a monster, see what's in it and take that, all or a part of a stack, or wear it right away. They walk up to it first. Only whoever hurt the monster most can open it at first, where a player and their [golem](#summoning) count separately, and what the golem did gives its owner that right, and fellows who share loot with them. Once they've closed it, or after 2 minutes, everyone can. One player at a time can look into it. Whoever can't yet reads why, as in retail. A corpse is gone after 5 minutes with what's left in it, but not while someone looks into it, or 6 seconds after it was closed empty. Examining it shows who killed the monster, which can be a player's [golem](#summoning), and how much the corpse weighs: 6000 and what's still in it, as in the captures. Clients are told the same burden when a corpse appears. What each monster leaves is in the world database. Its trophies have a chance of their own each. On top of that comes [random treasure](#random-treasure): pyreals, healing kits, lockpicks, peas, mana stones, some food and potions, [plain items](#plain-items) that differ each time, so far of twelve classes of weapons, armor and clothes, scrolls, and [magic items](#magic-items), so far of five classes. A Drudge Skulker sometimes leaves a Peppermint Stick (10 of 100), an Academy Stamp (3) or a Drudge Charm (2), a Tan Rat its tail (15), both golems a Mud Golem Heart (5) or a Pyreal Mote (1 of 200), a chicken a Chicken to eat (75), a Small Shadow Child a Dark Speck (7 of 45), and a shreth one of two kinds of Little Green Seeds (1 each). These chances are ACE World's and fit the captures, apart from that of the speck, which is from the captures. A corpse with nothing in it is gone after 6 seconds, as is always the case for The Chicken in Holtburg. After a restart, all corpses of monsters are gone | What the trophies are for: nobody wants them, and there are no recipes for them. The Muddy Towel of the golems and the Whole Chicken: only a part of their colors changes, which the server can't describe yet. How long a corpse stays that's empty from the start and that nobody opens (#388): in the captures, some of The Chicken's stayed for 18 to 39 seconds, and others were gone sooner. The rest of [random treasure](#random-treasure). **Later:** corpses with treasure from big monsters, and rare items (see the [roadmap](roadmap.md#loot)) |
| Corpses of players | Players lose some of what they have when they die, following the rules that Turbine published. Up to level 5, that's nothing. After that, it's half of their pyreals, rounded up as in the captures. From level 11 on, it's an item too, as in all of the captures, and from level 21 on, there can be more of them, up to 14: the most valuable ones, where all but the best of a kind count half, and only one of a stack. What they wear or hold is safe until level 35. Packs and bonded items always are. They read what they lost and where their corpse is, as on the map. It lies where they died, looks like them, and has all of it. Its burden is as with those of monsters. Players can always open their own corpse. Others read that they can't yet, until its owner has opened and closed it. It's there for an hour, or 5 minutes for each level if that's longer, also after a restart, and gone 6 seconds after it was closed empty. Whoever loses nothing leaves no corpse, and neither does a Player Killer Lite whom another one kills. For Player Killers whom another player kills, there are other rules: see Player Killers. Whoever logs off while they fall leaves one too.<br>With `/permit`, players let someone open one of their corpses, now or later, but never one of a Player Killer whom a player killed. The other one has to accept that in the client's options or with `/consent`, which is off at first, as in ACE. A permission ends after an hour, once it's used, when either of them ends it, or when whoever has it logs off. Nobody has more than 20. That's what the client's help says, and the texts are from the captures. Only from ACE are taking one back, looking at one's own or ending those, and that whoever used one can open the same corpse again. Everyone else still waits for the owner then. No source has a text for someone who squelched the player or has 20 already: they read that the other one isn't accepting permissions | After a restart, it looks like someone without clothes and with a plain face, and others have to wait for its owner once more. Where it is isn't told for deaths indoors, as in ACE |
| Vitae | Whoever dies is weaker for a while: they lose 5% of their skills and of their highest health, stamina and mana. More deaths add up, to 40% at most, and to less below level 15. All experience that they earn, from monsters and from NPCs, gives it back bit by bit, as fast as in the captures: a percent costs more at higher levels. The player reads when it does, and the client shows the vitae among the spells. It's kept across logins. Player Killers Lite lose nothing when another one kills them | When the last death was, which the client gets as just now. |
| Passive regeneration | Health, stamina and mana come back over time, every 5 seconds. For someone with nothing special, that's 0.3 health, 3 stamina and 1 mana each time. Those with a lot of strength and endurance get more health, and those who fight or run get half as much health and stamina. Resting gives more: 1.25 times the stamina while crouching, 1.5 times while sitting and twice as much while lying, as in the captures, and 2, 2.5 and 3 times the health. Those for health while crouching and sitting are ACE's, as the captures have too few. Everyone near sees these poses. Emotes such as `*sit*` don't count as resting. The player sees it at once, and so do their fellows and whoever selected them. Nothing comes back while a character isn't in the world. Monsters get health back too, 1 in about 75 seconds. Regeneration Self I makes that 10% faster for the caster, and Fester Other I 9% slower for a monster or another player | Other spells and augmentations, which gave more, and other rates for other monsters |
| Player Killer Lite | Players become one with `/pklite`. Everyone near sees the motion and reads that they're looking for a fight, and 15 seconds later sees the new status: on the radar, and when examining them. It doesn't work for someone who's more than 5 m from where they started by then, and nobody can recall, craft or get ready to fight during it. It ends when they log off, or when another player kills them.<br>They can attack each other in melee and with bows like they attack monsters, and it's the same calculation. Both read about each hit, critical hit and evaded attack. Harm Other I, Drain Health Other I, all bolts, streaks and arcs, and the five spells that weaken for a minute work on them too, and both read what the spell did, or that it was resisted. Whoever wins reads one of retail's texts about the kill, but gets no experience. The other one comes back like everyone who dies, isn't a killer anymore, and loses nothing. Nobody can attack a player who isn't one, or attack players without being one: the attacker reads why. Spells are cast anyway, and refused when they'd work.<br>After a hit in melee, with an arrow or with a spell, neither of the two can start to recall or go through a portal for 20 seconds. A recall that started before the hit goes on. Portals did that in retail. For recalls, it's from ACE: the captures don't show one that soon after a hit. As in ACE, a spell that weakens someone counts as a hit. Evaded and resisted attacks don't count, and whoever dies doesn't have to wait. For 2 minutes after a hit, logging off or losing the connection takes 20 seconds longer: see Logout animation | A corpse for whoever loses: the captures aren't clear about it. What else ACE refuses after a fight, such as some spells. Whether retail let players recall during the 15 seconds: as in ACE, it's refused |
| Player Killers | Two altars in Hotel Swank make players Player Killers and take that away again. Holtburg has a portal there, and another one leads back outside. Where the first one stands is this server's own choice, as no source says it. Bael'Zharon's altar takes 10 seconds and Asheron's 5.6, with retail's texts and motion, also for someone who's that already. The client asks whether they're sure. Players can walk away meanwhile, but do nothing else that takes a while, and don't attack, as in ACE: they stay ready to fight, and a swing that began ends. An altar serves one player at a time, and stays silent for a Player Killer Lite, as in ACE. Everyone near sees the new status, on the radar and when examining them, and it's kept across logins. Player Killers fight each other like Player Killers Lite do, but not those, and nobody gets experience for it. <br>If a player strikes the last blow against a Player Killer, everyone in the world reads who defeated whom, and where on the map if it's outdoors, unless they turn that off in the client's options. The dead lose more than to a monster: half of their pyreals at any level, and an item for each 10 levels and up to 2 more, 14 at most, also of what they wear, as Turbine's rules say and the captures show. Only they and whoever did them the most damage can open the corpse, until one of them has closed it, and others read why. What they healed in between counts against everyone alike. From when they're back, they have a respite of 5 minutes, when they're no Player Killer: nobody can attack them, and they can't use an altar or become a Player Killer Lite, as in ACE. It only runs while they're in the world. Then they read that they're a Player Killer again. Whoever did the most damage can't go back to Asheron for 15 minutes: his altar shudders, and does nothing. That's from ACE and ACE World, as no capture shows it | The line that retail left out for about 3 of 10 kills, without a reason that the captures show: here, there always is one. All other altars |
| Portals | Players near a portal see it, on the radar too, and can examine it: where it leads, and from which level to which it takes players. Walking or jumping into it takes them to its destination, and so does using it, which walks them into it, if their level fits, they didn't go through another in the last 10 seconds, and no fight with another player keeps them from it, as in retail. A trade ends then. They come from the world database, which is read once: changes need a restart. Someone who used a portal that refuses them reads why and stops there. The first two lead into the Cave of Alabree, west of Holtburg, for levels 1 to 20, and back out. Two lead to Hotel Swank and out of it: see Player Killers. Two more lead into the Holtburg Dungeon, 380 m north of Holtburg's lifestone, and back out: see [Locks](#locks). A portal can also ask for a quest, such as the one into the Asuger Temple. The last one leads out of there: see [The Holtburg part of Regicide](#the-holtburg-part-of-regicide) | Undecided: other portals, and all other limits that retail's had. Spells can tie a player to a portal and take them where it leads: see [Portal magic](#portal-magic). They can also summon a [gateway](#portal-magic) that leads there |
| Signs, doors and houses | The 8 cottages of Evensong Settlement, 1.7 km east of Holtburg, can be [bought](#houses). Until then, anyone can walk in. Using a cottage's crystal shows what it costs, how much its rent is and which level a buyer needs, as in retail. Players can open and close its door, which everyone near sees. An open door closes after 5 minutes, as in retail; after a restart, all are closed. The [Cave of Alabree](#the-cave-of-alabree) has a door too, and one in the Holtburg Dungeon is locked: see [Locks](#locks). Signs, doors, crystals and houses can be examined. They come from the world database, which is read once: changes need a restart | Undecided: other doors and signs |
| Chests | Holtburg has a [locked chest](#chests), which the key from Pathwarden Thorolf opens once. One player at a time can look into it and take things out. When they close it, it locks again, and the next key finds everything in it again. The chests in houses keep [what players put in](#houses), and so do their hooks. The Holtburg Dungeon has a locked sarcophagus without a key, whose [lock](#locks) players can pick. The Asuger Temple has a locked Storage Chest, whose key [a monster there](#the-holtburg-part-of-regicide) leaves. The Cave of Alabree has an open chest that [fills up with random treasure again](#a-chest-that-fills-up-again) (the maintainer approved that on 2026-12-29) | Keys for doors, more chests that stay unlocked, and the time that the lid takes to move |
| Vendors | An NPC can be a vendor. Using one also shows what it sells, at which prices, and what it would buy. Players can buy any amount, for pyreals from any of their packs, if it fits in their main pack and isn't too heavy: up to three times what the character can carry without slowing down. Prices are rounded up, once for all of what stacks, and for each thing that doesn't, as in the client's window: three Usts for 13.5 each cost 42. They can also sell what they carry, in whole or in part, if the vendor buys that kind of item, except for coins, packs that aren't empty and what no vendor buys. If they offer something that can't be sold, they read why, once for each such item, and the rest is sold, as in retail. The vendor pays in pyreals, rounded down, but at least 1. If the main pack has no room for the coins, or for what they buy, they read that they're too encumbered, as in retail. All of that comes from the world database, with the NPCs. The one where new characters arrive in Holtburg sells apples, bread, sacks, flour, water, baking pans, the three potions, Handy Healing Kits, four foci, Training Shortbows and their arrows, Usts, and Plain and Excellent Lockpicks, and is temporary. It sells for 1.35 times the value and pays 0.9 times, like Shopkeeper Renald the Elder, who sold the same ingredients in the retail captures. Potions and kits were for sale at healers there, and ACE's archmages sell foci. As in the captures, no vendor buys a focus.<br><br>Archmage Cindrue stands in a building in the north of Holtburg, with the place, looks, greeting and prices that she had in the captures. She sells what spells need, Lead, Iron, Copper and Silver Scarabs and Prismatic Tapers, and Holtburg Portal Gems, for 1.35 times the value: 14 pyreals for a Lead Scarab, 30 for a taper. She buys components, writings, wands, trade notes and mana stones worth up to 1,000,000 for 0.9 times, but trade notes for what they're worth, see [Trade notes](#trade-notes). She sells ten kinds of those, and three services: for 1,350, 2,700 or 4,050 pyreals, she casts a spell on the player that ends others, see [Dispels](#services-of-archmage-cindrue). Players get no item for these, so they need no room, and they can't buy more than one of each at once. In the captures, she had 90 more wares: the older components, portal gems to other towns, mana stones and charges, robes, wands, and a mortar and pestle.<br><br>Three apprentice scriveners stand in a building south of Holtburg, where they stood in the captures, with the same looks, greeting and prices: one for Item Enchantment and War Magic, one for Life Magic and one for Creature Enchantment. They sell the foci of their schools, and the scrolls of level I for the spells that players can cast here. In the captures, they had 57, 55 and 131 scrolls. The Journeyman Scrivener of Item Magic stands outside, next to them, as in the captures too, and sells the scrolls of the seven ties and recalls: those of ties to portals for 5,000 pyreals, and the others for 1,000. The Scrivener of Item Magic, who also stands there, sells those that summon portals, for 5,000 each. These two also sell levels III and IV of Aura of Blood Drinker Self. Nine more scriveners in and near that building sell levels II, III and IV of Flame Bolt, Focus Self and Imperil Other: one for each level and spell, with the focus of its school. The one with Flame Bolt II also has Aura of Blood Drinker Self II, and the one with Flame Bolt III also Flame Blast III and Flame Volley III. In the captures, they had all scrolls of their school at that level. The Scrivener of Void Magic, on the ground floor of that building, sells the Foci of Shadow and the scrolls of Nether Bolt I, Nether Streak I, Nether Arc I, Corrosion I, Corruption I, Destructive Curse I, Festering Curse I and Weakening Curse I. In the captures, this scrivener had levels I to IV of Void Magic. All fifteen sell for 50 times the value, so a scroll of level I costs 50 pyreals, one of level II 250, one of level III 1,000 and one of level IV 5,000, and buy scrolls, other writings, trade notes and all kinds of odds and ends for half of it, but trade notes for all of it. Anyone can buy a scroll, also without the school.<br><br>Shopkeeper Renald the Elder stands in a building in the south of Holtburg, with the place, looks, greeting and prices that he had in the captures. He buys most of what monsters leave: weapons, armor, clothes, food, lockpicks, containers, writings, trade notes, salvage and odds and ends worth up to 1,000,000, for 0.9 times the value, or all of it for trade notes, but no jewelry, gems, wands, components or mana stones. He sells Leather Boots, Cowls, Bucklers, apples, flour, water, baking pans, parchment, Plain and Reliable Lockpicks, and Usts, for 1.35 times. In the captures, he had 42 more wares, such as weapons, leather armor, arrows and tools.<br><br>All vendors that buy things sell them again, see [What players sold to vendors](#what-players-sold-to-vendors).<br><br>Novedion the Gem Seller stands in Holtburg, with the place, looks, greeting and prices that he had in the captures. He sells two kinds of gems that cast a spell, Armor Diamonds and Sharp Topazes, for 1.35 times the value, so 270 pyreals each, and buys gems and jewelry worth up to 25,000 for 0.9 times. In the captures, he had seven more kinds of such gems, and Benevolent Calm, an orb for the Staff of Clarity.<br><br>Jeeves in Hotel Swank sells dyes, see [Dyes for armor](#dyes-for-armor).<br><br>Ianto, the Master Tailor in Holtburg, sells Armor Tailoring Kits for Trade Notes (250,000) instead of pyreals, see [Vendors that take something else](#vendors-that-take-something-else).<br><br>Asenala, who stands next to Archmage Cindrue, sells Mud Golem Essences for 100 pyreals, see [Summoning](#summoning) | Undecided: what other vendors should sell and at which rates, buying into other packs when the main one is full, and what vendors say or do when players buy, come and go |
| Simple quests | An NPC can want an item. It takes one from a player who gives it, says a few lines to that player alone, with pauses, and gives experience. The experience is safe at once, even if the player leaves before the NPC mentions it. While an NPC talks, it takes nothing else, from anyone, as in retail. It leaves whatever it doesn't want with the player. How often someone can do that isn't limited, but quests can limit how often they get the item.<br><br>An NPC can also have a script for players who use it. Besides saying lines, scripts can show server texts and pop-ups, and give experience, items and coins. What an NPC does can depend on whether the player did a quest, and it can give them the stamp for one. A quest can have a wait, and a limit to how often someone can ever do it. Everything that the player gets is saved at once, together with the stamp. If an item doesn't fit or is too heavy, the player reads that the NPC "tries to give" it and never gets it, but the rest counts. Most likely, that's what retail did. Using an NPC that's still talking does nothing. What NPCs want and do is in the world database (`npc_emotes`), in the shape of ACE's data. A vendor can't do any of this, as the client sells what players drop on one. The quests so far are [Brogord's Axe](#brogords-axe), the [first steps in Holtburg](#first-steps-in-holtburg), and two that count kills: [Mukkirs for the Royal Guard](#mukkirs-for-the-royal-guard) and [Sludge Lords for Aun Akuarea](#sludge-lords-for-aun-akuarea). A fifth opens a portal: [the Holtburg part of Regicide](#the-holtburg-part-of-regicide). An NPC can also count what a player has, ask them with yes or no, and take several at once, as [Monty the Munificent](#twenty-notes-for-monty) does. It can ask for their level or their mastery of Summoning, and give them one, as [three statues](#masteries) do | Undecided: which other quests there should be, taking packs that aren't empty (now refused), how fast players may hand in items (now the limit for moving items: 30 at once, then 1 a second), what others see when someone reaches a level, and what else NPCs do when they get something, such as playing a sound or speaking to everyone near |
| Contracts | NPCs can give players a contract, which the client shows on its list with how far they got. That follows from their stamps, so other NPCs move it on. Players can abandon a contract, and keep the others when they log in again. Two come from Alcott and Buckminster: see [First steps in Holtburg](#first-steps-in-holtburg). Three more come from items that are used up for them: Contract for Drudge Hideout, Contract for Holtburg Redoubt and Contract for Facilty Hub, as retail spelled it. As in retail, an item is also used up if the player has its contract already, and after one the player has to wait 2 seconds for the next. The client shows that, and whoever is too early reads how long it still takes. Only the operator can hand these items out, and nobody can do their quests yet. One more counts kills, also from an item that only the operator can hand out: see [Sludge Lords for Aun Akuarea](#sludge-lords-for-aun-akuarea). Players can have 100 contracts at most, as in retail. After that, an item stays, and an NPC does everything else that it would, without the contract. What retail did then isn't known | Contracts that can be done again after a time. For what's still to come, and which others are out, see [below](#in-but-not-built-yet) |
| Spellbook, spell bars and scrolls | New characters know spells if they trained War Magic, Life Magic, Creature Enchantment or Void Magic, as in retail. There are 27 such spells, all of level I. Those of Void Magic are Destructive Curse I, Corrosion I, Corruption I and Nether Bolt I, and for those who specialized it Festering Curse I, Weakening Curse I, Nether Streak I and Nether Arc I. How many a character gets depends on its schools, and on whether it specialized them. The spells are in the spellbook and on the first spell bar. Players can arrange them on all eight bars, and choose what the spellbook shows. Both are kept across logins. Which spells there are comes from the world database. Players learn a spell by reading its scroll, which is used up, unless they know the spell already or aren't good enough. Spells of level I are for everyone. For harder ones, the skill can't be more than 50 below the spell's power, as in ACE, so recalls and Lifestone Tie take 50, ties to portals 100, and summoning them 150 at level I, 175 at level II and 200 at level III. The player reads in retail's words that it wasn't enough. The text for those who didn't train the school is ACE's. Everyone near sees them read, and the purple effect when they learn the spell. As in ACE, spells of levels VII and VIII are for everyone, though it takes a skill of 250 or 350 to cast them at all. The scrolls so far are those of the spells that players can cast. Monsters leave some of them, see [Plain items](#plain-items). Those of level I, of the seven ties and recalls and of the two spells that summon portals at level I, and those of levels II to IV are for sale at fifteen scriveners near Holtburg, see Vendors. Only the operator can give those of levels V to VIII and of Summon Portal II and III so far. All of them are temporary | All other scrolls. Undecided: how fast players may change spell bars (300 changes at once, then one a second; more than anyone did in the retail captures). Whether those who train a school later get its spells; removing spells from the spellbook; the starting spells of Item Enchantment; how many of each component to buy |
| Casting spells | Players who hold a wand can switch to magic mode and cast 98 spells: the thirteen of [Portal magic](#portal-magic), Flame Bolt and Focus Self at levels II to VIII, Imperil Other at levels II to VII and Aura of Blood Drinker Self at levels II to IV, see below, Flame Volley and Flame Blast at levels III and VI, see [Volleys and blasts](#volleys-and-blasts), Weaken Lock VI, and 51 of level I: Heal Self I, Revitalize Self I, which gives 15 to 35 stamina back, Stamina to Mana Self I, Health to Mana Self I and Stamina to Health Self I, which take half of one, but 50 points at most, and give 90% of that to the other, Harm Other I, Drain Health Other I, which gives the caster health that the target loses, the seven bolts of War Magic, which are Flame Bolt I, Frost Bolt I, Acid Stream I, Shock Wave I, Lightning Bolt I, Force Bolt I and Whirling Blade I, Flame Streak I, which costs twice the mana and flies three times as fast, Flame Arc I, which starts above the caster and falls onto the target, Nether Bolt I, Nether Streak I, Nether Arc I, Corrosion I, Corruption I, Destructive Curse I, Festering Curse I and Weakening Curse I, see [Void Magic](#void-magic), Invulnerability Self I, which adds 10 to the caster's Melee Defense for half an hour, Focus Self I and Willpower Self I, which add 10 to that attribute for as long, and so also to the skills, mana and whatever else depends on it, Armor Self I, which adds 20 to the armor of the caster's whole body, Fire Protection Self I, which takes 9% off fire damage, and Regeneration Self I, which brings health back 10% faster, all three also for half an hour, Imperil Other I, which takes 20 from the armor of a monster or another player for a minute, Fire Vulnerability Other I, which makes fire hurt them 10% more, Fester Other I, which slows down how their health comes back by 9%, Magic Yield Other I, which takes 10 from their Magic Defense, and Weakness Other I, which takes 10 from their Strength, all four for as long, Heal Other I, which gives another player 10 to 25 health back, Invulnerability Other I and Armor Other I, which do the same for another player as those for the caster, but cost less mana, Weaken Lock I and Strengthen Lock I, which change how hard a door or a chest is to pick, see [Locks](#locks), Impenetrability I and Blade Bane I, which make armor better, see [Spells on armor](#spells-on-armor), Brittlemail I, Blood Loather I and Lure Blade I, which make the shield or weapon of others worse, see [Spells that harm items](#spells-that-harm-items), six dispels, which end harmful spells, see [Dispels](#dispels), and six auras. Four of them change any weapon that the caster holds for half an hour, but not bare hands: Aura of Blood Drinker Self I adds 2 to its damage, Aura of Heart Seeker Self I adds 3% to the skill that the caster hits with, Aura of Defender Self I adds 3% to their Melee Defense in a fighting stance, also with a wand, and Aura of Swift Killer Self I takes 10 off the weapon's time, down to 0 at the least, so that they swing or reload faster. The other two change a wand for as long: Aura of Hermetic Link Self I makes what it adds to Mana Conversion 10% more, such as 5.5% instead of 5%, and Aura of Spirit Drinker Self I adds 1% to the damage of war spells of the wand's own kind, or half of that against players. As in ACE, wands without a kind of damage get nothing from it. That it's 1% is from ACE World, as the captures only have higher levels of it. Whoever examines such a weapon or wand while it's held reads the changed numbers, in the color for better ones. As in the captures, that's also so for Heart Seeker on bows, but as in ACE, it doesn't help shots. As in ACE, a protection doesn't add to what strength and endurance do against all damage: only the better one counts. Also as in ACE, a monster with less Strength does less damage with its body and hits less often, but one with a bow shoots as before. Casting a spell that lasts again starts its time over: as in the captures, the new one replaces the old one, whoever cast that, and players read that it's refreshed, even if a stronger spell is the one that works. If someone has several spells that change the same thing, all of them stay, but only the strongest works, or the newest of those that are as strong. The player reads which one that is, as in retail, and the next one works when it ends. That happens in four cases: with another level of the same spell, such as Focus Self I and II; with the spells of worn items, such as Focus Self II, see [Spells on items](#spells-on-items); with spells that the operator changed; and with the spell for the caster and the one for others, such as Armor Self I and Armor Other I, where players read that the newer one surpasses the other. Each of them has its own time. Players near enough can be helped by anyone, and nobody resists that, other than [dispels](#dispels). Only a Player Killer can help another one, and the same goes for those who are Lite. Others cast the spell, and then both read why it did nothing. So it is for monsters, which get no help. Such spells also work on the caster, as in ACE. Spells that were cast on the character are kept across logins, only run out while it's in the world, and end when it dies. Those of worn items last as long as the item is worn and has mana. The bolt flies to its target, and it's decided there whether the target resists, and how much the bolt hurts it, see [Damage rating](#damage-rating). Each kind does another kind of damage, which each monster resists more or less: how much is from ACE World. The player reads another word for each kind and for how much of the target's health it took, as in retail. What bolts, streaks and arcs look like and how fast they are is from the captures. These don't have streaks and arcs of level I of War Magic, but the higher levels throw the same objects. The character turns to the target, says the words and makes the gesture, which everyone near sees. Spells of higher levels have another gesture first, which depends on the scarab, and their effect looks stronger. Some never have that gesture, such as Focus Self, as in the client's data and the captures.<br><br>Flame Bolt, Focus Self and Imperil Other are the examples for levels II to VIII, and Aura of Blood Drinker Self for the spells on weapons, at levels II to IV, where it adds 4, 8 and 12 points of damage. At level VII, the first three are Ilservian's Flame, Inner Calm and Gossamer Flesh. At level VIII, they're Incantation of Flame Bolt, Incantation of Focus Self and Incantation of Imperil Other. Nobody can learn the last one yet, as neither the captures nor ACE World have its scroll. With each level, they cost more mana and are harder to cast, and the bolts do more damage, from 26 to 52 points at level II up to 142 to 204 at level VIII, but don't reach as far. Focus Self adds 15 points up to 45. It lasts for half an hour up to level V, and then for 45, 60 and 90 minutes. Imperil Other takes 50 armor for 90 seconds at level II, up to 225 for 4 minutes at level VII, and doesn't reach as far with each level.<br><br>After the gesture, the spell works, and the next one has to wait a moment, as long as in retail. Spells cost mana, and those who trained Mana Conversion mostly pay less, also for a spell that fizzles. They get two chances as they begin, one of them easier, and each one that works multiplies the cost by a random number: down to a quarter on average, and never below 1. How hard the two are is from GDLE, and fits the captures better than ACE's numbers. Retail told players the easier one, so that's sure, and so are the quarter for those with a lot of skill and the rounding. The harder one is fitted on 15,450 casts, and could be off by about 25 points. What counts for having enough mana is what the spell costs this time. They also need the focus of their school, a scarab and Prismatic Tapers, or the client doesn't cast them: a Lead Scarab and one taper for level I, and a Copper Scarab and three tapers for ties and recalls, as for level III, and a Silver Scarab and three tapers for level IV. Level II takes an Iron Scarab and two tapers, and levels V to VIII take four tapers and a Gold, Pyreal, Platinum or Mana Scarab. The last two break less often than the others. Only the operator can give the scarabs of levels V to VIII so far: in the captures, Holtburg's archmage didn't sell them, but some elsewhere did. Now and then, a scarab or some tapers are used up, also by a spell that fizzles: more often by hard spells, and less often the better the character is. Invulnerability Self I, Armor Self I, Heal Other I, Impenetrability I, Aura of Blood Drinker Self I, Aura of Swift Killer Self I, Aura of Spirit Drinker Self I, Lightning Bolt I, Force Bolt I, Flame Bolt I, Flame Streak I, Flame Arc I and all of Void Magic but Festering Curse I never do that, as in the client's data. The player reads which. New characters who trained a school start with a Training Wand, the focus of each, 5 scarabs and 25 tapers. In Holtburg, Archmage Cindrue sells more scarabs and tapers, and the vendor where new characters arrive the foci, except for the Foci of Shadow, which the Scrivener of Void Magic sells. The better the character is at the school, the less often a spell fizzles, and it always does without the training. Monsters and players can resist, from their Magic Defense, and die from a spell, as from a weapon. Between players, that's only for Player Killers and Player Killers Lite, see above. The target has to be within the spell's range. A spell also fizzles if the player puts the wand away meanwhile, even if they take it again, and nobody can attack while they cast. There are four wands so far: Training Wand, Staff, Hieromancer's Orb and Searing Orb. Monsters can leave plain Staffs, see [Plain items](#plain-items). Only the operator can hand out the two orbs, and a Staff with spells, such as the Staff of Frost, which also casts a spell by itself, see Wands with a spell of their own. Hieromancer's Orb makes whoever holds it 5% better at Mana Conversion. That the skill gets better by this percentage fits the captures best, and rounding is as in ACE. The Searing Orb adds 2% to the damage of acid spells of War Magic, and nothing to those of other kinds. Against players, it's only half of that, which is also what retail's last client shows. That's 2% of the spell's own damage, and not of what a critical hit adds, as in the captures. What the Searing Orb is like is from ACE World, as the captures don't have it. Examining a wand shows what it adds to Mana Conversion and Melee Defense, and to war spells if it does. As in the captures, a wand without a kind of damage also gets the bonus of Aura of Spirit Drinker Self there, though it does nothing, and the client doesn't show it. A wand that adds to Melee Defense would do that in magic mode, as other weapons do in theirs. The Staff of Frost adds 4%, see below, and the plain Staffs that monsters leave add 0 to 5%. The other three wands do that only with Aura of Defender Self. What each spell does is in the world database | All other spells, which the server says that it doesn't have. Bolts go through walls and whatever else is in their way, as there's no physics, and do nothing if the caster died or left meanwhile. Also left out: the other six streaks and arcs of War Magic, as they only differ in the kind of damage; all volleys and blasts but the four above, and rings, walls and other spells that throw several bolts; spells on the other attributes and skills; protection from and vulnerability to the other kinds of damage, and how fast stamina and mana come back, as they work the same; showing in green or red which attributes a spell changed when examining a player; casting without a focus, which takes other components; levels II to VIII of all other spells, as they work the same; the other spells for other players, such as Focus Other and Revitalize Other, as they work the same; the other spells that change vitals, such as Mana to Health Self and Drain Mana Other; the spells on items that don't work yet, see [Spells on items](#spells-on-items). The six other orbs like the Searing Orb, for the other kinds of damage. With the skills that items need, see [below](#in-but-not-built-yet): most other wands that add to the damage of war spells. Of the 8,540 in the captures that did so without such a spell, 8,528 need a skill or a level. The other 12 are rare ones with 22% and Ice Wand with 50%, which also have spells and other effects that don't work yet. A good first one that needs a skill is Seasoned Explorer Baton (45958), which 38 examinations show. It adds 8% to Mana Conversion, 8% to Melee Defense and 10% to the slashing damage of war spells, and needs a War Magic of 290 without spells. In ACE World, it's from Dai Ya the Scholar |
| Bows | This is about crossbows and atlatls too, which work the same with arrows of their own: quarrels and darts. An atlatl is held in the right hand, the others in the left. Each has its stance, motions and times, and all but the atlatl a sound. Players can hold a bow in the left hand and wear a stack of arrows, which nobody sees at peace. With both, they can switch to missile mode: they raise the bow and take an arrow into the right hand, which everyone near sees. Quickness makes that faster. Without arrows, they read that they're out of ammunition and stay at peace. The arrow goes away when they stop, eat, or put the bow or the arrows away. They shoot at a monster or player up to 51.7 m away, and go on until they stop, as in melee. A longer accuracy bar takes longer, and is better: with a full one, the skill counts 1.6 times, and with an empty one 0.6 times. The character turns to the target first if it has to, aims as high as the arrow has to fly, which takes longer the higher it is, except with an atlatl, and shoots, and everyone near sees all that and the arrow on its way. The next arrow is on the bow a moment later. When an arrow gets there, the server decides whether it hits, from Missile Weapons against Missile Defense, and how much damage it does, from the arrow, the bow, Coordination, or Strength with an atlatl, and the target's armor and resistance to piercing. Each shot takes one arrow from the stack, and 2 stamina or less with a high Endurance, whatever the accuracy. After the last arrow, the player reads that they're out of ammunition, and stands at peace. Between players, the rules of Player Killer Lite are the same as in melee. That the attribute depends on the weapon, and how much it does, is from ACE and not checked in captures. New characters who trained Missile Weapons start with a weapon and 250 arrows for it: Aluvian, Sho and Empyrean with a Training Shortbow, Viamontian, Umbraen, Gearknight and Penumbraen with a Light Training Crossbow, and Gharu'ndim, Tumerok, Lugian and Undead with a Training Atlatl. The captures show the same for 75 characters, but none who was Umbraen or Penumbraen: theirs is from ACE. The vendor where new characters arrive sells the shortbow and its arrows | Buying quarrels and darts, which no vendor here sells; other bows, crossbows, atlatls and arrows; wearing only a part of a stack. Arrows always get to their target, through walls too, and nobody can dodge them, as there's no physics. They're gone then, also if they miss: in retail, some could be picked up again. Shots at high and low targets go to the same place as others. Archers don't aim ahead of targets that move, which retail had an option for |
| Weapons for two hands | Players can hold a Training Spadone in both hands, which leaves none for a shield. They fight with it as with other weapons, see Fighting monsters in melee, but in a stance of their own, and with Two Handed Combat, which works untrained too. Every swing strikes twice: a slash with half of the power bar or more, and a backhand with less. Each strike also reaches up to one other target, and hits or misses it by itself, also if the target is defeated already. That's the nearest one within 2 m in front of the player. It can be a player, if the rules for killers allow that. The two strikes, one more target at most, the limit of the power bar and the commands are as in the captures, and the times are the client's own. Which target it is comes from ACE. New characters who trained Two Handed Combat start with a Training Spadone, whatever their heritage, as in ACE | Other weapons for two hands, such as spears, which thrust and hit only one target |
| One weapon in each hand | Players can hold any weapon for one hand in the left hand too, in the slot for shields, such as a second Dagger. It doesn't go together with a shield, or with anything in the right hand but another weapon for one hand. They fight as with one weapon, see Fighting monsters in melee, but in a stance of their own, and the hands take turns, the right one first. That goes on after another click. Each hand does what its own weapon does, but both are as fast as the one in the right hand. Weapons that can thrust and slash, also those that strike twice, thrust with a third of the power bar and slash with 42% or more. Those for the fists punch with either hand. The power bar fills in 0.8 of the usual time. All that is as in the captures, and the times are the client's own. Players who put one weapon away go on with the other, and with only the left one, they stay in the same stance. That the left hand uses the lower of Dual Wield and the skill of its weapon is only from ACE, and so is that it works without training, and that an empty right hand punches | The exact limit of the power bar between thrusts and slashes: between 33% and 42%, the captures only have one swing, a thrust with 41% |
| Thrown weapons | Players can hold a stack of Throwing Daggers in the right hand, with or without a shield in the other, which everyone near sees. They switch to missile mode with it and throw them like darts with an atlatl, see Bows, and it's the same calculation, also with Strength. They reach 40.8 m. Each throw uses up one of the stack. It's gone from the hand then, and back once the player has taken the next one. After the last one, the player reads that they're out of ammunition, and stands at peace. Daggers turn over in the air, twice a second. Only the operator can hand them out: in the captures, many smiths sold them, such as Sedor Wystan, but none of the shopkeepers that we have. That Strength counts, and how much, is from ACE and not checked in captures, and so is how fast they fly: in retail, that depended on who threw them, and it isn't known how | Other things to throw, such as phials that cast a spell; wielding only a part of a stack; picking up again what missed |
| Basic crafting | Players can use one item that they carry on another, and make something else if there's a recipe: Flour on Water makes Dough, a Baking Pan on Dough makes Bread and stays, and Dough on an Apple makes an Apple Pie. As in retail, it only works that way around, each result is a new stack. The character claps first, which others see too, and the result comes when that's over, after a second. Until then, using another item on something is refused. Whoever drops, gives away or offers the items while clapping, or leaves, makes nothing and keeps everything. Whatever is used up and made changes completely or not at all. The result has to fit in the main pack, or nothing is used up, and not be too heavy: up to three times what the character can carry without slowing down. Items that the player wears or holds work too, as in ACE, and come off if they're used up. Offered items can't be used. Apart from the clap, there's no limit on how often players craft, and there won't be measures against making money with it. Recipes are in the world database, which is read once: changes need a restart. Recipes can need a skill, which has to be trained, and fail: the better the character is at it, the less often. These three need Cooking, with difficulties of 1, 5 and 20. Failing uses up the same items, so the pan stays. Players who turn on the option to see the chance of success first get a dialog after the clap, and can still say no. Until they answer, they can't use another item on something. Then everything is checked again. If they don't answer within 30 seconds, the dialog closes, they read "You waited too long to answer the question!", and it goes on as after a no: nothing is used up. That's the maintainer's decision of 2026-12-31, for tinkering and dyes too: 30 seconds is ACE's limit, and no capture shows retail's, as players answered all 609 of these questions, after 7.54 seconds at most | Left out: data for more recipes, as those are temporary; recipes that make something when they fail, or only use things up sometimes. Undecided: whether anything interrupts the clap (now nothing, as in ACE; retail did so a few times, mostly right after a portal) |
| Salvaging | Players with an Ust can take items of steel or pine apart, in the client's window for that. All of the items, which have to be of the same material, become one bag of salvage, which is named after how many units it has, up to 100. The better the workmanship of an item and the player's Salvaging skill, the more units it gives. If their best tinkering skill gives at least as many, that one counts, but it never gives more than the workmanship. Salvaging alone decides how much the bag is worth, up to 75,000. As in retail, that's 2.5 times less than in ACE. Players can also combine bags, or add items to one: units, values and items are added up, and what's over 100 units is lost, as in retail. ACE fills another bag if it comes from items. No capture shows items alone that give more than 100 units, so it's inferred that the rest is lost then too. Examining a bag shows its value and workmanship, the average of all items in it. Whatever can't be salvaged stays, and the client says so: items without a material or of another one, and those that the player wears or offers in a trade. All of it changes at once or not at all, and needs room in the main pack. Things of steel or pine only come from random treasure, and [rarely](#plain-items). Two vendors in Holtburg sell Usts. The operator can hand out such things and full bags with `give-item`, see the [worker's README](../../crates/gromnie-server-worker/README.md) | Left out: other materials, and augmentations for more units. For what bags are for, see Tinkering. |
| Tinkering | Using a full bag of steel on armor with workmanship makes it 20 stronger. A full bag of pine takes a quarter off the value of any item with workmanship. A full bag of granite makes the lowest damage of a melee weapon with workmanship higher, by taking a fifth off its damage variance: a War Axe that did 1.1 to 16 damage does 4.1 to 16 then. Each can also fail, which destroys the item. The bag is gone either way. The character claps first, and players who turned that on see the chance and can still say no. It takes a trained skill: Armor Tinkering for steel, Item Tinkering for pine, and Weapon Tinkering for granite. The chance is better with a good skill and a bag of high workmanship, and worse for an item with high workmanship or one that was tinkered before. The formula is ACE's, which players worked out, but with the same difficulty for every material, as in the captures. An item can be tinkered 10 times. Worn armor works too, but nothing that's offered in a trade. The client moves the item to the first slot of its pack, but after logging in again, it's back in its old place, as in retail. Everyone near reads how it went, as in retail. Examining the item shows how often it was tinkered, and by whom the last time | Left out: foolproof bags. Only steel, pine, granite and fire opal work so far. Nothing here is made of granite: players only get it from [Pathwarden Thorolf](#first-steps-in-holtburg), who gives a full bag for his helm. That granite isn't for bows and crossbows is from ACE, as nobody tried it in the captures. Fire opal is the one imbue, see [Crippling Blow](#crippling-blow). **Later:** the other materials for weapons, the rest of Magic Item Tinkering, and other imbues. They need materials that random loot hardly ever leaves, or never (see the [roadmap](roadmap.md#loot)) |
| Food and drink | Players can eat and drink what they carry, and get some health, stamina or mana back: 4 stamina from an Apple or Water, 6 from Bread, 9 from an Apple Pie or a Viamont Toast, 100 health from an Acidic Infusion, and 25 health, stamina or mana from a Potion of Healing, Stamina Potion or Mana Potion. The character eats first, which others near see and then hear, and after 0.76 seconds the item is used up. As in retail, that also happens if there's nothing to restore, and drinks have the same motion as food. Someone who's ready to fight lowers their hands first and raises them again after it, and stops attacking. Until it's all over, players can't eat, drink or use an item on another. Whoever drops or gives away the food in the meantime, offers it in a trade, or leaves, gets nothing and keeps it. The item and what it restores change together or not at all. What each item restores is in the world database | Left out: food that casts spells or takes something instead, and cooldowns |
| Gems that cast a spell | Using Blackmoor's Favor casts a spell on the character, which makes its natural armor 50 better for 24 hours, on top of other spells for armor. All [new characters](#new-characters) but Olthoi have one. As in retail, the character doesn't move or say anything, it takes no mana and no skill, and it works in any stance. Others near only see the effect. The gem isn't used up, but can't be used again for 30 seconds, and the player reads how many are left. The client shows that on the icon. Items can share such a cooldown, which is stored, only goes on while the character is in the world, and doesn't end when it dies. Someone who's busy, such as with eating, gets no spell, but the cooldown starts anyway, as in the captures and in ACE. <br><br>Two other gems are used up, and have no cooldown. For half an hour, an Armor Diamond makes the natural armor 75 better, and a Sharp Topaz takes a third off the slashing damage that the character takes. These don't add to spells of the same kind, such as Armor Self: the strongest one counts. The gem and the character change together or not at all. Someone who's busy keeps the gem. Novedion sells both, see Vendors. What their spells do is from the client's data. Their spellcraft and mana, which only show when a player examines them, are from ACE, as nobody did in the captures.<br><br>Gem of Stillness is used up too, and ends all harmful spells on the character, see [Dispels](#dispels).<br><br>A Holtburg Portal Gem opens a gateway 5 meters ahead, which leads to Holtburg for a minute, for everyone, like those of [Portal magic](#portal-magic). It needs no tie to a portal. The character stops walking, also to something that it was on its way to or about to attack (that's from ACE, and the captures don't show it), one gem of the stack is used up, and the next one works after 15 seconds. Someone who uses the gem while running can come to a halt in or past the gateway. In retail too, it was measured from where the server had the character, not from where they stopped. Someone who's busy keeps the gem, but the cooldown starts. As in ACE, it also works right after a fight with another player, unlike the spells; the captures don't show that. Archmage Cindrue sells it in Holtburg for 675 pyreals, as in retail.<br><br>Olthoi can't use any of these gems, and read that. All of them also work in the middle of a jump. The captures show that once, for a gem that opens a portal: the gateway was on the ground, ahead of where the jump began. Which spell a gem casts, its cooldown, whether it's used up, and which portal it opens are in the world database | Other gems that open portals, such as to the Town Network. Left out: Asheron's Benediction, which makes the character's maximum health 10% higher, as no spell here can do that yet |
| Wands with a spell of their own | Some wands cast a spell on what the player uses them on. One that's always the same is the Staff of Frost, which is only called Staff, and casts Frost Bolt I. Only the operator can hand it out, as with the scrolls of the highest levels. Its spells and mana belong to the single item, so other Staffs have none or their own. Monsters leave both kinds: see [Plain items](#plain-items) and [Magic items](#magic-items). The rest of this row is about the Staff of Frost, but the others work the same way, with their own numbers. It takes no components, no words, no skill in magic and none of the character's mana, and it never fizzles. The player has to hold it in magic mode, and needs an Arcane Lore of 103. The character turns to the target and makes the staff's own gesture, 1.8 seconds later the bolt flies, and 2.27 seconds after that the next spell can begin. That's how long the gesture is in the client's data; the only captured cast with such a staff took 1.82 and 2.34 seconds. <br><br>The mana comes from the staff: two and a half times what the spell takes from others, rounded down, so 12 of its 521 points. That's ACE's rule. Only three captured casts show it, two of Lightning Bolt I and one of Frost Bolt III, and they fit. As in the captures, Mana Conversion makes that cheaper. A mana charge fills the staff up again. If it has too little mana, or the player too little Arcane Lore, they read that, as in the captures. How far the spell goes and how hard it is to resist depend on the staff's spellcraft of 103, not on the player's skill, which is from ACE, as is the text for someone who doesn't hold the staff. How much damage it does is in [Damage rating](#damage-rating). If they put it away before the spell works, that fizzles, and the mana is lost.<br><br>The staff also adds 4% to Melee Defense in magic mode and 1% to Mana Conversion.<br><br>Examining it shows this spell first, and then three for whoever holds it: Aura of Hermetic Link Self III, Creature Enchantment Mastery Self II and Aura of Spirit Drinker Self II. The server doesn't have these three yet, so they do nothing, but use the staff's mana, a point every 40 seconds. Which spell a wand casts is a value of the single item or of its class, and the gesture is in the world database. All about the staff is from the captures | Other wands with such spells, most of which have another gesture. Monsters that leave the Staff of Frost: in retail, it was a Mud Golem Sludge Lord. The three spells that it has for whoever holds it |
| Healing kits | Players who trained Healing can use a healing kit that they carry on themselves, and on other players. If one is too far away, the character walks right up to them first. Healing takes 1.5 seconds on oneself and 2.08 on others, or 2.36 and 3.09 for someone who's ready to fight, whose hands stay up, but who stops attacking. It works more often with a higher skill, and less often the more health is missing, or in a fighting stance. The amount depends on the skill, on whether it's specialized, on the kit and on chance, and about every fifth heal is an expert one, which gives 6.5% more. Each 5 points cost one of stamina, and someone with less stamina heals less. Each try takes one of the kit's uses, and after the last one the kit is gone. The uses that are left stay with a kit, whoever has it, and it's worth less the fewer it has. As in ACE, only player killers have to stay near where they started, and whoever isn't one can't heal one. Whoever drops the kit in the meantime, offers it in a trade, or leaves, keeps it as it was. The kit and the vitals of whoever uses it change together or not at all. There are three so far: the Handy Healing Kit with 20 uses, which the vendor where new characters arrive sells, as retail's healers did, the Adept Healing Kit with 25, which some [corpses of monsters](#random-treasure) have, and the Olthoi Fibrous Healing Tissue with 100, which Olthoi [start with](#new-characters). What a kit does is in the world database | Left out: kits for stamina and mana |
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

- Flinrala's clothes. To someone who uses her, she only says the first of the four
  lines that she had, and doesn't give them a Facility Hub Portal Gem.
- Worcer, whose own quest led players to the cave.
- Three of the cave's four chests. The other one is there, see
  [A chest that fills up again](#a-chest-that-fills-up-again).
- The axe's inscription by its maker.
- What other quests need: a limit to how often someone can ever take an item, stamps
  from anything else than taking an item, killing a monster or an NPC, such as doors. NPCs also did more than their scripts can do so far: see `crates/gromnie-server-core/src/npc_emotes.rs`.

### Random treasure

In scope since 2026-12-29, for tier 1 only. So far, that's the mundane part of it, pyreals, food,
potions, healing kits, lockpicks, peas and mana stones, the first of the [plain items](#plain-items),
which come out different each time, and the first of the [magic items](#magic-items), which also have spells.

Each monster has a treasure type, a number that many share. The server first rolls how many things
there are, then of which kind each is, and then which one of that kind:

| Type | Monsters | How many | Kinds |
| --- | --- | --- | --- |
| 453 | Drudge Skulker, Small Shadow Child, Small Fledgling Mukkir | None or one, half each | Pyreals, food and potions, peas and mana stones 17% each, healing kits and lockpicks 16% each |
| 459 | Blood Shreth, Hunter Shreth, Tan Rat | The same | The same |
| 465 | Mud Golem, Mud Golem Sludge Lord | One or two, half each | Pyreals 34%, peas and mana stones 33% each |

The chickens have none. The [chest in the Cave of Alabree](#a-chest-that-fills-up-again) has type 459 too. Of each kind, there's one of these:

- **Pyreals:** 5 to 50, each number as likely. Two of these are two stacks.
- **Healing kits:** three of four are Handy, the others Adept, with 25 uses and 75 for the skill.
- **Lockpicks:** three of four are Plain, the others Reliable, with 35 uses. As in ACE World, a Reliable
  one adds as little to the skill as a Plain one.
- **Mana stones:** three of four are Minor, the others Lesser. See [what they do](#mana-stones).
- **Peas:** always a Lead Pea.
- **Food and potions:** 16% Stamina Potion, 8% each for Potion of Healing and Mana Potion, and 1% each
  for Apple, Bread and Chicken. The other 65% are the ten that are missing, see below.

The captures decide, and all of this fits them: 4,514 corpses of the first two types and 580 of the last.
Where the round numbers of retail's old treasure table fit too, it's those. Three monsters have
another type than in ACE World, see [`ace-differences.md`](ace-differences.md).
The Tan Rat's is ACE World's and isn't confirmed, as only one of its corpses was opened in the captures.

It's in the world database: `treasure` in `monster_definitions`, `treasure_types`,
`treasure_chances` and `treasure_items`, and `treasure_details`, `treasure_weapons` and `treasure_colors` for
what plain and magic items are like, with the spells of the magic ones in `treasure_spells`. The server reads them once, so changes need a restart. A
monster whose type doesn't exist, or whose chances don't add up to 1, is left out, which the log says.

What's still missing:

- **Ten items** that the server doesn't have yet. When the roll lands on one, there's nothing instead, so
  that everything else is as likely as in retail. They only need a definition: Health Draught and
  Mana Draught (25% of food and potions each), Stamina Tincture (8%), and Cabbage, Cheese, Fish, Grapes,
  Egg, Brimstone-cap Mushroom and Side of Beef (1% each). So about 5 or 6 of 100 corpses with types 453
  and 459 have nothing although they'd have one of these in retail.
- **Coalesced Mana,** which was in 58 of the 4,514 corpses and in none of the 580. ACE has it in 2 of 100.
  No source says what it did.
- **What peas are for.** Players can't split a pea. Using one by itself does nothing, and there's no text, as no
  capture shows what retail did. Archmage Cindrue buys peas and mana stones, and Shopkeeper Renald the Elder lockpicks.
- Most plain and magic items, and higher tiers.

#### Plain items

Every monster with type 453 or 459 leaves exactly one of these, and those with type 465 none, as in the
captures. First comes its kind, and then its class, such as a Chainmail Girth:

| Type | Weapon | Armor | Scroll | Pet device | Clothing | Jewelry | Gem | Tableware |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 453 | 20% | 20% | 20% | 20% | 5% | 5% | 5% | 5% |
| 459 | 12.5% | 12.5% | 12.5% | 12.5% | 12.5% | 12.5% | 12.5% | 12.5% |

Retail had hundreds of classes, and the server only has a few. Each of those is as likely as it was in
retail among all classes of its kind. When the roll lands on another one, there's nothing. So far, there are:

| Class | In the captures | Corpses with type 453 that have one |
| --- | --- | --- |
| Studded Leather Girth | 84 of 2,875 pieces of armor | 1 in 170 |
| Chainmail Leggings | 81 of 2,875 pieces of armor | 1 in 180 |
| Chainmail Girth | 78 of 2,875 pieces of armor | 1 in 180 |
| Steel Toed Boots | 77 of 2,875 pieces of armor | 1 in 190 |
| Chainmail Breastplate | 70 of 2,875 pieces of armor | 1 in 210 |
| Light Crossbow | 114 of 2,849 weapons | 1 in 125 |
| Staff | 55 of 2,849 weapons | 1 in 260 |
| Spine Glaive | 25 of 2,849 weapons | 1 in 570 |
| War Axe | 23 of 2,849 weapons | 1 in 620 |
| Cloth Gloves | 103 of 1,124 clothes | 1 in 220 |
| Shoes | 54 of 1,124 clothes | 1 in 420 |
| Doublet | 51 of 1,124 clothes | 1 in 440 |

Together, that's an item in about 5 of 100 corpses, with type 459 too, and scrolls come on top. The Spine Glaive and the War Axe were rare,
so their numbers are rough: by chance alone, the real ones can easily be a fifth higher or lower.

**Scrolls** aren't different each time. In retail, they were of level I (25%), II (50%) or III (25%), and had one of 256 spells, or of 270 at level III, each as likely.
That's ACE's list, and the captures fit: 1,677 scrolls had 262 spells, and 27, 49 and 24% were of these levels. The
server has 51 of the scrolls of level I, four of II and six of III, and they also come as magic items, so 1 in 46 corpses with type 453 has one, 1 in 48 with type 459 and 1 in 113 with type 465. They're
worth 1, 5 and 20 pyreals, as in the captures. Shopkeeper Renald the Elder, Archmage Cindrue
and the scriveners buy them.

Each of the others has its own:

- **Workmanship:** 1 to 5, with 5, 15, 30, 30 and 20%. These are ACE's numbers, which the captures fit.
- **Material:** for chainmail, that's bronze or copper with 26% each, silver 22%, brass 15%, iron 6%, steel 4% or
  gold 1%. These are ACE World's numbers, which the captures fit too. Weapons are of one of these metals in 29%
  of cases, with the same shares, and otherwise of pine (62% of those), oak (33%) or mahogany (5%).
  A Staff is always of metal.
  Leather armor and Shoes are of leather, and 5% of gromnie hide. Gloves are of linen or wool with 37.5% each, or else
  of leather, rarely of gromnie hide, and a Doublet is of linen or wool. All of that is ACE World's, too.
- **Color:** it depends on the material, so most copper has another one than most steel. The shares are those
  of 803 captured pieces of metal armor. For gold, which is rare, they're ACE World's. Each color can be in
  any shade. If the operator didn't import the [looks](#looks) when the server read the treasure, items
  keep the usual color of their class. The shares for leather armor are those of 1,791 captured pieces, and
  those for clothes ACE World's, which the captures fit. A weapon always has the color of its material.
- **Armor level:** 115 to 195 for armor on the body, as in ACE and in the captures. It's 120 to 190 in steps of
  ten, with 5, 15, 15, 15, 15, 20, 10 and 5%, and then up to 5 more or less. For hands and feet, also for Gloves and Shoes, it's 30 more. A Doublet
  has none.
- **Damage and bonuses of weapons:** as in ACE for tier 1, and all captured ones have numbers that this can give.
  A Spine Glaive does up to 11 to 25 damage, and a War Axe 13 to 26. How much less a hit can do also varies. Either raises the skill
  that someone attacks with by 0 to 5%. A crossbow has a damage modifier of 1.8 to 2.4 instead. Melee Defense
  is raised by 0 to 5% with a crossbow, 0 to 3% with an axe and 0 or 1% with a glaive.
- **Bonuses of a Staff:** as in ACE for tier 1, which the 48 examined in the captures fit. Melee Defense is raised by 0 to 5%, and
  Mana Conversion by 0, 1 or 2%, with 30, 40 and 30%. It has no spells.
- **Speed of weapons:** half have the usual one of their class, and the others are 2.5 to 7.5% faster. This is our own
  fit to 134 captured ones.
- **Burden:** half of them weigh what's usual, and the others 5 to 15% less, as in the captures. A Doublet and a Staff always
  have the usual burden.
- **Value:** no source says how retail did it, so **this is our own fit** to the captures: a number for the class
  times 0.7 to 1.25, and that times 0.8 to 1.2. For armor on the body, the number is 2,482 times the size that
  ACE World has for the class, so 3,723 for a girth, 4,964 for leggings and 6,205 for a breastplate. That holds 427 of the 439 captured pieces without
  spells. Of the others, 7 were worth less and 5 more. The material, workmanship and armor level didn't matter.
  For hands and feet, it's 4,724 times the size, so 9,448 for the boots, which holds 158 of 161 pieces. Gloves
  and Shoes have no size, so theirs is 2,950, fitted to 34 captured ones without spells, and holds all of those.
  For weapons, they do matter. There, it's ACE's formula with two numbers of our own, which holds 54 of the 58 captured
  weapons of these four classes without spells: 31 of 32 crossbows, 11 of 12 Staffs, 5 of 6 axes and 7 of 8 glaives. The usual value of a
  Spine Glaive is our fit too, to only those eight. For other weapons, the formula is worse: with ACE World's usual
  values, it holds 362 of 449, so look at each class before adding it. Clothes without an armor level have the same formula
  with another constant. It holds all 12 captured Doublets, and 112 of 137 such clothes in general.

Shopkeeper Renald the Elder in Holtburg buys armor, weapons and clothes, but no Staffs: Archmage Cindrue
buys those. Players can also salvage what's of steel or pine, but not yet
the other materials.
An item of steel comes only about once in 1,000 corpses, and one of pine once in 80, and a bag needs dozens. Until 2026-12-31, every
Drudge Skulker also left the same girth of steel and axe of pine. The maintainer had these removed, as retail had no such thing. For
trying Salvaging and Tinkering, the operator can hand out what's needed with `give-item`: the
[worker's README](../../crates/gromnie-server-worker/README.md) has the commands.

#### Magic items

These come on top of the plain ones: one or two with types 453 and 459, half each, and one with type 465, as in the
captures. The kinds are ACE's:

| Type | Weapon | Armor | Scroll | Clothing | Jewelry | Gem | Tableware | Cloak | Spirit |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 453 | 30% | 30% | 10% | 10% | 10% | 5% | 3.5% | 1% | 0.5% |
| 459, 465 | 15% | 15% | 14% | 14% | 14% | 14% | 12.5% | 1% | 0.5% |

The classes are as likely as among plain items, and everything that makes a plain one different does the same here.
So far, five of them can have spells. A roll for another class leaves nothing:

| Class | Type 453 | Type 459 | Type 465 |
| --- | --- | --- | --- |
| Light Crossbow | 1 in 93 | 1 in 190 | 1 in 280 |
| Chainmail Girth | 1 in 340 | 1 in 690 | 1 in 1,000 |
| War Axe | 1 in 570 | 1 in 1,100 | 1 in 1,700 |
| Doublet | 1 in 1,700 | 1 in 1,200 | 1 in 1,800 |
| Staff | 1 in 2,700 | 1 in 5,500 | 1 in 8,200 |

- **Spells:** each is of level I (25%), II (50%) or III (25%). Which ones an item has depends on its class. These are ACE's
  chances, which the captures fit: 1,586 weapons, 1,621 pieces of armor, 386 shirts and pants, and 122 wands. What they do is in
  [Spells on items](#spells-on-items).
  - **Crossbow and axe:** always Blood Drinker, 30% also have Swift Killer and 25% Defender, and 25% of axes Heart Seeker.
  - **Girth:** always Impenetrability, and 15% each of the seven banes.
  - **Doublet:** Armor Self (30%) or one of the seven protections (10% each). One in ten rolls for a second one.
  - **Staff:** it casts one of the seven bolts of War Magic on what its holder uses it on, about as often each, see Wands with a spell of their own
    [above](#in). It always has Hermetic Link, 25% Spirit Drinker, 25% Defender, and 60% something for the holder, such as
    Willpower Self or Focus Self.
- **Spells that the server lacks:** at level I, it has all of these for weapons and girths but six of the seven banes. For a Doublet, it only has Armor Self
  and Fire Protection. For a Staff, only six of the nine for its holder are missing: it has Willpower Self, Focus Self and Mana Conversion Mastery Self. At levels II and III, it has Blood Drinker, Flame Bolt and Focus Self, and at level II also Impenetrability, Willpower Self, Acid Stream and Shock Wave. In retail, 5% of
  magic items also had a cantrip, which the server has none of. If an item would have one of these, there's nothing instead, so that the others
  are as likely as in retail. That leaves 60 of 100 crossbows, 49 axes, 24 girths, 9 Doublets and 4 Staffs. Each new spell makes them more common.
- **Spellcraft:** 90 to 110% of the power of its strongest spell, so 1 or 2 at level I, 46 to 55 at level II and 91 to 110 at
  level III. A Staff has at least 23 to 28, as Hermetic Link I has a power of 25 instead of 1. Two captured wands
  with only spells of level I had 24 and 27.
- **What it needs:** a weapon needs Missile Weapons or Heavy Weapons of 20 more than its spellcraft. 55% of girths need as much Melee Defense, or 70% of that
  in Missile Defense, half each. Doublets and Staffs need no such skill. All of them need Arcane Lore of the spellcraft, less half of what they need of the other skill.
  So for a weapon at level III, that's up to 130 and 45. With two spells, a Doublet needs a bit more, 2 to 8 for each level of the lower one. In a third of all items (32%), only three quarters of the spellcraft count for Arcane Lore. That's from the captures,
  and nobody knows why: see [`ace-differences.md`](ace-differences.md).
- **Mana:** 6 to 15 times what its costliest spell takes, and more with a better workmanship, so a weapon has 60 to 217 at level I and
  180 to 651 at level III. The bolt of a Staff counts five times. It's full at first. A weapon or girth loses a point every 120, 60 or 40 seconds, for level I to III of that spell. Spells such as Armor Self take a bit more, and so
  a point every 80, 40 or 30 seconds. For a Staff, its bolt doesn't count there.
- **Text:** "Light Crossbow of Blood Drinker", "Doublet of Fire Protection". If it has more than one spell, it's the first one in retail's order, which depends on their numbers.
  For a Staff, it's the bolt: "Staff of Flame". A girth is only a "Chainmail Girth".
- **Value:** as for a plain one, and 2 more for each point of mana and 10 for each level of its spells. That's ACE's formula on top of
  our own fit.

Spellcraft, mana, skill and Arcane Lore are ACE's formulas. All of 5,702 captured magic items of tier 1 fit them, but for the
third with less Arcane Lore, and three whose Arcane Lore fits neither rule.

### The Cave of Alabree

17 Blood Shreths and a Hunter Shreth live in the cave, where retail had them, with the same
looks, levels and health. Killing one gives 1,000 or 2,000 experience, as in the captures. How well
they fight is from ACE World. They [come back](#when-monsters-come-back) after two minutes:
in the captures, most took from one and a half to two and a half.

The server doesn't know where walls are. So each of them has a rectangle of flat, open
floor around its home, worked out from the client's data: most of a hall, a room, or a piece
of a corridor. That can lie in several rooms.

- It runs after players who are on its floor, if it notices them, and clients are told which
  room it's in on the way.
- It leaves players alone who aren't on it, such as behind a wall or on another floor,
  even if they're close. If they attack it, it strikes back at them while they're within
  4 m, also through a wall, but doesn't come after them. So players can shoot at it from
  outside, and it does nothing about that, and forgets them.
- Pillars and barrels that stand on a floor don't count: the server has monsters go straight
  through them, but clients work out by themselves how something moves past an obstacle.
- Whoever leaves its floor gets away, and it goes home. In retail, shreths ran after players
  from room to room, up to 71 m from their home.

A bit less than half of their corpses have a mundane thing such as pyreals or a mana stone, see
[Random treasure](#random-treasure), and a few have seeds. In the captures, nearly all had two items
or more, as there were also weapons, armor and the like.

The Armory Door is in front of the axe, with one of the Blood Shreths behind it. Players open
it by using it, as in retail, where nobody needed a key. It closes after 5 minutes, like all
other doors. The client doesn't let anyone through while it's closed. The server doesn't
check that, as it doesn't know about walls either.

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

Thorolf also takes back armor from the chest, as in retail: a full bag of granite for the helm,
and one of steel each for the gauntlets and the sollerets. These are for [tinkering](#in), and
players can give them to others. He does that for every piece, whatever they did before. As a
token is only worth one key, that's one bag of granite and two of steel for each character. If a
bag doesn't fit, it's lost, as with all that NPCs give. The bags and what he says about the helm
and the gauntlets are from the captures. What he says about the sollerets, that they're for steel,
and that he does it every time is from ACE World.

What's still missing:

- Thorolf taking back the other armor and the robe, for the key to another chest. That's left out.
- The Pathwardens of the other towns, with their chests.
- Which other items new characters had in retail.
- A new token for characters from before there were any.
- The NPCs' clothes.

### When monsters come back

The time counts from when the corpse appears, and is always the same for a monster. ACE World has a
delay for each place, and an interval at which ACE looks whether it's over.

| Monster | Here | ACE World: delay, look every | So in ACE | Retail, from captures |
| --- | --- | --- | --- | --- |
| Hollow Minion in the house of the Reformed Bandit | 30 seconds | 30 s, 30 s | 30 to 60 s | **Exact:** 30.0 to 30.2 s in five captures, for the first of the three there to die |
| Blood Shreth and Hunter Shreth in the Cave of Alabree | 2 minutes | 90 s, 60 s | 90 to 150 s | Most took from one and a half to two and a half minutes |
| The Chicken | 3 minutes | 180 s, 60 s | 180 to 240 s | **Exact:** 180.0 and 180.1 s |
| Hollow Minion in the Asuger Temple | 3 minutes | 180 s, 60 s | 180 to 240 s | Not this one. Others in the temple took from 180.0 s to 4 minutes |
| Chicken | 4 minutes | 210 s, 60 s | 210 to 270 s | At most 322.6 s, once. A Black Rabbit, which has the same delay, took 240.0 s |
| Drudge Skulker | 5 minutes | 300 s, 60 s | 300 to 360 s | Nothing for this place |
| Tan Rat | 5 minutes | The skulker's: ACE World has no Tan Rat there | 300 to 360 s | Nothing for this place |
| Mud Golem | 5 minutes | 10 s, 300 s | 10 to 310 s | More than about 160 s, once |
| Small Fledgling Mukkir | 10 minutes | 800 s, 60 s | 800 to 860 s | **Exact:** 600.1 s for the first of the two to die, once |
| Small Shadow Child | 20 minutes | 1,200 s, 60 s | 1,200 to 1,260 s | Nothing |
| Mud Golem Sludge Lord | 30 minutes | 1,800 s, 600 s | 1,800 to 2,400 s | Nothing |

**When the looks begin:** in ACE, they go on all the time, so it's chance how long a monster waits for the next
one after its delay. In retail, they began when the first monster of a group died: in the house, all 24 minions
that came back did so within 0.2 seconds of a multiple of 30 seconds after that. So one that died while the rest of
its group was there came back after its delay, rounded up to whole looks. Our monsters are on their own, so
we use that for the times from ACE World too:

- **The delay itself:** the skulker, the rat, the Small Shadow Child, the Sludge Lord and the minion in the temple. Their
  delays are whole looks already.
- **Rounded up to a look:** the Chicken from 210 to 240 seconds, and the monsters in the cave from 90 to 120.
- **The interval:** the Mud Golem. Its 5 minutes are our reading of ACE World, not captured: the golem in the
  capture stood next to a Mud Golem Sludge Lord, and in ACE World, those replace the golems around them. With a
  delay of 10 seconds, nearly all of the wait is for the next look. In ACE, that's any time up to about 5 minutes, but by
  retail's rule, it's all 5 for the first golem to die. The capture fits that: one that died next to that Sludge Lord
  wasn't back after about 160 seconds, which is longer than ACE takes on average.

In retail, one that died later than the others of its group could take up to one look longer.

Restarting the server brings all monsters back. The operator can also change the time of
each one: see the [README](../../crates/gromnie-server-worker/README.md#getting-monsters-back-sooner).
What's missing is in [`left-out.md`](left-out.md#monsters).

### Mukkirs for the Royal Guard

This is the example of a quest that counts kills:

1. The Royal Guard stands east of Holtburg, at 41.6N, 34.2E, where four players used him in
   the captures. He asks for 15 Small Fledgling Mukkirs. Kills count from then on, not
   those before.
2. Two of them stand northeast of there, at 43.5N, 36.1E, where a capture shows them. They
   slash and breathe frost at whoever comes near, but don't leave their places.
3. After each kill, the player reads "You have killed 3 Small Fledgling Mukkirs! You must
   kill 15 to complete your task.", and at the end "Your task is complete!", as in the
   captures. The Royal Guard also says how far they got.
4. Whoever killed all 15 gets experience for their level, up to 150,000, and the title
   Small Mukkir Squasher, which isn't shown until they choose it. After 20 hours, they can
   do it again.

A kill counts for everyone who hurt the monster and has the quest. It also counts for
their fellows who have it and are within 75 m, or 25 m indoors, whether or not they share
experience. Nobody gets more than one for the same monster. That everyone who hurt it counts,
and their fellows too, matches the captures by the monster's name and the time only, as they
don't say which monster a kill was counted for. How near fellows have to be, and that they
need the quest themselves, is from ACE. If the store fails, a kill is counted later.

What the Royal Guard asks for and the texts after each kill are from the captures. Nobody
there came back to him, so the rest of what he says, the reward and the 20 hours are from
ACE World. In the captures, other quests had the same wait, and rewards of the same kind.

What's still missing:

- A contract for these: the one that counts kills is for
  [Sludge Lords](#sludge-lords-for-aun-akuarea).
- The other 25 Mukkirs, in the rooms of that nest, and the spells of these two.
- Other plurals than with an s, which some monsters had in retail, such as Blood Shreth.
- The Royal Guards at two other places in the captures.

### Sludge Lords for Aun Akuarea

This is the example of a contract that counts kills, Golem Hunters: Mud Golem Sludge Lord.
The maintainer approved this one on 2026-12-27.

1. Each Mud Golem Sludge Lord that a player kills counts, up to 10, without a word about it.
   One lives north of Holtburg: see Monsters that cast above.
2. Whoever uses a Contract for Golem Hunters: Mud Golem Sludge Lord gets that contract. The
   client shows how many of the 10 they killed, also those from before. It changes with each
   kill.
3. Aun Akuarea stands at 2.6S, 19.9E, about 11 km from Holtburg to the southwest, where
   captures from five servers show him. Whoever killed 10 gets a Mudslinger Title Token and 100,000 experience
   from him, and the count starts over. For the token, he gives them the title Mud Slinger.
4. He also asks everyone for five of them. For this task, kills count from then on, and the
   player reads "You have killed 2 Mud Golem Sludge Lords! You must kill 5 to complete your
   task." after each. He says how far they got, and gives 6 Tasty Puddings in the end. They can
   do both again at once.

Who gets a kill counted is the same as for the Mukkirs.

What the client is told about the contract, that kills count without a word and from the first
one on, the texts after each kill and what he asks for are from the captures. Nobody there came
back to him, so the rest of what he says, the 10 and all that he gives are from ACE World. The
client's list has the 10 too.

What's still missing:

- The sale of the contract: in ACE World, Hanadi the Barkeeper sells it, in a dungeon. Here, only
  the operator can hand it out.
- Eating the Tasty Pudding, which cast a spell in retail: 10 more Melee Defense for 4 hours.
- In ACE World, whoever killed 10 and has the task for five done hears about both at once. Here,
  they have to use him twice.
- The other golem hunters, with their golems and contracts.

### The Holtburg part of Regicide

This is the example of a portal that only opens after a quest. Five captures show all of it:

1. Sir Rylanan stands in Holtburg. He sends players to the Reformed Bandit, whose house is
   northwest of the town.
2. A Hollow Minion in that house always leaves A Cryptic Note.
3. Whoever gives the note to Sir Rylanan can use the portal to the Asuger Temple at 45.0N, 30.4E,
   from level 20 on.
4. In the temple, another Hollow Minion always leaves a Storage Key. It opens the Storage Chest once,
   which has the Glass Spherule in it.
5. For that, Sir Rylanan gives 50,000 experience, a letter to Sir Tenshin and three Wood Hearts,
   and the portal is closed again for that player.

**The portal:**

- **Without the quest,** the player reads that they must complete a quest to use this portal, and
  stays where they are: 210 of 210 times in 79 captures. The client writes that sentence. Someone who used
  the portal reads it when they get there. Whoever is also below level 20 only hears about their level.
- **Examining it** says nothing about the quest, as with all 192 portals that were examined in the captures.
- **Who may pass** is from ACE: whoever did the quest and can't do it again now. This quest can only be done
  once until the portal closes, so it stays open until then.
- **Left out:** retail told players at some other portals that they had done the quest too long ago: 19 times in
  8 captures. That can't happen with this quest.
- **Spells and gateways:** nobody can tie to this portal, recall to it or summon it, so it doesn't matter how
  retail treated others with a quest. Our spells only check the level of a portal. That has to
  change before a portal with a quest allows them.

**Items of a quest in corpses and chests:** taking the note or the spherule counts as doing a quest, as for
items that lie on the ground. Whoever takes one can't take the next one for 20 hours, and is told how long they
still have to wait. This only goes for corpses of monsters and chests that aren't in a house.

The words of Sir Rylanan for the note and the spherule, the pauses between them, the experience, where everyone
and everything stands, and the texts of the chest are from the captures. These are only from ACE World:

- that the minions always leave the note and the key, and that the spherule is always in the chest
- all 20 hours: until the next note, the next spherule, and the next time that he takes a note. Before that, he
  gives it back. The captures only show how long players had to wait for the note
- that the portal closes in the end
- when Sir Rylanan and the Reformed Bandit say which of their lines to those who use them. The captures have
  each line, but don't show what the player did before
- how strong the Hollow Minions are and how they fight

Sir Rylanan and the Reformed Bandit [turn to the player](#npcs-that-turn-and-make-gestures) first, as in the captures.
Both wore the same clothes each time there. Their skin, hair, eyes and face were random whenever they appeared,
and the bandit's head too. Here, they always have the ones that came most often. Retail sent nothing about how
the bandit behaves on the radar, and our server sends the same for all NPCs. The looks of the chest, the
key, the spherule and the Wood Hearts need the [import of the looks](#looks).

The chest works like the one of [the Pathwarden](#chests): it locks when someone closes it, and the
next key finds a spherule again. In ACE, it locks and fills up again by itself after a while.

What's still missing:

- The random treasure of the two minions, which is of types and tiers that the server doesn't have yet.
  They stay in their places.
- That the bandit runs away once someone found him out, and what he does with the note.
- The parts of the quest in Shoushi, Yaraq and Fort Witshire. Sir Tenshin isn't here, so the letter can
  only be read.
- All other monsters in the house and the temple, and the temple's doors and other chests.
- Some Hollow Minions were asleep when they appeared: 2 of 41 in the house, and 4 of 10 in the temple.
  Ours are always awake.
- The spherule's glow while it lies on the ground.

### Trying quests again

Waiting times and limits are as in retail. To try a quest again without waiting, the operator resets
what the server remembers about it, its stamps. That's only on the server's command line, not in the game:

```bash
gromnie-server list-stamps "Their Character"
gromnie-server reset-stamp "Their Character" AxeBrogordQuest
gromnie-server reset-stamp "Their Character" --all
```

The [README of the worker](../../crates/gromnie-server-worker/README.md#trying-quests-again) has the same
for a server on Cloudflare.

- **If the character is in the world,** NPCs and items of quests heed it at once. Portals, the list of
  contracts and what counts kills go by what the character had when it entered, so have the player leave
  and enter the world again. The server never brings an old stamp back.
- **Contracts stay on the list,** and go back to what the stamps that are left say. With none left, the
  contract is like one that the player just got, and the quest starts over.
- **Everything else stays:** items, experience, titles and masteries that the character got.
  Items that they only get once and gave away, such as the Pathwarden Token, are for `give-item`.

Some stamps belong together. If only one of them is gone, the NPC can have nothing more to say:

| Quest | Reset together |
| --- | --- |
| [First steps in Holtburg](#first-steps-in-holtburg) | `LifestoneFound1111` for Alcott and `BartenderFound1111` for Buckminster work alone. For Pathwarden Thorolf, both `PathwardenFound1111` and `PathwardenComplete` |
| [Five Sludge Lords](#sludge-lords-for-aun-akuarea) | `GolemMudSludgeLordSlayerQuest`, which counts them, and `OnGolemMudSludgeLordSlayerQuest` |
| [Regicide](#the-holtburg-part-of-regicide) | `NoteRegicideHoltburgPickUp`, `PortalAsugerTemplePermissionGiven`, `SpheruleRegicidePickUp` and `HoltburgComplete`, to start over |

### Giving experience

Some things take more experience than anyone has who only tries them. The operator can give a character
some, on the server's command line and not in the game:

```bash
gromnie-server give-experience "Their Character" 1000000000
```

- **It counts as if they had earned it:** they can spend it, and get the levels and skill credits that it reaches.
  It also reduces the vitae. Fellows, patrons and the cloak they wear get nothing of it, which is as for ACE's `grantxp`.
- **Several times add up.** If it's more than what the character still needs for the highest level, nothing
  changes, and the command says how much that is.
- **Someone who never entered the world** also gets the 1,000 now that everyone gets for that, and not again later.
- **If the character is in the world,** it's stored at once, but the client may not show it and others may still see the old
  level, so have the player leave and enter the world again.

The [README of the worker](../../crates/gromnie-server-worker/README.md#giving-a-character-experience) has
SQL for a server on Cloudflare, which can do less.

### Trade notes

Trade notes, also called promissory notes, are how players carry a lot of money: one weighs 1 burden unit,
and up to 250 of a kind stack. Archmage Cindrue sells ten kinds, worth 100, 500, 1,000, 5,000, 10,000,
50,000, 100,000, 150,000, 200,000 and 250,000 pyreals, the same as in all 197 captured windows.

- **The price is the same everywhere:** a note costs 1.15 times its value, so 287,500 pyreals for the largest, and
  every vendor that buys notes pays exactly what it's worth, whatever the vendor's other rates are. The client
  works it out like that too. In the captures, 360 of 362 purchases fit, and the other two had other changes
  to the coins at the same time, or a total that was old.
- **Who buys them:** Cindrue, Shopkeeper Renald the Elder and all fifteen scriveners.
- **The most that a vendor buys something for doesn't count for notes.** The scriveners buy nothing else that's worth
  more than 100,000, but take a note of 250,000. In the captures, vendors took 87 notes that were worth more
  than their maximum, and refused none for that. A minimum would still count, as in the client, but
  no vendor in the captures had one that mattered.
- **The coins need room:** 250,000 pyreals are ten stacks. Without room in the main pack, the
  player reads "You are too encumbered to sell that!", and keeps the note. A whole stack
  that's sold from the main pack makes room for one of coins. All 75 captured refusals fit that. How much the player carries doesn't matter: 21 times,
  the same or a bigger sale worked moments later, with as many coins.
- **Notes don't pay for anything** at vendors that take pyreals. Ianto [takes nothing but those of
  250,000](#vendors-that-take-something-else). In 3,896 captured purchases, none was used up.

The notes of 15,000, 20,000, 25,000 and 75,000 don't exist here: Cindrue didn't sell them.

### Vendors that take something else

A vendor can take one kind of item instead of pyreals. The example is Ianto, the Master Tailor, who stands in a
building in Holtburg. He sells the [Armor Tailoring Kit](#tailoring) for one Trade Note (250,000), and buys nothing.

- **The price** is the item's value times the vendor's rate, as with others, but in notes: the value of a note
  doesn't count. A kit is worth 1 and his rate is 1.
- **The window** says what he takes, and how many the player has. The notes can be in any pack, but not in a trade.
  If a vendor takes something that players can wear or hold, what they wear or hold doesn't count, as in ACE.
- **After a purchase,** the window has the number from before it, as in 13 of 13 captured purchases. The client takes the
  price off itself, until the player chooses a tab. The coins stay as they are, and the player hears nothing about them.
  After several purchases, the client's text can say one note too many until the player selects something, as it's
  written before the client takes over the new number. That's from reading the client of 2013, and the last one does it too.
  It still goes by the right number when the player buys something.
- **With too few notes,** the client says "You don't have enough money", and doesn't ask the server. If it does, the
  server says the same, and nothing changes. **Without room** for the kit, it's as with any vendor. If the last note is
  gone with the purchase, that makes room.

**From retail captures** of January 2017, with 15 openings of his window and 13 purchases: his place, looks, level,
health, greeting and prices, the messages, and the kit. He had six more wares there: a kit for weapons, two layering tools and three
reduction tools. He greeted players every time, though ACE World says four times in five. He also had
a line after most purchases, "I could tell you how it works, I know everything! And it says how right on the
package.", and another one, "You're not going to wear that, are you?", probably when players left. Both are left out, as
such lines are undecided for all vendors. **Not in captures:** a refused purchase from him. What happens then is the client's text,
and what other vendors do.

**For operators:** `currency` in `npc_vendors` is the class of what a vendor takes, or 0 for pyreals. If there's no such
item, or it's a pack, the vendor has no shop, and the log says why. Any item of that class pays as one, also if it's used,
attuned, tinkered or inscribed. A vendor that buys things still pays in pyreals.

### Summoning

Using a Mud Golem Essence summons a golem that belongs to the player and fights monsters for them. How essences work is from
5,722 captured uses of essences of all kinds, on nine servers.

- **Where it's from:** new characters who train or specialize Summoning have one, and Asenala in Holtburg sells it for
  100 pyreals.
- **The essence** has 50 charges. Examining it shows these, the cooldown of 45 seconds, and that it needs a Summoning
  skill of 50. All of that was the same in 68 captured messages about such essences and 35 examinations.
- **Its value stays the same,** however many charges are left: that's so all 3,258 times that the captures show a used
  essence of any kind. Healing kits are worth less with each use. So players get as much
  for a used essence as for a new one, and others pay as much for it.
- **Asenala** stands in the same building as Archmage Cindrue. She sells at 20 times the value, and buys gems, wands,
  other magic items to wield, mana stones and odds and ends worth up to 1,000,000 for 0.9 times. She turns, greets and makes gestures like most
  vendors. Her place, looks, level, health, greeting and prices are from the captures, where all 59 of her windows had the
  same terms. She had the essences of six more golems there: Sandstone, Copper, Oak, Gold, Coral and Iron.
- **Left out,** as for all vendors, are the lines that she had when players bought something ("May it serve you
  well."), sold something ("Money matters not.") and left ("The world is full of magics to be studied.").
- **Using it** takes a charge and starts the cooldown, which all essences share. The player makes no gesture and reads
  nothing. An essence without charges stays: using it only starts the cooldown, and the player reads "Your summoning
  device does not have enough charges to function!" If a golem is still there, it sends that away instead, as below, which the
  captures don't show. Refilling is left out.
- **It does nothing,** and costs nothing, for someone whose Summoning is too low, who has to wait for the cooldown, who
  is busy or dead, or who offers it in a trade. The text for someone who hasn't trained Summoning is from ACE, and what happens in a
  trade is as for gems: the captures show neither.
- **The golem** appears 3 meters in front of the player, facing the same way. It looks as in all 76 captured messages about
  such golems, with "'s Golem" after the name of its owner. It isn't on the radar, and others can walk through it. Examining it shows that
  it's a golem of level 15 with 135 health. Retail also sent its stance, which our server leaves out, as for monsters.
- **It stays** for 40 to 46 seconds, and each time in between is as likely: in the captures, 98% of 5,500 pets were there for 40.1 to 46.2.
  The cooldown takes 45, so some golems are still there when it's over. Using the essence then only sends the golem away: that costs no charge,
  but starts the cooldown again. It was so all 7 times in the captures.
- **It leaves with its owner:** when they teleport, recall, go through a portal, die and come back, log off, lose their connection, log in
  again elsewhere, or are kicked or banned. Others see it until its owner's effect is over, and then both are gone at once, as
  22 times in the captures. Only if its time runs out before that, it goes alone, as 9 times. If the owner is still near after teleporting, it's gone at once, which the captures don't show.
- **Pets are only in memory,** so there are none after a restart. Their numbers are in `monster_definitions` like those of monsters,
  but without a placement: `pet` in `item_definitions` says which one an item summons.
- **It fights** the nearest monster within 18 m, without waiting for its owner, stays with it until it's dead, and then
  takes the next one that's nearest. In the captures, the first one was the nearest 224 of 232 times. Peaceful monsters count too, as in ACE. It runs and
  swings as the Mud Golems of the world do. With nothing to fight, it goes back to where it appeared and stands still. It
  never follows its owner.
- **Our own limit:** the server doesn't know where walls and hills are. So a golem only fights where it and the monster are both in the
  circle that the monster stays in, or on its floor in a dungeon. Outside of all circles it stands still, also if a monster
  is near, and so it does near monsters that never walk, such as the Mukkirs. Outdoors, it hits whatever it can reach from
  where it stands, though, which is up to 4 m away. In retail, pets went up to 58 m away.
- **How much damage it does isn't known,** as no message in the captures says it. Its attributes, skills, armor and damage are ACE World's:
  7.5 to 15 points with a skill of 100, and an armor level of 50. ACE World was wrong about its health, so these may be too low as well.
- **Monsters fight back:** they notice golems as they notice players, choose among both, and hit them, cast at them and shoot at them, as in the
  captures.
- **When it's killed,** it falls, and is gone 2 seconds later. It leaves no corpse, as 724 of 724 pets in the captures. Its
  owner can use the essence again as soon as the cooldown is over.
- **Players and pets never hurt each other,** and neither do two pets, whatever the attack is. The maintainer decided that. It's the same in ACE. In the
  captures, pets hit players now and then, and nobody knows why.
- **What it kills counts for its owner,** as if they had done the damage themself: the experience, which fellows share as usual, quests for
  kills, and the right to open the corpse first. If both did damage, that's one share of the experience, and one kill for a quest. It counts
  too if the golem is gone by the time the monster dies, but not if its owner has left. In the captures, it was so for all 29 kills by pets
  alone whose owners could still earn experience.
- **The corpse** says "Killed by" and the name of the golem, such as "Asheron's Golem", if it did the most damage. For that, and for who may
  open the corpse first, the golem and its owner count separately, as in ACE.
- **Nobody reads anything** about its hits, misses and kills, or about what monsters do to it, not even its owner.
- **Not known:** whether retail let players drop, give or sell an essence while its pet is out. Our server does.

#### Masteries

A player can become a Primalist, a Necromancer or a Naturalist at one of three statues in Arwic. The client shows it
among what the character is like.

- **The way there:** the statues stand next to each other in Arwic, about 6 km southeast of Holtburg. No
  portal leads from one to the other. On the client's map, there's a way on foot of about 8 km without steep hills or deep water.
- **The question:** whoever uses a statue walks up to it and reads "Would you like to become a Necromancer? Future changes will be
  costly." After a yes, they have the mastery for good and read "You are now a Necromancer." After a no, nothing changes, and
  they read "Use the statue again if wish to become a Necromancer", as retail had it. The statue doesn't turn, move or speak.
- **It's for everyone,** at any level. ACE World asks for level 50 first, but in the captures, somebody chose at level 16,
  and six others who had a mastery were below 50.
- **No answer** within 10 seconds counts as a no, as with all NPCs that ask. Whoever teleports or logs off during the question stays without a mastery.
- **Afterwards,** the same statue only says "You are already a Necromancer." The other two say that the mastery was changed too recently, for 27
  days, then that it takes level 200, and from that level on that the player must walk the Path of Light.
- **What it's good for:** nothing yet. In retail, most essences needed one of the three, and a player with another one read "You have the wrong
  Summoning Mastery to use that item!" The Mud Golem Essence needs none, and it's the only essence here. So the server
  doesn't check for it.

**From retail captures** of January 2017: the place and looks of the statues, in about 1,460 messages about each, 1,273
examinations, and the five times that players used one: two yes and three no. **Only from ACE World:** everything that they say to someone with
a mastery, the 27 days, and the level of 200. **Not in captures:** a question without an answer.

**Left out:** changing a mastery later, which cost trade notes and luminance or took a Mastery Reset Certificate, and the Flaming Hatchet
that the Necromancer holds.

### What players sold to vendors

Vendors sell what players sold to them, to anyone. The best place to see it is Shopkeeper Renald the Elder, who
buys most kinds of things. The numbers are from 1,474 captured sales.

- **It's the same item.** It keeps its ID, its uses, its spells and mana, its own values and what's written on it.
  In the captures, 20 of 22 items that players examined before the sale and at the vendor were the same, and in the
  other two, one number differed by next to nothing. A Pocket Watch still had its inscription at the vendor,
  with the name of who wrote it. No capture shows whether tinkering stayed.
  A spell that someone cast on it goes on by the clock, as when it lies on the ground.
- **It costs what the vendor's rate says,** for its own value. Only two such purchases are in the captures, and
  both fit.
- **Order:** the vendor's own wares come first, as in 1,286 of 1,290 windows, and then these, in the order in which the
  vendor took them. Of several things that a player sells at once, it takes the last one first: 343 of 343 sales.
- **Things that are as good as new are shown as one,** with the amount of all. That one has the ID of the
  first that the vendor took, so of the last one in a sale. What comes later is added to it. Two stacks of 20 Mana Tonics
  were shown as 40, with the value of 20. Used things, and those with values of their own, stay apart. Of 47
  captured sales like that, two don't fit: five Moderate Mana Stones were shown as four, and two gems, worth 21 and 18, as one.
  Four times, players sold a part of a stack, and the window showed odd amounts, such as all 28 Gold Scarabs after a
  sale of one. It isn't clear why, and here it's the part.
- **Some things are gone instead.** That's so for what has `DestroyOnSell` in ACE World, trade notes among them: 488 of
  490 weren't for sale after it in the captures. It's also so for attuned items, 6 of 6, and for what's as good as new
  if the vendor never runs out of it. Used ones are for sale next to the new ones: in the captures, a Mud Golem
  Essence with 40 of 50 uses left, and a Gold Golem Essence with 33. Of 2,884 other things, 2,837 were for sale.
- **Others who look at the window** only see it once they open it again or buy something: in the captures, they got
  no new window 616 times, and two cases aren't clear.
- **Vendors clear all of it now and then.** That's a conclusion: every 300 seconds, everything that players sold is
  gone if the vendor has more than 100 wares, its own included. In the captures, that happened
  about every 300 seconds, 298 to 311, also to things that were sold 4 seconds before. The most wares that stayed were 96, and the fewest that went were 106. Two cases
  don't fit: one vendor lost all 41 when it had only 54 wares in all, and another only the oldest 8 of 23.
  Things that are shown as one count once.
- **After a restart, vendors only have their own wares.** No capture shows one.

The captures don't show the following, so it's our own:

- What a player inscribed, and books with pages that a player wrote, stay apart from others of their kind, and are
  for sale even if the vendor never runs out of that kind. So players get what they examined, and nothing that
  someone wrote is lost. A page that was emptied counts as well, as only its author can write on it, but
  not text that comes with every item of a kind, such as that of Letters From Home.
- If someone else bought a thing, or the vendor cleared it, since the player saw the window, nothing
  of that purchase works. They pay nothing, read "You can't buy that.", and get the current window. ACE leaves
  such things out without a word, and has no text for it.
- Whoever buys some of the things that are shown as one gets a whole item with exactly that amount, if there is one.
  Otherwise they get those that came later first, and the one that's shown last.
- Whole items keep their ID, also several at once if they don't stack, such as healing kits. If a player buys a
  part of a stack, or takes from several, they get new ones, and what's left at the vendor keeps its ID.
- The part of a stack that a player sells is a new item, and the player's keeps its ID, as when someone splits a stack.

### Twenty notes for Monty

This is the example of an NPC that takes several items at once. Monty the Munificent, south of
Holtburg, sells ten High-Stakes Gambling Tokens for 20 Trade Notes (250,000). In 7 captures, players
did that 40 times:

1. The player gives him any one of the notes, in any amount. He only looks at it: "You allow Monty the
   Munificent to examine your Trade Note (250,000).", and the player keeps it.
2. He counts all of the player's notes, over all stacks and packs. With 20 or more, the client asks at
   once: "Would you like to buy 10 High Stakes tokens?"
3. After a yes, all 20 are gone at once, and the player reads "You hand over 20 of your Trade Notes
   (250,000)." Only then does he turn to the player. Once he looks at them, he gives the tokens and wishes
   them luck. In the captures, that took up to 1.2 seconds, and no time if he already looked there.

- **He counts again after the answer,** which is from ACE. Notes that the player dropped or offered in a
  trade meanwhile don't count. If there are too few by then, nothing happens.
- **Nothing gets lost in between:** notes and tokens change hands in one step in the store, before
  the player reads about it.
- **If the tokens don't fit,** the notes are gone, and the player reads that he "tries to give" them. That's
  what retail did in 26 captured cases with other NPCs, and what ACE does.
- **With fewer notes, or after a no,** he sells one token for two notes, without asking. Whoever has
  less than two is told so, and keeps it. This is only from ACE World. The captures show the same for
  the smaller notes, 7 times: one token for one note, without asking.
- **Whoever uses him** hears two lines at once, a second after he turned to them: 5 of 5 times in the
  captures.
- **The question ends after 10 seconds.** The player reads "You waited too long to answer the question!",
  and Monty goes on at once as after a no, so he sells one token. All 5 of 2,625 captured
  questions of NPCs that nobody answered ended like that, with other NPCs: two of them had something to
  do after a no, and did it. A later answer does nothing.
- **He's busy while he waits,** for everybody. In the captures, NPCs refused what the player who
  still had to answer showed them, 344 times. They don't show what others got. That it's the same for them is ours,
  as our NPCs do one thing at a time. In ACE, the NPC is free as soon as it has asked.
- **Whoever walks away** can still answer as long as they see him, as in ACE. For those who are out of
  sight or dead when they answer, or when the question ends, nothing happens. That the dead can't
  answer is ours. He's also free 10 seconds after he asked someone who left the world.
- **Only one NPC can ask at a time.** Another one goes on as after a no, without asking. That's from ACE:
  it never happened in the captures.

What's still missing:

- What the tokens are for: the gamblers beside him aren't here.
- His two other trades, for smaller notes.

### Chests

This is about chests with something in them. Those in houses keep what players put in,
see [Houses](#houses).

One is beside Pathwarden Thorolf in Holtburg. It's locked. His key opens it once,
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

**Walking away from a chest:** the client closes the window once the player is further away
than the chest's use radius, and tells the server with another use, which closes the chest
at once, wherever the player is, as in retail. It can't while it's busy, such as when
the player walks to an item on the ground. Then the chest stays in use, and nobody else can
open it, until the player uses it again, opens something else, goes out of sight or leaves
the world. The server doesn't close it by itself. The same goes for corpses, and for the
chests and hooks of houses. In the captures, retail didn't close chests either: 126 times, a
player had opened one and was then 6 to 40 m away for at least 5 seconds without their
client closing it, and its lid stayed open each time. That others couldn't open it
meanwhile is inferred from that, not seen.

What's in a chest and which key fits is in the world database (`chests` and
`chest_contents`), which is read once: changes need a restart.

What's still missing: the time that the lid takes to move, and keys for doors.

#### A chest that fills up again

In scope since 2026-12-29, when the maintainer approved it, with one chest as the example: one of the
four that retail had in the [Cave of Alabree](#the-cave-of-alabree), where it stood and with the looks
that it had in the captures. It has no lock. Anyone can open it, one player at a time, and take
things out, as with the others. It has [random treasure](#random-treasure):

- **Untouched:** as long as nobody takes anything, it keeps the same things. In the captures, one chest
  still had them after a week.
- **After someone took something:** it gets more at the next full ten minutes of the server's clock. The
  new things come first, and what was left is still there behind them. That was so for three captured
  chests. A fourth had been emptied, and had new things later.
- **When exactly:** the captured chests had more at most 158, 417 and 690 seconds after someone took
  something, and others still had nothing new after 280, 429 and 533 seconds. So it isn't a
  fixed time after that. It fits a clock that goes round every 600 seconds, which is ACE World's number.
  That there's a clock is our conclusion. Retail's probably stopped while nobody was near: one chest still
  had nothing new 2,000 seconds after it was looted, but its player had soon left. Ours goes on.
- **While someone looks into it,** nothing changes. The server fills the chest when someone opens it
  after that time. In the captures, nobody saw new things come in either: of 2,177 looks into chests, one got
  a second list, with the same things.
- **After a restart,** what's in it is still there. The server doesn't remember whether something had
  been taken: a chest with something in it only gets more once someone takes something again, and
  an empty one is filled the next time that someone opens it.
- **At most 120 things:** that's how many fit, by the captures. New ones are left out if there's no room,
  and nothing that was left is lost.

**It has less in it than in retail:**

- It's empty in about 51 of 100 fills: it gets a mundane thing in 44, a plain
  item or scroll that the server has in 6, and a magic item or another scroll in 2. Retail's always had one plain item and one or two magic ones. An empty
  one, or one that got nothing more, has another chance at the next ten minutes. The server doesn't roll again before that, as nothing
  shows that retail did. More classes of items, and more spells, would fill that gap.
- Its treasure is of type 459 and tier 1, as a simplification. In ACE World it's of type 457, which has the same
  lists, but tier 2. The captures fit that: they have Gifted Healing Kits, Good Lockpicks, Iron Peas, up to 107
  pyreals, and items with a workmanship of 2 to 6, and as many things of the same kinds as the lists
  say. That's from 78 looks into chests of three classes.

Which treasure type it has and how often it's filled is in the world database (`chest_refills`).

### Locks

Players who trained the Lockpick skill can use a lockpick on a locked door or chest. There's one
of each, both in the Holtburg Dungeon, where a portal north of Holtburg leads: a door with
a resistance of 122, and a sarcophagus with one of 20 in the room behind it. The dungeon has
no monsters and nothing else in it so far. The vendor where new characters arrive in Holtburg sells Plain
Lockpicks, with 20 uses, and Excellent Lockpicks, with 35 uses and 10 more for the skill. Shopkeeper Renald the
Elder sells Plain ones too, and Reliable ones, with 35 uses and no more for the skill than a Plain one. Some
[corpses of monsters](#random-treasure) have a Plain or a Reliable one.

All of this is from 833 uses in retail captures of January 2017, unless it says otherwise:

- **A try** takes one use of the lockpick and 2 stamina, whether it works or not. It has no gesture,
  and the answer comes at once. The more the skill and the lockpick have over the lock's resistance,
  the likelier it works. The formula and what each lockpick adds are ACE's, and fit the
  captures.
- **Success** unlocks it, and everyone near hears that. The player gets as much experience for the
  skill as the lock's resistance, following the same rules as for other skills. Whoever fails gets none.
- **What isn't locked** gets locked by a lockpick.
- **What can't be picked:** something without a lock, or that's open. The player is told why, as is someone
  without the skill, and the lockpick isn't used up.
- **A locked door** tells whoever uses it, and everyone near hears it. It opens from behind,
  so that nobody is caught there. 5 minutes after its last use, it closes and locks again. Picking its lock
  doesn't change when, which is from ACE, as the captures don't show it. If nobody used it in the
  5 minutes before its lock was picked, it stays unlocked until someone does. After a restart, it's locked.
- **A locked chest** works as with a key: see [Chests](#chests). The sarcophagus has 19 Pyreals and a
  Doublet in it each time, as it had once in the captures. Retail filled it with random
  loot.
- **Examining** a lock shows whether it's locked, and how hard it is for the player without what a
  lockpick adds. Someone without the skill sees the same chance as in the captures,
  whatever their attributes are. Examining a lockpick shows its uses and what it's still worth.
- **Spells** change how hard a lock is to pick, for everyone. Weaken Lock I takes 10 off its resistance
  for a minute, and Weaken Lock VI 150 for 3.5 minutes, down to 0 at the least. Strengthen Lock I adds
  10 for 13 minutes, and works together with these. They can be cast on any door or chest up to 25 m away,
  also on one without a lock, where they do nothing. Everyone near sees that. They end with a restart.
  What Weaken Lock does is from 67 captured casts at levels VI to VIII. Nobody cast Strengthen Lock in the
  captures, so that's from the client's data and ACE. The scrivener for Item and War Magic near Holtburg
  sells the scrolls of level I, and only the operator can give Weaken Lock VI.

What's still missing: 70 of 787 tries took 3 stamina instead of 2, and it isn't clear why. In the
captures, nobody was exhausted: here, they can still try. Doors in houses had a lock too, which
nobody ever saw locked: examining those doesn't show it. The other levels of the two spells are left
out, as they work the same. In the captures, Chorizite Chests resisted Weaken Lock, all 17 times. It isn't
clear why, and there are none here.

How hard the lock of a door is to pick is in the world database (`fixture_definitions`), and that of a chest
in `chests`. What a lockpick adds is in `item_definitions`.

### Dispels

These spells end harmful spells on the caster or another player. What they do is from 957 dispels in retail captures of
January 2017, 229 of them by players on themselves and 8 on others, unless it says otherwise.

| Spell | Ends spells of | Up to |
| --- | --- | --- |
| Eradicate Life Magic Self | Life Magic | level VII |
| Incantation of Nullify Life Magic Self | Life Magic | level VIII |
| Eradicate Creature Magic Self | Creature Enchantment | level VII |
| Incantation of Nullify Creature Magic Self | Creature Enchantment | level VIII |
| Eradicate Life Magic Other | Life Magic | level VII |
| Incantation of Nullify Life Magic Other | Life Magic | level VIII |

- **What ends:** 3 to 6 spells at random that do the character no good, or all if there are fewer. Which
  ones is random too. Helpful spells stay, and so do vitae and the spells of worn items.
- **How strong they can be:** a power of 335 for level VII and 435 for level VIII. Those numbers are ACE's.
  In the captures, level VII ended spells of up to 332, but not one of 400, and level VIII some of 410, but
  not one of 500.
- **What players read:** which spells ended, or that the dispel fails. It only fails if there's nothing that it
  could end, and costs as much then.
- **What it takes:** a Platinum or Mana Scarab, a Diamond Scarab, a Chorizite and 4 Prismatic Tapers, and
  a gesture for each of the scarabs. A Diamond Scarab breaks in 1 of about 300 casts.
- **Gem of Stillness:** it casts Eradicate All Magic Self, which ends all harmful spells of up to level VII,
  of any school. Players used it 70 times in the captures. It takes nothing else, and is used up, also if the
  dispel fails. As for the spells, nobody can use it soon after a fight with another player. That's from ACE,
  and so is that the gem stays then. Only the operator can give it, as nobody is known to have sold it.
- **On another player:** both read which spells ended. As for other helpful spells, only a Player Killer can
  help another one, monsters get no help, and the two spells also work on the caster. The target can
  resist, from their Magic Defense. That's from the client's data and ACE: none of the 8 in the captures did.
- **After a fight with another player,** nobody can cast one for as long as they can't recall. They're told
  at once, and pay nothing. As in ACE, it also fails if such a fight begins while they cast.
- **Where the scrolls and components come from:** only the operator can give them. In the captures, no
  vendor sold the Diamond Scarab, and none that's here sold Chorizite.

If a spell was cast again before it ended, retail named it in its old place among the others, and
gromnie-server names it as a new one.

Left out: levels I to VI, as they work the same; those for Creature Enchantment on others, for the same
reason; dispels that end helpful spells or all of them, which no player cast in the captures, apart from the
services below; those for a
fellowship; those for items, which nobody cast; and the other gems and the sweets that dispel, as they work
the same.

#### Services of Archmage Cindrue

She casts these on whoever buys them. How that goes is from 742 services in retail captures of January 2017. Of
those, 8 were dispels, which another archmage sold: three times Cleanse and twice Extinguish, the same
classes as hers, and once each Devour, Purge and Nullify, which are stronger and which she doesn't have.
Nobody bought Evaporate, or anything of this from her. All 197 windows of hers had these three, at these prices.

| Service | Price | Ends spells with a power of up to | Such as |
| --- | --- | --- | --- |
| Evaporate All Magic Other (class 8180) | 1,350 pyreals | 35 | level I |
| Extinguish All Magic Other (8181) | 2,700 | 85 | level II |
| Cleanse All Magic Other (8182) | 4,050 | 135 | level III, and those of Armor Diamonds and Blackmoor's Favor |

- **What ends:** all such spells of any school, helpful ones too. Vitae and the spells of worn items stay.
  The limits are from ACE World. Only one of the 8 ended something, a Nullify, and that was a helpful spell.
- **How it goes:** the player pays and gets no item. The vendor turns to them, if she has to, and holds out
  her arms, and 0.57 seconds later the spell works. The player reads what ended, or that the dispel
  fails, which costs as much: 7 of the 8 did. Everyone near sees her and the effect. Whoever only comes into
  sight while she holds out her arms sees her standing, as they do with monsters that swing.
- **Several:** she casts one after the other, for one player or for several, and stands for 0.87 seconds after
  each spell worked. As in ACE, nobody can buy the same one twice at once. In the captures, 17 of the 742
  services never came. In all of those that we looked at, the player had bought something else while the vendor
  was still turning or casting. Here, that loses nothing.
- **Who misses one:** whoever dies, logs off or loses the connection before the spell works, even if they're
  back by then, and whoever is out of sight when it's their turn. The pyreals are gone then, as they are if the
  server restarts before that.
- **If the database is slow,** she waits up to 5 seconds for it before she stands, but not again for the same
  player until it answers. If it fails, she goes on, and
  the spell is tried again every 5 seconds. Whoever dies, logs off or loses the connection between two tries
  misses it too. If that happens during a try that succeeds, the spell counts.
- **Nobody resists them,** and they work soon after a fight with another player too. None of the 8 was
  resisted. The second part is as in ACE.
- **Afterwards,** she [turns back](#npcs-that-turn-and-make-gestures) after 2 to 4 seconds, or later if she
  still does something for someone. Until she's done, she only turns to those whom she serves. No capture shows what vendors did about others meanwhile.

### NPCs that turn and make gestures

All of this is from the captures, where players used our vendors 420 times, and the other NPCs less often. The
shop opened 417 times, and the vendors' numbers below are from these. Everyone near sees it. The maintainer approved it on 2026-12-29. NPCs that walk around stay out.

- **Turning:** an NPC turns to the player at 1.5 radians per second, so halfway around takes about 2 seconds.
  What it says or does next waits until it looks there. It's busy meanwhile, except for vendors. If it still
  turns, to someone else or back, it goes on from where it looks by then.
- **Who turns when used:** vendors most of the time, see below, Flinrala, Buckminster, the Royal Guard, Aun Akuarea, Sir Rylanan, the Reformed Bandit and Monty the Munificent. Alcott only
  does for those who come back. Pathwarden Thorolf never does.
- **Who turns when given something:** everyone who takes something: Flinrala, Pathwarden Thorolf, Sir Rylanan and
  Aun Akuarea. That Aun Akuarea does is from ACE World, as nobody gave him anything in the captures.
  [Monty the Munificent](#twenty-notes-for-monty) only does once he has the notes, or before he says that they
  aren't enough.
- **Flinrala** bows to whoever uses her, and speaks 1.39 seconds later.
- **Vendors** show their goods at once. Four times in five, they turn to the player, and speak when they look at
  them. One time in five, they do neither. In both cases, they also wave, bow, shrug or nod half of the time, each
  as often. In the captures, 83 of 417 neither turned nor spoke. Novedion, Ianto and the Scrivener of Void Magic
  always turn and speak, and make no gestures. The chances are from ACE World, and agree with the captures, apart from [Ianto's](#vendors-that-take-something-else). Jeeves
  only bows, one time in eight, which is from ACE World alone, as no capture shows him. Orla the
  Greeter, whom we made up, always turns and speaks, and makes no gestures.
- **Several customers:** anyone can use a vendor while it turns or speaks to someone else. It turns to whoever
  used it last, and each of them hears the greeting when it would have looked at them. While it turns, to a
  player or back, it makes no gesture for anyone, as that would end the turn in the client. A vendor
  with a service to do, for whomever, still shows its goods and speaks, but neither turns to others nor makes gestures
  until it's done with all of them. No capture shows either case, so that's our choice.
- **Turning back:** 2 to 4 seconds after the last thing they did for anyone, vendors look again where they did at
  first: a turn, a greeting, a gesture or a service. Seven times in the captures, the last gesture before that had no turn
  of its own. The vendor turned back 2.06 to 3.18 seconds after that gesture six times, and once after 17. NPCs
  that aren't vendors go on looking at the last player.

In the captures, some vendors had several greetings. Ours always say the same. What vendors say or do when
players buy or sell something, come near and leave is undecided.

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

### Portal magic

Thirteen spells of Item Enchantment, from retail captures of January 2017 unless it says otherwise.

- **Lifestone Tie** ties the caster to a lifestone within 10 m. The client says that it
  worked. That's stored at once and kept across logins, and another tie replaces it. It has
  nothing to do with using a lifestone: death and `/lifestone` still lead to where the player
  used one last. Cast on anything else, the player reads that it can't be, as in ACE.
- **Lifestone Recall** takes the caster to that lifestone.
- **Primary and Secondary Portal Tie** tie the caster to a portal within 30 m, in the same way.
  A character can have one tie of each, next to the one to a lifestone.
- **Primary and Secondary Portal Recall** take the caster to where the portal of that tie
  leads, as if they had gone into it.
- **Portal Recall** does the same with the last portal that they went through. As in ACE,
  portals that nobody can recall to don't count for that, and neither do recalls.
- **All recalls** take 2 seconds after the spell works.
  Nothing stops that, not even walking away or getting hit: all 2,366 captured recalls to
  lifestones and portals that got so far arrived. It ends if the caster dies or logs off.
- **Where Lifestone Recall leads:** always 2.22 m north of the stone, facing the way that it does.
  Retail used two places: 260 arrived there, and 224 right at the stone. Nothing shows what
  that depended on. There's open ground at both lifestones here.
- **When a recall doesn't work:** for someone without that tie, and for 20 seconds after a fight
  with another player, like the other recalls. The spell looks as if it had worked, and
  costs the same. That a fight keeps players from it is from ACE.
- **Which portals work:** each says so when a player examines it. Nobody can tie or recall to
  the way out of Hotel Swank. The other three work, also the way in, which only can't be
  summoned. These limits are ACE-World's. The caster's level has to fit the portal too, both
  when they tie themselves to it and when they recall. A fight with another player also keeps
  them from tying to a portal, as in ACE.
- **Going through a portal** doesn't keep anyone from these spells, though it does keep them
  from the next portal for 10 seconds.
- **Learning them:** see the scrolls under Spellbook [above](#in). Ties to portals have a power
  of 150, and the others 100. Someone whose skill is the same as that casts half of them.

**Summon Primary and Secondary Portal I, II and III** open a gateway for everyone, which leads where
the portal of that tie does:

- **Where and how long:** 5 m in front of the caster, as high as they stand, for one
  minute at level I, three at level II and five at level III. One
  player can have several, also of the same portal. In dungeons the server doesn't know where the
  walls are, so a gateway can end up in one. In the captures, 10 casts failed to
  open one, and nothing shows why. Here, that doesn't happen.
- **Going through:** players have to use it, from up to 0.75 m away. Walking into it does nothing.
  It has the levels of its portal, and the same 10 seconds between two portals.
- **It counts as its portal:** a tie to a gateway is one to the portal that it stands for, and
  Portal Recall leads through that portal after someone went through the gateway.
- **When it doesn't work:** for someone without that tie, someone whom the portal wouldn't take, and
  for 20 seconds after a fight with another player. Hotel Swank can't be summoned, as in ACE-World.
- **What the higher levels take:** 90 and 110 mana instead of 70, a power of 225 and 250 instead of
  200, and a Gold or Pyreal Scarab instead of a silver one. Only the operator can give their
  scrolls and those scarabs so far. Level III uses up components more often.

### Houses

Players can own the 8 cottages of Evensong Settlement:

- **Buying:** a cottage costs what it did in retail: 300,000 pyreals, a Writ of
  Refuge and an Iron Heart. The buyer has to be level 20 and stand within 5 m of its
  crystal. An account can own one house, and has to wait 30 days after buying one
  before it can buy another, even if it gave up the first. The house panel says how long
  that still takes, also after a new login and for the account's other characters. Paying and getting the
  house happens completely or not at all, so two players can't buy the same one.
  Retail also took trade notes, which this server doesn't do yet. Only the operator can
  hand out Writs so far.
- **Houses for sale:** `@hslist cottage`, and the same for villas, mansions and apartments, says how many of
  them nobody owns, and where on the map they are. Only the cottages can be more than 0 here.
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
  take them out, and split and merge stacks across it. The same goes for what's in the
  pack there, and a pack can go in and out with its contents. What's in the chest stays
  there, also after a restart, until the house has a new owner. Attuned items can't go in,
  nor can a pack with one. Examining the chest says whose it is, and how much it weighs
  with everything in it.
- **Who can use the chest:** the characters of the owner's account, and the guests who the
  owner lets. The owner can give and take that right by name, or for all guests at
  once. Someone who isn't a guest yet becomes one that way, as in ACE. An open house
  doesn't open the chest. Whoever loses the right while they look into it can't move
  anything anymore.
- **Hooks:** each cottage has 50, on its walls, floors and ceilings and in its yard, where
  retail had them. The owner's account can use one to hang an item on it, which everyone
  sees, and to take it off again. Guests can't, whatever else they may use. Daggers,
  Bucklers and Cloth Caps go on walls, and potions of healing, stamina and mana also on
  floors and in the yard, a whole stack on each. All of them have their real colors
  there, if the operator [imported looks](#looks). A character reaches for a hook first,
  as high as it is, and the item moves after 0.7 to 0.8 seconds. Until then, the player
  can't move other items. Examining a hook says whose it is and what's on it. What's on
  them stays there, also after a restart, until someone else owns the house.
- **Hiding hooks:** `@house hooks off` hides the empty hooks of the owner's house from
  everyone, and `@house hooks on` shows them again. While they're hidden, the owner can't
  use the others either. No more than 25 hooks of a cottage can be in use. Once they are,
  the empty ones are hidden, too, until something is taken off. For that, the owner has to
  show them first. All of this is as in retail. The next owner starts with visible hooks,
  which is our choice.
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
- Something to hang on ceilings: players can see those hooks, but none of the items that
  exist here fits. Retail had chandeliers and mistletoe for them, for example.
- Most other things that retail let players hang up. Of the armor and clothes that exist
  here, only hats and the Pathwarden Helm fit on hooks in retail's data, and the helm is
  attuned, so it can't hang there either.
- Hooks on roofs, which these cottages don't have.

What's still missing about the chest:

- The client isn't told when a player loses the right to use it while they look into it.
  It still shows the contents until they close it, but they can't move anything. How retail
  told it isn't known: it's not in the captures, and ACE doesn't do it either.

### New characters

In captures of January 2017, 146 new characters entered the world for the first time, on nine
servers and with eleven heritages. What characters get here is what all but one of those had, unless
this says otherwise. None was Umbraen or Tumerok, so what these have is as in ACE. In retail,
characters had all of this before they entered the Training Academy, not from there.

- **Clothes:** the hat, shirt, trousers and shoes that the player chose, with their colors.
  They're worn, and can be taken off, given away, sold and put on hooks like all others. That takes
  [imported looks](#looks), which say what the choices are: characters created without them
  have no clothes, also not later. All 380 garments that could be compared with the choice fit
  it. Gearknights and Olthoi don't choose any.
- **Everyone but Olthoi:** a Sack, 10,000 pyreals, an Ust, a
  [Pathwarden Token](#first-steps-in-holtburg) and Blackmoor's Favor, a gem that casts a spell. In
  the captures, a few had Asheron's Benediction instead.
- **By heritage:** something to eat, and a Letter From Home that can be read. Aluvian and
  Gharu'ndim have bread, Sho an apple and Viamontian a Viamont Toast. Umbraen and Penumbraen
  have bread, and Gearknights two loaves. Empyrean and Tumerok only have bread, and Lugian
  and Undead neither.
- **By skill:**
  - Healing: a Handy Healing Kit, or two if it's specialized.
  - Schools of magic: a Training Wand, 5 Lead Scarabs and 25 Prismatic Tapers, however many
    schools it is, and the focus of each.
  - Missile Weapons: a weapon and 250 arrows for it, see Bows.
  - Heavy, Light and Finesse Weapons: a training weapon for each, or two of it with Dual Wield:

    | Heritage | Heavy | Light | Finesse |
    | --- | --- | --- | --- |
    | Aluvian | Dirk | Dagger* | Knife |
    | Gharu'ndim | Stick* | Staff* | Bastone* |
    | Sho, Umbraen, Penumbraen | Cestus | Knuckles* | Handwraps |
    | Viamontian, Empyrean | Ken | Broad Sword | Short Sword* |
    | Gearknight | Mace | Club* | Dabus* |
    | Tumerok | Trident* | Spear* | Budiaq* |
    | Lugian, Undead | Battle Axe | Hand Axe | Tungi* |

    No new character in the captures had those with a star, so that they get them is only from ACE.
    The weapons themselves are in the captures, except for the Staff, Trident, Club and Spear,
    whose data is all from ACE World. Nobody examined the Stick, Dagger, Knuckles, Dabus and
    Budiaq there, so what these do is from ACE World, too. It only has skills for the Club and
    the Spear that no longer existed. Here, they need Light Weapons, as the Academy Club and
    Academy Spear do that they can be made into.
  - Two Handed Combat: a Training Spadone. Shield: a Round Shield.
  - Cooking: 6 flour and 6 water.
  - Summoning: a [Mud Golem Essence](#summoning). Only two new characters in the captures had the skill, and both had
    one. ACE gives it too.
- **Olthoi:** Olthoi Fibrous Healing Tissue and 10 Acidic Infusions, and those who spit acid
  Foci of Strife.

What's still missing, mostly as the server doesn't support its use yet:

- What came with Fletching (arrowheads, shafts) and Alchemy.
- What came with Lockpick. Players can use [lockpicks](#locks) by now, but only get them from two
  vendors in Holtburg and from [corpses of monsters](#random-treasure).
- The Core Plating Integrator and Deintegrator of Gearknights, and what Olthoi spit with.
- The Calling Stone, which was only for a guide in the Training Academy.

### Looks

What players can look like is in the game's files, which gromnie-server doesn't
come with. Import it from your own client:

```bash
gromnie-server import-looks "path/to/client_portal.dat"
```

This also has what items look like: clothes on players, and everything that's held, lies on
the ground, flies or hangs on a hook. After an update that adds more items, import it again.

The server can be running: players have the face, hair, eyes and skin that they chose the
next time they enter the world. Until then, and for characters whose choices don't exist,
everyone has the plain body of their heritage and gender. Clothes that don't
exist are left out. The clothes that new characters can choose are read at creation, so import looks before
anyone creates a character. If the server is running and had looks already, the colors of new items
only appear once it has started again. Until then, they have the plain colors of their model. For a server on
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

### Crippling Blow

The maintainer decided on 2026-12-29 that the one imbue is Crippling Blow, with fire opal, and that
Magic Item Tinkering is in for this material only. Only the operator can give someone a bag, as with the
Gem of Stillness: nobody here has one, and nothing here is made of fire opal.

An imbue is a tinker like those with steel or granite, see Tinkering [above](#in): the clap, the
dialog, the bag that's used up and the item that's destroyed by a failure are the same. What's different:

- **What it's for:** weapons and wands with workmanship, also bows, crossbows and staffs, as clients
  allow. Everyone can train the skill that it takes, Magic Item Tinkering.
- **Chance:** a third of the chance of another tinker that's as hard, so 33% at best. All captured
  dialogs for imbues without an augmentation said 33. That lower chances are divided too is from ACE
  and GDLE. It's as hard as other tinkers: 15 of 15 captured imbues fit exactly.
- **Once for each item:** it counts as one of the 10 tinkers, which can come before and after it. Players
  read why it doesn't work, in this order: the item has no workmanship, was tinkered 10 times, has an
  imbue, or the bag isn't full. The order and most of the texts are from ACE World.
- **What players see:** another background behind the icon, and when they examine the item, that it has
  Crippling Blow, that it can't be imbued again, and by whom it was. Whoever tinkered it last stays
  the same.
- **What it does:** critical hits do more damage. The weapon does the most that it can, and that much
  again times a factor from 1 to 6, where other weapons always have 1. For bolts, the same factor counts for
  what a critical hit adds: half of the spell's most, or of its least between players. The rest of the
  damage stays. Players read nothing special about it.
- **The factor:** (skill - 40) / 60 for melee weapons, and skill / 60 for weapons that shoot and for magic.
  That's the skill of the weapon or of the spell's school without any spells on the character, also for
  the spell that a wand has. A weapon in the left hand goes by Dual Wield if that's lower.
  A shot or bolt on its way keeps the factor of what it came from.

**What's certain:** the messages of a success and their order are those of 24 captured ones with other gems, as
none of the three captured tries with fire opal worked. The bag is as captured, apart from its color, which is ACE World's.
The factor is ACE's (`GetCripplingBlowMod` in `WorldObject_Weapon.cs`). In the captures, critical hits
did 4.6 to 7.7 times as much as the highest normal one, 7.2 in the median, but only by
players with a skill of 343 or more, which is near the end of the scale. **Uncertain:** the factor for lower
skills. GDLE's gives nothing below a skill of 150 for melee weapons and 125 for the others.

**Left out:** the augmentation that makes imbues 5% more likely, and all other imbues.

### Dyes for armor

The maintainer decided on 2026-12-29 that dyes for armor are in, with two colors: Lapyan, a light
blue, and Hennacin, a dark red. Jeeves sells both in Hotel Swank for 100 pyreals each, as many as anyone
wants, and buys nothing.

- **What it's for:** the armor that monsters leave: Chainmail Breastplates, Girths and Leggings, Studded
  Leather Girths and Steel Toed Boots, worn or not, with or without workmanship. Examining these shows that
  they can be dyed. With other armor and clothes, the player reads "The target is not dyeable!".
- **How it works:** the player uses a Dye Pot on the armor, and the character claps. It takes Cooking, with
  a difficulty of 230: someone with a skill of 100 has a chance of 2%, with 200 it's 29%, and with 300
  89%. Players who turned that on see the chance first, and can still say no.
- **If it works,** the armor gets the color of the dye, and the icon that goes with it. Its trim stays as it
  was. If someone wears it, everyone near sees the new color.
- **If it doesn't,** the armor gets an ugly color of its own, and loses 20 of its armor level, but
  never gets below 0. It isn't destroyed.
- **Again and again:** the same armor can be dyed as often as anyone likes, also after a failure. That
  gives it back a nice color, but not the lost armor level. It doesn't count as a tinker.
- **In the pack,** the client moves the armor to the first slot. After logging in again, it's back in its
  old place, as with [tinkering](#in).
- **The pot** is used up either way, and leaves an empty Cooking Pot, which has no use here. Without
  room for that in the main pack, nothing happens, as with other crafting.

The server needs the client's data for this, as only that has the icons and colors: see `import-looks`
in [the Worker's README](../../crates/gromnie-server-worker/README.md#what-players-look-like). Without it, dyeing fails
before anything is used up, and the server's log says why.

**From retail captures** of January 2017, with 97 tries, of which 95 worked: the pots, the messages and
their texts, both dyes' colors, and that a failure takes 20 armor level and gives that other color. That the
target isn't dyeable was there once. **Only from ACE World:** Jeeves with his place, looks, words and
prices, which armor can be dyed, the difficulty, how many pots are in a stack, and the description of the
Hennacin pot, which nobody examined in the captures. There, Jeeves has about 200 more
wares, and also buys for twice the value, which we take for a mistake. **Our own choice:** what happens without
room, that worn armor can be dyed as other crafting works with it too, and that the armor level doesn't
get below 0.

**Jeeves's room** isn't `0x018A0225`, as in ACE World: the last client's `client_cell_1.dat`
numbers the rooms of Hotel Swank differently, and players see nothing of someone in the wrong one. His
coordinates are ACE World's. For these, we looked at the shapes of the rooms there in the client's data,
and only `0x018A0249` contains them. The same check finds the known rooms of the lifestone, the altars, the
way out, and where players arrive. ACE looks up rooms in the same way. In the real
client, he stands on the floor there (#709).

**Left out:** clothes, the Pathwarden armor, all other dyes, and making dye out of plants.

### Tailoring

The maintainer decided on 2026-12-30 that a piece of armor can get the look of another one, with the Armor
Tailoring Kit from [Ianto](#vendors-that-take-something-else). The example is girths: Chainmail Girths and Studded Leather
Girths, which monsters leave.

- **Taking the look off:** the player uses a kit on a girth, and the character claps. That uses up one kit and destroys the
  girth, with everything about it but its look. The player gets a thing with the girth's name, icon and colors, also
  those of a [dye](#dyes-for-armor). It can't be worn.
- **Putting it on:** the player uses that thing on another girth, which has the look, the name and the icon from then on. The
  thing is used up. If somebody wears the girth later, everyone near sees the new look.
- **What stays:** its value, burden, armor, spells, workmanship and material, how often it was tinkered and by whom, its
  imbue, and what somebody wrote on it. What its description said goes away, as that was about the old look.
- **It always works,** needs no skill, and can be done again with the same girth as often as anyone likes.
- **Dyes** work on it afterwards, with the colors and icons of the new look.
- **Everywhere else,** the look stays too: on the ground, in a chest or a corpse, when it's given away or traded, and at a vendor,
  who shows each of them as a thing of its own.
- **What doesn't fit:** other armor, a girth that someone wears, and anything else. The client says that the
  crafting requirements aren't met, and nothing is used up. If the thing is too heavy for the player, it's as with other crafting.

**From retail captures** of January 2017, with 18 uses of a kit and 15 of what it made: the messages with their order and texts,
and what changes and what stays. Yoroi Girths show that girths work this way: a kit was used on two of these, and
what it made on another girth each time. No capture has one of our two girths. The thing in between was
the same for both but for its look, with a value of 653 and a burden of 919, as in ACE World. **From ACE:** that worn armor can't be tailored,
which nobody tried in the captures, and that both pieces have to cover the same, which fits all of them. **Our own choice:** the
answer to what doesn't fit comes after the clap, as with other crafting. ACE gives the same one before it.

**Left out:** all other armor and clothes, the kit for weapons, the layering tools and the reduction tools. The kit for weapons comes later, as the
maintainer decided on 2026-12-30. Retail also refused
armor that was made with Sandstone, with "The target is retained!". Nothing here can be made that way.

### Spells on items

The Pathwarden armor, robe and trinket have the spells that they had in retail. Examining such an
item shows its spells, its spellcraft, how much Arcane Lore
someone needs for it, how much mana it has left and how fast its spells use that. Each item
has its own mana. When a player selects one, the client asks how much of its mana is left, and
shows that. While the item's spells use mana, the server tells it again every 5 seconds. All numbers are from retail captures of January 2017. The robe also protects a
little, as in retail.

When a player puts such an item on, that uses one point of its mana, and its spells work for as
long as the character wears it and it has mana, also after logging in again. That uses one
more point every 30 seconds, or every 25 for the trinket, but none while the player is away.
So the armor's mana lasts for more than 8 hours, and the trinket's for more than 41. Two minutes
before the end, the player reads "Your Pathwarden Helm is low on Mana.", and then that it's out
of mana, with a sound. The spells end then. With too little Arcane Lore or no
mana left, the character wears the item anyway, but the client says why its magic doesn't work.

One spell works on the item itself: Impenetrability II, which
all of the armor and the robe have, adds 50 to the item's armor level in fights. While it works,
examining the item shows the higher level in green, and lists the spell as active.

The others work on whoever wears the item, and make an attribute 15 better: strength (hauberk),
endurance (leggings), quickness (sollerets), coordination (gauntlets), or focus and self (helm).
The robe has those for strength, endurance, focus and self. The player reads "Pathwarden Helm cast
Focus Self II on you", and sees the spells in the list of those that work on the character. They
count for skills, the highest vitals, burden and the damage of weapons. As in ACE, natural resistance,
how fast vitals come back and how much stamina fighting costs go by the attributes without spells.
If another
spell already changes the same attribute, only the stronger one works, and the text says so. Dying
doesn't end them, as in retail.

Each of these spells also shows its effect once on whoever put the item on, right after the client
hears that the item is worn, and everyone near sees that. It's also there if a stronger spell already
works. Its color is the spell's own, and how strong it looks depends on the
spell's level. Impenetrability shows a white one on the item itself, of which only the wearer's client
is told. Taking an item off, its mana running out, and entering the world with it on show nothing.

Hieromancer's Orb has three spells. Focus Self VI works, and adds 35 points while someone holds the
orb. Willpower Self VI and War Magic Mastery Self VI don't work yet. Players see all three when
they examine it, and they use its mana, a point every 20 seconds while someone holds it. They need a War Magic of 200, which examining
shows. With less, the character holds the orb anyway, but the player reads "Your War Magic is too
low to use that item's magic.", and it uses no mana. What it adds to Mana Conversion needs
neither, as in ACE. Jaleh's Chain Shirt has three spells that don't work yet:
Impenetrability V, and two that protect from fire and cold.

Single items can have other spells too, such as the [magic items](#magic-items) that monsters leave. These work on whoever wears or holds the item: auras such as
Blood Drinker, Defender and Hermetic Link, Armor Self, protections such as Fire Protection Self, and those that make a
skill better, such as Mana Conversion Mastery Self. Banes and Impenetrability work on the item. All of them have to be spells
that the server has. In the captures, an axe's aura also worked on its holder: "War Axe cast Aura of Blood Drinker Self I on you".

The trinket's spell, Augmented Understanding II, gives 4% more experience for kills and from NPCs.
The fraction is cut off, so 125,000 become 129,999, and the text about what an NPC gave shows the
higher number. In a fellowship, it only counts for the kills of whoever wears the trinket, and then
all fellows share the higher number. Patrons get their part of it too. Using a skill gives no more
than without it, and neither does what vassals pass up to the character. All of this is as in the
captures, apart from what patrons get, which is as in ACE.

The Great Mana Charge from the [chest in Holtburg](#chests) fills up mana again, up to 1,000
points. Players use it on themselves for everything that they wear, or on a single item. One item
after another gets as much as it can hold, so the last one can get less. The client says which
items got some, and how much they still need. The charge is gone then, even if some of it was
left. If nothing needs mana, players keep it. The spells of an item that had run out of mana only
work again when the player puts it on again. Items that are part of a trade get none.

What's [not known](#mana-stones) about filling items is listed with the mana stones.

### Mana stones

Monsters [leave](#random-treasure) Minor and Lesser Mana Stones. An empty one takes the mana of an item,
and gives it to others later:

| Stone | Part of the item's mana that it gets | Chance that it breaks when it gives it |
|---|---|---|
| Minor | 10% | 2.5% |
| Lesser | 25% | 5% |

- **Draining:** players use the empty stone on an item with mana that they have. The client asks them first
  whether to destroy that item. Then the item is gone, and the stone has its part of the mana, rounded down.
  This never breaks the stone, and needs no skill.
- **Giving:** a full stone works like a mana charge, on the player or on a single item. After
  that, it's empty, also if the items needed less, unless it breaks: then it's gone. If nothing needs mana, it stays full.
- **Looks:** full stones glow in the pack, and the client knows by that whether to ask. Examining a stone
  shows both numbers, how much mana it has, and what it's for: that text is another one when it's full.
- **Stacks:** the stone takes the mana of one, such as a Holtburg Portal Gem, which has 50, and the rest stay. That's
  as in ACE. The captures only show a single Facility Hub Portal Gem that somebody drained. It has 70, and a Minor
  stone got 7.
- An item without mana, or one that's part of a trade, stays as it is, and so does the stone.
- Full stones keep their mana when they're dropped, given away, traded, sold or left in a corpse.

The values are those of the captures and of ACE, and the texts are from the captures. There, stones took mana
810 times. In 733 of the 735 cases where the item's mana was known, they got exactly this part of it. The other
two items had been examined some time before. Of 34 full Minor ones, none broke, and of 104 Lesser ones, two.

Left out for now:

- **The four stronger mana stones.** Retail had them, and the captures show them more often than the two here. But
  they only drop from tier 2 on, and monsters here only have loot of tier 1. All of them weigh 50, as the two here do:

  | Stone | Class | Part of the mana | Chance to break | Value | Broke in the captures | Lowest tier in ACE |
  |---|---|---|---|---|---|---|
  | Mana Stone | 2435 | 60% | 10% | 1,000 | 4 of 55 | 2 |
  | Moderate | 27330 | 120% | 15% | 2,500 | 10 of 87 | 3 |
  | Greater | 2436 | 200% | 20% | 5,000 | 34 of 176 | 4 |
  | Major | 27328 | 300% | 25% | 7,500 | 113 of 410 | 5 |

  To add them, each needs a row in `items/definitions.rs`, with its icon and model from the captures, and something that
  leaves or sells it: the loot of higher tiers, with the chances of ACE's `ManaStoneWcids.cs`. What stones do needs no change.
- **The other seven mana charges:** Tiny, Small, Moderate, High, Superb, Titan and Massive. In the captures, they always broke, as
  the Great one does. Nothing here leaves or sells them. Each needs a row too, with how much mana it has.
- **Items that can't be drained,** which retail calls Retained. The client refuses these by itself, and so does ACE's server.
  Nothing here is Retained. Once something is, its definition has to say so, and the server has to refuse it.
- **Other things called mana stones,** such as the Aetheria, Adjanite, Aligned, Enchanted and Unstable ones. They aren't in
  the counts above, and nobody has looked into what they do.

Not known, as no capture shows it:

- **In which order worn items are filled.** One is full before the next one gets any, but the order isn't that of
  their IDs, their slots or their mana. This matters when the mana isn't enough for all. Here, it's the order in which the server has them.
- **Draining an item that somebody wears.** None of the 810 were worn. As in ACE, it works here.
- **Items with so little mana that the stone gets none.** The least that a stone got was 7 points. Here, the item is
  gone, and the stone stays empty.
- **A full stone or charge on an item that's full.** Nothing happens here, and the text is ACE's.

### Spells on armor

Two spells of Item Enchantment make armor better for half an hour. Impenetrability I adds 20 to its armor
level, and Blade Bane I adds 0.111 to how well it protects from slashing. This is from
retail captures of January 2017, unless it says otherwise.

- **On oneself:** the spell works on everything that the caster wears of armor and clothes, and on a
  shield. Each item shows the effect, and the player reads "You cast Impenetrability I on Cloth Cap" for each.
- **On one item:** the target can also be a single piece that the caster wears or carries, or that lies on the
  ground, also if someone else dropped it. That the ground works too is from ACE (`GetTargetCategory` and
  `IsInvalidTarget` in `WorldObjects/Player_Magic.cs`). Everyone near sees the effect there.
- **On another player:** only the shield in their hand gets the spell, and they read who cast it.
  Without a shield, the caster gets the error 0x509 (`HasNoSpellTargets`), and the other player 0x50A
  (`YouHaveNoTargetsForSpellOf`): the client says that there are no appropriate targets equipped.
  It works for anyone whom the player may help, see Casting spells [above](#in).
- **Cost:** 10 points of mana, and 2 more for each piece that someone wears, if the target is a player.
  The numbers are from the client's data, and that those of another player count too, although only the
  shield gets the spell, is from ACE.
- **Several spells:** as for those on characters, only the strongest of a sort works, also if the item has
  one itself. So Impenetrability I does nothing for the Pathwarden armor, and the player reads that.
- **Examining** the item shows the higher level or protection in green, for everyone, and lists the spell as active.
- **In fights,** a piece protects as well as examining says, but its factor for one kind of damage never counts for
  more than 2 or less than -2, as in ACE.
- **Who sees it:** everyone near sees the effect on what's in someone's hands. For
  items in packs and on the body, only the owner and the caster do. In the captures, 127 of 1,450 casts by others
  showed an effect on an item. That this was the shield is our guess.
- **The end:** the owner reads "The spell Impenetrability I on Cloth Cap has expired.", with a sound.

The time belongs to the item, and is stored with it. While someone carries the item, it goes by as long as they're in the
world. The captures only show that much. The rest is from ACE, commit `5929bee4`: the time goes on
with the next owner (`WorldObjects/Managers/EnchantmentManager.cs`, `HeartBeat`, called from
`WorldObjects/Container_Tick.cs` and `WorldObjects/Creature_Tick.cs`), on the ground
(`WorldObjects/WorldObject_Tick.cs`), and in chests, corpses and what houses store (`WorldObjects/Container_Tick.cs`).
There, ACE stops it while the landblock isn't loaded. This server has no loaded or dormant landblocks, so
the time always goes on, whether or not someone is near. Nobody is told when a spell ends there.

What's still missing: the other levels and the banes for other kinds of damage work the same, so they're left
out. In ACE, items that someone else offers in a trade can be targets too.

The scrivener for Item and War Magic near Holtburg sells both scrolls. The spells on an item are in its
`own_values`.

### Spells that harm items

Three spells of Item Enchantment make something worse for a minute, mostly what a monster or another player holds.
The numbers are from the client's data. The texts and effects are from retail captures of January
2017, unless it says otherwise.

| Spell | On | What it does |
| --- | --- | --- |
| Brittlemail I | The shield | 20 less armor level |
| Blood Loather I | The weapon | 2 less damage |
| Lure Blade I | The weapon or wand | 0.03 less of what Melee Defense is multiplied by |

- **The target** can be whoever holds the item, or the item itself, as in most of the 48 captured casts. Of two
  weapons, the one in the right hand gets the spell, unless the caster selected the other one: that's from ACE.
- **Whose items:** those of monsters, and those of players whom the caster can attack, see Casting spells
  [above](#in). It counts as a fight. As in ACE (`IsInvalidTarget` in `WorldObjects/Player_Magic.cs`), players can also
  harm a single item of their own, or one on the ground, whoever dropped it, but not everything that they wear at once.
- **Without such an item,** both read the same errors as for [spells on armor](#spells-on-armor).
- **Resisting:** the caster reads "Buckler resists your spell", with the name of the item, and the sound comes
  from the item. That the Magic Defense of whoever holds it counts is from ACE. What players wear can resist their own spell. Items in
  packs or on the ground never resist.
- **Who sees it:** the item shows the effect to everyone near. The other player reads who cast it, such as "Ari
  cast Blood Loather I on your Dagger". That text came 162 times in the captures, 113 of them for these three
  spells at any level. ACE sends the same.
- **In fights,** a weapon never does less than no damage, and the better one of two weapons counts for Melee
  Defense, only in a fighting stance. Both are from ACE. For bows, it's the damage of their arrows, before the bow
  multiplies it.
- **Examining** shows the lower number, but not in green.
- **The end** is as for spells on armor.

Of the monsters here, only the Small Shadow Child holds a weapon, its bow. The spells on it are
gone when the server starts again, as those on monsters themselves are. Players can't examine the bow.

What's still missing: the other levels, and Turn Blade, Leaden Weapon, Hermetic Void, Spirit Loather and the lures for each
kind of damage, as they work the same. The spells don't work on things to throw, as items in stacks can't
have any. The scrivener for Item and War Magic near Holtburg sells the three scrolls.

### Damage rating

Players do 5% more damage with whatever they fight with: weapons for the hands, bows, crossbows and what
they throw, and the bolts of War Magic and Void Magic, also those that the Staff of Frost casts, and also
against other players. ACE says that it's the mastery of a kind of weapon, which at the end of retail everyone
had for every kind. Bare hands don't have it, and neither do monsters. Both are from ACE.

- **Bolts:** new characters did 16 to 32 with those of level I in the captures, but hardly ever 20, which is
  just 5% more than 16 to 31, rounded down.
- **Weapons:** six characters did more in the captures than everything else that we know of explains. How much
  more isn't sure, see the [ACE differences](ace-differences.md#less-certain).
- **Curses** have 5% of their own, see Void Magic, and don't get this too.
- **Weakening Curse I** takes a point off, and so leaves 4%, or 100 / 101 of the damage with bare hands.
- **Skill** in War Magic or Void Magic adds nothing to the damage of a bolt, as in the captures. It still counts for
  curses.
- **Rounding:** what a player's bolt does is rounded down after the wand, as is what a critical hit adds. Both
  together are rounded down again after these 5%, and to the nearest number after the target's resistance. That gives
  just what two characters did with bolts of level VII, in four captures. A monster's bolt is rounded once, to the
  nearest number, as in ACE. Hits with weapons are rounded up once, at the end.
- **Weak bolts and wands:** as it's rounded down, what a wand adds only counts once it's a whole point. The 2% of
  the Searing Orb, also with the 1% of Aura of Spirit Drinker Self I, are less than that for Acid Stream I, so
  that spell does no more with them than with another wand.

### Volleys and blasts

Flame Volley and Flame Blast throw three bolts of flame at once, like those of Flame Bolt. Retail had them from
level III on, for each of the seven kinds of damage. Levels III and VI are the examples here: VI is what the
captures show best, with 92 and 142 requests to cast them, and III is what players can get.

- **Volleys** fly side by side, 1.2 m apart, and all as fast. **Blasts** spread: one flies at the target, and one
  at 45 degrees to each side of it. All of them start at once, about 0.665 m in front of the caster, and with the
  rotation of the middle one, as in the captures.
- **Each bolt** is on its own: it can be resisted, do another amount of damage or be a critical hit, and the
  player reads a text for each. At level III, a bolt does 15 to 31 points of damage, and at VI 34 to 69, and 5%
  more, see [Damage rating](#damage-rating).
- **Whom they hit:** the one in the middle hits the target. The outer ones hit the first monster in their way, or
  player whom the caster can harm, as those of Corruption I do, see [Void Magic](#void-magic). How far they reach to
  each side is their own size: 0.15 m for lightning, 0.1 for flame and shock waves, and less for smaller ones. So a
  target that stands alone gets one bolt, and the others burst after 5 seconds. That's how it was in the captures
  too, unless they hit a wall first.
- **Casting:** they take the mana and the components of other spells of their level: 15 mana, a Copper Scarab and
  three tapers for III, and 30 mana, a Pyreal Scarab and four tapers for VI. They use them up more often than bolts
  do, and are a bit harder to cast. Volleys reach 15 m and blasts 30, and both 0.5 m more for each point of skill
  at level III and 0.2 m at VI, but never more than 75 m.
- **Scrolls:** the Journeyman Scrivener of War Magic near Holtburg sells both of level III, as in the captures, and
  monsters leave them now and then. Those of level VI are only from the operator: elsewhere, vendors sold them.

Left out are the other six kinds of damage and the other levels, which work the same. Those of levels VII and VIII
throw five bolts, which the server could do already. Rings, which fly in all directions, and walls, which are
several rows of bolts, aren't here.

### Void Magic

Players can cast Nether Bolt I, Nether Streak I and Nether Arc I. They fly like those of War
Magic, and hurt whatever they hit with nether damage: 21 to 52 points for the bolt and the arc, and 10
to 27 for the streak, and 5% more, see [Damage rating](#damage-rating).

- **Learning it:** Those who trained Void Magic start with Destructive Curse I, Corrosion I,
  Corruption I, Nether Bolt I and the Foci of Shadow, and those who specialized it also with Festering Curse I, Weakening Curse I, the streak and the arc. The Scrivener of Void Magic near Holtburg sells
  all of these, see Vendors above.
- **Monsters:** None of those here resists nether damage more or less than others. That's from ACE
  World.
- **Player Killers:** Another player takes a quarter of the damage, whatever their Strength and
  Endurance are: half as everyone takes only half of any nether damage, and half of that again
  between players. Both are from ACE. For the first, it quotes Turbine's announcement.
- **War Magic and Void Magic** get in each other's way: a spell of one fizzles if the last spell that
  worked was of the other, 3 to 5 seconds ago or less, at random each time. The player reads why. A
  spell of a third school in between helps. The spell of a wand counts too, and the wand pays for it if it
  fizzles. That's from ACE, which doesn't say where it has it from.

Destructive Curse I takes health from its target again and again for 30 seconds: 8 points about every
5 seconds, and so 56 in all. The curses of players are 5% stronger than that, here 8.4 points, which
mostly shows in several at once. It was so for all 7 captured ones that nothing else made stronger, but
for none of a monster's. ACE has it for whoever fights with a kind of weapon they've mastered, which at the end of retail
was any kind. Other attacks have it too, see [Damage rating](#damage-rating).

- **When:** on the beat on which the health of the target comes back. The last tick is the first one
  after the end of the curse. Then the client hears that it ended, as in 3,575 of 3,576 captured cases.
- **What players see and read:** everyone near sees an effect at each tick. The target reads "You
  receive 4 points of periodic nether damage.", without whose curse it is. The caster reads nothing.
- **Players** lose half. Hits in melee, shots and bolts do more damage to someone with curses, and so do ticks on
  players: 1% for each 8 points that the curses take at a tick, before that half. For ticks on players, that
  fits the captures. The rest is only from ACE, also that ticks on monsters, and spells that take health
  directly, such as Harm Other I, don't do more.
- **The same curse again** replaces the old one, whoever cast that, and starts its time over. The beat
  stays as it was.
- **It goes on** when its caster leaves or dies, as in 224 of 224 captured cases, and after a portal
  or a recall. It also goes on while its target logs off,
  as in the captures: 4 ticks in 3 logoffs. Once they're gone, it waits until they come back, as other spells do.
  The 20 seconds that someone stands frozen after a fight with another player count too, which is only from ACE. A Gem of
  Stillness ends it at once, see [Dispels](#dispels).
- **Kills:** a monster that dies from it counts for the caster as any other: for experience, quests,
  contracts and who can loot the corpse. As with any other kill, that corpse has no name on it if they're gone. In the captures, nearly nobody read that they killed it, so casters don't here. A
  player who dies from it doesn't read who did it, and the others read "Bo died!". Whoever took the most
  health from a Player Killer still counts as the one who defeated them, as in ACE, and their name is on the
  corpse, even if they're gone. But the line for everyone has no name: " has defeated Bo!", as in the captures.
- **Player Killers:** casting it counts as a fight, but its ticks don't, so nobody has to wait for its end
  before they can recall. It does nothing to someone who isn't a Player Killer anymore. Both are
  from ACE.

Corrosion I is a curse that flies to its target like Nether Bolt I. It does no damage when it hits, but
then takes 19 points about every 5 seconds, four times, and so 76 in all, and 5% more as above. The rest is as for
Destructive Curse I. What's different:

- **Skill** beyond the spell's power makes it stronger, by a tenth of a percent for each point, and so do wands for
  nether, half as much against players. In the captures the skill does that. For the wands, it's from ACE.
- **When it hits:** the target can resist it then. Otherwise the caster reads "You cast Corrosion I on
  Drudge Skulker" and the target "Ari cast Corrosion I on you", with no other effect than the bolt's own.
- **Several curses** on someone have their ticks together, and a player reads one text with the sum. A
  curse only replaces one of the same kind, so Corrosion and Destructive Curse go on side by side.

Corruption I throws three bolts like that of Corrosion at once: one at the target, and one at 45 degrees to each
side of it. All of them have the rotation of the middle one, as in the captures. Each curses whoever it hits
with 8 points about every 5 seconds for 30 seconds, made stronger as for Corrosion. The angles are those of
16 captured casts, where often several targets were hit.

- **The outer bolts** hit the first monster in their way, or player whom the caster can harm, at the
  moment when they start. They reach 0.25 m to each side, their own size, as in the captures. They fly through
  everyone else. The same target can also be hit twice, which only starts the time over.
- **If there's nobody,** they burst after 5 seconds, however fast they are, as in the captures. As the server knows
  no walls, they fly through those until then. All of them are as fast as the first, which is slow if its target is near.

Festering Curse I and Weakening Curse I take no health themselves:

- **Festering Curse I** makes healing weaker for 30 seconds: someone gets 100 / 105 of the health. From potions and food,
  that's rounded down, such as 23 points rather than 25 from a Potion of Healing, as in all 12 captured cases at
  higher levels. For healing kits, spells that heal and the health that Drain Health Other brings its
  caster, it's from ACE, and rounded to the nearest number as there, such as 43 points rather than 45. It changes neither
  stamina nor mana, nor the health that comes back by itself or that Stamina to Health Self gives.
- **Weakening Curse I** makes its target's hits, shots and bolts weaker for 15 seconds, by a point of their
  [damage rating](#damage-rating). What it does is only from ACE.
- **Both** can be resisted, work on monsters and other players, reach 20 meters, and end with their time, with no
  tick. The effects that everyone near sees are those of higher levels in the captures.

What's missing: a Weakening Curse on the caster doesn't make their curses weaker, as it does in ACE. At level I, that would be
less than a tenth of a point for each tick. Left out are the other levels, as they work the same.

### Item requirements

| Item | What someone needs |
| --- | --- |
| Lugian Axe | 250 in Heavy Weapons without spells |
| Jaleh's Chain Shirt | 170 in Leadership, where spells count |
| Renegade Hauberk | A strength of 200 without spells |
| Greater Celdon Shadow Girth | Level 30 |

Only the operator can hand these out. All four were like this in retail captures of January 2017.
Players see "Wield requires" and what it is when they examine the item: their client makes that
text. If they try to wield it anyway, they read "The Lugian Axe can't be wielded", without a
reason, and the item stays where it was. That's what retail sent in all 6,429 cases, also for
levels, which have an error of their own in ACE. None of these was for an item that's clearly in a corpse
or chest: gromnie-server treats those like carried ones. An item can need up to four things, and all of
them count. In the captures, that was so for up to three.

It only matters at the moment when someone puts the item on. Whoever loses what they need, such as
when a spell ends, keeps wearing it, until they take it off. The captures have one clear case of that:
someone put on an orb only thanks to a spell, and still held it after dying ended that spell. It's the
same in ACE.

What an item's spells need is something else: Arcane Lore, and sometimes another skill. Without
it, characters wear the item, but its spells don't work, see [Spells on items](#spells-on-items).

Left out: skills that have to be trained or specialized, vitals, attributes where spells count,
kinds of creatures, armor for one heritage, items for their owner only, item spells that need a
heritage or a rank in an allegiance, and requirements for using items. The refusal is only as in
retail for requirements: in the captures, the client was also told where the item is after some other
refusals, such as those of attuned items, which gromnie-server doesn't do.

### Changing skills and attributes

Players can change what they chose for their character. It takes a gem, which is used up. The maintainer approved this
on 2026-12-31 with these examples, and only the operator can hand them out for now:

| Gem | Class | What it does |
|---|---|---|
| Summoning Gem of Enlightenment | 49484 | Specializes Summoning, for 4 credits |
| Summoning Gem of Forgetfulness | 49481 | Lowers it from specialized to trained, or from trained to untrained |
| Gem of Lowering Strength | 22942 | Nothing alone |
| Gem of Raising Coordination | 22943 | Nothing alone |
| Strength To Coordination Gem | 23070 | Moves 10 points from Strength to Coordination |

- **Two gems make one:** using either of the two attribute gems on the other makes the third, as in [basic crafting](#in). It
  needs no skill and never fails.
- **The question:** using a gem asks first, such as "This action will transfer 10 points from your Strength to your
  Coordination." After a no, nothing changes, and the gem stays. Someone who doesn't answer within 30 seconds reads "You waited
  too long to answer the question!", and it's as after a no.
- **Specializing** needs the skill trained, enough credits, and at most 70 credits in specialized skills, where tinkering and
  salvaging don't count. The experience stays in the skill, which has more ranks for it, and starts 10 points higher.
- **Lowering** gives back all the experience in the skill, and the credits of that one step. A skill that's lowered from
  specialized is trained without any ranks. Lowering it again gives the rest of the credits back.
- **Attributes** only change in the part that players choose at creation, from 10 to 100. What they trained with experience stays. If
  there's room for fewer than 10 points, fewer move, though the question still says 10.
- **Worn items:** it's refused if the player wears or holds something whose [requirements](#item-requirements) they'd no longer meet.
  They're told that after the yes, and the gem stays.
- **Other refusals** come at once, without a question. The player reads why, and the gem stays.
- **After a yes, all of it is checked again.** If the question isn't true anymore, the gem was offered in a trade or is gone, or the
  player died, nothing changes. The change and the gem that's used up are stored together or not at all.
- **Health, stamina and mana** above a new, lower maximum fall to it at once.
- **Summoning:** a [golem](#summoning) that's out when its owner lowers the skill stays until its time is over. The essence asks for
  the skill whenever it's used, so without it, the owner can't send the golem away either. That follows from the rules for essences.
  No capture shows it.

**From retail captures** of January 2017: 112 such questions, 61 about skills and 51 about attributes. All were answered, two of them with no, after
0.49 to 13.55 seconds. 49 transfers, 48 specialized skills and 11 lowered ones are what the texts, the order of the messages, the ranks, the credits and the
experience here come from. So do 9 refusals for a skill that wasn't trained or too few credits, and 2 for a worn item, both of the same
player: their arrows needed a Fletching skill that the transfer would have made too low. Six transfers before that went through with
the same arrows.

**Not in the captures:**

- **The 30 seconds** are ACE's limit, as the maintainer decided. Retail's was longer than 13.55.
- **Worn items when a skill is lowered:** that the same rule holds as for attributes is our reading. ACE has another one, see
  [`ace-differences.md`](ace-differences.md).
- **From ACE:** the 70 credits, the refusals at 10 and 100 points and their texts, that fewer than 10 points can move, and that Olthoi can't use these gems.
- **A skill that's already untrained:** the text is the client's, and ACE uses it for that.

What's left out, with what we know about the temples, is in [`left-out.md`](left-out.md#changing-skills-and-attributes).

### Augmentations

Players can buy something with the experience that they haven't spent, which their character keeps for good. It
takes a gem too, which is used up. The maintainer approved this on 2026-12-31 with these two examples, and only the
operator can hand them out for now:

| Gem | Class | Cost | What it does | How often |
|---|---|---|---|---|
| Might of the Seventh Mule | 29268 | 1,000,000,000 | The character can carry 20% more | 5 times |
| Enduring Enchantment | 29271 | 4,000,000,000 | Spells that do the character good stay when it dies | Once |

- **The question:** using a gem asks first, such as "This action will augment your character with Might of the
  Seventh Mule and will cost 1,000,000,000 available experience." No, no answer within 30 seconds, and what's
  checked again after a yes are as for [gems that change skills](#changing-skills-and-attributes). The experience,
  the augmentation and the gem that's used up are stored together or not at all.
- **Only the experience that's left** goes down. The total, the level and the skill credits stay.
- **Everyone near** sees an effect on the character and reads "... has acquired the Might of the Seventh Mule
  augmentation!" Nobody can see by examining someone which ones they have. Their own client shows them in the panel
  about the character.
- **Refusals:** with too little experience, or if the character has all that it can have, the player reads why, and
  the gem stays.
- **Might of the Seventh Mule:** for each point of strength, a character can carry 150 burden units without slowing
  down, and 30 more with each of these gems. The most that it can carry at all is three times that, wherever it gets
  things: from the ground, corpses and chests, other players, trades, vendors, NPCs and crafting. The client works
  out by itself how much slows the character down.
- **Enduring Enchantment:** when the character dies, the good spells that someone cast on it go on. Harmful ones
  end, also curses of Void Magic. As for everyone, the spells of worn items and cooldowns stay, and so does the
  vitae, which gets worse. The player reads "Your augmentation prevents the tides of death from ripping away your
  current enchantments!" It doesn't work if a player killed a [Player Killer](#in), who then loses all of them, but
  it does for Player Killers Lite.

**Trying them** takes 9 billion experience for all six gems. The operator can [give it](#giving-experience), and
take the augmentations away again, on the server's command line and not in the game:

```bash
gromnie-server give-experience "Their Character" 9000000000
gromnie-server give-item "Their Character" "Might of the Seventh Mule"
gromnie-server reset-augmentations "Their Character"
```

- **There's no refund:** a reset only takes the augmentations away, all of them.
- **Whoever carries too much then** keeps it. They can move it around, drop it and give it away, but can't get more
  until they have less than what they can carry.
- **While the server runs,** it works too. If the character buys something at the same moment, either that counts
  first or the reset does, and nothing is lost. If they're in the world, have them leave and enter it again, as
  their client still shows the augmentations.

**From retail captures** of January 2017:

- **Buying:** 57 gems of 17 kinds, 9 of them Might of the Seventh Mule and 2 Enduring Enchantment. All were answered
  with yes, after 0.54 to 8.64 seconds, and all worked. The texts, the costs and the order of the messages come from
  there.
- **How many:** 4,366 logins had up to 5 Mules and never more than one Enduring Enchantment.
- **Dying with Enduring Enchantment:** we know the spells for 162 such deaths, and all players read the text. The
  client is told that harmful spells end in 129 deaths of characters who had some, and not in 32 without any. One
  death doesn't fit: the client was told although we found no harmful spell. We do as in the other 161.
- **Killed by a player:** all 30 whom Player Killers Lite killed kept their good spells. All 21 whom Player Killers
  killed on Darktide lost all of them, without the text. The gem says the same.

**Not in the captures:**

- **From ACE:** both refusals, that the experience is checked first, the 30 seconds, and that three times the
  capacity is the most.
- **How much 20% is:** 30 burden units for each point of strength is what the client, ACE and GDLE have. The gem
  only says 20%.

What's left out, with what we know about the trainers, is in [`left-out.md`](left-out.md#augmentations).

### Cloaks

The maintainer approved cloaks on 2026-12-31, with these two examples. Players can wear, see, hide and examine them, they
gain levels, which make a skill better, and they sometimes help when their wearer is hit.

**Where players get them:** Shopkeeper Renald the Elder in Holtburg sells both, for 67 and 61 pyreals. That's a stand-in until
[monsters leave them](#cloaks-as-loot-later). In the 150 captured windows, he had no cloak of his own. In three of them he had a
Chevron Cloak, which a player had sold him. His cloaks are ordinary new ones: with a highest level of 1 and 750,000,000
experience, like 418 of 419 such cloaks that monsters had left, and with the value of a captured one of the same kind, 49 and 45.
So they're below level 1, and do nothing until their wearer has earned another 250,000,000.

| Cloak | Class | Effect | Set |
|---|---|---|---|
| Cloak | 44840 | Takes some of the damage of a hit away | Melee Defense |
| Chevron Cloak | 44850 | Casts Cloaked in Skill | Melee Defense |

- **Levels:** a cloak has a highest level from 1 to 5, which its icon shows. The client works out its level from its
  experience: level 1 takes 1,000,000,000, and each further level twice as much as the one before, so level 5 takes
  31,000,000,000 in all.
- **Gaining experience:** while someone wears it, it gets all experience that they get for kills, also their share of
  what fellows kill, and for quests. Nobody gets less for that. What they get for using skills doesn't count. In the captures, 256 of 263 worn
  cloaks had more after their wearer had earned something, and in 85 cases we know exactly what counted. Of 4 in a pack, none
  had more. It goes on when the character is at the highest level, and ends at the cloak's highest level.
- **What else doesn't count:** experience from vassals, what the operator gives with `give-experience`, and shares
  of what fellows get for using skills. All three are only from ACE (`GrantXP` in `Player_Xp.cs`).
- **Reaching a level:** the player reads "Your Cloak has increased in power to level 2!", and everyone near sees an effect.
  If it reaches several levels at once, only the last one is named, as in ACE. Nothing tells the player that it has more experience: they see
  that when they examine it.
- **The set:** from level 1 on, the cloak casts Weave of Invulnerability I to V on whoever wears it. That's 2 more in Melee Defense for
  each level, from the moment that it's on or reaches the level until it's off. It uses no mana, and needs no Arcane Lore.
- **Who can wear it:** characters of level 30, 60, 90, 120 or 150, by the cloak's highest level. In the captures, that
  was so for 2,408 of 2,666 cloaks. The others needed level 180, and nearly all of those also had a rating, which ours
  don't.
- **Seeing it:** a cloak has no colors of its own and covers nothing else. Retail only changed the five parts of the
  body that are the cloak.
- **Hiding it:** the option works like the one for the helmet, and each leaves the other alone. Hidden cloaks are
  still worn, and do everything that others do.
- **Examining it** shows all of that, also the effect. The client adds the text "This cloak has a chance to
  reduce an incoming attack by 200 damage." itself.
- **Spells for armor** don't work on cloaks, and cost nothing more for someone who wears one. A cloak protects from nothing. All captured cloaks had a resistance of
  9999 to magic, for which ACE has that rule.

**The effects:**

- **How often:** the chance is 5% for each level of the cloak, times the share of their highest health that a hit takes. With a cloak
  of level 5, a hit that takes a fifth of it has a chance of 5%. A hit for more than all of it counts as all, so it's never more than 25%. Below level 1, nothing happens. **This is our own
  estimate**, which the maintainer approved, as nobody knows retail's formula. For 103,153 captured hits it
  predicts 229 effects, and there were 233. But two players account for 122 of these, and hits that took 0.5% to 1% made cloaks
  take damage away 30 times instead of 17. 27 of all 30 effects by hits that small were those of one player, so we kept the
  simple form. All of it is in `chance` in `cloaks.rs`. There's no wait between two effects: in the captures, some came in the same second.
- **What counts as a hit:** melee, arrows and the like, and ticks of [curses](#void-magic), with what they take after armor, shields and
  resistances. Critical hits count too.
- **Spells that take health at once** never set Cloaked in Skill off, and the other effect a tenth as often as other hits. That tenth is
  our own estimate too, from only 3 effects. All three are certain, as the spell did 0 points in the same moment, but they're too few to tell
  kinds of spells or casters apart. ACE treats spells like any other hit.

  | In the captures | Hits | Effects | Predicted by the 5% |
  |---|---|---|---|
  | Melee and missiles, both effects | 103,153 | 233 | 229 |
  | Ticks of curses, both effects | 407 | 12 | 8 |
  | Spells, with a cloak that casts a spell | 3,362 | 0 | 58 |
  | Spells, with a cloak that takes damage away | 1,418 | 3 | 30 |

  That's not from how captures show spells: both effects have texts of their own, and apart from those 3, none came in the same moment
  as a spell, other than with a weapon's hit.
- **Less damage:** up to 200 less, and up to 100 if a player did it. In the captures, 120 of 122 hits were down to nothing, one
  was from 261 to 61, and one from 162 to 62, most likely by a player. ACE has the same 100. The wearer reads "Your cloak reduced the damage from 261 down to 61!" and then
  about the hit with what's left. Nobody else is told. It can save someone from dying, as it did once in the captures. For ticks of curses, both numbers
  are those before the wearer's resistance, as in the captures. If only some of the curses are a player's, it's 100 for the whole tick, as no capture shows that.
- **Cloaked in Skill:** all skills are 20 better for 20 seconds, on top of what other spells do. Everyone near sees an effect and reads "The cloak of Ari weaves the magic
  of Cloaked in Skill!". If it comes again meanwhile, the 20 seconds start anew, and it's still 20. A hit that kills doesn't set it off.
- **The order** differs a little for Cloaked in Skill: the client hears of the hit first, as the spell has to be stored. In the captures,
  the spell came first.

In the captures, every class came with every effect and set. Here, the class decides, as there are only two.

**For operators:** both kinds are new, so [import looks](#looks) again and restart the server. Without that, nobody
sees cloaks on those who wear them, and a Chevron Cloak on the ground has no pattern. Everything else works. To hand out
another one than the vendor has, with a highest level of 3 and as much experience as level 1 takes:

```bash
gromnie-server give-item "Their Character" "chevron cloak" --values "value=4508;material=5;workmanship=9;max_level=3;item_experience=1000000000"
```

Without values, it's like one from the vendor. With a higher highest level but no `item_experience`, it has none, as 1,289 of 1,292 of
those that monsters had left. That's also how to give a cloak experience, as
`give-experience` only gives it to the character.

**What's stored:** a kill takes no more writes with a cloak than without. The character's stats count all experience for kills and
quests (`item_experience`), and a worn cloak has the count from when someone put it on (`since_experience`). The difference is
what it gained, and it's added when the cloak comes off, also when it stays in a corpse. A cloak that its wearer keeps when they die goes on as before. So nothing is lost or counted twice if the character leaves or dies, or the cloak changes hands. That's also so for a kill that isn't
stored yet in that moment: it counts for the cloak that was worn then.

A cloak that someone has worn since before this was added gains nothing until they take it off and put it on again.

What's left out is in [`left-out.md`](left-out.md#items-and-mana).

#### Cloaks as loot, later

Monsters and chests leave no cloaks yet. The maintainer put that off on 2026-12-31 and wants it later: it's
[phase 9](roadmap.md#9-cloaks) of the roadmap. This is what we know for it.

- **The rolls are there already:** 1% of [magic items](#magic-items) are a cloak (`CLOAKS` in `treasure.rs`), with all treasure types that we have.
  Such a roll leaves nothing. The 1% is ACE's, and we didn't check it against the captures.
- **Where they were:** 1,820 cloaks in corpses of 298 kinds of monsters. 1,711 of them were examined, and all numbers below are
  about those.
- **Highest level by tier:** the tier is that of the monster's name in ACE World. Left out are 56 that nobody examined, and 470
  whose monster's name has several tiers there, or none. The last column is what ACE has (`CloakChance.cs`). It fits roughly, but tier 2 had more
  of level 2 than ACE's, and the 5 better ones in tier 1 don't fit at all: perhaps some names have another tier than in retail.

| Tier | Level 1 | 2 | 3 | 4 | 5 | ACE, from level 1 on |
|---|---|---|---|---|---|---|
| 1 | 99 | 4 | 1 | | | 100% |
| 2 | 43 | 9 | | | | 99%, 1% |
| 3 | 28 | 25 | 4 | | | 44%, 55%, 1% |
| 4 | 124 | 182 | 9 | | | 44%, 55%, 1% |
| 5 | 17 | 100 | 121 | 2 | | 4%, 40%, 55%, 1% |
| 6 | 18 | 141 | 232 | 1 | | 4%, 30%, 65%, 1% |
| 7 | 15 | 46 | 61 | 2 | 1 | 0%, 45%, 50%, 4%, 1% |
| 8 | | 2 | 7 | | | 0%, 45%, 50%, 4%, 1% |

- **Effect by highest level:** ACE gives all of them the same chance at every level, which is wrong. No cloak of highest level 1 or 2 had a ring.

| Highest level | Cloaks | Less damage | Cloaked in Skill | Shroud against magic | Melee | Missiles | One of eight rings |
|---|---|---|---|---|---|---|---|
| 1 | 419 | 169 | 122 | 55 | 41 | 32 | 0 |
| 2 | 686 | 249 | 254 | 72 | 48 | 63 | 0 |
| 3 | 589 | 148 | 151 | 43 | 56 | 29 | 162 |
| 4 | 14 | 0 | 0 | 5 | 1 | 3 | 5 |
| 5 | 3 | 0 | 0 | 1 | 0 | 0 | 2 |

- **Sets:** 35, with 19 to 82 cloaks each. Melee Defense had 37. ACE gives each the same chance.
- **Looks:** the eleven classes were about as common as each other: 254 to 320 of each, counting all cloaks that anyone saw. They're
  Cloak (44840), Chevron Cloak (44849 to 44852), Bordered Cloak (44853), Halved Cloak (44854 and 44855), Trimmed
  Cloak (44856) and Quartered Cloak (44857 and 44858).
- **Experience:** 418 of 419 with highest level 1 had 750,000,000, and the other one more. 1,289 of the other 1,292 had none.
- **The rest, for highest level 1:** materials 4 to 8 (118, 75, 39, 81 and 106 cloaks), workmanship 1 to 10, mostly 3 to 8, and
  a value from 38 to 5,627, half of them from 91 to 734. We have no formula for the value yet.
- **To decide then:** what a roll for a Shroud of Darkness or a ring leaves, as the server has neither spell. For
  [magic items](#magic-items) with a missing spell, it's nothing, so that the others are as likely as in retail.
- **The vendor,** Shopkeeper Renald the Elder, stops selling cloaks then.

## In, but not built yet

The maintainer approved these on 2026-12-26, and on 2026-12-27
spells on items, weapons for two hands and one weapon in each hand. On 2026-12-28 came
portal magic, spells of all higher levels, more Item Enchantment, Void Magic, dispels, items
that cast a spell when they're used, lockpicking for chests and doors (see [Locks](#locks)), and
skill and level requirements for items. On 2026-12-29 came services of vendors, NPCs that turn, wave
and nod, quests that want more than one item at once (done), portals that only open after a quest (done), promissory
notes (done, see [Trade notes](#trade-notes)), vendors that resell (done, see [What players sold to vendors](#what-players-sold-to-vendors)) or take other currencies (done, see [Vendors that take something else](#vendors-that-take-something-else)), one imbue, dyes for armor, and Summoning.
The imbue works already, see [Crippling Blow](#crippling-blow), and so do the dyes, see [Dyes for armor](#dyes-for-armor).
On 2026-12-30 came [tailoring](#tailoring) for armor, which works already, and on 2026-12-31
[changing skills and attributes](#changing-skills-and-attributes) and [augmentations](#augmentations), which do too. The things that players sold are the only ones that
vendors run out of: there will be no vendor with limited stock of its own.
Each is meant to work as in retail, but with one or two real examples instead of everything that retail had.
The services work already, see [Dispels](#services-of-archmage-cindrue), and so do
[NPCs that turn](#npcs-that-turn-and-make-gestures).
When a pull request delivers a part, it moves that part to the table above. The undecided
parts need the maintainer first.

| Mechanic | What's in | Undecided |
| --- | --- | --- |
| Combat | Players fight monsters with melee weapons, bows, crossbows and thrown weapons. Bows, crossbows, atlatls, thrown weapons, weapons for two hands and one weapon in each hand work already, see above. Resistances, and the stances, sounds and blood of these fights. Bare hands, armor and shields, a first weapon, monsters that fight back, stamina that melee attacks cost, and passive regeneration of health, stamina and mana over time work already, see above. Shots always reach their target after the time that they'd take, as there's no physics. Monsters that cast and monsters that shoot work already too, see above, with one example of each: the maintainer approved both on 2026-12-27 | |
| Spellcasting | More than the spells that work already, see above: spells of level I of War Magic, Life Magic and Creature Enchantment, portal magic, and the gestures and effects of these. Spells of the higher levels, II to VIII, other than Flame Bolt, Focus Self, Imperil Other, Aura of Blood Drinker Self II to IV, and Flame Volley and Flame Blast III and VI, and vendors for the scrolls of levels V and VI. More Item Enchantment than the auras for weapons and wands, the spells on locks and armor, and those that harm weapons and shields: other spells of these kinds and their higher levels. Portal magic works already, see [above](#portal-magic). Void Magic beyond level I: all eight of its spells of that level work already, see [Void Magic](#void-magic). Dispels work already, see [Dispels](#dispels). Items that cast a spell when they're used, other than gems that cast on whoever uses them or open a portal, and the Staff of Frost, which work already | |
| PvP | Player Killers and Player Killers Lite can fight each other already, see above. Nobody gets experience for killing players | Servers where everyone is a player killer |
| Advanced crafting | Tinkering with other materials than steel, pine, granite and fire opal. The maintainer approved Weapon Tinkering on 2026-12-29, with granite, and Magic Item Tinkering for fire opal only, see [Crippling Blow](#crippling-blow). **Later:** all of that which needs materials from random loot, so the other materials for weapons, the rest of Magic Item Tinkering and other imbues (see the [roadmap](roadmap.md#loot)). Skill checks, failures and the dialog work already, see Basic crafting above, and so do [dyes for armor](#dyes-for-armor), Salvaging with steel and pine, and Tinkering with these, granite and fire opal. A single item can also have its own value, burden, color, armor level, damage, damage variance, damage modifier, speed, melee defense, attack skill, material and workmanship already, and magic: spells, the one that a wand casts, spellcraft, what these need, mana and Mana Conversion. Players see these when they examine it, and they count in fights, for vendors and when someone dies. Monsters leave such items, see [Plain items](#plain-items). A captured War Axe gave 2% melee defense and 4% attack skill: whoever fights with one like that has a Melee Defense that's 2% higher, and hits as with a skill that's 4% higher. That these multiply the skills, only in a fighting stance, and that the better one of two weapons counts for both hands, is from ACE. In the captures, players mostly evaded more often with a weapon that gives more, but they don't show by how much. Items that come in stacks can't have any. There are no recipes for Alchemy or Fletching: ACE World has none for which players could get both ingredients here. **Later:** [tailoring](#tailoring) for weapons | Augmentations, foolproof bags, dyes for anything but armor. |
| Item requirements | Requirements for using items, such as those of some gems, see [Item requirements](#item-requirements) for what works already | |
| Contracts | The rest of retail's starter contracts in Holtburg. Left out until players can do the first of their quests: contracts for sale, and Barkeeper Wilomine, who sold the three above in Holtburg | The starter contracts of the other towns. All others that count kills are out, apart from [the one for Sludge Lords](#sludge-lords-for-aun-akuarea), and so are all other contracts |
| Housing | What the [hooks](#houses) in the cottages of Evensong Settlement still lack. Everything else about these works already | Villas, mansions, apartments, access for allegiances |
| Summoning | Players can have, buy and use a Mud Golem Essence already, its golem fights monsters for them, and they can choose one of the three masteries, see [Summoning](#summoning). Our own limit, not retail's: hills, walls and trees are ignored, and pets fight monsters only inside those monsters' own circles. **Out for now:** pets that follow their owner, elemental pets, refilling essences, and essences as random loot, so those rolls keep leaving nothing | |

## Out

| Mechanic | Includes |
| --- | --- |
| Animations | Motions and stances that no mechanic above needs |
| Physics | Collision, gravity, line of sight, simulating projectiles and other objects |
| Data file patching | Sending data files to clients; the "up to date" check at login is in |
| Items and inventory | Using items other than for the mechanics above, and giving them to anyone but players and NPCs. Carrying, dropping, giving, trading, wearing, holding and examining items, examining players, and food, potions and healing kits are in |
| Monsters and NPCs | NPCs that walk. NPCs that say more than one line are only in for quests and contracts. NPCs that stand in one place and speak, vendors, simple quests, and monsters that stand still or move are in |
| Chess | The board game |
| Sounds and visual effects | All that no mechanic above needs, such as weather and portal storms (portals are in) |
