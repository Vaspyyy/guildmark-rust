//! Authoritative Guildmark Fusion server runtime (`guildmark-server`).
//!
//! Hosted directly inside `PunyPumpkin`, providing:
//! - Crash-safe embedded SQLite persistence (`<world>/guildmark/chronicle.sqlite`)
//! - Append-only per-world `registry_id_map` (`guildmark:registry_sync`)
//! - Initial player RPG bootstrap (`guildmark:bootstrap`)
//! - Debounced server-authoritative region transition detection (`guildmark:audio_atmo`)
//! - Solo pause state & clean shutdown Barrier Checkpoints

#![forbid(unsafe_code)]

pub mod catalog;
pub mod combat;
pub mod db;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use guildmark_protocol::{
    AudioAtmoS2C, BootstrapS2C, CombatS2C, HelloPayload, MoveId, PROTOCOL_VERSION, PurseEventKind,
    RegistryKind, RegistrySyncS2C, WardfireAction, WardfireEventKind, WardfireSummary, WeaponClass,
};
use guildmark_world::{
    GuildmarkWorld, RegionKind, block_to_macro, region_cell_id, region_name, region_subtitle,
};

use crate::combat::{
    CombatEngine, IncomingDamageContext, IncomingDamageOutcome, PURSE_RECOVERY_RADIUS_SQ,
    PlayerCombatState, PlayerTickOutput, StartMoveResult, StrikeContext, ValidatedStrike,
    WARDFIRE_FOE_RESET_RADIUS, make_purse_event,
};
use crate::db::{ChronicleDb, DbError, PendingBlockMutation, RegionVisit, WardfireRecord};

/// Minimum time between region transition broadcasts for the same player (anti-jitter).
const REGION_DEBOUNCE: Duration = Duration::from_millis(900);

/// Minimum squared XZ movement distance before re-evaluating region borders.
const REGION_RECHECK_DIST_SQ: f64 = 64.0; // 8 blocks

#[derive(Clone, Copy, Debug)]
struct TrackedPlayerRegion {
    region_id: i64,
    kind: RegionKind,
    last_check_x: f64,
    last_check_z: f64,
    last_emit: Instant,
}

/// Authoritative server side-effects produced by interacting with a Wardfire shrine.
#[derive(Clone, Debug)]
pub struct WardfireInteractionOutcome {
    pub event: CombatS2C,
    pub vitals: Option<CombatS2C>,
    pub sfx_cue: Option<&'static str>,
    pub newly_kindled: bool,
    pub granted_flask: bool,
    pub heal_full: bool,
    pub clear_effects: bool,
    pub bind_respawn: Option<[i32; 3]>,
    pub reset_foes_radius: Option<f64>,
    pub travel_to: Option<[i32; 3]>,
    pub set_time_of_day: Option<i64>,
}

/// Authoritative server side-effects produced when a player dies (`Purses.kt`).
#[derive(Clone, Debug)]
pub struct DeathOutcome {
    pub purse_event: Option<CombatS2C>,
    pub vitals: CombatS2C,
    pub sfx_cue: &'static str,
    pub dropped_at: Option<[i32; 3]>,
}

/// Authoritative server side-effects produced when a player recovers their Death Purse.
#[derive(Clone, Debug)]
pub struct PurseRecoveryOutcome {
    pub purse_event: CombatS2C,
    pub vitals: CombatS2C,
    pub sfx_cue: &'static str,
    pub recovered_amount: i64,
}

/// Thread-safe authoritative Guildmark server state attached to a `PunyPumpkin` Overworld.
pub struct GuildmarkServer {
    chronicle_id: String,
    seed: i64,
    worldgen_version: u32,
    world_era: u8,
    built_wonders_mask: u64,
    db: Mutex<ChronicleDb>,
    registry_sync_cache: Mutex<RegistrySyncS2C>,
    player_regions: Mutex<HashMap<String, TrackedPlayerRegion>>,
    combat: Mutex<CombatEngine>,
    solo_paused: AtomicBool,
    recovered_mutations: usize,
}

impl GuildmarkServer {
    /// Opens `<world_dir>/guildmark/chronicle.sqlite`, runs startup crash recovery over any
    /// `IN_PROGRESS` rows in `pending_block_mutations`, and initializes the persistent registry.
    pub fn open(
        world_dir: impl AsRef<Path>,
        seed: i64,
        worldgen_version: u32,
        world_era: u8,
        built_wonders_mask: u64,
    ) -> Result<Self, DbError> {
        let chronicle_id = world_dir
            .as_ref()
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("chronicle")
            .to_owned();
        let mut db = ChronicleDb::open(
            world_dir,
            &chronicle_id,
            seed,
            worldgen_version,
            world_era,
            built_wonders_mask,
        )?;
        let recovered_mutations = db.recover_pending_mutations(|_m| Ok(()))?;
        let registry_sync = db.export_registry_sync()?;
        let stored_id = db
            .get_meta("chronicle_id")?
            .unwrap_or_else(|| chronicle_id.clone());

        Ok(Self {
            chronicle_id: stored_id,
            seed,
            worldgen_version,
            world_era,
            built_wonders_mask,
            db: Mutex::new(db),
            registry_sync_cache: Mutex::new(registry_sync),
            player_regions: Mutex::new(HashMap::new()),
            combat: Mutex::new(CombatEngine::new()),
            solo_paused: AtomicBool::new(false),
            recovered_mutations,
        })
    }

    /// Number of crashed `IN_PROGRESS` block mutations replayed cleanly on startup.
    #[inline]
    #[must_use]
    pub const fn recovered_mutations(&self) -> usize {
        self.recovered_mutations
    }

    #[inline]
    #[must_use]
    pub fn is_solo_paused(&self) -> bool {
        self.solo_paused.load(Ordering::Relaxed)
    }

    pub fn set_solo_paused(&self, paused: bool) {
        self.solo_paused.store(paused, Ordering::Relaxed);
    }

    /// Builds the server -> client `guildmark:hello` payload.
    #[must_use]
    pub fn build_hello(&self, crate_rev: &str, assets_fingerprint: u64) -> HelloPayload {
        HelloPayload {
            protocol_version: PROTOCOL_VERSION,
            crate_rev: crate_rev.to_owned(),
            world_seed: self.seed,
            worldgen_version: self.worldgen_version,
            assets_fingerprint,
            compatible: true,
            reject_reason: String::new(),
        }
    }

    /// Returns a cloned snapshot of `guildmark:registry_sync` (`registry_hash` + all persistent IDs).
    #[must_use]
    pub fn registry_sync_payload(&self) -> RegistrySyncS2C {
        self.registry_sync_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Appends a new custom key to `chronicle.sqlite::registry_id_map` and refreshes the sync cache.
    pub fn register_custom_key(&self, kind: RegistryKind, key: &str) -> Result<u32, DbError> {
        let mut db = self
            .db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let id = db.register_or_get_id(kind, key)?;
        let synced = db.export_registry_sync()?;
        *self
            .registry_sync_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = synced;
        Ok(id)
    }

    /// Samples the authoritative region `(region_id, kind, name)` at world block `(x, y, z)`.
    /// Returns `None` over a river/beach seam so movement callers hold the previous region without flicker.
    #[must_use]
    pub fn sample_region_at(
        &self,
        world: &GuildmarkWorld,
        x: i32,
        y: i32,
        z: i32,
    ) -> Option<(i64, RegionKind, String)> {
        let col = world.sample_column(x, z);
        let kind = guildmark_world::resolve_underground_region(
            self.seed,
            x,
            y,
            z,
            col.rtf.surface_y,
        )
        .or(col.region.kind)?;
        let (cx, cz) = (block_to_macro(x), block_to_macro(z));
        let region_id = region_cell_id(cx, cz, kind);
        let name = region_name(self.seed, cx, cz, i32::from(kind as u8), kind);
        Some((region_id, kind, name))
    }

    /// Registers a joining player, persists their profile and initial region visit, and returns
    /// the `(BootstrapS2C, AudioAtmoS2C::RegionEntered)` pair to transmit right after `registry_sync`.
    pub fn on_player_join(
        &self,
        uuid: &str,
        username: &str,
        pos: [f64; 3],
        world: &GuildmarkWorld,
    ) -> Result<(BootstrapS2C, AudioAtmoS2C), DbError> {
        let bx = pos[0].floor() as i32;
        let by = pos[1].floor() as i32;
        let bz = pos[2].floor() as i32;
        let (cx, cz) = (block_to_macro(bx), block_to_macro(bz));
        let (region_id, kind, name) = self.sample_region_at(world, bx, by, bz).unwrap_or_else(|| {
            let fallback = RegionKind::Heartland;
            (
                region_cell_id(cx, cz, fallback),
                fallback,
                region_name(self.seed, cx, cz, i32::from(fallback as u8), fallback),
            )
        });

        let (profile, first_discovery, new_mask) = {
            let mut db = self
                .db
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let profile = db.load_or_create_player(uuid, username)?;
            let (first, mask) = db.record_region_visit(RegionVisit {
                player_uuid: uuid,
                region_id,
                kind_id: kind.id(),
                kind_bit: u32::from(kind as u8),
                name: &name,
                cell_x: cx,
                cell_z: cz,
            })?;
            (profile, first, mask)
        };

        self.player_regions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                uuid.to_owned(),
                TrackedPlayerRegion {
                    region_id,
                    kind,
                    last_check_x: pos[0],
                    last_check_z: pos[2],
                    last_emit: Instant::now(),
                },
            );

        let bootstrap = BootstrapS2C {
            chronicle_id: self.chronicle_id.clone(),
            world_era: self.world_era,
            built_wonders_mask: self.built_wonders_mask,
            current_region_id: region_id,
            current_region_kind: kind,
            current_region_name: name.clone(),
            player_rank: profile.rank,
            xp: profile.xp,
            guild_marks: profile.guild_marks,
            hp: profile.hp,
            max_hp: profile.max_hp,
            focus: profile.focus,
            max_focus: profile.max_focus,
            stamina: profile.stamina,
            max_stamina: profile.max_stamina,
            flask_charges: profile.flask_charges,
            max_flask_charges: profile.max_flask_charges,
            discovered_regions_mask: new_mask,
        };

        let atmo = AudioAtmoS2C::RegionEntered {
            region_id,
            kind,
            name,
            subtitle: region_subtitle(kind).to_owned(),
            fog_color: kind.fog_color(),
            fog_tint: kind.fog_tint(),
            fog_end: kind.fog_end(),
            music_key: kind.music_key().map(ToOwned::to_owned),
            first_discovery,
        };

        Ok((bootstrap, atmo))
    }

    /// Evaluates whether a moving player has crossed into a new Guildmark region.
    /// Debounced by distance (`8` blocks) and time (`900 ms`) so border jitter never spams.
    pub fn on_player_move(
        &self,
        uuid: &str,
        pos: [f64; 3],
        world: &GuildmarkWorld,
    ) -> Option<AudioAtmoS2C> {
        let now = Instant::now();
        {
            let mut guard = self
                .player_regions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(tracked) = guard.get_mut(uuid) {
                let dx = pos[0] - tracked.last_check_x;
                let dz = pos[2] - tracked.last_check_z;
                if dx * dx + dz * dz < REGION_RECHECK_DIST_SQ {
                    return None;
                }
                if now.duration_since(tracked.last_emit) < REGION_DEBOUNCE {
                    return None;
                }
                tracked.last_check_x = pos[0];
                tracked.last_check_z = pos[2];
            }
        }

        let bx = pos[0].floor() as i32;
        let by = pos[1].floor() as i32;
        let bz = pos[2].floor() as i32;
        let (region_id, kind, name) = self.sample_region_at(world, bx, by, bz)?;

        let changed = {
            let mut guard = self
                .player_regions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match guard.get_mut(uuid) {
                Some(tracked) if tracked.region_id == region_id && tracked.kind == kind => false,
                Some(tracked) => {
                    tracked.region_id = region_id;
                    tracked.kind = kind;
                    tracked.last_emit = now;
                    true
                }
                None => {
                    guard.insert(
                        uuid.to_owned(),
                        TrackedPlayerRegion {
                            region_id,
                            kind,
                            last_check_x: pos[0],
                            last_check_z: pos[2],
                            last_emit: now,
                        },
                    );
                    true
                }
            }
        };

        if !changed {
            return None;
        }

        let (cx, cz) = (block_to_macro(bx), block_to_macro(bz));
        let first_discovery = {
            let mut db = self
                .db
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            db.record_region_visit(RegionVisit {
                player_uuid: uuid,
                region_id,
                kind_id: kind.id(),
                kind_bit: u32::from(kind as u8),
                name: &name,
                cell_x: cx,
                cell_z: cz,
            })
            .is_ok_and(|(first, _)| first)
        };

        Some(AudioAtmoS2C::RegionEntered {
            region_id,
            kind,
            name,
            subtitle: region_subtitle(kind).to_owned(),
            fog_color: kind.fog_color(),
            fog_tint: kind.fog_tint(),
            fog_end: kind.fog_end(),
            music_key: kind.music_key().map(ToOwned::to_owned),
            first_discovery,
        })
    }

    /// Removes transient movement tracking state when a player disconnects and persists combat vitals.
    pub fn on_player_leave(&self, uuid: &str) {
        self.player_regions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(uuid);
        let removed = self
            .combat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove_player(uuid);
        if let Some(p) = removed {
            let db = self
                .db
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = db.save_player_combat_profile(
                uuid,
                p.guild_marks,
                p.flask_owned,
                p.flask_charges,
                p.max_flask_charges,
                p.focus,
                p.stamina,
            );
        }
    }

    // ── Slice D1: Combat, Stance, Wardfire, Warden's Flask & Death Purse API ─────────────────────

    /// Initializes in-memory combat state for a joined player from `chronicle.sqlite`, returning
    /// the initial `(CombatS2C::Vitals, Option<CombatS2C::PurseEvent>)` sync packets.
    pub fn init_player_combat(
        &self,
        uuid: &str,
        username: &str,
        entity_id: i32,
    ) -> Result<(CombatS2C, Option<CombatS2C>), DbError> {
        let (profile, purse) = {
            let db = self
                .db
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let profile = db.load_or_create_player(uuid, username)?;
            let purse = db.load_player_purse(uuid)?;
            (profile, purse)
        };
        let state = PlayerCombatState::from_profile(
            entity_id,
            profile.guild_marks,
            profile.focus,
            profile.max_focus,
            profile.stamina,
            profile.max_stamina,
            profile.flask_owned,
            profile.flask_charges,
            profile.max_flask_charges,
        );
        let vitals = state.vitals_packet();
        self.combat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .register_player(uuid, state);
        let purse_packet = purse.map(|r| {
            make_purse_event(PurseEventKind::Sync, r.amount, 0, Some([r.x, r.y, r.z]))
        });
        Ok((vitals, purse_packet))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn combat_start_move(
        &self,
        uuid: &str,
        move_id: MoveId,
        seq: u32,
        flags: u8,
        yaw_deg: f32,
        armor_points: f32,
        weapon_class: Option<WeaponClass>,
    ) -> Option<StartMoveResult> {
        self.combat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .start_move(uuid, move_id, seq, flags, yaw_deg, armor_points, weapon_class)
    }

    pub fn combat_release_charge(
        &self,
        uuid: &str,
        seq: u32,
        charge_ticks: u8,
    ) -> Option<CombatS2C> {
        self.combat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .release_charge(uuid, seq, charge_ticks)
    }

    pub fn combat_resolve_strike(
        &self,
        uuid: &str,
        seq: Option<u32>,
        window: u8,
        ctx: StrikeContext,
    ) -> Option<ValidatedStrike> {
        self.combat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .resolve_strike(uuid, seq, window, ctx)
    }

    pub fn combat_set_guard(&self, uuid: &str, guarding: bool, yaw_deg: f32) -> Option<CombatS2C> {
        self.combat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_guard(uuid, guarding, yaw_deg)
    }

    pub fn combat_set_lock_on(&self, uuid: &str, target_entity_id: Option<i32>) {
        self.combat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_lock_on(uuid, target_entity_id);
    }

    pub fn combat_incoming_damage(
        &self,
        uuid: &str,
        ctx: IncomingDamageContext,
    ) -> Option<IncomingDamageOutcome> {
        self.combat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .resolve_incoming_damage(uuid, ctx)
    }

    pub fn combat_tick_player(
        &self,
        uuid: &str,
        sprinting: bool,
        safe_ground: Option<(&str, i32, i32, i32)>,
    ) -> Option<PlayerTickOutput> {
        let out = self
            .combat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .tick_player(uuid, sprinting, safe_ground)?;
        if out.flask_consumed {
            self.persist_player_combat(uuid);
        }
        Some(out)
    }

    pub fn combat_tick_stances(&self) -> Vec<CombatS2C> {
        self.combat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .tick_stances()
    }

    #[must_use]
    pub fn is_entity_staggered(&self, entity_id: i32) -> bool {
        self.combat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_entity_staggered(entity_id)
    }

    pub fn clear_entity_stance(&self, entity_id: i32) {
        self.combat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear_entity_stance(entity_id);
    }

    pub fn award_guild_marks(&self, uuid: &str, delta: i64) -> Option<(i64, CombatS2C)> {
        let res = self
            .combat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .add_guild_marks(uuid, delta)?;
        self.persist_player_combat(uuid);
        Some(res)
    }

    /// Checks whether a Wardfire at `(dimension, x, y, z)` has been kindled world-wide.
    pub fn is_wardfire_kindled(
        &self,
        dimension: &str,
        x: i32,
        y: i32,
        z: i32,
    ) -> Result<bool, DbError> {
        Ok(self
            .db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_wardfire(dimension, x, y, z)?
            .is_some())
    }

    /// Lists all kindled Wardfires in a dimension.
    pub fn list_kindled_wardfires(&self, dimension: &str) -> Result<Vec<WardfireRecord>, DbError> {
        self.db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .list_wardfires(dimension)
    }

    /// Authoritative Wardfire interaction (`Wardfires.kt` + `WardensFlask.kt`):
    /// - Kindling lights the Wardfire world-wide in SQLite and grants the Warden's Flask (`3/3`) on first kindle.
    /// - Resting refills HP/stamina/focus/flask, clears effects, resets nearby non-boss foes (48 blocks),
    ///   and binds personal respawn, unless threatened by nearby foes or recent combat.
    /// - Solo-only `WaitDawn` / `WaitDusk` advances world time; Travel teleports to any kindled Wardfire.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn interact_wardfire(
        &self,
        uuid: &str,
        dimension: &str,
        x: i32,
        y: i32,
        z: i32,
        action: WardfireAction,
        default_name: &str,
        foe_within_threat_range: bool,
        is_solo: bool,
    ) -> Result<WardfireInteractionOutcome, DbError> {
        let recent_combat = self
            .combat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_player_in_recent_combat(uuid);
        let threatened = foe_within_threat_range || recent_combat;

        let existing = self
            .db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_wardfire(dimension, x, y, z)?;

        let effective_action = if existing.is_none() && action == WardfireAction::Rest {
            WardfireAction::Kindle
        } else {
            action
        };

        let kindled_summaries = |db: &ChronicleDb| -> Result<Vec<WardfireSummary>, DbError> {
            Ok(db
                .list_wardfires(dimension)?
                .into_iter()
                .map(|w| WardfireSummary {
                    x: w.x,
                    y: w.y,
                    z: w.z,
                    name: w.name,
                })
                .collect())
        };

        match effective_action {
            WardfireAction::Kindle => {
                let (newly_kindled, name, list) = {
                    let db = self
                        .db
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let newly = db.kindle_wardfire(dimension, x, y, z, default_name, uuid)?;
                    let name = db
                        .get_wardfire(dimension, x, y, z)?
                        .map_or_else(|| default_name.to_owned(), |r| r.name);
                    let list = kindled_summaries(&db)?;
                    (newly, name, list)
                };

                let (granted_flask, vitals) = {
                    let mut combat = self
                        .combat
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let granted = combat.grant_wardens_flask(uuid);
                    let vitals = combat.restore_at_wardfire(uuid);
                    (granted, vitals)
                };
                self.persist_player_combat(uuid);

                let message = if granted_flask {
                    format!("{name} Kindled — Warden's Flask Granted (3/3)")
                } else if newly_kindled {
                    format!("{name} Kindled")
                } else {
                    format!("Rested at {name}")
                };

                Ok(WardfireInteractionOutcome {
                    event: CombatS2C::WardfireEvent {
                        kind: if newly_kindled || granted_flask {
                            WardfireEventKind::Kindled
                        } else {
                            WardfireEventKind::Rested
                        },
                        x,
                        y,
                        z,
                        name,
                        can_wait: is_solo,
                        message,
                        kindled_list: list,
                    },
                    vitals,
                    sfx_cue: Some(if newly_kindled {
                        "wardfire.kindle"
                    } else {
                        "wardfire.rest"
                    }),
                    newly_kindled,
                    granted_flask,
                    heal_full: true,
                    clear_effects: true,
                    bind_respawn: Some([x, y, z]),
                    reset_foes_radius: if newly_kindled {
                        None
                    } else {
                        Some(WARDFIRE_FOE_RESET_RADIUS)
                    },
                    travel_to: None,
                    set_time_of_day: None,
                })
            }
            WardfireAction::Rest => {
                let name = existing
                    .as_ref()
                    .map_or_else(|| default_name.to_owned(), |r| r.name.clone());
                let list = {
                    let db = self
                        .db
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    kindled_summaries(&db)?
                };
                if threatened {
                    return Ok(WardfireInteractionOutcome {
                        event: CombatS2C::WardfireEvent {
                            kind: WardfireEventKind::Failed,
                            x,
                            y,
                            z,
                            name,
                            can_wait: is_solo,
                            message: "Cannot rest while foes are nearby or combat lingers".into(),
                            kindled_list: list,
                        },
                        vitals: None,
                        sfx_cue: Some("combat.out_of_stamina"),
                        newly_kindled: false,
                        granted_flask: false,
                        heal_full: false,
                        clear_effects: false,
                        bind_respawn: None,
                        reset_foes_radius: None,
                        travel_to: None,
                        set_time_of_day: None,
                    });
                }

                // Grant flask if a Co-Op guest rests at a Wardfire already kindled by the host!
                let (granted_flask, vitals) = {
                    let mut combat = self
                        .combat
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let granted = combat.grant_wardens_flask(uuid);
                    let vitals = combat.restore_at_wardfire(uuid);
                    (granted, vitals)
                };
                self.persist_player_combat(uuid);

                let message = if granted_flask {
                    format!("Rested at {name} — Warden's Flask Granted (3/3)")
                } else {
                    format!("Rested at {name} — Flask & Vitals Restored")
                };
                Ok(WardfireInteractionOutcome {
                    event: CombatS2C::WardfireEvent {
                        kind: WardfireEventKind::Rested,
                        x,
                        y,
                        z,
                        name,
                        can_wait: is_solo,
                        message,
                        kindled_list: list,
                    },
                    vitals,
                    sfx_cue: Some("wardfire.rest"),
                    newly_kindled: false,
                    granted_flask,
                    heal_full: true,
                    clear_effects: true,
                    bind_respawn: Some([x, y, z]),
                    reset_foes_radius: Some(WARDFIRE_FOE_RESET_RADIUS),
                    travel_to: None,
                    set_time_of_day: None,
                })
            }
            WardfireAction::WaitDawn | WardfireAction::WaitDusk => {
                let name = existing
                    .as_ref()
                    .map_or_else(|| default_name.to_owned(), |r| r.name.clone());
                let list = {
                    let db = self
                        .db
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    kindled_summaries(&db)?
                };
                if !is_solo || threatened {
                    return Ok(WardfireInteractionOutcome {
                        event: CombatS2C::WardfireEvent {
                            kind: WardfireEventKind::Failed,
                            x,
                            y,
                            z,
                            name,
                            can_wait: is_solo,
                            message: if is_solo {
                                "Cannot wait while threatened".into()
                            } else {
                                "Waiting at a Wardfire is only available in Solo".into()
                            },
                            kindled_list: list,
                        },
                        vitals: None,
                        sfx_cue: None,
                        newly_kindled: false,
                        granted_flask: false,
                        heal_full: false,
                        clear_effects: false,
                        bind_respawn: None,
                        reset_foes_radius: None,
                        travel_to: None,
                        set_time_of_day: None,
                    });
                }
                let target_time = if effective_action == WardfireAction::WaitDawn {
                    0
                } else {
                    13_000
                };
                Ok(WardfireInteractionOutcome {
                    event: CombatS2C::WardfireEvent {
                        kind: WardfireEventKind::Rested,
                        x,
                        y,
                        z,
                        name,
                        can_wait: true,
                        message: if target_time == 0 {
                            "Waited until Dawn".into()
                        } else {
                            "Waited until Dusk".into()
                        },
                        kindled_list: list,
                    },
                    vitals: None,
                    sfx_cue: Some("wardfire.rest"),
                    newly_kindled: false,
                    granted_flask: false,
                    heal_full: false,
                    clear_effects: false,
                    bind_respawn: None,
                    reset_foes_radius: None,
                    travel_to: None,
                    set_time_of_day: Some(target_time),
                })
            }
            WardfireAction::Travel => {
                let list = {
                    let db = self
                        .db
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    kindled_summaries(&db)?
                };
                let Some(dest) = existing else {
                    return Ok(WardfireInteractionOutcome {
                        event: CombatS2C::WardfireEvent {
                            kind: WardfireEventKind::Failed,
                            x,
                            y,
                            z,
                            name: default_name.to_owned(),
                            can_wait: is_solo,
                            message: "Destination Wardfire has not been kindled".into(),
                            kindled_list: list,
                        },
                        vitals: None,
                        sfx_cue: None,
                        newly_kindled: false,
                        granted_flask: false,
                        heal_full: false,
                        clear_effects: false,
                        bind_respawn: None,
                        reset_foes_radius: None,
                        travel_to: None,
                        set_time_of_day: None,
                    });
                };
                if threatened {
                    return Ok(WardfireInteractionOutcome {
                        event: CombatS2C::WardfireEvent {
                            kind: WardfireEventKind::Failed,
                            x,
                            y,
                            z,
                            name: dest.name,
                            can_wait: is_solo,
                            message: "Cannot travel while foes are nearby".into(),
                            kindled_list: list,
                        },
                        vitals: None,
                        sfx_cue: Some("combat.out_of_stamina"),
                        newly_kindled: false,
                        granted_flask: false,
                        heal_full: false,
                        clear_effects: false,
                        bind_respawn: None,
                        reset_foes_radius: None,
                        travel_to: None,
                        set_time_of_day: None,
                    });
                }
                Ok(WardfireInteractionOutcome {
                    event: CombatS2C::WardfireEvent {
                        kind: WardfireEventKind::Travelled,
                        x: dest.x,
                        y: dest.y,
                        z: dest.z,
                        name: dest.name.clone(),
                        can_wait: is_solo,
                        message: format!("Travelled to {}", dest.name),
                        kindled_list: list,
                    },
                    vitals: None,
                    sfx_cue: Some("wardfire.travel"),
                    newly_kindled: false,
                    granted_flask: false,
                    heal_full: false,
                    clear_effects: false,
                    bind_respawn: None,
                    reset_foes_radius: None,
                    travel_to: Some([dest.x, dest.y + 1, dest.z]),
                    set_time_of_day: None,
                })
            }
        }
    }

    /// Handles player death (`Purses.kt`): drops carried Guild Marks at death spot (or last safe
    /// dry ground if hazard death), forfeiting any previously unrecovered purse, and persists to SQLite.
    pub fn on_player_death(
        &self,
        uuid: &str,
        dimension: &str,
        death_pos: [i32; 3],
        hazard_void_or_lava: bool,
    ) -> Result<Option<DeathOutcome>, DbError> {
        let (carried, safe_pos) = {
            let mut combat = self
                .combat
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(p) = combat.player_mut(uuid) else {
                return Ok(None);
            };
            let carried = p.guild_marks;
            p.guild_marks = 0;
            p.active_move = None;
            p.guarding = false;
            p.combat_memory = 0;
            p.poise_damage = 0.0;
            (carried, p.last_safe_pos.clone())
        };

        let (purse_event, dropped_at) = if carried > 0 {
            let (drop_dim, dx, dy, dz) = if hazard_void_or_lava {
                if let Some((sdim, sx, sy, sz)) = safe_pos {
                    (sdim, sx, sy, sz)
                } else {
                    (dimension.to_owned(), death_pos[0], death_pos[1], death_pos[2])
                }
            } else {
                (dimension.to_owned(), death_pos[0], death_pos[1], death_pos[2])
            };
            let (record, forfeited) = self
                .db
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .save_player_purse(uuid, &drop_dim, dx, dy, dz, carried)?;
            (
                Some(make_purse_event(
                    PurseEventKind::Dropped,
                    record.amount,
                    forfeited,
                    Some([record.x, record.y, record.z]),
                )),
                Some([record.x, record.y, record.z]),
            )
        } else {
            // Even dying with 0 marks forfeits any previously unrecovered purse (`Purses.kt` Souls-like rule).
            let prev = self
                .db
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .load_player_purse(uuid)?;
            if let Some(old) = prev {
                let _ = self
                    .db
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .delete_player_purse(uuid)?;
                (
                    Some(make_purse_event(PurseEventKind::Dropped, 0, old.amount, None)),
                    None,
                )
            } else {
                (None, None)
            }
        };

        self.persist_player_combat(uuid);
        let vitals = self
            .combat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .player(uuid)
            .map(PlayerCombatState::vitals_packet);
        let Some(vitals) = vitals else {
            return Ok(None);
        };

        Ok(Some(DeathOutcome {
            purse_event,
            vitals,
            sfx_cue: "ui.death_toll",
            dropped_at,
        }))
    }

    /// Restores stamina, focus, and Warden's Flask charges on respawn.
    pub fn on_player_respawn(&self, uuid: &str) -> Option<CombatS2C> {
        let vitals = self
            .combat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .restore_at_wardfire(uuid)?;
        self.persist_player_combat(uuid);
        Some(vitals)
    }

    /// Checks whether the player walked within `1.6` blocks of their dropped Death Purse.
    pub fn check_purse_recovery(
        &self,
        uuid: &str,
        dimension: &str,
        player_pos: [f64; 3],
    ) -> Result<Option<PurseRecoveryOutcome>, DbError> {
        let purse = self
            .db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .load_player_purse(uuid)?;
        let Some(record) = purse else {
            return Ok(None);
        };
        if record.dimension != dimension {
            return Ok(None);
        }
        let dx = player_pos[0] - (f64::from(record.x) + 0.5);
        let dy = player_pos[1] - f64::from(record.y);
        let dz = player_pos[2] - (f64::from(record.z) + 0.5);
        if dx * dx + dy * dy + dz * dz > PURSE_RECOVERY_RADIUS_SQ {
            return Ok(None);
        }

        let _ = self
            .db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .delete_player_purse(uuid)?;
        let vitals = {
            let mut combat = self
                .combat
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some((_, v)) = combat.add_guild_marks(uuid, record.amount) else {
                return Ok(None);
            };
            v
        };
        self.persist_player_combat(uuid);

        Ok(Some(PurseRecoveryOutcome {
            purse_event: make_purse_event(PurseEventKind::Recovered, record.amount, 0, None),
            vitals,
            sfx_cue: "ui.discover",
            recovered_amount: record.amount,
        }))
    }

    fn persist_player_combat(&self, uuid: &str) {
        let snapshot = self
            .combat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .player(uuid)
            .map(|p| {
                (
                    p.guild_marks,
                    p.flask_owned,
                    p.flask_charges,
                    p.max_flask_charges,
                    p.focus,
                    p.stamina,
                )
            });
        if let Some((marks, owned, charges, max_charges, focus, stamina)) = snapshot {
            let db = self
                .db
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = db.save_player_combat_profile(
                uuid,
                marks,
                owned,
                charges,
                max_charges,
                focus,
                stamina,
            );
        }
    }

    /// Begins a 2PC cross-store block mutation (e.g. placing a Settlement building or Wonder).
    pub fn begin_block_mutation(&self, kind: &str, payload_json: &str) -> Result<i64, DbError> {
        self.db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .begin_block_mutation(kind, payload_json)
    }

    /// Commits a 2PC cross-store block mutation after chunks have been flushed.
    pub fn commit_block_mutation(&self, tx_id: i64) -> Result<u64, DbError> {
        self.db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .commit_block_mutation(tx_id)
    }

    /// Returns any currently pending mutations.
    pub fn pending_block_mutations(&self) -> Result<Vec<PendingBlockMutation>, DbError> {
        self.db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pending_block_mutations()
    }

    /// Runs a Barrier Checkpoint (`PRAGMA wal_checkpoint(TRUNCATE)` + atomic backup) on shutdown.
    pub fn shutdown(&self) -> Result<u64, DbError> {
        let mut db = self
            .db
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (epoch, _) = db.barrier_checkpoint()?;
        Ok(epoch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_world(tag: &str) -> std::path::PathBuf {
        let n = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "guildmark_server_test_{}_{}_{}",
            tag,
            std::process::id(),
            n
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn append_only_registry_and_tombstone_retirement_never_drift_or_reuse() {
        let dir = temp_world("registry");
        let open_res = ChronicleDb::open(&dir, "test-chronicle", 42_4242, 2, 1, 0);
        assert!(open_res.is_ok(), "open failed: {:?}", open_res.err());
        if let Ok(mut db) = open_res {
            let sync1 = db.export_registry_sync();
            assert!(sync1.is_ok());
            let max_block_before = sync1
                .as_ref()
                .ok()
                .and_then(|s| {
                    s.entries
                        .iter()
                        .filter(|e| e.kind == RegistryKind::Block)
                        .map(|e| e.numeric_id)
                        .max()
                })
                .unwrap_or(0);
            assert!(max_block_before >= catalog::FIRST_CUSTOM_ID + 80);

            // 1. Appending a brand-new dummy block assigns max_id + 1 without altering existing IDs.
            let dummy_id = db.register_or_get_id(RegistryKind::Block, "guildmark:phase_c_dummy_altar");
            assert_eq!(dummy_id.ok(), Some(max_block_before + 1));

            // 2. Existing key keeps identical ID after re-sync.
            let wardfire_id = db.register_or_get_id(RegistryKind::Block, "guildmark:wardfire");
            assert!(wardfire_id.is_ok());

            // 3. Retiring the dummy block tombstones it to safe placeholder and NEVER reuses its ID.
            assert_eq!(
                db.retire_key(RegistryKind::Block, "guildmark:phase_c_dummy_altar").ok(),
                Some(true)
            );
            let resolved = db.resolve_numeric_id(RegistryKind::Block, max_block_before + 1);
            assert!(resolved.is_ok());
            if let Ok(Some(entry)) = resolved {
                assert!(entry.retired);
                assert_eq!(entry.resolved_key, "guildmark:placeholder_block");
            } else {
                assert!(resolved.as_ref().ok().and_then(Option::as_ref).is_some());
            }

            // 4. Appending another new block gets max_block_before + 2 (retired ID NOT reused!).
            let next_id = db.register_or_get_id(RegistryKind::Block, "guildmark:phase_c_second_altar");
            assert_eq!(next_id.ok(), Some(max_block_before + 2));

            // 5. Alias resolves cleanly to target key.
            let alias_id = db.register_or_get_id(RegistryKind::Item, "guildmark:legacy_blade");
            assert!(alias_id.is_ok());
            assert_eq!(
                db.set_alias(
                    RegistryKind::Item,
                    "guildmark:legacy_blade",
                    "guildmark:iron_greatsword"
                )
                .ok(),
                Some(true)
            );
            if let Ok(aid) = alias_id {
                let res_alias = db.resolve_numeric_id(RegistryKind::Item, aid);
                assert_eq!(
                    res_alias.ok().flatten().map(|e| e.resolved_key),
                    Some("guildmark:iron_greatsword".to_owned())
                );
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn crash_recovery_replays_in_progress_mutations_and_barrier_checkpoints() {
        let dir = temp_world("crash_recovery");
        let tx_id = {
            let db_res = ChronicleDb::open(&dir, "crash-chronicle", 1337, 2, 1, 0);
            assert!(db_res.is_ok());
            let Ok(db) = db_res else { return };
            // Simulate process crash (SIGKILL / abrupt drop) right after Phase 1 IN_PROGRESS write!
            let id = db.begin_block_mutation(
                "settlement_build",
                r#"{"building":"guild_hall","x":128,"y":72,"z":-64}"#,
            );
            assert!(id.is_ok());
            id.unwrap_or(0)
        };

        // Reopen Chronicle after simulated crash and verify IN_PROGRESS row is recovered cleanly.
        let reopen_res = ChronicleDb::open(&dir, "crash-chronicle", 1337, 2, 1, 0);
        assert!(reopen_res.is_ok());
        if let Ok(mut db) = reopen_res {
            let pending = db.pending_block_mutations().unwrap_or_default();
            assert_eq!(pending.len(), 1);
            assert_eq!(pending[0].tx_id, tx_id);
            assert_eq!(pending[0].kind, "settlement_build");

            let mut replayed = Vec::new();
            let recovered = db.recover_pending_mutations(|m| {
                replayed.push(m.tx_id);
                Ok(())
            });
            assert_eq!(recovered.ok(), Some(1));
            assert_eq!(replayed, vec![tx_id]);
            assert_eq!(db.pending_block_mutations().unwrap_or_default().len(), 0);

            // Barrier checkpoint creates atomic last-good backup.
            let ckpt = db.barrier_checkpoint();
            assert!(ckpt.is_ok());
            if let Ok((epoch, backup_path)) = ckpt {
                assert!(epoch >= 2);
                assert!(backup_path.is_file());
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn downgrade_guard_refuses_newer_schema_without_corruption() {
        let dir = temp_world("downgrade");
        {
            let db_res = ChronicleDb::open(&dir, "future-chronicle", 99, 2, 1, 0);
            assert!(db_res.is_ok());
            if let Ok(db) = db_res {
                assert!(db.insert_test_schema_version(99).is_ok());
            }
        }
        // Opening a V99 database with a current build must hard-fail cleanly.
        let reopen = ChronicleDb::open(&dir, "future-chronicle", 99, 2, 1, 0);
        assert!(matches!(
            reopen,
            Err(DbError::UnsupportedSchemaVersion {
                found: 99,
                max_supported: db::CURRENT_SCHEMA_VERSION
            })
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn v1_to_v2_migration_creates_pre_migration_backup_and_preserves_legacy_profile() {
        let dir = temp_world("v1_to_v2");
        assert!(db::create_v1_chronicle_for_test(&dir).is_ok());

        let opened = ChronicleDb::open(&dir, "legacy-chronicle", 42_4242, 2, 1, 0);
        assert!(opened.is_ok(), "upgrade failed: {:?}", opened.err());
        if let Ok(db) = opened {
            assert_eq!(db.schema_version(), 2);
            // Automatic pre-migration-v1.sqlite backup must exist before V0002 applied!
            let pre_backup = db.backups_dir().join("pre-migration-v1.sqlite");
            assert!(pre_backup.is_file(), "missing {}", pre_backup.display());

            // Legacy player row survived intact with default flask_owned=false.
            let legacy = db.load_or_create_player("legacy-u1", "OldWarden");
            assert!(legacy.is_ok());
            if let Ok(p) = legacy {
                assert_eq!(p.guild_marks, 350);
                assert!(!p.flask_owned);
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn slice_d1_combat_iframes_parry_guard_break_stance_flask_wardfire_and_purse() {
        use guildmark_protocol::{MOVE_FLAG_MOVING, MoveStatus, StaggerKind};

        let dir = temp_world("slice_d1");
        let srv_res = GuildmarkServer::open(&dir, 42_4242, 2, 1, 0);
        assert!(srv_res.is_ok(), "open failed: {:?}", srv_res.err());
        let Ok(srv) = srv_res else { return };

        // 1. Initialize two Co-Op players (Host & Guest).
        let init1 = srv.init_player_combat("u-host", "HostWarden", 1);
        assert!(init1.is_ok());
        let init2 = srv.init_player_combat("u-guest", "GuestWarden", 2);
        assert!(init2.is_ok());

        // 2. Dodge roll spends 18 stamina, activates i-frames on ticks 1..=8, and regens after 12 ticks.
        let roll = srv.combat_start_move(
            "u-host",
            MoveId::Roll,
            1,
            MOVE_FLAG_MOVING,
            0.0,
            8.0,
            Some(WeaponClass::StraightSword),
        );
        assert!(roll.as_ref().is_some_and(|r| r.accepted));
        if let Some(r) = roll {
            assert!(matches!(
                r.vitals,
                CombatS2C::Vitals { stamina, .. } if (stamina - 82.0).abs() < 0.01
            ));
        }
        // Advance 1 tick into i-frame window (tick 1..=8).
        let _ = srv.combat_tick_player("u-host", false, Some(("minecraft:overworld", 10, 80, 10)));
        let dodged = srv.combat_incoming_damage(
            "u-host",
            IncomingDamageContext {
                attacker_entity_id: Some(77),
                attacker_pos: Some([10.0, 80.0, 12.0]),
                defender_pos: [10.0, 80.0, 10.0],
                defender_yaw_deg: 0.0,
                raw_damage: 8.0,
                is_dodgeable: true,
                is_melee: true,
                is_projectile: false,
                armor: 8.0,
                toughness: 0.0,
            },
        );
        assert!(matches!(dodged, Some(IncomingDamageOutcome::Dodged)));

        // Advance past roll (12 ticks) + regen delay -> stamina climbs back to 100.
        for _ in 0..30 {
            let _ = srv.combat_tick_player("u-host", false, Some(("minecraft:overworld", 10, 80, 10)));
        }

        // 3. Directional Parry within 6 ticks staggers attacker 40 ticks & grants +10 stamina!
        let _ = srv.combat_set_guard("u-host", true, 0.0);
        let _ = srv.combat_tick_player("u-host", false, None);
        let parried = srv.combat_incoming_damage(
            "u-host",
            IncomingDamageContext {
                attacker_entity_id: Some(77),
                attacker_pos: Some([10.0, 80.0, 12.0]),
                defender_pos: [10.0, 80.0, 10.0],
                defender_yaw_deg: 0.0,
                raw_damage: 9.0,
                is_dodgeable: true,
                is_melee: true,
                is_projectile: false,
                armor: 8.0,
                toughness: 0.0,
            },
        );
        assert!(matches!(
            parried,
            Some(IncomingDamageOutcome::Parried {
                attacker_entity_id: Some(77),
                stagger_event: Some(CombatS2C::StaggerEvent {
                    entity_id: 77,
                    ticks: 40,
                    kind: StaggerKind::Parried
                }),
                ..
            })
        ));
        assert!(srv.is_entity_staggered(77));

        // 4. Riposte against staggered foe deals critical damage and clears stagger.
        let strike = srv.combat_resolve_strike(
            "u-host",
            None,
            0,
            StrikeContext {
                attacker_pos: [10.0, 80.0, 10.0],
                attacker_yaw_deg: 0.0,
                target_entity_id: 77,
                target_pos: [10.0, 80.0, 12.0],
                target_yaw_deg: 180.0,
                target_max_hp: 20.0,
                base_weapon_damage: 6.0,
                weapon_class: WeaponClass::Dagger,
            },
        );
        assert!(strike.as_ref().is_some_and(|s| s.is_critical && s.final_damage > 15.0));
        assert!(!srv.is_entity_staggered(77));

        // 5. Heavy stamina guard break when holding guard past parry window with low stamina.
        let _ = srv.combat_set_guard("u-host", true, 0.0);
        for _ in 0..8 {
            let _ = srv.combat_tick_player("u-host", false, None);
        }
        // Massive 40-damage blow exceeds 100 stamina block cost (8 + 3.5*40 = 148) -> GuardBroken!
        let broken = srv.combat_incoming_damage(
            "u-host",
            IncomingDamageContext {
                attacker_entity_id: Some(88),
                attacker_pos: Some([10.0, 80.0, 12.0]),
                defender_pos: [10.0, 80.0, 10.0],
                defender_yaw_deg: 0.0,
                raw_damage: 40.0,
                is_dodgeable: true,
                is_melee: true,
                is_projectile: false,
                armor: 0.0,
                toughness: 0.0,
            },
        );
        assert!(matches!(
            broken,
            Some(IncomingDamageOutcome::GuardBroken {
                leaked_damage,
                move_event: CombatS2C::MoveEvent {
                    move_id: MoveId::GuardBreak,
                    status: MoveStatus::Forced,
                    ..
                },
                ..
            }) if (leaked_damage - 24.0).abs() < 0.01
        ));

        // Clear forced GuardBreak (26 ticks).
        for _ in 0..27 {
            let _ = srv.combat_tick_player("u-host", false, None);
        }

        // 6. Wardfire world-wide kindling (Host kindles -> Flask 3/3 -> Drinks -> Rests to refill; Guest sees lit).
        let kindle = srv.interact_wardfire(
            "u-host",
            "minecraft:overworld",
            100,
            80,
            200,
            WardfireAction::Kindle,
            "Ambervale Shrine",
            false,
            false,
        );
        assert!(kindle.is_ok());
        if let Ok(k) = kindle {
            assert!(k.newly_kindled);
            assert!(k.granted_flask);
            assert_eq!(k.bind_respawn, Some([100, 80, 200]));
        }
        assert_eq!(
            srv.is_wardfire_kindled("minecraft:overworld", 100, 80, 200).ok(),
            Some(true)
        );

        // Drink Warden's Flask -> heals 40% max HP at tick 15 and drops charges 3 -> 2.
        let drink = srv.combat_start_move("u-host", MoveId::Drink, 2, 0, 0.0, 0.0, None);
        assert!(drink.as_ref().is_some_and(|d| d.accepted));
        let mut healed = false;
        for _ in 0..31 {
            if let Some(out) = srv.combat_tick_player("u-host", false, None)
                && out.flask_heal_fraction.is_some()
            {
                healed = true;
            }
        }
        assert!(healed, "Warden's Flask must trigger heal at tick 15");

        // Guest rests at already-kindled Wardfire -> receives personal Flask 3/3!
        let guest_rest = srv.interact_wardfire(
            "u-guest",
            "minecraft:overworld",
            100,
            80,
            200,
            WardfireAction::Rest,
            "Ambervale Shrine",
            false,
            false,
        );
        assert!(guest_rest.as_ref().is_ok_and(|r| !r.newly_kindled && r.granted_flask));

        // 7. Death Purse drop (lava fallback to last safe pos) + forfeit on second death + walk-back recovery.
        let _ = srv.award_guild_marks("u-host", 250);
        let death1 = srv.on_player_death("u-host", "minecraft:overworld", [50, 12, 50], true);
        assert!(death1.is_ok());
        if let Ok(Some(d1)) = death1 {
            // Dropped at last safe pos (10, 80, 10) instead of lava (50, 12, 50)!
            assert_eq!(d1.dropped_at, Some([10, 80, 10]));
        }
        // Walking back to (10.4, 80.0, 10.4) recovers all 250 Guild Marks!
        let rec = srv.check_purse_recovery("u-host", "minecraft:overworld", [10.4, 80.0, 10.4]);
        assert!(rec.as_ref().is_ok_and(|o| o.as_ref().is_some_and(|r| r.recovered_amount == 250)));

        // Die twice without recovering -> first purse (250) is forfeited, second (40) persists.
        let _ = srv.on_player_death("u-host", "minecraft:overworld", [30, 80, 30], false);
        let _ = srv.award_guild_marks("u-host", 40);
        let death2 = srv.on_player_death("u-host", "minecraft:overworld", [35, 80, 35], false);
        assert!(matches!(
            death2.ok().flatten().and_then(|d| d.purse_event),
            Some(CombatS2C::PurseEvent {
                kind: PurseEventKind::Dropped,
                amount: 40,
                forfeited_amount: 250,
                pos: Some([35, 80, 35]),
            })
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
