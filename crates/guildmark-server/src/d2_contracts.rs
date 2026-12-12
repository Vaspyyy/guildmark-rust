//! Authoritative Slice D2 runtime for Guild Ranks, Quest Boards, Procedural Contracts,
//! Co-Op 128-Block Shared Progress & Independent Per-Player Payouts, Relics & Loot Modifiers,
//! Tales/Codex, Ambient Street Lamps, Regional Ambience, and the Shared Watercolour Parchment
//! World Map (`guildmark-server`).
//!
//! Ported from the frozen Guildmark Kotlin oracle (`guild/`, `quest/`, `atlas/`, `region/`,
//! `loot/`, `tales/`, `lamps/`, `ambience/`) and backed by real JSON data in
//! `data/guildmark/{quest_pool,loot_modifiers}/` plus idempotent SQLite schema [`MIGRATION_V0003_SQL`].

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use guildmark_protocol::d2_contracts::{
    ActiveContractSummary, AdventurerRank, AmbienceDistrict, AmbientCueEvent, AmbientLampUpdate,
    ContractKind, ContractOffer, ContractRewardPayout, ContractStatus, DiscoveredRegionSummary,
    FOG_CELL_BLOCKS, FogTileCoord, GuildRankProgress, LampState, MAX_GUILD_LEVEL,
    MapPin, PinKind, QuestS2C, RelicAffix, RelicId, RelicRarity, RelicSummary, SFX_AMB_BELL_GREAT,
    SFX_AMB_BELL_TOWN, SFX_AMB_CROWD_DAY, SFX_AMB_CROWD_LIGHT, SFX_AMB_HARBOUR_WATER,
    SFX_AMB_VILLAGE_DAY, SFX_AMB_VILLAGE_MARKET, SFX_AMB_VILLAGE_NIGHT, SFX_AMB_WIND_WALLS,
    SFX_LAMP_HISS, SFX_LAMP_LIGHT, SFX_MARKS_RECOVER, SFX_UI_DEATH_TOLL,
    SFX_UI_DISCOVER, SFX_UI_FOE_VANQUISHED, SFX_UI_SEAL, SFX_UI_SELECT, TaleEntry, TaleStatus,
    WorldMapS2C, XP_PER_GUILD_MARK,
};
use guildmark_world::{RegionKind, region_subtitle};
use rusqlite::{Connection, params};

/// Canonical migration name for Slice D2 Chronicle persistence.
pub const MIGRATION_V0003_NAME: &str = "V0003__slice_d2_contracts_atlas";

/// Forward-only, idempotent SQLite DDL (`V0003`) for Guild Ranks, Contracts, Participants,
/// Shared Parchment World Map Discovery & Fog-of-War, Pins, Relics, and Tales.
pub const MIGRATION_V0003_SQL: &str = r"
CREATE TABLE IF NOT EXISTS guild_ranks (
    uuid                TEXT PRIMARY KEY,
    level               INTEGER NOT NULL DEFAULT 1,
    xp                  INTEGER NOT NULL DEFAULT 0,
    adventurer_rank     INTEGER NOT NULL DEFAULT 0,
    completed_contracts INTEGER NOT NULL DEFAULT 0,
    guild_marks         INTEGER NOT NULL DEFAULT 0,
    updated_at          INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS active_contracts (
    contract_id    INTEGER PRIMARY KEY,
    offer_id       INTEGER NOT NULL,
    board_id       INTEGER NOT NULL,
    owner_uuid     TEXT NOT NULL,
    kind           TEXT NOT NULL,
    rank           INTEGER NOT NULL DEFAULT 0,
    is_trial       INTEGER NOT NULL DEFAULT 0,
    status         TEXT NOT NULL,
    poster         TEXT NOT NULL,
    title          TEXT NOT NULL,
    target_key     TEXT NOT NULL,
    progress       INTEGER NOT NULL DEFAULT 0,
    required_count INTEGER NOT NULL,
    reward_marks   INTEGER NOT NULL,
    reward_xp      INTEGER NOT NULL,
    deadline_tick  INTEGER NOT NULL,
    dest_x         INTEGER,
    dest_y         INTEGER,
    dest_z         INTEGER,
    story_key      TEXT NOT NULL DEFAULT '',
    pinned         INTEGER NOT NULL DEFAULT 0,
    shared_party   INTEGER NOT NULL DEFAULT 0,
    updated_at     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS contract_participants (
    contract_id INTEGER NOT NULL,
    player_uuid TEXT NOT NULL,
    joined_at   INTEGER NOT NULL,
    rewarded    INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (contract_id, player_uuid)
);

CREATE TABLE IF NOT EXISTS discovered_regions (
    region_id     INTEGER PRIMARY KEY,
    kind          TEXT NOT NULL,
    name          TEXT NOT NULL,
    subtitle      TEXT NOT NULL,
    label_x       INTEGER NOT NULL,
    label_z       INTEGER NOT NULL,
    discovered_by TEXT NOT NULL,
    discovered_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS map_fog_tiles (
    tile_x        INTEGER NOT NULL,
    tile_z        INTEGER NOT NULL,
    reveal_mask   INTEGER NOT NULL,
    dominant_kind TEXT NOT NULL,
    avg_height    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    PRIMARY KEY (tile_x, tile_z)
);

CREATE TABLE IF NOT EXISTS map_pins (
    pin_id     INTEGER PRIMARY KEY,
    kind       INTEGER NOT NULL,
    x          INTEGER NOT NULL,
    z          INTEGER NOT NULL,
    color_rgb  INTEGER NOT NULL,
    label      TEXT NOT NULL,
    shared     INTEGER NOT NULL DEFAULT 0,
    owner_uuid TEXT,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS player_relics (
    relic_id      INTEGER PRIMARY KEY,
    owner_uuid    TEXT NOT NULL,
    base_item_key TEXT NOT NULL,
    display_name  TEXT NOT NULL,
    rarity        INTEGER NOT NULL,
    affixes_csv   TEXT NOT NULL,
    enchant_level INTEGER NOT NULL,
    source_table  TEXT NOT NULL,
    obtained_at   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS discovered_tales (
    tale_id       TEXT NOT NULL,
    owner_uuid    TEXT NOT NULL,
    title         TEXT NOT NULL,
    summary       TEXT NOT NULL,
    region_name   TEXT NOT NULL,
    status        INTEGER NOT NULL,
    step          INTEGER NOT NULL,
    total_steps   INTEGER NOT NULL,
    discovered_at INTEGER NOT NULL,
    PRIMARY KEY (tale_id, owner_uuid)
);

CREATE INDEX IF NOT EXISTS idx_active_contracts_owner ON active_contracts (owner_uuid);
CREATE INDEX IF NOT EXISTS idx_contract_participants_player ON contract_participants (player_uuid);
CREATE INDEX IF NOT EXISTS idx_player_relics_owner ON player_relics (owner_uuid);
CREATE INDEX IF NOT EXISTS idx_map_pins_owner ON map_pins (owner_uuid);
";

/// Co-Op contract objective-sharing and party payout proximity radius in blocks (Guildmark Fusion spec).
pub const COOP_CONTRACT_SHARE_RADIUS: f64 = 128.0;

/// Squared Co-Op sharing distance (`128^2 = 16,384` blocks squared).
pub const COOP_CONTRACT_SHARE_RADIUS_SQ: f64 =
    COOP_CONTRACT_SHARE_RADIUS * COOP_CONTRACT_SHARE_RADIUS;

/// In-game ticks per Minecraft day (`ContractState.kt::TICKS_PER_DAY`).
pub const TICKS_PER_DAY: i64 = 24_000;

/// Distance step per Quest Board progression tier (`QuestGenerator.kt::BLOCKS_PER_TIER`).
pub const BLOCKS_PER_TIER: f64 = 1500.0;

/// Base flat Guild Marks added to every generated contract (`QuestGenerator.kt::BASE_REWARD`).
pub const CONTRACT_BASE_REWARD: u32 = 2;

/// Ticks a freshly lit street lamp spends catching flame (`StreetLampBlock.kt::CATCH_TICKS`).
pub const LAMP_CATCH_TICKS: u16 = 6;

/// Ticks a freshly snuffed street lamp spends smoking (`StreetLampBlock.kt::DIE_TICKS`).
pub const LAMP_DIE_TICKS: u16 = 16;

/// Default development path to Guildmark's frozen `src/main/resources` data corpus.
pub const DEFAULT_DEV_RESOURCES_DIR: &str = "/home/ransom/Projekte/Guildmark/src/main/resources";

/// Environment variable overriding the Guildmark `src/main/resources` corpus directory.
pub const ENV_ASSETS_DIR: &str = "GUILDMARK_ASSETS_DIR";

/// Canonical poster first names ported verbatim from `QuestGenerator.kt::NAMES`.
const POSTER_NAMES: [&str; 30] = [
    "Maren", "Tobin", "Elsbeth", "Garrick", "Wren", "Osric", "Hilde", "Bram", "Isolde", "Pell",
    "Aldo", "Brigid", "Cedric", "Dagny", "Edwin", "Freya", "Gunnar", "Halla", "Ivo", "Jorun",
    "Kestrel", "Linnea", "Magnus", "Nell", "Odo", "Petra", "Quill", "Rosalind", "Sten", "Tilda",
];

const LEGENDARY_WEAPON_NAMES: [&str; 6] = [
    "Oathkeeper",
    "Dawnbreaker",
    "Ledgerbane",
    "Maren's Promise",
    "The Last Bell",
    "Crownsplitter",
];

const LEGENDARY_ARMOR_NAMES: [&str; 4] = [
    "Aegis of Aldric",
    "Senna's Grace",
    "Brannoch's Bulwark",
    "Ivo's Stride",
];

const EPIC_SUFFIXES: [&str; 5] = [
    "of the Wardens",
    "of the Old Guild",
    "of the Seven Bells",
    "of the Long Night",
    "of the Hollow Court",
];

const WEAPONS_COMMON: [&str; 4] = [
    "minecraft:iron_sword",
    "minecraft:iron_axe",
    "minecraft:bow",
    "minecraft:crossbow",
];
const WEAPONS_RARE: [&str; 5] = [
    "minecraft:diamond_sword",
    "minecraft:diamond_axe",
    "minecraft:bow",
    "minecraft:crossbow",
    "minecraft:trident",
];
const WEAPONS_EPIC: [&str; 6] = [
    "minecraft:diamond_sword",
    "minecraft:diamond_axe",
    "minecraft:bow",
    "minecraft:crossbow",
    "minecraft:trident",
    "minecraft:mace",
];
const WEAPONS_LEGENDARY: [&str; 6] = [
    "minecraft:netherite_sword",
    "minecraft:netherite_axe",
    "minecraft:bow",
    "minecraft:crossbow",
    "minecraft:trident",
    "minecraft:mace",
];
const ARMOR_COMMON: [&str; 8] = [
    "minecraft:iron_helmet",
    "minecraft:iron_chestplate",
    "minecraft:iron_leggings",
    "minecraft:iron_boots",
    "minecraft:chainmail_helmet",
    "minecraft:chainmail_chestplate",
    "minecraft:chainmail_leggings",
    "minecraft:chainmail_boots",
];
const ARMOR_DIAMOND: [&str; 4] = [
    "minecraft:diamond_helmet",
    "minecraft:diamond_chestplate",
    "minecraft:diamond_leggings",
    "minecraft:diamond_boots",
];
const ARMOR_NETHERITE: [&str; 4] = [
    "minecraft:netherite_helmet",
    "minecraft:netherite_chestplate",
    "minecraft:netherite_leggings",
    "minecraft:netherite_boots",
];

// ── Real `quest_pool/` & `loot_modifiers/` Catalog ───────────────────────────────────────────────

/// One procedural contract template parsed from `data/guildmark/quest_pool/*.json`.
#[derive(Clone, Debug, PartialEq)]
pub struct QuestPoolTemplate {
    /// Source JSON file stem (e.g. `"village"`, `"armorer"`, `"cartographer"`).
    pub pool_name: String,
    /// Optional villager profession IDs eligible to post this job (empty = any villager).
    pub professions: Vec<String>,
    /// Contract objective archetype.
    pub kind: ContractKind,
    /// Target entity, item, or site key.
    pub target: String,
    /// Minimum base quantity.
    pub min: u32,
    /// Maximum base quantity.
    pub max: u32,
    /// Guild Marks per unit before rank scaling.
    pub reward_per: f32,
    /// Weighted selection frequency.
    pub weight: u32,
    /// Minimum progression ring tier (`1..=3`).
    pub min_tier: u8,
    /// Flavour text translation keys.
    pub stories: Vec<String>,
}

/// One `NeoForge` loot-table injection rule parsed from `data/guildmark/loot_modifiers/*.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LootModifierRule {
    /// Source JSON file stem (e.g. `"weapons_simple_dungeon"`, `"scrolls_rich_ancient_city"`).
    pub modifier_id: String,
    /// Modifier type (e.g. `"neoforge:add_table"`).
    pub modifier_type: String,
    /// Target vanilla/mod loot table (e.g. `"minecraft:chests/simple_dungeon"`).
    pub loot_table_id: String,
    /// Injected Guildmark table (e.g. `"guildmark:inject/weapons_common"`).
    pub inject_table: String,
}

/// Catalog of procedural contract templates and loot modifier rules loaded from
/// `data/guildmark/{quest_pool,loot_modifiers}/`, with deterministic offline fallbacks.
#[derive(Clone, Debug)]
pub struct ContractPoolCatalog {
    templates: Vec<QuestPoolTemplate>,
    loot_modifiers: Vec<LootModifierRule>,
    loaded_from_disk: bool,
}

impl Default for ContractPoolCatalog {
    fn default() -> Self {
        Self::load_default()
    }
}

impl ContractPoolCatalog {
    /// Auto-discovers Guildmark's `src/main/resources` corpus via `GUILDMARK_ASSETS_DIR` or known
    /// dev paths, falling back cleanly to deterministic built-in templates when unavailable.
    #[must_use]
    pub fn load_default() -> Self {
        if let Ok(env_path) = std::env::var(ENV_ASSETS_DIR) {
            let p = PathBuf::from(env_path);
            if p.join("data").join("guildmark").is_dir() {
                return Self::load_from_resources_dir(&p);
            }
        }
        let candidates = [
            PathBuf::from("assets/guildmark_resources"),
            PathBuf::from("../Guildmark/src/main/resources"),
            PathBuf::from(DEFAULT_DEV_RESOURCES_DIR),
        ];
        for cand in candidates {
            if cand.join("data").join("guildmark").is_dir() {
                return Self::load_from_resources_dir(&cand);
            }
        }
        Self::fallback_default()
    }

    /// Loads all `quest_pool/*.json` and `loot_modifiers/*.json` definitions under
    /// `<resources_root>/data/guildmark/`, falling back to defaults if either directory is empty.
    #[must_use]
    pub fn load_from_resources_dir(resources_root: &Path) -> Self {
        let data_root = resources_root.join("data").join("guildmark");
        let mut templates = load_quest_pools_dir(&data_root.join("quest_pool"));
        let mut loot_modifiers = load_loot_modifiers_dir(&data_root.join("loot_modifiers"));
        let loaded_from_disk = !templates.is_empty() || !loot_modifiers.is_empty();
        if templates.is_empty() {
            templates = default_quest_templates();
        }
        if loot_modifiers.is_empty() {
            loot_modifiers = default_loot_modifiers();
        }
        Self {
            templates,
            loot_modifiers,
            loaded_from_disk,
        }
    }

    /// Deterministic offline catalog used when the external Guildmark asset corpus is unavailable.
    #[must_use]
    pub fn fallback_default() -> Self {
        Self {
            templates: default_quest_templates(),
            loot_modifiers: default_loot_modifiers(),
            loaded_from_disk: false,
        }
    }

    /// All loaded procedural contract templates.
    #[inline]
    #[must_use]
    pub fn templates(&self) -> &[QuestPoolTemplate] {
        &self.templates
    }

    /// All loaded loot modifier injection rules.
    #[inline]
    #[must_use]
    pub fn loot_modifiers(&self) -> &[LootModifierRule] {
        &self.loot_modifiers
    }

    /// True if at least one `quest_pool` or `loot_modifiers` file was parsed from disk.
    #[inline]
    #[must_use]
    pub const fn loaded_from_disk(&self) -> bool {
        self.loaded_from_disk
    }

    /// Finds all loot modifier rules attached to `loot_table_id`.
    #[must_use]
    pub fn modifiers_for_loot_table(&self, loot_table_id: &str) -> Vec<&LootModifierRule> {
        self.loot_modifiers
            .iter()
            .filter(|m| m.loot_table_id == loot_table_id)
            .collect()
    }
}

// ── Co-Op & World Inputs ─────────────────────────────────────────────────────────────────────────

/// Snapshot of a player's world coordinates for 128-block Co-Op proximity checks.
#[derive(Clone, Copy, Debug)]
pub struct PlayerLocation<'a> {
    /// Player UUID string.
    pub uuid: &'a str,
    /// Player world position `[x, y, z]`.
    pub pos: [f64; 3],
}

/// Output emitted when a player explores and reveals tiles / discovers a new Region.
#[derive(Clone, Debug)]
pub struct RegionRevealOutcome {
    /// Shared Chronicle parchment map fog reveal + optional newly discovered region label.
    pub map_event: Option<WorldMapS2C>,
    /// Optional Codex/Tale entry recorded on first discovery of a Region.
    pub tale_event: Option<QuestS2C>,
    /// Optional regional ambience cue triggered upon discovery.
    pub ambience_event: Option<QuestS2C>,
    /// True if `region_id` had never been discovered in this Chronicle before.
    pub newly_discovered: bool,
}

#[derive(Clone, Debug)]
struct ParticipantEntry {
    joined_at: i64,
    rewarded: bool,
}

#[derive(Clone, Debug)]
struct StoredContract {
    owner_uuid: String,
    summary: ActiveContractSummary,
    participants: BTreeMap<String, ParticipantEntry>,
    updated_at: i64,
}

#[derive(Clone, Copy, Debug)]
struct TrackedLamp {
    soul: bool,
    state: LampState,
    settle_ticks: u16,
}

// ── Authoritative Slice D2 Engine ────────────────────────────────────────────────────────────────

/// Authoritative server coordinator for Guild Ranks, Quest Boards, Co-Op Contracts,
/// Relics & Loot Modifiers, Tales/Codex, Ambient Street Lamps, Regional Ambience, and the
/// shared Chronicle Watercolour Parchment World Map.
pub struct ContractAndAtlasEngine {
    world_seed: i64,
    rng_state: u64,
    catalog: ContractPoolCatalog,
    next_offer_id: u64,
    next_contract_id: u64,
    next_relic_id: u64,
    next_pin_id: u64,
    guild_ranks: HashMap<String, GuildRankProgress>,
    board_offers: HashMap<i64, Vec<ContractOffer>>,
    active_contracts: BTreeMap<u64, StoredContract>,
    discovered_regions: BTreeMap<i64, DiscoveredRegionSummary>,
    fog_tiles: BTreeMap<(i32, i32), FogTileCoord>,
    map_pins: BTreeMap<u64, MapPin>,
    player_relics: HashMap<String, Vec<RelicSummary>>,
    discovered_tales: HashMap<String, Vec<TaleEntry>>,
    lamps: HashMap<[i32; 3], TrackedLamp>,
}

impl ContractAndAtlasEngine {
    /// Creates a new engine initialized with `world_seed` and an explicit [`ContractPoolCatalog`].
    #[must_use]
    pub fn new(world_seed: i64, catalog: ContractPoolCatalog) -> Self {
        let seed_mix = (world_seed as u64) ^ 0x9E37_79B9_7F4A_7C15;
        Self {
            world_seed,
            rng_state: if seed_mix == 0 { 0xD2A1_5EED } else { seed_mix },
            catalog,
            next_offer_id: 1,
            next_contract_id: 1,
            next_relic_id: 1,
            next_pin_id: 1,
            guild_ranks: HashMap::new(),
            board_offers: HashMap::new(),
            active_contracts: BTreeMap::new(),
            discovered_regions: BTreeMap::new(),
            fog_tiles: BTreeMap::new(),
            map_pins: BTreeMap::new(),
            player_relics: HashMap::new(),
            discovered_tales: HashMap::new(),
            lamps: HashMap::new(),
        }
    }

    /// Creates a new engine auto-discovering real `quest_pool/` and `loot_modifiers/` JSON files.
    #[must_use]
    pub fn with_default_catalog(world_seed: i64) -> Self {
        Self::new(world_seed, ContractPoolCatalog::load_default())
    }

    /// Reference to the loaded [`ContractPoolCatalog`].
    #[inline]
    #[must_use]
    pub const fn catalog(&self) -> &ContractPoolCatalog {
        &self.catalog
    }

    // ── Guild Ranks & XP Progression ─────────────────────────────────────────────────────────────

    /// Returns a player's current [`GuildRankProgress`] (defaulting to Level 1, Rank F).
    #[must_use]
    pub fn rank_of(&self, uuid: &str) -> GuildRankProgress {
        self.guild_ranks.get(uuid).copied().unwrap_or_default()
    }

    /// Ensures a mutable [`GuildRankProgress`] record exists for `uuid`.
    pub fn ensure_player_rank(&mut self, uuid: &str) -> &mut GuildRankProgress {
        self.guild_ranks.entry(uuid.to_owned()).or_default()
    }

    /// Grants Guild Marks and Guild XP, automatically advancing `level` up to [`MAX_GUILD_LEVEL`]
    /// as XP crosses `GuildRankProgress::xp_to_next(level)`.
    pub fn grant_guild_xp_and_marks(
        &mut self,
        uuid: &str,
        marks_delta: i64,
        xp_gain: u64,
    ) -> GuildRankProgress {
        let entry = self.guild_ranks.entry(uuid.to_owned()).or_default();
        entry.guild_marks = entry.guild_marks.saturating_add(marks_delta).max(0);
        if !entry.is_max_level() && xp_gain > 0 {
            entry.xp = entry.xp.saturating_add(xp_gain);
            while !entry.is_max_level() {
                let needed = entry.xp_needed_for_next_level();
                if entry.xp < needed {
                    break;
                }
                entry.xp -= needed;
                entry.level = (entry.level + 1).min(MAX_GUILD_LEVEL);
            }
        }
        *entry
    }

    /// Promotes a player to `new_rank` if higher than their current rank.
    pub fn promote_rank(&mut self, uuid: &str, new_rank: AdventurerRank) -> bool {
        let entry = self.guild_ranks.entry(uuid.to_owned()).or_default();
        if new_rank > entry.rank {
            entry.rank = new_rank;
            true
        } else {
            false
        }
    }

    // ── Quest Boards & Procedural Contracts ──────────────────────────────────────────────────────

    /// Computes Guildmark's progression ring tier (`1..=3`) at world coordinates `(x, z)`
    /// (`QuestGenerator.kt::tierAt`).
    #[must_use]
    pub fn tier_at(x: i32, z: i32) -> u8 {
        let dist = f64::from(x).hypot(f64::from(z));
        let raw = 1 + (dist / BLOCKS_PER_TIER) as u32;
        raw.min(3) as u8
    }

    /// Generates procedural Quest Board listings from `quest_pool/` templates scaled by
    /// progression tier and player rank, including a Rank Promotion Trial when eligible.
    pub fn generate_board_offers(
        &mut self,
        board_id: i64,
        board_name: &str,
        world_x: i32,
        world_z: i32,
        count: usize,
        player_uuid: &str,
    ) -> QuestS2C {
        let tier = Self::tier_at(world_x, world_z);
        let progress = self.rank_of(player_uuid);
        let eligible: Vec<QuestPoolTemplate> = self
            .catalog
            .templates()
            .iter()
            .filter(|t| t.min_tier <= tier)
            .cloned()
            .collect();
        let total_weight: u64 = eligible
            .iter()
            .map(|t| u64::from(t.weight.max(1)))
            .sum::<u64>()
            .max(1);

        let mut offers = Vec::with_capacity(count.saturating_add(1));

        // Offer a Guild Rank promotion trial whenever the player has reached the next rank's min level.
        if let Some(next_rank) = progress.trial_ready() {
            let offer_id = self.alloc_offer_id();
            let reward_marks = 5 + u32::from(next_rank.as_u8()) * 5;
            offers.push(ContractOffer {
                offer_id,
                board_id,
                kind: ContractKind::Trial,
                rank: next_rank,
                is_trial: true,
                poster: "Guild Hall Receptionist".to_owned(),
                title: format!(
                    "Rank {} Promotion Trial: Slay {}",
                    next_rank.letter(),
                    pretty_target_name(next_rank.trial_target())
                ),
                target_key: next_rank.trial_target().to_owned(),
                required_count: 1,
                reward_marks,
                reward_xp: reward_marks * XP_PER_GUILD_MARK,
                deadline_days: 3,
                story_key: String::new(),
                destination: Some([world_x + 96, 72, world_z + 64]),
            });
        }

        for _ in 0..count {
            let template = if eligible.is_empty() {
                default_fallback_template()
            } else {
                let mut roll = self.next_u64() % total_weight;
                let mut picked = &eligible[0];
                for cand in &eligible {
                    let w = u64::from(cand.weight.max(1));
                    if roll < w {
                        picked = cand;
                        break;
                    }
                    roll -= w;
                }
                picked.clone()
            };

            let offer = self.build_offer_from_template(board_id, world_x, world_z, tier, &template);
            offers.push(offer);
        }

        self.board_offers.insert(board_id, offers.clone());
        QuestS2C::BoardListings {
            board_id,
            board_name: board_name.to_owned(),
            tier,
            offers,
        }
    }

    fn build_offer_from_template(
        &mut self,
        board_id: i64,
        world_x: i32,
        world_z: i32,
        tier: u8,
        template: &QuestPoolTemplate,
    ) -> ContractOffer {
        let offer_id = self.alloc_offer_id();
        let rank_jitter = (self.next_u64() % 4) as i32 - 2;
        let kind_bonus = match template.kind {
            ContractKind::Champion | ContractKind::Bounty | ContractKind::Rescue => 1,
            ContractKind::Slay => 2,
            _ => 0,
        };
        let raw_rank = ((i32::from(tier) - 1) * 2 + rank_jitter + kind_bonus)
            .clamp(0, i32::from(AdventurerRank::A.as_u8()));
        let rank = AdventurerRank::of_clamped(raw_rank as u8);

        let span = template.max.saturating_sub(template.min).saturating_add(1);
        let base_count = template.min + (self.next_u64() % u64::from(span)) as u32;
        let count_scale = 1.0 + 0.15 * f32::from(rank.as_u8());
        let reward_scale = 1.0 + 0.35 * f32::from(rank.as_u8());
        let required_count = if template.kind.is_single() {
            1
        } else {
            ((base_count as f32) * count_scale).round().max(1.0) as u32
        };
        let reward_marks = CONTRACT_BASE_REWARD
            + ((required_count as f32) * template.reward_per * reward_scale)
                .round()
                .max(1.0) as u32;
        let reward_xp = reward_marks * XP_PER_GUILD_MARK;
        let deadline_days = 2 + (self.next_u64() % 3) as u8
            + if matches!(template.kind, ContractKind::Explore | ContractKind::Salvage) {
                2
            } else {
                0
            };

        let poster_name = POSTER_NAMES[(self.next_u64() as usize) % POSTER_NAMES.len()];
        let role = template
            .professions
            .first()
            .map_or_else(|| "Villager".to_owned(), |p| pretty_target_name(p));
        let poster = format!("{poster_name} the {role}");

        let story_key = if template.stories.is_empty() {
            String::new()
        } else {
            let idx = (self.next_u64() as usize) % template.stories.len();
            template.stories[idx].clone()
        };

        let destination = if matches!(
            template.kind,
            ContractKind::Bounty
                | ContractKind::Champion
                | ContractKind::Lair
                | ContractKind::Deliver
                | ContractKind::Escort
                | ContractKind::Explore
                | ContractKind::Slay
                | ContractKind::Salvage
                | ContractKind::Rescue
        ) {
            let off_x = ((self.next_u64() % 320) as i32) - 160;
            let off_z = ((self.next_u64() % 320) as i32) - 160;
            Some([world_x + off_x, 72, world_z + off_z])
        } else {
            None
        };

        let title = format_contract_title(template.kind, required_count, &template.target);

        ContractOffer {
            offer_id,
            board_id,
            kind: template.kind,
            rank,
            is_trial: false,
            poster,
            title,
            target_key: template.target.clone(),
            required_count,
            reward_marks,
            reward_xp,
            deadline_days,
            story_key,
            destination,
        }
    }

    /// Accepts a listed board offer for `owner_uuid` and optionally shares it with Co-Op
    /// `party_member_uuids` so all participants share progress within 128 blocks.
    pub fn accept_contract(
        &mut self,
        owner_uuid: &str,
        board_id: i64,
        offer_id: u64,
        share_with_party: bool,
        party_member_uuids: &[&str],
        current_tick: i64,
    ) -> Result<Vec<(String, QuestS2C)>, Box<QuestS2C>> {
        let player_rank = self.rank_of(owner_uuid).rank;
        let offer = {
            let Some(offers) = self.board_offers.get_mut(&board_id) else {
                return Err(Box::new(QuestS2C::ActionRejected {
                    message: "Quest board has no active listings".to_owned(),
                    sfx_cue: SFX_UI_DEATH_TOLL.to_owned(),
                }));
            };
            let Some(pos) = offers.iter().position(|o| o.offer_id == offer_id) else {
                return Err(Box::new(QuestS2C::ActionRejected {
                    message: "Contract offer is no longer available".to_owned(),
                    sfx_cue: SFX_UI_DEATH_TOLL.to_owned(),
                }));
            };
            let candidate = &offers[pos];
            // Oracle rule (`Contracts.kt`): may accept up to one rank above your own; trials always open.
            if !candidate.is_trial && candidate.rank.as_u8() > player_rank.as_u8().saturating_add(1)
            {
                return Err(Box::new(QuestS2C::ActionRejected {
                    message: format!(
                        "Requires Adventurer Rank {}",
                        AdventurerRank::of_clamped(candidate.rank.as_u8().saturating_sub(1))
                            .letter()
                    ),
                    sfx_cue: SFX_UI_DEATH_TOLL.to_owned(),
                }));
            }
            offers.remove(pos)
        };

        let now = unix_now_secs();
        let contract_id = self.alloc_contract_id();
        let mut participants = BTreeMap::new();
        participants.insert(
            owner_uuid.to_owned(),
            ParticipantEntry {
                joined_at: now,
                rewarded: false,
            },
        );
        if share_with_party {
            for &member in party_member_uuids {
                participants.entry(member.to_owned()).or_insert(ParticipantEntry {
                    joined_at: now,
                    rewarded: false,
                });
            }
        }

        let summary = ActiveContractSummary {
            contract_id,
            offer_id: offer.offer_id,
            board_id,
            kind: offer.kind,
            rank: offer.rank,
            is_trial: offer.is_trial,
            status: ContractStatus::Active,
            poster: offer.poster,
            title: offer.title.clone(),
            target_key: offer.target_key,
            progress: 0,
            required_count: offer.required_count,
            reward_marks: offer.reward_marks,
            reward_xp: offer.reward_xp,
            deadline_tick: current_tick + i64::from(offer.deadline_days) * TICKS_PER_DAY,
            destination: offer.destination,
            story_key: offer.story_key,
            pinned: self.active_contracts_for(owner_uuid).len() < 3,
            shared_party: share_with_party && participants.len() > 1,
            participant_count: participants.len().min(usize::from(u8::MAX)) as u8,
        };

        let recipients: Vec<String> = participants.keys().cloned().collect();
        self.active_contracts.insert(
            contract_id,
            StoredContract {
                owner_uuid: owner_uuid.to_owned(),
                summary: summary.clone(),
                participants,
                updated_at: now,
            },
        );

        let notice = if summary.shared_party {
            format!("Accepted shared party contract: {}", summary.title)
        } else {
            format!("Accepted contract: {}", summary.title)
        };

        let events = recipients
            .into_iter()
            .map(|uid| {
                (
                    uid,
                    QuestS2C::ContractUpdated {
                        contract: summary.clone(),
                        sfx_cue: Some(SFX_UI_SEAL.to_owned()),
                        notice: notice.clone(),
                    },
                )
            })
            .collect();
        Ok(events)
    }

    /// Credits kill or objective progress from `actor_uuid` at `actor_pos` to every eligible
    /// active contract held by `actor_uuid` AND to every Co-Op participant / party member within
    /// [`COOP_CONTRACT_SHARE_RADIUS`] (`128` blocks) of `actor_pos`.
    ///
    /// Players further than `128` blocks away from `actor_pos` are NOT credited for this event.
    pub fn record_kill_or_objective(
        &mut self,
        actor_uuid: &str,
        actor_pos: [f64; 3],
        target_key: &str,
        objective_kind: Option<ContractKind>,
        nearby_players: &[PlayerLocation<'_>],
        amount: u32,
    ) -> Vec<(String, QuestS2C)> {
        if amount == 0 {
            return Vec::new();
        }
        let now = unix_now_secs();
        let mut eligible_uuids: Vec<&str> = Vec::with_capacity(nearby_players.len() + 1);
        eligible_uuids.push(actor_uuid);
        for p in nearby_players {
            if p.uuid != actor_uuid && dist_sq_3d(actor_pos, p.pos) <= COOP_CONTRACT_SHARE_RADIUS_SQ
            {
                eligible_uuids.push(p.uuid);
            }
        }

        let mut events = Vec::new();
        for stored in self.active_contracts.values_mut() {
            if !matches!(
                stored.summary.status,
                ContractStatus::Active | ContractStatus::ReadyToTurnIn
            ) {
                continue;
            }
            if stored.summary.progress >= stored.summary.required_count {
                continue;
            }
            if !contract_matches_objective(&stored.summary, target_key, objective_kind) {
                continue;
            }

            // Determine which participants are within 128 blocks of the kill/objective event.
            let credited_participants: Vec<String> = stored
                .participants
                .keys()
                .filter(|uid| eligible_uuids.contains(&uid.as_str()))
                .cloned()
                .collect();
            if credited_participants.is_empty() {
                continue;
            }

            // Require either the actor to be a participant OR the contract to be party-shared
            // with an in-range participant.
            let actor_participates = stored.participants.contains_key(actor_uuid);
            if !actor_participates && !stored.summary.shared_party {
                continue;
            }

            stored.summary.progress = stored
                .summary
                .progress
                .saturating_add(amount)
                .min(stored.summary.required_count);
            stored.updated_at = now;

            let just_ready = stored.summary.progress >= stored.summary.required_count;
            if just_ready {
                stored.summary.status = ContractStatus::ReadyToTurnIn;
            }
            let sfx = if just_ready {
                Some(SFX_UI_FOE_VANQUISHED.to_owned())
            } else {
                Some(SFX_UI_SELECT.to_owned())
            };
            let notice = format!(
                "{}: {} / {}",
                stored.summary.title, stored.summary.progress, stored.summary.required_count
            );

            for uid in credited_participants {
                events.push((
                    uid,
                    QuestS2C::ContractUpdated {
                        contract: stored.summary.clone(),
                        sfx_cue: sfx.clone(),
                        notice: notice.clone(),
                    },
                ));
            }
        }

        events
    }

    /// Turns in a completed contract at `board_id`, paying **independent** per-player Guild Marks,
    /// Guild XP, rank promotion (for Trials), and independently rolled Relics to every eligible
    /// participant (the turn-in player plus Co-Op party participants within 128 blocks, or any
    /// unrewarded shared participant).
    #[allow(clippy::too_many_lines)]
    pub fn turn_in_contract(
        &mut self,
        player_uuid: &str,
        _board_id: i64,
        contract_id: u64,
        turn_in_pos: [f64; 3],
        nearby_players: &[PlayerLocation<'_>],
        current_tick: i64,
    ) -> Result<Vec<(String, QuestS2C)>, Box<QuestS2C>> {
        let Some(stored) = self.active_contracts.get(&contract_id) else {
            return Err(Box::new(QuestS2C::ActionRejected {
                message: "Contract not found".to_owned(),
                sfx_cue: SFX_UI_DEATH_TOLL.to_owned(),
            }));
        };
        if !stored.participants.contains_key(player_uuid) {
            return Err(Box::new(QuestS2C::ActionRejected {
                message: "You are not a participant on this contract".to_owned(),
                sfx_cue: SFX_UI_DEATH_TOLL.to_owned(),
            }));
        }
        if stored.summary.status == ContractStatus::Completed {
            return Err(Box::new(QuestS2C::ActionRejected {
                message: "Contract already completed".to_owned(),
                sfx_cue: SFX_UI_DEATH_TOLL.to_owned(),
            }));
        }
        if current_tick > stored.summary.deadline_tick {
            if let Some(s) = self.active_contracts.get_mut(&contract_id) {
                s.summary.status = ContractStatus::Expired;
            }
            return Err(Box::new(QuestS2C::ActionRejected {
                message: "Contract has expired".to_owned(),
                sfx_cue: SFX_UI_DEATH_TOLL.to_owned(),
            }));
        }

        let objective_done = match stored.summary.kind {
            ContractKind::Deliver | ContractKind::Escort => true,
            _ => stored.summary.progress >= stored.summary.required_count,
        };
        if !objective_done {
            return Err(Box::new(QuestS2C::ActionRejected {
                message: format!(
                    "Contract incomplete ({} / {})",
                    stored.summary.progress, stored.summary.required_count
                ),
                sfx_cue: SFX_UI_DEATH_TOLL.to_owned(),
            }));
        }

        let reward_marks = stored.summary.reward_marks;
        let reward_xp = stored.summary.reward_xp;
        let contract_rank = stored.summary.rank;
        let is_trial = stored.summary.is_trial;
        let is_shared = stored.summary.shared_party;

        // Collect all unrewarded participants: the turning-in player ALWAYS gets paid, and every
        // participating Co-Op teammate within 128 blocks also receives an independent full payout!
        let mut payout_uuids: Vec<String> = Vec::new();
        for (uid, part) in &stored.participants {
            if part.rewarded {
                continue;
            }
            let in_range = uid == player_uuid
                || nearby_players.iter().any(|p| {
                    p.uuid == uid
                        && dist_sq_3d(turn_in_pos, p.pos) <= COOP_CONTRACT_SHARE_RADIUS_SQ
                });
            if in_range {
                payout_uuids.push(uid.clone());
            }
        }

        let now = unix_now_secs();
        if let Some(s) = self.active_contracts.get_mut(&contract_id) {
            for uid in &payout_uuids {
                if let Some(part) = s.participants.get_mut(uid) {
                    part.rewarded = true;
                }
            }
            s.summary.status = ContractStatus::Completed;
            s.updated_at = now;
        }

        let mut events = Vec::with_capacity(payout_uuids.len());
        for uid in payout_uuids {
            let mut rank_state =
                self.grant_guild_xp_and_marks(&uid, i64::from(reward_marks), u64::from(reward_xp));
            let promoted = if is_trial {
                self.promote_rank(&uid, contract_rank)
            } else {
                false
            };
            if let Some(r) = self.guild_ranks.get_mut(&uid) {
                r.completed_contracts = r.completed_contracts.saturating_add(1);
                rank_state = *r;
            }

            // Trials and Rank D+ contracts (or guaranteed roll) award an independently rolled Relic per player.
            let should_award_relic = is_trial
                || contract_rank >= AdventurerRank::D
                || (self.next_u64() % 100) < (25 + u64::from(contract_rank.as_u8()) * 10);
            let relic_reward = if should_award_relic {
                Some(self.roll_relic(
                    &uid,
                    contract_rank.as_u8().saturating_add(1),
                    contract_rank.reward_cache_floor(),
                    "guildmark:contract_cache",
                ))
            } else {
                None
            };

            let sfx_cue = if promoted {
                SFX_UI_FOE_VANQUISHED.to_owned()
            } else {
                SFX_MARKS_RECOVER.to_owned()
            };

            events.push((
                uid,
                QuestS2C::ContractCompleted {
                    payout: ContractRewardPayout {
                        contract_id,
                        marks_awarded: reward_marks,
                        xp_awarded: reward_xp,
                        new_rank: rank_state.rank,
                        promoted,
                        relic_reward,
                        party_shared: is_shared,
                    },
                    rank: rank_state,
                    sfx_cue,
                },
            ));
        }

        Ok(events)
    }

    /// Abandons an active contract for `player_uuid`.
    pub fn abandon_contract(
        &mut self,
        player_uuid: &str,
        contract_id: u64,
    ) -> Vec<(String, QuestS2C)> {
        let Some(stored) = self.active_contracts.get_mut(&contract_id) else {
            return Vec::new();
        };
        if !stored.participants.contains_key(player_uuid) {
            return Vec::new();
        }
        stored.participants.remove(player_uuid);
        stored.summary.participant_count = stored.participants.len().min(usize::from(u8::MAX)) as u8;
        if stored.participants.is_empty() || stored.owner_uuid == player_uuid {
            stored.summary.status = ContractStatus::Abandoned;
            let remaining: Vec<String> = stored.participants.keys().cloned().collect();
            let mut out = vec![(
                player_uuid.to_owned(),
                QuestS2C::ContractRemoved {
                    contract_id,
                    status: ContractStatus::Abandoned,
                    reason: "Contract abandoned".to_owned(),
                },
            )];
            for other in remaining {
                out.push((
                    other,
                    QuestS2C::ContractRemoved {
                        contract_id,
                        status: ContractStatus::Abandoned,
                        reason: "Shared contract abandoned by leader".to_owned(),
                    },
                ));
            }
            out
        } else {
            vec![(
                player_uuid.to_owned(),
                QuestS2C::ContractRemoved {
                    contract_id,
                    status: ContractStatus::Abandoned,
                    reason: "Left shared contract".to_owned(),
                },
            )]
        }
    }

    /// Pins or unpins an active contract in the player's HUD tracker.
    pub fn pin_contract(
        &mut self,
        player_uuid: &str,
        contract_id: u64,
        pinned: bool,
    ) -> Option<QuestS2C> {
        let stored = self.active_contracts.get_mut(&contract_id)?;
        if !stored.participants.contains_key(player_uuid) {
            return None;
        }
        stored.summary.pinned = pinned;
        Some(QuestS2C::ContractUpdated {
            contract: stored.summary.clone(),
            sfx_cue: Some(SFX_UI_SELECT.to_owned()),
            notice: if pinned {
                "Pinned contract to tracker".to_owned()
            } else {
                "Unpinned contract".to_owned()
            },
        })
    }

    /// Lists all active (`Active` or `ReadyToTurnIn`) contracts for `player_uuid`.
    #[must_use]
    pub fn active_contracts_for(&self, player_uuid: &str) -> Vec<ActiveContractSummary> {
        self.active_contracts
            .values()
            .filter(|c| {
                c.participants.contains_key(player_uuid)
                    && matches!(
                        c.summary.status,
                        ContractStatus::Active | ContractStatus::ReadyToTurnIn
                    )
            })
            .map(|c| c.summary.clone())
            .collect()
    }

    // ── Relics & Loot Modifiers ──────────────────────────────────────────────────────────────────

    /// Rolls a Relic using the exact `Rarity.kt` weights and `Relics.kt` affix / naming rules,
    /// persisting it into `player_relics` for `owner_uuid`.
    pub fn roll_relic(
        &mut self,
        owner_uuid: &str,
        strength: u8,
        floor: RelicRarity,
        source_table: &str,
    ) -> RelicSummary {
        let rarity = self.roll_rarity(strength, floor);
        let is_weapon = (self.next_u64() & 1) == 0;
        let base_item_key = if is_weapon {
            let pool: &[&str] = match rarity {
                RelicRarity::Common | RelicRarity::Uncommon => &WEAPONS_COMMON,
                RelicRarity::Rare => &WEAPONS_RARE,
                RelicRarity::Epic => &WEAPONS_EPIC,
                RelicRarity::Legendary => &WEAPONS_LEGENDARY,
            };
            pool[(self.next_u64() as usize) % pool.len()]
        } else {
            let pool: &[&str] = match rarity {
                RelicRarity::Common | RelicRarity::Uncommon => &ARMOR_COMMON,
                RelicRarity::Rare | RelicRarity::Epic => &ARMOR_DIAMOND,
                RelicRarity::Legendary => &ARMOR_NETHERITE,
            };
            pool[(self.next_u64() as usize) % pool.len()]
        };

        let is_melee = base_item_key.contains("sword")
            || base_item_key.contains("axe")
            || base_item_key.contains("mace");
        let is_boots = base_item_key.contains("boots");

        let mut candidates: Vec<RelicAffix> = RelicAffix::ALL
            .iter()
            .copied()
            .filter(|a| {
                a.is_weapon() == is_weapon
                    && (!a.is_melee_only() || is_melee)
                    && (*a != RelicAffix::Feather || is_boots)
            })
            .collect();
        // Fisher-Yates shuffle with deterministic engine RNG.
        for i in (1..candidates.len()).rev() {
            let j = (self.next_u64() as usize) % (i + 1);
            candidates.swap(i, j);
        }
        let affixes: Vec<RelicAffix> = candidates.into_iter().take(rarity.affix_count()).collect();

        let base_pretty = pretty_target_name(base_item_key);
        let display_name = match rarity {
            RelicRarity::Legendary => {
                let pool: &[&str] = if is_weapon {
                    &LEGENDARY_WEAPON_NAMES
                } else {
                    &LEGENDARY_ARMOR_NAMES
                };
                pool[(self.next_u64() as usize) % pool.len()].to_owned()
            }
            RelicRarity::Epic => {
                let prefix = affixes.first().map_or("Ancient", |a| a.prefix());
                let suffix = EPIC_SUFFIXES[(self.next_u64() as usize) % EPIC_SUFFIXES.len()];
                format!("{prefix} {base_pretty} {suffix}")
            }
            RelicRarity::Common => format!("Sturdy {base_pretty}"),
            RelicRarity::Uncommon | RelicRarity::Rare => {
                let prefix = affixes.first().map_or("Sturdy", |a| a.prefix());
                format!("{prefix} {base_pretty}")
            }
        };

        let relic = RelicSummary {
            id: RelicId::new(self.alloc_relic_id()),
            base_item_key: base_item_key.to_owned(),
            display_name,
            rarity,
            affixes,
            enchant_level: rarity.enchant_level(),
            source_table: source_table.to_owned(),
        };

        self.player_relics
            .entry(owner_uuid.to_owned())
            .or_default()
            .push(relic.clone());
        relic
    }

    fn roll_rarity(&mut self, strength: u8, floor: RelicRarity) -> RelicRarity {
        let s = i32::from(strength.min(6));
        let weights = [
            (40 - s * 6).max(4) as u64,
            34u64,
            (18 + s * 3) as u64,
            (5 + s * 3) as u64,
            (1 + s) as u64,
        ];
        let total: u64 = weights.iter().sum();
        let mut pick = self.next_u64() % total;
        for (idx, &w) in weights.iter().enumerate() {
            if pick < w {
                let rolled = RelicRarity::of_clamped(idx as u8);
                return if rolled > floor { rolled } else { floor };
            }
            pick -= w;
        }
        floor
    }

    /// Opens a sealed Relic Cache (`Relics.kt::open`) and returns `QuestS2C::RelicAwarded`.
    pub fn open_relic_cache(&mut self, owner_uuid: &str, floor: RelicRarity) -> QuestS2C {
        let relic = self.roll_relic(
            owner_uuid,
            floor.as_u8().saturating_add(1),
            floor,
            "guildmark:relic_cache",
        );
        let sfx_cue = if relic.rarity >= RelicRarity::Epic {
            SFX_UI_FOE_VANQUISHED.to_owned()
        } else {
            SFX_UI_DISCOVER.to_owned()
        };
        QuestS2C::RelicAwarded { relic, sfx_cue }
    }

    /// Evaluates loaded `data/guildmark/loot_modifiers/*.json` rules for `loot_table_id` and
    /// rolls a matching Relic if any weapon/scroll/treasure modifier applies.
    pub fn roll_loot_table_relic(
        &mut self,
        owner_uuid: &str,
        loot_table_id: &str,
        strength: u8,
    ) -> Option<RelicSummary> {
        let inject_table = self
            .catalog
            .modifiers_for_loot_table(loot_table_id)
            .into_iter()
            .find(|m| {
                m.inject_table.contains("weapons") || m.inject_table.contains("scrolls")
            })?
            .inject_table
            .clone();
        let floor = if inject_table.contains("rich") {
            RelicRarity::Rare
        } else if inject_table.contains("sorcery") || inject_table.contains("prayer") {
            RelicRarity::Uncommon
        } else {
            RelicRarity::Common
        };
        Some(self.roll_relic(owner_uuid, strength, floor, &inject_table))
    }

    /// All Relics collected by `owner_uuid`.
    #[must_use]
    pub fn relics_of(&self, owner_uuid: &str) -> &[RelicSummary] {
        self.player_relics.get(owner_uuid).map_or(&[], Vec::as_slice)
    }

    // ── Tales / Codex ────────────────────────────────────────────────────────────────────────────

    /// Records or updates a Tale / Codex entry for `owner_uuid` and emits `QuestS2C::TaleRecorded`.
    pub fn record_tale(&mut self, owner_uuid: &str, tale: TaleEntry) -> QuestS2C {
        let list = self.discovered_tales.entry(owner_uuid.to_owned()).or_default();
        if let Some(existing) = list.iter_mut().find(|t| t.tale_id == tale.tale_id) {
            *existing = tale.clone();
        } else {
            list.push(tale.clone());
        }
        let sfx_cue = tale.status.sfx_key().to_owned();
        QuestS2C::TaleRecorded { tale, sfx_cue }
    }

    /// All discovered Tales / Codex entries for `owner_uuid`.
    #[must_use]
    pub fn tales_of(&self, owner_uuid: &str) -> &[TaleEntry] {
        self.discovered_tales
            .get(owner_uuid)
            .map_or(&[], Vec::as_slice)
    }

    // ── Shared Chronicle Parchment World Map, Fog-of-War & Pins ──────────────────────────────────

    /// Reveals fog-of-war cells within `reveal_radius_blocks` around `(x, z)` on the shared
    /// Chronicle parchment map, discovers `region_id` globally if new, and records a Codex tale
    /// + regional ambience cue on first discovery.
    #[allow(clippy::too_many_arguments)]
    pub fn reveal_position(
        &mut self,
        player_uuid: &str,
        player_name: &str,
        x: i32,
        z: i32,
        reveal_radius_blocks: i32,
        region_id: i64,
        kind: RegionKind,
        region_name: &str,
        avg_height: i16,
        now_secs: i64,
    ) -> RegionRevealOutcome {
        let radius = reveal_radius_blocks.max(FOG_CELL_BLOCKS);
        let cell_radius = (radius + FOG_CELL_BLOCKS - 1) / FOG_CELL_BLOCKS;
        let center_cx = x.div_euclid(FOG_CELL_BLOCKS);
        let center_cz = z.div_euclid(FOG_CELL_BLOCKS);
        let r_sq = i64::from(cell_radius) * i64::from(cell_radius);

        let mut updated_tiles: BTreeMap<(i32, i32), FogTileCoord> = BTreeMap::new();

        for dz in -cell_radius..=cell_radius {
            for dx in -cell_radius..=cell_radius {
                if i64::from(dx) * i64::from(dx) + i64::from(dz) * i64::from(dz) > r_sq {
                    continue;
                }
                let wx = (center_cx + dx) * FOG_CELL_BLOCKS + FOG_CELL_BLOCKS / 2;
                let wz = (center_cz + dz) * FOG_CELL_BLOCKS + FOG_CELL_BLOCKS / 2;
                let (tx, tz, bit) = FogTileCoord::cell_coords(wx, wz);
                let bit_mask = 1u64 << bit;
                let entry = self.fog_tiles.entry((tx, tz)).or_insert(FogTileCoord {
                    tile_x: tx,
                    tile_z: tz,
                    reveal_mask: 0,
                    dominant_kind: kind,
                    avg_height,
                });
                if (entry.reveal_mask & bit_mask) == 0 {
                    entry.reveal_mask |= bit_mask;
                    entry.dominant_kind = kind;
                    entry.avg_height = avg_height;
                    updated_tiles.insert((tx, tz), *entry);
                }
            }
        }

        let mut newly_discovered_region = None;
        let mut tale_event = None;
        let mut ambience_event = None;
        let mut newly_discovered = false;

        if let std::collections::btree_map::Entry::Vacant(slot) =
            self.discovered_regions.entry(region_id)
        {
            newly_discovered = true;
            let subtitle = region_subtitle(kind).to_owned();
            let reg = DiscoveredRegionSummary {
                region_id,
                kind,
                name: region_name.to_owned(),
                subtitle: subtitle.clone(),
                label_x: x,
                label_z: z,
                map_ink_rgb: kind.map_ink(),
                discovered_by: player_name.to_owned(),
                discovered_at: now_secs,
            };
            slot.insert(reg.clone());
            newly_discovered_region = Some(reg);

            // Record a Codex/Tale entry for charting this Region.
            let tale = TaleEntry {
                tale_id: format!("region:{}:{region_id}", kind.id()),
                title: format!("Charted {region_name}"),
                summary: format!("First entered {region_name} ({subtitle})."),
                region_name: region_name.to_owned(),
                status: TaleStatus::Discovered,
                step: 1,
                total_steps: 1,
                discovered_at: now_secs,
            };
            tale_event = Some(self.record_tale(player_uuid, tale));

            let cue = self.district_ambience_cue(
                AmbienceDistrict::None,
                false,
                kind,
                false,
                Some([x, i32::from(avg_height), z]),
            );
            ambience_event = Some(QuestS2C::LampAndAmbience {
                lamps: Vec::new(),
                ambience: Some(cue),
            });
        }

        let map_event = if !updated_tiles.is_empty() || newly_discovered_region.is_some() {
            let sfx_cue = newly_discovered_region
                .as_ref()
                .map(|_| SFX_UI_DISCOVER.to_owned());
            Some(WorldMapS2C::FogRevealed {
                tiles: updated_tiles.into_values().collect(),
                newly_discovered_region,
                sfx_cue,
            })
        } else {
            None
        };

        RegionRevealOutcome {
            map_event,
            tale_event,
            ambience_event,
            newly_discovered,
        }
    }

    /// Places a personal or Chronicle-shared pin on the World Map.
    #[allow(clippy::too_many_arguments)]
    pub fn place_pin(
        &mut self,
        player_uuid: &str,
        kind: PinKind,
        x: i32,
        z: i32,
        color_rgb: u32,
        label: String,
        shared: bool,
    ) -> WorldMapS2C {
        let pin_id = self.alloc_pin_id();
        let pin = MapPin {
            pin_id,
            kind,
            x,
            z,
            color_rgb,
            label,
            shared,
            owner_uuid: Some(player_uuid.to_owned()),
        };
        self.map_pins.insert(pin_id, pin.clone());
        WorldMapS2C::PinAdded {
            pin,
            sfx_cue: Some(SFX_UI_SELECT.to_owned()),
        }
    }

    /// Removes a map pin if owned by `player_uuid` (or shared).
    pub fn remove_pin(&mut self, player_uuid: &str, pin_id: u64) -> Option<WorldMapS2C> {
        let can_remove = self
            .map_pins
            .get(&pin_id)
            .is_some_and(|p| p.shared || p.owner_uuid.as_deref() == Some(player_uuid));
        if !can_remove {
            return None;
        }
        self.map_pins.remove(&pin_id)?;
        Some(WorldMapS2C::PinRemoved { pin_id })
    }

    /// Renames an existing map pin.
    pub fn rename_pin(
        &mut self,
        player_uuid: &str,
        pin_id: u64,
        label: String,
    ) -> Option<WorldMapS2C> {
        let pin = self.map_pins.get_mut(&pin_id)?;
        if !pin.shared && pin.owner_uuid.as_deref() != Some(player_uuid) {
            return None;
        }
        pin.label = label;
        Some(WorldMapS2C::PinAdded {
            pin: pin.clone(),
            sfx_cue: Some(SFX_UI_SELECT.to_owned()),
        })
    }

    /// Builds the full shared Chronicle World Map sync payload for `player_uuid`.
    #[must_use]
    pub fn build_full_map_sync(&self, player_uuid: &str) -> WorldMapS2C {
        let pins = self
            .map_pins
            .values()
            .filter(|p| p.shared || p.owner_uuid.as_deref() == Some(player_uuid))
            .cloned()
            .collect();
        WorldMapS2C::FullSync {
            regions: self.discovered_regions.values().cloned().collect(),
            fog_tiles: self.fog_tiles.values().copied().collect(),
            pins,
        }
    }

    /// Builds a complete Guild Ledger snapshot (`rank`, `active`, `relics`, `tales`) for `player_uuid`.
    #[must_use]
    pub fn build_ledger_sync(&self, player_uuid: &str) -> QuestS2C {
        QuestS2C::LedgerSync {
            rank: self.rank_of(player_uuid),
            active: self.active_contracts_for(player_uuid),
            relics: self.relics_of(player_uuid).to_vec(),
            tales: self.tales_of(player_uuid).to_vec(),
        }
    }

    /// Returns whether world block `(x, z)` has been revealed on the shared Chronicle map.
    #[must_use]
    pub fn is_block_revealed(&self, x: i32, z: i32) -> bool {
        let (tx, tz, bit) = FogTileCoord::cell_coords(x, z);
        self.fog_tiles
            .get(&(tx, tz))
            .is_some_and(|tile| tile.is_bit_revealed(bit))
    }

    /// Total number of discovered named Regions in this Chronicle.
    #[inline]
    #[must_use]
    pub fn discovered_region_count(&self) -> usize {
        self.discovered_regions.len()
    }

    /// Total number of touched fog-of-war tiles in this Chronicle.
    #[inline]
    #[must_use]
    pub fn fog_tile_count(&self) -> usize {
        self.fog_tiles.len()
    }

    // ── Ambient Street Lamps (`lamps`) & Regional Ambience (`ambience`) ──────────────────────────

    /// Lights or snuffs a street lantern at `pos`, transitioning through `Catching` (`6` ticks) or
    /// `Dying` (`16` ticks) with verified `townsfolk.lamp.light` / `townsfolk.lamp.hiss` cues.
    pub fn register_or_toggle_lamp(
        &mut self,
        pos: [i32; 3],
        soul: bool,
        lit: bool,
    ) -> AmbientLampUpdate {
        let (state, settle_ticks, sfx) = if lit {
            (LampState::Catching, LAMP_CATCH_TICKS, Some(SFX_LAMP_LIGHT.to_owned()))
        } else {
            (LampState::Dying, LAMP_DIE_TICKS, Some(SFX_LAMP_HISS.to_owned()))
        };
        self.lamps.insert(
            pos,
            TrackedLamp {
                soul,
                state,
                settle_ticks,
            },
        );
        AmbientLampUpdate {
            pos,
            soul,
            state,
            sfx_cue: sfx,
        }
    }

    /// Advances all tracked street lamps by one 20 Hz tick, settling `Catching -> Lit` /
    /// `Dying -> Unlit` and toggling lamps at dusk (`12_500..23_000`) vs dawn.
    pub fn tick_lamps(&mut self, world_time_of_day: i64) -> Vec<AmbientLampUpdate> {
        let time_mod = world_time_of_day.rem_euclid(TICKS_PER_DAY);
        let should_be_lit = (12_500..23_000).contains(&time_mod);
        let mut updates = Vec::new();
        for (&pos, lamp) in &mut self.lamps {
            if lamp.settle_ticks > 0 {
                lamp.settle_ticks -= 1;
                if lamp.settle_ticks == 0 {
                    lamp.state = match lamp.state {
                        LampState::Catching => LampState::Lit,
                        LampState::Dying => LampState::Unlit,
                        other => other,
                    };
                    updates.push(AmbientLampUpdate {
                        pos,
                        soul: lamp.soul,
                        state: lamp.state,
                        sfx_cue: None,
                    });
                }
                continue;
            }
            if should_be_lit && lamp.state == LampState::Unlit {
                lamp.state = LampState::Catching;
                lamp.settle_ticks = LAMP_CATCH_TICKS;
                updates.push(AmbientLampUpdate {
                    pos,
                    soul: lamp.soul,
                    state: lamp.state,
                    sfx_cue: Some(SFX_LAMP_LIGHT.to_owned()),
                });
            } else if !should_be_lit && lamp.state == LampState::Lit {
                lamp.state = LampState::Dying;
                lamp.settle_ticks = LAMP_DIE_TICKS;
                updates.push(AmbientLampUpdate {
                    pos,
                    soul: lamp.soul,
                    state: lamp.state,
                    sfx_cue: Some(SFX_LAMP_HISS.to_owned()),
                });
            }
        }
        updates
    }

    /// Selects the verified Guildmark ambience sound cue for a district / region / time of day
    /// (`ambience/CityDistricts.kt` + `client/ambience/CitySounds.kt`).
    #[must_use]
    pub fn district_ambience_cue(
        &self,
        district: AmbienceDistrict,
        is_capital: bool,
        region_kind: RegionKind,
        is_night: bool,
        pos: Option<[i32; 3]>,
    ) -> AmbientCueEvent {
        let _ = self.world_seed;
        let sound_event = match district {
            AmbienceDistrict::Market => SFX_AMB_CROWD_DAY,
            AmbienceDistrict::Harbour => SFX_AMB_HARBOUR_WATER,
            AmbienceDistrict::Walls => SFX_AMB_WIND_WALLS,
            AmbienceDistrict::Quiet => {
                if is_capital {
                    SFX_AMB_BELL_GREAT
                } else {
                    SFX_AMB_CROWD_LIGHT
                }
            }
            AmbienceDistrict::VillageMarket => SFX_AMB_VILLAGE_MARKET,
            AmbienceDistrict::Village => {
                if is_night {
                    SFX_AMB_VILLAGE_NIGHT
                } else {
                    SFX_AMB_VILLAGE_DAY
                }
            }
            AmbienceDistrict::None => {
                if is_capital {
                    if is_night {
                        SFX_AMB_BELL_TOWN
                    } else {
                        SFX_AMB_CROWD_DAY
                    }
                } else if region_kind == RegionKind::Sea {
                    SFX_AMB_HARBOUR_WATER
                } else if region_kind == RegionKind::Crags || region_kind == RegionKind::Frozen {
                    SFX_AMB_WIND_WALLS
                } else if is_night {
                    SFX_AMB_VILLAGE_NIGHT
                } else {
                    SFX_AMB_VILLAGE_DAY
                }
            }
        };
        AmbientCueEvent {
            district,
            is_capital,
            region_kind,
            sound_event: sound_event.to_owned(),
            volume: 0.7,
            pitch: 1.0,
            pos,
        }
    }

    // ── SQLite Persistence (`MIGRATION_V0003_SQL`) ───────────────────────────────────────────────

    /// Applies [`MIGRATION_V0003_SQL`] idempotently to `conn`.
    pub fn apply_v0003_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
        conn.execute_batch(MIGRATION_V0003_SQL)
    }

    /// Atomically persists all 8 Slice D2 tables (`guild_ranks`, `active_contracts`,
    /// `contract_participants`, `discovered_regions`, `map_fog_tiles`, `map_pins`,
    /// `player_relics`, `discovered_tales`) into `chronicle.sqlite`.
    #[allow(clippy::too_many_lines)]
    pub fn save_to_db(&self, conn: &Connection) -> Result<(), rusqlite::Error> {
        let now = unix_now_secs();
        let tx = conn.unchecked_transaction()?;

        // 1. guild_ranks
        for (uuid, rank) in &self.guild_ranks {
            tx.execute(
                "INSERT INTO guild_ranks
                    (uuid, level, xp, adventurer_rank, completed_contracts, guild_marks, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(uuid) DO UPDATE SET
                    level = excluded.level,
                    xp = excluded.xp,
                    adventurer_rank = excluded.adventurer_rank,
                    completed_contracts = excluded.completed_contracts,
                    guild_marks = excluded.guild_marks,
                    updated_at = excluded.updated_at",
                params![
                    uuid,
                    i64::from(rank.level),
                    rank.xp as i64,
                    i64::from(rank.rank.as_u8()),
                    i64::from(rank.completed_contracts),
                    rank.guild_marks,
                    now
                ],
            )?;
        }

        // 2. active_contracts + 3. contract_participants
        for stored in self.active_contracts.values() {
            let s = &stored.summary;
            let (dx, dy, dz) = match s.destination {
                Some([x, y, z]) => (Some(i64::from(x)), Some(i64::from(y)), Some(i64::from(z))),
                None => (None, None, None),
            };
            tx.execute(
                "INSERT INTO active_contracts
                    (contract_id, offer_id, board_id, owner_uuid, kind, rank, is_trial, status,
                     poster, title, target_key, progress, required_count, reward_marks, reward_xp,
                     deadline_tick, dest_x, dest_y, dest_z, story_key, pinned, shared_party, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                         ?17, ?18, ?19, ?20, ?21, ?22, ?23)
                 ON CONFLICT(contract_id) DO UPDATE SET
                    status = excluded.status,
                    progress = excluded.progress,
                    pinned = excluded.pinned,
                    shared_party = excluded.shared_party,
                    updated_at = excluded.updated_at",
                params![
                    s.contract_id as i64,
                    s.offer_id as i64,
                    s.board_id,
                    &stored.owner_uuid,
                    s.kind.as_str(),
                    i64::from(s.rank.as_u8()),
                    i64::from(s.is_trial),
                    s.status.as_str(),
                    &s.poster,
                    &s.title,
                    &s.target_key,
                    i64::from(s.progress),
                    i64::from(s.required_count),
                    i64::from(s.reward_marks),
                    i64::from(s.reward_xp),
                    s.deadline_tick,
                    dx,
                    dy,
                    dz,
                    &s.story_key,
                    i64::from(s.pinned),
                    i64::from(s.shared_party),
                    stored.updated_at
                ],
            )?;
            tx.execute(
                "DELETE FROM contract_participants WHERE contract_id = ?1",
                params![s.contract_id as i64],
            )?;
            for (puuid, part) in &stored.participants {
                tx.execute(
                    "INSERT INTO contract_participants
                        (contract_id, player_uuid, joined_at, rewarded)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![
                        s.contract_id as i64,
                        puuid,
                        part.joined_at,
                        i64::from(part.rewarded)
                    ],
                )?;
            }
        }

        // 4. discovered_regions
        for reg in self.discovered_regions.values() {
            tx.execute(
                "INSERT INTO discovered_regions
                    (region_id, kind, name, subtitle, label_x, label_z, discovered_by, discovered_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(region_id) DO UPDATE SET
                    name = excluded.name,
                    subtitle = excluded.subtitle,
                    label_x = excluded.label_x,
                    label_z = excluded.label_z",
                params![
                    reg.region_id,
                    reg.kind.id(),
                    &reg.name,
                    &reg.subtitle,
                    i64::from(reg.label_x),
                    i64::from(reg.label_z),
                    &reg.discovered_by,
                    reg.discovered_at
                ],
            )?;
        }

        // 5. map_fog_tiles
        for tile in self.fog_tiles.values() {
            tx.execute(
                "INSERT INTO map_fog_tiles
                    (tile_x, tile_z, reveal_mask, dominant_kind, avg_height, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(tile_x, tile_z) DO UPDATE SET
                    reveal_mask = reveal_mask | excluded.reveal_mask,
                    dominant_kind = excluded.dominant_kind,
                    avg_height = excluded.avg_height,
                    updated_at = excluded.updated_at",
                params![
                    i64::from(tile.tile_x),
                    i64::from(tile.tile_z),
                    tile.reveal_mask as i64,
                    tile.dominant_kind.id(),
                    i64::from(tile.avg_height),
                    now
                ],
            )?;
        }

        // 6. map_pins (replace cleanly so deleted pins stay deleted across restarts)
        tx.execute("DELETE FROM map_pins", [])?;
        for pin in self.map_pins.values() {
            tx.execute(
                "INSERT INTO map_pins
                    (pin_id, kind, x, z, color_rgb, label, shared, owner_uuid, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    pin.pin_id as i64,
                    i64::from(pin.kind as u8),
                    i64::from(pin.x),
                    i64::from(pin.z),
                    i64::from(pin.color_rgb),
                    &pin.label,
                    i64::from(pin.shared),
                    pin.owner_uuid.as_deref(),
                    now
                ],
            )?;
        }

        // 7. player_relics
        for (owner, relics) in &self.player_relics {
            for relic in relics {
                let affixes_csv = relic
                    .affixes
                    .iter()
                    .map(|a| a.id())
                    .collect::<Vec<_>>()
                    .join(",");
                tx.execute(
                    "INSERT INTO player_relics
                        (relic_id, owner_uuid, base_item_key, display_name, rarity,
                         affixes_csv, enchant_level, source_table, obtained_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                     ON CONFLICT(relic_id) DO NOTHING",
                    params![
                        relic.id.raw() as i64,
                        owner,
                        &relic.base_item_key,
                        &relic.display_name,
                        i64::from(relic.rarity.as_u8()),
                        affixes_csv,
                        i64::from(relic.enchant_level),
                        &relic.source_table,
                        now
                    ],
                )?;
            }
        }

        // 8. discovered_tales
        for (owner, tales) in &self.discovered_tales {
            for tale in tales {
                tx.execute(
                    "INSERT INTO discovered_tales
                        (tale_id, owner_uuid, title, summary, region_name, status, step,
                         total_steps, discovered_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                     ON CONFLICT(tale_id, owner_uuid) DO UPDATE SET
                        title = excluded.title,
                        summary = excluded.summary,
                        status = excluded.status,
                        step = excluded.step,
                        total_steps = excluded.total_steps",
                    params![
                        &tale.tale_id,
                        owner,
                        &tale.title,
                        &tale.summary,
                        &tale.region_name,
                        i64::from(tale.status as u8),
                        i64::from(tale.step),
                        i64::from(tale.total_steps),
                        tale.discovered_at
                    ],
                )?;
            }
        }

        tx.commit()?;
        Ok(())
    }

    /// Reconstructs a complete [`ContractAndAtlasEngine`] from SQLite (`V0003` tables).
    #[allow(clippy::too_many_lines)]
    pub fn load_from_db(
        conn: &Connection,
        world_seed: i64,
        catalog: ContractPoolCatalog,
    ) -> Result<Self, rusqlite::Error> {
        let mut engine = Self::new(world_seed, catalog);

        // 1. guild_ranks
        {
            let mut stmt = conn.prepare(
                "SELECT uuid, level, xp, adventurer_rank, completed_contracts, guild_marks
                 FROM guild_ranks",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })?;
            for row in rows {
                let (uuid, level, xp, rank_i, completed, marks) = row?;
                engine.guild_ranks.insert(
                    uuid,
                    GuildRankProgress {
                        level: level.clamp(1, i64::from(MAX_GUILD_LEVEL)) as u16,
                        xp: xp.max(0) as u64,
                        rank: AdventurerRank::of_clamped(rank_i.max(0) as u8),
                        completed_contracts: completed.max(0) as u32,
                        guild_marks: marks,
                    },
                );
            }
        }

        // 2. active_contracts + 3. contract_participants
        let mut participants_by_contract: HashMap<u64, BTreeMap<String, ParticipantEntry>> =
            HashMap::new();
        {
            let mut stmt = conn.prepare(
                "SELECT contract_id, player_uuid, joined_at, rewarded FROM contract_participants",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })?;
            for row in rows {
                let (cid, puuid, joined_at, rewarded) = row?;
                participants_by_contract
                    .entry(cid.max(0) as u64)
                    .or_default()
                    .insert(
                        puuid,
                        ParticipantEntry {
                            joined_at,
                            rewarded: rewarded != 0,
                        },
                    );
            }
        }
        {
            let mut stmt = conn.prepare(
                "SELECT contract_id, offer_id, board_id, owner_uuid, kind, rank, is_trial, status,
                        poster, title, target_key, progress, required_count, reward_marks, reward_xp,
                        deadline_tick, dest_x, dest_y, dest_z, story_key, pinned, shared_party, updated_at
                 FROM active_contracts",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, String>(10)?,
                    r.get::<_, i64>(11)?,
                    r.get::<_, i64>(12)?,
                    r.get::<_, i64>(13)?,
                    r.get::<_, i64>(14)?,
                    r.get::<_, i64>(15)?,
                    r.get::<_, Option<i64>>(16)?,
                    r.get::<_, Option<i64>>(17)?,
                    r.get::<_, Option<i64>>(18)?,
                    r.get::<_, String>(19)?,
                    r.get::<_, i64>(20)?,
                    r.get::<_, i64>(21)?,
                    r.get::<_, i64>(22)?,
                ))
            })?;
            for row in rows {
                let (
                    cid_i,
                    oid_i,
                    board_id,
                    owner_uuid,
                    kind_s,
                    rank_i,
                    is_trial_i,
                    status_s,
                    poster,
                    title,
                    target_key,
                    progress_i,
                    req_i,
                    marks_i,
                    xp_i,
                    deadline_tick,
                    dx,
                    dy,
                    dz,
                    story_key,
                    pinned_i,
                    shared_i,
                    updated_at,
                ) = row?;
                let cid = cid_i.max(0) as u64;
                let oid = oid_i.max(0) as u64;
                let Some(kind) = ContractKind::parse(&kind_s) else {
                    continue;
                };
                let status = ContractStatus::parse(&status_s).unwrap_or(ContractStatus::Active);
                let mut participants = participants_by_contract.remove(&cid).unwrap_or_default();
                if participants.is_empty() {
                    participants.insert(
                        owner_uuid.clone(),
                        ParticipantEntry {
                            joined_at: updated_at,
                            rewarded: status == ContractStatus::Completed,
                        },
                    );
                }
                let destination = match (dx, dy, dz) {
                    (Some(x), Some(y), Some(z)) => Some([x as i32, y as i32, z as i32]),
                    _ => None,
                };
                engine.next_contract_id = engine.next_contract_id.max(cid.saturating_add(1));
                engine.next_offer_id = engine.next_offer_id.max(oid.saturating_add(1));
                let pcount = participants.len().min(usize::from(u8::MAX)) as u8;
                engine.active_contracts.insert(
                    cid,
                    StoredContract {
                        owner_uuid,
                        summary: ActiveContractSummary {
                            contract_id: cid,
                            offer_id: oid,
                            board_id,
                            kind,
                            rank: AdventurerRank::of_clamped(rank_i.max(0) as u8),
                            is_trial: is_trial_i != 0,
                            status,
                            poster,
                            title,
                            target_key,
                            progress: progress_i.max(0) as u32,
                            required_count: req_i.max(1) as u32,
                            reward_marks: marks_i.max(0) as u32,
                            reward_xp: xp_i.max(0) as u32,
                            deadline_tick,
                            destination,
                            story_key,
                            pinned: pinned_i != 0,
                            shared_party: shared_i != 0,
                            participant_count: pcount,
                        },
                        participants,
                        updated_at,
                    },
                );
            }
        }

        // 4. discovered_regions
        {
            let mut stmt = conn.prepare(
                "SELECT region_id, kind, name, subtitle, label_x, label_z, discovered_by, discovered_at
                 FROM discovered_regions",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, i64>(7)?,
                ))
            })?;
            for row in rows {
                let (region_id, kind_s, name, subtitle, lx, lz, by, at) = row?;
                let Some(kind) = RegionKind::by_id(&kind_s) else {
                    continue;
                };
                engine.discovered_regions.insert(
                    region_id,
                    DiscoveredRegionSummary {
                        region_id,
                        kind,
                        name,
                        subtitle,
                        label_x: lx as i32,
                        label_z: lz as i32,
                        map_ink_rgb: kind.map_ink(),
                        discovered_by: by,
                        discovered_at: at,
                    },
                );
            }
        }

        // 5. map_fog_tiles
        {
            let mut stmt = conn.prepare(
                "SELECT tile_x, tile_z, reveal_mask, dominant_kind, avg_height FROM map_fog_tiles",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?;
            for row in rows {
                let (tx, tz, mask_i, kind_s, avg_h) = row?;
                let dominant_kind = RegionKind::by_id(&kind_s).unwrap_or(RegionKind::Heartland);
                let tile = FogTileCoord {
                    tile_x: tx as i32,
                    tile_z: tz as i32,
                    reveal_mask: mask_i as u64,
                    dominant_kind,
                    avg_height: avg_h as i16,
                };
                engine.fog_tiles.insert((tile.tile_x, tile.tile_z), tile);
            }
        }

        // 6. map_pins
        {
            let mut stmt = conn.prepare(
                "SELECT pin_id, kind, x, z, color_rgb, label, shared, owner_uuid FROM map_pins",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, Option<String>>(7)?,
                ))
            })?;
            for row in rows {
                let (pid_i, kind_i, x, z, color, label, shared_i, owner_uuid) = row?;
                let Ok(kind) = PinKind::from_u8(kind_i.max(0) as u8) else {
                    continue;
                };
                let pin_id = pid_i.max(0) as u64;
                engine.next_pin_id = engine.next_pin_id.max(pin_id.saturating_add(1));
                engine.map_pins.insert(
                    pin_id,
                    MapPin {
                        pin_id,
                        kind,
                        x: x as i32,
                        z: z as i32,
                        color_rgb: color as u32,
                        label,
                        shared: shared_i != 0,
                        owner_uuid,
                    },
                );
            }
        }

        // 7. player_relics
        {
            let mut stmt = conn.prepare(
                "SELECT relic_id, owner_uuid, base_item_key, display_name, rarity,
                        affixes_csv, enchant_level, source_table
                 FROM player_relics
                 ORDER BY relic_id ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, String>(7)?,
                ))
            })?;
            for row in rows {
                let (rid_i, owner, base_item, name, rarity_i, csv, ench, src) = row?;
                let rid = rid_i.max(0) as u64;
                engine.next_relic_id = engine.next_relic_id.max(rid.saturating_add(1));
                let affixes = csv
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .filter_map(RelicAffix::parse)
                    .collect();
                engine
                    .player_relics
                    .entry(owner)
                    .or_default()
                    .push(RelicSummary {
                        id: RelicId::new(rid),
                        base_item_key: base_item,
                        display_name: name,
                        rarity: RelicRarity::of_clamped(rarity_i.max(0) as u8),
                        affixes,
                        enchant_level: ench.clamp(0, 255) as u8,
                        source_table: src,
                    });
            }
        }

        // 8. discovered_tales
        {
            let mut stmt = conn.prepare(
                "SELECT tale_id, owner_uuid, title, summary, region_name, status, step,
                        total_steps, discovered_at
                 FROM discovered_tales
                 ORDER BY discovered_at ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, i64>(8)?,
                ))
            })?;
            for row in rows {
                let (tid, owner, title, summary, reg, status_i, step, total, at) = row?;
                let status =
                    TaleStatus::from_u8(status_i.clamp(1, 4) as u8).unwrap_or(TaleStatus::Discovered);
                engine
                    .discovered_tales
                    .entry(owner)
                    .or_default()
                    .push(TaleEntry {
                        tale_id: tid,
                        title,
                        summary,
                        region_name: reg,
                        status,
                        step: step.clamp(0, 255) as u8,
                        total_steps: total.clamp(1, 255) as u8,
                        discovered_at: at,
                    });
            }
        }

        Ok(engine)
    }

    // ── Internal deterministic RNG & ID allocators ───────────────────────────────────────────────

    fn next_u64(&mut self) -> u64 {
        // SplitMix64 deterministic PRNG
        self.rng_state = self.rng_state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng_state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn alloc_offer_id(&mut self) -> u64 {
        let id = self.next_offer_id;
        self.next_offer_id = self.next_offer_id.saturating_add(1);
        id
    }

    fn alloc_contract_id(&mut self) -> u64 {
        let id = self.next_contract_id;
        self.next_contract_id = self.next_contract_id.saturating_add(1);
        id
    }

    fn alloc_relic_id(&mut self) -> u64 {
        let id = self.next_relic_id;
        self.next_relic_id = self.next_relic_id.saturating_add(1);
        id
    }

    fn alloc_pin_id(&mut self) -> u64 {
        let id = self.next_pin_id;
        self.next_pin_id = self.next_pin_id.saturating_add(1);
        id
    }
}

// ── Helper Functions ─────────────────────────────────────────────────────────────────────────────

fn dist_sq_3d(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

fn contract_matches_objective(
    contract: &ActiveContractSummary,
    target_key: &str,
    objective_kind: Option<ContractKind>,
) -> bool {
    if let Some(req_kind) = objective_kind
        && contract.kind != req_kind
    {
        return false;
    }
    match contract.kind {
        ContractKind::Clear => {
            !target_key.is_empty()
                && objective_kind.is_none_or(ContractKind::is_combat_kill_contract)
        }
        ContractKind::Explore => {
            contract.target_key == target_key
                || contract.target_key == "minecraft:zombie"
                || objective_kind == Some(ContractKind::Explore)
        }
        _ => contract.target_key == target_key,
    }
}

fn pretty_target_name(key: &str) -> String {
    let raw = key.rsplit(':').next().unwrap_or(key);
    raw.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => {
                    let mut out = first.to_uppercase().to_string();
                    out.push_str(chars.as_str());
                    out
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_contract_title(kind: ContractKind, count: u32, target: &str) -> String {
    let name = pretty_target_name(target);
    match kind {
        ContractKind::Fetch => format!("Gather {count} {name}"),
        ContractKind::Hunt => format!("Hunt {count} {name}"),
        ContractKind::Clear => format!("Clear {count} Hostiles Nearby"),
        ContractKind::Deliver => "Deliver Sealed Dispatch".to_owned(),
        ContractKind::Escort => "Escort Road Traveller".to_owned(),
        ContractKind::Champion => format!("Defeat {name} Champion"),
        ContractKind::Lair => format!("Purge {name} Lair"),
        ContractKind::Explore => format!("Chart {count} Uncharted Lands"),
        ContractKind::Salvage => format!("Recover {name} Salvage"),
        ContractKind::Slay => format!("Slay {name}"),
        ContractKind::Bounty => format!("Bounty: {name} Captain"),
        ContractKind::Rescue => format!("Rescue {name}"),
        ContractKind::Caravan => "Escort Capital Caravan".to_owned(),
        ContractKind::Trial => format!("Guild Trial: {name}"),
    }
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn default_fallback_template() -> QuestPoolTemplate {
    QuestPoolTemplate {
        pool_name: "fallback".to_owned(),
        professions: Vec::new(),
        kind: ContractKind::Hunt,
        target: "minecraft:zombie".to_owned(),
        min: 4,
        max: 8,
        reward_per: 1.0,
        weight: 10,
        min_tier: 1,
        stories: vec!["quest.guildmark.story.village.hunt.0".to_owned()],
    }
}

fn default_quest_templates() -> Vec<QuestPoolTemplate> {
    vec![
        QuestPoolTemplate {
            pool_name: "village".to_owned(),
            professions: Vec::new(),
            kind: ContractKind::Hunt,
            target: "minecraft:zombie".to_owned(),
            min: 4,
            max: 8,
            reward_per: 1.0,
            weight: 10,
            min_tier: 1,
            stories: vec!["quest.guildmark.story.village.hunt.0".to_owned()],
        },
        QuestPoolTemplate {
            pool_name: "village".to_owned(),
            professions: Vec::new(),
            kind: ContractKind::Bounty,
            target: "guildmark:outlaw".to_owned(),
            min: 1,
            max: 1,
            reward_per: 15.0,
            weight: 6,
            min_tier: 1,
            stories: vec!["quest.guildmark.story.bounty.0".to_owned()],
        },
        QuestPoolTemplate {
            pool_name: "village".to_owned(),
            professions: Vec::new(),
            kind: ContractKind::Fetch,
            target: "minecraft:bread".to_owned(),
            min: 6,
            max: 12,
            reward_per: 0.3,
            weight: 6,
            min_tier: 1,
            stories: vec!["quest.guildmark.story.village.fetch.bread.0".to_owned()],
        },
        QuestPoolTemplate {
            pool_name: "cartographer".to_owned(),
            professions: vec!["minecraft:cartographer".to_owned()],
            kind: ContractKind::Explore,
            target: "minecraft:compass".to_owned(),
            min: 2,
            max: 4,
            reward_per: 4.0,
            weight: 8,
            min_tier: 1,
            stories: vec!["quest.guildmark.story.cartographer.chart.0".to_owned()],
        },
        QuestPoolTemplate {
            pool_name: "village".to_owned(),
            professions: Vec::new(),
            kind: ContractKind::Escort,
            target: "minecraft:villager".to_owned(),
            min: 1,
            max: 1,
            reward_per: 10.0,
            weight: 4,
            min_tier: 1,
            stories: vec!["quest.guildmark.story.village.escort.0".to_owned()],
        },
    ]
}

fn default_loot_modifiers() -> Vec<LootModifierRule> {
    vec![
        LootModifierRule {
            modifier_id: "weapons_simple_dungeon".to_owned(),
            modifier_type: "neoforge:add_table".to_owned(),
            loot_table_id: "minecraft:chests/simple_dungeon".to_owned(),
            inject_table: "guildmark:inject/weapons_common".to_owned(),
        },
        LootModifierRule {
            modifier_id: "weapons_ancient_city".to_owned(),
            modifier_type: "neoforge:add_table".to_owned(),
            loot_table_id: "minecraft:chests/ancient_city".to_owned(),
            inject_table: "guildmark:inject/weapons_rich".to_owned(),
        },
        LootModifierRule {
            modifier_id: "scrolls_rich_ancient_city".to_owned(),
            modifier_type: "neoforge:add_table".to_owned(),
            loot_table_id: "minecraft:chests/ancient_city".to_owned(),
            inject_table: "guildmark:inject/scrolls_rich".to_owned(),
        },
        LootModifierRule {
            modifier_id: "herb_fern".to_owned(),
            modifier_type: "neoforge:add_table".to_owned(),
            loot_table_id: "minecraft:blocks/fern".to_owned(),
            inject_table: "guildmark:inject/herb_wild".to_owned(),
        },
    ]
}

// ── Zero-Dependency JSON Loader for `quest_pool/` & `loot_modifiers/` ────────────────────────────

fn load_quest_pools_dir(dir: &Path) -> Vec<QuestPoolTemplate> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    paths.sort();

    let mut out = Vec::new();
    for path in paths {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Some(root) = parse_json(&text) else {
            continue;
        };
        let pool_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("pool")
            .to_owned();
        let professions: Vec<String> = root
            .get("professions")
            .and_then(JsonValue::as_array)
            .map_or_else(Vec::new, |arr| {
                arr.iter()
                    .filter_map(JsonValue::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            });

        let Some(items) = root.get("entries").and_then(JsonValue::as_array) else {
            continue;
        };
        for item in items {
            let Some(kind_str) = item.get("type").and_then(JsonValue::as_str) else {
                continue;
            };
            let Some(kind) = ContractKind::parse(kind_str) else {
                continue;
            };
            let target = item
                .get("target")
                .and_then(JsonValue::as_str)
                .unwrap_or("minecraft:zombie")
                .to_owned();
            let min = item
                .get("min")
                .and_then(JsonValue::as_f64)
                .map_or(1, |v| v.max(1.0) as u32);
            let max = item
                .get("max")
                .and_then(JsonValue::as_f64)
                .map_or(min, |v| (v.max(1.0) as u32).max(min));
            let reward_per = item
                .get("reward_per")
                .and_then(JsonValue::as_f64)
                .map_or(1.0, |v| v.max(0.0) as f32);
            let weight = item
                .get("weight")
                .and_then(JsonValue::as_f64)
                .map_or(10, |v| v.max(1.0) as u32);
            let min_tier = item
                .get("min_tier")
                .and_then(JsonValue::as_f64)
                .map_or(1, |v| v.clamp(1.0, 3.0) as u8);
            let stories = item
                .get("stories")
                .and_then(JsonValue::as_array)
                .map_or_else(Vec::new, |arr| {
                    arr.iter()
                        .filter_map(JsonValue::as_str)
                        .map(ToOwned::to_owned)
                        .collect()
                });

            out.push(QuestPoolTemplate {
                pool_name: pool_name.clone(),
                professions: professions.clone(),
                kind,
                target,
                min,
                max,
                reward_per,
                weight,
                min_tier,
                stories,
            });
        }
    }
    out
}

fn load_loot_modifiers_dir(dir: &Path) -> Vec<LootModifierRule> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    paths.sort();

    let mut out = Vec::new();
    for path in paths {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Some(root) = parse_json(&text) else {
            continue;
        };
        let modifier_id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("modifier")
            .to_owned();
        let Some(modifier_type) = root.get("type").and_then(JsonValue::as_str) else {
            continue;
        };
        let Some(inject_table) = root.get("table").and_then(JsonValue::as_str) else {
            continue;
        };
        let Some(loot_table_id) = root
            .get("condition")
            .and_then(|c| c.get("loot_table_id"))
            .and_then(JsonValue::as_str)
        else {
            continue;
        };
        out.push(LootModifierRule {
            modifier_id,
            modifier_type: modifier_type.to_owned(),
            loot_table_id: loot_table_id.to_owned(),
            inject_table: inject_table.to_owned(),
        });
    }
    out
}

#[derive(Debug)]
enum JsonValue {
    Null,
    Bool,
    Number(f64),
    Str(String),
    Array(Vec<Self>),
    Object(Vec<(String, Self)>),
}

impl JsonValue {
    fn get(&self, key: &str) -> Option<&Self> {
        let Self::Object(entries) = self else {
            return None;
        };
        entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    const fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(n) => Some(*n),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[Self]> {
        match self {
            Self::Array(a) => Some(a.as_slice()),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    const fn new(src: &'a str) -> Self {
        Self {
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Option<JsonValue> {
        self.skip_ws();
        match self.peek()? {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => self.parse_string().map(JsonValue::Str),
            b't' => self.consume_lit(b"true").then_some(JsonValue::Bool),
            b'f' => self.consume_lit(b"false").then_some(JsonValue::Bool),
            b'n' => self.consume_lit(b"null").then_some(JsonValue::Null),
            b'-' | b'0'..=b'9' => self.parse_number().map(JsonValue::Number),
            _ => None,
        }
    }

    fn consume_lit(&mut self, lit: &[u8]) -> bool {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            true
        } else {
            false
        }
    }

    fn parse_object(&mut self) -> Option<JsonValue> {
        self.pos += 1; // '{'
        let mut entries = Vec::new();
        loop {
            self.skip_ws();
            if self.peek() == Some(b'}') {
                self.pos += 1;
                return Some(JsonValue::Object(entries));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return None;
            }
            self.pos += 1;
            let val = self.parse_value()?;
            entries.push((key, val));
            self.skip_ws();
            match self.peek()? {
                b',' => self.pos += 1,
                b'}' => {
                    self.pos += 1;
                    return Some(JsonValue::Object(entries));
                }
                _ => return None,
            }
        }
    }

    fn parse_array(&mut self) -> Option<JsonValue> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.peek() == Some(b']') {
                self.pos += 1;
                return Some(JsonValue::Array(items));
            }
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek()? {
                b',' => self.pos += 1,
                b']' => {
                    self.pos += 1;
                    return Some(JsonValue::Array(items));
                }
                _ => return None,
            }
        }
    }

    fn parse_string(&mut self) -> Option<String> {
        if self.peek() != Some(b'"') {
            return None;
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            if b == b'"' {
                return Some(out);
            }
            if b == b'\\' {
                let esc = *self.bytes.get(self.pos)?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let hex = self.bytes.get(self.pos..self.pos + 4)?;
                        self.pos += 4;
                        let hex_str = std::str::from_utf8(hex).ok()?;
                        let code = u32::from_str_radix(hex_str, 16).ok()?;
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        }
                    }
                    other => out.push(char::from(other)),
                }
            } else if b < 0x80 {
                out.push(char::from(b));
            } else {
                // Multi-byte UTF-8 sequence starting at `self.pos - 1`.
                let start = self.pos - 1;
                let rest = std::str::from_utf8(&self.bytes[start..]).ok()?;
                let ch = rest.chars().next()?;
                out.push(ch);
                self.pos = start + ch.len_utf8();
            }
        }
        None
    }

    fn parse_number(&mut self) -> Option<f64> {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if matches!(b, b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                self.pos += 1;
            } else {
                break;
            }
        }
        std::str::from_utf8(&self.bytes[start..self.pos])
            .ok()?
            .parse::<f64>()
            .ok()
    }
}

fn parse_json(src: &str) -> Option<JsonValue> {
    let mut p = JsonParser::new(src);
    p.parse_value()
}

#[cfg(test)]
mod tests {
    use super::*;
    use guildmark_protocol::d2_contracts::{
        ALL_D2_SOUND_KEYS, PIN_COLOR_PALETTE, QuestC2S, WorldMapC2S,
    };

    #[test]
    fn loads_real_quest_pools_and_loot_modifiers_and_verifies_sounds_json() -> Result<(), String> {
        let dev_root = Path::new(DEFAULT_DEV_RESOURCES_DIR);
        if dev_root.join("data").join("guildmark").is_dir() {
            let catalog = ContractPoolCatalog::load_from_resources_dir(dev_root);
            assert!(catalog.loaded_from_disk());
            assert_eq!(catalog.templates().len(), 125);
            assert_eq!(catalog.loot_modifiers().len(), 29);
            assert_ne!(
                catalog
                    .modifiers_for_loot_table("minecraft:chests/ancient_city")
                    .len(),
                0
            );

            // Verify every single D2 sound event key exists verbatim in real `assets/guildmark/sounds.json`.
            let sounds_path = dev_root.join("assets").join("guildmark").join("sounds.json");
            let sounds_text = fs::read_to_string(&sounds_path).map_err(|e| e.to_string())?;
            for key in ALL_D2_SOUND_KEYS {
                let needle = format!("\"{key}\"");
                assert!(
                    sounds_text.contains(&needle),
                    "D2 sound key {key} missing from sounds.json"
                );
            }
        }

        // Offline fallback catalog must always stay populated and deterministic.
        let fallback = ContractPoolCatalog::fallback_default();
        assert!(!fallback.loaded_from_disk());
        assert_ne!(fallback.templates().len(), 0);
        assert_ne!(fallback.loot_modifiers().len(), 0);
        Ok(())
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn coop_128_block_shared_progress_and_independent_rewards() -> Result<(), String> {
        let mut engine = ContractAndAtlasEngine::new(42_4242, ContractPoolCatalog::fallback_default());
        let alice = "player-alice";
        let bob = "player-bob";
        let charlie = "player-charlie";

        // Generate board offers and inject a deterministic shared Hunt offer for testing.
        let board_pkt = engine.generate_board_offers(10, "Ambervale Board", 0, 0, 4, alice);
        let QuestS2C::BoardListings { offers, .. } = board_pkt else {
            return Err("expected BoardListings".to_owned());
        };
        assert_ne!(offers.len(), 0);

        // Inject a known Hunt offer (2 zombies).
        let known_offer_id = 9999;
        engine.board_offers.entry(10).or_default().push(ContractOffer {
            offer_id: known_offer_id,
            board_id: 10,
            kind: ContractKind::Hunt,
            rank: AdventurerRank::E,
            is_trial: false,
            poster: "Maren the Weaponsmith".into(),
            title: "Hunt 2 Zombies".into(),
            target_key: "minecraft:zombie".into(),
            required_count: 2,
            reward_marks: 20,
            reward_xp: 200,
            deadline_days: 3,
            story_key: "quest.guildmark.story.village.hunt.0".into(),
            destination: None,
        });

        // Alice accepts and shares with Bob and Charlie.
        let accepted = engine
            .accept_contract(alice, 10, known_offer_id, true, &[bob, charlie], 1000)
            .map_err(|e| format!("accept failed: {e:?}"))?;
        assert_eq!(accepted.len(), 3);
        let QuestS2C::ContractUpdated { contract, .. } = &accepted[0].1 else {
            return Err("expected ContractUpdated".to_owned());
        };
        assert!(contract.shared_party);
        assert_eq!(contract.participant_count, 3);
        let contract_id = contract.contract_id;

        // Kill 1: Alice at (0, 64, 0); Bob is 120 blocks away (<= 128 -> credited!),
        // Charlie is 160 blocks away (> 128 -> NOT credited!).
        let nearby = [
            PlayerLocation {
                uuid: bob,
                pos: [120.0, 64.0, 0.0],
            },
            PlayerLocation {
                uuid: charlie,
                pos: [160.0, 64.0, 0.0],
            },
        ];
        let kill1 = engine.record_kill_or_objective(
            alice,
            [0.0, 64.0, 0.0],
            "minecraft:zombie",
            Some(ContractKind::Hunt),
            &nearby,
            1,
        );
        let credited_uuids: Vec<&str> = kill1.iter().map(|(u, _)| u.as_str()).collect();
        assert!(credited_uuids.contains(&alice));
        assert!(credited_uuids.contains(&bob));
        assert!(!credited_uuids.contains(&charlie));

        // Kill 2 by Bob at (100, 64, 0) while Alice is 128 blocks away (exact boundary -> credited!).
        let kill2 = engine.record_kill_or_objective(
            bob,
            [100.0, 64.0, 0.0],
            "minecraft:zombie",
            Some(ContractKind::Hunt),
            &[PlayerLocation {
                uuid: alice,
                pos: [-28.0, 64.0, 0.0],
            }],
            1,
        );
        assert_eq!(kill2.len(), 2);
        for (_, msg) in &kill2 {
            let QuestS2C::ContractUpdated { contract, .. } = msg else {
                return Err("expected ReadyToTurnIn update".to_owned());
            };
            assert_eq!(contract.progress, 2);
            assert_eq!(contract.status, ContractStatus::ReadyToTurnIn);
        }

        // Force Rank D on contract so both players receive guaranteed independently rolled Relics.
        if let Some(c) = engine.active_contracts.get_mut(&contract_id) {
            c.summary.rank = AdventurerRank::D;
        }
        let payouts = engine
            .turn_in_contract(
                alice,
                10,
                contract_id,
                [0.0, 64.0, 0.0],
                &[
                    PlayerLocation {
                        uuid: bob,
                        pos: [50.0, 64.0, 0.0],
                    },
                    PlayerLocation {
                        uuid: charlie,
                        pos: [300.0, 64.0, 0.0],
                    },
                ],
                5000,
            )
            .map_err(|e| format!("turn_in failed: {e:?}"))?;

        assert_eq!(payouts.len(), 2);
        let mut relic_ids = Vec::new();
        for (uid, msg) in &payouts {
            assert!(uid == alice || uid == bob);
            let QuestS2C::ContractCompleted { payout, rank, .. } = msg else {
                return Err("expected ContractCompleted".to_owned());
            };
            assert_eq!(payout.marks_awarded, 20);
            assert_eq!(payout.xp_awarded, 200);
            assert!(payout.party_shared);
            assert!(rank.level >= 3);
            let Some(relic) = payout.relic_reward.as_ref() else {
                return Err("expected independent relic reward".to_owned());
            };
            relic_ids.push(relic.id);
        }
        assert_ne!(
            relic_ids[0], relic_ids[1],
            "each Co-Op player gets an independent RelicId"
        );
        assert_eq!(engine.rank_of(alice).guild_marks, 20);
        assert_eq!(engine.rank_of(bob).guild_marks, 20);
        assert_eq!(engine.rank_of(charlie).guild_marks, 0);
        Ok(())
    }

    #[test]
    fn relic_rolling_and_loot_modifier_resolution() -> Result<(), String> {
        let mut engine = ContractAndAtlasEngine::new(777, ContractPoolCatalog::fallback_default());
        let alice = "player-alice";

        let Some(relic) =
            engine.roll_loot_table_relic(alice, "minecraft:chests/ancient_city", 4)
        else {
            return Err("expected ancient_city loot modifier to roll a relic".to_owned());
        };
        assert!(relic.rarity >= RelicRarity::Rare);
        assert_eq!(relic.affixes.len(), relic.rarity.affix_count());
        assert!(relic.source_table.contains("guildmark:inject/"));

        let cache_pkt = engine.open_relic_cache(alice, RelicRarity::Epic);
        let QuestS2C::RelicAwarded { relic, sfx_cue } = cache_pkt else {
            return Err("expected RelicAwarded".to_owned());
        };
        assert!(relic.rarity >= RelicRarity::Epic);
        assert_eq!(relic.affixes.len(), relic.rarity.affix_count());
        assert_eq!(sfx_cue, SFX_UI_FOE_VANQUISHED);
        assert_eq!(engine.relics_of(alice).len(), 2);
        Ok(())
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn shared_fog_of_war_region_discovery_and_sqlite_v0003_roundtrip() -> Result<(), String> {
        let conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
        ContractAndAtlasEngine::apply_v0003_schema(&conn).map_err(|e| e.to_string())?;
        ContractAndAtlasEngine::apply_v0003_schema(&conn).map_err(|e| e.to_string())?;

        let mut engine = ContractAndAtlasEngine::new(99_001, ContractPoolCatalog::fallback_default());
        let alice = "player-alice";
        let bob = "player-bob";

        let outcome = engine.reveal_position(
            alice,
            "Alice",
            1620,
            -480,
            96,
            8001,
            RegionKind::Marsh,
            "The Drowned Fens",
            68,
            1_730_000_000,
        );
        assert!(outcome.newly_discovered);
        assert!(outcome.map_event.is_some());
        assert!(outcome.tale_event.is_some());
        assert!(outcome.ambience_event.is_some());
        assert!(engine.is_block_revealed(1620, -480));
        assert_eq!(engine.discovered_region_count(), 1);

        let outcome2 = engine.reveal_position(
            bob,
            "Bob",
            1624,
            -476,
            64,
            8001,
            RegionKind::Marsh,
            "The Drowned Fens",
            68,
            1_730_000_050,
        );
        assert!(!outcome2.newly_discovered);

        let _ = engine.place_pin(
            alice,
            PinKind::Wardfire,
            1600,
            -450,
            PinKind::Wardfire.default_color_rgb(),
            "Fenwatch Shrine".into(),
            true,
        );
        let _ = engine.place_pin(
            alice,
            PinKind::Custom,
            1650,
            -490,
            PIN_COLOR_PALETTE[2],
            "Alice Secret Stash".into(),
            false,
        );

        let _ = engine.grant_guild_xp_and_marks(alice, 125, 90);
        let _ = engine.roll_relic(alice, 3, RelicRarity::Rare, "guildmark:inject/weapons_rich");
        let _ = engine.generate_board_offers(5, "Oakridge Board", 0, 0, 2, alice);
        let first_offer = engine.board_offers[&5][0].offer_id;
        let _ = engine
            .accept_contract(alice, 5, first_offer, true, &[bob], 2000)
            .map_err(|e| format!("accept failed: {e:?}"))?;

        engine.save_to_db(&conn).map_err(|e| e.to_string())?;
        let reloaded = ContractAndAtlasEngine::load_from_db(
            &conn,
            99_001,
            ContractPoolCatalog::fallback_default(),
        )
        .map_err(|e| e.to_string())?;

        assert_eq!(reloaded.rank_of(alice).guild_marks, 125);
        assert_eq!(reloaded.rank_of(alice).level, 2);
        assert_eq!(reloaded.discovered_region_count(), 1);
        assert!(reloaded.is_block_revealed(1620, -480));
        assert_eq!(reloaded.relics_of(alice).len(), 1);
        assert_eq!(reloaded.tales_of(alice).len(), 1);
        assert_eq!(reloaded.active_contracts_for(alice).len(), 1);
        assert_eq!(reloaded.active_contracts_for(bob).len(), 1);

        let bob_sync = reloaded.build_full_map_sync(bob);
        let wire_roundtrip =
            WorldMapS2C::decode(&bob_sync.encode()).map_err(|e| e.to_string())?;
        let WorldMapS2C::FullSync {
            regions,
            fog_tiles,
            pins,
        } = wire_roundtrip
        else {
            return Err("expected FullSync".to_owned());
        };
        assert_eq!(regions.len(), 1);
        assert_eq!(regions[0].name, "The Drowned Fens");
        assert_ne!(fog_tiles.len(), 0);
        assert_eq!(pins.len(), 1);
        assert_eq!(pins[0].label, "Fenwatch Shrine");

        let q_pkt = QuestC2S::AcceptContract {
            board_id: 5,
            offer_id: 1,
            share_with_party: true,
        };
        assert_eq!(QuestC2S::decode(&q_pkt.encode()), Ok(q_pkt));
        let m_pkt = WorldMapC2S::SetMapOpen { open: true };
        assert_eq!(WorldMapC2S::decode(&m_pkt.encode()), Ok(m_pkt));
        Ok(())
    }

    #[test]
    fn ambient_street_lamps_and_district_ambience_cues() {
        let mut engine = ContractAndAtlasEngine::new(1234, ContractPoolCatalog::fallback_default());
        let pos = [10, 70, 20];
        let u = engine.register_or_toggle_lamp(pos, false, true);
        assert_eq!(u.state, LampState::Catching);
        assert_eq!(u.sfx_cue.as_deref(), Some(SFX_LAMP_LIGHT));

        let mut settled = Vec::new();
        for _ in 0..LAMP_CATCH_TICKS {
            settled.extend(engine.tick_lamps(14_000));
        }
        assert_eq!(settled.len(), 1);
        assert_eq!(settled[0].state, LampState::Lit);

        let dawn = engine.tick_lamps(1_000);
        assert_eq!(dawn.len(), 1);
        assert_eq!(dawn[0].state, LampState::Dying);
        assert_eq!(dawn[0].sfx_cue.as_deref(), Some(SFX_LAMP_HISS));

        let harbour_cue = engine.district_ambience_cue(
            AmbienceDistrict::Harbour,
            true,
            RegionKind::Sea,
            false,
            None,
        );
        assert_eq!(harbour_cue.sound_event, SFX_AMB_HARBOUR_WATER);
    }

    #[test]
    fn rank_trial_promotion_from_f_to_e() -> Result<(), String> {
        let mut engine = ContractAndAtlasEngine::new(55_123, ContractPoolCatalog::fallback_default());
        let alice = "player-alice";

        // Reach Level 3 (min_level for Rank E): 75 (L1->L2) + 100 (L2->L3) = 175 XP.
        let r = engine.grant_guild_xp_and_marks(alice, 0, 175);
        assert_eq!(r.level, 3);
        assert_eq!(r.rank, AdventurerRank::F);
        assert_eq!(r.trial_ready(), Some(AdventurerRank::E));

        // Board automatically lists the Rank E promotion trial.
        let QuestS2C::BoardListings { offers, .. } =
            engine.generate_board_offers(20, "Guild Hall", 0, 0, 2, alice)
        else {
            return Err("expected BoardListings".to_owned());
        };
        let Some(trial_offer) = offers.iter().find(|o| o.is_trial) else {
            return Err("expected Rank E trial offer".to_owned());
        };
        assert_eq!(trial_offer.rank, AdventurerRank::E);

        let accepted = engine
            .accept_contract(alice, 20, trial_offer.offer_id, false, &[], 100)
            .map_err(|e| format!("accept trial failed: {e:?}"))?;
        let QuestS2C::ContractUpdated { contract, .. } = &accepted[0].1 else {
            return Err("expected ContractUpdated".to_owned());
        };
        let cid = contract.contract_id;

        // Slay trial champion target (`minecraft:zombie`).
        let progress = engine.record_kill_or_objective(
            alice,
            [10.0, 64.0, 10.0],
            AdventurerRank::E.trial_target(),
            None,
            &[],
            1,
        );
        assert_eq!(progress.len(), 1);

        // Turn in trial -> promoted from F to E with guaranteed Relic reward.
        let completed = engine
            .turn_in_contract(alice, 20, cid, [0.0, 64.0, 0.0], &[], 500)
            .map_err(|e| format!("turn_in trial failed: {e:?}"))?;
        let QuestS2C::ContractCompleted {
            payout,
            rank,
            sfx_cue,
        } = &completed[0].1
        else {
            return Err("expected ContractCompleted".to_owned());
        };
        assert!(payout.promoted);
        assert_eq!(payout.new_rank, AdventurerRank::E);
        assert_eq!(rank.rank, AdventurerRank::E);
        assert!(payout.relic_reward.is_some());
        assert_eq!(sfx_cue, SFX_UI_FOE_VANQUISHED);
        Ok(())
    }
}
