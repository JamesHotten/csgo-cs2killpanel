use super::*;

const BOT: &str = "76561197960265852";

pub(super) async fn at(app: &Arc<AppState>, v: &Value, start: Instant, ms: u64) {
    crate::diagnostics::FRAME_TIME.with(|c| c.set(Some(start + Duration::from_millis(ms))));
    send(app, v).await;
    crate::diagnostics::FRAME_TIME.with(|c| c.set(None));
}

pub(super) async fn takeover(app: &Arc<AppState>, start: Instant, case: &str) -> Value {
    let mut v = frame(case != "cs2");
    if case == "wingman" {
        v["map"]["mode"] = json!("scrimcomp2v2");
    }
    if case == "ct" {
        v["player"]["team"] = json!("CT");
    }
    v["round"]["phase"] = json!(if case == "live" { "live" } else { "freezetime" });
    at(app, &v, start, 0).await;
    if case != "no_death" {
        v["player"]["state"]["health"] = json!(0);
        at(app, &v, start, 100).await;
    }
    v["player"]["state"]["health"] = json!(100);
    v["player"]["weapons"] = json!({"weapon_1":{
        "name":"weapon_glock","type":"Pistol","state":"active","ammo_clip":20}});
    v["player"]["steamid"] = json!(BOT);
    v["player"]["state"]["money"] = json!(if case == "mismatch" { 4000 } else { 2000 });
    if case == "replay" {
        v["player"]["spectarget"] = json!(BOT);
    }
    if case == "opponent" {
        v["player"]["team"] = json!("CT");
    }
    at(app, &v, start, 200).await;
    v["round"]["phase"] = json!("live");
    if case != "direct_live" {
        at(app, &v, start, 1800).await;
    }
    if case != "observer" {
        v["player"]["steamid"] = json!(ID);
        v["player"]["team"] = json!(if case == "ct" { "CT" } else { "T" });
        v["player"]["state"]["money"] = json!(2000);
        v["player"].as_object_mut().unwrap().remove("spectarget");
    }
    at(app, &v, start, 2000).await;
    v
}

pub(super) async fn kills(app: &AppState) -> Vec<KillEvent> {
    events(app)
        .await
        .into_iter()
        .filter(|e| e.event_kind.as_deref() == Some("kill"))
        .collect()
}

#[tokio::test]
async fn firearm_requires_verified_local_transfer_and_individual_credit() {
    for case in [
        "freeze",
        "direct_live",
        "live",
        "shot",
        "cs2",
        "observer",
        "opponent",
        "mismatch",
        "no_death",
        "replay",
        "bridge",
        "disabled",
        "assist",
        "new_round",
        "side",
        "map",
        "hostage",
        "wrong_reward",
        "team",
        "plant",
        "switch",
        "other_mode",
        "no_provider",
    ] {
        let app = isolated();
        let start = Instant::now();
        let mut v = takeover(&app, start, case).await;
        match case {
            "bridge" => app
                .last_legacy_bridge_activity_unix_ms
                .store(u64::MAX, Ordering::Relaxed),
            "disabled" => app
                .controlled_bot_effects_enabled
                .store(false, Ordering::Relaxed),
            "new_round" => v["map"]["round"] = json!(3),
            "other_mode" => v["map"]["mode"] = json!("deathmatch"),
            "side" => v["player"]["team"] = json!("CT"),
            "map" => v["map"]["name"] = json!("de_inferno"),
            "hostage" => v["map"]["name"] = json!("cs_office"),
            "no_provider" => v["provider"]["steamid"] = json!(""),
            _ => {}
        }
        at(&app, &v, start, 2200).await;
        v["player"]["state"]["money"] = json!(2300);
        match case {
            "shot" => v["player"]["weapons"]["weapon_1"]["ammo_clip"] = json!(19),
            "switch" => v["player"]["weapons"]["weapon_1"]["name"] = json!("weapon_deagle"),
            "assist" => v["player"]["match_stats"]["assists"] = json!(2),
            "wrong_reward" => v["player"]["state"]["money"] = json!(2350),
            "plant" => v["round"]["bomb"] = json!("planted"),
            "team" => {
                v["round"] = json!({"phase":"over", "win_team":"T"});
                v["player"]["state"]["money"] = json!(5250);
            }
            _ => {}
        }
        at(&app, &v, start, 4000).await;
        at(&app, &v, start, 4001).await;
        let hits = kills(&app).await;
        assert_eq!(
            hits.len(),
            usize::from(matches!(case, "live" | "freeze" | "direct_live" | "shot")),
            "{case}"
        );
        if let Some(hit) = hits.first() {
            assert_eq!(hit.weapon_name.as_deref(), Some("Glock-18"));
            assert_eq!(hit.kill_count, 1);
            assert!(!hit.is_grenade_kill && !hit.is_knife_kill && !hit.is_wallshot);
        }
    }
}

#[tokio::test]
async fn late_counter_or_ammo_does_not_duplicate_a_paid_gun_kill() {
    for case in [
        "normal",
        "headshot",
        "shot",
        "counter_first",
        "late_headshot_after_switch",
        "win",
    ] {
        let app = isolated();
        let start = Instant::now();
        let mut v = takeover(&app, start, "freeze").await;
        if case == "counter_first" {
            v["player"]["state"]["round_kills"] = json!(1);
        } else {
            v["player"]["state"]["money"] = json!(2300);
        }
        at(&app, &v, start, 3200).await;
        v["player"]["state"]["money"] = json!(2300);
        v["player"]["state"]["round_kills"] = json!(1);
        if case.contains("headshot") {
            v["player"]["state"]["round_killhs"] = json!(1);
        }
        if case == "shot" {
            v["player"]["weapons"]["weapon_1"]["ammo_clip"] = json!(19);
        }
        if case == "late_headshot_after_switch" {
            v["player"]["weapons"] =
                json!({"weapon_0":{"name":"weapon_knife_t","type":"Knife","state":"active"}});
        }
        if case == "win" {
            v["round"] = json!({"phase":"over","win_team":"T"});
            v["map"]["round"] = json!(3);
            v["player"]["state"]["money"] = json!(5550);
        }
        at(&app, &v, start, 3280).await;
        at(&app, &v, start, 3300).await;
        let hits = kills(&app).await;
        assert_eq!(hits.len(), 1, "{case}");
        if case == "win" {
            continue;
        }
        v["player"]["state"]["round_kills"] = json!(2);
        v["player"]["state"]["money"] = json!(2600);
        at(&app, &v, start, 3350).await;
        let hits = kills(&app).await;
        assert_eq!(hits.len(), 2, "{case}");
        assert_eq!(hits[1].kill_count, 2);
    }
}

#[tokio::test]
async fn clipped_knife_needs_prior_kill_and_no_planted_ct_conflict() {
    for case in [
        "knife",
        "no_prior",
        "too_fast",
        "planted_knife",
        "planted_gun",
        "team_cap",
    ] {
        let app = isolated();
        let start = Instant::now();
        let mut v = takeover(&app, start, "ct").await;
        let prior = usize::from(case != "no_prior");
        v["player"]["state"]["money"] = json!(2000 + prior * 300);
        at(&app, &v, start, 3300).await;
        let planted = case.starts_with("planted");
        if planted {
            v["round"]["bomb"] = json!("planted");
        }
        if case != "planted_gun" {
            v["player"]["weapons"] =
                json!({"weapon_0":{"name":"weapon_knife","type":"Knife","state":"active"}});
        }
        v["player"]["state"]["money"] = json!(if case == "planted_gun" { 8000 } else { 15900 });
        at(&app, &v, start, 3500).await;
        if case == "team_cap" {
            v["round"] = json!({"phase":"over","win_team":"CT"});
        }
        v["player"]["state"]["money"] = json!(if case == "planted_gun" { 8300 } else { 16000 });
        let ms = if case == "too_fast" { 3550 } else { 5300 };
        at(&app, &v, start, ms).await;
        at(&app, &v, start, ms + 20).await;
        if planted {
            v["round"] = json!({"phase":"over","win_team":"CT","bomb":"defused"});
            v["player"]["match_stats"]["score"] = json!(44);
            at(&app, &v, start, ms + 100).await;
            assert_eq!(
                events(&app)
                    .await
                    .iter()
                    .filter(|e| e.event_kind.as_deref() == Some("bomb_defuse"))
                    .count(),
                1,
                "{case}"
            );
        }
        let hits = kills(&app).await;
        assert_eq!(hits.len(), prior + usize::from(case == "knife"), "{case}");
        if case == "knife" {
            assert!(hits[1].is_knife_kill);
        }
    }
}
