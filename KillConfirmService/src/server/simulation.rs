use super::*;
use crate::infrastructure::{cs2_local_bridge as cs2, legacy_bridge as legacy};
use crate::state::{AudioDevice, KillEvent};
use clap::Parser;
use serde_json::{Value, json};
use std::sync::atomic::Ordering;
use std::time::Instant;

mod field;
mod interfaces;
mod r13;
mod r14;
mod r15;
mod r15_edges;
mod r16;
mod r16_defuse;
mod r16_edges;
mod r17;
mod r17_edges;
mod r18;
mod r19;
mod r20;
mod r21;
mod r22;
mod r23;
mod r24;
mod settings_sync;

const ID: &str = "76561197960265851";
const KILL: &str = r#"L 15:16:43: "A<0><[U:1:123]><TERRORIST>" [1 2 3] killed "B<4><BOT><CT>" [4 5 6] with "inferno""#;
const BRIDGE: &str = "L 01:28:38: DEATH|controlled=1|controlled_bot_uid=16|controlled_count=1|enemies_alive_after=3|attacker_uid=2|attacker_name=A|victim_name=B|weapon=hegrenade|headshot=0";

fn isolated() -> Arc<AppState> {
    let args = Args::parse_from(["regression"]);
    let preset = Preset {
        manifest: None,
        preset_name: "crossfire".into(),
        display_name: "offline".into(),
        master_name: "crossfire".into(),
        variant: None,
        base_dir: String::new(),
    };
    create_state(
        &args,
        String::new(),
        AudioDevice(None),
        "silent",
        preset,
        broadcast::channel(1).0,
    )
}

fn frame(legacy: bool) -> Value {
    let mut v = crate::gsi::gsi_sanitizer_tests::sample_payload();
    v["auth"] = json!({"token": crate::infrastructure::auth::GSI_AUTH_TOKEN});
    v["provider"] = json!({"name":"Counter-Strike: Global Offensive", "appid":730,
        "steamid":ID,"timestamp":1700000000,"version":if legacy {13881} else {14202}});
    v["map"]["round"] = json!(2);
    v["map"]["mode"] = json!("competitive");
    v["map"]["round_wins"] = json!({});
    v["map"]["team_ct"]["score"] = json!(1);
    v["map"]["team_t"]["score"] = json!(1);
    v["round"] = json!({"phase":"live"});
    v["player"]["steamid"] = json!(ID);
    v["player"]["name"] = json!("A");
    v["player"]["team"] = json!("T");
    v["player"]["state"]["money"] = json!(2000);
    v["player"]["weapons"] =
        json!({"weapon_0":{"name":"weapon_knife_t","type":"Knife","state":"active"}});
    v
}

async fn send(app: &Arc<AppState>, v: &Value) {
    let result = update(State(app.clone()), serde_json::to_vec(v).unwrap().into()).await;
    assert!(matches!(result, Ok(StatusCode::OK)), "rejected GSI frame");
}

async fn events(app: &AppState) -> Vec<KillEvent> {
    let Some(batch) = app.events.wait_for_events(0, Duration::ZERO).await else {
        return vec![];
    };
    assert_eq!(batch.dropped, 0);
    batch.events.into_iter().map(|e| e.event).collect()
}

async fn pure(legacy: bool) {
    let app = isolated();
    let mut v = frame(legacy);
    send(&app, &v).await;
    assert_eq!(
        app.mutable.read().await.last_effective_gsi_game_version,
        Some(if legacy {
            GsiGameVersion::CsgoLegacy
        } else {
            GsiGameVersion::Cs2
        })
    );
    v["player"]["state"]["round_kills"] = json!(1);
    v["player"]["state"]["money"] = json!(3500);
    send(&app, &v).await;
    send(&app, &v).await;
    let hits = events(&app).await;
    assert_eq!(hits.len(), 1);
    assert!(hits[0].is_knife_kill && !hits[0].is_grenade_kill);
    assert!(!hits[0].is_wallshot);
    v["player"]["match_stats"]["assists"] = json!(2);
    send(&app, &v).await;
    assert_eq!(events(&app).await.iter().filter(|e| e.is_assist).count(), 1);
}

#[tokio::test]
async fn cs2_gsi_only() {
    pure(false).await
}
#[tokio::test]
async fn legacy_gsi_only() {
    pure(true).await
}

#[tokio::test]
async fn wallshot_single_gsi_increment_both_games_and_no_carry_over() {
    for is_legacy in [false, true] {
        let app = isolated();
        let mut v = frame(is_legacy);
        send(&app, &v).await;
        if is_legacy {
            app.last_legacy_bridge_activity_unix_ms.store(app.last_gsi_post_unix_ms.load(Ordering::Relaxed), Ordering::Relaxed);
            let line = format!("L replay: KC4|kill|{ID}|2|A|1|awp|1|Target|0|123|penetrated=1");
            legacy::simulate_log(app.clone(), &[&line, &line]).await;
        } else {
            let line = KILL.replace("inferno", "awp") + " (headshot noscope penetrated)";
            cs2::simulate_log(app.clone(), &[r#"L 15:16:41: World triggered "Round_Start""#, &line]).await;
        }
        v["player"]["state"]["round_kills"] = json!(1);
        v["player"]["state"]["round_killhs"] = json!(1);
        send(&app, &v).await;
        send(&app, &v).await;
        v["player"]["state"]["round_kills"] = json!(2);
        send(&app, &v).await;
        let hits = events(&app).await;
        assert_eq!(hits.len(), 2);
        assert!(hits[0].is_wallshot && hits[0].is_headshot && !hits[0].is_knife_kill, "Legacy={is_legacy}");
        assert_eq!(hits[0].money_reward, 100);
        assert!(!hits[1].is_wallshot && !hits[1].is_headshot);
    }
}

#[tokio::test]
async fn wallshot_after_quiet_log_matches_only_once_in_both_games() {
    for legacy_game in [false, true] {
        let app = isolated();
        let mut v = frame(legacy_game);
        send(&app, &v).await;
        let activity = if legacy_game {
            &app.last_legacy_bridge_activity_unix_ms
        } else {
            &app.last_cs2_local_bridge_activity_unix_ms
        };
        let mut tail = cs2::TailState::default();
        let now = app.last_gsi_post_unix_ms.load(Ordering::Relaxed);
        activity.store(now, Ordering::Relaxed);
        let first = KILL.replace("inferno", "ak47");
        if legacy_game {
            legacy::simulate_log(app.clone(), &[&format!("L test: KC4|kill|{ID}|2|A|1|ak47|0|B|0|10")]).await;
        } else {
            tail.process_batch(&app, &[r#"L 15:16:41: World triggered "Round_Start""#.into(), first.clone()]).await;
        }
        v["player"]["state"]["round_kills"] = json!(1);
        send(&app, &v).await;
        activity.store(now - 60_000, Ordering::Relaxed);
        v["player"]["state"]["round_kills"] = json!(2);
        let late = async {
            tokio::time::sleep(Duration::from_millis(15)).await;
            if legacy_game {
                activity.store(now, Ordering::Relaxed);
                let line = format!("L test: KC4|kill|{ID}|2|A|2|ak47|0|C|0|11|penetrated=1");
                legacy::simulate_log(app.clone(), &[&line, &line]).await;
            } else {
                let line = first.replace("B<4>", "C<5>") + " (penetrated)";
                tail.process_batch(&app, &[line.clone(), line]).await;
            }
        };
        tokio::join!(send(&app, &v), late);
        send(&app, &v).await;
        v["player"]["state"]["round_kills"] = json!(3);
        send(&app, &v).await;
        let flags: Vec<_> = events(&app).await.into_iter().map(|k| k.is_wallshot).collect();
        assert_eq!(flags, [false, true, false], "Legacy={legacy_game}");
    }
}

#[tokio::test]
async fn wallshot_no_silent_wait_for_unpaired_or_expired_log() {
    for legacy_game in [false, true] {
        let app = isolated();
        let mut v = frame(legacy_game);
        send(&app, &v).await;
        let activity = if legacy_game { &app.last_legacy_bridge_activity_unix_ms }
            else { &app.last_cs2_local_bridge_activity_unix_ms };
        let now = app.last_gsi_post_unix_ms.load(Ordering::Relaxed);
        // Old files can be discovered without the user playing on that server.
        app.cs2_local_bridge_connected.store(true, Ordering::Relaxed);
        app.legacy_bridge_connected.store(true, Ordering::Relaxed);
        activity.store(now - 60_000, Ordering::Relaxed);
        v["player"]["state"]["round_kills"] = json!(1);
        tokio::time::timeout(Duration::from_millis(40), send(&app, &v)).await.unwrap();
        assert!(app.mutable.read().await.paired_log_scope.is_none());
        if legacy_game {
            legacy::simulate_log(app.clone(), &[&format!("L test: KC4|kill|{ID}|2|A|2|ak47|0|B|0|12")]).await;
        } else {
            app.mutable.write().await.local_evidence.hint_with_wallshot(ID, Some(2), false, "ak47", false);
        }
        activity.store(now, Ordering::Relaxed);
        v["player"]["state"]["round_kills"] = json!(2);
        send(&app, &v).await;
        assert!(app.mutable.read().await.paired_log_scope.is_some());
        activity.store(now - 121_000, Ordering::Relaxed);
        v["player"]["state"]["round_kills"] = json!(3);
        tokio::time::timeout(Duration::from_millis(40), send(&app, &v)).await.unwrap();
        assert!(app.mutable.read().await.paired_log_scope.is_none());
        let hits = events(&app).await;
        assert_eq!(hits.len(), 3);
        assert!(!hits.iter().any(|e| e.is_wallshot));
    }
}

#[tokio::test]
async fn wallshot_quiet_pair_expires_on_miss_or_scope_change() {
    for change in ["pov", "team", "map", "round", "game", "miss"] {
        let app = isolated();
        let mut v = frame(false);
        send(&app, &v).await;
        let first = KILL.replace("inferno", "ak47");
        cs2::simulate_log(app.clone(), &[r#"L 15:16:41: World triggered "Round_Start""#, &first]).await;
        v["player"]["state"]["round_kills"] = json!(1);
        send(&app, &v).await;
        assert!(app.mutable.read().await.paired_log_scope.is_some());
        app.last_cs2_local_bridge_activity_unix_ms.fetch_sub(60_000, Ordering::Relaxed);
        match change {
            "pov" => v["player"]["steamid"] = json!("76561197960265852"),
            "team" => v["player"]["team"] = json!("CT"),
            "map" => v["map"]["name"] = json!("de_r11_other"),
            "round" => v["map"]["round"] = json!(3),
            "game" => v = frame(true),
            "miss" => v["player"]["state"]["round_kills"] = json!(2),
            _ => unreachable!(),
        }
        send(&app, &v).await;
        assert!(app.mutable.read().await.paired_log_scope.is_none(), "{change}");
        if change == "miss" {
            v["player"]["state"]["round_kills"] = json!(3);
            tokio::time::timeout(Duration::from_millis(40), send(&app, &v)).await.unwrap();
            let kills = events(&app).await;
            assert_eq!(kills.len(), 3);
            assert!(!kills.iter().any(|k| k.is_wallshot));
        }
    }
}

#[tokio::test]
async fn legacy_controlled_log_during_hint_wait_suppresses_duplicate() {
    let app = isolated();
    let mut v = frame(true);
    send(&app, &v).await;
    app.last_legacy_bridge_activity_unix_ms.store(app.last_gsi_post_unix_ms.load(Ordering::Relaxed), Ordering::Relaxed);
    v["player"]["state"]["round_kills"] = json!(1);
    let late = async {
        tokio::time::sleep(Duration::from_millis(12)).await;
        let line = BRIDGE.replace("hegrenade", "ak47") + "|penetrated=1";
        legacy::simulate_log(app.clone(), &[&line, &line]).await;
    };
    tokio::join!(send(&app, &v), late);
    send(&app, &v).await;
    assert!(app.mutable.read().await.legacy_pending_kills.is_empty());
    v["player"]["state"]["round_kills"] = json!(2);
    send(&app, &v).await;
    let hits = events(&app).await;
    assert_eq!(hits.len(), 2);
    assert!(hits[0].is_wallshot && !hits[1].is_wallshot);
}

#[tokio::test]
async fn wallshot_late_compound_log_and_merged_victims() {
    for delta in [1, 2] {
        let app = isolated();
        let mut v = frame(false);
        send(&app, &v).await;
        cs2::simulate_log(app.clone(), &[r#"L 15:16:41: World triggered "Round_Start""#]).await;
        v["player"]["state"]["round_kills"] = json!(delta);
        v["player"]["state"]["round_killhs"] = json!(1);
        let late = async {
            tokio::time::sleep(Duration::from_millis(12)).await;
            let line = KILL.replace("inferno", "awp") + " (headshot penetrated)";
            cs2::simulate_log(app.clone(), &[&line]).await;
        };
        tokio::join!(send(&app, &v), late);
        let hits = events(&app).await;
        assert_eq!(hits.len(), 1);
        assert!(hits[0].is_headshot);
        assert_eq!(hits[0].is_wallshot, delta == 1);
    }
}

#[tokio::test]
async fn legacy_burst_requires_full_same_tick_wallshot_proof() {
    let mut cases = 0;
    for (first, second, heads, expected) in [
        ("awp|0|A1|0|131", "awp|0|A2|0|131|penetrated=1", 0, true),
        ("awp|0|A1|0|131", "awp|1|A2|0|131|penetrated=2", 1, true),
        ("awp|1|A1|0|131|penetrated=1", "awp|0|A2|0|131", 1, true),
        ("awp|1|A1|0|131", "awp|0|A2|0|131|penetrated=1", 1, false),
        ("awp|0|A1|0|130", "awp|1|A2|0|131|penetrated=1", 1, false),
        ("awp|0|A1|0|0", "awp|1|A2|0|0|penetrated=1", 1, false),
        ("awp|0|A1|0|131", "ak47|1|A2|0|131|penetrated=1", 1, false),
        ("awp|1|A1|0|131", "awp|1|A2|0|131|penetrated=1", 1, false),
        ("awp|0|A1|0|131", "awp|0|A2|0|131", 0, false),
        ("", "awp|0|A2|0|131|penetrated=1", 0, false),
    ] {
        let app = isolated();
        let mut v = frame(true);
        send(&app, &v).await;
        app.last_legacy_bridge_activity_unix_ms.store(
            app.last_gsi_post_unix_ms.load(Ordering::Relaxed), Ordering::Relaxed);
        let a = format!("L test: KC4|kill|{ID}|2|A|1|{first}");
        let b = format!("L test: KC4|kill|{ID}|2|A|2|{second}");
        v["player"]["state"]["round_kills"] = json!(2);
        v["player"]["state"]["round_killhs"] = json!(heads);
        // The last ordinal can be visible before the rest of the burst.
        legacy::simulate_log(app.clone(), &[&b, &b]).await;
        let delayed = async {
            tokio::time::sleep(Duration::from_millis(10)).await;
            legacy::simulate_log(app.clone(), &[&a, &a]).await;
        };
        tokio::join!(send(&app, &v), delayed);
        send(&app, &v).await;
        v["player"]["state"]["round_kills"] = json!(3);
        send(&app, &v).await;
        let hits = events(&app).await;
        assert_eq!(hits.len(), 2);
        assert_eq!((hits[0].is_wallshot, hits[0].is_headshot, hits[0].kill_count),
            (expected, heads > 0, 2), "case {cases}");
        assert!(!hits[1].is_wallshot && !hits[1].is_headshot);
        cases += 1;
    }
    println!("KC_METRIC legacy_same_tick_cases={cases}");
}

#[tokio::test]
async fn legacy_quiet_probe_crosses_only_one_verified_round() {
    let cases = ["switch", "same_team", "other_player", "other_map", "skip_round", "expired",
        "miss", "gsi_gap", "complete_burst", "partial_burst"];
    for scenario in cases {
        let app = isolated();
        app.spectated_kill_effects_enabled.store(true, Ordering::Relaxed);
        let mut v = frame(true);
        send(&app, &v).await;
        let activity = &app.last_legacy_bridge_activity_unix_ms;
        let now = app.last_gsi_post_unix_ms.load(Ordering::Relaxed);
        activity.store(now, Ordering::Relaxed);
        let first = format!("L test: KC4|kill|{ID}|2|A|1|ak47|0|B|0|100|penetrated=1");
        if matches!(scenario, "complete_burst" | "partial_burst") {
            let a = format!("L test: KC4|kill|{ID}|2|A|1|hegrenade|0|B|0|100");
            let b = format!("L test: KC4|kill|{ID}|2|A|2|hegrenade|0|C|0|100");
            if scenario == "complete_burst" { legacy::simulate_log(app.clone(), &[&a]).await; }
            legacy::simulate_log(app.clone(), &[&b]).await;
            v["player"]["state"]["round_kills"] = json!(2);
        } else {
            legacy::simulate_log(app.clone(), &[&first]).await;
            v["player"]["state"]["round_kills"] = json!(1);
        }
        send(&app, &v).await;
        if scenario == "gsi_gap" {
            app.last_gsi_post_unix_ms.store(now - 21_000, Ordering::Relaxed);
        }
        v["map"]["round"] = json!(if scenario == "skip_round" { 4 } else { 3 });
        if scenario == "other_map" { v["map"]["name"] = json!("de_other"); }
        if scenario == "other_player" { v["player"]["steamid"] = json!("76561197960265852"); }
        if scenario != "same_team" { v["player"]["team"] = json!("CT"); }
        v["player"]["state"]["round_kills"] = json!(0);
        for phase in ["freezetime", "live"] {
            v["round"]["phase"] = json!(phase);
            send(&app, &v).await;
        }
        activity.store(now - if scenario == "expired" { 121_000 } else { 83_000 }, Ordering::Relaxed);
        v["player"]["state"]["round_kills"] = json!(1);
        v["player"]["state"]["round_killhs"] = json!(1);
        let expected = matches!(scenario, "switch" | "same_team" | "complete_burst");
        if expected {
            let late = async {
                tokio::time::sleep(Duration::from_millis(25)).await;
                let team = if scenario == "same_team" { 2 } else { 3 };
                let hit = format!("L test: KC4|kill|{ID}|{team}|A|1|usp_silencer|1|C|0|200|penetrated=1");
                legacy::simulate_log(app.clone(), &[&hit]).await;
            };
            tokio::join!(send(&app, &v), late);
        } else if scenario == "miss" {
            send(&app, &v).await;
            v["player"]["state"]["round_kills"] = json!(2);
            tokio::time::timeout(Duration::from_millis(40), send(&app, &v)).await.unwrap();
        } else {
            tokio::time::timeout(Duration::from_millis(40), send(&app, &v)).await.unwrap();
        }
        let hits = events(&app).await;
        let kills: Vec<_> = hits.iter().filter(|k| k.event_kind.as_deref() == Some("kill")).collect();
        assert_eq!(kills.len(), if scenario == "miss" { 3 } else { 2 }, "{scenario}");
        assert_eq!(kills[1].is_wallshot, expected, "{scenario}");
        if scenario == "miss" { assert!(!kills[2].is_wallshot); }
    }
    println!("KC_METRIC legacy_quiet_transition_cases={}", cases.len());
}

#[tokio::test]
async fn wallshot_controlled_bot_both_games_only_once() {
    for is_legacy in [false, true] {
        let app = isolated();
        let mut v = frame(is_legacy);
        send(&app, &v).await;
        if is_legacy {
            let line = BRIDGE.replace("hegrenade", "awp") + "|penetrated=1";
            legacy::simulate_log(app.clone(), &[&line, &line]).await;
        } else {
            let line = KILL.replace("inferno", "awp") + " (penetrated noscope)";
            cs2::simulate_log(app.clone(), &[
                r#"L 15:16:31: "A<0><[U:1:123]><TERRORIST>" [1 2 3] committed suicide with "world""#, &line,
            ]).await;
        }
        v["player"]["state"]["round_kills"] = json!(1);
        send(&app, &v).await;
        let hits = events(&app).await;
        assert_eq!(hits.len(), 1, "Legacy={is_legacy}");
        assert!(hits[0].is_wallshot && !hits[0].is_headshot && !hits[0].is_knife_kill);
    }
}

#[tokio::test]
async fn cs2_local_weapon_and_objectives() {
    let app = isolated();
    let mut v = frame(false);
    send(&app, &v).await;
    cs2::simulate_log(app.clone(), &[KILL]).await;
    v["player"]["state"]["round_kills"] = json!(1);
    send(&app, &v).await;
    let hits = events(&app).await;
    assert_eq!(hits.len(), 1);
    assert!(hits[0].is_grenade_kill && !hits[0].is_knife_kill);
    let plant =
        r#"L 15:15:37: "A<0><[U:1:123]><TERRORIST>" triggered "Planted_The_Bomb" at bombsite A"#;
    cs2::simulate_log(app.clone(), &[plant, plant]).await;
    v["player"]["team"] = json!("CT");
    send(&app, &v).await;
    cs2::simulate_log(
        app.clone(),
        &[
            r#"L 15:17:59: "A<0><[U:1:123]><CT>" triggered "Begin_Bomb_Defuse_With_Kit""#,
            r#"L 15:18:04: Team "CT" triggered "SFUI_Notice_Bomb_Defused" (CT "3") (T "4")"#,
        ],
    )
    .await;
    let hits = events(&app).await;
    assert_eq!(
        hits.iter()
            .filter_map(|e| e.event_kind.as_deref())
            .collect::<Vec<_>>(),
        ["kill", "bomb_plant", "bomb_defuse"]
    );
    assert!(hits[1..].iter().all(|e| e.money_reward == 300));
}

#[tokio::test]
async fn cs2_controlled_bot() {
    let app = isolated();
    send(&app, &frame(false)).await;
    cs2::simulate_log(
        app.clone(),
        &[
            r#"L 15:16:31: "A<0><[U:1:123]><TERRORIST>" [1 2 3] committed suicide with "world""#,
            KILL,
        ],
    )
    .await;
    let hits = events(&app).await;
    assert_eq!(hits.len(), 1);
    assert!(hits[0].is_grenade_kill);
}

async fn mod_bridge(mirrored: bool) {
    let app = isolated();
    let mut v = frame(true);
    send(&app, &v).await;
    let lines = vec![BRIDGE; if mirrored { 2 } else { 1 }];
    legacy::simulate_log(app.clone(), &lines).await;
    v["player"]["state"]["round_kills"] = json!(1);
    send(&app, &v).await;
    let hits = events(&app).await;
    assert_eq!(hits.len(), 1);
    assert!(hits[0].is_grenade_kill && hits[0].steamid.starts_with("legacy-userid:"));
}

#[tokio::test]
async fn legacy_mod() {
    mod_bridge(false).await
}
#[tokio::test]
async fn legacy_server_mirrored() {
    mod_bridge(true).await
}

#[tokio::test]
async fn switching_viewpoints_and_replay_does_not_inherit_kills_or_assists() {
    for replay in [false, true] {
        let app = isolated();
        let flag = if replay {
            &app.replay_effects_enabled
        } else {
            &app.spectated_kill_effects_enabled
        };
        flag.store(true, Ordering::Relaxed);
        let mut v = frame(false);
        send(&app, &v).await;
        for target in ["76561197960265852", "76561197960265853"] {
            v["player"]["steamid"] = json!(target);
            if replay {
                v["player"]["spectarget"] = json!(target);
            }
            v["player"]["state"]["round_kills"] = json!(5);
            v["player"]["match_stats"]["assists"] = json!(8);
            let before = app.events.latest_cursor();
            send(&app, &v).await;
            assert_eq!(before, app.events.latest_cursor());
            v["player"]["state"]["round_kills"] = json!(6);
            send(&app, &v).await;
            assert_eq!(before + 1, app.events.latest_cursor());
        }
        flag.store(false, Ordering::Relaxed);
        v["player"]["state"]["round_kills"] = json!(7);
        send(&app, &v).await;
        assert_eq!(app.events.latest_cursor(), 2);
    }
}

#[tokio::test]
async fn burst_no_duplicate_or_lost_events() {
    let app = isolated();
    let mut v = frame(false);
    let start = Instant::now();
    send(&app, &v).await;
    for i in 1..=100 {
        v["player"]["state"]["round_kills"] = json!(i);
        send(&app, &v).await;
        send(&app, &v).await;
    }
    let hits = events(&app).await;
    assert_eq!(hits.len(), 100);
    assert!(hits.iter().all(|e| e.is_knife_kill));
    println!(
        "KC_METRIC burst_ms={} frames=201 kills=100",
        start.elapsed().as_millis()
    );
}

#[tokio::test]
async fn game_switch_has_no_phantom_events() {
    let app = isolated();
    for legacy in [false, true, false] {
        let mut v = frame(legacy);
        v["player"]["state"]["round_kills"] = json!(if legacy { 5 } else { 2 });
        send(&app, &v).await;
    }
    assert_eq!(app.events.latest_cursor(), 0);
}

#[tokio::test]
async fn local_gsi_grenade_switch_and_true_knife() {
    for legacy in [false, true] {
        let app = isolated();
        let mut v = frame(legacy);
        let knife = v["player"]["weapons"].clone();
        v["player"]["weapons"] = json!({"weapon_1":{"name":"weapon_hegrenade","type":"Grenade","state":"active","ammo_reserve":1}});
        send(&app, &v).await;
        v["player"]["weapons"] = knife;
        v["player"]["state"]["round_kills"] = json!(1);
        v["player"]["state"]["money"] = json!(2300);
        send(&app, &v).await;
        v["player"]["state"]["round_kills"] = json!(2);
        v["player"]["state"]["money"] = json!(3800);
        send(&app, &v).await;
        let hits = events(&app).await;
        assert_eq!(hits.len(), 2);
        assert!(
            hits[0].is_grenade_kill && !hits[0].is_knife_kill,
            "legacy={legacy}"
        );
        assert!(hits[1].is_knife_kill && !hits[1].is_grenade_kill);
    }
}

#[tokio::test]
#[ignore = "wall-clock soak; run via Run-AllRegression"]
async fn paced_soak() {
    let seconds = std::env::var("KC_SOAK_SECONDS")
        .unwrap()
        .parse::<u32>()
        .unwrap()
        .clamp(10, 3600);
    let mut times = vec![];
    let start = Instant::now();
    let app = isolated();
    let mut v = frame(false);
    send(&app, &v).await;
    let mut cursor = 0;
    for round in 0..seconds / 10 {
        for i in 1..=100 {
            let n = round * 100 + i;
            let due = start + Duration::from_millis(u64::from(n) * 100);
            tokio::time::sleep_until(due.into()).await;
            v["player"]["state"]["round_kills"] = json!(n);
            let at = Instant::now();
            send(&app, &v).await;
            send(&app, &v).await;
            times.push(at.elapsed().as_micros());
        }
        let batch = app
            .events
            .wait_for_events(cursor, Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(batch.dropped, 0);
        assert_eq!(batch.events.len(), 100);
        assert_eq!(batch.cursor, cursor + 100);
        cursor = batch.cursor;
    }
    times.sort_unstable();
    println!(
        "KC_METRIC soak_seconds={} kills={} pair_p95_us={} max_us={}",
        start.elapsed().as_secs(),
        times.len(),
        times[times.len() * 95 / 100],
        times.last().unwrap()
    );
}

#[tokio::test]
#[ignore = "optional offline recording; no live service"]
async fn replay_recording() {
    let input = std::fs::read_to_string(std::env::var_os("KC_RECORDING").unwrap()).unwrap();
    replay_text(&input).await;
}

async fn replay_text(input: &str) {
    replay_stream(&[(0, input)], false).await;
}

#[tokio::test]
#[ignore = "requires a local spectator recording with all rotations, via KC_PILOT_SEGMENTS"]
async fn replay_pilot_segments() {
    let paths = std::env::var_os("KC_PILOT_SEGMENTS").unwrap();
    let mut streams = Vec::new();
    let mut service = None;
    let mut origin = None;
    for path in std::env::split_paths(&paths) {
        let stem = path.file_stem().unwrap().to_str().unwrap();
        let (pid, epoch) = stem.strip_prefix("replay-").unwrap().split_once('-').unwrap();
        assert_eq!(*service.get_or_insert(pid.to_owned()), pid);
        let start = epoch.parse::<u64>().unwrap();
        let offset = start.checked_sub(*origin.get_or_insert(start)).unwrap();
        assert!(streams.last().is_none_or(|(t, _)| offset > *t));
        streams.push((offset, std::fs::read_to_string(path).unwrap()));
    }
    let parts: Vec<_> = streams.iter().map(|(t, text)| (*t, text.as_str())).collect();
    replay_stream(&parts, true).await;
}

async fn replay_stream(streams: &[(u64, &str)], spectator: bool) {
    let app = isolated();
    if spectator {
        let request = serde_json::from_value(json!({
            "spectated_player_enabled": true, "replay_enabled": true, "controlled_bot_enabled": true
        })).unwrap();
        let _ = set_spectator_settings(State(app.clone()), axum::Json(request)).await;
    }
    let start = Instant::now();
    let mut frames = 0;
    let mut actual = vec![];
    let mut cursor = 0;
    let mut expected = vec![];
    let mut was_over = false;
    let mut settlement = None;
    for (offset, line) in streams.iter().flat_map(|(t, s)| s.lines().map(move |l| (*t, l))) {
        let mut row: Value = serde_json::from_str(line).unwrap();
        let relative = row["ms"].as_u64().unwrap();
        assert!(relative <= 1_801_000);
        let ms = offset.checked_add(relative).unwrap();
        if std::env::var("KC_REALTIME").as_deref() == Ok("1") {
            tokio::time::sleep_until((start + Duration::from_millis(ms)).into()).await;
        } else if let Some((base_ms, since)) = settlement {
            // FRAME_TIME doesn't advance Tokio timers. Preserve the recorded
            // order inside the settlement window, including late kill frames.
            let grace = crate::gsi::FINAL_FRAME_GRACE + Duration::from_millis(75);
            let elapsed = Duration::from_millis(ms.saturating_sub(base_ms));
            tokio::time::sleep_until(since + elapsed.min(grace)).await;
            if elapsed >= grace {
                settlement = None;
            }
        }
        crate::diagnostics::FRAME_TIME.with(|clock| clock.set(Some(start + Duration::from_millis(ms))));
        if let Some(kind) = row["bridge"].as_str() {
            let (team,id) = {
                let state = app.mutable.read().await;
                (state.legacy_pov.team,state.active_observed_player_id.clone().unwrap())
            };
            let n = row["count"].as_u64().unwrap();
            let hs = u8::from(row["headshot"].as_bool().unwrap());
            let weapon = row["weapon"].as_str().unwrap();
            let alive = u8::from(!row["last"].as_bool().unwrap());
            let line = match kind {
                "controlled" => format!("L replay: DEATH|controlled=1|controlled_count={n}|enemies_alive_after={alive}|attacker_uid=1|attacker_name=POV|victim_uid=2|weapon={weapon}|headshot={hs}"),
                "hint" => format!("L replay: KC4|kill|{id}|{team}|POV|{n}|{weapon}|{hs}|Target|0|{ms}"),
                "bomb_plant" | "bomb_defuse" => format!("L replay: KC4|{kind}|{id}|{team}|POV|0||0||0|{ms}"),
                _ => panic!("unknown bridge record"),
            };
            let line = if row["wallshot"] == true { format!("{line}|penetrated=1") } else { line };
            app.last_legacy_bridge_activity_unix_ms.store(app.last_gsi_post_unix_ms.load(Ordering::Relaxed),Ordering::Relaxed);
            legacy::simulate_log(app.clone(), &[&line]).await;
        } else if row["gsi"].is_object() {
            app.gsi_game_version.store(
                serde_json::from_value::<GsiGameVersion>(row["game"].take())
                    .unwrap()
                    .as_u8(),
                Ordering::Relaxed,
            );
            row["gsi"]["auth"] = json!({"token":crate::infrastructure::auth::GSI_AUTH_TOKEN});
            send(&app, &row["gsi"]).await;
            let over = row["gsi"]["round"]["phase"] == "over";
            if over && !was_over {
                settlement = Some((ms, tokio::time::Instant::now()));
            }
            was_over = over;
            if let Some(batch) = app.events.wait_for_events(cursor, Duration::ZERO).await {
                assert_eq!(batch.dropped, 0);
                cursor = batch.cursor;
                actual.extend(
                    batch
                        .events
                        .iter()
                        .map(|e| crate::diagnostics::summary(&e.event)),
                );
            }
            frames += 1;
        } else if row.get("event").is_some() {
            row.as_object_mut().unwrap().remove("ms");
            expected.push(row);
        }
    }
    crate::diagnostics::FRAME_TIME.with(|clock| clock.set(None));
    assert!(frames > 0);
    tokio::time::sleep(Duration::from_millis(250)).await;
    if let Some(batch) = app.events.wait_for_events(cursor, Duration::ZERO).await {
        assert_eq!(batch.dropped, 0);
        actual.extend(
            batch
                .events
                .iter()
                .map(|e| crate::diagnostics::summary(&e.event)),
        );
    }
    println!(
        "KC_METRIC recorded_frames={frames} expected={} actual={}",
        expected.len(),
        actual.len()
    );
    assert_eq!(
        expected, actual,
        "GSI-only replay differs; check bridge inputs, timing and settings"
    );
}

#[tokio::test]
async fn c4_gsi_cancel_complete_and_teammate() {
    for legacy in [true, false] {
        for (begin, end, kind, team) in [
            ("planting", "planted", "bomb_plant", "T"),
            ("defusing", "defused", "bomb_defuse", "CT"),
        ] {
            for actor in [ID, "76561197960265852"] {
                let mut v = frame(legacy);
                let app = isolated();
                v["player"]["team"] = json!(team);
                send(&app, &v).await;
                for state in [begin, "carried", begin, end, end] {
                    v["bomb"] = json!({"state":state,"player":actor,"position":"0 0 0"});
                    send(&app, &v).await;
                    if state != end {
                        assert_eq!(app.events.latest_cursor(), 0);
                    }
                }
                let hits = events(&app).await;
                assert_eq!(
                    hits.len(),
                    usize::from(actor == ID),
                    "{legacy} {actor} {kind}"
                );
                if actor == ID {
                    assert_eq!(hits[0].event_kind.as_deref(), Some(kind));
                }
            }
        }
    }
}

#[tokio::test]
async fn synthetic_recording_replays() {
    let mut v = frame(false);
    let mut text = String::new();
    for n in 0..=1 {
        v["player"]["state"]["round_kills"] = json!(n);
        text.push_str(&format!("{}\n", json!({"ms":0,"game":"cs2","gsi":v})));
    }
    text.push_str(
        &json!({"ms":0,"event":"kill","count":1,"grenade":false,"knife":true,"headshot":false,
        "last":false,"assist":false,"reward":1500})
        .to_string(),
    );
    replay_text(&text).await;
}
