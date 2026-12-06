// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo screen's views in the application: `Main` (the workbench, or the plain memo detail for a memo without a
//! result), the transcript and the summary, switched by the short chord in that order. `Main` at
//! every open.
//!
//! **The transcript** is read once by the `store` thread when its view opens
//! (`TranscriptSlot::want`, one `Effect::Store`), held in the slot and cut into pages with the
//! drawer's measure ([`Pager`]); the view model carries only the page on show. The slot is freed
//! as soon as the view is left, by the chord or by anything that closes the memo screen: the
//! settle at the end of every event checks it, so no exit has to remember it. The press that
//! opens the view waits for the read (`busy()`), so the card is drawn once with its text.
//! **The summary** is built from the memo's result in the agenda (bullets, then tags and people)
//! and cut into pages by the drawer. Both page tables are made for the rail on show and again
//! when the rail changes; the page then keeps the text it started with.
//!
//! **A running playback pauses** when the memo screen leaves `Main`: the cards have no play
//! control, and a running playback would redraw the card every tick.
//!
//! The memo screen's views: `MemoView`, the transcript slot and `Pager` in the App, the page tables,
//! `memo_settle` and `ViewModel::MemoCard`.

use super::{App, Effect, Screen, StoreEvent};
use crate::agenda::model::Agenda;
use crate::format::StatusWord;
use crate::gesture::{Gesture, GestureKind, Target};
use crate::nav::Rail;
use crate::organise::answer::{OrgFailureClass, OrgReason};
use crate::organise::queue::OrgState;
use crate::paging::{
    page_lines, summary_page, PageStart, Pager, Reading, TextBox, TranscriptError, TranscriptSlot,
};
use crate::recording::RecordingId;
use crate::time::Millis;
use crate::transcribe::answer::Class;
use crate::transcribe::session::FailureClass;
use crate::transcribe::state::MemoState;
use crate::view::{CardBody, CardKind, MemoCardView, MemoView, SummaryBlock};

/// What the application keeps of the memo screen's views.
#[derive(Debug, Default)]
pub(super) struct MemoFlow {
    pub(super) view: MemoView,
    slot: TranscriptSlot,
    /// The transcription state of the memo when the slot's read was asked for: a read that found no
    /// text is asked again when the state has changed since.
    asked_in: Option<MemoState>,
    pub(super) pager: Option<Pager>,
    summary: Option<SummaryTable>,
}

/// The summary's blocks and where each page starts, made for `rail`.
#[derive(Debug)]
struct SummaryTable {
    rail: Rail,
    blocks: Vec<SummaryBlock>,
    starts: Vec<PageStart>,
}

impl App {
    /// Gives the application the drawer's metrics of the big card (the firmware passes
    /// `nota_ui::pager()`); until then a card shows its memo's state word.
    pub fn set_pager(&mut self, pager: Pager) {
        self.memo.pager = Some(pager);
    }

    /// The memo whose transcript the application holds, if any: the slot is empty unless the
    /// transcript view is on show (tests).
    pub fn transcript_held(&self) -> Option<RecordingId> {
        self.memo.slot.id()
    }

    /// The view the memo screen shows.
    pub fn memo_view(&self) -> MemoView {
        self.memo.view
    }

    // --- presses ---------------------------------------------------------------------------

    /// The short chord on the memo screen: the next view, on its first page.
    pub(super) fn memo_chord_press(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.play.is_none() {
            return;
        }
        if !self.memo.view.is_card() {
            self.pause_for_dialog(now, fx);
        }
        self.memo.view = self.memo.view.next();
        self.card_ask(fx);
        self.render_if_ready(now, fx);
    }

    /// B short is the next page, A short the previous; the labels give each only
    /// where it acts, and the dispatch has dropped the others.
    pub(super) fn card_gesture(&mut self, gesture: Gesture, fx: &mut Vec<Effect>) {
        let Some((page, pages)) = self.card_place() else {
            return;
        };
        let to = match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => page.saturating_sub(1),
            (Target::B, GestureKind::Short) => (page + 1).min(pages - 1),
            _ => return,
        };
        if to != page {
            self.memo.view = self.memo.view.at(to);
            fx.push(Effect::Render);
        }
    }

    // --- what is shown ---------------------------------------------------------------------

    /// The page on show (clamped) and the page count of the card; `None` on `Main`.
    pub(super) fn card_place(&self) -> Option<(usize, usize)> {
        if self.screen != Screen::MemoDetail || !self.memo.view.is_card() {
            return None;
        }
        let pages = match self.memo.view {
            MemoView::Main => return None,
            MemoView::Transcript { .. } => self.memo.slot.table().1.len(),
            MemoView::Summary { .. } => self
                .memo
                .summary
                .as_ref()
                .map_or(0, |table| table.starts.len()),
        }
        .max(1);
        Some((self.memo.view.page().min(pages - 1), pages))
    }

    /// The transcript is asked for and has not come: the press waits and nothing is drawn.
    pub(super) fn card_loading(&self) -> bool {
        matches!(self.memo.view, MemoView::Transcript { .. })
            && self
                .play
                .as_ref()
                .is_some_and(|play| matches!(self.memo.slot.reading(play.id), Reading::Loading))
    }

    /// A several-page card keeps the expanded rail on its last page, where B has nothing left
    /// to do: the rail follows a card's page count, not its labels.
    pub(super) fn card_keeps_rail(&self) -> bool {
        self.card_place().is_some_and(|(_, pages)| pages > 1)
    }

    /// The card on show.
    pub(super) fn memo_card_view(&self, id: RecordingId) -> Option<MemoCardView> {
        let (page, pages) = self.card_place()?;
        let (kind, body) = match self.memo.view {
            MemoView::Main => return None,
            MemoView::Transcript { .. } => (CardKind::Transcript, self.transcript_body(id, page)),
            MemoView::Summary { .. } => (CardKind::Summary, self.summary_body(id, page)),
        };
        let pages = if matches!(body, CardBody::State(_)) {
            1
        } else {
            pages
        };
        Some(MemoCardView {
            kind,
            body,
            page: if pages == 1 { 0 } else { page },
            pages,
            number: id.number(),
            chord: self.memo.view.chord(),
            chrome: self.chrome(),
        })
    }

    fn transcript_body(&self, id: RecordingId, page: usize) -> CardBody {
        let (text, starts, key) = self.memo.slot.table();
        match (self.memo.slot.reading(id), self.memo.pager, key) {
            (Reading::Failed(TranscriptError::Card), _, _) => {
                CardBody::State(StatusWord::CardError)
            }
            (Reading::Text(_), Some(pager), Some((lines, width))) if !starts.is_empty() => {
                CardBody::Lines(page_lines(text, starts, page, lines, width, pager.measure))
            }
            _ => CardBody::State(self.tx_word(id)),
        }
    }

    fn summary_body(&self, id: RecordingId, page: usize) -> CardBody {
        let has_result = self
            .agenda()
            .is_some_and(|agenda| agenda.memo(id).is_some());
        let Some(table) = self.memo.summary.as_ref().filter(|_| has_result) else {
            return CardBody::State(self.org_word(id));
        };
        if table.blocks.is_empty() {
            return CardBody::State(StatusWord::NoSummary);
        }
        summary_page(&table.blocks, &table.starts, page)
    }

    /// What the memo's transcript is in words, for a card with no text to show.
    fn tx_word(&self, id: RecordingId) -> StatusWord {
        let state = self.tx.queue().state(id);
        if state == MemoState::Queued && self.battery_saver() && !self.tx.is_running() {
            StatusWord::WaitingForSaver
        } else if state == MemoState::Queued {
            StatusWord::queued(self.tx_retry_class(id))
        } else {
            StatusWord::of(state)
        }
    }

    /// Why a queued memo's transcription will be tried again: a memo
    /// that has failed a session, and the class of the step's newest failure (the status view's
    /// last failure, kept across sleep). `None` for a memo not tried yet or whose failure kept no
    /// class, or only the network's (that memo waits for Wi-Fi). The class is the step's newest, not the memo's own: the lines hold only the count.
    pub fn tx_retry_class(&self, id: RecordingId) -> Option<Class> {
        let queue = self.tx.queue();
        if queue.state(id) != MemoState::Queued || queue.fails(id) == 0 {
            return None;
        }
        let failure = self.tx.last_failure()?;
        match failure.class {
            FailureClass::Retry(class) => StatusWord::retry_reason(Some(class)),
            _ => None,
        }
    }

    /// [`App::tx_retry_class`] for the memo's organising.
    pub fn org_retry_class(&self, id: RecordingId) -> Option<Class> {
        if self.org.state(id) != OrgState::Queued || self.org.fails(id) == 0 {
            return None;
        }
        match self.org_flow.last_failure?.class {
            OrgFailureClass::Retry(class) | OrgFailureClass::Memo(OrgReason::Transient(class)) => {
                Some(class)
            }
            _ => None,
        }
    }

    /// What the memo's organising is in words, for a summary card with no result.
    fn org_word(&self, id: RecordingId) -> StatusWord {
        match self.org.state(id) {
            OrgState::Failed(reason) | OrgState::SetAside(reason) => StatusWord::organise(reason),
            OrgState::Working => StatusWord::Organising,
            OrgState::Queued => StatusWord::queued(self.org_retry_class(id)),
            OrgState::NotOrganised | OrgState::Organised => {
                let waits = matches!(
                    self.tx.queue().state(id),
                    MemoState::Queued | MemoState::Working
                );
                if self.organise && waits {
                    StatusWord::WaitingForTranscript
                } else {
                    StatusWord::NotOrganised
                }
            }
        }
    }

    // --- the settle ------------------------------------------------------------------------

    /// Runs at the end of every event, before the rail is judged: the views belong to the memo
    /// screen and are gone with it, the transcript is asked for while its view is on show and
    /// freed when it is not.
    pub(super) fn memo_settle(&mut self, fx: &mut Vec<Effect>) {
        if !matches!(self.screen, Screen::MemoDetail | Screen::Dialog { .. }) {
            self.memo.view = MemoView::Main;
        }
        if !matches!(self.memo.view, MemoView::Transcript { .. }) {
            self.memo.slot.release();
        }
        if !matches!(self.memo.view, MemoView::Summary { .. }) {
            self.memo.summary = None;
        }
        self.card_ask(fx);
        self.card_tables();
    }

    /// Asks the store for the transcript if its view is on show and the slot lacks it. A read that
    /// found no text (the memo was still queued or working) is asked for again once the memo's state
    /// has changed under the open view, so the text shows when it arrives.
    fn card_ask(&mut self, fx: &mut Vec<Effect>) {
        if !matches!(self.memo.view, MemoView::Transcript { .. }) {
            return;
        }
        let Some(id) = self.play.as_ref().map(|play| play.id) else {
            return;
        };
        let state = self.tx.queue().state(id);
        if self.memo.slot.is_failed() && self.memo.asked_in != Some(state) {
            self.memo.slot.release();
        }
        if let Some(cmd) = self.memo.slot.want(id) {
            self.memo.asked_in = Some(state);
            fx.push(Effect::Store(cmd));
        }
    }

    /// The answer of the store: the text goes into the slot and the card is drawn.
    pub(super) fn on_transcript_read(
        &mut self,
        now: Millis,
        event: &StoreEvent,
        fx: &mut Vec<Effect>,
    ) {
        if self.memo.slot.on_read(event) {
            self.card_tables();
            self.render_if_ready(now, fx);
        }
    }

    /// Makes the page table of the view on show for the rail on show, once; a table made for
    /// another rail is made again and the page follows its text.
    pub(super) fn card_tables(&mut self) {
        let Some(pager) = self.memo.pager else {
            return;
        };
        let rail = self.rail;
        match self.memo.view {
            MemoView::Main => {}
            MemoView::Transcript { page } => {
                let TextBox { lines, width } = (pager.text)(rail);
                let (_, old, key) = self.memo.slot.table();
                let anchor = key
                    .filter(|key| *key != (lines, width))
                    .and_then(|_| old.get(page).copied());
                let (_, starts) = self.memo.slot.starts(lines, width, pager.measure);
                let page = match anchor {
                    Some(anchor) => starts.partition_point(|&s| s <= anchor).saturating_sub(1),
                    None => page,
                };
                self.memo.view = MemoView::Transcript {
                    page: page.min(starts.len().saturating_sub(1)),
                };
            }
            MemoView::Summary { page } => {
                let blocks = self.summary_blocks();
                let stale = self
                    .memo
                    .summary
                    .as_ref()
                    .is_none_or(|table| table.rail != rail || table.blocks != blocks);
                if stale {
                    let anchor = self
                        .memo
                        .summary
                        .as_ref()
                        .and_then(|table| table.starts.get(page).copied());
                    let starts = if blocks.is_empty() {
                        Vec::new()
                    } else {
                        (pager.blocks)(rail, &blocks)
                    };
                    let page = match anchor {
                        Some(anchor) => starts.partition_point(|&s| s <= anchor).saturating_sub(1),
                        None => page,
                    };
                    self.memo.view = MemoView::Summary {
                        page: page.min(starts.len().saturating_sub(1)),
                    };
                    self.memo.summary = Some(SummaryTable {
                        rail,
                        blocks,
                        starts,
                    });
                }
            }
        }
    }

    /// The blocks of the open memo's summary: the bullets, then its tags and its people; empty
    /// without a result.
    fn summary_blocks(&self) -> Vec<SummaryBlock> {
        let Some((agenda, id)) = self.agenda().zip(self.play.as_ref().map(|play| play.id)) else {
            return Vec::new();
        };
        blocks_of(agenda, id)
    }
}

/// The summary of memo `id`'s result: one bullet each, then `Tags` and `People`
/// when it has any; nothing for a memo without a result.
fn blocks_of(agenda: &Agenda, id: RecordingId) -> Vec<SummaryBlock> {
    let Some(record) = agenda.memo(id) else {
        return Vec::new();
    };
    let mut blocks: Vec<SummaryBlock> = agenda
        .texts(record.summary)
        .map(|bullet| SummaryBlock::Bullet(bullet.to_string()))
        .collect();
    let tags: Vec<&str> = agenda
        .ids(record.tags)
        .filter_map(|tag| agenda.tag(tag))
        .map(|tag| agenda.text(tag.name))
        .collect();
    if !tags.is_empty() {
        blocks.push(SummaryBlock::Tags(tags.join(", ")));
    }
    let people: Vec<&str> = agenda.texts(record.people).collect();
    if !people.is_empty() {
        blocks.push(SummaryBlock::People(people.join(", ")));
    }
    blocks
}
