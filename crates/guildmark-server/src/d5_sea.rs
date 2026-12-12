//! Authoritative Slice D5 server runtime (`guildmark-server`) for:
//! - Constructible & sailable ships with 20 Hz wind aerodynamics, shallow-water damping,
//!   collision hull damage, and lockstep multi-player Co-Op crew position synchronization
//! - Deterministic Tier 3 Outer Sea archipelagos, island discovery & sea hunt encounters
//! - Draught horse & hitched cart/wagon stamina and hauling simulation
//! - Campfire cooking backed by `data/guildmark/cook_roles/` and `Meals.kt` buff rules
//! - World Seasons calendar progression, festivals, snow, and `SeasonCrops.kt` growth pacing
//! - Deep Abyss stratified delves, Wardens, Forward Operating Bases, and Aether Rift Storms
//! - Forward-only idempotent SQLite schema `MIGRATION_V0006_SQL` + load/save helpers

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use guildmark_protocol::d5_sea::{
    AbyssLayer, AbyssProgressSnapshot, ActiveMealBuff, AetherStrainTier, CookRole, CookStation,
    CrewSeat, DEFAULT_SEASON_LENGTH_DAYS, DishKind, DishTier, DraughtVehicleKind,
    DraughtVehicleState, IslandClimate, IslandDescriptor, IslandForm, IslandKind, IslandRock,
    MealFamily, OUTER_SEA_MIN_RADIUS, SeaEncounterKind, SeaS2C, SeasonPhase, SeasonStateSnapshot,
    ShipClass, ShipCrewMember, ShipHelmInput, ShipKinematics, TICKS_PER_DAY, WorldSeason,
    sail_target_speed, ship_forward_xz, ship_local_to_world, ship_right_xz, wind_from_deg,
    wind_strength, wrap_degrees,
};
use guildmark_world::warped_radius;
use rusqlite::{Connection, OptionalExtension, params};

/// Canonical migration name registered in `chronicle.sqlite::schema_migrations`.
pub const MIGRATION_V0006_NAME: &str = "V0006__slice_d5";

/// Forward-only idempotent SQLite DDL for Slice D5 (`V0006__slice_d5`).
pub const MIGRATION_V0006_SQL: &str = r"
CREATE TABLE IF NOT EXISTS ships (
    ship_id        INTEGER PRIMARY KEY,
    ship_class     TEXT NOT NULL,
    name           TEXT NOT NULL,
    owner_uuid     TEXT NOT NULL,
    x              REAL NOT NULL,
    y              REAL NOT NULL,
    z              REAL NOT NULL,
    yaw_deg        REAL NOT NULL,
    sail_order     REAL NOT NULL DEFAULT 0.0,
    sail_trim      REAL NOT NULL DEFAULT 0.0,
    hull           REAL NOT NULL,
    max_hull       REAL NOT NULL,
    anchored       INTEGER NOT NULL DEFAULT 0,
    docked         INTEGER NOT NULL DEFAULT 0,
    has_figurehead INTEGER NOT NULL DEFAULT 0,
    updated_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS ship_crew (
    ship_id     INTEGER NOT NULL,
    player_uuid TEXT NOT NULL,
    username    TEXT NOT NULL,
    seat        TEXT NOT NULL,
    seat_slot   INTEGER NOT NULL DEFAULT 0,
    boarded_at  INTEGER NOT NULL,
    PRIMARY KEY (ship_id, player_uuid),
    FOREIGN KEY (ship_id) REFERENCES ships(ship_id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS charted_islands (
    island_id     INTEGER PRIMARY KEY,
    name          TEXT NOT NULL,
    kind          TEXT NOT NULL,
    climate       TEXT NOT NULL,
    form          TEXT NOT NULL,
    rock          TEXT NOT NULL,
    center_x      INTEGER NOT NULL,
    center_z      INTEGER NOT NULL,
    sea_level     INTEGER NOT NULL,
    radius        INTEGER NOT NULL,
    loot_tier     INTEGER NOT NULL,
    discovered_by TEXT NOT NULL,
    discovered_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS draught_vehicles (
    vehicle_id     INTEGER PRIMARY KEY,
    kind           TEXT NOT NULL,
    owner_uuid     TEXT NOT NULL,
    x              REAL NOT NULL,
    y              REAL NOT NULL,
    z              REAL NOT NULL,
    yaw_deg        REAL NOT NULL,
    stamina        REAL NOT NULL,
    max_stamina    REAL NOT NULL,
    hitched_to_id  INTEGER,
    driver_uuid    TEXT,
    cargo_weight   INTEGER NOT NULL DEFAULT 0,
    cargo_capacity INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS active_meal_buffs (
    player_uuid         TEXT PRIMARY KEY,
    family              TEXT NOT NULL,
    dish_kind           TEXT NOT NULL,
    tier                INTEGER NOT NULL,
    strong              INTEGER NOT NULL DEFAULT 0,
    stale               INTEGER NOT NULL DEFAULT 0,
    remaining_ticks     INTEGER NOT NULL,
    total_ticks         INTEGER NOT NULL,
    max_health_bonus    REAL NOT NULL DEFAULT 0.0,
    stamina_regen_bonus REAL NOT NULL DEFAULT 0.0,
    poise_bonus         REAL NOT NULL DEFAULT 0.0,
    max_stamina_bonus   REAL NOT NULL DEFAULT 0.0,
    hunger_save_share   REAL NOT NULL DEFAULT 0.0,
    updated_at          INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS world_season (
    singleton_id       INTEGER PRIMARY KEY CHECK (singleton_id = 1),
    calendar_day       INTEGER NOT NULL DEFAULT 0,
    day_offset         INTEGER NOT NULL DEFAULT 0,
    season_length_days INTEGER NOT NULL DEFAULT 9,
    world_ticks        INTEGER NOT NULL DEFAULT 0,
    updated_at         INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS abyss_progress (
    singleton_id     INTEGER PRIMARY KEY CHECK (singleton_id = 1),
    unlocked_layer   INTEGER NOT NULL DEFAULT 1,
    active_fob_mask  INTEGER NOT NULL DEFAULT 0,
    stored_deep_iron INTEGER NOT NULL DEFAULT 0,
    stored_voidstone INTEGER NOT NULL DEFAULT 0,
    corruption_depth REAL NOT NULL DEFAULT 0.0,
    aether_strain    REAL NOT NULL DEFAULT 0.0,
    ward_containment INTEGER NOT NULL DEFAULT 0,
    last_storm_day   INTEGER NOT NULL DEFAULT -1,
    updated_at       INTEGER NOT NULL
);
";

// ── Oracle Ship Physics Constants (`Cog.kt`) ─────────────────────────────────────────────────────

const SAIL_ORDER_RATE: f32 = 0.02;
const SAIL_LET_DOWN: f32 = 0.03;
const SAIL_HAUL_UP: f32 = 0.022;
const RUDDER_TURN_RATE: f32 = 0.06;
const RUDDER_CENTRE_RATE: f32 = 0.08;
const TURN_SLOW_DEG: f32 = 0.4;
const TURN_FAST_DEG: f32 = 1.6;
const SHIP_ACCEL: f64 = 0.012;
const SHIP_DECEL: f64 = 0.02;
const PUSH_OFF_SPEED: f64 = 0.05;
const SHIP_LEEWAY: f64 = 0.012;
const CRASH_SPEED_THRESHOLD: f64 = 0.15;
const REPAIR_PER_PLANK: f32 = 12.0;

/// Outer Sea archipelago macro-cell stride in blocks (24 chunks).
const ISLAND_CELL_BLOCKS: i32 = 384;

/// Recognition total-variation distance threshold (`Recognise.kt::RECOGNISED_TV`).
const COOK_RECOGNISED_TV: f64 = 0.30;

/// Mix span distance at which mix quality hits zero (`Quality.kt::MIX_SPAN`).
const COOK_MIX_SPAN: f64 = 0.40;

/// Slowest crop growth pace floor in Winter (`SeasonCrops.kt::SLOWEST`).
const CROP_SLOWEST_PACE: f32 = 0.35;

/// Aether strain decay cadence (`AetherSim.kt::DECAY_EVERY`, every 5 seconds).
const AETHER_DECAY_EVERY_TICKS: u64 = 100;

/// Errors returned by authoritative Slice D5 operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SeaEngineError {
    ShipNotFound(u64),
    ShipFull(u64),
    SeatOccupied(CrewSeat),
    NotHelmsman,
    NotBoarded,
    AlreadyBoarded(u64),
    NotOwner,
    VehicleNotFound(u64),
    InvalidAbyssLayer(u8),
    AbyssLayerLocked { requested: u8, unlocked: u8 },
    InsufficientMarks { needed: i64, available: i64 },
    NoValidIngredients,
}

impl std::fmt::Display for SeaEngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ShipNotFound(id) => write!(f, "ship {id} does not exist"),
            Self::ShipFull(id) => write!(f, "ship {id} has no free crew stations"),
            Self::SeatOccupied(seat) => write!(f, "crew station {} is occupied", seat.display_name()),
            Self::NotHelmsman => write!(f, "player is not stationed at the ship's helm"),
            Self::NotBoarded => write!(f, "player is not aboard that ship"),
            Self::AlreadyBoarded(id) => write!(f, "player is already aboard ship {id}"),
            Self::NotOwner => write!(f, "only the vessel owner may pack this ship"),
            Self::VehicleNotFound(id) => write!(f, "draught vehicle {id} does not exist"),
            Self::InvalidAbyssLayer(l) => write!(f, "invalid Abyss layer {l} (expected 1..=5)"),
            Self::AbyssLayerLocked {
                requested,
                unlocked,
            } => write!(
                f,
                "Abyss layer {requested} is locked (highest unlocked: {unlocked})"
            ),
            Self::InsufficientMarks { needed, available } => {
                write!(f, "need {needed} Guild Marks (have {available})")
            }
            Self::NoValidIngredients => write!(f, "no valid cooking ingredients provided"),
        }
    }
}

impl std::error::Error for SeaEngineError {}

/// Water surface & collision sample returned by the host world during the 20 Hz ship tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterSample {
    /// Water surface Y height (e.g. `63.0`).
    pub surface_y: f64,
    /// Water column depth in blocks below the surface.
    pub depth_blocks: u8,
    /// `true` when the hull footprint collides with solid terrain or dock walls.
    pub blocked: bool,
}

impl Default for WaterSample {
    fn default() -> Self {
        Self {
            surface_y: 63.0,
            depth_blocks: 16,
            blocked: false,
        }
    }
}

/// Immediate outcome of processing a `SeaC2S::HelmControl` packet.
#[derive(Clone, Debug)]
pub struct HelmControlOutcome {
    pub ship_sync: SeaS2C,
    pub sfx_cue: Option<&'static str>,
}

/// Aggregated outputs produced during one authoritative 20 Hz `SeaAndSeasonEngine::tick_20hz` step.
#[derive(Clone, Debug, Default)]
pub struct SeaTickOutput {
    /// Updated ship kinematics broadcasts (one per active ship).
    pub ship_syncs: Vec<SeaS2C>,
    /// Exact authoritative world positions for every boarded Co-Op player (`uuid -> [x, y, z]`).
    pub crew_positions: HashMap<String, [f64; 3]>,
    /// Newly discovered Tier 3 Outer Sea islands.
    pub discovered_islands: Vec<SeaS2C>,
    /// Sea monster / squall encounter alerts.
    pub sea_alerts: Vec<SeaS2C>,
    /// Wrecked ship removals.
    pub removed_ships: Vec<SeaS2C>,
    /// Updated draught vehicle sync packets.
    pub vehicle_syncs: Vec<SeaS2C>,
    /// Players whose meal buff expired or whose Winter Chill changed (`uuid -> MealBuffSync`).
    pub meal_updates: Vec<(String, SeaS2C)>,
    /// Broadcast whenever a new calendar day or season begins.
    pub season_update: Option<SeaS2C>,
    /// Broadcast whenever Abyss FOBs hoist ore, Aether strain shifts tier, or a Rift Storm erupts.
    pub abyss_update: Option<SeaS2C>,
    /// Verified `sounds.json` sound cues triggered during this tick.
    pub sfx_cues: Vec<&'static str>,
}

// ── Cook Roles Table (`data/guildmark/cook_roles/*.json`) ────────────────────────────────────────

/// One parsed ingredient entry from `data/guildmark/cook_roles/*.json`.
#[derive(Clone, Debug, PartialEq)]
pub struct CookFoodDef {
    pub name: String,
    pub items: Vec<String>,
    /// Normalized 7-role vector in `CookRole::ALL` order summing to `1.0`.
    pub roles: [f64; 7],
    pub returns: Option<String>,
}

/// Loaded cooking ingredient role table (`Roles.kt` & `CookRolesLoader.kt`).
#[derive(Clone, Debug)]
pub struct CookRoleTable {
    foods: Vec<CookFoodDef>,
    by_name: HashMap<String, usize>,
    by_item: HashMap<String, usize>,
    loaded_files: usize,
}

impl Default for CookRoleTable {
    fn default() -> Self {
        Self::with_builtin_defaults()
    }
}

impl CookRoleTable {
    /// Builds the fallback table matching all 21 canonical foods in `data/guildmark/cook_roles/base.json`.
    #[allow(clippy::too_many_lines)]
    #[must_use]
    pub fn with_builtin_defaults() -> Self {
        type DefaultFoodRow = (&'static str, &'static [&'static str], &'static [(CookRole, f64)], Option<&'static str>);
        let mut table = Self {
            foods: Vec::with_capacity(24),
            by_name: HashMap::new(),
            by_item: HashMap::new(),
            loaded_files: 0,
        };
        let defaults: [DefaultFoodRow; 21] = [
            ("wheat", &["minecraft:wheat"], &[(CookRole::Body, 1.0)], None),
            ("bread", &["minecraft:bread"], &[(CookRole::Body, 1.0)], None),
            (
                "potato",
                &["minecraft:potato", "minecraft:baked_potato"],
                &[(CookRole::Body, 0.8), (CookRole::Green, 0.2)],
                None,
            ),
            (
                "carrot",
                &["minecraft:carrot"],
                &[(CookRole::Green, 0.6), (CookRole::Sweet, 0.4)],
                None,
            ),
            (
                "beetroot",
                &["minecraft:beetroot"],
                &[
                    (CookRole::Green, 0.5),
                    (CookRole::Sweet, 0.3),
                    (CookRole::Savour, 0.2),
                ],
                None,
            ),
            (
                "apple",
                &["minecraft:apple"],
                &[(CookRole::Sweet, 0.8), (CookRole::Green, 0.2)],
                None,
            ),
            (
                "berries",
                &["minecraft:sweet_berries"],
                &[(CookRole::Sweet, 0.9), (CookRole::Savour, 0.1)],
                None,
            ),
            (
                "honey",
                &["minecraft:honey_bottle"],
                &[(CookRole::Sweet, 1.0)],
                Some("minecraft:glass_bottle"),
            ),
            ("sugar", &["minecraft:sugar"], &[(CookRole::Sweet, 1.0)], None),
            (
                "beef",
                &["minecraft:beef", "minecraft:cooked_beef"],
                &[(CookRole::Meat, 1.0)],
                None,
            ),
            (
                "pork",
                &["minecraft:porkchop", "minecraft:cooked_porkchop"],
                &[(CookRole::Meat, 0.8), (CookRole::Rich, 0.2)],
                None,
            ),
            (
                "mutton",
                &["minecraft:mutton", "minecraft:cooked_mutton"],
                &[(CookRole::Meat, 0.8), (CookRole::Savour, 0.2)],
                None,
            ),
            (
                "chicken",
                &["minecraft:chicken", "minecraft:cooked_chicken"],
                &[(CookRole::Meat, 0.9), (CookRole::Rich, 0.1)],
                None,
            ),
            (
                "cod",
                &["minecraft:cod", "minecraft:cooked_cod"],
                &[(CookRole::Sea, 1.0)],
                None,
            ),
            (
                "salmon",
                &["minecraft:salmon", "minecraft:cooked_salmon"],
                &[(CookRole::Sea, 0.8), (CookRole::Rich, 0.2)],
                None,
            ),
            (
                "kelp",
                &["minecraft:kelp", "minecraft:dried_kelp"],
                &[(CookRole::Sea, 0.5), (CookRole::Savour, 0.5)],
                None,
            ),
            ("egg", &["minecraft:egg"], &[(CookRole::Rich, 1.0)], None),
            (
                "milk",
                &["minecraft:milk_bucket"],
                &[(CookRole::Rich, 1.0)],
                Some("minecraft:bucket"),
            ),
            (
                "mushroom",
                &["minecraft:brown_mushroom", "minecraft:red_mushroom"],
                &[(CookRole::Savour, 0.7), (CookRole::Green, 0.3)],
                None,
            ),
            (
                "bone",
                &["minecraft:bone"],
                &[(CookRole::Savour, 0.6), (CookRole::Meat, 0.4)],
                None,
            ),
            (
                "herb",
                &["guildmark:herb_sprig"],
                &[(CookRole::Savour, 1.0)],
                None,
            ),
        ];
        for (name, items, roles_slice, ret) in defaults {
            let mut roles = [0.0f64; 7];
            for &(role, weight) in roles_slice {
                roles[role as usize] = weight;
            }
            table.insert(CookFoodDef {
                name: name.to_owned(),
                items: items.iter().map(|&s| s.to_owned()).collect(),
                roles: normalize_roles(roles),
                returns: ret.map(ToOwned::to_owned),
            });
        }
        table
    }

    /// Loads `*.json` cook-role definitions from `dir` (typically
    /// `<resources>/data/guildmark/cook_roles/`), falling back to built-in defaults if empty/missing.
    #[must_use]
    pub fn load_from_dir(dir: &Path) -> Self {
        let Ok(entries) = fs::read_dir(dir) else {
            return Self::with_builtin_defaults();
        };
        let mut table = Self {
            foods: Vec::new(),
            by_name: HashMap::new(),
            by_item: HashMap::new(),
            loaded_files: 0,
        };
        let mut paths: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
            .collect();
        paths.sort();

        for path in paths {
            if let Ok(src) = fs::read_to_string(&path) {
                let parsed = parse_cook_roles_json(&src);
                if !parsed.is_empty() {
                    table.loaded_files += 1;
                    for food in parsed {
                        table.insert(food);
                    }
                }
            }
        }
        if table.foods.is_empty() {
            Self::with_builtin_defaults()
        } else {
            table
        }
    }

    fn insert(&mut self, food: CookFoodDef) {
        let idx = if let Some(&existing) = self.by_name.get(&food.name) {
            self.foods[existing] = food;
            existing
        } else {
            let idx = self.foods.len();
            self.by_name.insert(food.name.clone(), idx);
            self.foods.push(food);
            idx
        };
        let items = self.foods[idx].items.clone();
        for item in items {
            self.by_item.insert(item, idx);
        }
    }

    /// Number of loaded food definitions.
    #[must_use]
    pub fn food_count(&self) -> usize {
        self.foods.len()
    }

    /// Number of JSON files loaded from disk (`0` when using built-in defaults).
    #[must_use]
    pub const fn loaded_files(&self) -> usize {
        self.loaded_files
    }

    /// Looks up a food definition by either canonical food name (`"beef"`) or item key (`"minecraft:beef"`).
    #[must_use]
    pub fn lookup(&self, key: &str) -> Option<&CookFoodDef> {
        let idx = self
            .by_item
            .get(key)
            .or_else(|| self.by_name.get(key))
            .copied()?;
        self.foods.get(idx)
    }

    /// Computes the combined 7-role share vector and valid item count for a pot of ingredients.
    #[must_use]
    pub fn mix_share(&self, ingredients: &[(String, u8)]) -> ([f64; 7], u32) {
        let mut accum = [0.0f64; 7];
        let mut total = 0u32;
        for (key, qty) in ingredients {
            if *qty == 0 {
                continue;
            }
            if let Some(food) = self.lookup(key) {
                let q = f64::from(*qty);
                total = total.saturating_add(u32::from(*qty));
                for (slot, &w) in accum.iter_mut().zip(food.roles.iter()) {
                    *slot += w * q;
                }
            }
        }
        if total == 0 {
            ([0.0; 7], 0)
        } else {
            (normalize_roles(accum), total)
        }
    }

    /// Computes the standard 7-role share vector for one canonical [`DishKind`].
    #[must_use]
    pub fn standard_share(&self, kind: DishKind) -> ([f64; 7], u32) {
        let mut accum = [0.0f64; 7];
        let mut total = 0u32;
        for &(name, qty) in kind.standard_bill() {
            if let Some(food) = self.lookup(name) {
                let q = f64::from(qty);
                total = total.saturating_add(u32::from(qty));
                for (slot, &w) in accum.iter_mut().zip(food.roles.iter()) {
                    *slot += w * q;
                }
            }
        }
        if total == 0 {
            ([0.0; 7], 0)
        } else {
            (normalize_roles(accum), total)
        }
    }
}

fn normalize_roles(mut roles: [f64; 7]) -> [f64; 7] {
    let sum: f64 = roles.iter().copied().filter(|v| *v > 0.0).sum();
    if sum > 1e-9 {
        for r in &mut roles {
            *r = (*r).max(0.0) / sum;
        }
    }
    roles
}

fn total_variation_distance(a: &[f64; 7], b: &[f64; 7]) -> f64 {
    let sum: f64 = a
        .iter()
        .zip(b.iter())
        .map(|(&x, &y)| (x - y).abs())
        .sum();
    0.5 * sum
}

/// Zero-dependency parser for `data/guildmark/cook_roles/*.json` (`{"foods": [...]}`).
fn parse_cook_roles_json(src: &str) -> Vec<CookFoodDef> {
    let mut out = Vec::new();
    let Some(foods_idx) = src.find("\"foods\"") else {
        return out;
    };
    let rest = &src[foods_idx..];
    let Some(arr_start) = rest.find('[') else {
        return out;
    };
    let bytes = &rest.as_bytes()[arr_start + 1..];
    let mut i = 0;
    let mut depth = 0i32;
    let mut obj_start = None;
    let mut in_str = false;
    let mut escape = false;

    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => {
                if depth == 0 {
                    obj_start = Some(i);
                }
                depth += 1;
            }
            b'}' => {
                depth -= 1;
                if depth == 0
                    && let Some(start) = obj_start.take()
                    && let Ok(obj_str) = std::str::from_utf8(&bytes[start..=i])
                    && let Some(def) = parse_cook_food_object(obj_str)
                {
                    out.push(def);
                }
            }
            b']' if depth == 0 => break,
            _ => {}
        }
        i += 1;
    }
    out
}

fn parse_cook_food_object(obj: &str) -> Option<CookFoodDef> {
    let name = extract_json_string_field(obj, "name")?;
    let items = extract_json_string_array_field(obj, "items");
    let returns = extract_json_string_field(obj, "returns");
    let mut roles = [0.0f64; 7];
    if let Some(roles_pos) = obj.find("\"roles\"") {
        let tail = &obj[roles_pos..];
        if let Some(open) = tail.find('{')
            && let Some(close) = tail[open..].find('}')
        {
            let body = &tail[open + 1..open + close];
            for pair in body.split(',') {
                let Some((k_raw, v_raw)) = pair.split_once(':') else {
                    continue;
                };
                let key = k_raw.trim().trim_matches('"');
                if let Some(role) = CookRole::parse(key)
                    && let Ok(weight) = v_raw.trim().parse::<f64>()
                {
                    roles[role as usize] = weight.max(0.0);
                }
            }
        }
    }
    Some(CookFoodDef {
        name,
        items,
        roles: normalize_roles(roles),
        returns,
    })
}

fn extract_json_string_field(obj: &str, field: &str) -> Option<String> {
    let needle = format!("\"{field}\"");
    let pos = obj.find(&needle)?;
    let tail = &obj[pos + needle.len()..];
    let colon = tail.find(':')?;
    let after_colon = tail[colon + 1..].trim_start();
    let stripped = after_colon.strip_prefix('"')?;
    let end = stripped.find('"')?;
    Some(stripped[..end].to_owned())
}

fn extract_json_string_array_field(obj: &str, field: &str) -> Vec<String> {
    let needle = format!("\"{field}\"");
    let Some(pos) = obj.find(&needle) else {
        return Vec::new();
    };
    let tail = &obj[pos + needle.len()..];
    let Some(open) = tail.find('[') else {
        return Vec::new();
    };
    let Some(close) = tail[open..].find(']') else {
        return Vec::new();
    };
    let body = &tail[open + 1..open + close];
    body.split(',')
        .filter_map(|part| {
            let trimmed = part.trim();
            trimmed
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .map(ToOwned::to_owned)
        })
        .collect()
}

// ── Internal Authoritative Substates ─────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
struct AuthoritativeShip {
    ship_id: u64,
    ship_class: ShipClass,
    name: String,
    owner_uuid: String,
    pos: [f64; 3],
    yaw_deg: f32,
    yaw_rate_deg: f32,
    vel: [f32; 3],
    speed_bpt: f64,
    sail_order: f32,
    sail_trim: f32,
    helm_input: i8,
    rudder: f32,
    hull: f32,
    max_hull: f32,
    anchored: bool,
    docked: bool,
    held_ticks: u16,
    becalm_ticks: u16,
    becalmed_factor: f32,
    has_figurehead: bool,
    bump_cooldown: u8,
    deep_sea_ticks: u32,
    last_maelgrasp_day: i64,
    crew: Vec<ShipCrewMember>,
}

impl AuthoritativeShip {
    fn sync_crew_positions(&mut self) {
        let pos = self.pos;
        let yaw = self.yaw_deg;
        let class = self.ship_class;
        for m in &mut self.crew {
            let local = m.seat.local_offset(m.seat_slot, class);
            m.world_pos = ship_local_to_world(pos, yaw, local);
        }
    }

    fn to_kinematics(&self, tick: u64, wind_heading_deg: f32, wind_speed: f32) -> ShipKinematics {
        ShipKinematics {
            ship_id: self.ship_id,
            ship_class: self.ship_class,
            name: self.name.clone(),
            owner_uuid: self.owner_uuid.clone(),
            tick,
            pos: self.pos,
            yaw_deg: self.yaw_deg,
            yaw_rate_deg: self.yaw_rate_deg,
            vel: self.vel,
            speed_bpt: self.speed_bpt as f32,
            sail_order: self.sail_order,
            sail_trim: self.sail_trim,
            rudder: self.rudder,
            wind_heading_deg,
            wind_speed,
            hull: self.hull,
            max_hull: self.max_hull,
            anchored: self.anchored,
            docked: self.docked,
            held_by_monster: self.held_ticks > 0,
            has_figurehead: self.has_figurehead,
            crew: self.crew.clone(),
        }
    }

    fn helmsman_uuid(&self) -> Option<&str> {
        self.crew
            .iter()
            .find(|m| m.seat == CrewSeat::Helm)
            .map(|m| m.player_uuid.as_str())
    }

    fn seat_available(&self, seat: CrewSeat) -> Option<u8> {
        let max_crew = usize::from(self.ship_class.spec().max_crew);
        if self.crew.len() >= max_crew {
            return None;
        }
        match seat {
            CrewSeat::Helm | CrewSeat::Lookout | CrewSeat::Cargo => {
                if self.crew.iter().any(|m| m.seat == seat) {
                    None
                } else {
                    Some(0)
                }
            }
            CrewSeat::Crew => {
                for slot in 0..self.ship_class.spec().max_crew {
                    if !self
                        .crew
                        .iter()
                        .any(|m| m.seat == CrewSeat::Crew && m.seat_slot == slot)
                    {
                        return Some(slot);
                    }
                }
                None
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct SeasonClockState {
    calendar_day: u64,
    day_offset: i64,
    season_length_days: u16,
}

impl SeasonClockState {
    fn effective_day(&self) -> u64 {
        let sum = self.calendar_day as i64 + self.day_offset;
        sum.max(0) as u64
    }

    fn snapshot(&self) -> SeasonStateSnapshot {
        SeasonStateSnapshot::from_calendar(self.effective_day(), self.season_length_days)
    }
}

#[derive(Clone, Debug)]
struct AbyssServerState {
    unlocked_layer: u8,
    active_fob_mask: u8,
    stored_deep_iron: u32,
    stored_voidstone: u32,
    corruption_depth: f32,
    aether_strain: f32,
    ward_pylons: HashMap<(i32, i32, i32), u16>,
    last_storm_day: i64,
    rift_storm_ticks: u16,
    player_layers: HashMap<String, u8>,
    warden_layer: Option<u8>,
    warden_hp_frac: f32,
}

impl Default for AbyssServerState {
    fn default() -> Self {
        Self {
            unlocked_layer: 1,
            active_fob_mask: 0,
            stored_deep_iron: 0,
            stored_voidstone: 0,
            corruption_depth: 0.0,
            aether_strain: 0.0,
            ward_pylons: HashMap::new(),
            last_storm_day: -1,
            rift_storm_ticks: 0,
            player_layers: HashMap::new(),
            warden_layer: None,
            warden_hp_frac: 0.0,
        }
    }
}

impl AbyssServerState {
    fn total_ward_containment(&self) -> u16 {
        self.ward_pylons
            .values()
            .copied()
            .fold(0u16, u16::saturating_add)
    }

    fn snapshot_for(&self, player_uuid: Option<&str>) -> AbyssProgressSnapshot {
        let current_layer = player_uuid
            .and_then(|u| self.player_layers.get(u).copied())
            .unwrap_or(0);
        AbyssProgressSnapshot {
            unlocked_layer: self.unlocked_layer,
            current_layer,
            corruption_depth: self.corruption_depth,
            aether_strain: self.aether_strain,
            aether_tier: AetherStrainTier::from_strain(self.aether_strain),
            ward_containment: self.total_ward_containment(),
            active_fob_mask: self.active_fob_mask,
            stored_deep_iron: self.stored_deep_iron,
            stored_voidstone: self.stored_voidstone,
            rift_storm_active: self.rift_storm_ticks > 0,
            warden_active: self.warden_layer.is_some(),
            warden_hp_frac: self.warden_hp_frac,
        }
    }
}

// ── Main Authoritative Engine ────────────────────────────────────────────────────────────────────

/// Authoritative Slice D5 coordinator owned by `GuildmarkServer`.
pub struct SeaAndSeasonEngine {
    world_seed: i64,
    world_ticks: u64,
    rain_level: f32,
    thunder_level: f32,
    ships: BTreeMap<u64, AuthoritativeShip>,
    player_ship: HashMap<String, u64>,
    next_ship_id: u64,
    charted_islands: BTreeMap<u64, IslandDescriptor>,
    draught_vehicles: BTreeMap<u64, DraughtVehicleState>,
    next_vehicle_id: u64,
    cook_roles: CookRoleTable,
    meal_buffs: HashMap<String, ActiveMealBuff>,
    winter_chilled: HashSet<String>,
    season: SeasonClockState,
    abyss: AbyssServerState,
}

impl SeaAndSeasonEngine {
    /// Creates a new engine initialized for `world_seed`, optionally loading real
    /// `data/guildmark/cook_roles/` definitions from `cook_roles_dir`.
    #[must_use]
    pub fn new(world_seed: i64, cook_roles_dir: Option<&Path>) -> Self {
        let cook_roles = cook_roles_dir.map_or_else(
            CookRoleTable::with_builtin_defaults,
            CookRoleTable::load_from_dir,
        );
        Self {
            world_seed,
            world_ticks: 0,
            rain_level: 0.0,
            thunder_level: 0.0,
            ships: BTreeMap::new(),
            player_ship: HashMap::new(),
            next_ship_id: 1,
            charted_islands: BTreeMap::new(),
            draught_vehicles: BTreeMap::new(),
            next_vehicle_id: 1,
            cook_roles,
            meal_buffs: HashMap::new(),
            winter_chilled: HashSet::new(),
            season: SeasonClockState {
                calendar_day: 0,
                day_offset: 0,
                season_length_days: DEFAULT_SEASON_LENGTH_DAYS,
            },
            abyss: AbyssServerState::default(),
        }
    }

    /// Executes `MIGRATION_V0006_SQL` idempotently on `conn`.
    pub fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
        conn.execute_batch(MIGRATION_V0006_SQL)
    }

    /// Returns the loaded cooking ingredient role table.
    #[must_use]
    pub const fn cook_roles(&self) -> &CookRoleTable {
        &self.cook_roles
    }

    /// Current authoritative world tick (`20 Hz`).
    #[must_use]
    pub const fn world_ticks(&self) -> u64 {
        self.world_ticks
    }

    /// Updates Overworld weather intensity (`0.0..=1.0`), stiffening wind & sea encounters.
    pub fn set_weather(&mut self, rain_level: f32, thunder_level: f32) {
        self.rain_level = rain_level.clamp(0.0, 1.0);
        self.thunder_level = thunder_level.clamp(0.0, 1.0);
    }

    /// Current deterministic wind heading & strength (`Wind.kt`).
    #[must_use]
    pub fn current_wind(&self) -> (f32, f32) {
        let t = self.world_ticks as f64;
        (
            wind_from_deg(t),
            wind_strength(t, self.rain_level, self.thunder_level),
        )
    }

    // ── Ships & Multi-Player Co-Op Boarding ──────────────────────────────────────────────────────

    /// Launches a newly constructed ship into water, returning `(ship_id, ShipSync, sfx_cue)`.
    pub fn construct_ship(
        &mut self,
        owner_uuid: &str,
        ship_class: ShipClass,
        name: &str,
        dock_pos: [f64; 3],
        yaw_deg: f32,
    ) -> (u64, SeaS2C, &'static str) {
        let ship_id = self.next_ship_id;
        self.next_ship_id = self.next_ship_id.saturating_add(1);
        let spec = ship_class.spec();
        let display = if name.trim().is_empty() {
            spec.display_name.to_owned()
        } else {
            name.trim().to_owned()
        };
        let ship = AuthoritativeShip {
            ship_id,
            ship_class,
            name: display,
            owner_uuid: owner_uuid.to_owned(),
            pos: dock_pos,
            yaw_deg: wrap_degrees(yaw_deg),
            yaw_rate_deg: 0.0,
            vel: [0.0; 3],
            speed_bpt: 0.0,
            sail_order: 0.0,
            sail_trim: 0.0,
            helm_input: 0,
            rudder: 0.0,
            hull: spec.max_hull,
            max_hull: spec.max_hull,
            anchored: false,
            docked: false,
            held_ticks: 0,
            becalm_ticks: 0,
            becalmed_factor: 0.0,
            has_figurehead: false,
            bump_cooldown: 0,
            deep_sea_ticks: 0,
            last_maelgrasp_day: -1,
            crew: Vec::new(),
        };
        let (wind_hdg, wind_spd) = self.current_wind();
        let pkt = SeaS2C::ShipSync(ship.to_kinematics(self.world_ticks, wind_hdg, wind_spd));
        self.ships.insert(ship_id, ship);
        (ship_id, pkt, "ship.launch")
    }

    /// Docks a ship at harbour (halting & anchoring it) or packs it back into a ship kit item.
    pub fn dock_or_pack_ship(
        &mut self,
        ship_id: u64,
        actor_uuid: &str,
        pack_to_item: bool,
    ) -> Result<(SeaS2C, &'static str), SeaEngineError> {
        let (wind_hdg, wind_spd) = self.current_wind();
        let Some(ship) = self.ships.get_mut(&ship_id) else {
            return Err(SeaEngineError::ShipNotFound(ship_id));
        };
        if pack_to_item {
            if ship.owner_uuid != actor_uuid {
                return Err(SeaEngineError::NotOwner);
            }
            let removed = self.ships.remove(&ship_id);
            if let Some(s) = removed {
                for member in s.crew {
                    self.player_ship.remove(&member.player_uuid);
                }
            }
            return Ok((
                SeaS2C::ShipRemoved {
                    ship_id,
                    wrecked: false,
                    reason: "Ship packed into vessel kit".to_owned(),
                },
                "ship.pack",
            ));
        }

        ship.docked = !ship.docked;
        if ship.docked {
            ship.anchored = true;
            ship.sail_order = 0.0;
            ship.speed_bpt = 0.0;
            ship.vel = [0.0; 3];
            ship.yaw_rate_deg = 0.0;
        } else {
            ship.anchored = false;
        }
        let docked_now = ship.docked;
        let pkt = SeaS2C::ShipSync(ship.to_kinematics(self.world_ticks, wind_hdg, wind_spd));
        let cue = if docked_now {
            "ship.anchor_drop"
        } else {
            "ship.anchor_raise"
        };
        Ok((pkt, cue))
    }

    /// Boards a player onto a ship, assigning `preferred_seat` if free or falling back to
    /// `CogStation::FOR_PLAYERS` priority (`Helm -> Crew -> Lookout -> Cargo`).
    ///
    /// Returns `(assigned_seat, seat_slot, CrewBoarded, ShipSync)`.
    pub fn board_ship(
        &mut self,
        ship_id: u64,
        player_uuid: &str,
        username: &str,
        preferred_seat: Option<CrewSeat>,
    ) -> Result<(CrewSeat, u8, SeaS2C, SeaS2C), SeaEngineError> {
        if let Some(&existing_ship) = self.player_ship.get(player_uuid) {
            return Err(SeaEngineError::AlreadyBoarded(existing_ship));
        }
        let (wind_hdg, wind_spd) = self.current_wind();
        let Some(ship) = self.ships.get_mut(&ship_id) else {
            return Err(SeaEngineError::ShipNotFound(ship_id));
        };

        let (seat, slot) = if let Some(pref) = preferred_seat {
            if let Some(slot) = ship.seat_available(pref) {
                (pref, slot)
            } else {
                return Err(SeaEngineError::SeatOccupied(pref));
            }
        } else {
            let order = [
                CrewSeat::Helm,
                CrewSeat::Crew,
                CrewSeat::Lookout,
                CrewSeat::Cargo,
            ];
            let mut chosen = None;
            for candidate in order {
                if let Some(slot) = ship.seat_available(candidate) {
                    chosen = Some((candidate, slot));
                    break;
                }
            }
            let Some(pair) = chosen else {
                return Err(SeaEngineError::ShipFull(ship_id));
            };
            pair
        };

        let local = seat.local_offset(slot, ship.ship_class);
        let world_pos = ship_local_to_world(ship.pos, ship.yaw_deg, local);
        let member = ShipCrewMember {
            player_uuid: player_uuid.to_owned(),
            username: username.to_owned(),
            seat,
            seat_slot: slot,
            world_pos,
        };
        ship.crew.push(member.clone());
        self.player_ship.insert(player_uuid.to_owned(), ship_id);
        let boarded_pkt = SeaS2C::CrewBoarded { ship_id, member };
        let sync_pkt = SeaS2C::ShipSync(ship.to_kinematics(self.world_ticks, wind_hdg, wind_spd));
        Ok((seat, slot, boarded_pkt, sync_pkt))
    }

    /// Moves a boarded crew member to a different open station on deck.
    pub fn change_seat(
        &mut self,
        ship_id: u64,
        player_uuid: &str,
        target_seat: CrewSeat,
    ) -> Result<SeaS2C, SeaEngineError> {
        if self.player_ship.get(player_uuid).copied() != Some(ship_id) {
            return Err(SeaEngineError::NotBoarded);
        }
        let (wind_hdg, wind_spd) = self.current_wind();
        let Some(ship) = self.ships.get_mut(&ship_id) else {
            return Err(SeaEngineError::ShipNotFound(ship_id));
        };
        let Some(idx) = ship.crew.iter().position(|m| m.player_uuid == player_uuid) else {
            return Err(SeaEngineError::NotBoarded);
        };
        if ship.crew[idx].seat == target_seat {
            return Ok(SeaS2C::ShipSync(
                ship.to_kinematics(self.world_ticks, wind_hdg, wind_spd),
            ));
        }
        // Temporarily check availability excluding this player's current seat.
        let seat_taken = match target_seat {
            CrewSeat::Helm | CrewSeat::Lookout | CrewSeat::Cargo => ship
                .crew
                .iter()
                .enumerate()
                .any(|(i, m)| i != idx && m.seat == target_seat),
            CrewSeat::Crew => false,
        };
        if seat_taken {
            return Err(SeaEngineError::SeatOccupied(target_seat));
        }
        let new_slot = match target_seat {
            CrewSeat::Helm | CrewSeat::Lookout | CrewSeat::Cargo => 0,
            CrewSeat::Crew => {
                let mut found = None;
                for slot in 0..ship.ship_class.spec().max_crew {
                    if !ship
                        .crew
                        .iter()
                        .enumerate()
                        .any(|(i, m)| i != idx && m.seat == CrewSeat::Crew && m.seat_slot == slot)
                    {
                        found = Some(slot);
                        break;
                    }
                }
                let Some(s) = found else {
                    return Err(SeaEngineError::SeatOccupied(target_seat));
                };
                s
            }
        };
        ship.crew[idx].seat = target_seat;
        ship.crew[idx].seat_slot = new_slot;
        ship.sync_crew_positions();
        Ok(SeaS2C::ShipSync(
            ship.to_kinematics(self.world_ticks, wind_hdg, wind_spd),
        ))
    }

    /// Disembarks a crew member from a ship.
    pub fn disembark_ship(
        &mut self,
        ship_id: u64,
        player_uuid: &str,
    ) -> Result<SeaS2C, SeaEngineError> {
        let Some(ship) = self.ships.get_mut(&ship_id) else {
            return Err(SeaEngineError::ShipNotFound(ship_id));
        };
        let before = ship.crew.len();
        ship.crew.retain(|m| m.player_uuid != player_uuid);
        if ship.crew.len() == before {
            return Err(SeaEngineError::NotBoarded);
        }
        self.player_ship.remove(player_uuid);
        Ok(SeaS2C::CrewDisembarked {
            ship_id,
            player_uuid: player_uuid.to_owned(),
        })
    }

    /// Processes a helmsman's sail trim, rudder, anchor, and bell commands.
    pub fn apply_helm_control(
        &mut self,
        player_uuid: &str,
        input: ShipHelmInput,
    ) -> Result<HelmControlOutcome, SeaEngineError> {
        let (wind_hdg, wind_spd) = self.current_wind();
        let Some(ship) = self.ships.get_mut(&input.ship_id) else {
            return Err(SeaEngineError::ShipNotFound(input.ship_id));
        };
        if ship.helmsman_uuid() != Some(player_uuid) {
            return Err(SeaEngineError::NotHelmsman);
        }

        let mut sfx = None;
        if input.toggle_anchor {
            ship.anchored = !ship.anchored;
            if !ship.anchored {
                ship.docked = false;
            }
            sfx = Some(if ship.anchored {
                "ship.anchor_drop"
            } else {
                "ship.anchor_raise"
            });
        }
        if input.ring_bell {
            sfx = Some("ship.bell");
        }
        let prev_order = ship.sail_order;
        if input.sail_delta > 0 {
            ship.sail_order = (ship.sail_order + SAIL_ORDER_RATE).min(1.0);
        } else if input.sail_delta < 0 {
            ship.sail_order = (ship.sail_order - SAIL_ORDER_RATE).max(0.0);
        }
        if (ship.sail_order - prev_order).abs() > 1e-4 && sfx.is_none() {
            sfx = Some("ship.hoist");
        }
        ship.helm_input = input.rudder_input.clamp(-1, 1);

        Ok(HelmControlOutcome {
            ship_sync: SeaS2C::ShipSync(ship.to_kinematics(self.world_ticks, wind_hdg, wind_spd)),
            sfx_cue: sfx,
        })
    }

    /// Repairs hull damage on a ship (`12.0` hull points per plank, `Cog.kt::REPAIR_PER_PLANK`).
    pub fn repair_ship(
        &mut self,
        ship_id: u64,
        planks: u8,
    ) -> Result<(SeaS2C, &'static str), SeaEngineError> {
        let (wind_hdg, wind_spd) = self.current_wind();
        let Some(ship) = self.ships.get_mut(&ship_id) else {
            return Err(SeaEngineError::ShipNotFound(ship_id));
        };
        ship.hull = (ship.hull + f32::from(planks) * REPAIR_PER_PLANK).min(ship.max_hull);
        Ok((
            SeaS2C::ShipSync(ship.to_kinematics(self.world_ticks, wind_hdg, wind_spd)),
            "ship.repair",
        ))
    }

    /// Equips or removes a Maelgrasp Beak figurehead on a ship (wards off Gnashfins).
    pub fn set_ship_figurehead(&mut self, ship_id: u64, has_figurehead: bool) -> Result<(), SeaEngineError> {
        let Some(ship) = self.ships.get_mut(&ship_id) else {
            return Err(SeaEngineError::ShipNotFound(ship_id));
        };
        ship.has_figurehead = has_figurehead;
        Ok(())
    }

    /// Returns a snapshot of one ship's current authoritative kinematics.
    #[must_use]
    pub fn ship_kinematics(&self, ship_id: u64) -> Option<ShipKinematics> {
        let (wind_hdg, wind_spd) = self.current_wind();
        self.ships
            .get(&ship_id)
            .map(|s| s.to_kinematics(self.world_ticks, wind_hdg, wind_spd))
    }

    // ── Tier 3 Outer Sea Archipelagos & Island Discovery ─────────────────────────────────────────

    /// Deterministically probes whether an Outer Sea archipelago island exists in the
    /// `384 × 384` macro-cell containing `(x, z)` when in Tier 3 Outer Sea (`warped_radius >= 3000`).
    #[must_use]
    pub fn probe_outer_sea_island(&self, x: i32, z: i32) -> Option<IslandDescriptor> {
        let cx_cell = x.div_euclid(ISLAND_CELL_BLOCKS);
        let cz_cell = z.div_euclid(ISLAND_CELL_BLOCKS);
        self.island_in_cell(cx_cell, cz_cell)
    }

    #[allow(clippy::too_many_lines)]
    fn island_in_cell(&self, cell_x: i32, cell_z: i32) -> Option<IslandDescriptor> {
        let center_probe_x = cell_x * ISLAND_CELL_BLOCKS + ISLAND_CELL_BLOCKS / 2;
        let center_probe_z = cell_z * ISLAND_CELL_BLOCKS + ISLAND_CELL_BLOCKS / 2;
        if warped_radius(self.world_seed, center_probe_x, center_probe_z) < OUTER_SEA_MIN_RADIUS {
            return None;
        }
        let cell_hash = hash_island_cell(self.world_seed, cell_x, cell_z);
        // Roughly 65% of Outer Sea macro-cells host an archipelago island.
        if (cell_hash & 0xFF) > 166 {
            return None;
        }
        let jitter_x = (((cell_hash >> 8) & 0xFF) as i32) - 128;
        let jitter_z = (((cell_hash >> 16) & 0xFF) as i32) - 128;
        let cx = center_probe_x + jitter_x.clamp(-110, 110);
        let cz = center_probe_z + jitter_z.clamp(-110, 110);

        let climate = match ((cell_hash >> 24) % 5) as u8 {
            0 => IslandClimate::Warm,
            1 => IslandClimate::Lukewarm,
            2 => IslandClimate::Temperate,
            3 => IslandClimate::Cold,
            _ => IslandClimate::Frozen,
        };
        let kind_roll = ((cell_hash >> 28) % 96) as u8;
        let kind = if kind_roll < 44 {
            IslandKind::Isle
        } else if kind_roll < 53 {
            IslandKind::Lighthouse
        } else if kind_roll < 62 {
            IslandKind::Wreck
        } else if kind_roll < 70 {
            IslandKind::Cove
        } else if kind_roll < 78 {
            IslandKind::Shrine
        } else if kind_roll < 88 {
            IslandKind::Stacks
        } else if climate == IslandClimate::Frozen {
            IslandKind::Isle
        } else {
            IslandKind::Haven
        };
        let form = match kind {
            IslandKind::Isle => match ((cell_hash >> 36) % 4) as u8 {
                0 => IslandForm::Blob,
                1 => IslandForm::Ridge,
                2 => IslandForm::Twin,
                _ if matches!(climate, IslandClimate::Warm | IslandClimate::Lukewarm) => {
                    IslandForm::Atoll
                }
                _ => IslandForm::Blob,
            },
            IslandKind::Lighthouse => IslandForm::Blob,
            IslandKind::Wreck => IslandForm::Reef,
            IslandKind::Cove => IslandForm::Cove,
            IslandKind::Shrine => {
                if (cell_hash >> 38) & 1 == 0 {
                    IslandForm::Twin
                } else {
                    IslandForm::Blob
                }
            }
            IslandKind::Stacks => IslandForm::Stacks,
            IslandKind::Haven => IslandForm::Bay,
        };
        let rock = match climate {
            IslandClimate::Warm => {
                if (cell_hash >> 40) & 1 == 0 {
                    IslandRock::Sandstone
                } else {
                    IslandRock::Limestone
                }
            }
            IslandClimate::Cold | IslandClimate::Frozen => {
                if (cell_hash >> 40) & 1 == 0 {
                    IslandRock::Slate
                } else {
                    IslandRock::Basalt
                }
            }
            IslandClimate::Lukewarm | IslandClimate::Temperate => {
                match ((cell_hash >> 40) % 3) as u8 {
                    0 => IslandRock::Granite,
                    1 => IslandRock::Limestone,
                    _ => IslandRock::Basalt,
                }
            }
        };
        let radius = match kind {
            IslandKind::Isle => 16 + ((cell_hash >> 44) % 30) as u16,
            IslandKind::Lighthouse => 12 + ((cell_hash >> 44) % 5) as u16,
            IslandKind::Wreck => 18 + ((cell_hash >> 44) % 8) as u16,
            IslandKind::Cove => 28 + ((cell_hash >> 44) % 10) as u16,
            IslandKind::Shrine => 22 + ((cell_hash >> 44) % 9) as u16,
            IslandKind::Stacks => 16 + ((cell_hash >> 44) % 8) as u16,
            IslandKind::Haven => 30 + ((cell_hash >> 44) % 12) as u16,
        };
        let loot_tier = match kind {
            IslandKind::Shrine | IslandKind::Wreck | IslandKind::Cove => 4,
            IslandKind::Isle | IslandKind::Lighthouse | IslandKind::Stacks | IslandKind::Haven => 3,
        };
        let name_roll = ((cell_hash >> 48) as u32) & 0x000F_FFFF;
        let name = generate_island_name(name_roll, kind, form, climate);
        let island_id = (cell_hash & 0x7FFF_FFFF_FFFF_FFFF).max(1);

        Some(IslandDescriptor {
            island_id,
            name,
            kind,
            climate,
            form,
            rock,
            center_x: cx,
            center_z: cz,
            sea_level: 63,
            radius,
            loot_tier,
            discovered_by: String::new(),
            first_discovery: true,
        })
    }

    /// Scans the 3×3 Outer Sea archipelago cells surrounding `(x, z)` and records any newly
    /// sighted islands into `charted_islands`.
    pub fn discover_islands_near(
        &mut self,
        x: f64,
        z: f64,
        discoverer_uuid: &str,
    ) -> Vec<IslandDescriptor> {
        let base_cx = (x.floor() as i32).div_euclid(ISLAND_CELL_BLOCKS);
        let base_cz = (z.floor() as i32).div_euclid(ISLAND_CELL_BLOCKS);
        let mut newly_discovered = Vec::new();

        for dcx in -1..=1 {
            for dcz in -1..=1 {
                let Some(mut isl) = self.island_in_cell(base_cx + dcx, base_cz + dcz) else {
                    continue;
                };
                let sight_range = f64::from(isl.radius) + 192.0;
                let dx = f64::from(isl.center_x) - x;
                let dz = f64::from(isl.center_z) - z;
                if dx * dx + dz * dz <= sight_range * sight_range
                    && !self.charted_islands.contains_key(&isl.island_id)
                {
                    discoverer_uuid.clone_into(&mut isl.discovered_by);
                    isl.first_discovery = true;
                    self.charted_islands.insert(isl.island_id, isl.clone());
                    newly_discovered.push(isl);
                }
            }
        }
        newly_discovered
    }

    /// All islands charted in this Chronicle.
    #[must_use]
    pub fn charted_islands(&self) -> Vec<IslandDescriptor> {
        self.charted_islands.values().cloned().collect()
    }

    // ── Draught Vehicles (Horses, Carts & Empire Vehicles) ───────────────────────────────────────

    /// Spawns a draught horse, cart, wagon, locomotive, or airship and returns its ID + sync packet.
    pub fn spawn_draught_vehicle(
        &mut self,
        owner_uuid: &str,
        kind: DraughtVehicleKind,
        pos: [f64; 3],
        yaw_deg: f32,
    ) -> (u64, SeaS2C) {
        let vehicle_id = self.next_vehicle_id;
        self.next_vehicle_id = self.next_vehicle_id.saturating_add(1);
        let max_stamina = kind.default_max_stamina();
        let state = DraughtVehicleState {
            vehicle_id,
            kind,
            owner_uuid: owner_uuid.to_owned(),
            pos,
            yaw_deg: wrap_degrees(yaw_deg),
            stamina: max_stamina,
            max_stamina,
            hitched_to_id: None,
            driver_uuid: None,
            cargo_weight: 0,
            cargo_capacity: kind.default_cargo_capacity(),
            moving: false,
        };
        let pkt = SeaS2C::DraughtVehicleSync(state.clone());
        self.draught_vehicles.insert(vehicle_id, state);
        (vehicle_id, pkt)
    }

    /// Hitches or unhitches a draught animal/tractor to a cart or wagon.
    pub fn hitch_draught_vehicle(
        &mut self,
        vehicle_id: u64,
        target_cart_id: Option<u64>,
        hitch: bool,
    ) -> Result<(SeaS2C, &'static str), SeaEngineError> {
        if hitch
            && let Some(cart_id) = target_cart_id
            && !self.draught_vehicles.contains_key(&cart_id)
        {
            return Err(SeaEngineError::VehicleNotFound(cart_id));
        }
        let Some(v) = self.draught_vehicles.get_mut(&vehicle_id) else {
            return Err(SeaEngineError::VehicleNotFound(vehicle_id));
        };
        v.hitched_to_id = if hitch { target_cart_id } else { None };
        let cue = if hitch {
            "caravan.reins_flick"
        } else {
            "caravan.brake"
        };
        Ok((SeaS2C::DraughtVehicleSync(v.clone()), cue))
    }

    /// Sets a vehicle's hauling movement state and cargo load for stamina simulation.
    pub fn set_vehicle_haul_state(
        &mut self,
        vehicle_id: u64,
        driver_uuid: Option<&str>,
        cargo_weight: u16,
        moving: bool,
    ) -> Result<SeaS2C, SeaEngineError> {
        let Some(v) = self.draught_vehicles.get_mut(&vehicle_id) else {
            return Err(SeaEngineError::VehicleNotFound(vehicle_id));
        };
        v.driver_uuid = driver_uuid.map(ToOwned::to_owned);
        v.cargo_weight = cargo_weight.min(v.cargo_capacity);
        v.moving = moving;
        Ok(SeaS2C::DraughtVehicleSync(v.clone()))
    }

    /// Returns a snapshot of a draught vehicle's state.
    #[must_use]
    pub fn draught_vehicle(&self, vehicle_id: u64) -> Option<&DraughtVehicleState> {
        self.draught_vehicles.get(&vehicle_id)
    }

    // ── Campfire Cooking & Active Meal Buffs (`cooking/`) ────────────────────────────────────────

    /// Cooks a batch of ingredients at a campfire or kitchen station using `data/guildmark/cook_roles/`,
    /// recognizing the nearest [`DishKind`] (`Recognise.kt`), scoring batch quality (`Quality.kt`),
    /// and optionally applying its meal buff directly to `player_uuid` when `auto_eat` is true.
    #[allow(clippy::too_many_arguments)]
    pub fn cook_at_campfire(
        &mut self,
        player_uuid: &str,
        station: CookStation,
        ingredients: &[(String, u8)],
        cook_level: u8,
        timing_score: f32,
        attention_score: f32,
        care_score: f32,
        auto_eat: bool,
    ) -> Result<(SeaS2C, &'static str), SeaEngineError> {
        let (share, total_items) = self.cook_roles.mix_share(ingredients);
        if total_items == 0 {
            return Err(SeaEngineError::NoValidIngredients);
        }

        // Campfire accepts all dishes unlocked by cook_level; specialized stations filter by station.
        let mut best_kind: Option<DishKind> = None;
        let mut best_tv = f64::MAX;
        for kind in DishKind::ALL {
            if kind.unlock_level() > cook_level {
                continue;
            }
            if station != CookStation::Campfire && kind.station() != station {
                continue;
            }
            let (std_share, _) = self.cook_roles.standard_share(kind);
            let tv = total_variation_distance(&share, &std_share);
            if tv < best_tv {
                best_tv = tv;
                best_kind = Some(kind);
            }
        }

        let recognised = best_kind.filter(|&kind| {
            let (_, std_count) = self.cook_roles.standard_share(kind);
            let half = std_count.div_ceil(2).max(1);
            total_items >= half && best_tv <= COOK_RECOGNISED_TV
        });

        let level_bonus = 0.0015 * f64::from(cook_level.saturating_sub(5));
        let (dish_kind, dish_name, quality, tier, portions) = if let Some(kind) = recognised {
            let (_, std_count) = self.cook_roles.standard_share(kind);
            let mix_score = (1.0 - best_tv / COOK_MIX_SPAN).max(0.0);
            let q = (0.45 * mix_score
                + 0.17 * f64::from(timing_score.clamp(0.0, 1.0))
                + 0.17 * f64::from(attention_score.clamp(0.0, 1.0))
                + 0.11 * f64::from(care_score.clamp(0.0, 1.0))
                + level_bonus)
                .clamp(0.0, 1.0) as f32;
            let tier = DishTier::from_quality(q);
            let max_p = u32::from(kind.base_portions()) * 3 / 2;
            let raw_p = u32::from(kind.base_portions()) * total_items / std_count.max(1);
            let portions = raw_p.clamp(1, max_p.max(1)) as u8;
            (Some(kind), kind.display_name().to_owned(), q, tier, portions)
        } else {
            let q = (0.28 + 0.12 * f64::from(timing_score.clamp(0.0, 1.0))).clamp(0.0, 0.49) as f32;
            let tier = DishTier::from_quality(q);
            let portions = (total_items / 2).max(1).min(u32::from(u8::MAX)) as u8;
            (None, "Campfire Gruel".to_owned(), q, tier, portions)
        };

        let mut granted_buff = None;
        let mut sfx = tier.sfx_cue();
        if auto_eat
            && let Some(kind) = dish_kind
            && let Some((applied, buff_sfx)) = self.consume_dish(player_uuid, kind, tier, false)
        {
            granted_buff = Some(applied);
            if tier != DishTier::Hallmarked {
                sfx = buff_sfx;
            }
        }

        let message = format!(
            "{} {} x{portions} cooked",
            tier.display_name(),
            dish_name
        );
        Ok((
            SeaS2C::CookingResult {
                dish_kind,
                dish_name,
                tier,
                quality,
                portions,
                granted_buff,
                message,
            },
            sfx,
        ))
    }

    /// Consumes a dish, applying `Meals.kt` replacement / same-family upgrade rules and
    /// lifting Winter Chill when eating a `Warmth` dish.
    pub fn consume_dish(
        &mut self,
        player_uuid: &str,
        dish_kind: DishKind,
        tier: DishTier,
        stale: bool,
    ) -> Option<(ActiveMealBuff, &'static str)> {
        let mut incoming = ActiveMealBuff::from_dish(dish_kind, tier, stale)?;
        if let Some(current) = self.meal_buffs.get(player_uuid)
            && current.family == incoming.family
        {
            let keep_ticks = current.remaining_ticks.max(incoming.remaining_ticks);
            if current.family_rank() >= incoming.family_rank() {
                let mut merged = current.clone();
                merged.remaining_ticks = keep_ticks;
                merged.total_ticks = merged.total_ticks.max(keep_ticks);
                self.meal_buffs.insert(player_uuid.to_owned(), merged.clone());
                if merged.warmth_chill_immune {
                    self.winter_chilled.remove(player_uuid);
                }
                return Some((merged, "cook.buff"));
            }
            incoming.remaining_ticks = keep_ticks;
            incoming.total_ticks = incoming.total_ticks.max(keep_ticks);
        }
        if incoming.warmth_chill_immune {
            self.winter_chilled.remove(player_uuid);
        }
        self.meal_buffs
            .insert(player_uuid.to_owned(), incoming.clone());
        Some((incoming, "cook.buff"))
    }

    /// Returns a player's currently active meal buff, if any.
    #[must_use]
    pub fn active_meal_buff(&self, player_uuid: &str) -> Option<&ActiveMealBuff> {
        self.meal_buffs.get(player_uuid)
    }

    /// Marks or clears Winter Chill on a player (ignored while protected by a `Warmth` meal buff).
    pub fn set_winter_chilled(&mut self, player_uuid: &str, chilled: bool) -> SeaS2C {
        let immune = self
            .meal_buffs
            .get(player_uuid)
            .is_some_and(|b| b.warmth_chill_immune);
        let active = chilled && !immune;
        if active {
            self.winter_chilled.insert(player_uuid.to_owned());
        } else {
            self.winter_chilled.remove(player_uuid);
        }
        SeaS2C::MealBuffSync {
            active_buff: self.meal_buffs.get(player_uuid).cloned(),
            winter_chilled: active,
        }
    }

    // ── World Seasons & Seasonal Crop Multipliers (`season/`) ────────────────────────────────────

    /// Current authoritative world season snapshot.
    #[must_use]
    pub fn season_snapshot(&self) -> SeasonStateSnapshot {
        self.season.snapshot()
    }

    /// Sets the calendar directly to `day_in_season` (`1..=length`) of `target_season`.
    pub fn set_season_date(
        &mut self,
        target_season: WorldSeason,
        day_in_season: u16,
    ) -> (SeaS2C, &'static str) {
        let len = u64::from(self.season.season_length_days.max(3));
        let cur_snap = self.season.snapshot();
        let year_start = u64::from(cur_snap.year.saturating_sub(1)) * 4 * len;
        let clamped_day = u64::from(day_in_season.clamp(1, self.season.season_length_days));
        let target_day = year_start + u64::from(target_season as u8) * len + (clamped_day - 1);
        self.season.day_offset = target_day as i64 - self.season.calendar_day as i64;
        let next_snap = self.season.snapshot();
        let changed = next_snap.season != cur_snap.season;
        (
            SeaS2C::SeasonSync {
                state: next_snap,
                season_changed: changed,
            },
            next_snap.season.sting_sfx(),
        )
    }

    /// Advances the calendar by `days` days (triggering FOB daily ore hoisting and season stings).
    pub fn advance_days(&mut self, days: u64) -> (SeaS2C, Option<&'static str>) {
        let prev = self.season.snapshot();
        self.world_ticks = self.world_ticks.saturating_add(days.saturating_mul(TICKS_PER_DAY));
        self.season.calendar_day = self.season.calendar_day.saturating_add(days);
        self.hoist_abyss_fobs_for_days(days);
        let next = self.season.snapshot();
        let changed = next.season != prev.season;
        let cue = changed.then_some(next.season.sting_sfx());
        (
            SeaS2C::SeasonSync {
                state: next,
                season_changed: changed,
            },
            cue,
        )
    }

    /// Computes a crop's seasonal growth rate (`SeasonCrops.kt::pace`) with early/late phase
    /// smoothing, temperate biome weight, and greenhouse/hearth shelter protection.
    #[must_use]
    pub fn crop_growth_multiplier(
        &self,
        crop_key: &str,
        temperate_weight: f32,
        sheltered: bool,
    ) -> f32 {
        let paces = match crop_key.rsplit(':').next().unwrap_or(crop_key) {
            "wheat" => [1.15, 1.0, 0.85, 0.40],
            "carrots" | "carrot" => [1.0, 0.85, 1.15, 0.50],
            "potatoes" | "potato" => [1.15, 0.90, 1.0, 0.45],
            "beetroots" | "beetroot" => [0.90, 0.85, 1.15, 0.60],
            "melon_stem" | "melon" => [0.85, 1.25, 0.70, CROP_SLOWEST_PACE],
            "pumpkin_stem" | "pumpkin" => [0.85, 1.10, 1.25, CROP_SLOWEST_PACE],
            "sugar_cane" => [1.0, 1.15, 0.85, 0.40],
            "sweet_berry_bush" | "berries" => [1.0, 1.0, 1.20, CROP_SLOWEST_PACE],
            "cocoa" => [1.0, 1.15, 1.0, 0.60],
            _ => [1.10, 1.05, 0.95, 0.45],
        };
        let snap = self.season.snapshot();
        let here = paces[snap.season as usize];
        let prev = paces[snap.season.previous() as usize];
        let next = paces[snap.season.next() as usize];
        let third = f32::from((snap.season_length_days / 3).max(1));
        let eased = match snap.phase {
            SeasonPhase::Early => {
                let t = ((f32::from(snap.day_in_season) - 0.5) / third).clamp(0.0, 1.0);
                prev + (here - prev) * (0.5 + 0.5 * t)
            }
            SeasonPhase::Mid => here,
            SeasonPhase::Late => {
                let start = f32::from(snap.season_length_days) - third;
                let t = ((f32::from(snap.day_in_season) - start - 0.5) / third).clamp(0.0, 1.0);
                here + (next - here) * 0.5 * t
            }
        };
        let mut pace = 1.0 + (eased - 1.0) * temperate_weight.clamp(0.0, 1.0);
        if pace < 1.0 && sheltered {
            pace = 1.0;
        }
        pace.max(CROP_SLOWEST_PACE)
    }

    // ── Deep Abyss & Aether Strain (`abyss/` & `aether/`) ────────────────────────────────────────

    /// Current Abyss & Aether state snapshot for `player_uuid` (or global surface view).
    #[must_use]
    pub fn abyss_snapshot(&self, player_uuid: Option<&str>) -> AbyssProgressSnapshot {
        self.abyss.snapshot_for(player_uuid)
    }

    /// Sends a player down an Abyss Lift into `layer` (`1..=5`), waking the Layer Warden
    /// if no Forward Operating Base has been garrisoned on that layer yet.
    pub fn delve_abyss(
        &mut self,
        player_uuid: &str,
        layer: u8,
    ) -> Result<(SeaS2C, &'static str), SeaEngineError> {
        let Some(spec_layer) = AbyssLayer::from_depth(layer) else {
            return Err(SeaEngineError::InvalidAbyssLayer(layer));
        };
        if layer > self.abyss.unlocked_layer {
            return Err(SeaEngineError::AbyssLayerLocked {
                requested: layer,
                unlocked: self.abyss.unlocked_layer,
            });
        }
        self.abyss.player_layers.insert(player_uuid.to_owned(), layer);
        let has_fob = (self.abyss.active_fob_mask & (1u8 << (layer - 1))) != 0;
        let (cue, msg) = if has_fob {
            ("wardfire.travel", format!("Entered warded FOB on {}", spec_layer.spec().display_name))
        } else {
            self.abyss.warden_layer = Some(layer);
            self.abyss.warden_hp_frac = 1.0;
            self.abyss.corruption_depth =
                (self.abyss.corruption_depth + f32::from(layer) * 10.0).min(100.0);
            (
                "ui.boss_appear",
                format!(
                    "Descended into {} — Layer Warden awakens!",
                    spec_layer.spec().display_name
                ),
            )
        };
        Ok((
            SeaS2C::AbyssSync {
                progress: self.abyss.snapshot_for(Some(player_uuid)),
                event_message: Some(msg),
            },
            cue,
        ))
    }

    /// Returns a delving player safely to the Overworld surface.
    pub fn ascend_abyss(&mut self, player_uuid: &str) -> (SeaS2C, &'static str) {
        self.abyss.player_layers.remove(player_uuid);
        (
            SeaS2C::AbyssSync {
                progress: self.abyss.snapshot_for(Some(player_uuid)),
                event_message: Some("Ascended from the Abyss".to_owned()),
            },
            "wardfire.travel",
        )
    }

    /// Applies damage fraction (`0.0..=1.0`) to the active Layer Warden. Defeating it unlocks
    /// the next Abyss stratum (`unlocked_layer + 1` up to `5`).
    pub fn damage_abyss_warden(
        &mut self,
        player_uuid: &str,
        damage_frac: f32,
    ) -> Option<(SeaS2C, &'static str)> {
        let layer = self.abyss.warden_layer?;
        self.abyss.warden_hp_frac = (self.abyss.warden_hp_frac - damage_frac.max(0.0)).max(0.0);
        if self.abyss.warden_hp_frac <= 0.001 {
            self.abyss.warden_layer = None;
            self.abyss.warden_hp_frac = 0.0;
            let next_layer = (layer + 1).min(5);
            if next_layer > self.abyss.unlocked_layer {
                self.abyss.unlocked_layer = next_layer;
            }
            let msg = format!(
                "Abyss Layer {layer} Warden vanquished — Layer {} unlocked!",
                self.abyss.unlocked_layer
            );
            Some((
                SeaS2C::AbyssSync {
                    progress: self.abyss.snapshot_for(Some(player_uuid)),
                    event_message: Some(msg),
                },
                "ui.foe_vanquished",
            ))
        } else {
            Some((
                SeaS2C::AbyssSync {
                    progress: self.abyss.snapshot_for(Some(player_uuid)),
                    event_message: None,
                },
                "dungeon.stir",
            ))
        }
    }

    /// Garrisons a Forward Operating Base on an unlocked Abyss layer, charging `fob_cost_marks`.
    pub fn build_abyss_fob(
        &mut self,
        player_uuid: &str,
        layer: u8,
        available_marks: i64,
    ) -> Result<(i64, SeaS2C, &'static str), SeaEngineError> {
        let Some(spec_layer) = AbyssLayer::from_depth(layer) else {
            return Err(SeaEngineError::InvalidAbyssLayer(layer));
        };
        if layer > self.abyss.unlocked_layer {
            return Err(SeaEngineError::AbyssLayerLocked {
                requested: layer,
                unlocked: self.abyss.unlocked_layer,
            });
        }
        let cost = spec_layer.spec().fob_cost_marks;
        if available_marks < cost {
            return Err(SeaEngineError::InsufficientMarks {
                needed: cost,
                available: available_marks,
            });
        }
        self.abyss.active_fob_mask |= 1u8 << (layer - 1);
        if self.abyss.warden_layer == Some(layer) {
            self.abyss.warden_layer = None;
            self.abyss.warden_hp_frac = 0.0;
        }
        let msg = format!("Forward Operating Base garrisoned on {}", spec_layer.spec().display_name);
        Ok((
            available_marks - cost,
            SeaS2C::AbyssSync {
                progress: self.abyss.snapshot_for(Some(player_uuid)),
                event_message: Some(msg),
            },
            "faction.ward_light.hum",
        ))
    }

    /// Adds Sorcery/Industry Aether strain (`AetherData.kt::addStrain`), triggering a Fractured
    /// Rift Storm when strain reaches `>= 80.0` (at most once per calendar day).
    pub fn add_aether_strain(&mut self, delta: f32) -> (SeaS2C, Option<&'static str>) {
        self.abyss.aether_strain = (self.abyss.aether_strain + delta).clamp(0.0, 100.0);
        let today = self.season.effective_day() as i64;
        let mut cue = None;
        let mut msg = None;
        if self.abyss.aether_strain >= 80.0 && self.abyss.last_storm_day < today {
            self.abyss.last_storm_day = today;
            self.abyss.rift_storm_ticks = 600;
            self.abyss.aether_strain = (self.abyss.aether_strain - 12.0).max(50.0);
            cue = Some("faction.ward_light.break");
            msg = Some("Fractured Aether Rift Storm erupts!".to_owned());
        }
        (
            SeaS2C::AbyssSync {
                progress: self.abyss.snapshot_for(None),
                event_message: msg,
            },
            cue,
        )
    }

    /// Registers or removes a Prayer Ward Pylon scrubbing regional Aether strain (`AetherData.kt::setPylon`).
    pub fn set_ward_pylon(&mut self, pos: [i32; 3], scrub_power: u16) -> SeaS2C {
        let key = (pos[0], pos[1], pos[2]);
        if scrub_power == 0 {
            self.abyss.ward_pylons.remove(&key);
        } else {
            self.abyss.ward_pylons.insert(key, scrub_power.min(12));
        }
        SeaS2C::AbyssSync {
            progress: self.abyss.snapshot_for(None),
            event_message: None,
        }
    }

    fn hoist_abyss_fobs_for_days(&mut self, days: u64) {
        if days == 0 || self.abyss.active_fob_mask == 0 {
            return;
        }
        let d = days.min(u64::from(u32::MAX)) as u32;
        for depth in 1..=5u8 {
            if (self.abyss.active_fob_mask & (1u8 << (depth - 1))) != 0
                && let Some(layer) = AbyssLayer::from_depth(depth)
            {
                let spec = layer.spec();
                self.abyss.stored_deep_iron = self
                    .abyss
                    .stored_deep_iron
                    .saturating_add(spec.daily_deep_iron.saturating_mul(d));
                self.abyss.stored_voidstone = self
                    .abyss
                    .stored_voidstone
                    .saturating_add(spec.daily_voidstone.saturating_mul(d));
            }
        }
    }

    // ── Authoritative 20 Hz Simulation Tick ──────────────────────────────────────────────────────

    /// Advances all Slice D5 systems by one 50 ms (`20 Hz`) server tick:
    /// - Wind & sailing physics for every ship, shallow-water damping, collision recoil, and
    ///   lockstep multi-player Co-Op passenger world position sync
    /// - Tier 3 Outer Sea island discovery & sea encounter checks
    /// - Draught vehicle hauling stamina drain / recovery
    /// - Active meal buff countdowns & expiration
    /// - World Season calendar advancement & festival/season turn broadcasts
    /// - Deep Abyss FOB hoisting, corruption ticks & Aether Ward Pylon decay
    #[allow(clippy::too_many_lines)]
    pub fn tick_20hz<F>(&mut self, mut water_probe: F) -> SeaTickOutput
    where
        F: FnMut(f64, f64) -> WaterSample,
    {
        self.world_ticks = self.world_ticks.saturating_add(1);
        let mut out = SeaTickOutput::default();
        let (wind_hdg, wind_spd) = self.current_wind();
        let effective_day = self.season.effective_day() as i64;

        // 1. Advance ships & lockstep Co-Op crew positions.
        let mut wrecked_ids = Vec::new();
        let mut island_probes: Vec<(f64, f64, String)> = Vec::new();

        for ship in self.ships.values_mut() {
            if ship.bump_cooldown > 0 {
                ship.bump_cooldown -= 1;
            }
            if ship.held_ticks > 0 {
                ship.held_ticks -= 1;
            }
            if ship.becalm_ticks > 0 {
                ship.becalm_ticks -= 1;
            } else {
                ship.becalmed_factor = 0.0;
            }

            let has_helmsman = ship.helmsman_uuid().is_some();
            if ship.docked {
                ship.speed_bpt = 0.0;
                ship.vel = [0.0; 3];
                ship.yaw_rate_deg = 0.0;
                ship.sync_crew_positions();
                for m in &ship.crew {
                    out.crew_positions.insert(m.player_uuid.clone(), m.world_pos);
                }
                out.ship_syncs.push(SeaS2C::ShipSync(ship.to_kinematics(
                    self.world_ticks,
                    wind_hdg,
                    wind_spd,
                )));
                continue;
            }

            // Sail & rudder smoothing (`Cog.kt::followOrders`).
            ship.sail_trim = approach_f32(
                ship.sail_trim,
                ship.sail_order,
                if ship.sail_order > ship.sail_trim {
                    SAIL_LET_DOWN
                } else {
                    SAIL_HAUL_UP
                },
            );
            let target_rudder = if has_helmsman {
                f32::from(ship.helm_input)
            } else {
                0.0
            };
            ship.rudder = approach_f32(
                ship.rudder,
                target_rudder,
                if target_rudder == 0.0 {
                    RUDDER_CENTRE_RATE
                } else {
                    RUDDER_TURN_RATE
                },
            );

            // Wind aerodynamics (`Sailing.kt::speed`).
            let spec = ship.ship_class.spec();
            let rel_wind = wrap_degrees(wind_hdg - ship.yaw_deg);
            let pushing_off = has_helmsman && ship.sail_trim < 0.05 && ship.sail_order <= 0.0 && !ship.anchored && ship.speed_bpt < 0.0;
            let mut target_speed = if ship.held_ticks > 0 || ship.anchored || !has_helmsman {
                0.0
            } else if pushing_off {
                -PUSH_OFF_SPEED
            } else {
                sail_target_speed(rel_wind, ship.sail_trim, wind_spd, spec.max_speed_bpt)
            };
            target_speed *= 1.0 - f64::from(ship.becalmed_factor);

            let accel = if target_speed.abs() > ship.speed_bpt.abs() {
                SHIP_ACCEL
            } else {
                SHIP_DECEL
            };
            ship.speed_bpt += (target_speed - ship.speed_bpt) * accel;
            if ship.anchored {
                ship.speed_bpt *= 0.9;
            }
            if ship.held_ticks > 0 {
                ship.speed_bpt *= 0.6;
            }
            if ship.speed_bpt.abs() < 1.0e-4 {
                ship.speed_bpt = 0.0;
            }

            // Rudder turning & anchor weathervaning (`Cog.kt::serverTick`).
            let turn = if ship.held_ticks > 0 {
                0.0
            } else if ship.anchored {
                (wrap_degrees(wind_hdg - ship.yaw_deg) * 0.004).clamp(-0.25, 0.25)
            } else {
                let speed_factor = (ship.speed_bpt.abs() / 0.25).min(1.0) as f32;
                let dir_sign = if ship.speed_bpt < 0.0 { -1.0 } else { 1.0 };
                ship.rudder
                    * (TURN_SLOW_DEG + TURN_FAST_DEG * speed_factor)
                    * spec.turn_rate_mult
                    * dir_sign
            };
            ship.yaw_rate_deg += (turn - ship.yaw_rate_deg) * 0.25;
            let next_yaw = wrap_degrees(ship.yaw_deg + ship.yaw_rate_deg);

            // Leeway drift & horizontal step.
            let leeway = if ship.anchored || !has_helmsman || ship.held_ticks > 0 {
                0.0
            } else {
                SHIP_LEEWAY
                    * f64::from(wind_spd)
                    * f64::from(ship.sail_trim)
                    * f64::from(rel_wind.to_radians().sin())
            };
            let (fx, fz) = ship_forward_xz(next_yaw);
            let (rx, rz) = ship_right_xz(next_yaw);
            let mut dx = fx * ship.speed_bpt - rx * leeway;
            let mut dz = fz * ship.speed_bpt - rz * leeway;

            let sample = water_probe(ship.pos[0] + dx, ship.pos[2] + dz);
            if sample.blocked || sample.depth_blocks == 0 {
                let impact = ship.speed_bpt.abs();
                ship.speed_bpt = -ship.speed_bpt * 0.25;
                ship.yaw_rate_deg = 0.0;
                dx = 0.0;
                dz = 0.0;
                if impact >= 0.03 && ship.bump_cooldown == 0 {
                    ship.bump_cooldown = 16;
                    out.sfx_cues.push("ship.scrape");
                    if impact > 0.12 {
                        out.sfx_cues.push("ship.bump");
                    }
                    if impact > CRASH_SPEED_THRESHOLD {
                        let dmg = ((impact - CRASH_SPEED_THRESHOLD) * 60.0) as f32;
                        ship.hull = (ship.hull - dmg).max(0.0);
                    }
                }
            } else {
                // Shallow-water keel drag when depth is below the vessel's minimum draft.
                if sample.depth_blocks < spec.min_draft_blocks {
                    ship.speed_bpt *= 0.72;
                    dx *= 0.72;
                    dz *= 0.72;
                }
                ship.pos[0] += dx;
                ship.pos[1] = sample.surface_y;
                ship.pos[2] += dz;
                ship.yaw_deg = next_yaw;
            }
            ship.vel = [dx as f32, 0.0, dz as f32];

            if ship.hull <= 0.0 {
                wrecked_ids.push(ship.ship_id);
                continue;
            }

            // Lockstep Co-Op passenger deck sync!
            ship.sync_crew_positions();
            for m in &ship.crew {
                out.crew_positions.insert(m.player_uuid.clone(), m.world_pos);
            }

            // Check Outer Sea island sightings & deep-water Maelgrasp omen.
            if let Some(helm) = ship.helmsman_uuid() {
                if self.world_ticks.is_multiple_of(10) {
                    island_probes.push((ship.pos[0], ship.pos[2], helm.to_owned()));
                }
                let radial = warped_radius(self.world_seed, ship.pos[0] as i32, ship.pos[2] as i32);
                if radial >= OUTER_SEA_MIN_RADIUS && sample.depth_blocks >= 12 {
                    ship.deep_sea_ticks = ship.deep_sea_ticks.saturating_add(1);
                    if ship.deep_sea_ticks >= 2_400
                        && self.thunder_level > 0.5
                        && ship.last_maelgrasp_day < effective_day
                    {
                        ship.last_maelgrasp_day = effective_day;
                        ship.deep_sea_ticks = 0;
                        out.sea_alerts.push(SeaS2C::SeaEncounterAlert {
                            kind: SeaEncounterKind::Maelgrasp,
                            ship_id: Some(ship.ship_id),
                            pos: ship.pos,
                            message: "A Maelgrasp rises from the Outer Sea deeps!".to_owned(),
                        });
                        out.sfx_cues.push(SeaEncounterKind::Maelgrasp.sfx_cue());
                    }
                } else {
                    ship.deep_sea_ticks = 0;
                }
            }

            out.ship_syncs.push(SeaS2C::ShipSync(ship.to_kinematics(
                self.world_ticks,
                wind_hdg,
                wind_spd,
            )));
        }

        // Remove any wrecked vessels and disembark their crew.
        for ship_id in wrecked_ids {
            if let Some(wrecked) = self.ships.remove(&ship_id) {
                for m in wrecked.crew {
                    self.player_ship.remove(&m.player_uuid);
                }
            }
            out.removed_ships.push(SeaS2C::ShipRemoved {
                ship_id,
                wrecked: true,
                reason: "Hull breached — vessel wrecked".to_owned(),
            });
            out.sfx_cues.push("ship.wreck");
        }

        // Process Outer Sea island discoveries triggered by sailing vessels.
        for (px, pz, uuid) in island_probes {
            for isl in self.discover_islands_near(px, pz, &uuid) {
                out.sfx_cues.push(isl.kind.discovery_sfx());
                out.discovered_islands.push(SeaS2C::IslandDiscovered(isl));
            }
        }

        // 2. Advance draught vehicles (hauling stamina drain & recovery).
        for v in self.draught_vehicles.values_mut() {
            let prev_stamina = v.stamina;
            if v.moving && v.stamina > 0.0 {
                let load_ratio = f32::from(v.cargo_weight) / f32::from(v.cargo_capacity.max(1));
                let hitch_mult = if v.hitched_to_id.is_some() { 1.25 } else { 1.0 };
                let drain = (0.04 + 0.08 * load_ratio) * hitch_mult;
                v.stamina = (v.stamina - drain).max(0.0);
                if v.stamina <= 0.0 {
                    v.moving = false;
                }
            } else if !v.moving && v.stamina < v.max_stamina {
                v.stamina = (v.stamina + 0.12).min(v.max_stamina);
            }
            if (v.stamina - prev_stamina).abs() > 0.05 && self.world_ticks.is_multiple_of(10) {
                out.vehicle_syncs.push(SeaS2C::DraughtVehicleSync(v.clone()));
            }
        }

        // 3. Advance active meal buffs.
        let mut expired_players = Vec::new();
        for (uuid, buff) in &mut self.meal_buffs {
            if buff.remaining_ticks > 0 {
                buff.remaining_ticks -= 1;
            }
            if buff.remaining_ticks == 0 {
                expired_players.push(uuid.clone());
            }
        }
        for uuid in expired_players {
            self.meal_buffs.remove(&uuid);
            let chilled = self.winter_chilled.contains(&uuid);
            out.meal_updates.push((
                uuid,
                SeaS2C::MealBuffSync {
                    active_buff: None,
                    winter_chilled: chilled,
                },
            ));
        }

        // 4. Advance World Season calendar on day boundary (`24,000` ticks/day).
        let expected_day = self.world_ticks / TICKS_PER_DAY;
        if expected_day > self.season.calendar_day {
            let delta_days = expected_day - self.season.calendar_day;
            let prev_snap = self.season.snapshot();
            self.season.calendar_day = expected_day;
            self.hoist_abyss_fobs_for_days(delta_days);
            let next_snap = self.season.snapshot();
            let season_changed = next_snap.season != prev_snap.season;
            if season_changed {
                out.sfx_cues.push(next_snap.season.sting_sfx());
            }
            out.season_update = Some(SeaS2C::SeasonSync {
                state: next_snap,
                season_changed,
            });
            if self.abyss.active_fob_mask != 0 {
                out.abyss_update = Some(SeaS2C::AbyssSync {
                    progress: self.abyss.snapshot_for(None),
                    event_message: Some("Abyss FOB lift hoisted daily exotic ore".to_owned()),
                });
            }
        }

        // 5. Advance Aether Rift Storm countdown & Prayer Ward Pylon strain scrubbing.
        if self.abyss.rift_storm_ticks > 0 {
            self.abyss.rift_storm_ticks -= 1;
        }
        if self.world_ticks.is_multiple_of(AETHER_DECAY_EVERY_TICKS)
            && self.abyss.aether_strain > 0.0
        {
            let prev_tier = AetherStrainTier::from_strain(self.abyss.aether_strain);
            let scrub = f32::from(self.abyss.total_ward_containment());
            let decay = 0.08 + scrub * 0.35;
            self.abyss.aether_strain = (self.abyss.aether_strain - decay).max(0.0);
            let next_tier = AetherStrainTier::from_strain(self.abyss.aether_strain);
            if next_tier != prev_tier {
                out.abyss_update = Some(SeaS2C::AbyssSync {
                    progress: self.abyss.snapshot_for(None),
                    event_message: Some(format!(
                        "Regional Aether-Strain subsided to {}",
                        next_tier.display_name()
                    )),
                });
            }
        }

        out
    }

    // ── SQLite Persistence (`MIGRATION_V0006_SQL`) ───────────────────────────────────────────────

    /// Persists the entire Slice D5 state transactionally to `chronicle.sqlite`.
    #[allow(clippy::too_many_lines)]
    pub fn save_to_db(&self, conn: &Connection) -> rusqlite::Result<()> {
        let now = unix_now_secs();
        conn.execute_batch("BEGIN IMMEDIATE")?;
        let res = (|| -> rusqlite::Result<()> {
            // 1. Ships & crew (delete stale rows first so foreign-key cascade is clean).
            conn.execute("DELETE FROM ship_crew", [])?;
            conn.execute("DELETE FROM ships", [])?;
            for s in self.ships.values() {
                conn.execute(
                    "INSERT INTO ships (ship_id, ship_class, name, owner_uuid, x, y, z, yaw_deg, sail_order, sail_trim, hull, max_hull, anchored, docked, has_figurehead, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                    params![
                        s.ship_id as i64,
                        s.ship_class.spec().key,
                        s.name,
                        s.owner_uuid,
                        s.pos[0],
                        s.pos[1],
                        s.pos[2],
                        f64::from(s.yaw_deg),
                        f64::from(s.sail_order),
                        f64::from(s.sail_trim),
                        f64::from(s.hull),
                        f64::from(s.max_hull),
                        i64::from(s.anchored),
                        i64::from(s.docked),
                        i64::from(s.has_figurehead),
                        now,
                    ],
                )?;
                for m in &s.crew {
                    conn.execute(
                        "INSERT INTO ship_crew (ship_id, player_uuid, username, seat, seat_slot, boarded_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![
                            s.ship_id as i64,
                            m.player_uuid,
                            m.username,
                            m.seat.as_str(),
                            i64::from(m.seat_slot),
                            now,
                        ],
                    )?;
                }
            }

            // 2. Charted islands.
            for isl in self.charted_islands.values() {
                conn.execute(
                    "INSERT INTO charted_islands (island_id, name, kind, climate, form, rock, center_x, center_z, sea_level, radius, loot_tier, discovered_by, discovered_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                     ON CONFLICT(island_id) DO NOTHING",
                    params![
                        isl.island_id as i64,
                        isl.name,
                        isl.kind.as_str(),
                        isl.climate.as_str(),
                        isl.form.as_str(),
                        isl.rock.as_str(),
                        isl.center_x,
                        isl.center_z,
                        isl.sea_level,
                        i64::from(isl.radius),
                        i64::from(isl.loot_tier),
                        isl.discovered_by,
                        now,
                    ],
                )?;
            }

            // 3. Draught vehicles.
            conn.execute("DELETE FROM draught_vehicles", [])?;
            for v in self.draught_vehicles.values() {
                conn.execute(
                    "INSERT INTO draught_vehicles (vehicle_id, kind, owner_uuid, x, y, z, yaw_deg, stamina, max_stamina, hitched_to_id, driver_uuid, cargo_weight, cargo_capacity, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                    params![
                        v.vehicle_id as i64,
                        v.kind.as_str(),
                        v.owner_uuid,
                        v.pos[0],
                        v.pos[1],
                        v.pos[2],
                        f64::from(v.yaw_deg),
                        f64::from(v.stamina),
                        f64::from(v.max_stamina),
                        v.hitched_to_id.map(|id| id as i64),
                        v.driver_uuid.as_deref(),
                        i64::from(v.cargo_weight),
                        i64::from(v.cargo_capacity),
                        now,
                    ],
                )?;
            }

            // 4. Active meal buffs.
            conn.execute("DELETE FROM active_meal_buffs", [])?;
            for (uuid, b) in &self.meal_buffs {
                conn.execute(
                    "INSERT INTO active_meal_buffs (player_uuid, family, dish_kind, tier, strong, stale, remaining_ticks, total_ticks, max_health_bonus, stamina_regen_bonus, poise_bonus, max_stamina_bonus, hunger_save_share, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                    params![
                        uuid,
                        b.family.as_str(),
                        b.dish_kind.as_str(),
                        i64::from(b.tier as u8),
                        i64::from(b.strong),
                        i64::from(b.stale),
                        i64::from(b.remaining_ticks),
                        i64::from(b.total_ticks),
                        f64::from(b.max_health_bonus),
                        f64::from(b.stamina_regen_bonus),
                        f64::from(b.poise_bonus),
                        f64::from(b.max_stamina_bonus),
                        f64::from(b.hunger_save_share),
                        now,
                    ],
                )?;
            }

            // 5. World season singleton.
            conn.execute(
                "INSERT INTO world_season (singleton_id, calendar_day, day_offset, season_length_days, world_ticks, updated_at)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(singleton_id) DO UPDATE SET
                    calendar_day = excluded.calendar_day,
                    day_offset = excluded.day_offset,
                    season_length_days = excluded.season_length_days,
                    world_ticks = excluded.world_ticks,
                    updated_at = excluded.updated_at",
                params![
                    self.season.calendar_day as i64,
                    self.season.day_offset,
                    i64::from(self.season.season_length_days),
                    self.world_ticks as i64,
                    now,
                ],
            )?;

            // 6. Abyss & Aether progress singleton.
            conn.execute(
                "INSERT INTO abyss_progress (singleton_id, unlocked_layer, active_fob_mask, stored_deep_iron, stored_voidstone, corruption_depth, aether_strain, ward_containment, last_storm_day, updated_at)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(singleton_id) DO UPDATE SET
                    unlocked_layer = excluded.unlocked_layer,
                    active_fob_mask = excluded.active_fob_mask,
                    stored_deep_iron = excluded.stored_deep_iron,
                    stored_voidstone = excluded.stored_voidstone,
                    corruption_depth = excluded.corruption_depth,
                    aether_strain = excluded.aether_strain,
                    ward_containment = excluded.ward_containment,
                    last_storm_day = excluded.last_storm_day,
                    updated_at = excluded.updated_at",
                params![
                    i64::from(self.abyss.unlocked_layer),
                    i64::from(self.abyss.active_fob_mask),
                    i64::from(self.abyss.stored_deep_iron),
                    i64::from(self.abyss.stored_voidstone),
                    f64::from(self.abyss.corruption_depth),
                    f64::from(self.abyss.aether_strain),
                    i64::from(self.abyss.total_ward_containment()),
                    self.abyss.last_storm_day,
                    now,
                ],
            )?;

            Ok(())
        })();

        match res {
            Ok(()) => conn.execute_batch("COMMIT"),
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    /// Loads persisted Slice D5 state from `chronicle.sqlite`.
    #[allow(clippy::too_many_lines)]
    pub fn load_from_db(
        conn: &Connection,
        world_seed: i64,
        cook_roles_dir: Option<&Path>,
    ) -> rusqlite::Result<Self> {
        let mut engine = Self::new(world_seed, cook_roles_dir);

        // 1. Ships.
        {
            let mut stmt = conn.prepare(
                "SELECT ship_id, ship_class, name, owner_uuid, x, y, z, yaw_deg, sail_order, sail_trim, hull, max_hull, anchored, docked, has_figurehead
                 FROM ships ORDER BY ship_id ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                let ship_id = row.get::<_, i64>(0)? as u64;
                let class_str: String = row.get(1)?;
                let ship_class = ShipClass::parse(&class_str).unwrap_or(ShipClass::Caravel);
                Ok(AuthoritativeShip {
                    ship_id,
                    ship_class,
                    name: row.get(2)?,
                    owner_uuid: row.get(3)?,
                    pos: [row.get(4)?, row.get(5)?, row.get(6)?],
                    yaw_deg: row.get::<_, f64>(7)? as f32,
                    yaw_rate_deg: 0.0,
                    vel: [0.0; 3],
                    speed_bpt: 0.0,
                    sail_order: row.get::<_, f64>(8)? as f32,
                    sail_trim: row.get::<_, f64>(9)? as f32,
                    helm_input: 0,
                    rudder: 0.0,
                    hull: row.get::<_, f64>(10)? as f32,
                    max_hull: row.get::<_, f64>(11)? as f32,
                    anchored: row.get::<_, i64>(12)? != 0,
                    docked: row.get::<_, i64>(13)? != 0,
                    held_ticks: 0,
                    becalm_ticks: 0,
                    becalmed_factor: 0.0,
                    has_figurehead: row.get::<_, i64>(14)? != 0,
                    bump_cooldown: 0,
                    deep_sea_ticks: 0,
                    last_maelgrasp_day: -1,
                    crew: Vec::new(),
                })
            })?;
            for ship in rows {
                let s = ship?;
                engine.next_ship_id = engine.next_ship_id.max(s.ship_id.saturating_add(1));
                engine.ships.insert(s.ship_id, s);
            }
        }

        // 2. Ship crew.
        {
            let mut stmt = conn.prepare(
                "SELECT ship_id, player_uuid, username, seat, seat_slot FROM ship_crew",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)? as u64,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)? as u8,
                ))
            })?;
            for entry in rows {
                let (ship_id, player_uuid, username, seat_str, seat_slot) = entry?;
                if let Some(ship) = engine.ships.get_mut(&ship_id) {
                    let seat = CrewSeat::parse(&seat_str).unwrap_or(CrewSeat::Crew);
                    ship.crew.push(ShipCrewMember {
                        player_uuid: player_uuid.clone(),
                        username,
                        seat,
                        seat_slot,
                        world_pos: ship.pos,
                    });
                    engine.player_ship.insert(player_uuid, ship_id);
                }
            }
            for ship in engine.ships.values_mut() {
                ship.sync_crew_positions();
            }
        }

        // 3. Charted islands.
        {
            let mut stmt = conn.prepare(
                "SELECT island_id, name, kind, climate, form, rock, center_x, center_z, sea_level, radius, loot_tier, discovered_by
                 FROM charted_islands",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(IslandDescriptor {
                    island_id: row.get::<_, i64>(0)? as u64,
                    name: row.get(1)?,
                    kind: IslandKind::parse(&row.get::<_, String>(2)?).unwrap_or(IslandKind::Isle),
                    climate: IslandClimate::parse(&row.get::<_, String>(3)?)
                        .unwrap_or(IslandClimate::Temperate),
                    form: IslandForm::parse(&row.get::<_, String>(4)?).unwrap_or(IslandForm::Blob),
                    rock: IslandRock::parse(&row.get::<_, String>(5)?)
                        .unwrap_or(IslandRock::Granite),
                    center_x: row.get(6)?,
                    center_z: row.get(7)?,
                    sea_level: row.get(8)?,
                    radius: row.get::<_, i64>(9)? as u16,
                    loot_tier: row.get::<_, i64>(10)? as u8,
                    discovered_by: row.get(11)?,
                    first_discovery: false,
                })
            })?;
            for isl in rows {
                let isl = isl?;
                engine.charted_islands.insert(isl.island_id, isl);
            }
        }

        // 4. Draught vehicles.
        {
            let mut stmt = conn.prepare(
                "SELECT vehicle_id, kind, owner_uuid, x, y, z, yaw_deg, stamina, max_stamina, hitched_to_id, driver_uuid, cargo_weight, cargo_capacity
                 FROM draught_vehicles ORDER BY vehicle_id ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                let vehicle_id = row.get::<_, i64>(0)? as u64;
                let kind_str: String = row.get(1)?;
                Ok(DraughtVehicleState {
                    vehicle_id,
                    kind: DraughtVehicleKind::parse(&kind_str)
                        .unwrap_or(DraughtVehicleKind::DraughtHorse),
                    owner_uuid: row.get(2)?,
                    pos: [row.get(3)?, row.get(4)?, row.get(5)?],
                    yaw_deg: row.get::<_, f64>(6)? as f32,
                    stamina: row.get::<_, f64>(7)? as f32,
                    max_stamina: row.get::<_, f64>(8)? as f32,
                    hitched_to_id: row.get::<_, Option<i64>>(9)?.map(|id| id as u64),
                    driver_uuid: row.get(10)?,
                    cargo_weight: row.get::<_, i64>(11)? as u16,
                    cargo_capacity: row.get::<_, i64>(12)? as u16,
                    moving: false,
                })
            })?;
            for v in rows {
                let v = v?;
                engine.next_vehicle_id = engine.next_vehicle_id.max(v.vehicle_id.saturating_add(1));
                engine.draught_vehicles.insert(v.vehicle_id, v);
            }
        }

        // 5. Active meal buffs.
        {
            let mut stmt = conn.prepare(
                "SELECT player_uuid, family, dish_kind, tier, strong, stale, remaining_ticks, total_ticks, max_health_bonus, stamina_regen_bonus, poise_bonus, max_stamina_bonus, hunger_save_share
                 FROM active_meal_buffs",
            )?;
            let rows = stmt.query_map([], |row| {
                let uuid: String = row.get(0)?;
                let family = MealFamily::parse(&row.get::<_, String>(1)?).unwrap_or(MealFamily::Warmth);
                let dish_kind = DishKind::parse(&row.get::<_, String>(2)?).unwrap_or(DishKind::Pottage);
                let tier = DishTier::from_u8(row.get::<_, i64>(3)? as u8).unwrap_or(DishTier::Sound);
                let buff = ActiveMealBuff {
                    family,
                    dish_kind,
                    tier,
                    strong: row.get::<_, i64>(4)? != 0,
                    stale: row.get::<_, i64>(5)? != 0,
                    remaining_ticks: row.get::<_, i64>(6)? as u32,
                    total_ticks: row.get::<_, i64>(7)? as u32,
                    max_health_bonus: row.get::<_, f64>(8)? as f32,
                    stamina_regen_bonus: row.get::<_, f64>(9)? as f32,
                    poise_bonus: row.get::<_, f64>(10)? as f32,
                    max_stamina_bonus: row.get::<_, f64>(11)? as f32,
                    hunger_save_share: row.get::<_, f64>(12)? as f32,
                    warmth_chill_immune: family == MealFamily::Warmth,
                };
                Ok((uuid, buff))
            })?;
            for pair in rows {
                let (uuid, buff) = pair?;
                engine.meal_buffs.insert(uuid, buff);
            }
        }

        // 6. World season singleton.
        if let Some((cal_day, offset, len, ticks)) = conn
            .query_row(
                "SELECT calendar_day, day_offset, season_length_days, world_ticks FROM world_season WHERE singleton_id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)? as u64,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)? as u16,
                        row.get::<_, i64>(3)? as u64,
                    ))
                },
            )
            .optional()?
        {
            engine.season = SeasonClockState {
                calendar_day: cal_day,
                day_offset: offset,
                season_length_days: len.max(3),
            };
            engine.world_ticks = ticks;
        }

        // 7. Abyss progress singleton.
        if let Some((unlocked, fobs, iron, voidstone, corr, strain, ward, storm_day)) = conn
            .query_row(
                "SELECT unlocked_layer, active_fob_mask, stored_deep_iron, stored_voidstone, corruption_depth, aether_strain, ward_containment, last_storm_day
                 FROM abyss_progress WHERE singleton_id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)? as u8,
                        row.get::<_, i64>(1)? as u8,
                        row.get::<_, i64>(2)? as u32,
                        row.get::<_, i64>(3)? as u32,
                        row.get::<_, f64>(4)? as f32,
                        row.get::<_, f64>(5)? as f32,
                        row.get::<_, i64>(6)? as u16,
                        row.get::<_, i64>(7)?,
                    ))
                },
            )
            .optional()?
        {
            engine.abyss.unlocked_layer = unlocked.clamp(1, 5);
            engine.abyss.active_fob_mask = fobs;
            engine.abyss.stored_deep_iron = iron;
            engine.abyss.stored_voidstone = voidstone;
            engine.abyss.corruption_depth = corr.clamp(0.0, 100.0);
            engine.abyss.aether_strain = strain.clamp(0.0, 100.0);
            engine.abyss.last_storm_day = storm_day;
            if ward > 0 {
                engine.abyss.ward_pylons.insert((0, 64, 0), ward);
            }
        }

        Ok(engine)
    }
}

// ── Deterministic Island Naming (`IslandNames.kt`) & Helpers ─────────────────────────────────────

fn approach_f32(from: f32, to: f32, step: f32) -> f32 {
    if from < to {
        (from + step).min(to)
    } else {
        (from - step).max(to)
    }
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn hash_island_cell(seed: i64, cx: i32, cz: i32) -> u64 {
    let mut h = (seed as u64)
        ^ ((cx as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
        ^ ((cz as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9))
        ^ 0x15A1D;
    h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^ (h >> 31)
}

/// Deterministic island title generator ported from `island/plan/IslandNames.kt`.
#[allow(clippy::too_many_lines)]
#[must_use]
pub fn generate_island_name(
    roll: u32,
    kind: IslandKind,
    form: IslandForm,
    climate: IslandClimate,
) -> String {
    const WARM_ROOTS: [&str; 10] = [
        "Coral", "Conch", "Pearl", "Turtle", "Palm", "Sun", "Amber", "Parrot", "Ray", "Cowrie",
    ];
    const COLD_ROOTS: [&str; 10] = [
        "Seal", "Skua", "Auk", "Rime", "Frost", "Storm", "Whale", "Sleet", "Grey", "Ice",
    ];
    const OLD_NAMES: [&str; 10] = [
        "Maren",
        "Saint Corrow",
        "Haldis",
        "Queen Ebba",
        "Captain Vell",
        "Old Teague",
        "Saint Elowen",
        "Brannagh",
        "Ysmay",
        "Corvin",
    ];
    const ISLE_ROOTS: [&str; 8] = [
        "Gull", "Tern", "Kelp", "Salt", "Heather", "Rowan", "Shell", "Drift",
    ];
    const LIGHT_ROOTS: [&str; 8] = [
        "Harrow", "Wick", "Saltmark", "Warden", "Lantern", "Morrow", "Seaward", "Guiding",
    ];
    const WRECK_ROOTS: [&str; 8] = [
        "Coffin", "Widow", "Rib", "Bone", "Keel", "Splinter", "Mourning", "Hulk",
    ];
    const COVE_ROOTS: [&str; 8] = [
        "Black", "Lantern", "Hush", "Owl", "Shadow", "Fox", "Moon", "Whisper",
    ];
    const SHRINE_ROOTS: [&str; 8] = [
        "Tide", "Brine", "Deep", "Mourn", "Bell", "Choir", "Ink", "Drown",
    ];
    const STACKS_ROOTS: [&str; 8] = [
        "Gull", "White", "Salt", "Grey", "Tern", "Gannet", "Storm", "Feather",
    ];
    const HAVEN_ROOTS: [&str; 8] = [
        "Herring", "Cod", "Net", "Salt", "Kelp", "Mussel", "Tide", "Anchor",
    ];

    let mut h = u64::from(roll)
        ^ (u64::from(kind as u8).wrapping_mul(0x9E37_79B9_7F4A_7C15))
        ^ (u64::from(form as u8).wrapping_mul(0x5851_F42D_4C95_7F2D))
        ^ (u64::from(climate as u8).wrapping_mul(0x2545_F491_4F6C_DD1D))
        ^ 0x15A1D;
    let mut next_idx = |bound: usize| -> usize {
        h = h
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((h >> 33) as usize) % bound.max(1)
    };

    let warm = matches!(climate, IslandClimate::Warm | IslandClimate::Lukewarm);
    let cold = matches!(climate, IslandClimate::Cold | IslandClimate::Frozen);
    let kind_roots: &[&str] = match kind {
        IslandKind::Isle => &ISLE_ROOTS,
        IslandKind::Lighthouse => &LIGHT_ROOTS,
        IslandKind::Wreck => &WRECK_ROOTS,
        IslandKind::Cove => &COVE_ROOTS,
        IslandKind::Shrine => &SHRINE_ROOTS,
        IslandKind::Stacks => &STACKS_ROOTS,
        IslandKind::Haven => &HAVEN_ROOTS,
    };
    let root = if warm && next_idx(3) == 0 {
        WARM_ROOTS[next_idx(WARM_ROOTS.len())]
    } else if cold && next_idx(3) == 0 {
        COLD_ROOTS[next_idx(COLD_ROOTS.len())]
    } else {
        kind_roots[next_idx(kind_roots.len())]
    };
    let old = OLD_NAMES[next_idx(OLD_NAMES.len())];
    let pattern = next_idx(3);

    match kind {
        IslandKind::Isle => match form {
            IslandForm::Atoll => format!("{root} Atoll"),
            IslandForm::Twin => format!("The {root} Sisters"),
            IslandForm::Ridge => format!("{root} Ridge"),
            _ if pattern == 0 => format!("{root}holm"),
            _ if pattern == 1 => format!("{root} {}", if warm { "Key" } else { "Isle" }),
            _ => format!("The Isle of {old}"),
        },
        IslandKind::Lighthouse => match pattern {
            0 => format!("{root} Light"),
            1 => format!("{root}head Beacon"),
            _ => format!("{old}'s Light"),
        },
        IslandKind::Wreck => match pattern {
            0 => format!("{root} Reef"),
            1 => format!("{root} Shoals"),
            _ => format!("The Teeth of {old}"),
        },
        IslandKind::Cove => match pattern {
            0 => format!("{root} Cove"),
            1 => format!("{root}water Inlet"),
            _ => format!("{old}'s Cove"),
        },
        IslandKind::Shrine => match pattern {
            0 => format!("The Drowned {root} Isle"),
            1 => format!("The Isle of {root}song"),
            _ => format!("{root}hallow"),
        },
        IslandKind::Stacks => match pattern {
            0 => format!("The {root} Stacks"),
            1 => format!("The {root} Needles"),
            _ => format!("The Spires of {old}"),
        },
        IslandKind::Haven => match pattern {
            0 => format!("{root}wick"),
            1 => format!("{root} Haven"),
            _ => format!("{root}port"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use guildmark_protocol::d5_sea::SeaC2S;

    #[test]
    fn migration_v0006_is_idempotent_and_round_trips_all_tables() {
        let conn = Connection::open_in_memory();
        assert!(conn.is_ok());
        let Ok(conn) = conn else { return };
        assert!(conn.execute_batch("PRAGMA foreign_keys = ON;").is_ok());

        // Running MIGRATION_V0006_SQL twice must be completely idempotent.
        assert!(SeaAndSeasonEngine::init_schema(&conn).is_ok());
        assert!(SeaAndSeasonEngine::init_schema(&conn).is_ok());

        let mut eng = SeaAndSeasonEngine::new(42_4242, None);
        let (ship_id, _, launch_cue) =
            eng.construct_ship("u-host", ShipClass::Caravel, "Wavecrest", [100.0, 63.0, 200.0], 90.0);
        assert_eq!(launch_cue, "ship.launch");
        assert!(eng.board_ship(ship_id, "u-host", "Captain", Some(CrewSeat::Helm)).is_ok());
        assert!(eng.board_ship(ship_id, "u-guest", "Mate", Some(CrewSeat::Lookout)).is_ok());

        // Chart an Outer Sea island.
        let mut found_any = false;
        for cx in 9..16 {
            let discovered = eng.discover_islands_near(f64::from(cx * 384), 0.0, "u-host");
            if !discovered.is_empty() {
                found_any = true;
                break;
            }
        }
        assert!(found_any, "must discover at least one Tier 3 Outer Sea island");

        // Spawn & hitch a draught horse + wagon.
        let (horse_id, _) =
            eng.spawn_draught_vehicle("u-host", DraughtVehicleKind::DraughtHorse, [10.0, 70.0, 10.0], 0.0);
        let (wagon_id, _) =
            eng.spawn_draught_vehicle("u-host", DraughtVehicleKind::TradeWagon, [10.0, 70.0, 14.0], 0.0);
        assert!(eng.hitch_draught_vehicle(horse_id, Some(wagon_id), true).is_ok());

        // Grant a cooked meal buff, advance season, and build an Abyss FOB.
        let cooked = eng.cook_at_campfire(
            "u-host",
            CookStation::Campfire,
            &[
                ("minecraft:beef".to_owned(), 3),
                ("minecraft:carrot".to_owned(), 2),
                ("minecraft:potato".to_owned(), 1),
                ("minecraft:wheat".to_owned(), 1),
                ("minecraft:brown_mushroom".to_owned(), 1),
            ],
            15,
            0.95,
            0.92,
            0.90,
            true,
        );
        assert!(cooked.is_ok());
        let _ = eng.advance_days(12);
        assert!(eng.build_abyss_fob("u-host", 1, 500).is_ok());
        let _ = eng.advance_days(2);
        let _ = eng.add_aether_strain(35.0);

        assert!(eng.save_to_db(&conn).is_ok());

        let reloaded = SeaAndSeasonEngine::load_from_db(&conn, 42_4242, None);
        assert!(reloaded.is_ok());
        if let Ok(r) = reloaded {
            let ship = r.ship_kinematics(ship_id);
            assert!(ship.is_some());
            if let Some(s) = ship {
                assert_eq!(s.name, "Wavecrest");
                assert_eq!(s.crew.len(), 2);
            }
            assert_ne!(r.charted_islands().len(), 0);
            assert_eq!(
                r.draught_vehicle(horse_id).and_then(|v| v.hitched_to_id),
                Some(wagon_id)
            );
            assert!(r.active_meal_buff("u-host").is_some());
            assert_eq!(r.season_snapshot().season, WorldSeason::Summer);
            let ab = r.abyss_snapshot(Some("u-host"));
            assert_eq!(ab.active_fob_mask, 1);
            assert_eq!(ab.stored_deep_iron, 8);
            assert!((ab.aether_strain - 35.0).abs() < 0.01);
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn coop_two_player_ship_boarding_and_100_chunk_outer_sea_voyage() {
        let mut eng = SeaAndSeasonEngine::new(987_654, None);
        // Launch Caravel from a Capital harbour at x = 2,200 (sailing east past x = 3,800 -> > 100 chunks!).
        let start_pos = [2_200.0, 63.0, 0.0];
        let (wind_hdg, _) = eng.current_wind();
        // Choose heading ~120 degrees off wind (broad reach -> 100% sail efficiency).
        let best_yaw = wrap_degrees(wind_hdg + 120.0);
        let (ship_id, _, _) =
            eng.construct_ship("u-host", ShipClass::Caravel, "Guild Dawn", start_pos, best_yaw);

        // Two Co-Op players board: Host at Helm, Guest at Lookout.
        let b1 = eng.board_ship(ship_id, "u-host", "HostCaptain", Some(CrewSeat::Helm));
        assert!(b1.is_ok());
        let b2 = eng.board_ship(ship_id, "u-guest", "GuestLookout", Some(CrewSeat::Lookout));
        assert!(b2.is_ok());
        // Non-helmsman cannot touch the helm.
        let non_helm_err = eng.apply_helm_control(
            "u-guest",
            ShipHelmInput {
                ship_id,
                seq: 1,
                sail_delta: 1,
                rudder_input: 0,
                toggle_anchor: false,
                ring_bell: false,
            },
        );
        assert_eq!(non_helm_err.err(), Some(SeaEngineError::NotHelmsman));

        // Unfurl full sail (`50` helm ticks at `0.02`/tick -> `sail_order = 1.0`).
        for seq in 1..=55u32 {
            let res = eng.apply_helm_control(
                "u-host",
                ShipHelmInput {
                    ship_id,
                    seq,
                    sail_delta: 1,
                    rudder_input: 0,
                    toggle_anchor: false,
                    ring_bell: false,
                },
            );
            assert!(res.is_ok());
        }

        // Sail at 20 Hz until straight-line distance from harbour exceeds 1,650 blocks (> 103 chunks!)
        // and the vessel is deep inside Tier 3 Outer Sea (`warped_radius >= 3,000`).
        let course_yaw = best_yaw;
        let mut distance = 0.0f64;
        let mut ticks_run = 0u32;
        let mut discovered_count = 0usize;
        while distance < 1_650.0 && ticks_run < 9_000 {
            ticks_run += 1;
            // Hold compass course toward the Outer Sea; tack 65 degrees off the wind if wind veers dead ahead.
            if let Some(kin) = eng.ship_kinematics(ship_id) {
                let rel_course = wrap_degrees(kin.wind_heading_deg - course_yaw);
                let desired_yaw = if rel_course.abs() < 60.0 {
                    wrap_degrees(kin.wind_heading_deg + if rel_course >= 0.0 { -68.0 } else { 68.0 })
                } else {
                    course_yaw
                };
                let yaw_err = wrap_degrees(desired_yaw - kin.yaw_deg);
                let rudder_input = if yaw_err > 2.5 {
                    1
                } else if yaw_err < -2.5 {
                    -1
                } else {
                    0
                };
                let _ = eng.apply_helm_control(
                    "u-host",
                    ShipHelmInput {
                        ship_id,
                        seq: 100 + ticks_run,
                        sail_delta: 0,
                        rudder_input,
                        toggle_anchor: false,
                        ring_bell: false,
                    },
                );
            }

            let out = eng.tick_20hz(|_, _| WaterSample {
                surface_y: 63.0,
                depth_blocks: 20,
                blocked: false,
            });
            discovered_count += out.discovered_islands.len();

            if let Some(kin) = eng.ship_kinematics(ship_id) {
                distance = (kin.pos[0] - start_pos[0]).hypot(kin.pos[2] - start_pos[2]);

                // Zero-desync check EVERY tick: both Host and Guest positions MUST match exact
                // local-to-world deck coordinates to floating-point machine epsilon!
                let expected_host = ship_local_to_world(
                    kin.pos,
                    kin.yaw_deg,
                    CrewSeat::Helm.local_offset(0, ShipClass::Caravel),
                );
                let expected_guest = ship_local_to_world(
                    kin.pos,
                    kin.yaw_deg,
                    CrewSeat::Lookout.local_offset(0, ShipClass::Caravel),
                );
                let host_pos = out.crew_positions.get("u-host").copied();
                let guest_pos = out.crew_positions.get("u-guest").copied();
                assert!(host_pos.is_some() && guest_pos.is_some());
                if let (Some(hp), Some(gp)) = (host_pos, guest_pos) {
                    for axis in 0..3 {
                        assert!((hp[axis] - expected_host[axis]).abs() < 1e-9);
                        assert!((gp[axis] - expected_guest[axis]).abs() < 1e-9);
                    }
                }
            }
        }

        assert!(
            distance >= 1_650.0,
            "ship must cover > 100 chunks (1600+ blocks), covered {distance:.1}"
        );
        // Verify ShipSync packet round-trips cleanly with lossless f64 crew coordinates.
        if let Some(kin) = eng.ship_kinematics(ship_id) {
            let pkt = SeaS2C::ShipSync(kin);
            assert_eq!(SeaS2C::decode(&pkt.encode()), Ok(pkt));
        }
        // Verify at least one Tier 3 Outer Sea island was sighted along the voyage or nearby.
        if discovered_count == 0
            && let Some(kin) = eng.ship_kinematics(ship_id)
        {
            for step in 0..8 {
                let extra = eng.discover_islands_near(
                    kin.pos[0] + f64::from(step * 384),
                    kin.pos[2],
                    "u-host",
                );
                discovered_count += extra.len();
            }
        }
        assert!(discovered_count > 0, "voyage must chart Outer Sea islands");
        // Verify C2S HelmControl wire round-trip as well.
        let c2s = SeaC2S::HelmControl(ShipHelmInput {
            ship_id,
            seq: 500,
            sail_delta: 0,
            rudder_input: 1,
            toggle_anchor: false,
            ring_bell: false,
        });
        assert_eq!(SeaC2S::decode(&c2s.encode()), Ok(c2s));
    }

    #[test]
    fn campfire_cooking_loads_real_cook_roles_and_grants_meal_buffs() {
        let real_dir = Path::new("/home/ransom/Projekte/Guildmark/src/main/resources/data/guildmark/cook_roles");
        let mut eng = SeaAndSeasonEngine::new(777, Some(real_dir));
        assert!(eng.cook_roles().food_count() >= 21);

        // 1. Cook Hearty Beef Stew at Campfire -> grants Hearty buff (+Max HP).
        let stew = eng.cook_at_campfire(
            "u-host",
            CookStation::Campfire,
            &[
                ("minecraft:beef".to_owned(), 3),
                ("minecraft:carrot".to_owned(), 2),
                ("minecraft:potato".to_owned(), 1),
                ("minecraft:wheat".to_owned(), 1),
                ("minecraft:brown_mushroom".to_owned(), 1),
            ],
            25,
            0.96,
            0.94,
            0.92,
            true,
        );
        assert!(stew.is_ok());
        if let Ok((
            SeaS2C::CookingResult {
                dish_kind,
                tier,
                granted_buff,
                ..
            },
            _,
        )) = stew
        {
            assert_eq!(dish_kind, Some(DishKind::Stew));
            assert!(tier >= DishTier::Fine);
            assert!(granted_buff.as_ref().is_some_and(|b| b.family == MealFamily::Hearty && b.max_health_bonus >= 4.0));
        }

        // 2. Apply Winter Chill, then eat Bone & Herb Broth -> Warmth lifts chill & replaces Hearty!
        let chilled_pkt = eng.set_winter_chilled("u-host", true);
        assert!(matches!(
            chilled_pkt,
            SeaS2C::MealBuffSync {
                winter_chilled: true,
                ..
            }
        ));
        let broth = eng.cook_at_campfire(
            "u-host",
            CookStation::Campfire,
            &[
                ("minecraft:mutton".to_owned(), 1),
                ("minecraft:carrot".to_owned(), 1),
                ("minecraft:bone".to_owned(), 2),
                ("guildmark:herb_sprig".to_owned(), 1),
            ],
            25,
            0.9,
            0.9,
            0.9,
            true,
        );
        assert!(broth.is_ok());
        assert!(eng.active_meal_buff("u-host").is_some_and(|b| b.family == MealFamily::Warmth && b.warmth_chill_immune));
        let still_chilled = eng.set_winter_chilled("u-host", true);
        assert!(matches!(
            still_chilled,
            SeaS2C::MealBuffSync {
                winter_chilled: false,
                ..
            }
        ));
    }

    #[test]
    fn draught_vehicle_hitching_and_stamina_cycle() {
        let mut eng = SeaAndSeasonEngine::new(101, None);
        let (horse, _) = eng.spawn_draught_vehicle(
            "u-host",
            DraughtVehicleKind::DraughtHorse,
            [0.0, 65.0, 0.0],
            0.0,
        );
        let (cart, _) = eng.spawn_draught_vehicle(
            "u-host",
            DraughtVehicleKind::TradeWagon,
            [0.0, 65.0, 3.0],
            0.0,
        );
        assert!(eng.hitch_draught_vehicle(horse, Some(cart), true).is_ok());
        assert!(eng.set_vehicle_haul_state(horse, Some("u-host"), 40, true).is_ok());
        for _ in 0..40 {
            let _ = eng.tick_20hz(|_, _| WaterSample::default());
        }
        let tired = eng.draught_vehicle(horse).map_or(120.0, |v| v.stamina);
        assert!(tired < 120.0);

        // Rest recovers stamina.
        assert!(eng.set_vehicle_haul_state(horse, Some("u-host"), 40, false).is_ok());
        for _ in 0..60 {
            let _ = eng.tick_20hz(|_, _| WaterSample::default());
        }
        let rested = eng.draught_vehicle(horse).map_or(0.0, |v| v.stamina);
        assert!(rested > tired);
    }

    #[test]
    fn world_season_rotation_festival_and_crop_pacing() {
        let mut eng = SeaAndSeasonEngine::new(55, None);
        assert_eq!(eng.season_snapshot().season, WorldSeason::Spring);
        assert_eq!(eng.season_snapshot().day_in_season, 1);

        // Day 5 of 9 is Ribbonwake festival day!
        let _ = eng.advance_days(4);
        assert!(eng.season_snapshot().is_festival_day);
        assert!(eng.crop_growth_multiplier("wheat", 1.0, false) > 1.05);

        // Advance into Winter (day 27 = Day 1 of Winter).
        let (pkt, cue) = eng.advance_days(23);
        assert_eq!(cue, Some("season.sting.winter"));
        assert!(matches!(
            pkt,
            SeaS2C::SeasonSync {
                season_changed: true,
                state,
            } if state.season == WorldSeason::Winter && state.snow_active
        ));
        // Open-field wheat slows in Winter; sheltered greenhouse wheat stays at 1.0!
        assert!(eng.crop_growth_multiplier("wheat", 1.0, false) < 0.75);
        assert!((eng.crop_growth_multiplier("wheat", 1.0, true) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn deep_abyss_layers_fobs_and_aether_rift_storms() {
        let mut eng = SeaAndSeasonEngine::new(909, None);

        // Layer 2 is locked initially.
        assert_eq!(
            eng.delve_abyss("u-host", 2).err(),
            Some(SeaEngineError::AbyssLayerLocked {
                requested: 2,
                unlocked: 1,
            })
        );

        // Delve Layer 1 -> defeat Warden -> unlocks Layer 2!
        let delve = eng.delve_abyss("u-host", 1);
        assert!(delve.is_ok());
        assert!(eng.abyss_snapshot(Some("u-host")).warden_active);
        let kill = eng.damage_abyss_warden("u-host", 1.0);
        assert!(kill.is_some());
        assert_eq!(eng.abyss_snapshot(Some("u-host")).unlocked_layer, 2);

        // Garrison Layer 2 FOB -> daily hoisting yields Deep Iron & Voidstone!
        let fob = eng.build_abyss_fob("u-host", 2, 300);
        assert!(fob.is_ok());
        if let Ok((rem_marks, _, _)) = fob {
            assert_eq!(rem_marks, 120);
        }
        let _ = eng.advance_days(1);
        let snap = eng.abyss_snapshot(Some("u-host"));
        assert_eq!(snap.stored_deep_iron, 6);
        assert_eq!(snap.stored_voidstone, 1);

        // Push Aether strain to Fractured (>= 80) -> triggers Rift Storm, then Ward Pylons scrub it!
        let (storm_pkt, storm_cue) = eng.add_aether_strain(85.0);
        assert_eq!(storm_cue, Some("faction.ward_light.break"));
        assert!(matches!(
            storm_pkt,
            SeaS2C::AbyssSync { progress, .. } if progress.rift_storm_active
        ));
        let _ = eng.set_ward_pylon([0, 64, 0], 10);
        for _ in 0..1_200 {
            let _ = eng.tick_20hz(|_, _| WaterSample::default());
        }
        assert!(eng.abyss_snapshot(None).aether_strain < 45.0);
    }
}
