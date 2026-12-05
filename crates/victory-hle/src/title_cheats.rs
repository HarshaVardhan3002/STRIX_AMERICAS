//! The overlay menu's Cheats tab (`VICTORY_CHEATS`, off by default;
//! `victory_gpu::overlay::feed`): story-mode cheats made by the game's own
//! functions, on the game's own update, only when the user clicks.
//!
//! Every game function and global offset used here is byte-verified at load
//! against the retail build (`CHECKS`, via `victory_loader::same_code`): if a
//! function's bytes differ on another build, only the cheats that depend on it
//! are refused cleanly.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

use victory_gpu::overlay::feed::{self, Cheat, ClothingCatalog, ClothingEntry, Outcome, VehicleEntry, WeatherEntry};

use crate::title_settings::peek;

/// `[+0xab56e38]`: the player's ped.
const PLAYER_PED: usize = 0xab5_6e38;
/// `[+0xab760c8]`: the player's (current) vehicle.
const PLAYER_VEHICLE: usize = 0xab7_60c8;
/// The id of an entity, in it.
const ENTITY_ID: usize = 0x9c;
/// Entity fixed/frozen flag byte (`bit 0 = frozen`, verified in `0x1407ecdc0`).
const ENTITY_FROZEN_BYTE: usize = 0xe8;
/// The task queue the game's cheats go to.
const PHASE: i32 = 4;

/// `+0x2e5b80(phase, closure)`: runs the closure on the game's task queue
/// `phase` (at once when the thread has no queues, or is in that phase).
const RUN_IN_PHASE: usize = 0x2e_5b80;
/// `+0xab56e40[phase]`: fallback phase table.
const PHASE_FALLBACK: usize = 0xab5_6e40;
/// Closure copy helper for a 4-byte capture.
const COPY_U32: usize = 0x13b_41f0;
/// Closure copy helper for a 12-byte capture (`ClothingItemId`).
const COPY_12_BYTES: usize = 0x0ac_0700;
/// `ret`.
const NOTHING: usize = 0x4380;

// Health / Wanted / Repair
const HEAL_GUARD: usize = 0x4e3_fa30;
const REFILL_HEALTH: usize = 0x2b8_3c90;
const HEALTH_OF: usize = 0x1a5_96c0;
const SET_WANTED: usize = 0x236_7480;
const WANTED_UP: usize = 0x236_7300;
const WANTED_DOWN: usize = 0x236_7cb0;
const WANTED_OF: usize = 0x4f6_8b80;
const WANTED_LEVEL: usize = 0x5f2c;
const REPAIR_VEHICLE: usize = 0x1d1_b1c0;
const VEHICLE_PARTS: usize = 0x505_72a0;
const REPAIR_PART: usize = 0x3d2_e580;

// Weather
const NEXT_WEATHER: usize = 0x237_20a0;
const WEATHER_SET_IMMEDIATE: usize = 0x237_1e60;
const WEATHER_FIND_BY_HASH: usize = 0x1cd_5210;
const WEATHER_COUNT: usize = 0xab4_5e80;
const WEATHER_TABLE: usize = 0xab4_5eb8;
const WEATHER_FROM: usize = 0xab4_6190;
const WEATHER_TO: usize = 0xab4_6194;
const WEATHER_LOCKED: usize = 0xab4_61ac;

// Clock / Time
const ADVANCE_CLOCK: usize = 0x301_39e0;
const SET_CLOCK_EXACT: usize = 0x1ab_9b20;
const CLOCK_UPDATE: usize = 0x151_20b0;
const CLOCK_TIME: usize = 0xab5_cdd0;
const CLOCK_PAUSED: usize = 0x7f0_28ea;

// Vehicle metadata, localization, spawning & seating
const SPAWN_VEHICLE_CHEAT: usize = 0x301_1d30;
const MODEL_LOOKUP: usize = 0x0b_f810;
const NO_MODEL: u32 = 0x3f_ffff;
const SPAWN_POOL: usize = 0xabb_e8c8;
const VEHMETA_CHECK_SPAWNABLE: usize = 0x00c_6700;
const VEHMETA_STORE: usize = 0xa92_2f30;
const METADATA_POOL_BASE: usize = 0xab8_3ec0;
const TEXT_GET_LOCALIZED: usize = 0x10f_bf80;
const VEHFACTORY_QUEUE_SPAWN: usize = 0x079_20b0;
const STREAMING_REQUEST_LOAD: usize = 0x3b2_5440;
const STREAMING_IS_LOADED: usize = 0x3b2_54c0;
const STREAMING_RELEASE_REQ: usize = 0x52d_56f0;
const SPAWN_DESC_INIT: usize = 0x528_5ab0;
const SPAWN_DESC_CLEANUP1: usize = 0x528_58d0;
const SPAWN_DESC_CLEANUP2: usize = 0x522_4170;
const GET_GROUND_Z: usize = 0x0fd_ba70;
const PLAYER_WORLD_POS: usize = 0x4f9_3c60;
const WARP_PED_INTO_VEHICLE: usize = 0x4c0_3280;
const ENTITY_DELETE_DEFERRED: usize = 0x09e_a7e0;
const RESOLVE_ENTITY_ID: usize = 0x4dd_0bd0;

// Live Clothing / Wardrobe
const PED_CLOTHING_BUCKET: usize = 0x279_9490;
const PED_GENDER_COMPONENT: usize = 0x4e5_9150;
const CLOTHING_BUILD_ID: usize = 0x1a6_78a0;
const CLOTHING_IS_LOADED: usize = 0x036_9730;
const CLOTHING_STREAM_ASYNC: usize = 0x07a_0e80;
const CLOTHING_EQUIP: usize = 0x19e_4e60;
const CLOTHING_REMOVE_ITEM: usize = 0x19e_50c0;
const CLOTHING_REMOVE_OUTFIT: usize = 0x27a_b790;
const OUTFIT_STORE_GET: usize = 0x3e4_ade0;
const CLOTHING_STORE_GET: usize = 0x026_a9e0;
const CLOTHING_GET_CATEGORY: usize = 0x3e4_ada0;
const OUTFIT_STORE: usize = 0xab5_6730;
const CLOTHING_STORE: usize = 0xab5_66c0;
const ITEM_DATABASE: usize = 0xabb_75a0;
const WARDROBE_CATALOG_DB: usize = 0xabb_8e50;
const ITEMDB_UI_LOOKUP: usize = 0x369_dd00;
const ITEMDB_ITEM_LOOKUP: usize = 0x0b1_ed80;
const ITEMDB_BUNDLE_LOOKUP: usize = 0x19a_2fd0;
const CATALOG_GET_CATEGORIES: usize = 0x3e9_b500;
/// Wardrobe catalog root keys in `WARDROBE_CATALOG_DB` (verified in `FUN_142772770`).
const CATALOG_ROOT_MALE: u32 = 0x78a1_6518;
const CATALOG_ROOT_FEMALE: u32 = 0x18a9_3c8a;
/// `CItemDatabase` UI label group types (verified in `FUN_14369dd00`).
const ITEMDB_LABEL_PREFERRED_NAME: u32 = 0x00dc_a6e6;
const ITEMDB_LABEL_NAME: u32 = 0x7318_6832;

// Cash rewards
const PLAYER_INVENTORY: usize = 0x2ed_e700;
const CASH_IN: usize = 0x2ee_6510;
const CASH_ITEM: u32 = 0x7c40_7083;
/// `+0xb1ef00(inventory, item, area)`: an item's count in an area, by a walk
/// of the area's containers with a closure (`CASH_COUNT_CALLBACK`).
const CASH_WALK: usize = 0x0b1_ef00;
/// `+0x2ecb9f0(capture, node, x)`: the count walk's callback; it looks up the
/// item's entry in the node (`CASH_ENTRY_LOOKUP`) and adds `[entry + 0x18]`.
const CASH_COUNT_CALLBACK: usize = 0x2ec_b9f0;
/// `+0x2eb6ca0(container, slot, item, x)`: an item's entry in a container.
const CASH_ENTRY_LOOKUP: usize = 0x2eb_6ca0;
/// `+0x2ec0bd0(manager, inventory id)`: the inventory's record.
const INVENTORY_RECORD: usize = 0x2ec_0bd0;
/// `[+0xa922bd8]`: the inventory manager.
const INVENTORY_MANAGER: usize = 0xa92_2bd8;
/// `+0x129270(a, b)`: whether an inventory record is live.
const INVENTORY_LIVE: usize = 0x12_9270;
/// `+0x3338d40(area)`: an inventory area by its hash.
const INVENTORY_AREA: usize = 0x333_8d40;
/// `+0x2eb7360(record, area, closure)`: the walk of an area's containers.
const INVENTORY_WALK: usize = 0x2eb_7360;
/// `+0x8d04c0`: the closure copy the count walk gives (16 bytes).
const COPY_16_BYTES: usize = 0x8d_04c0;
/// An item entry's count (`i64`).
const ENTRY_COUNT: usize = 0x18;
/// `0x96f2de61`: BuckMe / bank account (top HUD icon, verified at `0x142ecae5b` & `0x140b7ca10`).
const AREA_BUCKME: u32 = 0x96f2_de61;
/// `0x545aa73a`: physical Wallet Cash on person (middle HUD icon, used by ATMs & shops at `0x142b02f25`).
const AREA_WALLET: u32 = 0x545a_a73a;
/// Secondary pocket/bag cash areas summed with `AREA_WALLET` (`0x142ecae94`, `0x140b7c966`).
const AREA_WALLET_ALL: [u32; 3] = [AREA_WALLET, 0x0606_76cb, 0x3cc9_bcdc];
/// `0xa1768710`: Stash / safe (bottom HUD icon, verified at `0x142ecaeb0` & `0x140b7c9ca`).
const AREA_STASH: u32 = 0xa176_8710;
const CASH_AREAS: [u32; 2] = [AREA_BUCKME, AREA_WALLET];
const GRANT_REWARD: usize = 0x1bd_fa40;
const REWARD_REQUEST: usize = 0x670_ed20;
const REWARD_REASON: u32 = 0x43b7_248b;
const REWARD_PACKAGES: usize = 0xabb_81f8;
const NO_TRANSACTION: usize = 0xab3_cd80;
const CASH_TARGET: i64 = 100_000;
const CASH_MAX_GRANTS: i64 = 20;

// Jason & Lucia's relationship (verified in 0x142851bd0..0x1428535c8; seen in
// game: `+0x194` 0..=3 is the couple page's "Running on Empty (1/4)", "Not So
// Hot (2/4)", "Crazy in Love (3/4)", "Hot Together (4/4)"; its tuning lookups
// use `joaat("relationship")` = 0xab1347a3). It also keeps each character's
// record in a table (`+0x148` buckets, `+0x150`): 0x1710-byte buckets of 16
// control bytes and 16 slots of 0x170, each slot a key (`joaat("jason")`,
// `joaat("lucia")`) then the record; the float at slot `+0x14c` is that
// character's Criminal Profile (+90 Professional, -25 Hardened, -60 Violent,
// -88 Psycho, as the pause menu showed them).
/// `[+0xa94b7a8]`: the relationship manager.
const RELATIONSHIP_MGR: usize = 0xa94_b7a8;
/// The character records' table: bucket count (low 28 bits) and buckets.
const REL_BUCKETS: usize = 0x148;
const REL_TABLE: usize = 0x150;
const REL_BUCKET_BYTES: usize = 0x1710;
const REL_SLOT_BYTES: usize = 0x170;
/// A character's Criminal Profile (`f32`), from the slot's start.
const REL_PROFILE: usize = 0x14c;
const KEY_JASON: u32 = 0x257e_5bac;
const KEY_LUCIA: u32 = 0x2fe5_af54;
/// `+0x2851bd0(score: i32, reason: u32)`: sets score (`+0x17c`), clears
/// Jason/Lucia contribs (`+0x180..+0x188`), and dispatches the profile-changed event.
const RELATIONSHIP_SET_SCORE: usize = 0x285_1bd0;
/// `+0x2853590(tier: i32)`: sets current tier (`+0x194`: 0=Professional, 1=Hardened, 2=Violent, 3=Psycho).
const RELATIONSHIP_SET_TIER: usize = 0x285_3590;
/// `+0x2851ce0(hash: u32) -> i32`: looks up a tier's score threshold from manager metadata.
const RELATIONSHIP_THRESHOLD: usize = 0x285_1ce0;
/// `+0x2852000()`: sets the permanent Irredeemable lock (`+0x191 = 1`) and dispatches its event.
const RELATIONSHIP_LOCK: usize = 0x285_2000;
/// `+0x2851f70()`: resets Criminal Profile to Professional (0) and dispatches the clean-reset event.
const RELATIONSHIP_RESET: usize = 0x285_1f70;
/// `+0x2852360(action_hash, reason_hash)`: raises (`0x39465b8f`) or lowers (`0x97452f44`) Criminal Profile.
const RELATIONSHIP_ACTION: usize = 0x285_2360;
const CP_SCORE: usize = 0x17c;
const CP_MAX_SCORE: usize = 0x188;
const CP_MIN_SCORE: usize = 0x18c;
const CP_LOCK_CLEAN: usize = 0x190;
const CP_LOCK_IRREDEEMABLE: usize = 0x191;
const CP_TIER: usize = 0x194;
const CP_HASH_PROFESSIONAL: u32 = 0x2948_de57;
const CP_HASH_HARDENED: u32 = 0x8d39_a637;
const CP_HASH_VIOLENT: u32 = 0x7b63_028a;
const CP_HASH_PSYCHO: u32 = 0xf1ac_ef1c;

// Physical Level (`CPedAttributeComponent`, attr_id 30..=33) & Fitness (`CStatsMgr`)
/// `+0x08641a0(entity_id) -> CPedAttributeComponent*`.
const PED_ATTR_COMPONENT: usize = 0x086_41a0;
/// `+0x105c540(attr: *mut CAttribute, points: i32)`: clamps points to `[min_rank, max_rank]`,
/// recalculates `base_rank` (`+0x18`), and notifies HUD / modifiers / Focus.
const ATTR_SET_POINTS: usize = 0x105_c540;
/// `[+0x0a922f98]`: `CStatsMgr*`.
const STATS_MGR: usize = 0x0a92_2f98;
/// `+0x196f680(mgr_plus_8, stat_id_ptr) -> i32`: reads an integer stat from `CStatsMgr`.
const STAT_GET_INT: usize = 0x196_f680;
/// `+0x1bdcd40(stat_id_ptr, value) -> u8`: loads `[STATS_MGR]` and tail-calls `STAT_SET_INT`.
const STAT_SET_WRAPPER: usize = 0x1bd_cd40;
/// `+0x3311610(mgr, stat_id_ptr, value, flags) -> u8`: writes an integer stat to `CStatsMgr`.
const STAT_SET_INT: usize = 0x331_1610;
const ATTR_SLOTS_OFFSET: usize = 0x30;
const PHYSICAL_ATTR_IDS: [u32; 4] = [30, 31, 32, 33];
const FITNESS_BASE_HASH: u32 = 0x29bf_0dee;
const FITNESS_OWNER_JASON: u32 = 0x2535_0e5c;
const FITNESS_OWNER_LUCIA: u32 = 0xb363_4b85;
/// `[MUSCLE, CARDIO, FOCUS, WEIGHT]` JOAAT hashes (verified at `0x1410d5f8d..0x1410d604b`).
const FITNESS_STAT_HASHES: [u32; 4] = [0xba36_579a, 0x151f_a137, 0xe391_e9e5, 0x9c0e_774c];

// Infinite Ammo (`CPedWeaponManager` -> ammo inventory master flag)
/// `+0x4da6540(entity_id) -> CPedWeaponManager*`.
const PED_WEAPON_MGR: usize = 0x4da_6540;
/// `+0x4510500`: `SET_PED_INFINITE_AMMO` script native (byte-checked for offsets
/// `+0x10b8` ammo inventory pointer and `+0x10` bit 0 master infinite-ammo flag).
const SET_INF_AMMO_NATIVE: usize = 0x451_0500;
const WEAPON_MGR_AMMO_INV: usize = 0x10b8;
const AMMO_INV_FLAGS: usize = 0x10;

// Hard Aim Lock-On (`CPlayerPedTargeting::GetLockOnMode`)
/// `+0x0f1b0f0(this: *const CTargetingParams) -> i32`: returns lock-on mode (`1` = Wide/Full Hard Lock, `2` = Free Aim).
const GET_LOCKON_MODE: usize = 0x0f1_b0f0;
/// `+0x0f1b110(this) -> *const CTargetingParams`: resolves active targeting params (override or local `+0x0c`).
const LOCKON_PARAMS: usize = 0x0f1_b110;

// One-Shot Kill & One-Shot Incapacitate (`CPedDamageCalculator::CalculateDamage`)
/// `+0x161dad0(calc, response)`: outer `CPedDamageCalculator::CalculateDamage` wrapper.
const CALCULATE_DAMAGE: usize = 0x161_dad0;
/// `+0x26d22a0(...)`: inner `CPedDamageCalculator::CalculateDamage` implementation.
const CALCULATE_DAMAGE_INNER: usize = 0x26d_22a0;
/// `+0x167ee90(entity_id: u32) -> CEntity*`: resolves attacker entity from `[calc + 0x64]`.
const RESOLVE_DAMAGE_ENTITY: usize = 0x167_ee90;
/// `+0x18d8b00(ped: *const CPed) -> f32`: returns ped's incapacitation health threshold (`max([hc+0x54], 1.0)`).
const PED_INCAP_THRESHOLD: usize = 0x18d_8b00;
/// `+0x1fc7960(ped: *mut CPed, on: u8)`: puts a ped into the incapacitated state.
const SET_PED_INCAPACITATED: usize = 0x1fc_7960;

/// Periodic tick interval for active toggle cheats (God mode, Never wanted, Vehicle god mode, Infinite ammo).
const TICK_EVERY: Duration = Duration::from_millis(250);
/// Sentinel closure ticket for the periodic tick.
const TICK_SENTINEL: u32 = 0xffff_fffe;

/// Fallback cheat vehicle hashes (the 8 dormant game cheat vehicles).
const FALLBACK_VEHICLES: [(u64, &str); 8] = [
    (0x1d27_91ce_e56c_976b, "Cheat Vehicle #7"),
    (0x3b9b_283a_5603_d341, "Cheat Vehicle #8"),
    (0x4e86_41a5_68ee_2d15, "Cheat Vehicle #9"),
    (0x71c4_65a1_4056_5342, "Cheat Vehicle #10"),
    (0xc39f_87f8_ecbd_a3fb, "Cheat Vehicle #11"),
    (0x76e8_a9ba_e0c0_7d92, "Cheat Vehicle #13"),
    (0x53b4_cee6_bf57_a0ac, "Cheat Vehicle #14"),
    (0x10d3_23d5_55ac_74db, "Cheat Vehicle #15"),
];

/// Code of the game's, compared at load: what, where, the bytes (hex).
struct Check {
    what: &'static str,
    at: usize,
    hex: &'static str,
}

const CHECKS: [Check; 86] = [
    // Task queue & closure helpers
    Check {
        what: "task queue",
        at: RUN_IN_PHASE,
        hex: "41565657534883ec484889d78b059a2fb20665488b14255800000089ce488b04c280b808000000007505e8e55d2f0565488b042558000000488b08488b810014",
    },
    Check { what: "closure copy", at: COPY_U32, hex: "4885c974048b028901c3" },
    Check { what: "copy 12 bytes", at: COPY_12_BYTES, hex: "4885c9740c8b4208894108488b02488901c3" },
    Check { what: "empty function", at: NOTHING, hex: "c3" },
    // Player ped global
    Check {
        what: "player ped",
        at: 0x301_19a0,
        hex: "4883ec28488b058d54b4074885c074264883782000741f8b05cf1d93073b05150fef047411e8060b32008b05bc1d93078905020fef044883c428c3",
    },
    // Health
    Check {
        what: "heal cheat",
        at: 0x301_19e0,
        hex: "5657534883ec20488b354a54b4074885f6740f8b8e9c000000e832e0e20184c074084883c4205b5f5ec3",
    },
    Check { what: "heal guard", at: HEAL_GUARD, hex: "564883ec20e84681f7ff4885c0750e4885c00f95c020c84883c4205ec3488b48204889c6e80700000089c14889f0ebdf" },
    Check { what: "health refill", at: REFILL_HEALTH, hex: "4883ec2831d2e8255aedfe4885c0740c4889c14883c428e9046bcefe904883c428c3" },
    Check {
        what: "health component",
        at: HEALTH_OF,
        hex: "56534883ec284889ce8b899c00000089d380f301e867ff5e034885c00f95c108d974184885c0740f488b4020488b40684883c4285b5ec331c0ebf5488b0d2ed70f094889f2e8f6840000ebd7",
    },
    Check { what: "health values", at: 0x186_a7b0, hex: "41565657534883ec48c5f8297c2430c5f829742420c5fa107138c5fa1079404889cee8a91c07ff48" },
    // Wanted
    Check { what: "set wanted level", at: SET_WANTED, hex: "4157415641554154565755534881ecd80100004889ce85d20f84f90000004885f60f84700200008b9e9c000000408aac" },
    Check {
        what: "raise wanted level",
        at: WANTED_UP,
        hex: "4157415641554154565755534883ec584885c90f84540100004889cf8b899c000000e85918c0024885c00f843d0100008b982c5f00004889f931d2e83040f8fd",
    },
    Check { what: "lower wanted level", at: WANTED_DOWN, hex: "4157415641554154565755534883ec584885c90f843e0100004889cf8b899c000000e8a90ec0024885c00f8427010000" },
    Check {
        what: "wanted component",
        at: WANTED_OF,
        hex: "89c82500003e003d00000600753a81e1ffff01000faf0d3163c505488b053663c50583c14a0fb70448483dffff00007417488b0d3063c505480faf81a8040000480381a0040000c331c0c3",
    },
    // Vehicle repair
    Check {
        what: "vehicle repair cheat",
        at: 0x301_1a91,
        hex: "488b3d3046b6074885ff74444889f9e81b97d0fe8b8f9c000000e8f05704024885c0742c8b88c40000004885c97421488bb8c800000048c1e102488d1c894889f9e8a9cad1004883c7144883c3ec75ee",
    },
    Check { what: "vehicle repair", at: REPAIR_VEHICLE, hex: "564883ec204889ce8b899c000000e86de432034885c074084889c1e8e0911d044889f14883c4205ee973a7e403" },
    Check {
        what: "vehicle parts",
        at: VEHICLE_PARTS,
        hex: "89c82500003e003d00000400753a81e1ffff01000faf0d296db605488b052e6db60583c1120fb70448483dffff00007417488b0d286db605480faf812801000048038120010000c331c0c3",
    },
    Check { what: "part repair", at: REPAIR_PART, hex: "c5fa1009e9f7c331fc" },
    // Weather
    Check {
        what: "next weather",
        at: NEXT_WEATHER,
        hex: "565753c5fa1005ed407d08c5fa100d294ec50331c04c8d1dc43d7d08c5f82ec80f96c031d231ff418b848310030000ffc0f735a93d7d08448b151e417d088b353c3e7d084189d18d4eff4589d0428d040131d2f7f64863c2420fb69418a40000004139d175114963d8420fb6941ba40000004139d1746041ffc031d2ffc74489c0f7f64189d039f776c331c0c5f82ec80f97c031d231ff4129c24101f24489d0f7f64189d031c04963d8420fb6941ba40000004139d1741341ffc0ffc04139f0440f44c739f076df4963d84401c131d289c8f7f64863c24489057e407d08420fb68418a4000000890503407d08420fb6841ba40000008905f83f7d085b5f5ec3",
    },
    Check {
        what: "set weather immediate",
        at: WEATHER_SET_IMMEDIATE,
        hex: "56574883ec28390d14407d08764f89d689cfe8c9eaffff89f289f9c70543437d080000000083e202d1eae851e8a1ffc5f057c9b9ffffffff41b001893def427d08893ded427d08893d1f437d08e8feefffff4080e601408835ef427d084883c4285f5ec3",
    },
    Check {
        what: "weather table",
        at: WEATHER_FIND_BY_HASH,
        hex: "8b05be0ce7084885c0741d488b15b60ce7084531c042390cc27505428b4cc20449ffc04c39c075ed8b15420ce708b8ffffffff4885d2741b4c8b0d690ce7084531c0413909740d49ffc04983c1384c39c275efc34489c0c3",
    },
    // Clock
    Check {
        what: "advance clock",
        at: ADVANCE_CLOCK,
        hex: "4156565755534883ec304489c689d789cb4c8d7424204c89f189da4189f84189f1e8ba7dea01488d0dc393b407e87e7eea014c89f189c5e8747eea0139e87d11488d0d9993b407ba01000000e87f96190289d989fa4189f0e8e3feffff904883c4305b5d5f5e415ec3",
    },
    Check { what: "set clock thunk", at: 0x301_3920, hex: "e9fb61aafe" },
    Check {
        what: "set clock",
        at: SET_CLOCK_EXACT,
        hex: "5657534883ec50c5fc100591320a094589c14189d089ca488d742430488d0d8d320a09488d3d76320a09c5fc1106c744242000000000c5f877e8c21b4003c605",
    },
    Check {
        what: "clock update",
        at: CLOCK_UPDATE,
        hex: "565755534883ec58c5f8297c2440c5f829742430c60565dfdc0700e8200e0eff488d0de9ac6409bab207000089c6e8ddfce30389c32b0509089f06c5fa2ac0c5fa593d197dc404890593888607e89e23b2ff89c789c0803dd3c16a0900891de1079f06c4e1f22af0c5c259c6c5fa1105940505077539e87595a60384c07530803dabc16a09007527e85317b00184c07512833d94079f06017409803d99079f06017521",
    },
    // Vehicle spawning, metadata, ground Z, warp into vehicle, entity delete
    Check {
        what: "vehicle spawner",
        at: SPAWN_VEHICLE_CHEAT,
        hex: "564881ece0070000c5f829b424d0070000488d74242c4531c04889f2c706ffff3f00e8b9da0afd8b06f7d0a9ffff3f000f8420020000e835fcffff8b0dbf14a803e85aeedb014885c074144889c131d2e85b8a9dfd810da114a803ffff0100488b0532cbba078b480c2b481083f9050f82e10100008b54242c488d7424284889f1e88a36b1004889f1e80237b10084c00f84b6010000488b056b50b407",
    },
    Check {
        what: "model lookup",
        at: MODEL_LOOKUP,
        hex: "565755534885c9744b448b15b46461074d85d2743f4989d14889c831d249f7f24c8d1599646107486bd258428b44120c4885c0741f4a8d54120848c1e0034c8b",
    },
    Check {
        what: "vehicle metadata store",
        at: VEHMETA_CHECK_SPAWNABLE,
        hex: "56488b1528c8850a4885d20f94c04885c9410f94c04108c00f85ab000000807a20017506807a2101753e8b42144885c00f8493000000488b52184c8b057fd7ab0a",
    },
    Check {
        what: "localized text",
        at: TEXT_GET_LOCALIZED,
        hex: "4883ec284189d089ca488d4c242048b800000000ffffffff488901e8509da8ff",
    },
    Check {
        what: "vehicle factory spawn",
        at: VEHFACTORY_QUEUE_SPAWN,
        hex: "4881ec88000000c4c17c10014c8d4c2460c4c17c1101c5fc1002488d542440c5fc1102c5fc1001488d4c2420c5fc1101",
    },
    Check {
        what: "streaming request load",
        at: STREAMING_REQUEST_LOAD,
        hex: "564883ec60895424484889cef7d266c7010000f7c2ffff3f00744d488d442450c5f857c04c8d4c244c4c8d057c62fc06",
    },
    Check { what: "streaming is loaded", at: STREAMING_IS_LOADED, hex: "e92b2b6c01" },
    Check {
        what: "streaming release",
        at: STREAMING_RELEASE_REQ,
        hex: "564883ec200fb701a9ff3f000075064883c4205ec34889cee8c3a320fb66c706",
    },
    Check {
        what: "spawn desc init",
        at: SPAWN_DESC_INIT,
        hex: "5657534883ec30c5f82974242031c0c5f857c04889ce880148894108806110fec7411816cf8fe3c7411cffffffffc5f8",
    },
    Check {
        what: "spawn desc cleanup1",
        at: SPAWN_DESC_CLEANUP1,
        hex: "564883ec20488b41404885c0750e48c74140000000004883c4205ec34c8b0048",
    },
    Check { what: "spawn desc cleanup2", at: SPAWN_DESC_CLEANUP2, hex: "4885c90f8507000000c3" },
    Check {
        what: "get ground z",
        at: GET_GROUND_Z,
        hex: "41565657534881ec080e0000c578298424f00d0000c5f829bc24e00d0000c5f829b424d00d0000c4637921c110c4e339",
    },
    Check {
        what: "player world pos",
        at: PLAYER_WORLD_POS,
        hex: "4883ec38488b05cd31bc054889ca4885c0741bc5f8284070488d4c2420c5f829442420e808fbe2ff904883c438c3",
    },
    Check {
        what: "warp ped into vehicle",
        at: WARP_PED_INTO_VEHICLE,
        hex: "41574156565755534883ec384489cd4589c64889d64989cfe8a3dff5fc4885c00f84d3000000418b9f9c0000004889c7",
    },
    Check {
        what: "delete entity",
        at: ENTITY_DELETE_DEFERRED,
        hex: "564883ec204889ce8b899c000000e84dbb3c044885c07412f00fbaa8a4060000",
    },
    Check {
        what: "resolve entity id",
        at: RESOLVE_ENTITY_ID,
        hex: "89c825ffff01003dffff0100744fba110500004c8d05d6dbde05c4e268f7d149",
    },
    // Live Clothing / Wardrobe
    Check {
        what: "ped clothing bucket",
        at: PED_CLOTHING_BUCKET,
        hex: "564883ec2031d24531c031f6e86f6392fd4885c0740e81b8640200007606a7f6400f95c689f04883c4205ec3",
    },
    Check {
        what: "clothing build id",
        at: CLOTHING_BUILD_ID,
        hex: "565755534883ec284489c58911c741040000000066c7410900034889cec6410bff4489c389d740c0e504408869084489",
    },
    Check {
        what: "clothing is loaded",
        at: CLOTHING_IS_LOADED,
        hex: "56574883ec288339000f84b0000000488d7424204889ca4889f1e821da7d008b",
    },
    Check {
        what: "clothing stream async",
        at: CLOTHING_STREAM_ASYNC,
        hex: "56574883ec784c89c84c8b8c24b80000004889cf488b8c24b00000004889d6488d542450c4c17c10014c8d4c2430c5fc",
    },
    Check {
        what: "clothing equip",
        at: CLOTHING_EQUIP,
        hex: "5657534881ec90000000488bb424d8000000488b8424d00000004c8d5424704c8d5c2450c5fc1006c4c17c1102c5fc10",
    },
    Check {
        what: "clothing remove item",
        at: CLOTHING_REMOVE_ITEM,
        hex: "565755534883ec284489c389d689cde8dc3260ff4885c0742389e94889c7e86d",
    },
    Check {
        what: "clothing remove outfit",
        at: CLOTHING_REMOVE_OUTFIT,
        hex: "5657534883ec2089d689cbe810cc83fe4885c0741f89d94889c7e8a1d96a0244",
    },
    Check { what: "outfit store", at: OUTFIT_STORE_GET, hex: "0fb6c1488d0440c1e0044803053fb9d006c3" },
    Check {
        what: "clothing store",
        at: CLOTHING_STORE_GET,
        hex: "56534883ec2889cb488d0d299c66094889d6e849a1d9ff488b05c2bc8e0a0fb6",
    },
    Check {
        what: "clothing category walk",
        at: CLOTHING_GET_CATEGORY,
        hex: "56534883ec284889ce89d389d14489c2e8fbb121fc4885c074128b481885c9750d8b500485d2740489d9ebe431c9890e",
    },
    Check {
        what: "ped gender component",
        at: PED_GENDER_COMPONENT,
        hex: "89c82500003e003d00000600753a81e1ffff01000faf0d615dd605488b05665dd60583c1120fb70448483dffff000074",
    },
    Check {
        what: "itemdb ui lookup",
        at: ITEMDB_UI_LOOKUP,
        hex: "5657534883ec204889ce4889d14889d7e86b01000089c3e8f40b2afd84c0740b89d9e8a9bac9ff84c07563488b056e9851074885c074570fb790180100004885",
    },
    Check {
        what: "itemdb item lookup",
        at: ITEMDB_ITEM_LOOKUP,
        hex: "56574883ec2889d64889cfe880fbe1ff84c0741389f1e835aa81024885ff0f94c108c17407eb514885ff744c0fb74f60",
    },
    Check {
        what: "itemdb bundle lookup",
        at: ITEMDB_BUNDLE_LOOKUP,
        hex: "564885c97459440fb741784d85c0744f488b49704d89c14889c84d89ca49d1ea4d89d34c89d649c1e30548f7d64e8d5c",
    },
    Check {
        what: "wardrobe catalog db",
        at: CATALOG_GET_CATEGORIES,
        hex: "4157415641554154565755534883ec58488b0539d9d1064885c0751631ff4889f84883c4585b5d5f5e415c415d415e41",
    },
    // Cash reward path
    Check { what: "player inventory", at: PLAYER_INVENTORY, hex: "488b053187c7074885c0740b8b889c000000e959ed5ffd31c0c3" },
    Check { what: "cash count", at: CASH_IN, hex: "564883ec2089d689ca488b0db8c6a307e8aba6fdff4889c189f24883c4205ee90c000000" },
    Check { what: "cash item", at: 0x2ee_6540, hex: "4189d0ba8370407ce9b389c3fd" },
    // Benchmark tools: the item walk of the cash count (its calls name the
    // inventory check, the area lookup, the walk and the closure copy) and its
    // callback (the entry lookup, the count at +0x18).
    Check {
        what: "cash walk",
        at: CASH_WALK,
        hex: "5657534881eca00000004889ce8954242c48c7442430000000004489c78b490c488b5610e847a360ff85c0747189f9e80c9e81024885c07465488d7c24474883e7f07411488d4c242c488d54243048890f48895708488d0d94ca3a02488d5c24384c8d055815dbff488d1511544eff48894b504c894358488953604889f14889c24989d8e8d783390248",
    },
    Check { what: "cash entry", at: CASH_COUNT_CALLBACK, hex: "564883ec20488b014889ce488b4a080fb752104589c1448b00e892b2feff4885c0740b488b4018488b" },
    // Benchmark tools: `CEntity::SetMatrix` called through the vtable (as `bench`).
    Check { what: "entity set matrix", at: 0x33b_d001, hex: "488b03488d56104889d941b00141b101c644242001ff9070010000" },
    Check {
        what: "reward grant",
        at: GRANT_REWARD,
        hex: "41565657534883ec284d89ce4c89c74889d64889cbe886643f0384c074154889d9e8fa9754fe4883380074254883780800741e458a0e4889d94889f24989f84180c9024883c4285b5f5e415ee91f0000008b05e9d2f50889064883c4285b5f5e415ec3",
    },
    Check {
        what: "reward transaction",
        at: 0x1bd_fab0,
        hex: "41574156415541545657534881ec80000000c5f82974247044884c242f4889cfc5c857f64889d6498b4008498b480d488944243848894c243d488d0d30f2b204",
    },
    Check {
        what: "reward lookup",
        at: 0x31_2600,
        hex: "4885c9744c440fb741204d85c07442488b49184d89c24d89c14889c849d1e94d6bd97042391418730b49f7d14a8d4418704d01d14d89ca4d85c97fe04d6bc0704c01c14839c87409391075054883c008c331c0c3",
    },
    Check {
        what: "reward request",
        at: 0x332_fe45,
        hex: "488b0dac8388074889c389ea488d05c8ee3d03c5f857c048c744243000000000c74424388b24b743c644243c004889442428896c2440c5fc11442444c744246400000000c5f877e86f27fefc4885c0",
    },
    Check {
        what: "reward package",
        at: 0x1ce_8d10,
        hex: "4157415641554154565755534881ec98010000c5f829b42480010000488d05eddbec084889cf4d89ce4c89c689d548898424880000008b591889d9e870641e018b1085d274244889f1c5f828b424800100004881c4980100005b5d5f5e415c415d415e415fe986ce1c01488b0d77f4ec0889dae8789862fe4885c00f84f80600",
    },
    // Criminal Profile
    Check {
        what: "relationship set score",
        at: RELATIONSHIP_SET_SCORE,
        hex: "41565657534881ecd800000089c8488b0dc39b0f084885c90f849500000080b990010000000f858800000080b99101000000757f448b818c01000085d2bea5b1",
    },
    Check {
        what: "relationship set tier",
        at: RELATIONSHIP_SET_TIER,
        hex: "488b0511820f084885c0742b80b89001000000752280b891010000007519398894010000741189889401000048c7808001000000000000c3",
    },
    Check {
        what: "relationship threshold",
        at: RELATIONSHIP_THRESHOLD,
        hex: "5657534883ec30488b05ba9a0f084885c00f84e1000000488b80400100004885c00f84d1000000448b80880000004585",
    },
    Check {
        what: "relationship irredeemable",
        at: RELATIONSHIP_LOCK,
        hex: "56574881ecd8000000488b0d98970f084885c97446c6819101000001488b3535d63208e8c888ffff488d7c242831d241",
    },
    Check {
        what: "relationship reset clean",
        at: RELATIONSHIP_RESET,
        hex: "56574881ecd8000000488b0d28980f084885c9746231c0c681900100000148c7817c0100000000000089818401000089",
    },
    Check {
        what: "relationship action",
        at: RELATIONSHIP_ACTION,
        hex: "4157415641554154565755534881ece800000089cf488b0d2c940f084885c90f847602000031db80b9900100000089d60f852902000080b991010000000f851c",
    },
    // Physical Level & Fitness
    Check {
        what: "ped attribute component",
        at: PED_ATTR_COMPONENT,
        hex: "89c82500003e003d00000600752381e1ffff01000faf0d11ad350a488b0516ad350a83c1080fb70448483dffff0000750331c0c3488b0d0dad350a480faf818800000048038180000000c3",
    },
    Check {
        what: "attribute set points",
        at: ATTR_SET_POINTS,
        hex: "564883ec204c8b4910448b4128448b59204d8b49104489c0c1f81fc4c278f2c0450fb751104d8b490841ffca4439d0410f4dc24539c3450f4cc331f64585db41",
    },
    Check {
        what: "stat get int",
        at: STAT_GET_INT,
        hex: "4883ec38448b4208488d44242844894008488b124889104889c2e8a14033ff904883c438c3",
    },
    Check {
        what: "stat set wrapper",
        at: STAT_SET_WRAPPER,
        hex: "4189d04889ca488b0d4b62d40841b901000000e9b8487301",
    },
    Check {
        what: "stat set int",
        at: STAT_SET_INT,
        hex: "4156565755534881ec800000004c89cb4489c54889d74889cee842bebc0184c07463488d4424404c8d442460488d0d6d",
    },
    // Infinite Ammo
    Check {
        what: "ped weapon manager",
        at: PED_WEAPON_MGR,
        hex: "89c82500003e003d00000600753a81e1ffff01000faf0d7189e105488b057689e10583c1330fb70448483dffff00007417488b0d7089e105480faf813803000048038130030000c331c0c3",
    },
    Check {
        what: "infinite ammo flag",
        at: SET_INF_AMMO_NATIVE,
        hex: "534883ec2089d3e824fef9fb4885c0742c8b889c000000e8246089004885c0741c488b80b81000004885c074108b481030cb0fb6d383e20131ca8950104883c4205bc3",
    },
    // Hard Aim Lock-On
    Check {
        what: "lock-on mode",
        at: GET_LOCKON_MODE,
        hex: "4883ec28e8170000008b40184883c428c3",
    },
    Check {
        what: "lock-on params",
        at: LOCKON_PARAMS,
        hex: "807954014889c874054883c00cc34889c1e96a34e501",
    },
    // One-Shot Kill & One-Shot Incapacitate
    Check {
        what: "calculate damage",
        at: CALCULATE_DAMAGE,
        hex: "56574883ec48f6415801754a8b41644889cf4889d689c1e8a4130600c5fa104740c5f8284f30488b5720488d4f184c8d47104989f1c5fa11442440c5f8114c243048894c24284c894424204889f94989c0e87a470b01904883c4485f5ec3",
    },
    Check {
        what: "resolve damage entity",
        at: RESOLVE_DAMAGE_ENTITY,
        hex: "81f9ffff01007438488b15797a530989c825ffff01004c8b4228458b0480c462",
    },
    Check {
        what: "ped incap threshold",
        at: PED_INCAP_THRESHOLD,
        hex: "4883ec2831d2e835c426ffc5fa1040544883c428e9371cc4ff",
    },
    Check {
        what: "set ped incapacitated",
        at: SET_PED_INCAPACITATED,
        hex: "41565657534883ec488b999c0000004889ce89d789d9e8c51c08034084ff74604885c07417488b4820ba040000004883",
    },
];

/// The checks every cheat needs (the queue and the player).
const ALWAYS: [&str; 4] = ["task queue", "closure copy", "empty function", "player ped"];

/// The checks of each cheat besides [`ALWAYS`].
fn needs(cheat: Cheat) -> &'static [&'static str] {
    match cheat {
        Cheat::Heal | Cheat::GodMode(_) => &["heal cheat", "heal guard", "health refill", "health component", "health values"],
        Cheat::ClearWanted | Cheat::NeverWanted(_) => &["set wanted level", "wanted component", "raise wanted level"],
        Cheat::WantedUp => &["raise wanted level", "wanted component"],
        Cheat::WantedDown => &["lower wanted level", "wanted component", "raise wanted level"],
        Cheat::RepairVehicle | Cheat::VehicleGodMode(_) => &["vehicle repair cheat", "vehicle repair", "vehicle parts", "part repair"],
        Cheat::FlipVehicle => &["vehicle repair cheat"],
        Cheat::DeleteVehicle => &["vehicle repair cheat", "delete entity", "resolve entity id"],
        Cheat::WarpIntoLastVehicle => &["warp ped into vehicle", "resolve entity id"],
        Cheat::NextWeather => &["next weather"],
        Cheat::SetWeather { .. } => &["set weather immediate", "weather table"],
        Cheat::SetHour(_) | Cheat::SetTime { .. } => &["advance clock", "set clock thunk", "set clock"],
        Cheat::FreezeTime(_) => &["clock update"],
        Cheat::SpawnVehicle { .. } => &[
            "vehicle spawner",
            "model lookup",
            "vehicle factory spawn",
            "streaming request load",
            "streaming is loaded",
            "streaming release",
            "spawn desc init",
            "spawn desc cleanup1",
            "spawn desc cleanup2",
            "get ground z",
            "player world pos",
            "warp ped into vehicle",
        ],
        Cheat::AddCash => &[
            "player inventory",
            "cash count",
            "cash item",
            "reward grant",
            "reward transaction",
            "reward lookup",
            "reward request",
            "reward package",
        ],
        Cheat::EquipClothing { .. } => &[
            "ped clothing bucket",
            "clothing build id",
            "clothing is loaded",
            "clothing stream async",
            "clothing equip",
            "copy 12 bytes",
        ],
        Cheat::RemoveClothing { .. } => &["clothing remove item", "clothing remove outfit"],
        Cheat::Teleport { .. } | Cheat::SpeedBoost(_) | Cheat::Fly(_) => &["player world pos", "entity set matrix"],
        Cheat::SetCash(_) | Cheat::SetBuckMe(_) => &["player inventory", "cash count", "cash item", "cash walk", "cash entry"],
        Cheat::SetRelationship(_) => &[
            "relationship set score",
            "relationship set tier",
            "relationship threshold",
            "relationship irredeemable",
            "relationship reset clean",
            "relationship action",
        ],
        // (Data only: the manager's pointer, as its setters read it.)
        Cheat::SetCharacterProfile { .. } => &["relationship set score"],
        Cheat::SetPhysicalLevel { .. } => &["ped attribute component", "attribute set points"],
        Cheat::SetFitnessStat { .. } => &["stat get int", "stat set wrapper", "stat set int", "ped gender component"],
        Cheat::InfiniteAmmo(_) => &["ped weapon manager", "infinite ammo flag"],
        Cheat::AimAssist(_) => &["lock-on mode", "lock-on params"],
        Cheat::OneShotMode(_) => &[
            "calculate damage",
            "resolve damage entity",
            "health component",
            "ped incap threshold",
            "set ped incapacitated",
        ],
        Cheat::ResetTestState(_) => &[
            "heal cheat",
            "heal guard",
            "health refill",
            "health component",
            "health values",
            "set wanted level",
            "wanted component",
            "player inventory",
            "cash count",
            "cash item",
            "cash walk",
            "cash entry",
        ],
        Cheat::RefreshCatalogs => &[
            "vehicle metadata store",
            "localized text",
            "weather table",
            "ped clothing bucket",
            "ped gender component",
            "outfit store",
            "clothing store",
            "clothing category walk",
            "itemdb ui lookup",
            "itemdb item lookup",
            "itemdb bundle lookup",
            "wardrobe catalog db",
            "model lookup",
        ],
    }
}

/// `hex` as bytes.
fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()).collect()
}

/// `n` bytes of our own process at `at`, if they can be read.
fn read(at: usize, n: usize) -> Option<Vec<u8>> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut out = vec![0u8; n];
    let mut done = 0usize;
    // SAFETY: the kernel copies at most `n` bytes into `out`, and fails
    // where there is nothing to read.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, out.as_mut_ptr().cast(), n, &mut done) };
    (ok != 0 && done == n).then_some(out)
}

/// Read a null-terminated UTF-8/ASCII C string safely via `ReadProcessMemory`.
fn read_cstr(ptr: usize, max_len: usize) -> Option<String> {
    if ptr == 0 {
        return None;
    }
    // Read in small chunks so we never fail across a page boundary.
    let mut buf = Vec::with_capacity(max_len.min(128));
    let mut off = 0usize;
    while off < max_len {
        let chunk = (max_len - off).min(32);
        let Some(bytes) = read(ptr + off, chunk) else {
            if off == 0 {
                return None;
            }
            break;
        };
        if let Some(nul) = bytes.iter().position(|&b| b == 0) {
            buf.extend_from_slice(&bytes[..nul]);
            break;
        }
        buf.extend_from_slice(&bytes);
        off += chunk;
    }
    if buf.is_empty() {
        return None;
    }
    let s = String::from_utf8_lossy(&buf).trim().to_owned();
    if s.is_empty() || s.eq_ignore_ascii_case("NULL") {
        None
    } else {
        Some(s)
    }
}

/// Whether the game's code at `at` is `expected` as the loader left it.
fn same_code(at: usize, expected: &[u8]) -> Result<(), Option<usize>> {
    let live = read(at, expected.len()).ok_or(None)?;
    if victory_loader::same_code(&live, expected) {
        return Ok(());
    }
    Err(live.iter().zip(expected).position(|(a, b)| a != b))
}

/// Whether each cheat can be made in the image at `base`.
fn verify(base: usize) -> Vec<(Cheat, Result<(), String>)> {
    let mut differ: Vec<&str> = Vec::new();
    for c in &CHECKS {
        let skip = if c.at == RUN_IN_PHASE && victory_loader::queue_hook::hooked() == Some(Ok(())) {
            victory_loader::queue_hook::PROLOGUE.len()
        } else {
            0
        };
        if let Err(at) = same_code(base + c.at + skip, &bytes(c.hex)[skip..]).map_err(|at| at.map(|o| o + skip)) {
            let first = at.map_or("not readable".to_owned(), |o| format!("first difference at +{o:#x}"));
            tracing::info!(what = c.what, at = format_args!("{:#x}", c.at), first = %first, "title cheats: the game's code differs from the expected");
            differ.push(c.what);
        }
    }
    Cheat::ALL
        .iter()
        .map(|&cheat| {
            let bad: Vec<&str> = ALWAYS.iter().chain(needs(cheat)).copied().filter(|n| differ.contains(n)).collect();
            let allowed = if bad.is_empty() {
                Ok(())
            } else {
                Err(format!("Not offered: the game's code is not the one expected ({}; another build of the game?).", bad.join(", ")))
            };
            (cheat, allowed)
        })
        .collect()
}

/// Standard engine case-insensitive Jenkins One-At-A-Time 32-bit hash.
fn joaat(s: &str) -> u32 {
    let mut h = 0u32;
    for b in s.bytes() {
        let c = b.to_ascii_lowercase();
        h = h.wrapping_add(u32::from(c));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// Known weather type names matched against `g_pWeatherTypeTable` hashes.
const KNOWN_WEATHER_NAMES: &[&str] = &[
    "EXTRASUNNY",
    "CLEAR",
    "CLOUDS",
    "SMOG",
    "FOGGY",
    "OVERCAST",
    "RAIN",
    "THUNDER",
    "CLEARING",
    "NEUTRAL",
    "SNOW",
    "BLIZZARD",
    "SNOWLIGHT",
    "XMAS",
    "HALLOWEEN",
    "SUNNY",
    "HIGHPRESSURE",
    "MISTY",
    "DRIZZLE",
    "SHOWER",
    "HURRICANE",
    "TROPICALSTORM",
    "TROPICAL_STORM",
    "SQUALL",
    "GALE",
    "WINDY",
    "SANDSTORM",
    "SLEET",
    "HAIL",
    "STORMY",
    "STORM",
    "HUMID",
    "HAZY",
    "HAZE",
    "FOG",
    "MIST",
    "RAIN_LIGHT",
    "RAIN_HEAVY",
    "LIGHT_RAIN",
    "HEAVY_RAIN",
    "THUNDERSTORM",
    "PARTLY_CLOUDY",
    "MOSTLY_CLOUDY",
    "MOSTLY_CLEAR",
    "OVERCASTDARK",
    "CLOUDS_HIGH",
    "CLEAR_NIGHT",
    "SUNNY_WINDY",
    "RAIN_STORM",
    "THUNDER_STORM",
    "DOWNPOUR",
    "MONSOON",
    "HEATWAVE",
    "SCORCHING",
    "BREEZY",
    "BREEZE",
    "CALM",
    "FAIR",
    "FINE",
    "DRY",
    "WET",
    "LIGHTNING",
    "CYCLONE",
    "TYPHOON",
    "SUPERCELL",
    "SPRINKLE",
    "SHOWERS",
    "SCATTERED_SHOWERS",
    "ISOLATED_THUNDERSTORMS",
    "SWAMP_FOG",
    "COASTAL_FOG",
    "MORNING_FOG",
    "DENSE_FOG",
    "MORNING_MIST",
    "INTERIOR",
    "UNDERWATER",
    "SPACE",
    "TEST",
    "DEFAULT",
];

/// Known clothing category names matched against `item + 0x18` hashes.
const KNOWN_CLOTHING_CATEGORIES: &[(&str, &str)] = &[
    ("HEAD", "Head"),
    ("HAIR", "Hair"),
    ("BEARD", "Facial Hair"),
    ("FACIAL_HAIR", "Facial Hair"),
    ("HAT", "Hats"),
    ("HATS", "Hats"),
    ("HEADWEAR", "Headwear"),
    ("GLASSES", "Eyewear"),
    ("EYEWEAR", "Eyewear"),
    ("MASK", "Masks"),
    ("MASKS", "Masks"),
    ("NECK", "Neckwear"),
    ("NECKWEAR", "Neckwear"),
    ("NECKLACE", "Necklaces"),
    ("SCARF", "Scarves"),
    ("EARRINGS", "Earrings"),
    ("TORSO", "Tops"),
    ("TOP", "Tops"),
    ("TOPS", "Tops"),
    ("UPPER", "Tops"),
    ("SHIRT", "Shirts"),
    ("SHIRTS", "Shirts"),
    ("TSHIRT", "T-Shirts"),
    ("JACKET", "Jackets"),
    ("JACKETS", "Jackets"),
    ("COAT", "Coats"),
    ("COATS", "Coats"),
    ("OUTERWEAR", "Outerwear"),
    ("VEST", "Vests"),
    ("VESTS", "Vests"),
    ("HOODIE", "Hoodies"),
    ("SWEATER", "Sweaters"),
    ("DRESS", "Dresses"),
    ("DRESSES", "Dresses"),
    ("SUIT", "Suits"),
    ("SUITS", "Suits"),
    ("FULLBODY", "Full Body"),
    ("OUTFIT", "Outfits"),
    ("PANTS", "Pants"),
    ("BOTTOM", "Bottoms"),
    ("BOTTOMS", "Bottoms"),
    ("LOWER", "Bottoms"),
    ("SHORTS", "Shorts"),
    ("SKIRT", "Skirts"),
    ("SKIRTS", "Skirts"),
    ("JEANS", "Jeans"),
    ("FEET", "Footwear"),
    ("FOOTWEAR", "Footwear"),
    ("SHOE", "Shoes"),
    ("SHOES", "Shoes"),
    ("BOOTS", "Boots"),
    ("SOCKS", "Socks"),
    ("GLOVES", "Gloves"),
    ("HANDS", "Hands"),
    ("WATCH", "Watches"),
    ("WATCHES", "Watches"),
    ("WRIST", "Wristwear"),
    ("BRACELET", "Bracelets"),
    ("RING", "Rings"),
    ("RINGS", "Rings"),
    ("BAG", "Bags"),
    ("BAGS", "Bags"),
    ("BACKPACK", "Backpacks"),
    ("BELT", "Belts"),
    ("BELTS", "Belts"),
    ("ACCESSORY", "Accessories"),
    ("ACCESSORIES", "Accessories"),
    ("ACCS", "Accessories"),
    ("UNDERWEAR", "Underwear"),
    ("SWIMWEAR", "Swimwear"),
    ("MAKEUP", "Makeup"),
    ("COSMETICS", "Cosmetics"),
    ("TATTOO", "Tattoos"),
    ("TATTOOS", "Tattoos"),
    ("ARMOR", "Armor"),
    ("PARACHUTE", "Parachute"),
    ("PLCLTHHEAD", "Head"),
    ("PLCLTHFEET", "Footwear"),
    ("PLCLTHACCS", "Accessories"),
    ("PLCLTHTOPS", "Tops"),
    ("PLCLTHBOTTOMS", "Bottoms"),
    ("PLCLTHCOSMETICS", "Cosmetics"),
    ("PLCLTHHAIR", "Hair"),
    ("PLCLTHOUTFIT", "Outfits"),
    ("CLOTHING_TOP", "Tops"),
    ("CLOTHING_BOTTOM", "Bottoms"),
    ("CLOTHING_SHOES", "Shoes"),
    ("CLOTHING_HAT", "Hats"),
    ("CLOTHING_GLASSES", "Eyewear"),
    ("CLOTHING_ACCESSORY", "Accessories"),
    ("CLOTHING_JACKET", "Jackets"),
    ("CLOTHING_SHIRT", "Shirts"),
    ("CLOTHING_PANTS", "Pants"),
    ("CLOTHING_BAG", "Bags"),
    ("CLOTHING_GLOVES", "Gloves"),
    ("CLOTHING_MASK", "Masks"),
    ("CLOTHING_WATCH", "Watches"),
    ("CLOTHING_JEWELRY", "Jewelry"),
    ("JEWELRY", "Jewelry"),
];

fn title_case_identifier(raw: &str) -> String {
    raw.split('_')
        .filter(|p| !p.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str().to_ascii_lowercase()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn weather_name_from_hash(base: usize, hash: u32, index: u32) -> String {
    for &name in KNOWN_WEATHER_NAMES {
        if joaat(name) == hash {
            return title_case_identifier(name);
        }
    }
    if let Some(loc) = localized_string(base, hash) {
        return loc;
    }
    format!("Weather #{} ({hash:#010x})", index + 1)
}

/// Strips engine inline formatting tags like `~s~`, `~w~`, `~h~`, `~n~` and collapses whitespace.
fn clean_gxt_text(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '~' {
            // Skip until the matching `~` (max 16 chars so literal `~` isn't eaten).
            let look = chars.clone();
            let mut tag_len = 0usize;
            let mut closed = false;
            for tc in look {
                if tc == '~' {
                    closed = true;
                    break;
                }
                tag_len += 1;
                if tag_len > 16 {
                    break;
                }
            }
            if closed && tag_len > 0 {
                // `~n~` is a newline -> turn into space.
                let is_nl = tag_len == 1 && matches!(chars.peek(), Some('n' | 'N'));
                for _ in 0..=tag_len {
                    let _ = chars.next();
                }
                if is_nl {
                    out.push(' ');
                }
                continue;
            }
        }
        if c == '\r' || c == '\n' || c == '\t' {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    let collapsed: String = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() || collapsed.eq_ignore_ascii_case("NULL") {
        None
    } else {
        Some(collapsed)
    }
}

fn known_clothing_category_label(cat_hash: u32) -> Option<&'static str> {
    if cat_hash == 0 {
        return None;
    }
    KNOWN_CLOTHING_CATEGORIES
        .iter()
        .find_map(|&(key, label)| (joaat(key) == cat_hash).then_some(label))
}

/// Calls `TEXT_GetLocalizedStringByHash(hash, 0)` safely.
fn localized_string(base: usize, hash: u32) -> Option<String> {
    if hash == 0 {
        return None;
    }
    type GetText = unsafe extern "system" fn(u32, u32) -> usize;
    // SAFETY: verified at load; returns a C string pointer or null when second arg is 0.
    let ptr = unsafe { game::<GetText>(base, TEXT_GET_LOCALIZED)(hash, 0) };
    let raw = read_cstr(ptr, 160)?;
    clean_gxt_text(&raw)
}

/// The image the cheats act on (set at start; a test's fake one).
static BASE: AtomicUsize = AtomicUsize::new(0);
/// What [`verify`] found, once the image is there.
static ALLOWED: OnceLock<Vec<(Cheat, Result<(), String>)>> = OnceLock::new();

/// Rich cheat dispatch table keyed by u32 ticket (so `COPY_U32` closures work
/// for arbitrary 64-bit vehicle hashes, clothing hashes, etc.).
static NEXT_TICKET: AtomicU32 = AtomicU32::new(1);
static DISPATCH_SLOTS: Mutex<VecDeque<(u32, Cheat)>> = Mutex::new(VecDeque::new());

fn stash_cheat(cheat: Cheat) -> u32 {
    let mut ticket = NEXT_TICKET.fetch_add(1, Relaxed);
    if ticket == 0 || ticket == TICK_SENTINEL {
        ticket = NEXT_TICKET.fetch_add(2, Relaxed);
    }
    let mut slots = DISPATCH_SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    if slots.len() >= 64 {
        slots.pop_front();
    }
    slots.push_back((ticket, cheat));
    ticket
}

fn take_stashed(ticket: u32) -> Option<Cheat> {
    let mut slots = DISPATCH_SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    let pos = slots.iter().position(|(id, _)| *id == ticket)?;
    slots.remove(pos).map(|(_, c)| c)
}

/// Persistent toggle & spawner state.
static GOD: AtomicBool = AtomicBool::new(false);
static NEVER_WANTED: AtomicBool = AtomicBool::new(false);
static VEH_GOD: AtomicBool = AtomicBool::new(false);
static INF_AMMO: AtomicBool = AtomicBool::new(false);
static AIM_ASSIST: AtomicBool = AtomicBool::new(false);
static ONE_SHOT_MODE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static LOCKON_HOOKED: AtomicBool = AtomicBool::new(false);
static DAMAGE_HOOKED: AtomicBool = AtomicBool::new(false);
static TICK_LAST: AtomicU64 = AtomicU64::new(0);
static GOD_REFILLS: AtomicU64 = AtomicU64::new(0);
static GOD_LOGGED: AtomicU64 = AtomicU64::new(0);
/// Entity ID of the last vehicle we spawned (for Warp / Delete).
static LAST_SPAWNED_VEH_ID: AtomicU32 = AtomicU32::new(0);
/// Catalog refresh state: tracks last discovered ped model hash & count.
static CATALOGS_LOADED: AtomicBool = AtomicBool::new(false);
static LAST_CATALOG_CHECK_MS: AtomicU64 = AtomicU64::new(0);
static LAST_PED_MODEL_HASH: AtomicU64 = AtomicU64::new(0);

fn any_ticking() -> bool {
    GOD.load(Relaxed)
        || NEVER_WANTED.load(Relaxed)
        || VEH_GOD.load(Relaxed)
        || INF_AMMO.load(Relaxed)
        || !CATALOGS_LOADED.load(Relaxed)
        || feed::cheats_enabled()
}

fn sync_ticking() {
    feed::set_cheat_ticking(any_ticking());
}

/// Starts the check of the image at `base`.
pub(crate) fn start(base: usize) {
    if base == 0 {
        return;
    }
    BASE.store(base, Relaxed);
    feed::set_cheat_thread_point(thread_point);
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("victory-title-cheats".into()).spawn(move || {
            std::thread::sleep(Duration::from_secs(1));
            crate::bench::tools_start(base);
            let allowed = verify(base);
            let bad: Vec<String> = allowed.iter().filter_map(|(c, a)| a.as_ref().err().map(|why| format!("{}: {why}", c.label()))).collect();
            if bad.is_empty() {
                tracing::info!("title cheats: all game functions verified (revamped Cheats tab ready)");
            } else {
                tracing::info!(not_offered = %bad.join(" | "), "title cheats: some are not offered");
            }
            feed::publish_cheats(allowed.clone());
            let _ = ALLOWED.set(allowed);
            // Enable ticking briefly so catalogs auto-populate once in world.
            sync_ticking();
        });
    });
}

fn thread_has_queues() -> bool {
    let tls: usize;
    // SAFETY: reads the TEB's TLS array pointer (gs:[0x58] on x64 Windows).
    unsafe { std::arch::asm!("mov {}, qword ptr gs:[0x58]", out(reg) tls, options(nostack, readonly, preserves_flags)) };
    let base = BASE.load(Relaxed);
    let fallback = peek(base + PHASE_FALLBACK + PHASE as usize * 4, 4).map(|v| v as u32 as i32);
    block_has_queues(tls, victory_loader::image_tls_index(), fallback)
}

fn block_has_queues(tls: usize, index: u32, fallback: Option<i32>) -> bool {
    let ready = || -> Option<bool> {
        let block = peek(tls + index as usize * 8, 8)? as usize;
        let initialised = peek(block + 8, 1)? != 0;
        let queues = peek(block + 0x1400, 8)? as usize;
        let mut queue = peek(queues + PHASE as usize * 8, 8)?;
        if queue == 0
            && let Some(other) = fallback.filter(|&f| (0..32).contains(&f))
        {
            queue = peek(queues + other as usize * 8, 8)?;
        }
        Some(initialised && queues != 0 && queue != 0)
    };
    tls != 0 && ready().unwrap_or(false)
}

fn thread_point() {
    point(false);
}

pub(crate) fn update_point() {
    static ON: OnceLock<bool> = OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("VICTORY_CHEATS_ON_UPDATE").is_none_or(|v| v != "0"))
        && (feed::cheats_pending() || any_ticking() || !feed::cheats_enabled())
    {
        point(true);
    }
}

pub(crate) fn queue_point(_phase: i32, _closure: usize) {
    if !feed::cheat_wants_thread() {
        return;
    }
    thread_local! {
        static INSIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if INSIDE.with(|i| i.replace(true)) {
        return;
    }
    let _ = std::panic::catch_unwind(|| point(false));
    INSIDE.with(|i| i.set(false));
}

fn say_queues(on_update: bool, has: bool) {
    static SEEN: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    let thread = crate::title_settings::thread_id();
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() >= 8 || seen.contains(&thread) {
        return;
    }
    seen.push(thread);
    tracing::info!(thread, on_update, has_queues = has, "title cheats: a thread of the game's called in with a cheat waiting");
}

fn millis_since_start() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}

fn tick_due() -> bool {
    // God mode refills every 100 ms: a test left running unattended should
    // not end in a death between two refills.
    let every = if GOD.load(Relaxed) { Duration::from_millis(100) } else { TICK_EVERY };
    millis_since_start().saturating_sub(TICK_LAST.load(Relaxed)) >= every.as_millis() as u64
}

fn is_allowed(allowed: &[(Cheat, Result<(), String>)], cheat: Cheat) -> Result<(), String> {
    allowed
        .iter()
        .find(|a| a.0 == cheat.kind())
        .map(|a| a.1.clone())
        .unwrap_or_else(|| Err("Unknown cheat.".to_owned()))
}

fn point(on_update: bool) {
    if !feed::cheats_enabled() {
        feed::drop_cheat_requests("Not made: the Cheats tab was turned off.");
        let mut turned_off = false;
        if GOD.swap(false, Relaxed) {
            feed::set_god_mode(false);
            feed::cheat_outcome(Cheat::GodMode(false), Outcome::Applied, "Off: the Cheats tab was turned off.".to_owned());
            turned_off = true;
        }
        if NEVER_WANTED.swap(false, Relaxed) {
            feed::set_never_wanted(false);
            turned_off = true;
        }
        if VEH_GOD.swap(false, Relaxed) {
            feed::set_vehicle_god_mode(false);
            turned_off = true;
        }
        if INF_AMMO.swap(false, Relaxed) {
            feed::set_infinite_ammo(false);
            let base = BASE.load(Relaxed);
            if base != 0
                && let Some(allowed) = ALLOWED.get()
                && is_allowed(allowed, Cheat::InfiniteAmmo(false)).is_ok()
                && let Some(ped) = peek(base + PLAYER_PED, 8).filter(|&p| p != 0)
            {
                let _ = set_infinite_ammo_flag(base, ped as usize, false);
            }
            turned_off = true;
        }
        if AIM_ASSIST.swap(false, Relaxed) {
            feed::set_aim_assist(false);
            turned_off = true;
        }
        if ONE_SHOT_MODE.swap(0, Relaxed) != 0 {
            feed::set_one_shot_mode(0);
            turned_off = true;
        }
        if turned_off {
            sync_ticking();
        }
        return;
    }
    let base = BASE.load(Relaxed);
    let Some(allowed) = ALLOWED.get() else { return };
    if base == 0 {
        return;
    }
    let want_tick = any_ticking() && tick_due();
    if !feed::cheats_pending() && !want_tick {
        return;
    }
    let has_queues = thread_has_queues();
    if feed::cheats_pending() {
        say_queues(on_update, has_queues);
    }
    if !has_queues && !on_update {
        static SAID: AtomicBool = AtomicBool::new(false);
        if feed::cheat_request_age().is_some_and(|age| age > Duration::from_secs(5)) && !SAID.swap(true, Relaxed) {
            tracing::info!("title cheats: a cheat waits; the game's calls into ours so far came from threads without its task queues");
        }
        return;
    }
    let hand = |ticket: u32| {
        if has_queues {
            hand_to_game(base, ticket);
        } else {
            run(&ticket);
        }
    };
    while let Some(cheat) = feed::take_cheat_request() {
        match is_allowed(allowed, cheat) {
            Ok(()) if has_queues => queue(base, cheat),
            Ok(()) => {
                tracing::info!(
                    cheat = cheat.label(),
                    thread = crate::title_settings::thread_id(),
                    "title cheats: made at once on the game's update thread (it has no task queues)"
                );
                let ticket = stash_cheat(cheat);
                run(&ticket);
            }
            Err(why) => feed::cheat_outcome(cheat, Outcome::Refused, why),
        }
    }
    if want_tick {
        TICK_LAST.store(millis_since_start(), Relaxed);
        hand(TICK_SENTINEL);
    }
}

/// A closure as the game's task queue / async callbacks take it.
#[repr(C)]
struct Closure {
    data: *const u8,
    invoke: usize,
    manage: usize,
    finish: usize,
}

fn queue(base: usize, cheat: Cheat) {
    tracing::info!(cheat = cheat.label(), thread = crate::title_settings::thread_id(), "title cheats: handed to the game's task queue");
    feed::cheat_outcome(cheat, Outcome::Waiting, "Handed to the game's update; waiting for it to run.".to_owned());
    let ticket = stash_cheat(cheat);
    hand_to_game(base, ticket);
}

fn hand_to_game(base: usize, ticket: u32) {
    let closure = Closure {
        data: (&ticket as *const u32).cast(),
        invoke: run as *const () as usize,
        manage: base + COPY_U32,
        finish: base + NOTHING,
    };
    type RunInPhase = unsafe extern "system" fn(i32, *const Closure);
    // SAFETY: verified at load; copies the 4-byte capture before returning.
    unsafe {
        game::<RunInPhase>(base, RUN_IN_PHASE)(PHASE, &closure);
    }
}

extern "system" fn run(ticket: *const u32) {
    // SAFETY: the capture the queue copied from ours.
    let ticket = unsafe { ticket.read() };
    let base = BASE.load(Relaxed);
    if ticket == TICK_SENTINEL {
        let _ = std::panic::catch_unwind(|| periodic_tick(base));
        return;
    }
    let Some(cheat) = take_stashed(ticket) else { return };
    let done = std::panic::catch_unwind(|| apply(base, cheat)).unwrap_or_else(|_| Err("a panic in our code".to_owned()));
    match done {
        Ok(text) => {
            tracing::info!(cheat = cheat.label(), what = %text, "title cheats: made by the game");
            feed::cheat_outcome(cheat, Outcome::Applied, text);
        }
        Err(why) => {
            tracing::info!(cheat = cheat.label(), why = %why, "title cheats: not made");
            feed::cheat_outcome(cheat, Outcome::Refused, why);
        }
    }
}

type Entity = unsafe extern "system" fn(usize);
type EntityToComponent = unsafe extern "system" fn(u32) -> usize;

unsafe fn game<T: Copy>(base: usize, at: usize) -> T {
    // SAFETY: by the caller; `T` is a function pointer type.
    unsafe { std::mem::transmute_copy::<usize, T>(&(base + at)) }
}

fn wanted_level(base: usize, ped: usize) -> Option<i32> {
    let id = peek(ped + ENTITY_ID, 4)? as u32;
    let component = unsafe { game::<EntityToComponent>(base, WANTED_OF)(id) };
    (component != 0).then(|| peek(component + WANTED_LEVEL, 4).map(|v| v as i32)).flatten()
}

fn health(base: usize, ped: usize) -> Option<(f32, f32)> {
    type HealthOf = unsafe extern "system" fn(usize, u8) -> usize;
    let component = unsafe { game::<HealthOf>(base, HEALTH_OF)(ped, 0) };
    if component == 0 {
        return None;
    }
    let f = |at: usize| peek(component + at, 4).map(|v| f32::from_bits(v as u32));
    Some((f(0x40)?, f(0x38)?))
}

fn repair_vehicle_ptr(base: usize, vehicle: usize) -> Result<usize, String> {
    unsafe { game::<Entity>(base, REPAIR_VEHICLE)(vehicle) };
    let id = peek(vehicle + ENTITY_ID, 4).ok_or("the vehicle cannot be read")? as u32;
    let parts = unsafe { game::<EntityToComponent>(base, VEHICLE_PARTS)(id) };
    let count = if parts == 0 { 0 } else { peek(parts + 0xc4, 4).unwrap_or(0) as usize };
    let list = if count == 0 { 0 } else { peek(parts + 0xc8, 8).unwrap_or(0) as usize };
    if list != 0 {
        for i in 0..count {
            unsafe { game::<Entity>(base, REPAIR_PART)(list + i * 0x14) };
        }
    }
    Ok(if list != 0 { count } else { 0 })
}

fn apply(base: usize, cheat: Cheat) -> Result<String, String> {
    let ped = peek(base + PLAYER_PED, 8).unwrap_or(0) as usize;
    let needs_ped = !matches!(
        cheat,
        Cheat::NextWeather
            | Cheat::SetWeather { .. }
            | Cheat::SetHour(_)
            | Cheat::SetTime { .. }
            | Cheat::FreezeTime(_)
            | Cheat::GodMode(false)
            | Cheat::NeverWanted(false)
            | Cheat::VehicleGodMode(false)
            | Cheat::InfiniteAmmo(false)
            | Cheat::AimAssist(_)
            | Cheat::OneShotMode(_)
            | Cheat::RefreshCatalogs
            | Cheat::SpeedBoost(_)
            | Cheat::Fly(_)
            | Cheat::SetRelationship(_)
            | Cheat::SetCharacterProfile { .. }
    );
    if ped == 0 && needs_ped {
        return Err("No player in the world yet (the game's player pointer is empty).".to_owned());
    }
    match cheat {
        Cheat::Heal => {
            let id = peek(ped + ENTITY_ID, 4).ok_or("the player cannot be read")? as u32;
            type Guard = unsafe extern "system" fn(u32) -> u8;
            if unsafe { game::<Guard>(base, HEAL_GUARD)(id) } & 1 != 0 {
                return Err("The game does not heal the player now (dead, or a state it keeps).".to_owned());
            }
            let before = health(base, ped);
            unsafe { game::<Entity>(base, REFILL_HEALTH)(ped) };
            Ok(match (before, health(base, ped)) {
                (Some((was, _)), Some((now, most))) => format!("Health {was:.0} -> {now:.0} (max {most:.0})."),
                _ => "Refilled health.".to_owned(),
            })
        }
        Cheat::ClearWanted => {
            let before = wanted_level(base, ped);
            type SetWanted = unsafe extern "system" fn(usize, i32, u8, u8, u8);
            unsafe { game::<SetWanted>(base, SET_WANTED)(ped, 0, 1, 1, 1) };
            match (before, wanted_level(base, ped)) {
                (Some(was), Some(0)) => Ok(format!("Wanted level {was} -> 0.")),
                (_, Some(now)) => Err(format!("Wanted level {now} (clearing).")),
                _ => Ok("Cleared wanted level.".to_owned()),
            }
        }
        Cheat::WantedUp | Cheat::WantedDown => {
            let before = wanted_level(base, ped);
            let at = if cheat == Cheat::WantedUp { WANTED_UP } else { WANTED_DOWN };
            unsafe { game::<Entity>(base, at)(ped) };
            match (before, wanted_level(base, ped)) {
                (Some(was), Some(now)) if was != now => Ok(format!("Wanted level {was} -> {now}.")),
                (Some(was), Some(_)) => Err(format!("Wanted level stays {was}.")),
                _ => Ok("Updated wanted level.".to_owned()),
            }
        }
        Cheat::NeverWanted(on) => {
            NEVER_WANTED.store(on, Relaxed);
            feed::set_never_wanted(on);
            sync_ticking();
            if on && ped != 0 {
                type SetWanted = unsafe extern "system" fn(usize, i32, u8, u8, u8);
                unsafe { game::<SetWanted>(base, SET_WANTED)(ped, 0, 1, 1, 1) };
            }
            Ok(if on { "Never wanted enabled.".to_owned() } else { "Never wanted disabled.".to_owned() })
        }
        Cheat::RepairVehicle => {
            let vehicle = peek(base + PLAYER_VEHICLE, 8).unwrap_or(0) as usize;
            if vehicle == 0 {
                return Err("No current vehicle.".to_owned());
            }
            let parts = repair_vehicle_ptr(base, vehicle)?;
            Ok(format!("Repaired vehicle ({parts} parts)."))
        }
        Cheat::VehicleGodMode(on) => {
            VEH_GOD.store(on, Relaxed);
            feed::set_vehicle_god_mode(on);
            sync_ticking();
            if on {
                let vehicle = peek(base + PLAYER_VEHICLE, 8).unwrap_or(0) as usize;
                if vehicle != 0 {
                    let _ = repair_vehicle_ptr(base, vehicle);
                }
            }
            Ok(if on { "Vehicle god mode enabled.".to_owned() } else { "Vehicle god mode disabled.".to_owned() })
        }
        Cheat::FlipVehicle => flip_vehicle(base),
        Cheat::DeleteVehicle => delete_vehicle(base),
        Cheat::WarpIntoLastVehicle => warp_into_last_vehicle(base, ped),
        Cheat::NextWeather => {
            let types = || Some((peek(base + WEATHER_FROM, 4)? as u32, peek(base + WEATHER_TO, 4)? as u32));
            let before = types();
            type Step = unsafe extern "system" fn();
            unsafe { game::<Step>(base, NEXT_WEATHER)() };
            refresh_weather_catalog(base);
            Ok(match (before, types()) {
                (Some(was), Some(now)) => format!("Weather {}/{} -> {}/{}.", was.0, was.1, now.0, now.1),
                _ => "Cycled to next weather.".to_owned(),
            })
        }
        Cheat::SetWeather { index, lock } => set_weather_immediate(base, index, lock),
        Cheat::SetHour(hour) => set_clock_time(base, hour, 0, true),
        Cheat::SetTime { hour, minute } => set_clock_time(base, hour, minute, false),
        Cheat::FreezeTime(on) => freeze_time(base, on),
        Cheat::SpawnVehicle { hash, warp_in } => spawn_vehicle_by_hash(base, ped, hash, warp_in),
        Cheat::AddCash => add_cash(base),
        Cheat::GodMode(on) => {
            GOD.store(on, Relaxed);
            feed::set_god_mode(on);
            sync_ticking();
            if !on {
                return Ok(format!("God mode off ({} refills while on).", GOD_REFILLS.load(Relaxed)));
            }
            GOD_REFILLS.store(0, Relaxed);
            Ok(match health(base, ped) {
                Some((now, most)) => format!("God mode on ({now:.0}/{most:.0} HP)."),
                None => "God mode on.".to_owned(),
            })
        }
        Cheat::EquipClothing { hash, is_outfit } => equip_clothing(base, ped, hash, is_outfit),
        Cheat::RemoveClothing { hash, is_outfit } => remove_clothing(base, ped, hash, is_outfit),
        Cheat::RefreshCatalogs => Ok(refresh_all_catalogs(base, true)),
        // Teleport, speed and fly all move the player through the bench
        // module's own byte-checked SetMatrix hook; without it speed and fly
        // would say "on" and do nothing.
        Cheat::Teleport { .. } | Cheat::SpeedBoost(2..) | Cheat::Fly(1..) if !crate::bench::tools_teleport_ok() => {
            Err("Not available: the player-move hook did not match this build.".to_owned())
        }
        Cheat::Teleport { .. } => {
            let (x, y, z, heading) = cheat.teleport_target().ok_or("no position")?;
            if !(x.is_finite() && y.is_finite() && z.is_finite()) || x.abs() > 1.0e6 || y.abs() > 1.0e6 || z.abs() > 1.0e5 {
                return Err(format!("Not a world position: ({x}, {y}, {z})."));
            }
            crate::bench::tools_teleport(x, y, z, heading).map(|_| match heading {
                Some(h) => format!("Teleported to ({x:.1}, {y:.1}, {z:.1}), heading {h:.0}."),
                None => format!("Teleported to ({x:.1}, {y:.1}, {z:.1})."),
            })
        }
        Cheat::SpeedBoost(times) => {
            feed::set_speed_boost(times);
            Ok(if times > 1 { format!("Speed x{times} on foot and in vehicles.") } else { "Speed multiplier off.".to_owned() })
        }
        Cheat::Fly(speed) => {
            feed::set_fly_speed(speed);
            Ok(if speed > 0 {
                format!("Fly mode at {speed} m/s: arrow keys move and turn, Page Up/Down climb and sink, Shift x4.")
            } else {
                "Fly mode off.".to_owned()
            })
        }
        Cheat::SetCash(dollars) => set_area_cash(base, "Cash", &AREA_WALLET_ALL, dollars),
        Cheat::SetBuckMe(dollars) => set_area_cash(base, "BuckMe", &[AREA_BUCKME], dollars),
        Cheat::ResetTestState(dollars) => reset_test_state(base, dollars),
        Cheat::SetRelationship(tier) => set_relationship(base, tier),
        Cheat::SetCharacterProfile { who, score } => set_character_profile(base, who, score),
        Cheat::SetPhysicalLevel { slot, level } => set_physical_level(base, ped, slot, level),
        Cheat::SetFitnessStat { owner, stat, value } => set_fitness_stat(base, ped, owner, stat, value),
        Cheat::InfiniteAmmo(on) => {
            if on {
                set_infinite_ammo_flag(base, ped, true)?;
                INF_AMMO.store(true, Relaxed);
                feed::set_infinite_ammo(true);
                sync_ticking();
                Ok("Infinite ammo enabled.".to_owned())
            } else {
                INF_AMMO.store(false, Relaxed);
                feed::set_infinite_ammo(false);
                sync_ticking();
                if ped != 0 {
                    let _ = set_infinite_ammo_flag(base, ped, false);
                }
                Ok("Infinite ammo disabled.".to_owned())
            }
        }
        Cheat::AimAssist(on) => {
            if on && !LOCKON_HOOKED.load(Relaxed) {
                install_abs_jump(base + GET_LOCKON_MODE, lockon_mode_hook as *const () as usize, 17)?;
                LOCKON_HOOKED.store(true, Relaxed);
            }
            AIM_ASSIST.store(on, Relaxed);
            feed::set_aim_assist(on);
            Ok(if on {
                "Hard aim lock-on enabled (LT auto-locks onto targets).".to_owned()
            } else {
                "Hard aim lock-on disabled.".to_owned()
            })
        }
        Cheat::OneShotMode(mode) => {
            if mode > 2 {
                return Err(format!("Unknown one-shot mode: {mode}."));
            }
            if mode != 0 && !DAMAGE_HOOKED.load(Relaxed) {
                install_abs_jump(base + CALCULATE_DAMAGE, damage_calc_hook as *const () as usize, 14)?;
                DAMAGE_HOOKED.store(true, Relaxed);
            }
            ONE_SHOT_MODE.store(mode, Relaxed);
            feed::set_one_shot_mode(mode);
            Ok(match mode {
                1 => "1-shot kill enabled for player shots.".to_owned(),
                2 => "1-shot incapacitate enabled for player shots.".to_owned(),
                _ => "One-shot mode disabled.".to_owned(),
            })
        }
    }
}

/// The slot of the character record keyed `key` in the relationship
/// manager's table, if there is one.
fn character_slot(mgr: usize, key: u32) -> Option<usize> {
    let buckets = (peek(mgr + REL_BUCKETS, 4)? as u32 & 0x0fff_ffff) as usize;
    let table = peek(mgr + REL_TABLE, 8)? as usize;
    if table == 0 || buckets > 64 {
        return None;
    }
    for b in 0..buckets {
        let bucket = table + b * REL_BUCKET_BYTES;
        let control = read(bucket, 16)?;
        for (i, &c) in control.iter().enumerate() {
            let slot = bucket + 0x10 + i * REL_SLOT_BYTES;
            if c & 0x80 == 0 && peek(slot, 4).map(|k| k as u32) == Some(key) {
                return Some(slot);
            }
        }
    }
    None
}

/// Jason's and Lucia's Criminal Profile scores.
fn read_character_profiles(base: usize) -> [Option<f32>; 2] {
    let Some(mgr) = peek(base + RELATIONSHIP_MGR, 8).filter(|m| *m != 0).map(|m| m as usize) else { return [None, None] };
    [KEY_JASON, KEY_LUCIA].map(|key| {
        character_slot(mgr, key)
            .and_then(|slot| peek(slot + REL_PROFILE, 4))
            .map(|v| f32::from_bits(v as u32))
            .filter(|v| v.is_finite())
    })
}

/// Sets Jason's (`who` 1) or Lucia's (2) Criminal Profile score
/// (`-100..=100`); the pause menu shows it the next time it is opened.
fn set_character_profile(base: usize, who: u8, score: i8) -> Result<String, String> {
    let (name, key) = match who {
        1 => ("Jason", KEY_JASON),
        2 => ("Lucia", KEY_LUCIA),
        _ => return Err(format!("Unknown character {who}.")),
    };
    let mgr = peek(base + RELATIONSHIP_MGR, 8).filter(|m| *m != 0).ok_or("The relationship manager is not ready yet.")? as usize;
    let slot = character_slot(mgr, key).ok_or_else(|| format!("{name}'s record is not loaded yet."))?;
    let before = peek(slot + REL_PROFILE, 4).map(|v| f32::from_bits(v as u32));
    let score = f32::from(score.clamp(-100, 100));
    // SAFETY: the slot the table walk found (its key read back as `key`); the
    // profile is the `f32` the pause menu shows.
    unsafe { ((slot + REL_PROFILE) as *mut f32).write_unaligned(score) };
    feed::publish_character_profiles(read_character_profiles(base));
    let was = before.map_or("?".to_owned(), |b| format!("{} ({b:.0})", feed::criminal_profile_label(b)));
    Ok(format!(
        "{name}'s criminal profile {was} -> {} ({score:.0}); reopen the pause menu to see it.",
        feed::criminal_profile_label(score)
    ))
}

/// Reads Jason & Lucia's relationship from the manager (`[+0xa94b7a8]`).
fn read_relationship(base: usize) -> Option<feed::RelationshipState> {
    let mgr = peek(base + RELATIONSHIP_MGR, 8)? as usize;
    if mgr == 0 {
        return None;
    }
    let score = peek(mgr + CP_SCORE, 4)? as i32;
    let tier = (peek(mgr + CP_TIER, 4)? as i32).clamp(0, 3) as u8;
    let irredeemable = peek(mgr + CP_LOCK_IRREDEEMABLE, 1)? != 0;
    Some(feed::RelationshipState { tier, score, irredeemable })
}

fn refresh_relationship(base: usize) {
    if let Some(allowed) = ALLOWED.get()
        && is_allowed(allowed, Cheat::SetRelationship(0)).is_ok()
    {
        feed::publish_relationship(read_relationship(base));
        feed::publish_character_profiles(read_character_profiles(base));
    }
}

/// Sets Jason & Lucia's relationship to level `0..=3` (1/4 to 4/4), or one
/// level down (`10`) / up (`11`), through the game's own setters (they send
/// its change events), after clearing the story's caps and locks on it.
fn set_relationship(base: usize, req: u8) -> Result<String, String> {
    let mgr = peek(base + RELATIONSHIP_MGR, 8).unwrap_or(0) as usize;
    if mgr == 0 {
        return Err("The relationship manager is not ready yet.".to_owned());
    }
    let before = read_relationship(base);
    let cur = before.map_or(0, |s| s.effective_tier());
    let tier = match req {
        0..=3 => req,
        10 => cur.saturating_sub(1),
        11 => (cur + 1).min(3),
        _ => return Err(format!("Unknown relationship level: {req}.")),
    };
    // SAFETY: `mgr` is the live manager (its pointer's users byte-checked in
    // `CHECKS`); on the game's update. The locks (`+0x190`, `+0x191`) and the
    // story's lowest and highest score (`+0x18c`, `+0x188`) would hold the
    // level where the story put it.
    unsafe {
        *((mgr + CP_LOCK_CLEAN) as *mut u8) = 0;
        *((mgr + CP_LOCK_IRREDEEMABLE) as *mut u8) = 0;
        *((mgr + CP_MIN_SCORE) as *mut i32) = 0;
        let most = (mgr + CP_MAX_SCORE) as *mut i32;
        if most.read() < 100 {
            most.write(100);
        }
    }
    type Threshold = unsafe extern "system" fn(u32) -> i32;
    type SetTier = unsafe extern "system" fn(i32);
    type SetScore = unsafe extern "system" fn(i32, u32);
    let lookup = |hash: u32, fallback: i32| -> i32 {
        // SAFETY: `RELATIONSHIP_THRESHOLD` is byte-verified at load.
        let v = unsafe { game::<Threshold>(base, RELATIONSHIP_THRESHOLD)(hash) };
        if (0..=100).contains(&v) && (hash == CP_HASH_PROFESSIONAL || v > 0) { v } else { fallback }
    };
    // (The level's lowest score: the four thresholds the game tunes.)
    let score = match tier {
        0 => lookup(CP_HASH_PROFESSIONAL, 0),
        1 => lookup(CP_HASH_HARDENED, 30),
        2 => lookup(CP_HASH_VIOLENT, 60),
        _ => lookup(CP_HASH_PSYCHO, 85),
    };
    // SAFETY: byte-verified setters, on the game's update.
    unsafe {
        game::<SetTier>(base, RELATIONSHIP_SET_TIER)(i32::from(tier));
        game::<SetScore>(base, RELATIONSHIP_SET_SCORE)(score, 0);
    }
    let after = read_relationship(base);
    feed::publish_relationship(after);
    let level = |s: feed::RelationshipState| format!("{} ({}/4, score {})", s.label(), s.effective_tier() + 1, s.score);
    Ok(match (before, after) {
        (Some(was), Some(now)) => format!("Relationship {} -> {}; reopen the pause menu to see it.", level(was), level(now)),
        (_, Some(now)) => format!("Relationship set to {}.", level(now)),
        _ => format!("Relationship set to {} ({}/4).", feed::relationship_label(tier), tier + 1),
    })
}
#[repr(C)]
#[derive(Clone, Copy)]
struct StatId {
    base: u32,
    stat: u32,
    owner: u32,
}

fn fitness_owner_for_ped(base: usize, ped: usize) -> (&'static str, u32) {
    if ped != 0 && current_ped_is_female(base, ped) == Some(true) {
        ("Lucia", FITNESS_OWNER_LUCIA)
    } else {
        ("Jason", FITNESS_OWNER_JASON)
    }
}

fn read_fitness_stat(base: usize, stat_hash: u32, owner: u32) -> Option<i32> {
    let mgr = peek(base + STATS_MGR, 8)? as usize;
    if mgr == 0 {
        return None;
    }
    let id = StatId { base: FITNESS_BASE_HASH, stat: stat_hash, owner };
    type StatGetInt = unsafe extern "system" fn(usize, *const StatId) -> i32;
    // SAFETY: `STAT_GET_INT` is byte-verified at load and `mgr` is non-null.
    Some(unsafe { game::<StatGetInt>(base, STAT_GET_INT)(mgr + 8, &id) })
}

fn physical_attr_name(base: usize, slot: u8, name_hash: u32, can_localize: bool) -> String {
    if can_localize && let Some(loc) = localized_string(base, name_hash) {
        return loc;
    }
    match slot {
        0 => "Physical #1".to_owned(),
        1 => "Physical #2".to_owned(),
        2 => "Physical #3".to_owned(),
        _ => "Focus".to_owned(),
    }
}

fn read_physical_state(base: usize, ped: usize) -> Option<feed::PhysicalState> {
    if ped == 0 {
        return None;
    }
    let allowed = ALLOWED.get()?;
    let attrs_ok = is_allowed(allowed, Cheat::SetPhysicalLevel { slot: 0, level: 0 }).is_ok();
    let stats_ok = is_allowed(allowed, Cheat::SetFitnessStat { owner: 0, stat: 0, value: 0 }).is_ok();
    let can_localize = is_allowed(allowed, Cheat::RefreshCatalogs).is_ok();
    if !attrs_ok && !stats_ok {
        return None;
    }

    let (char_name, active_owner) = if stats_ok {
        fitness_owner_for_ped(base, ped)
    } else {
        ("Player", FITNESS_OWNER_JASON)
    };
    let mut state = feed::PhysicalState {
        character: char_name.to_owned(),
        attrs: Vec::with_capacity(4),
        fitness: [None; 4],
        fitness_jason: [None; 4],
        fitness_lucia: [None; 4],
    };

    if attrs_ok
        && let Some(entity_id) = peek(ped + ENTITY_ID, 4)
    {
        // SAFETY: `PED_ATTR_COMPONENT` is byte-verified at load.
        let comp = unsafe { game::<EntityToComponent>(base, PED_ATTR_COMPONENT)(entity_id as u32) };
        if comp != 0 {
            for (slot_idx, &attr_id) in PHYSICAL_ATTR_IDS.iter().enumerate() {
                let slot_off = ATTR_SLOTS_OFFSET + (attr_id as usize) * 8;
                let Some(attr) = peek(comp + slot_off, 8).filter(|&p| p != 0) else { continue };
                let attr = attr as usize;
                let Some(meta) = peek(attr + 0x10, 8).filter(|&p| p != 0) else { continue };
                let meta = meta as usize;
                let name_hash = peek(meta + 0x08, 4).unwrap_or(0) as u32;
                let base_rank = peek(attr + 0x18, 4).unwrap_or(0) as i32;
                let bonus_rank = peek(attr + 0x1c, 4).unwrap_or(0) as i32;
                let min_rank = peek(attr + 0x20, 4).unwrap_or(0) as i32;
                let max_rank = peek(attr + 0x28, 4).unwrap_or(0) as i32;
                let points = peek(attr + 0x2c, 4).unwrap_or(0) as i32;
                state.attrs.push(feed::PhysicalAttrEntry {
                    slot: slot_idx as u8,
                    attr_id,
                    name: physical_attr_name(base, slot_idx as u8, name_hash, can_localize),
                    rank: base_rank.saturating_add(bonus_rank),
                    base_rank,
                    min_rank,
                    max_rank,
                    points,
                });
            }
        }
    }

    if stats_ok {
        for (i, &hash) in FITNESS_STAT_HASHES.iter().enumerate() {
            state.fitness_jason[i] = read_fitness_stat(base, hash, FITNESS_OWNER_JASON);
            state.fitness_lucia[i] = read_fitness_stat(base, hash, FITNESS_OWNER_LUCIA);
            state.fitness[i] = if active_owner == FITNESS_OWNER_LUCIA {
                state.fitness_lucia[i]
            } else {
                state.fitness_jason[i]
            };
        }
    }

    Some(state)
}

fn refresh_physical_state(base: usize, ped: usize) {
    if let Some(state) = read_physical_state(base, ped) {
        feed::publish_physical_state(state);
    }
}

fn set_physical_level(base: usize, ped: usize, slot: u8, level: u8) -> Result<String, String> {
    let entity_id = peek(ped + ENTITY_ID, 4).ok_or("the player cannot be read")? as u32;
    // SAFETY: `PED_ATTR_COMPONENT` is byte-verified at load.
    let comp = unsafe { game::<EntityToComponent>(base, PED_ATTR_COMPONENT)(entity_id) };
    if comp == 0 {
        return Err("Player attribute component is not ready yet.".to_owned());
    }
    let slots: &[u8] = if slot == u8::MAX {
        &[0, 1, 2, 3]
    } else if slot < 4 {
        std::slice::from_ref(&slot)
    } else {
        return Err(format!("Unknown physical attribute slot: {slot}."));
    };

    type SetPoints = unsafe extern "system" fn(usize, i32);
    let can_localize = ALLOWED.get().is_some_and(|a| is_allowed(a, Cheat::RefreshCatalogs).is_ok());
    let mut updated = Vec::new();

    for &s in slots {
        let attr_id = PHYSICAL_ATTR_IDS[s as usize];
        let slot_off = ATTR_SLOTS_OFFSET + (attr_id as usize) * 8;
        let Some(attr) = peek(comp + slot_off, 8).filter(|&p| p != 0).map(|p| p as usize) else {
            continue;
        };
        let Some(meta) = peek(attr + 0x10, 8).filter(|&p| p != 0).map(|p| p as usize) else {
            continue;
        };
        let Some(rank_table) = peek(meta + 0x10, 8).filter(|&p| p != 0).map(|p| p as usize) else {
            continue;
        };
        let count = peek(rank_table + 0x10, 2).unwrap_or(0) as usize;
        let pts_arr = peek(rank_table + 0x08, 8).unwrap_or(0) as usize;
        if count == 0 || pts_arr == 0 {
            continue;
        }
        let min_rank = peek(attr + 0x20, 4).unwrap_or(0) as i32;
        let max_rank = peek(attr + 0x28, 4).unwrap_or(0) as i32;
        let target_rank = if level == u8::MAX {
            max_rank
        } else {
            (level as i32).clamp(min_rank, max_rank)
        };
        let idx = target_rank.clamp(0, count.saturating_sub(1) as i32) as usize;
        let Some(target_pts) = peek(pts_arr + idx * 4, 4).map(|v| v as i32) else {
            continue;
        };
        let name_hash = peek(meta + 0x08, 4).unwrap_or(0) as u32;
        let name = physical_attr_name(base, s, name_hash, can_localize);

        // SAFETY: `ATTR_SET_POINTS` is byte-verified at load and runs on the game's update phase.
        unsafe { game::<SetPoints>(base, ATTR_SET_POINTS)(attr, target_pts) };
        let new_rank = peek(attr + 0x18, 4).unwrap_or(target_rank as u64) as i32;
        updated.push(format!("{name} Lv {new_rank}/{max_rank}"));
    }

    refresh_physical_state(base, ped);
    if updated.is_empty() {
        return Err("No physical attributes were active on the player ped.".to_owned());
    }
    Ok(format!("Physical level: {}.", updated.join(", ")))
}

fn set_fitness_stat(base: usize, ped: usize, owner_sel: u8, stat: u8, value: i32) -> Result<String, String> {
    if stat as usize >= FITNESS_STAT_HASHES.len() {
        return Err(format!("Unknown fitness stat index: {stat}."));
    }
    let mgr = peek(base + STATS_MGR, 8).unwrap_or(0) as usize;
    if mgr == 0 {
        return Err("Stats manager is not ready yet.".to_owned());
    }
    let (char_name, owner) = match owner_sel {
        1 => ("Jason", FITNESS_OWNER_JASON),
        2 => ("Lucia", FITNESS_OWNER_LUCIA),
        _ => fitness_owner_for_ped(base, ped),
    };
    let hash = FITNESS_STAT_HASHES[stat as usize];
    let before = read_fitness_stat(base, hash, owner);
    let id = StatId { base: FITNESS_BASE_HASH, stat: hash, owner };

    type StatSet = unsafe extern "system" fn(*const StatId, i32) -> u8;
    // SAFETY: `STAT_SET_WRAPPER` and `STAT_SET_INT` are byte-verified at load.
    let ok = unsafe { game::<StatSet>(base, STAT_SET_WRAPPER)(&id, value) };
    let after = read_fitness_stat(base, hash, owner);
    refresh_physical_state(base, ped);

    let label = feed::fitness_stat_label(stat);
    if ok == 0 && after != Some(value) {
        return Err(format!("The game refused to set {char_name}'s {label} stat to {value}."));
    }
    Ok(match (before, after) {
        (Some(was), Some(now)) => format!("{char_name} {label}: {was} -> {now}."),
        (_, Some(now)) => format!("{char_name} {label} set to {now}."),
        _ => format!("{char_name} {label} set to {value}."),
    })
}

/// The state a test begins from: health full, no wanted level, the current
/// vehicle repaired, the cash set to `dollars` (each part said, none stops
/// the others).
fn reset_test_state(base: usize, dollars: i64) -> Result<String, String> {
    let mut said = Vec::new();
    for cheat in [Cheat::Heal, Cheat::ClearWanted] {
        match apply(base, cheat) {
            Ok(_) => said.push(cheat.label().to_owned()),
            Err(why) => said.push(format!("{}: {why}", cheat.label())),
        }
    }
    let vehicle = peek(base + PLAYER_VEHICLE, 8).unwrap_or(0) as usize;
    if vehicle != 0 && is_allowed(ALLOWED.get().map_or(&[][..], Vec::as_slice), Cheat::RepairVehicle).is_ok() {
        match repair_vehicle_ptr(base, vehicle) {
            Ok(_) => said.push("vehicle repaired".to_owned()),
            Err(why) => said.push(format!("repair: {why}")),
        }
    }
    match set_area_cash(base, "BuckMe", &[AREA_BUCKME], dollars) {
        Ok(text) => said.push(text),
        Err(why) => said.push(format!("cash: {why}")),
    }
    Ok(format!("Reset: {}.", said.join("; ")))
}

/// What a walk of an inventory area found: the cash entries' counts.
struct CashEntries {
    entries: Vec<usize>,
    base: usize,
}

/// The count walk's callback, ours: the entry of the cash item in `node`, if
/// any, noted (`capture` holds a pointer to a [`CashEntries`]). Returns 1:
/// the walk goes on.
extern "system" fn note_cash_entry(capture: *const usize, node: *const u8, x: u32) -> u32 {
    type Lookup = unsafe extern "system" fn(usize, u32, u32, u32) -> usize;
    // SAFETY: the capture is ours (two pointers, copied by the game's closure
    // copy); the node is the walk's, as the game's own callback reads it.
    unsafe {
        let found = &mut *(capture.read() as *mut CashEntries);
        let container = (node.add(8) as *const usize).read_unaligned();
        let slot = u32::from((node.add(0x10) as *const u16).read_unaligned());
        let entry = game::<Lookup>(found.base, CASH_ENTRY_LOOKUP)(container, slot, CASH_ITEM, x);
        if entry != 0 && !found.entries.contains(&entry) {
            found.entries.push(entry);
        }
    }
    1
}

/// The cash entries of the player's inventory in `area` (as the game's count
/// walks them).
fn cash_entries(base: usize, record: usize, area: u32) -> Vec<usize> {
    type Live = unsafe extern "system" fn(u32, usize) -> u32;
    type Area = unsafe extern "system" fn(u32) -> usize;
    type Walk = unsafe extern "system" fn(usize, usize, *mut u8);
    let (Some(a), Some(b)) = (peek(record + 0xc, 4), peek(record + 0x10, 8)) else { return Vec::new() };
    if unsafe { game::<Live>(base, INVENTORY_LIVE)(a as u32, b as usize) } == 0 {
        return Vec::new();
    }
    let area = unsafe { game::<Area>(base, INVENTORY_AREA)(area) };
    if area == 0 {
        return Vec::new();
    }
    let mut found = CashEntries { entries: Vec::new(), base };
    // The closure as the count makes it: 0x50 bytes of storage from the first
    // 16-byte boundary past +8, the call at +0x50, the copy at +0x58 and the
    // finish at +0x60 (`CASH_WALK`); the base 8 past a 16-byte boundary, as
    // the game's own sits on its stack.
    #[repr(C, align(16))]
    struct Frame([u8; 0x80]);
    let mut frame = Frame([0; 0x80]);
    let closure = unsafe { frame.0.as_mut_ptr().add(8) };
    let capture: [usize; 2] = [&mut found as *mut CashEntries as usize, 0];
    unsafe {
        std::ptr::copy_nonoverlapping(capture.as_ptr().cast::<u8>(), closure.add(8), 16);
        (closure.add(0x50) as *mut usize).write_unaligned(note_cash_entry as *const () as usize);
        (closure.add(0x58) as *mut usize).write_unaligned(base + COPY_16_BYTES);
        (closure.add(0x60) as *mut usize).write_unaligned(base + NOTHING);
        game::<Walk>(base, INVENTORY_WALK)(record, area, closure);
    }
    found.entries
}

/// Sets a specific currency account (`areas`, e.g. Wallet Cash `0x545aa73a` or
/// BuckMe `0x96f2de61`) to exactly `target` dollars without clobbering the
/// other account. If no inventory entry exists in that account yet, grants a
/// matching reward package first so the game creates the entry.
fn set_area_cash(base: usize, label: &str, areas: &[u32], target: i64) -> Result<String, String> {
    if !(0..=2_000_000_000).contains(&target) {
        return Err(format!("{label} from $0 to $2,000,000,000."));
    }
    type Inventory = unsafe extern "system" fn() -> usize;
    type InventoryId = unsafe extern "system" fn(usize) -> u32;
    type Record = unsafe extern "system" fn(usize, u32) -> usize;
    type CashIn = unsafe extern "system" fn(u32, u32) -> i64;
    let inventory = unsafe { game::<Inventory>(base, PLAYER_INVENTORY)() };
    if inventory == 0 {
        return Err("The player has no inventory yet.".to_owned());
    }
    let id_fn = peek(inventory, 8).and_then(|vtable| peek(vtable as usize + 8, 8)).filter(|f| *f != 0).ok_or("Inventory unreadable.")?;
    let inventory_id = unsafe { std::mem::transmute::<usize, InventoryId>(id_fn as usize)(inventory) };
    let count_of = |list: &[u32]| list.iter().map(|area| unsafe { game::<CashIn>(base, CASH_IN)(inventory_id, *area) }).sum::<i64>();
    let manager = peek(base + INVENTORY_MANAGER, 8).filter(|m| *m != 0).ok_or("No inventory manager.")? as usize;
    let record = unsafe { game::<Record>(base, INVENTORY_RECORD)(manager, inventory_id) };
    if record == 0 {
        return Err("The player's inventory has no record.".to_owned());
    }
    let entries_of = |base: usize| -> Vec<usize> {
        let mut out = Vec::new();
        for &a in areas {
            for e in cash_entries(base, record, a) {
                if !out.contains(&e) {
                    out.push(e);
                }
            }
        }
        out
    };
    let before = count_of(areas);
    let mut found = entries_of(base);
    if found.is_empty() && target > 0 {
        // No entry in this account yet: ask the game to grant a cash package
        // targeting this area so the inventory allocates the entry cleanly.
        let _ = grant_cash_in_area(base, areas[0]);
        found = entries_of(base);
    }
    if found.is_empty() {
        let wallet_now = count_of(&AREA_WALLET_ALL);
        let buckme_now = count_of(&[AREA_BUCKME]);
        feed::publish_cash(Some(wallet_now));
        feed::publish_buckme(Some(buckme_now));
        return if target == 0 && before == 0 {
            Ok(format!("{label} $0."))
        } else {
            Err(format!("No {label} entry in the inventory yet (try earning/depositing $1 once)."))
        };
    }
    // Put the entire target amount into the primary entry and zero any extra
    // entries in this same account so the account total matches `target`.
    for (i, &entry) in found.iter().enumerate() {
        let want = if i == 0 { target } else { 0 };
        let now = peek(entry + ENTRY_COUNT, 8).ok_or("A cash entry is unreadable.")? as i64;
        if want != now {
            // SAFETY: `entry` came from the game's own container lookup; `+0x18`
            // is the `i64` count read by `CASH_COUNT_CALLBACK`.
            unsafe { ((entry + ENTRY_COUNT) as *mut i64).write_unaligned(want) };
        }
    }
    let after = count_of(areas);
    let wallet_now = count_of(&AREA_WALLET_ALL);
    let buckme_now = count_of(&[AREA_BUCKME]);
    let stash_now = count_of(&[AREA_STASH]);
    feed::publish_cash(Some(wallet_now));
    feed::publish_buckme(Some(buckme_now));
    if after == target {
        Ok(format!(
            "{label} {} -> {} (Cash {}, BuckMe {}, Stash {}).",
            dollars(before),
            dollars(after),
            dollars(wallet_now),
            dollars(buckme_now),
            dollars(stash_now),
        ))
    } else {
        Err(format!("{label} {} -> {} (asked {}).", dollars(before), dollars(after), dollars(target)))
    }
}

/// Grants one cash reward package preferring `prefer_area` so the game creates
/// an inventory entry for that currency account.
fn grant_cash_in_area(base: usize, prefer_area: u32) -> Result<(), String> {
    type Inventory = unsafe extern "system" fn() -> usize;
    type Grant = unsafe extern "system" fn(usize, *mut u32, *const RewardRequest, *mut u8);
    let inventory = unsafe { game::<Inventory>(base, PLAYER_INVENTORY)() };
    if inventory == 0 {
        return Err("No inventory.".to_owned());
    }
    let pkgs = cash_packages(base);
    let picked = pkgs
        .iter()
        .filter(|p| p.area == prefer_area)
        .min_by_key(|p| (p.amount, p.id))
        .or_else(|| pkgs.iter().min_by_key(|p| (p.amount, p.id)))
        .copied()
        .ok_or("No cash reward package.")?;
    let request = RewardRequest {
        vtable: base + REWARD_REQUEST,
        zero: 0,
        reason: REWARD_REASON,
        flag: 0,
        pad: [0; 3],
        package: picked.id,
        rest: [0; 9],
    };
    let mut transaction = 0u32;
    let mut flags = 0u8;
    unsafe { game::<Grant>(base, GRANT_REWARD)(inventory, &mut transaction, &request, &mut flags) };
    Ok(())
}

/// Patches `target` with a 14-byte x86-64 absolute jump (`jmp [rip+0]; dq dest`),
/// padding any remaining bytes up to `patch_len` with `0x90` NOPs.
fn install_abs_jump(target: usize, dest: usize, patch_len: usize) -> Result<(), String> {
    if !(14..=32).contains(&patch_len) {
        return Err("Invalid hook patch length.".to_owned());
    }
    let mut patch = [0x90u8; 32];
    patch[0..6].copy_from_slice(&[0xff, 0x25, 0x00, 0x00, 0x00, 0x00]);
    patch[6..14].copy_from_slice(&(dest as u64).to_le_bytes());
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
        use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let mut old = 0u32;
        // SAFETY: `target` was byte-verified in `CHECKS` before enabling this cheat.
        unsafe {
            if VirtualProtect(target as *const _, patch_len, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
                return Err("Could not make game code writable for hook.".to_owned());
            }
            std::ptr::copy_nonoverlapping(patch.as_ptr(), target as *mut u8, patch_len);
            let _ = FlushInstructionCache(GetCurrentProcess(), target as *const _, patch_len);
            let _ = VirtualProtect(target as *const _, patch_len, old, &mut old);
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (target, patch);
        Err("Hooks are only supported on Windows.".to_owned())
    }
}

/// Replacement for `CPlayerPedTargeting::GetLockOnMode` (`+0x0f1b0f0`).
/// Returns `1` (Wide / Full Hard Aim Lock-On) when `AIM_ASSIST` is on, or runs
/// the exact original lookup (`[LOCKON_PARAMS(this) + 0x18]`) when off.
extern "system" fn lockon_mode_hook(this: usize) -> i32 {
    if AIM_ASSIST.load(Relaxed) {
        return 1;
    }
    let base = BASE.load(Relaxed);
    if base == 0 {
        return 0;
    }
    type GetParams = unsafe extern "system" fn(usize) -> usize;
    // SAFETY: `LOCKON_PARAMS` is byte-verified at load.
    let params = unsafe { game::<GetParams>(base, LOCKON_PARAMS)(this) };
    peek(params + 0x18, 4).unwrap_or(0) as i32
}

/// Replacement for `CPedDamageCalculator::CalculateDamage` (`+0x161dad0`).
/// Applies 1-Shot Kill (`mode == 1`) or 1-Shot Incapacitate (`mode == 2`) for
/// hits dealt by the active player ped to any other ped.
extern "system" fn damage_calc_hook(calc: usize, response: usize) {
    if calc == 0 || response == 0 {
        return;
    }
    if peek(calc + 0x58, 1).unwrap_or(1) & 1 != 0 {
        return;
    }
    let base = BASE.load(Relaxed);
    if base == 0 {
        return;
    }
    let attacker_id = peek(calc + 0x64, 4).unwrap_or(0) as u32;
    type ResolveEntity = unsafe extern "system" fn(u32) -> usize;
    // SAFETY: `RESOLVE_DAMAGE_ENTITY` is byte-verified at load.
    let attacker = unsafe { game::<ResolveEntity>(base, RESOLVE_DAMAGE_ENTITY)(attacker_id) };
    let victim = peek(calc + 0x20, 8).unwrap_or(0) as usize;
    let mode = ONE_SHOT_MODE.load(Relaxed);
    let player = peek(base + PLAYER_PED, 8).unwrap_or(0) as usize;
    let player_shot = mode != 0 && player != 0 && attacker == player && victim != 0 && victim != player;

    if player_shot && mode == 1 {
        // SAFETY: `calc` is a live `CPedDamageCalculator` on the current hit.
        unsafe {
            ((calc + 0x40) as *mut f32).write(99_999.0);
            ((calc + 0x70) as *mut f32).write(99_999.0);
        }
    }

    let raw_dmg = f32::from_bits(peek(calc + 0x40, 4).unwrap_or(0) as u32);
    let v0 = peek(calc + 0x30, 8).unwrap_or(0);
    let v1 = peek(calc + 0x38, 8).unwrap_or(0);
    type CalcInner = unsafe extern "system" fn(usize, usize, usize, usize, usize, usize, u64, u64, f32);
    // SAFETY: `CALCULATE_DAMAGE` (and its call target `CALCULATE_DAMAGE_INNER`) are byte-verified at load.
    unsafe {
        game::<CalcInner>(base, CALCULATE_DAMAGE_INNER)(
            calc,
            victim,
            attacker,
            response,
            calc + 0x10,
            calc + 0x18,
            v0,
            v1,
            raw_dmg,
        );
    }

    if player_shot && mode == 1 {
        // SAFETY: `response` is a live `CPedDamageResponseInfo`.
        unsafe {
            let flags = (response + 8) as *mut u8;
            flags.write(flags.read() & !0x30);
            let dmg_out = (response + 0x10) as *mut f32;
            if dmg_out.read() < 99_999.0 {
                dmg_out.write(99_999.0);
            }
        }
    } else if player_shot && mode == 2
        && let Some((cur_hp, _)) = health(base, victim)
    {
        type IncapThresh = unsafe extern "system" fn(usize) -> f32;
        // SAFETY: `PED_INCAP_THRESHOLD` is byte-verified at load.
        let thresh = unsafe { game::<IncapThresh>(base, PED_INCAP_THRESHOLD)(victim) };
        if cur_hp > thresh {
            let target_hp = (thresh * 0.5).clamp(1.0, (cur_hp - 1.0).max(1.0));
            let dmg = (cur_hp - target_hp).max(0.0);
            type SetIncap = unsafe extern "system" fn(usize, u8);
            // SAFETY: `response` is live and `SET_PED_INCAPACITATED` is byte-verified at load.
            unsafe {
                ((response + 0x10) as *mut f32).write(dmg);
                let flags = (response + 8) as *mut u8;
                flags.write((flags.read() & !0x04) | 0x20);
                game::<SetIncap>(base, SET_PED_INCAPACITATED)(victim, 1);
            }
        }
    }
}

/// Sets or clears bit 0 of the active ped's ammo inventory flags (`[wm + 0x10b8] + 0x10`),
/// matching `SET_PED_INFINITE_AMMO` (`+0x4510500`).
fn set_infinite_ammo_flag(base: usize, ped: usize, on: bool) -> Result<(), String> {
    let id = peek(ped + ENTITY_ID, 4).ok_or("the player cannot be read")? as u32;
    // SAFETY: `PED_WEAPON_MGR` is byte-verified at load.
    let wm = unsafe { game::<EntityToComponent>(base, PED_WEAPON_MGR)(id) };
    if wm == 0 {
        return Err("No weapon manager on the player ped yet.".to_owned());
    }
    let inv = peek(wm + WEAPON_MGR_AMMO_INV, 8).unwrap_or(0) as usize;
    if inv == 0 {
        return Err("No ammo inventory on the player ped yet.".to_owned());
    }
    let flags = peek(inv + AMMO_INV_FLAGS, 4).ok_or("Cannot read ammo inventory flags.")? as u32;
    let next = if on { flags | 1 } else { flags & !1 };
    if next != flags {
        // SAFETY: `inv` is a live ammo inventory pointer verified by `SET_INF_AMMO_NATIVE`
        // byte-check and we are running on the game's update phase.
        unsafe { ((inv + AMMO_INV_FLAGS) as *mut u32).write(next) };
    }
    Ok(())
}

/// Research aid (`VICTORY_CHEATS_DUMP=1`): every 2 s, the criminal profile
/// manager's fields `+0x130..+0x1a0` and each per-character record's
/// `+0x0..+0x20` and `+0x138..+0x170`, logged when they change.
fn dump_profile(base: usize, now_ms: u64) {
    static ON: OnceLock<bool> = OnceLock::new();
    static AT: AtomicU64 = AtomicU64::new(0);
    static LAST: Mutex<String> = Mutex::new(String::new());
    if !*ON.get_or_init(|| std::env::var_os("VICTORY_CHEATS_DUMP").is_some_and(|v| v == "1"))
        || now_ms.saturating_sub(AT.load(Relaxed)) < 2000
    {
        return;
    }
    AT.store(now_ms, Relaxed);
    let Some(mgr) = peek(base + RELATIONSHIP_MGR, 8).filter(|m| *m != 0).map(|m| m as usize) else { return };
    let words = |at: usize, from: usize, to: usize| -> String {
        let Some(b) = read(at + from, to - from) else { return "?".to_owned() };
        b.chunks_exact(4)
            .enumerate()
            .map(|(i, w)| {
                let v = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
                let f = f32::from_bits(v);
                if f.is_finite() && f != 0.0 && f.abs() > 1e-4 && f.abs() < 1e7 && (v & 0x7f80_0000) != 0 {
                    format!("{:x}={v:#x}/{f}", from + i * 4)
                } else {
                    format!("{:x}={}", from + i * 4, v as i32)
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut text = format!("mgr {}", words(mgr, 0x130, 0x1a0));
    let count = peek(mgr + 0x148, 4).unwrap_or(0) as u32 & 0x0fff_ffff;
    let table = peek(mgr + 0x150, 8).unwrap_or(0) as usize;
    if table != 0 {
        for n in 0..count.min(4) as usize {
            // (A bucket: 16 control bytes, then 16 slots of a key and a record.)
            let rec = table + (n >> 4) * 0x1710 + 0x18 + (n & 15) * 0x170;
            text.push_str(&format!(" | rec{n} {} {}", words(rec, 0, 0x20), words(rec, 0x138, 0x170)));
        }
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last != text {
        tracing::info!(records = count, "title cheats: profile dump {text}");
        *last = text;
    }
}

fn periodic_tick(base: usize) {
    refresh_relationship(base);
    dump_profile(base, millis_since_start());
    let ped = peek(base + PLAYER_PED, 8).unwrap_or(0) as usize;
    refresh_physical_state(base, ped);
    // Auto-populate live catalogs once the world / player is loaded (and refresh
    // wardrobe automatically if the player switches between Jason & Lucia!).
    let now_ms = millis_since_start();
    let ped_model = if ped != 0 {
        peek(ped + 0x20, 8)
            .filter(|&mi| mi != 0)
            .and_then(|mi| peek(mi as usize + 0x60, 8))
            .unwrap_or(0)
    } else {
        0
    };
    let switched_char = ped_model != 0 && ped_model != LAST_PED_MODEL_HASH.load(Relaxed);
    if (!CATALOGS_LOADED.load(Relaxed) || switched_char)
        && now_ms.saturating_sub(LAST_CATALOG_CHECK_MS.load(Relaxed)) >= 1500
    {
        LAST_CATALOG_CHECK_MS.store(now_ms, Relaxed);
        if let Some(allowed) = ALLOWED.get()
            && is_allowed(allowed, Cheat::RefreshCatalogs).is_ok()
        {
            let _ = refresh_all_catalogs(base, false);
        }
    }

    if GOD.load(Relaxed) && ped != 0
        && let Some(id) = peek(ped + ENTITY_ID, 4)
    {
        type Guard = unsafe extern "system" fn(u32) -> u8;
        if unsafe { game::<Guard>(base, HEAL_GUARD)(id as u32) } & 1 == 0
            && let Some((was, most)) = health(base, ped)
            && was < most
        {
            unsafe { game::<Entity>(base, REFILL_HEALTH)(ped) };
            let n = GOD_REFILLS.fetch_add(1, Relaxed) + 1;
            let now = health(base, ped).map_or(f32::NAN, |h| h.0);
            if now_ms.saturating_sub(GOD_LOGGED.load(Relaxed)) >= 10_000 {
                GOD_LOGGED.store(now_ms, Relaxed);
                tracing::info!(refills = n, was, now, most, "title cheats: god mode refilled health");
            }
            feed::cheat_outcome(Cheat::GodMode(true), Outcome::Applied, format!("God mode on ({n} refills, {now:.0}/{most:.0} HP)."));
        }
    }

    if NEVER_WANTED.load(Relaxed) && ped != 0 && wanted_level(base, ped).is_some_and(|w| w > 0) {
        type SetWanted = unsafe extern "system" fn(usize, i32, u8, u8, u8);
        unsafe { game::<SetWanted>(base, SET_WANTED)(ped, 0, 1, 1, 1) };
    }

    if VEH_GOD.load(Relaxed) {
        let vehicle = peek(base + PLAYER_VEHICLE, 8).unwrap_or(0) as usize;
        if vehicle != 0 {
            let _ = repair_vehicle_ptr(base, vehicle);
        }
    }

    if INF_AMMO.load(Relaxed) && ped != 0 {
        let _ = set_infinite_ammo_flag(base, ped, true);
    }
}

// ---------------------------------------------------------------------------
// Weather & Clock
// ---------------------------------------------------------------------------

fn set_weather_immediate(base: usize, index: u32, lock: bool) -> Result<String, String> {
    let count = peek(base + WEATHER_COUNT, 4).unwrap_or(0) as u32;
    if count == 0 || index >= count {
        return Err(format!("Weather index {index} out of range (table has {count} entries)."));
    }
    type SetImmediate = unsafe extern "system" fn(u32, u32);
    // SAFETY: verified at load; flags bit 0 = lock weather.
    unsafe { game::<SetImmediate>(base, WEATHER_SET_IMMEDIATE)(index, u32::from(lock)) };
    refresh_weather_catalog(base);
    let label = feed::weathers()
        .entries
        .iter()
        .find(|e| e.index == index)
        .map(|e| e.name.clone())
        .unwrap_or_else(|| format!("Weather #{index}"));
    Ok(format!("Weather set to {label}{}.", if lock { " (locked)" } else { "" }))
}

fn set_clock_time(base: usize, hour: u8, minute: u8, advance_day: bool) -> Result<String, String> {
    let h = u32::from(hour % 24);
    let m = u32::from(minute % 60);
    let clock = || Some((peek(base + CLOCK_TIME, 4)? as u32, peek(base + CLOCK_TIME + 4, 4)? as u32));
    let before = clock();
    type SetClock = unsafe extern "system" fn(u32, u32, u32);
    let target = if advance_day { ADVANCE_CLOCK } else { SET_CLOCK_EXACT };
    unsafe { game::<SetClock>(base, target)(h, m, 0) };
    match (before, clock()) {
        (Some(was), Some(now)) => Ok(format!("Clock {:02}:{:02} -> {:02}:{:02}.", was.0, was.1, now.0, now.1)),
        _ => Ok(format!("Clock set to {:02}:{:02}.", h, m)),
    }
}

fn freeze_time(base: usize, on: bool) -> Result<String, String> {
    // SAFETY: verified `CLOCK_UPDATE` checks `g_bClockPaused` at `base + CLOCK_PAUSED` (1 byte).
    let ptr = (base + CLOCK_PAUSED) as *mut u8;
    if peek(base + CLOCK_PAUSED, 1).is_none() {
        return Err("Clock pause byte is not readable.".to_owned());
    }
    unsafe { std::ptr::write_volatile(ptr, u8::from(on)) };
    feed::set_freeze_time(on);
    Ok(if on { "Time frozen.".to_owned() } else { "Time resumed.".to_owned() })
}

// ---------------------------------------------------------------------------
// Fixed Grounded Non-Frozen Vehicle Spawner + Spawn in Vehicle + Utilities
// ---------------------------------------------------------------------------

fn spawn_pool_free(base: usize) -> Option<i64> {
    let pool = peek(base + SPAWN_POOL, 8)? as usize;
    Some(peek(pool + 0xc, 4)? as u32 as i64 - peek(pool + 0x10, 4)? as u32 as i64)
}

#[repr(C, align(16))]
struct VehicleSpawnDesc {
    bytes: [u8; 0x740],
}

impl VehicleSpawnDesc {
    fn write_u8(&mut self, off: usize, v: u8) {
        self.bytes[off] = v;
    }
    fn write_u16(&mut self, off: usize, v: u16) {
        self.bytes[off..off + 2].copy_from_slice(&v.to_le_bytes());
    }
    fn write_u32(&mut self, off: usize, v: u32) {
        self.bytes[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn write_u64(&mut self, off: usize, v: u64) {
        self.bytes[off..off + 8].copy_from_slice(&v.to_le_bytes());
    }
    fn write_f32(&mut self, off: usize, v: f32) {
        self.bytes[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }
}

/// Callback fired by `VEHFACTORY_QueueAsyncVehicleSpawn` once the vehicle is
/// instantiated on the game thread. Unlike `CHEAT_PlaceSpawnedVehicleCallback`,
/// this does NOT freeze the vehicle 2 m in the air via `FUN_141cc8570` / `comp+0xe0 |= 2`.
extern "system" fn on_vehicle_spawned(capture: *const u32, _req_id: i32, vehicle: usize) {
    let _ = std::panic::catch_unwind(|| {
        if vehicle == 0 {
            return;
        }
        let base = BASE.load(Relaxed);
        let warp_in = !capture.is_null() && unsafe { *capture } != 0;
        if let Some(id) = peek(vehicle + ENTITY_ID, 4) {
            LAST_SPAWNED_VEH_ID.store(id as u32, Relaxed);
        }
        // Guarantee the vehicle is NOT frozen (`entity + 0xe8` bit 0).
        if let Some(flags) = peek(vehicle + ENTITY_FROZEN_BYTE, 1)
            && flags & 1 != 0
        {
            unsafe {
                let p = (vehicle + ENTITY_FROZEN_BYTE) as *mut u8;
                std::ptr::write_volatile(p, (flags as u8) & !1);
            }
        }
        if warp_in && base != 0 {
            let ped = peek(base + PLAYER_PED, 8).unwrap_or(0) as usize;
            if ped != 0 {
                type WarpSeat = unsafe extern "system" fn(usize, usize, u8, i32);
                // Seat 0 = driver seat (verified in `FUN_144c03030` -> `FUN_144c03280`).
                unsafe { game::<WarpSeat>(base, WARP_PED_INTO_VEHICLE)(ped, vehicle, 0, 0) };
                feed::cheat_outcome(
                    Cheat::SpawnVehicle { hash: 0, warp_in: true },
                    Outcome::Applied,
                    "Spawned on ground and seated in driver seat.".to_owned(),
                );
                return;
            }
        }
        feed::cheat_outcome(
            Cheat::SpawnVehicle { hash: 0, warp_in: false },
            Outcome::Applied,
            "Spawned on ground in front of you (drivable).".to_owned(),
        );
    });
}

extern "system" fn on_vehicle_spawn_failed(_capture: *const u32) {
    let _ = std::panic::catch_unwind(|| {
        feed::cheat_outcome(
            Cheat::SpawnVehicle { hash: 0, warp_in: false },
            Outcome::Refused,
            "Vehicle factory cancelled the spawn (model busy or space blocked; try again).".to_owned(),
        );
    });
}

fn spawn_vehicle_by_hash(base: usize, ped: usize, hash: u64, warp_in: bool) -> Result<String, String> {
    if hash == 0 {
        return Err("Select a vehicle first.".to_owned());
    }
    type Lookup = unsafe extern "system" fn(u64, *mut u32, u8) -> usize;
    let mut index = NO_MODEL;
    let info = unsafe { game::<Lookup>(base, MODEL_LOOKUP)(hash, &mut index, 0) };
    let model_idx = index & NO_MODEL;
    if model_idx == NO_MODEL || info == 0 {
        return Err(format!("Model {hash:#018x} is not registered in the game right now."));
    }
    let before = spawn_pool_free(base);
    if before.is_some_and(|free| free <= 4) {
        return Err(format!("Vehicle pool is full ({} free slots).", before.unwrap_or(0)));
    }

    // Load model synchronously using the game's own streaming helper.
    let mut stream_req = [0u8; 16];
    type ReqLoad = unsafe extern "system" fn(*mut u8, u32);
    type IsLoaded = unsafe extern "system" fn(*const u8) -> u8;
    type ReleaseReq = unsafe extern "system" fn(*mut u8);
    unsafe { game::<ReqLoad>(base, STREAMING_REQUEST_LOAD)(stream_req.as_mut_ptr(), model_idx) };
    let loaded = unsafe { game::<IsLoaded>(base, STREAMING_IS_LOADED)(stream_req.as_ptr()) } != 0;
    if !loaded {
        unsafe { game::<ReleaseReq>(base, STREAMING_RELEASE_REQ)(stream_req.as_mut_ptr()) };
        return Err("Model is still streaming in — click Spawn again in a moment.".to_owned());
    }

    // Read player world position and horizontal forward direction.
    let mut player_pos = [0.0f32; 4];
    type GetPos = unsafe extern "system" fn(*mut [f32; 4]);
    unsafe { game::<GetPos>(base, PLAYER_WORLD_POS)(&mut player_pos) };

    let mut fwd_x = peek(ped + 0x50, 4).map_or(0.0, |v| f32::from_bits(v as u32));
    let mut fwd_y = peek(ped + 0x54, 4).map_or(1.0, |v| f32::from_bits(v as u32));
    let len = (fwd_x * fwd_x + fwd_y * fwd_y).sqrt();
    if len > 1e-4 {
        fwd_x /= len;
        fwd_y /= len;
    } else {
        fwd_x = 0.0;
        fwd_y = 1.0;
    }
    // Right vector orthogonal to horizontal forward (engine: right = fwd x up = (fwd_y, -fwd_x, 0)).
    let right_x = fwd_y;
    let right_y = -fwd_x;

    let dist = if warp_in { 4.0 } else { 6.5 };
    let spawn_x = player_pos[0] + fwd_x * dist;
    let spawn_y = player_pos[1] + fwd_y * dist;

    // Ground Z query (`FUN_140fdba70(x, y)`) + vehicle bbox bottom offset (`model_info + 0x38`),
    // matching script `CREATE_VEHICLE` (`FUN_144ab8920`).
    type GroundZ = unsafe extern "system" fn(f32, f32) -> f32;
    let ground_z = unsafe { game::<GroundZ>(base, GET_GROUND_Z)(spawn_x, spawn_y) };
    let bbox_min_z = peek(info + 0x38, 4)
        .map(|v| f32::from_bits(v as u32))
        .filter(|z| z.is_finite() && (-5.0..=0.5).contains(z))
        .unwrap_or(-0.75);
    let spawn_z = if ground_z.is_finite() && (ground_z - player_pos[2]).abs() < 25.0 {
        ground_z - bbox_min_z + 0.12
    } else {
        player_pos[2] - bbox_min_z + 0.25
    };

    // Build script-style vehicle spawn descriptor (NOT frozen, NOT 2m in air!).
    let mut desc = VehicleSpawnDesc { bytes: [0u8; 0x740] };
    type DescInit = unsafe extern "system" fn(*mut u8);
    type DescClean1 = unsafe extern "system" fn(*mut u8);
    type DescClean2 = unsafe extern "system" fn(u64);
    type QueueSpawn = unsafe extern "system" fn(*const Closure, *const Closure, *mut u8, *const [u64; 4]) -> i32;

    unsafe { game::<DescInit>(base, SPAWN_DESC_INIT)(desc.bytes.as_mut_ptr()) };
    desc.write_u16(0x730, 0x10);
    desc.write_u32(0x630, model_idx);
    // Normal script vehicle pop/ownership flags (from `FUN_144ab8920`), NOT cheat freeze flags.
    desc.write_u64(0x634, 0x0000_0007_0000_0005);
    // 4x4 transform matrix at +0x650 (Right, Forward, Up, Position).
    desc.write_f32(0x650, right_x);
    desc.write_f32(0x654, right_y);
    desc.write_f32(0x658, 0.0);
    desc.write_f32(0x65c, 0.0);
    desc.write_f32(0x660, fwd_x);
    desc.write_f32(0x664, fwd_y);
    desc.write_f32(0x668, 0.0);
    desc.write_f32(0x66c, 0.0);
    desc.write_f32(0x670, 0.0);
    desc.write_f32(0x674, 0.0);
    desc.write_f32(0x678, 1.0);
    desc.write_f32(0x67c, 0.0);
    desc.write_f32(0x680, spawn_x);
    desc.write_f32(0x684, spawn_y);
    desc.write_f32(0x688, spawn_z);
    desc.write_f32(0x68c, 0.0);
    desc.write_u8(0x691, 1);
    desc.write_u8(0x695, 1);
    desc.write_u8(0x696, 1);
    desc.write_u8(0x6c6, 1);
    desc.write_u8(0x6e0, 6);

    let warp_capture: u32 = u32::from(warp_in);
    let fail_capture: u32 = 0;
    let on_spawn = Closure {
        data: (&warp_capture as *const u32).cast(),
        invoke: on_vehicle_spawned as *const () as usize,
        manage: base + COPY_U32,
        finish: base + NOTHING,
    };
    let on_fail = Closure {
        data: (&fail_capture as *const u32).cast(),
        invoke: on_vehicle_spawn_failed as *const () as usize,
        manage: base + COPY_U32,
        finish: base + NOTHING,
    };
    let zero_extra = [0u64; 4];

    let req_id = unsafe { game::<QueueSpawn>(base, VEHFACTORY_QUEUE_SPAWN)(&on_spawn, &on_fail, desc.bytes.as_mut_ptr(), &zero_extra) };

    // Clean up descriptor & streaming request just like `CHEAT_SpawnVehicleByModelHash`.
    desc.write_u64(0x350, 0x16);
    unsafe { game::<DescClean1>(base, SPAWN_DESC_CLEANUP1)(desc.bytes.as_mut_ptr().add(0x280)) };
    desc.write_u64(0x158, 0x10);
    let sub_obj = u64::from_le_bytes(desc.bytes[0x130..0x138].try_into().unwrap_or_default());
    unsafe { game::<DescClean2>(base, SPAWN_DESC_CLEANUP2)(sub_obj) };
    unsafe { game::<ReleaseReq>(base, STREAMING_RELEASE_REQ)(stream_req.as_mut_ptr()) };

    if req_id == -1 {
        return Err("Vehicle factory refused the spawn request (try again in open space).".to_owned());
    }
    Ok(if warp_in {
        format!("Spawning vehicle on ground (z={spawn_z:.1}) and seating you inside...")
    } else {
        format!("Spawning vehicle on ground (z={spawn_z:.1}) in front of you...")
    })
}

fn flip_vehicle(base: usize) -> Result<String, String> {
    let vehicle = peek(base + PLAYER_VEHICLE, 8).unwrap_or(0) as usize;
    if vehicle == 0 {
        return Err("You are not in a vehicle.".to_owned());
    }
    let vtable = peek(vehicle, 8).filter(|&v| v != 0).ok_or("Vehicle vtable unreadable.")? as usize;
    let set_matrix_fn = peek(vtable + 0x170, 8).filter(|&f| f != 0).ok_or("SetMatrix vtable slot missing.")? as usize;
    let raw_pos = read(vehicle + 0x70, 16).ok_or("Vehicle position unreadable.")?;

    let mut fwd_x = peek(vehicle + 0x50, 4).map_or(0.0, |v| f32::from_bits(v as u32));
    let mut fwd_y = peek(vehicle + 0x54, 4).map_or(1.0, |v| f32::from_bits(v as u32));
    let len = (fwd_x * fwd_x + fwd_y * fwd_y).sqrt();
    if len > 1e-4 {
        fwd_x /= len;
        fwd_y /= len;
    } else {
        fwd_x = 0.0;
        fwd_y = 1.0;
    }

    #[repr(C, align(16))]
    struct Mat4([u8; 64]);
    let mut m = Mat4([0u8; 64]);
    let put_f32 = |buf: &mut [u8], off: usize, v: f32| buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
    // Col 0: Right
    put_f32(&mut m.0, 0x00, fwd_y);
    put_f32(&mut m.0, 0x04, -fwd_x);
    // Col 1: Forward
    put_f32(&mut m.0, 0x10, fwd_x);
    put_f32(&mut m.0, 0x14, fwd_y);
    // Col 2: Up
    put_f32(&mut m.0, 0x28, 1.0);
    // Col 3: Sector-packed position copied verbatim, with Z bumped +0.6 m
    m.0[0x30..0x40].copy_from_slice(&raw_pos);
    let cur_z = f32::from_le_bytes(raw_pos[8..12].try_into().unwrap_or_default());
    put_f32(&mut m.0, 0x38, cur_z + 0.6);

    type SetMatrix = unsafe extern "system" fn(usize, *const Mat4, u8, u8, u8);
    // SAFETY: same virtual call (`vtable[+0x170]`) as `CHEAT_PlaceSpawnedVehicleCallback`.
    unsafe { std::mem::transmute::<usize, SetMatrix>(set_matrix_fn)(vehicle, &m, 1, 1, 0) };
    // Ensure unfrozen.
    if let Some(flags) = peek(vehicle + ENTITY_FROZEN_BYTE, 1)
        && flags & 1 != 0
    {
        unsafe { std::ptr::write_volatile((vehicle + ENTITY_FROZEN_BYTE) as *mut u8, (flags as u8) & !1) };
    }
    Ok("Flipped vehicle upright.".to_owned())
}

fn delete_vehicle(base: usize) -> Result<String, String> {
    let mut vehicle = peek(base + PLAYER_VEHICLE, 8).unwrap_or(0) as usize;
    let mut label = "current vehicle";
    if vehicle == 0 {
        let last_id = LAST_SPAWNED_VEH_ID.load(Relaxed);
        if last_id != 0 {
            vehicle = unsafe { game::<EntityToComponent>(base, RESOLVE_ENTITY_ID)(last_id) };
            label = "last spawned vehicle";
        }
    }
    if vehicle == 0 {
        return Err("No current or last spawned vehicle to delete.".to_owned());
    }
    type DelEntity = unsafe extern "system" fn(usize, u8);
    unsafe { game::<DelEntity>(base, ENTITY_DELETE_DEFERRED)(vehicle, 0) };
    if label == "last spawned vehicle" {
        LAST_SPAWNED_VEH_ID.store(0, Relaxed);
    }
    Ok(format!("Deleted {label}."))
}

fn warp_into_last_vehicle(base: usize, ped: usize) -> Result<String, String> {
    let last_id = LAST_SPAWNED_VEH_ID.load(Relaxed);
    if last_id == 0 {
        return Err("No spawned vehicle recorded yet.".to_owned());
    }
    let vehicle = unsafe { game::<EntityToComponent>(base, RESOLVE_ENTITY_ID)(last_id) };
    if vehicle == 0 {
        LAST_SPAWNED_VEH_ID.store(0, Relaxed);
        return Err("Last spawned vehicle no longer exists.".to_owned());
    }
    type WarpSeat = unsafe extern "system" fn(usize, usize, u8, i32);
    unsafe { game::<WarpSeat>(base, WARP_PED_INTO_VEHICLE)(ped, vehicle, 0, 0) };
    Ok("Seated in last spawned vehicle.".to_owned())
}

// ---------------------------------------------------------------------------
// Live Clothing / Outfit Changer
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy)]
struct ClothingItemId([u32; 3]);

fn current_ped_bucket(base: usize, ped: usize) -> Option<u8> {
    let model_info = peek(ped + 0x20, 8).filter(|&p| p != 0)? as usize;
    let model_hash = peek(model_info + 0x60, 8)?;
    type GetBucket = unsafe extern "system" fn(u64) -> u8;
    Some(unsafe { game::<GetBucket>(base, PED_CLOTHING_BUCKET)(model_hash) } & 1)
}

fn apply_clothing_id_now(base: usize, ped: usize, item_id: &ClothingItemId) -> bool {
    let zero_ok = [0u64; 4];
    let zero_fail = [0u64; 4];
    type EquipFn = unsafe extern "system" fn(usize, *const ClothingItemId, u8, usize, *const [u64; 4], *const [u64; 4]) -> u8;
    // SAFETY: verified `FUN_1419e4e60` (`param_3 = 1` equips immediately on ped).
    unsafe { game::<EquipFn>(base, CLOTHING_EQUIP)(ped, item_id, 1, 0, &zero_ok, &zero_fail) != 0 }
}

fn clothing_label_by_hash(hash: u32, is_outfit: bool) -> String {
    let cat = feed::clothing();
    let list = if is_outfit { &cat.outfits } else { &cat.items };
    list.iter()
        .find(|e| e.hash == hash)
        .or_else(|| cat.outfits.iter().chain(cat.items.iter()).find(|e| e.hash == hash))
        .map(|e| e.name.clone())
        .unwrap_or_else(|| format!("{hash:#010x}"))
}

extern "system" fn on_clothing_streamed(item_id_ptr: *const ClothingItemId) {
    let _ = std::panic::catch_unwind(|| {
        if item_id_ptr.is_null() {
            return;
        }
        let base = BASE.load(Relaxed);
        if base == 0 {
            return;
        }
        let ped = peek(base + PLAYER_PED, 8).unwrap_or(0) as usize;
        if ped == 0 {
            return;
        }
        let item_id = unsafe { *item_id_ptr };
        let label = clothing_label_by_hash(item_id.0[0], false);
        let ok = apply_clothing_id_now(base, ped, &item_id);
        let outcome = if ok { Outcome::Applied } else { Outcome::Refused };
        let msg = if ok {
            format!("Equipped {label} live on player.")
        } else {
            format!("Streamed {label}, but ped rejected equip (incompatible slot/character).")
        };
        feed::cheat_outcome(Cheat::EquipClothing { hash: item_id.0[0], is_outfit: false }, outcome, msg);
    });
}

extern "system" fn on_clothing_stream_failed(item_id_ptr: *const ClothingItemId) {
    let _ = std::panic::catch_unwind(|| {
        let hash = if item_id_ptr.is_null() { 0 } else { unsafe { (*item_id_ptr).0[0] } };
        let label = clothing_label_by_hash(hash, false);
        feed::cheat_outcome(
            Cheat::EquipClothing { hash, is_outfit: false },
            Outcome::Refused,
            format!("Could not stream clothing asset {label}."),
        );
    });
}

fn equip_clothing(base: usize, ped: usize, hash: u32, is_outfit: bool) -> Result<String, String> {
    if hash == 0 {
        return Err("Select an outfit or clothing item first.".to_owned());
    }
    let label = clothing_label_by_hash(hash, is_outfit);
    let bucket = current_ped_bucket(base, ped).ok_or("Could not determine current character clothing bucket.")?;
    let mut item_id = ClothingItemId([0; 3]);
    type BuildId = unsafe extern "system" fn(*mut ClothingItemId, u32, u32) -> *mut ClothingItemId;
    // SAFETY: `FUN_141a678a0` builds the 12-byte ClothingItemId for either an outfit or an item.
    unsafe { game::<BuildId>(base, CLOTHING_BUILD_ID)(&mut item_id, hash, u32::from(bucket)) };
    if item_id.0[0] == 0 {
        return Err(format!("{label} is not valid for this character."));
    }

    type IsLoaded = unsafe extern "system" fn(*const ClothingItemId) -> u8;
    let loaded = unsafe { game::<IsLoaded>(base, CLOTHING_IS_LOADED)(&item_id) } != 0;
    if loaded {
        if apply_clothing_id_now(base, ped, &item_id) {
            return Ok(format!("Equipped {label} live."));
        }
        return Err(format!("Game rejected {label} on this ped."));
    }

    // Stream asynchronously and apply immediately on completion.
    let on_ok = Closure {
        data: (&item_id as *const ClothingItemId).cast(),
        invoke: on_clothing_streamed as *const () as usize,
        manage: base + COPY_12_BYTES,
        finish: base + NOTHING,
    };
    let on_fail = Closure {
        data: (&item_id as *const ClothingItemId).cast(),
        invoke: on_clothing_stream_failed as *const () as usize,
        manage: base + COPY_12_BYTES,
        finish: base + NOTHING,
    };
    let mut out_id = ClothingItemId([0; 3]);
    let zero_ctx = [0u64; 2];
    type StreamAsync = unsafe extern "system" fn(*mut ClothingItemId, *const ClothingItemId, u32, *const [u64; 2], *const Closure, *const Closure);
    unsafe { game::<StreamAsync>(base, CLOTHING_STREAM_ASYNC)(&mut out_id, &item_id, 6, &zero_ctx, &on_ok, &on_fail) };
    if out_id.0[0] == 0 {
        return Err(format!("Game could not queue streaming for {label}."));
    }
    Ok(format!("Streaming & equipping {label}..."))
}

fn remove_clothing(base: usize, ped: usize, hash: u32, is_outfit: bool) -> Result<String, String> {
    if hash == 0 {
        return Err("Select an outfit or clothing item to remove.".to_owned());
    }
    let label = clothing_label_by_hash(hash, is_outfit);
    let ped_id = peek(ped + ENTITY_ID, 4).ok_or("Player ped id unreadable.")? as u32;
    if is_outfit {
        type RemoveOutfit = unsafe extern "system" fn(u32, u32);
        unsafe { game::<RemoveOutfit>(base, CLOTHING_REMOVE_OUTFIT)(ped_id, hash) };
        Ok(format!("Removed outfit {label}."))
    } else {
        type RemoveItem = unsafe extern "system" fn(u32, u32, u32);
        unsafe { game::<RemoveItem>(base, CLOTHING_REMOVE_ITEM)(ped_id, hash, 0) };
        Ok(format!("Removed {label}."))
    }
}

// ---------------------------------------------------------------------------
// Live Dynamic Catalog Discovery (Vehicles, Weathers, Wardrobe)
// ---------------------------------------------------------------------------

fn refresh_all_catalogs(base: usize, manual: bool) -> String {
    refresh_relationship(base);
    let ped = peek(base + PLAYER_PED, 8).unwrap_or(0) as usize;
    refresh_physical_state(base, ped);
    let veh_count = refresh_vehicle_catalog(base);
    let weather_count = refresh_weather_catalog(base);
    let (outfit_count, item_count) = refresh_clothing_catalog(base);
    if veh_count > FALLBACK_VEHICLES.len() && weather_count > 0 && (outfit_count > 0 || item_count > 0 || manual) {
        CATALOGS_LOADED.store(true, Relaxed);
        sync_ticking();
    }
    tracing::info!(veh_count, weather_count, outfit_count, item_count, "title cheats: refreshed live catalogs");
    format!("Loaded {veh_count} vehicles, {weather_count} weathers, {outfit_count} outfits, {item_count} clothing items.")
}

/// Resolves the engine `eVehicleClass` byte (`*(u8*)(CVehicleModelInfo + 0x3da) & 0x1f`,
/// verified in `FUN_144aac230` = `GET_VEHICLE_CLASS_FROM_NAME`) to a clean category name.
fn vehicle_class_by_id(base: usize, class_id: u8) -> String {
    // First ask the game's own GXT2 table (`VEH_CLASS_0`..`VEH_CLASS_22`).
    let key = format!("VEH_CLASS_{class_id}");
    if let Some(loc) = localized_string(base, joaat(&key)) {
        return loc;
    }
    const CLASS_NAMES: [&str; 23] = [
        "Compacts",
        "Sedans",
        "SUVs",
        "Coupes",
        "Muscle",
        "Sports Classics",
        "Sports",
        "Super",
        "Motorcycles",
        "Off-Road",
        "Industrial",
        "Utility",
        "Vans",
        "Cycles",
        "Boats",
        "Helicopters",
        "Planes",
        "Service",
        "Emergency",
        "Military",
        "Commercial",
        "Trains",
        "Open Wheel",
    ];
    CLASS_NAMES
        .get(usize::from(class_id))
        .map_or_else(|| "Other".to_owned(), |s| (*s).to_owned())
}

fn refresh_vehicle_catalog(base: usize) -> usize {
    let mut localized_out: Vec<VehicleEntry> = Vec::new();
    let mut fallback_out: Vec<VehicleEntry> = Vec::new();
    let store = peek(base + VEHMETA_STORE, 8).unwrap_or(0) as usize;
    let pool_base = peek(base + METADATA_POOL_BASE, 8).unwrap_or(0) as usize;
    let mut store_count = 0usize;
    let mut valid_entries = 0usize;
    let mut registered_entries = 0usize;
    let mut samples: Vec<String> = Vec::new();

    if store != 0 && pool_base != 0 {
        store_count = (peek(store + 0x14, 4).unwrap_or(0) as usize).min(8192);
        let offsets_ptr = peek(store + 0x18, 8).unwrap_or(0) as usize;
        if store_count > 0 && offsets_ptr != 0
            && let Some(raw_offsets) = read(offsets_ptr, store_count * 4)
        {
            type Lookup = unsafe extern "system" fn(u64, *mut u32, u8) -> usize;
            let mut seen = std::collections::HashSet::with_capacity(store_count);
            for chunk in raw_offsets.chunks_exact(4) {
                let off = u32::from_le_bytes(chunk.try_into().unwrap_or_default()) as usize;
                if off == 0 {
                    continue;
                }
                let entry = pool_base.wrapping_add(off);
                let Some(header) = read(entry, 0x48) else { continue };
                if header[0x19] != 1 {
                    continue;
                }
                valid_entries += 1;
                let model_hash = u64::from_le_bytes(header[0x20..0x28].try_into().unwrap_or_default());
                if model_hash == 0 || !seen.insert(model_hash) {
                    continue;
                }
                // Look up `CVehicleModelInfo*` in the live model hash table.
                let mut idx = NO_MODEL;
                let info = unsafe { game::<Lookup>(base, MODEL_LOOKUP)(model_hash, &mut idx, 0) };
                if (idx & NO_MODEL) == NO_MODEL || info == 0 {
                    continue;
                }
                registered_entries += 1;

                // Category/class directly from `CVehicleModelInfo + 0x3da` (`& 0x1f`,
                // verified in `FUN_144aac230`).
                let class_id = peek(info + 0x3da, 1).map_or(0xff, |b| (b as u8) & 0x1f);
                let class_name = vehicle_class_by_id(base, class_id);

                // Display name hash from `CVehicleModelInfo + 0x118` (verified in
                // `FUN_144ab2a70` / `FUN_144ab1440` / HUD `FUN_1456b6940`).
                let info_name_hash = peek(info + 0x118, 4).unwrap_or(0) as u32;
                let info_name = localized_string(base, info_name_hash);

                let meta = u64::from_le_bytes(header[0x10..0x18].try_into().unwrap_or_default()) as usize;
                let (meta_disp, meta_make, meta_b4) = if meta != 0 {
                    let h18 = peek(meta + 0x18, 4).unwrap_or(0) as u32;
                    let h1c = peek(meta + 0x1c, 4).unwrap_or(0) as u32;
                    let hb4 = peek(meta + 0xb4, 4).unwrap_or(0) as u32;
                    (
                        localized_string(base, h18),
                        localized_string(base, h1c),
                        localized_string(base, hb4),
                    )
                } else {
                    (None, None, None)
                };

                let name = info_name
                    .clone()
                    .or_else(|| meta_b4.clone())
                    .or(meta_disp)
                    .or_else(|| localized_string(base, model_hash as u32))
                    .unwrap_or_default();

                // Make / manufacturer: use `meta + 0x1c` if localized, else if `meta + 0xb4`
                // localized to something distinct from the display name (e.g. brand on HUD).
                let make = meta_make
                    .or_else(|| {
                        match (&info_name, &meta_b4) {
                            (Some(n), Some(b)) if !n.eq_ignore_ascii_case(b) && !b.eq_ignore_ascii_case(&class_name) => {
                                Some(b.clone())
                            }
                            _ => None,
                        }
                    })
                    .unwrap_or_default();

                if samples.len() < 5 {
                    samples.push(format!(
                        "{model_hash:#x}: name={name:?} make={make:?} cls_id={class_id}({class_name}) info118={info_name_hash:#x} b4={meta_b4:?}"
                    ));
                }

                if !name.is_empty() {
                    localized_out.push(VehicleEntry {
                        hash: model_hash,
                        name,
                        make,
                        class_name,
                    });
                } else {
                    let label = if !make.is_empty() {
                        format!("{make} ({model_hash:#010x})")
                    } else {
                        format!("Vehicle #{:03} ({model_hash:#010x})", fallback_out.len() + 1)
                    };
                    fallback_out.push(VehicleEntry {
                        hash: model_hash,
                        name: label,
                        make: String::new(),
                        class_name,
                    });
                }
            }
        }
    }

    tracing::info!(
        store = format_args!("{store:#x}"),
        pool_base = format_args!("{pool_base:#x}"),
        store_count,
        valid_entries,
        registered_entries,
        localized = localized_out.len(),
        fallback = fallback_out.len(),
        samples = %samples.join(" | "),
        "title cheats: vehicle metadata scan"
    );

    let mut out = if !localized_out.is_empty() {
        localized_out
    } else if !fallback_out.is_empty() {
        fallback_out
    } else {
        FALLBACK_VEHICLES
            .iter()
            .map(|&(hash, label)| VehicleEntry {
                hash,
                name: label.to_owned(),
                make: String::new(),
                class_name: "Cheat".to_owned(),
            })
            .collect()
    };

    if out.len() > FALLBACK_VEHICLES.len() {
        out.sort_by_key(|a| a.display_label().to_ascii_lowercase());
    }
    let n = out.len();
    feed::publish_vehicles(out);
    n
}

fn refresh_weather_catalog(base: usize) -> usize {
    let count = (peek(base + WEATHER_COUNT, 4).unwrap_or(0) as usize).min(128);
    let table = peek(base + WEATHER_TABLE, 8).unwrap_or(0) as usize;
    let from = peek(base + WEATHER_FROM, 4).unwrap_or(0) as u32;
    let to = peek(base + WEATHER_TO, 4).unwrap_or(0) as u32;
    let locked = peek(base + WEATHER_LOCKED, 1).unwrap_or(0) != 0;
    let mut entries = Vec::with_capacity(count);
    if count > 0 && table != 0 {
        for i in 0..count {
            let hash = peek(table + i * 0x38, 4).unwrap_or(0) as u32;
            let name = weather_name_from_hash(base, hash, i as u32);
            entries.push(WeatherEntry {
                index: i as u32,
                hash,
                name,
            });
        }
    }
    let n = entries.len();
    feed::publish_weathers(entries, from, to, locked);
    n
}

/// Cached bulk snapshot of `CItemDatabase` (`DAT_14abb75a0`) tables used to resolve
/// localized clothing/outfit display names and item categories in O(1) memory reads.
struct ItemDbIndex {
    /// `item_hash -> (category_hash, group_hash)` from `item_db + 0x58` (stride `0x68`).
    item_cats: std::collections::HashMap<u32, (u32, u32)>,
    /// `bundle_hash -> ui_key` from `item_db + 0x70` (stride `0x20`).
    bundle_ui_keys: std::collections::HashMap<u32, u32>,
    /// `key -> (title_hash, groups_ptr, groups_count)` from `item_db + 0x110` (stride `0x30`).
    item_ui: std::collections::HashMap<u32, (u32, usize, u16)>,
    /// `ui_key -> (title_hash, groups_ptr, groups_count)` from `item_db + 0x128` (stride `0x30`).
    bundle_ui: std::collections::HashMap<u32, (u32, usize, u16)>,
}

impl ItemDbIndex {
    fn load(base: usize) -> Self {
        let mut idx = Self {
            item_cats: std::collections::HashMap::new(),
            bundle_ui_keys: std::collections::HashMap::new(),
            item_ui: std::collections::HashMap::new(),
            bundle_ui: std::collections::HashMap::new(),
        };
        let item_db = peek(base + ITEM_DATABASE, 8).unwrap_or(0) as usize;
        if item_db == 0 {
            return idx;
        }

        let u32_at = |b: &[u8], off: usize| u32::from_le_bytes(b[off..off + 4].try_into().unwrap_or_default());
        let u16_at = |b: &[u8], off: usize| u16::from_le_bytes(b[off..off + 2].try_into().unwrap_or_default());
        let u64_at = |b: &[u8], off: usize| u64::from_le_bytes(b[off..off + 8].try_into().unwrap_or_default());

        // 1. CItemInfo table (`+0x58` ptr, `+0x60` u16 count, stride `0x68`).
        let item_ptr = peek(item_db + 0x58, 8).unwrap_or(0) as usize;
        let item_count = (peek(item_db + 0x60, 2).unwrap_or(0) as usize).min(65535);
        if item_ptr != 0 && item_count > 0
            && let Some(raw) = read(item_ptr, item_count * 0x68)
        {
            idx.item_cats.reserve(item_count);
            for e in raw.chunks_exact(0x68) {
                let key = u32_at(e, 0x00);
                if key != 0 {
                    idx.item_cats.insert(key, (u32_at(e, 0x14), u32_at(e, 0x18)));
                }
            }
        }

        // 2. Bundle -> UI key mapping (`+0x70` ptr, `+0x78` u16 count, stride `0x20`).
        let bundle_ptr = peek(item_db + 0x70, 8).unwrap_or(0) as usize;
        let bundle_count = (peek(item_db + 0x78, 2).unwrap_or(0) as usize).min(65535);
        if bundle_ptr != 0 && bundle_count > 0
            && let Some(raw) = read(bundle_ptr, bundle_count * 0x20)
        {
            idx.bundle_ui_keys.reserve(bundle_count);
            for e in raw.chunks_exact(0x20) {
                let key = u32_at(e, 0x00);
                let ui_key = u32_at(e, 0x08);
                if key != 0 && ui_key != 0 {
                    idx.bundle_ui_keys.insert(key, ui_key);
                }
            }
        }

        // 3. Item UI Data (`+0x110` ptr, `+0x118` u16 count, stride `0x30`).
        let ui_ptr = peek(item_db + 0x110, 8).unwrap_or(0) as usize;
        let ui_count = (peek(item_db + 0x118, 2).unwrap_or(0) as usize).min(65535);
        if ui_ptr != 0 && ui_count > 0
            && let Some(raw) = read(ui_ptr, ui_count * 0x30)
        {
            idx.item_ui.reserve(ui_count);
            for e in raw.chunks_exact(0x30) {
                let key = u32_at(e, 0x00);
                if key != 0 {
                    idx.item_ui.insert(key, (u32_at(e, 0x08), u64_at(e, 0x10) as usize, u16_at(e, 0x18)));
                }
            }
        }

        // 4. Bundle/Group UI Data (`+0x128` ptr, `+0x130` u16 count, stride `0x30`).
        let bui_ptr = peek(item_db + 0x128, 8).unwrap_or(0) as usize;
        let bui_count = (peek(item_db + 0x130, 2).unwrap_or(0) as usize).min(65535);
        if bui_ptr != 0 && bui_count > 0
            && let Some(raw) = read(bui_ptr, bui_count * 0x30)
        {
            idx.bundle_ui.reserve(bui_count);
            for e in raw.chunks_exact(0x30) {
                let key = u32_at(e, 0x00);
                if key != 0 {
                    idx.bundle_ui.insert(key, (u32_at(e, 0x08), u64_at(e, 0x10) as usize, u16_at(e, 0x18)));
                }
            }
        }

        idx
    }

    fn resolve_ui_entry(&self, base: usize, entry: (u32, usize, u16)) -> Option<String> {
        let (title_hash, groups_ptr, groups_count) = entry;
        let mut preferred_hash = 0u32;
        let mut standard_hash = 0u32;
        let mut other_hashes: Vec<u32> = Vec::new();

        let count = usize::from(groups_count).min(32);
        if groups_ptr != 0 && count > 0
            && let Some(raw) = read(groups_ptr, count * 0x18)
        {
            for g in raw.chunks_exact(0x18) {
                let label_type = u32::from_le_bytes(g[0x00..0x04].try_into().unwrap_or_default());
                let hashes_ptr = u64::from_le_bytes(g[0x08..0x10].try_into().unwrap_or_default()) as usize;
                let hash_count = u16::from_le_bytes(g[0x10..0x12].try_into().unwrap_or_default());
                if hashes_ptr == 0 || hash_count == 0 {
                    continue;
                }
                let Some(first_hash) = peek(hashes_ptr, 4).map(|v| v as u32).filter(|&h| h != 0) else {
                    continue;
                };
                if label_type == ITEMDB_LABEL_PREFERRED_NAME {
                    preferred_hash = first_hash;
                    break;
                } else if label_type == ITEMDB_LABEL_NAME && standard_hash == 0 {
                    standard_hash = first_hash;
                } else {
                    other_hashes.push(first_hash);
                }
            }
        }

        // Exact priority verified in `FUN_14369dd00` & `FUN_141a87d70`:
        // 1. Preferred UI name (`0x00dca6e6`)
        // 2. Standard item name (`0x73186832`)
        // 3. Entry's primary title hash (`entry + 0x08`)
        // 4. Any short localized label in remaining groups (avoiding long descriptions).
        for h in [preferred_hash, standard_hash, title_hash] {
            if let Some(s) = localized_string(base, h) {
                return Some(s);
            }
        }
        other_hashes
            .into_iter()
            .filter_map(|h| localized_string(base, h))
            .min_by_key(|s| s.len())
            .filter(|s| s.len() <= 72)
    }

    fn display_name(&self, base: usize, key: u32) -> Option<String> {
        if key == 0 {
            return None;
        }
        if let Some(&entry) = self.item_ui.get(&key)
            && let Some(name) = self.resolve_ui_entry(base, entry)
        {
            return Some(name);
        }
        if let Some(&ui_key) = self.bundle_ui_keys.get(&key)
            && let Some(&entry) = self.bundle_ui.get(&ui_key)
            && let Some(name) = self.resolve_ui_entry(base, entry)
        {
            return Some(name);
        }
        if let Some(&entry) = self.bundle_ui.get(&key)
            && let Some(name) = self.resolve_ui_entry(base, entry)
        {
            return Some(name);
        }
        None
    }
}

/// Walks the game's live `WARDROBE_CATALOG_DB` (`DAT_14abb8e50`, verified in `FUN_142772770` &
/// `FUN_143e9b500`) to map item hashes to their real localized shop/wardrobe categories and
/// identify male-only vs female-only wardrobe entries.
struct WardrobeCatalogMap {
    root_count: usize,
    item_categories: std::collections::HashMap<u32, String>,
    male_items: std::collections::HashSet<u32>,
    female_items: std::collections::HashSet<u32>,
}

impl WardrobeCatalogMap {
    fn load(base: usize, item_db: &ItemDbIndex, is_female: Option<bool>) -> Self {
        let mut map = Self {
            root_count: 0,
            item_categories: std::collections::HashMap::new(),
            male_items: std::collections::HashSet::new(),
            female_items: std::collections::HashSet::new(),
        };
        let cat_db = peek(base + WARDROBE_CATALOG_DB, 8).unwrap_or(0) as usize;
        if cat_db == 0 {
            return map;
        }
        let roots_ptr = peek(cat_db + 0x10, 8).unwrap_or(0) as usize;
        let roots_count = (peek(cat_db + 0x18, 2).unwrap_or(0) as usize).min(2048);
        if roots_ptr == 0 || roots_count == 0 {
            return map;
        }
        let Some(raw_roots) = read(roots_ptr, roots_count * 0x28) else { return map };
        map.root_count = roots_count;

        let u32_at = |b: &[u8], off: usize| u32::from_le_bytes(b[off..off + 4].try_into().unwrap_or_default());
        let u16_at = |b: &[u8], off: usize| u16::from_le_bytes(b[off..off + 2].try_into().unwrap_or_default());
        let u64_at = |b: &[u8], off: usize| u64::from_le_bytes(b[off..off + 8].try_into().unwrap_or_default());

        // Order roots so the active character's wardrobe root is visited first.
        let primary_root = match is_female {
            Some(true) => CATALOG_ROOT_FEMALE,
            Some(false) => CATALOG_ROOT_MALE,
            None => 0,
        };
        let mut order: Vec<usize> = (0..roots_count).collect();
        order.sort_by_key(|&i| {
            let k = u32_at(&raw_roots[i * 0x28..], 0x00);
            if k == primary_root {
                0u8
            } else if k == CATALOG_ROOT_MALE || k == CATALOG_ROOT_FEMALE {
                1u8
            } else {
                2u8
            }
        });

        let mut visited_nodes = std::collections::HashSet::new();
        for i in order {
            let r = &raw_roots[i * 0x28..(i + 1) * 0x28];
            let root_key = u32_at(r, 0x00);
            let children_ptr = u64_at(r, 0x08) as usize;
            let children_count = usize::from(u16_at(r, 0x10)).min(512);
            let items_ptr = u64_at(r, 0x18) as usize;
            let items_count = usize::from(u16_at(r, 0x20)).min(4096);
            let root_label = resolve_category_hash(base, item_db, root_key);

            Self::record_items(
                items_ptr,
                items_count,
                root_key,
                root_label.as_deref(),
                &mut map.item_categories,
                &mut map.male_items,
                &mut map.female_items,
            );
            if children_ptr != 0 && children_count > 0
                && let Some(raw_children) = read(children_ptr, children_count * 8)
            {
                for chunk in raw_children.chunks_exact(8) {
                    let node_ptr = u64::from_le_bytes(chunk.try_into().unwrap_or_default()) as usize;
                    Self::walk_node(
                        base,
                        item_db,
                        node_ptr,
                        root_key,
                        root_label.as_deref(),
                        0,
                        &mut visited_nodes,
                        &mut map.item_categories,
                        &mut map.male_items,
                        &mut map.female_items,
                    );
                }
            }
        }
        map
    }

    fn record_items(
        items_ptr: usize,
        items_count: usize,
        root_key: u32,
        category: Option<&str>,
        item_categories: &mut std::collections::HashMap<u32, String>,
        male_items: &mut std::collections::HashSet<u32>,
        female_items: &mut std::collections::HashSet<u32>,
    ) {
        if items_ptr == 0 || items_count == 0 {
            return;
        }
        let Some(raw) = read(items_ptr, items_count * 0x18) else { return };
        for chunk in raw.chunks_exact(0x18) {
            let item_hash = u32::from_le_bytes(chunk[0..4].try_into().unwrap_or_default());
            if item_hash == 0 {
                continue;
            }
            if root_key == CATALOG_ROOT_MALE {
                male_items.insert(item_hash);
            } else if root_key == CATALOG_ROOT_FEMALE {
                female_items.insert(item_hash);
            }
            if let Some(cat) = category {
                item_categories.entry(item_hash).or_insert_with(|| cat.to_owned());
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_node(
        base: usize,
        item_db: &ItemDbIndex,
        node_ptr: usize,
        root_key: u32,
        parent_label: Option<&str>,
        depth: usize,
        visited: &mut std::collections::HashSet<usize>,
        item_categories: &mut std::collections::HashMap<u32, String>,
        male_items: &mut std::collections::HashSet<u32>,
        female_items: &mut std::collections::HashSet<u32>,
    ) {
        if node_ptr == 0 || depth > 8 || !visited.insert(node_ptr) {
            return;
        }
        let Some(hdr) = read(node_ptr, 0x34) else { return };
        let u32_at = |off: usize| u32::from_le_bytes(hdr[off..off + 4].try_into().unwrap_or_default());
        let u16_at = |off: usize| u16::from_le_bytes(hdr[off..off + 2].try_into().unwrap_or_default());
        let u64_at = |off: usize| u64::from_le_bytes(hdr[off..off + 8].try_into().unwrap_or_default());

        let node_key = u32_at(0x00);
        let label_a = u32_at(0x04);
        let label_b = u32_at(0x08);
        let label_c = u32_at(0x0c);

        // Prefer localized category title for this node; fall back to parent category label.
        let own_label = resolve_category_hash(base, item_db, node_key)
            .or_else(|| localized_string(base, label_a))
            .or_else(|| localized_string(base, label_b))
            .or_else(|| localized_string(base, label_c));
        let eff_label = own_label.as_deref().or(parent_label);

        let items_ptr = u64_at(0x28) as usize;
        let items_count = usize::from(u16_at(0x30)).min(4096);
        Self::record_items(items_ptr, items_count, root_key, eff_label, item_categories, male_items, female_items);

        let sub_ptr = u64_at(0x18) as usize;
        let sub_count = usize::from(u16_at(0x20)).min(512);
        if sub_ptr != 0 && sub_count > 0
            && let Some(raw_sub) = read(sub_ptr, sub_count * 8)
        {
            for chunk in raw_sub.chunks_exact(8) {
                let child = u64::from_le_bytes(chunk.try_into().unwrap_or_default()) as usize;
                Self::walk_node(
                    base,
                    item_db,
                    child,
                    root_key,
                    eff_label,
                    depth + 1,
                    visited,
                    item_categories,
                    male_items,
                    female_items,
                );
            }
        }
    }
}

fn resolve_category_hash(base: usize, item_db: &ItemDbIndex, hash: u32) -> Option<String> {
    if hash == 0 {
        return None;
    }
    item_db
        .display_name(base, hash)
        .or_else(|| localized_string(base, hash))
        .or_else(|| known_clothing_category_label(hash).map(str::to_owned))
}

fn current_ped_is_female(base: usize, ped: usize) -> Option<bool> {
    let ped_id = peek(ped + ENTITY_ID, 4)? as u32;
    type GetComp12 = unsafe extern "system" fn(u32) -> usize;
    // SAFETY: verified `ECS_GetComponentSlot12` (`0x144e59150`); bit 3 of `+0x2b` is female flag
    // (verified in `FUN_142772770` & `FUN_142f7fc30`).
    let comp = unsafe { game::<GetComp12>(base, PED_GENDER_COMPONENT)(ped_id) };
    if comp == 0 {
        return None;
    }
    peek(comp + 0x2b, 1).map(|b| (b & 8) != 0)
}

/// Appends `(2)`, `(3)`, ... only when multiple entries share the exact same `(category, name)`.
fn disambiguate_clothing_names(entries: &mut [ClothingEntry]) {
    let mut totals: std::collections::HashMap<(String, String), usize> = std::collections::HashMap::new();
    for e in entries.iter() {
        *totals.entry((e.category.to_ascii_lowercase(), e.name.to_ascii_lowercase())).or_insert(0) += 1;
    }
    let mut seen: std::collections::HashMap<(String, String), usize> = std::collections::HashMap::new();
    for e in entries.iter_mut() {
        let key = (e.category.to_ascii_lowercase(), e.name.to_ascii_lowercase());
        if totals.get(&key).copied().unwrap_or(0) > 1 {
            let n = seen.entry(key).or_insert(0);
            *n += 1;
            if *n > 1 {
                e.name = format!("{} ({n})", e.name);
            }
        }
    }
}

fn refresh_clothing_catalog(base: usize) -> (usize, usize) {
    let ped = peek(base + PLAYER_PED, 8).unwrap_or(0) as usize;
    if ped == 0 {
        return (0, 0);
    }
    let model_hash = peek(ped + 0x20, 8)
        .filter(|&mi| mi != 0)
        .and_then(|mi| peek(mi as usize + 0x60, 8))
        .unwrap_or(0);
    let Some(bucket) = current_ped_bucket(base, ped) else { return (0, 0) };
    let is_female = current_ped_is_female(base, ped);
    LAST_PED_MODEL_HASH.store(model_hash, Relaxed);

    let item_db = ItemDbIndex::load(base);
    let catalog = WardrobeCatalogMap::load(base, &item_db, is_female);

    let filter_opposite_gender = |hash: u32| -> bool {
        match is_female {
            Some(false) => !catalog.male_items.is_empty() && catalog.female_items.contains(&hash) && !catalog.male_items.contains(&hash),
            Some(true) => !catalog.female_items.is_empty() && catalog.male_items.contains(&hash) && !catalog.female_items.contains(&hash),
            None => false,
        }
    };

    // 1. Outfits (`OUTFIT_STORE[bucket]`, stride `0x50`).
    let mut localized_outfits = Vec::new();
    let mut fallback_outfits = Vec::new();
    let mut outfit_samples: Vec<String> = Vec::new();
    let mut total_outfits = 0usize;
    let outfit_root = peek(base + OUTFIT_STORE, 8).unwrap_or(0) as usize;
    if outfit_root != 0 {
        let store = outfit_root + usize::from(bucket) * 0x30;
        let count = (peek(store + 0x0c, 4).unwrap_or(0) as usize).min(32768);
        let arr = peek(store + 0x10, 8).unwrap_or(0) as usize;
        if count > 0 && arr != 0
            && let Some(raw) = read(arr, count * 0x50)
        {
            total_outfits = count;
            let mut seen = std::collections::HashSet::with_capacity(count);
            for chunk in raw.chunks_exact(0x50) {
                let hash = u32::from_le_bytes(chunk[0..4].try_into().unwrap_or_default());
                if hash == 0 || !seen.insert(hash) || filter_opposite_gender(hash) {
                    continue;
                }
                let loc_name = item_db.display_name(base, hash).or_else(|| localized_string(base, hash));
                let category = catalog
                    .item_categories
                    .get(&hash)
                    .cloned()
                    .unwrap_or_else(|| "Outfits".to_owned());
                if let Some(name) = loc_name {
                    if outfit_samples.len() < 5 {
                        outfit_samples.push(format!("{hash:#010x}={name:?}[{category}]"));
                    }
                    localized_outfits.push(ClothingEntry {
                        hash,
                        name,
                        category,
                        category_hash: 0,
                        is_outfit: true,
                    });
                } else if fallback_outfits.len() < 2048 {
                    fallback_outfits.push(ClothingEntry {
                        hash,
                        name: format!("Outfit #{:03} ({hash:#010x})", fallback_outfits.len() + 1),
                        category,
                        category_hash: 0,
                        is_outfit: true,
                    });
                }
            }
        }
    }

    // 2. Individual Clothing Items (`CLOTHING_STORE[bucket]`, stride `0x58`).
    let mut localized_items = Vec::new();
    let mut fallback_items = Vec::new();
    let mut item_samples: Vec<String> = Vec::new();
    let mut total_items = 0usize;
    let item_root = peek(base + CLOTHING_STORE, 8).unwrap_or(0) as usize;
    if item_root != 0 {
        let store = item_root + usize::from(bucket) * 0x30;
        let count = (peek(store + 0x0c, 4).unwrap_or(0) as usize).min(65536);
        let arr = peek(store + 0x10, 8).unwrap_or(0) as usize;
        if count > 0 && arr != 0
            && let Some(raw) = read(arr, count * 0x58)
        {
            total_items = count;
            // First pass: index `hash -> (parent_hash, raw_cat_hash)` so we can walk up
            // `parent_hash` whenever `entry + 0x18 == 0` (matching `FUN_143e4ada0`).
            let mut hierarchy: std::collections::HashMap<u32, (u32, u32)> = std::collections::HashMap::with_capacity(count);
            let mut ordered_hashes: Vec<u32> = Vec::with_capacity(count);
            for chunk in raw.chunks_exact(0x58) {
                let hash = u32::from_le_bytes(chunk[0x00..0x04].try_into().unwrap_or_default());
                if hash == 0 {
                    continue;
                }
                let parent = u32::from_le_bytes(chunk[0x04..0x08].try_into().unwrap_or_default());
                let raw_cat = u32::from_le_bytes(chunk[0x18..0x1c].try_into().unwrap_or_default());
                if hierarchy.insert(hash, (parent, raw_cat)).is_none() {
                    ordered_hashes.push(hash);
                }
            }

            let resolve_inherited_cat = |start: u32| -> u32 {
                let mut cur = start;
                for _ in 0..16 {
                    let Some(&(parent, cat)) = hierarchy.get(&cur) else { break };
                    if cat != 0 {
                        return cat;
                    }
                    if parent == 0 || parent == cur {
                        break;
                    }
                    cur = parent;
                }
                0
            };

            for hash in ordered_hashes {
                if filter_opposite_gender(hash) {
                    continue;
                }
                let inherited_cat = resolve_inherited_cat(hash);
                let (item_info_cat, item_info_group) = item_db.item_cats.get(&hash).copied().unwrap_or((0, 0));

                // Category priority:
                // 1. Live Wardrobe / Shop Catalog tree (`WARDROBE_CATALOG_DB`)
                // 2. Inherited `CLOTHING_STORE` category hash (`FUN_143e4ada0`) via UI Data / GXT2 / table
                // 3. `CItemInfo` category & group hashes (`item_db + 0x58`) via UI Data / GXT2 / table
                let category = catalog
                    .item_categories
                    .get(&hash)
                    .cloned()
                    .or_else(|| resolve_category_hash(base, &item_db, inherited_cat))
                    .or_else(|| resolve_category_hash(base, &item_db, item_info_cat))
                    .or_else(|| resolve_category_hash(base, &item_db, item_info_group))
                    .unwrap_or_else(|| {
                        if inherited_cat != 0 {
                            format!("Slot {inherited_cat:#010x}")
                        } else {
                            "Other".to_owned()
                        }
                    });

                let loc_name = item_db.display_name(base, hash).or_else(|| localized_string(base, hash));
                if let Some(name) = loc_name {
                    if item_samples.len() < 5 {
                        item_samples.push(format!(
                            "{hash:#010x}={name:?}[{category}] (cat={inherited_cat:#x} icat={item_info_cat:#x})"
                        ));
                    }
                    localized_items.push(ClothingEntry {
                        hash,
                        name,
                        category,
                        category_hash: inherited_cat,
                        is_outfit: false,
                    });
                } else if fallback_items.len() < 4000 {
                    fallback_items.push(ClothingEntry {
                        hash,
                        name: format!("{category} #{:03} ({hash:#010x})", fallback_items.len() + 1),
                        category,
                        category_hash: inherited_cat,
                        is_outfit: false,
                    });
                }
            }
        }
    }

    tracing::info!(
        bucket,
        ?is_female,
        item_db_items = item_db.item_cats.len(),
        item_db_ui = item_db.item_ui.len(),
        item_db_bundle_ui = item_db.bundle_ui.len(),
        catalog_roots = catalog.root_count,
        catalog_mapped = catalog.item_categories.len(),
        catalog_male = catalog.male_items.len(),
        catalog_female = catalog.female_items.len(),
        total_outfits,
        localized_outfits = localized_outfits.len(),
        total_items,
        localized_items = localized_items.len(),
        outfit_samples = %outfit_samples.join(" | "),
        item_samples = %item_samples.join(" | "),
        "title cheats: clothing metadata scan"
    );

    let mut outfits = if !localized_outfits.is_empty() { localized_outfits } else { fallback_outfits };
    let mut items = if !localized_items.is_empty() { localized_items } else { fallback_items };

    outfits.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()).then_with(|| a.hash.cmp(&b.hash)));
    items.sort_by(|a, b| {
        a.category
            .to_ascii_lowercase()
            .cmp(&b.category.to_ascii_lowercase())
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
            .then_with(|| a.hash.cmp(&b.hash))
    });
    disambiguate_clothing_names(&mut outfits);
    disambiguate_clothing_names(&mut items);

    let cat_set: std::collections::BTreeSet<String> = items.iter().map(|e| e.category.clone()).collect();
    let categories: Vec<String> = cat_set.into_iter().collect();
    let o_len = outfits.len();
    let i_len = items.len();
    let character_label = match (bucket, is_female) {
        (0, Some(false)) => "Jason".to_owned(),
        (0, Some(true)) => "Lucia".to_owned(),
        _ => format!("Character Slot {}", bucket + 1),
    };
    feed::publish_clothing(ClothingCatalog {
        bucket,
        character_label,
        outfits,
        items,
        categories,
    });
    (o_len, i_len)
}

// ---------------------------------------------------------------------------
// Cash Reward Path
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CashPackage {
    id: u32,
    amount: i64,
    area: u32,
}

fn cash_packages(base: usize) -> Vec<CashPackage> {
    let Some(table) = peek(base + REWARD_PACKAGES, 8).filter(|t| *t != 0) else { return Vec::new() };
    let table = table as usize;
    let (Some(entries), Some(count)) = (peek(table + 0x18, 8), peek(table + 0x20, 2)) else { return Vec::new() };
    let Some(all) = read(entries as usize, count as usize * 0x70) else { return Vec::new() };
    let u16_at = |b: &[u8], at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
    let mut out = Vec::new();
    for entry in all.chunks_exact(0x70) {
        let id = u32::from_le_bytes(entry[..4].try_into().unwrap_or_default());
        let package = &entry[8..];
        if u16_at(package, 0x20) != 1 || u16_at(package, 0x30) != 0 || u16_at(package, 0x40) != 0 || u16_at(package, 0x50) != 0 {
            continue;
        }
        let outputs = u64::from_le_bytes(package[0x18..0x20].try_into().unwrap_or_default()) as usize;
        let Some(output) = (outputs != 0).then(|| read(outputs, 0x30)).flatten() else { continue };
        let word = |at: usize| u32::from_le_bytes(output[at..at + 4].try_into().unwrap_or_default());
        let amount = word(8) as i32;
        if word(0) == CASH_ITEM && amount > 0 && word(0xc) == 0 && word(0x14) == 0 {
            out.push(CashPackage { id, amount: i64::from(amount), area: word(4) });
        }
    }
    out
}

fn pick_cash_package(packages: &[CashPackage]) -> Option<(CashPackage, i64)> {
    let best = packages
        .iter()
        .filter(|p| p.amount <= CASH_TARGET)
        .max_by_key(|p| (p.amount, std::cmp::Reverse(p.id)))
        .or_else(|| packages.iter().min_by_key(|p| (p.amount, p.id)))?;
    let times = ((CASH_TARGET + best.amount - 1) / best.amount).clamp(1, CASH_MAX_GRANTS);
    Some((*best, times))
}

fn dollars(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{}${out}", if n < 0 { "-" } else { "" })
}

#[repr(C)]
struct RewardRequest {
    vtable: usize,
    zero: u64,
    reason: u32,
    flag: u8,
    pad: [u8; 3],
    package: u32,
    rest: [u32; 9],
}

fn add_cash(base: usize) -> Result<String, String> {
    type Inventory = unsafe extern "system" fn() -> usize;
    type InventoryId = unsafe extern "system" fn(usize) -> u32;
    type CashIn = unsafe extern "system" fn(u32, u32) -> i64;
    type Grant = unsafe extern "system" fn(usize, *mut u32, *const RewardRequest, *mut u8);
    let inventory = unsafe { game::<Inventory>(base, PLAYER_INVENTORY)() };
    if inventory == 0 {
        return Err("The player has no inventory yet.".to_owned());
    }
    let id_fn = peek(inventory, 8).and_then(|vtable| peek(vtable as usize + 8, 8)).filter(|f| *f != 0).ok_or("Inventory unreadable.")?;
    let inventory_id = unsafe { std::mem::transmute::<usize, InventoryId>(id_fn as usize)(inventory) };
    let Some((package, times)) = pick_cash_package(&cash_packages(base)) else {
        return Err("No cash-only reward package available right now.".to_owned());
    };
    let mut areas = CASH_AREAS.to_vec();
    if package.area != 0 && !areas.contains(&package.area) {
        areas.push(package.area);
    }
    let cash = || areas.iter().map(|area| unsafe { game::<CashIn>(base, CASH_IN)(inventory_id, *area) }).sum::<i64>();
    let before = cash();
    let refused_id = peek(base + NO_TRANSACTION, 4).map(|v| v as u32);
    let request = RewardRequest {
        vtable: base + REWARD_REQUEST,
        zero: 0,
        reason: REWARD_REASON,
        flag: 0,
        pad: [0; 3],
        package: package.id,
        rest: [0; 9],
    };
    let mut taken = 0;
    for _ in 0..times {
        let mut transaction = 0u32;
        let mut flags = 0u8;
        unsafe { game::<Grant>(base, GRANT_REWARD)(inventory, &mut transaction, &request, &mut flags) };
        if Some(transaction) != refused_id {
            taken += 1;
        }
    }
    let after = cash();
    match (taken, after - before) {
        (0, _) => Err(format!("The game refused the cash grant (cash stays {}).", dollars(before))),
        (_, 0) => Ok(format!("Granted {taken}x {} (updates next tick).", dollars(package.amount))),
        (_, gained) => Ok(format!("Cash {} -> {} (+{}).", dollars(before), dollars(after), dollars(gained))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

    #[test]
    fn the_checks_are_bytes() {
        for c in &CHECKS {
            assert!(!c.hex.is_empty() && c.hex.len() % 2 == 0, "{}", c.what);
            assert_eq!(bytes(c.hex).len() * 2, c.hex.len(), "{}", c.what);
        }
        for cheat in Cheat::ALL {
            for n in ALWAYS.iter().chain(needs(cheat)) {
                assert!(CHECKS.iter().any(|c| c.what == *n), "{n}");
            }
        }
        let target = |at: usize, disp_at: usize, next: usize| {
            let b = bytes(CHECKS.iter().find(|c| c.at == at).unwrap().hex);
            let disp = i32::from_le_bytes(b[disp_at..disp_at + 4].try_into().unwrap());
            (at + next).wrapping_add_signed(disp as isize)
        };
        assert_eq!(target(0x301_19a0, 7, 11), PLAYER_PED);
        assert_eq!(target(0x301_19e0, 10, 14), PLAYER_PED);
        assert_eq!(target(0x301_1a91, 3, 7), PLAYER_VEHICLE);
        assert_eq!(target(RUN_IN_PHASE, 0xe, 0x12), 0x6e0_8b2c);
        assert_eq!(target(NEXT_WEATHER, 0xe9, 0xed), WEATHER_FROM);
        assert_eq!(target(NEXT_WEATHER, 0xf8, 0xfc), WEATHER_TO);
        // Immediate weather setter globals
        assert_eq!(target(WEATHER_SET_IMMEDIATE, 8, 12), WEATHER_COUNT);
        assert_eq!(target(WEATHER_SET_IMMEDIATE, 61, 65), WEATHER_FROM);
        assert_eq!(target(WEATHER_SET_IMMEDIATE, 67, 71), WEATHER_TO);
        assert_eq!(target(WEATHER_SET_IMMEDIATE, 89, 93), WEATHER_LOCKED);
        // Weather table lookup globals
        assert_eq!(target(WEATHER_FIND_BY_HASH, 42, 46), WEATHER_COUNT);
        assert_eq!(target(WEATHER_FIND_BY_HASH, 59, 63), WEATHER_TABLE);
        // Clock & pause global
        assert_eq!(target(ADVANCE_CLOCK, 0x29, 0x2d), CLOCK_TIME);
        assert_eq!(target(CLOCK_UPDATE, 0x9c, 0xa1), CLOCK_PAUSED);
        // Vehicle metadata store & pool base
        assert_eq!(target(VEHMETA_CHECK_SPAWNABLE, 4, 8), VEHMETA_STORE);
        assert_eq!(target(VEHMETA_CHECK_SPAWNABLE, 61, 65), METADATA_POOL_BASE);
        // Outfit, clothing, ItemDatabase & Wardrobe Catalog stores
        assert_eq!(target(OUTFIT_STORE_GET, 13, 17), OUTFIT_STORE);
        assert_eq!(target(CLOTHING_STORE_GET, 26, 30), CLOTHING_STORE);
        assert_eq!(target(ITEMDB_UI_LOOKUP, 0x2e, 0x32), ITEM_DATABASE);
        assert_eq!(target(CATALOG_GET_CATEGORIES, 0x13, 0x17), WARDROBE_CATALOG_DB);
        // Spawner pool & player
        assert_eq!(target(SPAWN_VEHICLE_CHEAT, 0x62, 0x66), SPAWN_POOL);
        assert_eq!(target(SPAWN_VEHICLE_CHEAT, 0x99, 0x9d), PLAYER_PED);
        // Inventory & rewards
        assert_eq!(target(PLAYER_INVENTORY, 3, 7), PLAYER_PED);
        assert_eq!(target(GRANT_REWARD, 0x53, 0x57), NO_TRANSACTION);
        assert_eq!(target(0x1bd_fab0, 0x3c, 0x40), REWARD_REQUEST);
        assert_eq!(target(0x332_fe45, 0xf, 0x13), REWARD_REQUEST);
        assert_eq!(target(0x332_fe45, 3, 7), REWARD_PACKAGES);
        assert_eq!(target(0x1ce_8d10, 0x6d, 0x71), REWARD_PACKAGES);
        assert_eq!(std::mem::size_of::<RewardRequest>(), 0x40);
        assert_eq!(std::mem::offset_of!(RewardRequest, package), 0x18);
        assert_eq!(std::mem::size_of::<ClothingItemId>(), 12);
        assert_eq!(std::mem::size_of::<VehicleSpawnDesc>(), 0x740);
    }

    #[test]
    fn joaat_matches_known_rage_hashes() {
        // Known engine case-insensitive JOAAT32 vectors.
        assert_eq!(joaat("EXTRASUNNY"), joaat("extrasunny"));
        assert_eq!(joaat("CLEAR"), 0x36a83d84);
        assert_eq!(joaat("RAIN"), 0x54a69840);
        assert_eq!(joaat("THUNDER"), 0xb677829f);
        assert_eq!(joaat("OVERCAST"), 0xbb898d2d);
    }

    #[test]
    fn gxt_cleaning_and_disambiguation() {
        assert_eq!(clean_gxt_text("~w~Vice ~h~Shirt~s~"), Some("Vice Shirt".to_owned()));
        assert_eq!(clean_gxt_text("Line1~n~Line2"), Some("Line1 Line2".to_owned()));
        assert_eq!(clean_gxt_text("NULL"), None);
        assert_eq!(clean_gxt_text("   "), None);

        let mut list = vec![
            ClothingEntry { hash: 1, name: "White Tee".into(), category: "Tops".into(), category_hash: 0, is_outfit: false },
            ClothingEntry { hash: 2, name: "White Tee".into(), category: "Tops".into(), category_hash: 0, is_outfit: false },
            ClothingEntry { hash: 3, name: "Blue Jeans".into(), category: "Pants".into(), category_hash: 0, is_outfit: false },
        ];
        disambiguate_clothing_names(&mut list);
        assert_eq!(list[0].name, "White Tee");
        assert_eq!(list[1].name, "White Tee (2)");
        assert_eq!(list[2].name, "Blue Jeans");
    }

    #[test]
    fn dollars_have_separators() {
        assert_eq!(dollars(0), "$0");
        assert_eq!(dollars(999), "$999");
        assert_eq!(dollars(100_000), "$100,000");
        assert_eq!(dollars(-1_234_567), "-$1,234,567");
    }

    #[test]
    fn the_cash_package_is_the_largest_up_to_the_target() {
        let p = |id, amount| CashPackage { id, amount, area: 0 };
        assert_eq!(pick_cash_package(&[]), None);
        assert_eq!(pick_cash_package(&[p(1, 500), p(2, 5000), p(3, 250_000)]), Some((p(2, 5000), 20)));
        assert_eq!(pick_cash_package(&[p(1, 100)]), Some((p(1, 100), 20)));
        assert_eq!(pick_cash_package(&[p(1, 30_000)]), Some((p(1, 30_000), 4)));
        assert_eq!(pick_cash_package(&[p(3, 250_000), p(4, 150_000)]), Some((p(4, 150_000), 1)));
    }

    struct Fake {
        base: usize,
    }

    impl Fake {
        fn new() -> Fake {
            let base = unsafe { VirtualAlloc(std::ptr::null(), SPAWN_POOL + 0x1000, MEM_RESERVE, PAGE_READWRITE) } as usize;
            assert_ne!(base, 0);
            Fake { base }
        }

        fn write(&self, at: usize, bytes: &[u8]) {
            let start = (self.base + at) & !0xfff;
            let end = (self.base + at + bytes.len() + 0xfff) & !0xfff;
            unsafe {
                assert!(!VirtualAlloc(start as *const _, end - start, MEM_COMMIT, PAGE_EXECUTE_READWRITE).is_null());
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), (self.base + at) as *mut u8, bytes.len());
            }
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            unsafe { VirtualFree(self.base as *mut _, 0, MEM_RELEASE) };
        }
    }

    #[test]
    fn a_cheat_is_offered_only_on_the_expected_code() {
        let fake = Fake::new();
        assert!(verify(fake.base).iter().all(|(_, a)| a.is_err()));
        for c in &CHECKS {
            fake.write(c.at, &bytes(c.hex));
        }
        assert!(verify(fake.base).iter().all(|(_, a)| a.is_ok()));
        fake.write(NEXT_WEATHER + 3, &[0x90]);
        let allowed = verify(fake.base);
        for (cheat, a) in &allowed {
            if *cheat == Cheat::NextWeather {
                assert!(a.as_ref().unwrap_err().contains("next weather"));
            } else {
                assert!(a.is_ok(), "{cheat:?}");
            }
        }
        let n = bytes(CHECKS[0].hex).len();
        let code = unsafe { std::slice::from_raw_parts_mut((fake.base + RUN_IN_PHASE) as *mut u8, n) };
        assert_eq!(victory_loader::redirect_code(code, fake.base + RUN_IN_PHASE, 12).unwrap(), 2);
        assert_ne!(code, &bytes(CHECKS[0].hex)[..]);
        let next_w = CHECKS.iter().find(|c| c.at == NEXT_WEATHER).unwrap();
        fake.write(NEXT_WEATHER + 3, &bytes(&next_w.hex[6..8]));
        assert!(verify(fake.base).iter().all(|(_, a)| a.is_ok()));
        fake.write(RUN_IN_PHASE + 0xc, &[0x90]);
        assert!(verify(fake.base).iter().all(|(_, a)| a.as_ref().is_err_and(|w| w.contains("task queue"))));
    }

    #[test]
    fn a_thread_has_the_games_queues_by_the_redirected_block() {
        let mut queues = [0usize; 8];
        let mut block = vec![0u8; 0x1408];
        let mut tls = [0usize; 16];
        block[8] = 1;
        block[0x1400..0x1408].copy_from_slice(&(queues.as_ptr() as usize).to_le_bytes());
        tls[12] = block.as_ptr() as usize;
        assert!(!block_has_queues(tls.as_ptr() as usize, 12, None));
        queues[PHASE as usize] = 0x1234;
        assert!(block_has_queues(std::hint::black_box(tls.as_ptr() as usize), 12, None));
        assert!(!block_has_queues(tls.as_ptr() as usize, 0, None));
        block[8] = 0;
        assert!(!block_has_queues(std::hint::black_box(tls.as_ptr() as usize), 12, None));
        std::hint::black_box((&mut queues, &mut tls));
    }

    #[test]
    fn a_queued_cheat_runs_the_games_function_and_reads_back() {
        let fake = Fake::new();
        let b = fake.base;
        fake.write(RUN_IN_PHASE, &[0x48, 0x8b, 0x0a, 0xff, 0x62, 0x08]);
        // Fake weather step + empty weather table for refresh
        let mut step = vec![0x48, 0xb8];
        step.extend(((b + WEATHER_FROM) as u64).to_le_bytes());
        step.extend([0xc7, 0x00, 7, 0, 0, 0, 0xc7, 0x40, 0x04, 8, 0, 0, 0, 0xc3]);
        fake.write(NEXT_WEATHER, &step);
        fake.write(WEATHER_FROM, &[3, 0, 0, 0, 3, 0, 0, 0]);
        fake.write(WEATHER_COUNT, &[0, 0, 0, 0]);
        fake.write(WEATHER_TABLE, &[0; 8]);
        fake.write(WEATHER_LOCKED, &[0]);
        BASE.store(b, Relaxed);
        queue(b, Cheat::NextWeather);
        assert_eq!(feed::last_cheat_outcome(Cheat::NextWeather), Some((Outcome::Applied, "Weather 3/3 -> 7/8.".to_owned())));

        // Clock
        let mut advance = vec![0x48, 0xb8];
        advance.extend(((b + CLOCK_TIME) as u64).to_le_bytes());
        advance.extend([0x89, 0x08, 0xc7, 0x40, 0x04, 0, 0, 0, 0, 0xc3]);
        fake.write(ADVANCE_CLOCK, &advance);
        fake.write(CLOCK_TIME, &[14, 0, 0, 0, 37, 0, 0, 0]);
        queue(b, Cheat::SetHour(21));
        assert_eq!(feed::last_cheat_outcome(Cheat::SetHour(0)), Some((Outcome::Applied, "Clock 14:37 -> 21:00.".to_owned())));

        // Freeze time
        fake.write(CLOCK_PAUSED, &[0]);
        queue(b, Cheat::FreezeTime(true));
        assert_eq!(peek(b + CLOCK_PAUSED, 1), Some(1));
        queue(b, Cheat::FreezeTime(false));
        assert_eq!(peek(b + CLOCK_PAUSED, 1), Some(0));

        // No player yet
        fake.write(PLAYER_PED, &[0; 8]);
        queue(b, Cheat::ClearWanted);
        assert_eq!(feed::last_cheat_outcome(Cheat::ClearWanted).map(|d| d.0), Some(Outcome::Refused));
    }
}
