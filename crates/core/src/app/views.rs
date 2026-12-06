// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the application shows: the view of the screen on show with the toast over
//! it. A pure function of the state.

use super::playback::Play;
use super::App;
use crate::boot::ResetScope;
use crate::cardcrypt::CardFormat;
use crate::nav::{DialogKind, Rail, Screen};
use crate::time::{ClockState, LocalTime};
use crate::view::{
    Bench, CardDialogView, DialogView, HomeView, ListHeader, Mark, MemoCount, MemosView, MenuView,
    Panel, ResetDialogView, SettingState, SettingsLevel, SettingsView, StandbyView, Stop, Subject,
    ToastView, ViewModel, WebUi, WifiState, WorkbenchView, FIRMWARE_VERSION,
};
use crate::web::WebState;

impl App {
    /// What the screen shows now (the executor draws it after the effects of one `handle`).
    pub fn view(&self) -> ViewModel {
        let mut under = self.screen_view();
        under.set_glyph(self.tx_glyph());
        let offset = self.marquee_offset();
        if offset > 0 {
            under = ViewModel::Scrolled {
                under: Box::new(under),
                offset,
            };
        }
        match &self.toast {
            Some(toast) => ViewModel::Toast {
                under: Box::new(under),
                toast: ToastView {
                    kind: toast.kind.clone(),
                    countdown: toast.countdown,
                },
            },
            None => under,
        }
    }

    fn screen_view(&self) -> ViewModel {
        if let Some(view) = self.locked_view() {
            return view;
        }
        if let Some(view) = self.card_busy_view() {
            return view;
        }
        if let Some(view) = self.web_view() {
            return view;
        }
        if self.download_going {
            return ViewModel::UsbFlash;
        }

        match &self.screen {
            Screen::Standby if self.lock_on() == Some(true) => self.asleep_view(),
            Screen::Standby => ViewModel::Standby(self.standby_view()),
            Screen::Unsupported => ViewModel::Unsupported,
            Screen::Hello => ViewModel::Hello,
            Screen::RecStarting | Screen::Recording | Screen::Stopping => self
                .recording_view()
                .map_or_else(|| self.place_view(&Screen::Home), ViewModel::Recording),
            Screen::CardNotReadable => self
                .not_readable_view()
                .unwrap_or_else(|| self.place_view(&Screen::Home)),
            Screen::Dialog {
                kind: kind @ (DialogKind::CardEncrypt | DialogKind::CardPlain),
                under,
            } => ViewModel::CardDialog(CardDialogView {
                kind: if *kind == DialogKind::CardEncrypt {
                    CardFormat::Encrypted
                } else {
                    CardFormat::Plain
                },
                under: Box::new(
                    self.not_readable_view()
                        .unwrap_or_else(|| self.place_view(&under.screen)),
                ),
            }),
            Screen::Drive => self.drive_view().map_or_else(
                || self.place_view(&self.path.current().screen),
                ViewModel::Drive,
            ),
            Screen::UpdateRun => self.install_view().map_or_else(
                || self.place_view(&self.path.current().screen),
                ViewModel::UpdateRun,
            ),
            Screen::Dialog {
                kind: DialogKind::Install,
                under,
            } => self
                .install_dialog_view(self.place_view(&under.screen))
                .unwrap_or_else(|| self.place_view(&under.screen)),
            Screen::Dialog { kind, under } if kind.is_reset() => {
                ViewModel::ResetDialog(ResetDialogView {
                    scope: kind.reset_scope().unwrap_or(ResetScope::Device),
                    encrypted: self.card_encrypted(),
                    under: Box::new(self.place_view(&under.screen)),
                })
            }
            Screen::Dialog { kind, under } => self
                .dialog_view(*kind, &under.screen)
                .map_or_else(|| self.place_view(&under.screen), ViewModel::Dialog),
            Screen::PlayStarting | Screen::Deleting => self.place_view(&self.path.current().screen),
            screen => self.place_view(screen),
        }
    }

    /// The view of a place of the path; a screen without data falls back to Home.
    fn place_view(&self, screen: &Screen) -> ViewModel {
        if let Some(view) = self.calendar_place_view(screen) {
            return view;
        }
        match screen {
            Screen::Menu => {
                let mut view = self.menu_view();
                view.counts = self.menu_counts();
                ViewModel::Menu(view)
            }
            Screen::Memos => ViewModel::Memos(self.memos_view()),
            Screen::MemoDetail => self.play.as_ref().map_or_else(
                || ViewModel::Memos(self.memos_view()),
                |play| self.detail_or_workbench(play),
            ),
            Screen::Settings(level) => ViewModel::Settings(self.settings_view(*level)),
            Screen::Tutorial => ViewModel::Tutorial(self.tutorial_view()),
            Screen::Sending => ViewModel::Sending(self.sending_view()),
            Screen::Costs => ViewModel::Costs(self.costs_view()),
            Screen::Update => self.update_view().map_or_else(
                || ViewModel::Settings(self.settings_view(SettingsLevel::Top)),
                ViewModel::Update,
            ),
            Screen::About => self.about_view().map_or_else(
                || ViewModel::Settings(self.settings_view(SettingsLevel::Top)),
                ViewModel::About,
            ),
            Screen::Lock => self.lock_view().map_or_else(
                || ViewModel::Settings(self.settings_view(SettingsLevel::Top)),
                ViewModel::Lock,
            ),
            Screen::Tasks | Screen::ProjectTasks(_) => self
                .task_list_view(screen)
                .unwrap_or_else(|| ViewModel::Home(self.home_view())),
            Screen::Projects => self
                .project_list_view(screen)
                .unwrap_or_else(|| ViewModel::Home(self.home_view())),
            Screen::Questions | Screen::Question(_) | Screen::Reminder { .. } => self
                .question_place_view(screen)
                .unwrap_or_else(|| ViewModel::Home(self.home_view())),
            _ => ViewModel::Home(self.home_view()),
        }
    }

    /// The memo detail: the workbench when the agenda holds the memo's result, else
    /// the plain detail with its items.
    fn detail_or_workbench(&self, play: &Play) -> ViewModel {
        if let Some(card) = self.memo_card_view(play.id) {
            return ViewModel::MemoCard(card);
        }
        if let Some(view) = self.workbench_on_show() {
            return ViewModel::Workbench(view);
        }
        ViewModel::MemoDetail(self.detail_view(play))
    }

    /// The workbench of the open memo with the cursor where it is, the summary scrolled to the
    /// scroll's step; `None` for a memo without a result.
    pub(super) fn workbench_on_show(&self) -> Option<WorkbenchView> {
        self.played_result()?;
        let places = self.bench_places();
        let cursor = self.path_cursor_of(Screen::MemoDetail);
        let at = places
            .get(cursor.min(places.len().saturating_sub(1)))
            .copied()
            .unwrap_or(Bench::Main(Stop::Play));
        let mut view = self.workbench_screen(at)?;
        if matches!(view.panel, Panel::Summary(_)) {
            view.scroll = self.summary_first();
        }
        Some(view)
    }

    /// The local time of the last draw; `None` while the clock is not set or unknown.
    pub(super) fn local_now(&self) -> Option<LocalTime> {
        if self.clock != ClockState::Set {
            return None;
        }
        self.utc.and_then(|utc| self.tz.local_from_utc(utc))
    }

    fn memo_count(&self) -> MemoCount {
        if !self.card_ok {
            MemoCount::NoCard
        } else if matches!(self.screen, Screen::Boot | Screen::TimeSync) {
            MemoCount::Loading
        } else {
            MemoCount::Count(u32::try_from(self.list.len()).unwrap_or(u32::MAX))
        }
    }

    fn home_view(&self) -> HomeView {
        let (stats, timeline) = self.home_day().unzip();
        HomeView {
            now: self.local_now(),
            memos: self.memo_count(),
            stats,
            battery: self.shown_battery(),
            web: self.web.icon(),
            rail: if self.screen == Screen::Home {
                self.rail
            } else {
                Rail::Expanded
            },
            shortcuts: self.ui.shortcuts,
            glyph: Default::default(),
            timeline: timeline.unwrap_or_default(),
            zone_missing: self.local_now().is_some() && self.saved_zone.is_none(),
            plain_card: self.plain_card_mark(),
            saver: self.battery_saver(),
            update: self
                .device
                .update
                .as_ref()
                .is_some_and(|u| u.offer.is_some()),
        }
    }

    pub(super) fn standby_view(&self) -> StandbyView {
        let (next_event, timeline) = self.standby_day();
        StandbyView {
            battery_pct: self.shown_battery().percent(),
            now: self.local_now(),
            next_event,
            to_transcribe: if self.tx_cfg.transcribe {
                self.tx.counts().pending()
            } else {
                0
            },
            timeline,
            saver: self.battery_saver(),
        }
    }

    pub(super) fn menu_view(&self) -> MenuView {
        MenuView::new(
            self.memo_count(),
            self.path_cursor_of(Screen::Menu),
            self.shown_battery(),
            self.rail,
        )
    }

    pub(super) fn memos_view(&self) -> MemosView {
        let header = ListHeader {
            battery: self.shown_battery(),
            web: self.web.icon(),
            glyph: Default::default(),
        };
        MemosView::from_model(self.list_kind(), &self.list, header, self.rail, self.tz)
            .titled(|id| self.memo_title_of(id))
            .marked(|id| Mark::of_both(self.tx.queue().state(id), self.org.state(id)))
    }

    /// The dialog over the memo list or the detail it was opened from.
    fn dialog_view(&self, kind: crate::nav::DialogKind, under: &Screen) -> Option<DialogView> {
        let id = self.dialog_subject?;
        let meta = self.list.meta(id).copied();
        Some(DialogView {
            kind,
            subject: Subject {
                id,
                recorded_at: meta.and_then(|m| m.recorded_at()),
                tz: self.tz,
            },
            length_secs: meta.map_or(0, |m| m.length_secs()),
            item: self.dialog_item(kind),
            under: Box::new(self.place_view(under)),
        })
    }

    /// The rows of a Settings level: every row shows the state
    /// of the device.
    pub(super) fn settings_view(&self, level: SettingsLevel) -> SettingsView {
        let state = SettingState {
            wifi: self.wifi_state(),
            zone: self.saved_zone,
            web: self.web_ui(),
            volume: self.volume,
            ui: self.ui,
            transcribe: self.tx_cfg.transcribe,
            key: self.tx_key_state(),
            organise: self.organise,
            update: self.device.update.clone(),
            about: self.device.about.is_some(),
            lock: self.lock_on(),
            chip_closed: self.chip_closed(),
            drive_row: self.drive_mode() == Some(super::DriveMode::Row),
        };
        let rows = state.rows(level);
        SettingsView {
            level,
            cursor: self
                .path_cursor_of(Screen::Settings(level))
                .min(rows.len().saturating_sub(1)),
            rows,
            fw: FIRMWARE_VERSION,
            battery: self.shown_battery(),
            rail: self.rail,
            glyph: Default::default(),
        }
    }

    /// The `WIFI` row: a network's name at most, never a password.
    fn wifi_state(&self) -> WifiState {
        match self.web.state() {
            WebState::Home => self
                .joined
                .clone()
                .map_or(WifiState::Joining, WifiState::Joined),
            WebState::Joining | WebState::SetupJoining => WifiState::Joining,
            WebState::Hotspot(_) => WifiState::Hotspot,
            WebState::Off | WebState::Ending => WifiState::off(&self.networks),
        }
    }

    /// The `WEB UI` row: off, starting, or on with the page's address.
    fn web_ui(&self) -> WebUi {
        match self.web.state() {
            WebState::Off | WebState::Ending => WebUi::Off,
            WebState::Home => self.web.addr().map_or(WebUi::Starting, WebUi::On),
            WebState::Hotspot(_) | WebState::SetupJoining => self
                .web
                .ap()
                .map_or(WebUi::Starting, |ap| WebUi::On(ap.addr)),
            WebState::Joining => WebUi::Starting,
        }
    }
}
