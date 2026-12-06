// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The names the field log writes: of a screen, a toast, a dialog and the breadcrumb of an event
//! or an effect. Enumerated words only: a payload (a network name, a
//! title) never reaches a name.

use crate::agenda::journal::{Op, ReminderStateRow};
use crate::app::{
    AgendaStore, AudioCmd, AudioEvent, Effect, Event, OrgEvent, StoreCmd, StoreEvent, TxEvent,
};
use crate::connect::phase::ConnReply;
use crate::gesture::{Button, Level};
use crate::nav::DialogKind;
use crate::view::{ToastKind, ViewModel};
use crate::web::NetEvent;

/// The screen a view shows (`Toast/Home`, `Scrolled/Memos`): the label of a frame.
pub fn view_name(view: &ViewModel) -> String {
    let name = match view {
        ViewModel::Home(_) => "Home",
        ViewModel::Standby(_) => "Standby",
        ViewModel::Menu(_) => "Menu",
        ViewModel::Settings(_) => "Settings",
        ViewModel::Tutorial(_) => "Tutorial",
        ViewModel::Sending(_) => "Sending",
        ViewModel::Costs(_) => "Costs",
        ViewModel::Update(_) => "Update",
        ViewModel::About(_) => "About",
        ViewModel::Lock(_) => "Lock",
        ViewModel::UpdateRun(_) => "UpdateRun",
        ViewModel::Drive(_) => "Drive",
        ViewModel::InstallDialog(_) => "InstallDialog",
        ViewModel::CardBusy(_) => "CardBusy",
        ViewModel::CardNotReadable(_) => "CardNotReadable",
        ViewModel::CardDialog(_) => "CardDialog",
        ViewModel::Memos(_) => "Memos",
        ViewModel::Recording(_) => "Recording",
        ViewModel::MemoDetail(_) => "MemoDetail",
        ViewModel::Workbench(_) => "Workbench",
        ViewModel::MemoCard(_) => "MemoCard",
        ViewModel::CalendarDay(_) => "CalendarDay",
        ViewModel::CalendarWeek(_) => "CalendarWeek",
        ViewModel::CalendarMonth(_) => "CalendarMonth",
        ViewModel::Undated(_) => "Undated",
        ViewModel::Event(_) => "Event",
        ViewModel::TaskList(_) => "TaskList",
        ViewModel::ProjectList(_) => "ProjectList",
        ViewModel::QuestionList(_) => "QuestionList",
        ViewModel::Question(_) => "Question",
        ViewModel::Reminder(_) => "Reminder",
        ViewModel::Dialog(_) => "Dialog",
        ViewModel::ResetDialog(_) => "ResetDialog",
        ViewModel::Toast { under, .. } => return format!("Toast/{}", view_name(under)),
        ViewModel::Scrolled { under, .. } => return format!("Scrolled/{}", view_name(under)),
        ViewModel::Unsupported => "Unsupported",
        ViewModel::Hello => "Hello",
        ViewModel::UsbFlash => "UsbFlash",
        ViewModel::Setup(_) => "Setup",
        ViewModel::Ready(_) => "WebReady",
        ViewModel::Joining(_) => "Joining",
    };
    name.to_string()
}

/// The kind of a toast, without what it names (`SetupJoinFailed` holds a network name).
pub const fn toast_name(kind: &ToastKind) -> &'static str {
    match kind {
        ToastKind::SettingClock => "setting_clock",
        ToastKind::CardFull { .. } => "card_full",
        ToastKind::RecordingLimit => "recording_limit",
        ToastKind::NoCard => "no_card",
        ToastKind::SaveFailed => "save_failed",
        ToastKind::TooShort => "too_short",
        ToastKind::CannotPlay => "cannot_play",
        ToastKind::BatteryLow => "battery_low",
        ToastKind::DeleteFailed => "delete_failed",
        ToastKind::WebBatteryTooLow => "web_battery_too_low",
        ToastKind::WebClosedBatteryLow => "web_closed_battery_low",
        ToastKind::SetupJoinFailed(_) => "setup_join_failed",
        ToastKind::NotYet => "not_yet",
        ToastKind::TxKeyRejected => "tx_key_rejected",
        ToastKind::TxNoCredit => "tx_no_credit",
        ToastKind::SetOnThePage => "set_on_the_page",
        ToastKind::Done => "done",
        ToastKind::Reopened => "reopened",
        ToastKind::Undone => "undone",
        ToastKind::Dropped => "dropped",
        ToastKind::AgendaFull => "agenda_full",
        ToastKind::Pulled(_) => "pulled",
        ToastKind::Synced(..) => "synced",
        ToastKind::UsbFlashBusy => "usb_flash_busy",
        ToastKind::EjectFirst => "eject_first",
        ToastKind::CardRepaired => "card_repaired",
        ToastKind::Queued => "queued",
        ToastKind::UpdateMissing(_) => "update_missing",
        ToastKind::UpdatePaused(_) => "update_paused",
        ToastKind::UpdateRefused { .. } => "update_refused",
        ToastKind::UpdateFailed { .. } => "update_failed",
        ToastKind::UpdateNotice(_) => "update_notice",
        ToastKind::CardReady(_) => "card_ready",
        ToastKind::CardAdopted => "card_adopted",
        ToastKind::CardFailed(_) => "card_failed",
        #[cfg(feature = "fieldlog")]
        ToastKind::Mark(_) => "mark",
    }
}

pub const fn dialog_name(kind: &DialogKind) -> &'static str {
    match kind {
        DialogKind::Delete => "delete",
        DialogKind::DeleteItems { .. } => "delete_items",
        DialogKind::DropQuestion => "drop_question",
        DialogKind::UndoAnyway => "undo_anyway",
        DialogKind::Reset => "reset",
        DialogKind::ResetCard => "reset_card",
        DialogKind::ResetPassword => "reset_password",
        DialogKind::UsbFlash => "usb_flash",
        DialogKind::Install => "install",
        DialogKind::CardEncrypt => "card_encrypt",
        DialogKind::CardPlain => "card_plain",
    }
}

/// What a reminder record says about the alert it answers; `None` for any other record.
pub fn reminder_outcome(op: &Op) -> Option<&'static str> {
    match op {
        Op::TaskDone { .. } => Some("done"),
        Op::Reminder { state, .. } => match state {
            ReminderStateRow::Snoozed(_) => Some("later"),
            ReminderStateRow::Dismissed => Some("dismissed"),
            ReminderStateRow::Pending | ReminderStateRow::Alerted | ReminderStateRow::Missed => {
                None
            }
        },
        _ => None,
    }
}

macro_rules! tags {
    ($($id:ident => $name:expr),+ $(,)?) => {
        /// One word of the breadcrumb ring: the kind of an event or an effect.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        #[repr(u8)]
        pub enum Tag { $($id),+ }

        impl Tag {
            pub const ALL: &'static [Tag] = &[$(Tag::$id),+];

            pub const fn name(self) -> &'static str {
                match self { $(Tag::$id => $name),+ }
            }

            pub fn from_u8(value: u8) -> Option<Tag> {
                Tag::ALL.get(usize::from(value)).copied()
            }
        }
    };
}

tags! {
    BtnADown => "a_down", BtnAUp => "a_up", BtnBDown => "b_down", BtnBUp => "b_up",
    Battery => "battery", DisplayDone => "display_done",
    EvListLoaded => "ev_list_loaded", EvNoCard => "ev_no_card", EvCaptureReady => "ev_capture_ready",
    EvCaptureRefused => "ev_capture_refused", EvPlaybackReady => "ev_playback_ready",
    EvDeleted => "ev_deleted", EvCardLost => "ev_card_lost", EvCardAppeared => "ev_card_appeared",
    EvAgendaLoaded => "ev_agenda_loaded", EvAppended => "ev_appended", EvCompacted => "ev_compacted",
    EvAgendaFailed => "ev_agenda_failed", EvTranscript => "ev_transcript", EvStore => "ev_store",
    EvCaptureStarted => "ev_capture_started", EvCaptureFinished => "ev_capture_finished",
    EvPlaybackStarted => "ev_playback_started", EvPlaybackEnded => "ev_playback_ended",
    EvPlaybackFailed => "ev_playback_failed", EvStopped => "ev_stopped", EvToneDone => "ev_tone_done",
    EvNetJoined => "ev_net_joined", EvNetJoinFailed => "ev_net_join_failed", EvNetLost => "ev_net_lost",
    EvNetSync => "ev_net_sync", EvNetStopped => "ev_net_stopped", EvNet => "ev_net",
    EvTxAnswer => "ev_tx_answer", EvTxEnded => "ev_tx_ended", EvTx => "ev_tx",
    EvOrgAnswer => "ev_org_answer", EvOrgEnded => "ev_org_ended", EvOrg => "ev_org",
    EvWeb => "ev_web", EvSettingsWritten => "ev_settings_written", EvClockWritten => "ev_clock_written",
    EvSleepRefused => "ev_sleep_refused",
    FxRender => "fx_render", FxLoadList => "fx_load_list", FxBeginCapture => "fx_begin_capture",
    FxOpenPlayback => "fx_open_playback", FxDelete => "fx_delete", FxMount => "fx_mount",
    FxUnmount => "fx_unmount", FxTxStore => "fx_tx_store", FxAgendaLoad => "fx_agenda_load",
    FxAgendaAppend => "fx_agenda_append", FxAgenda => "fx_agenda", FxTranscript => "fx_transcript", FxStore => "fx_store",
    FxStartCapture => "fx_start_capture", FxStopCapture => "fx_stop_capture",
    FxStartPlayback => "fx_start_playback", FxAudio => "fx_audio",
    FxNet => "fx_net", FxTx => "fx_tx", FxOrg => "fx_org", FxAlarm => "fx_alarm",
    FxSettings => "fx_settings", FxClock => "fx_clock", FxSleep => "fx_sleep",
    FxCancelSleep => "fx_cancel_sleep", FxReset => "fx_reset", FxOther => "fx_other",
    EvOutlet => "ev_outlet", FxOutlet => "fx_outlet", FxStats => "fx_stats",
    EvStats => "ev_stats", FxConn => "fx_conn", EvConn => "ev_conn", FxUpdate => "fx_update", EvLock => "ev_lock", FxLock => "fx_lock", EvUpdate => "ev_update",
    EvDrive => "ev_drive", FxDrive => "fx_drive",
}

/// The breadcrumb of an event; `None` for the ones that come all the time (the tick, the level of
/// a capture, the card poll's answers) and would fill the ring with nothing.
pub fn event_tag(event: &Event) -> Option<Tag> {
    Some(match event {
        Event::Level(Button::A, Level::Pressed) => Tag::BtnADown,
        Event::Level(Button::A, Level::Released) => Tag::BtnAUp,
        Event::Level(Button::B, Level::Pressed) => Tag::BtnBDown,
        Event::Level(Button::B, Level::Released) => Tag::BtnBUp,
        Event::Tick | Event::Meter(_) => return None,
        Event::BatterySamples(_) => Tag::Battery,
        Event::Display(_) => Tag::DisplayDone,
        Event::Store(store) => store_event_tag(store),
        Event::Audio(audio) => audio_event_tag(audio),
        Event::Net(net) => match net {
            NetEvent::Joined { .. } => Tag::EvNetJoined,
            NetEvent::JoinFailed(_) => Tag::EvNetJoinFailed,
            NetEvent::Lost => Tag::EvNetLost,
            NetEvent::Sync(_) => Tag::EvNetSync,
            NetEvent::Stopped => Tag::EvNetStopped,
            _ => Tag::EvNet,
        },
        Event::Tx(TxEvent::Progress { .. } | TxEvent::Conn(ConnReply::Wire(_))) => return None,
        Event::Tx(TxEvent::Answer { .. }) => Tag::EvTxAnswer,
        Event::Tx(TxEvent::Ended) => Tag::EvTxEnded,
        Event::Tx(_) => Tag::EvTx,
        Event::Org(OrgEvent::Answer { .. }) => Tag::EvOrgAnswer,
        Event::Org(OrgEvent::Ended) => Tag::EvOrgEnded,
        Event::Org(_) => Tag::EvOrg,
        Event::Web(_) => Tag::EvWeb,
        Event::SettingsWritten(_) => Tag::EvSettingsWritten,
        Event::ClockWritten(_) => Tag::EvClockWritten,
        Event::SleepRefused => Tag::EvSleepRefused,
        Event::Lock(_) => Tag::EvLock,
        Event::Update(_) => Tag::EvUpdate,
        Event::Drive(_) => Tag::EvDrive,
        Event::ConnProbe(_) => Tag::EvConn,
    })
}

const fn store_event_tag(event: &StoreEvent) -> Tag {
    match event {
        StoreEvent::ListLoaded { .. } => Tag::EvListLoaded,
        StoreEvent::NoCard | StoreEvent::CardRefused(_) => Tag::EvNoCard,
        StoreEvent::CaptureReady { .. } => Tag::EvCaptureReady,
        StoreEvent::CaptureRefused(_) => Tag::EvCaptureRefused,
        StoreEvent::PlaybackReady { .. } => Tag::EvPlaybackReady,
        StoreEvent::Deleted(_) => Tag::EvDeleted,
        StoreEvent::CardLost => Tag::EvCardLost,
        StoreEvent::CardAppeared => Tag::EvCardAppeared,
        StoreEvent::AgendaLoaded { .. } => Tag::EvAgendaLoaded,
        StoreEvent::Appended { .. } => Tag::EvAppended,
        StoreEvent::Compacted => Tag::EvCompacted,
        StoreEvent::AgendaFailed(_) => Tag::EvAgendaFailed,
        StoreEvent::Transcript(..) => Tag::EvTranscript,
        StoreEvent::Outlet(_) => Tag::EvOutlet,
        StoreEvent::Stats(_) => Tag::EvStats,
        StoreEvent::Conn(_) => Tag::EvConn,
        _ => Tag::EvStore,
    }
}

const fn audio_event_tag(event: &AudioEvent) -> Tag {
    match event {
        AudioEvent::CaptureStarted => Tag::EvCaptureStarted,
        AudioEvent::CaptureFinished { .. } => Tag::EvCaptureFinished,
        AudioEvent::PlaybackStarted => Tag::EvPlaybackStarted,
        AudioEvent::PlaybackEnded => Tag::EvPlaybackEnded,
        AudioEvent::PlaybackFailed => Tag::EvPlaybackFailed,
        AudioEvent::Stopped => Tag::EvStopped,
        AudioEvent::ToneDone => Tag::EvToneDone,
    }
}

/// The breadcrumb of an effect; `None` for the periodic card probe and the page's traffic.
pub fn effect_tag(effect: &Effect) -> Option<Tag> {
    Some(match effect {
        Effect::Render => Tag::FxRender,
        Effect::Store(cmd) => match cmd {
            StoreCmd::Probe | StoreCmd::Fetch(_) => return None,
            StoreCmd::Card(_) => Tag::FxStore,
            StoreCmd::LoadList { .. } => Tag::FxLoadList,
            StoreCmd::BeginCapture => Tag::FxBeginCapture,
            StoreCmd::OpenPlayback(_) => Tag::FxOpenPlayback,
            StoreCmd::Delete(_) => Tag::FxDelete,
            StoreCmd::Mount => Tag::FxMount,
            StoreCmd::Unmount => Tag::FxUnmount,
            StoreCmd::Tx(_) => Tag::FxTxStore,
            StoreCmd::Agenda(AgendaStore::Load) => Tag::FxAgendaLoad,
            StoreCmd::Agenda(AgendaStore::Append(_)) => Tag::FxAgendaAppend,
            StoreCmd::Agenda(_) => Tag::FxAgenda,
            StoreCmd::Transcript(_) => Tag::FxTranscript,
            StoreCmd::Outlet(_) => Tag::FxOutlet,
            StoreCmd::Stats(_) => Tag::FxStats,
            StoreCmd::Conn(_) => Tag::FxConn,
            #[cfg(feature = "fieldlog")]
            StoreCmd::FieldAppend(_) => return None,
        },
        Effect::Audio(cmd) => match cmd {
            AudioCmd::StartCapture { .. } => Tag::FxStartCapture,
            AudioCmd::StopCapture(_) => Tag::FxStopCapture,
            AudioCmd::StartPlayback { .. } => Tag::FxStartPlayback,
            _ => Tag::FxAudio,
        },
        Effect::Net(_) => Tag::FxNet,
        Effect::Tx(_) => Tag::FxTx,
        Effect::Org(_) => Tag::FxOrg,
        Effect::SetAlarm(_) => Tag::FxAlarm,
        Effect::PersistSettings(_) => Tag::FxSettings,
        Effect::SetClock(_) => Tag::FxClock,
        Effect::EnterDeepSleep(_) => Tag::FxSleep,
        Effect::CancelSleep => Tag::FxCancelSleep,
        Effect::Reset(_) => Tag::FxReset,
        Effect::Update(_)
        | Effect::UpdateLook(_)
        | Effect::UpdateScan(_)
        | Effect::UpdateWrite(_) => Tag::FxUpdate,
        Effect::Lock(_) => Tag::FxLock,
        Effect::Drive(_) => Tag::FxDrive,
        Effect::ConnProbe(_) => Tag::FxConn,
        Effect::WebReply(..)
        | Effect::WebCard(..)
        | Effect::QueryActivity
        | Effect::MeasureBattery
        | Effect::RecordSyncFailure
        | Effect::TxCooldown(_)
        | Effect::ConnRead(..) => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tag_has_a_distinct_word_without_separators() {
        for (i, a) in Tag::ALL.iter().enumerate() {
            assert!(!a.name().contains([',', ' ', ':', '=']), "{a:?}");
            assert_eq!(Tag::from_u8(i as u8), Some(*a));
            assert!(Tag::ALL[i + 1..].iter().all(|b| a.name() != b.name()));
        }
        assert_eq!(Tag::from_u8(Tag::ALL.len() as u8), None);
        assert!(Tag::ALL.len() < 128);
    }

    #[test]
    fn the_levels_and_the_card_have_their_own_breadcrumb() {
        assert_eq!(
            event_tag(&Event::Level(Button::B, Level::Pressed)),
            Some(Tag::BtnBDown)
        );
        assert_eq!(event_tag(&Event::Tick), None);
        assert_eq!(event_tag(&Event::Meter(3)), None);
        assert_eq!(
            event_tag(&Event::Store(StoreEvent::CardLost)),
            Some(Tag::EvCardLost)
        );
        assert_eq!(effect_tag(&Effect::Store(StoreCmd::Probe)), None);
        assert_eq!(effect_tag(&Effect::Render), Some(Tag::FxRender));
    }

    #[test]
    fn a_toast_that_names_a_network_is_named_by_its_kind() {
        use crate::settings::Ssid;
        let kind = ToastKind::SetupJoinFailed(Ssid::parse("HomeNet").unwrap());
        assert_eq!(toast_name(&kind), "setup_join_failed");
    }
}
