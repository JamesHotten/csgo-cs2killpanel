//! R21 field outcomes verified by the operator. The original journals have
//! known omissions and must not be used as golden output.
use super::r21::{feed, recording, session};
use super::*;

pub(super) async fn replay(id: &str, expected: usize) -> Vec<KillEvent> {
    let app = session();
    let start = Instant::now();
    let mut over = false;
    let mut n = 0;
    for row in recording(id) {
        if !row["gsi"].is_object() {
            continue;
        }
        n += 1;
        let next = row["gsi"]["round"]["phase"] == "over";
        feed(&app, row, start).await;
        if next && !over {
            sleep(Duration::from_millis(200)).await;
        }
        over = next;
    }
    assert_eq!(n, expected);
    events(&app).await
}

#[tokio::test]
#[ignore = "R21 Legacy reopen and round timeout recordings"]
async fn r22_field_reopen() {
    for (id, n, want) in [
        ("656-1798743366263", 35, vec![1, 2, 3]),
        (
            "26396-1798743476164",
            175,
            vec![4, 5, 1, 2, 3, 4, 5, 1, 2, 3, 4, 5, 1, 2, 3, 4, 5],
        ),
    ] {
        let out = replay(id, n).await;
        let seq: Vec<_> = out
            .iter()
            .filter(|e| e.event_kind.as_deref() == Some("kill"))
            .map(|e| e.kill_count)
            .collect();
        assert_eq!(seq, want);
        if n == 175 {
            let wins: Vec<_> = out
                .iter()
                .filter(|e| e.event_kind.as_deref() == Some("round_win"))
                .collect();
            assert_eq!(wins.len(), 4);
            assert!(wins.iter().all(|w| w.money_reward == 3250));
        }
    }
}

#[tokio::test]
#[ignore = "R21: replace the CT's first observed credit with a split defuse"]
async fn r22_field_credit_requires_confirmation() {
    for defuse in [true, false] {
        let app = session();
        let start = Instant::now();
        let mut exercised = false;
        for mut row in recording("26396-1798743808370") {
            if !row["gsi"].is_object() || row["ms"].as_u64().unwrap() < 635000 {
                continue;
            }
            if row["ms"] != 693214 {
                feed(&app, row, start).await;
                continue;
            }
            let before = events(&app).await.len();
            feed(&app, row.clone(), start).await;
            assert!(app.mutable.read().await.pending_ct_credit.is_some());
            row["ms"] = json!(693230);
            if defuse {
                row["gsi"]["round"] = json!({"phase":"over","bomb":"defused","win_team":"CT"});
                row["gsi"]["player"]["state"]["money"] = json!(8950);
            }
            feed(&app, row.clone(), start).await;
            sleep(Duration::from_millis(160)).await;
            row["ms"] = json!(693600);
            feed(&app, row, start).await;
            let out = events(&app).await;
            assert_eq!(
                out[before..]
                    .iter()
                    .filter(|e| e.event_kind.as_deref() == Some("kill"))
                    .count(),
                usize::from(!defuse)
            );
            if defuse {
                assert_eq!(
                    app.mutable
                        .read()
                        .await
                        .active_player
                        .crossfire_streak_kills,
                    0
                );
            }
            exercised = true;
            break;
        }
        assert!(exercised);
    }
}

#[tokio::test]
#[ignore = "R21 Legacy capped fifth, C4 transfers and controlled CT"]
async fn r22_field_legacy() {
    let out = replay("26396-1798743808370", 577).await;
    let mut tags = Vec::new();
    for e in &out {
        let tag = match e.event_kind.as_deref() {
            Some("kill") => format!(
                "{}{}",
                e.kill_count,
                if e.is_knife_kill {
                    "K"
                } else if e.is_grenade_kill {
                    "G"
                } else {
                    ""
                }
            ),
            Some("round_win") => format!("W{}", e.money_reward),
            Some("round_loss") => format!("L{}", e.money_reward),
            Some("bomb_plant") => "P".to_string(),
            Some("player_death") => continue,
            kind => panic!("unexpected {kind:?}"),
        };
        tags.push(tag);
    }
    // No personal defuse on capped team-only payments: there is no actor,
    // personal credit or score delta to distinguish the teammate case.
    let expected = concat!(
        "L1400 1 3G 4G W3250 ",
        "1 2 3 4 5K W3250 1 2 3 4 5K W3250 2G W3250 1 2 3 4 5K W3250 ",
        "P W3500 P W3500 P 1 2 L1400 L0 P W3500"
    );
    assert_eq!(tags.join(" "), expected);
    let knives: Vec<_> = out.iter().filter(|e| e.is_knife_kill).collect();
    assert!(
        knives
            .iter()
            .all(|k| k.is_last_kill && k.money_reward == 1500)
    );
    println!(
        "KC_METRIC R22 Legacy 577 frames, 4 plants, 3 fifth knives; capped defuse unattributed"
    );
}
