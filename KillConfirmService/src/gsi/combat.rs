// Round outcome normally follows the final kill in the next few GSI snapshots.
// Keep this frame-based so service scheduling latency cannot change the result.
const FINAL_KILL_CONFIRMATION_FRAMES: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BombAudioTransition {
    StartTimer,
    Defused,
    Exploded,
    Stop,
}

fn map_weapon_badge_key(weapon_type: WeaponType) -> Option<&'static str> {
    match weapon_type {
        WeaponType::Rifle => Some("assault"),
        WeaponType::MachineGun | WeaponType::Shotgun => Some("elite"),
        WeaponType::SMG => Some("scout"),
        WeaponType::SniperRifle => Some("sniper"),
        WeaponType::Knife => Some("knife"),
        WeaponType::Grenade => Some("grenade"),
        WeaponType::Pistol => None,
        _ => None,
    }
}

pub fn is_harmful_grenade_weapon(weapon_name: &WeaponName) -> Option<(&'static str, bool)> {
    match weapon_name {
        WeaponName::HEGrenade | WeaponName::FragGrenade => Some(("hegrenade", false)),
        WeaponName::FlashbangGrenade => Some(("flashbang", false)),
        WeaponName::SmokeGrenade => Some(("smokegrenade", false)),
        WeaponName::DecoyGrenade => Some(("decoy", false)),
        WeaponName::TAGrenade => Some(("tagrenade", false)),
        WeaponName::Snowball => Some(("snowball", false)),
        WeaponName::BumpMine => Some(("bumpmine", false)),
        WeaponName::Molotov | WeaponName::Firebomb => Some(("molotov", true)),
        WeaponName::IncendiaryGrenade | WeaponName::FireGrenade => Some(("incgrenade", true)),
        _ => None,
    }
}

fn inventory_ammo(weapon: &gsi_cs2::weapon::Weapon) -> u16 {
    if is_harmful_grenade_weapon(&weapon.name).is_some() {
        weapon.ammo_clip.saturating_add(weapon.ammo_reserve)
    } else {
        weapon.ammo_clip
    }
}

pub fn detect_thrown_grenade(
    previous_weapons: &HashMap<String, (WeaponName, u16)>,
    current_weapons: &HashMap<String, (WeaponName, u16)>,
    now: Instant,
) -> Option<ActiveGrenadeTracker> {
    for (prev_name, _) in previous_weapons.values() {
        if let Some((clean_name, is_fire)) = is_harmful_grenade_weapon(prev_name) {
            // Inventory keys may be reused immediately or renumbered on throw.
            let quantity = |inventory: &HashMap<String, (WeaponName, u16)>| {
                inventory.values().filter(|(name, _)| {
                    is_harmful_grenade_weapon(name) == Some((clean_name, is_fire))
                }).fold((0usize, 0u32), |(count, total), (_, ammo)| {
                    (count + 1, total + u32::from(*ammo))
                })
            };
            if quantity(current_weapons) < quantity(previous_weapons) {
                return Some(ActiveGrenadeTracker {
                    thrown_at: now,
                    weapon_name: clean_name.to_string(),
                    is_fire,
                    last_shot: None,
                });
            }
        }
    }
    None
}

fn throw_window(tracker: &ActiveGrenadeTracker) -> Duration {
    // Utility can kill on impact, but simply throwing a flash must not turn
    // the next ten seconds of unrelated kills into grenade kills.
    if tracker.is_fire {
        Duration::from_secs(10)
    } else if tracker.weapon_name == "hegrenade" {
        Duration::from_secs(3)
    } else {
        Duration::from_millis(1200)
    }
}

fn plausible_replenished_throw(
    tracker: &ActiveGrenadeTracker, now: Instant, mode: &gsi_cs2::map::Mode,
    previous_money: Option<u32>, current_money: u32, reward: u16,
) -> bool {
    let age = now.saturating_duration_since(tracker.thrown_at);
    if age > throw_window(tracker) { return false; }
    let gain = previous_money.and_then(|m| current_money.checked_sub(m));
    if reward > 0 && gain == Some(u32::from(reward)) { return true; }
    // In practice maps sv_infinite_ammo can leave both inventory and cash
    // unchanged. A switch is weak evidence; only use a short flight window
    // without a shot. A logged throw or actual inventory delta takes precedence.
    let practice = matches!(mode, gsi_cs2::map::Mode::Custom | gsi_cs2::map::Mode::Training
        | gsi_cs2::map::Mode::Deathmatch);
    let capped = current_money == 16000
        || (matches!(mode, gsi_cs2::map::Mode::Wingman) && current_money == 8000);
    ((practice && gain == Some(0)) || (capped && gain.is_some_and(|d| d <= u32::from(reward))))
        && age <= Duration::from_millis(if tracker.is_fire { 4000 } else { 2200 })
}

fn advance_grenade(
    tracker: Option<ActiveGrenadeTracker>, fired: bool, reset: bool, now: Instant,
) -> Option<ActiveGrenadeTracker> {
    let mut tracker = tracker?;
    if reset || now.saturating_duration_since(tracker.thrown_at) > throw_window(&tracker) {
        return None;
    }
    if fired {
        if !tracker.is_fire && tracker.weapon_name != "hegrenade" { return None; }
        // Firing doesn't extinguish a fire or cancel an HE already in flight.
        tracker.last_shot = Some(now);
    }
    Some(tracker)
}

pub fn detect_gun_fired(
    previous_weapons: &HashMap<String, (WeaponName, u16)>,
    current_weapons: &HashMap<String, (WeaponName, u16)>,
) -> bool {
    for (prev_key, (prev_name, prev_ammo)) in previous_weapons {
        if is_harmful_grenade_weapon(prev_name).is_some() || is_knife_weapon(None, prev_name) {
            continue;
        }
        if let Some((curr_name, curr_ammo)) = current_weapons.get(prev_key) {
            if std::mem::discriminant(curr_name) == std::mem::discriminant(prev_name)
                && *curr_ammo < *prev_ammo {
                return true;
            }
        }
    }
    false
}

pub fn has_c4_weapon(weapons: &HashMap<String, (WeaponName, u16)>) -> bool {
    weapons.values().any(|(name, _)| matches!(name, WeaponName::C4))
}

pub fn detect_bomb_planted_action(
    previous_weapons: &HashMap<String, (WeaponName, u16)>,
    current_weapons: &HashMap<String, (WeaponName, u16)>,
    previous_round_bomb: Option<&str>,
    current_round_bomb: Option<&str>,
    previous_bomb_player: Option<&str>,
    steamid: &str,
) -> bool {
    let had_c4 = has_c4_weapon(previous_weapons);
    let has_c4_now = has_c4_weapon(current_weapons);
    let round_became_planted =
        previous_round_bomb != Some("planted") && current_round_bomb == Some("planted");

    round_became_planted && match previous_bomb_player {
        Some(actor) if !actor.is_empty() && actor != "0" => actor == steamid,
        _ => had_c4 && !has_c4_now,
    }
}

pub fn detect_bomb_defused_action(
    player_team: Option<&TeamClass>,
    mode: &gsi_cs2::map::Mode,
    previous_round_bomb: Option<&str>,
    current_round_bomb: Option<&str>,
    previous_player_money: Option<u32>,
    current_player_money: u32,
    previous_bomb_player: Option<&str>,
    steamid: &str,
) -> bool {
    detect_bomb_defused_action_for(
        player_team,
        mode,
        previous_round_bomb,
        current_round_bomb,
        previous_player_money,
        current_player_money,
        previous_bomb_player,
        steamid,
        money_rules::EconomyVersion::Cs2,
    )
}

fn legacy_cash_cap(mode: &gsi_cs2::map::Mode) -> u32 {
    if matches!(mode, gsi_cs2::map::Mode::Wingman) { 8000 } else { 16000 }
}

pub fn detect_bomb_defused_action_for(
    player_team: Option<&TeamClass>,
    mode: &gsi_cs2::map::Mode,
    previous_round_bomb: Option<&str>,
    current_round_bomb: Option<&str>,
    previous_player_money: Option<u32>,
    current_player_money: u32,
    previous_bomb_player: Option<&str>,
    steamid: &str,
    economy_version: money_rules::EconomyVersion,
) -> bool {
    let became_defused =
        previous_round_bomb != Some("defused") && current_round_bomb == Some("defused");
    if !became_defused {
        return false;
    }

    if matches!(player_team, Some(TeamClass::T)) { return false; }
    if let Some(actor) = previous_bomb_player.filter(|id| !id.is_empty() && *id != "0") {
        return actor == steamid;
    }
    let is_ct = matches!(player_team, Some(TeamClass::CT));
    let money_delta = previous_player_money
        .map(|prev| current_player_money.saturating_sub(prev))
        .unwrap_or(0);
    let expected_reward = u32::from(money_rules::bomb_objective_reward_for(
        mode,
        economy_version,
    ));
    let capped_mode = matches!(mode, gsi_cs2::map::Mode::Competitive | gsi_cs2::map::Mode::Wingman);
    // A teammate's defuse also yields exactly +300 at 15,700 (7,700 in
    // Wingman). At the cap require actor, score or the full combined payout.
    let personal_payment = money_delta == expected_reward
        && !(capped_mode && current_player_money == legacy_cash_cap(mode));
    let legacy_settlement = capped_mode && economy_version == money_rules::EconomyVersion::CsgoLegacy
        && previous_round_bomb == Some("planted")
        && money_delta == u32::from(money_rules::round_win_bonus_for(
            &TeamClass::CT, Some(&BombState::Defused), mode, "", None, economy_version,
        )) + expected_reward;
    // No-economy modes award zero to every player, not just the defuser.
    is_ct && expected_reward > 0 && (personal_payment || legacy_settlement)
}

fn is_knife_weapon(weapon_type: Option<&WeaponType>, weapon_name: &WeaponName) -> bool {
    matches!(weapon_type, Some(WeaponType::Knife))
        || matches!(
            weapon_name,
            WeaponName::KnifeCT
                | WeaponName::KnifeT
                | WeaponName::KnifeBayonet
                | WeaponName::KnifeBowie
                | WeaponName::KnifeButterfly
                | WeaponName::KnifeClassic
                | WeaponName::KnifeFalchion
                | WeaponName::KnifeFlip
                | WeaponName::KnifeGut
                | WeaponName::KnifeHuntsman
                | WeaponName::KnifeKarambit
                | WeaponName::KnifeKukri
                | WeaponName::KnifeM9Bayonet
                | WeaponName::KnifeNavaja
                | WeaponName::KnifeNomad
                | WeaponName::KnifeParacord
                | WeaponName::KnifeShadowDaggers
                | WeaponName::KnifeSkeleton
                | WeaponName::KnifeStiletto
                | WeaponName::KnifeSurvival
                | WeaponName::KnifeTalon
                | WeaponName::KnifeUrsus
        )
}

fn resolve_weapon_kill_context<'a>(
    current: Option<&'a WeaponKillContext>,
    previous_active: Option<&'a WeaponKillContext>,
    previous_ammo: &HashMap<String, u16>,
    current_ammo: &HashMap<String, u16>,
) -> Option<&'a WeaponKillContext> {
    let current = current?;
    if !current.is_knife {
        return Some(current);
    }

    let Some(previous) = previous_active.filter(|weapon| !weapon.is_knife) else {
        return Some(current);
    };
    let fired_before_switching = previous_ammo
        .get(&previous.inventory_key)
        .zip(current_ammo.get(&previous.inventory_key))
        .map(|(before, after)| after < before)
        .unwrap_or(false);
    fired_before_switching.then_some(previous).or(Some(current))
}

fn resolve_grenade_kill(
    weapon: Option<&WeaponKillContext>,
    grenade: Option<&ActiveGrenadeTracker>,
    is_headshot: bool,
    previous_money: Option<u32>,
    current_money: u32,
    now: Instant,
) -> bool {
    // A thrown grenade can kill after the player switches to a knife. Holding
    // the knife is not evidence that it dealt the damage. Its distinct personal
    // reward (including Casual's reward) does disambiguate a real knife kill.
    // With capped/missing/coalesced money, this is still a throw-window inference;
    // the GSI player snapshot does not identify the weapon for each victim.
    // In non-economic modes every weapon earns zero. An unchanged balance
    // cannot prove that the knife in the new snapshot caused the kill.
    let knife_reward_received = weapon.filter(|weapon| weapon.is_knife && weapon.money_reward > 0).is_some_and(|weapon| {
        previous_money.is_some_and(|previous| {
            current_money.checked_sub(previous) == Some(u32::from(weapon.money_reward))
        })
    });
    !is_headshot
        && !knife_reward_received
        && grenade.is_some_and(|tracker| {
            now.saturating_duration_since(tracker.thrown_at) <= throw_window(tracker)
                && !tracker.last_shot.is_some_and(|shot| {
                    now.saturating_duration_since(shot) <= Duration::from_millis(500)
                })
        })
}

#[derive(Debug)]
struct KillWeaponFeedback {
    is_knife_kill: bool,
    is_grenade_kill: bool,
    weapon_badge_key: Option<String>,
    weapon_name: Option<String>,
    rule_money_reward: u16,
}

fn logged_feedback(name: &str, mode: &gsi_cs2::map::Mode, economy: money_rules::EconomyVersion) -> KillWeaponFeedback {
    use crate::infrastructure::legacy_bridge as weapons;
    let grenade = weapons::is_damaging_grenade(name);
    KillWeaponFeedback {
        is_knife_kill: !grenade && weapons::is_knife_classname(name),
        is_grenade_kill: grenade,
        weapon_badge_key: weapons::weapon_badge_key(name).map(str::to_owned),
        weapon_name: Some(if grenade { name.into() } else { weapons::weapon_display_name(name) }),
        rule_money_reward: weapons::weapon_money_reward_for(name, Some(mode), economy),
    }
}

fn resolve_kill_weapon_feedback(
    weapon: Option<&WeaponKillContext>,
    grenade: Option<&ActiveGrenadeTracker>,
    is_headshot: bool,
    previous_money: Option<u32>,
    current_money: u32,
    mode: &gsi_cs2::map::Mode,
    now: Instant,
) -> KillWeaponFeedback {
    resolve_kill_weapon_feedback_for(
        weapon,
        grenade,
        is_headshot,
        previous_money,
        current_money,
        mode,
        money_rules::EconomyVersion::Cs2,
        now,
    )
}

fn resolve_kill_weapon_feedback_for(
    weapon: Option<&WeaponKillContext>,
    grenade: Option<&ActiveGrenadeTracker>,
    is_headshot: bool,
    previous_money: Option<u32>,
    current_money: u32,
    mode: &gsi_cs2::map::Mode,
    economy_version: money_rules::EconomyVersion,
    now: Instant,
) -> KillWeaponFeedback {
    let is_grenade_kill = resolve_grenade_kill(
        weapon, grenade, is_headshot, previous_money, current_money, now,
    );
    KillWeaponFeedback {
        is_knife_kill: !is_grenade_kill && weapon.is_some_and(|weapon| weapon.is_knife),
        is_grenade_kill,
        weapon_badge_key: if is_grenade_kill {
            Some("grenade".to_string())
        } else {
            weapon.and_then(|weapon| weapon.badge_key.clone())
        },
        weapon_name: if is_grenade_kill {
            grenade.map(|tracker| tracker.weapon_name.clone())
        } else {
            weapon.map(|weapon| weapon.name.clone())
        },
        rule_money_reward: if is_grenade_kill {
            money_rules::weapon_kill_reward_for(
                &WeaponName::HEGrenade,
                mode,
                economy_version,
            )
        } else {
            weapon.map(|weapon| weapon.money_reward).unwrap_or_else(|| {
                money_rules::default_kill_reward_for(mode, economy_version)
            })
        },
    }
}

fn consume_grenade_after_kill(grenade: &mut Option<ActiveGrenadeTracker>) {
    // Fire can produce kills in separate samples until expiry or a scope change.
    if !grenade.as_ref().is_some_and(|tracker| tracker.is_fire) {
        *grenade = None;
    }
}

fn pending_last_kill_is_confirmable(pending: Option<&PendingLastKill>) -> bool {
    pending
        .map(|pending| pending.confirmation_frames_remaining > 0)
        .unwrap_or(false)
}

fn advance_pending_last_kill_frame(
    pending: Option<PendingLastKill>,
) -> Option<PendingLastKill> {
    pending.and_then(|mut pending| {
        if pending.confirmation_frames_remaining <= 1 {
            None
        } else {
            pending.confirmation_frames_remaining -= 1;
            Some(pending)
        }
    })
}

fn can_read_observed_combat_events(
    observed_player_is_local: bool,
    spectated_effects_enabled: bool,
) -> bool {
    observed_player_is_local || spectated_effects_enabled
}

fn can_read_observed_combat_events_for_feed(
    observed_player_is_local: bool,
    observed_feed_is_replay: bool,
    spectated_effects_enabled: bool,
    replay_effects_enabled: bool,
) -> bool {
    observed_player_is_local
        || (observed_feed_is_replay && replay_effects_enabled)
        || (!observed_feed_is_replay && spectated_effects_enabled)
}

fn map_weapon_name(weapon_name: &WeaponName) -> &'static str {
    match weapon_name {
        WeaponName::AK47 => "AK-47",
        WeaponName::AUG => "AUG",
        WeaponName::AWP => "AWP",
        WeaponName::AXE => "Axe",
        WeaponName::Bizon => "PP-Bizon",
        WeaponName::BumpMine => "Bump Mine",
        WeaponName::BreachCharge => "Breach Charge",
        WeaponName::C4 => "C4",
        WeaponName::CZ75A => "CZ-75 Auto",
        WeaponName::DesertEagle => "Desert Eagle",
        WeaponName::DecoyGrenade => "Decoy Grenade",
        WeaponName::DiversionDevice => "Diversion Device",
        WeaponName::DualBerettas => "Dual Berettas",
        WeaponName::FAMAS => "FAMAS",
        WeaponName::FireGrenade => "Fire Grenade",
        WeaponName::Firebomb => "Fire Bomb",
        WeaponName::Fists => "Fists",
        WeaponName::FiveSeven => "Five-SeveN",
        WeaponName::FlashbangGrenade => "Flashbang",
        WeaponName::FragGrenade => "Frag Grenade",
        WeaponName::G3SG1 => "G3SG1",
        WeaponName::Galilar => "Galil AR",
        WeaponName::Glock => "Glock-18",
        WeaponName::MediShot => "Medi-Shot",
        WeaponName::Hammer => "Hammer",
        WeaponName::HEGrenade => "HE Grenade",
        WeaponName::P2000 => "P2000",
        WeaponName::IncendiaryGrenade => "Incendiary Grenade",
        WeaponName::KnifeCT => "Knife",
        WeaponName::KnifeT => "Knife",
        WeaponName::KnifeBayonet => "Bayonet",
        WeaponName::KnifeBowie => "Bowie Knife",
        WeaponName::KnifeButterfly => "Butterfly Knife",
        WeaponName::KnifeClassic => "Classic Knife",
        WeaponName::KnifeFalchion => "Falchion Knife",
        WeaponName::KnifeFlip => "Flip Knife",
        WeaponName::KnifeGut => "Gut Knife",
        WeaponName::KnifeHuntsman => "Huntsman Knife",
        WeaponName::KnifeKarambit => "Karambit",
        WeaponName::KnifeKukri => "Kukri Knife",
        WeaponName::KnifeM9Bayonet => "M9 Bayonet",
        WeaponName::KnifeNavaja => "Navaja Knife",
        WeaponName::KnifeNomad => "Nomad Knife",
        WeaponName::KnifeParacord => "Paracord Knife",
        WeaponName::KnifeShadowDaggers => "Shadow Daggers",
        WeaponName::KnifeSkeleton => "Skeleton Knife",
        WeaponName::KnifeStiletto => "Stiletto Knife",
        WeaponName::KnifeSurvival => "Survival Knife",
        WeaponName::KnifeTalon => "Talon Knife",
        WeaponName::KnifeUrsus => "Ursus Knife",
        WeaponName::M249 => "M249",
        WeaponName::M4A4 => "M4A4",
        WeaponName::M4A1S => "M4A1-S",
        WeaponName::MAC10 => "MAC-10",
        WeaponName::MAG7 => "MAG-7",
        WeaponName::Molotov => "Molotov",
        WeaponName::MP5SD => "MP5-SD",
        WeaponName::MP7 => "MP7",
        WeaponName::MP9 => "MP9",
        WeaponName::Negev => "Negev",
        WeaponName::Nova => "Nova",
        WeaponName::P250 => "P250",
        WeaponName::P90 => "P90",
        WeaponName::Revolver => "R8 Revolver",
        WeaponName::SawedOff => "Sawed-Off",
        WeaponName::SCAR20 => "SCAR-20",
        WeaponName::SG556 => "SG 553",
        WeaponName::Spanner => "Spanner",
        WeaponName::Shield => "Riot Shield",
        WeaponName::SmokeGrenade => "Smoke Grenade",
        WeaponName::Snowball => "Snowball",
        WeaponName::SSG08 => "SSG 08",
        WeaponName::Tablet => "Tablet",
        WeaponName::TAGrenade => "TA Grenade",
        WeaponName::Zeus27 => "Zeus x27",
        WeaponName::Tripwirefire => "Tripwire Fire",
        WeaponName::TEC9 => "Tec-9",
        WeaponName::UMP45 => "UMP-45",
        WeaponName::USPS => "USP-S",
        WeaponName::XM1014 => "XM1014",
        WeaponName::RepulsorDevice => "Repulsor Device",
    }
}

fn same_team(left: &TeamClass, right: &TeamClass) -> bool {
    matches!(
        (left, right),
        (TeamClass::CT, TeamClass::CT) | (TeamClass::T, TeamClass::T)
    )
}

fn team_info_for<'a>(team: &TeamClass, ct: &'a TeamInfo, t: &'a TeamInfo) -> &'a TeamInfo {
    match team {
        TeamClass::CT => ct,
        TeamClass::T => t,
    }
}

fn opponent_team_display_name(team: Option<&TeamClass>) -> Option<String> {
    match team {
        Some(TeamClass::CT) => Some("恐怖分子".to_string()),
        Some(TeamClass::T) => Some("反恐精英".to_string()),
        _ => None,
    }
}

#[derive(Error, Debug)]
pub enum ApiError {}

#[derive(Error, Debug)]
enum GsiBodyError {
    #[error("invalid GSI JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("missing or invalid GSI auth token")]
    Unauthorized,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    }
}
