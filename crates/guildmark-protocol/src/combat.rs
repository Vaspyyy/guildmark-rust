//! Canonical Slice D1 action-combat, weapon class, move table, Wardfire, Warden's Flask,
//! and Death Purse wire protocol (`guildmark:combat`).
//!
//! Ported directly from the frozen Guildmark Kotlin oracle (`Move.kt`, `Weapons.kt`,
//! `CombatState.kt`, `Stance.kt`, `Wardfires.kt`, `WardensFlask.kt`, `Purses.kt`).

use crate::{Reader, WireError, Writer};

/// Maximum melee targets accepted in a single client `Strike` packet.
pub const MAX_STRIKE_TARGETS: usize = 32;

/// Maximum kindled Wardfire summaries sent in a `WardfireEvent` packet.
pub const MAX_WARDFIRE_LIST: usize = 256;

// ── Vitals status bitflags (CombatS2C::Vitals::flags) ────────────────────────────────────────────

pub const VITALS_IN_COMBAT: u8 = 1 << 0;
pub const VITALS_GUARD_COUNTER: u8 = 1 << 1;
pub const VITALS_STAGGERED: u8 = 1 << 2;
pub const VITALS_PARRY_FLASH: u8 = 1 << 3;
pub const VITALS_EXHAUSTED: u8 = 1 << 4;
pub const VITALS_GUARDING: u8 = 1 << 5;

// ── StartMove request flags (CombatC2S::StartMove::flags) ────────────────────────────────────────

pub const MOVE_FLAG_AIRBORNE: u8 = 1 << 0;
pub const MOVE_FLAG_SPRINTING: u8 = 1 << 1;
pub const MOVE_FLAG_HEAVY_HOLD: u8 = 1 << 2;
pub const MOVE_FLAG_MOVING: u8 = 1 << 3;

// ── Exact Guildmark Dodge Velocity Curves (blocks/tick, from Move.kt::dodgeSpeeds) ───────────────

pub const DODGE_SPEEDS_ROLL: [f32; 9] = [0.55, 0.62, 0.62, 0.58, 0.52, 0.46, 0.38, 0.30, 0.20];
pub const DODGE_SPEEDS_HEAVY: [f32; 9] = [0.40, 0.46, 0.46, 0.42, 0.36, 0.30, 0.24, 0.18, 0.12];
pub const DODGE_SPEEDS_BACKSTEP: [f32; 5] = [-0.55, -0.58, -0.45, -0.32, -0.18];

/// One active hit detection window inside a [`MoveSpec`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitWindow {
    /// First move tick (inclusive) when hits register.
    pub from: u8,
    /// Last move tick (inclusive) when hits register.
    pub until: u8,
    /// Damage multiplier for this window (multiplied by `MoveSpec::damage`).
    pub scale: f32,
}

impl HitWindow {
    #[must_use]
    pub const fn new(from: u8, until: u8, scale: f32) -> Self {
        Self { from, until, scale }
    }
}

/// Guildmark's 7 melee weapon archetypes (`Weapons.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum WeaponClass {
    StraightSword = 1,
    Greatsword = 2,
    Dagger = 3,
    CurvedSword = 4,
    Axe = 5,
    Hammer = 6,
    Spear = 7,
}

/// Static combat profile for a [`WeaponClass`] (`Weapons.kt`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeaponProfile {
    pub class: WeaponClass,
    pub display_name: &'static str,
    pub pace: f32,
    pub lights: &'static [MoveId],
    pub heavy: MoveId,
    pub running: MoveId,
    pub jump: MoveId,
    pub counter: MoveId,
    pub skill: MoveId,
    pub pitch: f32,
    pub heft: f32,
    pub critical_mult: f32,
    pub two_handed: bool,
}

impl WeaponClass {
    pub const ALL: [Self; 7] = [
        Self::StraightSword,
        Self::Greatsword,
        Self::Dagger,
        Self::CurvedSword,
        Self::Axe,
        Self::Hammer,
        Self::Spear,
    ];

    #[must_use]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::StraightSword),
            2 => Some(Self::Greatsword),
            3 => Some(Self::Dagger),
            4 => Some(Self::CurvedSword),
            5 => Some(Self::Axe),
            6 => Some(Self::Hammer),
            7 => Some(Self::Spear),
            _ => None,
        }
    }

    /// Maps a Minecraft or Guildmark item key (`"minecraft:iron_sword"`, `"guildmark:warden_greatsword"`, etc.)
    /// into its authoritative Guildmark [`WeaponClass`].
    #[must_use]
    pub fn from_item_key(key: &str) -> Option<Self> {
        let path = key.rsplit(':').next().unwrap_or(key);
        if path.contains("greatsword")
            || path.contains("claymore")
            || path.contains("zweihander")
            || path.contains("bastard_sword")
        {
            return Some(Self::Greatsword);
        }
        if path.contains("dagger") || path.contains("dirk") || path.contains("stiletto") || path.contains("knife") {
            return Some(Self::Dagger);
        }
        if path.contains("sabre")
            || path.contains("saber")
            || path.contains("scimitar")
            || path.contains("falchion")
            || path.contains("curved")
            || path.contains("cutlass")
        {
            return Some(Self::CurvedSword);
        }
        if path.contains("hammer")
            || path.contains("maul")
            || path.contains("mace")
            || path.contains("flail")
            || path.contains("club")
        {
            return Some(Self::Hammer);
        }
        if path.contains("spear")
            || path.contains("halberd")
            || path.contains("lance")
            || path.contains("pike")
            || path.contains("glaive")
            || path.contains("trident")
        {
            return Some(Self::Spear);
        }
        if path.contains("axe") && !path.contains("pickaxe") {
            return Some(Self::Axe);
        }
        if path.contains("sword") || path.contains("blade") || path.contains("rapier") {
            return Some(Self::StraightSword);
        }
        None
    }

    #[must_use]
    pub const fn profile(self) -> &'static WeaponProfile {
        match self {
            Self::StraightSword => &PROFILE_STRAIGHT_SWORD,
            Self::Greatsword => &PROFILE_GREATSWORD,
            Self::Dagger => &PROFILE_DAGGER,
            Self::CurvedSword => &PROFILE_CURVED_SWORD,
            Self::Axe => &PROFILE_AXE,
            Self::Hammer => &PROFILE_HAMMER,
            Self::Spear => &PROFILE_SPEAR,
        }
    }

    /// Selects the next light combo move given the currently active move (if any).
    #[must_use]
    pub fn next_light(self, current: Option<MoveId>) -> MoveId {
        let lights = self.profile().lights;
        if let Some(cur) = current
            && let Some(idx) = lights.iter().position(|&m| m == cur)
        {
            return lights[(idx + 1) % lights.len()];
        }
        lights[0]
    }
}

static SWORD_LIGHTS: [MoveId; 3] = [MoveId::SwordL1, MoveId::SwordL2, MoveId::SwordL3];
static GREAT_LIGHTS: [MoveId; 2] = [MoveId::GreatL1, MoveId::GreatL2];
static DAGGER_LIGHTS: [MoveId; 4] = [
    MoveId::DaggerL1,
    MoveId::DaggerL2,
    MoveId::DaggerL3,
    MoveId::DaggerL4,
];
static SABRE_LIGHTS: [MoveId; 3] = [MoveId::SabreL1, MoveId::SabreL2, MoveId::SabreL3];
static AXE_LIGHTS: [MoveId; 3] = [MoveId::AxeL1, MoveId::AxeL2, MoveId::AxeL3];
static HAMMER_LIGHTS: [MoveId; 2] = [MoveId::HammerL1, MoveId::HammerL2];
static SPEAR_LIGHTS: [MoveId; 3] = [MoveId::SpearL1, MoveId::SpearL2, MoveId::SpearL3];

static PROFILE_STRAIGHT_SWORD: WeaponProfile = WeaponProfile {
    class: WeaponClass::StraightSword,
    display_name: "Straight Sword",
    pace: 1.0,
    lights: &SWORD_LIGHTS,
    heavy: MoveId::SwordH,
    running: MoveId::SwordRun,
    jump: MoveId::SwordJump,
    counter: MoveId::SwordCounter,
    skill: MoveId::SwordSkill,
    pitch: 1.0,
    heft: 1.0,
    critical_mult: 1.0,
    two_handed: false,
};

static PROFILE_GREATSWORD: WeaponProfile = WeaponProfile {
    class: WeaponClass::Greatsword,
    display_name: "Greatsword",
    pace: 1.35,
    lights: &GREAT_LIGHTS,
    heavy: MoveId::GreatH,
    running: MoveId::GreatRun,
    jump: MoveId::GreatJump,
    counter: MoveId::GreatCounter,
    skill: MoveId::GreatSkill,
    pitch: 0.78,
    heft: 1.5,
    critical_mult: 1.0,
    two_handed: true,
};

static PROFILE_DAGGER: WeaponProfile = WeaponProfile {
    class: WeaponClass::Dagger,
    display_name: "Dagger",
    pace: 0.72,
    lights: &DAGGER_LIGHTS,
    heavy: MoveId::DaggerH,
    running: MoveId::DaggerRun,
    jump: MoveId::DaggerJump,
    counter: MoveId::DaggerCounter,
    skill: MoveId::DaggerSkill,
    pitch: 1.28,
    heft: 0.6,
    critical_mult: 1.3,
    two_handed: false,
};

static PROFILE_CURVED_SWORD: WeaponProfile = WeaponProfile {
    class: WeaponClass::CurvedSword,
    display_name: "Curved Sword",
    pace: 0.90,
    lights: &SABRE_LIGHTS,
    heavy: MoveId::SabreH,
    running: MoveId::SabreRun,
    jump: MoveId::SabreJump,
    counter: MoveId::SabreCounter,
    skill: MoveId::SabreSkill,
    pitch: 1.12,
    heft: 0.85,
    critical_mult: 1.0,
    two_handed: false,
};

static PROFILE_AXE: WeaponProfile = WeaponProfile {
    class: WeaponClass::Axe,
    display_name: "Axe",
    pace: 1.15,
    lights: &AXE_LIGHTS,
    heavy: MoveId::AxeH,
    running: MoveId::AxeRun,
    jump: MoveId::AxeJump,
    counter: MoveId::AxeCounter,
    skill: MoveId::AxeSkill,
    pitch: 0.88,
    heft: 1.3,
    critical_mult: 1.0,
    two_handed: false,
};

static PROFILE_HAMMER: WeaponProfile = WeaponProfile {
    class: WeaponClass::Hammer,
    display_name: "Hammer",
    pace: 1.32,
    lights: &HAMMER_LIGHTS,
    heavy: MoveId::HammerH,
    running: MoveId::HammerRun,
    jump: MoveId::HammerJump,
    counter: MoveId::HammerCounter,
    skill: MoveId::HammerSkill,
    pitch: 0.74,
    heft: 1.6,
    critical_mult: 1.0,
    two_handed: true,
};

static PROFILE_SPEAR: WeaponProfile = WeaponProfile {
    class: WeaponClass::Spear,
    display_name: "Spear",
    pace: 1.05,
    lights: &SPEAR_LIGHTS,
    heavy: MoveId::SpearH,
    running: MoveId::SpearRun,
    jump: MoveId::SpearJump,
    counter: MoveId::SpearCounter,
    skill: MoveId::SpearSkill,
    pitch: 1.08,
    heft: 0.95,
    critical_mult: 1.0,
    two_handed: false,
};

/// Every canonical combat move ID across Guildmark's 7 weapon classes plus utility/defense moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum MoveId {
    // Shared defense & utility (1..=9)
    Roll = 1,
    RollHeavy = 2,
    Backstep = 3,
    Drink = 4,
    Riposte = 5,
    Backstab = 6,
    Parry = 7,
    Stagger = 8,
    GuardBreak = 9,

    // Straight Sword (10..=17)
    SwordL1 = 10,
    SwordL2 = 11,
    SwordL3 = 12,
    SwordH = 13,
    SwordRun = 14,
    SwordJump = 15,
    SwordCounter = 16,
    SwordSkill = 17,

    // Greatsword (20..=26)
    GreatL1 = 20,
    GreatL2 = 21,
    GreatH = 22,
    GreatRun = 23,
    GreatJump = 24,
    GreatCounter = 25,
    GreatSkill = 26,

    // Dagger (30..=38)
    DaggerL1 = 30,
    DaggerL2 = 31,
    DaggerL3 = 32,
    DaggerL4 = 33,
    DaggerH = 34,
    DaggerRun = 35,
    DaggerJump = 36,
    DaggerCounter = 37,
    DaggerSkill = 38,

    // Curved Sword / Sabre (40..=47)
    SabreL1 = 40,
    SabreL2 = 41,
    SabreL3 = 42,
    SabreH = 43,
    SabreRun = 44,
    SabreJump = 45,
    SabreCounter = 46,
    SabreSkill = 47,

    // Axe (50..=57)
    AxeL1 = 50,
    AxeL2 = 51,
    AxeL3 = 52,
    AxeH = 53,
    AxeRun = 54,
    AxeJump = 55,
    AxeCounter = 56,
    AxeSkill = 57,

    // Hammer (60..=66)
    HammerL1 = 60,
    HammerL2 = 61,
    HammerH = 62,
    HammerRun = 63,
    HammerJump = 64,
    HammerCounter = 65,
    HammerSkill = 66,

    // Spear (70..=77)
    SpearL1 = 70,
    SpearL2 = 71,
    SpearL3 = 72,
    SpearH = 73,
    SpearRun = 74,
    SpearJump = 75,
    SpearCounter = 76,
    SpearSkill = 77,
}

/// Complete timing, resource, hitbox, cancel, i-frame, and hyper-armor spec for a [`MoveId`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MoveSpec {
    pub id: MoveId,
    pub key: &'static str,
    pub weapon_class: Option<WeaponClass>,
    pub length: u8,
    pub hits: &'static [HitWindow],
    pub stamina: f32,
    pub focus: f32,
    pub damage: f32,
    pub stance: f32,
    pub knockback: f32,
    pub reach: f32,
    pub arc_deg: f32,
    pub chain_from: u8,
    pub dodge_from: u8,
    pub invulnerable: Option<(u8, u8)>,
    pub charge_max: u8,
    pub charge_damage: f32,
    pub charge_stance: f32,
    pub poise_mult: f32,
    pub aoe_radius: f32,
    pub is_heavy: bool,
    pub is_skill: bool,
    pub is_critical: bool,
    pub is_dodge: bool,
    pub fp_clip: &'static str,
    pub sfx_swing: &'static str,
}

impl MoveSpec {
    #[must_use]
    pub const fn is_invulnerable_at(&self, tick: u8) -> bool {
        match self.invulnerable {
            Some((from, until)) => tick >= from && tick <= until,
            None => false,
        }
    }

    #[must_use]
    pub fn last_hit_tick(&self) -> u8 {
        self.hits.iter().map(|w| w.until).max().unwrap_or(0)
    }

    #[must_use]
    pub fn hyper_armor_at(&self, tick: u8) -> f32 {
        let last = self.last_hit_tick();
        if self.poise_mult > 1.0 && last > 0 && tick >= 2 && tick <= last.saturating_add(1) {
            self.poise_mult
        } else {
            1.0
        }
    }

    #[must_use]
    pub const fn dodge_speeds(&self) -> &'static [f32] {
        match self.id {
            MoveId::Roll => &DODGE_SPEEDS_ROLL,
            MoveId::RollHeavy => &DODGE_SPEEDS_HEAVY,
            MoveId::Backstep => &DODGE_SPEEDS_BACKSTEP,
            _ => &[],
        }
    }
}

static EMPTY_HITS: [HitWindow; 0] = [];
static H_RIPOSTE: [HitWindow; 2] = [HitWindow::new(10, 14, 1.2), HitWindow::new(20, 25, 1.8)];
static H_BACKSTAB: [HitWindow; 1] = [HitWindow::new(10, 16, 2.5)];

static H_SWORD_L1: [HitWindow; 1] = [HitWindow::new(4, 8, 1.0)];
static H_SWORD_L2: [HitWindow; 1] = [HitWindow::new(4, 8, 1.05)];
static H_SWORD_L3: [HitWindow; 1] = [HitWindow::new(5, 10, 1.22)];
static H_SWORD_H: [HitWindow; 1] = [HitWindow::new(8, 13, 1.55)];
static H_SWORD_RUN: [HitWindow; 1] = [HitWindow::new(4, 9, 1.15)];
static H_SWORD_JUMP: [HitWindow; 1] = [HitWindow::new(5, 11, 1.35)];
static H_SWORD_CTR: [HitWindow; 1] = [HitWindow::new(5, 10, 1.50)];
static H_SWORD_SKILL: [HitWindow; 2] = [HitWindow::new(5, 8, 0.9), HitWindow::new(11, 15, 1.4)];

static H_GREAT_L1: [HitWindow; 1] = [HitWindow::new(7, 12, 1.25)];
static H_GREAT_L2: [HitWindow; 1] = [HitWindow::new(7, 13, 1.40)];
static H_GREAT_H: [HitWindow; 1] = [HitWindow::new(11, 17, 1.90)];
static H_GREAT_RUN: [HitWindow; 1] = [HitWindow::new(6, 11, 1.35)];
static H_GREAT_JUMP: [HitWindow; 1] = [HitWindow::new(7, 14, 1.65)];
static H_GREAT_CTR: [HitWindow; 1] = [HitWindow::new(7, 13, 1.75)];
static H_GREAT_SKILL: [HitWindow; 1] = [HitWindow::new(10, 16, 2.25)];

static H_DAGGER_L1: [HitWindow; 1] = [HitWindow::new(2, 5, 0.72)];
static H_DAGGER_L2: [HitWindow; 1] = [HitWindow::new(2, 5, 0.76)];
static H_DAGGER_L3: [HitWindow; 1] = [HitWindow::new(3, 6, 0.84)];
static H_DAGGER_L4: [HitWindow; 2] = [HitWindow::new(3, 5, 0.65), HitWindow::new(6, 9, 0.95)];
static H_DAGGER_H: [HitWindow; 1] = [HitWindow::new(5, 9, 1.20)];
static H_DAGGER_RUN: [HitWindow; 1] = [HitWindow::new(3, 6, 0.90)];
static H_DAGGER_JUMP: [HitWindow; 1] = [HitWindow::new(4, 8, 1.05)];
static H_DAGGER_CTR: [HitWindow; 1] = [HitWindow::new(3, 7, 1.25)];
static H_DAGGER_SKILL: [HitWindow; 3] = [
    HitWindow::new(3, 5, 0.60),
    HitWindow::new(7, 9, 0.75),
    HitWindow::new(11, 14, 1.15),
];

static H_SABRE_L1: [HitWindow; 1] = [HitWindow::new(3, 7, 0.92)];
static H_SABRE_L2: [HitWindow; 1] = [HitWindow::new(3, 7, 0.98)];
static H_SABRE_L3: [HitWindow; 1] = [HitWindow::new(4, 9, 1.18)];
static H_SABRE_H: [HitWindow; 1] = [HitWindow::new(7, 12, 1.45)];
static H_SABRE_RUN: [HitWindow; 1] = [HitWindow::new(4, 8, 1.10)];
static H_SABRE_JUMP: [HitWindow; 1] = [HitWindow::new(4, 10, 1.25)];
static H_SABRE_CTR: [HitWindow; 1] = [HitWindow::new(4, 9, 1.40)];
static H_SABRE_SKILL: [HitWindow; 2] = [HitWindow::new(4, 7, 0.85), HitWindow::new(9, 13, 1.35)];

static H_AXE_L1: [HitWindow; 1] = [HitWindow::new(5, 10, 1.12)];
static H_AXE_L2: [HitWindow; 1] = [HitWindow::new(5, 10, 1.20)];
static H_AXE_L3: [HitWindow; 1] = [HitWindow::new(6, 12, 1.38)];
static H_AXE_H: [HitWindow; 1] = [HitWindow::new(9, 15, 1.75)];
static H_AXE_RUN: [HitWindow; 1] = [HitWindow::new(5, 10, 1.25)];
static H_AXE_JUMP: [HitWindow; 1] = [HitWindow::new(6, 12, 1.50)];
static H_AXE_CTR: [HitWindow; 1] = [HitWindow::new(6, 11, 1.65)];
static H_AXE_SKILL: [HitWindow; 1] = [HitWindow::new(8, 14, 2.05)];

static H_HAMMER_L1: [HitWindow; 1] = [HitWindow::new(7, 12, 1.20)];
static H_HAMMER_L2: [HitWindow; 1] = [HitWindow::new(7, 13, 1.38)];
static H_HAMMER_H: [HitWindow; 1] = [HitWindow::new(11, 17, 1.85)];
static H_HAMMER_RUN: [HitWindow; 1] = [HitWindow::new(6, 11, 1.32)];
static H_HAMMER_JUMP: [HitWindow; 1] = [HitWindow::new(7, 14, 1.62)];
static H_HAMMER_CTR: [HitWindow; 1] = [HitWindow::new(7, 13, 1.78)];
static H_HAMMER_SKILL: [HitWindow; 1] = [HitWindow::new(10, 16, 2.15)];

static H_SPEAR_L1: [HitWindow; 1] = [HitWindow::new(4, 8, 0.95)];
static H_SPEAR_L2: [HitWindow; 1] = [HitWindow::new(4, 8, 1.02)];
static H_SPEAR_L3: [HitWindow; 1] = [HitWindow::new(5, 10, 1.20)];
static H_SPEAR_H: [HitWindow; 1] = [HitWindow::new(8, 13, 1.55)];
static H_SPEAR_RUN: [HitWindow; 1] = [HitWindow::new(4, 9, 1.22)];
static H_SPEAR_JUMP: [HitWindow; 1] = [HitWindow::new(5, 10, 1.30)];
static H_SPEAR_CTR: [HitWindow; 1] = [HitWindow::new(5, 10, 1.50)];
static H_SPEAR_SKILL: [HitWindow; 3] = [
    HitWindow::new(4, 6, 0.70),
    HitWindow::new(8, 10, 0.85),
    HitWindow::new(12, 16, 1.35),
];

macro_rules! def_move {
    (
        $id:expr, $key:expr, $wc:expr, $len:expr, $hits:expr,
        stam=$stam:expr, foc=$foc:expr, dmg=$dmg:expr, stn=$stn:expr, kb=$kb:expr,
        reach=$reach:expr, arc=$arc:expr, chain=$chain:expr, dodge=$dodge:expr,
        inv=$inv:expr, cmax=$cmax:expr, cdmg=$cdmg:expr, cstn=$cstn:expr,
        poise=$poise:expr, aoe=$aoe:expr, heavy=$heavy:expr, skill=$skill:expr,
        crit=$crit:expr, is_dodge=$is_dodge:expr, fp=$fp:expr, sfx=$sfx:expr
    ) => {
        MoveSpec {
            id: $id,
            key: $key,
            weapon_class: $wc,
            length: $len,
            hits: $hits,
            stamina: $stam,
            focus: $foc,
            damage: $dmg,
            stance: $stn,
            knockback: $kb,
            reach: $reach,
            arc_deg: $arc,
            chain_from: $chain,
            dodge_from: $dodge,
            invulnerable: $inv,
            charge_max: $cmax,
            charge_damage: $cdmg,
            charge_stance: $cstn,
            poise_mult: $poise,
            aoe_radius: $aoe,
            is_heavy: $heavy,
            is_skill: $skill,
            is_critical: $crit,
            is_dodge: $is_dodge,
            fp_clip: $fp,
            sfx_swing: $sfx,
        }
    };
}

static MOVE_SPECS: &[MoveSpec] = &[
    // Shared utility & defense
    def_move!(MoveId::Roll, "roll", None, 12, &EMPTY_HITS, stam=18.0, foc=0.0, dmg=0.0, stn=0.0, kb=0.0, reach=0.0, arc=0.0, chain=9, dodge=11, inv=Some((1, 8)), cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=true, fp="roll", sfx="combat.roll"),
    def_move!(MoveId::RollHeavy, "roll_heavy", None, 15, &EMPTY_HITS, stam=18.0, foc=0.0, dmg=0.0, stn=0.0, kb=0.0, reach=0.0, arc=0.0, chain=12, dodge=14, inv=Some((2, 7)), cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=true, fp="roll", sfx="combat.roll"),
    def_move!(MoveId::Backstep, "backstep", None, 9, &EMPTY_HITS, stam=12.0, foc=0.0, dmg=0.0, stn=0.0, kb=0.0, reach=0.0, arc=0.0, chain=6, dodge=8, inv=Some((1, 4)), cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=true, fp="backstep", sfx="combat.roll"),
    def_move!(MoveId::Drink, "drink", None, 30, &EMPTY_HITS, stam=0.0, foc=0.0, dmg=0.0, stn=0.0, kb=0.0, reach=0.0, arc=0.0, chain=28, dodge=20, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="drink", sfx="flask.drink"),
    def_move!(MoveId::Riposte, "riposte", None, 30, &H_RIPOSTE, stam=0.0, foc=0.0, dmg=1.0, stn=0.0, kb=0.8, reach=3.2, arc=75.0, chain=28, dodge=26, inv=Some((0, 28)), cmax=0, cdmg=0.0, cstn=0.0, poise=5.0, aoe=0.0, heavy=true, skill=false, crit=true, is_dodge=false, fp="riposte", sfx="combat.critical"),
    def_move!(MoveId::Backstab, "backstab", None, 30, &H_BACKSTAB, stam=0.0, foc=0.0, dmg=1.0, stn=0.0, kb=0.9, reach=2.8, arc=70.0, chain=28, dodge=26, inv=Some((0, 28)), cmax=0, cdmg=0.0, cstn=0.0, poise=5.0, aoe=0.0, heavy=true, skill=false, crit=true, is_dodge=false, fp="backstab", sfx="combat.critical"),
    def_move!(MoveId::Parry, "parry", None, 14, &EMPTY_HITS, stam=12.0, foc=0.0, dmg=0.0, stn=0.0, kb=0.0, reach=0.0, arc=75.0, chain=12, dodge=10, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="parry", sfx="combat.parry"),
    def_move!(MoveId::Stagger, "stagger", None, 14, &EMPTY_HITS, stam=0.0, foc=0.0, dmg=0.0, stn=0.0, kb=0.0, reach=0.0, arc=0.0, chain=14, dodge=14, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="stagger", sfx="combat.stagger"),
    def_move!(MoveId::GuardBreak, "guard_break", None, 26, &EMPTY_HITS, stam=0.0, foc=0.0, dmg=0.0, stn=0.0, kb=0.0, reach=0.0, arc=0.0, chain=26, dodge=24, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="guard_break", sfx="combat.guard_break"),

    // Straight Sword
    def_move!(MoveId::SwordL1, "sword_l1", Some(WeaponClass::StraightSword), 12, &H_SWORD_L1, stam=12.0, foc=0.0, dmg=1.0, stn=12.0, kb=0.35, reach=3.1, arc=105.0, chain=7, dodge=8, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="sword_l1", sfx="combat.swing_light"),
    def_move!(MoveId::SwordL2, "sword_l2", Some(WeaponClass::StraightSword), 12, &H_SWORD_L2, stam=12.0, foc=0.0, dmg=1.0, stn=13.0, kb=0.35, reach=3.1, arc=110.0, chain=7, dodge=8, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="sword_l2", sfx="combat.swing_light"),
    def_move!(MoveId::SwordL3, "sword_l3", Some(WeaponClass::StraightSword), 15, &H_SWORD_L3, stam=15.0, foc=0.0, dmg=1.0, stn=18.0, kb=0.55, reach=3.3, arc=115.0, chain=11, dodge=10, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.25, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="sword_l3", sfx="combat.swing_light"),
    def_move!(MoveId::SwordH, "sword_h", Some(WeaponClass::StraightSword), 20, &H_SWORD_H, stam=22.0, foc=0.0, dmg=1.0, stn=28.0, kb=0.65, reach=3.4, arc=85.0, chain=14, dodge=13, inv=None, cmax=20, cdmg=0.55, cstn=16.0, poise=1.45, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="sword_h", sfx="combat.swing_heavy"),
    def_move!(MoveId::SwordRun, "sword_run", Some(WeaponClass::StraightSword), 14, &H_SWORD_RUN, stam=16.0, foc=0.0, dmg=1.0, stn=15.0, kb=0.45, reach=3.4, arc=80.0, chain=9, dodge=9, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.1, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="sword_run", sfx="combat.swing_light"),
    def_move!(MoveId::SwordJump, "sword_jump", Some(WeaponClass::StraightSword), 16, &H_SWORD_JUMP, stam=18.0, foc=0.0, dmg=1.0, stn=24.0, kb=0.55, reach=3.2, arc=100.0, chain=12, dodge=11, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.35, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="sword_jump", sfx="combat.swing_heavy"),
    def_move!(MoveId::SwordCounter, "sword_counter", Some(WeaponClass::StraightSword), 15, &H_SWORD_CTR, stam=16.0, foc=0.0, dmg=1.0, stn=32.0, kb=0.65, reach=3.3, arc=110.0, chain=11, dodge=10, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.6, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="sword_counter", sfx="combat.guard_counter"),
    def_move!(MoveId::SwordSkill, "sword_skill", Some(WeaponClass::StraightSword), 22, &H_SWORD_SKILL, stam=20.0, foc=10.0, dmg=1.0, stn=34.0, kb=0.75, reach=3.6, arc=130.0, chain=17, dodge=15, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.8, aoe=0.0, heavy=true, skill=true, crit=false, is_dodge=false, fp="sword_skill", sfx="combat.skill"),

    // Greatsword
    def_move!(MoveId::GreatL1, "great_l1", Some(WeaponClass::Greatsword), 18, &H_GREAT_L1, stam=18.0, foc=0.0, dmg=1.0, stn=22.0, kb=0.55, reach=3.8, arc=125.0, chain=12, dodge=13, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.55, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="great_l1", sfx="combat.swing_heavy"),
    def_move!(MoveId::GreatL2, "great_l2", Some(WeaponClass::Greatsword), 20, &H_GREAT_L2, stam=20.0, foc=0.0, dmg=1.0, stn=26.0, kb=0.65, reach=3.9, arc=130.0, chain=14, dodge=14, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.65, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="great_l2", sfx="combat.swing_heavy"),
    def_move!(MoveId::GreatH, "great_h", Some(WeaponClass::Greatsword), 26, &H_GREAT_H, stam=28.0, foc=0.0, dmg=1.0, stn=40.0, kb=0.85, reach=4.0, arc=110.0, chain=20, dodge=18, inv=None, cmax=24, cdmg=0.65, cstn=22.0, poise=2.1, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="great_h", sfx="combat.swing_heavy"),
    def_move!(MoveId::GreatRun, "great_run", Some(WeaponClass::Greatsword), 18, &H_GREAT_RUN, stam=20.0, foc=0.0, dmg=1.0, stn=24.0, kb=0.60, reach=3.9, arc=120.0, chain=13, dodge=12, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.5, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="great_run", sfx="combat.swing_heavy"),
    def_move!(MoveId::GreatJump, "great_jump", Some(WeaponClass::Greatsword), 21, &H_GREAT_JUMP, stam=24.0, foc=0.0, dmg=1.0, stn=36.0, kb=0.75, reach=3.8, arc=120.0, chain=16, dodge=15, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.8, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="great_jump", sfx="combat.swing_heavy"),
    def_move!(MoveId::GreatCounter, "great_counter", Some(WeaponClass::Greatsword), 20, &H_GREAT_CTR, stam=22.0, foc=0.0, dmg=1.0, stn=42.0, kb=0.85, reach=3.9, arc=125.0, chain=15, dodge=14, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=2.0, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="great_counter", sfx="combat.guard_counter"),
    def_move!(MoveId::GreatSkill, "great_skill", Some(WeaponClass::Greatsword), 26, &H_GREAT_SKILL, stam=26.0, foc=14.0, dmg=1.0, stn=48.0, kb=1.0, reach=4.2, arc=140.0, chain=21, dodge=19, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=2.4, aoe=1.5, heavy=true, skill=true, crit=false, is_dodge=false, fp="great_skill", sfx="combat.skill"),

    // Dagger
    def_move!(MoveId::DaggerL1, "dagger_l1", Some(WeaponClass::Dagger), 8, &H_DAGGER_L1, stam=7.0, foc=0.0, dmg=1.0, stn=7.0, kb=0.18, reach=2.5, arc=85.0, chain=4, dodge=5, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="dagger_l1", sfx="combat.swing_light"),
    def_move!(MoveId::DaggerL2, "dagger_l2", Some(WeaponClass::Dagger), 8, &H_DAGGER_L2, stam=7.0, foc=0.0, dmg=1.0, stn=7.0, kb=0.18, reach=2.5, arc=85.0, chain=4, dodge=5, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="dagger_l2", sfx="combat.swing_light"),
    def_move!(MoveId::DaggerL3, "dagger_l3", Some(WeaponClass::Dagger), 9, &H_DAGGER_L3, stam=8.0, foc=0.0, dmg=1.0, stn=9.0, kb=0.22, reach=2.6, arc=90.0, chain=5, dodge=6, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="dagger_l3", sfx="combat.swing_light"),
    def_move!(MoveId::DaggerL4, "dagger_l4", Some(WeaponClass::Dagger), 12, &H_DAGGER_L4, stam=10.0, foc=0.0, dmg=1.0, stn=12.0, kb=0.30, reach=2.7, arc=95.0, chain=8, dodge=7, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="dagger_l4", sfx="combat.swing_light"),
    def_move!(MoveId::DaggerH, "dagger_h", Some(WeaponClass::Dagger), 14, &H_DAGGER_H, stam=14.0, foc=0.0, dmg=1.0, stn=16.0, kb=0.35, reach=2.8, arc=70.0, chain=9, dodge=8, inv=None, cmax=14, cdmg=0.45, cstn=10.0, poise=1.15, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="dagger_h", sfx="combat.swing_light"),
    def_move!(MoveId::DaggerRun, "dagger_run", Some(WeaponClass::Dagger), 10, &H_DAGGER_RUN, stam=10.0, foc=0.0, dmg=1.0, stn=9.0, kb=0.25, reach=2.8, arc=75.0, chain=6, dodge=6, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="dagger_run", sfx="combat.swing_light"),
    def_move!(MoveId::DaggerJump, "dagger_jump", Some(WeaponClass::Dagger), 12, &H_DAGGER_JUMP, stam=12.0, foc=0.0, dmg=1.0, stn=14.0, kb=0.30, reach=2.7, arc=85.0, chain=8, dodge=7, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="dagger_jump", sfx="combat.swing_light"),
    def_move!(MoveId::DaggerCounter, "dagger_counter", Some(WeaponClass::Dagger), 11, &H_DAGGER_CTR, stam=10.0, foc=0.0, dmg=1.0, stn=20.0, kb=0.40, reach=2.8, arc=85.0, chain=7, dodge=7, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.25, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="dagger_counter", sfx="combat.guard_counter"),
    def_move!(MoveId::DaggerSkill, "dagger_skill", Some(WeaponClass::Dagger), 18, &H_DAGGER_SKILL, stam=14.0, foc=8.0, dmg=1.0, stn=20.0, kb=0.45, reach=3.0, arc=100.0, chain=14, dodge=12, inv=Some((1, 4)), cmax=0, cdmg=0.0, cstn=0.0, poise=1.25, aoe=0.0, heavy=false, skill=true, crit=false, is_dodge=false, fp="dagger_skill", sfx="combat.skill"),

    // Curved Sword / Sabre
    def_move!(MoveId::SabreL1, "sabre_l1", Some(WeaponClass::CurvedSword), 11, &H_SABRE_L1, stam=11.0, foc=0.0, dmg=1.0, stn=10.0, kb=0.30, reach=3.2, arc=130.0, chain=6, dodge=7, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="sabre_l1", sfx="combat.swing_light"),
    def_move!(MoveId::SabreL2, "sabre_l2", Some(WeaponClass::CurvedSword), 11, &H_SABRE_L2, stam=11.0, foc=0.0, dmg=1.0, stn=11.0, kb=0.32, reach=3.2, arc=135.0, chain=6, dodge=7, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="sabre_l2", sfx="combat.swing_light"),
    def_move!(MoveId::SabreL3, "sabre_l3", Some(WeaponClass::CurvedSword), 14, &H_SABRE_L3, stam=14.0, foc=0.0, dmg=1.0, stn=15.0, kb=0.45, reach=3.3, arc=145.0, chain=10, dodge=9, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.15, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="sabre_l3", sfx="combat.swing_light"),
    def_move!(MoveId::SabreH, "sabre_h", Some(WeaponClass::CurvedSword), 18, &H_SABRE_H, stam=20.0, foc=0.0, dmg=1.0, stn=24.0, kb=0.55, reach=3.4, arc=135.0, chain=13, dodge=12, inv=None, cmax=18, cdmg=0.50, cstn=14.0, poise=1.35, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="sabre_h", sfx="combat.swing_heavy"),
    def_move!(MoveId::SabreRun, "sabre_run", Some(WeaponClass::CurvedSword), 13, &H_SABRE_RUN, stam=14.0, foc=0.0, dmg=1.0, stn=13.0, kb=0.40, reach=3.4, arc=140.0, chain=8, dodge=8, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="sabre_run", sfx="combat.swing_light"),
    def_move!(MoveId::SabreJump, "sabre_jump", Some(WeaponClass::CurvedSword), 15, &H_SABRE_JUMP, stam=16.0, foc=0.0, dmg=1.0, stn=20.0, kb=0.48, reach=3.3, arc=135.0, chain=11, dodge=10, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.2, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="sabre_jump", sfx="combat.swing_light"),
    def_move!(MoveId::SabreCounter, "sabre_counter", Some(WeaponClass::CurvedSword), 14, &H_SABRE_CTR, stam=14.0, foc=0.0, dmg=1.0, stn=28.0, kb=0.55, reach=3.3, arc=140.0, chain=10, dodge=9, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.45, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="sabre_counter", sfx="combat.guard_counter"),
    def_move!(MoveId::SabreSkill, "sabre_skill", Some(WeaponClass::CurvedSword), 20, &H_SABRE_SKILL, stam=18.0, foc=10.0, dmg=1.0, stn=28.0, kb=0.60, reach=3.5, arc=165.0, chain=15, dodge=14, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.55, aoe=0.0, heavy=true, skill=true, crit=false, is_dodge=false, fp="sabre_skill", sfx="combat.skill"),

    // Axe
    def_move!(MoveId::AxeL1, "axe_l1", Some(WeaponClass::Axe), 14, &H_AXE_L1, stam=15.0, foc=0.0, dmg=1.0, stn=18.0, kb=0.48, reach=3.1, arc=100.0, chain=9, dodge=10, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.25, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="axe_l1", sfx="combat.swing_heavy"),
    def_move!(MoveId::AxeL2, "axe_l2", Some(WeaponClass::Axe), 15, &H_AXE_L2, stam=16.0, foc=0.0, dmg=1.0, stn=20.0, kb=0.52, reach=3.1, arc=105.0, chain=10, dodge=10, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.35, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="axe_l2", sfx="combat.swing_heavy"),
    def_move!(MoveId::AxeL3, "axe_l3", Some(WeaponClass::Axe), 18, &H_AXE_L3, stam=19.0, foc=0.0, dmg=1.0, stn=26.0, kb=0.68, reach=3.3, arc=110.0, chain=13, dodge=12, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.5, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="axe_l3", sfx="combat.swing_heavy"),
    def_move!(MoveId::AxeH, "axe_h", Some(WeaponClass::Axe), 23, &H_AXE_H, stam=25.0, foc=0.0, dmg=1.0, stn=36.0, kb=0.80, reach=3.4, arc=100.0, chain=17, dodge=16, inv=None, cmax=22, cdmg=0.60, cstn=20.0, poise=1.85, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="axe_h", sfx="combat.swing_heavy"),
    def_move!(MoveId::AxeRun, "axe_run", Some(WeaponClass::Axe), 16, &H_AXE_RUN, stam=18.0, foc=0.0, dmg=1.0, stn=20.0, kb=0.55, reach=3.3, arc=95.0, chain=11, dodge=11, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.35, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="axe_run", sfx="combat.swing_heavy"),
    def_move!(MoveId::AxeJump, "axe_jump", Some(WeaponClass::Axe), 19, &H_AXE_JUMP, stam=21.0, foc=0.0, dmg=1.0, stn=32.0, kb=0.70, reach=3.2, arc=105.0, chain=14, dodge=13, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.65, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="axe_jump", sfx="combat.swing_heavy"),
    def_move!(MoveId::AxeCounter, "axe_counter", Some(WeaponClass::Axe), 17, &H_AXE_CTR, stam=19.0, foc=0.0, dmg=1.0, stn=38.0, kb=0.78, reach=3.3, arc=110.0, chain=12, dodge=12, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.8, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="axe_counter", sfx="combat.guard_counter"),
    def_move!(MoveId::AxeSkill, "axe_skill", Some(WeaponClass::Axe), 24, &H_AXE_SKILL, stam=24.0, foc=12.0, dmg=1.0, stn=44.0, kb=0.95, reach=3.6, arc=130.0, chain=19, dodge=17, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=2.1, aoe=1.2, heavy=true, skill=true, crit=false, is_dodge=false, fp="axe_skill", sfx="combat.skill"),

    // Hammer
    def_move!(MoveId::HammerL1, "hammer_l1", Some(WeaponClass::Hammer), 18, &H_HAMMER_L1, stam=19.0, foc=0.0, dmg=1.0, stn=28.0, kb=0.65, reach=3.3, arc=105.0, chain=12, dodge=13, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.7, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="hammer_l1", sfx="combat.swing_heavy"),
    def_move!(MoveId::HammerL2, "hammer_l2", Some(WeaponClass::Hammer), 20, &H_HAMMER_L2, stam=21.0, foc=0.0, dmg=1.0, stn=32.0, kb=0.75, reach=3.4, arc=115.0, chain=14, dodge=14, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.85, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="hammer_l2", sfx="combat.swing_heavy"),
    def_move!(MoveId::HammerH, "hammer_h", Some(WeaponClass::Hammer), 26, &H_HAMMER_H, stam=29.0, foc=0.0, dmg=1.0, stn=48.0, kb=0.95, reach=3.5, arc=110.0, chain=20, dodge=18, inv=None, cmax=24, cdmg=0.65, cstn=26.0, poise=2.25, aoe=2.2, heavy=true, skill=false, crit=false, is_dodge=false, fp="hammer_h", sfx="combat.swing_heavy"),
    def_move!(MoveId::HammerRun, "hammer_run", Some(WeaponClass::Hammer), 18, &H_HAMMER_RUN, stam=21.0, foc=0.0, dmg=1.0, stn=28.0, kb=0.70, reach=3.4, arc=110.0, chain=13, dodge=12, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.65, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="hammer_run", sfx="combat.swing_heavy"),
    def_move!(MoveId::HammerJump, "hammer_jump", Some(WeaponClass::Hammer), 21, &H_HAMMER_JUMP, stam=25.0, foc=0.0, dmg=1.0, stn=42.0, kb=0.85, reach=3.4, arc=115.0, chain=16, dodge=15, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.95, aoe=2.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="hammer_jump", sfx="combat.swing_heavy"),
    def_move!(MoveId::HammerCounter, "hammer_counter", Some(WeaponClass::Hammer), 20, &H_HAMMER_CTR, stam=23.0, foc=0.0, dmg=1.0, stn=48.0, kb=0.95, reach=3.5, arc=115.0, chain=15, dodge=14, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=2.15, aoe=1.8, heavy=true, skill=false, crit=false, is_dodge=false, fp="hammer_counter", sfx="combat.guard_counter"),
    def_move!(MoveId::HammerSkill, "hammer_skill", Some(WeaponClass::Hammer), 26, &H_HAMMER_SKILL, stam=26.0, foc=14.0, dmg=1.0, stn=56.0, kb=1.15, reach=3.7, arc=360.0, chain=21, dodge=19, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=2.6, aoe=3.2, heavy=true, skill=true, crit=false, is_dodge=false, fp="hammer_skill", sfx="combat.skill"),

    // Spear
    def_move!(MoveId::SpearL1, "spear_l1", Some(WeaponClass::Spear), 13, &H_SPEAR_L1, stam=13.0, foc=0.0, dmg=1.0, stn=12.0, kb=0.38, reach=4.1, arc=65.0, chain=8, dodge=8, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="spear_l1", sfx="combat.swing_light"),
    def_move!(MoveId::SpearL2, "spear_l2", Some(WeaponClass::Spear), 13, &H_SPEAR_L2, stam=13.0, foc=0.0, dmg=1.0, stn=14.0, kb=0.40, reach=4.2, arc=65.0, chain=8, dodge=8, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.0, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="spear_l2", sfx="combat.swing_light"),
    def_move!(MoveId::SpearL3, "spear_l3", Some(WeaponClass::Spear), 16, &H_SPEAR_L3, stam=16.0, foc=0.0, dmg=1.0, stn=19.0, kb=0.58, reach=4.4, arc=75.0, chain=11, dodge=11, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.25, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="spear_l3", sfx="combat.swing_light"),
    def_move!(MoveId::SpearH, "spear_h", Some(WeaponClass::Spear), 21, &H_SPEAR_H, stam=22.0, foc=0.0, dmg=1.0, stn=28.0, kb=0.72, reach=4.6, arc=70.0, chain=15, dodge=14, inv=None, cmax=20, cdmg=0.55, cstn=16.0, poise=1.45, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="spear_h", sfx="combat.swing_heavy"),
    def_move!(MoveId::SpearRun, "spear_run", Some(WeaponClass::Spear), 15, &H_SPEAR_RUN, stam=16.0, foc=0.0, dmg=1.0, stn=18.0, kb=0.58, reach=4.5, arc=65.0, chain=10, dodge=10, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.15, aoe=0.0, heavy=false, skill=false, crit=false, is_dodge=false, fp="spear_run", sfx="combat.swing_light"),
    def_move!(MoveId::SpearJump, "spear_jump", Some(WeaponClass::Spear), 17, &H_SPEAR_JUMP, stam=18.0, foc=0.0, dmg=1.0, stn=24.0, kb=0.55, reach=4.1, arc=75.0, chain=12, dodge=11, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.3, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="spear_jump", sfx="combat.swing_heavy"),
    def_move!(MoveId::SpearCounter, "spear_counter", Some(WeaponClass::Spear), 16, &H_SPEAR_CTR, stam=16.0, foc=0.0, dmg=1.0, stn=32.0, kb=0.70, reach=4.5, arc=70.0, chain=11, dodge=10, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.55, aoe=0.0, heavy=true, skill=false, crit=false, is_dodge=false, fp="spear_counter", sfx="combat.guard_counter"),
    def_move!(MoveId::SpearSkill, "spear_skill", Some(WeaponClass::Spear), 22, &H_SPEAR_SKILL, stam=20.0, foc=10.0, dmg=1.0, stn=34.0, kb=0.80, reach=4.8, arc=75.0, chain=17, dodge=15, inv=None, cmax=0, cdmg=0.0, cstn=0.0, poise=1.7, aoe=0.0, heavy=true, skill=true, crit=false, is_dodge=false, fp="spear_skill", sfx="combat.skill"),
];

impl MoveId {
    #[must_use]
    pub fn from_u16(v: u16) -> Option<Self> {
        MOVE_SPECS.iter().find(|s| s.id as u16 == v).map(|s| s.id)
    }

    #[must_use]
    pub fn spec(self) -> &'static MoveSpec {
        // Every enum variant is present in `MOVE_SPECS`; fallback to `Roll` is unreachable.
        MOVE_SPECS
            .iter()
            .find(|s| s.id == self)
            .unwrap_or(&MOVE_SPECS[0])
    }

    #[must_use]
    pub fn all_specs() -> &'static [MoveSpec] {
        MOVE_SPECS
    }
}

// ── Wire message enums on `guildmark:combat` ─────────────────────────────────────────────────────

/// Client-requested Wardfire interaction action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WardfireAction {
    Kindle = 1,
    Rest = 2,
    WaitDawn = 3,
    WaitDusk = 4,
    Travel = 5,
}

impl WardfireAction {
    fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Kindle),
            2 => Ok(Self::Rest),
            3 => Ok(Self::WaitDawn),
            4 => Ok(Self::WaitDusk),
            5 => Ok(Self::Travel),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// Client -> Server combat & Wardfire intent messages over `guildmark:combat`.
#[derive(Clone, Debug, PartialEq)]
pub enum CombatC2S {
    StartMove {
        move_id: MoveId,
        seq: u32,
        flags: u8,
        yaw_deg: f32,
    },
    ReleaseCharge {
        seq: u32,
        charge_ticks: u8,
    },
    Strike {
        seq: u32,
        window: u8,
        targets: Vec<i32>,
    },
    DrinkFlask,
    WardfireInteract {
        x: i32,
        y: i32,
        z: i32,
        action: WardfireAction,
    },
    ToggleLockOn {
        target_entity_id: Option<i32>,
    },
    SetGuard {
        guarding: bool,
        yaw_deg: f32,
    },
}

impl CombatC2S {
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::StartMove {
                move_id,
                seq,
                flags,
                yaw_deg,
            } => {
                let mut w = Writer::with_header(16);
                w.u8(1);
                w.u16(*move_id as u16);
                w.u32(*seq);
                w.u8(*flags);
                w.f32(*yaw_deg);
                w.into_vec()
            }
            Self::ReleaseCharge { seq, charge_ticks } => {
                let mut w = Writer::with_header(8);
                w.u8(2);
                w.u32(*seq);
                w.u8(*charge_ticks);
                w.into_vec()
            }
            Self::Strike {
                seq,
                window,
                targets,
            } => {
                let count = targets.len().min(MAX_STRIKE_TARGETS);
                let mut w = Writer::with_header(8 + count * 4);
                w.u8(3);
                w.u32(*seq);
                w.u8(*window);
                w.u8(count as u8);
                for &id in &targets[..count] {
                    w.i32(id);
                }
                w.into_vec()
            }
            Self::DrinkFlask => {
                let mut w = Writer::with_header(2);
                w.u8(4);
                w.into_vec()
            }
            Self::WardfireInteract { x, y, z, action } => {
                let mut w = Writer::with_header(16);
                w.u8(5);
                w.i32(*x);
                w.i32(*y);
                w.i32(*z);
                w.u8(*action as u8);
                w.into_vec()
            }
            Self::ToggleLockOn { target_entity_id } => {
                let mut w = Writer::with_header(8);
                w.u8(6);
                match target_entity_id {
                    Some(id) => {
                        w.bool(true);
                        w.i32(*id);
                    }
                    None => w.bool(false),
                }
                w.into_vec()
            }
            Self::SetGuard { guarding, yaw_deg } => {
                let mut w = Writer::with_header(8);
                w.u8(7);
                w.bool(*guarding);
                w.f32(*yaw_deg);
                w.into_vec()
            }
        }
    }

    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        match r.u8()? {
            1 => {
                let raw_move = r.u16()?;
                let move_id = MoveId::from_u16(raw_move)
                    .ok_or(WireError::InvalidTag((raw_move & 0xFF) as u8))?;
                Ok(Self::StartMove {
                    move_id,
                    seq: r.u32()?,
                    flags: r.u8()?,
                    yaw_deg: r.f32()?,
                })
            }
            2 => Ok(Self::ReleaseCharge {
                seq: r.u32()?,
                charge_ticks: r.u8()?,
            }),
            3 => {
                let seq = r.u32()?;
                let window = r.u8()?;
                let count = r.u8()? as usize;
                if count > MAX_STRIKE_TARGETS {
                    return Err(WireError::LimitExceeded("strike_targets"));
                }
                let mut targets = Vec::with_capacity(count);
                for _ in 0..count {
                    targets.push(r.i32()?);
                }
                Ok(Self::Strike {
                    seq,
                    window,
                    targets,
                })
            }
            4 => Ok(Self::DrinkFlask),
            5 => Ok(Self::WardfireInteract {
                x: r.i32()?,
                y: r.i32()?,
                z: r.i32()?,
                action: WardfireAction::from_u8(r.u8()?)?,
            }),
            6 => {
                let target_entity_id = if r.bool()? { Some(r.i32()?) } else { None };
                Ok(Self::ToggleLockOn { target_entity_id })
            }
            7 => Ok(Self::SetGuard {
                guarding: r.bool()?,
                yaw_deg: r.f32()?,
            }),
            t => Err(WireError::InvalidTag(t)),
        }
    }
}

/// Authoritative status of a combat move transition broadcast to clients.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MoveStatus {
    Started = 1,
    Override = 2,
    Reject = 3,
    Charging = 4,
    Release = 5,
    Forced = 6,
}

impl MoveStatus {
    fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Started),
            2 => Ok(Self::Override),
            3 => Ok(Self::Reject),
            4 => Ok(Self::Charging),
            5 => Ok(Self::Release),
            6 => Ok(Self::Forced),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// Reason an entity entered or left stagger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum StaggerKind {
    Broken = 1,
    Parried = 2,
    Held = 3,
    HeldBack = 4,
    Cleared = 5,
}

impl StaggerKind {
    fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Broken),
            2 => Ok(Self::Parried),
            3 => Ok(Self::Held),
            4 => Ok(Self::HeldBack),
            5 => Ok(Self::Cleared),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// Server-reported Wardfire event kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WardfireEventKind {
    Kindled = 1,
    Rested = 2,
    Travelled = 3,
    Failed = 4,
    OpenMenu = 5,
}

impl WardfireEventKind {
    fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Kindled),
            2 => Ok(Self::Rested),
            3 => Ok(Self::Travelled),
            4 => Ok(Self::Failed),
            5 => Ok(Self::OpenMenu),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// Compact descriptor for a kindled Wardfire available for fast-travel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WardfireSummary {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub name: String,
}

/// Death Purse event kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PurseEventKind {
    Sync = 1,
    Dropped = 2,
    Recovered = 3,
}

impl PurseEventKind {
    fn from_u8(v: u8) -> Result<Self, WireError> {
        match v {
            1 => Ok(Self::Sync),
            2 => Ok(Self::Dropped),
            3 => Ok(Self::Recovered),
            _ => Err(WireError::InvalidTag(v)),
        }
    }
}

/// Server -> Client authoritative combat, stance, Wardfire, and Death Purse updates (`guildmark:combat`).
#[derive(Clone, Debug, PartialEq)]
pub enum CombatS2C {
    Vitals {
        stamina: f32,
        max_stamina: f32,
        focus: f32,
        max_focus: f32,
        flask_charges: u8,
        max_flask_charges: u8,
        flask_owned: bool,
        guild_marks: i64,
        flags: u8,
        ack_seq: u32,
    },
    MoveEvent {
        entity_id: i32,
        move_id: MoveId,
        seq: u32,
        status: MoveStatus,
        extra: u8,
        critical_target: Option<i32>,
    },
    StaggerEvent {
        entity_id: i32,
        ticks: u16,
        kind: StaggerKind,
    },
    WardfireEvent {
        kind: WardfireEventKind,
        x: i32,
        y: i32,
        z: i32,
        name: String,
        can_wait: bool,
        message: String,
        kindled_list: Vec<WardfireSummary>,
    },
    PurseEvent {
        kind: PurseEventKind,
        amount: i64,
        forfeited_amount: i64,
        pos: Option<[i32; 3]>,
    },
}

impl CombatS2C {
    #[allow(clippy::too_many_lines)]
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::Vitals {
                stamina,
                max_stamina,
                focus,
                max_focus,
                flask_charges,
                max_flask_charges,
                flask_owned,
                guild_marks,
                flags,
                ack_seq,
            } => {
                let mut w = Writer::with_header(36);
                w.u8(1);
                w.f32(*stamina);
                w.f32(*max_stamina);
                w.f32(*focus);
                w.f32(*max_focus);
                w.u8(*flask_charges);
                w.u8(*max_flask_charges);
                w.bool(*flask_owned);
                w.i64(*guild_marks);
                w.u8(*flags);
                w.u32(*ack_seq);
                w.into_vec()
            }
            Self::MoveEvent {
                entity_id,
                move_id,
                seq,
                status,
                extra,
                critical_target,
            } => {
                let mut w = Writer::with_header(20);
                w.u8(2);
                w.i32(*entity_id);
                w.u16(*move_id as u16);
                w.u32(*seq);
                w.u8(*status as u8);
                w.u8(*extra);
                match critical_target {
                    Some(id) => {
                        w.bool(true);
                        w.i32(*id);
                    }
                    None => w.bool(false),
                }
                w.into_vec()
            }
            Self::StaggerEvent {
                entity_id,
                ticks,
                kind,
            } => {
                let mut w = Writer::with_header(10);
                w.u8(3);
                w.i32(*entity_id);
                w.u16(*ticks);
                w.u8(*kind as u8);
                w.into_vec()
            }
            Self::WardfireEvent {
                kind,
                x,
                y,
                z,
                name,
                can_wait,
                message,
                kindled_list,
            } => {
                let count = kindled_list.len().min(MAX_WARDFIRE_LIST);
                let mut w = Writer::with_header(32 + name.len() + message.len() + count * 24);
                w.u8(4);
                w.u8(*kind as u8);
                w.i32(*x);
                w.i32(*y);
                w.i32(*z);
                w.str(name);
                w.bool(*can_wait);
                w.str(message);
                w.u16(count as u16);
                for wf in &kindled_list[..count] {
                    w.i32(wf.x);
                    w.i32(wf.y);
                    w.i32(wf.z);
                    w.str(&wf.name);
                }
                w.into_vec()
            }
            Self::PurseEvent {
                kind,
                amount,
                forfeited_amount,
                pos,
            } => {
                let mut w = Writer::with_header(32);
                w.u8(5);
                w.u8(*kind as u8);
                w.i64(*amount);
                w.i64(*forfeited_amount);
                match pos {
                    Some([x, y, z]) => {
                        w.bool(true);
                        w.i32(*x);
                        w.i32(*y);
                        w.i32(*z);
                    }
                    None => w.bool(false),
                }
                w.into_vec()
            }
        }
    }

    pub fn decode(data: &[u8]) -> Result<Self, WireError> {
        let mut r = Reader::with_header(data)?;
        match r.u8()? {
            1 => Ok(Self::Vitals {
                stamina: r.f32()?,
                max_stamina: r.f32()?,
                focus: r.f32()?,
                max_focus: r.f32()?,
                flask_charges: r.u8()?,
                max_flask_charges: r.u8()?,
                flask_owned: r.bool()?,
                guild_marks: r.i64()?,
                flags: r.u8()?,
                ack_seq: r.u32()?,
            }),
            2 => {
                let entity_id = r.i32()?;
                let raw_move = r.u16()?;
                let move_id = MoveId::from_u16(raw_move)
                    .ok_or(WireError::InvalidTag((raw_move & 0xFF) as u8))?;
                let seq = r.u32()?;
                let status = MoveStatus::from_u8(r.u8()?)?;
                let extra = r.u8()?;
                let critical_target = if r.bool()? { Some(r.i32()?) } else { None };
                Ok(Self::MoveEvent {
                    entity_id,
                    move_id,
                    seq,
                    status,
                    extra,
                    critical_target,
                })
            }
            3 => Ok(Self::StaggerEvent {
                entity_id: r.i32()?,
                ticks: r.u16()?,
                kind: StaggerKind::from_u8(r.u8()?)?,
            }),
            4 => {
                let kind = WardfireEventKind::from_u8(r.u8()?)?;
                let x = r.i32()?;
                let y = r.i32()?;
                let z = r.i32()?;
                let name = r.str()?;
                let can_wait = r.bool()?;
                let message = r.str()?;
                let count = r.u16()? as usize;
                if count > MAX_WARDFIRE_LIST {
                    return Err(WireError::LimitExceeded("wardfire_list"));
                }
                let mut kindled_list = Vec::with_capacity(count);
                for _ in 0..count {
                    kindled_list.push(WardfireSummary {
                        x: r.i32()?,
                        y: r.i32()?,
                        z: r.i32()?,
                        name: r.str()?,
                    });
                }
                Ok(Self::WardfireEvent {
                    kind,
                    x,
                    y,
                    z,
                    name,
                    can_wait,
                    message,
                    kindled_list,
                })
            }
            5 => {
                let kind = PurseEventKind::from_u8(r.u8()?)?;
                let amount = r.i64()?;
                let forfeited_amount = r.i64()?;
                let pos = if r.bool()? {
                    Some([r.i32()?, r.i32()?, r.i32()?])
                } else {
                    None
                };
                Ok(Self::PurseEvent {
                    kind,
                    amount,
                    forfeited_amount,
                    pos,
                })
            }
            t => Err(WireError::InvalidTag(t)),
        }
    }
}
