//! Calligraphic Region Entry Banner timeline ported from Guildmark's `RegionTitle.kt`
//! and dark-iron/burnished-gold RPG HUD meters ported from `CombatHud.kt`.

use std::collections::HashMap;

use guildmark_world::{RegionKind, region_subtitle};

const BANNER_FADE_IN_SECS: f32 = 1.1;
const BANNER_FADE_OUT_SECS: f32 = 1.8;
const BANNER_FIRST_SECS: f32 = 6.5;
const BANNER_REPEAT_SECS: f32 = 5.0;
/// Minimum seconds before re-showing the same non-new region banner.
const BANNER_COOLDOWN_SECS: f32 = 60.0;

/// Active Region Entry Banner render parameters for a single frame.
#[derive(Clone, Debug, PartialEq)]
pub struct RegionBannerFrame {
    pub title: String,
    pub subtitle: String,
    pub new_region_label: Option<&'static str>,
    /// Opacity in `0.0..=1.0`.
    pub alpha: f32,
    /// Subtle upward entrance offset in GUI pixels (`4.0 -> 0.0`).
    pub rise_px: f32,
    /// Region-specific warm accent RGB (`0xRRGGBB`).
    pub accent_rgb: u32,
}

#[derive(Clone, Debug)]
struct ActiveBanner {
    title: String,
    subtitle: String,
    first_discovery: bool,
    total_secs: f32,
    elapsed_secs: f32,
    accent_rgb: u32,
}

/// Manages Region Entry Banner presentation & cooldowns (`RegionTitle.kt`).
#[derive(Clone, Debug, Default)]
pub struct RegionBannerState {
    clock_secs: f32,
    active: Option<ActiveBanner>,
    last_shown_at: HashMap<i64, f32>,
}

impl RegionBannerState {
    /// Queues a Region Entry Banner when crossing into a region.
    /// Returns `true` if a new banner was triggered (caller may trigger `ui.discover` chime if `first_discovery`).
    pub fn announce(
        &mut self,
        region_id: i64,
        kind: RegionKind,
        name: &str,
        subtitle: &str,
        first_discovery: bool,
    ) -> bool {
        if !first_discovery
            && let Some(&prev) = self.last_shown_at.get(&region_id)
            && (self.clock_secs - prev) < BANNER_COOLDOWN_SECS
        {
            return false;
        }
        self.last_shown_at.insert(region_id, self.clock_secs);
        self.active = Some(ActiveBanner {
            title: name.to_owned(),
            subtitle: if subtitle.is_empty() {
                region_subtitle(kind).to_owned()
            } else {
                subtitle.to_owned()
            },
            first_discovery,
            total_secs: if first_discovery {
                BANNER_FIRST_SECS
            } else {
                BANNER_REPEAT_SECS
            },
            elapsed_secs: 0.0,
            accent_rgb: kind.fog_color(),
        });
        true
    }

    /// Advances banner animations by `dt_secs`.
    pub fn tick(&mut self, dt_secs: f32) {
        if dt_secs <= 0.0 {
            return;
        }
        self.clock_secs += dt_secs;
        if let Some(ref mut b) = self.active {
            b.elapsed_secs += dt_secs;
            if b.elapsed_secs >= b.total_secs {
                self.active = None;
            }
        }
    }

    /// Evaluates the current frame's calligraphic Region Entry Banner, if visible.
    #[must_use]
    pub fn current_frame(&self) -> Option<RegionBannerFrame> {
        let b = self.active.as_ref()?;
        let t = b.elapsed_secs;
        let fade_in = (t / BANNER_FADE_IN_SECS).clamp(0.0, 1.0);
        let fade_out = ((b.total_secs - t) / BANNER_FADE_OUT_SECS).clamp(0.0, 1.0);
        let alpha = fade_in.min(fade_out).clamp(0.0, 1.0);
        if alpha < 0.02 {
            return None;
        }
        let rise_px = (1.0 - fade_in) * 4.0;
        Some(RegionBannerFrame {
            title: b.title.clone(),
            subtitle: b.subtitle.clone(),
            new_region_label: b.first_discovery.then_some("NEW REGION DISCOVERED"),
            alpha,
            rise_px,
            accent_rgb: b.accent_rgb,
        })
    }
}

/// Eased RPG bar meter with delayed golden damage trail (`CombatHud.kt::Meter`).
#[derive(Clone, Copy, Debug)]
pub struct HudMeter {
    pub value: f32,
    pub max: f32,
    pub shown: f32,
    pub trail: f32,
    hold_secs: f32,
}

impl HudMeter {
    #[must_use]
    pub const fn new(value: f32, max: f32) -> Self {
        Self {
            value,
            max,
            shown: value,
            trail: value,
            hold_secs: 0.0,
        }
    }

    pub fn set(&mut self, value: f32, max: f32) {
        self.max = max.max(1.0);
        let clamped = value.clamp(0.0, self.max);
        if clamped < self.value - 0.001 {
            self.hold_secs = 0.65;
        }
        self.value = clamped;
    }

    pub fn tick(&mut self, dt_secs: f32) {
        if dt_secs <= 0.0 {
            return;
        }
        let alpha = (dt_secs * 12.0).min(1.0);
        if (self.value - self.shown).abs() < self.max * 0.002 {
            self.shown = self.value;
        } else {
            self.shown += (self.value - self.shown) * alpha;
        }
        if self.value >= self.trail {
            self.trail = self.value;
            self.hold_secs = 0.65;
        } else if self.hold_secs > 0.0 {
            self.hold_secs = (self.hold_secs - dt_secs).max(0.0);
        } else {
            self.trail = self.value.max(self.trail - self.max * 0.7 * dt_secs);
        }
    }

    #[inline]
    #[must_use]
    pub fn shown_frac(&self) -> f32 {
        (self.shown / self.max.max(1.0)).clamp(0.0, 1.0)
    }

    #[inline]
    #[must_use]
    pub fn trail_frac(&self) -> f32 {
        (self.trail / self.max.max(1.0)).clamp(0.0, 1.0)
    }
}

/// Core minimal dark-iron & burnished-gold RPG HUD state rendered inside `PunyHorizon`.
#[derive(Clone, Debug)]
pub struct RpgHudState {
    pub active: bool,
    pub chronicle_id: String,
    pub world_era: u8,
    pub built_wonders_mask: u64,
    pub player_rank: u16,
    pub xp: u64,
    pub guild_marks: i64,
    pub health: HudMeter,
    pub focus: HudMeter,
    pub stamina: HudMeter,
    pub flask_charges: u8,
    pub max_flask_charges: u8,
    pub flask_owned: bool,
    pub current_region_kind: RegionKind,
    pub current_region_name: String,
    pub current_region_subtitle: String,
    pub discovered_regions_mask: u32,
}

impl Default for RpgHudState {
    fn default() -> Self {
        Self {
            active: false,
            chronicle_id: String::new(),
            world_era: 1,
            built_wonders_mask: 0,
            player_rank: 1,
            xp: 0,
            guild_marks: 0,
            health: HudMeter::new(20.0, 20.0),
            focus: HudMeter::new(40.0, 40.0),
            stamina: HudMeter::new(100.0, 100.0),
            flask_charges: 0,
            max_flask_charges: 3,
            flask_owned: false,
            current_region_kind: RegionKind::Heartland,
            current_region_name: String::new(),
            current_region_subtitle: "Heartland".to_owned(),
            discovered_regions_mask: 0,
        }
    }
}

impl RpgHudState {
    pub fn tick(&mut self, dt_secs: f32) {
        if !self.active {
            return;
        }
        self.health.tick(dt_secs);
        self.focus.tick(dt_secs);
        self.stamina.tick(dt_secs);
    }

    #[inline]
    #[must_use]
    pub const fn discovered_region_count(&self) -> u32 {
        self.discovered_regions_mask.count_ones()
    }
}
