//! R13: controlled-kill identity and ordering under delayed/duplicate inputs.
use super::*;
use tokio::time::{sleep, timeout};

const OTHER: &str = "76561197960265866";
const WATCHED: &str = "76561197960265852";

async fn config(app: &Arc<AppState>, watch: bool, replay: bool) {
    let request = serde_json::from_value(json!({
        "spectated_player_enabled": watch,
        "replay_enabled": replay,
        "controlled_bot_enabled": true,
    }))
    .unwrap();
    let _ = set_spectator_settings(State(app.clone()), axum::Json(request)).await;
}

fn mark_log_active(app: &AppState, legacy_game: bool) {
    let activity = if legacy_game {
        &app.last_legacy_bridge_activity_unix_ms
    } else {
        &app.last_cs2_local_bridge_activity_unix_ms
    };
    activity.store(
        app.last_gsi_post_unix_ms.load(Ordering::Relaxed),
        Ordering::Relaxed,
    );
}

async fn mirrored(app: &Arc<AppState>, line: &str) {
    mark_log_active(app, true);
    legacy::simulate_log(app.clone(), &[line, line]).await;
}

fn controlled(id: &str, actor: &str, team: u8) -> String {
    format!(
        "L 12/29/2026 - 20:00:00: DEATH|controlled=1|controlled_bot_uid=16|controlled_count=1|enemies_alive_after=3|attacker_uid=2|attacker_client=2|attacker_auth={id}|attacker_name={actor}|attacker_bot=0|victim_uid=5|victim_client=5|victim_auth=BOT|victim_name=Target|weapon=awp|headshot=1|attacker_team={team}|penetrated=1"
    )
}

#[tokio::test]
async fn bridge_checks_controller_identity_even_with_a_matching_name() {
    for pov in ["local", "watch", "replay", "watch_off"] {
        let (current, actor) = if pov == "local" {
            (ID, "A")
        } else {
            (WATCHED, "Watched")
        };
        for (who, id, name, team) in [
            ("current", current, actor, 2),
            ("teammate", OTHER, "OtherPlayer", 2),
            ("enemy", OTHER, "OtherPlayer", 3),
            ("same_name", OTHER, actor, 2),
        ] {
            let app = isolated();
            let mut v = frame(true);
            v["player"]["name"] = json!(actor);
            v["player"]["steamid"] = json!(current);
            if pov == "replay" {
                v["player"]["spectarget"] = json!(current);
            }
            config(&app, pov != "watch_off", true).await;
            send(&app, &v).await;
            mirrored(&app, &controlled(id, name, team)).await;
            let expected = usize::from(who == "current" && matches!(pov, "local" | "watch"));
            assert_eq!(events(&app).await.len(), expected, "pov={pov} actor={who}");
        }
    }
    println!("KC_METRIC controller_identity=16");
}

#[tokio::test]
async fn legacy_delayed_confirmation_never_steals_another_players_grenade() {
    for gap in [0, 250, 650, 900] {
        for same_actor in [true, false] {
            let app = isolated();
            let mut v = frame(true);
            send(&app, &v).await;
            let line = if same_actor {
                controlled(ID, "A", 2)
            } else {
                controlled(OTHER, "OtherPlayer", 2)
            };
            mirrored(&app, &line).await;
            assert_eq!(
                events(&app).await.len(),
                usize::from(same_actor),
                "foreign DEATH"
            );
            sleep(Duration::from_millis(gap)).await;
            if !same_actor {
                mirrored(
                    &app,
                    &format!("L test: KC4|kill|{ID}|2|A|1|hegrenade|0|Victim|0|104"),
                )
                .await;
            }
            v["player"]["state"]["round_kills"] = json!(1);
            v["player"]["state"]["round_killhs"] = json!(u8::from(same_actor));
            send(&app, &v).await;
            let hits = events(&app).await;
            assert_eq!(hits.len(), 1, "same_actor={same_actor} gap={gap}");
            assert_eq!(
                (
                    hits[0].is_wallshot,
                    hits[0].is_headshot,
                    hits[0].is_grenade_kill
                ),
                (same_actor, same_actor, !same_actor),
                "same_actor={same_actor} gap={gap}"
            );
        }
    }
    println!("KC_METRIC legacy_control_spacing=8 delays_ms=0,250,650,900");
}

#[tokio::test]
async fn cs2_delayed_takeover_confirmation_and_unrelated_kill() {
    for toggle in [false, true] {
        for gap in [0, 650, 900, 1150, 1500] {
            for same in [true, false] {
                let app = isolated();
                let mut v = frame(false);
                send(&app, &v).await;
                let attacker = if same { "123" } else { "889" };
                let suicide = format!(
                    r#"L 15:16:31: "A<0><[U:1:{attacker}]><TERRORIST>" [1 2 3] committed suicide with "world""#
                );
                let shot = KILL
                    .replace("U:1:123", &format!("U:1:{attacker}"))
                    .replace("inferno", "awp")
                    + " (headshot penetrated)";
                cs2::simulate_log(app.clone(), &[&suicide, &shot]).await;
                assert_eq!(events(&app).await.len(), usize::from(same));
                if toggle {
                    config(&app, true, true).await;
                }
                v["player"]["state"]["round_kills"] = json!(1);
                v["player"]["state"]["round_killhs"] = json!(u8::from(same));
                // Either a late confirmation of our shot or a NEW personal kill
                // after a foreign shot. Only the former has an old weapon hint.
                crate::diagnostics::FRAME_TIME
                    .with(|c| c.set(Some(Instant::now() + Duration::from_millis(gap))));
                if !same {
                    cs2::simulate_log(app.clone(), &[KILL]).await;
                }
                send(&app, &v).await;
                crate::diagnostics::FRAME_TIME.with(|c| c.set(None));
                let h = events(&app).await;
                assert_eq!(h.len(), 1, "toggle={toggle} same_actor={same} gap={gap}");
                assert_eq!(
                    (h[0].is_wallshot, h[0].is_headshot, h[0].is_grenade_kill),
                    (same, same, !same),
                    "toggle={toggle} same_actor={same} gap={gap}"
                );
            }
        }
    }
    println!("KC_METRIC cs2_control_spacing=20 delays_ms=0,650,900,1150,1500");
}

#[tokio::test]
async fn ordinary_kc4_after_death_still_requires_a_gsi_increment() {
    for with_gsi in [true, false] {
        for weapon in ["hegrenade", "inferno"] {
            let app = isolated();
            let mut v = frame(true);
            send(&app, &v).await;
            for (health, deaths) in [(0, 2), (100, 2), (0, 3)] {
                v["player"]["state"]["health"] = json!(health);
                v["player"]["match_stats"]["deaths"] = json!(deaths);
                send(&app, &v).await;
            }
            mirrored(
                &app,
                &format!("L test: KC4|kill|{ID}|2|A|1|{weapon}|0|Victim|0|101"),
            )
            .await;
            if with_gsi {
                v["player"]["state"]["round_kills"] = json!(1);
            }
            send(&app, &v).await;
            send(&app, &v).await;
            let hits = events(&app).await;
            let kills = hits
                .iter()
                .filter(|h| h.event_kind.as_deref() == Some("kill"))
                .count();
            let grenades = hits.iter().filter(|h| h.is_grenade_kill).count();
            let expected = usize::from(with_gsi);
            assert_eq!(
                (kills, grenades),
                (expected, expected),
                "{weapon} increment={with_gsi}"
            );
        }
    }
}

#[tokio::test]
async fn full_money_c4_cancel_and_bridge_races() {
    for (team, team_id, begin, end, event) in [
        ("T", 2, "planting", "planted", "bomb_plant"),
        ("CT", 3, "defusing", "defused", "bomb_defuse"),
    ] {
        for first in [true, false] {
            for controlled in [0, 1] {
                for (actor, auth, name) in [
                    (ID, ID, "A"),
                    (ID, "unknown", "A"),
                    (ID, "BOT", "A"),
                    (OTHER, OTHER, "A"),
                    (OTHER, OTHER, "Other"),
                    (OTHER, "BOT", "Other"),
                ] {
                    let app = isolated();
                    let mut v = frame(true);
                    v["player"]["team"] = json!(team);
                    v["player"]["state"]["money"] = json!(16000);
                    send(&app, &v).await;
                    for step in [
                        begin,
                        if team == "CT" { "planted" } else { "carried" },
                        begin,
                    ] {
                        v["bomb"] = json!({"state":step,"player":actor,"position":"0 0 0"});
                        send(&app, &v).await;
                        assert_eq!(app.events.latest_cursor(), 0);
                    }
                    let line = format!(
                        "L test: KC4|{event}|{auth}|{team_id}|{name}|0||0||{controlled}|107"
                    );
                    if first {
                        mirrored(&app, &line).await;
                    }
                    config(&app, true, true).await;
                    v["bomb"]["state"] = json!(end);
                    send(&app, &v).await;
                    if !first {
                        mirrored(&app, &line).await;
                    }
                    send(&app, &v).await;
                    let hits = events(&app).await;
                    assert_eq!(
                        hits.len(),
                        usize::from(actor == ID),
                        "{event} first={first} controlled={controlled} auth={auth} name={name}"
                    );
                    assert!(hits.iter().all(|x| x.event_kind.as_deref() == Some(event)));
                }
            }
        }
    }
    println!("KC_METRIC full_money_c4_races=48");
}

#[tokio::test]
async fn late_labels_under_concurrent_sync() {
    for leg in [false, true] {
        for delay in [0, 9, 25, 40] {
            for (hs, penetrated) in [(true, true), (false, true), (true, false), (false, false)] {
                let app = isolated();
                let mut v = frame(leg);
                send(&app, &v).await;
                mark_log_active(&app, leg);
                v["player"]["state"]["round_kills"] = json!(1);
                v["player"]["state"]["round_killhs"] = json!(u8::from(hs));
                let change = async {
                    sleep(Duration::from_millis(2)).await;
                    config(&app, true, true).await;
                    config(&app, false, false).await;
                    config(&app, true, true).await;
                };
                let log = async {
                    sleep(Duration::from_millis(delay)).await;
                    if leg {
                        let suffix = if penetrated { "|penetrated=1" } else { "" };
                        let line = format!(
                            "L test: KC4|kill|{ID}|2|A|1|ak47|{}|Target|0|123{suffix}",
                            u8::from(hs)
                        );
                        mirrored(&app, &line).await;
                    } else {
                        let mut tags = vec!["noscope"];
                        if hs {
                            tags.push("headshot");
                        }
                        tags.push(if penetrated {
                            "penetrated"
                        } else {
                            "throughsmoke"
                        });
                        let line =
                            format!("{} ({})", KILL.replace("inferno", "ak47"), tags.join(" "));
                        cs2::simulate_log(app.clone(), &[&line, &line]).await;
                    }
                };
                timeout(Duration::from_secs(2), async {
                    tokio::join!(send(&app, &v), change, log);
                })
                .await
                .unwrap();
                send(&app, &v).await;
                v["player"]["state"]["round_kills"] = json!(2);
                app.last_legacy_bridge_activity_unix_ms
                    .store(0, Ordering::Relaxed);
                app.last_cs2_local_bridge_activity_unix_ms
                    .store(0, Ordering::Relaxed);
                send(&app, &v).await;
                let hits = events(&app).await;
                assert_eq!(hits.len(), 2, "legacy={leg} delay={delay}");
                assert_eq!(
                    (hits[0].is_wallshot, hits[0].is_headshot),
                    (penetrated, hs),
                    "legacy={leg} delay={delay}"
                );
                assert!(!hits[1].is_wallshot && !hits[1].is_headshot);
            }
        }
    }
    println!("KC_METRIC late_labels_under_sync=32 delays_ms=0,9,25,40");
}

fn v6(weapon: &str) -> String {
    let record = controlled(ID, "A", 2)
        .replace("weapon=awp|headshot=1", &format!("weapon={weapon}|headshot=0"))
        .replace("|penetrated=1", "");
    format!("{record}|posthumous=1|tick=1001|controlled_bot_auth=BOT|controlled_bot_name=Mike|attacker_unique=1|bot_unique=1")
}

#[tokio::test]
async fn v6_posthumous_control_multikill_with_mirrors() {
    for weapon in ["inferno", "hegrenade"] {
        for with_gsi in [false, true] {
            let app = isolated();
            let mut v = frame(true);
            send(&app, &v).await;
            for (health, deaths) in [(0, 2), (100, 2), (0, 3)] {
                v["player"]["state"]["health"] = json!(health);
                v["player"]["match_stats"]["deaths"] = json!(deaths);
                send(&app, &v).await;
            }
            let first = v6(weapon);
            let second = first.replace("victim_uid=5", "victim_uid=6")
                .replace("controlled_count=1", "controlled_count=2");
            mirrored(&app, &first).await;
            mirrored(&app, &second).await;
            if with_gsi { v["player"]["state"]["round_kills"] = json!(2); }
            send(&app, &v).await;
            mirrored(&app, &first.replace("20:00:00", "20:00:03")).await;
            mirrored(&app, &second).await;
            let hits = events(&app).await;
            let kills: Vec<_> = hits.iter().filter(|e| e.event_kind.as_deref() == Some("kill")).collect();
            assert_eq!(kills.len(), 2, "{weapon} with_gsi={with_gsi}");
            assert!(kills.iter().all(|e| e.is_grenade_kill && !e.is_wallshot));
        }
    }
    println!("KC_METRIC bridge_v6_posthumous=4");
}

#[tokio::test]
async fn v6_unique_names_and_mod_bot_pov() {
    let unknown = v6("inferno").replace(ID, "unknown");
    let other = v6("inferno").replace(ID, OTHER);
    for (local, line, expected) in [
        (true, unknown.clone(), 1),
        (true, unknown.replace("attacker_unique=1", "attacker_unique=0"), 0),
        (true, unknown.replace("|attacker_team=2", ""), 0),
        (true, unknown.replace("attacker_team=2", "attacker_team=3"), 0),
        (true, other.replace("bot_auth=BOT", &format!("bot_auth={ID}")), 0),
        (true, v6("awp"), 0),
        (false, other.clone(), 1),
        (false, other.replace("bot_unique=1", "bot_unique=0"), 0),
        (false, other.replace("bot_auth=BOT", &format!("bot_auth={OTHER}")), 0),
        (false, other.replace("bot_auth=BOT", &format!("bot_auth={WATCHED}")), 1),
    ] {
        let app = isolated();
        let mut v = frame(true);
        if !local {
            v["player"]["steamid"] = json!(WATCHED);
            v["player"]["name"] = json!("Mike");
        }
        config(&app, true, true).await;
        send(&app, &v).await;
        mirrored(&app, &line).await;
        assert_eq!(events(&app).await.len(), expected, "{line}");
    }
    println!("KC_METRIC bridge_v6_actor_fallback=10");
}

#[tokio::test]
async fn v6_delayed_death_after_gsi_does_not_replay() {
    for gap in [100, 300] {
        let app = isolated();
        let mut v = frame(true);
        send(&app, &v).await;
        mark_log_active(&app, true);
        v["player"]["state"]["round_kills"] = json!(1);
        v["player"]["state"]["round_killhs"] = json!(1);
        send(&app, &v).await;
        assert_eq!(events(&app).await.len(), 1);
        sleep(Duration::from_millis(gap)).await;
        let first = v6("awp").replace("posthumous=1", "posthumous=0")
            .replace("headshot=0", "headshot=1") + "|round_ordinal=1|penetrated=1";
        mirrored(&app, &first).await;
        assert_eq!(events(&app).await.len(), 1, "GSI first gap={gap}");
        let next = first.replace("victim_uid=5", "victim_uid=6")
            .replace("round_ordinal=1", "round_ordinal=2")
            .replace("controlled_count=1", "controlled_count=2");
        mirrored(&app, &next).await;
        assert_eq!(events(&app).await.len(), 2);
    }
}

#[tokio::test]
async fn v6_grenade_batch_during_or_after_gsi_poll() {
    for delay in [12, 150] {
        let app = isolated();
        let mut v = frame(true);
        send(&app, &v).await;
        mark_log_active(&app, true);
        v["player"]["state"]["round_kills"] = json!(2);
        let log = async {
            sleep(Duration::from_millis(delay)).await;
            let first = v6("inferno") + "|round_ordinal=1";
            let second = first.replace("victim_uid=5", "victim_uid=6")
                .replace("controlled_count=1", "controlled_count=2")
                .replace("round_ordinal=1", "round_ordinal=2");
            legacy::simulate_log(app.clone(), &[&first, &second, &first, &second]).await;
        };
        tokio::join!(send(&app, &v), log);
        send(&app, &v).await;
        let kills = events(&app).await;
        // CF now emits one presentation per verified same-tick fire batch.
        // Late bridge confirmation must not replay the GSI batch either.
        assert_eq!(kills.len(), 1, "gap={delay}");
        if delay < 65 {
            assert!(kills[0].is_grenade_kill);
            assert_eq!(kills[0].money_reward, 600);
        }
        assert_eq!(kills.last().unwrap().kill_count, 2);
    }
}

// The runner passes only the fixed R12 corpus, never unrelated local recordings.
// Compare every public event field without dumping private players/IDs on failure.
#[tokio::test]
#[ignore = "requires all 18 R12 recordings via Run-AllRegression.ps1"]
async fn r13_capture_differential() {
    let names = std::env::var("KC_R13_CAPTURES").unwrap();
    let ids: std::collections::BTreeSet<_> = names.split(';').collect();
    assert_eq!(ids.len(), 18);
    capture_differential(ids.iter().copied(), 8443).await;
}

#[tokio::test]
#[ignore = "requires the three R13 recordings via Run-AllRegression.ps1"]
async fn r14_capture_differential() {
    let ids = ["56188-1798549229752", "37980-1798550471426", "55736-1798550498151"];
    capture_differential(ids.into_iter(), 1354).await;
}

#[tokio::test]
#[ignore = "requires the R14 Legacy server recording via Run-AllRegression.ps1"]
async fn r15_capture_differential() {
    capture_differential(["49368-1798600200376"].into_iter(), 317).await;
}

pub(super) async fn capture_differential<'a>(ids: impl ExactSizeIterator<Item = &'a str>, expected_frames: usize) {
    // FRAME_TIME drives GSI evidence, but round settlement uses Tokio timers.
    // Every caller has its own current-thread test runtime.
    tokio::time::pause();
    let dir = std::path::PathBuf::from(std::env::var_os("KC_FIELD_DIR").unwrap());
    let captures = ids.len();
    let mut frames = 0;
    let mut writes = 0;
    let mut total = 0;
    let mut kinds = std::collections::BTreeMap::new();
    for (index, id) in ids.enumerate() {
        assert!(id.bytes().all(|b| b.is_ascii_digit() || b == b'-'));
        let reference = isolated();
        let sync = isolated();
        config(&reference, true, true).await;
        config(&sync, true, true).await;
        let start = Instant::now();
        let input = std::fs::read_to_string(dir.join(format!("replay-{id}.jsonl"))).unwrap();
        let mut elapsed_ms = 0;
        let first_frame = frames;
        for raw in input.lines() {
            let mut row: Value = serde_json::from_str(raw).unwrap();
            if !row["gsi"].is_object() {
                continue;
            }
            let ms = row["ms"].as_u64().unwrap();
            // Let both sides arm their timers before jumping to the next
            // frame. Drain timer wakeups before injecting new input.
            tokio::task::yield_now().await;
            tokio::time::advance(Duration::from_millis(ms.saturating_sub(elapsed_ms))).await;
            tokio::task::yield_now().await;
            tokio::task::yield_now().await;
            elapsed_ms = elapsed_ms.max(ms);
            crate::diagnostics::FRAME_TIME.with(|c| c.set(Some(start + Duration::from_millis(ms))));
            let game = serde_json::from_value::<GsiGameVersion>(row["game"].take())
                .unwrap()
                .as_u8();
            row["gsi"]["auth"] = json!({"token":crate::infrastructure::auth::GSI_AUTH_TOKEN});
            for app in [&reference, &sync] {
                app.gsi_game_version.store(game, Ordering::Relaxed);
                send(app, &row["gsi"]).await;
            }
            // Keep the active remote option enabled: turning it off intentionally
            // rebases that feed, which is covered in settings_sync.rs.
            let (local, replay) = {
                let state = sync.mutable.read().await;
                (state.local_pov, state.replay_pov)
            };
            if local {
                config(&sync, false, false).await;
                config(&sync, false, true).await;
                writes += 2;
            } else {
                config(&sync, !replay, replay).await;
                writes += 1;
            }
            config(&sync, true, true).await;
            writes += 1;
            frames += 1;
        }
        crate::diagnostics::FRAME_TIME.with(|c| c.set(None));
        sleep(Duration::from_millis(250)).await;
        let before = events(&reference).await;
        let after = events(&sync).await;
        // Compare consecutive runs without writing names, IDs or raw GSI.
        let summaries: Vec<_> = before.iter().map(crate::diagnostics::summary).collect();
        println!("KC_SEQUENCE {} {} {}", index + 1, frames - first_frame, Value::Array(summaries));
        assert_eq!(before.len(), after.len(), "capture {}", index + 1);
        for (n, (a, b)) in before.iter().zip(&after).enumerate() {
            assert!(
                serde_json::to_value(a).unwrap() == serde_json::to_value(b).unwrap(),
                "capture {} event {} changed after settings sync",
                index + 1,
                n + 1
            );
            *kinds
                .entry(a.event_kind.as_deref().unwrap_or("").to_owned())
                .or_insert(0usize) += 1;
        }
        total += before.len();
    }
    assert_eq!(frames, expected_frames);
    assert!(total > 0);
    println!(
        "KC_METRIC differential_captures={captures} frames={frames} writes={writes} events={total} kinds={kinds:?}"
    );
}
