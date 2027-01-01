//! Extra evidence for Legacy's frozen controller scoreboard. Nothing here
//! makes a spectator, a team payment or a switch alone count as a kill.
use super::*;

/// Only on a frozen CT scoreboard after a witnessed T-to-CT takeover.
/// A separate $300 credit just before a defuse is not a gun kill.
pub(crate) struct Credit {
    at: Instant,
    event: KillEvent,
    streak: u16,
    last: Option<Instant>,
}

impl Credit {
    const WAIT: Duration = Duration::from_millis(120);

    pub(super) fn due(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.at) >= Self::WAIT
    }

    pub(super) fn cancel(self, p: &mut crate::state::TrackedPlayerState) {
        p.crossfire_streak_kills = self.streak;
        p.last_crossfire_kill_at = self.last;
        p.inferred_legacy_kills = p.inferred_legacy_kills.saturating_sub(1);
        p.last_inferred_at = None;
        p.last_inferred_gun = false;
    }

    pub(super) async fn hold(
        app: Arc<AppState>,
        event: KillEvent,
        at: Instant,
        streak: u16,
        last: Option<Instant>,
    ) {
        app.mutable.write().await.pending_ct_credit = Some(Self {
            at,
            event,
            streak,
            last,
        });
        tokio::spawn(async move {
            tokio::time::sleep(Self::WAIT).await;
            let _order = app.gsi_order.lock().await;
            let mut state = app.mutable.write().await;
            if let Some(credit) = state.pending_ct_credit.take_if(|c| c.at == at) {
                drop(state);
                credit.publish(&app).await;
            }
        });
    }

    pub(super) async fn publish(self, app: &Arc<AppState>) {
        if !app.controlled_bot_effects_enabled.load(Ordering::Relaxed) {
            return;
        }
        let event = self.event;
        app.events.publish(event.clone()).await;
        let app = app.clone();
        tokio::spawn(async move {
            if let Err(e) = play_audio(
                app,
                event.kill_count,
                event.is_headshot,
                event.is_first_kill,
                event.is_knife_kill,
                event.is_grenade_kill,
                event.is_last_kill,
                false,
                event.money_reward,
                event.event_kind,
                event.event_channel,
                event.play_main_animation,
            )
            .await
            {
                error!("Failed to play controlled CT audio: {}", e);
            }
        });
    }
}

pub(crate) struct LegacyDeath {
    pub(super) player: String,
    pub(super) map: String,
    pub(super) round: u8,
    pub(super) ct: bool,
    pub(super) freeze: bool,
    pub(super) transferred: bool,
    // A local bomb carrier switched to a live CT bot via its spectator POV.
    pub(super) after_plant: bool,
}

pub(super) struct Payment<'a> {
    pub gain: u32,
    pub balance: u32,
    pub mode: &'a gsi_cs2::map::Mode,
    pub final_payment: bool,
    pub verified: bool,
    pub fired: bool,
    pub gun: Option<&'a WeaponKillContext>,
    pub knife: bool,
    pub awp: bool,
    pub held_for: Duration,
    pub held_grenade: Option<&'static str>,
    pub confirmed_throw: Option<&'a ActiveGrenadeTracker>,
    pub switched: Option<&'a ActiveGrenadeTracker>,
    pub near_burst: bool,
    pub continuous_utility: bool,
    pub no_utility: bool,
    pub prior: u16,
}

impl Payment<'_> {
    pub(super) fn resolve(&self) -> Option<(u16, KillWeaponFeedback)> {
        let cap = legacy_cash_cap(self.mode);
        let at_cap = self.balance == cap;
        let economy = money_rules::EconomyVersion::CsgoLegacy;
        let special = |n, name| Some((n, logged_feedback(name, self.mode, economy)));
        let unknown = || {
            Some((
                1,
                KillWeaponFeedback {
                    is_knife_kill: false,
                    is_grenade_kill: false,
                    weapon_badge_key: None,
                    weapon_name: None,
                    rule_money_reward: self.gain as u16,
                },
            ))
        };
        if self.gain == 0 || self.balance > cap {
            return None;
        }
        if self.knife && !self.fired {
            // A nonzero *live* credit while continuously holding the knife
            // can be clipped. Never extrapolate from zero or a capped win.
            let clipped = at_cap
                && self.gain < 1500
                && !self.final_payment
                && self.verified
                && self.prior > 0
                && self.no_utility
                && self.held_for >= Duration::from_secs(1);
            // On a confirmed takeover four prior eliminations leave a single
            // slot. At exactly $300 above the team payment also require a
            // settled knife with no possible lingering grenade. A win alone
            // (or a smaller ambiguous residual) never implies a kill.
            let fifth = at_cap
                && self.final_payment
                && self.verified
                && self.prior == 4
                && matches!(self.mode, gsi_cs2::map::Mode::Competitive)
                && ((301..1500).contains(&self.gain)
                    || (self.gain == 300
                        && self.no_utility
                        && self.held_for >= Duration::from_millis(1500)))
                && self.held_for >= Duration::from_secs(1)
                && self.confirmed_throw.is_none()
                && self.held_grenade.is_none();
            if fifth
                || clipped
                || (self.gain == 1500 && (!at_cap || (self.final_payment && self.prior > 0)))
            {
                return special(1, "knife");
            }
        }
        if at_cap {
            // A partial *live* credit after HE -> knife can establish a
            // lower bound of one, never how many victims hit the cash cap.
            // A switch alone isn't a throw or a knife hit. Do not apply
            // this to capped team payments, defuses or spectator switches.
            if self.verified
                && !self.final_payment
                && !self.fired
                && self.gain < 300
                && self.knife
                && self.held_for >= Duration::from_millis(200)
            {
                if let Some(t) = self.confirmed_throw {
                    return special(1, &t.weapon_name);
                }
                if self.switched.is_some_and(|t| t.weapon_name == "hegrenade") {
                    return unknown();
                }
            }
            return None;
        }
        if self.gain == 100 && self.awp {
            return special(1, "awp");
        }
        let gun = self.gun.filter(|w| {
            let unit = u32::from(w.money_reward);
            // On frozen scoreboards multiple kills can arrive in the
            // same packet. A single SMG credit is not a rifle double.
            self.verified
                && unit > 0
                && (self.gain == unit
                    || (self.no_utility
                        && self.gain <= 5 * unit
                        && self.gain.is_multiple_of(unit)
                        && (self.gain != 1500 || self.fired)))
                && (self.fired || self.held_for >= Duration::from_secs(1))
        });
        if !self.fired && matches!(self.gain, 300 | 600 | 900 | 1200) {
            let n = (self.gain / 300) as u16;
            if let Some(name) = self
                .held_grenade
                .or_else(|| self.confirmed_throw.map(|t| t.weapon_name.as_str()))
            {
                return special(n, name);
            }
            if let Some(t) = self.switched {
                // Replenishing practice servers may show neither expenditure
                // nor shots. A switch followed by one +300 payment can be a
                // pistol/rifle kill OR fire. Use ordinary feedback without
                // inventing a weapon. Keep the fire window for later bursts.
                let ambiguous_he = !t.is_fire
                    && !self.continuous_utility
                    && gun.is_some_and(|w| w.money_reward == 300)
                    && self.held_for >= Duration::from_secs(1);
                if n == 1 && gun.is_some() && (t.is_fire || ambiguous_he) && !self.near_burst {
                    return unknown();
                }
                return special(n, &t.weapon_name);
            }
        }
        gun.map(|w| {
            (
                (self.gain / u32::from(w.money_reward)) as u16,
                KillWeaponFeedback {
                    is_knife_kill: false,
                    is_grenade_kill: false,
                    weapon_badge_key: w.badge_key.clone(),
                    weapon_name: Some(w.name.clone()),
                    rule_money_reward: w.money_reward,
                },
            )
        })
    }
}

#[test]
fn capped_final_knife_needs_all_corroborating_signals() {
    let mut p = Payment {
        gain: 300,
        balance: 16000,
        mode: &gsi_cs2::map::Mode::Competitive,
        final_payment: true,
        verified: true,
        fired: false,
        gun: None,
        knife: true,
        awp: false,
        held_for: Duration::from_millis(1722),
        held_grenade: None,
        confirmed_throw: None,
        switched: None,
        near_burst: false,
        continuous_utility: false,
        no_utility: true,
        prior: 4,
    };
    assert!(p.resolve().unwrap().1.is_knife_kill);
    p.gain = 299;
    assert!(p.resolve().is_none());
    p.gain = 300;
    p.no_utility = false;
    assert!(p.resolve().is_none());
    p.no_utility = true;
    p.verified = false;
    assert!(p.resolve().is_none());
    p.verified = true;
    p.prior = 3;
    assert!(p.resolve().is_none());
    p.prior = 4;
    p.held_for = Duration::from_millis(1499);
    assert!(p.resolve().is_none());
}
