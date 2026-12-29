# Where ACE may differ from retail

A list of places where ACE, or its world data (ACE World), doesn't match what
retail servers sent. We came across them while building gromnie-server. Each one is
a **possible** bug: the captures only show some characters and places in January 2017,
and ACE may differ on purpose. Some of its options change the behavior too.

This list is for us, so that nobody copies ACE where the captures say otherwise.
Nothing in it was reported to ACE. It isn't complete, so check the
comments in the code of a mechanic too before you copy ACE.

- **Captures** are from retail servers in January 2017.
- **ACE** is commit `5929bee4`, and paths are in `Source/ACE.Server`. **ACE World** is 0.9.296.
- **PR** says where our evidence is, and what gromnie-server does instead.

**When you find another one,** add a row in the pull request that relies on it: what retail
did and how often you saw it, what ACE does and where, and the PR. If the captures are
thin, or it's from reading only, put it under [Less certain](#less-certain).

## Skills, crafting and salvage

| What | Retail, from captures | ACE | Where in ACE | PR |
| --- | --- | --- | --- | --- |
| Experience for using a skill, harder than the last use that counted | The whole amount at once: 731 of 731 heals, 74 of 74 crafts, 73 of 73 tinkers | Less if it's under 15 minutes since then. That fits 34 of the 731 heals | `Entity/Proficiency.cs` | #453 |
| The same for any other use | Nothing for 2 minutes, then a share that grows evenly until 15 minutes: 437 of 439 heals, 65 of 65 crafts, 152 of 152 locks | Nothing until 15 minutes have passed, then all of it. That fits 55, 14 and 31 of them | `Entity/Proficiency.cs` | #453 |
| Difficulty of tinkering | The same factor of 10 for every material: 127 of 127 uses fit within 1 point | 10, 11, 12, 20 or 25, depending on the material, so the chances are lower | `Managers/RecipeManager.cs`, `GetMaterialMod` | #450 |
| Value of a bag of salvage | Item's value x skill / 967.5, which fits 672 single items. 967.5 is our fit, not a published number | Divides by 387, so bags are worth 2.5 times as much. The wiki page that it cites is about the time before 2013 | `WorldObjects/Player_Crafting.cs` | #424 |
| Value of several items salvaged together | Added up before rounding: 131 of 131 | Each one is rounded | `WorldObjects/Player_Crafting.cs` | #424 |
| An item that gives more units than fit in the bag | One bag of 100, and the rest is lost: 17 of 17 | The rest goes into another bag. A comment there says that this differs on purpose | `WorldObjects/Player_Crafting.cs` | #424 |
| Salvaging with a tinkering skill that isn't trained | It counts: one character used it 45 times | It has to be trained | `WorldObjects/Player_Crafting.cs`, `GetStructure` | #424 |

## Fighting, resting and dying

| What | Retail, from captures | ACE | Where in ACE | PR |
| --- | --- | --- | --- | --- |
| Stamina while crouching, sitting and lying | Comes back 1.25, 1.5 and 2 times as fast | 2, 2.5 and 3 times. A comment there says that they're unverified | `WorldObjects/Creature_Vitals.cs`, `GetStanceMod` | #436 |
| Stamina for a swing | With the whole power bar, 2 with one weapon (burden 161 to 412) and 3 with a shield too (720 to 1,140). With a third of the bar or less, always 1 | Goes by a table of burdens, which doesn't fit | `Entity/StaminaTable.cs` | #382 |
| Endurance makes swings cheaper | 0.969 times at 100, 0.722 times at 200 (60,000 swings) | 0.896 and 0.688 times | `WorldObjects/Player_Combat.cs`, `GetStaminaMod` | #382 |
| Stamina for a shot | The same whatever the accuracy, in about 1,600 shots | Less accuracy costs less | `WorldObjects/Player_Missile.cs` | #396 |
| Backhands with a weapon for two hands | With less than half of the power bar: 13,180 of 13,210 swings with 40% to 50%, and only 55 of 31,200 with 50% to 60% | With less than 33% | `WorldObjects/Player_Melee.cs`, `GetSwingAnimation` | #465 |
| Thrusts with one weapon that can also slash once | With less than a quarter of the power bar: 3,649 of 3,649 swings with 0.15 to 0.24, and none of 1,494 with 0.265 to 0.333 | With less than 33% | `WorldObjects/WorldObject_Weapon.cs`, `ThrustThreshold` | #535 |
| Backhands with such a weapon | With up to three quarters of the power bar: 3,349 of 3,354 swings with 0.34 to 0.69, and none of 263 with 0.759 to 0.811 | With less than 66% | `WorldObjects/Player_Melee.cs`, `GetSwingAnimation` | #535 |
| Backhands with one weapon that only slashes | With less than half of the power bar: 934 of 934 swings with 0.33 to 0.489, and none of 5,863 with 0.5 to 0.568 | With less than 33% | `WorldObjects/Player_Melee.cs`, `GetSwingAnimation` | #535 |
| Weak punches with a weapon for the fists | With less than half of the power bar: 381 of 381 with 0.33 to 0.481, and none of 1,988 with 0.5 to 0.558 | With less than 33% | `WorldObjects/Player_Melee.cs`, `GetSwingAnimation` | #535 |
| What the client hears at the end of a swing whose player asked to log off meanwhile | That the attack is over, without an error: 9 of 9 times | The same with the error `ActionCancelled` | `WorldObjects/Player_Melee.cs`, `OnAttackDone` | #548 |
| Which hand is next with a weapon in each, after another click | The other one: 3,268 of 3,347 times | The right one | `WorldObjects/Player_Melee.cs`, `HandleActionTargetedMeleeAttack` | #470 |
| How fast swings are with a weapon in each hand | As fast as with one: 1.34 for a Trident, 1.48 for a Flaming Knife and 0.88 for a Morning Star, with and without a second weapon | 1.2 times as fast | `WorldObjects/Player_Melee.cs`, `DoSwingMotion` | #470 |
| Whose speed counts with two different weapons | That of the one in the right hand, for both: 1,847 of 1,850 pairs of swings | Each hand has that of its own | `WorldObjects/WorldObject_Weapon.cs`, `GetWeaponSpeed` | #470 |
| Thrusts with a weapon in each hand, if the weapons can also slash | With a third of the power bar: 982 of 983 swings of the right hand with 0.333. All 44 with 0.425 were slashes, and the only one in between, with 0.41, a thrust | With less than 33% | `WorldObjects/WorldObject_Weapon.cs`, `ThrustThreshold` | #470, #535 |
| Where Blood Shreths and Hunter Shreths hit players | Always at medium height, in 324 of 324 hits, though they made high, medium and low attacks about equally often | At the height of the attack | `Entity/DamageEvent.cs`, `GetBodyPart` | #460 |
| Damage with a fraction, when a player hits | Rounded up: 8,121 hits by one player all did 2 or 3. When monsters hit players, ACE's rounding fits | Rounded to the nearest number | `WorldObjects/Player_Combat.cs` | #308 |
| Sound of a hit on armor | That of leather, chain or metal, as the `ArmorType` of what's worn there says in ACE World. That fits about 200,000 hits on players, and hardly any don't | Always `HitFlesh1`. A comment there has the start of it | `WorldObjects/Player_Combat.cs`, `GetHitSound` | #516 |
| Hits on players that do nothing | Sparks instead of blood, in 20,468 of 20,626 hits | Blood | `WorldObjects/Player_Combat.cs`, `TakeDamage` | #516 |
| Stamina of monsters | They lose about 1 for each swing and each attack on them, and 2 for a shot, as players saw who examined Mud Golems and Small Shadow Children in fights | They never lose any. A comment there asks about it | `WorldObjects/Monster_Combat.cs` | #536 |
| When monsters with a bow take to their fists | Soon after an arrow hit something else than the player: 17 Small Shadow Children, some after their second shot, and others only after 14 | After the third such arrow | `WorldObjects/Monster_Missile.cs`, `MonsterProjectile_OnCollideEnvironment` | #536 |
| How strong the blood is | 6 x damage / (most health + 2 x health left), at most 1. That fits 38,692 of 39,000 hits on players, and 97% of the first hits on monsters | Always 1 | `WorldObjects/Player_Combat.cs`, `TakeDamage` | #516 |
| When someone cries out | When a hit would take 20% of their health without their resistance, and louder the more it is: 0.5 + half of that share. For players and monsters | When a hit takes 10% of a player's health, or 25% of a monster's, and always at full volume | `WorldObjects/Player_Combat.cs`, `TakeDamage`; `WorldObjects/Monster_Combat.cs`, `EmitSplatter` | #516 |
| Changing a weapon, shield, bow or wand in a fighting stance | The stance changes at once, and the item only when they stand like that: after the client's animations from the old stance to the peaceful one, and from there to the new one. That fits 334 of 398 changes within 0.15 seconds. Whoever takes a bow or crossbow gets an arrow ready before it's in their hand | The item changes at once, and then the stance. A comment there says that it should be in the middle of the animations | `WorldObjects/Player_Inventory.cs`, `TryShuffleStance` | #519 |
| How fast bare hands swing | As if the weapon's time were 0 | 40. A comment there marks it as a guess | `WorldObjects/WorldObject_Weapon.cs`, `defaultSpeed` | #308 |
| Putting away only the shield in a fighting stance | Straight to the stance for the weapon alone, 13 times. 10 more times no new stance was seen, and never the one for bare hands. Without a weapon, no new stance: 333 of 333 | To the stance for bare hands first, and then to the one for what's left | `WorldObjects/Player_Inventory.cs`, `HandleActionPutItemInContainer`; `WorldObjects/Player_Combat.cs`, `HandleActionChangeCombatMode` | #445 |
| Working off vitae when a gain gives back several percent | Each percent has the same price: 55 gains match exactly, 11 more are off by 1 | A new price for each | `WorldObjects/Player_Xp.cs`, `UpdateXpVitae` | #375 |
| Sound of a shot with an atlatl, or of a throw | None: 155 of 155 and 309 of 309. Bows and crossbows do have one | `ThrownWeaponRelease1` | `WorldObjects/Creature_Missile.cs`, `GetLaunchMissileSound` | #455, #458 |
| Pyreals lost at death | Half, rounded up, in 69 deaths | Half, rounded down | `WorldObjects/Player_Death.cs`, `GetNumCoinsDropped` | #367 |
| Items lost to a monster at levels 11 to 20 | Always one: 37 of 37 deaths | None or one, at random | `WorldObjects/Player_Death.cs`, `GetNumItemsDropped` | #367 |
| Items that a Player Killer loses to another one | Low levels don't protect them: up to 2 items below level 10, 1 to 3 below 20, and 4 to 6 from 40 to 49 (Darktide) | None up to level 10, one at most up to 20, and level / 20 + 0 to 2 above. Its own comments quote the other rule | `WorldObjects/Player_Death.cs`, `GetNumItemsDropped` | #405 |
| How fast bolts and streaks fly | The slower the closer the target is: 15 m/s at most for bolts, but 11.4 at 2 m, and 45 at most for streaks. That fits 30 bolts and 137 streaks. About 2,000 arcs are also slower up close, but less so | Always the most. The formula is there, but isn't used | `WorldObjects/WorldObject_Magic.cs`, `GetProjectileSpeed` | #487 |
| Rounding when a spell turns one vital into another | Half a point more is lost but not gained: 49 stamina lose 25, and 30 give 13. If there isn't room for everything, the loss is rounded down. That fits 327 of 327 casts of level I | Rounds both to the nearest even number, and the loss to the nearest if there isn't room. That fits 307 | `WorldObjects/WorldObject_Magic.cs`, `HandleCastSpell_Transfer` | #484 |
| How much a healing kit heals | GDLE's amounts fit the heals in 90 captures | Other amounts, which don't fit. A comment there says that they still have to be found | `WorldObjects/Healer.cs`, `GetHealAmount` | #346 |
| Time between dying and being back | 1.1 seconds in the middle, from 0.3 to 1.9 (84 deaths) | The whole animation and another second | `WorldObjects/Player_Death.cs` | #348 |
| What Heart Seeker does to bows, when someone examines them | The bow's attack bonus is higher and shown as better: 195 examinations of 37 bows, crossbows and the like. Whether it helps shots, the captures don't show. We follow ACE there: it doesn't, as Turbine also wrote in a letter to players in July 2002, which ACE quotes in `GetWeaponOffenseModifier` | Left out for everything that shoots | `Network/Structure/WeaponProfile.cs`, `GetWeaponOffense` | #607 |
| What Spirit Drinker does to wands without a kind of damage, when someone examines them | They get its bonus to the damage of war spells, such as 1.08 at level VIII, shown as better: 1,946 examinations of 48 wands. Whether it helps any spell, the captures don't show. We follow ACE there: it doesn't | Left out for wands that don't add to war spells by themselves | `Network/Structure/AppraiseInfo.cs` | #609 |

## Players and fellowships

| What | Retail, from captures | ACE | Where in ACE | PR |
| --- | --- | --- | --- | --- |
| Rounding when a spell gives more experience | Cuts off the fraction: 4% more than 125,000 is 129,999. That fits 7,939 kills in 138 captures, and rounding fits 37 | Rounds to the nearest: 130,000 | `WorldObjects/Player_Xp.cs`, `EarnXP` | #504 |
| Share of the experience with nine fellows | 31.1%: 465 gains fit that, and none fits 30%. The client's table has it too | 30% | `Entity/Fellowship.cs` | #416 |
| Experience that a vassal generates for its patron | 50% + 22.5% x Loyalty / 291. Loyalty first grows by days since the oath / 730 x hours played since then / 720, each at most 1, and is rounded. That fits 632 gains of 45 vassals within 2 points. In others, the shown Loyalty can be out of date, or vassals of their own add something | Always counts both times as the longest, which fits none of these gains. Doesn't round Loyalty | `Managers/AllegianceManager.cs`, `DoPassXP` | #462 |
| Experience that a patron generates out of what its vassals gave it | 5.5% x Loyalty / 291, with the same Loyalty: 1,821 of 1,845 gains, but only of 4 patrons | 16% + 8% x Loyalty / 291, with the longest times | `Managers/AllegianceManager.cs`, `DoPassXP` | #462 |
| What a vassal has passed up, after swearing again | Starts at 0 with another patron (twice), and goes on with the same one (about 12 times) | Always starts at 0 | `WorldObjects/Player_Allegiance.cs` | #462 |
| Text about what vassals earned while the patron was away | One line: "Your Vassals have produced experience points for you. Taking your skills as a leader into account, you gain X xp." (318 times) | Breaks the line after the first sentence | `WorldObjects/Player_Allegiance.cs`, `HandleAllegianceOnLogin` | #466 |
| When the patron gets that | While entering the world, before the client has loaded it, and before the allegiance update | 3 seconds after entering the world | `WorldObjects/Player_Allegiance.cs`, `HandleAllegianceOnLogin` | #466 |
| Times in the allegiance panel | How long ago the oath was, and how much of that the member was in the world | Both 0. A comment there says that they're still to do | `Network/Structure/AllegianceData.cs` | #462 |
| Inviting someone who ignores invitations | Only the text "X is not accepting Fellowship requests.", with a capital F | A small f, and an error message as well | `WorldObjects/Player_Fellowship.cs` | #427 |
| Inviting someone while an earlier invitation isn't answered | An error (0x1D, `YoureTooBusy`): 96 times for the same player, and twice for another one, who could be invited once the first had answered | Asks the other one too. For the same player, the text "X is busy.", which retail had for those who were doing something | `Entity/Fellowship.cs`, `AddFellowshipMember` | #452 |
| Time to answer an invitation to a fellowship | 15 seconds: 5 times. Then the invited player reads "You waited too long to confirm the fellowship offered by X.". Once, the inviter got an error (0x4DC) after 30 seconds instead | 30 seconds, and the invited player reads nothing | `WorldObjects/Managers/ConfirmationManager.cs` | #452 |
| Who shares loot in a fellowship | Each two who both have the option on. In 5,580 of 5,587 cases, they could open what someone else had killed within the last 8 seconds. If one of them had it off, neither read about sharing (336 joins), and 19 of 95 were refused, although some of those can have been their own kills. The flag of each member in `FellowshipFullUpdate` differs | Everyone, if whoever founded it had the option on. All members get the same flag | `Entity/Fellowship.cs`; `WorldObjects/Corpse.cs`, `HasPermission` | #517 |
| Texts about loot when someone leaves | Whoever leaves reads "X may no longer loot your kills." about those who shared with them, and "X does not have permission to loot your kills." about the others. A leader who dismisses someone reads "You no longer have permission to loot the kills of X." (41 times) | The second text about everyone, and none when dismissing | `Entity/Fellowship.cs`, `QuitFellowship`, `RemoveFellowshipMember` | #517 |
| New level of a fellow | The others read "X is now level 20!", and then the client of everyone in the fellowship, also the player's own, gets the fellow's new state (`FellowshipUpdateFellow`, of the type `UpdateStats`): about 300 times each | Only the text, so the panel goes on showing the old level | `Entity/Fellowship.cs`, `OnFellowLevelUp` | #515 |
| Examining someone who shows how often they died, but never did | Shows 0: 98 times | Leaves the number out, as the property isn't set before the first death | `WorldObjects/Player_Properties.cs`, `NumDeaths` | #425 |
| `/age` | Months, days, hours, minutes and seconds. Leaves out what's 0, except for the seconds: `1h 14m 0s`, `26mo 19d 2h 58m 14s` | Also has years and weeks, and leaves out the seconds too if they're 0 | `Network/GameAction/Actions/GameActionQueryAge.cs` | #206 |
| Running with a skill above 800 | Follows the formula, up to 3.247 times as fast: 888 run speeds above 3.205, and none of 1,284,407 was 4.5. The client gives 4.5 only at exactly 800 | 4.5 from 800 up | `Physics/Animation/MovementSystem.cs` | #225 |
| Motion for drinks | The same as for eating: 1,423 of 1,423 | One of its own | `WorldObjects/Food.cs` | #337 |
| Moving during `/pklite` | It fails if you end up too far away: 7 of 8 failures were at 5.67 m or more, and 3.68 m was near enough | Doesn't check that. Its recalls allow 8 m | `WorldObjects/Player.cs`, `HandleActionEnterPkLite`; `WorldObjects/Player_Location.cs` | #312 |
| Type of the line "X is looking for a fight!" | 0x17 | 0 (`Broadcast`) | `WorldObjects/Player.cs` | #312 |

## Messages and the world

| What | Retail, from captures | ACE | Where in ACE | PR |
| --- | --- | --- | --- | --- |
| Using a portal soon after another | Refused for up to 9.76 seconds, and it worked again after 10.17 or more. One unexplained exception, after 1.75 | Refused for 3.5 seconds | `WorldObjects/Portal.cs`, `minTimeSinceLastPortal` | #287 |
| Walking to something to use it, but not getting there | Gave up soon, half the time within 1.4 seconds of setting out, and said so with an error (0x39, `CantGetThere`): 395 uses, 168 of them of chests or corpses. Nothing opened | Waits for up to 15 seconds, and then only ends the use. A comment there says that the 15 seconds may be far from retail's | `WorldObjects/Player_Move.cs`, `MoveToChain` | #451 |
| A player who walks away from an open chest, and whose client doesn't say that it closed it | The chest stays open: 126 of 126 times that a player was 6 to 40 m away for 5 seconds or longer. Of 8 who used the same chest or corpse again after 13 to 203 seconds, all closed it with that. 5 corpses and a chest were closed after 10 to 102 seconds, and we don't know why | Closes it on its heartbeat, every 5 seconds by default, if the player is outside its use radius, and tells the client. GDLE closes it too, about 2 seconds after it first finds the player too far away | `WorldObjects/Container_Tick.cs`, `Heartbeat` | #541 |
| How long dropped items stay | 10 minutes if they're worth more than 250. Cheaper ones go sooner, in 30 seconds and one more for each pyreal of the whole stack, and up to 45 more, as the server doesn't always look (443 of 469 items that were watched from the moment they were dropped) | 5 minutes by default | `WorldObjects/WorldObject_Decay.cs` | #262 |
| Sound of dropping a part of a stack | None: 74 of 74. Whole items have one: 3,908 of 3,908 | `DropItem` for both | `WorldObjects/Player_Inventory.cs`, `HandleActionStackableSplitTo3D` | #564 |
| Who hears when someone puts on or takes off clothes | Everyone near: about 24,800 of these sounds from others came with their new look | Only the player. Others hear it for what's in a hand | `WorldObjects/Creature_Equipment.cs`, `TryEquipObjectWithBroadcasting` and `TryDequipObjectWithBroadcasting` | #564 |
| Sound of moving an item from one hand to the other | That of taking it off and that of putting it on: 6 of 6 | Only that of putting it on, and only for the player | `WorldObjects/Player_Inventory.cs`, `DoHandleActionGetAndWieldItem` | #564 |
| How long doors stay open | 5 minutes: 212 of 226 | 30 seconds by default | `WorldObjects/Door.cs` | #310 |
| Using a lockpick on something that isn't locked | It tries to lock it: 3 times that worked, and 6 that didn't | Refused with the error 0x4AF (`LockAlreadyUnlocked`) | `WorldObjects/Lock.cs`, `Unlock` | #579 |
| Stamina for using a lockpick | 2 in 717 of 787 tries, and 3 in the others | None | The same | #579 |
| Picking a lock with a resistance of 9999 | Players can try, which takes a use of the lockpick: 2 of 2, and 29 of 29 for 5000 | Refused with the error 0x4B0 (`YouCannotLockOrUnlockThat`) | The same, `IsPickable` | #579 |
| Weaken Lock on a lock with a resistance of 9999 | Works: Incantation of Weaken Lock made one 9749, the only time that the captures show it | Changes nothing from 9999 on | The same, `GetResistLockpick` | #612 |
| Examining a door or a chest that isn't locked | Shows its resistance and the chance to pick it too | Leaves out both | `Network/Structure/AppraiseInfo.cs` | #579 |
| When the account can buy a house again | Known to all of its characters: in 97 logins, one was told of a later purchase than its own, right after it had entered | Kept for each character. Another one of the account neither waits nor hears about it | `WorldObjects/Player_House.cs`, `HandleActionBuyHouse` | #472 |
| Reaching the limit of hooks in use, and getting below it | The empty hooks are hidden (15 of 15 times), and shown again (21 of 21) | Only the texts about the limit | `WorldObjects/Player_Inventory.cs`, `DoHandleActionPutItemInContainer` | #506 |
| `@house hooks on` and `off` | No text: 83 of 83 times | "Your hooks are set to visible." or "invisible" | `WorldObjects/Player_House.cs`, `HandleActionSetHooksVisible` | #506 |
| Message with a house's restrictions (0x0248) | A message of its own | Sent as an event | `Network/GameEvent/Events/GameEventHouseUpdateRestrictions.cs` | #297 |
| Time in the header of a packet that's sent again | When it was sent again: 885 of 889 | When it was first sent | `Network/NetworkSession.cs`, `Retransmit` | #511 |
| Asking the client for a lost packet | After one newer packet (1,424 times), a median of 0.2 seconds later, and then about every 0.6 seconds | After two newer ones, and at most once a second | `Network/NetworkSession.cs`, `DoRequestForRetransmission` and where it's called | #543 |
| Acknowledging while a packet of the client is missing | Never, until it came: 0 of 3,912 times, and 194 of them took more than 2 seconds | Goes on every 2 seconds with the number before the missing one | `Network/NetworkSession.cs`, `Update` | #543 |
| Adding a contract (`SendClientContractTracker`) | Both flags are 1, for deleting and for showing: 167 times | Both are 0 | `WorldObjects/Managers/ContractManager.cs` | #314 |
| The stage of a contract that counts something, at 0 | 4, as if it was counted on from there: 5 for 1, 6 for 2 and so on | 2 (`InProgress`), and then 5 for 1 | `Network/Structure/ContractTracker.cs` | #501 |
| Reason when a gift is refused | The error's number, in the refusal of the item too | `None` in the refusal of the item | `WorldObjects/Player_Inventory.cs` | #297 |
| Helping a player killer without being one | The spell is cast, and then the error 0x51 (`YouFailToAffectYouAreNotPK`), in 10 casts on a target that the capture shows to be a killer | The error 0x53 (`YouFailToAffect_NotSamePKType`) | `WorldObjects/Player_Combat.cs`, `CheckPKStatusVsTarget` | #497 |
| Casting a helpful spell on a monster | It's cast and costs mana, and then the error 0x50 (`YouFailToAffectWithBeneficialSpells`), in 11 casts | Refused at once: "X cannot be cast on Y." | `WorldObjects/Player_Magic.cs`, `IsInvalidTarget` | #497 |
| Casting a spell that's still on the character | The new one replaces the old one, whoever cast that, on the next layer: 13,065 of 13,070 casts in 1,517 captures, 2,042 of them by someone else. The client never heard that the old one ran out, 7,001 times. Spells that were there twice after login are under [Less certain](#less-certain). Spells of worn items stay beside them | Begins again on the old layer if the caster is the same. Those of other casters stay beside it | `WorldObjects/Managers/EnchantmentManager.cs`, `Add` | #625 |
| The text when a stronger spell of the same category works, and the one that's cast is still there too | "refreshing", 602 of 603 times. For items, it's mostly "but it is surpassed by", as in ACE. We do the same for locks | "but it is surpassed by" | `Entity/AddEnchantmentResult.cs` | #625 |
| Casting a dispel shortly after a fight with another player | Refused at once with the error 0x4CC (`YouHaveBeenInPKBattleTooRecently`), before the words and without a cost, 12 times | The same error, but at the end, and the mana is gone | `WorldObjects/Player_Magic.cs`, `CreatePlayerSpell` | #629 |
| What a spell costs with Mana Conversion | Two chances of their own, against (power + 50) / 2 and power + 50, as in GDLE. Each one that works multiplies the cost by a random number from 0 to 1, and it's rounded down. Fitted on 15,450 casts of 133 characters without Hermetic Link. With so much skill that both nearly always work, spells cost a quarter on average, in 76,000 casts | Chances against half of the power and the power. Both share one more random number, so that spells cost a twelfth on average with that much skill | `WorldObjects/Creature_Magic.cs`, `GetManaCost` | #529 |
| The same for a spell that fizzles | The 5 points of mana get cheaper too: 1 to 4 in 3,863 of 3,970 casts | Always 5 | `WorldObjects/Player_Magic.cs`, `CalculateManaUsage` | #529 |
| What the client is told after Lifestone Tie | The error 0x49D (`YouSuccessfullyLinkWithLifestone`), for which it has its own text: 9 of 9 | The text "You have successfully linked with the life stone." | `WorldObjects/WorldObject_Magic.cs`, `HandleCastSpell_PortalLink` | #572 |
| The same after a tie to a portal | The error 0x4A1 (`YouSuccessfullyLinkWithPortal`): 59 of 59 | The text "You have successfully linked with the portal." | The same | #577 |
| Tying to a portal with too low a level for it | Only the error 0x4AB (`YouAreNotPowerfulEnoughToUsePortal`): 2 of 2 | The same, and then 0x43D (`YouCannotLinkToThatPortal`) | The same | #577 |
| Where a summoned portal opens | 5.0 m in front of the caster: 184 of 198 | 3 m | `WorldObjects/WorldObject_Magic.cs`, `HandleCastSpell_PortalSummon` | #584 |
| A spell for an item that the target doesn't have in its hands, such as Impenetrability without a shield | The caster gets the error 0x509 (`HasNoSpellTargets`), 707 times in 21 captures, and the target 0x50A (`YouHaveNoTargetsForSpellOf`), 1,749 times in 189 captures. Most came without the words of a spell, perhaps from weapons that cast by themselves | Both read a text: "You fail to affect…" and "…fails to affect you with…" | `WorldObjects/WorldObject_Magic.cs`, `TryCastItemEnchantment_WithRedirects` | #614 |
| Who shows the effect of a spell on armor, such as Impenetrability | Only the items | The items, and the caster too | `WorldObjects/WorldObject_Magic.cs`, `DoSpellEffects` | #614 |
| What resists a spell that harms an item, such as Blood Loather | The item: the caster reads "… resists your spell" with its name, and the sound comes from it, in about 45 of 45 | Whoever holds it: the text has their name, and the caster hears the sound from themself | `WorldObjects/WorldObject_Magic.cs`, `TryResistSpell` | #616 |
| How strong the effect of a spell looks | 0 at level I, 0.6 at IV and 0.8 at V, in about 85,000 effects of all levels on casters. The other levels are as in ACE | 0.05, 0.5 and 0.6 | `Entity/SpellFormula.cs`, `ScarabScale` | #588 |
| How long the first gesture of a spell of level VI takes | A median of 1.80 seconds, in 4,208 casts | As long as in the client's motion table: 2.25 seconds | `WorldObjects/Player_Magic.cs`, `DoWindupGestures` | #588 |
| Type of the text about too little skill to learn a spell from a scroll | 7 (`Magic`): 104 of 104 | 0 (`Broadcast`) | `WorldObjects/Scroll.cs` | #572 |
| Experience for Mana Conversion | Only if the easier chance worked, as much as its difficulty: 175 for a power of 300, 25 for a power of 1 | For each cast, as much as the spell's power, but at least 25 | The same | #529 |
| Using an item again before its cooldown is over | "You cannot use that item again for 21 seconds!", with the seconds that are left, rounded up: 776 times in 131 captures | "You have used this item too recently", without the time | `WorldObjects/WorldObject_Use.cs` | #619 |
| Using a wand with a spell of its own that has too little mana for it | The error 0x4C8 (`ItemDoesntHaveEnoughMana`), and `ItemUseDone` without one: 16 times | Only `ItemUseDone` with `YouDontHaveEnoughManaToCast` | `WorldObjects/Player_Magic.cs`, `CalculateManaUsage` | #636 |
| Using such a wand in another stance than that for magic | Only `ItemUseDone` with 0x40A (`YouAreUnpreparedToCastASpell`): 27 times | Only `ItemUseDone` without an error | `WorldObjects/Player_Magic.cs`, `HandleActionCastTargetedSpell` | #636 |
| Putting on an item with too little Arcane Lore for its spells | The error 0x4C7 (`YourArcaneLoreIsTooLowToUseMagic`), just before the message that the item is worn: 1,411 times | Another error, with the name of the skill in it, after that message | `WorldObjects/WorldObject_Use.cs`, `CheckUseRequirements` | #476 |
| Putting on an item with too little of another skill for its spells | The error 0x4C9 (`YourIsTooLowToUseItemMagic`) with the name of the skill, just before the message that the item is worn: 518 of 518 times | The same error after that message | `WorldObjects/WorldObject_Use.cs`, `CheckUseRequirements` | #573 |
| Wielding an item that needs a higher level | Refused with the error 0x468 (`SkillTooLow`), as for skills and attributes: 107 of 107 times for items that only need a level. 0x420 (`LevelTooLow`) never came | Refused with `LevelTooLow` | `WorldObjects/Player_Inventory.cs`, `CheckWieldRequirement` | #573 |
| After refusing to wield an item because of what it needs | The client is told where the item still is: its container and place, and that for one on the ground it's in no container. In all 6,429 refusals, at least the container came | Only the refusal | `WorldObjects/Player_Inventory.cs`, `DoHandleActionGetAndWieldItem` | #573 |
| Putting on an item without mana left for its spells | The error 0x4C8 (`ItemDoesntHaveEnoughMana`), just before that message: 230 times | Says nothing | `WorldObjects/Player_Inventory.cs`, `TryEquipObjectWithNetworking` | #476 |
| Who is told of the effect that a worn item's Impenetrability shows on the item | Only the wearer's client. When others put on armor with an attribute spell of level II, everyone near was told of that spell's effect, about 950 times, but never of one on the item. The wearer got both | Everyone near | `WorldObjects/WorldObject_Magic.cs`, `DoSpellEffects` | #599 |
| How fast a worn item uses mana | A point every so many seconds, always a multiple of 5, and what's left of the rate is lost. With a rate of 0.049 per second, the Pathwarden Trinket used one every 25 seconds: 150 of 150 times between two examinations, leaving out those with a break. The armor's 30 seconds, where nothing is left, fit 712 of 713 | Keeps the rest for the next time, so it's one every 20.4 seconds on average | `WorldObjects/Player_Tick.cs`, `ManaConsumersTick` | #480 |
| End of the spells of an item that runs out of mana | At once, before the text about it: 79 times | 2 seconds after the text | `WorldObjects/Player_Tick.cs`, `HandleManaDepleted` | #490 |
| Sharing a mana charge among what someone wears | One item is full before the next one gets any: in 43 of 43 uses that weren't enough for all, only one item wasn't full after it | Gives each the same share | `WorldObjects/ManaStone.cs`, `HandleActionUseOnTarget` | #486 |
| The text about how much mana it gave | Always the whole charge: 25 of 25 times when the items needed less | Only what the items took | The same | #486 |
| Using it when nothing needs mana | "No wielded items require mana.": 2 times | "You have no items equipped that need mana." | The same | #486 |
| Using it on something without mana | "You can't use a Mana Stone on that!": 16 times | Says nothing | The same | #486 |
| Answer when the client asks about an item (0xF6EA, `ObjectSendForceObjdesc`), as it does when one that it knew is described as being somewhere else | The message that creates the item (0xF745) again, as the item is then: 50 of 50 times right after such a description, two of them about creatures. Never the other message, in about 13,000 questions. Nothing about what the player didn't see | Only its look (0xF625, `ItemObjDescEvent`), of anything anywhere | `WorldObjects/Player.cs`, `HandleActionForceObjDescSend` | #520 |
| Plural of a name that has none in the data | Always adds an "s", also to "The Story of the Lost Sisters" | Adds "es" after some endings, and nothing after "th" | `ACE.Common`, `StringExtensions.Pluralize` | #273 |
| Text for an item that a vendor doesn't take | "This item cannot be sold." if no vendor buys it, 49 of 49 that were examined, and "The item is unsellable." if this vendor doesn't buy that kind, or it has no value, 20 of 20 | "The X is unsellable." with its name for the first two, and "The X has no value and cannot be sold." A comment there says that the names are on purpose | `WorldObjects/Player_Commerce.cs`, `VerifySellItems` | #522 |
| Whom the failure of a sale is about | The vendor: 119 of 119 | The player | `WorldObjects/Player_Commerce.cs`, `HandleActionSellItem` | #522 |
| Order in which sold items leave the player | The last one first: 424 of 427 sales of several items | The first one first | The same | #522 |

## ACE World

| What | Retail, from captures | ACE World | PR |
| --- | --- | --- | --- |
| Damage modifier of the Training Shortbow | 0.8, in 63 examinations on 5 servers | 1.0 | #396 |
| Damage modifier of the Light Training Crossbow and the Training Atlatl | 0.8, in 10 and 13 examinations on 5 servers | 1.0 | #455 |
| Burden of the Light Training Crossbow and the Training Atlatl | 300 and 100, in the same examinations | 850 and 400 | #455 |
| Icon of that crossbow | 0x060015B6 | 0x060015AD | #455 |
| Health of the two scriveners of Item Magic outside the building south of Holtburg | 150: 63 of 63 examinations | 40 | #584 |
| How often a Small Shadow Child leaves a Dark Speck | 7 of 45 corpses, on 2 servers | 1 of 100 | #555 |
| What the Pathwarden Robe is made of | Hits on it sounded like metal: 370 of 370, on 4 servers | Cloth | #516 |
| Attacks of the plain Dagger | Only the double slash and double thrust | Also single ones | #421 |
| Healing kits of new characters who specialized Healing | 2 Handy Healing Kits, and 1 for those who only trained it | Always 1 (`starterGear.json`) | #530 |
| Scarabs and tapers of new characters | 5 and 25, however many schools of magic they know | As many again for each school | #530 |
| Food of new characters | An apple for Sho, a Viamont Toast for Viamontian, two loaves of bread for Gearknights, none for Lugian and Undead, and bread for the others | Bread for everyone | #530 |
| Burden of the Training Stick | 100: 14 of 14 | 400 | #535 |
| Icon and look of the Training Dirk | Icon 0x06002901 and clothing table 0x10000415 | Those of the Training Dagger, 0x060015D4 and 0x10000147 | #535 |
| Size of the Training Ken, Dabus and Budiaq | That of their model: 112 of 116, 5 of 5, and the only Budiaq | 1.1, 1.2 and 1.2 times as large | #535 |
| Description of the Training Handwraps | "Basic handwraps forged in…" | "A basic handwraps forged in…" | #535 |
| How to use the Training Knife, Bastone and Handwraps | A full stop at the end | None | #535 |
| Look of the Training Spadone | A palette of its own (0x04001D6C): 38 of 38 | Only a base palette | #520 |
| Look of the Pathwarden Token | Other textures and another part than its model has: 309 of 309 | Plain | #520 |
| Bow of the Small Shadow Child | 17 of 38 had a Yumi, with arrows of class 47057 | No bow, and no such arrow | #417 |
| What the Royal Guard near Holtburg asks for | Two spaces after each sentence: 8 of 8 | One space | #469 |
| Bolts of the Mud Golem Sludge Lord | Shock Wave II twice and Acid Stream II once, and none of level I | Shock Wave II, Shock Wave I and Acid Stream I, but no Acid Stream II | #494 |
| Mana and stamina that come back to Mud Golems | 1 mana, and 2 or 3 stamina, about every 5 seconds in fights | 2 and 5 | #536 |
| What players read after killing a Mud Golem Sludge Lord for Aun Akuarea | "You must kill 5 to complete your task." | The limit of the quest is 11 | #501 |
| Time of that bow | 0: every child with one reloaded that fast | 20 | #417 |
| Whether vendors buy potions | Appraisals of the Stamina Potion said nothing about it, 23 of 23, but those of the four starter foci said that they can't be sold | Neither the three potions nor the foci can be sold | #479 |
| What the scrolls of level I say | Texts of their own, with the numbers of the spell | "When learned, this spell…", with other numbers for some | #479 |
| What Swift Killer adds, as clients are told | Points above 0: 10 at level I to 80 at level VIII. They make weapons faster all the same | Points below 0, such as -10 | #607 |

## Less certain

The captures are thin here, or something else could explain the difference.

| What | Why we think so | ACE | PR |
| --- | --- | --- | --- |
| Ties and recalls to portals soon after going through a portal | Some captured recalls worked 8.0 to 9.5 seconds after the caster had been teleported, when a portal could still have refused them. No capture shows a refusal, and we didn't check whether it was a portal that had teleported them. We refuse nobody for that | Refuses them for 3.5 seconds, as portals do there (`CheckUseRequirements` in `WorldObjects/Portal.cs`) | #577 |
| The chance to pick a lock that players see who didn't train the Lockpick skill | 21% for a resistance of 50, as for a skill of 6 or 7, with coordination from 10 to 290. Some had more, perhaps from spells | As for a skill of 0, plus augmentations and spells (`WorldObjects/Entity/CreatureSkill.cs`), so 18% | #579 |
| Using a wand with a spell of its own with too little Arcane Lore for it | The error 0x4C7 (`YourArcaneLoreIsTooLowToUseMagic`), and `ItemUseDone` without one, but only two or three times. It's the same error as for putting an item on | The error 0x4C9 (`YourIsTooLowToUseItemMagic`) with the name of the skill (`CheckUseRequirements` in `WorldObjects/WorldObject_Use.cs`) | #636 |
| When monsters call others of their kind | Only when they're attacked while calm: then 14 of 24 others within 8 m came within 0.3 seconds. When a monster only noticed someone who was clearly further away from the other one, 10 of 50 came as fast. In the Cave of Alabree, a Hunter Shreth noticed players first 6 times, and none of the three Blood Shreths next to it came along | Also when they notice someone (`WorldObjects/Monster_Awareness.cs`, `WakeUp`) | #523 |
| The same spell from another caster | Often "surpassing" itself: 5,689 texts such as "X cast Minor Focus on you, surpassing Minor Focus". The player's own spells always "refresh" themselves, 125,274 times. Why others' did either isn't known for sure. When a player cast a spell that another player had cast before, it was "refreshing" in 36 of 36 texts, with a layer of its own | Always says "refreshing" | #482 |
| Having the same spell several times after login | Apart from three spells that last a day, 93 were there twice, against 23,389 that had replaced others. Of 2,537 lists with Blackmoor's Favor, one of those three, 176 had it 2 to 64 times, all cast by the character itself. They don't show how that came about: using the gem again replaced the newest one, as far as the captures show. If there were several, the older ones stayed, 5 of 5 times. gromnie-server never has two casts of one spell, and characters who have them from before lose all but the new one | Keeps one for each caster (`Add` in `WorldObjects/Managers/EnchantmentManager.cs`) | #625 |
| Fellows whose levels grow apart | In one capture, a leader and a fellow still shared when they were 11 levels apart | Decides again at each new level | #416 |
| How Leadership grows with vassals | By 30% x vassals / 4 (at most 1) + 70% x the average days / 730 x the average hours / 720 of their oaths. That fits 10 patrons, but 30% and 70% are our fit, not published numbers | By vassals / 4 x both times, which always count as the longest | #462 |
| Where new characters start in Sanamar | Only seen twice, both at another place than ACE World's two | About 2 m and 100 m away from there | #284 |
| Where arrows start and what they aim at | Those of spells fit the captured shots, nearly all at medium height | Other points than for spells | #396 |
| Items alone that give more than 100 units of salvage | Inferred: the rest was lost when a bag was too full, but no capture shows items alone | Fills another bag | #424 |
| What shoes do to kicks | The captures neither confirm nor contradict ACE: examining shoes shows no damage, and none of the kicks are by someone known to wear plain shoes. But by ACE's rule, shoes make kicks weaker than bare feet do | Damage of the shoes' own replaces the 2 of bare feet (`GetBaseDamageMod` in `WorldObjects/Player_Combat.cs`). Shoes, Slippers, Leather Boots and Viamontian Laced Boots have 1 in ACE World | #547 |
| How fast thrown weapons fly | 237 Throwing Daggers mostly had 15 to 23 m/s, and some up to 49. It seems to depend on who throws them | Always 20 m/s | #458 |
| Damage of bare hands | The captures fit about 2.4 to 2.7 at most | 2 | #308 |
| When players are walked up to a chest or corpse | Retail sent a walk even to players who were nearly near enough already: at 2 m, the limit is sharp to about 5 cm | Seems to do it less often | #429 |
| How long a corpse stays that's empty from the start and that nobody opens | The Chicken's were always empty. Six of them stayed for 18 to 39 seconds, and others were gone sooner, perhaps after someone else had looked | 15 seconds (`EmptyDecayTime` in `WorldObjects/Corpse.cs`) | #555 |
| Items in corpses of tier 1 | 3.1 on average in 521 corpses, and hardly any tableware | Its rules give 3.5, with more jewelry and tableware | #412 |
| How many lost packets a server asks for at once | From reading only: the client of 2015 refuses a list of more than 114, and it would ignore the request. Retail servers asked for 60 at most in the captures of four servers | Up to 115 | #543 |
| Gems in the middle of a jump | They work. One capture shows it, for another gem that opens a portal (class 43020): it was used 0.31 seconds after a jump, and its gateway opened on the ground, 5 meters ahead of where the character was before the jump. Nothing was seen for other gems, but ACE has one rule for all | Refuses them with 0x4EB (`YouCantDoThatWhileInTheAir`; `Gem.ActOnUse` in `WorldObjects/Gem.cs`) | #630 |
