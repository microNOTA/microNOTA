// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Web mode inside the application (`Setup`, `Joining`, `WebReady`): the short chord on Home, the setup, hotspot, joining and ready
//! screens, and the screen rules for what [`WebMode`] reports.
//!
//! [`WebMode`] decides when the radio runs; this file decides what the screen does about it. A
//! web screen replaces only a navigation screen or another web screen (and the boot screen of a
//! power-on that waits for the hotspot): a join result during a capture, a playback, a dialog or
//! a transition changes the header icon only. The web screens do not touch the path: they
//! leave to Home.
//!
//! The joining screen's A long is `Label::Cancel` (`joining_gesture`, `cancel_radio_start`):
//! `Sync::user_cancelled` (`EndReason::Cancelled`, as the awake limit), then `WebMode::cancel`
//! (`NetCmd::Stop`, no `ShowList`), then `back()` to the screen web mode was started from;
//! `Joining` no longer has Home's labels, so no recording starts there and its rail is slim from
//! the first frame. `App::joining` is cleared in `web_ended` (`busy_now` reads it).

use super::{App, Effect, Screen};
use crate::gesture::{Gesture, GestureKind, Target};
use crate::time::Millis;
use crate::view::{JoiningView, SetupPage, SetupView, ToastKind, ViewModel, WebReadyView};
use crate::web::{HotspotReason, NetEvent, WebMessage, WebMode, WebOutput, WebState};

impl App {
    /// A power-on of a device that is not set up: setup mode starts, and the setup screen is the
    /// first frame; the list is loaded meanwhile.
    pub(super) fn start_setup_mode(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.setup_at_boot = true;
        self.web_step(now, fx, |web| web.power_on_unconfigured(now));
    }

    /// Runs one input of [`WebMode`] and applies what it reports. Showing or removing the header
    /// icon is a visible change of the screens that show it.
    pub(super) fn web_step(
        &mut self,
        now: Millis,
        fx: &mut Vec<Effect>,
        input: impl FnOnce(&mut WebMode) -> Vec<WebOutput>,
    ) {
        let icon = self.web.icon();
        for out in input(&mut self.web) {
            self.on_web_output(now, out, fx);
        }
        if self.web.icon() != icon && self.shows_web_state() {
            fx.push(Effect::Render);
        }
    }

    /// What the `net` thread reports to web mode. The name in use may come after the join (a
    /// conflict is found later): the ready screen shows the new one. Web mode
    /// reaching the home network starts a transcription session.
    pub(super) fn web_net(&mut self, now: Millis, event: NetEvent, fx: &mut Vec<Effect>) {
        let renamed = matches!(event, NetEvent::MdnsName(_));
        if let NetEvent::Joined { ssid, .. } = &event {
            if self.web.is_on() {
                self.joined = Some(ssid.clone());
            }
        }
        let before = self.web.state();
        self.web_step(now, fx, |web| web.net(now, event));
        if renamed && self.screen == Screen::WebReady {
            fx.push(Effect::Render);
        }
        if before != WebState::Home && self.web.state() == WebState::Home {
            self.tx_web_home(now, fx);
        }
    }

    /// Every battery measurement while web mode runs checks the floor: the web tick
    /// measures every `K_WEB_TICK`, and each drawn screen measures too.
    pub(super) fn check_web_floor(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if self.web.is_on() {
            let battery = self.battery.reading().percent();
            self.web_step(now, fx, |web| web.battery(battery));
        }
    }

    /// The `WEB UI` row and `STOP` on the web screens: starts web mode when it is off, stops it
    /// when it runs.
    pub(super) fn toggle_web(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let networks = self.networks.clone();
        let battery = self.battery.reading().percent();
        self.web_step(now, fx, |web| web.toggle(now, &networks, battery));
    }

    /// The short chord on Home and the `WEB` shortcut: starts web mode when it is
    /// off; while it runs, shows its screen again (the setup or hotspot screen with the password,
    /// the web ready screen with the address, the joining screen while it joins).
    pub(super) fn web_combo(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let has_ap = self.web.ap().is_some();
        match self.web.state() {
            WebState::Off | WebState::Ending => self.toggle_web(now, fx),
            WebState::Hotspot(kind) if has_ap => self.show_setup(now, kind, SetupPage::Join, fx),
            WebState::SetupJoining if has_ap => {
                self.show_setup(now, HotspotReason::Setup, SetupPage::Join, fx);
            }
            WebState::Home if self.web.addr().is_some() => {
                self.enter(now, Screen::WebReady, fx);
                fx.push(Effect::Render);
            }
            WebState::Joining if self.joining.is_some() => {
                self.enter(now, Screen::Joining, fx);
                fx.push(Effect::Render);
            }
            _ => {}
        }
    }

    fn on_web_output(&mut self, now: Millis, out: WebOutput, fx: &mut Vec<Effect>) {
        match out {
            WebOutput::Net(cmd) => self.web_net_cmd(now, cmd, fx),
            WebOutput::QueryActivity => fx.push(Effect::QueryActivity),
            WebOutput::MeasureBattery => fx.push(Effect::MeasureBattery),
            WebOutput::ShowSetup(kind) => {
                if self.may_show_web_screen() {
                    self.setup_at_boot = false;
                    self.show_setup(now, kind, SetupPage::Join, fx);
                }
            }
            WebOutput::ShowJoining(ssid) => {
                self.joining = Some(ssid);
                if self.may_show_web_screen() {
                    self.enter(now, Screen::Joining, fx);
                    fx.push(Effect::Render);
                }
            }
            WebOutput::ShowReady => {
                if self.may_show_web_screen() {
                    self.enter(now, Screen::WebReady, fx);
                    fx.push(Effect::Render);
                }
            }
            WebOutput::ShowList => self.leave_web_screen(now, fx),
            WebOutput::Message(message) => self.web_message(now, message, fx),
            WebOutput::Ended => self.web_ended(now, fx),
        }
    }

    /// Where a web screen may appear: in place of a navigation screen or of another web screen,
    /// and as the first frame of a power-on in setup mode.
    fn may_show_web_screen(&self) -> bool {
        matches!(
            self.screen,
            Screen::Home
                | Screen::Menu
                | Screen::Memos
                | Screen::Tasks
                | Screen::Calendar
                | Screen::Projects
                | Screen::Settings(_)
                | Screen::Joining
                | Screen::WebReady
                | Screen::Setup { .. }
        ) || (self.screen == Screen::Boot && self.setup_at_boot)
    }

    /// The screens that show the state of web mode: the icon of Home, the list and the detail,
    /// the `WIFI` and `WEB UI` rows of Settings.
    fn shows_web_state(&self) -> bool {
        match self.screen {
            Screen::Home | Screen::Memos => !self.busy(),
            Screen::MemoDetail | Screen::Settings(_) => true,
            _ => false,
        }
    }

    fn show_setup(
        &mut self,
        now: Millis,
        kind: HotspotReason,
        page: SetupPage,
        fx: &mut Vec<Effect>,
    ) {
        self.enter(now, Screen::Setup { kind, page }, fx);
        fx.push(Effect::Render);
    }

    fn web_message(&mut self, now: Millis, message: WebMessage, fx: &mut Vec<Effect>) {
        match message {
            WebMessage::BatteryTooLow => {
                self.show_toast(now, ToastKind::WebBatteryTooLow, fx);
            }
            WebMessage::ClosedBatteryLow => {
                if self.may_show_web_screen() {
                    self.show_toast(now, ToastKind::WebClosedBatteryLow, fx);
                }
            }
            WebMessage::SetupJoinFailed(_) => {
                if let (Screen::Setup { .. }, Some(ssid)) = (&self.screen, self.setup_join.clone())
                {
                    self.show_toast(now, ToastKind::SetupJoinFailed(ssid), fx);
                }
            }
        }
    }

    /// Web mode is off. A web screen gives way to Home; a power-on that waited for the hotspot
    /// shows Home (the radio failed). The sleep rules count from now.
    fn web_ended(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        self.last_persist(fx);
        self.conn_sign_forget();
        self.conn_jobs_ended(fx);
        self.joined = None;
        self.joining = None;
        self.rearm_idle(now);
        if self.screen == Screen::Boot && self.setup_at_boot {
            self.setup_at_boot = false;
            if !self.pending_list {
                self.path.clear();
                self.goto(now, Screen::Home, fx);
            }
            return;
        }
        self.leave_web_screen(now, fx);
    }

    /// A web screen gives way to Home while web mode keeps running or after it ended; any other
    /// screen stays.
    fn leave_web_screen(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        if matches!(
            self.screen,
            Screen::Setup { .. } | Screen::Joining | Screen::WebReady
        ) {
            self.go_home(now, fx);
        }
    }

    /// B short leads on to the next view, A short to the previous one, A long (STOP) ends web
    /// mode; B long (OK) leaves while web mode keeps running.
    pub(super) fn setup_gesture(
        &mut self,
        now: Millis,
        gesture: Gesture,
        kind: HotspotReason,
        page: SetupPage,
        fx: &mut Vec<Effect>,
    ) {
        match (gesture.target, gesture.kind) {
            (Target::B, GestureKind::Short) => self.show_setup(now, kind, page.next(), fx),
            (Target::A, GestureKind::Short) => self.show_setup(now, kind, page.prev(), fx),
            (Target::A, GestureKind::Long) => self.toggle_web(now, fx),
            (Target::B, GestureKind::Long) => self.back(now, fx),
            _ => {}
        }
    }

    /// The joining screen: only A long acts, `CANCEL`; the other buttons are
    /// not labelled and never get here.
    pub(super) fn joining_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        if (gesture.target, gesture.kind) == (Target::A, GestureKind::Long) {
            self.cancel_radio_start(now, fx);
        }
    }

    /// `CANCEL`: the session that shares the join ends as at its awake
    /// limit (its memos wait), then web mode stops the radio, and the screen web mode was started
    /// from shows again (Home, or Settings for the `WEB UI` row; the path was never touched).
    /// The radio goes down once, by `NetCmd::Stop` (or, while a request runs, when the `tx` thread
    /// has ended).
    fn cancel_radio_start(&mut self, now: Millis, fx: &mut Vec<Effect>) {
        let outputs = self.tx.user_cancelled(&self.tx_clock(now));
        self.apply_tx(now, outputs, fx);
        self.web_step(now, fx, WebMode::cancel);
        self.back(now, fx);
    }

    /// B short (OK) leaves to the screen web mode was started from with web mode running, A long
    /// (STOP) ends it.
    pub(super) fn ready_gesture(&mut self, now: Millis, gesture: Gesture, fx: &mut Vec<Effect>) {
        match (gesture.target, gesture.kind) {
            (Target::B, GestureKind::Short) => self.back(now, fx),
            (Target::A, GestureKind::Long) => self.toggle_web(now, fx),
            _ => {}
        }
    }

    /// What the web screens show; `None` when what they need has not arrived.
    pub(super) fn web_view(&self) -> Option<ViewModel> {
        match self.screen {
            Screen::Setup { kind, page } => Some(ViewModel::Setup(SetupView {
                kind,
                page,
                ap: self.web.ap()?.clone(),
                first_run: self.first_run_pending(),
                battery: self.battery(),
                rail: self.rail,
                glyph: Default::default(),
            })),
            Screen::Joining => Some(ViewModel::Joining(JoiningView {
                ssid: self.joining.clone()?,
                battery: self.battery(),
                rail: self.rail,
                glyph: Default::default(),
            })),
            Screen::WebReady => Some(ViewModel::Ready(WebReadyView {
                name: self.web.host_name().to_string(),
                addr: self.web.addr()?,
                first_run: self.first_run_pending(),
                battery: self.battery(),
                rail: self.rail,
                glyph: Default::default(),
            })),
            _ => None,
        }
    }

    /// The Home after the boot: a power-on in setup mode keeps the boot screen until the hotspot
    /// is up, so that the setup screen is the first frame.
    pub(super) fn waits_for_setup(&self) -> bool {
        self.screen == Screen::Boot && self.setup_at_boot
    }
}
