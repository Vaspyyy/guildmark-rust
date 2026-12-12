//! Authoritative Slice D4 server runtime (`guildmark-server`): Walled Capitals, multi-room Lairs,
//! Field Bosses & Elder Dragons (Co-Op HP scaling + independent instanced per-player loot),
//! Outlaw ambush/bounty events, Capital Factions, Named Companions, Co-Op Parties, and the
//! world-scoped Hollow Crown main story arc.
//!
//! Exports [`MIGRATION_V0005_SQL`] for `<world>/guildmark/chronicle.sqlite` and
//! [`StoryAndBossEngine`] with `rusqlite::Connection` load/save persistence helpers.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use guildmark_protocol::d4_story::{
    BossBarState, BossInstancedLootDrop, BossKind, BossLootItem, BossLootRarity,
    BossTelegraphKind, CapitalDistrictKind, CapitalDistrictSummary, CapitalGateSide,
    CapitalGatehouse, CapitalLayoutSummary, CompanionCommandKind, CompanionKind,
    CompanionOrderMode, CompanionSummary, CourtierKind, FactionKind, FactionStandingSummary,
    HOLLOW_CROWN_SHARDS, HollowCrownChapter, HollowCrownProgress, LairProgressSummary,
    LairRoomKind, LairRoomStatus, LairRoomSummary, LairThemeKind, MAX_PARTY_MEMBERS,
    OutlawEventKind, OutlawEventSummary, PARTY_BUFF_BOSS_RALLY, PARTY_BUFF_FELLOWSHIP_PAY,
    PARTY_BUFF_FRIENDLY_FIRE_GUARD, PARTY_BUFF_WARD_LIGHT, PARTY_PAY_SHARE_DIVISOR,
    PartyActionKind, PartyMemberSummary, PartyRosterSummary, SFX_BOSS_APPEAR,
    SFX_COMPANION_APPROVE, SFX_COMPANION_CHAPTER, SFX_COMPANION_DISAPPROVE,
    SFX_COMPANION_DOWNED, SFX_COMPANION_REVIVE, SFX_COMPANION_SWORN, SFX_DUNGEON_MIST_DENY,
    SFX_DUNGEON_MIST_PASS, SFX_DUNGEON_STIR, SFX_FACTION_EXPELLED, SFX_FOE_VANQUISHED,
    SFX_STORY_DISCOVER, SFX_STORY_SEAL, StoryFlagEntry, StoryS2C,
};
use guildmark_world::landmarks::{
    CAPITAL_KEEP_RADIUS, CAPITAL_PLAZA_RADIUS, CAPITAL_TERRACE_RADIUS, CAPITAL_WALL_RADIUS,
    CapitalSite, HarbourDir,
};
use rusqlite::{Connection, params};

// ── SQLite Migration V0005 (Slice D4) ────────────────────────────────────────────────────────────

/// Migration label registered in `schema_migrations` for Slice D4.
pub const MIGRATION_V0005_NAME: &str = "V0005__slice_d4";

/// Idempotent forward-only SQLite DDL for Slice D4 tables in `<world>/guildmark/chronicle.sqlite`.
pub const MIGRATION_V0005_SQL: &str = r"
CREATE TABLE IF NOT EXISTS capital_states (
    capital_id      INTEGER PRIMARY KEY,
    name            TEXT NOT NULL,
    macro_x         INTEGER NOT NULL,
    macro_z         INTEGER NOT NULL,
    center_x        INTEGER NOT NULL,
    base_y          INTEGER NOT NULL,
    keep_y          INTEGER NOT NULL,
    center_z        INTEGER NOT NULL,
    harbour_dir     INTEGER NOT NULL DEFAULT -1,
    discovered_mask INTEGER NOT NULL DEFAULT 0,
    gates_open_mask INTEGER NOT NULL DEFAULT 15,
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS lair_clears (
    lair_id         INTEGER PRIMARY KEY,
    theme           INTEGER NOT NULL,
    name            TEXT NOT NULL,
    rank            INTEGER NOT NULL,
    major           INTEGER NOT NULL DEFAULT 0,
    vault_shard     INTEGER NOT NULL DEFAULT -1,
    origin_x        INTEGER NOT NULL,
    origin_y        INTEGER NOT NULL,
    origin_z        INTEGER NOT NULL,
    boss_mist_open  INTEGER NOT NULL DEFAULT 0,
    cleared         INTEGER NOT NULL DEFAULT 0,
    rooms_cleared   INTEGER NOT NULL DEFAULT 0,
    room_count      INTEGER NOT NULL DEFAULT 0,
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS boss_encounters (
    encounter_id      INTEGER PRIMARY KEY,
    entity_id         INTEGER NOT NULL,
    kind              TEXT NOT NULL,
    name              TEXT NOT NULL,
    x                 INTEGER NOT NULL,
    y                 INTEGER NOT NULL,
    z                 INTEGER NOT NULL,
    tier              INTEGER NOT NULL DEFAULT 1,
    phase             INTEGER NOT NULL DEFAULT 1,
    hp                REAL NOT NULL,
    max_hp            REAL NOT NULL,
    posture           REAL NOT NULL DEFAULT 0.0,
    max_posture       REAL NOT NULL,
    coop_player_count INTEGER NOT NULL DEFAULT 1,
    hp_scale_mult     REAL NOT NULL DEFAULT 1.0,
    linked_lair_id    INTEGER NOT NULL DEFAULT -1,
    linked_courtier   INTEGER NOT NULL DEFAULT 0,
    slain             INTEGER NOT NULL DEFAULT 0,
    participants_csv  TEXT NOT NULL DEFAULT '',
    updated_at        INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS boss_instanced_loot (
    drop_id         INTEGER PRIMARY KEY,
    encounter_id    INTEGER NOT NULL,
    boss_kind       TEXT NOT NULL,
    boss_name       TEXT NOT NULL,
    recipient_uuid  TEXT NOT NULL,
    guild_marks     INTEGER NOT NULL,
    xp              INTEGER NOT NULL,
    items_encoded   TEXT NOT NULL,
    claimed         INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_boss_instanced_loot_recipient
    ON boss_instanced_loot (recipient_uuid, claimed);

CREATE TABLE IF NOT EXISTS faction_standings (
    player_uuid     TEXT NOT NULL,
    faction_id      TEXT NOT NULL,
    rank            INTEGER NOT NULL DEFAULT 0,
    reputation      INTEGER NOT NULL DEFAULT 0,
    chapters_done   INTEGER NOT NULL DEFAULT 0,
    expelled        INTEGER NOT NULL DEFAULT 0,
    updated_at      INTEGER NOT NULL,
    PRIMARY KEY (player_uuid, faction_id)
);

CREATE TABLE IF NOT EXISTS companions (
    player_uuid     TEXT NOT NULL,
    companion_id    TEXT NOT NULL,
    order_mode      TEXT NOT NULL DEFAULT 'unmet',
    loyalty         INTEGER NOT NULL DEFAULT 10,
    sworn           INTEGER NOT NULL DEFAULT 0,
    hp              REAL NOT NULL,
    max_hp          REAL NOT NULL,
    chapters_done   INTEGER NOT NULL DEFAULT 0,
    wait_x          INTEGER,
    wait_y          INTEGER,
    wait_z          INTEGER,
    last_gift_day   INTEGER NOT NULL DEFAULT -1,
    updated_at      INTEGER NOT NULL,
    PRIMARY KEY (player_uuid, companion_id)
);

CREATE TABLE IF NOT EXISTS parties (
    party_id        INTEGER PRIMARY KEY,
    leader_uuid     TEXT NOT NULL,
    members_csv     TEXT NOT NULL,
    shared_buffs    INTEGER NOT NULL DEFAULT 3,
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS story_flags (
    flag_key        TEXT PRIMARY KEY,
    flag_value      TEXT NOT NULL,
    updated_at      INTEGER NOT NULL
);
";

// ── Canonical Oracle Constants ───────────────────────────────────────────────────────────────────

/// Total chunk span along each axis for a Walled Capital (`CapitalPlacement.kt::DOMAIN * 2 = 64`).
pub const CAPITAL_DOMAIN_CHUNKS: u16 = 64;

/// Half-domain reach in chunks from a Capital center (`32` chunks = `512` blocks).
pub const CAPITAL_DOMAIN_HALF_CHUNKS: i32 = 32;

/// Curtain wall masonry height above `site.base_y` (matches `silhouette.rs`).
pub const CAPITAL_WALL_HEIGHT: i32 = 16;

/// Corner bastion tower height above `site.base_y` (matches `silhouette.rs`).
pub const CAPITAL_BASTION_HEIGHT: i32 = 26;

/// Corner bastion conical slate roof peak above `site.base_y` (matches `silhouette.rs`).
pub const CAPITAL_BASTION_ROOF_HEIGHT: i32 = 37;

/// Central Citadel Keep spire peak above `site.keep_y` (matches `silhouette.rs`).
pub const CAPITAL_KEEP_SPIRE_HEIGHT: i32 = 62;

/// Duration of a boss stance-break stagger window in 20 Hz ticks (`Stance.kt`).
pub const BOSS_STANCE_BREAK_TICKS: u16 = 50;

// ── Deterministic 64×64 Chunk Walled Capital Generator ───────────────────────────────────────────

/// One of the 8 cylindrical bastion watchtowers along a Capital's curtain wall (`silhouette.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapitalBastionTower {
    /// Index `0..8` at `index * 45°` around `(center_x, center_z)`.
    pub index: u8,
    /// Center block X on the `r = 161` curtain wall ring.
    pub x: i32,
    /// Base terrace Y (`CapitalSite::base_y`).
    pub base_y: i32,
    /// Center block Z on the `r = 161` curtain wall ring.
    pub z: i32,
    /// Tower cylinder radius in blocks (`10`).
    pub radius: u16,
    /// Wall masonry top Y (`base_y + 26`).
    pub wall_top_y: i32,
    /// Conical dark-slate roof peak Y (`base_y + 37`).
    pub roof_top_y: i32,
}

/// One straight/arc curtain wall segment connecting two adjacent bastion towers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapitalWallSegment {
    /// Starting bastion index (`0..8`).
    pub from_bastion: u8,
    /// Ending bastion index (`0..8`).
    pub to_bastion: u8,
    /// Inner radius in blocks (`158`).
    pub inner_radius: u16,
    /// Outer radius in blocks (`164`).
    pub outer_radius: u16,
    /// Parapet height above `base_y` (`16`).
    pub height: i32,
}

/// Optional coastal lighthouse at a Capital's harbour quay head (matches `silhouette.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapitalLighthouse {
    /// World X matching `cap.x + hx * 195 - hz * 32`.
    pub x: i32,
    /// Base terrace Y.
    pub base_y: i32,
    /// World Z matching `cap.z + hz * 195 + hx * 32`.
    pub z: i32,
    /// Beacon lantern peak Y (`base_y + 37`).
    pub beacon_top_y: i32,
}

/// Complete deterministic 64×64 chunk Walled Capital blueprint aligned 1-to-1 with
/// [`guildmark_world::CapitalSite`] and [`guildmark_world::sample_lod_silhouette`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedCapitalLayout {
    /// Deterministic Capital ID derived from `(macro_x, macro_z)`.
    pub capital_id: i64,
    /// Procedural Capital name.
    pub name: String,
    /// Source `guildmark-world` macro site coordinates & terrace heights.
    pub macro_x: i32,
    /// Source `guildmark-world` macro Z index.
    pub macro_z: i32,
    /// World center X (`CapitalSite::x`).
    pub center_x: i32,
    /// Base city terrace Y (`CapitalSite::base_y`).
    pub base_y: i32,
    /// Citadel Keep plinth Y (`CapitalSite::keep_y`).
    pub keep_y: i32,
    /// World center Z (`CapitalSite::z`).
    pub center_z: i32,
    /// Optional coastal harbour direction matching `CapitalSite::harbour`.
    pub harbour: Option<HarbourDir>,
    /// Inclusive minimum chunk X of the 64×64 chunk Capital domain.
    pub chunk_min_x: i32,
    /// Inclusive maximum chunk X (`chunk_min_x + 63`).
    pub chunk_max_x: i32,
    /// Inclusive minimum chunk Z of the 64×64 chunk Capital domain.
    pub chunk_min_z: i32,
    /// Inclusive maximum chunk Z (`chunk_min_z + 63`).
    pub chunk_max_z: i32,
    /// 8 corner bastion watchtowers matching `silhouette.rs`.
    pub bastions: Vec<CapitalBastionTower>,
    /// 8 curtain wall segments matching `r = 158..=164`.
    pub wall_segments: Vec<CapitalWallSegment>,
    /// 4 cardinal arched gatehouses (`North`, `South`, `East`, `West`).
    pub gatehouses: Vec<CapitalGatehouse>,
    /// Named districts (Keep, Plaza, Cathedral, Noble, Market, Craftsmen, Barracks, Harbour, Farms).
    pub districts: Vec<CapitalDistrictSummary>,
    /// Optional coastal harbour lighthouse matching `silhouette.rs`.
    pub lighthouse: Option<CapitalLighthouse>,
    /// Bitmask of discovered districts (`1 << (kind as u8)`).
    pub discovered_mask: u32,
    /// Bitmask of raised gatehouse portcullises (`1 << (side as u8 - 1)`).
    pub gates_open_mask: u8,
}

impl GeneratedCapitalLayout {
    /// Converts this full blueprint into the compact wire [`CapitalLayoutSummary`].
    #[must_use]
    pub fn to_wire_summary(&self) -> CapitalLayoutSummary {
        let mut districts = self.districts.clone();
        for d in &mut districts {
            d.discovered = (self.discovered_mask & (1u32 << (d.kind as u8))) != 0;
        }
        let mut gatehouses = self.gatehouses.clone();
        for g in &mut gatehouses {
            let bit = 1u8 << ((g.side as u8).saturating_sub(1));
            g.open = (self.gates_open_mask & bit) != 0;
        }
        CapitalLayoutSummary {
            capital_id: self.capital_id,
            name: self.name.clone(),
            center_x: self.center_x,
            base_y: self.base_y,
            keep_y: self.keep_y,
            center_z: self.center_z,
            chunk_span: CAPITAL_DOMAIN_CHUNKS,
            wall_radius: CAPITAL_WALL_RADIUS as u16,
            has_harbour: self.harbour.is_some(),
            gatehouses,
            districts,
        }
    }

    /// Returns `true` if chunk `(chunk_x, chunk_z)` falls within this Capital's 64×64 chunk domain.
    #[must_use]
    pub const fn contains_chunk(&self, chunk_x: i32, chunk_z: i32) -> bool {
        chunk_x >= self.chunk_min_x
            && chunk_x <= self.chunk_max_x
            && chunk_z >= self.chunk_min_z
            && chunk_z <= self.chunk_max_z
    }
}

/// Deterministically generates a 64×64 chunk Walled Capital blueprint aligned with a surveyed
/// [`CapitalSite`] from `guildmark-world`.
#[allow(clippy::too_many_lines)]
#[must_use]
pub fn generate_capital_layout(seed: i64, site: CapitalSite) -> GeneratedCapitalLayout {
    let capital_id = capital_id_for_macro(site.macro_x, site.macro_z);
    let h = splitmix64(
        (seed as u64)
            ^ (capital_id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
    );
    let name = procedural_capital_name(h);

    let center_cx = site.x >> 4;
    let center_cz = site.z >> 4;
    let chunk_min_x = center_cx - CAPITAL_DOMAIN_HALF_CHUNKS;
    let chunk_max_x = center_cx + CAPITAL_DOMAIN_HALF_CHUNKS - 1;
    let chunk_min_z = center_cz - CAPITAL_DOMAIN_HALF_CHUNKS;
    let chunk_max_z = center_cz + CAPITAL_DOMAIN_HALF_CHUNKS - 1;

    // 8 bastion towers at exact 45° increments on r = CAPITAL_WALL_RADIUS (matching silhouette.rs!)
    let mut bastions = Vec::with_capacity(8);
    let mut wall_segments = Vec::with_capacity(8);
    for i in 0..8u8 {
        let angle = f32::from(i) * std::f32::consts::FRAC_PI_4;
        let bx = site.x + (CAPITAL_WALL_RADIUS * angle.cos()).round() as i32;
        let bz = site.z + (CAPITAL_WALL_RADIUS * angle.sin()).round() as i32;
        bastions.push(CapitalBastionTower {
            index: i,
            x: bx,
            base_y: site.base_y,
            z: bz,
            radius: 10,
            wall_top_y: site.base_y + CAPITAL_BASTION_HEIGHT,
            roof_top_y: site.base_y + CAPITAL_BASTION_ROOF_HEIGHT,
        });
        wall_segments.push(CapitalWallSegment {
            from_bastion: i,
            to_bastion: (i + 1) % 8,
            inner_radius: (CAPITAL_WALL_RADIUS - 3.0) as u16,
            outer_radius: (CAPITAL_WALL_RADIUS + 3.0) as u16,
            height: CAPITAL_WALL_HEIGHT,
        });
    }

    let harbour_side = site.harbour.map(harbour_dir_to_gate_side);
    let wall_r = CAPITAL_WALL_RADIUS.round() as i32;
    let mut gatehouses = Vec::with_capacity(4);
    for side in CapitalGateSide::ALL {
        let (dx, dz) = side.unit_vec();
        let is_harbour = harbour_side == Some(side);
        gatehouses.push(CapitalGatehouse {
            side,
            x: site.x + dx * wall_r,
            y: site.base_y,
            z: site.z + dz * wall_r,
            open: true,
            harbour_gate: is_harbour,
            guard_count: if is_harbour { 6 } else { 4 },
        });
    }

    // Craftsmen ward takes the harbour side (or East when inland); Barracks take the opposite side (`CityPlan.kt`).
    let crafts_sign = if matches!(site.harbour, Some(HarbourDir::West)) {
        -1
    } else {
        1
    };
    let mut districts = vec![
        CapitalDistrictSummary {
            kind: CapitalDistrictKind::CitadelKeep,
            name: format!("{name} Citadel"),
            center_x: site.x,
            center_y: site.keep_y,
            center_z: site.z,
            radius: CAPITAL_KEEP_RADIUS as u16,
            discovered: false,
        },
        CapitalDistrictSummary {
            kind: CapitalDistrictKind::GrandPlaza,
            name: "Grand Plaza".to_owned(),
            center_x: site.x,
            center_y: site.base_y + 2,
            center_z: site.z + 44,
            radius: CAPITAL_PLAZA_RADIUS as u16,
            discovered: false,
        },
        CapitalDistrictSummary {
            kind: CapitalDistrictKind::CathedralQuarter,
            name: "Cathedral Quarter".to_owned(),
            center_x: site.x + 58,
            center_y: site.base_y + 2,
            center_z: site.z + 58,
            radius: 30,
            discovered: false,
        },
        CapitalDistrictSummary {
            kind: CapitalDistrictKind::NobleQuarter,
            name: "Noble Quarter".to_owned(),
            center_x: site.x - 58,
            center_y: site.base_y + 2,
            center_z: site.z + 58,
            radius: 30,
            discovered: false,
        },
        CapitalDistrictSummary {
            kind: CapitalDistrictKind::MarketSquare,
            name: "Southgate Market".to_owned(),
            center_x: site.x,
            center_y: site.base_y,
            center_z: site.z + 114,
            radius: 36,
            discovered: false,
        },
        CapitalDistrictSummary {
            kind: CapitalDistrictKind::CraftsmenWard,
            name: "Craftsmen's Ward".to_owned(),
            center_x: site.x + crafts_sign * 108,
            center_y: site.base_y,
            center_z: site.z - 12,
            radius: 38,
            discovered: false,
        },
        CapitalDistrictSummary {
            kind: CapitalDistrictKind::BarracksYard,
            name: "Hearthsworn Barracks".to_owned(),
            center_x: site.x - crafts_sign * 108,
            center_y: site.base_y,
            center_z: site.z - 12,
            radius: 38,
            discovered: false,
        },
        CapitalDistrictSummary {
            kind: CapitalDistrictKind::OuterFarms,
            name: format!("{name} Outskirts"),
            center_x: site.x,
            center_y: site.base_y,
            center_z: site.z + (CAPITAL_TERRACE_RADIUS as i32) + 84,
            radius: 256,
            discovered: false,
        },
    ];

    let lighthouse = site.harbour.map(|hdir| {
        let (hx, hz) = hdir.unit_vec();
        let lx = site.x + (hx * 195.0 - hz * 32.0).round() as i32;
        let lz = site.z + (hz * 195.0 + hx * 32.0).round() as i32;
        districts.push(CapitalDistrictSummary {
            kind: CapitalDistrictKind::HarbourWard,
            name: format!("{name} Harbour"),
            center_x: site.x + (hx * 184.0).round() as i32,
            center_y: site.base_y,
            center_z: site.z + (hz * 184.0).round() as i32,
            radius: 44,
            discovered: false,
        });
        CapitalLighthouse {
            x: lx,
            base_y: site.base_y,
            z: lz,
            beacon_top_y: site.base_y + 37,
        }
    });

    GeneratedCapitalLayout {
        capital_id,
        name,
        macro_x: site.macro_x,
        macro_z: site.macro_z,
        center_x: site.x,
        base_y: site.base_y,
        keep_y: site.keep_y,
        center_z: site.z,
        harbour: site.harbour,
        chunk_min_x,
        chunk_max_x,
        chunk_min_z,
        chunk_max_z,
        bastions,
        wall_segments,
        gatehouses,
        districts,
        lighthouse,
        discovered_mask: 0,
        gates_open_mask: 0x0F,
    }
}

/// Deterministically computes a stable Capital ID from macro cell coordinates.
#[must_use]
pub const fn capital_id_for_macro(macro_x: i32, macro_z: i32) -> i64 {
    ((macro_x as i64) << 32) | ((macro_z as i64) & 0xFFFF_FFFF)
}

const fn harbour_dir_to_gate_side(dir: HarbourDir) -> CapitalGateSide {
    match dir {
        HarbourDir::East => CapitalGateSide::East,
        HarbourDir::West => CapitalGateSide::West,
        HarbourDir::South => CapitalGateSide::South,
        HarbourDir::North => CapitalGateSide::North,
    }
}

const fn harbour_dir_to_i32(dir: Option<HarbourDir>) -> i32 {
    match dir {
        None => -1,
        Some(HarbourDir::East) => 0,
        Some(HarbourDir::West) => 1,
        Some(HarbourDir::South) => 2,
        Some(HarbourDir::North) => 3,
    }
}

const fn harbour_dir_from_i32(v: i32) -> Option<HarbourDir> {
    match v {
        0 => Some(HarbourDir::East),
        1 => Some(HarbourDir::West),
        2 => Some(HarbourDir::South),
        3 => Some(HarbourDir::North),
        _ => None,
    }
}

// ── Multi-Room Lair / Dungeon Blueprint Generator ────────────────────────────────────────────────

/// Corridor connecting two rooms inside a multi-room Lair blueprint (`DungeonPlan.kt::PlanLink`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LairCorridor {
    /// Source room index (closer to entrance).
    pub from_room: u8,
    /// Destination room index.
    pub to_room: u8,
    /// Whether the corridor runs along the primary `u` axis (`true`) or lateral `v` axis (`false`).
    pub along_u: bool,
}

/// Complete server-side multi-room Lair / Courtier Vault blueprint & room-clear state machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LairInstance {
    /// Persistent Lair ID.
    pub lair_id: i64,
    /// Architectural & encounter theme.
    pub theme: LairThemeKind,
    /// Display title.
    pub name: String,
    /// Difficulty rank (`0..=6`).
    pub rank: u8,
    /// Whether this is a major deep dungeon (`cell_size = 22` vs `18`).
    pub major: bool,
    /// Optional Hollow Crown Courtier shard index (`1..=6`) guarded here.
    pub vault_shard: Option<u8>,
    /// Entrance origin coordinate `[x, y, z]`.
    pub origin: [i32; 3],
    /// Whether the mist gate into the boss chamber is unlocked.
    pub boss_mist_open: bool,
    /// Whether the entire Lair is cleared.
    pub cleared: bool,
    /// Ordered rooms (`0` = Entrance, last = Boss).
    pub rooms: Vec<LairRoomSummary>,
    /// Corridors connecting the rooms.
    pub corridors: Vec<LairCorridor>,
}

impl LairInstance {
    /// Builds the wire [`LairProgressSummary`] for clients.
    #[must_use]
    pub fn to_wire_summary(&self) -> LairProgressSummary {
        LairProgressSummary {
            lair_id: self.lair_id,
            theme: self.theme,
            name: self.name.clone(),
            rank: self.rank,
            major: self.major,
            vault_shard: self.vault_shard,
            boss_mist_open: self.boss_mist_open,
            cleared: self.cleared,
            rooms: self.rooms.clone(),
        }
    }

    /// Count of rooms currently marked [`LairRoomStatus::Cleared`].
    #[must_use]
    pub fn cleared_room_count(&self) -> usize {
        self.rooms
            .iter()
            .filter(|r| r.status == LairRoomStatus::Cleared)
            .count()
    }
}

/// Generates a deterministic multi-room Lair / Dungeon blueprint mirroring `DungeonPlan.kt`.
#[allow(clippy::too_many_lines)]
#[must_use]
pub fn generate_lair_blueprint(
    seed: i64,
    lair_id: i64,
    theme: LairThemeKind,
    rank: u8,
    major: bool,
    vault_shard: Option<u8>,
    origin: [i32; 3],
) -> LairInstance {
    let mut rng = splitmix64(
        (seed as u64)
            ^ (lair_id as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
            ^ u64::from(theme as u8),
    );
    let cell = if major { 22i32 } else { 18i32 };
    let depth = if major { 18i32 } else { 14i32 };
    let hall_count = if major {
        (5 + rank / 2).clamp(5, 8)
    } else {
        (2 + rank.div_ceil(2)).clamp(2, 5)
    };
    let treasure_count = if major {
        2 + (next_rand(&mut rng) % 2) as u8
    } else if rank >= 2 {
        1 + (next_rand(&mut rng) % 2) as u8
    } else {
        (next_rand(&mut rng) % 2) as u8
    };

    let base_y = (origin[1] - depth).max(-56);
    let mut rooms = Vec::new();
    let mut corridors = Vec::new();

    // Room 0: Entrance chamber
    rooms.push(LairRoomSummary {
        room_index: 0,
        kind: LairRoomKind::Entrance,
        status: LairRoomStatus::Unexplored,
        center_x: origin[0],
        floor_y: base_y,
        center_z: origin[2],
        remaining_foes: 0,
    });

    // Winding main path of guarded halls
    let mut cur_u = 0i32;
    let mut cur_v = 0i32;
    let mut cur_y = base_y;
    let mut prev_idx = 0u8;
    let mut occupied = BTreeSet::new();
    occupied.insert((0, 0));

    let bound_v = if major { 3i32 } else { 2i32 };
    let mut hall_indices = Vec::with_capacity(usize::from(hall_count));

    for _ in 0..hall_count {
        let mut candidates = Vec::with_capacity(3);
        candidates.push((cur_u + 1, cur_v, true));
        if cur_v > -bound_v && !occupied.contains(&(cur_u, cur_v - 1)) {
            candidates.push((cur_u, cur_v - 1, false));
        }
        if cur_v < bound_v && !occupied.contains(&(cur_u, cur_v + 1)) {
            candidates.push((cur_u, cur_v + 1, false));
        }
        let pick = (next_rand(&mut rng) as usize) % candidates.len();
        let (nu, nv, along_u) = candidates[pick];
        occupied.insert((nu, nv));
        let drop = match next_rand(&mut rng) % 6 {
            3 => 2,
            4 => 3,
            5 => 4,
            _ => 0,
        };
        cur_y = (cur_y - drop).max(-56);
        cur_u = nu;
        cur_v = nv;
        let idx = rooms.len() as u8;
        let foes = u16::from(2 + (rank / 2) + (next_rand(&mut rng) % 2) as u8);
        rooms.push(LairRoomSummary {
            room_index: idx,
            kind: LairRoomKind::Hall,
            status: LairRoomStatus::Unexplored,
            center_x: origin[0] + cur_u * cell,
            floor_y: cur_y,
            center_z: origin[2] + cur_v * cell,
            remaining_foes: foes,
        });
        corridors.push(LairCorridor {
            from_room: prev_idx,
            to_room: idx,
            along_u,
        });
        hall_indices.push((idx, cur_u, cur_v, cur_y));
        prev_idx = idx;
    }

    // Optional side Treasure rooms off interior halls
    for t in 0..treasure_count {
        let Some(&(parent_idx, pu, pv, py)) = hall_indices
            .get((usize::from(t)) % hall_indices.len().max(1))
        else {
            break;
        };
        let side_v = if !occupied.contains(&(pu, pv + 1)) {
            pv + 1
        } else if !occupied.contains(&(pu, pv - 1)) {
            pv - 1
        } else {
            continue;
        };
        occupied.insert((pu, side_v));
        let idx = rooms.len() as u8;
        rooms.push(LairRoomSummary {
            room_index: idx,
            kind: LairRoomKind::Treasure,
            status: LairRoomStatus::Unexplored,
            center_x: origin[0] + pu * cell,
            floor_y: py,
            center_z: origin[2] + side_v * cell,
            remaining_foes: 1,
        });
        corridors.push(LairCorridor {
            from_room: parent_idx,
            to_room: idx,
            along_u: false,
        });
    }

    // Final Boss Hall (always last room, sealed behind the mist gate until halls are cleared)
    let boss_idx = rooms.len() as u8;
    let boss_u = cur_u * cell + (cell * 3) / 2;
    let boss_v = cur_v * cell;
    let boss_y = (cur_y - if next_rand(&mut rng).is_multiple_of(2) { 2 } else { 0 }).max(-56);
    rooms.push(LairRoomSummary {
        room_index: boss_idx,
        kind: LairRoomKind::Boss,
        status: LairRoomStatus::MistSealed,
        center_x: origin[0] + boss_u,
        floor_y: boss_y,
        center_z: origin[2] + boss_v,
        remaining_foes: 1,
    });
    corridors.push(LairCorridor {
        from_room: prev_idx,
        to_room: boss_idx,
        along_u: true,
    });

    let name = vault_shard
        .and_then(CourtierKind::for_shard_index)
        .map_or_else(|| theme.display_name().to_owned(), |c| c.vault_title().to_owned());

    LairInstance {
        lair_id,
        theme,
        name,
        rank,
        major,
        vault_shard,
        origin,
        boss_mist_open: false,
        cleared: false,
        rooms,
        corridors,
    }
}

// ── Field Boss & Dragon Encounter State ──────────────────────────────────────────────────────────

/// Server-authoritative Field Boss, Lair Boss, Elder Dragon, or Hollow King encounter state.
#[derive(Clone, Debug)]
pub struct BossEncounter {
    /// Persistent encounter ID.
    pub encounter_id: i64,
    /// Live entity ID.
    pub entity_id: i32,
    /// Boss archetype.
    pub kind: BossKind,
    /// Display name.
    pub name: String,
    /// Spawn / anchor position `[x, y, z]`.
    pub pos: [i32; 3],
    /// World progression tier (`1..=3`).
    pub tier: u8,
    /// Current phase (`1..=max_phases`).
    pub phase: u8,
    /// Current HP.
    pub hp: f32,
    /// Co-Op & tier scaled maximum HP.
    pub max_hp: f32,
    /// Current accumulated posture damage.
    pub posture: f32,
    /// Posture break threshold.
    pub max_posture: f32,
    /// Remaining stagger ticks (`> 0` means stance-broken).
    pub stagger_ticks: u16,
    /// Active telegraph attack.
    pub telegraph: BossTelegraphKind,
    /// Remaining windup ticks for the active telegraph.
    pub telegraph_ticks: u16,
    /// Peak/current Co-Op player count scaling this encounter.
    pub coop_player_count: u8,
    /// Applied Co-Op HP scaling multiplier (`1.0 + 0.45 * (n - 1)`).
    pub hp_scale_mult: f32,
    /// Optional Lair ID cleared when this boss dies.
    pub linked_lair_id: Option<i64>,
    /// Optional Hollow Crown Courtier identity for shard vaults.
    pub linked_courtier: Option<CourtierKind>,
    /// Whether this boss has been slain.
    pub slain: bool,
    /// Distinct player UUIDs participating in the encounter (each gets independent instanced loot!).
    pub participants: BTreeSet<String>,
}

impl BossEncounter {
    /// Converts this encounter into a wire [`BossBarState`].
    #[must_use]
    pub fn to_boss_bar(&self) -> BossBarState {
        BossBarState {
            encounter_id: self.encounter_id,
            entity_id: self.entity_id,
            kind: self.kind,
            name: self.name.clone(),
            phase: self.phase,
            max_phases: self.kind.max_phases(),
            hp: self.hp.max(0.0),
            max_hp: self.max_hp,
            posture: self.posture,
            max_posture: self.max_posture,
            staggered: self.stagger_ticks > 0,
            telegraph: self.telegraph,
            telegraph_ticks: self.telegraph_ticks,
            coop_player_count: self.coop_player_count,
            hp_scale_mult: self.hp_scale_mult,
            active: !self.slain,
        }
    }
}

/// Output produced when spawning a Boss encounter.
#[derive(Clone, Debug)]
pub struct BossSpawnOutcome {
    /// Persistent encounter ID.
    pub encounter_id: i64,
    /// Scaled maximum HP after applying tier & Co-Op scaling.
    pub scaled_max_hp: f32,
    /// Applied Co-Op scaling multiplier.
    pub hp_scale_mult: f32,
    /// Initial wire broadcast packet (`BossEncounterSync`).
    pub sync_packet: StoryS2C,
}

/// Output produced when a player deals HP and/or posture damage to a Boss encounter.
#[derive(Clone, Debug)]
pub struct BossDamageOutcome {
    /// Updated `BossEncounterSync` packet.
    pub boss_sync: StoryS2C,
    /// `true` if this hit triggered a phase transition.
    pub phase_shifted: bool,
    /// `true` if this hit broke the boss's posture bar.
    pub stance_broken: bool,
    /// `true` if this hit slew the boss.
    pub slain: bool,
    /// Victory banner packet when `slain == true`.
    pub vanquished_packet: Option<StoryS2C>,
    /// Independent instanced loot drops keyed by `(recipient_uuid, StoryS2C::BossLootDropped)`.
    pub instanced_drops: Vec<(String, BossInstancedLootDrop, StoryS2C)>,
    /// Optional Lair clear update if this boss guarded a Lair.
    pub lair_sync: Option<StoryS2C>,
    /// Optional Hollow Crown story advancement packet (shard reclaimed / Hollow King slain).
    pub story_sync: Option<StoryS2C>,
}

/// Errors returned when attempting to claim an instanced boss loot drop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LootClaimError {
    /// No drop exists with that ID.
    NotFound,
    /// The drop belongs to a different Co-Op player.
    WrongRecipient,
    /// The drop was already claimed.
    AlreadyClaimed,
}

// ── Outlaw Event Resolution ──────────────────────────────────────────────────────────────────────

/// Outcome of defeating an outlaw or Outlaw Captain during an ambush/camp/raid event.
#[derive(Clone, Debug)]
pub struct OutlawResolutionOutcome {
    /// Updated `OutlawEventSync` packet.
    pub sync_packet: StoryS2C,
    /// `true` if the outlaw band broke / routed and the event concluded.
    pub resolved: bool,
    /// Per-hero bounty Guild Marks payout `(player_uuid, marks)` when `resolved == true`.
    pub bounty_payouts: Vec<(String, i64)>,
}

// ── Factions & Build Modifiers ───────────────────────────────────────────────────────────────────

/// Cumulative combat & exploration multipliers granted by a player's active Faction standings
/// (`Faction.kt::perks`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FactionCombatModifiers {
    /// Starwatch: `+3%` per rank (`1.0 + 0.03 * rank`).
    pub sorcery_damage_mult: f32,
    /// Starwatch: `+4%` per rank (`1.0 + 0.04 * rank`).
    pub focus_regen_mult: f32,
    /// Hearthsworn: `+3%` per rank (`1.0 + 0.03 * rank`).
    pub undead_damage_mult: f32,
    /// Hearthsworn: `-3%` block stamina cost per rank (`1.0 - 0.03 * rank`).
    pub block_cost_mult: f32,
    /// Quiet Hand: `+4%` stealth per rank (`1.0 + 0.04 * rank`).
    pub stealth_mult: f32,
    /// Quiet Hand: `+4%` backstab damage per rank (`1.0 + 0.04 * rank`).
    pub backstab_damage_mult: f32,
}

impl Default for FactionCombatModifiers {
    fn default() -> Self {
        Self {
            sorcery_damage_mult: 1.0,
            focus_regen_mult: 1.0,
            undead_damage_mult: 1.0,
            block_cost_mult: 1.0,
            stealth_mult: 1.0,
            backstab_damage_mult: 1.0,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct FactionStandingRecord {
    rank: u8,
    reputation: i32,
    chapters_done: u8,
    expelled: bool,
}

/// Outcome of modifying a player's Faction standing or advancing a Faction chapter.
#[derive(Clone, Debug)]
pub struct FactionUpdateOutcome {
    /// Updated `FactionStandingsSync` packet.
    pub sync_packet: StoryS2C,
    /// Newly reached rank (`0..=5`).
    pub new_rank: u8,
    /// Rival faction that was permanently expelled/barred by this action, if any.
    pub expelled_rival: Option<FactionKind>,
}

// ── Companion Deeds & State ──────────────────────────────────────────────────────────────────────

/// Player deeds that shift active/known Companion loyalty (`CompanionKind.kt::Deed`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompanionDeed {
    /// Completed a Guild Contract (`daily = 4`).
    Contract,
    /// Kindled a Wardfire (`daily = 3`).
    Kindle,
    /// Vanquished a Field Boss (`daily = 3`).
    Boss,
    /// Vanquished an Elder Dragon (`daily = 2`).
    Dragon,
    /// Cleared a Lair (`daily = 2`).
    Lair,
    /// Stole or pickpocketed (`daily = 3`).
    Theft,
    /// Executed a heist (`daily = 2`).
    Heist,
    /// Murdered a non-hostile townsfolk (`daily = 99`).
    Murder,
    /// Cast sorcery (`daily = 2`).
    Sorcery,
    /// Cast prayer/warding (`daily = 2`).
    Prayer,
    /// Discovered a new Region (`daily = 3`).
    NewLand,
    /// Rested at a Wardfire (`daily = 1`).
    Rest,
    /// Joined the Starwatch (`daily = 1`).
    JoinStarwatch,
    /// Joined the Hearthsworn (`daily = 1`).
    JoinHearthsworn,
    /// Joined the Quiet Hand (`daily = 1`).
    JoinQuietHand,
    /// Completed the Starwatch questline (`daily = 1`).
    StarwatchDone,
}

impl CompanionDeed {
    /// Daily cap before further identical deeds stop moving loyalty (`CompanionKind.kt::Deed::daily`).
    #[must_use]
    pub const fn daily_cap(self) -> u8 {
        match self {
            Self::Contract => 4,
            Self::Kindle | Self::Boss | Self::Theft | Self::NewLand => 3,
            Self::Dragon | Self::Lair | Self::Heist | Self::Sorcery | Self::Prayer => 2,
            Self::Murder => 99,
            Self::Rest
            | Self::JoinStarwatch
            | Self::JoinHearthsworn
            | Self::JoinQuietHand
            | Self::StarwatchDone => 1,
        }
    }

    /// Exact loyalty delta for `kind` ported from `CompanionKind.kt::reaction`.
    #[must_use]
    pub const fn reaction(self, kind: CompanionKind) -> i16 {
        match kind {
            CompanionKind::Bram => match self {
                Self::Contract | Self::Lair | Self::Rest => 1,
                Self::Boss | Self::JoinHearthsworn => 3,
                Self::Dragon => 4,
                Self::Theft | Self::Heist => -2,
                Self::JoinQuietHand => -4,
                Self::Murder => -8,
                _ => 0,
            },
            CompanionKind::Ysolde => match self {
                Self::Contract | Self::Kindle | Self::Dragon | Self::JoinHearthsworn => 2,
                Self::Boss | Self::Prayer | Self::Rest => 1,
                Self::Theft | Self::Heist => -3,
                Self::JoinQuietHand => -5,
                Self::Murder => -10,
                _ => 0,
            },
            CompanionKind::Kestrel => match self {
                Self::Kindle | Self::Theft | Self::Rest => 1,
                Self::Lair | Self::Heist | Self::NewLand => 2,
                Self::Boss | Self::JoinQuietHand => 3,
                Self::Dragon => 6,
                Self::JoinHearthsworn => -3,
                Self::Murder => -5,
                _ => 0,
            },
            CompanionKind::Lucan => match self {
                Self::Sorcery | Self::NewLand | Self::Rest => 1,
                Self::Boss | Self::Lair => 2,
                Self::Dragon => 3,
                Self::StarwatchDone => 8,
                Self::Theft | Self::JoinQuietHand => -1,
                Self::JoinStarwatch => -3,
                Self::Murder => -6,
                _ => 0,
            },
        }
    }
}

#[derive(Clone, Debug)]
struct CompanionRecord {
    kind: CompanionKind,
    order: CompanionOrderMode,
    loyalty: i16,
    sworn: bool,
    hp: f32,
    max_hp: f32,
    chapters_done: u8,
    wait_pos: Option<[i32; 3]>,
    last_gift_day: i64,
    deeds_day: i64,
    deeds_today: HashMap<CompanionDeed, u8>,
}

impl CompanionRecord {
    fn new(kind: CompanionKind) -> Self {
        let max_hp = kind.base_max_hp();
        Self {
            kind,
            order: CompanionOrderMode::Unmet,
            loyalty: CompanionKind::INITIAL_LOYALTY,
            sworn: false,
            hp: max_hp,
            max_hp,
            chapters_done: 0,
            wait_pos: None,
            last_gift_day: -1,
            deeds_day: -1,
            deeds_today: HashMap::new(),
        }
    }

    const fn to_summary(&self) -> CompanionSummary {
        CompanionSummary {
            kind: self.kind,
            order: self.order,
            loyalty: self.loyalty,
            sworn: self.sworn,
            hp: self.hp,
            max_hp: self.max_hp,
            chapters_done: self.chapters_done,
            wait_pos: self.wait_pos,
        }
    }
}

// ── Co-Op Party State ────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
struct PartyRecord {
    party_id: i64,
    leader_uuid: String,
    members: Vec<String>,
    shared_buffs: u16,
}

/// Outcome of executing a Co-Op Party invite/accept/leave/kick/roster command.
#[derive(Clone, Debug)]
pub struct PartyActionOutcome {
    /// Whether the requested party action succeeded.
    pub accepted: bool,
    /// Human-readable feedback message.
    pub message: String,
    /// Affected member UUIDs paired with their updated `PartyRosterSync` packet.
    pub sync_packets: Vec<(String, StoryS2C)>,
}

// ── Authoritative Slice D4 Server Engine ─────────────────────────────────────────────────────────

/// Authoritative server-side Slice D4 engine managing Walled Capitals, Lairs, Field Bosses &
/// Dragons, instanced per-player boss loot, Outlaw events, Factions, Companions, Co-Op Parties,
/// and the world-scoped Hollow Crown main story.
pub struct StoryAndBossEngine {
    seed: i64,
    next_lair_id: i64,
    next_encounter_id: i64,
    next_drop_id: i64,
    next_outlaw_event_id: i64,
    next_party_id: i64,
    capitals: BTreeMap<i64, GeneratedCapitalLayout>,
    lairs: BTreeMap<i64, LairInstance>,
    encounters: BTreeMap<i64, BossEncounter>,
    instanced_loot: BTreeMap<i64, BossInstancedLootDrop>,
    outlaw_events: BTreeMap<i64, OutlawEventSummary>,
    factions: BTreeMap<(String, FactionKind), FactionStandingRecord>,
    companions: BTreeMap<(String, CompanionKind), CompanionRecord>,
    parties: BTreeMap<i64, PartyRecord>,
    party_invites: HashMap<String, i64>,
    player_names: HashMap<String, String>,
    story_flags: BTreeMap<String, String>,
    shards_found: u8,
    active_vault_lair_id: Option<i64>,
    compass_target: Option<[i32; 3]>,
    hollow_king_slain: bool,
}

impl StoryAndBossEngine {
    /// Creates a fresh in-memory Slice D4 engine for `seed`.
    #[must_use]
    pub fn new(seed: i64) -> Self {
        Self {
            seed,
            next_lair_id: 1,
            next_encounter_id: 1,
            next_drop_id: 1,
            next_outlaw_event_id: 1,
            next_party_id: 1,
            capitals: BTreeMap::new(),
            lairs: BTreeMap::new(),
            encounters: BTreeMap::new(),
            instanced_loot: BTreeMap::new(),
            outlaw_events: BTreeMap::new(),
            factions: BTreeMap::new(),
            companions: BTreeMap::new(),
            parties: BTreeMap::new(),
            party_invites: HashMap::new(),
            player_names: HashMap::new(),
            story_flags: BTreeMap::new(),
            shards_found: 0,
            active_vault_lair_id: None,
            compass_target: None,
            hollow_king_slain: false,
        }
    }

    // ── SQLite Persistence (`V0005__slice_d4`) ───────────────────────────────────────────────────

    /// Loads all persisted Slice D4 tables from `<world>/guildmark/chronicle.sqlite`.
    #[allow(clippy::too_many_lines)]
    pub fn load_from_conn(seed: i64, conn: &Connection) -> Result<Self, rusqlite::Error> {
        let mut engine = Self::new(seed);

        // 1. capital_states
        {
            let mut stmt = conn.prepare(
                "SELECT capital_id, name, macro_x, macro_z, center_x, base_y, keep_y, center_z,
                        harbour_dir, discovered_mask, gates_open_mask
                 FROM capital_states",
            )?;
            let rows = stmt.query_map([], |row| {
                let macro_x: i32 = row.get(2)?;
                let macro_z: i32 = row.get(3)?;
                let site = CapitalSite {
                    x: row.get(4)?,
                    z: row.get(7)?,
                    base_y: row.get(5)?,
                    keep_y: row.get(6)?,
                    harbour: harbour_dir_from_i32(row.get(8)?),
                    macro_x,
                    macro_z,
                };
                let mut layout = generate_capital_layout(seed, site);
                layout.capital_id = row.get(0)?;
                layout.name = row.get(1)?;
                layout.discovered_mask = row.get::<_, i64>(9)? as u32;
                layout.gates_open_mask = row.get::<_, i64>(10)? as u8;
                Ok(layout)
            })?;
            for r in rows {
                let cap = r?;
                engine.capitals.insert(cap.capital_id, cap);
            }
        }

        // 2. lair_clears
        {
            let mut stmt = conn.prepare(
                "SELECT lair_id, theme, name, rank, major, vault_shard, origin_x, origin_y,
                        origin_z, boss_mist_open, cleared, rooms_cleared
                 FROM lair_clears",
            )?;
            let rows = stmt.query_map([], |row| {
                let lair_id: i64 = row.get(0)?;
                let theme_raw = row.get::<_, i64>(1)? as u8;
                let theme = LairThemeKind::from_u8(theme_raw).unwrap_or(LairThemeKind::SpiderDen);
                let name: String = row.get(2)?;
                let rank = row.get::<_, i64>(3)? as u8;
                let major = row.get::<_, i64>(4)? != 0;
                let shard_raw: i64 = row.get(5)?;
                let vault_shard = (shard_raw >= 0).then_some(shard_raw as u8);
                let origin = [row.get(6)?, row.get(7)?, row.get(8)?];
                let boss_mist_open = row.get::<_, i64>(9)? != 0;
                let cleared = row.get::<_, i64>(10)? != 0;
                let rooms_cleared = row.get::<_, i64>(11)? as usize;

                let mut inst =
                    generate_lair_blueprint(seed, lair_id, theme, rank, major, vault_shard, origin);
                inst.name = name;
                inst.boss_mist_open = boss_mist_open;
                inst.cleared = cleared;
                if cleared {
                    for rm in &mut inst.rooms {
                        rm.status = LairRoomStatus::Cleared;
                        rm.remaining_foes = 0;
                    }
                } else {
                    for rm in inst.rooms.iter_mut().take(rooms_cleared) {
                        rm.status = LairRoomStatus::Cleared;
                        rm.remaining_foes = 0;
                    }
                    if boss_mist_open && let Some(boss_rm) = inst.rooms.last_mut() {
                        boss_rm.status = LairRoomStatus::Unexplored;
                    }
                }
                Ok(inst)
            })?;
            for r in rows {
                let lair = r?;
                engine.next_lair_id = engine.next_lair_id.max(lair.lair_id + 1);
                engine.lairs.insert(lair.lair_id, lair);
            }
        }

        // 3. boss_encounters
        {
            let mut stmt = conn.prepare(
                "SELECT encounter_id, entity_id, kind, name, x, y, z, tier, phase, hp, max_hp,
                        posture, max_posture, coop_player_count, hp_scale_mult, linked_lair_id,
                        linked_courtier, slain, participants_csv
                 FROM boss_encounters",
            )?;
            let rows = stmt.query_map([], |row| {
                let kind_str: String = row.get(2)?;
                let kind = BossKind::from_id_str(&kind_str).unwrap_or(BossKind::HillTroll);
                let linked_lair_raw: i64 = row.get(15)?;
                let linked_courtier_raw = row.get::<_, i64>(16)? as u8;
                let participants_csv: String = row.get(18)?;
                let participants: BTreeSet<String> = participants_csv
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .collect();
                Ok(BossEncounter {
                    encounter_id: row.get(0)?,
                    entity_id: row.get(1)?,
                    kind,
                    name: row.get(3)?,
                    pos: [row.get(4)?, row.get(5)?, row.get(6)?],
                    tier: row.get::<_, i64>(7)? as u8,
                    phase: row.get::<_, i64>(8)? as u8,
                    hp: row.get::<_, f64>(9)? as f32,
                    max_hp: row.get::<_, f64>(10)? as f32,
                    posture: row.get::<_, f64>(11)? as f32,
                    max_posture: row.get::<_, f64>(12)? as f32,
                    stagger_ticks: 0,
                    telegraph: BossTelegraphKind::None,
                    telegraph_ticks: 0,
                    coop_player_count: row.get::<_, i64>(13)? as u8,
                    hp_scale_mult: row.get::<_, f64>(14)? as f32,
                    linked_lair_id: (linked_lair_raw >= 0).then_some(linked_lair_raw),
                    linked_courtier: CourtierKind::from_u8(linked_courtier_raw).ok(),
                    slain: row.get::<_, i64>(17)? != 0,
                    participants,
                })
            })?;
            for r in rows {
                let enc = r?;
                engine.next_encounter_id = engine.next_encounter_id.max(enc.encounter_id + 1);
                engine.encounters.insert(enc.encounter_id, enc);
            }
        }

        // 4. boss_instanced_loot
        {
            let mut stmt = conn.prepare(
                "SELECT drop_id, encounter_id, boss_kind, boss_name, recipient_uuid,
                        guild_marks, xp, items_encoded, claimed
                 FROM boss_instanced_loot",
            )?;
            let rows = stmt.query_map([], |row| {
                let kind_str: String = row.get(2)?;
                let boss_kind = BossKind::from_id_str(&kind_str).unwrap_or(BossKind::HillTroll);
                let items_encoded: String = row.get(7)?;
                Ok(BossInstancedLootDrop {
                    drop_id: row.get(0)?,
                    encounter_id: row.get(1)?,
                    boss_kind,
                    boss_name: row.get(3)?,
                    recipient_uuid: row.get(4)?,
                    guild_marks: row.get(5)?,
                    xp: row.get::<_, i64>(6)? as u32,
                    items: decode_loot_items(&items_encoded),
                    claimed: row.get::<_, i64>(8)? != 0,
                })
            })?;
            for r in rows {
                let drop = r?;
                engine.next_drop_id = engine.next_drop_id.max(drop.drop_id + 1);
                engine.instanced_loot.insert(drop.drop_id, drop);
            }
        }

        // 5. faction_standings
        {
            let mut stmt = conn.prepare(
                "SELECT player_uuid, faction_id, rank, reputation, chapters_done, expelled
                 FROM faction_standings",
            )?;
            let rows = stmt.query_map([], |row| {
                let player_uuid: String = row.get(0)?;
                let fid: String = row.get(1)?;
                let rec = FactionStandingRecord {
                    rank: row.get::<_, i64>(2)? as u8,
                    reputation: row.get(3)?,
                    chapters_done: row.get::<_, i64>(4)? as u8,
                    expelled: row.get::<_, i64>(5)? != 0,
                };
                Ok((player_uuid, fid, rec))
            })?;
            for r in rows {
                let (uuid, fid, rec) = r?;
                if let Some(kind) = FactionKind::from_id_str(&fid) {
                    engine.factions.insert((uuid, kind), rec);
                }
            }
        }

        // 6. companions
        {
            let mut stmt = conn.prepare(
                "SELECT player_uuid, companion_id, order_mode, loyalty, sworn, hp, max_hp,
                        chapters_done, wait_x, wait_y, wait_z, last_gift_day
                 FROM companions",
            )?;
            let rows = stmt.query_map([], |row| {
                let player_uuid: String = row.get(0)?;
                let cid: String = row.get(1)?;
                let order_str: String = row.get(2)?;
                let wait_x: Option<i32> = row.get(8)?;
                let wait_y: Option<i32> = row.get(9)?;
                let wait_z: Option<i32> = row.get(10)?;
                let wait_pos = match (wait_x, wait_y, wait_z) {
                    (Some(x), Some(y), Some(z)) => Some([x, y, z]),
                    _ => None,
                };
                Ok((
                    player_uuid,
                    cid,
                    order_str,
                    row.get::<_, i64>(3)? as i16,
                    row.get::<_, i64>(4)? != 0,
                    row.get::<_, f64>(5)? as f32,
                    row.get::<_, f64>(6)? as f32,
                    row.get::<_, i64>(7)? as u8,
                    wait_pos,
                    row.get::<_, i64>(11)?,
                ))
            })?;
            for r in rows {
                let (
                    uuid,
                    cid,
                    order_str,
                    loyalty,
                    sworn,
                    hp,
                    max_hp,
                    chapters_done,
                    wait_pos,
                    last_gift_day,
                ) = r?;
                if let Some(kind) = CompanionKind::from_id_str(&cid) {
                    engine.companions.insert(
                        (uuid, kind),
                        CompanionRecord {
                            kind,
                            order: CompanionOrderMode::from_id_str(&order_str)
                                .unwrap_or(CompanionOrderMode::CampWaiting),
                            loyalty,
                            sworn,
                            hp,
                            max_hp,
                            chapters_done,
                            wait_pos,
                            last_gift_day,
                            deeds_day: -1,
                            deeds_today: HashMap::new(),
                        },
                    );
                }
            }
        }

        // 7. parties
        {
            let mut stmt = conn.prepare(
                "SELECT party_id, leader_uuid, members_csv, shared_buffs FROM parties",
            )?;
            let rows = stmt.query_map([], |row| {
                let members_csv: String = row.get(2)?;
                let members: Vec<String> = members_csv
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .collect();
                Ok(PartyRecord {
                    party_id: row.get(0)?,
                    leader_uuid: row.get(1)?,
                    members,
                    shared_buffs: row.get::<_, i64>(3)? as u16,
                })
            })?;
            for r in rows {
                let p = r?;
                engine.next_party_id = engine.next_party_id.max(p.party_id + 1);
                engine.parties.insert(p.party_id, p);
            }
        }

        // 8. story_flags
        {
            let mut stmt = conn.prepare("SELECT flag_key, flag_value FROM story_flags")?;
            let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
            for r in rows {
                let (k, v) = r?;
                engine.story_flags.insert(k, v);
            }
        }

        engine.hydrate_hollow_crown_from_flags();
        Ok(engine)
    }

    /// Persists the entire Slice D4 engine state atomically inside a single SQLite savepoint/transaction.
    #[allow(clippy::too_many_lines)]
    pub fn save_to_conn(&self, conn: &Connection) -> Result<(), rusqlite::Error> {
        let now = unix_now_secs();
        conn.execute_batch("SAVEPOINT d4_story_save;")?;

        let result: Result<(), rusqlite::Error> = (|| {
            for cap in self.capitals.values() {
                conn.execute(
                    "INSERT INTO capital_states
                        (capital_id, name, macro_x, macro_z, center_x, base_y, keep_y, center_z,
                         harbour_dir, discovered_mask, gates_open_mask, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                     ON CONFLICT(capital_id) DO UPDATE SET
                        name = excluded.name,
                        discovered_mask = excluded.discovered_mask,
                        gates_open_mask = excluded.gates_open_mask,
                        updated_at = excluded.updated_at",
                    params![
                        cap.capital_id,
                        cap.name,
                        cap.macro_x,
                        cap.macro_z,
                        cap.center_x,
                        cap.base_y,
                        cap.keep_y,
                        cap.center_z,
                        harbour_dir_to_i32(cap.harbour),
                        i64::from(cap.discovered_mask),
                        i64::from(cap.gates_open_mask),
                        now,
                    ],
                )?;
            }

            for lair in self.lairs.values() {
                conn.execute(
                    "INSERT INTO lair_clears
                        (lair_id, theme, name, rank, major, vault_shard, origin_x, origin_y,
                         origin_z, boss_mist_open, cleared, rooms_cleared, room_count, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                     ON CONFLICT(lair_id) DO UPDATE SET
                        boss_mist_open = excluded.boss_mist_open,
                        cleared = excluded.cleared,
                        rooms_cleared = excluded.rooms_cleared,
                        updated_at = excluded.updated_at",
                    params![
                        lair.lair_id,
                        i64::from(lair.theme as u8),
                        lair.name,
                        i64::from(lair.rank),
                        i64::from(lair.major),
                        lair.vault_shard.map_or(-1i64, i64::from),
                        lair.origin[0],
                        lair.origin[1],
                        lair.origin[2],
                        i64::from(lair.boss_mist_open),
                        i64::from(lair.cleared),
                        lair.cleared_room_count() as i64,
                        lair.rooms.len() as i64,
                        now,
                    ],
                )?;
            }

            for enc in self.encounters.values() {
                let participants_csv: String = enc
                    .participants
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(",");
                conn.execute(
                    "INSERT INTO boss_encounters
                        (encounter_id, entity_id, kind, name, x, y, z, tier, phase, hp, max_hp,
                         posture, max_posture, coop_player_count, hp_scale_mult, linked_lair_id,
                         linked_courtier, slain, participants_csv, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)
                     ON CONFLICT(encounter_id) DO UPDATE SET
                        phase = excluded.phase,
                        hp = excluded.hp,
                        max_hp = excluded.max_hp,
                        posture = excluded.posture,
                        coop_player_count = excluded.coop_player_count,
                        hp_scale_mult = excluded.hp_scale_mult,
                        slain = excluded.slain,
                        participants_csv = excluded.participants_csv,
                        updated_at = excluded.updated_at",
                    params![
                        enc.encounter_id,
                        enc.entity_id,
                        enc.kind.id_str(),
                        enc.name,
                        enc.pos[0],
                        enc.pos[1],
                        enc.pos[2],
                        i64::from(enc.tier),
                        i64::from(enc.phase),
                        f64::from(enc.hp),
                        f64::from(enc.max_hp),
                        f64::from(enc.posture),
                        f64::from(enc.max_posture),
                        i64::from(enc.coop_player_count),
                        f64::from(enc.hp_scale_mult),
                        enc.linked_lair_id.unwrap_or(-1),
                        enc.linked_courtier.map_or(0i64, |c| i64::from(c as u8)),
                        i64::from(enc.slain),
                        participants_csv,
                        now,
                    ],
                )?;
            }

            for drop in self.instanced_loot.values() {
                conn.execute(
                    "INSERT INTO boss_instanced_loot
                        (drop_id, encounter_id, boss_kind, boss_name, recipient_uuid,
                         guild_marks, xp, items_encoded, claimed, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     ON CONFLICT(drop_id) DO UPDATE SET
                        claimed = excluded.claimed",
                    params![
                        drop.drop_id,
                        drop.encounter_id,
                        drop.boss_kind.id_str(),
                        drop.boss_name,
                        drop.recipient_uuid,
                        drop.guild_marks,
                        i64::from(drop.xp),
                        encode_loot_items(&drop.items),
                        i64::from(drop.claimed),
                        now,
                    ],
                )?;
            }

            for ((uuid, kind), st) in &self.factions {
                conn.execute(
                    "INSERT INTO faction_standings
                        (player_uuid, faction_id, rank, reputation, chapters_done, expelled, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(player_uuid, faction_id) DO UPDATE SET
                        rank = excluded.rank,
                        reputation = excluded.reputation,
                        chapters_done = excluded.chapters_done,
                        expelled = excluded.expelled,
                        updated_at = excluded.updated_at",
                    params![
                        uuid,
                        kind.id_str(),
                        i64::from(st.rank),
                        st.reputation,
                        i64::from(st.chapters_done),
                        i64::from(st.expelled),
                        now,
                    ],
                )?;
            }

            for ((uuid, kind), comp) in &self.companions {
                let (wx, wy, wz) = match comp.wait_pos {
                    Some([x, y, z]) => (Some(x), Some(y), Some(z)),
                    None => (None, None, None),
                };
                conn.execute(
                    "INSERT INTO companions
                        (player_uuid, companion_id, order_mode, loyalty, sworn, hp, max_hp,
                         chapters_done, wait_x, wait_y, wait_z, last_gift_day, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                     ON CONFLICT(player_uuid, companion_id) DO UPDATE SET
                        order_mode = excluded.order_mode,
                        loyalty = excluded.loyalty,
                        sworn = excluded.sworn,
                        hp = excluded.hp,
                        max_hp = excluded.max_hp,
                        chapters_done = excluded.chapters_done,
                        wait_x = excluded.wait_x,
                        wait_y = excluded.wait_y,
                        wait_z = excluded.wait_z,
                        last_gift_day = excluded.last_gift_day,
                        updated_at = excluded.updated_at",
                    params![
                        uuid,
                        kind.id_str(),
                        comp.order.id_str(),
                        i64::from(comp.loyalty),
                        i64::from(comp.sworn),
                        f64::from(comp.hp),
                        f64::from(comp.max_hp),
                        i64::from(comp.chapters_done),
                        wx,
                        wy,
                        wz,
                        comp.last_gift_day,
                        now,
                    ],
                )?;
            }

            conn.execute("DELETE FROM parties", [])?;
            for p in self.parties.values() {
                conn.execute(
                    "INSERT INTO parties (party_id, leader_uuid, members_csv, shared_buffs, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        p.party_id,
                        p.leader_uuid,
                        p.members.join(","),
                        i64::from(p.shared_buffs),
                        now,
                    ],
                )?;
            }

            conn.execute("DELETE FROM story_flags", [])?;
            for (k, v) in &self.story_flags {
                conn.execute(
                    "INSERT INTO story_flags (flag_key, flag_value, updated_at)
                     VALUES (?1, ?2, ?3)",
                    params![k, v, now],
                )?;
            }
            Ok(())
        })();

        match result {
            Ok(()) => {
                conn.execute_batch("RELEASE SAVEPOINT d4_story_save;")?;
                Ok(())
            }
            Err(err) => {
                let _ = conn
                    .execute_batch("ROLLBACK TO SAVEPOINT d4_story_save; RELEASE SAVEPOINT d4_story_save;");
                Err(err)
            }
        }
    }

    // ── Walled Capitals ──────────────────────────────────────────────────────────────────────────

    /// Ensures a 64×64 chunk Walled Capital blueprint exists for a surveyed `guildmark-world`
    /// [`CapitalSite`] and returns it.
    pub fn ensure_capital_for_site(&mut self, site: CapitalSite) -> &GeneratedCapitalLayout {
        let id = capital_id_for_macro(site.macro_x, site.macro_z);
        let seed = self.seed;
        self.capitals
            .entry(id)
            .or_insert_with(|| generate_capital_layout(seed, site))
    }

    /// Returns a generated Capital layout by ID, if registered.
    #[must_use]
    pub fn capital(&self, capital_id: i64) -> Option<&GeneratedCapitalLayout> {
        self.capitals.get(&capital_id)
    }

    /// Marks a district discovered inside a Walled Capital and returns the updated wire packet.
    pub fn discover_capital_district(
        &mut self,
        capital_id: i64,
        kind: CapitalDistrictKind,
    ) -> Option<StoryS2C> {
        let cap = self.capitals.get_mut(&capital_id)?;
        cap.discovered_mask |= 1u32 << (kind as u8);
        let summary = cap.to_wire_summary();
        self.story_flags.insert(
            format!("capital.{capital_id}.visited"),
            "true".to_owned(),
        );
        Some(StoryS2C::CapitalLayoutSync { layout: summary })
    }

    // ── Multi-Room Lairs & Dungeons ──────────────────────────────────────────────────────────────

    /// Generates and registers a new multi-room Lair or Courtier Vault.
    pub fn create_lair(
        &mut self,
        theme: LairThemeKind,
        rank: u8,
        major: bool,
        vault_shard: Option<u8>,
        origin: [i32; 3],
    ) -> LairProgressSummary {
        let lair_id = self.next_lair_id;
        self.next_lair_id += 1;
        let inst = generate_lair_blueprint(
            self.seed,
            lair_id,
            theme,
            rank,
            major,
            vault_shard,
            origin,
        );
        let summary = inst.to_wire_summary();
        self.lairs.insert(lair_id, inst);
        summary
    }

    /// Returns a Lair instance by ID.
    #[must_use]
    pub fn lair(&self, lair_id: i64) -> Option<&LairInstance> {
        self.lairs.get(&lair_id)
    }

    /// Transitions a Lair room into [`LairRoomStatus::Active`] (or `Cleared` if unguarded)
    /// when a player enters it.
    pub fn enter_lair_room(&mut self, lair_id: i64, room_index: u8) -> Option<StoryS2C> {
        let lair = self.lairs.get_mut(&lair_id)?;
        let room = lair.rooms.get_mut(usize::from(room_index))?;
        let mut sfx = None;
        if room.status == LairRoomStatus::Unexplored {
            if room.remaining_foes == 0 {
                room.status = LairRoomStatus::Cleared;
            } else {
                room.status = LairRoomStatus::Active;
                sfx = Some(SFX_DUNGEON_STIR.to_owned());
            }
        }
        recompute_lair_mist_gate(lair);
        Some(StoryS2C::LairProgressSync {
            progress: lair.to_wire_summary(),
            sfx_cue: sfx,
        })
    }

    /// Decrements remaining foes in `room_index` and unlocks the Boss mist gate once all
    /// mandatory combat halls along the main path are cleared.
    pub fn defeat_lair_room_foes(
        &mut self,
        lair_id: i64,
        room_index: u8,
        defeated: u16,
    ) -> Option<StoryS2C> {
        let lair = self.lairs.get_mut(&lair_id)?;
        let room = lair.rooms.get_mut(usize::from(room_index))?;
        room.remaining_foes = room.remaining_foes.saturating_sub(defeated);
        if room.remaining_foes == 0 {
            room.status = LairRoomStatus::Cleared;
        }
        let was_open = lair.boss_mist_open;
        recompute_lair_mist_gate(lair);
        let sfx = if !was_open && lair.boss_mist_open {
            Some(SFX_STORY_DISCOVER.to_owned())
        } else {
            None
        };
        Some(StoryS2C::LairProgressSync {
            progress: lair.to_wire_summary(),
            sfx_cue: sfx,
        })
    }

    /// Handles a player attempting to step through a Lair's boss-room mist gate.
    pub fn cross_lair_mist_gate(&mut self, lair_id: i64) -> Option<(bool, StoryS2C)> {
        let lair = self.lairs.get_mut(&lair_id)?;
        if !lair.boss_mist_open {
            return Some((
                false,
                StoryS2C::LairProgressSync {
                    progress: lair.to_wire_summary(),
                    sfx_cue: Some(SFX_DUNGEON_MIST_DENY.to_owned()),
                },
            ));
        }
        if let Some(boss_room) = lair.rooms.last_mut()
            && boss_room.status != LairRoomStatus::Cleared
        {
            boss_room.status = LairRoomStatus::Active;
        }
        Some((
            true,
            StoryS2C::LairProgressSync {
                progress: lair.to_wire_summary(),
                sfx_cue: Some(SFX_DUNGEON_MIST_PASS.to_owned()),
            },
        ))
    }

    // ── Field Bosses, Custom Enemies & Elder Dragons ─────────────────────────────────────────────

    /// Spawns a custom enemy, Field Boss, Elder Dragon, or Hollow King encounter with Co-Op HP
    /// scaling (`1 + 0.45 * (n - 1)`) and progression-tier scaling (`+35%` per tier above Tier 1).
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_boss_encounter(
        &mut self,
        kind: BossKind,
        custom_name: Option<String>,
        entity_id: i32,
        pos: [i32; 3],
        tier: u8,
        nearby_players: &[String],
        linked_lair_id: Option<i64>,
        linked_courtier: Option<CourtierKind>,
    ) -> BossSpawnOutcome {
        let encounter_id = self.next_encounter_id;
        self.next_encounter_id += 1;

        let participants: BTreeSet<String> = nearby_players.iter().cloned().collect();
        let coop_count = (participants.len().max(1)).min(u8::MAX as usize) as u8;
        let hp_scale_mult = BossKind::coop_hp_multiplier(coop_count);
        let tier_clamped = tier.max(1);
        let scaled_max_hp =
            kind.base_max_hp() * BossKind::tier_hp_multiplier(tier_clamped) * hp_scale_mult;
        let max_posture = kind.base_max_posture();
        let name = custom_name.unwrap_or_else(|| kind.default_title().to_owned());

        let enc = BossEncounter {
            encounter_id,
            entity_id,
            kind,
            name,
            pos,
            tier: tier_clamped,
            phase: 1,
            hp: scaled_max_hp,
            max_hp: scaled_max_hp,
            posture: 0.0,
            max_posture,
            stagger_ticks: 0,
            telegraph: BossTelegraphKind::None,
            telegraph_ticks: 0,
            coop_player_count: coop_count,
            hp_scale_mult,
            linked_lair_id,
            linked_courtier,
            slain: false,
            participants,
        };

        let sync_packet = StoryS2C::BossEncounterSync {
            boss: enc.to_boss_bar(),
            music_key: kind.music_key(1).map(ToOwned::to_owned),
            sfx_cue: Some(if kind.is_boss() {
                kind.intro_sfx().to_owned()
            } else {
                SFX_BOSS_APPEAR.to_owned()
            }),
        };
        self.encounters.insert(encounter_id, enc);

        BossSpawnOutcome {
            encounter_id,
            scaled_max_hp,
            hp_scale_mult,
            sync_packet,
        }
    }

    /// Updates Co-Op participation when additional players enter a boss arena mid-fight, scaling
    /// `max_hp` cleanly upward (`1 + 0.45 * (n - 1)`) while preserving current HP fraction.
    pub fn sync_boss_nearby_players(
        &mut self,
        encounter_id: i64,
        nearby_players: &[String],
    ) -> Option<StoryS2C> {
        let enc = self.encounters.get_mut(&encounter_id)?;
        if enc.slain {
            return None;
        }
        for p in nearby_players {
            enc.participants.insert(p.clone());
        }
        let new_count = (enc.participants.len().max(1)).min(u8::MAX as usize) as u8;
        if new_count > enc.coop_player_count {
            let hp_frac = (enc.hp / enc.max_hp.max(1.0)).clamp(0.0, 1.0);
            enc.coop_player_count = new_count;
            enc.hp_scale_mult = BossKind::coop_hp_multiplier(new_count);
            enc.max_hp = enc.kind.base_max_hp()
                * BossKind::tier_hp_multiplier(enc.tier)
                * enc.hp_scale_mult;
            enc.hp = (enc.max_hp * hp_frac).max(1.0);
        }
        Some(StoryS2C::BossEncounterSync {
            boss: enc.to_boss_bar(),
            music_key: enc.kind.music_key(enc.phase).map(ToOwned::to_owned),
            sfx_cue: None,
        })
    }

    /// Applies HP and posture damage to a Boss encounter, driving multi-phase transitions,
    /// stance-break staggers, **independent instanced per-player loot** on kill, and
    /// **world-scoped Hollow Crown story flag progression**.
    #[allow(clippy::too_many_lines)]
    pub fn apply_boss_damage(
        &mut self,
        encounter_id: i64,
        attacker_uuid: &str,
        hp_damage: f32,
        posture_damage: f32,
        nearby_coop_uuids: &[String],
    ) -> Option<BossDamageOutcome> {
        let (
            kind,
            boss_name,
            tier,
            linked_lair_id,
            linked_courtier,
            participants,
            phase_shifted,
            stance_broken,
            slain,
            boss_sync,
        ) = {
            let enc = self.encounters.get_mut(&encounter_id)?;
            if enc.slain {
                return None;
            }
            if !attacker_uuid.is_empty() {
                enc.participants.insert(attacker_uuid.to_owned());
            }
            for u in nearby_coop_uuids {
                if !u.is_empty() {
                    enc.participants.insert(u.clone());
                }
            }
            // Dynamically scale up if new Co-Op fighters joined on this blow
            let total_fighters = (enc.participants.len().max(1)).min(u8::MAX as usize) as u8;
            if total_fighters > enc.coop_player_count {
                let frac = (enc.hp / enc.max_hp.max(1.0)).clamp(0.0, 1.0);
                enc.coop_player_count = total_fighters;
                enc.hp_scale_mult = BossKind::coop_hp_multiplier(total_fighters);
                enc.max_hp = enc.kind.base_max_hp()
                    * BossKind::tier_hp_multiplier(enc.tier)
                    * enc.hp_scale_mult;
                enc.hp = (enc.max_hp * frac).max(1.0);
            }

            enc.hp = (enc.hp - hp_damage.max(0.0)).max(0.0);

            let mut stance_broken = false;
            if enc.stagger_ticks == 0 && posture_damage > 0.0 && enc.hp > 0.0 {
                enc.posture = (enc.posture + posture_damage).min(enc.max_posture);
                if enc.posture >= enc.max_posture {
                    enc.stagger_ticks = BOSS_STANCE_BREAK_TICKS;
                    enc.posture = 0.0;
                    enc.telegraph = BossTelegraphKind::None;
                    enc.telegraph_ticks = 0;
                    stance_broken = true;
                }
            }

            let mut phase_shifted = false;
            let frac = enc.hp / enc.max_hp.max(1.0);
            let max_phases = enc.kind.max_phases();
            if enc.hp > 0.0 {
                if max_phases == 2 && enc.phase == 1 && frac <= 0.50 {
                    enc.phase = 2;
                    enc.telegraph = default_phase_telegraph(enc.kind, 2);
                    enc.telegraph_ticks = 26;
                    phase_shifted = true;
                } else if max_phases >= 3 {
                    if enc.phase == 1 && frac <= 2.0 / 3.0 {
                        enc.phase = 2;
                        enc.telegraph = default_phase_telegraph(enc.kind, 2);
                        enc.telegraph_ticks = 28;
                        phase_shifted = true;
                    } else if enc.phase == 2 && frac <= 1.0 / 3.0 {
                        enc.phase = 3;
                        enc.telegraph = default_phase_telegraph(enc.kind, 3);
                        enc.telegraph_ticks = 30;
                        phase_shifted = true;
                    }
                }
            }

            let slain = enc.hp <= 0.0;
            if slain {
                enc.slain = true;
                enc.telegraph = BossTelegraphKind::None;
                enc.telegraph_ticks = 0;
            }

            let sfx_cue = if slain {
                Some(enc.kind.death_sfx().to_owned())
            } else if phase_shifted {
                Some(enc.kind.phase_shift_sfx().to_owned())
            } else {
                None
            };

            let boss_sync = StoryS2C::BossEncounterSync {
                boss: enc.to_boss_bar(),
                music_key: if slain {
                    None
                } else {
                    enc.kind.music_key(enc.phase).map(ToOwned::to_owned)
                },
                sfx_cue,
            };

            (
                enc.kind,
                enc.name.clone(),
                enc.tier,
                enc.linked_lair_id,
                enc.linked_courtier,
                enc.participants.clone(),
                phase_shifted,
                stance_broken,
                slain,
                boss_sync,
            )
        };

        if !slain {
            return Some(BossDamageOutcome {
                boss_sync,
                phase_shifted,
                stance_broken,
                slain: false,
                vanquished_packet: None,
                instanced_drops: Vec::new(),
                lair_sync: None,
                story_sync: None,
            });
        }

        // Boss vanquished: record world-scoped story flags
        self.story_flags.insert(
            format!("boss.slain.{}.{}", kind.id_str(), encounter_id),
            "true".to_owned(),
        );
        let kill_key = format!("boss.kills.{}", kind.id_str());
        let prev_kills = self
            .story_flags
            .get(&kill_key)
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(0);
        self.story_flags
            .insert(kill_key, (prev_kills + 1).to_string());

        // Roll independent instanced boss loot for every participating player
        let mut instanced_drops = Vec::with_capacity(participants.len());
        if kind.is_boss() {
            for recipient in &participants {
                let drop = self.roll_instanced_boss_loot(
                    encounter_id,
                    kind,
                    &boss_name,
                    tier,
                    linked_courtier,
                    recipient,
                );
                let pkt = StoryS2C::BossLootDropped { drop: drop.clone() };
                self.instanced_loot.insert(drop.drop_id, drop.clone());
                instanced_drops.push((recipient.clone(), drop, pkt));
            }
        }

        // Clear linked Lair (and infer vault courtier if applicable)
        let mut resolved_courtier = linked_courtier;
        let lair_sync = if let Some(lid) = linked_lair_id {
            if let Some(lair) = self.lairs.get_mut(&lid) {
                lair.cleared = true;
                lair.boss_mist_open = true;
                for rm in &mut lair.rooms {
                    rm.status = LairRoomStatus::Cleared;
                    rm.remaining_foes = 0;
                }
                if resolved_courtier.is_none() {
                    resolved_courtier = lair.vault_shard.and_then(CourtierKind::for_shard_index);
                }
                Some(StoryS2C::LairProgressSync {
                    progress: lair.to_wire_summary(),
                    sfx_cue: Some(SFX_STORY_DISCOVER.to_owned()),
                })
            } else {
                None
            }
        } else {
            None
        };

        // Advance world-scoped Hollow Crown story arc
        let story_sync = if kind == BossKind::HollowKing {
            Some(self.finish_hollow_crown())
        } else if let Some(courtier) = resolved_courtier {
            Some(self.record_courtier_slain(courtier))
        } else {
            // Even standalone Field Boss kills sync updated world story flags
            Some(StoryS2C::HollowCrownSync {
                progress: self.hollow_crown_progress(),
                chapter_banner_title: None,
                chapter_banner_subtitle: None,
                sfx_cue: None,
            })
        };

        let vanquished_packet = kind.is_boss().then(|| StoryS2C::BossVanquished {
            encounter_id,
            boss_kind: kind,
            boss_name: boss_name.clone(),
            banner_title: "FOE VANQUISHED".to_owned(),
            banner_subtitle: boss_name,
            sfx_cue: SFX_FOE_VANQUISHED.to_owned(),
        });

        Some(BossDamageOutcome {
            boss_sync,
            phase_shifted,
            stance_broken,
            slain: true,
            vanquished_packet,
            instanced_drops,
            lair_sync,
            story_sync,
        })
    }

    /// Advances stagger timers and attack telegraphs across active Boss encounters (`20 Hz` tick).
    pub fn tick_boss_encounters(&mut self, world_tick: u64) -> Vec<StoryS2C> {
        let mut updates = Vec::new();
        for enc in self.encounters.values_mut() {
            if enc.slain {
                continue;
            }
            let mut changed = false;
            if enc.stagger_ticks > 0 {
                enc.stagger_ticks -= 1;
                if enc.stagger_ticks == 0 {
                    changed = true;
                }
            } else if enc.telegraph_ticks > 0 {
                enc.telegraph_ticks -= 1;
                if enc.telegraph_ticks == 0 {
                    enc.telegraph = BossTelegraphKind::None;
                    changed = true;
                }
            } else if world_tick.is_multiple_of(80) && enc.kind.is_boss() {
                enc.telegraph = default_phase_telegraph(enc.kind, enc.phase);
                enc.telegraph_ticks = 22;
                changed = true;
            }
            if changed {
                updates.push(StoryS2C::BossEncounterSync {
                    boss: enc.to_boss_bar(),
                    music_key: enc.kind.music_key(enc.phase).map(ToOwned::to_owned),
                    sfx_cue: None,
                });
            }
        }
        updates
    }

    /// Returns an encounter by ID.
    #[must_use]
    pub fn encounter(&self, encounter_id: i64) -> Option<&BossEncounter> {
        self.encounters.get(&encounter_id)
    }

    /// Claims an independent instanced boss loot drop exclusively for `player_uuid`.
    pub fn claim_instanced_boss_loot(
        &mut self,
        player_uuid: &str,
        drop_id: i64,
    ) -> Result<StoryS2C, LootClaimError> {
        let Some(drop) = self.instanced_loot.get_mut(&drop_id) else {
            return Err(LootClaimError::NotFound);
        };
        if drop.recipient_uuid != player_uuid {
            return Err(LootClaimError::WrongRecipient);
        }
        if drop.claimed {
            return Err(LootClaimError::AlreadyClaimed);
        }
        drop.claimed = true;
        let items_granted = drop.items.iter().fold(0u16, |acc, item| acc.saturating_add(item.count));
        Ok(StoryS2C::BossLootClaimed {
            drop_id,
            guild_marks: drop.guild_marks,
            xp: drop.xp,
            items_granted,
        })
    }

    /// Lists all unclaimed instanced boss loot drops owned by `player_uuid`.
    #[must_use]
    pub fn unclaimed_loot_for(&self, player_uuid: &str) -> Vec<BossInstancedLootDrop> {
        self.instanced_loot
            .values()
            .filter(|d| !d.claimed && d.recipient_uuid == player_uuid)
            .cloned()
            .collect()
    }

    fn roll_instanced_boss_loot(
        &mut self,
        encounter_id: i64,
        boss_kind: BossKind,
        boss_name: &str,
        tier: u8,
        courtier: Option<CourtierKind>,
        recipient_uuid: &str,
    ) -> BossInstancedLootDrop {
        let drop_id = self.next_drop_id;
        self.next_drop_id += 1;

        let mut rng = splitmix64(
            (self.seed as u64)
                ^ (encounter_id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
                ^ fnv1a_str(recipient_uuid),
        );
        let tier_i64 = i64::from(tier.max(1));
        let base_marks = match boss_kind {
            BossKind::HollowKing => 150,
            BossKind::ElderDragon => 90,
            BossKind::FallenWarden | BossKind::HillTroll | BossKind::DuskRider => 20 + tier_i64 * 10,
            BossKind::Renegade | BossKind::OutlawCaptain => 16 + tier_i64 * 8,
            BossKind::HollowSoldier => 4,
        };
        let bonus_marks = (next_rand(&mut rng) % 11) as i64;
        let guild_marks = base_marks + bonus_marks;
        let xp = match boss_kind {
            BossKind::HollowKing => 1000,
            BossKind::ElderDragon => 600,
            BossKind::HillTroll | BossKind::DuskRider => 300,
            BossKind::FallenWarden => 250,
            BossKind::Renegade => 220,
            BossKind::OutlawCaptain => 160,
            BossKind::HollowSoldier => 30,
        };

        let mut items = Vec::new();
        // Boss signature trophy / relic
        let (sig_key, sig_name, sig_rarity) = signature_boss_loot(boss_kind);
        items.push(BossLootItem {
            item_key: sig_key.to_owned(),
            display_name: sig_name.to_owned(),
            count: 1,
            rarity: sig_rarity,
        });

        // Independently rolled per-player relic/cache bonus (varies per player UUID hash!)
        let bonus_table = [
            ("guildmark:guild_seal_ring", "Guild Seal Ring", BossLootRarity::Rare),
            ("guildmark:wardfire_ember", "Kindled Wardfire Ember", BossLootRarity::Uncommon),
            ("guildmark:relic_cache", "Sealed Relic Cache", BossLootRarity::Epic),
            ("guildmark:tempered_whetstone", "Tempered Whetstone", BossLootRarity::Uncommon),
        ];
        let pick = (next_rand(&mut rng) as usize) % bonus_table.len();
        let (b_key, b_name, b_rarity) = bonus_table[pick];
        items.push(BossLootItem {
            item_key: b_key.to_owned(),
            display_name: b_name.to_owned(),
            count: 1 + (next_rand(&mut rng) % 2) as u16,
            rarity: b_rarity,
        });

        if let Some(c) = courtier {
            items.push(BossLootItem {
                item_key: format!("guildmark:crown_shard_{}", c.shard_index()),
                display_name: format!("Hollow Crown Shard ({})", c.display_name()),
                count: 1,
                rarity: BossLootRarity::Relic,
            });
        }

        BossInstancedLootDrop {
            drop_id,
            encounter_id,
            boss_kind,
            boss_name: boss_name.to_owned(),
            recipient_uuid: recipient_uuid.to_owned(),
            guild_marks,
            xp,
            items,
            claimed: false,
        }
    }

    // ── Outlaw Ambush & Bounty Events ────────────────────────────────────────────────────────────

    /// Spawns a new Outlaw camp, ambush, raid, captive rescue, or captain bounty event.
    pub fn spawn_outlaw_event(
        &mut self,
        kind: OutlawEventKind,
        captain_name: &str,
        pos: [i32; 3],
        outlaw_count: u16,
        bounty_marks: i64,
    ) -> StoryS2C {
        let event_id = self.next_outlaw_event_id;
        self.next_outlaw_event_id += 1;
        let event = OutlawEventSummary {
            event_id,
            kind,
            captain_name: captain_name.to_owned(),
            x: pos[0],
            y: pos[1],
            z: pos[2],
            remaining_outlaws: outlaw_count.max(1),
            bounty_marks: bounty_marks.max(10),
            resolved: false,
        };
        self.outlaw_events.insert(event_id, event.clone());
        StoryS2C::OutlawEventSync { event }
    }

    /// Records an outlaw kill during `event_id`; slaying the captain breaks and routs the band
    /// immediately (`message.guildmark.outlaw_rout`), paying out the bounty to participating heroes.
    pub fn record_outlaw_defeat(
        &mut self,
        event_id: i64,
        captain_slain: bool,
        heroes: &[String],
    ) -> Option<OutlawResolutionOutcome> {
        let event = self.outlaw_events.get_mut(&event_id)?;
        if event.resolved {
            return None;
        }
        if captain_slain {
            event.remaining_outlaws = 0;
            event.resolved = true;
        } else {
            event.remaining_outlaws = event.remaining_outlaws.saturating_sub(1);
            if event.remaining_outlaws == 0 {
                event.resolved = true;
            }
        }
        let resolved = event.resolved;
        let bounty = event.bounty_marks;
        let snapshot = event.clone();

        let mut bounty_payouts = Vec::new();
        if resolved {
            self.story_flags
                .insert(format!("outlaw.event.{event_id}"), "resolved".to_owned());
            for h in heroes {
                bounty_payouts.push((h.clone(), bounty));
            }
        }

        Some(OutlawResolutionOutcome {
            sync_packet: StoryS2C::OutlawEventSync { event: snapshot },
            resolved,
            bounty_payouts,
        })
    }

    // ── Capital Factions ─────────────────────────────────────────────────────────────────────────

    /// Returns all three Capital Faction standings for `player_uuid`.
    #[must_use]
    pub fn faction_standings_for(&self, player_uuid: &str) -> Vec<FactionStandingSummary> {
        FactionKind::ALL
            .iter()
            .map(|&faction| {
                let rec = self
                    .factions
                    .get(&(player_uuid.to_owned(), faction))
                    .cloned()
                    .unwrap_or_default();
                let effective_rank = if rec.expelled { 0 } else { rec.rank };
                FactionStandingSummary {
                    faction,
                    rank: effective_rank,
                    reputation: rec.reputation,
                    chapters_done: rec.chapters_done,
                    expelled: rec.expelled,
                    active_perks: faction.perk_descriptions(effective_rank, rec.expelled),
                }
            })
            .collect()
    }

    /// Computes cumulative Faction build/combat modifiers for `player_uuid` (`Faction.kt::perks`).
    #[must_use]
    pub fn faction_modifiers_for(&self, player_uuid: &str) -> FactionCombatModifiers {
        let mut mods = FactionCombatModifiers::default();
        for faction in FactionKind::ALL {
            let Some(rec) = self.factions.get(&(player_uuid.to_owned(), faction)) else {
                continue;
            };
            if rec.expelled || rec.rank == 0 {
                continue;
            }
            let r = f32::from(rec.rank.min(FactionKind::MAX_RANK));
            match faction {
                FactionKind::Starwatch => {
                    mods.sorcery_damage_mult += 0.03 * r;
                    mods.focus_regen_mult += 0.04 * r;
                }
                FactionKind::Hearthsworn => {
                    mods.undead_damage_mult += 0.03 * r;
                    mods.block_cost_mult = (mods.block_cost_mult - 0.03 * r).max(0.5);
                }
                FactionKind::QuietHand => {
                    mods.stealth_mult += 0.04 * r;
                    mods.backstab_damage_mult += 0.04 * r;
                }
            }
        }
        mods
    }

    /// Advances a player's Faction chapter & rank (`0 -> 5`), enforcing the Hearthsworn <-> Quiet Hand
    /// rivalry expulsion on chapter 4 (`Faction.kt::RIVAL_CHAPTER = 3`).
    pub fn advance_faction_chapter(
        &mut self,
        player_uuid: &str,
        faction: FactionKind,
    ) -> FactionUpdateOutcome {
        let key = (player_uuid.to_owned(), faction);
        let entry = self.factions.entry(key).or_default();
        if entry.expelled {
            return FactionUpdateOutcome {
                sync_packet: StoryS2C::FactionStandingsSync {
                    standings: self.faction_standings_for(player_uuid),
                    sfx_cue: Some(SFX_FACTION_EXPELLED.to_owned()),
                },
                new_rank: 0,
                expelled_rival: None,
            };
        }

        let completed_idx = entry.chapters_done;
        if entry.chapters_done < FactionKind::MAX_RANK {
            entry.chapters_done += 1;
            entry.rank = entry.chapters_done.min(FactionKind::MAX_RANK);
            entry.reputation = entry.reputation.saturating_add(100);
        }
        let new_rank = entry.rank;

        // Finishing chapter index 3 (4th chapter) permanently expels/bars the rival faction!
        let mut expelled_rival = None;
        if completed_idx == FactionKind::RIVAL_CHAPTER_INDEX
            && let Some(rival) = faction.rival()
        {
            let r_entry = self
                .factions
                .entry((player_uuid.to_owned(), rival))
                .or_default();
            r_entry.expelled = true;
            r_entry.rank = 0;
            expelled_rival = Some(rival);
        }

        let sfx = if expelled_rival.is_some() {
            Some(SFX_FACTION_EXPELLED.to_owned())
        } else {
            Some(faction.rank_sfx().to_owned())
        };

        FactionUpdateOutcome {
            sync_packet: StoryS2C::FactionStandingsSync {
                standings: self.faction_standings_for(player_uuid),
                sfx_cue: sfx,
            },
            new_rank,
            expelled_rival,
        }
    }

    /// Adjusts numeric reputation for a Faction without bypassing chapter/rivalry rules.
    pub fn adjust_faction_reputation(
        &mut self,
        player_uuid: &str,
        faction: FactionKind,
        delta: i32,
    ) -> FactionUpdateOutcome {
        let entry = self
            .factions
            .entry((player_uuid.to_owned(), faction))
            .or_default();
        if !entry.expelled {
            entry.reputation = entry.reputation.saturating_add(delta);
        }
        let new_rank = if entry.expelled { 0 } else { entry.rank };
        FactionUpdateOutcome {
            sync_packet: StoryS2C::FactionStandingsSync {
                standings: self.faction_standings_for(player_uuid),
                sfx_cue: None,
            },
            new_rank,
            expelled_rival: None,
        }
    }

    // ── Named Companions ─────────────────────────────────────────────────────────────────────────

    /// Returns the currently active (Following/Holding/Downed) Companion for `player_uuid`, if any.
    #[must_use]
    pub fn active_companion(&self, player_uuid: &str) -> Option<CompanionKind> {
        CompanionKind::ALL.into_iter().find(|&k| {
            self.companions
                .get(&(player_uuid.to_owned(), k))
                .is_some_and(|c| {
                    matches!(
                        c.order,
                        CompanionOrderMode::Following
                            | CompanionOrderMode::Holding
                            | CompanionOrderMode::Downed
                    )
                })
        })
    }

    /// Returns the full Companion roster snapshot for `player_uuid`.
    #[must_use]
    pub fn companion_roster_for(&self, player_uuid: &str) -> Vec<CompanionSummary> {
        CompanionKind::ALL
            .into_iter()
            .map(|kind| {
                self.companions
                    .get(&(player_uuid.to_owned(), kind))
                    .map_or_else(|| CompanionRecord::new(kind).to_summary(), CompanionRecord::to_summary)
            })
            .collect()
    }

    /// Executes a `Recruit`, `Follow`, `Hold`, `Dismiss`, `Revive`, or `GiveGift` command for a Named Companion.
    pub fn handle_companion_command(
        &mut self,
        player_uuid: &str,
        kind: CompanionKind,
        command: CompanionCommandKind,
        pos: Option<[i32; 3]>,
        game_day: i64,
    ) -> StoryS2C {
        let mut sfx = None;
        let mut bark = None;

        if command == CompanionCommandKind::Recruit {
            // Move any other active companion cleanly to camp waiting
            for other in CompanionKind::ALL {
                if other != kind
                    && let Some(rec) = self.companions.get_mut(&(player_uuid.to_owned(), other))
                    && matches!(
                        rec.order,
                        CompanionOrderMode::Following | CompanionOrderMode::Holding
                    )
                {
                    rec.order = CompanionOrderMode::CampWaiting;
                }
            }
        }

        let rec = self
            .companions
            .entry((player_uuid.to_owned(), kind))
            .or_insert_with(|| CompanionRecord::new(kind));

        match command {
            CompanionCommandKind::Recruit => {
                rec.order = CompanionOrderMode::Following;
                rec.wait_pos = None;
                rec.hp = rec.max_hp;
                if rec.loyalty < CompanionKind::INITIAL_LOYALTY {
                    rec.loyalty = CompanionKind::INITIAL_LOYALTY;
                }
                sfx = Some(SFX_COMPANION_APPROVE.to_owned());
                bark = Some(format!("{} falls into step beside you.", kind.display_name()));
            }
            CompanionCommandKind::Follow => {
                if rec.order != CompanionOrderMode::Downed && rec.order != CompanionOrderMode::Unmet
                {
                    rec.order = CompanionOrderMode::Following;
                    rec.wait_pos = None;
                }
            }
            CompanionCommandKind::Hold => {
                if rec.order != CompanionOrderMode::Downed && rec.order != CompanionOrderMode::Unmet
                {
                    rec.order = CompanionOrderMode::Holding;
                    rec.wait_pos = pos;
                }
            }
            CompanionCommandKind::Dismiss => {
                rec.order = CompanionOrderMode::Dismissed;
                rec.wait_pos = pos;
                bark = Some(format!("{} returns to the Wardfire.", kind.display_name()));
            }
            CompanionCommandKind::Revive => {
                if rec.order == CompanionOrderMode::Downed {
                    rec.order = CompanionOrderMode::Following;
                    rec.hp = (rec.max_hp * 0.5).max(1.0);
                    sfx = Some(SFX_COMPANION_REVIVE.to_owned());
                    bark = Some("Obliged. Don't tell anyone I needed it.".to_owned());
                }
            }
            CompanionCommandKind::GiveGift => {
                if rec.last_gift_day != game_day {
                    rec.last_gift_day = game_day;
                    rec.loyalty =
                        (rec.loyalty + 6).clamp(CompanionKind::MIN_LOYALTY, CompanionKind::MAX_LOYALTY);
                    sfx = Some(SFX_COMPANION_APPROVE.to_owned());
                    bark = Some(format!("{} appreciates the gift.", kind.display_name()));
                }
            }
        }

        StoryS2C::CompanionRosterSync {
            active: self.active_companion(player_uuid),
            roster: self.companion_roster_for(player_uuid),
            bark_line: bark,
            sfx_cue: sfx,
        }
    }

    /// Incapacitates the player's active Companion in battle (`order = Downed`, `hp = 0`).
    pub fn down_active_companion(&mut self, player_uuid: &str) -> Option<StoryS2C> {
        let active = self.active_companion(player_uuid)?;
        let rec = self
            .companions
            .get_mut(&(player_uuid.to_owned(), active))?;
        rec.order = CompanionOrderMode::Downed;
        rec.hp = 0.0;
        Some(StoryS2C::CompanionRosterSync {
            active: Some(active),
            roster: self.companion_roster_for(player_uuid),
            bark_line: Some("Down, but not out. Give me a moment.".to_owned()),
            sfx_cue: Some(SFX_COMPANION_DOWNED.to_owned()),
        })
    }

    /// Applies an oracle loyalty deed reaction to the active Companion, respecting daily caps,
    /// loyalty chapter thresholds (`25 / 50 / 75`), and departure at `<= -25`.
    pub fn record_companion_deed(
        &mut self,
        player_uuid: &str,
        deed: CompanionDeed,
        game_day: i64,
    ) -> Option<StoryS2C> {
        let active = self.active_companion(player_uuid)?;
        let delta = deed.reaction(active);
        if delta == 0 {
            return None;
        }
        let rec = self
            .companions
            .get_mut(&(player_uuid.to_owned(), active))?;
        if rec.deeds_day != game_day {
            rec.deeds_day = game_day;
            rec.deeds_today.clear();
        }
        let count = rec.deeds_today.entry(deed).or_insert(0);
        if *count >= deed.daily_cap() {
            return None;
        }
        *count += 1;

        let prev_loyalty = rec.loyalty;
        rec.loyalty =
            (rec.loyalty + delta).clamp(CompanionKind::MIN_LOYALTY, CompanionKind::MAX_LOYALTY);

        let mut chapter_opened = false;
        for threshold in CompanionKind::CHAPTER_THRESHOLDS {
            if prev_loyalty < threshold && rec.loyalty >= threshold {
                chapter_opened = true;
            }
        }

        let mut bark = None;
        let sfx = if rec.loyalty <= CompanionKind::LEAVE_LOYALTY {
            rec.order = CompanionOrderMode::Dismissed;
            bark = Some(format!("{} refuses to travel with you any longer.", active.display_name()));
            Some(SFX_COMPANION_DISAPPROVE.to_owned())
        } else if chapter_opened {
            bark = Some("A word, when you've a moment. I've a favour to ask.".to_owned());
            Some(SFX_COMPANION_CHAPTER.to_owned())
        } else if delta > 0 {
            Some(SFX_COMPANION_APPROVE.to_owned())
        } else {
            Some(SFX_COMPANION_DISAPPROVE.to_owned())
        };

        Some(StoryS2C::CompanionRosterSync {
            active: self.active_companion(player_uuid),
            roster: self.companion_roster_for(player_uuid),
            bark_line: bark,
            sfx_cue: sfx,
        })
    }

    /// Marks the next Companion loyalty chapter complete; chapter 3 swears the Companion's oath.
    pub fn complete_companion_chapter(
        &mut self,
        player_uuid: &str,
        kind: CompanionKind,
    ) -> StoryS2C {
        let rec = self
            .companions
            .entry((player_uuid.to_owned(), kind))
            .or_insert_with(|| CompanionRecord::new(kind));
        if rec.chapters_done < 3 {
            rec.chapters_done += 1;
        }
        let newly_sworn = rec.chapters_done >= 3 && !rec.sworn;
        if newly_sworn {
            rec.sworn = true;
            rec.loyalty = CompanionKind::MAX_LOYALTY;
        }
        StoryS2C::CompanionRosterSync {
            active: self.active_companion(player_uuid),
            roster: self.companion_roster_for(player_uuid),
            bark_line: newly_sworn.then(|| format!("{} is now Sworn to your Chronicle.", kind.display_name())),
            sfx_cue: Some(if newly_sworn {
                SFX_COMPANION_SWORN.to_owned()
            } else {
                SFX_COMPANION_CHAPTER.to_owned()
            }),
        }
    }

    // ── Co-Op Parties ────────────────────────────────────────────────────────────────────────────

    /// Registers a player's display name for Co-Op Party roster packets.
    pub fn set_player_name(&mut self, uuid: &str, name: &str) {
        self.player_names.insert(uuid.to_owned(), name.to_owned());
    }

    /// Returns `true` if two distinct players belong to the same Co-Op Party (friendly-fire guard).
    #[must_use]
    pub fn are_party_mates(&self, a_uuid: &str, b_uuid: &str) -> bool {
        if a_uuid == b_uuid {
            return false;
        }
        self.parties
            .values()
            .any(|p| p.members.iter().any(|m| m == a_uuid) && p.members.iter().any(|m| m == b_uuid))
    }

    /// Computes a nearby party mate's bonus share (`Parties.kt::sharePay`: `marks / 4` min 1, `xp / 4`).
    #[must_use]
    pub fn party_share_payout(marks: i64, xp: u32) -> (i64, u32) {
        let share_marks = if marks > 0 {
            (marks / PARTY_PAY_SHARE_DIVISOR).max(1)
        } else {
            0
        };
        let share_xp = xp / (PARTY_PAY_SHARE_DIVISOR as u32);
        (share_marks, share_xp)
    }

    /// Builds the current [`PartyRosterSummary`] for `player_uuid`, or `None` if solo.
    #[must_use]
    pub fn party_roster_for(&self, player_uuid: &str) -> Option<PartyRosterSummary> {
        let party = self
            .parties
            .values()
            .find(|p| p.members.iter().any(|m| m == player_uuid))?;
        let members = party
            .members
            .iter()
            .map(|uuid| PartyMemberSummary {
                uuid: uuid.clone(),
                name: self
                    .player_names
                    .get(uuid)
                    .cloned()
                    .unwrap_or_else(|| uuid.clone()),
                leader: *uuid == party.leader_uuid,
                online: true,
                hp: 20.0,
                max_hp: 20.0,
                downed: false,
                distance_blocks: 0.0,
            })
            .collect();
        Some(PartyRosterSummary {
            party_id: party.party_id,
            leader_uuid: party.leader_uuid.clone(),
            shared_buffs: party.shared_buffs,
            members,
        })
    }

    /// Executes a Co-Op Party `Invite`, `Accept`, `Leave`, `Kick`, or `RequestRoster` action.
    #[allow(clippy::too_many_lines)]
    pub fn handle_party_action(
        &mut self,
        actor_uuid: &str,
        action: PartyActionKind,
        target_uuid: Option<&str>,
    ) -> PartyActionOutcome {
        match action {
            PartyActionKind::RequestRoster => PartyActionOutcome {
                accepted: true,
                message: "Party roster synced".to_owned(),
                sync_packets: vec![(
                    actor_uuid.to_owned(),
                    StoryS2C::PartyRosterSync {
                        roster: self.party_roster_for(actor_uuid),
                    },
                )],
            },
            PartyActionKind::Invite => {
                let Some(target) = target_uuid else {
                    return PartyActionOutcome {
                        accepted: false,
                        message: "Invite requires a target player".to_owned(),
                        sync_packets: Vec::new(),
                    };
                };
                if target == actor_uuid {
                    return PartyActionOutcome {
                        accepted: false,
                        message: "Cannot invite yourself".to_owned(),
                        sync_packets: Vec::new(),
                    };
                }
                if self.party_id_of(target).is_some_and(|pid| {
                    self.parties.get(&pid).is_some_and(|p| p.members.len() > 1)
                }) {
                    return PartyActionOutcome {
                        accepted: false,
                        message: "Target is already in a party".to_owned(),
                        sync_packets: Vec::new(),
                    };
                }
                let pid = if let Some(existing) = self.party_id_of(actor_uuid) {
                    existing
                } else {
                    let id = self.next_party_id;
                    self.next_party_id += 1;
                    self.parties.insert(
                        id,
                        PartyRecord {
                            party_id: id,
                            leader_uuid: actor_uuid.to_owned(),
                            members: vec![actor_uuid.to_owned()],
                            shared_buffs: PARTY_BUFF_FELLOWSHIP_PAY
                                | PARTY_BUFF_FRIENDLY_FIRE_GUARD,
                        },
                    );
                    id
                };
                if self
                    .parties
                    .get(&pid)
                    .is_some_and(|p| p.members.len() >= MAX_PARTY_MEMBERS)
                {
                    return PartyActionOutcome {
                        accepted: false,
                        message: "Party is full (max 4)".to_owned(),
                        sync_packets: Vec::new(),
                    };
                }
                self.party_invites.insert(target.to_owned(), pid);
                PartyActionOutcome {
                    accepted: true,
                    message: format!("Invited {target} to party #{pid}"),
                    sync_packets: self.party_sync_packets_for(pid),
                }
            }
            PartyActionKind::Accept => {
                let Some(&pid) = self.party_invites.get(actor_uuid) else {
                    return PartyActionOutcome {
                        accepted: false,
                        message: "No pending party invitation".to_owned(),
                        sync_packets: Vec::new(),
                    };
                };
                if let Some(target_inviter) = target_uuid
                    && self
                        .parties
                        .get(&pid)
                        .is_none_or(|p| !p.members.iter().any(|m| m == target_inviter))
                {
                    return PartyActionOutcome {
                        accepted: false,
                        message: "No invitation from that player".to_owned(),
                        sync_packets: Vec::new(),
                    };
                }
                if self
                    .parties
                    .get(&pid)
                    .is_none_or(|p| p.members.len() >= MAX_PARTY_MEMBERS)
                {
                    return PartyActionOutcome {
                        accepted: false,
                        message: "Party is full or no longer exists".to_owned(),
                        sync_packets: Vec::new(),
                    };
                }
                if let Some(own_pid) = self.party_id_of(actor_uuid) {
                    if own_pid == pid {
                        self.party_invites.remove(actor_uuid);
                        return PartyActionOutcome {
                            accepted: false,
                            message: "Already a member of this party".to_owned(),
                            sync_packets: Vec::new(),
                        };
                    }
                    let own_multi = self
                        .parties
                        .get(&own_pid)
                        .is_some_and(|p| p.members.len() > 1);
                    if own_multi {
                        return PartyActionOutcome {
                            accepted: false,
                            message: "Already in another party".to_owned(),
                            sync_packets: Vec::new(),
                        };
                    }
                    // A party of one (an unanswered invite) is folded cleanly before joining `pid` (`Parties.kt:100-101`).
                    self.parties.remove(&own_pid);
                    self.party_invites.retain(|_, v| *v != own_pid);
                }
                self.party_invites.remove(actor_uuid);
                if let Some(p) = self.parties.get_mut(&pid) {
                    if !p.members.iter().any(|m| m == actor_uuid) {
                        p.members.push(actor_uuid.to_owned());
                    }
                    p.shared_buffs = PARTY_BUFF_FELLOWSHIP_PAY
                        | PARTY_BUFF_FRIENDLY_FIRE_GUARD
                        | PARTY_BUFF_BOSS_RALLY
                        | PARTY_BUFF_WARD_LIGHT;
                }
                PartyActionOutcome {
                    accepted: true,
                    message: format!("Joined party #{pid}"),
                    sync_packets: self.party_sync_packets_for(pid),
                }
            }
            PartyActionKind::Leave => {
                let Some(pid) = self.party_id_of(actor_uuid) else {
                    return PartyActionOutcome {
                        accepted: false,
                        message: "You are not in a party".to_owned(),
                        sync_packets: Vec::new(),
                    };
                };
                let sync_packets = self.remove_party_member(pid, actor_uuid);
                PartyActionOutcome {
                    accepted: true,
                    message: "Left party".to_owned(),
                    sync_packets,
                }
            }
            PartyActionKind::Kick => {
                let Some(target) = target_uuid else {
                    return PartyActionOutcome {
                        accepted: false,
                        message: "Kick requires a target player".to_owned(),
                        sync_packets: Vec::new(),
                    };
                };
                let Some(pid) = self.party_id_of(actor_uuid) else {
                    return PartyActionOutcome {
                        accepted: false,
                        message: "You are not in a party".to_owned(),
                        sync_packets: Vec::new(),
                    };
                };
                let is_leader = self
                    .parties
                    .get(&pid)
                    .is_some_and(|p| p.leader_uuid == actor_uuid && target != actor_uuid);
                if !is_leader {
                    return PartyActionOutcome {
                        accepted: false,
                        message: "Only the party leader can kick another member".to_owned(),
                        sync_packets: Vec::new(),
                    };
                }
                let sync_packets = self.remove_party_member(pid, target);
                PartyActionOutcome {
                    accepted: true,
                    message: format!("Removed {target} from party"),
                    sync_packets,
                }
            }
        }
    }

    fn party_id_of(&self, uuid: &str) -> Option<i64> {
        self.parties
            .values()
            .find(|p| p.members.iter().any(|m| m == uuid))
            .map(|p| p.party_id)
    }

    fn party_sync_packets_for(&self, party_id: i64) -> Vec<(String, StoryS2C)> {
        let Some(p) = self.parties.get(&party_id) else {
            return Vec::new();
        };
        p.members
            .iter()
            .map(|m| {
                (
                    m.clone(),
                    StoryS2C::PartyRosterSync {
                        roster: self.party_roster_for(m),
                    },
                )
            })
            .collect()
    }

    fn remove_party_member(&mut self, party_id: i64, member_uuid: &str) -> Vec<(String, StoryS2C)> {
        let mut packets = vec![(
            member_uuid.to_owned(),
            StoryS2C::PartyRosterSync { roster: None },
        )];
        let disbanded_rest = if let Some(p) = self.parties.get_mut(&party_id) {
            p.members.retain(|m| m != member_uuid);
            if p.members.len() <= 1 {
                let rest = p.members.clone();
                Some(rest)
            } else {
                if p.leader_uuid == member_uuid && let Some(first) = p.members.first() {
                    p.leader_uuid.clone_from(first);
                }
                None
            }
        } else {
            return packets;
        };

        if let Some(rest) = disbanded_rest {
            self.parties.remove(&party_id);
            self.party_invites.retain(|_, v| *v != party_id);
            for r in rest {
                packets.push((r, StoryS2C::PartyRosterSync { roster: None }));
            }
        } else {
            packets.extend(self.party_sync_packets_for(party_id));
        }
        packets
    }

    // ── Hollow Crown Main Story (World-Scoped) ───────────────────────────────────────────────────

    /// Sets a world-scoped story flag persisted in `story_flags`.
    pub fn set_story_flag(&mut self, key: &str, value: &str) {
        self.story_flags.insert(key.to_owned(), value.to_owned());
    }

    /// Reads a world-scoped story flag by key.
    #[must_use]
    pub fn story_flag(&self, key: &str) -> Option<&str> {
        self.story_flags.get(key).map(String::as_str)
    }

    /// Returns the authoritative world-scoped [`HollowCrownProgress`] snapshot.
    #[must_use]
    pub fn hollow_crown_progress(&self) -> HollowCrownProgress {
        HollowCrownProgress {
            chapter: HollowCrownChapter::from_progress(self.shards_found, self.hollow_king_slain),
            shards_found: self.shards_found,
            active_vault_lair_id: self.active_vault_lair_id,
            compass_target: self.compass_target,
            throne_unlocked: self.shards_found >= HOLLOW_CROWN_SHARDS,
            hollow_king_slain: self.hollow_king_slain,
            world_flags: self
                .story_flags
                .iter()
                .map(|(k, v)| StoryFlagEntry {
                    key: k.clone(),
                    value: v.clone(),
                })
                .collect(),
        }
    }

    /// Begins the **Hollow Crown** main story arc (`MainQuest.kt::start`): Wren Ashdown grants
    /// Shard I of VII and her Shard Compass.
    pub fn start_hollow_crown(
        &mut self,
        first_vault_id: Option<i64>,
        compass_target: Option<[i32; 3]>,
    ) -> StoryS2C {
        if self.shards_found == 0 {
            self.shards_found = 1;
            self.active_vault_lair_id = first_vault_id;
            self.compass_target = compass_target;
            self.sync_hollow_crown_flags();
            self.story_flags
                .insert("hollow_crown.started".to_owned(), "true".to_owned());
            self.story_flags
                .insert("hollow_crown.shard.0".to_owned(), "wren".to_owned());
        }
        StoryS2C::HollowCrownSync {
            progress: self.hollow_crown_progress(),
            chapter_banner_title: Some(HollowCrownChapter::WrenAndFirstShard.title().to_owned()),
            chapter_banner_subtitle: Some("Shard I of VII — Wren's Compass Awakens".to_owned()),
            sfx_cue: Some(SFX_STORY_SEAL.to_owned()),
        }
    }

    /// Records the defeat of one of the Hollow King's six Courtiers, reclaiming their shard and
    /// advancing world-scoped story flags for every player in the Chronicle.
    pub fn record_courtier_slain(&mut self, courtier: CourtierKind) -> StoryS2C {
        let shard_num = courtier.shard_index() + 1;
        if self.shards_found < shard_num {
            self.shards_found = shard_num.min(HOLLOW_CROWN_SHARDS);
        }
        self.active_vault_lair_id = None;
        self.story_flags.insert(
            format!("hollow_crown.courtier.{}", courtier.id_str()),
            "slain".to_owned(),
        );
        // Halfway through the arc, Maren (the Last Warden) reveals herself (`MainQuest.kt:134`)
        if courtier == CourtierKind::BarrowLord {
            self.story_flags
                .insert("hollow_crown.maren_appeared".to_owned(), "true".to_owned());
        }
        if self.shards_found >= HOLLOW_CROWN_SHARDS {
            self.story_flags
                .insert("hollow_crown.throne_unlocked".to_owned(), "true".to_owned());
        }
        self.sync_hollow_crown_flags();

        let chapter = HollowCrownChapter::from_progress(self.shards_found, self.hollow_king_slain);
        StoryS2C::HollowCrownSync {
            progress: self.hollow_crown_progress(),
            chapter_banner_title: Some(chapter.title().to_owned()),
            chapter_banner_subtitle: Some(format!(
                "Shard {} of {} Reclaimed — {} Fallen",
                self.shards_found,
                HOLLOW_CROWN_SHARDS,
                courtier.display_name()
            )),
            sfx_cue: Some(SFX_STORY_DISCOVER.to_owned()),
        }
    }

    /// Activates the Shattering Stone at the Hollow Throne once all 7 shards are gathered,
    /// summoning the three-phase **Hollow King** (`HollowThrone.kt`, `HollowKing.kt`).
    pub fn awaken_hollow_king(
        &mut self,
        entity_id: i32,
        throne_pos: [i32; 3],
        nearby_players: &[String],
    ) -> Result<(BossSpawnOutcome, StoryS2C), &'static str> {
        if self.shards_found < HOLLOW_CROWN_SHARDS {
            return Err("all seven Shards of the Hollow Crown are required at the Hollow Throne");
        }
        self.compass_target = Some(throne_pos);
        self.story_flags
            .insert("hollow_crown.king_awakened".to_owned(), "true".to_owned());
        self.sync_hollow_crown_flags();

        let spawn = self.spawn_boss_encounter(
            BossKind::HollowKing,
            None,
            entity_id,
            throne_pos,
            3,
            nearby_players,
            None,
            None,
        );
        let story = StoryS2C::HollowCrownSync {
            progress: self.hollow_crown_progress(),
            chapter_banner_title: Some(HollowCrownChapter::HollowThroneFinale.title().to_owned()),
            chapter_banner_subtitle: Some("The Hollow King rises from the Shattering Stone".to_owned()),
            sfx_cue: Some(SFX_BOSS_APPEAR.to_owned()),
        };
        Ok((spawn, story))
    }

    fn finish_hollow_crown(&mut self) -> StoryS2C {
        self.shards_found = HOLLOW_CROWN_SHARDS;
        self.hollow_king_slain = true;
        self.active_vault_lair_id = None;
        self.compass_target = None;
        self.story_flags
            .insert("hollow_crown.crown_broken".to_owned(), "true".to_owned());
        self.sync_hollow_crown_flags();
        StoryS2C::HollowCrownSync {
            progress: self.hollow_crown_progress(),
            chapter_banner_title: Some(HollowCrownChapter::CrownBroken.title().to_owned()),
            chapter_banner_subtitle: Some("The Hollow King is vanquished; the Chronicle endures".to_owned()),
            sfx_cue: Some(SFX_FOE_VANQUISHED.to_owned()),
        }
    }

    fn sync_hollow_crown_flags(&mut self) {
        self.story_flags.insert(
            "hollow_crown.shards_found".to_owned(),
            self.shards_found.to_string(),
        );
        self.story_flags.insert(
            "hollow_crown.hollow_king_slain".to_owned(),
            if self.hollow_king_slain {
                "true".to_owned()
            } else {
                "false".to_owned()
            },
        );
        if let Some(lid) = self.active_vault_lair_id {
            self.story_flags
                .insert("hollow_crown.active_vault".to_owned(), lid.to_string());
        } else {
            self.story_flags.remove("hollow_crown.active_vault");
        }
        if let Some([x, y, z]) = self.compass_target {
            self.story_flags
                .insert("hollow_crown.compass_target".to_owned(), format!("{x},{y},{z}"));
        } else {
            self.story_flags.remove("hollow_crown.compass_target");
        }
    }

    fn hydrate_hollow_crown_from_flags(&mut self) {
        if let Some(s) = self.story_flags.get("hollow_crown.shards_found")
            && let Ok(n) = s.parse::<u8>()
        {
            self.shards_found = n.min(HOLLOW_CROWN_SHARDS);
        }
        self.hollow_king_slain = self
            .story_flags
            .get("hollow_crown.hollow_king_slain")
            .is_some_and(|v| v == "true");
        self.active_vault_lair_id = self
            .story_flags
            .get("hollow_crown.active_vault")
            .and_then(|v| v.parse::<i64>().ok());
        self.compass_target = self
            .story_flags
            .get("hollow_crown.compass_target")
            .and_then(|v| {
                let mut parts = v.split(',');
                let x = parts.next()?.parse::<i32>().ok()?;
                let y = parts.next()?.parse::<i32>().ok()?;
                let z = parts.next()?.parse::<i32>().ok()?;
                Some([x, y, z])
            });
    }
}

// ── Pure Deterministic Helpers ───────────────────────────────────────────────────────────────────

fn recompute_lair_mist_gate(lair: &mut LairInstance) {
    let halls_cleared = lair
        .rooms
        .iter()
        .filter(|r| r.kind == LairRoomKind::Hall)
        .all(|r| r.status == LairRoomStatus::Cleared);
    if halls_cleared {
        lair.boss_mist_open = true;
        if let Some(boss) = lair.rooms.last_mut()
            && boss.status == LairRoomStatus::MistSealed
        {
            boss.status = LairRoomStatus::Unexplored;
        }
    }
}

const fn default_phase_telegraph(kind: BossKind, phase: u8) -> BossTelegraphKind {
    match (kind, phase) {
        (BossKind::FallenWarden, 1)
        | (BossKind::HillTroll, 2..)
        | (BossKind::HollowKing, 1 | 2) => BossTelegraphKind::OverheadSlam,
        (BossKind::FallenWarden, _) => BossTelegraphKind::FlameWave,
        (BossKind::HollowSoldier, _) => BossTelegraphKind::Sweep,
        (BossKind::HillTroll, _) => BossTelegraphKind::BoulderThrow,
        (BossKind::DuskRider, 1) => BossTelegraphKind::Charge,
        (BossKind::DuskRider, _) => BossTelegraphKind::LanternWisp,
        (BossKind::Renegade, _) => BossTelegraphKind::ArcaneVolley,
        (BossKind::ElderDragon, 1) => BossTelegraphKind::DragonBreath,
        (BossKind::ElderDragon, _) => BossTelegraphKind::DiveBomb,
        (BossKind::OutlawCaptain, _) => BossTelegraphKind::RallyHorn,
        (BossKind::HollowKing, _) => BossTelegraphKind::CrownStorm,
    }
}

const fn signature_boss_loot(kind: BossKind) -> (&'static str, &'static str, BossLootRarity) {
    match kind {
        BossKind::FallenWarden => (
            "guildmark:warden_greatsword",
            "Halvard's Ashen Greatsword",
            BossLootRarity::Relic,
        ),
        BossKind::HollowSoldier => (
            "guildmark:hollow_blade_shard",
            "Hollow Blade Shard",
            BossLootRarity::Common,
        ),
        BossKind::HillTroll => (
            "guildmark:hill_troll_club",
            "Gnarltooth's Ironbark Club",
            BossLootRarity::Rare,
        ),
        BossKind::DuskRider => (
            "guildmark:dusk_lantern_halberd",
            "Dusk Rider's Cold-Light Halberd",
            BossLootRarity::Epic,
        ),
        BossKind::Renegade => (
            "guildmark:starwatch_grimoire",
            "Renegade's Fractured Grimoire",
            BossLootRarity::Epic,
        ),
        BossKind::ElderDragon => (
            "guildmark:elder_dragon_heart",
            "Cindermaw's Heartstone",
            BossLootRarity::Relic,
        ),
        BossKind::OutlawCaptain => (
            "guildmark:outlaw_captain_sabre",
            "Captain's Curved Sabre",
            BossLootRarity::Rare,
        ),
        BossKind::HollowKing => (
            "guildmark:broken_hollow_crown",
            "Shattered Diadem of the Hollow King",
            BossLootRarity::Relic,
        ),
    }
}

fn procedural_capital_name(hash: u64) -> String {
    const PREFIXES: [&str; 12] = [
        "High", "Crown", "Alder", "Oakhaven", "Iron", "Amber", "West", "Valen", "Stone", "Grey",
        "Hearth", "Gild",
    ];
    const SUFFIXES: [&str; 12] = [
        "hold", "keep", "spire", "gate", "haven", "crown", "watch", "ford", "burg", "crest",
        "hall", "wall",
    ];
    let p = PREFIXES[(hash as usize) % PREFIXES.len()];
    let s = SUFFIXES[((hash >> 16) as usize) % SUFFIXES.len()];
    format!("{p}{s}")
}

fn encode_loot_items(items: &[BossLootItem]) -> String {
    items
        .iter()
        .map(|it| {
            format!(
                "{}|{}|{}|{}",
                it.item_key.replace(['|', ';'], "_"),
                it.display_name.replace(['|', ';'], "_"),
                it.count,
                it.rarity as u8
            )
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn decode_loot_items(encoded: &str) -> Vec<BossLootItem> {
    let mut out = Vec::new();
    for entry in encoded.split(';').filter(|s| !s.is_empty()) {
        let mut parts = entry.split('|');
        let Some(item_key) = parts.next() else {
            continue;
        };
        let Some(display_name) = parts.next() else {
            continue;
        };
        let count = parts
            .next()
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(1);
        let rarity = parts
            .next()
            .and_then(|s| s.parse::<u8>().ok())
            .and_then(|v| BossLootRarity::from_u8(v).ok())
            .unwrap_or(BossLootRarity::Common);
        out.push(BossLootItem {
            item_key: item_key.to_owned(),
            display_name: display_name.to_owned(),
            count,
            rarity,
        });
    }
    out
}

const fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn next_rand(state: &mut u64) -> u64 {
    *state = splitmix64(*state);
    *state
}

fn fnv1a_str(s: &str) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01B3);
    }
    h
}

fn unix_now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use guildmark_world::{GuildmarkWorld, WorldgenVersion};

    #[test]
    fn migration_v0005_and_engine_sqlite_round_trip() {
        let conn_res = Connection::open_in_memory();
        assert!(conn_res.is_ok(), "in-memory SQLite should open");
        let Ok(conn) = conn_res else {
            return;
        };
        assert_eq!(conn.execute_batch(MIGRATION_V0005_SQL), Ok(()));
        // Idempotent re-execution must succeed cleanly
        assert_eq!(conn.execute_batch(MIGRATION_V0005_SQL), Ok(()));

        let mut engine = StoryAndBossEngine::new(1337);
        let site = CapitalSite {
            x: 960,
            z: 840,
            base_y: 86,
            keep_y: 94,
            harbour: Some(HarbourDir::East),
            macro_x: 0,
            macro_z: 0,
        };
        let cap_id = engine.ensure_capital_for_site(site).capital_id;
        assert!(engine
            .discover_capital_district(cap_id, CapitalDistrictKind::CitadelKeep)
            .is_some());

        let lair = engine.create_lair(LairThemeKind::Barrow, 2, true, Some(2), [240, 72, -160]);
        assert!(engine.enter_lair_room(lair.lair_id, 0).is_some());

        let _ = engine.start_hollow_crown(Some(lair.lair_id), Some([240, 72, -160]));
        let _ = engine.advance_faction_chapter("u-host", FactionKind::Starwatch);
        let _ = engine.handle_companion_command(
            "u-host",
            CompanionKind::Bram,
            CompanionCommandKind::Recruit,
            None,
            1,
        );
        let _ = engine.handle_party_action("u-host", PartyActionKind::Invite, Some("u-guest"));
        let _ = engine.handle_party_action("u-guest", PartyActionKind::Accept, Some("u-host"));

        let spawn = engine.spawn_boss_encounter(
            BossKind::HillTroll,
            None,
            101,
            [300, 70, 300],
            1,
            &["u-host".to_owned(), "u-guest".to_owned()],
            None,
            None,
        );
        let dmg = engine.apply_boss_damage(
            spawn.encounter_id,
            "u-host",
            spawn.scaled_max_hp + 50.0,
            0.0,
            &["u-guest".to_owned()],
        );
        assert!(dmg.as_ref().is_some_and(|d| d.slain && d.instanced_drops.len() == 2));

        assert_eq!(engine.save_to_conn(&conn), Ok(()));

        let loaded = StoryAndBossEngine::load_from_conn(1337, &conn);
        assert!(loaded.is_ok());
        if let Ok(restored) = loaded {
            assert!(restored.capital(cap_id).is_some());
            assert!(restored.lair(lair.lair_id).is_some());
            assert_eq!(restored.hollow_crown_progress().shards_found, 1);
            assert_eq!(restored.hollow_crown_progress().active_vault_lair_id, Some(lair.lair_id));
            assert_eq!(restored.hollow_crown_progress().compass_target, Some([240, 72, -160]));
            assert_eq!(restored.unclaimed_loot_for("u-host").len(), 1);
            assert_eq!(restored.unclaimed_loot_for("u-guest").len(), 1);
            assert_eq!(restored.active_companion("u-host"), Some(CompanionKind::Bram));
            assert!(restored.are_party_mates("u-host", "u-guest"));
            assert_eq!(
                restored
                    .faction_standings_for("u-host")
                    .into_iter()
                    .find(|s| s.faction == FactionKind::Starwatch)
                    .map(|s| s.rank),
                Some(1)
            );
        }

        // Clearing the vault / finishing the Hollow Crown deletes removed story_flags on save so reload never resurrects stale vault/compass state
        for c in CourtierKind::ALL {
            let _ = engine.record_courtier_slain(c);
        }
        let king_spawn = engine.awaken_hollow_king(901, [900, 70, -900], &["u-host".to_owned()]);
        assert!(king_spawn.is_ok());
        if let Ok((sp, _)) = king_spawn {
            let _ = engine.apply_boss_damage(sp.encounter_id, "u-host", sp.scaled_max_hp * 2.0, 0.0, &[]);
        }
        assert_eq!(engine.hollow_crown_progress().active_vault_lair_id, None);
        assert_eq!(engine.hollow_crown_progress().compass_target, None);
        assert_eq!(engine.save_to_conn(&conn), Ok(()));
        let reloaded = StoryAndBossEngine::load_from_conn(1337, &conn);
        assert!(reloaded.is_ok());
        if let Ok(restored2) = reloaded {
            let hc2 = restored2.hollow_crown_progress();
            assert!(hc2.hollow_king_slain);
            assert_eq!(hc2.active_vault_lair_id, None);
            assert_eq!(hc2.compass_target, None);
        }
    }

    #[test]
    fn party_accept_guards_against_dual_membership() {
        let mut engine = StoryAndBossEngine::new(42);

        // u-p2 invites u-p3 (creating a 1-member solo party for u-p2), then u-p1 invites u-p2 and u-p2 accepts:
        // u-p2's solo party must fold cleanly so u-p2 exists in only ONE PartyRecord!
        let _ = engine.handle_party_action("u-p2", PartyActionKind::Invite, Some("u-p3"));
        let _ = engine.handle_party_action("u-p1", PartyActionKind::Invite, Some("u-p2"));
        let joined = engine.handle_party_action("u-p2", PartyActionKind::Accept, Some("u-p1"));
        assert!(joined.accepted);
        assert!(engine.are_party_mates("u-p1", "u-p2"));
        assert_eq!(engine.parties.len(), 1);
        // Stale invite from u-p2's folded solo party must also be cleared
        let stale = engine.handle_party_action("u-p3", PartyActionKind::Accept, Some("u-p2"));
        assert!(!stale.accepted);

        // u-p3 invites u-p2 while u-p2 is already in a 2-member party (u-p1 + u-p2) -> invite rejected
        let dup_inv = engine.handle_party_action("u-p3", PartyActionKind::Invite, Some("u-p2"));
        assert!(!dup_inv.accepted);

        // Even if u-p4 already held a pending invite from u-p3 before joining u-p1's party, accepting u-p3 afterward must reject!
        let _ = engine.handle_party_action("u-p3", PartyActionKind::Invite, Some("u-p4"));
        // Also invite u-p4 from u-p1 (overwrite invite), wait — test both paths: u-p4 joins u-p3, u-p4 cannot accept another invite while in 2-member party
        let _ = engine.handle_party_action("u-p1", PartyActionKind::Invite, Some("u-p4"));
        let _ = engine.handle_party_action("u-p4", PartyActionKind::Accept, Some("u-p1"));
        assert!(engine.are_party_mates("u-p1", "u-p4"));
        // Force a lingering invite entry to verify Accept's own multi-member guard (`Parties.kt:99`)
        engine.party_invites.insert("u-p4".to_owned(), 99);
        engine.parties.insert(
            99,
            PartyRecord {
                party_id: 99,
                leader_uuid: "u-p3".to_owned(),
                members: vec!["u-p3".to_owned()],
                shared_buffs: PARTY_BUFF_FELLOWSHIP_PAY,
            },
        );
        let blocked = engine.handle_party_action("u-p4", PartyActionKind::Accept, Some("u-p3"));
        assert!(!blocked.accepted);
        let memberships = engine
            .parties
            .values()
            .filter(|p| p.members.iter().any(|m| m == "u-p4"))
            .count();
        assert_eq!(memberships, 1);
    }

    #[test]
    fn capital_layout_aligns_with_guildmark_world_site_and_silhouette() {
        let world = GuildmarkWorld::new(WorldgenVersion::V2, 42_4242);
        let nearby = world.nearby_landmarks(700, 700);
        assert!(
            nearby.nearest_capital.is_some(),
            "WorldgenVersion::V2 must survey a Grand Capital near cell (0,0)"
        );
        let Some(site) = nearby.nearest_capital else {
            return;
        };

        let layout = generate_capital_layout(world.seed(), site);
        assert_eq!(layout.center_x, site.x);
        assert_eq!(layout.center_z, site.z);
        assert_eq!(layout.base_y, site.base_y);
        assert_eq!(layout.keep_y, site.keep_y);
        assert_eq!(layout.chunk_max_x - layout.chunk_min_x + 1, 64);
        assert_eq!(layout.chunk_max_z - layout.chunk_min_z + 1, 64);
        assert_eq!(layout.bastions.len(), 8);
        assert_eq!(layout.gatehouses.len(), 4);

        // Every bastion tower must hit the exact same far-LOD silhouette geometry in guildmark-world!
        for b in &layout.bastions {
            let sil = world.sample_lod_silhouette(b.x, b.z, site.base_y, 8, 1, 0);
            assert!(
                sil.is_some(),
                "Bastion #{} at ({}, {}) must align with guildmark-world far-LOD silhouette",
                b.index,
                b.x,
                b.z
            );
        }
        // Central Citadel Keep spire must align with guildmark-world chunk structure!
        let keep_span = world.sample_chunk_structure(site.x, site.z, site.keep_y, 1, 0);
        assert!(keep_span.is_some());
    }

    #[test]
    fn coop_two_player_field_boss_hp_scaling_instanced_loot_and_hollow_crown() {
        let mut engine = StoryAndBossEngine::new(9001);
        let _ = engine.start_hollow_crown(None, None);
        assert_eq!(engine.hollow_crown_progress().shards_found, 1);

        // Create Broodmother's Vault (Courtier shard 1 -> Shard II of VII)
        let vault = engine.create_lair(LairThemeKind::SpiderDen, 1, false, Some(1), [400, 68, -220]);
        // Before halls are cleared, mist gate denies entry
        let denied = engine.cross_lair_mist_gate(vault.lair_id);
        assert!(denied.as_ref().is_some_and(|(ok, _)| !ok));

        // Clear all combat halls
        for rm in &vault.rooms {
            if rm.kind == LairRoomKind::Hall {
                let _ = engine.enter_lair_room(vault.lair_id, rm.room_index);
                let _ = engine.defeat_lair_room_foes(vault.lair_id, rm.room_index, rm.remaining_foes);
            }
        }
        let passed = engine.cross_lair_mist_gate(vault.lair_id);
        assert!(passed.as_ref().is_some_and(|(ok, _)| *ok));

        // 2-player Co-Op Field Boss encounter: HP must scale by 1.45x!
        let spawn = engine.spawn_boss_encounter(
            BossKind::FallenWarden,
            None,
            500,
            [420, 54, -220],
            1,
            &["u-p1".to_owned(), "u-p2".to_owned()],
            Some(vault.lair_id),
            Some(CourtierKind::Broodmother),
        );
        assert!((spawn.hp_scale_mult - 1.45).abs() < 1e-4);
        assert!((spawn.scaled_max_hp - 300.0 * 1.45).abs() < 1e-3);

        // Deal 55% damage -> must trigger Phase 2 transition + posture break!
        let hit1 = engine.apply_boss_damage(
            spawn.encounter_id,
            "u-p1",
            spawn.scaled_max_hp * 0.55,
            BossKind::FallenWarden.base_max_posture(),
            &["u-p2".to_owned()],
        );
        assert!(hit1.as_ref().is_some_and(|h| h.phase_shifted && h.stance_broken && !h.slain));

        // Finishing blow -> slain + 2 independent instanced drops + Hollow Crown Shard II reclaimed!
        let kill = engine.apply_boss_damage(
            spawn.encounter_id,
            "u-p2",
            spawn.scaled_max_hp,
            0.0,
            &["u-p1".to_owned()],
        );
        assert!(kill.is_some());
        if let Some(k) = kill {
            assert!(k.slain);
            assert!(matches!(
                k.vanquished_packet,
                Some(StoryS2C::BossVanquished { ref sfx_cue, .. }) if sfx_cue == SFX_FOE_VANQUISHED
            ));
            assert_eq!(k.instanced_drops.len(), 2);

            let drop_p1 = k.instanced_drops.iter().find(|(u, _, _)| u == "u-p1");
            let drop_p2 = k.instanced_drops.iter().find(|(u, _, _)| u == "u-p2");
            assert!(drop_p1.is_some());
            assert!(drop_p2.is_some());
            if let (Some((_, d1, _)), Some((_, d2, _))) = (drop_p1, drop_p2) {
                assert_ne!(d1.drop_id, d2.drop_id);
                // P2 cannot steal P1's instanced drop!
                assert_eq!(
                    engine.claim_instanced_boss_loot("u-p2", d1.drop_id),
                    Err(LootClaimError::WrongRecipient)
                );
                // P1 claims their own drop; P2's drop stays unclaimed and independently claimable!
                assert!(engine.claim_instanced_boss_loot("u-p1", d1.drop_id).is_ok());
                assert_eq!(
                    engine.claim_instanced_boss_loot("u-p1", d1.drop_id),
                    Err(LootClaimError::AlreadyClaimed)
                );
                assert_eq!(engine.unclaimed_loot_for("u-p2").len(), 1);
                assert!(engine.claim_instanced_boss_loot("u-p2", d2.drop_id).is_ok());
            }
        }

        // World-scoped Hollow Crown story flags advanced for the whole Chronicle!
        let hc = engine.hollow_crown_progress();
        assert_eq!(hc.shards_found, 2);
        assert_eq!(hc.chapter, HollowCrownChapter::BarrowLordTomb);
        assert_eq!(engine.story_flag("hollow_crown.courtier.broodmother"), Some("slain"));
        assert!(engine.lair(vault.lair_id).is_some_and(|l| l.cleared));
    }

    #[test]
    fn factions_rivalry_and_companions_loyalty_match_oracle() {
        let mut engine = StoryAndBossEngine::new(77);

        // Advance Hearthsworn through chapter 4 (index 3) -> expels Quiet Hand!
        let _ = engine.advance_faction_chapter("u-hero", FactionKind::QuietHand);
        for _ in 0..3 {
            let out = engine.advance_faction_chapter("u-hero", FactionKind::Hearthsworn);
            assert!(out.expelled_rival.is_none());
        }
        let ch4 = engine.advance_faction_chapter("u-hero", FactionKind::Hearthsworn);
        assert_eq!(ch4.new_rank, 4);
        assert_eq!(ch4.expelled_rival, Some(FactionKind::QuietHand));

        let mods = engine.faction_modifiers_for("u-hero");
        assert!((mods.undead_damage_mult - 1.12).abs() < 1e-4);
        assert!((mods.block_cost_mult - 0.88).abs() < 1e-4);
        // Expelled Quiet Hand perks are stripped back to 1.0
        assert!((mods.stealth_mult - 1.0).abs() < 1e-4);

        // Recruit Bram, down him, revive him, and test loyalty deeds + daily cap
        let _ = engine.handle_companion_command(
            "u-hero",
            CompanionKind::Bram,
            CompanionCommandKind::Recruit,
            None,
            1,
        );
        assert_eq!(engine.active_companion("u-hero"), Some(CompanionKind::Bram));
        assert!(engine.down_active_companion("u-hero").is_some());
        let revived = engine.handle_companion_command(
            "u-hero",
            CompanionKind::Bram,
            CompanionCommandKind::Revive,
            None,
            1,
        );
        assert!(matches!(
            revived,
            StoryS2C::CompanionRosterSync { sfx_cue: Some(ref s), .. } if s == SFX_COMPANION_REVIVE
        ));
        // Dragon deed (+4) caps at 2 times per day for Bram
        assert!(engine.record_companion_deed("u-hero", CompanionDeed::Dragon, 1).is_some());
        assert!(engine.record_companion_deed("u-hero", CompanionDeed::Dragon, 1).is_some());
        assert!(engine.record_companion_deed("u-hero", CompanionDeed::Dragon, 1).is_none());

        // Complete all 3 loyalty chapters -> Bram becomes Sworn!
        let _ = engine.complete_companion_chapter("u-hero", CompanionKind::Bram);
        let _ = engine.complete_companion_chapter("u-hero", CompanionKind::Bram);
        let sworn = engine.complete_companion_chapter("u-hero", CompanionKind::Bram);
        assert!(matches!(
            sworn,
            StoryS2C::CompanionRosterSync { sfx_cue: Some(ref s), .. } if s == SFX_COMPANION_SWORN
        ));
    }

    #[test]
    fn hollow_king_finale_and_outlaw_rout_work_end_to_end() {
        let mut engine = StoryAndBossEngine::new(555);
        let _ = engine.start_hollow_crown(None, None);
        for c in CourtierKind::ALL {
            let _ = engine.record_courtier_slain(c);
        }
        assert!(engine.hollow_crown_progress().throne_unlocked);
        assert_eq!(engine.story_flag("hollow_crown.maren_appeared"), Some("true"));

        let awakened = engine.awaken_hollow_king(
            999,
            [1100, 74, -900],
            &["u-host".to_owned(), "u-guest".to_owned()],
        );
        assert!(awakened.is_ok());
        if let Ok((spawn, _)) = awakened {
            let kill = engine.apply_boss_damage(
                spawn.encounter_id,
                "u-host",
                spawn.scaled_max_hp * 2.0,
                0.0,
                &["u-guest".to_owned()],
            );
            assert!(kill.as_ref().is_some_and(|k| k.slain));
        }
        assert!(engine.hollow_crown_progress().hollow_king_slain);
        assert_eq!(engine.hollow_crown_progress().chapter, HollowCrownChapter::CrownBroken);

        let _ = engine.spawn_outlaw_event(
            OutlawEventKind::CaptainBounty,
            "Harl Voss",
            [120, 70, 220],
            5,
            80,
        );
        let rout = engine.record_outlaw_defeat(1, true, &["u-host".to_owned(), "u-guest".to_owned()]);
        assert!(rout.as_ref().is_some_and(|r| r.resolved && r.bounty_payouts.len() == 2));
    }
}
