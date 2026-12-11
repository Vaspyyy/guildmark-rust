//! Deterministic pure-math macro landmark survey, pre-chunk site flattening, and harbour carving
//! for `WorldgenVersion::V2`.
//!
//! Coordinates are evaluated strictly from `(seed, WorldgenVersion::V2)` and coarse `RtfWorld`
//! samples so both `PunyPumpkin` (chunk generation) and `PunyHorizon` (256-chunk Vulkan far-LODs)
//! produce identical terraces, roads, harbours, and horizon silhouettes with zero network sync.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use pumpkin_reterraforged::RtfWorld;
use pumpkin_reterraforged::cell::TerrainType;

use crate::region::hash_2d;
use crate::rings::apply_progression_rings;

/// Macro grid cell size in chunks (Villages, Roads, Wardfires).
pub const MACRO_CELL_CHUNKS: i32 = 96;
/// Macro grid cell size in blocks (`96 * 16 = 1,536`).
pub const MACRO_CELL_BLOCKS: i32 = MACRO_CELL_CHUNKS * 16;

/// Super-cell stride for Grand Capitals (`3 * 1,536 = 4,608` blocks = `288` chunks between Capitals!)
/// so even at 256-chunk far-LOD view distance only one Grand Capital commands the horizon at a time.
pub const CAPITAL_SUPER_STRIDE: i32 = 3;

/// Super-cell stride for Era V World-Wonders (`2 * 1,536 = 3,072` blocks).
pub const WONDER_SUPER_STRIDE: i32 = 2;

/// Capital inner citadel keep plinth radius (blocks).
pub const CAPITAL_KEEP_RADIUS: f32 = 36.0;
/// Capital inner paved courtyard radius (blocks).
pub const CAPITAL_PLAZA_RADIUS: f32 = 62.0;
/// Capital curtain wall centerline radius (blocks).
pub const CAPITAL_WALL_RADIUS: f32 = 161.0;
/// Capital main walled city terrace radius (blocks).
pub const CAPITAL_TERRACE_RADIUS: f32 = 176.0;
/// Capital outer smoothstep blend skirt radius (blocks).
pub const CAPITAL_BLEND_RADIUS: f32 = 256.0;

/// Village flat green radius (blocks).
pub const VILLAGE_FLAT_RADIUS: f32 = 30.0;
/// Village smoothstep blend skirt radius (blocks).
pub const VILLAGE_BLEND_RADIUS: f32 = 56.0;

/// Road flat carriageway half-width (blocks).
pub const ROAD_HALF_WIDTH: f32 = 2.4;
/// Road smoothstep embankment/cut skirt half-width (blocks).
pub const ROAD_BLEND_HALF_WIDTH: f32 = 7.5;

/// Wardfire flagstone dais radius (blocks).
pub const WARDFIRE_FLAT_RADIUS: f32 = 5.5;
/// Wardfire blend skirt radius (blocks).
pub const WARDFIRE_BLEND_RADIUS: f32 = 11.5;

/// Era V World-Wonder foundation plinth radius (blocks).
pub const WONDER_FLAT_RADIUS: f32 = 24.0;
/// Era V World-Wonder smoothstep blend radius (blocks).
pub const WONDER_BLEND_RADIUS: f32 = 46.0;

/// Cardinal harbour direction for coastal Capitals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum HarbourDir {
    East = 0,
    West = 1,
    South = 2,
    North = 3,
}

impl HarbourDir {
    #[inline]
    #[must_use]
    pub const fn unit_vec(self) -> (f32, f32) {
        match self {
            Self::East => (1.0, 0.0),
            Self::West => (-1.0, 0.0),
            Self::South => (0.0, 1.0),
            Self::North => (0.0, -1.0),
        }
    }
}

/// A deterministically surveyed walled Grand Capital site.
#[derive(Clone, Copy, Debug)]
pub struct CapitalSite {
    pub x: i32,
    pub z: i32,
    pub base_y: i32,
    pub keep_y: i32,
    pub harbour: Option<HarbourDir>,
    pub macro_x: i32,
    pub macro_z: i32,
}

/// A deterministically surveyed Village site.
#[derive(Clone, Copy, Debug)]
pub struct VillageSite {
    pub x: i32,
    pub z: i32,
    pub base_y: i32,
    pub is_starter: bool,
}

/// One node along a dense, terrain-hugging inter-settlement road spline.
#[derive(Clone, Copy, Debug)]
pub struct RoadNode {
    pub x: f32,
    pub z: f32,
    pub y: f32,
}

/// Piecewise-linear road connecting a Village to a Capital or neighboring Village.
#[derive(Clone, Debug)]
pub struct RoadSegment {
    pub min_x: i32,
    pub max_x: i32,
    pub min_z: i32,
    pub max_z: i32,
    pub nodes: Vec<RoadNode>,
}

/// A deterministically placed roadside/overlook Wardfire shrine site.
#[derive(Clone, Copy, Debug)]
pub struct WardfireSite {
    pub x: i32,
    pub z: i32,
    pub base_y: i32,
}

/// A deterministically surveyed Era V World-Wonder plinth site.
#[derive(Clone, Copy, Debug)]
pub struct WonderSite {
    pub wonder_id: u8,
    pub x: i32,
    pub z: i32,
    pub base_y: i32,
}

/// Surface dressing tag returned alongside flattened height so `PunyPumpkin` and `PunyHorizon`
/// know when a column belongs to a road, city avenue/plaza, Wardfire dais, or Wonder plinth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LandmarkSurface {
    None,
    CapitalKeepPlinth,
    CapitalPlaza,
    CapitalWallFootprint,
    CapitalTerrace,
    CapitalHarbourQuay,
    VillageGreen,
    RoadSurface,
    WardfireDais { center_x: i32, center_z: i32 },
    WonderPlinth { wonder_id: u8 },
}

/// Cached macro landmark survey for one `1,536 x 1,536` block region.
#[derive(Debug)]
pub struct MacroRegion {
    pub macro_x: i32,
    pub macro_z: i32,
    pub capital: Option<CapitalSite>,
    pub villages: Vec<VillageSite>,
    pub roads: Vec<RoadSegment>,
    pub wardfires: Vec<WardfireSite>,
    pub wonder: Option<WonderSite>,
}

type MacroCellEntry = Arc<OnceLock<Arc<MacroRegion>>>;
type MacroCellShard = RwLock<HashMap<(i32, i32), MacroCellEntry>>;

/// Thread-safe, single-flight cache of [`MacroRegion`] landmark surveys.
pub struct LandmarkCache {
    shards: [MacroCellShard; 16],
}

impl Default for LandmarkCache {
    fn default() -> Self {
        Self::new()
    }
}

impl LandmarkCache {
    #[must_use]
    pub fn new() -> Self {
        Self {
            shards: std::array::from_fn(|_| RwLock::new(HashMap::new())),
        }
    }

    #[inline]
    fn shard_idx(mx: i32, mz: i32) -> usize {
        ((mx.wrapping_mul(73_856_093) ^ mz.wrapping_mul(19_349_663)) as usize) & 15
    }

    /// Retrieves or computes the [`MacroRegion`] for macro cell `(mx, mz)`.
    #[must_use]
    pub fn get_or_build(
        &self,
        mx: i32,
        mz: i32,
        rtf: &RtfWorld,
        seed: i64,
    ) -> Arc<MacroRegion> {
        let shard = &self.shards[Self::shard_idx(mx, mz)];
        let cell_lock = {
            if let Ok(guard) = shard.read()
                && let Some(existing) = guard.get(&(mx, mz))
            {
                Arc::clone(existing)
            } else {
                match shard.write() {
                    Ok(mut guard) => Arc::clone(
                        guard
                            .entry((mx, mz))
                            .or_insert_with(|| Arc::new(OnceLock::new())),
                    ),
                    Err(_) => return Arc::new(survey_macro_region(mx, mz, rtf, seed)),
                }
            }
        };
        Arc::clone(cell_lock.get_or_init(|| Arc::new(survey_macro_region(mx, mz, rtf, seed))))
    }
}

/// Converts a block coordinate to its containing macro cell index.
#[inline]
#[must_use]
pub const fn block_to_macro(coord: i32) -> i32 {
    coord.div_euclid(MACRO_CELL_BLOCKS)
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn sample_v2_raw(rtf: &RtfWorld, seed: i64, x: i32, z: i32) -> (i32, bool, bool, f32) {
    let mut col = rtf.sample_column_fast_lod(x, z);
    let _ = apply_progression_rings(seed, x, z, &mut col);
    let is_ocean = col.terrain.is_ocean();
    let is_water = col.terrain.is_submerged() || col.surface_y <= rtf.levels.water_level + 1;
    (col.surface_y, is_water, is_ocean, col.gradient)
}

/// Strict open-ocean harbour detector: ONLY approves a coastal harbour when a wide 3-ray
/// seaward fan opens onto genuine deep ocean (`terrain.is_ocean()`), never an inland river
/// or high plateau.
fn detect_harbour_dir(
    rtf: &RtfWorld,
    seed: i64,
    cx: i32,
    cz: i32,
    base_y: i32,
) -> Option<HarbourDir> {
    let sea = rtf.levels.water_level;
    // Never carve a harbour basin down from a high hill/plateau (> 15 blocks above sea level).
    if base_y > sea + 15 {
        return None;
    }

    let dirs = [
        HarbourDir::East,
        HarbourDir::West,
        HarbourDir::South,
        HarbourDir::North,
    ];
    let mut best: Option<(i32, HarbourDir)> = None;
    for dir in dirs {
        let (dx, dz) = dir.unit_vec();
        let (px, pz) = (-dz, dx);
        let mut ocean_hits = 0i32;
        for &dist in &[200.0f32, 260.0, 330.0, 410.0] {
            for &lat in &[-56.0f32, 0.0, 56.0] {
                let sx = cx + (dx * dist + px * lat) as i32;
                let sz = cz + (dz * dist + pz * lat) as i32;
                let (sy, _, is_ocean, _) = sample_v2_raw(rtf, seed, sx, sz);
                if is_ocean && sy <= sea - 4 {
                    ocean_hits += 1;
                }
            }
        }
        // Require at least 10 of 12 wide-fan probes to hit true open ocean!
        if ocean_hits >= 10 && best.is_none_or(|(bh, _)| ocean_hits > bh) {
            best = Some((ocean_hits, dir));
        }
    }
    best.map(|(_, d)| d)
}

#[inline]
const fn cell_allows_capital(mx: i32, mz: i32) -> bool {
    mx.rem_euclid(CAPITAL_SUPER_STRIDE) == 0 && mz.rem_euclid(CAPITAL_SUPER_STRIDE) == 0
}

#[inline]
const fn cell_allows_wonder(mx: i32, mz: i32) -> bool {
    mx.rem_euclid(WONDER_SUPER_STRIDE) == 0 && mz.rem_euclid(WONDER_SUPER_STRIDE) == 0
}

#[expect(clippy::too_many_lines)]
fn survey_macro_region(mx: i32, mz: i32, rtf: &RtfWorld, seed: i64) -> MacroRegion {
    let min_x = mx * MACRO_CELL_BLOCKS;
    let min_z = mz * MACRO_CELL_BLOCKS;
    let max_x = min_x + MACRO_CELL_BLOCKS;
    let max_z = min_z + MACRO_CELL_BLOCKS;
    let sea = rtf.levels.water_level;

    // 1. Survey Grand Capital site ONLY on the 3x3 continental super-grid (~4,608 blocks apart!)
    let mut best_cap: Option<(f32, CapitalSite)> = None;
    if cell_allows_capital(mx, mz) {
        let margin = 300;
        let span = MACRO_CELL_BLOCKS - margin * 2;
        let grid_n = 7;
        for gz in 0..grid_n {
            for gx in 0..grid_n {
                let jitter_h = hash_2d(seed ^ 0x1a2b_3c4d, mx * 16 + gx, mz * 16 + gz);
                let jx = ((jitter_h & 0x3f) as i32) - 32;
                let jz = (((jitter_h >> 8) & 0x3f) as i32) - 32;
                let cx = (min_x + margin + (gx * span) / (grid_n - 1) + jx)
                    .clamp(min_x + margin, max_x - margin);
                let cz = (min_z + margin + (gz * span) / (grid_n - 1) + jz)
                    .clamp(min_z + margin, max_z - margin);

                // In starter cell (0,0), keep the southwest corner clear for spawn & starter village,
                // placing the Heartland Grand Capital dramatically across the valley (~700..1,250 blocks).
                if mx == 0 && mz == 0 {
                    let dist_spawn_corner = (((cx - 260) as f64).hypot((cz - 260) as f64)) as f32;
                    if !(620.0..=1_350.0).contains(&dist_spawn_corner) {
                        continue;
                    }
                }

                let (y, is_water, _, grad) = sample_v2_raw(rtf, seed, cx, cz);
                if is_water || y < sea + 4 || y > sea + 105 || grad > 0.38 {
                    continue;
                }

                let mut max_diff = 0i32;
                let mut land_rim = 0i32;
                for (ox, oz) in [(140, 0), (-140, 0), (0, 140), (0, -140)] {
                    let (ry, rw, _, _) = sample_v2_raw(rtf, seed, cx + ox, cz + oz);
                    if !rw {
                        land_rim += 1;
                    }
                    max_diff = max_diff.max((ry - y).abs());
                }
                if land_rim < 3 {
                    continue;
                }

                let base_y = y.clamp(sea + 6, sea + 92);
                let harbour = detect_harbour_dir(rtf, seed, cx, cz, base_y);
                let harbour_bonus = if harbour.is_some() { -14.0 } else { 0.0 };
                let elev_pen = ((base_y - (sea + 20)).abs() as f32) * 0.45;
                let score = grad * 60.0 + max_diff as f32 * 0.75 + elev_pen + harbour_bonus;

                let site = CapitalSite {
                    x: cx,
                    z: cz,
                    base_y,
                    keep_y: base_y + 8,
                    harbour,
                    macro_x: mx,
                    macro_z: mz,
                };
                if best_cap.is_none_or(|(bs, _)| score < bs) {
                    best_cap = Some((score, site));
                }
            }
        }
    }
    let capital = best_cap.map(|(_, s)| s);

    // 2. Survey Villages (strictly inside [min+120 .. max-120] so roads & villages NEVER clip
    //    across macro-cell borders!).
    let mut villages = Vec::with_capacity(6);
    let sub_size = MACRO_CELL_BLOCKS / 3;
    for sz_idx in 0..3 {
        for sx_idx in 0..3 {
            // Sparsen non-capital countryside villages slightly (~60% occupancy) for organic scale.
            let cell_h = hash_2d(
                seed ^ 0x6677_8899,
                mx * 3 + sx_idx,
                mz * 3 + sz_idx,
            );
            if capital.is_none() && (cell_h % 5) < 2 {
                continue;
            }
            let mut best_v: Option<(f32, VillageSite)> = None;
            for attempt in 0..5i32 {
                let ah = hash_2d(cell_h as i64, attempt, sx_idx * 7 + sz_idx);
                let off_x = 96 + ((ah & 0xff) as i32 % (sub_size - 192).max(1));
                let off_z = 96 + (((ah >> 12) & 0xff) as i32 % (sub_size - 192).max(1));
                let vx = (min_x + sx_idx * sub_size + off_x).clamp(min_x + 128, max_x - 128);
                let vz = (min_z + sz_idx * sub_size + off_z).clamp(min_z + 128, max_z - 128);

                if let Some(cap) = capital {
                    let dc = ((vx - cap.x) as f64).hypot((vz - cap.z) as f64);
                    if dc < 360.0 {
                        continue;
                    }
                }
                let (vy, is_water, _, grad) = sample_v2_raw(rtf, seed, vx, vz);
                if is_water || vy < sea + 3 || vy > sea + 120 || grad > 0.34 {
                    continue;
                }
                let score = grad * 50.0 + ((vy - (sea + 18)).abs() as f32) * 0.35;
                let site = VillageSite {
                    x: vx,
                    z: vz,
                    base_y: vy,
                    is_starter: false,
                };
                if best_v.is_none_or(|(bs, _)| score < bs) {
                    best_v = Some((score, site));
                }
            }
            if let Some((_, v)) = best_v {
                villages.push(v);
            }
        }
    }

    // Guarantee a welcoming starter village strictly INSIDE cell (0,0) near (280, 280).
    if mx == 0 && mz == 0 {
        let mut best_starter: Option<(f32, VillageSite)> = None;
        for step in 0..24i32 {
            let angle = (step as f32 / 24.0) * std::f32::consts::TAU;
            for &r in &[100.0f32, 160.0, 220.0] {
                let vx = (280 + (r * angle.cos()) as i32).clamp(140, 560);
                let vz = (280 + (r * angle.sin()) as i32).clamp(140, 560);
                if let Some(cap) = capital
                    && ((vx - cap.x) as f64).hypot((vz - cap.z) as f64) < 360.0
                {
                    continue;
                }
                let (vy, is_water, _, grad) = sample_v2_raw(rtf, seed, vx, vz);
                if is_water || vy < sea + 3 || vy > sea + 75 || grad > 0.30 {
                    continue;
                }
                let score = grad * 60.0 + r * 0.04;
                let site = VillageSite {
                    x: vx,
                    z: vz,
                    base_y: vy,
                    is_starter: true,
                };
                if best_starter.is_none_or(|(bs, _)| score < bs) {
                    best_starter = Some((score, site));
                }
            }
        }
        if let Some((_, starter)) = best_starter {
            villages.retain(|v| ((v.x - starter.x) as f64).hypot((v.z - starter.z) as f64) > 180.0);
            villages.insert(0, starter);
        }
    }

    // 3. Build dense, terrain-hugging King's Roads ONLY into a Capital (or starter village pair),
    //    never across sheer cliffs or deep oceans, and strictly bounded inside this macro cell!
    let mut roads = Vec::new();
    let mut wardfires = Vec::new();

    if let Some(cap) = capital {
        let mut by_dist: Vec<(f64, VillageSite)> = villages
            .iter()
            .copied()
            .map(|v| (((v.x - cap.x) as f64).hypot((v.z - cap.z) as f64), v))
            .collect();
        by_dist.sort_by(|a, b| a.0.total_cmp(&b.0));

        for (idx, (dist, v)) in by_dist.into_iter().take(4).enumerate() {
            if dist < 240.0 || dist > 1_100.0 {
                continue;
            }
            if let Some(seg) = build_road_spline(
                rtf,
                seed ^ ((idx as i64) * 0x91e1),
                v.x,
                v.z,
                v.base_y,
                cap.x,
                cap.z,
                cap.base_y,
                VILLAGE_FLAT_RADIUS + 4.0,
                CAPITAL_TERRACE_RADIUS - 4.0,
                min_x + 48,
                max_x - 48,
                min_z + 48,
                max_z - 48,
            ) {
                if let Some(mid) = seg.nodes.get(seg.nodes.len() / 2) {
                    let wx = mid.x as i32;
                    let wz = mid.z as i32;
                    let (wy, is_water, _, _) = sample_v2_raw(rtf, seed, wx, wz);
                    if !is_water && wy >= sea + 3 {
                        wardfires.push(WardfireSite {
                            x: wx,
                            z: wz,
                            base_y: mid.y.round() as i32,
                        });
                    }
                }
                roads.push(seg);
            }
        }
    } else if villages.len() >= 2 {
        // In non-capital countryside cells, place one scenic Wardfire shrine at the main village
        // overlook rather than stray disconnected roads to nowhere.
        let v0 = villages[0];
        let wx = (v0.x + 56).clamp(min_x + 128, max_x - 128);
        let wz = (v0.z + 40).clamp(min_z + 128, max_z - 128);
        let (wy, is_water, _, grad) = sample_v2_raw(rtf, seed, wx, wz);
        if !is_water && wy >= sea + 3 && grad < 0.35 {
            wardfires.push(WardfireSite {
                x: wx,
                z: wz,
                base_y: wy,
            });
        }
    }

    // 4. Survey 1 dramatic Era V World-Wonder overlook per 2x2 macro super-cell (~3,072 blocks).
    let mut best_wonder: Option<(f32, WonderSite)> = None;
    if cell_allows_wonder(mx, mz) {
        let wonder_id = if mx == 0 && mz == 0 {
            0
        } else {
            (hash_2d(seed ^ 0x7777_4242, mx, mz) & 63) as u8
        };
        for gz in 1..6 {
            for gx in 1..6 {
                let wx = min_x + gx * (MACRO_CELL_BLOCKS / 6);
                let wz = min_z + gz * (MACRO_CELL_BLOCKS / 6);
                if let Some(cap) = capital
                    && ((wx - cap.x) as f64).hypot((wz - cap.z) as f64) < 400.0
                {
                    continue;
                }
                if villages
                    .iter()
                    .any(|v| ((wx - v.x) as f64).hypot((wz - v.z) as f64) < 160.0)
                {
                    continue;
                }
                let (wy, is_water, _, grad) = sample_v2_raw(rtf, seed, wx, wz);
                if is_water || wy < sea + 25 || wy > sea + 260 || grad > 0.50 {
                    continue;
                }
                let score = (wy as f32) - grad * 45.0;
                let site = WonderSite {
                    wonder_id,
                    x: wx,
                    z: wz,
                    base_y: wy,
                };
                if best_wonder.is_none_or(|(bs, _)| score > bs) {
                    best_wonder = Some((score, site));
                }
            }
        }
    }
    let wonder = best_wonder.map(|(_, w)| w);

    MacroRegion {
        macro_x: mx,
        macro_z: mz,
        capital,
        villages,
        roads,
        wardfires,
        wonder,
    }
}

/// Builds a dense (~8-block sample step), smoothly graded road spline strictly bounded inside
/// `[clamp_min_x..clamp_max_x] x [clamp_min_z..clamp_max_z]`. Returns `None` if the route
/// would cross deep open ocean or an impassable sheer cliff.
#[expect(clippy::too_many_arguments)]
fn build_road_spline(
    rtf: &RtfWorld,
    seed: i64,
    x0: i32,
    z0: i32,
    y0: i32,
    x1: i32,
    z1: i32,
    y1: i32,
    trim_start: f32,
    trim_end: f32,
    clamp_min_x: i32,
    clamp_max_x: i32,
    clamp_min_z: i32,
    clamp_max_z: i32,
) -> Option<RoadSegment> {
    let dx = (x1 - x0) as f32;
    let dz = (z1 - z0) as f32;
    let len = dx.hypot(dz);
    if len <= trim_start + trim_end + 32.0 {
        return None;
    }
    let ux = dx / len;
    let uz = dz / len;

    let sx = x0 as f32 + ux * trim_start;
    let sz = z0 as f32 + uz * trim_start;
    let ex = x1 as f32 - ux * trim_end;
    let ez = z1 as f32 - uz * trim_end;

    // Gentle organic curve kept strictly inside cell bounds so zero cross-cell road clipping occurs.
    let h = hash_2d(seed, x0 ^ z1, z0 ^ x1);
    let bend = (((h & 0xff) as f32 / 255.0) * 2.0 - 1.0) * (len * 0.12).clamp(16.0, 72.0);
    let mx = (f32::midpoint(sx, ex) - uz * bend).clamp(clamp_min_x as f32, clamp_max_x as f32);
    let mz = (f32::midpoint(sz, ez) + ux * bend).clamp(clamp_min_z as f32, clamp_max_z as f32);

    let eff_len = (ex - sx).hypot(ez - sz);
    let samples = ((eff_len / 8.0).ceil() as usize).clamp(16, 180);

    let sea = rtf.levels.water_level;
    let mut nodes = Vec::with_capacity(samples + 1);
    let mut min_x = i32::MAX;
    let mut max_x = i32::MIN;
    let mut min_z = i32::MAX;
    let mut max_z = i32::MIN;
    let mut ocean_steps = 0usize;

    for i in 0..=samples {
        let t = i as f32 / samples as f32;
        let omt = 1.0 - t;
        let px = (omt * omt * sx + 2.0 * omt * t * mx + t * t * ex)
            .clamp(clamp_min_x as f32, clamp_max_x as f32);
        let pz = (omt * omt * sz + 2.0 * omt * t * mz + t * t * ez)
            .clamp(clamp_min_z as f32, clamp_max_z as f32);
        let py = if i == 0 {
            y0 as f32
        } else if i == samples {
            y1 as f32
        } else {
            let (raw_y, _, is_ocean, _) = sample_v2_raw(rtf, seed, px as i32, pz as i32);
            if is_ocean && raw_y < sea - 3 {
                ocean_steps += 1;
            }
            // Gently bridge narrow streams at sea+2 without carving trenches.
            raw_y.max(sea + 2) as f32
        };
        min_x = min_x.min(px.floor() as i32 - 12);
        max_x = max_x.max(px.ceil() as i32 + 12);
        min_z = min_z.min(pz.floor() as i32 - 12);
        max_z = max_z.max(pz.ceil() as i32 + 12);
        nodes.push(RoadNode {
            x: px,
            z: pz,
            y: py,
        });
    }

    // Abort road if it crosses wide open ocean or an extreme vertical cliff (> 8 blocks per 8m step).
    if ocean_steps > 3 {
        return None;
    }

    // 3 Laplacian smoothing passes keep road gradients smooth & walkable while closely hugging hills.
    for _ in 0..3 {
        let prev = nodes.clone();
        for i in 1..samples {
            nodes[i].y = (prev[i - 1].y + prev[i].y * 2.0 + prev[i + 1].y) * 0.25;
        }
    }

    for pair in nodes.windows(2) {
        if (pair[1].y - pair[0].y).abs() > 7.5 {
            return None;
        }
    }

    Some(RoadSegment {
        min_x,
        max_x,
        min_z,
        max_z,
        nodes,
    })
}

/// Returns `true` when `(x, z)` lies inside a Guildmark landmark exclusion zone where vanilla
/// surface structures (villages, outposts, shipwrecks, temples, etc.) must NOT overlap.
#[must_use]
pub fn is_in_structure_exclusion(regions: &[Arc<MacroRegion>], x: i32, z: i32) -> bool {
    let fx = x as f32;
    let fz = z as f32;
    for reg in regions {
        if let Some(cap) = reg.capital
            && (fx - cap.x as f32).hypot(fz - cap.z as f32) <= CAPITAL_BLEND_RADIUS + 48.0
        {
            return true;
        }
        for v in &reg.villages {
            if (fx - v.x as f32).hypot(fz - v.z as f32) <= VILLAGE_BLEND_RADIUS + 32.0 {
                return true;
            }
        }
        for wf in &reg.wardfires {
            if (fx - wf.x as f32).hypot(fz - wf.z as f32) <= 28.0 {
                return true;
            }
        }
        if let Some(w) = reg.wonder
            && (fx - w.x as f32).hypot(fz - w.z as f32) <= WONDER_BLEND_RADIUS + 32.0
        {
            return true;
        }
    }
    false
}

/// Evaluates deterministic pre-chunk height flattening & surface tagging for `(x, z)` from
/// overlapping [`MacroRegion`]s. Identical in both `sample_column` and `sample_column_fast_lod`!
#[expect(clippy::too_many_lines)]
#[must_use]
pub fn apply_landmark_flattening(
    regions: &[Arc<MacroRegion>],
    x: i32,
    z: i32,
    base_y: i32,
    sea_level: i32,
    terrain: TerrainType,
) -> (i32, LandmarkSurface) {
    let fx = x as f32;
    let fz = z as f32;
    let mut y = base_y as f32;
    let mut surface = LandmarkSurface::None;

    for reg in regions {
        // 1. Grand Capital flattening + optional smooth coastal ocean harbour
        if let Some(cap) = reg.capital {
            let dx = fx - cap.x as f32;
            let dz = fz - cap.z as f32;
            let dist = dx.hypot(dz);
            if dist <= CAPITAL_BLEND_RADIUS {
                let mut target_y = if dist <= CAPITAL_KEEP_RADIUS {
                    cap.keep_y as f32
                } else if dist <= CAPITAL_PLAZA_RADIUS {
                    let t = smoothstep(CAPITAL_KEEP_RADIUS, CAPITAL_KEEP_RADIUS + 14.0, dist);
                    cap.keep_y as f32 * (1.0 - t) + (cap.base_y + 2) as f32 * t
                } else {
                    let t = smoothstep(CAPITAL_PLAZA_RADIUS, CAPITAL_PLAZA_RADIUS + 16.0, dist);
                    (cap.base_y + 2) as f32 * (1.0 - t) + cap.base_y as f32 * t
                };

                // Optional coastal open-ocean harbour graded smoothly into the shore
                let mut is_harbour_quay = false;
                if let Some(hdir) = cap.harbour {
                    let (hx, hz) = hdir.unit_vec();
                    let along = dx * hx + dz * hz;
                    let perp = (dx * -hz + dz * hx).abs();
                    if along > 125.0 && along < 245.0 && perp < 44.0 {
                        let quay_y = (sea_level + 2) as f32;
                        let basin_y = (sea_level - 4) as f32;
                        let edge_blend = (1.0 - smoothstep(32.0, 44.0, perp))
                            * smoothstep(125.0, 148.0, along);
                        if along > 172.0 && perp < 24.0 {
                            let b = smoothstep(172.0, 186.0, along)
                                * (1.0 - smoothstep(18.0, 24.0, perp));
                            target_y = target_y * (1.0 - edge_blend)
                                + (quay_y * (1.0 - b) + basin_y * b) * edge_blend;
                        } else {
                            target_y = target_y * (1.0 - edge_blend) + quay_y * edge_blend;
                            if edge_blend > 0.65 && target_y >= sea_level as f32 {
                                is_harbour_quay = true;
                            }
                        }
                    }
                }

                let weight = 1.0 - smoothstep(CAPITAL_TERRACE_RADIUS, CAPITAL_BLEND_RADIUS, dist);
                y = y * (1.0 - weight) + target_y * weight;

                let on_cardinal_avenue =
                    dist <= CAPITAL_TERRACE_RADIUS - 4.0 && (dx.abs() <= 4.5 || dz.abs() <= 4.5);

                if is_harbour_quay {
                    surface = LandmarkSurface::CapitalHarbourQuay;
                } else if dist <= CAPITAL_KEEP_RADIUS {
                    surface = LandmarkSurface::CapitalKeepPlinth;
                } else if (CAPITAL_WALL_RADIUS - 3.5..=CAPITAL_WALL_RADIUS + 3.5).contains(&dist)
                    && !on_cardinal_avenue
                {
                    surface = LandmarkSurface::CapitalWallFootprint;
                } else if dist <= CAPITAL_PLAZA_RADIUS || on_cardinal_avenue {
                    surface = LandmarkSurface::CapitalPlaza;
                } else if dist <= CAPITAL_TERRACE_RADIUS {
                    // Lush grass inside outer city wards (not a bare concrete circle!)
                    surface = LandmarkSurface::CapitalTerrace;
                }
                return (y.round() as i32, surface);
            }
        }

        // 2. Village flattening
        for v in &reg.villages {
            let dist = (fx - v.x as f32).hypot(fz - v.z as f32);
            if dist <= VILLAGE_BLEND_RADIUS {
                let weight = 1.0 - smoothstep(VILLAGE_FLAT_RADIUS, VILLAGE_BLEND_RADIUS, dist);
                y = y * (1.0 - weight) + v.base_y as f32 * weight;
                if dist <= VILLAGE_FLAT_RADIUS {
                    surface = LandmarkSurface::VillageGreen;
                }
            }
        }

        // 3. Wardfire flagstone dais
        for wf in &reg.wardfires {
            let dist = (fx - wf.x as f32).hypot(fz - wf.z as f32);
            if dist <= WARDFIRE_BLEND_RADIUS {
                let weight = 1.0 - smoothstep(WARDFIRE_FLAT_RADIUS, WARDFIRE_BLEND_RADIUS, dist);
                y = y * (1.0 - weight) + wf.base_y as f32 * weight;
                if dist <= WARDFIRE_FLAT_RADIUS {
                    surface = LandmarkSurface::WardfireDais {
                        center_x: wf.x,
                        center_z: wf.z,
                    };
                }
            }
        }

        // 4. Era V World-Wonder foundation plinth
        if let Some(w) = reg.wonder {
            let dist = (fx - w.x as f32).hypot(fz - w.z as f32);
            if dist <= WONDER_BLEND_RADIUS {
                let weight = 1.0 - smoothstep(WONDER_FLAT_RADIUS, WONDER_BLEND_RADIUS, dist);
                y = y * (1.0 - weight) + w.base_y as f32 * weight;
                if dist <= WONDER_FLAT_RADIUS {
                    surface = LandmarkSurface::WonderPlinth {
                        wonder_id: w.wonder_id,
                    };
                }
            }
        }

        // 5. Dense terrain-hugging Road grading & surface dressing
        if surface == LandmarkSurface::None && !terrain.is_ocean() {
            for road in &reg.roads {
                if x < road.min_x || x > road.max_x || z < road.min_z || z > road.max_z {
                    continue;
                }
                if let Some((dist, road_y)) = closest_point_on_road(road, fx, fz)
                    && dist <= ROAD_BLEND_HALF_WIDTH
                {
                    let weight = 1.0 - smoothstep(ROAD_HALF_WIDTH, ROAD_BLEND_HALF_WIDTH, dist);
                    y = y * (1.0 - weight) + road_y * weight;
                    if dist <= ROAD_HALF_WIDTH {
                        surface = LandmarkSurface::RoadSurface;
                    }
                }
            }
        }
    }

    (y.round() as i32, surface)
}

#[inline]
fn closest_point_on_road(road: &RoadSegment, px: f32, pz: f32) -> Option<(f32, f32)> {
    let mut best_d2 = f32::MAX;
    let mut best_y = 0.0f32;
    for pair in road.nodes.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let abx = b.x - a.x;
        let abz = b.z - a.z;
        let ab_len2 = abx * abx + abz * abz;
        if ab_len2 <= 1e-4 {
            continue;
        }
        let t = (((px - a.x) * abx + (pz - a.z) * abz) / ab_len2).clamp(0.0, 1.0);
        let qx = a.x + abx * t;
        let qz = a.z + abz * t;
        let d2 = (px - qx) * (px - qx) + (pz - qz) * (pz - qz);
        if d2 < best_d2 {
            best_d2 = d2;
            best_y = a.y + (b.y - a.y) * t;
        }
    }
    if best_d2 < ROAD_BLEND_HALF_WIDTH * ROAD_BLEND_HALF_WIDTH {
        Some((best_d2.sqrt(), best_y))
    } else {
        None
    }
}
