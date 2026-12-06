// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The short delay of web mode: an event
//! that happens while web mode runs on the home network waits [`K_OUT_WEB_DELAY`] for more of the
//! same action before a session delivers it. Pure: the `app` arms it, reads its deadline for the
//! time-out and asks it what is owed.
//!
//! A further event re-arms the delay, but never past twice the delay from the first event of
//! the group, so a steady stream cannot hold a delivery back for ever. When the delay ends the
//! delivery is *owed* until a session takes it (one may be running, or a capture may hold the
//! outlet back); owing sets no timer.
//!
//! `WebDelay` has `event`, `ended`, `settled` and `clear`; the cap is twice `K_OUT_WEB_DELAY`. The connectors keep
//! one per connection with `event_after(now, P_CONN_WEB_DELAY)`: the same rule with their own delay.

use crate::params::K_OUT_WEB_DELAY;
use crate::time::Millis;

/// The delay as the `app` keeps it. It exists only while web mode runs on the home network: the
/// `app` clears it when that ends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WebDelay {
    /// The first event of the group waiting.
    first: Option<Millis>,
    /// When the group's delay ends.
    due: Option<Millis>,
    /// The delay ended and no session has taken the delivery yet.
    owed: bool,
}

impl WebDelay {
    /// An event was appended at `now`: arms the delay, or re-arms it to `now` + the delay, at the
    /// latest twice the delay after the first event of the group.
    pub fn event(&mut self, now: Millis) {
        self.event_after(now, K_OUT_WEB_DELAY);
    }

    /// The same for a delay of `delay`: the group's cap is twice that from its first event.
    pub fn event_after(&mut self, now: Millis, delay: Millis) {
        let first = *self.first.get_or_insert(now);
        let last = first.saturating_add(delay).saturating_add(delay);
        self.due = Some(now.saturating_add(delay).min(last));
    }

    /// The only deadline the delay has: `None` when nothing waits for it.
    pub const fn deadline(&self) -> Option<Millis> {
        self.due
    }

    /// The deadline passed: the delivery is owed from now on. `true` when it just became owed.
    pub fn ended(&mut self, now: Millis) -> bool {
        if self.due.is_some_and(|due| due <= now) {
            self.first = None;
            self.due = None;
            self.owed = true;
            return true;
        }
        false
    }

    /// A delivery is owed (the delay ended and no session has taken it).
    pub const fn is_owed(&self) -> bool {
        self.owed
    }

    /// A session took the delivery, or there is nothing to deliver any more.
    pub fn settled(&mut self) {
        self.owed = false;
    }

    /// Web mode left the home network: nothing is armed or owed.
    pub fn clear(&mut self) {
        *self = WebDelay::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: u64) -> Millis {
        Millis::from_secs(secs)
    }

    #[test]
    fn an_event_arms_the_delay_and_nothing_else_does() {
        let mut delay = WebDelay::default();
        assert_eq!(delay.deadline(), None, "no timer by itself");
        delay.event(at(100));
        assert_eq!(delay.deadline(), Some(at(110)));
        assert!(!delay.is_owed());
    }

    #[test]
    fn a_further_event_re_arms_it() {
        let mut delay = WebDelay::default();
        delay.event(at(100));
        delay.event(at(105));
        assert_eq!(
            delay.deadline(),
            Some(at(115)),
            "the delay counts from the last"
        );
    }

    #[test]
    fn re_arming_stops_at_twice_the_delay_from_the_first_event() {
        let mut delay = WebDelay::default();
        delay.event(at(100));
        for secs in [108, 116, 119, 125, 140] {
            delay.event(at(secs));
        }
        assert_eq!(delay.deadline(), Some(at(120)), "100 + 2 × 10");
        delay.event(at(119));
        assert_eq!(delay.deadline(), Some(at(120)));
        delay.event(at(119_000));
        assert_eq!(
            delay.deadline(),
            Some(at(120)),
            "the group's cap does not move"
        );
    }

    #[test]
    fn the_delay_ends_once_and_the_delivery_is_owed_until_a_session_takes_it() {
        let mut delay = WebDelay::default();
        delay.event(at(100));
        assert!(!delay.ended(at(109)));
        assert!(delay.ended(at(110)));
        assert_eq!(delay.deadline(), None, "no timer while it is owed");
        assert!(delay.is_owed());
        assert!(!delay.ended(at(111)), "it ends only once");
        delay.settled();
        assert!(!delay.is_owed());
    }

    #[test]
    fn an_event_after_the_group_ended_starts_a_new_group() {
        let mut delay = WebDelay::default();
        delay.event(at(100));
        assert!(delay.ended(at(110)));
        delay.event(at(200));
        assert_eq!(
            delay.deadline(),
            Some(at(210)),
            "the cap is of the new group"
        );
    }

    #[test]
    fn another_delay_has_its_own_cap() {
        let mut delay = WebDelay::default();
        let long = Millis::from_secs(30);
        delay.event_after(at(100), long);
        delay.event_after(at(120), long);
        assert_eq!(
            delay.deadline(),
            Some(at(150)),
            "the delay counts from the last"
        );
        delay.event_after(at(145), long);
        delay.event_after(at(158), long);
        assert_eq!(delay.deadline(), Some(at(160)), "100 + 2 × 30");
    }

    #[test]
    fn clearing_forgets_the_timer_and_what_was_owed() {
        let mut delay = WebDelay::default();
        delay.event(at(100));
        delay.ended(at(110));
        delay.event(at(120));
        delay.clear();
        assert_eq!(delay, WebDelay::default());
    }
}
