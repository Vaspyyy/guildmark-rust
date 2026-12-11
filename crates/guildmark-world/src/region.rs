//! Guildmark's 14 canonical `RegionKind`s (verbatim constants from `RegionKind.kt`)
//! and deterministic mapping from `ReTerraForged` geology + progression rings.

use pumpkin_reterraforged::RtfColumn;
use pumpkin_reterraforged::cell::{BiomeType, TerrainType};

/// Radial progression tier around the Chronicle's origin continent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum ProgressionTier {
    /// `0..1,500` warped blocks: welcoming `HEARTLAND` + `WILDWOOD` origin continent.
    Tier1 = 1,
    /// `1,500..3,000` warped blocks: midland frontier (`MARSH`, `STEPPE`, `DUNES`, `JUNGLE`, `CRAGS`).
    Tier2 = 2,
    /// `3,000+` warped blocks: extreme outer realms (`ASHEN`, `FROZEN`, high `CRAGS`, `MUSHROOM`, Outer `SEA`).
    Tier3 = 3,
}

impl ProgressionTier {
    #[inline]
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

/// Guildmark's 14 named regions (`11` surface + `3` underground).
///
/// Fog colors, tint strengths, haze end distances, parchment map inks, and music theme flags
/// match `/home/ransom/Projekte/Guildmark/src/main/kotlin/io/github/vaspyyy/guildmark/region/RegionKind.kt`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RegionKind {
    Heartland = 0,
    Wildwood = 1,
    Marsh = 2,
    Frozen = 3,
    Ashen = 4,
    Crags = 5,
    Dunes = 6,
    Steppe = 7,
    Jungle = 8,
    Sea = 9,
    Mushroom = 10,
    Cavern = 11,
    Deep = 12,
    Crystal = 13,
}

impl RegionKind {
    /// All 14 `RegionKind` variants in declaration order.
    pub const ALL: [Self; 14] = [
        Self::Heartland,
        Self::Wildwood,
        Self::Marsh,
        Self::Frozen,
        Self::Ashen,
        Self::Crags,
        Self::Dunes,
        Self::Steppe,
        Self::Jungle,
        Self::Sea,
        Self::Mushroom,
        Self::Cavern,
        Self::Deep,
        Self::Crystal,
    ];

    /// Stable lowercase identifier (`"heartland"`, `"wildwood"`, ...).
    #[inline]
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Heartland => "heartland",
            Self::Wildwood => "wildwood",
            Self::Marsh => "marsh",
            Self::Frozen => "frozen",
            Self::Ashen => "ashen",
            Self::Crags => "crags",
            Self::Dunes => "dunes",
            Self::Steppe => "steppe",
            Self::Jungle => "jungle",
            Self::Sea => "sea",
            Self::Mushroom => "mushroom",
            Self::Cavern => "cavern",
            Self::Deep => "deep",
            Self::Crystal => "crystal",
        }
    }

    /// Lookup by canonical lowercase identifier.
    #[must_use]
    pub fn by_id(id: &str) -> Option<Self> {
        match id {
            "heartland" => Some(Self::Heartland),
            "wildwood" => Some(Self::Wildwood),
            "marsh" => Some(Self::Marsh),
            "frozen" => Some(Self::Frozen),
            "ashen" => Some(Self::Ashen),
            "crags" => Some(Self::Crags),
            "dunes" => Some(Self::Dunes),
            "steppe" => Some(Self::Steppe),
            "jungle" => Some(Self::Jungle),
            "sea" => Some(Self::Sea),
            "mushroom" => Some(Self::Mushroom),
            "cavern" => Some(Self::Cavern),
            "deep" => Some(Self::Deep),
            "crystal" => Some(Self::Crystal),
            _ => None,
        }
    }

    /// Whether this region has its own music theme (`guildmark:music.region.<id>`).
    #[inline]
    #[must_use]
    pub const fn has_theme(self) -> bool {
        !matches!(self, Self::Cavern | Self::Deep)
    }

    /// Sound key suffix (`"music.region.<id>"`) for regions with a theme.
    #[inline]
    #[must_use]
    pub const fn music_key(self) -> Option<&'static str> {
        match self {
            Self::Heartland => Some("music.region.heartland"),
            Self::Wildwood => Some("music.region.wildwood"),
            Self::Marsh => Some("music.region.marsh"),
            Self::Frozen => Some("music.region.frozen"),
            Self::Ashen => Some("music.region.ashen"),
            Self::Crags => Some("music.region.crags"),
            Self::Dunes => Some("music.region.dunes"),
            Self::Steppe => Some("music.region.steppe"),
            Self::Jungle => Some("music.region.jungle"),
            Self::Sea => Some("music.region.sea"),
            Self::Mushroom => Some("music.region.mushroom"),
            Self::Crystal => Some("music.region.crystal"),
            Self::Cavern | Self::Deep => None,
        }
    }

    /// Atmospheric fog tint RGB (`0xRRGGBB`).
    #[inline]
    #[must_use]
    pub const fn fog_color(self) -> u32 {
        match self {
            Self::Heartland => 0xF2_DF_B0,
            Self::Wildwood => 0x4C_5E_4E,
            Self::Marsh => 0x5F_6B_3C,
            Self::Frozen => 0xCA_DC_F0,
            Self::Ashen => 0x8C7464,
            Self::Crags => 0x9D_A7_B2,
            Self::Dunes => 0xE2_C8_90,
            Self::Steppe => 0xDC_C2_8A,
            Self::Jungle => 0x6C_8E_5A,
            Self::Sea => 0x90_A8_C2,
            Self::Mushroom => 0x9C_7C_A4,
            Self::Cavern => 0x55_60_5A,
            Self::Deep => 0x10_18_20,
            Self::Crystal => 0x8C_6C_DA,
        }
    }

    /// Atmospheric fog tint blend weight (`0.0..=1.0`).
    #[inline]
    #[must_use]
    pub const fn fog_tint(self) -> f32 {
        match self {
            Self::Heartland => 0.08,
            Self::Wildwood => 0.28,
            Self::Marsh | Self::Ashen => 0.50,
            Self::Frozen => 0.40,
            Self::Crags => 0.18,
            Self::Dunes | Self::Mushroom => 0.30,
            Self::Steppe => 0.14,
            Self::Jungle => 0.22,
            Self::Sea => 0.10,
            Self::Cavern => 0.12,
            Self::Deep => 0.00,
            Self::Crystal => 0.42,
        }
    }

    /// Distance in blocks where regional haze closes (`0.0` = clear air).
    #[inline]
    #[must_use]
    pub const fn fog_end(self) -> f32 {
        match self {
            Self::Heartland | Self::Steppe | Self::Sea | Self::Cavern | Self::Deep => 0.0,
            Self::Wildwood => 460.0,
            Self::Marsh => 150.0,
            Self::Frozen => 300.0,
            Self::Ashen => 210.0,
            Self::Crags => 640.0,
            Self::Dunes => 380.0,
            Self::Jungle => 420.0,
            Self::Mushroom => 360.0,
            Self::Crystal => 140.0,
        }
    }

    /// Watercolour parchment world-map ink RGB (`0xRRGGBB`).
    #[inline]
    #[must_use]
    pub const fn map_ink(self) -> u32 {
        match self {
            Self::Heartland => 0x5A_42_20,
            Self::Wildwood => 0x2F_4A_2A,
            Self::Marsh => 0x40_50_2A,
            Self::Frozen => 0x3A_5A_7A,
            Self::Ashen => 0x6A_34_20,
            Self::Crags => 0x4A_4E_58,
            Self::Dunes => 0x7A_5A_28,
            Self::Steppe => 0x6E_54_28,
            Self::Jungle => 0x2E_5A_2A,
            Self::Sea => 0x2A_4A_6E,
            Self::Mushroom => 0x5A_3A_60,
            Self::Cavern => 0x3A_3A_3A,
            Self::Deep => 0x1A_2A_3A,
            Self::Crystal => 0x4A_2A_7A,
        }
    }

    /// True for subsurface regions (`CAVERN`, `DEEP`, `CRYSTAL`).
    #[inline]
    #[must_use]
    pub const fn is_underground(self) -> bool {
        matches!(self, Self::Cavern | Self::Deep | Self::Crystal)
    }

    /// Regional surface/underground feature family for `PunyPumpkin` chunk decoration.
    #[inline]
    #[must_use]
    pub const fn feature_hint(self) -> RegionalFeatureHint {
        match self {
            Self::Marsh => RegionalFeatureHint::MarshGrowth,
            Self::Ashen => RegionalFeatureHint::Ashfall,
            Self::Frozen => RegionalFeatureHint::Rime,
            Self::Crystal => RegionalFeatureHint::CrystalGrowth,
            _ => RegionalFeatureHint::None,
        }
    }
}

/// Guildmark regional terrain dressing category (mirrors `RegionTerrain.kt`'s 4 feature families).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RegionalFeatureHint {
    None,
    /// `bog_rot`, `bog_lantern`, `cattails` (stand-in vanilla marsh flora until Phase C registries).
    MarshGrowth,
    /// `ash`, `charred_log`, `ember_vent`.
    Ashfall,
    /// `icicle`, `hoarfrost`.
    Rime,
    /// `glimmerstone`, `glimmer_crystal`, `*_glimmer_cluster`.
    CrystalGrowth,
}

/// Resolved region classification for one surface column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegionSample {
    /// Named region, or `None` on river/beach/stony-shore seams between regions.
    pub kind: Option<RegionKind>,
    /// True when this column is a river, lake, beach, or stony shore seam.
    pub is_seam: bool,
    /// Progression tier (`Tier1`, `Tier2`, or `Tier3`).
    pub tier: ProgressionTier,
}

/// Deterministically resolves Guildmark's surface [`RegionSample`] from a post-ring [`RtfColumn`].
#[expect(clippy::too_many_lines)]
#[must_use]
pub fn resolve_surface_region(
    col: &RtfColumn,
    x: i32,
    z: i32,
    seed: i64,
    tier: ProgressionTier,
) -> RegionSample {
    // 1. Rivers, lakes, and narrow coastal beaches act as seams between named regions.
    if col.terrain.is_river()
        || col.terrain.is_lake()
        || (col.terrain == TerrainType::Beach && col.surface_y <= col.sea_level + 6)
    {
        return RegionSample {
            kind: None,
            is_seam: true,
            tier,
        };
    }

    // 2. Open ocean vs frozen ocean vs rare Tier 3 oceanic mushroom isles.
    if col.terrain.is_ocean() || col.surface_y < col.sea_level - 1 {
        let kind = if col.temperature < 0.20 {
            RegionKind::Frozen
        } else {
            RegionKind::Sea
        };
        return RegionSample {
            kind: Some(kind),
            is_seam: false,
            tier,
        };
    }

    // Rare Tier 3 isolated oceanic fungal islands.
    if tier == ProgressionTier::Tier3
        && col.continent_edge < 0.56
        && col.moisture > 0.65
        && hash_2d(seed ^ 0x51a7_33c9, x >> 9, z >> 9).trailing_zeros() >= 6
    {
        return RegionSample {
            kind: Some(RegionKind::Mushroom),
            is_seam: false,
            tier,
        };
    }

    // 3. Wetlands & marshes.
    if col.terrain.is_wetland() {
        return RegionSample {
            kind: Some(RegionKind::Marsh),
            is_seam: false,
            tier,
        };
    }

    // 4. Volcanic calderas & badlands -> ASHEN.
    if matches!(
        col.terrain,
        TerrainType::Badlands | TerrainType::Volcano | TerrainType::VolcanoPipe
    ) {
        return RegionSample {
            kind: Some(RegionKind::Ashen),
            is_seam: false,
            tier,
        };
    }

    // 5. High alpine peaks & snowy slopes.
    if col.surface_y >= 290 {
        let kind = if col.temperature < 0.42 || col.has_snow {
            RegionKind::Frozen
        } else {
            RegionKind::Crags
        };
        return RegionSample {
            kind: Some(kind),
            is_seam: false,
            tier,
        };
    }

    if col.surface_y >= 225 {
        let kind = if col.has_snow || col.temperature < 0.34 {
            RegionKind::Frozen
        } else if col.gradient > 0.42 || col.terrain.is_mountain() {
            RegionKind::Crags
        } else {
            RegionKind::Heartland
        };
        return RegionSample {
            kind: Some(kind),
            is_seam: false,
            tier,
        };
    }

    // 6. Whittaker climate biome -> Guildmark RegionKind.
    let kind = match col.biome {
        BiomeType::Tundra => RegionKind::Frozen,
        BiomeType::Alpine => {
            if col.temperature < 0.38 || col.has_snow {
                RegionKind::Frozen
            } else {
                RegionKind::Crags
            }
        }
        BiomeType::Taiga => {
            if col.temperature < 0.24 {
                RegionKind::Frozen
            } else {
                RegionKind::Wildwood
            }
        }
        BiomeType::ColdSteppe => {
            if col.surface_y > 140 || col.gradient > 0.35 {
                RegionKind::Crags
            } else {
                RegionKind::Wildwood
            }
        }
        BiomeType::TemperateRainforest => RegionKind::Wildwood,
        BiomeType::TemperateForest | BiomeType::Grassland => {
            if col.gradient > 0.48 && col.surface_y > 155 {
                RegionKind::Crags
            } else {
                RegionKind::Heartland
            }
        }
        BiomeType::Steppe => RegionKind::Steppe,
        BiomeType::Savanna => {
            if tier == ProgressionTier::Tier3 && col.surface_y > 145 {
                RegionKind::Ashen
            } else {
                RegionKind::Steppe
            }
        }
        BiomeType::Desert => RegionKind::Dunes,
        BiomeType::TropicalRainforest => RegionKind::Jungle,
    };

    RegionSample {
        kind: Some(kind),
        is_seam: false,
        tier,
    }
}

/// Deterministically resolves underground regions (`CAVERN`, `DEEP`, `CRYSTAL`) below `surface_y`.
#[must_use]
pub fn resolve_underground_region(
    seed: i64,
    x: i32,
    y: i32,
    z: i32,
    surface_y: i32,
) -> Option<RegionKind> {
    if y >= surface_y - 24 {
        return None;
    }
    // Seed-deterministic deep crystal cavern pockets below select 512x512 macro cells.
    if y <= 12 && hash_2d(seed ^ 0x7c3e_19ab, x >> 9, z >> 9).trailing_zeros() >= 3 {
        return Some(RegionKind::Crystal);
    }
    if y <= -16 && hash_2d(seed ^ 0x2f1d_8821, x >> 8, z >> 8).trailing_zeros() >= 2 {
        return Some(RegionKind::Deep);
    }
    Some(RegionKind::Cavern)
}

#[inline]
pub(crate) const fn hash_2d(seed: i64, x: i32, z: i32) -> u64 {
    let mut h = (seed as u64)
        ^ ((x as u32 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15))
        ^ ((z as u32 as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f));
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ (h >> 31)
}
