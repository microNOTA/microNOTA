// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Drives a button classifier through a script in virtual time, the way the input executor
//! does on the device: every edge at its time, and a tick whenever the classifier's deadline
//! passes.
//!
//! The rig runs `nota_core::gesture::Classifier` (what [`InputRig::new`] builds) or any other
//! [`Classify`] through [`InputRig::with_classifier`].

use nota_core::gesture;
use nota_core::{Button, Clock, Level, Millis};

use crate::clock::SimClock;
use crate::log::Log;
use crate::script::Script;

/// What the rig needs of a classifier.
pub trait Classify {
    type Gesture: Copy;

    fn level(&mut self, now: Millis, button: Button, level: Level) -> Vec<Self::Gesture>;
    fn tick(&mut self, now: Millis) -> Vec<Self::Gesture>;
    fn next_deadline(&self) -> Option<Millis>;
}

impl Classify for gesture::Classifier {
    type Gesture = gesture::Gesture;

    fn level(&mut self, now: Millis, button: Button, level: Level) -> Vec<gesture::Gesture> {
        gesture::Classifier::level(self, now, button, level)
    }

    fn tick(&mut self, now: Millis) -> Vec<gesture::Gesture> {
        gesture::Classifier::tick(self, now)
    }

    fn next_deadline(&self) -> Option<Millis> {
        gesture::Classifier::next_deadline(self)
    }
}

/// A gesture and the virtual time at which the classifier reported it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reported<G = gesture::Gesture> {
    pub at: Millis,
    pub gesture: G,
}

/// A classifier, a clock and (optionally) a log of every gesture it reports.
#[derive(Debug)]
pub struct InputRig<C: Classify = gesture::Classifier> {
    clock: SimClock,
    classifier: C,
    log: Option<Log<C::Gesture>>,
}

impl InputRig {
    /// The classifier of the application (`nota_core::gesture`).
    pub fn new(clock: &SimClock) -> InputRig {
        InputRig::with_classifier(clock, gesture::Classifier::new())
    }
}

impl<C: Classify> InputRig<C> {
    pub fn with_classifier(clock: &SimClock, classifier: C) -> InputRig<C> {
        InputRig {
            clock: clock.clone(),
            classifier,
            log: None,
        }
    }

    pub fn with_log(mut self, log: &Log<C::Gesture>) -> InputRig<C> {
        self.log = Some(log.clone());
        self
    }

    /// The classifier, e.g. to `seed_consumed` a wake press before the script runs.
    pub fn classifier_mut(&mut self) -> &mut C {
        &mut self.classifier
    }

    /// Plays the script and then lets every pending deadline pass. Script times are absolute
    /// virtual times and must not lie before the clock's current time.
    pub fn run(&mut self, script: &Script) -> Vec<Reported<C::Gesture>> {
        let mut out = Vec::new();
        for event in script.events() {
            self.run_deadlines_until(event.at, &mut out);
            self.clock.advance_to(event.at);
            let gestures = self.classifier.level(event.at, event.button, event.level);
            self.report(gestures, &mut out);
        }
        self.run_deadlines_until(Millis::new(u64::MAX), &mut out);
        out
    }

    /// One edge at the current virtual time, for tests that interleave presses with other steps.
    pub fn edge(&mut self, button: Button, level: Level) -> Vec<Reported<C::Gesture>> {
        let now = self.clock.now();
        let gestures = self.classifier.level(now, button, level);
        let mut out = Vec::new();
        self.report(gestures, &mut out);
        out
    }

    /// Moves time to `t`, firing every classifier deadline on the way.
    pub fn advance_to(&mut self, t: Millis) -> Vec<Reported<C::Gesture>> {
        let mut out = Vec::new();
        self.run_deadlines_until(t, &mut out);
        self.clock.advance_to(t);
        out
    }

    pub fn next_deadline(&self) -> Option<Millis> {
        self.classifier.next_deadline()
    }

    fn run_deadlines_until(&mut self, limit: Millis, out: &mut Vec<Reported<C::Gesture>>) {
        while let Some(deadline) = self.classifier.next_deadline() {
            if deadline > limit {
                return;
            }
            self.clock.advance_to(deadline);
            let at = self.clock.now();
            let gestures = self.classifier.tick(at);
            self.report(gestures, out);
            if self.classifier.next_deadline() == Some(deadline) {
                return;
            }
        }
    }

    fn report(&self, gestures: Vec<C::Gesture>, out: &mut Vec<Reported<C::Gesture>>) {
        let at = self.clock.now();
        for gesture in gestures {
            if let Some(log) = &self.log {
                log.record(gesture);
            }
            out.push(Reported { at, gesture });
        }
    }
}
