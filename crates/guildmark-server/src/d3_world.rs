//! Authoritative Slice D3 Off-Screen Living World simulator, village materialization,
//! voiced Townsfolk Co-Op dialogue with party voting, atomic local markets, road-coach
//! fast-travel, caravans, mills/industry, homesteads, seasonal festivals, and village sieges.
//!
//! # Performance Architecture
//! All per-village, per-market-good, caravan, and homestead simulation fields are stored in flat,
//! contiguous Structure-of-Arrays (`SoA`) buffers so [`LivingWorldEngine::tick_offscreen`]
//! executes with **zero heap allocations** and completes well below `< 0.05 ms/tick` across
//! `300+` villages using staggered 20-bucket simulation (`1` full world pass per second at 20 Hz).

use std::collections::{BTreeMap, HashMap};
use std::time::{SystemTime, UNIX_EPOCH};

use guildmark_protocol::d3_world::{
    ActiveFestivalSummary, ActiveSiegeSummary, COACH_BLOCKS_PER_MARK, COACH_FOLLOW_TICKS,
    COACH_MIN_FARE, CaravanPhase, CoachStopSummary, DialogueChoice, DialogueFamiliarity,
    DialogueLine, DialogueS2C, DialogueVoteEntry, FESTIVAL_PAY_BONUS_PCT, FestivalKind,
    HOMESTEAD_CHARTER_MARKS, HomesteadSummary, HomesteadTier, MarketGoodQuote,
    MillIndustrySummary, MillWorkState, SIEGE_VILLAGERS_LOST_LIMIT, SettlementS2C, SiegePhase,
    TRADE_GOOD_COUNT, TownRole, TradeGood, VillageLiveState, VillageSize, VillageSummary,
    VillageTownspersonSummary, VoiceTimbre,
};
use guildmark_world::VillageSite;
use rusqlite::{Connection, params};

/// Canonical migration name for Slice D3 Living World tables in `chronicle.sqlite`.
pub const MIGRATION_V0004_NAME: &str = "V0004__slice_d3";

/// Idempotent forward-only `SQLite` DDL for Slice D3 Living World persistence (`V0004`).
pub const MIGRATION_V0004_SQL: &str = r"
CREATE TABLE IF NOT EXISTS villages (
    village_id             INTEGER PRIMARY KEY,
    name                   TEXT NOT NULL,
    x                      INTEGER NOT NULL,
    y                      INTEGER NOT NULL,
    z                      INTEGER NOT NULL,
    radius                 INTEGER NOT NULL DEFAULT 32,
    size_tier              INTEGER NOT NULL DEFAULT 1,
    live_state             INTEGER NOT NULL DEFAULT 1,
    advance_index          INTEGER NOT NULL DEFAULT 2,
    prosperity             REAL NOT NULL DEFAULT 50.0,
    population             INTEGER NOT NULL DEFAULT 16,
    morale                 REAL NOT NULL DEFAULT 70.0,
    standing               INTEGER NOT NULL DEFAULT 0,
    mill_count             INTEGER NOT NULL DEFAULT 1,
    foundry_count          INTEGER NOT NULL DEFAULT 0,
    mill_state             INTEGER NOT NULL DEFAULT 1,
    mill_broken_until_hour INTEGER NOT NULL DEFAULT 0,
    market_day_offset      INTEGER NOT NULL DEFAULT 0,
    last_sim_hour          INTEGER NOT NULL DEFAULT 0,
    updated_at             INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS townsfolk (
    npc_id       INTEGER PRIMARY KEY,
    village_id   INTEGER NOT NULL,
    entity_id    INTEGER NOT NULL,
    name         TEXT NOT NULL,
    role         INTEGER NOT NULL,
    timbre       INTEGER NOT NULL,
    look_variant INTEGER NOT NULL DEFAULT 0,
    home_id      INTEGER NOT NULL DEFAULT -1,
    familiarity  INTEGER NOT NULL DEFAULT 0,
    voice_key    TEXT NOT NULL,
    alive        INTEGER NOT NULL DEFAULT 1,
    updated_at   INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_townsfolk_village ON townsfolk (village_id);

CREATE TABLE IF NOT EXISTS village_markets (
    village_id       INTEGER NOT NULL,
    good_id          TEXT NOT NULL,
    stock            REAL NOT NULL,
    held             REAL NOT NULL,
    keep_target      REAL NOT NULL,
    carry_cost       REAL NOT NULL DEFAULT 0.15,
    brought_share    REAL NOT NULL DEFAULT 0.10,
    last_close_ratio REAL NOT NULL DEFAULT 1.0,
    updated_at       INTEGER NOT NULL,
    PRIMARY KEY (village_id, good_id)
);

CREATE TABLE IF NOT EXISTS caravans (
    caravan_id        INTEGER PRIMARY KEY,
    origin_village_id INTEGER NOT NULL,
    dest_village_id   INTEGER NOT NULL,
    road_id           INTEGER NOT NULL,
    phase             INTEGER NOT NULL DEFAULT 2,
    progress          REAL NOT NULL DEFAULT 0.0,
    speed_per_tick    REAL NOT NULL DEFAULT 0.0025,
    good_idx          INTEGER NOT NULL DEFAULT 0,
    cargo_units       INTEGER NOT NULL DEFAULT 32,
    guards            INTEGER NOT NULL DEFAULT 2,
    waylaid           INTEGER NOT NULL DEFAULT 0,
    updated_at        INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_caravans_route ON caravans (origin_village_id, dest_village_id);

CREATE TABLE IF NOT EXISTS road_routes (
    road_id         INTEGER PRIMARY KEY,
    from_village_id INTEGER NOT NULL,
    to_village_id   INTEGER NOT NULL,
    from_x          INTEGER NOT NULL,
    from_y          INTEGER NOT NULL,
    from_z          INTEGER NOT NULL,
    to_x            INTEGER NOT NULL,
    to_y            INTEGER NOT NULL,
    to_z            INTEGER NOT NULL,
    distance_blocks INTEGER NOT NULL,
    finished        INTEGER NOT NULL DEFAULT 1,
    peril           REAL NOT NULL DEFAULT 0.05,
    updated_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_road_routes_ends ON road_routes (from_village_id, to_village_id);

CREATE TABLE IF NOT EXISTS homesteads (
    homestead_id        INTEGER PRIMARY KEY,
    owner_uuid          TEXT NOT NULL,
    village_id          INTEGER,
    x                   INTEGER NOT NULL,
    y                   INTEGER NOT NULL,
    z                   INTEGER NOT NULL,
    facing              INTEGER NOT NULL DEFAULT 0,
    tier                INTEGER NOT NULL DEFAULT 0,
    target_tier         INTEGER NOT NULL DEFAULT 0,
    build_work          REAL NOT NULL DEFAULT 0.0,
    build_work_required REAL NOT NULL DEFAULT 0.0,
    supply_units        INTEGER NOT NULL DEFAULT 0,
    upkeep_marks_per_day INTEGER NOT NULL DEFAULT 0,
    upkeep_due_marks    INTEGER NOT NULL DEFAULT 0,
    last_upkeep_day     INTEGER NOT NULL DEFAULT 0,
    updated_at          INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_homesteads_owner ON homesteads (owner_uuid);

CREATE TABLE IF NOT EXISTS village_festivals (
    village_id         INTEGER PRIMARY KEY,
    festival_kind      INTEGER NOT NULL,
    is_market_day      INTEGER NOT NULL DEFAULT 0,
    start_day          INTEGER NOT NULL,
    end_day            INTEGER NOT NULL,
    contract_bonus_pct INTEGER NOT NULL DEFAULT 25,
    active             INTEGER NOT NULL DEFAULT 0,
    updated_at         INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS village_sieges (
    siege_id           INTEGER PRIMARY KEY,
    village_id         INTEGER NOT NULL,
    phase              INTEGER NOT NULL DEFAULT 0,
    wave               INTEGER NOT NULL DEFAULT 0,
    total_waves        INTEGER NOT NULL DEFAULT 2,
    hostiles_remaining INTEGER NOT NULL DEFAULT 0,
    villagers_lost     INTEGER NOT NULL DEFAULT 0,
    threat_level       REAL NOT NULL DEFAULT 1.0,
    ends_at_tick       INTEGER NOT NULL DEFAULT 0,
    last_siege_day     INTEGER NOT NULL DEFAULT -1,
    updated_at         INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_village_sieges_village ON village_sieges (village_id);
";

// ── Oracle Constants & Zero-Alloc Precomputed Economy LUTs ───────────────────────────────────────

/// Number of staggered simulation buckets (1 full cycle over all villages every 20 ticks = 1 s).
pub const STAGGER_BUCKETS: usize = 20;

/// Oracle market price curve bounds (`Market.kt`: `LOW`, `HIGH`, `HIGHEST`).
pub const MARKET_PRICE_LOW: f32 = 0.45;
pub const MARKET_PRICE_HIGH: f32 = 3.0;
pub const MARKET_PRICE_HIGHEST: f32 = 4.0;
pub const MARKET_SETTLE_RATE: f32 = 0.15;
pub const MARKET_DEFAULT_FREIGHT: f32 = 0.15;

/// Co-Op dialogue party vote window in 20 Hz ticks (10 seconds).
pub const DIALOGUE_VOTE_WINDOW_TICKS: u16 = 200;

/// Maximum horizontal distance from departure origin to accept a party follow-coach offer (`Coaches.kt`).
pub const COACH_FOLLOW_RANGE: f64 = 24.0;

/// Daylight ticks per in-game workday for homestead construction (`HomesteadTiers.WORKDAY`).
pub const HOMESTEAD_WORKDAY_TICKS: f32 = 12_000.0;

/// Precomputed per-step spoilage retention factor for each of the 26 `TradeGood`s.
/// Computed for a 1-second simulation step (`1 / 1200` of a 20-minute Minecraft day).
const GOOD_SPOIL_RETAIN: [f32; TRADE_GOOD_COUNT] = [
    0.999_997, // Wheat (200d)
    0.999_990, // Flour (60d)
    0.999_884, // Bread (5d)
    0.999_971, // Carrot (20d)
    0.999_976, // Potato (24d)
    0.999_971, // Beetroot (20d)
    0.999_959, // Apple (14d)
    0.999_711, // Cod (2d)
    0.999_711, // Salmon (2d)
    0.999_807, // Beef (3d)
    0.999_807, // Pork (3d)
    0.999_807, // Mutton (3d)
    0.999_769, // Chicken (2.5d)
    1.0,       // Honey
    1.0,       // Wool
    1.0,       // String
    1.0,       // Leather
    1.0,       // Arrow
    1.0,       // Feather
    1.0,       // Flint
    1.0,       // Candle
    1.0,       // Bottle
    1.0,       // Iron
    1.0,       // Coal
    1.0,       // Tools
    0.999_904, // Ale (6d)
];

/// Baseline per-resident daily consumption share per good (`Goods.kt`).
const GOOD_CONSUME_PER_POP_STEP: [f32; TRADE_GOOD_COUNT] = [
    0.0004, // Wheat (used by mill separately)
    0.0002, // Flour (used by bakery separately)
    0.0028, // Bread
    0.0011, // Carrot
    0.0014, // Potato
    0.0005, // Beetroot
    0.0007, // Apple
    0.0006, // Cod
    0.0004, // Salmon
    0.0006, // Beef
    0.0005, // Pork
    0.0005, // Mutton
    0.0006, // Chicken
    0.0002, // Honey
    0.0003, // Wool
    0.0003, // String
    0.0002, // Leather
    0.0004, // Arrow
    0.0002, // Feather
    0.0002, // Flint
    0.0003, // Candle
    0.0002, // Bottle
    0.0002, // Iron
    0.0004, // Coal
    0.0002, // Tools
    0.0009, // Ale
];

/// Baseline per-resident rural production per simulation step (before mill/foundry bonuses).
const GOOD_PRODUCE_PER_POP_STEP: [f32; TRADE_GOOD_COUNT] = [
    0.0052, // Wheat
    0.0,    // Flour (milled from wheat)
    0.0005, // Bread (baked from flour)
    0.0013, // Carrot
    0.0017, // Potato
    0.0006, // Beetroot
    0.0008, // Apple
    0.0007, // Cod
    0.0005, // Salmon
    0.0007, // Beef
    0.0006, // Pork
    0.0006, // Mutton
    0.0007, // Chicken
    0.0003, // Honey
    0.0005, // Wool
    0.0004, // String
    0.0003, // Leather
    0.0005, // Arrow
    0.0003, // Feather
    0.0003, // Flint
    0.0004, // Candle
    0.0003, // Bottle
    0.0005, // Iron
    0.0007, // Coal
    0.0,    // Tools (forged in smithy/foundry)
    0.0010, // Ale
];

const VILLAGE_FRONT: [&str; 39] = [
    "Ash", "Elm", "Oak", "Thorn", "Mill", "Brook", "Stone", "Wolf", "Raven", "Bright", "Harrow",
    "Fen", "Glen", "Kettle", "Marl", "Pike", "Rush", "Sedge", "Tall", "Wick", "Yarrow", "Bram",
    "Cinder", "Dun", "Lark", "Moss", "Rye", "Salt", "Whit", "Amber", "Barley", "Copper", "Dove",
    "Ember", "Frost", "Gold", "Heron", "Iron", "Juniper",
];

const VILLAGE_BACK: [&str; 22] = [
    "ford", "brook", "stead", "wick", "ton", "holm", "by", "field", "mere", "cross", "bridge",
    "well", "dale", "gate", "haven", "moor", "crest", "barrow", "combe", "hithe", "ley", "worth",
];

const MAN_START: [&str; 20] = [
    "Al", "Bren", "Cor", "Dun", "Ed", "Fen", "Gar", "Hal", "Jor", "Ker", "Lor", "Mar", "Ned",
    "Os", "Per", "Ral", "Sten", "Tam", "Wil", "Rod",
];
const MAN_END: [&str; 12] = [
    "dric", "win", "mer", "ric", "old", "bert", "ton", "wick", "an", "ard", "ley", "mund",
];
const WOMAN_START: [&str; 20] = [
    "Ada", "Bel", "Cel", "Del", "El", "Fen", "Gwen", "Hel", "Is", "Jes", "Lyn", "Mae", "Nell",
    "Ros", "Sel", "Tes", "Wyn", "Mir", "Ann", "Bet",
];
const WOMAN_END: [&str; 12] = [
    "a", "ine", "wyn", "ette", "ra", "ly", "eth", "ia", "ys", "anne", "elle", "y",
];
const FAMILY_START: [&str; 22] = [
    "Ash", "Bar", "Cold", "Dun", "Fair", "Green", "Hol", "Kettle", "Lark", "Mar", "Neth", "Oak",
    "Pel", "Red", "Stone", "Thorn", "Wain", "Yar", "Brook", "Mill", "Hay", "Sedge",
];
const FAMILY_END: [&str; 20] = [
    "ford", "row", "well", "more", "weather", "hill", "ins", "by", "fern", "brook", "wright",
    "low", "ley", "stead", "wood", "mere", "gate", "field", "worth", "combe",
];

/// Deterministic village name matching `VillageNames.kt`.
#[must_use]
pub fn village_name_for_pos(x: i32, z: i32) -> String {
    let hash = (i64::from(x).wrapping_mul(73_856_093)) ^ (i64::from(z).wrapping_mul(19_349_663));
    let fi = hash.rem_euclid(VILLAGE_FRONT.len() as i64) as usize;
    let mut bi = (hash / 41).rem_euclid(VILLAGE_BACK.len() as i64) as usize;
    let front = VILLAGE_FRONT[fi];
    if front
        .chars()
        .last()
        .is_some_and(|c| VILLAGE_BACK[bi].starts_with(c.to_ascii_lowercase()))
    {
        bi = (bi + 1) % VILLAGE_BACK.len();
    }
    format!("{front}{}", VILLAGE_BACK[bi])
}

/// Deterministic Townsfolk full name matching `Names.kt` (`TEMPERATE` tongue).
#[must_use]
pub fn townsperson_name(seed: u64, woman: bool) -> String {
    let h1 = splitmix64(seed);
    let h2 = splitmix64(h1);
    let given = if woman {
        format!(
            "{}{}",
            WOMAN_START[(h1 as usize) % WOMAN_START.len()],
            WOMAN_END[((h1 >> 16) as usize) % WOMAN_END.len()]
        )
    } else {
        format!(
            "{}{}",
            MAN_START[(h1 as usize) % MAN_START.len()],
            MAN_END[((h1 >> 16) as usize) % MAN_END.len()]
        )
    };
    let f_start = FAMILY_START[(h2 as usize) % FAMILY_START.len()];
    let mut f_end_idx = ((h2 >> 16) as usize) % FAMILY_END.len();
    if FAMILY_END[f_end_idx].eq_ignore_ascii_case(f_start) {
        f_end_idx = (f_end_idx + 1) % FAMILY_END.len();
    }
    format!("{given} {f_start}{}", FAMILY_END[f_end_idx])
}

#[inline]
const fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

// ── Verified Voice Key Table (every key verified in `assets/guildmark/sounds.json`) ──────────────

/// Returns `(voice_key, subtitle_text, duration_ticks)` for a greeting verified in `sounds.json`.
#[must_use]
pub const fn verified_greeting_voice(
    timbre: VoiceTimbre,
    familiarity: DialogueFamiliarity,
    day_time_ticks: u32,
) -> (&'static str, &'static str, u16) {
    if matches!(timbre, VoiceTimbre::Child) {
        return ("townsfolk.voice.child.talk.child.greet_0", "Hello! Hello!", 26);
    }
    match familiarity {
        DialogueFamiliarity::Wary => match timbre {
            VoiceTimbre::Woman => ("townsfolk.voice.woman.talk.greet.wary_0", "What is it now?", 28),
            VoiceTimbre::Old => ("townsfolk.voice.old.talk.greet.wary_0", "What is it now?", 28),
            VoiceTimbre::Man | VoiceTimbre::Child => {
                ("townsfolk.voice.man.talk.greet.wary_0", "What is it now?", 28)
            }
        },
        DialogueFamiliarity::Knows => match timbre {
            VoiceTimbre::Woman => ("townsfolk.voice.woman.talk.greet.friend_0", "There you are!", 25),
            VoiceTimbre::Old => ("townsfolk.voice.old.talk.greet.friend_0", "There you are!", 25),
            VoiceTimbre::Man | VoiceTimbre::Child => {
                ("townsfolk.voice.man.talk.greet.friend_0", "There you are!", 25)
            }
        },
        DialogueFamiliarity::Stranger | DialogueFamiliarity::HeardOf => {
            if day_time_ticks < 6_000 {
                match timbre {
                    VoiceTimbre::Woman => (
                        "townsfolk.voice.woman.talk.greet.morning_0",
                        "Good morning, and well met.",
                        39,
                    ),
                    VoiceTimbre::Old => (
                        "townsfolk.voice.old.talk.greet.morning_0",
                        "Good morning, and well met.",
                        39,
                    ),
                    VoiceTimbre::Man | VoiceTimbre::Child => (
                        "townsfolk.voice.man.talk.greet.morning_0",
                        "Good morning, and well met.",
                        39,
                    ),
                }
            } else if day_time_ticks < 12_000 {
                match timbre {
                    VoiceTimbre::Woman => (
                        "townsfolk.voice.woman.talk.greet.afternoon_0",
                        "Good afternoon to you.",
                        35,
                    ),
                    VoiceTimbre::Old => (
                        "townsfolk.voice.old.talk.greet.afternoon_0",
                        "Good afternoon to you.",
                        35,
                    ),
                    VoiceTimbre::Man | VoiceTimbre::Child => (
                        "townsfolk.voice.man.talk.greet.afternoon_0",
                        "Good afternoon to you.",
                        35,
                    ),
                }
            } else {
                match timbre {
                    VoiceTimbre::Woman => (
                        "townsfolk.voice.woman.talk.greet.evening_0",
                        "Good evening to you.",
                        32,
                    ),
                    VoiceTimbre::Old => (
                        "townsfolk.voice.old.talk.greet.evening_0",
                        "Good evening to you.",
                        32,
                    ),
                    VoiceTimbre::Man | VoiceTimbre::Child => (
                        "townsfolk.voice.man.talk.greet.evening_0",
                        "Good evening to you.",
                        32,
                    ),
                }
            }
        }
    }
}

/// Returns `(voice_key, subtitle_text, duration_ticks)` for a role-specific work reply verified in `sounds.json`.
#[allow(clippy::too_many_lines)]
#[must_use]
pub const fn verified_role_work_voice(
    role: TownRole,
    timbre: VoiceTimbre,
) -> (&'static str, &'static str, u16) {
    if matches!(role, TownRole::Child) || matches!(timbre, VoiceTimbre::Child) {
        return ("townsfolk.voice.child.talk.child.doing_0", "It's a secret!", 30);
    }
    let woman = matches!(timbre, VoiceTimbre::Woman);
    match role {
        TownRole::Smith => (
            if woman {
                "townsfolk.voice.woman.talk.doing.smith_0"
            } else {
                "townsfolk.voice.man.talk.doing.smith_0"
            },
            "Hammer and anvil, all day long. I don't hear half of what's said.",
            72,
        ),
        TownRole::Baker => (
            if woman {
                "townsfolk.voice.woman.talk.doing.baker_0"
            } else {
                "townsfolk.voice.man.talk.doing.baker_0"
            },
            "Up since before dawn, and the ovens still hot.",
            54,
        ),
        TownRole::Merchant => (
            if woman {
                "townsfolk.voice.woman.talk.doing.merchant_0"
            } else {
                "townsfolk.voice.man.talk.doing.merchant_0"
            },
            "Minding the stall. Somebody has to.",
            47,
        ),
        TownRole::Guard => (
            if woman {
                "townsfolk.voice.woman.talk.doing.guard_0"
            } else {
                "townsfolk.voice.man.talk.doing.guard_0"
            },
            "On watch. Keeping the peace, mostly.",
            46,
        ),
        TownRole::Farmer => (
            if woman {
                "townsfolk.voice.woman.talk.doing.farmer_tend_0"
            } else {
                "townsfolk.voice.man.talk.doing.farmer_tend_0"
            },
            "Tending the fields. There's always something wants doing.",
            57,
        ),
        TownRole::Fisher => (
            if woman {
                "townsfolk.voice.woman.talk.doing.fisher_0"
            } else {
                "townsfolk.voice.man.talk.doing.fisher_0"
            },
            "Line in the water, and patience. That's fishing.",
            52,
        ),
        TownRole::Noble => (
            if woman {
                "townsfolk.voice.woman.talk.doing.noble_0"
            } else {
                "townsfolk.voice.man.talk.doing.noble_0"
            },
            "Seeing the city. One must, now and then.",
            47,
        ),
        TownRole::Innkeeper => (
            if woman {
                "townsfolk.voice.woman.talk.doing.inn_0"
            } else {
                "townsfolk.voice.man.talk.doing.inn_0"
            },
            "Pouring and wiping, wiping and pouring.",
            48,
        ),
        TownRole::Bard => (
            if woman {
                "townsfolk.voice.woman.talk.doing.bard_0"
            } else {
                "townsfolk.voice.man.talk.doing.bard_0"
            },
            "A song or two, for whoever will listen.",
            47,
        ),
        TownRole::Priest => (
            if woman {
                "townsfolk.voice.woman.talk.doing.priest_0"
            } else {
                "townsfolk.voice.man.talk.doing.priest_0"
            },
            "Keeping the temple, and the candles lit.",
            48,
        ),
        TownRole::Mage => (
            if woman {
                "townsfolk.voice.woman.talk.doing.mage_0"
            } else {
                "townsfolk.voice.man.talk.doing.mage_0"
            },
            "Study, always study. The stars keep their secrets well.",
            68,
        ),
        TownRole::Knight => (
            if woman {
                "townsfolk.voice.woman.talk.doing.knight_0"
            } else {
                "townsfolk.voice.man.talk.doing.knight_0"
            },
            "Drill, then watch, then drill again. That's the oath.",
            56,
        ),
        TownRole::Thief => (
            if woman {
                "townsfolk.voice.woman.talk.doing.thief_0"
            } else {
                "townsfolk.voice.man.talk.doing.thief_0"
            },
            "Me? Nothing. Nothing at all.",
            37,
        ),
        TownRole::Citizen | TownRole::Child => (
            if woman {
                "townsfolk.voice.woman.talk.doing.citizen_0"
            } else {
                "townsfolk.voice.man.talk.doing.citizen_0"
            },
            "Sweeping, carrying, fetching. The usual.",
            51,
        ),
    }
}

/// Returns `(voice_key, subtitle_text, duration_ticks)` for a contextual market reply verified in `sounds.json`.
#[must_use]
pub fn verified_market_voice(
    timbre: VoiceTimbre,
    mill_broken: bool,
    avg_price_ratio: f32,
) -> (&'static str, &'static str, u16) {
    if mill_broken {
        return match timbre {
            VoiceTimbre::Woman | VoiceTimbre::Child => (
                "townsfolk.voice.woman.talk.market.mill_0",
                "The mill's not turning. Flour will be short.",
                60,
            ),
            VoiceTimbre::Old => (
                "townsfolk.voice.old.talk.market.mill_0",
                "The mill's not turning. Flour will be short.",
                60,
            ),
            VoiceTimbre::Man => (
                "townsfolk.voice.man.talk.market.mill_0",
                "The mill's not turning. Flour will be short.",
                60,
            ),
        };
    }
    if avg_price_ratio >= 1.15 {
        match timbre {
            VoiceTimbre::Woman | VoiceTimbre::Child => (
                "townsfolk.voice.woman.talk.market.dear_0",
                "Everything's dear these days.",
                40,
            ),
            VoiceTimbre::Old => (
                "townsfolk.voice.old.talk.market.dear_0",
                "Everything's dear these days.",
                40,
            ),
            VoiceTimbre::Man => (
                "townsfolk.voice.man.talk.market.dear_0",
                "Everything's dear these days.",
                40,
            ),
        }
    } else {
        match timbre {
            VoiceTimbre::Woman | VoiceTimbre::Child => (
                "townsfolk.voice.woman.talk.market.cheap_0",
                "Cheap at the stalls today, for once.",
                46,
            ),
            VoiceTimbre::Old => (
                "townsfolk.voice.old.talk.market.cheap_0",
                "Cheap at the stalls today, for once.",
                46,
            ),
            VoiceTimbre::Man => (
                "townsfolk.voice.man.talk.market.cheap_0",
                "Cheap at the stalls today, for once.",
                46,
            ),
        }
    }
}

/// Returns `(voice_key, subtitle_text, duration_ticks)` for a town/festival/siege/road rumour verified in `sounds.json`.
#[must_use]
pub const fn verified_town_voice(
    timbre: VoiceTimbre,
    has_festival: bool,
    has_siege: bool,
) -> (&'static str, &'static str, u16) {
    if has_siege {
        return match timbre {
            VoiceTimbre::Woman | VoiceTimbre::Child => (
                "townsfolk.voice.woman.talk.town.monster_0",
                "There was a monster in the streets. In the streets!",
                59,
            ),
            VoiceTimbre::Old => (
                "townsfolk.voice.old.talk.town.monster_0",
                "There was a monster in the streets. In the streets!",
                59,
            ),
            VoiceTimbre::Man => (
                "townsfolk.voice.man.talk.town.monster_0",
                "There was a monster in the streets. In the streets!",
                59,
            ),
        };
    }
    if has_festival {
        return match timbre {
            VoiceTimbre::Woman | VoiceTimbre::Child => (
                "townsfolk.voice.woman.talk.town.festival_today_0",
                "Festival day! The whole town's out.",
                50,
            ),
            VoiceTimbre::Old => (
                "townsfolk.voice.old.talk.town.festival_today_0",
                "Festival day! The whole town's out.",
                50,
            ),
            VoiceTimbre::Man => (
                "townsfolk.voice.man.talk.town.festival_today_0",
                "Festival day! The whole town's out.",
                50,
            ),
        };
    }
    match timbre {
        VoiceTimbre::Woman | VoiceTimbre::Child => (
            "townsfolk.voice.woman.talk.town.outlaws_0",
            "There's outlaws on the roads again. Travel by day.",
            70,
        ),
        VoiceTimbre::Old => (
            "townsfolk.voice.old.talk.town.outlaws_0",
            "There's outlaws on the roads again. Travel by day.",
            70,
        ),
        VoiceTimbre::Man => (
            "townsfolk.voice.man.talk.town.outlaws_0",
            "There's outlaws on the roads again. Travel by day.",
            70,
        ),
    }
}

/// Returns `(voice_key, subtitle_text, duration_ticks)` for opening a stall/trade screen.
#[must_use]
pub const fn verified_trade_voice(timbre: VoiceTimbre) -> (&'static str, &'static str, u16) {
    match timbre {
        VoiceTimbre::Woman | VoiceTimbre::Child => (
            "townsfolk.voice.woman.talk.ask.trade_0",
            "Have a look, then.",
            27,
        ),
        VoiceTimbre::Old => (
            "townsfolk.voice.old.talk.ask.trade_0",
            "Have a look, then.",
            27,
        ),
        VoiceTimbre::Man => (
            "townsfolk.voice.man.talk.ask.trade_0",
            "Have a look, then.",
            27,
        ),
    }
}

/// Returns `(voice_key, subtitle_text, duration_ticks)` for a homestead deed remark.
#[must_use]
pub const fn verified_homestead_voice(timbre: VoiceTimbre) -> (&'static str, &'static str, u16) {
    match timbre {
        VoiceTimbre::Woman | VoiceTimbre::Child => (
            "townsfolk.voice.woman.talk.deed.homestead_0",
            "They say you're building yourself a homestead. Good for you.",
            54,
        ),
        // `TalkLines.kt`: elder timbre borrows `man` for `MW`-only takes.
        VoiceTimbre::Man | VoiceTimbre::Old => (
            "townsfolk.voice.man.talk.deed.homestead_0",
            "They say you're building yourself a homestead. Good for you.",
            54,
        ),
    }
}

/// Returns `(voice_key, subtitle_text, duration_ticks)` for closing a conversation.
#[must_use]
pub const fn verified_farewell_voice(
    timbre: VoiceTimbre,
    familiarity: DialogueFamiliarity,
) -> (&'static str, &'static str, u16) {
    if matches!(timbre, VoiceTimbre::Child) {
        return ("townsfolk.voice.child.talk.child.bye_0", "Bye! Bye-bye!", 24);
    }
    if matches!(familiarity, DialogueFamiliarity::Knows) {
        match timbre {
            VoiceTimbre::Woman => (
                "townsfolk.voice.woman.talk.bye.friend_0",
                "Don't be a stranger.",
                32,
            ),
            VoiceTimbre::Old => (
                "townsfolk.voice.old.talk.bye.friend_0",
                "Don't be a stranger.",
                32,
            ),
            VoiceTimbre::Man | VoiceTimbre::Child => (
                "townsfolk.voice.man.talk.bye.friend_0",
                "Don't be a stranger.",
                32,
            ),
        }
    } else {
        match timbre {
            VoiceTimbre::Woman => (
                "townsfolk.voice.woman.talk.bye.plain_0",
                "Well, I'll not keep you.",
                33,
            ),
            VoiceTimbre::Old => (
                "townsfolk.voice.old.talk.bye.plain_0",
                "Well, I'll not keep you.",
                33,
            ),
            VoiceTimbre::Man | VoiceTimbre::Child => (
                "townsfolk.voice.man.talk.bye.plain_0",
                "Well, I'll not keep you.",
                33,
            ),
        }
    }
}

// ── Materialization Descriptors, Road Routes & Co-Op Outcomes ────────────────────────────────────

/// Kind of procedural village building generated when a village chunk loads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BuildingKind {
    BellSquare = 0,
    QuestBoard = 1,
    MarketStall = 2,
    Mill = 3,
    Bakery = 4,
    Smithy = 5,
    Tavern = 6,
    Granary = 7,
    Cottage = 8,
    Foundry = 9,
    CoachPost = 10,
}

/// Deterministic footprint descriptor for one building in a materialized village.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildingFootprint {
    /// Building archetype.
    pub kind: BuildingKind,
    /// Northwest corner `[x, y, z]`.
    pub origin: [i32; 3],
    /// East-west footprint span in blocks.
    pub width: u16,
    /// North-south footprint span in blocks.
    pub depth: u16,
    /// Cardinal door facing (`0 = South`, `1 = West`, `2 = North`, `3 = East`).
    pub facing: u8,
}

/// Outbound road connection descriptor attached to a materialized village.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoadConnectionDescriptor {
    /// Persistent road route identifier.
    pub road_id: u32,
    /// Connected destination village identifier.
    pub dest_village_id: i64,
    /// Destination village display name.
    pub dest_name: String,
    /// Road junction coordinate at the village edge `[x, y, z]`.
    pub exit_pos: [i32; 3],
    /// Road length in blocks.
    pub distance_blocks: u32,
    /// Whether the Trade Road is paved and open to coaches.
    pub finished: bool,
}

/// Materialized Townsfolk spawn descriptor produced on chunk load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterializedTownsperson {
    /// Persistent `townsfolk.npc_id`.
    pub npc_id: i64,
    /// Deterministic runtime entity ID.
    pub entity_id: i32,
    /// Full Townsfolk name.
    pub name: String,
    /// Civic occupation.
    pub role: TownRole,
    /// Recorded voice bank.
    pub timbre: VoiceTimbre,
    /// Texture variant index.
    pub look_variant: u8,
    /// Assigned home ID.
    pub home_id: i32,
    /// Initial world spawn block `[x, y, z]`.
    pub spawn_pos: [i32; 3],
    /// Verified greeting voice key (`assets/guildmark/sounds.json`).
    pub greeting_voice_key: &'static str,
    /// Verified work-line voice key (`assets/guildmark/sounds.json`).
    pub work_voice_key: &'static str,
    /// Verified farewell voice key (`assets/guildmark/sounds.json`).
    pub farewell_voice_key: &'static str,
}

/// Complete on-chunk-load materialization descriptor for one village.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VillageMaterializationDescriptor {
    /// Persistent village identifier.
    pub village_id: i64,
    /// Village display name.
    pub name: String,
    /// Bell-square center `[x, y, z]`.
    pub center: [i32; 3],
    /// Settlement radius in blocks.
    pub radius: u16,
    /// Settlement size bracket.
    pub size: VillageSize,
    /// Procedural building footprints.
    pub buildings: Vec<BuildingFootprint>,
    /// Inter-settlement road exits.
    pub road_connections: Vec<RoadConnectionDescriptor>,
    /// Townsfolk roster to spawn with verified voice keys.
    pub townsfolk: Vec<MaterializedTownsperson>,
}

/// Persisted road segment connecting two villages (`road_routes` table).
#[derive(Clone, Debug, PartialEq)]
pub struct RoadRoute {
    /// Unique road identifier.
    pub road_id: u32,
    /// Starting village identifier.
    pub from_village_id: i64,
    /// Ending village identifier.
    pub to_village_id: i64,
    /// Start village bell coordinates `[x, y, z]`.
    pub from_pos: [i32; 3],
    /// End village bell coordinates `[x, y, z]`.
    pub to_pos: [i32; 3],
    /// Horizontal road length in blocks.
    pub distance_blocks: u32,
    /// Whether the road is paved and open to coaches.
    pub finished: bool,
    /// Outlaw waylay peril probability per caravan leg (`0.0..=1.0`).
    pub peril: f32,
}

/// Persisted Townsfolk resident record (`townsfolk` table).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TownspersonRecord {
    pub npc_id: i64,
    pub village_id: i64,
    pub entity_id: i32,
    pub name: String,
    pub role: TownRole,
    pub timbre: VoiceTimbre,
    pub look_variant: u8,
    pub home_id: i32,
    pub familiarity: DialogueFamiliarity,
    pub voice_key: String,
    pub alive: bool,
}

/// Copyable telemetry returned by [`LivingWorldEngine::tick_offscreen`] with zero allocations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OffscreenTickStats {
    /// Villages stepped in this tick's stagger slice.
    pub villages_stepped: u32,
    /// Caravans stepped along road routes.
    pub caravans_stepped: u32,
    /// Caravans that completed a leg and delivered cargo this tick.
    pub caravans_arrived: u32,
    /// Homesteads stepped for daylight build work or upkeep.
    pub homesteads_stepped: u32,
    /// Stepped villages currently holding a festival or market day.
    pub festivals_active: u32,
    /// Stepped villages currently under active siege.
    pub sieges_active: u32,
    /// Off-screen sieges resolved (won or lost) this tick.
    pub sieges_resolved: u32,
}

/// Parameters for validating and executing a road-coach departure.
#[derive(Clone, Copy, Debug)]
pub struct CoachRideRequest<'a> {
    pub player_uuid: &'a str,
    pub player_name: &'a str,
    pub from_village_id: i64,
    pub road_id: u32,
    pub dest_x: i32,
    pub dest_z: i32,
    pub origin_pos: [i32; 3],
    pub is_alive: bool,
    pub is_mounted: bool,
    pub is_escorting: bool,
}

/// Authoritative server outcome of boarding a road-coach.
#[derive(Clone, Debug, PartialEq)]
pub struct CoachRideOutcome {
    /// Primary confirmation/rejection packet sent to the boarding player.
    pub travel_result: SettlementS2C,
    /// Co-Op party follow-coach offers `(party_member_uuid, SettlementS2C::CoachPartyOffer)`.
    pub party_offers: Vec<(String, SettlementS2C)>,
}

/// Active Co-Op party follow-coach offer (`Coaches.kt::Boarding`).
#[derive(Clone, Debug)]
struct PendingCoachFollow {
    origin_pos: [i32; 3],
    dest_village_id: i64,
    dest_pos: [i32; 3],
    dest_name: String,
    fare_marks: u32,
    expires_at_tick: u64,
}

/// Active over-the-shoulder voiced NPC dialogue session supporting Solo & Co-Op party voting.
#[derive(Clone, Debug)]
struct DialogueSession {
    session_id: u64,
    village_id: i64,
    npc_id: i64,
    entity_id: i32,
    speaker_name: String,
    speaker_role: TownRole,
    speaker_epithet: String,
    timbre: VoiceTimbre,
    familiarity: DialogueFamiliarity,
    leader_uuid: String,
    observers: Vec<String>,
    serial: u32,
    valid_choices: Vec<String>,
    votes: BTreeMap<String, String>,
    vote_deadline_ticks: u16,
    closed: bool,
}

/// Packets emitted when opening an NPC dialogue session (leader + Co-Op observers).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogueOpenOutcome {
    /// Assigned dialogue session identifier.
    pub session_id: u64,
    /// Packets `(recipient_uuid, DialogueS2C)` to deliver to the leader and all observers.
    pub packets: Vec<(String, DialogueS2C)>,
}

/// Packets emitted when advancing a dialogue branch or casting a Co-Op party vote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogueActionOutcome {
    /// Broadcast packets `(recipient_uuid, DialogueS2C)` for all session participants.
    pub packets: Vec<(String, DialogueS2C)>,
    /// Set when the resolved choice requests opening the village's trade market screen.
    pub open_market_village_id: Option<i64>,
    /// Set when the resolved choice requests opening the village's coach fast-travel screen.
    pub open_coach_village_id: Option<i64>,
}

// ── Contiguous Structure-of-Arrays (SoA) Internal Storage ────────────────────────────────────────

#[derive(Default)]
struct VillageStore {
    ids: Vec<i64>,
    names: Vec<String>,
    pos_x: Vec<i32>,
    pos_y: Vec<i32>,
    pos_z: Vec<i32>,
    radius: Vec<u16>,
    size_tier: Vec<u8>,
    live_state: Vec<u8>,
    advance_index: Vec<u8>,
    prosperity: Vec<f32>,
    population: Vec<u16>,
    morale: Vec<f32>,
    standing: Vec<i32>,
    mill_count: Vec<u8>,
    foundry_count: Vec<u8>,
    mill_state: Vec<u8>,
    mill_broken_until_hour: Vec<i64>,
    market_day_offset: Vec<u8>,
    last_sim_hour: Vec<i64>,
    festival_active: Vec<u8>,
    festival_kind: Vec<u8>,
    festival_market_day: Vec<u8>,
    festival_start_day: Vec<i64>,
    festival_end_day: Vec<i64>,
    festival_bonus_pct: Vec<u8>,
    siege_id: Vec<u32>,
    siege_phase: Vec<u8>,
    siege_wave: Vec<u8>,
    siege_total_waves: Vec<u8>,
    siege_hostiles: Vec<u16>,
    siege_villagers_lost: Vec<u8>,
    siege_threat: Vec<f32>,
    siege_ends_at_tick: Vec<u64>,
    last_siege_day: Vec<i64>,
}

impl VillageStore {
    #[inline]
    fn len(&self) -> usize {
        self.ids.len()
    }
}

#[derive(Default)]
struct MarketStore {
    stock: Vec<f32>,
    held: Vec<f32>,
    keep_target: Vec<f32>,
    carry_cost: Vec<f32>,
    brought_share: Vec<f32>,
    last_close_ratio: Vec<f32>,
    price_mult: Vec<f32>,
}

impl MarketStore {
    fn push_default_for_population(&mut self, population: u16) {
        let pop = f32::from(population).max(6.0);
        for &good in &TradeGood::ALL {
            let min_keep = f32::from(good.default_lot_size()) * 3.0;
            let keep = (good.keep_days() * pop * 1.25).max(min_keep);
            self.stock.push(keep);
            self.held.push(keep);
            self.keep_target.push(keep);
            self.carry_cost.push(MARKET_DEFAULT_FREIGHT);
            self.brought_share.push(0.10);
            self.last_close_ratio.push(1.0);
            self.price_mult.push(1.0);
        }
    }
}

#[derive(Default)]
struct CaravanStore {
    ids: Vec<u64>,
    origin_slot: Vec<u32>,
    dest_slot: Vec<u32>,
    origin_village_id: Vec<i64>,
    dest_village_id: Vec<i64>,
    road_id: Vec<u32>,
    phase: Vec<u8>,
    progress: Vec<f32>,
    speed_per_tick: Vec<f32>,
    good_idx: Vec<u8>,
    cargo_units: Vec<u16>,
    guards: Vec<u8>,
    waylaid: Vec<u8>,
    peril: Vec<f32>,
}

impl CaravanStore {
    #[inline]
    fn len(&self) -> usize {
        self.ids.len()
    }
}

#[derive(Default)]
struct HomesteadStore {
    ids: Vec<i64>,
    owner_uuids: Vec<String>,
    village_slot: Vec<i32>,
    village_ids: Vec<Option<i64>>,
    pos_x: Vec<i32>,
    pos_y: Vec<i32>,
    pos_z: Vec<i32>,
    facing: Vec<u8>,
    tier: Vec<u8>,
    target_tier: Vec<u8>,
    build_work: Vec<f32>,
    build_work_required: Vec<f32>,
    supply_units: Vec<u32>,
    upkeep_marks_per_day: Vec<u32>,
    upkeep_due_marks: Vec<u32>,
    last_upkeep_day: Vec<i64>,
}

impl HomesteadStore {
    #[inline]
    fn len(&self) -> usize {
        self.ids.len()
    }
}

/// High-performance authoritative Living World engine owned by `GuildmarkServer`.
pub struct LivingWorldEngine {
    villages: VillageStore,
    id_to_slot: HashMap<i64, usize>,
    markets: MarketStore,
    caravans: CaravanStore,
    homesteads: HomesteadStore,
    roads: Vec<RoadRoute>,
    townsfolk: Vec<TownspersonRecord>,
    coach_follows: HashMap<String, PendingCoachFollow>,
    dialogues: HashMap<u64, DialogueSession>,
    next_village_id: i64,
    next_npc_id: i64,
    next_road_id: u32,
    next_caravan_id: u64,
    next_homestead_id: i64,
    next_siege_id: u32,
    next_session_id: u64,
}

impl Default for LivingWorldEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl LivingWorldEngine {
    /// Creates an empty Living World engine ready to register villages or load from `SQLite`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            villages: VillageStore::default(),
            id_to_slot: HashMap::new(),
            markets: MarketStore::default(),
            caravans: CaravanStore::default(),
            homesteads: HomesteadStore::default(),
            roads: Vec::new(),
            townsfolk: Vec::new(),
            coach_follows: HashMap::new(),
            dialogues: HashMap::new(),
            next_village_id: 1,
            next_npc_id: 1,
            next_road_id: 1,
            next_caravan_id: 1,
            next_homestead_id: 1,
            next_siege_id: 1,
            next_session_id: 1,
        }
    }

    /// Number of tracked villages in the off-screen simulator.
    #[inline]
    #[must_use]
    pub fn village_count(&self) -> usize {
        self.villages.len()
    }

    /// Number of active trade caravans.
    #[inline]
    #[must_use]
    pub fn caravan_count(&self) -> usize {
        self.caravans.len()
    }

    /// Number of registered inter-village road routes.
    #[inline]
    #[must_use]
    pub fn road_count(&self) -> usize {
        self.roads.len()
    }

    /// Number of claimed player homesteads.
    #[inline]
    #[must_use]
    pub fn homestead_count(&self) -> usize {
        self.homesteads.len()
    }

    /// Registers a village from a deterministic `guildmark_world::VillageSite`.
    pub fn register_village_site(&mut self, site: VillageSite, world_seed: i64) -> i64 {
        let advance_index = if site.is_starter { 3 } else { 2 };
        let population = if site.is_starter { 20 } else { 14 };
        let village_id = self.add_village(
            None,
            site.x,
            site.base_y,
            site.z,
            32,
            advance_index,
            population,
            1,
            u8::from(site.is_starter),
        );
        self.populate_default_townsfolk(village_id, world_seed);
        village_id
    }

    /// Adds a village into contiguous `SoA` storage and initializes its 26-good local market.
    #[allow(clippy::too_many_arguments)]
    pub fn add_village(
        &mut self,
        explicit_id: Option<i64>,
        x: i32,
        y: i32,
        z: i32,
        radius: u16,
        advance_index: u8,
        population: u16,
        mill_count: u8,
        foundry_count: u8,
    ) -> i64 {
        let village_id = explicit_id.unwrap_or_else(|| {
            let id = self.next_village_id;
            self.next_village_id = self.next_village_id.saturating_add(1);
            id
        });
        if village_id >= self.next_village_id {
            self.next_village_id = village_id.saturating_add(1);
        }
        if let Some(&slot) = self.id_to_slot.get(&village_id) {
            return self.villages.ids[slot];
        }
        let slot = self.villages.len();
        let name = village_name_for_pos(x, z);
        let size = VillageSize::from_advance_index(advance_index);
        let offset = ((i64::from(x).wrapping_mul(73_856_093))
            ^ (i64::from(z).wrapping_mul(19_349_663)))
        .rem_euclid(7) as u8;

        self.villages.ids.push(village_id);
        self.villages.names.push(name);
        self.villages.pos_x.push(x);
        self.villages.pos_y.push(y);
        self.villages.pos_z.push(z);
        self.villages.radius.push(radius.clamp(20, 48));
        self.villages.size_tier.push(size as u8);
        self.villages.live_state.push(VillageLiveState::Sleeping as u8);
        self.villages.advance_index.push(advance_index);
        self.villages.prosperity.push(55.0);
        self.villages.population.push(population.max(4));
        self.villages.morale.push(72.0);
        self.villages.standing.push(0);
        self.villages.mill_count.push(mill_count);
        self.villages.foundry_count.push(foundry_count);
        self.villages.mill_state.push(if mill_count > 0 {
            MillWorkState::Working as u8
        } else {
            MillWorkState::Idle as u8
        });
        self.villages.mill_broken_until_hour.push(0);
        self.villages.market_day_offset.push(offset);
        self.villages.last_sim_hour.push(0);
        self.villages.festival_active.push(0);
        self.villages.festival_kind.push(FestivalKind::Ribbonwake as u8);
        self.villages.festival_market_day.push(0);
        self.villages.festival_start_day.push(0);
        self.villages.festival_end_day.push(0);
        self.villages.festival_bonus_pct.push(0);
        self.villages.siege_id.push(0);
        self.villages.siege_phase.push(SiegePhase::None as u8);
        self.villages.siege_wave.push(0);
        self.villages.siege_total_waves.push(0);
        self.villages.siege_hostiles.push(0);
        self.villages.siege_villagers_lost.push(0);
        self.villages.siege_threat.push(0.0);
        self.villages.siege_ends_at_tick.push(0);
        self.villages.last_siege_day.push(-1);

        self.markets.push_default_for_population(population.max(4));
        self.id_to_slot.insert(village_id, slot);
        village_id
    }

    /// Deterministically seeds `village_count` villages, a connected road graph, trade caravans,
    /// and a Townsfolk roster for stress testing or fresh Chronicle bootstrap.
    pub fn seed_deterministic_world(&mut self, world_seed: i64, village_count: usize) {
        let mut created_ids = Vec::with_capacity(village_count);
        for i in 0..village_count {
            let h = splitmix64((world_seed as u64).wrapping_add((i as u64).wrapping_mul(1_009)));
            let ring = (i / 12) as i32 + 1;
            let gx = ((i % 20) as i32 - 10) * 320 + ((h & 0x7F) as i32 - 64);
            let gz = ((i / 20) as i32 - 8) * 320 + (((h >> 8) & 0x7F) as i32 - 64);
            let advance_index = ((h >> 16) % 6) as u8 + 1;
            let pop = 10 + ((h >> 24) % 22) as u16;
            let mills = 1 + ((h >> 32) % 2) as u8;
            let foundries = u8::from(ring >= 2 && (h >> 40).trailing_zeros() >= 2);
            let id = self.add_village(None, gx, 80, gz, 32, advance_index, pop, mills, foundries);
            created_ids.push(id);
        }

        for i in 1..created_ids.len() {
            let a = created_ids[i - 1];
            let b = created_ids[i];
            if let Some(road_id) = self.connect_villages_by_road(a, b, true, 0.04)
                && i % 3 == 0
            {
                let good = TradeGood::ALL[i % 23];
                let _ = self.spawn_caravan(a, b, road_id, good, 40, 2);
            }
        }
        // Cross-links for a richer coach & caravan graph.
        for i in 10..created_ids.len() {
            if i % 5 == 0 {
                let a = created_ids[i - 10];
                let b = created_ids[i];
                let _ = self.connect_villages_by_road(a, b, true, 0.06);
            }
        }
    }

    /// Generates a deterministic Townsfolk roster (smith, baker, merchant, guard, farmer,
    /// innkeeper, citizen, child, etc.) with verified `sounds.json` greeting voice keys.
    pub fn populate_default_townsfolk(&mut self, village_id: i64, world_seed: i64) {
        let Some(&slot) = self.id_to_slot.get(&village_id) else {
            return;
        };
        if self.townsfolk.iter().any(|t| t.village_id == village_id) {
            return;
        }
        let roles = [
            TownRole::Merchant,
            TownRole::Smith,
            TownRole::Baker,
            TownRole::Farmer,
            TownRole::Guard,
            TownRole::Innkeeper,
            TownRole::Citizen,
            TownRole::Child,
        ];
        let count = usize::from(self.villages.population[slot]).clamp(4, roles.len());
        for (idx, &role) in roles.iter().take(count).enumerate() {
            let seed = splitmix64(
                (world_seed as u64)
                    .wrapping_mul(31)
                    .wrapping_add((village_id as u64).wrapping_mul(997))
                    .wrapping_add(idx as u64),
            );
            let timbre = if matches!(role, TownRole::Child) {
                VoiceTimbre::Child
            } else if seed.trailing_zeros() >= 3 {
                VoiceTimbre::Old
            } else if (seed & 1) == 0 {
                VoiceTimbre::Woman
            } else {
                VoiceTimbre::Man
            };
            let woman = matches!(timbre, VoiceTimbre::Woman)
                || (matches!(timbre, VoiceTimbre::Child) && (seed & 2) == 0);
            let npc_id = self.next_npc_id;
            self.next_npc_id = self.next_npc_id.saturating_add(1);
            let entity_id = (10_000_i64.saturating_add(npc_id)) as i32;
            let (voice_key, _, _) =
                verified_greeting_voice(timbre, DialogueFamiliarity::Stranger, 2_000);
            self.townsfolk.push(TownspersonRecord {
                npc_id,
                village_id,
                entity_id,
                name: townsperson_name(seed, woman),
                role,
                timbre,
                look_variant: ((seed >> 8) as u8) % role.common_looks().max(1),
                home_id: idx as i32,
                familiarity: DialogueFamiliarity::Stranger,
                voice_key: voice_key.to_owned(),
                alive: true,
            });
        }
    }

    /// Connects two existing villages with a Trade Road route.
    pub fn connect_villages_by_road(
        &mut self,
        from_village_id: i64,
        to_village_id: i64,
        finished: bool,
        peril: f32,
    ) -> Option<u32> {
        let &slot_a = self.id_to_slot.get(&from_village_id)?;
        let &slot_b = self.id_to_slot.get(&to_village_id)?;
        if slot_a == slot_b {
            return None;
        }
        let from_pos = [
            self.villages.pos_x[slot_a],
            self.villages.pos_y[slot_a],
            self.villages.pos_z[slot_a],
        ];
        let to_pos = [
            self.villages.pos_x[slot_b],
            self.villages.pos_y[slot_b],
            self.villages.pos_z[slot_b],
        ];
        let dx = f64::from(to_pos[0] - from_pos[0]);
        let dz = f64::from(to_pos[2] - from_pos[2]);
        let distance_blocks = dx.hypot(dz).round().max(1.0) as u32;
        let road_id = self.next_road_id;
        self.next_road_id = self.next_road_id.saturating_add(1);
        self.roads.push(RoadRoute {
            road_id,
            from_village_id,
            to_village_id,
            from_pos,
            to_pos,
            distance_blocks,
            finished,
            peril: peril.clamp(0.0, 0.75),
        });
        Some(road_id)
    }

    /// Spawns a trade caravan travelling between two villages along `road_id`.
    pub fn spawn_caravan(
        &mut self,
        origin_village_id: i64,
        dest_village_id: i64,
        road_id: u32,
        good: TradeGood,
        cargo_units: u16,
        guards: u8,
    ) -> Option<u64> {
        let &origin_slot = self.id_to_slot.get(&origin_village_id)?;
        let &dest_slot = self.id_to_slot.get(&dest_village_id)?;
        let road = self.roads.iter().find(|r| r.road_id == road_id)?;
        let dist = (road.distance_blocks as f32).max(60.0);
        // ~0.25 blocks/tick average wagon speed normalized over road distance.
        let speed_per_tick = (0.25 / dist).clamp(0.0002, 0.02);
        let id = self.next_caravan_id;
        self.next_caravan_id = self.next_caravan_id.saturating_add(1);
        self.caravans.ids.push(id);
        self.caravans.origin_slot.push(origin_slot as u32);
        self.caravans.dest_slot.push(dest_slot as u32);
        self.caravans.origin_village_id.push(origin_village_id);
        self.caravans.dest_village_id.push(dest_village_id);
        self.caravans.road_id.push(road_id);
        self.caravans.phase.push(CaravanPhase::Rolling as u8);
        self.caravans.progress.push(0.0);
        self.caravans.speed_per_tick.push(speed_per_tick);
        self.caravans.good_idx.push(good as u8);
        self.caravans.cargo_units.push(cargo_units.max(1));
        self.caravans.guards.push(guards);
        self.caravans.waylaid.push(0);
        self.caravans.peril.push(road.peril);
        Some(id)
    }

    // ── HIGH-PERFORMANCE ZERO-ALLOCATION OFF-SCREEN SIMULATOR ────────────────────────────────────

    /// Executes one 20 Hz off-screen simulation tick across `300+` villages, caravans, festivals,
    /// sieges, mills/industry, and homesteads with **zero heap allocations**.
    ///
    /// Hard performance target: `< 0.05 ms/tick` (`DoD` `< 0.1 ms/tick`) for `300+` villages.
    #[allow(clippy::too_many_lines)]
    pub fn tick_offscreen(
        &mut self,
        world_tick: u64,
        day_time_ticks: u32,
        season_index: u8,
        day_in_season: u16,
        season_length: u16,
    ) -> OffscreenTickStats {
        let mut stats = OffscreenTickStats::default();
        let n_villages = self.villages.len();
        if n_villages == 0 {
            return stats;
        }

        let world_day = (world_tick / 24_000) as i64;
        let sim_hour = (world_tick / 1_000) as i64;
        let is_daylight = day_time_ticks < 12_000;
        let is_milling_hour = (1_000..12_000).contains(&day_time_ticks);
        let festival_mid_day = (season_length / 2).max(1);
        let is_grand_festival_day = day_in_season == festival_mid_day;
        let seasonal_festival = FestivalKind::from_season_index(season_index) as u8;

        // 1. Staggered Village Economy, Mills/Industry, Festivals & Sieges (1/20th of villages/tick).
        let bucket = (world_tick as usize) % STAGGER_BUCKETS;
        let mut slot = bucket;
        while slot < n_villages {
            if self.villages.live_state[slot] != VillageLiveState::Lost as u8 {
                stats.villages_stepped += 1;
                self.villages.last_sim_hour[slot] = sim_hour;
                let pop = f32::from(self.villages.population[slot]).max(4.0);
                let base = slot * TRADE_GOOD_COUNT;

                // 1a. Mills & Era II+ Industry production.
                let mill_cnt = f32::from(self.villages.mill_count[slot]);
                let foundry_cnt = f32::from(self.villages.foundry_count[slot]);
                let mut mill_broken = self.villages.mill_state[slot] == MillWorkState::Broken as u8;
                if mill_broken && sim_hour >= self.villages.mill_broken_until_hour[slot] {
                    self.villages.mill_state[slot] = MillWorkState::Working as u8;
                    mill_broken = false;
                }
                let mill_working = mill_cnt > 0.0 && !mill_broken && is_milling_hour;
                if !mill_broken {
                    self.villages.mill_state[slot] = if mill_working {
                        MillWorkState::Working as u8
                    } else {
                        MillWorkState::Idle as u8
                    };
                }

                // Direct fixed-slice market math (zero bounds-check overhead via subslice).
                let stock = &mut self.markets.stock[base..base + TRADE_GOOD_COUNT];
                let held = &mut self.markets.held[base..base + TRADE_GOOD_COUNT];
                let keep = &self.markets.keep_target[base..base + TRADE_GOOD_COUNT];
                let carry = &self.markets.carry_cost[base..base + TRADE_GOOD_COUNT];
                let brought = &self.markets.brought_share[base..base + TRADE_GOOD_COUNT];
                let price_mult = &mut self.markets.price_mult[base..base + TRADE_GOOD_COUNT];

                if mill_working {
                    let wheat_idx = TradeGood::Wheat.as_index();
                    let flour_idx = TradeGood::Flour.as_index();
                    let bread_idx = TradeGood::Bread.as_index();
                    let grind = stock[wheat_idx].min(mill_cnt * 0.45);
                    stock[wheat_idx] -= grind;
                    stock[flour_idx] += grind * 1.15;
                    let bake = stock[flour_idx].min(pop * 0.04 + mill_cnt * 0.25);
                    stock[flour_idx] -= bake;
                    stock[bread_idx] += bake * 1.10;
                }
                if foundry_cnt > 0.0 && is_daylight {
                    let iron_idx = TradeGood::Iron.as_index();
                    let coal_idx = TradeGood::Coal.as_index();
                    let tools_idx = TradeGood::Tools.as_index();
                    let smelt = stock[iron_idx].min(stock[coal_idx]).min(foundry_cnt * 0.20);
                    stock[iron_idx] -= smelt;
                    stock[coal_idx] -= smelt;
                    stock[tools_idx] += smelt * 0.85;
                }

                let morale_factor = 0.75 + 0.004 * self.villages.morale[slot];
                let industry_bonus = 1.0 + foundry_cnt * 0.12;
                let outlook = if mill_broken { 1.15 } else { 1.0 };

                for g in 0..TRADE_GOOD_COUNT {
                    let mut s = stock[g] * GOOD_SPOIL_RETAIN[g];
                    s += pop * GOOD_PRODUCE_PER_POP_STEP[g] * morale_factor * industry_bonus;
                    s = (s - pop * GOOD_CONSUME_PER_POP_STEP[g]).max(0.0);
                    stock[g] = s;

                    let h = held[g] + (s - held[g]) * MARKET_SETTLE_RATE;
                    held[g] = h;

                    let target = keep[g].max(1.0);
                    let denom = h.max(target * 0.01);
                    let ratio = (target / denom).sqrt().clamp(MARKET_PRICE_LOW, MARKET_PRICE_HIGH);
                    let freight = 1.0 + carry[g] * brought[g];
                    price_mult[g] =
                        (ratio * freight * outlook).clamp(MARKET_PRICE_LOW, MARKET_PRICE_HIGHEST);
                }

                // 1b. Seasonal Festival & Weekly Market Day calendar (`Festivals.kt` + `FestivalKind.kt`).
                let market_offset = i64::from(self.villages.market_day_offset[slot]);
                let is_market_day =
                    !is_grand_festival_day && (world_day + market_offset).rem_euclid(7) == 0;
                if is_grand_festival_day {
                    self.villages.festival_active[slot] = 1;
                    self.villages.festival_kind[slot] = seasonal_festival;
                    self.villages.festival_market_day[slot] = 0;
                    self.villages.festival_start_day[slot] = world_day;
                    self.villages.festival_end_day[slot] = world_day;
                    self.villages.festival_bonus_pct[slot] = FESTIVAL_PAY_BONUS_PCT;
                    stats.festivals_active += 1;
                } else if is_market_day {
                    self.villages.festival_active[slot] = 1;
                    self.villages.festival_kind[slot] = seasonal_festival;
                    self.villages.festival_market_day[slot] = 1;
                    self.villages.festival_start_day[slot] = world_day;
                    self.villages.festival_end_day[slot] = world_day;
                    self.villages.festival_bonus_pct[slot] = FESTIVAL_PAY_BONUS_PCT;
                    stats.festivals_active += 1;
                } else if self.villages.festival_active[slot] != 0
                    && world_day > self.villages.festival_end_day[slot]
                {
                    self.villages.festival_active[slot] = 0;
                    self.villages.festival_bonus_pct[slot] = 0;
                } else if self.villages.festival_active[slot] != 0 {
                    stats.festivals_active += 1;
                }

                // 1c. Off-Screen Siege wave combat & dawn resolution (`Sieges.kt`).
                if self.villages.siege_phase[slot] == SiegePhase::Active as u8 {
                    stats.sieges_active += 1;
                    let walled = self.villages.advance_index[slot] >= 4;
                    let defense = 1.0
                        + f32::from(self.villages.advance_index[slot]) * 0.35
                        + pop * 0.08
                        + if walled { 0.8 } else { 0.0 };
                    let threat = self.villages.siege_threat[slot].max(0.5);
                    let kills = (defense / threat).round().clamp(1.0, 4.0) as u16;
                    self.villages.siege_hostiles[slot] =
                        self.villages.siege_hostiles[slot].saturating_sub(kills);

                    if threat > defense * 1.15
                        && world_tick.wrapping_add(slot as u64).trailing_zeros() >= 5
                        && self.villages.siege_villagers_lost[slot] < SIEGE_VILLAGERS_LOST_LIMIT
                    {
                        self.villages.siege_villagers_lost[slot] += 1;
                    }

                    if self.villages.siege_villagers_lost[slot] >= SIEGE_VILLAGERS_LOST_LIMIT {
                        self.villages.siege_phase[slot] = SiegePhase::Lost as u8;
                        self.villages.prosperity[slot] =
                            (self.villages.prosperity[slot] - 6.0).max(5.0);
                        self.villages.morale[slot] = (self.villages.morale[slot] - 12.0).max(10.0);
                        stats.sieges_resolved += 1;
                    } else if self.villages.siege_hostiles[slot] == 0 {
                        if self.villages.siege_wave[slot] < self.villages.siege_total_waves[slot] {
                            self.villages.siege_wave[slot] += 1;
                            let base_wave = 5_u16
                                + u16::from(self.villages.size_tier[slot]) * 2
                                + u16::from(self.villages.siege_wave[slot]);
                            self.villages.siege_hostiles[slot] =
                                if walled { base_wave * 3 / 4 } else { base_wave };
                        } else {
                            self.villages.siege_phase[slot] = SiegePhase::Won as u8;
                            self.villages.morale[slot] =
                                (self.villages.morale[slot] + 8.0).min(100.0);
                            self.villages.prosperity[slot] =
                                (self.villages.prosperity[slot] + 3.0).min(100.0);
                            stats.sieges_resolved += 1;
                        }
                    } else if world_tick >= self.villages.siege_ends_at_tick[slot] {
                        self.villages.siege_phase[slot] = SiegePhase::Lost as u8;
                        self.villages.prosperity[slot] =
                            (self.villages.prosperity[slot] - 4.0).max(5.0);
                        stats.sieges_resolved += 1;
                    }
                }

                // 1d. Smooth prosperity & morale update from food stock, festivals, and industry.
                let bread_ratio = (self.markets.stock[base + TradeGood::Bread.as_index()]
                    / self.markets.keep_target[base + TradeGood::Bread.as_index()].max(1.0))
                .clamp(0.0, 2.0);
                let fest_boost = if self.villages.festival_active[slot] != 0 {
                    0.25
                } else {
                    0.0
                };
                let siege_drag = if self.villages.siege_phase[slot] == SiegePhase::Active as u8 {
                    -0.35
                } else {
                    0.0
                };
                let target_morale =
                    (52.0 + bread_ratio * 22.0 + fest_boost * 40.0 + siege_drag * 60.0)
                        .clamp(10.0, 100.0);
                self.villages.morale[slot] += (target_morale - self.villages.morale[slot]) * 0.04;

                let target_prosperity = (35.0
                    + bread_ratio * 20.0
                    + foundry_cnt * 10.0
                    + mill_cnt * 6.0
                    + f32::from(self.villages.advance_index[slot]) * 4.0)
                    .clamp(10.0, 100.0);
                self.villages.prosperity[slot] +=
                    (target_prosperity - self.villages.prosperity[slot]) * 0.02;
            }
            slot += STAGGER_BUCKETS;
        }

        // 2. Caravan Transit along Road Networks (contiguous SoA loop, zero allocations).
        let n_caravans = self.caravans.len();
        for c in 0..n_caravans {
            let phase = self.caravans.phase[c];
            if phase == CaravanPhase::Waylaid as u8 {
                // Relief recovery over time.
                self.caravans.progress[c] += self.caravans.speed_per_tick[c] * 0.5;
                if self.caravans.progress[c] >= 1.0 {
                    self.caravans.phase[c] = CaravanPhase::Rolling as u8;
                    self.caravans.progress[c] = 0.0;
                    self.caravans.waylaid[c] = 0;
                    self.caravans.cargo_units[c] = self.caravans.cargo_units[c].max(16);
                }
                stats.caravans_stepped += 1;
                continue;
            }
            if phase != CaravanPhase::Rolling as u8 && phase != CaravanPhase::Leaving as u8 {
                continue;
            }
            stats.caravans_stepped += 1;
            let prev = self.caravans.progress[c];
            let next = prev + self.caravans.speed_per_tick[c];
            self.caravans.progress[c] = next;

            // Deterministic midpoint outlaw peril check.
            if prev < 0.5 && next >= 0.5 && self.caravans.peril[c] > 0.0 {
                let roll_bits =
                    splitmix64(world_tick ^ self.caravans.ids[c].wrapping_mul(0x517C_C1B7));
                let roll = (roll_bits & 0xFFFF) as f32 / 65_535.0;
                let effective_peril =
                    self.caravans.peril[c] / (1.0 + f32::from(self.caravans.guards[c]) * 0.75);
                if roll < effective_peril {
                    self.caravans.phase[c] = CaravanPhase::Waylaid as u8;
                    self.caravans.waylaid[c] = 1;
                    self.caravans.cargo_units[c] /= 2;
                    continue;
                }
            }

            if next >= 1.0 {
                stats.caravans_arrived += 1;
                let dest = self.caravans.dest_slot[c] as usize;
                let origin = self.caravans.origin_slot[c] as usize;
                let g_idx = usize::from(self.caravans.good_idx[c]).min(TRADE_GOOD_COUNT - 1);
                if dest < n_villages {
                    let m_idx = dest * TRADE_GOOD_COUNT + g_idx;
                    let cargo = f32::from(self.caravans.cargo_units[c]);
                    self.markets.stock[m_idx] += cargo;
                    self.markets.brought_share[m_idx] =
                        (self.markets.brought_share[m_idx] * 0.7 + 0.3).clamp(0.0, 1.0);
                    self.villages.prosperity[dest] =
                        (self.villages.prosperity[dest] + 0.35).min(100.0);

                    // Pick destination's most surplus traded commodity for return leg (zero alloc).
                    let mut best_good = g_idx;
                    let mut best_surplus = -1.0_f32;
                    let dest_base = dest * TRADE_GOOD_COUNT;
                    for candidate in 0..TRADE_GOOD_COUNT {
                        if !TradeGood::ALL[candidate].is_traded() {
                            continue;
                        }
                        let surplus = self.markets.stock[dest_base + candidate]
                            / self.markets.keep_target[dest_base + candidate].max(1.0);
                        if surplus > best_surplus {
                            best_surplus = surplus;
                            best_good = candidate;
                        }
                    }
                    let load = (self.markets.stock[dest_base + best_good] * 0.15)
                        .clamp(8.0, 48.0) as u16;
                    self.markets.stock[dest_base + best_good] =
                        (self.markets.stock[dest_base + best_good] - f32::from(load)).max(0.0);
                    self.caravans.good_idx[c] = best_good as u8;
                    self.caravans.cargo_units[c] = load;
                }

                // Reverse leg cleanly without allocating.
                self.caravans.origin_slot[c] = dest as u32;
                self.caravans.dest_slot[c] = origin as u32;
                std::mem::swap(
                    &mut self.caravans.origin_village_id[c],
                    &mut self.caravans.dest_village_id[c],
                );
                self.caravans.progress[c] = 0.0;
                self.caravans.phase[c] = CaravanPhase::Rolling as u8;
            }
        }

        // 3. Homestead Daylight Construction & Daily Upkeep (contiguous SoA loop, zero allocs).
        let n_homesteads = self.homesteads.len();
        for h in 0..n_homesteads {
            stats.homesteads_stepped += 1;
            if is_daylight
                && self.homesteads.tier[h] < self.homesteads.target_tier[h]
                && self.homesteads.supply_units[h] > 0
            {
                let crew = HomesteadTier::from_u8(self.homesteads.target_tier[h])
                    .map_or(3, HomesteadTier::crew_size);
                self.homesteads.build_work[h] += f32::from(crew);
                if world_tick.wrapping_add(h as u64).trailing_zeros() >= 5 {
                    self.homesteads.supply_units[h] =
                        self.homesteads.supply_units[h].saturating_sub(1);
                }
                if self.homesteads.build_work[h] >= self.homesteads.build_work_required[h] {
                    let reached = self.homesteads.target_tier[h];
                    self.homesteads.tier[h] = reached;
                    self.homesteads.build_work[h] = self.homesteads.build_work_required[h];
                    self.homesteads.upkeep_marks_per_day[h] = HomesteadTier::from_u8(reached)
                        .map_or(0, HomesteadTier::upkeep_per_day);
                    let v_slot = self.homesteads.village_slot[h];
                    if v_slot >= 0 && (v_slot as usize) < n_villages {
                        self.villages.prosperity[v_slot as usize] =
                            (self.villages.prosperity[v_slot as usize] + 2.5).min(100.0);
                    }
                }
            }
            if world_day > self.homesteads.last_upkeep_day[h] {
                let elapsed_days = (world_day - self.homesteads.last_upkeep_day[h]) as u32;
                self.homesteads.last_upkeep_day[h] = world_day;
                let due = self.homesteads.upkeep_marks_per_day[h].saturating_mul(elapsed_days);
                self.homesteads.upkeep_due_marks[h] =
                    self.homesteads.upkeep_due_marks[h].saturating_add(due);
            }
        }

        stats
    }

    // ── Summaries, Materialization & Local Market Queries ────────────────────────────────────────

    /// Builds a wire `VillageSummary` for `village_id`.
    #[must_use]
    pub fn village_summary(&self, village_id: i64) -> Option<VillageSummary> {
        let &slot = self.id_to_slot.get(&village_id)?;
        let active_festival = if self.villages.festival_active[slot] != 0 {
            let kind = FestivalKind::from_u8(self.villages.festival_kind[slot])
                .unwrap_or(FestivalKind::Ribbonwake);
            let market_day = self.villages.festival_market_day[slot] != 0;
            Some(ActiveFestivalSummary {
                kind,
                market_day,
                days_remaining: (self.villages.festival_end_day[slot]
                    - self.villages.festival_start_day[slot]
                    + 1)
                .clamp(1, 7) as u8,
                contract_bonus_pct: self.villages.festival_bonus_pct[slot],
                music_cue: if market_day {
                    "village.pedlar_bell".to_owned()
                } else {
                    kind.music_cue().to_owned()
                },
            })
        } else {
            None
        };

        let siege_phase = SiegePhase::from_u8(self.villages.siege_phase[slot])
            .unwrap_or(SiegePhase::None);
        let active_siege = if matches!(siege_phase, SiegePhase::Warning | SiegePhase::Active) {
            Some(ActiveSiegeSummary {
                siege_id: self.villages.siege_id[slot],
                phase: siege_phase,
                wave: self.villages.siege_wave[slot],
                total_waves: self.villages.siege_total_waves[slot],
                hostiles_remaining: self.villages.siege_hostiles[slot],
                villagers_lost: self.villages.siege_villagers_lost[slot],
                villagers_lost_limit: SIEGE_VILLAGERS_LOST_LIMIT,
                threat_level: self.villages.siege_threat[slot],
                ticks_until_dawn: self.villages.siege_ends_at_tick[slot].min(u64::from(u32::MAX))
                    as u32,
            })
        } else {
            None
        };

        let mill_state = MillWorkState::from_u8(self.villages.mill_state[slot])
            .unwrap_or(MillWorkState::Idle);
        let mill_count = self.villages.mill_count[slot];
        let foundry_count = self.villages.foundry_count[slot];
        let flour_per_hour = if mill_state == MillWorkState::Working {
            f32::from(mill_count) * 14.0
        } else {
            0.0
        };
        let iron_tools_per_hour = f32::from(foundry_count) * 4.5;
        let power_output = f32::from(mill_count) * 6.0 + f32::from(foundry_count) * 12.0;

        let active_caravans = (0..self.caravans.len())
            .filter(|&c| {
                self.caravans.origin_village_id[c] == village_id
                    || self.caravans.dest_village_id[c] == village_id
            })
            .count() as u16;

        Some(VillageSummary {
            village_id,
            name: self.villages.names[slot].clone(),
            x: self.villages.pos_x[slot],
            y: self.villages.pos_y[slot],
            z: self.villages.pos_z[slot],
            radius: self.villages.radius[slot],
            size: VillageSize::from_u8(self.villages.size_tier[slot])
                .unwrap_or(VillageSize::Village),
            live_state: VillageLiveState::from_u8(self.villages.live_state[slot])
                .unwrap_or(VillageLiveState::Sleeping),
            prosperity: self.villages.prosperity[slot],
            population: self.villages.population[slot],
            morale: self.villages.morale[slot],
            standing: self.villages.standing[slot],
            active_festival,
            active_siege,
            industry: MillIndustrySummary {
                mill_state,
                mill_count,
                foundry_count,
                flour_per_hour,
                iron_tools_per_hour,
                power_output,
            },
            active_caravans,
        })
    }

    /// Builds a complete `SettlementS2C::VillageOverview` payload for a player entering a village.
    #[must_use]
    pub fn build_village_overview(&self, village_id: i64) -> Option<SettlementS2C> {
        let summary = self.village_summary(village_id)?;
        let townsfolk = self
            .townsfolk
            .iter()
            .filter(|t| t.village_id == village_id && t.alive)
            .map(|t| VillageTownspersonSummary {
                npc_id: t.npc_id,
                entity_id: t.entity_id,
                name: t.name.clone(),
                role: t.role,
                timbre: t.timbre,
                look_variant: t.look_variant,
                home_id: t.home_id,
                greeting_voice_key: t.voice_key.clone(),
            })
            .collect();
        let coach_stops = self.coach_stops(village_id);
        Some(SettlementS2C::VillageOverview {
            summary,
            townsfolk,
            coach_stops,
        })
    }

    /// Produces an on-chunk-load materialization descriptor (building footprints, road exits,
    /// and Townsfolk with verified `sounds.json` voice keys) for `village_id`.
    #[allow(clippy::too_many_lines)]
    #[must_use]
    pub fn materialize_village(&self, village_id: i64) -> Option<VillageMaterializationDescriptor> {
        let &slot = self.id_to_slot.get(&village_id)?;
        let cx = self.villages.pos_x[slot];
        let cy = self.villages.pos_y[slot];
        let cz = self.villages.pos_z[slot];
        let radius = self.villages.radius[slot];
        let size =
            VillageSize::from_u8(self.villages.size_tier[slot]).unwrap_or(VillageSize::Village);

        let mut buildings = vec![
            BuildingFootprint {
                kind: BuildingKind::BellSquare,
                origin: [cx - 3, cy, cz - 3],
                width: 7,
                depth: 7,
                facing: 0,
            },
            BuildingFootprint {
                kind: BuildingKind::QuestBoard,
                origin: [cx + 4, cy, cz - 1],
                width: 3,
                depth: 2,
                facing: 1,
            },
            BuildingFootprint {
                kind: BuildingKind::MarketStall,
                origin: [cx - 10, cy, cz - 4],
                width: 5,
                depth: 4,
                facing: 3,
            },
            BuildingFootprint {
                kind: BuildingKind::Bakery,
                origin: [cx - 12, cy, cz + 6],
                width: 8,
                depth: 7,
                facing: 2,
            },
            BuildingFootprint {
                kind: BuildingKind::Smithy,
                origin: [cx + 8, cy, cz + 5],
                width: 9,
                depth: 7,
                facing: 2,
            },
            BuildingFootprint {
                kind: BuildingKind::Tavern,
                origin: [cx - 4, cy, cz - 15],
                width: 11,
                depth: 9,
                facing: 0,
            },
            BuildingFootprint {
                kind: BuildingKind::CoachPost,
                origin: [cx + 12, cy, cz - 4],
                width: 5,
                depth: 4,
                facing: 1,
            },
        ];
        if self.villages.mill_count[slot] > 0 {
            buildings.push(BuildingFootprint {
                kind: BuildingKind::Mill,
                origin: [cx + 14, cy, cz - 14],
                width: 9,
                depth: 9,
                facing: 0,
            });
        }
        if self.villages.foundry_count[slot] > 0 {
            buildings.push(BuildingFootprint {
                kind: BuildingKind::Foundry,
                origin: [cx - 18, cy, cz - 12],
                width: 10,
                depth: 10,
                facing: 3,
            });
        }
        let cottage_count = (usize::from(self.villages.population[slot]) / 5).clamp(2, 6);
        for i in 0..cottage_count {
            let angle_idx = i as i32;
            let dx = if angle_idx % 2 == 0 { -16 - angle_idx * 2 } else { 14 + angle_idx * 2 };
            let dz = (angle_idx - 2) * 8;
            buildings.push(BuildingFootprint {
                kind: BuildingKind::Cottage,
                origin: [cx + dx, cy, cz + dz],
                width: 7,
                depth: 6,
                facing: (i % 4) as u8,
            });
        }

        let road_connections = self
            .roads
            .iter()
            .filter_map(|road| {
                let (dest_id, dest_pos) = if road.from_village_id == village_id {
                    (road.to_village_id, road.to_pos)
                } else if road.to_village_id == village_id {
                    (road.from_village_id, road.from_pos)
                } else {
                    return None;
                };
                let dest_name = self
                    .id_to_slot
                    .get(&dest_id)
                    .map_or_else(|| format!("({}, {})", dest_pos[0], dest_pos[2]), |&s| {
                        self.villages.names[s].clone()
                    });
                let dx = (dest_pos[0] - cx).clamp(-10_000, 10_000) as f32;
                let dz = (dest_pos[2] - cz).clamp(-10_000, 10_000) as f32;
                let len = dx.hypot(dz).max(1.0);
                let r = f32::from(radius);
                let exit_pos = [
                    cx + (dx / len * r).round() as i32,
                    cy,
                    cz + (dz / len * r).round() as i32,
                ];
                Some(RoadConnectionDescriptor {
                    road_id: road.road_id,
                    dest_village_id: dest_id,
                    dest_name,
                    exit_pos,
                    distance_blocks: road.distance_blocks,
                    finished: road.finished,
                })
            })
            .collect();

        let townsfolk = self
            .townsfolk
            .iter()
            .enumerate()
            .filter(|(_, t)| t.village_id == village_id && t.alive)
            .map(|(idx, t)| {
                let (greeting_voice_key, _, _) =
                    verified_greeting_voice(t.timbre, t.familiarity, 2_000);
                let (work_voice_key, _, _) = verified_role_work_voice(t.role, t.timbre);
                let (farewell_voice_key, _, _) = verified_farewell_voice(t.timbre, t.familiarity);
                let offset_x = ((idx as i32) % 5 - 2) * 3;
                let offset_z = ((idx as i32) / 5 - 1) * 3;
                MaterializedTownsperson {
                    npc_id: t.npc_id,
                    entity_id: t.entity_id,
                    name: t.name.clone(),
                    role: t.role,
                    timbre: t.timbre,
                    look_variant: t.look_variant,
                    home_id: t.home_id,
                    spawn_pos: [cx + offset_x, cy, cz + offset_z],
                    greeting_voice_key,
                    work_voice_key,
                    farewell_voice_key,
                }
            })
            .collect();

        Some(VillageMaterializationDescriptor {
            village_id,
            name: self.villages.names[slot].clone(),
            center: [cx, cy, cz],
            radius,
            size,
            buildings,
            road_connections,
            townsfolk,
        })
    }

    /// Returns materialization descriptors for any village whose footprint overlaps `(chunk_x, chunk_z)`.
    #[must_use]
    pub fn materialize_chunk_villages(
        &self,
        chunk_x: i32,
        chunk_z: i32,
    ) -> Vec<VillageMaterializationDescriptor> {
        let min_x = chunk_x * 16;
        let max_x = min_x + 15;
        let min_z = chunk_z * 16;
        let max_z = min_z + 15;
        let mut out = Vec::new();
        for slot in 0..self.villages.len() {
            let r = i32::from(self.villages.radius[slot]);
            let vx = self.villages.pos_x[slot];
            let vz = self.villages.pos_z[slot];
            if vx + r >= min_x && vx - r <= max_x && vz + r >= min_z && vz - r <= max_z
                && let Some(desc) = self.materialize_village(self.villages.ids[slot])
            {
                out.push(desc);
            }
        }
        out
    }

    // ── Interactive Market Quotes & Atomic Trade Execution ───────────────────────────────────────

    fn quote_for_slot(&self, slot: usize, good: TradeGood) -> MarketGoodQuote {
        let idx = slot * TRADE_GOOD_COUNT + good.as_index();
        let stock = self.markets.stock[idx].max(0.0);
        let keep = self.markets.keep_target[idx].max(1.0);
        let ratio = self.markets.price_mult[idx].clamp(MARKET_PRICE_LOW, MARKET_PRICE_HIGHEST);
        let unit_price = good.base_price() * ratio;
        let lot = good.default_lot_size();

        let whole_stock = stock.floor() as u32;
        let buy_lot_count = if whole_stock >= u32::from(lot) {
            lot
        } else {
            whole_stock as u16
        };
        let buy_lot_marks = if buy_lot_count > 0 {
            (f32::from(buy_lot_count) * unit_price * 1.08).ceil().max(1.0) as u32
        } else {
            0
        };

        let wants_more = stock < keep * 3.0;
        let sell_lot_count = if wants_more { lot } else { 0 };
        let sell_lot_marks = if sell_lot_count > 0 {
            (f32::from(sell_lot_count) * unit_price * 0.88).floor().max(1.0) as u32
        } else {
            0
        };

        let last_close = self.markets.last_close_ratio[idx].max(0.1);
        let trend = if ratio > last_close * 1.06 {
            1
        } else if ratio < last_close / 1.06 {
            -1
        } else {
            0
        };

        MarketGoodQuote {
            good,
            stock: whole_stock,
            keep_target: keep.round() as u32,
            unit_price_marks: unit_price,
            buy_lot_count,
            buy_lot_marks,
            sell_lot_count,
            sell_lot_marks,
            trend,
            price_ratio: ratio,
        }
    }

    /// Builds a `SettlementS2C::MarketSnapshot` listing all 23 traded goods for `village_id`.
    #[must_use]
    pub fn build_market_snapshot(
        &self,
        village_id: i64,
        player_marks: i64,
    ) -> Option<SettlementS2C> {
        let &slot = self.id_to_slot.get(&village_id)?;
        let quotes = TradeGood::ALL
            .iter()
            .copied()
            .filter(|g| g.is_traded())
            .map(|g| self.quote_for_slot(slot, g))
            .collect();
        Some(SettlementS2C::MarketSnapshot {
            village_id,
            village_name: self.villages.names[slot].clone(),
            player_marks,
            standing: self.villages.standing[slot],
            quotes,
        })
    }

    /// Atomically executes a player buy order, updating both `*player_marks` and village stock/held.
    pub fn execute_trade_buy(
        &mut self,
        village_id: i64,
        good: TradeGood,
        lots: u16,
        player_marks: &mut i64,
    ) -> SettlementS2C {
        if !good.is_traded() || lots == 0 {
            return Self::trade_rejected(
                village_id,
                good,
                true,
                *player_marks,
                0,
                "Good is not available for stall trading",
            );
        }
        let Some(&slot) = self.id_to_slot.get(&village_id) else {
            return Self::trade_rejected(village_id, good, true, *player_marks, 0, "Unknown village");
        };
        let quote = self.quote_for_slot(slot, good);
        let qty = u32::from(quote.buy_lot_count).saturating_mul(u32::from(lots));
        let total_cost = i64::from(quote.buy_lot_marks).saturating_mul(i64::from(lots));
        if qty == 0 || quote.stock < qty {
            return Self::trade_rejected(
                village_id,
                good,
                true,
                *player_marks,
                quote.stock,
                "Not enough stock in the village market",
            );
        }
        if *player_marks < total_cost {
            return Self::trade_rejected(
                village_id,
                good,
                true,
                *player_marks,
                quote.stock,
                "Not enough Guild Marks",
            );
        }

        // Atomic mutation: both wallet and smoothed market stock update together (`Market.kt::traded`).
        *player_marks -= total_cost;
        let idx = slot * TRADE_GOOD_COUNT + good.as_index();
        self.markets.stock[idx] = (self.markets.stock[idx] - qty as f32).max(0.0);
        self.markets.held[idx] = (self.markets.held[idx] - qty as f32).max(0.0);
        let target = self.markets.keep_target[idx].max(1.0);
        let denom = self.markets.held[idx].max(target * 0.01);
        let ratio = (target / denom).sqrt().clamp(MARKET_PRICE_LOW, MARKET_PRICE_HIGH);
        let freight = 1.0 + self.markets.carry_cost[idx] * self.markets.brought_share[idx];
        self.markets.price_mult[idx] = (ratio * freight).clamp(MARKET_PRICE_LOW, MARKET_PRICE_HIGHEST);
        self.villages.standing[slot] = self.villages.standing[slot].saturating_add(1);
        let new_stock = self.markets.stock[idx].floor() as u32;

        SettlementS2C::TradeResult {
            village_id,
            good,
            bought: true,
            quantity: qty,
            marks_delta: -total_cost,
            new_player_marks: *player_marks,
            new_stock,
            accepted: true,
            message: format!(
                "Bought {qty} {} for {total_cost} Guild Marks",
                good.display_name()
            ),
            sfx_cue: Some("homestead.purse".to_owned()),
        }
    }

    /// Atomically executes a player sell order, crediting `*player_marks` and replenishing market stock.
    pub fn execute_trade_sell(
        &mut self,
        village_id: i64,
        good: TradeGood,
        lots: u16,
        player_marks: &mut i64,
    ) -> SettlementS2C {
        if !good.is_traded() || lots == 0 {
            return Self::trade_rejected(
                village_id,
                good,
                false,
                *player_marks,
                0,
                "Good is not bought at stalls",
            );
        }
        let Some(&slot) = self.id_to_slot.get(&village_id) else {
            return Self::trade_rejected(
                village_id,
                good,
                false,
                *player_marks,
                0,
                "Unknown village",
            );
        };
        let quote = self.quote_for_slot(slot, good);
        let qty = u32::from(quote.sell_lot_count).saturating_mul(u32::from(lots));
        let payout = i64::from(quote.sell_lot_marks).saturating_mul(i64::from(lots));
        if qty == 0 || payout == 0 {
            return Self::trade_rejected(
                village_id,
                good,
                false,
                *player_marks,
                quote.stock,
                "Market stalls are already full of this good",
            );
        }

        *player_marks = player_marks.saturating_add(payout);
        let idx = slot * TRADE_GOOD_COUNT + good.as_index();
        self.markets.stock[idx] += qty as f32;
        self.markets.held[idx] += qty as f32;
        let target = self.markets.keep_target[idx].max(1.0);
        let denom = self.markets.held[idx].max(target * 0.01);
        let ratio = (target / denom).sqrt().clamp(MARKET_PRICE_LOW, MARKET_PRICE_HIGH);
        let freight = 1.0 + self.markets.carry_cost[idx] * self.markets.brought_share[idx];
        self.markets.price_mult[idx] = (ratio * freight).clamp(MARKET_PRICE_LOW, MARKET_PRICE_HIGHEST);
        self.villages.standing[slot] = self.villages.standing[slot].saturating_add(1);
        let new_stock = self.markets.stock[idx].floor() as u32;

        SettlementS2C::TradeResult {
            village_id,
            good,
            bought: false,
            quantity: qty,
            marks_delta: payout,
            new_player_marks: *player_marks,
            new_stock,
            accepted: true,
            message: format!(
                "Sold {qty} {} for {payout} Guild Marks",
                good.display_name()
            ),
            sfx_cue: Some("homestead.purse".to_owned()),
        }
    }

    fn trade_rejected(
        village_id: i64,
        good: TradeGood,
        bought: bool,
        player_marks: i64,
        stock: u32,
        reason: &str,
    ) -> SettlementS2C {
        SettlementS2C::TradeResult {
            village_id,
            good,
            bought,
            quantity: 0,
            marks_delta: 0,
            new_player_marks: player_marks,
            new_stock: stock,
            accepted: false,
            message: reason.to_owned(),
            sfx_cue: None,
        }
    }

    // ── Road-Coach Fast Travel (`Coaches.kt`) ────────────────────────────────────────────────────

    /// Lists all finished Trade Road coach stops departing from `from_village_id`.
    #[must_use]
    pub fn coach_stops(&self, from_village_id: i64) -> Vec<CoachStopSummary> {
        self.roads
            .iter()
            .filter(|r| r.finished)
            .filter_map(|road| {
                let (dest_id, dest_pos) = if road.from_village_id == from_village_id {
                    (road.to_village_id, road.to_pos)
                } else if road.to_village_id == from_village_id {
                    (road.from_village_id, road.from_pos)
                } else {
                    return None;
                };
                let (dest_name, discovered) = match self.id_to_slot.get(&dest_id) {
                    Some(&slot) => (self.villages.names[slot].clone(), true),
                    None => (format!("Road's End ({}, {})", dest_pos[0], dest_pos[2]), false),
                };
                let fare_marks = (road.distance_blocks / COACH_BLOCKS_PER_MARK).max(COACH_MIN_FARE);
                Some(CoachStopSummary {
                    road_id: road.road_id,
                    dest_village_id: dest_id,
                    dest_name,
                    dest_x: dest_pos[0],
                    dest_y: dest_pos[1],
                    dest_z: dest_pos[2],
                    fare_marks,
                    distance_blocks: road.distance_blocks,
                    discovered,
                })
            })
            .collect()
    }

    /// Validates coach eligibility, deducts fare atomically, and issues Co-Op follow offers.
    pub fn validate_and_ride_coach(
        &mut self,
        req: CoachRideRequest<'_>,
        player_marks: &mut i64,
        nearby_party_uuids: &[String],
        current_tick: u64,
    ) -> CoachRideOutcome {
        let reject = |msg: &str, marks: i64| CoachRideOutcome {
            travel_result: SettlementS2C::CoachTravelResult {
                accepted: false,
                dest_village_id: 0,
                dest_name: String::new(),
                dest_pos: req.origin_pos,
                fare_paid: 0,
                new_player_marks: marks,
                party_follow_offered: false,
                message: msg.to_owned(),
                sfx_cue: None,
            },
            party_offers: Vec::new(),
        };

        if !req.is_alive {
            return reject("Cannot board a coach while incapacitated", *player_marks);
        }
        if req.is_mounted {
            return reject("Dismount before boarding the coach", *player_marks);
        }
        if req.is_escorting {
            return reject("Cannot board a coach while escorting a caravan or traveller", *player_marks);
        }

        let Some(stop) = self
            .coach_stops(req.from_village_id)
            .into_iter()
            .find(|s| s.road_id == req.road_id && s.dest_x == req.dest_x && s.dest_z == req.dest_z)
        else {
            return reject("No finished Trade Road coach runs to that destination", *player_marks);
        };

        let fare = i64::from(stop.fare_marks);
        if *player_marks < fare {
            return reject(
                &format!("Coach fare requires {} Guild Marks", stop.fare_marks),
                *player_marks,
            );
        }

        *player_marks -= fare;
        let dest_pos = [stop.dest_x, stop.dest_y, stop.dest_z];
        let mut party_offers = Vec::new();
        for mate_uuid in nearby_party_uuids {
            if mate_uuid == req.player_uuid {
                continue;
            }
            self.coach_follows.insert(
                mate_uuid.clone(),
                PendingCoachFollow {
                    origin_pos: req.origin_pos,
                    dest_village_id: stop.dest_village_id,
                    dest_pos,
                    dest_name: stop.dest_name.clone(),
                    fare_marks: stop.fare_marks,
                    expires_at_tick: current_tick.saturating_add(u64::from(COACH_FOLLOW_TICKS)),
                },
            );
            party_offers.push((
                mate_uuid.clone(),
                SettlementS2C::CoachPartyOffer {
                    leader_name: req.player_name.to_owned(),
                    dest_name: stop.dest_name.clone(),
                    fare_marks: stop.fare_marks,
                    expires_ticks: COACH_FOLLOW_TICKS,
                },
            ));
        }

        CoachRideOutcome {
            travel_result: SettlementS2C::CoachTravelResult {
                accepted: true,
                dest_village_id: stop.dest_village_id,
                dest_name: stop.dest_name.clone(),
                dest_pos,
                fare_paid: stop.fare_marks,
                new_player_marks: *player_marks,
                party_follow_offered: !party_offers.is_empty(),
                message: format!("Coach arrived at {}", stop.dest_name),
                sfx_cue: Some("caravan.bells".to_owned()),
            },
            party_offers,
        }
    }

    /// Lets a nearby Co-Op party member ride after their mate on their own fare (`Coaches.kt::follow`).
    pub fn follow_party_coach(
        &mut self,
        player_uuid: &str,
        player_pos: [i32; 3],
        is_mounted: bool,
        is_escorting: bool,
        player_marks: &mut i64,
        current_tick: u64,
    ) -> SettlementS2C {
        let reject = |msg: &str, marks: i64| SettlementS2C::CoachTravelResult {
            accepted: false,
            dest_village_id: 0,
            dest_name: String::new(),
            dest_pos: player_pos,
            fare_paid: 0,
            new_player_marks: marks,
            party_follow_offered: false,
            message: msg.to_owned(),
            sfx_cue: None,
        };

        let Some(offer) = self.coach_follows.get(player_uuid).cloned() else {
            return reject("Coach already departed", *player_marks);
        };
        let dx = f64::from(player_pos[0] - offer.origin_pos[0]);
        let dz = f64::from(player_pos[2] - offer.origin_pos[2]);
        if current_tick > offer.expires_at_tick || dx.hypot(dz) > COACH_FOLLOW_RANGE {
            self.coach_follows.remove(player_uuid);
            return reject("Missed the departing coach", *player_marks);
        }
        if is_mounted {
            return reject("Dismount before boarding the coach", *player_marks);
        }
        if is_escorting {
            return reject("Cannot board a coach while escorting", *player_marks);
        }
        let fare = i64::from(offer.fare_marks);
        if *player_marks < fare {
            return reject("Not enough Guild Marks for coach fare", *player_marks);
        }

        self.coach_follows.remove(player_uuid);
        *player_marks -= fare;
        SettlementS2C::CoachTravelResult {
            accepted: true,
            dest_village_id: offer.dest_village_id,
            dest_name: offer.dest_name.clone(),
            dest_pos: offer.dest_pos,
            fare_paid: offer.fare_marks,
            new_player_marks: *player_marks,
            party_follow_offered: false,
            message: format!("Followed party coach to {}", offer.dest_name),
            sfx_cue: Some("caravan.bells".to_owned()),
        }
    }

    // ── Voiced NPC Dialogue & Co-Op Observe / Party Vote ─────────────────────────────────────────

    /// Opens an over-the-shoulder voiced dialogue session with an NPC, optionally inviting
    /// Co-Op party members as observing voters.
    pub fn open_dialogue(
        &mut self,
        leader_uuid: &str,
        village_id: i64,
        npc_entity_id: i32,
        party_observers: &[String],
        day_time_ticks: u32,
    ) -> Option<DialogueOpenOutcome> {
        let &slot = self.id_to_slot.get(&village_id)?;
        let village_name = self.villages.names[slot].clone();
        let npc = self
            .townsfolk
            .iter()
            .find(|t| t.village_id == village_id && t.entity_id == npc_entity_id && t.alive)?
            .clone();

        let session_id = self.next_session_id;
        self.next_session_id = self.next_session_id.saturating_add(1);

        let observers: Vec<String> = party_observers
            .iter()
            .filter(|u| u.as_str() != leader_uuid)
            .cloned()
            .collect();
        let party_vote_active = !observers.is_empty();

        let speaker_epithet = format!("{} of {village_name}", npc.role.display_name());
        let (greet_key, greet_text, greet_ticks) =
            verified_greeting_voice(npc.timbre, npc.familiarity, day_time_ticks);
        let choices = self.default_dialogue_choices(village_id, npc.role);
        let valid_choices: Vec<String> = choices.iter().map(|c| c.id.clone()).collect();
        let vote_deadline_ticks = if party_vote_active {
            DIALOGUE_VOTE_WINDOW_TICKS
        } else {
            0
        };

        let say = DialogueS2C::Say {
            session_id,
            serial: 1,
            lines: vec![DialogueLine {
                voice_key: greet_key.to_owned(),
                text: greet_text.to_owned(),
                detail: None,
                duration_ticks: greet_ticks,
            }],
            choices,
            closing: false,
            vote_deadline_ticks,
            vote_tallies: Vec::new(),
        };

        let session = DialogueSession {
            session_id,
            village_id,
            npc_id: npc.npc_id,
            entity_id: npc.entity_id,
            speaker_name: npc.name.clone(),
            speaker_role: npc.role,
            speaker_epithet: speaker_epithet.clone(),
            timbre: npc.timbre,
            familiarity: npc.familiarity,
            leader_uuid: leader_uuid.to_owned(),
            observers: observers.clone(),
            serial: 1,
            valid_choices,
            votes: BTreeMap::new(),
            vote_deadline_ticks,
            closed: false,
        };
        self.dialogues.insert(session_id, session);

        let mut packets = Vec::with_capacity((1 + observers.len()) * 2);
        packets.push((
            leader_uuid.to_owned(),
            DialogueS2C::Opened {
                session_id,
                entity_id: npc.entity_id,
                village_id,
                speaker_name: npc.name.clone(),
                speaker_role: npc.role,
                speaker_epithet: speaker_epithet.clone(),
                timbre: npc.timbre,
                familiarity: npc.familiarity,
                leader_uuid: leader_uuid.to_owned(),
                observer_mode: false,
                party_vote_active,
            },
        ));
        packets.push((leader_uuid.to_owned(), say.clone()));

        for obs in observers {
            packets.push((
                obs.clone(),
                DialogueS2C::Opened {
                    session_id,
                    entity_id: npc.entity_id,
                    village_id,
                    speaker_name: npc.name.clone(),
                    speaker_role: npc.role,
                    speaker_epithet: speaker_epithet.clone(),
                    timbre: npc.timbre,
                    familiarity: npc.familiarity,
                    leader_uuid: leader_uuid.to_owned(),
                    observer_mode: true,
                    party_vote_active,
                },
            ));
            packets.push((obs, say.clone()));
        }

        Some(DialogueOpenOutcome {
            session_id,
            packets,
        })
    }

    /// Joins or leaves Co-Op observer mode for an active dialogue session.
    pub fn set_dialogue_observer(
        &mut self,
        session_id: u64,
        player_uuid: &str,
        join: bool,
    ) -> Option<DialogueS2C> {
        let session = self.dialogues.get_mut(&session_id)?;
        if session.closed || session.leader_uuid == player_uuid {
            return None;
        }
        if join {
            if !session.observers.iter().any(|u| u == player_uuid) {
                session.observers.push(player_uuid.to_owned());
            }
            Some(DialogueS2C::Opened {
                session_id: session.session_id,
                entity_id: session.entity_id,
                village_id: session.village_id,
                speaker_name: session.speaker_name.clone(),
                speaker_role: session.speaker_role,
                speaker_epithet: session.speaker_epithet.clone(),
                timbre: session.timbre,
                familiarity: session.familiarity,
                leader_uuid: session.leader_uuid.clone(),
                observer_mode: true,
                party_vote_active: true,
            })
        } else {
            session.observers.retain(|u| u != player_uuid);
            session.votes.remove(player_uuid);
            Some(DialogueS2C::Closed {
                session_id,
                reason: "observer_left".to_owned(),
            })
        }
    }

    /// Casts a Co-Op party vote (or picks immediately in Solo mode). When all participants
    /// have voted, the winning choice automatically resolves and advances the dialogue.
    pub fn cast_dialogue_vote(
        &mut self,
        session_id: u64,
        serial: u32,
        player_uuid: &str,
        choice_id: &str,
    ) -> Option<DialogueActionOutcome> {
        let (is_solo, all_voted, winning_choice, participants, tallies, remaining_ticks) = {
            let session = self.dialogues.get_mut(&session_id)?;
            if session.closed || session.serial != serial {
                return None;
            }
            let is_participant = session.leader_uuid == player_uuid
                || session.observers.iter().any(|u| u == player_uuid);
            if !is_participant || !session.valid_choices.iter().any(|c| c == choice_id) {
                return None;
            }
            session
                .votes
                .insert(player_uuid.to_owned(), choice_id.to_owned());
            let total_participants = 1 + session.observers.len();
            let is_solo = session.observers.is_empty();
            let all_voted = session.votes.len() >= total_participants;
            let tallies = build_vote_tallies(&session.valid_choices, &session.votes);
            let winner = if is_solo || all_voted {
                resolve_winning_choice(&tallies, &session.votes, &session.leader_uuid)
            } else {
                None
            };
            let mut participants = Vec::with_capacity(total_participants);
            participants.push(session.leader_uuid.clone());
            participants.extend(session.observers.iter().cloned());
            (
                is_solo,
                all_voted,
                winner,
                participants,
                tallies,
                session.vote_deadline_ticks,
            )
        };

        let mut packets = Vec::new();
        if !is_solo {
            let vote_pkt = DialogueS2C::VoteUpdate {
                session_id,
                serial,
                remaining_ticks: if all_voted { 0 } else { remaining_ticks },
                vote_tallies: tallies,
                winning_choice_id: winning_choice.clone(),
            };
            for p in &participants {
                packets.push((p.clone(), vote_pkt.clone()));
            }
        }

        if let Some(winner) = winning_choice {
            let mut next = self.advance_dialogue_branch(session_id, &winner)?;
            packets.append(&mut next.packets);
            next.packets = packets;
            Some(next)
        } else {
            Some(DialogueActionOutcome {
                packets,
                open_market_village_id: None,
                open_coach_village_id: None,
            })
        }
    }

    /// Direct Solo pick (or leader tie-break resolution) on an active dialogue branch.
    pub fn pick_dialogue_choice(
        &mut self,
        session_id: u64,
        serial: u32,
        player_uuid: &str,
        choice_id: &str,
    ) -> Option<DialogueActionOutcome> {
        let is_party = {
            let session = self.dialogues.get(&session_id)?;
            if session.closed || session.serial != serial {
                return None;
            }
            !session.observers.is_empty()
        };
        if is_party {
            return self.cast_dialogue_vote(session_id, serial, player_uuid, choice_id);
        }
        let is_leader = self
            .dialogues
            .get(&session_id)
            .is_some_and(|s| s.leader_uuid == player_uuid && s.valid_choices.iter().any(|c| c == choice_id));
        if !is_leader {
            return None;
        }
        self.advance_dialogue_branch(session_id, choice_id)
    }

    /// Closes an active dialogue session and notifies all participants.
    pub fn close_dialogue(&mut self, session_id: u64, reason: &str) -> Vec<(String, DialogueS2C)> {
        let Some(session) = self.dialogues.remove(&session_id) else {
            return Vec::new();
        };
        let pkt = DialogueS2C::Closed {
            session_id,
            reason: reason.to_owned(),
        };
        let mut out = Vec::with_capacity(1 + session.observers.len());
        out.push((session.leader_uuid, pkt.clone()));
        for obs in session.observers {
            out.push((obs, pkt.clone()));
        }
        out
    }

    fn default_dialogue_choices(&self, village_id: i64, role: TownRole) -> Vec<DialogueChoice> {
        let mut choices = vec![
            DialogueChoice {
                id: "ask_work".to_owned(),
                label: "How goes your work?".to_owned(),
                detail: None,
                disabled: false,
            },
            DialogueChoice {
                id: "ask_market".to_owned(),
                label: "How are prices at the market?".to_owned(),
                detail: None,
                disabled: false,
            },
            DialogueChoice {
                id: "ask_town".to_owned(),
                label: "Any news around the village?".to_owned(),
                detail: None,
                disabled: false,
            },
        ];
        if matches!(
            role,
            TownRole::Merchant | TownRole::Baker | TownRole::Smith | TownRole::Innkeeper
        ) {
            choices.push(DialogueChoice {
                id: "open_trade".to_owned(),
                label: "Let's trade.".to_owned(),
                detail: Some("Market".to_owned()),
                disabled: false,
            });
        }
        if !self.coach_stops(village_id).is_empty() {
            choices.push(DialogueChoice {
                id: "ask_roads".to_owned(),
                label: "Where do the road coaches run?".to_owned(),
                detail: Some("Coach".to_owned()),
                disabled: false,
            });
        }
        choices.push(DialogueChoice {
            id: "bye".to_owned(),
            label: "Farewell.".to_owned(),
            detail: None,
            disabled: false,
        });
        choices
    }

    #[allow(clippy::too_many_lines)]
    fn advance_dialogue_branch(
        &mut self,
        session_id: u64,
        choice_id: &str,
    ) -> Option<DialogueActionOutcome> {
        let (village_id, npc_id, role, timbre, familiarity, participants, next_serial, party_active) = {
            let session = self.dialogues.get_mut(&session_id)?;
            session.serial = session.serial.saturating_add(1);
            session.votes.clear();
            let mut participants = Vec::with_capacity(1 + session.observers.len());
            participants.push(session.leader_uuid.clone());
            participants.extend(session.observers.iter().cloned());
            (
                session.village_id,
                session.npc_id,
                session.speaker_role,
                session.timbre,
                session.familiarity,
                participants,
                session.serial,
                !session.observers.is_empty(),
            )
        };

        // Speaking improves familiarity from Stranger -> Knows.
        if let Some(npc) = self.townsfolk.iter_mut().find(|t| t.npc_id == npc_id)
            && matches!(npc.familiarity, DialogueFamiliarity::Stranger | DialogueFamiliarity::HeardOf)
        {
            npc.familiarity = DialogueFamiliarity::Knows;
        }

        let slot = self.id_to_slot.get(&village_id).copied();
        let (mill_broken, avg_ratio, has_festival, has_siege, has_homestead) = slot.map_or(
            (false, 1.0, false, false, false),
            |s| {
                let base = s * TRADE_GOOD_COUNT;
                let avg = (self.markets.price_mult[base + TradeGood::Bread.as_index()]
                    + self.markets.price_mult[base + TradeGood::Iron.as_index()]
                    + self.markets.price_mult[base + TradeGood::Wheat.as_index()])
                    / 3.0;
                let h_flag = self.homesteads.village_slot.contains(&(s as i32));
                (
                    self.villages.mill_state[s] == MillWorkState::Broken as u8,
                    avg,
                    self.villages.festival_active[s] != 0,
                    self.villages.siege_phase[s] == SiegePhase::Active as u8,
                    h_flag,
                )
            },
        );

        let mut open_market_village_id = None;
        let mut open_coach_village_id = None;
        let mut closing = false;
        let (voice_key, text, duration_ticks, detail) = match choice_id {
            "ask_work" => {
                let (k, t, d) = verified_role_work_voice(role, timbre);
                (k, t, d, None)
            }
            "ask_market" => {
                let (k, t, d) = verified_market_voice(timbre, mill_broken, avg_ratio);
                (
                    k,
                    t,
                    d,
                    Some(format!("Local price index: {avg_ratio:.2}x base")),
                )
            }
            "ask_town" => {
                if has_homestead && !has_siege && !has_festival {
                    let (k, t, d) = verified_homestead_voice(timbre);
                    (k, t, d, None)
                } else {
                    let (k, t, d) = verified_town_voice(timbre, has_festival, has_siege);
                    (k, t, d, None)
                }
            }
            "open_trade" => {
                open_market_village_id = Some(village_id);
                let (k, t, d) = verified_trade_voice(timbre);
                (k, t, d, Some("Opening market ledger".to_owned()))
            }
            "ask_roads" => {
                open_coach_village_id = Some(village_id);
                let stop_count = self.coach_stops(village_id).len();
                let (k, t, d) = verified_town_voice(timbre, false, false);
                (
                    k,
                    t,
                    d,
                    Some(format!("{stop_count} Trade Road coach route(s) available")),
                )
            }
            _ => {
                closing = true;
                let (k, t, d) = verified_farewell_voice(timbre, familiarity);
                (k, t, d, None)
            }
        };

        let next_choices = if closing {
            Vec::new()
        } else {
            self.default_dialogue_choices(village_id, role)
        };

        if closing {
            if let Some(session) = self.dialogues.get_mut(&session_id) {
                session.closed = true;
            }
            self.dialogues.remove(&session_id);
        } else if let Some(session) = self.dialogues.get_mut(&session_id) {
            session.valid_choices = next_choices.iter().map(|c| c.id.clone()).collect();
        }

        let say = DialogueS2C::Say {
            session_id,
            serial: next_serial,
            lines: vec![DialogueLine {
                voice_key: voice_key.to_owned(),
                text: text.to_owned(),
                detail,
                duration_ticks,
            }],
            choices: next_choices,
            closing,
            vote_deadline_ticks: if !closing && party_active {
                DIALOGUE_VOTE_WINDOW_TICKS
            } else {
                0
            },
            vote_tallies: Vec::new(),
        };

        let packets = participants
            .into_iter()
            .map(|p| (p, say.clone()))
            .collect();
        Some(DialogueActionOutcome {
            packets,
            open_market_village_id,
            open_coach_village_id,
        })
    }

    // ── Festivals, Sieges & Homesteads Controls ──────────────────────────────────────────────────

    /// Starts a Grand Festival or Weekly Market Day in `village_id`.
    pub fn start_festival(
        &mut self,
        village_id: i64,
        kind: FestivalKind,
        is_market_day: bool,
        current_day: i64,
        duration_days: i64,
    ) -> Option<SettlementS2C> {
        let &slot = self.id_to_slot.get(&village_id)?;
        let span = duration_days.max(1);
        self.villages.festival_active[slot] = 1;
        self.villages.festival_kind[slot] = kind as u8;
        self.villages.festival_market_day[slot] = u8::from(is_market_day);
        self.villages.festival_start_day[slot] = current_day;
        self.villages.festival_end_day[slot] = current_day + span - 1;
        self.villages.festival_bonus_pct[slot] = FESTIVAL_PAY_BONUS_PCT;
        self.villages.morale[slot] = (self.villages.morale[slot] + 10.0).min(100.0);

        let music_cue = if is_market_day {
            "village.pedlar_bell".to_owned()
        } else {
            kind.music_cue().to_owned()
        };
        let village_name = self.villages.names[slot].clone();
        let banner_message = if is_market_day {
            format!("Market Day in {village_name} — +{FESTIVAL_PAY_BONUS_PCT}% contract pay!")
        } else {
            format!(
                "{} has begun in {village_name} — +{FESTIVAL_PAY_BONUS_PCT}% contract pay!",
                kind.title()
            )
        };
        Some(SettlementS2C::FestivalUpdate {
            village_id,
            village_name,
            festival: Some(ActiveFestivalSummary {
                kind,
                market_day: is_market_day,
                days_remaining: span.min(255) as u8,
                contract_bonus_pct: FESTIVAL_PAY_BONUS_PCT,
                music_cue: music_cue.clone(),
            }),
            banner_message,
            sfx_cue: Some(music_cue),
        })
    }

    /// Launches a nocturnal village siege wave encounter (`Sieges.kt`).
    pub fn start_siege(
        &mut self,
        village_id: i64,
        total_waves: u8,
        threat_level: f32,
        current_tick: u64,
        current_day: i64,
    ) -> Option<SettlementS2C> {
        let &slot = self.id_to_slot.get(&village_id)?;
        if self.villages.siege_phase[slot] == SiegePhase::Active as u8 {
            return None;
        }
        let siege_id = self.next_siege_id;
        self.next_siege_id = self.next_siege_id.saturating_add(1);
        let waves = total_waves.clamp(1, 5);
        let walled = self.villages.advance_index[slot] >= 4;
        let base_count = 6_u16 + u16::from(self.villages.size_tier[slot]) * 2;
        let hostiles = if walled { base_count * 3 / 4 } else { base_count };
        let ends_at = current_tick.saturating_add(6_000);

        self.villages.siege_id[slot] = siege_id;
        self.villages.siege_phase[slot] = SiegePhase::Active as u8;
        self.villages.siege_wave[slot] = 1;
        self.villages.siege_total_waves[slot] = waves;
        self.villages.siege_hostiles[slot] = hostiles;
        self.villages.siege_villagers_lost[slot] = 0;
        self.villages.siege_threat[slot] = threat_level.max(0.5);
        self.villages.siege_ends_at_tick[slot] = ends_at;
        self.villages.last_siege_day[slot] = current_day;

        let village_name = self.villages.names[slot].clone();
        Some(SettlementS2C::SiegeUpdate {
            village_id,
            village_name: village_name.clone(),
            siege: ActiveSiegeSummary {
                siege_id,
                phase: SiegePhase::Active,
                wave: 1,
                total_waves: waves,
                hostiles_remaining: hostiles,
                villagers_lost: 0,
                villagers_lost_limit: SIEGE_VILLAGERS_LOST_LIMIT,
                threat_level: self.villages.siege_threat[slot],
                ticks_until_dawn: 6_000,
            },
            banner_message: format!("A horde marches on {village_name}! Wave 1 of {waves}"),
            sfx_cue: Some("works.horn".to_owned()),
        })
    }

    /// Reports live player defense kills or villager losses during an active siege.
    pub fn report_siege_combat(
        &mut self,
        village_id: i64,
        hostiles_slain: u16,
        villagers_lost_delta: u8,
        current_tick: u64,
    ) -> Option<SettlementS2C> {
        let &slot = self.id_to_slot.get(&village_id)?;
        if self.villages.siege_phase[slot] != SiegePhase::Active as u8 {
            return None;
        }
        self.villages.siege_hostiles[slot] =
            self.villages.siege_hostiles[slot].saturating_sub(hostiles_slain);
        self.villages.siege_villagers_lost[slot] = self.villages.siege_villagers_lost[slot]
            .saturating_add(villagers_lost_delta)
            .min(SIEGE_VILLAGERS_LOST_LIMIT);

        let village_name = self.villages.names[slot].clone();
        let (banner_message, sfx_cue) =
            if self.villages.siege_villagers_lost[slot] >= SIEGE_VILLAGERS_LOST_LIMIT {
                self.villages.siege_phase[slot] = SiegePhase::Lost as u8;
                self.villages.standing[slot] -= 10;
                self.villages.prosperity[slot] = (self.villages.prosperity[slot] - 6.0).max(5.0);
                (
                    format!("{village_name} fell to the horde!"),
                    Some("village.door_bolt".to_owned()),
                )
            } else if self.villages.siege_hostiles[slot] == 0 {
                if self.villages.siege_wave[slot] < self.villages.siege_total_waves[slot] {
                    self.villages.siege_wave[slot] += 1;
                    let walled = self.villages.advance_index[slot] >= 4;
                    let base_count = 5_u16
                        + u16::from(self.villages.size_tier[slot]) * 2
                        + u16::from(self.villages.siege_wave[slot]);
                    self.villages.siege_hostiles[slot] =
                        if walled { base_count * 3 / 4 } else { base_count };
                    (
                        format!(
                            "Wave {} of {} approaches {village_name}!",
                            self.villages.siege_wave[slot], self.villages.siege_total_waves[slot]
                        ),
                        Some("works.horn".to_owned()),
                    )
                } else {
                    self.villages.siege_phase[slot] = SiegePhase::Won as u8;
                    self.villages.standing[slot] += 10;
                    self.villages.morale[slot] = (self.villages.morale[slot] + 10.0).min(100.0);
                    (
                        format!("{village_name} held off the siege!"),
                        Some("village.cheer".to_owned()),
                    )
                }
            } else {
                (
                    format!(
                        "{village_name} under siege — {} raiders remain",
                        self.villages.siege_hostiles[slot]
                    ),
                    None,
                )
            };

        let phase =
            SiegePhase::from_u8(self.villages.siege_phase[slot]).unwrap_or(SiegePhase::None);
        let ticks_until_dawn = self.villages.siege_ends_at_tick[slot]
            .saturating_sub(current_tick)
            .min(u64::from(u32::MAX)) as u32;

        Some(SettlementS2C::SiegeUpdate {
            village_id,
            village_name,
            siege: ActiveSiegeSummary {
                siege_id: self.villages.siege_id[slot],
                phase,
                wave: self.villages.siege_wave[slot],
                total_waves: self.villages.siege_total_waves[slot],
                hostiles_remaining: self.villages.siege_hostiles[slot],
                villagers_lost: self.villages.siege_villagers_lost[slot],
                villagers_lost_limit: SIEGE_VILLAGERS_LOST_LIMIT,
                threat_level: self.villages.siege_threat[slot],
                ticks_until_dawn,
            },
            banner_message,
            sfx_cue,
        })
    }

    /// Claims a new player homestead (`120` Guild Marks charter fee; `Homestead.kt`).
    #[allow(clippy::too_many_arguments)]
    pub fn claim_homestead(
        &mut self,
        owner_uuid: &str,
        village_id: Option<i64>,
        x: i32,
        y: i32,
        z: i32,
        facing: u8,
        player_marks: &mut i64,
    ) -> SettlementS2C {
        let cost = i64::from(HOMESTEAD_CHARTER_MARKS);
        if *player_marks < cost {
            return SettlementS2C::HomesteadUpdate {
                homestead: HomesteadSummary {
                    homestead_id: 0,
                    owner_uuid: owner_uuid.to_owned(),
                    village_id,
                    x,
                    y,
                    z,
                    tier: HomesteadTier::Staked,
                    target_tier: HomesteadTier::Staked,
                    build_progress_pct: 0,
                    upkeep_marks_per_day: 0,
                    supply_units: 0,
                },
                accepted: false,
                message: format!("Homestead charter requires {HOMESTEAD_CHARTER_MARKS} Guild Marks"),
                sfx_cue: None,
            };
        }
        *player_marks -= cost;
        let id = self.next_homestead_id;
        self.next_homestead_id = self.next_homestead_id.saturating_add(1);
        let v_slot = village_id
            .and_then(|vid| self.id_to_slot.get(&vid).copied())
            .map_or(-1, |s| s as i32);

        self.homesteads.ids.push(id);
        self.homesteads.owner_uuids.push(owner_uuid.to_owned());
        self.homesteads.village_slot.push(v_slot);
        self.homesteads.village_ids.push(village_id);
        self.homesteads.pos_x.push(x);
        self.homesteads.pos_y.push(y);
        self.homesteads.pos_z.push(z);
        self.homesteads.facing.push(facing % 4);
        self.homesteads.tier.push(HomesteadTier::Staked as u8);
        self.homesteads.target_tier.push(HomesteadTier::Staked as u8);
        self.homesteads.build_work.push(0.0);
        self.homesteads.build_work_required.push(0.0);
        self.homesteads.supply_units.push(0);
        self.homesteads.upkeep_marks_per_day.push(0);
        self.homesteads.upkeep_due_marks.push(0);
        self.homesteads.last_upkeep_day.push(0);

        let idx = self.homesteads.len() - 1;
        SettlementS2C::HomesteadUpdate {
            homestead: self.homestead_summary_at(idx),
            accepted: true,
            message: "Homestead charter staked".to_owned(),
            sfx_cue: Some("homestead.claim".to_owned()),
        }
    }

    /// Commissions the next sequential upgrade tier on an owned homestead (`HomesteadTiers`).
    pub fn upgrade_homestead(
        &mut self,
        owner_uuid: &str,
        homestead_id: i64,
        target_tier: HomesteadTier,
        player_marks: &mut i64,
    ) -> SettlementS2C {
        let Some(idx) = self
            .homesteads
            .ids
            .iter()
            .position(|&id| id == homestead_id)
        else {
            return SettlementS2C::HomesteadUpdate {
                homestead: HomesteadSummary {
                    homestead_id,
                    owner_uuid: owner_uuid.to_owned(),
                    village_id: None,
                    x: 0,
                    y: 0,
                    z: 0,
                    tier: HomesteadTier::Staked,
                    target_tier: HomesteadTier::Staked,
                    build_progress_pct: 0,
                    upkeep_marks_per_day: 0,
                    supply_units: 0,
                },
                accepted: false,
                message: "Homestead not found".to_owned(),
                sfx_cue: None,
            };
        };
        let current = HomesteadTier::from_u8(self.homesteads.tier[idx])
            .unwrap_or(HomesteadTier::Staked);
        if self.homesteads.owner_uuids[idx] != owner_uuid {
            return SettlementS2C::HomesteadUpdate {
                homestead: self.homestead_summary_at(idx),
                accepted: false,
                message: "Only the charter holder may commission upgrades".to_owned(),
                sfx_cue: None,
            };
        }
        if self.homesteads.tier[idx] != self.homesteads.target_tier[idx] {
            return SettlementS2C::HomesteadUpdate {
                homestead: self.homestead_summary_at(idx),
                accepted: false,
                message: "A homestead upgrade is already under construction".to_owned(),
                sfx_cue: None,
            };
        }
        if current.next_tier() != Some(target_tier) {
            return SettlementS2C::HomesteadUpdate {
                homestead: self.homestead_summary_at(idx),
                accepted: false,
                message: "Homestead upgrades must proceed one tier at a time".to_owned(),
                sfx_cue: None,
            };
        }
        let cost = i64::from(target_tier.marks_cost());
        if *player_marks < cost {
            return SettlementS2C::HomesteadUpdate {
                homestead: self.homestead_summary_at(idx),
                accepted: false,
                message: format!(
                    "{} upgrade requires {} Guild Marks",
                    target_tier.display_name(),
                    target_tier.marks_cost()
                ),
                sfx_cue: None,
            };
        }
        *player_marks -= cost;
        self.homesteads.target_tier[idx] = target_tier as u8;
        self.homesteads.build_work[idx] = 0.0;
        self.homesteads.build_work_required[idx] =
            target_tier.build_days() * HOMESTEAD_WORKDAY_TICKS;
        SettlementS2C::HomesteadUpdate {
            homestead: self.homestead_summary_at(idx),
            accepted: true,
            message: format!("{} commissioned", target_tier.display_name()),
            sfx_cue: Some("homestead.hammer".to_owned()),
        }
    }

    /// Deposits timber/stone supply units into a homestead's supply crate.
    pub fn supply_homestead(
        &mut self,
        owner_uuid: &str,
        homestead_id: i64,
        supply_units: u32,
    ) -> Option<SettlementS2C> {
        let idx = self
            .homesteads
            .ids
            .iter()
            .position(|&id| id == homestead_id)?;
        if self.homesteads.owner_uuids[idx] != owner_uuid {
            return Some(SettlementS2C::HomesteadUpdate {
                homestead: self.homestead_summary_at(idx),
                accepted: false,
                message: "Only the owner may stock this supply crate".to_owned(),
                sfx_cue: None,
            });
        }
        if supply_units == 0 {
            return Some(SettlementS2C::HomesteadUpdate {
                homestead: self.homestead_summary_at(idx),
                accepted: false,
                message: "Supply deposit must be greater than zero".to_owned(),
                sfx_cue: None,
            });
        }
        self.homesteads.supply_units[idx] =
            self.homesteads.supply_units[idx].saturating_add(supply_units);
        Some(SettlementS2C::HomesteadUpdate {
            homestead: self.homestead_summary_at(idx),
            accepted: true,
            message: format!("Added {supply_units} supply units to homestead crate"),
            sfx_cue: Some("homestead.carter.wheels".to_owned()),
        })
    }

    fn homestead_summary_at(&self, idx: usize) -> HomesteadSummary {
        let tier = HomesteadTier::from_u8(self.homesteads.tier[idx])
            .unwrap_or(HomesteadTier::Staked);
        let target_tier = HomesteadTier::from_u8(self.homesteads.target_tier[idx])
            .unwrap_or(tier);
        let progress_pct = if tier == target_tier || self.homesteads.build_work_required[idx] <= 0.0
        {
            100
        } else {
            ((self.homesteads.build_work[idx] / self.homesteads.build_work_required[idx]) * 100.0)
                .clamp(0.0, 100.0) as u8
        };
        HomesteadSummary {
            homestead_id: self.homesteads.ids[idx],
            owner_uuid: self.homesteads.owner_uuids[idx].clone(),
            village_id: self.homesteads.village_ids[idx],
            x: self.homesteads.pos_x[idx],
            y: self.homesteads.pos_y[idx],
            z: self.homesteads.pos_z[idx],
            tier,
            target_tier,
            build_progress_pct: progress_pct,
            upkeep_marks_per_day: self.homesteads.upkeep_marks_per_day[idx],
            supply_units: self.homesteads.supply_units[idx],
        }
    }

    // ── SQLite Persistence (`MIGRATION_V0004_SQL` 8-table Save & Load) ───────────────────────────

    /// Applies the idempotent `V0004` Slice D3 schema DDL directly to `conn`.
    pub fn init_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
        conn.execute_batch(MIGRATION_V0004_SQL)
    }

    /// Persists the entire Living World state atomically into `chronicle.sqlite` (`V0004` tables).
    #[allow(clippy::too_many_lines)]
    pub fn save_to_db(&self, conn: &mut Connection) -> Result<(), rusqlite::Error> {
        let now = unix_now_secs();
        let tx = conn.transaction()?;

        {
            let mut stmt = tx.prepare(
                "INSERT INTO villages (
                    village_id, name, x, y, z, radius, size_tier, live_state, advance_index,
                    prosperity, population, morale, standing, mill_count, foundry_count,
                    mill_state, mill_broken_until_hour, market_day_offset, last_sim_hour, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)
                 ON CONFLICT(village_id) DO UPDATE SET
                    name = excluded.name, x = excluded.x, y = excluded.y, z = excluded.z,
                    radius = excluded.radius, size_tier = excluded.size_tier,
                    live_state = excluded.live_state, advance_index = excluded.advance_index,
                    prosperity = excluded.prosperity, population = excluded.population,
                    morale = excluded.morale, standing = excluded.standing,
                    mill_count = excluded.mill_count, foundry_count = excluded.foundry_count,
                    mill_state = excluded.mill_state,
                    mill_broken_until_hour = excluded.mill_broken_until_hour,
                    market_day_offset = excluded.market_day_offset,
                    last_sim_hour = excluded.last_sim_hour, updated_at = excluded.updated_at",
            )?;
            for s in 0..self.villages.len() {
                stmt.execute(params![
                    self.villages.ids[s],
                    &self.villages.names[s],
                    self.villages.pos_x[s],
                    self.villages.pos_y[s],
                    self.villages.pos_z[s],
                    i64::from(self.villages.radius[s]),
                    i64::from(self.villages.size_tier[s]),
                    i64::from(self.villages.live_state[s]),
                    i64::from(self.villages.advance_index[s]),
                    f64::from(self.villages.prosperity[s]),
                    i64::from(self.villages.population[s]),
                    f64::from(self.villages.morale[s]),
                    i64::from(self.villages.standing[s]),
                    i64::from(self.villages.mill_count[s]),
                    i64::from(self.villages.foundry_count[s]),
                    i64::from(self.villages.mill_state[s]),
                    self.villages.mill_broken_until_hour[s],
                    i64::from(self.villages.market_day_offset[s]),
                    self.villages.last_sim_hour[s],
                    now,
                ])?;
            }
        }

        {
            let mut stmt = tx.prepare(
                "INSERT INTO townsfolk (
                    npc_id, village_id, entity_id, name, role, timbre, look_variant,
                    home_id, familiarity, voice_key, alive, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(npc_id) DO UPDATE SET
                    village_id = excluded.village_id, entity_id = excluded.entity_id,
                    name = excluded.name, role = excluded.role, timbre = excluded.timbre,
                    look_variant = excluded.look_variant, home_id = excluded.home_id,
                    familiarity = excluded.familiarity, voice_key = excluded.voice_key,
                    alive = excluded.alive, updated_at = excluded.updated_at",
            )?;
            for t in &self.townsfolk {
                stmt.execute(params![
                    t.npc_id,
                    t.village_id,
                    t.entity_id,
                    &t.name,
                    i64::from(t.role as u8),
                    i64::from(t.timbre as u8),
                    i64::from(t.look_variant),
                    t.home_id,
                    i64::from(t.familiarity as u8),
                    &t.voice_key,
                    i64::from(t.alive),
                    now,
                ])?;
            }
        }

        {
            let mut stmt = tx.prepare(
                "INSERT INTO village_markets (
                    village_id, good_id, stock, held, keep_target, carry_cost,
                    brought_share, last_close_ratio, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(village_id, good_id) DO UPDATE SET
                    stock = excluded.stock, held = excluded.held,
                    keep_target = excluded.keep_target, carry_cost = excluded.carry_cost,
                    brought_share = excluded.brought_share,
                    last_close_ratio = excluded.last_close_ratio, updated_at = excluded.updated_at",
            )?;
            for s in 0..self.villages.len() {
                let vid = self.villages.ids[s];
                let base = s * TRADE_GOOD_COUNT;
                for (g, &good) in TradeGood::ALL.iter().enumerate() {
                    let idx = base + g;
                    stmt.execute(params![
                        vid,
                        good.id(),
                        f64::from(self.markets.stock[idx]),
                        f64::from(self.markets.held[idx]),
                        f64::from(self.markets.keep_target[idx]),
                        f64::from(self.markets.carry_cost[idx]),
                        f64::from(self.markets.brought_share[idx]),
                        f64::from(self.markets.last_close_ratio[idx]),
                        now,
                    ])?;
                }
            }
        }

        {
            let mut stmt = tx.prepare(
                "INSERT INTO road_routes (
                    road_id, from_village_id, to_village_id, from_x, from_y, from_z,
                    to_x, to_y, to_z, distance_blocks, finished, peril, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                 ON CONFLICT(road_id) DO UPDATE SET
                    from_village_id = excluded.from_village_id,
                    to_village_id = excluded.to_village_id,
                    from_x = excluded.from_x, from_y = excluded.from_y, from_z = excluded.from_z,
                    to_x = excluded.to_x, to_y = excluded.to_y, to_z = excluded.to_z,
                    distance_blocks = excluded.distance_blocks, finished = excluded.finished,
                    peril = excluded.peril, updated_at = excluded.updated_at",
            )?;
            for r in &self.roads {
                stmt.execute(params![
                    i64::from(r.road_id),
                    r.from_village_id,
                    r.to_village_id,
                    r.from_pos[0],
                    r.from_pos[1],
                    r.from_pos[2],
                    r.to_pos[0],
                    r.to_pos[1],
                    r.to_pos[2],
                    i64::from(r.distance_blocks),
                    i64::from(r.finished),
                    f64::from(r.peril),
                    now,
                ])?;
            }
        }

        {
            let mut stmt = tx.prepare(
                "INSERT INTO caravans (
                    caravan_id, origin_village_id, dest_village_id, road_id, phase, progress,
                    speed_per_tick, good_idx, cargo_units, guards, waylaid, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(caravan_id) DO UPDATE SET
                    origin_village_id = excluded.origin_village_id,
                    dest_village_id = excluded.dest_village_id, road_id = excluded.road_id,
                    phase = excluded.phase, progress = excluded.progress,
                    speed_per_tick = excluded.speed_per_tick, good_idx = excluded.good_idx,
                    cargo_units = excluded.cargo_units, guards = excluded.guards,
                    waylaid = excluded.waylaid, updated_at = excluded.updated_at",
            )?;
            for c in 0..self.caravans.len() {
                stmt.execute(params![
                    self.caravans.ids[c] as i64,
                    self.caravans.origin_village_id[c],
                    self.caravans.dest_village_id[c],
                    i64::from(self.caravans.road_id[c]),
                    i64::from(self.caravans.phase[c]),
                    f64::from(self.caravans.progress[c]),
                    f64::from(self.caravans.speed_per_tick[c]),
                    i64::from(self.caravans.good_idx[c]),
                    i64::from(self.caravans.cargo_units[c]),
                    i64::from(self.caravans.guards[c]),
                    i64::from(self.caravans.waylaid[c]),
                    now,
                ])?;
            }
        }

        {
            let mut stmt = tx.prepare(
                "INSERT INTO homesteads (
                    homestead_id, owner_uuid, village_id, x, y, z, facing, tier, target_tier,
                    build_work, build_work_required, supply_units, upkeep_marks_per_day,
                    upkeep_due_marks, last_upkeep_day, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
                 ON CONFLICT(homestead_id) DO UPDATE SET
                    owner_uuid = excluded.owner_uuid, village_id = excluded.village_id,
                    x = excluded.x, y = excluded.y, z = excluded.z, facing = excluded.facing,
                    tier = excluded.tier, target_tier = excluded.target_tier,
                    build_work = excluded.build_work,
                    build_work_required = excluded.build_work_required,
                    supply_units = excluded.supply_units,
                    upkeep_marks_per_day = excluded.upkeep_marks_per_day,
                    upkeep_due_marks = excluded.upkeep_due_marks,
                    last_upkeep_day = excluded.last_upkeep_day, updated_at = excluded.updated_at",
            )?;
            for h in 0..self.homesteads.len() {
                stmt.execute(params![
                    self.homesteads.ids[h],
                    &self.homesteads.owner_uuids[h],
                    self.homesteads.village_ids[h],
                    self.homesteads.pos_x[h],
                    self.homesteads.pos_y[h],
                    self.homesteads.pos_z[h],
                    i64::from(self.homesteads.facing[h]),
                    i64::from(self.homesteads.tier[h]),
                    i64::from(self.homesteads.target_tier[h]),
                    f64::from(self.homesteads.build_work[h]),
                    f64::from(self.homesteads.build_work_required[h]),
                    i64::from(self.homesteads.supply_units[h]),
                    i64::from(self.homesteads.upkeep_marks_per_day[h]),
                    i64::from(self.homesteads.upkeep_due_marks[h]),
                    self.homesteads.last_upkeep_day[h],
                    now,
                ])?;
            }
        }

        {
            let mut stmt = tx.prepare(
                "INSERT INTO village_festivals (
                    village_id, festival_kind, is_market_day, start_day, end_day,
                    contract_bonus_pct, active, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(village_id) DO UPDATE SET
                    festival_kind = excluded.festival_kind,
                    is_market_day = excluded.is_market_day,
                    start_day = excluded.start_day, end_day = excluded.end_day,
                    contract_bonus_pct = excluded.contract_bonus_pct,
                    active = excluded.active, updated_at = excluded.updated_at",
            )?;
            for s in 0..self.villages.len() {
                stmt.execute(params![
                    self.villages.ids[s],
                    i64::from(self.villages.festival_kind[s]),
                    i64::from(self.villages.festival_market_day[s]),
                    self.villages.festival_start_day[s],
                    self.villages.festival_end_day[s],
                    i64::from(self.villages.festival_bonus_pct[s]),
                    i64::from(self.villages.festival_active[s]),
                    now,
                ])?;
            }
        }

        {
            let mut stmt = tx.prepare(
                "INSERT INTO village_sieges (
                    siege_id, village_id, phase, wave, total_waves, hostiles_remaining,
                    villagers_lost, threat_level, ends_at_tick, last_siege_day, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(siege_id) DO UPDATE SET
                    village_id = excluded.village_id, phase = excluded.phase,
                    wave = excluded.wave, total_waves = excluded.total_waves,
                    hostiles_remaining = excluded.hostiles_remaining,
                    villagers_lost = excluded.villagers_lost,
                    threat_level = excluded.threat_level, ends_at_tick = excluded.ends_at_tick,
                    last_siege_day = excluded.last_siege_day, updated_at = excluded.updated_at",
            )?;
            for s in 0..self.villages.len() {
                if self.villages.siege_id[s] == 0 {
                    continue;
                }
                stmt.execute(params![
                    i64::from(self.villages.siege_id[s]),
                    self.villages.ids[s],
                    i64::from(self.villages.siege_phase[s]),
                    i64::from(self.villages.siege_wave[s]),
                    i64::from(self.villages.siege_total_waves[s]),
                    i64::from(self.villages.siege_hostiles[s]),
                    i64::from(self.villages.siege_villagers_lost[s]),
                    f64::from(self.villages.siege_threat[s]),
                    self.villages.siege_ends_at_tick[s] as i64,
                    self.villages.last_siege_day[s],
                    now,
                ])?;
            }
        }

        tx.commit()?;
        Ok(())
    }

    /// Loads a full [`LivingWorldEngine`] from `chronicle.sqlite` (`V0004` tables).
    #[allow(clippy::too_many_lines)]
    pub fn load_from_db(conn: &Connection) -> Result<Self, rusqlite::Error> {
        let mut engine = Self::new();

        {
            let mut stmt = conn.prepare(
                "SELECT village_id, name, x, y, z, radius, size_tier, live_state, advance_index,
                        prosperity, population, morale, standing, mill_count, foundry_count,
                        mill_state, mill_broken_until_hour, market_day_offset, last_sim_hour
                 FROM villages ORDER BY village_id ASC",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let vid: i64 = r.get(0)?;
                let name: String = r.get(1)?;
                let x: i32 = r.get(2)?;
                let y: i32 = r.get(3)?;
                let z: i32 = r.get(4)?;
                let radius = r.get::<_, i64>(5)? as u16;
                let size_tier = r.get::<_, i64>(6)? as u8;
                let live_state = r.get::<_, i64>(7)? as u8;
                let advance_index = r.get::<_, i64>(8)? as u8;
                let prosperity = r.get::<_, f64>(9)? as f32;
                let population = r.get::<_, i64>(10)? as u16;
                let morale = r.get::<_, f64>(11)? as f32;
                let standing = r.get::<_, i64>(12)? as i32;
                let mill_count = r.get::<_, i64>(13)? as u8;
                let foundry_count = r.get::<_, i64>(14)? as u8;
                let mill_state = r.get::<_, i64>(15)? as u8;
                let mill_broken_until_hour: i64 = r.get(16)?;
                let market_day_offset = r.get::<_, i64>(17)? as u8;
                let last_sim_hour: i64 = r.get(18)?;

                let _ = engine.add_village(
                    Some(vid),
                    x,
                    y,
                    z,
                    radius,
                    advance_index,
                    population,
                    mill_count,
                    foundry_count,
                );
                if let Some(&slot) = engine.id_to_slot.get(&vid) {
                    engine.villages.names[slot] = name;
                    engine.villages.size_tier[slot] = size_tier;
                    engine.villages.live_state[slot] = live_state;
                    engine.villages.prosperity[slot] = prosperity;
                    engine.villages.morale[slot] = morale;
                    engine.villages.standing[slot] = standing;
                    engine.villages.mill_state[slot] = mill_state;
                    engine.villages.mill_broken_until_hour[slot] = mill_broken_until_hour;
                    engine.villages.market_day_offset[slot] = market_day_offset;
                    engine.villages.last_sim_hour[slot] = last_sim_hour;
                }
            }
        }

        {
            let mut stmt = conn.prepare(
                "SELECT npc_id, village_id, entity_id, name, role, timbre, look_variant,
                        home_id, familiarity, voice_key, alive
                 FROM townsfolk ORDER BY npc_id ASC",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let npc_id: i64 = r.get(0)?;
                if npc_id >= engine.next_npc_id {
                    engine.next_npc_id = npc_id.saturating_add(1);
                }
                engine.townsfolk.push(TownspersonRecord {
                    npc_id,
                    village_id: r.get(1)?,
                    entity_id: r.get(2)?,
                    name: r.get(3)?,
                    role: TownRole::from_u8(r.get::<_, i64>(4)? as u8)
                        .unwrap_or(TownRole::Citizen),
                    timbre: VoiceTimbre::from_u8(r.get::<_, i64>(5)? as u8)
                        .unwrap_or(VoiceTimbre::Man),
                    look_variant: r.get::<_, i64>(6)? as u8,
                    home_id: r.get(7)?,
                    familiarity: DialogueFamiliarity::from_u8(r.get::<_, i64>(8)? as u8)
                        .unwrap_or(DialogueFamiliarity::Stranger),
                    voice_key: r.get(9)?,
                    alive: r.get::<_, i64>(10)? != 0,
                });
            }
        }

        {
            let mut stmt = conn.prepare(
                "SELECT village_id, good_id, stock, held, keep_target, carry_cost,
                        brought_share, last_close_ratio
                 FROM village_markets",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let vid: i64 = r.get(0)?;
                let good_id: String = r.get(1)?;
                if let (Some(&slot), Some(good)) =
                    (engine.id_to_slot.get(&vid), TradeGood::by_id(&good_id))
                {
                    let idx = slot * TRADE_GOOD_COUNT + good.as_index();
                    let stock = r.get::<_, f64>(2)? as f32;
                    let held = r.get::<_, f64>(3)? as f32;
                    let keep = r.get::<_, f64>(4)? as f32;
                    let carry = r.get::<_, f64>(5)? as f32;
                    let brought = r.get::<_, f64>(6)? as f32;
                    let last_close = r.get::<_, f64>(7)? as f32;
                    engine.markets.stock[idx] = stock;
                    engine.markets.held[idx] = held;
                    engine.markets.keep_target[idx] = keep.max(1.0);
                    engine.markets.carry_cost[idx] = carry;
                    engine.markets.brought_share[idx] = brought;
                    engine.markets.last_close_ratio[idx] = last_close;
                    let denom = held.max(keep * 0.01).max(0.01);
                    let ratio = (keep.max(1.0) / denom)
                        .sqrt()
                        .clamp(MARKET_PRICE_LOW, MARKET_PRICE_HIGH);
                    engine.markets.price_mult[idx] =
                        (ratio * (1.0 + carry * brought)).clamp(MARKET_PRICE_LOW, MARKET_PRICE_HIGHEST);
                }
            }
        }

        {
            let mut stmt = conn.prepare(
                "SELECT road_id, from_village_id, to_village_id, from_x, from_y, from_z,
                        to_x, to_y, to_z, distance_blocks, finished, peril
                 FROM road_routes ORDER BY road_id ASC",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let road_id = r.get::<_, i64>(0)? as u32;
                if road_id >= engine.next_road_id {
                    engine.next_road_id = road_id.saturating_add(1);
                }
                engine.roads.push(RoadRoute {
                    road_id,
                    from_village_id: r.get(1)?,
                    to_village_id: r.get(2)?,
                    from_pos: [r.get(3)?, r.get(4)?, r.get(5)?],
                    to_pos: [r.get(6)?, r.get(7)?, r.get(8)?],
                    distance_blocks: r.get::<_, i64>(9)? as u32,
                    finished: r.get::<_, i64>(10)? != 0,
                    peril: r.get::<_, f64>(11)? as f32,
                });
            }
        }

        {
            let mut stmt = conn.prepare(
                "SELECT caravan_id, origin_village_id, dest_village_id, road_id, phase, progress,
                        speed_per_tick, good_idx, cargo_units, guards, waylaid
                 FROM caravans ORDER BY caravan_id ASC",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let cid = r.get::<_, i64>(0)? as u64;
                if cid >= engine.next_caravan_id {
                    engine.next_caravan_id = cid.saturating_add(1);
                }
                let origin_vid: i64 = r.get(1)?;
                let dest_vid: i64 = r.get(2)?;
                let road_id = r.get::<_, i64>(3)? as u32;
                if let (Some(&o_slot), Some(&d_slot)) =
                    (engine.id_to_slot.get(&origin_vid), engine.id_to_slot.get(&dest_vid))
                {
                    let peril = engine
                        .roads
                        .iter()
                        .find(|rd| rd.road_id == road_id)
                        .map_or(0.05, |rd| rd.peril);
                    engine.caravans.ids.push(cid);
                    engine.caravans.origin_slot.push(o_slot as u32);
                    engine.caravans.dest_slot.push(d_slot as u32);
                    engine.caravans.origin_village_id.push(origin_vid);
                    engine.caravans.dest_village_id.push(dest_vid);
                    engine.caravans.road_id.push(road_id);
                    engine.caravans.phase.push(r.get::<_, i64>(4)? as u8);
                    engine.caravans.progress.push(r.get::<_, f64>(5)? as f32);
                    engine.caravans.speed_per_tick.push(r.get::<_, f64>(6)? as f32);
                    engine.caravans.good_idx.push(r.get::<_, i64>(7)? as u8);
                    engine.caravans.cargo_units.push(r.get::<_, i64>(8)? as u16);
                    engine.caravans.guards.push(r.get::<_, i64>(9)? as u8);
                    engine.caravans.waylaid.push(r.get::<_, i64>(10)? as u8);
                    engine.caravans.peril.push(peril);
                }
            }
        }

        {
            let mut stmt = conn.prepare(
                "SELECT homestead_id, owner_uuid, village_id, x, y, z, facing, tier, target_tier,
                        build_work, build_work_required, supply_units, upkeep_marks_per_day,
                        upkeep_due_marks, last_upkeep_day
                 FROM homesteads ORDER BY homestead_id ASC",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let hid: i64 = r.get(0)?;
                if hid >= engine.next_homestead_id {
                    engine.next_homestead_id = hid.saturating_add(1);
                }
                let vid: Option<i64> = r.get(2)?;
                let v_slot = vid
                    .and_then(|id| engine.id_to_slot.get(&id).copied())
                    .map_or(-1, |s| s as i32);
                engine.homesteads.ids.push(hid);
                engine.homesteads.owner_uuids.push(r.get(1)?);
                engine.homesteads.village_slot.push(v_slot);
                engine.homesteads.village_ids.push(vid);
                engine.homesteads.pos_x.push(r.get(3)?);
                engine.homesteads.pos_y.push(r.get(4)?);
                engine.homesteads.pos_z.push(r.get(5)?);
                engine.homesteads.facing.push(r.get::<_, i64>(6)? as u8);
                engine.homesteads.tier.push(r.get::<_, i64>(7)? as u8);
                engine.homesteads.target_tier.push(r.get::<_, i64>(8)? as u8);
                engine.homesteads.build_work.push(r.get::<_, f64>(9)? as f32);
                engine.homesteads.build_work_required.push(r.get::<_, f64>(10)? as f32);
                engine.homesteads.supply_units.push(r.get::<_, i64>(11)? as u32);
                engine.homesteads.upkeep_marks_per_day.push(r.get::<_, i64>(12)? as u32);
                engine.homesteads.upkeep_due_marks.push(r.get::<_, i64>(13)? as u32);
                engine.homesteads.last_upkeep_day.push(r.get(14)?);
            }
        }

        {
            let mut stmt = conn.prepare(
                "SELECT village_id, festival_kind, is_market_day, start_day, end_day,
                        contract_bonus_pct, active
                 FROM village_festivals",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let vid: i64 = r.get(0)?;
                if let Some(&slot) = engine.id_to_slot.get(&vid) {
                    engine.villages.festival_kind[slot] = r.get::<_, i64>(1)? as u8;
                    engine.villages.festival_market_day[slot] = r.get::<_, i64>(2)? as u8;
                    engine.villages.festival_start_day[slot] = r.get(3)?;
                    engine.villages.festival_end_day[slot] = r.get(4)?;
                    engine.villages.festival_bonus_pct[slot] = r.get::<_, i64>(5)? as u8;
                    engine.villages.festival_active[slot] = r.get::<_, i64>(6)? as u8;
                }
            }
        }

        {
            let mut stmt = conn.prepare(
                "SELECT siege_id, village_id, phase, wave, total_waves, hostiles_remaining,
                        villagers_lost, threat_level, ends_at_tick, last_siege_day
                 FROM village_sieges ORDER BY siege_id ASC",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let sid = r.get::<_, i64>(0)? as u32;
                if sid >= engine.next_siege_id {
                    engine.next_siege_id = sid.saturating_add(1);
                }
                let vid: i64 = r.get(1)?;
                if let Some(&slot) = engine.id_to_slot.get(&vid) {
                    engine.villages.siege_id[slot] = sid;
                    engine.villages.siege_phase[slot] = r.get::<_, i64>(2)? as u8;
                    engine.villages.siege_wave[slot] = r.get::<_, i64>(3)? as u8;
                    engine.villages.siege_total_waves[slot] = r.get::<_, i64>(4)? as u8;
                    engine.villages.siege_hostiles[slot] = r.get::<_, i64>(5)? as u16;
                    engine.villages.siege_villagers_lost[slot] = r.get::<_, i64>(6)? as u8;
                    engine.villages.siege_threat[slot] = r.get::<_, f64>(7)? as f32;
                    engine.villages.siege_ends_at_tick[slot] = r.get::<_, i64>(8)? as u64;
                    engine.villages.last_siege_day[slot] = r.get(9)?;
                }
            }
        }

        Ok(engine)
    }

    /// Snapshot of all internal `SoA` vector capacities (used by steady-state zero-alloc tests).
    #[must_use]
    pub fn soa_capacities(&self) -> (usize, usize, usize, usize) {
        (
            self.villages.ids.capacity(),
            self.markets.stock.capacity(),
            self.caravans.ids.capacity(),
            self.homesteads.ids.capacity(),
        )
    }
}

fn build_vote_tallies(
    valid_choices: &[String],
    votes: &BTreeMap<String, String>,
) -> Vec<DialogueVoteEntry> {
    let mut out = Vec::with_capacity(valid_choices.len());
    for cid in valid_choices {
        let mut voters = Vec::new();
        for (voter, voted_choice) in votes {
            if voted_choice == cid {
                voters.push(voter.clone());
            }
        }
        if !voters.is_empty() {
            out.push(DialogueVoteEntry {
                choice_id: cid.clone(),
                votes: voters.len() as u16,
                voters,
            });
        }
    }
    out
}

fn resolve_winning_choice(
    tallies: &[DialogueVoteEntry],
    votes: &BTreeMap<String, String>,
    leader_uuid: &str,
) -> Option<String> {
    let max_votes = tallies.iter().map(|t| t.votes).max()?;
    let leaders_pick = votes.get(leader_uuid);
    if let Some(lp) = leaders_pick
        && tallies
            .iter()
            .any(|t| t.choice_id == *lp && t.votes == max_votes)
    {
        return Some(lp.clone());
    }
    tallies
        .iter()
        .find(|t| t.votes == max_votes)
        .map(|t| t.choice_id.clone())
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn stress_benchmark_300_villages_under_budget_and_zero_steady_alloc() {
        let mut engine = LivingWorldEngine::new();
        engine.seed_deterministic_world(20_260_324, 320);
        assert!(engine.village_count() >= 300);
        assert!(engine.caravan_count() >= 100);

        let mut marks = 10_000_i64;
        for i in 0..24 {
            let _ = engine.claim_homestead(
                &format!("owner-{i}"),
                Some((i + 1) as i64),
                i * 40,
                80,
                -i * 30,
                0,
                &mut marks,
            );
        }

        // Warmup to settle branch predictors and caches.
        for t in 0..40_u64 {
            let _ = engine.tick_offscreen(t, (t as u32 * 50) % 24_000, 0, 5, 10);
        }

        let caps_before = engine.soa_capacities();
        let ticks = 2_000_u64;
        let start = Instant::now();
        let mut stepped_villages = 0_u64;
        let mut arrived_caravans = 0_u64;
        for t in 40..(40 + ticks) {
            let st = engine.tick_offscreen(t, ((t * 10) % 24_000) as u32, 0, 5, 10);
            stepped_villages += u64::from(st.villages_stepped);
            arrived_caravans += u64::from(st.caravans_arrived);
        }
        let elapsed = start.elapsed();
        let caps_after = engine.soa_capacities();

        let avg_ms = (elapsed.as_secs_f64() * 1_000.0) / (ticks as f64);
        assert_eq!(
            caps_before, caps_after,
            "steady-state tick_offscreen must not grow any SoA storage"
        );
        assert!(stepped_villages >= 30_000);
        assert!(arrived_caravans > 0);
        #[cfg(not(debug_assertions))]
        assert!(
            avg_ms < 0.05,
            "320-village off-screen simulator exceeded hard 0.05 ms/tick target: {avg_ms:.4} ms/tick"
        );
        assert!(
            avg_ms < 0.1,
            "320-village off-screen simulator exceeded DoD 0.1 ms/tick budget: {avg_ms:.4} ms/tick"
        );
    }

    #[test]
    fn sqlite_v0004_migration_and_full_round_trip() -> Result<(), Box<dyn std::error::Error>> {
        let mut conn = Connection::open_in_memory()?;
        conn.execute_batch(MIGRATION_V0004_SQL)?;
        // Idempotent second execution must succeed cleanly.
        conn.execute_batch(MIGRATION_V0004_SQL)?;

        let mut engine = LivingWorldEngine::new();
        let v1 = engine.register_village_site(
            VillageSite {
                x: 64,
                z: 48,
                base_y: 82,
                is_starter: true,
            },
            42,
        );
        let v2 = engine.register_village_site(
            VillageSite {
                x: 480,
                z: -120,
                base_y: 84,
                is_starter: false,
            },
            42,
        );
        let road_id = engine
            .connect_villages_by_road(v1, v2, true, 0.05)
            .ok_or("expected road")?;
        let _ = engine.spawn_caravan(v1, v2, road_id, TradeGood::Bread, 32, 2);

        let mut marks = 500_i64;
        let _ = engine.claim_homestead("player-a", Some(v1), 90, 82, 60, 1, &mut marks);
        let _ = engine.start_festival(v1, FestivalKind::Ribbonwake, false, 5, 2);
        let _ = engine.start_siege(v2, 3, 1.3, 13_200, 5);

        engine.save_to_db(&mut conn)?;

        let loaded = LivingWorldEngine::load_from_db(&conn)?;
        assert_eq!(loaded.village_count(), 2);
        assert_eq!(loaded.road_count(), 1);
        assert_eq!(loaded.caravan_count(), 1);
        assert_eq!(loaded.homestead_count(), 1);

        let s1 = loaded.village_summary(v1).ok_or("missing v1")?;
        assert!(s1.active_festival.is_some());
        let s2 = loaded.village_summary(v2).ok_or("missing v2")?;
        assert!(s2.active_siege.is_some());

        let mat = loaded.materialize_village(v1).ok_or("missing mat v1")?;
        assert_ne!(mat.buildings.len(), 0);
        assert_ne!(mat.townsfolk.len(), 0);
        assert_eq!(mat.road_connections.len(), 1);
        for npc in &mat.townsfolk {
            assert!(npc.greeting_voice_key.starts_with("townsfolk.voice."));
            assert!(npc.work_voice_key.starts_with("townsfolk.voice."));
            assert!(npc.farewell_voice_key.starts_with("townsfolk.voice."));
        }
        Ok(())
    }

    #[test]
    fn voiced_dialogue_and_coop_party_vote_lifecycle() -> Result<(), Box<dyn std::error::Error>> {
        let mut engine = LivingWorldEngine::new();
        let v1 = engine.register_village_site(
            VillageSite {
                x: 0,
                z: 0,
                base_y: 80,
                is_starter: true,
            },
            7,
        );
        let mat = engine.materialize_village(v1).ok_or("missing mat")?;
        let merchant = mat
            .townsfolk
            .iter()
            .find(|n| n.role == TownRole::Merchant)
            .ok_or("missing merchant")?;

        let open = engine
            .open_dialogue(
                "alice",
                v1,
                merchant.entity_id,
                &["bob".to_owned()],
                2_000,
            )
            .ok_or("failed open")?;
        // 2 participants * (Opened + Say) = 4 packets.
        assert_eq!(open.packets.len(), 4);
        assert!(open.packets.iter().any(|(u, p)| u == "bob"
            && matches!(
                p,
                DialogueS2C::Opened {
                    observer_mode: true,
                    party_vote_active: true,
                    ..
                }
            )));

        // First vote: Bob votes for `open_trade` -> tally broadcast, not yet resolved.
        let v_bob = engine
            .cast_dialogue_vote(open.session_id, 1, "bob", "open_trade")
            .ok_or("bob vote failed")?;
        assert!(v_bob.open_market_village_id.is_none());
        assert!(v_bob.packets.iter().any(|(_, p)| matches!(
            p,
            DialogueS2C::VoteUpdate {
                winning_choice_id: None,
                ..
            }
        )));

        // Second vote: Alice also votes `open_trade` -> unanimous resolution opens market + voiced reply!
        let v_alice = engine
            .cast_dialogue_vote(open.session_id, 1, "alice", "open_trade")
            .ok_or("alice vote failed")?;
        assert_eq!(v_alice.open_market_village_id, Some(v1));
        assert!(v_alice.packets.iter().any(|(_, p)| matches!(
            p,
            DialogueS2C::VoteUpdate {
                winning_choice_id: Some(w),
                ..
            } if w == "open_trade"
        )));
        assert!(v_alice.packets.iter().any(|(_, p)| matches!(
            p,
            DialogueS2C::Say { serial: 2, lines, .. }
                if !lines.is_empty() && lines[0].voice_key.starts_with("townsfolk.voice.")
        )));

        // Closing via farewell closes the session cleanly.
        let _ = engine
            .cast_dialogue_vote(open.session_id, 2, "alice", "bye")
            .ok_or("alice bye failed")?;
        let bye_done = engine
            .cast_dialogue_vote(open.session_id, 2, "bob", "bye")
            .ok_or("bob bye failed")?;
        assert!(bye_done.packets.iter().any(|(_, p)| matches!(
            p,
            DialogueS2C::Say { closing: true, .. }
        )));
        Ok(())
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn atomic_trade_coach_travel_festival_and_siege_lifecycle()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut engine = LivingWorldEngine::new();
        let v1 = engine.add_village(None, 0, 80, 0, 32, 4, 20, 1, 1);
        let v2 = engine.add_village(None, 600, 84, 0, 32, 3, 16, 1, 0);
        let road_id = engine
            .connect_villages_by_road(v1, v2, true, 0.05)
            .ok_or("road")?;

        // 1. Atomic Trade Buy & Sell.
        let mut alice_marks = 100_i64;
        let buy = engine.execute_trade_buy(v1, TradeGood::Bread, 2, &mut alice_marks);
        assert!(matches!(
            buy,
            SettlementS2C::TradeResult {
                accepted: true,
                bought: true,
                quantity: 16,
                ..
            }
        ));
        assert!(alice_marks < 100);

        let marks_after_buy = alice_marks;
        let sell = engine.execute_trade_sell(v1, TradeGood::Bread, 1, &mut alice_marks);
        assert!(matches!(
            sell,
            SettlementS2C::TradeResult {
                accepted: true,
                bought: false,
                quantity: 8,
                ..
            }
        ));
        assert!(alice_marks > marks_after_buy);

        // Reject untraded internal good atomically.
        let before_reject = alice_marks;
        let bad = engine.execute_trade_buy(v1, TradeGood::Flour, 1, &mut alice_marks);
        assert!(matches!(
            bad,
            SettlementS2C::TradeResult {
                accepted: false,
                ..
            }
        ));
        assert_eq!(alice_marks, before_reject);

        // 2. Road-Coach Fast Travel + Co-Op Party Follow.
        let stops = engine.coach_stops(v1);
        assert_eq!(stops.len(), 1);
        assert_eq!(stops[0].fare_marks, 10); // 600 / 60 = 10

        let ride = engine.validate_and_ride_coach(
            CoachRideRequest {
                player_uuid: "alice",
                player_name: "Alice",
                from_village_id: v1,
                road_id,
                dest_x: 600,
                dest_z: 0,
                origin_pos: [0, 80, 0],
                is_alive: true,
                is_mounted: false,
                is_escorting: false,
            },
            &mut alice_marks,
            &["bob".to_owned()],
            1_000,
        );
        assert!(matches!(
            ride.travel_result,
            SettlementS2C::CoachTravelResult {
                accepted: true,
                fare_paid: 10,
                party_follow_offered: true,
                ..
            }
        ));
        assert_eq!(ride.party_offers.len(), 1);

        let mut bob_marks = 25_i64;
        let follow = engine.follow_party_coach("bob", [4, 80, 2], false, false, &mut bob_marks, 1_100);
        assert!(matches!(
            follow,
            SettlementS2C::CoachTravelResult {
                accepted: true,
                fare_paid: 10,
                ..
            }
        ));
        assert_eq!(bob_marks, 15);

        // 3. Festival + Siege full lifecycle.
        let fest = engine
            .start_festival(v1, FestivalKind::Sunhearth, false, 10, 1)
            .ok_or("festival")?;
        assert!(matches!(
            fest,
            SettlementS2C::FestivalUpdate {
                festival: Some(ActiveFestivalSummary {
                    kind: FestivalKind::Sunhearth,
                    contract_bonus_pct: FESTIVAL_PAY_BONUS_PCT,
                    ..
                }),
                ..
            }
        ));

        let siege = engine.start_siege(v2, 2, 1.0, 13_500, 10).ok_or("siege")?;
        assert!(matches!(
            siege,
            SettlementS2C::SiegeUpdate {
                siege: ActiveSiegeSummary {
                    phase: SiegePhase::Active,
                    wave: 1,
                    total_waves: 2,
                    ..
                },
                ..
            }
        ));
        // Clear wave 1 -> advances to wave 2.
        let w2 = engine.report_siege_combat(v2, 50, 0, 13_600).ok_or("wave 2")?;
        assert!(matches!(
            w2,
            SettlementS2C::SiegeUpdate {
                siege: ActiveSiegeSummary {
                    phase: SiegePhase::Active,
                    wave: 2,
                    ..
                },
                ..
            }
        ));
        // Clear wave 2 -> Siege Won!
        let won = engine.report_siege_combat(v2, 50, 0, 13_700).ok_or("won")?;
        assert!(matches!(
            won,
            SettlementS2C::SiegeUpdate {
                siege: ActiveSiegeSummary {
                    phase: SiegePhase::Won,
                    ..
                },
                ..
            }
        ));

        // 4. Homestead claim, sequential upgrade, supply & daylight completion.
        let mut h_marks = 300_i64;
        let claim = engine.claim_homestead("alice", Some(v1), 24, 80, 16, 0, &mut h_marks);
        assert_eq!(h_marks, 180);
        let hid = match claim {
            SettlementS2C::HomesteadUpdate {
                homestead,
                accepted: true,
                ..
            } => homestead.homestead_id,
            _ => return Err("homestead claim failed".into()),
        };
        let upg = engine.upgrade_homestead("alice", hid, HomesteadTier::Cottage, &mut h_marks);
        assert!(matches!(
            upg,
            SettlementS2C::HomesteadUpdate { accepted: true, .. }
        ));
        assert_eq!(h_marks, 100);
        // Duplicate upgrade while construction is in flight must be rejected without charging marks.
        let dup_upg = engine.upgrade_homestead("alice", hid, HomesteadTier::Cottage, &mut h_marks);
        assert!(matches!(
            dup_upg,
            SettlementS2C::HomesteadUpdate {
                accepted: false,
                ..
            }
        ));
        assert_eq!(h_marks, 100);
        // Zero supply deposit must be rejected.
        let zero_sup = engine.supply_homestead("alice", hid, 0);
        assert!(matches!(
            zero_sup,
            Some(SettlementS2C::HomesteadUpdate {
                accepted: false,
                ..
            })
        ));
        let _ = engine.supply_homestead("alice", hid, 200);
        for t in 0..2_200_u64 {
            let _ = engine.tick_offscreen(t, 4_000, 0, 1, 10);
        }
        assert_eq!(engine.homestead_summary_at(0).tier, HomesteadTier::Cottage);
        Ok(())
    }
}
