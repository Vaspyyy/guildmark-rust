//! Deterministic procedural fantasy region names and subtitles, ported verbatim from
//! Guildmark's `RegionNames.kt` so every Chronicle seed names every region identically
//! without needing to store generated names per block.

use crate::RegionKind;

struct NamePool {
    nouns: &'static [&'static str],
    adjectives: &'static [&'static str],
    roots: &'static [&'static str],
    tails: &'static [&'static str],
}

const OLD_NAMES: &[&str] = &[
    "Varn",
    "Old Harrow",
    "Saint Ivo",
    "Maldrec",
    "Ostrand",
    "Kell",
    "Aldric",
    "Ysolde",
    "Grimwald",
    "Hesketh",
    "Orrin",
    "Tamsin",
    "Bryn",
    "the Lost King",
    "the Seven Bells",
    "the First Guild",
    "Arden",
    "Morwen",
    "Caddoc",
    "Elsbeth",
    "Hollin",
    "the Old Road",
    "Saint Wyn",
    "Corvan",
    "Thane Ulric",
    "the Long Watch",
];

const HEARTLAND_POOL: NamePool = NamePool {
    nouns: &[
        "Vale", "Downs", "Fields", "Meads", "Weald", "Dales", "Lowlands", "Shires", "Greens",
        "Leas", "Reach", "Wolds",
    ],
    adjectives: &[
        "Golden",
        "Gentle",
        "Green",
        "Quiet",
        "Amber",
        "Sunlit",
        "Rolling",
        "Bright",
        "Kindly",
        "Merry",
        "Honeyed",
        "Hearthward",
    ],
    roots: &[
        "Amber", "Barley", "Wheat", "Bram", "Hay", "Lark", "Meadow", "Clover", "Fallow", "Hearth",
        "Mill", "Rye", "Sheaf", "Thistle", "Yarrow", "Elder", "Apple", "Dove",
    ],
    tails: &[
        "vale", "down", "mead", "dale", "field", "ley", "wold", "combe", "hurst", "stead",
    ],
};

const WILDWOOD_POOL: NamePool = NamePool {
    nouns: &[
        "Wood", "Woods", "Weald", "Holt", "Forest", "Thickets", "Boughs", "Pines", "Deepwood",
        "Glades",
    ],
    adjectives: &[
        "Whispering",
        "Tangled",
        "Hushed",
        "Elder",
        "Shrouded",
        "Old",
        "Dim",
        "Deep",
        "Black",
        "Pale",
        "Ancient",
        "Brooding",
        "Silent",
        "Grey",
    ],
    roots: &[
        "Black", "Wolf", "Thorn", "Raven", "Elder", "Yew", "Owl", "Moss", "Shade", "Bramble",
        "Hart", "Gloam", "Briar", "Wych", "Fern", "Nettle", "Hollow",
    ],
    tails: &[
        "wood", "holt", "shaw", "hurst", "grove", "weald", "glade", "brake", "den",
    ],
};

const MARSH_POOL: NamePool = NamePool {
    nouns: &[
        "Fens", "Marshes", "Mire", "Bog", "Morass", "Sloughs", "Wetlands", "Moss", "Mere", "Quags",
        "Flats", "Carrs",
    ],
    adjectives: &[
        "Drowned",
        "Weeping",
        "Rotting",
        "Sunken",
        "Grey",
        "Stagnant",
        "Fevered",
        "Murky",
        "Whispering",
        "Mourning",
        "Sodden",
        "Mouldering",
        "Festering",
        "Forsaken",
        "Lost",
    ],
    roots: &[
        "Murk", "Mire", "Rot", "Gall", "Black", "Wych", "Sedge", "Reed", "Silt", "Bog", "Leech",
        "Hag", "Fester", "Dank", "Gloom", "Toad", "Gallow", "Mourn", "Sour", "Drown",
    ],
    tails: &[
        "mere", "fen", "moss", "water", "slough", "marsh", "mire", "ditch", "pool", "bottom",
        "carr", "wash",
    ],
};

const ASHEN_POOL: NamePool = NamePool {
    nouns: &[
        "Highlands",
        "Wastes",
        "Barrens",
        "Uplands",
        "Badlands",
        "Reaches",
        "Scarps",
        "Mesas",
        "Embers",
        "Cinders",
    ],
    adjectives: &[
        "Ashen",
        "Burnt",
        "Smouldering",
        "Scorched",
        "Cinder",
        "Charred",
        "Blackened",
        "Red",
        "Smoking",
        "Ember",
        "Withered",
        "Sunburnt",
    ],
    roots: &[
        "Ash", "Cinder", "Ember", "Soot", "Char", "Brand", "Pyre", "Slag", "Flint", "Rust",
        "Scald", "Smoke", "Kiln", "Coal", "Blaze", "Scar",
    ],
    tails: &[
        "fell", "moor", "reach", "scar", "ridge", "heath", "barrow", "waste", "rise", "spur",
        "shelf",
    ],
};

const FROZEN_POOL: NamePool = NamePool {
    nouns: &[
        "Peaks",
        "Wastes",
        "Snows",
        "Heights",
        "Fells",
        "Glaciers",
        "Icefields",
        "Expanse",
        "Reaches",
        "Spires",
    ],
    adjectives: &[
        "Frozen",
        "Silent",
        "White",
        "Bitter",
        "Howling",
        "Pale",
        "Frostbitten",
        "Shivering",
        "Endless",
        "Rimebound",
        "Glittering",
        "Winter",
    ],
    roots: &[
        "Frost", "Rime", "Ice", "Snow", "Hail", "Sleet", "Winter", "White", "Chill", "Shiver",
        "Bitter", "Hoar", "Storm", "Wolf",
    ],
    tails: &[
        "fell", "peak", "spire", "crown", "horn", "fang", "tooth", "reach", "drift", "mark",
        "hold",
    ],
};

const CRAGS_POOL: NamePool = NamePool {
    nouns: &[
        "Crags", "Heights", "Tors", "Hills", "Fells", "Ridges", "Spires", "Uplands", "Scarps",
        "Highmoor",
    ],
    adjectives: &[
        "Windswept",
        "Grey",
        "Broken",
        "Howling",
        "Stony",
        "Jagged",
        "Lonely",
        "Iron",
        "Stormy",
        "High",
        "Shattered",
        "Bleak",
    ],
    roots: &[
        "Gale", "Storm", "Grey", "Iron", "Stone", "Hawk", "Eagle", "Crow", "Flint", "Thunder",
        "Wind", "Raven", "Cairn", "Slate", "Tor",
    ],
    tails: &[
        "crag", "tor", "fell", "ridge", "peak", "scar", "spire", "edge", "head", "pike", "knoll",
    ],
};

const DUNES_POOL: NamePool = NamePool {
    nouns: &[
        "Sands", "Dunes", "Wastes", "Expanse", "Desert", "Barrens", "Drifts", "Flats",
    ],
    adjectives: &[
        "Shifting",
        "Endless",
        "Golden",
        "Sunscorched",
        "Whispering",
        "Burning",
        "Silent",
        "Thirsting",
        "Bleached",
        "Singing",
        "Forgotten",
    ],
    roots: &[
        "Sun", "Sand", "Dust", "Bone", "Salt", "Gold", "Glass", "Thirst", "Scarab", "Amber",
        "Ochre", "Sere",
    ],
    tails: &[
        "reach", "waste", "drift", "sea", "hollow", "basin", "flats", "dune", "mark", "pan",
    ],
};

const STEPPE_POOL: NamePool = NamePool {
    nouns: &[
        "Steppe",
        "Plains",
        "Grasslands",
        "Wilds",
        "Expanse",
        "Reaches",
        "Range",
        "Veld",
    ],
    adjectives: &[
        "Golden",
        "Wide",
        "Endless",
        "Windblown",
        "Sunlit",
        "Tawny",
        "Thundering",
        "Open",
        "Dry",
        "Amber",
    ],
    roots: &[
        "Lion", "Thunder", "Tawny", "Wind", "Long", "Far", "Acacia", "Sun", "Hoof", "Grass",
        "Wild", "Amber", "Horn",
    ],
    tails: &[
        "veld", "plain", "reach", "run", "range", "field", "march", "sweep", "lea",
    ],
};

const JUNGLE_POOL: NamePool = NamePool {
    nouns: &[
        "Jungle",
        "Wilds",
        "Tangle",
        "Canopy",
        "Rainwood",
        "Thickets",
        "Greenwood",
    ],
    adjectives: &[
        "Emerald",
        "Verdant",
        "Steaming",
        "Tangled",
        "Lost",
        "Serpent",
        "Overgrown",
        "Humming",
        "Sweltering",
        "Choking",
        "Deep",
    ],
    roots: &[
        "Vine", "Serpent", "Jade", "Emerald", "Tiger", "Ocelot", "Orchid", "Fern", "Monsoon",
        "Liana", "Parrot", "Moss",
    ],
    tails: &[
        "wilds", "tangle", "wood", "reach", "green", "deep", "maze", "hollow", "basin",
    ],
};

const SEA_POOL: NamePool = NamePool {
    nouns: &[
        "Sea", "Deep", "Waters", "Gulf", "Sound", "Main", "Expanse", "Bay", "Straits",
    ],
    adjectives: &[
        "Grey", "Restless", "Sunken", "Silver", "Endless", "Shining", "Wailing", "Stormy",
        "Quiet", "Drowned", "Glass",
    ],
    roots: &[
        "Gull", "Salt", "Storm", "Pearl", "Kelp", "Tide", "Wave", "Whale", "Coral", "Brine",
        "Silver", "Wreck", "Gale",
    ],
    tails: &["water", "deep", "mere", "sound", "gulf", "reach", "main"],
};

const MUSHROOM_POOL: NamePool = NamePool {
    nouns: &["Isles", "Isle", "Shores", "Groves", "Meadows", "Caps"],
    adjectives: &[
        "Dreaming",
        "Strange",
        "Violet",
        "Whispering",
        "Hazy",
        "Drowsy",
        "Hidden",
        "Fey",
        "Blooming",
    ],
    roots: &[
        "Spore", "Cap", "Moon", "Puff", "Fey", "Dream", "Gill", "Velvet", "Toad", "Bloom",
    ],
    tails: &["isle", "holm", "shore", "cap", "garden", "grove", "rest"],
};

const CAVERN_POOL: NamePool = NamePool {
    nouns: &["Caverns", "Hollows", "Halls", "Deeps", "Grottoes"],
    adjectives: &[
        "Echoing",
        "Dark",
        "Lost",
        "Forgotten",
        "Winding",
        "Hollow",
        "Dripping",
    ],
    roots: &["Echo", "Dark", "Wind", "Bat", "Under", "Stone", "Deep"],
    tails: &["hollow", "hall", "deep", "warren", "grotto"],
};

const DEEP_POOL: NamePool = NamePool {
    nouns: &[
        "Deep",
        "Halls",
        "Dark",
        "Underhalls",
        "Depths",
        "Abyss",
        "Vaults",
    ],
    adjectives: &[
        "Silent",
        "Sculking",
        "Hushed",
        "Ancient",
        "Buried",
        "Lightless",
        "Forgotten",
        "Breathless",
    ],
    roots: &["Hush", "Sculk", "Gloom", "Echo", "Dread", "Still", "Night"],
    tails: &["deep", "hall", "vault", "hollow", "pit"],
};

const CRYSTAL_POOL: NamePool = NamePool {
    nouns: &[
        "Deeps",
        "Halls",
        "Hollows",
        "Caverns",
        "Grottoes",
        "Vaults",
        "Galleries",
        "Spires",
        "Gardens",
    ],
    adjectives: &[
        "Glimmering",
        "Crystal",
        "Singing",
        "Shining",
        "Prismatic",
        "Glittering",
        "Ringing",
        "Starlit",
        "Amethyst",
        "Sapphire",
        "Rose",
    ],
    roots: &[
        "Shard", "Glimmer", "Gleam", "Prism", "Star", "Spark", "Glint", "Shine", "Geode", "Quartz",
    ],
    tails: &["hollow", "deep", "hall", "vault", "grotto", "heart", "crown"],
};

const fn pool_for(kind: RegionKind) -> &'static NamePool {
    match kind {
        RegionKind::Heartland => &HEARTLAND_POOL,
        RegionKind::Wildwood => &WILDWOOD_POOL,
        RegionKind::Marsh => &MARSH_POOL,
        RegionKind::Ashen => &ASHEN_POOL,
        RegionKind::Frozen => &FROZEN_POOL,
        RegionKind::Crags => &CRAGS_POOL,
        RegionKind::Dunes => &DUNES_POOL,
        RegionKind::Steppe => &STEPPE_POOL,
        RegionKind::Jungle => &JUNGLE_POOL,
        RegionKind::Sea => &SEA_POOL,
        RegionKind::Mushroom => &MUSHROOM_POOL,
        RegionKind::Cavern => &CAVERN_POOL,
        RegionKind::Deep => &DEEP_POOL,
        RegionKind::Crystal => &CRYSTAL_POOL,
    }
}

/// Human-readable subtitle for a [`RegionKind`] shown below the gilded rule on the Region Entry Banner.
#[inline]
#[must_use]
pub const fn region_subtitle(kind: RegionKind) -> &'static str {
    match kind {
        RegionKind::Heartland => "Heartland",
        RegionKind::Wildwood => "Wildwood",
        RegionKind::Marsh => "Rotting Marsh",
        RegionKind::Frozen => "Frozen Peaks",
        RegionKind::Ashen => "Ashen Highlands",
        RegionKind::Crags => "Windswept Crags",
        RegionKind::Dunes => "Shifting Dunes",
        RegionKind::Steppe => "Golden Steppe",
        RegionKind::Jungle => "Emerald Jungle",
        RegionKind::Sea => "Open Sea",
        RegionKind::Mushroom => "Dreaming Isles",
        RegionKind::Cavern => "Echoing Caverns",
        RegionKind::Deep => "The Deep Dark",
        RegionKind::Crystal => "Crystal Deeps",
    }
}

/// Deterministic region ID for a macro cell `(cell_x, cell_z)` and `kind`.
#[inline]
#[must_use]
pub const fn region_cell_id(cell_x: i32, cell_z: i32, kind: RegionKind) -> i64 {
    let cx = (cell_x as i64) & 0x00FF_FFFF;
    let cz = (cell_z as i64) & 0x00FF_FFFF;
    let k = (kind as u8 as i64) & 0xFF;
    // Non-zero canonical 56-bit key: (k + 1) in top byte so ID is never 0.
    ((k + 1) << 48) | (cx << 24) | cz
}

/// Deterministic fantasy name for a region of `kind` at macro cell `(cell_x, cell_z)`.
#[must_use]
pub fn region_name(seed: i64, cell_x: i32, cell_z: i32, index: i32, kind: RegionKind) -> String {
    let pool = pool_for(kind);
    let mut h = mix_hash(seed, cell_x, cell_z, index);

    let mut next = |bound: usize| -> usize {
        h = h
            .wrapping_mul(6_364_136_223_846_793_005_u64)
            .wrapping_add(1_442_695_040_888_963_407_u64);
        ((h >> 33) as usize) % bound.max(1)
    };

    let compound = |next: &mut dyn FnMut(usize) -> usize| -> String {
        let root = pool.roots[next(pool.roots.len())];
        let mut tail_idx = next(pool.tails.len());
        let tail = pool.tails[tail_idx];
        let root_lower = root.to_ascii_lowercase();
        let last_ch = root_lower.chars().last();
        let first_ch = tail.chars().next();
        if last_ch == first_ch || root_lower.ends_with(tail) {
            tail_idx = (tail_idx + 1) % pool.tails.len();
        }
        format!("{root}{}", pool.tails[tail_idx])
    };

    let roll = next(10);
    if kind.is_underground() {
        if roll < 6 {
            let adj = pool.adjectives[next(pool.adjectives.len())];
            let noun = pool.nouns[next(pool.nouns.len())];
            format!("The {adj} {noun}")
        } else if roll < 8 {
            let c = compound(&mut next);
            let noun = pool.nouns[next(pool.nouns.len())];
            format!("{c} {noun}")
        } else {
            let noun = pool.nouns[next(pool.nouns.len())];
            let old = OLD_NAMES[next(OLD_NAMES.len())];
            format!("The {noun} of {old}")
        }
    } else if roll < 4 {
        let adj = pool.adjectives[next(pool.adjectives.len())];
        let noun = pool.nouns[next(pool.nouns.len())];
        format!("The {adj} {noun}")
    } else if roll < 6 {
        let c = compound(&mut next);
        let noun = pool.nouns[next(pool.nouns.len())];
        format!("{c} {noun}")
    } else if roll < 9 {
        compound(&mut next)
    } else {
        let noun = pool.nouns[next(pool.nouns.len())];
        let old = OLD_NAMES[next(OLD_NAMES.len())];
        format!("The {noun} of {old}")
    }
}

#[inline]
const fn mix_hash(seed: i64, cx: i32, cz: i32, index: i32) -> u64 {
    let mut h = (seed as u64)
        ^ ((cx as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15_u64))
        ^ ((cz as i64 as u64).wrapping_mul(0x5851_F42D_4C95_7F2D_u64))
        ^ ((index as i64 as u64).wrapping_mul(0x2545_F491_4F6C_DD1D_u64));
    h = (h ^ (h >> 31)).wrapping_mul(0xB492_B66F_BE98_F273_u64);
    h = (h ^ (h >> 29)).wrapping_mul(0x94D0_49BB_1331_11EB_u64);
    h ^ (h >> 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_names_are_deterministic_and_non_empty() {
        for kind in RegionKind::ALL {
            let a = region_name(42_4242, 1, -2, 0, kind);
            let b = region_name(42_4242, 1, -2, 0, kind);
            assert_eq!(a, b);
            assert_ne!(a, "");
            assert_ne!(region_subtitle(kind), "");
            assert_ne!(region_cell_id(1, -2, kind), 0);
        }
    }
}
