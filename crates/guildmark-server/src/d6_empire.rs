//! Authoritative Slice D6 runtime: 5-Era Living Empire Expansion, Realms,
//! Vassals, Dynasties, Royal Council, Territorial Wars, Grand Sieges, and
//! multi-stage Era V World-Wonders (`guildmark-server`).
//!
//! Persists into `<world>/guildmark/chronicle.sqlite` via [`MIGRATION_V0007_SQL`]
//! (`empire_realms`, `empire_vassals`, `empire_dynasties`, `empire_council`,
//! `empire_wars`, `world_wonders`) and emits crash-safe `pending_block_mutations`
//! batch descriptors alongside live `(world_era, built_wonders_mask)` updates for
//! `punypumpkin:continental_lod` v3 synchronization.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};

use guildmark_protocol::d6_empire::{
    CharterPath, CityTier, CivicEdict, CouncilDecreeKind, CouncilMemberSummary, CouncilOffice,
    DiplomaticStance, DynastySummary, EmpireC2S, EmpireEra, EmpireS2C, FealtyTier, MAX_WONDER_BIT,
    RealmSummary, RegimentKind, RivalPower, SFX_BATTLE_VICTORY, SFX_CHARTER_FOUNDED,
    SFX_COUNCIL_DECREE, SFX_DYNASTY_SUCCESSION, SFX_ERA_ASCENDED, SFX_PEACE_SIGNED,
    SFX_TREASURY_COINS, SFX_VASSAL_FEALTY, SFX_WAR_DECLARED, SFX_WONDER_COMPLETED,
    SFX_WONDER_STAGE, VassalSummary, WarFrontSummary, WarStatus, WonderKind, WonderStage,
    WorldWonderSummary, wonder_bit_mask,
};
use rusqlite::{Connection, OptionalExtension, params};

use crate::db::DbError;

/// Forward-only idempotent SQLite schema migration (`V0007__slice_d6_empire`) creating
/// all 6 Living Empire persistence tables.
pub const MIGRATION_V0007_SQL: &str = r"
CREATE TABLE IF NOT EXISTS empire_realms (
    realm_id       INTEGER PRIMARY KEY,
    name           TEXT NOT NULL UNIQUE,
    founder_uuid   TEXT NOT NULL,
    founder_name   TEXT NOT NULL,
    charter_path   INTEGER NOT NULL,
    era            INTEGER NOT NULL DEFAULT 1 CHECK (era BETWEEN 1 AND 5),
    tier           INTEGER NOT NULL DEFAULT 1 CHECK (tier BETWEEN 1 AND 5),
    capital_x      INTEGER NOT NULL,
    capital_y      INTEGER NOT NULL,
    capital_z      INTEGER NOT NULL,
    treasury       INTEGER NOT NULL DEFAULT 0,
    tax_rate_bps   INTEGER NOT NULL DEFAULT 1000,
    daily_income   INTEGER NOT NULL DEFAULT 0,
    morale         INTEGER NOT NULL DEFAULT 65,
    prosperity     INTEGER NOT NULL DEFAULT 35,
    population     INTEGER NOT NULL DEFAULT 12,
    edicts_mask    INTEGER NOT NULL DEFAULT 0,
    regiments_csv  TEXT NOT NULL DEFAULT '',
    founded_day    INTEGER NOT NULL DEFAULT 0,
    last_tick_day  INTEGER NOT NULL DEFAULT -1
);

CREATE TABLE IF NOT EXISTS empire_vassals (
    vassal_id       INTEGER PRIMARY KEY,
    realm_id        INTEGER NOT NULL REFERENCES empire_realms(realm_id) ON DELETE CASCADE,
    settlement_name TEXT NOT NULL,
    fealty          INTEGER NOT NULL DEFAULT 2,
    loyalty         INTEGER NOT NULL DEFAULT 75,
    tribute_marks   INTEGER NOT NULL DEFAULT 25,
    garrison_power  INTEGER NOT NULL DEFAULT 22,
    pos_x           INTEGER NOT NULL,
    pos_y           INTEGER NOT NULL,
    pos_z           INTEGER NOT NULL,
    sworn_day       INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS empire_dynasties (
    dynasty_id   INTEGER PRIMARY KEY,
    realm_id     INTEGER NOT NULL UNIQUE REFERENCES empire_realms(realm_id) ON DELETE CASCADE,
    house_name   TEXT NOT NULL,
    motto        TEXT NOT NULL,
    monarch_name TEXT NOT NULL,
    monarch_age  INTEGER NOT NULL DEFAULT 28,
    generation   INTEGER NOT NULL DEFAULT 1,
    legitimacy   INTEGER NOT NULL DEFAULT 80,
    heir_name    TEXT,
    heir_age     INTEGER NOT NULL DEFAULT 0,
    founded_day  INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS empire_council (
    member_id          INTEGER PRIMARY KEY,
    realm_id           INTEGER NOT NULL REFERENCES empire_realms(realm_id) ON DELETE CASCADE,
    office             INTEGER NOT NULL,
    holder_name        TEXT NOT NULL,
    skill_level        INTEGER NOT NULL DEFAULT 3,
    active_decree      INTEGER,
    decree_expires_day INTEGER NOT NULL DEFAULT 0,
    UNIQUE (realm_id, office)
);

CREATE TABLE IF NOT EXISTS empire_wars (
    war_id           INTEGER PRIMARY KEY,
    realm_id         INTEGER NOT NULL REFERENCES empire_realms(realm_id) ON DELETE CASCADE,
    rival            INTEGER NOT NULL,
    stance           INTEGER NOT NULL DEFAULT 6,
    status           INTEGER NOT NULL DEFAULT 1,
    war_score        INTEGER NOT NULL DEFAULT 0,
    our_army_power   INTEGER NOT NULL DEFAULT 40,
    enemy_army_power INTEGER NOT NULL DEFAULT 55,
    supply_rating    INTEGER NOT NULL DEFAULT 100,
    siege_progress   INTEGER NOT NULL DEFAULT 0,
    pending_repairs  INTEGER NOT NULL DEFAULT 0,
    started_day      INTEGER NOT NULL DEFAULT 0,
    last_tick_day    INTEGER NOT NULL DEFAULT -1
);

CREATE TABLE IF NOT EXISTS world_wonders (
    wonder_id             INTEGER PRIMARY KEY,
    realm_id              INTEGER NOT NULL REFERENCES empire_realms(realm_id) ON DELETE CASCADE,
    kind                  INTEGER NOT NULL,
    name                  TEXT NOT NULL,
    wonder_bit            INTEGER NOT NULL UNIQUE CHECK (wonder_bit BETWEEN 0 AND 63),
    stage                 INTEGER NOT NULL DEFAULT 0 CHECK (stage BETWEEN 0 AND 4),
    anchor_x              INTEGER NOT NULL,
    anchor_y              INTEGER NOT NULL,
    anchor_z              INTEGER NOT NULL,
    resources_contributed INTEGER NOT NULL DEFAULT 0,
    resources_required    INTEGER NOT NULL DEFAULT 1000,
    completed             INTEGER NOT NULL DEFAULT 0,
    started_day           INTEGER NOT NULL DEFAULT 0,
    completed_day         INTEGER
);

CREATE INDEX IF NOT EXISTS idx_empire_vassals_realm ON empire_vassals(realm_id);
CREATE INDEX IF NOT EXISTS idx_empire_council_realm ON empire_council(realm_id);
CREATE INDEX IF NOT EXISTS idx_empire_wars_realm ON empire_wars(realm_id);
CREATE INDEX IF NOT EXISTS idx_world_wonders_realm ON world_wonders(realm_id);
";

/// Starting Guild Marks granted to a newly chartered Realm treasury.
const CHARTER_STARTER_TREASURY: i64 = 120;
/// Maximum allowed tax rate in basis points (`35.0%`).
const MAX_TAX_RATE_BPS: u16 = 3500;
/// Base architectural footprint radius matching `guildmark_world::silhouette` (`dist <= 22.0`).
const WONDER_SILHOUETTE_RADIUS: i32 = 22;

/// Crash-safe `pending_block_mutations` batch descriptor emitted whenever a World-Wonder
/// lays its foundation, crosses a construction stage, or completes its Horizon monument.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WonderBlockMutationBatch {
    /// Mutation kind written into `pending_block_mutations.kind`.
    pub kind: String,
    /// Persistent `wonder_id`.
    pub wonder_id: i64,
    /// Monument archetype.
    pub wonder_kind: WonderKind,
    /// Horizon bit index (`0..=63`) in `built_wonders_mask`.
    pub wonder_bit: u8,
    /// Stage whose vertical masonry span is materialized by this batch.
    pub stage: WonderStage,
    /// Plinth anchor coordinates `[x, y, z]`.
    pub anchor_pos: [i32; 3],
    /// Inclusive lower block Y for this vertical slice.
    pub y_min: i32,
    /// Inclusive upper block Y for this vertical slice.
    pub y_max: i32,
    /// Horizontal placement radius in blocks.
    pub radius: i32,
    /// Estimated deterministic block count in this vertical masonry span.
    pub block_count: u32,
    /// Self-contained JSON payload written to `pending_block_mutations.payload_json`.
    pub payload_json: String,
}

impl WonderBlockMutationBatch {
    /// Builds a deterministic batch descriptor for one World-Wonder stage slice.
    #[must_use]
    pub fn for_stage(
        wonder_id: i64,
        wonder_kind: WonderKind,
        wonder_bit: u8,
        stage: WonderStage,
        anchor_pos: [i32; 3],
    ) -> Self {
        let (dy_min, dy_max) = stage.vertical_span_offsets();
        let y_min = anchor_pos[1].saturating_add(dy_min);
        let y_max = anchor_pos[1].saturating_add(dy_max);
        let radius = match stage {
            WonderStage::Foundation => WONDER_SILHOUETTE_RADIUS,
            WonderStage::Masonry => 16,
            WonderStage::Framing => 10,
            WonderStage::Spire => 6,
            WonderStage::Completed => 5,
        };
        let height = (y_max - y_min + 1).max(1) as u32;
        let block_count = height.saturating_mul((radius * 2 + 1) as u32);
        let kind = if stage == WonderStage::Completed {
            "wonder_complete".to_owned()
        } else {
            "wonder_stage_build".to_owned()
        };
        let bit = wonder_bit & MAX_WONDER_BIT;
        let kind_id = wonder_kind.id();
        let mask_bit = wonder_bit_mask(bit);
        let stage_name = stage.display_name();
        let (ax, ay, az) = (anchor_pos[0], anchor_pos[1], anchor_pos[2]);
        let payload_json = format!(
            "{{\"wonder_id\":{wonder_id},\"wonder_kind\":\"{kind_id}\",\"wonder_bit\":{bit},\"mask_bit\":{mask_bit},\"stage\":\"{stage_name}\",\"anchor\":[{ax},{ay},{az}],\"y_min\":{y_min},\"y_max\":{y_max},\"radius\":{radius},\"block_count\":{block_count}}}"
        );
        Self {
            kind,
            wonder_id,
            wonder_kind,
            wonder_bit: bit,
            stage,
            anchor_pos,
            y_min,
            y_max,
            radius,
            block_count,
            payload_json,
        }
    }
}

/// Authoritative server side-effects produced by any [`EmpireEngine`] action.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EmpireOutcome {
    /// Whether the requested action succeeded.
    pub ok: bool,
    /// `EmpireS2C` packets to send/broadcast on `guildmark:empire`.
    pub messages: Vec<EmpireS2C>,
    /// Populated whenever `world_era` or `built_wonders_mask` changed, signalling
    /// `PunyPumpkin` to immediately re-broadcast `punypumpkin:continental_lod` v3.
    pub lod_sync: Option<(u8, u64)>,
    /// Newly emitted crash-safe `pending_block_mutations` batch descriptors.
    pub block_mutations: Vec<WonderBlockMutationBatch>,
}

/// Internal persistent record for a sovereign Realm.
#[derive(Clone, Debug)]
struct RealmRecord {
    realm_id: i64,
    name: String,
    founder_uuid: String,
    founder_name: String,
    charter_path: CharterPath,
    era: EmpireEra,
    tier: CityTier,
    capital_pos: [i32; 3],
    treasury: i64,
    tax_rate_bps: u16,
    daily_income: i64,
    morale: u8,
    prosperity: u32,
    population: u32,
    active_edicts: BTreeSet<CivicEdict>,
    regiments: Vec<RegimentKind>,
    founded_day: i64,
    last_tick_day: i64,
}

impl RealmRecord {
    fn to_summary(&self) -> RealmSummary {
        RealmSummary {
            realm_id: self.realm_id,
            name: self.name.clone(),
            founder_uuid: self.founder_uuid.clone(),
            founder_name: self.founder_name.clone(),
            charter_path: self.charter_path,
            era: self.era,
            tier: self.tier,
            capital_pos: self.capital_pos,
            treasury: self.treasury,
            tax_rate_bps: self.tax_rate_bps,
            daily_income: self.daily_income,
            morale: self.morale,
            prosperity: self.prosperity,
            population: self.population,
            active_edicts: self.active_edicts.iter().copied().collect(),
            founded_day: self.founded_day,
        }
    }

    fn edicts_mask(&self) -> u32 {
        let mut mask = 0u32;
        for &e in &self.active_edicts {
            mask |= e.bit();
        }
        mask
    }

    fn edicts_from_mask(mask: u32) -> BTreeSet<CivicEdict> {
        let mut set = BTreeSet::new();
        for e in CivicEdict::ALL {
            if (mask & e.bit()) != 0 {
                set.insert(e);
            }
        }
        set
    }

    fn regiments_csv(&self) -> String {
        let mut out = String::new();
        for (idx, &reg) in self.regiments.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            let _ = write!(out, "{}", reg as u8);
        }
        out
    }

    fn regiments_from_csv(csv: &str) -> Vec<RegimentKind> {
        csv.split(',')
            .filter_map(|tok| tok.trim().parse::<u8>().ok())
            .filter_map(|v| RegimentKind::from_u8(v).ok())
            .collect()
    }
}

/// Internal persistent record for a sworn Vassal Settlement.
#[derive(Clone, Debug)]
struct VassalRecord {
    vassal_id: i64,
    realm_id: i64,
    settlement_name: String,
    fealty: FealtyTier,
    loyalty: u8,
    tribute_marks: i64,
    garrison_power: u32,
    pos: [i32; 3],
    sworn_day: i64,
}

impl VassalRecord {
    fn to_summary(&self) -> VassalSummary {
        VassalSummary {
            vassal_id: self.vassal_id,
            realm_id: self.realm_id,
            settlement_name: self.settlement_name.clone(),
            fealty: self.fealty,
            loyalty: self.loyalty,
            tribute_marks: self.tribute_marks,
            garrison_power: self.garrison_power,
            pos: self.pos,
            sworn_day: self.sworn_day,
        }
    }
}

/// Internal persistent record for a Realm's ruling Dynasty.
#[derive(Clone, Debug)]
struct DynastyRecord {
    dynasty_id: i64,
    realm_id: i64,
    house_name: String,
    motto: String,
    monarch_name: String,
    monarch_age: u16,
    generation: u16,
    legitimacy: u8,
    heir_name: Option<String>,
    heir_age: u16,
    founded_day: i64,
}

impl DynastyRecord {
    fn to_summary(&self) -> DynastySummary {
        DynastySummary {
            dynasty_id: self.dynasty_id,
            realm_id: self.realm_id,
            house_name: self.house_name.clone(),
            motto: self.motto.clone(),
            monarch_name: self.monarch_name.clone(),
            monarch_age: self.monarch_age,
            generation: self.generation,
            legitimacy: self.legitimacy,
            heir_name: self.heir_name.clone(),
            heir_age: self.heir_age,
            founded_day: self.founded_day,
        }
    }
}

/// Internal persistent record for one Royal Council office seat.
#[derive(Clone, Debug)]
struct CouncilRecord {
    member_id: i64,
    realm_id: i64,
    office: CouncilOffice,
    holder_name: String,
    skill_level: u8,
    active_decree: Option<CouncilDecreeKind>,
    decree_expires_day: i64,
}

impl CouncilRecord {
    fn to_summary(&self) -> CouncilMemberSummary {
        CouncilMemberSummary {
            member_id: self.member_id,
            realm_id: self.realm_id,
            office: self.office,
            holder_name: self.holder_name.clone(),
            skill_level: self.skill_level,
            active_decree: self.active_decree,
            decree_expires_day: self.decree_expires_day,
        }
    }
}

/// Internal persistent record for a Territorial War Front.
#[derive(Clone, Debug)]
struct WarRecord {
    war_id: i64,
    realm_id: i64,
    rival: RivalPower,
    stance: DiplomaticStance,
    status: WarStatus,
    war_score: i32,
    our_army_power: u32,
    enemy_army_power: u32,
    supply_rating: u8,
    siege_progress: u8,
    pending_repairs: u32,
    started_day: i64,
    last_tick_day: i64,
}

impl WarRecord {
    fn to_summary(&self) -> WarFrontSummary {
        WarFrontSummary {
            war_id: self.war_id,
            realm_id: self.realm_id,
            rival: self.rival,
            stance: self.stance,
            status: self.status,
            war_score: self.war_score,
            our_army_power: self.our_army_power,
            enemy_army_power: self.enemy_army_power,
            supply_rating: self.supply_rating,
            siege_progress: self.siege_progress,
            pending_repairs: self.pending_repairs,
            started_day: self.started_day,
        }
    }
}

/// Internal persistent record for an Era V World-Wonder.
#[derive(Clone, Debug)]
struct WonderRecord {
    wonder_id: i64,
    realm_id: i64,
    kind: WonderKind,
    name: String,
    wonder_bit: u8,
    stage: WonderStage,
    anchor_pos: [i32; 3],
    resources_contributed: u32,
    resources_required: u32,
    completed: bool,
    started_day: i64,
    completed_day: Option<i64>,
}

impl WonderRecord {
    fn to_summary(&self) -> WorldWonderSummary {
        WorldWonderSummary {
            wonder_id: self.wonder_id,
            realm_id: self.realm_id,
            kind: self.kind,
            name: self.name.clone(),
            wonder_bit: self.wonder_bit,
            stage: self.stage,
            anchor_pos: self.anchor_pos,
            resources_contributed: self.resources_contributed,
            resources_required: self.resources_required,
            grid_mw: self.kind.grid_mw(),
            daily_dividend: self.kind.daily_dividend(),
            completed: self.completed,
            started_day: self.started_day,
            completed_day: self.completed_day,
        }
    }
}

/// Authoritative Slice 1–6 Living Empire state machine owned by `GuildmarkServer`.
#[derive(Clone, Debug)]
pub struct EmpireEngine {
    world_era: u8,
    built_wonders_mask: u64,
    realms: BTreeMap<i64, RealmRecord>,
    vassals: BTreeMap<i64, VassalRecord>,
    dynasties: BTreeMap<i64, DynastyRecord>,
    council: BTreeMap<(i64, CouncilOffice), CouncilRecord>,
    wars: BTreeMap<i64, WarRecord>,
    wonders: BTreeMap<i64, WonderRecord>,
    pending_block_mutations: Vec<WonderBlockMutationBatch>,
    next_realm_id: i64,
    next_vassal_id: i64,
    next_dynasty_id: i64,
    next_member_id: i64,
    next_war_id: i64,
    next_wonder_id: i64,
}

impl Default for EmpireEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl EmpireEngine {
    /// Creates an empty Era I Living Empire engine.
    #[must_use]
    pub fn new() -> Self {
        Self {
            world_era: EmpireEra::Charter.as_u8(),
            built_wonders_mask: 0,
            realms: BTreeMap::new(),
            vassals: BTreeMap::new(),
            dynasties: BTreeMap::new(),
            council: BTreeMap::new(),
            wars: BTreeMap::new(),
            wonders: BTreeMap::new(),
            pending_block_mutations: Vec::new(),
            next_realm_id: 1,
            next_vassal_id: 1,
            next_dynasty_id: 1,
            next_member_id: 1,
            next_war_id: 1,
            next_wonder_id: 1,
        }
    }

    /// Global highest World Era (`1..=5`) for immediate `punypumpkin:continental_lod` v3 sync.
    #[inline]
    #[must_use]
    pub const fn world_era(&self) -> u8 {
        self.world_era
    }

    /// Global 64-bit completed World-Wonders bitmask for immediate `continental_lod` v3 sync,
    /// matching `guildmark_world::silhouette::sample_chunk_structure`'s `1u64 << (wonder_id & 63)`.
    #[inline]
    #[must_use]
    pub const fn built_wonders_mask(&self) -> u64 {
        self.built_wonders_mask
    }

    /// Returns `true` when the Era V World-Wonder at `wonder_bit` (`0..=63`) is completed.
    #[inline]
    #[must_use]
    pub const fn is_wonder_built(&self, wonder_bit: u8) -> bool {
        (self.built_wonders_mask & wonder_bit_mask(wonder_bit)) != 0
    }

    /// Returns a slice of queued crash-safe block mutation batch descriptors awaiting persistence.
    #[must_use]
    pub fn peek_pending_block_mutations(&self) -> &[WonderBlockMutationBatch] {
        &self.pending_block_mutations
    }

    /// Drains all queued crash-safe block mutation batch descriptors for caller journaling.
    pub fn drain_pending_block_mutations(&mut self) -> Vec<WonderBlockMutationBatch> {
        std::mem::take(&mut self.pending_block_mutations)
    }

    /// Number of chartered realms currently tracked.
    #[must_use]
    pub fn realm_count(&self) -> usize {
        self.realms.len()
    }

    /// Looks up a realm summary by ID.
    #[must_use]
    pub fn realm_summary(&self, realm_id: i64) -> Option<RealmSummary> {
        self.realms.get(&realm_id).map(RealmRecord::to_summary)
    }

    /// Lists all sworn vassals belonging to `realm_id`.
    #[must_use]
    pub fn vassals_for_realm(&self, realm_id: i64) -> Vec<VassalSummary> {
        self.vassals
            .values()
            .filter(|v| v.realm_id == realm_id)
            .map(VassalRecord::to_summary)
            .collect()
    }

    /// Returns the ruling dynasty of `realm_id`, if founded.
    #[must_use]
    pub fn dynasty_for_realm(&self, realm_id: i64) -> Option<DynastySummary> {
        self.dynasties
            .values()
            .find(|d| d.realm_id == realm_id)
            .map(DynastyRecord::to_summary)
    }

    /// Lists all appointed Royal Council members for `realm_id`.
    #[must_use]
    pub fn council_for_realm(&self, realm_id: i64) -> Vec<CouncilMemberSummary> {
        self.council
            .values()
            .filter(|c| c.realm_id == realm_id)
            .map(CouncilRecord::to_summary)
            .collect()
    }

    /// Lists all war fronts associated with `realm_id`.
    #[must_use]
    pub fn wars_for_realm(&self, realm_id: i64) -> Vec<WarFrontSummary> {
        self.wars
            .values()
            .filter(|w| w.realm_id == realm_id)
            .map(WarRecord::to_summary)
            .collect()
    }

    /// Lists all World-Wonders commissioned or completed by `realm_id`.
    #[must_use]
    pub fn wonders_for_realm(&self, realm_id: i64) -> Vec<WorldWonderSummary> {
        self.wonders
            .values()
            .filter(|w| w.realm_id == realm_id)
            .map(WonderRecord::to_summary)
            .collect()
    }

    /// Builds a complete `EmpireS2C::OverviewSnapshot` for `realm_id` (or the first realm if `None`).
    #[must_use]
    pub fn build_overview_snapshot(&self, realm_id: Option<i64>) -> EmpireS2C {
        let target_id = realm_id.or_else(|| self.realms.keys().next().copied());
        let Some(rid) = target_id else {
            return EmpireS2C::OverviewSnapshot {
                world_era: self.world_era,
                built_wonders_mask: self.built_wonders_mask,
                realm: None,
                vassals: Vec::new(),
                dynasty: None,
                council: Vec::new(),
                wars: Vec::new(),
                wonders: Vec::new(),
            };
        };
        EmpireS2C::OverviewSnapshot {
            world_era: self.world_era,
            built_wonders_mask: self.built_wonders_mask,
            realm: self.realm_summary(rid),
            vassals: self.vassals_for_realm(rid),
            dynasty: self.dynasty_for_realm(rid),
            council: self.council_for_realm(rid),
            wars: self.wars_for_realm(rid),
            wonders: self.wonders_for_realm(rid),
        }
    }

    /// Single-entry dispatcher for incoming `EmpireC2S` packets on `guildmark:empire`.
    pub fn handle_c2s(
        &mut self,
        actor_uuid: &str,
        actor_name: &str,
        msg: &EmpireC2S,
        day: i64,
    ) -> EmpireOutcome {
        match msg {
            EmpireC2S::RequestOverview { realm_id } => EmpireOutcome {
                ok: true,
                messages: vec![self.build_overview_snapshot(*realm_id)],
                lod_sync: None,
                block_mutations: Vec::new(),
            },
            EmpireC2S::FoundRealm {
                name,
                path,
                capital_pos,
            } => self.found_realm(actor_uuid, actor_name, name, *path, *capital_pos, day),
            EmpireC2S::AdvanceEra { realm_id } => self.advance_era(*realm_id),
            EmpireC2S::ElevateCityTier { realm_id } => self.elevate_city_tier(*realm_id),
            EmpireC2S::TreasuryTransfer {
                realm_id,
                deposit,
                amount,
            } => self.transfer_treasury(*realm_id, *deposit, *amount),
            EmpireC2S::SetTaxRate {
                realm_id,
                tax_rate_bps,
            } => self.set_tax_rate(*realm_id, *tax_rate_bps),
            EmpireC2S::ToggleEdict { realm_id, edict } => self.toggle_edict(*realm_id, *edict),
            EmpireC2S::AnnexVassal {
                realm_id,
                settlement_name,
                fealty,
                pos,
            } => self.annex_vassal(*realm_id, settlement_name, *fealty, *pos, day),
            EmpireC2S::UpdateVassalFealty { vassal_id, fealty } => {
                self.update_vassal_fealty(*vassal_id, *fealty)
            }
            EmpireC2S::FoundOrUpdateDynasty {
                realm_id,
                house_name,
                motto,
                monarch_name,
                heir_name,
            } => self.found_or_update_dynasty(
                *realm_id,
                house_name,
                motto,
                monarch_name,
                heir_name.as_deref(),
                day,
            ),
            EmpireC2S::TriggerSuccession {
                realm_id,
                new_heir_name,
            } => self.trigger_succession(*realm_id, new_heir_name.as_deref(), day),
            EmpireC2S::AppointCouncil {
                realm_id,
                office,
                holder_name,
            } => self.appoint_council(*realm_id, *office, holder_name, 4),
            EmpireC2S::EnactCouncilDecree {
                realm_id,
                office,
                decree,
            } => self.enact_council_decree(*realm_id, *office, *decree, day),
            EmpireC2S::DeclareWar { realm_id, rival } => self.declare_war(*realm_id, *rival, day),
            EmpireC2S::RaiseRegiment { realm_id, kind } => self.raise_regiment(*realm_id, *kind),
            EmpireC2S::LaunchBattleOrSiege {
                war_id,
                grand_siege,
            } => self.resolve_battle_or_siege(*war_id, *grand_siege, true),
            EmpireC2S::OfferPeace {
                war_id,
                demand_tribute,
            } => self.offer_peace(*war_id, *demand_tribute),
            EmpireC2S::CommissionWonder {
                realm_id,
                kind,
                name,
                wonder_bit,
                anchor_pos,
            } => self.commission_wonder(*realm_id, *kind, name, *wonder_bit, *anchor_pos, day),
            EmpireC2S::ContributeWonder {
                wonder_id,
                materials,
                marks,
            } => self.contribute_wonder(*wonder_id, *materials, *marks, day),
        }
    }

    // ── Slice 1: Realm Charter, Treasury, Taxes, Edicts & Tier/Era Progression ───────────────────

    /// Seals a new Era I Realm Charter (`Charter -> Barony -> Principality -> Kingdom -> Sovereign Empire`).
    pub fn found_realm(
        &mut self,
        founder_uuid: &str,
        founder_name: &str,
        name: &str,
        path: CharterPath,
        capital_pos: [i32; 3],
        day: i64,
    ) -> EmpireOutcome {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return reject("Charter Rejected", "Realm name cannot be empty.");
        }
        if self
            .realms
            .values()
            .any(|r| r.name.eq_ignore_ascii_case(trimmed))
        {
            return reject(
                "Charter Rejected",
                &format!("A realm named {trimmed} already holds a charter."),
            );
        }

        let realm_id = self.next_realm_id;
        self.next_realm_id = self.next_realm_id.saturating_add(1);

        let rec = RealmRecord {
            realm_id,
            name: trimmed.to_owned(),
            founder_uuid: founder_uuid.to_owned(),
            founder_name: founder_name.to_owned(),
            charter_path: path,
            era: EmpireEra::Charter,
            tier: CityTier::Outpost,
            capital_pos,
            treasury: CHARTER_STARTER_TREASURY,
            tax_rate_bps: 1000,
            daily_income: 24,
            morale: 70,
            prosperity: 35,
            population: CityTier::Outpost.base_population(),
            active_edicts: BTreeSet::new(),
            regiments: vec![RegimentKind::Infantry],
            founded_day: day,
            last_tick_day: day,
        };
        self.realms.insert(realm_id, rec);

        let overview = self.build_overview_snapshot(Some(realm_id));
        EmpireOutcome {
            ok: true,
            messages: vec![
                overview,
                EmpireS2C::ActionFeedback {
                    ok: true,
                    title: format!("CHARTER SEALED — {trimmed}"),
                    message: format!(
                        "Founded via {} with {CHARTER_STARTER_TREASURY} treasury Marks.",
                        path.display_name()
                    ),
                    sfx_cue: Some(SFX_CHARTER_FOUNDED.to_owned()),
                },
            ],
            lod_sync: None,
            block_mutations: Vec::new(),
        }
    }

    /// Deposits into or withdraws Guild Marks from a Realm's treasury.
    pub fn transfer_treasury(&mut self, realm_id: i64, deposit: bool, amount: i64) -> EmpireOutcome {
        if amount <= 0 {
            return reject("Treasury", "Transfer amount must be positive.");
        }
        let Some(realm) = self.realms.get_mut(&realm_id) else {
            return reject("Treasury", "Unknown realm.");
        };
        if deposit {
            realm.treasury = realm.treasury.saturating_add(amount);
        } else {
            if realm.treasury < amount {
                return reject(
                    "Treasury Short",
                    &format!("Only {} Marks available in treasury.", realm.treasury),
                );
            }
            realm.treasury -= amount;
        }
        let balance = realm.treasury;
        let daily_income = realm.daily_income;
        let verb = if deposit { "Deposited" } else { "Withdrew" };
        let vassals = self.vassals_for_realm(realm_id);
        EmpireOutcome {
            ok: true,
            messages: vec![
                EmpireS2C::VassalLedgerUpdated {
                    realm_id,
                    treasury: balance,
                    daily_income,
                    vassals,
                    sfx_cue: Some(SFX_TREASURY_COINS.to_owned()),
                },
                EmpireS2C::ActionFeedback {
                    ok: true,
                    title: "Treasury Updated".to_owned(),
                    message: format!("{verb} {amount} Marks (balance: {balance})."),
                    sfx_cue: Some(SFX_TREASURY_COINS.to_owned()),
                },
            ],
            lod_sync: None,
            block_mutations: Vec::new(),
        }
    }

    /// Updates a Realm's tax rate in basis points (`0..=3500`, where `1000` = `10.0%`).
    pub fn set_tax_rate(&mut self, realm_id: i64, tax_rate_bps: u16) -> EmpireOutcome {
        let clamped = tax_rate_bps.min(MAX_TAX_RATE_BPS);
        let Some(realm) = self.realms.get_mut(&realm_id) else {
            return reject("Tax Policy", "Unknown realm.");
        };
        realm.tax_rate_bps = clamped;
        if clamped > 2000 {
            realm.morale = realm.morale.saturating_sub(4).max(10);
        } else if clamped <= 800 {
            realm.morale = realm.morale.saturating_add(3).min(100);
        }
        let overview = self.build_overview_snapshot(Some(realm_id));
        EmpireOutcome {
            ok: true,
            messages: vec![
                overview,
                EmpireS2C::ActionFeedback {
                    ok: true,
                    title: "Tax Rate Set".to_owned(),
                    message: format!("Realm tax set to {}.{}%.", clamped / 100, (clamped % 100) / 10),
                    sfx_cue: Some(SFX_COUNCIL_DECREE.to_owned()),
                },
            ],
            lod_sync: None,
            block_mutations: Vec::new(),
        }
    }

    /// Enacts or repeals a [`CivicEdict`] on `realm_id`.
    pub fn toggle_edict(&mut self, realm_id: i64, edict: CivicEdict) -> EmpireOutcome {
        let Some(realm) = self.realms.get_mut(&realm_id) else {
            return reject("Civic Edict", "Unknown realm.");
        };
        let enacted = if realm.active_edicts.contains(&edict) {
            realm.active_edicts.remove(&edict);
            false
        } else {
            realm.active_edicts.insert(edict);
            true
        };
        let status = if enacted { "enacted" } else { "repealed" };
        let overview = self.build_overview_snapshot(Some(realm_id));
        EmpireOutcome {
            ok: true,
            messages: vec![
                overview,
                EmpireS2C::ActionFeedback {
                    ok: true,
                    title: format!("Edict {}", if enacted { "Enacted" } else { "Repealed" }),
                    message: format!("{} {status}.", edict.display_name()),
                    sfx_cue: Some(SFX_COUNCIL_DECREE.to_owned()),
                },
            ],
            lod_sync: None,
            block_mutations: Vec::new(),
        }
    }

    /// Elevates a Realm's physical capital tier (`Outpost -> Metropolis`).
    pub fn elevate_city_tier(&mut self, realm_id: i64) -> EmpireOutcome {
        let Some(realm) = self.realms.get_mut(&realm_id) else {
            return reject("City Elevation", "Unknown realm.");
        };
        let Some(next) = realm.tier.next() else {
            return reject("City Elevation", "Capital has already reached Metropolis tier.");
        };
        if realm.prosperity < next.min_prosperity() {
            return reject(
                "Prosperity Insufficient",
                &format!(
                    "{} requires {} prosperity (currently {}).",
                    next.display_name(),
                    next.min_prosperity(),
                    realm.prosperity
                ),
            );
        }
        let cost = next.elevation_cost();
        if realm.treasury < cost {
            return reject(
                "Treasury Insufficient",
                &format!(
                    "{} requires {cost} Marks (treasury holds {}).",
                    next.display_name(),
                    realm.treasury
                ),
            );
        }
        realm.treasury -= cost;
        realm.tier = next;
        realm.population = realm.population.max(next.base_population());
        let name = realm.name.clone();
        let overview = self.build_overview_snapshot(Some(realm_id));
        EmpireOutcome {
            ok: true,
            messages: vec![
                overview,
                EmpireS2C::ActionFeedback {
                    ok: true,
                    title: format!("{name} Elevated"),
                    message: format!("Proclaimed a {} (radius {} blocks).", next.display_name(), next.radius()),
                    sfx_cue: Some(SFX_ERA_ASCENDED.to_owned()),
                },
            ],
            lod_sync: None,
            block_mutations: Vec::new(),
        }
    }

    /// Advances a Realm along the 5-Era sovereign ladder:
    /// `Era 1: Charter -> Era 2: Barony -> Era 3: Principality -> Era 4: Kingdom -> Era 5: Sovereign Empire`.
    /// Updates global `world_era` and emits [`EmpireS2C::EraAndWondersUpdated`] for immediate
    /// `continental_lod` v3 synchronization.
    pub fn advance_era(&mut self, realm_id: i64) -> EmpireOutcome {
        let vassal_count = self
            .vassals
            .values()
            .filter(|v| v.realm_id == realm_id)
            .count();
        let Some(realm) = self.realms.get(&realm_id) else {
            return reject("Era Ascension", "Unknown realm.");
        };
        let Some(next_era) = realm.era.next() else {
            return reject("Era Ascension", "Realm has already reached Era V: Sovereign Empire.");
        };
        if realm.prosperity < next_era.min_prosperity() {
            return reject(
                "Era Milestone Incomplete",
                &format!(
                    "{} requires {} prosperity (currently {}).",
                    next_era.display_name(),
                    next_era.min_prosperity(),
                    realm.prosperity
                ),
            );
        }
        if vassal_count < next_era.min_vassals() {
            return reject(
                "Vassals Required",
                &format!(
                    "{} requires {} sworn vassal(s) (currently {vassal_count}).",
                    next_era.display_name(),
                    next_era.min_vassals()
                ),
            );
        }
        let cost = next_era.advancement_cost();
        if realm.treasury < cost {
            return reject(
                "Treasury Short",
                &format!(
                    "{} requires {cost} Marks (treasury holds {}).",
                    next_era.display_name(),
                    realm.treasury
                ),
            );
        }

        let realm_name = if let Some(r) = self.realms.get_mut(&realm_id) {
            r.treasury -= cost;
            r.era = next_era;
            r.morale = r.morale.saturating_add(8).min(100);
            r.name.clone()
        } else {
            return reject("Era Ascension", "Unknown realm.");
        };

        let old_world_era = self.world_era;
        self.world_era = self.world_era.max(next_era.as_u8());
        let lod_changed = self.world_era != old_world_era;

        let reason = format!(
            "{realm_name} ascended to {} ({})",
            next_era.display_name(),
            next_era.industrial_subtitle()
        );
        let overview = self.build_overview_snapshot(Some(realm_id));
        let messages = vec![
            overview,
            EmpireS2C::EraAndWondersUpdated {
                world_era: self.world_era,
                built_wonders_mask: self.built_wonders_mask,
                reason: reason.clone(),
            },
            EmpireS2C::ActionFeedback {
                ok: true,
                title: next_era.display_name().to_owned(),
                message: reason,
                sfx_cue: Some(SFX_ERA_ASCENDED.to_owned()),
            },
        ];
        EmpireOutcome {
            ok: true,
            messages,
            lod_sync: lod_changed.then_some((self.world_era, self.built_wonders_mask)),
            block_mutations: Vec::new(),
        }
    }

    // ── Slice 2: Vassal Settlements & Fealty Oaths ───────────────────────────────────────────────

    /// Annexes a settlement as a sworn Vassal under `realm_id`.
    pub fn annex_vassal(
        &mut self,
        realm_id: i64,
        settlement_name: &str,
        fealty: FealtyTier,
        pos: [i32; 3],
        day: i64,
    ) -> EmpireOutcome {
        let trimmed = settlement_name.trim();
        if trimmed.is_empty() {
            return reject("Vassal Annexation", "Settlement name cannot be empty.");
        }
        if !self.realms.contains_key(&realm_id) {
            return reject("Vassal Annexation", "Unknown realm.");
        }
        if self.vassals.values().any(|v| {
            v.realm_id == realm_id && v.settlement_name.eq_ignore_ascii_case(trimmed)
        }) {
            return reject(
                "Vassal Exists",
                &format!("{trimmed} has already sworn fealty to this realm."),
            );
        }

        let vassal_id = self.next_vassal_id;
        self.next_vassal_id = self.next_vassal_id.saturating_add(1);
        let rec = VassalRecord {
            vassal_id,
            realm_id,
            settlement_name: trimmed.to_owned(),
            fealty,
            loyalty: 78,
            tribute_marks: fealty.base_tribute(),
            garrison_power: fealty.base_garrison(),
            pos,
            sworn_day: day,
        };
        self.vassals.insert(vassal_id, rec);

        let (treasury, daily_income) = if let Some(realm) = self.realms.get_mut(&realm_id) {
            realm.prosperity = realm.prosperity.saturating_add(6);
            realm.population = realm.population.saturating_add(14);
            (realm.treasury, realm.daily_income)
        } else {
            (0, 0)
        };
        let vassals = self.vassals_for_realm(realm_id);
        EmpireOutcome {
            ok: true,
            messages: vec![
                EmpireS2C::VassalLedgerUpdated {
                    realm_id,
                    treasury,
                    daily_income,
                    vassals,
                    sfx_cue: Some(SFX_VASSAL_FEALTY.to_owned()),
                },
                EmpireS2C::ActionFeedback {
                    ok: true,
                    title: format!("Fealty Sworn — {trimmed}"),
                    message: format!("Annexed as a {}.", fealty.display_name()),
                    sfx_cue: Some(SFX_VASSAL_FEALTY.to_owned()),
                },
            ],
            lod_sync: None,
            block_mutations: Vec::new(),
        }
    }

    /// Updates a vassal settlement's fealty oath tier (adjusting tribute & garrison).
    pub fn update_vassal_fealty(&mut self, vassal_id: i64, fealty: FealtyTier) -> EmpireOutcome {
        let Some(vassal) = self.vassals.get_mut(&vassal_id) else {
            return reject("Vassal Fealty", "Unknown vassal settlement.");
        };
        vassal.fealty = fealty;
        vassal.tribute_marks = fealty.base_tribute();
        vassal.garrison_power = fealty.base_garrison();
        if fealty == FealtyTier::CrownProvince {
            vassal.loyalty = vassal.loyalty.saturating_sub(6).max(20);
        } else if fealty == FealtyTier::Tributary {
            vassal.loyalty = vassal.loyalty.saturating_add(6).min(100);
        }
        let realm_id = vassal.realm_id;
        let name = vassal.settlement_name.clone();
        let (treasury, daily_income) = self
            .realms
            .get(&realm_id)
            .map_or((0, 0), |r| (r.treasury, r.daily_income));
        let vassals = self.vassals_for_realm(realm_id);
        EmpireOutcome {
            ok: true,
            messages: vec![
                EmpireS2C::VassalLedgerUpdated {
                    realm_id,
                    treasury,
                    daily_income,
                    vassals,
                    sfx_cue: Some(SFX_VASSAL_FEALTY.to_owned()),
                },
                EmpireS2C::ActionFeedback {
                    ok: true,
                    title: "Fealty Revised".to_owned(),
                    message: format!("{name} now serves as a {}.", fealty.display_name()),
                    sfx_cue: Some(SFX_VASSAL_FEALTY.to_owned()),
                },
            ],
            lod_sync: None,
            block_mutations: Vec::new(),
        }
    }

    // ── Slice 3: Dynasties, Heirs & Royal Council Decrees ────────────────────────────────────────

    /// Establishes or updates the ruling Dynasty for `realm_id`.
    pub fn found_or_update_dynasty(
        &mut self,
        realm_id: i64,
        house_name: &str,
        motto: &str,
        monarch_name: &str,
        heir_name: Option<&str>,
        day: i64,
    ) -> EmpireOutcome {
        if !self.realms.contains_key(&realm_id) {
            return reject("Dynasty", "Unknown realm.");
        }
        let house = house_name.trim();
        let monarch = monarch_name.trim();
        if house.is_empty() || monarch.is_empty() {
            return reject("Dynasty", "House name and monarch name are required.");
        }
        let cleaned_heir = heir_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let existing_id = self
            .dynasties
            .values()
            .find(|d| d.realm_id == realm_id)
            .map(|d| d.dynasty_id);

        let dynasty_summary = if let Some(did) = existing_id
            && let Some(d) = self.dynasties.get_mut(&did)
        {
            house.clone_into(&mut d.house_name);
            motto.trim().clone_into(&mut d.motto);
            monarch.clone_into(&mut d.monarch_name);
            d.heir_name = cleaned_heir;
            d.to_summary()
        } else {
            let dynasty_id = self.next_dynasty_id;
            self.next_dynasty_id = self.next_dynasty_id.saturating_add(1);
            let rec = DynastyRecord {
                dynasty_id,
                realm_id,
                house_name: house.to_owned(),
                motto: motto.trim().to_owned(),
                monarch_name: monarch.to_owned(),
                monarch_age: 26,
                generation: 1,
                legitimacy: 85,
                heir_name: cleaned_heir,
                heir_age: 6,
                founded_day: day,
            };
            let summary = rec.to_summary();
            self.dynasties.insert(dynasty_id, rec);
            summary
        };

        let council = self.council_for_realm(realm_id);
        let headline = format!("{house} proclaimed under {}", dynasty_summary.monarch_name);
        EmpireOutcome {
            ok: true,
            messages: vec![EmpireS2C::DynastyAndCouncilUpdated {
                dynasty: Some(dynasty_summary),
                council,
                headline,
                sfx_cue: Some(SFX_DYNASTY_SUCCESSION.to_owned()),
            }],
            lod_sync: None,
            block_mutations: Vec::new(),
        }
    }

    /// Crowns the designated heir (or regent) to advance the ruling Dynasty's generation.
    pub fn trigger_succession(
        &mut self,
        realm_id: i64,
        new_heir_name: Option<&str>,
        day: i64,
    ) -> EmpireOutcome {
        let Some(did) = self
            .dynasties
            .values()
            .find(|d| d.realm_id == realm_id)
            .map(|d| d.dynasty_id)
        else {
            return reject("Succession", "No ruling dynasty established for this realm.");
        };

        let has_chancellor = self
            .council
            .contains_key(&(realm_id, CouncilOffice::HighChancellor));
        let has_amnesty = self.has_active_decree(realm_id, CouncilDecreeKind::FealtyAmnesty, day);

        let (summary, headline) = if let Some(d) = self.dynasties.get_mut(&did) {
            let next_monarch = d
                .heir_name
                .take()
                .unwrap_or_else(|| format!("Regent of {}", d.house_name));
            d.monarch_name = next_monarch;
            d.monarch_age = d.heir_age.max(18);
            d.generation = d.generation.saturating_add(1);
            let leg_penalty: u8 = if has_chancellor || has_amnesty { 4 } else { 12 };
            d.legitimacy = d.legitimacy.saturating_sub(leg_penalty).max(35);
            d.heir_name = new_heir_name
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            d.heir_age = 1;
            let hl = format!(
                "Generation {} — Long live {} of {}!",
                d.generation, d.monarch_name, d.house_name
            );
            (d.to_summary(), hl)
        } else {
            return reject("Succession", "No ruling dynasty established for this realm.");
        };

        let council = self.council_for_realm(realm_id);
        EmpireOutcome {
            ok: true,
            messages: vec![EmpireS2C::DynastyAndCouncilUpdated {
                dynasty: Some(summary),
                council,
                headline,
                sfx_cue: Some(SFX_DYNASTY_SUCCESSION.to_owned()),
            }],
            lod_sync: None,
            block_mutations: Vec::new(),
        }
    }

    /// Appoints a councilor to one of the five Royal Council offices.
    pub fn appoint_council(
        &mut self,
        realm_id: i64,
        office: CouncilOffice,
        holder_name: &str,
        skill_level: u8,
    ) -> EmpireOutcome {
        if !self.realms.contains_key(&realm_id) {
            return reject("Royal Council", "Unknown realm.");
        }
        let trimmed = holder_name.trim();
        if trimmed.is_empty() {
            return reject("Royal Council", "Councilor name cannot be empty.");
        }
        let clamped_skill = skill_level.clamp(1, 10);
        let key = (realm_id, office);
        if let Some(existing) = self.council.get_mut(&key) {
            trimmed.clone_into(&mut existing.holder_name);
            existing.skill_level = clamped_skill;
        } else {
            let member_id = self.next_member_id;
            self.next_member_id = self.next_member_id.saturating_add(1);
            self.council.insert(
                key,
                CouncilRecord {
                    member_id,
                    realm_id,
                    office,
                    holder_name: trimmed.to_owned(),
                    skill_level: clamped_skill,
                    active_decree: None,
                    decree_expires_day: 0,
                },
            );
        }

        let dynasty = self.dynasty_for_realm(realm_id);
        let council = self.council_for_realm(realm_id);
        EmpireOutcome {
            ok: true,
            messages: vec![EmpireS2C::DynastyAndCouncilUpdated {
                dynasty,
                council,
                headline: format!("{trimmed} appointed as {}.", office.display_name()),
                sfx_cue: Some(SFX_COUNCIL_DECREE.to_owned()),
            }],
            lod_sync: None,
            block_mutations: Vec::new(),
        }
    }

    /// Enacts a timed Royal Council decree buff from an appointed council seat.
    pub fn enact_council_decree(
        &mut self,
        realm_id: i64,
        office: CouncilOffice,
        decree: CouncilDecreeKind,
        day: i64,
    ) -> EmpireOutcome {
        let Some(member) = self.council.get_mut(&(realm_id, office)) else {
            return reject(
                "Council Seat Vacant",
                &format!("Appoint a {} before issuing a decree.", office.display_name()),
            );
        };
        let expires = day.saturating_add(decree.duration_days());
        member.active_decree = Some(decree);
        member.decree_expires_day = expires;
        let holder = member.holder_name.clone();

        let dynasty = self.dynasty_for_realm(realm_id);
        let council = self.council_for_realm(realm_id);
        EmpireOutcome {
            ok: true,
            messages: vec![EmpireS2C::DynastyAndCouncilUpdated {
                dynasty,
                council,
                headline: format!(
                    "{} ({holder}) proclaimed {} until day {expires}.",
                    office.display_name(),
                    decree.display_name()
                ),
                sfx_cue: Some(SFX_COUNCIL_DECREE.to_owned()),
            }],
            lod_sync: None,
            block_mutations: Vec::new(),
        }
    }

    fn has_active_decree(&self, realm_id: i64, decree: CouncilDecreeKind, day: i64) -> bool {
        self.council.values().any(|c| {
            c.realm_id == realm_id
                && c.active_decree == Some(decree)
                && c.decree_expires_day >= day
        })
    }

    // ── Slice 4: Armies, Territorial Wars, Grand Sieges & Peace Treaties ─────────────────────────

    /// Recruits a standing regiment into `realm_id`'s imperial army.
    pub fn raise_regiment(&mut self, realm_id: i64, kind: RegimentKind) -> EmpireOutcome {
        let Some(realm) = self.realms.get_mut(&realm_id) else {
            return reject("Raise Regiment", "Unknown realm.");
        };
        if realm.era < kind.min_era() {
            return reject(
                "Era Required",
                &format!("Requires {} to muster this regiment.", kind.min_era().display_name()),
            );
        }
        let cost = kind.cost_marks();
        if realm.treasury < cost {
            return reject(
                "Treasury Short",
                &format!("Recruitment requires {cost} Marks (treasury holds {}).", realm.treasury),
            );
        }
        realm.treasury -= cost;
        realm.regiments.push(kind);
        let overview = self.build_overview_snapshot(Some(realm_id));
        EmpireOutcome {
            ok: true,
            messages: vec![
                overview,
                EmpireS2C::ActionFeedback {
                    ok: true,
                    title: "Regiment Mustered".to_owned(),
                    message: format!("Added +{} military power for {cost} Marks.", kind.power()),
                    sfx_cue: Some(SFX_WAR_DECLARED.to_owned()),
                },
            ],
            lod_sync: None,
            block_mutations: Vec::new(),
        }
    }

    /// Computes total standing military strength for `realm_id` (regiments + vassal garrisons
    /// + completed World-Wonders + Marshal & edict multipliers).
    #[must_use]
    pub fn realm_military_power(&self, realm_id: i64, day: i64) -> u32 {
        let Some(realm) = self.realms.get(&realm_id) else {
            return 0;
        };
        let reg_power: u32 = realm.regiments.iter().map(|r| r.power()).sum();
        let vassal_power: u32 = self
            .vassals
            .values()
            .filter(|v| v.realm_id == realm_id && v.loyalty >= 30)
            .map(|v| v.garrison_power)
            .sum();
        let wonder_power: u32 = self
            .wonders
            .values()
            .filter(|w| w.realm_id == realm_id && w.completed)
            .map(|w| w.kind.war_power_bonus())
            .sum();
        let marshal_bonus: u32 = self
            .council
            .get(&(realm_id, CouncilOffice::Marshal))
            .map_or(0, |m| u32::from(m.skill_level) * 5);

        let mut total = reg_power
            .saturating_add(vassal_power)
            .saturating_add(wonder_power)
            .saturating_add(marshal_bonus)
            .max(15);

        if realm.active_edicts.contains(&CivicEdict::WarConscription) {
            total = total.saturating_mul(125) / 100;
        }
        if self.has_active_decree(realm_id, CouncilDecreeKind::MartialMuster, day) {
            total = total.saturating_mul(125) / 100;
        }
        total
    }

    /// Declares a Territorial War against one of Guildmark's four asymmetric [`RivalPower`]s.
    pub fn declare_war(&mut self, realm_id: i64, rival: RivalPower, day: i64) -> EmpireOutcome {
        let Some(realm) = self.realms.get(&realm_id) else {
            return reject("War Table", "Unknown realm.");
        };
        if self
            .wars
            .values()
            .any(|w| w.realm_id == realm_id && w.rival == rival && w.status.is_ongoing())
        {
            return reject(
                "War Active",
                &format!("Already at war with {}.", rival.display_name()),
            );
        }

        let our_power = self.realm_military_power(realm_id, day);
        let era_scale = u32::from(realm.era.as_u8());
        let enemy_power = rival
            .base_military()
            .saturating_add(era_scale.saturating_mul(14));
        let supply_rating = (90u32 + u32::from(realm.tier as u8) * 10).min(150) as u8;

        let war_id = self.next_war_id;
        self.next_war_id = self.next_war_id.saturating_add(1);
        let rec = WarRecord {
            war_id,
            realm_id,
            rival,
            stance: DiplomaticStance::AtWar,
            status: WarStatus::Active,
            war_score: 0,
            our_army_power: our_power,
            enemy_army_power: enemy_power,
            supply_rating,
            siege_progress: 0,
            pending_repairs: 0,
            started_day: day,
            last_tick_day: day,
        };
        let summary = rec.to_summary();
        self.wars.insert(war_id, rec);

        let headline = format!("WAR DECLARED — {} Front Opened", rival.display_name());
        EmpireOutcome {
            ok: true,
            messages: vec![EmpireS2C::WarFrontUpdated {
                front: summary,
                banner_headline: headline,
                sfx_cue: Some(SFX_WAR_DECLARED.to_owned()),
            }],
            lod_sync: None,
            block_mutations: Vec::new(),
        }
    }

    /// Resolves a field battle or Grand Siege assault on an active Territorial War front.
    #[allow(clippy::too_many_lines)]
    pub fn resolve_battle_or_siege(
        &mut self,
        war_id: i64,
        grand_siege: bool,
        player_participated: bool,
    ) -> EmpireOutcome {
        let Some(existing) = self.wars.get(&war_id).cloned() else {
            return reject("Battle Resolution", "Unknown war front.");
        };
        if !existing.status.is_ongoing() {
            return reject("Battle Resolution", "Hostilities on this front have already ended.");
        }

        let refreshed_our_power = self.realm_military_power(existing.realm_id, existing.last_tick_day);
        let effective_our = refreshed_our_power.saturating_mul(u32::from(existing.supply_rating)) / 100;
        let player_swing: i32 = if player_participated { 28 } else { 0 };
        let power_diff = (effective_our as i32 - existing.enemy_army_power as i32) / 3;
        let base_swing = (power_diff + player_swing).clamp(-35, 55);
        let siege_gain: u8 = if grand_siege && base_swing > 0 {
            (25 + (base_swing / 2)).clamp(15, 50) as u8
        } else if grand_siege {
            10
        } else {
            0
        };

        let mut won_war = false;
        let mut lost_war = false;
        let (summary, headline, sfx) = if let Some(war) = self.wars.get_mut(&war_id) {
            war.our_army_power = refreshed_our_power;
            war.war_score = (war.war_score + base_swing).clamp(-100, 100);
            if grand_siege {
                war.status = WarStatus::SiegeInProgress;
                war.siege_progress = war.siege_progress.saturating_add(siege_gain).min(100);
                if base_swing < 10 {
                    war.pending_repairs = war.pending_repairs.saturating_add(12);
                }
            }
            if base_swing > 0 {
                war.enemy_army_power = war.enemy_army_power.saturating_sub(12).max(15);
            }

            if war.war_score >= 100 || war.siege_progress >= 100 {
                war.status = WarStatus::Victory;
                war.stance = DiplomaticStance::Rivalry;
                war.war_score = 100;
                won_war = true;
                (
                    war.to_summary(),
                    format!("VICTORY — {} Citadel Capitulates!", war.rival.display_name()),
                    SFX_BATTLE_VICTORY,
                )
            } else if war.war_score <= -100 {
                war.status = WarStatus::Defeat;
                war.stance = DiplomaticStance::Rivalry;
                lost_war = true;
                (
                    war.to_summary(),
                    format!("SETBACK — {} Repelled the Assault", war.rival.display_name()),
                    SFX_WAR_DECLARED,
                )
            } else if grand_siege {
                (
                    war.to_summary(),
                    format!(
                        "GRAND SIEGE — {} ({}%, War Score {:+})",
                        war.rival.display_name(),
                        war.siege_progress,
                        war.war_score
                    ),
                    SFX_WAR_DECLARED,
                )
            } else {
                (
                    war.to_summary(),
                    format!(
                        "BATTLE RESOLVED — {} (War Score {:+})",
                        war.rival.display_name(),
                        war.war_score
                    ),
                    if base_swing >= 0 {
                        SFX_BATTLE_VICTORY
                    } else {
                        SFX_WAR_DECLARED
                    },
                )
            }
        } else {
            return reject("Battle Resolution", "Unknown war front.");
        };

        if let Some(realm) = self.realms.get_mut(&summary.realm_id) {
            if won_war {
                realm.treasury = realm.treasury.saturating_add(240);
                realm.prosperity = realm.prosperity.saturating_add(10);
                realm.morale = realm.morale.saturating_add(10).min(100);
            } else if lost_war {
                realm.treasury = realm.treasury.saturating_sub(100).max(0);
                realm.morale = realm.morale.saturating_sub(12).max(15);
            }
        }

        EmpireOutcome {
            ok: true,
            messages: vec![EmpireS2C::WarFrontUpdated {
                front: summary,
                banner_headline: headline,
                sfx_cue: Some(sfx.to_owned()),
            }],
            lod_sync: None,
            block_mutations: Vec::new(),
        }
    }

    /// Concludes an active war via a negotiated Peace Treaty with optional reparations.
    pub fn offer_peace(&mut self, war_id: i64, demand_tribute: i64) -> EmpireOutcome {
        let Some(war) = self.wars.get_mut(&war_id) else {
            return reject("Peace Treaty", "Unknown war front.");
        };
        if !war.status.is_ongoing() {
            return reject("Peace Treaty", "War is already concluded.");
        }
        let max_demand = i64::from(war.war_score.max(0)) * 4;
        let settled_tribute = if demand_tribute > 0 {
            demand_tribute.min(max_demand)
        } else {
            demand_tribute
        };
        war.status = WarStatus::PeaceTreaty;
        war.stance = DiplomaticStance::Rivalry;
        let realm_id = war.realm_id;
        let rival_name = war.rival.display_name();
        let summary = war.to_summary();

        if let Some(realm) = self.realms.get_mut(&realm_id) {
            realm.treasury = realm.treasury.saturating_add(settled_tribute).max(0);
            realm.morale = realm.morale.saturating_add(4).min(100);
        }

        EmpireOutcome {
            ok: true,
            messages: vec![EmpireS2C::WarFrontUpdated {
                front: summary,
                banner_headline: format!(
                    "PEACE TREATY SIGNED — {rival_name} (Tribute: {settled_tribute:+} Marks)"
                ),
                sfx_cue: Some(SFX_PEACE_SIGNED.to_owned()),
            }],
            lod_sync: None,
            block_mutations: Vec::new(),
        }
    }

    // ── Slice 6: Era V Multi-Stage World-Wonders & Horizon `built_wonders_mask` Sync ────────────

    /// Commissions an Era V World-Wonder at `anchor_pos` bound to `wonder_bit` (`0..=63`).
    /// Emits the initial `Foundation` crash-safe `pending_block_mutations` batch descriptor.
    pub fn commission_wonder(
        &mut self,
        realm_id: i64,
        kind: WonderKind,
        name: &str,
        wonder_bit: u8,
        anchor_pos: [i32; 3],
        day: i64,
    ) -> EmpireOutcome {
        let bit = wonder_bit & MAX_WONDER_BIT;
        if self.wonders.values().any(|w| w.wonder_bit == bit) {
            return reject(
                "Wonder Site Claimed",
                &format!("Horizon wonder slot {bit} already has a commissioned monument."),
            );
        }
        let Some(realm) = self.realms.get_mut(&realm_id) else {
            return reject("World-Wonder", "Unknown realm.");
        };
        if realm.era < EmpireEra::SovereignEmpire {
            return reject(
                "Era V Required",
                "Ascend to Era V: Sovereign Empire before commissioning World-Wonders.",
            );
        }
        let cost = kind.commission_cost();
        if realm.treasury < cost {
            return reject(
                "Treasury Short",
                &format!(
                    "{} requires {cost} Marks (treasury holds {}).",
                    kind.display_name(),
                    realm.treasury
                ),
            );
        }
        realm.treasury -= cost;

        let wonder_id = self.next_wonder_id;
        self.next_wonder_id = self.next_wonder_id.saturating_add(1);
        let display_title = if name.trim().is_empty() {
            kind.display_name().to_owned()
        } else {
            name.trim().to_owned()
        };

        let rec = WonderRecord {
            wonder_id,
            realm_id,
            kind,
            name: display_title,
            wonder_bit: bit,
            stage: WonderStage::Foundation,
            anchor_pos,
            resources_contributed: 0,
            resources_required: kind.resources_required(),
            completed: false,
            started_day: day,
            completed_day: None,
        };
        let summary = rec.to_summary();
        self.wonders.insert(wonder_id, rec);

        let batch = WonderBlockMutationBatch::for_stage(
            wonder_id,
            kind,
            bit,
            WonderStage::Foundation,
            anchor_pos,
        );
        self.pending_block_mutations.push(batch.clone());

        EmpireOutcome {
            ok: true,
            messages: vec![EmpireS2C::WonderProgressUpdated {
                wonder: summary,
                stage_advanced: true,
                completed_now: false,
                world_era: self.world_era,
                built_wonders_mask: self.built_wonders_mask,
                sfx_cue: Some(SFX_WONDER_STAGE.to_owned()),
            }],
            lod_sync: None,
            block_mutations: vec![batch],
        }
    }

    /// Contributes building materials and/or Marks toward an in-progress World-Wonder.
    ///
    /// Transitions smoothly through `Foundation -> Masonry -> Framing -> Spire -> Completed`.
    /// Every newly crossed stage emits a deterministic [`WonderBlockMutationBatch`] descriptor
    /// for `pending_block_mutations`. On reaching `Completed`, atomically flips `built_wonders_mask`
    /// (`1u64 << (wonder_bit & 63)`), guarantees `world_era == 5`, and emits both
    /// [`EmpireS2C::WonderProgressUpdated`] and [`EmpireS2C::EraAndWondersUpdated`].
    #[allow(clippy::too_many_lines)]
    pub fn contribute_wonder(
        &mut self,
        wonder_id: i64,
        materials: u32,
        marks: i64,
        day: i64,
    ) -> EmpireOutcome {
        if materials == 0 && marks <= 0 {
            return reject("Wonder Works", "Deliver materials or Marks to advance construction.");
        }
        let Some(existing) = self.wonders.get(&wonder_id).cloned() else {
            return reject("Wonder Works", "Unknown World-Wonder.");
        };
        if existing.completed {
            return reject("Wonder Complete", "This World-Wonder already stands complete.");
        }

        // Convert optional treasury Marks funding (1 Mark = 2 construction units).
        let marks_units: u32 = if marks > 0 {
            if let Some(realm) = self.realms.get_mut(&existing.realm_id) {
                let paid = marks.min(realm.treasury).max(0);
                realm.treasury -= paid;
                (paid.saturating_mul(2)).min(i64::from(u32::MAX)) as u32
            } else {
                0
            }
        } else {
            0
        };

        // Apply Chief Engineer, Grand Masonry decree, and Wonder Corvee bonuses.
        let mut efficiency_pct = 100u32;
        if let Some(eng) = self
            .council
            .get(&(existing.realm_id, CouncilOffice::ChiefEngineer))
        {
            efficiency_pct = efficiency_pct.saturating_add(u32::from(eng.skill_level) * 3);
        }
        if self.has_active_decree(existing.realm_id, CouncilDecreeKind::GrandMasonry, day) {
            efficiency_pct = efficiency_pct.saturating_add(35);
        }
        if self
            .realms
            .get(&existing.realm_id)
            .is_some_and(|r| r.active_edicts.contains(&CivicEdict::WonderCorvee))
        {
            efficiency_pct = efficiency_pct.saturating_add(25);
        }

        let raw_units = materials.saturating_add(marks_units);
        if raw_units == 0 {
            return reject(
                "Treasury Short",
                "No Marks available in the realm treasury to fund Wonder construction.",
            );
        }
        let boosted_units =
            ((u64::from(raw_units) * u64::from(efficiency_pct)) / 100).min(u64::from(u32::MAX)) as u32;

        let old_stage = existing.stage;
        let new_contributed = existing
            .resources_contributed
            .saturating_add(boosted_units)
            .min(existing.resources_required);
        let completed_now = new_contributed >= existing.resources_required;
        let new_stage =
            WonderStage::from_progress(new_contributed, existing.resources_required, completed_now);
        let stage_advanced = new_stage > old_stage;

        // Emit crash-safe block mutation batch descriptors for EVERY newly reached stage
        // so large bulk deliveries never skip intermediate structural slices!
        let mut emitted_batches = Vec::new();
        if stage_advanced {
            let start_ord = (old_stage as u8) + 1;
            let end_ord = new_stage as u8;
            for ord in start_ord..=end_ord {
                if let Ok(st) = WonderStage::from_u8(ord) {
                    let batch = WonderBlockMutationBatch::for_stage(
                        wonder_id,
                        existing.kind,
                        existing.wonder_bit,
                        st,
                        existing.anchor_pos,
                    );
                    self.pending_block_mutations.push(batch.clone());
                    emitted_batches.push(batch);
                }
            }
        }

        // Update the Wonder record and atomically flip `built_wonders_mask` + `world_era` on completion!
        let summary = if let Some(w) = self.wonders.get_mut(&wonder_id) {
            w.resources_contributed = new_contributed;
            w.stage = new_stage;
            if completed_now {
                w.completed = true;
                w.completed_day = Some(day);
            }
            w.to_summary()
        } else {
            return reject("Wonder Works", "Unknown World-Wonder.");
        };

        let mut lod_sync = None;
        let mut messages = Vec::new();
        if completed_now {
            self.built_wonders_mask |= wonder_bit_mask(summary.wonder_bit);
            self.world_era = self.world_era.max(EmpireEra::SovereignEmpire.as_u8());
            if let Some(realm) = self.realms.get_mut(&summary.realm_id) {
                realm.era = EmpireEra::SovereignEmpire;
                realm.prosperity = realm.prosperity.saturating_add(40);
                realm.morale = realm.morale.saturating_add(20).min(100);
            }
            lod_sync = Some((self.world_era, self.built_wonders_mask));
            messages.push(EmpireS2C::EraAndWondersUpdated {
                world_era: self.world_era,
                built_wonders_mask: self.built_wonders_mask,
                reason: format!("{} completed on the horizon!", summary.name),
            });
        }

        let sfx = if completed_now {
            Some(SFX_WONDER_COMPLETED.to_owned())
        } else if stage_advanced {
            Some(SFX_WONDER_STAGE.to_owned())
        } else {
            None
        };

        messages.push(EmpireS2C::WonderProgressUpdated {
            wonder: summary,
            stage_advanced,
            completed_now,
            world_era: self.world_era,
            built_wonders_mask: self.built_wonders_mask,
            sfx_cue: sfx,
        });

        EmpireOutcome {
            ok: true,
            messages,
            lod_sync,
            block_mutations: emitted_batches,
        }
    }

    // ── Daily Living Empire Simulation Tick ──────────────────────────────────────────────────────

    /// Runs one abstract in-game day across every Realm, Vassal, Dynasty, War Front, and
    /// completed World-Wonder (`EmpireSim.kt` + `WarSim.kt` + `WonderSim.kt` parity).
    #[allow(clippy::too_many_lines)]
    pub fn tick_day(&mut self, day: i64) -> Vec<EmpireS2C> {
        let mut events = Vec::new();
        let realm_ids: Vec<i64> = self.realms.keys().copied().collect();

        for realm_id in realm_ids {
            let should_tick = self
                .realms
                .get(&realm_id)
                .is_some_and(|r| r.last_tick_day < day);
            if !should_tick {
                continue;
            }

            // 1. Council buffs & decree expiry cleanup
            for member in self.council.values_mut() {
                if member.realm_id == realm_id
                    && member.active_decree.is_some()
                    && member.decree_expires_day < day
                {
                    member.active_decree = None;
                    member.decree_expires_day = 0;
                }
            }
            let audit_active =
                self.has_active_decree(realm_id, CouncilDecreeKind::ImperialAudit, day);
            let prosperity_charter =
                self.has_active_decree(realm_id, CouncilDecreeKind::ProsperityCharter, day);
            let fealty_amnesty =
                self.has_active_decree(realm_id, CouncilDecreeKind::FealtyAmnesty, day);
            let treasurer_skill = self
                .council
                .get(&(realm_id, CouncilOffice::Treasurer))
                .map_or(0, |m| i64::from(m.skill_level));
            let steward_skill = self
                .council
                .get(&(realm_id, CouncilOffice::Steward))
                .map_or(0, |m| u32::from(m.skill_level));

            // 2. Vassal tribute & loyalty drift
            let mut total_tribute = 0i64;
            for vassal in self.vassals.values_mut() {
                if vassal.realm_id != realm_id {
                    continue;
                }
                let drift = vassal.fealty.loyalty_drift() + if fealty_amnesty { 5 } else { 0 };
                let updated_loyalty = (i32::from(vassal.loyalty) + drift).clamp(10, 100) as u8;
                vassal.loyalty = updated_loyalty;
                let base = vassal.fealty.base_tribute();
                let effective = (base * i64::from(updated_loyalty)) / 100;
                vassal.tribute_marks = effective.max(4);
                total_tribute = total_tribute.saturating_add(vassal.tribute_marks);
            }

            // 3. Completed World-Wonder daily dividends & morale buffs
            let mut wonder_dividends = 0i64;
            let mut citadel_morale = 0i32;
            for wonder in self.wonders.values() {
                if wonder.realm_id == realm_id && wonder.completed {
                    wonder_dividends =
                        wonder_dividends.saturating_add(wonder.kind.daily_dividend());
                    if wonder.kind == WonderKind::FloatingCitadel {
                        citadel_morale += 5;
                    }
                }
            }

            // 4. Realm tax, morale, and prosperity update
            let (treasury, daily_income) = if let Some(realm) = self.realms.get_mut(&realm_id) {
                realm.last_tick_day = day;
                let edict_tax: i64 = realm.active_edicts.iter().map(|e| e.tax_delta()).sum();
                let edict_morale: i32 = realm.active_edicts.iter().map(|e| e.morale_delta()).sum();
                let edict_prosp: i32 = realm
                    .active_edicts
                    .iter()
                    .map(|e| e.prosperity_delta())
                    .sum();

                let base_tax = (i64::from(realm.population) * i64::from(realm.tax_rate_bps)) / 400;
                let mut gross = base_tax
                    .saturating_add(total_tribute)
                    .saturating_add(wonder_dividends)
                    .saturating_add(edict_tax)
                    .saturating_add(treasurer_skill * 4);
                if audit_active {
                    gross = gross.saturating_mul(120) / 100;
                }
                let net = gross.max(0);
                realm.daily_income = net;
                realm.treasury = realm.treasury.saturating_add(net);

                let tax_morale = if realm.tax_rate_bps > 1800 { -3 } else { 1 };
                let morale_delta =
                    edict_morale + tax_morale + citadel_morale + if prosperity_charter { 4 } else { 0 };
                realm.morale = (i32::from(realm.morale) + morale_delta).clamp(10, 100) as u8;

                let prosp_delta =
                    edict_prosp + (steward_skill as i32) + if prosperity_charter { 6 } else { 1 };
                realm.prosperity = (realm.prosperity as i32 + prosp_delta).max(0) as u32;
                (realm.treasury, realm.daily_income)
            } else {
                continue;
            };

            // 5. Dynasty aging & legitimacy tick
            for d in self.dynasties.values_mut() {
                if d.realm_id != realm_id {
                    continue;
                }
                if day % 30 == 0 {
                    d.monarch_age = d.monarch_age.saturating_add(1);
                    if d.heir_name.is_some() {
                        d.heir_age = d.heir_age.saturating_add(1);
                    }
                }
                if fealty_amnesty {
                    d.legitimacy = d.legitimacy.saturating_add(3).min(100);
                }
            }

            // 6. Abstract war front resolution
            let war_ids: Vec<i64> = self
                .wars
                .values()
                .filter(|w| w.realm_id == realm_id && w.status.is_ongoing() && w.last_tick_day < day)
                .map(|w| w.war_id)
                .collect();
            for wid in war_ids {
                if let Some(w) = self.wars.get_mut(&wid) {
                    w.last_tick_day = day;
                }
                let battle = self.resolve_battle_or_siege(wid, false, false);
                events.extend(battle.messages);
            }

            events.push(EmpireS2C::VassalLedgerUpdated {
                realm_id,
                treasury,
                daily_income,
                vassals: self.vassals_for_realm(realm_id),
                sfx_cue: None,
            });
        }

        events
    }

    // ── SQLite Persistence (`rusqlite::Connection`) ──────────────────────────────────────────────

    /// Applies [`MIGRATION_V0007_SQL`] idempotently on `conn`.
    pub fn init_schema(conn: &Connection) -> Result<(), DbError> {
        conn.execute_batch(MIGRATION_V0007_SQL)?;
        Ok(())
    }

    /// Loads the complete Living Empire state from `chronicle.sqlite` (tables created by
    /// [`MIGRATION_V0007_SQL`]) and recomputes authoritative `(world_era, built_wonders_mask)`.
    #[allow(clippy::too_many_lines)]
    pub fn load_from_db(conn: &Connection) -> Result<Self, DbError> {
        let mut engine = Self::new();

        // 1. Load empire_realms
        {
            let mut stmt = conn.prepare(
                "SELECT realm_id, name, founder_uuid, founder_name, charter_path, era, tier,
                        capital_x, capital_y, capital_z, treasury, tax_rate_bps, daily_income,
                        morale, prosperity, population, edicts_mask, regiments_csv,
                        founded_day, last_tick_day
                 FROM empire_realms
                 ORDER BY realm_id ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i32>(7)?,
                    r.get::<_, i32>(8)?,
                    r.get::<_, i32>(9)?,
                    r.get::<_, i64>(10)?,
                    r.get::<_, i64>(11)?,
                    r.get::<_, i64>(12)?,
                    r.get::<_, i64>(13)?,
                    r.get::<_, i64>(14)?,
                    r.get::<_, i64>(15)?,
                    r.get::<_, i64>(16)?,
                    r.get::<_, String>(17)?,
                    r.get::<_, i64>(18)?,
                    r.get::<_, i64>(19)?,
                ))
            })?;
            for row in rows {
                let (
                    realm_id,
                    name,
                    founder_uuid,
                    founder_name,
                    path_i,
                    era_i,
                    tier_i,
                    cx,
                    cy,
                    cz,
                    treasury,
                    tax_bps,
                    daily_income,
                    morale,
                    prosperity,
                    population,
                    edicts_mask,
                    regiments_csv,
                    founded_day,
                    last_tick_day,
                ) = row?;
                let era = EmpireEra::from_u8(era_i as u8).unwrap_or(EmpireEra::Charter);
                engine.world_era = engine.world_era.max(era.as_u8());
                engine.next_realm_id = engine.next_realm_id.max(realm_id.saturating_add(1));
                engine.realms.insert(
                    realm_id,
                    RealmRecord {
                        realm_id,
                        name,
                        founder_uuid,
                        founder_name,
                        charter_path: CharterPath::from_u8(path_i as u8)
                            .unwrap_or(CharterPath::Agrarian),
                        era,
                        tier: CityTier::from_u8(tier_i as u8).unwrap_or(CityTier::Outpost),
                        capital_pos: [cx, cy, cz],
                        treasury,
                        tax_rate_bps: tax_bps.clamp(0, i64::from(MAX_TAX_RATE_BPS)) as u16,
                        daily_income,
                        morale: morale.clamp(0, 100) as u8,
                        prosperity: prosperity.max(0) as u32,
                        population: population.max(0) as u32,
                        active_edicts: RealmRecord::edicts_from_mask(edicts_mask as u32),
                        regiments: RealmRecord::regiments_from_csv(&regiments_csv),
                        founded_day,
                        last_tick_day,
                    },
                );
            }
        }

        // 2. Load empire_vassals
        {
            let mut stmt = conn.prepare(
                "SELECT vassal_id, realm_id, settlement_name, fealty, loyalty,
                        tribute_marks, garrison_power, pos_x, pos_y, pos_z, sworn_day
                 FROM empire_vassals
                 ORDER BY vassal_id ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i32>(7)?,
                    r.get::<_, i32>(8)?,
                    r.get::<_, i32>(9)?,
                    r.get::<_, i64>(10)?,
                ))
            })?;
            for row in rows {
                let (
                    vassal_id,
                    realm_id,
                    settlement_name,
                    fealty_i,
                    loyalty,
                    tribute_marks,
                    garrison_power,
                    px,
                    py,
                    pz,
                    sworn_day,
                ) = row?;
                engine.next_vassal_id = engine.next_vassal_id.max(vassal_id.saturating_add(1));
                engine.vassals.insert(
                    vassal_id,
                    VassalRecord {
                        vassal_id,
                        realm_id,
                        settlement_name,
                        fealty: FealtyTier::from_u8(fealty_i as u8).unwrap_or(FealtyTier::Vassal),
                        loyalty: loyalty.clamp(0, 100) as u8,
                        tribute_marks,
                        garrison_power: garrison_power.max(0) as u32,
                        pos: [px, py, pz],
                        sworn_day,
                    },
                );
            }
        }

        // 3. Load empire_dynasties
        {
            let mut stmt = conn.prepare(
                "SELECT dynasty_id, realm_id, house_name, motto, monarch_name, monarch_age,
                        generation, legitimacy, heir_name, heir_age, founded_day
                 FROM empire_dynasties
                 ORDER BY dynasty_id ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, i64>(9)?,
                    r.get::<_, i64>(10)?,
                ))
            })?;
            for row in rows {
                let (
                    dynasty_id,
                    realm_id,
                    house_name,
                    motto,
                    monarch_name,
                    monarch_age,
                    generation,
                    legitimacy,
                    heir_name,
                    heir_age,
                    founded_day,
                ) = row?;
                engine.next_dynasty_id = engine.next_dynasty_id.max(dynasty_id.saturating_add(1));
                engine.dynasties.insert(
                    dynasty_id,
                    DynastyRecord {
                        dynasty_id,
                        realm_id,
                        house_name,
                        motto,
                        monarch_name,
                        monarch_age: monarch_age.max(0) as u16,
                        generation: generation.max(1) as u16,
                        legitimacy: legitimacy.clamp(0, 100) as u8,
                        heir_name,
                        heir_age: heir_age.max(0) as u16,
                        founded_day,
                    },
                );
            }
        }

        // 4. Load empire_council
        {
            let mut stmt = conn.prepare(
                "SELECT member_id, realm_id, office, holder_name, skill_level,
                        active_decree, decree_expires_day
                 FROM empire_council
                 ORDER BY member_id ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            })?;
            for row in rows {
                let (
                    member_id,
                    realm_id,
                    office_i,
                    holder_name,
                    skill_level,
                    decree_opt,
                    decree_expires_day,
                ) = row?;
                let office =
                    CouncilOffice::from_u8(office_i as u8).unwrap_or(CouncilOffice::Steward);
                let active_decree =
                    decree_opt.and_then(|v| CouncilDecreeKind::from_u8(v as u8).ok());
                engine.next_member_id = engine.next_member_id.max(member_id.saturating_add(1));
                engine.council.insert(
                    (realm_id, office),
                    CouncilRecord {
                        member_id,
                        realm_id,
                        office,
                        holder_name,
                        skill_level: skill_level.clamp(1, 10) as u8,
                        active_decree,
                        decree_expires_day,
                    },
                );
            }
        }

        // 5. Load empire_wars
        {
            let mut stmt = conn.prepare(
                "SELECT war_id, realm_id, rival, stance, status, war_score, our_army_power,
                        enemy_army_power, supply_rating, siege_progress, pending_repairs,
                        started_day, last_tick_day
                 FROM empire_wars
                 ORDER BY war_id ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i32>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, i64>(8)?,
                    r.get::<_, i64>(9)?,
                    r.get::<_, i64>(10)?,
                    r.get::<_, i64>(11)?,
                    r.get::<_, i64>(12)?,
                ))
            })?;
            for row in rows {
                let (
                    war_id,
                    realm_id,
                    rival_i,
                    stance_i,
                    status_i,
                    war_score,
                    our_army_power,
                    enemy_army_power,
                    supply_rating,
                    siege_progress,
                    pending_repairs,
                    started_day,
                    last_tick_day,
                ) = row?;
                engine.next_war_id = engine.next_war_id.max(war_id.saturating_add(1));
                engine.wars.insert(
                    war_id,
                    WarRecord {
                        war_id,
                        realm_id,
                        rival: RivalPower::from_u8(rival_i as u8)
                            .unwrap_or(RivalPower::IronHounds),
                        stance: DiplomaticStance::from_u8(stance_i as u8)
                            .unwrap_or(DiplomaticStance::AtWar),
                        status: WarStatus::from_u8(status_i as u8).unwrap_or(WarStatus::Active),
                        war_score: war_score.clamp(-100, 100),
                        our_army_power: our_army_power.max(0) as u32,
                        enemy_army_power: enemy_army_power.max(0) as u32,
                        supply_rating: supply_rating.clamp(50, 150) as u8,
                        siege_progress: siege_progress.clamp(0, 100) as u8,
                        pending_repairs: pending_repairs.max(0) as u32,
                        started_day,
                        last_tick_day,
                    },
                );
            }
        }

        // 6. Load world_wonders & reconstruct built_wonders_mask
        {
            let mut stmt = conn.prepare(
                "SELECT wonder_id, realm_id, kind, name, wonder_bit, stage, anchor_x, anchor_y,
                        anchor_z, resources_contributed, resources_required, completed,
                        started_day, completed_day
                 FROM world_wonders
                 ORDER BY wonder_id ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i32>(6)?,
                    r.get::<_, i32>(7)?,
                    r.get::<_, i32>(8)?,
                    r.get::<_, i64>(9)?,
                    r.get::<_, i64>(10)?,
                    r.get::<_, i64>(11)?,
                    r.get::<_, i64>(12)?,
                    r.get::<_, Option<i64>>(13)?,
                ))
            })?;
            for row in rows {
                let (
                    wonder_id,
                    realm_id,
                    kind_i,
                    name,
                    bit_i,
                    stage_i,
                    ax,
                    ay,
                    az,
                    contributed,
                    required,
                    completed_i,
                    started_day,
                    completed_day,
                ) = row?;
                let wonder_bit = (bit_i.clamp(0, i64::from(MAX_WONDER_BIT))) as u8;
                let completed = completed_i != 0;
                if completed {
                    engine.built_wonders_mask |= wonder_bit_mask(wonder_bit);
                    engine.world_era = engine.world_era.max(EmpireEra::SovereignEmpire.as_u8());
                }
                engine.next_wonder_id = engine.next_wonder_id.max(wonder_id.saturating_add(1));
                engine.wonders.insert(
                    wonder_id,
                    WonderRecord {
                        wonder_id,
                        realm_id,
                        kind: WonderKind::from_u8(kind_i as u8)
                            .unwrap_or(WonderKind::CelestialHarvester),
                        name,
                        wonder_bit,
                        stage: WonderStage::from_u8(stage_i as u8)
                            .unwrap_or(WonderStage::Foundation),
                        anchor_pos: [ax, ay, az],
                        resources_contributed: contributed.max(0) as u32,
                        resources_required: required.max(1) as u32,
                        completed,
                        started_day,
                        completed_day,
                    },
                );
            }
        }

        // Merge with `world_meta` keys if that table exists in this Chronicle DB.
        let has_meta: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='world_meta')",
            [],
            |r| r.get(0),
        )?;
        if has_meta {
            if let Some(era_str) = conn
                .query_row(
                    "SELECT value FROM world_meta WHERE key = 'world_era'",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                && let Ok(parsed) = era_str.parse::<u8>()
            {
                engine.world_era = engine.world_era.max(parsed.clamp(1, 5));
            }
            if let Some(mask_str) = conn
                .query_row(
                    "SELECT value FROM world_meta WHERE key = 'built_wonders_mask'",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                && let Ok(parsed) = mask_str.parse::<u64>()
            {
                engine.built_wonders_mask |= parsed;
            }
        }

        Ok(engine)
    }

    /// Atomically persists all 6 Living Empire tables and updates `world_meta` (`world_era`,
    /// `built_wonders_mask`) when present.
    #[allow(clippy::too_many_lines)]
    pub fn save_to_db(&self, conn: &mut Connection) -> Result<(), DbError> {
        let tx = conn.transaction()?;

        // 1. Upsert parent realms first to preserve foreign-key constraints.
        for r in self.realms.values() {
            tx.execute(
                "INSERT INTO empire_realms (
                     realm_id, name, founder_uuid, founder_name, charter_path, era, tier,
                     capital_x, capital_y, capital_z, treasury, tax_rate_bps, daily_income,
                     morale, prosperity, population, edicts_mask, regiments_csv,
                     founded_day, last_tick_day
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)
                 ON CONFLICT(realm_id) DO UPDATE SET
                     name = excluded.name,
                     founder_uuid = excluded.founder_uuid,
                     founder_name = excluded.founder_name,
                     charter_path = excluded.charter_path,
                     era = excluded.era,
                     tier = excluded.tier,
                     capital_x = excluded.capital_x,
                     capital_y = excluded.capital_y,
                     capital_z = excluded.capital_z,
                     treasury = excluded.treasury,
                     tax_rate_bps = excluded.tax_rate_bps,
                     daily_income = excluded.daily_income,
                     morale = excluded.morale,
                     prosperity = excluded.prosperity,
                     population = excluded.population,
                     edicts_mask = excluded.edicts_mask,
                     regiments_csv = excluded.regiments_csv,
                     founded_day = excluded.founded_day,
                     last_tick_day = excluded.last_tick_day",
                params![
                    r.realm_id,
                    r.name,
                    r.founder_uuid,
                    r.founder_name,
                    i64::from(r.charter_path as u8),
                    i64::from(r.era.as_u8()),
                    i64::from(r.tier as u8),
                    r.capital_pos[0],
                    r.capital_pos[1],
                    r.capital_pos[2],
                    r.treasury,
                    i64::from(r.tax_rate_bps),
                    r.daily_income,
                    i64::from(r.morale),
                    i64::from(r.prosperity),
                    i64::from(r.population),
                    i64::from(r.edicts_mask()),
                    r.regiments_csv(),
                    r.founded_day,
                    r.last_tick_day,
                ],
            )?;
        }

        // 2. Upsert vassals
        for v in self.vassals.values() {
            tx.execute(
                "INSERT INTO empire_vassals (
                     vassal_id, realm_id, settlement_name, fealty, loyalty,
                     tribute_marks, garrison_power, pos_x, pos_y, pos_z, sworn_day
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(vassal_id) DO UPDATE SET
                     realm_id = excluded.realm_id,
                     settlement_name = excluded.settlement_name,
                     fealty = excluded.fealty,
                     loyalty = excluded.loyalty,
                     tribute_marks = excluded.tribute_marks,
                     garrison_power = excluded.garrison_power,
                     pos_x = excluded.pos_x,
                     pos_y = excluded.pos_y,
                     pos_z = excluded.pos_z,
                     sworn_day = excluded.sworn_day",
                params![
                    v.vassal_id,
                    v.realm_id,
                    v.settlement_name,
                    i64::from(v.fealty as u8),
                    i64::from(v.loyalty),
                    v.tribute_marks,
                    i64::from(v.garrison_power),
                    v.pos[0],
                    v.pos[1],
                    v.pos[2],
                    v.sworn_day,
                ],
            )?;
        }

        // 3. Upsert dynasties
        for d in self.dynasties.values() {
            tx.execute(
                "INSERT INTO empire_dynasties (
                     dynasty_id, realm_id, house_name, motto, monarch_name, monarch_age,
                     generation, legitimacy, heir_name, heir_age, founded_day
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(dynasty_id) DO UPDATE SET
                     house_name = excluded.house_name,
                     motto = excluded.motto,
                     monarch_name = excluded.monarch_name,
                     monarch_age = excluded.monarch_age,
                     generation = excluded.generation,
                     legitimacy = excluded.legitimacy,
                     heir_name = excluded.heir_name,
                     heir_age = excluded.heir_age,
                     founded_day = excluded.founded_day",
                params![
                    d.dynasty_id,
                    d.realm_id,
                    d.house_name,
                    d.motto,
                    d.monarch_name,
                    i64::from(d.monarch_age),
                    i64::from(d.generation),
                    i64::from(d.legitimacy),
                    d.heir_name,
                    i64::from(d.heir_age),
                    d.founded_day,
                ],
            )?;
        }

        // 4. Upsert Royal Council seats
        for c in self.council.values() {
            tx.execute(
                "INSERT INTO empire_council (
                     member_id, realm_id, office, holder_name, skill_level,
                     active_decree, decree_expires_day
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(member_id) DO UPDATE SET
                     office = excluded.office,
                     holder_name = excluded.holder_name,
                     skill_level = excluded.skill_level,
                     active_decree = excluded.active_decree,
                     decree_expires_day = excluded.decree_expires_day",
                params![
                    c.member_id,
                    c.realm_id,
                    i64::from(c.office as u8),
                    c.holder_name,
                    i64::from(c.skill_level),
                    c.active_decree.map(|d| i64::from(d as u8)),
                    c.decree_expires_day,
                ],
            )?;
        }

        // 5. Upsert Territorial Wars
        for w in self.wars.values() {
            tx.execute(
                "INSERT INTO empire_wars (
                     war_id, realm_id, rival, stance, status, war_score, our_army_power,
                     enemy_army_power, supply_rating, siege_progress, pending_repairs,
                     started_day, last_tick_day
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                 ON CONFLICT(war_id) DO UPDATE SET
                     stance = excluded.stance,
                     status = excluded.status,
                     war_score = excluded.war_score,
                     our_army_power = excluded.our_army_power,
                     enemy_army_power = excluded.enemy_army_power,
                     supply_rating = excluded.supply_rating,
                     siege_progress = excluded.siege_progress,
                     pending_repairs = excluded.pending_repairs,
                     last_tick_day = excluded.last_tick_day",
                params![
                    w.war_id,
                    w.realm_id,
                    i64::from(w.rival as u8),
                    i64::from(w.stance as u8),
                    i64::from(w.status as u8),
                    w.war_score,
                    i64::from(w.our_army_power),
                    i64::from(w.enemy_army_power),
                    i64::from(w.supply_rating),
                    i64::from(w.siege_progress),
                    i64::from(w.pending_repairs),
                    w.started_day,
                    w.last_tick_day,
                ],
            )?;
        }

        // 6. Upsert World-Wonders
        for ww in self.wonders.values() {
            tx.execute(
                "INSERT INTO world_wonders (
                     wonder_id, realm_id, kind, name, wonder_bit, stage, anchor_x, anchor_y,
                     anchor_z, resources_contributed, resources_required, completed,
                     started_day, completed_day
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                 ON CONFLICT(wonder_id) DO UPDATE SET
                     stage = excluded.stage,
                     resources_contributed = excluded.resources_contributed,
                     resources_required = excluded.resources_required,
                     completed = excluded.completed,
                     completed_day = excluded.completed_day",
                params![
                    ww.wonder_id,
                    ww.realm_id,
                    i64::from(ww.kind as u8),
                    ww.name,
                    i64::from(ww.wonder_bit),
                    i64::from(ww.stage as u8),
                    ww.anchor_pos[0],
                    ww.anchor_pos[1],
                    ww.anchor_pos[2],
                    i64::from(ww.resources_contributed),
                    i64::from(ww.resources_required),
                    i64::from(ww.completed),
                    ww.started_day,
                    ww.completed_day,
                ],
            )?;
        }

        // 7. Keep `world_meta` synchronized when present in `chronicle.sqlite`.
        let has_meta: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='world_meta')",
            [],
            |r| r.get(0),
        )?;
        if has_meta {
            tx.execute(
                "INSERT INTO world_meta (key, value) VALUES ('world_era', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![self.world_era.to_string()],
            )?;
            tx.execute(
                "INSERT INTO world_meta (key, value) VALUES ('built_wonders_mask', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![self.built_wonders_mask.to_string()],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    /// Drains queued [`WonderBlockMutationBatch`] descriptors and journals each as an
    /// `IN_PROGRESS` 2PC row inside `pending_block_mutations`, returning the inserted `tx_id`s.
    pub fn record_pending_mutations(
        &mut self,
        conn: &mut Connection,
    ) -> Result<Vec<i64>, DbError> {
        let batches = self.drain_pending_block_mutations();
        if batches.is_empty() {
            return Ok(Vec::new());
        }
        let now = unix_now_secs();
        let tx = conn.transaction()?;
        let mut ids = Vec::with_capacity(batches.len());
        for batch in &batches {
            tx.execute(
                "INSERT INTO pending_block_mutations (kind, payload_json, status, created_at)
                 VALUES (?1, ?2, 'IN_PROGRESS', ?3)",
                params![batch.kind, batch.payload_json, now],
            )?;
            ids.push(tx.last_insert_rowid());
        }
        tx.commit()?;
        Ok(ids)
    }
}

/// Inserts a single [`WonderBlockMutationBatch`] into `pending_block_mutations` as `IN_PROGRESS`
/// (Phase 1 of cross-store 2PC crash recovery before modifying `Pump` v2 voxel chunks).
pub fn record_block_mutation_batch(
    conn: &Connection,
    batch: &WonderBlockMutationBatch,
) -> Result<i64, DbError> {
    let now = unix_now_secs();
    conn.execute(
        "INSERT INTO pending_block_mutations (kind, payload_json, status, created_at)
         VALUES (?1, ?2, 'IN_PROGRESS', ?3)",
        params![batch.kind, batch.payload_json, now],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Marks a journaled `pending_block_mutations` row as `COMMITTED` after chunk mutations succeed.
pub fn commit_block_mutation_batch(conn: &Connection, tx_id: i64) -> Result<(), DbError> {
    let now = unix_now_secs();
    conn.execute(
        "UPDATE pending_block_mutations
         SET status = 'COMMITTED', committed_at = ?2
         WHERE tx_id = ?1",
        params![tx_id, now],
    )?;
    Ok(())
}

fn reject(title: &str, message: &str) -> EmpireOutcome {
    EmpireOutcome {
        ok: false,
        messages: vec![EmpireS2C::ActionFeedback {
            ok: false,
            title: title.to_owned(),
            message: message.to_owned(),
            sfx_cue: Some("combat.out_of_stamina".to_owned()),
        }],
        lod_sync: None,
        block_mutations: Vec::new(),
    }
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use guildmark_world::{
        ContinentalLodHandshake, MacroRegion, SilhouetteMaterial, WonderSite, WorldgenVersion,
        sample_chunk_structure, sample_lod_silhouette,
    };

    use super::*;

    fn open_test_db() -> Result<Connection, DbError> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS world_meta (
                 key   TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS pending_block_mutations (
                 tx_id        INTEGER PRIMARY KEY AUTOINCREMENT,
                 kind         TEXT NOT NULL,
                 payload_json TEXT NOT NULL,
                 status       TEXT NOT NULL CHECK (status IN ('IN_PROGRESS', 'COMMITTED')),
                 created_at   INTEGER NOT NULL,
                 committed_at INTEGER
             );",
        )?;
        // Run V0007 DDL twice to prove full idempotency.
        EmpireEngine::init_schema(&conn)?;
        EmpireEngine::init_schema(&conn)?;
        Ok(conn)
    }

    fn seed_era5_realm(engine: &mut EmpireEngine) -> i64 {
        let found = engine.found_realm(
            "u-host",
            "Aldric",
            "Dawnreach",
            CharterPath::Agrarian,
            [0, 82, 0],
            1,
        );
        assert!(found.ok);
        let realm_id = 1;

        // Fund treasury and build prosperity + 3 vassals to satisfy Era 1 -> 5 requirements.
        assert!(engine.transfer_treasury(realm_id, true, 12_000).ok);
        assert!(
            engine
                .annex_vassal(realm_id, "Millford", FealtyTier::Vassal, [180, 74, 90], 2)
                .ok
        );
        assert!(
            engine
                .annex_vassal(realm_id, "Ironcrag", FealtyTier::March, [-220, 92, 160], 2)
                .ok
        );
        assert!(
            engine
                .annex_vassal(
                    realm_id,
                    "Solhaven",
                    FealtyTier::CrownProvince,
                    [310, 68, -240],
                    2
                )
                .ok
        );
        assert!(engine.toggle_edict(realm_id, CivicEdict::OpenMarkets).ok);
        assert!(
            engine
                .appoint_council(realm_id, CouncilOffice::Steward, "Beren", 8)
                .ok
        );
        for d in 3..=10 {
            let _ = engine.tick_day(d);
        }

        for expected_era in 2u8..=5u8 {
            let adv = engine.advance_era(realm_id);
            assert!(adv.ok, "advancing to Era {expected_era} must succeed");
            assert_eq!(engine.world_era(), expected_era);
            assert_eq!(adv.lod_sync, Some((expected_era, 0)));
            assert!(adv.messages.iter().any(|m| matches!(
                m,
                EmpireS2C::EraAndWondersUpdated {
                    world_era,
                    built_wonders_mask: 0,
                    ..
                } if *world_era == expected_era
            )));
        }
        realm_id
    }

    #[test]
    fn era_1_to_era_5_progression_and_codec_round_trip() {
        let mut engine = EmpireEngine::new();
        assert_eq!(engine.world_era(), 1);
        assert_eq!(engine.built_wonders_mask(), 0);

        let realm_id = seed_era5_realm(&mut engine);
        let snap = engine.build_overview_snapshot(Some(realm_id));
        let wire = snap.encode();
        assert_eq!(EmpireS2C::decode(&wire), Ok(snap));
        assert_eq!(engine.world_era(), 5);

        let c2s = EmpireC2S::AdvanceEra { realm_id };
        let decoded = EmpireC2S::decode(&c2s.encode());
        assert_eq!(decoded, Ok(c2s));
        // Already at Era V -> rejected cleanly.
        let capped = engine.advance_era(realm_id);
        assert!(!capped.ok);
    }

    #[test]
    fn vassals_dynasties_council_and_war_lifecycle() {
        let mut engine = EmpireEngine::new();
        let found = engine.found_realm(
            "u-host",
            "Aldric",
            "Valenhold",
            CharterPath::Martial,
            [64, 80, -32],
            1,
        );
        assert!(found.ok);
        let realm_id = 1;
        assert!(engine.transfer_treasury(realm_id, true, 1500).ok);

        // Vassal annexation + fealty update + daily tribute tick
        let ann = engine.annex_vassal(realm_id, "Oakford", FealtyTier::Vassal, [200, 74, 40], 1);
        assert!(ann.ok);
        let upd = engine.update_vassal_fealty(1, FealtyTier::March);
        assert!(upd.ok);
        assert_eq!(engine.vassals_for_realm(realm_id)[0].fealty, FealtyTier::March);

        // Dynasty founding + Royal Council + succession
        let dyn_found = engine.found_or_update_dynasty(
            realm_id,
            "House Valen",
            "Shield of the Reach",
            "Aldric I",
            Some("Seraphina"),
            2,
        );
        assert!(dyn_found.ok);
        assert!(
            engine
                .appoint_council(realm_id, CouncilOffice::HighChancellor, "Mirella", 6)
                .ok
        );
        assert!(
            engine
                .enact_council_decree(
                    realm_id,
                    CouncilOffice::HighChancellor,
                    CouncilDecreeKind::FealtyAmnesty,
                    2,
                )
                .ok
        );
        let succ = engine.trigger_succession(realm_id, Some("Caelum"), 3);
        assert!(succ.ok);
        let dynasty = engine.dynasty_for_realm(realm_id);
        assert!(dynasty.is_some());
        if let Some(d) = dynasty {
            assert_eq!(d.monarch_name, "Seraphina");
            assert_eq!(d.generation, 2);
            assert_eq!(d.heir_name.as_deref(), Some("Caelum"));
        }

        // Marshal + regiments + Territorial War + Grand Siege + Peace
        assert!(
            engine
                .appoint_council(realm_id, CouncilOffice::Marshal, "Rowan", 8)
                .ok
        );
        assert!(
            engine
                .enact_council_decree(
                    realm_id,
                    CouncilOffice::Marshal,
                    CouncilDecreeKind::MartialMuster,
                    3,
                )
                .ok
        );
        assert!(engine.raise_regiment(realm_id, RegimentKind::Infantry).ok);
        assert!(engine.raise_regiment(realm_id, RegimentKind::Infantry).ok);
        let war = engine.declare_war(realm_id, RivalPower::IronHounds, 4);
        assert!(war.ok);
        let battle = engine.resolve_battle_or_siege(1, false, true);
        assert!(battle.ok);
        let siege = engine.resolve_battle_or_siege(1, true, true);
        assert!(siege.ok);
        let wars = engine.wars_for_realm(realm_id);
        assert_eq!(wars.len(), 1);
        assert!(wars[0].war_score > 0);
        if wars[0].status.is_ongoing() {
            let peace = engine.offer_peace(1, 100);
            assert!(peace.ok);
            assert_eq!(
                engine.wars_for_realm(realm_id)[0].status,
                WarStatus::PeaceTreaty
            );
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn world_wonder_completion_flips_mask_journals_mutations_and_matches_silhouette()
    -> Result<(), DbError> {
        let mut conn = open_test_db()?;
        let mut engine = EmpireEngine::new();
        let realm_id = seed_era5_realm(&mut engine);

        // Appoint Chief Engineer + Grand Masonry decree for boosted masonry efficiency.
        assert!(
            engine
                .appoint_council(realm_id, CouncilOffice::ChiefEngineer, "Torin", 10)
                .ok
        );
        assert!(
            engine
                .enact_council_decree(
                    realm_id,
                    CouncilOffice::ChiefEngineer,
                    CouncilDecreeKind::GrandMasonry,
                    11,
                )
                .ok
        );

        let anchor = [320, 110, -140];
        let wonder_bit = 0u8;
        let comm = engine.commission_wonder(
            realm_id,
            WonderKind::CelestialHarvester,
            "Sunspire of Dawnreach",
            wonder_bit,
            anchor,
            11,
        );
        assert!(comm.ok);
        assert_eq!(comm.block_mutations.len(), 1);
        assert_eq!(comm.block_mutations[0].stage, WonderStage::Foundation);
        assert!(!engine.is_wonder_built(wonder_bit));

        // Build synthetic MacroRegion with a WonderSite at `anchor` using the exact same `wonder_id = 0`!
        let region = Arc::new(MacroRegion {
            macro_x: 0,
            macro_z: 0,
            capital: None,
            villages: Vec::new(),
            roads: Vec::new(),
            wardfires: Vec::new(),
            wonder: Some(WonderSite {
                wonder_id: wonder_bit,
                x: anchor[0],
                z: anchor[2],
                base_y: anchor[1],
            }),
        });
        let regions = [Arc::clone(&region)];

        // Before completion, far-LOD silhouette must NOT show the monument yet.
        assert_eq!(
            sample_lod_silhouette(
                &regions,
                anchor[0],
                anchor[2],
                anchor[1],
                16,
                engine.world_era(),
                engine.built_wonders_mask(),
            ),
            None
        );

        // Deliver staged resources across Masonry -> Framing -> Spire -> Completed.
        let s1 = engine.contribute_wonder(1, 200, 0, 12);
        assert!(s1.ok);
        assert!(!engine.is_wonder_built(wonder_bit));
        assert_eq!(engine.wonders_for_realm(realm_id)[0].stage, WonderStage::Masonry);

        let s2 = engine.contribute_wonder(1, 200, 0, 13);
        assert!(s2.ok);
        assert_eq!(engine.wonders_for_realm(realm_id)[0].stage, WonderStage::Framing);

        let s3 = engine.contribute_wonder(1, 250, 0, 14);
        assert!(s3.ok);
        assert!(
            matches!(
                engine.wonders_for_realm(realm_id)[0].stage,
                WonderStage::Spire | WonderStage::Completed
            )
        );

        if !engine.is_wonder_built(wonder_bit) {
            let s4 = engine.contribute_wonder(1, 400, 0, 15);
            assert!(s4.ok);
            assert_eq!(s4.lod_sync, Some((5, wonder_bit_mask(wonder_bit))));
            assert!(s4.messages.iter().any(|m| matches!(
                m,
                EmpireS2C::EraAndWondersUpdated {
                    world_era: 5,
                    built_wonders_mask,
                    ..
                } if *built_wonders_mask == wonder_bit_mask(wonder_bit)
            )));
        }

        // Verify atomic bitmask flip & ContinentalLodHandshake v3 compatibility!
        assert!(engine.is_wonder_built(wonder_bit));
        assert_eq!(engine.built_wonders_mask(), 1u64);
        assert_eq!(engine.world_era(), 5);
        let lod_handshake = ContinentalLodHandshake::new(
            WorldgenVersion::V2,
            42,
            -64,
            1024,
            engine.world_era(),
            engine.built_wonders_mask(),
        );
        assert_eq!(lod_handshake.world_era, 5);
        assert_eq!(lod_handshake.built_wonders_mask, 1u64);

        // After completion, BOTH `sample_chunk_structure` AND `sample_lod_silhouette` render the monument!
        let chunk_span = sample_chunk_structure(
            &regions,
            anchor[0],
            anchor[2],
            anchor[1],
            engine.world_era(),
            engine.built_wonders_mask(),
        );
        assert!(chunk_span.is_some());
        if let Some(span) = chunk_span {
            assert_eq!(span.wall_material, SilhouetteMaterial::WonderGold);
            assert_eq!(span.wall_top_y, anchor[1] + 136);
        }
        let lod = sample_lod_silhouette(
            &regions,
            anchor[0],
            anchor[2],
            anchor[1],
            16,
            engine.world_era(),
            engine.built_wonders_mask(),
        );
        assert!(lod.is_some());
        if let Some(sil) = lod {
            assert_eq!(sil.material, SilhouetteMaterial::WonderGold);
            assert_eq!(sil.top_y, anchor[1] + 136);
        }

        // Persist all 6 tables + journal crash-safe pending_block_mutations!
        let tx_ids = engine.record_pending_mutations(&mut conn)?;
        assert!(
            tx_ids.len() >= 4,
            "Foundation + intermediate stages + Completed must journal pending_block_mutations"
        );
        let in_progress_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pending_block_mutations WHERE status = 'IN_PROGRESS'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(in_progress_count as usize, tx_ids.len());
        for tx_id in &tx_ids {
            commit_block_mutation_batch(&conn, *tx_id)?;
        }
        let committed_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pending_block_mutations WHERE status = 'COMMITTED'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(committed_count as usize, tx_ids.len());

        engine.save_to_db(&mut conn)?;

        // Reload into a brand-new EmpireEngine and verify full persistence!
        let reloaded = EmpireEngine::load_from_db(&conn)?;
        assert_eq!(reloaded.world_era(), 5);
        assert_eq!(reloaded.built_wonders_mask(), wonder_bit_mask(wonder_bit));
        assert_eq!(reloaded.realm_count(), 1);
        assert_eq!(reloaded.vassals_for_realm(realm_id).len(), 3);
        assert_eq!(reloaded.council_for_realm(realm_id).len(), 2);
        let wonders = reloaded.wonders_for_realm(realm_id);
        assert_eq!(wonders.len(), 1);
        assert!(wonders[0].completed);
        assert_eq!(wonders[0].stage, WonderStage::Completed);
        assert_eq!(wonders[0].wonder_bit, wonder_bit);

        Ok(())
    }

    #[test]
    fn contribute_wonder_marks_only_rejects_when_treasury_empty() {
        let mut engine = EmpireEngine::new();
        let realm_id = seed_era5_realm(&mut engine);
        assert!(
            engine
                .commission_wonder(
                    realm_id,
                    WonderKind::FloatingCitadel,
                    "Aegis Citadel",
                    1,
                    [420, 120, -180],
                    11,
                )
                .ok
        );
        // Drain remaining treasury to 0 Marks.
        let bal = engine.realm_summary(realm_id).map_or(0, |r| r.treasury);
        if bal > 0 {
            assert!(engine.transfer_treasury(realm_id, false, bal).ok);
        }
        assert_eq!(engine.realm_summary(realm_id).map(|r| r.treasury), Some(0));

        // Marks-only contribution with 0 treasury must reject with "Treasury Short".
        let res = engine.contribute_wonder(1, 0, 100, 12);
        assert!(!res.ok);
        assert!(matches!(
            res.messages.as_slice(),
            [EmpireS2C::ActionFeedback {
                ok: false,
                title,
                ..
            }] if title == "Treasury Short"
        ));
        assert_eq!(engine.wonders_for_realm(realm_id)[0].resources_contributed, 0);
    }
}
