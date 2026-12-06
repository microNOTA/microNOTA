// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The page's **Send test** as the application keeps it:
//! where the test stands and, when it ended, its class and the HTTP status. RAM only:
//! the result is read by `GET /settings/outlet/test` and forgotten at the next boot. The test is
//! not a delivery: it is never in the outbox and never counted as a try.
//!
//! `SendTest` and `TestDone` live in RAM; the request is `Sent::Test`, `Ask::Test` and `TxCmd::Test`, with
//! `OutletWork { test, stopped }`; `GET` and `POST /settings/outlet/test` in `nota-web` start it.

use super::answer::Class;

/// How the test ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestDone {
    /// The receiver answered (or the transport failed: `status` is `None`).
    Answered { class: Class, status: Option<u16> },
    /// No request went out: the session did not start or ended first (no network, a low
    /// battery, the awake limit).
    NotSent,
}

/// Where the test stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SendTest {
    /// Not pressed since the boot.
    #[default]
    Idle,
    /// Pressed; a session starts or has not reached the outlet yet.
    Waiting,
    /// The request is out.
    Sending,
    Done(TestDone),
}

impl SendTest {
    /// A test is under way: a second press is refused until it ends.
    pub const fn is_running(self) -> bool {
        matches!(self, SendTest::Waiting | SendTest::Sending)
    }

    /// The session ended: a test that never went out says so.
    pub const fn session_ended(self) -> SendTest {
        if self.is_running() {
            SendTest::Done(TestDone::NotSent)
        } else {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outlet::answer::Problem;

    #[test]
    fn a_test_under_way_ends_as_not_sent_with_its_session() {
        assert_eq!(
            SendTest::Waiting.session_ended(),
            SendTest::Done(TestDone::NotSent)
        );
        assert_eq!(
            SendTest::Sending.session_ended(),
            SendTest::Done(TestDone::NotSent)
        );
        let done = SendTest::Done(TestDone::Answered {
            class: Class::Problem(Problem::Token),
            status: Some(401),
        });
        assert_eq!(done.session_ended(), done);
        assert_eq!(SendTest::Idle.session_ended(), SendTest::Idle);
    }

    #[test]
    fn only_waiting_and_sending_run() {
        assert!(SendTest::Waiting.is_running());
        assert!(SendTest::Sending.is_running());
        assert!(!SendTest::Idle.is_running());
        assert!(!SendTest::Done(TestDone::NotSent).is_running());
    }
}
