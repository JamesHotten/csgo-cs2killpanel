//! Legacy: a prior verified connection can buy one poll, never another POV's evidence.
use super::*;
use tokio::time::{sleep, timeout};

const OTHER: &str = "76561197960265852";

#[tokio::test]
async fn verified_bridge_survives_a_blank_round_but_not_a_session_change() {
    let cases = [
        "switch",
        "same",
        "miss",
        "map",
        "provider",
        "gap",
        "old_file",
        "no_bridge",
        "expired",
        "replay",
        "skipped",
        "disabled",
        "no_match",
    ];
    for case in cases {
        let app = isolated();
        app.spectated_kill_effects_enabled
            .store(true, Ordering::Relaxed);
        app.legacy_bridge_connected.store(true, Ordering::Relaxed);
        let mut v = frame(true);
        send(&app, &v).await;
        let activity = &app.last_legacy_bridge_activity_unix_ms;
        let now = app.last_gsi_post_unix_ms.load(Ordering::Relaxed);
        activity.store(now, Ordering::Relaxed);
        if case != "old_file" {
            let row = format!("L test: KC4|kill|{ID}|2|A|1|ak47|0|B|0|10|penetrated=1");
            legacy::simulate_log(app.clone(), &[&row]).await;
            v["player"]["state"]["round_kills"] = json!(1);
            send(&app, &v).await;
        }
        let next = if case == "same" { ID } else { OTHER };
        v["player"]["steamid"] = json!(next);
        v["player"]["state"]["round_kills"] = json!(0);
        if case == "map" {
            v["map"]["name"] = json!("de_elsewhere");
        }
        if case == "provider" {
            v["provider"]["steamid"] = json!("76561197960265877");
        }
        if case == "gap" {
            app.last_gsi_post_unix_ms
                .store(now - 21_000, Ordering::Relaxed);
        }
        if case == "disabled" {
            app.spectated_kill_effects_enabled
                .store(false, Ordering::Relaxed);
        }
        if case == "replay" {
            v["player"]["spectarget"] = json!(OTHER);
        }
        if case == "no_bridge" {
            app.legacy_bridge_connected.store(false, Ordering::Relaxed);
        }
        for round in [3, 4] {
            if case == "skipped" && round == 3 {
                continue;
            }
            v["map"]["round"] = json!(round);
            for phase in ["freezetime", "live"] {
                v["round"]["phase"] = json!(phase);
                send(&app, &v).await;
            }
            v["player"].as_object_mut().unwrap().remove("spectarget");
            app.spectated_kill_effects_enabled
                .store(true, Ordering::Relaxed);
        }
        activity.store(
            now - if case == "expired" { 121_000 } else { 46_000 },
            Ordering::Relaxed,
        );
        v["player"]["state"]["round_kills"] = json!(1);
        let before = events(&app).await.len();
        let delayed = matches!(case, "same" | "switch");
        if delayed {
            let later = async {
                sleep(Duration::from_millis(22)).await;
                let row = format!("L test: KC4|kill|{next}|2|A|1|awp|0|C|0|20|penetrated=1");
                legacy::simulate_log(app.clone(), &[&row]).await;
            };
            tokio::join!(send(&app, &v), later);
        } else if case == "miss" || case == "no_match" {
            if case == "no_match" {
                let row = format!("L test: KC4|kill|{ID}|2|A|1|awp|0|C|0|20|penetrated=1");
                legacy::simulate_log(app.clone(), &[&row]).await;
            }
            send(&app, &v).await;
            v["player"]["state"]["round_kills"] = json!(2);
            timeout(Duration::from_millis(40), send(&app, &v))
                .await
                .expect("poll repeated");
        } else {
            timeout(Duration::from_millis(40), send(&app, &v))
                .await
                .unwrap_or_else(|_| panic!("unexpected wait: {case}"));
        }
        let hits = events(&app).await;
        assert_eq!(hits[before].is_wallshot, delayed, "{case}");
        assert_eq!(hits[before].is_knife_kill, !delayed, "{case}");
    }
    println!("KC_METRIC legacy_session_cases={}", cases.len());
}

fn controlled_row(n: u16, last: bool) -> String {
    let alive = if last { 0 } else { 5u16.saturating_sub(n).max(1) };
    format!(
        "L test: DEATH|controlled=1|controlled_bot_uid=18|controlled_count={n}|enemies_alive_after={alive}|attacker_uid=22|attacker_auth={ID}|attacker_name=A|attacker_team=2|attacker_unique=1|bot_unique=1|victim_uid={}|victim_name=B|weapon=galilar|headshot=0|tick={}|round_ordinal={n}",
        30 + n,
        200 + n
    )
}

#[tokio::test]
async fn late_takeover_streak_is_one_shot_and_scoped() {
    use crate::state::CrossfireStreakMode as Mode;
    let cases = [
        "life",
        "shared",
        "loop",
        "timed",
        "off",
        "no_streak",
        "expired",
        "restarted",
        "different_bot",
        "different_controller",
        "old_tick",
        "skipped_count",
        "death",
        "not_last",
        "new_round",
        "back_to_live",
        "repeated_over",
        "changed_map",
        "disabled",
    ];
    for case in cases {
        let app = isolated();
        let (mode, window) = match case {
            "loop" => (Mode::Loop, 3),
            "timed" => (Mode::Custom, 100),
            "no_streak" => (Mode::None, 0),
            _ => (Mode::Life, 0),
        };
        app.crossfire_streak_mode
            .store(mode.as_u8(), Ordering::Relaxed);
        app.crossfire_streak_window_ms
            .store(window, Ordering::Relaxed);
        app.crossfire_mode_active
            .store(!matches!(case, "off" | "shared"), Ordering::Relaxed);
        app.shared_streak_mode_active
            .store(case == "shared", Ordering::Relaxed);
        let mut v = frame(true);
        send(&app, &v).await;
        for i in 1..=4 {
            let line = controlled_row(i, false);
            legacy::simulate_log(app.clone(), &[&line]).await;
        }
        if case == "timed" {
            sleep(Duration::from_millis(115)).await;
        }
        v["map"]["round"] = json!(3);
        v["map"]["team_t"]["score"] = json!(2);
        v["round"] = json!({"phase":"over", "win_team":"T"});
        if case == "death" {
            v["player"]["state"]["health"] = json!(0);
        }
        send(&app, &v).await;
        match case {
            "expired" => sleep(Duration::from_millis(180)).await,
            "new_round" | "back_to_live" => {
                if case == "new_round" {
                    v["round"] = json!({"phase":"freezetime"});
                    send(&app, &v).await;
                }
                v["round"] = json!({"phase":"live"});
                send(&app, &v).await;
            }
            "repeated_over" => send(&app, &v).await,
            "changed_map" => {
                v["map"]["name"] = json!("de_elsewhere");
                send(&app, &v).await;
            }
            "disabled" => app
                .controlled_bot_effects_enabled
                .store(false, Ordering::Relaxed),
            _ => {}
        }
        let last = controlled_row(5, case != "not_last");
        let row = match case {
            "different_bot" => last.replace("bot_uid=18", "bot_uid=99"),
            "different_controller" => last.replace("attacker_uid=22", "attacker_uid=17"),
            "old_tick" => last.replace("tick=205", "tick=190"),
            "skipped_count" => last.replace("controlled_count=5", "controlled_count=6"),
            "restarted" => last.replace("controlled_count=5", "controlled_count=1"),
            _ => last,
        };
        let mirrored = row.replace("L test:", "L other:");
        legacy::simulate_log(app.clone(), &[&row, &mirrored]).await;
        let hits: Vec<_> = events(&app)
            .await
            .into_iter()
            .filter(|k| k.event_kind.as_deref() == Some("kill"))
            .collect();
        assert_eq!(hits.len(), if case == "disabled" { 4 } else { 5 }, "{case}");
        if case == "disabled" {
            continue;
        }
        let expected = match case {
            "life" | "shared" | "off" | "repeated_over" => 5,
            "loop" => 2,
            _ => 1,
        };
        assert_eq!(hits[4].kill_count, expected, "{case}");
        assert_eq!(hits[4].is_last_kill, case != "not_last", "{case}");
        assert!(!hits[4].is_first_kill, "{case}");
    }
    println!("KC_METRIC legacy_late_streak_cases={}", cases.len());
}
