{
    let should_clear_pending_last_kill = round_reset && !phase_transition_to_over;
    let mut pending_last_kill_for_next = if should_clear_pending_last_kill {
        None
    } else {
        pending_last_kill.clone()
    };
    let mut kill_event_to_send = None;
    let mut badge_only_event_to_send = None;
    let mut death_event_to_send = None;
    let mut assist_event_to_send = None;
    let mut bomb_objective_event_to_send = None;
    let mut hostage_objective_event_to_send = None;
    let mut round_bonus_event_to_send = None;

    // When the CT switch and planted edge coincide the incoming POV is
    // not initialized yet. The original local carrier is already verified.
    if returning_ct && observed_player_changed && can_emit_observed_combat_events
        && current_round_bomb_state.as_deref() == Some("planted")
        && (plant_in_transit || previous_round_bomb_state.is_none())
    {
        bomb_objective_event_to_send = Some(objective_event("bomb_plant", steamid.clone(),
            player_name.clone(), current_mode, economy_version, current_round, current_money_epoch));
    } else if is_initialized && !skipped_plant && can_emit_observed_combat_events && !steamid.is_empty() {
        let action_actor = |action: &str, completed: &str| {
            current_bomb_player.as_deref().filter(|id| !id.is_empty() && *id != "0"
                && current_bomb_state.as_deref() == Some(completed))
                .or_else(|| previous_bomb_player.as_deref().filter(|_| previous_bomb_state.as_deref() == Some(action)))
        };
        // GSI can publish the personal score before round.bomb, even when
        // cash is capped. Never infer an objective from team money alone.
        let score_change = tracked_player.objective_stats.zip(objective_stats)
            .filter(|_| matches!(current_mode, gsi_cs2::map::Mode::Competitive | gsi_cs2::map::Mode::Wingman)
                && !reset_bridge && !death_reset && !respawn && ply_state.health > 0
                && observed_kill_delta == 0 && current_assists == original_assists)
            .and_then(|((before, mvp), (after, next))| Some((after.checked_sub(before)?, next.checked_sub(mvp)?)));
        // Legacy may post cash before score. A takeover can freeze the
        // scoreboard, but a successful plant can still
        // credit the carrier. A drop, death or coincident kill is insufficient.
        let paid_plant = (local_takeover || (observed_player_is_local && gsi_game_version == GsiGameVersion::CsgoLegacy))
            && score_change == Some((0, 0))
            && !gun_fired && previous_player_money.and_then(|old| current_player_money.checked_sub(old)) == Some(300);
        let early_plant = c4_removed_at.is_some() && held_c4
            && current_round_phase == Some(TrackedRoundPhase::Live)
            && current_round_bomb_state.is_none()
            && (score_change == Some((2, 0)) || paid_plant)
            && action_actor("planting", "planted").is_none_or(|id| id.is_empty() || id == "0" || id == steamid);
        let delayed_plant = (c4_removed_at.is_some() || returning_ct)
            && previous_round_bomb_state.is_none()
            && current_round_bomb_state.as_deref() == Some("planted")
            && action_actor("planting", "planted").is_none_or(|id| id.is_empty() || id == "0" || id == steamid);
        let is_plant = early_plant || delayed_plant || detect_bomb_planted_action(
            &previous_weapons,
            &current_weapons,
            previous_round_bomb_state.as_deref(),
            current_round_bomb_state.as_deref(),
            action_actor("planting", "planted"),
            &steamid,
        );

        if is_plant { c4_removed_at = None; }
        let defuser = action_actor("defusing", "defused");
        // A controlled CT can receive the money before defused, followed
        // by +4 before MVP. Never infer ownership from frozen stats alone.
        let at_cap = current_player_money == legacy_cash_cap(current_mode);
        let clean_ct_win = !recent_legacy_counter && !gun_fired && current_hs_kills == origin_hs_kills
            && matches!(round.and_then(|r| r.win_team.as_ref()), Some(TeamClass::CT));
        let legacy_score = gsi_game_version == GsiGameVersion::CsgoLegacy
            && observed_player_is_local && phase_transition_to_over
            && match score_change {
                Some((4, 0)) => at_cap || (verified_transfer && clean_ct_win),
                Some((2, 0)) => at_cap && previous_player_money == Some(current_player_money) && clean_ct_win,
                _ => false,
            };
        let scored_defuse = matches!(player_team, Some(TeamClass::CT))
            && previous_round_bomb_state.as_deref() == Some("planted")
            && current_round_bomb_state.as_deref() == Some("defused")
            && defuser.is_none_or(|id| id.is_empty() || id == "0")
            && (score_change == Some((4, 1)) || legacy_score);
        let is_defuse = scored_defuse || (observed_kill_delta == 0 || defuser.is_some())
            && detect_bomb_defused_action_for(
            player_team,
            current_mode,
            previous_round_bomb_state.as_deref(),
            current_round_bomb_state.as_deref(),
            previous_player_money,
            current_player_money,
            defuser,
            &steamid,
            economy_version,
        );

        let completed_bomb_action = if is_plant {
            Some("bomb_plant")
        } else if is_defuse {
            Some("bomb_defuse")
        } else {
            None
        };

        if let Some(event_kind) = completed_bomb_action {
            bomb_objective_event_to_send = Some(objective_event(event_kind, steamid.clone(),
                player_name.clone(), current_mode, economy_version, current_round, current_money_epoch));
        }
    }

    if is_initialized && can_emit_kill {
        let is_headshot = current_hs_kills > origin_hs_kills;
        let weapon_context = resolve_weapon_kill_context(
            current_weapon_context.as_ref(),
            previous_active_weapon.as_ref(),
            &previous_weapon_ammo,
            &current_weapon_ammo,
        );
        let grenade_reward = money_rules::weapon_kill_reward_for(
            &WeaponName::HEGrenade, current_mode, economy_version,
        );
        // A single frame may contain several victims plus the team award.
        // Wingman and competitive can clip the last victim's payout together
        // with the team reward. Only continue a recent confirmed burst.
        let capped = current_player_money == 16000 || (current_player_money == 8000
            && matches!(current_mode, gsi_cs2::map::Mode::Wingman));
        let capped_burst = capped && team_payment > 0 && !gun_fired && !is_headshot
            && !weapon_context.is_some_and(|w| w.is_knife)
            && tracked_player.last_grenade_kill.is_some_and(|at|
                now.saturating_duration_since(at) <= Duration::from_secs(1));
        // Switching from a burning Molotov to HE must not replace the
        // original fire window. Prefer the most recent plausible switch.
        let inferred_throw = possible_throw.iter().chain(possible_fire.iter()).filter(|tracker| {
            // A late fire tick can arrive after both death and Round_End.
            // Do not infer from the cash cap alone or extend the fire window.
            let lingering_fire = tracker.is_fire && ply_state.health == 0
                && current_round_phase == Some(TrackedRoundPhase::Over)
                && gsi_game_version == GsiGameVersion::CsgoLegacy && capped
                && tracked_player.last_grenade_kill.is_some_and(|at|
                    now.saturating_duration_since(at) <= throw_window(tracker));
            (capped_burst && (tracker.is_fire || tracker.weapon_name == "hegrenade"))
            || lingering_fire
            || plausible_replenished_throw(tracker, now, current_mode,
                previous_player_money, current_player_money, grenade_reward.saturating_mul(observed_kill_delta))
            || (team_payment > 0 && grenade_reward > 0 && previous_player_money.is_some_and(|before|
                current_player_money.checked_sub(before) == Some(u32::from(team_payment)
                    + u32::from(grenade_reward) * u32::from(observed_kill_delta))))
        }).max_by_key(|tracker| tracker.thrown_at);
        // Infinite ammo can immediately re-equip the same grenade, without
        // any inventory or slot change. Do not override a shot or a headshot.
        let reequipped = current_active_weapon
            .filter(|_| !gun_fired && !is_headshot && weapon_context.is_some_and(|w|
                w.badge_key.as_deref() == Some("grenade")))
            .and_then(|(_, w)| is_harmful_grenade_weapon(&w.name))
            .map(|(name, fire)| ActiveGrenadeTracker {
                thrown_at: now, weapon_name: name.into(), is_fire: fire, last_shot: None,
            });
        let candidate = current_active_grenade.as_ref().or(current_fire.as_ref())
            .or(inferred_throw).or(reequipped.as_ref());
        let KillWeaponFeedback {
            is_knife_kill,
            is_grenade_kill,
            weapon_badge_key,
            weapon_name,
            rule_money_reward,
        } = logged_weapon.as_deref().filter(|name| {
            // Keep native gun labels/rewards when no special weapon is involved.
            crate::infrastructure::legacy_bridge::is_damaging_grenade(name)
                || crate::infrastructure::legacy_bridge::is_knife_classname(name)
                || candidate.is_some() || weapon_context.is_some_and(|w| w.is_knife)
                || is_wallshot
        }).map(|name| logged_feedback(name, current_mode, economy_version))
            .or_else(|| estimate.map(|(_, feedback)| feedback))
            .unwrap_or_else(|| resolve_kill_weapon_feedback_for(
            weapon_context,
            candidate,
            is_headshot,
            previous_player_money_for_delta,
            current_player_money,
            current_mode,
            economy_version,
            now,
        ));

        if candidate.is_some() || possible_throw.is_some() || is_knife_kill || is_grenade_kill {
            service_log(&format!(
                "throw-check game={gsi_game_version:?} mode={current_mode:?} log={logged_weapon:?} held={:?} tracked={:?} switch={:?} fired={gun_fired} hs={is_headshot} grenade={is_grenade_kill} knife={is_knife_kill}",
                weapon_context.map(|w| &w.name), candidate.map(|g| &g.weapon_name),
                inferred_throw.or(possible_throw.as_ref()).map(|g| &g.weapon_name)));
        }
        // HE victims may be split across adjacent GSI posts. Keep only the
        // short tail of the original window, never extend the flight time.
        if is_grenade_kill && current_active_grenade.as_ref().is_some_and(|g| g.weapon_name == "hegrenade") {
            if let Some(g) = current_active_grenade.as_mut() {
                let trim = throw_window(g).saturating_sub(Duration::from_millis(350));
                if let Some(shortened) = now.checked_sub(trim) {
                    g.thrown_at = g.thrown_at.min(shortened);
                }
            }
        } else if is_grenade_kill {
            consume_grenade_after_kill(&mut current_active_grenade);
        }
        // Preserve the original timestamp, never restart the flight window.
        if !is_grenade_kill || possible_throw.as_ref().is_some_and(|g|
            !g.is_fire && g.weapon_name != "hegrenade") { possible_throw = None; }
        if !is_grenade_kill && !uncertain_legacy_weapon { possible_fire = None; }

        // Reward one confirmed batch, not the running streak. Without log
        // evidence, mixed-weapon increments require matching personal cash.
        let batch_reward = rule_money_reward.saturating_mul(crossfire_kill_delta);
        let rule_money_reward = if crossfire_kill_delta > 1 && (exact_hint
            || personal_gain == Some(u32::from(batch_reward))) {
            batch_reward
        } else { rule_money_reward };
        let money_reward = match money_reward_mode {
            MoneyRewardMode::Delta => money_delta::kill_reward(
                previous_player_money_for_delta,
                current_player_money,
                rule_money_reward,
            ),
            MoneyRewardMode::Rules => rule_money_reward,
        };
        let is_last_kill = phase_transition_to_over;
        let is_first_kill = !is_last_kill && !first_kill_already_seen;

        if is_last_kill {
            pending_last_kill_for_next = None;
        } else {
            pending_last_kill_for_next = Some(PendingLastKill {
                target_name: target_name.clone(),
                confirmation_frames_remaining: FINAL_KILL_CONFIRMATION_FRAMES,
                kill_count: event_kill_count,
                is_headshot,
                is_wallshot,
                is_knife_kill,
                is_grenade_kill,
                weapon_badge_key: weapon_badge_key.clone(),
                weapon_name: weapon_name.clone(),
                money_reward,
            });
        }

        kill_event_to_send = Some(KillEvent {
            event_channel: EventChannel::Combat,
            kill_count: event_kill_count,
            is_headshot,
            is_wallshot,
            is_knife_kill,
            is_grenade_kill,
            is_first_kill,
            is_last_kill,
            is_assist: false,
            play_main_animation: true,
            animation_key: None,
            event_kind: Some("kill".to_string()),
            weapon_badge_key: weapon_badge_key.clone(),
            weapon_name: weapon_name.clone(),
            money_reward,
            round_number: current_round,
            money_epoch: current_money_epoch,
            player_name: player_name.clone(),
            target_name: target_name.clone(),
            steamid: steamid.to_string(),
        });

        if !provisional_shot || inferred_delta == 0 {
            let app_state_clone = app_state.clone();
            tokio::spawn(async move {
                let result = play_audio(
                    app_state_clone,
                    event_kill_count,
                    is_headshot,
                    is_first_kill,
                    is_knife_kill,
                    is_grenade_kill,
                    is_last_kill,
                    false,
                    money_reward,
                    Some("kill".to_string()),
                    EventChannel::Combat,
                    true,
                )
                .await;

                if let Err(e) = result {
                    error!("Failed to play audio: {}", e);
                }
            });
        }
        debug!(
            "player: {}, kills: {}, headshot: {}, knife: {}, grenade: {}, first: {}, last: {}",
            ply.name.as_deref().unwrap_or(""),
            event_kill_count,
            is_headshot,
            is_knife_kill,
            is_grenade_kill,
            is_first_kill,
            is_last_kill
        );
    } else if is_initialized
        && matches!(current_round_phase, Some(TrackedRoundPhase::Over))
        && can_emit_observed_combat_events
    {
        let delayed_last_kill_decision = classify_delayed_last_kill(
            round.and_then(|round_data| round_data.bomb.as_ref()),
            current_bomb_state.as_deref(),
            latest_round_outcome,
        );
        let pending_last_kill_is_confirmable =
            pending_last_kill_is_confirmable(pending_last_kill.as_ref());
        if delayed_last_kill_decision == DelayedLastKillDecision::Allow
            && pending_last_kill_is_confirmable
        {
            if let Some(pending_last_kill) = pending_last_kill {
                badge_only_event_to_send = Some(KillEvent {
                    event_channel: EventChannel::Combat,
                    kill_count: pending_last_kill.kill_count,
                    is_headshot: pending_last_kill.is_headshot,
                    is_wallshot: pending_last_kill.is_wallshot,
                    is_knife_kill: pending_last_kill.is_knife_kill,
                    is_grenade_kill: pending_last_kill.is_grenade_kill,
                    is_first_kill: false,
                    is_last_kill: true,
                    is_assist: false,
                    // Only CF upgrades a single headshot to the gold main effect.
                    play_main_animation: crossfire_mode_active
                        && pending_last_kill.kill_count == 1 && pending_last_kill.is_headshot,
                    animation_key: None,
                    event_kind: Some("kill_confirmation".to_string()),
                    weapon_badge_key: pending_last_kill.weapon_badge_key.clone(),
                    weapon_name: pending_last_kill.weapon_name.clone(),
                    money_reward: pending_last_kill.money_reward,
                    round_number: current_round,
                    money_epoch: current_money_epoch,
                    player_name: player_name.clone(),
                    target_name: pending_last_kill.target_name.clone().or_else(|| target_name.clone()),
                    steamid: steamid.to_string(),
                });
                debug!(
                    "player: {}, resolved delayed final kill for round kill {}",
                    ply.name.as_deref().unwrap_or(""),
                    pending_last_kill.kill_count
                );

                let is_csol_preset = {
                    let preset = app_state.preset.read().await;
                    preset.preset_name.eq_ignore_ascii_case("csol4")
                        || preset
                            .manifest
                            .as_ref()
                            .and_then(|manifest| manifest.game_style.as_deref())
                            .map(|style| style.eq_ignore_ascii_case("csol"))
                            .unwrap_or(false)
                };
                let should_play_delayed_last_audio = if is_csol_preset {
                    app_state
                        .csol_last_kill_special_audio
                        .load(Ordering::Relaxed)
                } else {
                    crossfire_mode_active
                        && !pending_last_kill.is_headshot
                        && !pending_last_kill.is_knife_kill
                        && !pending_last_kill.is_grenade_kill
                        && app_state
                            .crossfire_last_kill_special_audio
                            .load(Ordering::Relaxed)
                };
                if should_play_delayed_last_audio {
                    let app_state_clone = app_state.clone();
                    let kill_count = pending_last_kill.kill_count;
                    tokio::spawn(async move {
                        let result = play_audio(
                            app_state_clone,
                            kill_count,
                            pending_last_kill.is_headshot,
                            false,
                            pending_last_kill.is_knife_kill,
                            pending_last_kill.is_grenade_kill,
                            true,
                            false,
                            0,
                            Some("kill_confirmation".to_string()),
                            EventChannel::Combat,
                            false,
                        )
                        .await;

                        if let Err(e) = result {
                            error!("Failed to play audio: {}", e);
                        }
                    });
                }
            }
        }

        if delayed_last_kill_decision != DelayedLastKillDecision::Wait
            || !pending_last_kill_is_confirmable
        {
            pending_last_kill_for_next = None;
        }
    }
    if can_emit_assist {
        assist_event_to_send = Some(KillEvent {
            event_channel: EventChannel::Combat,
            kill_count: 0,
            is_headshot: false,
            is_wallshot: false,
            is_knife_kill: false,
            is_grenade_kill: false,
            is_first_kill: false,
            is_last_kill: false,
            is_assist: true,
            play_main_animation: false,
            animation_key: Some("assist".to_string()),
            event_kind: Some("assist".to_string()),
            weapon_badge_key: None,
            weapon_name: current_weapon_context
                .as_ref()
                .filter(|_| !settled_assist)
                .map(|weapon| weapon.name.clone()),
            money_reward: 0,
            round_number: if settled_assist { assist_at_death.as_ref().map_or(current_round, |d| d.round) } else { current_round },
            money_epoch: current_money_epoch,
            player_name: player_name.clone(),
            target_name: if settled_assist { None } else { target_name.clone() },
            steamid: steamid.to_string(),
        });
    }

    // A dead player's feed can skip Over altogether. Require one completed
    // round and exactly one point on the same scoreboard, never a demo seek.
    let recovered = tracked_player.map_score.as_ref().and_then(|(_, ct, t)| {
        if !same_mode || !same_map || tracked_player.last_demo || spectarget.is_some()
            || !was_initialized || previous_round_phase != Some(TrackedRoundPhase::Live)
            || !(freeze_phase_started || (phase_transition_to_over && observed_player_changed))
            || previous_round.checked_add(1) != Some(current_round)
            || tracked_player.last_ct != player_team.map(|team| matches!(team, TeamClass::CT))
            || !matches!(current_mode, gsi_cs2::map::Mode::Competitive | gsi_cs2::map::Mode::Wingman)
            || !matches!(map_data.phase, gsi_cs2::map::RoundPhase::Live | gsi_cs2::map::RoundPhase::GameOver)
            || !tracked_player.live_frame.is_some_and(|at| now.saturating_duration_since(at) <= Duration::from_secs(65))
        { return None; }
        let winner = match (map_data.team_ct.score.checked_sub(*ct)?, map_data.team_t.score.checked_sub(*t)?) {
            (1, 0) => TeamClass::CT,
            (0, 1) => TeamClass::T,
            _ => return None,
        };
        if round.and_then(|r| r.win_team.as_ref()).is_some_and(|w| !same_team(w, &winner)) { return None; }
        // A CT win after a confirmed plant implies defuse. A T win by
        // elimination does not imply that the planted bomb exploded.
        let bomb = if matches!(winner, TeamClass::CT) && previous_round_bomb_state.as_deref() == Some("planted") {
            Some(BombState::Defused)
        } else { round.and_then(|r|r.bomb.clone()) };
        Some(gsi_cs2::round::Round { phase: RoundPhase::Over, win_team: Some(winner), bomb })
    });
    if (is_initialized && phase_transition_to_over) || recovered.is_some() {
        let round = recovered.as_ref().or(round);
        if let (Some(round_data), Some(player_team), Some(win_team)) = (
            round,
            player_team,
            round.and_then(|value| value.win_team.as_ref()),
        ) {
            let did_win = same_team(player_team, win_team);
            let base_rule_money_reward = if did_win {
                money_rules::round_win_bonus_for(
                    win_team,
                    round_data.bomb.as_ref(),
                    current_mode,
                    &map_data.name,
                    latest_round_outcome,
                    economy_version,
                )
            } else {
                let team_info = team_info_for(player_team, &map_data.team_ct, &map_data.team_t);
                // The over packet can already contain NEXT round's loss level.
                let level = tracked_player.live_loss_level
                    .filter(|(ct, _)| matches!(current_mode, gsi_cs2::map::Mode::Competitive)
                        && *ct == matches!(player_team, TeamClass::CT))
                    .map(|(_, level)| level).unwrap_or(team_info.consecutive_round_losses);
                // Both engines can omit round_wins. On a defusal map a
                // surviving T losing to CT without a plant implies timeout.
                // Never infer this from an unchanged wallet alone.
                let timeout = phase_transition_to_over && !observed_player_changed
                    && matches!(player_team, TeamClass::T) && map_data.name.starts_with("de_")
                    && matches!(current_mode, gsi_cs2::map::Mode::Competitive | gsi_cs2::map::Mode::Wingman)
                    && previous_player_health > 0 && ply_state.health > 0 && !death_reset
                    && latest_round_outcome.is_none() && previous_round_bomb_state.is_none()
                    && current_round_bomb_state.is_none() && previous_player_money == Some(current_player_money)
                    && !demo && same_map && same_mode && matches!(win_team, TeamClass::CT)
                    && (legacy_game && spectarget.is_none() && !legacy_dead_teammate_view
                        || !legacy_game && explicit_local && !local_takeover)
                            && !matches!(previous_bomb_state.as_deref(), Some("planted" | "defusing" | "defused"))
                            && !matches!(current_bomb_state.as_deref(), Some("planted" | "defusing" | "defused"));
                money_rules::loss_bonus_for(
                    level,
                    current_mode,
                    player_team,
                    round_data.bomb.as_ref(),
                    if timeout { Some("ct_win_time") } else { latest_round_outcome },
                    economy_version, ply_state.health > 0,
                )
            };
            let known_eliminated_terrorists = if matches!(player_team, TeamClass::CT) {
                observed_eliminated_terrorists.max(ply_state.round_kills)
            } else {
                0
            };
            let known_ct_elimination_reward = money_rules::ct_elimination_team_reward_for(
                known_eliminated_terrorists,
                current_mode,
                economy_version,
            );
            let rule_money_reward =
                base_rule_money_reward.saturating_add(known_ct_elimination_reward);
            let maximum_ct_elimination_reward = money_rules::ct_elimination_team_reward_for(
                u16::MAX,
                current_mode,
                economy_version,
            );
            let possible_unobserved_ct_elimination_reward =
                maximum_ct_elimination_reward.saturating_sub(known_ct_elimination_reward);
            let already_assigned_money = kill_event_to_send
                .as_ref()
                .or(badge_only_event_to_send.as_ref())
                .map(|event| event.money_reward)
                .unwrap_or(0)
                .saturating_add(
                    bomb_objective_event_to_send
                        .as_ref()
                        .map(|event| event.money_reward)
                        .unwrap_or(0),
                );
            let mut money_reward = match money_reward_mode {
                MoneyRewardMode::Delta => money_delta::round_reward(
                    previous_player_money_for_delta,
                    current_player_money,
                    rule_money_reward,
                    already_assigned_money,
                    money_rules::short_handed_bonus_for(current_mode, economy_version),
                    possible_unobserved_ct_elimination_reward,
                ),
                MoneyRewardMode::Rules => rule_money_reward,
            };
            if did_win && ct_bonus_scope && phase_transition_to_over
                && known_ct_elimination_reward < maximum_ct_elimination_reward
                && let Some(paid) = cash_gain.and_then(|gain| gain.checked_sub(
                    u32::from(base_rule_money_reward) + u32::from(already_assigned_money)))
            {
                // A complete, unsplit credit is also evidence in Rules mode.
                // Only arm a later adjustment for an exact base-only credit.
                if paid == 0 {
                    ct_bonus_pending = Some((now, known_ct_elimination_reward));
                } else if paid <= u32::from(maximum_ct_elimination_reward) && paid % 50 == 0 {
                    money_reward = money_reward.max(base_rule_money_reward + paid as u16);
                }
            }
            round_bonus_event_to_send = Some(KillEvent {
                event_channel: EventChannel::Economy,
                kill_count: 0,
                is_headshot: false,
                is_wallshot: false,
                is_knife_kill: false,
                is_grenade_kill: false,
                is_first_kill: false,
                is_last_kill: false,
                is_assist: false,
                play_main_animation: false,
                animation_key: Some(if did_win {
                    "round_win".to_string()
                } else {
                    "round_loss".to_string()
                }),
                event_kind: Some(if did_win {
                    "round_win".to_string()
                } else {
                    "round_loss".to_string()
                }),
                weapon_badge_key: None,
                weapon_name: None,
                money_reward,
                round_number: current_round,
                money_epoch: current_money_epoch,
                player_name: player_name.clone(),
                target_name: None,
                steamid: steamid.to_string(),
            });
        }
    }

    if is_initialized
        && !can_emit_kill
        && !can_emit_assist
        && money_rules::is_hostage_map(&map_data.name)
        && matches!(
            current_round_phase,
            Some(TrackedRoundPhase::Live | TrackedRoundPhase::Over)
        )
    {
        let already_assigned_money = kill_event_to_send
            .as_ref()
            .map(|event| event.money_reward)
            .unwrap_or(0)
            .saturating_add(
                bomb_objective_event_to_send
                    .as_ref()
                    .map(|event| event.money_reward)
                    .unwrap_or(0),
            )
            .saturating_add(
                round_bonus_event_to_send
                    .as_ref()
                    .map(|event| event.money_reward)
                    .unwrap_or(0),
            );

        if let Some(money_reward) = money_delta::unassigned_objective_reward(
            previous_player_money_for_delta,
            current_player_money,
            already_assigned_money,
        ) {
            if let Some(event_kind) = money_rules::hostage_objective_kind_for(
                money_reward,
                current_mode,
                is_hostage_rescue_round,
                economy_version,
            ) {
                hostage_objective_event_to_send = Some(KillEvent {
                    event_channel: EventChannel::Economy,
                    kill_count: 0,
                    is_headshot: false,
                    is_wallshot: false,
                    is_knife_kill: false,
                    is_grenade_kill: false,
                    is_first_kill: false,
                    is_last_kill: false,
                    is_assist: false,
                    play_main_animation: false,
                    animation_key: Some(event_kind.to_string()),
                    event_kind: Some(event_kind.to_string()),
                    weapon_badge_key: None,
                    weapon_name: None,
                    money_reward,
                    round_number: current_round,
                    money_epoch: current_money_epoch,
                    player_name: player_name.clone(),
                    target_name: None,
                    steamid: steamid.to_string(),
                });
            }
        }
    }

    if should_emit_player_death(is_initialized, death_reset, observed_player_is_local) {
        death_event_to_send = Some(KillEvent {
            event_channel: EventChannel::Combat,
            kill_count: 0,
            is_headshot: false,
            is_wallshot: false,
            is_knife_kill: false,
            is_grenade_kill: false,
            is_first_kill: false,
            is_last_kill: false,
            is_assist: false,
            play_main_animation: false,
            animation_key: None,
            event_kind: Some("player_death".to_string()),
            weapon_badge_key: None,
            weapon_name: None,
            money_reward: 0,
            round_number: current_round,
            money_epoch: current_money_epoch,
            player_name: player_name.clone(),
            target_name: None,
            steamid: steamid.to_string(),
        });
    }

    if !can_emit_kill {
        pending_last_kill_for_next =
            advance_pending_last_kill_frame(pending_last_kill_for_next);
    }

    (
        pending_last_kill_for_next,
        kill_event_to_send,
        badge_only_event_to_send,
        death_event_to_send,
        assist_event_to_send,
        bomb_objective_event_to_send,
        hostage_objective_event_to_send,
        round_bonus_event_to_send,
    )
}
