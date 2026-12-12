//! Client-side Slice D1 action-combat prediction, dodge impulse curve,
//! lock-on state, enemy stagger tracking, Wardfire callouts, and Death Purse HUD state.

use std::collections::HashMap;

use guildmark_protocol::{
    CombatC2S, CombatS2C, MOVE_FLAG_AIRBORNE, MOVE_FLAG_MOVING, MOVE_FLAG_SPRINTING, MoveId,
    MoveStatus, PurseEventKind, StaggerKind, VITALS_EXHAUSTED, VITALS_GUARD_COUNTER,
    VITALS_GUARDING, VITALS_IN_COMBAT, VITALS_PARRY_FLASH, VITALS_STAGGERED, WardfireEventKind,
    WardfireSummary, WeaponClass,
};

/// Active client-side move prediction state.
#[derive(Clone, Debug)]
pub struct ClientActiveMove {
    pub move_id: MoveId,
    pub seq: u32,
    pub elapsed_secs: f32,
    pub yaw_deg: f32,
    pub confirmed: bool,
    pub last_dodge_tick: Option<usize>,
}

/// Active enemy stagger state for Lock-On / Riposte HUD indicators.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaggerOverlay {
    pub kind: StaggerKind,
    pub remaining_secs: f32,
}

/// Timed combat / Wardfire / Death Purse notification banner (distinct from Region Banner).
#[derive(Clone, Debug, PartialEq)]
pub struct CombatToast {
    pub title: String,
    pub subtitle: String,
    pub accent_rgb: u32,
    pub elapsed_secs: f32,
    pub total_secs: f32,
}

impl CombatToast {
    #[must_use]
    pub fn alpha(&self) -> f32 {
        let fade_in = (self.elapsed_secs / 0.35).clamp(0.0, 1.0);
        let fade_out = ((self.total_secs - self.elapsed_secs) / 0.85).clamp(0.0, 1.0);
        fade_in.min(fade_out).clamp(0.0, 1.0)
    }
}

/// Active unrecovered Death Purse marker shown on the RPG HUD.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActivePurseMarker {
    pub amount: i64,
    pub pos: [i32; 3],
}

/// Client-side combat, stance, Wardfire, and Death Purse state owned by [`crate::GuildmarkClientState`].
#[derive(Clone, Debug, Default)]
pub struct CombatClientState {
    pub next_seq: u32,
    pub active_move: Option<ClientActiveMove>,
    pub last_combo_move: Option<MoveId>,
    pub combo_window_secs: f32,
    pub in_combat: bool,
    pub guard_counter_ready: bool,
    pub staggered: bool,
    pub guarding: bool,
    pub parry_flash_secs: f32,
    pub exhausted_flash_secs: f32,
    pub low_hp_pulse_clock: f32,
    pub lock_on_target: Option<i32>,
    pub staggered_entities: HashMap<i32, StaggerOverlay>,
    pub kindled_wardfires: Vec<WardfireSummary>,
    pub active_purse: Option<ActivePurseMarker>,
    pub toast: Option<CombatToast>,
    pub last_fp_clip: Option<String>,
}

impl CombatClientState {
    fn alloc_seq(&mut self) -> u32 {
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        self.next_seq
    }

    /// Requests a Dodge Roll (if moving) or Backstep (if standing still), starting local
    /// prediction and returning the `CombatC2S::StartMove` packet to transmit.
    pub fn request_dodge(&mut self, moving: bool, yaw_deg: f32, stamina: f32) -> Option<CombatC2S> {
        if self.staggered {
            return None;
        }
        let move_id = if moving {
            MoveId::Roll
        } else {
            MoveId::Backstep
        };
        let spec = move_id.spec();
        if stamina < spec.stamina * 0.5 {
            self.exhausted_flash_secs = 0.65;
            return None;
        }
        if let Some(ref cur) = self.active_move {
            let cur_tick = (cur.elapsed_secs * 20.0) as u8;
            if cur_tick < cur.move_id.spec().dodge_from {
                return None;
            }
        }
        let seq = self.alloc_seq();
        let flags = if moving { MOVE_FLAG_MOVING } else { 0 };
        self.guarding = false;
        self.active_move = Some(ClientActiveMove {
            move_id,
            seq,
            elapsed_secs: 0.0,
            yaw_deg,
            confirmed: false,
            last_dodge_tick: None,
        });
        self.last_fp_clip = Some(spec.fp_clip.to_owned());
        Some(CombatC2S::StartMove {
            move_id,
            seq,
            flags,
            yaw_deg,
        })
    }

    /// Requests the next light combo swing (or Guard Counter / Jump / Running attack).
    pub fn request_light_attack(
        &mut self,
        weapon: WeaponClass,
        airborne: bool,
        sprinting: bool,
        yaw_deg: f32,
        stamina: f32,
    ) -> Option<CombatC2S> {
        if self.staggered {
            return None;
        }
        if let Some(ref cur) = self.active_move {
            let cur_tick = (cur.elapsed_secs * 20.0) as u8;
            if cur_tick < cur.move_id.spec().chain_from {
                return None;
            }
        }
        let prof = weapon.profile();
        let move_id = if self.guard_counter_ready {
            prof.counter
        } else if airborne {
            prof.jump
        } else if sprinting {
            prof.running
        } else {
            let prev = if self.combo_window_secs > 0.0 {
                self.last_combo_move
            } else {
                None
            };
            weapon.next_light(prev)
        };
        let spec = move_id.spec();
        if stamina < spec.stamina * 0.5 {
            self.exhausted_flash_secs = 0.65;
            return None;
        }
        let seq = self.alloc_seq();
        let mut flags = 0u8;
        if airborne {
            flags |= MOVE_FLAG_AIRBORNE;
        }
        if sprinting {
            flags |= MOVE_FLAG_SPRINTING;
        }
        self.guarding = false;
        self.last_combo_move = Some(move_id);
        self.combo_window_secs = 1.35;
        self.active_move = Some(ClientActiveMove {
            move_id,
            seq,
            elapsed_secs: 0.0,
            yaw_deg,
            confirmed: false,
            last_dodge_tick: None,
        });
        self.last_fp_clip = Some(spec.fp_clip.to_owned());
        Some(CombatC2S::StartMove {
            move_id,
            seq,
            flags,
            yaw_deg,
        })
    }

    /// Requests a weapon's Heavy attack.
    pub fn request_heavy_attack(
        &mut self,
        weapon: WeaponClass,
        yaw_deg: f32,
        stamina: f32,
    ) -> Option<CombatC2S> {
        self.start_weapon_special(weapon.profile().heavy, yaw_deg, stamina, f32::MAX)
    }

    /// Requests a weapon's Focus-consuming Weapon Skill (`[X]`).
    pub fn request_weapon_skill(
        &mut self,
        weapon: WeaponClass,
        yaw_deg: f32,
        stamina: f32,
        focus: f32,
    ) -> Option<CombatC2S> {
        self.start_weapon_special(weapon.profile().skill, yaw_deg, stamina, focus)
    }

    fn start_weapon_special(
        &mut self,
        move_id: MoveId,
        yaw_deg: f32,
        stamina: f32,
        focus: f32,
    ) -> Option<CombatC2S> {
        if self.staggered {
            return None;
        }
        if let Some(ref cur) = self.active_move {
            let cur_tick = (cur.elapsed_secs * 20.0) as u8;
            if cur_tick < cur.move_id.spec().chain_from {
                return None;
            }
        }
        let spec = move_id.spec();
        if stamina < spec.stamina * 0.5 || focus < spec.focus {
            self.exhausted_flash_secs = 0.65;
            return None;
        }
        let seq = self.alloc_seq();
        self.guarding = false;
        self.active_move = Some(ClientActiveMove {
            move_id,
            seq,
            elapsed_secs: 0.0,
            yaw_deg,
            confirmed: false,
            last_dodge_tick: None,
        });
        self.last_fp_clip = Some(spec.fp_clip.to_owned());
        Some(CombatC2S::StartMove {
            move_id,
            seq,
            flags: 0,
            yaw_deg,
        })
    }

    /// Requests drinking the Warden's Flask (`[R]`).
    pub fn request_drink_flask(&mut self, flask_owned: bool, charges: u8) -> Option<CombatC2S> {
        if self.staggered || self.active_move.is_some() {
            return None;
        }
        if !flask_owned || charges == 0 {
            self.exhausted_flash_secs = 0.5;
            self.show_toast(
                if flask_owned {
                    "Warden's Flask Empty"
                } else {
                    "No Warden's Flask"
                },
                if flask_owned {
                    "Rest at a Wardfire to replenish"
                } else {
                    "Kindle a Wardfire to receive the Flask"
                },
                0x00C8_5A42,
                2.6,
            );
            return None;
        }
        let seq = self.alloc_seq();
        self.guarding = false;
        self.active_move = Some(ClientActiveMove {
            move_id: MoveId::Drink,
            seq,
            elapsed_secs: 0.0,
            yaw_deg: 0.0,
            confirmed: false,
            last_dodge_tick: None,
        });
        self.last_fp_clip = Some("drink".to_owned());
        Some(CombatC2S::DrinkFlask)
    }

    /// Updates shield guard state; returns `Some(CombatC2S::SetGuard)` only when state changes.
    pub fn set_guard(&mut self, guarding: bool, yaw_deg: f32) -> Option<CombatC2S> {
        let desired = guarding && !self.staggered && self.active_move.is_none();
        if desired == self.guarding {
            return None;
        }
        self.guarding = desired;
        Some(CombatC2S::SetGuard {
            guarding: desired,
            yaw_deg,
        })
    }

    /// Toggles lock-on target and returns the C2S sync packet.
    pub fn set_lock_on(&mut self, target_entity_id: Option<i32>) -> CombatC2S {
        self.lock_on_target = target_entity_id;
        CombatC2S::ToggleLockOn { target_entity_id }
    }

    /// Samples horizontal velocity `(vx, vz)` for the current dodge tick (once per 50 ms tick)
    /// so `PunyHorizon` drives crisp roll/backstep motion matching `Move.kt::dodgeSpeeds`.
    pub fn poll_dodge_velocity(&mut self) -> Option<(f32, f32)> {
        let active = self.active_move.as_mut()?;
        let speeds = active.move_id.spec().dodge_speeds();
        if speeds.is_empty() {
            return None;
        }
        let tick_idx = (active.elapsed_secs * 20.0) as usize;
        if tick_idx >= speeds.len() || active.last_dodge_tick == Some(tick_idx) {
            return None;
        }
        active.last_dodge_tick = Some(tick_idx);
        let speed = speeds[tick_idx];
        let yaw_rad = active.yaw_deg.to_radians();
        let vx = -yaw_rad.sin() * speed;
        let vz = yaw_rad.cos() * speed;
        Some((vx, vz))
    }

    /// Advances active move clock, combo reset window, flashes, enemy stagger overlays, and toasts.
    pub fn tick(&mut self, dt_secs: f32) {
        if dt_secs <= 0.0 {
            return;
        }
        self.low_hp_pulse_clock += dt_secs;
        self.parry_flash_secs = (self.parry_flash_secs - dt_secs).max(0.0);
        self.exhausted_flash_secs = (self.exhausted_flash_secs - dt_secs).max(0.0);
        self.combo_window_secs = (self.combo_window_secs - dt_secs).max(0.0);
        if self.combo_window_secs <= 0.0 {
            self.last_combo_move = None;
        }

        if let Some(ref mut active) = self.active_move {
            active.elapsed_secs += dt_secs;
            let total_secs = f32::from(active.move_id.spec().length) * 0.05;
            if active.elapsed_secs >= total_secs {
                self.active_move = None;
            }
        }

        self.staggered_entities.retain(|_, ov| {
            ov.remaining_secs -= dt_secs;
            ov.remaining_secs > 0.0
        });

        if let Some(ref mut toast) = self.toast {
            toast.elapsed_secs += dt_secs;
            if toast.elapsed_secs >= toast.total_secs {
                self.toast = None;
            }
        }
    }

    /// Applies an authoritative `CombatS2C` message and returns an optional sound event key to trigger.
    #[allow(clippy::too_many_lines)]
    pub fn apply_s2c(&mut self, msg: &CombatS2C) -> Option<&'static str> {
        match msg {
            CombatS2C::Vitals { flags, .. } => {
                self.in_combat = (*flags & VITALS_IN_COMBAT) != 0;
                self.guard_counter_ready = (*flags & VITALS_GUARD_COUNTER) != 0;
                self.staggered = (*flags & VITALS_STAGGERED) != 0;
                self.guarding = (*flags & VITALS_GUARDING) != 0;
                if (*flags & VITALS_EXHAUSTED) != 0 {
                    self.exhausted_flash_secs = 0.65;
                }
                if (*flags & VITALS_PARRY_FLASH) != 0 {
                    let was_flashing = self.parry_flash_secs > 0.05;
                    self.parry_flash_secs = 0.45;
                    if !was_flashing {
                        return Some("combat.parry");
                    }
                }
                None
            }
            CombatS2C::MoveEvent {
                move_id,
                seq,
                status,
                ..
            } => match status {
                MoveStatus::Started | MoveStatus::Override | MoveStatus::Charging => {
                    let spec = move_id.spec();
                    if let Some(ref mut cur) = self.active_move
                        && cur.seq == *seq
                    {
                        cur.move_id = *move_id;
                        cur.confirmed = true;
                    } else {
                        self.active_move = Some(ClientActiveMove {
                            move_id: *move_id,
                            seq: *seq,
                            elapsed_secs: 0.0,
                            yaw_deg: 0.0,
                            confirmed: true,
                            last_dodge_tick: None,
                        });
                    }
                    self.last_fp_clip = Some(spec.fp_clip.to_owned());
                    Some(spec.sfx_swing)
                }
                MoveStatus::Forced => {
                    let spec = move_id.spec();
                    self.active_move = Some(ClientActiveMove {
                        move_id: *move_id,
                        seq: *seq,
                        elapsed_secs: 0.0,
                        yaw_deg: 0.0,
                        confirmed: true,
                        last_dodge_tick: None,
                    });
                    if *move_id == MoveId::GuardBreak {
                        self.show_toast(
                            "GUARD BROKEN",
                            "Stamina depleted under assault",
                            0x00D8_4838,
                            2.2,
                        );
                    }
                    Some(spec.sfx_swing)
                }
                MoveStatus::Reject => {
                    if self.active_move.as_ref().is_some_and(|m| m.seq == *seq) {
                        self.active_move = None;
                    }
                    self.exhausted_flash_secs = 0.55;
                    Some("combat.out_of_stamina")
                }
                MoveStatus::Release => None,
            },
            CombatS2C::StaggerEvent {
                entity_id,
                ticks,
                kind,
            } => {
                if *kind == StaggerKind::Cleared || *ticks == 0 {
                    self.staggered_entities.remove(entity_id);
                    None
                } else {
                    self.staggered_entities.insert(
                        *entity_id,
                        StaggerOverlay {
                            kind: *kind,
                            remaining_secs: f32::from(*ticks) * 0.05,
                        },
                    );
                    if *kind == StaggerKind::Broken {
                        self.show_toast("STANCE BROKEN", "Strike now for a Riposte", 0x00E6_B84C, 2.5);
                        Some("combat.stance_break")
                    } else if *kind == StaggerKind::Parried {
                        self.show_toast("PARRIED", "Foe staggered — Riposte open", 0x00F0_D27A, 2.4);
                        Some("combat.parry")
                    } else {
                        None
                    }
                }
            }
            CombatS2C::WardfireEvent {
                kind,
                name,
                message,
                kindled_list,
                ..
            } => {
                self.kindled_wardfires.clone_from(kindled_list);
                match kind {
                    WardfireEventKind::Kindled => {
                        self.show_toast(
                            &format!("WARDFIRE KINDLED — {}", name.to_uppercase()),
                            message,
                            0x0064_B8E8,
                            4.2,
                        );
                        Some("wardfire.kindle")
                    }
                    WardfireEventKind::Rested => {
                        self.show_toast(&name.to_uppercase(), message, 0x00E2_BA6E, 3.4);
                        Some("wardfire.rest")
                    }
                    WardfireEventKind::Travelled => {
                        self.show_toast(&format!("ARRIVED — {}", name.to_uppercase()), message, 0x0082_D2F4, 3.6);
                        Some("wardfire.travel")
                    }
                    WardfireEventKind::Failed => {
                        self.show_toast("WARDFIRE", message, 0x00C8_5A42, 2.8);
                        Some("combat.out_of_stamina")
                    }
                    WardfireEventKind::OpenMenu => None,
                }
            }
            CombatS2C::PurseEvent {
                kind,
                amount,
                forfeited_amount,
                pos,
            } => match kind {
                PurseEventKind::Sync => {
                    self.active_purse = pos.map(|p| ActivePurseMarker { amount: *amount, pos: p });
                    None
                }
                PurseEventKind::Dropped => {
                    self.active_purse = if *amount > 0 {
                        pos.map(|p| ActivePurseMarker { amount: *amount, pos: p })
                    } else {
                        None
                    };
                    let subtitle = if *forfeited_amount > 0 {
                        format!(
                            "Dropped {amount} Marks ({forfeited_amount} older Marks forfeited)"
                        )
                    } else if *amount > 0 {
                        format!("Dropped {amount} Guild Marks — return to recover")
                    } else {
                        "Fell in battle".to_owned()
                    };
                    self.show_toast("FALLEN", &subtitle, 0x00B8_3232, 4.4);
                    Some("ui.death_toll")
                }
                PurseEventKind::Recovered => {
                    self.active_purse = None;
                    self.show_toast(
                        "PURSE RECOVERED",
                        &format!("+{amount} Guild Marks reclaimed"),
                        0x00E8_C258,
                        3.4,
                    );
                    Some("ui.discover")
                }
            },
        }
    }

    pub fn show_toast(&mut self, title: &str, subtitle: &str, accent_rgb: u32, total_secs: f32) {
        self.toast = Some(CombatToast {
            title: title.to_owned(),
            subtitle: subtitle.to_owned(),
            accent_rgb,
            elapsed_secs: 0.0,
            total_secs,
        });
    }

    #[must_use]
    pub fn is_entity_staggered(&self, entity_id: i32) -> bool {
        self.staggered_entities.contains_key(&entity_id)
    }

    /// Active combat move label for compact HUD feedback (e.g. `"SWORD L2"`, `"ROLL"`, `"DRINK"`).
    #[must_use]
    pub fn active_move_label(&self) -> Option<&'static str> {
        self.active_move.as_ref().map(|m| m.move_id.spec().key)
    }
}
