use super::*;

#[tokio::test]
async fn rewards_use_new_victims_not_the_streak() {
    use crate::state::MoneyRewardMode;
    for mode in [MoneyRewardMode::Delta, MoneyRewardMode::Rules] {
        for legacy in [false, true] {
            let app = isolated();
            app.money_reward_mode.store(mode.as_u8(), Ordering::Relaxed);
            let mut v = frame(legacy);
            v["player"]["weapons"] = json!({"weapon_1":{"name":"weapon_awp","type":"SniperRifle","state":"active","ammo_clip":5}});
            for (count, money) in [(0, 2000), (1, 2100), (3, 2300), (4, 2400)] {
                v["player"]["state"]["money"] = json!(money);
                v["player"]["state"]["round_kills"] = json!(count);
                send(&app, &v).await;
                send(&app, &v).await;
            }
            let rewards: Vec<_> = r16_edges::kills(&app)
                .await
                .into_iter()
                .map(|e| e.money_reward)
                .collect();
            assert_eq!(rewards, [100, 200, 100]);
        }
    }
}

#[tokio::test]
async fn switching_back_respects_timeouts_and_deaths() {
    use crate::state::CrossfireStreakMode;
    for (at, died, expected) in [(1800, false, 2), (6300, false, 1), (1800, true, 1)] {
        let app = isolated();
        app.spectated_kill_effects_enabled
            .store(true, Ordering::Relaxed);
        app.crossfire_streak_mode
            .store(CrossfireStreakMode::Timed5.as_u8(), Ordering::Relaxed);
        let start = Instant::now();
        let mut v = frame(false);
        v["player"]["steamid"] = json!("76561197960265859");
        v["player"]["state"]["round_kills"] = json!(0);
        v["player"]["match_stats"]["deaths"] = json!(0);
        r16_edges::at(&app, &v, start, 0).await;
        v["player"]["state"]["round_kills"] = json!(1);
        r16_edges::at(&app, &v, start, 500).await;
        v["player"]["steamid"] = json!("76561197960265857");
        r16_edges::at(&app, &v, start, 800).await;
        v["player"]["steamid"] = json!("76561197960265859");
        if died {
            v["player"]["match_stats"]["deaths"] = json!(1);
        }
        r16_edges::at(&app, &v, start, at).await;
        v["player"]["state"]["round_kills"] = json!(2);
        r16_edges::at(&app, &v, start, at + 100).await;
        let counts: Vec<_> = r16_edges::kills(&app)
            .await
            .into_iter()
            .map(|e| e.kill_count)
            .collect();
        assert_eq!(counts, [1, expected]);
    }
}

#[tokio::test]
async fn no_wallshot_from_mixed_flags_or_unmatched_rows() {
    let first = KILL.replace("inferno", "awp") + " (headshot)";
    for variant in [
        "body",
        "other_second",
        "other_gun",
        "other_origin",
        "positive",
    ] {
        let app = isolated();
        let mut v = frame(false);
        v["player"]["state"]["round_kills"] = json!(0);
        v["player"]["state"]["round_killhs"] = json!(0);
        send(&app, &v).await;
        let mut next = first.replace("B<4>", "C<5>") + " (penetrated)";
        match variant {
            "body" => next = next.replace(" (headshot)", ""),
            "other_second" => next = next.replace("15:16:43", "15:16:44"),
            "other_gun" => next = next.replace("awp", "ak47"),
            "other_origin" => next = next.replace("[1 2 3]", "[5 6 7]"),
            _ => {}
        }
        let mut tail = cs2::TailState::default();
        tail.process_batch(
            &app,
            &[
                r#"L 00:00:00: World triggered "Round_Start""#.into(),
                first.clone(),
                next,
            ],
        )
        .await;
        v["player"]["state"]["round_kills"] = json!(2);
        v["player"]["state"]["round_killhs"] = json!(if variant == "body" { 1 } else { 2 });
        send(&app, &v).await;
        let out = events(&app).await;
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].is_wallshot, variant == "positive", "{variant}");
    }
}

#[tokio::test]
async fn distinct_victim_assist_survives_and_stale_pov_does_not_replay() {
    let app = isolated();
    let mut v = frame(false);
    v["player"]["match_stats"]["assists"] = json!(0);
    send(&app, &v).await;
    let mut tail = cs2::TailState::default();
    tail.process_batch(
        &app,
        &[
            KILL.into(),
            r#"L 15:16:43: "A<0><[U:1:123]><TERRORIST>" assisted killing "C<5><BOT><CT>""#.into(),
        ],
    )
    .await;
    v["player"]["match_stats"]["assists"] = json!(1);
    send(&app, &v).await;
    send(&app, &v).await;
    assert_eq!(events(&app).await.iter().filter(|e| e.is_assist).count(), 1);
}

#[tokio::test]
async fn same_round_assist_resume_never_pays_next_round() {
    for fresh in [true, false] {
        let app = isolated();
        let mut v = frame(false);
        v["player"]["state"]["health"] = json!(100);
        v["player"]["match_stats"]["assists"] = json!(0);
        send(&app, &v).await;
        v["player"]["steamid"] = json!("76561197960265859");
        send(&app, &v).await;
        v["player"]["steamid"] = json!(ID);
        v["player"]["match_stats"]["assists"] = json!(1);
        if !fresh {
            v["map"]["round"] = json!(3);
            v["round"]["phase"] = json!("freezetime");
        }
        send(&app, &v).await;
        send(&app, &v).await;
        assert_eq!(
            events(&app).await.iter().filter(|e| e.is_assist).count(),
            usize::from(fresh)
        );
    }
}

#[tokio::test]
#[ignore = "R17 Legacy server log and GSI"]
async fn r18_field_mod_bridge() {
    let raw = std::fs::read_to_string(std::env::var_os("KC_BRIDGE_FILE").unwrap()).unwrap();
    let rows = std::fs::read_to_string(
        std::path::PathBuf::from(std::env::var_os("KC_FIELD_DIR").unwrap())
            .join("replay-49388-1798642257738.jsonl"),
    )
    .unwrap();
    let mut lines = raw.lines().filter(|l| {
        l.starts_with("L 12/30/2026 - ")
            && l.get(15..23).is_some_and(|t| {
                ("22:51:45"..="23:10:53").contains(&t) && t != "23:07:59" && t != "23:05:16"
            })
            && (l.contains(": KC4|") || l.contains(": DEATH|controlled=1|"))
    });
    // Replay recorded bridge arrival offsets. The four post-switch deaths
    // had no current-POV record; the middle defuse was already sent by GSI.
    let app = isolated();
    app.spectated_kill_effects_enabled
        .store(true, Ordering::Relaxed);
    app.controlled_bot_effects_enabled
        .store(true, Ordering::Relaxed);
    app.legacy_bridge_connected.store(true, Ordering::Relaxed);
    app.gsi_game_version
        .store(GsiGameVersion::CsgoLegacy.as_u8(), Ordering::Relaxed);
    let mut n = 0;
    let mut seen = Vec::new();
    let mut cursor = 0;
    let start = Instant::now();
    let mut pending = None;
    for line in rows.lines() {
        let mut row: Value = serde_json::from_str(line).unwrap();
        let ms = row["ms"].as_u64().unwrap();
        crate::diagnostics::FRAME_TIME.with(|c| c.set(Some(start + Duration::from_millis(ms))));
        if row["gsi"].is_object() {
            row["gsi"]["auth"] = json!({"token":crate::infrastructure::auth::GSI_AUTH_TOKEN});
            // Watcher continued reading while the service was waiting on
            // these three GSI posts (+20, +0 and +29 ms respectively).
            if matches!(ms, 222131 | 232360 | 322318) {
                assert!(pending.replace((ms, row["gsi"].take())).is_none());
                continue;
            }
            send(&app, &row["gsi"]).await;
        } else if row["bridge"].is_string() {
            let src = lines.next().unwrap();
            let anonymous = if src.contains(": KC4|") {
                let mut f: Vec<_> = src.split('|').collect();
                f[4] = "POV";
                let victim = format!("V{n}");
                f[8] = &victim;
                f.join("|")
            } else {
                src.split('|')
                    .map(|f| match f.split_once('=') {
                        Some(("attacker_name", _)) => "attacker_name=POV",
                        Some(("controlled_bot_name", _)) => "controlled_bot_name=Bot",
                        Some(("victim_name", _)) => "victim_name=Target",
                        _ => f,
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            };
            app.last_legacy_bridge_activity_unix_ms.store(
                app.last_gsi_post_unix_ms.load(Ordering::Relaxed),
                Ordering::Relaxed,
            );
            let mirrors = [&anonymous[..], &anonymous[..]];
            let inject = legacy::simulate_log(app.clone(), &mirrors);
            if let Some((at, gsi)) = pending.take() {
                assert!(ms - at <= 30);
                crate::diagnostics::FRAME_TIME
                    .with(|c| c.set(Some(start + Duration::from_millis(at))));
                let delayed = async {
                    sleep(Duration::from_millis(ms - at)).await;
                    crate::diagnostics::FRAME_TIME
                        .with(|c| c.set(Some(start + Duration::from_millis(ms))));
                    inject.await;
                };
                tokio::join!(send(&app, &gsi), delayed);
            } else {
                inject.await;
            }
            n += 1;
        }
        if let Some(batch) = app.events.wait_for_events(cursor, Duration::ZERO).await {
            cursor = batch.cursor;
            seen.extend(batch.events.into_iter().map(|e| e.event));
        }
    }
    crate::diagnostics::FRAME_TIME.with(|c| c.set(None));
    assert!(lines.next().is_none() && pending.is_none());
    let count = |tag: &str| {
        seen.iter()
            .filter(|e| e.event_kind.as_deref() == Some(tag))
            .count()
    };
    assert_eq!(
        (n, count("kill"), count("bomb_plant"), count("bomb_defuse")),
        (45, 38, 3, 3)
    );
    assert_eq!(seen.iter().filter(|e| e.is_wallshot).count(), 8);
}

#[tokio::test]
async fn scoreboard_recovery_is_not_a_seek_or_restart() {
    for (ct, round, demo, expected) in [
        (2, 3, false, 1),
        (2, 3, true, 0),
        (3, 4, false, 0),
        (1, 3, false, 0),
        (0, 0, false, 0),
    ] {
        let app = isolated();
        let mut v = frame(false);
        if demo {
            v["player"]["spectarget"] = json!(ID);
        }
        send(&app, &v).await;
        v["map"]["team_ct"]["score"] = json!(ct);
        v["map"]["round"] = json!(round);
        v["round"]["phase"] = json!("freezetime");
        send(&app, &v).await;
        send(&app, &v).await;
        assert_eq!(
            events(&app)
                .await
                .iter()
                .filter(|e| e.event_kind.as_deref() == Some("round_loss"))
                .count(),
            expected
        );
    }
}

// Non-networked replay. Use the sanitized GSI input only; old output rows
// are not ground truth. Separate server-log cases test authoritative hints.
#[tokio::test]
#[ignore = "local R17 field recordings"]
async fn r18_field_matrix() {
    let dir = std::path::PathBuf::from(std::env::var_os("KC_FIELD_DIR").unwrap());
    let mut total = 0;
    for (group, parts) in [
        ("pre", vec![1798633227287u64, 1798633354196]),
        ("MM1", vec![1798633696845, 1798633840097]),
        ("MM2", vec![1798635267875]),
        ("A", vec![1798637182245]),
        ("B", vec![1798638601295]),
        ("B1", vec![1798639340399]),
        ("B2", vec![1798639932817]),
        ("C", vec![1798641099964]),
        ("D", vec![1798642257738]),
        (
            "E",
            vec![
                1798643681562,
                1798643781735,
                1798643869285,
                1798643909252,
                1798644051866,
                1798644147248,
                1798644212662,
                1798644315664,
                1798644376273,
            ],
        ),
    ] {
        let mut result = Vec::new();
        let mut frames = 0;
        let mut app = isolated();
        let mut cursor = 0;
        let start = Instant::now();
        let begin = parts[0];
        let mut over = false;
        for base in parts {
            if group != "E" || base == begin {
                app = isolated();
                app.spectated_kill_effects_enabled
                    .store(true, Ordering::Relaxed);
                app.replay_effects_enabled.store(true, Ordering::Relaxed);
                cursor = 0;
                over = false;
            }
            let path = std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .find(|file| {
                    let name = file.file_name();
                    let name = name.to_string_lossy();
                    name.starts_with("replay-") && name.ends_with(&format!("-{base}.jsonl"))
                })
                .unwrap()
                .path();
            for line in std::fs::read_to_string(path).unwrap().lines() {
                let mut r: Value = serde_json::from_str(line).unwrap();
                if !r["gsi"].is_object() {
                    continue;
                }
                frames += 1;
                let at = base + r["ms"].as_u64().unwrap();
                let tod = (at + 8 * 3600000) % 86400000;
                let hms = tod / 3600000 * 10000 + tod / 60000 % 60 * 100 + tod / 1000 % 60;
                crate::diagnostics::FRAME_TIME
                    .with(|c| c.set(Some(start + Duration::from_millis(at - begin))));
                app.gsi_game_version.store(
                    serde_json::from_value::<GsiGameVersion>(r["game"].take())
                        .unwrap()
                        .as_u8(),
                    Ordering::Relaxed,
                );
                r["gsi"]["auth"] = json!({"token":crate::infrastructure::auth::GSI_AUTH_TOKEN});
                if group == "E" {
                    app.replay_effects_enabled
                        .store(!(232200..232240).contains(&hms), Ordering::Relaxed);
                    app.spectated_kill_effects_enabled
                        .store(hms < 232300, Ordering::Relaxed);
                }
                send(&app, &r["gsi"]).await;
                let is_over = r["gsi"]["round"]["phase"] == "over";
                if is_over && !over {
                    sleep(crate::gsi::FINAL_FRAME_GRACE + Duration::from_millis(25)).await;
                }
                over = is_over;
                if let Some(batch) = app.events.wait_for_events(cursor, Duration::ZERO).await {
                    assert_eq!(batch.dropped, 0);
                    cursor = batch.cursor;
                    for e in batch.events {
                        let k = e.event;
                        assert!(!k.is_wallshot);
                        result.push((
                            hms,
                            k.event_kind.unwrap_or_default(),
                            k.kill_count,
                            k.is_grenade_kill,
                            k.is_knife_kill,
                            k.money_reward,
                        ));
                    }
                }
            }
        }
        total += frames;
        let count = |kind: &str| result.iter().filter(|e| e.1 == kind).count();
        println!(
            "KC_METRIC {group} frames={frames} kills={} assists={} win={} loss={} plant={} defuse={}",
            count("kill"),
            count("assist"),
            count("round_win"),
            count("round_loss"),
            count("bomb_plant"),
            count("bomb_defuse")
        );
        let by_time = |t| {
            result
                .iter()
                .find(|x| x.0 == t && x.1 == "kill")
                .unwrap_or_else(|| panic!("no {group} kill at {t}"))
        };
        let rounds = (count("round_win"), count("round_loss"));
        match group {
            "MM1" | "MM2" => {
                // MM1 includes the incomplete second round. Only count
                // settlements after the first visible freeze in that file.
                let first = group == "MM1";
                let losses = result
                    .iter()
                    .filter(|e| e.1 == "round_loss" && (!first || e.0 > 202826))
                    .count();
                assert_eq!(
                    (count("kill"), count("round_win"), losses),
                    if first { (18, 4, 11) } else { (27, 6, 13) }
                );
                let times: &[u64] = if first {
                    &[204728, 204913]
                } else {
                    &[205541, 210340, 210729, 211429, 211557]
                };
                for &t in times {
                    assert_eq!(by_time(t).2, 2, "second at {t}");
                }
            }
            "B" => assert_eq!(
                (
                    count("kill"),
                    count("bomb_plant"),
                    count("bomb_defuse"),
                    rounds
                ),
                (19, 2, 4, (12, 2))
            ),
            "B1" => {
                assert_eq!((count("kill"), rounds), (43, (0, 0)));
                assert!(result.iter().all(|e| e.5 == 0));
            }
            "B2" => assert_eq!(
                (
                    count("kill"),
                    count("bomb_plant"),
                    count("bomb_defuse"),
                    rounds
                ),
                (23, 6, 1, (11, 8))
            ), // includes one test win
            "C" => {
                for t in [223503, 223647] {
                    let k = by_time(t);
                    assert!(!k.3 && !k.4, "switch at {t}");
                }
                assert!(by_time(223659).3);
                assert_eq!(by_time(223659).5, 600);
                assert!(by_time(223800).4);
                assert_eq!(by_time(223800).2, 5);
                assert!(!result.iter().any(|k| k.0 == 223927 && k.1 == "kill"));
                assert_eq!((count("bomb_plant"), count("bomb_defuse")), (4, 2));
                assert!(result.iter().any(|e| e.0 == 224137 && e.1 == "bomb_plant"));
            }
            "D" => assert_eq!(result.iter().find(|k| k.1 == "round_loss").unwrap().5, 0),
            "E" => {
                assert_eq!(
                    (
                        count("kill"),
                        count("assist"),
                        count("bomb_plant"),
                        count("bomb_defuse"),
                        rounds
                    ),
                    (22, 7, 3, 1, (8, 0))
                );
                assert!(result.iter().any(|e| e.0 == 232123 && e.1 == "bomb_defuse"));
                assert!(!result.iter().any(|e| e.0 == 232020 && e.1 == "kill"));
                assert_eq!([232258, 232310, 232332].map(|t| by_time(t).2), [1, 2, 3]);
            }
            _ => {}
        }
    }
    assert_eq!(total, 32329);
    crate::diagnostics::FRAME_TIME.with(|c| c.set(None));
}

#[tokio::test]
#[ignore = "R17 local server log"]
async fn r18_field_server_bursts() {
    let root = std::path::PathBuf::from(std::env::var_os("KC_REPLAY_DIR").unwrap());
    let raw = std::fs::read_to_string(root.join("2026_12_30_213649.log")).unwrap();
    for t in [
        "21:42:51", "21:42:55", "21:43:54", "21:43:57", "21:44:15", "21:44:17", "21:44:35",
        "21:44:38", "21:44:58", "21:44:59", "21:37:17", "21:38:13",
    ] {
        let app = isolated();
        let mut v = frame(false);
        v["player"]["state"]["round_kills"] = json!(0);
        v["player"]["state"]["round_killhs"] = json!(0);
        v["player"]["match_stats"]["assists"] = json!(0);
        send(&app, &v).await;
        let mut lines = vec![r#"L 00:00:00: World triggered "Round_Start""#.to_string()];
        for line in raw.lines().filter(|l| {
            l.get(15..23) == Some(t)
                && (l.contains("] killed \"") || l.contains(" assisted killing \""))
        }) {
            let Some((before, rest)) = line.split_once("[U:1:") else {
                continue;
            };
            let (_, after) = rest.split_once(']').unwrap();
            lines.push(format!("{before}[U:1:123]{after}"));
        }
        let n = lines.iter().filter(|l| l.contains("] killed \"")).count();
        let conflict = t.starts_with("21:3");
        if conflict {
            assert!(lines.iter().any(|l| l.contains(" assisted killing ")));
            v["player"]["match_stats"]["assists"] = json!(1);
        } else {
            assert!((2..=3).contains(&n));
            v["player"]["state"]["round_kills"] = json!(n);
            v["player"]["state"]["round_killhs"] = json!(n);
        }
        let mut tail = cs2::TailState::default();
        tail.process_batch(&app, &lines).await;
        send(&app, &v).await;
        send(&app, &v).await;
        let out = events(&app).await;
        if conflict {
            assert!(out.iter().all(|k| !k.is_assist), "{t}");
        } else {
            assert_eq!(out.len(), 1, "{t}");
            assert!(out[0].is_wallshot && out[0].is_headshot, "{t}");
            assert_eq!(out[0].money_reward, 100 * n as u16);
        }
    }
}
