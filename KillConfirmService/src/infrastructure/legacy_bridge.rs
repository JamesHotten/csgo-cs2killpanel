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
    victim_name: String,
    weapon: String,
    headshot: bool,
}

// Duplicate log observations must match the entire SourceMod line, including
// timestamp, victim, controller and controlled_count. Never debounce by time alone.
fn first_observation(recent: &mut HashMap<String, Instant>, line: &str, now: Instant) -> bool {
    recent.retain(|_, seen| now.saturating_duration_since(*seen) < Duration::from_millis(750));
    if recent.contains_key(line) { return false; }
    recent.insert(line.to_owned(), now);
    true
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
                || line.contains("READY|") || parse_target(line).is_some()) {
                app_state
                    .last_legacy_bridge_activity_unix_ms
                    .store(unix_time_ms(), Ordering::Relaxed);
            }
            for line in lines {
                if let Some((id, team, count, hs, name)) = parse_target(&line) {
                    app_state.mutable.write().await.targets.record(
                        crate::state::GsiGameVersion::CsgoLegacy, id, team, count, hs, name, Instant::now());
                    continue;
                }
                if let Some(death) = parse_controlled_death(&line)
                    && first_observation(&mut recent, &line, Instant::now())
                {
                    app_state
                        .legacy_bridge_events
                        .fetch_add(1, Ordering::Relaxed);
                    emit_controlled_death(app_state.clone(), death).await;
                }
            }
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
    if fields.get("controlled") != Some(&"1") {
        return None;
    }

    Some(ControlledDeath {
        count: fields.get("controlled_count")?.parse().ok()?,
        enemies_alive_after: fields.get("enemies_alive_after")?.parse().ok()?,
        attacker_user_id: fields.get("attacker_uid")?.to_string(),
        attacker_name: fields.get("attacker_name")?.to_string(),
        victim_name: crate::gsi::targets::clean(fields.get("victim_name").copied().unwrap_or(""))
            .filter(|name| *name != "none")
            .unwrap_or(match fields.get("attacker_team").copied() {
                Some("2") => "反恐精英",
                Some("3") => "恐怖分子",
                _ => "敌方玩家",
            }).to_owned(),
        weapon: fields.get("weapon")?.to_ascii_lowercase(),
        headshot: fields.get("headshot") == Some(&"1"),
    })
}

const CONFIRM_WINDOW: Duration = Duration::from_millis(750);

pub(crate) fn pending_count(queue: &std::collections::VecDeque<Instant>, now: Instant) -> u16 {
    queue.iter().filter(|at| now.saturating_duration_since(**at) <= CONFIRM_WINDOW).count() as u16
}

pub(crate) fn confirm_kills(queue: &mut std::collections::VecDeque<Instant>, now: Instant, count: u16) {
    queue.retain(|at| now.saturating_duration_since(*at) <= CONFIRM_WINDOW);
    for _ in 0..count { queue.pop_front(); }
}

fn record_bridge_kill(queue: &mut std::collections::VecDeque<Instant>, now: Instant) {
    confirm_kills(queue, now, 0);
    if queue.len() >= 64 { queue.pop_front(); }
    queue.push_back(now);
}

async fn emit_controlled_death(app_state: Arc<AppState>, death: ControlledDeath) {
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
    let now = Instant::now();
    if !controlled_bot_effects_enabled {
        let mut mutable = app_state.mutable.write().await;
        record_bridge_kill(&mut mutable.legacy_pending_kills, now);
        mutable.active_player.has_first_kill_in_round = true;
        drop(mutable);
        service_log("Legacy controlled-bot effect suppressed by settings");
        return;
    }
    let (round_number, money_epoch, kill_count, mode) = {
        let mut mutable = app_state.mutable.write().await;
        let elapsed = mutable
            .active_player
            .last_crossfire_kill_at
            .map(|previous| now.saturating_duration_since(previous));
        let streak_count = resolve_crossfire_streak_count(
            mutable.active_player.crossfire_streak_kills,
            elapsed,
            streak_mode,
            streak_window_ms,
            death.count == 1,
            1,
        );
        mutable.active_player.crossfire_streak_kills = streak_count;
        mutable.active_player.last_crossfire_kill_at = Some(now);
        record_bridge_kill(&mut mutable.legacy_pending_kills, now);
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
        )
    };
    let event = KillEvent {
        event_channel: EventChannel::Combat,
        kill_count,
        is_headshot: death.headshot,
        is_knife_kill: is_knife,
        is_grenade_kill: is_damaging_grenade(&death.weapon),
        is_first_kill: death.count == 1 && !is_last,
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
        player_name: death.attacker_name,
        target_name: Some(death.victim_name),
        steamid: format!("legacy-userid:{}", death.attacker_user_id),
    };

    service_log(&format!(
        "Legacy controlled-bot kill forwarded: count={} weapon={} headshot={} last={}",
        event.kill_count, death.weapon, event.is_headshot, event.is_last_kill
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
    matches!(
        weapon.strip_prefix("weapon_").unwrap_or(weapon),
        "hegrenade" | "frag_grenade" | "molotov" | "incgrenade" | "inferno" | "firebomb" | "fire_grenade"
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
    fn one_takeover_event_cannot_suppress_two_rapid_gsi_kills() {
        let mut queue = Default::default();
        let now = super::Instant::now();
        super::record_bridge_kill(&mut queue, now);
        let confirmed = 2u16.min(super::pending_count(&queue, now));
        assert_eq!(2 - confirmed, 1);
        super::confirm_kills(&mut queue, now, confirmed);
        assert_eq!(super::pending_count(&queue, now), 0);
        super::record_bridge_kill(&mut queue, now);
        super::record_bridge_kill(&mut queue, now + super::Duration::from_millis(500));
        assert_eq!(super::pending_count(&queue, now + super::Duration::from_millis(751)), 1);
    }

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
    fn parses_only_controlled_deaths_from_sourcemod_log_lines() {
        let line = "L 08/11/2026 - 01:28:38: DEATH|controlled=1|controlled_bot_uid=16|controlled_count=1|enemies_alive_after=3|attacker_uid=2|attacker_name=James_Hotten|victim_name=Vexite|weapon=m4a1_silencer|headshot=0";
        assert_eq!(
            parse_controlled_death(line),
            Some(ControlledDeath {
                count: 1,
                enemies_alive_after: 3,
                attacker_user_id: "2".to_string(),
                attacker_name: "James_Hotten".to_string(),
                victim_name: "Vexite".to_string(),
                weapon: "m4a1_silencer".to_string(),
                headshot: false,
            })
        );
        assert!(parse_controlled_death(&line.replace("controlled=1", "controlled=0")).is_none());
    }

    #[test]
    fn controlled_grenade_kills_use_the_same_badge_as_gsi() {
        for weapon in ["hegrenade", "weapon_hegrenade", "inferno", "molotov", "incgrenade"] {
            assert!(super::is_damaging_grenade(weapon));
            assert_eq!(weapon_badge_key(weapon), Some("grenade"));
        }
        for weapon in ["knife_t", "ak47", "flashbang", "smokegrenade", "planted_c4"] {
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
