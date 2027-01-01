use super::r16_edges::{at, kills, takeover};
use super::*;

#[tokio::test]
async fn capped_utility_switch_requires_an_independent_live_credit() {
    for case in [
        "verified",
        "late",
        "too_fast",
        "already_full",
        "win",
        "no_death",
        "observer",
        "bridge",
        "ct",
        "cs2",
        "replay",
        "wingman",
        "assisted",
    ] {
        let app = isolated();
        let start = Instant::now();
        let mut v = takeover(&app, start, case).await;
        if case == "bridge" {
            app.last_legacy_bridge_activity_unix_ms
                .store(u64::MAX, Ordering::Relaxed);
        }
        if case == "ct" {
            v["round"]["bomb"] = json!("planted");
        }
        let cap = if case == "wingman" { 8000 } else { 16000 };
        v["player"]["state"]["money"] = json!(if case == "already_full" {
            cap
        } else {
            cap - 200
        });
        v["player"]["weapons"] = json!({
            "weapon_0":{"name":"weapon_knife","type":"Knife","state":"holstered"},
            "weapon_2":{"name":"weapon_hegrenade","type":"Grenade","state":"active","ammo_reserve":1}
        });
        at(&app, &v, start, 2300).await;
        v["player"]["weapons"]["weapon_0"]["state"] = json!("active");
        v["player"]["weapons"]["weapon_2"]["state"] = json!("holstered");
        at(&app, &v, start, 2600).await;
        assert!(kills(&app).await.is_empty(), "switch alone: {case}");
        if case == "win" {
            v["round"] = json!({"phase":"over","win_team":"T"});
        }
        if case == "assisted" {
            v["player"]["match_stats"]["assists"] = json!(2);
        }
        v["player"]["state"]["money"] = json!(cap);
        let ms = match case {
            "too_fast" => 2620,
            "late" => 6100,
            _ => 3800,
        };
        at(&app, &v, start, ms).await;
        at(&app, &v, start, ms + 40).await;
        let hits = kills(&app).await;
        let paid = matches!(case, "verified" | "wingman");
        assert_eq!(hits.len(), usize::from(paid), "{case}");
        if paid {
            let hit = &hits[0];
            assert!(!hit.is_grenade_kill && !hit.is_knife_kill && hit.weapon_name.is_none());
            assert_eq!((hit.kill_count, hit.money_reward), (1, 200));
            v["player"]["state"]["round_kills"] = json!(1);
            at(&app, &v, start, ms + 80).await;
            assert_eq!(kills(&app).await.len(), 1, "double credit: {case}");
        }
    }
}

#[tokio::test]
async fn wingman_does_not_extrapolate_three_victims_from_income() {
    for (gain, expected) in [(600, 2), (900, 0)] {
        let app = isolated();
        let start = Instant::now();
        let mut v = takeover(&app, start, "wingman").await;
        v["player"]["state"]["money"] = json!(2000 + gain);
        at(&app, &v, start, 3600).await;
        let hits = kills(&app).await;
        assert_eq!(hits.first().map_or(0, |e| e.kill_count), expected);
    }
}

#[tokio::test]
async fn bundled_gun_credit_uses_the_stable_weapons_unit_price() {
    for (gun, class, gain, count, reward) in [
        ("weapon_g3sg1", "SniperRifle", 600, 2, 300),
        ("weapon_glock", "Pistol", 600, 2, 300),
        ("weapon_mp9", "Submachine Gun", 600, 1, 600),
        ("weapon_mp9", "Submachine Gun", 1200, 2, 600),
        ("weapon_awp", "SniperRifle", 200, 2, 100),
        ("weapon_nova", "Shotgun", 900, 1, 900),
        ("weapon_glock", "Pistol", 650, 0, 0),
        ("weapon_glock", "Pistol", 1500, 0, 0),
        ("weapon_glock", "Pistol", 1800, 0, 0),
    ] {
        let app = isolated();
        let start = Instant::now();
        let mut v = takeover(&app, start, "freeze").await;
        v["player"]["weapons"] = json!({"weapon_1":{
            "name":gun,"type":class,"state":"active","ammo_clip":20}});
        at(&app, &v, start, 2500).await;
        v["player"]["state"]["money"] = json!(2000 + gain);
        at(&app, &v, start, 4200).await;
        at(&app, &v, start, 4210).await;
        let hits = kills(&app).await;
        assert_eq!(hits.len(), usize::from(count != 0), "{gun} {gain}");
        if let Some(e) = hits.first() {
            assert_eq!((e.kill_count, e.money_reward), (count, reward * count), "{gun}");
            assert!(!e.is_grenade_kill && !e.is_knife_kill && e.weapon_name.is_some());
            // Counters arriving in separate frames must not replay either kill.
            for i in 1..=count {
                v["player"]["state"]["round_kills"] = json!(i);
                v["player"]["state"]["round_killhs"] = json!(i);
                at(&app, &v, start, 4250 + 50 * u64::from(i)).await;
            }
            assert_eq!(kills(&app).await.len(), 1, "{gun}");
        }
    }
}

#[tokio::test]
async fn bundled_gun_credit_not_from_team_spectator_bridge_or_switch() {
    for case in [
        "team",
        "cs2",
        "opponent",
        "observer",
        "replay",
        "assist",
        "bridge",
        "disabled",
        "new_gun",
        "plant",
        "mismatch",
        "no_death",
        "cap_win",
        "spent",
        "recent_he",
    ] {
        let app = isolated();
        let start = Instant::now();
        let mut v = takeover(&app, start, case).await;
        if case == "bridge" {
            app.last_legacy_bridge_activity_unix_ms
                .store(u64::MAX, Ordering::Relaxed);
        }
        if case == "disabled" {
            app.controlled_bot_effects_enabled
                .store(false, Ordering::Relaxed);
        }
        if case == "cap_win" {
            v["player"]["state"]["money"] = json!(13750);
        }
        if case == "recent_he" {
            let guns = v["player"]["weapons"].clone();
            v["player"]["weapons"] = json!({"weapon_2":{
                "name":"weapon_hegrenade","type":"Grenade","state":"active","ammo_reserve":1}});
            at(&app, &v, start, 2300).await;
            v["player"]["weapons"] = guns;
        }
        at(&app, &v, start, 2500).await;
        v["player"]["state"]["money"] = json!(2600);
        match case {
            "assist" => v["player"]["match_stats"]["assists"] = json!(2),
            "new_gun" => v["player"]["weapons"]["weapon_1"]["name"] = json!("weapon_deagle"),
            "plant" => v["round"]["bomb"] = json!("planted"),
            "spent" => v["player"]["state"]["money"] = json!(1400),
            "team" | "cap_win" => {
                v["round"] = json!({"phase":"over","win_team":"T"});
                v["player"]["state"]["money"] = json!(if case == "team" { 5250 } else { 16000 });
            }
            _ => {}
        }
        at(&app, &v, start, 3900).await;
        let hits = kills(&app).await;
        if case == "recent_he" {
            assert_eq!(hits.len(), 1);
            assert!(hits[0].is_grenade_kill && hits[0].kill_count == 2);
        } else {
            assert!(hits.is_empty(), "{case}");
        }
    }
}
