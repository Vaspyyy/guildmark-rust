//! Far-LOD landmark silhouettes for `PunyHorizon`'s 64–512+ chunk Vulkan horizon renderer.
//!
//! Renders recognizable walled Capital curtain walls, corner bastions, soaring central Keep
//! spires, coastal harbour lighthouses, Village guildhalls, roadside Wardfire beacons, and
//! player-constructed Era V World-Wonders directly in `ContinentalLodSource`.

use std::sync::Arc;

use crate::landmarks::MacroRegion;
use crate::region::hash_2d;

/// Coarse architectural block material class mapped by `PunyHorizon` to Minecraft block states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SilhouetteMaterial {
    /// Stone brick curtain walls & battlements.
    StoneWall,
    /// Deep slate roofs on bastions, guildhalls, and medieval townhouses.
    DarkRoof,
    /// Pale carved limestone / polished keep masonry.
    KeepStone,
    /// Warm glowing beacon / gilded crown (lighthouse lantern, keep tip, Wardfire).
    GoldBeacon,
    /// Warm timber-framed village halls & houses.
    TimberHall,
    /// Polished harbour quay & lighthouse base.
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

/// Evaluates whether far-LOD column `(x, z)` at LOD quad stride `width` intersects a Capital,
/// Village, Wardfire beacon, or built Era V World-Wonder silhouette.
#[expect(clippy::too_many_lines)]
#[must_use]
pub fn sample_lod_silhouette(
    regions: &[Arc<MacroRegion>],
    x: i32,
    z: i32,
    base_y: i32,
    width: i32,
    _world_era: u8,
    built_wonders_mask: u64,
) -> Option<LodSilhouette> {
    // Only project macro architectural silhouettes on mid/far LODs (`width >= 4`), leaving
    // real PunyPumpkin chunks 100% authoritative up close!
    if width < 4 {
        return None;
    }

    let fx = x as f32;
    let fz = z as f32;

    for reg in regions {
        // 1. Walled Capital silhouette: curtain wall + 8 corner bastions + central Citadel Keep
        //    + dense inner rooftops + optional coastal lighthouse.
        if let Some(cap) = reg.capital {
            let dx = fx - cap.x as f32;
            let dz = fz - cap.z as f32;
            let dist = dx.hypot(dz);

            if dist <= 240.0 {
                // a) Central Citadel Keep & soaring Gothic Spire (r <= 42)
                if dist <= 42.0 {
                    let top_y = if dist <= 8.0 {
                        cap.keep_y + 84
                    } else if dist <= 18.0 {
                        cap.keep_y + 64 - ((dist - 8.0) * 1.4) as i32
                    } else if dist <= 32.0 {
                        cap.keep_y + 44
                    } else {
                        cap.keep_y + 28
                    };
                    let mat = if dist <= 6.0 {
                        SilhouetteMaterial::GoldBeacon
                    } else if dist <= 18.0 {
                        SilhouetteMaterial::DarkRoof
                    } else {
                        SilhouetteMaterial::KeepStone
                    };
                    if top_y > base_y {
                        return Some(LodSilhouette { top_y, material: mat });
                    }
                }

                // b) 8 Corner Bastion Towers around the curtain wall (r = 170)
                let angle = dz.atan2(dx);
                let sector = ((angle / std::f32::consts::FRAC_PI_4).round()) * std::f32::consts::FRAC_PI_4;
                let bx = cap.x as f32 + 170.0 * sector.cos();
                let bz = cap.z as f32 + 170.0 * sector.sin();
                let bdist = (fx - bx).hypot(fz - bz);
                if bdist <= 15.0 {
                    let top_y = if bdist <= 8.0 {
                        cap.base_y + 46 - (bdist * 1.1) as i32
                    } else {
                        cap.base_y + 36
                    };
                    let mat = if bdist <= 8.5 {
                        SilhouetteMaterial::DarkRoof
                    } else {
                        SilhouetteMaterial::StoneWall
                    };
                    if top_y > base_y {
                        return Some(LodSilhouette { top_y, material: mat });
                    }
                }

                // c) Outer Curtain Wall Ring (r = 160..176, open at optional harbour gap)
                if (160.0..=176.0).contains(&dist) {
                    let is_harbour_gate = cap.harbour.is_some_and(|hdir| {
                        let (hx, hz) = hdir.unit_vec();
                        let along = dx * hx + dz * hz;
                        let perp = (dx * -hz + dz * hx).abs();
                        along > 120.0 && perp < 32.0
                    });
                    if !is_harbour_gate {
                        let crenel = (((x >> 3) + (z >> 3)) & 1) * 3;
                        let top_y = cap.base_y + 24 + crenel;
                        if top_y > base_y {
                            return Some(LodSilhouette {
                                top_y,
                                material: SilhouetteMaterial::StoneWall,
                            });
                        }
                    }
                }

                // d) Optional Coastal Harbour Lighthouse at quay head
                if let Some(hdir) = cap.harbour {
                    let (hx, hz) = hdir.unit_vec();
                    let lx = cap.x as f32 + hx * 195.0 - hz * 34.0;
                    let lz = cap.z as f32 + hz * 195.0 + hx * 34.0;
                    let ldist = (fx - lx).hypot(fz - lz);
                    if ldist <= 10.0 {
                        let top_y = if ldist <= 4.5 {
                            cap.base_y + 48
                        } else {
                            cap.base_y + 34
                        };
                        let mat = if ldist <= 4.5 {
                            SilhouetteMaterial::GoldBeacon
                        } else {
                            SilhouetteMaterial::HarbourStone
                        };
                        if top_y > base_y {
                            return Some(LodSilhouette { top_y, material: mat });
                        }
                    }
                }

                // e) Dense Inner District Townhouses (r = 56..148)
                if (56.0..=148.0).contains(&dist) {
                    let gx = x.div_euclid(18);
                    let gz = z.div_euclid(18);
                    let local_x = x.rem_euclid(18);
                    let local_z = z.rem_euclid(18);
                    if (3..=14).contains(&local_x) && (3..=14).contains(&local_z) {
                        let h = hash_2d(0x4341_5049, gx, gz);
                        if (h & 3) != 0 {
                            let h_add = 10 + ((h >> 4) & 7) as i32;
                            let ridge = (6 - (local_x - 8).abs()).max(0);
                            let top_y = cap.base_y + h_add + ridge;
                            if top_y > base_y {
                                return Some(LodSilhouette {
                                    top_y,
                                    material: SilhouetteMaterial::DarkRoof,
                                });
                            }
                        }
                    }
                }
            }
        }

        // 2. Era V World-Wonder Colossus / Great Spire (visible 200+ chunks away once constructed!)
        if built_wonders_mask != 0
            && let Some(w) = reg.wonder
            && (built_wonders_mask & (1u64 << (w.wonder_id & 63))) != 0
        {
            let dist = (fx - w.x as f32).hypot(fz - w.z as f32);
            if dist <= 26.0 {
                let (add_y, mat) = if dist <= 5.5 {
                    (152, SilhouetteMaterial::WonderGold)
                } else if dist <= 11.0 {
                    (118 - ((dist - 5.5) * 4.5) as i32, SilhouetteMaterial::WonderMarble)
                } else if dist <= 18.0 {
                    (66, SilhouetteMaterial::WonderMarble)
                } else {
                    (28, SilhouetteMaterial::KeepStone)
                };
                let top_y = w.base_y + add_y;
                if top_y > base_y {
                    return Some(LodSilhouette { top_y, material: mat });
                }
            }
        }

        // 3. Village Guildhall & Cottage cluster on mid LODs (width <= 32)
        if width <= 32 {
            for v in &reg.villages {
                let dx = fx - v.x as f32;
                let dz = fz - v.z as f32;
                let dist = dx.hypot(dz);
                if dist <= 26.0 {
                    if dist <= 9.0 {
                        let top_y = v.base_y + 15 - (dist * 0.6) as i32;
                        if top_y > base_y {
                            return Some(LodSilhouette {
                                top_y,
                                material: SilhouetteMaterial::TimberHall,
                            });
                        }
                    } else if dist <= 24.0 && (((x >> 3) ^ (z >> 3)) & 1) == 0 {
                        let top_y = v.base_y + 8;
                        if top_y > base_y {
                            return Some(LodSilhouette {
                                top_y,
                                material: SilhouetteMaterial::DarkRoof,
                            });
                        }
                    }
                }
            }
        }

        // 4. Subtle Golden Wardfire Beacon markers along roads (width <= 32)
        if width <= 32 {
            for wf in &reg.wardfires {
                let dist = (fx - wf.x as f32).hypot(fz - wf.z as f32);
                if dist <= 4.5 {
                    let top_y = wf.base_y + 10;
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
