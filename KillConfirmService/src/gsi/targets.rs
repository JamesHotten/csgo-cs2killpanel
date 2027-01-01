//! Roster evidence and label enrichment: never publishes events or waits for a log.
use crate::state::GsiGameVersion;
use gsi_cs2::team::TeamClass;
use serde_json::Value;
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub(crate) fn clean(name: &str) -> Option<&str> {
    let name = name.trim();
    (!name.is_empty()
        && name.len() <= 256
        && !name.contains('\u{fffd}')
        && !name.chars().any(char::is_control))
    .then_some(name)
}

fn team_code(team: &str) -> Option<u8> {
    match team {
        "T" | "TERRORIST" => Some(2),
        "CT" => Some(3),
        _ => match crate::csgo_legacy::normalize_team(team.to_owned()).as_deref() {
            Some("T") => Some(2),
            Some("CT") => Some(3),
            _ => None,
        },
    }
}

pub(super) type Roster = HashMap<String, (u8, bool, String)>;

fn field<'a>(object: &'a Value, key: &str) -> Option<&'a Value> {
    object.get(key).or_else(|| {
        object
            .as_object()?
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    })
}

// Legacy normalization and partial CS2 feeds may omit allplayers. Read the
// round counters before normalization, without relying on bot SteamIDs.
pub(super) fn round_kills(raw: &Value) -> u32 {
    let Some(players) = field(raw, "allplayers").and_then(Value::as_object) else { return 0 };
    if players.len() > 128 { return 0; }
    players.values().filter_map(|p| {
        team_code(field(p, "team")?.as_str()?)?;
        let count = field(field(p, "state")?, "round_kills")?;
        let n = count.as_u64().or_else(|| count.as_str()?.parse().ok())?;
        u16::try_from(n).ok().map(u32::from)
    }).sum()
}

pub(super) fn roster(raw: &Value) -> Roster {
    let Some(players) = field(raw, "allplayers").and_then(Value::as_object) else {
        return Roster::new();
    };
    if players.len() > 128 {
        return Roster::new();
    }
    players
        .iter()
        .filter(|(_, p)| {
            !field(p, "team").and_then(Value::as_str)
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("spectator"))
        })
        .map(|(id, p)| {
            let team = team_code(field(p, "team")?.as_str()?)?;
            let health = field(field(p, "state")?, "health")?;
            let hp = health.as_u64().or_else(|| health.as_str()?.parse().ok())?;
            if id.is_empty() || id == "0" || hp > 255 {
                return None;
            }
            let name = clean(field(p, "name")?.as_str()?)?;
            Some((id.clone(), (team, hp > 0, name.to_owned())))
        })
        .collect::<Option<Roster>>()
        .unwrap_or_default()
}

#[derive(Clone, PartialEq)]
pub(crate) struct Scope {
    game: GsiGameVersion,
    map: String,
    pov: String,
    team: u8,
    round: u8,
}

// A successful log match buys one short poll, not a victim or a weapon.
// Only a live Legacy watcher can extend this permission across a POV change.
pub(crate) struct LogPair {
    pub(super) scope: Scope,
    pub(super) at: Instant,
    pub(super) legacy_provider: Option<String>,
}

impl Scope {
    pub(super) fn same_legacy_session(&self, paired: &Self) -> bool {
        self.game == GsiGameVersion::CsgoLegacy && paired.game == self.game
            && !self.map.is_empty() && self.map == paired.map
            && self.team != 0 && paired.team != 0 && !self.pov.is_empty()
            && matches!(self.round.checked_sub(paired.round), Some(0..=2))
    }

    // This grants a single short poll, never a transfer of weapon evidence.
    // Legacy switches sides on the first frame of the next round.
    pub(super) fn follows_legacy_round(&self, previous: &Self) -> bool {
        self.game == GsiGameVersion::CsgoLegacy && previous.game == self.game
            && previous.round.checked_add(1) == Some(self.round)
            && !self.map.is_empty() && self.map == previous.map
            && !self.pov.is_empty() && self.pov == previous.pov
            && self.team != 0 && previous.team != 0
    }

    pub(super) fn new(
        game: GsiGameVersion,
        map: &str,
        pov: &str,
        team: Option<&TeamClass>,
        round: u8,
    ) -> Self {
        let team = match team {
            Some(TeamClass::T) => 2,
            Some(TeamClass::CT) => 3,
            _ => 0,
        };
        Self {
            game,
            map: map.into(),
            pov: pov.into(),
            team,
            round,
        }
    }
}

fn unique_death(before: &Roster, after: &Roster, scope: &Scope) -> Option<String> {
    if scope.team == 0 || before.len() != after.len() || after.get(&scope.pov)?.0 != scope.team {
        return None;
    }
    let mut victim = None;
    for (id, (team, alive, name)) in after {
        let (old_team, was_alive, old_name) = before.get(id)?;
        if old_team != team || old_name != name || (!was_alive && *alive) {
            return None;
        }
        if *team != scope.team && *was_alive && !alive {
            if victim.is_some() {
                return None;
            }
            victim = Some(name.clone());
        }
    }
    victim
}

struct Hint {
    at: Instant,
    ordinal: u16,
    headshot: bool,
    name: String,
}

#[derive(Default)]
pub(crate) struct Tracker {
    scope: Option<Scope>,
    players: Roster,
    last: Option<Instant>,
    count: u16,
    hints: Vec<Hint>,
}

impl Tracker {
    pub(crate) fn record(
        &mut self,
        game: GsiGameVersion,
        attacker: &str,
        team: u8,
        ordinal: u16,
        headshot: bool,
        name: &str,
        now: Instant,
    ) {
        let Some(scope) = &self.scope else { return };
        if scope.game != game
            || scope.pov != attacker
            || scope.team != team
            || team == 0
            || ordinal <= self.count
            || attacker.parse::<u64>().unwrap_or(0) == 0
        {
            return;
        }
        let Some(name) = clean(name) else { return };
        self.hints
            .retain(|h| now.saturating_duration_since(h.at) < Duration::from_millis(400));
        if self.hints.len() < 32 {
            self.hints.push(Hint {
                at: now,
                ordinal,
                headshot,
                name: name.into(),
            });
        }
    }

    pub(super) fn advance(
        &mut self,
        scope: Scope,
        roster: Roster,
        count: u16,
        single: Option<bool>,
        now: Instant,
        reset: bool,
    ) -> Option<String> {
        let continuous = !reset
            && self.scope.as_ref() == Some(&scope)
            && self
                .last
                .is_some_and(|prev| now >= prev && now - prev < Duration::from_secs(16));
        if !continuous || count < self.count {
            self.hints.clear();
        }
        let result = single.and_then(|hs| {
            if !continuous || self.count.checked_add(1) != Some(count) {
                return None;
            }
            let death = if now.duration_since(self.last?) <= Duration::from_secs(2) {
                unique_death(&self.players, &roster, &scope)
            } else {
                None
            };
            let mut matches = self.hints.iter().filter(|h| {
                h.ordinal == count
                    && now.saturating_duration_since(h.at) < Duration::from_millis(400)
            });
            if let Some(hint) = matches.next() {
                if hint.headshot != hs
                    || matches.any(|h| h.name != hint.name || h.headshot != hs)
                {
                    return None;
                }
                if let Some(name) = death {
                    // SourceMod escapes its field delimiter. Keep the original spelling
                    // when the roster agrees; conflicting sources are not a safe match.
                    return (name == hint.name
                        || (scope.game == GsiGameVersion::CsgoLegacy
                            && name.replace('|', "/") == hint.name))
                        .then_some(name);
                }
                return Some(hint.name.clone());
            }
            death
        });
        self.hints.retain(|h| {
            h.ordinal > count && now.saturating_duration_since(h.at) < Duration::from_millis(400)
        });
        self.count = count;
        self.last = Some(now);
        self.scope = Some(scope);
        self.players = roster;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use GsiGameVersion::{Cs2, CsgoLegacy};
    use serde_json::json;

    fn frame(a: u8, b: u8) -> Roster {
        roster(&json!({"allplayers":{
            "1":{"name":"POV","team":"CT","state":{"health":100}},
            "2":{"name":"中文玩家","team":"T","state":{"health":a}},
            "3":{"name":"Roger","team":"T","state":{"health":b}}
        }}))
    }

    fn scope(game: GsiGameVersion) -> Scope {
        Scope::new(game, "de_dust2", "1", Some(&TeamClass::CT), 4)
    }

    #[test]
    fn legacy_team_aliases_and_spectators_do_not_hide_the_victim() {
        let snapshot = |hp| roster(&json!({"AllPlayers":{
            "1":{"name":"POV","team":"counter-terrorists","state":{"health":"90"}},
            "2":{"Name":"目标","Team":"terrorists","State":{"Health":hp}},
            "3":{"team":"spectator"}
        }}));
        assert_eq!(unique_death(&snapshot("90"), &snapshot("0"), &scope(CsgoLegacy)).as_deref(), Some("目标"));
    }

    #[test]
    fn conflicting_single_death_and_log_must_not_label_the_wrong_player() {
        for game in [Cs2, CsgoLegacy] {
            let now = Instant::now();
            let mut tracker = Tracker::default();
            tracker.advance(scope(game), frame(100, 100), 0, None, now, true);
            tracker.record(game, "1", 3, 1, false, "Roger", now);
            assert_eq!(tracker.advance(scope(game), frame(0, 100), 1, Some(false), now, false), None);
        }
    }

    #[test]
    fn legacy_bridge_targets_work_without_roster_and_preserve_original_spelling() {
        use crate::infrastructure::legacy_bridge::parse_target;
        for (team, side) in [(2, TeamClass::T), (3, TeamClass::CT)] {
            let now = Instant::now();
            let mut tracker = Tracker::default();
            let pov = "76561198000000000";
            let view = || Scope::new(CsgoLegacy, "de_dust2", pov, Some(&side), 2);
            let snapshot = |alive| Roster::from([
                (pov.into(), (team, true, "Me".into())),
                ("2".into(), (5-team, alive, "战队|玩家".into())),
            ]);
            tracker.advance(view(), snapshot(true), 0, None, now, true);
            for ordinal in 1..=2 {
                let line = format!("L 12/27/2026 - 13:34:15: TARGET|{pov}|{team}|{ordinal}|1|战队/玩家");
                let (id, team, count, hs, name) = parse_target(&line).unwrap();
                tracker.record(CsgoLegacy, id, team, count, hs, name, now);
                let roster = if ordinal == 1 { snapshot(false) } else { Roster::new() };
                let result = tracker.advance(view(), roster, ordinal, Some(true), now, false);
                assert_eq!(result.as_deref(), Some(if ordinal == 1 { "战队|玩家" } else { "战队/玩家" }));
            }
            assert_eq!(tracker.advance(view(), Roster::new(), 3, Some(true), now, false), None);
        }
    }

    #[test]
    fn one_enemy_death_requires_a_stable_complete_roster() {
        for game in [Cs2, CsgoLegacy] {
            let mut tracker = Tracker::default();
            let now = Instant::now();
            assert_eq!(
                tracker.advance(scope(game), frame(100, 100), 0, None, now, true),
                None
            );
            assert_eq!(
                tracker
                    .advance(scope(game), frame(0, 100), 1, Some(false), now, false)
                    .as_deref(),
                Some("中文玩家")
            );
            assert_eq!(
                tracker
                    .advance(scope(game), frame(0, 0), 2, Some(true), now, false)
                    .as_deref(),
                Some("Roger")
            );
            assert_eq!(
                tracker.advance(scope(game), frame(0, 0), 3, Some(true), now, false),
                None
            );
        }
        let before = frame(100, 100);
        let mut missing = frame(0, 100);
        missing.remove("3");
        let mut swapped = frame(0, 100);
        swapped.get_mut("2").unwrap().0 = 3;
        for after in [missing, swapped, frame(0, 0), Roster::new()] {
            assert_eq!(unique_death(&before, &after, &scope(Cs2)), None);
        }
        assert!(roster(&json!({"allplayers":{"2":{"name":"A","team":"T","state":{}}}})).is_empty());
    }

    #[test]
    fn verified_log_wins_once_and_cannot_move_to_next_kill() {
        for game in [Cs2, CsgoLegacy] {
            let mut tracker = Tracker::default();
            let now = Instant::now();
            tracker.advance(scope(game), frame(100, 100), 0, None, now, true);
            tracker.record(game, "1", 3, 1, true, "Roger", now);
            assert_eq!(
                tracker
                    .advance(scope(game), frame(0, 0), 1, Some(true), now, false)
                    .as_deref(),
                Some("Roger")
            );
            tracker.record(game, "1", 3, 1, true, "Late", now);
            assert_eq!(
                tracker.advance(scope(game), frame(0, 0), 2, Some(true), now, false),
                None
            );
        }
    }

    #[test]
    fn reject_stale_conflicting_or_wrong_log_sources() {
        let now = Instant::now();
        for case in 0..8 {
            let mut t = Tracker::default();
            t.advance(scope(Cs2), Roster::new(), 0, None, now, true);
            t.record(
                if case == 0 { CsgoLegacy } else { Cs2 },
                if case == 1 { "9" } else { "1" },
                if case == 2 { 2 } else { 3 },
                if case == 3 { 2 } else { 1 },
                case == 4,
                "A",
                now,
            );
            if case == 5 {
                t.record(Cs2, "1", 3, 1, false, "B", now);
            }
            let at = if case == 6 {
                now + Duration::from_millis(500)
            } else {
                now
            };
            assert_eq!(
                t.advance(scope(Cs2), Roster::new(), 1, Some(false), at, case == 7),
                None
            );
        }
    }

    #[test]
    fn no_guess_on_switch_reset_stale_frame_or_multiple_kills() {
        let now = Instant::now();
        for case in 0..7 {
            let mut t = Tracker::default();
            t.advance(scope(Cs2), frame(100, 100), 0, None, now, true);
            let mut next = scope(Cs2);
            match case {
                0 => next.round += 1,
                1 => next.pov = "4".into(),
                2 => next.game = CsgoLegacy,
                3 => next.map = "de_mirage".into(),
                _ => {}
            }
            let at = if case == 4 {
                now + Duration::from_secs(3)
            } else {
                now
            };
            assert_eq!(
                t.advance(
                    next,
                    frame(0, 100),
                    if case == 5 { 2 } else { 1 },
                    Some(false),
                    at,
                    case == 6
                ),
                None
            );
        }
    }
}
