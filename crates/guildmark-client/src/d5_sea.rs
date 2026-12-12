//! Client-side Slice D5 state (`guildmark-client`) hosted inside `PunyHorizon`:
//! - Ship Helm HUD (heading compass, wind vane, sail trim, yard brace/luff/heel, speed knots,
//!   hull bar, and synchronized Co-Op crew roster with smooth local helm prediction)
//! - Charted Tier 3 Outer Sea islands & sea encounter alert banners
//! - Draught horse / cart vehicle HUD state
//! - Campfire Cooking recipe book & active Meal Buff bar (with Winter Chill status)
//! - World Season calendar indicator, festival banner, and `SeasonColours.kt` foliage tint modifier
//! - Deep Abyss corruption / depth meter, Aether-Strain gauge, Rift Storm & Layer Warden HUD

use std::collections::HashMap;

use guildmark_protocol::d5_sea::{
    AbyssLayer, AbyssProgressSnapshot, ActiveMealBuff, AetherStrainTier, CookRecipeSummary,
    CookStation, CrewSeat, DEFAULT_SEASON_LENGTH_DAYS, DishKind, DishTier, DraughtVehicleState,
    IslandDescriptor, MealFamily, SAIL_NO_GO_ANGLE_DEG, SeaC2S, SeaS2C, SeasonStateSnapshot,
    ShipClass, ShipCrewMember, ShipHelmInput, ShipKinematics, WorldSeason, sail_fill,
    sail_heel_deg, sail_luff, sail_yard_brace_deg, speed_to_knots, wrap_degrees,
};

use crate::atmosphere::rgb_from_u32;

/// Timed maritime, cooking, season, or Abyss toast notification.
#[derive(Clone, Debug, PartialEq)]
pub struct SeaToast {
    pub title: String,
    pub subtitle: String,
    pub accent_rgb: u32,
    pub elapsed_secs: f32,
    pub total_secs: f32,
}

impl SeaToast {
    /// Smooth fade-in / fade-out opacity in `[0.0, 1.0]`.
    #[must_use]
    pub fn alpha(&self) -> f32 {
        let fade_in = (self.elapsed_secs / 0.35).clamp(0.0, 1.0);
        let fade_out = ((self.total_secs - self.elapsed_secs) / 0.85).clamp(0.0, 1.0);
        fade_in.min(fade_out).clamp(0.0, 1.0)
    }
}

/// Client-side tracked vessel with smooth render pose & local helm prediction.
#[derive(Clone, Debug)]
pub struct ClientShipView {
    pub auth: ShipKinematics,
    /// Smoothly predicted / reconciled render position (`[x, y, z]`).
    pub render_pos: [f64; 3],
    /// Smoothly predicted / reconciled render yaw in degrees.
    pub render_yaw_deg: f32,
    /// Locally predicted rudder deflection (`-1.0..=1.0`) for instant wheel feel.
    pub predicted_rudder: f32,
    /// Locally predicted sail order (`0.0..=1.0`).
    pub predicted_sail_order: f32,
    /// Yard brace angle in degrees (`Sailing.kt::brace`).
    pub yard_brace_deg: f32,
    /// Sail belly fill (`-1.0..=1.0`).
    pub sail_fill: f32,
    /// Sail luff intensity (`0.0..=1.0`).
    pub sail_luff: f32,
    /// Wind heel angle in degrees.
    pub heel_deg: f32,
}

impl ClientShipView {
    fn from_kinematics(kin: ShipKinematics) -> Self {
        let rel = wrap_degrees(kin.wind_heading_deg - kin.yaw_deg);
        let fill = sail_fill(rel, kin.sail_trim, kin.wind_speed);
        Self {
            render_pos: kin.pos,
            render_yaw_deg: kin.yaw_deg,
            predicted_rudder: kin.rudder,
            predicted_sail_order: kin.sail_order,
            yard_brace_deg: sail_yard_brace_deg(rel),
            sail_fill: fill,
            sail_luff: sail_luff(rel, kin.sail_trim),
            heel_deg: sail_heel_deg(rel, fill, kin.wind_speed),
            auth: kin,
        }
    }

    fn apply_authoritative(&mut self, kin: ShipKinematics, is_local_helm: bool) {
        let snap_dist_sq = (kin.pos[0] - self.render_pos[0]).powi(2)
            + (kin.pos[1] - self.render_pos[1]).powi(2)
            + (kin.pos[2] - self.render_pos[2]).powi(2);
        // Hard-snap if teleported / drifted > 6 blocks; otherwise reconcile smoothly in `tick`.
        if snap_dist_sq > 36.0 {
            self.render_pos = kin.pos;
            self.render_yaw_deg = kin.yaw_deg;
        }
        if is_local_helm {
            // Gently pull prediction toward authoritative server values.
            self.predicted_rudder += (kin.rudder - self.predicted_rudder) * 0.35;
            self.predicted_sail_order += (kin.sail_order - self.predicted_sail_order) * 0.35;
        } else {
            self.predicted_rudder = kin.rudder;
            self.predicted_sail_order = kin.sail_order;
        }
        self.auth = kin;
    }

    fn tick(&mut self, dt_secs: f32) {
        let ticks = dt_secs * 20.0;
        // Dead-reckon along authoritative velocity, then blend smoothly toward server pose.
        let blend = (dt_secs * 10.0).clamp(0.0, 1.0);
        for axis in 0..3 {
            let dead_reckoned = self.render_pos[axis] + f64::from(self.auth.vel[axis]) * f64::from(ticks);
            self.render_pos[axis] = dead_reckoned + (self.auth.pos[axis] - dead_reckoned) * f64::from(blend);
        }
        let dyaw = wrap_degrees(self.auth.yaw_deg - self.render_yaw_deg);
        self.render_yaw_deg = wrap_degrees(self.render_yaw_deg + dyaw * blend);

        let rel = wrap_degrees(self.auth.wind_heading_deg - self.render_yaw_deg);
        let target_brace = sail_yard_brace_deg(rel);
        let target_fill = sail_fill(rel, self.auth.sail_trim, self.auth.wind_speed);
        let target_luff = sail_luff(rel, self.auth.sail_trim);
        let target_heel = sail_heel_deg(rel, target_fill, self.auth.wind_speed);

        let alpha = (dt_secs * 4.0).clamp(0.0, 1.0);
        self.yard_brace_deg += (target_brace - self.yard_brace_deg) * alpha;
        self.sail_fill += (target_fill - self.sail_fill) * alpha;
        self.sail_luff += (target_luff - self.sail_luff) * alpha;
        self.heel_deg += (target_heel - self.heel_deg) * alpha;
    }
}

/// View model rendered by the Ship Helm HUD overlay.
#[derive(Clone, Debug, PartialEq)]
pub struct ShipHelmHudView {
    pub ship_id: u64,
    pub ship_name: String,
    pub ship_class: ShipClass,
    pub heading_deg: f32,
    pub compass_cardinal: &'static str,
    pub wind_heading_deg: f32,
    pub wind_relative_deg: f32,
    pub wind_strength: f32,
    pub sail_trim: f32,
    pub sail_order: f32,
    pub rudder: f32,
    pub speed_knots: f32,
    pub hull_frac: f32,
    pub anchored: bool,
    pub docked: bool,
    pub in_no_go_zone: bool,
    pub local_seat: Option<CrewSeat>,
    pub crew_roster: Vec<ShipCrewMember>,
}

/// View model rendered by the active Meal Buff bar on the HUD.
#[derive(Clone, Debug, PartialEq)]
pub struct MealBuffHudView {
    pub family: MealFamily,
    pub family_title: &'static str,
    pub dish_name: &'static str,
    pub tier_label: &'static str,
    pub remaining_secs: f32,
    pub remaining_frac: f32,
    pub accent_rgb: u32,
    pub summary: String,
    pub winter_chilled: bool,
}

/// View model rendered by the World Season indicator & Almanac HUD.
#[derive(Clone, Debug, PartialEq)]
pub struct SeasonHudView {
    pub season: WorldSeason,
    pub season_title: &'static str,
    pub phase_label: String,
    pub day_in_season: u16,
    pub season_length_days: u16,
    pub year: u32,
    pub festival_banner: Option<&'static str>,
    pub snow_active: bool,
    pub crop_growth_mult: f32,
    pub accent_rgb: u32,
    pub foliage_rgb: [f32; 3],
}

/// View model rendered by the Deep Abyss corruption & Aether depth gauge.
#[derive(Clone, Debug, PartialEq)]
pub struct AbyssHudView {
    pub unlocked_layer: u8,
    pub current_layer: u8,
    pub location_label: &'static str,
    pub corruption_frac: f32,
    pub aether_strain_frac: f32,
    pub aether_tier: AetherStrainTier,
    pub aether_tier_label: &'static str,
    pub aether_accent_rgb: u32,
    pub ward_containment: u16,
    pub active_fob_count: u32,
    pub stored_deep_iron: u32,
    pub stored_voidstone: u32,
    pub rift_storm_active: bool,
    pub warden_active: bool,
    pub warden_hp_frac: f32,
}

/// Complete client-side Slice D5 state owned by `GuildmarkClientState`.
#[derive(Clone, Debug)]
pub struct SeaAndSeasonClientState {
    pub local_player_uuid: Option<String>,
    pub boarded_ship_id: Option<u64>,
    pub next_helm_seq: u32,
    pub tracked_ships: HashMap<u64, ClientShipView>,
    pub charted_islands: Vec<IslandDescriptor>,
    pub tracked_vehicles: HashMap<u64, DraughtVehicleState>,
    pub campfire_open: bool,
    pub available_recipes: Vec<CookRecipeSummary>,
    pub active_meal_buff: Option<ActiveMealBuff>,
    pub meal_remaining_secs: f32,
    pub winter_chilled: bool,
    pub season: SeasonStateSnapshot,
    pub current_foliage_rgb: [f32; 3],
    pub abyss: AbyssProgressSnapshot,
    pub toast: Option<SeaToast>,
}

impl Default for SeaAndSeasonClientState {
    fn default() -> Self {
        let initial_season = SeasonStateSnapshot::from_calendar(0, DEFAULT_SEASON_LENGTH_DAYS);
        let initial_rgb = rgb_from_u32(initial_season.foliage_tint_rgb);
        let available_recipes = DishKind::ALL
            .iter()
            .copied()
            .map(CookRecipeSummary::from_dish_kind)
            .collect();
        Self {
            local_player_uuid: None,
            boarded_ship_id: None,
            next_helm_seq: 0,
            tracked_ships: HashMap::new(),
            charted_islands: Vec::new(),
            tracked_vehicles: HashMap::new(),
            campfire_open: false,
            available_recipes,
            active_meal_buff: None,
            meal_remaining_secs: 0.0,
            winter_chilled: false,
            season: initial_season,
            current_foliage_rgb: initial_rgb,
            abyss: AbyssProgressSnapshot::default(),
            toast: None,
        }
    }
}

impl SeaAndSeasonClientState {
    /// Sets the local client player's UUID so crew boarding & helm ownership resolve accurately.
    pub fn set_local_player_uuid(&mut self, uuid: &str) {
        self.local_player_uuid = Some(uuid.to_owned());
    }

    /// Toggles the Campfire Cooking recipe panel.
    pub fn set_campfire_open(&mut self, open: bool) {
        self.campfire_open = open;
    }

    /// Builds a `SeaC2S::HelmControl` packet while immediately applying responsive local
    /// rudder & sail-order prediction for the helmsman.
    pub fn predict_helm_input(
        &mut self,
        ship_id: u64,
        sail_delta: i8,
        rudder_input: i8,
        toggle_anchor: bool,
        ring_bell: bool,
    ) -> Option<SeaC2S> {
        let view = self.tracked_ships.get_mut(&ship_id)?;
        let is_helm = self.local_player_uuid.as_deref().is_some_and(|local| {
            view.auth
                .crew
                .iter()
                .any(|m| m.player_uuid == local && m.seat == CrewSeat::Helm)
        });
        if !is_helm {
            return None;
        }
        let clamped_sail = sail_delta.clamp(-1, 1);
        let clamped_rudder = rudder_input.clamp(-1, 1);
        if clamped_sail > 0 {
            view.predicted_sail_order = (view.predicted_sail_order + 0.02).min(1.0);
        } else if clamped_sail < 0 {
            view.predicted_sail_order = (view.predicted_sail_order - 0.02).max(0.0);
        }
        let target_r = f32::from(clamped_rudder);
        let rate = if clamped_rudder == 0 { 0.08 } else { 0.06 };
        if view.predicted_rudder < target_r {
            view.predicted_rudder = (view.predicted_rudder + rate).min(target_r);
        } else {
            view.predicted_rudder = (view.predicted_rudder - rate).max(target_r);
        }

        self.next_helm_seq = self.next_helm_seq.wrapping_add(1).max(1);
        Some(SeaC2S::HelmControl(ShipHelmInput {
            ship_id,
            seq: self.next_helm_seq,
            sail_delta: clamped_sail,
            rudder_input: clamped_rudder,
            toggle_anchor,
            ring_bell,
        }))
    }

    /// Helper building a `SeaC2S::CookAtCampfire` request from selected ingredients.
    #[must_use]
    pub fn build_cook_request(
        station: CookStation,
        campfire_pos: [i32; 3],
        ingredients: Vec<(String, u8)>,
        timing_score: f32,
        attention_score: f32,
        care_score: f32,
    ) -> SeaC2S {
        SeaC2S::CookAtCampfire {
            station,
            campfire_pos,
            ingredients,
            timing_score: timing_score.clamp(0.0, 1.0),
            attention_score: attention_score.clamp(0.0, 1.0),
            care_score: care_score.clamp(0.0, 1.0),
        }
    }

    /// Advances smooth ship interpolation, meal buff countdown, season foliage tint easing, and toasts.
    pub fn tick(&mut self, dt_secs: f32) {
        if dt_secs <= 0.0 {
            return;
        }
        let dt = dt_secs.min(0.25);

        for ship in self.tracked_ships.values_mut() {
            ship.tick(dt);
        }

        if self.active_meal_buff.is_some() {
            self.meal_remaining_secs = (self.meal_remaining_secs - dt).max(0.0);
            if let Some(ref mut buff) = self.active_meal_buff {
                buff.remaining_ticks = (self.meal_remaining_secs * 20.0).round() as u32;
            }
            if self.meal_remaining_secs <= 0.0 {
                self.active_meal_buff = None;
            }
        }

        // Smooth season tint convergence (`~2.0 s` transition across days/seasons).
        let target_rgb = rgb_from_u32(self.season.foliage_tint_rgb);
        let alpha = 1.0 - (-dt / 0.75).exp();
        for i in 0..3 {
            self.current_foliage_rgb[i] += (target_rgb[i] - self.current_foliage_rgb[i]) * alpha;
        }

        if let Some(ref mut toast) = self.toast {
            toast.elapsed_secs += dt;
            if toast.elapsed_secs >= toast.total_secs {
                self.toast = None;
            }
        }
    }

    /// Applies an authoritative `SeaS2C` message and returns an optional verified `sounds.json` cue.
    #[allow(clippy::too_many_lines)]
    pub fn apply_s2c(&mut self, msg: &SeaS2C) -> Option<&'static str> {
        match msg {
            SeaS2C::ShipSync(kin) => {
                let local_is_aboard = self.local_player_uuid.as_deref().is_some_and(|local| {
                    kin.crew.iter().any(|m| m.player_uuid == local)
                });
                let local_is_helm = self.local_player_uuid.as_deref().is_some_and(|local| {
                    kin.crew
                        .iter()
                        .any(|m| m.player_uuid == local && m.seat == CrewSeat::Helm)
                });
                if local_is_aboard {
                    self.boarded_ship_id = Some(kin.ship_id);
                } else if self.boarded_ship_id == Some(kin.ship_id) {
                    self.boarded_ship_id = None;
                }
                if let Some(existing) = self.tracked_ships.get_mut(&kin.ship_id) {
                    existing.apply_authoritative(kin.clone(), local_is_helm);
                } else {
                    self.tracked_ships
                        .insert(kin.ship_id, ClientShipView::from_kinematics(kin.clone()));
                }
                None
            }
            SeaS2C::ShipRemoved {
                ship_id,
                wrecked,
                reason,
            } => {
                self.tracked_ships.remove(ship_id);
                if self.boarded_ship_id == Some(*ship_id) {
                    self.boarded_ship_id = None;
                }
                if *wrecked {
                    self.show_toast("VESSEL WRECKED", reason, 0x00C8_4238, 4.2);
                    Some("ship.wreck")
                } else {
                    self.show_toast("SHIP PACKED", reason, 0x00B8_9E68, 2.6);
                    Some("ship.pack")
                }
            }
            SeaS2C::CrewBoarded { ship_id, member } => {
                if self.local_player_uuid.as_deref() == Some(member.player_uuid.as_str()) {
                    self.boarded_ship_id = Some(*ship_id);
                }
                if let Some(view) = self.tracked_ships.get_mut(ship_id) {
                    view.auth
                        .crew
                        .retain(|m| m.player_uuid != member.player_uuid);
                    view.auth.crew.push(member.clone());
                }
                Some("ship.bell")
            }
            SeaS2C::CrewDisembarked {
                ship_id,
                player_uuid,
            } => {
                if self.local_player_uuid.as_deref() == Some(player_uuid.as_str())
                    && self.boarded_ship_id == Some(*ship_id)
                {
                    self.boarded_ship_id = None;
                }
                if let Some(view) = self.tracked_ships.get_mut(ship_id) {
                    view.auth.crew.retain(|m| m.player_uuid != *player_uuid);
                }
                None
            }
            SeaS2C::IslandDiscovered(isl) => {
                if !self.charted_islands.iter().any(|x| x.island_id == isl.island_id) {
                    self.charted_islands.push(isl.clone());
                }
                self.show_toast(
                    &format!("ISLAND CHARTED — {}", isl.name.to_uppercase()),
                    &format!(
                        "Tier {} {} ({}, {})",
                        isl.loot_tier,
                        isl.kind.as_str(),
                        isl.center_x,
                        isl.center_z
                    ),
                    0x0072_C2D8,
                    4.8,
                );
                Some(isl.kind.discovery_sfx())
            }
            SeaS2C::ChartedIslandsSync(list) => {
                self.charted_islands.clone_from(list);
                None
            }
            SeaS2C::SeaEncounterAlert { kind, message, .. } => {
                self.show_toast("OUTER SEA DANGER", message, 0x00D8_4A4A, 4.5);
                Some(kind.sfx_cue())
            }
            SeaS2C::DraughtVehicleSync(v) => {
                self.tracked_vehicles.insert(v.vehicle_id, v.clone());
                None
            }
            SeaS2C::CookingResult {
                dish_name,
                tier,
                portions,
                granted_buff,
                message,
                ..
            } => {
                if let Some(buff) = granted_buff {
                    self.meal_remaining_secs = buff.remaining_ticks as f32 * 0.05;
                    self.active_meal_buff = Some(buff.clone());
                    if buff.warmth_chill_immune {
                        self.winter_chilled = false;
                    }
                }
                let accent = match tier {
                    DishTier::Hallmarked => 0x00F0_C852,
                    DishTier::Fine => 0x007A_C894,
                    DishTier::Sound => 0x00D4_B878,
                    DishTier::Plain => 0x00A8_A090,
                    DishTier::Spoilt => 0x00B8_4638,
                };
                self.show_toast(
                    &format!("{} {} (x{portions})", tier.display_name().to_uppercase(), dish_name.to_uppercase()),
                    message,
                    accent,
                    3.6,
                );
                Some(tier.sfx_cue())
            }
            SeaS2C::MealBuffSync {
                active_buff,
                winter_chilled,
            } => {
                let prev_chilled = self.winter_chilled;
                self.winter_chilled = *winter_chilled;
                self.active_meal_buff.clone_from(active_buff);
                self.meal_remaining_secs = active_buff
                    .as_ref()
                    .map_or(0.0, |b| b.remaining_ticks as f32 * 0.05);
                if *winter_chilled && !prev_chilled {
                    self.show_toast(
                        "WINTER CHILL",
                        "Eat a Warmth dish to stave off the frost",
                        0x009C_C8E8,
                        3.5,
                    );
                    Some("cook.chill")
                } else if active_buff.is_some() {
                    Some("cook.buff")
                } else {
                    None
                }
            }
            SeaS2C::SeasonSync {
                state,
                season_changed,
            } => {
                self.season = *state;
                if *season_changed {
                    self.show_toast(
                        &state.season.display_name().to_uppercase(),
                        &format!(
                            "Year {} — Day {} of {}",
                            state.year, state.day_in_season, state.season_length_days
                        ),
                        state.foliage_tint_rgb,
                        4.8,
                    );
                    Some(state.season.sting_sfx())
                } else {
                    None
                }
            }
            SeaS2C::AbyssSync {
                progress,
                event_message,
            } => {
                let storm_started = progress.rift_storm_active && !self.abyss.rift_storm_active;
                let warden_woke = progress.warden_active && !self.abyss.warden_active;
                self.abyss = *progress;
                if let Some(msg) = event_message {
                    let accent = if progress.rift_storm_active {
                        AetherStrainTier::Fractured.accent_rgb()
                    } else {
                        progress.aether_tier.accent_rgb()
                    };
                    self.show_toast("DEEP ABYSS & AETHER", msg, accent, 4.0);
                }
                if storm_started {
                    Some("faction.ward_light.break")
                } else if warden_woke {
                    Some("ui.boss_appear")
                } else {
                    None
                }
            }
        }
    }

    // ── HUD Readouts ─────────────────────────────────────────────────────────────────────────────

    /// Builds the Ship Helm HUD view for the ship the local player is aboard (or `None` on land).
    #[must_use]
    pub fn active_helm_hud(&self) -> Option<ShipHelmHudView> {
        let ship_id = self.boarded_ship_id?;
        let view = self.tracked_ships.get(&ship_id)?;
        let rel_wind = wrap_degrees(view.auth.wind_heading_deg - view.render_yaw_deg);
        let local_seat = self.local_player_uuid.as_deref().and_then(|local| {
            view.auth
                .crew
                .iter()
                .find(|m| m.player_uuid == local)
                .map(|m| m.seat)
        });
        let is_helm = local_seat == Some(CrewSeat::Helm);
        Some(ShipHelmHudView {
            ship_id,
            ship_name: view.auth.name.clone(),
            ship_class: view.auth.ship_class,
            heading_deg: view.render_yaw_deg,
            compass_cardinal: yaw_to_cardinal(view.render_yaw_deg),
            wind_heading_deg: view.auth.wind_heading_deg,
            wind_relative_deg: rel_wind,
            wind_strength: view.auth.wind_speed,
            sail_trim: view.auth.sail_trim,
            sail_order: if is_helm {
                view.predicted_sail_order
            } else {
                view.auth.sail_order
            },
            rudder: if is_helm {
                view.predicted_rudder
            } else {
                view.auth.rudder
            },
            speed_knots: speed_to_knots(view.auth.speed_bpt),
            hull_frac: (view.auth.hull / view.auth.max_hull.max(1.0)).clamp(0.0, 1.0),
            anchored: view.auth.anchored,
            docked: view.auth.docked,
            in_no_go_zone: rel_wind.abs() <= SAIL_NO_GO_ANGLE_DEG && view.auth.sail_trim > 0.05,
            local_seat,
            crew_roster: view.auth.crew.clone(),
        })
    }

    /// Builds the active Meal Buff bar view model, if a meal buff is active.
    #[must_use]
    pub fn active_meal_hud(&self) -> Option<MealBuffHudView> {
        let buff = self.active_meal_buff.as_ref()?;
        let total_secs = (buff.total_ticks as f32 * 0.05).max(1.0);
        let summary = match buff.family {
            MealFamily::Warmth => "Immune to Winter Chill".to_owned(),
            MealFamily::Hearty => format!("+{:.0} Max Health", buff.max_health_bonus),
            MealFamily::Steady => format!(
                "+{:.0}% Stamina Regen, +{:.1} Poise, +{:.0} Stamina",
                buff.stamina_regen_bonus * 100.0,
                buff.poise_bonus,
                buff.max_stamina_bonus
            ),
            MealFamily::Provisioned => {
                format!("{:.0}% Hunger Restored", buff.hunger_save_share * 100.0)
            }
        };
        Some(MealBuffHudView {
            family: buff.family,
            family_title: buff.family.display_name(),
            dish_name: buff.dish_kind.display_name(),
            tier_label: buff.tier.display_name(),
            remaining_secs: self.meal_remaining_secs,
            remaining_frac: (self.meal_remaining_secs / total_secs).clamp(0.0, 1.0),
            accent_rgb: buff.family.accent_rgb(),
            summary,
            winter_chilled: self.winter_chilled,
        })
    }

    /// Builds the World Season HUD readout.
    #[must_use]
    pub fn season_hud(&self) -> SeasonHudView {
        let s = self.season;
        SeasonHudView {
            season: s.season,
            season_title: s.season.display_name(),
            phase_label: format!(
                "{} {}",
                s.phase.display_prefix(),
                s.season.display_name()
            ),
            day_in_season: s.day_in_season,
            season_length_days: s.season_length_days,
            year: s.year,
            festival_banner: s.is_festival_day.then_some(s.season.festival_name()),
            snow_active: s.snow_active,
            crop_growth_mult: s.crop_growth_mult,
            accent_rgb: s.foliage_tint_rgb,
            foliage_rgb: self.current_foliage_rgb,
        }
    }

    /// Applies Guildmark's seasonal foliage color modifier (`SeasonColours.kt`) to a base biome
    /// RGB color (`[0.0..=1.0]`) weighted by how strongly the biome feels seasons (`temperate_weight`).
    #[must_use]
    pub fn apply_season_foliage_tint(&self, base_rgb: [f32; 3], temperate_weight: f32) -> [f32; 3] {
        let w = temperate_weight.clamp(0.0, 1.0);
        if w <= 0.01 {
            return base_rgb;
        }
        let (target_rgb, blend_strength, desaturate) = match self.season.season {
            WorldSeason::Spring => ([0.66, 0.85, 0.48], 0.30, 0.0),
            WorldSeason::Summer => ([0.42, 0.72, 0.34], 0.22, 0.0),
            WorldSeason::Autumn => ([0.88, 0.52, 0.22], 0.58, 0.05),
            WorldSeason::Winter => ([0.78, 0.84, 0.88], 0.48, 0.55),
        };
        let luma = 0.299 * base_rgb[0] + 0.587 * base_rgb[1] + 0.114 * base_rgb[2];
        let mut out = [0.0f32; 3];
        for i in 0..3 {
            let desaturated = base_rgb[i] + (luma - base_rgb[i]) * desaturate * w;
            let shifted = desaturated + (target_rgb[i] - desaturated) * blend_strength * w;
            out[i] = shifted.clamp(0.0, 1.0);
        }
        out
    }

    /// Builds the Deep Abyss corruption & Aether depth gauge view model.
    #[must_use]
    pub fn abyss_hud(&self) -> AbyssHudView {
        let a = self.abyss;
        let location_label = AbyssLayer::from_depth(a.current_layer)
            .map_or("Overworld Surface", |l| l.spec().display_name);
        AbyssHudView {
            unlocked_layer: a.unlocked_layer,
            current_layer: a.current_layer,
            location_label,
            corruption_frac: (a.corruption_depth / 100.0).clamp(0.0, 1.0),
            aether_strain_frac: (a.aether_strain / 100.0).clamp(0.0, 1.0),
            aether_tier: a.aether_tier,
            aether_tier_label: a.aether_tier.display_name(),
            aether_accent_rgb: a.aether_tier.accent_rgb(),
            ward_containment: a.ward_containment,
            active_fob_count: a.active_fob_mask.count_ones(),
            stored_deep_iron: a.stored_deep_iron,
            stored_voidstone: a.stored_voidstone,
            rift_storm_active: a.rift_storm_active,
            warden_active: a.warden_active,
            warden_hp_frac: a.warden_hp_frac.clamp(0.0, 1.0),
        }
    }

    /// Queues a short Slice D5 toast banner.
    pub fn show_toast(&mut self, title: &str, subtitle: &str, accent_rgb: u32, total_secs: f32) {
        self.toast = Some(SeaToast {
            title: title.to_owned(),
            subtitle: subtitle.to_owned(),
            accent_rgb,
            elapsed_secs: 0.0,
            total_secs: total_secs.max(0.5),
        });
    }
}

/// Converts Minecraft yaw (`0 = South (+Z)`, `90 = West (-X)`, `180 = North (-Z)`, `-90 = East (+X)`)
/// to an 8-point compass cardinal label.
#[must_use]
pub fn yaw_to_cardinal(yaw_deg: f32) -> &'static str {
    const CARDINALS: [&str; 8] = ["S", "SW", "W", "NW", "N", "NE", "E", "SE"];
    let norm = yaw_deg.rem_euclid(360.0);
    let sector = (((norm + 22.5) / 45.0).floor() as usize) % 8;
    CARDINALS[sector]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ship_helm_prediction_sync_and_crew_roster() {
        let mut client = SeaAndSeasonClientState::default();
        client.set_local_player_uuid("u-host");

        let kin = ShipKinematics {
            ship_id: 9,
            ship_class: ShipClass::Caravel,
            name: "Starling".to_owned(),
            owner_uuid: "u-host".to_owned(),
            tick: 100,
            pos: [500.0, 63.0, -300.0],
            yaw_deg: -90.0, // East (+X)
            yaw_rate_deg: 0.0,
            vel: [0.32, 0.0, 0.0],
            speed_bpt: 0.32,
            sail_order: 0.8,
            sail_trim: 0.8,
            rudder: 0.0,
            wind_heading_deg: 30.0,
            wind_speed: 0.65,
            hull: 92.0,
            max_hull: 100.0,
            anchored: false,
            docked: false,
            held_by_monster: false,
            has_figurehead: false,
            crew: vec![
                ShipCrewMember {
                    player_uuid: "u-host".to_owned(),
                    username: "Captain".to_owned(),
                    seat: CrewSeat::Helm,
                    seat_slot: 0,
                    world_pos: [496.625, 64.875, -300.0],
                },
                ShipCrewMember {
                    player_uuid: "u-guest".to_owned(),
                    username: "Lookout".to_owned(),
                    seat: CrewSeat::Lookout,
                    seat_slot: 0,
                    world_pos: [503.5, 64.25, -300.0],
                },
            ],
        };
        let _ = client.apply_s2c(&SeaS2C::ShipSync(kin));

        // Predict local helm command (unfurl sail + turn starboard).
        let pkt = client.predict_helm_input(9, 1, 1, false, false);
        assert!(matches!(pkt, Some(SeaC2S::HelmControl(_))));
        let hud = client.active_helm_hud();
        assert!(hud.is_some());
        if let Some(h) = hud {
            assert_eq!(h.compass_cardinal, "E");
            assert_eq!(h.crew_roster.len(), 2);
            assert_eq!(h.local_seat, Some(CrewSeat::Helm));
            assert!(h.speed_knots > 12.0);
            assert!(h.sail_order > 0.8);
            assert!(h.rudder > 0.0);
            assert!(!h.in_no_go_zone);
        }

        // Tick advances dead-reckoning cleanly without NaNs.
        client.tick(0.05);
        if let Some(view) = client.tracked_ships.get(&9) {
            assert!(view.render_pos[0].is_finite());
        }
    }

    #[test]
    fn cooking_recipes_meal_buff_bar_and_countdown() {
        let mut client = SeaAndSeasonClientState::default();
        assert_eq!(client.available_recipes.len(), 12);

        let buff = ActiveMealBuff::from_dish(DishKind::Roast, DishTier::Hallmarked, false);
        assert!(buff.is_some());
        let cue = client.apply_s2c(&SeaS2C::CookingResult {
            dish_kind: Some(DishKind::Roast),
            dish_name: "Spit-Turned Roast".to_owned(),
            tier: DishTier::Hallmarked,
            quality: 0.94,
            portions: 4,
            granted_buff: buff,
            message: "Hallmarked Spit-Turned Roast cooked".to_owned(),
        });
        assert_eq!(cue, Some("cook.tier.hallmark"));

        let bar = client.active_meal_hud();
        assert!(bar.is_some());
        if let Some(b) = bar {
            assert_eq!(b.family, MealFamily::Steady);
            assert_eq!(b.tier_label, "Hallmarked");
            assert!(b.remaining_secs > 600.0);
            assert!(b.summary.contains("Stamina"));
        }

        let before = client.meal_remaining_secs;
        client.tick(0.2);
        assert!(client.meal_remaining_secs < before);
    }

    #[test]
    fn season_tinting_and_abyss_depth_meter() {
        let mut client = SeaAndSeasonClientState::default();
        let base_green = [0.35, 0.72, 0.30];

        // Autumn turns lush green foliage warmly golden-red.
        let autumn = SeasonStateSnapshot::from_calendar(22, DEFAULT_SEASON_LENGTH_DAYS);
        assert_eq!(autumn.season, WorldSeason::Autumn);
        let cue = client.apply_s2c(&SeaS2C::SeasonSync {
            state: autumn,
            season_changed: true,
        });
        assert_eq!(cue, Some("season.sting.autumn"));
        assert_eq!(client.season_hud().festival_banner, Some("Sheafmoot"));
        let autumn_rgb = client.apply_season_foliage_tint(base_green, 1.0);
        assert!(autumn_rgb[0] > base_green[0] + 0.15, "autumn must warm red channel");

        // Winter frosts & desaturates foliage while lifting blue/pale channels.
        let winter = SeasonStateSnapshot::from_calendar(30, DEFAULT_SEASON_LENGTH_DAYS);
        let _ = client.apply_s2c(&SeaS2C::SeasonSync {
            state: winter,
            season_changed: true,
        });
        let winter_rgb = client.apply_season_foliage_tint(base_green, 1.0);
        assert!(winter_rgb[2] > base_green[2] + 0.25, "winter must frost blue channel");
        assert!(client.season_hud().snow_active);

        // Abyss sync updates corruption meter, Aether tier, and Rift Storm alert.
        let abyss_cue = client.apply_s2c(&SeaS2C::AbyssSync {
            progress: AbyssProgressSnapshot {
                unlocked_layer: 4,
                current_layer: 3,
                corruption_depth: 70.0,
                aether_strain: 86.0,
                aether_tier: AetherStrainTier::Fractured,
                ward_containment: 3,
                active_fob_mask: 0b0000_0111,
                stored_deep_iron: 24,
                stored_voidstone: 8,
                rift_storm_active: true,
                warden_active: true,
                warden_hp_frac: 0.45,
            },
            event_message: Some("Rift Storm active!".to_owned()),
        });
        assert_eq!(abyss_cue, Some("faction.ward_light.break"));
        let ahud = client.abyss_hud();
        assert_eq!(ahud.location_label, "Layer III: Crystal Mire");
        assert_eq!(ahud.active_fob_count, 3);
        assert!((ahud.corruption_frac - 0.70).abs() < 1e-4);
        assert!(ahud.rift_storm_active);
        assert!(ahud.warden_active);
    }
}
