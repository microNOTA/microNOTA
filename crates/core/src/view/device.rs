// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The two cards of the Settings rows: the `UPDATE` card's resting state
//! (the offer, or the running version and the last look; A short `START`/`RESUME`, B short `CHECK`) and `ABOUT ›`'s pages (the chip's
//! state and the versions, then the trusted keys, three a page), and the update's run: the confirmation before it and the list of steps
//! while it runs. The `App` works out the local times; the drawers only draw.

use super::ViewModel;
use crate::about::AboutFacts;
use crate::battery::BatteryReading;
use crate::cardcrypt::{bar_segments, CardFormat, Step, Unreadable};
use crate::nav::{self, LabelState, Labels, Rail, Screen};
use crate::settings::sending::Stamp;
use crate::time::LocalTime;
use crate::transcribe::session::Glyph;
use crate::update::flow::ports::Phase;
use crate::update::shown::UpdateShown;
use crate::update::version::Version;

/// The `UPDATE` card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateView {
    pub shown: UpdateShown,
    /// The last look as the card says it (`TODAY 14:02`); `None` before the first look or without a local time.
    pub looked: Option<Stamp>,
    /// The offered release's date in the device's zone (`12 NOV`).
    pub published: Option<LocalTime>,
    pub battery: BatteryReading,
    pub rail: Rail,
    /// The transcription glyph of the header.
    pub glyph: Glyph,
}

impl UpdateView {
    /// What the labels depend on: the offer's A short.
    pub fn label_state(&self) -> LabelState {
        LabelState {
            start: self.shown.start_label(),
            ..LabelState::default()
        }
    }
}

/// The card of `ABOUT ›`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AboutView {
    pub facts: AboutFacts,
    /// The page on show, from 0 (`DEVICE`); always below `facts.pages()`.
    pub page: usize,
    pub battery: BatteryReading,
    pub rail: Rail,
    /// The transcription glyph of the header.
    pub glyph: Glyph,
}

impl AboutView {
    /// What the labels depend on: the page and the page count.
    pub fn label_state(&self) -> LabelState {
        LabelState {
            card: Some((self.page, self.facts.pages())),
            ..LabelState::default()
        }
    }
}

pub use crate::update::updater::BAR_SEGMENTS as UPDATE_SEGMENTS;

/// The update running, as one list of steps: the download with its bar, the check, the keeping of
/// the running version and the restart, on the slim rail like every card. The `Phase` says which step is current and whose the
/// buttons are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateRunView {
    pub phase: Phase,
    /// The version being installed.
    pub to: Version,
    /// The version kept as `OLD.BIN`, the running one.
    pub running: Version,
    /// The download's bytes so far and the image's size (0 while unknown).
    pub done: u64,
    pub total: u64,
    pub battery: BatteryReading,
    /// The transcription glyph of the header.
    pub glyph: Glyph,
}

impl UpdateRunView {
    /// The labels of the phase: until the keeping the owner's recording gesture stops the download (`REC`) and B short stops it
    /// (`STOP`); from the keeping on (`Phase::owns_buttons`) no gesture is labelled.
    pub fn labels(&self) -> Labels {
        nav::labels(
            &Screen::UpdateRun,
            &LabelState {
                run: Some(self.phase),
                ..LabelState::default()
            },
        )
    }

    /// The bar's filled segments of `UPDATE_SEGMENTS`.
    pub fn segments(&self) -> u8 {
        if self.total == 0 {
            return 0;
        }
        let done = u128::from(self.done.min(self.total)) * u128::from(UPDATE_SEGMENTS)
            / u128::from(self.total);
        u8::try_from(done).unwrap_or(UPDATE_SEGMENTS)
    }
}

/// `Install 0.2.0 now?` over the `UPDATE` card: YES and NO as in every dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallDialogView {
    pub version: Version,
    pub under: Box<ViewModel>,
}

/// The card being formatted: a big card, no label works, the bar follows the step the store thread
/// announced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardBusyView {
    pub kind: CardFormat,
    pub step: Step,
    pub battery: BatteryReading,
    /// The transcription glyph of the header.
    pub glyph: Glyph,
}

impl CardBusyView {
    /// The bar's filled segments of ten.
    pub fn segments(&self) -> u8 {
        bar_segments(self.kind, self.step)
    }
}

/// `Erase and encrypt it?` / `Erase and format it?` over the screen that asked: YES and NO as
/// in every dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardDialogView {
    pub kind: CardFormat,
    pub under: Box<ViewModel>,
}

/// "Card not readable": a big card that names the case and offers the two choices; the
/// card on it is not touched and counts as missing. Rail slim: the labels are the screen's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardNotReadableView {
    pub case: Unreadable,
    /// Card encryption is on: the choices are `FORMAT ENCRYPTED` and, for a plain card, `USE PLAIN FOR NOW`; with it off, `FORMAT` and `LEAVE IT`.
    pub encrypted: bool,
    pub battery: BatteryReading,
    /// The transcription glyph of the header.
    pub glyph: Glyph,
}

impl CardNotReadableView {
    /// "Use plain for now" is offered only for a plain card while encryption is on: any other card cannot be mounted as plain.
    pub fn plain_offered(&self) -> bool {
        self.encrypted && self.case == Unreadable::Plain
    }

    /// The format the A short asks about.
    pub fn format(&self) -> CardFormat {
        if self.encrypted {
            CardFormat::Encrypted
        } else {
            CardFormat::Plain
        }
    }

    /// What the labels depend on: whether B short is `PLAIN`.
    pub fn label_state(&self) -> LabelState {
        LabelState {
            plain_offer: self.plain_offered(),
            ..LabelState::default()
        }
    }

    pub fn labels(&self) -> Labels {
        nav::labels(&Screen::CardNotReadable, &self.label_state())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nav::Label;

    fn run(phase: Phase, done: u64, total: u64) -> UpdateRunView {
        UpdateRunView {
            phase,
            to: Version::new(0, 2, 0),
            running: Version::new(0, 1, 0),
            done,
            total,
            battery: BatteryReading::none(),
            glyph: Default::default(),
        }
    }

    /// Until the keeping A long records and B short stops the download; from the keeping on no
    /// gesture is labelled.
    #[test]
    fn the_buttons_are_the_owners_until_the_keeping() {
        for phase in [Phase::Idle, Phase::Downloading, Phase::Checking] {
            let labels = run(phase, 0, 0).labels();
            assert_eq!(labels.a, [None, Some(Label::Rec)], "{phase:?}");
            assert_eq!(labels.b, [Some(Label::Stop), None], "{phase:?}");
        }
        for phase in [Phase::Keeping, Phase::HandingOver, Phase::Trial] {
            assert_eq!(run(phase, 0, 0).labels(), Labels::NONE, "{phase:?}");
        }
    }

    #[test]
    fn the_bar_counts_whole_tenths_and_is_full_only_when_done() {
        let seg = |done, total| run(Phase::Downloading, done, total).segments();
        assert_eq!((seg(0, 0), seg(5, 0)), (0, 0), "an unknown size shows none");
        assert_eq!(seg(0, 1000), 0);
        assert_eq!(seg(99, 1000), 0);
        assert_eq!(seg(100, 1000), 1);
        assert_eq!(seg(999, 1000), 9);
        assert_eq!(seg(1000, 1000), UPDATE_SEGMENTS);
        assert_eq!(
            seg(u64::MAX, 1000),
            UPDATE_SEGMENTS,
            "past the end stays full"
        );
        assert_eq!(seg(u64::MAX - 1, u64::MAX), 9, "no overflow at the top");
    }
}
