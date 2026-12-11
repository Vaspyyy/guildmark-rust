//! Immutable worldgen versioning and `punypumpkin:continental_lod` wire codec (v2 & v3).

/// Standard Java play `custom_payload` channel sent by `PunyPumpkin` on Overworld login.
pub const CONTINENTAL_LOD_CHANNEL: &str = "punypumpkin:continental_lod";

/// Legacy v2 handshake wire version (17 bytes, implies [`WorldgenVersion::V1`]).
pub const HANDSHAKE_VERSION_V2: u8 = 2;

/// Guildmark Fusion v3 handshake wire version (38 bytes, carries explicit [`WorldgenVersion`],
/// preset hash, world era, and built Era V wonders bitmask).
pub const HANDSHAKE_VERSION_V3: u8 = 3;

/// Exact byte length of a v3 [`ContinentalLodHandshake`] payload.
pub const HANDSHAKE_V3_LEN: usize = 38;

/// Immutable world generation pipeline version pinned per Chronicle at world creation.
///
/// Existing Chronicles permanently keep their birth `WorldgenVersion` so future terrain or
/// landmark improvements (`V3+`) can never corrupt or create cliff seams in existing saves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum WorldgenVersion {
    /// Frozen baseline pure-Rust `ReTerraForged` 0.0.36 Titanic 1,024-tall Overworld.
    V1 = 1,
    /// Guildmark Fusion terrain: `ReTerraForged` 0.0.36 + warped radial progression rings,
    /// 14 `RegionKind`s, deterministic Capital/Village/Road/Wardfire/Wonder site flattening,
    /// and far-LOD landmark silhouettes.
    V2 = 2,
}

impl WorldgenVersion {
    /// Default version used when forging a brand-new Chronicle.
    pub const LATEST: Self = Self::V2;

    /// Converts a persisted `u32` worldgen version into a supported [`WorldgenVersion`].
    #[inline]
    #[must_use]
    pub const fn from_u32(raw: u32) -> Option<Self> {
        match raw {
            1 => Some(Self::V1),
            2 => Some(Self::V2),
            _ => None,
        }
    }

    /// Returns the numeric wire/persistence representation.
    #[inline]
    #[must_use]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }

    /// Deterministic fingerprint of `(worldgen_version, min_y, height, preset)` used to verify
    /// server and client agree on the exact terrain parameters at login.
    #[inline]
    #[must_use]
    pub const fn preset_hash(self, min_y: i32, height: i32) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let parts = [
            self.as_u32() as u64,
            min_y as u32 as u64,
            height as u32 as u64,
            0x474d_574f_524c_4433, // "GMWORLD3" (V2 continental spacing & architecture polish)
        ];
        let mut i = 0;
        while i < parts.len() {
            h ^= parts[i];
            h = h.wrapping_mul(0x0100_0000_01b3);
            i += 1;
        }
        h
    }
}

/// Decoded `punypumpkin:continental_lod` handshake shared between `PunyPumpkin` and `PunyHorizon`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContinentalLodHandshake {
    /// Immutable worldgen algorithm version pinned by this Chronicle.
    pub worldgen_version: WorldgenVersion,
    /// 64-bit world seed.
    pub seed: u64,
    /// Overworld minimum block Y (`-64` for Titanic 1,024-tall).
    pub min_y: i32,
    /// Overworld total block height (`1024` for Titanic 1,024-tall).
    pub height: i32,
    /// Deterministic fingerprint of `worldgen_version` + terrain preset parameters.
    pub preset_hash: u64,
    /// Active Chronicle Era (`1..=5`, where Era 5 unlocks World-Wonders).
    pub world_era: u8,
    /// 64-bit mask of constructed Era V World-Wonders rendered on far-LOD horizons.
    pub built_wonders_mask: u64,
}

impl ContinentalLodHandshake {
    /// Constructs a v3 handshake with computed `preset_hash`.
    #[must_use]
    pub const fn new(
        worldgen_version: WorldgenVersion,
        seed: u64,
        min_y: i32,
        height: i32,
        world_era: u8,
        built_wonders_mask: u64,
    ) -> Self {
        Self {
            worldgen_version,
            seed,
            min_y,
            height,
            preset_hash: worldgen_version.preset_hash(min_y, height),
            world_era,
            built_wonders_mask,
        }
    }

    /// Encodes the handshake into the canonical 38-byte v3 wire payload.
    #[must_use]
    pub fn encode_v3(&self) -> [u8; HANDSHAKE_V3_LEN] {
        let mut out = [0u8; HANDSHAKE_V3_LEN];
        out[0] = HANDSHAKE_VERSION_V3;
        out[1..5].copy_from_slice(&self.worldgen_version.as_u32().to_le_bytes());
        out[5..13].copy_from_slice(&self.seed.to_le_bytes());
        out[13..17].copy_from_slice(&self.min_y.to_le_bytes());
        out[17..21].copy_from_slice(&self.height.to_le_bytes());
        out[21..29].copy_from_slice(&self.preset_hash.to_le_bytes());
        out[29] = self.world_era;
        out[30..38].copy_from_slice(&self.built_wonders_mask.to_le_bytes());
        out
    }

    /// Decodes either a v3 (38-byte) or backwards-compatible v2 (17-byte) handshake payload.
    #[must_use]
    pub fn decode(data: &[u8]) -> Option<Self> {
        let &wire_ver = data.first()?;
        match wire_ver {
            HANDSHAKE_VERSION_V3 => {
                if data.len() < HANDSHAKE_V3_LEN {
                    return None;
                }
                let raw_wg = u32::from_le_bytes(data[1..5].try_into().ok()?);
                let worldgen_version = WorldgenVersion::from_u32(raw_wg)?;
                let seed = u64::from_le_bytes(data[5..13].try_into().ok()?);
                let min_y = i32::from_le_bytes(data[13..17].try_into().ok()?);
                let height = i32::from_le_bytes(data[17..21].try_into().ok()?);
                let preset_hash = u64::from_le_bytes(data[21..29].try_into().ok()?);
                let world_era = data[29];
                let built_wonders_mask = u64::from_le_bytes(data[30..38].try_into().ok()?);
                Some(Self {
                    worldgen_version,
                    seed,
                    min_y,
                    height,
                    preset_hash,
                    world_era,
                    built_wonders_mask,
                })
            }
            HANDSHAKE_VERSION_V2 => {
                if data.len() < 17 {
                    return None;
                }
                let seed = u64::from_le_bytes(data[1..9].try_into().ok()?);
                let min_y = i32::from_le_bytes(data[9..13].try_into().ok()?);
                let height = i32::from_le_bytes(data[13..17].try_into().ok()?);
                Some(Self::new(WorldgenVersion::V1, seed, min_y, height, 1, 0))
            }
            _ => None,
        }
    }
}
