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
// This bounds matching, NOT playback. Never sleep waiting for a second feed.
const MATCH_WINDOW: Duration = Duration::from_millis(1250);
// Outside the normal overlap only accept a matching kill fingerprint. This
// is a retention bound, not a wait or a blanket suppression interval.
const LATE_MATCH_WINDOW: Duration = Duration::from_millis(2500);
const WEAPON_HINT_WINDOW: Duration = Duration::from_millis(650);

pub(super) fn event_time() -> Instant {
    #[cfg(test)]
    if let Some(at) = crate::diagnostics::FRAME_TIME.with(|c| c.get()) {
        return at;
    }
    Instant::now()
}

// Allow the log watcher to see the last line even if GSI arrived first.
// Never hold the GSI request or wait indefinitely on a stalled audio device.
pub(crate) async fn wait_for_local_kill(pending: &std::sync::atomic::AtomicBool) {
    tokio::time::sleep(POLL_INTERVAL * 2).await;
    let _ = tokio::time::timeout(Duration::from_millis(550), async {
        while pending.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}
const STEAM64_INDIVIDUAL_BASE: u64 = 76_561_197_960_265_728;

#[derive(Default)]
pub(crate) struct TailState {
    last_enemy: Option<(String, String, String)>,
    offset: u64,
    pending: Vec<u8>,
    dead_players: HashSet<String>,
    round_counts: Option<HashMap<String, u16>>,
    round_kill_seen: bool,
    last_candidate: Option<u64>,
    hot: Option<Instant>,
    bootstrap: bool,
    defuser: Option<(String, String, Instant)>,
}

impl TailState {
    fn log_ordinal(&mut self, line: &str, kill: Option<&ServerKill>) -> Option<u16> {
        if is_round_start_line(line) {
            self.round_counts = Some(HashMap::new());
            self.round_kill_seen = false;
        } else if is_round_end_line(line) || line.ends_with("Log file closed") {
            self.round_counts = None;
        }
        // BOT attackers have no SteamID and are deliberately not forwarded,
        // but their enemy eliminations still count toward the opening kill.
        if !self.round_kill_seen && line.contains("] killed \"") {
            self.round_kill_seen = server_kill_fields(line).is_some_and(|(a, v, _)| {
                matches!(
                    (parse_player_descriptor(a), parse_player_descriptor(v)),
                    (Some((.., "TERRORIST")), Some((.., "CT")))
                        | (Some((.., "CT")), Some((.., "TERRORIST")))
                )
            });
        }
        let kill = kill?;
        let counts = self.round_counts.as_mut()?;
        if !matches!(
            (kill.attacker_team.as_str(), kill.victim_team.as_str()),
            ("TERRORIST", "CT") | ("CT", "TERRORIST")
        ) {
            return None;
        }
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
    wallshot: bool,
}

struct WeaponHint {
    local_shot: Option<(String, String)>,
    at: Instant,
    actor: String,
    ordinal: Option<u16>,
    server_tick: Option<u32>,
    headshot: bool,
    weapon: String,
    wallshot: bool,
}

pub(crate) struct MatchedWeapon {
    pub weapon: String,
    pub wallshot: bool,
    pub exact_ordinal: bool,
}

struct PendingServerKill {
    id: u64,
    shot: Option<String>,
    kill: ServerKill,
    ordinal: Option<u16>,
    is_last: bool,
    prior_kill: bool,
}

impl PendingServerKill {
    // Only combine consecutive victims from this read, with the exact
    // logged second, attacker position and weapon. Never wait for another
    // poll or collapse rapid rifle shots based on time alone.
    fn continues(&self, next: &Self) -> bool {
        !self.is_last && self.shot.is_some() && self.shot == next.shot
            && self.kill.attacker_steamid == next.kill.attacker_steamid
            && self.kill.weapon == next.kill.weapon
            && self.kill.victim_team == next.kill.victim_team
            && self.kill.victim_name != next.kill.victim_name
            && (self.ordinal.is_none() && next.ordinal.is_none()
                || self.ordinal.zip(next.ordinal).is_some_and(|(n, m)| n.checked_add(1) == Some(m)))
            && (is_damaging_grenade(&self.kill.weapon)
                || self.kill.weapon == "awp" && next.kill.wallshot)
    }
}

struct GsiVictim {
    at: Instant,
    ordinal: u16,
    headshot: Option<bool>,
}

struct ForwardedVictim {
    at: Instant,
    actor: String,
    weapon: String,
    ordinal: u16,
    headshot: bool,
}

#[derive(Default)]
pub struct LocalEvidence {
    // Distinct from the pending plant: a completed action must never be
    // announced again merely because the planter later changed teams.
    pub(crate) legacy_planter: Option<(String, Instant)>,
    pub(crate) legacy_defused: Option<(String, Instant)>,
    pub(crate) controlled_finish: bool,
    assist_conflicts: VecDeque<(String, Instant)>,
    pub(crate) dead_pov: Option<(String, String)>,
    pub(crate) legacy_dead_pov: Option<crate::gsi::LegacyDeath>,
    pub(crate) takeover: bool,
    // One entry per victim, including grouped GSI increments.
    pair_scope: Option<crate::gsi::targets::Scope>,
    gsi_first: VecDeque<GsiVictim>,
    log_first: VecDeque<ForwardedVictim>,
    seen_lines: HashMap<String, Instant>,
    // Logs enrich GSI kills, never generate a second normal kill.
    weapons: VecDeque<WeaponHint>,
    objectives: HashMap<String, (String, Instant)>,
}

impl LocalEvidence {
    pub(crate) fn clear_weapon_hints(&mut self) {
        self.weapons.clear();
    }

    pub(crate) fn reset_pairing(&mut self) {
        self.assist_conflicts.clear();
        for hint in &mut self.weapons {
            hint.wallshot = false;
        }
        self.seen_lines.clear();
        self.gsi_first.clear();
        self.log_first.clear();
    }

    pub(crate) fn observe_scope(&mut self, scope: &crate::gsi::targets::Scope) {
        if self.pair_scope.as_ref() != Some(scope) {
            self.gsi_first.clear();
            self.log_first.clear();
            self.pair_scope = Some(scope.clone());
        }
    }

    fn expire_pairs(&mut self, now: Instant) {
        self.gsi_first
            .retain(|v| now.saturating_duration_since(v.at) <= LATE_MATCH_WINDOW);
        self.log_first
            .retain(|v| now.saturating_duration_since(v.at) <= LATE_MATCH_WINDOW);
    }

    pub(crate) fn match_gsi(
        &mut self, now: Instant, scope: &crate::gsi::targets::Scope,
        previous: u16, current: u16, headshots: u64,
    ) -> u16 {
        self.observe_scope(scope);
        self.consume_forwarded(now, previous, current, headshots)
    }

    fn consume_forwarded(
        &mut self, now: Instant, previous: u16, current: u16, headshots: u64,
    ) -> u16 {
        self.expire_pairs(now);
        let delta = current.saturating_sub(previous);
        let Some(first) = self.log_first.front() else { return 0 };
        if now.saturating_duration_since(first.at) > MATCH_WINDOW {
            // A fresh weapon record for this actor can represent a genuine
            // subsequent kill while the bot's GSI counter remained frozen.
            // Never let the old log swallow it. Multiple victims require a
            // complete, contiguous sequence and matching total headshots.
            let batch = self.log_first.iter().take(usize::from(delta));
            let complete = batch.len() == usize::from(delta)
                && batch.clone().map(|v| v.ordinal).eq((previous..current).map(|n| n + 1))
                && batch.clone().filter(|v| v.headshot).count() as u64 == headshots;
            let competing = self.weapons.iter().any(|w| {
                w.actor == first.actor && now.saturating_duration_since(w.at) < WEAPON_HINT_WINDOW
                    && w.ordinal.is_none_or(|n| n <= current)
                    // A mixed-age batch can include a recent log already
                    // forwarded as its second (or later) victim.
                    && !batch.clone().any(|v| {
                        w.ordinal == Some(v.ordinal) && w.at <= v.at && w.actor == v.actor
                            && w.headshot == v.headshot && w.weapon == v.weapon
                    })
            });
            if !complete || competing {
                self.log_first.retain(|v| now.saturating_duration_since(v.at) <= MATCH_WINDOW);
            }
        }
        let count = self.log_first.len().min(usize::from(delta));
        self.log_first.drain(..count);
        count as u16
    }

    pub(crate) fn remember_gsi(
        &mut self, now: Instant, count: u16, delta: u16, headshot: Option<bool>,
    ) {
        for n in count.saturating_sub(delta.min(64))..count {
            if self.gsi_first.len() >= 64 {
                self.gsi_first.pop_front();
            }
            self.gsi_first.push_back(GsiVictim { at: now, ordinal: n + 1, headshot });
        }
    }

    // Legacy 0.6.0 supplies a separate round-wide ordinal. Its per-control
    // count restarts on takeover and must never be used for this comparison.
    pub(super) fn confirm_control_gsi(&mut self, now: Instant, ordinal: u16, headshot: bool) -> bool {
        self.expire_pairs(now);
        let index = self.gsi_first.iter().position(|v| {
            v.ordinal == ordinal && v.headshot.is_none_or(|hs| hs == headshot)
        });
        index.is_some_and(|i| self.gsi_first.remove(i).is_some())
    }

    fn match_log(
        &mut self, now: Instant, ordinal: Option<u16>, fallback: u16, kill: &ServerKill,
    ) -> bool {
        self.expire_pairs(now);
        if let Some(i) = self
            .gsi_first
            .iter()
            .position(|v| {
                if now.saturating_duration_since(v.at) <= MATCH_WINDOW {
                    ordinal.is_none_or(|o| o == v.ordinal)
                } else {
                    ordinal == Some(v.ordinal) && v.headshot == Some(kill.headshot)
                }
            })
        {
            self.gsi_first.remove(i);
            return true;
        }
        if self.log_first.len() >= 64 {
            self.log_first.pop_front();
        }
        self.log_first.push_back(ForwardedVictim {
            at: now,
            actor: kill.attacker_steamid.clone(),
            weapon: kill.weapon.clone(),
            ordinal: ordinal.unwrap_or(fallback),
            headshot: kill.headshot,
        });
        false
    }

    fn record(&mut self, kill: &ServerKill, ordinal: Option<u16>) {
        // Workshop FFA can report same-team deaths. Only enrich a GSI
        // increment; these records never independently produce a kill.
        self.hint_with_wallshot(&kill.attacker_steamid, ordinal, kill.headshot, &kill.weapon,
            kill.wallshot && kill.attacker_team != kill.victim_team);
    }

    pub(crate) fn hint_with_wallshot(&mut self, actor: &str, ordinal: Option<u16>, hs: bool, weapon: &str, wallshot: bool) {
        self.hint_with_tick(actor, ordinal, hs, weapon, wallshot, None);
    }

    pub(super) fn hint_with_tick(
        &mut self, actor: &str, ordinal: Option<u16>, hs: bool, weapon: &str,
        wallshot: bool, server_tick: Option<u32>,
    ) {
        if self.weapons.len() >= 32 {
            self.weapons.pop_front();
        }
        self.weapons.push_back(WeaponHint {
            local_shot: None,
            at: event_time(),
            actor: actor.to_owned(),
            ordinal,
            server_tick,
            headshot: hs,
            weapon: weapon.to_owned(),
            wallshot,
        });
    }

    pub(crate) fn has_exact_hint(&self, id: &str, count: u16, hs: bool, now: Instant) -> bool {
        self.weapons.iter().any(|w| {
            w.actor == id && w.ordinal == Some(count) && w.headshot == hs
                && now.saturating_duration_since(w.at) < WEAPON_HINT_WINDOW
        })
    }

    pub(crate) fn consume_self_assist(&mut self, actor: &str) -> bool {
        let now = event_time();
        self.assist_conflicts.retain(|(_, at)| now.saturating_duration_since(*at) < Duration::from_millis(500));
        let Some(i) = self.assist_conflicts.iter().position(|(id, _)| id == actor) else { return false };
        self.assist_conflicts.remove(i);
        true
    }

    // A GSI burst emits one event. Require one record per victim and one
    // weapon. Legacy requires a KC4 tick; CS2 requires a matching shot key.
    pub(crate) fn take_verified_burst(
        &mut self, id: &str, previous: u16, count: u16, heads: u64,
    ) -> Option<MatchedWeapon> {
        let now = event_time();
        self.weapons.retain(|w| now.saturating_duration_since(w.at) < WEAPON_HINT_WINDOW);
        let size = usize::from(count.saturating_sub(previous));
        if size < 2 || size > self.weapons.len() { return None; }
        let mut batch: Vec<_> = self.weapons.iter().filter(|w| {
            w.actor == id && w.ordinal.is_some_and(|n| previous < n && n <= count)
        }).collect();
        if batch.len() != size { return None; }
        batch.sort_unstable_by_key(|w| w.ordinal);
        let first = batch[0];
        let tick = first.server_tick;
        if tick.is_none() {
            // CS2 text logs have no tick. Require an AWP, identical shooter
            // position and server second, distinct victims and exact ordinals.
            let (shot, _) = first.local_shot.as_ref()?;
            let mut victims = HashSet::new();
            if first.weapon != "awp" || batch.iter().any(|w| {
                !matches!(w.local_shot.as_ref(), Some((key, victim)) if key == shot && victims.insert(victim))
            }) { return None; }
        }
        if batch.iter().zip(previous..count).any(|(w, n)| {
            w.ordinal != Some(n + 1) || w.server_tick != tick || w.weapon != first.weapon
        }) || batch.iter().filter(|w| w.headshot).count() as u64 != heads {
            return None;
        }
        // Never combine victim A's headshot with victim B's penetration.
        let wallshot = batch.iter().any(|w| w.wallshot && (heads == 0 || w.headshot));
        let weapon = first.weapon.clone();
        self.weapons.retain(|w| w.actor != id || w.ordinal.is_some_and(|n| n > count));
        Some(MatchedWeapon { weapon, wallshot, exact_ordinal: true })
    }

    #[cfg(test)]
    pub(crate) fn take(&mut self, id: &str, count: u16, hs: bool) -> Option<String> {
        self.take_with_wallshot(id, count, hs).map(|(weapon, _)| weapon)
    }

    #[cfg(test)]
    fn take_with_wallshot(&mut self, id: &str, count: u16, hs: bool) -> Option<(String, bool)> {
        self.take_for_snapshot(id, count, hs, true).map(|hint| (hint.weapon, hint.wallshot))
    }

    pub(crate) fn take_for_snapshot(
        &mut self, id: &str, count: u16, hs: bool, allow_fallback: bool,
    ) -> Option<MatchedWeapon> {
        let now = event_time();
        self.weapons
            .retain(|w| now.saturating_duration_since(w.at) < WEAPON_HINT_WINDOW);
        let index = self
            .weapons
            .iter()
            .rposition(|w| {
                w.actor == id && w.headshot == hs && w.ordinal.is_none_or(|n| n == count)
            })
            .or_else(|| {
                if !allow_fallback { return None; }
                // Workshop counters can reset on the winning frame. Never guess
                // between two kills or take an older player's record.
                let mut recent = self.weapons.iter().enumerate().filter(|(_, w)| {
                    w.actor == id
                        && w.headshot == hs
                        && now.saturating_duration_since(w.at) <= Duration::from_millis(180)
                });
                let (i, _) = recent.next()?;
                recent.next().is_none().then_some(i)
            })?;
        let result = self.weapons.remove(index)?;
        // A reset-counter fallback may enrich a weapon, but never transfer a
        // wallshot to another victim. For a mid-round log require a unique,
        // near-simultaneous match with no matching GSI event already seen.
        let wall = result.wallshot && match result.ordinal {
            Some(n) => n == count,
            None => now.saturating_duration_since(result.at) <= Duration::from_millis(180)
                && !self.weapons.iter().any(|w| w.actor == id)
                && !self.gsi_first.iter().any(|v| now.saturating_duration_since(v.at) <= Duration::from_millis(180)),
        };
        self.weapons
            .retain(|w| w.actor != id || w.ordinal.is_some_and(|n| n > count));
        Some(MatchedWeapon {
            weapon: result.weapon,
            wallshot: wall,
            exact_ordinal: result.ordinal == Some(count),
        })
    }

    pub(crate) fn claim(&mut self, id: &str, kind: &str) -> bool {
        let now = event_time();
        if self.objectives.get(kind).is_some_and(|(who, at)| {
            who == id && now.saturating_duration_since(*at) < Duration::from_secs(5)
        }) {
            return false;
        }
        self.objectives.insert(kind.into(), (id.into(), now));
        true
    }
}

impl TailState {
    fn objective(&mut self, line: &str) -> Option<(String, String, &'static str)> {
        if is_round_start_line(line) || is_round_end_line(line) || line.ends_with("Log file closed")
        {
            self.defuser = None;
        }
        let (_, payload) = line.split_once(": ")?;
        if payload.starts_with("Team \"CT\" triggered \"SFUI_Notice_Bomb_Defused\"") {
            let (id, name, start) = self.defuser.take()?;
            return (start.elapsed() < Duration::from_secs(12)).then_some((
                id,
                name,
                "bomb_defuse",
            ));
        }
        if let Some((id, _, _)) = &self.defuser {
            if logged_victim_steamid(line)
                .or_else(|| logged_suicide_steamid(line))
                .as_ref()
                == Some(id)
            {
                self.defuser = None;
            }
        }
        let (actor, action) = payload.strip_prefix('"')?.split_once("\" triggered \"")?;
        let (name, _, steam, team) = parse_player_descriptor(actor)?;
        let kind = action.split_once('"')?.0;
        if team == "CT"
            && matches!(
                kind,
                "Begin_Bomb_Defuse_With_Kit" | "Begin_Bomb_Defuse_Without_Kit"
            )
        {
            // A BOT or another player taking over invalidates the previous attempt.
            self.defuser =
                steam3_to_steam64(steam).map(|id| (id.to_string(), name.into(), Instant::now()));
            return None;
        }
        match (team, kind) {
            ("TERRORIST", "Planted_The_Bomb") => {
                self.defuser = None;
                Some((
                    steam3_to_steam64(steam)?.to_string(),
                    name.into(),
                    "bomb_plant",
                ))
            }
            ("CT", "Defused_The_Bomb") => {
                self.defuser = None;
                Some((
                    steam3_to_steam64(steam)?.to_string(),
                    name.into(),
                    "bomb_defuse",
                ))
            }
            ("CT", "Abort_Bomb_Defuse" | "Bomb_Abort_Defuse") => {
                self.defuser = None;
                None
            }
            _ => None,
        }
    }
}

async fn publish_objective(app: &Arc<AppState>, (id, name, kind): (String, String, &'static str)) {
    let mut state = app.mutable.write().await;
    if state.last_effective_gsi_game_version != Some(crate::state::GsiGameVersion::Cs2)
        || state.active_observed_player_id.as_deref() != Some(&id)
        || !state.active_player.initialized || !state.local_pov
        // An uninterrupted no-kit defuse takes ten seconds without GSI changes.
        || unix_time_ms().saturating_sub(app.last_gsi_post_unix_ms.load(Ordering::Relaxed)) > 15000
        || !state.local_evidence.claim(&id, kind)
    {
        return;
    }
    let Some(mode) = state.last_game_mode.as_ref() else {
        return;
    };
    let event = crate::gsi::objective_event(
        kind,
        id,
        name,
        mode,
        EconomyVersion::Cs2,
        state.active_player.current_round,
        state.active_player.money_epoch,
    );
    drop(state);
    crate::gsi::publish_objective(app, event).await;
}

pub async fn watch_cs2_local_server_logs(app_state: Arc<AppState>) {
    let watcher_started = SystemTime::now();
    let mut tails = HashMap::<PathBuf, TailState>::new();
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
                tail.process_batch(&app_state, &lines).await;
            }
        }
        sleep(POLL_INTERVAL).await;
    }
}

impl TailState {
    fn track_assist_conflict(&mut self, line: &str) -> Option<String> {
        let (second, payload) = line.split_once(": \"")?;
        let (actor, victim) = payload.strip_suffix('"')?.split_once("\" assisted killing \"")?;
        let (stamp, killer, target) = self.last_enemy.as_ref()?;
        if stamp != second || killer != actor || target != victim { return None; }
        let id = steam3_to_steam64(parse_player_descriptor(actor)?.2)?;
        self.last_enemy = None;
        Some(id.to_string())
    }

    pub(crate) async fn process_batch(&mut self, app_state: &Arc<AppState>, lines: &[String]) {
        let mut pending_kills = VecDeque::<PendingServerKill>::new();
        if !lines.is_empty() {
            app_state
                .last_cs2_local_bridge_activity_unix_ms
                .store(unix_time_ms(), Ordering::Relaxed);
        }
        for line in lines {
            if line.contains("] killed \"")
                && !super::legacy_bridge::first_observation(
                    &mut app_state.mutable.write().await.local_evidence.seen_lines,
                    line,
                    event_time(),
                )
            {
                continue;
            }
            self.track_final_candidate(line, &mut pending_kills);
            if is_round_start_line(line) {
                self.last_enemy = None;
                let mut state = app_state.mutable.write().await;
                state.local_evidence.weapons.clear();
                state.local_evidence.assist_conflicts.clear();
            }
            if let Some(actor) = self.track_assist_conflict(line) {
                let mut state = app_state.mutable.write().await;
                let conflicts = &mut state.local_evidence.assist_conflicts;
                if conflicts.len() >= 16 { conflicts.pop_front(); }
                conflicts.push_back((actor, event_time()));
            }
            if let Some(objective) = self.objective(line) {
                publish_objective(app_state, objective).await;
            }
            if let Some((attacker, weapon)) = parse_server_throw(line) {
                let mut state = app_state.mutable.write().await;
                if state.last_effective_gsi_game_version == Some(crate::state::GsiGameVersion::Cs2)
                    && state.active_observed_player_id.as_deref() == Some(&attacker)
                {
                    // Metadata only. The kill itself still needs GSI or a confirmed server kill.
                    let fire = matches!(
                        weapon,
                        "incgrenade" | "molotov" | "firebomb" | "fire_grenade"
                    );
                    let slot = if fire {
                        &mut state.active_player.active_fire
                    } else {
                        &mut state.active_player.active_grenade
                    };
                    *slot = Some(crate::state::ActiveGrenadeTracker {
                        thrown_at: event_time(),
                        weapon_name: weapon.into(),
                        is_fire: fire,
                        last_shot: None,
                    });
                }
            }
            let parsed = parse_server_kill(line);
            let prior_kill = self.round_kill_seen;
            let ordinal = self.log_ordinal(line, parsed.as_ref());
            if let Some(kill) = parsed {
                {
                    let mut state = app_state.mutable.write().await;
                    let evidence = &mut state.local_evidence;
                    evidence.record(&kill, ordinal);
                    if let Some((a,v,_)) = server_kill_fields(line)
                        && let Some((second, payload)) = line.split_once(": \"")
                        && kill.attacker_team != kill.victim_team {
                        self.last_enemy = Some((second.into(),a.into(),v.into()));
                        if kill.weapon == "awp" && let Some(w) = evidence.weapons.back_mut()
                            && let Some((origin,_)) = payload.split_once("] killed \"") {
                            w.local_shot = Some((format!("{second}:{origin}"), v.into()));
                        }
                    }
                }
                if let Some(count) = ordinal {
                    app_state.mutable.write().await.targets.record(
                        crate::state::GsiGameVersion::Cs2,
                        &kill.attacker_steamid,
                        if kill.attacker_team == "CT" { 3 } else { 2 },
                        count,
                        kill.headshot,
                        &kill.victim_name,
                        event_time(),
                    );
                }
                let attacker_was_dead = self.dead_players.contains(&kill.attacker_steamid);
                if matches!(
                    (kill.attacker_team.as_str(), kill.victim_team.as_str()),
                    ("TERRORIST", "CT") | ("CT", "TERRORIST")
                ) && is_missing_gsi_candidate(app_state, &kill, attacker_was_dead).await
                {
                    let id = app_state
                        .cs2_local_bridge_events
                        .fetch_add(1, Ordering::Relaxed);
                    app_state
                        .cs2_local_kill_pending
                        .store(true, Ordering::Release);
                    self.last_candidate = Some(id);
                    pending_kills.push_back(PendingServerKill {
                        id,
                        shot: line.split_once("] killed \"").map(|(prefix, _)| prefix.to_owned()),
                        kill,
                        ordinal,
                        is_last: false,
                        prior_kill,
                    });
                }
            }

            update_dead_players(line, &mut self.dead_players);
        }
        // Round_End in this read still marks the correct final victim. Do
        // not wait another poll or delay every controlled kill for GSI.
        while let Some(pending) = pending_kills.pop_front() {
            forward_missing_gsi_kill(app_state.clone(), pending, &mut pending_kills).await;
            if pending_kills.is_empty() {
                app_state
                    .cs2_local_kill_pending
                    .store(false, Ordering::Release);
            }
        }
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

fn parse_server_throw(line: &str) -> Option<(String, &str)> {
    let (_, payload) = line.split_once(": \"")?;
    let (descriptor, rest) = payload.split_once("\" threw ")?;
    let (_, _, steam, team) = parse_player_descriptor(descriptor)?;
    let weapon = rest.split_whitespace().next()?;
    if !matches!(team, "CT" | "TERRORIST") || !is_damaging_grenade(weapon) {
        return None;
    }
    Some((steam3_to_steam64(steam)?.to_string(), weapon))
}

fn server_kill_fields(line: &str) -> Option<(&str, &str, &str)> {
    let (_, payload) = line.split_once(": \"")?;
    let (attacker, remainder) = payload.split_once("\" [")?;
    let (_, remainder) = remainder.split_once("] killed \"")?;
    let (victim, remainder) = remainder.split_once("\" [")?;
    Some((attacker, victim, remainder))
}

// CS2 may group several flags in one pair of parentheses, or emit separate
// groups. Match only whole tags after the quoted weapon, never names or chat.
fn kill_flags(mut suffix: &str) -> (bool, bool) {
    let (mut headshot, mut penetrated) = (false, false);
    while let Some((group, rest)) = suffix.trim_start().strip_prefix('(')
        .and_then(|s| s.split_once(')'))
    {
        let mut tokens = group.split_ascii_whitespace().peekable();
        while let Some(flag) = tokens.next() {
            if flag.eq_ignore_ascii_case("headshot") {
                headshot = true;
            } else if flag.eq_ignore_ascii_case("penetrated") {
                // A bare flag is positive; never interpret an explicit zero as true.
                penetrated |= match tokens.peek() {
                    Some(value) if value.starts_with('"') || value.starts_with('-')
                        || value.as_bytes()[0].is_ascii_digit() =>
                        value.trim_matches('"').parse::<u16>().is_ok_and(|n| n > 0),
                    _ => true,
                };
            }
        }
        suffix = rest;
    }
    (headshot, penetrated)
}

fn parse_server_kill(line: &str) -> Option<ServerKill> {
    let (attacker, victim, remainder) = server_kill_fields(line)?;
    let (_, weapon_payload) = remainder.split_once("] with \"")?;
    let (weapon, suffix) = weapon_payload.split_once('"')?;
    let (headshot, penetrated) = kill_flags(suffix);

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
        headshot,
        wallshot: penetrated && super::legacy_bridge::is_wallshot_weapon(weapon),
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
        && mutable.local_pov
        && (mutable.active_player.last_player_health > 0 || is_damaging_grenade(&kill.weapon))
        && matches!(
            mutable.last_effective_gsi_game_version,
            Some(crate::state::GsiGameVersion::Cs2)
        )
        && mutable.active_observed_player_id.as_deref() == Some(kill.attacker_steamid.as_str())
        && (attacker_was_dead
            || (mutable.active_player.last_player_health == 0 && is_damaging_grenade(&kill.weapon))
            || mutable
                .local_evidence
                .dead_pov
                .as_ref()
                .is_some_and(|(id, _)| id == &kill.attacker_steamid))
}

#[cfg(test)]
pub(crate) async fn simulate_log(app: Arc<AppState>, lines: &[&str]) {
    let mut tail = TailState::default();
    tail.process_batch(
        &app,
        &lines.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
    )
    .await;
}

fn next_log_count(log_kills: u16, gsi_kills: u16) -> u16 {
    log_kills.max(gsi_kills).saturating_add(1)
}

async fn forward_missing_gsi_kill(
    app_state: Arc<AppState>, mut pending: PendingServerKill, queue: &mut VecDeque<PendingServerKill>,
) {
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
    // Share the snapshot decision lock, not the audio playback lifetime.
    let order = app_state.gsi_order.lock().await;
    let now = event_time();
    let event = {
        let mut mutable = app_state.mutable.write().await;
        if !matches!(
            mutable.last_effective_gsi_game_version,
            Some(crate::state::GsiGameVersion::Cs2)
        ) || !mutable.local_pov
            || mutable.active_observed_player_id.as_deref()
                != Some(pending.kill.attacker_steamid.as_str())
        {
            return;
        }

        if mutable.cs2_local_log_round != mutable.active_player.current_round
            && mutable.active_player.last_round_phase != Some(crate::state::TrackedRoundPhase::Over)
        {
            mutable.cs2_local_log_round = mutable.active_player.current_round;
            mutable.cs2_local_log_round_kills = mutable.active_player.ply_kills;
        }
        // Pair each victim with GSI independently, even when presenting a
        // single effect. A later GSI delta must consume every forwarded row.
        let mut batch = None::<PendingServerKill>;
        let mut delta = 0u16;
        let mut reset = false;
        loop {
            let next = next_log_count(mutable.cs2_local_log_round_kills, mutable.active_player.ply_kills);
            let controlled = mutable.local_evidence.takeover || mutable.active_player.last_player_health > 0;
            let more = controlled && queue.front().is_some_and(|k| pending.continues(k));
            if !mutable.local_evidence.match_log(now, pending.ordinal, next, &pending.kill) {
                mutable.cs2_local_log_round_kills = next;
                reset |= next == 1;
                delta = delta.saturating_add(1);
                if let Some(prev) = batch.take() {
                    // Never synthesize a penetrated headshot out of a clean
                    // headshot on one victim and a body penetration on another.
                    let heads = pending.kill.headshot || prev.kill.headshot;
                    pending.kill.wallshot = (pending.kill.wallshot && (!heads || pending.kill.headshot))
                        || (prev.kill.wallshot && (!heads || prev.kill.headshot));
                    pending.kill.headshot = heads;
                    pending.prior_kill = prev.prior_kill;
                }
                batch = Some(pending);
            }
            if !more { break; }
            pending = queue.pop_front().expect("front checked above");
        }
        let Some(merged) = batch else { return };
        pending = merged;
        if !controlled_bot_effects_enabled
            && (mutable.active_player.last_player_health > 0 || mutable.local_evidence.takeover)
        {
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
            reset,
            delta,
        );
        mutable.active_player.crossfire_streak_kills = streak_count;
        mutable.active_player.last_crossfire_kill_at = Some(now);

        let is_knife = is_knife_classname(&pending.kill.weapon);
        let money_reward = weapon_money_reward_for(
            &pending.kill.weapon,
            mutable.last_game_mode.as_ref(),
            EconomyVersion::Cs2,
        ).saturating_mul(delta);
        let is_first = !pending.is_last
            && !pending.prior_kill
            && !mutable.active_player.has_first_kill_in_round;
        let kill_count = if streak_mode_active {
            streak_count
        } else {
            mutable.cs2_local_log_round_kills
        };
        mutable.active_player.has_first_kill_in_round = true;
        let target_name = crate::gsi::targets::clean(&pending.kill.victim_name)
            .unwrap_or(if pending.kill.victim_team == "CT" {
                "反恐精英"
            } else {
                "恐怖分子"
            })
            .to_owned();
        mutable.active_player.pending_last_kill = if pending.is_last {
            None
        } else {
            Some(PendingLastKill {
                target_name: Some(target_name.clone()),
                confirmation_frames_remaining: 3,
                kill_count,
                is_headshot: pending.kill.headshot,
                is_wallshot: pending.kill.wallshot,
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
            is_wallshot: pending.kill.wallshot,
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
        "CS2 local controlled-bot kill forwarded: count={} weapon={} headshot={} last={} wallshot={}",
        event.kill_count, pending.kill.weapon, event.is_headshot, event.is_last_kill, event.is_wallshot
    ));
    app_state.events.publish(event.clone()).await;
    drop(order);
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
    fn defuse_requires_an_uninterrupted_human_attempt() {
        let mut tail = super::TailState::default();
        let begin = r#"L 15:17:59: "A<0><[U:1:123]><CT>" triggered "Begin_Bomb_Defuse_With_Kit""#;
        let end = r#"L 15:18:04: Team "CT" triggered "SFUI_Notice_Bomb_Defused" (CT "3") (T "4")"#;
        for cancel in [
            begin.replace("[U:1:123]", "BOT"),
            begin.replace("Begin_Bomb_Defuse_With_Kit", "Abort_Bomb_Defuse"),
            String::from("L 15:18:00: World triggered \"Round_End\""),
        ] {
            assert!(tail.objective(begin).is_none());
            assert!(tail.objective(&cancel).is_none());
            assert!(tail.objective(end).is_none());
        }
        assert!(tail.objective(begin).is_none());
        assert_eq!(tail.objective(end).unwrap().2, "bomb_defuse");
        assert!(tail.objective(end).is_none());
    }

    #[test]
    #[ignore = "requires private CS2 logs via KC_REPLAY_DIR"]
    fn replay_practice_and_wingman() {
        let root = std::path::PathBuf::from(std::env::var_os("KC_REPLAY_DIR").unwrap());
        let mut actions = vec![];
        let mut grenades = vec![];
        for file in ["2026_12_28_150515.log", "2026_12_28_151330.log"] {
            let mut tail = super::TailState::default();
            let mut evidence = super::LocalEvidence::default();
            let bytes = std::fs::read(root.join(file)).unwrap();
            for line in String::from_utf8_lossy(&bytes).lines() {
                if let Some((id, _, kind)) = tail.objective(line) {
                    assert!(evidence.claim(&id, kind));
                    assert!(!evidence.claim(&id, kind));
                    actions.push(kind);
                }
                let parsed = parse_server_kill(line);
                let n = tail.log_ordinal(line, parsed.as_ref());
                if let Some(kill) = parsed {
                    if kill.attacker_team == kill.victim_team {
                        continue;
                    }
                    evidence.record(&kill, n);
                    let count = if line.contains("15:07:15:") {
                        1
                    } else {
                        n.unwrap_or(1)
                    };
                    let take = |q: &mut super::LocalEvidence| {
                        q.take(&kill.attacker_steamid, count, kill.headshot)
                    };
                    assert!(evidence.take("different", count, kill.headshot).is_none());
                    let name = take(&mut evidence).unwrap();
                    assert_eq!(name, kill.weapon);
                    assert!(take(&mut evidence).is_none());
                    if super::is_damaging_grenade(&name) {
                        grenades.push(name);
                    }
                }
            }
        }
        assert_eq!(actions, ["bomb_plant", "bomb_defuse"]);
        assert_eq!(grenades.iter().filter(|n| *n == "hegrenade").count(), 8);
        assert_eq!(grenades.iter().filter(|n| *n == "inferno").count(), 1);
    }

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
        let mut log = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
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

    fn awp_headshot() -> ServerKill {
        parse_server_kill(
            r#"L 15:16:43: "A<0><[U:1:123]><TERRORIST>" [1 2 3] killed "B<4><BOT><CT>" [4 5 6] with "awp" (headshot penetrated)"#,
        ).unwrap()
    }

    #[test]
    fn late_local_log_only_confirms_a_matching_victim_once() {
        let shot = awp_headshot();
        let at = super::Instant::now();
        for (ordinal, delay, prev, hs, expected) in [
            (None, 1500, 0, 1, 1), // mid-round log: local forward ordinal
            (Some(1), 1500, 0, 1, 1),
            (Some(1), 1500, 0, 0, 0), // real subsequent non-headshot
            (Some(1), 1500, 1, 1, 0),
            (Some(1), 2501, 0, 1, 0),
        ] {
            let mut e = super::LocalEvidence::default();
            assert!(!e.match_log(at, ordinal, 1, &shot));
            let t = at + super::Duration::from_millis(delay);
            assert_eq!(e.consume_forwarded(t, prev, prev + 1, hs), expected);
            assert_eq!(e.consume_forwarded(t, prev + 1, prev + 2, 1), 0);
        }
    }

    #[test]
    fn late_local_log_preserves_new_weapon_and_scope_changes() {
        let shot = awp_headshot();
        let now = super::Instant::now();
        let at = now - super::Duration::from_millis(1500);
        let mut e = super::LocalEvidence::default();
        assert!(!e.match_log(at, Some(1), 1, &shot));
        let id = &shot.attacker_steamid;
        e.hint_with_wallshot(id, Some(1), true, "ak47", false);
        assert!(e.has_exact_hint(id, 1, true, now));
        assert!(!e.has_exact_hint(id, 1, false, now));
        assert!(!e.has_exact_hint("other", 1, true, now));
        assert!(!e.has_exact_hint(id, 1, true, now + super::Duration::from_secs(1)));
        assert_eq!(e.consume_forwarded(now, 0, 1, 1), 0);
        assert_eq!(e.take(id, 1, true).as_deref(), Some("ak47"));
        assert!(!e.match_log(at, Some(1), 1, &shot));
        e.reset_pairing();
        assert_eq!(e.consume_forwarded(now, 0, 1, 1), 0);
    }

    #[test]
    fn late_local_log_may_share_a_gsi_batch_with_a_fresh_forwarded_kill() {
        let shot = awp_headshot();
        let mut e = super::LocalEvidence::default();
        let first = super::event_time() - super::Duration::from_millis(1500);
        assert!(!e.match_log(first, Some(1), 1, &shot));
        e.record(&shot, Some(2));
        let now = super::event_time();
        assert!(!e.match_log(now, Some(2), 2, &shot));
        assert_eq!(e.consume_forwarded(now, 0, 2, 2), 2);
        assert_eq!(e.consume_forwarded(now, 2, 3, 1), 0);
    }

    #[test]
    fn late_local_log_requires_whole_group_and_matching_headshot_total() {
        let mut shot = awp_headshot();
        let at = super::Instant::now();
        let t = at + super::Duration::from_millis(1500);
        for (n, hs, expected) in [(2, 1, 2), (3, 1, 0), (2, 0, 0)] {
            let mut e = super::LocalEvidence::default();
            shot.headshot = true;
            assert!(!e.match_log(at, Some(1), 1, &shot));
            shot.headshot = false;
            assert!(!e.match_log(at, Some(2), 2, &shot));
            assert_eq!(e.consume_forwarded(t, 0, n, hs), expected);
        }
    }

    #[test]
    fn late_gsi_first_requires_an_exact_log_ordinal_and_headshot() {
        let shot = awp_headshot();
        let at = super::Instant::now();
        for (ordinal, hs, matched) in [
            (Some(1), Some(true), true),
            (Some(1), Some(false), false),
            (Some(1), None, false),
            (Some(2), Some(true), false),
            (None, Some(true), false),
        ] {
            let mut e = super::LocalEvidence::default();
            e.remember_gsi(at, 1, 1, hs);
            let t = at + super::Duration::from_millis(1500);
            assert_eq!(e.match_log(t, ordinal, 2, &shot), matched);
        }
    }

    #[tokio::test]
    async fn local_result_waits_for_pending_kill_but_has_a_deadline() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let pending = AtomicBool::new(true);
        let publish = async {
            tokio::time::sleep(super::Duration::from_millis(120)).await;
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
        for name in ["inferno", "incgrenade", "molotov"] {
            let kill = parse_server_kill(&line.replace("hegrenade", name)).unwrap();
            assert!(super::is_damaging_grenade(&kill.weapon));
        }
        let end = r#"World triggered "Round_End""#;
        let mut tail = super::TailState::default();
        let mut queue = super::VecDeque::new();
        for index in 0..5 {
            tail.track_final_candidate(line, &mut queue);
            tail.last_candidate = Some(index);
            let kill = parse_server_kill(line).unwrap();
            assert!(super::is_damaging_grenade(&kill.weapon));
            queue.push_back(super::PendingServerKill {
                id: index,
                shot: None,
                kill,
                ordinal: Some(index as u16 + 1),
                is_last: false,
                prior_kill: index > 0,
            });
        }
        super::TailState::default().track_final_candidate(end, &mut queue);
        assert!(queue.iter().all(|kill| !kill.is_last));
        let mut teammate = super::TailState {
            last_candidate: tail.last_candidate,
            ..Default::default()
        };
        teammate.track_final_candidate(&line.replace("[U:1:123]", "BOT"), &mut queue);
        teammate.log_ordinal(&line.replace("[U:1:123]", "BOT"), None);
        assert!(teammate.round_kill_seen);
        teammate.log_ordinal(r#"World triggered "Round_Start""#, None);
        assert!(!teammate.round_kill_seen);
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
    fn wallshot_and_headshot_are_independent_exact_log_flags() {
        let line = r#"L 15:16:43: "A (penetrated)<0><[U:1:123]><TERRORIST>" [1 2 3] killed "B (headshot)<4><BOT><CT>" [4 5 6] with "awp""#;
        for (suffix, hs, wall) in [
            ("", false, false),
            ("(headshot noscope)", true, false),
            ("(penetrated headshot noscope)", true, true),
            ("(HEADSHOT) (penetrated)", true, true),
            ("(thrusmoke attackerblind)", false, false),
            ("(penetrated 0)", false, false),
            ("(penetrated 2)", false, true),
            ("(notpenetrated noheadshot)", false, false),
            ("(penetrated", false, false),
        ] {
            let k = parse_server_kill(&format!("{line} {suffix}")).unwrap();
            assert_eq!((k.headshot, k.wallshot), (hs, wall), "{suffix}");
        }
        for w in ["knife", "hegrenade", "inferno", "world"] {
            assert!(!parse_server_kill(&format!("{} (penetrated)", line.replace("awp", w))).unwrap().wallshot);
        }
    }

    #[test]
    fn wallshot_stale_ordinal_does_not_end_the_current_wait() {
        let mut e = super::LocalEvidence::default();
        e.hint_with_wallshot("A", Some(1), false, "deagle", false);
        assert!(e.take_for_snapshot("A", 2, false, false).is_none());
        e.hint_with_wallshot("A", Some(2), false, "ak47", true);
        let hit = e.take_for_snapshot("A", 2, false, false).unwrap();
        assert_eq!(hit.weapon, "ak47");
        assert!(hit.wallshot && hit.exact_ordinal);
        assert!(e.take_for_snapshot("A", 3, false, true).is_none());
    }

    #[test]
    fn wallshot_hint_is_single_use_and_requires_matching_victim_ordinal() {
        let mut evidence = super::LocalEvidence::default();
        evidence.hint_with_wallshot("A", Some(2), false, "awp", true);
        assert_eq!(evidence.take_with_wallshot("B", 2, false), None);
        assert_eq!(evidence.take_with_wallshot("A", 2, true), None);
        assert_eq!(evidence.take_with_wallshot("A", 2, false), Some(("awp".into(), true)));
        assert_eq!(evidence.take_with_wallshot("A", 2, false), None);
        evidence.hint_with_wallshot("A", Some(3), false, "awp", true);
        assert_eq!(evidence.take_with_wallshot("A", 4, false), Some(("awp".into(), false)));
        evidence.hint_with_wallshot("A", None, false, "awp", true);
        evidence.hint_with_wallshot("A", None, false, "awp", true);
        assert!(!evidence.take_with_wallshot("A", 5, false).unwrap().1);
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
                wallshot: false,
            })
        );
    }

    #[test]
    fn server_throw_is_scoped_to_a_real_attacker_and_does_not_emit_a_kill() {
        let line = r#"L 08/11/2026 - 02:37:28: "Player<2><[U:1:123]><CT>" threw hegrenade [0 0 0]"#;
        for name in [
            "hegrenade",
            "molotov",
            "incgrenade",
            "flashbang",
            "decoy",
            "smokegrenade",
        ] {
            let msg = line.replace("hegrenade", name);
            assert_eq!(
                super::parse_server_throw(&msg),
                Some(("76561197960265851".into(), name))
            );
            assert!(parse_server_kill(&msg).is_none());
        }
        assert!(super::parse_server_throw(&line.replace("[U:1:123]", "BOT")).is_none());
        assert!(super::parse_server_throw(&line.replace("hegrenade", "c4")).is_none());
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
