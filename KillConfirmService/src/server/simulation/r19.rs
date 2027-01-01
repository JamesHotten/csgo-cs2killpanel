use super::*;

#[tokio::test]
#[ignore = "requires the five private R18 recordings"]
async fn r19_field_reopen_and_match() {
    let dir = std::path::PathBuf::from(std::env::var_os("KC_FIELD_DIR").unwrap());
    let mut app = isolated();
    let mut journal = Vec::new();
    let mut cursor = 0;
    let mut frames = 0;
    let origin = Instant::now();
    for (part, base) in [
        1798687061739u64,
        1798687126796,
        1798687224660,
        1798687459285,
        1798688527601,
    ]
    .into_iter()
    .enumerate()
    {
        if part != 4 {
            app = isolated();
            app.spectated_kill_effects_enabled
                .store(true, Ordering::Relaxed);
            app.crossfire_streak_mode
                .store(CrossfireStreakMode::Loop.as_u8(), Ordering::Relaxed);
            app.crossfire_streak_window_ms.store(8, Ordering::Relaxed);
            cursor = 0;
        }
        let file = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .find(|e| {
                let name = e.file_name();
                let n = name.to_string_lossy();
                n.starts_with("replay-") && n.ends_with(&format!("-{base}.jsonl"))
            })
            .unwrap();
        let start = origin + Duration::from_millis(base - 1798687061739);
        let mut over = false;
        for line in std::fs::read_to_string(file.path()).unwrap().lines() {
            let mut r: Value = serde_json::from_str(line).unwrap();
            if !r["gsi"].is_object() {
                continue;
            }
            let ms = r["ms"].as_u64().unwrap();
            frames += 1;
            let v = &mut r["gsi"];
            v["auth"] = json!({"token":crate::infrastructure::auth::GSI_AUTH_TOKEN});
            r16_edges::at(&app, v, start, ms).await;
            let end = v["round"]["phase"] == "over";
            if end && !over {
                sleep(crate::gsi::FINAL_FRAME_GRACE + Duration::from_millis(25)).await;
            }
            over = end;
            if let Some(batch) = app.events.wait_for_events(cursor, Duration::ZERO).await {
                assert_eq!(batch.dropped, 0);
                cursor = batch.cursor;
                for e in batch.events {
                    if v["map"]["phase"] != "warmup" {
                        journal.push((base + ms, e.event));
                    }
                }
            }
        }
        if part == 2 {
            let counts: Vec<_> = journal
                .iter()
                .filter(|(_, e)| e.event_kind.as_deref() == Some("kill"))
                .map(|(_, e)| e.kill_count)
                .collect();
            assert_eq!(counts, [1, 2, 3, 4, 5, 1, 2, 3, 4, 5, 1, 2, 3, 4, 5]);
            journal.clear();
        }
    }
    let count = |s: &str| {
        journal
            .iter()
            .filter(|(_, e)| e.event_kind.as_deref() == Some(s))
            .count()
    };
    println!(
        "KC_METRIC R19 frames={frames} kills={} assists={} plant={} win={} loss={}",
        count("kill"),
        count("assist"),
        count("bomb_plant"),
        count("round_win"),
        count("round_loss")
    );
    assert_eq!(frames, 2695);
    assert_eq!(
        (
            count("kill"),
            count("assist"),
            count("bomb_plant"),
            count("round_win"),
            count("round_loss")
        ),
        (29, 2, 3, 10, 13)
    );
    let kills: Vec<_> = journal
        .iter()
        .filter(|(_, e)| e.event_kind.as_deref() == Some("kill"))
        .collect();
    let awp = kills.iter().find(|(at, _)| *at == 1798688360271).unwrap();
    assert_eq!((awp.1.kill_count, awp.1.money_reward), (3, 100));
    assert!(!awp.1.is_first_kill && !awp.1.is_last_kill);
    // These two increases arrived only at the next freeze (6 and 17).
    for round in [5, 16] {
        assert_eq!(
            journal
                .iter()
                .filter(|(_, e)| e.is_assist && e.round_number == round && e.money_reward == 0)
                .count(),
            0
        );
    }
}

fn competitive() -> Value {
    let mut v = frame(false);
    v["map"]["phase"] = json!("live");
    v["player"]["state"] =
        json!({"health":100,"armor":0,"money":3350,"round_kills":2,"round_killhs":0});
    v["player"]["match_stats"] = json!({"kills":10,"assists":0,"deaths":3,"mvps":0,"score":21});
    v["player"]["weapons"] = json!({"weapon_1":{"name":"weapon_awp","type":"SniperRifle","state":"active","ammo_clip":3}});
    v
}

#[tokio::test]
async fn restart_baseline_is_silent_and_only_reconstructs_round_modes() {
    for (mode, expected) in [
        (CrossfireStreakMode::Loop, 3),
        (CrossfireStreakMode::Life, 3),
        (CrossfireStreakMode::Timed5, 1),
        (CrossfireStreakMode::None, 1),
    ] {
        let app = isolated();
        let mut v = competitive();
        send(&app, &v).await;
        assert!(events(&app).await.is_empty());
        app.crossfire_streak_mode
            .store(mode.as_u8(), Ordering::Relaxed);
        app.crossfire_streak_window_ms.store(8, Ordering::Relaxed);
        app.mutable
            .write()
            .await
            .active_player
            .crossfire_streak_kills = 0;
        send(&app, &v).await;
        v["player"]["state"]["round_kills"] = json!(3);
        v["player"]["match_stats"]["kills"] = json!(11);
        send(&app, &v).await;
        send(&app, &v).await;
        let kills = r16_edges::kills(&app).await;
        assert_eq!(kills.len(), 1);
        assert_eq!(kills[0].kill_count, expected);
    }
}

#[tokio::test]
async fn explosion_is_not_a_kill_but_followup_awp_is() {
    for (offset, stats, expected) in [(0, true, 0), (4000, false, 0), (4000, true, 1)] {
        let app = isolated();
        app.crossfire_streak_mode
            .store(CrossfireStreakMode::Life.as_u8(), Ordering::Relaxed);
        let mut v = competitive();
        v["player"]["team"] = json!("CT");
        let start = Instant::now();
        r16_edges::at(&app, &v, start, 0).await;
        v["map"]["round"] = json!(3);
        v["map"]["team_t"]["score"] = json!(2);
        v["round"] = json!({"phase":"over","bomb":"exploded","win_team":"T"});
        if offset > 0 {
            r16_edges::at(&app, &v, start, 100).await;
            v["player"]["weapons"]["weapon_1"]["ammo_clip"] = json!(2);
            r16_edges::at(&app, &v, start, 100 + offset - 76).await;
        }
        v["player"]["state"]["round_kills"] = json!(3);
        if stats {
            v["player"]["match_stats"]["kills"] = json!(11);
            v["player"]["match_stats"]["score"] = json!(23);
            v["player"]["state"]["money"] = json!(3450);
        }
        r16_edges::at(&app, &v, start, 100 + offset).await;
        r16_edges::at(&app, &v, start, 101 + offset).await;
        let kills = r16_edges::kills(&app).await;
        assert_eq!(kills.len(), expected);
        if let Some(k) = kills.first() {
            assert_eq!((k.kill_count, k.money_reward), (3, 100));
            assert!(!k.is_first_kill && !k.is_last_kill);
        }
    }
}

#[tokio::test]
async fn spectator_assist_at_next_freeze_is_only_a_baseline() {
    for case in [
        "valid",
        "no_death",
        "other",
        "same_score",
        "two_rounds",
        "team",
        "rejoin",
        "no_point",
        "takeover",
    ] {
        let app = isolated();
        let mut v = competitive();
        send(&app, &v).await;
        if case != "no_death" {
            v["player"]["state"]["health"] = json!(0);
            v["player"]["match_stats"]["deaths"] = json!(4);
            send(&app, &v).await;
        }
        let mut spec = v.clone();
        spec["player"]["steamid"] = json!("76561197960265859");
        spec["player"]["state"]["health"] = json!(70);
        spec["player"]["match_stats"]["assists"] = json!(7);
        send(&app, &spec).await;
        if case == "takeover" {
            v["player"]["state"]["health"] = json!(70);
            send(&app, &v).await;
            send(&app, &spec).await;
        }
        v["player"]["state"]["health"] = json!(100);
        v["player"]["state"]["round_kills"] = json!(0);
        v["player"]["match_stats"]["assists"] = json!(1);
        if case != "no_point" {
            v["player"]["match_stats"]["score"] = json!(22);
        }
        if case == "other" {
            v["player"]["steamid"] = json!("76561197960265860");
        }
        if case == "team" {
            v["player"]["team"] = json!("CT");
        }
        if case == "rejoin" {
            v["map"]["name"] = json!("de_other");
        }
        v["map"]["round"] = json!(if case == "two_rounds" { 4 } else { 3 });
        if case != "same_score" {
            v["map"]["team_ct"]["score"] = json!(2);
        }
        v["round"]["phase"] = json!("freezetime");
        send(&app, &v).await;
        send(&app, &v).await;
        let assists: Vec<_> = events(&app)
            .await
            .into_iter()
            .filter(|e| e.is_assist)
            .collect();
        assert!(assists.is_empty(), "{case}");
        if case == "valid" {
            v["round"]["phase"] = json!("live");
            send(&app, &v).await;
            v["player"]["match_stats"]["assists"] = json!(2);
            send(&app, &v).await;
            send(&app, &v).await;
            let out = events(&app).await;
            let mut new = out.iter().filter(|e| e.is_assist);
            let a = new.next().expect("new assist in the current round");
            assert_eq!((a.round_number, a.money_reward, a.kill_count), (3, 0, 0));
            assert!(new.next().is_none());
        }
    }
}
