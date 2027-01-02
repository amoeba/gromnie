# gromnie-server: protocol messages

Every message in the protocol, by the mechanic it belongs to. The mechanic
decides whether a message is in scope: see [`mechanics.md`](mechanics.md) for
the decisions and what each status means.

To look up a message, search this file for its name. Names are the ones in
asheron-rs's `C2SMessage`, `GameAction`, `S2CMessage` and `GameEvent` enums
(0.3.3), which also have the opcodes. Each message is listed once for each kind.

| Kind | Direction | Carried in |
| --- | --- | --- |
| C2S | Client to server | Its own message |
| Action | Client to server | `OrderedGameAction` |
| S2C | Server to client | Its own message |
| Event | Server to client | `OrderedGameEvent` |

## Supported

The server handles or sends these today, as far as the mechanic needs them.
Carrying items also uses `LoginPlayerDescription`, `MovementPositionEvent`,
`QualitiesPrivateUpdateInt`, `ItemCreateObject`, `ItemDeleteObject`,
`CommunicationTextboxString`, `CommunicationWeenieErrorWithString` and `EffectsSoundEvent`, which are
listed under World entry, Seeing players, System messages and Teleport and training effects. The options to accept
gifts, to ignore or accept all invitations to fellowships, to share loot in them, and to ignore trade requests, use `CharacterPlayerOptionChangedEvent` and
`CharacterCharacterOptionsEvent`, which are listed under Chat channels. So do the options to show
the helmet and the cloak, which also use `ItemObjDescEvent`, charging at what the player attacks, and options that only matter to the client, which
are only stored: see `options.rs`. Player trade
also uses the messages about items, and `CommunicationWeenieError`. NPCs also use
`ItemCreateObject` and `ItemDeleteObject`, `CommunicationHearDirectSpeech` from
Tells, and the messages of Examining players. When they turn to a player, they use
`MovementSetObjectMovement` and `MovementPositionEvent`, and only the first one when they make a gesture or turn back. Monsters use `ItemCreateObject`,
`ItemDeleteObject` and the messages of Examining players too. Monsters that chase
or pass the time use `MovementSetObjectMovement` and `MovementPositionEvent`. Monsters that cast use these
two, `CommunicationTextboxString`, `EffectsPlayScriptType`, `EffectsSoundEvent` and the messages of bolts, see below.
Their drains also use `QualitiesPrivateUpdateAttribute2ndLevel`. Monsters that shoot use
`MovementSetObjectMovement`, `EffectsSoundEvent`, the messages of arrows, see below, and those
of Wearing and holding items for the bow and arrow in their hands. Fights with
monsters also use `MovementSetObjectMovement`, `MovementPositionEvent`, `EffectsSoundEvent`,
`EffectsPlayScriptType` and `QualitiesPrivateUpdateInt`, monsters that die use
`QualitiesPrivateUpdateInt64`, the corpses of players use
`CommunicationTextboxString` and the messages of Carrying items, vitae uses
`MagicUpdateEnchantment`, `MagicRemoveEnchantment`, `QualitiesPrivateUpdateInt`,
`CommunicationTextboxString`, `EffectsSoundEvent` and `LoginPlayerDescription`, and the option to repeat
attacks uses the same messages as the one to accept gifts. The spellbook and spell bars also use
`LoginPlayerDescription`, which is the only message that tells clients about the bars.
Scrolls also use `InventoryUseEvent`, `ItemUseDone`, `MovementSetObjectMovement`,
`CommunicationTextboxString`, `EffectsPlayScriptType`, and the messages of Carrying items.
Casting spells also uses `QualitiesPrivateUpdateSkill`, `ItemUseDone`, `CommunicationWeenieError`,
`CommunicationWeenieErrorWithString`,
`CommunicationTransientString`, `CommunicationTextboxString`, `CommunicationHearSpeech`,
`MovementSetObjectMovement`, `EffectsPlayScriptType`, `EffectsSoundEvent`,
`CombatChangeCombatMode`, `CombatHandleVictimNotificationEventOther` and
`QualitiesPrivateUpdateAttribute2ndLevel`, and those of Carrying items and
`QualitiesPrivateUpdateInt` for the components. Bolts also use `ItemCreateObject`,
`ItemSetState` and `ItemDeleteObject`. Retail also sent `MovementPositionEvent` for bolts in flight, which we
don't: 32,178 of 70,245 bolts of flame in the captures (46%) got at least one, mostly when they came to another
cell. Spells that last also use `LoginPlayerDescription`.
Spells on armor and those that harm items also use `ItemAppraise` and `ItemSetAppraiseInfo`.
Recalling with a spell also uses the messages of Recall commands.
Summoning a portal also uses `ItemCreateObject` and `ItemDeleteObject`.
Summoning a pet with an essence uses `InventoryUseEvent`, `QualitiesUpdateInt` for the charges, `ItemCreateObject`, `ItemDeleteObject`,
`MagicUpdateEnchantment` for the cooldown and `ItemUseDone`, and `CommunicationWeenieError`, `CommunicationWeenieErrorWithString`,
`CommunicationTransientString` and `CommunicationTextboxString` when that doesn't work.
Players examine pets with `ItemAppraise` and `ItemSetAppraiseInfo`, and select them with `CombatQueryHealth` and
`CombatQueryHealthResponse`, as with monsters.
Pets that fight use `MovementSetObjectMovement`, `MovementPositionEvent`, `EffectsSoundEvent` and `EffectsPlayScriptType`, as monsters do,
but no texts and none of the combat events.
Masteries of Summoning use `QualitiesPrivateUpdateInt`, `CommunicationTextboxString`, `LoginPlayerDescription`, and the messages of NPCs that ask with yes or no.
Bows, crossbows, atlatls and thrown weapons also use the messages of Wearing and holding items, those of Fighting monsters in melee
apart from `CombatTargetedMeleeAttack`, `MovementSetObjectMovement`, `InventoryPickupEvent`,
`CommunicationWeenieError`, `EffectsSoundEvent` and `EffectsPlayScriptType`, and those of
Carrying items for the arrows that are left. Arrows also use `ItemCreateObject` and
`ItemDeleteObject`.
Books are opened with
`InventoryUseEvent` and `ItemUseDone` too, which are listed under NPCs.
Portals use those two and the messages of Examining players as well,
`EffectsPlayerTeleport` from Recall commands, `MovementPositionEvent`, and
`CommunicationWeenieError` to say why they refuse someone, such as a quest that they have to do first.
Signs, doors and houses also use those two, `ItemCreateObject`, `ItemSetState`,
`QualitiesUpdateBool`,
`ItemDeleteObject`, `MovementSetObjectMovement` and the messages of Examining players.
Buying a house also uses the messages of Carrying items, `QualitiesPrivateUpdateInt`,
`CommunicationTextboxString`, `CommunicationWeenieError` and
`CommunicationWeenieErrorWithString`, and moving someone out of one those of Recall
commands.
Lifestones use the same messages as doors, `EffectsSoundEvent`,
`CommunicationTextboxString`, `QualitiesPrivateUpdateAttribute2ndLevel` from Fighting
monsters in melee, and `CommunicationWeenieError`.
Altars use the same messages as lifestones, `QualitiesUpdateInt` for a player's new status, and
`CommunicationWeenieErrorWithString` for someone who has to wait for another player.
Chests use the same messages as doors and corpses, `InventoryUseWithTargetEvent`,
`EffectsSoundEvent`, `CommunicationTextboxString`, `CommunicationTransientString` and those
of Carrying items.
Locks use the same messages as chests, `QualitiesUpdateInt` for the uses of a lockpick,
`QualitiesPrivateUpdateAttribute2ndLevel`, and those of Skills for the experience.
Recall commands also use `MovementSetObjectMovement`, `CommunicationTextboxString`,
`QualitiesPrivateUpdateAttribute2ndLevel` and `CommunicationWeenieError`.
Vendors use `InventoryUseEvent` and `ItemUseDone` as well, `EffectsSoundEvent`, and the messages of Carrying
items and Examining players. For services, they also use `MovementSetObjectMovement`,
`MovementPositionEvent`, `MagicDispelMultipleEnchantments`, `CommunicationTextboxString`, `EffectsPlayScriptType`, and
`QualitiesPrivateUpdateAttribute2ndLevel` when a vital drops because a spell ended. Simple quests also use `InventoryUseEvent`, `ItemUseDone`,
`CommunicationTextboxString`, those of Carrying items, `CommunicationHearDirectSpeech` from Tells,
`QualitiesPrivateUpdateInt64` from Attribute training, `CommunicationWeenieError`,
and `CommunicationWeenieErrorWithString` if an NPC doesn't take something.
NPCs that ask with yes or no use `CharacterConfirmationRequest`, `CharacterConfirmationResponse` and `CharacterConfirmationDone`. Wearing
and holding items also uses `LoginPlayerDescription`, `ItemCreateObject` and
`ItemObjDescEvent`, `EffectsSoundEvent`, and the messages of Carrying items. Cloaks use the same, `ItemAppraise` and
`ItemSetAppraiseInfo`, and `CommunicationTextboxString`, `MagicUpdateEnchantment`, `MagicDispelEnchantment` and
`EffectsPlayScriptType` for their levels, the spells of their sets and their effects, and `MagicRemoveEnchantment` when Cloaked in Skill ends. Changing skills and attributes uses `InventoryUseEvent`,
`CharacterConfirmationRequest` and `CharacterConfirmationResponse` with the types `AlterSkill` and `AlterAttribute`,
`CharacterConfirmationDone` and `CommunicationTextboxString` if nobody answers, `QualitiesPrivateUpdateSkill`,
`QualitiesPrivateUpdateAttribute`, `QualitiesPrivateUpdateInt`, `QualitiesPrivateUpdateInt64`, `CommunicationWeenieErrorWithString`,
`ItemUseDone`, and the messages of Basic crafting and Carrying items. Augmentations use the same
with the type `Augmentation`, but not those about skills and attributes, and also `CommunicationWeenieError`,
`EffectsPlayScriptType` and `LoginPlayerDescription`, and `MagicPurgeBadEnchantments` at death. Basic crafting also uses
`ItemUseDone`, `CommunicationTransientString`, `MovementSetObjectMovement`,
`CommunicationWeenieError`, and the messages of Carrying items. Its option to see the
chance first uses the same messages as the one to accept gifts, and
`LoginPlayerDescription`. Salvaging also uses `CommunicationWeenieError` and the messages of
Carrying items. Tinkering also uses all messages of Basic crafting, and
`QualitiesUpdateString` and `ItemUpdateObject` from Signs, doors and houses. Dyes use the same
messages as Tinkering without `QualitiesUpdateString`, and `QualitiesUpdateInt` for the color and the armor level. Tailoring uses those of Basic crafting,
`QualitiesUpdateInt`, `QualitiesUpdateBool`, `QualitiesUpdateDataId`, `QualitiesUpdateFloat`, `QualitiesUpdateString`
and `ItemUpdateObject`. Items also use `ItemAppraise`
and `ItemSetAppraiseInfo`, which are listed under Examining players. Spells on items also use
these two, `CommunicationWeenieError`, `CommunicationWeenieErrorWithString` if a skill is too low,
`CommunicationTextboxString`, `EffectsSoundEvent`,
`QualitiesUpdateInt` when a mana stone begins or stops to glow,
`MagicUpdateEnchantment` and `EffectsPlayScriptType` when the spell of a worn item begins,
`QualitiesPrivateUpdateAttribute2ndLevel` when a vital drops because such a spell ends, and the
messages of Wearing and holding items. Item requirements also use `InventoryGetAndWieldItem`,
`CharacterServerSaysAttemptFailed`, `ItemServerSaysContainId`, `QualitiesUpdateInstanceId`,
`ItemAppraise` and `ItemSetAppraiseInfo`. Items that give a
contract use `InventoryUseEvent`, `ItemUseDone`, the messages of Carrying items, and for their
cooldown those of gems. Gems that cast a
spell use `InventoryUseEvent`, `ItemUseDone`, `MagicUpdateEnchantment`, `MagicRemoveEnchantment`,
`MagicDispelMultipleEnchantments`, `CommunicationWeenieError`,
`CommunicationTextboxString`, `CommunicationTransientString`, `EffectsPlayScriptType`,
`EffectsSoundEvent`, `LoginPlayerDescription` for cooldowns that aren't over, and the messages of
Carrying items for gems that are used up. Those that open portals also use
`MovementSetObjectMovement` and the messages of Portals. Wands with a spell of their own use
`InventoryUseWithTargetEvent`, the messages of Casting spells apart from the two actions and
`CommunicationHearSpeech`, and `ItemQueryItemManaResponse`. Food and drink
uses those of items that give a contract too, and `MovementSetObjectMovement`, `CommunicationTextboxString`,
`CommunicationWeenieError`, `EffectsSoundEvent` and
`QualitiesPrivateUpdateAttribute2ndLevel`. Healing kits use `InventoryUseWithTargetEvent`,
`QualitiesUpdateInt`, `CombatHandleAttackDoneEvent`, `CommunicationTransientString`,
`CommunicationWeenieErrorWithString`, and the messages of Food and drink except for the
sound. Player Killer
Lite also uses `MovementSetObjectMovement`, `CommunicationTextboxString`,
`CommunicationWeenieError`, `EffectsSoundEvent`, `QualitiesUpdateInt`,
`LoginPlayerDescription`, `ItemCreateObject` and `ItemSetAppraiseInfo`, and for fights
`CommunicationWeenieErrorWithString` and the messages of Fighting monsters in melee,
Casting spells and Players who die. Player Killers use the same messages, and those of the
corpses of players. The option to read who was defeated uses the same as the one to accept
gifts, and `LoginPlayerDescription`. So does the one to accept permissions to loot corpses,
which also use `CommunicationTextboxString` and `CommunicationTransientString`. `/die`
also uses `CommunicationHearSpeech` and `CommunicationWeenieError`.

| Mechanic | Kind | Messages |
| --- | --- | --- |
| Sessions | C2S | `OrderedGameAction` |
| Sessions | Action | `CharacterRequestPing` |
| Sessions | S2C | `OrderedGameEvent` |
| Sessions | Event | `CharacterReturnPing` |
| Character select | C2S | `DDDInterrogationResponseMessage`, `DDDOnEndDDD`, `CharacterSendCharGenResult`, `LoginSendEnterWorldRequest`, `LoginSendEnterWorld`, `LoginLogOffCharacter` |
| Character select | S2C | `DDDInterrogationMessage`, `DDDOnEndDDD`, `LoginLoginCharacterSet`, `LoginWorldInfo`, `LoginEnterGameServerReady`, `CharacterCharGenVerificationResponse`, `CharacterCharacterError`, `LoginLogOffCharacter` |
| Character deletion | C2S | `CharacterCharacterDelete`, `AdminSendAdminRestoreCharacter` |
| Character deletion | S2C | `CharacterCharacterDelete` |
| World entry | Action | `CharacterLoginCompleteNotification` |
| World entry | S2C | `LoginCreatePlayer`, `MovementPositionEvent`, `QualitiesPrivateUpdateInt` |
| World entry | Event | `LoginPlayerDescription` |
| Seeing players | C2S | `ObjectSendForceObjdesc` (about items, answered with `ItemCreateObject`) |
| Seeing players | S2C | `ItemCreateObject`, `ItemDeleteObject`, `ItemObjDescEvent` |
| Carrying items | Action | `InventoryPutItemInContainer`, `InventoryGiveObjectRequest` (to players and NPCs), `InventoryStackableMerge`, `InventoryStackableSplitToContainer`, `InventoryDropItem`, `InventoryStackableSplitTo3D`, `CharacterAddShortCut`, `CharacterRemoveShortCut` |
| Carrying items | S2C | `ItemServerSaysRemove`, `ItemUpdateStackSize`, `QualitiesUpdateInstanceId`, `InventoryPickupEvent` |
| Carrying items | Event | `ItemServerSaysContainId`, `ItemOnViewContents`, `ItemServerSaysMoveItem`, `CharacterServerSaysAttemptFailed` |
| Corpses of monsters and players | Action | `InventoryNoLongerViewingContents`, `CharacterAddPlayerPermission`, `CharacterRemovePlayerPermission`, `CharacterClearPlayerConsentList`, `CharacterDisplayPlayerConsentList`, `CharacterRemoveFromPlayerConsentList` |
| Corpses of monsters and players | Event | `ItemStopViewingObjectContents` |
| Chests | S2C | `QualitiesUpdateBool` |
| Spellbook, spell bars and scrolls | Action | `CharacterAddSpellFavorite`, `CharacterRemoveSpellFavorite`, `CharacterSpellbookFilterEvent` |
| Spellbook, spell bars and scrolls | Event | `MagicUpdateSpell` |
| Casting spells | Action | `MagicCastTargetedSpell`, `MagicCastUntargetedSpell` |
| Casting spells | Event | `MagicUpdateEnchantment`, `MagicRemoveEnchantment`, `MagicPurgeEnchantments`, `MagicDispelMultipleEnchantments` (for spells that dispel others, also a single one) |
| Augmentations | Event | `MagicPurgeBadEnchantments` |
| Wearing and holding items | Action | `InventoryGetAndWieldItem` |
| Wearing and holding items | S2C | `QualitiesUpdateInt`, `ItemParentEvent` |
| Wearing and holding items | Event | `ItemWearItem` |
| Spells on items | Action | `ItemQueryItemMana`, `InventoryUseWithTargetEvent` |
| Spells on items | Event | `MagicDispelEnchantment` (when the spell of a worn item ends) |
| Spells on items | Event | `ItemQueryItemManaResponse` |
| Player trade | Action | `TradeOpenTradeNegotiations`, `TradeCloseTradeNegotiations`, `TradeAddToTrade`, `TradeAcceptTrade`, `TradeDeclineTrade`, `TradeResetTrade` |
| Player trade | Event | `TradeRegisterTrade`, `TradeCloseTrade`, `TradeAddToTrade`, `TradeAcceptTrade`, `TradeDeclineTrade`, `TradeResetTrade`, `TradeTradeFailure`, `TradeClearTradeAcceptance`, `CommunicationTransientString` |
| Books and inscriptions | Action | `WritingBookPageData`, `WritingBookData`, `WritingBookAddPage`, `WritingBookModifyPage`, `WritingBookDeletePage`, `WritingSetInscription` |
| Books and inscriptions | Event | `WritingBookOpen`, `WritingBookPageDataResponse`, `WritingBookAddPageResponse`, `WritingBookModifyPageResponse`, `WritingBookDeletePageResponse` |
| Local chat | Action | `CommunicationTalk`, `CommunicationEmote`, `CommunicationSoulEmote` |
| Local chat | S2C | `CommunicationHearSpeech`, `CommunicationHearEmote`, `CommunicationHearSoulEmote` |
| Tells | Action | `CommunicationTalkDirectByName`, `CommunicationTalkDirect` |
| Tells | Event | `CommunicationHearDirectSpeech` |
| Chat channels | C2S | `CommunicationTurbineChat` |
| Chat channels | Action | `CharacterPlayerOptionChangedEvent`, `CharacterCharacterOptionsEvent` |
| Chat channels | S2C | `CommunicationTurbineChat` |
| Chat channels | Event | `CommunicationChatRoomTracker` |
| Squelches | Action | `CommunicationModifyCharacterSquelch`, `CommunicationModifyAccountSquelch`, `CommunicationModifyGlobalSquelch` |
| Squelches | Event | `CommunicationSetSquelchDB` |
| AFK | Action | `CommunicationSetAFKMode`, `CommunicationSetAFKMessage` |
| AFK | S2C | `QualitiesPrivateUpdateBool` |
| Friends list | C2S | `SocialSendFriendsCommand` |
| Friends list | Action | `SocialRemoveFriend`, `SocialAddFriend`, `SocialClearFriends` |
| Friends list | Event | `SocialFriendsUpdate` |
| Fellowships | Action | `FellowshipCreate`, `FellowshipQuit`, `FellowshipDismiss`, `FellowshipRecruit`, `FellowshipUpdateRequest`, `FellowshipAssignNewLeader`, `FellowshipChangeFellowOpeness`, `CharacterConfirmationResponse`, `CommunicationChannelBroadcast` |
| Fellowships | Event | `FellowshipQuit`, `FellowshipDismiss`, `FellowshipFellowUpdateDone`, `FellowshipFullUpdate`, `FellowshipUpdateFellow`, `FellowshipDisband`, `CharacterConfirmationRequest`, `CharacterConfirmationDone`, `CommunicationChannelBroadcast` |
| Allegiances | Action | `AllegianceSwearAllegiance`, `AllegianceBreakAllegiance`, `AllegianceUpdateRequest`, `AllegianceAllegianceInfoRequest`, `AllegianceQueryAllegianceName`, `AllegianceClearAllegianceName`, `AllegianceSetAllegianceName`, `AllegianceSetAllegianceOfficer`, `AllegianceSetAllegianceOfficerTitle`, `AllegianceListAllegianceOfficerTitles`, `AllegianceClearAllegianceOfficerTitles`, `AllegianceDoAllegianceLockAction`, `AllegianceSetAllegianceApprovedVassal`, `AllegianceAllegianceChatGag`, `AllegianceSetMotd`, `AllegianceQueryMotd`, `AllegianceClearMotd`, `AllegianceBreakAllegianceBoot`, `AllegianceAllegianceChatBoot`, `AllegianceAddAllegianceBan`, `AllegianceRemoveAllegianceBan`, `AllegianceListAllegianceBans`, `AllegianceRemoveAllegianceOfficer`, `AllegianceListAllegianceOfficers`, `AllegianceClearAllegianceOfficers` |
| Allegiances | Event | `AllegianceAllegianceUpdate`, `AllegianceAllegianceUpdateDone`, `AllegianceAllegianceLoginNotificationEvent`, `AllegianceAllegianceInfoResponseEvent` |
| Allegiances | S2C | `QualitiesPrivateUpdateInt` |
| Attribute training | Action | `TrainTrainAttribute`, `TrainTrainAttribute2nd` |
| Attribute training | S2C | `QualitiesPrivateUpdateInt64`, `QualitiesPrivateUpdateAttribute`, `QualitiesPrivateUpdateAttribute2nd` |
| Movement | Action | `MovementMoveToState`, `MovementAutonomousPosition`, `MovementJump` |
| Movement | S2C | `MovementPositionEvent`, `MovementSetObjectMovement`, `MovementVectorUpdate` |
| Titles | Action | `SocialSetDisplayCharacterTitle` |
| Titles | Event | `SocialCharacterTitleTable`, `SocialAddOrSetCharacterTitle`, `CommunicationTransientString` |
| Character info | Action | `CharacterQueryAge`, `CharacterQueryBirth` |
| Character info | Event | `CharacterQueryAgeResponse` |
| Examining players | Action | `ItemAppraise` |
| Examining players | S2C | `CommunicationTextboxString` |
| Examining players | Event | `ItemSetAppraiseInfo` |
| NPCs that stand in one place and speak | Action | `InventoryUseEvent` |
| NPCs that stand in one place and speak | Event | `ItemUseDone` |
| Simple quests | Event | `CommunicationPopUpString` |
| Contracts | Action | `SocialAbandonContract` |
| Contracts | Event | `SocialSendClientContractTrackerTable`, `SocialSendClientContractTracker` |
| Seeing monsters | Action | `CombatQueryHealth` |
| Seeing monsters | Event | `CombatQueryHealthResponse` |
| Fighting monsters in melee | Action | `CombatTargetedMeleeAttack`, `CombatChangeCombatMode`, `CombatCancelAttack` |
| Fighting monsters in melee | Event | `CombatHandleAttackDoneEvent`, `CombatHandleAttackerNotificationEvent`, `CombatHandleEvasionAttackerNotificationEvent`, `CombatHandleCommenceAttackEvent`, `CombatHandleDefenderNotificationEvent`, `CombatHandleEvasionDefenderNotificationEvent`, `CommunicationTransientString` |
| Fighting monsters in melee | S2C | `QualitiesPrivateUpdateAttribute2ndLevel` |
| Bows | Action | `CombatTargetedMissileAttack` |
| Monsters that die | Event | `CombatHandleVictimNotificationEventOther` |
| Players who die | Action | `CharacterSuicide` |
| Players who die | Event | `CombatHandleVictimNotificationEventSelf` |
| Players who die | S2C | `CombatHandlePlayerDeathEvent` |
| Passive regeneration | S2C | `QualitiesPrivateUpdateAttribute2ndLevel` |
| Player Killer Lite | Action | `CharacterEnterPKLite` |
| Vendors | Action | `VendorBuy`, `VendorSell` |
| Vendors | Event | `VendorVendorInfo`, `CommunicationTransientString` |
| Basic crafting | Action | `InventoryUseWithTargetEvent`, `CharacterConfirmationResponse` |
| Basic crafting | Event | `CharacterConfirmationRequest`, `CharacterConfirmationDone` |
| Salvaging | Action | `InventoryCreateTinkeringTool` |
| Salvaging | Event | `InventorySalvageOperationsResultData` |
| Tinkering | S2C | `QualitiesUpdateDataId` |
| Tailoring | S2C | `QualitiesUpdateFloat` |
| Skill training | Action | `TrainTrainSkill`, `TrainTrainSkillAdvancementClass` |
| Skill training | S2C | `QualitiesPrivateUpdateSkill` |
| Experience for using skills | S2C | `QualitiesPrivateUpdateSkill` |
| Signs, doors and houses | Action | `HouseQueryHouse`, `HouseListAvailableHouses`, `HouseBuyHouse`, `HouseRentHouse`, `HouseAbandonHouse`, `HouseQueryLord`, `HouseAddPermanentGuest`, `HouseRemovePermanentGuest`, `HouseRemoveAllPermanentGuests`, `HouseChangeStoragePermission`, `HouseAddAllStoragePermission`, `HouseRemoveAllStoragePermission`, `HouseSetOpenHouseStatus`, `HouseBootSpecificHouseGuest`, `HouseBootEveryone`, `HouseRequestFullGuestList`, `HouseSetHooksVisibility` |
| Signs, doors and houses | S2C | `HouseUpdateRestrictions`, `QualitiesUpdateString`, `ItemUpdateObject` |
| Signs, doors and houses | Event | `HouseHouseProfile`, `HouseAvailableHouses`, `HouseHouseStatus`, `HouseHouseData`, `HouseHouseTransaction`, `HouseUpdateRentPayment`, `HouseUpdateRentTime`, `HouseUpdateHAR` |
| Recall commands | Action | `CharacterTeleToLifestone`, `CharacterTeleToMarketplace`, `CharacterTeleToPKArena`, `CharacterTeleToPKLArena`, `HouseTeleToHouse`, `HouseTeleToMansion` |
| Recall commands | S2C | `EffectsPlayerTeleport` |
| Teleport and training effects | S2C | `ItemSetState`, `EffectsSoundEvent`, `EffectsPlayScriptType` |
| Barber | Action | `CharacterFinishBarber` |
| Barber | Event | `CharacterStartBarber` |
| Barber | S2C | `QualitiesPrivateUpdateDataId` |
| System messages | S2C | `CommunicationTextboxString` |
| System messages | Event | `CommunicationWeenieError`, `CommunicationWeenieErrorWithString` |
| Admin and moderation | Action | `CharacterAbuseLogRequest`, `CommunicationAddToChannel`, `CommunicationRemoveFromChannel`, `CommunicationChannelList`, `CommunicationChannelIndex` |
| Admin and moderation | S2C | `LoginAccountBanned`, `LoginAccountBooted` |
| Admin and moderation | Event | `CommunicationChannelList`, `CommunicationChannelIndex` |

Emote animations have no messages of their own. Their text is in Local chat, and
their poses and gestures are part of `MovementMoveToState` and
`MovementSetObjectMovement`.

Neither has the logout animation. `LoginLogOffCharacter` in Character select
starts it, and it's one command in `MovementSetObjectMovement`.
Being frozen before it, after a fight with another player, is `ItemSetState`.

Walking up to things has none either. The server sends `MovementSetObjectMovement`, and
goes by the reports under Movement to find out when someone arrives. The answers are
those for what the player wanted: `ItemUseDone`, after `CommunicationWeenieError` if it
didn't happen, `CharacterServerSaysAttemptFailed`, or for a trade only the error.

## In scope, not supported yet

| Mechanic | Kind | Messages |
| --- | --- | --- |
| Seeing players | S2C | `CharacterSetPlayerVisualDesc` |
| Fellowships | Event | `FellowshipFellowStatsDone` |
| Attribute training | S2C | `QualitiesPrivateUpdateAttributeLevel` |
| Local chat | S2C | `CommunicationHearRangedSpeech` |
| Movement | Action | `MovementAutonomyLevel`, `MovementJumpNonAutonomous` |
| Movement | S2C | `QualitiesPrivateRemovePositionEvent`, `QualitiesRemovePositionEvent`, `QualitiesPrivateUpdatePosition`, `QualitiesUpdatePosition`, `MovementPositionAndMovementEvent` |
| Allegiances | Action | `AllegianceRecallAllegianceHometown` |
| Allegiances | Event | `AllegianceAllegianceUpdateAborted` |
| Player trade | Event | `TradeOpenTrade`, `TradeRemoveFromTrade` |
| Skill training | S2C | `QualitiesUpdateSkill`, `QualitiesPrivateUpdateSkillLevel`, `QualitiesUpdateSkillLevel`, `QualitiesPrivateUpdateSkillAC`, `QualitiesUpdateSkillAC` |
| Books and inscriptions | Event | `ItemGetInscriptionResponse` |
| Admin and moderation | C2S | `AdminSendAdminGetServerVersion` |
| Admin and moderation | Action | `AdvocateTeleport`, `AdminQueryPluginListResponse`, `AdminQueryPluginResponse` |
| Admin and moderation | S2C | `LoginAwaitingSubscriptionExpiration`, `AdminUnknownF7C2`, `AdminReceiveAccountData`, `AdminReceivePlayerData` |
| Admin and moderation | Event | `AdminQueryPluginList`, `AdminQueryPlugin`, `AdminQueryPluginResponse2` |
| Combat | Action | `InventoryStackableSplitToWield` (for ammunition and thrown weapons) |
| Spellcasting | Action | `MagicRemoveSpell`, `CharacterSetDesiredComponentLevel` |
| Spellcasting | Event | `MagicRemoveSpell`, `MagicUpdateMultipleEnchantments`, `MagicRemoveMultipleEnchantments` |

## Undecided

Parts of mechanics that are in scope otherwise. Ask the maintainer first.

| Mechanic | Kind | Messages |
| --- | --- | --- |
| Housing | Action | `AllegianceDoAllegianceHouseAction`, `HouseModifyAllegianceGuestPermission`, `HouseModifyAllegianceStoragePermission` |

## Out

| Mechanic | Kind | Messages |
| --- | --- | --- |
| Animations | Action | `MovementDoMovementCommand`, `MovementStopMovementCommand` |
| Data file patching | C2S | `DDDRequestDataMessage`, `DDDEndDDDMessage` |
| Data file patching | S2C | `DDDDataMessage`, `DDDErrorMessage`, `DDDBeginDDDMessage` |
| Items and inventory | Action | `InventoryGiveObjectRequest` (to anyone but players and NPCs) |
| Items and inventory | Event | `ItemAppraiseDone` |
| Chess | Action | `GameJoin`, `GameQuit`, `GameMove`, `GameMovePass`, `GameStalemate` |
| Chess | Event | `GameJoinGameResponse`, `GameStartGame`, `GameMoveResponse`, `GameOpponentTurn`, `GameOpponentStalemateState`, `GameGameOver` |
| Sounds and visual effects | S2C | `AdminEnvirons`, `EffectsPlayScriptId` |
| Sounds and visual effects | Event | `MiscPortalStormBrewing`, `MiscPortalStormImminent`, `MiscPortalStorm`, `MiscPortalStormSubsided` |

## Object properties

These carry any property of any object, so the property decides. Use one when
a mechanic that's in scope needs it, and move it to that mechanic's row above.

| Mechanic | Kind | Messages |
| --- | --- | --- |
| Object properties | S2C | `QualitiesPrivateRemoveIntEvent`, `QualitiesRemoveIntEvent`, `QualitiesPrivateRemoveBoolEvent`, `QualitiesRemoveBoolEvent`, `QualitiesPrivateRemoveFloatEvent`, `QualitiesRemoveFloatEvent`, `QualitiesPrivateRemoveStringEvent`, `QualitiesRemoveStringEvent`, `QualitiesPrivateRemoveDataIdEvent`, `QualitiesRemoveDataIdEvent`, `QualitiesPrivateRemoveInstanceIdEvent`, `QualitiesRemoveInstanceIdEvent`, `QualitiesPrivateRemoveInt64Event`, `QualitiesRemoveInt64Event`, `QualitiesUpdateInt64`, `QualitiesPrivateUpdateFloat`, `QualitiesPrivateUpdateString`, `QualitiesPrivateUpdateInstanceId`, `QualitiesUpdateAttribute`, `QualitiesUpdateAttributeLevel`, `QualitiesUpdateAttribute2nd`, `QualitiesUpdateAttribute2ndLevel` |

## Packet flags

Flags in the packet header, below the messages. They all belong to Sessions.

| Status | Flags |
| --- | --- |
| Supported | `ENCRYPTED_CHECKSUM`, `BLOB_FRAGMENTS`, `ACK_SEQUENCE`, `DISCONNECT`, `LOGIN_REQUEST`, `CONNECT_REQUEST`, `CONNECT_RESPONSE`, `TIME_SYNC`, `ECHO_REQUEST`, `ECHO_RESPONSE`, `NET_ERROR_DISCONNECT`, `RETRANSMISSION`, `REQUEST_RETRANSMIT`, `REJECT_RETRANSMIT` |
| Not used | `SERVER_SWITCH`, `LOGON_SERVER_ADDR`, `EMPTY_HEADER1`, `REFERRAL`, `WORLD_LOGIN_REQUEST`, `NET_ERROR`, `CICMDCOMMAND`, `FLOW` |
