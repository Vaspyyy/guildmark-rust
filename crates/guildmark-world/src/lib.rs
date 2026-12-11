//! Canonical versioned Guildmark Fusion world engine shared identically by `PunyPumpkin`
//! (authoritative server) and `PunyHorizon` (256–512+ chunk Vulkan far-LOD client).

pub mod landmarks;
pub mod region;
pub mod region_names;
pub mod rings;
pub mod silhouette;
pub mod version;

use std::sync::Arc;

use pumpkin_reterraforged::cell::TerrainType;
use pumpkin_reterraforged::strata::{RockKind, SurfaceKind};
use pumpkin_reterraforged::tile::block_to_tile;
use pumpkin_reterraforged::{RtfColumn, RtfWorld};

pub use landmarks::{
    CAPITAL_BLEND_RADIUS, CAPITAL_SUPER_STRIDE, CAPITAL_WALL_RADIUS, CapitalSite, HarbourDir,
    LandmarkCache, LandmarkSurface, MACRO_CELL_BLOCKS, MACRO_CELL_CHUNKS, MacroRegion, RoadSegment,
    VillageSite, WardfireSite, WonderSite, block_to_macro, is_in_structure_exclusion,
};
pub use region::{
    ProgressionTier, RegionKind, RegionSample, RegionalFeatureHint, resolve_surface_region,
    resolve_underground_region,
};
pub use region_names::{region_cell_id, region_name, region_subtitle};
pub use rings::{TIER1_RADIUS, TIER2_RADIUS, tier_for_radius, warped_radius};
pub use silhouette::{
    ChunkStructureSpan, LodSilhouette, SilhouetteMaterial, sample_chunk_structure,
    sample_lod_silhouette,
};
pub use version::{
    CONTINENTAL_LOD_CHANNEL, ContinentalLodHandshake, HANDSHAKE_V3_LEN, HANDSHAKE_VERSION_V2,
    HANDSHAKE_VERSION_V3, WorldgenVersion,
};

/// Complete Guildmark column sample returned identically to `PunyPumpkin` and `PunyHorizon`.
#[derive(Clone, Copy, Debug)]
pub struct GuildmarkColumn {
    /// Post-ring, post-landmark-flattening `ReTerraForged` column.
    pub rtf: RtfColumn,
    /// Resolved Guildmark surface region (or seam) + progression tier.
    pub region: RegionSample,
    /// Landmark terrace/road/dais tag when inside a surveyed site.
    pub landmark: LandmarkSurface,
}

/// Summary of discovered nearby macro landmarks for telemetry, `/landmarks`, and E2E testing.
#[derive(Clone, Debug)]
pub struct NearbyLandmarks {
    pub nearest_capital: Option<CapitalSite>,
    pub nearest_village: Option<VillageSite>,
    pub nearest_wardfire: Option<WardfireSite>,
    pub nearest_wonder: Option<WonderSite>,
}

/// Thread-safe (`Send + Sync`) versioned Guildmark Fusion world generator.
pub struct GuildmarkWorld {
    version: WorldgenVersion,
    seed: i64,
    rtf: Arc<RtfWorld>,
    landmarks: LandmarkCache,
}

impl GuildmarkWorld {
    /// Creates a versioned Guildmark world generator.
    ///
    /// - [`WorldgenVersion::V1`] runs the frozen baseline `ReTerraForged` 0.0.36 engine verbatim.
    /// - [`WorldgenVersion::V2`] adds warped radial progression rings, 14 `RegionKind`s,
    ///   deterministic landmark flattening, roads, Wardfires, and far-LOD silhouettes.
    #[must_use]
    pub fn new(version: WorldgenVersion, seed: i64) -> Self {
        Self {
            version,
            seed,
            rtf: Arc::new(RtfWorld::new_titanic_1024(seed)),
            landmarks: LandmarkCache::new(),
        }
    }

    #[inline]
    #[must_use]
    pub const fn version(&self) -> WorldgenVersion {
        self.version
    }

    #[inline]
    #[must_use]
    pub const fn seed(&self) -> i64 {
        self.seed
    }

    #[inline]
    #[must_use]
    pub fn rtf(&self) -> &RtfWorld {
        &self.rtf
    }

    #[inline]
    #[must_use]
    pub fn min_y(&self) -> i32 {
        self.rtf.min_y
    }

    #[inline]
    #[must_use]
    pub fn max_y(&self) -> i32 {
        self.rtf.max_y
    }

    #[inline]
    #[must_use]
    pub fn sea_level(&self) -> i32 {
        self.rtf.levels.water_level
    }

    /// Builds a v3 wire handshake advertising this world's immutable version, seed, bounds,
    /// preset hash, era, and built Era V wonders.
    #[must_use]
    pub fn handshake(&self, world_era: u8, built_wonders_mask: u64) -> ContinentalLodHandshake {
        let height = self.rtf.max_y - self.rtf.min_y + 1;
        ContinentalLodHandshake::new(
            self.version,
            self.seed as u64,
            self.rtf.min_y,
            height,
            world_era,
            built_wonders_mask,
        )
    }

    /// Collects the `1..=4` macro regions whose landmark blend skirts can overlap `(x, z)`.
    fn regions_for_point(&self, x: i32, z: i32, pad: i32) -> Vec<Arc<MacroRegion>> {
        let mx0 = block_to_macro(x - pad);
        let mx1 = block_to_macro(x + pad);
        let mz0 = block_to_macro(z - pad);
        let mz1 = block_to_macro(z + pad);
        let mut out = Vec::with_capacity(4);
        for mz in mz0..=mz1 {
            for mx in mx0..=mx1 {
                out.push(self.landmarks.get_or_build(mx, mz, &self.rtf, self.seed));
            }
        }
        out
    }

    /// Collects macro regions whose landmarks can overlap chunk `(chunk_x, chunk_z)`.
    fn regions_for_chunk(&self, chunk_x: i32, chunk_z: i32) -> Vec<Arc<MacroRegion>> {
        let pad = CAPITAL_BLEND_RADIUS as i32 + 48;
        let base_x = chunk_x << 4;
        let base_z = chunk_z << 4;
        let mx0 = block_to_macro(base_x - pad);
        let mx1 = block_to_macro(base_x + 15 + pad);
        let mz0 = block_to_macro(base_z - pad);
        let mz1 = block_to_macro(base_z + 15 + pad);
        let mut out = Vec::with_capacity(4);
        for mz in mz0..=mz1 {
            for mx in mx0..=mx1 {
                out.push(self.landmarks.get_or_build(mx, mz, &self.rtf, self.seed));
            }
        }
        out
    }

    /// Returns `true` when `(x, z)` lies inside a Guildmark landmark exclusion zone where
    /// vanilla surface structures (villages, shipwrecks, outposts, temples) must NOT overlap.
    #[must_use]
    pub fn is_in_structure_exclusion(&self, x: i32, z: i32) -> bool {
        if self.version == WorldgenVersion::V1 {
            return false;
        }
        let regions = self.regions_for_point(x, z, CAPITAL_BLEND_RADIUS as i32 + 64);
        landmarks::is_in_structure_exclusion(&regions, x, z)
    }

    /// Evaluates real playable starter masonry (Capital walls, 4 arched gates, 8 corner bastion
    /// towers, central Citadel Keep, coastal harbour lighthouse, Village crossroads well, and
    /// built Era V World-Wonder spires) for chunk `(chunk_x, chunk_z)` column `(x, z)`.
    #[must_use]
    pub fn sample_chunk_structure(
        &self,
        x: i32,
        z: i32,
        base_y: i32,
        world_era: u8,
        built_wonders_mask: u64,
    ) -> Option<ChunkStructureSpan> {
        if self.version == WorldgenVersion::V1 {
            return None;
        }
        let regions = self.regions_for_point(x, z, CAPITAL_BLEND_RADIUS as i32 + 48);
        silhouette::sample_chunk_structure(&regions, x, z, base_y, world_era, built_wonders_mask)
    }

    /// Batch helper returning cached [`MacroRegion`]s overlapping chunk `(chunk_x, chunk_z)` so
    /// chunk builders can evaluate [`sample_chunk_structure`] for all 256 columns without
    /// re-acquiring the landmark cache per column.
    #[must_use]
    pub fn chunk_regions(&self, chunk_x: i32, chunk_z: i32) -> Vec<Arc<MacroRegion>> {
        if self.version == WorldgenVersion::V1 {
            return Vec::new();
        }
        self.regions_for_chunk(chunk_x, chunk_z)
    }

    #[inline]
    fn finalize_v2_column(
        &self,
        mut rtf: RtfColumn,
        x: i32,
        z: i32,
        regions: &[Arc<MacroRegion>],
    ) -> GuildmarkColumn {
        let tier = rings::apply_progression_rings(self.seed, x, z, &mut rtf);
        let (flat_y, landmark) = landmarks::apply_landmark_flattening(
            regions,
            x,
            z,
            rtf.surface_y,
            rtf.sea_level,
            rtf.terrain,
        );
        if flat_y != rtf.surface_y {
            rtf.surface_y = flat_y.clamp(self.rtf.min_y + 4, self.rtf.max_y - 4);
            if landmark != LandmarkSurface::None {
                // Flattened stone terraces & roads shed cliff rock/snow overrides cleanly.
                rtf.gradient = (rtf.gradient * 0.25).min(0.18);
                if matches!(rtf.surface, SurfaceKind::Rock(_)) {
                    rtf.surface = SurfaceKind::Grass;
                }
            }
        }
        let region = resolve_surface_region(&rtf, x, z, self.seed, tier);
        GuildmarkColumn {
            rtf,
            region,
            landmark,
        }
    }

    /// Samples the full post-erosion, post-ring, post-landmark column at `(x, z)`.
    #[must_use]
    pub fn sample_column(&self, x: i32, z: i32) -> GuildmarkColumn {
        let rtf = self.rtf.sample_column(x, z);
        match self.version {
            WorldgenVersion::V1 => {
                let tier = tier_for_radius(warped_radius(self.seed, x, z));
                let region = resolve_surface_region(&rtf, x, z, self.seed, tier);
                GuildmarkColumn {
                    rtf,
                    region,
                    landmark: LandmarkSurface::None,
                }
            }
            WorldgenVersion::V2 => {
                let regions = self.regions_for_point(x, z, CAPITAL_BLEND_RADIUS as i32 + 16);
                self.finalize_v2_column(rtf, x, z, &regions)
            }
        }
    }

    /// Fast un-tiled column sample for coarse far-LOD strides (`width >= 32` blocks).
    /// Applies the exact same progression rings and landmark flattening as [`Self::sample_column`].
    #[must_use]
    pub fn sample_column_fast_lod(&self, x: i32, z: i32) -> GuildmarkColumn {
        let rtf = self.rtf.sample_column_fast_lod(x, z);
        match self.version {
            WorldgenVersion::V1 => {
                let tier = tier_for_radius(warped_radius(self.seed, x, z));
                let region = resolve_surface_region(&rtf, x, z, self.seed, tier);
                GuildmarkColumn {
                    rtf,
                    region,
                    landmark: LandmarkSurface::None,
                }
            }
            WorldgenVersion::V2 => {
                let regions = self.regions_for_point(x, z, CAPITAL_BLEND_RADIUS as i32 + 16);
                self.finalize_v2_column(rtf, x, z, &regions)
            }
        }
    }

    /// Evaluates far-LOD architectural silhouettes (Capital walls/bastions/keep/lighthouse,
    /// Village guildhalls, Wardfire beacons, and built Era V World-Wonders) at `(x, z)`.
    #[must_use]
    pub fn sample_lod_silhouette(
        &self,
        x: i32,
        z: i32,
        base_y: i32,
        width: i32,
        world_era: u8,
        built_wonders_mask: u64,
    ) -> Option<LodSilhouette> {
        if self.version == WorldgenVersion::V1 || width < 4 {
            return None;
        }
        let regions = self.regions_for_point(x, z, CAPITAL_BLEND_RADIUS as i32 + 16);
        silhouette::sample_lod_silhouette(
            &regions,
            x,
            z,
            base_y,
            width,
            world_era,
            built_wonders_mask,
        )
    }

    /// Fills all 256 columns (`local_z * 16 + local_x`) of chunk `(chunk_x, chunk_z)` using
    /// a single eroded tile lookup and a single chunk-level macro landmark check.
    pub fn fill_chunk_columns(&self, chunk_x: i32, chunk_z: i32, out: &mut Vec<GuildmarkColumn>) {
        let base_x = chunk_x << 4;
        let base_z = chunk_z << 4;
        let tile = self.rtf.get_tile(block_to_tile(base_x), block_to_tile(base_z));
        out.clear();
        out.reserve(256);

        match self.version {
            WorldgenVersion::V1 => {
                for lz in 0..16i32 {
                    let wz = base_z + lz;
                    for lx in 0..16i32 {
                        let wx = base_x + lx;
                        let rtf = self.rtf.column_from_tile(&tile, wx, wz);
                        let tier = tier_for_radius(warped_radius(self.seed, wx, wz));
                        let region = resolve_surface_region(&rtf, wx, wz, self.seed, tier);
                        out.push(GuildmarkColumn {
                            rtf,
                            region,
                            landmark: LandmarkSurface::None,
                        });
                    }
                }
            }
            WorldgenVersion::V2 => {
                let regions = self.regions_for_chunk(chunk_x, chunk_z);
                // Fast check: does ANY landmark blend radius in `regions` touch this 16x16 chunk?
                let has_any_landmark = chunk_intersects_any_landmark(&regions, base_x, base_z);
                for lz in 0..16i32 {
                    let wz = base_z + lz;
                    for lx in 0..16i32 {
                        let wx = base_x + lx;
                        let mut rtf = self.rtf.column_from_tile(&tile, wx, wz);
                        if has_any_landmark {
                            out.push(self.finalize_v2_column(rtf, wx, wz, &regions));
                        } else {
                            let tier = rings::apply_progression_rings(self.seed, wx, wz, &mut rtf);
                            let region = resolve_surface_region(&rtf, wx, wz, self.seed, tier);
                            out.push(GuildmarkColumn {
                                rtf,
                                region,
                                landmark: LandmarkSurface::None,
                            });
                        }
                    }
                }
            }
        }
    }

    /// Evaluates geological strata rock at `(x, y, z)`.
    #[inline]
    #[must_use]
    pub fn rock_at(
        &self,
        x: i32,
        y: i32,
        z: i32,
        surface_y: i32,
        terrain: TerrainType,
    ) -> RockKind {
        self.rtf.rock_at(x, y, z, surface_y, terrain)
    }

    /// Evaluates fast dry 3D cave density (`< 0.0` carves air).
    #[inline]
    #[must_use]
    pub fn cave_density(&self, x: i32, y: i32, z: i32, surface_y: i32) -> f32 {
        self.rtf.cave_density(x, y, z, surface_y)
    }

    /// Resolves underground region (`CAVERN`, `DEEP`, `CRYSTAL`) below `surface_y`.
    #[inline]
    #[must_use]
    pub fn underground_region(&self, x: i32, y: i32, z: i32, surface_y: i32) -> Option<RegionKind> {
        resolve_underground_region(self.seed, x, y, z, surface_y)
    }

    /// Finds a dry, scenic spawn position `(x, surface_y + 1, z)` near `(0, 0)`.
    ///
    /// For [`WorldgenVersion::V1`], delegates verbatim to `RtfWorld::find_spawn_position()`.
    /// For [`WorldgenVersion::V2`], finds a scenic Tier 1 `HEARTLAND`/`WILDWOOD` spot near
    /// the starter village & overlooking the valley.
    #[must_use]
    pub fn find_spawn_position(&self) -> (i32, i32, i32) {
        if self.version == WorldgenVersion::V1 {
            return self.rtf.find_spawn_position();
        }
        // Prefer an unobstructed gentle overlook right outside the starter village if present.
        let origin_reg = self.landmarks.get_or_build(0, 0, &self.rtf, self.seed);
        if let Some(starter) = origin_reg.villages.first() {
            for (ox, oz) in [(48, 0), (-48, 0), (0, 48), (0, -48), (0, 0)] {
                let sx = starter.x + ox;
                let sz = starter.z + oz;
                let col = self.sample_column(sx, sz);
                if col.rtf.surface_y >= self.sea_level() + 2
                    && !col.rtf.terrain.is_submerged()
                    && col.rtf.gradient < 0.35
                {
                    return (sx, col.rtf.surface_y + 1, sz);
                }
            }
        }
        let (rx, _, rz) = self.rtf.find_spawn_position();
        let col = self.sample_column(rx, rz);
        (rx, col.rtf.surface_y.max(self.sea_level()) + 1, rz)
    }

    /// Queries the nearest Capital, Village, Wardfire, and Era V World-Wonder around `(x, z)`.
    #[must_use]
    pub fn nearby_landmarks(&self, x: i32, z: i32) -> NearbyLandmarks {
        if self.version == WorldgenVersion::V1 {
            return NearbyLandmarks {
                nearest_capital: None,
                nearest_village: None,
                nearest_wardfire: None,
                nearest_wonder: None,
            };
        }
        let cx = block_to_macro(x);
        let cz = block_to_macro(z);
        let mut best_cap: Option<(f64, CapitalSite)> = None;
        let mut best_vil: Option<(f64, VillageSite)> = None;
        let mut best_wf: Option<(f64, WardfireSite)> = None;
        let mut best_won: Option<(f64, WonderSite)> = None;

        for mz in (cz - CAPITAL_SUPER_STRIDE)..=(cz + CAPITAL_SUPER_STRIDE) {
            for mx in (cx - CAPITAL_SUPER_STRIDE)..=(cx + CAPITAL_SUPER_STRIDE) {
                let reg = self.landmarks.get_or_build(mx, mz, &self.rtf, self.seed);
                if let Some(c) = reg.capital {
                    let d = ((c.x - x) as f64).hypot((c.z - z) as f64);
                    if best_cap.is_none_or(|(bd, _)| d < bd) {
                        best_cap = Some((d, c));
                    }
                }
                for &v in &reg.villages {
                    let d = ((v.x - x) as f64).hypot((v.z - z) as f64);
                    if best_vil.is_none_or(|(bd, _)| d < bd) {
                        best_vil = Some((d, v));
                    }
                }
                for &wf in &reg.wardfires {
                    let d = ((wf.x - x) as f64).hypot((wf.z - z) as f64);
                    if best_wf.is_none_or(|(bd, _)| d < bd) {
                        best_wf = Some((d, wf));
                    }
                }
                if let Some(w) = reg.wonder {
                    let d = ((w.x - x) as f64).hypot((w.z - z) as f64);
                    if best_won.is_none_or(|(bd, _)| d < bd) {
                        best_won = Some((d, w));
                    }
                }
            }
        }

        NearbyLandmarks {
            nearest_capital: best_cap.map(|(_, c)| c),
            nearest_village: best_vil.map(|(_, v)| v),
            nearest_wardfire: best_wf.map(|(_, w)| w),
            nearest_wonder: best_won.map(|(_, w)| w),
        }
    }
}

fn chunk_intersects_any_landmark(regions: &[Arc<MacroRegion>], base_x: i32, base_z: i32) -> bool {
    let min_x = base_x as f32;
    let max_x = (base_x + 15) as f32;
    let min_z = base_z as f32;
    let max_z = (base_z + 15) as f32;

    let circle_hits = |cx: f32, cz: f32, r: f32| -> bool {
        let clamped_x = cx.clamp(min_x, max_x);
        let clamped_z = cz.clamp(min_z, max_z);
        let dx = cx - clamped_x;
        let dz = cz - clamped_z;
        dx * dx + dz * dz <= r * r
    };

    for reg in regions {
        if let Some(cap) = reg.capital
            && circle_hits(cap.x as f32, cap.z as f32, CAPITAL_BLEND_RADIUS)
        {
            return true;
        }
        for v in &reg.villages {
            if circle_hits(v.x as f32, v.z as f32, landmarks::VILLAGE_BLEND_RADIUS) {
                return true;
            }
        }
        for wf in &reg.wardfires {
            if circle_hits(wf.x as f32, wf.z as f32, landmarks::WARDFIRE_BLEND_RADIUS) {
                return true;
            }
        }
        if let Some(w) = reg.wonder
            && circle_hits(w.x as f32, w.z as f32, landmarks::WONDER_BLEND_RADIUS)
        {
            return true;
        }
        for r in &reg.roads {
            if base_x + 15 >= r.min_x
                && base_x <= r.max_x
                && base_z + 15 >= r.min_z
                && base_z <= r.max_z
            {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// IMMUTABLE V1 GOLDEN REGRESSION PIN:
    /// Never modify these expected values! `WorldgenVersion::V1` must remain bit-for-bit frozen
    /// forever so existing V1 Chronicles never suffer terrain corruption or cliff seams.
    #[test]
    fn v1_golden_vectors_are_frozen() {
        let world = GuildmarkWorld::new(WorldgenVersion::V1, 12_345_678);
        assert_eq!(world.sample_column(-48, -48).rtf.surface_y, 82);
        // Verify V1 produces identical heights to raw RtfWorld across diverse coordinates.
        let rtf = RtfWorld::new_titanic_1024(12_345_678);
        for &(x, z) in &[
            (0, 0),
            (-48, -48),
            (256, -128),
            (-512, 768),
            (1500, 1500),
            (-3200, 2400),
        ] {
            let v1_col = world.sample_column(x, z);
            let raw_col = rtf.sample_column(x, z);
            assert_eq!(v1_col.rtf.surface_y, raw_col.surface_y, "V1 drift at ({x},{z})");
            assert_eq!(v1_col.rtf.biome, raw_col.biome, "V1 biome drift at ({x},{z})");
            assert_eq!(v1_col.landmark, LandmarkSurface::None);
        }
    }

    #[test]
    fn continental_lod_handshake_v2_and_v3_roundtrip() {
        let h3 = ContinentalLodHandshake::new(WorldgenVersion::V2, 12_345_678, -64, 1024, 5, 0b101);
        let bytes = h3.encode_v3();
        assert_eq!(bytes.len(), HANDSHAKE_V3_LEN);
        assert_eq!(bytes[0], HANDSHAKE_VERSION_V3);
        let decoded = ContinentalLodHandshake::decode(&bytes);
        assert_eq!(decoded, Some(h3));

        // Legacy v2 payload must decode safely as WorldgenVersion::V1
        let mut legacy = [0u8; 17];
        legacy[0] = HANDSHAKE_VERSION_V2;
        legacy[1..9].copy_from_slice(&42u64.to_le_bytes());
        legacy[9..13].copy_from_slice(&(-64i32).to_le_bytes());
        legacy[13..17].copy_from_slice(&1024i32.to_le_bytes());
        let decoded_v2 = ContinentalLodHandshake::decode(&legacy);
        assert_eq!(
            decoded_v2,
            Some(ContinentalLodHandshake::new(
                WorldgenVersion::V1,
                42,
                -64,
                1024,
                1,
                0
            ))
        );
    }

    #[test]
    fn v2_progression_rings_regions_and_landmarks() {
        let world = GuildmarkWorld::new(WorldgenVersion::V2, 12_345_678);
        let (sx, sy, sz) = world.find_spawn_position();
        assert!(sy > world.sea_level(), "spawn should be dry: ({sx}, {sy}, {sz})");
        let spawn_col = world.sample_column(sx, sz);
        assert_eq!(spawn_col.rtf.surface_y + 1, sy);
        assert_eq!(spawn_col.region.tier, ProgressionTier::Tier1);

        let nearby = world.nearby_landmarks(sx, sz);
        let cap = nearby.nearest_capital;
        assert!(cap.is_some(), "expected a Capital near origin continent");
        assert!(nearby.nearest_village.is_some(), "expected a starter Village near spawn");
        assert!(nearby.nearest_wonder.is_some(), "expected an Era V Wonder plinth near origin");

        if let Some(c) = cap {
            // Capital center must flatten cleanly to keep_y in both exact and fast-LOD samplers!
            let exact = world.sample_column(c.x, c.z);
            let fast = world.sample_column_fast_lod(c.x, c.z);
            assert_eq!(exact.rtf.surface_y, c.keep_y);
            assert_eq!(fast.rtf.surface_y, c.keep_y);
            assert_eq!(exact.landmark, LandmarkSurface::CapitalKeepPlinth);

            // Far-LOD silhouette AND real chunk masonry must project the soaring central keep above keep_y!
            let sil = world.sample_lod_silhouette(c.x, c.z, c.keep_y, 16, 1, 0);
            let span = world.sample_chunk_structure(c.x, c.z, c.keep_y, 1, 0);
            assert!(sil.is_some(), "expected Capital keep silhouette on far LOD");
            assert!(span.is_some(), "expected Capital keep real chunk masonry");
            if let Some(s) = sil {
                assert!(s.top_y >= c.keep_y + 50, "expected tall keep spire, got {}", s.top_y);
            }
            if let (Some(s), Some(sp)) = (sil, span) {
                let sp_top = sp.roof_top_y.unwrap_or(sp.wall_top_y).max(sp.wall_top_y);
                assert_eq!(s.top_y, sp_top, "Far-LOD silhouette must match real chunk masonry 1-to-1!");
            }
        }

        // Verify chunk fill matches single-column sampling across Capital & non-Capital chunks.
        let mut chunk_cols = Vec::with_capacity(256);
        let test_chunks = if let Some(c) = cap {
            vec![(c.x >> 4, c.z >> 4), (sx >> 4, sz >> 4), (40, -30)]
        } else {
            vec![(sx >> 4, sz >> 4), (40, -30)]
        };
        for (cx, cz) in test_chunks {
            world.fill_chunk_columns(cx, cz, &mut chunk_cols);
            assert_eq!(chunk_cols.len(), 256);
            for lz in 0..16i32 {
                for lx in 0..16i32 {
                    let wx = (cx << 4) + lx;
                    let wz = (cz << 4) + lz;
                    let single = world.sample_column(wx, wz);
                    let batch = chunk_cols[(lz * 16 + lx) as usize];
                    assert_eq!(single.rtf.surface_y, batch.rtf.surface_y);
                    assert_eq!(single.region, batch.region);
                    assert_eq!(single.landmark, batch.landmark);
                }
            }
        }
    }

    #[test]
    fn v2_era5_wonder_silhouette_toggles_with_mask() {
        let world = GuildmarkWorld::new(WorldgenVersion::V2, 12_345_678);
        let nearby = world.nearby_landmarks(0, 0);
        assert!(nearby.nearest_wonder.is_some());
        if let Some(w) = nearby.nearest_wonder {
            // Unbuilt: no wonder spire
            assert!(
                world
                    .sample_lod_silhouette(w.x, w.z, w.base_y, 32, 1, 0)
                    .is_none()
            );
            // Built: colossal horizon spire visible!
            let mask = 1u64 << (w.wonder_id & 63);
            let sil = world.sample_lod_silhouette(w.x, w.z, w.base_y, 32, 5, mask);
            assert!(sil.is_some());
            if let Some(s) = sil {
                assert!(s.top_y >= w.base_y + 120);
                assert_eq!(s.material, SilhouetteMaterial::WonderGold);
            }
        }
    }

    #[test]
    fn v2_capitals_have_continental_spacing_and_real_open_ocean_harbours() {
        let world = GuildmarkWorld::new(WorldgenVersion::V2, 12_345_678);
        let mut capitals = Vec::new();
        for mz in -4..=4 {
            for mx in -4..=4 {
                let reg = world.landmarks.get_or_build(mx, mz, &world.rtf, world.seed);
                if let Some(cap) = reg.capital {
                    capitals.push(cap);
                    // Ensure harbour Capitals sit near sea level (never carved into high hillsides).
                    if cap.harbour.is_some() {
                        assert!(
                            cap.base_y <= world.sea_level() + 15,
                            "harbour capital too high above sea level: {cap:?}"
                        );
                    }
                }
                // Every road point must remain strictly inside its owning macro cell so chunks never slice roads.
                let min_x = mx * MACRO_CELL_BLOCKS;
                let max_x = min_x + MACRO_CELL_BLOCKS;
                let min_z = mz * MACRO_CELL_BLOCKS;
                let max_z = min_z + MACRO_CELL_BLOCKS;
                for road in &reg.roads {
                    assert!(road.nodes.len() >= 16, "roads must use dense terrain-hugging sampling");
                    for n in &road.nodes {
                        assert!(
                            n.x >= min_x as f32 && n.x <= max_x as f32 && n.z >= min_z as f32 && n.z <= max_z as f32,
                            "road node escaped macro cell ({mx},{mz}): {n:?}"
                        );
                    }
                }
            }
        }
        assert!(capitals.len() >= 2, "expected multiple continental Capitals across 9x9 grid");
        for i in 0..capitals.len() {
            for j in (i + 1)..capitals.len() {
                let d = ((capitals[i].x - capitals[j].x) as f64)
                    .hypot((capitals[i].z - capitals[j].z) as f64);
                assert!(
                    d >= 3_400.0,
                    "Capitals too close ({d:.0} blocks): {:?} vs {:?}",
                    capitals[i],
                    capitals[j]
                );
            }
        }
    }

    #[test]
    fn v2_spawn_and_regions_are_deterministic() {
        let world = GuildmarkWorld::new(WorldgenVersion::V2, 12_345_678);
        let (sx, sy, sz) = world.find_spawn_position();
        assert!(sy > world.sea_level(), "spawn should be dry: ({sx}, {sy}, {sz})");
        assert!(
            (0..MACRO_CELL_BLOCKS).contains(&sx) && (0..MACRO_CELL_BLOCKS).contains(&sz),
            "starter spawn must stay inside cell (0,0): ({sx},{sz})"
        );
        let expected: &[(i32, i32, ProgressionTier, Option<RegionKind>)] = &[
            (0, 0, ProgressionTier::Tier1, Some(RegionKind::Heartland)),
            (500, 500, ProgressionTier::Tier1, Some(RegionKind::Crags)),
            (1800, 1200, ProgressionTier::Tier2, Some(RegionKind::Ashen)),
            (-2400, 1800, ProgressionTier::Tier2, Some(RegionKind::Jungle)),
            (3600, -2800, ProgressionTier::Tier3, Some(RegionKind::Sea)),
        ];
        for &(x, z, exp_tier, exp_region) in expected {
            let col = world.sample_column(x, z);
            assert_eq!(col.region.tier, exp_tier, "V2 tier drift at ({x},{z})");
            assert_eq!(col.region.kind, exp_region, "V2 region drift at ({x},{z})");
        }
        let near = world.nearby_landmarks(sx, sz);
        assert!(near.nearest_capital.is_some());
        assert!(near.nearest_village.is_some());
    }

    #[test]
    fn all_14_region_kinds_have_unique_ids_and_valid_metadata() {
        let mut ids = std::collections::HashSet::new();
        for kind in RegionKind::ALL {
            assert!(ids.insert(kind.id()), "duplicate RegionKind id {}", kind.id());
            assert_eq!(RegionKind::by_id(kind.id()), Some(kind));
            assert_eq!(kind.has_theme(), kind.music_key().is_some());
        }
        assert_eq!(ids.len(), 14);
    }
}
