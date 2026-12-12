//! Client-side Slice D4 view models & state (`guildmark-client`): dark-iron & burnished-gold
//! Field Boss health/posture/phase bar, instanced per-player Boss Loot claim toast, Hollow Crown
//! main story chapter banner & codex, Capital/Lair/Outlaw exploration HUD, Capital Faction
//! standings, Named Companion & Co-Op Party HUD widgets, and boss music/SFX audio cue triggers.

use std::collections::BTreeMap;

use guildmark_protocol::d4_story::{
    BossBarState, BossInstancedLootDrop, BossKind, BossTelegraphKind, CapitalLayoutSummary,
    CompanionCommandKind, CompanionKind, CompanionSummary, FactionKind, FactionStandingSummary,
    HOLLOW_CROWN_SHARDS, HollowCrownChapter, HollowCrownProgress, LairProgressSummary,
    OutlawEventSummary, PartyActionKind, PartyRosterSummary, StoryC2S, StoryS2C,
};

use crate::hud::HudMeter;

// ── Guildmark Dark-Iron & Burnished-Gold Palette Constants ───────────────────────────────────────

/// Deep forged dark-iron panel background (`0x001B_1918`).
pub const THEME_DARK_IRON_BG: u32 = 0x001B_1918;
/// Burnished Guildmark gold border & chapter flourish (`0x00D8_B458`).
pub const THEME_BURNISHED_GOLD: u32 = 0x00D8_B458;
/// Crimson boss health bar fill (`0x00A8_2A2A`).
pub const THEME_BOSS_CRIMSON: u32 = 0x00A8_2A2A;
/// Radiant posture/stance meter fill (`0x00E8_C258`).
pub const THEME_POSTURE_AMBER: u32 = 0x00E8_C258;
/// Hollow Crown amethyst violet accent (`0x00C0_8CFF`).
pub const THEME_HOLLOW_CROWN_VIOLET: u32 = 0x00C0_8CFF;
/// Bright gold flash when a boss's posture breaks (`0x00F6_DC84`).
pub const THEME_STAGGER_FLASH: u32 = 0x00F6_DC84;

// ── View Models & Timed Overlays ─────────────────────────────────────────────────────────────────

/// Dark-iron & burnished-gold Boss health, posture, phase, telegraph, and Co-Op scaling bar.
#[derive(Clone, Debug)]
pub struct BossBarViewModel {
    /// Persistent server encounter ID.
    pub encounter_id: i64,
    /// Server entity ID for world-space lock-on integration.
    pub entity_id: i32,
    /// Boss archetype.
    pub kind: BossKind,
    /// Display title rendered above the bar.
    pub name: String,
    /// Current combat phase (`1..=max_phases`).
    pub phase: u8,
    /// Total phase pips rendered on the frame.
    pub max_phases: u8,
    /// Eased HP meter with delayed golden damage trail.
    pub hp_meter: HudMeter,
    /// Eased posture/stance build-up meter.
    pub posture_meter: HudMeter,
    /// Whether the boss is stance-broken and vulnerable to a Riposte.
    pub staggered: bool,
    /// Current incoming attack telegraph.
    pub telegraph: BossTelegraphKind,
    /// Remaining windup seconds for the active telegraph.
    pub telegraph_remaining_secs: f32,
    /// Active Co-Op fighter count scaling this encounter.
    pub coop_player_count: u8,
    /// Applied Co-Op HP multiplier (`1.0 + 0.45 * (n - 1)`).
    pub hp_scale_mult: f32,
    /// Frame background RGB (`THEME_DARK_IRON_BG`).
    pub frame_bg_rgb: u32,
    /// Frame border RGB (`THEME_BURNISHED_GOLD`, brightening on stance break).
    pub frame_border_rgb: u32,
    /// Health bar fill RGB (`THEME_BOSS_CRIMSON`).
    pub hp_fill_rgb: u32,
    /// Posture bar fill RGB (`THEME_POSTURE_AMBER` / `THEME_STAGGER_FLASH`).
    pub posture_fill_rgb: u32,
}

impl BossBarViewModel {
    /// Constructs a fresh dark-iron & gold [`BossBarViewModel`] from an authoritative wire snapshot.
    #[must_use]
    pub fn from_wire(state: &BossBarState) -> Self {
        Self {
            encounter_id: state.encounter_id,
            entity_id: state.entity_id,
            kind: state.kind,
            name: state.name.clone(),
            phase: state.phase,
            max_phases: state.max_phases,
            hp_meter: HudMeter::new(state.hp, state.max_hp.max(1.0)),
            posture_meter: HudMeter::new(state.posture, state.max_posture.max(1.0)),
            staggered: state.staggered,
            telegraph: state.telegraph,
            telegraph_remaining_secs: f32::from(state.telegraph_ticks) * 0.05,
            coop_player_count: state.coop_player_count,
            hp_scale_mult: state.hp_scale_mult,
            frame_bg_rgb: THEME_DARK_IRON_BG,
            frame_border_rgb: if state.staggered {
                THEME_STAGGER_FLASH
            } else {
                THEME_BURNISHED_GOLD
            },
            hp_fill_rgb: THEME_BOSS_CRIMSON,
            posture_fill_rgb: if state.staggered {
                THEME_STAGGER_FLASH
            } else {
                THEME_POSTURE_AMBER
            },
        }
    }

    /// Updates this view model in-place while preserving smooth damage trails on `hp_meter`.
    pub fn update_from_wire(&mut self, state: &BossBarState) {
        self.entity_id = state.entity_id;
        self.kind = state.kind;
        self.name.clone_from(&state.name);
        self.phase = state.phase;
        self.max_phases = state.max_phases;
        self.hp_meter.set(state.hp, state.max_hp.max(1.0));
        self.posture_meter
            .set(state.posture, state.max_posture.max(1.0));
        self.staggered = state.staggered;
        self.telegraph = state.telegraph;
        self.telegraph_remaining_secs = f32::from(state.telegraph_ticks) * 0.05;
        self.coop_player_count = state.coop_player_count;
        self.hp_scale_mult = state.hp_scale_mult;
        self.frame_border_rgb = if state.staggered {
            THEME_STAGGER_FLASH
        } else {
            THEME_BURNISHED_GOLD
        };
        self.posture_fill_rgb = if state.staggered {
            THEME_STAGGER_FLASH
        } else {
            THEME_POSTURE_AMBER
        };
    }

    /// Advances smooth HP/posture bar trails and telegraph countdown.
    pub fn tick(&mut self, dt_secs: f32) {
        if dt_secs <= 0.0 {
            return;
        }
        self.hp_meter.tick(dt_secs);
        self.posture_meter.tick(dt_secs);
        self.telegraph_remaining_secs = (self.telegraph_remaining_secs - dt_secs).max(0.0);
        if self.telegraph_remaining_secs <= 0.0 {
            self.telegraph = BossTelegraphKind::None;
        }
    }

    /// Returns the short uppercase telegraph warning badge when a heavy windup is active.
    #[must_use]
    pub const fn telegraph_warning(&self) -> Option<&'static str> {
        if self.staggered {
            Some("STANCE BROKEN — RIPOSTE")
        } else {
            self.telegraph.warning_label()
        }
    }

    /// Formats a compact Co-Op scaling badge (e.g. `"2P CO-OP ×1.45"`) when more than one player fights.
    #[must_use]
    pub fn coop_badge(&self) -> Option<String> {
        if self.coop_player_count > 1 {
            Some(format!(
                "{}P CO-OP ×{:.2}",
                self.coop_player_count, self.hp_scale_mult
            ))
        } else {
            None
        }
    }
}

/// Timed notification toast for an independent instanced Boss Loot drop or claim.
#[derive(Clone, Debug, PartialEq)]
pub struct BossLootToast {
    /// Drop ID associated with this toast.
    pub drop_id: i64,
    /// Primary toast heading (e.g. `"BOSS SPOILS — GNARLTOOTH"` or `"SPOILS CLAIMED"`).
    pub title: String,
    /// Summary subtitle naming Guild Marks, XP, and featured rolled item.
    pub subtitle: String,
    /// Rarity / burnished-gold accent color (`0x00RR_GGBB`).
    pub accent_rgb: u32,
    /// Elapsed animation time in seconds.
    pub elapsed_secs: f32,
    /// Total lifetime in seconds.
    pub total_secs: f32,
}

impl BossLootToast {
    /// Evaluates smooth fade-in / fade-out opacity in `0.0..=1.0`.
    #[must_use]
    pub fn alpha(&self) -> f32 {
        let fade_in = (self.elapsed_secs / 0.35).clamp(0.0, 1.0);
        let fade_out = ((self.total_secs - self.elapsed_secs) / 0.80).clamp(0.0, 1.0);
        fade_in.min(fade_out).clamp(0.0, 1.0)
    }
}

/// Calligraphic banner shown on Boss vanquish (`FOE VANQUISHED`) or Hollow Crown chapter beats.
#[derive(Clone, Debug, PartialEq)]
pub struct StoryBannerViewModel {
    /// Primary calligraphic title.
    pub title: String,
    /// Secondary chapter / foe subtitle.
    pub subtitle: String,
    /// Accent RGB color (`THEME_BURNISHED_GOLD` or `THEME_HOLLOW_CROWN_VIOLET`).
    pub accent_rgb: u32,
    /// Elapsed animation time in seconds.
    pub elapsed_secs: f32,
    /// Total display duration in seconds.
    pub total_secs: f32,
}

impl StoryBannerViewModel {
    /// Evaluates banner opacity in `0.0..=1.0`.
    #[must_use]
    pub fn alpha(&self) -> f32 {
        let fade_in = (self.elapsed_secs / 0.65).clamp(0.0, 1.0);
        let fade_out = ((self.total_secs - self.elapsed_secs) / 1.15).clamp(0.0, 1.0);
        fade_in.min(fade_out).clamp(0.0, 1.0)
    }

    /// Subtle upward entrance motion in GUI pixels (`4.0 -> 0.0`).
    #[must_use]
    pub fn rise_px(&self) -> f32 {
        let fade_in = (self.elapsed_secs / 0.65).clamp(0.0, 1.0);
        (1.0 - fade_in) * 4.0
    }
}

/// Short timed Companion dialogue bark overlay on the HUD.
#[derive(Clone, Debug, PartialEq)]
pub struct CompanionBarkOverlay {
    /// Speaking Companion identity.
    pub companion: CompanionKind,
    /// Spoken line.
    pub line: String,
    /// Signature Companion RGB tint.
    pub color_rgb: u32,
    /// Remaining display duration in seconds.
    pub remaining_secs: f32,
}

/// Client-side Hollow Crown main story tracker & codex state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HollowCrownCodexState {
    /// Current main story chapter.
    pub chapter: HollowCrownChapter,
    /// Shards recovered so far (`0..=7`).
    pub shards_found: u8,
    /// Total shards required (`7`).
    pub total_shards: u8,
    /// Currently tracked Courtier vault Lair ID.
    pub active_vault_lair_id: Option<i64>,
    /// Shard Compass destination coordinate.
    pub compass_target: Option<[i32; 3]>,
    /// Whether all 7 shards are held and the Hollow Throne is open.
    pub throne_unlocked: bool,
    /// Whether the Hollow King has been vanquished.
    pub hollow_king_slain: bool,
    /// World-scoped story flags synchronized from the Chronicle.
    pub world_flags: BTreeMap<String, String>,
}

impl Default for HollowCrownCodexState {
    fn default() -> Self {
        Self {
            chapter: HollowCrownChapter::NotStarted,
            shards_found: 0,
            total_shards: HOLLOW_CROWN_SHARDS,
            active_vault_lair_id: None,
            compass_target: None,
            throne_unlocked: false,
            hollow_king_slain: false,
            world_flags: BTreeMap::new(),
        }
    }
}

impl HollowCrownCodexState {
    /// Updates codex fields from a server [`HollowCrownProgress`] snapshot.
    pub fn apply_progress(&mut self, p: &HollowCrownProgress) {
        self.chapter = p.chapter;
        self.shards_found = p.shards_found;
        self.active_vault_lair_id = p.active_vault_lair_id;
        self.compass_target = p.compass_target;
        self.throne_unlocked = p.throne_unlocked;
        self.hollow_king_slain = p.hollow_king_slain;
        self.world_flags.clear();
        for f in &p.world_flags {
            self.world_flags.insert(f.key.clone(), f.value.clone());
        }
    }

    /// Current chapter display title.
    #[must_use]
    pub const fn chapter_title(&self) -> &'static str {
        self.chapter.title()
    }

    /// Current active quest objective string.
    #[must_use]
    pub const fn objective_text(&self) -> &'static str {
        self.chapter.objective()
    }
}

/// Audio directives produced by [`StoryAndBossClientState::apply_s2c`] for `MusicController` & SFX.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoryAudioTrigger {
    /// Verified `sounds.json` boss music track to crossfade into (when changed).
    pub music_key: Option<String>,
    /// `true` when the active boss encounter ended and ambient regional music should resume.
    pub restore_region_music: bool,
    /// Verified `sounds.json` one-shot SFX cue to play immediately.
    pub sfx_cue: Option<String>,
}

// ── Complete Slice D4 Client State ───────────────────────────────────────────────────────────────

/// Client-side Slice D4 state owned by `GuildmarkClientState` in `PunyHorizon`.
#[derive(Clone, Debug, Default)]
pub struct StoryAndBossClientState {
    /// Active Boss health/posture/phase bar view model (dark-iron & gold).
    pub active_boss: Option<BossBarViewModel>,
    /// Currently playing boss music track key (used to deduplicate crossfade requests).
    pub active_boss_music: Option<String>,
    /// Unclaimed independent instanced boss loot drops belonging to this player.
    pub pending_boss_loot: Vec<BossInstancedLootDrop>,
    /// Active timed loot drop/claim toast.
    pub loot_toast: Option<BossLootToast>,
    /// Active calligraphic victory or Hollow Crown chapter banner.
    pub story_banner: Option<StoryBannerViewModel>,
    /// Hollow Crown main story tracker & world-flag codex.
    pub hollow_crown: HollowCrownCodexState,
    /// Currently visited Walled Capital layout, gatehouses, and districts.
    pub active_capital: Option<CapitalLayoutSummary>,
    /// Currently explored Lair / Courtier Vault room state.
    pub active_lair: Option<LairProgressSummary>,
    /// Nearby active Outlaw ambush/bounty events.
    pub outlaw_events: Vec<OutlawEventSummary>,
    /// Capital Faction standings (`Starwatch`, `Hearthsworn`, `QuietHand`).
    pub factions: Vec<FactionStandingSummary>,
    /// Currently active traveling Companion.
    pub active_companion: Option<CompanionKind>,
    /// Known Named Companion roster & loyalty states.
    pub companions: Vec<CompanionSummary>,
    /// Timed Companion dialogue bark overlay.
    pub companion_bark: Option<CompanionBarkOverlay>,
    /// Active Co-Op Party roster & shared buff bitmask.
    pub party: Option<PartyRosterSummary>,
}

impl StoryAndBossClientState {
    /// Creates an empty Slice D4 client state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Advances smooth Boss HP/posture trails, banners, loot toasts, and companion bark timers.
    pub fn tick(&mut self, dt_secs: f32) {
        if dt_secs <= 0.0 {
            return;
        }
        if let Some(ref mut boss) = self.active_boss {
            boss.tick(dt_secs);
        }
        if let Some(ref mut toast) = self.loot_toast {
            toast.elapsed_secs += dt_secs;
            if toast.elapsed_secs >= toast.total_secs {
                self.loot_toast = None;
            }
        }
        if let Some(ref mut banner) = self.story_banner {
            banner.elapsed_secs += dt_secs;
            if banner.elapsed_secs >= banner.total_secs {
                self.story_banner = None;
            }
        }
        if let Some(ref mut bark) = self.companion_bark {
            bark.remaining_secs -= dt_secs;
            if bark.remaining_secs <= 0.0 {
                self.companion_bark = None;
            }
        }
    }

    /// Applies an authoritative [`StoryS2C`] packet and returns any music/SFX triggers to execute.
    #[allow(clippy::too_many_lines)]
    pub fn apply_s2c(&mut self, msg: &StoryS2C) -> StoryAudioTrigger {
        let mut audio = StoryAudioTrigger::default();
        match msg {
            StoryS2C::CapitalLayoutSync { layout } => {
                self.active_capital = Some(layout.clone());
            }
            StoryS2C::LairProgressSync { progress, sfx_cue } => {
                self.active_lair = Some(progress.clone());
                audio.sfx_cue.clone_from(sfx_cue);
            }
            StoryS2C::BossEncounterSync {
                boss,
                music_key,
                sfx_cue,
            } => {
                if boss.active {
                    if let Some(ref mut existing) = self.active_boss
                        && existing.encounter_id == boss.encounter_id
                    {
                        existing.update_from_wire(boss);
                    } else {
                        self.active_boss = Some(BossBarViewModel::from_wire(boss));
                    }
                    if let Some(track) = music_key
                        && self.active_boss_music.as_deref() != Some(track.as_str())
                    {
                        self.active_boss_music = Some(track.clone());
                        audio.music_key = Some(track.clone());
                    }
                } else if self
                    .active_boss
                    .as_ref()
                    .is_some_and(|b| b.encounter_id == boss.encounter_id)
                {
                    self.active_boss = None;
                    if self.active_boss_music.take().is_some() {
                        audio.restore_region_music = true;
                    }
                }
                audio.sfx_cue.clone_from(sfx_cue);
            }
            StoryS2C::BossVanquished {
                encounter_id,
                banner_title,
                banner_subtitle,
                sfx_cue,
                ..
            } => {
                if self
                    .active_boss
                    .as_ref()
                    .is_some_and(|b| b.encounter_id == *encounter_id)
                {
                    self.active_boss = None;
                }
                if self.active_boss_music.take().is_some() {
                    audio.restore_region_music = true;
                }
                self.story_banner = Some(StoryBannerViewModel {
                    title: banner_title.clone(),
                    subtitle: banner_subtitle.clone(),
                    accent_rgb: THEME_BURNISHED_GOLD,
                    elapsed_secs: 0.0,
                    total_secs: 5.5,
                });
                audio.sfx_cue = Some(sfx_cue.clone());
            }
            StoryS2C::BossLootDropped { drop } => {
                if !drop.claimed {
                    self.pending_boss_loot.retain(|d| d.drop_id != drop.drop_id);
                    self.pending_boss_loot.push(drop.clone());
                    let top_item = drop.items.first();
                    let accent = top_item.map_or(THEME_BURNISHED_GOLD, |i| i.rarity.accent_rgb());
                    let item_summary = top_item.map_or_else(
                        || "Instanced Spoils Ready".to_owned(),
                        |i| format!("{} ×{}", i.display_name, i.count),
                    );
                    self.loot_toast = Some(BossLootToast {
                        drop_id: drop.drop_id,
                        title: format!("INSTANCED SPOILS — {}", drop.boss_name.to_uppercase()),
                        subtitle: format!(
                            "+{} Marks · +{} XP · {item_summary}",
                            drop.guild_marks, drop.xp
                        ),
                        accent_rgb: accent,
                        elapsed_secs: 0.0,
                        total_secs: 6.0,
                    });
                }
            }
            StoryS2C::BossLootClaimed {
                drop_id,
                guild_marks,
                xp,
                items_granted,
            } => {
                self.pending_boss_loot.retain(|d| d.drop_id != *drop_id);
                self.loot_toast = Some(BossLootToast {
                    drop_id: *drop_id,
                    title: "BOSS SPOILS CLAIMED".to_owned(),
                    subtitle: format!(
                        "+{guild_marks} Guild Marks · +{xp} XP · {items_granted} item(s)"
                    ),
                    accent_rgb: THEME_BURNISHED_GOLD,
                    elapsed_secs: 0.0,
                    total_secs: 3.8,
                });
            }
            StoryS2C::OutlawEventSync { event } => {
                self.outlaw_events.retain(|e| e.event_id != event.event_id);
                if !event.resolved {
                    self.outlaw_events.push(event.clone());
                }
            }
            StoryS2C::FactionStandingsSync { standings, sfx_cue } => {
                self.factions.clone_from(standings);
                audio.sfx_cue.clone_from(sfx_cue);
            }
            StoryS2C::CompanionRosterSync {
                active,
                roster,
                bark_line,
                sfx_cue,
            } => {
                self.active_companion = *active;
                self.companions.clone_from(roster);
                if let Some(line) = bark_line {
                    let speaker = active.unwrap_or(CompanionKind::Bram);
                    self.companion_bark = Some(CompanionBarkOverlay {
                        companion: speaker,
                        line: line.clone(),
                        color_rgb: speaker.color_rgb(),
                        remaining_secs: 5.0,
                    });
                }
                audio.sfx_cue.clone_from(sfx_cue);
            }
            StoryS2C::PartyRosterSync { roster } => {
                self.party.clone_from(roster);
            }
            StoryS2C::HollowCrownSync {
                progress,
                chapter_banner_title,
                chapter_banner_subtitle,
                sfx_cue,
            } => {
                self.hollow_crown.apply_progress(progress);
                if let Some(title) = chapter_banner_title {
                    self.story_banner = Some(StoryBannerViewModel {
                        title: title.clone(),
                        subtitle: chapter_banner_subtitle
                            .clone()
                            .unwrap_or_else(|| progress.chapter.objective().to_owned()),
                        accent_rgb: THEME_HOLLOW_CROWN_VIOLET,
                        elapsed_secs: 0.0,
                        total_secs: 6.2,
                    });
                }
                audio.sfx_cue.clone_from(sfx_cue);
            }
        }
        audio
    }

    // ── Query & Wire Builder Helpers ─────────────────────────────────────────────────────────────

    /// Looks up the local player's standing for one Capital Faction.
    #[must_use]
    pub fn faction_standing(&self, faction: FactionKind) -> Option<&FactionStandingSummary> {
        self.factions.iter().find(|f| f.faction == faction)
    }

    /// Looks up the currently active Companion's summary for the HUD widget.
    #[must_use]
    pub fn active_companion_summary(&self) -> Option<&CompanionSummary> {
        let active = self.active_companion?;
        self.companions.iter().find(|c| c.kind == active)
    }

    /// Builds a `StoryC2S::ClaimBossLoot` packet for one pending instanced boss drop.
    #[must_use]
    pub const fn request_claim_boss_loot(drop_id: i64) -> StoryC2S {
        StoryC2S::ClaimBossLoot { drop_id }
    }

    /// Builds a `StoryC2S::CompanionCommand` packet.
    #[must_use]
    pub const fn request_companion_command(
        kind: CompanionKind,
        command: CompanionCommandKind,
        pos: Option<[i32; 3]>,
    ) -> StoryC2S {
        StoryC2S::CompanionCommand { kind, command, pos }
    }

    /// Builds a `StoryC2S::PartyAction` packet.
    #[must_use]
    pub fn request_party_action(action: PartyActionKind, target_uuid: Option<&str>) -> StoryC2S {
        StoryC2S::PartyAction {
            action,
            target_uuid: target_uuid.map(ToOwned::to_owned),
        }
    }

    /// Builds a `StoryC2S::FactionAction` packet.
    #[must_use]
    pub const fn request_faction_advance(faction: FactionKind) -> StoryC2S {
        StoryC2S::FactionAction {
            faction,
            advance_chapter: true,
        }
    }

    /// Builds a `StoryC2S::RequestFullStorySync` packet for initial join / reconnect.
    #[must_use]
    pub const fn request_full_sync() -> StoryC2S {
        StoryC2S::RequestFullStorySync
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use guildmark_protocol::d4_story::{
        BossLootItem, BossLootRarity, CompanionOrderMode, HollowCrownProgress,
        MUSIC_FALLEN_WARDEN, MUSIC_FALLEN_WARDEN_2, PARTY_BUFF_FELLOWSHIP_PAY,
        PARTY_BUFF_FRIENDLY_FIRE_GUARD, PartyMemberSummary, SFX_COMPANION_APPROVE,
        SFX_FACTION_HEARTHSWORN_RANK, SFX_FOE_VANQUISHED, SFX_STORY_DISCOVER, SFX_WARDEN_INTRO,
        SFX_WARDEN_PHASE2, StoryFlagEntry,
    };

    #[test]
    fn boss_bar_phase_posture_coop_badge_and_music_transitions() {
        let mut client = StoryAndBossClientState::new();

        // Phase 1 Fallen Warden in 2-player Co-Op
        let p1 = StoryS2C::BossEncounterSync {
            boss: BossBarState {
                encounter_id: 10,
                entity_id: 77,
                kind: BossKind::FallenWarden,
                name: "Halvard, the Fallen Warden".to_owned(),
                phase: 1,
                max_phases: 2,
                hp: 435.0,
                max_hp: 435.0,
                posture: 40.0,
                max_posture: 170.0,
                staggered: false,
                telegraph: BossTelegraphKind::OverheadSlam,
                telegraph_ticks: 20,
                coop_player_count: 2,
                hp_scale_mult: 1.45,
                active: true,
            },
            music_key: Some(MUSIC_FALLEN_WARDEN.to_owned()),
            sfx_cue: Some(SFX_WARDEN_INTRO.to_owned()),
        };
        let audio1 = client.apply_s2c(&p1);
        assert_eq!(audio1.music_key.as_deref(), Some(MUSIC_FALLEN_WARDEN));
        assert_eq!(audio1.sfx_cue.as_deref(), Some(SFX_WARDEN_INTRO));
        assert!(!audio1.restore_region_music);

        let bar = client.active_boss.as_ref();
        assert!(bar.is_some());
        if let Some(b) = bar {
            assert_eq!(b.frame_bg_rgb, THEME_DARK_IRON_BG);
            assert_eq!(b.frame_border_rgb, THEME_BURNISHED_GOLD);
            assert_eq!(b.coop_badge().as_deref(), Some("2P CO-OP ×1.45"));
            assert_eq!(b.telegraph_warning(), Some("OVERHEAD SLAM"));
        }

        // Phase 2 + stance broken -> crossfade to Phase 2 music & bright stagger frame
        let p2 = StoryS2C::BossEncounterSync {
            boss: BossBarState {
                encounter_id: 10,
                entity_id: 77,
                kind: BossKind::FallenWarden,
                name: "Halvard, the Fallen Warden".to_owned(),
                phase: 2,
                max_phases: 2,
                hp: 180.0,
                max_hp: 435.0,
                posture: 0.0,
                max_posture: 170.0,
                staggered: true,
                telegraph: BossTelegraphKind::FlameWave,
                telegraph_ticks: 26,
                coop_player_count: 2,
                hp_scale_mult: 1.45,
                active: true,
            },
            music_key: Some(MUSIC_FALLEN_WARDEN_2.to_owned()),
            sfx_cue: Some(SFX_WARDEN_PHASE2.to_owned()),
        };
        let audio2 = client.apply_s2c(&p2);
        assert_eq!(audio2.music_key.as_deref(), Some(MUSIC_FALLEN_WARDEN_2));
        assert_eq!(audio2.sfx_cue.as_deref(), Some(SFX_WARDEN_PHASE2));
        assert_eq!(
            client.active_boss.as_ref().and_then(BossBarViewModel::telegraph_warning),
            Some("STANCE BROKEN — RIPOSTE")
        );

        // Smooth tick advances trail without panicking
        client.tick(0.25);

        // Vanquished -> clears Boss bar, restores region music, raises FOE VANQUISHED banner & SFX
        let dead = StoryS2C::BossVanquished {
            encounter_id: 10,
            boss_kind: BossKind::FallenWarden,
            boss_name: "Halvard, the Fallen Warden".to_owned(),
            banner_title: "FOE VANQUISHED".to_owned(),
            banner_subtitle: "Halvard, the Fallen Warden".to_owned(),
            sfx_cue: SFX_FOE_VANQUISHED.to_owned(),
        };
        let audio3 = client.apply_s2c(&dead);
        assert!(audio3.restore_region_music);
        assert_eq!(audio3.sfx_cue.as_deref(), Some(SFX_FOE_VANQUISHED));
        assert!(client.active_boss.is_none());
        assert!(client.story_banner.as_ref().is_some_and(|b| b.title == "FOE VANQUISHED"));
    }

    #[test]
    fn instanced_loot_drop_and_claim_updates_inbox_and_toast() {
        let mut client = StoryAndBossClientState::new();
        let drop_pkt = StoryS2C::BossLootDropped {
            drop: BossInstancedLootDrop {
                drop_id: 42,
                encounter_id: 10,
                boss_kind: BossKind::ElderDragon,
                boss_name: "Cindermaw, Elder Dragon".to_owned(),
                recipient_uuid: "u-host".to_owned(),
                guild_marks: 98,
                xp: 600,
                items: vec![BossLootItem {
                    item_key: "guildmark:elder_dragon_heart".to_owned(),
                    display_name: "Cindermaw's Heartstone".to_owned(),
                    count: 1,
                    rarity: BossLootRarity::Relic,
                }],
                claimed: false,
            },
        };
        let _ = client.apply_s2c(&drop_pkt);
        assert_eq!(client.pending_boss_loot.len(), 1);
        assert!(client.loot_toast.as_ref().is_some_and(|t| t.drop_id == 42));

        let claim_c2s = StoryAndBossClientState::request_claim_boss_loot(42);
        assert_eq!(claim_c2s, StoryC2S::ClaimBossLoot { drop_id: 42 });

        let _ = client.apply_s2c(&StoryS2C::BossLootClaimed {
            drop_id: 42,
            guild_marks: 98,
            xp: 600,
            items_granted: 1,
        });
        assert_eq!(client.pending_boss_loot, Vec::new());
        assert!(
            client
                .loot_toast
                .as_ref()
                .is_some_and(|t| t.title == "BOSS SPOILS CLAIMED")
        );
    }

    #[test]
    fn hollow_crown_story_factions_companions_and_party_state() {
        let mut client = StoryAndBossClientState::new();

        let story_audio = client.apply_s2c(&StoryS2C::HollowCrownSync {
            progress: HollowCrownProgress {
                chapter: HollowCrownChapter::BarrowLordTomb,
                shards_found: 2,
                active_vault_lair_id: Some(5),
                compass_target: Some([500, 62, -300]),
                throne_unlocked: false,
                hollow_king_slain: false,
                world_flags: vec![StoryFlagEntry {
                    key: "hollow_crown.courtier.broodmother".to_owned(),
                    value: "slain".to_owned(),
                }],
            },
            chapter_banner_title: Some("Chapter III — The Barrow Lord".to_owned()),
            chapter_banner_subtitle: Some("Shard II of VII Reclaimed".to_owned()),
            sfx_cue: Some(SFX_STORY_DISCOVER.to_owned()),
        });
        assert_eq!(story_audio.sfx_cue.as_deref(), Some(SFX_STORY_DISCOVER));
        assert_eq!(client.hollow_crown.shards_found, 2);
        assert_eq!(client.hollow_crown.chapter, HollowCrownChapter::BarrowLordTomb);
        assert_eq!(
            client.hollow_crown.world_flags.get("hollow_crown.courtier.broodmother").map(String::as_str),
            Some("slain")
        );
        assert!(client.story_banner.is_some());

        // Faction standings
        let fac_audio = client.apply_s2c(&StoryS2C::FactionStandingsSync {
            standings: vec![FactionStandingSummary {
                faction: FactionKind::Hearthsworn,
                rank: 2,
                reputation: 200,
                chapters_done: 2,
                expelled: false,
                active_perks: FactionKind::Hearthsworn.perk_descriptions(2, false),
            }],
            sfx_cue: Some(SFX_FACTION_HEARTHSWORN_RANK.to_owned()),
        });
        assert_eq!(fac_audio.sfx_cue.as_deref(), Some(SFX_FACTION_HEARTHSWORN_RANK));
        assert_eq!(
            client.faction_standing(FactionKind::Hearthsworn).map(|f| f.rank),
            Some(2)
        );

        // Companion roster & bark
        let comp_audio = client.apply_s2c(&StoryS2C::CompanionRosterSync {
            active: Some(CompanionKind::Ysolde),
            roster: vec![CompanionSummary {
                kind: CompanionKind::Ysolde,
                order: CompanionOrderMode::Following,
                loyalty: 32,
                sworn: false,
                hp: 40.0,
                max_hp: 40.0,
                chapters_done: 1,
                wait_pos: None,
            }],
            bark_line: Some("Keep the Wardfire lit.".to_owned()),
            sfx_cue: Some(SFX_COMPANION_APPROVE.to_owned()),
        });
        assert_eq!(comp_audio.sfx_cue.as_deref(), Some(SFX_COMPANION_APPROVE));
        assert_eq!(
            client.active_companion_summary().map(|c| c.kind),
            Some(CompanionKind::Ysolde)
        );
        assert!(client.companion_bark.is_some());

        // Co-Op Party roster
        let _ = client.apply_s2c(&StoryS2C::PartyRosterSync {
            roster: Some(PartyRosterSummary {
                party_id: 1,
                leader_uuid: "u-host".to_owned(),
                shared_buffs: PARTY_BUFF_FELLOWSHIP_PAY | PARTY_BUFF_FRIENDLY_FIRE_GUARD,
                members: vec![PartyMemberSummary {
                    uuid: "u-host".to_owned(),
                    name: "Warden".to_owned(),
                    leader: true,
                    online: true,
                    hp: 20.0,
                    max_hp: 20.0,
                    downed: false,
                    distance_blocks: 0.0,
                }],
            }),
        });
        assert_eq!(client.party.as_ref().map(|p| p.members.len()), Some(1));

        // Timers expire gracefully on long tick
        client.tick(10.0);
        assert!(client.story_banner.is_none());
        assert!(client.companion_bark.is_none());
    }
}
