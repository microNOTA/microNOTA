// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! No event, effect or change that can carry the API key prints it, in any
//! `Debug` form (the `trace` build and the panic hook print them).

use nota_core::settings::{validate_key, SettingsChange};
use nota_core::web::{Ticket, WebEvent};
use nota_core::{Effect, Event};

const KEY: &str = "sk-proj-Zq3x9TESTKEYnotreal0123456789";

fn change() -> SettingsChange {
    match validate_key(KEY) {
        Ok(key) => SettingsChange::SetApiKey(key),
        Err(e) => unreachable!("the test key is valid: {e}"),
    }
}

fn assert_hidden(what: &str, text: &str) {
    for piece in [KEY, "Zq3x9", "TESTKEY", "0123456789", "sk-proj"] {
        assert!(!text.contains(piece), "{what} shows {piece:?}: {text}");
    }
}

#[test]
fn nothing_that_carries_the_key_prints_it() {
    let web = WebEvent::Settings {
        ticket: Ticket::new(7),
        change: change(),
    };
    let printed = [
        ("the change", format!("{:?} {:#?}", change(), change())),
        ("the web event", format!("{web:?} {web:#?}")),
        (
            "the event",
            format!(
                "{:?} {:#?}",
                Event::Web(web.clone()),
                Event::Web(web.clone())
            ),
        ),
        (
            "the effect",
            format!(
                "{:?} {:#?}",
                Effect::PersistSettings(change()),
                Effect::PersistSettings(change())
            ),
        ),
        (
            "a list of them",
            format!("{:?}", vec![Event::Web(web.clone()), Event::Web(web)]),
        ),
    ];
    for (what, text) in printed {
        assert_hidden(what, &text);
        assert!(text.contains("***"), "{what}: {text}");
    }
}

const TRANSCRIPT: &str = "the secret plan is at noon";

/// Transcript text is not printed either, by the events and effects that carry it.
#[test]
fn nothing_that_carries_a_transcript_prints_it() {
    use nota_core::app::StoreEvent;
    use nota_core::app::{StoreCmd, TxEvent};
    use nota_core::transcribe::answer::Outcome;
    use nota_core::transcribe::preview::Excerpt;
    use nota_core::transcribe::session::TxStore;
    use nota_core::view::Preview;
    use nota_core::RecordingId;

    let id = RecordingId::new(7).unwrap_or(RecordingId::FIRST);
    let event = Event::Tx(TxEvent::Answer {
        id,
        part: 0,
        parts: 1,
        outcome: Outcome::Text(TRANSCRIPT.to_string()),
        usage: nota_core::usage::Usage::ZERO,
    });
    let effect = Effect::Store(StoreCmd::Tx(TxStore::WriteTranscript(
        id,
        TRANSCRIPT.to_string(),
    )));
    let read = Event::Store(StoreEvent::Preview(id, Excerpt::new(TRANSCRIPT)));
    let shown = Preview::Text(Excerpt::new(TRANSCRIPT));
    for (what, text) in [
        ("the preview read", format!("{read:?} {read:#?}")),
        ("the preview shown", format!("{shown:?} {shown:#?}")),
        ("the answer", format!("{event:?} {event:#?}")),
        ("the write", format!("{effect:?} {effect:#?}")),
        (
            "the outcome",
            format!("{:?}", Outcome::Text(TRANSCRIPT.into())),
        ),
    ] {
        assert!(
            !text.contains("secret") && !text.contains("noon"),
            "{what}: {text}"
        );
        assert!(text.contains("bytes"), "{what} names the size: {text}");
    }
}
