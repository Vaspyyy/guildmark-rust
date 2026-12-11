//! Shared architectural masonry & Far-LOD silhouettes for `PunyPumpkin` (live chunks)
//! and `PunyHorizon` (256–512+ chunk Vulkan far-LODs).
//!
//! Both real chunk starter masonry ([`sample_chunk_structure`]) and distant horizon silhouettes
//! ([`sample_lod_silhouette`]) evaluate the exact same Capital wall rings, cardinal arched gates,
//! 8 corner bastion towers, central Citadel Keep, coastal harbour lighthouses, Village crossroads
//! wells, and Era V World-Wonders — so flying toward a Capital on the horizon transitions
//! seamlessly into real playable stone masonry with zero popping or bare stone slabs.

use std::sync::Arc;

use crate::landmarks::{CAPITAL_WALL_RADIUS, MacroRegion};

/// Coarse architectural block material class mapped by `PunyPumpkin` and `PunyHorizon` to
/// Minecraft block states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SilhouetteMaterial {
    /// Stone brick curtain walls & battlements.
    StoneWall,
    /// Deep slate roofs on bastions, guildhalls, and central keep spire.
    DarkRoof,
    /// Pale carved limestone / polished keep masonry.
    KeepStone,
    /// Warm glowing beacon / gilded crown / lantern finial.
    GoldBeacon,
    /// Warm timber-framed village posts & halls.
    TimberHall,
    /// Polished harbour quay & lighthouse masonry.
    HarbourStone,
    /// Gleaming quartz/calcite Era V World-Wonder monument masonry.
    WonderMarble,
    /// Radiant gilded Era V World-Wonder spire crown.
    WonderGold,
}

/// Output of [`sample_lod_silhouette`] when a far-LOD column hits a visible landmark silhouette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LodSilhouette {
    /// Elevated top Y of the architectural silhouette column.
    pub top_y: i32,
    /// Architectural material for LOD shading.
    pub material: SilhouetteMaterial,
}

/// Real playable vertical masonry span placed into `PunyPumpkin` chunks at `(x, z)` so live
/// chunks match the Far-LOD silhouette 1-to-1 (including open walkable arched gates!).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkStructureSpan {
    /// Inclusive lower Y of the structure fill (can start above `base_y` for open gate arches!).
    pub start_y: i32,
    /// Inclusive top Y of the main wall/tower masonry.
    pub wall_top_y: i32,
    /// Primary masonry material.
    pub wall_material: SilhouetteMaterial,
    /// Optional pitched/conical roof top Y above `wall_top_y`.
    pub roof_top_y: Option<i32>,
    /// Roof material when `roof_top_y` is `Some`.
    pub roof_material: SilhouetteMaterial,
    /// Optional glowing lantern/finial block placed directly above the top block.
    pub place_lantern: bool,
}

/// Evaluates real playable starter masonry at `(x, z)` for `PunyPumpkin` chunk generation.
///
/// Builds:
/// - Walled Capital curtain walls (`r = 158..164`, 16 blocks tall with crenellated battlements &
///   4 wide open arched cardinal gates so roads pass straight into the city)
/// - 8 cylindrical corner bastion watchtowers (`r = 161`, 26 blocks tall + dark slate conical roofs)
/// - Stepped central Citadel Keep (`r <= 34`, open cardinal ground portals + soaring Gothic spire)
/// - Optional coastal harbour lighthouse
/// - Rustic Village Crossroads well & lantern post at every `VillageSite` center
#[expect(clippy::too_many_lines)]
#[must_use]
pub fn sample_chunk_structure(
    regions: &[Arc<MacroRegion>],
    x: i32,
    z: i32,
    base_y: i32,
    _world_era: u8,
    built_wonders_mask: u64,
) -> Option<ChunkStructureSpan> {
    let fx = x as f32;
    let fz = z as f32;

    for reg in regions {
        // 1. Grand Capital starter medieval walls, gates, bastions, keep, and optional lighthouse
        if let Some(cap) = reg.capital {
            let dx = fx - cap.x as f32;
            let dz = fz - cap.z as f32;
            let dist = dx.hypot(dz);

            if dist <= 220.0 {
                // a) Central Citadel Keep (r <= 34): hollow outer ring with 4 cardinal arched doors
                //    + soaring inner keep tower + conical deepslate spire!
                if dist <= 34.0 {
                    let on_portal = dx.abs() <= 3.5 || dz.abs() <= 3.5;
                    if dist <= 6.5 {
                        // Central gilded spire core
                        let spire_h = (62.0 - dist * 2.2) as i32;
                        let roof_top = cap.keep_y + spire_h.max(46);
                        return Some(ChunkStructureSpan {
                            start_y: cap.keep_y + 1,
                            wall_top_y: cap.keep_y + 38,
                            wall_material: SilhouetteMaterial::KeepStone,
                            roof_top_y: Some(roof_top),
                            roof_material: if dist <= 2.2 {
                                SilhouetteMaterial::GoldBeacon
                            } else {
                                SilhouetteMaterial::DarkRoof
                            },
                            place_lantern: dist <= 1.2,
                        });
                    } else if dist <= 17.5 {
                        // Main Keep tower walls (hollow inside r < 13 so players can enter!)
                        if dist >= 13.0 {
                            let start_y = if on_portal {
                                cap.keep_y + 7
                            } else {
                                cap.keep_y + 1
                            };
                            let roof_h = (48.0 - (dist - 6.5) * 1.35) as i32;
                            return Some(ChunkStructureSpan {
                                start_y,
                                wall_top_y: cap.keep_y + 32,
                                wall_material: SilhouetteMaterial::KeepStone,
                                roof_top_y: Some(cap.keep_y + roof_h.max(35)),
                                roof_material: SilhouetteMaterial::DarkRoof,
                                place_lantern: false,
                            });
                        }
                    } else if dist >= 28.5 {
                        // Outer Citadel ring wall with battlements & 4 open cardinal gates
                        let start_y = if on_portal {
                            cap.keep_y + 8
                        } else {
                            cap.keep_y + 1
                        };
                        let crenel = if (((x + z) >> 1) & 1) == 0 && dist >= 32.5 {
                            2
                        } else {
                            0
                        };
                        return Some(ChunkStructureSpan {
                            start_y,
                            wall_top_y: cap.keep_y + 16 + crenel,
                            wall_material: SilhouetteMaterial::KeepStone,
                            roof_top_y: None,
                            roof_material: SilhouetteMaterial::DarkRoof,
                            place_lantern: false,
                        });
                    }
                }

                // b) 8 Corner Bastion Watchtowers on the Curtain Wall (r = 161, every 45 deg)
                let angle = dz.atan2(dx);
                let sector =
                    ((angle / std::f32::consts::FRAC_PI_4).round()) * std::f32::consts::FRAC_PI_4;
                let bx = cap.x as f32 + CAPITAL_WALL_RADIUS * sector.cos();
                let bz = cap.z as f32 + CAPITAL_WALL_RADIUS * sector.sin();
                let bdist = (fx - bx).hypot(fz - bz);
                if bdist <= 10.5 {
                    let is_outer_shell = bdist >= 7.2;
                    let roof_top = cap.base_y + 37 - (bdist * 1.15) as i32;
                    let start_y = if is_outer_shell {
                        cap.base_y + 1
                    } else {
                        // Hollow tower interior up to floor/battlement deck at +24
                        cap.base_y + 24
                    };
                    return Some(ChunkStructureSpan {
                        start_y,
                        wall_top_y: cap.base_y + 26,
                        wall_material: SilhouetteMaterial::StoneWall,
                        roof_top_y: Some(roof_top.max(cap.base_y + 27)),
                        roof_material: SilhouetteMaterial::DarkRoof,
                        place_lantern: bdist <= 1.2,
                    });
                }

                // c) Outer Medieval Curtain Wall Ring (r = 158..164, open at 4 cardinal gates + harbour)
                if (CAPITAL_WALL_RADIUS - 3.0..=CAPITAL_WALL_RADIUS + 3.0).contains(&dist) {
                    let is_harbour_gate = cap.harbour.is_some_and(|hdir| {
                        let (hx, hz) = hdir.unit_vec();
                        let along = dx * hx + dz * hz;
                        let perp = (dx * -hz + dz * hx).abs();
                        along > 120.0 && perp < 30.0
                    });
                    if !is_harbour_gate {
                        let on_cardinal_gate = dx.abs() <= 5.5 || dz.abs() <= 5.5;
                        let start_y = if on_cardinal_gate {
                            // Wide 11-block arched medieval road gatehouse opening!
                            cap.base_y + 10
                        } else {
                            cap.base_y + 1
                        };
                        let is_outer_parapet =
                            dist >= CAPITAL_WALL_RADIUS + 1.8 || dist <= CAPITAL_WALL_RADIUS - 1.8;
                        let crenel = if is_outer_parapet && (((x + z) >> 1) & 1) == 0 {
                            2
                        } else {
                            i32::from(is_outer_parapet)
                        };
                        return Some(ChunkStructureSpan {
                            start_y,
                            wall_top_y: cap.base_y + 16 + crenel,
                            wall_material: SilhouetteMaterial::StoneWall,
                            roof_top_y: None,
                            roof_material: SilhouetteMaterial::DarkRoof,
                            place_lantern: on_cardinal_gate
                                && (dx.abs() - 5.0).abs() < 0.8
                                && (dist - CAPITAL_WALL_RADIUS).abs() < 1.2,
                        });
                    }
                }

                // d) Optional Coastal Harbour Lighthouse at quay head
                if let Some(hdir) = cap.harbour {
                    let (hx, hz) = hdir.unit_vec();
                    let lx = cap.x as f32 + hx * 195.0 - hz * 32.0;
                    let lz = cap.z as f32 + hz * 195.0 + hx * 32.0;
                    let ldist = (fx - lx).hypot(fz - lz);
                    if ldist <= 7.0 {
                        let start_y = if ldist >= 4.5 {
                            base_y + 1
                        } else {
                            cap.base_y + 26
                        };
                        return Some(ChunkStructureSpan {
                            start_y,
                            wall_top_y: cap.base_y + 30,
                            wall_material: SilhouetteMaterial::HarbourStone,
                            roof_top_y: Some(cap.base_y + 37 - (ldist * 0.9) as i32),
                            roof_material: if ldist <= 3.2 {
                                SilhouetteMaterial::GoldBeacon
                            } else {
                                SilhouetteMaterial::DarkRoof
                            },
                            place_lantern: ldist <= 1.2,
                        });
                    }
                }
            }
        }

        // 2. Era V Built World-Wonder Spire (when unlocked in Era 5)
        if built_wonders_mask != 0
            && let Some(w) = reg.wonder
            && (built_wonders_mask & (1u64 << (w.wonder_id & 63))) != 0
        {
            let dist = (fx - w.x as f32).hypot(fz - w.z as f32);
            if dist <= 22.0 {
                let top_h = if dist <= 4.5 {
                    136
                } else if dist <= 10.0 {
                    108 - ((dist - 4.5) * 4.5) as i32
                } else if dist <= 16.0 {
                    58
                } else {
                    22
                };
                return Some(ChunkStructureSpan {
                    start_y: w.base_y + 1,
                    wall_top_y: w.base_y + top_h.max(12),
                    wall_material: if dist <= 4.5 {
                        SilhouetteMaterial::WonderGold
                    } else {
                        SilhouetteMaterial::WonderMarble
                    },
                    roof_top_y: None,
                    roof_material: SilhouetteMaterial::WonderGold,
                    place_lantern: dist <= 1.2,
                });
            }
        }

        // 3. Village Crossroads Well & Timber Lantern Post (gives every Village Green a visible hub!)
        for v in &reg.villages {
            let dx = x - v.x;
            let dz = z - v.z;
            if dx.abs() <= 4 && dz.abs() <= 4 {
                let cheb = dx.abs().max(dz.abs());
                if cheb == 2 && !(dx == 0 && dz == 0) {
                    // Stone brick village well rim (corners extend up to hold timber roof!)
                    let is_corner = dx.abs() == 2 && dz.abs() == 2;
                    return Some(ChunkStructureSpan {
                        start_y: v.base_y + 1,
                        wall_top_y: v.base_y + if is_corner { 4 } else { 1 },
                        wall_material: if is_corner {
                            SilhouetteMaterial::TimberHall
                        } else {
                            SilhouetteMaterial::StoneWall
                        },
                        roof_top_y: if is_corner { Some(v.base_y + 5) } else { None },
                        roof_material: SilhouetteMaterial::DarkRoof,
                        place_lantern: false,
                    });
                } else if cheb <= 1 {
                    // Well canopy roof floating over central well basin
                    return Some(ChunkStructureSpan {
                        start_y: v.base_y + 5,
                        wall_top_y: v.base_y + if cheb == 0 { 6 } else { 5 },
                        wall_material: SilhouetteMaterial::DarkRoof,
                        roof_top_y: None,
                        roof_material: SilhouetteMaterial::DarkRoof,
                        place_lantern: dx == 0 && dz == 0,
                    });
                }
            }
        }
    }

    None
}

/// Evaluates far-LOD architectural silhouettes (Capital walls/bastions/keep/lighthouse,
/// Village crossroads roofs, Wardfire beacons, and built Era V World-Wonders) at `(x, z)`
/// matching [`sample_chunk_structure`] 1-to-1!
#[must_use]
pub fn sample_lod_silhouette(
    regions: &[Arc<MacroRegion>],
    x: i32,
    z: i32,
    base_y: i32,
    width: i32,
    world_era: u8,
    built_wonders_mask: u64,
) -> Option<LodSilhouette> {
    if width < 4 {
        return None;
    }

    // Reuse the EXACT same geometry as real PunyPumpkin chunks for seamless horizon -> close-up!
    if let Some(span) = sample_chunk_structure(regions, x, z, base_y, world_era, built_wonders_mask)
    {
        let (top_y, material) = match span.roof_top_y {
            Some(ry) if ry > span.wall_top_y => (ry, span.roof_material),
            _ => (span.wall_top_y, span.wall_material),
        };
        if top_y > base_y {
            return Some(LodSilhouette { top_y, material });
        }
    }

    // Subtle golden Wardfire beacons along King's Roads on mid LODs (width <= 32)
    if width <= 32 {
        let fx = x as f32;
        let fz = z as f32;
        for reg in regions {
            for wf in &reg.wardfires {
                if (fx - wf.x as f32).hypot(fz - wf.z as f32) <= 4.0 {
                    let top_y = wf.base_y + 8;
                    if top_y > base_y {
                        return Some(LodSilhouette {
                            top_y,
                            material: SilhouetteMaterial::GoldBeacon,
                        });
                    }
                }
            }
        }
    }

    None
}
