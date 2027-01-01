//! Replay only the observed R14 intervals. SourceMod supplies the authoritative
//! kill fields; the anonymized JSONL supplies GSI frames and bridge arrival times.
use super::*;
use std::{fs, path::PathBuf};

fn recording(name: &str, range: std::ops::RangeInclusive<u64>) -> Vec<Value> {
    let dir = PathBuf::from(std::env::var_os("KC_FIELD_DIR").unwrap());
    fs::read_to_string(dir.join(name))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|r| range.contains(&r["ms"].as_u64().unwrap()))
        .collect()
}

fn bridge() -> String {
    fs::read_to_string(std::env::var_os("KC_BRIDGE_FILE").unwrap()).unwrap()
}

fn legacy_session() -> Arc<AppState> {
    // On this LAN server the recorded player and provider IDs differ.
    let app = isolated();
    app.spectated_kill_effects_enabled
        .store(true, Ordering::Relaxed);
    app.controlled_bot_effects_enabled
        .store(true, Ordering::Relaxed);
    app.gsi_game_version
        .store(GsiGameVersion::CsgoLegacy.as_u8(), Ordering::Relaxed);
    app
}

async fn kills(app: &AppState) -> Vec<KillEvent> {
    events(app)
        .await
        .into_iter()
        .filter(|k| k.event_kind.as_deref() == Some("kill"))
        .collect()
}

async fn inject(app: &Arc<AppState>, lines: &[&str]) {
    app.last_legacy_bridge_activity_unix_ms.store(
        app.last_gsi_post_unix_ms.load(Ordering::Relaxed),
        Ordering::Relaxed,
    );
    legacy::simulate_log(app.clone(), lines).await;
}

#[tokio::test]
#[ignore = "requires 2026-12-29 Legacy GSI and SourceMod KC4 log"]
async fn r14_field_legacy_wallshots() {
    let rows = recording("replay-56188-1798549229752.jsonl", 888_596..=1_112_187);
    let raw = bridge();
    let mut actor = None;
    let mut ticks = Vec::new();
    let mut lines = Vec::new();
    // Bind the one unknown-auth actor to the capture's POV. Never print
    // player names from the real log; keep same-tick victims distinct.
    for line in raw.lines().filter(|l| {
        l.starts_with("L 12/29/2026 - 21:")
            && l.get(15..23)
                .is_some_and(|t| ("21:15:51"..="21:18:54").contains(&t))
            && l.contains(": KC4|kill|")
    }) {
        let mut fields: Vec<_> = line.split('|').collect();
        assert!(
            fields[2] == "unknown"
                && actor.get_or_insert_with(|| fields[4].to_owned()) == fields[4]
        );
        ticks.push(fields[10].parse::<u32>().unwrap());
        fields[4] = "POV";
        let victim = format!("Victim{}", lines.len());
        fields[8] = &victim;
        lines.push(fields.join("|"));
    }
    assert_eq!(lines.len(), 15);
    assert!(ticks[0] == ticks[1] && ticks[2] == ticks[3] && ticks[1] != ticks[2]);
    let hints: Vec<_> = rows
        .iter()
        .filter(|r| r["bridge"] == "hint")
        .map(|r| r["ms"].as_u64().unwrap())
        .collect();
    assert_eq!(hints.len(), lines.len());
    assert_eq!(hints[5] - hints[4], 82_268);
    let app = legacy_session();
    let start = Instant::now();
    let set_time = |ms| {
        crate::diagnostics::FRAME_TIME.with(|c| c.set(Some(start + Duration::from_millis(ms))))
    };
    let mut next = 0;
    let mut frames = 0;
    let mut prev = 0;
    for mut row in rows.into_iter().filter(|r| r["gsi"].is_object()) {
        let ms = row["ms"].as_u64().unwrap();
        let v = &mut row["gsi"];
        assert_eq!(v["player"]["name"], "POV");
        v["auth"] = json!({"token":crate::infrastructure::auth::GSI_AUTH_TOKEN});
        set_time(ms);
        let count = v["player"]["state"]["round_kills"].as_u64().unwrap();
        if count > prev {
            let end = next + (count - prev) as usize;
            let batch: Vec<_> = lines[next..end].iter().map(String::as_str).collect();
            let delay = hints[next].saturating_sub(ms);
            if next == 5 {
                // Don't seed a paired session manually. Replay the previous
                // round, the halftime side switch, then GSI before the USP log.
                assert_eq!(delay, 25);
                assert_eq!(v["player"]["team"], "CT");
            }
            if delay > 0 {
                // Log activity uses the wall clock rather than FRAME_TIME.
                let gap = ms - hints[next - 1];
                app.last_legacy_bridge_activity_unix_ms.store(
                    app.last_gsi_post_unix_ms.load(Ordering::Relaxed) - gap,
                    Ordering::Relaxed,
                );
                let later = async {
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                    set_time(hints[next]);
                    inject(&app, &batch).await;
                };
                tokio::join!(send(&app, v), later);
            } else {
                set_time(hints[next]);
                inject(&app, &batch).await;
                set_time(ms);
                send(&app, v).await;
            }
            next = end;
        } else {
            send(&app, v).await;
        }
        prev = count;
        frames += 1;
    }
    crate::diagnostics::FRAME_TIME.with(|c| c.set(None));
    assert_eq!((frames, next), (125, 15));
    let kills = kills(&app).await;
    let actual: Vec<_> = kills
        .iter()
        .map(|k| (k.kill_count, k.is_wallshot, k.is_headshot))
        .collect();
    assert_eq!(
        actual,
        [
            (2, true, false),
            (4, true, true),
            (5, false, false),
            (1, true, true),
            (2, false, false),
            (3, false, true),
            (4, false, true),
            (5, false, true),
            (1, true, true),
            (2, true, false),
            (3, true, false),
            (4, false, true),
            (5, false, true)
        ]
    );
    assert!(kills[2].is_knife_kill && kills[2].is_last_kill);
    // Two victims share each event, so retain the enemy team label rather
    // than displaying the second victim's name as if it were a single kill.
    for kill in &kills[..2] {
        assert_eq!(kill.money_reward, 200);
        assert_eq!(kill.target_name.as_deref(), Some("反恐精英"));
    }
    println!(
        "KC_METRIC r14_legacy_frames={frames} victims={next} kills={} doubles=2 quiet_ms=82268 late_ms=25 wallshots=6",
        kills.len()
    );
}

#[tokio::test]
#[ignore = "requires the 2026-12-29 FAMAS takeover and SourceMod DEATH log"]
async fn r14_field_controlled_famas() {
    let rows = recording("replay-55736-1798550498151.jsonl", 0..=73_495);
    let raw = bridge();
    let mut lines = raw.lines().filter(|l| {
        l.starts_with("L 12/29/2026 - 21:")
            && l.get(15..23)
                .is_some_and(|t| ("21:21:57"..="21:22:51").contains(&t))
            && l.contains(": DEATH|controlled=1|")
            && l.contains("|weapon=famas|")
    });
    let app = legacy_session();
    let mut frames = 0;
    let mut actor = None;
    for mut row in rows {
        if row["gsi"].is_object() {
            let v = &mut row["gsi"];
            assert_eq!(v["player"]["state"]["round_kills"], 0);
            v["auth"] = json!({"token":crate::infrastructure::auth::GSI_AUTH_TOKEN});
            send(&app, v).await;
            frames += 1;
        } else if row["bridge"] == "controlled" {
            assert_eq!(row["weapon"], "famas");
            let line = lines.next().unwrap();
            let name = line
                .split_once("|attacker_name=")
                .unwrap()
                .1
                .split('|')
                .next()
                .unwrap();
            assert!(line.contains("|attacker_auth=unknown|") && *actor.get_or_insert(name) == name);
            let anonymous = line
                .split('|')
                .map(|field| match field.split_once('=') {
                    Some(("attacker_name", _)) => "attacker_name=POV",
                    Some(("controlled_bot_name", _)) => "controlled_bot_name=Bot",
                    Some(("victim_name", _)) => "victim_name=Target",
                    _ => field,
                })
                .collect::<Vec<_>>()
                .join("|");
            inject(&app, &[&anonymous, &anonymous]).await;
        }
    }
    assert!(lines.next().is_none());
    assert_eq!(frames, 25);
    let kills = kills(&app).await;
    let actual: Vec<_> = kills
        .iter()
        .map(|k| (k.kill_count, k.is_wallshot, k.is_headshot))
        .collect();
    assert_eq!(
        actual,
        [
            (1, true, false),
            (2, true, true),
            (3, true, false),
            (4, true, true),
            (5, false, true)
        ]
    );
    assert!(kills[4].is_last_kill);
    println!("KC_METRIC r14_famas_frames={frames} mirrored=true kills=5 wallshots=4");
}
