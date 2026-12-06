//! What other crates give the menu, and what the menu asks of them.
//!
//! - Sections of rows: the HLE probes of the title's streaming
//!   (`victory_hle::title_stream`) put their latest look here; the menu's
//!   title tab shows each as rows of a name and a value.
//! - The title's quality levels (`victory_hle::title_settings`): their live
//!   values and whether they can be changed ([`publish_title_settings`]);
//!   the menu's changes wait here ([`request_title_settings`]) until the
//!   title's own settings update takes them on its thread
//!   ([`take_title_settings_request`]), and what came of it is said back
//!   ([`title_settings_outcome`]).
//! - The Cheats tab (`VICTORY_CHEATS`, `victory_hle::title_cheats`): which
//!   cheats the game's code allows ([`publish_cheats`]); a click waits here
//!   ([`request_cheat`]) until one of the title's threads takes it
//!   ([`take_cheat_request`]) and hands it to the game's own task queue, and
//!   what the game did is said back ([`cheat_outcome`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Instant;

struct Section {
    name: &'static str,
    at: Instant,
    rows: Vec<(String, String)>,
}

static SECTIONS: Mutex<Vec<Section>> = Mutex::new(Vec::new());

/// Puts `rows` in place of what section `name` held.
pub fn publish(name: &'static str, rows: Vec<(String, String)>) {
    let mut sections = SECTIONS.lock().unwrap_or_else(|e| e.into_inner());
    let at = Instant::now();
    match sections.iter_mut().find(|s| s.name == name) {
        Some(s) => (s.at, s.rows) = (at, rows),
        None => sections.push(Section { name, at, rows }),
    }
}

/// Each section's name, seconds since it was given, and rows.
pub(crate) fn sections() -> Vec<(&'static str, f32, Vec<(String, String)>)> {
    let sections = SECTIONS.lock().unwrap_or_else(|e| e.into_inner());
    sections.iter().map(|s| (s.name, s.at.elapsed().as_secs_f32(), s.rows.clone())).collect()
}

/// A quality level of the title's settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TitleKnob {
    /// Its name in the title's settings (`directionalShadowQuality`).
    pub name: &'static str,
    /// Its value now, and when the run began.
    pub value: u32,
    pub start: u32,
    /// The highest value offered.
    pub max: u32,
}

/// The title's levels as last read, whether they can be changed (or why
/// not), and when they were read.
#[derive(Clone, Debug)]
pub(crate) struct TitleSettings {
    pub(crate) knobs: Vec<TitleKnob>,
    pub(crate) edit: Result<(), String>,
    pub(crate) at: Instant,
    /// What came of the last change asked for, and when.
    pub(crate) done: Option<(Outcome, String, Instant)>,
    /// The game's settings update as our hook saw it: calls, and seconds
    /// since the last one (`None`: not since the start).
    pub(crate) update: (u64, Option<f32>),
}

/// Where a change asked for stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Asked, not taken by the game yet.
    Waiting,
    /// The game took it and applied it, and the levels read back hold it.
    Applied,
    /// Refused or put back, with the reason in the text.
    Refused,
}

/// Bytes the title's DirectStorage reads delivered since the start
/// (`victory_hle::modules::dstorage`), for the startup card.
static DATA_READ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A DirectStorage request of the title's finished with `bytes`.
#[inline]
pub fn add_data_read(bytes: u64) {
    DATA_READ.fetch_add(bytes, Relaxed);
}

pub(crate) fn data_read() -> u64 {
    DATA_READ.load(Relaxed)
}

static TITLE: Mutex<Option<TitleSettings>> = Mutex::new(None);
static REQUEST: Mutex<Option<Vec<(&'static str, u32)>>> = Mutex::new(None);
static PENDING: AtomicBool = AtomicBool::new(false);
/// When the waiting request was asked for.
static ASKED: Mutex<Option<Instant>> = Mutex::new(None);
/// What came of the last request before the levels were first published.
static OUTCOME: Mutex<Option<(Outcome, String, Instant)>> = Mutex::new(None);

/// The title's quality levels as read now; `edit`: whether the menu can
/// change them (`Err`: why not, shown in the menu); `update`: the game's
/// settings update's calls and seconds since its last.
pub fn publish_title_settings(knobs: Vec<TitleKnob>, edit: Result<(), String>, update: (u64, Option<f32>)) {
    let mut title = TITLE.lock().unwrap_or_else(|e| e.into_inner());
    let done = OUTCOME.lock().unwrap_or_else(|e| e.into_inner()).clone();
    *title = Some(TitleSettings { knobs, edit, at: Instant::now(), done, update });
}

/// What came of the change asked for, for the menu (and the log, by the
/// caller).
pub fn title_settings_outcome(outcome: Outcome, text: String) {
    let at = Instant::now();
    *OUTCOME.lock().unwrap_or_else(|e| e.into_inner()) = Some((outcome, text.clone(), at));
    if let Some(title) = TITLE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        title.done = Some((outcome, text, at));
    }
}

/// How long the waiting request has waited.
pub fn title_settings_request_age() -> Option<std::time::Duration> {
    ASKED.lock().unwrap_or_else(|e| e.into_inner()).map(|t| t.elapsed())
}

/// A function of the HLE side's that may take a waiting request on the
/// title's thread ([`title_thread_point`]).
static TITLE_THREAD_POINT: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Sets what [`title_thread_point`] runs.
pub fn set_title_thread_point(f: fn()) {
    let _ = TITLE_THREAD_POINT.set(f);
}

/// The title called into our layer (its frame wait, its input reading):
/// with a request waiting, the HLE side may take it here, on this thread.
#[inline]
pub fn title_thread_point() {
    if PENDING.load(Relaxed)
        && let Some(f) = TITLE_THREAD_POINT.get()
    {
        f();
    }
    if (CHEAT_PENDING.load(Relaxed) || CHEAT_TICKING.load(Relaxed))
        && let Some(f) = CHEAT_THREAD_POINT.get()
    {
        f();
    }
}

/// A cheat of the menu's Cheats tab (`VICTORY_CHEATS`). The HLE side
/// (`victory_hle::title_cheats`) makes it with the game's own functions, on
/// the game's update.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cheat {
    /// The player's health back to full.
    Heal,
    /// No wanted level.
    ClearWanted,
    /// One star more.
    WantedUp,
    /// One star less.
    WantedDown,
    /// Keep wanted level at zero on the game's update.
    NeverWanted(bool),
    /// The player's vehicle repaired.
    RepairVehicle,
    /// Keep the player's current vehicle repaired on the game's update.
    VehicleGodMode(bool),
    /// Flip the player's current vehicle upright.
    FlipVehicle,
    /// Delete the player's current (or last spawned) vehicle.
    DeleteVehicle,
    /// Warp the player into the driver seat of the last spawned vehicle.
    WarpIntoLastVehicle,
    /// The next weather.
    NextWeather,
    /// Set weather immediately by table index, optionally locking it.
    SetWeather { index: u32, lock: bool },
    /// The clock moved on to this hour (0-23) and minute (0-59).
    SetHour(u8),
    /// Set exact clock time (hour, minute).
    SetTime { hour: u8, minute: u8 },
    /// Pause or resume the in-game clock.
    FreezeTime(bool),
    /// Spawn a vehicle by its 64-bit model hash, optionally warping the
    /// player straight into the driver seat.
    SpawnVehicle { hash: u64, warp_in: bool },
    /// Cash added to the player's inventory by the game's own reward path.
    AddCash,
    /// God mode turned on (`true`) or off: the player's health refilled on
    /// the game's update while on.
    GodMode(bool),
    /// Stream (if needed) and equip a clothing item or full outfit live.
    EquipClothing { hash: u32, is_outfit: bool },
    /// Remove a clothing item or outfit from the player ped.
    RemoveClothing { hash: u32, is_outfit: bool },
    /// Refresh live vehicle, weather, and character clothing catalogs.
    RefreshCatalogs,
    /// Benchmark tools: the player (or the player's vehicle) moved to a world
    /// position; floats as their bits (so the cheat stays `Eq`/`Hash`), the
    /// heading `u32::MAX` to keep the current one ([`Cheat::teleport`]).
    Teleport { x: u32, y: u32, z: u32, heading: u32 },
    /// Benchmark tools: the player's physical wallet cash (`0x545aa73a`) set to
    /// exactly this many dollars.
    SetCash(i64),
    /// Benchmark tools: the player's BuckMe / bank account (`0x96f2de61`) set
    /// to exactly this many dollars.
    SetBuckMe(i64),
    /// Benchmark tools: how far the player goes each frame, times the game's
    /// own movement (1 = off), on foot and in vehicles.
    SpeedBoost(u8),
    /// Benchmark tools: fly mode (arrow keys, Page Up / Page Down) at this many
    /// metres a second; 0 = off.
    Fly(u16),
    /// Benchmark tools: health full, no wanted level, the vehicle repaired and
    /// the cash set to this many dollars (the state a test begins from).
    ResetTestState(i64),
    /// Change Jason & Lucia's shared relationship level (the couple's page of
    /// the pause menu): `0` = Running on Empty (1/4), `1` = Not So Hot (2/4),
    /// `2` = Crazy in Love (3/4), `3` = Hot Together (4/4); `10` / `11` one
    /// level down / up.
    SetRelationship(u8),
    /// Change one character's own Criminal Profile (their sheet in the pause
    /// menu): `who` 1 = Jason, 2 = Lucia; `score` from +100 (Professional)
    /// to -100 (Psycho), as the game keeps it ([`criminal_profile_label`]).
    SetCharacterProfile { who: u8, score: i8 },
    /// Change one (or all, when `slot == u8::MAX`) of the player's Physical
    /// Level attributes (`slot` 0..=3 -> `attr_id` 30..=33) to `level`
    /// (`u8::MAX` = max rank).
    SetPhysicalLevel { slot: u8, level: u8 },
    /// Change one of Jason's or Lucia's Fitness stats in `CStatsMgr`:
    /// `owner` 0=Active ped, 1=Jason, 2=Lucia;
    /// `stat` 0=Muscle, 1=Cardio, 2=Focus, 3=Weight.
    SetFitnessStat { owner: u8, stat: u8, value: i32 },
    /// Toggle infinite ammo on the active player ped's weapon inventory.
    InfiniteAmmo(bool),
    /// Force full wide hard aim lock-on whenever aiming with a gun (LT).
    AimAssist(bool),
    /// One-shot combat mode for player attacks: `0` = Off, `1` = 1-Shot Kill,
    /// `2` = 1-Shot Incapacitate.
    OneShotMode(u8),
}

impl Cheat {
    /// [`Cheat::Teleport`] to `(x, y, z)`, turned to `heading` (degrees) if given.
    pub fn teleport(x: f32, y: f32, z: f32, heading: Option<f32>) -> Cheat {
        Cheat::Teleport { x: x.to_bits(), y: y.to_bits(), z: z.to_bits(), heading: heading.map_or(u32::MAX, f32::to_bits) }
    }

    /// The position and heading of a [`Cheat::Teleport`].
    pub fn teleport_target(self) -> Option<(f32, f32, f32, Option<f32>)> {
        match self {
            Cheat::Teleport { x, y, z, heading } => Some((
                f32::from_bits(x),
                f32::from_bits(y),
                f32::from_bits(z),
                (heading != u32::MAX).then(|| f32::from_bits(heading)),
            )),
            _ => None,
        }
    }
}

/// Where the player is (benchmark tools), as the HLE side last read it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlayerPose {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub heading: f32,
    pub in_vehicle: bool,
}

/// Jason & Lucia's shared relationship as last read from the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelationshipState {
    /// `0..=3`: level 1/4 to 4/4 ([`relationship_label`]).
    pub tier: u8,
    /// Score in `0..=100`.
    pub score: i32,
    /// The game's lock flag (`[mgr + 0x191]`).
    pub irredeemable: bool,
}

impl RelationshipState {
    /// The level shown (`0..=3`).
    pub fn effective_tier(self) -> u8 {
        self.tier.min(3)
    }

    pub fn label(self) -> &'static str {
        relationship_label(self.effective_tier())
    }
}

/// The relationship level's name as the pause menu shows it (`0..=3`).
pub fn relationship_label(tier: u8) -> &'static str {
    match tier {
        0 => "Running on Empty",
        1 => "Not So Hot",
        2 => "Crazy in Love",
        _ => "Hot Together",
    }
}

/// A character's Criminal Profile tier names (`0..=3`), Professional first.
pub const CRIMINAL_PROFILES: [&str; 4] = ["Professional", "Hardened", "Violent", "Psycho"];

/// The score [`Cheat::SetCharacterProfile`] gives each tier: values the
/// pause menu was seen to show as that tier (Lucia at -25 Hardened, -60
/// Violent, Jason at -88 Psycho, +90 Professional).
pub const CRIMINAL_PROFILE_SCORES: [i8; 4] = [90, -25, -60, -90];

/// The tier a character's score is shown as (`0..=3`): the nearest of
/// [`CRIMINAL_PROFILE_SCORES`] (the game's own cut-offs are not read).
pub fn criminal_profile_tier(score: f32) -> u8 {
    CRIMINAL_PROFILE_SCORES
        .iter()
        .enumerate()
        .min_by(|a, b| (f32::from(*a.1) - score).abs().total_cmp(&(f32::from(*b.1) - score).abs()))
        .map_or(0, |(i, _)| i as u8)
}

/// A character's Criminal Profile tier name for `score`.
pub fn criminal_profile_label(score: f32) -> &'static str {
    CRIMINAL_PROFILES[usize::from(criminal_profile_tier(score))]
}

/// Jason's and Lucia's Criminal Profile scores as last read from the game.
static CHARACTER_PROFILES: Mutex<[Option<f32>; 2]> = Mutex::new([None, None]);

pub fn publish_character_profiles(scores: [Option<f32>; 2]) {
    *CHARACTER_PROFILES.lock().unwrap_or_else(|e| e.into_inner()) = scores;
}

/// `[Jason, Lucia]`.
pub fn character_profiles() -> [Option<f32>; 2] {
    *CHARACTER_PROFILES.lock().unwrap_or_else(|e| e.into_inner())
}

/// One live Physical Level attribute (`attr_id` 30..=33 on `CPedAttributeComponent`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhysicalAttrEntry {
    pub slot: u8,
    pub attr_id: u32,
    pub name: String,
    pub rank: i32,
    pub base_rank: i32,
    pub min_rank: i32,
    pub max_rank: i32,
    pub points: i32,
}

/// Live snapshot of the active character's Physical Level attributes and both
/// protagonists' Fitness stats.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhysicalState {
    pub character: String,
    pub attrs: Vec<PhysicalAttrEntry>,
    /// Active character's `[Muscle, Cardio, Focus, Weight]` from `CStatsMgr`.
    pub fitness: [Option<i32>; 4],
    /// Jason's `[Muscle, Cardio, Focus, Weight]` from `CStatsMgr`.
    pub fitness_jason: [Option<i32>; 4],
    /// Lucia's `[Muscle, Cardio, Focus, Weight]` from `CStatsMgr`.
    pub fitness_lucia: [Option<i32>; 4],
}

impl PhysicalState {
    /// Returns the fitness array for `owner` (`0` = Active, `1` = Jason, `2` = Lucia).
    pub fn fitness_for(&self, owner: u8) -> &[Option<i32>; 4] {
        match owner {
            1 => &self.fitness_jason,
            2 => &self.fitness_lucia,
            _ => &self.fitness,
        }
    }
}

/// Display name for a Fitness stat index (`0..=3`).
pub fn fitness_stat_label(stat: u8) -> &'static str {
    match stat {
        0 => "Muscle",
        1 => "Cardio",
        2 => "Focus",
        _ => "Weight",
    }
}

static PLAYER_POSE: Mutex<Option<(PlayerPose, Instant)>> = Mutex::new(None);
static PLAYER_CASH: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(i64::MIN);
static PLAYER_BUCKME: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(i64::MIN);
static RELATIONSHIP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PHYSICAL_STATE: Mutex<Option<PhysicalState>> = Mutex::new(None);
static SPEED_BOOST: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(1);
static FLY_SPEED: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);

/// The HLE side read the player's pose.
pub fn publish_player_pose(pose: Option<PlayerPose>) {
    *PLAYER_POSE.lock().unwrap_or_else(|e| e.into_inner()) = pose.map(|p| (p, Instant::now()));
}

/// The player's pose, if read in the last two seconds.
pub fn player_pose() -> Option<PlayerPose> {
    let pose = *PLAYER_POSE.lock().unwrap_or_else(|e| e.into_inner());
    pose.filter(|(_, at)| at.elapsed() < std::time::Duration::from_secs(2)).map(|(p, _)| p)
}

/// The player's cash as the HLE side last counted it.
pub fn publish_cash(dollars: Option<i64>) {
    PLAYER_CASH.store(dollars.unwrap_or(i64::MIN), Relaxed);
}

pub fn player_cash() -> Option<i64> {
    Some(PLAYER_CASH.load(Relaxed)).filter(|&c| c != i64::MIN)
}

/// The player's BuckMe balance as the HLE side last counted it.
pub fn publish_buckme(dollars: Option<i64>) {
    PLAYER_BUCKME.store(dollars.unwrap_or(i64::MIN), Relaxed);
}

pub fn player_buckme() -> Option<i64> {
    Some(PLAYER_BUCKME.load(Relaxed)).filter(|&c| c != i64::MIN)
}

/// Jason & Lucia's relationship as the HLE side last read it.
pub fn publish_relationship(state: Option<RelationshipState>) {
    let packed = match state {
        Some(s) => {
            (1u64 << 63)
                | ((u64::from(s.irredeemable)) << 40)
                | ((u64::from(s.tier.min(3))) << 32)
                | (s.score as u32 as u64)
        }
        None => 0,
    };
    RELATIONSHIP.store(packed, Relaxed);
}

pub fn relationship() -> Option<RelationshipState> {
    let packed = RELATIONSHIP.load(Relaxed);
    if packed & (1u64 << 63) == 0 {
        return None;
    }
    Some(RelationshipState {
        tier: ((packed >> 32) & 0xff) as u8,
        score: (packed & 0xffff_ffff) as u32 as i32,
        irredeemable: ((packed >> 40) & 1) != 0,
    })
}

/// The active character's Physical Level & Fitness stats as the HLE side last read them.
pub fn publish_physical_state(state: PhysicalState) {
    *PHYSICAL_STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(state);
}

pub fn physical_state() -> PhysicalState {
    PHYSICAL_STATE.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// The speed multiplier in effect (1 = off).
pub fn set_speed_boost(times: u8) {
    SPEED_BOOST.store(times.max(1), Relaxed);
}

pub fn speed_boost() -> u8 {
    SPEED_BOOST.load(Relaxed).max(1)
}

/// Fly mode's speed in metres a second (0 = off).
pub fn set_fly_speed(speed: u16) {
    FLY_SPEED.store(speed, Relaxed);
}

pub fn fly_speed() -> u16 {
    FLY_SPEED.load(Relaxed)
}

/// The saved benchmark spots (`%LOCALAPPDATA%\ReVIctory\bench_bookmarks.toml`,
/// the `[[spot]]` entries `scripts\bench.ps1` and `VICTORY_BENCH_COORDS`' F9
/// use).
#[derive(Clone, Debug, PartialEq)]
pub struct BenchSpot {
    pub name: String,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub heading: Option<f32>,
}

/// Where the saved spots are kept.
pub fn bench_spots_path() -> Option<std::path::PathBuf> {
    let dir = std::env::var_os("LOCALAPPDATA")?;
    Some(std::path::Path::new(&dir).join("ReVIctory").join("bench_bookmarks.toml"))
}

/// The `[[spot]]` entries of `text` (other tables and keys are skipped).
pub fn parse_bench_spots(text: &str) -> Vec<BenchSpot> {
    let mut out: Vec<BenchSpot> = Vec::new();
    let mut cur: Option<(String, [Option<f32>; 4])> = None;
    let finish = |out: &mut Vec<BenchSpot>, cur: Option<(String, [Option<f32>; 4])>| {
        if let Some((name, [Some(x), Some(y), Some(z), heading])) = cur {
            out.push(BenchSpot { name, x, y, z, heading });
        }
    };
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.starts_with('[') {
            finish(&mut out, cur.take());
            if line == "[[spot]]" {
                cur = Some((format!("spot {}", out.len() + 1), [None; 4]));
            }
            continue;
        }
        let Some((spot_name, vals)) = cur.as_mut() else { continue };
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "name" => *spot_name = v.trim_matches('"').to_owned(),
            "x" | "y" | "z" | "heading" => {
                let i = ["x", "y", "z", "heading"].iter().position(|n| *n == k).unwrap_or(0);
                vals[i] = v.parse().ok();
            }
            _ => {}
        }
    }
    finish(&mut out, cur);
    out
}

/// The saved spots, read from [`bench_spots_path`].
pub fn bench_spots() -> Vec<BenchSpot> {
    bench_spots_path().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| parse_bench_spots(&t)).unwrap_or_default()
}

/// `spots` written as `[[spot]]` entries.
pub fn format_bench_spots(spots: &[BenchSpot]) -> String {
    let mut out = String::from("# Benchmark spots (ReVIctory Cheats tab, scripts\\bench.ps1, VICTORY_BENCH_COORDS F9).\n");
    for s in spots {
        let name = s.name.replace('"', "'");
        out.push_str(&format!("\n[[spot]]\nname = \"{name}\"\nx = {:.2}\ny = {:.2}\nz = {:.2}\n", s.x, s.y, s.z));
        if let Some(h) = s.heading {
            out.push_str(&format!("heading = {h:.1}\n"));
        }
    }
    out
}

/// Writes `spots` to [`bench_spots_path`].
pub fn save_bench_spots(spots: &[BenchSpot]) -> std::io::Result<()> {
    let path = bench_spots_path().ok_or_else(|| std::io::Error::other("no LOCALAPPDATA"))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, format_bench_spots(spots))
}

/// A vehicle discovered live from the game's vehicle metadata store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VehicleEntry {
    pub hash: u64,
    pub name: String,
    pub make: String,
    pub class_name: String,
}

impl VehicleEntry {
    /// Display label used in the dropdown (`"Vapid Dominator"` or `"Dominator"`).
    pub fn display_label(&self) -> String {
        if self.make.is_empty() || self.name.to_ascii_lowercase().starts_with(&self.make.to_ascii_lowercase()) {
            self.name.clone()
        } else {
            format!("{} {}", self.make, self.name)
        }
    }
}

/// A weather type discovered live from `g_pWeatherTypeTable`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeatherEntry {
    pub index: u32,
    pub hash: u32,
    pub name: String,
}

/// Live weather catalog + current active weather indices.
#[derive(Clone, Debug, Default)]
pub struct WeatherCatalog {
    pub entries: Vec<WeatherEntry>,
    pub current_from: u32,
    pub current_to: u32,
    pub locked: bool,
}

/// A clothing item or full outfit discovered live for the current character.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClothingEntry {
    pub hash: u32,
    pub name: String,
    pub category: String,
    pub category_hash: u32,
    pub is_outfit: bool,
}

/// Live wardrobe catalog for the active player character.
#[derive(Clone, Debug, Default)]
pub struct ClothingCatalog {
    pub bucket: u8,
    pub character_label: String,
    pub outfits: Vec<ClothingEntry>,
    pub items: Vec<ClothingEntry>,
    pub categories: Vec<String>,
}

/// Fallback cheat vehicle hashes (used if the live vehicle metadata store has
/// not finished loading yet).
pub const CHEAT_VEHICLES: [(u8, &str); 8] =
    [(7, "Cheat #7"), (8, "Cheat #8"), (9, "Cheat #9"), (10, "Cheat #10"), (11, "Cheat #11"), (13, "Cheat #13"), (14, "Cheat #14"), (15, "Cheat #15")];

impl Cheat {
    /// Each kind of cheat once (parameterized variants carry default values).
    pub const ALL: [Cheat; 34] = [
        Cheat::Heal,
        Cheat::ClearWanted,
        Cheat::WantedUp,
        Cheat::WantedDown,
        Cheat::NeverWanted(false),
        Cheat::RepairVehicle,
        Cheat::VehicleGodMode(false),
        Cheat::FlipVehicle,
        Cheat::DeleteVehicle,
        Cheat::WarpIntoLastVehicle,
        Cheat::NextWeather,
        Cheat::SetWeather { index: 0, lock: false },
        Cheat::SetHour(0),
        Cheat::SetTime { hour: 0, minute: 0 },
        Cheat::FreezeTime(false),
        Cheat::SpawnVehicle { hash: 0, warp_in: false },
        Cheat::AddCash,
        Cheat::GodMode(false),
        Cheat::EquipClothing { hash: 0, is_outfit: false },
        Cheat::RemoveClothing { hash: 0, is_outfit: false },
        Cheat::RefreshCatalogs,
        Cheat::Teleport { x: 0, y: 0, z: 0, heading: 0 },
        Cheat::SetCash(0),
        Cheat::SetBuckMe(0),
        Cheat::SpeedBoost(1),
        Cheat::Fly(0),
        Cheat::ResetTestState(0),
        Cheat::SetRelationship(0),
        Cheat::SetCharacterProfile { who: 0, score: 0 },
        Cheat::SetPhysicalLevel { slot: 0, level: 0 },
        Cheat::SetFitnessStat { owner: 0, stat: 0, value: 0 },
        Cheat::InfiniteAmmo(false),
        Cheat::AimAssist(false),
        Cheat::OneShotMode(0),
    ];

    /// The cheat without its value (what availability and outcomes are
    /// kept by).
    pub fn kind(self) -> Cheat {
        match self {
            Cheat::NeverWanted(_) => Cheat::NeverWanted(false),
            Cheat::VehicleGodMode(_) => Cheat::VehicleGodMode(false),
            Cheat::SetWeather { .. } => Cheat::SetWeather { index: 0, lock: false },
            Cheat::SetHour(_) => Cheat::SetHour(0),
            Cheat::SetTime { .. } => Cheat::SetTime { hour: 0, minute: 0 },
            Cheat::FreezeTime(_) => Cheat::FreezeTime(false),
            Cheat::SpawnVehicle { .. } => Cheat::SpawnVehicle { hash: 0, warp_in: false },
            Cheat::GodMode(_) => Cheat::GodMode(false),
            Cheat::EquipClothing { .. } => Cheat::EquipClothing { hash: 0, is_outfit: false },
            Cheat::RemoveClothing { .. } => Cheat::RemoveClothing { hash: 0, is_outfit: false },
            Cheat::Teleport { .. } => Cheat::Teleport { x: 0, y: 0, z: 0, heading: 0 },
            Cheat::SetCash(_) => Cheat::SetCash(0),
            Cheat::SetBuckMe(_) => Cheat::SetBuckMe(0),
            Cheat::SpeedBoost(_) => Cheat::SpeedBoost(1),
            Cheat::Fly(_) => Cheat::Fly(0),
            Cheat::ResetTestState(_) => Cheat::ResetTestState(0),
            Cheat::SetRelationship(_) => Cheat::SetRelationship(0),
            Cheat::SetCharacterProfile { .. } => Cheat::SetCharacterProfile { who: 0, score: 0 },
            Cheat::SetPhysicalLevel { .. } => Cheat::SetPhysicalLevel { slot: 0, level: 0 },
            Cheat::SetFitnessStat { .. } => Cheat::SetFitnessStat { owner: 0, stat: 0, value: 0 },
            Cheat::InfiniteAmmo(_) => Cheat::InfiniteAmmo(false),
            Cheat::AimAssist(_) => Cheat::AimAssist(false),
            Cheat::OneShotMode(_) => Cheat::OneShotMode(0),
            c => c,
        }
    }

    /// Index of `self.kind()` in [`Cheat::ALL`].
    pub fn kind_index(self) -> usize {
        let k = self.kind();
        Cheat::ALL.iter().position(|&c| c == k).unwrap_or(0)
    }

    /// What the menu calls it.
    pub fn label(self) -> &'static str {
        match self {
            Cheat::Heal => "Heal",
            Cheat::ClearWanted => "Clear wanted level",
            Cheat::WantedUp => "Wanted level +1",
            Cheat::WantedDown => "Wanted level −1",
            Cheat::NeverWanted(_) => "Never wanted",
            Cheat::RepairVehicle => "Repair vehicle",
            Cheat::VehicleGodMode(_) => "Vehicle god mode",
            Cheat::FlipVehicle => "Flip vehicle upright",
            Cheat::DeleteVehicle => "Delete vehicle",
            Cheat::WarpIntoLastVehicle => "Enter last vehicle",
            Cheat::NextWeather => "Next weather",
            Cheat::SetWeather { .. } => "Set weather",
            Cheat::SetHour(_) => "Time of day",
            Cheat::SetTime { .. } => "Set clock time",
            Cheat::FreezeTime(_) => "Freeze time",
            Cheat::SpawnVehicle { .. } => "Spawn vehicle",
            Cheat::AddCash => "Add cash",
            Cheat::GodMode(_) => "God mode",
            Cheat::EquipClothing { is_outfit: true, .. } => "Equip outfit",
            Cheat::EquipClothing { is_outfit: false, .. } => "Equip clothing",
            Cheat::RemoveClothing { is_outfit: true, .. } => "Remove outfit",
            Cheat::RemoveClothing { is_outfit: false, .. } => "Remove clothing",
            Cheat::RefreshCatalogs => "Refresh catalogs",
            Cheat::Teleport { .. } => "Teleport",
            Cheat::SetCash(_) => "Set cash",
            Cheat::SetBuckMe(_) => "Set BuckMe",
            Cheat::SpeedBoost(_) => "Speed multiplier",
            Cheat::Fly(_) => "Fly mode",
            Cheat::ResetTestState(_) => "Reset test state",
            Cheat::SetRelationship(_) => "Relationship",
            Cheat::SetCharacterProfile { .. } => "Criminal profile",
            Cheat::SetPhysicalLevel { .. } => "Physical level",
            Cheat::SetFitnessStat { .. } => "Fitness stat",
            Cheat::InfiniteAmmo(_) => "Infinite ammo",
            Cheat::AimAssist(_) => "Hard aim lock-on",
            Cheat::OneShotMode(_) => "One-shot mode",
        }
    }
}

/// What the HLE side said of each cheat (whether the game's functions are
/// the ones expected), and what came of the ones asked for.
#[derive(Clone, Debug, Default)]
pub(crate) struct Cheats {
    /// `None`: not checked yet.
    pub(crate) each: Option<Vec<(Cheat, Result<(), String>)>>,
    /// The last outcome of each cheat asked for, and when.
    pub(crate) done: Vec<(Cheat, Outcome, String, Instant)>,
}

static CHEATS: Mutex<Cheats> = Mutex::new(Cheats { each: None, done: Vec::new() });
/// The cheats asked for and not taken yet, oldest first, with when.
static CHEAT_QUEUE: Mutex<std::collections::VecDeque<(Cheat, Instant)>> = Mutex::new(std::collections::VecDeque::new());
static CHEAT_PENDING: AtomicBool = AtomicBool::new(false);
/// A function of the HLE side's that may take waiting cheats on the title's
/// thread ([`title_thread_point`]).
static CHEAT_THREAD_POINT: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();
/// Whether the HLE side wants [`title_thread_point`] even with no cheat
/// waiting (god mode / never wanted / vehicle god mode / catalog discovery).
static CHEAT_TICKING: AtomicBool = AtomicBool::new(false);
/// Live toggle states reported back by the HLE side.
static GOD_MODE: AtomicBool = AtomicBool::new(false);
static NEVER_WANTED: AtomicBool = AtomicBool::new(false);
static VEHICLE_GOD_MODE: AtomicBool = AtomicBool::new(false);
static FREEZE_TIME: AtomicBool = AtomicBool::new(false);
static INFINITE_AMMO: AtomicBool = AtomicBool::new(false);
static AIM_ASSIST: AtomicBool = AtomicBool::new(false);
static ONE_SHOT_MODE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Live game catalogs discovered on the game thread.
static VEHICLE_CATALOG: Mutex<Vec<VehicleEntry>> = Mutex::new(Vec::new());
static WEATHER_CATALOG: Mutex<WeatherCatalog> = Mutex::new(WeatherCatalog {
    entries: Vec::new(),
    current_from: 0,
    current_to: 0,
    locked: false,
});
static CLOTHING_CATALOG: Mutex<ClothingCatalog> = Mutex::new(ClothingCatalog {
    bucket: 0,
    character_label: String::new(),
    outfits: Vec::new(),
    items: Vec::new(),
    categories: Vec::new(),
});
/// At most this many cheats wait (more clicks while the game is busy are
/// refused, not stacked).
const CHEAT_QUEUE_MAX: usize = 8;

/// Sets what [`title_thread_point`] runs while a cheat waits.
pub fn set_cheat_thread_point(f: fn()) {
    let _ = CHEAT_THREAD_POINT.set(f);
}

/// Whether [`title_thread_point`] calls the HLE side's function on every
/// call of the title's, not only while a cheat waits.
pub fn set_cheat_ticking(on: bool) {
    CHEAT_TICKING.store(on, Relaxed);
}

/// God mode is on or off now (the HLE side made it so).
pub fn set_god_mode(on: bool) {
    GOD_MODE.store(on, Relaxed);
}

/// Whether god mode is on.
pub fn god_mode() -> bool {
    GOD_MODE.load(Relaxed)
}

pub fn set_never_wanted(on: bool) {
    NEVER_WANTED.store(on, Relaxed);
}

pub fn never_wanted() -> bool {
    NEVER_WANTED.load(Relaxed)
}

pub fn set_vehicle_god_mode(on: bool) {
    VEHICLE_GOD_MODE.store(on, Relaxed);
}

pub fn vehicle_god_mode() -> bool {
    VEHICLE_GOD_MODE.load(Relaxed)
}

pub fn set_freeze_time(on: bool) {
    FREEZE_TIME.store(on, Relaxed);
}

pub fn freeze_time() -> bool {
    FREEZE_TIME.load(Relaxed)
}

pub fn set_infinite_ammo(on: bool) {
    INFINITE_AMMO.store(on, Relaxed);
}

pub fn infinite_ammo() -> bool {
    INFINITE_AMMO.load(Relaxed)
}

pub fn set_aim_assist(on: bool) {
    AIM_ASSIST.store(on, Relaxed);
}

pub fn aim_assist() -> bool {
    AIM_ASSIST.load(Relaxed)
}

pub fn set_one_shot_mode(mode: u8) {
    ONE_SHOT_MODE.store(mode, Relaxed);
}

pub fn one_shot_mode() -> u8 {
    ONE_SHOT_MODE.load(Relaxed)
}

/// Publishes the live vehicle list discovered from the game's metadata store.
pub fn publish_vehicles(entries: Vec<VehicleEntry>) {
    *VEHICLE_CATALOG.lock().unwrap_or_else(|e| e.into_inner()) = entries;
}

pub fn vehicles() -> Vec<VehicleEntry> {
    VEHICLE_CATALOG.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Publishes the live weather list and active indices.
pub fn publish_weathers(entries: Vec<WeatherEntry>, current_from: u32, current_to: u32, locked: bool) {
    *WEATHER_CATALOG.lock().unwrap_or_else(|e| e.into_inner()) = WeatherCatalog {
        entries,
        current_from,
        current_to,
        locked,
    };
}

pub fn weathers() -> WeatherCatalog {
    WEATHER_CATALOG.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Publishes the live outfits and clothing items for the current character.
pub fn publish_clothing(catalog: ClothingCatalog) {
    *CLOTHING_CATALOG.lock().unwrap_or_else(|e| e.into_inner()) = catalog;
}

pub fn clothing() -> ClothingCatalog {
    CLOTHING_CATALOG.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether the Cheats tab is on (`VICTORY_CHEATS`, else the menu's saved
/// choice; off by default).
pub fn cheats_enabled() -> bool {
    crate::live::CHEATS.get()
}

/// Whether each cheat can be made (`Err`: why not, shown in the menu).
pub fn publish_cheats(each: Vec<(Cheat, Result<(), String>)>) {
    CHEATS.lock().unwrap_or_else(|e| e.into_inner()).each = Some(each);
}

pub(crate) fn cheats() -> Cheats {
    CHEATS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// What the menu was told of `cheat` last.
pub fn last_cheat_outcome(cheat: Cheat) -> Option<(Outcome, String)> {
    cheats().done.iter().find(|d| d.0.kind() == cheat.kind()).map(|d| (d.1, d.2.clone()))
}

/// What came of a cheat asked for, for the menu (and the log, by the
/// caller).
pub fn cheat_outcome(cheat: Cheat, outcome: Outcome, text: String) {
    let mut cheats = CHEATS.lock().unwrap_or_else(|e| e.into_inner());
    cheats.done.retain(|d| d.0.kind() != cheat.kind());
    cheats.done.push((cheat, outcome, text, Instant::now()));
}

/// The menu asks for `cheat` (a click). Refused when the tab is off, when
/// the HLE side said it cannot be made, or when too many wait.
pub(crate) fn request_cheat(cheat: Cheat) {
    let refused = |why: &str| cheat_outcome(cheat, Outcome::Refused, why.to_owned());
    if !cheats_enabled() {
        return refused("Cheats are off (Switches, Overlay, Cheats tab).");
    }
    match cheats().each.as_ref().and_then(|each| each.iter().find(|e| e.0 == cheat.kind()).map(|e| e.1.clone())) {
        Some(Ok(())) => {}
        Some(Err(why)) => return refused(&why),
        None => return refused("Not checked yet: the game's code is compared once it is loaded."),
    }
    let mut queue = CHEAT_QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    // A second click on the same kind replaces the value (another hour).
    if let Some(waiting) = queue.iter_mut().find(|q| q.0.kind() == cheat.kind()) {
        waiting.0 = cheat;
        return;
    }
    if queue.len() >= CHEAT_QUEUE_MAX {
        drop(queue);
        return refused("The game has not taken the last ones yet; try again in a moment.");
    }
    queue.push_back((cheat, Instant::now()));
    CHEAT_PENDING.store(true, Relaxed);
    drop(queue);
    tracing::info!(cheat = cheat.label(), "menu: cheat asked for (made by the game's own functions on its update)");
    cheat_outcome(cheat, Outcome::Waiting, "Asked; waiting for one of the game's threads.".to_owned());
}

/// Whether a cheat waits (one load: the title's threads ask often).
#[inline]
pub fn cheats_pending() -> bool {
    CHEAT_PENDING.load(Relaxed)
}

/// Whether the HLE side wants a call on one of the title's threads: a
/// cheat waits, or god mode is on (two atomic loads: the title's
/// task-queue hook asks on every call).
#[inline]
pub fn cheat_wants_thread() -> bool {
    CHEAT_PENDING.load(Relaxed) || CHEAT_TICKING.load(Relaxed)
}

/// How long the oldest waiting cheat has waited.
pub fn cheat_request_age() -> Option<std::time::Duration> {
    CHEAT_QUEUE.lock().unwrap_or_else(|e| e.into_inner()).front().map(|q| q.1.elapsed())
}

/// The oldest cheat asked for, once.
pub fn take_cheat_request() -> Option<Cheat> {
    let mut queue = CHEAT_QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    let taken = queue.pop_front().map(|q| q.0);
    if queue.is_empty() {
        CHEAT_PENDING.store(false, Relaxed);
    }
    taken
}

/// The cheats that wait, each said refused with `why` (the tab was turned
/// off before the game took them).
pub fn drop_cheat_requests(why: &str) {
    while let Some(cheat) = take_cheat_request() {
        cheat_outcome(cheat, Outcome::Refused, why.to_owned());
    }
}

pub(crate) fn title_settings() -> Option<TitleSettings> {
    TITLE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The title's levels as last read (name, value now; empty before the first
/// read), for the benchmark's quality sweep (`VICTORY_BENCH=builtin:quality`).
pub fn title_levels() -> Vec<(&'static str, u32)> {
    title_settings().map(|t| t.knobs.iter().map(|k| (k.name, k.value)).collect()).unwrap_or_default()
}

/// The menu asks for these levels (name, value) and forces immediate apply on
/// the title's next frame/input callback if the game's settings update is idle.
pub fn request_title_settings(changes: Vec<(&'static str, u32)>) {
    tracing::info!(?changes, "menu: the title's quality levels asked for (force apply enabled)");
    *REQUEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(changes);
    *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    FORCE.store(true, Relaxed);
    PENDING.store(true, Relaxed);
    title_settings_outcome(Outcome::Waiting, "Applying on the game's next frame...".to_owned());
}

/// The menu's "Force apply": the waiting change may be made at the next
/// call of the title's into our layer on any of its threads (its frame
/// wait, its input reading), not only on the thread its settings update
/// last ran on. In the game that update runs while loading only, and that
/// thread never calls into ours afterwards: a change waited for ever.
static FORCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The menu forces the waiting change ([`FORCE`]).
pub(crate) fn force_title_settings() {
    if PENDING.load(Relaxed) {
        tracing::info!("menu: the waiting change of the title's quality levels is forced (made at the title's next call into ours, on its frame or input thread)");
        FORCE.store(true, Relaxed);
        title_settings_outcome(Outcome::Waiting, "Forced; making it at the game's next frame.".to_owned());
    }
}

/// Whether the waiting change is forced ([`FORCE`]).
pub fn title_settings_forced() -> bool {
    FORCE.load(Relaxed)
}

/// Whether a change waits (one load: the title's settings update asks
/// every frame).
#[inline]
pub fn title_settings_pending() -> bool {
    PENDING.load(Relaxed)
}

/// Callback notified when the live Vignette or Depth of Field switches change
/// in the menu (`(vignette_on, dof_on)`).
static POSTFX_CB: std::sync::OnceLock<fn(bool, bool)> = std::sync::OnceLock::new();

/// Registers the PostFX live toggle callback and returns the initial
/// `(vignette, dof)` states from `VICTORY_VIGNETTE` / `VICTORY_DOF` or
/// `overlay.txt`.
pub fn set_postfx_callback(cb: fn(bool, bool)) -> (bool, bool) {
    let _ = POSTFX_CB.set(cb);
    let state = (crate::live::VIGNETTE.get(), crate::live::DOF.get());
    cb(state.0, state.1);
    state
}

/// Notifies the registered PostFX callback of updated `(vignette, dof)` states.
pub(crate) fn notify_postfx(vignette: bool, dof: bool) {
    if let Some(cb) = POSTFX_CB.get() {
        cb(vignette, dof);
    }
}

/// The change asked for, once.
pub fn take_title_settings_request() -> Option<Vec<(&'static str, u32)>> {
    if !PENDING.swap(false, Relaxed) {
        return None;
    }
    FORCE.store(false, Relaxed);
    *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    REQUEST.lock().unwrap_or_else(|e| e.into_inner()).take()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The scores the pause menu was seen to show: Lucia at -25 Hardened and
    /// -60 Violent, Jason at -88 Psycho, +90 Professional.
    #[test]
    fn character_profile_scores_name_the_tiers_seen_in_game() {
        assert_eq!(criminal_profile_label(-25.0), "Hardened");
        assert_eq!(criminal_profile_label(-60.0), "Violent");
        assert_eq!(criminal_profile_label(-88.0), "Psycho");
        assert_eq!(criminal_profile_label(90.0), "Professional");
        for (t, &score) in CRIMINAL_PROFILE_SCORES.iter().enumerate() {
            assert_eq!(usize::from(criminal_profile_tier(f32::from(score))), t);
        }
        assert_eq!(relationship_label(0), "Running on Empty");
        assert_eq!(relationship_label(3), "Hot Together");
    }

    #[test]
    fn a_section_is_replaced() {
        publish("test section", vec![("a".into(), "1".into())]);
        publish("test section", vec![("b".into(), "2".into())]);
        let all = sections();
        let found: Vec<_> = all.iter().filter(|s| s.0 == "test section").collect();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].2, vec![("b".to_string(), "2".to_string())]);
    }

    #[test]
    fn a_request_is_taken_once() {
        request_title_settings(vec![("localShadowQuality", 2)]);
        request_title_settings(vec![("localShadowQuality", 3)]);
        assert!(title_settings_pending());
        assert_eq!(take_title_settings_request(), Some(vec![("localShadowQuality", 3)]));
        assert_eq!(take_title_settings_request(), None);
        // (One test: the request is shared.) Forcing needs a waiting
        // change, and taking it ends the force.
        force_title_settings();
        assert!(!title_settings_forced());
        request_title_settings(vec![("hairQuality", 1)]);
        force_title_settings();
        assert!(title_settings_forced());
        assert_eq!(take_title_settings_request(), Some(vec![("hairQuality", 1)]));
        assert!(!title_settings_forced());
    }

    use super::last_cheat_outcome as last_outcome;

    /// (One test: the queue is shared.) A click is refused while the tab is
    /// off, before the HLE side checked the game's code, and for a cheat it
    /// said cannot be made; otherwise it waits once (a second click on the
    /// same is not stacked) and is taken once, oldest first; at most
    /// `CHEAT_QUEUE_MAX` wait; turning the tab off refuses what waits.
    #[test]
    fn a_cheat_is_asked_for_once_and_only_when_it_can_be() {
        for (i, c) in Cheat::ALL.iter().enumerate() {
            assert_eq!(c.kind(), *c);
            assert_eq!(c.kind_index(), i);
        }
        assert_eq!(Cheat::SetHour(7).kind(), Cheat::SetHour(0));
        assert_eq!(Cheat::SpawnVehicle { hash: 0x1234, warp_in: true }.kind(), Cheat::SpawnVehicle { hash: 0, warp_in: false });
        assert_eq!(Cheat::GodMode(true).kind(), Cheat::GodMode(false));
        assert_eq!(Cheat::SetWeather { index: 3, lock: true }.kind(), Cheat::SetWeather { index: 0, lock: false });
        assert_eq!(Cheat::EquipClothing { hash: 42, is_outfit: true }.kind(), Cheat::EquipClothing { hash: 0, is_outfit: false });

        crate::live::CHEATS.store(false);
        request_cheat(Cheat::Heal);
        assert!(!cheats_pending());
        assert_eq!(last_outcome(Cheat::Heal).unwrap().0, Outcome::Refused);

        crate::live::CHEATS.store(true);
        request_cheat(Cheat::Heal);
        assert!(!cheats_pending());
        assert!(last_outcome(Cheat::Heal).unwrap().1.starts_with("Not checked yet"));

        let mut each: Vec<_> = Cheat::ALL.iter().map(|c| (*c, Ok(()))).collect();
        each[Cheat::NextWeather.kind_index()].1 = Err("Not available: another build.".to_owned());
        publish_cheats(each);
        request_cheat(Cheat::NextWeather);
        assert!(!cheats_pending());
        assert_eq!(last_outcome(Cheat::NextWeather), Some((Outcome::Refused, "Not available: another build.".to_owned())));

        request_cheat(Cheat::ClearWanted);
        request_cheat(Cheat::Heal);
        request_cheat(Cheat::ClearWanted);
        assert!(cheats_pending());
        assert!(cheat_request_age().is_some());
        assert_eq!(last_outcome(Cheat::Heal).unwrap().0, Outcome::Waiting);
        assert_eq!(take_cheat_request(), Some(Cheat::ClearWanted));
        assert!(cheats_pending());
        assert_eq!(take_cheat_request(), Some(Cheat::Heal));
        assert!(!cheats_pending());
        assert_eq!(take_cheat_request(), None);

        // Another hour before the game took the first: the later one.
        request_cheat(Cheat::SetHour(8));
        request_cheat(Cheat::SetHour(21));
        assert_eq!(last_outcome(Cheat::SetHour(0)).unwrap().0, Outcome::Waiting);
        assert_eq!(take_cheat_request(), Some(Cheat::SetHour(21)));
        assert_eq!(take_cheat_request(), None);

        for c in [
            Cheat::Heal,
            Cheat::ClearWanted,
            Cheat::WantedUp,
            Cheat::WantedDown,
            Cheat::NeverWanted(true),
            Cheat::RepairVehicle,
            Cheat::VehicleGodMode(true),
            Cheat::FlipVehicle,
            Cheat::DeleteVehicle,
        ] {
            request_cheat(c);
        }
        assert_eq!(last_outcome(Cheat::DeleteVehicle).unwrap().0, Outcome::Refused);
        crate::live::CHEATS.store(false);
        drop_cheat_requests("Cheats were turned off.");
        assert!(!cheats_pending());
        assert_eq!(last_outcome(Cheat::WantedDown), Some((Outcome::Refused, "Cheats were turned off.".to_owned())));
    }

    #[test]
    fn bench_spots_round_trip_and_parse_bench_ps1_bookmarks() {
        let spots = vec![
            BenchSpot { name: "Downtown \"Heavy\"".into(), x: -2139.25, y: -5542.18, z: 5.08, heading: Some(8.8) },
            BenchSpot { name: "Beach".into(), x: 1024.5, y: -320.0, z: 12.25, heading: None },
        ];
        let text = format_bench_spots(&spots);
        let parsed = parse_bench_spots(&text);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "Downtown 'Heavy'");
        assert!((parsed[0].x - -2139.25).abs() < 0.01);
        assert!((parsed[0].y - -5542.18).abs() < 0.01);
        assert!((parsed[0].z - 5.08).abs() < 0.01);
        assert_eq!(parsed[0].heading, Some(8.8));
        assert_eq!(parsed[1].name, "Beach");
        assert_eq!(parsed[1].heading, None);

        // Format written by `bench.rs::format_bookmark_toml` / `scripts/bench.ps1`
        // plus comments and unrelated tables that must be skipped cleanly.
        let bookmark_file = "\
# saved by F9
[meta]
note = \"ignored\"

[[spot]]
name = \"spot_1\" # inline comment
x = -2139.20
y = -5542.18
z = 5.08
heading = 8.8

[[spot]]
# missing z -> skipped
name = \"incomplete\"
x = 1.0
y = 2.0

[[spot]]
x = 10.0
y = 20.0
z = 30.0
";
        let from_file = parse_bench_spots(bookmark_file);
        assert_eq!(from_file.len(), 2);
        assert_eq!(from_file[0], BenchSpot { name: "spot_1".into(), x: -2139.20, y: -5542.18, z: 5.08, heading: Some(8.8) });
        assert_eq!(from_file[1], BenchSpot { name: "spot 2".into(), x: 10.0, y: 20.0, z: 30.0, heading: None });
    }
}
