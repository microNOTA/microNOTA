// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The USB drive in the application: when the card is offered to a
//! computer, what the screen shows meanwhile and what the device does when it ends. The chip's side (`nota_platform::usbdrive`) and the store thread are
//! the executor's: the application sees four events and two commands.
//!
//! **Start.** `Event::Drive(Host)` says a computer sends frames (the executor's start-of-frame wait, never polling). A product build
//! ([`DriveMode::Automatic`]) starts the drive at once when everything holds and otherwise when it does: the first setup is done, the lock is
//! open, the card was read, and no recording, playback, session, look, install, web mode or write of the agenda runs; a developer build
//! ([`DriveMode::Row`]) ignores the computer and starts only from the `USB DRIVE` row of `ADVANCED ›` under the same conditions. The start
//! enters `Screen::Drive` and sends `DriveCmd::Start`; the answer is `Started(Running(card))` (the screen is drawn from the card's sizes) or
//! `Started(Refused(mount))` (the executor put the card back).
//!
//! **While it runs** nothing touches the card: no session, no reminder alert, no agenda load, no sleep (no `Timer::Idle` on the screen). No button is
//! labelled; the recording gesture answers `Eject first`, the other presses do nothing.
//!
//! **End.** `Ended(Ejected | Unplugged)` (the platform's end rule, passed on by a thread: its hook runs in the `esp_timer` task) sends
//! `DriveCmd::Stop(end)`; the executor stops the drive, mounts the card again and answers `Stopped(mount)`. Then the application forgets what it
//! read from the card (`agenda_reset`), shows Home, loads the list again (memos the computer deleted are gone) and asks for the scan of the card
//! file (`scan_card`); `Repaired` adds the toast `Card repaired` after the list, `Failed` leaves the card as missing
//! (`drive_mount_failed`; the Format offer belongs to the card screen that reads it). Files the computer put in the folders are read only by
//! the readers of the formats the device knows: this module opens none.

use super::{dismisses_toast, AgendaState, App, Effect, Screen};
use crate::gesture::{Gesture, GestureKind, Target};
use crate::list::Select;
use crate::setup::{self, Facts};
use crate::time::Millis;
use crate::usbdrive::End;
use crate::view::{DriveView, PlayState, ToastKind};

/// What the build offers (a build setting, `App::set_drive`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveMode {
    /// A product build: the drive starts by itself when a computer is connected and the device is idle.
    Automatic,
    /// A developer build (`dev-console`): the console stays, the drive starts from the `USB DRIVE` row.
    Row,
}

/// The card as the computer sees it, when the drive started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriveCard {
    /// Free bytes of the volume (the files, decrypted when the card is encrypted).
    pub free: u64,
    /// The volume's size in bytes.
    pub total: u64,
    /// The card is encrypted and the computer sees the decrypted files.
    pub encrypted: bool,
}

/// How the card came back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mount {
    /// Mounted, nothing to repair.
    Ok,
    /// Mounted after the check found and repaired something.
    Repaired,
    /// The file system cannot be mounted: the card counts as missing.
    Failed,
}

/// The answer to [`DriveCmd::Start`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveStart {
    Running(DriveCard),
    /// The drive did not start; the card is given back (mounted as `Mount` says).
    Refused(Mount),
}

/// What reaches the application from the drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveEvent {
    /// A computer sends frames (a charger does not).
    Host,
    Started(DriveStart),
    /// The platform's end rule fired: an eject or a pulled cable.
    Ended(End),
    /// The answer to [`DriveCmd::Stop`]: the card is mounted again, or not.
    Stopped(Mount),
}

/// What the application asks of the executor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveCmd {
    /// The store thread unmounts the FAT and releases the card; the drive starts over the volume; answered with `DriveEvent::Started`.
    Start,
    /// The drive stops, the card is mounted again and its file system checked; answered with `DriveEvent::Stopped`. After an eject the
    /// start-of-frame wait is armed only once the computer is gone, or the drive would start again.
    Stop(End),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Off,
    Starting,
    Running,
    Ending,
}

/// What the application keeps of the drive.
#[derive(Debug, Default)]
pub(super) struct DriveFlow {
    mode: Option<DriveMode>,
    phase: Phase,
    /// A computer was seen and the drive has not started for it yet (product builds).
    host: bool,
    /// The `USB DRIVE` row was pressed and the drive has not started yet (developer builds).
    row: bool,
    card: Option<DriveCard>,
    /// The last end left a card that could not be mounted.
    unreadable: bool,
    /// The last end repaired the card: the toast follows the list.
    repaired: bool,
}

impl App {
    /// What the build offers: `None` (the default) has no drive at all. Call before `start`.
    pub fn set_drive(&mut self, mode: Option<DriveMode>) {
        self.drive.mode = mode;
    }

    pub fn drive_mode(&self) -> Option<DriveMode> {
        self.drive.mode
    }

    /// The drive is starting, running or ending: the card is not the device's.
    pub fn drive_active(&self) -> bool {
        self.drive.phase != Phase::Off
    }

    /// The card was read or its refusal was named: the failed mount of the last drive is over.
    pub(super) fn drive_mount_seen(&mut self) {
        self.drive.unreadable = false;
    }

    /// The last drive ended with a card that could not be mounted.
    pub fn drive_mount_failed(&self) -> bool {
        self.drive.unreadable
    }

    /// B long on the `USB DRIVE` row.
    pub(super) fn drive_row(&mut self) {
        if self.drive.mode == Some(DriveMode::Row) {
            self.drive.row = true;
        }
    }

    pub(super) fn on_drive_event(&mut self, now: Millis, event: DriveEvent, fx: &mut Vec<Effect>) {
        match event {
            DriveEvent::Host => {
                if self.drive.mode == Some(DriveMode::Automatic) && self.drive.phase == Phase::Off {
                    self.drive.host = true;
                }
            }
            DriveEvent::Started(start) => self.drive_started(now, start, fx),
            DriveEvent::Ended(end) => {
                if matches!(self.drive.phase, Phase::Starting | Phase::Running) {
                    self.drive.phase = Phase::Ending;
                    fx.push(Effect::Drive(super::DriveCmd::Stop(end)));
                }
            }
            DriveEvent::Stopped(mount) => {
                if self.drive.phase == Phase::Ending {
                    self.drive_finished(now, mount, fx);
                }
            }
        }
    }

    fn drive_started(&mut self, now: Millis, start: DriveStart, fx: &mut Vec<Effect>) {
        match (self.drive.phase, start) {
            (Phase::Starting, DriveStart::Running(card)) => {
                self.drive.phase = Phase::Running;
                self.drive.card = Some(card);
                self.render_if_ready(now, fx);
            }
            (Phase::Starting, DriveStart::Refused(Mount::Ok)) => {
                self.drive.phase = Phase::Off;
                self.show_current(now, fx);
            }
            (Phase::Starting, DriveStart::Refused(mount)) => self.drive_finished(now, mount, fx),
            _ => {}
        }
    }

    /// Runs at the end of every event: a product build starts for the computer that is there, a developer build for the row.
    pub(super) fn drive_settle(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let wanted = match self.drive.mode {
            Some(DriveMode::Automatic) => self.drive.host,
            Some(DriveMode::Row) => self.drive.row,
            None => false,
        };
        if wanted && self.drive_may_start() {
            self.drive.phase = Phase::Starting;
            self.drive.host = false;
            self.drive.row = false;
            self.drive.card = None;
            self.drive.unreadable = false;
            self.enter(now, Screen::Drive, fx);
            fx.push(Effect::Drive(super::DriveCmd::Start));
        }
    }

    /// awake and idle, set up, unlocked, the card read.
    fn drive_may_start(&self) -> bool {
        self.drive.phase == Phase::Off
            && self.card_ok
            && !self.pending_list
            && self.first_run_done()
            && !self.locked()
            && self.drive_screen_free()
            && self.drive_idle()
    }

    /// The screens a drive may take over: not a transition, a question, an alert, the lock's own flow or a web screen.
    fn drive_screen_free(&self) -> bool {
        !super::is_transient(&self.screen)
            && !matches!(
                self.screen,
                Screen::TimeSync
                    | Screen::Standby
                    | Screen::Locked
                    | Screen::Lock
                    | Screen::Hello
                    | Screen::Unsupported
                    | Screen::Reminder { .. }
                    | Screen::Dialog { .. }
                    | Screen::UpdateRun
                    | Screen::Setup { .. }
                    | Screen::WebReady
                    | Screen::Joining
                    | Screen::Drive
            )
    }

    /// No recording, playback, session, look, install, web mode or write that the card would have to finish first.
    fn drive_idle(&self) -> bool {
        let playing = self
            .play
            .as_ref()
            .is_some_and(|play| play.state != PlayState::Stopped || play.starting);
        !(self.rec.is_some()
            || self.is_recording_screen()
            || playing
            || self.web.is_on()
            || self.sync_pending
            || self.web_sync_pending
            || self.joining.is_some()
            || self.tx.is_running()
            || self.org_holds_connection()
            || self.look.busy()
            || self.look.check_pending()
            || self.look.scanning()
            || self.install_running()
            || self.reminder_writing()
            || self.reminder_holds()
            || matches!(self.agenda, AgendaState::Loading(_)))
    }

    /// The first setup is done (`setup::reached`): the drive needs a device that has its password and zone.
    fn first_run_done(&self) -> bool {
        self.first_run_facts().is_some_and(|facts| {
            setup::reached(&Facts {
                zone: self.saved_zone.is_some(),
                ..facts
            })
        })
    }

    /// The card is back (or the start was refused and it is back): what was read from it is forgotten, Home shows and the list is read again.
    fn drive_finished(&mut self, now: Millis, mount: Mount, fx: &mut Vec<Effect>) {
        self.drive.phase = Phase::Off;
        self.drive.card = None;
        self.drive.unreadable = mount == Mount::Failed;
        if self.drive.unreadable {
            self.card_unreadable_after_drive();
        }
        self.drive.repaired = mount == Mount::Repaired;
        self.agenda_reset();
        self.go_home(now, fx);
        self.load_list(now, Select::First, fx);
        self.scan_card(fx);
    }

    /// The list is loaded: `Card repaired` once, after a drive whose end repaired the card.
    pub(super) fn drive_list_loaded(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if std::mem::take(&mut self.drive.repaired) {
            self.show_toast(now, ToastKind::CardRepaired, fx);
        }
    }

    /// The presses on the drive screen: no label works; the recording gesture says why.
    pub(super) fn drive_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        if self.toast.is_some() && dismisses_toast(&gesture) {
            return self.dismiss_toast(now, fx);
        }
        if self.drive.phase == Phase::Running
            && (gesture.target, gesture.kind) == (Target::A, GestureKind::Long)
        {
            self.show_toast(now, ToastKind::EjectFirst, fx);
        }
    }

    /// The drive screen's view; `None` until the drive answered its start.
    pub(super) fn drive_view(&self) -> Option<DriveView> {
        let card = self.drive.card?;
        Some(DriveView {
            free: card.free,
            total: card.total,
            encrypted: card.encrypted,
            battery: self.shown_battery(),
            glyph: Default::default(),
        })
    }
}
