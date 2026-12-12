//! Canonical Slice D3 wire protocol for the Off-Screen Living World, Villages,
//! Townsfolk voiced dialogue (with Co-Op observe & party vote), Markets/Economy,
//! Roads & Coaches, Caravans, Mills/Industry, Homesteads, Festivals, and Sieges.
//!
//! Carried over `CHANNEL_DIALOGUE` (`"guildmark:dialogue"`) and
//! `CHANNEL_SETTLEMENT` (`"guildmark:settlement"`).
//!
//! Ported from the frozen Guildmark Kotlin oracle (`TownRole.kt`, `TalkPayloads.kt`,
//! `Goods.kt`, `Market.kt`, `MarketPayloads.kt`, `Coaches.kt`, `CoachPayloads.kt`,
//! `CaravanData.kt`, `Mills.kt`, `Homestead.kt`, `FestivalKind.kt`, `Sieges.kt`,
//! `VillageRec.kt`).

use crate::{Reader, WireError, Writer};

/// Maximum dialogue parts in a single `DialogueS2C::Say` packet (`TalkPayloads.MAX_PARTS`).
pub const MAX_DIALOGUE_LINES: usize = 8;

/// Maximum branching response choices in a single `DialogueS2C::Say` packet (`TalkPayloads.MAX_CHOICES`).
pub const MAX_DIALOGUE_CHOICES: usize = 8;

/// Maximum voters listed per choice in a Co-Op dialogue vote tally.
pub const MAX_DIALOGUE_VOTERS: usize = 16;

/// Maximum market good quotes sent in a single `SettlementS2C::MarketSnapshot`.
pub const MAX_MARKET_QUOTES: usize = 64;

/// Maximum coach fast-travel stops sent in a single packet.
pub const MAX_COACH_STOPS: usize = 32;

/// Maximum townsfolk summaries listed in a single `SettlementS2C::VillageOverview`.
pub const MAX_TOWNSFOLK_LIST: usize = 64;

/// Total number of canonical economy goods (`Goods.kt`).
pub const TRADE_GOOD_COUNT: usize = 26;

/// Horizontal blocks per Guild Mark for road-coach fares (`Coaches.kt`).
pub const COACH_BLOCKS_PER_MARK: u32 = 60;

/// Minimum Guild Mark fare for any road-coach ride (`Coaches.kt`).
pub const COACH_MIN_FARE: u32 = 3;

/// Duration (in 20 Hz ticks) a Co-Op party follow-coach offer remains open (`Coaches.kt`).
pub const COACH_FOLLOW_TICKS: u16 = 1_200;

/// Villager casualty threshold that causes a village siege to fail (`Sieges.kt`).
pub const SIEGE_VILLAGERS_LOST_LIMIT: u8 = 3;

/// Percentage bonus paid on contracts during a weekly Market Day or Grand Festival (`Festivals.kt`).
pub const FESTIVAL_PAY_BONUS_PCT: u8 = 25;

/// Charter cost in Guild Marks to claim a new player homestead (`HomesteadTiers.CHARTER_MARKS`).
pub const HOMESTEAD_CHARTER_MARKS: u32 = 120;

// ── Townsfolk Roles, Voices & Dialogue Types ─────────────────────────────────────────────────────

/// Canonical Townsfolk civic occupation (`TownRole.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TownRole {
    /// Ordinary townsfolk running errands, chores, and street gossip.
    Citizen = 0,
    /// Forge worker hammering iron at the anvil.
    Smith = 1,
    /// Dough kneader and oven tender at the village bakehouse.
    Baker = 2,
    /// Market stall keeper or visiting pedlar.
    Merchant = 3,
    /// Town watch patrolling with a spear and defending against sieges.
    Guard = 4,
    /// Field worker sowing, tending, and harvesting grain and roots.
    Farmer = 5,
    /// River or harbour angler casting nets and lines.
    Fisher = 6,
    /// Village child playing in the square.
    Child = 7,
    /// Wealthy townsfolk strolling and dining at the tavern.
    Noble = 8,
    /// Tavern keeper pouring ale and serving hearth meals.
    Innkeeper = 9,
    /// Square and tavern minstrel playing the lute.
    Bard = 10,
    /// Shrine or temple keeper lighting candles and blessing travellers.
    Priest = 11,
    /// Starwatch scholar studying the skies.
    Mage = 12,
    /// Hearthsworn knight drilling and standing watch.
    Knight = 13,
    /// Quiet Hand rogue lingering around alleys and attics.
    Thief = 14,
}

impl TownRole {
    /// All 15 canonical `TownRole` variants in wire-ID order.
    pub const ALL: [Self; 15] = [
        Self::Citizen,
        Self::Smith,
        Self::Baker,
        Self::Merchant,
        Self::Guard,
        Self::Farmer,
        Self::Fisher,
        Self::Child,
        Self::Noble,
        Self::Innkeeper,
        Self::Bard,
        Self::Priest,
        Self::Mage,
        Self::Knight,
        Self::Thief,
    ];

    /// Decodes a wire role byte.
    pub fn from_u8(v: u8) -> Result<Self, WireError> {
        Self::ALL
            .get(usize::from(v))
            .copied()
            .ok_or(WireError::InvalidTag(v))
    }

    /// Lowercase oracle identifier matching textures, commands, and dialogue tables.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Citizen => "citizen",
            Self::Smith => "smith",
            Self::Baker => "baker",
            Self::Merchant => "merchant",
            Self::Guard => "guard",
            Self::Farmer => "farmer",
            Self::Fisher => "fisher",
            Self::Child => "child",
            Self::Noble => "noble",
            Self::Innkeeper => "innkeeper",
            Self::Bard => "bard",
            Self::Priest => "priest",
            Self::Mage => "mage",
            Self::Knight => "knight",
            Self::Thief => "thief",
        }
    }

    /// Human-readable role title shown on dialogue plates.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Citizen => "Townsperson",
            Self::Smith => "Blacksmith",
            Self::Baker => "Baker",
            Self::Merchant => "Merchant",
            Self::Guard => "Watchman",
            Self::Farmer => "Farmer",
            Self::Fisher => "Fisher",
            Self::Child => "Child",
            Self::Noble => "Noble",
            Self::Innkeeper => "Innkeeper",
            Self::Bard => "Bard",
            Self::Priest => "Priest",
            Self::Mage => "Starwatch Mage",
            Self::Knight => "Hearthsworn Knight",
            Self::Thief => "Quiet Hand",
        }
    }

    /// Whether this role represents an adult (`TownRole.adult`).
    #[must_use]
    pub const fn is_adult(self) -> bool {
        !matches!(self, Self::Child)
    }

    /// Number of common non-reserved texture look variants (`TownRole.common`).
    #[must_use]
    pub const fn common_looks(self) -> u8 {
        match self {
            Self::Citizen => 8,
            Self::Child => 6,
            Self::Merchant | Self::Guard | Self::Noble | Self::Mage | Self::Knight | Self::Thief => {
                4
            }
            Self::Smith | Self::Baker | Self::Farmer | Self::Fisher => 3,
            Self::Innkeeper | Self::Bard | Self::Priest => 2,
        }
    }
}

/// Recorded voice timbre bank in `assets/guildmark/sounds.json` (`TalkLines.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum VoiceTimbre {
    /// Adult male voice bank (`townsfolk.voice.man.*`).
    Man = 0,
    /// Adult female voice bank (`townsfolk.voice.woman.*`).
    Woman = 1,
    /// Elder voice bank (`townsfolk.voice.old.*`, falling back to `man` for `MW`-only takes).
    Old = 2,
    /// Child voice bank (`townsfolk.voice.child.*`, falling back to `woman` for general takes).
    Child = 3,
}

impl VoiceTimbre {
    /// Decodes a wire voice timbre byte.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::Man),
            1 => Ok(Self::Woman),
            2 => Ok(Self::Old),
            3 => Ok(Self::Child),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Lowercase timbre prefix used inside `sounds.json` voice event keys.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Man => "man",
            Self::Woman => "woman",
            Self::Old => "old",
            Self::Child => "child",
        }
    }
}

/// How well an NPC recognizes the speaking player (`TalkOpenPayload`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DialogueFamiliarity {
    /// Unfamiliar traveller.
    Stranger = 0,
    /// Has heard rumours of the player's deeds.
    HeardOf = 1,
    /// Has spoken with or befriended the player.
    Knows = 2,
    /// Distrusts or fears the player.
    Wary = 3,
}

impl DialogueFamiliarity {
    /// Decodes a wire familiarity byte.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::Stranger),
            1 => Ok(Self::HeardOf),
            2 => Ok(Self::Knows),
            3 => Ok(Self::Wary),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Short plate badge shown alongside the speaker's name.
    #[must_use]
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Stranger => "",
            Self::HeardOf => "has heard of you",
            Self::Knows => "knows you",
            Self::Wary => "wary",
        }
    }
}

/// One voiced utterance inside an over-the-shoulder NPC dialogue turn (`TalkPart`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogueLine {
    /// Verified sound event key from `assets/guildmark/sounds.json` (empty string if unvoiced).
    pub voice_key: String,
    /// Spoken subtitle line displayed on the dialogue plate.
    pub text: String,
    /// Optional softer unvoiced detail suffix (e.g. market quote or road warning).
    pub detail: Option<String>,
    /// Playback duration of the `.ogg` take in 20 Hz ticks (`TalkLines.kt`).
    pub duration_ticks: u16,
}

/// One branching response option offered to the player or Co-Op party (`TalkChoice`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogueChoice {
    /// Stable branch identifier returned in `DialogueC2S::PickChoice` or `CastPartyVote`.
    pub id: String,
    /// Display text rendered on the choice button.
    pub label: String,
    /// Optional hint badge (e.g. `"[Trade]"`, `"[Coach]"`).
    pub detail: Option<String>,
    /// Whether the choice is currently unavailable.
    pub disabled: bool,
}

/// Co-Op party vote count for a single dialogue choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogueVoteEntry {
    /// Choice identifier being voted on.
    pub choice_id: String,
    /// Total votes cast for `choice_id`.
    pub votes: u16,
    /// Player UUIDs or display names that voted for `choice_id`.
    pub voters: Vec<String>,
}

/// Client -> Server voiced NPC dialogue & Co-Op vote requests (`guildmark:dialogue`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogueC2S {
    /// Initiates an over-the-shoulder dialogue with an NPC in `village_id`.
    Open {
        /// World entity ID of the Townsfolk NPC.
        entity_id: i32,
        /// Owning village identifier.
        village_id: i64,
    },
    /// Selects a response branch directly (Solo leader or immediate choice).
    PickChoice {
        /// Active dialogue session identifier.
        session_id: u64,
        /// Monotonic turn serial being answered.
        serial: u32,
        /// Chosen branch identifier.
        choice_id: String,
    },
    /// Casts or changes a player's vote during a Co-Op party dialogue decision.
    CastPartyVote {
        /// Active dialogue session identifier.
        session_id: u64,
        /// Monotonic turn serial being voted on.
        serial: u32,
        /// Choice identifier receiving this player's vote.
        choice_id: String,
    },
    /// Joins or leaves Co-Op observer mode for a party member's active dialogue.
    ObserveSession {
        /// Active dialogue session identifier.
        session_id: u64,
        /// `true` to start observing & voting; `false` to stop observing.
        join: bool,
    },
    /// Closes the dialogue panel cleanly.
    Close {
        /// Active dialogue session identifier.
        session_id: u64,
    },
}

impl DialogueC2S {
    /// Encodes this client dialogue packet into framed Guildmark wire bytes.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::Open {
                entity_id,
                village_id,
            } => {
                let mut w = Writer::with_header(16);
                w.u8(1);
                w.i32(*entity_id);
                w.i64(*village_id);
                w.into_vec()
            }
            Self::PickChoice {
                session_id,
                serial,
                choice_id,
            } => {
                let mut w = Writer::with_header(18 + choice_id.len());
                w.u8(2);
                w.u64(*session_id);
                w.u32(*serial);
                w.str(choice_id);
                w.into_vec()
            }
            Self::CastPartyVote {
                session_id,
                serial,
                choice_id,
            } => {
                let mut w = Writer::with_header(18 + choice_id.len());
                w.u8(3);
                w.u64(*session_id);
                w.u32(*serial);
                w.str(choice_id);
                w.into_vec()
            }
            Self::ObserveSession { session_id, join } => {
                let mut w = Writer::with_header(12);
                w.u8(4);
                w.u64(*session_id);
                w.bool(*join);
                w.into_vec()
            }
            Self::Close { session_id } => {
                let mut w = Writer::with_header(10);
                w.u8(5);
                w.u64(*session_id);
                w.into_vec()
            }
        }
    }

    /// Decodes a framed `guildmark:dialogue` client packet.
    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        match r.u8()? {
            1 => Ok(Self::Open {
                entity_id: r.i32()?,
                village_id: r.i64()?,
            }),
            2 => Ok(Self::PickChoice {
                session_id: r.u64()?,
                serial: r.u32()?,
                choice_id: r.str()?,
            }),
            3 => Ok(Self::CastPartyVote {
                session_id: r.u64()?,
                serial: r.u32()?,
                choice_id: r.str()?,
            }),
            4 => Ok(Self::ObserveSession {
                session_id: r.u64()?,
                join: r.bool()?,
            }),
            5 => Ok(Self::Close {
                session_id: r.u64()?,
            }),
            t => Err(WireError::InvalidTag(t)),
        }
    }
}

/// Server -> Client voiced NPC dialogue & Co-Op party vote updates (`guildmark:dialogue`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogueS2C {
    /// Opens the over-the-shoulder dialogue camera and speaker nameplate.
    Opened {
        /// Authoritative session identifier.
        session_id: u64,
        /// World entity ID of the speaking NPC.
        entity_id: i32,
        /// Owning village identifier.
        village_id: i64,
        /// Speaker full display name (e.g. `"Mara Thatch"`).
        speaker_name: String,
        /// Speaker civic occupation.
        speaker_role: TownRole,
        /// Speaker epithet (e.g. `"Baker of Ashbrook"`).
        speaker_epithet: String,
        /// Speaker voice timbre bank.
        timbre: VoiceTimbre,
        /// Speaker familiarity with the player.
        familiarity: DialogueFamiliarity,
        /// UUID of the player leading the conversation.
        leader_uuid: String,
        /// `true` when this recipient is observing a party member's dialogue.
        observer_mode: bool,
        /// `true` when Co-Op party choice voting is enabled for this session.
        party_vote_active: bool,
    },
    /// Delivers voiced NPC utterances and branching choices for turn `serial`.
    Say {
        /// Authoritative session identifier.
        session_id: u64,
        /// Monotonic turn serial number.
        serial: u32,
        /// Sequenced voiced dialogue lines.
        lines: Vec<DialogueLine>,
        /// Available branching choices (empty when closing or waiting).
        choices: Vec<DialogueChoice>,
        /// `true` if these are the NPC's closing words before ending the talk.
        closing: bool,
        /// Remaining Co-Op vote window in 20 Hz ticks (`0` in Solo mode).
        vote_deadline_ticks: u16,
        /// Current Co-Op vote tallies per choice.
        vote_tallies: Vec<DialogueVoteEntry>,
    },
    /// Broadcasts updated Co-Op party vote tallies and optional resolved winner.
    VoteUpdate {
        /// Authoritative session identifier.
        session_id: u64,
        /// Turn serial being voted on.
        serial: u32,
        /// Remaining vote deadline ticks.
        remaining_ticks: u16,
        /// Tallies per choice.
        vote_tallies: Vec<DialogueVoteEntry>,
        /// Winning choice ID once the party vote resolves.
        winning_choice_id: Option<String>,
    },
    /// Ends an active dialogue session.
    Closed {
        /// Authoritative session identifier.
        session_id: u64,
        /// Human-readable reason (e.g. `"farewell"`, `"out_of_range"`, `"siege_alarm"`).
        reason: String,
    },
}

fn write_vote_tallies(w: &mut Writer, tallies: &[DialogueVoteEntry]) {
    let count = tallies.len().min(MAX_DIALOGUE_CHOICES);
    w.u8(count as u8);
    for entry in &tallies[..count] {
        w.str(&entry.choice_id);
        w.u16(entry.votes);
        let voter_count = entry.voters.len().min(MAX_DIALOGUE_VOTERS);
        w.u8(voter_count as u8);
        for voter in &entry.voters[..voter_count] {
            w.str(voter);
        }
    }
}

fn read_vote_tallies(r: &mut Reader<'_>) -> Result<Vec<DialogueVoteEntry>, WireError> {
    let count = usize::from(r.u8()?);
    if count > MAX_DIALOGUE_CHOICES {
        return Err(WireError::LimitExceeded("dialogue_vote_tallies"));
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let choice_id = r.str()?;
        let votes = r.u16()?;
        let voter_count = usize::from(r.u8()?);
        if voter_count > MAX_DIALOGUE_VOTERS {
            return Err(WireError::LimitExceeded("dialogue_voters"));
        }
        let mut voters = Vec::with_capacity(voter_count);
        for _ in 0..voter_count {
            voters.push(r.str()?);
        }
        out.push(DialogueVoteEntry {
            choice_id,
            votes,
            voters,
        });
    }
    Ok(out)
}

impl DialogueS2C {
    /// Encodes this server dialogue packet into framed Guildmark wire bytes.
    #[allow(clippy::too_many_lines)]
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::Opened {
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
                let cap = 36 + speaker_name.len() + speaker_epithet.len() + leader_uuid.len();
                let mut w = Writer::with_header(cap);
                w.u8(1);
                w.u64(*session_id);
                w.i32(*entity_id);
                w.i64(*village_id);
                w.str(speaker_name);
                w.u8(*speaker_role as u8);
                w.str(speaker_epithet);
                w.u8(*timbre as u8);
                w.u8(*familiarity as u8);
                w.str(leader_uuid);
                w.bool(*observer_mode);
                w.bool(*party_vote_active);
                w.into_vec()
            }
            Self::Say {
                session_id,
                serial,
                lines,
                choices,
                closing,
                vote_deadline_ticks,
                vote_tallies,
            } => {
                let line_count = lines.len().min(MAX_DIALOGUE_LINES);
                let choice_count = choices.len().min(MAX_DIALOGUE_CHOICES);
                let mut w = Writer::with_header(64 + line_count * 64 + choice_count * 32);
                w.u8(2);
                w.u64(*session_id);
                w.u32(*serial);
                w.u8(line_count as u8);
                for line in &lines[..line_count] {
                    w.str(&line.voice_key);
                    w.str(&line.text);
                    w.opt_str(line.detail.as_deref());
                    w.u16(line.duration_ticks);
                }
                w.u8(choice_count as u8);
                for choice in &choices[..choice_count] {
                    w.str(&choice.id);
                    w.str(&choice.label);
                    w.opt_str(choice.detail.as_deref());
                    w.bool(choice.disabled);
                }
                w.bool(*closing);
                w.u16(*vote_deadline_ticks);
                write_vote_tallies(&mut w, vote_tallies);
                w.into_vec()
            }
            Self::VoteUpdate {
                session_id,
                serial,
                remaining_ticks,
                vote_tallies,
                winning_choice_id,
            } => {
                let mut w = Writer::with_header(32 + vote_tallies.len() * 32);
                w.u8(3);
                w.u64(*session_id);
                w.u32(*serial);
                w.u16(*remaining_ticks);
                write_vote_tallies(&mut w, vote_tallies);
                w.opt_str(winning_choice_id.as_deref());
                w.into_vec()
            }
            Self::Closed { session_id, reason } => {
                let mut w = Writer::with_header(14 + reason.len());
                w.u8(4);
                w.u64(*session_id);
                w.str(reason);
                w.into_vec()
            }
        }
    }

    /// Decodes a framed `guildmark:dialogue` server packet.
    #[allow(clippy::too_many_lines)]
    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        match r.u8()? {
            1 => Ok(Self::Opened {
                session_id: r.u64()?,
                entity_id: r.i32()?,
                village_id: r.i64()?,
                speaker_name: r.str()?,
                speaker_role: TownRole::from_u8(r.u8()?)?,
                speaker_epithet: r.str()?,
                timbre: VoiceTimbre::from_u8(r.u8()?)?,
                familiarity: DialogueFamiliarity::from_u8(r.u8()?)?,
                leader_uuid: r.str()?,
                observer_mode: r.bool()?,
                party_vote_active: r.bool()?,
            }),
            2 => {
                let session_id = r.u64()?;
                let serial = r.u32()?;
                let line_count = usize::from(r.u8()?);
                if line_count > MAX_DIALOGUE_LINES {
                    return Err(WireError::LimitExceeded("dialogue_lines"));
                }
                let mut lines = Vec::with_capacity(line_count);
                for _ in 0..line_count {
                    lines.push(DialogueLine {
                        voice_key: r.str()?,
                        text: r.str()?,
                        detail: r.opt_str()?,
                        duration_ticks: r.u16()?,
                    });
                }
                let choice_count = usize::from(r.u8()?);
                if choice_count > MAX_DIALOGUE_CHOICES {
                    return Err(WireError::LimitExceeded("dialogue_choices"));
                }
                let mut choices = Vec::with_capacity(choice_count);
                for _ in 0..choice_count {
                    choices.push(DialogueChoice {
                        id: r.str()?,
                        label: r.str()?,
                        detail: r.opt_str()?,
                        disabled: r.bool()?,
                    });
                }
                let closing = r.bool()?;
                let vote_deadline_ticks = r.u16()?;
                let vote_tallies = read_vote_tallies(&mut r)?;
                Ok(Self::Say {
                    session_id,
                    serial,
                    lines,
                    choices,
                    closing,
                    vote_deadline_ticks,
                    vote_tallies,
                })
            }
            3 => Ok(Self::VoteUpdate {
                session_id: r.u64()?,
                serial: r.u32()?,
                remaining_ticks: r.u16()?,
                vote_tallies: read_vote_tallies(&mut r)?,
                winning_choice_id: r.opt_str()?,
            }),
            4 => Ok(Self::Closed {
                session_id: r.u64()?,
                reason: r.str()?,
            }),
            t => Err(WireError::InvalidTag(t)),
        }
    }
}

// ── Settlement, Economy, Roads/Coaches, Caravans, Mills, Homesteads, Festivals & Sieges ──────────

/// Canonical living-world commodity (`Goods.kt`, all 26 goods in ordinal order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TradeGood {
    Wheat = 0,
    Flour = 1,
    Bread = 2,
    Carrot = 3,
    Potato = 4,
    Beetroot = 5,
    Apple = 6,
    Cod = 7,
    Salmon = 8,
    Beef = 9,
    Pork = 10,
    Mutton = 11,
    Chicken = 12,
    Honey = 13,
    Wool = 14,
    String = 15,
    Leather = 16,
    Arrow = 17,
    Feather = 18,
    Flint = 19,
    Candle = 20,
    Bottle = 21,
    Iron = 22,
    Coal = 23,
    Tools = 24,
    Ale = 25,
}

impl TradeGood {
    /// All 26 canonical commodities in dense array-index order.
    pub const ALL: [Self; TRADE_GOOD_COUNT] = [
        Self::Wheat,
        Self::Flour,
        Self::Bread,
        Self::Carrot,
        Self::Potato,
        Self::Beetroot,
        Self::Apple,
        Self::Cod,
        Self::Salmon,
        Self::Beef,
        Self::Pork,
        Self::Mutton,
        Self::Chicken,
        Self::Honey,
        Self::Wool,
        Self::String,
        Self::Leather,
        Self::Arrow,
        Self::Feather,
        Self::Flint,
        Self::Candle,
        Self::Bottle,
        Self::Iron,
        Self::Coal,
        Self::Tools,
        Self::Ale,
    ];

    /// Dense array index (`0..26`) for contiguous `SoA` market storage.
    #[inline]
    #[must_use]
    pub const fn as_index(self) -> usize {
        self as usize
    }

    /// Decodes a wire commodity ordinal.
    pub fn from_u8(v: u8) -> Result<Self, WireError> {
        Self::ALL
            .get(usize::from(v))
            .copied()
            .ok_or(WireError::InvalidTag(v))
    }

    /// Resolves a commodity by its lowercase oracle identifier (e.g. `"bread"`).
    #[must_use]
    pub fn by_id(id: &str) -> Option<Self> {
        match id {
            "wheat" => Some(Self::Wheat),
            "flour" => Some(Self::Flour),
            "bread" => Some(Self::Bread),
            "carrot" => Some(Self::Carrot),
            "potato" => Some(Self::Potato),
            "beetroot" => Some(Self::Beetroot),
            "apple" => Some(Self::Apple),
            "cod" => Some(Self::Cod),
            "salmon" => Some(Self::Salmon),
            "beef" => Some(Self::Beef),
            "pork" => Some(Self::Pork),
            "mutton" => Some(Self::Mutton),
            "chicken" => Some(Self::Chicken),
            "honey" => Some(Self::Honey),
            "wool" => Some(Self::Wool),
            "string" => Some(Self::String),
            "leather" => Some(Self::Leather),
            "arrow" => Some(Self::Arrow),
            "feather" => Some(Self::Feather),
            "flint" => Some(Self::Flint),
            "candle" => Some(Self::Candle),
            "bottle" => Some(Self::Bottle),
            "iron" => Some(Self::Iron),
            "coal" => Some(Self::Coal),
            "tools" => Some(Self::Tools),
            "ale" => Some(Self::Ale),
            _ => None,
        }
    }

    /// Lowercase oracle identifier persisted in `village_markets.good_id`.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Wheat => "wheat",
            Self::Flour => "flour",
            Self::Bread => "bread",
            Self::Carrot => "carrot",
            Self::Potato => "potato",
            Self::Beetroot => "beetroot",
            Self::Apple => "apple",
            Self::Cod => "cod",
            Self::Salmon => "salmon",
            Self::Beef => "beef",
            Self::Pork => "pork",
            Self::Mutton => "mutton",
            Self::Chicken => "chicken",
            Self::Honey => "honey",
            Self::Wool => "wool",
            Self::String => "string",
            Self::Leather => "leather",
            Self::Arrow => "arrow",
            Self::Feather => "feather",
            Self::Flint => "flint",
            Self::Candle => "candle",
            Self::Bottle => "bottle",
            Self::Iron => "iron",
            Self::Coal => "coal",
            Self::Tools => "tools",
            Self::Ale => "ale",
        }
    }

    /// Human-readable display name shown in the market ledger.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Wheat => "Wheat",
            Self::Flour => "Flour",
            Self::Bread => "Bread",
            Self::Carrot => "Carrots",
            Self::Potato => "Potatoes",
            Self::Beetroot => "Beetroot",
            Self::Apple => "Apples",
            Self::Cod => "Cod",
            Self::Salmon => "Salmon",
            Self::Beef => "Roast Beef",
            Self::Pork => "Roast Pork",
            Self::Mutton => "Roast Mutton",
            Self::Chicken => "Roast Chicken",
            Self::Honey => "Honey",
            Self::Wool => "Wool",
            Self::String => "String",
            Self::Leather => "Leather",
            Self::Arrow => "Arrows",
            Self::Feather => "Feathers",
            Self::Flint => "Flint",
            Self::Candle => "Candles",
            Self::Bottle => "Glass Bottles",
            Self::Iron => "Iron Ingots",
            Self::Coal => "Coal",
            Self::Tools => "Tools",
            Self::Ale => "Ale",
        }
    }

    /// Associated Minecraft item key for player trading (`None` for internal town goods).
    #[must_use]
    pub const fn item_key(self) -> Option<&'static str> {
        match self {
            Self::Wheat => Some("minecraft:wheat"),
            Self::Bread => Some("minecraft:bread"),
            Self::Carrot => Some("minecraft:carrot"),
            Self::Potato => Some("minecraft:potato"),
            Self::Beetroot => Some("minecraft:beetroot"),
            Self::Apple => Some("minecraft:apple"),
            Self::Cod => Some("minecraft:cod"),
            Self::Salmon => Some("minecraft:salmon"),
            Self::Beef => Some("minecraft:cooked_beef"),
            Self::Pork => Some("minecraft:cooked_porkchop"),
            Self::Mutton => Some("minecraft:cooked_mutton"),
            Self::Chicken => Some("minecraft:cooked_chicken"),
            Self::Honey => Some("minecraft:honey_bottle"),
            Self::Wool => Some("minecraft:white_wool"),
            Self::String => Some("minecraft:string"),
            Self::Leather => Some("minecraft:leather"),
            Self::Arrow => Some("minecraft:arrow"),
            Self::Feather => Some("minecraft:feather"),
            Self::Flint => Some("minecraft:flint"),
            Self::Candle => Some("minecraft:candle"),
            Self::Bottle => Some("minecraft:glass_bottle"),
            Self::Iron => Some("minecraft:iron_ingot"),
            Self::Coal => Some("minecraft:coal"),
            Self::Flour | Self::Tools | Self::Ale => None,
        }
    }

    /// Whether players can buy/sell this commodity directly at village stalls (`Goods.kt`).
    #[must_use]
    pub const fn is_traded(self) -> bool {
        !matches!(self, Self::Flour | Self::Tools | Self::Ale)
    }

    /// Baseline unit value in Guild Marks when stock equals the village's target reserve (`Goods.kt`).
    #[must_use]
    pub const fn base_price(self) -> f32 {
        match self {
            Self::Wheat | Self::Beetroot | Self::Feather => 0.04,
            Self::Flour | Self::Potato | Self::Flint => 0.05,
            Self::Carrot | Self::Bottle => 0.06,
            Self::String | Self::Ale => 0.08,
            Self::Apple | Self::Arrow => 0.10,
            Self::Cod | Self::Coal => 0.12,
            Self::Salmon | Self::Chicken => 0.15,
            Self::Bread => 0.17,
            Self::Mutton => 0.20,
            Self::Beef | Self::Pork | Self::Wool => 0.25,
            Self::Leather | Self::Candle => 0.30,
            Self::Honey => 0.40,
            Self::Iron => 0.50,
            Self::Tools => 1.50,
        }
    }

    /// Target days of local reserve a village prefers to hold (`Goods.kt`).
    #[must_use]
    pub const fn keep_days(self) -> f32 {
        match self {
            Self::Bread => 1.2,
            Self::Flour
            | Self::Cod
            | Self::Salmon
            | Self::Beef
            | Self::Pork
            | Self::Mutton
            | Self::Chicken
            | Self::Ale => 2.0,
            Self::Carrot | Self::Beetroot | Self::Apple => 4.0,
            Self::Potato | Self::Honey => 5.0,
            Self::Arrow => 6.0,
            Self::Feather | Self::Flint | Self::Candle | Self::Bottle => 8.0,
            Self::Wheat
            | Self::Wool
            | Self::String
            | Self::Leather
            | Self::Iron
            | Self::Coal
            | Self::Tools => 10.0,
        }
    }

    /// Spoilage half-life in days (`0.0` means non-perishable; `Goods.kt`).
    #[must_use]
    pub const fn half_life_days(self) -> f32 {
        match self {
            Self::Cod | Self::Salmon => 2.0,
            Self::Chicken => 2.5,
            Self::Beef | Self::Pork | Self::Mutton => 3.0,
            Self::Bread => 5.0,
            Self::Ale => 6.0,
            Self::Apple => 14.0,
            Self::Carrot | Self::Beetroot => 20.0,
            Self::Potato => 24.0,
            Self::Flour => 60.0,
            Self::Wheat => 200.0,
            Self::Honey
            | Self::Wool
            | Self::String
            | Self::Leather
            | Self::Arrow
            | Self::Feather
            | Self::Flint
            | Self::Candle
            | Self::Bottle
            | Self::Iron
            | Self::Coal
            | Self::Tools => 0.0,
        }
    }

    /// Meals provided per unit of food (`0.0` for non-foods; `Goods.kt`).
    #[must_use]
    pub const fn food_meals(self) -> f32 {
        match self {
            Self::Beetroot => 0.25,
            Self::Carrot => 0.6,
            Self::Potato | Self::Apple => 0.8,
            Self::Bread | Self::Cod => 1.0,
            Self::Salmon | Self::Mutton | Self::Chicken | Self::Honey => 1.2,
            Self::Beef | Self::Pork => 1.6,
            Self::Wheat
            | Self::Flour
            | Self::Wool
            | Self::String
            | Self::Leather
            | Self::Arrow
            | Self::Feather
            | Self::Flint
            | Self::Candle
            | Self::Bottle
            | Self::Iron
            | Self::Coal
            | Self::Tools
            | Self::Ale => 0.0,
        }
    }

    /// Default player trade lot size (units per buy/sell click).
    #[must_use]
    pub const fn default_lot_size(self) -> u16 {
        match self {
            Self::Wheat | Self::Potato | Self::Carrot | Self::Beetroot | Self::Arrow => 16,
            Self::Bread
            | Self::Apple
            | Self::Cod
            | Self::Salmon
            | Self::Feather
            | Self::Flint
            | Self::String
            | Self::Bottle
            | Self::Coal => 8,
            Self::Beef
            | Self::Pork
            | Self::Mutton
            | Self::Chicken
            | Self::Wool
            | Self::Leather
            | Self::Candle
            | Self::Iron => 4,
            Self::Honey | Self::Flour | Self::Tools | Self::Ale => 2,
        }
    }
}

/// Settlement size bracket determined by built advances (`VillageRec.kt::Size`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum VillageSize {
    Hamlet = 0,
    Village = 1,
    Town = 2,
    City = 3,
}

impl VillageSize {
    /// Decodes a wire village size byte.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::Hamlet),
            1 => Ok(Self::Village),
            2 => Ok(Self::Town),
            3 => Ok(Self::City),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Maps an advance count to its canonical settlement size (`VillageRec.kt`).
    #[must_use]
    pub const fn from_advance_index(advance_index: u8) -> Self {
        match advance_index {
            0..=1 => Self::Hamlet,
            2..=5 => Self::Village,
            6..=7 => Self::Town,
            _ => Self::City,
        }
    }

    /// Human-readable settlement size label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hamlet => "Hamlet",
            Self::Village => "Village",
            Self::Town => "Town",
            Self::City => "City",
        }
    }
}

/// Materialization / off-screen simulation mode of a village (`VillageRec.kt::Live`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum VillageLiveState {
    /// Player within 96 blocks; entities and streets materialized.
    Live = 0,
    /// Off-screen; simulated at high speed in contiguous `SoA` storage.
    Sleeping = 1,
    /// Temporarily throttled over budget.
    Paused = 2,
    /// Bell destroyed; village abandoned.
    Lost = 3,
}

impl VillageLiveState {
    /// Decodes a wire live-state byte.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::Live),
            1 => Ok(Self::Sleeping),
            2 => Ok(Self::Paused),
            3 => Ok(Self::Lost),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// Four seasonal Grand Festivals (`FestivalKind.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FestivalKind {
    /// Spring: ribbon pole, ribbon weave, and ribbon hunt.
    Ribbonwake = 1,
    /// Summer: great fire, sun wheel, and archery at the butts.
    Sunhearth = 2,
    /// Autumn: harvest stack, turning rings, and produce show.
    Sheafmoot = 3,
    /// Winter: lantern tree, lantern riddles, and dusk release.
    Lanternrise = 4,
}

impl FestivalKind {
    /// All four seasonal grand festivals in calendar order.
    pub const ALL: [Self; 4] = [
        Self::Ribbonwake,
        Self::Sunhearth,
        Self::Sheafmoot,
        Self::Lanternrise,
    ];

    /// Decodes a wire festival byte (`1..=4`).
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Ribbonwake),
            2 => Ok(Self::Sunhearth),
            3 => Ok(Self::Sheafmoot),
            4 => Ok(Self::Lanternrise),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Maps season ordinal (`0 = Spring`, `1 = Summer`, `2 = Autumn`, `3 = Winter`) to its Grand Festival.
    #[must_use]
    pub const fn from_season_index(season_index: u8) -> Self {
        match season_index % 4 {
            0 => Self::Ribbonwake,
            1 => Self::Sunhearth,
            2 => Self::Sheafmoot,
            _ => Self::Lanternrise,
        }
    }

    /// Lowercase oracle identifier (`FestivalKind.id`).
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Ribbonwake => "ribbonwake",
            Self::Sunhearth => "sunhearth",
            Self::Sheafmoot => "sheafmoot",
            Self::Lanternrise => "lanternrise",
        }
    }

    /// Display title for banners and town crier announcements.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Ribbonwake => "The Ribbonwake",
            Self::Sunhearth => "The Sunhearth",
            Self::Sheafmoot => "The Sheafmoot",
            Self::Lanternrise => "The Lanternrise",
        }
    }

    /// Signature RGB glow accent (`FestivalKind.color`).
    #[must_use]
    pub const fn color_rgb(self) -> u32 {
        match self {
            Self::Ribbonwake => 0x00F2_A6C8,
            Self::Sunhearth => 0x00F5_B342,
            Self::Sheafmoot => 0x00E0_8B3C,
            Self::Lanternrise => 0x00F6_DE96,
        }
    }

    /// Verified festival music sound event key in `assets/guildmark/sounds.json`.
    #[must_use]
    pub const fn music_cue(self) -> &'static str {
        match self {
            Self::Ribbonwake => "festival.ribbonwake.0",
            Self::Sunhearth => "festival.sunhearth.0",
            Self::Sheafmoot => "festival.sheafmoot.0",
            Self::Lanternrise => "festival.lanternrise.0",
        }
    }
}

/// Lifecycle phase of a nocturnal village monster raid / siege (`Sieges.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SiegePhase {
    None = 0,
    Warning = 1,
    Active = 2,
    Won = 3,
    Lost = 4,
}

impl SiegePhase {
    /// Decodes a wire siege phase byte.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::None),
            1 => Ok(Self::Warning),
            2 => Ok(Self::Active),
            3 => Ok(Self::Won),
            4 => Ok(Self::Lost),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// Transit lifecycle of a trade caravan wagon along a road (`CaravanData.kt::Phase`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CaravanPhase {
    Planned = 0,
    Waiting = 1,
    Rolling = 2,
    Struck = 3,
    Waylaid = 4,
    Standing = 5,
    Leaving = 6,
}

impl CaravanPhase {
    /// Decodes a wire caravan phase byte.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::Planned),
            1 => Ok(Self::Waiting),
            2 => Ok(Self::Rolling),
            3 => Ok(Self::Struck),
            4 => Ok(Self::Waylaid),
            5 => Ok(Self::Standing),
            6 => Ok(Self::Leaving),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// Turning-mill work state (`Mills.kt::MillWork`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MillWorkState {
    Idle = 0,
    Working = 1,
    Broken = 2,
}

impl MillWorkState {
    /// Decodes a wire mill work-state byte.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::Idle),
            1 => Ok(Self::Working),
            2 => Ok(Self::Broken),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// Player homestead development tier (`Homestead.kt::HomesteadTiers`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum HomesteadTier {
    Staked = 0,
    Cottage = 1,
    Farmstead = 2,
    Manor = 3,
}

impl HomesteadTier {
    /// Decodes a wire homestead tier byte.
    pub const fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            0 => Ok(Self::Staked),
            1 => Ok(Self::Cottage),
            2 => Ok(Self::Farmstead),
            3 => Ok(Self::Manor),
            _ => Err(WireError::InvalidTag(v)),
        }
    }

    /// Lowercase oracle key (`HomesteadTiers.key`).
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Staked => "staked",
            Self::Cottage => "cottage",
            Self::Farmstead => "farmstead",
            Self::Manor => "manor",
        }
    }

    /// Display name for the homestead status panel.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Staked => "Staked Plot",
            Self::Cottage => "Cottage",
            Self::Farmstead => "Farmstead",
            Self::Manor => "Manor",
        }
    }

    /// Commission cost in Guild Marks to build this tier (`HomesteadTiers.TIERS`).
    #[must_use]
    pub const fn marks_cost(self) -> u32 {
        match self {
            Self::Staked => HOMESTEAD_CHARTER_MARKS,
            Self::Cottage => 80,
            Self::Farmstead => 300,
            Self::Manor => 800,
        }
    }

    /// Number of builders assigned to raise this tier (`HomesteadTiers.TIERS`).
    #[must_use]
    pub const fn crew_size(self) -> u8 {
        match self {
            Self::Staked => 0,
            Self::Cottage => 3,
            Self::Farmstead => 4,
            Self::Manor => 5,
        }
    }

    /// Daylight workdays required to complete this tier (`HomesteadTiers.TIERS`).
    #[must_use]
    pub const fn build_days(self) -> f32 {
        match self {
            Self::Staked => 0.0,
            Self::Cottage => 0.5,
            Self::Farmstead => 1.0,
            Self::Manor => 2.0,
        }
    }

    /// Daily Guild Mark upkeep once built.
    #[must_use]
    pub const fn upkeep_per_day(self) -> u32 {
        match self {
            Self::Staked => 0,
            Self::Cottage => 2,
            Self::Farmstead => 5,
            Self::Manor => 12,
        }
    }

    /// Next sequential upgrade tier, if not already a `Manor`.
    #[must_use]
    pub const fn next_tier(self) -> Option<Self> {
        match self {
            Self::Staked => Some(Self::Cottage),
            Self::Cottage => Some(Self::Farmstead),
            Self::Farmstead => Some(Self::Manor),
            Self::Manor => None,
        }
    }
}

/// Live local market quote for one tradeable commodity (`MarketGood`).
#[derive(Clone, Debug, PartialEq)]
pub struct MarketGoodQuote {
    /// Commodity identifier.
    pub good: TradeGood,
    /// Whole units currently available in the village market.
    pub stock: u32,
    /// Village's preferred reserve target in whole units.
    pub keep_target: u32,
    /// Current price per single unit in Guild Marks.
    pub unit_price_marks: f32,
    /// Units per buy lot (`0` if out of stock).
    pub buy_lot_count: u16,
    /// Guild Marks charged for one buy lot.
    pub buy_lot_marks: u32,
    /// Units per sell lot (`0` if market is oversupplied).
    pub sell_lot_count: u16,
    /// Guild Marks paid for one sell lot.
    pub sell_lot_marks: u32,
    /// Daily price direction: `-1` falling, `0` steady, `1` rising.
    pub trend: i8,
    /// Ratio of current unit price to base price (`0.45..=4.0`).
    pub price_ratio: f32,
}

/// Road-coach fast-travel destination reachable from a village (`CoachStop`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoachStopSummary {
    /// Road network route identifier.
    pub road_id: u32,
    /// Destination village identifier.
    pub dest_village_id: i64,
    /// Destination village name (or coordinates label if undiscovered).
    pub dest_name: String,
    /// Destination X block coordinate.
    pub dest_x: i32,
    /// Destination Y block coordinate.
    pub dest_y: i32,
    /// Destination Z block coordinate.
    pub dest_z: i32,
    /// Guild Mark fare (`max(3, distance / 60)`).
    pub fare_marks: u32,
    /// Horizontal road length in blocks.
    pub distance_blocks: u32,
    /// Whether the destination village has been discovered.
    pub discovered: bool,
}

/// Local mill & Era II+ industry output summary for a village.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MillIndustrySummary {
    /// Current turning-mill operational state.
    pub mill_state: MillWorkState,
    /// Number of wind/water mills operating in this settlement.
    pub mill_count: u8,
    /// Number of foundry/industry cores operating in this settlement.
    pub foundry_count: u8,
    /// Estimated flour units ground per in-game hour.
    pub flour_per_hour: f32,
    /// Estimated tool/iron output units per in-game hour.
    pub iron_tools_per_hour: f32,
    /// Aggregate mechanical/aether axle power rating.
    pub power_output: f32,
}

/// Active festival or weekly market day summary for a village.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveFestivalSummary {
    /// Seasonal Grand Festival kind (even on market days, reflects current season's festival).
    pub kind: FestivalKind,
    /// `true` for a weekly 1-in-7 village Market Day; `false` for a seasonal Grand Festival.
    pub market_day: bool,
    /// Remaining days including today.
    pub days_remaining: u8,
    /// Contract payout bonus percentage (canonically `25%`).
    pub contract_bonus_pct: u8,
    /// Verified music or sound event key in `assets/guildmark/sounds.json`.
    pub music_cue: String,
}

/// Active or recently resolved village siege status (`Sieges.kt`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActiveSiegeSummary {
    /// Unique siege identifier.
    pub siege_id: u32,
    /// Current siege phase.
    pub phase: SiegePhase,
    /// Current wave (`1..=total_waves`).
    pub wave: u8,
    /// Total waves expected in this siege.
    pub total_waves: u8,
    /// Hostile raiders currently alive in the active wave.
    pub hostiles_remaining: u16,
    /// Villagers/townsfolk lost during this siege.
    pub villagers_lost: u8,
    /// Casualty limit (`3`) that triggers siege defeat.
    pub villagers_lost_limit: u8,
    /// Relative threat intensity (`1.0` = baseline hamlet raid).
    pub threat_level: f32,
    /// Remaining 20 Hz ticks before dawn disperses the horde.
    pub ticks_until_dawn: u32,
}

/// Summary of a player's claimed homestead (`Homestead.kt`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomesteadSummary {
    /// Persistent homestead identifier.
    pub homestead_id: i64,
    /// Owning player's UUID string.
    pub owner_uuid: String,
    /// Associated nearby village ID, if linked to a settlement.
    pub village_id: Option<i64>,
    /// Charter post X coordinate.
    pub x: i32,
    /// Charter post Y coordinate.
    pub y: i32,
    /// Charter post Z coordinate.
    pub z: i32,
    /// Completed homestead tier.
    pub tier: HomesteadTier,
    /// Target tier currently under construction (equals `tier` when idle).
    pub target_tier: HomesteadTier,
    /// Construction progress (`0..=100`).
    pub build_progress_pct: u8,
    /// Daily Guild Mark upkeep.
    pub upkeep_marks_per_day: u32,
    /// Construction supply units stocked in the homestead crate.
    pub supply_units: u32,
}

/// Compact roster entry for one Townsfolk NPC inside a village.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VillageTownspersonSummary {
    /// Persistent NPC identifier in `townsfolk` table.
    pub npc_id: i64,
    /// Runtime entity ID (deterministic positive ID when materialized).
    pub entity_id: i32,
    /// Generated full name (`Names.kt`).
    pub name: String,
    /// Civic occupation.
    pub role: TownRole,
    /// Recorded voice timbre bank.
    pub timbre: VoiceTimbre,
    /// Texture look variant index.
    pub look_variant: u8,
    /// Assigned village home ID (`-1` if none).
    pub home_id: i32,
    /// Verified greeting `.ogg` sound key from `assets/guildmark/sounds.json`.
    pub greeting_voice_key: String,
}

/// High-level summary of a living village sent over `CHANNEL_SETTLEMENT`.
#[derive(Clone, Debug, PartialEq)]
pub struct VillageSummary {
    /// Persistent village identifier.
    pub village_id: i64,
    /// Deterministic village name (`VillageNames.kt`).
    pub name: String,
    /// Bell-square X coordinate.
    pub x: i32,
    /// Bell-square Y coordinate.
    pub y: i32,
    /// Bell-square Z coordinate.
    pub z: i32,
    /// Settlement footprint radius in blocks (`20..=48`).
    pub radius: u16,
    /// Hamlet / Village / Town / City bracket.
    pub size: VillageSize,
    /// Live / Sleeping / Paused / Lost simulation state.
    pub live_state: VillageLiveState,
    /// Economic prosperity rating (`0.0..=100.0`).
    pub prosperity: f32,
    /// Resident population count.
    pub population: u16,
    /// Townsfolk morale (`0.0..=100.0`).
    pub morale: f32,
    /// Player standing with this village.
    pub standing: i32,
    /// Currently active Grand Festival or Market Day, if any.
    pub active_festival: Option<ActiveFestivalSummary>,
    /// Currently active siege, if any.
    pub active_siege: Option<ActiveSiegeSummary>,
    /// Local mill & industry output snapshot.
    pub industry: MillIndustrySummary,
    /// Number of caravans currently inbound to or outbound from this village.
    pub active_caravans: u16,
}

/// Client -> Server settlement, market, coach, and homestead requests (`guildmark:settlement`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettlementC2S {
    /// Requests a village's overview, townsfolk roster, and coach stops.
    RequestVillageSummary {
        /// Target village identifier.
        village_id: i64,
    },
    /// Opens or refreshes a village's local market ledger.
    RequestMarket {
        /// Target village identifier.
        village_id: i64,
    },
    /// Buys `lots` of `good` from the village market using Guild Marks.
    TradeBuy {
        /// Target village identifier.
        village_id: i64,
        /// Commodity to buy.
        good: TradeGood,
        /// Number of standard lots to buy.
        lots: u16,
    },
    /// Sells `lots` of `good` into the village market for Guild Marks.
    TradeSell {
        /// Target village identifier.
        village_id: i64,
        /// Commodity to sell.
        good: TradeGood,
        /// Number of standard lots to sell.
        lots: u16,
    },
    /// Requests available road-coach stops departing `village_id`.
    RequestCoachStops {
        /// Departure village identifier.
        village_id: i64,
    },
    /// Boards a road-coach from `from_village_id` along `road_id`.
    RideCoach {
        /// Departure village identifier.
        from_village_id: i64,
        /// Selected road identifier.
        road_id: u32,
        /// Destination X coordinate for sanity check.
        dest_x: i32,
        /// Destination Z coordinate for sanity check.
        dest_z: i32,
    },
    /// Accepts an active Co-Op party member's follow-coach offer on the player's own fare.
    FollowPartyCoach,
    /// Stakes a new player homestead plot using a Charter (`120` Guild Marks).
    ClaimHomestead {
        /// Optional nearby village ID.
        village_id: Option<i64>,
        /// Charter post X coordinate.
        x: i32,
        /// Charter post Y coordinate.
        y: i32,
        /// Charter post Z coordinate.
        z: i32,
        /// Horizontal facing (`0 = South`, `1 = West`, `2 = North`, `3 = East`).
        facing: u8,
    },
    /// Commissions the next sequential tier upgrade on an owned homestead.
    UpgradeHomestead {
        /// Owned homestead identifier.
        homestead_id: i64,
        /// Requested upgrade tier.
        target_tier: HomesteadTier,
    },
    /// Deposits construction supply units into a homestead's supply crate.
    SupplyHomestead {
        /// Owned homestead identifier.
        homestead_id: i64,
        /// Supply units deposited.
        supply_units: u32,
    },
}

impl SettlementC2S {
    /// Encodes this client settlement packet into framed Guildmark wire bytes.
    #[allow(clippy::too_many_lines)]
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::RequestVillageSummary { village_id } => {
                let mut w = Writer::with_header(10);
                w.u8(1);
                w.i64(*village_id);
                w.into_vec()
            }
            Self::RequestMarket { village_id } => {
                let mut w = Writer::with_header(10);
                w.u8(2);
                w.i64(*village_id);
                w.into_vec()
            }
            Self::TradeBuy {
                village_id,
                good,
                lots,
            } => {
                let mut w = Writer::with_header(14);
                w.u8(3);
                w.i64(*village_id);
                w.u8(*good as u8);
                w.u16(*lots);
                w.into_vec()
            }
            Self::TradeSell {
                village_id,
                good,
                lots,
            } => {
                let mut w = Writer::with_header(14);
                w.u8(4);
                w.i64(*village_id);
                w.u8(*good as u8);
                w.u16(*lots);
                w.into_vec()
            }
            Self::RequestCoachStops { village_id } => {
                let mut w = Writer::with_header(10);
                w.u8(5);
                w.i64(*village_id);
                w.into_vec()
            }
            Self::RideCoach {
                from_village_id,
                road_id,
                dest_x,
                dest_z,
            } => {
                let mut w = Writer::with_header(22);
                w.u8(6);
                w.i64(*from_village_id);
                w.u32(*road_id);
                w.i32(*dest_x);
                w.i32(*dest_z);
                w.into_vec()
            }
            Self::FollowPartyCoach => {
                let mut w = Writer::with_header(2);
                w.u8(7);
                w.into_vec()
            }
            Self::ClaimHomestead {
                village_id,
                x,
                y,
                z,
                facing,
            } => {
                let mut w = Writer::with_header(24);
                w.u8(8);
                match village_id {
                    Some(id) => {
                        w.bool(true);
                        w.i64(*id);
                    }
                    None => w.bool(false),
                }
                w.i32(*x);
                w.i32(*y);
                w.i32(*z);
                w.u8(*facing);
                w.into_vec()
            }
            Self::UpgradeHomestead {
                homestead_id,
                target_tier,
            } => {
                let mut w = Writer::with_header(12);
                w.u8(9);
                w.i64(*homestead_id);
                w.u8(*target_tier as u8);
                w.into_vec()
            }
            Self::SupplyHomestead {
                homestead_id,
                supply_units,
            } => {
                let mut w = Writer::with_header(14);
                w.u8(10);
                w.i64(*homestead_id);
                w.u32(*supply_units);
                w.into_vec()
            }
        }
    }

    /// Decodes a framed `guildmark:settlement` client packet.
    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        match r.u8()? {
            1 => Ok(Self::RequestVillageSummary {
                village_id: r.i64()?,
            }),
            2 => Ok(Self::RequestMarket {
                village_id: r.i64()?,
            }),
            3 => Ok(Self::TradeBuy {
                village_id: r.i64()?,
                good: TradeGood::from_u8(r.u8()?)?,
                lots: r.u16()?,
            }),
            4 => Ok(Self::TradeSell {
                village_id: r.i64()?,
                good: TradeGood::from_u8(r.u8()?)?,
                lots: r.u16()?,
            }),
            5 => Ok(Self::RequestCoachStops {
                village_id: r.i64()?,
            }),
            6 => Ok(Self::RideCoach {
                from_village_id: r.i64()?,
                road_id: r.u32()?,
                dest_x: r.i32()?,
                dest_z: r.i32()?,
            }),
            7 => Ok(Self::FollowPartyCoach),
            8 => {
                let village_id = if r.bool()? { Some(r.i64()?) } else { None };
                Ok(Self::ClaimHomestead {
                    village_id,
                    x: r.i32()?,
                    y: r.i32()?,
                    z: r.i32()?,
                    facing: r.u8()?,
                })
            }
            9 => Ok(Self::UpgradeHomestead {
                homestead_id: r.i64()?,
                target_tier: HomesteadTier::from_u8(r.u8()?)?,
            }),
            10 => Ok(Self::SupplyHomestead {
                homestead_id: r.i64()?,
                supply_units: r.u32()?,
            }),
            t => Err(WireError::InvalidTag(t)),
        }
    }
}

/// Server -> Client authoritative village, market, coach, festival, siege, caravan, and homestead updates (`guildmark:settlement`).
#[derive(Clone, Debug, PartialEq)]
pub enum SettlementS2C {
    /// Complete settlement overview including resident townsfolk and coach stops.
    VillageOverview {
        /// Village state summary.
        summary: VillageSummary,
        /// Materialized townsfolk roster.
        townsfolk: Vec<VillageTownspersonSummary>,
        /// Available road-coach destinations.
        coach_stops: Vec<CoachStopSummary>,
    },
    /// Local market quotes for all tradeable goods in `village_id`.
    MarketSnapshot {
        /// Village identifier.
        village_id: i64,
        /// Village display name.
        village_name: String,
        /// Player's current Guild Marks balance.
        player_marks: i64,
        /// Player's standing with this village.
        standing: i32,
        /// Live market quotes.
        quotes: Vec<MarketGoodQuote>,
    },
    /// Outcome of an atomic buy/sell trade transaction.
    TradeResult {
        /// Village identifier.
        village_id: i64,
        /// Traded commodity.
        good: TradeGood,
        /// `true` if player bought from market; `false` if player sold to market.
        bought: bool,
        /// Units exchanged (`0` when rejected).
        quantity: u32,
        /// Signed change in the player's Guild Marks.
        marks_delta: i64,
        /// Updated player Guild Marks balance.
        new_player_marks: i64,
        /// Updated village market stock for `good`.
        new_stock: u32,
        /// Whether the trade succeeded.
        accepted: bool,
        /// Status message for the UI ledger.
        message: String,
        /// Optional verified SFX cue key from `assets/guildmark/sounds.json`.
        sfx_cue: Option<String>,
    },
    /// Available road-coach destinations from `from_village_id`.
    CoachStops {
        /// Departure village identifier.
        from_village_id: i64,
        /// Reachable road-coach stops.
        stops: Vec<CoachStopSummary>,
    },
    /// Authoritative road-coach departure / arrival confirmation.
    CoachTravelResult {
        /// Whether boarding succeeded.
        accepted: bool,
        /// Destination village identifier.
        dest_village_id: i64,
        /// Destination village display name.
        dest_name: String,
        /// Arrival coordinates `[x, y, z]`.
        dest_pos: [i32; 3],
        /// Guild Marks deducted (`0` when rejected).
        fare_paid: u32,
        /// Updated player Guild Marks balance.
        new_player_marks: i64,
        /// Whether nearby Co-Op party members received a follow-coach offer.
        party_follow_offered: bool,
        /// Status message for the HUD/chat.
        message: String,
        /// Optional verified SFX cue key from `assets/guildmark/sounds.json`.
        sfx_cue: Option<String>,
    },
    /// Co-Op party prompt allowing nearby mates to ride after a departing coach on their own fare.
    CoachPartyOffer {
        /// Name or UUID of the party member who boarded first.
        leader_name: String,
        /// Destination village name.
        dest_name: String,
        /// Fare required in Guild Marks.
        fare_marks: u32,
        /// Remaining offer duration in 20 Hz ticks.
        expires_ticks: u16,
    },
    /// Festival or Market Day state update for a village.
    FestivalUpdate {
        /// Village identifier.
        village_id: i64,
        /// Village display name.
        village_name: String,
        /// Active festival summary, or `None` when festivities conclude.
        festival: Option<ActiveFestivalSummary>,
        /// Callout text for the client festival banner.
        banner_message: String,
        /// Optional verified music or SFX key from `assets/guildmark/sounds.json`.
        sfx_cue: Option<String>,
    },
    /// Siege warning, wave progress, or resolution update for a village.
    SiegeUpdate {
        /// Village identifier.
        village_id: i64,
        /// Village display name.
        village_name: String,
        /// Current siege telemetry.
        siege: ActiveSiegeSummary,
        /// Callout text for the client siege banner.
        banner_message: String,
        /// Optional verified SFX key from `assets/guildmark/sounds.json`.
        sfx_cue: Option<String>,
    },
    /// Homestead claim, upgrade, supply, or upkeep update.
    HomesteadUpdate {
        /// Updated homestead snapshot.
        homestead: HomesteadSummary,
        /// Whether the requested action succeeded.
        accepted: bool,
        /// Feedback message.
        message: String,
        /// Optional verified SFX key from `assets/guildmark/sounds.json`.
        sfx_cue: Option<String>,
    },
    /// Caravan transit, arrival, or waylay event along a road route.
    CaravanEvent {
        /// Unique caravan identifier.
        caravan_id: u64,
        /// Origin village identifier.
        origin_village_id: i64,
        /// Destination village identifier.
        dest_village_id: i64,
        /// Road identifier traversed.
        road_id: u32,
        /// Current caravan transit phase.
        phase: CaravanPhase,
        /// Normalized transit progress (`0.0..=1.0`).
        progress: f32,
        /// Primary cargo commodity.
        primary_good: TradeGood,
        /// Cargo units aboard the wagon.
        cargo_units: u16,
        /// Optional verified SFX key from `assets/guildmark/sounds.json`.
        sfx_cue: Option<String>,
    },
}

fn write_festival(w: &mut Writer, festival: &ActiveFestivalSummary) {
    w.u8(festival.kind as u8);
    w.bool(festival.market_day);
    w.u8(festival.days_remaining);
    w.u8(festival.contract_bonus_pct);
    w.str(&festival.music_cue);
}

fn read_festival(r: &mut Reader<'_>) -> Result<ActiveFestivalSummary, WireError> {
    Ok(ActiveFestivalSummary {
        kind: FestivalKind::from_u8(r.u8()?)?,
        market_day: r.bool()?,
        days_remaining: r.u8()?,
        contract_bonus_pct: r.u8()?,
        music_cue: r.str()?,
    })
}

fn write_siege(w: &mut Writer, siege: &ActiveSiegeSummary) {
    w.u32(siege.siege_id);
    w.u8(siege.phase as u8);
    w.u8(siege.wave);
    w.u8(siege.total_waves);
    w.u16(siege.hostiles_remaining);
    w.u8(siege.villagers_lost);
    w.u8(siege.villagers_lost_limit);
    w.f32(siege.threat_level);
    w.u32(siege.ticks_until_dawn);
}

fn read_siege(r: &mut Reader<'_>) -> Result<ActiveSiegeSummary, WireError> {
    Ok(ActiveSiegeSummary {
        siege_id: r.u32()?,
        phase: SiegePhase::from_u8(r.u8()?)?,
        wave: r.u8()?,
        total_waves: r.u8()?,
        hostiles_remaining: r.u16()?,
        villagers_lost: r.u8()?,
        villagers_lost_limit: r.u8()?,
        threat_level: r.f32()?,
        ticks_until_dawn: r.u32()?,
    })
}

fn write_coach_stops(w: &mut Writer, stops: &[CoachStopSummary]) {
    let count = stops.len().min(MAX_COACH_STOPS);
    w.u16(count as u16);
    for stop in &stops[..count] {
        w.u32(stop.road_id);
        w.i64(stop.dest_village_id);
        w.str(&stop.dest_name);
        w.i32(stop.dest_x);
        w.i32(stop.dest_y);
        w.i32(stop.dest_z);
        w.u32(stop.fare_marks);
        w.u32(stop.distance_blocks);
        w.bool(stop.discovered);
    }
}

fn read_coach_stops(r: &mut Reader<'_>) -> Result<Vec<CoachStopSummary>, WireError> {
    let count = usize::from(r.u16()?);
    if count > MAX_COACH_STOPS {
        return Err(WireError::LimitExceeded("coach_stops"));
    }
    let mut stops = Vec::with_capacity(count);
    for _ in 0..count {
        stops.push(CoachStopSummary {
            road_id: r.u32()?,
            dest_village_id: r.i64()?,
            dest_name: r.str()?,
            dest_x: r.i32()?,
            dest_y: r.i32()?,
            dest_z: r.i32()?,
            fare_marks: r.u32()?,
            distance_blocks: r.u32()?,
            discovered: r.bool()?,
        });
    }
    Ok(stops)
}

fn write_homestead(w: &mut Writer, h: &HomesteadSummary) {
    w.i64(h.homestead_id);
    w.str(&h.owner_uuid);
    match h.village_id {
        Some(id) => {
            w.bool(true);
            w.i64(id);
        }
        None => w.bool(false),
    }
    w.i32(h.x);
    w.i32(h.y);
    w.i32(h.z);
    w.u8(h.tier as u8);
    w.u8(h.target_tier as u8);
    w.u8(h.build_progress_pct);
    w.u32(h.upkeep_marks_per_day);
    w.u32(h.supply_units);
}

fn read_homestead(r: &mut Reader<'_>) -> Result<HomesteadSummary, WireError> {
    let homestead_id = r.i64()?;
    let owner_uuid = r.str()?;
    let village_id = if r.bool()? { Some(r.i64()?) } else { None };
    Ok(HomesteadSummary {
        homestead_id,
        owner_uuid,
        village_id,
        x: r.i32()?,
        y: r.i32()?,
        z: r.i32()?,
        tier: HomesteadTier::from_u8(r.u8()?)?,
        target_tier: HomesteadTier::from_u8(r.u8()?)?,
        build_progress_pct: r.u8()?,
        upkeep_marks_per_day: r.u32()?,
        supply_units: r.u32()?,
    })
}

impl SettlementS2C {
    /// Encodes this server settlement packet into framed Guildmark wire bytes.
    #[allow(clippy::too_many_lines)]
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::VillageOverview {
                summary,
                townsfolk,
                coach_stops,
            } => {
                let npc_count = townsfolk.len().min(MAX_TOWNSFOLK_LIST);
                let stop_count = coach_stops.len().min(MAX_COACH_STOPS);
                let mut w =
                    Writer::with_header(128 + summary.name.len() + npc_count * 48 + stop_count * 40);
                w.u8(1);
                w.i64(summary.village_id);
                w.str(&summary.name);
                w.i32(summary.x);
                w.i32(summary.y);
                w.i32(summary.z);
                w.u16(summary.radius);
                w.u8(summary.size as u8);
                w.u8(summary.live_state as u8);
                w.f32(summary.prosperity);
                w.u16(summary.population);
                w.f32(summary.morale);
                w.i32(summary.standing);
                match &summary.active_festival {
                    Some(fest) => {
                        w.bool(true);
                        write_festival(&mut w, fest);
                    }
                    None => w.bool(false),
                }
                match &summary.active_siege {
                    Some(siege) => {
                        w.bool(true);
                        write_siege(&mut w, siege);
                    }
                    None => w.bool(false),
                }
                w.u8(summary.industry.mill_state as u8);
                w.u8(summary.industry.mill_count);
                w.u8(summary.industry.foundry_count);
                w.f32(summary.industry.flour_per_hour);
                w.f32(summary.industry.iron_tools_per_hour);
                w.f32(summary.industry.power_output);
                w.u16(summary.active_caravans);
                w.u16(npc_count as u16);
                for npc in &townsfolk[..npc_count] {
                    w.i64(npc.npc_id);
                    w.i32(npc.entity_id);
                    w.str(&npc.name);
                    w.u8(npc.role as u8);
                    w.u8(npc.timbre as u8);
                    w.u8(npc.look_variant);
                    w.i32(npc.home_id);
                    w.str(&npc.greeting_voice_key);
                }
                write_coach_stops(&mut w, coach_stops);
                w.into_vec()
            }
            Self::MarketSnapshot {
                village_id,
                village_name,
                player_marks,
                standing,
                quotes,
            } => {
                let count = quotes.len().min(MAX_MARKET_QUOTES);
                let mut w = Writer::with_header(32 + village_name.len() + count * 30);
                w.u8(2);
                w.i64(*village_id);
                w.str(village_name);
                w.i64(*player_marks);
                w.i32(*standing);
                w.u16(count as u16);
                for q in &quotes[..count] {
                    w.u8(q.good as u8);
                    w.u32(q.stock);
                    w.u32(q.keep_target);
                    w.f32(q.unit_price_marks);
                    w.u16(q.buy_lot_count);
                    w.u32(q.buy_lot_marks);
                    w.u16(q.sell_lot_count);
                    w.u32(q.sell_lot_marks);
                    w.u8(q.trend.to_le_bytes()[0]);
                    w.f32(q.price_ratio);
                }
                w.into_vec()
            }
            Self::TradeResult {
                village_id,
                good,
                bought,
                quantity,
                marks_delta,
                new_player_marks,
                new_stock,
                accepted,
                message,
                sfx_cue,
            } => {
                let mut w = Writer::with_header(48 + message.len());
                w.u8(3);
                w.i64(*village_id);
                w.u8(*good as u8);
                w.bool(*bought);
                w.u32(*quantity);
                w.i64(*marks_delta);
                w.i64(*new_player_marks);
                w.u32(*new_stock);
                w.bool(*accepted);
                w.str(message);
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
            Self::CoachStops {
                from_village_id,
                stops,
            } => {
                let mut w = Writer::with_header(16 + stops.len() * 40);
                w.u8(4);
                w.i64(*from_village_id);
                write_coach_stops(&mut w, stops);
                w.into_vec()
            }
            Self::CoachTravelResult {
                accepted,
                dest_village_id,
                dest_name,
                dest_pos,
                fare_paid,
                new_player_marks,
                party_follow_offered,
                message,
                sfx_cue,
            } => {
                let mut w = Writer::with_header(48 + dest_name.len() + message.len());
                w.u8(5);
                w.bool(*accepted);
                w.i64(*dest_village_id);
                w.str(dest_name);
                w.i32(dest_pos[0]);
                w.i32(dest_pos[1]);
                w.i32(dest_pos[2]);
                w.u32(*fare_paid);
                w.i64(*new_player_marks);
                w.bool(*party_follow_offered);
                w.str(message);
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
            Self::CoachPartyOffer {
                leader_name,
                dest_name,
                fare_marks,
                expires_ticks,
            } => {
                let mut w = Writer::with_header(16 + leader_name.len() + dest_name.len());
                w.u8(6);
                w.str(leader_name);
                w.str(dest_name);
                w.u32(*fare_marks);
                w.u16(*expires_ticks);
                w.into_vec()
            }
            Self::FestivalUpdate {
                village_id,
                village_name,
                festival,
                banner_message,
                sfx_cue,
            } => {
                let mut w = Writer::with_header(40 + village_name.len() + banner_message.len());
                w.u8(7);
                w.i64(*village_id);
                w.str(village_name);
                match festival {
                    Some(fest) => {
                        w.bool(true);
                        write_festival(&mut w, fest);
                    }
                    None => w.bool(false),
                }
                w.str(banner_message);
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
            Self::SiegeUpdate {
                village_id,
                village_name,
                siege,
                banner_message,
                sfx_cue,
            } => {
                let mut w = Writer::with_header(48 + village_name.len() + banner_message.len());
                w.u8(8);
                w.i64(*village_id);
                w.str(village_name);
                write_siege(&mut w, siege);
                w.str(banner_message);
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
            Self::HomesteadUpdate {
                homestead,
                accepted,
                message,
                sfx_cue,
            } => {
                let mut w =
                    Writer::with_header(56 + homestead.owner_uuid.len() + message.len());
                w.u8(9);
                write_homestead(&mut w, homestead);
                w.bool(*accepted);
                w.str(message);
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
            Self::CaravanEvent {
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
                let mut w = Writer::with_header(48);
                w.u8(10);
                w.u64(*caravan_id);
                w.i64(*origin_village_id);
                w.i64(*dest_village_id);
                w.u32(*road_id);
                w.u8(*phase as u8);
                w.f32(*progress);
                w.u8(*primary_good as u8);
                w.u16(*cargo_units);
                w.opt_str(sfx_cue.as_deref());
                w.into_vec()
            }
        }
    }

    /// Decodes a framed `guildmark:settlement` server packet.
    #[allow(clippy::too_many_lines)]
    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        match r.u8()? {
            1 => {
                let village_id = r.i64()?;
                let name = r.str()?;
                let x = r.i32()?;
                let y = r.i32()?;
                let z = r.i32()?;
                let radius = r.u16()?;
                let size = VillageSize::from_u8(r.u8()?)?;
                let live_state = VillageLiveState::from_u8(r.u8()?)?;
                let prosperity = r.f32()?;
                let population = r.u16()?;
                let morale = r.f32()?;
                let standing = r.i32()?;
                let active_festival = if r.bool()? {
                    Some(read_festival(&mut r)?)
                } else {
                    None
                };
                let active_siege = if r.bool()? {
                    Some(read_siege(&mut r)?)
                } else {
                    None
                };
                let industry = MillIndustrySummary {
                    mill_state: MillWorkState::from_u8(r.u8()?)?,
                    mill_count: r.u8()?,
                    foundry_count: r.u8()?,
                    flour_per_hour: r.f32()?,
                    iron_tools_per_hour: r.f32()?,
                    power_output: r.f32()?,
                };
                let active_caravans = r.u16()?;
                let npc_count = usize::from(r.u16()?);
                if npc_count > MAX_TOWNSFOLK_LIST {
                    return Err(WireError::LimitExceeded("townsfolk_list"));
                }
                let mut townsfolk = Vec::with_capacity(npc_count);
                for _ in 0..npc_count {
                    townsfolk.push(VillageTownspersonSummary {
                        npc_id: r.i64()?,
                        entity_id: r.i32()?,
                        name: r.str()?,
                        role: TownRole::from_u8(r.u8()?)?,
                        timbre: VoiceTimbre::from_u8(r.u8()?)?,
                        look_variant: r.u8()?,
                        home_id: r.i32()?,
                        greeting_voice_key: r.str()?,
                    });
                }
                let coach_stops = read_coach_stops(&mut r)?;
                Ok(Self::VillageOverview {
                    summary: VillageSummary {
                        village_id,
                        name,
                        x,
                        y,
                        z,
                        radius,
                        size,
                        live_state,
                        prosperity,
                        population,
                        morale,
                        standing,
                        active_festival,
                        active_siege,
                        industry,
                        active_caravans,
                    },
                    townsfolk,
                    coach_stops,
                })
            }
            2 => {
                let village_id = r.i64()?;
                let village_name = r.str()?;
                let player_marks = r.i64()?;
                let standing = r.i32()?;
                let count = usize::from(r.u16()?);
                if count > MAX_MARKET_QUOTES {
                    return Err(WireError::LimitExceeded("market_quotes"));
                }
                let mut quotes = Vec::with_capacity(count);
                for _ in 0..count {
                    quotes.push(MarketGoodQuote {
                        good: TradeGood::from_u8(r.u8()?)?,
                        stock: r.u32()?,
                        keep_target: r.u32()?,
                        unit_price_marks: r.f32()?,
                        buy_lot_count: r.u16()?,
                        buy_lot_marks: r.u32()?,
                        sell_lot_count: r.u16()?,
                        sell_lot_marks: r.u32()?,
                        trend: i8::from_le_bytes([r.u8()?]),
                        price_ratio: r.f32()?,
                    });
                }
                Ok(Self::MarketSnapshot {
                    village_id,
                    village_name,
                    player_marks,
                    standing,
                    quotes,
                })
            }
            3 => Ok(Self::TradeResult {
                village_id: r.i64()?,
                good: TradeGood::from_u8(r.u8()?)?,
                bought: r.bool()?,
                quantity: r.u32()?,
                marks_delta: r.i64()?,
                new_player_marks: r.i64()?,
                new_stock: r.u32()?,
                accepted: r.bool()?,
                message: r.str()?,
                sfx_cue: r.opt_str()?,
            }),
            4 => Ok(Self::CoachStops {
                from_village_id: r.i64()?,
                stops: read_coach_stops(&mut r)?,
            }),
            5 => Ok(Self::CoachTravelResult {
                accepted: r.bool()?,
                dest_village_id: r.i64()?,
                dest_name: r.str()?,
                dest_pos: [r.i32()?, r.i32()?, r.i32()?],
                fare_paid: r.u32()?,
                new_player_marks: r.i64()?,
                party_follow_offered: r.bool()?,
                message: r.str()?,
                sfx_cue: r.opt_str()?,
            }),
            6 => Ok(Self::CoachPartyOffer {
                leader_name: r.str()?,
                dest_name: r.str()?,
                fare_marks: r.u32()?,
                expires_ticks: r.u16()?,
            }),
            7 => {
                let village_id = r.i64()?;
                let village_name = r.str()?;
                let festival = if r.bool()? {
                    Some(read_festival(&mut r)?)
                } else {
                    None
                };
                let banner_message = r.str()?;
                let sfx_cue = r.opt_str()?;
                Ok(Self::FestivalUpdate {
                    village_id,
                    village_name,
                    festival,
                    banner_message,
                    sfx_cue,
                })
            }
            8 => Ok(Self::SiegeUpdate {
                village_id: r.i64()?,
                village_name: r.str()?,
                siege: read_siege(&mut r)?,
                banner_message: r.str()?,
                sfx_cue: r.opt_str()?,
            }),
            9 => Ok(Self::HomesteadUpdate {
                homestead: read_homestead(&mut r)?,
                accepted: r.bool()?,
                message: r.str()?,
                sfx_cue: r.opt_str()?,
            }),
            10 => Ok(Self::CaravanEvent {
                caravan_id: r.u64()?,
                origin_village_id: r.i64()?,
                dest_village_id: r.i64()?,
                road_id: r.u32()?,
                phase: CaravanPhase::from_u8(r.u8()?)?,
                progress: r.f32()?,
                primary_good: TradeGood::from_u8(r.u8()?)?,
                cargo_units: r.u16()?,
                sfx_cue: r.opt_str()?,
            }),
            t => Err(WireError::InvalidTag(t)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trade_goods_and_enums_match_oracle_tables() {
        assert_eq!(TradeGood::ALL.len(), TRADE_GOOD_COUNT);
        for (idx, &good) in TradeGood::ALL.iter().enumerate() {
            assert_eq!(good.as_index(), idx);
            assert_eq!(TradeGood::from_u8(idx as u8), Ok(good));
            assert_eq!(TradeGood::by_id(good.id()), Some(good));
            assert!(good.base_price() > 0.0);
            assert!(good.keep_days() > 0.0);
            assert_eq!(good.is_traded(), good.item_key().is_some());
        }

        for (idx, &role) in TownRole::ALL.iter().enumerate() {
            assert_eq!(TownRole::from_u8(idx as u8), Ok(role));
            assert_ne!(role.id(), "");
            assert_ne!(role.display_name(), "");
        }
        assert!(!TownRole::Child.is_adult());
        assert!(TownRole::Smith.is_adult());

        assert_eq!(FestivalKind::from_season_index(0), FestivalKind::Ribbonwake);
        assert_eq!(FestivalKind::from_season_index(1), FestivalKind::Sunhearth);
        assert_eq!(FestivalKind::from_season_index(2), FestivalKind::Sheafmoot);
        assert_eq!(FestivalKind::from_season_index(3), FestivalKind::Lanternrise);

        assert_eq!(HomesteadTier::Staked.marks_cost(), 120);
        assert_eq!(HomesteadTier::Cottage.marks_cost(), 80);
        assert_eq!(HomesteadTier::Farmstead.marks_cost(), 300);
        assert_eq!(HomesteadTier::Manor.marks_cost(), 800);
    }

    #[test]
    fn dialogue_c2s_and_s2c_round_trip() {
        let c2s_cases = [
            DialogueC2S::Open {
                entity_id: 404,
                village_id: 1001,
            },
            DialogueC2S::PickChoice {
                session_id: 77,
                serial: 2,
                choice_id: "ask_market".into(),
            },
            DialogueC2S::CastPartyVote {
                session_id: 77,
                serial: 2,
                choice_id: "open_trade".into(),
            },
            DialogueC2S::ObserveSession {
                session_id: 77,
                join: true,
            },
            DialogueC2S::Close { session_id: 77 },
        ];
        for msg in c2s_cases {
            assert_eq!(DialogueC2S::decode(&msg.encode()), Ok(msg));
        }

        let s2c_cases = [
            DialogueS2C::Opened {
                session_id: 77,
                entity_id: 404,
                village_id: 1001,
                speaker_name: "Mara Thatch".into(),
                speaker_role: TownRole::Baker,
                speaker_epithet: "Baker of Ashbrook".into(),
                timbre: VoiceTimbre::Woman,
                familiarity: DialogueFamiliarity::Knows,
                leader_uuid: "player-a".into(),
                observer_mode: false,
                party_vote_active: true,
            },
            DialogueS2C::Say {
                session_id: 77,
                serial: 1,
                lines: vec![DialogueLine {
                    voice_key: "townsfolk.voice.woman.talk.greet.morning_0".into(),
                    text: "Good morning, and well met.".into(),
                    detail: Some("Bread is 1.2x base today.".into()),
                    duration_ticks: 39,
                }],
                choices: vec![
                    DialogueChoice {
                        id: "open_trade".into(),
                        label: "Show me your wares.".into(),
                        detail: Some("Trade".into()),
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
                vote_tallies: vec![DialogueVoteEntry {
                    choice_id: "open_trade".into(),
                    votes: 2,
                    voters: vec!["player-a".into(), "player-b".into()],
                }],
            },
            DialogueS2C::VoteUpdate {
                session_id: 77,
                serial: 1,
                remaining_ticks: 0,
                vote_tallies: vec![DialogueVoteEntry {
                    choice_id: "open_trade".into(),
                    votes: 2,
                    voters: vec!["player-a".into(), "player-b".into()],
                }],
                winning_choice_id: Some("open_trade".into()),
            },
            DialogueS2C::Closed {
                session_id: 77,
                reason: "farewell".into(),
            },
        ];
        for msg in s2c_cases {
            assert_eq!(DialogueS2C::decode(&msg.encode()), Ok(msg));
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn settlement_c2s_and_s2c_round_trip() {
        let c2s_cases = [
            SettlementC2S::RequestVillageSummary { village_id: 10 },
            SettlementC2S::RequestMarket { village_id: 10 },
            SettlementC2S::TradeBuy {
                village_id: 10,
                good: TradeGood::Bread,
                lots: 2,
            },
            SettlementC2S::TradeSell {
                village_id: 10,
                good: TradeGood::Iron,
                lots: 1,
            },
            SettlementC2S::RequestCoachStops { village_id: 10 },
            SettlementC2S::RideCoach {
                from_village_id: 10,
                road_id: 3,
                dest_x: 420,
                dest_z: -180,
            },
            SettlementC2S::FollowPartyCoach,
            SettlementC2S::ClaimHomestead {
                village_id: Some(10),
                x: 64,
                y: 82,
                z: -32,
                facing: 2,
            },
            SettlementC2S::UpgradeHomestead {
                homestead_id: 5,
                target_tier: HomesteadTier::Cottage,
            },
            SettlementC2S::SupplyHomestead {
                homestead_id: 5,
                supply_units: 64,
            },
        ];
        for msg in c2s_cases {
            assert_eq!(SettlementC2S::decode(&msg.encode()), Ok(msg));
        }

        let fest = ActiveFestivalSummary {
            kind: FestivalKind::Ribbonwake,
            market_day: false,
            days_remaining: 1,
            contract_bonus_pct: FESTIVAL_PAY_BONUS_PCT,
            music_cue: FestivalKind::Ribbonwake.music_cue().into(),
        };
        let siege = ActiveSiegeSummary {
            siege_id: 9,
            phase: SiegePhase::Active,
            wave: 2,
            total_waves: 3,
            hostiles_remaining: 7,
            villagers_lost: 1,
            villagers_lost_limit: SIEGE_VILLAGERS_LOST_LIMIT,
            threat_level: 1.4,
            ticks_until_dawn: 4_800,
        };
        let stop = CoachStopSummary {
            road_id: 3,
            dest_village_id: 11,
            dest_name: "Elmstead".into(),
            dest_x: 420,
            dest_y: 84,
            dest_z: -180,
            fare_marks: 8,
            distance_blocks: 480,
            discovered: true,
        };
        let homestead = HomesteadSummary {
            homestead_id: 5,
            owner_uuid: "player-a".into(),
            village_id: Some(10),
            x: 64,
            y: 82,
            z: -32,
            tier: HomesteadTier::Staked,
            target_tier: HomesteadTier::Cottage,
            build_progress_pct: 45,
            upkeep_marks_per_day: 2,
            supply_units: 64,
        };

        let s2c_cases = [
            SettlementS2C::VillageOverview {
                summary: VillageSummary {
                    village_id: 10,
                    name: "Ashbrook".into(),
                    x: 16,
                    y: 82,
                    z: 24,
                    radius: 32,
                    size: VillageSize::Village,
                    live_state: VillageLiveState::Live,
                    prosperity: 74.5,
                    population: 22,
                    morale: 81.0,
                    standing: 35,
                    active_festival: Some(fest.clone()),
                    active_siege: Some(siege),
                    industry: MillIndustrySummary {
                        mill_state: MillWorkState::Working,
                        mill_count: 1,
                        foundry_count: 1,
                        flour_per_hour: 18.0,
                        iron_tools_per_hour: 4.5,
                        power_output: 12.0,
                    },
                    active_caravans: 2,
                },
                townsfolk: vec![VillageTownspersonSummary {
                    npc_id: 101,
                    entity_id: 5001,
                    name: "Alric Ashford".into(),
                    role: TownRole::Smith,
                    timbre: VoiceTimbre::Man,
                    look_variant: 1,
                    home_id: 0,
                    greeting_voice_key: "townsfolk.voice.man.talk.greet.morning_0".into(),
                }],
                coach_stops: vec![stop.clone()],
            },
            SettlementS2C::MarketSnapshot {
                village_id: 10,
                village_name: "Ashbrook".into(),
                player_marks: 340,
                standing: 35,
                quotes: vec![MarketGoodQuote {
                    good: TradeGood::Bread,
                    stock: 48,
                    keep_target: 40,
                    unit_price_marks: 0.16,
                    buy_lot_count: 8,
                    buy_lot_marks: 2,
                    sell_lot_count: 8,
                    sell_lot_marks: 1,
                    trend: -1,
                    price_ratio: 0.94,
                }],
            },
            SettlementS2C::TradeResult {
                village_id: 10,
                good: TradeGood::Bread,
                bought: true,
                quantity: 8,
                marks_delta: -2,
                new_player_marks: 338,
                new_stock: 40,
                accepted: true,
                message: "Bought 8 Bread for 2 Marks".into(),
                sfx_cue: Some("homestead.purse".into()),
            },
            SettlementS2C::CoachStops {
                from_village_id: 10,
                stops: vec![stop],
            },
            SettlementS2C::CoachTravelResult {
                accepted: true,
                dest_village_id: 11,
                dest_name: "Elmstead".into(),
                dest_pos: [420, 84, -180],
                fare_paid: 8,
                new_player_marks: 330,
                party_follow_offered: true,
                message: "Arrived at Elmstead".into(),
                sfx_cue: Some("caravan.bells".into()),
            },
            SettlementS2C::CoachPartyOffer {
                leader_name: "Alice".into(),
                dest_name: "Elmstead".into(),
                fare_marks: 8,
                expires_ticks: COACH_FOLLOW_TICKS,
            },
            SettlementS2C::FestivalUpdate {
                village_id: 10,
                village_name: "Ashbrook".into(),
                festival: Some(fest),
                banner_message: "The Ribbonwake has begun in Ashbrook!".into(),
                sfx_cue: Some("festival.ribbonwake.0".into()),
            },
            SettlementS2C::SiegeUpdate {
                village_id: 10,
                village_name: "Ashbrook".into(),
                siege,
                banner_message: "Wave 2 of 3 approaches Ashbrook!".into(),
                sfx_cue: Some("works.horn".into()),
            },
            SettlementS2C::HomesteadUpdate {
                homestead,
                accepted: true,
                message: "Cottage commissioned".into(),
                sfx_cue: Some("homestead.hammer".into()),
            },
            SettlementS2C::CaravanEvent {
                caravan_id: 42,
                origin_village_id: 10,
                dest_village_id: 11,
                road_id: 3,
                phase: CaravanPhase::Rolling,
                progress: 0.5,
                primary_good: TradeGood::Wheat,
                cargo_units: 64,
                sfx_cue: Some("caravan.roll".into()),
            },
        ];
        for msg in s2c_cases {
            assert_eq!(SettlementS2C::decode(&msg.encode()), Ok(msg));
        }
    }

    #[test]
    fn rejects_invalid_tags_and_oversized_counts() {
        let mut bad_tag = Writer::with_header(2);
        bad_tag.u8(99);
        assert_eq!(
            DialogueC2S::decode(&bad_tag.into_vec()),
            Err(WireError::InvalidTag(99))
        );

        let mut bad_stops = Writer::with_header(16);
        bad_stops.u8(4);
        bad_stops.i64(1);
        bad_stops.u16((MAX_COACH_STOPS + 1) as u16);
        assert_eq!(
            SettlementS2C::decode(&bad_stops.into_vec()),
            Err(WireError::LimitExceeded("coach_stops"))
        );
    }
}
