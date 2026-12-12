//! Client-side Slice D3 Living World UI state owned by `GuildmarkClientState`:
//! - Over-the-shoulder voiced NPC dialogue panel (speaker portrait/role, subtitle, `.ogg` cue,
//!   branching choice selection, and Co-Op observe & party vote tallies)
//! - Village overview, local Market / Trade ledger, and Guild Mark balance sync
//! - Road-Coach fast-travel menu and Co-Op party follow-coach offer prompt
//! - Active Festival & Village Siege banners
//! - Player Homestead claim, construction progress, and upkeep status

use guildmark_protocol::d3_world::{
    ActiveSiegeSummary, CaravanPhase, CoachStopSummary, DialogueC2S, DialogueChoice,
    DialogueFamiliarity, DialogueLine, DialogueS2C, DialogueVoteEntry, FestivalKind,
    HomesteadSummary, MarketGoodQuote, SettlementC2S, SettlementS2C, SiegePhase,
    TownRole, TradeGood, VillageSummary, VillageTownspersonSummary, VoiceTimbre,
};

/// Over-the-shoulder voiced NPC dialogue panel state (`TalkClient`).
#[derive(Clone, Debug)]
pub struct DialoguePanelState {
    /// Whether the over-the-shoulder dialogue camera & plate are open.
    pub open: bool,
    /// Active server dialogue session ID.
    pub session_id: u64,
    /// Speaking Townsfolk entity ID.
    pub entity_id: i32,
    /// Owning village identifier.
    pub village_id: i64,
    /// Speaker display name (e.g. `"Mara Thatch"`).
    pub speaker_name: String,
    /// Speaker civic occupation.
    pub speaker_role: TownRole,
    /// Speaker epithet (e.g. `"Baker of Ashbrook"`).
    pub speaker_epithet: String,
    /// Logical portrait texture key derived from role & timbre.
    pub portrait_key: String,
    /// Recorded voice bank timbre.
    pub timbre: VoiceTimbre,
    /// Speaker familiarity with the local player.
    pub familiarity: DialogueFamiliarity,
    /// UUID of the player leading the conversation.
    pub leader_uuid: String,
    /// `true` when the local player is observing a party member's conversation.
    pub observer_mode: bool,
    /// `true` when Co-Op party choice voting is enabled.
    pub party_vote_active: bool,
    /// Current turn serial number.
    pub serial: u32,
    /// Sequenced voiced utterances in the current turn.
    pub lines: Vec<DialogueLine>,
    /// Index of the currently playing subtitle line in `lines`.
    pub active_line_idx: usize,
    /// Elapsed playback seconds on the active line.
    pub line_elapsed_secs: f32,
    /// Available branching choices for this turn.
    pub choices: Vec<DialogueChoice>,
    /// Highlighted choice index for keyboard/gamepad navigation.
    pub selected_choice_idx: usize,
    /// `true` if the NPC is speaking their farewell before closing.
    pub closing: bool,
    /// Seconds remaining before a finished closing turn auto-hides the panel.
    pub closing_timer_secs: f32,
    /// Remaining Co-Op party vote countdown in seconds.
    pub vote_remaining_secs: f32,
    /// Live Co-Op party vote counts per choice.
    pub vote_tallies: Vec<DialogueVoteEntry>,
    /// Choice ID the local player has voted for in the current turn, if any.
    pub local_voted_choice_id: Option<String>,
    /// Winning choice ID once a party vote resolves.
    pub winning_choice_id: Option<String>,
    /// Next verified `.ogg` voice event key waiting to be played by the client audio mixer.
    pub pending_voice_cue: Option<String>,
}

impl Default for DialoguePanelState {
    fn default() -> Self {
        Self {
            open: false,
            session_id: 0,
            entity_id: 0,
            village_id: 0,
            speaker_name: String::new(),
            speaker_role: TownRole::Citizen,
            speaker_epithet: String::new(),
            portrait_key: String::new(),
            timbre: VoiceTimbre::Man,
            familiarity: DialogueFamiliarity::Stranger,
            leader_uuid: String::new(),
            observer_mode: false,
            party_vote_active: false,
            serial: 0,
            lines: Vec::new(),
            active_line_idx: 0,
            line_elapsed_secs: 0.0,
            choices: Vec::new(),
            selected_choice_idx: 0,
            closing: false,
            closing_timer_secs: 0.0,
            vote_remaining_secs: 0.0,
            vote_tallies: Vec::new(),
            local_voted_choice_id: None,
            winning_choice_id: None,
            pending_voice_cue: None,
        }
    }
}

impl DialoguePanelState {
    /// Currently visible subtitle text and optional unvoiced detail line.
    #[must_use]
    pub fn active_subtitle(&self) -> Option<(&str, Option<&str>)> {
        let line = self.lines.get(self.active_line_idx)?;
        Some((line.text.as_str(), line.detail.as_deref()))
    }

    /// Consumes the next queued `.ogg` voice event key for playback.
    pub fn take_pending_voice_cue(&mut self) -> Option<String> {
        self.pending_voice_cue.take()
    }

    /// Moves the choice cursor to the next enabled choice.
    pub fn select_next_choice(&mut self) {
        if !self.choices.is_empty() {
            self.selected_choice_idx = (self.selected_choice_idx + 1) % self.choices.len();
        }
    }

    /// Moves the choice cursor to the previous choice.
    pub fn select_prev_choice(&mut self) {
        if !self.choices.is_empty() {
            self.selected_choice_idx =
                (self.selected_choice_idx + self.choices.len() - 1) % self.choices.len();
        }
    }

    /// Number of Co-Op party votes currently cast for `choice_id`.
    #[must_use]
    pub fn votes_for_choice(&self, choice_id: &str) -> u16 {
        self.vote_tallies
            .iter()
            .find(|v| v.choice_id == choice_id)
            .map_or(0, |v| v.votes)
    }

    /// Confirms the highlighted dialogue choice, returning `DialogueC2S::CastPartyVote` when
    /// Co-Op party voting is active or `DialogueC2S::PickChoice` in Solo mode.
    pub fn confirm_selected_choice(&mut self) -> Option<DialogueC2S> {
        if !self.open || self.closing {
            return None;
        }
        let choice = self.choices.get(self.selected_choice_idx)?;
        if choice.disabled {
            return None;
        }
        if self.party_vote_active {
            self.local_voted_choice_id = Some(choice.id.clone());
            Some(DialogueC2S::CastPartyVote {
                session_id: self.session_id,
                serial: self.serial,
                choice_id: choice.id.clone(),
            })
        } else if !self.observer_mode {
            Some(DialogueC2S::PickChoice {
                session_id: self.session_id,
                serial: self.serial,
                choice_id: choice.id.clone(),
            })
        } else {
            None
        }
    }

    /// Closes the dialogue panel locally and emits `DialogueC2S::Close` (or un-observes in Co-Op).
    pub fn close_panel(&mut self) -> Option<DialogueC2S> {
        if !self.open {
            return None;
        }
        let sid = self.session_id;
        let obs = self.observer_mode;
        self.open = false;
        self.closing = false;
        self.lines.clear();
        self.choices.clear();
        self.vote_tallies.clear();
        if obs {
            Some(DialogueC2S::ObserveSession {
                session_id: sid,
                join: false,
            })
        } else {
            Some(DialogueC2S::Close { session_id: sid })
        }
    }

    fn tick(&mut self, dt_secs: f32) {
        if !self.open || dt_secs <= 0.0 {
            return;
        }
        if self.vote_remaining_secs > 0.0 {
            self.vote_remaining_secs = (self.vote_remaining_secs - dt_secs).max(0.0);
        }
        if let Some(current) = self.lines.get(self.active_line_idx) {
            self.line_elapsed_secs += dt_secs;
            let dur = (f32::from(current.duration_ticks) * 0.05 + 0.30).max(0.6);
            if self.line_elapsed_secs >= dur && self.active_line_idx + 1 < self.lines.len() {
                self.active_line_idx += 1;
                self.line_elapsed_secs = 0.0;
                if let Some(next_line) = self.lines.get(self.active_line_idx)
                    && !next_line.voice_key.is_empty()
                {
                    self.pending_voice_cue = Some(next_line.voice_key.clone());
                }
            } else if self.closing
                && self.active_line_idx + 1 >= self.lines.len()
                && self.line_elapsed_secs >= dur
            {
                self.closing_timer_secs -= dt_secs;
                if self.closing_timer_secs <= 0.0 {
                    self.open = false;
                    self.closing = false;
                }
            }
        }
    }
}

/// Village market & stall trading ledger UI state (`MarketClient`).
#[derive(Clone, Debug)]
pub struct SettlementMarketUiState {
    /// Whether the market ledger screen is open.
    pub open: bool,
    /// Village identifier currently displayed.
    pub village_id: i64,
    /// Village display name.
    pub village_name: String,
    /// Player's synced Guild Marks balance.
    pub player_marks: i64,
    /// Player's standing with this village.
    pub standing: i32,
    /// Live tradeable commodity quotes.
    pub quotes: Vec<MarketGoodQuote>,
    /// Highlighted commodity row index.
    pub selected_good_idx: usize,
    /// Lot multiplier (`1..=16`) for buy/sell buttons.
    pub lot_quantity: u16,
    /// Most recent trade feedback message.
    pub last_trade_notice: Option<String>,
    /// Whether the most recent trade succeeded.
    pub last_trade_accepted: bool,
}

impl Default for SettlementMarketUiState {
    fn default() -> Self {
        Self {
            open: false,
            village_id: 0,
            village_name: String::new(),
            player_marks: 0,
            standing: 0,
            quotes: Vec::new(),
            selected_good_idx: 0,
            lot_quantity: 1,
            last_trade_notice: None,
            last_trade_accepted: true,
        }
    }
}

impl SettlementMarketUiState {
    /// Currently selected commodity quote row.
    #[must_use]
    pub fn selected_quote(&self) -> Option<&MarketGoodQuote> {
        self.quotes.get(self.selected_good_idx)
    }

    /// Highlights a specific commodity by [`TradeGood`] if listed.
    pub fn select_good(&mut self, good: TradeGood) -> bool {
        if let Some(idx) = self.quotes.iter().position(|q| q.good == good) {
            self.selected_good_idx = idx;
            true
        } else {
            false
        }
    }

    /// Sets the number of lots per trade click (`1..=16`).
    pub fn set_lot_quantity(&mut self, lots: u16) {
        self.lot_quantity = lots.clamp(1, 16);
    }

    /// Builds a `SettlementC2S::TradeBuy` packet for the selected good if affordable & in stock.
    #[must_use]
    pub fn request_buy_selected(&self) -> Option<SettlementC2S> {
        if !self.open {
            return None;
        }
        let q = self.selected_quote()?;
        let qty = u32::from(q.buy_lot_count).saturating_mul(u32::from(self.lot_quantity));
        let cost = i64::from(q.buy_lot_marks).saturating_mul(i64::from(self.lot_quantity));
        if qty == 0 || q.stock < qty || self.player_marks < cost {
            return None;
        }
        Some(SettlementC2S::TradeBuy {
            village_id: self.village_id,
            good: q.good,
            lots: self.lot_quantity,
        })
    }

    /// Builds a `SettlementC2S::TradeSell` packet for the selected good if the market wants more.
    #[must_use]
    pub fn request_sell_selected(&self) -> Option<SettlementC2S> {
        if !self.open {
            return None;
        }
        let q = self.selected_quote()?;
        if q.sell_lot_count == 0 {
            return None;
        }
        Some(SettlementC2S::TradeSell {
            village_id: self.village_id,
            good: q.good,
            lots: self.lot_quantity,
        })
    }
}

/// Active Co-Op prompt to ride a departing party member's road-coach.
#[derive(Clone, Debug, PartialEq)]
pub struct CoachFollowBanner {
    /// Leader player's display name.
    pub leader_name: String,
    /// Destination village name.
    pub dest_name: String,
    /// Guild Marks fare required on this player's own purse.
    pub fare_marks: u32,
    /// Remaining seconds before the coach leaves the village gate.
    pub remaining_secs: f32,
}

/// Road-coach fast-travel destination menu state (`CoachPayloads`).
#[derive(Clone, Debug, Default)]
pub struct CoachMenuState {
    /// Whether the coach destination picker is open.
    pub open: bool,
    /// Departure village identifier.
    pub from_village_id: i64,
    /// Reachable finished Trade Road stops.
    pub stops: Vec<CoachStopSummary>,
    /// Selected destination index.
    pub selected_stop_idx: usize,
    /// Optional Co-Op follow-coach prompt from a nearby party member.
    pub party_follow_offer: Option<CoachFollowBanner>,
    /// Most recent arrival or rejection status notice.
    pub last_travel_notice: Option<String>,
}

impl CoachMenuState {
    /// Currently highlighted road-coach destination.
    #[must_use]
    pub fn selected_stop(&self) -> Option<&CoachStopSummary> {
        self.stops.get(self.selected_stop_idx)
    }

    /// Advances destination cursor.
    pub fn select_next(&mut self) {
        if !self.stops.is_empty() {
            self.selected_stop_idx = (self.selected_stop_idx + 1) % self.stops.len();
        }
    }

    /// Builds a `SettlementC2S::RideCoach` packet for the selected destination if affordable.
    #[must_use]
    pub fn request_ride_selected(&self, player_marks: i64) -> Option<SettlementC2S> {
        if !self.open {
            return None;
        }
        let stop = self.selected_stop()?;
        if player_marks < i64::from(stop.fare_marks) {
            return None;
        }
        Some(SettlementC2S::RideCoach {
            from_village_id: self.from_village_id,
            road_id: stop.road_id,
            dest_x: stop.dest_x,
            dest_z: stop.dest_z,
        })
    }

    /// Accepts an active Co-Op party follow-coach offer if unexpired and affordable.
    pub fn accept_party_follow(&mut self, player_marks: i64) -> Option<SettlementC2S> {
        let offer = self.party_follow_offer.as_ref()?;
        if offer.remaining_secs <= 0.0 || player_marks < i64::from(offer.fare_marks) {
            return None;
        }
        self.party_follow_offer = None;
        Some(SettlementC2S::FollowPartyCoach)
    }

    fn tick(&mut self, dt_secs: f32) {
        if let Some(ref mut offer) = self.party_follow_offer {
            offer.remaining_secs -= dt_secs;
            if offer.remaining_secs <= 0.0 {
                self.party_follow_offer = None;
            }
        }
    }
}

/// Calligraphic Festival / Market Day HUD banner state.
#[derive(Clone, Debug, PartialEq)]
pub struct FestivalBannerState {
    /// Village identifier hosting the celebration.
    pub village_id: i64,
    /// Village display name.
    pub village_name: String,
    /// Seasonal Grand Festival kind.
    pub kind: FestivalKind,
    /// `true` for a weekly Market Day; `false` for a Grand Festival.
    pub market_day: bool,
    /// Contract payout bonus percentage (canonically `25%`).
    pub contract_bonus_pct: u8,
    /// Displayed banner headline.
    pub banner_message: String,
    /// Signature RGB accent color.
    pub accent_rgb: u32,
    /// Seconds elapsed since banner appeared.
    pub elapsed_secs: f32,
    /// Total visible duration in seconds.
    pub total_secs: f32,
}

impl FestivalBannerState {
    /// Smooth fade-in / fade-out alpha (`0.0..=1.0`).
    #[must_use]
    pub fn alpha(&self) -> f32 {
        let fade_in = (self.elapsed_secs / 0.45).clamp(0.0, 1.0);
        let fade_out = ((self.total_secs - self.elapsed_secs) / 0.90).clamp(0.0, 1.0);
        fade_in.min(fade_out).clamp(0.0, 1.0)
    }
}

/// Active village siege boss-bar / defense banner state.
#[derive(Clone, Debug, PartialEq)]
pub struct SiegeBannerState {
    /// Besieged village identifier.
    pub village_id: i64,
    /// Besieged village display name.
    pub village_name: String,
    /// Authoritative siege metrics.
    pub siege: ActiveSiegeSummary,
    /// Banner callout headline.
    pub banner_message: String,
    /// Seconds remaining to hold a resolved (`Won`/`Lost`) banner before hiding.
    pub resolve_hold_secs: f32,
}

impl SiegeBannerState {
    /// Returns `true` while raiders are still attacking or assembling.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        matches!(self.siege.phase, SiegePhase::Warning | SiegePhase::Active)
    }

    /// Wave progress ratio (`0.0..=1.0`) for rendering the siege defense bar.
    #[must_use]
    pub fn wave_progress(&self) -> f32 {
        if self.siege.total_waves == 0 {
            return 0.0;
        }
        (f32::from(self.siege.wave) / f32::from(self.siege.total_waves)).clamp(0.0, 1.0)
    }
}

/// Player homestead ledger and upgrade status view model.
#[derive(Clone, Debug, Default)]
pub struct HomesteadStatusUi {
    /// All known player homesteads synced from the server.
    pub homesteads: Vec<HomesteadSummary>,
    /// Currently inspected homestead ID.
    pub active_homestead_id: Option<i64>,
    /// Most recent claim/upgrade/supply notice.
    pub last_notice: Option<String>,
}

impl HomesteadStatusUi {
    /// Returns the currently focused homestead summary, if any.
    #[must_use]
    pub fn active_homestead(&self) -> Option<&HomesteadSummary> {
        let id = self.active_homestead_id?;
        self.homesteads.iter().find(|h| h.homestead_id == id)
    }

    /// Builds a `SettlementC2S::ClaimHomestead` request.
    #[must_use]
    pub const fn request_claim(
        village_id: Option<i64>,
        x: i32,
        y: i32,
        z: i32,
        facing: u8,
    ) -> SettlementC2S {
        SettlementC2S::ClaimHomestead {
            village_id,
            x,
            y,
            z,
            facing,
        }
    }

    /// Builds a `SettlementC2S::UpgradeHomestead` request for the active homestead's next tier.
    #[must_use]
    pub fn request_next_upgrade(&self) -> Option<SettlementC2S> {
        let h = self.active_homestead()?;
        if h.tier != h.target_tier {
            return None;
        }
        let next = h.tier.next_tier()?;
        Some(SettlementC2S::UpgradeHomestead {
            homestead_id: h.homestead_id,
            target_tier: next,
        })
    }
}

/// Lightweight caravan update tracked for regional map / HUD indicators.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaravanStatusEntry {
    pub caravan_id: u64,
    pub origin_village_id: i64,
    pub dest_village_id: i64,
    pub road_id: u32,
    pub phase: CaravanPhase,
    pub progress: f32,
    pub primary_good: TradeGood,
    pub cargo_units: u16,
}

/// Complete client-side Slice D3 Living World UI state owned by [`crate::GuildmarkClientState`].
#[derive(Clone, Debug, Default)]
pub struct LivingWorldClientState {
    /// Overview of the village the player is currently inside or inspecting.
    pub current_village: Option<VillageSummary>,
    /// Townsfolk roster for `current_village`.
    pub nearby_townsfolk: Vec<VillageTownspersonSummary>,
    /// Over-the-shoulder voiced NPC dialogue panel & Co-Op party vote state.
    pub dialogue: DialoguePanelState,
    /// Local market & trade ledger UI state.
    pub market: SettlementMarketUiState,
    /// Road-coach fast-travel menu & Co-Op follow offer state.
    pub coach: CoachMenuState,
    /// Active Festival or Market Day HUD banner.
    pub festival_banner: Option<FestivalBannerState>,
    /// Active or recently resolved Village Siege banner.
    pub siege_banner: Option<SiegeBannerState>,
    /// Player homestead status & upgrade controls.
    pub homesteads: HomesteadStatusUi,
    /// Recently observed trade caravans along connected roads.
    pub caravans: Vec<CaravanStatusEntry>,
    /// Verified Guildmark sound/voice keys queued for client playback.
    pub pending_sfx_cues: Vec<String>,
}

impl LivingWorldClientState {
    /// Creates an empty Living World client UI state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Drains queued sound/voice event keys to feed into `MusicController::play_cue`.
    pub fn drain_sfx_cues(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_sfx_cues)
    }

    /// Advances dialogue subtitle timing, Co-Op vote timers, coach follow countdown, and banners.
    pub fn tick(&mut self, dt_secs: f32) {
        if dt_secs <= 0.0 {
            return;
        }
        self.dialogue.tick(dt_secs);
        if let Some(cue) = self.dialogue.take_pending_voice_cue() {
            self.pending_sfx_cues.push(cue);
        }
        self.coach.tick(dt_secs);

        if let Some(ref mut fb) = self.festival_banner {
            fb.elapsed_secs += dt_secs;
            if fb.elapsed_secs >= fb.total_secs {
                self.festival_banner = None;
            }
        }
        if let Some(ref mut sb) = self.siege_banner
            && !sb.is_active()
        {
            sb.resolve_hold_secs -= dt_secs;
            if sb.resolve_hold_secs <= 0.0 {
                self.siege_banner = None;
            }
        }
    }

    /// Applies an authoritative `DialogueS2C` packet, returning any immediate `.ogg` voice cue to play.
    #[allow(clippy::too_many_lines)]
    pub fn apply_dialogue_s2c(&mut self, msg: &DialogueS2C) -> Option<String> {
        match msg {
            DialogueS2C::Opened {
                session_id,
                entity_id,
                village_id,
                speaker_name,
                speaker_role,
                speaker_epithet,
                timbre,
                familiarity,
                leader_uuid,
                observer_mode,
                party_vote_active,
            } => {
                self.dialogue = DialoguePanelState {
                    open: true,
                    session_id: *session_id,
                    entity_id: *entity_id,
                    village_id: *village_id,
                    speaker_name: speaker_name.clone(),
                    speaker_role: *speaker_role,
                    speaker_epithet: speaker_epithet.clone(),
                    portrait_key: format!(
                        "townsfolk/portrait_{}_{}",
                        speaker_role.id(),
                        timbre.id()
                    ),
                    timbre: *timbre,
                    familiarity: *familiarity,
                    leader_uuid: leader_uuid.clone(),
                    observer_mode: *observer_mode,
                    party_vote_active: *party_vote_active,
                    serial: 0,
                    lines: Vec::new(),
                    active_line_idx: 0,
                    line_elapsed_secs: 0.0,
                    choices: Vec::new(),
                    selected_choice_idx: 0,
                    closing: false,
                    closing_timer_secs: 0.0,
                    vote_remaining_secs: 0.0,
                    vote_tallies: Vec::new(),
                    local_voted_choice_id: None,
                    winning_choice_id: None,
                    pending_voice_cue: None,
                };
                None
            }
            DialogueS2C::Say {
                session_id,
                serial,
                lines,
                choices,
                closing,
                vote_deadline_ticks,
                vote_tallies,
            } => {
                if self.dialogue.open && self.dialogue.session_id != *session_id {
                    return None;
                }
                self.dialogue.open = true;
                self.dialogue.session_id = *session_id;
                self.dialogue.serial = *serial;
                self.dialogue.lines.clone_from(lines);
                self.dialogue.active_line_idx = 0;
                self.dialogue.line_elapsed_secs = 0.0;
                self.dialogue.choices.clone_from(choices);
                self.dialogue.selected_choice_idx = 0;
                self.dialogue.closing = *closing;
                self.dialogue.closing_timer_secs = if *closing { 1.4 } else { 0.0 };
                self.dialogue.vote_remaining_secs = f32::from(*vote_deadline_ticks) * 0.05;
                self.dialogue.vote_tallies.clone_from(vote_tallies);
                self.dialogue.local_voted_choice_id = None;
                self.dialogue.winning_choice_id = None;

                let first_voice = lines
                    .first()
                    .filter(|l| !l.voice_key.is_empty())
                    .map(|l| l.voice_key.clone());
                if let Some(ref cue) = first_voice {
                    self.pending_sfx_cues.push(cue.clone());
                }
                first_voice
            }
            DialogueS2C::VoteUpdate {
                session_id,
                serial,
                remaining_ticks,
                vote_tallies,
                winning_choice_id,
            } => {
                if !self.dialogue.open
                    || self.dialogue.session_id != *session_id
                    || self.dialogue.serial != *serial
                {
                    return None;
                }
                self.dialogue.vote_remaining_secs = f32::from(*remaining_ticks) * 0.05;
                self.dialogue.vote_tallies.clone_from(vote_tallies);
                self.dialogue.winning_choice_id.clone_from(winning_choice_id);
                None
            }
            DialogueS2C::Closed { session_id, .. } => {
                if self.dialogue.session_id == *session_id {
                    self.dialogue.open = false;
                    self.dialogue.closing = false;
                    self.dialogue.choices.clear();
                    self.dialogue.vote_tallies.clear();
                }
                None
            }
        }
    }

    /// Applies an authoritative `SettlementS2C` packet, returning any verified SFX/music cue to play.
    #[allow(clippy::too_many_lines)]
    pub fn apply_settlement_s2c(&mut self, msg: &SettlementS2C) -> Option<String> {
        match msg {
            SettlementS2C::VillageOverview {
                summary,
                townsfolk,
                coach_stops,
            } => {
                self.current_village = Some(summary.clone());
                self.nearby_townsfolk.clone_from(townsfolk);
                self.coach.from_village_id = summary.village_id;
                self.coach.stops.clone_from(coach_stops);
                if self.coach.selected_stop_idx >= self.coach.stops.len() {
                    self.coach.selected_stop_idx = 0;
                }
                if let Some(ref siege) = summary.active_siege {
                    self.siege_banner = Some(SiegeBannerState {
                        village_id: summary.village_id,
                        village_name: summary.name.clone(),
                        siege: *siege,
                        banner_message: format!(
                            "{} under siege — Wave {}/{}",
                            summary.name, siege.wave, siege.total_waves
                        ),
                        resolve_hold_secs: 4.0,
                    });
                }
                None
            }
            SettlementS2C::MarketSnapshot {
                village_id,
                village_name,
                player_marks,
                standing,
                quotes,
            } => {
                self.market.open = true;
                self.market.village_id = *village_id;
                self.market.village_name.clone_from(village_name);
                self.market.player_marks = *player_marks;
                self.market.standing = *standing;
                self.market.quotes.clone_from(quotes);
                if self.market.selected_good_idx >= self.market.quotes.len() {
                    self.market.selected_good_idx = 0;
                }
                None
            }
            SettlementS2C::TradeResult {
                village_id,
                good,
                new_player_marks,
                new_stock,
                accepted,
                message,
                sfx_cue,
                ..
            } => {
                self.market.player_marks = *new_player_marks;
                self.market.last_trade_notice = Some(message.clone());
                self.market.last_trade_accepted = *accepted;
                if self.market.village_id == *village_id
                    && let Some(row) = self.market.quotes.iter_mut().find(|q| q.good == *good)
                {
                    row.stock = *new_stock;
                }
                if let Some(cue) = sfx_cue {
                    self.pending_sfx_cues.push(cue.clone());
                }
                sfx_cue.clone()
            }
            SettlementS2C::CoachStops {
                from_village_id,
                stops,
            } => {
                self.coach.open = true;
                self.coach.from_village_id = *from_village_id;
                self.coach.stops.clone_from(stops);
                if self.coach.selected_stop_idx >= self.coach.stops.len() {
                    self.coach.selected_stop_idx = 0;
                }
                None
            }
            SettlementS2C::CoachTravelResult {
                accepted,
                new_player_marks,
                message,
                sfx_cue,
                ..
            } => {
                self.market.player_marks = *new_player_marks;
                self.coach.last_travel_notice = Some(message.clone());
                if *accepted {
                    self.coach.open = false;
                }
                if let Some(cue) = sfx_cue {
                    self.pending_sfx_cues.push(cue.clone());
                }
                sfx_cue.clone()
            }
            SettlementS2C::CoachPartyOffer {
                leader_name,
                dest_name,
                fare_marks,
                expires_ticks,
            } => {
                self.coach.party_follow_offer = Some(CoachFollowBanner {
                    leader_name: leader_name.clone(),
                    dest_name: dest_name.clone(),
                    fare_marks: *fare_marks,
                    remaining_secs: f32::from(*expires_ticks) * 0.05,
                });
                let cue = "caravan.bells".to_owned();
                self.pending_sfx_cues.push(cue.clone());
                Some(cue)
            }
            SettlementS2C::FestivalUpdate {
                village_id,
                village_name,
                festival,
                banner_message,
                sfx_cue,
            } => {
                if let Some(fest) = festival {
                    self.festival_banner = Some(FestivalBannerState {
                        village_id: *village_id,
                        village_name: village_name.clone(),
                        kind: fest.kind,
                        market_day: fest.market_day,
                        contract_bonus_pct: fest.contract_bonus_pct,
                        banner_message: banner_message.clone(),
                        accent_rgb: fest.kind.color_rgb(),
                        elapsed_secs: 0.0,
                        total_secs: 5.5,
                    });
                } else if self
                    .festival_banner
                    .as_ref()
                    .is_some_and(|b| b.village_id == *village_id)
                {
                    self.festival_banner = None;
                }
                if let Some(cue) = sfx_cue {
                    self.pending_sfx_cues.push(cue.clone());
                }
                sfx_cue.clone()
            }
            SettlementS2C::SiegeUpdate {
                village_id,
                village_name,
                siege,
                banner_message,
                sfx_cue,
            } => {
                if siege.phase == SiegePhase::None {
                    if self
                        .siege_banner
                        .as_ref()
                        .is_some_and(|b| b.village_id == *village_id)
                    {
                        self.siege_banner = None;
                    }
                } else {
                    self.siege_banner = Some(SiegeBannerState {
                        village_id: *village_id,
                        village_name: village_name.clone(),
                        siege: *siege,
                        banner_message: banner_message.clone(),
                        resolve_hold_secs: 4.5,
                    });
                }
                if let Some(cue) = sfx_cue {
                    self.pending_sfx_cues.push(cue.clone());
                }
                sfx_cue.clone()
            }
            SettlementS2C::HomesteadUpdate {
                homestead,
                accepted,
                message,
                sfx_cue,
            } => {
                self.homesteads.last_notice = Some(message.clone());
                if *accepted && homestead.homestead_id > 0 {
                    if let Some(existing) = self
                        .homesteads
                        .homesteads
                        .iter_mut()
                        .find(|h| h.homestead_id == homestead.homestead_id)
                    {
                        *existing = homestead.clone();
                    } else {
                        self.homesteads.homesteads.push(homestead.clone());
                    }
                    self.homesteads.active_homestead_id = Some(homestead.homestead_id);
                }
                if let Some(cue) = sfx_cue {
                    self.pending_sfx_cues.push(cue.clone());
                }
                sfx_cue.clone()
            }
            SettlementS2C::CaravanEvent {
                caravan_id,
                origin_village_id,
                dest_village_id,
                road_id,
                phase,
                progress,
                primary_good,
                cargo_units,
                sfx_cue,
            } => {
                let entry = CaravanStatusEntry {
                    caravan_id: *caravan_id,
                    origin_village_id: *origin_village_id,
                    dest_village_id: *dest_village_id,
                    road_id: *road_id,
                    phase: *phase,
                    progress: *progress,
                    primary_good: *primary_good,
                    cargo_units: *cargo_units,
                };
                if let Some(slot) = self
                    .caravans
                    .iter_mut()
                    .find(|c| c.caravan_id == *caravan_id)
                {
                    *slot = entry;
                } else {
                    if self.caravans.len() >= 32 {
                        self.caravans.remove(0);
                    }
                    self.caravans.push(entry);
                }
                if let Some(cue) = sfx_cue {
                    self.pending_sfx_cues.push(cue.clone());
                }
                sfx_cue.clone()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use guildmark_protocol::d3_world::{
        ActiveFestivalSummary, COACH_FOLLOW_TICKS, FESTIVAL_PAY_BONUS_PCT, HomesteadTier,
        SIEGE_VILLAGERS_LOST_LIMIT,
    };

    use super::*;

    #[test]
    #[allow(clippy::too_many_lines)]
    fn dialogue_panel_voiced_subtitles_and_coop_vote_flow() {
        let mut client = LivingWorldClientState::new();
        let opened = DialogueS2C::Opened {
            session_id: 9,
            entity_id: 200,
            village_id: 1,
            speaker_name: "Mara Thatch".into(),
            speaker_role: TownRole::Baker,
            speaker_epithet: "Baker of Ashbrook".into(),
            timbre: VoiceTimbre::Woman,
            familiarity: DialogueFamiliarity::Knows,
            leader_uuid: "alice".into(),
            observer_mode: true,
            party_vote_active: true,
        };
        assert!(client.apply_dialogue_s2c(&opened).is_none());
        assert!(client.dialogue.open);
        assert!(client.dialogue.observer_mode);
        assert!(client.dialogue.party_vote_active);
        assert_eq!(client.dialogue.portrait_key, "townsfolk/portrait_baker_woman");

        let say = DialogueS2C::Say {
            session_id: 9,
            serial: 1,
            lines: vec![
                DialogueLine {
                    voice_key: "townsfolk.voice.woman.talk.greet.friend_0".into(),
                    text: "There you are!".into(),
                    detail: None,
                    duration_ticks: 25,
                },
                DialogueLine {
                    voice_key: "townsfolk.voice.woman.talk.doing.baker_0".into(),
                    text: "Up since before dawn, and the ovens still hot.".into(),
                    detail: Some("Bread is cheap today".into()),
                    duration_ticks: 54,
                },
            ],
            choices: vec![
                DialogueChoice {
                    id: "open_trade".into(),
                    label: "Let's trade.".into(),
                    detail: Some("Market".into()),
                    disabled: false,
                },
                DialogueChoice {
                    id: "bye".into(),
                    label: "Farewell.".into(),
                    detail: None,
                    disabled: false,
                },
            ],
            closing: false,
            vote_deadline_ticks: 200,
            vote_tallies: Vec::new(),
        };
        let cue = client.apply_dialogue_s2c(&say);
        assert_eq!(
            cue.as_deref(),
            Some("townsfolk.voice.woman.talk.greet.friend_0")
        );
        assert_eq!(
            client.dialogue.active_subtitle(),
            Some(("There you are!", None))
        );

        // Co-Op observer confirms selection -> emits CastPartyVote!
        let vote_pkt = client.dialogue.confirm_selected_choice();
        assert_eq!(
            vote_pkt,
            Some(DialogueC2S::CastPartyVote {
                session_id: 9,
                serial: 1,
                choice_id: "open_trade".into(),
            })
        );
        assert_eq!(
            client.dialogue.local_voted_choice_id.as_deref(),
            Some("open_trade")
        );

        // Server sends VoteUpdate tally.
        let update = DialogueS2C::VoteUpdate {
            session_id: 9,
            serial: 1,
            remaining_ticks: 0,
            vote_tallies: vec![DialogueVoteEntry {
                choice_id: "open_trade".into(),
                votes: 2,
                voters: vec!["alice".into(), "bob".into()],
            }],
            winning_choice_id: Some("open_trade".into()),
        };
        assert!(client.apply_dialogue_s2c(&update).is_none());
        assert_eq!(client.dialogue.votes_for_choice("open_trade"), 2);
        assert_eq!(
            client.dialogue.winning_choice_id.as_deref(),
            Some("open_trade")
        );

        // Ticking advances to the second voiced line and queues its `.ogg` cue.
        let _ = client.drain_sfx_cues();
        client.tick(2.0);
        assert_eq!(
            client.dialogue.active_subtitle(),
            Some((
                "Up since before dawn, and the ovens still hot.",
                Some("Bread is cheap today")
            ))
        );
        assert_eq!(
            client.drain_sfx_cues(),
            vec!["townsfolk.voice.woman.talk.doing.baker_0".to_owned()]
        );
    }

    #[test]
    fn market_trade_and_coach_ui_state_transitions() {
        let mut client = LivingWorldClientState::new();
        let snap = SettlementS2C::MarketSnapshot {
            village_id: 4,
            village_name: "Elmstead".into(),
            player_marks: 60,
            standing: 12,
            quotes: vec![MarketGoodQuote {
                good: TradeGood::Bread,
                stock: 40,
                keep_target: 32,
                unit_price_marks: 0.17,
                buy_lot_count: 8,
                buy_lot_marks: 2,
                sell_lot_count: 8,
                sell_lot_marks: 1,
                trend: 0,
                price_ratio: 1.0,
            }],
        };
        let _ = client.apply_settlement_s2c(&snap);
        assert!(client.market.open);
        assert!(client.market.select_good(TradeGood::Bread));
        client.market.set_lot_quantity(2);

        let buy_req = client.market.request_buy_selected();
        assert_eq!(
            buy_req,
            Some(SettlementC2S::TradeBuy {
                village_id: 4,
                good: TradeGood::Bread,
                lots: 2,
            })
        );

        let result = SettlementS2C::TradeResult {
            village_id: 4,
            good: TradeGood::Bread,
            bought: true,
            quantity: 16,
            marks_delta: -4,
            new_player_marks: 56,
            new_stock: 24,
            accepted: true,
            message: "Bought 16 Bread for 4 Guild Marks".into(),
            sfx_cue: Some("homestead.purse".into()),
        };
        let cue = client.apply_settlement_s2c(&result);
        assert_eq!(cue.as_deref(), Some("homestead.purse"));
        assert_eq!(client.market.player_marks, 56);
        assert_eq!(client.market.selected_quote().map(|q| q.stock), Some(24));

        // Coach fast-travel menu & Co-Op follow prompt.
        let stops = SettlementS2C::CoachStops {
            from_village_id: 4,
            stops: vec![CoachStopSummary {
                road_id: 2,
                dest_village_id: 5,
                dest_name: "Stonebridge".into(),
                dest_x: 500,
                dest_y: 84,
                dest_z: -120,
                fare_marks: 9,
                distance_blocks: 540,
                discovered: true,
            }],
        };
        let _ = client.apply_settlement_s2c(&stops);
        assert!(client.coach.open);
        assert_eq!(
            client.coach.request_ride_selected(client.market.player_marks),
            Some(SettlementC2S::RideCoach {
                from_village_id: 4,
                road_id: 2,
                dest_x: 500,
                dest_z: -120,
            })
        );

        let offer = SettlementS2C::CoachPartyOffer {
            leader_name: "Alice".into(),
            dest_name: "Stonebridge".into(),
            fare_marks: 9,
            expires_ticks: COACH_FOLLOW_TICKS,
        };
        let offer_cue = client.apply_settlement_s2c(&offer);
        assert_eq!(offer_cue.as_deref(), Some("caravan.bells"));
        assert_eq!(
            client.coach.accept_party_follow(56),
            Some(SettlementC2S::FollowPartyCoach)
        );
        assert!(client.coach.party_follow_offer.is_none());
    }

    #[test]
    fn festival_siege_and_homestead_ui_state() {
        let mut client = LivingWorldClientState::new();
        let fest = SettlementS2C::FestivalUpdate {
            village_id: 1,
            village_name: "Ashbrook".into(),
            festival: Some(ActiveFestivalSummary {
                kind: FestivalKind::Lanternrise,
                market_day: false,
                days_remaining: 1,
                contract_bonus_pct: FESTIVAL_PAY_BONUS_PCT,
                music_cue: FestivalKind::Lanternrise.music_cue().into(),
            }),
            banner_message: "The Lanternrise has begun!".into(),
            sfx_cue: Some(FestivalKind::Lanternrise.music_cue().into()),
        };
        let _ = client.apply_settlement_s2c(&fest);
        client.tick(1.0);
        assert!(client.festival_banner.as_ref().is_some_and(|b| b.alpha() > 0.9));

        let siege = SettlementS2C::SiegeUpdate {
            village_id: 1,
            village_name: "Ashbrook".into(),
            siege: ActiveSiegeSummary {
                siege_id: 3,
                phase: SiegePhase::Active,
                wave: 2,
                total_waves: 3,
                hostiles_remaining: 5,
                villagers_lost: 0,
                villagers_lost_limit: SIEGE_VILLAGERS_LOST_LIMIT,
                threat_level: 1.2,
                ticks_until_dawn: 3_000,
            },
            banner_message: "Wave 2 of 3!".into(),
            sfx_cue: Some("works.horn".into()),
        };
        let _ = client.apply_settlement_s2c(&siege);
        assert!(
            client
                .siege_banner
                .as_ref()
                .is_some_and(|b| b.is_active() && b.wave_progress() > 0.6)
        );

        let home = SettlementS2C::HomesteadUpdate {
            homestead: HomesteadSummary {
                homestead_id: 12,
                owner_uuid: "alice".into(),
                village_id: Some(1),
                x: 40,
                y: 80,
                z: 24,
                tier: HomesteadTier::Staked,
                target_tier: HomesteadTier::Staked,
                build_progress_pct: 100,
                upkeep_marks_per_day: 0,
                supply_units: 50,
            },
            accepted: true,
            message: "Charter staked".into(),
            sfx_cue: Some("homestead.claim".into()),
        };
        let _ = client.apply_settlement_s2c(&home);
        assert_eq!(
            client.homesteads.request_next_upgrade(),
            Some(SettlementC2S::UpgradeHomestead {
                homestead_id: 12,
                target_tier: HomesteadTier::Cottage,
            })
        );
    }
}
