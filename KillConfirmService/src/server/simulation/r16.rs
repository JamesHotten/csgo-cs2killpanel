//! R15 C group, 2026-12-30. Replay only the input frames. The operator's
//! observations, not the incomplete R15 output journal, are the test oracle.
use super::*;

const CAPTURE: &str = "49712-1798605646696";
const FRAMES: usize = 686;

#[tokio::test]
#[ignore = "requires the R15 Legacy pure-GSI capture via KC_FIELD_DIR"]
async fn r16_live_capture_differential() {
    r13::capture_differential([CAPTURE].into_iter(), FRAMES).await;
}

#[tokio::test]
#[ignore = "requires the R15 Legacy pure-GSI capture via KC_FIELD_DIR"]
async fn r16_live_legacy_pure() {
    let mut hits = Vec::new();
    let mut objectives = Vec::new();
    let mut ordered = Vec::new();
    let mut results = Vec::new();
    field::replay_with_settlements(CAPTURE, FRAMES, true, |ms, event| {
        if let Some(kind @ ("round_win" | "round_loss")) = event.event_kind.as_deref() {
            results.push((event.round_number, kind == "round_win"));
        }
        match event.event_kind.as_deref() {
            Some("kill") => {
                assert!(!(event.is_grenade_kill && event.is_knife_kill));
                assert_eq!(event.is_headshot, ms == 617_092, "headshot at {ms}");
                let tag = if event.is_grenade_kill {
                    'G'
                } else if event.is_knife_kill {
                    'K'
                } else {
                    'N'
                };
                let reward = match (tag, ms) {
                    ('K', _) => 1500,
                    // 116010 hit the cap; no log or full payment to confirm the batch value.
                    ('G', 196_268 | 237_329 | 279_289) => 600,
                    ('G', 415_295) => 900,
                    ('N', 638_616 | 655_620 | 727_722) => 100,
                    _ => 300,
                };
                assert_eq!(event.money_reward, reward, "reward at {ms}");
                if event.is_last_kill {
                    assert!(!event.is_first_kill);
                    ordered.push((ms, "last"));
                }
                hits.push((ms, tag, event.kill_count, event.is_last_kill));
            }
            Some("bomb_plant") => objectives.push((ms, "plant")),
            Some("bomb_defuse") => {
                objectives.push((ms, "defuse"));
                ordered.push((ms, "defuse"));
            }
            Some("round_win") if matches!(ms, 196_268 | 245_428 | 281_094 | 415_874 | 615_752) => {
                ordered.push((ms, "win"));
            }
            Some("assist") => panic!("unexpected assist at {ms}"),
            _ => {}
        }
    })
    .await;

    assert_eq!(
        results,
        (1..=15)
            .map(|r| (r, !matches!(r, 8 | 14)))
            .collect::<Vec<_>>()
    );
    // Exact times and counts catch both missing victims and duplicate events.
    // Each simultaneous burst is one event with the cumulative streak.
    assert_eq!(
        hits,
        [
            // Own character: five knives, grenade/knife switches and a capped burst.
            (57_259, 'K', 1, false),
            (58_353, 'K', 2, false),
            (59_773, 'K', 3, false),
            (62_971, 'K', 4, false),
            (64_081, 'K', 5, true),
            (94_790, 'G', 1, false),
            (101_734, 'G', 2, false),
            (105_602, 'K', 3, false),
            (116_010, 'G', 5, true),
            (152_139, 'G', 1, false),
            (152_534, 'G', 2, false),
            (152_938, 'G', 3, false),
            (153_339, 'G', 4, false),
            (158_257, 'G', 5, true),
            // Both freeze-time deaths switched to spectator before live.
            (195_666, 'G', 1, false),
            (195_866, 'G', 2, false),
            (196_070, 'G', 3, false),
            (196_268, 'G', 5, true),
            (235_621, 'G', 1, false),
            (237_329, 'G', 3, false),
            (240_503, 'K', 4, false),
            (245_428, 'N', 5, true),
            // Live takeover: Glock, four grenades. Next round, two Glocks
            // and a knife clipped to +100; no cash signal past the cap.
            (273_266, 'N', 1, false),
            (279_289, 'G', 3, false),
            (279_437, 'G', 4, false),
            (281_094, 'G', 5, true),
            (303_075, 'N', 1, false),
            (306_419, 'N', 2, false),
            (310_806, 'K', 3, false),
            // Glock, three simultaneous fire victims, Glock. Infinite ammo
            // hides the shots; ordinary feedback need not claim the gun name.
            (413_061, 'N', 1, false),
            (415_295, 'G', 4, false),
            (415_874, 'N', 5, true),
            // Real P2000 headshot after defuse. AWP x2, death, M4 x2;
            // the third M4 is indistinguishable from a capped team win.
            (617_092, 'N', 1, false),
            (638_616, 'N', 1, false),
            (655_620, 'N', 2, false),
            (667_905, 'N', 1, false),
            (669_412, 'N', 2, false),
            // No HE victim after the controlled death at 706216. The local
            // Molotov at 794285 did kill, 1781 ms after death; no POV replay.
            (727_722, 'N', 1, false),
            (794_285, 'G', 1, false),
        ]
    );
    // At 484691 the real controlled defuse had no actor, score, MVP or
    // personal cash signal. Never award a teammate's defuse on that basis.
    assert_eq!(
        objectives,
        [(54_105, "plant"), (461_183, "plant"), (615_752, "defuse")]
    );
    assert_eq!(
        ordered,
        [
            (64_081, "last"),
            (116_010, "last"),
            (158_257, "last"),
            (196_268, "last"),
            (196_268, "win"),
            (245_428, "last"),
            (245_428, "win"),
            (281_094, "last"),
            (281_094, "win"),
            (415_874, "last"),
            (415_874, "win"),
            (615_752, "defuse"),
            (615_752, "win"),
        ]
    );
    println!(
        "KC_METRIC r16_legacy_frames={FRAMES} kill_events={} plants=2 defuses=1 freeze_takeovers=2 wins=13 losses=2",
        hits.len()
    );
}
