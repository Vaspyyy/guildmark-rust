//! Client-side Slice D2 state for Guild Ranks, Quest Boards, Active Contract Ledger
//! (compact pinned HUD tracker + full Ledger view model), Watercolour Parchment World Map (`M`),
//! Relic & Tale toast queue, and Ambient Street Lamp / Regional Ambience triggers (`guildmark-client`).
//!
//! Ported from the frozen Guildmark Kotlin oracle (`client/ContractTracker.kt`,
//! `client/atlas/MapScreen.kt`, `client/atlas/MapData.kt`, `client/atlas/TaleBanner.kt`,
//! `client/RankBadge.kt`, `client/ambience/CitySounds.kt`).

use std::collections::{HashMap, VecDeque};

use guildmark_protocol::d2_contracts::{
    ActiveContractSummary, AdventurerRank, AmbienceDistrict, AmbientCueEvent, AmbientLampUpdate,
    ContractOffer, ContractStatus, DiscoveredRegionSummary, FogTileCoord, GuildRankProgress,
    MapPin, PIN_COLOR_PALETTE, PinKind, QuestC2S, QuestS2C, RelicRarity, RelicSummary,
    SFX_UI_CLOSE, SFX_UI_DISCOVER, SFX_UI_OPEN, SFX_UI_PAGE, SFX_UI_SELECT, TaleEntry,
    WorldMapC2S, WorldMapS2C,
};

/// Maximum rows shown in the compact on-screen Contract Tracker (`ContractTracker.kt::MAX_SHOWN`).
pub const MAX_PINNED_TRACKER_ROWS: usize = 3;

/// Discrete World Map zoom stops in GUI pixels per block (`MapScreen.kt::ZOOMS`).
pub const MAP_ZOOM_STEPS: [f64; 5] = [0.25, 0.5, 1.0, 2.0, 4.0];

/// Default zoom index (`1.0` GUI px/block, `MapScreen.kt::lastZoom`).
pub const DEFAULT_MAP_ZOOM_INDEX: usize = 2;

/// Maximum queued Relic/Tale/Contract toasts retained before dropping oldest unread entries.
pub const MAX_TOAST_QUEUE: usize = 16;

/// Accent colours matching `ContractTracker.kt` & `MapScreen.kt`.
const INK_ACTIVE: u32 = 0xE8_E2_D0;
const INK_READY: u32 = 0x5F_D3_5F;
const INK_GOLD: u32 = 0xE8_C2_58;
const INK_WARN: u32 = 0xD0_50_3C;
const INK_TALE: u32 = 0xB8_92_E8;

/// Timed Relic, Tale, Contract, or Region Discovery toast banner.
#[derive(Clone, Debug, PartialEq)]
pub struct D2Toast {
    /// Short uppercase banner heading.
    pub title: String,
    /// Detail line displayed below the title.
    pub subtitle: String,
    /// Accent colour RGB (`0xRRGGBB`).
    pub accent_rgb: u32,
    /// Elapsed display time in seconds.
    pub elapsed_secs: f32,
    /// Total display duration in seconds.
    pub total_secs: f32,
}

impl D2Toast {
    /// Smooth fade-in (`0.35s`) and fade-out (`0.85s`) opacity in `0.0..=1.0`.
    #[must_use]
    pub fn alpha(&self) -> f32 {
        let fade_in = (self.elapsed_secs / 0.35).clamp(0.0, 1.0);
        let fade_out = ((self.total_secs - self.elapsed_secs) / 0.85).clamp(0.0, 1.0);
        fade_in.min(fade_out).clamp(0.0, 1.0)
    }
}

/// Compact HUD Contract Tracker row rendered below combat bars (`ContractTracker.kt`).
#[derive(Clone, Debug, PartialEq)]
pub struct TrackerRowView {
    /// Underlying contract ID.
    pub contract_id: u64,
    /// Display title.
    pub title: String,
    /// Compact status string (e.g. `"4 / 6"`, `"Ready to Turn In"`).
    pub status_text: String,
    /// Progress fraction in `0.0..=1.0`.
    pub progress_frac: f32,
    /// Status text RGB (`0xRRGGBB`).
    pub color_rgb: u32,
    /// True if explicitly pinned by the player.
    pub pinned: bool,
    /// True if shared with Co-Op party members.
    pub shared_party: bool,
    /// Optional compass/arrow destination `[x, y, z]`.
    pub destination: Option<[i32; 3]>,
}

/// Full Guild Ledger screen view model for UI rendering.
#[derive(Clone, Debug, PartialEq)]
pub struct LedgerViewModel {
    /// Current guild level, XP, adventurer rank, completed count, and marks.
    pub rank: GuildRankProgress,
    /// Fractional XP progress toward the next Guild Level (`0.0..=1.0`).
    pub xp_fraction: f32,
    /// Next adventurer rank available for a promotion trial, if ready.
    pub trial_ready: Option<AdventurerRank>,
    /// All active & ready-to-turn-in contracts.
    pub active_contracts: Vec<ActiveContractSummary>,
    /// Number of active contracts ready to hand in.
    pub ready_count: usize,
    /// Collected Relics.
    pub relics: Vec<RelicSummary>,
    /// Discovered Tales / Codex entries.
    pub tales: Vec<TaleEntry>,
}

/// Snapshot view model for the Watercolour Parchment World Map (`M`) renderer.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldMapViewModel {
    /// True while the Parchment Map screen is open.
    pub open: bool,
    /// World X coordinate at the centre of the map viewport.
    pub center_x: f64,
    /// World Z coordinate at the centre of the map viewport.
    pub center_z: f64,
    /// Current smoothly eased scale (GUI pixels per world block).
    pub scale: f64,
    /// Discrete zoom stop index (`0..5`).
    pub zoom_step: usize,
    /// True while the map symbol legend sidebar is expanded.
    pub legend_open: bool,
    /// Total count of revealed `32x32` exploration patches across all tiles.
    pub revealed_patches: u64,
    /// Total discovered named Regions lettered on the parchment.
    pub discovered_regions: Vec<DiscoveredRegionSummary>,
    /// Static & custom pins (Wardfires, Capitals, Villages, Contracts, Purses, Custom).
    pub pins: Vec<MapPin>,
    /// Live Co-Op party / player markers.
    pub player_pins: Vec<MapPin>,
}

/// Client-side state for Slice D2: Guild Ranks, Quest Boards, Active Contract Ledger,
/// Watercolour Parchment World Map, Relic/Tale toasts, and Ambient Cues.
#[derive(Clone, Debug)]
pub struct ContractsAndMapClientState {
    /// Player's authoritative Guild Rank, level, XP, and Marks summary.
    pub rank_progress: GuildRankProgress,
    /// True while a settlement Quest Board screen is open.
    pub board_open: bool,
    /// Currently inspected Quest Board ID, if any.
    pub current_board_id: Option<i64>,
    /// Display name of the currently inspected Quest Board.
    pub current_board_name: String,
    /// Progression tier (`1..=3`) of the current Quest Board.
    pub current_board_tier: u8,
    /// Available contract offers posted on the open Quest Board.
    pub board_offers: Vec<ContractOffer>,
    /// True while the full Guild Ledger screen is open.
    pub ledger_open: bool,
    /// Currently selected contract ID inside the Ledger screen.
    pub selected_contract_id: Option<u64>,
    /// Active & ready-to-turn-in contracts held by this player.
    pub active_contracts: Vec<ActiveContractSummary>,
    /// Relics collected by this player.
    pub relics: Vec<RelicSummary>,
    /// Discovered Tales / Codex entries.
    pub tales: Vec<TaleEntry>,
    /// True while the Watercolour Parchment World Map (`M`) is open.
    pub map_open: bool,
    /// World X at map viewport centre.
    pub map_center_x: f64,
    /// World Z at map viewport centre.
    pub map_center_z: f64,
    /// Target discrete zoom stop (`0..MAP_ZOOM_STEPS.len()`).
    pub zoom_step: usize,
    /// Smoothly interpolated scale (GUI pixels per block).
    pub map_scale: f64,
    /// True when the World Map legend overlay is visible.
    pub legend_open: bool,
    /// Revealed watercolour fog-of-war tiles indexed by `(tile_x, tile_z)`.
    pub fog_tiles: HashMap<(i32, i32), FogTileCoord>,
    /// Named Regions discovered in this Chronicle.
    pub discovered_regions: Vec<DiscoveredRegionSummary>,
    /// Map pins (Wardfire, Capital, Village, Contract, Purse, Custom).
    pub pins: Vec<MapPin>,
    /// Live Co-Op player / party position pins.
    pub party_player_pins: Vec<MapPin>,
    /// Currently displayed Relic/Tale/Contract toast banner.
    pub active_toast: Option<D2Toast>,
    /// FIFO queue of pending toast notifications.
    pub toast_queue: VecDeque<D2Toast>,
    /// Latest ambient street-lamp states indexed by `[x, y, z]`.
    pub tracked_lamps: HashMap<[i32; 3], AmbientLampUpdate>,
    /// Active acoustic settlement district.
    pub active_district: AmbienceDistrict,
    /// True when standing inside a walled Capital's acoustic bounds.
    pub in_capital: bool,
    /// FIFO queue of ambient audio triggers ready for the client sound system to play.
    pub pending_ambience_cues: VecDeque<AmbientCueEvent>,
    /// Most recent status/error banner line from the server.
    pub last_notice: Option<String>,
}

impl Default for ContractsAndMapClientState {
    fn default() -> Self {
        Self::new()
    }
}

impl ContractsAndMapClientState {
    /// Creates a fresh default client state for a new session.
    #[must_use]
    pub fn new() -> Self {
        Self {
            rank_progress: GuildRankProgress::default(),
            board_open: false,
            current_board_id: None,
            current_board_name: String::new(),
            current_board_tier: 1,
            board_offers: Vec::new(),
            ledger_open: false,
            selected_contract_id: None,
            active_contracts: Vec::new(),
            relics: Vec::new(),
            tales: Vec::new(),
            map_open: false,
            map_center_x: 0.0,
            map_center_z: 0.0,
            zoom_step: DEFAULT_MAP_ZOOM_INDEX,
            map_scale: MAP_ZOOM_STEPS[DEFAULT_MAP_ZOOM_INDEX],
            legend_open: false,
            fog_tiles: HashMap::new(),
            discovered_regions: Vec::new(),
            pins: Vec::new(),
            party_player_pins: Vec::new(),
            active_toast: None,
            toast_queue: VecDeque::new(),
            tracked_lamps: HashMap::new(),
            active_district: AmbienceDistrict::None,
            in_capital: false,
            pending_ambience_cues: VecDeque::new(),
            last_notice: None,
        }
    }

    // ── Guild Rank & Ledger Helpers ──────────────────────────────────────────────────────────────

    /// Fractional XP progress (`0.0..=1.0`) toward the next Guild Level.
    #[must_use]
    pub fn xp_progress_fraction(&self) -> f32 {
        if self.rank_progress.is_max_level() {
            return 1.0;
        }
        let needed = self.rank_progress.xp_needed_for_next_level().max(1);
        (self.rank_progress.xp as f32 / needed as f32).clamp(0.0, 1.0)
    }

    /// Rank insignia RGB tint (`0xRRGGBB`) for HUD / Ledger badges.
    #[inline]
    #[must_use]
    pub const fn rank_badge_rgb(&self) -> u32 {
        self.rank_progress.rank.color_rgb()
    }

    /// Next adventurer rank available for a promotion trial once minimum level is met.
    #[inline]
    #[must_use]
    pub const fn trial_ready(&self) -> Option<AdventurerRank> {
        self.rank_progress.trial_ready()
    }

    /// Builds up to [`MAX_PINNED_TRACKER_ROWS`] (`3`) rows for the compact HUD Contract Tracker,
    /// prioritising pinned contracts first, then ready-to-turn-in, then soonest deadline.
    #[must_use]
    pub fn pinned_tracker_rows(&self) -> Vec<TrackerRowView> {
        let mut sorted: Vec<&ActiveContractSummary> = self
            .active_contracts
            .iter()
            .filter(|c| {
                matches!(
                    c.status,
                    ContractStatus::Active | ContractStatus::ReadyToTurnIn
                )
            })
            .collect();
        sorted.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| {
                    (b.status == ContractStatus::ReadyToTurnIn)
                        .cmp(&(a.status == ContractStatus::ReadyToTurnIn))
                })
                .then_with(|| a.deadline_tick.cmp(&b.deadline_tick))
                .then_with(|| a.contract_id.cmp(&b.contract_id))
        });

        sorted
            .into_iter()
            .take(MAX_PINNED_TRACKER_ROWS)
            .map(|c| {
                let req = c.required_count.max(1);
                let ready = c.status == ContractStatus::ReadyToTurnIn || c.progress >= req;
                let progress_frac = (c.progress as f32 / req as f32).clamp(0.0, 1.0);
                let status_text = if ready {
                    "Ready to Turn In".to_owned()
                } else {
                    format!("{} / {}", c.progress, c.required_count)
                };
                TrackerRowView {
                    contract_id: c.contract_id,
                    title: c.title.clone(),
                    status_text,
                    progress_frac,
                    color_rgb: if ready { INK_READY } else { INK_ACTIVE },
                    pinned: c.pinned,
                    shared_party: c.shared_party,
                    destination: c.destination,
                }
            })
            .collect()
    }

    /// Builds the full Guild Ledger UI view model.
    #[must_use]
    pub fn ledger_view(&self) -> LedgerViewModel {
        let ready_count = self
            .active_contracts
            .iter()
            .filter(|c| c.status == ContractStatus::ReadyToTurnIn)
            .count();
        LedgerViewModel {
            rank: self.rank_progress,
            xp_fraction: self.xp_progress_fraction(),
            trial_ready: self.trial_ready(),
            active_contracts: self.active_contracts.clone(),
            ready_count,
            relics: self.relics.clone(),
            tales: self.tales.clone(),
        }
    }

    /// Toggles the full Guild Ledger overlay and returns the matching UI sound key.
    pub fn toggle_ledger(&mut self) -> &'static str {
        self.ledger_open = !self.ledger_open;
        if self.ledger_open {
            self.map_open = false;
            SFX_UI_OPEN
        } else {
            SFX_UI_CLOSE
        }
    }

    /// Closes the Quest Board overlay and returns the UI close cue.
    pub fn close_board(&mut self) -> &'static str {
        self.board_open = false;
        SFX_UI_CLOSE
    }

    // ── Client -> Server Quest & Lamp Action Builders ────────────────────────────────────────────

    /// Requests board offers at `(board_id, world_x, world_z)`.
    #[must_use]
    pub const fn request_board(board_id: i64, world_x: i32, world_z: i32) -> QuestC2S {
        QuestC2S::RequestBoard {
            board_id,
            world_x,
            world_z,
        }
    }

    /// Builds a C2S packet to accept an offer from the open Quest Board.
    #[must_use]
    pub const fn accept_offer(
        board_id: i64,
        offer_id: u64,
        share_with_party: bool,
    ) -> QuestC2S {
        QuestC2S::AcceptContract {
            board_id,
            offer_id,
            share_with_party,
        }
    }

    /// Builds a C2S packet to abandon an active contract.
    #[must_use]
    pub const fn abandon_contract(contract_id: u64) -> QuestC2S {
        QuestC2S::AbandonContract { contract_id }
    }

    /// Builds a C2S packet to turn in a completed contract at `board_id`.
    #[must_use]
    pub const fn turn_in_contract(board_id: i64, contract_id: u64) -> QuestC2S {
        QuestC2S::TurnInContract {
            board_id,
            contract_id,
        }
    }

    /// Optimistically flips `pinned` on `contract_id` and returns the C2S sync packet.
    pub fn toggle_pin_contract(&mut self, contract_id: u64) -> Option<QuestC2S> {
        let entry = self
            .active_contracts
            .iter_mut()
            .find(|c| c.contract_id == contract_id)?;
        entry.pinned = !entry.pinned;
        Some(QuestC2S::PinContract {
            contract_id,
            pinned: entry.pinned,
        })
    }

    /// Builds a C2S packet to open a sealed Relic Cache.
    #[must_use]
    pub const fn open_relic_cache(rarity_floor: RelicRarity) -> QuestC2S {
        QuestC2S::OpenRelicCache { rarity_floor }
    }

    /// Builds a C2S packet to light or extinguish a street lamp block.
    #[must_use]
    pub const fn toggle_lamp(pos: [i32; 3], lit: bool) -> QuestC2S {
        QuestC2S::ToggleLamp { pos, lit }
    }

    // ── Watercolour Parchment World Map (`M`) Controls ───────────────────────────────────────────

    /// Toggles the Watercolour Parchment World Map (`M` keybind), returning the C2S packet
    /// and verified page-turn SFX key (`ui.page`).
    pub fn toggle_map(&mut self) -> (WorldMapC2S, &'static str) {
        self.map_open = !self.map_open;
        if self.map_open {
            self.ledger_open = false;
            self.board_open = false;
        }
        (WorldMapC2S::SetMapOpen { open: self.map_open }, SFX_UI_PAGE)
    }

    /// Toggles the map legend sidebar (`MapScreen.kt::legend`).
    pub fn toggle_legend(&mut self) -> &'static str {
        self.legend_open = !self.legend_open;
        SFX_UI_SELECT
    }

    /// Centres the parchment map viewport on world coordinates `(world_x, world_z)`.
    pub const fn center_on(&mut self, world_x: f64, world_z: f64) {
        self.map_center_x = world_x;
        self.map_center_z = world_z;
    }

    /// Pans the parchment map viewport by screen-pixel deltas `(dx_px, dz_px)`.
    pub fn pan_map(&mut self, dx_px: f64, dz_px: f64) {
        let scale = self.map_scale.max(0.05);
        self.map_center_x -= dx_px / scale;
        self.map_center_z -= dz_px / scale;
    }

    /// Steps zoom in by one stop toward `4.0` px/block.
    pub fn zoom_in(&mut self) -> bool {
        if self.zoom_step + 1 < MAP_ZOOM_STEPS.len() {
            self.zoom_step += 1;
            true
        } else {
            false
        }
    }

    /// Steps zoom out by one stop toward `0.25` px/block.
    pub fn zoom_out(&mut self) -> bool {
        if self.zoom_step > 0 {
            self.zoom_step -= 1;
            true
        } else {
            false
        }
    }

    /// Converts world coordinates `(world_x, world_z)` to screen-space coordinates given viewport centre `(mid_x, mid_y)`.
    #[must_use]
    pub fn world_to_screen(&self, world_x: f64, world_z: f64, mid_x: f64, mid_y: f64) -> (f64, f64) {
        let sx = mid_x + (world_x - self.map_center_x) * self.map_scale;
        let sy = mid_y + (world_z - self.map_center_z) * self.map_scale;
        (sx, sy)
    }

    /// Converts screen-space coordinates `(sx, sy)` back to world coordinates `(world_x, world_z)`.
    #[must_use]
    pub fn screen_to_world(&self, sx: f64, sy: f64, mid_x: f64, mid_y: f64) -> (f64, f64) {
        let scale = self.map_scale.max(0.05);
        let wx = self.map_center_x + (sx - mid_x) / scale;
        let wz = self.map_center_z + (sy - mid_y) / scale;
        (wx, wz)
    }

    /// Builds a C2S packet to place a custom parchment pin using `PIN_COLOR_PALETTE[color_idx % 6]`.
    #[must_use]
    pub fn place_custom_pin(
        x: i32,
        z: i32,
        color_idx: usize,
        label: impl Into<String>,
        shared: bool,
    ) -> WorldMapC2S {
        WorldMapC2S::PlacePin {
            kind: PinKind::Custom,
            x,
            z,
            color_rgb: PIN_COLOR_PALETTE[color_idx % PIN_COLOR_PALETTE.len()],
            label: label.into(),
            shared,
        }
    }

    /// Builds a C2S packet to remove a map pin.
    #[must_use]
    pub const fn remove_pin(pin_id: u64) -> WorldMapC2S {
        WorldMapC2S::RemovePin { pin_id }
    }

    /// Builds a C2S packet to rename a map pin.
    #[must_use]
    pub fn rename_pin(pin_id: u64, label: impl Into<String>) -> WorldMapC2S {
        WorldMapC2S::RenamePin {
            pin_id,
            label: label.into(),
        }
    }

    /// Returns whether world block `(x, z)` is revealed through the parchment fog-of-war.
    #[must_use]
    pub fn is_block_revealed(&self, x: i32, z: i32) -> bool {
        let (tx, tz, bit) = FogTileCoord::cell_coords(x, z);
        self.fog_tiles
            .get(&(tx, tz))
            .is_some_and(|tile| tile.is_bit_revealed(bit))
    }

    /// Total count of revealed `32x32` exploration patches currently known on this client.
    #[must_use]
    pub fn revealed_patch_count(&self) -> u64 {
        self.fog_tiles
            .values()
            .map(|t| u64::from(t.reveal_mask.count_ones()))
            .sum()
    }

    /// Builds the World Map renderer view model.
    #[must_use]
    pub fn world_map_view(&self) -> WorldMapViewModel {
        WorldMapViewModel {
            open: self.map_open,
            center_x: self.map_center_x,
            center_z: self.map_center_z,
            scale: self.map_scale,
            zoom_step: self.zoom_step,
            legend_open: self.legend_open,
            revealed_patches: self.revealed_patch_count(),
            discovered_regions: self.discovered_regions.clone(),
            pins: self.pins.clone(),
            player_pins: self.party_player_pins.clone(),
        }
    }

    // ── Toasts & Ambient Cues ────────────────────────────────────────────────────────────────────

    /// Enqueues a timed toast notification (displayed immediately if no toast is active).
    pub fn push_toast(&mut self, title: &str, subtitle: &str, accent_rgb: u32, total_secs: f32) {
        let toast = D2Toast {
            title: title.to_owned(),
            subtitle: subtitle.to_owned(),
            accent_rgb,
            elapsed_secs: 0.0,
            total_secs: total_secs.max(0.5),
        };
        if self.active_toast.is_none() {
            self.active_toast = Some(toast);
        } else {
            if self.toast_queue.len() >= MAX_TOAST_QUEUE {
                let _ = self.toast_queue.pop_front();
            }
            self.toast_queue.push_back(toast);
        }
    }

    /// Pops the next queued ambient cue for the client's audio engine.
    pub fn pop_ambience_cue(&mut self) -> Option<AmbientCueEvent> {
        self.pending_ambience_cues.pop_front()
    }

    /// Advances smooth World Map zoom interpolation (`MapScreen.kt::animate`) and Relic/Tale toast queue.
    pub fn tick(&mut self, dt_secs: f32) {
        if dt_secs <= 0.0 {
            return;
        }
        // Smooth exponential zoom easing in log-space (`MapScreen.kt`).
        let target = MAP_ZOOM_STEPS[self.zoom_step.min(MAP_ZOOM_STEPS.len() - 1)];
        if (self.map_scale - target).abs() > 1e-4 {
            let dt = f64::from(dt_secs).min(0.1);
            let alpha = 1.0 - (-dt * 14.0).exp();
            self.map_scale =
                (self.map_scale.ln() + (target.ln() - self.map_scale.ln()) * alpha).exp();
            if (self.map_scale / target - 1.0).abs() < 0.003 {
                self.map_scale = target;
            }
        }

        // Advance active toast and promote queued toasts seamlessly.
        if let Some(ref mut toast) = self.active_toast {
            toast.elapsed_secs += dt_secs;
            if toast.elapsed_secs >= toast.total_secs {
                self.active_toast = self.toast_queue.pop_front();
            }
        } else if let Some(next) = self.toast_queue.pop_front() {
            self.active_toast = Some(next);
        }
    }

    // ── Server -> Client Packet Handlers ─────────────────────────────────────────────────────────

    /// Applies an authoritative [`QuestS2C`] payload, updating Guild Rank, Board, Ledger,
    /// Relics, Tales, Lamps, and Ambience cues, returning an optional verified sound key to trigger.
    #[allow(clippy::too_many_lines)]
    pub fn apply_quest_s2c(&mut self, msg: &QuestS2C) -> Option<String> {
        match msg {
            QuestS2C::RankSync(rank) => {
                self.rank_progress = *rank;
                None
            }
            QuestS2C::BoardListings {
                board_id,
                board_name,
                tier,
                offers,
            } => {
                self.board_open = true;
                self.current_board_id = Some(*board_id);
                self.current_board_name.clone_from(board_name);
                self.current_board_tier = *tier;
                self.board_offers.clone_from(offers);
                Some(SFX_UI_OPEN.to_owned())
            }
            QuestS2C::LedgerSync {
                rank,
                active,
                relics,
                tales,
            } => {
                self.rank_progress = *rank;
                self.active_contracts.clone_from(active);
                self.relics.clone_from(relics);
                self.tales.clone_from(tales);
                if self.selected_contract_id.is_none() {
                    self.selected_contract_id = self.active_contracts.first().map(|c| c.contract_id);
                }
                None
            }
            QuestS2C::ContractUpdated {
                contract,
                sfx_cue,
                notice,
            } => {
                if let Some(existing) = self
                    .active_contracts
                    .iter_mut()
                    .find(|c| c.contract_id == contract.contract_id)
                {
                    *existing = contract.clone();
                } else {
                    self.active_contracts.push(contract.clone());
                }
                // Remove accepted offer from open board if present.
                self.board_offers.retain(|o| o.offer_id != contract.offer_id);
                if !notice.is_empty() {
                    self.last_notice = Some(notice.clone());
                }
                if contract.status == ContractStatus::ReadyToTurnIn {
                    self.push_toast(
                        "CONTRACT READY",
                        &format!("{} — return to a Quest Board", contract.title),
                        INK_READY,
                        3.4,
                    );
                }
                sfx_cue.clone()
            }
            QuestS2C::ContractCompleted {
                payout,
                rank,
                sfx_cue,
            } => {
                self.rank_progress = *rank;
                self.active_contracts
                    .retain(|c| c.contract_id != payout.contract_id);
                if self.selected_contract_id == Some(payout.contract_id) {
                    self.selected_contract_id = self.active_contracts.first().map(|c| c.contract_id);
                }
                let heading = if payout.promoted {
                    format!("PROMOTED — RANK {}", payout.new_rank.letter())
                } else {
                    "CONTRACT COMPLETE".to_owned()
                };
                let subtitle = if payout.party_shared {
                    format!(
                        "+{} Marks, +{} Guild XP (Co-Op Party Payout)",
                        payout.marks_awarded, payout.xp_awarded
                    )
                } else {
                    format!(
                        "+{} Marks, +{} Guild XP",
                        payout.marks_awarded, payout.xp_awarded
                    )
                };
                self.push_toast(&heading, &subtitle, INK_GOLD, 3.8);

                if let Some(relic) = &payout.relic_reward {
                    self.relics.push(relic.clone());
                    self.push_toast(
                        &format!("RELIC — {}", relic.rarity.id().to_uppercase()),
                        &relic.display_name,
                        relic.rarity.color_rgb(),
                        4.0,
                    );
                }
                Some(sfx_cue.clone())
            }
            QuestS2C::ContractRemoved {
                contract_id,
                reason,
                ..
            } => {
                self.active_contracts.retain(|c| c.contract_id != *contract_id);
                if self.selected_contract_id == Some(*contract_id) {
                    self.selected_contract_id = self.active_contracts.first().map(|c| c.contract_id);
                }
                if !reason.is_empty() {
                    self.last_notice = Some(reason.clone());
                }
                None
            }
            QuestS2C::RelicAwarded { relic, sfx_cue } => {
                self.relics.push(relic.clone());
                self.push_toast(
                    &format!("RELIC FOUND — {}", relic.rarity.id().to_uppercase()),
                    &relic.display_name,
                    relic.rarity.color_rgb(),
                    4.2,
                );
                Some(sfx_cue.clone())
            }
            QuestS2C::TaleRecorded { tale, sfx_cue } => {
                if let Some(existing) = self.tales.iter_mut().find(|t| t.tale_id == tale.tale_id) {
                    *existing = tale.clone();
                } else {
                    self.tales.push(tale.clone());
                }
                self.push_toast(&tale.title, &tale.summary, INK_TALE, 4.0);
                Some(sfx_cue.clone())
            }
            QuestS2C::LampAndAmbience { lamps, ambience } => {
                let mut cue = None;
                for lamp in lamps {
                    if cue.is_none()
                        && let Some(ref sfx) = lamp.sfx_cue
                    {
                        cue = Some(sfx.clone());
                    }
                    self.tracked_lamps.insert(lamp.pos, lamp.clone());
                }
                if let Some(amb) = ambience {
                    self.active_district = amb.district;
                    self.in_capital = amb.is_capital;
                    if cue.is_none() {
                        cue = Some(amb.sound_event.clone());
                    }
                    self.pending_ambience_cues.push_back(amb.clone());
                }
                cue
            }
            QuestS2C::ActionRejected { message, sfx_cue } => {
                self.last_notice = Some(message.clone());
                self.push_toast("GUILD NOTICE", message, INK_WARN, 2.6);
                Some(sfx_cue.clone())
            }
        }
    }

    /// Applies an authoritative [`WorldMapS2C`] payload, updating fog-of-war tiles,
    /// discovered Region labels, pins, and Co-Op player markers.
    pub fn apply_world_map_s2c(&mut self, msg: &WorldMapS2C) -> Option<String> {
        match msg {
            WorldMapS2C::FullSync {
                regions,
                fog_tiles,
                pins,
            } => {
                self.discovered_regions.clone_from(regions);
                self.fog_tiles.clear();
                for tile in fog_tiles {
                    self.fog_tiles.insert((tile.tile_x, tile.tile_z), *tile);
                }
                self.pins.clone_from(pins);
                None
            }
            WorldMapS2C::FogRevealed {
                tiles,
                newly_discovered_region,
                sfx_cue,
            } => {
                for tile in tiles {
                    self.fog_tiles
                        .entry((tile.tile_x, tile.tile_z))
                        .and_modify(|cur| {
                            cur.reveal_mask |= tile.reveal_mask;
                            cur.dominant_kind = tile.dominant_kind;
                            cur.avg_height = tile.avg_height;
                        })
                        .or_insert(*tile);
                }
                if let Some(region) = newly_discovered_region {
                    if !self
                        .discovered_regions
                        .iter()
                        .any(|r| r.region_id == region.region_id)
                    {
                        self.discovered_regions.push(region.clone());
                    }
                    self.push_toast(
                        &format!("REGION CHARTED — {}", region.name.to_uppercase()),
                        &region.subtitle,
                        region.map_ink_rgb,
                        4.4,
                    );
                    return sfx_cue
                        .clone()
                        .or_else(|| Some(SFX_UI_DISCOVER.to_owned()));
                }
                sfx_cue.clone()
            }
            WorldMapS2C::PinAdded { pin, sfx_cue } => {
                if let Some(existing) = self.pins.iter_mut().find(|p| p.pin_id == pin.pin_id) {
                    *existing = pin.clone();
                } else {
                    self.pins.push(pin.clone());
                }
                sfx_cue.clone()
            }
            WorldMapS2C::PinRemoved { pin_id } => {
                self.pins.retain(|p| p.pin_id != *pin_id);
                None
            }
            WorldMapS2C::PlayerPinsUpdated { players } => {
                self.party_player_pins.clone_from(players);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use guildmark_protocol::d2_contracts::{
        ContractKind, ContractRewardPayout, LampState, RelicAffix, RelicId, SFX_AMB_HARBOUR_WATER,
        SFX_LAMP_LIGHT, SFX_MARKS_RECOVER, SFX_TALE_BEGIN, SFX_UI_SEAL, TaleStatus,
    };
    use guildmark_world::RegionKind;

    fn sample_contract(id: u64, pinned: bool, deadline_tick: i64, status: ContractStatus) -> ActiveContractSummary {
        ActiveContractSummary {
            contract_id: id,
            offer_id: id + 100,
            board_id: 1,
            kind: ContractKind::Hunt,
            rank: AdventurerRank::E,
            is_trial: false,
            status,
            poster: "Maren the Weaponsmith".into(),
            title: format!("Hunt Contract #{id}"),
            target_key: "minecraft:zombie".into(),
            progress: if status == ContractStatus::ReadyToTurnIn { 5 } else { 2 },
            required_count: 5,
            reward_marks: 15,
            reward_xp: 150,
            deadline_tick,
            destination: Some([120, 70, -80]),
            story_key: String::new(),
            pinned,
            shared_party: true,
            participant_count: 2,
        }
    }

    #[test]
    fn hud_pinned_tracker_and_ledger_transitions() {
        let mut client = ContractsAndMapClientState::new();

        // Sync 4 contracts -> pinned tracker shows at most 3, pinned & soonest-deadline first.
        let sync = QuestS2C::LedgerSync {
            rank: GuildRankProgress {
                level: 3,
                xp: 50,
                rank: AdventurerRank::F,
                completed_contracts: 2,
                guild_marks: 90,
            },
            active: vec![
                sample_contract(1, false, 50_000, ContractStatus::Active),
                sample_contract(2, true, 90_000, ContractStatus::Active),
                sample_contract(3, false, 30_000, ContractStatus::ReadyToTurnIn),
                sample_contract(4, true, 40_000, ContractStatus::Active),
            ],
            relics: Vec::new(),
            tales: Vec::new(),
        };
        assert!(client.apply_quest_s2c(&sync).is_none());
        assert_eq!(client.trial_ready(), Some(AdventurerRank::E));

        let rows = client.pinned_tracker_rows();
        assert_eq!(rows.len(), MAX_PINNED_TRACKER_ROWS);
        assert_eq!(rows[0].contract_id, 4); // pinned + earlier deadline
        assert_eq!(rows[1].contract_id, 2); // pinned
        assert_eq!(rows[2].contract_id, 3); // ready to turn in
        assert_eq!(rows[2].status_text, "Ready to Turn In");

        // Complete contract 3 with independent Relic reward & Rank E promotion.
        let relic = RelicSummary {
            id: RelicId::new(11),
            base_item_key: "minecraft:diamond_sword".into(),
            display_name: "Vampiric Diamond Sword".into(),
            rarity: RelicRarity::Rare,
            affixes: vec![RelicAffix::Lifesteal, RelicAffix::Keen],
            enchant_level: 20,
            source_table: "guildmark:contract_cache".into(),
        };
        let done = QuestS2C::ContractCompleted {
            payout: ContractRewardPayout {
                contract_id: 3,
                marks_awarded: 15,
                xp_awarded: 150,
                new_rank: AdventurerRank::E,
                promoted: true,
                relic_reward: Some(relic),
                party_shared: true,
            },
            rank: GuildRankProgress {
                level: 4,
                xp: 75,
                rank: AdventurerRank::E,
                completed_contracts: 3,
                guild_marks: 105,
            },
            sfx_cue: SFX_MARKS_RECOVER.into(),
        };
        assert_eq!(
            client.apply_quest_s2c(&done).as_deref(),
            Some(SFX_MARKS_RECOVER)
        );
        assert_eq!(client.active_contracts.len(), 3);
        assert_eq!(client.relics.len(), 1);
        assert_eq!(client.rank_progress.rank, AdventurerRank::E);

        // Two toasts enqueued: promotion toast active, relic toast queued behind it!
        assert!(client.active_toast.is_some());
        assert_eq!(client.toast_queue.len(), 1);
        for _ in 0..80 {
            client.tick(0.05);
        }
        assert!(
            client
                .active_toast
                .as_ref()
                .is_some_and(|t| t.title.contains("RELIC"))
        );

        let ledger = client.ledger_view();
        assert_eq!(ledger.relics.len(), 1);
        assert_eq!(ledger.rank.guild_marks, 105);
    }

    #[test]
    fn world_map_toggle_pan_zoom_fog_regions_and_pins() {
        let mut client = ContractsAndMapClientState::new();
        assert!(!client.map_open);

        // Toggle open via `M`.
        let (pkt, cue) = client.toggle_map();
        assert!(client.map_open);
        assert_eq!(pkt, WorldMapC2S::SetMapOpen { open: true });
        assert_eq!(cue, SFX_UI_PAGE);

        // Pan & zoom smoothly.
        client.center_on(100.0, 200.0);
        assert!(client.zoom_in());
        for _ in 0..40 {
            client.tick(0.05);
        }
        assert!((client.map_scale - 2.0).abs() < 0.01);
        let (sx, sy) = client.world_to_screen(120.0, 210.0, 400.0, 300.0);
        let (wx, wz) = client.screen_to_world(sx, sy, 400.0, 300.0);
        assert!((wx - 120.0).abs() < 0.05);
        assert!((wz - 210.0).abs() < 0.05);

        client.pan_map(40.0, -20.0);
        assert!((client.map_center_x - 80.0).abs() < 0.5);
        assert!((client.map_center_z - 210.0).abs() < 0.5);

        // Reveal fog tile & discover Marsh region.
        let (tx, tz, bit) = FogTileCoord::cell_coords(1620, -480);
        let reveal = WorldMapS2C::FogRevealed {
            tiles: vec![FogTileCoord {
                tile_x: tx,
                tile_z: tz,
                reveal_mask: 1u64 << bit,
                dominant_kind: RegionKind::Marsh,
                avg_height: 67,
            }],
            newly_discovered_region: Some(DiscoveredRegionSummary {
                region_id: 8001,
                kind: RegionKind::Marsh,
                name: "The Drowned Fens".into(),
                subtitle: "Rotting Marsh".into(),
                label_x: 1620,
                label_z: -480,
                map_ink_rgb: RegionKind::Marsh.map_ink(),
                discovered_by: "Alice".into(),
                discovered_at: 1_730_000_000,
            }),
            sfx_cue: Some(SFX_UI_DISCOVER.into()),
        };
        assert_eq!(
            client.apply_world_map_s2c(&reveal).as_deref(),
            Some(SFX_UI_DISCOVER)
        );
        assert!(client.is_block_revealed(1620, -480));
        assert!(!client.is_block_revealed(-5000, -5000));
        assert_eq!(client.discovered_regions.len(), 1);

        // Add & remove a map pin.
        let pin = MapPin {
            pin_id: 7,
            kind: PinKind::Custom,
            x: 1620,
            z: -480,
            color_rgb: PIN_COLOR_PALETTE[0],
            label: "Camp".into(),
            shared: true,
            owner_uuid: Some("player-alice".into()),
        };
        let _ = client.apply_world_map_s2c(&WorldMapS2C::PinAdded {
            pin,
            sfx_cue: Some(SFX_UI_SELECT.into()),
        });
        assert_eq!(client.world_map_view().pins.len(), 1);
        let _ = client.apply_world_map_s2c(&WorldMapS2C::PinRemoved { pin_id: 7 });
        assert_eq!(client.world_map_view().pins.len(), 0);
    }

    #[test]
    fn tale_toasts_and_ambient_lamp_cues() {
        let mut client = ContractsAndMapClientState::new();
        let tale = TaleEntry {
            tale_id: "lantern".into(),
            title: "The Dusk Lamplighter".into(),
            summary: "A watchman walks the avenues at sunset.".into(),
            region_name: "Ambervale".into(),
            status: TaleStatus::Active,
            step: 1,
            total_steps: 3,
            discovered_at: 1_730_000_000,
        };
        assert_eq!(
            client
                .apply_quest_s2c(&QuestS2C::TaleRecorded {
                    tale,
                    sfx_cue: SFX_TALE_BEGIN.into(),
                })
                .as_deref(),
            Some(SFX_TALE_BEGIN)
        );
        assert_eq!(client.tales.len(), 1);

        let amb = QuestS2C::LampAndAmbience {
            lamps: vec![AmbientLampUpdate {
                pos: [12, 70, 24],
                soul: false,
                state: LampState::Catching,
                sfx_cue: Some(SFX_LAMP_LIGHT.into()),
            }],
            ambience: Some(AmbientCueEvent {
                district: AmbienceDistrict::Harbour,
                is_capital: true,
                region_kind: RegionKind::Sea,
                sound_event: SFX_AMB_HARBOUR_WATER.into(),
                volume: 0.75,
                pitch: 1.0,
                pos: None,
            }),
        };
        assert_eq!(
            client.apply_quest_s2c(&amb).as_deref(),
            Some(SFX_LAMP_LIGHT)
        );
        assert_eq!(client.active_district, AmbienceDistrict::Harbour);
        assert!(client.in_capital);
        assert_eq!(
            client.pop_ambience_cue().map(|c| c.sound_event),
            Some(SFX_AMB_HARBOUR_WATER.to_owned())
        );

        // Verify contract update cue & pin toggle builder.
        let upd = QuestS2C::ContractUpdated {
            contract: sample_contract(99, false, 80_000, ContractStatus::Active),
            sfx_cue: Some(SFX_UI_SEAL.into()),
            notice: "Accepted".into(),
        };
        assert_eq!(client.apply_quest_s2c(&upd).as_deref(), Some(SFX_UI_SEAL));
        assert_eq!(
            client.toggle_pin_contract(99),
            Some(QuestC2S::PinContract {
                contract_id: 99,
                pinned: true,
            })
        );
    }
}
