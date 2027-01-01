pub(crate) fn objective_event(event_kind: &str, steamid: String, player_name: String,
    current_mode: &gsi_cs2::map::Mode, economy_version: money_rules::EconomyVersion,
    current_round: u8, current_money_epoch: u32) -> KillEvent {
    KillEvent {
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
        money_reward: money_rules::bomb_objective_reward_for(
            current_mode,
            economy_version,
        ),
        round_number: current_round,
        money_epoch: current_money_epoch,
        player_name,
        target_name: None,
        steamid,
    }
}

pub(crate) async fn publish_objective(app_state: &Arc<AppState>, bomb_objective_event: KillEvent) {
    service_log(&format!("objective: {:?} round={}", bomb_objective_event.event_kind, bomb_objective_event.round_number));
    let audio_event = bomb_objective_event.clone();
    app_state.events.publish(bomb_objective_event).await;
    let app_state_clone = app_state.clone();
    tokio::spawn(async move {
        let result = play_audio(
            app_state_clone,
            audio_event.kill_count,
            audio_event.is_headshot,
            audio_event.is_first_kill,
            audio_event.is_knife_kill,
            audio_event.is_grenade_kill,
            audio_event.is_last_kill,
            audio_event.is_assist,
            audio_event.money_reward,
            audio_event.event_kind.clone(),
            audio_event.event_channel,
            audio_event.play_main_animation,
        )
        .await;

        if let Err(e) = result {
            error!("Failed to play bomb objective audio: {}", e);
        }
    });
}

pub(crate) const FINAL_FRAME_GRACE: Duration = Duration::from_millis(150);

enum KillLogMatch {
    Weapon(crate::infrastructure::cs2_local_bridge::MatchedWeapon),
    Forwarded { streak: u16, last: Option<Instant> },
    Missing,
}

async fn wait_for_kill_log(
    app: &AppState,
    game: GsiGameVersion,
    id: &str,
    count: u16,
    added_heads: u64,
    unconfirmed: u16,
    paired: bool,
    now: Instant,
) -> KillLogMatch {
    let headshot = added_heads != 0;
    let single = unconfirmed == 1;
    let legacy = game == GsiGameVersion::CsgoLegacy;
    let burst = unconfirmed > 1;
    let activity = if legacy {
        &app.last_legacy_bridge_activity_unix_ms
    } else {
        &app.last_cs2_local_bridge_activity_unix_ms
    };
    let last = activity.load(Ordering::Relaxed);
    let age = unix_time_ms().checked_sub(last).unwrap_or(u64::MAX);
    // A quiet feed may use one bounded poll only after a real match.
    // Discovery of an old log file alone must not slow pure GSI.
    let quiet = age >= 30_000;
    // A quiet Legacy match can span two full rounds between AWP bursts.
    // Extend only the one-shot poll for an already verified live session.
    let max_age = if legacy && paired && burst { 300_000 } else { 120_000 };
    if last == 0 || age > max_age || (quiet && !((single || burst) && paired)) {
        return KillLogMatch::Missing;
    }
    let deadline = tokio::time::Instant::now() + Duration::from_millis(65);
    loop {
        let mut state = app.mutable.write().await;
        // A pending forward may arrive during this poll. A grouped grenade
        // update is covered only when every victim has a corresponding log.
        let delta = count.saturating_sub(state.active_player.ply_kills);
        if legacy && delta > 0 && state.legacy_pov.scope.as_ref().is_some_and(|scope|
            crate::infrastructure::legacy_bridge::matching_kills(
                &state, scope, now, count, added_heads) == delta)
        {
            return KillLogMatch::Forwarded {
                streak: state.active_player.crossfire_streak_kills,
                last: state.active_player.last_crossfire_kill_at,
            };
        }
        let evidence = if legacy { &mut state.legacy_pov.evidence } else { &mut state.local_evidence };
        let t = tokio::time::Instant::now();
        // Do not consume the last ordinal while earlier rows of the same
        // burst may still be arriving. Fall back to normal weapon-only
        // matching for unverified merged increments, including CS2 logs.
        if burst && let Some(hint) = evidence.take_verified_burst(
            id, count.saturating_sub(unconfirmed), count, added_heads,
        ) {
            return KillLogMatch::Weapon(hint);
        }
        if (!burst || !legacy || t >= deadline)
            && let Some(mut hint) = evidence.take_for_snapshot(id, count, headshot, !quiet && t >= deadline)
        {
            hint.wallshot &= single;
            // Only a single increment can be verified by one row. For a
            // burst, only take_verified_burst above verifies the entire delta.
            hint.exact_ordinal &= single;
            return KillLogMatch::Weapon(hint);
        }
        if t >= deadline { return KillLogMatch::Missing; }
        drop(state);
        tokio::time::sleep_until(deadline.min(t + Duration::from_millis(8))).await;
    }
}

pub async fn update(
    State(app_state): State<Arc<AppState>>,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let gsi_start = Instant::now();
    let configured_gsi_game_version =
        GsiGameVersion::from_u8(app_state.gsi_game_version.load(Ordering::Relaxed));
    let (data, gsi_game_version, roster, total_round_kills) =
        match parse_gsi_frame(&body, configured_gsi_game_version) {
        Ok(parsed) => parsed,
        Err(error) => {
            let errors = app_state.gsi_parse_errors.fetch_add(1, Ordering::Relaxed) + 1;
            app_state
                .last_gsi_parse_error_unix_ms
                .store(unix_time_ms(), Ordering::Relaxed);
            // Rejections only reach tracing/stdout, which a windowed service
            // discards; surface them in service.log so a wrong token or game
            // version is visible in a submitted log. Throttle to first few +
            // every 100th so a persistently broken feed cannot flood the file.
            if errors <= 3 || errors % 100 == 0 {
                let posts = app_state.gsi_posts.load(Ordering::Relaxed);
                service_log(&format!(
                    "GSI payload rejected: {error} (posts={posts}, errors={errors})"
                ));
            }
            warn!("failed to parse GSI payload: {error}");
            let status = if matches!(&error, GsiBodyError::Unauthorized) {
                StatusCode::UNAUTHORIZED
            } else {
                StatusCode::BAD_REQUEST
            };
            return Ok(status);
        }
    };
    let economy_version = money_rules::EconomyVersion::from_legacy(matches!(
        gsi_game_version,
        GsiGameVersion::CsgoLegacy
    ));
    let observed_eliminated_terrorists = data
        .allplayers
        .values()
        .filter(|player| {
            matches!(player.team, Some(TeamClass::T))
                && player.state.as_ref().is_some_and(|state| state.health == 0)
        })
        .count()
        .min(u16::MAX as usize) as u16;

    // Only count posts the service could authenticate and decode. A wrong GSI
    // token still sends a payload every ~100ms; counting it would light up the
    // "receiving" indicator while zero kills are processed.
    let posts = app_state.gsi_posts.fetch_add(1, Ordering::Relaxed) + 1;
    let received_ms = unix_time_ms();
    let previous_ms = app_state.last_gsi_post_unix_ms.swap(received_ms, Ordering::Relaxed);
    if posts % 100 == 0 {
        let errors = app_state.gsi_parse_errors.load(Ordering::Relaxed);
        service_log(&format!(
            "GSI receiving: posts={posts}, parse_errors={errors}"
        ));
    }

    let map = data.map.as_ref();
    let player_data = data.player.as_ref();
    let round = data.round.as_ref();

    if map.is_none() || player_data.is_none() {
        warn!("map or player data is missing");
        return Ok(StatusCode::OK);
    }

    if let Some(whitelist) = &app_state.args.steamid {
        let steamid = data
            .provider
            .as_ref()
            .map(|provider| provider.steam_id.as_str())
            .or_else(|| {
                player_data
                    .as_ref()
                    .and_then(|player| player.steam_id.as_deref())
            })
            .unwrap_or("");
        if steamid != whitelist {
            return Ok(StatusCode::OK);
        }
    }

    let ply = player_data.unwrap();
    let Some(ply_state) = ply.state.as_ref() else {
        warn!("player state is missing");
        return Ok(StatusCode::OK);
    };
    let now = Instant::now();
    #[cfg(test)]
    let now = crate::diagnostics::FRAME_TIME.with(|clock| clock.get()).unwrap_or(now);
    let map_data = map.unwrap();
    let current_round = map_data.round;
    let current_mode = &map_data.mode;
    let current_player_money = ply_state.money;
    let current_bomb_state = data
        .bomb
        .as_ref()
        .map(|bomb| bomb.state.trim().to_ascii_lowercase());
    let current_bomb_player = data
        .bomb
        .as_ref()
        .and_then(|bomb| bomb.player.as_deref())
        .map(str::to_string);
    let mut current_round_bomb_state = round
        .and_then(|value| value.bomb.as_ref())
        .map(|bomb| match bomb {
            BombState::Planted => "planted",
            BombState::Defused => "defused",
            BombState::Exploded => "exploded",
        })
        .map(str::to_string)
        .or_else(|| match current_bomb_state.as_deref() {
            Some("planted" | "defusing") => Some("planted".to_string()),
            Some("defused" | "exploded") => current_bomb_state.clone(),
            _ => None,
        });
    let current_round_phase = round
        .map(|value| map_round_phase(&value.phase))
        .or_else(|| infer_round_phase_from_kills(ply_state.round_kills));

    let current_active_weapon = ply
        .weapons
        .iter()
        .find(|(_, weapon)| matches!(weapon.state, WeaponState::Active));
    let current_weapon_context = current_active_weapon.map(|(inventory_key, weapon)| WeaponKillContext {
        inventory_key: inventory_key.clone(),
        is_knife: is_knife_weapon(weapon.r#type.as_ref(), &weapon.name),
        badge_key: weapon
            .r#type
            .clone()
            .and_then(map_weapon_badge_key)
            .map(str::to_string),
        name: map_weapon_name(&weapon.name).to_string(),
        money_reward: money_rules::weapon_kill_reward_for(
            &weapon.name,
            current_mode,
            economy_version,
        ),
    });
    let current_weapon_ammo = ply
        .weapons
        .iter()
        .map(|(inventory_key, weapon)| (inventory_key.clone(), weapon.ammo_clip))
        .collect::<HashMap<_, _>>();
    let current_weapons = ply
        .weapons
        .iter()
        .map(|(key, w)| (key.clone(), (w.name.clone(), inventory_ammo(w))))
        .collect::<HashMap<_, _>>();

    let player_name = ply.name.as_deref().unwrap_or("").to_string();
    let spectarget = ply.spectarget.as_deref().filter(|value| !value.is_empty());
    let player_steamid = ply.steam_id.as_deref().filter(|value| !value.is_empty());
    let provider_steamid = data
        .provider
        .as_ref()
        .map(|provider| provider.steam_id.as_str())
        .filter(|value| !value.is_empty());
    let steamid =
        resolve_observed_player_id(spectarget, player_steamid, provider_steamid, &player_name);
    let observed_player_is_local =
        is_local_observed_player(spectarget, player_steamid, provider_steamid);
    let observed_feed_is_replay = !observed_player_is_local
        && ply.state.is_some()
        && spectarget.is_some();

    // Serialize snapshots while the log watcher (not the GSI handler) catches up.
    let _order = app_state.gsi_order.lock().await;
    crate::diagnostics::input(&data, gsi_game_version);
    if app_state.mutable.read().await.pending_ct_credit.is_some() {
        let same_actor = gsi_game_version == GsiGameVersion::CsgoLegacy
            && observed_player_is_local && data.allplayers.is_empty()
            && matches!(ply.team.as_ref(), Some(TeamClass::CT));
        let bomb = current_bomb_state.as_deref().or(current_round_bomb_state.as_deref());
        let mut state = app_state.mutable.write().await;
        let p = &state.active_player;
        let same_round = same_actor && state.active_observed_player_id.as_deref() == Some(&steamid)
            && p.map_score.as_ref().is_some_and(|(name, _, _)| name == &map_data.name);
        let exploded = same_round && bomb == Some("exploded")
            && matches!(current_round.checked_sub(p.current_round), Some(0..=1));
        let live = same_round && current_round == p.current_round
            && current_round_phase == Some(TrackedRoundPhase::Live) && bomb == Some("planted");
        let changed = p.last_player_money != Some(current_player_money);
        let due = state.pending_ct_credit.as_ref().is_some_and(|c| c.due(now));
        if !live || changed || due {
            let credit = state.pending_ct_credit.take().unwrap();
            if exploded || live {
                drop(state);
                credit.publish(&app_state).await;
            } else {
                credit.cancel(&mut state.active_player);
            }
        }
    }
    let binding = app_state.mutable.read().await;
    let tracked_player = binding.active_player.clone();
    let demo = spectarget.is_some() && !data.allplayers.is_empty();
    let match_kills = ply.match_stats.as_ref().map(|s| s.kills);
    let same_map = tracked_player.map_score.as_ref().is_some_and(|(name, _, _)| name == &map_data.name)
        && binding.last_effective_gsi_game_version == Some(gsi_game_version);
    let same_target = binding.active_observed_player_id.as_deref() == Some(&steamid);
    // Demo playback may be following the recording owner's own POV.
    // A demo can omit allplayers mid-playback. A backwards round in the
    // same spectator feed is a baseline, not a new round_kills delta.
    let seek_back = (demo || (spectarget.is_some() && tracked_player.last_demo)) && same_map && (current_round < tracked_player.current_round
        || (same_target && current_round == tracked_player.current_round
            && match_kills.zip(tracked_player.match_kills).is_some_and(|(n, old)| n < old)));
    let observed_player_changed = seek_back || has_observed_player_changed(
        binding.active_observed_player_id.as_deref(),
        &steamid,
    ) || has_gsi_game_version_changed(
        binding.last_effective_gsi_game_version,
        gsi_game_version,
    );
    let current_kills = ply_state.round_kills;
    let original_kills = tracked_player.ply_kills;
    let current_hs_kills = ply_state.round_killhs;
    let origin_hs_kills = tracked_player.ply_hs_kills;
    let current_assists = ply
        .match_stats
        .as_ref()
        .map(|stats| stats.assists)
        .unwrap_or(0);
    let original_assists = tracked_player.ply_assists;
    let assist_at_death = binding.assist_at_death.clone();
    let original_deaths = tracked_player.ply_deaths;
    let current_deaths = resolve_player_death_count(
        ply.match_stats.as_ref().map(|stats| stats.deaths),
        original_deaths,
    );
    let previous_player_health = tracked_player.last_player_health;
    let objective_stats = ply.match_stats.as_ref().map(|s| (s.score, s.mvps));
    let same_mode = binding.last_game_mode.as_ref().is_some_and(|mode|
        std::mem::discriminant(mode) == std::mem::discriminant(current_mode));
    let legacy_mode = gsi_game_version == GsiGameVersion::CsgoLegacy
        && matches!(current_mode, gsi_cs2::map::Mode::Competitive | gsi_cs2::map::Mode::Wingman);
    let legacy_death = binding.local_evidence.legacy_dead_pov.as_ref()
        .filter(|death| legacy_mode && same_mode && observed_player_is_local
            && death.player == steamid && death.map == map_data.name
            && death.round == tracked_player.current_round
            && ply.team.as_ref().is_some_and(|t| death.ct == matches!(t, TeamClass::CT)));
    // A live teammate's inventory balance carrying over to our own ID is
    // stronger evidence than a same-round respawn. The hop is baseline only.
    let explicit_local = spectarget.is_none() && provider_steamid == Some(steamid.as_str())
        && player_steamid == provider_steamid && steamid != "0";
    let round_match = matches!(current_mode, gsi_cs2::map::Mode::Competitive | gsi_cs2::map::Mode::Wingman)
        && matches!(map_data.phase, gsi_cs2::map::RoundPhase::Live) && spectarget.is_none();
    let transfer = legacy_death.is_some_and(|d| observed_player_changed && !binding.local_pov
        && !binding.replay_pov && explicit_local && previous_player_health > 0 && ply_state.health > 0
        && binding.legacy_pov.team == (if d.ct { 3 } else { 2 })
        && tracked_player.last_player_money == Some(current_player_money));
    let verified_transfer = legacy_death.is_some_and(|d| d.transferred) && explicit_local;
    let after_plant_transfer = verified_transfer && legacy_death.is_some_and(|d| d.after_plant);
    let from_ct_teammate = observed_player_changed && !binding.local_pov && !binding.replay_pov
        && binding.legacy_pov.team == 3 && previous_player_health > 0 && ply_state.health > 0
        && tracked_player.last_player_money == Some(current_player_money);
    let legacy_takeover = legacy_death.is_some_and(|d| !d.freeze || verified_transfer);
    // When a dead T is watching a surviving teammate, the observer's
    // wallet is not evidence about the dead player's timeout compensation.
    let legacy_dead_teammate_view = legacy_mode && !observed_player_is_local
        && binding.local_evidence.legacy_dead_pov.as_ref().is_some_and(|d|
            !d.ct && !d.transferred && provider_steamid == Some(d.player.as_str())
            && d.map == map_data.name && d.round == tracked_player.current_round);
    let was_initialized = tracked_player.initialized;
    // A POV switch is always a baseline, even when restoring a displayed streak.
    let is_initialized = was_initialized && !observed_player_changed;
    let previous_round = tracked_player.current_round;
    let previous_round_phase = tracked_player.last_round_phase;
    let had_first_kill_in_round = tracked_player.has_first_kill_in_round
        && binding.last_effective_gsi_game_version == Some(gsi_game_version);
    let pending_last_kill = tracked_player.pending_last_kill.clone();
    let previous_active_weapon = tracked_player.last_active_weapon.clone();
    let previous_weapon_ammo = tracked_player.last_weapon_ammo.clone();
    let previous_weapons = tracked_player.last_weapons.clone();
    let previous_active_grenade = tracked_player.active_grenade.clone();
    let previous_player_money = tracked_player.last_player_money;
    let local_takeover = observed_player_is_local && binding.local_evidence.dead_pov.as_ref()
        .is_some_and(|(id, map)| id == &steamid && map == &map_data.name);
    let previous_money_epoch = tracked_player.money_epoch;
    let previous_bomb_state = binding.last_bomb_state.clone();
    let previous_bomb_player = binding.last_bomb_player.clone();
    let previous_round_bomb_state = binding.last_round_bomb_state.clone();
    let pending_owner = binding.legacy_plant_owner.clone();
    let planter = binding.local_evidence.legacy_planter.clone().filter(|(id, at)|
        legacy_mode && same_mode && same_map && !seek_back && round_match
        && current_round == previous_round && provider_steamid == Some(id.as_str())
        && data.allplayers.is_empty() && current_round_phase == Some(TrackedRoundPhase::Live)
        && current_round_bomb_state.as_deref() == Some("planted")
        && now.saturating_duration_since(*at) < Duration::from_secs(25));
    // After a paid defuse the map can advance one frame before the next
    // shot. Do not let this short continuation authorize *any* other credits.
    let defused_ct = binding.local_evidence.legacy_defused.clone().filter(|(id, at)|
        legacy_mode && same_map && same_mode && explicit_local && id == &steamid
        && same_target && !seek_back && data.allplayers.is_empty()
        && matches!(ply.team.as_ref(), Some(TeamClass::CT))
        && current_round_phase == Some(TrackedRoundPhase::Over)
        && previous_round_phase == current_round_phase && current_round_bomb_state.as_deref() == Some("defused")
        && current_round.checked_sub(previous_round).is_some_and(|d| d <= 1)
        && previous_player_health > 0 && ply_state.health > 0 && current_deaths == original_deaths
        && now.saturating_duration_since(*at) < Duration::from_secs(7));
    let controlled_finish = gsi_game_version == GsiGameVersion::Cs2 && same_map && same_mode
        && explicit_local && same_target && current_round_phase == Some(TrackedRoundPhase::Over)
        && (local_takeover || binding.local_evidence.controlled_finish);
    // In demos the actor disappears on completion, before round.bomb catches up.
    // Use the actual completion edge and latch it until the round changes.
    if current_round_bomb_state.as_deref() == Some("planted")
        && previous_round_bomb_state.as_deref().is_some_and(|v| v == "planted" || v == "defused")
        && current_bomb_state.as_deref() == Some("defused") && !seek_back
    {
        current_round_bomb_state = Some("defused".into());
    }
    let can_resume = same_map && same_mode && !seek_back && previous_round == current_round
        && previous_round_phase == Some(TrackedRoundPhase::Live)
        && current_round_phase == Some(TrackedRoundPhase::Live)
        && steamid != "0" && !steamid.is_empty() && player_steamid.is_some();
    let resume = binding.viewpoints.get(&steamid).copied().filter(|p| can_resume
        && p.deaths == current_deaths && p.kills == current_kills && ply_state.health > 0);
    let previous_crossfire_streak_kills = tracked_player.crossfire_streak_kills;
    let previous_crossfire_kill_at = tracked_player.last_crossfire_kill_at;
    let player_team = ply.team.as_ref();
    let phase_transition_to_over = previous_round_phase == Some(TrackedRoundPhase::Live)
        && current_round_phase == Some(TrackedRoundPhase::Over);
    // CS2 can publish Over before map.round. Accept only one increment
    // witnessed from Live, while the same POV and life are uninterrupted.
    // Never let an arbitrary Over -> Over seek inherit the previous streak.
    let continuous_finish = (legacy_mode || gsi_game_version == GsiGameVersion::Cs2)
        && matches!(current_mode, gsi_cs2::map::Mode::Competitive | gsi_cs2::map::Mode::Wingman)
        && current_round_phase == Some(TrackedRoundPhase::Over)
        && same_map && same_mode && is_initialized && same_target
        && tracked_player.last_ct == player_team.map(|t| matches!(t, TeamClass::CT))
        && tracked_player.last_demo == (demo || spectarget.is_some())
        && previous_player_health > 0 && ply_state.health > 0 && original_deaths == current_deaths
        && current_kills >= original_kills
        && !match_kills.zip(tracked_player.match_kills).is_some_and(|(n, old)| n < old)
        && (phase_transition_to_over || (previous_round_phase == Some(TrackedRoundPhase::Over)
            && tracked_player.awaiting_finished_round_number));
    let delayed_round_number = continuous_finish && !phase_transition_to_over
        && previous_round.checked_add(1) == Some(current_round);
    // A winning kill can arrive with the incremented completed-round counter.
    let target_round = if delayed_round_number
        || (phase_transition_to_over && previous_round.checked_add(1) == Some(current_round)) {
        previous_round
    } else {
        current_round
    };
    let scope = targets::Scope::new(gsi_game_version, &map_data.name, &steamid, player_team, target_round);
    let legacy_pending = crate::infrastructure::legacy_bridge::matching_kills(
        &binding, &scope, now, current_kills, current_hs_kills.saturating_sub(origin_hs_kills),
    );
    let legacy_scope_matches = binding.legacy_pov.scope.as_ref() == Some(&scope);
    // Only the right to poll may survive a Legacy round change. Never pass
    // the previous round's weapon, victim, headshot or penetration evidence.
    let live_provider = provider_steamid.filter(|id| {
        gsi_game_version == GsiGameVersion::CsgoLegacy && *id != "0"
            && app_state.legacy_bridge_connected.load(Ordering::Relaxed)
    });
    let paired_log = binding.paired_log_scope.as_ref().is_some_and(|pair| {
        if gsi_game_version != GsiGameVersion::CsgoLegacy { return pair.scope == scope; }
        // A player can spectate a kill, switch back, then play a whole round
        // without a kill. Require continuous GSI and a verified live feed.
        // reset_bridge/legacy_scope_matches still gate the actual lookup.
        let continuous = if let Some(provider) = pair.legacy_provider.as_deref() {
            live_provider == Some(provider) && was_initialized
                && matches!(current_round.checked_sub(previous_round), Some(0..=1))
                && scope.same_legacy_session(&pair.scope)
        } else {
            !observed_player_changed && (pair.scope == scope || scope.follows_legacy_round(&pair.scope))
        };
        received_ms.saturating_sub(previous_ms) <= 20_000
            && now.saturating_duration_since(pair.at) <= Duration::from_secs(
                if live_provider.is_some() && pair.legacy_provider.is_some() { 300 } else { 120 })
            && !observed_feed_is_replay && continuous
    });
    drop(binding);

    let money_reward_mode =
        MoneyRewardMode::from_u8(app_state.money_reward_mode.load(Ordering::Relaxed));
    let crossfire_streak_mode =
        CrossfireStreakMode::from_u8(app_state.crossfire_streak_mode.load(Ordering::Relaxed));
    let crossfire_streak_window_ms = app_state.crossfire_streak_window_ms.load(Ordering::Relaxed);
    let crossfire_mode_active = app_state.crossfire_mode_active.load(Ordering::Relaxed);
    let shared_streak_mode =
        CrossfireStreakMode::from_u8(app_state.shared_streak_mode.load(Ordering::Relaxed));
    let shared_streak_window_ms = app_state.shared_streak_window_ms.load(Ordering::Relaxed);
    let shared_streak_mode_active = app_state.shared_streak_mode_active.load(Ordering::Relaxed);
    let spectated_kill_effects_enabled = app_state
        .spectated_kill_effects_enabled
        .load(Ordering::Relaxed);
    let replay_effects_enabled = app_state.replay_effects_enabled.load(Ordering::Relaxed);
    let active_streak_mode = if shared_streak_mode_active {
        shared_streak_mode
    } else {
        crossfire_streak_mode
    };
    let active_streak_window_ms = if shared_streak_mode_active {
        shared_streak_window_ms
    } else {
        crossfire_streak_window_ms
    };
    let streak_mode_active = crossfire_mode_active || shared_streak_mode_active;

    let bomb_exploded = round
        .and_then(|round_data| round_data.bomb.as_ref())
        .map(|bomb| matches!(bomb, BombState::Exploded))
        .unwrap_or(false)
        || current_bomb_state.as_deref() == Some("exploded");
    let target_name = opponent_team_display_name(player_team);

    let round_changed = previous_round != current_round;
    let freeze_phase_started = previous_round_phase != Some(TrackedRoundPhase::FreezeTime)
        && current_round_phase == Some(TrackedRoundPhase::FreezeTime);
    let round_started = previous_round_phase == Some(TrackedRoundPhase::FreezeTime)
        && current_round_phase == Some(TrackedRoundPhase::Live);
    let round_reset = round_changed || seek_back
        || matches!(current_round_phase, Some(TrackedRoundPhase::FreezeTime))
        || round_started;
    let bomb_audio_transition = resolve_bomb_audio_transition(
        previous_round_bomb_state.as_deref(),
        current_round_bomb_state.as_deref(),
        freeze_phase_started,
    );
    let latest_round_outcome = map_data
        .round_wins
        .iter()
        .max_by_key(|(round_number, _)| *round_number)
        .map(|(_, outcome)| outcome.as_str());
    let is_hostage_rescue_round =
        latest_round_outcome == Some("ct_win_rescue") && matches!(player_team, Some(TeamClass::CT));
    let death_count_reset = is_initialized && current_deaths > original_deaths;
    let health_death_reset = is_initialized && previous_player_health > 0 && ply_state.health == 0;
    // Legacy can send health=0 and the scoreboard increment in separate posts.
    let same_death = tracked_player.last_death_at.is_some_and(|at|
        now.saturating_duration_since(at) < Duration::from_secs(1))
        && (previous_player_health == 0 || ply_state.health == 0);
    let death_reset = (death_count_reset || health_death_reset) && !same_death;
    let money_scope_reset = round_changed || freeze_phase_started || death_reset;
    let current_money_epoch = if money_scope_reset {
        previous_money_epoch.wrapping_add(1)
    } else {
        previous_money_epoch
    };
    let previous_player_money_for_delta = if money_scope_reset {
        None
    } else {
        previous_player_money
    };
    let can_emit_observed_combat_events = can_read_observed_combat_events_for_feed(
        observed_player_is_local,
        observed_feed_is_replay,
        spectated_kill_effects_enabled,
        replay_effects_enabled,
    );
    let observed_kill_delta = current_kills.saturating_sub(original_kills);
    // The bridge counters belong to the previous POV, not to the whole server.
    // An over frame may already carry the next map round number.
    let reset_bridge = observed_player_changed || freeze_phase_started || round_started
        || (round_changed && !phase_transition_to_over && !delayed_round_number);
    let cs2_local_log_confirmed_delta = if !reset_bridge && observed_player_is_local
        && observed_kill_delta > 0 && gsi_game_version == GsiGameVersion::Cs2 {
        app_state.mutable.write().await.local_evidence.match_gsi(
            now, &scope, original_kills, current_kills, current_hs_kills.saturating_sub(origin_hs_kills),
        )
    } else { 0 };
    // Each bridge event can account for one GSI increment, never all kills in the window.
    let legacy_confirmed = if !reset_bridge && gsi_game_version == GsiGameVersion::CsgoLegacy {
        observed_kill_delta.min(legacy_pending)
    } else { 0 };
    let respawn = previous_player_health == 0 && ply_state.health > 0;
    let gun_fired = is_initialized && detect_gun_fired(&previous_weapons, &current_weapons);
    let new_thrown_grenade = if is_initialized && !death_reset && !reset_bridge {
        detect_thrown_grenade(&previous_weapons, &current_weapons, now)
    } else {
        None
    };
    let grenade_scope_reset = reset_bridge || respawn;
    // Instant replenishment can hide the inventory delta. Keep switching
    // evidence separate from confirmed throws and discard it after gunfire.
    let switched = previous_active_weapon.as_ref()
        .filter(|old| current_weapon_context.as_ref().is_some_and(|new|
            old.inventory_key != new.inventory_key) || (health_death_reset && current_active_weapon.is_none()))
        .and_then(|old| previous_weapons.get(&old.inventory_key))
        .and_then(|(name, _)| is_harmful_grenade_weapon(name))
        // Death empties the inventory. Only the held explosive is a candidate,
        // not every grenade that happened to be in the player's backpack.
        .filter(|(name, fire)| !death_reset || *fire || *name == "hegrenade")
        .map(|(name, fire)| ActiveGrenadeTracker {
            thrown_at: now, weapon_name: name.into(), is_fire: fire, last_shot: None,
        });
    let track_switch = |fire: bool, previous: Option<ActiveGrenadeTracker>| {
        if grenade_scope_reset || gun_fired || new_thrown_grenade.as_ref().is_some_and(|g| g.is_fire == fire) {
            return None;
        }
        switched.clone().filter(|g| g.is_fire == fire)
            .or_else(|| advance_grenade(previous, false, false, now))
    };
    let mut possible_throw = track_switch(false, tracked_player.possible_throw.clone());
    let mut possible_fire = track_switch(true, tracked_player.possible_fire.clone());

    // A second throw must not erase a still-burning Molotov.
    let (new_fire, new_impact) = match new_thrown_grenade {
        Some(fire) if fire.is_fire => (Some(fire), None),
        impact => (None, impact),
    };
    let current_fire = advance_grenade(
        new_fire.or(tracked_player.active_fire.clone()), gun_fired, grenade_scope_reset, now,
    );
    let mut current_active_grenade = advance_grenade(
        new_impact.or(previous_active_grenade), gun_fired, grenade_scope_reset, now,
    );
    let team_payment = round.and_then(|r| r.win_team.as_ref().map(|team| (r, team)))
        .filter(|(_, team)| phase_transition_to_over && player_team.is_some_and(|p| same_team(p, team)))
        .map(|(r, team)| money_rules::round_win_bonus_for(team, r.bomb.as_ref(),
            current_mode, &map_data.name, latest_round_outcome, economy_version)).unwrap_or(0);
    // Only a previously observed local death in this round permits the fallback.
    // A winning frame may already carry the next round number and the team award.
    let cash_gain = previous_player_money.and_then(|old| current_player_money.checked_sub(old));
    let final_payment = team_payment > 0 && (!round_changed || previous_round.checked_add(1) == Some(current_round))
        && classify_delayed_last_kill(round.and_then(|r| r.bomb.as_ref()),
            current_bomb_state.as_deref(), latest_round_outcome) != DelayedLastKillDecision::Reject;
    let stable_score = tracked_player.objective_stats.zip(objective_stats)
        .is_some_and(|((score, mvp), (next, stars))| score == next
            && (mvp == stars || (final_payment && stars.checked_sub(mvp) == Some(1))));
    // Do not pay a second time if the counter preceded the cash or score packet.
    let recent_legacy_counter = tracked_player.last_legacy_counter_at.is_some_and(|at|
        now.saturating_duration_since(at) <= Duration::from_millis(750));
    let post_defuse_awp = defused_ct.is_some() && cash_gain == Some(100)
        && current_player_money < legacy_cash_cap(current_mode)
        && current_active_weapon.is_some_and(|(_,w)| matches!(w.name, WeaponName::AWP))
        && previous_active_weapon.is_some() && current_weapon_context == previous_active_weapon;
    let allow_estimate = (legacy_takeover || post_defuse_awp) && !recent_legacy_counter && is_initialized && !reset_bridge && !respawn
        && !death_reset && ply_state.health > 0 && current_kills == original_kills
        && current_hs_kills == origin_hs_kills && current_assists == original_assists
        && stable_score && app_state.controlled_bot_effects_enabled.load(Ordering::Relaxed)
        && (current_round_phase == Some(TrackedRoundPhase::Live) || final_payment || post_defuse_awp)
        && !bomb_exploded && previous_round_bomb_state == current_round_bomb_state
        && previous_bomb_state == current_bomb_state
        && has_c4_weapon(&previous_weapons) == has_c4_weapon(&current_weapons)
        && !money_rules::is_hostage_map(&map_data.name) && legacy_pending == 0
        && unix_time_ms().saturating_sub(app_state.last_legacy_bridge_activity_unix_ms.load(Ordering::Relaxed)) > 180_000;
    let personal_gain = cash_gain.and_then(|gain| gain.checked_sub(u32::from(team_payment)));
    let stable_weapon = current_weapon_context.as_ref()
        .filter(|w| previous_active_weapon.as_ref() == Some(*w));
    // The controlled Legacy scoreboard and clip can both stay frozen.
    // A CT's +300 can also be a defuse. Only admit this ambiguous credit
    // after a verified plant transfer, then check for settlement before
    // publishing either the animation or the sound.
    let provisional_shot = after_plant_transfer && allow_estimate && !gun_fired
        && current_round_bomb_state.as_deref() == Some("planted")
        && current_bomb_state.is_none() && personal_gain == Some(300)
        && current_player_money < legacy_cash_cap(current_mode)
        && stable_weapon.is_some_and(|w| w.money_reward == 300 && !w.is_knife)
        && current_active_grenade.is_none() && current_fire.is_none()
        && possible_throw.is_none() && possible_fire.is_none();
    let held_since = if !legacy_mode || !observed_player_is_local || ply_state.health == 0 {
        None
    } else if stable_weapon.is_none() || reset_bridge || respawn {
        Some(now)
    } else {
        tracked_player.legacy_held_since.or(Some(now))
    };
    let estimate = personal_gain.filter(|gain| allow_estimate && *gain > 0).and_then(|gain| {
        let held = current_active_weapon.and_then(|(_, w)| is_harmful_grenade_weapon(&w.name))
            .filter(|&(name, fire)| fire || name == "hegrenade").map(|(name, _)| name);
        let near_burst = tracked_player.last_grenade_kill.is_some_and(|at|
            now.saturating_duration_since(at) <= Duration::from_millis(350));
        let plausible = |g: &&ActiveGrenadeTracker| {
            let age = now.saturating_duration_since(g.thrown_at);
            (g.is_fire || g.weapon_name == "hegrenade") && g.last_shot.is_none()
                && (age >= Duration::from_millis(200) || near_burst)
                && age <= Duration::from_millis(if g.is_fire { 6000 } else { 2200 })
        };
        let confirmed_throw = current_active_grenade.iter().chain(current_fire.iter())
            .filter(plausible).max_by_key(|g| g.thrown_at);
        let switched = possible_throw.iter().chain(possible_fire.iter())
            .filter(plausible).max_by_key(|g| g.thrown_at);
        let gun = stable_weapon.filter(|_| current_active_weapon.is_some_and(|(_, w)|
            matches!(w.r#type, Some(WeaponType::Pistol | WeaponType::Rifle | WeaponType::SMG
                | WeaponType::SniperRifle | WeaponType::MachineGun | WeaponType::Shotgun))));
        legacy_takeover::Payment {
            gain, balance: current_player_money, mode: current_mode, final_payment,
            // An objective reward can precede its state transition. Never
            // promote the CT's +300 (or clipped part of it) to a passive kill.
            verified: verified_transfer && tracked_player.c4_removed_at.is_none()
                && current_bomb_state.as_deref() != Some("defusing")
                && !(matches!(player_team, Some(TeamClass::CT))
                    && current_round_bomb_state.as_deref() == Some("planted") && !gun_fired && !provisional_shot),
            fired: gun_fired, gun,
            knife: stable_weapon.is_some_and(|w| w.is_knife),
            awp: stable_weapon.is_some() && current_active_weapon.is_some_and(|(_, w)| matches!(w.name, WeaponName::AWP)),
            held_for: held_since.map_or(Duration::ZERO, |at| now.saturating_duration_since(at)),
            held_grenade: held, confirmed_throw, switched, near_burst,
            continuous_utility: tracked_player.last_grenade_kill.is_some_and(|at|
                now.saturating_duration_since(at) <= Duration::from_secs(10)),
            no_utility: current_active_grenade.is_none() && current_fire.is_none()
                && possible_throw.is_none() && possible_fire.is_none(),
            prior: tracked_player.inferred_legacy_kills,
        }.resolve()
    });
    let max_victims = if matches!(current_mode, gsi_cs2::map::Mode::Wingman) { 2 } else { 5 };
    let estimate = estimate.filter(|(delta, _)| current_kills.saturating_add(tracked_player.inferred_legacy_kills)
        .saturating_add(*delta) <= max_victims);
    let inferred_gun = estimate.as_ref().is_some_and(|(_, w)| !w.is_knife_kill && !w.is_grenade_kill);
    let uncertain_legacy_weapon = estimate.as_ref().is_some_and(|(_, w)| w.weapon_name.is_none());
    let inferred_delta = estimate.as_ref().map_or(0, |(count, _)| *count);
    // Deduplicate delayed GSI counter updates, but never erase a posthumous kill.
    let inferred_before = if reset_bridge || death_reset || respawn || !observed_player_is_local {
        0
    } else { tracked_player.inferred_legacy_kills };
    // Some servers post the weapon/ammo or headshot counter just after
    // crediting the firearm. Pair only unpaid, same-life updates.
    let no_new_credit = cash_gain == Some(0) || (final_payment && personal_gain == Some(0)
        && current_player_money < legacy_cash_cap(current_mode));
    let inferred_confirmed = if ((!gun_fired && current_hs_kills == origin_hs_kills)
        || (tracked_player.last_inferred_gun && (!gun_fired || stable_weapon.is_some())))
        && no_new_credit && tracked_player.last_inferred_at.is_some_and(|at|
        now.saturating_duration_since(at) < Duration::from_millis(750)) && ply_state.health > 0 {
        inferred_before.min(observed_kill_delta.saturating_sub(legacy_confirmed))
    } else { 0 };
    let inferred_total = inferred_before.saturating_sub(inferred_confirmed).saturating_add(inferred_delta);
    if inferred_delta != 0 {
        service_log(&format!("Legacy local takeover estimate: delta={inferred_delta} cash={cash_gain:?} personal={personal_gain:?} final={final_payment} weapon={:?}", estimate.as_ref().map(|(_, w)| w)));
    }
    let confirmed = cs2_local_log_confirmed_delta + legacy_confirmed + inferred_confirmed;
    // round.bomb stays "exploded" until freeze. Never credit the blast itself;
    // subsequent weapon kills require independent scoreboard confirmation.
    let post_blast_kill = bomb_exploded && previous_round_phase == Some(TrackedRoundPhase::Over)
        && current_round_phase == Some(TrackedRoundPhase::Over)
        && previous_round_bomb_state.as_deref() == Some("exploded")
        && same_map && same_mode && (!round_changed || delayed_round_number) && !observed_player_changed
        && match_kills.zip(tracked_player.match_kills).is_some_and(|(k,old)|
            k.checked_sub(old) == Some(observed_kill_delta))
        && objective_stats.zip(tracked_player.objective_stats).is_some_and(|((score,_),(old,_))|
            score > old) && (gun_fired || cash_gain.is_some_and(|gain| gain > 0)
                || current_hs_kills > origin_hs_kills);
    let can_emit_kill = can_emit_observed_combat_events
        && (inferred_delta > 0 || (observed_kill_delta > confirmed
        && should_emit_player_kill(is_initialized, current_kills, original_kills, bomb_exploded && !post_blast_kill)));
    let unconfirmed = if inferred_delta == 0 && confirmed == 0 { observed_kill_delta } else { 0 };
    let single_observed = unconfirmed == 1;
    let legacy_game = gsi_game_version == GsiGameVersion::CsgoLegacy;
    let eligible_for_hint = can_emit_kill && !reset_bridge && !observed_feed_is_replay
        && (if legacy_game { legacy_scope_matches } else { observed_player_is_local });
    let logged = if eligible_for_hint {
        wait_for_kill_log(&app_state, gsi_game_version, &steamid, current_kills,
            current_hs_kills.saturating_sub(origin_hs_kills), unconfirmed, paired_log, now).await
    } else { KillLogMatch::Missing };
    let late_controlled = matches!(logged, KillLogMatch::Forwarded { .. });
    let has_logged_weapon = matches!(logged, KillLogMatch::Weapon(_));
    let can_emit_kill = can_emit_kill && !late_controlled;
    let (previous_crossfire_streak_kills, previous_crossfire_kill_at) = match logged {
        KillLogMatch::Forwarded { streak, last } => (streak, last),
        _ => (previous_crossfire_streak_kills, previous_crossfire_kill_at),
    };
    let (logged_weapon, is_wallshot, exact_hint) = match logged {
        KillLogMatch::Weapon(hint) => (Some(hint.weapon), hint.wallshot, hint.exact_ordinal),
        _ => (None, false, false),
    };
    // Spectator mode follows the observed player's complete normal combat feed,
    // including assists. Kill modifiers are emitted with the kill event below.
    // Ordinary POV changes only resume within the same round and life.
    let returned_assist = observed_player_changed && observed_player_is_local && !demo
        && !legacy_takeover && !local_takeover
        && resume.is_some_and(|p| p.assists.checked_add(1) == Some(current_assists));
    // When spectating after death, the provider's next scoreboard may not
    // arrive until freeze. That is a baseline, not a new-round assist.
    let ct = player_team.map(|team| matches!(team, TeamClass::CT));
    let scores = (map_data.team_ct.score, map_data.team_t.score);
    let assist_scope = !legacy_game && round_match && same_map && same_mode
        && data.allplayers.is_empty() && !seek_back;
    // Reconcile on the first return to the dead player's own scoreboard,
    // including Over. Never compare their counters with the teammate's.
    let returned_dead = ply_state.health == 0
        && matches!(current_round_phase, Some(TrackedRoundPhase::Live | TrackedRoundPhase::Over));
    let settled_assist = assist_scope && explicit_local && observed_player_changed
        && returned_dead
        && assist_at_death.as_ref().is_some_and(|d| {
            let point = (scores.0.checked_sub(d.scores.0), scores.1.checked_sub(d.scores.1));
            let next = current_round_phase == Some(TrackedRoundPhase::Over)
                && d.round.checked_add(1) == Some(current_round)
                && matches!(point, (Some(1),Some(0)) | (Some(0),Some(1)));
            d.player == steamid && ct == Some(d.ct)
                && (next || (d.round == current_round && d.scores == scores))
                && now.saturating_duration_since(d.at) <= Duration::from_secs(180)
                && ply.match_stats.as_ref().is_some_and(|s| s.deaths == d.deaths
                    && s.kills == d.kills && d.assists.checked_add(1) == Some(s.assists)
                    && d.score.checked_add(1) == Some(s.score))
        });
    // A demo seek can move directly between two freeze frames. A phase
    // edge alone cannot distinguish this from a newly earned assist.
    // A seek within one live round has no round/phase edge. Require three
    // independent discontinuities on the same demo target. Do not suppress
    // an actual planting sequence, rapid kills, or a normal double assist.
    let skipped_plant = observed_feed_is_replay && is_initialized && !round_changed
        && previous_round_phase == Some(TrackedRoundPhase::Live)
        && current_round_phase == previous_round_phase && observed_kill_delta == 0
        && previous_bomb_state.as_deref() == Some("carried")
        && current_bomb_state.as_deref() == Some("planted")
        && previous_player_health > ply_state.health
        && current_assists > original_assists.saturating_add(1);
    let replay_baseline = skipped_plant || (demo || observed_feed_is_replay)
        && (current_round_phase == Some(TrackedRoundPhase::FreezeTime)
            || (round_changed && !phase_transition_to_over
                && current_assists > original_assists.saturating_add(1)));
    let freeze_baseline = assist_scope && current_round_phase == Some(TrackedRoundPhase::FreezeTime);
    let mut can_emit_assist = !freeze_baseline && can_emit_observed_combat_events && (settled_assist || returned_assist
        || (is_initialized && current_assists > original_assists && !freeze_phase_started
            && !replay_baseline));
    if can_emit_assist && !legacy_game && observed_player_is_local && !demo
        && current_assists == original_assists.saturating_add(1)
        && unix_time_ms().saturating_sub(app_state.last_cs2_local_bridge_activity_unix_ms.load(Ordering::Relaxed)) < 5_000 {
        // The local file tail polls every 50 ms. During Over the death
        // baseline has been cleared, but the same controller may still fire.
        let retries = if controlled_finish { 10 } else if local_takeover { 5 } else { 0 };
        for retry in 0..=retries {
            if app_state.mutable.write().await.local_evidence.consume_self_assist(&steamid) {
                can_emit_assist = false;
                break;
            }
            if retry == retries { break; }
            tokio::time::sleep(Duration::from_millis(8)).await;
        }
    }
    let crossfire_kill_delta = resolve_player_kill_delta(
        was_initialized,
        can_emit_kill && inferred_delta == 0,
        current_kills,
        original_kills.saturating_add(confirmed),
    ).saturating_add(inferred_delta);
    let crossfire_elapsed =
        previous_crossfire_kill_at.map(|last_kill_at| now.saturating_duration_since(last_kill_at));
    // A restarted companion receives a baseline before the widget syncs its
    // streak settings. Seed the first real delta, not the baseline itself.
    let startup_pov = explicit_local || (legacy_game && live_provider.is_some()
        && spectarget.is_none() && player_steamid == Some(steamid.as_str())
        && can_emit_observed_combat_events);
    let resume_startup = tracked_player.joined_mid_round && same_mode && same_map
        && startup_pov && is_initialized && !respawn && !reset_bridge
        && tracked_player.last_ct == ct && original_deaths == current_deaths
        && current_kills >= original_kills && previous_player_health > 0;
    let previous_crossfire_streak_kills = if resume_startup
        && (explicit_local || (exact_hint && observed_kill_delta > 0))
        && matches!(active_streak_mode, CrossfireStreakMode::Life | CrossfireStreakMode::Loop) {
        original_kills
    } else { previous_crossfire_streak_kills };
    let streak_round_reset = round_reset && !delayed_round_number;
    let mut crossfire_streak_kills = resolve_crossfire_streak_count(
        previous_crossfire_streak_kills,
        crossfire_elapsed,
        active_streak_mode,
        active_streak_window_ms,
        (streak_round_reset && !phase_transition_to_over) || observed_player_changed,
        crossfire_kill_delta,
    );
    let restore = observed_player_changed && can_resume && can_emit_observed_combat_events
        && ply_state.health > 0 && current_kills > 0 && !observed_player_is_local;
    if restore {
        if let Some(p) = resume {
            crossfire_streak_kills = resolve_crossfire_streak_count(p.streak,
                p.last.map(|at| now.saturating_duration_since(at)), active_streak_mode,
                active_streak_window_ms, false, 0);
        } else if !legacy_game && matches!(current_mode, gsi_cs2::map::Mode::Competitive | gsi_cs2::map::Mode::Wingman) {
            if matches!(active_streak_mode, CrossfireStreakMode::Life | CrossfireStreakMode::Loop) {
                crossfire_streak_kills = resolve_crossfire_streak_count(0, None, active_streak_mode,
                    active_streak_window_ms, false, current_kills);
            }
        }
    }
    // Death resets the stored value below, after this sample's kill event has
    // consumed the V2-style streak count.
    let event_kill_count = if streak_mode_active {
        // Preserve a simultaneous kill before resetting the next-life state.
        crossfire_streak_kills
    } else {
        current_kills.saturating_add(inferred_total)
    };
    // Do not mistake our own new kill for another player's opening kill.
    let other_player_scored = total_round_kills > u32::from(current_kills)
        && current_round_phase != Some(TrackedRoundPhase::FreezeTime);
    let first_kill_already_seen = other_player_scored || (!streak_round_reset
        && (had_first_kill_in_round || previous_round_phase == Some(TrackedRoundPhase::Over)));

    // Inventory, money and round.bomb are published independently. A drop
    // alone is not a plant; require a live carrier and a subsequent completion.
    let held_c4 = previous_active_weapon.as_ref().is_some_and(|w|
        previous_weapons.get(&w.inventory_key).is_some_and(|(n, _)| matches!(n, WeaponName::C4)));
    let mut c4_removed_at = if skipped_plant || !is_initialized || reset_bridge || death_reset || respawn
        || ply_state.health == 0 || !matches!(player_team, Some(TeamClass::T))
        || previous_round_bomb_state.is_some() || current_bomb_state.as_deref() == Some("dropped")
        || has_c4_weapon(&current_weapons) {
        None
    } else if has_c4_weapon(&previous_weapons) {
        (held_c4 || current_player_money.checked_sub(previous_player_money.unwrap_or_default()) == Some(300))
            .then_some(now)
    } else {
        tracked_player.c4_removed_at.filter(|at| now.saturating_duration_since(*at) <= Duration::from_millis(2500))
    };
    // A Legacy player may change teams between removing the C4 and
    // round.bomb arriving. Never attribute the plant to the intervening POV.
    let plant_in_transit = previous_round_bomb_state.as_deref() == Some("planted")
        && current_round_bomb_state.as_deref() == Some("planted")
        && matches!(player_team, Some(TeamClass::CT)) && tracked_player.last_ct == Some(true);
    let mut plant_owner = pending_owner.filter(|(id, at)| legacy_mode && same_map && same_mode
        && !round_reset && !seek_back && spectarget.is_none() && provider_steamid == Some(id.as_str())
        && current_round_phase == Some(TrackedRoundPhase::Live)
        && (previous_round_bomb_state.is_none() || plant_in_transit) && !has_c4_weapon(&current_weapons)
        && current_bomb_player.as_deref().is_none_or(|actor| actor.is_empty() || actor == "0" || actor == id)
        && !matches!(current_bomb_state.as_deref(), Some("dropped" | "carried"))
        && now.saturating_duration_since(*at) <= Duration::from_millis(if plant_in_transit { 3100 } else { 2500 }));
    if legacy_mode && explicit_local && held_c4 && c4_removed_at == Some(now)
        && current_player_money == legacy_cash_cap(current_mode)
        && current_round_bomb_state.is_none() && current_bomb_state.is_none()
        && current_round_phase == Some(TrackedRoundPhase::Live) {
        plant_owner = Some((steamid.clone(), now));
    }
    // Legacy can omit the dead frame during a team switch. A prior local
    // carrier, a live CT teammate and the same owner returning to CT are all
    // required. Never infer a takeover merely from seeing a plant or a POV.
    let returning_ct = explicit_local && matches!(player_team, Some(TeamClass::CT))
        && plant_owner.as_ref().is_some_and(|(id, _)| id == &steamid);
    let resumed_ct = (returning_ct || (planter.is_some() && explicit_local
        && matches!(player_team, Some(TeamClass::CT)))) && from_ct_teammate && can_resume && !demo
        && data.allplayers.is_empty() && round_match;
    // Live CS2 can pay CT eliminations separately near the end of Over.
    // Match a single uninterrupted wallet, never a teammate switch or a
    // replay seek. A capped balance cannot identify the actual payment.
    let ct_bonus_scope = !legacy_game && same_map && same_mode && is_initialized
        && round_match && data.allplayers.is_empty() && !tracked_player.last_demo
        && player_steamid.is_some() && !steamid.is_empty() && steamid != "0"
        && ct == Some(true) && tracked_player.last_ct == ct
        && current_round_phase == Some(TrackedRoundPhase::Over)
        && !money_rules::is_hostage_map(&map_data.name)
        && current_player_money < legacy_cash_cap(current_mode);
    let mut ct_bonus_pending = tracked_player.ct_bonus_pending.filter(|(at, _)| {
        ct_bonus_scope && previous_round_phase == current_round_phase
            && previous_round == current_round && !death_reset
            && original_kills == current_kills && original_assists == current_assists
            && tracked_player.match_kills == match_kills
            && tracked_player.map_score.as_ref().is_some_and(|(_, c, t)| (*c, *t) == scores)
            && now.saturating_duration_since(*at) <= Duration::from_secs(12)
    });
    let mut ct_bonus_event = None;
    if cash_gain != Some(0) && let Some((at, included)) = ct_bonus_pending.take() {
        let maximum = money_rules::ct_elimination_team_reward_for(u16::MAX, current_mode, economy_version);
        if let Some(gain) = cash_gain
            && gain > u32::from(included) && gain <= u32::from(maximum) && gain % 50 == 0
            && now.saturating_duration_since(at) >= Duration::from_secs(1)
        {
            let mut event = objective_event("ct_team_bonus", steamid.clone(), player_name.clone(),
                current_mode, economy_version, current_round, current_money_epoch);
            event.money_reward = gain as u16 - included;
            event.animation_key = None;
            ct_bonus_event = Some(event);
        }
    }
    let (
        mut pending_last_kill_for_next,
        mut kill_event_to_send,
        badge_only_event_to_send,
        death_event_to_send,
        assist_event_to_send,
        mut bomb_objective_event_to_send,
        hostage_objective_event_to_send,
        round_bonus_event_to_send,
    ) = include!("event_decisions.rs");

    let mut binding = app_state.mutable.write().await;
    binding.assist_at_death = if !assist_scope || freeze_phase_started || round_started {
        None
    } else if explicit_local && health_death_reset && !local_takeover
        && current_round_phase == Some(TrackedRoundPhase::Live) {
        ct.zip(ply.match_stats.as_ref()).map(|(ct,stats)| crate::state::AssistAtDeath {
            player: steamid.clone(), round: current_round, scores, ct, at: now,
            kills: stats.kills, deaths: stats.deaths, assists: stats.assists, score: stats.score,
        })
    } else {
        assist_at_death.filter(|d| ct == Some(d.ct) && provider_steamid == Some(d.player.as_str())
            && (!observed_player_is_local || (ply_state.health == 0 && current_assists == d.assists)))
    };
    // During a team switch the confirmed planted frame can land on an
    // intermediate CT. Carry only the original provider's claim until return.
    binding.legacy_plant_owner = plant_owner.filter(|_| bomb_objective_event_to_send.is_none()
        && (current_round_bomb_state.is_none() || (!observed_player_is_local
            && matches!(player_team, Some(TeamClass::CT))
            && current_round_bomb_state.as_deref() == Some("planted"))));
    binding.local_pov = observed_player_is_local;
    binding.replay_pov = observed_feed_is_replay;
    // A local log can start after the player's death. Retain the death
    // across spectator switches, but never treat a takeover itself as a kill.
    let local_log = &mut binding.local_evidence;
    local_log.controlled_finish = controlled_finish;
    let objective = bomb_objective_event_to_send.as_ref().and_then(|e| e.event_kind.as_deref());
    local_log.legacy_planter = if resumed_ct {
        None
    } else if legacy_mode && explicit_local && matches!(player_team, Some(TeamClass::T))
        && data.allplayers.is_empty() && objective == Some("bomb_plant") {
        Some((steamid.clone(), now))
    } else { planter };
    local_log.legacy_defused = if verified_transfer && explicit_local && phase_transition_to_over
        && objective == Some("bomb_defuse") && matches!(player_team, Some(TeamClass::CT))
        && cash_gain == Some(3800) && current_player_money < legacy_cash_cap(current_mode) {
        Some((steamid.clone(), now))
    } else { defused_ct };
    // A freeze-time death may already be on a teammate's camera at Live.
    // Carry just that death across the boundary, never the counters/weapon.
    if !legacy_mode || !same_mode || round_changed || freeze_phase_started
        || !matches!(current_round_phase, Some(TrackedRoundPhase::Live | TrackedRoundPhase::FreezeTime))
        || local_log.legacy_dead_pov.as_ref().is_some_and(|d| d.map != map_data.name
            || d.round != current_round || (observed_player_is_local &&
                (d.player != steamid || player_team.is_none_or(|t| d.ct != matches!(t, TeamClass::CT))))) {
        local_log.legacy_dead_pov = None;
    } else if resumed_ct {
        local_log.legacy_dead_pov = Some(LegacyDeath {
            player: steamid.clone(), map: map_data.name.clone(), round: current_round,
            ct: true, freeze: false, transferred: true, after_plant: true,
        });
    } else if observed_player_is_local && (health_death_reset || (round_started
        && ply_state.health == 0 && current_deaths > 0 && local_log.legacy_dead_pov.is_none()))
        && !steamid.is_empty() && player_team.is_some() {
        local_log.legacy_dead_pov = Some(LegacyDeath {
            player: steamid.clone(), map: map_data.name.clone(), round: current_round,
            ct: matches!(player_team, Some(TeamClass::CT)),
            freeze: current_round_phase == Some(TrackedRoundPhase::FreezeTime),
            transferred: false,
            after_plant: false,
        });
    } else if let Some(death) = &mut local_log.legacy_dead_pov {
        if observed_player_changed || respawn {
            death.transferred = transfer;
            death.after_plant = false;
        }
    }
    if gsi_game_version != GsiGameVersion::Cs2 || round_changed || freeze_phase_started
        || round_started || current_round_phase != Some(TrackedRoundPhase::Live)
        || !matches!(current_mode, gsi_cs2::map::Mode::Competitive | gsi_cs2::map::Mode::Wingman)
        || local_log.dead_pov.as_ref().is_some_and(|(_, map)| map != &map_data.name)
    {
        local_log.dead_pov = None;
        local_log.takeover = false;
    } else if observed_player_is_local && health_death_reset && !steamid.is_empty() {
        local_log.dead_pov = Some((steamid.clone(), map_data.name.clone()));
    } else if local_takeover && ply_state.health > 0 {
        local_log.takeover = true;
    }
    if gsi_game_version == GsiGameVersion::CsgoLegacy {
        let pov = &mut binding.legacy_pov;
        if observed_player_changed || freeze_phase_started || round_started {
            *pov = Default::default();
        } else if !legacy_scope_matches {
            // The scoreboard may advance again after a winning GSI frame.
            // Preserve C4 claims and mirrored-DEATH protection in that gap.
            let same_finish = previous_round_phase == Some(TrackedRoundPhase::Over)
                && current_round_phase == Some(TrackedRoundPhase::Over)
                && pov.scope.as_ref().is_some_and(|old| scope.follows_legacy_round(old));
            if !same_finish {
                pov.clear_control_streak();
            }
            pov.evidence.clear_weapon_hints();
        }
        pov.scope = Some(scope.clone());
        pov.name = player_name.clone();
        pov.team = match player_team { Some(TeamClass::T) => 2, Some(TeamClass::CT) => 3, _ => 0 };
        pov.enabled = can_emit_observed_combat_events && !observed_feed_is_replay;
        pov.evidence.observe_scope(&scope);
        if pov.enabled && !reset_bridge && can_emit_kill && observed_kill_delta > confirmed {
            // Only a real GSI increment can be the first copy of a late DEATH.
            // Do not pair cash-only estimates or KC4-confirmed ordinary kills.
            if !has_logged_weapon {
                pov.evidence.remember_gsi(now, current_kills, observed_kill_delta - confirmed,
                    single_observed.then_some(current_hs_kills > origin_hs_kills));
            }
        }
        if let Some(kind) = bomb_objective_event_to_send.as_ref().and_then(|e| e.event_kind.as_deref()) {
            if !pov.evidence.claim(&steamid, kind) { bomb_objective_event_to_send = None; }
        }
    }
    if binding.last_effective_gsi_game_version != Some(gsi_game_version) {
        service_log(&format!("GSI effective={gsi_game_version:?} build={:?}", data.provider.as_ref().map(|p| p.version)));
    }
    if gsi_game_version == GsiGameVersion::Cs2 && observed_player_is_local {
        if let Some(kind) = bomb_objective_event_to_send.as_ref().and_then(|e| e.event_kind.as_deref()) {
            if !binding.local_evidence.claim(&steamid, kind) { bomb_objective_event_to_send = None; }
        }
    }
    if eligible_for_hint && exact_hint {
        binding.paired_log_scope = Some(targets::LogPair {
            scope: scope.clone(), at: now, legacy_provider: live_provider.map(str::to_owned),
        });
    } else if !paired_log || observed_feed_is_replay || (legacy_game && !can_emit_observed_combat_events)
        || (reset_bridge && !legacy_game)
        || (eligible_for_hint && (single_observed || legacy_game))
    {
        // A missed poll must not impose repeated delays after logging stops.
        binding.paired_log_scope = None;
    }
    let single = kill_event_to_send.is_some() && observed_kill_delta == 1 && !reset_bridge;
    if gsi_game_version == GsiGameVersion::Cs2 && observed_player_is_local {
        binding.local_evidence.observe_scope(&scope);
    }
    let victim = binding.targets.advance(scope, roster, current_kills,
        single.then_some(current_hs_kills > origin_hs_kills), now, reset_bridge);
    if let (Some(name), Some(event)) = (victim, kill_event_to_send.as_mut()) {
        event.target_name = Some(name.clone());
        if let Some(pending) = pending_last_kill_for_next.as_mut() {
            pending.target_name = Some(name);
        }
    }
    // An elimination can be reported one GSI frame before the kill counter.
    // Hold only settlement, never the GSI response or a combat event.
    let wait_for_final_frame = phase_transition_to_over && !observed_player_changed
        && round_bonus_event_to_send.is_some() && should_wait_for_final_frame(
        observed_kill_delta.saturating_add(inferred_delta),
        classify_delayed_last_kill(
            round.and_then(|r| r.bomb.as_ref()),
            current_bomb_state.as_deref(),
            latest_round_outcome,
        ),
    );
    // A late Legacy final can use only the previous confirmed takeover,
    // not a GSI guess. Keep its one-shot expiry separate from CS2.
    if legacy_game && legacy_scope_matches && phase_transition_to_over && round_changed
        && wait_for_final_frame && !death_reset && !observed_player_changed
        && binding.legacy_pov.enabled && app_state.controlled_bot_effects_enabled.load(Ordering::Relaxed)
    {
        binding.legacy_pov.close_control_streak(previous_crossfire_kill_at);
    } else if !legacy_game || !binding.legacy_pov.enabled || death_reset || reset_bridge
        || can_emit_kill || (previous_round_phase == Some(TrackedRoundPhase::Over)
            && current_round_phase != Some(TrackedRoundPhase::Over))
    {
        binding.legacy_pov.clear_control_streak();
    }
    binding.last_bomb_state = current_bomb_state;
    // Some frames omit the actor mid-action. Only bridge a continuous
    // action; a cancel, POV change or different explicit actor supersedes it.
    binding.last_bomb_player = current_bomb_player.filter(|id| !id.is_empty() && id != "0")
        .or_else(|| previous_bomb_player.filter(|_| is_initialized && !reset_bridge
            && same_map && same_mode && !death_reset && !respawn
            && matches!(binding.last_bomb_state.as_deref(), Some("defusing" | "planting"))
            && binding.last_bomb_state == previous_bomb_state));
    binding.last_round_bomb_state = current_round_bomb_state;
    binding.active_observed_player_id = Some(steamid.clone());
    binding.last_effective_gsi_game_version = Some(gsi_game_version);
    binding.last_game_mode = Some(current_mode.clone());
    if reset_bridge {
        binding.legacy_pending_kills.clear();
        binding.local_evidence.reset_pairing();
        binding.cs2_local_log_round = current_round;
        binding.cs2_local_log_round_kills = current_kills;
    } else if phase_transition_to_over && gsi_game_version == GsiGameVersion::Cs2 {
        // GSI can reset round_kills before the delayed server-log fifth kill.
        binding.cs2_local_log_round_kills = binding.cs2_local_log_round_kills.max(original_kills);
    }
    if gsi_game_version == GsiGameVersion::CsgoLegacy && current_kills != original_kills {
        binding.legacy_pending_kills.retain(|k| current_kills > original_kills && k.ordinal > current_kills);
    }
    if gsi_game_version == GsiGameVersion::Cs2 && observed_player_is_local && can_emit_kill {
        binding.local_evidence.remember_gsi(now, current_kills, observed_kill_delta - confirmed,
            (observed_kill_delta == 1).then_some(current_hs_kills > origin_hs_kills));
    }

    if !same_map || !same_mode || round_reset || binding.viewpoints.len() >= 64 {
        binding.viewpoints.clear();
    }
    let tracked_player = &mut binding.active_player;
    tracked_player.initialized = true;
    tracked_player.joined_mid_round = (!was_initialized && round_match && startup_pov
        && current_round_phase == Some(TrackedRoundPhase::Live) && ply_state.health > 0
        && current_kills > 0 && match_kills.is_some_and(|k| k >= current_kills))
        || (resume_startup && observed_kill_delta == 0 && !death_reset && inferred_delta == 0);
    tracked_player.match_kills = match_kills;
    tracked_player.map_score = Some((map_data.name.clone(), map_data.team_ct.score, map_data.team_t.score));
    tracked_player.last_ct = player_team.map(|t| matches!(t, TeamClass::CT));
    tracked_player.last_demo = demo || spectarget.is_some();
    tracked_player.live_frame = matches!(map_data.phase, gsi_cs2::map::RoundPhase::Live).then_some(now);
    tracked_player.ply_kills = current_kills;
    tracked_player.inferred_legacy_kills = inferred_total;
    tracked_player.legacy_held_since = held_since;
    tracked_player.last_inferred_gun = inferred_gun || (inferred_delta == 0
        && inferred_total > 0 && tracked_player.last_inferred_gun);
    tracked_player.last_legacy_counter_at = if reset_bridge || respawn || death_reset
        || gsi_game_version != GsiGameVersion::CsgoLegacy {
        None
    } else if observed_kill_delta > 0 { Some(now) } else { tracked_player.last_legacy_counter_at };
    tracked_player.last_inferred_at = if inferred_delta > 0 { Some(now) }
        else if inferred_total == 0 { None } else { tracked_player.last_inferred_at };
    tracked_player.ply_hs_kills = current_hs_kills;
    tracked_player.ply_assists = current_assists;
    tracked_player.ply_deaths = current_deaths;
    tracked_player.objective_stats = objective_stats;
    tracked_player.live_loss_level = player_team
        .filter(|_| current_round_phase == Some(TrackedRoundPhase::Live))
        .map(|team| (matches!(team, TeamClass::CT),
            team_info_for(team, &map_data.team_ct, &map_data.team_t).consecutive_round_losses));
    tracked_player.last_player_health = ply_state.health;
    tracked_player.current_round = current_round;
    tracked_player.last_round_phase = current_round_phase;
    tracked_player.awaiting_finished_round_number = continuous_finish && !round_changed;
    tracked_player.last_player_money = Some(current_player_money);
    tracked_player.ct_bonus_pending = ct_bonus_pending;
    tracked_player.money_epoch = current_money_epoch;
    let wait_for_log = phase_transition_to_over && !observed_player_changed
        && gsi_game_version == GsiGameVersion::Cs2
        && !can_emit_kill
        && app_state.controlled_bot_effects_enabled.load(Ordering::Relaxed)
        && (app_state.cs2_local_kill_pending.load(Ordering::Acquire)
            || unix_time_ms().saturating_sub(
                app_state.last_cs2_local_bridge_activity_unix_ms.load(Ordering::Relaxed)
            ) < 5_000);
    // The scoreboard increments before weapons are disabled. Keep this
    // life's count through Over, not through a freeze, death or POV switch.
    // For a Legacy takeover, an elimination final still requires the
    // controller/tick/ordinal check in legacy_bridge. CT timeouts and defuses
    // can leave opponents alive after the scoreboard advances.
    let legacy_continues = legacy_game && continuous_finish
        && (original_kills > 0 || matches!(round.and_then(|r| r.win_team.as_ref()), Some(TeamClass::CT))
            || bomb_exploded);
    let keep_finished_streak = (!legacy_game || legacy_continues) && phase_transition_to_over && same_map && same_mode
        && previous_round.checked_add(1) == Some(current_round)
        && (bomb_exploded
            || matches!(current_mode, gsi_cs2::map::Mode::Competitive | gsi_cs2::map::Mode::Wingman)
                && ply_state.health > 0 && !respawn && current_kills >= original_kills);
    if restore {
        tracked_player.crossfire_streak_kills = crossfire_streak_kills;
        tracked_player.last_crossfire_kill_at = resume.and_then(|p| p.last);
    } else if should_reset_stored_streak(
        streak_round_reset && !wait_for_log && !keep_finished_streak,
        observed_player_changed, death_reset,
    ) {
        tracked_player.crossfire_streak_kills = 0;
        tracked_player.last_crossfire_kill_at = None;
    } else {
        tracked_player.crossfire_streak_kills = crossfire_streak_kills;
        tracked_player.last_crossfire_kill_at = if crossfire_kill_delta > 0 {
            Some(now)
        } else if crossfire_streak_kills == 0 {
            None
        } else {
            previous_crossfire_kill_at
        };
    }
    tracked_player.has_first_kill_in_round = current_kills > 0
        || first_kill_already_seen
        || can_emit_kill;
    tracked_player.pending_last_kill = if observed_player_changed {
        None
    } else {
        pending_last_kill_for_next
    };
    tracked_player.last_active_weapon = current_weapon_context;
    tracked_player.last_weapon_ammo = current_weapon_ammo;
    tracked_player.last_weapons = current_weapons;
    tracked_player.active_grenade = current_active_grenade;
    tracked_player.last_grenade_kill = match &kill_event_to_send {
        Some(kill) if kill.is_grenade_kill => Some(now),
        Some(_) => None,
        None if grenade_scope_reset || gun_fired => None,
        None => tracked_player.last_grenade_kill,
    };
    tracked_player.active_fire = current_fire;
    tracked_player.possible_throw = possible_throw;
    tracked_player.possible_fire = possible_fire;
    tracked_player.c4_removed_at = c4_removed_at;
    tracked_player.last_death_at = if death_reset { Some(now) }
        else if respawn || reset_bridge { None } else { tracked_player.last_death_at };
    let pov = crate::state::Viewpoint {
        kills: current_kills, deaths: current_deaths, assists: current_assists,
        streak: tracked_player.crossfire_streak_kills, last: tracked_player.last_crossfire_kill_at,
    };
    if can_emit_observed_combat_events && current_round_phase == Some(TrackedRoundPhase::Live)
        && !steamid.is_empty() && steamid != "0" {
        binding.viewpoints.insert(steamid.clone(), pov);
    }

    drop(binding);

    match bomb_audio_transition {
        Some(BombAudioTransition::StartTimer) => start_bomb_timer_audio(app_state.clone()),
        Some(BombAudioTransition::Defused) => play_bomb_defused_audio(app_state.clone()),
        Some(BombAudioTransition::Exploded) => play_bomb_exploded_audio(app_state.clone()),
        Some(BombAudioTransition::Stop) => stop_bomb_audio(&app_state),
        None => {}
    }

    if let Some(kill_event) = kill_event_to_send {
        if kill_event.is_wallshot {
            service_log(&format!("wallshot game={gsi_game_version:?} count={} weapon={:?} headshot={} last={}",
                kill_event.kill_count, kill_event.weapon_name, kill_event.is_headshot, kill_event.is_last_kill));
        }
        let gsi_total_ms = gsi_start.elapsed().as_millis();
        perf_trace(&format!("GSI kill_event: handler_ms={gsi_total_ms}"));
        if provisional_shot && inferred_delta > 0 {
            legacy_takeover::Credit::hold(app_state.clone(), kill_event, now,
                previous_crossfire_streak_kills, previous_crossfire_kill_at).await;
        } else {
            app_state.events.publish(kill_event).await;
        }
    }

    if let Some(badge_only_event) = badge_only_event_to_send {
        app_state.events.publish(badge_only_event).await;
    }
    if let Some(death_event) = death_event_to_send {
        app_state.events.publish(death_event).await;
    }
    if let Some(bomb_objective_event) = bomb_objective_event_to_send {
        publish_objective(&app_state, bomb_objective_event).await;
    }
    if let Some(hostage_objective_event) = hostage_objective_event_to_send {
        app_state.events.publish(hostage_objective_event).await;
    }
    if let Some(event) = ct_bonus_event {
        // Text only: bypass objective, result and sound playback.
        app_state.events.publish(event).await;
    }
    if let Some(assist_event) = assist_event_to_send {
        let audio_event = assist_event.clone();
        app_state.events.publish(assist_event).await;
        let app_state_clone = app_state.clone();
        tokio::spawn(async move {
            let result = play_audio(
                app_state_clone,
                audio_event.kill_count,
                audio_event.is_headshot,
                audio_event.is_first_kill,
                audio_event.is_knife_kill,
                audio_event.is_grenade_kill,
                audio_event.is_last_kill,
                audio_event.is_assist,
                audio_event.money_reward,
                audio_event.event_kind.clone(),
                audio_event.event_channel,
                audio_event.play_main_animation,
            )
            .await;

            if let Err(e) = result {
                error!("Failed to play audio: {}", e);
            }
        });
    }
    if let Some(round_bonus_event) = round_bonus_event_to_send {
        let defer_result = wait_for_log || wait_for_final_frame;
        if !defer_result {
            app_state.events.publish(round_bonus_event.clone()).await;
        }
        let audio_event = round_bonus_event;
        let app_state_clone = app_state.clone();
        tokio::spawn(async move {
            if defer_result {
                if wait_for_log {
                    crate::infrastructure::cs2_local_bridge::wait_for_local_kill(
                        &app_state_clone.cs2_local_kill_pending,
                    ).await;
                } else {
                    tokio::time::sleep(FINAL_FRAME_GRACE).await;
                }
                {
                    let state = app_state_clone.mutable.read().await;
                    if state.last_effective_gsi_game_version != Some(gsi_game_version)
                        || state.active_observed_player_id.as_deref() != Some(audio_event.steamid.as_str())
                        || state.active_player.current_round != current_round
                        || state.active_player.last_round_phase != Some(TrackedRoundPhase::Over)
                    {
                        return;
                    }
                }
                app_state_clone.events.publish(audio_event.clone()).await;
            }
            let result = play_audio(
                app_state_clone,
                audio_event.kill_count,
                audio_event.is_headshot,
                audio_event.is_first_kill,
                audio_event.is_knife_kill,
                audio_event.is_grenade_kill,
                audio_event.is_last_kill,
                audio_event.is_assist,
                audio_event.money_reward,
                audio_event.event_kind.clone(),
                audio_event.event_channel,
                audio_event.play_main_animation,
            )
            .await;

            if let Err(e) = result {
                error!("Failed to play audio: {}", e);
            }
        });
    }

    Ok(StatusCode::OK)
}
