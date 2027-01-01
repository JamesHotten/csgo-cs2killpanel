//! R16 C group, Legacy pure GSI. Use the original input timestamps and
//! operator-confirmed outcomes, not the incomplete R16 output journal.
use super::*;

const CAPTURE: &str = "51900-1798607924866";
const FRAMES: usize = 285;

#[tokio::test]
#[ignore = "requires the R16 Legacy pure-GSI capture via KC_FIELD_DIR"]
async fn r17_live_capture_differential() {
    r13::capture_differential([CAPTURE].into_iter(), FRAMES).await;
}

#[tokio::test]
#[ignore = "requires the R16 Legacy pure-GSI capture via KC_FIELD_DIR"]
async fn r17_live_legacy_pure() {
    let mut timeline = Vec::new();
    let mut rounds = Vec::new();
    field::replay_with_settlements(CAPTURE, FRAMES, true, |ms, event| {
        assert!(!event.is_assist && !event.is_headshot, "at {ms}");
        let tag = match event.event_kind.as_deref() {
            Some("kill") => {
                assert!(event.play_main_animation, "missing main animation at {ms}");
                assert!(!(event.is_grenade_kill && event.is_knife_kill));
                assert!(!(event.is_first_kill && event.is_last_kill));
                if ms == 310_256 {
                    assert_eq!(event.weapon_name.as_deref(), Some("G3SG1"));
                }
                if ms == 220_723 {
                    // This clipped payment has no confirmed weapon.
                    assert!(!event.is_grenade_kill && !event.is_knife_kill);
                    assert!(event.weapon_name.is_none() && event.weapon_badge_key.is_none());
                    assert_eq!(event.money_reward, 200);
                    "capped"
                } else {
                    let reward = if event.is_knife_kill { 1500 } else {
                        match ms {
                            76_774 => 900,
                            106_797 | 144_236 | 310_256 => 600,
                            _ => 300,
                        }
                    };
                    assert_eq!(event.money_reward, reward, "reward at {ms}");
                    if event.is_grenade_kill {
                        "grenade"
                    } else if event.is_knife_kill {
                        "knife"
                    } else {
                        "gun"
                    }
                }
            }
            Some("player_death") => "death",
            Some(kind @ ("round_win" | "round_loss")) => {
                rounds.push(event.round_number);
                if kind == "round_win" {
                    assert_eq!(event.money_reward, 3250);
                    "win"
                } else {
                    // 442525 ms: living T at timeout, no bomb. The wallet
                    // stays at $4750 through the following freeze and live.
                    assert_eq!(ms, 442_525);
                    assert_eq!(event.money_reward, 0);
                    "loss"
                }
            }
            other => panic!("unexpected event {other:?} at {ms}"),
        };
        timeline.push((ms, tag, event.kill_count, event.is_last_kill));
    })
    .await;

    assert_eq!(rounds, [1, 2, 3, 4, 5, 6, 7]);
    // Compare the entire stream, including delayed results. A single burst
    // advances the streak once, and same-frame finishers must precede wins.
    assert_eq!(
        timeline,
        [
            (47_059, "win", 0, false),
            (57_108, "death", 0, false),
            (76_774, "grenade", 3, false),
            (77_277, "grenade", 4, false),
            (80_495, "knife", 5, true),
            (80_495, "win", 0, false),
            // Freeze-time takeover: a real fourth knife, then fire after
            // switching back to the knife, not another knife kill.
            (88_252, "death", 0, false),
            (106_797, "grenade", 2, false),
            (110_872, "grenade", 3, false),
            (113_363, "knife", 4, false),
            (117_738, "grenade", 5, true),
            (117_738, "win", 0, false),
            (126_272, "death", 0, false),
            (144_236, "grenade", 2, false),
            // Two distinct gun kills 212 ms apart. The actual fifth knife
            // is invisible: the team award alone can fill $13,750 to $16k.
            (145_620, "gun", 3, false),
            (145_832, "gun", 4, false),
            (150_505, "win", 0, false),
            (160_266, "death", 0, false),
            // A separate live +$200 to reach $16k supports one kill only.
            (220_723, "capped", 1, false),
            (224_841, "win", 0, false),
            (236_484, "death", 0, false),
            (253_656, "death", 0, false),
            // Second takeover: G3SG1 +$600, Glock, then two grenade victims.
            (310_256, "gun", 2, false),
            (312_712, "gun", 3, false),
            (318_121, "grenade", 4, false),
            (318_543, "grenade", 5, true),
            (318_543, "win", 0, false),
            (442_525, "loss", 0, false),
        ]
    );
    println!("KC_METRIC r17_legacy_frames={FRAMES} kill_events=15 deaths=6 wins=6 losses=1");
}
