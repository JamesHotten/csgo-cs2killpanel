#[cfg(test)]
pub(crate) mod gsi_sanitizer_tests {
    use super::{
        GsiGameVersion, parse_gsi_body, parse_gsi_body_with_version,
        sanitize_cs2_numeric_fields,
    };

    pub(crate) fn sample_payload() -> serde_json::Value {
        serde_json::json!({
            "auth": { "token": "t" },
            "map": {
                "mode": "deathmatch",
                "name": "de_dust2",
                "phase": "live",
                "round": 300,
                "round_wins": { "1": "ct_win", "500": "t_win" },
                "team_ct": {
                    "score": 500,
                    "consecutive_round_losses": 0,
                    "timeouts_remaining": 1,
                    "matches_won_this_series": 0
                },
                "team_t": {
                    "score": 12,
                    "consecutive_round_losses": 2,
                    "timeouts_remaining": 1,
                    "matches_won_this_series": 0
                },
                "num_matches_to_win_series": 0
            },
            "player": {
                "steamid": "76561198000000000",
                "state": {
                    "health": 100,
                    "armor": 500,
                    "helmet": true,
                    "flashed": 0,
                    "smoked": 0,
                    "burning": 0,
                    "money": 16000,
                    "round_kills": 0,
                    "round_killhs": 0,
                    "equip_value": 4500,
                    "defusekit": false
                },
                "match_stats": {
                    "kills": 7,
                    "assists": 1,
                    "deaths": 3,
                    "mvps": 2,
                    "score": 40
                }
            }
        })
    }

    #[test]
    fn parsed_kill_labels_cover_both_games_and_both_factions() {
        use super::targets::{Scope, Tracker};
        use serde_json::json;
        use std::time::Instant;
        let pov = "76561198000000000";
        for game in [GsiGameVersion::Cs2, GsiGameVersion::CsgoLegacy] {
            for (team, enemy, fallback) in [("CT", "T", "恐怖分子"), ("T", "CT", "反恐精英")] {
                let mut tracker = Tracker::default();
                let mut v = sample_payload();
                v["auth"] = json!({"token":"killconfirm"});
                v["map"]["round"] = json!(4);
                v["player"]["team"] = json!(team);
                v["player"]["name"] = json!("POV");
                v["allplayers"][pov] = v["player"].clone();
                v["allplayers"]["76561198000000001"] = v["player"].clone();
                v["allplayers"]["76561198000000001"]["team"] = if game == GsiGameVersion::CsgoLegacy {
                    json!(enemy.to_lowercase())
                } else { json!(enemy) };
                v["allplayers"]["76561198000000001"]["name"] = json!("玩家 α");
                for count in 0..=2 {
                    v["player"]["state"]["round_kills"] = json!(count);
                    if count == 1 {
                        v["allplayers"]["76561198000000001"]["state"]["health"] = json!(0);
                    } else if count == 2 {
                        v.as_object_mut().unwrap().remove("allplayers");
                    }
                    let (body, version, roster, _) = super::parse_gsi_frame(
                        &serde_json::to_vec(&v).unwrap(), game).unwrap();
                    let player = body.player.unwrap();
                    let map = body.map.unwrap();
                    let team = player.team.as_ref();
                    let scope = Scope::new(version, &map.name, player.steam_id.as_deref().unwrap(), team, map.round);
                    let label = tracker.advance(scope, roster, player.state.unwrap().round_kills,
                        (count > 0).then_some(false), Instant::now(), count == 0)
                        .or_else(|| super::opponent_team_display_name(team));
                    assert_eq!(label.as_deref(), Some(if count == 1 { "玩家 α" } else { fallback }));
                }
            }
        }
    }

    #[test]
    fn both_game_frames_track_fire_from_reserve_ammo_and_reused_slots() {
        use serde_json::json;
        for game in [GsiGameVersion::Cs2, GsiGameVersion::CsgoLegacy] {
            for weapon in ["weapon_molotov", "weapon_incgrenade"] {
                let frame = |name: &str, ammo| {
                    let mut v = sample_payload();
                    v["auth"] = json!({"token":"killconfirm"});
                    v["player"]["weapons"] = json!({"weapon_2":{
                        "name":name,"state":"holstered","paintkit":"default","ammo_reserve":ammo
                    }});
                    let body = parse_gsi_body(&serde_json::to_vec(&v).unwrap(), game).unwrap();
                    let weapons = body.player.unwrap().weapons;
                    assert_eq!(weapons.len(), 1);
                    weapons.into_iter().map(|(k,w)| (k,(w.name.clone(),super::inventory_ammo(&w))))
                        .collect::<std::collections::HashMap<_,_>>()
                };
                let before = frame(weapon, 1);
                for after in [frame(weapon, 0), frame("weapon_ak47", 60)] {
                    let now = std::time::Instant::now();
                    let fire = super::detect_thrown_grenade(&before, &after, now).unwrap();
                    assert!(fire.is_fire);
                    assert!(super::resolve_grenade_kill(None, Some(&fire), false, None, 0, now));
                }
            }
        }
    }

    #[test]
    fn both_games_keep_opening_evidence_from_partial_rosters() {
        for game in [GsiGameVersion::Cs2, GsiGameVersion::CsgoLegacy] {
            let mut v = sample_payload();
            v["auth"] = serde_json::json!({"token":"killconfirm"});
            let total = |v: &serde_json::Value| {
                super::parse_gsi_frame(&serde_json::to_vec(v).unwrap(), game).unwrap().3
            };
            assert_eq!(total(&v), 0);
            v["allplayers"] = serde_json::json!({
                "0":{"team":"T","state":{"round_kills":"1"}},
                "other":{"team":"CT","state":{"round_kills":2}},
                "spec":{"team":"spectator","state":{"round_kills":5}}
            });
            assert_eq!(total(&v), 3);
        }
    }

    #[test]
    fn both_game_parsers_keep_raw_target_health_without_inventing_deaths() {
        for game in [GsiGameVersion::Cs2, GsiGameVersion::CsgoLegacy] {
            let mut value = sample_payload();
            value["auth"] = serde_json::json!({"token":"killconfirm"});
            value["allplayers"] = serde_json::json!({
                "76561198000000001":{"name":"测试玩家","team":"CT","state":{"health":0}}
            });
            let parse = |v: &serde_json::Value| {
                super::parse_gsi_frame(&serde_json::to_vec(v).unwrap(), game).unwrap().2
            };
            assert_eq!(parse(&value)["76561198000000001"], (3, false, "测试玩家".into()));
            value["allplayers"]["76561198000000001"]["state"] = serde_json::json!({});
            assert!(parse(&value).is_empty());
        }
    }

    #[test]
    fn oversized_counters_are_clamped_not_rejected() {
        let mut value = sample_payload();
        sanitize_cs2_numeric_fields(&mut value);
        let map = value.get("map").unwrap();
        assert_eq!(map.get("round"), Some(&serde_json::json!(255)));
        assert_eq!(map.pointer("/team_ct/score"), Some(&serde_json::json!(255)));
        // Round-win keys beyond u8 are dropped so the map key stays parseable.
        assert!(
            map.get("round_wins")
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("1")
        );
        assert!(
            !map.get("round_wins")
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("500")
        );
        assert_eq!(
            value.pointer("/player/state/armor"),
            Some(&serde_json::json!(255))
        );
        // In-range values pass through untouched.
        assert_eq!(
            value.pointer("/map/team_t/score"),
            Some(&serde_json::json!(12))
        );
    }

    #[test]
    fn oversized_u8_field_no_longer_fails_cs2_parse() {
        // Regression for the field report "invalid value: integer `500`,
        // expected u8" that made the service drop every GSI payload.
        let mut value = sample_payload();
        value["auth"] = serde_json::json!({ "token": "killconfirm" });
        let body = serde_json::to_vec(&value).expect("serialize sample payload");
        let parsed = parse_gsi_body(&body, GsiGameVersion::Cs2);
        assert!(
            parsed.is_ok(),
            "expected payload to parse: {:?}",
            parsed.err()
        );
        let parsed = parsed.unwrap();
        assert_eq!(parsed.player.unwrap().state.unwrap().armor, 255);
    }

    #[test]
    fn legacy_payload_is_auto_detected_while_cs2_is_selected() {
        let value = serde_json::json!({
            "provider": {
                "name": "Counter-Strike: Global Offensive",
                "appid": 730,
                "version": "13804",
                "steamid": "76561198000000000",
                "timestamp": 1700000000
            },
            "map": {
                "mode": "competitive",
                "name": "de_dust2",
                "phase": "live",
                "round": 4,
                "current_spectators": 1,
                "team_ct": { "score": 2 },
                "team_t": { "score": 1 }
            },
            "player": {
                "steamid": "76561198000000001",
                "name": "Observed Player",
                "team": "CT",
                "state": {
                    "health": 100,
                    "armor": 50,
                    "money": 3200,
                    "round_kills": 1,
                    "round_killhs": 0
                },
                "match_stats": { "kills": 4, "assists": 1, "deaths": 2, "mvps": 0, "score": 9 },
                "weapons": {}
            },
            "round": { "phase": "live" },
            "auth": { "token": "killconfirm" }
        });
        let body = serde_json::to_vec(&value).unwrap();
        let (parsed, detected) =
            parse_gsi_body_with_version(&body, GsiGameVersion::Cs2).unwrap();

        assert_eq!(detected, GsiGameVersion::CsgoLegacy);
        assert_eq!(parsed.player.unwrap().state.unwrap().round_kills, 1);
    }

    #[test]
    fn source2_with_old_name_preserves_cs2_fields() {
        for version in [serde_json::json!(14202), serde_json::json!("14202")] {
            let mut value = sample_payload();
            value["provider"] = serde_json::json!({
                "name": "Counter-Strike: Global Offensive", "appid":730,
                "version":version, "steamid":"76561198000000000", "timestamp":1700000000
            });
            value["auth"] = serde_json::json!({"token":"killconfirm"});
            let (_, game) = parse_gsi_body_with_version(&serde_json::to_vec(&value).unwrap(),
                GsiGameVersion::CsgoLegacy).unwrap();
            assert_eq!(game, GsiGameVersion::Cs2);
            value["provider"]["extra_field"] = serde_json::json!(true);
            let (data, game) = parse_gsi_body_with_version(&serde_json::to_vec(&value).unwrap(),
                GsiGameVersion::CsgoLegacy).unwrap();
            assert_eq!(game, GsiGameVersion::Cs2);
            assert!(data.player.is_some() && data.map.is_some());
        }
    }

    #[test]
    fn cs2_payload_is_auto_detected_while_legacy_is_selected() {
        let mut value = sample_payload();
        value["provider"] = serde_json::json!({
            "name": "Counter-Strike 2",
            "appid": 730,
            "version": 14000,
            "steamid": "76561198000000000",
            "timestamp": 1700000000
        });
        value["auth"] = serde_json::json!({ "token": "killconfirm" });
        let body = serde_json::to_vec(&value).unwrap();
        let (parsed, detected) =
            parse_gsi_body_with_version(&body, GsiGameVersion::CsgoLegacy).unwrap();

        assert_eq!(detected, GsiGameVersion::Cs2);
        assert_eq!(parsed.player.unwrap().state.unwrap().armor, 255);
    }
}
