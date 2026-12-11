//! Smooth domain-warped radial progression rings & Tier 1 origin continent bias (`WorldgenVersion::V2`).

use pumpkin_reterraforged::RtfColumn;
use pumpkin_reterraforged::cell::{BiomeType, TerrainType};
use pumpkin_reterraforged::strata::SurfaceKind;

use crate::region::{ProgressionTier, hash_2d};

/// Inner radius (blocks) of Tier 1 (`HEARTLAND` + `WILDWOOD` origin continent).
pub const TIER1_RADIUS: f32 = 1_500.0;
/// Outer radius (blocks) of Tier 2 (`MARSH`, `STEPPE`, `DUNES`, `JUNGLE`, foothill `CRAGS`).
pub const TIER2_RADIUS: f32 = 3_000.0;
/// Amplitude (blocks) of organic low-frequency border warp so tiers follow natural geography.
const WARP_AMPLITUDE: f32 = 320.0;
/// Spatial wavelength (blocks) of the border warp field.
const WARP_CELL_SIZE: f32 = 768.0;

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn value_noise_2d(seed: i64, x: f32, z: f32) -> f32 {
    let gx = x.floor();
    let gz = z.floor();
    let ix = gx as i32;
    let iz = gz as i32;
    let fx = x - gx;
    let fz = z - gz;
    let u = fx * fx * (3.0 - 2.0 * fx);
    let v = fz * fz * (3.0 - 2.0 * fz);

    let corner = |cx: i32, cz: i32| -> f32 {
        let bits = (hash_2d(seed, cx, cz) >> 40) as u32;
        (bits as f32 / ((1u32 << 24) as f32)) * 2.0 - 1.0
    };

    let n00 = corner(ix, iz);
    let n10 = corner(ix + 1, iz);
    let n01 = corner(ix, iz + 1);
    let n11 = corner(ix + 1, iz + 1);
    let nx0 = n00 + (n10 - n00) * u;
    let nx1 = n01 + (n11 - n01) * u;
    nx0 + (nx1 - nx0) * v
}

/// Computes an organically warped radial distance from world origin `(0, 0)`.
#[inline]
#[must_use]
pub fn warped_radius(seed: i64, x: i32, z: i32) -> f32 {
    let raw_r = ((x as f64).hypot(z as f64)) as f32;
    let warp_n = value_noise_2d(
        seed ^ 0x3b8c_5127,
        x as f32 / WARP_CELL_SIZE,
        z as f32 / WARP_CELL_SIZE,
    );
    (raw_r + warp_n * WARP_AMPLITUDE).max(0.0)
}

/// Maps warped radial distance to Guildmark's three progression tiers.
#[inline]
#[must_use]
pub fn tier_for_radius(warped_r: f32) -> ProgressionTier {
    if warped_r < TIER1_RADIUS {
        ProgressionTier::Tier1
    } else if warped_r < TIER2_RADIUS {
        ProgressionTier::Tier2
    } else {
        ProgressionTier::Tier3
    }
}

/// Applies smooth `WorldgenVersion::V2` progression-ring climate and landform shaping to `col`.
///
/// - **Tier 1 (`0..1,500` warped blocks):** Guides inland climate gently toward lush `HEARTLAND`
///   and `WILDWOOD`, softens volcanic calderas/badlands near spawn, and keeps the central
///   origin basin scenic, dry, and navigable while preserving natural rivers, lakes, and ridges.
/// - **Tier 2 (`1,500..3,000` warped blocks):** Smoothly restores full `ReTerraForged` Whittaker
///   diversity (`MARSH`, `STEPPE`, `DUNES`, `JUNGLE`, `CRAGS`).
/// - **Tier 3 (`3,000+` warped blocks):** Unlocks full extreme `ASHEN`, `FROZEN`, towering
///   `CRAGS`, and Outer `SEA` amplitude.
pub fn apply_progression_rings(seed: i64, x: i32, z: i32, col: &mut RtfColumn) -> ProgressionTier {
    let wr = warped_radius(seed, x, z);
    let tier = tier_for_radius(wr);

    // Core origin-continent calming weight: 1.0 inside ~900 blocks, smoothly fading to 0.0 by 1,750.
    let core_bias = 1.0 - smoothstep(900.0, 1_750.0, wr);
    if core_bias > 0.001 && !col.terrain.is_ocean() && !col.terrain.is_river() && !col.terrain.is_lake() {
        // Pull extreme hot/frozen climate gently into lush Heartland/Wildwood temperate bands.
        let target_temp = col.temperature.clamp(0.36, 0.64);
        let target_moist = col.moisture.clamp(0.42, 0.78);
        col.temperature += (target_temp - col.temperature) * core_bias * 0.85;
        col.moisture += (target_moist - col.moisture) * core_bias * 0.80;

        // Soften harsh volcanic / badlands terrain right inside the Tier 1 starter realm.
        if matches!(
            col.terrain,
            TerrainType::Badlands | TerrainType::Volcano | TerrainType::VolcanoPipe
        ) && core_bias > 0.45
        {
            col.terrain = TerrainType::Hills1;
            if matches!(
                col.surface,
                SurfaceKind::BadlandsTerracotta
                    | SurfaceKind::VolcanoBlackstone
                    | SurfaceKind::VolcanoMagma
            ) {
                col.surface = SurfaceKind::Grass;
            }
        }

        // Gently calm ultra-steep 400+ block spikes strictly inside the starter ring so
        // starting villages and roads sit in playable rolling river valleys while mountains
        // still tower dramatically on the horizon!
        let max_core_y = 215 + ((1.0 - core_bias) * 260.0) as i32;
        if col.surface_y > max_core_y {
            let excess = (col.surface_y - max_core_y) as f32;
            col.surface_y = max_core_y + (excess * (1.0 - core_bias * 0.55)) as i32;
            if col.surface_y < 235 && col.temperature >= 0.35 {
                col.has_snow = false;
                col.snow_layers = 0;
            }
        }

        // Reclassify extreme Whittaker biomes into Heartland/Wildwood inside the starter core.
        if core_bias > 0.50 {
            col.biome = match col.biome {
                BiomeType::Desert | BiomeType::Savanna | BiomeType::Steppe => BiomeType::Grassland,
                BiomeType::Tundra | BiomeType::Alpine => BiomeType::TemperateForest,
                BiomeType::TropicalRainforest => BiomeType::TemperateRainforest,
                other => other,
            };
            if matches!(col.surface, SurfaceKind::Sand | SurfaceKind::RedSand)
                && col.terrain != TerrainType::Beach
                && col.surface_y > col.sea_level + 6
            {
                col.surface = SurfaceKind::Grass;
            }
        }
    }

    tier
}
