use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gsi_cs2::map::Mode;
use tokio::time::sleep;

use super::logging::{local_state_dir, service_log};
use super::steam::detect_counter_strike_roots;
use crate::economy::rules::EconomyVersion;
use crate::gsi::resolve_crossfire_streak_count;
use crate::soundpack::sound::play_audio;
use crate::state::{AppState, CrossfireStreakMode, EventChannel, KillEvent};

const POLL_INTERVAL: Duration = Duration::from_millis(50);
const DISCOVERY_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct LegacyPov {
    pub name: String,
    pub team: u8,
    pub enabled: bool,
    pub(crate) scope: Option<crate::gsi::targets::Scope>,
    // A server tick plus both userids survives different log prefixes and
    // mirrored reads. Different victims on the same tick are independent.
    recent_deaths: std::collections::VecDeque<(u32, u32, u32)>,
    pub evidence: super::cs2_local_bridge::LocalEvidence,
    last_control: Option<ControlStreak>,
}

// Only the last forwarded kill from this takeover may supply the baseline
// for a final DEATH that lands just after GSI ends the round.
struct ControlStreak {
    controller: u32,
    bot: u32,
    tick: u32,
    ordinal: u16,
    at: Instant,
    streak: u16,
    closed_at: Option<Instant>,
}

impl LegacyPov {
    pub(crate) fn close_control_streak(&mut self, last_kill: Option<Instant>) {
        if let Some(prev) = &mut self.last_control
            && Some(prev.at) == last_kill
        {
            prev.closed_at = Some(super::cs2_local_bridge::event_time());
        } else {
            self.last_control = None;
        }
    }

    pub(crate) fn clear_control_streak(&mut self) {
        self.last_control = None;
    }
}

// A positive player_death.penetrated is authoritative only on a firearm kill.
// Do not infer a penetration from damage, a blind kill, smoke or a weapon switch.
pub(crate) fn is_wallshot_weapon(weapon: &str) -> bool {
    let weapon = weapon.to_ascii_lowercase();
    matches!(weapon.strip_prefix("weapon_").unwrap_or(&weapon),
        "glock" | "usp_silencer" | "usp_silencer_off" | "hkp2000" | "elite" | "p250"
        | "tec9" | "fiveseven" | "cz75a" | "deagle" | "revolver"
        | "ak47" | "aug" | "famas" | "galilar" | "m4a1" | "m4a1_silencer"
        | "m4a1_silencer_off" | "sg556" | "awp" | "g3sg1" | "scar20" | "ssg08"
        | "bizon" | "mac10" | "mp5sd" | "mp7" | "mp9" | "p90" | "ump45"
        | "m249" | "mag7" | "negev" | "nova" | "sawedoff" | "xm1014")
}

fn confirmed_wallshot(weapon: &str, penetrated: Option<&str>) -> bool {
    penetrated.is_some_and(|s| s.parse::<i16>().is_ok_and(|n| n > 0))
        && is_wallshot_weapon(weapon)
}

// 0.4 sends ten positional fields. 0.5 appends one optional field to that
// same record; a missing or malformed count must not mark a normal kill.
fn parse_evidence(line: &str) -> Option<([&str; 10], bool)> {
    let (_, payload) = line.split_once(": KC4|")?;
    let parts: Vec<_> = payload.split('|').collect();
    let (fields, penetrated) = match parts.len() {
        10 => (&parts[..], None),
        11 => (&parts[..10], Some(parts[10].strip_prefix("penetrated=")?)),
        _ => return None,
    };
    let result = fields[0] == "kill" && confirmed_wallshot(fields[5], penetrated);
    Some((fields.try_into().ok()?, result))
}

// Normal kills are hints only. Controlled deaths retain the independent
// forwarding path because GSI may never increment their counter.
async fn apply_evidence(app: &Arc<AppState>, line: &str) {
    let Some((fields, is_wallshot)) = parse_evidence(line) else { return };
    let [kind, auth, team, actor, count, weapon, hs, victim, controlled, tick] = &fields;
    let team = match *team { "2" => 2, "3" => 3, _ => return };
    let mut state = app.mutable.write().await;
    use crate::state::GsiGameVersion::CsgoLegacy;
    if state.last_effective_gsi_game_version != Some(CsgoLegacy)
        || !state.active_player.initialized || !state.legacy_pov.enabled
        || state.legacy_pov.team != team
        || unix_time_ms().saturating_sub(app.last_gsi_post_unix_ms.load(Ordering::Relaxed)) > 15000 {
        return;
    }
    let Some(id) = state.active_observed_player_id.clone() else { return };
    if matches!(*auth, "unknown" | "BOT" | "0") {
        if actor.is_empty() || state.legacy_pov.name != *actor { return; }
    } else if *auth != id { return; }
    match *kind {
        "kill" => {
            let Ok(n) = count.parse::<u16>() else { return };
            if n == 0 || weapon.is_empty() || matches!(*weapon, "world" | "worldspawn") { return; }
            // Only the server's simulation tick identifies simultaneous deaths.
            // Malformed or old records still carry their ordinary single-kill hint.
            let tick = tick.parse::<u32>().ok().filter(|n| *n != 0 && matches!(*hs, "0" | "1"));
            state.legacy_pov.evidence.hint_with_tick(&id, Some(n), *hs == "1", weapon, is_wallshot, tick);
            crate::diagnostics::bridge("hint", n, weapon, *hs == "1", false, is_wallshot);
            state.targets.record(CsgoLegacy, &id, team, n, *hs == "1", victim, Instant::now());
        }
        "bomb_plant" if team == 2 => (),
        "bomb_defuse" if team == 3 => (),
        _ => return,
    }
    if *kind == "kill" || (*controlled == "1" && !app.controlled_bot_effects_enabled.load(Ordering::Relaxed))
        || !state.legacy_pov.evidence.claim(&id, kind) { return; }
    let Some(mode) = state.last_game_mode.as_ref() else { return };
    let event = crate::gsi::objective_event(kind, id, actor.to_string(), mode,
        EconomyVersion::CsgoLegacy, state.active_player.current_round, state.active_player.money_epoch);
    crate::diagnostics::bridge(kind, 0, "", false, false, false);
    drop(state);
    crate::gsi::publish_objective(app, event).await;
}

#[derive(Default)]
struct TailState {
    offset: u64,
    pending: Vec<u8>,
    initialized: bool,
}

#[derive(Debug, Eq, PartialEq)]
struct ControlledDeath {
    count: u16,
    enemies_alive_after: u16,
    attacker_user_id: String,
    attacker_name: String,
    source: ControlSource,
    victim_name: String,
    weapon: String,
    headshot: bool,
    is_wallshot: bool,
}

#[derive(Default, Debug, Eq, PartialEq)]
struct ControlSource {
    key: Option<(u32, u32, u32)>,
    bot_uid: Option<u32>,
    round_ordinal: Option<u16>,
    auth: Option<String>,
    team: Option<u8>,
    unique: Option<bool>,
    bot_auth: Option<String>,
    bot_name: Option<String>,
    bot_unique: bool,
    posthumous: bool,
}

// Duplicate log observations must match the entire SourceMod line, including
// timestamp, victim, controller and controlled_count. Never debounce by time alone.
pub(super) fn first_observation(recent: &mut HashMap<String, Instant>, line: &str, now: Instant) -> bool {
    recent.retain(|_, seen| now.saturating_duration_since(*seen) < Duration::from_millis(750));
    if recent.contains_key(line) { return false; }
    recent.insert(line.to_owned(), now);
    true
}

#[cfg(test)]
pub(crate) async fn simulate_log(app: Arc<AppState>, lines: &[&str]) {
    let mut recent = HashMap::new();
    process_lines(&app, &mut recent, lines.iter().copied()).await;
}

// A single file read is the batching boundary. Never delay the last kill
// to wait for another tick, or combine independent enemy/POV records.
async fn process_lines<'a>(app: &Arc<AppState>, recent: &mut HashMap<String, Instant>, lines: impl Iterator<Item=&'a str>) {
    let mut pending = None;
    for line in lines {
        if let Some(death) = parse_controlled_death(line) {
            if !first_observation(recent, line, Instant::now()) { continue; }
            app.legacy_bridge_events.fetch_add(1, Ordering::Relaxed);
            let Some(mut next) = controlled_event(app, &death).await else { continue };
            if let Some((prev, event)) = pending.take() {
                if app.crossfire_mode_active.load(Ordering::Relaxed) && same_burst(&prev, &death)
                    && same_scope(&event, &next)
                {
                    next.money_reward = next.money_reward.saturating_add(event.money_reward);
                    // Preserve the actual penetration victim's flags, not an
                    // invented wall headshot from two separate victims.
                    if event.is_wallshot && (!next.is_wallshot || !next.is_headshot) {
                        next.is_wallshot = true;
                        next.is_headshot = event.is_headshot;
                    }
                } else {
                    publish_controlled(app.clone(), event).await;
                }
            }
            pending = Some((death, next));
            continue;
        }
        if let Some((_, event)) = pending.take() { publish_controlled(app.clone(), event).await; }
        if line.contains(": KC4|") {
            if first_observation(recent, line, Instant::now()) { apply_evidence(app, line).await; }
            continue;
        }
        if let Some((id, team, count, hs, name)) = parse_target(line) {
            app.mutable.write().await.targets.record(
                crate::state::GsiGameVersion::CsgoLegacy, id, team, count, hs, name, Instant::now());
        }
    }
    if let Some((_, event)) = pending { publish_controlled(app.clone(), event).await; }
}

fn same_scope(a: &KillEvent, b: &KillEvent) -> bool {
    a.round_number == b.round_number && a.money_epoch == b.money_epoch
        && a.steamid == b.steamid && a.player_name == b.player_name
}

fn same_burst(a: &ControlledDeath, b: &ControlledDeath) -> bool {
    let (Some((t,u,v)), Some((tick,uid,victim))) = (a.source.key, b.source.key) else {return false};
    t != 0 && t == tick && u == uid && v != victim && a.weapon == b.weapon
        && a.source.bot_uid.is_some() && a.source.bot_uid == b.source.bot_uid
        && a.source.posthumous == b.source.posthumous && a.source.team == b.source.team
        && a.count.checked_add(1) == Some(b.count) && a.enemies_alive_after > 0
        && (is_damaging_grenade(&b.weapon) || b.is_wallshot)
}

pub async fn watch_legacy_bridge_logs(app_state: Arc<AppState>) {
    let mut recent = HashMap::new();
    let mut tails = HashMap::<PathBuf, TailState>::new();
    // Standalone Legacy clients need not be registered as Steam app 730.
    let legacy_roots: Vec<_> = super::steam::cfg_installations().into_iter()
        .filter_map(|(root, game)| (game == crate::state::GsiGameVersion::CsgoLegacy).then_some(root))
        .collect();
    let mut last_discovery = Instant::now() - DISCOVERY_INTERVAL;

    loop {
        if last_discovery.elapsed() >= DISCOVERY_INTERVAL {
            discover_bridge_logs(&mut tails, &legacy_roots);
            last_discovery = Instant::now();
        }

        let mut found = false;
        for (path, tail) in &mut tails {
            let Ok(metadata) = fs::metadata(path) else {
                if !path.exists() { *tail = TailState::default(); }
                continue;
            };
            if !metadata.is_file() { continue; }
            found = true;
            if !tail.initialized {
                // Initial discovery skips existing history. A file created after
                // discovery may already contain the first takeover.
                tail.initialized = true;
                service_log(&format!(
                    "Legacy controlled-bot bridge connected: {}",
                    path.display()
                ));
            }

            if metadata.len() == tail.offset { continue; }
            let lines = read_appended_lines(path, tail);
            if lines.iter().any(|line| line.contains("DEATH|") || line.contains("BOT_TAKEOVER|")
                || line.contains("READY|") || line.contains(": KC4|") || parse_target(line).is_some()) {
                app_state
                    .last_legacy_bridge_activity_unix_ms
                    .store(unix_time_ms(), Ordering::Relaxed);
            }
            process_lines(&app_state, &mut recent, lines.iter().map(String::as_str)).await;
        }

        app_state.legacy_bridge_connected.store(found, Ordering::Relaxed);
        sleep(POLL_INTERVAL).await;
    }
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn discover_bridge_logs(tails: &mut HashMap<PathBuf, TailState>, legacy_roots: &[PathBuf]) {
    let mut roots = detect_counter_strike_roots();
    roots.extend_from_slice(legacy_roots);
    roots.extend(configured_legacy_server_roots());
    for root in roots {
        if root.join("game").join("csgo").is_dir() {
            continue;
        }

        let path = root
            .join("csgo")
            .join("addons")
            .join("sourcemod")
            .join("logs")
            .join("killconfirm_bridge.log");
        if tails.contains_key(&path) {
            continue;
        }

        let metadata = fs::metadata(&path).ok();
        let initialized = metadata.is_some();
        let offset = metadata.map(|metadata| metadata.len()).unwrap_or(0);
        if initialized {
            service_log(&format!(
                "Legacy controlled-bot bridge connected: {}",
                path.display()
            ));
        } else {
            service_log(&format!(
                "Legacy controlled-bot bridge waiting for server log: {}",
                path.display()
            ));
        }
        tails.insert(
            path,
            TailState {
                offset,
                pending: Vec::new(),
                initialized,
            },
        );
    }
}

fn configured_legacy_server_roots() -> Vec<PathBuf> {
    let mut config_paths = vec![local_state_dir().join("legacy-bridge-servers.txt")];
    if let Ok(executable) = std::env::current_exe()
        && let Some(parent) = executable.parent()
    {
        config_paths.push(parent.join("legacy-bridge-servers.txt"));
    }

    let mut roots = Vec::new();
    for config_path in config_paths {
        let Ok(contents) = fs::read_to_string(config_path) else {
            continue;
        };
        for line in contents.lines() {
            let value = line.trim().trim_matches('"');
            if value.is_empty() || value.starts_with('#') {
                continue;
            }
            if let Some(root) = resolve_legacy_server_root(Path::new(value))
                && !roots.iter().any(|existing: &PathBuf| {
                    existing
                        .to_string_lossy()
                        .eq_ignore_ascii_case(&root.to_string_lossy())
                })
            {
                roots.push(root);
            }
        }
    }
    roots
}

fn resolve_legacy_server_root(configured_path: &Path) -> Option<PathBuf> {
    [
        configured_path.to_path_buf(),
        configured_path.join("server"),
    ]
    .into_iter()
    .find(|root| {
        root.join("srcds.exe").is_file()
            && root.join("csgo").join("addons").join("sourcemod").is_dir()
    })
}

fn read_appended_lines(path: &Path, tail: &mut TailState) -> Vec<String> {
    let Ok(length) = fs::metadata(path).map(|metadata| metadata.len()) else {
        return Vec::new();
    };
    if length < tail.offset {
        tail.offset = 0;
        tail.pending.clear();
    }
    if length == tail.offset {
        return Vec::new();
    }

    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    if file.seek(SeekFrom::Start(tail.offset)).is_err() {
        return Vec::new();
    }

    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    tail.offset += bytes.len() as u64;
    super::append_log_lines(&mut tail.pending, &bytes)
}

pub(crate) fn parse_target(line: &str) -> Option<(&str, u8, u16, bool, &str)> {
    let payload = line.split_once(": TARGET|")?.1;
    let mut fields = payload.split('|');
    let id = fields.next()?;
    let team = match fields.next()? { "2" => 2, "3" => 3, _ => return None };
    let count = fields.next()?.parse().ok()?;
    let headshot = match fields.next()? { "0" => false, "1" => true, _ => return None };
    let name = crate::gsi::targets::clean(fields.next()?)?;
    if fields.next().is_some() || count == 0 || id.parse::<u64>().ok()? == 0 { return None; }
    Some((id, team, count, headshot, name))
}

fn parse_controlled_death(line: &str) -> Option<ControlledDeath> {
    let payload = line.split_once("DEATH|")?.1;
    let fields = payload
        .split('|')
        .filter_map(|field| field.split_once('='))
        .collect::<HashMap<_, _>>();
    if fields.get("controlled") != Some(&"1")
        || fields.get("victim_uid").is_some_and(|id| Some(id) == fields.get("attacker_uid"))
        || matches!(*fields.get("weapon")?, "" | "world" | "worldspawn") {
        return None;
    }

    let key = if let Some(tick) = fields.get("tick") {
        // Reject truncated 0.6 identity records rather than falling back
        // to the less precise pre-0.6 name check.
        fields.get("attacker_team")?;
        fields.get("attacker_auth")?;
        fields.get("attacker_unique")?;
        fields.get("bot_unique")?;
        Some((tick.parse().ok()?, fields.get("attacker_uid")?.parse().ok()?,
            fields.get("victim_uid")?.parse().ok()?))
    } else { None };
    if fields.get("posthumous") == Some(&"1") && key.is_none() { return None; }
    Some(ControlledDeath {
        count: fields.get("controlled_count")?.parse().ok()?,
        enemies_alive_after: fields.get("enemies_alive_after")?.parse().ok()?,
        attacker_user_id: fields.get("attacker_uid")?.to_string(),
        attacker_name: fields.get("attacker_name")?.to_string(),
        source: ControlSource {
            key,
            bot_uid: key.and_then(|_| fields.get("controlled_bot_uid")?.parse().ok()).filter(|n| *n > 0),
            round_ordinal: fields.get("round_ordinal").and_then(|v| v.parse().ok()).filter(|v| *v != 0),
            auth: fields.get("attacker_auth").map(|v| v.to_string()),
            team: match fields.get("attacker_team").copied() {
                Some("2") => Some(2),
                Some("3") => Some(3),
                None => None,
                _ => return None,
            },
            unique: fields.get("attacker_unique").map(|v| *v == "1"),
            bot_auth: fields.get("controlled_bot_auth").map(|v| v.to_string()),
            bot_name: fields.get("controlled_bot_name").map(|v| v.to_string()),
            bot_unique: fields.get("bot_unique") == Some(&"1"),
            posthumous: fields.get("posthumous") == Some(&"1"),
        },
        victim_name: crate::gsi::targets::clean(fields.get("victim_name").copied().unwrap_or(""))
            .filter(|name| *name != "none")
            .unwrap_or(match fields.get("attacker_team").copied() {
                Some("2") => "反恐精英",
                Some("3") => "恐怖分子",
                _ => "敌方玩家",
            }).to_owned(),
        weapon: fields.get("weapon")?.to_ascii_lowercase(),
        headshot: fields.get("headshot") == Some(&"1"),
        is_wallshot: confirmed_wallshot(fields.get("weapon")?, fields.get("penetrated").copied()),
    })
}

const CONFIRM_WINDOW: Duration = Duration::from_millis(750);
const LATE_CONFIRM: Duration = Duration::from_secs(2);

pub(crate) struct PendingControlKill {
    at: Instant,
    scope: crate::gsi::targets::Scope,
    pub(crate) ordinal: u16,
    headshot: bool,
}

// A controller's count starts over on each takeover, unlike round_kills.
// Assign the next unclaimed GSI ordinal inside this POV, not the server count.
fn record_bridge_kill(state: &mut crate::state::Mutable, now: Instant, headshot: bool) {
    let Some(scope) = state.legacy_pov.scope.as_ref() else { return };
    let base = state.active_player.ply_kills;
    let queue = &mut state.legacy_pending_kills;
    queue.retain(|k| &k.scope == scope && k.ordinal > base
        && now.saturating_duration_since(k.at) <= LATE_CONFIRM);
    let ordinal = queue.back().map_or(base, |k| k.ordinal).saturating_add(1);
    if queue.len() >= 64 { queue.pop_front(); }
    queue.push_back(PendingControlKill { at: now, scope: scope.clone(), ordinal, headshot });
}

pub(crate) fn matching_kills(
    state: &crate::state::Mutable, scope: &crate::gsi::targets::Scope, now: Instant,
    current: u16, added_heads: u64,
) -> u16 {
    let base = state.active_player.ply_kills;
    let delta = current.saturating_sub(base);
    if delta == 0 || state.legacy_pending_kills.is_empty() { return 0; }
    let Some(id) = state.active_observed_player_id.as_deref() else { return 0 };
    // An ordinary KC4 record is independent evidence for a different victim.
    if delta == 1 && state.legacy_pov.evidence.has_exact_hint(id, current, added_heads > 0, now) {
        return 0;
    }
    let mut matched = 0;
    let mut heads = added_heads;
    let mut bodies = u64::from(delta).saturating_sub(added_heads);
    for k in &state.legacy_pending_kills {
        let age = now.saturating_duration_since(k.at);
        if &k.scope != scope || k.ordinal <= base || k.ordinal > current || age > LATE_CONFIRM {
            continue;
        }
        let budget = if k.headshot { &mut heads } else { &mut bodies };
        if *budget == 0 { continue; }
        // A late match requires an unambiguous, consecutive confirmation.
        if age > CONFIRM_WINDOW && k.ordinal != base + matched + 1 { continue; }
        *budget -= 1;
        matched += 1;
    }
    matched
}

fn matches_pov(state: &crate::state::Mutable, death: &ControlledDeath) -> bool {
    let Some(id) = state.active_observed_player_id.as_deref() else { return false };
    let pov = &state.legacy_pov;
    let src = &death.source;
    if state.last_effective_gsi_game_version != Some(crate::state::GsiGameVersion::CsgoLegacy)
        || !state.active_player.initialized || !pov.enabled || state.replay_pov
        || src.team.is_some_and(|team| team != pov.team)
        || (src.posthumous && !is_damaging_grenade(&death.weapon)) {
        return false;
    }
    let same_name = |name: &str| !name.is_empty() && name != "none"
        && pov.name.replace('|', "/").replace(['\r','\n'], " ") == name;
    let matches = |auth: Option<&str>, name: &str, unique: bool| match auth {
        Some("unknown" | "BOT" | "0") | None => unique && same_name(name),
        Some(auth) => auth == id && auth.parse::<u64>().is_ok_and(|value| value != 0),
    };
    if matches(src.auth.as_deref(), &death.attacker_name, src.unique != Some(false)) {
        return true;
    }
    // Some Mod servers keep the controlled bot as the observed entity.
    !state.local_pov && src.bot_name.as_deref().is_some_and(|name|
        matches(src.bot_auth.as_deref(), name, src.bot_unique))
}

async fn controlled_event(app_state: &AppState, death: &ControlledDeath) -> Option<KillEvent> {
    // Validate and claim under the same lock: a POV switch cannot redirect
    // a previously validated kill into a different player's de-dup queue.
    let mut mutable = app_state.mutable.write().await;
    if !matches_pov(&mutable, death)
        || unix_time_ms().saturating_sub(app_state.last_gsi_post_unix_ms.load(Ordering::Relaxed)) > 20000 {
        return None;
    }
    if let Some(key) = death.source.key {
        let recent = &mut mutable.legacy_pov.recent_deaths;
        if recent.contains(&key) { return None; }
        if recent.len() >= 64 { recent.pop_front(); }
        recent.push_back(key);
        if let Some(n) = death.source.round_ordinal
            && mutable.legacy_pov.evidence.confirm_control_gsi(super::cs2_local_bridge::event_time(), n, death.headshot)
        {
            return None;
        }
    }
    let controlled_bot_effects_enabled = app_state
        .controlled_bot_effects_enabled
        .load(Ordering::Relaxed);
    let is_knife = is_knife_classname(&death.weapon);
    let is_last = death.enemies_alive_after == 0;
    let crossfire_mode_active = app_state.crossfire_mode_active.load(Ordering::Relaxed);
    let shared_mode_active = app_state.shared_streak_mode_active.load(Ordering::Relaxed);
    let streak_mode_active = crossfire_mode_active || shared_mode_active;
    let streak_mode = CrossfireStreakMode::from_u8(if shared_mode_active {
        app_state.shared_streak_mode.load(Ordering::Relaxed)
    } else {
        app_state.crossfire_streak_mode.load(Ordering::Relaxed)
    });
    let streak_window_ms = if shared_mode_active {
        app_state.shared_streak_window_ms.load(Ordering::Relaxed)
    } else {
        app_state.crossfire_streak_window_ms.load(Ordering::Relaxed)
    };
    let now = super::cs2_local_bridge::event_time();
    record_bridge_kill(&mut mutable, now, death.headshot);
    if !controlled_bot_effects_enabled {
        mutable.active_player.has_first_kill_in_round = true;
        drop(mutable);
        service_log("Legacy controlled-bot effect suppressed by settings");
        return None;
    }
    let (round_number, money_epoch, kill_count, mode, is_first) = {
        crate::diagnostics::bridge("controlled", death.count, &death.weapon, death.headshot, is_last, death.is_wallshot);
        // An over frame can already have reset active_player. Only borrow
        // a closed streak for the next verified victim, once, after dedup.
        let closing = mutable.legacy_pov.last_control.take().filter(|prev| {
            is_last && !death.source.posthumous
                && mutable.active_player.last_round_phase == Some(crate::state::TrackedRoundPhase::Over)
                && prev.closed_at.is_some_and(|end|
                    now.saturating_duration_since(end) < crate::gsi::FINAL_FRAME_GRACE)
                && prev.ordinal.checked_add(1) == Some(death.count)
                && death.source.bot_uid == Some(prev.bot)
                && death.source.key.is_some_and(|(tick, uid, _)| uid == prev.controller && tick >= prev.tick)
        });
        let (base, last) = closing.as_ref().map_or(
            (mutable.active_player.crossfire_streak_kills, mutable.active_player.last_crossfire_kill_at),
            |prev| (prev.streak, Some(prev.at)),
        );
        let elapsed = last.map(|previous| now.saturating_duration_since(previous));
        let streak_count = resolve_crossfire_streak_count(
            base,
            elapsed,
            streak_mode,
            streak_window_ms,
            death.count == 1,
            1,
        );
        if closing.is_none() {
            mutable.active_player.crossfire_streak_kills = streak_count;
            mutable.active_player.last_crossfire_kill_at = Some(now);
        }
        if !is_last && !death.source.posthumous
            && let (Some((tick, controller, _)), Some(bot)) = (death.source.key, death.source.bot_uid)
        {
            mutable.legacy_pov.last_control = Some(ControlStreak {
                controller, bot, tick, ordinal: death.count, at: now, streak: streak_count, closed_at: None,
            });
        }
        let is_first = death.count == 1 && !is_last && !mutable.active_player.has_first_kill_in_round;
        mutable.active_player.has_first_kill_in_round = true;
        (
            mutable.active_player.current_round,
            mutable.active_player.money_epoch,
            if streak_mode_active {
                streak_count
            } else {
                death.count.max(1)
            },
            mutable.last_game_mode.clone(),
            is_first,
        )
    };
    drop(mutable);
    let event = KillEvent {
        event_channel: EventChannel::Combat,
        kill_count,
        is_headshot: death.headshot,
        is_wallshot: death.is_wallshot,
        is_knife_kill: is_knife,
        is_grenade_kill: is_damaging_grenade(&death.weapon),
        is_first_kill: is_first,
        is_last_kill: is_last,
        is_assist: false,
        play_main_animation: true,
        animation_key: None,
        event_kind: Some("kill".to_string()),
        weapon_badge_key: weapon_badge_key(&death.weapon).map(str::to_string),
        weapon_name: Some(weapon_display_name(&death.weapon)),
        money_reward: weapon_money_reward_for(
            &death.weapon,
            mode.as_ref(),
            EconomyVersion::CsgoLegacy,
        ),
        round_number,
        money_epoch,
        player_name: death.attacker_name.clone(),
        target_name: Some(death.victim_name.clone()),
        steamid: format!("legacy-userid:{}", death.attacker_user_id),
    };

    Some(event)
}

async fn publish_controlled(app_state: Arc<AppState>, event: KillEvent) {
    service_log(&format!(
        "Legacy controlled-bot kill forwarded: count={} weapon={} headshot={} last={} wallshot={}",
        event.kill_count, event.weapon_name.as_deref().unwrap_or(""), event.is_headshot, event.is_last_kill, event.is_wallshot
    ));
    app_state.events.publish(event.clone()).await;
    if let Err(error) = play_audio(
        app_state,
        event.kill_count,
        event.is_headshot,
        event.is_first_kill,
        event.is_knife_kill,
        event.is_grenade_kill,
        event.is_last_kill,
        false,
        event.money_reward,
        event.event_kind,
        event.event_channel,
        true,
    )
    .await
    {
        service_log(&format!(
            "failed to play Legacy controlled-bot kill audio: {error}"
        ));
    }
}

pub(crate) fn is_knife_classname(weapon: &str) -> bool {
    weapon.contains("knife") || weapon.contains("bayonet")
}

pub(crate) fn is_damaging_grenade(weapon: &str) -> bool {
    let name = weapon.strip_prefix("weapon_").unwrap_or(weapon);
    matches!(
        name.strip_suffix("_projectile").unwrap_or(name),
        "hegrenade" | "frag_grenade" | "molotov" | "incgrenade" | "inferno" | "firebomb"
            | "fire_grenade" | "flashbang" | "smokegrenade" | "decoy" | "tagrenade"
            | "snowball" | "bumpmine"
    )
}

pub(crate) fn weapon_badge_key(weapon: &str) -> Option<&'static str> {
    if is_damaging_grenade(weapon) {
        return Some("grenade");
    }
    if is_knife_classname(weapon) {
        return Some("knife");
    }
    match weapon {
        "ak47" | "aug" | "famas" | "galilar" | "m4a1" | "m4a1_silencer" | "sg556" => {
            Some("assault")
        }
        "awp" | "g3sg1" | "scar20" | "ssg08" => Some("sniper"),
        "bizon" | "mac10" | "mp5sd" | "mp7" | "mp9" | "p90" | "ump45" => Some("scout"),
        "m249" | "mag7" | "negev" | "nova" | "sawedoff" | "xm1014" => Some("elite"),
        _ => None,
    }
}

pub(crate) fn weapon_money_reward_for(
    weapon: &str,
    mode: Option<&Mode>,
    economy: EconomyVersion,
) -> u16 {
    let multiplier = match mode {
        Some(Mode::Casual) => 1,
        Some(Mode::Competitive | Mode::Wingman) | None => 2,
        _ => 0,
    };
    if is_knife_classname(weapon) {
        return 750 * multiplier;
    }
    let competitive_reward = match weapon {
        "mag7" | "nova" | "sawedoff" => 900,
        "xm1014" if matches!(economy, EconomyVersion::CsgoLegacy) => 900,
        "xm1014" | "bizon" | "mac10" | "mp5sd" | "mp7" | "mp9" | "ump45" => 600,
        "awp" => 100,
        "taser" if matches!(economy, EconomyVersion::CsgoLegacy) => 0,
        "taser" => 100,
        "cz75a" if matches!(economy, EconomyVersion::CsgoLegacy) => 100,
        _ => 300,
    };
    competitive_reward / 2 * multiplier
}

pub(crate) fn weapon_display_name(weapon: &str) -> String {
    match weapon {
        "ak47" => "AK-47",
        "m4a1" => "M4A4",
        "m4a1_silencer" => "M4A1-S",
        "deagle" => "Desert Eagle",
        "elite" => "Dual Berettas",
        "galilar" => "Galil AR",
        "hkp2000" => "P2000",
        "revolver" => "R8 Revolver",
        "sawedoff" => "Sawed-Off",
        "sg556" => "SG 553",
        "ssg08" => "SSG 08",
        "taser" => "Zeus x27",
        "tec9" => "Tec-9",
        "ump45" => "UMP-45",
        "usp_silencer" => "USP-S",
        value if is_knife_classname(value) => return knife_display_name(value),
        value => return value.to_ascii_uppercase(),
    }
    .to_string()
}

fn knife_display_name(weapon: &str) -> String {
    let name = weapon.strip_prefix("knife_").unwrap_or(weapon);
    match name {
        "bayonet" => "Bayonet",
        "butterfly" => "Butterfly Knife",
        "falchion" => "Falchion Knife",
        "flip" => "Flip Knife",
        "gut" => "Gut Knife",
        "karambit" => "Karambit",
        "m9_bayonet" => "M9 Bayonet",
        "push" => "Shadow Daggers",
        "survival_bowie" => "Bowie Knife",
        "tactical" => "Huntsman Knife",
        _ => "Knife",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::{
        ControlledDeath, TailState, is_knife_classname, parse_controlled_death,
        read_appended_lines, weapon_badge_key, weapon_display_name, weapon_money_reward_for,
    };
    use crate::economy::rules::EconomyVersion;
    use std::fs;

    #[test]
    fn mirrored_events_are_deduplicated_without_dropping_fast_kills() {
        let mut recent = super::HashMap::new();
        let now = super::Instant::now();
        let line = "DEATH|controlled_count=1|victim_uid=24";
        assert!(super::first_observation(&mut recent, line, now));
        assert!(!super::first_observation(&mut recent, line, now));
        assert!(super::first_observation(&mut recent, "DEATH|controlled_count=2|victim_uid=25", now));
        assert!(super::first_observation(&mut recent, line, now + super::Duration::from_secs(1)));
    }

    #[test]
    fn target_hint_is_not_a_controlled_kill() {
        let line = "L 08/11/2026 - 01:28:38: TARGET|76561197960265851|3|1|1|玩家甲";
        assert_eq!(super::parse_target(line), Some(("76561197960265851",3,1,true,"玩家甲")));
        assert!(super::parse_controlled_death(line).is_none());
        assert!(super::parse_target(&line.replace("76561197960265851", "BOT")).is_none());
        assert!(super::parse_target(&line.replace("玩家甲", "   ")).is_none());
    }

    #[test]
    fn kc4_wallshot_requires_explicit_firearm_evidence() {
        let old = "L 01:28:38: KC4|kill|BOT|3|B|2|deagle|1|Enemy|0|147";
        let (fields, flag) = super::parse_evidence(old).unwrap();
        assert!(!flag);
        let line = format!("{old}|penetrated=2");
        assert_eq!(super::parse_evidence(&line), Some((fields, true)));
        assert!(parse_controlled_death(&line).is_none());
        for count in ["", "0", "-1", "32768", "yes"] {
            let record = format!("{old}|penetrated={count}");
            assert!(!super::parse_evidence(&record).unwrap().1);
        }
        for name in ["knife", "weapon_knife_karambit", "hegrenade", "flashbang",
            "inferno", "taser", "planted_c4", "world", "unknown", ""] {
            assert!(!super::parse_evidence(&line.replace("deagle", name)).unwrap().1, "{name}");
        }
        for name in ["weapon_AWP", "ssg08", "weapon_p250", "m4a1_silencer",
            "usp_silencer_off", "mp5sd", "nova", "negev"] {
            assert!(super::parse_evidence(&line.replace("deagle", name)).unwrap().1, "{name}");
        }
        assert!(!super::parse_evidence(&line.replace("|kill|", "|bomb_plant|")).unwrap().1);
        assert!(super::parse_evidence(&format!("{line}|penetrated=1")).is_none());
        assert!(super::parse_evidence(&line.replace("penetrated", "thrusmoke")).is_none());
    }

    #[test]
    fn controlled_wallshot_keeps_headshot_count_and_one_event_per_victim() {
        let old = "L 01:28:38: DEATH|controlled=1|controlled_count=2|enemies_alive_after=0|attacker_uid=2|attacker_name=A|victim_uid=5|weapon=awp|headshot=1";
        let mut expected = parse_controlled_death(old).unwrap();
        assert!(expected.headshot && !expected.is_wallshot);
        expected.is_wallshot = true;
        let line = format!("{old}|penetrated=1");
        assert_eq!(parse_controlled_death(&line), Some(expected));
        for name in ["knife_bayonet", "weapon_incgrenade", "smokegrenade", "taser"] {
            assert!(!parse_controlled_death(&line.replace("awp", name)).unwrap().is_wallshot);
        }
        assert!(!parse_controlled_death(&format!("{old}|penetrated=0")).unwrap().is_wallshot);
        let now = super::Instant::now();
        let mut recent = super::HashMap::new();
        assert!(super::first_observation(&mut recent, &line, now));
        assert!(!super::first_observation(&mut recent, &line, now));
        assert!(super::first_observation(&mut recent, &line.replace("victim_uid=5", "victim_uid=6"), now));
    }

    #[test]
    fn parses_only_controlled_deaths_from_sourcemod_log_lines() {
        let line = "L 08/11/2026 - 01:28:38: DEATH|controlled=1|controlled_bot_uid=16|controlled_count=1|enemies_alive_after=3|attacker_uid=2|attacker_name=James_Hotten|victim_name=Vexite|weapon=m4a1_silencer|headshot=0";
        assert_eq!(
            parse_controlled_death(line),
            Some(ControlledDeath {
                count: 1,
                enemies_alive_after: 3,
                attacker_user_id: "2".to_string(),
                attacker_name: "James_Hotten".to_string(),
                source: Default::default(),
                victim_name: "Vexite".to_string(),
                weapon: "m4a1_silencer".to_string(),
                headshot: false,
                is_wallshot: false,
            })
        );
        assert!(parse_controlled_death(&line.replace("controlled=1", "controlled=0")).is_none());
        for name in ["inferno", "weapon_incgrenade", "molotov"] {
            let death = parse_controlled_death(&line.replace("m4a1_silencer", name)).unwrap();
            assert!(super::is_damaging_grenade(&death.weapon));
        }
    }

    #[test]
    fn controlled_grenade_kills_use_the_same_badge_as_gsi() {
        for weapon in ["hegrenade", "weapon_hegrenade", "inferno", "molotov", "incgrenade",
            "flashbang", "smokegrenade", "decoy", "tagrenade", "snowball", "bumpmine",
            "weapon_flashbang_projectile", "smokegrenade_projectile", "decoy_projectile"] {
            assert!(super::is_damaging_grenade(weapon));
            assert_eq!(weapon_badge_key(weapon), Some("grenade"));
        }
        for weapon in ["knife_t", "ak47", "planted_c4", "world"] {
            assert!(!super::is_damaging_grenade(weapon));
        }
    }

    #[test]
    fn maps_legacy_knives_and_common_weapon_rewards() {
        assert!(is_knife_classname("knife_karambit"));
        assert_eq!(weapon_badge_key("knife_butterfly"), Some("knife"));
        assert_eq!(weapon_display_name("knife_butterfly"), "Butterfly Knife");
        assert_eq!(
            weapon_money_reward_for(
                "knife_karambit",
                Some(&gsi_cs2::map::Mode::Competitive),
                EconomyVersion::CsgoLegacy,
            ),
            1500
        );
        assert_eq!(
            weapon_money_reward_for(
                "m4a1_silencer",
                Some(&gsi_cs2::map::Mode::Competitive),
                EconomyVersion::CsgoLegacy,
            ),
            300
        );
        assert_eq!(
            weapon_money_reward_for(
                "nova",
                Some(&gsi_cs2::map::Mode::Casual),
                EconomyVersion::CsgoLegacy,
            ),
            450
        );
        assert_eq!(
            weapon_money_reward_for(
                "xm1014",
                Some(&gsi_cs2::map::Mode::Competitive),
                EconomyVersion::CsgoLegacy,
            ),
            900
        );
        assert_eq!(
            weapon_money_reward_for(
                "cz75a",
                Some(&gsi_cs2::map::Mode::Casual),
                EconomyVersion::CsgoLegacy,
            ),
            50
        );
        assert_eq!(
            weapon_money_reward_for(
                "taser",
                Some(&gsi_cs2::map::Mode::Competitive),
                EconomyVersion::CsgoLegacy,
            ),
            0
        );
        assert_eq!(
            weapon_money_reward_for(
                "xm1014",
                Some(&gsi_cs2::map::Mode::Competitive),
                EconomyVersion::Cs2,
            ),
            600
        );
        assert_eq!(
            weapon_money_reward_for(
                "cz75a",
                Some(&gsi_cs2::map::Mode::Competitive),
                EconomyVersion::Cs2,
            ),
            300
        );
        assert_eq!(
            weapon_money_reward_for(
                "taser",
                Some(&gsi_cs2::map::Mode::Competitive),
                EconomyVersion::Cs2,
            ),
            100
        );
    }

    #[test]
    fn tailer_does_not_replay_existing_lines() {
        let folder = std::env::temp_dir().join(format!(
            "killconfirm-legacy-bridge-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("bridge.log");
        fs::write(&path, "old\n").unwrap();
        let mut tail = TailState {
            offset: fs::metadata(&path).unwrap().len(),
            pending: Vec::new(),
            initialized: true,
        };
        assert!(read_appended_lines(&path, &mut tail).is_empty());
        use std::io::Write;
        writeln!(
            fs::OpenOptions::new().append(true).open(&path).unwrap(),
            "new"
        )
        .unwrap();
        assert_eq!(read_appended_lines(&path, &mut tail), vec!["new"]);
        let mut log = fs::OpenOptions::new().append(true).open(&path).unwrap();
        let data = "玩家\r\nnext\n".as_bytes();
        log.write_all(&data[..1]).unwrap();
        assert!(read_appended_lines(&path, &mut tail).is_empty());
        log.write_all(&data[1..]).unwrap();
        let result = read_appended_lines(&path, &mut tail);
        drop(log);
        fs::remove_dir_all(folder).unwrap();
        assert_eq!(result, ["玩家", "next"]);
    }

    #[test]
    fn resolves_a_dedicated_server_from_its_container_folder() {
        let folder = std::env::temp_dir().join(format!(
            "killconfirm-server-root-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let server = folder.join("server");
        fs::create_dir_all(server.join("csgo/addons/sourcemod")).unwrap();
        fs::write(server.join("srcds.exe"), []).unwrap();
        assert_eq!(super::resolve_legacy_server_root(&folder), Some(server));
        fs::remove_dir_all(folder).unwrap();
    }
}
