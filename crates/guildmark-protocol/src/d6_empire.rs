//! Canonical Slice D6 wire protocol for the 5-Era Living Empire Expansion,
//! Realms, Vassals, Dynasties, Royal Council, Territorial Wars, Grand Sieges,
//! and Era V World-Wonders (`guildmark:empire`).
//!
//! Ported from the frozen Guildmark Kotlin oracle (`empire/EmpireData.kt`,
//! `empire/EmpirePayloads.kt`, `empire/EmpireSim.kt`, `war/DiplomacyData.kt`,
//! `war/WarData.kt`, `war/WarPayloads.kt`, `wonder/WonderData.kt`,
//! `wonder/WonderSim.kt`) and aligned bit-for-bit with `guildmark-world`'s
//! `world_era: u8` (`1..=5`) and `built_wonders_mask: u64` horizon layout
//! (`silhouette.rs`, `landmarks.rs`, `continental_lod` v3).

use crate::{Reader, WireError, Writer};

/// Maximum Realm summaries accepted in a single wire payload.
pub const MAX_REALMS_WIRE: usize = 64;
/// Maximum Vassal settlement rows accepted in a single wire payload.
pub const MAX_VASSALS_WIRE: usize = 256;
/// Maximum Royal Council seats accepted in a single wire payload.
pub const MAX_COUNCIL_WIRE: usize = 32;
/// Maximum active War Front summaries accepted in a single wire payload.
pub const MAX_WARS_WIRE: usize = 64;
/// Maximum World-Wonder summaries accepted in a single wire payload.
pub const MAX_WONDERS_WIRE: usize = 64;
/// Maximum active Civic Edicts encoded per Realm summary.
pub const MAX_EDICTS_WIRE: usize = 32;
/// Highest valid `wonder_bit` index inside `built_wonders_mask: u64` (`0..=63`).
pub const MAX_WONDER_BIT: u8 = 63;

// ── Verified `assets/guildmark/sounds.json` Event Keys ───────────────────────────────────────────

/// Wax seal & proclamation cue when a Realm Charter is founded.
pub const SFX_CHARTER_FOUNDED: &str = "works.seal";
/// Monumental beacon flare cue when a Realm ascends to a higher Era.
pub const SFX_ERA_ASCENDED: &str = "works.beacon_flare";
/// Oath pledge cue when a Vassal Settlement swears fealty.
pub const SFX_VASSAL_FEALTY: &str = "works.pledge";
/// Town bell cue when Dynastic succession crowns a new monarch.
pub const SFX_DYNASTY_SUCCESSION: &str = "ambience.bell_town";
/// Royal seal cue when a Civic Edict or Council Decree is enacted.
pub const SFX_COUNCIL_DECREE: &str = "ui.seal";
/// War horn cue when a Territorial War or Grand Siege begins.
pub const SFX_WAR_DECLARED: &str = "works.horn";
/// Fanfare cue when a battle or siege front is won.
pub const SFX_BATTLE_VICTORY: &str = "ui.foe_vanquished";
/// Wax press cue when a Peace Treaty is ratified.
pub const SFX_PEACE_SIGNED: &str = "trade.seal_press";
/// Masonry work cue when a World-Wonder advances a construction stage.
pub const SFX_WONDER_STAGE: &str = "works.stone_set";
/// Unveiling fanfare cue when an Era V World-Wonder completes on the horizon.
pub const SFX_WONDER_COMPLETED: &str = "works.unveil";
/// Coinage cue for treasury transfers, taxes, tributes, and Wonder dividends.
pub const SFX_TREASURY_COINS: &str = "ambience.coins";
/// Resonant great bell cue for the Living Empire morning awakening.
pub const SFX_MORNING_BELL: &str = "ambience.bell_great";

/// Converts a `wonder_bit` (`0..=63`) to its exact `built_wonders_mask` bit, matching
/// `guildmark_world::silhouette::sample_chunk_structure` (`1u64 << (wonder_id & 63)`).
#[inline]
#[must_use]
pub const fn wonder_bit_mask(wonder_bit: u8) -> u64 {
    1u64 << (wonder_bit & MAX_WONDER_BIT)
}

// ── Core Domain Enums ────────────────────────────────────────────────────────────────────────────

/// The 5 sovereign Living Empire progression Eras (`world_era: u8` in `1..=5`),
/// unifying civic realm rank with Guildmark's 5 Arcano-Industrial eras (`EmpireData.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum EmpireEra {
    /// Era 1: Charter (`charter` — Charter & Carts).
    Charter = 1,
    /// Era 2: Barony (`foundry` — Mill & Foundry).
    Barony = 2,
    /// Era 3: Principality (`steam_ley` — Steam, Rail & Ley-Tap).
    Principality = 3,
    /// Era 4: Kingdom (`arcana_high` — High Arcano-Industry).
    Kingdom = 4,
    /// Era 5: Sovereign Empire (`transcendent` — Transcendent Engineering & World-Wonders).
    SovereignEmpire = 5,
}

impl EmpireEra {
    /// All 5 progression eras in ascending order.
    pub const ALL: [Self; 5] = [
        Self::Charter,
        Self::Barony,
        Self::Principality,
        Self::Kingdom,
        Self::SovereignEmpire,
    ];

    /// Numeric `world_era` wire value (`1..=5`) used in `continental_lod` v3 and `BootstrapS2C`.
    #[inline]
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a `1..=5` `world_era` byte.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Charter),
            2 => Ok(Self::Barony),
            3 => Ok(Self::Principality),
            4 => Ok(Self::Kingdom),
            5 => Ok(Self::SovereignEmpire),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Canonical civic identifier.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Charter => "charter",
            Self::Barony => "barony",
            Self::Principality => "principality",
            Self::Kingdom => "kingdom",
            Self::SovereignEmpire => "sovereign_empire",
        }
    }

    /// Matching Kotlin oracle `Era.id` (`EmpireData.kt`).
    #[must_use]
    pub const fn oracle_id(self) -> &'static str {
        match self {
            Self::Charter => "charter",
            Self::Barony => "foundry",
            Self::Principality => "steam_ley",
            Self::Kingdom => "arcana_high",
            Self::SovereignEmpire => "transcendent",
        }
    }

    /// Parses either the civic identifier or the Kotlin oracle identifier.
    #[must_use]
    pub fn parse_id(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "charter" | "1" => Some(Self::Charter),
            "barony" | "foundry" | "2" => Some(Self::Barony),
            "principality" | "steam_ley" | "3" => Some(Self::Principality),
            "kingdom" | "arcana_high" | "4" => Some(Self::Kingdom),
            "sovereign_empire" | "transcendent" | "5" => Some(Self::SovereignEmpire),
            _ => None,
        }
    }

    /// Human-readable Era title for HUD panels and fanfare cards.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Charter => "Era I: Charter",
            Self::Barony => "Era II: Barony",
            Self::Principality => "Era III: Principality",
            Self::Kingdom => "Era IV: Kingdom",
            Self::SovereignEmpire => "Era V: Sovereign Empire",
        }
    }

    /// Arcano-industrial subtitle matching `docs/empire-vision.md`.
    #[must_use]
    pub const fn industrial_subtitle(self) -> &'static str {
        match self {
            Self::Charter => "Charter & Carts",
            Self::Barony => "Mill & Foundry",
            Self::Principality => "Steam, Rail & Ley-Tap",
            Self::Kingdom => "High Arcano-Industry",
            Self::SovereignEmpire => "Transcendent Engineering",
        }
    }

    /// Returns the next progression Era, or `None` at Era V.
    #[must_use]
    pub const fn next(self) -> Option<Self> {
        match self {
            Self::Charter => Some(Self::Barony),
            Self::Barony => Some(Self::Principality),
            Self::Principality => Some(Self::Kingdom),
            Self::Kingdom => Some(Self::SovereignEmpire),
            Self::SovereignEmpire => None,
        }
    }

    /// Treasury Marks cost to ascend into this Era (`EmpireSim.kt::advanceEra` parity).
    #[must_use]
    pub const fn advancement_cost(self) -> i64 {
        match self {
            Self::Charter => 0,
            Self::Barony => 200,
            Self::Principality => 1200,
            Self::Kingdom => 1600,
            Self::SovereignEmpire => 2000,
        }
    }

    /// Minimum civic prosperity required to ascend into this Era.
    #[must_use]
    pub const fn min_prosperity(self) -> u32 {
        match self {
            Self::Charter => 0,
            Self::Barony => 40,
            Self::Principality => 55,
            Self::Kingdom => 70,
            Self::SovereignEmpire => 85,
        }
    }

    /// Minimum sworn vassals required to ascend into this Era.
    #[must_use]
    pub const fn min_vassals(self) -> usize {
        match self {
            Self::Charter | Self::Barony => 0,
            Self::Principality => 1,
            Self::Kingdom => 2,
            Self::SovereignEmpire => 3,
        }
    }
}

/// Physical and civic growth tiers of a chartered capital (`EmpireData.kt::CityTier`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum CityTier {
    /// Founding frontier outpost (`radius = 48`).
    Outpost = 1,
    /// Chartered market town (`radius = 80`).
    CharterTown = 2,
    /// Sovereign free city (`radius = 120`).
    FreeCity = 3,
    /// Walled provincial grand city (`radius = 168`).
    GrandCity = 4,
    /// Imperial metropolis (`radius = 224`).
    Metropolis = 5,
}

impl CityTier {
    /// Decodes a `1..=5` city tier tag.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Outpost),
            2 => Ok(Self::CharterTown),
            3 => Ok(Self::FreeCity),
            4 => Ok(Self::GrandCity),
            5 => Ok(Self::Metropolis),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Next tier in the civic ladder, or `None` at `Metropolis`.
    #[must_use]
    pub const fn next(self) -> Option<Self> {
        match self {
            Self::Outpost => Some(Self::CharterTown),
            Self::CharterTown => Some(Self::FreeCity),
            Self::FreeCity => Some(Self::GrandCity),
            Self::GrandCity => Some(Self::Metropolis),
            Self::Metropolis => None,
        }
    }

    /// City district radius in blocks (`EmpireData.kt`).
    #[must_use]
    pub const fn radius(self) -> i32 {
        match self {
            Self::Outpost => 48,
            Self::CharterTown => 80,
            Self::FreeCity => 120,
            Self::GrandCity => 168,
            Self::Metropolis => 224,
        }
    }

    /// Treasury Marks cost to elevate into this tier (`EmpireData.kt`).
    #[must_use]
    pub const fn elevation_cost(self) -> i64 {
        match self {
            Self::Outpost => 0,
            Self::CharterTown => 120,
            Self::FreeCity => 350,
            Self::GrandCity => 900,
            Self::Metropolis => 2200,
        }
    }

    /// Minimum prosperity score required to elevate into this tier.
    #[must_use]
    pub const fn min_prosperity(self) -> u32 {
        match self {
            Self::Outpost => 0,
            Self::CharterTown => 35,
            Self::FreeCity => 50,
            Self::GrandCity => 65,
            Self::Metropolis => 80,
        }
    }

    /// Base civic population capacity for this tier.
    #[must_use]
    pub const fn base_population(self) -> u32 {
        match self {
            Self::Outpost => 6,
            Self::CharterTown => 16,
            Self::FreeCity => 36,
            Self::GrandCity => 72,
            Self::Metropolis => 140,
        }
    }

    /// Human-readable display title.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Outpost => "Outpost",
            Self::CharterTown => "Charter Town",
            Self::FreeCity => "Free City",
            Self::GrandCity => "Grand City",
            Self::Metropolis => "Metropolis",
        }
    }
}

/// The four Civic Legitimacy founding paths (`EmpireData.kt::CharterPath`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CharterPath {
    /// Charter of Settlement earned through thriving agriculture & homesteads.
    Agrarian = 1,
    /// Free Market Charter earned through trade houses & caravan supply.
    Commercial = 2,
    /// Land Grant earned through Guild Rank & territorial defense.
    Martial = 3,
    /// Patent of Works earned through mastery of crafts, engineering, or magic.
    Artisan = 4,
}

impl CharterPath {
    /// Decodes a `1..=4` charter path tag.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Agrarian),
            2 => Ok(Self::Commercial),
            3 => Ok(Self::Martial),
            4 => Ok(Self::Artisan),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Display name for the Charter UI.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Agrarian => "Charter of Settlement (Agrarian)",
            Self::Commercial => "Free Market Charter (Commercial)",
            Self::Martial => "Sovereign Land Grant (Martial)",
            Self::Artisan => "Patent of Works (Artisan)",
        }
    }
}

/// Civic laws and imperial edicts (`EmpireData.kt::CivicLaw` + imperial decrees).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum CivicEdict {
    /// Boosts trade prosperity and morale at modest tax cost.
    OpenMarkets = 1,
    /// Increases civic security and morale.
    NightWatch = 2,
    /// Raises tax collection at the expense of citizen morale.
    HarvestTithe = 3,
    /// Regular festivals for high morale and steady prosperity.
    FeastDays = 4,
    /// Consecrated street ward-lanterns improving morale and safety.
    WardLighting = 5,
    /// Encourages organic settlement growth and prosperity.
    FreeCharters = 6,
    /// Mobilizes realm levies (+25% military power, -6 morale).
    WarConscription = 7,
    /// Concentrates masons and builders on World-Wonder megaprojects (+25% contribution).
    WonderCorvee = 8,
}

impl CivicEdict {
    /// All 8 canonical edicts.
    pub const ALL: [Self; 8] = [
        Self::OpenMarkets,
        Self::NightWatch,
        Self::HarvestTithe,
        Self::FeastDays,
        Self::WardLighting,
        Self::FreeCharters,
        Self::WarConscription,
        Self::WonderCorvee,
    ];

    /// Decodes a `1..=8` edict tag.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::OpenMarkets),
            2 => Ok(Self::NightWatch),
            3 => Ok(Self::HarvestTithe),
            4 => Ok(Self::FeastDays),
            5 => Ok(Self::WardLighting),
            6 => Ok(Self::FreeCharters),
            7 => Ok(Self::WarConscription),
            8 => Ok(Self::WonderCorvee),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Bitmask bit for SQLite storage (`empire_realms.edicts_mask`).
    #[inline]
    #[must_use]
    pub const fn bit(self) -> u32 {
        1u32 << ((self as u8) - 1)
    }

    /// Daily tax delta in Marks (`EmpireData.kt::CivicLaw`).
    #[must_use]
    pub const fn tax_delta(self) -> i64 {
        match self {
            Self::OpenMarkets | Self::WardLighting | Self::FreeCharters => -2,
            Self::NightWatch | Self::WonderCorvee => -3,
            Self::HarvestTithe => 8,
            Self::FeastDays => -5,
            Self::WarConscription => -4,
        }
    }

    /// Daily morale delta (`EmpireData.kt::CivicLaw`).
    #[must_use]
    pub const fn morale_delta(self) -> i32 {
        match self {
            Self::OpenMarkets => 4,
            Self::NightWatch => 6,
            Self::HarvestTithe => -5,
            Self::FeastDays => 10,
            Self::WardLighting => 5,
            Self::FreeCharters => 3,
            Self::WarConscription => -6,
            Self::WonderCorvee => -3,
        }
    }

    /// Daily prosperity delta (`EmpireData.kt::CivicLaw`).
    #[must_use]
    pub const fn prosperity_delta(self) -> i32 {
        match self {
            Self::OpenMarkets => 8,
            Self::NightWatch => 3,
            Self::HarvestTithe => 2,
            Self::FeastDays | Self::WardLighting => 4,
            Self::FreeCharters => 6,
            Self::WarConscription => -2,
            Self::WonderCorvee => 5,
        }
    }

    /// Human-readable edict name.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::OpenMarkets => "Open Markets",
            Self::NightWatch => "Night Watch",
            Self::HarvestTithe => "Harvest Tithe",
            Self::FeastDays => "Feast Days",
            Self::WardLighting => "Ward Lighting",
            Self::FreeCharters => "Free Charters",
            Self::WarConscription => "War Conscription",
            Self::WonderCorvee => "Wonder Corvee",
        }
    }
}

/// Fealty oath tier sworn by an annexed Vassal Settlement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FealtyTier {
    /// Autonomous tributary paying light Marks with steady loyalty.
    Tributary = 1,
    /// Sworn feudal vassal contributing balanced tribute and levies.
    Vassal = 2,
    /// Fortified border March prioritizing garrison power over tax.
    March = 3,
    /// Fully integrated Crown Province paying high imperial tribute.
    CrownProvince = 4,
}

impl FealtyTier {
    /// Decodes a `1..=4` fealty tier tag.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Tributary),
            2 => Ok(Self::Vassal),
            3 => Ok(Self::March),
            4 => Ok(Self::CrownProvince),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Base daily Guild Marks tribute delivered by a settlement under this oath.
    #[must_use]
    pub const fn base_tribute(self) -> i64 {
        match self {
            Self::Tributary => 18,
            Self::Vassal => 32,
            Self::March => 20,
            Self::CrownProvince => 52,
        }
    }

    /// Base military garrison power lent to the realm's war fronts.
    #[must_use]
    pub const fn base_garrison(self) -> u32 {
        match self {
            Self::Tributary => 10,
            Self::Vassal => 22,
            Self::March => 42,
            Self::CrownProvince => 30,
        }
    }

    /// Daily loyalty drift from this fealty obligation.
    #[must_use]
    pub const fn loyalty_drift(self) -> i32 {
        match self {
            Self::Tributary => 2,
            Self::Vassal => 1,
            Self::March => 0,
            Self::CrownProvince => -1,
        }
    }

    /// Display name for the Vassal Ledger.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Tributary => "Tributary",
            Self::Vassal => "Sworn Vassal",
            Self::March => "Border March",
            Self::CrownProvince => "Crown Province",
        }
    }
}

/// Delegated Royal Council offices (`EmpireData.kt::StewardOffice` + High Chancellor).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum CouncilOffice {
    /// Oversees civic prosperity and city growth.
    Steward = 1,
    /// Commands standing regiments and Grand Sieges.
    Marshal = 2,
    /// Manages imperial taxes, tribute audits, and trade dividends.
    Treasurer = 3,
    /// Directs foundries, blueprint repairs, and Era V World-Wonder works.
    ChiefEngineer = 4,
    /// Guides dynastic legitimacy, vassal fealty, and rival diplomacy.
    HighChancellor = 5,
}

impl CouncilOffice {
    /// Decodes a `1..=5` council office tag.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Steward),
            2 => Ok(Self::Marshal),
            3 => Ok(Self::Treasurer),
            4 => Ok(Self::ChiefEngineer),
            5 => Ok(Self::HighChancellor),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Human-readable office title.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Steward => "Lord Steward",
            Self::Marshal => "Grand Marshal",
            Self::Treasurer => "Imperial Treasurer",
            Self::ChiefEngineer => "Chief Engineer",
            Self::HighChancellor => "High Chancellor",
        }
    }
}

/// Active timed buffs enacted by Royal Council decrees.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CouncilDecreeKind {
    /// +6 daily civic prosperity and +4 morale.
    ProsperityCharter = 1,
    /// +25% army combat power on all active war fronts.
    MartialMuster = 2,
    /// +20% daily tax and vassal tribute yield.
    ImperialAudit = 3,
    /// +35% World-Wonder resource contribution efficiency.
    GrandMasonry = 4,
    /// +5 daily vassal loyalty and +5 dynastic legitimacy.
    FealtyAmnesty = 5,
}

impl CouncilDecreeKind {
    /// Decodes a `1..=5` council decree tag.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::ProsperityCharter),
            2 => Ok(Self::MartialMuster),
            3 => Ok(Self::ImperialAudit),
            4 => Ok(Self::GrandMasonry),
            5 => Ok(Self::FealtyAmnesty),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Default duration in in-game days for this decree.
    #[must_use]
    pub const fn duration_days(self) -> i64 {
        7
    }

    /// Display name for the Council panel.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::ProsperityCharter => "Prosperity Charter",
            Self::MartialMuster => "Martial Muster",
            Self::ImperialAudit => "Imperial Audit",
            Self::GrandMasonry => "Grand Masonry",
            Self::FealtyAmnesty => "Fealty Amnesty",
        }
    }
}

/// Guildmark's four sovereign asymmetric rival powers (`DiplomacyData.kt::RivalDoctrine`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum RivalPower {
    /// Heavy metallurgy, coal/steam, artillery, armored supply trains.
    IronHounds = 1,
    /// Rail monopolies, finance, trade embargoes, mercenary armies.
    ScarletLedger = 2,
    /// High Prayer, consecrated steel, radiant ward-shields, cathedral-wonders.
    GildedStag = 3,
    /// Unrestrained Sorcery, scarred zones, mutagenic alchemy, dark sky-barges.
    AshenCrows = 4,
}

impl RivalPower {
    /// All four sovereign rival powers.
    pub const ALL: [Self; 4] = [
        Self::IronHounds,
        Self::ScarletLedger,
        Self::GildedStag,
        Self::AshenCrows,
    ];

    /// Decodes a `1..=4` rival power tag.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::IronHounds),
            2 => Ok(Self::ScarletLedger),
            3 => Ok(Self::GildedStag),
            4 => Ok(Self::AshenCrows),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Baseline military power (`DiplomacyData.kt::defaultPowers`).
    #[must_use]
    pub const fn base_military(self) -> u32 {
        match self {
            Self::IronHounds => 65,
            Self::ScarletLedger => 40,
            Self::GildedStag => 55,
            Self::AshenCrows => 50,
        }
    }

    /// Display name for War Front banners and diplomacy screens.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::IronHounds => "The Iron Hounds",
            Self::ScarletLedger => "The Scarlet Ledger",
            Self::GildedStag => "The Gilded Stag",
            Self::AshenCrows => "The Ashen Crows",
        }
    }
}

/// Diplomatic stance between the player's Realm and a [`RivalPower`] (`DiplomacyData.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DiplomaticStance {
    /// Sworn defensive and commercial alliance.
    Allied = 1,
    /// Active mutual trade dividend pact.
    TradePact = 2,
    /// Neutral diplomatic relations.
    Neutral = 3,
    /// Cold geopolitical rivalry.
    Rivalry = 4,
    /// Trade embargo imposed.
    Embargoed = 5,
    /// Open territorial war.
    AtWar = 6,
}

impl DiplomaticStance {
    /// Decodes a `1..=6` diplomatic stance tag.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Allied),
            2 => Ok(Self::TradePact),
            3 => Ok(Self::Neutral),
            4 => Ok(Self::Rivalry),
            5 => Ok(Self::Embargoed),
            6 => Ok(Self::AtWar),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// Recruitable provincial army regiments scaling across Eras (`WarData.kt::RegimentKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RegimentKind {
    /// Era I provincial footmen (`cost = 80`, `power = 22`).
    Infantry = 1,
    /// Era II consecrated heavy cavalry & ward-golem escort (`cost = 140`, `power = 42`).
    WardKnights = 2,
    /// Era III steam-ley siege batteries (`cost = 200`, `power = 68`).
    ArcanoArtillery = 3,
    /// Era IV armored sky-dreadnought wing (`cost = 360`, `power = 115`).
    SkyDreadnought = 4,
}

impl RegimentKind {
    /// Decodes a `1..=4` regiment kind tag.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Infantry),
            2 => Ok(Self::WardKnights),
            3 => Ok(Self::ArcanoArtillery),
            4 => Ok(Self::SkyDreadnought),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Minimum [`EmpireEra`] required to recruit this regiment.
    #[must_use]
    pub const fn min_era(self) -> EmpireEra {
        match self {
            Self::Infantry => EmpireEra::Charter,
            Self::WardKnights => EmpireEra::Barony,
            Self::ArcanoArtillery => EmpireEra::Principality,
            Self::SkyDreadnought => EmpireEra::Kingdom,
        }
    }

    /// Treasury Marks recruitment cost.
    #[must_use]
    pub const fn cost_marks(self) -> i64 {
        match self {
            Self::Infantry => 80,
            Self::WardKnights => 140,
            Self::ArcanoArtillery => 200,
            Self::SkyDreadnought => 360,
        }
    }

    /// Standing combat power contributed to war fronts.
    #[must_use]
    pub const fn power(self) -> u32 {
        match self {
            Self::Infantry => 22,
            Self::WardKnights => 42,
            Self::ArcanoArtillery => 68,
            Self::SkyDreadnought => 115,
        }
    }
}

/// Lifecycle state of a territorial war front.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum WarStatus {
    /// Skirmishes and border maneuvering active.
    Active = 1,
    /// Grand Siege underway against rival fortress walls.
    SiegeInProgress = 2,
    /// Decisive imperial victory achieved.
    Victory = 3,
    /// Imperial setback or capitulation.
    Defeat = 4,
    /// Concluded via negotiated Peace Treaty.
    PeaceTreaty = 5,
}

impl WarStatus {
    /// Decodes a `1..=5` war status tag.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Active),
            2 => Ok(Self::SiegeInProgress),
            3 => Ok(Self::Victory),
            4 => Ok(Self::Defeat),
            5 => Ok(Self::PeaceTreaty),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Returns `true` while hostilities are still ongoing.
    #[must_use]
    pub const fn is_ongoing(self) -> bool {
        matches!(self, Self::Active | Self::SiegeInProgress)
    }
}

/// Monumental Era V World-Wonders (`WonderData.kt::WonderKind` + extended Horizon monuments).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum WonderKind {
    /// Towering gilded obsidian & quartz horizon spire (`WonderData.kt`: cost 650, grid 350 MW).
    CelestialHarvester = 1,
    /// Sky-citadel suspended on ley-tether chains (`WonderData.kt`: cost 800, war power 75).
    FloatingCitadel = 2,
    /// Colossal dimensional portal ring (`WonderData.kt`: cost 950, daily dividend 120).
    RiftEngine = 3,
    /// High-altitude celestial observatory & astrolabe dome (`cost = 750`, grid 180 MW).
    GrandObservatory = 4,
    /// Continental beacon spire radiating across the 256-chunk horizon (`cost = 1100`, grid 420 MW).
    SovereignBeaconSpire = 5,
}

impl WonderKind {
    /// Decodes a `1..=5` wonder kind tag.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::CelestialHarvester),
            2 => Ok(Self::FloatingCitadel),
            3 => Ok(Self::RiftEngine),
            4 => Ok(Self::GrandObservatory),
            5 => Ok(Self::SovereignBeaconSpire),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Canonical identifier matching `WonderData.kt`.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::CelestialHarvester => "celestial_harvester",
            Self::FloatingCitadel => "floating_citadel",
            Self::RiftEngine => "rift_engine",
            Self::GrandObservatory => "grand_observatory",
            Self::SovereignBeaconSpire => "sovereign_beacon_spire",
        }
    }

    /// Display name shown on the Wonder Console and completion celebration banner.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::CelestialHarvester => "Celestial Aether Harvester",
            Self::FloatingCitadel => "Imperial Floating Citadel",
            Self::RiftEngine => "Dimensional Rift-Engine",
            Self::GrandObservatory => "Grand Astral Observatory",
            Self::SovereignBeaconSpire => "Sovereign Horizon Beacon Spire",
        }
    }

    /// Commissioning cost in treasury Guild Marks (`WonderData.kt`).
    #[must_use]
    pub const fn commission_cost(self) -> i64 {
        match self {
            Self::CelestialHarvester => 650,
            Self::FloatingCitadel => 800,
            Self::RiftEngine => 950,
            Self::GrandObservatory => 750,
            Self::SovereignBeaconSpire => 1100,
        }
    }

    /// Total construction resource units required across all 4 build stages to complete.
    #[must_use]
    pub const fn resources_required(self) -> u32 {
        match self {
            Self::CelestialHarvester => 1000,
            Self::FloatingCitadel => 1200,
            Self::RiftEngine => 1400,
            Self::GrandObservatory => 1100,
            Self::SovereignBeaconSpire => 1600,
        }
    }

    /// Continental Aether Grid power output in MW once completed (`WonderData.kt`).
    #[must_use]
    pub const fn grid_mw(self) -> u32 {
        match self {
            Self::CelestialHarvester => 350,
            Self::FloatingCitadel => 140,
            Self::RiftEngine => 220,
            Self::GrandObservatory => 180,
            Self::SovereignBeaconSpire => 420,
        }
    }

    /// Daily Guild Marks dividend paid into the owning realm's treasury (`WonderData.kt`).
    #[must_use]
    pub const fn daily_dividend(self) -> i64 {
        match self {
            Self::CelestialHarvester => 85,
            Self::FloatingCitadel => 60,
            Self::RiftEngine => 120,
            Self::GrandObservatory => 95,
            Self::SovereignBeaconSpire => 150,
        }
    }

    /// Strategic war power bonus granted while standing (`WonderData.kt`).
    #[must_use]
    pub const fn war_power_bonus(self) -> u32 {
        match self {
            Self::CelestialHarvester => 20,
            Self::FloatingCitadel => 75,
            Self::RiftEngine => 45,
            Self::GrandObservatory => 35,
            Self::SovereignBeaconSpire => 90,
        }
    }

    /// Default `wonder_bit` slot (`0..=63`) when commissioned without an explicit surveyed site bit.
    #[must_use]
    pub const fn default_bit(self) -> u8 {
        (self as u8) - 1
    }
}

/// Five sequential multi-stage construction milestones for an Era V World-Wonder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum WonderStage {
    /// `0..25%` — Foundation plinth & subterranean anchor pilings.
    Foundation = 0,
    /// `25..50%` — Carved marble & gilded blackstone lower masonry.
    Masonry = 1,
    /// `50..75%` — Buttresses, cantilevered arches, and sky-framing.
    Framing = 2,
    /// `75..99%` — Soaring central spire and radiant crown assembly.
    Spire = 3,
    /// `100%` — Monument completed; `built_wonders_mask` bit active on 256-chunk horizon.
    Completed = 4,
}

impl WonderStage {
    /// Decodes a `0..=4` construction stage tag.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::Foundation),
            1 => Ok(Self::Masonry),
            2 => Ok(Self::Framing),
            3 => Ok(Self::Spire),
            4 => Ok(Self::Completed),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Computes the authoritative [`WonderStage`] from contributed vs. required resources.
    #[must_use]
    pub const fn from_progress(contributed: u32, required: u32, completed: bool) -> Self {
        if completed || required == 0 || contributed >= required {
            return Self::Completed;
        }
        let pct = ((contributed as u64) * 100) / (required as u64);
        match pct {
            0..=24 => Self::Foundation,
            25..=49 => Self::Masonry,
            50..=74 => Self::Framing,
            _ => Self::Spire,
        }
    }

    /// Human-readable construction stage name.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Foundation => "Foundation",
            Self::Masonry => "Masonry",
            Self::Framing => "Framing",
            Self::Spire => "Spire",
            Self::Completed => "Completed",
        }
    }

    /// Vertical height span `(y_min_offset, y_max_offset)` above `anchor_pos[1]` for this stage,
    /// matching `guildmark_world::silhouette::sample_chunk_structure`'s 136-block monument height.
    #[must_use]
    pub const fn vertical_span_offsets(self) -> (i32, i32) {
        match self {
            Self::Foundation => (1, 22),
            Self::Masonry => (23, 58),
            Self::Framing => (59, 98),
            Self::Spire => (99, 128),
            Self::Completed => (129, 136),
        }
    }
}

// ── Wire Summary Structs ─────────────────────────────────────────────────────────────────────────

/// Snapshot of a player-founded Sovereign Realm for the Charter & Era overview panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RealmSummary {
    /// Persistent SQLite `realm_id`.
    pub realm_id: i64,
    /// Realm display name.
    pub name: String,
    /// Founding player UUID string.
    pub founder_uuid: String,
    /// Founding player display name.
    pub founder_name: String,
    /// Civic legitimacy path used to seal the Charter.
    pub charter_path: CharterPath,
    /// Current sovereign Era (`1..=5`).
    pub era: EmpireEra,
    /// Current physical capital growth tier.
    pub tier: CityTier,
    /// Capital anchor coordinates `[x, y, z]`.
    pub capital_pos: [i32; 3],
    /// Realm treasury balance in Guild Marks.
    pub treasury: i64,
    /// Tax rate in basis points (`1000` = `10.0%`).
    pub tax_rate_bps: u16,
    /// Most recent daily net income (taxes + tributes + dividends).
    pub daily_income: i64,
    /// Citizen morale (`0..=100`).
    pub morale: u8,
    /// Civic prosperity score.
    pub prosperity: u32,
    /// Total realm population across capital + districts.
    pub population: u32,
    /// Currently enacted civic laws & imperial edicts.
    pub active_edicts: Vec<CivicEdict>,
    /// In-game day the Charter was sealed.
    pub founded_day: i64,
}

/// Snapshot of one sworn Vassal Settlement in the Vassal & Treasury ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VassalSummary {
    /// Persistent SQLite `vassal_id`.
    pub vassal_id: i64,
    /// Owning `realm_id`.
    pub realm_id: i64,
    /// Settlement name.
    pub settlement_name: String,
    /// Fealty oath classification.
    pub fealty: FealtyTier,
    /// Loyalty rating (`0..=100`).
    pub loyalty: u8,
    /// Effective daily Marks tribute paid to the suzerain realm.
    pub tribute_marks: i64,
    /// Garrison combat power contributed during wars.
    pub garrison_power: u32,
    /// Settlement center coordinates `[x, y, z]`.
    pub pos: [i32; 3],
    /// In-game day fealty was sworn.
    pub sworn_day: i64,
}

/// Snapshot of a Realm's ruling Dynasty & succession line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DynastySummary {
    /// Persistent SQLite `dynasty_id`.
    pub dynasty_id: i64,
    /// Owning `realm_id`.
    pub realm_id: i64,
    /// Noble house name (e.g. `"House Vaelen"`).
    pub house_name: String,
    /// Heraldic house motto.
    pub motto: String,
    /// Reigning monarch's name.
    pub monarch_name: String,
    /// Monarch age in years.
    pub monarch_age: u16,
    /// Dynastic generation number (`1`, `2`, `3`, ...).
    pub generation: u16,
    /// Crown legitimacy (`0..=100`).
    pub legitimacy: u8,
    /// Designated heir's name, if named.
    pub heir_name: Option<String>,
    /// Heir age in years.
    pub heir_age: u16,
    /// In-game day the dynasty was founded.
    pub founded_day: i64,
}

/// Snapshot of one appointed Royal Council seat and its active decree buff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CouncilMemberSummary {
    /// Persistent SQLite `member_id`.
    pub member_id: i64,
    /// Owning `realm_id`.
    pub realm_id: i64,
    /// Appointed office.
    pub office: CouncilOffice,
    /// Councilor's name.
    pub holder_name: String,
    /// Skill level (`1..=10`).
    pub skill_level: u8,
    /// Active timed decree, if any.
    pub active_decree: Option<CouncilDecreeKind>,
    /// In-game day the active decree expires (`0` if none).
    pub decree_expires_day: i64,
}

/// Snapshot of a Territorial War Front & Grand Siege status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WarFrontSummary {
    /// Persistent SQLite `war_id`.
    pub war_id: i64,
    /// Owning `realm_id`.
    pub realm_id: i64,
    /// Rival sovereign power on this front.
    pub rival: RivalPower,
    /// Current diplomatic stance.
    pub stance: DiplomaticStance,
    /// Current war lifecycle status.
    pub status: WarStatus,
    /// War score in `-100..=100` (`>= 100` = decisive victory, `<= -100` = setback).
    pub war_score: i32,
    /// Standing imperial army + vassal + wonder combat power.
    pub our_army_power: u32,
    /// Rival sovereign power military strength.
    pub enemy_army_power: u32,
    /// Supply line readiness percentage (`50..=150`).
    pub supply_rating: u8,
    /// Grand Siege progress (`0..=100`).
    pub siege_progress: u8,
    /// Number of siege-damaged blocks queued for `BuilderCrew` restoration.
    pub pending_repairs: u32,
    /// In-game day hostilities began.
    pub started_day: i64,
}

/// Snapshot of an Era V World-Wonder construction project or completed Horizon monument.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldWonderSummary {
    /// Persistent SQLite `wonder_id`.
    pub wonder_id: i64,
    /// Owning `realm_id`.
    pub realm_id: i64,
    /// Monument archetype.
    pub kind: WonderKind,
    /// Player-chosen monument title.
    pub name: String,
    /// Bit index (`0..=63`) mapped to `built_wonders_mask: u64` (`1u64 << (wonder_bit & 63)`).
    pub wonder_bit: u8,
    /// Current construction milestone (`Foundation -> Masonry -> Framing -> Spire -> Completed`).
    pub stage: WonderStage,
    /// Plinth anchor coordinates `[x, y, z]`.
    pub anchor_pos: [i32; 3],
    /// Cumulative resources contributed so far.
    pub resources_contributed: u32,
    /// Total resources needed for completion.
    pub resources_required: u32,
    /// Continental Aether Grid output once standing (MW).
    pub grid_mw: u32,
    /// Daily Guild Marks dividend once standing.
    pub daily_dividend: i64,
    /// Whether the monument is finished and live on the 256-chunk horizon.
    pub completed: bool,
    /// In-game day construction was commissioned.
    pub started_day: i64,
    /// In-game day construction completed, if finished.
    pub completed_day: Option<i64>,
}

impl WorldWonderSummary {
    /// Construction completion percentage in `0..=100`.
    #[must_use]
    pub const fn progress_percent(&self) -> u8 {
        if self.completed || self.resources_required == 0 {
            return 100;
        }
        let pct = ((self.resources_contributed as u64) * 100) / (self.resources_required as u64);
        if pct >= 100 { 99 } else { pct as u8 }
    }
}

// ── Binary Codec Helpers ─────────────────────────────────────────────────────────────────────────

fn write_pos(w: &mut Writer, pos: [i32; 3]) {
    w.i32(pos[0]);
    w.i32(pos[1]);
    w.i32(pos[2]);
}

fn read_pos(r: &mut Reader<'_>) -> Result<[i32; 3], WireError> {
    Ok([r.i32()?, r.i32()?, r.i32()?])
}

fn write_realm(w: &mut Writer, realm: &RealmSummary) {
    w.i64(realm.realm_id);
    w.str(&realm.name);
    w.str(&realm.founder_uuid);
    w.str(&realm.founder_name);
    w.u8(realm.charter_path as u8);
    w.u8(realm.era.as_u8());
    w.u8(realm.tier as u8);
    write_pos(w, realm.capital_pos);
    w.i64(realm.treasury);
    w.u16(realm.tax_rate_bps);
    w.i64(realm.daily_income);
    w.u8(realm.morale);
    w.u32(realm.prosperity);
    w.u32(realm.population);
    let count = realm.active_edicts.len().min(MAX_EDICTS_WIRE);
    w.u8(count as u8);
    for &edict in &realm.active_edicts[..count] {
        w.u8(edict as u8);
    }
    w.i64(realm.founded_day);
}

fn read_realm(r: &mut Reader<'_>) -> Result<RealmSummary, WireError> {
    let realm_id = r.i64()?;
    let name = r.str()?;
    let founder_uuid = r.str()?;
    let founder_name = r.str()?;
    let charter_path = CharterPath::from_u8(r.u8()?)?;
    let era = EmpireEra::from_u8(r.u8()?)?;
    let tier = CityTier::from_u8(r.u8()?)?;
    let capital_pos = read_pos(r)?;
    let treasury = r.i64()?;
    let tax_rate_bps = r.u16()?;
    let daily_income = r.i64()?;
    let morale = r.u8()?;
    let prosperity = r.u32()?;
    let population = r.u32()?;
    let edict_count = r.u8()? as usize;
    if edict_count > MAX_EDICTS_WIRE {
        return Err(WireError::LimitExceeded("realm_edicts"));
    }
    let mut active_edicts = Vec::with_capacity(edict_count);
    for _ in 0..edict_count {
        active_edicts.push(CivicEdict::from_u8(r.u8()?)?);
    }
    let founded_day = r.i64()?;
    Ok(RealmSummary {
        realm_id,
        name,
        founder_uuid,
        founder_name,
        charter_path,
        era,
        tier,
        capital_pos,
        treasury,
        tax_rate_bps,
        daily_income,
        morale,
        prosperity,
        population,
        active_edicts,
        founded_day,
    })
}

fn write_vassal(w: &mut Writer, v: &VassalSummary) {
    w.i64(v.vassal_id);
    w.i64(v.realm_id);
    w.str(&v.settlement_name);
    w.u8(v.fealty as u8);
    w.u8(v.loyalty);
    w.i64(v.tribute_marks);
    w.u32(v.garrison_power);
    write_pos(w, v.pos);
    w.i64(v.sworn_day);
}

fn read_vassal(r: &mut Reader<'_>) -> Result<VassalSummary, WireError> {
    Ok(VassalSummary {
        vassal_id: r.i64()?,
        realm_id: r.i64()?,
        settlement_name: r.str()?,
        fealty: FealtyTier::from_u8(r.u8()?)?,
        loyalty: r.u8()?,
        tribute_marks: r.i64()?,
        garrison_power: r.u32()?,
        pos: read_pos(r)?,
        sworn_day: r.i64()?,
    })
}

fn write_dynasty(w: &mut Writer, d: &DynastySummary) {
    w.i64(d.dynasty_id);
    w.i64(d.realm_id);
    w.str(&d.house_name);
    w.str(&d.motto);
    w.str(&d.monarch_name);
    w.u16(d.monarch_age);
    w.u16(d.generation);
    w.u8(d.legitimacy);
    w.opt_str(d.heir_name.as_deref());
    w.u16(d.heir_age);
    w.i64(d.founded_day);
}

fn read_dynasty(r: &mut Reader<'_>) -> Result<DynastySummary, WireError> {
    Ok(DynastySummary {
        dynasty_id: r.i64()?,
        realm_id: r.i64()?,
        house_name: r.str()?,
        motto: r.str()?,
        monarch_name: r.str()?,
        monarch_age: r.u16()?,
        generation: r.u16()?,
        legitimacy: r.u8()?,
        heir_name: r.opt_str()?,
        heir_age: r.u16()?,
        founded_day: r.i64()?,
    })
}

fn write_council_member(w: &mut Writer, c: &CouncilMemberSummary) {
    w.i64(c.member_id);
    w.i64(c.realm_id);
    w.u8(c.office as u8);
    w.str(&c.holder_name);
    w.u8(c.skill_level);
    match c.active_decree {
        Some(d) => {
            w.bool(true);
            w.u8(d as u8);
        }
        None => w.bool(false),
    }
    w.i64(c.decree_expires_day);
}

fn read_council_member(r: &mut Reader<'_>) -> Result<CouncilMemberSummary, WireError> {
    let member_id = r.i64()?;
    let realm_id = r.i64()?;
    let office = CouncilOffice::from_u8(r.u8()?)?;
    let holder_name = r.str()?;
    let skill_level = r.u8()?;
    let active_decree = if r.bool()? {
        Some(CouncilDecreeKind::from_u8(r.u8()?)?)
    } else {
        None
    };
    let decree_expires_day = r.i64()?;
    Ok(CouncilMemberSummary {
        member_id,
        realm_id,
        office,
        holder_name,
        skill_level,
        active_decree,
        decree_expires_day,
    })
}

fn write_war_front(w: &mut Writer, f: &WarFrontSummary) {
    w.i64(f.war_id);
    w.i64(f.realm_id);
    w.u8(f.rival as u8);
    w.u8(f.stance as u8);
    w.u8(f.status as u8);
    w.i32(f.war_score);
    w.u32(f.our_army_power);
    w.u32(f.enemy_army_power);
    w.u8(f.supply_rating);
    w.u8(f.siege_progress);
    w.u32(f.pending_repairs);
    w.i64(f.started_day);
}

fn read_war_front(r: &mut Reader<'_>) -> Result<WarFrontSummary, WireError> {
    Ok(WarFrontSummary {
        war_id: r.i64()?,
        realm_id: r.i64()?,
        rival: RivalPower::from_u8(r.u8()?)?,
        stance: DiplomaticStance::from_u8(r.u8()?)?,
        status: WarStatus::from_u8(r.u8()?)?,
        war_score: r.i32()?,
        our_army_power: r.u32()?,
        enemy_army_power: r.u32()?,
        supply_rating: r.u8()?,
        siege_progress: r.u8()?,
        pending_repairs: r.u32()?,
        started_day: r.i64()?,
    })
}

fn write_wonder(w: &mut Writer, ww: &WorldWonderSummary) {
    w.i64(ww.wonder_id);
    w.i64(ww.realm_id);
    w.u8(ww.kind as u8);
    w.str(&ww.name);
    w.u8(ww.wonder_bit & MAX_WONDER_BIT);
    w.u8(ww.stage as u8);
    write_pos(w, ww.anchor_pos);
    w.u32(ww.resources_contributed);
    w.u32(ww.resources_required);
    w.u32(ww.grid_mw);
    w.i64(ww.daily_dividend);
    w.bool(ww.completed);
    w.i64(ww.started_day);
    match ww.completed_day {
        Some(day) => {
            w.bool(true);
            w.i64(day);
        }
        None => w.bool(false),
    }
}

fn read_wonder(r: &mut Reader<'_>) -> Result<WorldWonderSummary, WireError> {
    let wonder_id = r.i64()?;
    let realm_id = r.i64()?;
    let kind = WonderKind::from_u8(r.u8()?)?;
    let name = r.str()?;
    let wonder_bit = r.u8()?;
    if wonder_bit > MAX_WONDER_BIT {
        return Err(WireError::LimitExceeded("wonder_bit"));
    }
    let stage = WonderStage::from_u8(r.u8()?)?;
    let anchor_pos = read_pos(r)?;
    let resources_contributed = r.u32()?;
    let resources_required = r.u32()?;
    let grid_mw = r.u32()?;
    let daily_dividend = r.i64()?;
    let completed = r.bool()?;
    let started_day = r.i64()?;
    let completed_day = if r.bool()? { Some(r.i64()?) } else { None };
    Ok(WorldWonderSummary {
        wonder_id,
        realm_id,
        kind,
        name,
        wonder_bit,
        stage,
        anchor_pos,
        resources_contributed,
        resources_required,
        grid_mw,
        daily_dividend,
        completed,
        started_day,
        completed_day,
    })
}

// ── Client -> Server (`guildmark:empire`) ────────────────────────────────────────────────────────

/// Client -> Server actions on `guildmark:empire` (`crate::CHANNEL_EMPIRE`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EmpireC2S {
    /// Requests a full realm overview snapshot (`None` picks the player's primary realm).
    RequestOverview {
        /// Optional specific `realm_id`.
        realm_id: Option<i64>,
    },
    /// Seals a new Era I Realm Charter at `capital_pos`.
    FoundRealm {
        /// Proposed Realm name.
        name: String,
        /// Civic Legitimacy founding path.
        path: CharterPath,
        /// Capital coordinates `[x, y, z]`.
        capital_pos: [i32; 3],
    },
    /// Advances a realm to the next sovereign Era (`1 -> 2 -> 3 -> 4 -> 5`).
    AdvanceEra {
        /// Target `realm_id`.
        realm_id: i64,
    },
    /// Elevates a realm's capital city tier (`Outpost -> Metropolis`).
    ElevateCityTier {
        /// Target `realm_id`.
        realm_id: i64,
    },
    /// Deposits into or withdraws Guild Marks from the realm treasury.
    TreasuryTransfer {
        /// Target `realm_id`.
        realm_id: i64,
        /// `true` to deposit into treasury, `false` to withdraw.
        deposit: bool,
        /// Positive Guild Marks amount.
        amount: i64,
    },
    /// Sets the realm's tax rate in basis points (`0..=3500`).
    SetTaxRate {
        /// Target `realm_id`.
        realm_id: i64,
        /// Tax rate in basis points (`1000` = `10%`).
        tax_rate_bps: u16,
    },
    /// Enacts or repeals a [`CivicEdict`].
    ToggleEdict {
        /// Target `realm_id`.
        realm_id: i64,
        /// Civic edict to toggle.
        edict: CivicEdict,
    },
    /// Annexes a settlement as a sworn vassal under `fealty`.
    AnnexVassal {
        /// Suzerain `realm_id`.
        realm_id: i64,
        /// Vassal settlement name.
        settlement_name: String,
        /// Sworn fealty tier.
        fealty: FealtyTier,
        /// Settlement anchor coordinates `[x, y, z]`.
        pos: [i32; 3],
    },
    /// Changes an existing vassal's fealty oath tier.
    UpdateVassalFealty {
        /// Target `vassal_id`.
        vassal_id: i64,
        /// New fealty classification.
        fealty: FealtyTier,
    },
    /// Founds or updates a realm's ruling Dynasty & named heir.
    FoundOrUpdateDynasty {
        /// Target `realm_id`.
        realm_id: i64,
        /// Noble house name.
        house_name: String,
        /// House motto.
        motto: String,
        /// Reigning monarch's name.
        monarch_name: String,
        /// Optional designated heir name.
        heir_name: Option<String>,
    },
    /// Triggers dynastic succession (crowning the heir and advancing generation).
    TriggerSuccession {
        /// Target `realm_id`.
        realm_id: i64,
        /// Optional next designated heir.
        new_heir_name: Option<String>,
    },
    /// Appoints a councilor to a Royal Council office.
    AppointCouncil {
        /// Target `realm_id`.
        realm_id: i64,
        /// Council office seat.
        office: CouncilOffice,
        /// Councilor display name.
        holder_name: String,
    },
    /// Enacts a timed Royal Council decree buff.
    EnactCouncilDecree {
        /// Target `realm_id`.
        realm_id: i64,
        /// Issuing council office.
        office: CouncilOffice,
        /// Decree buff to activate.
        decree: CouncilDecreeKind,
    },
    /// Declares a Territorial War against one of the four rival powers.
    DeclareWar {
        /// Target `realm_id`.
        realm_id: i64,
        /// Rival power target.
        rival: RivalPower,
    },
    /// Recruits a standing military regiment into the realm's army.
    RaiseRegiment {
        /// Target `realm_id`.
        realm_id: i64,
        /// Regiment archetype.
        kind: RegimentKind,
    },
    /// Resolves a field battle or launches a Grand Siege on an active war front.
    LaunchBattleOrSiege {
        /// Target `war_id`.
        war_id: i64,
        /// `true` for a Grand Siege assault, `false` for a field engagement.
        grand_siege: bool,
    },
    /// Offers or ratifies a Peace Treaty closing an active war.
    OfferPeace {
        /// Target `war_id`.
        war_id: i64,
        /// Guild Marks reparations demanded (positive) or offered (negative).
        demand_tribute: i64,
    },
    /// Commissions a multi-stage Era V World-Wonder anchored at `anchor_pos` for `wonder_bit`.
    CommissionWonder {
        /// Owning `realm_id`.
        realm_id: i64,
        /// Monument archetype.
        kind: WonderKind,
        /// Monument custom display title.
        name: String,
        /// Bit index (`0..=63`) in `built_wonders_mask: u64`.
        wonder_bit: u8,
        /// Plinth world coordinates `[x, y, z]`.
        anchor_pos: [i32; 3],
    },
    /// Contributes building materials and/or Guild Marks toward a World-Wonder stage.
    ContributeWonder {
        /// Target `wonder_id`.
        wonder_id: i64,
        /// Material units delivered.
        materials: u32,
        /// Additional Guild Marks funded for `BuilderCrews`.
        marks: i64,
    },
}

impl EmpireC2S {
    /// Encodes this message with the canonical `"GM"` + `PROTOCOL_VERSION` envelope.
    #[allow(clippy::too_many_lines)]
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::RequestOverview { realm_id } => {
                let mut w = Writer::with_header(10);
                w.u8(1);
                match realm_id {
                    Some(id) => {
                        w.bool(true);
                        w.i64(*id);
                    }
                    None => w.bool(false),
                }
                w.into_vec()
            }
            Self::FoundRealm {
                name,
                path,
                capital_pos,
            } => {
                let mut w = Writer::with_header(24 + name.len());
                w.u8(2);
                w.str(name);
                w.u8(*path as u8);
                write_pos(&mut w, *capital_pos);
                w.into_vec()
            }
            Self::AdvanceEra { realm_id } => {
                let mut w = Writer::with_header(10);
                w.u8(3);
                w.i64(*realm_id);
                w.into_vec()
            }
            Self::ElevateCityTier { realm_id } => {
                let mut w = Writer::with_header(10);
                w.u8(4);
                w.i64(*realm_id);
                w.into_vec()
            }
            Self::TreasuryTransfer {
                realm_id,
                deposit,
                amount,
            } => {
                let mut w = Writer::with_header(20);
                w.u8(5);
                w.i64(*realm_id);
                w.bool(*deposit);
                w.i64(*amount);
                w.into_vec()
            }
            Self::SetTaxRate {
                realm_id,
                tax_rate_bps,
            } => {
                let mut w = Writer::with_header(12);
                w.u8(6);
                w.i64(*realm_id);
                w.u16(*tax_rate_bps);
                w.into_vec()
            }
            Self::ToggleEdict { realm_id, edict } => {
                let mut w = Writer::with_header(12);
                w.u8(7);
                w.i64(*realm_id);
                w.u8(*edict as u8);
                w.into_vec()
            }
            Self::AnnexVassal {
                realm_id,
                settlement_name,
                fealty,
                pos,
            } => {
                let mut w = Writer::with_header(32 + settlement_name.len());
                w.u8(8);
                w.i64(*realm_id);
                w.str(settlement_name);
                w.u8(*fealty as u8);
                write_pos(&mut w, *pos);
                w.into_vec()
            }
            Self::UpdateVassalFealty { vassal_id, fealty } => {
                let mut w = Writer::with_header(12);
                w.u8(9);
                w.i64(*vassal_id);
                w.u8(*fealty as u8);
                w.into_vec()
            }
            Self::FoundOrUpdateDynasty {
                realm_id,
                house_name,
                motto,
                monarch_name,
                heir_name,
            } => {
                let mut w = Writer::with_header(
                    24 + house_name.len() + motto.len() + monarch_name.len(),
                );
                w.u8(10);
                w.i64(*realm_id);
                w.str(house_name);
                w.str(motto);
                w.str(monarch_name);
                w.opt_str(heir_name.as_deref());
                w.into_vec()
            }
            Self::TriggerSuccession {
                realm_id,
                new_heir_name,
            } => {
                let mut w = Writer::with_header(16);
                w.u8(11);
                w.i64(*realm_id);
                w.opt_str(new_heir_name.as_deref());
                w.into_vec()
            }
            Self::AppointCouncil {
                realm_id,
                office,
                holder_name,
            } => {
                let mut w = Writer::with_header(16 + holder_name.len());
                w.u8(12);
                w.i64(*realm_id);
                w.u8(*office as u8);
                w.str(holder_name);
                w.into_vec()
            }
            Self::EnactCouncilDecree {
                realm_id,
                office,
                decree,
            } => {
                let mut w = Writer::with_header(12);
                w.u8(13);
                w.i64(*realm_id);
                w.u8(*office as u8);
                w.u8(*decree as u8);
                w.into_vec()
            }
            Self::DeclareWar { realm_id, rival } => {
                let mut w = Writer::with_header(12);
                w.u8(14);
                w.i64(*realm_id);
                w.u8(*rival as u8);
                w.into_vec()
            }
            Self::RaiseRegiment { realm_id, kind } => {
                let mut w = Writer::with_header(12);
                w.u8(15);
                w.i64(*realm_id);
                w.u8(*kind as u8);
                w.into_vec()
            }
            Self::LaunchBattleOrSiege {
                war_id,
                grand_siege,
            } => {
                let mut w = Writer::with_header(12);
                w.u8(16);
                w.i64(*war_id);
                w.bool(*grand_siege);
                w.into_vec()
            }
            Self::OfferPeace {
                war_id,
                demand_tribute,
            } => {
                let mut w = Writer::with_header(20);
                w.u8(17);
                w.i64(*war_id);
                w.i64(*demand_tribute);
                w.into_vec()
            }
            Self::CommissionWonder {
                realm_id,
                kind,
                name,
                wonder_bit,
                anchor_pos,
            } => {
                let mut w = Writer::with_header(32 + name.len());
                w.u8(18);
                w.i64(*realm_id);
                w.u8(*kind as u8);
                w.str(name);
                w.u8(*wonder_bit & MAX_WONDER_BIT);
                write_pos(&mut w, *anchor_pos);
                w.into_vec()
            }
            Self::ContributeWonder {
                wonder_id,
                materials,
                marks,
            } => {
                let mut w = Writer::with_header(24);
                w.u8(19);
                w.i64(*wonder_id);
                w.u32(*materials);
                w.i64(*marks);
                w.into_vec()
            }
        }
    }

    /// Decodes a validated `EmpireC2S` payload.
    #[allow(clippy::too_many_lines)]
    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        match r.u8()? {
            1 => {
                let realm_id = if r.bool()? { Some(r.i64()?) } else { None };
                Ok(Self::RequestOverview { realm_id })
            }
            2 => Ok(Self::FoundRealm {
                name: r.str()?,
                path: CharterPath::from_u8(r.u8()?)?,
                capital_pos: read_pos(&mut r)?,
            }),
            3 => Ok(Self::AdvanceEra { realm_id: r.i64()? }),
            4 => Ok(Self::ElevateCityTier { realm_id: r.i64()? }),
            5 => Ok(Self::TreasuryTransfer {
                realm_id: r.i64()?,
                deposit: r.bool()?,
                amount: r.i64()?,
            }),
            6 => Ok(Self::SetTaxRate {
                realm_id: r.i64()?,
                tax_rate_bps: r.u16()?,
            }),
            7 => Ok(Self::ToggleEdict {
                realm_id: r.i64()?,
                edict: CivicEdict::from_u8(r.u8()?)?,
            }),
            8 => Ok(Self::AnnexVassal {
                realm_id: r.i64()?,
                settlement_name: r.str()?,
                fealty: FealtyTier::from_u8(r.u8()?)?,
                pos: read_pos(&mut r)?,
            }),
            9 => Ok(Self::UpdateVassalFealty {
                vassal_id: r.i64()?,
                fealty: FealtyTier::from_u8(r.u8()?)?,
            }),
            10 => Ok(Self::FoundOrUpdateDynasty {
                realm_id: r.i64()?,
                house_name: r.str()?,
                motto: r.str()?,
                monarch_name: r.str()?,
                heir_name: r.opt_str()?,
            }),
            11 => Ok(Self::TriggerSuccession {
                realm_id: r.i64()?,
                new_heir_name: r.opt_str()?,
            }),
            12 => Ok(Self::AppointCouncil {
                realm_id: r.i64()?,
                office: CouncilOffice::from_u8(r.u8()?)?,
                holder_name: r.str()?,
            }),
            13 => Ok(Self::EnactCouncilDecree {
                realm_id: r.i64()?,
                office: CouncilOffice::from_u8(r.u8()?)?,
                decree: CouncilDecreeKind::from_u8(r.u8()?)?,
            }),
            14 => Ok(Self::DeclareWar {
                realm_id: r.i64()?,
                rival: RivalPower::from_u8(r.u8()?)?,
            }),
            15 => Ok(Self::RaiseRegiment {
                realm_id: r.i64()?,
                kind: RegimentKind::from_u8(r.u8()?)?,
            }),
            16 => Ok(Self::LaunchBattleOrSiege {
                war_id: r.i64()?,
                grand_siege: r.bool()?,
            }),
            17 => Ok(Self::OfferPeace {
                war_id: r.i64()?,
                demand_tribute: r.i64()?,
            }),
            18 => {
                let realm_id = r.i64()?;
                let kind = WonderKind::from_u8(r.u8()?)?;
                let name = r.str()?;
                let wonder_bit = r.u8()?;
                if wonder_bit > MAX_WONDER_BIT {
                    return Err(WireError::LimitExceeded("wonder_bit"));
                }
                let anchor_pos = read_pos(&mut r)?;
                Ok(Self::CommissionWonder {
                    realm_id,
                    kind,
                    name,
                    wonder_bit,
                    anchor_pos,
                })
            }
            19 => Ok(Self::ContributeWonder {
                wonder_id: r.i64()?,
                materials: r.u32()?,
                marks: r.i64()?,
            }),
            t => Err(WireError::InvalidTag(t)),
        }
    }
}

// ── Server -> Client (`guildmark:empire`) ────────────────────────────────────────────────────────

/// Server -> Client authoritative Living Empire updates on `guildmark:empire`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EmpireS2C {
    /// Complete Realm overview snapshot for UI panels and initial sync.
    OverviewSnapshot {
        /// Global highest world Era (`1..=5`) synced with `continental_lod` v3.
        world_era: u8,
        /// Global completed World-Wonder bitmask synced with `continental_lod` v3.
        built_wonders_mask: u64,
        /// Active realm summary (if founded).
        realm: Option<RealmSummary>,
        /// Sworn vassals under this realm.
        vassals: Vec<VassalSummary>,
        /// Ruling dynasty & heir record.
        dynasty: Option<DynastySummary>,
        /// Appointed Royal Council seats & decrees.
        council: Vec<CouncilMemberSummary>,
        /// Territorial wars & active fronts.
        wars: Vec<WarFrontSummary>,
        /// World-Wonders commissioned or completed across the realm.
        wonders: Vec<WorldWonderSummary>,
    },
    /// Concise verdict toast for any client Empire action.
    ActionFeedback {
        /// Whether the action succeeded.
        ok: bool,
        /// Short toast heading.
        title: String,
        /// Detailed explanation message.
        message: String,
        /// Optional verified `sounds.json` sound event cue.
        sfx_cue: Option<String>,
    },
    /// Live synchronization event broadcast whenever `world_era` or `built_wonders_mask`
    /// changes so `PunyPumpkin` pushes updated `continental_lod` v3 and `PunyHorizon`
    /// immediately renders newly completed Era V monuments on the 256-chunk horizon.
    EraAndWondersUpdated {
        /// Updated global world Era (`1..=5`).
        world_era: u8,
        /// Updated 64-bit completed World-Wonder horizon mask.
        built_wonders_mask: u64,
        /// Human-readable cause (e.g. `"Realm ascended to Era V"` or `"Wonder completed"`).
        reason: String,
    },
    /// Live update for a Territorial War front or Grand Siege swing.
    WarFrontUpdated {
        /// Updated war front state.
        front: WarFrontSummary,
        /// Banner headline for the Active War Front HUD strip.
        banner_headline: String,
        /// Optional verified `sounds.json` sound cue.
        sfx_cue: Option<String>,
    },
    /// Live update for World-Wonder construction progress, stage advance, or completion.
    WonderProgressUpdated {
        /// Updated World-Wonder summary.
        wonder: WorldWonderSummary,
        /// `true` if the contribution crossed into a new [`WonderStage`].
        stage_advanced: bool,
        /// `true` if the monument finished on this event.
        completed_now: bool,
        /// Current global `world_era` (`1..=5`).
        world_era: u8,
        /// Current global `built_wonders_mask` (with `wonder.wonder_bit` set when completed).
        built_wonders_mask: u64,
        /// Optional verified `sounds.json` sound cue.
        sfx_cue: Option<String>,
    },
    /// Live update for Dynastic succession or Royal Council decree changes.
    DynastyAndCouncilUpdated {
        /// Current ruling dynasty, if established.
        dynasty: Option<DynastySummary>,
        /// Current Royal Council roster.
        council: Vec<CouncilMemberSummary>,
        /// Proclamation headline for toast/banner display.
        headline: String,
        /// Optional verified `sounds.json` sound cue.
        sfx_cue: Option<String>,
    },
    /// Live update for the Vassal & Treasury ledger (annexations, fealty changes, daily ticks).
    VassalLedgerUpdated {
        /// Owning `realm_id`.
        realm_id: i64,
        /// Updated treasury Guild Marks balance.
        treasury: i64,
        /// Updated daily net income.
        daily_income: i64,
        /// Current vassal settlement list.
        vassals: Vec<VassalSummary>,
        /// Optional verified `sounds.json` sound cue.
        sfx_cue: Option<String>,
    },
}

impl EmpireS2C {
    /// Encodes this server update with the canonical `"GM"` + `PROTOCOL_VERSION` envelope.
    #[allow(clippy::too_many_lines)]
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::OverviewSnapshot {
                world_era,
                built_wonders_mask,
                realm,
                vassals,
                dynasty,
                council,
                wars,
                wonders,
            } => {
                let v_len = vassals.len().min(MAX_VASSALS_WIRE);
                let c_len = council.len().min(MAX_COUNCIL_WIRE);
                let w_len = wars.len().min(MAX_WARS_WIRE);
                let ww_len = wonders.len().min(MAX_WONDERS_WIRE);
                let mut w = Writer::with_header(
                    128 + v_len * 48 + c_len * 36 + w_len * 44 + ww_len * 56,
                );
                w.u8(1);
                w.u8(*world_era);
                w.u64(*built_wonders_mask);
                match realm {
                    Some(rm) => {
                        w.bool(true);
                        write_realm(&mut w, rm);
                    }
                    None => w.bool(false),
                }
                w.u16(v_len as u16);
                for v in &vassals[..v_len] {
                    write_vassal(&mut w, v);
                }
                match dynasty {
                    Some(d) => {
                        w.bool(true);
                        write_dynasty(&mut w, d);
                    }
                    None => w.bool(false),
                }
                w.u16(c_len as u16);
                for c in &council[..c_len] {
                    write_council_member(&mut w, c);
                }
                w.u16(w_len as u16);
                for f in &wars[..w_len] {
                    write_war_front(&mut w, f);
                }
                w.u16(ww_len as u16);
                for ww in &wonders[..ww_len] {
                    write_wonder(&mut w, ww);
                }
                w.into_vec()
            }
            Self::ActionFeedback {
                ok,
                title,
                message,
                sfx_cue,
            } => {
                let mut w = Writer::with_header(16 + title.len() + message.len());
                w.u8(2);
                w.bool(*ok);
                w.str(title);
                w.str(message);
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
            Self::EraAndWondersUpdated {
                world_era,
                built_wonders_mask,
                reason,
            } => {
                let mut w = Writer::with_header(16 + reason.len());
                w.u8(3);
                w.u8(*world_era);
                w.u64(*built_wonders_mask);
                w.str(reason);
                w.into_vec()
            }
            Self::WarFrontUpdated {
                front,
                banner_headline,
                sfx_cue,
            } => {
                let mut w = Writer::with_header(64 + banner_headline.len());
                w.u8(4);
                write_war_front(&mut w, front);
                w.str(banner_headline);
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
            Self::WonderProgressUpdated {
                wonder,
                stage_advanced,
                completed_now,
                world_era,
                built_wonders_mask,
                sfx_cue,
            } => {
                let mut w = Writer::with_header(96 + wonder.name.len());
                w.u8(5);
                write_wonder(&mut w, wonder);
                w.bool(*stage_advanced);
                w.bool(*completed_now);
                w.u8(*world_era);
                w.u64(*built_wonders_mask);
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
            Self::DynastyAndCouncilUpdated {
                dynasty,
                council,
                headline,
                sfx_cue,
            } => {
                let c_len = council.len().min(MAX_COUNCIL_WIRE);
                let mut w = Writer::with_header(64 + c_len * 36 + headline.len());
                w.u8(6);
                match dynasty {
                    Some(d) => {
                        w.bool(true);
                        write_dynasty(&mut w, d);
                    }
                    None => w.bool(false),
                }
                w.u16(c_len as u16);
                for c in &council[..c_len] {
                    write_council_member(&mut w, c);
                }
                w.str(headline);
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
            Self::VassalLedgerUpdated {
                realm_id,
                treasury,
                daily_income,
                vassals,
                sfx_cue,
            } => {
                let v_len = vassals.len().min(MAX_VASSALS_WIRE);
                let mut w = Writer::with_header(32 + v_len * 48);
                w.u8(7);
                w.i64(*realm_id);
                w.i64(*treasury);
                w.i64(*daily_income);
                w.u16(v_len as u16);
                for v in &vassals[..v_len] {
                    write_vassal(&mut w, v);
                }
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
        }
    }

    /// Decodes a validated `EmpireS2C` payload.
    #[allow(clippy::too_many_lines)]
    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        match r.u8()? {
            1 => {
                let world_era = r.u8()?;
                let _ = EmpireEra::from_u8(world_era)?;
                let built_wonders_mask = r.u64()?;
                let realm = if r.bool()? {
                    Some(read_realm(&mut r)?)
                } else {
                    None
                };
                let v_len = r.u16()? as usize;
                if v_len > MAX_VASSALS_WIRE {
                    return Err(WireError::LimitExceeded("empire_vassals"));
                }
                let mut vassals = Vec::with_capacity(v_len);
                for _ in 0..v_len {
                    vassals.push(read_vassal(&mut r)?);
                }
                let dynasty = if r.bool()? {
                    Some(read_dynasty(&mut r)?)
                } else {
                    None
                };
                let c_len = r.u16()? as usize;
                if c_len > MAX_COUNCIL_WIRE {
                    return Err(WireError::LimitExceeded("empire_council"));
                }
                let mut council = Vec::with_capacity(c_len);
                for _ in 0..c_len {
                    council.push(read_council_member(&mut r)?);
                }
                let w_len = r.u16()? as usize;
                if w_len > MAX_WARS_WIRE {
                    return Err(WireError::LimitExceeded("empire_wars"));
                }
                let mut wars = Vec::with_capacity(w_len);
                for _ in 0..w_len {
                    wars.push(read_war_front(&mut r)?);
                }
                let ww_len = r.u16()? as usize;
                if ww_len > MAX_WONDERS_WIRE {
                    return Err(WireError::LimitExceeded("empire_wonders"));
                }
                let mut wonders = Vec::with_capacity(ww_len);
                for _ in 0..ww_len {
                    wonders.push(read_wonder(&mut r)?);
                }
                Ok(Self::OverviewSnapshot {
                    world_era,
                    built_wonders_mask,
                    realm,
                    vassals,
                    dynasty,
                    council,
                    wars,
                    wonders,
                })
            }
            2 => Ok(Self::ActionFeedback {
                ok: r.bool()?,
                title: r.str()?,
                message: r.str()?,
                sfx_cue: r.opt_str()?,
            }),
            3 => {
                let world_era = r.u8()?;
                let _ = EmpireEra::from_u8(world_era)?;
                Ok(Self::EraAndWondersUpdated {
                    world_era,
                    built_wonders_mask: r.u64()?,
                    reason: r.str()?,
                })
            }
            4 => Ok(Self::WarFrontUpdated {
                front: read_war_front(&mut r)?,
                banner_headline: r.str()?,
                sfx_cue: r.opt_str()?,
            }),
            5 => {
                let wonder = read_wonder(&mut r)?;
                let stage_advanced = r.bool()?;
                let completed_now = r.bool()?;
                let world_era = r.u8()?;
                let _ = EmpireEra::from_u8(world_era)?;
                let built_wonders_mask = r.u64()?;
                let sfx_cue = r.opt_str()?;
                Ok(Self::WonderProgressUpdated {
                    wonder,
                    stage_advanced,
                    completed_now,
                    world_era,
                    built_wonders_mask,
                    sfx_cue,
                })
            }
            6 => {
                let dynasty = if r.bool()? {
                    Some(read_dynasty(&mut r)?)
                } else {
                    None
                };
                let c_len = r.u16()? as usize;
                if c_len > MAX_COUNCIL_WIRE {
                    return Err(WireError::LimitExceeded("empire_council"));
                }
                let mut council = Vec::with_capacity(c_len);
                for _ in 0..c_len {
                    council.push(read_council_member(&mut r)?);
                }
                let headline = r.str()?;
                let sfx_cue = r.opt_str()?;
                Ok(Self::DynastyAndCouncilUpdated {
                    dynasty,
                    council,
                    headline,
                    sfx_cue,
                })
            }
            7 => {
                let realm_id = r.i64()?;
                let treasury = r.i64()?;
                let daily_income = r.i64()?;
                let v_len = r.u16()? as usize;
                if v_len > MAX_VASSALS_WIRE {
                    return Err(WireError::LimitExceeded("empire_vassals"));
                }
                let mut vassals = Vec::with_capacity(v_len);
                for _ in 0..v_len {
                    vassals.push(read_vassal(&mut r)?);
                }
                let sfx_cue = r.opt_str()?;
                Ok(Self::VassalLedgerUpdated {
                    realm_id,
                    treasury,
                    daily_income,
                    vassals,
                    sfx_cue,
                })
            }
            t => Err(WireError::InvalidTag(t)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn era_and_wonder_stage_progression_helpers() {
        assert_eq!(EmpireEra::Charter.as_u8(), 1);
        assert_eq!(EmpireEra::SovereignEmpire.as_u8(), 5);
        assert_eq!(EmpireEra::parse_id("foundry"), Some(EmpireEra::Barony));
        assert_eq!(
            EmpireEra::parse_id("transcendent"),
            Some(EmpireEra::SovereignEmpire)
        );
        assert_eq!(EmpireEra::SovereignEmpire.next(), None);

        assert_eq!(wonder_bit_mask(0), 1u64);
        assert_eq!(wonder_bit_mask(63), 1u64 << 63);
        assert_eq!(
            WonderStage::from_progress(0, 1000, false),
            WonderStage::Foundation
        );
        assert_eq!(
            WonderStage::from_progress(250, 1000, false),
            WonderStage::Masonry
        );
        assert_eq!(
            WonderStage::from_progress(500, 1000, false),
            WonderStage::Framing
        );
        assert_eq!(
            WonderStage::from_progress(750, 1000, false),
            WonderStage::Spire
        );
        assert_eq!(
            WonderStage::from_progress(1000, 1000, false),
            WonderStage::Completed
        );
    }

    #[test]
    fn c2s_all_variants_round_trip() {
        let msgs = [
            EmpireC2S::RequestOverview { realm_id: Some(1) },
            EmpireC2S::RequestOverview { realm_id: None },
            EmpireC2S::FoundRealm {
                name: "Dawnreach".to_owned(),
                path: CharterPath::Agrarian,
                capital_pos: [120, 84, -64],
            },
            EmpireC2S::AdvanceEra { realm_id: 1 },
            EmpireC2S::ElevateCityTier { realm_id: 1 },
            EmpireC2S::TreasuryTransfer {
                realm_id: 1,
                deposit: true,
                amount: 500,
            },
            EmpireC2S::SetTaxRate {
                realm_id: 1,
                tax_rate_bps: 1250,
            },
            EmpireC2S::ToggleEdict {
                realm_id: 1,
                edict: CivicEdict::OpenMarkets,
            },
            EmpireC2S::AnnexVassal {
                realm_id: 1,
                settlement_name: "Oakhaven".to_owned(),
                fealty: FealtyTier::March,
                pos: [400, 72, 220],
            },
            EmpireC2S::UpdateVassalFealty {
                vassal_id: 2,
                fealty: FealtyTier::CrownProvince,
            },
            EmpireC2S::FoundOrUpdateDynasty {
                realm_id: 1,
                house_name: "House Vaelen".to_owned(),
                motto: "Iron and Dawn".to_owned(),
                monarch_name: "Aldric I".to_owned(),
                heir_name: Some("Seraphina".to_owned()),
            },
            EmpireC2S::TriggerSuccession {
                realm_id: 1,
                new_heir_name: Some("Caelum".to_owned()),
            },
            EmpireC2S::AppointCouncil {
                realm_id: 1,
                office: CouncilOffice::ChiefEngineer,
                holder_name: "Master Torin".to_owned(),
            },
            EmpireC2S::EnactCouncilDecree {
                realm_id: 1,
                office: CouncilOffice::ChiefEngineer,
                decree: CouncilDecreeKind::GrandMasonry,
            },
            EmpireC2S::DeclareWar {
                realm_id: 1,
                rival: RivalPower::IronHounds,
            },
            EmpireC2S::RaiseRegiment {
                realm_id: 1,
                kind: RegimentKind::ArcanoArtillery,
            },
            EmpireC2S::LaunchBattleOrSiege {
                war_id: 3,
                grand_siege: true,
            },
            EmpireC2S::OfferPeace {
                war_id: 3,
                demand_tribute: 250,
            },
            EmpireC2S::CommissionWonder {
                realm_id: 1,
                kind: WonderKind::CelestialHarvester,
                name: "Sunspire of Dawnreach".to_owned(),
                wonder_bit: 0,
                anchor_pos: [320, 118, -140],
            },
            EmpireC2S::ContributeWonder {
                wonder_id: 1,
                materials: 450,
                marks: 100,
            },
        ];

        for msg in msgs {
            let encoded = msg.encode();
            assert_eq!(EmpireC2S::decode(&encoded), Ok(msg));
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn s2c_all_variants_round_trip() {
        let realm = RealmSummary {
            realm_id: 1,
            name: "Dawnreach".to_owned(),
            founder_uuid: "u-host".to_owned(),
            founder_name: "Aldric".to_owned(),
            charter_path: CharterPath::Commercial,
            era: EmpireEra::SovereignEmpire,
            tier: CityTier::GrandCity,
            capital_pos: [0, 82, 0],
            treasury: 4200,
            tax_rate_bps: 1100,
            daily_income: 315,
            morale: 84,
            prosperity: 92,
            population: 148,
            active_edicts: vec![CivicEdict::OpenMarkets, CivicEdict::WonderCorvee],
            founded_day: 3,
        };
        let vassal = VassalSummary {
            vassal_id: 1,
            realm_id: 1,
            settlement_name: "Millford".to_owned(),
            fealty: FealtyTier::Vassal,
            loyalty: 88,
            tribute_marks: 42,
            garrison_power: 24,
            pos: [240, 74, 180],
            sworn_day: 6,
        };
        let dynasty = DynastySummary {
            dynasty_id: 1,
            realm_id: 1,
            house_name: "House Dawn".to_owned(),
            motto: "First Light Holds".to_owned(),
            monarch_name: "Aldric II".to_owned(),
            monarch_age: 34,
            generation: 2,
            legitimacy: 94,
            heir_name: Some("Lyra".to_owned()),
            heir_age: 11,
            founded_day: 4,
        };
        let council = CouncilMemberSummary {
            member_id: 1,
            realm_id: 1,
            office: CouncilOffice::Marshal,
            holder_name: "Rowan".to_owned(),
            skill_level: 7,
            active_decree: Some(CouncilDecreeKind::MartialMuster),
            decree_expires_day: 25,
        };
        let war = WarFrontSummary {
            war_id: 1,
            realm_id: 1,
            rival: RivalPower::AshenCrows,
            stance: DiplomaticStance::AtWar,
            status: WarStatus::SiegeInProgress,
            war_score: 62,
            our_army_power: 164,
            enemy_army_power: 98,
            supply_rating: 122,
            siege_progress: 65,
            pending_repairs: 14,
            started_day: 12,
        };
        let wonder = WorldWonderSummary {
            wonder_id: 1,
            realm_id: 1,
            kind: WonderKind::FloatingCitadel,
            name: "Aegis Sky-Citadel".to_owned(),
            wonder_bit: 1,
            stage: WonderStage::Completed,
            anchor_pos: [512, 140, -300],
            resources_contributed: 1200,
            resources_required: 1200,
            grid_mw: 140,
            daily_dividend: 60,
            completed: true,
            started_day: 18,
            completed_day: Some(24),
        };

        let msgs = [
            EmpireS2C::OverviewSnapshot {
                world_era: 5,
                built_wonders_mask: wonder_bit_mask(1),
                realm: Some(realm),
                vassals: vec![vassal.clone()],
                dynasty: Some(dynasty.clone()),
                council: vec![council.clone()],
                wars: vec![war.clone()],
                wonders: vec![wonder.clone()],
            },
            EmpireS2C::ActionFeedback {
                ok: true,
                title: "Charter Sealed".to_owned(),
                message: "Dawnreach stands sovereign.".to_owned(),
                sfx_cue: Some(SFX_CHARTER_FOUNDED.to_owned()),
            },
            EmpireS2C::EraAndWondersUpdated {
                world_era: 5,
                built_wonders_mask: wonder_bit_mask(0) | wonder_bit_mask(1),
                reason: "Aegis Sky-Citadel completed".to_owned(),
            },
            EmpireS2C::WarFrontUpdated {
                front: war,
                banner_headline: "Siege of Ashen Bastion: 65%".to_owned(),
                sfx_cue: Some(SFX_WAR_DECLARED.to_owned()),
            },
            EmpireS2C::WonderProgressUpdated {
                wonder,
                stage_advanced: true,
                completed_now: true,
                world_era: 5,
                built_wonders_mask: wonder_bit_mask(1),
                sfx_cue: Some(SFX_WONDER_COMPLETED.to_owned()),
            },
            EmpireS2C::DynastyAndCouncilUpdated {
                dynasty: Some(dynasty),
                council: vec![council],
                headline: "Long live Aldric II".to_owned(),
                sfx_cue: Some(SFX_DYNASTY_SUCCESSION.to_owned()),
            },
            EmpireS2C::VassalLedgerUpdated {
                realm_id: 1,
                treasury: 4200,
                daily_income: 315,
                vassals: vec![vassal],
                sfx_cue: Some(SFX_VASSAL_FEALTY.to_owned()),
            },
        ];

        for msg in msgs {
            let encoded = msg.encode();
            assert_eq!(EmpireS2C::decode(&encoded), Ok(msg));
        }
    }

    #[test]
    fn decode_rejects_corrupted_or_out_of_range_payloads() {
        assert_eq!(EmpireC2S::decode(&[]), Err(WireError::Truncated));
        assert_eq!(EmpireS2C::decode(&[0, 0, 1, 0, 0, 0]), Err(WireError::InvalidMagic(0)));

        // Invalid era value (6) in EraAndWondersUpdated must fail decoding.
        let mut bad_era = EmpireS2C::EraAndWondersUpdated {
            world_era: 5,
            built_wonders_mask: 0,
            reason: "bad".to_owned(),
        }
        .encode();
        bad_era[7] = 6;
        assert_eq!(EmpireS2C::decode(&bad_era), Err(WireError::InvalidTag(6)));
    }
}
