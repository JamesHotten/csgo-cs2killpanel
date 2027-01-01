use super::*;

#[tokio::test]
async fn legacy_clipped_team_payout_is_not_a_personal_defuse() {
    const OTHER: &str = "76561197960265852";
    for (mode, cap, combined) in [("competitive", 16000, 3800), ("scrimcomp2v2", 8000, 3300)] {
        for (before, after, actor, score, personal) in [
            (cap, cap, None, 40, false),
            (cap - 300, cap, None, 40, false),
            (cap - 300, cap, Some("0"), 40, false),
            (cap - 300, cap, Some(OTHER), 44, false),
            (cap - 300, cap, Some(ID), 40, true),
            (cap, cap, Some(ID), 40, true),
            (cap - 300, cap, None, 44, true),
            (cap, cap, None, 42, true),
            (1000, 1300, None, 40, true),
            (1000, 1000 + combined, None, 40, true),
            (cap - combined, cap, None, 40, true),
        ] {
            let app = isolated();
            let mut v = frame(true);
            v["map"]["mode"] = json!(mode);
            v["player"]["team"] = json!("CT");
            v["player"]["state"]["money"] = json!(before);
            v["round"]["bomb"] = json!("planted");
            send(&app, &v).await;
            v["player"]["state"]["money"] = json!(after);
            v["player"]["match_stats"]["score"] = json!(score);
            v["round"] = json!({"phase":"over","bomb":"defused","win_team":"CT"});
            if let Some(id) = actor {
                v["bomb"] = json!({"state":"defused","player":id,"position":"0 0 0"});
            }
            send(&app, &v).await;
            send(&app, &v).await;
            let hits = events(&app).await;
            let kinds: Vec<_> = hits
                .iter()
                .map(|e| e.event_kind.as_deref().unwrap())
                .collect();
            let expected: &[&str] = if personal {
                &["bomb_defuse", "round_win"]
            } else {
                &["round_win"]
            };
            assert_eq!(
                kinds, expected,
                "{mode} {before}->{after} {actor:?} score={score}"
            );
        }
    }
}
