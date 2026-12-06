// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The delete dialog and the delete.
//!
//! The dialog opens over the Memos screen or the memo detail and pauses a running playback. Only
//! a confirming press deletes: the audio is stopped first and the file is deleted when the audio
//! is closed, so the file is not removed while the reader still has it open.

use super::{App, AudioCmd, Effect, Screen, StoreEvent};
use crate::agenda::edit::MemoItems;
use crate::gesture::{Gesture, GestureKind, Target};
use crate::list::Select;
use crate::nav::{DialogKind, Place};
use crate::params::P_DIALOG_GUARD;
use crate::time::Millis;
use crate::view::ToastKind;

impl App {
    /// B long on the memo detail's `DELETE` item: the question. A running playback
    /// is paused while it is open.
    pub(super) fn open_delete_dialog(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let id = match self.screen {
            Screen::MemoDetail => self.play.as_ref().map(|play| play.id),
            _ => self.list.selected_id(),
        };
        let Some(id) = id else {
            return;
        };
        self.pause_for_dialog(now, fx);
        self.dialog_subject = Some(id);
        let under = Box::new(self.path.current().clone());
        let dialog = Screen::Dialog {
            kind: DialogKind::Delete,
            under,
        };
        self.enter_with(now, dialog, false, fx);
        fx.push(Effect::Render);
    }

    /// The presses on the dialog: A short is YES unless its press began within
    /// `P_DIALOG_GUARD` of the dialog's appearing (a quick run of taps must not answer a
    /// question nobody has seen); B short and A long are NO at once.
    pub(super) fn dialog_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        if let Some(target) = self.dialog_target() {
            return self.target_dialog_gesture(now, gesture, target, fx);
        }
        if let Screen::Dialog { kind, .. } = self.screen {
            if kind == DialogKind::Install {
                return self.install_dialog_gesture(now, gesture, fx);
            }
            if matches!(kind, DialogKind::CardEncrypt | DialogKind::CardPlain) {
                return self.trouble_dialog_gesture(now, gesture, kind, fx);
            }
            if kind.is_reset() {
                return self.reset_dialog_gesture(now, gesture, kind, fx);
            }
        }
        let second = matches!(
            self.screen,
            Screen::Dialog {
                kind: DialogKind::DeleteItems { .. },
                ..
            }
        );
        match (gesture.target, gesture.kind) {
            (Target::A, GestureKind::Short) => {
                if gesture.pressed_at.saturating_since(self.entered) >= P_DIALOG_GUARD {
                    self.confirm_delete(now, second.then_some(false), fx);
                }
            }
            // the second question: NO keeps the items and still deletes the memo; A long
            // leaves the whole delete
            (Target::B, GestureKind::Short) if second => self.confirm_delete(now, Some(true), fx),
            (Target::B, GestureKind::Short) | (Target::A, GestureKind::Long) => {
                self.cancel_dialog(now, fx);
            }
            _ => {}
        }
    }

    /// YES: the audio is stopped first (where it is open), the file is deleted when the audio is
    /// closed.
    ///
    /// `keep` is the answer to the second question when it was asked; a memo that made
    /// tasks or events asks it first.
    fn confirm_delete(&mut self, now: Millis, keep: Option<bool>, fx: &mut Vec<Effect>) {
        let Some(id) = self.dialog_subject else {
            return;
        };
        if keep.is_none() {
            if let Some(items) = self.delete_items_of(id) {
                return self.ask_delete_items(now, items, fx);
            }
        }
        self.dialog_subject = None;
        self.set_delete_keep(keep);
        let open = self.play.as_ref().is_some_and(|play| play.audio_open());
        if open {
            fx.push(Effect::Audio(AudioCmd::Stop));
        } else {
            self.send_delete(id, fx);
        }
        self.deleting = Some((id, !open));
        self.enter(now, Screen::Deleting, fx);
    }

    /// The second question over the same screen: `Also delete 2 tasks, 1 event?`.
    fn ask_delete_items(&mut self, now: Millis, items: MemoItems, fx: &mut Vec<Effect>) {
        let Screen::Dialog { under, .. } = self.screen.clone() else {
            return;
        };
        let kind = DialogKind::DeleteItems {
            tasks: items.tasks,
            events: items.events,
        };
        self.enter_with(now, Screen::Dialog { kind, under }, false, fx);
        fx.push(Effect::Render);
    }

    /// The memo's record or its files could not be removed: the list comes back with a toast.
    pub(super) fn delete_aborted(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.screen == Screen::Deleting {
            self.delete_over(now, Select::Keep, Some(ToastKind::DeleteFailed), fx);
        }
    }

    /// NO, or `P_DELETE_TIMEOUT` without an answer: nothing is deleted and the screen the dialog
    /// was opened from comes back, a paused playback still paused.
    pub(super) fn cancel_dialog(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let Screen::Dialog { under, .. } = self.screen.clone() else {
            return;
        };
        self.dialog_subject = None;
        self.nav.dialog_over();
        self.enter_with(now, under.screen, false, fx);
        self.render_if_ready(now, fx);
    }

    fn send_delete(&mut self, id: crate::recording::RecordingId, fx: &mut Vec<Effect>) {
        let keep = self.take_delete_keep();
        self.delete_files(id, super::page::Deleter::Device, keep, fx);
    }

    /// The audio is closed: now the file may be deleted.
    pub(super) fn delete_after_stop(&mut self, fx: &mut Vec<Effect>) {
        if let Some((id, false)) = self.deleting {
            self.deleting = Some((id, true));
            self.send_delete(id, fx);
        }
    }

    /// Answers of the store about a delete: the memo list comes back with the
    /// neighbor of the deleted recording selected, or with a toast when the file could not be
    /// removed.
    pub(super) fn on_delete_store(
        &mut self,
        now: Millis,
        event: &StoreEvent,
        fx: &mut Vec<Effect>,
    ) {
        if self.screen != Screen::Deleting {
            return;
        }
        match *event {
            StoreEvent::Deleted(id) => self.delete_over(now, Select::Neighbor(id), None, fx),
            StoreEvent::DeleteFailed => {
                self.delete_over(now, Select::Keep, Some(ToastKind::DeleteFailed), fx);
            }
            _ => {}
        }
    }

    fn delete_over(
        &mut self,
        now: Millis,
        select: Select,
        toast: Option<ToastKind>,
        fx: &mut Vec<Effect>,
    ) {
        self.deleting = None;
        self.play = None;
        if self.path.current().screen == Screen::MemoDetail {
            self.path.pop();
            // a detail that a recording opened sits on the place the capture started from: the
            // delete still returns to the memo list
            if self.path.current().screen != Screen::Memos {
                self.path.push(Place::new(Screen::Memos));
            }
        }
        self.load_list(now, select, fx);
        self.show_current(now, fx);
        if let Some(kind) = toast {
            self.show_toast(now, kind, fx);
        }
    }
}
