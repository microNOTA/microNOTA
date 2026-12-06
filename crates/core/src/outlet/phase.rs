// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the session's outlet phase and the threads say to each other.
//! Pure values: the machine that uses them is
//! `transcribe::session` (`session/outlet.rs`), the `app` carries them to the `store` and `tx`
//! threads.
//!
//! The order of one phase: `TxCmd::Close` and the `org` thread's end, then per request the
//! `store` builds the body ([`Ask`], `OutletEvent::Built`), the `tx` thread sends it
//! (`TxCmd::Deliver`, `Audio` or `Pull`) and answers with a [`Reply`], and the answer is recorded
//! by the `store` ([`Settle`]). Nothing here holds a URL, a token or an event: `Debug` of a body
//! prints its size.
//!
//! Audio: `AudioRequest{id, meta}`, `Ask::Audio`, `OutletWork.audio`, and with them
//! `OutletStore::DropAudio`, `OutletEvent::BuiltAudio`, `TxCmd::Audio(AudioRequest)`, `Sync::built_audio`,
//! `derive::AudioPlan` with `Ctx::audio_plan`, and `Entry::audio(memo, recorded_line, size, at)`. The module
//! is what the machine, the `store` and the `tx` thread say to each other: `OutletWork`, `Request`/`Body`,
//! `Reply`, `Sent`, `Ask`, `Settle`, `OutletOut`.

use std::fmt;
use std::sync::Arc;

use super::answer::{Answer, Class};
use super::wire::CommandBatch;
use crate::recording::RecordingId;

/// What the outlet has to do in a session, as the `app` knows it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OutletWork {
    /// `OUTLET` is on, the URL and the token are set and no problem stops the deliveries.
    pub ready: bool,
    /// Lines or audio wait in the outbox (or an append is on its way to it).
    pub pending: bool,
    /// The **pull** switch.
    pub pull: bool,
    /// The page's **Send test** waits: it needs the URL and the token
    /// only, not the switch and not a clear outbox.
    pub test: bool,
    /// `ready` but for a problem that stops the deliveries: a test that passes lifts it, and the
    /// phase then goes on to the deliveries.
    pub stopped: bool,
    /// A capture runs while web mode is on: the outlet waits, as the organiser does.
    /// The phase holds before its next request, and a request in flight
    /// is dropped without a try.
    pub capture: bool,
    /// Web mode has just reached the home network (set for that one trigger only): the pull
    /// alone is a reason for this session.
    pub web_start: bool,
    /// **Send audio** is on: the phase asks for audio entries after the deliveries.
    /// With it off it does not, and none waits (turning it off drops them).
    pub audio: bool,
}

impl OutletWork {
    /// A reason to start a session: something to send, the page's test, or the pull
    /// at web mode's start. A pull alone is none anywhere else.
    pub const fn starts(self) -> bool {
        self.test || (self.ready && (self.pending || (self.web_start && self.pull)))
    }

    /// A session that runs anyway reaches the outlet: the test, something to send, or a pull
    /// not yet done.
    pub const fn due(self, pulled: bool) -> bool {
        self.test || (self.ready && (self.pending || (self.pull && !pulled)))
    }

    /// The phase may go on to the deliveries after a test that passed.
    pub const fn delivers_after_test(self) -> bool {
        self.ready || self.stopped
    }
}

/// A request body, shared between the `store` thread that built it and the `tx` thread that
/// sends it. `Debug` prints the size.
#[derive(Clone, PartialEq, Eq)]
pub struct Body(Arc<[u8]>);

impl Body {
    pub fn new(bytes: Vec<u8>) -> Body {
        Body(bytes.into())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Body({} B)", self.0.len())
    }
}

/// A request ready to go: a delivery or a pull alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub body: Body,
    /// Entries in its `events` (the gap record counts).
    pub events: u32,
    /// The request asks for the pull: its answer may carry commands.
    pub pull: bool,
}

/// An audio request ready to go: the `meta` part the `store` built from the
/// entry; the `tx` thread reads the recording itself, in pieces, and knows its size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioRequest {
    pub id: RecordingId,
    /// The `meta` part's JSON (`AudioMeta`).
    pub meta: Body,
}

/// What a request was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sent {
    Delivery,
    /// The recording's audio.
    Audio(RecordingId),
    /// A pull alone.
    Pull,
    /// The page's **Send test**: not in the outbox, answered like a delivery but
    /// never counted as one.
    Test,
}

/// The `tx` thread's report of one outlet request: the class of what came back, never the body.
/// The executor classifies with `outlet::answer::{classify, classify_audio, classify_failure}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub sent: Sent,
    pub answer: Answer,
    /// The HTTP status, `None` when there was no answer.
    pub status: Option<u16>,
}

/// What the `store` is asked to build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// The next batch of lines. `pull`: the pull is due and no request of this session carried it,
    /// so the last batch does.
    Delivery { pull: bool },
    /// A pull alone (no delivery carried it).
    Pull,
    /// The next audio entry: the `app` answers `None` itself while **send audio**
    /// is off, so the switch is looked at again before every request.
    Audio,
    /// The test request: the `app` builds it itself (no line is read, nothing is kept).
    Test,
}

/// How a request ended, for the `store` to record (outbox, last result, problem).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settle {
    pub sent: Sent,
    pub class: Class,
    pub status: Option<u16>,
}

/// One thing the outlet phase wants done besides the `tx` thread's requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutletOut {
    /// The `store` builds the next request (`OutletEvent::Built`).
    Build(Ask),
    /// The `store` records the answer.
    Settle(Settle),
    /// The pull's commands, applied by the `app`.
    Commands(CommandBatch),
    /// The session's end: the `store` finishes a rewrite a card error left (`Outbox::tidy`).
    Tidy,
    /// A capture dropped the test request in flight: the page's test waits again and goes out
    /// when the capture ends.
    TestWaits,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_something_to_send_starts_a_session() {
        let work = |ready, pending, pull| OutletWork {
            ready,
            pending,
            pull,
            ..OutletWork::default()
        };
        assert!(work(true, true, false).starts());
        assert!(!work(true, false, true).starts(), "a pull alone");
        assert!(!work(false, true, true).starts(), "not ready");
    }

    #[test]
    fn web_mode_s_start_makes_the_pull_a_reason_for_its_session() {
        let work = OutletWork {
            ready: true,
            pull: true,
            web_start: true,
            ..OutletWork::default()
        };
        assert!(work.starts(), "web mode's start pulls");
        assert!(
            !OutletWork {
                pull: false,
                ..work
            }
            .starts(),
            "pull off"
        );
        assert!(
            !OutletWork {
                ready: false,
                ..work
            }
            .starts(),
            "not ready"
        );
        assert!(!OutletWork {
            web_start: false,
            ..work
        }
        .starts());
    }

    #[test]
    fn a_session_that_runs_reaches_the_outlet_for_lines_or_a_pull_not_yet_done() {
        let work = OutletWork {
            ready: true,
            pending: false,
            pull: true,
            ..OutletWork::default()
        };
        assert!(work.due(false));
        assert!(!work.due(true), "the pull is done");
        let none = OutletWork {
            pull: false,
            ..work
        };
        assert!(!none.due(false));
        let lines = OutletWork {
            pending: true,
            ..none
        };
        assert!(lines.due(true));
        assert!(!OutletWork {
            ready: false,
            ..lines
        }
        .due(false));
    }

    #[test]
    fn a_test_starts_a_session_and_is_due_without_a_clear_outbox() {
        let test = OutletWork {
            test: true,
            ..OutletWork::default()
        };
        assert!(test.starts(), "not ready, nothing waiting");
        assert!(test.due(true));
        assert!(
            !test.delivers_after_test(),
            "the switch is off: no deliveries"
        );
        let stopped = OutletWork {
            stopped: true,
            ..test
        };
        assert!(stopped.delivers_after_test(), "a problem a test lifts");
    }

    #[test]
    fn a_body_prints_its_size_only() {
        let body = Body::new(b"{\"secret\":1}".to_vec());
        let text = format!("{body:?}");
        assert_eq!(text, "Body(12 B)");
    }
}
