//! Legacy 2026-12-30: recorded GSI and delivery offsets, actual KC4/DEATH facts.
//! Never use the R14 output events (two of them were wrong) as expectations.
use super::*;
use std::{fs, path::PathBuf};

fn capture(span: std::ops::Range<u64>) -> Vec<Value> {
    let file = PathBuf::from(std::env::var_os("KC_FIELD_DIR").unwrap())
        .join("replay-49368-1798600200376.jsonl");
    fs::read_to_string(file)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .filter(|r| span.contains(&r["ms"].as_u64().unwrap()))
        .collect()
}

fn bridge() -> String {
    fs::read_to_string(std::env::var_os("KC_BRIDGE_FILE").unwrap()).unwrap()
}

fn session() -> Arc<AppState> {
    let app = isolated();
    app.gsi_game_version
        .store(GsiGameVersion::CsgoLegacy.as_u8(), Ordering::Relaxed);
    app.spectated_kill_effects_enabled
        .store(true, Ordering::Relaxed);
    app.controlled_bot_effects_enabled
        .store(true, Ordering::Relaxed);
    app.legacy_bridge_connected.store(true, Ordering::Relaxed);
    app.crossfire_streak_mode.store(
        crate::state::CrossfireStreakMode::Loop.as_u8(),
        Ordering::Relaxed,
    );
    app.crossfire_streak_window_ms.store(8, Ordering::Relaxed);
    app
}

// FRAME_TIME controls GSI evidence age. The file watcher uses a separate
// wall-clock activity timestamp: age that too, without a real 46-second sleep.
fn activity(app: &AppState, age_ms: u64) {
    let now = app.last_gsi_post_unix_ms.load(Ordering::Relaxed);
    app.last_legacy_bridge_activity_unix_ms
        .store(now.saturating_sub(age_ms), Ordering::Relaxed);
}

async fn inject(app: &Arc<AppState>, records: &[String]) {
    activity(app, 0);
    let mirrors: Vec<_> = records.iter().flat_map(|s| [s.as_str(); 2]).collect();
    legacy::simulate_log(app.clone(), &mirrors).await;
}

#[tokio::test]
#[ignore = "requires 2026-12-30 Legacy GSI and dedicated server log"]
async fn r15_live_quiet_awp() {
    let rows = capture(0..160_625);
    let raw = bridge();
    let mut lines = Vec::new();
    let mut actor = None;
    let observed_usp = rows.iter().find(|r| r["ms"] == 39_645).unwrap()["gsi"]["player"]["steamid"]
        .as_str()
        .unwrap();
    let mut last_before_awp = None;
    let mut ticks = Vec::new();
    for line in raw.lines().filter(|s| s.starts_with("L 12/30/2026 - 11:")) {
        let time = &line[15..23];
        if !("11:10:39"..="11:12:33").contains(&time) {
            continue;
        }
        if time < "11:11:38" {
            last_before_awp = Some(time);
            if time != "11:10:39" {
                continue;
            }
        }
        let mut f: Vec<_> = line.split('|').collect();
        assert!(line.contains(": KC4|kill|"));
        if lines.is_empty() {
            // The first kill is by the spectated player, not the LAN host.
            assert!(f[6] == "usp_silencer" && f[2] != "unknown");
            f[2] = observed_usp;
        } else {
            assert!(
                f[6] == "awp"
                    && f[2] == "unknown"
                    && actor.get_or_insert_with(|| f[4].to_owned()) == f[4]
            );
        }
        f[4] = "POV";
        let victim = format!("Target{}", lines.len());
        f[8] = &victim;
        ticks.push(f[10].parse::<u32>().unwrap());
        lines.push(f.join("|"));
    }
    assert_eq!(last_before_awp, Some("11:10:52"));
    assert_eq!(lines.len(), 11);
    for i in [1, 3, 6, 8] {
        assert_eq!(ticks[i], ticks[i + 1]);
    }
    let (frames, output) = replay_kc4(rows, &lines, 39_645, &[]).await;
    assert_eq!(frames, 84);
    let hits: Vec<_> = output
        .into_iter()
        .filter(|k| k.event_kind.as_deref() == Some("kill"))
        .map(|k| (k.kill_count, k.is_wallshot, k.is_headshot, k.is_last_kill))
        .collect();
    assert_eq!(
        hits,
        [
            (1, false, true, false),
            (2, true, true, false),
            (4, true, true, false),
            (5, false, true, true),
            (2, true, true, false),
            (4, true, true, false),
            (5, true, false, true),
        ]
    );
    println!(
        "KC_METRIC r15_awp_frames={frames} kills=7 victims=11 mirrored=true quiet_ms=46000 late_ms=22 doubles=4"
    );
}

async fn replay_kc4(
    rows: Vec<Value>,
    lines: &[String],
    first_increment: u64,
    objectives: &[String],
) -> (usize, Vec<KillEvent>) {
    let times: Vec<_> = rows
        .iter()
        .filter(|r| r["bridge"] == "hint")
        .map(|r| r["ms"].as_u64().unwrap())
        .collect();
    assert_eq!(times.len(), lines.len());
    let app = session();
    let start = Instant::now();
    let set_time = |ms| {
        crate::diagnostics::FRAME_TIME.with(|t| t.set(Some(start + Duration::from_millis(ms))))
    };
    let mut next = 0;
    let mut frames = 0;
    let mut prev = 0;
    for mut row in rows {
        let ms = row["ms"].as_u64().unwrap();
        if row["bridge"] == "bomb_plant" {
            assert_eq!(ms, 303_254);
            set_time(ms);
            inject(&app, &objectives[..1]).await;
        }
        if !row["gsi"].is_object() {
            continue;
        }
        let v = &mut row["gsi"];
        v["auth"] = json!({"token": crate::infrastructure::auth::GSI_AUTH_TOKEN});
        let n = v["player"]["state"]["round_kills"].as_u64().unwrap_or(0);
        set_time(ms);
        // A newly observed player may already be at one kill. Do not treat
        // their initial counter as a fresh victim.
        if ms >= first_increment && n > prev {
            let end = next + (n - prev) as usize;
            let batch = &lines[next..end];
            let at = times[next];
            assert!(times[next..end].iter().all(|t| *t == at));
            if ms == 98_492 {
                assert_eq!((ms, at - ms), (98_492, 22));
                assert_eq!(v["map"]["round"], 2);
                assert_eq!(v["player"]["state"]["round_killhs"], 2);
                // Last unrelated defuse at 11:10:52, not the earlier USP.
                activity(&app, 46_000);
            }
            if ms == 410_799 {
                assert_eq!(at - times[next - 1], 41_369);
                assert_eq!(ms - at, 22);
            }
            if at > ms || matches!(ms, 344_240 | 412_082) {
                let late = async {
                    tokio::time::sleep(Duration::from_millis(at - ms)).await;
                    set_time(at);
                    inject(&app, batch).await;
                };
                tokio::join!(send(&app, v), late);
            } else {
                set_time(at);
                inject(&app, batch).await;
                set_time(ms);
                send(&app, v).await;
            }
            next = end;
        } else {
            send(&app, v).await;
            if ms == 316_437 {
                // Unlike the plant, GSI confirmed the defuse before KC4.
                assert_eq!(v["round"]["bomb"], "defused");
                inject(&app, &objectives[1..]).await;
            }
        }
        prev = n;
        if ms == 39_645 {
            assert!(
                app.mutable.read().await.paired_log_scope.is_some(),
                "the first observed USP must establish a real pairing"
            );
        }
        frames += 1;
    }
    crate::diagnostics::FRAME_TIME.with(|t| t.set(None));
    assert_eq!(next, lines.len());
    (frames, events(&app).await)
}

#[tokio::test]
#[ignore = "requires 2026-12-30 Legacy GSI and dedicated server log"]
async fn r15_live_controlled_fifth() {
    let rows = capture(160_625..272_991);
    let raw = bridge();
    let mut actor = None;
    let lines: Vec<_> = raw
        .lines()
        .filter(|s| {
            s.starts_with("L 12/30/2026 - 11:")
                && s.get(15..23)
                    .is_some_and(|t| ("11:13:21"..="11:14:26").contains(&t))
                && s.contains(": DEATH|controlled=1|")
        })
        .map(|s| {
            let name = s
                .split_once("|attacker_name=")
                .unwrap()
                .1
                .split('|')
                .next()
                .unwrap();
            assert!(s.contains("|attacker_auth=unknown|") && *actor.get_or_insert(name) == name);
            s.split('|')
                .map(|field| match field.split_once('=') {
                    Some(("attacker_name", _)) => "attacker_name=POV",
                    Some(("controlled_bot_name", _)) => "controlled_bot_name=Bot",
                    Some(("controlled_bot_auth", _)) => "controlled_bot_auth=BOT",
                    Some(("victim_name", _)) => "victim_name=Target",
                    Some(("victim_auth", _)) => "victim_auth=BOT",
                    _ => field,
                })
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect();
    assert_eq!(lines.len(), 10);
    let plant = raw
        .lines()
        .find(|s| s.starts_with("L 12/30/2026 - 11:13:04: KC4|bomb_plant|"))
        .unwrap();
    let mut fields: Vec<_> = plant.split('|').collect();
    assert!(fields[2] == "unknown" && Some(fields[4]) == actor && fields[9] == "0");
    fields[4] = "POV";
    fields[8] = "none";
    let plant = fields.join("|");
    let app = session();
    let mut frames = 0;
    let mut next = 0;
    let mut over = None;
    for mut row in rows {
        let ms = row["ms"].as_u64().unwrap();
        if row["bridge"] == "bomb_plant" {
            assert_eq!(ms, 183_991);
            inject(&app, std::slice::from_ref(&plant)).await;
        } else if row["bridge"] == "controlled" {
            assert!(lines[next].contains(&format!("|weapon={}|", row["weapon"].as_str().unwrap())));
            if next == 4 {
                assert_eq!(ms - over.unwrap(), 5);
                tokio::time::sleep(Duration::from_millis(5)).await;
            } else if next == 9 {
                assert_eq!(ms, 265_885);
            }
            inject(&app, &lines[next..next + 1]).await;
            next += 1;
        } else if row["gsi"].is_object() {
            let v = &mut row["gsi"];
            v["auth"] = json!({"token": crate::infrastructure::auth::GSI_AUTH_TOKEN});
            assert_eq!(v["player"]["state"]["round_kills"], 0);
            if matches!(ms, 218_227 | 266_401) {
                // Run the 150ms settlement task before the next over frame.
                tokio::time::sleep(Duration::from_millis(220)).await;
            }
            if ms == 217_901 {
                assert_eq!(next, 4);
                assert_eq!(v["round"]["phase"], "over");
                over = Some(ms);
            } else if ms == 265_974 {
                assert_eq!(next, 10);
                assert_eq!(v["round"]["phase"], "over");
                tokio::time::sleep(Duration::from_millis(89)).await;
            }
            send(&app, v).await;
            frames += 1;
        }
    }
    assert_eq!((frames, next), (76, 10));
    let output = events(&app).await;
    assert_eq!(
        output
            .iter()
            .filter(|k| k.event_kind.as_deref() == Some("bomb_plant"))
            .count(),
        1
    );
    let played: Vec<_> = output
        .into_iter()
        .filter(|k| matches!(k.event_kind.as_deref(), Some("kill" | "round_win")))
        .collect();
    assert_eq!(played.len(), 12);
    for (round, group) in played.chunks_exact(6).enumerate() {
        for (i, hit) in group[..5].iter().enumerate() {
            assert_eq!(hit.event_kind.as_deref(), Some("kill"));
            assert_eq!(
                usize::from(hit.kill_count),
                i + 1,
                "round={round} index={i}"
            );
            assert_eq!(hit.is_last_kill, i == 4);
            assert_eq!(hit.is_grenade_kill, round == 1 && i == 0);
            assert_eq!(hit.is_wallshot, if round == 0 { i < 4 } else { i == 1 });
            assert_eq!(hit.is_headshot, if round == 0 { i < 2 } else { i > 0 });
            if i == 4 {
                assert!(!hit.is_first_kill);
            }
        }
        assert_eq!(group[5].event_kind.as_deref(), Some("round_win"));
    }
    println!(
        "KC_METRIC r15_control_frames={frames} kills=10 victories=2 plant=1 mirrored=true fifth_after_ms=5 fifth_before_ms=89"
    );
}

#[tokio::test]
#[ignore = "requires 2026-12-30 Legacy GSI and dedicated server log"]
async fn r15_live_side_switch_and_objectives() {
    let rows = capture(272_991..u64::MAX);
    let raw = bridge();
    let mut actor = None;
    let mut records = Vec::new();
    for line in raw.lines().filter(|s| {
        s.starts_with("L 12/30/2026 - 11:")
            && s.get(15..23)
                .is_some_and(|t| ("11:15:03"..="11:16:59").contains(&t))
            && s.contains(": KC4|")
    }) {
        let mut f: Vec<_> = line.split('|').collect();
        assert!(f[2] == "unknown" && actor.get_or_insert_with(|| f[4].to_owned()) == f[4]);
        if records.len() < 2 {
            assert!(f[9] == "1");
            assert_eq!(f[1], ["bomb_plant", "bomb_defuse"][records.len()]);
        } else {
            assert!(f[1] == "kill" && f[3] == "3" && f[9] == "0");
        }
        f[4] = "POV";
        let victim = format!("Target{}", records.len());
        f[8] = &victim;
        records.push(f.join("|"));
    }
    assert_eq!(records.len(), 12);
    let (objectives, lines) = records.split_at(2);
    let (frames, output) = replay_kc4(rows, lines, 344_240, objectives).await;
    assert_eq!(frames, 157);
    let sequence: Vec<_> = output
        .iter()
        .filter_map(|e| e.event_kind.as_deref())
        .filter(|k| matches!(*k, "bomb_plant" | "bomb_defuse" | "round_win" | "kill"))
        .collect();
    assert_eq!(
        sequence,
        [
            "bomb_plant",
            "bomb_defuse",
            "round_win",
            "kill",
            "kill",
            "kill",
            "kill",
            "round_win",
            "kill",
            "kill",
            "kill",
            "kill",
            "round_win",
        ]
    );
    let hits: Vec<_> = output
        .iter()
        .filter(|k| k.event_kind.as_deref() == Some("kill"))
        .map(|k| {
            (
                k.kill_count,
                k.is_wallshot,
                k.is_headshot,
                k.is_last_kill,
                k.is_knife_kill,
                k.is_grenade_kill,
            )
        })
        .collect();
    assert_eq!(
        hits,
        [
            (1, true, false, false, false, false),
            (2, true, true, false, false, false),
            (3, true, true, false, false, false),
            (5, true, true, true, false, false),
            (2, true, true, false, false, false),
            (3, false, false, false, true, false),
            (4, false, false, false, true, false),
            (5, false, false, true, false, true),
        ]
    );
    println!(
        "KC_METRIC r15_switch_frames={frames} kills=8 victims=10 doubles=2 plant=1 defuse=1 knives=2 final_grenade=1"
    );
}
