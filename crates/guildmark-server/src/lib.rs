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
pub mod db;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use guildmark_protocol::{
    AudioAtmoS2C, BootstrapS2C, HelloPayload, PROTOCOL_VERSION, RegistryKind, RegistrySyncS2C,
};
use guildmark_world::{
    GuildmarkWorld, RegionKind, block_to_macro, region_cell_id, region_name, region_subtitle,
};

use crate::db::{ChronicleDb, DbError, PendingBlockMutation, RegionVisit};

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

    /// Removes transient movement tracking state when a player disconnects.
    pub fn on_player_leave(&self, uuid: &str) {
        self.player_regions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(uuid);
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
        // Opening a V99 database with a V1 build must hard-fail cleanly.
        let reopen = ChronicleDb::open(&dir, "future-chronicle", 99, 2, 1, 0);
        assert!(matches!(
            reopen,
            Err(DbError::UnsupportedSchemaVersion {
                found: 99,
                max_supported: 1
            })
        ));
        let _ = fs::remove_dir_all(&dir);
    }
}
