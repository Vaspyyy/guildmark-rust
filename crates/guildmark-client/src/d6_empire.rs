//! Client-side Slice D6 state for the 5-Era Living Empire Expansion (`guildmark-client`).
//!
//! Tracks:
//! - Realm Charter & 5-Era overview panel state
//! - Vassal Settlement & Treasury ledger
//! - Ruling Dynasty, succession & Royal Council decrees
//! - Active Territorial War Front & Grand Siege HUD banner
//! - Era V World-Wonder construction progress, completion celebration toasts,
//!   and live `(world_era, built_wonders_mask)` refresh hints for `PunyHorizon`'s
//!   256-chunk Vulkan far-LOD horizon renderer.

use std::collections::VecDeque;

use guildmark_protocol::d6_empire::{
    CharterPath, CivicEdict, CouncilDecreeKind, CouncilMemberSummary, CouncilOffice,
    DynastySummary, EmpireC2S, EmpireEra, EmpireS2C, FealtyTier, RealmSummary, RegimentKind,
    RivalPower, SFX_ERA_ASCENDED, SFX_WONDER_COMPLETED, SFX_WONDER_STAGE, VassalSummary,
    WarFrontSummary, WonderKind, WorldWonderSummary, wonder_bit_mask,
};

/// Burnished gold accent RGB for Era ascension and World-Wonder completion toasts.
pub const ACCENT_GOLD: u32 = 0x00F0_C850;
/// Deep crimson accent RGB for Territorial War and Grand Siege banners.
pub const ACCENT_CRIMSON: u32 = 0x00C8_3838;
/// Royal indigo accent RGB for Dynastic succession and Council decrees.
pub const ACCENT_ROYAL: u32 = 0x006A_88D8;
/// Civic emerald accent RGB for Charter founding and Vassal fealty announcements.
pub const ACCENT_CIVIC: u32 = 0x0048_A868;
/// Cerulean accent RGB for World-Wonder construction stage milestones.
pub const ACCENT_WONDER_STAGE: u32 = 0x006F_B7E8;

/// Active tab inside the dark-iron & gold Imperial Charter Ledger panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EmpirePanelTab {
    /// Realm Charter, 5-Era progression ladder, taxes, and civic edicts.
    Overview,
    /// Sworn Vassal Settlements, fealty oaths, and Treasury ledger.
    VassalsAndTreasury,
    /// Ruling Dynasty, succession heir, and Royal Council decrees.
    DynastyAndCouncil,
    /// Sovereign Rival Powers, armies, and active Territorial War fronts.
    WarFronts,
    /// Era V World-Wonders, stage progress, and Horizon monument console.
    WorldWonders,
}

/// Timed Living Empire fanfare or celebration toast (matching `CombatToast` animation pacing).
#[derive(Clone, Debug, PartialEq)]
pub struct EmpireToast {
    /// Uppercase banner title (e.g. `"WORLD-WONDER COMPLETED"`).
    pub title: String,
    /// Descriptive subtitle line.
    pub subtitle: String,
    /// Warm border/title accent RGB (`0x00RR_GGBB`).
    pub accent_rgb: u32,
    /// Elapsed display time in seconds.
    pub elapsed_secs: f32,
    /// Total duration in seconds before fading out.
    pub total_secs: f32,
    /// Whether this toast triggers full golden crest fanfare rays (Era V / Wonder completion).
    pub grand_fanfare: bool,
}

impl EmpireToast {
    /// Smooth fade-in / fade-out opacity in `0.0..=1.0`.
    #[must_use]
    pub fn alpha(&self) -> f32 {
        let fade_in = (self.elapsed_secs / 0.45).clamp(0.0, 1.0);
        let fade_out = ((self.total_secs - self.elapsed_secs) / 0.95).clamp(0.0, 1.0);
        fade_in.min(fade_out).clamp(0.0, 1.0)
    }
}

/// Live top-strip HUD banner displayed while a Territorial War or Grand Siege is active.
#[derive(Clone, Debug, PartialEq)]
pub struct WarFrontBanner {
    /// Active war identifier.
    pub war_id: i64,
    /// Rival sovereign power display name.
    pub rival_name: String,
    /// Latest combat or siege headline.
    pub headline: String,
    /// War score in `-100..=100`.
    pub war_score: i32,
    /// Grand Siege progress in `0..=100`.
    pub siege_progress: u8,
    /// Imperial standing army power on this front.
    pub our_army_power: u32,
    /// Rival standing army power on this front.
    pub enemy_army_power: u32,
    /// Continuous HUD pulse clock in seconds for crimson border shimmer.
    pub pulse_secs: f32,
}

/// Client-side Slice D6 Living Empire state owned by `GuildmarkClientState`.
#[derive(Clone, Debug)]
pub struct EmpireClientState {
    /// Currently open Imperial Ledger panel tab (`None` when closed).
    pub open_panel: Option<EmpirePanelTab>,
    /// Global highest World Era (`1..=5`) mirrored from server `continental_lod` / `EmpireS2C`.
    pub world_era: u8,
    /// Global 64-bit completed World-Wonder horizon bitmask (`1u64 << (wonder_bit & 63)`).
    pub built_wonders_mask: u64,
    /// Dirty flag set whenever `(world_era, built_wonders_mask)` changes so `PunyHorizon`
    /// triggers an immediate 256-chunk far-LOD horizon rebuild.
    lod_refresh_pending: bool,
    /// Active player Realm Charter & Era overview.
    pub realm: Option<RealmSummary>,
    /// Vassal Settlements & Treasury ledger entries.
    pub vassals: Vec<VassalSummary>,
    /// Ruling Dynasty & designated heir state.
    pub dynasty: Option<DynastySummary>,
    /// Appointed Royal Council offices & active timed decrees.
    pub council: Vec<CouncilMemberSummary>,
    /// Territorial Wars and border fronts.
    pub wars: Vec<WarFrontSummary>,
    /// Active top-of-screen War Front / Grand Siege HUD banner.
    pub active_war_banner: Option<WarFrontBanner>,
    /// Era V World-Wonders commissioned or completed across the realm.
    pub wonders: Vec<WorldWonderSummary>,
    /// Currently visible Empire celebration / notification toast.
    pub active_toast: Option<EmpireToast>,
    /// Queued follow-up toasts shown sequentially without overlapping.
    toast_queue: VecDeque<EmpireToast>,
    /// Most recent action verdict `(ok, title, message)`.
    pub last_feedback: Option<(bool, String, String)>,
    /// Most recent verified `sounds.json` cue requested by an Empire event.
    pub last_sfx_cue: Option<String>,
}

impl Default for EmpireClientState {
    fn default() -> Self {
        Self::new()
    }
}

impl EmpireClientState {
    /// Creates a fresh Era I client Empire state.
    #[must_use]
    pub fn new() -> Self {
        Self {
            open_panel: None,
            world_era: EmpireEra::Charter.as_u8(),
            built_wonders_mask: 0,
            lod_refresh_pending: false,
            realm: None,
            vassals: Vec::new(),
            dynasty: None,
            council: Vec::new(),
            wars: Vec::new(),
            active_war_banner: None,
            wonders: Vec::new(),
            active_toast: None,
            toast_queue: VecDeque::new(),
            last_feedback: None,
            last_sfx_cue: None,
        }
    }

    /// Returns the latest `(world_era, built_wonders_mask)` pair for `PunyHorizon`'s far-LOD
    /// silhouette renderer (`guildmark_world::sample_lod_silhouette`).
    #[inline]
    #[must_use]
    pub const fn lod_horizon_state(&self) -> (u8, u64) {
        (self.world_era, self.built_wonders_mask)
    }

    /// Consumes a pending far-LOD horizon refresh signal, returning `Some((world_era, built_wonders_mask))`
    /// once per Era or World-Wonder mask update so `PunyHorizon` immediately refreshes distant monuments.
    #[must_use]
    pub fn take_lod_refresh(&mut self) -> Option<(u8, u64)> {
        if self.lod_refresh_pending {
            self.lod_refresh_pending = false;
            Some((self.world_era, self.built_wonders_mask))
        } else {
            None
        }
    }

    /// Returns `true` when the World-Wonder at `wonder_bit` (`0..=63`) is active on the horizon.
    #[inline]
    #[must_use]
    pub const fn is_wonder_built(&self, wonder_bit: u8) -> bool {
        (self.built_wonders_mask & wonder_bit_mask(wonder_bit)) != 0
    }

    /// Seeds initial `(world_era, built_wonders_mask)` from `BootstrapS2C` or `continental_lod` v3.
    pub fn apply_bootstrap_lod(&mut self, world_era: u8, built_wonders_mask: u64) {
        let clamped_era = world_era.clamp(1, 5);
        if clamped_era != self.world_era || built_wonders_mask != self.built_wonders_mask {
            self.world_era = clamped_era;
            self.built_wonders_mask = built_wonders_mask;
            self.lod_refresh_pending = true;
        }
    }

    /// Opens or switches the Imperial Charter Ledger panel to `tab` (closes if already on `tab`).
    pub fn toggle_panel(&mut self, tab: EmpirePanelTab) {
        if self.open_panel == Some(tab) {
            self.open_panel = None;
        } else {
            self.open_panel = Some(tab);
        }
    }

    /// Closes the Imperial Charter Ledger panel.
    pub fn close_panel(&mut self) {
        self.open_panel = None;
    }

    /// Total daily Guild Marks tribute across all sworn Vassal Settlements.
    #[must_use]
    pub fn total_vassal_tribute(&self) -> i64 {
        self.vassals.iter().map(|v| v.tribute_marks).sum()
    }

    /// Mean loyalty across all sworn Vassal Settlements (`100` if no vassals).
    #[must_use]
    pub fn average_vassal_loyalty(&self) -> u8 {
        if self.vassals.is_empty() {
            return 100;
        }
        let sum: u32 = self.vassals.iter().map(|v| u32::from(v.loyalty)).sum();
        (sum / (self.vassals.len() as u32)).min(100) as u8
    }

    /// Combined military garrison power contributed by all sworn Vassals.
    #[must_use]
    pub fn total_vassal_garrison(&self) -> u32 {
        self.vassals.iter().map(|v| v.garrison_power).sum()
    }

    /// Active timed Royal Council decrees for HUD/panel badge rendering.
    #[must_use]
    pub fn active_council_decrees(&self) -> Vec<(CouncilOffice, CouncilDecreeKind, i64)> {
        self.council
            .iter()
            .filter_map(|c| {
                c.active_decree
                    .map(|decree| (c.office, decree, c.decree_expires_day))
            })
            .collect()
    }

    /// Returns the first ongoing Territorial War front, if any.
    #[must_use]
    pub fn primary_active_war(&self) -> Option<&WarFrontSummary> {
        self.wars.iter().find(|w| w.status.is_ongoing())
    }

    /// Number of completed Era V World-Wonders recorded for this realm.
    #[must_use]
    pub fn completed_wonder_count(&self) -> usize {
        self.wonders.iter().filter(|w| w.completed).count()
    }

    /// Current build completion percentage (`0..=100`) for `wonder_id`.
    #[must_use]
    pub fn wonder_progress_percent(&self, wonder_id: i64) -> Option<u8> {
        self.wonders
            .iter()
            .find(|w| w.wonder_id == wonder_id)
            .map(WorldWonderSummary::progress_percent)
    }

    /// Enqueues a notification or celebration toast; activates immediately if none is showing.
    pub fn push_toast(
        &mut self,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        accent_rgb: u32,
        total_secs: f32,
        grand_fanfare: bool,
    ) {
        let toast = EmpireToast {
            title: title.into(),
            subtitle: subtitle.into(),
            accent_rgb,
            elapsed_secs: 0.0,
            total_secs: total_secs.max(0.5),
            grand_fanfare,
        };
        if self.active_toast.is_none() {
            self.active_toast = Some(toast);
        } else {
            if self.toast_queue.len() >= 6 {
                let _ = self.toast_queue.pop_front();
            }
            self.toast_queue.push_back(toast);
        }
    }

    /// Advances active toast timelines and active war banner shimmer pulse by `dt_secs`.
    pub fn tick(&mut self, dt_secs: f32) {
        if dt_secs <= 0.0 {
            return;
        }
        if let Some(ref mut banner) = self.active_war_banner {
            banner.pulse_secs += dt_secs;
        }
        if let Some(ref mut toast) = self.active_toast {
            toast.elapsed_secs += dt_secs;
            if toast.elapsed_secs >= toast.total_secs {
                self.active_toast = self.toast_queue.pop_front();
            }
        } else if let Some(next) = self.toast_queue.pop_front() {
            self.active_toast = Some(next);
        }
    }

    /// Applies an authoritative [`EmpireS2C`] server update, refreshing local HUD/ledger state,
    /// queuing any Era/Wonder/War toasts, marking far-LOD dirty when `(world_era, built_wonders_mask)`
    /// changes, and returning an optional verified `sounds.json` cue key to play.
    #[allow(clippy::too_many_lines)]
    pub fn apply_s2c(&mut self, msg: &EmpireS2C) -> Option<String> {
        let cue = match msg {
            EmpireS2C::OverviewSnapshot {
                world_era,
                built_wonders_mask,
                realm,
                vassals,
                dynasty,
                council,
                wars,
                wonders,
            } => {
                self.sync_lod_values(*world_era, *built_wonders_mask);
                self.realm.clone_from(realm);
                self.vassals.clone_from(vassals);
                self.dynasty.clone_from(dynasty);
                self.council.clone_from(council);
                self.wars.clone_from(wars);
                self.wonders.clone_from(wonders);
                self.refresh_war_banner_from_list();
                None
            }
            EmpireS2C::ActionFeedback {
                ok,
                title,
                message,
                sfx_cue,
            } => {
                self.last_feedback = Some((*ok, title.clone(), message.clone()));
                let accent = if *ok { ACCENT_CIVIC } else { ACCENT_CRIMSON };
                self.push_toast(title.clone(), message.clone(), accent, 3.6, false);
                sfx_cue.clone()
            }
            EmpireS2C::EraAndWondersUpdated {
                world_era,
                built_wonders_mask,
                reason,
            } => {
                let era_climbed = *world_era > self.world_era;
                let new_wonders = *built_wonders_mask & !self.built_wonders_mask;
                self.sync_lod_values(*world_era, *built_wonders_mask);
                if let Some(ref mut realm) = self.realm
                    && let Ok(era) = EmpireEra::from_u8(*world_era)
                    && era > realm.era
                {
                    realm.era = era;
                }
                if new_wonders != 0 {
                    self.push_toast(
                        "HORIZON MONUMENT UNVEILED",
                        reason.clone(),
                        ACCENT_GOLD,
                        5.4,
                        true,
                    );
                    Some(SFX_WONDER_COMPLETED.to_owned())
                } else if era_climbed {
                    let era_title = EmpireEra::from_u8(*world_era)
                        .map_or("NEW ERA ASCENDED", EmpireEra::display_name);
                    self.push_toast(era_title, reason.clone(), ACCENT_GOLD, 5.0, true);
                    Some(SFX_ERA_ASCENDED.to_owned())
                } else {
                    None
                }
            }
            EmpireS2C::WarFrontUpdated {
                front,
                banner_headline,
                sfx_cue,
            } => {
                if let Some(slot) = self.wars.iter_mut().find(|w| w.war_id == front.war_id) {
                    *slot = front.clone();
                } else {
                    self.wars.push(front.clone());
                }
                if front.status.is_ongoing() {
                    self.active_war_banner = Some(WarFrontBanner {
                        war_id: front.war_id,
                        rival_name: front.rival.display_name().to_owned(),
                        headline: banner_headline.clone(),
                        war_score: front.war_score,
                        siege_progress: front.siege_progress,
                        our_army_power: front.our_army_power,
                        enemy_army_power: front.enemy_army_power,
                        pulse_secs: 0.0,
                    });
                } else {
                    self.refresh_war_banner_from_list();
                    self.push_toast(
                        banner_headline.clone(),
                        format!(
                            "{} — Final War Score {:+}",
                            front.rival.display_name(),
                            front.war_score
                        ),
                        ACCENT_GOLD,
                        4.5,
                        false,
                    );
                }
                sfx_cue.clone()
            }
            EmpireS2C::WonderProgressUpdated {
                wonder,
                stage_advanced,
                completed_now,
                world_era,
                built_wonders_mask,
                sfx_cue,
            } => {
                self.sync_lod_values(*world_era, *built_wonders_mask);
                if let Some(slot) = self
                    .wonders
                    .iter_mut()
                    .find(|w| w.wonder_id == wonder.wonder_id)
                {
                    *slot = wonder.clone();
                } else {
                    self.wonders.push(wonder.clone());
                }
                if *completed_now {
                    self.push_toast(
                        format!("WORLD-WONDER COMPLETED — {}", wonder.name.to_uppercase()),
                        format!(
                            "{} now towers over the 256-chunk horizon (+{} MW, +{} Marks/day)",
                            wonder.kind.display_name(),
                            wonder.grid_mw,
                            wonder.daily_dividend
                        ),
                        ACCENT_GOLD,
                        5.8,
                        true,
                    );
                    sfx_cue
                        .clone()
                        .or_else(|| Some(SFX_WONDER_COMPLETED.to_owned()))
                } else if *stage_advanced {
                    self.push_toast(
                        format!("WONDER STAGE: {}", wonder.stage.display_name().to_uppercase()),
                        format!("{} reached {}%", wonder.name, wonder.progress_percent()),
                        ACCENT_WONDER_STAGE,
                        3.6,
                        false,
                    );
                    sfx_cue.clone().or_else(|| Some(SFX_WONDER_STAGE.to_owned()))
                } else {
                    sfx_cue.clone()
                }
            }
            EmpireS2C::DynastyAndCouncilUpdated {
                dynasty,
                council,
                headline,
                sfx_cue,
            } => {
                self.dynasty.clone_from(dynasty);
                self.council.clone_from(council);
                self.push_toast("ROYAL COURT", headline.clone(), ACCENT_ROYAL, 4.0, false);
                sfx_cue.clone()
            }
            EmpireS2C::VassalLedgerUpdated {
                realm_id,
                treasury,
                daily_income,
                vassals,
                sfx_cue,
            } => {
                if let Some(ref mut realm) = self.realm
                    && realm.realm_id == *realm_id
                {
                    realm.treasury = *treasury;
                    realm.daily_income = *daily_income;
                }
                self.vassals.clone_from(vassals);
                sfx_cue.clone()
            }
        };

        if cue.is_some() {
            self.last_sfx_cue.clone_from(&cue);
        }
        cue
    }

    fn sync_lod_values(&mut self, world_era: u8, built_wonders_mask: u64) {
        let clamped_era = world_era.clamp(1, 5);
        if clamped_era != self.world_era || built_wonders_mask != self.built_wonders_mask {
            self.world_era = clamped_era;
            self.built_wonders_mask = built_wonders_mask;
            self.lod_refresh_pending = true;
        }
    }

    fn refresh_war_banner_from_list(&mut self) {
        self.active_war_banner = self.primary_active_war().map(|front| WarFrontBanner {
            war_id: front.war_id,
            rival_name: front.rival.display_name().to_owned(),
            headline: format!(
                "{} Front (War Score {:+}, Siege {}%)",
                front.rival.display_name(),
                front.war_score,
                front.siege_progress
            ),
            war_score: front.war_score,
            siege_progress: front.siege_progress,
            our_army_power: front.our_army_power,
            enemy_army_power: front.enemy_army_power,
            pulse_secs: 0.0,
        });
    }

    // ── Ergonomic Client -> Server Request Builders ──────────────────────────────────────────────

    /// Builds a `FoundRealm` charter sealing request.
    #[must_use]
    pub fn request_found_realm(
        name: &str,
        path: CharterPath,
        capital_pos: [i32; 3],
    ) -> EmpireC2S {
        EmpireC2S::FoundRealm {
            name: name.to_owned(),
            path,
            capital_pos,
        }
    }

    /// Builds an `AdvanceEra` request for the active realm.
    #[must_use]
    pub fn request_advance_era(&self) -> Option<EmpireC2S> {
        self.realm
            .as_ref()
            .map(|r| EmpireC2S::AdvanceEra { realm_id: r.realm_id })
    }

    /// Builds a `ToggleEdict` request for the active realm.
    #[must_use]
    pub fn request_toggle_edict(&self, edict: CivicEdict) -> Option<EmpireC2S> {
        self.realm.as_ref().map(|r| EmpireC2S::ToggleEdict {
            realm_id: r.realm_id,
            edict,
        })
    }

    /// Builds an `AnnexVassal` request for the active realm.
    #[must_use]
    pub fn request_annex_vassal(
        &self,
        settlement_name: &str,
        fealty: FealtyTier,
        pos: [i32; 3],
    ) -> Option<EmpireC2S> {
        self.realm.as_ref().map(|r| EmpireC2S::AnnexVassal {
            realm_id: r.realm_id,
            settlement_name: settlement_name.to_owned(),
            fealty,
            pos,
        })
    }

    /// Builds a `DeclareWar` request against `rival`.
    #[must_use]
    pub fn request_declare_war(&self, rival: RivalPower) -> Option<EmpireC2S> {
        self.realm.as_ref().map(|r| EmpireC2S::DeclareWar {
            realm_id: r.realm_id,
            rival,
        })
    }

    /// Builds a `RaiseRegiment` request for the active realm.
    #[must_use]
    pub fn request_raise_regiment(&self, kind: RegimentKind) -> Option<EmpireC2S> {
        self.realm.as_ref().map(|r| EmpireC2S::RaiseRegiment {
            realm_id: r.realm_id,
            kind,
        })
    }

    /// Builds a `CommissionWonder` request for the active realm.
    #[must_use]
    pub fn request_commission_wonder(
        &self,
        kind: WonderKind,
        name: &str,
        wonder_bit: u8,
        anchor_pos: [i32; 3],
    ) -> Option<EmpireC2S> {
        self.realm.as_ref().map(|r| EmpireC2S::CommissionWonder {
            realm_id: r.realm_id,
            kind,
            name: name.to_owned(),
            wonder_bit,
            anchor_pos,
        })
    }

    /// Builds a `ContributeWonder` material/Marks delivery request.
    #[must_use]
    pub const fn request_contribute_wonder(
        wonder_id: i64,
        materials: u32,
        marks: i64,
    ) -> EmpireC2S {
        EmpireC2S::ContributeWonder {
            wonder_id,
            materials,
            marks,
        }
    }
}

#[cfg(test)]
mod tests {
    use guildmark_protocol::d6_empire::{
        CityTier, DiplomaticStance, SFX_BATTLE_VICTORY, SFX_COUNCIL_DECREE, SFX_WAR_DECLARED,
        WarStatus, WonderStage,
    };

    use super::*;

    fn sample_realm(era: EmpireEra) -> RealmSummary {
        RealmSummary {
            realm_id: 1,
            name: "Dawnreach".to_owned(),
            founder_uuid: "u-host".to_owned(),
            founder_name: "Aldric".to_owned(),
            charter_path: CharterPath::Agrarian,
            era,
            tier: CityTier::FreeCity,
            capital_pos: [0, 82, 0],
            treasury: 3200,
            tax_rate_bps: 1000,
            daily_income: 180,
            morale: 80,
            prosperity: 88,
            population: 92,
            active_edicts: vec![CivicEdict::OpenMarkets],
            founded_day: 1,
        }
    }

    #[test]
    fn era_advancement_triggers_lod_refresh_and_fanfare_toast() {
        let mut client = EmpireClientState::new();
        assert_eq!(client.lod_horizon_state(), (1, 0));
        assert_eq!(client.take_lod_refresh(), None);

        let _ = client.apply_s2c(&EmpireS2C::OverviewSnapshot {
            world_era: 1,
            built_wonders_mask: 0,
            realm: Some(sample_realm(EmpireEra::Charter)),
            vassals: Vec::new(),
            dynasty: None,
            council: Vec::new(),
            wars: Vec::new(),
            wonders: Vec::new(),
        });

        let cue = client.apply_s2c(&EmpireS2C::EraAndWondersUpdated {
            world_era: 5,
            built_wonders_mask: 0,
            reason: "Dawnreach ascended to Era V: Sovereign Empire".to_owned(),
        });
        assert_eq!(cue.as_deref(), Some(SFX_ERA_ASCENDED));
        assert_eq!(client.lod_horizon_state(), (5, 0));
        assert_eq!(client.take_lod_refresh(), Some((5, 0)));
        assert_eq!(client.take_lod_refresh(), None);
        assert_eq!(
            client.realm.as_ref().map(|r| r.era),
            Some(EmpireEra::SovereignEmpire)
        );
        assert!(client.active_toast.as_ref().is_some_and(|t| t.grand_fanfare));

        // Toast fades in and eventually clears cleanly on tick.
        client.tick(0.5);
        assert!(client.active_toast.as_ref().is_some_and(|t| t.alpha() > 0.9));
        client.tick(6.0);
        assert!(client.active_toast.is_none());
    }

    #[test]
    fn war_score_and_siege_banner_updates_cleanly() {
        let mut client = EmpireClientState::new();
        let active_front = WarFrontSummary {
            war_id: 7,
            realm_id: 1,
            rival: RivalPower::IronHounds,
            stance: DiplomaticStance::AtWar,
            status: WarStatus::SiegeInProgress,
            war_score: 54,
            our_army_power: 140,
            enemy_army_power: 88,
            supply_rating: 115,
            siege_progress: 60,
            pending_repairs: 6,
            started_day: 8,
        };
        let cue1 = client.apply_s2c(&EmpireS2C::WarFrontUpdated {
            front: active_front.clone(),
            banner_headline: "GRAND SIEGE — The Iron Hounds (60%)".to_owned(),
            sfx_cue: Some(SFX_WAR_DECLARED.to_owned()),
        });
        assert_eq!(cue1.as_deref(), Some(SFX_WAR_DECLARED));
        assert!(client.active_war_banner.is_some());
        if let Some(ref banner) = client.active_war_banner {
            assert_eq!(banner.war_score, 54);
            assert_eq!(banner.siege_progress, 60);
        }

        // Concluding the war with Victory clears the live war banner and queues a victory toast.
        let mut won_front = active_front;
        won_front.status = WarStatus::Victory;
        won_front.war_score = 100;
        won_front.siege_progress = 100;
        let cue2 = client.apply_s2c(&EmpireS2C::WarFrontUpdated {
            front: won_front,
            banner_headline: "VICTORY — The Iron Hounds Citadel Capitulates!".to_owned(),
            sfx_cue: Some(SFX_BATTLE_VICTORY.to_owned()),
        });
        assert_eq!(cue2.as_deref(), Some(SFX_BATTLE_VICTORY));
        assert!(client.active_war_banner.is_none());
        assert!(client.active_toast.is_some());
    }

    #[test]
    fn wonder_stages_and_completion_update_horizon_mask_and_celebration_toast() {
        let mut client = EmpireClientState::new();
        client.apply_bootstrap_lod(5, 0);
        assert_eq!(client.take_lod_refresh(), Some((5, 0)));

        let wonder_bit = 2u8;
        let mut wonder = WorldWonderSummary {
            wonder_id: 3,
            realm_id: 1,
            kind: WonderKind::RiftEngine,
            name: "Crown of the Rift".to_owned(),
            wonder_bit,
            stage: WonderStage::Masonry,
            anchor_pos: [480, 124, -220],
            resources_contributed: 420,
            resources_required: 1400,
            grid_mw: 220,
            daily_dividend: 120,
            completed: false,
            started_day: 20,
            completed_day: None,
        };

        let cue_stage = client.apply_s2c(&EmpireS2C::WonderProgressUpdated {
            wonder: wonder.clone(),
            stage_advanced: true,
            completed_now: false,
            world_era: 5,
            built_wonders_mask: 0,
            sfx_cue: None,
        });
        assert_eq!(cue_stage.as_deref(), Some(SFX_WONDER_STAGE));
        assert_eq!(client.wonder_progress_percent(3), Some(30));
        assert!(!client.is_wonder_built(wonder_bit));
        assert_eq!(client.take_lod_refresh(), None);

        // Complete the World-Wonder -> bit 2 flips in built_wonders_mask & grand celebration fires!
        client.tick(5.0); // clear stage toast
        wonder.stage = WonderStage::Completed;
        wonder.resources_contributed = 1400;
        wonder.completed = true;
        wonder.completed_day = Some(26);
        let mask = wonder_bit_mask(wonder_bit);

        let cue_done = client.apply_s2c(&EmpireS2C::WonderProgressUpdated {
            wonder,
            stage_advanced: true,
            completed_now: true,
            world_era: 5,
            built_wonders_mask: mask,
            sfx_cue: None,
        });
        assert_eq!(cue_done.as_deref(), Some(SFX_WONDER_COMPLETED));
        assert!(client.is_wonder_built(wonder_bit));
        assert_eq!(client.completed_wonder_count(), 1);
        assert_eq!(client.lod_horizon_state(), (5, mask));
        assert_eq!(client.take_lod_refresh(), Some((5, mask)));
        assert!(client.active_toast.as_ref().is_some_and(|t| {
            t.grand_fanfare && t.accent_rgb == ACCENT_GOLD && t.title.contains("CROWN OF THE RIFT")
        }));
    }

    #[test]
    fn vassal_ledger_and_council_decrees_track_accurately() {
        let mut client = EmpireClientState::new();
        client.toggle_panel(EmpirePanelTab::VassalsAndTreasury);
        assert_eq!(client.open_panel, Some(EmpirePanelTab::VassalsAndTreasury));
        client.toggle_panel(EmpirePanelTab::VassalsAndTreasury);
        assert_eq!(client.open_panel, None);

        let _ = client.apply_s2c(&EmpireS2C::OverviewSnapshot {
            world_era: 2,
            built_wonders_mask: 0,
            realm: Some(sample_realm(EmpireEra::Barony)),
            vassals: vec![
                VassalSummary {
                    vassal_id: 1,
                    realm_id: 1,
                    settlement_name: "Oakford".to_owned(),
                    fealty: FealtyTier::Vassal,
                    loyalty: 80,
                    tribute_marks: 30,
                    garrison_power: 22,
                    pos: [120, 74, 80],
                    sworn_day: 2,
                },
                VassalSummary {
                    vassal_id: 2,
                    realm_id: 1,
                    settlement_name: "Ironcrag".to_owned(),
                    fealty: FealtyTier::March,
                    loyalty: 90,
                    tribute_marks: 20,
                    garrison_power: 42,
                    pos: [-160, 90, 110],
                    sworn_day: 3,
                },
            ],
            dynasty: None,
            council: Vec::new(),
            wars: Vec::new(),
            wonders: Vec::new(),
        });
        assert_eq!(client.total_vassal_tribute(), 50);
        assert_eq!(client.average_vassal_loyalty(), 85);
        assert_eq!(client.total_vassal_garrison(), 64);

        let cue = client.apply_s2c(&EmpireS2C::DynastyAndCouncilUpdated {
            dynasty: Some(DynastySummary {
                dynasty_id: 1,
                realm_id: 1,
                house_name: "House Vaelen".to_owned(),
                motto: "Iron and Dawn".to_owned(),
                monarch_name: "Aldric I".to_owned(),
                monarch_age: 30,
                generation: 1,
                legitimacy: 90,
                heir_name: Some("Lyra".to_owned()),
                heir_age: 9,
                founded_day: 4,
            }),
            council: vec![CouncilMemberSummary {
                member_id: 1,
                realm_id: 1,
                office: CouncilOffice::Treasurer,
                holder_name: "Maren".to_owned(),
                skill_level: 7,
                active_decree: Some(CouncilDecreeKind::ImperialAudit),
                decree_expires_day: 14,
            }],
            headline: "Imperial Audit proclaimed".to_owned(),
            sfx_cue: Some(SFX_COUNCIL_DECREE.to_owned()),
        });
        assert_eq!(cue.as_deref(), Some(SFX_COUNCIL_DECREE));
        assert_eq!(
            client.active_council_decrees(),
            vec![(CouncilOffice::Treasurer, CouncilDecreeKind::ImperialAudit, 14)]
        );
    }
}
