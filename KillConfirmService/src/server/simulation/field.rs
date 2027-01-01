use super::*;

#[tokio::test]
async fn bridge_recording_roundtrip() {
    let mut v = frame(true);
    let a = json!({"ms":0,"game":"csgo_legacy","gsi":v});
    let b = json!({"ms":5,"bridge":"hint","count":1,"weapon":"hegrenade","headshot":false,"last":false});
    v["player"]["state"]["round_kills"] = json!(1);
    let c = json!({"ms":10,"game":"csgo_legacy","gsi":v});
    let d = json!({"ms":11,"event":"kill","count":1,"grenade":true,"knife":false,"headshot":false,
        "last":false,"assist":false,"reward":300});
    replay_text(&format!("{a}\n{b}\n{c}\n{d}")).await;
    let b = json!({"ms":5,"bridge":"hint","count":1,"weapon":"awp","headshot":false,"last":false,"wallshot":true});
    let d = json!({"ms":11,"event":"kill","count":1,"grenade":false,"knife":false,"headshot":false,
        "wallshot":true,"last":false,"assist":false,"reward":100});
    replay_text(&format!("{a}\n{b}\n{c}\n{d}")).await;
}

#[tokio::test]
async fn legacy_takeover_estimate_is_scoped_and_reconciles_late_counts() {
    for case in [
        "legacy",
        "cs2",
        "observer",
        "disabled",
        "bridge",
        "new_round",
        "cap",
        "no_death",
        "knife",
        "assist",
        "team_switch",
    ] {
        let app = isolated();
        let mut v = frame(case != "cs2");
        v["player"]["state"]["money"] = json!(if case == "cap" { 15400 } else { 2000 });
        send(&app, &v).await;
        if case != "no_death" {
            v["player"]["state"]["health"] = json!(0);
            send(&app, &v).await;
            v["player"]["state"]["health"] = json!(100);
            v["player"]["steamid"] = json!("76561197960265852");
            send(&app, &v).await;
        }
        if case != "observer" {
            v["player"]["steamid"] = json!(ID);
        }
        if case == "disabled" {
            app.controlled_bot_effects_enabled
                .store(false, Ordering::Relaxed);
        }
        if case == "bridge" {
            app.last_legacy_bridge_activity_unix_ms
                .store(u64::MAX, Ordering::Relaxed);
        }
        if case == "new_round" {
            v["map"]["round"] = json!(3);
        }
        if case == "team_switch" {
            v["player"]["team"] = json!("CT");
        }
        if case != "knife" {
            v["player"]["weapons"] = json!({"weapon_0":{"name":"weapon_molotov","type":"Grenade","state":"active","ammo_reserve":1}});
        }
        send(&app, &v).await;
        if case == "assist" {
            v["player"]["match_stats"]["assists"] = json!(25);
        }
        v["player"]["state"]["money"] = json!(match case {
            "cap" => 16000,
            "knife" => 3500,
            _ => 2600,
        });
        send(&app, &v).await;
        send(&app, &v).await;
        let kills = || async {
            events(&app)
                .await
                .into_iter()
                .filter(|k| k.event_kind.as_deref() == Some("kill"))
                .collect::<Vec<_>>()
        };
        let hits = kills().await;
        if matches!(case, "legacy" | "knife") {
            assert_eq!(hits.len(), 1, "{case}");
            assert_eq!(hits[0].is_grenade_kill, case == "legacy");
            assert_eq!(hits[0].is_knife_kill, case == "knife");
            assert_eq!(hits[0].kill_count, if case == "knife" { 1 } else { 2 });
            v["player"]["state"]["round_kills"] = json!(if case == "knife" { 1 } else { 2 });
            send(&app, &v).await;
            assert_eq!(kills().await.len(), 1, "{case}");
        } else {
            assert!(hits.is_empty(), "{case}");
        }
    }
}

#[tokio::test]
async fn legacy_takeover_split_and_combined_payments() {
    for case in [
        "counter_first",
        "cash_first",
        "team_only",
        "loss",
        "timeout",
        "explosion",
        "clear_tail",
        "wing_cap",
        "expired",
        "shot",
    ] {
        let app = isolated();
        let mut v = frame(true);
        if case == "wing_cap" {
            v["map"]["mode"] = json!("scrimcomp2v2");
        }
        send(&app, &v).await;
        v["player"]["state"]["health"] = json!(0);
        send(&app, &v).await;
        v["player"]["state"]["health"] = json!(100);
        if matches!(case, "expired" | "shot") {
            v["player"]["weapons"] = json!({"weapon_0":{"name":"weapon_hegrenade","type":"Grenade","state":"active","ammo_reserve":1},
                "weapon_1":{"name":"weapon_hkp2000","type":"Pistol","state":"holstered","ammo_clip":13}});
        }
        send(&app, &v).await;
        let set_money = |v: &mut Value, cash: i32| v["player"]["state"]["money"] = json!(cash);
        match case {
            "expired" | "shot" => {
                v["player"]["weapons"]["weapon_0"]["state"] = json!("holstered");
                v["player"]["weapons"]["weapon_1"]["state"] = json!("active");
                send(&app, &v).await;
                let age = if case == "expired" { 4 } else { 1 };
                crate::diagnostics::FRAME_TIME
                    .with(|c| c.set(Some(Instant::now() + Duration::from_secs(age))));
                if case == "shot" {
                    v["player"]["weapons"]["weapon_1"]["ammo_clip"] = json!(12);
                }
                set_money(&mut v, 2300);
            }
            "counter_first" | "cash_first" => {
                if case == "counter_first" {
                    v["player"]["state"]["round_kills"] = json!(1);
                } else {
                    set_money(&mut v, 3500);
                }
                send(&app, &v).await;
                set_money(&mut v, 3500);
                v["player"]["state"]["round_kills"] = json!(1);
            }
            "wing_cap" => {
                set_money(&mut v, 6500);
                send(&app, &v).await;
                set_money(&mut v, 8000);
            }
            _ => {
                v["map"]["round"] = json!(3);
                v["round"] = json!({"phase":"over","win_team":if case=="loss"{"CT"}else{"T"}});
                if case == "timeout" {
                    v["map"]["round_wins"] = json!({"3":"ct_win_time"});
                }
                if case == "explosion" {
                    v["round"]["bomb"] = json!("exploded");
                }
                set_money(&mut v, if case == "team_only" { 5250 } else { 6750 });
            }
        }
        send(&app, &v).await;
        send(&app, &v).await;
        crate::diagnostics::FRAME_TIME.with(|c| c.set(None));
        let hits = events(&app).await;
        let ks = hits
            .iter()
            .filter(|k| k.event_kind.as_deref() == Some("kill"))
            .collect::<Vec<_>>();
        assert_eq!(
            ks.len(),
            usize::from(matches!(
                case,
                "counter_first" | "cash_first" | "clear_tail"
            )),
            "{case}"
        );
        if case == "clear_tail" {
            assert!(ks[0].is_last_kill && ks[0].is_knife_kill);
            let order = hits
                .iter()
                .filter_map(|k| k.event_kind.as_deref())
                .collect::<Vec<_>>();
            assert!(order.ends_with(&["kill", "round_win"]), "{order:?}");
        }
    }
}

#[tokio::test]
async fn legacy_defuse_with_team_cash_or_late_kill_is_not_personal() {
    for case in [
        "plus_two",
        "plus_two_other",
        "wing_paid",
        "teammate",
        "wing_clipped",
        "late_kill",
        "assist",
        "cs2",
    ] {
        let app = isolated();
        let mut v = frame(case != "cs2");
        let wing = matches!(case, "wing_paid" | "wing_clipped" | "teammate");
        if wing {
            v["map"]["mode"] = json!("scrimcomp2v2");
        }
        v["player"]["team"] = json!("CT");
        v["player"]["state"]["money"] = json!(if case == "wing_clipped" {
            7600
        } else if wing {
            4000
        } else {
            16000
        });
        v["round"]["bomb"] = json!("planted");
        send(&app, &v).await;
        if case == "late_kill" {
            v["player"]["state"]["round_kills"] = json!(1);
            send(&app, &v).await;
        }
        v["round"] = json!({"phase":"over","bomb":"defused","win_team":"CT"});
        if case == "plus_two_other" {
            v["bomb"] = json!({"state":"defused","player":"76561197960265852","position":"0 0 0"});
        }
        if case == "assist" {
            v["player"]["match_stats"]["assists"] = json!(22);
        }
        if wing {
            v["player"]["state"]["money"] = json!(match case {
                "wing_paid" => 7300,
                "teammate" => 7000,
                _ => 8000,
            });
        } else {
            v["player"]["match_stats"]["score"] = json!(42);
        }
        send(&app, &v).await;
        send(&app, &v).await;
        let count = events(&app)
            .await
            .iter()
            .filter(|k| k.event_kind.as_deref() == Some("bomb_defuse"))
            .count();
        assert_eq!(
            count,
            usize::from(matches!(case, "plus_two" | "wing_paid")),
            "{case}"
        );
    }
}

#[tokio::test]
async fn legacy_objectives_require_personal_evidence() {
    for case in ["drop", "other", "team_only", "cap", "off_cap"] {
        let app = isolated();
        let mut v = frame(true);
        v["player"]["state"]["money"] = json!(if case == "off_cap" { 2000 } else { 16000 });
        if case == "drop" {
            v["player"]["weapons"] =
                json!({"weapon_1":{"name":"weapon_c4","type":"C4","state":"active"}});
            send(&app, &v).await;
            v["player"]["weapons"] = frame(true)["player"]["weapons"].clone();
        } else {
            v["player"]["team"] = json!("CT");
            v["round"]["bomb"] = json!("planted");
            send(&app, &v).await;
            v["round"] = json!({"phase":"over","bomb":"defused","win_team":"CT"});
            if case == "other" {
                v["bomb"] =
                    json!({"state":"defused","player":"76561197960265852","position":"0 0 0"});
            }
            if case != "team_only" {
                v["player"]["match_stats"]["score"] = json!(44);
            }
        }
        send(&app, &v).await;
        send(&app, &v).await;
        assert_eq!(
            events(&app)
                .await
                .iter()
                .filter(|e| matches!(e.event_kind.as_deref(), Some("bomb_plant" | "bomb_defuse")))
                .count(),
            usize::from(case == "cap"),
            "{case}"
        );
    }
}

#[tokio::test]
async fn disabled_spectator_and_replay_ignore_live_hints() {
    for replay in [false, true] {
        let app = isolated();
        let mut v = frame(true);
        v["player"]["steamid"] = json!("76561197960265852");
        if replay {
            v["player"]["spectarget"] = json!("76561197960265852");
        }
        send(&app, &v).await;
        let plant = "L 10:00:01: KC4|bomb_plant|unknown|2|A|1||0||0|101";
        legacy::simulate_log(app.clone(), &[plant]).await;
        legacy::simulate_log(
            app.clone(),
            &[&BRIDGE.replace("attacker_name=A", "attacker_name=B")],
        )
        .await;
        v["player"]["state"]["round_kills"] = json!(1);
        send(&app, &v).await;
        assert!(events(&app).await.is_empty());
    }
}

#[tokio::test]
async fn he_burst_does_not_steal_real_knife() {
    for legacy_game in [false, true] {
        let app = isolated();
        let mut v = frame(legacy_game);
        v["player"]["weapons"] = json!({"weapon_1":{"name":"weapon_hegrenade","type":"Grenade","state":"active","ammo_reserve":1}});
        send(&app, &v).await;
        v["player"]["weapons"] = frame(legacy_game)["player"]["weapons"].clone();
        for (k, money) in [(1, 2300), (2, 2600), (3, 4100)] {
            v["player"]["state"]["round_kills"] = json!(k);
            v["player"]["state"]["money"] = json!(money);
            send(&app, &v).await;
        }
        let hits = events(&app).await;
        assert_eq!(hits.len(), 3);
        assert!(hits[0].is_grenade_kill && hits[1].is_grenade_kill);
        assert!(hits[2].is_knife_kill && hits[2].money_reward == 1500);
    }
}

// All player names/IDs stay in the opt-in local files. Do not compare against
// the old, known-wrong output; check independently confirmed time windows.
#[tokio::test]
#[ignore = "requires local A-E recordings via KC_FIELD_DIR"]
async fn field_recordings() {
    let mut results = Vec::new();
    for (file, expected) in [
        ("34776-1798467589855", 690),
        ("34776-1798468483864", 436),
        ("34776-1798469368984", 831),
        ("34776-1798470261329", 628),
        ("34776-1798471155168", 107),
        ("61828-1798471340625", 104),
    ] {
        results.push(replay_field(file, expected).await);
    }
    check_field(&results);
}

async fn replay_field(file: &str, expected: usize) -> Vec<(u64, &'static str)> {
    replay_checked(file, expected, |_, _| {}).await
}
async fn replay_checked(
    file: &str,
    expected: usize,
    check: impl FnMut(u64, &KillEvent),
) -> Vec<(u64, &'static str)> {
    replay_with_settlements(file, expected, false, check).await
}

pub(super) async fn replay_with_settlements(
    file: &str,
    expected: usize,
    wait_for_settlement: bool,
    mut check: impl FnMut(u64, &KillEvent),
) -> Vec<(u64, &'static str)> {
    let dir = std::path::PathBuf::from(std::env::var_os("KC_FIELD_DIR").unwrap());
    let app = isolated();
    app.spectated_kill_effects_enabled
        .store(true, Ordering::Relaxed);
    app.replay_effects_enabled.store(true, Ordering::Relaxed);
    let start = Instant::now();
    let mut frames = 0;
    let mut cursor = 0;
    let mut output = vec![];
    let mut was_over = false;
    for line in std::fs::read_to_string(dir.join(format!("replay-{file}.jsonl")))
        .unwrap()
        .lines()
    {
        let mut row: Value = serde_json::from_str(line).unwrap();
        if !row["gsi"].is_object() {
            continue;
        }
        let ms = row["ms"].as_u64().unwrap();
        crate::diagnostics::FRAME_TIME.with(|c| c.set(Some(start + Duration::from_millis(ms))));
        app.gsi_game_version.store(
            serde_json::from_value::<GsiGameVersion>(row["game"].take())
                .unwrap()
                .as_u8(),
            Ordering::Relaxed,
        );
        row["gsi"]["auth"] = json!({"token":crate::infrastructure::auth::GSI_AUTH_TOKEN});
        send(&app, &row["gsi"]).await;
        frames += 1;
        // FRAME_TIME controls GSI evidence, not Tokio's deferred result.
        // This mode is for captures without trailing counter updates.
        let over = row["gsi"]["round"]["phase"] == "over";
        if wait_for_settlement && over && !was_over {
            sleep(crate::gsi::FINAL_FRAME_GRACE + Duration::from_millis(75)).await;
        }
        was_over = over;
        if let Some(batch) = app.events.wait_for_events(cursor, Duration::ZERO).await {
            assert_eq!(batch.dropped, 0);
            cursor = batch.cursor;
            for e in batch.events {
                let k = e.event;
                assert!(!k.is_wallshot, "pure GSI cannot prove a wallshot: {file} at {ms}");
                check(ms, &k);
                let tag = match k.event_kind.as_deref() {
                    Some("kill") if k.is_grenade_kill => "G",
                    Some("kill") if k.is_knife_kill => "K",
                    Some("kill") => "N",
                    Some("player_death") => "D",
                    Some("bomb_plant") => "P",
                    Some("bomb_defuse") => "F",
                    _ => continue,
                };
                output.push((ms, tag));
            }
        }
    }
    crate::diagnostics::FRAME_TIME.with(|c| c.set(None));
    assert_eq!(frames, expected);
    println!(
        "KC_METRIC field_frames={frames} checked_events={}",
        output.len()
    );
    output
}

#[tokio::test]
#[ignore = "requires the Dec 29 CS2 pure GSI capture via KC_FIELD_DIR"]
async fn cs2_dec29_retest() {
    let output = replay_field("26360-1798509773333", 863).await;
    let times = |kind| {
        output
            .iter()
            .filter_map(|&(ms, tag)| (tag == kind).then_some(ms))
            .collect::<Vec<_>>()
    };
    println!(
        "grenades={:?} knives={:?} plants={:?} defuses={:?}",
        times("G"),
        times("K"),
        times("P"),
        times("F")
    );
    assert_eq!(times("K"), [138240, 257038]);
    assert_eq!(
        times("G"),
        [
            96413, 103853, 108272, 110086, 262460, 263054, 270665, 314850, 318178, 321510, 340508,
            634490
        ]
    );
    assert_eq!(times("P"), [186573, 354600, 889646, 970086]);
    // The last two takeovers have only a team award, not an identifiable actor.
    assert_eq!(times("F"), [451787, 517789, 570209]);
    assert_eq!(times("N").len(), 18);
}

#[tokio::test]
#[ignore = "requires R6 pure GSI recording"]
async fn r6_pure_gsi() {
    let out = replay_field("27832-1798514238954", 1179).await;
    let times = |kind| {
        out.iter()
            .filter_map(|&(t, k)| (k == kind).then_some(t))
            .collect::<Vec<_>>()
    };
    assert_eq!(times("G").len(), 14);
    assert_eq!(times("K").len(), 2);
    assert_eq!(times("N").len(), 5);
    assert_eq!(times("F"), [628493, 936583]);
    assert_eq!(times("P"), [249513, 1082588]);
}

#[tokio::test]
async fn posthumous_local_grenade_without_gsi_increment() {
    let app = isolated();
    let mut v = frame(false);
    send(&app, &v).await;
    v["player"]["state"]["health"] = json!(0);
    send(&app, &v).await;
    cs2::simulate_log(app.clone(), &[KILL]).await;
    assert_eq!(
        events(&app)
            .await
            .iter()
            .filter(|e| e.is_grenade_kill)
            .count(),
        1
    );
    v["player"]["state"]["round_kills"] = json!(1);
    send(&app, &v).await;
    assert_eq!(
        events(&app)
            .await
            .iter()
            .filter(|e| e.event_kind.as_deref() == Some("kill"))
            .count(),
        1
    );
}

#[tokio::test]
async fn posthumous_duplicate_line_does_not_hide_a_second_victim() {
    let app = isolated();
    let mut v = frame(false);
    send(&app, &v).await;
    v["player"]["state"]["health"] = json!(0);
    send(&app, &v).await;
    let other = KILL.replace("B<4>", "C<5>");
    cs2::simulate_log(app.clone(), &[KILL, KILL, &other]).await;
    let counts = events(&app)
        .await
        .into_iter()
        .filter(|e| e.is_grenade_kill)
        .map(|e| e.kill_count)
        .collect::<Vec<_>>();
    assert_eq!(counts, [1, 2]);
    v["player"]["state"]["round_kills"] = json!(2);
    send(&app, &v).await;
    assert_eq!(
        events(&app)
            .await
            .iter()
            .filter(|e| e.event_kind.as_deref() == Some("kill"))
            .count(),
        2
    );
}

#[tokio::test]
#[ignore = "requires R7 private recordings"]
async fn r7_pure_cs2() {
    let hits = replay_field("15352-1798517760026", 311).await;
    let kinds = hits
        .iter()
        .filter(|h| h.1 != "D")
        .map(|h| h.1)
        .collect::<String>();
    assert_eq!(kinds, "PNKGGPGGFFPGG", "{hits:?}");
    for ms in [328145, 563992] {
        assert!(hits.contains(&(ms, "G")));
    }
}

#[tokio::test]
#[ignore = "requires R7 private recordings"]
async fn r7_pure_legacy() {
    let mut estimates = vec![];
    let a = replay_checked("15352-1798518518776", 154, |ms, k| {
        if k.is_grenade_kill && (135000..141000).contains(&ms) {
            estimates.push(k.kill_count);
        }
    })
    .await;
    assert_eq!(estimates, [2, 3]);
    let mut loss = None;
    let b = replay_checked("15352-1798519578589", 478, |ms, k| {
        if ms == 681535 && k.event_kind.as_deref() == Some("round_loss") {
            loss = Some(k.money_reward);
        }
    })
    .await;
    assert_eq!(loss, Some(1400));
    assert_eq!(a.iter().filter(|e| e.1 == "G").count(), 5);
    assert_eq!(b.iter().filter(|e| e.1 == "G").count(), 12);
    assert!(b.contains(&(247448, "G")));
    assert!(b.contains(&(834496, "F")));
    assert_eq!(b.iter().filter(|x| x.1 == "F").count(), 6);
    assert_eq!(
        b.iter().filter(|x| x.1 == "P").copied().collect::<Vec<_>>(),
        [(1238170, "P"), (1279750, "P")]
    );
    assert_eq!(b.iter().filter(|x| x.1 == "K").count(), 2);
    for ms in [135135, 140972] {
        assert!(a.contains(&(ms, "G")));
    }
    for ms in [239690, 239890, 304698] {
        assert!(b.contains(&(ms, "G")));
    }
}

// Server timestamps have only one-second precision. Place each batch at
// both extremes of the second, feeding the same production parser each time.
#[tokio::test]
#[ignore = "requires R8 private recordings"]
async fn r8_pure_legacy() {
    let first = replay_field("37204-1798524374149", 25).await;
    let wing = replay_field("37204-1798524439257", 356).await;
    let mut clips = vec![];
    let comp = replay_checked("37204-1798532438167", 674, |ms, k| {
        if k.event_kind.as_deref() == Some("kill") {
            clips.push((ms, k.kill_count, k.is_last_kill, k.money_reward));
        }
    })
    .await;
    assert_eq!(clips.len(), 45);
    assert!(clips.windows(2).all(|pair| pair[0].0 < pair[1].0));
    let times = |events: &[(u64, &str)], tag: &str| {
        events
            .iter()
            .filter_map(|&(ms, t)| (t == tag).then_some(ms))
            .collect::<Vec<_>>()
    };
    assert_eq!(times(&first, "G"), [40940, 51355]);
    assert_eq!(times(&wing, "K"), [72618, 76117]);
    assert_eq!(
        times(&wing, "G"),
        [42713, 49125, 107310, 110314, 137725, 164778, 198349, 201063]
    );
    assert_eq!(times(&wing, "P"), [238347, 387230, 423548]);
    assert_eq!(times(&wing, "F"), [361455, 401727]);
    assert_eq!(times(&comp, "F"), [474486, 558299, 707192, 1161851]);
    assert_eq!(times(&comp, "P"), [451249]);
    assert_eq!(
        times(&comp, "K"),
        [
            955550, 957264, 961111, 973078, 980309, 1044384, 1046382, 1052455, 1054232, 1068779
        ]
    );
    assert_eq!(
        times(&comp, "G"),
        [
            125133, 193653, 193857, 200351, 208906, 245244, 250243, 254966, 259407, 300244, 306635,
            309418, 343444, 347348, 683505
        ]
    );
    for (ms, n, tail, reward) in [
        (245244, 2, false, 600),
        (259407, 5, true, 300),
        (309418, 5, true, 300),
        (333183, 1, false, 100),
        (336274, 2, false, 100),
        (347348, 5, true, 600),
        (980309, 2, true, 1500),
        (1068779, 5, true, 1500),
    ] {
        assert!(clips.contains(&(ms, n, tail, reward)), "missing {ms}");
    }
}

#[tokio::test]
#[ignore = "requires paired R6 practice capture and server log"]
async fn r6_local_dual_feed() {
    paired_feed(false).await;
}
#[tokio::test]
#[ignore = "requires paired R7 practice capture and server log"]
async fn r7_local_dual_feed() {
    paired_feed(true).await;
}

type ServerBatches = std::collections::BTreeMap<u64, Vec<String>>;

fn read_pair(
    json: &str,
    server: &str,
    span: std::ops::RangeInclusive<&str>,
) -> (Vec<Value>, ServerBatches) {
    let read = |key, name: &str| {
        std::fs::read_to_string(std::path::PathBuf::from(std::env::var_os(key).unwrap()).join(name))
            .unwrap()
    };
    let capture = read("KC_FIELD_DIR", json);
    let log = read("KC_REPLAY_DIR", server);
    let frames: Vec<Value> = capture
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|v| v["gsi"].is_object())
        .collect();
    let mut batches = ServerBatches::new();
    for line in log.lines() {
        let Some(hms) = line.get(15..23) else {
            continue;
        };
        if !span.contains(&hms) {
            continue;
        }
        let seconds = hms
            .split(':')
            .fold(0u64, |n, s| n * 60 + s.parse::<u64>().unwrap());
        // One human in this local practice game. Rebind it to the anonymous fixture.
        let line = if let Some((prefix, rest)) = line.split_once("<[U:1:") {
            let (_, suffix) = rest.split_once("]>").unwrap();
            format!("{prefix}<[U:1:123]>{suffix}")
        } else {
            line.to_owned()
        };
        batches.entry(seconds * 1000).or_default().push(line);
    }
    (frames, batches)
}

fn local_frame(row: &Value) -> Value {
    let mut v = row["gsi"].clone();
    if v["player"]["steamid"] == v["provider"]["steamid"] {
        v["player"]["steamid"] = json!(ID);
    }
    v["provider"]["steamid"] = json!(ID);
    v["auth"] = json!({"token":crate::infrastructure::auth::GSI_AUTH_TOKEN});
    v
}

async fn paired_feed(r7: bool) {
    let (json, server, span, zero, expected) = if r7 {
        (
            "replay-15352-1798517125797.jsonl",
            "2026_12_29_120550.log",
            "12:05:50"..="12:13:17",
            (12 * 3600 + 5 * 60 + 25) * 1000 + 797,
            394,
        )
    } else {
        (
            "replay-27832-1798515663783.jsonl",
            "2026_12_29_114040.log",
            "11:41:04"..="11:48:11",
            (11 * 3600 + 41 * 60 + 3) * 1000 + 783,
            273,
        )
    };
    let (frames, batches) = read_pair(json, server, span);
    assert_eq!(frames.len(), expected);
    for bias in [0, 999] {
        let app = isolated();
        let mut tail = cs2::TailState::default();
        let mut logs = batches.iter().peekable();
        let mut cursor = 0;
        let mut hits = Vec::new();
        let start = Instant::now();

        let set_time = |t| {
            crate::diagnostics::FRAME_TIME
                .with(|c| c.set(Some(start + Duration::from_millis(t - zero))))
        };
        for row in &frames {
            let time = zero + row["ms"].as_u64().unwrap();
            while logs.peek().is_some_and(|(ms, _)| **ms + bias <= time) {
                let (ms, lines) = logs.next().unwrap();
                set_time(ms + bias);
                tail.process_batch(&app, lines).await;
            }
            set_time(time);
            send(&app, &local_frame(row)).await;
            if let Some(batch) = app.events.wait_for_events(cursor, Duration::ZERO).await {
                cursor = batch.cursor;
                assert_eq!(batch.dropped, 0);
                for entry in batch.events {
                    let k = entry.event;
                    let tag = match k.event_kind.as_deref() {
                        Some("kill") if k.is_grenade_kill => 'G',
                        Some("kill") if k.is_knife_kill => 'K',
                        Some("kill") => 'N',
                        Some("bomb_plant") => 'P',
                        Some("bomb_defuse") => 'F',
                        _ => continue,
                    };
                    hits.push((time - zero, tag, k.kill_count, k.is_last_kill, k.money_reward));
                }
            }
        }
        crate::diagnostics::FRAME_TIME.with(|c| c.set(None));
        let tags: String = hits.iter().map(|h| h.1).collect();
        let counts = |a: usize, b: usize| hits[a..b].iter().map(|h| h.2).collect::<Vec<_>>();
        let grenades = hits.iter().filter(|h| h.1 == 'G').map(|h| h.4).collect::<Vec<_>>();
        if r7 {
            assert_eq!(grenades.iter().sum::<u16>(), 12 * 300);
            assert_eq!(counts(hits.len()-5, hits.len()), [1,2,3,4,5]);
            assert!(hits.iter().any(|h| h.1 == 'G' && h.2 == 3 && h.4 == 900));
            assert!(hits[4].3 && hits.last().unwrap().3);
            assert_eq!(hits.last().unwrap().2, 5);
            println!(
                "KC_METRIC paired_frames={} server_bias_ms={bias} matched_victims=19 objectives=3",
                frames.len()
            );
            assert_eq!(
                tags,
                if bias == 0 {
                    "GNGKGPFGFGGGGGKKKKK"
                } else {
                    "GNGKGPFGFGGGGKKKKK"
                }
            );
            continue;
        }
        // 10 gun/knife/grenade victims interleaved with two plant/defuse
        // pairs, then 12 takeover grenades and 10 more grenade victims.
        // Count the victims within each life, not just UI notifications.
        // Server-first now coalesces four simultaneous pairs. With delayed
        // logs the GSI can already have grouped or claimed some victims.
        assert_eq!(
            tags,
            format!("GNNGGGNKPFPFNK{}", "G".repeat(if bias == 0 { 18 } else { 17 })),
            "bias={bias} {hits:?}"
        );
        assert!(hits[7].3 && hits[16].3 && hits[if bias == 0 {19} else {20}].3);
        assert_eq!(counts(12, 17), [1, 2, 3, 4, 5]);
        assert_eq!((hits[17].2, hits[17].4), (2, 600));
        if bias == 0 {
            assert_eq!(counts(18, 32), [1,3, 1,2,3, 1,2,3,4, 2, 1,2,3,4]);
            assert_eq!(grenades.iter().sum::<u16>(), 26 * 300);
        } else {
            assert_eq!(counts(18, 31), [1,2,3, 1,2,3, 3,4, 1,2, 2,3,4]);
            assert_eq!(hits[22].4, 600);
        }
        println!(
            "KC_METRIC paired_frames={} server_bias_ms={bias} matched_victims=32 objectives=4",
            frames.len()
        );
    }
}

#[tokio::test]
#[ignore = "requires paired R10 workshop capture and server log"]
async fn r10_wallshot_dual_feed() {
    const ZERO: u64 = (17 * 3600 + 11 * 60 + 20) * 1000 + 254;
    const SILENT_KILL: u64 = ZERO + 184_580; // 17:14:24.834
    let (frames, batches) = read_pair(
        "replay-56604-1798535480254.jsonl",
        "2026_12_29_171126.log",
        "17:11:26"..="17:18:41",
    );
    assert_eq!(frames.len(), 535);
    // Do not use the original widget output as ground truth: it missed kill 13.
    // The local server only timestamps to the second. Align each batch to the
    // first GSI increment in that second (one frame crossed the boundary by 2ms).
    let mut prev = 0;
    let mut increments = Vec::new();
    for frame in &frames {
        let n = frame["gsi"]["player"]["state"]["round_kills"]
            .as_u64()
            .unwrap_or(0);
        if n > prev {
            increments.push(ZERO + frame["ms"].as_u64().unwrap());
        }
        prev = n;
    }
    assert_eq!(increments.len(), 28);
    let mut timeline = ServerBatches::new();
    let mut expected = Vec::new();
    for (ms, lines) in batches {
        let mut at = ms;
        for line in &lines {
            let Some((killer, rest)) = line.split_once("] killed \"") else {
                continue;
            };
            if !killer.contains("<[U:1:123]>") {
                continue;
            }
            let weapon = rest.split_once("] with \"").unwrap().1;
            expected.push((
                weapon.contains("penetrated"),
                weapon.contains("headshot"),
                weapon.starts_with("knife"),
                weapon.contains("throughsmoke"),
            ));
            if let Some(&t) = increments.iter().find(|&&t| (ms..=ms + 1002).contains(&t)) {
                at = t;
            }
        }
        timeline.entry(at).or_default().extend(lines);
    }
    assert_eq!(expected.len(), 36);
    assert_eq!(expected.iter().filter(|e| e.0).count(), 12);
    assert_eq!(expected.iter().filter(|e| e.0 && e.1).count(), 4);
    assert_eq!(expected.iter().filter(|e| e.3).count(), 3);
    assert!(timeline.contains_key(&SILENT_KILL));
    let (&previous, _) = timeline.range(..SILENT_KILL).next_back().unwrap();
    let gap = SILENT_KILL - previous;
    assert!(gap >= 60_000);
    for late in [false, true] {
        let app = isolated();
        app.cs2_local_bridge_connected
            .store(true, Ordering::Relaxed);
        let mut tail = cs2::TailState::default();
        let mut logs = timeline.iter().peekable();
        let start = Instant::now();
        let set_time = |ms| {
            crate::diagnostics::FRAME_TIME
                .with(|c| c.set(Some(start + Duration::from_millis(ms - ZERO))))
        };
        for row in &frames {
            let time = ZERO + row["ms"].as_u64().unwrap();
            let mut delayed = None;
            while logs.peek().is_some_and(|(ms, _)| **ms <= time) {
                let (&ms, lines) = logs.next().unwrap();
                if ms == SILENT_KILL && late {
                    assert_eq!(ms, time);
                    delayed = Some(lines);
                } else {
                    set_time(ms);
                    tail.process_batch(&app, lines).await;
                }
            }
            set_time(time);
            let v = local_frame(row);
            if let Some(lines) = delayed {
                // FRAME_TIME advances the event clock but not wall-clock log activity.
                app.last_cs2_local_bridge_activity_unix_ms
                    .fetch_sub(gap, Ordering::Relaxed);
                let later = async {
                    tokio::time::sleep(Duration::from_millis(15)).await;
                    tail.process_batch(&app, lines).await;
                };
                tokio::join!(send(&app, &v), later);
            } else {
                send(&app, &v).await;
            }
        }
        crate::diagnostics::FRAME_TIME.with(|c| c.set(None));
        let kills: Vec<_> = events(&app)
            .await
            .into_iter()
            .filter(|e| e.event_kind.as_deref() == Some("kill"))
            .collect();
        assert_eq!(kills.len(), expected.len(), "late={late}");
        for (i, (k, &(wall, hs, knife, _))) in kills.iter().zip(&expected).enumerate() {
            assert_eq!(
                (k.is_wallshot, k.is_headshot, k.is_knife_kill),
                (wall, hs, knife),
                "R10 kill {} late={late}",
                i + 1
            );
        }
        assert!(kills[25].is_last_kill);
        assert_eq!(app.cs2_local_bridge_events.load(Ordering::Relaxed), 8);
        println!(
            "KC_METRIC paired_frames={} late={late} gap_ms={gap} matched_victims={} wallshots=12 smoke=3 takeover=8",
            frames.len(),
            kills.len()
        );
    }
}

fn check_field(results: &[Vec<(u64, &'static str)>]) {
    let tags = |i: usize, lo, hi| {
        results[i]
            .iter()
            .filter(|(ms, _)| (lo..=hi).contains(ms))
            .map(|(_, tag)| *tag)
            .collect::<String>()
    };
    assert_eq!(tags(1, 378000, 380000), "GGG");
    assert_eq!(tags(1, 435000, 439000), "P");
    assert_eq!(tags(1, 550000, 555000), "P");
    assert_eq!(tags(1, 608000, 611000), "P");
    assert_eq!(tags(1, 584000, 587000), ""); // team-only cash isn't an actor
    assert_eq!(tags(2, 67000, 68000), "G");
    assert_eq!(tags(2, 134000, 135000), "K");
    assert_eq!(tags(2, 183000, 184000), "G");
    assert_eq!(tags(2, 239000, 241000), "D");
    assert_eq!(tags(2, 428000, 429000), "D");
    assert_eq!(tags(2, 569000, 570000), "D");
    assert_eq!(tags(2, 310000, 313000), "P");
    assert_eq!(tags(2, 501000, 502000), "F");
    assert_eq!(tags(2, 567000, 568000), "F");
    assert_eq!(tags(3, 433000, 441000), "GGGG");
    assert_eq!(tags(3, 39000, 40000), "P");
    assert_eq!(tags(3, 317000, 318000), "F");
    assert_eq!(tags(3, 387000, 388000), "F");
    assert_eq!(tags(4, 34000, 70000), "NNNN");
    assert_eq!(tags(0, 601000, 603000).len(), 2); // death, then one posthumous kill
    assert_eq!(tags(5, 96000, 105000), "GGK");
    assert_eq!(tags(5, 113000, 124000), "");
    assert_eq!(tags(5, 125000, 127000), "P");
}

#[tokio::test]
async fn one_takeover_event_cannot_suppress_two_rapid_gsi_kills() {
    let app = isolated();
    let mut v = frame(true);
    send(&app, &v).await;
    legacy::simulate_log(app.clone(), &[BRIDGE]).await;
    v["player"]["state"]["round_kills"] = json!(2);
    send(&app, &v).await;
    let hits = events(&app).await;
    assert_eq!(hits.len(), 2);
    assert!(hits[0].is_grenade_kill && hits[1].is_knife_kill);
    assert!(app.mutable.read().await.legacy_pending_kills.is_empty());
}

#[tokio::test]
#[ignore = "requires local D server log via KC_BRIDGE_FILE"]
async fn field_legacy_log() {
    let raw = std::fs::read_to_string(std::env::var_os("KC_BRIDGE_FILE").unwrap()).unwrap();
    let app = isolated();
    let mut v = frame(true);
    let lines: Vec<_> = raw
        .lines()
        .filter(|l| {
            l.starts_with("L 12/28/2026 - 23:")
                && l.get(15..23)
                    .is_some_and(|t| ("23:03:56"..="23:17:19").contains(&t))
        })
        .filter(|l| l.contains("DEATH|controlled=1"))
        .collect();
    // The archived solo session has one LAN controller (unknown auth) and
    // two side switches. Bind the synthetic POV once to that controller.
    let actor = lines[0].split_once("|attacker_name=").unwrap().1.split('|').next().unwrap();
    v["player"]["name"] = json!(actor);
    let mut team = "";
    for line in lines {
        let side = if line.contains("|attacker_team=3") { "CT" } else { "T" };
        if team != side {
            v["player"]["team"] = json!(side);
            send(&app, &v).await;
            team = side;
        }
        legacy::simulate_log(app.clone(), &[line, line]).await;
    }
    let hits = events(&app).await;
    assert_eq!(hits.len(), 22);
    assert_eq!(hits.iter().filter(|e| e.is_grenade_kill).count(), 18);
    assert_eq!(hits.iter().filter(|e| e.is_knife_kill).count(), 1);
}

#[tokio::test]
#[ignore = "requires local CS2 A/E logs via KC_REPLAY_DIR"]
async fn field_cs2_logs() {
    let dir = std::path::PathBuf::from(std::env::var_os("KC_REPLAY_DIR").unwrap());
    let a = std::fs::read_to_string(dir.join("2026_12_28_221957.log")).unwrap();
    let e = std::fs::read_to_string(dir.join("2026_12_28_232245.log")).unwrap();
    // Rebind the single human account in the practice server to the fixture POV.
    let rebind = |line: &str| {
        if let Some((prefix, rest)) = line.split_once("<[U:1:")
            && let Some((_, suffix)) = rest.split_once("]>")
        {
            return format!("{prefix}<[U:1:123]>{suffix}");
        }
        line.to_owned()
    };
    let mut totals = [0; 2];
    for block in a.split("World triggered \"Round_Start\"") {
        let app = isolated();
        let mut v = frame(false);
        let ct = block.contains("SFUI_Notice_Bomb_Defused");
        if ct {
            v["player"]["team"] = json!("CT");
        }
        send(&app, &v).await;
        // No-kit: ten seconds of no changing GSI data plus delivery jitter.
        if block.contains("Begin_Bomb_Defuse_Without_Kit") {
            app.last_gsi_post_unix_ms
                .fetch_sub(10500, Ordering::Relaxed);
        }
        let lines: Vec<_> = block
            .lines()
            .filter(|l| {
                l.get(15..23).is_some_and(|t| t <= "22:31:31")
                    && (l.contains("triggered") || l.contains(" killed ") || l.contains("suicide"))
            })
            .map(rebind)
            .collect();
        cs2::simulate_log(
            app.clone(),
            &lines.iter().map(String::as_str).collect::<Vec<_>>(),
        )
        .await;
        for hit in events(&app).await {
            match hit.event_kind.as_deref() {
                Some("bomb_plant") => totals[0] += 1,
                Some("bomb_defuse") => totals[1] += 1,
                _ => (),
            }
        }
    }
    assert_eq!(totals, [4, 5]);
    let app = isolated();
    let mut v = frame(false);
    v["player"]["team"] = json!("CT");
    send(&app, &v).await;
    let lines: Vec<_> = e
        .lines()
        .filter(|l| {
            l.get(15..23)
                .is_some_and(|t| ("23:22:57"..="23:23:33").contains(&t))
        })
        .map(rebind)
        .collect();
    cs2::simulate_log(
        app.clone(),
        &lines.iter().map(String::as_str).collect::<Vec<_>>(),
    )
    .await;
    let hits = events(&app).await;
    assert_eq!(hits.iter().map(|k| k.money_reward).sum::<u16>(), 1500);
    assert!(hits.iter().all(|k| k.is_grenade_kill));
    assert_eq!(hits.iter().map(|k| k.money_reward).collect::<Vec<_>>(), [600, 300, 300, 300]);
    let app = isolated();
    v["player"]["state"]["health"] = json!(0);
    send(&app, &v).await;
    let lines: Vec<_> = a
        .lines()
        .filter(|l| l.contains("22:29:51:") || l.contains("22:29:52:"))
        .map(rebind)
        .collect();
    cs2::simulate_log(
        app.clone(),
        &lines.iter().map(String::as_str).collect::<Vec<_>>(),
    )
    .await;
    v["player"]["state"]["round_kills"] = json!(1);
    send(&app, &v).await;
    let hits = events(&app).await;
    assert_eq!(hits.len(), 1);
    assert!(hits[0].is_grenade_kill);
}

#[tokio::test]
async fn takeover_with_late_log_still_requires_a_real_kill_and_resets_each_round() {
    let app = isolated();
    let mut v = frame(false);
    send(&app, &v).await;
    v["player"]["state"]["health"] = json!(0);
    send(&app, &v).await;
    v["player"]["steamid"] = json!("76561197960265852");
    v["player"]["state"]["health"] = json!(100);
    send(&app, &v).await;
    cs2::simulate_log(app.clone(), &[KILL]).await;
    v["player"]["steamid"] = json!(ID);
    send(&app, &v).await;
    let kills = || async {
        events(&app)
            .await
            .into_iter()
            .filter(|e| e.event_kind.as_deref() == Some("kill"))
            .count()
    };
    assert_eq!(kills().await, 0);
    cs2::simulate_log(app.clone(), &[KILL]).await;
    assert_eq!(kills().await, 1);
    v["player"]["state"]["round_kills"] = json!(1);
    send(&app, &v).await;
    assert_eq!(kills().await, 1);
    v["map"]["round"] = json!(3);
    v["player"]["state"]["round_kills"] = json!(0);
    send(&app, &v).await;
    cs2::simulate_log(app.clone(), &[KILL]).await;
    assert_eq!(kills().await, 1);
}

#[tokio::test]
async fn early_plant_requires_score_and_held_c4_and_is_not_replayed_by_log() {
    for (held, score, count) in [(true, 40, 0), (false, 42, 0), (true, 42, 1)] {
        let app = isolated();
        let mut v = frame(false);
        v["player"]["state"]["money"] = json!(16000);
        v["player"]["weapons"]["weapon_0"]["state"] =
            json!(if held { "holstered" } else { "active" });
        v["player"]["weapons"]["weapon_1"] =
            json!({"name":"weapon_c4","type":"C4","state":if held {"active"} else {"holstered"}});
        send(&app, &v).await;
        v["player"]["match_stats"]["score"] = json!(score);
        v["player"]["weapons"] = frame(false)["player"]["weapons"].clone();
        send(&app, &v).await;
        assert_eq!(events(&app).await.len(), count);
        if count == 1 {
            v["round"]["bomb"] = json!("planted");
            send(&app, &v).await;
            cs2::simulate_log(
                app.clone(),
                &[r#"L 10:00:00: "A<0><[U:1:123]><TERRORIST>" triggered "Planted_The_Bomb""#],
            )
            .await;
            assert_eq!(events(&app).await.len(), 1);
        }
    }
}

#[tokio::test]
async fn defuse_score_does_not_override_another_actor_or_team_only_award() {
    for (actor, score, mvps, count) in [
        (None, 40, 2, 0),
        (None, 44, 2, 0),
        (None, 40, 3, 0),
        (Some("76561197960265852"), 44, 3, 0),
        (None, 44, 3, 1),
    ] {
        let app = isolated();
        let mut v = frame(false);
        v["player"]["team"] = json!("CT");
        v["round"]["bomb"] = json!("planted");
        send(&app, &v).await;
        v["player"]["state"]["money"] = json!(5500);
        v["player"]["match_stats"]["score"] = json!(score);
        v["player"]["match_stats"]["mvps"] = json!(mvps);
        v["round"]["bomb"] = json!("defused");
        if let Some(id) = actor {
            v["bomb"] = json!({"state":"defused","player":id,"position":"0 0 0"});
        }
        send(&app, &v).await;
        send(&app, &v).await;
        assert_eq!(
            events(&app)
                .await
                .iter()
                .filter(|e| e.event_kind.as_deref() == Some("bomb_defuse"))
                .count(),
            count
        );
    }
}

#[tokio::test]
async fn bridge_v4_enriches_only_matching_kills_and_deduplicates_objectives() {
    let app = isolated();
    let mut v = frame(true);
    send(&app, &v).await;
    let kill = "L 10:00:00: KC4|kill|unknown|2|A|1|inferno|0|Enemy|0|100";
    let plant = "L 10:00:01: KC4|bomb_plant|unknown|2|A|1||0||1|101";
    legacy::simulate_log(app.clone(), &[kill, kill, &plant.replace("|A|", "|B|")]).await;
    assert!(events(&app).await.is_empty());
    app.last_legacy_bridge_activity_unix_ms.store(
        app.last_gsi_post_unix_ms.load(Ordering::Relaxed),
        Ordering::Relaxed,
    );
    v["player"]["state"]["round_kills"] = json!(1);
    send(&app, &v).await;
    let hits = events(&app).await;
    assert_eq!(hits.len(), 1);
    assert!(hits[0].is_grenade_kill && !hits[0].is_knife_kill);
    legacy::simulate_log(app.clone(), &[plant, plant]).await;
    v["bomb"] = json!({"state":"planted","player":ID,"position":"0 0 0"});
    send(&app, &v).await;
    let defuse = format!("L 10:00:11: KC4|bomb_defuse|{ID}|3|A|0||0||0|111");
    v["player"]["team"] = json!("CT");
    v["bomb"]["state"] = json!("defused");
    send(&app, &v).await;
    legacy::simulate_log(app.clone(), &[&defuse]).await;
    let hits = events(&app).await;
    assert_eq!(
        hits.iter()
            .filter_map(|e| e.event_kind.as_deref())
            .collect::<Vec<_>>(),
        ["kill", "bomb_plant", "bomb_defuse"]
    );
}

#[tokio::test]
async fn replay_and_spectator_grenade_and_objective_respect_pov() {
    for legacy_game in [true, false] {
        for replay in [true, false] {
            let app = isolated();
            let mut v = frame(legacy_game);
            let id = "76561197960265852";
            v["player"]["steamid"] = json!(id);
            if replay {
                v["player"]["spectarget"] = json!(id);
            }
            app.spectated_kill_effects_enabled
                .store(!replay, Ordering::Relaxed);
            app.replay_effects_enabled.store(replay, Ordering::Relaxed);
            v["player"]["weapons"] = json!({"weapon_1":{"name":"weapon_hegrenade","type":"Grenade","state":"active","ammo_reserve":1}});
            send(&app, &v).await;
            v["player"]["weapons"] = frame(legacy_game)["player"]["weapons"].clone();
            v["player"]["state"]["round_kills"] = json!(1);
            send(&app, &v).await;
            v["bomb"] = json!({"state":"planted","player":id,"position":"0 0 0"});
            send(&app, &v).await;
            send(&app, &v).await;
            let hits = events(&app).await;
            assert_eq!(hits.len(), 2);
            assert!(hits[0].is_grenade_kill);
            assert_eq!(hits[1].event_kind.as_deref(), Some("bomb_plant"));
        }
    }
}

#[tokio::test]
#[ignore = "requires paired R11 A capture and local server log"]
async fn r11_startup_settings_dual_feed() {
    const ZERO: u64 = (17 * 3600 + 36 * 60 + 52) * 1000 + 481;
    async fn enable_observed_effects(app: &Arc<AppState>) {
        let request = serde_json::from_value(json!({
            "spectated_player_enabled": true,
            "replay_enabled": true,
            "controlled_bot_enabled": true
        }))
        .unwrap();
        let _ = set_spectator_settings(State(app.clone()), axum::Json(request)).await;
    }

    let (frames, batches) = read_pair(
        "replay-2736-1798537012481.jsonl",
        "2026_12_29_173617.log",
        "17:36:53"..="17:42:29",
    );
    assert_eq!(frames.len(), 405);
    // The first frame already has a kill. It must not be played on open.
    let mut previous = frames[0]["gsi"]["player"]["state"]["round_kills"].as_u64().unwrap();
    assert_eq!(previous, 1);
    let mut increments = std::collections::VecDeque::new();
    for row in frames.iter().skip(1) {
        let gsi = &row["gsi"];
        if gsi["player"]["steamid"] != gsi["provider"]["steamid"] {
            continue;
        }
        let count = gsi["player"]["state"]["round_kills"].as_u64().unwrap_or(0);
        if count > previous {
            increments.push_back(ZERO + row["ms"].as_u64().unwrap());
        }
        previous = count;
    }
    assert_eq!(increments.front(), Some(&(ZERO + 12_599)));

    // Match each server kill to one same-second increment, allowing 100 ms
    // for GSI to cross a second boundary. Takeover kills have no increment.
    let mut timeline = ServerBatches::new();
    let mut expected = Vec::new();
    for (ms, lines) in batches {
        let mut at = ms;
        for line in lines {
            if let Some((killer, rest)) = line.split_once("] killed \"") {
                if killer.contains("<[U:1:123]>") {
                    let weapon = rest.split_once("] with \"").unwrap().1;
                    expected.push((
                        weapon.contains("penetrated"),
                        weapon.contains("headshot"),
                        weapon.starts_with("knife"),
                        weapon.starts_with("inferno") || weapon.starts_with("hegrenade"),
                    ));
                    if increments.front().is_some_and(|t| (ms..ms + 1100).contains(t)) {
                        at = increments.pop_front().unwrap();
                    }
                }
            }
            timeline.entry(at).or_default().push(line);
        }
    }
    assert!(increments.is_empty());
    assert_eq!(expected.len(), 34);
    assert_eq!(expected.iter().filter(|k| k.0).count(), 8);
    assert_eq!(expected.iter().filter(|k| k.0 && k.1).count(), 3);
    assert_eq!(expected.iter().filter(|k| k.2).count(), 4);
    assert_eq!(expected.iter().filter(|k| k.3).count(), 6);

    for (sync, before, after) in [
        ("before", true, false),
        ("after", false, true),
        ("resend", true, true),
        ("off", false, false),
    ] {
        let app = isolated();
        app.cs2_local_bridge_connected.store(true, Ordering::Relaxed);
        let mut tail = cs2::TailState::default();
        let start = Instant::now();
        let set_time = |ms| {
            crate::diagnostics::FRAME_TIME.with(|c| c.set(Some(start + Duration::from_millis(ms))))
        };
        let mut logs = timeline.iter().peekable();
        if before {
            enable_observed_effects(&app).await;
        }
        for (index, row) in frames.iter().enumerate() {
            let t = row["ms"].as_u64().unwrap();
            while logs.peek().is_some_and(|(ms, _)| **ms <= ZERO + t) {
                let (&ms, lines) = logs.next().unwrap();
                set_time(ms - ZERO);
                tail.process_batch(&app, lines).await;
            }
            set_time(t);
            send(&app, &local_frame(row)).await;
            if index == 0 {
                if after {
                    // Widget startup posted these settings twice before the next frame.
                    for tick in [76, 138] {
                        set_time(tick);
                        enable_observed_effects(&app).await;
                    }
                }
                assert!(events(&app).await.iter().all(|e| e.event_kind.as_deref() != Some("kill")));
            }
        }
        crate::diagnostics::FRAME_TIME.with(|c| c.set(None));
        tokio::time::sleep(Duration::from_millis(200)).await;
        let actual: Vec<_> = events(&app)
            .await
            .into_iter()
            .filter(|k| k.event_kind.as_deref() == Some("kill"))
            .map(|k| (k.is_wallshot, k.is_headshot, k.is_knife_kill, k.is_grenade_kill))
            .collect();
        assert_eq!(actual, expected, "R11 A sync={sync}");
        assert_eq!(app.cs2_local_bridge_events.load(Ordering::Relaxed), 6);
        println!(
            "KC_METRIC paired_frames={} sync={sync} matched_victims={} wallshots=8 wallshot_headshots=3 knives=4 grenades=6 takeover=6",
            frames.len(),
            actual.len()
        );
    }
}
