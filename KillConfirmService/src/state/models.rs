use gsi_cs2::weapon::WeaponName;

pub struct Mutable {
    pub local_pov: bool,
    pub replay_pov: bool,
    pub legacy_pov: crate::infrastructure::legacy_bridge::LegacyPov,
    pub local_evidence: crate::infrastructure::cs2_local_bridge::LocalEvidence,
    pub targets: crate::gsi::targets::Tracker,
    // Only a confirmed per-victim log match can extend the next hint wait.
    pub(crate) paired_log_scope: Option<crate::gsi::targets::LogPair>,
    pub active_player: TrackedPlayerState,
    pub(crate) viewpoints: std::collections::HashMap<String, Viewpoint>,
    pub(crate) assist_at_death: Option<AssistAtDeath>,
    pub(crate) legacy_plant_owner: Option<(String, Instant)>,
    pub(crate) pending_ct_credit: Option<crate::gsi::legacy_takeover::Credit>,
    pub active_observed_player_id: Option<String>,
    pub last_effective_gsi_game_version: Option<GsiGameVersion>,
    pub last_bomb_state: Option<String>,
    pub last_bomb_player: Option<String>,
    pub last_round_bomb_state: Option<String>,
    pub last_game_mode: Option<gsi_cs2::map::Mode>,
    pub legacy_pending_kills: std::collections::VecDeque<crate::infrastructure::legacy_bridge::PendingControlKill>,
    pub cs2_local_log_round: u8,
    pub cs2_local_log_round_kills: u16,
}

#[derive(Clone)]
pub(crate) struct AssistAtDeath {
    pub player: String,
    pub round: u8,
    pub scores: (u8, u8),
    pub ct: bool,
    pub kills: u16,
    pub deaths: u16,
    pub assists: u16,
    pub score: u16,
    pub at: Instant,
}

#[derive(Clone, Copy)]
pub(crate) struct Viewpoint {
    pub(crate) deaths: u16,
    pub(crate) kills: u16,
    pub(crate) assists: u16,
    pub(crate) streak: u16,
    pub(crate) last: Option<Instant>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveGrenadeTracker {
    pub thrown_at: Instant,
    pub weapon_name: String,
    pub is_fire: bool,
    pub last_shot: Option<Instant>,
}

#[derive(Clone)]
pub struct TrackedPlayerState {
    pub initialized: bool,
    pub ply_kills: u16,
    pub match_kills: Option<u16>,
    pub map_score: Option<(String, u8, u8)>,
    pub last_ct: Option<bool>,
    pub last_demo: bool,
    pub live_frame: Option<Instant>,
    pub ply_hs_kills: u64,
    pub ply_assists: u16,
    pub ply_deaths: u16,
    pub objective_stats: Option<(u16, u8)>,
    pub live_loss_level: Option<(bool, u8)>,
    pub last_grenade_kill: Option<Instant>,
    pub inferred_legacy_kills: u16,
    pub legacy_held_since: Option<Instant>,
    pub last_inferred_gun: bool,
    pub last_inferred_at: Option<Instant>,
    pub last_legacy_counter_at: Option<Instant>,
    pub last_player_health: u8,
    pub last_player_money: Option<u32>,
    // CT base payment seen at Over, and the part of the later team
    // elimination payment already included in the victory notification.
    pub(crate) ct_bonus_pending: Option<(Instant, u16)>,
    pub money_epoch: u32,
    pub crossfire_streak_kills: u16,
    pub last_crossfire_kill_at: Option<Instant>,
    pub(crate) joined_mid_round: bool,
    pub current_round: u8,
    pub last_round_phase: Option<TrackedRoundPhase>,
    pub(crate) awaiting_finished_round_number: bool,
    pub has_first_kill_in_round: bool,
    pub pending_last_kill: Option<PendingLastKill>,
    pub last_active_weapon: Option<WeaponKillContext>,
    pub last_weapon_ammo: HashMap<String, u16>,
    pub last_weapons: HashMap<String, (WeaponName, u16)>,
    pub active_grenade: Option<ActiveGrenadeTracker>,
    pub active_fire: Option<ActiveGrenadeTracker>,
    pub possible_throw: Option<ActiveGrenadeTracker>,
    pub possible_fire: Option<ActiveGrenadeTracker>,
    pub c4_removed_at: Option<Instant>,
    pub last_death_at: Option<Instant>,
}

impl Default for TrackedPlayerState {
    fn default() -> Self {
        Self {
            initialized: false,
            ply_kills: 0,
            match_kills: None,
            map_score: None,
            last_ct: None,
            last_demo: false,
            live_frame: None,
            ply_hs_kills: 0,
            ply_assists: 0,
            ply_deaths: 0,
            objective_stats: None,
            live_loss_level: None,
            last_grenade_kill: None,
            inferred_legacy_kills: 0,
            legacy_held_since: None,
            last_inferred_gun: false,
            last_inferred_at: None,
            last_legacy_counter_at: None,
            last_player_health: 0,
            last_player_money: None,
            ct_bonus_pending: None,
            money_epoch: 0,
            crossfire_streak_kills: 0,
            last_crossfire_kill_at: None,
            joined_mid_round: false,
            current_round: 0,
            last_round_phase: None,
            awaiting_finished_round_number: false,
            has_first_kill_in_round: false,
            pending_last_kill: None,
            last_active_weapon: None,
            last_weapon_ammo: HashMap::new(),
            last_weapons: HashMap::new(),
            active_grenade: None,
            active_fire: None,
            possible_throw: None,
            possible_fire: None,
            c4_removed_at: None,
            last_death_at: None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct KillEvent {
    pub event_channel: EventChannel,
    pub kill_count: u16,
    pub is_headshot: bool,
    pub is_wallshot: bool,
    pub is_knife_kill: bool,
    pub is_grenade_kill: bool,
    pub is_first_kill: bool,
    pub is_last_kill: bool,
    pub is_assist: bool,
    pub play_main_animation: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub animation_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weapon_badge_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weapon_name: Option<String>,
    pub money_reward: u16,
    pub round_number: u8,
    pub money_epoch: u32,
    pub player_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_name: Option<String>,
    pub steamid: String,
}
