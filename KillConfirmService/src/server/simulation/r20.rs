use super::*;

// The game can send round.phase, team scores and map.round in three posts.
// Keep this independent of private recordings and the diagnostics switch.
async fn finish_with_delayed_counter(round_at: u8, score_at: u8, mode: &str) {
    let app = isolated();
    let mut v = frame(false);
    v["map"]["name"] = json!("de_sample");
    v["map"]["mode"] = json!(mode);
    v["player"]["match_stats"] = json!({"kills":5,"deaths":1,"assists":0,"score":10,"mvps":0});
    v["player"]["weapons"] = json!({"weapon_0":{"name":"weapon_ak47","type":"Rifle",
        "state":"active","ammo_clip":30,"ammo_clip_max":30,"ammo_reserve":90}});
    let start = Instant::now();
    for (step, kills) in [0u8, 1, 2, 2, 2, 3, 4].into_iter().enumerate() {
        let n = step as u8;
        if n == 3 {
            v["round"] = json!({"phase":"over","win_team":"CT"});
        }
        if n == round_at {
            v["map"]["round"] = json!(3);
        }
        if n == score_at {
            v["map"]["team_ct"]["score"] = json!(2);
        }
        v["player"]["state"]["round_kills"] = json!(kills);
        v["player"]["match_stats"]["kills"] = json!(5 + kills);
        v["player"]["match_stats"]["score"] = json!(10 + kills * 2);
        v["player"]["state"]["money"] = json!(3000 + u16::from(kills) * 300);
        v["player"]["weapons"]["weapon_0"]["ammo_clip"] = json!(30 - kills);
        for repeat in 0..2 {
            r16_edges::at(&app, &v, start, step as u64 * 300 + repeat).await;
        }
        if n == 3 {
            sleep(crate::gsi::FINAL_FRAME_GRACE + Duration::from_millis(25)).await;
        }
    }
    v["round"] = json!({"phase":"freezetime"});
    v["player"]["state"]["round_kills"] = json!(0);
    r16_edges::at(&app, &v, start, 2400).await;
    v["round"]["phase"] = json!("live");
    r16_edges::at(&app, &v, start, 3000).await;
    v["player"]["state"]["round_kills"] = json!(1);
    v["player"]["match_stats"]["kills"] = json!(10);
    v["player"]["state"]["money"] = json!(4500);
    v["player"]["weapons"]["weapon_0"]["ammo_clip"] = json!(25);
    r16_edges::at(&app, &v, start, 3200).await;
    let output = events(&app).await;
    let sequence: Vec<_> = output
        .iter()
        .map(|k| {
            (
                k.event_kind.as_deref().unwrap(),
                k.kill_count,
                k.money_reward,
            )
        })
        .collect();
    assert_eq!(
        sequence,
        [
            ("kill", 1, 300),
            ("kill", 2, 300),
            ("round_loss", 0, 0),
            ("kill", 3, 300),
            ("kill", 4, 300),
            ("kill", 1, 300)
        ],
        "{mode} round_at={round_at} score_at={score_at}"
    );
    assert!(
        output[3..5]
            .iter()
            .all(|k| !k.is_first_kill && !k.is_last_kill)
    );
}

#[tokio::test]
async fn delayed_round_number_after_timeout() {
    finish_with_delayed_counter(4, 3, "competitive").await;
}

#[tokio::test]
async fn delayed_round_number_and_score_after_timeout() {
    finish_with_delayed_counter(4, 4, "competitive").await;
}

#[tokio::test]
async fn delayed_round_number_on_first_post_round_kill() {
    finish_with_delayed_counter(5, 3, "competitive").await;
}

#[tokio::test]
async fn delayed_round_number_requires_an_uninterrupted_finish() {
    for case in [
        "legacy", "death", "switch", "side", "jump", "freeze", "twice", "reset",
    ] {
        let app = isolated();
        let mut v = frame(case == "legacy");
        send(&app, &v).await;
        v["player"]["state"]["round_kills"] = json!(2);
        send(&app, &v).await;
        v["round"] = json!({"phase":"over","win_team":"CT"});
        send(&app, &v).await;
        assert!(
            app.mutable
                .read()
                .await
                .active_player
                .awaiting_finished_round_number,
            "{case}"
        );
        match case {
            "legacy" => v["map"]["round"] = json!(3),
            "death" => v["player"]["state"]["health"] = json!(0),
            "switch" => v["player"]["steamid"] = json!("76561197960265859"),
            "side" => v["player"]["team"] = json!("CT"),
            "jump" => v["map"]["round"] = json!(4),
            "freeze" => v["round"]["phase"] = json!("freezetime"),
            "twice" => {
                v["map"]["round"] = json!(3);
                send(&app, &v).await;
                assert_eq!(
                    app.mutable
                        .read()
                        .await
                        .active_player
                        .crossfire_streak_kills,
                    2
                );
                v["map"]["round"] = json!(4);
            }
            "reset" => v["player"]["state"]["round_kills"] = json!(0),
            _ => {}
        }
        send(&app, &v).await;
        let state = app.mutable.read().await;
        if case == "legacy" {
            assert_eq!(state.active_player.crossfire_streak_kills, 2);
        }
        assert!(
            !state.active_player.awaiting_finished_round_number,
            "{case}"
        );
        if matches!(case, "jump" | "freeze" | "twice" | "death") {
            assert_eq!(state.active_player.crossfire_streak_kills, 0, "{case}");
        }
    }
}

#[tokio::test]
async fn delayed_round_number_in_wingman() {
    finish_with_delayed_counter(5, 4, "scrimcomp2v2").await;
}

#[tokio::test]
#[ignore = "local R19 CS2 server log"]
async fn r20_local_multikills() {
    let dir = std::path::PathBuf::from(std::env::var_os("KC_REPLAY_DIR").unwrap());
    let input = std::fs::read_to_string(dir.join("2026_12_31_165308.log")).unwrap();
    for (start, end, expected) in [
        (
            "16:57:02",
            "16:57:33",
            vec![
                (2, 200, true, true, false, false, false),
                (4, 200, true, true, false, false, false),
                (5, 100, false, true, false, false, true),
            ],
        ),
        (
            "16:57:46",
            "16:58:15",
            vec![
                (4, 1200, false, false, true, false, false),
                (5, 1500, false, false, false, true, true),
            ],
        ),
        (
            "17:00:39",
            "17:01:04",
            vec![
                (1, 300, false, false, true, false, false),
                (3, 900, false, false, true, false, false),
            ],
        ),
    ] {
        let app = isolated();
        let mut v = frame(false);
        send(&app, &v).await;
        let mut batches = std::collections::BTreeMap::new();
        for line in input.lines() {
            let Some(time) = line.get(15..23) else {
                continue;
            };
            if !(start..=end).contains(&time) {
                continue;
            }
            let bound = if let Some((prefix, rest)) = line.split_once("<[U:1:") {
                let (_, suffix) = rest.split_once("]>").unwrap();
                format!("{prefix}<[U:1:123]>{suffix}")
            } else {
                line.to_owned()
            };
            batches.entry(time).or_insert_with(Vec::new).push(bound);
        }
        let mut tail = cs2::TailState::default();
        for (time, batch) in batches {
            if time == "17:01:02" {
                v["player"]["state"]["health"] = json!(0);
                send(&app, &v).await;
            }
            tail.process_batch(&app, &batch).await;
            if time == start {
                v["player"]["state"]["health"] = json!(0);
                send(&app, &v).await;
                v["player"]["state"]["health"] = json!(100);
                send(&app, &v).await;
            }
        }
        let result = events(&app).await;
        assert!(!result.iter().any(|k| k.is_assist));
        let hits: Vec<_> = result
            .iter()
            .filter(|k| k.event_kind.as_deref() == Some("kill"))
            .map(|k| {
                (
                    k.kill_count,
                    k.money_reward,
                    k.is_headshot,
                    k.is_wallshot,
                    k.is_grenade_kill,
                    k.is_knife_kill,
                    k.is_last_kill,
                )
            })
            .collect();
        assert_eq!(hits, expected, "{start}");
    }
}

#[tokio::test]
#[ignore = "local R19 recordings"]
async fn r20_field_scoreboard_and_seeks() {
    let dir = std::path::PathBuf::from(std::env::var_os("KC_FIELD_DIR").unwrap());
    for (epoch, frames, spectator) in [
        (1798691083741u64, 328, false),
        (1798706105728, 181, true),
        (1798706659931, 3752, true),
        (1798706871869, 782, true),
    ] {
        let input =
            std::fs::read_to_string(dir.join(format!("replay-4664-{epoch}.jsonl"))).unwrap();
        let mut fixed = String::new();
        let mut gsi = 0;
        let mut i = 0;
        let mut assist_window = Vec::new();
        for line in input.lines() {
            let mut r: Value = serde_json::from_str(line).unwrap();
            if r["gsi"].is_object() {
                gsi += 1;
            }
            if let Some(event) = r["event"].as_str() {
                i += 1;
                if epoch == 1798706105728 && i >= 14 && event == "assist" {
                    assist_window.push((i, r["ms"].as_u64().unwrap()));
                }
                // Correct only independently verified differences from R19.
                match (epoch, i, event) {
                    // R24: first personal frame at 404900 ms is already next
                    // freeze. Keep the genuine new assist 14.4 s later.
                    (1798706105728, 14, "assist") if r["ms"] == 404901 => continue,
                    (1798691083741, 6 | 7, "kill") => r["count"] = json!(i - 2),
                    (1798691083741, _, "round_loss")
                    | (1798706105728, 1 | 6 | 16, "round_loss") => r["reward"] = json!(0),
                    (1798706659931, 1 | 7, "assist") | (1798706871869, 1, "assist") => continue,
                    _ => {}
                }
            }
            fixed.push_str(&r.to_string());
            fixed.push('\n');
        }
        assert_eq!(gsi, frames);
        if epoch == 1798706105728 {
            assert_eq!(i, 16);
            assert_eq!(assist_window, [(14, 404901), (15, 419306)]);
        }
        println!("KC_METRIC r20={epoch}");
        replay_stream(&[(0, &fixed)], spectator).await;
    }
}

#[tokio::test]
async fn separate_head_and_body_penetration_do_not_make_a_wall_headshot() {
    let app = isolated();
    send(&app, &frame(false)).await;
    let death =
        r#"L 15:16:31: "A<0><[U:1:123]><TERRORIST>" [1 2 3] committed suicide with "world""#;
    let base = KILL.replace("inferno", "awp");
    let first = base.clone() + " (headshot)";
    let second = base.replace("B<4>", "C<5>") + " (penetrated)";
    cs2::simulate_log(app.clone(), &[death, &first, &second]).await;
    let hits = r16_edges::kills(&app).await;
    assert_eq!(hits.len(), 1);
    assert!(hits[0].is_headshot && !hits[0].is_wallshot);
    assert_eq!((hits[0].kill_count, hits[0].money_reward), (2, 200));
}

#[tokio::test]
async fn controlled_bursts_preserve_each_victim_and_separate_other_shots() {
    let suicide =
        r#"L 15:16:31: "A<0><[U:1:123]><TERRORIST>" [1 2 3] committed suicide with "world""#;
    for (weapon, suffix, merge, reward) in [
        ("awp", " (headshot penetrated)", true, 200),
        ("hegrenade", "", true, 600),
        ("inferno", "", true, 600),
        ("glock", "", false, 300),
        ("awp", "", false, 100),
    ] {
        let app = isolated();
        let mut v = frame(false);
        send(&app, &v).await;
        let a = KILL.replace("inferno", weapon);
        let b = a.replace("B<4>", "C<5>") + suffix;
        cs2::simulate_log(app.clone(), &[suicide, &a, &a, &b]).await;
        let hits = r16_edges::kills(&app).await;
        assert_eq!(hits.len(), if merge { 1 } else { 2 }, "{weapon} {suffix}");
        let last = hits.last().unwrap();
        assert_eq!((last.kill_count, last.money_reward), (2, reward));
        assert_eq!(last.is_wallshot && last.is_headshot, !suffix.is_empty());
        v["player"]["state"]["round_kills"] = json!(2);
        v["player"]["state"]["round_killhs"] = json!(u8::from(!suffix.is_empty()));
        send(&app, &v).await;
        assert_eq!(r16_edges::kills(&app).await.len(), hits.len());
    }
}
