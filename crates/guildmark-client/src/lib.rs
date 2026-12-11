//! Canonical Guildmark Fusion client runtime (`guildmark-client`) hosted inside `PunyHorizon`.
//!
//! Wires together:
//! - O(1) synced persistent registry lookup (`guildmark:registry_sync`)
//! - Initial RPG HUD bars & player progression state (`guildmark:bootstrap`)
//! - Smooth `~2.5 s` luminance-preserving regional fog interpolation (`guildmark:audio_atmo`)
//! - Calligraphic Region Entry Banner (`RegionTitle.kt` parity)
//! - Equal-power `~3.0 s` regional orchestral music crossfader backed by zero-conversion `guildmark-assets`

#![forbid(unsafe_code)]

pub mod atmosphere;
pub mod hud;
pub mod music;
pub mod registry;

use std::path::Path;
use std::sync::Arc;

use guildmark_assets::{AssetError, GuildmarkAssets};
use guildmark_protocol::{
    AudioAtmoS2C, BootstrapS2C, HelloPayload, PROTOCOL_VERSION, RegistrySyncS2C, SessionMessage,
    WireError,
};
use guildmark_world::region_subtitle;

use crate::atmosphere::FogAtmosphereState;
use crate::hud::{RegionBannerFrame, RegionBannerState, RpgHudState};
use crate::music::{DEFAULT_CROSSFADE_SECS, MusicController};
use crate::registry::ClientRegistry;

/// High-level client event returned when a `guildmark:*` packet is applied, useful for logging & E2E hooks.
#[derive(Clone, Debug, PartialEq)]
pub enum ClientEvent {
    HelloAccepted {
        protocol_version: u32,
        crate_rev: String,
        world_seed: i64,
    },
    HelloRejected {
        reason: String,
    },
    RegistrySynced {
        registry_hash: u64,
        entries: usize,
        schema_version: u32,
    },
    Bootstrapped {
        chronicle_id: String,
        region_name: String,
        region_id_str: &'static str,
    },
    RegionTransition {
        region_id: i64,
        region_id_str: &'static str,
        name: String,
        fog_color: u32,
        music_key: Option<String>,
        first_discovery: bool,
    },
    CuePlayed {
        sound_event: String,
        resolved_ogg: Option<String>,
    },
    SessionUpdated {
        paused: bool,
        solo: bool,
        player_count: u16,
    },
    ShutdownWarning(String),
}

/// Complete client-side Guildmark Fusion state owned by `PunyHorizon`'s `Game`.
pub struct GuildmarkClientState {
    pub assets: Option<Arc<GuildmarkAssets>>,
    pub registry: ClientRegistry,
    pub atmosphere: FogAtmosphereState,
    pub banner: RegionBannerState,
    pub hud: RpgHudState,
    pub music: MusicController,
    pub protocol_accepted: bool,
    pub server_crate_rev: Option<String>,
    pub solo_paused: bool,
    pub solo_session: bool,
    pub online_players: u16,
}

impl Default for GuildmarkClientState {
    fn default() -> Self {
        Self::new(None)
    }
}

impl GuildmarkClientState {
    /// Creates a fresh client state, optionally attaching an already-indexed `GuildmarkAssets` corpus.
    #[must_use]
    pub fn new(assets: Option<Arc<GuildmarkAssets>>) -> Self {
        Self {
            assets,
            registry: ClientRegistry::default(),
            atmosphere: FogAtmosphereState::default(),
            banner: RegionBannerState::default(),
            hud: RpgHudState::default(),
            music: MusicController::new(),
            protocol_accepted: false,
            server_crate_rev: None,
            solo_paused: false,
            solo_session: true,
            online_players: 1,
        }
    }

    /// Convenience helper: auto-discovers and indexes the zero-conversion Guildmark asset corpus.
    pub fn discover_and_attach_assets(
        &mut self,
        cli_override: Option<&Path>,
        cache_dir: Option<&Path>,
    ) -> Result<bool, AssetError> {
        let Some(root) = GuildmarkAssets::discover_root(cli_override) else {
            return Ok(false);
        };
        let loaded = GuildmarkAssets::open(root, cache_dir)?;
        self.assets = Some(Arc::new(loaded));
        Ok(true)
    }

    /// Resets session-bound state when disconnecting from a server (retains indexed asset corpus).
    pub fn reset_session(&mut self) {
        self.registry = ClientRegistry::default();
        self.atmosphere = FogAtmosphereState::default();
        self.banner = RegionBannerState::default();
        self.hud = RpgHudState::default();
        self.music.request_track(None, 1.0, self.assets.as_ref());
        self.protocol_accepted = false;
        self.server_crate_rev = None;
        self.solo_paused = false;
    }

    /// Advances smooth fog interpolation, HUD meters, Region Entry Banner, and music crossfade.
    pub fn tick(&mut self, dt_secs: f32) {
        self.atmosphere.tick(dt_secs);
        self.banner.tick(dt_secs);
        self.hud.tick(dt_secs);
        self.music.tick(dt_secs);
    }

    /// Active Region Entry Banner frame to draw, if visible.
    #[inline]
    #[must_use]
    pub fn active_banner(&self) -> Option<RegionBannerFrame> {
        self.banner.current_frame()
    }

    /// Processes a `guildmark:hello` server payload.
    pub fn handle_hello(&mut self, bytes: &[u8]) -> Result<ClientEvent, WireError> {
        let hello = HelloPayload::decode(bytes)?;
        if !hello.compatible || hello.protocol_version != PROTOCOL_VERSION {
            self.protocol_accepted = false;
            let reason = if hello.reject_reason.is_empty() {
                format!(
                    "protocol mismatch: server v{}, client v{PROTOCOL_VERSION}",
                    hello.protocol_version
                )
            } else {
                hello.reject_reason
            };
            return Ok(ClientEvent::HelloRejected { reason });
        }
        self.protocol_accepted = true;
        self.server_crate_rev = Some(hello.crate_rev.clone());
        Ok(ClientEvent::HelloAccepted {
            protocol_version: hello.protocol_version,
            crate_rev: hello.crate_rev,
            world_seed: hello.world_seed,
        })
    }

    /// Processes a `guildmark:registry_sync` server payload.
    pub fn handle_registry_sync(&mut self, bytes: &[u8]) -> Result<ClientEvent, WireError> {
        let sync = RegistrySyncS2C::decode(bytes)?;
        let hash = sync.registry_hash;
        let schema_version = sync.schema_version;
        let entries = sync.entries.len();
        self.registry.apply_sync(sync);
        Ok(ClientEvent::RegistrySynced {
            registry_hash: hash,
            entries,
            schema_version,
        })
    }

    /// Processes a `guildmark:bootstrap` server payload.
    pub fn handle_bootstrap(&mut self, bytes: &[u8]) -> Result<ClientEvent, WireError> {
        let boot = BootstrapS2C::decode(bytes)?;
        let kind = boot.current_region_kind;

        self.hud.active = true;
        self.hud.chronicle_id.clone_from(&boot.chronicle_id);
        self.hud.world_era = boot.world_era;
        self.hud.built_wonders_mask = boot.built_wonders_mask;
        self.hud.player_rank = boot.player_rank;
        self.hud.xp = boot.xp;
        self.hud.guild_marks = boot.guild_marks;
        self.hud.health.set(boot.hp, boot.max_hp);
        self.hud.health.shown = boot.hp;
        self.hud.health.trail = boot.hp;
        self.hud.focus.set(boot.focus, boot.max_focus);
        self.hud.focus.shown = boot.focus;
        self.hud.focus.trail = boot.focus;
        self.hud.stamina.set(boot.stamina, boot.max_stamina);
        self.hud.stamina.shown = boot.stamina;
        self.hud.stamina.trail = boot.stamina;
        self.hud.flask_charges = boot.flask_charges;
        self.hud.max_flask_charges = boot.max_flask_charges;
        self.hud.current_region_kind = kind;
        self.hud.current_region_name.clone_from(&boot.current_region_name);
        region_subtitle(kind).clone_into(&mut self.hud.current_region_subtitle);
        self.hud.discovered_regions_mask = boot.discovered_regions_mask;

        self.atmosphere.set_target(
            kind,
            kind.fog_color(),
            kind.fog_tint(),
            kind.fog_end(),
            true,
        );

        Ok(ClientEvent::Bootstrapped {
            chronicle_id: boot.chronicle_id,
            region_name: boot.current_region_name,
            region_id_str: kind.id(),
        })
    }

    /// Processes a `guildmark:audio_atmo` server payload.
    pub fn handle_audio_atmo(&mut self, bytes: &[u8]) -> Result<ClientEvent, WireError> {
        match AudioAtmoS2C::decode(bytes)? {
            AudioAtmoS2C::RegionEntered {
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
                self.hud.active = true;
                self.hud.current_region_kind = kind;
                self.hud.current_region_name.clone_from(&name);
                self.hud.current_region_subtitle.clone_from(&subtitle);
                if let Some(bit) = 1u32.checked_shl(u32::from(kind as u8)) {
                    self.hud.discovered_regions_mask |= bit;
                }

                self.atmosphere
                    .set_target(kind, fog_color, fog_tint, fog_end, false);

                let showed_banner =
                    self.banner
                        .announce(region_id, kind, &name, &subtitle, first_discovery);
                if showed_banner && first_discovery {
                    let _ = self.music.play_cue("ui.discover", 0.75, self.assets.as_ref());
                }

                self.music.request_track(
                    music_key.as_deref(),
                    DEFAULT_CROSSFADE_SECS,
                    self.assets.as_ref(),
                );

                Ok(ClientEvent::RegionTransition {
                    region_id,
                    region_id_str: kind.id(),
                    name,
                    fog_color,
                    music_key,
                    first_discovery,
                })
            }
            AudioAtmoS2C::PlayCue {
                sound_event,
                volume,
                ..
            } => {
                let resolved_ogg = self
                    .music
                    .play_cue(&sound_event, volume, self.assets.as_ref());
                Ok(ClientEvent::CuePlayed {
                    sound_event,
                    resolved_ogg,
                })
            }
            AudioAtmoS2C::MusicOverride {
                music_key,
                fade_seconds,
            } => {
                self.music.request_track(
                    music_key.as_deref(),
                    fade_seconds,
                    self.assets.as_ref(),
                );
                Ok(ClientEvent::CuePlayed {
                    sound_event: music_key.unwrap_or_else(|| "silence".into()),
                    resolved_ogg: self.music.resolved_ogg_path.clone(),
                })
            }
        }
    }

    /// Processes non-TTI `guildmark:session` control messages.
    pub fn handle_session(&mut self, bytes: &[u8]) -> Result<Option<ClientEvent>, WireError> {
        match SessionMessage::decode(bytes)? {
            SessionMessage::SessionState {
                paused,
                solo,
                player_count,
            } => {
                self.solo_paused = paused;
                self.solo_session = solo;
                self.online_players = player_count;
                Ok(Some(ClientEvent::SessionUpdated {
                    paused,
                    solo,
                    player_count,
                }))
            }
            SessionMessage::ShutdownNotice(reason) => Ok(Some(ClientEvent::ShutdownWarning(reason))),
            SessionMessage::TtiPing(_) | SessionMessage::TtiPong(_) | SessionMessage::SetPaused(_) => {
                Ok(None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use guildmark_protocol::{RegistryKind, RegistryWireEntry};
    use guildmark_world::RegionKind;

    #[test]
    fn smooth_fog_transition_banner_and_equal_power_music_crossfade() {
        let mut client = GuildmarkClientState::default();
        let _ = client.discover_and_attach_assets(None, None);

        // 1. Sync registry (including a retired tombstone).
        let sync = RegistrySyncS2C {
            registry_hash: 0xABCD_EF01,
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
                    kind: RegistryKind::Block,
                    numeric_id: 65_537,
                    key: "guildmark:old_block".into(),
                    retired: true,
                    alias_target: None,
                },
            ],
        };
        let ev = client.handle_registry_sync(&sync.encode());
        assert!(matches!(ev, Ok(ClientEvent::RegistrySynced { entries: 2, .. })));
        assert_eq!(
            client
                .registry
                .lookup_id(RegistryKind::Block, 65_536)
                .map(|e| e.effective_key.as_str()),
            Some("guildmark:wardfire")
        );
        assert_eq!(
            client
                .registry
                .lookup_id(RegistryKind::Block, 65_537)
                .map(|e| e.effective_key.as_str()),
            Some("guildmark:placeholder_block")
        );

        // 2. Bootstrap in Heartland.
        let boot = BootstrapS2C {
            chronicle_id: "c1".into(),
            world_era: 1,
            built_wonders_mask: 0,
            current_region_id: 10,
            current_region_kind: RegionKind::Heartland,
            current_region_name: "Ambervale".into(),
            player_rank: 1,
            xp: 0,
            guild_marks: 50,
            hp: 20.0,
            max_hp: 20.0,
            focus: 100.0,
            max_focus: 100.0,
            stamina: 100.0,
            max_stamina: 100.0,
            flask_charges: 4,
            max_flask_charges: 4,
            discovered_regions_mask: 1,
        };
        assert!(client.handle_bootstrap(&boot.encode()).is_ok());

        // 3. Cross into Marsh -> verify banner, 2.5s fog tint convergence toward 0x5F6B3C, and 3.0s music crossfade.
        let marsh = AudioAtmoS2C::RegionEntered {
            region_id: 22,
            kind: RegionKind::Marsh,
            name: "The Drowned Fens".into(),
            subtitle: "Rotting Marsh".into(),
            fog_color: RegionKind::Marsh.fog_color(),
            fog_tint: RegionKind::Marsh.fog_tint(),
            fog_end: RegionKind::Marsh.fog_end(),
            music_key: Some("music.region.marsh".into()),
            first_discovery: true,
        };
        assert!(client.handle_audio_atmo(&marsh.encode()).is_ok());
        assert_eq!(
            client.music.active_track.as_deref(),
            Some("music.region.marsh")
        );

        // Tick 1.5s -> banner is visible at full alpha, music crossfade is halfway with constant power.
        for _ in 0..30 {
            client.tick(0.05);
        }
        let banner = client.active_banner();
        assert!(banner.is_some());
        if let Some(b) = banner {
            assert_eq!(b.title, "The Drowned Fens");
            assert_eq!(b.new_region_label, Some("NEW REGION DISCOVERED"));
            assert!(b.alpha > 0.9);
        }
        let (prev_g, active_g) = client.music.equal_power_gains();
        assert!((prev_g * prev_g + active_g * active_g - 1.0).abs() < 1e-4);

        // Tick another 2.0s (total 3.5s) -> fog converged toward Marsh green-gold & haze closed toward 150 blocks.
        for _ in 0..40 {
            client.tick(0.05);
        }
        let (tinted_rgb, tinted_end) = client
            .atmosphere
            .apply_to_atmospheric_fog([0.75, 0.85, 1.0], 512.0);
        // Marsh green channel dominates blue compared to sky blue [0.75, 0.85, 1.0].
        assert!(tinted_rgb[1] > tinted_rgb[2], "expected marsh green-gold tint, got {tinted_rgb:?}");
        assert!(tinted_end < 200.0, "expected marsh fog_end near 150, got {tinted_end}");
    }
}
