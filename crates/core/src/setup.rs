// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The first run's order and the password gate, pure: [`step`] gives the step the page shows from [`Facts`] (what the settings
//! hold) and a [`Walk`] (what the page session has passed). The password always comes first, whatever
//! else is set (a device updated from a version without one is asked); then the time
//! zone, the networks (prefilled with the Improv network) and the key (skippable). First setup is
//! [`reached`] when the password and the zone are set and stays so once `setup.done`
//! is stored, so clearing a forgotten password does not give the USB line back to
//! Improv; [`gate_open`] is the live password alone. Holds booleans only, no secret.

/// What the settings hold, as the caller reads them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Facts {
    pub password: bool,
    pub zone: bool,
    /// How many home networks are saved.
    pub networks: usize,
    pub key: bool,
    /// The stored `setup.done`.
    pub done: bool,
}

/// A step of the guided first run, in the order they are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Password,
    Zone,
    Networks,
    Key,
    /// No step is left: the normal page.
    Finished,
}

impl Step {
    /// 1 to 4 for the four steps, `None` for [`Step::Finished`] (the page's "step n of 4").
    pub const fn number(self) -> Option<u8> {
        match self {
            Step::Password => Some(1),
            Step::Zone => Some(2),
            Step::Networks => Some(3),
            Step::Key => Some(4),
            Step::Finished => None,
        }
    }
}

/// What one page session has passed of the optional steps (kept in RAM by the page).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Walk {
    /// The session began on a device whose first setup was not reached: steps 3 and 4 are shown.
    active: bool,
    networks: bool,
    key: bool,
}

impl Walk {
    /// A session beginning with `facts`. A device that already had its password and zone (an
    /// update, a reboot after the zone step) is not walked through steps 3 and 4: it has its page.
    pub fn begin(facts: &Facts) -> Walk {
        Walk {
            active: !reached(facts),
            ..Walk::default()
        }
    }

    /// The networks step was saved or left as it is.
    pub fn pass_networks(&mut self) {
        self.networks = true;
    }

    /// The key step was saved or skipped.
    pub fn pass_key(&mut self) {
        self.key = true;
    }
}

/// The first setup is done: the password and the zone are set, or it was and
/// `setup.done` says so.
pub const fn reached(facts: &Facts) -> bool {
    facts.done || (facts.password && facts.zone)
}

/// Whether `setup.done` is to be written now (the settings change that follows a step).
pub const fn to_store(facts: &Facts) -> bool {
    !facts.done && facts.password && facts.zone
}

/// Whether the page, the API and the MCP server answer beyond the password step.
pub const fn gate_open(facts: &Facts) -> bool {
    facts.password
}

/// The step the page shows now.
pub fn step(facts: &Facts, walk: &Walk) -> Step {
    if !facts.password {
        Step::Password
    } else if !facts.zone {
        Step::Zone
    } else if walk.active && !walk.networks {
        Step::Networks
    } else if walk.active && !walk.key && !facts.key {
        Step::Key
    } else {
        Step::Finished
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(password: bool, zone: bool) -> Facts {
        Facts {
            password,
            zone,
            ..Facts::default()
        }
    }

    #[test]
    fn a_blank_device_walks_the_four_steps_in_order() {
        let mut f = Facts::default();
        let mut walk = Walk::begin(&f);
        assert_eq!(step(&f, &walk), Step::Password);
        f.password = true;
        assert_eq!(step(&f, &walk), Step::Zone);
        assert!(!reached(&f));
        f.zone = true;
        assert!(reached(&f) && to_store(&f));
        assert_eq!(step(&f, &walk), Step::Networks);
        f.networks = 1;
        walk.pass_networks();
        assert_eq!(step(&f, &walk), Step::Key);
        walk.pass_key();
        assert_eq!(step(&f, &walk), Step::Finished);
    }

    #[test]
    fn the_improv_network_does_not_skip_the_networks_step() {
        let mut f = facts(true, true);
        f.networks = 1;
        let walk = Walk {
            active: true,
            ..Walk::default()
        };
        assert_eq!(step(&f, &walk), Step::Networks);
    }

    #[test]
    fn a_key_already_set_skips_the_key_step() {
        let mut f = facts(true, true);
        f.key = true;
        let mut walk = Walk::begin(&facts(false, false));
        walk.pass_networks();
        assert_eq!(step(&f, &walk), Step::Finished);
    }

    #[test]
    fn whatever_is_set_the_password_comes_first() {
        for zone in [false, true] {
            for done in [false, true] {
                for networks in [0, 2] {
                    for key in [false, true] {
                        let f = Facts {
                            password: false,
                            zone,
                            networks,
                            key,
                            done,
                        };
                        let mut walk = Walk::begin(&f);
                        walk.pass_networks();
                        walk.pass_key();
                        assert_eq!(step(&f, &walk), Step::Password);
                        assert!(!gate_open(&f));
                    }
                }
            }
        }
    }

    #[test]
    fn a_device_updated_without_a_password_is_asked_first_then_has_its_page() {
        let mut f = Facts {
            zone: true,
            networks: 2,
            key: true,
            done: false,
            password: false,
        };
        let mut walk = Walk::begin(&f);
        assert_eq!(step(&f, &walk), Step::Password);
        f.password = true;
        assert_eq!(step(&f, &walk), Step::Networks);
        assert!(to_store(&f));
        walk.pass_networks();
        assert_eq!(step(&f, &walk), Step::Finished);
    }

    #[test]
    fn a_device_with_password_and_zone_is_not_walked() {
        let f = facts(true, true);
        assert!(reached(&f));
        assert_eq!(step(&f, &Walk::begin(&f)), Step::Finished);
    }

    #[test]
    fn the_zone_before_the_password_still_asks_the_password() {
        let f = facts(false, true);
        assert_eq!(step(&f, &Walk::begin(&f)), Step::Password);
        assert!(!reached(&f));
    }

    #[test]
    fn done_follows_the_password_and_the_zone_in_either_order() {
        for password_first in [true, false] {
            let mut f = Facts::default();
            if password_first {
                f.password = true;
            } else {
                f.zone = true;
            }
            assert!(!reached(&f) && !to_store(&f));
            if password_first {
                f.zone = true;
            } else {
                f.password = true;
            }
            assert!(reached(&f) && to_store(&f));
        }
    }

    #[test]
    fn done_stays_after_the_password_is_cleared() {
        let mut f = Facts {
            password: true,
            zone: true,
            done: true,
            ..Facts::default()
        };
        assert!(!to_store(&f));
        f.password = false;
        assert!(reached(&f));
        assert!(!gate_open(&f));
        assert_eq!(step(&f, &Walk::begin(&f)), Step::Password);
        f.password = true;
        assert_eq!(step(&f, &Walk::begin(&f)), Step::Finished);
    }

    #[test]
    fn step_numbers() {
        let all = [Step::Password, Step::Zone, Step::Networks, Step::Key];
        for (i, s) in all.into_iter().enumerate() {
            assert_eq!(s.number(), Some(i as u8 + 1));
        }
        assert_eq!(Step::Finished.number(), None);
    }
}
