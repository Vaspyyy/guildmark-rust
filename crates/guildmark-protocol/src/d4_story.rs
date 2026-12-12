//! Canonical Slice D4 wire protocol (`guildmark:story`): Walled Capitals, multi-room Lairs,
//! Custom Enemies & Field Bosses (with Co-Op HP scaling and independent instanced per-player loot),
//! Outlaw ambushes/bounties, Factions, Named Companions, Co-Op Parties, and the Hollow Crown
//! main story arc.
//!
//! Ported directly from the frozen Guildmark Kotlin oracle (`city/`, `lair/`, `enemy/`, `field/`,
//! `outlaw/`, `dragon/`, `companion/`, `party/`, `story/`, `faction/`) and verified against
//! `assets/guildmark/sounds.json`.

use crate::{Reader, WireError, Writer};

// ── Wire Limits ──────────────────────────────────────────────────────────────────────────────────

/// Maximum Capital districts transmitted in a single `CapitalLayoutSummary`.
pub const MAX_CAPITAL_DISTRICTS: usize = 32;

/// Maximum Capital gatehouses transmitted in a single `CapitalLayoutSummary`.
pub const MAX_CAPITAL_GATES: usize = 8;

/// Maximum Lair/Dungeon rooms transmitted in a single `LairProgressSummary`.
pub const MAX_LAIR_ROOMS: usize = 32;

/// Maximum items inside one instanced per-player boss loot drop.
pub const MAX_BOSS_LOOT_ITEMS: usize = 16;

/// Maximum members in a Co-Op Party (`Parties.kt::MAX_SIZE`).
pub const MAX_PARTY_MEMBERS: usize = 4;

/// Maximum active perk descriptions serialized per Faction standing.
pub const MAX_FACTION_PERKS: usize = 8;

/// Maximum world-scoped Hollow Crown story flags serialized in one sync packet.
pub const MAX_STORY_FLAGS: usize = 128;

/// Maximum named Companions in a player's roster (`Bram`, `Ysolde`, `Kestrel`, `Lucan`).
pub const MAX_COMPANION_ROSTER: usize = 8;

/// Total shards of the Hollow Crown (`MainQuest.kt::SHARDS`).
pub const HOLLOW_CROWN_SHARDS: u8 = 7;

/// Co-Op Field Boss HP scaling bonus per additional nearby player (`1 + 0.45 * (n - 1)`).
pub const COOP_BOSS_HP_SCALE_PER_EXTRA_PLAYER: f32 = 0.45;

/// Horizontal share distance in blocks for Co-Op party kills and pay (`Parties.kt::SHARE_RANGE`).
pub const PARTY_SHARE_RANGE_BLOCKS: f64 = 64.0;

/// Share divisor for nearby party mates' contract bonus (`Parties.kt::PAY_SHARE`).
pub const PARTY_PAY_SHARE_DIVISOR: i64 = 4;

// ── Co-Op Party Shared Buff Bitflags ─────────────────────────────────────────────────────────────

/// Nearby party members receive a +25% bonus share of Guild Marks & XP on completed contracts/bounties.
pub const PARTY_BUFF_FELLOWSHIP_PAY: u16 = 1 << 0;
/// Friendly-fire protection between party members (`Parties.kt::onIncomingDamage`).
pub const PARTY_BUFF_FRIENDLY_FIRE_GUARD: u16 = 1 << 1;
/// Shared stamina/focus regeneration aura when fighting a Field Boss together.
pub const PARTY_BUFF_BOSS_RALLY: u16 = 1 << 2;
/// Shared Hearthsworn/Starwatch Ward Light resistance while clearing Lairs together.
pub const PARTY_BUFF_WARD_LIGHT: u16 = 1 << 3;

// ── Verified `assets/guildmark/sounds.json` Audio Event Keys ─────────────────────────────────────

/// UI fanfare when a Field Boss or Lair Boss awakens.
pub const SFX_BOSS_APPEAR: &str = "ui.boss_appear";
/// Victory stinger when a Field Boss, Dragon, or Hollow King falls.
pub const SFX_FOE_VANQUISHED: &str = "ui.foe_vanquished";
/// Discovery chime for new Capital districts, shards, or chapter beats.
pub const SFX_STORY_DISCOVER: &str = "ui.discover";
/// Wax-seal chime for faction oaths, bounties, and story chapters.
pub const SFX_STORY_SEAL: &str = "ui.seal";
/// Dungeon room guards stirring when players enter.
pub const SFX_DUNGEON_STIR: &str = "dungeon.stir";
/// Passing through an unlocked Lair boss mist gate.
pub const SFX_DUNGEON_MIST_PASS: &str = "dungeon.mist_pass";
/// Repelled by a sealed Lair boss mist gate.
pub const SFX_DUNGEON_MIST_DENY: &str = "dungeon.mist_deny";
/// Companion swears a lifelong oath after loyalty chapter 3.
pub const SFX_COMPANION_SWORN: &str = "companion.sworn";
/// Companion approves of a deed.
pub const SFX_COMPANION_APPROVE: &str = "companion.approve";
/// Companion disapproves of a deed.
pub const SFX_COMPANION_DISAPPROVE: &str = "companion.disapprove";
/// Companion downed in combat.
pub const SFX_COMPANION_DOWNED: &str = "companion.downed";
/// Companion revived in combat.
pub const SFX_COMPANION_REVIVE: &str = "companion.revive";
/// Companion loyalty chapter unlocked.
pub const SFX_COMPANION_CHAPTER: &str = "companion.chapter";
/// Starwatch faction rank-up chime.
pub const SFX_FACTION_STARWATCH_RANK: &str = "faction.rank.starwatch";
/// Hearthsworn faction rank-up chime.
pub const SFX_FACTION_HEARTHSWORN_RANK: &str = "faction.rank.hearthsworn";
/// Quiet Hand faction rank-up chime.
pub const SFX_FACTION_QUIET_HAND_RANK: &str = "faction.rank.quiet_hand";
/// Faction expulsion warning tone.
pub const SFX_FACTION_EXPELLED: &str = "faction.expelled";
/// Hearthsworn hold horn / outlaw rally horn.
pub const SFX_FACTION_HOLD_HORN: &str = "faction.hold.horn";
/// Quiet Hand heist alarm bell.
pub const SFX_FACTION_HEIST_ALARM: &str = "faction.heist.alarm";
/// Halvard, the Fallen Warden intro voice cue.
pub const SFX_WARDEN_INTRO: &str = "fallen_warden.voice_intro";
/// Halvard, the Fallen Warden phase-two voice cue.
pub const SFX_WARDEN_PHASE2: &str = "fallen_warden.voice_phase2";
/// Halvard, the Fallen Warden death voice cue.
pub const SFX_WARDEN_DEATH: &str = "fallen_warden.voice_death";
/// Hill Troll roar cue.
pub const SFX_HILL_TROLL_ROAR: &str = "hill_troll.roar";
/// Hill Troll death cue.
pub const SFX_HILL_TROLL_DEATH: &str = "hill_troll.death";
/// Dusk Rider hunting horn cue.
pub const SFX_DUSK_RIDER_HORN: &str = "dusk_rider.horn";
/// Dusk Rider cold-fire phase-two ignition cue.
pub const SFX_DUSK_RIDER_IGNITE: &str = "dusk_rider.ignite";
/// Dusk Rider death cue.
pub const SFX_DUSK_RIDER_DEATH: &str = "dusk_rider.death";
/// Elder Dragon roar cue.
pub const SFX_DRAGON_ROAR: &str = "dragon.roar";
/// Elder Dragon flame breath cue.
pub const SFX_DRAGON_BREATH: &str = "dragon.breath";
/// Elder Dragon death cue.
pub const SFX_DRAGON_DEATH: &str = "dragon.death";
/// Starwatch Renegade arcane shove cue.
pub const SFX_RENEGADE_SHOVE: &str = "faction.renegade.shove";
/// Starwatch Renegade death cue.
pub const SFX_RENEGADE_DEATH: &str = "faction.renegade.death";
/// Hollow Soldier strike cue.
pub const SFX_HOLLOW_SOLDIER_ATTACK: &str = "hollow_soldier.attack";
/// Hollow Soldier death cue.
pub const SFX_HOLLOW_SOLDIER_DEATH: &str = "hollow_soldier.death";

/// Orchestral boss theme for Fallen Warden phase 1.
pub const MUSIC_FALLEN_WARDEN: &str = "music.fallen_warden";
/// Orchestral boss theme for Fallen Warden phase 2 & Hollow King finale.
pub const MUSIC_FALLEN_WARDEN_2: &str = "music.fallen_warden_2";
/// Orchestral boss theme for Hill Troll, Renegade, and Outlaw Captain encounters.
pub const MUSIC_FIELD_BOSS: &str = "music.field_boss";
/// Orchestral boss theme for Dusk Rider encounters.
pub const MUSIC_DUSK_RIDER: &str = "music.dusk_rider";
/// Orchestral boss theme for Elder Dragon encounters.
pub const MUSIC_DRAGON: &str = "music.dragon";

// ── Walled Capitals ──────────────────────────────────────────────────────────────────────────────

/// Cardinal side for a Walled Capital gatehouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CapitalGateSide {
    /// North gatehouse (`-Z`).
    North = 1,
    /// South gatehouse (`+Z`, opens onto the Market Square).
    South = 2,
    /// East gatehouse (`+X`).
    East = 3,
    /// West gatehouse (`-X`).
    West = 4,
}

impl CapitalGateSide {
    /// All four cardinal gatehouse sides in deterministic order.
    pub const ALL: [Self; 4] = [Self::North, Self::South, Self::East, Self::West];

    /// Decodes a wire discriminant into a [`CapitalGateSide`].
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::North),
            2 => Ok(Self::South),
            3 => Ok(Self::East),
            4 => Ok(Self::West),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Horizontal unit direction `(dx, dz)` from the Capital center toward this gatehouse.
    #[must_use]
    pub const fn unit_vec(self) -> (i32, i32) {
        match self {
            Self::North => (0, -1),
            Self::South => (0, 1),
            Self::East => (1, 0),
            Self::West => (-1, 0),
        }
    }

    /// Human-readable cardinal label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::North => "North Gate",
            Self::South => "South Gate",
            Self::East => "East Gate",
            Self::West => "West Gate",
        }
    }
}

/// Functional district within a procedural 64×64 chunk Walled Capital (`CityPlan.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CapitalDistrictKind {
    /// Stepped central Citadel Keep & royal spire (`r <= 36`).
    CitadelKeep = 1,
    /// Inner paved Grand Plaza (`r <= 62`) with Guild Hall, Starwatch Library, and Tavern.
    GrandPlaza = 2,
    /// South-east Cathedral Quarter off the Grand Plaza.
    CathedralQuarter = 3,
    /// South-west Noble Quarter & manors.
    NobleQuarter = 4,
    /// Bustling Market Square inside the South Gate.
    MarketSquare = 5,
    /// Lower-town Craftsmen & Workshops Ward.
    CraftsmenWard = 6,
    /// Hearthsworn Barracks, Stables & Training Yard.
    BarracksYard = 7,
    /// Coastal Harbour Ward, Quays & Lighthouse (present on ocean-facing Capitals).
    HarbourWard = 8,
    /// Outer Glacis, Farms & Hamlets filling the 64×64 chunk Capital domain.
    OuterFarms = 9,
}

impl CapitalDistrictKind {
    /// Decodes a wire discriminant into a [`CapitalDistrictKind`].
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::CitadelKeep),
            2 => Ok(Self::GrandPlaza),
            3 => Ok(Self::CathedralQuarter),
            4 => Ok(Self::NobleQuarter),
            5 => Ok(Self::MarketSquare),
            6 => Ok(Self::CraftsmenWard),
            7 => Ok(Self::BarracksYard),
            8 => Ok(Self::HarbourWard),
            9 => Ok(Self::OuterFarms),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Canonical display name for this Capital district.
    #[must_use]
    pub const fn default_name(self) -> &'static str {
        match self {
            Self::CitadelKeep => "Citadel Keep",
            Self::GrandPlaza => "Grand Plaza",
            Self::CathedralQuarter => "Cathedral Quarter",
            Self::NobleQuarter => "Noble Quarter",
            Self::MarketSquare => "Market Square",
            Self::CraftsmenWard => "Craftsmen's Ward",
            Self::BarracksYard => "Hearthsworn Barracks",
            Self::HarbourWard => "Harbour Quay",
            Self::OuterFarms => "Outer Farms",
        }
    }
}

/// Wire summary of one arched gatehouse in a Walled Capital curtain wall.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapitalGatehouse {
    /// Cardinal side of the curtain wall.
    pub side: CapitalGateSide,
    /// World X of the gatehouse archway center.
    pub x: i32,
    /// Standing floor Y at the archway threshold.
    pub y: i32,
    /// World Z of the gatehouse archway center.
    pub z: i32,
    /// Whether the portcullis is raised for road traffic.
    pub open: bool,
    /// Whether this side opens onto the coastal harbour quay instead of a land road.
    pub harbour_gate: bool,
    /// Number of active city watch guards stationed at this gatehouse.
    pub guard_count: u8,
}

/// Wire summary of one district inside a Walled Capital.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapitalDistrictSummary {
    /// District archetype.
    pub kind: CapitalDistrictKind,
    /// Localized/generated district name.
    pub name: String,
    /// World X of district center.
    pub center_x: i32,
    /// Standing floor Y of district center.
    pub center_y: i32,
    /// World Z of district center.
    pub center_z: i32,
    /// Approximate district footprint radius in blocks.
    pub radius: u16,
    /// Whether players in this Chronicle have discovered this district.
    pub discovered: bool,
}

/// Wire summary of a deterministic 64×64 chunk Walled Capital aligned with `guildmark-world`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapitalLayoutSummary {
    /// Deterministic Capital identifier derived from `(macro_x, macro_z)`.
    pub capital_id: i64,
    /// Procedural Capital name.
    pub name: String,
    /// World X center matching `guildmark_world::CapitalSite::x`.
    pub center_x: i32,
    /// Base terrace Y matching `guildmark_world::CapitalSite::base_y`.
    pub base_y: i32,
    /// Keep plinth Y matching `guildmark_world::CapitalSite::keep_y`.
    pub keep_y: i32,
    /// World Z center matching `guildmark_world::CapitalSite::z`.
    pub center_z: i32,
    /// Total Capital domain span in chunks (`64` for 64×64 chunks).
    pub chunk_span: u16,
    /// Curtain wall centerline radius in blocks (`161`, matching `CAPITAL_WALL_RADIUS`).
    pub wall_radius: u16,
    /// Whether this Capital has an ocean-facing coastal Harbour Ward.
    pub has_harbour: bool,
    /// Cardinal gatehouses piercing the curtain wall.
    pub gatehouses: Vec<CapitalGatehouse>,
    /// Named districts inside and around the walls.
    pub districts: Vec<CapitalDistrictSummary>,
}

// ── Lairs & Dungeons ─────────────────────────────────────────────────────────────────────────────

/// Lair / Dungeon architectural & encounter theme (`LairTheme.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum LairThemeKind {
    /// Mossy cavern spider den (Broodmother vault / rank 0).
    SpiderDen = 1,
    /// Timbered abandoned mineshaft (rank 1).
    OldMine = 2,
    /// Palisaded surface bandit camp (rank 1).
    BanditCamp = 3,
    /// Cracked stone crypt barrow (Barrow Lord vault / rank 2).
    Barrow = 4,
    /// Ruined King's Road fort holding Halvard, the Fallen Warden (rank 2).
    WardensWatch = 5,
    /// Dark-oak mushroom grotto (Hollow Crone vault / rank 3).
    WitchHollow = 6,
    /// Blackstone magma caldera (Ash Warden vault / rank 5).
    AshenPit = 7,
    /// Flooded prismarine vault (Drowned Herald vault / rank 4).
    SunkenShrine = 8,
    /// Glacial ice vault (Frost Regent vault / rank 5).
    RimeVault = 9,
    /// Harl Voss's camp for Bram's loyalty chapter 2.
    TurncoatCamp = 10,
    /// Corvin Ashe's deepslate archive for Lucan's loyalty chapter 3.
    AsheArchive = 11,
}

impl LairThemeKind {
    /// Decodes a wire discriminant into a [`LairThemeKind`].
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::SpiderDen),
            2 => Ok(Self::OldMine),
            3 => Ok(Self::BanditCamp),
            4 => Ok(Self::Barrow),
            5 => Ok(Self::WardensWatch),
            6 => Ok(Self::WitchHollow),
            7 => Ok(Self::AshenPit),
            8 => Ok(Self::SunkenShrine),
            9 => Ok(Self::RimeVault),
            10 => Ok(Self::TurncoatCamp),
            11 => Ok(Self::AsheArchive),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Stable string identifier matching `LairTheme.kt`.
    #[must_use]
    pub const fn id_str(self) -> &'static str {
        match self {
            Self::SpiderDen => "spider_den",
            Self::OldMine => "old_mine",
            Self::BanditCamp => "bandit_camp",
            Self::Barrow => "barrow",
            Self::WardensWatch => "wardens_watch",
            Self::WitchHollow => "witch_hollow",
            Self::AshenPit => "ashen_pit",
            Self::SunkenShrine => "sunken_shrine",
            Self::RimeVault => "rime_vault",
            Self::TurncoatCamp => "turncoat_camp",
            Self::AsheArchive => "ashe_archive",
        }
    }

    /// Display title matching `assets/guildmark/lang/en_us.json`.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::SpiderDen => "Spider Den",
            Self::OldMine => "Old Mine",
            Self::BanditCamp => "Bandit Camp",
            Self::Barrow => "Barrow",
            Self::WardensWatch => "Warden's Watch",
            Self::WitchHollow => "Witch's Hollow",
            Self::AshenPit => "Ashen Pit",
            Self::SunkenShrine => "Sunken Shrine",
            Self::RimeVault => "Rime Vault",
            Self::TurncoatCamp => "Harl's Camp",
            Self::AsheArchive => "Ashe Archive",
        }
    }
}

/// Functional room type inside a multi-room dungeon plan (`DungeonPlan.kt::RoomKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum LairRoomKind {
    /// Entry chamber (always room index `0`).
    Entrance = 1,
    /// Guarded combat hall along the main path.
    Hall = 2,
    /// Optional side chamber holding treasure chests and relics.
    Treasure = 3,
    /// Final boss chamber sealed behind a mist gate (always the last room).
    Boss = 4,
}

impl LairRoomKind {
    /// Decodes a wire discriminant into a [`LairRoomKind`].
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Entrance),
            2 => Ok(Self::Hall),
            3 => Ok(Self::Treasure),
            4 => Ok(Self::Boss),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// Progression state of a single room inside a Lair/Dungeon.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum LairRoomStatus {
    /// Room has not yet been entered by players.
    Unexplored = 1,
    /// Room guards have stirred and combat is active.
    Active = 2,
    /// All guards in the room have been defeated.
    Cleared = 3,
    /// Boss room sealed behind an impassable mist wall until preceding halls are cleared.
    MistSealed = 4,
}

impl LairRoomStatus {
    /// Decodes a wire discriminant into a [`LairRoomStatus`].
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Unexplored),
            2 => Ok(Self::Active),
            3 => Ok(Self::Cleared),
            4 => Ok(Self::MistSealed),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// Wire summary of a single room in a Lair/Dungeon blueprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LairRoomSummary {
    /// Zero-based room index (`0` = Entrance, `rooms.len() - 1` = Boss).
    pub room_index: u8,
    /// Room archetype.
    pub kind: LairRoomKind,
    /// Current exploration / clear status.
    pub status: LairRoomStatus,
    /// World X of room center.
    pub center_x: i32,
    /// World floor Y of the room.
    pub floor_y: i32,
    /// World Z of room center.
    pub center_z: i32,
    /// Remaining hostile guards/bosses inside this room.
    pub remaining_foes: u16,
}

/// Wire summary of an active Lair or Hollow Crown Courtier Vault.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LairProgressSummary {
    /// Persistent Lair identifier.
    pub lair_id: i64,
    /// Theme determining architectural palette and foes.
    pub theme: LairThemeKind,
    /// Display name of the Lair or Courtier Vault.
    pub name: String,
    /// Difficulty rank (`0..=6`).
    pub rank: u8,
    /// Whether this is a major multi-hall underground dungeon.
    pub major: bool,
    /// Optional Hollow Crown shard index (`1..=6`) guarded by this vault.
    pub vault_shard: Option<u8>,
    /// Whether the mist gate into the Boss room can currently be crossed.
    pub boss_mist_open: bool,
    /// Whether the entire Lair (including its boss) has been cleared.
    pub cleared: bool,
    /// Ordered list of rooms (`0` = Entrance, last = Boss).
    pub rooms: Vec<LairRoomSummary>,
}

// ── Custom Enemies, Field Bosses & Dragons ───────────────────────────────────────────────────────

/// Canonical Slice D4 custom enemies, Field Bosses, Elder Dragons, and the Hollow King.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum BossKind {
    /// Halvard, the Fallen Warden (`FallenWarden.kt` — 300 HP, 170 stance, 2 phases).
    FallenWarden = 1,
    /// Hollow Soldier (`HollowSoldier.kt` — 34 HP, 40 stance, custom enemy).
    HollowSoldier = 2,
    /// Hill Troll field boss (`HillTroll.kt` — 360 HP, 220 stance, 2 phases).
    HillTroll = 3,
    /// Dusk Rider nocturnal field boss (`DuskRider.kt` — 280 HP, 240 stance, 2 phases).
    DuskRider = 4,
    /// Starwatch Renegade boss (`Renegade.kt` — 260 HP, 120 stance, 2 phases).
    Renegade = 5,
    /// Elder Dragon roost apex boss (`Dragon.kt` — 450 HP, 420 stance, 3 phases).
    ElderDragon = 6,
    /// Outlaw Captain leading a bandit camp or raid (`OutlawCamps.kt` — 180 HP, 110 stance, 2 phases).
    OutlawCaptain = 7,
    /// The Hollow King main-story final boss (`HollowKing.kt` — 500 HP, 320 stance, 3 phases).
    HollowKing = 8,
}

impl BossKind {
    /// All canonical Slice D4 enemy/boss kinds.
    pub const ALL: [Self; 8] = [
        Self::FallenWarden,
        Self::HollowSoldier,
        Self::HillTroll,
        Self::DuskRider,
        Self::Renegade,
        Self::ElderDragon,
        Self::OutlawCaptain,
        Self::HollowKing,
    ];

    /// Decodes a wire discriminant into a [`BossKind`].
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::FallenWarden),
            2 => Ok(Self::HollowSoldier),
            3 => Ok(Self::HillTroll),
            4 => Ok(Self::DuskRider),
            5 => Ok(Self::Renegade),
            6 => Ok(Self::ElderDragon),
            7 => Ok(Self::OutlawCaptain),
            8 => Ok(Self::HollowKing),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Parses a stable snake-case identifier into a [`BossKind`].
    #[must_use]
    pub fn from_id_str(id: &str) -> Option<Self> {
        match id {
            "fallen_warden" => Some(Self::FallenWarden),
            "hollow_soldier" => Some(Self::HollowSoldier),
            "hill_troll" => Some(Self::HillTroll),
            "dusk_rider" => Some(Self::DuskRider),
            "renegade" => Some(Self::Renegade),
            "elder_dragon" | "dragon" => Some(Self::ElderDragon),
            "outlaw_captain" => Some(Self::OutlawCaptain),
            "hollow_king" => Some(Self::HollowKing),
            _ => None,
        }
    }

    /// Stable string identifier persisted in SQLite and referenced in story flags.
    #[must_use]
    pub const fn id_str(self) -> &'static str {
        match self {
            Self::FallenWarden => "fallen_warden",
            Self::HollowSoldier => "hollow_soldier",
            Self::HillTroll => "hill_troll",
            Self::DuskRider => "dusk_rider",
            Self::Renegade => "renegade",
            Self::ElderDragon => "elder_dragon",
            Self::OutlawCaptain => "outlaw_captain",
            Self::HollowKing => "hollow_king",
        }
    }

    /// Default boss display title matching `en_us.json`.
    #[must_use]
    pub const fn default_title(self) -> &'static str {
        match self {
            Self::FallenWarden => "Halvard, the Fallen Warden",
            Self::HollowSoldier => "Hollow Soldier",
            Self::HillTroll => "Gnarltooth, Hill Troll",
            Self::DuskRider => "Aldric Vane, the Dusk Rider",
            Self::Renegade => "Veylen, Starwatch Renegade",
            Self::ElderDragon => "Cindermaw, Elder Dragon",
            Self::OutlawCaptain => "Harl Voss, Outlaw Captain",
            Self::HollowKing => "The Hollow King",
        }
    }

    /// Returns `true` if this enemy uses a full HUD Boss Bar and instanced boss loot.
    #[must_use]
    pub const fn is_boss(self) -> bool {
        !matches!(self, Self::HollowSoldier)
    }

    /// Base solo max HP at Tier 1 from the Kotlin oracle (`createAttributes()`).
    #[must_use]
    pub const fn base_max_hp(self) -> f32 {
        match self {
            Self::FallenWarden => 300.0,
            Self::HollowSoldier => 34.0,
            Self::HillTroll => 360.0,
            Self::DuskRider => 280.0,
            Self::Renegade => 260.0,
            Self::ElderDragon => 450.0,
            Self::OutlawCaptain => 180.0,
            Self::HollowKing => 500.0,
        }
    }

    /// Base posture / stance bar maximum from the Kotlin oracle (`maxStance`).
    #[must_use]
    pub const fn base_max_posture(self) -> f32 {
        match self {
            Self::FallenWarden => 170.0,
            Self::HollowSoldier => 40.0,
            Self::HillTroll => 220.0,
            Self::DuskRider => 240.0,
            Self::Renegade => 120.0,
            Self::ElderDragon => 420.0,
            Self::OutlawCaptain => 110.0,
            Self::HollowKing => 320.0,
        }
    }

    /// Base attack damage from the Kotlin oracle (`ATTACK_DAMAGE`).
    #[must_use]
    pub const fn base_damage(self) -> f32 {
        match self {
            Self::FallenWarden | Self::DuskRider => 9.0,
            Self::HollowSoldier => 5.0,
            Self::HillTroll | Self::Renegade => 10.0,
            Self::ElderDragon | Self::HollowKing => 14.0,
            Self::OutlawCaptain => 8.0,
        }
    }

    /// Number of combat phases for this encounter.
    #[must_use]
    pub const fn max_phases(self) -> u8 {
        match self {
            Self::HollowSoldier => 1,
            Self::FallenWarden
            | Self::HillTroll
            | Self::DuskRider
            | Self::Renegade
            | Self::OutlawCaptain => 2,
            Self::ElderDragon | Self::HollowKing => 3,
        }
    }

    /// Co-Op HP scaling multiplier for `player_count` nearby players: `1 + 0.45 * (n - 1)`.
    #[must_use]
    pub fn coop_hp_multiplier(player_count: u8) -> f32 {
        let extra = player_count.saturating_sub(1);
        1.0 + COOP_BOSS_HP_SCALE_PER_EXTRA_PLAYER * f32::from(extra)
    }

    /// World progression-tier HP multiplier matching `HillTroll.kt` / `DuskRider.kt` / `Dragon.kt`
    /// (`+35%` per tier above Tier 1).
    #[must_use]
    pub fn tier_hp_multiplier(tier: u8) -> f32 {
        let extra = tier.saturating_sub(1);
        1.0 + 0.35 * f32::from(extra)
    }

    /// Verified `sounds.json` orchestral music track key for this boss and combat phase.
    #[must_use]
    pub const fn music_key(self, phase: u8) -> Option<&'static str> {
        match self {
            Self::FallenWarden => {
                if phase >= 2 {
                    Some(MUSIC_FALLEN_WARDEN_2)
                } else {
                    Some(MUSIC_FALLEN_WARDEN)
                }
            }
            Self::HollowSoldier => None,
            Self::HillTroll | Self::Renegade | Self::OutlawCaptain => Some(MUSIC_FIELD_BOSS),
            Self::DuskRider => Some(MUSIC_DUSK_RIDER),
            Self::ElderDragon => Some(MUSIC_DRAGON),
            Self::HollowKing => Some(MUSIC_FALLEN_WARDEN_2),
        }
    }

    /// Verified `sounds.json` intro / aggro sound cue for this enemy.
    #[must_use]
    pub const fn intro_sfx(self) -> &'static str {
        match self {
            Self::FallenWarden => SFX_WARDEN_INTRO,
            Self::HollowSoldier => SFX_HOLLOW_SOLDIER_ATTACK,
            Self::HillTroll => SFX_HILL_TROLL_ROAR,
            Self::DuskRider => SFX_DUSK_RIDER_HORN,
            Self::Renegade => SFX_RENEGADE_SHOVE,
            Self::ElderDragon => SFX_DRAGON_ROAR,
            Self::OutlawCaptain => SFX_FACTION_HOLD_HORN,
            Self::HollowKing => SFX_BOSS_APPEAR,
        }
    }

    /// Verified `sounds.json` phase-transition sound cue for this enemy.
    #[must_use]
    pub const fn phase_shift_sfx(self) -> &'static str {
        match self {
            Self::FallenWarden => SFX_WARDEN_PHASE2,
            Self::HollowSoldier => SFX_HOLLOW_SOLDIER_ATTACK,
            Self::HillTroll => SFX_HILL_TROLL_ROAR,
            Self::DuskRider => SFX_DUSK_RIDER_IGNITE,
            Self::Renegade => SFX_RENEGADE_SHOVE,
            Self::ElderDragon => SFX_DRAGON_BREATH,
            Self::OutlawCaptain => SFX_FACTION_HOLD_HORN,
            Self::HollowKing => SFX_BOSS_APPEAR,
        }
    }

    /// Verified `sounds.json` death sound cue for this enemy.
    #[must_use]
    pub const fn death_sfx(self) -> &'static str {
        match self {
            Self::FallenWarden => SFX_WARDEN_DEATH,
            Self::HollowSoldier => SFX_HOLLOW_SOLDIER_DEATH,
            Self::HillTroll => SFX_HILL_TROLL_DEATH,
            Self::DuskRider => SFX_DUSK_RIDER_DEATH,
            Self::Renegade => SFX_RENEGADE_DEATH,
            Self::ElderDragon => SFX_DRAGON_DEATH,
            Self::OutlawCaptain | Self::HollowKing => SFX_FOE_VANQUISHED,
        }
    }
}

/// Active combat telegraph displayed on the Boss Bar so players can time parries and dodges.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BossTelegraphKind {
    /// No active heavy attack telegraph.
    None = 0,
    /// Wide cleaving horizontal sweep.
    Sweep = 1,
    /// Delayed high-posture overhead slam.
    OverheadSlam = 2,
    /// Gap-closing bull charge or couched lance rush.
    Charge = 3,
    /// Rolling crown-fire ground wave (Fallen Warden phase 2).
    FlameWave = 4,
    /// Torn-up boulder hurl (Hill Troll).
    BoulderThrow = 5,
    /// Homing cold-light lantern wisps (Dusk Rider).
    LanternWisp = 6,
    /// Sweeping dragonfire breath cone (Elder Dragon).
    DragonBreath = 7,
    /// Aerial dive-bomb slam (Elder Dragon).
    DiveBomb = 8,
    /// Burning Crown lightning storm (Hollow King phase 3).
    CrownStorm = 9,
    /// Outlaw Captain rallying horn call.
    RallyHorn = 10,
    /// Starwatch Renegade arcane stone volley.
    ArcaneVolley = 11,
}

impl BossTelegraphKind {
    /// Decodes a wire discriminant into a [`BossTelegraphKind`].
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::None),
            1 => Ok(Self::Sweep),
            2 => Ok(Self::OverheadSlam),
            3 => Ok(Self::Charge),
            4 => Ok(Self::FlameWave),
            5 => Ok(Self::BoulderThrow),
            6 => Ok(Self::LanternWisp),
            7 => Ok(Self::DragonBreath),
            8 => Ok(Self::DiveBomb),
            9 => Ok(Self::CrownStorm),
            10 => Ok(Self::RallyHorn),
            11 => Ok(Self::ArcaneVolley),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Short uppercase warning label shown beneath the HUD boss bar during the windup.
    #[must_use]
    pub const fn warning_label(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Sweep => Some("WIDE SWEEP"),
            Self::OverheadSlam => Some("OVERHEAD SLAM"),
            Self::Charge => Some("CHARGING STRIKE"),
            Self::FlameWave => Some("CROWN FLAME WAVE"),
            Self::BoulderThrow => Some("BOULDER HURL"),
            Self::LanternWisp => Some("COLD-LIGHT WISPS"),
            Self::DragonBreath => Some("DRAGONFIRE BREATH"),
            Self::DiveBomb => Some("SKYWARD DIVE"),
            Self::CrownStorm => Some("CROWN LIGHTNING STORM"),
            Self::RallyHorn => Some("BAND RALLY HORN"),
            Self::ArcaneVolley => Some("ARCANE STONE VOLLEY"),
        }
    }
}

/// Authoritative Boss Bar wire snapshot synchronized to nearby players (`guildmark:story`).
#[derive(Clone, Debug, PartialEq)]
pub struct BossBarState {
    /// Persistent encounter ID in `boss_encounters`.
    pub encounter_id: i64,
    /// Live server entity ID (for lock-on & world markers).
    pub entity_id: i32,
    /// Enemy/boss archetype.
    pub kind: BossKind,
    /// Display title (e.g. `"Gnarltooth, Hill Troll"`).
    pub name: String,
    /// Current combat phase (`1..=max_phases`).
    pub phase: u8,
    /// Total combat phases for this boss.
    pub max_phases: u8,
    /// Current HP.
    pub hp: f32,
    /// Current Co-Op & tier scaled maximum HP.
    pub max_hp: f32,
    /// Accumulated posture/stance damage (`0.0..=max_posture`).
    pub posture: f32,
    /// Posture break threshold.
    pub max_posture: f32,
    /// Whether the boss is currently stance-broken and open for a riposte.
    pub staggered: bool,
    /// Active windup telegraph, if any.
    pub telegraph: BossTelegraphKind,
    /// Remaining windup ticks before impact (`0` if idle).
    pub telegraph_ticks: u16,
    /// Number of nearby participating Co-Op players scaling this boss's HP.
    pub coop_player_count: u8,
    /// Applied Co-Op HP multiplier (`1.0 + 0.45 * (n - 1)`).
    pub hp_scale_mult: f32,
    /// `true` while combat is active; `false` removes/dismisses the HUD boss bar.
    pub active: bool,
}

/// Rarity tier for instanced per-player boss loot items.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BossLootRarity {
    /// Standard supplies or trophy materials.
    Common = 1,
    /// Uncommon forged gear or cache.
    Uncommon = 2,
    /// Rare boss trophy or weapon.
    Rare = 3,
    /// Epic high-tier relic.
    Epic = 4,
    /// Unique signature Guildmark relic or Crown Shard.
    Relic = 5,
}

impl BossLootRarity {
    /// Decodes a wire discriminant into a [`BossLootRarity`].
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Common),
            2 => Ok(Self::Uncommon),
            3 => Ok(Self::Rare),
            4 => Ok(Self::Epic),
            5 => Ok(Self::Relic),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Dark-iron & gold HUD accent RGB color (`0x00RR_GGBB`) for this rarity tier.
    #[must_use]
    pub const fn accent_rgb(self) -> u32 {
        match self {
            Self::Common => 0x00C8_C4BA,
            Self::Uncommon => 0x007F_C97A,
            Self::Rare => 0x006A_A8E8,
            Self::Epic => 0x00C0_8CFF,
            Self::Relic => 0x00E8_C258,
        }
    }
}

/// One rolled item inside an independent instanced per-player boss loot drop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BossLootItem {
    /// Namespaced item key (e.g. `"guildmark:warden_greatsword"` or `"guildmark:crown_shard"`).
    pub item_key: String,
    /// Localized display name shown in the loot toast.
    pub display_name: String,
    /// Stack count.
    pub count: u16,
    /// Rarity tier for UI tinting.
    pub rarity: BossLootRarity,
}

/// Independent instanced loot drop awarded privately to one participating player on boss kill.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BossInstancedLootDrop {
    /// Persistent drop row ID in `boss_instanced_loot`.
    pub drop_id: i64,
    /// Encounter ID that generated this drop.
    pub encounter_id: i64,
    /// Boss kind defeated.
    pub boss_kind: BossKind,
    /// Boss display title.
    pub boss_name: String,
    /// Player UUID who exclusively owns this instanced drop.
    pub recipient_uuid: String,
    /// Guild Marks awarded to this player.
    pub guild_marks: i64,
    /// Guild XP awarded to this player.
    pub xp: u32,
    /// Independently rolled items for this player.
    pub items: Vec<BossLootItem>,
    /// Whether this player has already claimed the drop.
    pub claimed: bool,
}

// ── Outlaw Ambush & Bounty Events ────────────────────────────────────────────────────────────────

/// Kind of Outlaw world event (`outlaw/` package).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum OutlawEventKind {
    /// Wild outlaw band camp with strongbox and lookout tower (`OutlawCamp.kt`).
    BanditCamp = 1,
    /// Roadside highwayman ambush along King's Roads.
    RoadAmbush = 2,
    /// Dusk/evening outlaw raid on a nearby settlement (`Raids.kt`).
    VillageRaid = 3,
    /// Kidnapped townsfolk captive rescue (`Captives.kt`).
    CaptiveRescue = 4,
    /// High-value bounty hunt targeting an Outlaw Captain.
    CaptainBounty = 5,
}

impl OutlawEventKind {
    /// Decodes a wire discriminant into an [`OutlawEventKind`].
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::BanditCamp),
            2 => Ok(Self::RoadAmbush),
            3 => Ok(Self::VillageRaid),
            4 => Ok(Self::CaptiveRescue),
            5 => Ok(Self::CaptainBounty),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// Wire summary of an active or resolved Outlaw ambush/camp/bounty event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlawEventSummary {
    /// Unique event identifier.
    pub event_id: i64,
    /// Event archetype.
    pub kind: OutlawEventKind,
    /// Name of the Outlaw Captain leading the band.
    pub captain_name: String,
    /// Event center X.
    pub x: i32,
    /// Event center Y.
    pub y: i32,
    /// Event center Z.
    pub z: i32,
    /// Remaining outlaw fighters before the band breaks.
    pub remaining_outlaws: u16,
    /// Guild Marks bounty payout on resolution.
    pub bounty_marks: i64,
    /// Whether the event has been resolved (captain slain / band routed).
    pub resolved: bool,
}

// ── Factions ─────────────────────────────────────────────────────────────────────────────────────

/// The three Capital-seated Factions (`Faction.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum FactionKind {
    /// The Starwatch mage college led by Idris Vael.
    Starwatch = 1,
    /// The Hearthsworn knightly order led by Corra Wystan (rival of Quiet Hand).
    Hearthsworn = 2,
    /// The Quiet Hand thieves' ring led by Odile Fenn (rival of Hearthsworn).
    QuietHand = 3,
}

impl FactionKind {
    /// All three Guildmark Factions.
    pub const ALL: [Self; 3] = [Self::Starwatch, Self::Hearthsworn, Self::QuietHand];

    /// Maximum Faction rank (`Faction.kt::RANKS`).
    pub const MAX_RANK: u8 = 5;

    /// Zero-based chapter index that permanently shuts out the rival faction (`Faction.kt::RIVAL_CHAPTER`).
    pub const RIVAL_CHAPTER_INDEX: u8 = 3;

    /// Decodes a wire discriminant into a [`FactionKind`].
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Starwatch),
            2 => Ok(Self::Hearthsworn),
            3 => Ok(Self::QuietHand),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Parses a stable snake-case identifier into a [`FactionKind`].
    #[must_use]
    pub fn from_id_str(id: &str) -> Option<Self> {
        match id {
            "starwatch" => Some(Self::Starwatch),
            "hearthsworn" => Some(Self::Hearthsworn),
            "quiet_hand" => Some(Self::QuietHand),
            _ => None,
        }
    }

    /// Stable identifier matching `Faction.kt::id`.
    #[must_use]
    pub const fn id_str(self) -> &'static str {
        match self {
            Self::Starwatch => "starwatch",
            Self::Hearthsworn => "hearthsworn",
            Self::QuietHand => "quiet_hand",
        }
    }

    /// Display name matching `en_us.json`.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Starwatch => "The Starwatch",
            Self::Hearthsworn => "The Hearthsworn",
            Self::QuietHand => "The Quiet Hand",
        }
    }

    /// Named Capital seat leader (`StoryCharacter.kt`).
    #[must_use]
    pub const fn leader_name(self) -> &'static str {
        match self {
            Self::Starwatch => "Idris Vael",
            Self::Hearthsworn => "Corra Wystan",
            Self::QuietHand => "Odile Fenn",
        }
    }

    /// Rival faction closed off upon completing chapter 4 (`Faction.kt::rival`).
    #[must_use]
    pub const fn rival(self) -> Option<Self> {
        match self {
            Self::Starwatch => None,
            Self::Hearthsworn => Some(Self::QuietHand),
            Self::QuietHand => Some(Self::Hearthsworn),
        }
    }

    /// Signature RGB color (`0x00RR_GGBB`) from `Faction.kt`.
    #[must_use]
    pub const fn color_rgb(self) -> u32 {
        match self {
            Self::Starwatch => 0x009A_B4FF,
            Self::Hearthsworn => 0x00E5_8A4A,
            Self::QuietHand => 0x008F_BF7A,
        }
    }

    /// Verified `sounds.json` rank-up cue for this faction.
    #[must_use]
    pub const fn rank_sfx(self) -> &'static str {
        match self {
            Self::Starwatch => SFX_FACTION_STARWATCH_RANK,
            Self::Hearthsworn => SFX_FACTION_HEARTHSWORN_RANK,
            Self::QuietHand => SFX_FACTION_QUIET_HAND_RANK,
        }
    }

    /// Exact rank title for `rank` (`1..=5`, or `"Unaligned"` for `0`) from `en_us.json`.
    #[must_use]
    pub const fn rank_title(self, rank: u8) -> &'static str {
        match (self, rank) {
            (_, 0) => "Unaligned",
            (Self::Starwatch, 1) => "Candle",
            (Self::Starwatch, 2) => "Lamp",
            (Self::Starwatch, 3) => "Lantern",
            (Self::Starwatch, 4) => "Beacon",
            (Self::Starwatch, _) => "Star",
            (Self::Hearthsworn, 1) => "Squire",
            (Self::Hearthsworn, 2) => "Sworn",
            (Self::Hearthsworn, 3) => "Knight",
            (Self::Hearthsworn, 4) => "Banneret",
            (Self::Hearthsworn, _) => "Hearthwarden",
            (Self::QuietHand, 1) => "Lookout",
            (Self::QuietHand, 2) => "Cutpurse",
            (Self::QuietHand, 3) => "Picklock",
            (Self::QuietHand, 4) => "Shadow",
            (Self::QuietHand, _) => "Right Hand",
        }
    }

    /// Formats the active build perk descriptions for a member at `rank` (`Faction.kt::perks`).
    #[must_use]
    pub fn perk_descriptions(self, rank: u8, expelled: bool) -> Vec<String> {
        if expelled || rank == 0 {
            return Vec::new();
        }
        let r = u32::from(rank.min(Self::MAX_RANK));
        match self {
            Self::Starwatch => vec![
                format!("+{}% Sorcery Damage", r * 3),
                format!("+{}% Focus Regeneration", r * 4),
            ],
            Self::Hearthsworn => vec![
                format!("+{}% Undead Damage", r * 3),
                format!("-{}% Guard Block Stamina Cost", r * 3),
            ],
            Self::QuietHand => vec![
                format!("+{}% Stealth", r * 4),
                format!("+{}% Backstab Damage", r * 4),
            ],
        }
    }
}

/// Wire summary of a player's standing with one Faction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FactionStandingSummary {
    /// Which Capital Faction.
    pub faction: FactionKind,
    /// Current rank (`0..=5`, `0` if unaligned or expelled).
    pub rank: u8,
    /// Numeric reputation score.
    pub reputation: i32,
    /// Completed faction questline chapters (`0..=5`).
    pub chapters_done: u8,
    /// Whether this faction has expelled or barred the player.
    pub expelled: bool,
    /// Human-readable active perk summaries.
    pub active_perks: Vec<String>,
}

// ── Named Companions ─────────────────────────────────────────────────────────────────────────────

/// The four Named Companions who can travel and fight alongside players (`CompanionKind.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum CompanionKind {
    /// Bram Hale — Greyhart Company greatsword vanguard (`60 HP`, `Style.BLADE`).
    Bram = 1,
    /// Ysolde Marsh — Lamplighter censer healer & warder (`40 HP`, `Style.PRAYER`).
    Ysolde = 2,
    /// Kestrel Vey — Thornwood bow & dagger ranger (`44 HP`, `Style.BOW`).
    Kestrel = 3,
    /// Lucan Dray — Ex-Starwatch arcane caster (`36 HP`, `Style.SORCERY`).
    Lucan = 4,
}

impl CompanionKind {
    /// All four Named Companions.
    pub const ALL: [Self; 4] = [Self::Bram, Self::Ysolde, Self::Kestrel, Self::Lucan];

    /// Minimum loyalty clamp (`CompanionKind.kt::LEAST`).
    pub const MIN_LOYALTY: i16 = -50;
    /// Maximum loyalty clamp (`CompanionKind.kt::MOST`).
    pub const MAX_LOYALTY: i16 = 100;
    /// Starting loyalty upon joining (`CompanionKind.kt::FIRST`).
    pub const INITIAL_LOYALTY: i16 = 10;
    /// Loyalty threshold at or below which a companion leaves (`CompanionKind.kt::LEAVE_AT`).
    pub const LEAVE_LOYALTY: i16 = -25;
    /// Loyalty thresholds opening chapters 1, 2, and 3 (`CompanionKind.kt::CHAPTERS`).
    pub const CHAPTER_THRESHOLDS: [i16; 3] = [25, 50, 75];

    /// Decodes a wire discriminant into a [`CompanionKind`].
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Bram),
            2 => Ok(Self::Ysolde),
            3 => Ok(Self::Kestrel),
            4 => Ok(Self::Lucan),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Parses a stable snake-case identifier into a [`CompanionKind`].
    #[must_use]
    pub fn from_id_str(id: &str) -> Option<Self> {
        match id {
            "bram" => Some(Self::Bram),
            "ysolde" => Some(Self::Ysolde),
            "kestrel" => Some(Self::Kestrel),
            "lucan" => Some(Self::Lucan),
            _ => None,
        }
    }

    /// Stable identifier matching `CompanionKind.kt::id`.
    #[must_use]
    pub const fn id_str(self) -> &'static str {
        match self {
            Self::Bram => "bram",
            Self::Ysolde => "ysolde",
            Self::Kestrel => "kestrel",
            Self::Lucan => "lucan",
        }
    }

    /// Full display name (`StoryCharacter.kt`).
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Bram => "Bram Hale",
            Self::Ysolde => "Ysolde Marsh",
            Self::Kestrel => "Kestrel Vey",
            Self::Lucan => "Lucan Dray",
        }
    }

    /// Fighting style label (`CompanionKind.kt::Style`).
    #[must_use]
    pub const fn style_label(self) -> &'static str {
        match self {
            Self::Bram => "Greatsword Vanguard",
            Self::Ysolde => "Lamplighter Healer",
            Self::Kestrel => "Thornwood Ranger",
            Self::Lucan => "Starwatch Arcanist",
        }
    }

    /// Base maximum HP matching `CompanionKind.kt`.
    #[must_use]
    pub const fn base_max_hp(self) -> f32 {
        match self {
            Self::Bram => 60.0,
            Self::Ysolde => 40.0,
            Self::Kestrel => 44.0,
            Self::Lucan => 36.0,
        }
    }

    /// Signature HUD color (`0x00RR_GGBB`) from `StoryCharacter.kt`.
    #[must_use]
    pub const fn color_rgb(self) -> u32 {
        match self {
            Self::Bram => 0x00A8_A39A,
            Self::Ysolde => 0x00E8_B866,
            Self::Kestrel => 0x006F_A05A,
            Self::Lucan => 0x008F_A8D8,
        }
    }

    /// Standing band (`0..=5`) matching `CompanionKind.kt::band`.
    #[must_use]
    pub const fn standing_band(loyalty: i16, sworn: bool) -> u8 {
        if sworn {
            5
        } else if loyalty < 0 {
            0
        } else if loyalty < Self::CHAPTER_THRESHOLDS[0] {
            1
        } else if loyalty < Self::CHAPTER_THRESHOLDS[1] {
            2
        } else if loyalty < Self::CHAPTER_THRESHOLDS[2] {
            3
        } else {
            4
        }
    }
}

/// Command sent from client to server for a Named Companion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CompanionCommandKind {
    /// Recruit companion into active travel slot.
    Recruit = 1,
    /// Order active companion to follow the player.
    Follow = 2,
    /// Order active companion to hold position at `pos`.
    Hold = 3,
    /// Dismiss companion back to camp/Wardfire.
    Dismiss = 4,
    /// Revive a downed companion in battle.
    Revive = 5,
    /// Present a liked gift (+loyalty, once per game day).
    GiveGift = 6,
}

impl CompanionCommandKind {
    /// Decodes a wire discriminant into a [`CompanionCommandKind`].
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Recruit),
            2 => Ok(Self::Follow),
            3 => Ok(Self::Hold),
            4 => Ok(Self::Dismiss),
            5 => Ok(Self::Revive),
            6 => Ok(Self::GiveGift),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// Current operational stance / lifecycle state of a Named Companion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CompanionOrderMode {
    /// Player has not met this companion yet.
    Unmet = 0,
    /// Met and waiting by a Wardfire/camp.
    CampWaiting = 1,
    /// Actively travelling and fighting alongside the player.
    Following = 2,
    /// Holding ground at a specified block coordinate.
    Holding = 3,
    /// Incapacitated in combat; awaiting player revive.
    Downed = 4,
    /// Parted ways (dismissed or left due to low loyalty).
    Dismissed = 5,
}

impl CompanionOrderMode {
    /// Decodes a wire discriminant into a [`CompanionOrderMode`].
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::Unmet),
            1 => Ok(Self::CampWaiting),
            2 => Ok(Self::Following),
            3 => Ok(Self::Holding),
            4 => Ok(Self::Downed),
            5 => Ok(Self::Dismissed),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Parses a persisted string tag into a [`CompanionOrderMode`].
    #[must_use]
    pub fn from_id_str(id: &str) -> Option<Self> {
        match id {
            "unmet" => Some(Self::Unmet),
            "camp_waiting" => Some(Self::CampWaiting),
            "following" => Some(Self::Following),
            "holding" => Some(Self::Holding),
            "downed" => Some(Self::Downed),
            "dismissed" => Some(Self::Dismissed),
            _ => None,
        }
    }

    /// Stable string tag persisted in SQLite.
    #[must_use]
    pub const fn id_str(self) -> &'static str {
        match self {
            Self::Unmet => "unmet",
            Self::CampWaiting => "camp_waiting",
            Self::Following => "following",
            Self::Holding => "holding",
            Self::Downed => "downed",
            Self::Dismissed => "dismissed",
        }
    }
}

/// Wire summary of one Named Companion for HUD and journal panels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompanionSummary {
    /// Companion identity.
    pub kind: CompanionKind,
    /// Current lifecycle/order mode.
    pub order: CompanionOrderMode,
    /// Loyalty rating (`-50..=100`).
    pub loyalty: i16,
    /// Whether this companion has sworn a lifelong oath.
    pub sworn: bool,
    /// Current HP.
    pub hp: f32,
    /// Maximum HP.
    pub max_hp: f32,
    /// Completed loyalty chapters (`0..=3`).
    pub chapters_done: u8,
    /// Optional holding/camp world position.
    pub wait_pos: Option<[i32; 3]>,
}

// ── Co-Op Party Roster & Shared Buffs ────────────────────────────────────────────────────────────

/// Client-initiated Co-Op Party action (`Parties.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PartyActionKind {
    /// Invite `target_uuid` into the sender's party (auto-creating one if solo).
    Invite = 1,
    /// Accept a pending invitation from `target_uuid`.
    Accept = 2,
    /// Leave the current party.
    Leave = 3,
    /// Leader kicks `target_uuid` from the party.
    Kick = 4,
    /// Request a fresh roster sync snapshot.
    RequestRoster = 5,
}

impl PartyActionKind {
    /// Decodes a wire discriminant into a [`PartyActionKind`].
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Invite),
            2 => Ok(Self::Accept),
            3 => Ok(Self::Leave),
            4 => Ok(Self::Kick),
            5 => Ok(Self::RequestRoster),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// Wire summary of one player inside a Co-Op Party.
#[derive(Clone, Debug, PartialEq)]
pub struct PartyMemberSummary {
    /// Player UUID string.
    pub uuid: String,
    /// Display username.
    pub name: String,
    /// Whether this member is the current party leader.
    pub leader: bool,
    /// Whether this member is currently online.
    pub online: bool,
    /// Current HP.
    pub hp: f32,
    /// Maximum HP.
    pub max_hp: f32,
    /// Whether the member is downed/dead.
    pub downed: bool,
    /// Horizontal distance in blocks from the observing player.
    pub distance_blocks: f32,
}

/// Wire summary of a Co-Op Party roster and active shared buffs.
#[derive(Clone, Debug, PartialEq)]
pub struct PartyRosterSummary {
    /// Persistent party ID in `parties`.
    pub party_id: i64,
    /// Current leader UUID.
    pub leader_uuid: String,
    /// Bitmask of active `PARTY_BUFF_*` flags.
    pub shared_buffs: u16,
    /// Up to 4 party members.
    pub members: Vec<PartyMemberSummary>,
}

// ── Hollow Crown Main Story Arc ──────────────────────────────────────────────────────────────────

/// The six Courtiers of the Hollow King guarding Shards II–VII (`Courtier.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum CourtierKind {
    /// Shard II (index 1) — Spider Den vault, rank 0+.
    Broodmother = 1,
    /// Shard III (index 2) — Barrow vault, rank 1+ (triggers Maren's halfway appearance).
    BarrowLord = 2,
    /// Shard IV (index 3) — Sunken Shrine vault, rank 2+.
    DrownedHerald = 3,
    /// Shard V (index 4) — Witch's Hollow vault, rank 3+.
    HollowCrone = 4,
    /// Shard VI (index 5) — Rime Vault, rank 4+.
    FrostRegent = 5,
    /// Shard VII (index 6) — Ashen Pit vault, rank 5+.
    AshWarden = 6,
}

impl CourtierKind {
    /// All six Courtiers in canonical Hollow Crown story order.
    pub const ALL: [Self; 6] = [
        Self::Broodmother,
        Self::BarrowLord,
        Self::DrownedHerald,
        Self::HollowCrone,
        Self::FrostRegent,
        Self::AshWarden,
    ];

    /// Decodes a wire discriminant into a [`CourtierKind`].
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Broodmother),
            2 => Ok(Self::BarrowLord),
            3 => Ok(Self::DrownedHerald),
            4 => Ok(Self::HollowCrone),
            5 => Ok(Self::FrostRegent),
            6 => Ok(Self::AshWarden),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Returns the Courtier guarding the `shard_index` (`1..=6`) vault.
    #[must_use]
    pub const fn for_shard_index(shard_index: u8) -> Option<Self> {
        match shard_index {
            1 => Some(Self::Broodmother),
            2 => Some(Self::BarrowLord),
            3 => Some(Self::DrownedHerald),
            4 => Some(Self::HollowCrone),
            5 => Some(Self::FrostRegent),
            6 => Some(Self::AshWarden),
            _ => None,
        }
    }

    /// Zero-based shard index held by this Courtier (`1..=6`; shard `0` is Wren's).
    #[must_use]
    pub const fn shard_index(self) -> u8 {
        self as u8
    }

    /// Stable identifier matching `Courtier.kt::id`.
    #[must_use]
    pub const fn id_str(self) -> &'static str {
        match self {
            Self::Broodmother => "broodmother",
            Self::BarrowLord => "barrow_lord",
            Self::DrownedHerald => "drowned_herald",
            Self::HollowCrone => "hollow_crone",
            Self::FrostRegent => "frost_regent",
            Self::AshWarden => "ash_warden",
        }
    }

    /// Display title matching `en_us.json`.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Broodmother => "The Broodmother",
            Self::BarrowLord => "The Barrow Lord",
            Self::DrownedHerald => "The Drowned Herald",
            Self::HollowCrone => "The Hollow Crone",
            Self::FrostRegent => "The Frost Regent",
            Self::AshWarden => "The Ash Warden",
        }
    }

    /// Vault display title matching `en_us.json`.
    #[must_use]
    pub const fn vault_title(self) -> &'static str {
        match self {
            Self::Broodmother => "Broodmother's Nest",
            Self::BarrowLord => "Barrow Lord's Tomb",
            Self::DrownedHerald => "Shrine of the Drowned Herald",
            Self::HollowCrone => "Crone's Hollow",
            Self::FrostRegent => "Vault of the Frost Regent",
            Self::AshWarden => "Ash Warden's Pit",
        }
    }

    /// Minimum Guild Adventurer Rank required before Wren's compass settles on this vault.
    #[must_use]
    pub const fn min_rank(self) -> u8 {
        (self as u8) - 1
    }

    /// Lair difficulty rank for this Courtier's vault.
    #[must_use]
    pub const fn vault_rank(self) -> u8 {
        self as u8
    }

    /// Architectural [`LairThemeKind`] of this Courtier's vault.
    #[must_use]
    pub const fn lair_theme(self) -> LairThemeKind {
        match self {
            Self::Broodmother => LairThemeKind::SpiderDen,
            Self::BarrowLord => LairThemeKind::Barrow,
            Self::DrownedHerald => LairThemeKind::SunkenShrine,
            Self::HollowCrone => LairThemeKind::WitchHollow,
            Self::FrostRegent => LairThemeKind::RimeVault,
            Self::AshWarden => LairThemeKind::AshenPit,
        }
    }
}

/// Ordered chapter state of the **Hollow Crown** main story arc (`MainQuest.kt`, `HollowThrone.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum HollowCrownChapter {
    /// Main story has not begun yet (seek Wren Ashdown).
    NotStarted = 0,
    /// Chapter I: Wren hands over Shard I and her Shard Compass.
    WrenAndFirstShard = 1,
    /// Chapter II: Claim Shard II from the Broodmother's Nest.
    BroodmotherNest = 2,
    /// Chapter III: Claim Shard III from the Barrow Lord's Tomb (Maren appears).
    BarrowLordTomb = 3,
    /// Chapter IV: Claim Shard IV from the Shrine of the Drowned Herald.
    DrownedHeraldShrine = 4,
    /// Chapter V: Claim Shard V from the Crone's Hollow.
    HollowCroneHollow = 5,
    /// Chapter VI: Claim Shard VI from the Vault of the Frost Regent.
    FrostRegentVault = 6,
    /// Chapter VII: Claim Shard VII from the Ash Warden's Pit.
    AshWardenPit = 7,
    /// Chapter VIII: Bring all seven shards to the Hollow Throne and face the Hollow King.
    HollowThroneFinale = 8,
    /// Epilogue: The Hollow King is slain and the Hollow Crown is broken.
    CrownBroken = 9,
}

impl HollowCrownChapter {
    /// Decodes a wire discriminant into a [`HollowCrownChapter`].
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::NotStarted),
            1 => Ok(Self::WrenAndFirstShard),
            2 => Ok(Self::BroodmotherNest),
            3 => Ok(Self::BarrowLordTomb),
            4 => Ok(Self::DrownedHeraldShrine),
            5 => Ok(Self::HollowCroneHollow),
            6 => Ok(Self::FrostRegentVault),
            7 => Ok(Self::AshWardenPit),
            8 => Ok(Self::HollowThroneFinale),
            9 => Ok(Self::CrownBroken),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Maps `(shards_found, hollow_king_slain)` to the authoritative [`HollowCrownChapter`].
    #[must_use]
    pub const fn from_progress(shards_found: u8, hollow_king_slain: bool) -> Self {
        if hollow_king_slain {
            return Self::CrownBroken;
        }
        match shards_found {
            0 => Self::NotStarted,
            1 => Self::BroodmotherNest,
            2 => Self::BarrowLordTomb,
            3 => Self::DrownedHeraldShrine,
            4 => Self::HollowCroneHollow,
            5 => Self::FrostRegentVault,
            6 => Self::AshWardenPit,
            _ => Self::HollowThroneFinale,
        }
    }

    /// Chapter title displayed on calligraphic banners and the story codex.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::NotStarted => "Whispers of a Broken Crown",
            Self::WrenAndFirstShard => "Chapter I — The First Shard",
            Self::BroodmotherNest => "Chapter II — Broodmother's Nest",
            Self::BarrowLordTomb => "Chapter III — The Barrow Lord",
            Self::DrownedHeraldShrine => "Chapter IV — The Drowned Herald",
            Self::HollowCroneHollow => "Chapter V — The Hollow Crone",
            Self::FrostRegentVault => "Chapter VI — The Frost Regent",
            Self::AshWardenPit => "Chapter VII — The Ash Warden",
            Self::HollowThroneFinale => "Chapter VIII — The Hollow Throne",
            Self::CrownBroken => "The Hollow Crown Broken",
        }
    }

    /// Active quest objective text displayed in the HUD tracker and codex.
    #[must_use]
    pub const fn objective(self) -> &'static str {
        match self {
            Self::NotStarted => "Aid Wren Ashdown to uncover the first Shard of the Hollow Crown.",
            Self::WrenAndFirstShard => "Take Wren's Shard Compass and set out for the first Courtier vault.",
            Self::BroodmotherNest => "Follow the Shard Compass to the Broodmother's Nest (Shard II of VII).",
            Self::BarrowLordTomb => "Descend into the Barrow Lord's Tomb to claim Shard III of VII.",
            Self::DrownedHeraldShrine => "Breach the Shrine of the Drowned Herald for Shard IV of VII.",
            Self::HollowCroneHollow => "Confront the Hollow Crone in her grotto for Shard V of VII.",
            Self::FrostRegentVault => "Venture into the Vault of the Frost Regent for Shard VI of VII.",
            Self::AshWardenPit => "Descend into the Ash Warden's Pit for Shard VII of VII.",
            Self::HollowThroneFinale => "Place all seven Shards upon the Shattering Stone and defeat the Hollow King.",
            Self::CrownBroken => "The Hollow King has fallen; the Chronicle enters a new age.",
        }
    }
}

/// One world-scoped key/value story flag persisted in `story_flags`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoryFlagEntry {
    /// Namespaced flag key (e.g. `"hollow_crown.maren_appeared"`).
    pub key: String,
    /// String value (e.g. `"true"`, `"slain"`, or numeric counter).
    pub value: String,
}

/// Complete world-scoped Hollow Crown story progress snapshot synchronized over `guildmark:story`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HollowCrownProgress {
    /// Current main story chapter.
    pub chapter: HollowCrownChapter,
    /// Shards of the Hollow Crown recovered (`0..=7`).
    pub shards_found: u8,
    /// Active Courtier vault Lair ID, if targeted.
    pub active_vault_lair_id: Option<i64>,
    /// World coordinate pointed to by Wren's Shard Compass.
    pub compass_target: Option<[i32; 3]>,
    /// Whether all 7 shards are held and the Hollow Throne is unlocked.
    pub throne_unlocked: bool,
    /// Whether the Hollow King has been vanquished in this Chronicle.
    pub hollow_king_slain: bool,
    /// World-scoped story flags shared across Solo and Co-Op players.
    pub world_flags: Vec<StoryFlagEntry>,
}

// ── Client -> Server Wire Messages (`guildmark:story`) ───────────────────────────────────────────

/// Client -> Server messages carried on [`crate::CHANNEL_STORY`] (`"guildmark:story"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoryC2S {
    /// Request the deterministic 64×64 chunk Capital layout summary for `capital_id`.
    RequestCapitalSync {
        /// Deterministic Capital ID.
        capital_id: i64,
    },
    /// Notify server that the player entered a Lair room.
    EnterLairRoom {
        /// Active Lair ID.
        lair_id: i64,
        /// Zero-based room index entered.
        room_index: u8,
    },
    /// Attempt to step through a Lair's boss-room mist gate.
    CrossLairMistGate {
        /// Active Lair ID.
        lair_id: i64,
    },
    /// Claim an independent instanced per-player boss loot drop.
    ClaimBossLoot {
        /// Drop ID owned exclusively by the requesting player.
        drop_id: i64,
    },
    /// Issue a recruit/follow/hold/dismiss/revive/gift command to a Named Companion.
    CompanionCommand {
        /// Target companion.
        kind: CompanionKind,
        /// Requested order.
        command: CompanionCommandKind,
        /// Optional hold/camp position.
        pos: Option<[i32; 3]>,
    },
    /// Execute a Co-Op Party invite/accept/leave/kick/roster request.
    PartyAction {
        /// Requested party action.
        action: PartyActionKind,
        /// Optional target player UUID string (required for Invite/Accept/Kick).
        target_uuid: Option<String>,
    },
    /// Join or advance standing with a Capital Faction.
    FactionAction {
        /// Target faction.
        faction: FactionKind,
        /// `true` to pledge/advance chapter; `false` to request a standing refresh.
        advance_chapter: bool,
    },
    /// Place the seven shards on the Shattering Stone at the Hollow Throne.
    InteractHollowThrone,
    /// Request a full Slice D4 synchronization snapshot on login or reconnect.
    RequestFullStorySync,
}

impl StoryC2S {
    /// Serializes this client message into a versioned Guildmark wire frame.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::RequestCapitalSync { capital_id } => {
                let mut w = Writer::with_header(9);
                w.u8(1);
                w.i64(*capital_id);
                w.into_vec()
            }
            Self::EnterLairRoom {
                lair_id,
                room_index,
            } => {
                let mut w = Writer::with_header(10);
                w.u8(2);
                w.i64(*lair_id);
                w.u8(*room_index);
                w.into_vec()
            }
            Self::CrossLairMistGate { lair_id } => {
                let mut w = Writer::with_header(9);
                w.u8(3);
                w.i64(*lair_id);
                w.into_vec()
            }
            Self::ClaimBossLoot { drop_id } => {
                let mut w = Writer::with_header(9);
                w.u8(4);
                w.i64(*drop_id);
                w.into_vec()
            }
            Self::CompanionCommand { kind, command, pos } => {
                let mut w = Writer::with_header(16);
                w.u8(5);
                w.u8(*kind as u8);
                w.u8(*command as u8);
                write_opt_pos(&mut w, *pos);
                w.into_vec()
            }
            Self::PartyAction {
                action,
                target_uuid,
            } => {
                let mut w = Writer::with_header(48);
                w.u8(6);
                w.u8(*action as u8);
                w.opt_str(target_uuid.as_deref());
                w.into_vec()
            }
            Self::FactionAction {
                faction,
                advance_chapter,
            } => {
                let mut w = Writer::with_header(4);
                w.u8(7);
                w.u8(*faction as u8);
                w.bool(*advance_chapter);
                w.into_vec()
            }
            Self::InteractHollowThrone => {
                let mut w = Writer::with_header(1);
                w.u8(8);
                w.into_vec()
            }
            Self::RequestFullStorySync => {
                let mut w = Writer::with_header(1);
                w.u8(9);
                w.into_vec()
            }
        }
    }

    /// Decodes a versioned Guildmark wire frame into a [`StoryC2S`].
    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        match r.u8()? {
            1 => Ok(Self::RequestCapitalSync {
                capital_id: r.i64()?,
            }),
            2 => Ok(Self::EnterLairRoom {
                lair_id: r.i64()?,
                room_index: r.u8()?,
            }),
            3 => Ok(Self::CrossLairMistGate { lair_id: r.i64()? }),
            4 => Ok(Self::ClaimBossLoot { drop_id: r.i64()? }),
            5 => Ok(Self::CompanionCommand {
                kind: CompanionKind::from_u8(r.u8()?)?,
                command: CompanionCommandKind::from_u8(r.u8()?)?,
                pos: read_opt_pos(&mut r)?,
            }),
            6 => Ok(Self::PartyAction {
                action: PartyActionKind::from_u8(r.u8()?)?,
                target_uuid: r.opt_str()?,
            }),
            7 => Ok(Self::FactionAction {
                faction: FactionKind::from_u8(r.u8()?)?,
                advance_chapter: r.bool()?,
            }),
            8 => Ok(Self::InteractHollowThrone),
            9 => Ok(Self::RequestFullStorySync),
            t => Err(WireError::InvalidTag(t)),
        }
    }
}

// ── Server -> Client Wire Messages (`guildmark:story`) ───────────────────────────────────────────

/// Server -> Client authoritative Slice D4 messages carried on [`crate::CHANNEL_STORY`].
#[derive(Clone, Debug, PartialEq)]
pub enum StoryS2C {
    /// Authoritative Walled Capital layout, gatehouses, and discovered districts.
    CapitalLayoutSync {
        /// Capital layout summary aligned with `guildmark-world`.
        layout: CapitalLayoutSummary,
    },
    /// Lair / Dungeon room progression and mist-gate state update.
    LairProgressSync {
        /// Current Lair state and rooms.
        progress: LairProgressSummary,
        /// Optional verified `sounds.json` key (e.g. `dungeon.stir`, `dungeon.mist_pass`).
        sfx_cue: Option<String>,
    },
    /// Live Field Boss / Dragon / Hollow King Boss Bar update (HP, posture, phase, telegraph, Co-Op scale).
    BossEncounterSync {
        /// Authoritative boss bar state.
        boss: BossBarState,
        /// Optional verified `sounds.json` boss music track key.
        music_key: Option<String>,
        /// Optional verified `sounds.json` SFX key (intro, phase transition, stance break).
        sfx_cue: Option<String>,
    },
    /// Victory banner and stinger broadcast when a Boss falls.
    BossVanquished {
        /// Defeated encounter ID.
        encounter_id: i64,
        /// Boss archetype.
        boss_kind: BossKind,
        /// Boss display name.
        boss_name: String,
        /// Primary victory banner heading (e.g. `"FOE VANQUISHED"`).
        banner_title: String,
        /// Subtitle naming the slain foe or story beat.
        banner_subtitle: String,
        /// Verified `sounds.json` stinger key (`ui.foe_vanquished`).
        sfx_cue: String,
    },
    /// Independent instanced per-player boss loot notification.
    BossLootDropped {
        /// Private drop rolled specifically for the receiving player.
        drop: BossInstancedLootDrop,
    },
    /// Confirmation that the player claimed an instanced boss loot drop.
    BossLootClaimed {
        /// Claimed drop ID.
        drop_id: i64,
        /// Guild Marks deposited into the player's purse.
        guild_marks: i64,
        /// Guild XP granted.
        xp: u32,
        /// Total item stacks transferred to inventory.
        items_granted: u16,
    },
    /// Outlaw camp, ambush, raid, or captain bounty update.
    OutlawEventSync {
        /// Event state summary.
        event: OutlawEventSummary,
    },
    /// Complete Capital Faction standing table for the player.
    FactionStandingsSync {
        /// All faction standings (Starwatch, Hearthsworn, Quiet Hand).
        standings: Vec<FactionStandingSummary>,
        /// Optional verified `sounds.json` rank-up or expulsion audio cue.
        sfx_cue: Option<String>,
    },
    /// Named Companion roster, active order mode, loyalty, and optional bark line.
    CompanionRosterSync {
        /// Currently active companion, if any.
        active: Option<CompanionKind>,
        /// All known companions and their states.
        roster: Vec<CompanionSummary>,
        /// Optional localized companion dialogue bark.
        bark_line: Option<String>,
        /// Optional verified `sounds.json` companion audio cue.
        sfx_cue: Option<String>,
    },
    /// Co-Op Party roster and active shared buffs (`None` when solo / disbanded).
    PartyRosterSync {
        /// Current party roster, or `None` if not in a party.
        roster: Option<PartyRosterSummary>,
    },
    /// World-scoped Hollow Crown main story chapter, shards, compass target, flags, and banner.
    HollowCrownSync {
        /// Authoritative Hollow Crown progress snapshot.
        progress: HollowCrownProgress,
        /// Optional calligraphic chapter banner title (present on chapter advancement).
        chapter_banner_title: Option<String>,
        /// Optional calligraphic chapter banner subtitle.
        chapter_banner_subtitle: Option<String>,
        /// Optional verified `sounds.json` cue (`ui.discover`, `ui.seal`, `ui.foe_vanquished`).
        sfx_cue: Option<String>,
    },
}

impl StoryS2C {
    /// Serializes this server message into a versioned Guildmark wire frame.
    #[allow(clippy::too_many_lines)]
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::CapitalLayoutSync { layout } => {
                let mut w = Writer::with_header(128 + layout.districts.len() * 32);
                w.u8(1);
                encode_capital_layout(&mut w, layout);
                w.into_vec()
            }
            Self::LairProgressSync { progress, sfx_cue } => {
                let mut w = Writer::with_header(96 + progress.rooms.len() * 20);
                w.u8(2);
                encode_lair_progress(&mut w, progress);
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
            Self::BossEncounterSync {
                boss,
                music_key,
                sfx_cue,
            } => {
                let mut w = Writer::with_header(128);
                w.u8(3);
                encode_boss_bar(&mut w, boss);
                w.opt_str(music_key.as_deref());
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
            Self::BossVanquished {
                encounter_id,
                boss_kind,
                boss_name,
                banner_title,
                banner_subtitle,
                sfx_cue,
            } => {
                let mut w = Writer::with_header(
                    32 + boss_name.len()
                        + banner_title.len()
                        + banner_subtitle.len()
                        + sfx_cue.len(),
                );
                w.u8(4);
                w.i64(*encounter_id);
                w.u8(*boss_kind as u8);
                w.str(boss_name);
                w.str(banner_title);
                w.str(banner_subtitle);
                w.str(sfx_cue);
                w.into_vec()
            }
            Self::BossLootDropped { drop } => {
                let mut w = Writer::with_header(96 + drop.items.len() * 40);
                w.u8(5);
                encode_boss_loot_drop(&mut w, drop);
                w.into_vec()
            }
            Self::BossLootClaimed {
                drop_id,
                guild_marks,
                xp,
                items_granted,
            } => {
                let mut w = Writer::with_header(24);
                w.u8(6);
                w.i64(*drop_id);
                w.i64(*guild_marks);
                w.u32(*xp);
                w.u16(*items_granted);
                w.into_vec()
            }
            Self::OutlawEventSync { event } => {
                let mut w = Writer::with_header(48 + event.captain_name.len());
                w.u8(7);
                w.i64(event.event_id);
                w.u8(event.kind as u8);
                w.str(&event.captain_name);
                w.i32(event.x);
                w.i32(event.y);
                w.i32(event.z);
                w.u16(event.remaining_outlaws);
                w.i64(event.bounty_marks);
                w.bool(event.resolved);
                w.into_vec()
            }
            Self::FactionStandingsSync { standings, sfx_cue } => {
                let count = standings.len().min(FactionKind::ALL.len());
                let mut w = Writer::with_header(64 + count * 64);
                w.u8(8);
                w.u8(count as u8);
                for st in &standings[..count] {
                    encode_faction_standing(&mut w, st);
                }
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
            Self::CompanionRosterSync {
                active,
                roster,
                bark_line,
                sfx_cue,
            } => {
                let count = roster.len().min(MAX_COMPANION_ROSTER);
                let mut w = Writer::with_header(64 + count * 32);
                w.u8(9);
                match active {
                    Some(k) => {
                        w.bool(true);
                        w.u8(*k as u8);
                    }
                    None => w.bool(false),
                }
                w.u8(count as u8);
                for comp in &roster[..count] {
                    encode_companion_summary(&mut w, comp);
                }
                w.opt_str(bark_line.as_deref());
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
            Self::PartyRosterSync { roster } => {
                let mut w = Writer::with_header(128);
                w.u8(10);
                match roster {
                    Some(r) => {
                        w.bool(true);
                        encode_party_roster(&mut w, r);
                    }
                    None => w.bool(false),
                }
                w.into_vec()
            }
            Self::HollowCrownSync {
                progress,
                chapter_banner_title,
                chapter_banner_subtitle,
                sfx_cue,
            } => {
                let mut w = Writer::with_header(128 + progress.world_flags.len() * 32);
                w.u8(11);
                encode_hollow_crown_progress(&mut w, progress);
                w.opt_str(chapter_banner_title.as_deref());
                w.opt_str(chapter_banner_subtitle.as_deref());
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
        }
    }

    /// Decodes a versioned Guildmark wire frame into a [`StoryS2C`].
    #[allow(clippy::too_many_lines)]
    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        match r.u8()? {
            1 => Ok(Self::CapitalLayoutSync {
                layout: decode_capital_layout(&mut r)?,
            }),
            2 => Ok(Self::LairProgressSync {
                progress: decode_lair_progress(&mut r)?,
                sfx_cue: r.opt_str()?,
            }),
            3 => Ok(Self::BossEncounterSync {
                boss: decode_boss_bar(&mut r)?,
                music_key: r.opt_str()?,
                sfx_cue: r.opt_str()?,
            }),
            4 => Ok(Self::BossVanquished {
                encounter_id: r.i64()?,
                boss_kind: BossKind::from_u8(r.u8()?)?,
                boss_name: r.str()?,
                banner_title: r.str()?,
                banner_subtitle: r.str()?,
                sfx_cue: r.str()?,
            }),
            5 => Ok(Self::BossLootDropped {
                drop: decode_boss_loot_drop(&mut r)?,
            }),
            6 => Ok(Self::BossLootClaimed {
                drop_id: r.i64()?,
                guild_marks: r.i64()?,
                xp: r.u32()?,
                items_granted: r.u16()?,
            }),
            7 => Ok(Self::OutlawEventSync {
                event: OutlawEventSummary {
                    event_id: r.i64()?,
                    kind: OutlawEventKind::from_u8(r.u8()?)?,
                    captain_name: r.str()?,
                    x: r.i32()?,
                    y: r.i32()?,
                    z: r.i32()?,
                    remaining_outlaws: r.u16()?,
                    bounty_marks: r.i64()?,
                    resolved: r.bool()?,
                },
            }),
            8 => {
                let count = usize::from(r.u8()?);
                if count > FactionKind::ALL.len() {
                    return Err(WireError::LimitExceeded("faction_standings"));
                }
                let mut standings = Vec::with_capacity(count);
                for _ in 0..count {
                    standings.push(decode_faction_standing(&mut r)?);
                }
                Ok(Self::FactionStandingsSync {
                    standings,
                    sfx_cue: r.opt_str()?,
                })
            }
            9 => {
                let active = if r.bool()? {
                    Some(CompanionKind::from_u8(r.u8()?)?)
                } else {
                    None
                };
                let count = usize::from(r.u8()?);
                if count > MAX_COMPANION_ROSTER {
                    return Err(WireError::LimitExceeded("companion_roster"));
                }
                let mut roster = Vec::with_capacity(count);
                for _ in 0..count {
                    roster.push(decode_companion_summary(&mut r)?);
                }
                Ok(Self::CompanionRosterSync {
                    active,
                    roster,
                    bark_line: r.opt_str()?,
                    sfx_cue: r.opt_str()?,
                })
            }
            10 => {
                let roster = if r.bool()? {
                    Some(decode_party_roster(&mut r)?)
                } else {
                    None
                };
                Ok(Self::PartyRosterSync { roster })
            }
            11 => Ok(Self::HollowCrownSync {
                progress: decode_hollow_crown_progress(&mut r)?,
                chapter_banner_title: r.opt_str()?,
                chapter_banner_subtitle: r.opt_str()?,
                sfx_cue: r.opt_str()?,
            }),
            t => Err(WireError::InvalidTag(t)),
        }
    }
}

// ── Binary Codec Helpers ─────────────────────────────────────────────────────────────────────────

fn write_opt_pos(w: &mut Writer, pos: Option<[i32; 3]>) {
    match pos {
        Some([x, y, z]) => {
            w.bool(true);
            w.i32(x);
            w.i32(y);
            w.i32(z);
        }
        None => w.bool(false),
    }
}

fn read_opt_pos(r: &mut Reader<'_>) -> Result<Option<[i32; 3]>, WireError> {
    if r.bool()? {
        Ok(Some([r.i32()?, r.i32()?, r.i32()?]))
    } else {
        Ok(None)
    }
}

fn encode_capital_layout(w: &mut Writer, layout: &CapitalLayoutSummary) {
    w.i64(layout.capital_id);
    w.str(&layout.name);
    w.i32(layout.center_x);
    w.i32(layout.base_y);
    w.i32(layout.keep_y);
    w.i32(layout.center_z);
    w.u16(layout.chunk_span);
    w.u16(layout.wall_radius);
    w.bool(layout.has_harbour);
    let g_count = layout.gatehouses.len().min(MAX_CAPITAL_GATES);
    w.u8(g_count as u8);
    for g in &layout.gatehouses[..g_count] {
        w.u8(g.side as u8);
        w.i32(g.x);
        w.i32(g.y);
        w.i32(g.z);
        w.bool(g.open);
        w.bool(g.harbour_gate);
        w.u8(g.guard_count);
    }
    let d_count = layout.districts.len().min(MAX_CAPITAL_DISTRICTS);
    w.u8(d_count as u8);
    for d in &layout.districts[..d_count] {
        w.u8(d.kind as u8);
        w.str(&d.name);
        w.i32(d.center_x);
        w.i32(d.center_y);
        w.i32(d.center_z);
        w.u16(d.radius);
        w.bool(d.discovered);
    }
}

fn decode_capital_layout(r: &mut Reader<'_>) -> Result<CapitalLayoutSummary, WireError> {
    let capital_id = r.i64()?;
    let name = r.str()?;
    let center_x = r.i32()?;
    let base_y = r.i32()?;
    let keep_y = r.i32()?;
    let center_z = r.i32()?;
    let chunk_span = r.u16()?;
    let wall_radius = r.u16()?;
    let has_harbour = r.bool()?;
    let g_count = usize::from(r.u8()?);
    if g_count > MAX_CAPITAL_GATES {
        return Err(WireError::LimitExceeded("capital_gatehouses"));
    }
    let mut gatehouses = Vec::with_capacity(g_count);
    for _ in 0..g_count {
        gatehouses.push(CapitalGatehouse {
            side: CapitalGateSide::from_u8(r.u8()?)?,
            x: r.i32()?,
            y: r.i32()?,
            z: r.i32()?,
            open: r.bool()?,
            harbour_gate: r.bool()?,
            guard_count: r.u8()?,
        });
    }
    let d_count = usize::from(r.u8()?);
    if d_count > MAX_CAPITAL_DISTRICTS {
        return Err(WireError::LimitExceeded("capital_districts"));
    }
    let mut districts = Vec::with_capacity(d_count);
    for _ in 0..d_count {
        districts.push(CapitalDistrictSummary {
            kind: CapitalDistrictKind::from_u8(r.u8()?)?,
            name: r.str()?,
            center_x: r.i32()?,
            center_y: r.i32()?,
            center_z: r.i32()?,
            radius: r.u16()?,
            discovered: r.bool()?,
        });
    }
    Ok(CapitalLayoutSummary {
        capital_id,
        name,
        center_x,
        base_y,
        keep_y,
        center_z,
        chunk_span,
        wall_radius,
        has_harbour,
        gatehouses,
        districts,
    })
}

fn encode_lair_progress(w: &mut Writer, p: &LairProgressSummary) {
    w.i64(p.lair_id);
    w.u8(p.theme as u8);
    w.str(&p.name);
    w.u8(p.rank);
    w.bool(p.major);
    match p.vault_shard {
        Some(s) => {
            w.bool(true);
            w.u8(s);
        }
        None => w.bool(false),
    }
    w.bool(p.boss_mist_open);
    w.bool(p.cleared);
    let r_count = p.rooms.len().min(MAX_LAIR_ROOMS);
    w.u8(r_count as u8);
    for rm in &p.rooms[..r_count] {
        w.u8(rm.room_index);
        w.u8(rm.kind as u8);
        w.u8(rm.status as u8);
        w.i32(rm.center_x);
        w.i32(rm.floor_y);
        w.i32(rm.center_z);
        w.u16(rm.remaining_foes);
    }
}

fn decode_lair_progress(r: &mut Reader<'_>) -> Result<LairProgressSummary, WireError> {
    let lair_id = r.i64()?;
    let theme = LairThemeKind::from_u8(r.u8()?)?;
    let name = r.str()?;
    let rank = r.u8()?;
    let major = r.bool()?;
    let vault_shard = if r.bool()? { Some(r.u8()?) } else { None };
    let boss_mist_open = r.bool()?;
    let cleared = r.bool()?;
    let r_count = usize::from(r.u8()?);
    if r_count > MAX_LAIR_ROOMS {
        return Err(WireError::LimitExceeded("lair_rooms"));
    }
    let mut rooms = Vec::with_capacity(r_count);
    for _ in 0..r_count {
        rooms.push(LairRoomSummary {
            room_index: r.u8()?,
            kind: LairRoomKind::from_u8(r.u8()?)?,
            status: LairRoomStatus::from_u8(r.u8()?)?,
            center_x: r.i32()?,
            floor_y: r.i32()?,
            center_z: r.i32()?,
            remaining_foes: r.u16()?,
        });
    }
    Ok(LairProgressSummary {
        lair_id,
        theme,
        name,
        rank,
        major,
        vault_shard,
        boss_mist_open,
        cleared,
        rooms,
    })
}

fn encode_boss_bar(w: &mut Writer, b: &BossBarState) {
    w.i64(b.encounter_id);
    w.i32(b.entity_id);
    w.u8(b.kind as u8);
    w.str(&b.name);
    w.u8(b.phase);
    w.u8(b.max_phases);
    w.f32(b.hp);
    w.f32(b.max_hp);
    w.f32(b.posture);
    w.f32(b.max_posture);
    w.bool(b.staggered);
    w.u8(b.telegraph as u8);
    w.u16(b.telegraph_ticks);
    w.u8(b.coop_player_count);
    w.f32(b.hp_scale_mult);
    w.bool(b.active);
}

fn decode_boss_bar(r: &mut Reader<'_>) -> Result<BossBarState, WireError> {
    Ok(BossBarState {
        encounter_id: r.i64()?,
        entity_id: r.i32()?,
        kind: BossKind::from_u8(r.u8()?)?,
        name: r.str()?,
        phase: r.u8()?,
        max_phases: r.u8()?,
        hp: r.f32()?,
        max_hp: r.f32()?,
        posture: r.f32()?,
        max_posture: r.f32()?,
        staggered: r.bool()?,
        telegraph: BossTelegraphKind::from_u8(r.u8()?)?,
        telegraph_ticks: r.u16()?,
        coop_player_count: r.u8()?,
        hp_scale_mult: r.f32()?,
        active: r.bool()?,
    })
}

fn encode_boss_loot_drop(w: &mut Writer, drop: &BossInstancedLootDrop) {
    w.i64(drop.drop_id);
    w.i64(drop.encounter_id);
    w.u8(drop.boss_kind as u8);
    w.str(&drop.boss_name);
    w.str(&drop.recipient_uuid);
    w.i64(drop.guild_marks);
    w.u32(drop.xp);
    let count = drop.items.len().min(MAX_BOSS_LOOT_ITEMS);
    w.u8(count as u8);
    for item in &drop.items[..count] {
        w.str(&item.item_key);
        w.str(&item.display_name);
        w.u16(item.count);
        w.u8(item.rarity as u8);
    }
    w.bool(drop.claimed);
}

fn decode_boss_loot_drop(r: &mut Reader<'_>) -> Result<BossInstancedLootDrop, WireError> {
    let drop_id = r.i64()?;
    let encounter_id = r.i64()?;
    let boss_kind = BossKind::from_u8(r.u8()?)?;
    let boss_name = r.str()?;
    let recipient_uuid = r.str()?;
    let guild_marks = r.i64()?;
    let xp = r.u32()?;
    let count = usize::from(r.u8()?);
    if count > MAX_BOSS_LOOT_ITEMS {
        return Err(WireError::LimitExceeded("boss_loot_items"));
    }
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        items.push(BossLootItem {
            item_key: r.str()?,
            display_name: r.str()?,
            count: r.u16()?,
            rarity: BossLootRarity::from_u8(r.u8()?)?,
        });
    }
    let claimed = r.bool()?;
    Ok(BossInstancedLootDrop {
        drop_id,
        encounter_id,
        boss_kind,
        boss_name,
        recipient_uuid,
        guild_marks,
        xp,
        items,
        claimed,
    })
}

fn encode_faction_standing(w: &mut Writer, st: &FactionStandingSummary) {
    w.u8(st.faction as u8);
    w.u8(st.rank);
    w.i32(st.reputation);
    w.u8(st.chapters_done);
    w.bool(st.expelled);
    let p_count = st.active_perks.len().min(MAX_FACTION_PERKS);
    w.u8(p_count as u8);
    for perk in &st.active_perks[..p_count] {
        w.str(perk);
    }
}

fn decode_faction_standing(r: &mut Reader<'_>) -> Result<FactionStandingSummary, WireError> {
    let faction = FactionKind::from_u8(r.u8()?)?;
    let rank = r.u8()?;
    let reputation = r.i32()?;
    let chapters_done = r.u8()?;
    let expelled = r.bool()?;
    let p_count = usize::from(r.u8()?);
    if p_count > MAX_FACTION_PERKS {
        return Err(WireError::LimitExceeded("faction_perks"));
    }
    let mut active_perks = Vec::with_capacity(p_count);
    for _ in 0..p_count {
        active_perks.push(r.str()?);
    }
    Ok(FactionStandingSummary {
        faction,
        rank,
        reputation,
        chapters_done,
        expelled,
        active_perks,
    })
}

fn encode_companion_summary(w: &mut Writer, c: &CompanionSummary) {
    w.u8(c.kind as u8);
    w.u8(c.order as u8);
    w.u16(c.loyalty as u16);
    w.bool(c.sworn);
    w.f32(c.hp);
    w.f32(c.max_hp);
    w.u8(c.chapters_done);
    write_opt_pos(w, c.wait_pos);
}

fn decode_companion_summary(r: &mut Reader<'_>) -> Result<CompanionSummary, WireError> {
    Ok(CompanionSummary {
        kind: CompanionKind::from_u8(r.u8()?)?,
        order: CompanionOrderMode::from_u8(r.u8()?)?,
        loyalty: r.u16()? as i16,
        sworn: r.bool()?,
        hp: r.f32()?,
        max_hp: r.f32()?,
        chapters_done: r.u8()?,
        wait_pos: read_opt_pos(r)?,
    })
}

fn encode_party_roster(w: &mut Writer, roster: &PartyRosterSummary) {
    w.i64(roster.party_id);
    w.str(&roster.leader_uuid);
    w.u16(roster.shared_buffs);
    let count = roster.members.len().min(MAX_PARTY_MEMBERS);
    w.u8(count as u8);
    for m in &roster.members[..count] {
        w.str(&m.uuid);
        w.str(&m.name);
        w.bool(m.leader);
        w.bool(m.online);
        w.f32(m.hp);
        w.f32(m.max_hp);
        w.bool(m.downed);
        w.f32(m.distance_blocks);
    }
}

fn decode_party_roster(r: &mut Reader<'_>) -> Result<PartyRosterSummary, WireError> {
    let party_id = r.i64()?;
    let leader_uuid = r.str()?;
    let shared_buffs = r.u16()?;
    let count = usize::from(r.u8()?);
    if count > MAX_PARTY_MEMBERS {
        return Err(WireError::LimitExceeded("party_members"));
    }
    let mut members = Vec::with_capacity(count);
    for _ in 0..count {
        members.push(PartyMemberSummary {
            uuid: r.str()?,
            name: r.str()?,
            leader: r.bool()?,
            online: r.bool()?,
            hp: r.f32()?,
            max_hp: r.f32()?,
            downed: r.bool()?,
            distance_blocks: r.f32()?,
        });
    }
    Ok(PartyRosterSummary {
        party_id,
        leader_uuid,
        shared_buffs,
        members,
    })
}

fn encode_hollow_crown_progress(w: &mut Writer, p: &HollowCrownProgress) {
    w.u8(p.chapter as u8);
    w.u8(p.shards_found);
    match p.active_vault_lair_id {
        Some(id) => {
            w.bool(true);
            w.i64(id);
        }
        None => w.bool(false),
    }
    write_opt_pos(w, p.compass_target);
    w.bool(p.throne_unlocked);
    w.bool(p.hollow_king_slain);
    let f_count = p.world_flags.len().min(MAX_STORY_FLAGS);
    w.u16(f_count as u16);
    for fl in &p.world_flags[..f_count] {
        w.str(&fl.key);
        w.str(&fl.value);
    }
}

fn decode_hollow_crown_progress(r: &mut Reader<'_>) -> Result<HollowCrownProgress, WireError> {
    let chapter = HollowCrownChapter::from_u8(r.u8()?)?;
    let shards_found = r.u8()?;
    let active_vault_lair_id = if r.bool()? { Some(r.i64()?) } else { None };
    let compass_target = read_opt_pos(r)?;
    let throne_unlocked = r.bool()?;
    let hollow_king_slain = r.bool()?;
    let f_count = usize::from(r.u16()?);
    if f_count > MAX_STORY_FLAGS {
        return Err(WireError::LimitExceeded("story_flags"));
    }
    let mut world_flags = Vec::with_capacity(f_count);
    for _ in 0..f_count {
        world_flags.push(StoryFlagEntry {
            key: r.str()?,
            value: r.str()?,
        });
    }
    Ok(HollowCrownProgress {
        chapter,
        shards_found,
        active_vault_lair_id,
        compass_target,
        throne_unlocked,
        hollow_king_slain,
        world_flags,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn story_c2s_round_trips_all_variants() {
        let msgs = [
            StoryC2S::RequestCapitalSync { capital_id: 42 },
            StoryC2S::EnterLairRoom {
                lair_id: 7,
                room_index: 3,
            },
            StoryC2S::CrossLairMistGate { lair_id: 7 },
            StoryC2S::ClaimBossLoot { drop_id: 9001 },
            StoryC2S::CompanionCommand {
                kind: CompanionKind::Bram,
                command: CompanionCommandKind::Hold,
                pos: Some([120, 74, -44]),
            },
            StoryC2S::PartyAction {
                action: PartyActionKind::Invite,
                target_uuid: Some("player-2".to_owned()),
            },
            StoryC2S::FactionAction {
                faction: FactionKind::Hearthsworn,
                advance_chapter: true,
            },
            StoryC2S::InteractHollowThrone,
            StoryC2S::RequestFullStorySync,
        ];
        for msg in msgs {
            assert_eq!(StoryC2S::decode(&msg.encode()), Ok(msg));
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn story_s2c_round_trips_all_variants() {
        let msgs = [
            StoryS2C::CapitalLayoutSync {
                layout: CapitalLayoutSummary {
                    capital_id: 1,
                    name: "Highcrown".to_owned(),
                    center_x: 960,
                    base_y: 84,
                    keep_y: 92,
                    center_z: 880,
                    chunk_span: 64,
                    wall_radius: 161,
                    has_harbour: true,
                    gatehouses: vec![CapitalGatehouse {
                        side: CapitalGateSide::South,
                        x: 960,
                        y: 84,
                        z: 1041,
                        open: true,
                        harbour_gate: false,
                        guard_count: 4,
                    }],
                    districts: vec![CapitalDistrictSummary {
                        kind: CapitalDistrictKind::CitadelKeep,
                        name: "Citadel Keep".to_owned(),
                        center_x: 960,
                        center_y: 92,
                        center_z: 880,
                        radius: 36,
                        discovered: true,
                    }],
                },
            },
            StoryS2C::LairProgressSync {
                progress: LairProgressSummary {
                    lair_id: 11,
                    theme: LairThemeKind::Barrow,
                    name: "Barrow Lord's Tomb".to_owned(),
                    rank: 2,
                    major: true,
                    vault_shard: Some(2),
                    boss_mist_open: true,
                    cleared: false,
                    rooms: vec![
                        LairRoomSummary {
                            room_index: 0,
                            kind: LairRoomKind::Entrance,
                            status: LairRoomStatus::Cleared,
                            center_x: 100,
                            floor_y: 52,
                            center_z: -200,
                            remaining_foes: 0,
                        },
                        LairRoomSummary {
                            room_index: 1,
                            kind: LairRoomKind::Boss,
                            status: LairRoomStatus::Active,
                            center_x: 144,
                            floor_y: 48,
                            center_z: -200,
                            remaining_foes: 1,
                        },
                    ],
                },
                sfx_cue: Some(SFX_DUNGEON_MIST_PASS.to_owned()),
            },
            StoryS2C::BossEncounterSync {
                boss: BossBarState {
                    encounter_id: 77,
                    entity_id: 404,
                    kind: BossKind::HillTroll,
                    name: "Gnarltooth, Hill Troll".to_owned(),
                    phase: 2,
                    max_phases: 2,
                    hp: 210.0,
                    max_hp: 522.0,
                    posture: 185.0,
                    max_posture: 220.0,
                    staggered: false,
                    telegraph: BossTelegraphKind::BoulderThrow,
                    telegraph_ticks: 18,
                    coop_player_count: 2,
                    hp_scale_mult: 1.45,
                    active: true,
                },
                music_key: Some(MUSIC_FIELD_BOSS.to_owned()),
                sfx_cue: Some(SFX_HILL_TROLL_ROAR.to_owned()),
            },
            StoryS2C::BossVanquished {
                encounter_id: 77,
                boss_kind: BossKind::HillTroll,
                boss_name: "Gnarltooth, Hill Troll".to_owned(),
                banner_title: "FOE VANQUISHED".to_owned(),
                banner_subtitle: "Gnarltooth, Hill Troll".to_owned(),
                sfx_cue: SFX_FOE_VANQUISHED.to_owned(),
            },
            StoryS2C::BossLootDropped {
                drop: BossInstancedLootDrop {
                    drop_id: 501,
                    encounter_id: 77,
                    boss_kind: BossKind::HillTroll,
                    boss_name: "Gnarltooth, Hill Troll".to_owned(),
                    recipient_uuid: "u-host".to_owned(),
                    guild_marks: 48,
                    xp: 300,
                    items: vec![BossLootItem {
                        item_key: "guildmark:troll_club".to_owned(),
                        display_name: "Gnarled Troll Club".to_owned(),
                        count: 1,
                        rarity: BossLootRarity::Rare,
                    }],
                    claimed: false,
                },
            },
            StoryS2C::BossLootClaimed {
                drop_id: 501,
                guild_marks: 48,
                xp: 300,
                items_granted: 1,
            },
            StoryS2C::OutlawEventSync {
                event: OutlawEventSummary {
                    event_id: 19,
                    kind: OutlawEventKind::RoadAmbush,
                    captain_name: "Harl Voss".to_owned(),
                    x: 420,
                    y: 72,
                    z: 180,
                    remaining_outlaws: 4,
                    bounty_marks: 75,
                    resolved: false,
                },
            },
            StoryS2C::FactionStandingsSync {
                standings: vec![FactionStandingSummary {
                    faction: FactionKind::Starwatch,
                    rank: 3,
                    reputation: 420,
                    chapters_done: 3,
                    expelled: false,
                    active_perks: FactionKind::Starwatch.perk_descriptions(3, false),
                }],
                sfx_cue: Some(SFX_FACTION_STARWATCH_RANK.to_owned()),
            },
            StoryS2C::CompanionRosterSync {
                active: Some(CompanionKind::Kestrel),
                roster: vec![CompanionSummary {
                    kind: CompanionKind::Kestrel,
                    order: CompanionOrderMode::Following,
                    loyalty: 55,
                    sworn: false,
                    hp: 44.0,
                    max_hp: 44.0,
                    chapters_done: 2,
                    wait_pos: None,
                }],
                bark_line: Some("Big ones fall loudest.".to_owned()),
                sfx_cue: Some(SFX_COMPANION_APPROVE.to_owned()),
            },
            StoryS2C::PartyRosterSync {
                roster: Some(PartyRosterSummary {
                    party_id: 3,
                    leader_uuid: "u-host".to_owned(),
                    shared_buffs: PARTY_BUFF_FELLOWSHIP_PAY | PARTY_BUFF_FRIENDLY_FIRE_GUARD,
                    members: vec![
                        PartyMemberSummary {
                            uuid: "u-host".to_owned(),
                            name: "WardenOne".to_owned(),
                            leader: true,
                            online: true,
                            hp: 20.0,
                            max_hp: 20.0,
                            downed: false,
                            distance_blocks: 0.0,
                        },
                        PartyMemberSummary {
                            uuid: "u-guest".to_owned(),
                            name: "WardenTwo".to_owned(),
                            leader: false,
                            online: true,
                            hp: 18.5,
                            max_hp: 20.0,
                            downed: false,
                            distance_blocks: 14.2,
                        },
                    ],
                }),
            },
            StoryS2C::HollowCrownSync {
                progress: HollowCrownProgress {
                    chapter: HollowCrownChapter::BarrowLordTomb,
                    shards_found: 2,
                    active_vault_lair_id: Some(11),
                    compass_target: Some([640, 56, -320]),
                    throne_unlocked: false,
                    hollow_king_slain: false,
                    world_flags: vec![StoryFlagEntry {
                        key: "hollow_crown.started".to_owned(),
                        value: "true".to_owned(),
                    }],
                },
                chapter_banner_title: Some("Chapter III — The Barrow Lord".to_owned()),
                chapter_banner_subtitle: Some("Shard II of VII Reclaimed".to_owned()),
                sfx_cue: Some(SFX_STORY_DISCOVER.to_owned()),
            },
        ];
        for msg in msgs {
            assert_eq!(StoryS2C::decode(&msg.encode()), Ok(msg));
        }
    }

    #[test]
    fn coop_scaling_and_faction_rivalry_match_oracle() {
        assert!((BossKind::coop_hp_multiplier(1) - 1.0).abs() < 1e-5);
        assert!((BossKind::coop_hp_multiplier(2) - 1.45).abs() < 1e-5);
        assert!((BossKind::coop_hp_multiplier(4) - 2.35).abs() < 1e-5);
        assert_eq!(FactionKind::Hearthsworn.rival(), Some(FactionKind::QuietHand));
        assert_eq!(FactionKind::QuietHand.rival(), Some(FactionKind::Hearthsworn));
        assert_eq!(FactionKind::Starwatch.rival(), None);
        assert_eq!(CompanionKind::standing_band(10, false), 1);
        assert_eq!(CompanionKind::standing_band(75, false), 4);
        assert_eq!(CompanionKind::standing_band(0, true), 5);
    }
}
