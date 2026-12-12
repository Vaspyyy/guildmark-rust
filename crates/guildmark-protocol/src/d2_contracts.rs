//! Canonical Slice D2 wire protocol for Guild Contracts, Adventurer Ranks, Relics,
//! Tales/Codex, Ambient Street Lamps, Regional Ambience (`guildmark:quest`), and the
//! shared Watercolour Parchment World Map (`guildmark:world_map`).
//!
//! Ported directly from the frozen Guildmark Kotlin oracle:
//! - `progression/AdventurerRank.kt`, `progression/GuildProgress.kt`, `progression/Progression.kt`
//! - `quest/QuestType.kt`, `quest/QuestNote.kt`, `quest/ContractState.kt`, `quest/Contracts.kt`
//! - `loot/Rarity.kt`, `loot/Affix.kt`, `loot/Relics.kt`
//! - `atlas/Atlas.kt`, `atlas/AtlasState.kt`, `client/atlas/MapData.kt`, `client/atlas/MapScreen.kt`
//! - `lamps/StreetLampBlock.kt`, `ambience/CityDistricts.kt`, `tales/TaleSounds.kt`

use guildmark_world::RegionKind;

use crate::{Reader, WireError, Writer};

/// Maximum quest board offers carried in a single [`QuestS2C::BoardListings`] payload.
pub const MAX_BOARD_OFFERS: usize = 64;

/// Maximum active contracts carried in a single [`QuestS2C::LedgerSync`] payload.
pub const MAX_ACTIVE_CONTRACTS: usize = 128;

/// Maximum relics carried in a single [`QuestS2C::LedgerSync`] payload.
pub const MAX_PLAYER_RELICS: usize = 512;

/// Maximum discovered tale entries carried in a single [`QuestS2C::LedgerSync`] payload.
pub const MAX_DISCOVERED_TALES: usize = 512;

/// Maximum affixes permitted on a single rolled Relic.
pub const MAX_RELIC_AFFIXES: usize = 8;

/// Maximum ambient lamp updates bundled in a single [`QuestS2C::LampAndAmbience`] packet.
pub const MAX_LAMP_UPDATES: usize = 256;

/// Maximum discovered regions carried in a single [`WorldMapS2C::FullSync`] packet.
pub const MAX_DISCOVERED_REGIONS: usize = 2048;

/// Maximum fog-of-war tiles carried in a single [`WorldMapS2C`] packet.
pub const MAX_FOG_TILES: usize = 4096;

/// Maximum map pins carried in a single [`WorldMapS2C`] packet.
pub const MAX_MAP_PINS: usize = 512;

/// Maximum player pins carried in a single [`WorldMapS2C::PlayerPinsUpdated`] packet.
pub const MAX_PLAYER_PINS: usize = 64;

/// Maximum Guild Level in Guildmark (`GuildProgress.kt::MAX_LEVEL`).
pub const MAX_GUILD_LEVEL: u16 = 60;

/// Guild XP awarded per Guild Mark paid out on a completed contract (`Progression.kt::XP_PER_MARK`).
pub const XP_PER_GUILD_MARK: u32 = 10;

/// Side length (in blocks) of one watercolour parchment fog tile (`16` chunks = `256` blocks).
pub const FOG_TILE_BLOCKS: i32 = 256;

/// Side length (in blocks) of each of the `8x8` sub-cells tracked by a tile's `u64` `reveal_mask`.
/// Matches `RegionMap.kt::STEP = 32` blocks.
pub const FOG_CELL_BLOCKS: i32 = 32;

/// Number of sub-cells per side of a fog tile (`8 x 8 = 64` bits).
pub const FOG_CELLS_PER_SIDE: i32 = 8;

/// Default custom map pin colour palette from `MapData.kt::PIN_COLORS` (`0xRRGGBB`).
pub const PIN_COLOR_PALETTE: [u32; 6] = [
    0xE0_B0_4A, // Burnished gold
    0xD0_50_3C, // Crimson wax
    0x5C_8F_D6, // Cobalt ink
    0x6D_B6_5A, // Moss green
    0xA4_6B_D0, // Royal violet
    0xED_E6_D6, // Ivory parchment
];

// ── Verified `assets/guildmark/sounds.json` Event Keys ───────────────────────────────────────────

/// Opening a Guild Board, Ledger, or Map (`ui.open`).
pub const SFX_UI_OPEN: &str = "ui.open";
/// Closing a UI panel (`ui.close`).
pub const SFX_UI_CLOSE: &str = "ui.close";
/// Flipping a parchment page or toggling the World Map (`ui.page`).
pub const SFX_UI_PAGE: &str = "ui.page";
/// Pressing a wax seal when accepting/completing contracts (`ui.seal`).
pub const SFX_UI_SEAL: &str = "ui.seal";
/// Selecting a pin, tab, or contract (`ui.select`).
pub const SFX_UI_SELECT: &str = "ui.select";
/// Discovering a new Region or rolling a notable Relic (`ui.discover`).
pub const SFX_UI_DISCOVER: &str = "ui.discover";
/// Completing a bounty/hunt/trial or earning a Guild Rank promotion (`ui.foe_vanquished`).
pub const SFX_UI_FOE_VANQUISHED: &str = "ui.foe_vanquished";
/// Expiring or failing a contract (`ui.death_toll`).
pub const SFX_UI_DEATH_TOLL: &str = "ui.death_toll";
/// Recording a new Codex/Tale text entry (`ui.text`).
pub const SFX_UI_TEXT: &str = "ui.text";
/// Receiving a Guild Marks coin payout (`marks.recover`).
pub const SFX_MARKS_RECOVER: &str = "marks.recover";

/// Tale banner begin sting (`townsfolk.tale.begin`).
pub const SFX_TALE_BEGIN: &str = "townsfolk.tale.begin";
/// Tale step completion sting (`townsfolk.tale.step`).
pub const SFX_TALE_STEP: &str = "townsfolk.tale.step";
/// Tale good ending sting (`townsfolk.tale.end_good`).
pub const SFX_TALE_END_GOOD: &str = "townsfolk.tale.end_good";
/// Tale ill ending sting (`townsfolk.tale.end_ill`).
pub const SFX_TALE_END_ILL: &str = "townsfolk.tale.end_ill";

/// Street lamp flame catching (`townsfolk.lamp.light`).
pub const SFX_LAMP_LIGHT: &str = "townsfolk.lamp.light";
/// Street lamp flame snuffed out (`townsfolk.lamp.hiss`).
pub const SFX_LAMP_HISS: &str = "townsfolk.lamp.hiss";

/// Daytime village surroundings bed (`ambience.village_day`).
pub const SFX_AMB_VILLAGE_DAY: &str = "ambience.village_day";
/// Nighttime village crickets & hush bed (`ambience.village_night`).
pub const SFX_AMB_VILLAGE_NIGHT: &str = "ambience.village_night";
/// Village market day murmur (`ambience.village_market`).
pub const SFX_AMB_VILLAGE_MARKET: &str = "ambience.village_market";
/// Capital daytime crowd bed (`ambience.crowd_day`).
pub const SFX_AMB_CROWD_DAY: &str = "ambience.crowd_day";
/// Capital quiet quarter light crowd bed (`ambience.crowd_light`).
pub const SFX_AMB_CROWD_LIGHT: &str = "ambience.crowd_light";
/// Harbour & quays water bed (`ambience.harbour_water`).
pub const SFX_AMB_HARBOUR_WATER: &str = "ambience.harbour_water";
/// High battlements and curtain-wall wind (`ambience.wind_walls`).
pub const SFX_AMB_WIND_WALLS: &str = "ambience.wind_walls";
/// Town bell chime (`ambience.bell_town`).
pub const SFX_AMB_BELL_TOWN: &str = "ambience.bell_town";
/// Great capital bell stroke (`ambience.bell_great`).
pub const SFX_AMB_BELL_GREAT: &str = "ambience.bell_great";

/// Complete list of every Slice D2 sound event key (each verified in `assets/guildmark/sounds.json`).
pub const ALL_D2_SOUND_KEYS: &[&str] = &[
    SFX_UI_OPEN,
    SFX_UI_CLOSE,
    SFX_UI_PAGE,
    SFX_UI_SEAL,
    SFX_UI_SELECT,
    SFX_UI_DISCOVER,
    SFX_UI_FOE_VANQUISHED,
    SFX_UI_DEATH_TOLL,
    SFX_UI_TEXT,
    SFX_MARKS_RECOVER,
    SFX_TALE_BEGIN,
    SFX_TALE_STEP,
    SFX_TALE_END_GOOD,
    SFX_TALE_END_ILL,
    SFX_LAMP_LIGHT,
    SFX_LAMP_HISS,
    SFX_AMB_VILLAGE_DAY,
    SFX_AMB_VILLAGE_NIGHT,
    SFX_AMB_VILLAGE_MARKET,
    SFX_AMB_CROWD_DAY,
    SFX_AMB_CROWD_LIGHT,
    SFX_AMB_HARBOUR_WATER,
    SFX_AMB_WIND_WALLS,
    SFX_AMB_BELL_TOWN,
    SFX_AMB_BELL_GREAT,
];

fn region_kind_from_u8(v: u8) -> Result<RegionKind, WireError> {
    RegionKind::ALL
        .get(v as usize)
        .copied()
        .ok_or(WireError::InvalidTag(v))
}

// ── Guild Ranks & XP Progression ─────────────────────────────────────────────────────────────────

/// Guild adventurer rank ladder (`F` through `S`), matching `AdventurerRank.kt`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum AdventurerRank {
    /// Entry rank (`minLevel = 1`).
    #[default]
    F = 0,
    /// E-rank (`minLevel = 3`).
    E = 1,
    /// D-rank (`minLevel = 6`).
    D = 2,
    /// C-rank (`minLevel = 10`).
    C = 3,
    /// B-rank (`minLevel = 15`).
    B = 4,
    /// A-rank (`minLevel = 20`).
    A = 5,
    /// Sovereign S-rank (`minLevel = 26`).
    S = 6,
}

impl AdventurerRank {
    /// All 7 adventurer ranks in ascending order.
    pub const ALL: [Self; 7] = [
        Self::F,
        Self::E,
        Self::D,
        Self::C,
        Self::B,
        Self::A,
        Self::S,
    ];

    /// Numeric ordinal (`0..=6`).
    #[inline]
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Clamped lookup from ordinal index (`AdventurerRank.kt::of`).
    #[inline]
    #[must_use]
    pub const fn of_clamped(index: u8) -> Self {
        match index {
            0 => Self::F,
            1 => Self::E,
            2 => Self::D,
            3 => Self::C,
            4 => Self::B,
            5 => Self::A,
            _ => Self::S,
        }
    }

    /// Strict wire decoding lookup.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::F),
            1 => Ok(Self::E),
            2 => Ok(Self::D),
            3 => Ok(Self::C),
            4 => Ok(Self::B),
            5 => Ok(Self::A),
            6 => Ok(Self::S),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Single-letter Guild insignia (`"F"`..`"S"`).
    #[inline]
    #[must_use]
    pub const fn letter(self) -> &'static str {
        match self {
            Self::F => "F",
            Self::E => "E",
            Self::D => "D",
            Self::C => "C",
            Self::B => "B",
            Self::A => "A",
            Self::S => "S",
        }
    }

    /// Minimum guild level required before this rank's promotion trial is offered.
    #[inline]
    #[must_use]
    pub const fn min_level(self) -> u16 {
        match self {
            Self::F => 1,
            Self::E => 3,
            Self::D => 6,
            Self::C => 10,
            Self::B => 15,
            Self::A => 20,
            Self::S => 26,
        }
    }

    /// Badge RGB tint (`0xRRGGBB`, verbatim from `AdventurerRank.kt`).
    #[inline]
    #[must_use]
    pub const fn color_rgb(self) -> u32 {
        match self {
            Self::F => 0x6E_6E_6E,
            Self::E => 0x4F_7A_3A,
            Self::D => 0x2F_6E_8E,
            Self::C => 0x3C_4F_A0,
            Self::B => 0x7A_3F_A0,
            Self::A => 0xB0_45_2A,
            Self::S => 0xC8_96_1E,
        }
    }

    /// Trial champion entity key (`AdventurerRank.kt::trialEntity`).
    #[inline]
    #[must_use]
    pub const fn trial_target(self) -> &'static str {
        match self {
            Self::F | Self::E => "minecraft:zombie",
            Self::D => "minecraft:husk",
            Self::C => "minecraft:skeleton",
            Self::B => "minecraft:vindicator",
            Self::A => "minecraft:wither_skeleton",
            Self::S => "minecraft:ravager",
        }
    }

    /// Next higher adventurer rank, if below `S`.
    #[inline]
    #[must_use]
    pub const fn next(self) -> Option<Self> {
        match self {
            Self::F => Some(Self::E),
            Self::E => Some(Self::D),
            Self::D => Some(Self::C),
            Self::C => Some(Self::B),
            Self::B => Some(Self::A),
            Self::A => Some(Self::S),
            Self::S => None,
        }
    }

    /// Champion strength tier (`1..=4`) for this rank (`AdventurerRank.kt::championTier`).
    #[inline]
    #[must_use]
    pub const fn champion_tier(self) -> u8 {
        let raw = 1 + (self as u8) / 2;
        if raw > 4 { 4 } else { raw }
    }

    /// Minimum [`RelicRarity`] sealed in a reward cache for a contract of this rank (`Relics.kt::cacheForRank`).
    #[inline]
    #[must_use]
    pub const fn reward_cache_floor(self) -> RelicRarity {
        match self {
            Self::F => RelicRarity::Common,
            Self::E | Self::D => RelicRarity::Uncommon,
            Self::C | Self::B => RelicRarity::Rare,
            Self::A | Self::S => RelicRarity::Epic,
        }
    }
}

/// Guild standing, level, XP, completed contract count, and Guild Marks balance for one player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuildRankProgress {
    /// Current guild level (`1..=60`).
    pub level: u16,
    /// Guild XP currently held toward the next level.
    pub xp: u64,
    /// Current adventurer rank (`F`..`S`).
    pub rank: AdventurerRank,
    /// Lifetime count of completed Guild contracts.
    pub completed_contracts: u32,
    /// Player's current Guild Marks balance.
    pub guild_marks: i64,
}

impl Default for GuildRankProgress {
    fn default() -> Self {
        Self {
            level: 1,
            xp: 0,
            rank: AdventurerRank::F,
            completed_contracts: 0,
            guild_marks: 0,
        }
    }
}

impl GuildRankProgress {
    /// Guild XP required to grow from `level` to `level + 1` (`GuildProgress.kt::xpToNext`).
    #[inline]
    #[must_use]
    pub const fn xp_to_next(level: u16) -> u64 {
        50 + 25 * (level as u64)
    }

    /// XP required to advance from this player's current level.
    #[inline]
    #[must_use]
    pub const fn xp_needed_for_next_level(&self) -> u64 {
        Self::xp_to_next(self.level)
    }

    /// Whether the player has reached [`MAX_GUILD_LEVEL`].
    #[inline]
    #[must_use]
    pub const fn is_max_level(&self) -> bool {
        self.level >= MAX_GUILD_LEVEL
    }

    /// Next adventurer rank unlocked for a promotion trial once `level >= next.min_level()`.
    #[inline]
    #[must_use]
    pub const fn trial_ready(&self) -> Option<AdventurerRank> {
        match self.rank.next() {
            Some(next_rank) if self.level >= next_rank.min_level() => Some(next_rank),
            _ => None,
        }
    }

    /// Number of levels the currently banked `xp` can pay for sequentially.
    #[must_use]
    pub const fn levels_banked(&self) -> u16 {
        let mut lvl = self.level;
        let mut left = self.xp;
        while lvl < MAX_GUILD_LEVEL {
            let need = Self::xp_to_next(lvl);
            if left < need {
                break;
            }
            left -= need;
            lvl += 1;
        }
        lvl - self.level
    }

    fn write_to(&self, w: &mut Writer) {
        w.u16(self.level);
        w.u64(self.xp);
        w.u8(self.rank.as_u8());
        w.u32(self.completed_contracts);
        w.i64(self.guild_marks);
    }

    fn read_from(r: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(Self {
            level: r.u16()?,
            xp: r.u64()?,
            rank: AdventurerRank::from_u8(r.u8()?)?,
            completed_contracts: r.u32()?,
            guild_marks: r.i64()?,
        })
    }
}

// ── Procedural Contracts & Quest Board ───────────────────────────────────────────────────────────

/// Contract objective archetype covering all `data/guildmark/quest_pool/*.json` entries and `QuestType.kt`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ContractKind {
    /// Gather/fetch requested goods (`"fetch"` / `"gather"`).
    Fetch = 1,
    /// Hunt a target monster species (`"hunt"`).
    Hunt = 2,
    /// Clear hostiles around a settlement (`"clear"`).
    Clear = 3,
    /// Carry a sealed letter along a Trade Road (`"deliver"`).
    Deliver = 4,
    /// Escort a traveller safely to another settlement (`"escort"`).
    Escort = 5,
    /// Defeat a named champion foe (`"champion"`).
    Champion = 6,
    /// Clear a wilderness lair's master (`"lair"`).
    Lair = 7,
    /// Explore uncharted regions or chart outer islands (`"chart"` / `"explore"`).
    Explore = 8,
    /// Recover salvage from a wreck, cove, or shrine (`"salvage"`).
    Salvage = 9,
    /// Slay a regional field boss (`"slay"`).
    Slay = 10,
    /// Hunt an outlaw captain with a bounty on their head (`"bounty"`).
    Bounty = 11,
    /// Rescue a captive villager from an outlaw camp (`"rescue"`).
    Rescue = 12,
    /// Escort a capital trade caravan along a troubled road (`"caravan"`).
    Caravan = 13,
    /// Guild Hall / faction rank promotion trial (`"trial"`).
    Trial = 14,
}

impl ContractKind {
    /// Canonical lowercase identifier used in JSON data & SQLite rows.
    #[inline]
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fetch => "fetch",
            Self::Hunt => "hunt",
            Self::Clear => "clear",
            Self::Deliver => "deliver",
            Self::Escort => "escort",
            Self::Champion => "champion",
            Self::Lair => "lair",
            Self::Explore => "explore",
            Self::Salvage => "salvage",
            Self::Slay => "slay",
            Self::Bounty => "bounty",
            Self::Rescue => "rescue",
            Self::Caravan => "caravan",
            Self::Trial => "trial",
        }
    }

    /// Parses a `quest_pool/*.json` or SQLite contract kind string.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "fetch" | "gather" => Some(Self::Fetch),
            "hunt" => Some(Self::Hunt),
            "clear" => Some(Self::Clear),
            "deliver" => Some(Self::Deliver),
            "escort" => Some(Self::Escort),
            "champion" => Some(Self::Champion),
            "lair" => Some(Self::Lair),
            "chart" | "explore" => Some(Self::Explore),
            "salvage" => Some(Self::Salvage),
            "slay" => Some(Self::Slay),
            "bounty" => Some(Self::Bounty),
            "rescue" => Some(Self::Rescue),
            "caravan" => Some(Self::Caravan),
            "trial" => Some(Self::Trial),
            _ => None,
        }
    }

    /// Strict wire decoding lookup.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Fetch),
            2 => Ok(Self::Hunt),
            3 => Ok(Self::Clear),
            4 => Ok(Self::Deliver),
            5 => Ok(Self::Escort),
            6 => Ok(Self::Champion),
            7 => Ok(Self::Lair),
            8 => Ok(Self::Explore),
            9 => Ok(Self::Salvage),
            10 => Ok(Self::Slay),
            11 => Ok(Self::Bounty),
            12 => Ok(Self::Rescue),
            13 => Ok(Self::Caravan),
            14 => Ok(Self::Trial),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// True for single-objective contracts (`QuestType.kt::isSingle`).
    #[inline]
    #[must_use]
    pub const fn is_single(self) -> bool {
        matches!(
            self,
            Self::Deliver
                | Self::Escort
                | Self::Champion
                | Self::Lair
                | Self::Salvage
                | Self::Slay
                | Self::Bounty
                | Self::Rescue
                | Self::Caravan
        )
    }

    /// True for contracts displaying numeric `progress / required_count` on the HUD tracker.
    #[inline]
    #[must_use]
    pub const fn shows_progress(self) -> bool {
        matches!(
            self,
            Self::Fetch
                | Self::Hunt
                | Self::Clear
                | Self::Champion
                | Self::Explore
                | Self::Bounty
                | Self::Trial
        )
    }

    /// True for contracts involving combat/kill progress sharing across Co-Op parties.
    #[inline]
    #[must_use]
    pub const fn is_combat_kill_contract(self) -> bool {
        matches!(
            self,
            Self::Hunt | Self::Clear | Self::Champion | Self::Lair | Self::Slay | Self::Bounty | Self::Trial
        )
    }
}

/// Lifecycle status of a contract on a board or in a player's ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ContractStatus {
    /// Posted on a Quest Board awaiting acceptance.
    BoardListing = 1,
    /// Accepted and currently in progress.
    Active = 2,
    /// Objective complete; ready to hand in at a Quest Board.
    ReadyToTurnIn = 3,
    /// Turned in and rewards paid out.
    Completed = 4,
    /// Voluntarily abandoned by the player.
    Abandoned = 5,
    /// Expired past its deadline tick.
    Expired = 6,
}

impl ContractStatus {
    /// Canonical lowercase status label stored in SQLite.
    #[inline]
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BoardListing => "board_listing",
            Self::Active => "active",
            Self::ReadyToTurnIn => "ready_to_turn_in",
            Self::Completed => "completed",
            Self::Abandoned => "abandoned",
            Self::Expired => "expired",
        }
    }

    /// Parses a SQLite status label back into [`ContractStatus`].
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "board_listing" => Some(Self::BoardListing),
            "active" => Some(Self::Active),
            "ready_to_turn_in" => Some(Self::ReadyToTurnIn),
            "completed" => Some(Self::Completed),
            "abandoned" => Some(Self::Abandoned),
            "expired" => Some(Self::Expired),
            _ => None,
        }
    }

    /// Strict wire decoding lookup.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::BoardListing),
            2 => Ok(Self::Active),
            3 => Ok(Self::ReadyToTurnIn),
            4 => Ok(Self::Completed),
            5 => Ok(Self::Abandoned),
            6 => Ok(Self::Expired),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// One procedural contract notice pinned on a settlement's Quest Board.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContractOffer {
    /// Stable per-board offer identifier.
    pub offer_id: u64,
    /// Hosting Quest Board identifier.
    pub board_id: i64,
    /// Objective archetype.
    pub kind: ContractKind,
    /// Minimum adventurer rank rating (`F`..`S`).
    pub rank: AdventurerRank,
    /// True when this offer is a Guild Rank promotion trial.
    pub is_trial: bool,
    /// Villager or Guildmaster who signed the notice.
    pub poster: String,
    /// Human-readable contract headline.
    pub title: String,
    /// Target entity, item, or region key (e.g. `"minecraft:zombie"`, `"guildmark:outlaw"`).
    pub target_key: String,
    /// Required kill/item/site count.
    pub required_count: u32,
    /// Base Guild Marks payout.
    pub reward_marks: u32,
    /// Base Guild XP payout (`reward_marks * XP_PER_GUILD_MARK`).
    pub reward_xp: u32,
    /// In-game days allowed to complete the contract.
    pub deadline_days: u8,
    /// Flavour translation key from `quest_pool/*.json`.
    pub story_key: String,
    /// Optional world-space objective coordinate `[x, y, z]`.
    pub destination: Option<[i32; 3]>,
}

impl ContractOffer {
    fn write_to(&self, w: &mut Writer) {
        w.u64(self.offer_id);
        w.i64(self.board_id);
        w.u8(self.kind as u8);
        w.u8(self.rank.as_u8());
        w.bool(self.is_trial);
        w.str(&self.poster);
        w.str(&self.title);
        w.str(&self.target_key);
        w.u32(self.required_count);
        w.u32(self.reward_marks);
        w.u32(self.reward_xp);
        w.u8(self.deadline_days);
        w.str(&self.story_key);
        write_opt_pos3(w, self.destination);
    }

    fn read_from(r: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(Self {
            offer_id: r.u64()?,
            board_id: r.i64()?,
            kind: ContractKind::from_u8(r.u8()?)?,
            rank: AdventurerRank::from_u8(r.u8()?)?,
            is_trial: r.bool()?,
            poster: r.str()?,
            title: r.str()?,
            target_key: r.str()?,
            required_count: r.u32()?,
            reward_marks: r.u32()?,
            reward_xp: r.u32()?,
            deadline_days: r.u8()?,
            story_key: r.str()?,
            destination: read_opt_pos3(r)?,
        })
    }
}

/// Wire snapshot of an active contract carried in a player's Contract Ledger & HUD tracker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveContractSummary {
    /// Authoritative persistent contract ID (`active_contracts.contract_id`).
    pub contract_id: u64,
    /// Source board offer ID.
    pub offer_id: u64,
    /// Originating Quest Board ID.
    pub board_id: i64,
    /// Objective archetype.
    pub kind: ContractKind,
    /// Adventurer rank rating.
    pub rank: AdventurerRank,
    /// True if completing this contract promotes the player's rank.
    pub is_trial: bool,
    /// Current lifecycle state.
    pub status: ContractStatus,
    /// Villager or Guildmaster who posted the contract.
    pub poster: String,
    /// Display title shown in Ledger and pinned HUD tracker.
    pub title: String,
    /// Target entity/item/region key.
    pub target_key: String,
    /// Current credited objective count.
    pub progress: u32,
    /// Target count needed to turn in.
    pub required_count: u32,
    /// Guild Marks paid per participating player upon turn-in.
    pub reward_marks: u32,
    /// Guild XP paid per participating player upon turn-in.
    pub reward_xp: u32,
    /// World game-tick deadline (`24_000` ticks/day).
    pub deadline_tick: i64,
    /// Optional objective waypoint `[x, y, z]`.
    pub destination: Option<[i32; 3]>,
    /// Flavour text translation key.
    pub story_key: String,
    /// True when pinned to the top of the HUD Contract Tracker.
    pub pinned: bool,
    /// True when shared with Co-Op party members (128-block progress sharing).
    pub shared_party: bool,
    /// Number of participating players bound to this contract.
    pub participant_count: u8,
}

impl ActiveContractSummary {
    fn write_to(&self, w: &mut Writer) {
        w.u64(self.contract_id);
        w.u64(self.offer_id);
        w.i64(self.board_id);
        w.u8(self.kind as u8);
        w.u8(self.rank.as_u8());
        w.bool(self.is_trial);
        w.u8(self.status as u8);
        w.str(&self.poster);
        w.str(&self.title);
        w.str(&self.target_key);
        w.u32(self.progress);
        w.u32(self.required_count);
        w.u32(self.reward_marks);
        w.u32(self.reward_xp);
        w.i64(self.deadline_tick);
        write_opt_pos3(w, self.destination);
        w.str(&self.story_key);
        w.bool(self.pinned);
        w.bool(self.shared_party);
        w.u8(self.participant_count);
    }

    fn read_from(r: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(Self {
            contract_id: r.u64()?,
            offer_id: r.u64()?,
            board_id: r.i64()?,
            kind: ContractKind::from_u8(r.u8()?)?,
            rank: AdventurerRank::from_u8(r.u8()?)?,
            is_trial: r.bool()?,
            status: ContractStatus::from_u8(r.u8()?)?,
            poster: r.str()?,
            title: r.str()?,
            target_key: r.str()?,
            progress: r.u32()?,
            required_count: r.u32()?,
            reward_marks: r.u32()?,
            reward_xp: r.u32()?,
            deadline_tick: r.i64()?,
            destination: read_opt_pos3(r)?,
            story_key: r.str()?,
            pinned: r.bool()?,
            shared_party: r.bool()?,
            participant_count: r.u8()?,
        })
    }
}

/// Per-player reward receipt emitted when a contract is turned in (independent per Co-Op participant).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContractRewardPayout {
    /// Completed contract ID.
    pub contract_id: u64,
    /// Independent Guild Marks awarded to this player.
    pub marks_awarded: u32,
    /// Independent Guild XP awarded to this player.
    pub xp_awarded: u32,
    /// Player's resulting adventurer rank.
    pub new_rank: AdventurerRank,
    /// True if this completion promoted the player to `new_rank`.
    pub promoted: bool,
    /// Optional independently rolled Relic cache reward.
    pub relic_reward: Option<RelicSummary>,
    /// True if paid as part of a shared Co-Op party contract.
    pub party_shared: bool,
}

impl ContractRewardPayout {
    fn write_to(&self, w: &mut Writer) {
        w.u64(self.contract_id);
        w.u32(self.marks_awarded);
        w.u32(self.xp_awarded);
        w.u8(self.new_rank.as_u8());
        w.bool(self.promoted);
        match &self.relic_reward {
            Some(relic) => {
                w.bool(true);
                relic.write_to(w);
            }
            None => w.bool(false),
        }
        w.bool(self.party_shared);
    }

    fn read_from(r: &mut Reader<'_>) -> Result<Self, WireError> {
        let contract_id = r.u64()?;
        let marks_awarded = r.u32()?;
        let xp_awarded = r.u32()?;
        let new_rank = AdventurerRank::from_u8(r.u8()?)?;
        let promoted = r.bool()?;
        let relic_reward = if r.bool()? {
            Some(RelicSummary::read_from(r)?)
        } else {
            None
        };
        let party_shared = r.bool()?;
        Ok(Self {
            contract_id,
            marks_awarded,
            xp_awarded,
            new_rank,
            promoted,
            relic_reward,
            party_shared,
        })
    }
}

// ── Relics & Loot Modifiers ──────────────────────────────────────────────────────────────────────

/// Unique persistent identifier for a rolled Guildmark Relic (`player_relics.relic_id`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RelicId(pub u64);

impl RelicId {
    /// Creates a [`RelicId`] from its raw `u64` identifier.
    #[inline]
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// Underlying `u64` identifier.
    #[inline]
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// Relic rarity tier matching `Rarity.kt` verbatim (`color`, `affixes`, `enchantLevel`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum RelicRarity {
    /// Common (`0` affixes, enchant level `8`).
    #[default]
    Common = 0,
    /// Uncommon (`1` affix, enchant level `14`).
    Uncommon = 1,
    /// Rare (`2` affixes, enchant level `20`).
    Rare = 2,
    /// Epic (`3` affixes, enchant level `26`).
    Epic = 3,
    /// Legendary (`4` affixes, enchant level `30`).
    Legendary = 4,
}

impl RelicRarity {
    /// All 5 rarities in ascending order.
    pub const ALL: [Self; 5] = [
        Self::Common,
        Self::Uncommon,
        Self::Rare,
        Self::Epic,
        Self::Legendary,
    ];

    /// Numeric ordinal (`0..=4`).
    #[inline]
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Clamped lookup from ordinal (`Rarity.kt::of`).
    #[inline]
    #[must_use]
    pub const fn of_clamped(index: u8) -> Self {
        match index {
            0 => Self::Common,
            1 => Self::Uncommon,
            2 => Self::Rare,
            3 => Self::Epic,
            _ => Self::Legendary,
        }
    }

    /// Strict wire decoding lookup.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::Common),
            1 => Ok(Self::Uncommon),
            2 => Ok(Self::Rare),
            3 => Ok(Self::Epic),
            4 => Ok(Self::Legendary),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Canonical lowercase identifier.
    #[inline]
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Common => "common",
            Self::Uncommon => "uncommon",
            Self::Rare => "rare",
            Self::Epic => "epic",
            Self::Legendary => "legendary",
        }
    }

    /// Tooltip & toast colour RGB (`0xRRGGBB`, verbatim from `Rarity.kt`).
    #[inline]
    #[must_use]
    pub const fn color_rgb(self) -> u32 {
        match self {
            Self::Common => 0xD8_D8_D8,
            Self::Uncommon => 0x5F_D3_5F,
            Self::Rare => 0x4F_9B_FF,
            Self::Epic => 0xB4_6C_FF,
            Self::Legendary => 0xFF_B8_30,
        }
    }

    /// Number of affixes rolled on this rarity (`0..=4`).
    #[inline]
    #[must_use]
    pub const fn affix_count(self) -> usize {
        match self {
            Self::Common => 0,
            Self::Uncommon => 1,
            Self::Rare => 2,
            Self::Epic => 3,
            Self::Legendary => 4,
        }
    }

    /// Enchantment power budget (`Rarity.kt::enchantLevel`).
    #[inline]
    #[must_use]
    pub const fn enchant_level(self) -> u8 {
        match self {
            Self::Common => 8,
            Self::Uncommon => 14,
            Self::Rare => 20,
            Self::Epic => 26,
            Self::Legendary => 30,
        }
    }
}

/// All 15 canonical Relic affixes ported verbatim from `Affix.kt`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RelicAffix {
    /// Weapon: heals 12% of damage dealt.
    Lifesteal = 1,
    /// Weapon: 12% chance to call lightning for bonus magic damage.
    Thunder = 2,
    /// Weapon: chills target with Slowness II.
    Frost = 3,
    /// Weapon: inflicts Poison.
    Venom = 4,
    /// Weapon: ignites target.
    Ember = 5,
    /// Weapon: +50% damage vs targets below 30% HP.
    Execute = 6,
    /// Weapon: +35% damage vs bosses and lair masters.
    Kingslayer = 7,
    /// Melee-only weapon: +2.0 flat attack damage.
    Keen = 8,
    /// Melee-only weapon: +15% attack speed.
    Quick = 9,
    /// Armour: +4.0 max health.
    Vigor = 10,
    /// Armour: +6% movement speed.
    Swift = 11,
    /// Armour: -8% incoming damage per piece (capped at 40%).
    Warding = 12,
    /// Armour: reflects 15% melee damage per piece as thorns.
    Bramble = 13,
    /// Boots-only armour: -50% fall damage.
    Feather = 14,
    /// Armour: +1.0 luck.
    Fortune = 15,
}

impl RelicAffix {
    /// All 15 affixes in declaration order.
    pub const ALL: [Self; 15] = [
        Self::Lifesteal,
        Self::Thunder,
        Self::Frost,
        Self::Venom,
        Self::Ember,
        Self::Execute,
        Self::Kingslayer,
        Self::Keen,
        Self::Quick,
        Self::Vigor,
        Self::Swift,
        Self::Warding,
        Self::Bramble,
        Self::Feather,
        Self::Fortune,
    ];

    /// Canonical lowercase identifier (`Affix.kt::id`).
    #[inline]
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Lifesteal => "lifesteal",
            Self::Thunder => "thunder",
            Self::Frost => "frost",
            Self::Venom => "venom",
            Self::Ember => "ember",
            Self::Execute => "execute",
            Self::Kingslayer => "kingslayer",
            Self::Keen => "keen",
            Self::Quick => "quick",
            Self::Vigor => "vigor",
            Self::Swift => "swift",
            Self::Warding => "warding",
            Self::Bramble => "bramble",
            Self::Feather => "feather",
            Self::Fortune => "fortune",
        }
    }

    /// Display adjective prefixed onto non-legendary relics (`"Vampiric Iron Sword"`).
    #[inline]
    #[must_use]
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::Lifesteal => "Vampiric",
            Self::Thunder => "Stormborn",
            Self::Frost => "Rimeforged",
            Self::Venom => "Venomous",
            Self::Ember => "Cinder",
            Self::Execute => "Reaper's",
            Self::Kingslayer => "Kingslayer's",
            Self::Keen => "Keen",
            Self::Quick => "Quicksilver",
            Self::Vigor => "Vigorous",
            Self::Swift => "Fleet",
            Self::Warding => "Warded",
            Self::Bramble => "Briar",
            Self::Feather => "Featherfall",
            Self::Fortune => "Gilded",
        }
    }

    /// Parses an affix ID from CSV/JSON storage.
    #[must_use]
    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "lifesteal" => Some(Self::Lifesteal),
            "thunder" => Some(Self::Thunder),
            "frost" => Some(Self::Frost),
            "venom" => Some(Self::Venom),
            "ember" => Some(Self::Ember),
            "execute" => Some(Self::Execute),
            "kingslayer" => Some(Self::Kingslayer),
            "keen" => Some(Self::Keen),
            "quick" => Some(Self::Quick),
            "vigor" => Some(Self::Vigor),
            "swift" => Some(Self::Swift),
            "warding" => Some(Self::Warding),
            "bramble" => Some(Self::Bramble),
            "feather" => Some(Self::Feather),
            "fortune" => Some(Self::Fortune),
            _ => None,
        }
    }

    /// Strict wire decoding lookup.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Lifesteal),
            2 => Ok(Self::Thunder),
            3 => Ok(Self::Frost),
            4 => Ok(Self::Venom),
            5 => Ok(Self::Ember),
            6 => Ok(Self::Execute),
            7 => Ok(Self::Kingslayer),
            8 => Ok(Self::Keen),
            9 => Ok(Self::Quick),
            10 => Ok(Self::Vigor),
            11 => Ok(Self::Swift),
            12 => Ok(Self::Warding),
            13 => Ok(Self::Bramble),
            14 => Ok(Self::Feather),
            15 => Ok(Self::Fortune),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// True if this affix rolls on weapons rather than armour.
    #[inline]
    #[must_use]
    pub const fn is_weapon(self) -> bool {
        matches!(
            self,
            Self::Lifesteal
                | Self::Thunder
                | Self::Frost
                | Self::Venom
                | Self::Ember
                | Self::Execute
                | Self::Kingslayer
                | Self::Keen
                | Self::Quick
        )
    }

    /// True if this weapon affix applies only to melee weapons (`Affix.kt::meleeOnly`).
    #[inline]
    #[must_use]
    pub const fn is_melee_only(self) -> bool {
        matches!(self, Self::Keen | Self::Quick)
    }
}

/// Wire descriptor for a rolled Relic owned by a player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelicSummary {
    /// Persistent unique Relic identifier.
    pub id: RelicId,
    /// Underlying Minecraft/Guildmark item key (e.g. `"minecraft:diamond_sword"`).
    pub base_item_key: String,
    /// Generated display name (e.g. `"Oathkeeper"`, `"Vampiric Iron Sword"`).
    pub display_name: String,
    /// Rolled rarity tier.
    pub rarity: RelicRarity,
    /// Rolled distinct affixes (`0..=4`).
    pub affixes: Vec<RelicAffix>,
    /// Rolled enchantment level.
    pub enchant_level: u8,
    /// Originating loot modifier / inject table or `"guildmark:contract_cache"`.
    pub source_table: String,
}

impl RelicSummary {
    fn write_to(&self, w: &mut Writer) {
        w.u64(self.id.raw());
        w.str(&self.base_item_key);
        w.str(&self.display_name);
        w.u8(self.rarity.as_u8());
        let count = self.affixes.len().min(MAX_RELIC_AFFIXES);
        w.u8(count as u8);
        for &affix in &self.affixes[..count] {
            w.u8(affix as u8);
        }
        w.u8(self.enchant_level);
        w.str(&self.source_table);
    }

    fn read_from(r: &mut Reader<'_>) -> Result<Self, WireError> {
        let id = RelicId::new(r.u64()?);
        let base_item_key = r.str()?;
        let display_name = r.str()?;
        let rarity = RelicRarity::from_u8(r.u8()?)?;
        let count = r.u8()? as usize;
        if count > MAX_RELIC_AFFIXES {
            return Err(WireError::LimitExceeded("relic_affixes"));
        }
        let mut affixes = Vec::with_capacity(count);
        for _ in 0..count {
            affixes.push(RelicAffix::from_u8(r.u8()?)?);
        }
        let enchant_level = r.u8()?;
        let source_table = r.str()?;
        Ok(Self {
            id,
            base_item_key,
            display_name,
            rarity,
            affixes,
            enchant_level,
            source_table,
        })
    }
}

// ── Tales & Codex Entries ────────────────────────────────────────────────────────────────────────

/// State of a Chronicle Tale / Codex entry (`tales/`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TaleStatus {
    /// Regional lore or memorial discovered.
    Discovered = 1,
    /// Active multi-step town tale in progress.
    Active = 2,
    /// Concluded with a favourable outcome (`townsfolk.tale.end_good`).
    EndedGood = 3,
    /// Concluded with a grim outcome (`townsfolk.tale.end_ill`).
    EndedIll = 4,
}

impl TaleStatus {
    /// Strict wire decoding lookup.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Discovered),
            2 => Ok(Self::Active),
            3 => Ok(Self::EndedGood),
            4 => Ok(Self::EndedIll),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Verified sound event key matching `TaleSounds.kt`.
    #[inline]
    #[must_use]
    pub const fn sfx_key(self) -> &'static str {
        match self {
            Self::Discovered => SFX_UI_TEXT,
            Self::Active => SFX_TALE_BEGIN,
            Self::EndedGood => SFX_TALE_END_GOOD,
            Self::EndedIll => SFX_TALE_END_ILL,
        }
    }
}

/// One discovered Tale or Codex lore entry tracked in the Ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaleEntry {
    /// Stable tale or codex key (e.g. `"lantern"`, `"locket"`, `"region:marsh:123"`).
    pub tale_id: String,
    /// Entry heading shown in the Codex/Ledger.
    pub title: String,
    /// Short chronicle summary line.
    pub summary: String,
    /// Region or settlement where this tale was recorded.
    pub region_name: String,
    /// Current status.
    pub status: TaleStatus,
    /// Current progress step (`0..=total_steps`).
    pub step: u8,
    /// Total narrative steps.
    pub total_steps: u8,
    /// Unix timestamp (seconds) when first recorded.
    pub discovered_at: i64,
}

impl TaleEntry {
    fn write_to(&self, w: &mut Writer) {
        w.str(&self.tale_id);
        w.str(&self.title);
        w.str(&self.summary);
        w.str(&self.region_name);
        w.u8(self.status as u8);
        w.u8(self.step);
        w.u8(self.total_steps);
        w.i64(self.discovered_at);
    }

    fn read_from(r: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(Self {
            tale_id: r.str()?,
            title: r.str()?,
            summary: r.str()?,
            region_name: r.str()?,
            status: TaleStatus::from_u8(r.u8()?)?,
            step: r.u8()?,
            total_steps: r.u8()?,
            discovered_at: r.i64()?,
        })
    }
}

// ── Ambient Street Lamps (`lamps`) & Regional Ambience (`ambience`) ──────────────────────────────

/// Settlement acoustic district matching `ambience/CityDistricts.kt::District` verbatim.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AmbienceDistrict {
    /// Open wilderness outside any settlement district.
    #[default]
    None = 0,
    /// Busy market square or row of stalls.
    Market = 1,
    /// Quays, docks, and coastal harbour.
    Harbour = 2,
    /// High battlements, curtain walls, and gatehouses.
    Walls = 3,
    /// Cathedral close, noble quarter, or garden.
    Quiet = 4,
    /// Rural village ground (`capital = false`).
    Village = 5,
    /// Village on market day (`capital = false`).
    VillageMarket = 6,
}

impl AmbienceDistrict {
    /// Strict wire decoding lookup.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::None),
            1 => Ok(Self::Market),
            2 => Ok(Self::Harbour),
            3 => Ok(Self::Walls),
            4 => Ok(Self::Quiet),
            5 => Ok(Self::Village),
            6 => Ok(Self::VillageMarket),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// Street lamp combustion phase matching `lamps/StreetLampBlock.kt` (`LIT` + `SETTLING`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum LampState {
    /// Extinguished and cool (`brightness = 0`).
    #[default]
    Unlit = 0,
    /// Flame just caught (`CATCH_TICKS = 6`, dim while settling).
    Catching = 1,
    /// Steadily burning (`brightness = 15` regular, `10` soul).
    Lit = 2,
    /// Recently snuffed (`DIE_TICKS = 16`, glowing/smoking wick).
    Dying = 3,
}

impl LampState {
    /// Strict wire decoding lookup.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::Unlit),
            1 => Ok(Self::Catching),
            2 => Ok(Self::Lit),
            3 => Ok(Self::Dying),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Block light emission (`0..=15`) matching `StreetLampBlock.kt::brightness` verbatim.
    #[inline]
    #[must_use]
    pub const fn brightness(self, soul: bool) -> u8 {
        match (self, soul) {
            (Self::Lit, false) => 15,
            (Self::Lit, true) => 10,
            (Self::Catching, false) => 9,
            (Self::Catching, true) => 6,
            (Self::Dying, false) => 3,
            (Self::Dying, true) => 2,
            (Self::Unlit, _) => 0,
        }
    }
}

/// Visual & acoustic update for one ambient street lantern (`lamps/`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AmbientLampUpdate {
    /// World block position `[x, y, z]`.
    pub pos: [i32; 3],
    /// True for a soul-fire street lantern.
    pub soul: bool,
    /// Current combustion phase.
    pub state: LampState,
    /// Optional verified SFX key (`"townsfolk.lamp.light"` or `"townsfolk.lamp.hiss"`).
    pub sfx_cue: Option<String>,
}

impl AmbientLampUpdate {
    fn write_to(&self, w: &mut Writer) {
        w.i32(self.pos[0]);
        w.i32(self.pos[1]);
        w.i32(self.pos[2]);
        w.bool(self.soul);
        w.u8(self.state as u8);
        w.opt_str(self.sfx_cue.as_deref());
    }

    fn read_from(r: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(Self {
            pos: [r.i32()?, r.i32()?, r.i32()?],
            soul: r.bool()?,
            state: LampState::from_u8(r.u8()?)?,
            sfx_cue: r.opt_str()?,
        })
    }
}

/// Regional or settlement district ambience cue (`ambience/`).
#[derive(Clone, Debug, PartialEq)]
pub struct AmbientCueEvent {
    /// Active acoustic district.
    pub district: AmbienceDistrict,
    /// True when standing inside a walled Capital.
    pub is_capital: bool,
    /// Surrounding [`RegionKind`].
    pub region_kind: RegionKind,
    /// Verified sound event key from `assets/guildmark/sounds.json`.
    pub sound_event: String,
    /// Playback volume (`0.0..=1.0`).
    pub volume: f32,
    /// Playback pitch multiplier.
    pub pitch: f32,
    /// Optional spatial world position `[x, y, z]` (`None` = unpositioned bed).
    pub pos: Option<[i32; 3]>,
}

impl AmbientCueEvent {
    fn write_to(&self, w: &mut Writer) {
        w.u8(self.district as u8);
        w.bool(self.is_capital);
        w.u8(self.region_kind as u8);
        w.str(&self.sound_event);
        w.f32(self.volume);
        w.f32(self.pitch);
        write_opt_pos3(w, self.pos);
    }

    fn read_from(r: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(Self {
            district: AmbienceDistrict::from_u8(r.u8()?)?,
            is_capital: r.bool()?,
            region_kind: region_kind_from_u8(r.u8()?)?,
            sound_event: r.str()?,
            volume: r.f32()?,
            pitch: r.f32()?,
            pos: read_opt_pos3(r)?,
        })
    }
}

// ── Wire Messages on `CHANNEL_QUEST` (`guildmark:quest`) ─────────────────────────────────────────

/// Client -> Server contract, rank, relic cache, and street-lamp requests on `guildmark:quest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestC2S {
    /// Requests the current procedural Quest Board listings at `(board_id, world_x, world_z)`.
    RequestBoard {
        board_id: i64,
        world_x: i32,
        world_z: i32,
    },
    /// Accepts a listed offer from a Quest Board, optionally sharing with nearby Co-Op party members.
    AcceptContract {
        board_id: i64,
        offer_id: u64,
        share_with_party: bool,
    },
    /// Abandons an active contract.
    AbandonContract { contract_id: u64 },
    /// Turns in a completed contract at a Quest Board to collect rewards.
    TurnInContract { board_id: i64, contract_id: u64 },
    /// Pins or unpins a contract in the compact HUD tracker.
    PinContract { contract_id: u64, pinned: bool },
    /// Requests a full Ledger sync (rank, active contracts, relics, tales).
    RequestLedgerSync,
    /// Opens a sealed Relic Cache of at least `rarity_floor`.
    OpenRelicCache { rarity_floor: RelicRarity },
    /// Lights or snuffs a street lamp block at `pos`.
    ToggleLamp { pos: [i32; 3], lit: bool },
}

impl QuestC2S {
    /// Encodes this message with the canonical Guildmark wire header.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::RequestBoard {
                board_id,
                world_x,
                world_z,
            } => {
                let mut w = Writer::with_header(20);
                w.u8(1);
                w.i64(*board_id);
                w.i32(*world_x);
                w.i32(*world_z);
                w.into_vec()
            }
            Self::AcceptContract {
                board_id,
                offer_id,
                share_with_party,
            } => {
                let mut w = Writer::with_header(20);
                w.u8(2);
                w.i64(*board_id);
                w.u64(*offer_id);
                w.bool(*share_with_party);
                w.into_vec()
            }
            Self::AbandonContract { contract_id } => {
                let mut w = Writer::with_header(12);
                w.u8(3);
                w.u64(*contract_id);
                w.into_vec()
            }
            Self::TurnInContract {
                board_id,
                contract_id,
            } => {
                let mut w = Writer::with_header(20);
                w.u8(4);
                w.i64(*board_id);
                w.u64(*contract_id);
                w.into_vec()
            }
            Self::PinContract {
                contract_id,
                pinned,
            } => {
                let mut w = Writer::with_header(12);
                w.u8(5);
                w.u64(*contract_id);
                w.bool(*pinned);
                w.into_vec()
            }
            Self::RequestLedgerSync => {
                let mut w = Writer::with_header(2);
                w.u8(6);
                w.into_vec()
            }
            Self::OpenRelicCache { rarity_floor } => {
                let mut w = Writer::with_header(4);
                w.u8(7);
                w.u8(rarity_floor.as_u8());
                w.into_vec()
            }
            Self::ToggleLamp { pos, lit } => {
                let mut w = Writer::with_header(16);
                w.u8(8);
                w.i32(pos[0]);
                w.i32(pos[1]);
                w.i32(pos[2]);
                w.bool(*lit);
                w.into_vec()
            }
        }
    }

    /// Decodes a [`QuestC2S`] payload from wire bytes.
    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        match r.u8()? {
            1 => Ok(Self::RequestBoard {
                board_id: r.i64()?,
                world_x: r.i32()?,
                world_z: r.i32()?,
            }),
            2 => Ok(Self::AcceptContract {
                board_id: r.i64()?,
                offer_id: r.u64()?,
                share_with_party: r.bool()?,
            }),
            3 => Ok(Self::AbandonContract {
                contract_id: r.u64()?,
            }),
            4 => Ok(Self::TurnInContract {
                board_id: r.i64()?,
                contract_id: r.u64()?,
            }),
            5 => Ok(Self::PinContract {
                contract_id: r.u64()?,
                pinned: r.bool()?,
            }),
            6 => Ok(Self::RequestLedgerSync),
            7 => Ok(Self::OpenRelicCache {
                rarity_floor: RelicRarity::from_u8(r.u8()?)?,
            }),
            8 => Ok(Self::ToggleLamp {
                pos: [r.i32()?, r.i32()?, r.i32()?],
                lit: r.bool()?,
            }),
            tag => Err(WireError::InvalidTag(tag)),
        }
    }
}

/// Server -> Client authoritative Guild Ranks, Quest Board, Ledger, Relics, Tales, and Ambience
/// updates carried on `guildmark:quest`.
#[derive(Clone, Debug, PartialEq)]
pub enum QuestS2C {
    /// Standalone Guild Rank / XP / Marks balance update.
    RankSync(GuildRankProgress),
    /// Procedural contract listings available on one settlement Quest Board.
    BoardListings {
        board_id: i64,
        board_name: String,
        tier: u8,
        offers: Vec<ContractOffer>,
    },
    /// Full player Ledger snapshot sent on login or explicit sync request.
    LedgerSync {
        rank: GuildRankProgress,
        active: Vec<ActiveContractSummary>,
        relics: Vec<RelicSummary>,
        tales: Vec<TaleEntry>,
    },
    /// Incremental progress or pin update for one active contract.
    ContractUpdated {
        contract: ActiveContractSummary,
        sfx_cue: Option<String>,
        notice: String,
    },
    /// Completed contract payout (sent independently to each rewarded Co-Op participant).
    ContractCompleted {
        payout: ContractRewardPayout,
        rank: GuildRankProgress,
        sfx_cue: String,
    },
    /// Removal of an abandoned or expired contract from the active ledger.
    ContractRemoved {
        contract_id: u64,
        status: ContractStatus,
        reason: String,
    },
    /// Notification of a newly rolled Relic added to the player's collection.
    RelicAwarded {
        relic: RelicSummary,
        sfx_cue: String,
    },
    /// Notification of a discovered or advanced Tale / Codex entry.
    TaleRecorded { tale: TaleEntry, sfx_cue: String },
    /// Batched ambient street-lamp transitions and/or regional district ambience trigger.
    LampAndAmbience {
        lamps: Vec<AmbientLampUpdate>,
        ambience: Option<AmbientCueEvent>,
    },
    /// Validation failure (e.g. rank too low, offer already taken, contract incomplete).
    ActionRejected { message: String, sfx_cue: String },
}

impl QuestS2C {
    /// Encodes this message with the canonical Guildmark wire header.
    #[allow(clippy::too_many_lines)]
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::RankSync(rank) => {
                let mut w = Writer::with_header(32);
                w.u8(1);
                rank.write_to(&mut w);
                w.into_vec()
            }
            Self::BoardListings {
                board_id,
                board_name,
                tier,
                offers,
            } => {
                let count = offers.len().min(MAX_BOARD_OFFERS);
                let mut w = Writer::with_header(32 + board_name.len() + count * 80);
                w.u8(2);
                w.i64(*board_id);
                w.str(board_name);
                w.u8(*tier);
                w.u16(count as u16);
                for offer in &offers[..count] {
                    offer.write_to(&mut w);
                }
                w.into_vec()
            }
            Self::LedgerSync {
                rank,
                active,
                relics,
                tales,
            } => {
                let ac = active.len().min(MAX_ACTIVE_CONTRACTS);
                let rc = relics.len().min(MAX_PLAYER_RELICS);
                let tc = tales.len().min(MAX_DISCOVERED_TALES);
                let mut w = Writer::with_header(48 + ac * 96 + rc * 64 + tc * 64);
                w.u8(3);
                rank.write_to(&mut w);
                w.u16(ac as u16);
                for c in &active[..ac] {
                    c.write_to(&mut w);
                }
                w.u16(rc as u16);
                for relic in &relics[..rc] {
                    relic.write_to(&mut w);
                }
                w.u16(tc as u16);
                for tale in &tales[..tc] {
                    tale.write_to(&mut w);
                }
                w.into_vec()
            }
            Self::ContractUpdated {
                contract,
                sfx_cue,
                notice,
            } => {
                let mut w = Writer::with_header(128 + notice.len());
                w.u8(4);
                contract.write_to(&mut w);
                w.opt_str(sfx_cue.as_deref());
                w.str(notice);
                w.into_vec()
            }
            Self::ContractCompleted {
                payout,
                rank,
                sfx_cue,
            } => {
                let mut w = Writer::with_header(128 + sfx_cue.len());
                w.u8(5);
                payout.write_to(&mut w);
                rank.write_to(&mut w);
                w.str(sfx_cue);
                w.into_vec()
            }
            Self::ContractRemoved {
                contract_id,
                status,
                reason,
            } => {
                let mut w = Writer::with_header(24 + reason.len());
                w.u8(6);
                w.u64(*contract_id);
                w.u8(*status as u8);
                w.str(reason);
                w.into_vec()
            }
            Self::RelicAwarded { relic, sfx_cue } => {
                let mut w = Writer::with_header(96 + sfx_cue.len());
                w.u8(7);
                relic.write_to(&mut w);
                w.str(sfx_cue);
                w.into_vec()
            }
            Self::TaleRecorded { tale, sfx_cue } => {
                let mut w = Writer::with_header(96 + sfx_cue.len());
                w.u8(8);
                tale.write_to(&mut w);
                w.str(sfx_cue);
                w.into_vec()
            }
            Self::LampAndAmbience { lamps, ambience } => {
                let count = lamps.len().min(MAX_LAMP_UPDATES);
                let mut w = Writer::with_header(32 + count * 28);
                w.u8(9);
                w.u16(count as u16);
                for lamp in &lamps[..count] {
                    lamp.write_to(&mut w);
                }
                match ambience {
                    Some(cue) => {
                        w.bool(true);
                        cue.write_to(&mut w);
                    }
                    None => w.bool(false),
                }
                w.into_vec()
            }
            Self::ActionRejected { message, sfx_cue } => {
                let mut w = Writer::with_header(16 + message.len() + sfx_cue.len());
                w.u8(10);
                w.str(message);
                w.str(sfx_cue);
                w.into_vec()
            }
        }
    }

    /// Decodes a [`QuestS2C`] payload from wire bytes.
    #[allow(clippy::too_many_lines)]
    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        match r.u8()? {
            1 => Ok(Self::RankSync(GuildRankProgress::read_from(&mut r)?)),
            2 => {
                let board_id = r.i64()?;
                let board_name = r.str()?;
                let tier = r.u8()?;
                let count = r.u16()? as usize;
                if count > MAX_BOARD_OFFERS {
                    return Err(WireError::LimitExceeded("board_offers"));
                }
                let mut offers = Vec::with_capacity(count);
                for _ in 0..count {
                    offers.push(ContractOffer::read_from(&mut r)?);
                }
                Ok(Self::BoardListings {
                    board_id,
                    board_name,
                    tier,
                    offers,
                })
            }
            3 => {
                let rank = GuildRankProgress::read_from(&mut r)?;
                let ac = r.u16()? as usize;
                if ac > MAX_ACTIVE_CONTRACTS {
                    return Err(WireError::LimitExceeded("active_contracts"));
                }
                let mut active = Vec::with_capacity(ac);
                for _ in 0..ac {
                    active.push(ActiveContractSummary::read_from(&mut r)?);
                }
                let rc = r.u16()? as usize;
                if rc > MAX_PLAYER_RELICS {
                    return Err(WireError::LimitExceeded("player_relics"));
                }
                let mut relics = Vec::with_capacity(rc);
                for _ in 0..rc {
                    relics.push(RelicSummary::read_from(&mut r)?);
                }
                let tc = r.u16()? as usize;
                if tc > MAX_DISCOVERED_TALES {
                    return Err(WireError::LimitExceeded("discovered_tales"));
                }
                let mut tales = Vec::with_capacity(tc);
                for _ in 0..tc {
                    tales.push(TaleEntry::read_from(&mut r)?);
                }
                Ok(Self::LedgerSync {
                    rank,
                    active,
                    relics,
                    tales,
                })
            }
            4 => Ok(Self::ContractUpdated {
                contract: ActiveContractSummary::read_from(&mut r)?,
                sfx_cue: r.opt_str()?,
                notice: r.str()?,
            }),
            5 => Ok(Self::ContractCompleted {
                payout: ContractRewardPayout::read_from(&mut r)?,
                rank: GuildRankProgress::read_from(&mut r)?,
                sfx_cue: r.str()?,
            }),
            6 => Ok(Self::ContractRemoved {
                contract_id: r.u64()?,
                status: ContractStatus::from_u8(r.u8()?)?,
                reason: r.str()?,
            }),
            7 => Ok(Self::RelicAwarded {
                relic: RelicSummary::read_from(&mut r)?,
                sfx_cue: r.str()?,
            }),
            8 => Ok(Self::TaleRecorded {
                tale: TaleEntry::read_from(&mut r)?,
                sfx_cue: r.str()?,
            }),
            9 => {
                let count = r.u16()? as usize;
                if count > MAX_LAMP_UPDATES {
                    return Err(WireError::LimitExceeded("lamp_updates"));
                }
                let mut lamps = Vec::with_capacity(count);
                for _ in 0..count {
                    lamps.push(AmbientLampUpdate::read_from(&mut r)?);
                }
                let ambience = if r.bool()? {
                    Some(AmbientCueEvent::read_from(&mut r)?)
                } else {
                    None
                };
                Ok(Self::LampAndAmbience { lamps, ambience })
            }
            10 => Ok(Self::ActionRejected {
                message: r.str()?,
                sfx_cue: r.str()?,
            }),
            tag => Err(WireError::InvalidTag(tag)),
        }
    }
}

// ── Watercolour Parchment World Map (`CHANNEL_WORLD_MAP`) ────────────────────────────────────────

/// Marker category rendered on the Watercolour Parchment World Map (`M`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PinKind {
    /// Kindled Wardfire fast-travel shrine.
    Wardfire = 1,
    /// Walled Capital city.
    Capital = 2,
    /// Settlement or village Quest Board.
    Village = 3,
    /// Active contract destination waypoint.
    Contract = 4,
    /// Unrecovered Death Purse marker.
    Purse = 5,
    /// Player-placed custom parchment pin.
    Custom = 6,
    /// Live player / Co-Op party member position.
    Player = 7,
}

impl PinKind {
    /// Strict wire decoding lookup.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Wardfire),
            2 => Ok(Self::Capital),
            3 => Ok(Self::Village),
            4 => Ok(Self::Contract),
            5 => Ok(Self::Purse),
            6 => Ok(Self::Custom),
            7 => Ok(Self::Player),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Default tint RGB (`0xRRGGBB`) for this pin category.
    #[inline]
    #[must_use]
    pub const fn default_color_rgb(self) -> u32 {
        match self {
            Self::Wardfire => 0x64_B8_E8,
            Self::Capital => 0xC8_96_1E,
            Self::Village => 0xE0_B0_4A,
            Self::Contract => 0xD0_50_3C,
            Self::Purse => 0xE8_C2_58,
            Self::Custom => PIN_COLOR_PALETTE[0],
            Self::Player => 0x6D_B6_5A,
        }
    }
}

/// One pin displayed on the Watercolour Parchment World Map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapPin {
    /// Persistent pin identifier (`map_pins.pin_id`).
    pub pin_id: u64,
    /// Pin icon category.
    pub kind: PinKind,
    /// World block X coordinate.
    pub x: i32,
    /// World block Z coordinate.
    pub z: i32,
    /// RGB tint (`0xRRGGBB`).
    pub color_rgb: u32,
    /// Pin label shown on hover or map lettering.
    pub label: String,
    /// True when shared across the whole Chronicle in Co-Op.
    pub shared: bool,
    /// Optional owning player UUID (`None` for world landmarks).
    pub owner_uuid: Option<String>,
}

impl MapPin {
    fn write_to(&self, w: &mut Writer) {
        w.u64(self.pin_id);
        w.u8(self.kind as u8);
        w.i32(self.x);
        w.i32(self.z);
        w.u32(self.color_rgb);
        w.str(&self.label);
        w.bool(self.shared);
        w.opt_str(self.owner_uuid.as_deref());
    }

    fn read_from(r: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(Self {
            pin_id: r.u64()?,
            kind: PinKind::from_u8(r.u8()?)?,
            x: r.i32()?,
            z: r.i32()?,
            color_rgb: r.u32()?,
            label: r.str()?,
            shared: r.bool()?,
            owner_uuid: r.opt_str()?,
        })
    }
}

/// One `256 x 256` block fog-of-war tile on the shared Chronicle Parchment Map.
///
/// `reveal_mask` stores an `8 x 8` bitmask (`bit = cell_z * 8 + cell_x`), where each bit
/// represents one `32 x 32` block exploration patch matching `RegionMap.kt::STEP`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FogTileCoord {
    /// Tile X index (`x.div_euclid(FOG_TILE_BLOCKS)`).
    pub tile_x: i32,
    /// Tile Z index (`z.div_euclid(FOG_TILE_BLOCKS)`).
    pub tile_z: i32,
    /// `8 x 8` revealed sub-cell bitmask (`u64::MAX` = fully charted).
    pub reveal_mask: u64,
    /// Dominant [`RegionKind`] wash ink for this tile.
    pub dominant_kind: RegionKind,
    /// Mean surface elevation for subtle parchment relief shading.
    pub avg_height: i16,
}

impl FogTileCoord {
    /// Computes the `(tile_x, tile_z, sub_bit_index)` addressing a world `(x, z)` block.
    #[inline]
    #[must_use]
    pub const fn cell_coords(x: i32, z: i32) -> (i32, i32, u32) {
        let tile_x = x.div_euclid(FOG_TILE_BLOCKS);
        let tile_z = z.div_euclid(FOG_TILE_BLOCKS);
        let local_x = x.rem_euclid(FOG_TILE_BLOCKS) / FOG_CELL_BLOCKS;
        let local_z = z.rem_euclid(FOG_TILE_BLOCKS) / FOG_CELL_BLOCKS;
        let bit = (local_z * FOG_CELLS_PER_SIDE + local_x) as u32;
        (tile_x, tile_z, bit)
    }

    /// Returns whether the sub-cell bit (`0..64`) is revealed.
    #[inline]
    #[must_use]
    pub const fn is_bit_revealed(&self, bit: u32) -> bool {
        bit < 64 && (self.reveal_mask & (1u64 << bit)) != 0
    }

    /// Fraction (`0.0..=1.0`) of this tile's `64` patches currently revealed.
    #[inline]
    #[must_use]
    pub fn revealed_fraction(&self) -> f32 {
        self.reveal_mask.count_ones() as f32 / 64.0
    }

    fn write_to(&self, w: &mut Writer) {
        w.i32(self.tile_x);
        w.i32(self.tile_z);
        w.u64(self.reveal_mask);
        w.u8(self.dominant_kind as u8);
        w.u16(self.avg_height as u16);
    }

    fn read_from(r: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(Self {
            tile_x: r.i32()?,
            tile_z: r.i32()?,
            reveal_mask: r.u64()?,
            dominant_kind: region_kind_from_u8(r.u8()?)?,
            avg_height: r.u16()? as i16,
        })
    }
}

/// One named Region discovered in the Chronicle and lettered onto the parchment World Map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredRegionSummary {
    /// Deterministic Chronicle region ID.
    pub region_id: i64,
    /// Region biome/geology archetype.
    pub kind: RegionKind,
    /// Procedural carved-capital name (e.g. `"The Drowned Fens"`).
    pub name: String,
    /// Subtitle (e.g. `"Rotting Marsh"`).
    pub subtitle: String,
    /// World X coordinate where the region's carved label sits.
    pub label_x: i32,
    /// World Z coordinate where the region's carved label sits.
    pub label_z: i32,
    /// Watercolour map ink RGB (`RegionKind::map_ink`).
    pub map_ink_rgb: u32,
    /// Username or UUID of the adventurer who first charted this region.
    pub discovered_by: String,
    /// Unix timestamp (seconds) of first discovery.
    pub discovered_at: i64,
}

impl DiscoveredRegionSummary {
    fn write_to(&self, w: &mut Writer) {
        w.i64(self.region_id);
        w.u8(self.kind as u8);
        w.str(&self.name);
        w.str(&self.subtitle);
        w.i32(self.label_x);
        w.i32(self.label_z);
        w.u32(self.map_ink_rgb);
        w.str(&self.discovered_by);
        w.i64(self.discovered_at);
    }

    fn read_from(r: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(Self {
            region_id: r.i64()?,
            kind: region_kind_from_u8(r.u8()?)?,
            name: r.str()?,
            subtitle: r.str()?,
            label_x: r.i32()?,
            label_z: r.i32()?,
            map_ink_rgb: r.u32()?,
            discovered_by: r.str()?,
            discovered_at: r.i64()?,
        })
    }
}

/// Client -> Server Parchment World Map requests carried on `guildmark:world_map`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorldMapC2S {
    /// Requests the complete shared Chronicle fog tiles, discovered regions, and visible pins.
    RequestFullSync,
    /// Places a new personal or Chronicle-shared map pin.
    PlacePin {
        kind: PinKind,
        x: i32,
        z: i32,
        color_rgb: u32,
        label: String,
        shared: bool,
    },
    /// Removes an existing pin by ID.
    RemovePin { pin_id: u64 },
    /// Renames an existing pin.
    RenamePin { pin_id: u64, label: String },
    /// Notifies the server that the player opened or closed the Parchment Map (`M`).
    SetMapOpen { open: bool },
}

impl WorldMapC2S {
    /// Encodes this message with the canonical Guildmark wire header.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::RequestFullSync => {
                let mut w = Writer::with_header(2);
                w.u8(1);
                w.into_vec()
            }
            Self::PlacePin {
                kind,
                x,
                z,
                color_rgb,
                label,
                shared,
            } => {
                let mut w = Writer::with_header(24 + label.len());
                w.u8(2);
                w.u8(*kind as u8);
                w.i32(*x);
                w.i32(*z);
                w.u32(*color_rgb);
                w.str(label);
                w.bool(*shared);
                w.into_vec()
            }
            Self::RemovePin { pin_id } => {
                let mut w = Writer::with_header(12);
                w.u8(3);
                w.u64(*pin_id);
                w.into_vec()
            }
            Self::RenamePin { pin_id, label } => {
                let mut w = Writer::with_header(16 + label.len());
                w.u8(4);
                w.u64(*pin_id);
                w.str(label);
                w.into_vec()
            }
            Self::SetMapOpen { open } => {
                let mut w = Writer::with_header(4);
                w.u8(5);
                w.bool(*open);
                w.into_vec()
            }
        }
    }

    /// Decodes a [`WorldMapC2S`] payload from wire bytes.
    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        match r.u8()? {
            1 => Ok(Self::RequestFullSync),
            2 => Ok(Self::PlacePin {
                kind: PinKind::from_u8(r.u8()?)?,
                x: r.i32()?,
                z: r.i32()?,
                color_rgb: r.u32()?,
                label: r.str()?,
                shared: r.bool()?,
            }),
            3 => Ok(Self::RemovePin { pin_id: r.u64()? }),
            4 => Ok(Self::RenamePin {
                pin_id: r.u64()?,
                label: r.str()?,
            }),
            5 => Ok(Self::SetMapOpen { open: r.bool()? }),
            tag => Err(WireError::InvalidTag(tag)),
        }
    }
}

/// Server -> Client Parchment World Map updates carried on `guildmark:world_map`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorldMapS2C {
    /// Complete shared Chronicle map state sent on login or explicit sync.
    FullSync {
        regions: Vec<DiscoveredRegionSummary>,
        fog_tiles: Vec<FogTileCoord>,
        pins: Vec<MapPin>,
    },
    /// Incremental watercolour fog-of-war reveal (and optional first-time Region discovery).
    FogRevealed {
        tiles: Vec<FogTileCoord>,
        newly_discovered_region: Option<DiscoveredRegionSummary>,
        sfx_cue: Option<String>,
    },
    /// Pin added or updated on the map.
    PinAdded {
        pin: MapPin,
        sfx_cue: Option<String>,
    },
    /// Pin removed from the map.
    PinRemoved { pin_id: u64 },
    /// Live Co-Op party/player marker coordinates refreshed periodically.
    PlayerPinsUpdated { players: Vec<MapPin> },
}

impl WorldMapS2C {
    /// Encodes this message with the canonical Guildmark wire header.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::FullSync {
                regions,
                fog_tiles,
                pins,
            } => {
                let rc = regions.len().min(MAX_DISCOVERED_REGIONS);
                let fc = fog_tiles.len().min(MAX_FOG_TILES);
                let pc = pins.len().min(MAX_MAP_PINS);
                let mut w = Writer::with_header(24 + rc * 64 + fc * 20 + pc * 40);
                w.u8(1);
                w.u16(rc as u16);
                for reg in &regions[..rc] {
                    reg.write_to(&mut w);
                }
                w.u16(fc as u16);
                for tile in &fog_tiles[..fc] {
                    tile.write_to(&mut w);
                }
                w.u16(pc as u16);
                for pin in &pins[..pc] {
                    pin.write_to(&mut w);
                }
                w.into_vec()
            }
            Self::FogRevealed {
                tiles,
                newly_discovered_region,
                sfx_cue,
            } => {
                let fc = tiles.len().min(MAX_FOG_TILES);
                let mut w = Writer::with_header(32 + fc * 20);
                w.u8(2);
                w.u16(fc as u16);
                for tile in &tiles[..fc] {
                    tile.write_to(&mut w);
                }
                match newly_discovered_region {
                    Some(reg) => {
                        w.bool(true);
                        reg.write_to(&mut w);
                    }
                    None => w.bool(false),
                }
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
            Self::PinAdded { pin, sfx_cue } => {
                let mut w = Writer::with_header(64);
                w.u8(3);
                pin.write_to(&mut w);
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
            Self::PinRemoved { pin_id } => {
                let mut w = Writer::with_header(12);
                w.u8(4);
                w.u64(*pin_id);
                w.into_vec()
            }
            Self::PlayerPinsUpdated { players } => {
                let pc = players.len().min(MAX_PLAYER_PINS);
                let mut w = Writer::with_header(16 + pc * 40);
                w.u8(5);
                w.u16(pc as u16);
                for pin in &players[..pc] {
                    pin.write_to(&mut w);
                }
                w.into_vec()
            }
        }
    }

    /// Decodes a [`WorldMapS2C`] payload from wire bytes.
    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        match r.u8()? {
            1 => {
                let rc = r.u16()? as usize;
                if rc > MAX_DISCOVERED_REGIONS {
                    return Err(WireError::LimitExceeded("discovered_regions"));
                }
                let mut regions = Vec::with_capacity(rc);
                for _ in 0..rc {
                    regions.push(DiscoveredRegionSummary::read_from(&mut r)?);
                }
                let fc = r.u16()? as usize;
                if fc > MAX_FOG_TILES {
                    return Err(WireError::LimitExceeded("fog_tiles"));
                }
                let mut fog_tiles = Vec::with_capacity(fc);
                for _ in 0..fc {
                    fog_tiles.push(FogTileCoord::read_from(&mut r)?);
                }
                let pc = r.u16()? as usize;
                if pc > MAX_MAP_PINS {
                    return Err(WireError::LimitExceeded("map_pins"));
                }
                let mut pins = Vec::with_capacity(pc);
                for _ in 0..pc {
                    pins.push(MapPin::read_from(&mut r)?);
                }
                Ok(Self::FullSync {
                    regions,
                    fog_tiles,
                    pins,
                })
            }
            2 => {
                let fc = r.u16()? as usize;
                if fc > MAX_FOG_TILES {
                    return Err(WireError::LimitExceeded("fog_tiles"));
                }
                let mut tiles = Vec::with_capacity(fc);
                for _ in 0..fc {
                    tiles.push(FogTileCoord::read_from(&mut r)?);
                }
                let newly_discovered_region = if r.bool()? {
                    Some(DiscoveredRegionSummary::read_from(&mut r)?)
                } else {
                    None
                };
                let sfx_cue = r.opt_str()?;
                Ok(Self::FogRevealed {
                    tiles,
                    newly_discovered_region,
                    sfx_cue,
                })
            }
            3 => Ok(Self::PinAdded {
                pin: MapPin::read_from(&mut r)?,
                sfx_cue: r.opt_str()?,
            }),
            4 => Ok(Self::PinRemoved { pin_id: r.u64()? }),
            5 => {
                let pc = r.u16()? as usize;
                if pc > MAX_PLAYER_PINS {
                    return Err(WireError::LimitExceeded("player_pins"));
                }
                let mut players = Vec::with_capacity(pc);
                for _ in 0..pc {
                    players.push(MapPin::read_from(&mut r)?);
                }
                Ok(Self::PlayerPinsUpdated { players })
            }
            tag => Err(WireError::InvalidTag(tag)),
        }
    }
}

fn write_opt_pos3(w: &mut Writer, pos: Option<[i32; 3]>) {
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

fn read_opt_pos3(r: &mut Reader<'_>) -> Result<Option<[i32; 3]>, WireError> {
    if r.bool()? {
        Ok(Some([r.i32()?, r.i32()?, r.i32()?]))
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_quest_c2s_variants() {
        let c2s_cases = vec![
            QuestC2S::RequestBoard {
                board_id: 77,
                world_x: -320,
                world_z: 1640,
            },
            QuestC2S::AcceptContract {
                board_id: 77,
                offer_id: 1001,
                share_with_party: true,
            },
            QuestC2S::AbandonContract { contract_id: 42 },
            QuestC2S::TurnInContract {
                board_id: 77,
                contract_id: 42,
            },
            QuestC2S::PinContract {
                contract_id: 42,
                pinned: true,
            },
            QuestC2S::RequestLedgerSync,
            QuestC2S::OpenRelicCache {
                rarity_floor: RelicRarity::Rare,
            },
            QuestC2S::ToggleLamp {
                pos: [12, 74, -88],
                lit: true,
            },
        ];
        for msg in c2s_cases {
            assert_eq!(QuestC2S::decode(&msg.encode()), Ok(msg));
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn roundtrip_quest_s2c_variants() {

        let rank = GuildRankProgress {
            level: 6,
            xp: 120,
            rank: AdventurerRank::D,
            completed_contracts: 9,
            guild_marks: 340,
        };
        let offer = ContractOffer {
            offer_id: 1001,
            board_id: 77,
            kind: ContractKind::Bounty,
            rank: AdventurerRank::D,
            is_trial: false,
            poster: "Maren the Weaponsmith".into(),
            title: "Wanted: Red-Cloak Captain".into(),
            target_key: "guildmark:outlaw".into(),
            required_count: 1,
            reward_marks: 28,
            reward_xp: 280,
            deadline_days: 3,
            story_key: "quest.guildmark.story.bounty.0".into(),
            destination: Some([420, 82, -190]),
        };
        let active = ActiveContractSummary {
            contract_id: 42,
            offer_id: 1001,
            board_id: 77,
            kind: ContractKind::Hunt,
            rank: AdventurerRank::E,
            is_trial: false,
            status: ContractStatus::Active,
            poster: "Tobin the Villager".into(),
            title: "Hunt 6 Zombies".into(),
            target_key: "minecraft:zombie".into(),
            progress: 4,
            required_count: 6,
            reward_marks: 14,
            reward_xp: 140,
            deadline_tick: 72_000,
            destination: None,
            story_key: "quest.guildmark.story.village.hunt.0".into(),
            pinned: true,
            shared_party: true,
            participant_count: 2,
        };
        let relic = RelicSummary {
            id: RelicId::new(9001),
            base_item_key: "minecraft:diamond_sword".into(),
            display_name: "Oathkeeper".into(),
            rarity: RelicRarity::Legendary,
            affixes: vec![
                RelicAffix::Lifesteal,
                RelicAffix::Execute,
                RelicAffix::Keen,
                RelicAffix::Quick,
            ],
            enchant_level: 30,
            source_table: "guildmark:inject/weapons_rich".into(),
        };
        let tale = TaleEntry {
            tale_id: "lantern".into(),
            title: "The Dusk Lamplighter".into(),
            summary: "Walked the watchman's evening round.".into(),
            region_name: "Ambervale".into(),
            status: TaleStatus::EndedGood,
            step: 3,
            total_steps: 3,
            discovered_at: 1_730_000_000,
        };

        let s2c_cases = vec![
            QuestS2C::RankSync(rank),
            QuestS2C::BoardListings {
                board_id: 77,
                board_name: "Oakridge Board".into(),
                tier: 2,
                offers: vec![offer],
            },
            QuestS2C::LedgerSync {
                rank,
                active: vec![active.clone()],
                relics: vec![relic.clone()],
                tales: vec![tale.clone()],
            },
            QuestS2C::ContractUpdated {
                contract: active,
                sfx_cue: Some(SFX_UI_SEAL.into()),
                notice: "4 / 6 Zombies slain".into(),
            },
            QuestS2C::ContractCompleted {
                payout: ContractRewardPayout {
                    contract_id: 42,
                    marks_awarded: 14,
                    xp_awarded: 140,
                    new_rank: AdventurerRank::D,
                    promoted: true,
                    relic_reward: Some(relic.clone()),
                    party_shared: true,
                },
                rank,
                sfx_cue: SFX_UI_FOE_VANQUISHED.into(),
            },
            QuestS2C::ContractRemoved {
                contract_id: 42,
                status: ContractStatus::Abandoned,
                reason: "Contract abandoned".into(),
            },
            QuestS2C::RelicAwarded {
                relic,
                sfx_cue: SFX_UI_DISCOVER.into(),
            },
            QuestS2C::TaleRecorded {
                tale,
                sfx_cue: SFX_TALE_END_GOOD.into(),
            },
            QuestS2C::LampAndAmbience {
                lamps: vec![AmbientLampUpdate {
                    pos: [10, 72, -14],
                    soul: false,
                    state: LampState::Catching,
                    sfx_cue: Some(SFX_LAMP_LIGHT.into()),
                }],
                ambience: Some(AmbientCueEvent {
                    district: AmbienceDistrict::Harbour,
                    is_capital: true,
                    region_kind: RegionKind::Sea,
                    sound_event: SFX_AMB_HARBOUR_WATER.into(),
                    volume: 0.75,
                    pitch: 1.0,
                    pos: Some([10, 65, -20]),
                }),
            },
            QuestS2C::ActionRejected {
                message: "Requires Rank C".into(),
                sfx_cue: SFX_UI_DEATH_TOLL.into(),
            },
        ];

        for msg in s2c_cases {
            assert_eq!(QuestS2C::decode(&msg.encode()), Ok(msg));
        }
    }

    #[test]
    fn roundtrip_world_map_c2s_and_s2c_variants() {
        let c2s_cases = vec![
            WorldMapC2S::RequestFullSync,
            WorldMapC2S::PlacePin {
                kind: PinKind::Custom,
                x: 240,
                z: -512,
                color_rgb: PIN_COLOR_PALETTE[1],
                label: "Iron Cavern".into(),
                shared: true,
            },
            WorldMapC2S::RemovePin { pin_id: 19 },
            WorldMapC2S::RenamePin {
                pin_id: 19,
                label: "Cleared Cavern".into(),
            },
            WorldMapC2S::SetMapOpen { open: true },
        ];
        for msg in c2s_cases {
            assert_eq!(WorldMapC2S::decode(&msg.encode()), Ok(msg));
        }

        let region = DiscoveredRegionSummary {
            region_id: 8001,
            kind: RegionKind::Marsh,
            name: "The Drowned Fens".into(),
            subtitle: "Rotting Marsh".into(),
            label_x: 1620,
            label_z: -480,
            map_ink_rgb: RegionKind::Marsh.map_ink(),
            discovered_by: "Alice".into(),
            discovered_at: 1_730_000_010,
        };
        let tile = FogTileCoord {
            tile_x: 6,
            tile_z: -2,
            reveal_mask: 0x00FF_00FF_0000_FFFF,
            dominant_kind: RegionKind::Marsh,
            avg_height: 67,
        };
        let pin = MapPin {
            pin_id: 5,
            kind: PinKind::Wardfire,
            x: 1600,
            z: -450,
            color_rgb: PinKind::Wardfire.default_color_rgb(),
            label: "Fenwatch Shrine".into(),
            shared: true,
            owner_uuid: None,
        };

        let s2c_cases = vec![
            WorldMapS2C::FullSync {
                regions: vec![region.clone()],
                fog_tiles: vec![tile],
                pins: vec![pin.clone()],
            },
            WorldMapS2C::FogRevealed {
                tiles: vec![tile],
                newly_discovered_region: Some(region),
                sfx_cue: Some(SFX_UI_DISCOVER.into()),
            },
            WorldMapS2C::PinAdded {
                pin: pin.clone(),
                sfx_cue: Some(SFX_UI_SELECT.into()),
            },
            WorldMapS2C::PinRemoved { pin_id: 5 },
            WorldMapS2C::PlayerPinsUpdated { players: vec![pin] },
        ];
        for msg in s2c_cases {
            assert_eq!(WorldMapS2C::decode(&msg.encode()), Ok(msg));
        }
    }

    #[test]
    fn adventurer_rank_and_lamp_oracle_constants() {
        assert_eq!(AdventurerRank::F.min_level(), 1);
        assert_eq!(AdventurerRank::S.min_level(), 26);
        assert_eq!(GuildRankProgress::xp_to_next(1), 75);
        assert_eq!(GuildRankProgress::xp_to_next(10), 300);

        let gp = GuildRankProgress {
            level: 3,
            xp: 0,
            rank: AdventurerRank::F,
            completed_contracts: 0,
            guild_marks: 0,
        };
        assert_eq!(gp.trial_ready(), Some(AdventurerRank::E));

        assert_eq!(LampState::Lit.brightness(false), 15);
        assert_eq!(LampState::Lit.brightness(true), 10);
        assert_eq!(LampState::Catching.brightness(false), 9);
        assert_eq!(LampState::Dying.brightness(true), 2);
        assert_eq!(LampState::Unlit.brightness(false), 0);

        let (tx, tz, bit) = FogTileCoord::cell_coords(-1, -1);
        assert_eq!((tx, tz, bit), (-1, -1, 63));
    }
}
