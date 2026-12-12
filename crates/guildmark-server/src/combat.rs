//! Authoritative Slice D1 action combat, stamina/focus/poise, enemy stance,
//! dodge i-frames, directional parry, guard-break, Warden's Flask, Wardfire,
//! and Death Purse runtime (`guildmark-server`).
//!
//! All timing and numerical constants match the frozen Guildmark Kotlin oracle
//! (`CombatState.kt`, `Combat.kt`, `Stance.kt`, `WardensFlask.kt`, `Wardfires.kt`, `Purses.kt`).

use std::collections::{HashMap, HashSet};

use guildmark_protocol::{
    CombatS2C, MOVE_FLAG_AIRBORNE, MOVE_FLAG_HEAVY_HOLD, MOVE_FLAG_SPRINTING, MoveId, MoveStatus,
    PurseEventKind, StaggerKind, VITALS_EXHAUSTED, VITALS_GUARD_COUNTER, VITALS_GUARDING,
    VITALS_IN_COMBAT, VITALS_PARRY_FLASH, VITALS_STAGGERED, WeaponClass,
};

// ── Canonical Oracle Constants ───────────────────────────────────────────────────────────────────

pub const MAX_STAMINA: f32 = 100.0;
pub const MAX_FOCUS: f32 = 40.0;
pub const REGEN_DELAY_TICKS: u16 = 12;
pub const REGEN_PER_TICK: f32 = 2.4;
pub const GUARD_REGEN_MULT: f32 = 0.35;
pub const FOCUS_PER_TICK: f32 = 0.05;
pub const FOCUS_ON_MELEE_HIT: f32 = 1.5;
pub const SPRINT_STAMINA_PER_TICK: f32 = 0.3;
pub const COMBAT_MEMORY_TICKS: u16 = 160;
pub const PARRY_WINDOW_TICKS: u16 = 6;
pub const PARRY_STAMINA_BONUS: f32 = 10.0;
pub const GUARD_COUNTER_WINDOW_TICKS: u16 = 20;
pub const PARRY_FLASH_TICKS: u16 = 8;
pub const GUARD_ANGLE_MAX_DEG: f32 = 75.0;
pub const BACKSTAB_MIN_ANGLE_DEG: f32 = 125.0;
pub const HEAVY_ROLL_ARMOR_THRESHOLD: f32 = 16.0;

pub const STANCE_BREAK_TICKS: u16 = 50;
pub const STANCE_PARRY_TICKS: u16 = 40;
pub const STANCE_RECOVER_AFTER_TICKS: u16 = 80;

pub const POISE_DECAY_AFTER_TICKS: u16 = 60;
pub const GUARD_BREAK_DAMAGE_LEAK: f32 = 0.60;

pub const FLASK_BASE_CHARGES: u8 = 3;
pub const FLASK_HEAL_FRACTION: f32 = 0.40;
pub const FLASK_DRINK_TICK: u8 = 15;

pub const WARDFIRE_FOE_THREAT_RADIUS: f64 = 16.0;
pub const WARDFIRE_FOE_RESET_RADIUS: f64 = 48.0;
pub const WARDFIRE_CALM_REMAINING_MAX: u16 = 60; // COMBAT_MEMORY (160) - CALM (100)

pub const PURSE_RECOVERY_RADIUS_SQ: f64 = 1.6 * 1.6;

/// Active move currently executing on a player.
#[derive(Clone, Debug)]
pub struct ActiveMove {
    pub move_id: MoveId,
    pub seq: u32,
    pub elapsed: u8,
    pub yaw_deg: f32,
    pub charging: bool,
    pub charge_ticks: u8,
    pub charge_ratio: f32,
    pub drink_applied: bool,
    pub hit_registry: HashSet<(u8, i32)>,
}

/// Authoritative per-player combat vitals, move state, poise, guard/parry timers, and safe ground.
#[derive(Clone, Debug)]
pub struct PlayerCombatState {
    pub entity_id: i32,
    pub stamina: f32,
    pub max_stamina: f32,
    pub focus: f32,
    pub max_focus: f32,
    pub flask_owned: bool,
    pub flask_charges: u8,
    pub max_flask_charges: u8,
    pub guild_marks: i64,
    pub regen_delay: u16,
    pub combat_memory: u16,
    pub guarding: bool,
    pub guard_ticks: u16,
    pub guard_yaw_deg: f32,
    pub guard_counter_ticks: u16,
    pub parry_flash_ticks: u16,
    pub exhausted_ticks: u16,
    pub poise_damage: f32,
    pub poise_idle_ticks: u16,
    pub active_move: Option<ActiveMove>,
    pub lock_on_target: Option<i32>,
    pub last_ack_seq: u32,
    pub last_safe_pos: Option<(String, i32, i32, i32)>,
    pub dirty_vitals: bool,
    pub tick_counter: u32,
}

impl PlayerCombatState {
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn from_profile(
        entity_id: i32,
        guild_marks: i64,
        focus: f32,
        max_focus: f32,
        stamina: f32,
        max_stamina: f32,
        flask_owned: bool,
        flask_charges: u8,
        max_flask_charges: u8,
    ) -> Self {
        let clamped_max_stamina = if max_stamina > 0.0 {
            max_stamina
        } else {
            MAX_STAMINA
        };
        let clamped_max_focus = if max_focus > 0.0 {
            max_focus
        } else {
            MAX_FOCUS
        };
        let clamped_max_flask = if max_flask_charges > 0 {
            max_flask_charges
        } else {
            FLASK_BASE_CHARGES
        };
        Self {
            entity_id,
            stamina: stamina.clamp(0.0, clamped_max_stamina),
            max_stamina: clamped_max_stamina,
            focus: focus.clamp(0.0, clamped_max_focus),
            max_focus: clamped_max_focus,
            flask_owned,
            flask_charges: flask_charges.min(clamped_max_flask),
            max_flask_charges: clamped_max_flask,
            guild_marks,
            regen_delay: 0,
            combat_memory: 0,
            guarding: false,
            guard_ticks: 0,
            guard_yaw_deg: 0.0,
            guard_counter_ticks: 0,
            parry_flash_ticks: 0,
            exhausted_ticks: 0,
            poise_damage: 0.0,
            poise_idle_ticks: 0,
            active_move: None,
            lock_on_target: None,
            last_ack_seq: 0,
            last_safe_pos: None,
            dirty_vitals: true,
            tick_counter: 0,
        }
    }

    /// Returns true if the player currently has dodge/critical i-frames active.
    #[must_use]
    pub fn has_iframes(&self) -> bool {
        self.active_move
            .as_ref()
            .is_some_and(|m| m.move_id.spec().is_invulnerable_at(m.elapsed))
    }

    /// Returns true if the player is currently locked in a forced stagger or guard-break.
    #[must_use]
    pub fn is_staggered(&self) -> bool {
        self.active_move
            .as_ref()
            .is_some_and(|m| matches!(m.move_id, MoveId::Stagger | MoveId::GuardBreak))
    }

    /// Builds the wire `CombatS2C::Vitals` snapshot for this player.
    #[must_use]
    pub fn vitals_packet(&self) -> CombatS2C {
        let mut flags = 0u8;
        if self.combat_memory > 0 {
            flags |= VITALS_IN_COMBAT;
        }
        if self.guard_counter_ticks > 0 {
            flags |= VITALS_GUARD_COUNTER;
        }
        if self.is_staggered() {
            flags |= VITALS_STAGGERED;
        }
        if self.parry_flash_ticks > 0 {
            flags |= VITALS_PARRY_FLASH;
        }
        if self.exhausted_ticks > 0 {
            flags |= VITALS_EXHAUSTED;
        }
        if self.guarding {
            flags |= VITALS_GUARDING;
        }
        CombatS2C::Vitals {
            stamina: self.stamina,
            max_stamina: self.max_stamina,
            focus: self.focus,
            max_focus: self.max_focus,
            flask_charges: self.flask_charges,
            max_flask_charges: self.max_flask_charges,
            flask_owned: self.flask_owned,
            guild_marks: self.guild_marks,
            flags,
            ack_seq: self.last_ack_seq,
        }
    }

    fn spend_stamina(&mut self, cost: f32) -> bool {
        if cost <= 0.0 {
            return true;
        }
        if self.stamina < cost && self.stamina <= 0.0 {
            self.exhausted_ticks = 14;
            self.dirty_vitals = true;
            return false;
        }
        // Oracle rule (`CombatState.kt`): allow initiating a move if stamina > 0 (clamps to 0),
        // or reject if stamina is depleted; heavy/dodge require at least half or > 0.
        if self.stamina + 0.001 < (cost * 0.5).min(cost) {
            self.exhausted_ticks = 14;
            self.dirty_vitals = true;
            return false;
        }
        self.stamina = (self.stamina - cost).max(0.0);
        self.regen_delay = REGEN_DELAY_TICKS;
        self.dirty_vitals = true;
        true
    }

    fn force_move(&mut self, move_id: MoveId) -> CombatS2C {
        self.last_ack_seq = self.last_ack_seq.wrapping_add(1);
        self.guarding = false;
        self.guard_ticks = 0;
        self.active_move = Some(ActiveMove {
            move_id,
            seq: self.last_ack_seq,
            elapsed: 0,
            yaw_deg: self.guard_yaw_deg,
            charging: false,
            charge_ticks: 0,
            charge_ratio: 0.0,
            drink_applied: false,
            hit_registry: HashSet::new(),
        });
        self.dirty_vitals = true;
        CombatS2C::MoveEvent {
            entity_id: self.entity_id,
            move_id,
            seq: self.last_ack_seq,
            status: MoveStatus::Forced,
            extra: 0,
            critical_target: None,
        }
    }
}

/// Authoritative enemy posture/stance tracker (`Stance.kt`).
#[derive(Clone, Debug)]
pub struct EntityStanceState {
    pub damage: f32,
    pub max_stance: f32,
    pub idle_ticks: u16,
    pub stagger_ticks: u16,
    pub stagger_kind: Option<StaggerKind>,
}

impl EntityStanceState {
    #[must_use]
    pub fn max_for_hp(max_hp: f32) -> f32 {
        (10.0 + max_hp.max(1.0) * 1.2).min(300.0)
    }

    #[must_use]
    pub fn new(max_hp: f32) -> Self {
        Self {
            damage: 0.0,
            max_stance: Self::max_for_hp(max_hp),
            idle_ticks: 0,
            stagger_ticks: 0,
            stagger_kind: None,
        }
    }

    #[must_use]
    pub const fn is_staggered(&self) -> bool {
        self.stagger_ticks > 0
    }
}

/// Outcome of requesting a combat move (`StartMove` or `DrinkFlask`).
#[derive(Clone, Debug)]
pub struct StartMoveResult {
    pub accepted: bool,
    pub move_event: CombatS2C,
    pub vitals: CombatS2C,
    pub sfx_cue: Option<&'static str>,
}

/// Parameters for validating a melee strike (`CombatC2S::Strike` or server attack hook).
#[derive(Clone, Copy, Debug)]
pub struct StrikeContext {
    pub attacker_pos: [f64; 3],
    pub attacker_yaw_deg: f32,
    pub target_entity_id: i32,
    pub target_pos: [f64; 3],
    pub target_yaw_deg: f32,
    pub target_max_hp: f32,
    pub base_weapon_damage: f32,
    pub weapon_class: WeaponClass,
}

/// Authoritative validated melee hit computation.
#[derive(Clone, Debug)]
pub struct ValidatedStrike {
    pub final_damage: f32,
    pub knockback: f32,
    pub stance_damage: f32,
    pub is_critical: bool,
    pub stagger_event: Option<CombatS2C>,
    pub vitals: CombatS2C,
    pub sfx_cues: Vec<&'static str>,
}

/// Input parameters for resolving incoming damage against a player (`LivingEntity::damage_with_context`).
#[derive(Clone, Copy, Debug)]
pub struct IncomingDamageContext {
    pub attacker_entity_id: Option<i32>,
    pub attacker_pos: Option<[f64; 3]>,
    pub defender_pos: [f64; 3],
    pub defender_yaw_deg: f32,
    pub raw_damage: f32,
    pub is_dodgeable: bool,
    pub is_melee: bool,
    pub is_projectile: bool,
    pub armor: f32,
    pub toughness: f32,
}

/// Authoritative resolution of an incoming attack against a player.
#[derive(Clone, Debug)]
pub enum IncomingDamageOutcome {
    /// Cancelled completely by roll/backstep/critical i-frames.
    Dodged,
    /// Cancelled by timed shield parry (`<= 6` ticks); attacker is staggered for 40 ticks.
    Parried {
        attacker_entity_id: Option<i32>,
        stagger_event: Option<CombatS2C>,
        vitals: CombatS2C,
        sfx_cue: &'static str,
    },
    /// Blocked cleanly by guard; opens 20-tick Guard Counter window.
    Blocked {
        vitals: CombatS2C,
        sfx_cue: &'static str,
    },
    /// Guard broken due to insufficient stamina: 40% blocked / 60% damage leaks through.
    GuardBroken {
        leaked_damage: f32,
        move_event: CombatS2C,
        vitals: CombatS2C,
        sfx_cue: &'static str,
    },
    /// Normal hit landing; optionally triggers 14-tick poise stagger.
    Hit {
        damage: f32,
        stagger_move: Option<CombatS2C>,
        vitals: CombatS2C,
        sfx_cue: Option<&'static str>,
    },
}

/// Output emitted for one player during the 20 Hz server combat tick.
#[derive(Clone, Debug, Default)]
pub struct PlayerTickOutput {
    pub vitals: Option<CombatS2C>,
    /// When `Some(frac)`, heal player by `frac * max_hp` (Warden's Flask completed tick 15).
    pub flask_heal_fraction: Option<f32>,
    pub flask_consumed: bool,
    pub sfx_cues: Vec<&'static str>,
}

/// Authoritative in-memory combat & stance coordinator owned by `GuildmarkServer`.
#[derive(Default)]
pub struct CombatEngine {
    players: HashMap<String, PlayerCombatState>,
    stances: HashMap<i32, EntityStanceState>,
}

impl CombatEngine {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_player(&mut self, uuid: &str, state: PlayerCombatState) {
        self.players.insert(uuid.to_owned(), state);
    }

    pub fn remove_player(&mut self, uuid: &str) -> Option<PlayerCombatState> {
        self.players.remove(uuid)
    }

    #[must_use]
    pub fn player(&self, uuid: &str) -> Option<&PlayerCombatState> {
        self.players.get(uuid)
    }

    pub fn player_mut(&mut self, uuid: &str) -> Option<&mut PlayerCombatState> {
        self.players.get_mut(uuid)
    }

    #[must_use]
    pub fn is_entity_staggered(&self, entity_id: i32) -> bool {
        self.stances
            .get(&entity_id)
            .is_some_and(EntityStanceState::is_staggered)
    }

    pub fn clear_entity_stance(&mut self, entity_id: i32) {
        self.stances.remove(&entity_id);
    }

    /// Updates shield guard state; raising guard starts the 6-tick parry timing window.
    pub fn set_guard(&mut self, uuid: &str, guarding: bool, yaw_deg: f32) -> Option<CombatS2C> {
        let p = self.players.get_mut(uuid)?;
        if p.is_staggered() {
            p.guarding = false;
            p.guard_ticks = 0;
            return None;
        }
        if guarding && !p.guarding {
            p.guard_ticks = 0;
        }
        p.guarding = guarding;
        p.guard_yaw_deg = yaw_deg;
        p.dirty_vitals = true;
        Some(p.vitals_packet())
    }

    /// Updates player's lock-on target ID.
    pub fn set_lock_on(&mut self, uuid: &str, target: Option<i32>) {
        if let Some(p) = self.players.get_mut(uuid) {
            p.lock_on_target = target;
        }
    }

    /// Server-authoritative move validation (`Combat.kt::onStart`).
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn start_move(
        &mut self,
        uuid: &str,
        requested: MoveId,
        seq: u32,
        flags: u8,
        yaw_deg: f32,
        armor_points: f32,
        weapon_class: Option<WeaponClass>,
    ) -> Option<StartMoveResult> {
        let p = self.players.get_mut(uuid)?;
        p.last_ack_seq = seq;

        // Upgrade dodge roll to heavy roll when armor exceeds oracle threshold (16).
        let mut chosen = if requested == MoveId::Roll && armor_points > HEAVY_ROLL_ARMOR_THRESHOLD {
            MoveId::RollHeavy
        } else {
            requested
        };

        // Substitute jump / running / guard-counter variants when weapon class matches.
        if let Some(wc) = weapon_class {
            let prof = wc.profile();
            let is_light = prof.lights.contains(&chosen);
            if is_light {
                if p.guard_counter_ticks > 0 {
                    chosen = prof.counter;
                    p.guard_counter_ticks = 0;
                } else if (flags & MOVE_FLAG_AIRBORNE) != 0 {
                    chosen = prof.jump;
                } else if (flags & MOVE_FLAG_SPRINTING) != 0 {
                    chosen = prof.running;
                }
            }
        }

        let spec = chosen.spec();

        // Check active move cancel windows (`chain_from` / `dodge_from`).
        if let Some(ref cur) = p.active_move {
            let cur_spec = cur.move_id.spec();
            let can_cancel = if p.is_staggered() {
                false
            } else if spec.is_dodge {
                cur.elapsed >= cur_spec.dodge_from
            } else {
                cur.elapsed >= cur_spec.chain_from
            };
            if !can_cancel {
                return Some(StartMoveResult {
                    accepted: false,
                    move_event: CombatS2C::MoveEvent {
                        entity_id: p.entity_id,
                        move_id: chosen,
                        seq,
                        status: MoveStatus::Reject,
                        extra: 1,
                        critical_target: None,
                    },
                    vitals: p.vitals_packet(),
                    sfx_cue: None,
                });
            }
        }

        // Validate Warden's Flask drink requirements.
        if chosen == MoveId::Drink && (!p.flask_owned || p.flask_charges == 0) {
            return Some(StartMoveResult {
                accepted: false,
                move_event: CombatS2C::MoveEvent {
                    entity_id: p.entity_id,
                    move_id: chosen,
                    seq,
                    status: MoveStatus::Reject,
                    extra: 2,
                    critical_target: None,
                },
                vitals: p.vitals_packet(),
                sfx_cue: Some("combat.out_of_stamina"),
            });
        }

        // Validate focus & stamina.
        if spec.focus > 0.0 && p.focus < spec.focus {
            p.exhausted_ticks = 12;
            p.dirty_vitals = true;
            return Some(StartMoveResult {
                accepted: false,
                move_event: CombatS2C::MoveEvent {
                    entity_id: p.entity_id,
                    move_id: chosen,
                    seq,
                    status: MoveStatus::Reject,
                    extra: 3,
                    critical_target: None,
                },
                vitals: p.vitals_packet(),
                sfx_cue: Some("combat.out_of_stamina"),
            });
        }

        if !p.spend_stamina(spec.stamina) {
            return Some(StartMoveResult {
                accepted: false,
                move_event: CombatS2C::MoveEvent {
                    entity_id: p.entity_id,
                    move_id: chosen,
                    seq,
                    status: MoveStatus::Reject,
                    extra: 4,
                    critical_target: None,
                },
                vitals: p.vitals_packet(),
                sfx_cue: Some("combat.out_of_stamina"),
            });
        }

        if spec.focus > 0.0 {
            p.focus = (p.focus - spec.focus).max(0.0);
        }

        // Entering any attack or dodge drops guard.
        p.guarding = false;
        p.guard_ticks = 0;

        let charging = spec.charge_max > 0 && (flags & MOVE_FLAG_HEAVY_HOLD) != 0;
        p.active_move = Some(ActiveMove {
            move_id: chosen,
            seq,
            elapsed: 0,
            yaw_deg,
            charging,
            charge_ticks: 0,
            charge_ratio: 0.0,
            drink_applied: false,
            hit_registry: HashSet::new(),
        });
        if chosen != MoveId::Drink {
            p.combat_memory = COMBAT_MEMORY_TICKS;
        }
        p.dirty_vitals = true;

        let status = if charging {
            MoveStatus::Charging
        } else if chosen != requested {
            MoveStatus::Override
        } else {
            MoveStatus::Started
        };

        Some(StartMoveResult {
            accepted: true,
            move_event: CombatS2C::MoveEvent {
                entity_id: p.entity_id,
                move_id: chosen,
                seq,
                status,
                extra: 0,
                critical_target: None,
            },
            vitals: p.vitals_packet(),
            sfx_cue: Some(spec.sfx_swing),
        })
    }

    /// Releases a held charged heavy attack (`CombatC2S::ReleaseCharge`).
    pub fn release_charge(
        &mut self,
        uuid: &str,
        seq: u32,
        charge_ticks: u8,
    ) -> Option<CombatS2C> {
        let p = self.players.get_mut(uuid)?;
        let active = p.active_move.as_mut()?;
        if active.seq != seq {
            return None;
        }
        let spec = active.move_id.spec();
        if spec.charge_max == 0 {
            return None;
        }
        let clamped = charge_ticks.min(spec.charge_max);
        active.charging = false;
        active.charge_ticks = clamped;
        active.charge_ratio = f32::from(clamped) / f32::from(spec.charge_max);
        Some(CombatS2C::MoveEvent {
            entity_id: p.entity_id,
            move_id: active.move_id,
            seq,
            status: MoveStatus::Release,
            extra: clamped,
            critical_target: None,
        })
    }

    /// Validates a melee strike against a target entity and applies authoritative stance wear.
    #[allow(clippy::too_many_lines)]
    pub fn resolve_strike(
        &mut self,
        uuid: &str,
        seq: Option<u32>,
        window: u8,
        ctx: StrikeContext,
    ) -> Option<ValidatedStrike> {
        let target_staggered = self.is_entity_staggered(ctx.target_entity_id);
        let p = self.players.get_mut(uuid)?;

        // Determine active move spec (or fall back to the weapon's opening light swing when
        // triggered directly from a vanilla Minecraft left-click without an explicit C2S StartMove).
        let (spec, charge_ratio, is_crit_override, effective_yaw) =
            if let Some(ref mut active) = p.active_move {
                if let Some(expected_seq) = seq
                    && active.seq != expected_seq
                {
                    return None;
                }
                if !active.hit_registry.insert((window, ctx.target_entity_id)) {
                    return None;
                }
                (
                    active.move_id.spec(),
                    active.charge_ratio,
                    active.move_id.spec().is_critical,
                    active.yaw_deg,
                )
            } else {
                let opening = ctx.weapon_class.profile().lights[0];
                (opening.spec(), 0.0, false, ctx.attacker_yaw_deg)
            };

        // Validate distance & facing arc (with generous latency margin +0.85 blocks).
        let dx = ctx.target_pos[0] - ctx.attacker_pos[0];
        let dy = ctx.target_pos[1] - ctx.attacker_pos[1];
        let dz = ctx.target_pos[2] - ctx.attacker_pos[2];
        let horiz_dist = dx.hypot(dz);
        let dist3 = (dx * dx + dy * dy + dz * dz).sqrt();
        let max_reach = f64::from(spec.reach.max(3.0)) + 0.85;
        if dist3 > max_reach {
            return None;
        }
        if horiz_dist > 0.35 && spec.arc_deg < 359.0 {
            let angle = horizontal_angle_deg(effective_yaw, dx, dz);
            if angle > (spec.arc_deg * 0.5 + 22.0) {
                return None;
            }
        }

        // Check Riposte (target staggered) or Backstab (behind target > 125 deg).
        let behind_angle = horizontal_angle_deg(ctx.target_yaw_deg, -dx, -dz);
        let is_backstab = !target_staggered
            && !spec.is_skill
            && horiz_dist <= 2.6
            && behind_angle >= BACKSTAB_MIN_ANGLE_DEG;
        let is_riposte = target_staggered && horiz_dist <= 3.2;
        let is_critical = is_crit_override || is_riposte || is_backstab;

        let win_scale = if is_riposte || is_backstab {
            1.0
        } else {
            spec.hits.get(usize::from(window)).map_or(1.0, |w| w.scale)
        };
        let crit_mult = if is_critical {
            2.5 * ctx.weapon_class.profile().critical_mult
        } else {
            1.0
        };
        let charge_dmg_bonus = spec.charge_damage * charge_ratio;
        let final_damage =
            (ctx.base_weapon_damage.max(1.0) * (spec.damage * win_scale + charge_dmg_bonus) * crit_mult)
                .max(1.0);
        let stance_damage = if is_critical {
            0.0
        } else {
            spec.stance + spec.charge_stance * charge_ratio
        };

        // Grant +1.5 focus per landed melee hit & refresh combat memory.
        p.focus = (p.focus + FOCUS_ON_MELEE_HIT).min(p.max_focus);
        p.combat_memory = COMBAT_MEMORY_TICKS;
        p.dirty_vitals = true;
        let vitals = p.vitals_packet();

        let mut sfx_cues = Vec::new();
        if is_critical {
            sfx_cues.push("combat.critical");
        } else if spec.is_heavy || spec.is_skill {
            sfx_cues.push("combat.hit_armor");
        } else {
            sfx_cues.push("combat.hit_flesh");
        }

        // Apply stance damage (or clear stagger after riposte).
        let stagger_event = if is_riposte {
            self.stances.remove(&ctx.target_entity_id);
            Some(CombatS2C::StaggerEvent {
                entity_id: ctx.target_entity_id,
                ticks: 0,
                kind: StaggerKind::Cleared,
            })
        } else {
            let ev = self.apply_stance_damage(
                ctx.target_entity_id,
                ctx.target_max_hp,
                stance_damage,
            );
            if ev.is_some() {
                sfx_cues.push("combat.stance_break");
            }
            ev
        };

        Some(ValidatedStrike {
            final_damage,
            knockback: spec.knockback,
            stance_damage,
            is_critical,
            stagger_event,
            vitals,
            sfx_cues,
        })
    }

    /// Accumulates stance damage on an entity (`Stance.kt::damage`).
    /// Returns `Some(CombatS2C::StaggerEvent)` if the blow broke its stance!
    pub fn apply_stance_damage(
        &mut self,
        entity_id: i32,
        max_hp: f32,
        amount: f32,
    ) -> Option<CombatS2C> {
        if amount <= 0.0 {
            return None;
        }
        let state = self
            .stances
            .entry(entity_id)
            .or_insert_with(|| EntityStanceState::new(max_hp));
        if state.stagger_ticks > 0 {
            return None;
        }
        state.damage += amount;
        state.idle_ticks = 0;
        if state.damage >= state.max_stance {
            state.damage = 0.0;
            state.stagger_ticks = STANCE_BREAK_TICKS;
            state.stagger_kind = Some(StaggerKind::Broken);
            return Some(CombatS2C::StaggerEvent {
                entity_id,
                ticks: STANCE_BREAK_TICKS,
                kind: StaggerKind::Broken,
            });
        }
        None
    }

    /// Forces an enemy into parried stagger (`40` ticks, `Stance.kt::parried`).
    pub fn apply_parry_stagger(&mut self, entity_id: i32, max_hp: f32) -> CombatS2C {
        let state = self
            .stances
            .entry(entity_id)
            .or_insert_with(|| EntityStanceState::new(max_hp));
        state.damage = 0.0;
        state.idle_ticks = 0;
        state.stagger_ticks = STANCE_PARRY_TICKS;
        state.stagger_kind = Some(StaggerKind::Parried);
        CombatS2C::StaggerEvent {
            entity_id,
            ticks: STANCE_PARRY_TICKS,
            kind: StaggerKind::Parried,
        }
    }

    /// Resolves incoming damage against a player: dodge i-frames -> parry -> shield guard/break -> poise stagger.
    pub fn resolve_incoming_damage(
        &mut self,
        uuid: &str,
        ctx: IncomingDamageContext,
    ) -> Option<IncomingDamageOutcome> {
        let p = self.players.get_mut(uuid)?;

        // 1. Dodge / Critical i-frames (only dodgeable damage types: melee, projectile, explosion).
        if ctx.is_dodgeable && p.has_iframes() {
            return Some(IncomingDamageOutcome::Dodged);
        }

        // Check facing angle toward attacker for parry / shield block.
        let facing_attacker = ctx.attacker_pos.is_some_and(|apos| {
            let dx = apos[0] - ctx.defender_pos[0];
            let dz = apos[2] - ctx.defender_pos[2];
            horizontal_angle_deg(ctx.defender_yaw_deg, dx, dz) <= GUARD_ANGLE_MAX_DEG
        });

        // 2. Directional Parry (`guarding && guard_ticks <= 6 && melee && < 75 deg`).
        if p.guarding && ctx.is_melee && facing_attacker && p.guard_ticks <= PARRY_WINDOW_TICKS {
            p.stamina = (p.stamina + PARRY_STAMINA_BONUS).min(p.max_stamina);
            p.parry_flash_ticks = PARRY_FLASH_TICKS;
            p.guard_counter_ticks = GUARD_COUNTER_WINDOW_TICKS;
            p.combat_memory = COMBAT_MEMORY_TICKS;
            p.dirty_vitals = true;
            let vitals = p.vitals_packet();
            let stagger_event = ctx
                .attacker_entity_id
                .map(|id| self.apply_parry_stagger(id, 20.0));
            return Some(IncomingDamageOutcome::Parried {
                attacker_entity_id: ctx.attacker_entity_id,
                stagger_event,
                vitals,
                sfx_cue: "combat.parry",
            });
        }

        // 3. Shield Guard Block & Guard Break (`4 + 2*dmg` projectile or `8 + 3.5*dmg` melee).
        if p.guarding && (ctx.is_melee || ctx.is_projectile) && facing_attacker {
            let block_cost = if ctx.is_projectile {
                4.0 + ctx.raw_damage * 2.0
            } else {
                8.0 + ctx.raw_damage * 3.5
            };
            p.combat_memory = COMBAT_MEMORY_TICKS;
            p.regen_delay = REGEN_DELAY_TICKS;
            if p.stamina >= block_cost {
                p.stamina = (p.stamina - block_cost).max(0.0);
                p.guard_counter_ticks = GUARD_COUNTER_WINDOW_TICKS;
                p.dirty_vitals = true;
                return Some(IncomingDamageOutcome::Blocked {
                    vitals: p.vitals_packet(),
                    sfx_cue: "combat.guard",
                });
            }
            // Guard broken!
            p.stamina = 0.0;
            p.exhausted_ticks = 26;
            let leaked_damage = (ctx.raw_damage * GUARD_BREAK_DAMAGE_LEAK).max(1.0);
            let move_event = p.force_move(MoveId::GuardBreak);
            return Some(IncomingDamageOutcome::GuardBroken {
                leaked_damage,
                move_event,
                vitals: p.vitals_packet(),
                sfx_cue: "combat.guard_break",
            });
        }

        // 4. Normal hit -> accumulate poise (`damage * 6.0` vs `base * hyper_armor`).
        p.combat_memory = COMBAT_MEMORY_TICKS;
        p.poise_idle_ticks = 0;
        let base_poise = 25.0 + ctx.armor * 1.5 + ctx.toughness * 2.0;
        let hyper_armor = p
            .active_move
            .as_ref()
            .map_or(1.0, |m| m.move_id.spec().hyper_armor_at(m.elapsed));
        let threshold = base_poise * hyper_armor;
        p.poise_damage += ctx.raw_damage * 6.0;

        let (stagger_move, sfx_cue) = if p.poise_damage >= threshold && !p.is_staggered() {
            p.poise_damage = 0.0;
            (Some(p.force_move(MoveId::Stagger)), Some("combat.stagger"))
        } else {
            p.dirty_vitals = true;
            (None, None)
        };

        Some(IncomingDamageOutcome::Hit {
            damage: ctx.raw_damage,
            stagger_move,
            vitals: p.vitals_packet(),
            sfx_cue,
        })
    }

    /// Advances a single player's 20 Hz combat clock (move progression, Warden's Flask heal at
    /// tick 15, stamina regen/sprint cost, focus regen, poise decay, safe-ground tracking).
    #[allow(clippy::too_many_lines)]
    pub fn tick_player(
        &mut self,
        uuid: &str,
        sprinting: bool,
        safe_ground: Option<(&str, i32, i32, i32)>,
    ) -> Option<PlayerTickOutput> {
        let p = self.players.get_mut(uuid)?;
        p.tick_counter = p.tick_counter.wrapping_add(1);
        let mut out = PlayerTickOutput::default();

        if let Some((dim, x, y, z)) = safe_ground {
            p.last_safe_pos = Some((dim.to_owned(), x, y, z));
        }

        // 1. Advance active move.
        let mut move_finished = false;
        if let Some(ref mut active) = p.active_move {
            if active.charging {
                let cmax = active.move_id.spec().charge_max;
                if active.charge_ticks < cmax {
                    active.charge_ticks = active.charge_ticks.saturating_add(1);
                } else {
                    // Auto-release at full charge.
                    active.charging = false;
                    active.charge_ratio = 1.0;
                }
            } else {
                active.elapsed = active.elapsed.saturating_add(1);
                if active.move_id == MoveId::Drink
                    && !active.drink_applied
                    && active.elapsed >= FLASK_DRINK_TICK
                {
                    active.drink_applied = true;
                    if p.flask_owned && p.flask_charges > 0 {
                        p.flask_charges = p.flask_charges.saturating_sub(1);
                        p.dirty_vitals = true;
                        out.flask_heal_fraction = Some(FLASK_HEAL_FRACTION);
                        out.flask_consumed = true;
                    }
                }
                if active.elapsed >= active.move_id.spec().length {
                    move_finished = true;
                }
            }
        }
        if move_finished {
            p.active_move = None;
            p.dirty_vitals = true;
        }

        // 2. Guard / parry / combat memory / poise timers.
        if p.guarding {
            p.guard_ticks = p.guard_ticks.saturating_add(1);
        }
        if p.combat_memory > 0 {
            p.combat_memory -= 1;
            if p.combat_memory == 0 {
                p.dirty_vitals = true;
            }
        }
        if p.guard_counter_ticks > 0 {
            p.guard_counter_ticks -= 1;
            if p.guard_counter_ticks == 0 {
                p.dirty_vitals = true;
            }
        }
        if p.parry_flash_ticks > 0 {
            p.parry_flash_ticks -= 1;
            if p.parry_flash_ticks == 0 {
                p.dirty_vitals = true;
            }
        }
        if p.exhausted_ticks > 0 {
            p.exhausted_ticks -= 1;
            if p.exhausted_ticks == 0 {
                p.dirty_vitals = true;
            }
        }
        if p.poise_damage > 0.0 {
            p.poise_idle_ticks = p.poise_idle_ticks.saturating_add(1);
            if p.poise_idle_ticks >= POISE_DECAY_AFTER_TICKS {
                p.poise_damage = 0.0;
                p.poise_idle_ticks = 0;
            }
        }

        // 3. Stamina sprint drain (in combat) or regeneration after `REGEN_DELAY_TICKS`.
        let prev_stamina = p.stamina;
        if sprinting && p.combat_memory > 0 && p.active_move.is_none() {
            p.stamina = (p.stamina - SPRINT_STAMINA_PER_TICK).max(0.0);
            p.regen_delay = REGEN_DELAY_TICKS;
        } else if p.regen_delay > 0 {
            p.regen_delay -= 1;
        } else if p.stamina < p.max_stamina && p.active_move.is_none() {
            let rate = if p.guarding {
                REGEN_PER_TICK * GUARD_REGEN_MULT
            } else {
                REGEN_PER_TICK
            };
            p.stamina = (p.stamina + rate).min(p.max_stamina);
        }
        if (p.stamina - prev_stamina).abs() > 0.01 {
            p.dirty_vitals = true;
        }

        // 4. Focus trickle regeneration (`0.05/tick`).
        if p.focus < p.max_focus {
            p.focus = (p.focus + FOCUS_PER_TICK).min(p.max_focus);
            if p.tick_counter % 4 == 0 || (p.max_focus - p.focus) < 0.01 {
                p.dirty_vitals = true;
            }
        }

        if p.dirty_vitals {
            p.dirty_vitals = false;
            out.vitals = Some(p.vitals_packet());
        }
        Some(out)
    }

    /// Advances all tracked enemy stance/stagger timers at 20 Hz, returning `StaggerEvent::Cleared`
    /// notifications for any enemy recovering from stagger.
    pub fn tick_stances(&mut self) -> Vec<CombatS2C> {
        let mut events = Vec::new();
        self.stances.retain(|&entity_id, st| {
            if st.stagger_ticks > 0 {
                st.stagger_ticks -= 1;
                if st.stagger_ticks == 0 {
                    st.stagger_kind = None;
                    events.push(CombatS2C::StaggerEvent {
                        entity_id,
                        ticks: 0,
                        kind: StaggerKind::Cleared,
                    });
                }
                return true;
            }
            if st.damage > 0.0 {
                st.idle_ticks = st.idle_ticks.saturating_add(1);
                if st.idle_ticks >= STANCE_RECOVER_AFTER_TICKS {
                    st.damage = (st.damage - st.max_stance * 0.05).max(0.0);
                }
            }
            st.damage > 0.0 || st.stagger_ticks > 0
        });
        events
    }

    /// Grants the Warden's Flask (`3/3`) on a player's first kindled Wardfire.
    pub fn grant_wardens_flask(&mut self, uuid: &str) -> bool {
        let Some(p) = self.players.get_mut(uuid) else {
            return false;
        };
        if p.flask_owned {
            false
        } else {
            p.flask_owned = true;
            p.max_flask_charges = p.max_flask_charges.max(FLASK_BASE_CHARGES);
            p.flask_charges = p.max_flask_charges;
            p.dirty_vitals = true;
            true
        }
    }

    /// Restores stamina, focus, flask charges, and clears combat memory on Wardfire rest or respawn.
    pub fn restore_at_wardfire(&mut self, uuid: &str) -> Option<CombatS2C> {
        let p = self.players.get_mut(uuid)?;
        p.stamina = p.max_stamina;
        p.focus = p.max_focus;
        if p.flask_owned {
            p.flask_charges = p.max_flask_charges;
        }
        p.combat_memory = 0;
        p.poise_damage = 0.0;
        p.guard_counter_ticks = 0;
        p.active_move = None;
        p.dirty_vitals = false;
        Some(p.vitals_packet())
    }

    /// Returns whether the player is still in active combat threat (`combat_memory > 60`).
    #[must_use]
    pub fn is_player_in_recent_combat(&self, uuid: &str) -> bool {
        self.players
            .get(uuid)
            .is_some_and(|p| p.combat_memory > WARDFIRE_CALM_REMAINING_MAX)
    }

    /// Awards or deducts Guild Marks in memory and marks vitals dirty.
    pub fn add_guild_marks(&mut self, uuid: &str, delta: i64) -> Option<(i64, CombatS2C)> {
        let p = self.players.get_mut(uuid)?;
        p.guild_marks = p.guild_marks.saturating_add(delta).max(0);
        p.dirty_vitals = false;
        Some((p.guild_marks, p.vitals_packet()))
    }
}

/// Computes the horizontal angle (degrees in `0..=180`) between Minecraft yaw (`0 = +Z`, `90 = -X`)
/// and horizontal displacement `(dx, dz)`.
#[must_use]
pub fn horizontal_angle_deg(yaw_deg: f32, dx: f64, dz: f64) -> f32 {
    let len = dx.hypot(dz);
    if len < 1e-6 {
        return 0.0;
    }
    let yaw_rad = f64::from(yaw_deg).to_radians();
    let fx = -yaw_rad.sin();
    let fz = yaw_rad.cos();
    let dot = ((fx * dx + fz * dz) / len).clamp(-1.0, 1.0);
    dot.acos().to_degrees() as f32
}

/// Helper building a `CombatS2C::PurseEvent`.
#[must_use]
pub const fn make_purse_event(
    kind: PurseEventKind,
    amount: i64,
    forfeited_amount: i64,
    pos: Option<[i32; 3]>,
) -> CombatS2C {
    CombatS2C::PurseEvent {
        kind,
        amount,
        forfeited_amount,
        pos,
    }
}
