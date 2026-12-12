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
pub mod combat;
pub mod d2_contracts;
pub mod d3_world;
pub mod d4_story;
pub mod d5_sea;
pub mod d6_empire;
pub mod hud;
pub mod music;
pub mod registry;

use std::path::Path;
use std::sync::Arc;

use guildmark_assets::{AssetError, GuildmarkAssets};
use guildmark_protocol::d2_contracts::{QuestS2C, WorldMapS2C};
use guildmark_protocol::d3_world::{DialogueS2C, SettlementS2C};
use guildmark_protocol::d4_story::StoryS2C;
use guildmark_protocol::d5_sea::SeaS2C;
use guildmark_protocol::d6_empire::EmpireS2C;
use guildmark_protocol::{
    AudioAtmoS2C, BootstrapS2C, CombatS2C, HelloPayload, PROTOCOL_VERSION, RegistrySyncS2C,
    SessionMessage, WireError,
};
use guildmark_world::region_subtitle;

use crate::atmosphere::FogAtmosphereState;
use crate::combat::CombatClientState;
use crate::d2_contracts::ContractsAndMapClientState;
use crate::d3_world::LivingWorldClientState;
use crate::d4_story::StoryAndBossClientState;
use crate::d5_sea::SeaAndSeasonClientState;
use crate::d6_empire::EmpireClientState;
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
    CombatUpdated {
        summary: String,
        sfx_cue: Option<String>,
    },
    QuestUpdated {
        summary: String,
        sfx_cue: Option<String>,
    },
    WorldMapUpdated {
        summary: String,
        sfx_cue: Option<String>,
    },
    DialogueUpdated {
        summary: String,
        sfx_cue: Option<String>,
    },
    SettlementUpdated {
        summary: String,
        sfx_cue: Option<String>,
    },
    StoryUpdated {
        summary: String,
        sfx_cue: Option<String>,
        music_key: Option<String>,
    },
    SeaUpdated {
        summary: String,
        sfx_cue: Option<String>,
    },
    EmpireUpdated {
        summary: String,
        sfx_cue: Option<String>,
        lod_refresh: Option<(u8, u64)>,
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
    pub combat: CombatClientState,
    pub contracts: ContractsAndMapClientState,
    pub living_world: LivingWorldClientState,
    pub story: StoryAndBossClientState,
    pub sea: SeaAndSeasonClientState,
    pub empire: EmpireClientState,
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
            combat: CombatClientState::default(),
            contracts: ContractsAndMapClientState::new(),
            living_world: LivingWorldClientState::new(),
            story: StoryAndBossClientState::new(),
            sea: SeaAndSeasonClientState::default(),
            empire: EmpireClientState::new(),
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
        self.combat = CombatClientState::default();
        self.contracts = ContractsAndMapClientState::new();
        self.living_world = LivingWorldClientState::new();
        self.story = StoryAndBossClientState::new();
        self.sea = SeaAndSeasonClientState::default();
        self.empire = EmpireClientState::new();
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
        self.combat.tick(dt_secs);
        self.contracts.tick(dt_secs);
        self.living_world.tick(dt_secs);
        for cue in self.living_world.drain_sfx_cues() {
            let _ = self.music.play_cue(&cue, 0.85, self.assets.as_ref());
        }
        self.story.tick(dt_secs);
        self.sea.tick(dt_secs);
        self.empire.tick(dt_secs);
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
        self.empire
            .apply_bootstrap_lod(boot.world_era, boot.built_wonders_mask);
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
        self.hud.flask_owned = boot.flask_charges > 0;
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

    /// Processes an authoritative Slice D1 `guildmark:combat` server payload, updating vitals,
    /// active moves, enemy stagger overlays, Wardfire callouts, Death Purse markers, and playing
    /// the matching Guildmark zero-conversion `.ogg` combat cue.
    pub fn handle_combat(&mut self, bytes: &[u8]) -> Result<ClientEvent, WireError> {
        let msg = CombatS2C::decode(bytes)?;
        if let CombatS2C::Vitals {
            stamina,
            max_stamina,
            focus,
            max_focus,
            flask_charges,
            max_flask_charges,
            flask_owned,
            guild_marks,
            ..
        } = msg
        {
            self.hud.active = true;
            self.hud.stamina.set(stamina, max_stamina);
            self.hud.focus.set(focus, max_focus);
            self.hud.flask_charges = flask_charges;
            self.hud.max_flask_charges = max_flask_charges;
            self.hud.flask_owned = flask_owned;
            self.hud.guild_marks = guild_marks;
        }

        let summary = match &msg {
            CombatS2C::Vitals {
                stamina,
                focus,
                flask_charges,
                max_flask_charges,
                flask_owned,
                guild_marks,
                flags,
                ..
            } => format!(
                "vitals stam={stamina:.1} focus={focus:.1} flask={flask_charges}/{max_flask_charges} owned={flask_owned} marks={guild_marks} flags=0x{flags:02x}"
            ),
            CombatS2C::MoveEvent {
                entity_id,
                move_id,
                seq,
                status,
                ..
            } => format!(
                "move entity={entity_id} id={} seq={seq} status={status:?}",
                move_id.spec().key
            ),
            CombatS2C::StaggerEvent {
                entity_id,
                ticks,
                kind,
            } => format!("stagger entity={entity_id} ticks={ticks} kind={kind:?}"),
            CombatS2C::WardfireEvent {
                kind,
                x,
                y,
                z,
                name,
                ..
            } => format!("wardfire kind={kind:?} pos=({x},{y},{z}) name=\"{name}\""),
            CombatS2C::PurseEvent {
                kind,
                amount,
                forfeited_amount,
                pos,
            } => format!(
                "purse kind={kind:?} amount={amount} forfeited={forfeited_amount} pos={pos:?}"
            ),
        };

        let cue = self.combat.apply_s2c(&msg);
        if let Some(event_name) = cue {
            let _ = self
                .music
                .play_cue(event_name, 0.85, self.assets.as_ref());
        }
        Ok(ClientEvent::CombatUpdated {
            summary,
            sfx_cue: cue.map(ToOwned::to_owned),
        })
    }

    /// Processes an authoritative Slice D2 `guildmark:quest` server payload, updating Guild Rank/XP,
    /// Quest Board offers, active Contract Ledger, Relics, Tales, and ambient lantern cues.
    pub fn handle_quest(&mut self, bytes: &[u8]) -> Result<ClientEvent, WireError> {
        let msg = QuestS2C::decode(bytes)?;
        let summary = match &msg {
            QuestS2C::RankSync(r) => format!(
                "quest rank={:?} lvl={} xp={} marks={}",
                r.rank, r.level, r.xp, r.guild_marks
            ),
            QuestS2C::BoardListings {
                board_name, offers, ..
            } => format!("quest board=\"{board_name}\" offers={}", offers.len()),
            QuestS2C::LedgerSync {
                active,
                relics,
                tales,
                ..
            } => format!(
                "quest ledger active={} relics={} tales={}",
                active.len(),
                relics.len(),
                tales.len()
            ),
            QuestS2C::ContractUpdated { contract, .. } => format!(
                "quest contract={} {}/{}",
                contract.contract_id, contract.progress, contract.required_count
            ),
            QuestS2C::ContractCompleted { payout, .. } => format!(
                "quest completed id={} +{}xp +{}marks",
                payout.contract_id, payout.xp_awarded, payout.marks_awarded
            ),
            QuestS2C::ContractRemoved {
                contract_id,
                status,
                ..
            } => format!("quest removed id={contract_id} status={status:?}"),
            QuestS2C::RelicAwarded { relic, .. } => {
                format!(
                    "quest relic=\"{}\" rarity={:?}",
                    relic.display_name, relic.rarity
                )
            }
            QuestS2C::TaleRecorded { tale, .. } => {
                format!("quest tale=\"{}\" status={:?}", tale.title, tale.status)
            }
            QuestS2C::LampAndAmbience { lamps, ambience } => format!(
                "quest lamps={} ambience={}",
                lamps.len(),
                ambience.as_ref().map_or("none", |a| a.sound_event.as_str())
            ),
            QuestS2C::ActionRejected { message, .. } => format!("quest rejected \"{message}\""),
        };
        let cue = self.contracts.apply_quest_s2c(&msg);
        if let QuestS2C::RankSync(r)
        | QuestS2C::LedgerSync { rank: r, .. }
        | QuestS2C::ContractCompleted { rank: r, .. } = &msg
        {
            self.hud.player_rank = r.level;
            self.hud.xp = r.xp;
            self.hud.guild_marks = r.guild_marks;
        }
        if let Some(ref event_name) = cue {
            let _ = self
                .music
                .play_cue(event_name, 0.85, self.assets.as_ref());
        }
        Ok(ClientEvent::QuestUpdated {
            summary,
            sfx_cue: cue,
        })
    }

    /// Processes an authoritative Slice D2 `guildmark:world_map` server payload, updating shared
    /// watercolour parchment fog-of-war tiles, discovered Regions, and map pins.
    pub fn handle_world_map(&mut self, bytes: &[u8]) -> Result<ClientEvent, WireError> {
        let msg = WorldMapS2C::decode(bytes)?;
        let summary = match &msg {
            WorldMapS2C::FullSync {
                regions,
                fog_tiles,
                pins,
            } => format!(
                "world_map full regions={} tiles={} pins={}",
                regions.len(),
                fog_tiles.len(),
                pins.len()
            ),
            WorldMapS2C::FogRevealed {
                tiles,
                newly_discovered_region,
                ..
            } => format!(
                "world_map revealed tiles={} new_region={}",
                tiles.len(),
                newly_discovered_region
                    .as_ref()
                    .map_or("none", |r| r.name.as_str())
            ),
            WorldMapS2C::PinAdded { pin, .. } => {
                format!("world_map pin_added id={} kind={:?}", pin.pin_id, pin.kind)
            }
            WorldMapS2C::PinRemoved { pin_id } => format!("world_map pin_removed id={pin_id}"),
            WorldMapS2C::PlayerPinsUpdated { players } => {
                format!("world_map player_pins={}", players.len())
            }
        };
        let cue = self.contracts.apply_world_map_s2c(&msg);
        if let Some(ref event_name) = cue {
            let _ = self
                .music
                .play_cue(event_name, 0.85, self.assets.as_ref());
        }
        Ok(ClientEvent::WorldMapUpdated {
            summary,
            sfx_cue: cue,
        })
    }

    /// Processes an authoritative Slice D3 `guildmark:dialogue` server payload, updating
    /// over-the-shoulder voiced NPC conversation state, Co-Op party vote tallies, and playing
    /// verified `.ogg` voice cues.
    pub fn handle_dialogue(&mut self, bytes: &[u8]) -> Result<ClientEvent, WireError> {
        let msg = DialogueS2C::decode(bytes)?;
        let summary = match &msg {
            DialogueS2C::Opened {
                session_id,
                speaker_name,
                observer_mode,
                ..
            } => format!(
                "dialogue opened session={session_id} speaker=\"{speaker_name}\" observer={observer_mode}"
            ),
            DialogueS2C::Say {
                session_id,
                serial,
                lines,
                choices,
                ..
            } => format!(
                "dialogue say session={session_id} serial={serial} lines={} choices={}",
                lines.len(),
                choices.len()
            ),
            DialogueS2C::VoteUpdate {
                session_id,
                serial,
                winning_choice_id,
                ..
            } => format!(
                "dialogue vote session={session_id} serial={serial} winner={winning_choice_id:?}"
            ),
            DialogueS2C::Closed { session_id, reason } => {
                format!("dialogue closed session={session_id} reason=\"{reason}\"")
            }
        };
        let cue = self.living_world.apply_dialogue_s2c(&msg);
        if let Some(ref event_name) = cue {
            let _ = self
                .music
                .play_cue(event_name, 0.85, self.assets.as_ref());
        }
        for extra in self.living_world.drain_sfx_cues() {
            if cue.as_deref() != Some(extra.as_str()) {
                let _ = self.music.play_cue(&extra, 0.85, self.assets.as_ref());
            }
        }
        Ok(ClientEvent::DialogueUpdated {
            summary,
            sfx_cue: cue,
        })
    }

    /// Processes an authoritative Slice D3 `guildmark:settlement` server payload, updating
    /// Village/Market/Trade UI, Coach fast-travel stops, Festivals, Sieges, Caravans, and Homesteads.
    #[allow(clippy::too_many_lines)]
    pub fn handle_settlement(&mut self, bytes: &[u8]) -> Result<ClientEvent, WireError> {
        let msg = SettlementS2C::decode(bytes)?;
        let summary = match &msg {
            SettlementS2C::VillageOverview {
                summary,
                townsfolk,
                coach_stops,
            } => format!(
                "settlement village=\"{}\" pop={} townsfolk={} stops={}",
                summary.name,
                summary.population,
                townsfolk.len(),
                coach_stops.len()
            ),
            SettlementS2C::MarketSnapshot {
                village_name,
                quotes,
                ..
            } => format!("settlement market=\"{village_name}\" goods={}", quotes.len()),
            SettlementS2C::TradeResult {
                good,
                bought,
                quantity,
                accepted,
                ..
            } => format!(
                "settlement trade good={good:?} bought={bought} qty={quantity} accepted={accepted}"
            ),
            SettlementS2C::CoachStops {
                from_village_id,
                stops,
            } => format!("settlement coach_stops from={from_village_id} count={}", stops.len()),
            SettlementS2C::CoachTravelResult {
                accepted,
                dest_name,
                fare_paid,
                ..
            } => format!(
                "settlement coach_travel accepted={accepted} dest=\"{dest_name}\" fare={fare_paid}"
            ),
            SettlementS2C::CoachPartyOffer {
                leader_name,
                dest_name,
                fare_marks,
                ..
            } => format!(
                "settlement coach_offer leader=\"{leader_name}\" dest=\"{dest_name}\" fare={fare_marks}"
            ),
            SettlementS2C::FestivalUpdate {
                village_name,
                festival,
                ..
            } => format!(
                "settlement festival village=\"{village_name}\" active={}",
                festival.is_some()
            ),
            SettlementS2C::SiegeUpdate {
                village_name,
                siege,
                ..
            } => format!(
                "settlement siege village=\"{village_name}\" phase={:?} wave={}",
                siege.phase, siege.wave
            ),
            SettlementS2C::HomesteadUpdate {
                homestead,
                accepted,
                ..
            } => format!(
                "settlement homestead tier={:?} accepted={accepted}",
                homestead.tier
            ),
            SettlementS2C::CaravanEvent {
                caravan_id,
                phase,
                progress,
                ..
            } => format!("settlement caravan={caravan_id} phase={phase:?} prog={progress:.2}"),
        };
        let cue = self.living_world.apply_settlement_s2c(&msg);
        match &msg {
            SettlementS2C::MarketSnapshot { player_marks, .. } => {
                self.hud.guild_marks = *player_marks;
            }
            SettlementS2C::TradeResult {
                accepted: true,
                new_player_marks,
                ..
            }
            | SettlementS2C::CoachTravelResult {
                accepted: true,
                new_player_marks,
                ..
            } => {
                self.hud.guild_marks = *new_player_marks;
            }
            _ => {}
        }
        if let Some(ref event_name) = cue {
            let _ = self
                .music
                .play_cue(event_name, 0.85, self.assets.as_ref());
        }
        for extra in self.living_world.drain_sfx_cues() {
            if cue.as_deref() != Some(extra.as_str()) {
                let _ = self.music.play_cue(&extra, 0.85, self.assets.as_ref());
            }
        }
        Ok(ClientEvent::SettlementUpdated {
            summary,
            sfx_cue: cue,
        })
    }

    /// Processes an authoritative Slice D4 `guildmark:story` server payload, updating Walled
    /// Capitals, Lairs, Field Boss bars, instanced boss loot, Factions, Companions, Parties,
    /// Hollow Crown story chapters, boss music crossfades, and SFX cues.
    pub fn handle_story(&mut self, bytes: &[u8]) -> Result<ClientEvent, WireError> {
        let msg = StoryS2C::decode(bytes)?;
        let summary = match &msg {
            StoryS2C::CapitalLayoutSync { layout } => format!(
                "story capital=\"{}\" districts={}",
                layout.name,
                layout.districts.len()
            ),
            StoryS2C::LairProgressSync { progress, .. } => format!(
                "story lair={} rooms={} cleared={}",
                progress.lair_id,
                progress.rooms.len(),
                progress.cleared
            ),
            StoryS2C::BossEncounterSync { boss, .. } => format!(
                "story boss=\"{}\" hp={:.1}/{:.1} phase={} players={}",
                boss.name, boss.hp, boss.max_hp, boss.phase, boss.coop_player_count
            ),
            StoryS2C::BossVanquished {
                boss_name,
                banner_title,
                ..
            } => format!("story boss_vanquished=\"{boss_name}\" banner=\"{banner_title}\""),
            StoryS2C::BossLootDropped { drop } => format!(
                "story boss_loot id={} marks={} items={}",
                drop.drop_id,
                drop.guild_marks,
                drop.items.len()
            ),
            StoryS2C::BossLootClaimed {
                drop_id,
                guild_marks,
                items_granted,
                ..
            } => format!("story loot_claimed id={drop_id} marks={guild_marks} items={items_granted}"),
            StoryS2C::OutlawEventSync { event } => {
                format!("story outlaw id={} kind={:?}", event.event_id, event.kind)
            }
            StoryS2C::FactionStandingsSync { standings, .. } => {
                format!("story factions count={}", standings.len())
            }
            StoryS2C::CompanionRosterSync { active, roster, .. } => {
                format!("story companions active={active:?} count={}", roster.len())
            }
            StoryS2C::PartyRosterSync { roster } => format!(
                "story party members={}",
                roster.as_ref().map_or(0, |r| r.members.len())
            ),
            StoryS2C::HollowCrownSync { progress, .. } => format!(
                "story hollow_crown chapter={:?} shards={}",
                progress.chapter, progress.shards_found
            ),
        };
        let audio = self.story.apply_s2c(&msg);
        if let Some(ref event_name) = audio.sfx_cue {
            let _ = self
                .music
                .play_cue(event_name, 0.85, self.assets.as_ref());
        }
        if let Some(ref track) = audio.music_key {
            self.music
                .request_track(Some(track.as_str()), 1.5, self.assets.as_ref());
        } else if audio.restore_region_music {
            self.music.request_track(
                self.hud.current_region_kind.music_key(),
                DEFAULT_CROSSFADE_SECS,
                self.assets.as_ref(),
            );
        }
        Ok(ClientEvent::StoryUpdated {
            summary,
            sfx_cue: audio.sfx_cue,
            music_key: audio.music_key,
        })
    }

    /// Processes an authoritative Slice D5 `guildmark:sea` server payload, updating Ship Helm
    /// kinematics, crew rosters, charted Outer Sea islands, draught vehicles, cooking meal buffs,
    /// world seasons, and Deep Abyss / Aether progress.
    pub fn handle_sea(&mut self, bytes: &[u8]) -> Result<ClientEvent, WireError> {
        let msg = SeaS2C::decode(bytes)?;
        let summary = match &msg {
            SeaS2C::ShipSync(kin) => format!(
                "sea ship={} name=\"{}\" crew={} trim={:.2}",
                kin.ship_id,
                kin.name,
                kin.crew.len(),
                kin.sail_trim
            ),
            SeaS2C::ShipRemoved {
                ship_id, wrecked, ..
            } => format!("sea ship_removed={ship_id} wrecked={wrecked}"),
            SeaS2C::CrewBoarded { ship_id, member } => format!(
                "sea crew_boarded ship={ship_id} player={} seat={:?}",
                member.username, member.seat
            ),
            SeaS2C::CrewDisembarked {
                ship_id,
                player_uuid,
            } => format!("sea crew_disembarked ship={ship_id} player={player_uuid}"),
            SeaS2C::IslandDiscovered(isl) => {
                format!("sea island_discovered id={} name=\"{}\"", isl.island_id, isl.name)
            }
            SeaS2C::ChartedIslandsSync(list) => format!("sea charted_islands count={}", list.len()),
            SeaS2C::SeaEncounterAlert { kind, message, .. } => {
                format!("sea encounter={kind:?} msg=\"{message}\"")
            }
            SeaS2C::DraughtVehicleSync(v) => format!(
                "sea vehicle={} kind={:?} stamina={:.1}",
                v.vehicle_id, v.kind, v.stamina
            ),
            SeaS2C::CookingResult {
                dish_name, tier, ..
            } => format!("sea cooked=\"{dish_name}\" tier={tier:?}"),
            SeaS2C::MealBuffSync {
                active_buff,
                winter_chilled,
            } => format!(
                "sea meal_buff={} chilled={winter_chilled}",
                active_buff.as_ref().map_or("none", |b| b.family.as_str())
            ),
            SeaS2C::SeasonSync {
                state,
                season_changed,
            } => format!(
                "sea season={:?} day={} changed={season_changed}",
                state.season, state.day_in_season
            ),
            SeaS2C::AbyssSync { progress, .. } => format!(
                "sea abyss unlocked={} layer={} strain={:.2}",
                progress.unlocked_layer, progress.current_layer, progress.aether_strain
            ),
        };
        let cue = self.sea.apply_s2c(&msg);
        if let Some(event_name) = cue {
            let _ = self
                .music
                .play_cue(event_name, 0.85, self.assets.as_ref());
        }
        Ok(ClientEvent::SeaUpdated {
            summary,
            sfx_cue: cue.map(ToOwned::to_owned),
        })
    }

    /// Processes an authoritative Slice D6 `guildmark:empire` server payload, updating Realm,
    /// Vassals, Dynasty, Council, War Fronts, World-Wonders, and far-LOD `(world_era, built_wonders_mask)`.
    pub fn handle_empire(&mut self, bytes: &[u8]) -> Result<ClientEvent, WireError> {
        let msg = EmpireS2C::decode(bytes)?;
        let summary = match &msg {
            EmpireS2C::OverviewSnapshot {
                world_era,
                built_wonders_mask,
                realm,
                vassals,
                wars,
                wonders,
                ..
            } => format!(
                "empire overview era={world_era} mask=0x{built_wonders_mask:x} realm={} vassals={} wars={} wonders={}",
                realm.as_ref().map_or("none", |r| r.name.as_str()),
                vassals.len(),
                wars.len(),
                wonders.len()
            ),
            EmpireS2C::ActionFeedback { ok, title, .. } => {
                format!("empire feedback ok={ok} title=\"{title}\"")
            }
            EmpireS2C::EraAndWondersUpdated {
                world_era,
                built_wonders_mask,
                reason,
            } => format!(
                "empire lod era={world_era} mask=0x{built_wonders_mask:x} reason=\"{reason}\""
            ),
            EmpireS2C::WarFrontUpdated {
                front,
                banner_headline,
                ..
            } => format!(
                "empire war id={} rival={} score={} headline=\"{banner_headline}\"",
                front.war_id,
                front.rival.display_name(),
                front.war_score
            ),
            EmpireS2C::WonderProgressUpdated {
                wonder,
                completed_now,
                world_era,
                built_wonders_mask,
                ..
            } => format!(
                "empire wonder id={} stage={:?} completed_now={completed_now} era={world_era} mask=0x{built_wonders_mask:x}",
                wonder.wonder_id, wonder.stage
            ),
            EmpireS2C::DynastyAndCouncilUpdated { headline, .. } => {
                format!("empire court \"{headline}\"")
            }
            EmpireS2C::VassalLedgerUpdated {
                realm_id,
                treasury,
                vassals,
                ..
            } => format!(
                "empire vassals realm={realm_id} treasury={treasury} count={}",
                vassals.len()
            ),
        };
        let cue = self.empire.apply_s2c(&msg);
        let (era, mask) = self.empire.lod_horizon_state();
        self.hud.world_era = era;
        self.hud.built_wonders_mask = mask;
        if let Some(ref event_name) = cue {
            let _ = self
                .music
                .play_cue(event_name, 0.85, self.assets.as_ref());
        }
        let lod_refresh = self.empire.take_lod_refresh();
        Ok(ClientEvent::EmpireUpdated {
            summary,
            sfx_cue: cue,
            lod_refresh,
        })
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

    #[test]
    #[allow(clippy::too_many_lines)]
    fn slice_d1_client_combat_prediction_dodge_curve_and_s2c_handlers() {
        use guildmark_protocol::{
            CombatC2S, MoveId, MoveStatus, PurseEventKind, StaggerKind, VITALS_GUARD_COUNTER,
            VITALS_IN_COMBAT, WardfireEventKind, WardfireSummary, WeaponClass,
        };

        let mut client = GuildmarkClientState::default();
        let _ = client.discover_and_attach_assets(None, None);

        // 1. Dodge roll emits StartMove(Roll) and yields forward velocity along yaw=0 (+Z).
        let dodge_pkt = client.combat.request_dodge(true, 0.0, 100.0);
        assert!(matches!(
            dodge_pkt,
            Some(CombatC2S::StartMove {
                move_id: MoveId::Roll,
                ..
            })
        ));
        let vel = client.combat.poll_dodge_velocity();
        assert!(matches!(vel, Some((vx, vz)) if vx.abs() < 1e-4 && (vz - 0.55).abs() < 1e-4));
        // Duplicate poll on same tick returns None.
        assert!(client.combat.poll_dodge_velocity().is_none());

        // Advance past roll completion.
        for _ in 0..15 {
            client.tick(0.05);
        }

        // 2. Straight sword 3-hit light combo chains SwordL1 -> SwordL2 -> SwordL3.
        let l1 = client
            .combat
            .request_light_attack(WeaponClass::StraightSword, false, false, 0.0, 100.0);
        assert!(matches!(
            l1,
            Some(CombatC2S::StartMove {
                move_id: MoveId::SwordL1,
                ..
            })
        ));
        for _ in 0..8 {
            client.tick(0.05);
        }
        let l2 = client
            .combat
            .request_light_attack(WeaponClass::StraightSword, false, false, 0.0, 88.0);
        assert!(matches!(
            l2,
            Some(CombatC2S::StartMove {
                move_id: MoveId::SwordL2,
                ..
            })
        ));

        // 3. Authoritative S2C Vitals + Stagger + Wardfire + Purse updates.
        let vitals = CombatS2C::Vitals {
            stamina: 74.0,
            max_stamina: 100.0,
            focus: 36.0,
            max_focus: 40.0,
            flask_charges: 3,
            max_flask_charges: 3,
            flask_owned: true,
            guild_marks: 180,
            flags: VITALS_IN_COMBAT | VITALS_GUARD_COUNTER,
            ack_seq: 2,
        };
        assert!(client.handle_combat(&vitals.encode()).is_ok());
        assert!(client.hud.flask_owned);
        assert_eq!(client.hud.flask_charges, 3);
        assert_eq!(client.hud.guild_marks, 180);
        assert!(client.combat.guard_counter_ready);

        let stagger = CombatS2C::StaggerEvent {
            entity_id: 55,
            ticks: 50,
            kind: StaggerKind::Broken,
        };
        assert!(client.handle_combat(&stagger.encode()).is_ok());
        assert!(client.combat.is_entity_staggered(55));
        assert!(client.combat.toast.is_some());

        let wf = CombatS2C::WardfireEvent {
            kind: WardfireEventKind::Kindled,
            x: 10,
            y: 80,
            z: 20,
            name: "Ambervale Shrine".into(),
            can_wait: true,
            message: "Ambervale Shrine Kindled".into(),
            kindled_list: vec![WardfireSummary {
                x: 10,
                y: 80,
                z: 20,
                name: "Ambervale Shrine".into(),
            }],
        };
        assert!(client.handle_combat(&wf.encode()).is_ok());
        assert_eq!(client.combat.kindled_wardfires.len(), 1);

        let drop_purse = CombatS2C::PurseEvent {
            kind: PurseEventKind::Dropped,
            amount: 180,
            forfeited_amount: 0,
            pos: Some([12, 80, 22]),
        };
        assert!(client.handle_combat(&drop_purse.encode()).is_ok());
        assert_eq!(
            client.combat.active_purse.map(|p| p.amount),
            Some(180)
        );

        let move_reject = CombatS2C::MoveEvent {
            entity_id: 1,
            move_id: MoveId::SwordL2,
            seq: 2,
            status: MoveStatus::Reject,
            extra: 4,
            critical_target: None,
        };
        assert!(client.handle_combat(&move_reject.encode()).is_ok());
        assert!(client.combat.exhausted_flash_secs > 0.0);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn d2_to_d6_client_packet_dispatch_and_hud_sync() {
        use guildmark_protocol::d2_contracts::{
            AdventurerRank, FogTileCoord, GuildRankProgress, QuestS2C, WorldMapS2C,
        };
        use guildmark_protocol::d3_world::{
            DialogueFamiliarity, DialogueLine, DialogueS2C, SettlementS2C, TownRole, TradeGood,
            VoiceTimbre,
        };
        use guildmark_protocol::d4_story::{HollowCrownChapter, HollowCrownProgress, StoryS2C};
        use guildmark_protocol::d5_sea::{DEFAULT_SEASON_LENGTH_DAYS, SeaS2C, SeasonStateSnapshot};
        use guildmark_protocol::d6_empire::EmpireS2C;

        let mut client = GuildmarkClientState::default();

        // D2 Quest + WorldMap dispatch syncs HUD rank/XP/marks & map fog tiles.
        let rank_pkt = QuestS2C::RankSync(GuildRankProgress {
            rank: AdventurerRank::C,
            level: 4,
            xp: 900,
            completed_contracts: 7,
            guild_marks: 640,
        });
        assert!(matches!(
            client.handle_quest(&rank_pkt.encode()),
            Ok(ClientEvent::QuestUpdated { .. })
        ));
        assert_eq!(client.hud.player_rank, 4);
        assert_eq!(client.hud.xp, 900);
        assert_eq!(client.hud.guild_marks, 640);

        let fog_pkt = WorldMapS2C::FogRevealed {
            tiles: vec![FogTileCoord {
                tile_x: 2,
                tile_z: -1,
                reveal_mask: u64::MAX,
                dominant_kind: RegionKind::Heartland,
                avg_height: 76,
            }],
            newly_discovered_region: None,
            sfx_cue: None,
        };
        assert!(matches!(
            client.handle_world_map(&fog_pkt.encode()),
            Ok(ClientEvent::WorldMapUpdated { .. })
        ));
        assert!(client.contracts.is_block_revealed(2 * 256 + 10, -256 + 10));

        // D3 Dialogue + Settlement dispatch opens dialogue & updates marks on trade.
        let dlg_pkt = DialogueS2C::Opened {
            session_id: 9,
            entity_id: 101,
            village_id: 1,
            speaker_name: "Mara Thatch".into(),
            speaker_role: TownRole::Baker,
            speaker_epithet: "Baker of Ashbrook".into(),
            timbre: VoiceTimbre::Woman,
            familiarity: DialogueFamiliarity::Knows,
            leader_uuid: "u-host".into(),
            observer_mode: false,
            party_vote_active: true,
        };
        assert!(matches!(
            client.handle_dialogue(&dlg_pkt.encode()),
            Ok(ClientEvent::DialogueUpdated { .. })
        ));
        assert!(client.living_world.dialogue.open);

        // Multi-line voiced dialogue queues line 2 on tick() and drains immediately into music.
        let say_pkt = DialogueS2C::Say {
            session_id: 9,
            serial: 1,
            lines: vec![
                DialogueLine {
                    voice_key: "townsfolk.voice.woman.talk.greet.friend_0".into(),
                    text: "Good morning, Warden.".into(),
                    detail: None,
                    duration_ticks: 10,
                },
                DialogueLine {
                    voice_key: "townsfolk.voice.woman.talk.doing.baker_0".into(),
                    text: "Fresh loaves just came off the hearth.".into(),
                    detail: None,
                    duration_ticks: 20,
                },
            ],
            choices: Vec::new(),
            closing: false,
            vote_deadline_ticks: 0,
            vote_tallies: Vec::new(),
        };
        assert!(matches!(
            client.handle_dialogue(&say_pkt.encode()),
            Ok(ClientEvent::DialogueUpdated { .. })
        ));
        // Advance past line 1 duration (10 ticks * 0.05 + 0.30s = 0.80s) -> tick() plays & drains line 2 cue!
        client.tick(0.9);
        assert_eq!(client.living_world.dialogue.active_line_idx, 1);
        assert_eq!(client.living_world.drain_sfx_cues(), Vec::<String>::new());

        let trade_pkt = SettlementS2C::TradeResult {
            village_id: 1,
            good: TradeGood::Bread,
            bought: true,
            quantity: 2,
            marks_delta: -20,
            new_player_marks: 620,
            new_stock: 18,
            accepted: true,
            message: "Purchased 2 Bread".into(),
            sfx_cue: None,
        };
        assert!(matches!(
            client.handle_settlement(&trade_pkt.encode()),
            Ok(ClientEvent::SettlementUpdated { .. })
        ));
        assert_eq!(client.hud.guild_marks, 620);

        // D4 Story dispatch updates Hollow Crown tracker.
        let story_pkt = StoryS2C::HollowCrownSync {
            progress: HollowCrownProgress {
                chapter: HollowCrownChapter::BroodmotherNest,
                shards_found: 2,
                active_vault_lair_id: None,
                compass_target: None,
                throne_unlocked: false,
                hollow_king_slain: false,
                world_flags: Vec::new(),
            },
            chapter_banner_title: Some("THE SECOND SHARD".into()),
            chapter_banner_subtitle: Some("Two remnants of the Hollow Crown recovered".into()),
            sfx_cue: None,
        };
        assert!(matches!(
            client.handle_story(&story_pkt.encode()),
            Ok(ClientEvent::StoryUpdated { .. })
        ));
        assert_eq!(client.story.hollow_crown.shards_found, 2);

        // D5 Sea/Season dispatch updates client season state.
        let season_pkt = SeaS2C::SeasonSync {
            state: SeasonStateSnapshot::from_calendar(10, DEFAULT_SEASON_LENGTH_DAYS),
            season_changed: true,
        };
        assert!(matches!(
            client.handle_sea(&season_pkt.encode()),
            Ok(ClientEvent::SeaUpdated { .. })
        ));
        assert_eq!(client.sea.season.calendar_day, 10);

        // D6 Empire dispatch updates HUD world_era + built_wonders_mask & returns lod_refresh!
        let lod_pkt = EmpireS2C::EraAndWondersUpdated {
            world_era: 5,
            built_wonders_mask: 1u64 << 3,
            reason: "Spire of Dawn completed".into(),
        };
        let ev = client.handle_empire(&lod_pkt.encode());
        assert!(matches!(
            ev,
            Ok(ClientEvent::EmpireUpdated {
                lod_refresh: Some((5, 8)),
                ..
            })
        ));
        assert_eq!(client.hud.world_era, 5);
        assert_eq!(client.hud.built_wonders_mask, 8);
    }
}
