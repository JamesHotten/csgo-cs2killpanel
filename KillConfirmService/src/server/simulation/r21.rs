use super::*;

#[tokio::test]
async fn capped_plant_follows_only_the_original_carrier_after_a_short_team_change() {
    const OTHER: &str = "76561197960265852";
    for case in [
        "owner",
        "other",
        "same_frame",
        "expired",
        "wrong_actor",
        "identified_spectated_actor",
        "round",
        "not_held",
        "cs2",
    ] {
        let app = session();
        let mut v = frame(case != "cs2");
        let start = Instant::now();
        v["player"]["state"]["money"] = json!(16000);
        v["player"]["weapons"]["weapon_0"]["state"] = json!("holstered");
        v["player"]["weapons"]["weapon_1"] = json!({"name":"weapon_c4","type":"C4","state":if case=="not_held" {"holstered"}else{"active"}});
        r16_edges::at(&app, &v, start, 0).await;
        v["player"]["weapons"] = frame(true)["player"]["weapons"].clone();
        r16_edges::at(&app, &v, start, 4200).await;
        v["player"]["steamid"] = json!(OTHER);
        v["player"]["team"] = json!("CT");
        r16_edges::at(&app, &v, start, 6000).await;
        if case == "round" {
            v["map"]["round"] = json!(3);
        }
        if matches!(case, "wrong_actor" | "identified_spectated_actor") {
            // Distinguish a third person from an explicit match to the
            // watched planter. Neither may credit the local returning CT.
            let actor = if case == "wrong_actor" {
                "76561197960265853"
            } else {
                OTHER
            };
            if case == "identified_spectated_actor" {
                v["player"]["team"] = json!("T");
            }
            v["bomb"] = json!({"state":"planted","position":"0 0 0","player":actor});
        }
        if case == "same_frame" {
            v["player"]["steamid"] = json!(ID);
        }
        v["round"]["bomb"] = json!("planted");
        r16_edges::at(&app, &v, start, 6500).await;
        let observed = case == "identified_spectated_actor";
        assert_eq!(
            events(&app).await.len(),
            usize::from(observed || case == "same_frame"),
            "{case} interim"
        );
        if case != "other" {
            v["player"]["team"] = json!("CT");
            v["player"]["steamid"] = json!(ID);
        }
        let end = if case == "expired" { 7800 } else { 7000 };
        for t in [end, end + 1] {
            r16_edges::at(&app, &v, start, t).await;
        }
        let out = events(&app).await;
        assert_eq!(
            out.len(),
            usize::from(matches!(case, "owner" | "same_frame") || observed),
            "{case}"
        );
        if let Some(e) = out.first() {
            assert_eq!(e.event_kind.as_deref(), Some("bomb_plant"));
            assert_eq!(e.steamid, if observed { OTHER } else { ID });
        }
    }
}

#[tokio::test]
async fn r21_same_tick_only_combines_proven_cf_bursts() {
    for (gun, second, cf, tick, wanted) in [
        ("awp", "|penetrated=1", true, 100, 1),
        ("awp", "", true, 100, 2),
        ("awp", "|penetrated=1", true, 101, 2),
        ("inferno", "", true, 100, 1),
        ("inferno", "", false, 100, 2),
        ("inferno", "", true, 101, 2),
    ] {
        let app = session();
        app.crossfire_mode_active.store(cf, Ordering::Relaxed);
        send(&app, &frame(true)).await;
        let row = |n: u32, t: u32, flag: &str| {
            format!(
                "L test: DEATH|controlled=1|controlled_bot_uid=8|controlled_count={n}|enemies_alive_after={}|attacker_uid=22|attacker_auth={ID}|attacker_name=A|attacker_team=2|attacker_unique=1|bot_unique=1|victim_uid={n}|victim_name=B|weapon={gun}|headshot=0|tick={t}|round_ordinal={n}{flag}",
                2 - n
            )
        };
        let a = row(1, 100, "");
        let b = row(2, tick, second);
        legacy::simulate_log(app.clone(), &[&a, &a, &b, &b]).await;
        let hits = r16_edges::kills(&app).await;
        assert_eq!(hits.len(), wanted);
        let last = hits.last().unwrap();
        assert!(last.is_last_kill && last.kill_count == 2);
        assert_eq!(last.is_wallshot, !second.is_empty());
        assert_eq!(
            hits.iter().map(|e| e.money_reward).sum::<u16>(),
            if gun == "awp" { 200 } else { 600 }
        );
    }
}

#[tokio::test]
#[ignore = "R20 same-tick raw Bridge batches"]
async fn r21_field_batches() {
    let raw = std::fs::read_to_string(std::env::var_os("KC_BRIDGE_FILE").unwrap()).unwrap();
    for (time, weapon, n, reward) in [
        ("02:04:31", "awp", 2, 200),
        ("02:05:28", "inferno", 4, 1200),
    ] {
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
        v["player"]["team"] = json!("CT");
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
        assert_eq!(
            (hits[0].kill_count, hits[0].money_reward),
            (n as u16, reward)
        );
        assert_eq!(hits[0].is_grenade_kill, weapon == "inferno");
        assert_eq!(hits[0].is_wallshot && hits[0].is_headshot, weapon == "awp");
    }
}

#[tokio::test]
#[ignore = "R20 CS2 ServerLog"]
async fn r21_field_serverlog() {
    let log = std::fs::read_to_string(
        std::path::PathBuf::from(std::env::var_os("KC_REPLAY_DIR").unwrap())
            .join("2027_01_01_005344.log"),
    )
    .unwrap();
    for (times, expected) in [
        (vec!["00:57:41", "00:57:43", "00:57:49"], vec![2, 4, 5]),
        (vec!["00:58:48"], vec![1]),
        (vec!["01:13:59"], vec![4]),
        (vec!["01:17:32"], vec![3]),
    ] {
        let app = session();
        let mut v = frame(false);
        let team = if times[0] == "01:17:32" {
            "TERRORIST"
        } else {
            "CT"
        };
        v["player"]["team"] = json!(if team == "CT" { "CT" } else { "T" });
        send(&app, &v).await;
        let mut tail = cs2::TailState::default();
        let death = format!(
            r#"L 00:00:00: "A<0><[U:1:123]><{team}>" [1 2 3] committed suicide with "world""#
        );
        tail.process_batch(&app, &[death]).await;
        for time in &times {
            let rows: Vec<_> = log
                .lines()
                .filter(|s| {
                    s.get(15..23) == Some(time)
                        && (s.contains(" killed ") || s.contains(" assisted killing "))
                })
                .filter_map(|line| {
                    let (prefix, rest) = line.split_once("<[U:1:")?;
                    let (_, suffix) = rest.split_once("]>")?;
                    Some(format!("{prefix}<[U:1:123]>{suffix}"))
                })
                .collect();
            tail.process_batch(&app, &rows).await;
        }
        let hits = r16_edges::kills(&app).await;
        assert_eq!(
            hits.iter().map(|e| e.kill_count).collect::<Vec<_>>(),
            expected,
            "{times:?}"
        );
        assert!(!events(&app).await.iter().any(|e| e.is_assist));
        if hits.len() == 3 {
            assert!(hits.iter().all(|k| k.is_wallshot));
            assert!(hits[0].is_headshot && hits[1].is_headshot && !hits[2].is_headshot);
        } else if times[0].starts_with("01:") {
            assert!(hits[0].is_grenade_kill && !hits[0].is_knife_kill);
        }
    }
}

// Recreate delivery order with the server's real ticks, not GSI ordinals.
// Replay both copies; identical mirrors must never add an extra victim.
#[tokio::test]
#[ignore = "R20 independent server Bridge and captures"]
async fn r21_field_bridge() {
    let log = std::fs::read_to_string(std::env::var_os("KC_BRIDGE_FILE").unwrap()).unwrap();
    for (i, id) in ["61224-1798739485114", "61224-1798740994517"]
        .iter()
        .enumerate()
    {
        let app = session();
        app.legacy_bridge_connected.store(true, Ordering::Relaxed);
        app.controlled_bot_effects_enabled
            .store(true, Ordering::Relaxed);
        let mut records = log
            .lines()
            .filter(|l| {
                l.starts_with("L 01/01/2027 - ")
                    && l.get(15..23).is_some_and(|t| {
                        if i == 0 {
                            ("01:51:53"..="01:55:40").contains(&t) && l.contains(": KC4|kill|")
                        } else {
                            (("02:20:54"..="02:21:04").contains(&t)
                                || ("02:26:20"..="02:26:24").contains(&t))
                                && (l.contains(": DEATH|controlled=1|")
                                    || l.contains(": KC4|bomb_defuse|"))
                        }
                    })
            })
            .enumerate()
            .map(|(n, s)| {
                if s.contains(": KC4|") {
                    let mut f: Vec<_> = s.split('|').collect();
                    f[4] = "POV";
                    let victim = format!("V{n}");
                    f[8] = &victim;
                    f.join("|")
                } else {
                    s.split('|')
                        .map(|f| match f.split_once('=') {
                            Some(("attacker_name", _)) => "attacker_name=POV",
                            Some(("controlled_bot_name", _)) => "controlled_bot_name=Bot",
                            Some(("victim_name", _)) => "victim_name=Target",
                            _ => f,
                        })
                        .collect::<Vec<_>>()
                        .join("|")
                }
            });
        let start = Instant::now();
        let mut pending = None;
        let mut burst = Vec::new();
        for row in recording(id) {
            let ms = row["ms"].as_u64().unwrap();
            if !(i == 0 && ms <= 255640
                || i == 1 && ((200000..271000).contains(&ms) || (570000..591000).contains(&ms)))
            {
                continue;
            }
            if row["gsi"].is_object() {
                if i == 0 && ms == 251895 {
                    let last = app.last_gsi_post_unix_ms.load(Ordering::Relaxed);
                    app.last_legacy_bridge_activity_unix_ms
                        .store(last - 215646, Ordering::Relaxed);
                    pending = Some(row);
                } else {
                    feed(&app, row, start).await;
                }
            } else if row["bridge"].is_string() {
                let line = records.next().unwrap();
                burst.push(line);
                if i == 0 && ms == 251919 && burst.len() == 1 {
                    continue;
                }
                let mirrors: Vec<_> = burst.iter().flat_map(|s| [s.as_str(); 2]).collect();
                let inject = async {
                    crate::diagnostics::FRAME_TIME
                        .with(|c| c.set(Some(start + Duration::from_millis(ms))));
                    app.last_legacy_bridge_activity_unix_ms.store(
                        app.last_gsi_post_unix_ms.load(Ordering::Relaxed),
                        Ordering::Relaxed,
                    );
                    legacy::simulate_log(app.clone(), &mirrors).await;
                };
                if let Some(gsi) = pending.take() {
                    assert_eq!(ms, 251919);
                    tokio::join!(feed(&app, gsi, start), async {
                        sleep(Duration::from_millis(24)).await;
                        inject.await
                    });
                } else {
                    inject.await;
                }
                burst.clear();
            }
        }
        crate::diagnostics::FRAME_TIME.with(|c| c.set(None));
        assert!(records.next().is_none() && pending.is_none());
        let kills = r16_edges::kills(&app).await;
        let seq = kills.iter().map(|e| e.kill_count).collect::<Vec<_>>();
        if i == 0 {
            assert_eq!(seq, [4, 5, 2, 4]);
            assert!(kills.iter().all(|e| e.is_wallshot));
            assert!(kills[2].is_headshot && kills[3].is_headshot);
        } else {
            assert_eq!(seq, [1, 2, 3, 4, 1, 2, 3, 4, 5]);
            assert!(kills[5].is_wallshot && kills[5].is_headshot && kills[8].is_last_kill);
            assert_eq!(
                events(&app)
                    .await
                    .iter()
                    .filter(|e| e.event_kind.as_deref() == Some("bomb_defuse"))
                    .count(),
                1
            );
        }
    }
}

fn dir() -> std::path::PathBuf {
    std::env::var_os("KC_FIELD_DIR").unwrap().into()
}

pub(super) fn recording(id: &str) -> Vec<Value> {
    std::fs::read_to_string(dir().join(format!("replay-{id}.jsonl")))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

pub(super) fn session() -> Arc<AppState> {
    let app = isolated();
    app.spectated_kill_effects_enabled
        .store(true, Ordering::Relaxed);
    app.replay_effects_enabled.store(true, Ordering::Relaxed);
    app.crossfire_mode_active.store(true, Ordering::Relaxed);
    app.crossfire_streak_mode
        .store(CrossfireStreakMode::Life.as_u8(), Ordering::Relaxed);
    app
}

pub(super) async fn feed(app: &Arc<AppState>, mut r: Value, start: Instant) {
    let ms = r["ms"].as_u64().unwrap();
    app.gsi_game_version.store(
        serde_json::from_value::<GsiGameVersion>(r["game"].take())
            .unwrap()
            .as_u8(),
        Ordering::Relaxed,
    );
    r["gsi"]["auth"] = json!({"token":crate::infrastructure::auth::GSI_AUTH_TOKEN});
    r16_edges::at(app, &r["gsi"], start, ms).await;
}

#[tokio::test]
#[ignore = "R20 six groups (pure GSI segments)"]
async fn r21_field_gsi() {
    for (i, id) in [
        "43880-1798734046420",
        "54928-1798734509698",
        "54928-1798734668399",
        "54928-1798735506433",
        "54928-1798735729166",
        "54928-1798737620286",
    ]
    .iter()
    .enumerate()
    {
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
                sleep(Duration::from_millis(190)).await;
            }
            over = next;
        }
        let out = events(&app).await;
        let filter = |kind: &str| {
            out.iter()
                .filter(|e| e.event_kind.as_deref() == Some(kind))
                .collect::<Vec<_>>()
        };
        let kills = filter("kill");
        let counts = kills.iter().map(|k| k.kill_count).collect::<Vec<_>>();
        let loss = filter("round_loss")
            .iter()
            .map(|e| e.money_reward)
            .collect::<Vec<_>>();
        let plants = filter("bomb_plant").len();
        let defuses = filter("bomb_defuse").len();
        println!(
            "KC_METRIC gsi21={i} frames={n} counts={counts:?} losses={loss:?} plants={plants} defuses={defuses}"
        );
        match i {
            0 => assert_eq!(counts, [1, 2, 3, 4, 5, 1, 2, 3]),
            1 => assert_eq!(counts, [4, 5, 1, 2, 3, 4, 5]),
            2 => {
                assert_eq!(counts, [1, 2, 3, 4, 5, 1, 1, 2, 3, 4, 5]);
                assert_eq!(loss, [0, 0, 0, 0, 1400]);
            }
            3 => {
                assert_eq!(counts, [1, 2, 1, 2]);
                assert_eq!(filter("assist").len(), 4);
                assert_eq!(plants, 1);
            }
            4 => {
                assert_eq!(counts, [1, 1, 1, 1, 1]);
                assert_eq!(defuses, 2);
            }
            _ => {
                assert_eq!(&counts[..3], [1, 2, 3]);
                assert_eq!(loss, [0, 0, 1900, 0, 1400, 1400]);
                assert_eq!((plants, defuses), (3, 4));
                assert_eq!(
                    kills
                        .iter()
                        .filter(|e| e.kill_count == 5)
                        .map(|e| (e.is_knife_kill, e.is_grenade_kill, e.money_reward))
                        .collect::<Vec<_>>(),
                    [
                        (true, false, 1500),
                        (false, true, 600),
                        (true, false, 1500),
                        (true, false, 1500),
                        (true, false, 1500),
                        (true, false, 1500)
                    ]
                );
            }
        }
    }
}

#[tokio::test]
#[ignore = "explicit opt-in to local capture archive"]
async fn r21_archive() {
    let mut ids = Vec::new();
    let mut frames = 0;
    for f in std::fs::read_dir(dir()).unwrap() {
        let f = f.unwrap();
        let name = f.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|s| s.strip_prefix("replay-"))
            .and_then(|s| s.strip_suffix(".jsonl"))
        else {
            continue;
        };
        let Some((pid, epoch)) = id.split_once('-') else {
            continue;
        };
        if pid.parse::<u32>().is_err() || epoch.parse::<u64>().is_err() {
            continue;
        }
        let text = std::fs::read_to_string(f.path()).unwrap();
        let count = text
            .lines()
            .filter(|l| serde_json::from_str::<Value>(l).unwrap()["gsi"].is_object())
            .count();
        frames += count;
        ids.push(id.to_owned());
    }
    ids.sort();
    assert!(!ids.is_empty());
    println!(
        "KC_METRIC archive_files={} archive_frames={frames}",
        ids.len()
    );
    r13::capture_differential(ids.iter().map(String::as_str), frames).await;
}
