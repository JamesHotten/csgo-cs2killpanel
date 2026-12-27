use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::time::sleep;

use super::legacy_bridge::{
    is_damaging_grenade, is_knife_classname, weapon_badge_key, weapon_display_name,
    weapon_money_reward_for,
};
use super::logging::service_log;
use super::steam::detect_counter_strike_roots;
use crate::economy::rules::EconomyVersion;
use crate::gsi::resolve_crossfire_streak_count;
use crate::soundpack::sound::play_audio;
use crate::state::{AppState, CrossfireStreakMode, EventChannel, KillEvent, PendingLastKill};

const POLL_INTERVAL: Duration = Duration::from_millis(50);
const DISCOVERY_INTERVAL: Duration = Duration::from_millis(500);
const GSI_DEDUP_GRACE: Duration = Duration::from_millis(400);

// Allow the log watcher to see the last line even if GSI arrived first.
// Never hold the GSI request or wait indefinitely on a stalled audio device.
pub(crate) async fn wait_for_local_kill(pending: &std::sync::atomic::AtomicBool) {
    tokio::time::sleep(POLL_INTERVAL * 2).await;
    let _ = tokio::time::timeout(GSI_DEDUP_GRACE + POLL_INTERVAL * 3, async {
        while pending.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}
const STEAM64_INDIVIDUAL_BASE: u64 = 76_561_197_960_265_728;

#[derive(Default)]
struct TailState {
    offset: u64,
    pending: Vec<u8>,
    dead_players: HashSet<String>,
    round_counts: Option<HashMap<String, u16>>,
    last_candidate: Option<u64>,
    hot: Option<Instant>,
    bootstrap: bool,
}

impl TailState {
    fn log_ordinal(&mut self, line: &str, kill: Option<&ServerKill>) -> Option<u16> {
        if is_round_start_line(line) {
            self.round_counts = Some(HashMap::new());
        } else if is_round_end_line(line) || line.ends_with("Log file closed") {
            self.round_counts = None;
        }
        let kill = kill?;
        let counts = self.round_counts.as_mut()?;
        if !matches!((kill.attacker_team.as_str(), kill.victim_team.as_str()),
            ("TERRORIST", "CT") | ("CT", "TERRORIST")) { return None; }
        let count = counts.entry(kill.attacker_steamid.clone()).or_default();
        *count = count.saturating_add(1);
        Some(*count)
    }

    fn track_final_candidate(&mut self, line: &str, queue: &mut VecDeque<PendingServerKill>) {
        // Any later kill (including a BOT attacker rejected by parse_server_kill)
        // supersedes this file's candidate, never another server's queue entry.
        if line.contains("] killed \"")
            || is_round_start_line(line)
            || line.ends_with("Log file closed")
        {
            self.last_candidate = None;
        } else if is_round_end_line(line)
            && let Some(id) = self.last_candidate.take()
            && let Some(kill) = queue.iter_mut().rev().find(|p| p.id == id)
        {
            kill.is_last = true;
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ServerKill {
    attacker_steamid: String,
    attacker_name: String,
    attacker_team: String,
    victim_name: String,
    victim_team: String,
    weapon: String,
    headshot: bool,
}

struct PendingServerKill {
    id: u64,
    kill: ServerKill,
    observed_at: Instant,
    is_last: bool,
}

pub async fn watch_cs2_local_server_logs(app_state: Arc<AppState>) {
    let watcher_started = SystemTime::now();
    let mut tails = HashMap::<PathBuf, TailState>::new();
    let mut pending_kills = VecDeque::<PendingServerKill>::new();
    let mut last_discovery = Instant::now() - DISCOVERY_INTERVAL;

    loop {
        let discover = last_discovery.elapsed() >= DISCOVERY_INTERVAL;
        if discover {
            tails.retain(|path, _| path.is_file());
            discover_local_server_logs(&mut tails, watcher_started);
            app_state
                .cs2_local_bridge_connected
                .store(!tails.is_empty(), Ordering::Relaxed);
            last_discovery = Instant::now();
        }

        for (path, tail) in &mut tails {
            if !discover
                && !tail
                    .hot
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(300))
            {
                continue;
            }
            let lines = read_appended_lines(path, tail);
            if !lines.is_empty() {
                app_state
                    .last_cs2_local_bridge_activity_unix_ms
                    .store(unix_time_ms(), Ordering::Relaxed);
            }
            for line in lines {
                tail.track_final_candidate(&line, &mut pending_kills);
                let parsed = parse_server_kill(&line);
                let ordinal = tail.log_ordinal(&line, parsed.as_ref());
                if let Some(kill) = parsed {
                    if let Some(count) = ordinal {
                        app_state.mutable.write().await.targets.record(
                            crate::state::GsiGameVersion::Cs2, &kill.attacker_steamid,
                            if kill.attacker_team == "CT" { 3 } else { 2 },
                            count, kill.headshot, &kill.victim_name, Instant::now());
                    }
                    let attacker_was_dead = tail.dead_players.contains(&kill.attacker_steamid);
                    if kill.attacker_team != kill.victim_team
                        && is_missing_gsi_candidate(&app_state, &kill, attacker_was_dead).await
                    {
                        let observed_at = Instant::now();
                        let id = app_state
                            .cs2_local_bridge_events
                            .fetch_add(1, Ordering::Relaxed);
                        app_state
                            .cs2_local_kill_pending
                            .store(true, Ordering::Release);
                        tail.last_candidate = Some(id);
                        pending_kills.push_back(PendingServerKill {
                            id,
                            kill,
                            observed_at,
                            is_last: false,
                        });
                    }
                }

                update_dead_players(&line, &mut tail.dead_players);
            }
        }

        while pending_kills
            .front()
            .is_some_and(|pending| pending.observed_at.elapsed() >= GSI_DEDUP_GRACE)
        {
            if let Some(pending) = pending_kills.pop_front() {
                forward_missing_gsi_kill(app_state.clone(), pending).await;
                if pending_kills.is_empty() {
                    app_state
                        .cs2_local_kill_pending
                        .store(false, Ordering::Release);
                }
            }
        }

        sleep(POLL_INTERVAL).await;
    }
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn discover_local_server_logs(
    tails: &mut HashMap<PathBuf, TailState>,
    watcher_started: SystemTime,
) {
    for root in detect_counter_strike_roots() {
        let cs2_dir = root.join("game").join("csgo");
        if !cs2_dir.is_dir() {
            continue;
        }

        let log_dir = cs2_dir.join("killconfirm_logs");
        let Ok(entries) = fs::read_dir(log_dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("log")
                || tails.contains_key(&path)
            {
                continue;
            }

            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let created_after_start = metadata
                .created()
                .or_else(|_| metadata.modified())
                .map(|created| created >= watcher_started)
                .unwrap_or(false);
            let offset = if created_after_start {
                0
            } else {
                metadata.len()
            };
            let recent = metadata
                .modified()
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age < Duration::from_secs(300));
            tails.insert(
                path.clone(),
                TailState {
                    offset,
                    hot: (recent || created_after_start).then(Instant::now),
                    bootstrap: offset > 0,
                    ..Default::default()
                },
            );
        }
    }
}

fn read_appended_lines(path: &Path, tail: &mut TailState) -> Vec<String> {
    let Ok(length) = fs::metadata(path).map(|metadata| metadata.len()) else {
        return Vec::new();
    };
    if length < tail.offset {
        *tail = TailState {
            hot: Some(Instant::now()),
            ..Default::default()
        };
    }
    if length == tail.offset {
        return Vec::new();
    }
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    if tail.bootstrap {
        // Only the prefix present at startup is historical. Don't consume a new death twice.
        let prefix = std::io::BufReader::new((&mut file).take(tail.offset));
        for line in std::io::BufRead::lines(prefix).map_while(Result::ok) {
            tail.log_ordinal(&line, parse_server_kill(&line).as_ref());
            update_dead_players(&line, &mut tail.dead_players);
        }
        tail.bootstrap = false;
    }
    tail.hot = Some(Instant::now());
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

fn parse_server_kill(line: &str) -> Option<ServerKill> {
    let (_, payload) = line.split_once(": \"")?;
    let (attacker, remainder) = payload.split_once("\" [")?;
    let (_, remainder) = remainder.split_once("] killed \"")?;
    let (victim, remainder) = remainder.split_once("\" [")?;
    let (_, weapon_payload) = remainder.split_once("] with \"")?;
    let (weapon, suffix) = weapon_payload.split_once('"')?;

    let (attacker_name, _, attacker_steam, attacker_team) = parse_player_descriptor(attacker)?;
    let (victim_name, _, _, victim_team) = parse_player_descriptor(victim)?;
    let attacker_steamid = steam3_to_steam64(attacker_steam)?.to_string();

    Some(ServerKill {
        attacker_steamid,
        attacker_name: attacker_name.to_string(),
        attacker_team: attacker_team.to_string(),
        victim_name: victim_name.to_string(),
        victim_team: victim_team.to_string(),
        weapon: weapon.to_ascii_lowercase(),
        headshot: suffix.contains("(headshot)"),
    })
}

fn parse_player_descriptor(value: &str) -> Option<(&str, &str, &str, &str)> {
    let team_start = value.rfind("<")?;
    let team = value.get(team_start + 1..value.len().checked_sub(1)?)?;
    let before_team = value.get(..team_start)?;
    let steam_start = before_team.rfind("<")?;
    let steam = before_team.get(steam_start + 1..before_team.len().checked_sub(1)?)?;
    let before_steam = before_team.get(..steam_start)?;
    let user_start = before_steam.rfind('<')?;
    let user_id = before_steam.get(user_start + 1..before_steam.len().checked_sub(1)?)?;
    let name = before_steam.get(..user_start)?;
    Some((name, user_id, steam, team))
}

fn steam3_to_steam64(value: &str) -> Option<u64> {
    let account_id = value.strip_prefix("[U:1:")?.strip_suffix(']')?;
    STEAM64_INDIVIDUAL_BASE.checked_add(account_id.parse::<u64>().ok()?)
}

fn is_round_end_line(line: &str) -> bool {
    line.ends_with("World triggered \"Round_End\"")
}

fn is_round_start_line(line: &str) -> bool {
    line.ends_with("World triggered \"Round_Start\"")
}

fn logged_victim_steamid(line: &str) -> Option<String> {
    let (_, remainder) = line.split_once("] killed \"")?;
    let (victim, _) = remainder.split_once("\" [")?;
    let (_, _, steam, _) = parse_player_descriptor(victim)?;
    steam3_to_steam64(steam).map(|value| value.to_string())
}

fn logged_suicide_steamid(line: &str) -> Option<String> {
    if !line.contains(" committed suicide with \"") {
        return None;
    }
    let (_, payload) = line.split_once(": \"")?;
    let (player, _) = payload.split_once("\" [")?;
    let (_, _, steam, _) = parse_player_descriptor(player)?;
    steam3_to_steam64(steam).map(|value| value.to_string())
}

fn update_dead_players(line: &str, dead_players: &mut HashSet<String>) {
    if is_round_start_line(line) || line.ends_with("Log file closed") {
        dead_players.clear();
        return;
    }
    if let Some(steamid) = logged_victim_steamid(line).or_else(|| logged_suicide_steamid(line)) {
        dead_players.insert(steamid);
    }
}

async fn is_missing_gsi_candidate(
    app_state: &AppState,
    kill: &ServerKill,
    attacker_was_dead: bool,
) -> bool {
    let mutable = app_state.mutable.read().await;
    mutable.active_player.initialized
        && matches!(
            mutable.last_effective_gsi_game_version,
            Some(crate::state::GsiGameVersion::Cs2)
        )
        && mutable.active_observed_player_id.as_deref() == Some(kill.attacker_steamid.as_str())
        && attacker_was_dead
}

fn next_log_count(log_kills: u16, gsi_kills: u16) -> u16 {
    log_kills.max(gsi_kills).saturating_add(1)
}

async fn forward_missing_gsi_kill(app_state: Arc<AppState>, pending: PendingServerKill) {
    let controlled_bot_effects_enabled = app_state
        .controlled_bot_effects_enabled
        .load(Ordering::Relaxed);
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

    let event = {
        let mut mutable = app_state.mutable.write().await;
        if !matches!(
            mutable.last_effective_gsi_game_version,
            Some(crate::state::GsiGameVersion::Cs2)
        ) || mutable.active_observed_player_id.as_deref()
            != Some(pending.kill.attacker_steamid.as_str())
            || mutable.last_cs2_gsi_kill_at.is_some_and(|gsi_at| {
                gsi_at >= pending.observed_at
                    || pending.observed_at.saturating_duration_since(gsi_at) <= GSI_DEDUP_GRACE
            })
        {
            return;
        }

        if mutable.cs2_local_log_round != mutable.active_player.current_round
            && mutable.active_player.last_round_phase != Some(crate::state::TrackedRoundPhase::Over)
        {
            mutable.cs2_local_log_round = mutable.active_player.current_round;
            mutable.cs2_local_log_round_kills = mutable.active_player.ply_kills;
            mutable.cs2_local_log_unconfirmed_kills = 0;
        }
        mutable.cs2_local_log_round_kills = next_log_count(
            mutable.cs2_local_log_round_kills,
            mutable.active_player.ply_kills,
        );
        mutable.cs2_local_log_unconfirmed_kills =
            mutable.cs2_local_log_unconfirmed_kills.saturating_add(1);

        if !controlled_bot_effects_enabled {
            mutable.active_player.has_first_kill_in_round = true;
            mutable.active_player.pending_last_kill = None;
            service_log("CS2 local controlled-bot effect suppressed by settings");
            return;
        }

        let elapsed = mutable
            .active_player
            .last_crossfire_kill_at
            .map(|previous| now.saturating_duration_since(previous));
        let streak_count = resolve_crossfire_streak_count(
            mutable.active_player.crossfire_streak_kills,
            elapsed,
            streak_mode,
            streak_window_ms,
            mutable.cs2_local_log_round_kills == 1,
            1,
        );
        mutable.active_player.crossfire_streak_kills = streak_count;
        mutable.active_player.last_crossfire_kill_at = Some(now);

        let is_knife = is_knife_classname(&pending.kill.weapon);
        let money_reward = weapon_money_reward_for(
            &pending.kill.weapon,
            mutable.last_game_mode.as_ref(),
            EconomyVersion::Cs2,
        );
        let is_first = !pending.is_last && !mutable.active_player.has_first_kill_in_round;
        let kill_count = if streak_mode_active {
            streak_count
        } else {
            mutable.cs2_local_log_round_kills
        };
        mutable.active_player.has_first_kill_in_round = true;
        let target_name = crate::gsi::targets::clean(&pending.kill.victim_name)
            .unwrap_or(if pending.kill.victim_team == "CT" { "反恐精英" } else { "恐怖分子" }).to_owned();
        mutable.active_player.pending_last_kill = if pending.is_last {
            None
        } else {
            Some(PendingLastKill {
                target_name: Some(target_name.clone()),
                confirmation_frames_remaining: 3,
                kill_count,
                is_headshot: pending.kill.headshot,
                is_knife_kill: is_knife,
                is_grenade_kill: is_damaging_grenade(&pending.kill.weapon),
                weapon_badge_key: weapon_badge_key(&pending.kill.weapon).map(str::to_string),
                weapon_name: Some(weapon_display_name(&pending.kill.weapon)),
                money_reward,
            })
        };

        KillEvent {
            event_channel: EventChannel::Combat,
            kill_count,
            is_headshot: pending.kill.headshot,
            is_knife_kill: is_knife,
            is_grenade_kill: is_damaging_grenade(&pending.kill.weapon),
            is_first_kill: is_first,
            is_last_kill: pending.is_last,
            is_assist: false,
            play_main_animation: true,
            animation_key: None,
            event_kind: Some("kill".to_string()),
            weapon_badge_key: weapon_badge_key(&pending.kill.weapon).map(str::to_string),
            weapon_name: Some(weapon_display_name(&pending.kill.weapon)),
            money_reward,
            round_number: mutable.active_player.current_round,
            money_epoch: mutable.active_player.money_epoch,
            player_name: pending.kill.attacker_name.clone(),
            target_name: Some(target_name),
            steamid: pending.kill.attacker_steamid.clone(),
        }
    };

    service_log(&format!(
        "CS2 local controlled-bot kill forwarded: count={} weapon={} headshot={} last={}",
        event.kill_count, pending.kill.weapon, event.is_headshot, event.is_last_kill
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
            "failed to play CS2 local controlled-bot kill audio: {error}"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ServerKill, is_round_end_line, logged_suicide_steamid, logged_victim_steamid,
        parse_server_kill, steam3_to_steam64, update_dead_players,
    };
    use std::collections::HashSet;

    #[test]
    fn cold_log_loads_only_historical_deaths_on_first_append() {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!(
            "kc-tail-{}-{}.log",
            std::process::id(),
            super::unix_time_ms()
        ));
        std::fs::write(
            &path,
            "L 01:00:00: \"A<0><[U:1:123]><CT>\" [0 0 0] committed suicide with \"world\"\n",
        )
        .unwrap();
        let mut tail = super::TailState {
            offset: std::fs::metadata(&path).unwrap().len(),
            bootstrap: true,
            ..Default::default()
        };
        assert!(super::read_appended_lines(&path, &mut tail).is_empty());
        assert!(tail.bootstrap);
        writeln!(
            std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap(),
            "World triggered \"Round_Start\""
        )
        .unwrap();
        assert_eq!(super::read_appended_lines(&path, &mut tail).len(), 1);
        assert!(tail.dead_players.contains("76561197960265851"));
        assert!(!tail.bootstrap);
        let mut log = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        let data = "玩家\r\n".as_bytes();
        log.write_all(&data[..2]).unwrap();
        assert!(super::read_appended_lines(&path, &mut tail).is_empty());
        log.write_all(&data[2..]).unwrap();
        let result = super::read_appended_lines(&path, &mut tail);
        drop(log);
        std::fs::remove_file(path).unwrap();
        assert_eq!(result, ["玩家"]);
    }

    #[test]
    fn first_round_with_four_existing_kills_retains_fifth_count() {
        assert_eq!(super::next_log_count(0, 4), 5);
        assert_eq!(super::next_log_count(4, 0), 5);
        assert_eq!(super::next_log_count(0, 0), 1);
    }

    #[tokio::test]
    async fn local_result_waits_for_pending_kill_but_has_a_deadline() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let pending = AtomicBool::new(true);
        let publish = async {
            tokio::time::sleep(super::GSI_DEDUP_GRACE).await;
            pending.store(false, Ordering::Release);
        };
        let result = async {
            super::wait_for_local_kill(&pending).await;
            assert!(!pending.load(Ordering::Acquire));
        };
        tokio::join!(publish, result);
        pending.store(true, Ordering::Release);
        tokio::time::timeout(
            super::Duration::from_secs(2),
            super::wait_for_local_kill(&pending),
        )
        .await
        .unwrap();
    }

    #[test]
    fn round_end_only_marks_the_last_kill_from_the_same_log() {
        let line = r#"L 08/11/2026 - 02:31:07: "Player<0><[U:1:123]><TERRORIST>" [0 0 0] killed "Enemy<1><BOT><CT>" [0 0 0] with "hegrenade""#;
        let end = r#"World triggered "Round_End""#;
        let mut tail = super::TailState::default();
        let mut queue = super::VecDeque::new();
        for index in 0..5 {
            tail.track_final_candidate(line, &mut queue);
            let at = super::Instant::now() + super::Duration::from_millis(index);
            tail.last_candidate = Some(index);
            let kill = parse_server_kill(line).unwrap();
            assert!(super::is_damaging_grenade(&kill.weapon));
            queue.push_back(super::PendingServerKill {
                id: index,
                kill,
                observed_at: at,
                is_last: false,
            });
        }
        super::TailState::default().track_final_candidate(end, &mut queue);
        assert!(queue.iter().all(|kill| !kill.is_last));
        let mut teammate = super::TailState {
            last_candidate: tail.last_candidate,
            ..Default::default()
        };
        teammate.track_final_candidate(&line.replace("[U:1:123]", "BOT"), &mut queue);
        teammate.track_final_candidate(end, &mut queue);
        assert!(queue.iter().all(|kill| !kill.is_last));
        tail.track_final_candidate(end, &mut queue);
        assert_eq!(
            queue.iter().map(|kill| kill.is_last).collect::<Vec<_>>(),
            [false, false, false, false, true]
        );
    }

    #[test]
    fn log_ordinal_needs_round_boundary_and_resets() {
        let mut tail = super::TailState::default();
        let line = r#"L 02:30:47: "James<0><[U:1:123]><TERRORIST>" [0 0 0] killed "Colin<9><BOT><CT>" [0 0 0] with "ak47" (headshot)"#;
        let kill = parse_server_kill(line).unwrap();
        assert_eq!(tail.log_ordinal(line, Some(&kill)), None);
        for _ in 0..2 {
            tail.log_ordinal(r#"World triggered "Round_Start""#, None);
            assert_eq!(tail.log_ordinal(line, Some(&kill)), Some(1));
            assert_eq!(tail.log_ordinal(line, Some(&kill)), Some(2));
            tail.log_ordinal(r#"World triggered "Round_End""#, None);
            assert_eq!(tail.log_ordinal(line, Some(&kill)), None);
        }
    }

    #[test]
    fn parses_cs2_enemy_kill_with_weapon_and_headshot() {
        let line = r#"L 08/11/2026 - 02:30:47: "James_Hotten<0><[U:1:404007339]><TERRORIST>" [333 1854 97] killed "Colin<9><BOT><CT>" [735 2676 96] with "ak47" (headshot)"#;
        assert_eq!(
            parse_server_kill(line),
            Some(ServerKill {
                attacker_steamid: "76561198364273067".to_string(),
                attacker_name: "James_Hotten".to_string(),
                attacker_team: "TERRORIST".to_string(),
                victim_name: "Colin".to_string(),
                victim_team: "CT".to_string(),
                weapon: "ak47".to_string(),
                headshot: true,
            })
        );
    }

    #[test]
    fn parses_knife_and_exposes_teamkill_for_filtering() {
        let line = r#"L 08/11/2026 - 02:34:49: "James_Hotten<0><[U:1:404007339]><TERRORIST>" [0 0 0] killed "Maru<6><BOT><TERRORIST>" [0 0 0] with "knife_t""#;
        let kill = parse_server_kill(line).unwrap();
        assert_eq!(kill.weapon, "knife_t");
        assert_eq!(kill.attacker_team, kill.victim_team);
        assert!(!kill.headshot);
    }

    #[test]
    fn rejects_bot_attackers_and_recognizes_round_end() {
        let bot = r#"L 08/11/2026 - 02:33:37: "Mayer<5><BOT><TERRORIST>" [0 0 0] killed "Rivers<4><BOT><CT>" [0 0 0] with "knife_t""#;
        assert!(parse_server_kill(bot).is_none());
        assert!(is_round_end_line(
            r#"L 08/11/2026 - 02:31:07: World triggered "Round_End""#
        ));
        assert_eq!(
            steam3_to_steam64("[U:1:404007339]"),
            Some(76_561_198_364_273_067)
        );
    }

    #[test]
    fn tracks_human_death_and_clears_it_on_round_start() {
        let killed = r#"L 08/11/2026 - 09:19:23: "Bot<2><BOT><TERRORIST>" [0 0 0] killed "James_Hotten<0><[U:1:404007339]><CT>" [0 0 0] with "ak47""#;
        let suicide = r#"L 08/11/2026 - 09:39:25: "James_Hotten<0><[U:1:404007339]><TERRORIST>" [0 0 0] committed suicide with "world""#;
        assert_eq!(
            logged_victim_steamid(killed).as_deref(),
            Some("76561198364273067")
        );
        assert_eq!(
            logged_suicide_steamid(suicide).as_deref(),
            Some("76561198364273067")
        );

        let mut dead = HashSet::new();
        update_dead_players(suicide, &mut dead);
        assert!(dead.contains("76561198364273067"));
        update_dead_players(
            r#"L 08/11/2026 - 09:40:00: World triggered "Round_Start""#,
            &mut dead,
        );
        assert!(dead.is_empty());
    }
}
