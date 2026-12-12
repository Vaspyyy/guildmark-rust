//! Canonical Slice D5 wire protocol (`guildmark:sea`) for constructible & sailable ships,
//! multi-player Co-Op crew boarding & synchronized kinematics, Tier 3 Outer Sea archipelagos
//! and uncharted islands, draught horse/cart vehicles, campfire cooking & meal buffs,
//! world seasons, and Deep Abyss / Aether progression.
//!
//! Ported directly from the frozen Guildmark Kotlin oracle (`ship/`, `sea/`, `island/`,
//! `vehicle/`, `cooking/`, `season/`, `abyss/`, `aether/`) with exact shared sailing
//! aerodynamics and crew deck-offset math so server and clients stay in lockstep across
//! 100+ chunk voyages.

use std::f64::consts::TAU;

use crate::{Reader, WireError, Writer};

/// Maximum crew members synchronized on one vessel (`Galleon` max is 12).
pub const MAX_SHIP_CREW: usize = 16;

/// Maximum charted islands sent in a single `ChartedIslandsSync` packet.
pub const MAX_CHARTED_ISLANDS: usize = 256;

/// Maximum ingredient stacks submitted in a single `CookAtCampfire` request.
pub const MAX_COOK_INGREDIENTS: usize = 16;

/// Maximum standard recipe ingredients per recipe descriptor.
pub const MAX_RECIPE_BILL_ITEMS: usize = 12;

/// Knots per blocks/tick (`Wind.kt::knots`: `blocks_per_tick * 20.0 / 0.5144`).
pub const KNOTS_PER_BLOCKS_PER_TICK: f32 = 20.0 / 0.5144;

/// Dead-zone half-angle off the bow in degrees where square sails luff (`Sailing.kt::NO_GO`).
pub const SAIL_NO_GO_ANGLE_DEG: f32 = 45.0;

/// Default season duration in calendar days (`Seasons.kt::DEFAULT_LENGTH`).
pub const DEFAULT_SEASON_LENGTH_DAYS: u16 = 9;

/// Minecraft Overworld day duration in 20 Hz ticks.
pub const TICKS_PER_DAY: u64 = 24_000;

/// Outer Sea progression ring radius in blocks (`guildmark_world::TIER2_RADIUS`).
pub const OUTER_SEA_MIN_RADIUS: f32 = 3_000.0;

/// Base wind compass bearing in degrees (`Wind.kt::BASE`).
const WIND_BASE_DEG: f64 = 215.0;

// ── Shared Oracle Wind, Sailing & Deck Frame Math ────────────────────────────────────────────────

/// Wraps an angle in degrees into `[-180.0, 180.0)` matching Minecraft's `Mth.wrapDegrees`.
#[must_use]
pub fn wrap_degrees(deg: f32) -> f32 {
    let mut wrapped = (deg + 180.0).rem_euclid(360.0) - 180.0;
    if wrapped < -180.0 {
        wrapped += 360.0;
    }
    wrapped
}

/// Deterministic wind direction in degrees (Minecraft yaw you face to look into the wind;
/// exact port of `Wind.kt::from`).
#[must_use]
pub fn wind_from_deg(world_tick: f64) -> f32 {
    let drift = 150.0 * (world_tick / 9_100.0 * TAU + 1.3).sin()
        + 95.0 * (world_tick / 23_300.0 * TAU + 0.4).sin()
        + 70.0 * (world_tick / 61_700.0 * TAU + 2.2).sin()
        + 12.0 * (world_tick / 1_300.0 * TAU + 5.1).sin();
    wrap_degrees((WIND_BASE_DEG + drift) as f32)
}

/// Deterministic wind strength in `[0.12, 1.0]` including weather stiffening and gusts
/// (exact port of `Wind.kt::strength`).
#[must_use]
pub fn wind_strength(world_tick: f64, rain_level: f32, thunder_level: f32) -> f32 {
    let calm = 0.5
        + 0.17 * (world_tick / 7_300.0 * TAU + 0.7).sin()
        + 0.08 * (world_tick / 1_900.0 * TAU + 2.9).sin();
    let gust_wave = (world_tick / 97.0 * TAU).sin() * (world_tick / 41.0 * TAU + 1.0).sin();
    let gust = 0.06 * gust_wave * (world_tick / 600.0 * TAU).sin().abs();
    let weather =
        0.22 * rain_level.clamp(0.0, 1.0) + 0.25 * thunder_level.clamp(0.0, 1.0);
    ((calm + gust) as f32 + weather).clamp(0.12, 1.0)
}

/// Smoothstep helper matching `Sailing.kt::smoothstep`.
#[must_use]
pub fn sail_smoothstep(from: f32, to: f32, x: f32) -> f32 {
    let denom = to - from;
    if denom.abs() < 1e-6 {
        return if x >= to { 1.0 } else { 0.0 };
    }
    let t = ((x - from) / denom).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Square-rigged sail aerodynamic drive efficiency in `[0.0, 1.0]` as a function of
/// wind angle off the bow (`Sailing.kt::efficiency`).
#[must_use]
pub fn sail_efficiency(rel_wind_deg: f32) -> f32 {
    const OFF: [f32; 7] = [0.0, SAIL_NO_GO_ANGLE_DEG, 60.0, 80.0, 110.0, 150.0, 180.0];
    const DRIVE: [f32; 7] = [0.0, 0.0, 0.4, 0.8, 1.0, 1.0, 0.9];

    let off = rel_wind_deg.abs().min(180.0);
    for i in 1..OFF.len() {
        if off <= OFF[i] {
            let t = (off - OFF[i - 1]) / (OFF[i] - OFF[i - 1]);
            return DRIVE[i - 1] + (DRIVE[i] - DRIVE[i - 1]) * t;
        }
    }
    DRIVE[DRIVE.len() - 1]
}

/// Target forward speed in blocks/tick given relative wind, deployed sail trim, wind strength,
/// and the ship class maximum speed (`Sailing.kt::speed`).
#[must_use]
pub fn sail_target_speed(
    rel_wind_deg: f32,
    sail_trim: f32,
    wind_strength: f32,
    class_max_speed: f32,
) -> f64 {
    f64::from(class_max_speed)
        * f64::from(sail_trim.clamp(0.0, 1.0))
        * f64::from(sail_efficiency(rel_wind_deg))
        * (0.5 + 0.75 * f64::from(wind_strength.clamp(0.12, 1.0)))
}

/// Yard brace angle in degrees (`Sailing.kt::brace`).
#[must_use]
pub fn sail_yard_brace_deg(rel_wind_deg: f32) -> f32 {
    let turn = ((180.0 - rel_wind_deg.abs()) * 0.42).clamp(0.0, 50.0);
    if rel_wind_deg >= 0.0 { turn } else { -turn }
}

/// Sail belly fill in `[-1.0, 1.0]` (`Sailing.kt::fill`).
#[must_use]
pub fn sail_fill(rel_wind_deg: f32, sail_trim: f32, wind_strength: f32) -> f32 {
    let off = rel_wind_deg.abs();
    let wind = 0.35 + 0.65 * wind_strength.clamp(0.0, 1.0);
    if off < 30.0 {
        -sail_trim * (0.3 + 0.5 * wind_strength) * (1.0 - off / 30.0)
    } else {
        sail_trim * wind * sail_efficiency(rel_wind_deg)
    }
}

/// Sail luffing intensity in `[0.0, 1.0]` (`Sailing.kt::luff`).
#[must_use]
pub fn sail_luff(rel_wind_deg: f32, sail_trim: f32) -> f32 {
    sail_trim * (1.0 - sail_smoothstep(38.0, 60.0, rel_wind_deg.abs()))
}

/// Wind-induced heel angle in degrees (`Sailing.kt::heel`).
#[must_use]
pub fn sail_heel_deg(rel_wind_deg: f32, fill: f32, wind_strength: f32) -> f32 {
    7.0 * fill.max(0.0) * rel_wind_deg.to_radians().sin() * (0.5 + 0.5 * wind_strength)
}

/// Converts speed in blocks/tick to nautical knots (`Wind.kt::knots`).
#[must_use]
pub fn speed_to_knots(blocks_per_tick: f32) -> f32 {
    blocks_per_tick.abs() * KNOTS_PER_BLOCKS_PER_TICK
}

/// Unit horizontal forward vector `(fx, fz)` for a Minecraft yaw (`0 = +Z`, `90 = -X`;
/// matches `Cog.kt::forwardX/forwardZ`).
#[must_use]
pub fn ship_forward_xz(yaw_deg: f32) -> (f64, f64) {
    let rad = f64::from(yaw_deg).to_radians();
    (-rad.sin(), rad.cos())
}

/// Unit horizontal starboard (right-hand) vector `(rx, rz)` for a Minecraft yaw
/// (matches `Cog.kt::rightX/rightZ`).
#[must_use]
pub fn ship_right_xz(yaw_deg: f32) -> (f64, f64) {
    let rad = f64::from(yaw_deg).to_radians();
    (-rad.cos(), -rad.sin())
}

/// Transforms a ship-local point `(starboard_x, up_y, forward_z)` into world coordinates
/// (matches `Cog.kt::localToWorld`).
#[must_use]
pub fn ship_local_to_world(ship_pos: [f64; 3], yaw_deg: f32, local: [f64; 3]) -> [f64; 3] {
    let (fx, fz) = ship_forward_xz(yaw_deg);
    let (rx, rz) = ship_right_xz(yaw_deg);
    [
        ship_pos[0] + rx * local[0] + fx * local[2],
        ship_pos[1] + local[1],
        ship_pos[2] + rz * local[0] + fz * local[2],
    ]
}

// ── 1. Constructible & Sailable Ships ────────────────────────────────────────────────────────────

/// Constructible ship hull archetypes available in Guildmark Fusion Slice D5.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ShipClass {
    /// Nimble 2-crew coastal skiff for harbours and estuaries.
    Skiff = 1,
    /// Balanced 5-crew Cog/Caravel matching Guildmark's canonical `Cog.kt`.
    Caravel = 2,
    /// Fast shallow-draft 8-crew Outer Sea raider & explorer.
    Longship = 3,
    /// Heavy 12-crew flagship with deep hold capacity.
    Galleon = 4,
}

/// Immutable hull, crew, speed, and draft specification for a [`ShipClass`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShipClassSpec {
    pub class: ShipClass,
    pub key: &'static str,
    pub display_name: &'static str,
    pub max_crew: u8,
    pub cargo_slots: u8,
    pub max_hull: f32,
    /// Peak sailing speed in blocks/tick at full sail on a quartering moderate wind.
    pub max_speed_bpt: f32,
    /// Rudder turn-rate multiplier relative to the baseline `Caravel` (`Cog.kt`).
    pub turn_rate_mult: f32,
    /// Minimum water depth in blocks before keel drag damps speed.
    pub min_draft_blocks: u8,
    /// Deck scale factor applied to seat local offsets.
    pub deck_scale: f64,
}

static SPEC_SKIFF: ShipClassSpec = ShipClassSpec {
    class: ShipClass::Skiff,
    key: "skiff",
    display_name: "Harbour Skiff",
    max_crew: 2,
    cargo_slots: 9,
    max_hull: 60.0,
    max_speed_bpt: 0.32,
    turn_rate_mult: 1.35,
    min_draft_blocks: 1,
    deck_scale: 0.75,
};

static SPEC_CARAVEL: ShipClassSpec = ShipClassSpec {
    class: ShipClass::Caravel,
    key: "caravel",
    display_name: "Guild Caravel",
    max_crew: 5,
    cargo_slots: 27,
    max_hull: 100.0,
    max_speed_bpt: 0.36,
    turn_rate_mult: 1.0,
    min_draft_blocks: 2,
    deck_scale: 1.0,
};

static SPEC_LONGSHIP: ShipClassSpec = ShipClassSpec {
    class: ShipClass::Longship,
    key: "longship",
    display_name: "Sea Longship",
    max_crew: 8,
    cargo_slots: 27,
    max_hull: 120.0,
    max_speed_bpt: 0.44,
    turn_rate_mult: 1.15,
    min_draft_blocks: 2,
    deck_scale: 1.15,
};

static SPEC_GALLEON: ShipClassSpec = ShipClassSpec {
    class: ShipClass::Galleon,
    key: "galleon",
    display_name: "Sovereign Galleon",
    max_crew: 12,
    cargo_slots: 54,
    max_hull: 200.0,
    max_speed_bpt: 0.39,
    turn_rate_mult: 0.72,
    min_draft_blocks: 4,
    deck_scale: 1.4,
};

impl ShipClass {
    /// All four ship classes in progression order.
    pub const ALL: [Self; 4] = [Self::Skiff, Self::Caravel, Self::Longship, Self::Galleon];

    /// Parses a wire tag byte into a [`ShipClass`].
    pub fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Skiff),
            2 => Ok(Self::Caravel),
            3 => Ok(Self::Longship),
            4 => Ok(Self::Galleon),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Parses a canonical lowercase database key into a [`ShipClass`].
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "skiff" => Some(Self::Skiff),
            "caravel" | "cog" => Some(Self::Caravel),
            "longship" => Some(Self::Longship),
            "galleon" => Some(Self::Galleon),
            _ => None,
        }
    }

    /// Static specification for this ship class.
    #[must_use]
    pub const fn spec(self) -> &'static ShipClassSpec {
        match self {
            Self::Skiff => &SPEC_SKIFF,
            Self::Caravel => &SPEC_CARAVEL,
            Self::Longship => &SPEC_LONGSHIP,
            Self::Galleon => &SPEC_GALLEON,
        }
    }
}

/// Crew station role aboard a sailing ship (`CogStation.kt` expanded for multi-class vessels).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CrewSeat {
    /// Stern wheel & halyard control (at most 1 player per vessel).
    Helm = 1,
    /// Bow lookout station with widest horizon sightline (at most 1 player per vessel).
    Lookout = 2,
    /// Port & starboard deck benches for Co-Op crewmates.
    Crew = 3,
    /// Stern locker & hold tender station.
    Cargo = 4,
}

impl CrewSeat {
    /// Parses a wire tag byte into a [`CrewSeat`].
    pub fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Helm),
            2 => Ok(Self::Lookout),
            3 => Ok(Self::Crew),
            4 => Ok(Self::Cargo),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Canonical lowercase key stored in SQLite (`ship_crew.seat`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Helm => "helm",
            Self::Lookout => "lookout",
            Self::Crew => "crew",
            Self::Cargo => "cargo",
        }
    }

    /// Parses a database key into a [`CrewSeat`].
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "helm" => Some(Self::Helm),
            "lookout" => Some(Self::Lookout),
            "crew" => Some(Self::Crew),
            "cargo" => Some(Self::Cargo),
            _ => None,
        }
    }

    /// Human-readable HUD station name.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Helm => "Helm",
            Self::Lookout => "Lookout",
            Self::Crew => "Deck Crew",
            Self::Cargo => "Hold Tender",
        }
    }

    /// Exact ship-local offset `(starboard_x, up_y, forward_z)` matching `CogStation.kt`
    /// scaled smoothly for each [`ShipClass`].
    #[must_use]
    pub fn local_offset(self, seat_slot: u8, ship_class: ShipClass) -> [f64; 3] {
        let scale = ship_class.spec().deck_scale;
        let base = match self {
            Self::Helm => [0.0, 1.875, -3.375],
            Self::Lookout => [0.0, 1.25, 3.5],
            Self::Cargo => [0.875, 2.25, -4.0],
            Self::Crew => {
                let side = if seat_slot.is_multiple_of(2) {
                    0.875
                } else {
                    -0.875
                };
                let row = f64::from(seat_slot / 2) * 1.05;
                [side, 1.1875, -0.375 + row]
            }
        };
        [base[0] * scale, base[1], base[2] * scale]
    }
}

/// One boarded crew member synchronized aboard a ship.
#[derive(Clone, Debug, PartialEq)]
pub struct ShipCrewMember {
    pub player_uuid: String,
    pub username: String,
    pub seat: CrewSeat,
    pub seat_slot: u8,
    /// Server-authoritative passenger world coordinates computed from ship pose & deck offset.
    pub world_pos: [f64; 3],
}

/// Authoritative ship kinematics & crew roster broadcast at 20 Hz over `guildmark:sea`.
#[derive(Clone, Debug, PartialEq)]
pub struct ShipKinematics {
    pub ship_id: u64,
    pub ship_class: ShipClass,
    pub name: String,
    pub owner_uuid: String,
    pub tick: u64,
    pub pos: [f64; 3],
    pub yaw_deg: f32,
    pub yaw_rate_deg: f32,
    pub vel: [f32; 3],
    pub speed_bpt: f32,
    pub sail_order: f32,
    pub sail_trim: f32,
    pub rudder: f32,
    pub wind_heading_deg: f32,
    pub wind_speed: f32,
    pub hull: f32,
    pub max_hull: f32,
    pub anchored: bool,
    pub docked: bool,
    pub held_by_monster: bool,
    pub has_figurehead: bool,
    pub crew: Vec<ShipCrewMember>,
}

/// Client helmsman input command (`SeaC2S::HelmControl`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShipHelmInput {
    pub ship_id: u64,
    pub seq: u32,
    /// Sail adjustment: `-1` haul up / furl, `0` hold, `+1` let down / unfurl.
    pub sail_delta: i8,
    /// Rudder command: `-1` port, `0` amidships, `+1` starboard.
    pub rudder_input: i8,
    /// Toggle anchor drop/weigh.
    pub toggle_anchor: bool,
    /// Strike the ship's brass bell.
    pub ring_bell: bool,
}

// ── 2. Tier 3 Outer Sea Archipelagos & Islands ───────────────────────────────────────────────────

/// Landmark archetype on an Outer Sea island (`IslandSpec.kt::IslandKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum IslandKind {
    Isle = 1,
    Lighthouse = 2,
    Wreck = 3,
    Cove = 4,
    Shrine = 5,
    Stacks = 6,
    Haven = 7,
}

impl IslandKind {
    /// Parses a wire tag byte into an [`IslandKind`].
    pub fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Isle),
            2 => Ok(Self::Lighthouse),
            3 => Ok(Self::Wreck),
            4 => Ok(Self::Cove),
            5 => Ok(Self::Shrine),
            6 => Ok(Self::Stacks),
            7 => Ok(Self::Haven),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Canonical lowercase key persisted in `charted_islands.kind`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Isle => "isle",
            Self::Lighthouse => "lighthouse",
            Self::Wreck => "wreck",
            Self::Cove => "cove",
            Self::Shrine => "shrine",
            Self::Stacks => "stacks",
            Self::Haven => "haven",
        }
    }

    /// Parses a canonical key into an [`IslandKind`].
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "isle" => Some(Self::Isle),
            "lighthouse" => Some(Self::Lighthouse),
            "wreck" => Some(Self::Wreck),
            "cove" => Some(Self::Cove),
            "shrine" => Some(Self::Shrine),
            "stacks" => Some(Self::Stacks),
            "haven" => Some(Self::Haven),
            _ => None,
        }
    }

    /// Verified `sounds.json` sound event cue played on sighting/discovery.
    #[must_use]
    pub const fn discovery_sfx(self) -> &'static str {
        match self {
            Self::Lighthouse => "island.lighthouse.horn",
            Self::Shrine => "island.shrine.chime",
            Self::Wreck => "island.wreck.bell",
            Self::Isle | Self::Cove | Self::Stacks | Self::Haven => "island.discover",
        }
    }
}

/// Ocean climate band determining island flora & beaches (`IslandSpec.kt::Climate`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum IslandClimate {
    Warm = 1,
    Lukewarm = 2,
    Temperate = 3,
    Cold = 4,
    Frozen = 5,
}

impl IslandClimate {
    /// Parses a wire tag byte into an [`IslandClimate`].
    pub fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Warm),
            2 => Ok(Self::Lukewarm),
            3 => Ok(Self::Temperate),
            4 => Ok(Self::Cold),
            5 => Ok(Self::Frozen),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Canonical lowercase key stored in `charted_islands.climate`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Warm => "warm",
            Self::Lukewarm => "lukewarm",
            Self::Temperate => "temperate",
            Self::Cold => "cold",
            Self::Frozen => "frozen",
        }
    }

    /// Parses a canonical key into an [`IslandClimate`].
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "warm" => Some(Self::Warm),
            "lukewarm" => Some(Self::Lukewarm),
            "temperate" => Some(Self::Temperate),
            "cold" => Some(Self::Cold),
            "frozen" => Some(Self::Frozen),
            _ => None,
        }
    }
}

/// Island landform silhouette (`IslandSpec.kt::Form`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum IslandForm {
    Blob = 1,
    Ridge = 2,
    Twin = 3,
    Atoll = 4,
    Stacks = 5,
    Reef = 6,
    Cove = 7,
    Bay = 8,
}

impl IslandForm {
    /// Parses a wire tag byte into an [`IslandForm`].
    pub fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Blob),
            2 => Ok(Self::Ridge),
            3 => Ok(Self::Twin),
            4 => Ok(Self::Atoll),
            5 => Ok(Self::Stacks),
            6 => Ok(Self::Reef),
            7 => Ok(Self::Cove),
            8 => Ok(Self::Bay),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Canonical lowercase key stored in `charted_islands.form`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Blob => "blob",
            Self::Ridge => "ridge",
            Self::Twin => "twin",
            Self::Atoll => "atoll",
            Self::Stacks => "stacks",
            Self::Reef => "reef",
            Self::Cove => "cove",
            Self::Bay => "bay",
        }
    }

    /// Parses a canonical key into an [`IslandForm`].
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "blob" => Some(Self::Blob),
            "ridge" => Some(Self::Ridge),
            "twin" => Some(Self::Twin),
            "atoll" => Some(Self::Atoll),
            "stacks" => Some(Self::Stacks),
            "reef" => Some(Self::Reef),
            "cove" => Some(Self::Cove),
            "bay" => Some(Self::Bay),
            _ => None,
        }
    }
}

/// Island cliff rock banding (`IslandSpec.kt::Rock`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum IslandRock {
    Granite = 1,
    Limestone = 2,
    Basalt = 3,
    Slate = 4,
    Sandstone = 5,
}

impl IslandRock {
    /// Parses a wire tag byte into an [`IslandRock`].
    pub fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Granite),
            2 => Ok(Self::Limestone),
            3 => Ok(Self::Basalt),
            4 => Ok(Self::Slate),
            5 => Ok(Self::Sandstone),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Canonical lowercase key stored in `charted_islands.rock`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Granite => "granite",
            Self::Limestone => "limestone",
            Self::Basalt => "basalt",
            Self::Slate => "slate",
            Self::Sandstone => "sandstone",
        }
    }

    /// Parses a canonical key into an [`IslandRock`].
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "granite" => Some(Self::Granite),
            "limestone" => Some(Self::Limestone),
            "basalt" => Some(Self::Basalt),
            "slate" => Some(Self::Slate),
            "sandstone" => Some(Self::Sandstone),
            _ => None,
        }
    }
}

/// Deterministic descriptor for a charted Outer Sea archipelago island.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IslandDescriptor {
    pub island_id: u64,
    pub name: String,
    pub kind: IslandKind,
    pub climate: IslandClimate,
    pub form: IslandForm,
    pub rock: IslandRock,
    pub center_x: i32,
    pub center_z: i32,
    pub sea_level: i32,
    pub radius: u16,
    pub loot_tier: u8,
    pub discovered_by: String,
    pub first_discovery: bool,
}

/// Open-sea threat encounters (`sea/SeaHunts.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SeaEncounterKind {
    /// Hunting pack of Gnashfins circling a ship at night or in foul weather.
    GnashfinPack = 1,
    /// Deep-sea Maelgrasp rising beneath a ship over the Outer Sea abyss.
    Maelgrasp = 2,
    /// Sudden dead calm / eldritch squall slowing sail drive.
    BecalmedSquall = 3,
}

impl SeaEncounterKind {
    /// Parses a wire tag byte into a [`SeaEncounterKind`].
    pub fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::GnashfinPack),
            2 => Ok(Self::Maelgrasp),
            3 => Ok(Self::BecalmedSquall),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Verified `sounds.json` cue for this sea encounter.
    #[must_use]
    pub const fn sfx_cue(self) -> &'static str {
        match self {
            Self::GnashfinPack => "sea.gnashfin.bite",
            Self::Maelgrasp => "sea.maelgrasp.omen",
            Self::BecalmedSquall => "ambience.gust",
        }
    }
}

// ── 3. Draught Horses & Overland/Empire Vehicles ─────────────────────────────────────────────────

/// Draught horse, cart, and Empire vehicle archetypes (`caravan/DraughtHorse.kt`, `vehicle/`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DraughtVehicleKind {
    DraughtHorse = 1,
    Handcart = 2,
    TradeWagon = 3,
    SteamLocomotive = 4,
    Airship = 5,
}

impl DraughtVehicleKind {
    /// Parses a wire tag byte into a [`DraughtVehicleKind`].
    pub fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::DraughtHorse),
            2 => Ok(Self::Handcart),
            3 => Ok(Self::TradeWagon),
            4 => Ok(Self::SteamLocomotive),
            5 => Ok(Self::Airship),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Canonical lowercase database key (`draught_vehicles.kind`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DraughtHorse => "draught_horse",
            Self::Handcart => "handcart",
            Self::TradeWagon => "trade_wagon",
            Self::SteamLocomotive => "steam_locomotive",
            Self::Airship => "airship",
        }
    }

    /// Parses a canonical database key into a [`DraughtVehicleKind`].
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "draught_horse" => Some(Self::DraughtHorse),
            "handcart" => Some(Self::Handcart),
            "trade_wagon" => Some(Self::TradeWagon),
            "steam_locomotive" => Some(Self::SteamLocomotive),
            "airship" => Some(Self::Airship),
            _ => None,
        }
    }

    /// Default stamina pool for this vehicle kind.
    #[must_use]
    pub const fn default_max_stamina(self) -> f32 {
        match self {
            Self::DraughtHorse => 120.0,
            Self::Handcart => 80.0,
            Self::TradeWagon => 140.0,
            Self::SteamLocomotive => 240.0,
            Self::Airship => 200.0,
        }
    }

    /// Default cargo capacity in load units.
    #[must_use]
    pub const fn default_cargo_capacity(self) -> u16 {
        match self {
            Self::DraughtHorse => 40,
            Self::Handcart => 64,
            Self::TradeWagon => 160,
            Self::SteamLocomotive => 320,
            Self::Airship => 120,
        }
    }
}

/// Synchronized state of a draught horse, hitched cart/wagon, or Empire vehicle.
#[derive(Clone, Debug, PartialEq)]
pub struct DraughtVehicleState {
    pub vehicle_id: u64,
    pub kind: DraughtVehicleKind,
    pub owner_uuid: String,
    pub pos: [f64; 3],
    pub yaw_deg: f32,
    pub stamina: f32,
    pub max_stamina: f32,
    pub hitched_to_id: Option<u64>,
    pub driver_uuid: Option<String>,
    pub cargo_weight: u16,
    pub cargo_capacity: u16,
    pub moving: bool,
}

// ── 4. Campfire Cooking (`data/guildmark/cook_roles/` & `cooking/`) ──────────────────────────────

/// The seven ingredient roles from `CookData.kt::Role` and `data/guildmark/cook_roles/base.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CookRole {
    Body = 0,
    Meat = 1,
    Sea = 2,
    Green = 3,
    Sweet = 4,
    Rich = 5,
    Savour = 6,
}

impl CookRole {
    /// All seven roles in canonical oracle index order.
    pub const ALL: [Self; 7] = [
        Self::Body,
        Self::Meat,
        Self::Sea,
        Self::Green,
        Self::Sweet,
        Self::Rich,
        Self::Savour,
    ];

    /// Parses a JSON role key from `cook_roles/*.json`.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "body" => Some(Self::Body),
            "meat" => Some(Self::Meat),
            "sea" => Some(Self::Sea),
            "green" => Some(Self::Green),
            "sweet" => Some(Self::Sweet),
            "rich" => Some(Self::Rich),
            "savour" => Some(Self::Savour),
            _ => None,
        }
    }

    /// Canonical lowercase key matching `cook_roles/base.json`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Body => "body",
            Self::Meat => "meat",
            Self::Sea => "sea",
            Self::Green => "green",
            Self::Sweet => "sweet",
            Self::Rich => "rich",
            Self::Savour => "savour",
        }
    }
}

/// Cooking station where ingredients are prepared (`CookData.kt::Station` + field Campfire).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CookStation {
    Campfire = 1,
    Stewpot = 2,
    Hob = 3,
    Oven = 4,
    Spit = 5,
}

impl CookStation {
    /// Parses a wire tag byte into a [`CookStation`].
    pub fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Campfire),
            2 => Ok(Self::Stewpot),
            3 => Ok(Self::Hob),
            4 => Ok(Self::Oven),
            5 => Ok(Self::Spit),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Human-readable station title.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Campfire => "Campfire",
            Self::Stewpot => "Stewpot",
            Self::Hob => "Hearth Hob",
            Self::Oven => "Stone Oven",
            Self::Spit => "Roasting Spit",
        }
    }
}

/// The four mutually exclusive meal buff families (`CookData.kt::Family`, `Meals.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MealFamily {
    /// Protects against and lifts Winter Chill (`0xE8893C`).
    Warmth = 1,
    /// Raises maximum health (`0xC24B3F`).
    Hearty = 2,
    /// Boosts stamina regeneration, poise, and max stamina (`0x6F9BE0`).
    Steady = 3,
    /// Restores a share of lost hunger points for long voyages (`0xB08A5A`).
    Provisioned = 4,
}

impl MealFamily {
    /// Parses a wire tag byte into a [`MealFamily`].
    pub fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Warmth),
            2 => Ok(Self::Hearty),
            3 => Ok(Self::Steady),
            4 => Ok(Self::Provisioned),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Canonical lowercase key stored in `active_meal_buffs.family`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Warmth => "warmth",
            Self::Hearty => "hearty",
            Self::Steady => "steady",
            Self::Provisioned => "provisioned",
        }
    }

    /// Parses a canonical key into a [`MealFamily`].
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "warmth" => Some(Self::Warmth),
            "hearty" => Some(Self::Hearty),
            "steady" => Some(Self::Steady),
            "provisioned" => Some(Self::Provisioned),
            _ => None,
        }
    }

    /// Display title for the HUD meal buff bar.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Warmth => "Warmth",
            Self::Hearty => "Hearty",
            Self::Steady => "Steady",
            Self::Provisioned => "Provisioned",
        }
    }

    /// Exact RGB tint from `Meals.kt::colour`.
    #[must_use]
    pub const fn accent_rgb(self) -> u32 {
        match self {
            Self::Warmth => 0x00E8_893C,
            Self::Hearty => 0x00C2_4B3F,
            Self::Steady => 0x006F_9BE0,
            Self::Provisioned => 0x00B0_8A5A,
        }
    }
}

/// Dish quality tier (`CookData.kt::Tier`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum DishTier {
    Spoilt = 0,
    Plain = 1,
    Sound = 2,
    Fine = 3,
    Hallmarked = 4,
}

impl DishTier {
    /// Parses a wire tag byte into a [`DishTier`].
    pub fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::Spoilt),
            1 => Ok(Self::Plain),
            2 => Ok(Self::Sound),
            3 => Ok(Self::Fine),
            4 => Ok(Self::Hallmarked),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Maps normalized batch quality `q` in `[0.0, 1.0]` to its tier (`Quality.kt::tier`).
    #[must_use]
    pub fn from_quality(q: f32) -> Self {
        const EDGE: f32 = 1.0e-5;
        if q + EDGE >= 0.90 {
            Self::Hallmarked
        } else if q + EDGE >= 0.74 {
            Self::Fine
        } else if q + EDGE >= 0.52 {
            Self::Sound
        } else if q + EDGE >= 0.30 {
            Self::Plain
        } else {
            Self::Spoilt
        }
    }

    /// Meal buff strength & duration multiplier (`CookData.kt::Tier::strength`).
    #[must_use]
    pub const fn strength_mult(self) -> f32 {
        match self {
            Self::Spoilt => 0.0,
            Self::Plain => 0.7,
            Self::Sound => 1.0,
            Self::Fine => 1.25,
            Self::Hallmarked => 1.6,
        }
    }

    /// Display label.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Spoilt => "Spoilt",
            Self::Plain => "Plain",
            Self::Sound => "Sound",
            Self::Fine => "Fine",
            Self::Hallmarked => "Hallmarked",
        }
    }

    /// Verified `sounds.json` sound event cue for completing a dish of this tier.
    #[must_use]
    pub const fn sfx_cue(self) -> &'static str {
        match self {
            Self::Spoilt => "cook.burnt",
            Self::Plain => "cook.tier.plain",
            Self::Sound => "cook.tier.sound",
            Self::Fine => "cook.tier.fine",
            Self::Hallmarked => "cook.tier.hallmark",
        }
    }
}

/// The 12 canonical Guildmark dish kinds (`CookData.kt::DishKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DishKind {
    Pottage = 1,
    Stew = 2,
    Broth = 3,
    Roots = 4,
    Chowder = 5,
    Cakes = 6,
    Loaf = 7,
    Pie = 8,
    Tart = 9,
    Fish = 10,
    Roast = 11,
    Strips = 12,
}

impl DishKind {
    /// All 12 dish kinds in canonical oracle order.
    pub const ALL: [Self; 12] = [
        Self::Pottage,
        Self::Stew,
        Self::Broth,
        Self::Roots,
        Self::Chowder,
        Self::Cakes,
        Self::Loaf,
        Self::Pie,
        Self::Tart,
        Self::Fish,
        Self::Roast,
        Self::Strips,
    ];

    /// Parses a wire tag byte into a [`DishKind`].
    pub fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Pottage),
            2 => Ok(Self::Stew),
            3 => Ok(Self::Broth),
            4 => Ok(Self::Roots),
            5 => Ok(Self::Chowder),
            6 => Ok(Self::Cakes),
            7 => Ok(Self::Loaf),
            8 => Ok(Self::Pie),
            9 => Ok(Self::Tart),
            10 => Ok(Self::Fish),
            11 => Ok(Self::Roast),
            12 => Ok(Self::Strips),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Canonical lowercase id matching `CookData.kt::DishKind::id`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pottage => "pottage",
            Self::Stew => "stew",
            Self::Broth => "broth",
            Self::Roots => "roots",
            Self::Chowder => "chowder",
            Self::Cakes => "cakes",
            Self::Loaf => "loaf",
            Self::Pie => "pie",
            Self::Tart => "tart",
            Self::Fish => "fish",
            Self::Roast => "roast",
            Self::Strips => "strips",
        }
    }

    /// Parses a lowercase id into a [`DishKind`].
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pottage" => Some(Self::Pottage),
            "stew" => Some(Self::Stew),
            "broth" => Some(Self::Broth),
            "roots" => Some(Self::Roots),
            "chowder" => Some(Self::Chowder),
            "cakes" => Some(Self::Cakes),
            "loaf" => Some(Self::Loaf),
            "pie" => Some(Self::Pie),
            "tart" => Some(Self::Tart),
            "fish" => Some(Self::Fish),
            "roast" => Some(Self::Roast),
            "strips" => Some(Self::Strips),
            _ => None,
        }
    }

    /// Display name for the cooking UI & meal buff bar.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Pottage => "Vegetable Pottage",
            Self::Stew => "Hearty Beef Stew",
            Self::Broth => "Bone & Herb Broth",
            Self::Roots => "Glazed Roots",
            Self::Chowder => "Harbour Chowder",
            Self::Cakes => "Honey Griddlecakes",
            Self::Loaf => "Wayfarer's Loaf",
            Self::Pie => "Savoury Pork Pie",
            Self::Tart => "Orchard Tart",
            Self::Fish => "Herb-Baked Salmon",
            Self::Roast => "Spit-Turned Roast",
            Self::Strips => "Dried Sea-Jerky Strips",
        }
    }

    /// Meal buff family granted when eaten (`None` for sweet treats).
    #[must_use]
    pub const fn family(self) -> Option<MealFamily> {
        match self {
            Self::Pottage | Self::Broth | Self::Chowder => Some(MealFamily::Warmth),
            Self::Stew | Self::Fish => Some(MealFamily::Hearty),
            Self::Pie | Self::Roast => Some(MealFamily::Steady),
            Self::Loaf | Self::Strips => Some(MealFamily::Provisioned),
            Self::Roots | Self::Cakes | Self::Tart => None,
        }
    }

    /// Whether this dish is the strong variant of its [`MealFamily`] (`CookData.kt::strong`).
    #[must_use]
    pub const fn is_strong(self) -> bool {
        matches!(self, Self::Broth | Self::Roast | Self::Strips)
    }

    /// Primary station where this dish is cooked (`Campfire` accepts all field-cookable dishes).
    #[must_use]
    pub const fn station(self) -> CookStation {
        match self {
            Self::Pottage | Self::Stew | Self::Broth | Self::Chowder => CookStation::Stewpot,
            Self::Roots | Self::Cakes => CookStation::Hob,
            Self::Loaf | Self::Pie | Self::Tart | Self::Fish | Self::Strips => CookStation::Oven,
            Self::Roast => CookStation::Spit,
        }
    }

    /// Cooking skill level unlock threshold (`CookData.kt::level`).
    #[must_use]
    pub const fn unlock_level(self) -> u8 {
        match self {
            Self::Pottage | Self::Stew => 1,
            Self::Broth => 3,
            Self::Roots => 4,
            Self::Chowder => 5,
            Self::Cakes => 8,
            Self::Loaf => 10,
            Self::Pie => 12,
            Self::Tart => 15,
            Self::Fish => 18,
            Self::Roast => 20,
            Self::Strips => 22,
        }
    }

    /// Standard portion yield per cooked batch (`CookData.kt::portions`).
    #[must_use]
    pub const fn base_portions(self) -> u8 {
        match self {
            Self::Pottage | Self::Stew | Self::Broth | Self::Chowder | Self::Loaf | Self::Strips => {
                8
            }
            Self::Pie | Self::Tart => 6,
            Self::Roots | Self::Cakes | Self::Fish | Self::Roast => 4,
        }
    }

    /// Base meal buff duration in minutes at `Sound` tier (`Meals.kt::baseMinutes`).
    #[must_use]
    pub const fn base_minutes(self) -> f32 {
        match self {
            Self::Pottage | Self::Roast => 10.0,
            Self::Chowder | Self::Stew | Self::Fish => 12.0,
            Self::Broth => 15.0,
            Self::Pie => 8.0,
            Self::Loaf => 30.0,
            Self::Strips => 40.0,
            Self::Roots | Self::Cakes | Self::Tart => 0.0,
        }
    }

    /// Standard ingredient bill (`food_name`, `count`) matching `CookData.kt::DishKind::bill`.
    #[must_use]
    pub const fn standard_bill(self) -> &'static [(&'static str, u8)] {
        match self {
            Self::Pottage => &[
                ("potato", 3),
                ("carrot", 2),
                ("wheat", 2),
                ("beetroot", 1),
                ("herb", 1),
            ],
            Self::Stew => &[
                ("beef", 3),
                ("carrot", 2),
                ("potato", 1),
                ("wheat", 1),
                ("mushroom", 1),
            ],
            Self::Broth => &[("mutton", 1), ("carrot", 1), ("bone", 2), ("herb", 1)],
            Self::Roots => &[("carrot", 2), ("potato", 1), ("honey", 1)],
            Self::Chowder => &[("cod", 3), ("potato", 3), ("milk", 1), ("herb", 1)],
            Self::Cakes => &[("wheat", 2), ("honey", 1), ("egg", 1)],
            Self::Loaf => &[("wheat", 4), ("honey", 1), ("apple", 2)],
            Self::Pie => &[("pork", 2), ("potato", 2), ("wheat", 3), ("egg", 1)],
            Self::Tart => &[("apple", 4), ("honey", 1), ("wheat", 3)],
            Self::Fish => &[("salmon", 3), ("herb", 1)],
            Self::Roast => &[("beef", 4), ("herb", 1)],
            Self::Strips => &[("mutton", 4), ("herb", 1)],
        }
    }
}

/// Summary descriptor of a campfire cooking recipe for client HUD display.
#[derive(Clone, Debug, PartialEq)]
pub struct CookRecipeSummary {
    pub dish_kind: DishKind,
    pub name: String,
    pub station: CookStation,
    pub unlock_level: u8,
    pub family: Option<MealFamily>,
    pub base_minutes: f32,
    pub standard_ingredients: Vec<(String, u8)>,
}

impl CookRecipeSummary {
    /// Builds the canonical client recipe summary for a [`DishKind`].
    #[must_use]
    pub fn from_dish_kind(dish_kind: DishKind) -> Self {
        Self {
            dish_kind,
            name: dish_kind.display_name().to_owned(),
            station: dish_kind.station(),
            unlock_level: dish_kind.unlock_level(),
            family: dish_kind.family(),
            base_minutes: dish_kind.base_minutes(),
            standard_ingredients: dish_kind
                .standard_bill()
                .iter()
                .map(|&(k, c)| (k.to_owned(), c))
                .collect(),
        }
    }
}

/// Active player meal buff computed by `Meals.kt::Boon` rules.
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveMealBuff {
    pub family: MealFamily,
    pub dish_kind: DishKind,
    pub tier: DishTier,
    pub strong: bool,
    pub stale: bool,
    pub remaining_ticks: u32,
    pub total_ticks: u32,
    /// `Hearty`: extra max HP (`4.0 * factor`).
    pub max_health_bonus: f32,
    /// `Steady`: fractional stamina regen bonus (`0.12 * factor * strong_mult`).
    pub stamina_regen_bonus: f32,
    /// `Steady`: poise bonus (`5.0 * factor * strong_mult`).
    pub poise_bonus: f32,
    /// `Steady`: max stamina bonus (`10.0 * factor * strong_mult`).
    pub max_stamina_bonus: f32,
    /// `Provisioned`: fraction of lost hunger refunded (`min(0.8, 0.5 * factor)`).
    pub hunger_save_share: f32,
    /// `Warmth`: grants Winter Chill immunity & clears active chill.
    pub warmth_chill_immune: bool,
}

impl ActiveMealBuff {
    /// Computes the exact Guildmark `Meals.kt::Boon` stat & duration values for a dish.
    /// Returns `None` for sweet dishes (no family) or `DishTier::Spoilt`.
    #[must_use]
    pub fn from_dish(dish_kind: DishKind, tier: DishTier, stale: bool) -> Option<Self> {
        let family = dish_kind.family()?;
        if tier == DishTier::Spoilt {
            return None;
        }
        let stale_share = if stale { 0.6 } else { 1.0 };
        let factor = tier.strength_mult() * stale_share;
        let strong = dish_kind.is_strong();
        let minutes = dish_kind.base_minutes() * factor;
        let ticks = (minutes * 1_200.0).round().max(20.0) as u32;
        let steady_mult = if family == MealFamily::Steady && strong {
            1.3
        } else {
            1.0
        };

        let (max_health_bonus, stamina_regen_bonus, poise_bonus, max_stamina_bonus, hunger_save_share, warmth_chill_immune) =
            match family {
                MealFamily::Warmth => (0.0, 0.0, 0.0, 0.0, 0.0, true),
                MealFamily::Hearty => ((4.0 * factor).round().max(1.0), 0.0, 0.0, 0.0, 0.0, false),
                MealFamily::Steady => (
                    0.0,
                    0.12 * factor * steady_mult,
                    5.0 * factor * steady_mult,
                    10.0 * factor * steady_mult,
                    0.0,
                    false,
                ),
                MealFamily::Provisioned => (0.0, 0.0, 0.0, 0.0, (0.5 * factor).min(0.8), false),
            };

        Some(Self {
            family,
            dish_kind,
            tier,
            strong,
            stale,
            remaining_ticks: ticks,
            total_ticks: ticks,
            max_health_bonus,
            stamina_regen_bonus,
            poise_bonus,
            max_stamina_bonus,
            hunger_save_share,
            warmth_chill_immune,
        })
    }

    /// Comparable strength rank within a family (`Meals.kt::rankOf`).
    #[must_use]
    pub fn family_rank(&self) -> f32 {
        match self.family {
            MealFamily::Hearty => self.max_health_bonus,
            MealFamily::Steady => self.stamina_regen_bonus,
            MealFamily::Provisioned => self.hunger_save_share,
            MealFamily::Warmth => {
                self.tier.strength_mult() * if self.stale { 0.6 } else { 1.0 }
            }
        }
    }
}

// ── 5. World Seasons (`season/`) ─────────────────────────────────────────────────────────────────

/// The four world seasons (`Season.kt::Season`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum WorldSeason {
    Spring = 0,
    Summer = 1,
    Autumn = 2,
    Winter = 3,
}

impl WorldSeason {
    /// All four seasons in calendar order.
    pub const ALL: [Self; 4] = [Self::Spring, Self::Summer, Self::Autumn, Self::Winter];

    /// Parses a wire tag byte into a [`WorldSeason`].
    pub fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::Spring),
            1 => Ok(Self::Summer),
            2 => Ok(Self::Autumn),
            3 => Ok(Self::Winter),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Canonical lowercase key (`Season.kt::id`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Spring => "spring",
            Self::Summer => "summer",
            Self::Autumn => "autumn",
            Self::Winter => "winter",
        }
    }

    /// Display name.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Spring => "Spring",
            Self::Summer => "Summer",
            Self::Autumn => "Autumn",
            Self::Winter => "Winter",
        }
    }

    /// Exact season accent color from `Season.kt` (`0xRRGGBB`).
    #[must_use]
    pub const fn accent_rgb(self) -> u32 {
        match self {
            Self::Spring => 0x00A8_DA7A,
            Self::Summer => 0x00F0_C454,
            Self::Autumn => 0x00E0_843A,
            Self::Winter => 0x00B4_D2EA,
        }
    }

    /// Verified `sounds.json` seasonal transition sting cue.
    #[must_use]
    pub const fn sting_sfx(self) -> &'static str {
        match self {
            Self::Spring => "season.sting.spring",
            Self::Summer => "season.sting.summer",
            Self::Autumn => "season.sting.autumn",
            Self::Winter => "season.sting.winter",
        }
    }

    /// Default seasonal weather rainfall probability multiplier.
    #[must_use]
    pub const fn weather_rain_mult(self) -> f32 {
        match self {
            Self::Spring => 1.25,
            Self::Summer => 0.75,
            Self::Autumn => 1.15,
            Self::Winter => 1.35,
        }
    }

    /// Default temperate crop growth multiplier (`SeasonCrops.kt` average).
    #[must_use]
    pub const fn default_crop_mult(self) -> f32 {
        match self {
            Self::Spring => 1.10,
            Self::Summer => 1.05,
            Self::Autumn => 0.95,
            Self::Winter => 0.45,
        }
    }

    /// Seasonal grand festival title (`festival/` & `sounds.json`).
    #[must_use]
    pub const fn festival_name(self) -> &'static str {
        match self {
            Self::Spring => "Ribbonwake",
            Self::Summer => "Sunhearth",
            Self::Autumn => "Sheafmoot",
            Self::Winter => "Lanternrise",
        }
    }

    /// Following season in the yearly cycle.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Spring => Self::Summer,
            Self::Summer => Self::Autumn,
            Self::Autumn => Self::Winter,
            Self::Winter => Self::Spring,
        }
    }

    /// Preceding season in the yearly cycle.
    #[must_use]
    pub const fn previous(self) -> Self {
        match self {
            Self::Spring => Self::Winter,
            Self::Summer => Self::Spring,
            Self::Autumn => Self::Summer,
            Self::Winter => Self::Autumn,
        }
    }
}

/// Early, Mid, or Late third of a season (`Season.kt::SeasonPhase`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SeasonPhase {
    Early = 1,
    Mid = 2,
    Late = 3,
}

impl SeasonPhase {
    /// Parses a wire tag byte into a [`SeasonPhase`].
    pub fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Early),
            2 => Ok(Self::Mid),
            3 => Ok(Self::Late),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Human-readable phase prefix (`"Early"`, `"Mid"`, `"Late"`).
    #[must_use]
    pub const fn display_prefix(self) -> &'static str {
        match self {
            Self::Early => "Early",
            Self::Mid => "Mid",
            Self::Late => "Late",
        }
    }
}

/// Authoritative snapshot of the world calendar & seasonal multipliers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeasonStateSnapshot {
    pub calendar_day: u64,
    pub season_length_days: u16,
    pub year: u32,
    pub season: WorldSeason,
    /// `1..=season_length_days`.
    pub day_in_season: u16,
    pub phase: SeasonPhase,
    pub is_festival_day: bool,
    pub foliage_tint_rgb: u32,
    pub weather_rain_mult: f32,
    pub crop_growth_mult: f32,
    pub snow_active: bool,
}

impl SeasonStateSnapshot {
    /// Computes the full calendar snapshot from `calendar_day` and `season_length_days`
    /// matching `Season.kt::SeasonDate`.
    #[must_use]
    pub fn from_calendar(calendar_day: u64, season_length_days: u16) -> Self {
        let len = u64::from(season_length_days.max(3));
        let year_len = 4 * len;
        let year = (calendar_day / year_len) as u32 + 1;
        let day_of_year = (calendar_day % year_len) as u16;
        let len_u16 = len as u16;
        let season_idx = ((day_of_year / len_u16) % 4) as u8;
        let season = WorldSeason::ALL[season_idx as usize];
        let day_in_season = (day_of_year % len_u16) + 1;
        let third = (len_u16 / 3).max(1);
        let phase = if day_in_season <= third {
            SeasonPhase::Early
        } else if day_in_season > len_u16.saturating_sub(third) {
            SeasonPhase::Late
        } else {
            SeasonPhase::Mid
        };
        let festival_day = len_u16.div_ceil(2);
        Self {
            calendar_day,
            season_length_days: len_u16,
            year,
            season,
            day_in_season,
            phase,
            is_festival_day: day_in_season == festival_day,
            foliage_tint_rgb: season.accent_rgb(),
            weather_rain_mult: season.weather_rain_mult(),
            crop_growth_mult: season.default_crop_mult(),
            snow_active: season == WorldSeason::Winter,
        }
    }
}

// ── 6. Deep Abyss & Aether Strain (`abyss/` & `aether/`) ─────────────────────────────────────────

/// Stratified layers of the Deep Abyss (`AbyssData.kt::AbyssLayer`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum AbyssLayer {
    AshVein = 1,
    SunkenFoundry = 2,
    CrystalMire = 3,
    ShatteredConduit = 4,
    HeartOfAbyss = 5,
}

/// Static parameters for one [`AbyssLayer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AbyssLayerSpec {
    pub layer: AbyssLayer,
    pub depth: u8,
    pub key: &'static str,
    pub display_name: &'static str,
    pub guardian_count: u8,
    pub fob_cost_marks: i64,
    pub daily_deep_iron: u32,
    pub daily_voidstone: u32,
}

static LAYER_SPECS: [AbyssLayerSpec; 5] = [
    AbyssLayerSpec {
        layer: AbyssLayer::AshVein,
        depth: 1,
        key: "ash_vein",
        display_name: "Layer I: Ash Vein",
        guardian_count: 4,
        fob_cost_marks: 120,
        daily_deep_iron: 4,
        daily_voidstone: 0,
    },
    AbyssLayerSpec {
        layer: AbyssLayer::SunkenFoundry,
        depth: 2,
        key: "sunken_foundry",
        display_name: "Layer II: Sunken Foundry",
        guardian_count: 5,
        fob_cost_marks: 180,
        daily_deep_iron: 6,
        daily_voidstone: 1,
    },
    AbyssLayerSpec {
        layer: AbyssLayer::CrystalMire,
        depth: 3,
        key: "crystal_mire",
        display_name: "Layer III: Crystal Mire",
        guardian_count: 6,
        fob_cost_marks: 260,
        daily_deep_iron: 6,
        daily_voidstone: 2,
    },
    AbyssLayerSpec {
        layer: AbyssLayer::ShatteredConduit,
        depth: 4,
        key: "shattered_conduit",
        display_name: "Layer IV: Shattered Conduit",
        guardian_count: 7,
        fob_cost_marks: 360,
        daily_deep_iron: 8,
        daily_voidstone: 3,
    },
    AbyssLayerSpec {
        layer: AbyssLayer::HeartOfAbyss,
        depth: 5,
        key: "heart_of_abyss",
        display_name: "Layer V: Heart of the Abyss",
        guardian_count: 8,
        fob_cost_marks: 500,
        daily_deep_iron: 10,
        daily_voidstone: 5,
    },
];

impl AbyssLayer {
    /// Converts a depth `1..=5` into an [`AbyssLayer`].
    #[must_use]
    pub const fn from_depth(depth: u8) -> Option<Self> {
        match depth {
            1 => Some(Self::AshVein),
            2 => Some(Self::SunkenFoundry),
            3 => Some(Self::CrystalMire),
            4 => Some(Self::ShatteredConduit),
            5 => Some(Self::HeartOfAbyss),
            _ => None,
        }
    }

    /// Static specification for this Abyss stratum (`AbyssData.kt`).
    #[must_use]
    pub const fn spec(self) -> &'static AbyssLayerSpec {
        &LAYER_SPECS[(self as u8 - 1) as usize]
    }
}

/// Regional Aether-Strain instability tier (`AetherData.kt::AetherTier`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum AetherStrainTier {
    Calm = 0,
    Humming = 1,
    Scarred = 2,
    Fractured = 3,
}

impl AetherStrainTier {
    /// Parses a wire tag byte into an [`AetherStrainTier`].
    pub fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::Calm),
            1 => Ok(Self::Humming),
            2 => Ok(Self::Scarred),
            3 => Ok(Self::Fractured),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Maps regional Aether strain `[0.0, 100.0]` to its tier (`AetherData.kt::AetherTier::of`).
    #[must_use]
    pub fn from_strain(strain: f32) -> Self {
        if strain >= 80.0 {
            Self::Fractured
        } else if strain >= 50.0 {
            Self::Scarred
        } else if strain >= 25.0 {
            Self::Humming
        } else {
            Self::Calm
        }
    }

    /// Display label.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Calm => "Calm",
            Self::Humming => "Humming",
            Self::Scarred => "Scarred",
            Self::Fractured => "Fractured",
        }
    }

    /// Exact RGB accent color from `AetherData.kt`.
    #[must_use]
    pub const fn accent_rgb(self) -> u32 {
        match self {
            Self::Calm => 0x007F_D87F,
            Self::Humming => 0x00B7_9CF2,
            Self::Scarred => 0x00D9_6BF0,
            Self::Fractured => 0x00FF_5577,
        }
    }
}

/// Synchronized Deep Abyss delve, FOB resource, corruption, and Aether Rift state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AbyssProgressSnapshot {
    pub unlocked_layer: u8,
    /// `0` when on the Overworld surface, `1..=5` when delving inside the Abyss.
    pub current_layer: u8,
    /// Abyss corruption depth exposure in `[0.0, 100.0]`.
    pub corruption_depth: f32,
    /// Local cell Aether strain in `[0.0, 100.0]`.
    pub aether_strain: f32,
    pub aether_tier: AetherStrainTier,
    /// Active Prayer Ward Pylon containment scrub power covering the local cell.
    pub ward_containment: u16,
    /// Bitmask of garrisoned Forward Operating Bases (bit 0 = Layer 1 .. bit 4 = Layer 5).
    pub active_fob_mask: u8,
    pub stored_deep_iron: u32,
    pub stored_voidstone: u32,
    pub rift_storm_active: bool,
    pub warden_active: bool,
    pub warden_hp_frac: f32,
}

impl Default for AbyssProgressSnapshot {
    fn default() -> Self {
        Self {
            unlocked_layer: 1,
            current_layer: 0,
            corruption_depth: 0.0,
            aether_strain: 0.0,
            aether_tier: AetherStrainTier::Calm,
            ward_containment: 0,
            active_fob_mask: 0,
            stored_deep_iron: 0,
            stored_voidstone: 0,
            rift_storm_active: false,
            warden_active: false,
            warden_hp_frac: 0.0,
        }
    }
}

// ── 7. Wire Payloads (`SeaC2S` / `SeaS2C` for `CHANNEL_SEA = "guildmark:sea"`) ───────────────────

/// Client -> Server commands for Slice D5 (`guildmark:sea`).
#[derive(Clone, Debug, PartialEq)]
pub enum SeaC2S {
    /// Launch a constructed vessel into harbour water.
    ConstructShip {
        ship_class: ShipClass,
        name: String,
        dock_pos: [f64; 3],
        yaw_deg: f32,
    },
    /// Dock a ship at harbour or pack it back into its ship kit item.
    DockOrPackShip {
        ship_id: u64,
        pack_to_item: bool,
    },
    /// Request to board a ship into a preferred or automatically selected crew seat.
    BoardShip {
        ship_id: u64,
        preferred_seat: Option<CrewSeat>,
    },
    /// Move to another open station on deck.
    ChangeSeat {
        ship_id: u64,
        seat: CrewSeat,
    },
    /// Step off a ship onto deck/shore.
    DisembarkShip {
        ship_id: u64,
    },
    /// Helmsman sail/rudder/anchor/bell input tick.
    HelmControl(ShipHelmInput),
    /// Repair hull damage with wooden planks (`12.0` hull per plank).
    RepairShip {
        ship_id: u64,
        planks: u8,
    },
    /// Hitch or unhitch a draught horse and cart/wagon.
    HitchDraughtVehicle {
        vehicle_id: u64,
        target_cart_id: Option<u64>,
        hitch: bool,
    },
    /// Cook a meal batch at a campfire or kitchen station using ingredient counts.
    CookAtCampfire {
        station: CookStation,
        campfire_pos: [i32; 3],
        ingredients: Vec<(String, u8)>,
        timing_score: f32,
        attention_score: f32,
        care_score: f32,
    },
    /// Consume an already-cooked dish item to gain its [`ActiveMealBuff`].
    ConsumeDish {
        dish_kind: DishKind,
        tier: DishTier,
        stale: bool,
    },
    /// Descend into a Deep Abyss stronghold layer (`1..=5`) via an Abyss Lift.
    DelveAbyss {
        layer: u8,
        lift_pos: [i32; 3],
    },
    /// Ascend back to the Overworld surface from the Abyss.
    AscendAbyss,
    /// Garrison a Forward Operating Base on a cleared Abyss layer.
    BuildAbyssFob {
        layer: u8,
        lift_pos: [i32; 3],
    },
    /// Request a full state refresh (ships, charted islands, season, meal buff, abyss).
    RequestSync,
}

/// Server -> Client authoritative updates for Slice D5 (`guildmark:sea`).
#[derive(Clone, Debug, PartialEq)]
pub enum SeaS2C {
    /// Full authoritative ship kinematics & crew roster sync.
    ShipSync(ShipKinematics),
    /// Ship was packed away or wrecked on a reef/by sea monsters.
    ShipRemoved {
        ship_id: u64,
        wrecked: bool,
        reason: String,
    },
    /// A player boarded a ship and was assigned a seat.
    CrewBoarded {
        ship_id: u64,
        member: ShipCrewMember,
    },
    /// A player disembarked a ship.
    CrewDisembarked {
        ship_id: u64,
        player_uuid: String,
    },
    /// Newly sighted or revisited Tier 3 Outer Sea island.
    IslandDiscovered(IslandDescriptor),
    /// Full synchronization of all charted Outer Sea islands in this Chronicle.
    ChartedIslandsSync(Vec<IslandDescriptor>),
    /// Open-sea monster hunt or squall alert.
    SeaEncounterAlert {
        kind: SeaEncounterKind,
        ship_id: Option<u64>,
        pos: [f64; 3],
        message: String,
    },
    /// Draught horse/cart/vehicle hitch & stamina update.
    DraughtVehicleSync(DraughtVehicleState),
    /// Outcome of cooking a batch at a campfire/hearth.
    CookingResult {
        dish_kind: Option<DishKind>,
        dish_name: String,
        tier: DishTier,
        quality: f32,
        portions: u8,
        granted_buff: Option<ActiveMealBuff>,
        message: String,
    },
    /// Player's active meal buff & Winter Chill sync.
    MealBuffSync {
        active_buff: Option<ActiveMealBuff>,
        winter_chilled: bool,
    },
    /// Authoritative world season calendar & environmental multipliers.
    SeasonSync {
        state: SeasonStateSnapshot,
        season_changed: bool,
    },
    /// Deep Abyss delve, FOB, corruption & Aether strain sync.
    AbyssSync {
        progress: AbyssProgressSnapshot,
        event_message: Option<String>,
    },
}

// ── Wire Encoding Helpers ────────────────────────────────────────────────────────────────────────

fn write_f64(w: &mut Writer, v: f64) {
    w.u64(v.to_bits());
}

fn read_f64(r: &mut Reader<'_>) -> Result<f64, WireError> {
    Ok(f64::from_bits(r.u64()?))
}

fn write_pos_f64(w: &mut Writer, pos: [f64; 3]) {
    write_f64(w, pos[0]);
    write_f64(w, pos[1]);
    write_f64(w, pos[2]);
}

fn read_pos_f64(r: &mut Reader<'_>) -> Result<[f64; 3], WireError> {
    Ok([read_f64(r)?, read_f64(r)?, read_f64(r)?])
}

fn write_i8_clamped(w: &mut Writer, v: i8) {
    w.u8(v.to_le_bytes()[0]);
}

fn read_i8(r: &mut Reader<'_>) -> Result<i8, WireError> {
    Ok(i8::from_le_bytes([r.u8()?]))
}

fn write_crew_member(w: &mut Writer, m: &ShipCrewMember) {
    w.str(&m.player_uuid);
    w.str(&m.username);
    w.u8(m.seat as u8);
    w.u8(m.seat_slot);
    write_pos_f64(w, m.world_pos);
}

fn read_crew_member(r: &mut Reader<'_>) -> Result<ShipCrewMember, WireError> {
    Ok(ShipCrewMember {
        player_uuid: r.str()?,
        username: r.str()?,
        seat: CrewSeat::from_u8(r.u8()?)?,
        seat_slot: r.u8()?,
        world_pos: read_pos_f64(r)?,
    })
}

fn write_island(w: &mut Writer, isl: &IslandDescriptor) {
    w.u64(isl.island_id);
    w.str(&isl.name);
    w.u8(isl.kind as u8);
    w.u8(isl.climate as u8);
    w.u8(isl.form as u8);
    w.u8(isl.rock as u8);
    w.i32(isl.center_x);
    w.i32(isl.center_z);
    w.i32(isl.sea_level);
    w.u16(isl.radius);
    w.u8(isl.loot_tier);
    w.str(&isl.discovered_by);
    w.bool(isl.first_discovery);
}

fn read_island(r: &mut Reader<'_>) -> Result<IslandDescriptor, WireError> {
    Ok(IslandDescriptor {
        island_id: r.u64()?,
        name: r.str()?,
        kind: IslandKind::from_u8(r.u8()?)?,
        climate: IslandClimate::from_u8(r.u8()?)?,
        form: IslandForm::from_u8(r.u8()?)?,
        rock: IslandRock::from_u8(r.u8()?)?,
        center_x: r.i32()?,
        center_z: r.i32()?,
        sea_level: r.i32()?,
        radius: r.u16()?,
        loot_tier: r.u8()?,
        discovered_by: r.str()?,
        first_discovery: r.bool()?,
    })
}

fn write_meal_buff(w: &mut Writer, b: &ActiveMealBuff) {
    w.u8(b.family as u8);
    w.u8(b.dish_kind as u8);
    w.u8(b.tier as u8);
    w.bool(b.strong);
    w.bool(b.stale);
    w.u32(b.remaining_ticks);
    w.u32(b.total_ticks);
    w.f32(b.max_health_bonus);
    w.f32(b.stamina_regen_bonus);
    w.f32(b.poise_bonus);
    w.f32(b.max_stamina_bonus);
    w.f32(b.hunger_save_share);
    w.bool(b.warmth_chill_immune);
}

fn read_meal_buff(r: &mut Reader<'_>) -> Result<ActiveMealBuff, WireError> {
    Ok(ActiveMealBuff {
        family: MealFamily::from_u8(r.u8()?)?,
        dish_kind: DishKind::from_u8(r.u8()?)?,
        tier: DishTier::from_u8(r.u8()?)?,
        strong: r.bool()?,
        stale: r.bool()?,
        remaining_ticks: r.u32()?,
        total_ticks: r.u32()?,
        max_health_bonus: r.f32()?,
        stamina_regen_bonus: r.f32()?,
        poise_bonus: r.f32()?,
        max_stamina_bonus: r.f32()?,
        hunger_save_share: r.f32()?,
        warmth_chill_immune: r.bool()?,
    })
}

impl SeaC2S {
    /// Encodes a [`SeaC2S`] payload with canonical `"GM"` header & protocol version.
    #[allow(clippy::too_many_lines)]
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::ConstructShip {
                ship_class,
                name,
                dock_pos,
                yaw_deg,
            } => {
                let mut w = Writer::with_header(40 + name.len());
                w.u8(1);
                w.u8(*ship_class as u8);
                w.str(name);
                write_pos_f64(&mut w, *dock_pos);
                w.f32(*yaw_deg);
                w.into_vec()
            }
            Self::DockOrPackShip {
                ship_id,
                pack_to_item,
            } => {
                let mut w = Writer::with_header(12);
                w.u8(2);
                w.u64(*ship_id);
                w.bool(*pack_to_item);
                w.into_vec()
            }
            Self::BoardShip {
                ship_id,
                preferred_seat,
            } => {
                let mut w = Writer::with_header(12);
                w.u8(3);
                w.u64(*ship_id);
                match preferred_seat {
                    Some(seat) => {
                        w.bool(true);
                        w.u8(*seat as u8);
                    }
                    None => w.bool(false),
                }
                w.into_vec()
            }
            Self::ChangeSeat { ship_id, seat } => {
                let mut w = Writer::with_header(12);
                w.u8(4);
                w.u64(*ship_id);
                w.u8(*seat as u8);
                w.into_vec()
            }
            Self::DisembarkShip { ship_id } => {
                let mut w = Writer::with_header(10);
                w.u8(5);
                w.u64(*ship_id);
                w.into_vec()
            }
            Self::HelmControl(inp) => {
                let mut w = Writer::with_header(20);
                w.u8(6);
                w.u64(inp.ship_id);
                w.u32(inp.seq);
                write_i8_clamped(&mut w, inp.sail_delta);
                write_i8_clamped(&mut w, inp.rudder_input);
                w.bool(inp.toggle_anchor);
                w.bool(inp.ring_bell);
                w.into_vec()
            }
            Self::RepairShip { ship_id, planks } => {
                let mut w = Writer::with_header(12);
                w.u8(7);
                w.u64(*ship_id);
                w.u8(*planks);
                w.into_vec()
            }
            Self::HitchDraughtVehicle {
                vehicle_id,
                target_cart_id,
                hitch,
            } => {
                let mut w = Writer::with_header(20);
                w.u8(8);
                w.u64(*vehicle_id);
                match target_cart_id {
                    Some(cid) => {
                        w.bool(true);
                        w.u64(*cid);
                    }
                    None => w.bool(false),
                }
                w.bool(*hitch);
                w.into_vec()
            }
            Self::CookAtCampfire {
                station,
                campfire_pos,
                ingredients,
                timing_score,
                attention_score,
                care_score,
            } => {
                let count = ingredients.len().min(MAX_COOK_INGREDIENTS);
                let mut w = Writer::with_header(32 + count * 16);
                w.u8(9);
                w.u8(*station as u8);
                w.i32(campfire_pos[0]);
                w.i32(campfire_pos[1]);
                w.i32(campfire_pos[2]);
                w.u8(count as u8);
                for (item, qty) in &ingredients[..count] {
                    w.str(item);
                    w.u8(*qty);
                }
                w.f32(*timing_score);
                w.f32(*attention_score);
                w.f32(*care_score);
                w.into_vec()
            }
            Self::ConsumeDish {
                dish_kind,
                tier,
                stale,
            } => {
                let mut w = Writer::with_header(8);
                w.u8(10);
                w.u8(*dish_kind as u8);
                w.u8(*tier as u8);
                w.bool(*stale);
                w.into_vec()
            }
            Self::DelveAbyss { layer, lift_pos } => {
                let mut w = Writer::with_header(16);
                w.u8(11);
                w.u8(*layer);
                w.i32(lift_pos[0]);
                w.i32(lift_pos[1]);
                w.i32(lift_pos[2]);
                w.into_vec()
            }
            Self::AscendAbyss => {
                let mut w = Writer::with_header(2);
                w.u8(12);
                w.into_vec()
            }
            Self::BuildAbyssFob { layer, lift_pos } => {
                let mut w = Writer::with_header(16);
                w.u8(13);
                w.u8(*layer);
                w.i32(lift_pos[0]);
                w.i32(lift_pos[1]);
                w.i32(lift_pos[2]);
                w.into_vec()
            }
            Self::RequestSync => {
                let mut w = Writer::with_header(2);
                w.u8(14);
                w.into_vec()
            }
        }
    }

    /// Decodes a [`SeaC2S`] payload validating header magic, protocol version, tags, and bounds.
    #[allow(clippy::too_many_lines)]
    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        match r.u8()? {
            1 => Ok(Self::ConstructShip {
                ship_class: ShipClass::from_u8(r.u8()?)?,
                name: r.str()?,
                dock_pos: read_pos_f64(&mut r)?,
                yaw_deg: r.f32()?,
            }),
            2 => Ok(Self::DockOrPackShip {
                ship_id: r.u64()?,
                pack_to_item: r.bool()?,
            }),
            3 => {
                let ship_id = r.u64()?;
                let preferred_seat = if r.bool()? {
                    Some(CrewSeat::from_u8(r.u8()?)?)
                } else {
                    None
                };
                Ok(Self::BoardShip {
                    ship_id,
                    preferred_seat,
                })
            }
            4 => Ok(Self::ChangeSeat {
                ship_id: r.u64()?,
                seat: CrewSeat::from_u8(r.u8()?)?,
            }),
            5 => Ok(Self::DisembarkShip { ship_id: r.u64()? }),
            6 => Ok(Self::HelmControl(ShipHelmInput {
                ship_id: r.u64()?,
                seq: r.u32()?,
                sail_delta: read_i8(&mut r)?,
                rudder_input: read_i8(&mut r)?,
                toggle_anchor: r.bool()?,
                ring_bell: r.bool()?,
            })),
            7 => Ok(Self::RepairShip {
                ship_id: r.u64()?,
                planks: r.u8()?,
            }),
            8 => {
                let vehicle_id = r.u64()?;
                let target_cart_id = if r.bool()? { Some(r.u64()?) } else { None };
                let hitch = r.bool()?;
                Ok(Self::HitchDraughtVehicle {
                    vehicle_id,
                    target_cart_id,
                    hitch,
                })
            }
            9 => {
                let station = CookStation::from_u8(r.u8()?)?;
                let campfire_pos = [r.i32()?, r.i32()?, r.i32()?];
                let count = r.u8()? as usize;
                if count > MAX_COOK_INGREDIENTS {
                    return Err(WireError::LimitExceeded("cook_ingredients"));
                }
                let mut ingredients = Vec::with_capacity(count);
                for _ in 0..count {
                    ingredients.push((r.str()?, r.u8()?));
                }
                Ok(Self::CookAtCampfire {
                    station,
                    campfire_pos,
                    ingredients,
                    timing_score: r.f32()?,
                    attention_score: r.f32()?,
                    care_score: r.f32()?,
                })
            }
            10 => Ok(Self::ConsumeDish {
                dish_kind: DishKind::from_u8(r.u8()?)?,
                tier: DishTier::from_u8(r.u8()?)?,
                stale: r.bool()?,
            }),
            11 => Ok(Self::DelveAbyss {
                layer: r.u8()?,
                lift_pos: [r.i32()?, r.i32()?, r.i32()?],
            }),
            12 => Ok(Self::AscendAbyss),
            13 => Ok(Self::BuildAbyssFob {
                layer: r.u8()?,
                lift_pos: [r.i32()?, r.i32()?, r.i32()?],
            }),
            14 => Ok(Self::RequestSync),
            t => Err(WireError::InvalidTag(t)),
        }
    }
}

impl SeaS2C {
    /// Encodes a [`SeaS2C`] payload with canonical `"GM"` header & protocol version.
    #[allow(clippy::too_many_lines)]
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::ShipSync(s) => {
                let crew_count = s.crew.len().min(MAX_SHIP_CREW);
                let mut w =
                    Writer::with_header(128 + s.name.len() + s.owner_uuid.len() + crew_count * 64);
                w.u8(1);
                w.u64(s.ship_id);
                w.u8(s.ship_class as u8);
                w.str(&s.name);
                w.str(&s.owner_uuid);
                w.u64(s.tick);
                write_pos_f64(&mut w, s.pos);
                w.f32(s.yaw_deg);
                w.f32(s.yaw_rate_deg);
                w.f32(s.vel[0]);
                w.f32(s.vel[1]);
                w.f32(s.vel[2]);
                w.f32(s.speed_bpt);
                w.f32(s.sail_order);
                w.f32(s.sail_trim);
                w.f32(s.rudder);
                w.f32(s.wind_heading_deg);
                w.f32(s.wind_speed);
                w.f32(s.hull);
                w.f32(s.max_hull);
                w.bool(s.anchored);
                w.bool(s.docked);
                w.bool(s.held_by_monster);
                w.bool(s.has_figurehead);
                w.u8(crew_count as u8);
                for member in &s.crew[..crew_count] {
                    write_crew_member(&mut w, member);
                }
                w.into_vec()
            }
            Self::ShipRemoved {
                ship_id,
                wrecked,
                reason,
            } => {
                let mut w = Writer::with_header(16 + reason.len());
                w.u8(2);
                w.u64(*ship_id);
                w.bool(*wrecked);
                w.str(reason);
                w.into_vec()
            }
            Self::CrewBoarded { ship_id, member } => {
                let mut w = Writer::with_header(64 + member.player_uuid.len() + member.username.len());
                w.u8(3);
                w.u64(*ship_id);
                write_crew_member(&mut w, member);
                w.into_vec()
            }
            Self::CrewDisembarked {
                ship_id,
                player_uuid,
            } => {
                let mut w = Writer::with_header(16 + player_uuid.len());
                w.u8(4);
                w.u64(*ship_id);
                w.str(player_uuid);
                w.into_vec()
            }
            Self::IslandDiscovered(isl) => {
                let mut w = Writer::with_header(48 + isl.name.len() + isl.discovered_by.len());
                w.u8(5);
                write_island(&mut w, isl);
                w.into_vec()
            }
            Self::ChartedIslandsSync(list) => {
                let count = list.len().min(MAX_CHARTED_ISLANDS);
                let mut w = Writer::with_header(16 + count * 64);
                w.u8(6);
                w.u16(count as u16);
                for isl in &list[..count] {
                    write_island(&mut w, isl);
                }
                w.into_vec()
            }
            Self::SeaEncounterAlert {
                kind,
                ship_id,
                pos,
                message,
            } => {
                let mut w = Writer::with_header(48 + message.len());
                w.u8(7);
                w.u8(*kind as u8);
                match ship_id {
                    Some(id) => {
                        w.bool(true);
                        w.u64(*id);
                    }
                    None => w.bool(false),
                }
                write_pos_f64(&mut w, *pos);
                w.str(message);
                w.into_vec()
            }
            Self::DraughtVehicleSync(v) => {
                let mut w = Writer::with_header(80 + v.owner_uuid.len());
                w.u8(8);
                w.u64(v.vehicle_id);
                w.u8(v.kind as u8);
                w.str(&v.owner_uuid);
                write_pos_f64(&mut w, v.pos);
                w.f32(v.yaw_deg);
                w.f32(v.stamina);
                w.f32(v.max_stamina);
                match v.hitched_to_id {
                    Some(hid) => {
                        w.bool(true);
                        w.u64(hid);
                    }
                    None => w.bool(false),
                }
                w.opt_str(v.driver_uuid.as_deref());
                w.u16(v.cargo_weight);
                w.u16(v.cargo_capacity);
                w.bool(v.moving);
                w.into_vec()
            }
            Self::CookingResult {
                dish_kind,
                dish_name,
                tier,
                quality,
                portions,
                granted_buff,
                message,
            } => {
                let mut w = Writer::with_header(72 + dish_name.len() + message.len());
                w.u8(9);
                match dish_kind {
                    Some(dk) => {
                        w.bool(true);
                        w.u8(*dk as u8);
                    }
                    None => w.bool(false),
                }
                w.str(dish_name);
                w.u8(*tier as u8);
                w.f32(*quality);
                w.u8(*portions);
                match granted_buff {
                    Some(buff) => {
                        w.bool(true);
                        write_meal_buff(&mut w, buff);
                    }
                    None => w.bool(false),
                }
                w.str(message);
                w.into_vec()
            }
            Self::MealBuffSync {
                active_buff,
                winter_chilled,
            } => {
                let mut w = Writer::with_header(48);
                w.u8(10);
                match active_buff {
                    Some(buff) => {
                        w.bool(true);
                        write_meal_buff(&mut w, buff);
                    }
                    None => w.bool(false),
                }
                w.bool(*winter_chilled);
                w.into_vec()
            }
            Self::SeasonSync {
                state,
                season_changed,
            } => {
                let mut w = Writer::with_header(40);
                w.u8(11);
                w.u64(state.calendar_day);
                w.u16(state.season_length_days);
                w.u32(state.year);
                w.u8(state.season as u8);
                w.u16(state.day_in_season);
                w.u8(state.phase as u8);
                w.bool(state.is_festival_day);
                w.u32(state.foliage_tint_rgb);
                w.f32(state.weather_rain_mult);
                w.f32(state.crop_growth_mult);
                w.bool(state.snow_active);
                w.bool(*season_changed);
                w.into_vec()
            }
            Self::AbyssSync {
                progress,
                event_message,
            } => {
                let mut w = Writer::with_header(48 + event_message.as_ref().map_or(0, String::len));
                w.u8(12);
                w.u8(progress.unlocked_layer);
                w.u8(progress.current_layer);
                w.f32(progress.corruption_depth);
                w.f32(progress.aether_strain);
                w.u8(progress.aether_tier as u8);
                w.u16(progress.ward_containment);
                w.u8(progress.active_fob_mask);
                w.u32(progress.stored_deep_iron);
                w.u32(progress.stored_voidstone);
                w.bool(progress.rift_storm_active);
                w.bool(progress.warden_active);
                w.f32(progress.warden_hp_frac);
                w.opt_str(event_message.as_deref());
                w.into_vec()
            }
        }
    }

    /// Decodes a [`SeaS2C`] payload validating header magic, protocol version, tags, and bounds.
    #[allow(clippy::too_many_lines)]
    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        match r.u8()? {
            1 => {
                let ship_id = r.u64()?;
                let ship_class = ShipClass::from_u8(r.u8()?)?;
                let name = r.str()?;
                let owner_uuid = r.str()?;
                let tick = r.u64()?;
                let pos = read_pos_f64(&mut r)?;
                let yaw_deg = r.f32()?;
                let yaw_rate_deg = r.f32()?;
                let vel = [r.f32()?, r.f32()?, r.f32()?];
                let speed_bpt = r.f32()?;
                let sail_order = r.f32()?;
                let sail_trim = r.f32()?;
                let rudder = r.f32()?;
                let wind_heading_deg = r.f32()?;
                let wind_speed = r.f32()?;
                let hull = r.f32()?;
                let max_hull = r.f32()?;
                let anchored = r.bool()?;
                let docked = r.bool()?;
                let held_by_monster = r.bool()?;
                let has_figurehead = r.bool()?;
                let crew_count = r.u8()? as usize;
                if crew_count > MAX_SHIP_CREW {
                    return Err(WireError::LimitExceeded("ship_crew"));
                }
                let mut crew = Vec::with_capacity(crew_count);
                for _ in 0..crew_count {
                    crew.push(read_crew_member(&mut r)?);
                }
                Ok(Self::ShipSync(ShipKinematics {
                    ship_id,
                    ship_class,
                    name,
                    owner_uuid,
                    tick,
                    pos,
                    yaw_deg,
                    yaw_rate_deg,
                    vel,
                    speed_bpt,
                    sail_order,
                    sail_trim,
                    rudder,
                    wind_heading_deg,
                    wind_speed,
                    hull,
                    max_hull,
                    anchored,
                    docked,
                    held_by_monster,
                    has_figurehead,
                    crew,
                }))
            }
            2 => Ok(Self::ShipRemoved {
                ship_id: r.u64()?,
                wrecked: r.bool()?,
                reason: r.str()?,
            }),
            3 => Ok(Self::CrewBoarded {
                ship_id: r.u64()?,
                member: read_crew_member(&mut r)?,
            }),
            4 => Ok(Self::CrewDisembarked {
                ship_id: r.u64()?,
                player_uuid: r.str()?,
            }),
            5 => Ok(Self::IslandDiscovered(read_island(&mut r)?)),
            6 => {
                let count = r.u16()? as usize;
                if count > MAX_CHARTED_ISLANDS {
                    return Err(WireError::LimitExceeded("charted_islands"));
                }
                let mut islands = Vec::with_capacity(count);
                for _ in 0..count {
                    islands.push(read_island(&mut r)?);
                }
                Ok(Self::ChartedIslandsSync(islands))
            }
            7 => {
                let kind = SeaEncounterKind::from_u8(r.u8()?)?;
                let ship_id = if r.bool()? { Some(r.u64()?) } else { None };
                let pos = read_pos_f64(&mut r)?;
                let message = r.str()?;
                Ok(Self::SeaEncounterAlert {
                    kind,
                    ship_id,
                    pos,
                    message,
                })
            }
            8 => {
                let vehicle_id = r.u64()?;
                let kind = DraughtVehicleKind::from_u8(r.u8()?)?;
                let owner_uuid = r.str()?;
                let pos = read_pos_f64(&mut r)?;
                let yaw_deg = r.f32()?;
                let stamina = r.f32()?;
                let max_stamina = r.f32()?;
                let hitched_to_id = if r.bool()? { Some(r.u64()?) } else { None };
                let driver_uuid = r.opt_str()?;
                let cargo_weight = r.u16()?;
                let cargo_capacity = r.u16()?;
                let moving = r.bool()?;
                Ok(Self::DraughtVehicleSync(DraughtVehicleState {
                    vehicle_id,
                    kind,
                    owner_uuid,
                    pos,
                    yaw_deg,
                    stamina,
                    max_stamina,
                    hitched_to_id,
                    driver_uuid,
                    cargo_weight,
                    cargo_capacity,
                    moving,
                }))
            }
            9 => {
                let dish_kind = if r.bool()? {
                    Some(DishKind::from_u8(r.u8()?)?)
                } else {
                    None
                };
                let dish_name = r.str()?;
                let tier = DishTier::from_u8(r.u8()?)?;
                let quality = r.f32()?;
                let portions = r.u8()?;
                let granted_buff = if r.bool()? {
                    Some(read_meal_buff(&mut r)?)
                } else {
                    None
                };
                let message = r.str()?;
                Ok(Self::CookingResult {
                    dish_kind,
                    dish_name,
                    tier,
                    quality,
                    portions,
                    granted_buff,
                    message,
                })
            }
            10 => {
                let active_buff = if r.bool()? {
                    Some(read_meal_buff(&mut r)?)
                } else {
                    None
                };
                let winter_chilled = r.bool()?;
                Ok(Self::MealBuffSync {
                    active_buff,
                    winter_chilled,
                })
            }
            11 => Ok(Self::SeasonSync {
                state: SeasonStateSnapshot {
                    calendar_day: r.u64()?,
                    season_length_days: r.u16()?,
                    year: r.u32()?,
                    season: WorldSeason::from_u8(r.u8()?)?,
                    day_in_season: r.u16()?,
                    phase: SeasonPhase::from_u8(r.u8()?)?,
                    is_festival_day: r.bool()?,
                    foliage_tint_rgb: r.u32()?,
                    weather_rain_mult: r.f32()?,
                    crop_growth_mult: r.f32()?,
                    snow_active: r.bool()?,
                },
                season_changed: r.bool()?,
            }),
            12 => Ok(Self::AbyssSync {
                progress: AbyssProgressSnapshot {
                    unlocked_layer: r.u8()?,
                    current_layer: r.u8()?,
                    corruption_depth: r.f32()?,
                    aether_strain: r.f32()?,
                    aether_tier: AetherStrainTier::from_u8(r.u8()?)?,
                    ward_containment: r.u16()?,
                    active_fob_mask: r.u8()?,
                    stored_deep_iron: r.u32()?,
                    stored_voidstone: r.u32()?,
                    rift_storm_active: r.bool()?,
                    warden_active: r.bool()?,
                    warden_hp_frac: r.f32()?,
                },
                event_message: r.opt_str()?,
            }),
            t => Err(WireError::InvalidTag(t)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sea_c2s_round_trips_all_variants() {
        let msgs = [
            SeaC2S::ConstructShip {
                ship_class: ShipClass::Caravel,
                name: "Dawnbreaker".to_owned(),
                dock_pos: [120.5, 63.0, -440.25],
                yaw_deg: 45.0,
            },
            SeaC2S::DockOrPackShip {
                ship_id: 7,
                pack_to_item: true,
            },
            SeaC2S::BoardShip {
                ship_id: 7,
                preferred_seat: Some(CrewSeat::Lookout),
            },
            SeaC2S::BoardShip {
                ship_id: 7,
                preferred_seat: None,
            },
            SeaC2S::ChangeSeat {
                ship_id: 7,
                seat: CrewSeat::Cargo,
            },
            SeaC2S::DisembarkShip { ship_id: 7 },
            SeaC2S::HelmControl(ShipHelmInput {
                ship_id: 7,
                seq: 99,
                sail_delta: 1,
                rudder_input: -1,
                toggle_anchor: false,
                ring_bell: true,
            }),
            SeaC2S::RepairShip {
                ship_id: 7,
                planks: 4,
            },
            SeaC2S::HitchDraughtVehicle {
                vehicle_id: 11,
                target_cart_id: Some(12),
                hitch: true,
            },
            SeaC2S::CookAtCampfire {
                station: CookStation::Campfire,
                campfire_pos: [40, 72, -18],
                ingredients: vec![
                    ("minecraft:beef".to_owned(), 3),
                    ("minecraft:carrot".to_owned(), 2),
                    ("guildmark:herb_sprig".to_owned(), 1),
                ],
                timing_score: 0.92,
                attention_score: 0.88,
                care_score: 0.95,
            },
            SeaC2S::ConsumeDish {
                dish_kind: DishKind::Roast,
                tier: DishTier::Hallmarked,
                stale: false,
            },
            SeaC2S::DelveAbyss {
                layer: 3,
                lift_pos: [10, 64, -20],
            },
            SeaC2S::AscendAbyss,
            SeaC2S::BuildAbyssFob {
                layer: 2,
                lift_pos: [10, 64, -20],
            },
            SeaC2S::RequestSync,
        ];
        for msg in msgs {
            let encoded = msg.encode();
            assert_eq!(SeaC2S::decode(&encoded), Ok(msg));
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn sea_s2c_round_trips_all_variants() {
        let buff = ActiveMealBuff::from_dish(DishKind::Roast, DishTier::Fine, false);
        assert!(buff.is_some());
        let island = IslandDescriptor {
            island_id: 9001,
            name: "Harrow Light".to_owned(),
            kind: IslandKind::Lighthouse,
            climate: IslandClimate::Temperate,
            form: IslandForm::Blob,
            rock: IslandRock::Granite,
            center_x: 3456,
            center_z: -2880,
            sea_level: 63,
            radius: 14,
            loot_tier: 3,
            discovered_by: "u-host".to_owned(),
            first_discovery: true,
        };
        let member = ShipCrewMember {
            player_uuid: "u-guest".to_owned(),
            username: "GuestSailor".to_owned(),
            seat: CrewSeat::Lookout,
            seat_slot: 0,
            world_pos: [3200.125, 64.25, -1400.75],
        };
        let msgs = [
            SeaS2C::ShipSync(ShipKinematics {
                ship_id: 42,
                ship_class: ShipClass::Galleon,
                name: "Sovereign Crest".to_owned(),
                owner_uuid: "u-host".to_owned(),
                tick: 12_345,
                pos: [3200.0, 63.0, -1405.0],
                yaw_deg: -62.5,
                yaw_rate_deg: 0.4,
                vel: [0.31, 0.0, 0.14],
                speed_bpt: 0.34,
                sail_order: 1.0,
                sail_trim: 0.95,
                rudder: 0.25,
                wind_heading_deg: 48.0,
                wind_speed: 0.68,
                hull: 188.0,
                max_hull: 200.0,
                anchored: false,
                docked: false,
                held_by_monster: false,
                has_figurehead: true,
                crew: vec![member.clone()],
            }),
            SeaS2C::ShipRemoved {
                ship_id: 42,
                wrecked: false,
                reason: "Packed into ship kit".to_owned(),
            },
            SeaS2C::CrewBoarded {
                ship_id: 42,
                member,
            },
            SeaS2C::CrewDisembarked {
                ship_id: 42,
                player_uuid: "u-guest".to_owned(),
            },
            SeaS2C::IslandDiscovered(island.clone()),
            SeaS2C::ChartedIslandsSync(vec![island]),
            SeaS2C::SeaEncounterAlert {
                kind: SeaEncounterKind::Maelgrasp,
                ship_id: Some(42),
                pos: [3300.0, 63.0, -1500.0],
                message: "The deep stirs beneath your keel!".to_owned(),
            },
            SeaS2C::DraughtVehicleSync(DraughtVehicleState {
                vehicle_id: 5,
                kind: DraughtVehicleKind::DraughtHorse,
                owner_uuid: "u-host".to_owned(),
                pos: [12.5, 70.0, 44.25],
                yaw_deg: 90.0,
                stamina: 96.5,
                max_stamina: 120.0,
                hitched_to_id: Some(6),
                driver_uuid: Some("u-host".to_owned()),
                cargo_weight: 42,
                cargo_capacity: 160,
                moving: true,
            }),
            SeaS2C::CookingResult {
                dish_kind: Some(DishKind::Roast),
                dish_name: "Spit-Turned Roast".to_owned(),
                tier: DishTier::Fine,
                quality: 0.82,
                portions: 4,
                granted_buff: buff.clone(),
                message: "Fine Spit-Turned Roast served".to_owned(),
            },
            SeaS2C::MealBuffSync {
                active_buff: buff,
                winter_chilled: true,
            },
            SeaS2C::SeasonSync {
                state: SeasonStateSnapshot::from_calendar(22, DEFAULT_SEASON_LENGTH_DAYS),
                season_changed: true,
            },
            SeaS2C::AbyssSync {
                progress: AbyssProgressSnapshot {
                    unlocked_layer: 4,
                    current_layer: 3,
                    corruption_depth: 62.5,
                    aether_strain: 84.0,
                    aether_tier: AetherStrainTier::Fractured,
                    ward_containment: 4,
                    active_fob_mask: 0b0000_0111,
                    stored_deep_iron: 28,
                    stored_voidstone: 9,
                    rift_storm_active: true,
                    warden_active: true,
                    warden_hp_frac: 0.65,
                },
                event_message: Some("Rift Storm erupts in the Scarred reach!".to_owned()),
            },
        ];
        for msg in msgs {
            let encoded = msg.encode();
            assert_eq!(SeaS2C::decode(&encoded), Ok(msg));
        }
    }

    #[test]
    fn oracle_sailing_and_wind_curves_match_bounds() {
        assert!((sail_efficiency(0.0) - 0.0).abs() < 1e-6);
        assert!((sail_efficiency(45.0) - 0.0).abs() < 1e-6);
        assert!((sail_efficiency(120.0) - 1.0).abs() < 1e-6);
        assert!((sail_efficiency(180.0) - 0.9).abs() < 1e-6);
        let w = wind_strength(12_000.0, 0.0, 0.0);
        assert!((0.12..=1.0).contains(&w));
        let storm_w = wind_strength(12_000.0, 1.0, 1.0);
        assert!(storm_w >= w);
        assert!(speed_to_knots(0.36) > 13.0);
    }

    #[test]
    fn invalid_tags_and_truncated_buffers_error_cleanly() {
        assert_eq!(SeaC2S::decode(&[]), Err(WireError::Truncated));
        assert_eq!(SeaS2C::decode(&[0x00, 0x00]), Err(WireError::InvalidMagic(0)));
        let mut bad = SeaC2S::RequestSync.encode();
        if let Some(last) = bad.last_mut() {
            *last = 250;
        }
        assert_eq!(SeaC2S::decode(&bad), Err(WireError::InvalidTag(250)));
    }
}
