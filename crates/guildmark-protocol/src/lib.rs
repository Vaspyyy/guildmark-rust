//! Canonical Guildmark Fusion wire protocol carried over Minecraft 26.3
//! `CCustomPayload` / `SCustomPayload` channels.
//!
//! Shared identically between `PunyPumpkin` (authoritative server) and `PunyHorizon`
//! (Vulkan client) via the single canonical `guildmark-rust` repository.

#![forbid(unsafe_code)]

pub mod combat;
pub mod d2_contracts;
pub mod d3_world;
pub mod d4_story;
pub mod d5_sea;
pub mod d6_empire;
pub use combat::*;

use guildmark_world::RegionKind;

/// Wire protocol major version for Phase C+ `guildmark:*` custom payloads.
pub const PROTOCOL_VERSION: u32 = 1;

/// Canonical 2-byte envelope magic (`"GM"`) for versioned Guildmark payloads.
pub const WIRE_MAGIC: u16 = 0x474D;

/// Maximum UTF-8 string length accepted on the wire to prevent OOM denial-of-service.
const MAX_WIRE_STRING_LEN: usize = 4096;

/// Maximum registry sync entries accepted in a single payload.
const MAX_REGISTRY_ENTRIES: usize = 65_536;

// ── Canonical `guildmark:*` Custom Payload Channels ──────────────────────────────────────────────

/// Handshake (`protocol_version`, crate rev, compatibility gate).
pub const CHANNEL_HELLO: &str = "guildmark:hello";
/// Persistent namespaced `guildmark:*` ID tables + `registry_hash`.
pub const CHANNEL_REGISTRY_SYNC: &str = "guildmark:registry_sync";
/// Initial chronicle metadata, player RPG stats, discovered regions, era/wonders.
pub const CHANNEL_BOOTSTRAP: &str = "guildmark:bootstrap";
/// Combat intent, hit confirms, posture/stamina bars, i-frames (Phase D+).
pub const CHANNEL_COMBAT: &str = "guildmark:combat";
/// Quest ledger, bounties, and discovery notifications (Phase D+).
pub const CHANNEL_QUEST: &str = "guildmark:quest";
/// NPC conversation trees & choices (Phase D+).
pub const CHANNEL_DIALOGUE: &str = "guildmark:dialogue";
/// Parchment map fog-of-war tiles & markers (Phase D+).
pub const CHANNEL_WORLD_MAP: &str = "guildmark:world_map";
/// Settlement buildings, hauling routes, market prices, Era V wonders (Phase D+).
pub const CHANNEL_SETTLEMENT: &str = "guildmark:settlement";
/// Region transitions, fog tint overrides, orchestral music triggers, spatial SFX cues.
pub const CHANNEL_AUDIO_ATMO: &str = "guildmark:audio_atmo";
/// Sidecar TTI ping/pong, Solo pause control, Co-Op peer state, clean shutdown warnings.
pub const CHANNEL_SESSION: &str = "guildmark:session";
/// Walled Capitals, Lairs, Field Bosses, Factions, Companions, Parties & Hollow Crown Story (Slice D4).
pub const CHANNEL_STORY: &str = "guildmark:story";
/// Constructible/sailable Ships, Outer Sea Archipelagos, Cooking, Seasons & Abyss/Aether (Slice D5).
pub const CHANNEL_SEA: &str = "guildmark:sea";
/// 5-Era Living Empire, Realms, Vassals, Dynasties, Wars & Era V World-Wonders (Slice D6).
pub const CHANNEL_EMPIRE: &str = "guildmark:empire";

/// All 13 canonical Guildmark channels.
pub const ALL_CHANNELS: [&str; 13] = [
    CHANNEL_HELLO,
    CHANNEL_REGISTRY_SYNC,
    CHANNEL_BOOTSTRAP,
    CHANNEL_COMBAT,
    CHANNEL_QUEST,
    CHANNEL_DIALOGUE,
    CHANNEL_WORLD_MAP,
    CHANNEL_SETTLEMENT,
    CHANNEL_AUDIO_ATMO,
    CHANNEL_SESSION,
    CHANNEL_STORY,
    CHANNEL_SEA,
    CHANNEL_EMPIRE,
];

/// Binary wire decoding error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WireError {
    Truncated,
    InvalidMagic(u16),
    UnsupportedVersion(u32),
    InvalidTag(u8),
    InvalidUtf8,
    LimitExceeded(&'static str),
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Truncated => write!(f, "truncated guildmark wire payload"),
            Self::InvalidMagic(m) => write!(f, "invalid guildmark wire magic 0x{m:04x}"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported guildmark wire version {v}"),
            Self::InvalidTag(t) => write!(f, "invalid guildmark message tag {t}"),
            Self::InvalidUtf8 => write!(f, "invalid UTF-8 in guildmark wire string"),
            Self::LimitExceeded(what) => write!(f, "guildmark wire limit exceeded: {what}"),
        }
    }
}

impl std::error::Error for WireError {}

// ── Binary cursor helpers ────────────────────────────────────────────────────────────────────────

pub(crate) struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    pub(crate) fn with_header(cap: usize) -> Self {
        let mut buf = Vec::with_capacity(cap + 6);
        buf.extend_from_slice(&WIRE_MAGIC.to_le_bytes());
        buf.extend_from_slice(&PROTOCOL_VERSION.to_le_bytes());
        Self { buf }
    }

    pub(crate) fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    pub(crate) fn bool(&mut self, v: bool) {
        self.buf.push(u8::from(v));
    }

    pub(crate) fn u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn f32(&mut self, v: f32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn str(&mut self, s: &str) {
        let bytes = s.as_bytes();
        let len = bytes.len().min(MAX_WIRE_STRING_LEN) as u16;
        self.u16(len);
        self.buf.extend_from_slice(&bytes[..len as usize]);
    }

    pub(crate) fn opt_str(&mut self, s: Option<&str>) {
        match s {
            Some(v) => {
                self.bool(true);
                self.str(v);
            }
            None => self.bool(false),
        }
    }

    pub(crate) fn into_vec(self) -> Vec<u8> {
        self.buf
    }
}

pub(crate) struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn with_header(data: &'a [u8]) -> Result<Self, WireError> {
        let mut r = Self { data, pos: 0 };
        let magic = r.u16()?;
        if magic != WIRE_MAGIC {
            return Err(WireError::InvalidMagic(magic));
        }
        let ver = r.u32()?;
        if ver != PROTOCOL_VERSION {
            return Err(WireError::UnsupportedVersion(ver));
        }
        Ok(r)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], WireError> {
        let end = self.pos.checked_add(n).ok_or(WireError::Truncated)?;
        if end > self.data.len() {
            return Err(WireError::Truncated);
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    pub(crate) fn u8(&mut self) -> Result<u8, WireError> {
        Ok(self.take(1)?[0])
    }

    pub(crate) fn bool(&mut self) -> Result<bool, WireError> {
        Ok(self.u8()? != 0)
    }

    pub(crate) fn u16(&mut self) -> Result<u16, WireError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    pub(crate) fn i32(&mut self) -> Result<i32, WireError> {
        let b = self.take(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub(crate) fn u32(&mut self) -> Result<u32, WireError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub(crate) fn u64(&mut self) -> Result<u64, WireError> {
        let b = self.take(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    pub(crate) fn i64(&mut self) -> Result<i64, WireError> {
        let b = self.take(8)?;
        Ok(i64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    pub(crate) fn f32(&mut self) -> Result<f32, WireError> {
        let b = self.take(4)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub(crate) fn str(&mut self) -> Result<String, WireError> {
        let len = self.u16()? as usize;
        if len > MAX_WIRE_STRING_LEN {
            return Err(WireError::LimitExceeded("string"));
        }
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(ToOwned::to_owned)
            .map_err(|_| WireError::InvalidUtf8)
    }

    pub(crate) fn opt_str(&mut self) -> Result<Option<String>, WireError> {
        if self.bool()? {
            Ok(Some(self.str()?))
        } else {
            Ok(None)
        }
    }
}

fn region_kind_from_u8(v: u8) -> Result<RegionKind, WireError> {
    RegionKind::ALL
        .get(v as usize)
        .copied()
        .ok_or(WireError::InvalidTag(v))
}

// ── 1. `guildmark:hello` ─────────────────────────────────────────────────────────────────────────

/// Bidirectional protocol & crate-rev compatibility handshake (`guildmark:hello`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelloPayload {
    pub protocol_version: u32,
    pub crate_rev: String,
    pub world_seed: i64,
    pub worldgen_version: u32,
    pub assets_fingerprint: u64,
    pub compatible: bool,
    pub reject_reason: String,
}

impl HelloPayload {
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::with_header(64 + self.crate_rev.len() + self.reject_reason.len());
        w.u32(self.protocol_version);
        w.str(&self.crate_rev);
        w.i64(self.world_seed);
        w.u32(self.worldgen_version);
        w.u64(self.assets_fingerprint);
        w.bool(self.compatible);
        w.str(&self.reject_reason);
        w.into_vec()
    }

    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        Ok(Self {
            protocol_version: r.u32()?,
            crate_rev: r.str()?,
            world_seed: r.i64()?,
            worldgen_version: r.u32()?,
            assets_fingerprint: r.u64()?,
            compatible: r.bool()?,
            reject_reason: r.str()?,
        })
    }
}

// ── 2. `guildmark:registry_sync` ─────────────────────────────────────────────────────────────────

/// Namespace table kind persisted in `<world>/guildmark/chronicle.sqlite::registry_id_map`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum RegistryKind {
    Block = 1,
    Item = 2,
    Entity = 3,
    Region = 4,
    Sound = 5,
    BlockEntity = 6,
}

impl RegistryKind {
    pub const ALL: [Self; 6] = [
        Self::Block,
        Self::Item,
        Self::Entity,
        Self::Region,
        Self::Sound,
        Self::BlockEntity,
    ];

    #[inline]
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::Item => "item",
            Self::Entity => "entity",
            Self::Region => "region",
            Self::Sound => "sound",
            Self::BlockEntity => "block_entity",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "block" => Some(Self::Block),
            "item" => Some(Self::Item),
            "entity" => Some(Self::Entity),
            "region" => Some(Self::Region),
            "sound" => Some(Self::Sound),
            "block_entity" => Some(Self::BlockEntity),
            _ => None,
        }
    }

    fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Block),
            2 => Ok(Self::Item),
            3 => Ok(Self::Entity),
            4 => Ok(Self::Region),
            5 => Ok(Self::Sound),
            6 => Ok(Self::BlockEntity),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// One persistent namespaced key -> append-only per-world numeric ID entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegistryWireEntry {
    pub kind: RegistryKind,
    pub numeric_id: u32,
    pub key: String,
    pub retired: bool,
    pub alias_target: Option<String>,
}

/// Authoritative per-world registry synchronization sent on login (`guildmark:registry_sync`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegistrySyncS2C {
    pub registry_hash: u64,
    pub schema_version: u32,
    pub entries: Vec<RegistryWireEntry>,
}

impl RegistrySyncS2C {
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::with_header(24 + self.entries.len() * 32);
        w.u64(self.registry_hash);
        w.u32(self.schema_version);
        w.u32(self.entries.len().min(MAX_REGISTRY_ENTRIES) as u32);
        for e in self.entries.iter().take(MAX_REGISTRY_ENTRIES) {
            w.u8(e.kind as u8);
            w.u32(e.numeric_id);
            w.str(&e.key);
            w.bool(e.retired);
            w.opt_str(e.alias_target.as_deref());
        }
        w.into_vec()
    }

    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        let registry_hash = r.u64()?;
        let schema_version = r.u32()?;
        let count = r.u32()? as usize;
        if count > MAX_REGISTRY_ENTRIES {
            return Err(WireError::LimitExceeded("registry_entries"));
        }
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let kind = RegistryKind::from_u8(r.u8()?)?;
            let numeric_id = r.u32()?;
            let key = r.str()?;
            let retired = r.bool()?;
            let alias_target = r.opt_str()?;
            entries.push(RegistryWireEntry {
                kind,
                numeric_id,
                key,
                retired,
                alias_target,
            });
        }
        Ok(Self {
            registry_hash,
            schema_version,
            entries,
        })
    }
}

// ── 3. `guildmark:bootstrap` ─────────────────────────────────────────────────────────────────────

/// Initial RPG world & player snapshot sent right after `registry_sync` (`guildmark:bootstrap`).
#[derive(Clone, Debug, PartialEq)]
pub struct BootstrapS2C {
    pub chronicle_id: String,
    pub world_era: u8,
    pub built_wonders_mask: u64,
    pub current_region_id: i64,
    pub current_region_kind: RegionKind,
    pub current_region_name: String,
    pub player_rank: u16,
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
    pub discovered_regions_mask: u32,
}

impl BootstrapS2C {
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::with_header(128);
        w.str(&self.chronicle_id);
        w.u8(self.world_era);
        w.u64(self.built_wonders_mask);
        w.i64(self.current_region_id);
        w.u8(self.current_region_kind as u8);
        w.str(&self.current_region_name);
        w.u16(self.player_rank);
        w.u64(self.xp);
        w.i64(self.guild_marks);
        w.f32(self.hp);
        w.f32(self.max_hp);
        w.f32(self.focus);
        w.f32(self.max_focus);
        w.f32(self.stamina);
        w.f32(self.max_stamina);
        w.u8(self.flask_charges);
        w.u8(self.max_flask_charges);
        w.u32(self.discovered_regions_mask);
        w.into_vec()
    }

    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        Ok(Self {
            chronicle_id: r.str()?,
            world_era: r.u8()?,
            built_wonders_mask: r.u64()?,
            current_region_id: r.i64()?,
            current_region_kind: region_kind_from_u8(r.u8()?)?,
            current_region_name: r.str()?,
            player_rank: r.u16()?,
            xp: r.u64()?,
            guild_marks: r.i64()?,
            hp: r.f32()?,
            max_hp: r.f32()?,
            focus: r.f32()?,
            max_focus: r.f32()?,
            stamina: r.f32()?,
            max_stamina: r.f32()?,
            flask_charges: r.u8()?,
            max_flask_charges: r.u8()?,
            discovered_regions_mask: r.u32()?,
        })
    }
}

// ── 4. `guildmark:audio_atmo` ────────────────────────────────────────────────────────────────────

/// Server-to-client atmospheric, region-transition, music, and spatial SFX directive.
#[derive(Clone, Debug, PartialEq)]
pub enum AudioAtmoS2C {
    RegionEntered {
        region_id: i64,
        kind: RegionKind,
        name: String,
        subtitle: String,
        fog_color: u32,
        fog_tint: f32,
        fog_end: f32,
        music_key: Option<String>,
        first_discovery: bool,
    },
    PlayCue {
        sound_event: String,
        volume: f32,
        pitch: f32,
        pos: Option<[f32; 3]>,
    },
    MusicOverride {
        music_key: Option<String>,
        fade_seconds: f32,
    },
}

impl AudioAtmoS2C {
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::with_header(96);
        match self {
            Self::RegionEntered {
                region_id,
                kind,
                name,
                subtitle,
                fog_color,
                fog_tint,
                fog_end,
                music_key,
                first_discovery,
            } => {
                w.u8(1);
                w.i64(*region_id);
                w.u8(*kind as u8);
                w.str(name);
                w.str(subtitle);
                w.u32(*fog_color);
                w.f32(*fog_tint);
                w.f32(*fog_end);
                w.opt_str(music_key.as_deref());
                w.bool(*first_discovery);
            }
            Self::PlayCue {
                sound_event,
                volume,
                pitch,
                pos,
            } => {
                w.u8(2);
                w.str(sound_event);
                w.f32(*volume);
                w.f32(*pitch);
                match pos {
                    Some([x, y, z]) => {
                        w.bool(true);
                        w.f32(*x);
                        w.f32(*y);
                        w.f32(*z);
                    }
                    None => w.bool(false),
                }
            }
            Self::MusicOverride {
                music_key,
                fade_seconds,
            } => {
                w.u8(3);
                w.opt_str(music_key.as_deref());
                w.f32(*fade_seconds);
            }
        }
        w.into_vec()
    }

    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        match r.u8()? {
            1 => Ok(Self::RegionEntered {
                region_id: r.i64()?,
                kind: region_kind_from_u8(r.u8()?)?,
                name: r.str()?,
                subtitle: r.str()?,
                fog_color: r.u32()?,
                fog_tint: r.f32()?,
                fog_end: r.f32()?,
                music_key: r.opt_str()?,
                first_discovery: r.bool()?,
            }),
            2 => {
                let sound_event = r.str()?;
                let volume = r.f32()?;
                let pitch = r.f32()?;
                let pos = if r.bool()? {
                    Some([r.f32()?, r.f32()?, r.f32()?])
                } else {
                    None
                };
                Ok(Self::PlayCue {
                    sound_event,
                    volume,
                    pitch,
                    pos,
                })
            }
            3 => Ok(Self::MusicOverride {
                music_key: r.opt_str()?,
                fade_seconds: r.f32()?,
            }),
            tag => Err(WireError::InvalidTag(tag)),
        }
    }
}

// ── 5. `guildmark:session` (100% Phase B TTI ping/pong compatible) ───────────────────────────────

/// Session lifecycle & TTI RTT probe messages carried on `guildmark:session`.
///
/// Tags `1` (`TtiPing`) and `2` (`TtiPong`) preserve the exact 9-byte Phase B wire layout
/// (`[tag: u8, nonce: u64 LE]`) so `tools/bench_tti.py` and existing clients remain compatible.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionMessage {
    /// Client -> Server TTI interactivity probe (`[1, nonce_le]`).
    TtiPing(u64),
    /// Server -> Client TTI interactivity echo (`[2, nonce_le]`).
    TtiPong(u64),
    /// Client -> Server Solo pause toggle (`[3, paused: u8]`).
    SetPaused(bool),
    /// Server -> Client active session state (`[4, paused, solo, player_count_le]`).
    SessionState {
        paused: bool,
        solo: bool,
        player_count: u16,
    },
    /// Server -> Client graceful host shutdown warning (`[5, len_le, utf8...]`).
    ShutdownNotice(String),
}

impl SessionMessage {
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::TtiPing(nonce) => {
                let mut out = Vec::with_capacity(9);
                out.push(1);
                out.extend_from_slice(&nonce.to_le_bytes());
                out
            }
            Self::TtiPong(nonce) => {
                let mut out = Vec::with_capacity(9);
                out.push(2);
                out.extend_from_slice(&nonce.to_le_bytes());
                out
            }
            Self::SetPaused(paused) => vec![3, u8::from(*paused)],
            Self::SessionState {
                paused,
                solo,
                player_count,
            } => {
                let mut out = Vec::with_capacity(5);
                out.push(4);
                out.push(u8::from(*paused));
                out.push(u8::from(*solo));
                out.extend_from_slice(&player_count.to_le_bytes());
                out
            }
            Self::ShutdownNotice(reason) => {
                let bytes = reason.as_bytes();
                let len = bytes.len().min(MAX_WIRE_STRING_LEN) as u16;
                let mut out = Vec::with_capacity(3 + len as usize);
                out.push(5);
                out.extend_from_slice(&len.to_le_bytes());
                out.extend_from_slice(&bytes[..len as usize]);
                out
            }
        }
    }

    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let Some(&tag) = data.first() else {
            return Err(WireError::Truncated);
        };
        match tag {
            1 => {
                if data.len() < 9 {
                    return Err(WireError::Truncated);
                }
                let mut b = [0u8; 8];
                b.copy_from_slice(&data[1..9]);
                Ok(Self::TtiPing(u64::from_le_bytes(b)))
            }
            2 => {
                if data.len() < 9 {
                    return Err(WireError::Truncated);
                }
                let mut b = [0u8; 8];
                b.copy_from_slice(&data[1..9]);
                Ok(Self::TtiPong(u64::from_le_bytes(b)))
            }
            3 => {
                if data.len() < 2 {
                    return Err(WireError::Truncated);
                }
                Ok(Self::SetPaused(data[1] != 0))
            }
            4 => {
                if data.len() < 5 {
                    return Err(WireError::Truncated);
                }
                let player_count = u16::from_le_bytes([data[3], data[4]]);
                Ok(Self::SessionState {
                    paused: data[1] != 0,
                    solo: data[2] != 0,
                    player_count,
                })
            }
            5 => {
                if data.len() < 3 {
                    return Err(WireError::Truncated);
                }
                let len = u16::from_le_bytes([data[1], data[2]]) as usize;
                if len > MAX_WIRE_STRING_LEN {
                    return Err(WireError::LimitExceeded("shutdown_notice"));
                }
                if data.len() < 3 + len {
                    return Err(WireError::Truncated);
                }
                let s = std::str::from_utf8(&data[3..3 + len])
                    .map(ToOwned::to_owned)
                    .map_err(|_| WireError::InvalidUtf8)?;
                Ok(Self::ShutdownNotice(s))
            }
            other => Err(WireError::InvalidTag(other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_hello_registry_bootstrap_atmo_session() {
        let hello = HelloPayload {
            protocol_version: PROTOCOL_VERSION,
            crate_rev: "deadbeef".into(),
            world_seed: 42_4242,
            worldgen_version: 2,
            assets_fingerprint: 0x1234_5678_9ABC_DEF0,
            compatible: true,
            reject_reason: String::new(),
        };
        assert_eq!(HelloPayload::decode(&hello.encode()), Ok(hello));

        let sync = RegistrySyncS2C {
            registry_hash: 0xCAFE_BABE_DEAD_BEEF,
            schema_version: 1,
            entries: vec![
                RegistryWireEntry {
                    kind: RegistryKind::Block,
                    numeric_id: 65_536,
                    key: "guildmark:wardfire".into(),
                    retired: false,
                    alias_target: None,
                },
                RegistryWireEntry {
                    kind: RegistryKind::Item,
                    numeric_id: 65_537,
                    key: "guildmark:old_blade".into(),
                    retired: true,
                    alias_target: Some("guildmark:iron_greatsword".into()),
                },
            ],
        };
        assert_eq!(RegistrySyncS2C::decode(&sync.encode()), Ok(sync));

        let boot = BootstrapS2C {
            chronicle_id: "chronicle-01".into(),
            world_era: 1,
            built_wonders_mask: 0x05,
            current_region_id: 99,
            current_region_kind: RegionKind::Heartland,
            current_region_name: "Ambervale".into(),
            player_rank: 2,
            xp: 1250,
            guild_marks: 420,
            hp: 20.0,
            max_hp: 20.0,
            focus: 100.0,
            max_focus: 100.0,
            stamina: 100.0,
            max_stamina: 100.0,
            flask_charges: 3,
            max_flask_charges: 4,
            discovered_regions_mask: 0b11,
        };
        assert_eq!(BootstrapS2C::decode(&boot.encode()), Ok(boot));

        let atmo = AudioAtmoS2C::RegionEntered {
            region_id: 777,
            kind: RegionKind::Marsh,
            name: "The Drowned Fens".into(),
            subtitle: "Rotting Marsh".into(),
            fog_color: RegionKind::Marsh.fog_color(),
            fog_tint: RegionKind::Marsh.fog_tint(),
            fog_end: RegionKind::Marsh.fog_end(),
            music_key: Some("music.region.marsh".into()),
            first_discovery: true,
        };
        assert_eq!(AudioAtmoS2C::decode(&atmo.encode()), Ok(atmo));

        let ping = SessionMessage::TtiPing(0x0102_0304_0506_0708);
        let ping_bytes = ping.encode();
        assert_eq!(ping_bytes.len(), 9);
        assert_eq!(ping_bytes[0], 1);
        assert_eq!(SessionMessage::decode(&ping_bytes), Ok(ping));

        let pause = SessionMessage::SetPaused(true);
        assert_eq!(SessionMessage::decode(&pause.encode()), Ok(pause));

        let state = SessionMessage::SessionState {
            paused: false,
            solo: true,
            player_count: 1,
        };
        assert_eq!(SessionMessage::decode(&state.encode()), Ok(state));
    }

    #[test]
    fn rejects_corrupt_header() {
        assert_eq!(
            HelloPayload::decode(&[0x00, 0x00, 1, 0, 0, 0]),
            Err(WireError::InvalidMagic(0))
        );
        assert_eq!(
            HelloPayload::decode(&[0x4D, 0x47, 99, 0, 0, 0]),
            Err(WireError::UnsupportedVersion(99))
        );
        assert_eq!(SessionMessage::decode(&[]), Err(WireError::Truncated));
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn roundtrip_slice_d1_combat_messages_and_weapon_table() {
        assert_eq!(WeaponClass::ALL.len(), 7);
        for class in WeaponClass::ALL {
            let p = class.profile();
            assert_ne!(p.lights, []);
            assert_eq!(class.next_light(None), p.lights[0]);
            for spec_id in p.lights {
                let spec = spec_id.spec();
                assert_eq!(spec.id, *spec_id);
                assert_eq!(spec.weapon_class, Some(class));
                assert_ne!(spec.hits, []);
            }
            assert!(p.heavy.spec().charge_max > 0);
            assert!(p.skill.spec().focus > 0.0);
        }

        assert_eq!(WeaponClass::from_item_key("minecraft:iron_sword"), Some(WeaponClass::StraightSword));
        assert_eq!(WeaponClass::from_item_key("guildmark:warden_greatsword"), Some(WeaponClass::Greatsword));
        assert_eq!(WeaponClass::from_item_key("guildmark:silver_dagger"), Some(WeaponClass::Dagger));
        assert_eq!(WeaponClass::from_item_key("minecraft:mace"), Some(WeaponClass::Hammer));
        assert_eq!(WeaponClass::from_item_key("minecraft:trident"), Some(WeaponClass::Spear));
        assert_eq!(WeaponClass::from_item_key("minecraft:diamond_pickaxe"), None);

        let c2s_msgs = [
            CombatC2S::StartMove {
                move_id: MoveId::Roll,
                seq: 7,
                flags: MOVE_FLAG_MOVING,
                yaw_deg: 135.5,
            },
            CombatC2S::ReleaseCharge {
                seq: 8,
                charge_ticks: 18,
            },
            CombatC2S::Strike {
                seq: 8,
                window: 0,
                targets: vec![42, 99],
            },
            CombatC2S::DrinkFlask,
            CombatC2S::WardfireInteract {
                x: 120,
                y: 84,
                z: -48,
                action: WardfireAction::Kindle,
            },
            CombatC2S::ToggleLockOn {
                target_entity_id: Some(42),
            },
            CombatC2S::SetGuard {
                guarding: true,
                yaw_deg: -90.0,
            },
        ];
        for msg in c2s_msgs {
            assert_eq!(CombatC2S::decode(&msg.encode()), Ok(msg));
        }

        let s2c_msgs = [
            CombatS2C::Vitals {
                stamina: 82.0,
                max_stamina: 100.0,
                focus: 38.5,
                max_focus: 40.0,
                flask_charges: 3,
                max_flask_charges: 3,
                flask_owned: true,
                guild_marks: 125,
                flags: VITALS_IN_COMBAT | VITALS_GUARD_COUNTER,
                ack_seq: 9,
            },
            CombatS2C::MoveEvent {
                entity_id: 1,
                move_id: MoveId::Riposte,
                seq: 10,
                status: MoveStatus::Override,
                extra: 0,
                critical_target: Some(42),
            },
            CombatS2C::StaggerEvent {
                entity_id: 42,
                ticks: 50,
                kind: StaggerKind::Broken,
            },
            CombatS2C::WardfireEvent {
                kind: WardfireEventKind::Kindled,
                x: 120,
                y: 84,
                z: -48,
                name: "Ambervale Wardfire".into(),
                can_wait: true,
                message: "Wardfire Kindled — Warden's Flask Granted".into(),
                kindled_list: vec![WardfireSummary {
                    x: 120,
                    y: 84,
                    z: -48,
                    name: "Ambervale Wardfire".into(),
                }],
            },
            CombatS2C::PurseEvent {
                kind: PurseEventKind::Dropped,
                amount: 250,
                forfeited_amount: 40,
                pos: Some([120, 84, -48]),
            },
        ];
        for msg in s2c_msgs {
            assert_eq!(CombatS2C::decode(&msg.encode()), Ok(msg));
        }
    }
}
