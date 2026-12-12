//! Crash-safe embedded SQLite Chronicle persistence (`<world>/guildmark/chronicle.sqlite`).
//!
//! Enforces every Guildmark Fusion persistence invariant:
//! - `WAL` mode, `foreign_keys = ON`, `busy_timeout = 5000`, `synchronous = NORMAL`
//! - Forward-only sequential `schema_migrations` (`V0001`..`V0007`)
//! - Atomic pre-migration SQLite Online Backup (`guildmark/backups/pre-migration-v<old>.sqlite`)
//! - Downgrade refusal (`db.version > CURRENT_SCHEMA_VERSION`)
//! - Append-only per-world `registry_id_map` (`numeric_id >= 65536`), aliases, and non-reused tombstones
//! - Cross-store 2PC crash recovery journal (`pending_block_mutations`) + Barrier Checkpoints

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use guildmark_protocol::{RegistryKind, RegistrySyncS2C, RegistryWireEntry};
use rusqlite::backup::Backup;
use rusqlite::{Connection, OptionalExtension, params};

use crate::catalog::{FIRST_CUSTOM_ID, default_catalog, placeholder_key};

/// Highest Chronicle SQLite schema version supported by this build.
pub const CURRENT_SCHEMA_VERSION: u32 = 7;

const MIGRATION_V0001_NAME: &str = "V0001__initial";
const MIGRATION_V0001_SQL: &str = r"
CREATE TABLE IF NOT EXISTS schema_migrations (
    version     INTEGER PRIMARY KEY,
    name        TEXT NOT NULL,
    applied_at  INTEGER NOT NULL,
    checksum    TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS world_meta (
    key         TEXT PRIMARY KEY,
    value       TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS registry_id_map (
    kind         TEXT NOT NULL,
    key          TEXT NOT NULL,
    numeric_id   INTEGER NOT NULL,
    retired      INTEGER NOT NULL DEFAULT 0,
    alias_target TEXT,
    PRIMARY KEY (kind, key),
    UNIQUE (kind, numeric_id)
);

CREATE TABLE IF NOT EXISTS regions_and_landmarks (
    region_id           INTEGER PRIMARY KEY,
    kind                TEXT NOT NULL,
    name                TEXT NOT NULL,
    cell_x              INTEGER NOT NULL,
    cell_z              INTEGER NOT NULL,
    discovered_by_count INTEGER NOT NULL DEFAULT 0,
    first_discovered_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS living_world (
    entity_key  TEXT PRIMARY KEY,
    kind        TEXT NOT NULL,
    state_json  TEXT NOT NULL,
    updated_at  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS player_profiles (
    uuid                    TEXT PRIMARY KEY,
    username                TEXT NOT NULL,
    rank                    INTEGER NOT NULL DEFAULT 1,
    xp                      INTEGER NOT NULL DEFAULT 0,
    guild_marks             INTEGER NOT NULL DEFAULT 0,
    hp                      REAL NOT NULL DEFAULT 20.0,
    max_hp                  REAL NOT NULL DEFAULT 20.0,
    focus                   REAL NOT NULL DEFAULT 100.0,
    max_focus               REAL NOT NULL DEFAULT 100.0,
    stamina                 REAL NOT NULL DEFAULT 100.0,
    max_stamina             REAL NOT NULL DEFAULT 100.0,
    flask_charges           INTEGER NOT NULL DEFAULT 4,
    max_flask_charges       INTEGER NOT NULL DEFAULT 4,
    discovered_regions_mask INTEGER NOT NULL DEFAULT 0,
    last_region_id          INTEGER NOT NULL DEFAULT 0,
    last_seen_at            INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS quests_and_story (
    quest_id      TEXT PRIMARY KEY,
    owner_uuid    TEXT NOT NULL,
    status        TEXT NOT NULL,
    progress_json TEXT NOT NULL,
    updated_at    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS pending_block_mutations (
    tx_id        INTEGER PRIMARY KEY AUTOINCREMENT,
    kind         TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    status       TEXT NOT NULL CHECK (status IN ('IN_PROGRESS', 'COMMITTED')),
    created_at   INTEGER NOT NULL,
    committed_at INTEGER
);
";

const MIGRATION_V0002_NAME: &str = "V0002__slice_d1";
const MIGRATION_V0002_SQL: &str = r"
ALTER TABLE player_profiles ADD COLUMN flask_owned INTEGER NOT NULL DEFAULT 0;

CREATE TABLE IF NOT EXISTS wardfires (
    dimension   TEXT NOT NULL,
    x           INTEGER NOT NULL,
    y           INTEGER NOT NULL,
    z           INTEGER NOT NULL,
    name        TEXT NOT NULL,
    kindled_by  TEXT NOT NULL,
    kindled_at  INTEGER NOT NULL,
    PRIMARY KEY (dimension, x, y, z)
);

CREATE TABLE IF NOT EXISTS player_purses (
    uuid       TEXT PRIMARY KEY,
    stamp      INTEGER NOT NULL,
    dimension  TEXT NOT NULL,
    x          INTEGER NOT NULL,
    y          INTEGER NOT NULL,
    z          INTEGER NOT NULL,
    amount     INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
";

/// Errors returned by [`ChronicleDb`].
#[derive(Debug)]
pub enum DbError {
    Io(std::io::Error),
    Sqlite(rusqlite::Error),
    UnsupportedSchemaVersion { found: u32, max_supported: u32 },
    MigrationChecksumMismatch { version: u32, expected: String, found: String },
    InvalidKey(String),
}

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "chronicle I/O error: {e}"),
            Self::Sqlite(e) => write!(f, "chronicle SQLite error: {e}"),
            Self::UnsupportedSchemaVersion {
                found,
                max_supported,
            } => write!(
                f,
                "chronicle schema version {found} is newer than max supported {max_supported}; update Guildmark before opening this Chronicle"
            ),
            Self::MigrationChecksumMismatch {
                version,
                expected,
                found,
            } => write!(
                f,
                "chronicle migration V{version:04} checksum mismatch (expected {expected}, found {found})"
            ),
            Self::InvalidKey(k) => write!(f, "invalid guildmark registry key: {k}"),
        }
    }
}

impl std::error::Error for DbError {}

impl From<std::io::Error> for DbError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<rusqlite::Error> for DbError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Sqlite(value)
    }
}

/// One pending cross-store world block mutation awaiting idempotent replay after a crash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingBlockMutation {
    pub tx_id: i64,
    pub kind: String,
    pub payload_json: String,
    pub created_at: i64,
}

/// Parameters for recording a player's region visit in `chronicle.sqlite`.
#[derive(Clone, Copy, Debug)]
pub struct RegionVisit<'a> {
    pub player_uuid: &'a str,
    pub region_id: i64,
    pub kind_id: &'a str,
    pub kind_bit: u32,
    pub name: &'a str,
    pub cell_x: i32,
    pub cell_z: i32,
}

/// Persistent RPG profile row for a player inside a Chronicle.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerProfile {
    pub uuid: String,
    pub username: String,
    pub rank: u16,
    pub xp: u64,
    pub guild_marks: i64,
    pub hp: f32,
    pub max_hp: f32,
    pub focus: f32,
    pub max_focus: f32,
    pub stamina: f32,
    pub max_stamina: f32,
    pub flask_charges: u8,
    pub max_flask_charges: u8,
    pub flask_owned: bool,
    pub discovered_regions_mask: u32,
    pub last_region_id: i64,
}

/// Persistent world-wide kindled Wardfire record (`wardfires` table).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WardfireRecord {
    pub dimension: String,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub name: String,
    pub kindled_by: String,
    pub kindled_at: i64,
}

/// Persistent unrecovered Death Purse record (`player_purses` table).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PurseRecord {
    pub uuid: String,
    pub stamp: i64,
    pub dimension: String,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub amount: i64,
    pub updated_at: i64,
}

/// Result of resolving a numeric wire/save ID through `registry_id_map`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedRegistryEntry {
    pub kind: RegistryKind,
    pub numeric_id: u32,
    pub key: String,
    pub retired: bool,
    pub resolved_key: String,
}

/// Embedded SQLite handle for `<world>/guildmark/chronicle.sqlite`.
pub struct ChronicleDb {
    conn: Connection,
    db_path: PathBuf,
    backups_dir: PathBuf,
    schema_version: u32,
}

impl ChronicleDb {
    /// Opens or initializes `<world_dir>/guildmark/chronicle.sqlite`, validates migrations
    /// (creating atomic pre-migration backups and refusing unsupported future schemas),
    /// and ensures all canonical Guildmark keys are present in `registry_id_map`.
    pub fn open(
        world_dir: impl AsRef<Path>,
        chronicle_id: &str,
        seed: i64,
        worldgen_version: u32,
        world_era: u8,
        built_wonders_mask: u64,
    ) -> Result<Self, DbError> {
        let gm_dir = world_dir.as_ref().join("guildmark");
        let backups_dir = gm_dir.join("backups");
        fs::create_dir_all(&backups_dir)?;
        let db_path = gm_dir.join("chronicle.sqlite");

        let mut conn = Connection::open(&db_path)?;
        configure_connection(&conn)?;

        let existing_version = read_schema_version(&conn)?;
        if existing_version > CURRENT_SCHEMA_VERSION {
            return Err(DbError::UnsupportedSchemaVersion {
                found: existing_version,
                max_supported: CURRENT_SCHEMA_VERSION,
            });
        }

        if existing_version > 0 && existing_version < CURRENT_SCHEMA_VERSION {
            let backup_path = backups_dir.join(format!("pre-migration-v{existing_version}.sqlite"));
            atomic_sqlite_backup(&conn, &backup_path)?;
        }

        apply_migrations(&mut conn, existing_version)?;

        let mut db = Self {
            conn,
            db_path,
            backups_dir,
            schema_version: CURRENT_SCHEMA_VERSION,
        };

        db.init_world_meta_if_absent(
            chronicle_id,
            seed,
            worldgen_version,
            world_era,
            built_wonders_mask,
        )?;
        db.sync_catalog(&default_catalog())?;

        Ok(db)
    }

    /// Opens an existing Chronicle using a custom maximum schema version (useful for testing
    /// downgrade rejection and pre-migration backups without modifying global constants).
    pub fn open_with_max_version(
        world_dir: impl AsRef<Path>,
        max_supported_version: u32,
    ) -> Result<Self, DbError> {
        let gm_dir = world_dir.as_ref().join("guildmark");
        let backups_dir = gm_dir.join("backups");
        fs::create_dir_all(&backups_dir)?;
        let db_path = gm_dir.join("chronicle.sqlite");

        let conn = Connection::open(&db_path)?;
        configure_connection(&conn)?;

        let existing_version = read_schema_version(&conn)?;
        if existing_version > max_supported_version {
            return Err(DbError::UnsupportedSchemaVersion {
                found: existing_version,
                max_supported: max_supported_version,
            });
        }

        Ok(Self {
            conn,
            db_path,
            backups_dir,
            schema_version: existing_version,
        })
    }

    #[inline]
    #[must_use]
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    #[inline]
    #[must_use]
    pub fn backups_dir(&self) -> &Path {
        &self.backups_dir
    }

    #[inline]
    #[must_use]
    pub const fn schema_version(&self) -> u32 {
        self.schema_version
    }

    #[inline]
    #[must_use]
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    #[inline]
    pub fn conn_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    /// Reads a key from `world_meta`.
    pub fn get_meta(&self, key: &str) -> Result<Option<String>, DbError> {
        Ok(self
            .conn
            .query_row(
                "SELECT value FROM world_meta WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Upserts a key into `world_meta`.
    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO world_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    fn init_world_meta_if_absent(
        &mut self,
        chronicle_id: &str,
        seed: i64,
        worldgen_version: u32,
        world_era: u8,
        built_wonders_mask: u64,
    ) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        let defaults = [
            ("chronicle_id", chronicle_id.to_owned()),
            ("seed", seed.to_string()),
            ("worldgen_version", worldgen_version.to_string()),
            ("world_era", world_era.to_string()),
            ("built_wonders_mask", built_wonders_mask.to_string()),
            ("checkpoint_epoch", "0".to_owned()),
        ];
        for (k, v) in defaults {
            tx.execute(
                "INSERT OR IGNORE INTO world_meta (key, value) VALUES (?1, ?2)",
                params![k, v],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Ensures every `(kind, key)` in `entries` has a persistent append-only numeric ID
    /// (`>= 65536`). Existing IDs are NEVER changed or renumbered; newly appended keys always
    /// receive `max_id(kind) + 1`.
    pub fn sync_catalog(&mut self, entries: &[(RegistryKind, String)]) -> Result<usize, DbError> {
        let tx = self.conn.transaction()?;
        let mut next_ids: BTreeMap<RegistryKind, u32> = BTreeMap::new();
        for kind in RegistryKind::ALL {
            let max_id: Option<i64> = tx.query_row(
                "SELECT MAX(numeric_id) FROM registry_id_map WHERE kind = ?1",
                params![kind.as_str()],
                |r| r.get(0),
            )?;
            let next = match max_id {
                Some(m) if m >= i64::from(FIRST_CUSTOM_ID) => (m as u32).saturating_add(1),
                _ => FIRST_CUSTOM_ID,
            };
            next_ids.insert(kind, next);
        }

        let mut inserted = 0usize;
        for (kind, key) in entries {
            if !key.contains(':') {
                return Err(DbError::InvalidKey(key.clone()));
            }
            let existing: Option<i64> = tx
                .query_row(
                    "SELECT numeric_id FROM registry_id_map WHERE kind = ?1 AND key = ?2",
                    params![kind.as_str(), key],
                    |r| r.get(0),
                )
                .optional()?;
            if existing.is_none() {
                let id_slot = next_ids.entry(*kind).or_insert(FIRST_CUSTOM_ID);
                let assigned = *id_slot;
                *id_slot = assigned.saturating_add(1);
                tx.execute(
                    "INSERT INTO registry_id_map (kind, key, numeric_id, retired, alias_target)
                     VALUES (?1, ?2, ?3, 0, NULL)",
                    params![kind.as_str(), key, i64::from(assigned)],
                )?;
                inserted += 1;
            }
        }
        tx.commit()?;
        Ok(inserted)
    }

    /// Appends a single new custom key (assigning `max_id(kind) + 1`) or returns its existing ID.
    pub fn register_or_get_id(&mut self, kind: RegistryKind, key: &str) -> Result<u32, DbError> {
        self.sync_catalog(&[(kind, key.to_owned())])?;
        let id: i64 = self.conn.query_row(
            "SELECT numeric_id FROM registry_id_map WHERE kind = ?1 AND key = ?2",
            params![kind.as_str(), key],
            |r| r.get(0),
        )?;
        Ok(id as u32)
    }

    /// Marks an entry as retired (tombstoned). Its numeric ID is preserved forever and NEVER
    /// reused; lookups safely map it to `placeholder_key(kind)`.
    pub fn retire_key(&self, kind: RegistryKind, key: &str) -> Result<bool, DbError> {
        let changed = self.conn.execute(
            "UPDATE registry_id_map SET retired = 1 WHERE kind = ?1 AND key = ?2",
            params![kind.as_str(), key],
        )?;
        Ok(changed > 0)
    }

    /// Records a rename alias so historical saves referencing `old_key` resolve cleanly to `target_key`.
    pub fn set_alias(
        &self,
        kind: RegistryKind,
        old_key: &str,
        target_key: &str,
    ) -> Result<bool, DbError> {
        let changed = self.conn.execute(
            "UPDATE registry_id_map SET alias_target = ?3 WHERE kind = ?1 AND key = ?2",
            params![kind.as_str(), old_key, target_key],
        )?;
        Ok(changed > 0)
    }

    /// Resolves a numeric ID back to its canonical (or placeholder, if retired) namespaced key.
    pub fn resolve_numeric_id(
        &self,
        kind: RegistryKind,
        numeric_id: u32,
    ) -> Result<Option<ResolvedRegistryEntry>, DbError> {
        let row: Option<(String, i64, Option<String>)> = self
            .conn
            .query_row(
                "SELECT key, retired, alias_target FROM registry_id_map
                 WHERE kind = ?1 AND numeric_id = ?2",
                params![kind.as_str(), i64::from(numeric_id)],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        Ok(row.map(|(key, retired_i, alias_target)| {
            let retired = retired_i != 0;
            let resolved_key = if retired {
                placeholder_key(kind).to_owned()
            } else if let Some(target) = alias_target {
                target
            } else {
                key.clone()
            };
            ResolvedRegistryEntry {
                kind,
                numeric_id,
                key,
                retired,
                resolved_key,
            }
        }))
    }

    /// Exports the full sorted `registry_id_map` and deterministic 64-bit `registry_hash` for
    /// `guildmark:registry_sync`.
    pub fn export_registry_sync(&self) -> Result<RegistrySyncS2C, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT kind, numeric_id, key, retired, alias_target
             FROM registry_id_map
             ORDER BY kind ASC, numeric_id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })?;

        let mut entries = Vec::new();
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for row in rows {
            let (kind_str, numeric_id_i, key, retired_i, alias_target) = row?;
            let Some(kind) = RegistryKind::parse(&kind_str) else {
                continue;
            };
            let numeric_id = numeric_id_i as u32;
            let retired = retired_i != 0;

            fnv_mix_u64(&mut hash, u64::from(kind as u8));
            fnv_mix_u64(&mut hash, u64::from(numeric_id));
            fnv_mix_bytes(&mut hash, key.as_bytes());
            fnv_mix_u64(&mut hash, u64::from(retired));
            if let Some(ref alias) = alias_target {
                fnv_mix_bytes(&mut hash, alias.as_bytes());
            }

            entries.push(RegistryWireEntry {
                kind,
                numeric_id,
                key,
                retired,
                alias_target,
            });
        }

        Ok(RegistrySyncS2C {
            registry_hash: hash,
            schema_version: self.schema_version,
            entries,
        })
    }

    // ── Player Profiles & Regions ────────────────────────────────────────────────────────────────

    /// Loads or creates a player's RPG profile in `player_profiles`.
    pub fn load_or_create_player(
        &self,
        uuid: &str,
        username: &str,
    ) -> Result<PlayerProfile, DbError> {
        let now = unix_now_secs();
        self.conn.execute(
            "INSERT OR IGNORE INTO player_profiles
                 (uuid, username, focus, max_focus, stamina, max_stamina,
                  flask_charges, max_flask_charges, flask_owned, last_seen_at)
             VALUES (?1, ?2, 40.0, 40.0, 100.0, 100.0, 0, 3, 0, ?3)",
            params![uuid, username, now],
        )?;
        self.conn.execute(
            "UPDATE player_profiles SET username = ?2, last_seen_at = ?3 WHERE uuid = ?1",
            params![uuid, username, now],
        )?;
        self.conn.query_row(
            "SELECT uuid, username, rank, xp, guild_marks, hp, max_hp, focus, max_focus,
                    stamina, max_stamina, flask_charges, max_flask_charges, flask_owned,
                    discovered_regions_mask, last_region_id
             FROM player_profiles WHERE uuid = ?1",
            params![uuid],
            |r| {
                Ok(PlayerProfile {
                    uuid: r.get(0)?,
                    username: r.get(1)?,
                    rank: r.get::<_, i64>(2)? as u16,
                    xp: r.get::<_, i64>(3)? as u64,
                    guild_marks: r.get(4)?,
                    hp: r.get::<_, f64>(5)? as f32,
                    max_hp: r.get::<_, f64>(6)? as f32,
                    focus: r.get::<_, f64>(7)? as f32,
                    max_focus: r.get::<_, f64>(8)? as f32,
                    stamina: r.get::<_, f64>(9)? as f32,
                    max_stamina: r.get::<_, f64>(10)? as f32,
                    flask_charges: r.get::<_, i64>(11)? as u8,
                    max_flask_charges: r.get::<_, i64>(12)? as u8,
                    flask_owned: r.get::<_, i64>(13)? != 0,
                    discovered_regions_mask: r.get::<_, i64>(14)? as u32,
                    last_region_id: r.get(15)?,
                })
            },
        )
        .map_err(DbError::from)
    }

    /// Persists a player's Guild Marks, Warden's Flask ownership/charges, and RPG vitals.
    #[allow(clippy::too_many_arguments)]
    pub fn save_player_combat_profile(
        &self,
        uuid: &str,
        guild_marks: i64,
        flask_owned: bool,
        flask_charges: u8,
        max_flask_charges: u8,
        focus: f32,
        stamina: f32,
    ) -> Result<(), DbError> {
        let now = unix_now_secs();
        self.conn.execute(
            "UPDATE player_profiles
             SET guild_marks = ?2,
                 flask_owned = ?3,
                 flask_charges = ?4,
                 max_flask_charges = ?5,
                 focus = ?6,
                 stamina = ?7,
                 last_seen_at = ?8
             WHERE uuid = ?1",
            params![
                uuid,
                guild_marks,
                i64::from(flask_owned),
                i64::from(flask_charges),
                i64::from(max_flask_charges),
                f64::from(focus),
                f64::from(stamina),
                now,
            ],
        )?;
        Ok(())
    }

    // ── Wardfires (`wardfires` table) ────────────────────────────────────────────────────────────

    /// Looks up a kindled Wardfire by dimension and exact block coordinates.
    pub fn get_wardfire(
        &self,
        dimension: &str,
        x: i32,
        y: i32,
        z: i32,
    ) -> Result<Option<WardfireRecord>, DbError> {
        Ok(self
            .conn
            .query_row(
                "SELECT dimension, x, y, z, name, kindled_by, kindled_at
                 FROM wardfires
                 WHERE dimension = ?1 AND x = ?2 AND y = ?3 AND z = ?4",
                params![dimension, x, y, z],
                |r| {
                    Ok(WardfireRecord {
                        dimension: r.get(0)?,
                        x: r.get(1)?,
                        y: r.get(2)?,
                        z: r.get(3)?,
                        name: r.get(4)?,
                        kindled_by: r.get(5)?,
                        kindled_at: r.get(6)?,
                    })
                },
            )
            .optional()?)
    }

    /// Kindles a Wardfire world-wide (idempotent). Returns `true` if this call newly kindled it.
    pub fn kindle_wardfire(
        &self,
        dimension: &str,
        x: i32,
        y: i32,
        z: i32,
        name: &str,
        kindled_by: &str,
    ) -> Result<bool, DbError> {
        let now = unix_now_secs();
        let inserted = self.conn.execute(
            "INSERT OR IGNORE INTO wardfires (dimension, x, y, z, name, kindled_by, kindled_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![dimension, x, y, z, name, kindled_by, now],
        )?;
        Ok(inserted > 0)
    }

    /// Lists all kindled Wardfires in a dimension ordered chronologically.
    pub fn list_wardfires(&self, dimension: &str) -> Result<Vec<WardfireRecord>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT dimension, x, y, z, name, kindled_by, kindled_at
             FROM wardfires
             WHERE dimension = ?1
             ORDER BY kindled_at ASC, x ASC, z ASC",
        )?;
        let rows = stmt.query_map(params![dimension], |r| {
            Ok(WardfireRecord {
                dimension: r.get(0)?,
                x: r.get(1)?,
                y: r.get(2)?,
                z: r.get(3)?,
                name: r.get(4)?,
                kindled_by: r.get(5)?,
                kindled_at: r.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    // ── Death Purses (`player_purses` table) ─────────────────────────────────────────────────────

    /// Loads a player's active unrecovered Death Purse, if any.
    pub fn load_player_purse(&self, uuid: &str) -> Result<Option<PurseRecord>, DbError> {
        Ok(self
            .conn
            .query_row(
                "SELECT uuid, stamp, dimension, x, y, z, amount, updated_at
                 FROM player_purses WHERE uuid = ?1",
                params![uuid],
                |r| {
                    Ok(PurseRecord {
                        uuid: r.get(0)?,
                        stamp: r.get(1)?,
                        dimension: r.get(2)?,
                        x: r.get(3)?,
                        y: r.get(4)?,
                        z: r.get(5)?,
                        amount: r.get(6)?,
                        updated_at: r.get(7)?,
                    })
                },
            )
            .optional()?)
    }

    /// Replaces a player's active Death Purse in SQLite, returning any previously unrecovered amount
    /// that was forfeited by dying again.
    pub fn save_player_purse(
        &mut self,
        uuid: &str,
        dimension: &str,
        x: i32,
        y: i32,
        z: i32,
        amount: i64,
    ) -> Result<(PurseRecord, i64), DbError> {
        let now = unix_now_secs();
        let tx = self.conn.transaction()?;
        let prev: Option<(i64, i64)> = tx
            .query_row(
                "SELECT stamp, amount FROM player_purses WHERE uuid = ?1",
                params![uuid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (next_stamp, forfeited) = match prev {
            Some((s, a)) => (s.saturating_add(1), a),
            None => (1, 0),
        };
        tx.execute(
            "INSERT INTO player_purses (uuid, stamp, dimension, x, y, z, amount, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(uuid) DO UPDATE SET
                 stamp = excluded.stamp,
                 dimension = excluded.dimension,
                 x = excluded.x,
                 y = excluded.y,
                 z = excluded.z,
                 amount = excluded.amount,
                 updated_at = excluded.updated_at",
            params![uuid, next_stamp, dimension, x, y, z, amount, now],
        )?;
        tx.commit()?;
        Ok((
            PurseRecord {
                uuid: uuid.to_owned(),
                stamp: next_stamp,
                dimension: dimension.to_owned(),
                x,
                y,
                z,
                amount,
                updated_at: now,
            },
            forfeited,
        ))
    }

    /// Removes a player's active Death Purse after recovery (or explicit clear).
    pub fn delete_player_purse(&self, uuid: &str) -> Result<bool, DbError> {
        let deleted = self
            .conn
            .execute("DELETE FROM player_purses WHERE uuid = ?1", params![uuid])?;
        Ok(deleted > 0)
    }

    /// Records a player visiting a region.
    /// Returns `(first_discovery, new_discovered_mask)`.
    pub fn record_region_visit(&mut self, visit: RegionVisit<'_>) -> Result<(bool, u32), DbError> {
        let now = unix_now_secs();
        let tx = self.conn.transaction()?;

        let prev_mask: i64 = tx
            .query_row(
                "SELECT discovered_regions_mask FROM player_profiles WHERE uuid = ?1",
                params![visit.player_uuid],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        let bit = 1u32.checked_shl(visit.kind_bit).unwrap_or(0);
        let old_mask = prev_mask as u32;
        let first_discovery = (old_mask & bit) == 0;
        let new_mask = old_mask | bit;

        tx.execute(
            "INSERT INTO regions_and_landmarks
                 (region_id, kind, name, cell_x, cell_z, discovered_by_count, first_discovered_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6)
             ON CONFLICT(region_id) DO UPDATE SET
                 discovered_by_count = regions_and_landmarks.discovered_by_count + ?7",
            params![
                visit.region_id,
                visit.kind_id,
                visit.name,
                visit.cell_x,
                visit.cell_z,
                now,
                i64::from(first_discovery),
            ],
        )?;

        tx.execute(
            "UPDATE player_profiles
             SET discovered_regions_mask = ?2, last_region_id = ?3, last_seen_at = ?4
             WHERE uuid = ?1",
            params![visit.player_uuid, i64::from(new_mask), visit.region_id, now],
        )?;

        tx.commit()?;
        Ok((first_discovery, new_mask))
    }

    // ── Cross-Store Crash Recovery (`pending_block_mutations`) & Barrier Checkpoints ─────────────

    /// Phase 1 of 2PC cross-store world mutation: persists an `IN_PROGRESS` journal row in SQLite
    /// BEFORE mutating any `Pump` v2 voxel chunks.
    pub fn begin_block_mutation(&self, kind: &str, payload_json: &str) -> Result<i64, DbError> {
        let now = unix_now_secs();
        self.conn.execute(
            "INSERT INTO pending_block_mutations (kind, payload_json, status, created_at)
             VALUES (?1, ?2, 'IN_PROGRESS', ?3)",
            params![kind, payload_json, now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Phase 2 of 2PC: marks `tx_id` as `COMMITTED` and increments `checkpoint_epoch`.
    pub fn commit_block_mutation(&mut self, tx_id: i64) -> Result<u64, DbError> {
        let now = unix_now_secs();
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE pending_block_mutations
             SET status = 'COMMITTED', committed_at = ?2
             WHERE tx_id = ?1",
            params![tx_id, now],
        )?;
        let epoch = bump_checkpoint_epoch(&tx)?;
        tx.commit()?;
        Ok(epoch)
    }

    /// Lists all uncommitted `IN_PROGRESS` mutations ordered by `tx_id ASC`.
    pub fn pending_block_mutations(&self) -> Result<Vec<PendingBlockMutation>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT tx_id, kind, payload_json, created_at
             FROM pending_block_mutations
             WHERE status = 'IN_PROGRESS'
             ORDER BY tx_id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(PendingBlockMutation {
                tx_id: r.get(0)?,
                kind: r.get(1)?,
                payload_json: r.get(2)?,
                created_at: r.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Replays every `IN_PROGRESS` row left behind by an abrupt crash (`SIGKILL`/power loss) using
    /// a deterministic idempotent callback, then commits each row. Returns the count recovered.
    pub fn recover_pending_mutations<F>(&mut self, mut apply_fn: F) -> Result<usize, DbError>
    where
        F: FnMut(&PendingBlockMutation) -> Result<(), DbError>,
    {
        let pending = self.pending_block_mutations()?;
        let mut recovered = 0usize;
        for m in &pending {
            apply_fn(m)?;
            self.commit_block_mutation(m.tx_id)?;
            recovered += 1;
        }
        Ok(recovered)
    }

    /// Barrier Checkpoint (run on clean shutdown and major progression milestones):
    /// increments `checkpoint_epoch`, truncates the WAL (`PRAGMA wal_checkpoint(TRUNCATE)`),
    /// and atomically writes `backups/checkpoint-last-good.sqlite`.
    pub fn barrier_checkpoint(&mut self) -> Result<(u64, PathBuf), DbError> {
        let tx = self.conn.transaction()?;
        let epoch = bump_checkpoint_epoch(&tx)?;
        tx.commit()?;
        let _ = self
            .conn
            .pragma_query(None, "wal_checkpoint(TRUNCATE)", |_| Ok(()));
        let backup_path = self.backups_dir.join("checkpoint-last-good.sqlite");
        atomic_sqlite_backup(&self.conn, &backup_path)?;
        Ok((epoch, backup_path))
    }

    /// Helper strictly for unit testing upgrade/downgrade guards: writes a synthetic version row.
    #[cfg(test)]
    pub(crate) fn insert_test_schema_version(&self, version: u32) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO schema_migrations (version, name, applied_at, checksum)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                i64::from(version),
                format!("V{version:04}__synthetic"),
                unix_now_secs(),
                "synthetic"
            ],
        )?;
        Ok(())
    }
}

fn configure_connection(conn: &Connection) -> Result<(), DbError> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5000i64)?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    Ok(())
}

fn read_schema_version(conn: &Connection) -> Result<u32, DbError> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='schema_migrations')",
        [],
        |r| r.get(0),
    )?;
    if !exists {
        return Ok(0);
    }
    let max_v: Option<i64> =
        conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |r| r.get(0))?;
    Ok(max_v.unwrap_or(0).max(0) as u32)
}

fn apply_migrations(conn: &mut Connection, existing_version: u32) -> Result<(), DbError> {
    let migrations: [(u32, &str, &str); 7] = [
        (1, MIGRATION_V0001_NAME, MIGRATION_V0001_SQL),
        (2, MIGRATION_V0002_NAME, MIGRATION_V0002_SQL),
        (
            3,
            crate::d2_contracts::MIGRATION_V0003_NAME,
            crate::d2_contracts::MIGRATION_V0003_SQL,
        ),
        (
            4,
            crate::d3_world::MIGRATION_V0004_NAME,
            crate::d3_world::MIGRATION_V0004_SQL,
        ),
        (
            5,
            crate::d4_story::MIGRATION_V0005_NAME,
            crate::d4_story::MIGRATION_V0005_SQL,
        ),
        (
            6,
            crate::d5_sea::MIGRATION_V0006_NAME,
            crate::d5_sea::MIGRATION_V0006_SQL,
        ),
        (7, "V0007__slice_d6_empire", crate::d6_empire::MIGRATION_V0007_SQL),
    ];

    for (version, name, sql) in migrations {
        let checksum = format!("{:016x}", fnv1a_str(sql));
        if existing_version >= version {
            let recorded: Option<String> = conn
                .query_row(
                    "SELECT checksum FROM schema_migrations WHERE version = ?1",
                    params![i64::from(version)],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(found) = recorded
                && found != checksum
            {
                return Err(DbError::MigrationChecksumMismatch {
                    version,
                    expected: checksum,
                    found,
                });
            }
            continue;
        }

        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, name, applied_at, checksum)
             VALUES (?1, ?2, ?3, ?4)",
            params![i64::from(version), name, unix_now_secs(), checksum],
        )?;
        tx.commit()?;
    }
    Ok(())
}

/// Helper strictly for unit testing `V0001 -> V0007` upgrade + pre-migration backup.
#[cfg(test)]
pub(crate) fn create_v1_chronicle_for_test(world_dir: &Path) -> Result<(), DbError> {
    let gm_dir = world_dir.join("guildmark");
    fs::create_dir_all(&gm_dir)?;
    let mut conn = Connection::open(gm_dir.join("chronicle.sqlite"))?;
    configure_connection(&conn)?;
    let checksum_v1 = format!("{:016x}", fnv1a_str(MIGRATION_V0001_SQL));
    let tx = conn.transaction()?;
    tx.execute_batch(MIGRATION_V0001_SQL)?;
    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at, checksum)
         VALUES (1, ?1, ?2, ?3)",
        params![MIGRATION_V0001_NAME, unix_now_secs(), checksum_v1],
    )?;
    tx.execute(
        "INSERT INTO player_profiles (uuid, username, guild_marks, last_seen_at)
         VALUES ('legacy-u1', 'OldWarden', 350, 1000)",
        [],
    )?;
    tx.commit()?;
    Ok(())
}

/// Helper strictly for unit testing `V0002 -> V0007` upgrade + pre-migration backup.
#[cfg(test)]
pub(crate) fn create_v2_chronicle_for_test(world_dir: &Path) -> Result<(), DbError> {
    create_v1_chronicle_for_test(world_dir)?;
    let mut conn = Connection::open(world_dir.join("guildmark").join("chronicle.sqlite"))?;
    configure_connection(&conn)?;
    let checksum_v2 = format!("{:016x}", fnv1a_str(MIGRATION_V0002_SQL));
    let tx = conn.transaction()?;
    tx.execute_batch(MIGRATION_V0002_SQL)?;
    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at, checksum)
         VALUES (2, ?1, ?2, ?3)",
        params![MIGRATION_V0002_NAME, unix_now_secs(), checksum_v2],
    )?;
    tx.execute(
        "INSERT INTO wardfires (dimension, x, y, z, name, kindled_by, kindled_at)
         VALUES ('minecraft:overworld', 12, 72, -8, 'Legacy Hearth', 'legacy-u1', 1001)",
        [],
    )?;
    tx.commit()?;
    Ok(())
}

fn bump_checkpoint_epoch(tx: &rusqlite::Transaction<'_>) -> Result<u64, DbError> {
    let prev: u64 = tx
        .query_row(
            "SELECT value FROM world_meta WHERE key = 'checkpoint_epoch'",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let next = prev.saturating_add(1);
    tx.execute(
        "INSERT INTO world_meta (key, value) VALUES ('checkpoint_epoch', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![next.to_string()],
    )?;
    Ok(next)
}

fn atomic_sqlite_backup(src: &Connection, dest: &Path) -> Result<(), DbError> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = dest.with_extension("sqlite.tmp");
    let _ = fs::remove_file(&tmp);
    {
        let mut dst = Connection::open(&tmp)?;
        let backup = Backup::new(src, &mut dst)?;
        backup.run_to_completion(128, Duration::from_millis(5), None)?;
    }
    fs::rename(&tmp, dest)?;
    Ok(())
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn fnv1a_str(s: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    fnv_mix_bytes(&mut h, s.as_bytes());
    h
}

fn fnv_mix_bytes(hash: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *hash ^= u64::from(b);
        *hash = hash.wrapping_mul(0x100_0000_01b3);
    }
}

fn fnv_mix_u64(hash: &mut u64, v: u64) {
    fnv_mix_bytes(hash, &v.to_le_bytes());
}
