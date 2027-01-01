use super::*;

async fn sync(app: &Arc<AppState>, options: Value) {
    let request = serde_json::from_value(options).unwrap();
    let _ = set_spectator_settings(State(app.clone()), axum::Json(request)).await;
}

#[tokio::test]
async fn only_the_toggled_remote_feed_rebases() {
    for legacy in [false, true] {
        for replay in [false, true] {
            let app = isolated();
            let mut v = frame(legacy);
            let remote = "76561197960265852";
            v["player"]["steamid"] = json!(remote);
            if replay {
                v["player"]["spectarget"] = json!(remote);
            }
            sync(&app, json!({"enabled":true})).await;
            v["player"]["state"]["round_kills"] = json!(3);
            send(&app, &v).await;
            // Only toggle the other feed and the bot switch. Keep our baseline.
            sync(
                &app,
                json!({"spectated_player_enabled":!replay, "replay_enabled":replay,
                "controlled_bot_enabled":false}),
            )
            .await;
            v["player"]["state"]["round_kills"] = json!(4);
            send(&app, &v).await;
            assert_eq!(events(&app).await.len(), 1);

            let option = if replay {
                "replay_enabled"
            } else {
                "spectated_player_enabled"
            };
            sync(&app, json!({(option):false})).await;
            v["player"]["state"]["round_kills"] = json!(5);
            send(&app, &v).await;
            sync(&app, json!({(option):true})).await;
            v["player"]["state"]["round_kills"] = json!(6);
            v["player"]["match_stats"]["assists"] = json!(5);
            send(&app, &v).await;
            assert_eq!(events(&app).await.len(), 1, "no catch-up on re-enable");
            sync(&app, json!({(option):true})).await;
            v["player"]["state"]["round_kills"] = json!(7);
            send(&app, &v).await;
            assert_eq!(events(&app).await.len(), 2);

            // Switching to a different player with higher totals is not a kill.
            v["player"]["steamid"] = json!("76561197960265853");
            if replay {
                v["player"]["spectarget"] = v["player"]["steamid"].clone();
            }
            v["player"]["state"]["round_kills"] = json!(9);
            v["player"]["match_stats"]["assists"] = json!(8);
            send(&app, &v).await;
            assert_eq!(events(&app).await.len(), 2);
            v["player"]["match_stats"]["assists"] = json!(9);
            send(&app, &v).await;
            let hits = events(&app).await;
            assert_eq!(hits.len(), 3);
            assert!(hits[2].is_assist);
        }
    }
}

#[tokio::test]
async fn legacy_bridge_sync_between_log_and_gsi_preserves_deduplication() {
    let app = isolated();
    let mut v = frame(true);
    send(&app, &v).await;
    legacy::simulate_log(app.clone(), &[BRIDGE, BRIDGE]).await;
    sync(
        &app,
        json!({"spectated_player_enabled":true, "replay_enabled":true}),
    )
    .await;
    v["player"]["state"]["round_kills"] = json!(1);
    send(&app, &v).await;
    assert!(app.mutable.read().await.legacy_pending_kills.is_empty());
    v["player"]["state"]["round_kills"] = json!(2);
    send(&app, &v).await;
    let hits = events(&app).await;
    assert_eq!(hits.len(), 2);
    assert!(hits[0].is_grenade_kill && hits[1].is_knife_kill);
    assert_eq!(hits[1].kill_count, 2);
}

#[tokio::test]
async fn local_kills_survive_settings_sync() {
    for legacy in [false, true] {
        for case in [
            "unchanged",
            "same",
            "before",
            "enable",
            "disable",
            "repeat",
            "replay_only",
            "bot_only",
            "intervening_frame",
            "after_first",
        ] {
            let app = isolated();
            let mut v = frame(legacy);
            v["player"]["state"]["round_kills"] = json!(1);
            v["player"]["match_stats"]["kills"] = json!(1);
            if matches!(case, "before" | "repeat" | "disable") {
                sync(&app, json!({"spectated_player_enabled":true})).await;
            }
            send(&app, &v).await;
            assert!(events(&app).await.is_empty());
            let changes = match case {
                "enable" | "repeat" | "intervening_frame" => {
                    json!({"spectated_player_enabled":true})
                }
                "same" | "disable" => json!({"spectated_player_enabled":false}),
                "replay_only" => json!({"replay_enabled":true}),
                "bot_only" => json!({"controlled_bot_enabled":false}),
                _ => Value::Null,
            };
            if !changes.is_null() {
                sync(&app, changes).await;
            }
            if case == "intervening_frame" {
                send(&app, &v).await;
            }
            for n in 2..=3 {
                v["player"]["state"]["round_kills"] = json!(n);
                v["player"]["match_stats"]["kills"] = json!(n);
                send(&app, &v).await;
                if n == 2 && case == "after_first" {
                    sync(&app, json!({"enabled":true})).await;
                    assert!(
                        app.mutable
                            .read()
                            .await
                            .active_player
                            .pending_last_kill
                            .is_some()
                    );
                }
                send(&app, &v).await;
                let hits = events(&app).await;
                assert_eq!(hits.len(), n - 1, "legacy={legacy} {case}");
                assert_eq!(hits.last().unwrap().event_kind.as_deref(), Some("kill"));
            }
        }
    }
}

#[tokio::test]
async fn personal_objectives_assist_and_streak_survive_settings_sync() {
    for legacy in [false, true] {
        for (action, team) in [
            ("assist", "T"),
            ("bomb_plant", "T"),
            ("bomb_defuse", "CT"),
            ("streak", "T"),
        ] {
            for change in [false, true] {
                let app = isolated();
                let mut v = frame(legacy);
                v["player"]["team"] = json!(team);
                v["player"]["match_stats"]["assists"] = json!(1);
                send(&app, &v).await;
                if action == "streak" {
                    v["player"]["state"]["round_kills"] = json!(1);
                    send(&app, &v).await;
                } else if action.starts_with("bomb_") {
                    let begin = if team == "T" { "planting" } else { "defusing" };
                    v["bomb"] = json!({"state":begin, "player":ID, "position":"0 0 0"});
                    send(&app, &v).await;
                }
                if change {
                    sync(&app, json!({"enabled":true})).await;
                }
                match action {
                    "assist" => v["player"]["match_stats"]["assists"] = json!(2),
                    "streak" => {
                        send(&app, &v).await;
                        v["player"]["state"]["round_kills"] = json!(2);
                    }
                    _ => {
                        v["bomb"]["state"] = json!(if team == "T" { "planted" } else { "defused" })
                    }
                }
                send(&app, &v).await;
                send(&app, &v).await;
                let hits = events(&app).await;
                if action == "streak" {
                    assert_eq!(
                        hits.iter().map(|e| e.kill_count).collect::<Vec<_>>(),
                        [1, 2]
                    );
                } else {
                    assert_eq!(hits.len(), 1, "legacy={legacy} {action} change={change}");
                    assert_eq!(hits[0].event_kind.as_deref(), Some(action));
                }
            }
        }
    }
}
