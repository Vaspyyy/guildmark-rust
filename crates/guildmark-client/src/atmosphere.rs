//! Smooth `~2.5 s` regional atmospheric fog interpolation ported from Guildmark's
//! `RegionAtmosphere.kt`, preserving luminance and Horizon's HDR light contract.

use guildmark_world::RegionKind;

/// Exponential time constant (`tau = 0.85 s` => `95%` convergence in `~2.55 s`).
const INTERP_TAU_SECS: f32 = 0.85;

/// Fog end value considered "switched off" (e.g., Distant Horizons or uncapped clear air).
const FOG_SWITCHED_OFF: f32 = 1_000_000.0;

/// Client atmospheric fog state smoothly easing between `RegionKind`s.
#[derive(Clone, Debug)]
pub struct FogAtmosphereState {
    pub active: bool,
    pub target_kind: Option<RegionKind>,
    /// Current smoothly interpolated RGB fog tint (`0.0..=1.0`).
    pub current_rgb: [f32; 3],
    /// Current smoothly interpolated tint blend strength (`0.0..=1.0`).
    pub current_tint: f32,
    /// Current smoothly interpolated regional haze end distance in blocks (`<= 0` means clear air).
    pub current_fog_end: f32,
    /// Current haze closure weight (`0.0` = clear air, `1.0` = full regional `fog_end`).
    pub current_haze_weight: f32,
    target_rgb: [f32; 3],
    target_tint: f32,
    target_fog_end: f32,
    target_haze_weight: f32,
}

impl Default for FogAtmosphereState {
    fn default() -> Self {
        Self {
            active: false,
            target_kind: None,
            current_rgb: rgb_from_u32(RegionKind::Heartland.fog_color()),
            current_tint: 0.0,
            current_fog_end: 0.0,
            current_haze_weight: 0.0,
            target_rgb: rgb_from_u32(RegionKind::Heartland.fog_color()),
            target_tint: 0.0,
            target_fog_end: 0.0,
            target_haze_weight: 0.0,
        }
    }
}

impl FogAtmosphereState {
    /// Sets the target atmospheric profile upon entering a region.
    pub fn set_target(
        &mut self,
        kind: RegionKind,
        fog_color: u32,
        fog_tint: f32,
        fog_end: f32,
        immediate: bool,
    ) {
        let rgb = rgb_from_u32(fog_color);
        let tint = fog_tint.clamp(0.0, 1.0);
        let haze_weight = if fog_end > 1.0 { 1.0 } else { 0.0 };

        self.target_kind = Some(kind);
        self.target_rgb = rgb;
        self.target_tint = tint;
        self.target_haze_weight = haze_weight;
        if fog_end > 1.0 {
            self.target_fog_end = fog_end;
            if self.current_fog_end <= 1.0 {
                self.current_fog_end = fog_end;
            }
        }

        if immediate || !self.active {
            self.current_rgb = rgb;
            self.current_tint = tint;
            self.current_haze_weight = haze_weight;
            if fog_end > 1.0 {
                self.current_fog_end = fog_end;
            }
        }
        self.active = true;
    }

    /// Advances smooth exponential interpolation by `dt_secs`.
    pub fn tick(&mut self, dt_secs: f32) {
        if !self.active || dt_secs <= 0.0 {
            return;
        }
        let dt = dt_secs.min(0.25);
        let alpha = 1.0 - (-dt / INTERP_TAU_SECS).exp();
        for i in 0..3 {
            self.current_rgb[i] += (self.target_rgb[i] - self.current_rgb[i]) * alpha;
        }
        self.current_tint += (self.target_tint - self.current_tint) * alpha;
        self.current_haze_weight += (self.target_haze_weight - self.current_haze_weight) * alpha;
        if self.target_fog_end > 1.0 {
            self.current_fog_end += (self.target_fog_end - self.current_fog_end) * alpha;
        }
    }

    /// Applies Guildmark's luminance-preserving regional fog tint (`RegionAtmosphere.kt`) and
    /// haze closure distance to Horizon's atmospheric `FogData` color & far plane.
    ///
    /// Preserves Horizon's HDR contract: writes only finite values in `[0.0, 1.0]` for the
    /// atmospheric fog uniform prior to the HDR tone curve.
    #[must_use]
    pub fn apply_to_atmospheric_fog(
        &self,
        base_rgb: [f32; 3],
        base_env_end: f32,
    ) -> ([f32; 3], f32) {
        if !self.active || self.current_tint <= 0.001 {
            return (base_rgb, base_env_end);
        }

        let amount = self.current_tint.clamp(0.0, 1.0);
        let [r, g, b] = base_rgb;
        let bright = 0.299 * r + 0.587 * g + 0.114 * b;
        let [tr, tg, tb] = self.current_rgb;
        let tint_bright = (0.299 * tr + 0.587 * tg + 0.114 * tb).max(0.01);
        let k = bright / tint_bright;

        let out_rgb = [
            (r + ((tr * k).min(1.0) - r) * amount).clamp(0.0, 1.0),
            (g + ((tg * k).min(1.0) - g) * amount).clamp(0.0, 1.0),
            (b + ((tb * k).min(1.0) - b) * amount).clamp(0.0, 1.0),
        ];

        let out_end = if self.current_haze_weight > 0.001
            && self.current_fog_end > 1.0
            && base_env_end.is_finite()
            && base_env_end < FOG_SWITCHED_OFF
            && base_env_end > self.current_fog_end
        {
            base_env_end + (self.current_fog_end - base_env_end) * self.current_haze_weight
        } else {
            base_env_end
        };

        (out_rgb, out_end)
    }
}

#[inline]
#[must_use]
pub fn rgb_from_u32(rgb: u32) -> [f32; 3] {
    [
        ((rgb >> 16) & 0xFF) as f32 / 255.0,
        ((rgb >> 8) & 0xFF) as f32 / 255.0,
        (rgb & 0xFF) as f32 / 255.0,
    ]
}
