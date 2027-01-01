use super::r21::{feed, recording, session};
use super::*;

#[tokio::test]
#[ignore = "R24 seven live checks, including separate +50 and +100 payments"]
async fn r24_field_full_journal() {
    let input = recording("48948-1798825140283");
    assert_eq!(input.iter().filter(|r| r["gsi"].is_object()).count(), 387);
    let expected: Vec<_> = input.iter().filter(|r| r["event"].is_string()).collect();
    assert_eq!(expected.len(), 37);
    let bonuses: Vec<_> = expected
        .windows(2)
        .filter(|w| w[1]["event"] == "ct_team_bonus")
        .map(|w| {
            assert_eq!(w[0]["event"], "round_win");
            (
                w[0]["reward"].as_u64().unwrap(),
                w[1]["reward"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(bonuses, [(3250, 50), (3300, 100)]);
    let journal = input
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    replay_stream(&[(0, &journal)], true).await;
}

#[tokio::test]
#[ignore = "R19 observed assist on return to self, followed by a new live assist"]
async fn r24_field_assist_boundary() {
    let app = session();
    let start = Instant::now();
    let mut checkpoints = Vec::new();
    for row in recording("4664-1798706105728") {
        if !row["gsi"].is_object() {
            continue;
        }
        let ms = row["ms"].as_u64().unwrap();
        feed(&app, row, start).await;
        if matches!(ms, 400856 | 404900 | 417652 | 419306) {
            let out = events(&app).await;
            let assists: Vec<_> = out.iter().filter(|e| e.is_assist).collect();
            assert!(
                assists
                    .iter()
                    .all(|e| e.money_reward == 0 && e.kill_count == 0)
            );
            checkpoints.push((ms, assists.len()));
        }
    }
    assert_eq!(
        checkpoints,
        [(400856, 4), (404900, 4), (417652, 4), (419306, 5)]
    );
}

#[tokio::test]
#[ignore = "R23 fifth group: live CS2 with no allplayers or ServerLog"]
async fn r24_field_ct_and_assists() {
    for mode in [MoneyRewardMode::Rules, MoneyRewardMode::Delta] {
        let app = session();
        app.money_reward_mode.store(mode.as_u8(), Ordering::Relaxed);
        let start = Instant::now();
        let mut frames = 0;
        let mut over = false;
        for row in recording("55280-1798821498335") {
            if row["gsi"].is_object() {
                let next = row["gsi"]["round"]["phase"] == "over";
                feed(&app, row, start).await;
                if next && !over {
                    sleep(Duration::from_millis(200)).await;
                }
                over = next;
                frames += 1;
            }
        }
        assert_eq!(frames, 498);
        sleep(Duration::from_millis(220)).await;
        let out = events(&app).await;
        let amounts = |kind: &str| {
            out.iter()
                .filter(|e| e.event_kind.as_deref() == Some(kind))
                .map(|e| (e.round_number, e.money_reward))
                .collect::<Vec<_>>()
        };
        assert_eq!(amounts("assist"), [(1, 0), (4, 0)]);
        assert_eq!(amounts("ct_team_bonus"), [(2, 50), (3, 50), (4, 50)]);
        let wins = amounts("round_win");
        assert_eq!(wins.len(), 15);
        assert_eq!(
            &wins[..7],
            &[
                (1, 3400),
                (2, 3250),
                (3, 3250),
                (4, 3250),
                (5, 3350),
                (6, 3300),
                (7, 3350)
            ]
        );
        assert_eq!(wins.last(), Some(&(9, 3500)));
        assert_eq!(amounts("bomb_defuse"), [(5, 300), (6, 300)]);
    }
}

#[tokio::test]
async fn ct_payment_is_only_the_unreported_part_of_one_verified_wallet() {
    use r16_edges::at;
    for case in [
        "partial",
        "known",
        "wrong_unit",
        "too_large",
        "wingman",
        "cap",
        "replay",
        "legacy",
        "loss",
        "switch",
        "new_round",
        "late",
        "kill",
        "purchase",
        "combined",
        "defuse",
        "wrong_base",
        "early",
    ] {
        let app = session();
        let start = Instant::now();
        let mut v = frame(case == "legacy");
        v["map"]["name"] = json!("de_test");
        v["map"]["phase"] = json!("live");
        v["player"]["team"] = json!("CT");
        v["player"]["state"]["round_kills"] = json!(1);
        let wallet = if case == "cap" { 12600 } else { 2000 };
        v["player"]["state"]["money"] = json!(wallet);
        match case {
            "wingman" => v["map"]["mode"] = json!("scrimcomp2v2"),
            "replay" => v["player"]["spectarget"] = json!(ID),
            "defuse" => v["round"]["bomb"] = json!("planted"),
            _ => {}
        }
        at(&app, &v, start, 0).await;
        v["round"] = json!({"phase":"over","win_team":"CT"});
        v["map"]["round"] = json!(3);
        v["map"]["team_ct"]["score"] = json!(2);
        let base = match case {
            "combined" => 3400,
            "wingman" => 2750,
            "wrong_base" => 3000,
            "defuse" => {
                v["round"]["bomb"] = json!("defused");
                v["bomb"] = json!({"state":"defused","position":"0 0 0","player":ID});
                3800
            }
            "loss" => {
                v["round"]["win_team"] = json!("T");
                3250
            }
            _ => 3250,
        };
        v["player"]["state"]["money"] = json!(wallet + base);
        at(&app, &v, start, 1000).await;
        if case == "combined" {
            sleep(Duration::from_millis(200)).await;
            let out = events(&app).await;
            let win = out
                .iter()
                .find(|e| e.event_kind.as_deref() == Some("round_win"))
                .unwrap();
            assert_eq!(win.money_reward, 3400);
        }
        if case == "purchase" {
            v["player"]["state"]["money"] = json!(wallet + base - 200);
            at(&app, &v, start, 3000).await;
        }
        match case {
            "switch" => v["player"]["steamid"] = json!("76561197960265859"),
            "new_round" => v["round"] = json!({"phase":"freezetime"}),
            "kill" => v["player"]["state"]["round_kills"] = json!(2),
            _ => {}
        }
        let amount = match case {
            "known" => 50,
            "wrong_unit" => 125,
            "too_large" => 300,
            _ => 150,
        };
        v["player"]["state"]["money"] = json!(wallet + base + amount);
        let t = match case {
            "late" => 18000,
            "early" => 1200,
            _ => 7700,
        };
        at(&app, &v, start, t).await;
        at(&app, &v, start, t + 1).await;
        v["player"]["state"]["money"] = json!(wallet + base + amount + 150);
        at(&app, &v, start, t + 2).await;
        let out = events(&app).await;
        let corrections: Vec<_> = out
            .iter()
            .filter(|e| e.event_kind.as_deref() == Some("ct_team_bonus"))
            .collect();
        assert_eq!(
            corrections.len(),
            usize::from(matches!(case, "partial" | "defuse")),
            "{case}"
        );
        if let Some(e) = corrections.first() {
            assert_eq!((e.money_reward, e.kill_count), (100, 0));
            assert!(!e.play_main_animation && !e.is_assist && e.animation_key.is_none());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn ct_duplicate_settlement_frames_never_replay_victory_or_pay_twice() {
    use r16_edges::at;
    for (wallet, kills, paid, correction) in [
        (2000, 0, 50, 50),
        (2000, 1, 50, 0),
        (2000, 1, 150, 100),
        (12600, 1, 150, 0), // payment reaches the cap; amount is ambiguous
        (16000, 5, 0, 0),
    ] {
        let app = session();
        let start = Instant::now();
        let mut v = frame(false);
        v["map"]["name"] = json!("de_test");
        v["map"]["phase"] = json!("live");
        v["player"]["team"] = json!("CT");
        v["player"]["state"]["round_kills"] = json!(kills);
        v["player"]["state"]["money"] = json!(wallet);
        at(&app, &v, start, 0).await;
        v["round"] = json!({"phase":"over","win_team":"CT"});
        v["map"]["round"] = json!(3);
        v["map"]["team_ct"]["score"] = json!(2);
        for (ms, cash) in [(1000, wallet + 3250), (7540, wallet + 3250 + paid)] {
            v["player"]["state"]["money"] = json!(cash.min(16000));
            at(&app, &v, start, ms).await;
            at(&app, &v, start, ms + 1).await;
            sleep(Duration::from_millis(300)).await;
        }
        let out = events(&app).await;
        let mut expected = vec![("round_win", 3250 + kills * 50)];
        if correction > 0 {
            expected.push(("ct_team_bonus", correction));
        }
        let actual: Vec<_> = out
            .iter()
            .map(|e| (e.event_kind.as_deref().unwrap(), e.money_reward))
            .collect();
        assert_eq!(
            actual, expected,
            "wallet={wallet}, kills={kills}, paid={paid}"
        );
    }
}
