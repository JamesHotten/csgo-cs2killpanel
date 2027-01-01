//! R22c operator outcomes, not the old journal's missed events.
use super::r21::{feed, recording, session};
use super::*;

fn count(out: &[KillEvent], kind: &str) -> usize {
    out.iter()
        .filter(|e| e.event_kind.as_deref() == Some(kind))
        .count()
}

#[tokio::test]
async fn r23_personal_assist_on_first_dead_view_not_repeated_at_freeze() {
    for phase in ["live", "over"] {
        let app = session();
        let mut v = frame(false);
        v["map"]["phase"] = json!("live");
        v["player"]["state"] =
            json!({"health":100,"armor":0,"money":3350,"round_kills":2,"round_killhs":0});
        v["player"]["match_stats"] = json!({"kills":10,"assists":0,"deaths":3,"mvps":0,"score":21});
        send(&app, &v).await;
        v["player"]["state"]["health"] = json!(0);
        v["player"]["match_stats"]["deaths"] = json!(4);
        send(&app, &v).await;
        let mut spec = v.clone();
        spec["player"]["steamid"] = json!("76561197960265859");
        spec["player"]["state"]["health"] = json!(70);
        spec["player"]["match_stats"]["assists"] = json!(7);
        send(&app, &spec).await;
        assert_eq!(count(&events(&app).await, "assist"), 0);
        if phase == "over" {
            v["round"] = json!({"phase":"over","win_team":"CT"});
            v["map"]["round"] = json!(3);
            v["map"]["team_ct"]["score"] = json!(2);
        }
        v["player"]["match_stats"]["assists"] = json!(1);
        v["player"]["match_stats"]["score"] = json!(22);
        send(&app, &v).await;
        let out = events(&app).await;
        let a = out.iter().find(|e| e.is_assist).expect(phase);
        assert_eq!((a.round_number, a.money_reward), (2, 0));
        assert!(a.target_name.is_none() && a.weapon_name.is_none());
        v["round"] = json!({"phase":"freezetime"});
        v["map"]["round"] = json!(3);
        v["map"]["team_ct"]["score"] = json!(2);
        v["player"]["state"]["health"] = json!(100);
        v["player"]["state"]["round_kills"] = json!(0);
        send(&app, &v).await;
        assert_eq!(count(&events(&app).await, "assist"), 1);
    }
}

#[tokio::test]
async fn r23_capped_defuse_requires_an_uninterrupted_personal_action() {
    for legacy in [false, true] {
        for case in ["local", "cancel", "other", "unknown"] {
            let app = session();
            let mut v = frame(legacy);
            v["player"]["team"] = json!("CT");
            v["player"]["state"]["money"] = json!(15700);
            v["round"]["bomb"] = json!("planted");
            v["bomb"] = json!({"state":"defusing","position":"0 0 0","player":if case=="unknown"{"0"}else{ID}});
            send(&app, &v).await;
            v["bomb"]["player"] = json!("0");
            if case == "cancel" {
                v["bomb"]["state"] = json!("planted");
            }
            send(&app, &v).await;
            v["player"]["state"]["money"] = json!(16000);
            v["round"] = json!({"phase":"over","bomb":"defused","win_team":"CT"});
            v["bomb"]["state"] = json!("defused");
            if case == "other" {
                v["bomb"]["player"] = json!("76561197960265852");
            }
            send(&app, &v).await;
            send(&app, &v).await;
            assert_eq!(
                count(&events(&app).await, "bomb_defuse"),
                usize::from(case == "local"),
                "legacy={legacy} case={case}"
            );
        }
    }
}

#[tokio::test]
#[ignore = "R22c Game Bar restart: first successful attach has to carry 4, 5, win"]
async fn r23_field_open() {
    let app = session();
    let start = Instant::now();
    for row in recording("31480-1798771821785") {
        if row["ms"].as_u64().unwrap() > 1000 {
            break;
        }
        if row["gsi"].is_object() {
            feed(&app, row, start).await;
        }
    }
    sleep(Duration::from_millis(200)).await;
    let first = app.events.wait_for_events(0, Duration::ZERO).await.unwrap();
    let opened = first.events[0].published_unix_ms - 19;
    let batch = app.events.attach(Some(opened), opened + 500).await;
    assert_eq!(
        batch
            .events
            .iter()
            .map(|e| e.event.kill_count)
            .collect::<Vec<_>>(),
        [4, 5, 0]
    );
    assert!(
        app.events
            .wait_for_events(batch.cursor, Duration::ZERO)
            .await
            .is_none()
    );
    assert!(
        app.events
            .attach(Some(opened + 800), opened + 900)
            .await
            .events
            .is_empty()
    );
}

#[tokio::test]
#[ignore = "R22c Bridge: mirrored raw controlled kills"]
async fn r23_field_bridge() {
    let raw = std::fs::read_to_string(std::env::var_os("KC_BRIDGE_FILE").unwrap()).unwrap();
    for (time, n) in [("11:40:09", 2), ("11:41:54", 3)] {
        let rows: Vec<_> = raw
            .lines()
            .filter(|s| {
                s.starts_with("L 01/01/2027 - ")
                    && s.get(15..23) == Some(time)
                    && s.contains("DEATH|controlled=1")
            })
            .collect();
        assert_eq!(rows.len(), n);
        let mut v = frame(true);
        v["player"]["team"] = json!(if rows[0].contains("attacker_team=3") {
            "CT"
        } else {
            "T"
        });
        v["player"]["name"] = json!(
            rows[0]
                .split("attacker_name=")
                .nth(1)
                .unwrap()
                .split('|')
                .next()
                .unwrap()
        );
        let app = session();
        send(&app, &v).await;
        legacy::simulate_log(app.clone(), &rows).await;
        legacy::simulate_log(app.clone(), &rows).await;
        let hits = r16_edges::kills(&app).await;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].is_grenade_kill, n == 3);
        assert_eq!(hits[0].is_wallshot && hits[0].is_headshot, n == 2);
        assert_eq!(hits[0].money_reward, if n == 2 { 200 } else { 900 });
    }
}

#[tokio::test]
#[ignore = "R22c ServerLog: timeout then same victim assist 37 ms before log"]
async fn r23_field_serverlog() {
    let log = std::fs::read_to_string(
        std::path::PathBuf::from(std::env::var_os("KC_REPLAY_DIR").unwrap())
            .join("2027_01_01_115956.log"),
    )
    .unwrap();
    let lines: Vec<_> = log
        .lines()
        .filter(|l| {
            l.get(15..23) == Some("12:03:40")
                && (l.contains(" killed ") || l.contains(" assisted killing "))
        })
        .map(|l| {
            let (prefix, rest) = l.split_once("<[U:1:").unwrap();
            let (_, suffix) = rest.split_once("]>").unwrap();
            format!("{prefix}<[U:1:123]>{suffix}")
        })
        .collect();
    assert_eq!(lines.len(), 2);
    let app = session();
    let mut tail = cs2::TailState::default();
    let start = Instant::now();
    let mut exercised = false;
    for mut row in recording("5776-1798775938591") {
        let ms = row["ms"].as_u64().unwrap();
        if !row["gsi"].is_object() || !(271000..=282378).contains(&ms) {
            continue;
        }
        let g = &mut row["gsi"];
        if g["player"]["steamid"] == g["provider"]["steamid"] {
            g["player"]["steamid"] = json!(ID);
        }
        g["provider"]["steamid"] = json!(ID);
        if ms == 282378 {
            exercised = true;
            tail.process_batch(
                &app,
                &[
                    r#"L 12:03:36: "A<0><[U:1:123]><CT>" [1 2 3] committed suicide with "world""#
                        .into(),
                    r#"L 12:03:40: World triggered "Round_End""#.into(),
                ],
            )
            .await;
            tokio::join!(feed(&app, row, start), async {
                sleep(Duration::from_millis(37)).await;
                tail.process_batch(&app, &lines).await;
            });
        } else {
            feed(&app, row, start).await;
        }
    }
    assert!(exercised);
    let out = events(&app).await;
    assert_eq!(count(&out, "assist"), 0);
    assert_eq!(out.iter().filter(|e| e.money_reward == 100).count(), 1);
}

#[tokio::test]
#[ignore = "R22c pure CS2: separate personal, team and delayed money"]
async fn r23_field_economy() {
    let first = r22::replay("5776-1798778669777", 265).await;
    let second = r22::replay("5776-1798780124511", 247).await;
    // 12:49:36 was live; 12:59:17 was the next freeze after spectating.
    assert_eq!(count(&first, "assist"), 1);
    assert_eq!(first.iter().find(|e| e.is_assist).unwrap().round_number, 2);
    assert!(
        first
            .iter()
            .filter(|e| e.is_assist)
            .all(|e| e.money_reward == 0)
    );
    assert_eq!(count(&second, "bomb_defuse"), 1);
    assert_eq!(count(&second, "bomb_plant"), 3);
    for (events, kind, amount) in [
        (&first, "round_win", 3300),
        (&first, "round_win", 3400),
        (&first, "round_loss", 0),
        (&second, "round_win", 3350),
        (&second, "round_loss", 3400),
        (&second, "round_loss", 2500),
    ] {
        assert!(
            events
                .iter()
                .any(|e| e.event_kind.as_deref() == Some(kind) && e.money_reward == amount),
            "{kind} {amount}"
        );
    }
}

#[tokio::test]
#[ignore = "R22c replay seek, actual plant and actual kit defuse"]
async fn r23_field_seek() {
    let app = session();
    let start = Instant::now();
    let base = 1798781232654u64;
    for part in [base, 1798781499446] {
        for mut row in recording(&format!("5776-{part}")) {
            let t = part - base + row["ms"].as_u64().unwrap();
            if !row["gsi"].is_object() || !(104000..=282000).contains(&t) {
                continue;
            }
            row["ms"] = json!(t);
            feed(&app, row, start).await;
        }
    }
    sleep(Duration::from_millis(200)).await;
    let out = events(&app).await;
    let tags: Vec<_> = out
        .iter()
        .map(|e| (e.event_kind.as_deref().unwrap(), e.money_reward))
        .collect();
    assert_eq!(
        tags,
        [
            ("bomb_plant", 300),
            ("kill", 300),
            ("bomb_defuse", 300),
            ("round_win", 3750)
        ]
    );
}

#[tokio::test]
#[ignore = "R22c pure Legacy transfer and CT defuses"]
async fn r23_field_legacy() {
    let out = r22::replay("5776-1798772194681", 546).await;
    let awp: Vec<_> = out
        .iter()
        .filter(|e| e.event_kind.as_deref() == Some("kill") && e.money_reward == 100)
        .map(|e| e.kill_count)
        .collect();
    assert_eq!(awp, [1, 2, 1, 2]);
    assert_eq!(count(&out, "kill"), 29);
    assert_eq!(count(&out, "bomb_plant"), 6);
    assert_eq!(count(&out, "bomb_defuse"), 2);
    assert!(
        out.iter()
            .any(|e| e.is_knife_kill && e.is_last_kill && e.kill_count == 5)
    );
}

#[tokio::test]
async fn r23_assist_after_timeout_waits_for_matching_log_only() {
    for same in [true, false] {
        let app = session();
        let mut v = frame(false);
        send(&app, &v).await;
        v["player"]["state"]["health"] = json!(0);
        send(&app, &v).await;
        v["player"]["state"]["health"] = json!(100);
        v["player"]["steamid"] = json!("76561197960265852");
        send(&app, &v).await;
        v["player"]["steamid"] = json!(ID);
        send(&app, &v).await;
        let mut tail = cs2::TailState::default();
        tail.process_batch(&app, &[r#"L 15:16:42: World triggered "Round_End""#.into()])
            .await;
        v["map"]["round"] = json!(3);
        v["round"] = json!({"phase":"over","win_team":"CT"});
        send(&app, &v).await;
        assert!(app.mutable.read().await.local_evidence.controlled_finish);
        v["player"]["match_stats"]["assists"] = json!(2);
        let victim = if same { "B<4>" } else { "C<5>" };
        let lines = [
            KILL.into(),
            format!(
                r#"L 15:16:43: "A<0><[U:1:123]><TERRORIST>" assisted killing "{victim}<BOT><CT>""#
            ),
        ];
        tokio::join!(send(&app, &v), async {
            sleep(Duration::from_millis(37)).await;
            tail.process_batch(&app, &lines).await;
        });
        send(&app, &v).await;
        assert_eq!(count(&events(&app).await, "assist"), usize::from(!same));
    }
}
