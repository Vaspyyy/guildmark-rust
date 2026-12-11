//! Zero-conversion indexed lazy loader for the 241 MB Guildmark asset & data corpus
//! (`src/main/resources/{assets,data}/guildmark/`).
//!
//! No audio re-encoding, texture re-authoring, or animation conversion is performed:
//! - Indexes all `.ogg` sounds (`6,668`), `.png` textures (`1,098`) + `.mcmeta`, keyframe
//!   animation `.json` clips (`480`), blockstates/items/models/particles, and `data/guildmark/`
//!   JSON tables into a fast cached index (`guildmark_assets.idx`).
//! - Lazily parses `sounds.json`, `lang/en_us.json`, textures, and keyframe animation tracks
//!   only when first requested so Cold and Warm boots remain well within TTI budgets.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::UNIX_EPOCH;

/// Environment variable overriding the Guildmark `src/main/resources` corpus directory.
pub const ENV_ASSETS_DIR: &str = "GUILDMARK_ASSETS_DIR";

/// Default dev corpus path on this workstation.
pub const DEFAULT_DEV_ASSETS_DIR: &str = "/home/ransom/Projekte/Guildmark/src/main/resources";

/// Errors returned by [`GuildmarkAssets`].
#[derive(Debug)]
pub enum AssetError {
    NotFound(String),
    Io(std::io::Error),
    Json(serde_json::Error),
    InvalidRoot(PathBuf),
}

impl std::fmt::Display for AssetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound(p) => write!(f, "guildmark asset not found: {p}"),
            Self::Io(e) => write!(f, "guildmark asset I/O error: {e}"),
            Self::Json(e) => write!(f, "guildmark asset JSON error: {e}"),
            Self::InvalidRoot(p) => {
                write!(
                    f,
                    "invalid guildmark resources root (missing assets/guildmark): {}",
                    p.display()
                )
            }
        }
    }
}

impl std::error::Error for AssetError {}

impl From<std::io::Error> for AssetError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for AssetError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

/// Fast fingerprint for cache validation without hashing 241 MB of audio on every launch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorpusFingerprint {
    pub total_files: u64,
    pub total_bytes: u64,
    pub newest_mtime_secs: u64,
    pub digest: u64,
}

/// Summary statistics of the indexed Guildmark corpus.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetIndexStats {
    pub sound_oggs: usize,
    pub textures_png: usize,
    pub textures_mcmeta: usize,
    pub animations: usize,
    pub blockstates: usize,
    pub item_defs: usize,
    pub models: usize,
    pub particles: usize,
    pub data_files: usize,
}

/// Serializable on-disk path index (`guildmark_assets.idx`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AssetIndex {
    pub version: u32,
    pub root: String,
    pub fingerprint: CorpusFingerprint,
    pub stats: AssetIndexStats,
    /// Relative paths under `assets/guildmark/` (POSIX `/` separators).
    pub assets: Vec<String>,
    /// Relative paths under `data/guildmark/` (POSIX `/` separators).
    pub data: Vec<String>,
}

const INDEX_VERSION: u32 = 1;

/// One parsed sound variant from `assets/guildmark/sounds.json`.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundVariant {
    /// Resource name (e.g. `"guildmark:music/region/marsh"`).
    pub name: String,
    /// Relative path under `assets/guildmark/sounds/` (e.g. `"music/region/marsh.ogg"`).
    pub rel_ogg_path: String,
    pub stream: bool,
    pub volume: f32,
    pub pitch: f32,
    pub weight: u32,
}

/// Parsed sound event from `assets/guildmark/sounds.json`.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundEventDef {
    pub subtitle: Option<String>,
    pub sounds: Vec<SoundVariant>,
}

/// Parsed Guildmark keyframe bone track (`assets/guildmark/animations/<family>/<clip>.json`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoneTrack {
    /// Flattened XYZW quaternions (`[x, y, z, w]` per sample frame).
    pub rot: Vec<[f32; 4]>,
    /// Optional XYZ translations (`[x, y, z]` per sample frame).
    pub pos: Vec<[f32; 3]>,
    /// Optional XYZ scales (`[x, y, z]` per sample frame).
    pub scale: Vec<[f32; 3]>,
}

/// Parsed Guildmark keyframe animation clip (`480` clips across 13 entity/weapon families).
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationClip {
    pub length_ticks: f32,
    pub rate: f32,
    pub blend_in: f32,
    pub blend_out: f32,
    pub bones: BTreeMap<String, BoneTrack>,
}

impl AnimationClip {
    /// Samples bone `bone_name`'s interpolated quaternion rotation at `tick` (wrapping or clamping).
    #[must_use]
    pub fn sample_bone_rot(&self, bone_name: &str, tick: f32, looping: bool) -> Option<[f32; 4]> {
        let track = self.bones.get(bone_name)?;
        if track.rot.is_empty() {
            return None;
        }
        let samples = track.rot.len();
        if samples == 1 {
            return Some(track.rot[0]);
        }
        let max_idx = (samples - 1) as f32;
        let sample_pos = if looping && self.length_ticks > 0.0 {
            (tick.rem_euclid(self.length_ticks) * self.rate.max(0.01)).min(max_idx)
        } else {
            (tick.max(0.0) * self.rate.max(0.01)).clamp(0.0, max_idx)
        };
        let i0 = (sample_pos.floor() as usize).min(samples - 1);
        let i1 = (i0 + 1).min(samples - 1);
        let frac = sample_pos - i0 as f32;
        Some(nlerp_quat(track.rot[i0], track.rot[i1], frac))
    }
}

fn nlerp_quat(a: [f32; 4], mut b: [f32; 4], t: f32) -> [f32; 4] {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    if dot < 0.0 {
        b = [-b[0], -b[1], -b[2], -b[3]];
    }
    let out = [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ];
    let len = (out[0] * out[0] + out[1] * out[1] + out[2] * out[2] + out[3] * out[3]).sqrt();
    if len > 1e-6 {
        [out[0] / len, out[1] / len, out[2] / len, out[3] / len]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

/// Zero-conversion handle to Guildmark's `assets/guildmark/` and `data/guildmark/` corpus.
pub struct GuildmarkAssets {
    root: PathBuf,
    index: AssetIndex,
    sounds_cache: RwLock<Option<BTreeMap<String, SoundEventDef>>>,
    lang_cache: RwLock<Option<BTreeMap<String, String>>>,
    anim_cache: RwLock<BTreeMap<String, AnimationClip>>,
}

impl GuildmarkAssets {
    /// Auto-discovers the Guildmark resources root from CLI override, env var, or known dev paths.
    #[must_use]
    pub fn discover_root(cli_override: Option<&Path>) -> Option<PathBuf> {
        if let Some(p) = cli_override
            && is_valid_resources_root(p)
        {
            return Some(p.to_path_buf());
        }
        if let Ok(env_val) = std::env::var(ENV_ASSETS_DIR) {
            let p = PathBuf::from(env_val);
            if is_valid_resources_root(&p) {
                return Some(p);
            }
        }
        let candidates = [
            PathBuf::from("assets/guildmark_resources"),
            PathBuf::from("../Guildmark/src/main/resources"),
            PathBuf::from(DEFAULT_DEV_ASSETS_DIR),
        ];
        candidates.into_iter().find(|p| is_valid_resources_root(p))
    }

    /// Opens the Guildmark resources directory, loading or refreshing `guildmark_assets.idx`.
    pub fn open(root: impl AsRef<Path>, cache_dir: Option<&Path>) -> Result<Self, AssetError> {
        let root = root.as_ref().to_path_buf();
        if !is_valid_resources_root(&root) {
            return Err(AssetError::InvalidRoot(root));
        }

        let cache_file = cache_dir.map(|d| d.join("guildmark_assets.idx"));
        let current_fp = compute_quick_fingerprint(&root)?;

        let index = if let Some(ref cf) = cache_file
            && let Ok(bytes) = fs::read(cf)
            && let Ok(cached) = serde_json::from_slice::<AssetIndex>(&bytes)
            && cached.version == INDEX_VERSION
            && cached.fingerprint == current_fp
        {
            cached
        } else {
            let built = build_index(&root, current_fp)?;
            if let Some(ref cf) = cache_file {
                if let Some(parent) = cf.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if let Ok(json) = serde_json::to_vec(&built) {
                    let tmp = cf.with_extension("idx.tmp");
                    if fs::write(&tmp, &json).is_ok() {
                        let _ = fs::rename(&tmp, cf);
                    }
                }
            }
            built
        };

        Ok(Self {
            root,
            index,
            sounds_cache: RwLock::new(None),
            lang_cache: RwLock::new(None),
            anim_cache: RwLock::new(BTreeMap::new()),
        })
    }

    /// Root `src/main/resources` directory path.
    #[inline]
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Indexed corpus summary statistics.
    #[inline]
    #[must_use]
    pub fn stats(&self) -> &AssetIndexStats {
        &self.index.stats
    }

    /// Fast 64-bit corpus fingerprint for wire handshake & cache validation.
    #[inline]
    #[must_use]
    pub const fn fingerprint(&self) -> CorpusFingerprint {
        self.index.fingerprint
    }

    /// All indexed asset paths relative to `assets/guildmark/`.
    #[inline]
    #[must_use]
    pub fn asset_paths(&self) -> &[String] {
        &self.index.assets
    }

    /// All indexed data paths relative to `data/guildmark/`.
    #[inline]
    #[must_use]
    pub fn data_paths(&self) -> &[String] {
        &self.index.data
    }

    /// Checks whether a relative asset exists under `assets/guildmark/`.
    #[must_use]
    pub fn has_asset(&self, rel: &str) -> bool {
        self.index.assets.binary_search_by(|p| p.as_str().cmp(rel)).is_ok()
    }

    /// Resolves an absolute path under `assets/guildmark/<rel>`.
    #[must_use]
    pub fn asset_path(&self, rel: &str) -> PathBuf {
        self.root.join("assets").join("guildmark").join(rel)
    }

    /// Resolves an absolute path under `data/guildmark/<rel>`.
    #[must_use]
    pub fn data_path(&self, rel: &str) -> PathBuf {
        self.root.join("data").join("guildmark").join(rel)
    }

    /// Reads raw PNG bytes for a texture relative to `assets/guildmark/textures/`
    /// (e.g. `"gui/sprites/hud/bar_frame.png"`).
    pub fn read_texture_bytes(&self, rel_texture: &str) -> Result<Vec<u8>, AssetError> {
        let trimmed = rel_texture.trim_start_matches('/');
        let rel = if trimmed.starts_with("textures/") {
            trimmed.to_owned()
        } else {
            format!("textures/{trimmed}")
        };
        let path = self.asset_path(&rel);
        if !path.is_file() {
            return Err(AssetError::NotFound(rel));
        }
        Ok(fs::read(path)?)
    }

    /// Reads and parses a JSON file from `data/guildmark/<rel>`.
    pub fn read_data_json(&self, rel_data: &str) -> Result<serde_json::Value, AssetError> {
        let path = self.data_path(rel_data);
        if !path.is_file() {
            return Err(AssetError::NotFound(rel_data.to_owned()));
        }
        let bytes = fs::read(path)?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    /// Lazily loads `assets/guildmark/sounds.json` and resolves a sound event (e.g. `"music.region.marsh"`
    /// or `"guildmark:ui.discover"`) to its OGG file path on disk.
    pub fn resolve_sound_ogg(&self, event_key: &str, variant_idx: usize) -> Result<PathBuf, AssetError> {
        let clean = event_key.strip_prefix("guildmark:").unwrap_or(event_key);
        self.ensure_sounds_loaded()?;
        let guard = self
            .sounds_cache
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let map = guard
            .as_ref()
            .ok_or_else(|| AssetError::NotFound("sounds.json".into()))?;
        let def = map
            .get(clean)
            .ok_or_else(|| AssetError::NotFound(format!("sound event {clean}")))?;
        if def.sounds.is_empty() {
            return Err(AssetError::NotFound(format!("empty sound event {clean}")));
        }
        let chosen = &def.sounds[variant_idx % def.sounds.len()];
        let full = self
            .root
            .join("assets")
            .join("guildmark")
            .join("sounds")
            .join(&chosen.rel_ogg_path);
        if !full.is_file() {
            return Err(AssetError::NotFound(chosen.rel_ogg_path.clone()));
        }
        Ok(full)
    }

    /// Returns the number of registered sound events in `sounds.json` (loads lazily).
    pub fn sound_event_count(&self) -> Result<usize, AssetError> {
        self.ensure_sounds_loaded()?;
        let guard = self
            .sounds_cache
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(guard.as_ref().map_or(0, BTreeMap::len))
    }

    /// Lazily loads `assets/guildmark/lang/en_us.json` and looks up a translation key.
    pub fn translate(&self, key: &str) -> Result<Option<String>, AssetError> {
        self.ensure_lang_loaded()?;
        let guard = self
            .lang_cache
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(guard.as_ref().and_then(|m| m.get(key).cloned()))
    }

    /// Returns total translation keys in `lang/en_us.json` (loads lazily).
    pub fn lang_entry_count(&self) -> Result<usize, AssetError> {
        self.ensure_lang_loaded()?;
        let guard = self
            .lang_cache
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(guard.as_ref().map_or(0, BTreeMap::len))
    }

    /// Lazily loads and caches a Guildmark keyframe animation clip (e.g. `"player/idle"` or
    /// `"animations/player/idle.json"`).
    pub fn load_animation(&self, name: &str) -> Result<AnimationClip, AssetError> {
        let key = normalize_anim_rel(name);
        if let Some(cached) = self
            .anim_cache
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
            .cloned()
        {
            return Ok(cached);
        }
        let path = self.asset_path(&key);
        if !path.is_file() {
            return Err(AssetError::NotFound(key));
        }
        let bytes = fs::read(path)?;
        let clip = parse_animation_clip(&bytes)?;
        self.anim_cache
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key, clip.clone());
        Ok(clip)
    }

    fn ensure_sounds_loaded(&self) -> Result<(), AssetError> {
        if self
            .sounds_cache
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
        {
            return Ok(());
        }
        let path = self.asset_path("sounds.json");
        let bytes = fs::read(path)?;
        let parsed = parse_sounds_json(&bytes)?;
        let mut guard = self
            .sounds_cache
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Some(parsed);
        Ok(())
    }

    fn ensure_lang_loaded(&self) -> Result<(), AssetError> {
        if self
            .lang_cache
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
        {
            return Ok(());
        }
        let path = self.asset_path("lang/en_us.json");
        let bytes = fs::read(path)?;
        let parsed: BTreeMap<String, String> = serde_json::from_slice(&bytes)?;
        let mut guard = self
            .lang_cache
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Some(parsed);
        Ok(())
    }
}

fn is_valid_resources_root(path: &Path) -> bool {
    path.join("assets").join("guildmark").is_dir()
}

fn has_ext(path: &str, ext: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

fn normalize_anim_rel(name: &str) -> String {
    let trimmed = name.trim_start_matches('/');
    let with_prefix = if trimmed.starts_with("animations/") {
        trimmed.to_owned()
    } else {
        format!("animations/{trimmed}")
    };
    if has_ext(&with_prefix, "json") {
        with_prefix
    } else {
        format!("{with_prefix}.json")
    }
}

fn compute_quick_fingerprint(root: &Path) -> Result<CorpusFingerprint, AssetError> {
    let mut total_files = 0u64;
    let mut total_bytes = 0u64;
    let mut newest_mtime_secs = 0u64;
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;

    for sub in ["assets/guildmark", "data/guildmark"] {
        let dir = root.join(sub);
        if dir.is_dir() {
            walk_stats(&dir, &mut total_files, &mut total_bytes, &mut newest_mtime_secs, &mut hash)?;
        }
    }

    Ok(CorpusFingerprint {
        total_files,
        total_bytes,
        newest_mtime_secs,
        digest: hash,
    })
}

fn walk_stats(
    dir: &Path,
    total_files: &mut u64,
    total_bytes: &mut u64,
    newest_mtime_secs: &mut u64,
    hash: &mut u64,
) -> Result<(), AssetError> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let ft = entry.file_type()?;
        if ft.is_dir() {
            walk_stats(&entry.path(), total_files, total_bytes, newest_mtime_secs, hash)?;
        } else if ft.is_file() {
            let meta = entry.metadata()?;
            let len = meta.len();
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            *total_files += 1;
            *total_bytes += len;
            *newest_mtime_secs = (*newest_mtime_secs).max(mtime);
            for b in entry.file_name().to_string_lossy().as_bytes() {
                *hash ^= u64::from(*b);
                *hash = hash.wrapping_mul(0x100_0000_01b3);
            }
            *hash ^= len;
            *hash = hash.wrapping_mul(0x100_0000_01b3);
        }
    }
    Ok(())
}

fn build_index(root: &Path, fingerprint: CorpusFingerprint) -> Result<AssetIndex, AssetError> {
    let mut assets = Vec::new();
    let mut data = Vec::new();
    let mut stats = AssetIndexStats::default();

    let assets_root = root.join("assets").join("guildmark");
    if assets_root.is_dir() {
        collect_rel_paths(&assets_root, &assets_root, &mut assets)?;
    }
    let data_root = root.join("data").join("guildmark");
    if data_root.is_dir() {
        collect_rel_paths(&data_root, &data_root, &mut data)?;
    }

    assets.sort();
    data.sort();

    for rel in &assets {
        if rel.starts_with("sounds/") && has_ext(rel, "ogg") {
            stats.sound_oggs += 1;
        } else if rel.starts_with("textures/") && has_ext(rel, "png") {
            stats.textures_png += 1;
        } else if rel.starts_with("textures/") && has_ext(rel, "mcmeta") {
            stats.textures_mcmeta += 1;
        } else if rel.starts_with("animations/") && has_ext(rel, "json") {
            stats.animations += 1;
        } else if rel.starts_with("blockstates/") && has_ext(rel, "json") {
            stats.blockstates += 1;
        } else if rel.starts_with("items/") && has_ext(rel, "json") {
            stats.item_defs += 1;
        } else if rel.starts_with("models/") && has_ext(rel, "json") {
            stats.models += 1;
        } else if rel.starts_with("particles/") && has_ext(rel, "json") {
            stats.particles += 1;
        }
    }
    stats.data_files = data.len();

    Ok(AssetIndex {
        version: INDEX_VERSION,
        root: root.to_string_lossy().into_owned(),
        fingerprint,
        stats,
        assets,
        data,
    })
}

fn collect_rel_paths(base: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), AssetError> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let ft = entry.file_type()?;
        if ft.is_dir() {
            collect_rel_paths(base, &path, out)?;
        } else if ft.is_file()
            && let Ok(rel) = path.strip_prefix(base)
        {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct RawSoundEvent {
    subtitle: Option<String>,
    #[serde(default)]
    sounds: Vec<RawSoundEntry>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawSoundEntry {
    Simple(String),
    Detailed {
        name: String,
        #[serde(default)]
        stream: bool,
        #[serde(default = "default_one")]
        volume: f32,
        #[serde(default = "default_one")]
        pitch: f32,
        #[serde(default = "default_weight")]
        weight: u32,
    },
}

const fn default_one() -> f32 {
    1.0
}

const fn default_weight() -> u32 {
    1
}

fn parse_sounds_json(bytes: &[u8]) -> Result<BTreeMap<String, SoundEventDef>, AssetError> {
    let raw: BTreeMap<String, RawSoundEvent> = serde_json::from_slice(bytes)?;
    let mut out = BTreeMap::new();
    for (event_key, ev) in raw {
        let mut variants = Vec::with_capacity(ev.sounds.len());
        for s in ev.sounds {
            let (name, stream, volume, pitch, weight) = match s {
                RawSoundEntry::Simple(n) => (n, false, 1.0, 1.0, 1),
                RawSoundEntry::Detailed {
                    name,
                    stream,
                    volume,
                    pitch,
                    weight,
                } => (name, stream, volume, pitch, weight),
            };
            let rel = name
                .strip_prefix("guildmark:")
                .unwrap_or(&name)
                .to_owned()
                + ".ogg";
            variants.push(SoundVariant {
                name,
                rel_ogg_path: rel,
                stream,
                volume,
                pitch,
                weight,
            });
        }
        out.insert(
            event_key,
            SoundEventDef {
                subtitle: ev.subtitle,
                sounds: variants,
            },
        );
    }
    Ok(out)
}

#[derive(Deserialize)]
struct RawAnimationClip {
    length: f32,
    #[serde(default = "default_one")]
    rate: f32,
    #[serde(default)]
    blend_in: f32,
    #[serde(default)]
    blend_out: f32,
    #[serde(default)]
    bones: BTreeMap<String, RawBoneTrack>,
}

#[derive(Deserialize)]
struct RawBoneTrack {
    #[serde(default)]
    rot: Vec<f32>,
    #[serde(default)]
    pos: Vec<f32>,
    #[serde(default)]
    scale: Vec<f32>,
}

fn parse_animation_clip(bytes: &[u8]) -> Result<AnimationClip, AssetError> {
    let raw: RawAnimationClip = serde_json::from_slice(bytes)?;
    let mut bones = BTreeMap::new();
    for (name, track) in raw.bones {
        let rot = track.rot.as_chunks::<4>().0.to_vec();
        let pos = track.pos.as_chunks::<3>().0.to_vec();
        let scale = track.scale.as_chunks::<3>().0.to_vec();
        bones.insert(name, BoneTrack { rot, pos, scale });
    }
    Ok(AnimationClip {
        length_ticks: raw.length,
        rate: raw.rate,
        blend_in: raw.blend_in,
        blend_out: raw.blend_out,
        bones,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_full_guildmark_corpus_zero_conversion() {
        let Some(root) = GuildmarkAssets::discover_root(None) else {
            return;
        };
        let tmp = std::env::temp_dir().join(format!(
            "guildmark_assets_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);

        let Ok(assets) = GuildmarkAssets::open(&root, Some(&tmp)) else {
            assert!(GuildmarkAssets::open(&root, Some(&tmp)).is_ok());
            return;
        };
        let stats = assets.stats();
        assert!(stats.sound_oggs >= 6000, "expected >=6000 OGGs, got {}", stats.sound_oggs);
        assert!(stats.textures_png >= 1000, "expected >=1000 PNGs, got {}", stats.textures_png);
        assert!(stats.animations >= 450, "expected >=450 animations, got {}", stats.animations);
        assert!(stats.blockstates >= 80, "expected >=80 blockstates, got {}", stats.blockstates);
        assert!(stats.item_defs >= 150, "expected >=150 items, got {}", stats.item_defs);
        assert!(stats.data_files >= 350, "expected >=350 data files, got {}", stats.data_files);

        // Verify cached index reloads cleanly.
        assert!(tmp.join("guildmark_assets.idx").is_file());
        let assets2 = GuildmarkAssets::open(&root, Some(&tmp));
        assert!(assets2.is_ok());
        if let Ok(a2) = assets2 {
            assert_eq!(a2.fingerprint(), assets.fingerprint());
        }

        // Verify music & UI sound resolution directly to OGG files.
        let marsh_ogg = assets.resolve_sound_ogg("music.region.marsh", 0);
        assert!(marsh_ogg.is_ok(), "marsh music OGG missing: {marsh_ogg:?}");
        let ui_discover = assets.resolve_sound_ogg("ui.discover", 0);
        assert!(ui_discover.is_ok(), "ui.discover OGG missing: {ui_discover:?}");

        // Verify texture lazy read.
        let bar_frame = assets.read_texture_bytes("gui/sprites/hud/bar_frame.png");
        assert!(bar_frame.as_ref().is_ok_and(|b| b.len() > 32 && &b[0..4] == b"\x89PNG"));

        // Verify en_us.json translation lazy read.
        assert!(assets.lang_entry_count().unwrap_or(0) > 1000);

        // Verify keyframe animation clip parsing & sampling.
        let first_anim = assets
            .asset_paths()
            .iter()
            .find(|p| p.starts_with("animations/") && has_ext(p, "json"))
            .cloned();
        assert!(first_anim.is_some());
        if let Some(rel) = first_anim {
            let clip_res = assets.load_animation(&rel);
            assert!(clip_res.is_ok(), "anim parse failed for {rel}: {clip_res:?}");
            if let Ok(clip) = clip_res {
                assert!(clip.length_ticks > 0.0);
                assert!(!clip.bones.is_empty());
                if let Some(bone) = clip.bones.keys().next() {
                    assert!(clip.sample_bone_rot(bone, 5.5, true).is_some());
                }
            }
        }

        let _ = fs::remove_dir_all(&tmp);
    }
}
