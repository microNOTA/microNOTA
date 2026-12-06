// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Every user-visible text of the device, English only.
//!
//! Dates, lengths, memo numbers and the list position are formatted in `nota_core::format`;
//! the percent value is formatted here. A second language is a second [`Strings`] instance (and a
//! font); the width tests run over every instance.

use std::net::Ipv4Addr;

use nota_core::about::KeyName;
use nota_core::agenda::model::{ChangeKind, DayWord};
use nota_core::cardcrypt::{CardFailure, CardFormat};
use nota_core::chip::Lock;
use nota_core::date::CivilDate;
use nota_core::format::{
    fmt_minutes, fmt_number, fmt_weekday_day, month_name, weekday_name, StatusWord,
};
use nota_core::nav::Label;
use nota_core::organise::answer::OrgReason;
use nota_core::organise::resolve::DEVICE_QUESTION;
use nota_core::params::{UpdateChannel, P_TUTORIAL_CARDS, P_TX_COUNT_MAX, P_UPD_BAT};
use nota_core::recording::RecordingId;
use nota_core::settings::sending::{Day, Stamp};
use nota_core::settings::KeyState;
use nota_core::time::{LocalTime, Millis};
use nota_core::transcribe::answer::{Class, NetKind};
use nota_core::transcribe::state::Reason;
use nota_core::update::check::Refusal;
use nota_core::update::flow::install::{Failure, Stop};
use nota_core::update::flow::ports::{FetchError, Keep};
use nota_core::update::flow::start::Missing;
use nota_core::update::flow::store::LookFailure;
use nota_core::update::flow::trial::Notice;
use nota_core::update::manifest::Refusal as Misfit;
use nota_core::usage::Cents;
use nota_core::view::{
    CandidateLine, DayAsk, EventSpan, MenuEntry, PendingView, ReminderWhen, SettingKey,
    SettingsLevel, ToastKind,
};

use crate::font::{self, Face};

/// Bytes as MiB with one decimal, rounded half up: `4.4` for 4 587 520 B.
fn mib(bytes: u64) -> String {
    let tenths = bytes.saturating_mul(10).saturating_add(1 << 19) >> 20;
    format!("{}.{}", tenths / 10, tenths % 10)
}

/// Bytes as GiB with one decimal, rounded half up: `7.4` for a card of 7.4 GiB (the unit a card's size is sold in, written `GB`).
fn gib(bytes: u64) -> String {
    let tenths = bytes.saturating_mul(10).saturating_add(1 << 29) >> 30;
    format!("{}.{}", tenths / 10, tenths % 10)
}

/// The text of one toast: the LABEL kind line, the TITLE message and an
/// optional LABEL detail line next to the countdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToastText<'a> {
    pub kind: &'static str,
    pub message: &'a str,
    pub detail: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Strings {
    pub no_card_title: &'static str,
    /// The empty memo list; it has no hint.
    pub memos_empty: &'static str,
    /// Length shown while the metadata of a row is not loaded yet.
    pub length_unknown: &'static str,

    /// The recording screen: the pill.
    pub rec_live: &'static str,

    /// The delete dialog: the LABEL title and the TITLE question.
    pub dialog_delete: &'static str,
    pub dialog_delete_question: &'static str,
    /// The second question of a delete: `Also delete` and the counts.
    pub dialog_also_delete: &'static str,
    /// The dialog of a dropped question and of an undo whose item changed since: the TITLE lines of each.
    pub dialog_drop_question: &'static str,
    pub dialog_changed_since: [&'static str; 2],
    /// The reset dialogs: the LABEL title, the TITLE question and
    /// the LABEL line under it that says what goes, for the first and the second question.
    pub dialog_reset: &'static str,
    pub dialog_reset_question: &'static str,
    pub dialog_reset_goes: &'static str,
    pub dialog_reset_card_question: &'static str,
    pub dialog_reset_card_goes: &'static str,
    /// The line under the reset questions while the card is encrypted: without the card, with it.
    pub dialog_reset_card_stays: &'static str,
    pub dialog_reset_key_goes: &'static str,
    /// Two TITLE lines: the whole question is wider than the panel's line.
    pub dialog_reset_password_question: [&'static str; 2],
    pub dialog_reset_password_goes: &'static str,
    /// `USB FLASH`: the title, two TITLE lines and the LABEL line under them.
    pub dialog_usb_flash: &'static str,
    pub dialog_usb_flash_question: [&'static str; 2],
    pub dialog_usb_flash_goes: &'static str,
    /// The card's two confirmations that format: the LABEL title, the TITLE question and the line
    /// under it.
    pub dialog_card_encrypt: &'static str,
    pub dialog_card_encrypt_question: [&'static str; 2],
    pub dialog_card_plain: &'static str,
    pub dialog_card_plain_question: [&'static str; 2],
    pub dialog_card_goes: &'static str,
    /// The card while it is formatted: the header's context, the top line and the TITLE lines of each case, the foot and the
    /// time measured on an 8 GB card for each.
    pub card_context: &'static str,
    pub card_encrypting_top: &'static str,
    pub card_encrypting_title: [&'static str; 2],
    pub card_formatting_top: &'static str,
    pub card_formatting_title: [&'static str; 2],
    pub card_keep_in: &'static str,
    pub card_time_encrypt: &'static str,
    pub card_time_plain: &'static str,
    /// "Card not readable": the top line of each case, the TITLE, each choice's pill and the line under it, the foot.
    pub card_unreadable_plain: &'static str,
    pub card_unreadable_other: &'static str,
    pub card_unreadable_encrypted: &'static str,
    pub card_unreadable_unknown: &'static str,
    pub card_unreadable_title: &'static str,
    pub card_choice_encrypt: &'static str,
    pub card_choice_encrypt_note: &'static str,
    pub card_choice_plain: &'static str,
    pub card_choice_plain_note: &'static str,
    pub card_choice_format: &'static str,
    pub card_choice_format_note: &'static str,
    pub card_choice_leave: &'static str,
    pub card_choice_leave_note: &'static str,
    pub card_foot_untouched: &'static str,
    pub card_foot_missing: &'static str,
    /// The `RESETTING` screen drawn by the boot that erases: two TITLE lines and
    /// two BODY lines.
    pub resetting_title: [&'static str; 2],
    pub resetting_body: [&'static str; 2],
    pub resetting_erased: &'static str,

    /// The setup and hotspot screens: the LABEL
    /// caption of each view, the first line of the hotspot screen and the keys of the text view.
    pub setup_join_caption: &'static str,
    pub setup_page_caption: &'static str,
    pub setup_text_caption: &'static str,
    pub setup_fallback: &'static str,
    pub setup_key_ssid: &'static str,
    pub setup_key_pass: &'static str,
    pub setup_key_addr: &'static str,

    /// The web ready screen: the LABEL caption; the suffix
    /// makes the announced `nota` read `nota.local`.
    pub ready_caption: &'static str,
    /// Over the page's code and address (both screens) until the first setup is done.
    pub first_run_caption: &'static str,
    pub local_suffix: &'static str,
    /// The joining screen: the LABEL caption over the network name, and the TITLE
    /// line when several networks are saved and the scan has not chosen one.
    pub joining_caption: &'static str,
    pub joining_any: &'static str,

    /// The toasts; a failed setup join has the network name as its message.
    pub toast_setting_clock: ToastText<'static>,
    pub toast_card_full: ToastText<'static>,
    pub toast_card_full_kept: ToastText<'static>,
    pub toast_recording_limit: ToastText<'static>,
    pub toast_no_card: ToastText<'static>,
    pub toast_save_failed: ToastText<'static>,
    pub toast_too_short: ToastText<'static>,
    pub toast_cannot_play: ToastText<'static>,
    pub toast_battery_low: ToastText<'static>,
    pub toast_delete_failed: ToastText<'static>,
    pub toast_web_battery_too_low: ToastText<'static>,
    pub toast_web_closed_battery_low: ToastText<'static>,
    pub toast_not_yet: ToastText<'static>,
    pub toast_tx_key_rejected: ToastText<'static>,
    pub toast_tx_no_credit: ToastText<'static>,
    pub toast_set_on_the_page: ToastText<'static>,
    /// The toasts of the user's own actions on the agenda.
    pub toast_done: ToastText<'static>,
    pub toast_reopened: ToastText<'static>,
    pub toast_undone: ToastText<'static>,
    pub toast_dropped: ToastText<'static>,
    /// `RETRY` put a set-aside memo back.
    pub toast_queued: ToastText<'static>,
    pub toast_agenda_full: ToastText<'static>,
    /// The pull's toast: the kind and detail, and the message's tail after
    /// the count; one change has its own words.
    pub toast_pulled: ToastText<'static>,
    /// `USB FLASH` refused while a memo is recorded or played.
    pub toast_usb_flash_busy: ToastText<'static>,
    /// The card is ready after the format, and the format that did not end in a card.
    pub toast_card_ready_encrypted: ToastText<'static>,
    pub toast_card_ready_plain: ToastText<'static>,
    pub toast_card_failed: ToastText<'static>,
    /// A card another device encrypted was opened with its recovery code: its files are there.
    pub toast_card_adopted: ToastText<'static>,
    /// A format that did not finish, by why (`CardFailure`): the card went away, it is too small, it is too big.
    pub toast_card_gone: ToastText<'static>,
    pub toast_card_too_small: ToastText<'static>,
    pub toast_card_too_large: ToastText<'static>,
    /// The recording gesture on the drive screen, and the card repaired after the drive.
    pub toast_eject_first: ToastText<'static>,
    pub toast_card_repaired: ToastText<'static>,
    pub toast_pulled_one: &'static str,
    /// The connectors' toast: the providers' words over `3 changes` over the detail; the
    /// kind here is the fallback, the shown kind line names the providers (`conn_google`, ...).
    pub toast_synced: ToastText<'static>,
    pub toast_synced_one: &'static str,
    /// The providers in LABEL (the toast's kind line, the connection page's right column).
    pub conn_caldav: &'static str,
    pub conn_microsoft: &'static str,
    pub conn_google: &'static str,
    /// The third page of `SENDING ›` (the connections): its heading, the two rows' names, the states in BODY and the notes in LABEL.
    pub conn_page: &'static str,
    pub conn_calendar: &'static str,
    pub conn_tasks: &'static str,
    pub conn_not_connected: &'static str,
    pub conn_not_read: &'static str,
    pub conn_read: &'static str,
    pub conn_revoked: &'static str,
    pub conn_password: &'static str,
    pub conn_server: &'static str,
    pub conn_certificate: &'static str,
    pub conn_calendar_gone: &'static str,
    pub conn_list_gone: &'static str,
    pub conn_permission: &'static str,
    pub conn_connect_on_page: &'static str,
    pub conn_fix_on_page: &'static str,
    pub conn_waiting: &'static str,
    pub conn_not_synced: &'static str,
    pub conn_nothing_waiting: &'static str,
    pub conn_full: &'static str,
    pub conn_left_out: &'static str,
    pub toast_join_failed: &'static str,

    /// The full screen of the unsupported hardware: two TITLE lines and two BODY lines.
    pub unsupported_title: [&'static str; 2],
    pub unsupported_body: [&'static str; 2],
    /// The screen drawn after YES on the `USB FLASH` question.
    pub usb_flash_title: &'static str,
    pub usb_flash_body: [&'static str; 5],

    /// The hello screen of a new owner: the big word in DISPLAY XL
    /// (the product's name under it is the logo, a picture); the hint at the card's
    /// lower right is the footer's chord and `word_start`.
    pub hello_word: &'static str,
    pub word_start: &'static str,

    /// The label vocabulary of spec §5, LABEL face, uppercase, at
    /// most `P_LABEL_MAX` characters.
    pub label_rec: &'static str,
    pub label_stop: &'static str,
    pub label_cancel: &'static str,
    pub label_open: &'static str,
    pub label_ok: &'static str,
    pub label_done: &'static str,
    pub label_later: &'static str,
    pub label_dismiss: &'static str,
    pub label_del: &'static str,
    pub label_yes: &'static str,
    pub label_no: &'static str,
    pub label_up: &'static str,
    pub label_down: &'static str,
    pub label_back: &'static str,
    pub label_menu: &'static str,
    pub label_memos: &'static str,
    pub label_tasks: &'static str,
    pub label_cal: &'static str,
    pub label_proj: &'static str,
    pub label_web: &'static str,
    pub label_undo: &'static str,
    pub label_drop: &'static str,
    pub label_retry: &'static str,
    /// The `UPDATE` card's labels.
    pub label_start: &'static str,
    pub label_resume: &'static str,
    pub label_check: &'static str,
    pub label_format: &'static str,
    pub label_plain: &'static str,
    pub label_clr: &'static str,
    /// The Calendar's chord words: the view the chord leads to.
    pub label_week: &'static str,
    pub label_month: &'static str,
    pub label_today: &'static str,
    /// Tasks' chord words: the view the chord leads to, also the view's name.
    pub label_overdue: &'static str,
    pub label_inbox: &'static str,
    pub label_all: &'static str,
    /// The event detail's chord word and the month's after it.
    pub label_day: &'static str,
    /// The memo screen's chord words: the view the chord leads to.
    pub label_text: &'static str,
    pub label_gist: &'static str,
    pub label_memo: &'static str,
    /// The memo screen's cards: the top line's names and the
    /// summary's headings.
    pub card_transcript: &'static str,
    pub card_summary: &'static str,
    pub card_tags: &'static str,
    pub card_people: &'static str,
    pub label_set: &'static str,
    pub label_play: &'static str,
    pub label_pause: &'static str,

    /// The section names, LABEL face.
    pub section_home: &'static str,
    pub section_memos: &'static str,
    pub section_tasks: &'static str,
    pub section_calendar: &'static str,
    pub section_projects: &'static str,
    /// The placeholder marker in the header.
    pub todo: &'static str,
    /// The toast of a placeholder action.
    pub not_yet: &'static str,

    /// Standby: the word after the queue count, `3 TO TRANSCRIBE`.
    pub to_transcribe: &'static str,
    /// Tasks: the due label of a task due today.
    pub due_today: &'static str,
    /// Projects: the word of the open-task count, `2 OPEN`.
    pub caption_open: &'static str,

    /// The words of feature 005's screens: the
    /// workbench's pill words, the group headings of Tasks, the empty lists, the Calendar's
    /// words, a question's items and states, the Reminder's title and the agenda's names.
    pub pill_edits: &'static str,
    /// The change rows of the workbench's edits panel: a reschedule, an asked change, an undone one.
    pub word_moved: &'static str,
    pub word_deleted: &'static str,
    pub word_asked: &'static str,
    pub word_undone: &'static str,
    pub group_overdue: &'static str,
    pub group_today: &'static str,
    pub group_upcoming: &'static str,
    pub group_no_date: &'static str,
    pub group_done: &'static str,
    pub tasks_empty: &'static str,
    pub calendar_empty: &'static str,
    pub questions_empty: &'static str,
    pub all_day: &'static str,
    pub word_due: &'static str,
    pub item_memo: &'static str,
    pub item_answer: &'static str,
    pub answer_waiting: &'static str,
    pub answer_failed: &'static str,
    pub answer_set_aside: &'static str,
    /// A memo set aside, on two BODY lines: the first line and the reason in
    /// words, from the class of the memo's last failure; each at most one line wide.
    pub aside_title: &'static str,
    pub retry_title: &'static str,
    pub aside_timeout: &'static str,
    pub aside_lost: &'static str,
    pub aside_source: &'static str,
    pub aside_unusable: &'static str,
    pub aside_incomplete: &'static str,
    /// Why an update image is refused, one line each, from `update::check::Refusal`.
    pub refuse_size: &'static str,
    pub refuse_hash: &'static str,
    pub refuse_unreadable: &'static str,
    pub refuse_not_image: &'static str,
    pub refuse_chip: &'static str,
    pub refuse_not_ours: &'static str,
    pub refuse_kind: &'static str,
    pub refuse_board: &'static str,
    pub refuse_data: &'static str,
    pub refuse_updater: &'static str,
    pub refuse_unsigned: &'static str,
    pub refuse_key: &'static str,
    pub refuse_signature: &'static str,
    /// Why the last update look failed, shown with its time, from `update::flow::store::LookFailure`.
    pub look_no_answer: &'static str,
    pub look_bad_answer: &'static str,
    /// The first missing condition of an update's start, one line each (`update::flow::start::Missing`).
    pub upd_no_card: &'static str,
    pub upd_no_room: &'static str,
    pub upd_low_battery: &'static str,
    pub upd_recording: &'static str,
    pub upd_playing: &'static str,
    pub upd_usb_needed: &'static str,
    pub upd_unusable: &'static str,
    /// Why a run stopped or failed, one line each (`update::flow::install::{Stop, Failure}`).
    pub upd_paused_recording: &'static str,
    pub upd_paused_time: &'static str,
    pub upd_paused_owner: &'static str,
    pub upd_net_refused: &'static str,
    pub upd_net_cut: &'static str,
    pub upd_card_error: &'static str,
    pub upd_keep_failed: &'static str,
    pub upd_handover_failed: &'static str,
    /// The notices shown once: `UPDATE` over `Updated to 0.2.0`, `UPDATE TO 0.3.0 FAILED` over
    /// `Back on 0.2.0` and `NOT OFFERED AGAIN`; `UPDATE TO` also heads the list of steps.
    pub upd_updated_to: &'static str,
    pub upd_to: &'static str,
    pub upd_back_on: &'static str,
    /// `UPDATE ›`'s row and the header of its card; the card's words.
    pub setting_update: &'static str,
    pub upd_new_version: &'static str,
    pub upd_up_to_date: &'static str,
    pub upd_running: &'static str,
    pub upd_looked: &'static str,
    pub upd_look_failed: &'static str,
    pub upd_never: &'static str,
    pub upd_next_look: &'static str,
    pub upd_with_a_sync: &'static str,
    pub upd_takes: &'static str,
    pub upd_card_file: &'static str,
    pub upd_stable: &'static str,
    pub upd_preview: &'static str,
    /// `4.4 MB`, `1.8 OF 4.4 MB ON THE CARD` (`fmt_upd_size`, `fmt_upd_part`).
    pub upd_mb: &'static str,
    pub upd_of: &'static str,
    pub upd_on_the_card: &'static str,
    /// The question before an install: `UPDATE` over `Install` / `0.2.0 now?` and what it costs.
    pub dialog_install: &'static str,
    pub dialog_install_question: &'static str,
    pub dialog_install_now: &'static str,
    pub dialog_install_goes: &'static str,
    /// The update's toasts: kind lines and details.
    pub upd_cant: &'static str,
    pub upd_or_usb: &'static str,
    pub upd_paused_kind: &'static str,
    pub upd_part_kept: &'static str,
    pub upd_stopped_kind: &'static str,
    pub upd_stays: &'static str,
    pub upd_notice_kind: &'static str,
    pub upd_failed_tail: &'static str,
    pub upd_not_offered: &'static str,
    /// The steps of a running update.
    pub upd_step_download: &'static str,
    pub upd_step_check: &'static str,
    pub upd_step_keep: &'static str,
    pub upd_step_restart: &'static str,
    pub upd_step_minute: &'static str,
    pub upd_hold_to_record: &'static str,
    pub upd_no_buttons: &'static str,
    pub upd_until_restart: &'static str,
    /// B's screens in BODY alone.
    pub updater_installing: &'static str,
    pub updater_to: &'static str,
    pub updater_going_back: &'static str,
    pub updater_did_not_start: &'static str,
    pub updater_dont_remove: &'static str,
    pub updater_the_card: &'static str,
    pub updater_restarts: &'static str,
    pub updater_insert: &'static str,
    pub updater_then_a: &'static str,
    pub updater_put_file: &'static str,
    pub updater_on_the_card: &'static str,
    pub updater_then_press_a: &'static str,
    pub updater_file_there: &'static str,
    pub updater_name: &'static str,
    /// The `LOCK` row, its options card, the pattern's card, the combination lock's frame and its notes.
    pub setting_lock: &'static str,
    pub lock_form: &'static str,
    pub lock_pattern: &'static str,
    pub lock_presses: &'static str,
    pub lock_titles: &'static str,
    pub lock_wipe: &'static str,
    pub lock_tries: &'static str,
    pub lock_continue: &'static str,
    pub lock_turn_off: &'static str,
    pub lock_new_pattern: &'static str,
    pub lock_pattern_again: &'static str,
    pub lock_current_pattern: &'static str,
    pub lock_press: &'static str,
    pub lock_times: &'static str,
    pub lock_buttons: &'static str,
    pub lock_clears: &'static str,
    pub lock_back: &'static str,
    pub lock_for_pin: &'static str,
    pub lock_pin: &'static str,
    pub lock_new_pin: &'static str,
    pub lock_pin_again: &'static str,
    pub lock_up: &'static str,
    pub lock_down: &'static str,
    pub lock_next: &'static str,
    pub lock_ok: &'static str,
    pub lock_too_simple: &'static str,
    pub lock_not_same: &'static str,
    pub lock_wrong_pattern: &'static str,
    pub lock_wrong_pin: &'static str,
    pub lock_unlock: &'static str,
    pub lock_locked: &'static str,
    pub lock_try_pin: &'static str,
    pub lock_min: &'static str,
    pub lock_hour: &'static str,
    pub lock_failures: &'static str,
    pub lock_shown_once: &'static str,
    pub lock_see_again: &'static str,
    pub lock_left: &'static str,
    pub lock_try: &'static str,
    /// What the wipe's switch comes to without card encryption, in three lines of the card.
    pub lock_wipe_note: [&'static str; 3],
    /// `ABOUT ›`'s row and the header of its card: the pages, the state in TITLE with its note in BODY, the versions, the keys' names.
    pub setting_about: &'static str,
    pub about_device: &'static str,
    pub about_keys: &'static str,
    pub about_firmware: &'static str,
    pub about_updater: &'static str,
    pub about_none: &'static str,
    pub about_open: &'static str,
    pub about_open_note: &'static str,
    pub about_locked: &'static str,
    pub about_locked_note: &'static str,
    pub about_partial: &'static str,
    pub about_partial_note: &'static str,
    pub about_unread: &'static str,
    pub about_unread_note: &'static str,
    pub key_project: &'static str,
    pub key_backup: &'static str,
    pub key_development: &'static str,
    pub key_owner: &'static str,
    /// A further key in eFuse: `KEY 3` (its slot + 1).
    pub key_slot: &'static str,
    /// `Service error` and the status after it: `Service error 503`.
    pub aside_service: &'static str,
    pub aside_offline: &'static str,
    pub reminder_title: &'static str,
    /// `QUESTION`, `QUESTIONS`: the context of the question screens and the Menu's row.
    pub word_question: &'static str,
    pub word_questions: &'static str,
    /// A project of no name's name, and an item whose memo was deleted.
    pub inbox: &'static str,
    pub source_deleted: &'static str,
    /// The Calendar's header while no clock is set and no day was stepped to.
    pub no_clock: &'static str,
    /// The Menu's fifth entry.
    pub menu_questions: &'static str,
    /// The Calendar's day and the event detail: the all-day
    /// band's label and the units of a relative reminder, `1 H BEFORE`, `15 MIN BEFORE`.
    pub band_all: &'static str,
    pub reminder_hours_before: &'static str,
    pub reminder_minutes_before: &'static str,
    /// A question: what it is waiting to do, in the chrome's capitals, and
    /// the words of a question the model gave none for.
    pub pending_done: &'static str,
    pub pending_reopen: &'static str,
    pub pending_delete: &'static str,
    pub pending_move: &'static str,
    pub pending_repeat: &'static str,
    pub pending_remind: &'static str,
    pub question_fallback: &'static str,
    /// The small hours' question: the word that was used, in quotes before the
    /// two days it may have meant, and the "or" between them.
    pub day_word_tomorrow: &'static str,
    pub day_word_after: &'static str,
    pub day_or: &'static str,

    /// Home: the memo line without a card, the stat strip captions
    /// (`TASKS` is the section word) and the unit after the battery number.
    pub home_no_card: &'static str,
    /// Home's mark while the clock is set and no zone is saved.
    pub home_no_zone: &'static str,
    /// Home's mark while encryption is on and the card is plain by the owner's choice.
    pub home_plain_card: &'static str,
    pub caption_events: &'static str,
    pub caption_bat: &'static str,
    /// The battery's caption while battery saver holds, and Standby's word before the percent.
    pub caption_saver: &'static str,
    pub unit_percent: &'static str,
    /// The raised mark after `99` when a Home stat is larger.
    pub unit_more: &'static str,
    /// Standby: the title word and the footer's button names and words.
    pub standby: &'static str,
    pub button_a: &'static str,
    pub button_b: &'static str,
    pub button_chord: &'static str,
    /// The footer's word for the chord: where it lands.
    pub word_home: &'static str,

    /// The Menu: the header context and the entries (ROW face).
    pub menu_title: &'static str,
    pub menu_memos: &'static str,
    pub menu_tasks: &'static str,
    pub menu_calendar: &'static str,
    pub menu_projects: &'static str,
    pub menu_settings: &'static str,
    /// The Settings screen: the header context, the row keys and the value
    /// words (LABEL face, uppercase), the footer's firmware word.
    pub settings_title: &'static str,
    pub setting_wifi: &'static str,
    pub setting_zone: &'static str,
    pub setting_web: &'static str,
    pub setting_volume: &'static str,
    pub setting_sleep: &'static str,
    pub setting_invert: &'static str,
    pub setting_refresh: &'static str,
    pub setting_hold: &'static str,
    pub setting_rail: &'static str,
    pub setting_shortcut_a: &'static str,
    pub setting_shortcut_b: &'static str,
    pub setting_tutorial: &'static str,
    /// The two rows of transcription.
    pub setting_transcribe: &'static str,
    /// `SENDING ›`'s row and the header of its card.
    pub setting_sending: &'static str,
    /// The last line of a card whose text does not fit: `+ 2 more`.
    pub more_lines: &'static str,
    pub setting_api_key: &'static str,
    pub setting_organise: &'static str,
    /// `COSTS ›`'s row and the header of its card; the card's other words.
    pub setting_costs: &'static str,
    pub costs_this_month: &'static str,
    pub costs_total: &'static str,
    pub costs_estimate_in_usd: &'static str,
    /// Under the sums that hold estimates: what `~` means.
    pub costs_some_estimated: &'static str,
    /// The Settings row for the reminders.
    pub setting_reminders: &'static str,
    /// The Settings row for the battery saver.
    pub setting_battery_saver: &'static str,
    /// The Settings row for the draw mode.
    pub setting_draw_mode: &'static str,
    /// The two rows of `DEFAULTS ›`.
    pub setting_event_len: &'static str,
    pub setting_morning: &'static str,
    /// `RESET ›` and its level, the other sub-menus and their levels.
    pub setting_reset: &'static str,
    pub setting_defaults: &'static str,
    pub setting_display: &'static str,
    pub setting_buttons: &'static str,
    /// The `ADVANCED` toggle, `ADVANCED ›` and its level.
    pub setting_advanced: &'static str,
    /// The rows of `RESET ›`.
    pub setting_reset_settings: &'static str,
    pub setting_reset_all: &'static str,
    pub setting_reset_password: &'static str,
    pub setting_usb_flash: &'static str,
    /// `USB DRIVE`: the developer build's row in `ADVANCED ›` and the drive screen's header context.
    pub setting_usb_drive: &'static str,
    /// The drive screen: the top line, the word after the free space (`5.2 GB free`), `OF` before the size, `GB`, the foot, the encrypted card's line.
    pub drive_top: &'static str,
    pub drive_free: &'static str,
    pub drive_of: &'static str,
    pub drive_gb: &'static str,
    pub drive_foot: &'static str,
    pub drive_encrypted: &'static str,
    pub value_on: &'static str,
    pub value_off: &'static str,
    pub value_hotspot: &'static str,
    pub value_joining: &'static str,
    pub value_not_set_up: &'static str,
    /// The `ZONE` row while no zone is saved.
    pub value_zone_none: &'static str,
    pub value_saved: &'static str,
    pub value_auto: &'static str,
    pub value_slim: &'static str,
    /// The `DRAW MODE` values.
    pub value_normal: &'static str,
    pub value_fast: &'static str,
    pub value_super_fast: &'static str,
    /// The status line while the cursor is on `DRAW MODE`: the two fast values are experimental.
    pub help_experimental: &'static str,
    pub value_seen: &'static str,
    pub value_new: &'static str,
    pub unit_ms: &'static str,
    pub unit_s: &'static str,
    pub unit_min: &'static str,
    pub unit_h: &'static str,
    pub firmware: &'static str,

    /// The tutorial: the card's title word (LABEL, with the
    /// position `1/5`) and the five cards, each a heading (TITLE) and one line per gesture (BODY;
    /// the gestures themselves are drawn, `screens::tutorial`).
    pub tutorial_title: &'static str,
    /// The LABEL notes under the chord card's two lines: where the short and the long chord act
    /// differently.
    pub tutorial_note_short: &'static str,
    pub tutorial_note_long: &'static str,
    pub tutorial_cards: [CardText; P_TUTORIAL_CARDS],
}

/// The words of one tutorial card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardText {
    pub heading: &'static str,
    pub lines: &'static [&'static str],
}

/// One string of the table with the face it is drawn in, for the layout tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub name: &'static str,
    pub text: &'static str,
    pub face: Face,
}

/// The placeholder markers (`TODO`, `NOT YET`) exist only with the feature: in a build without it
/// they are empty, no screen can show them, and the literals are not part of the image
/// (the release grep for them). The unit tests of this crate keep the words so that
/// the shell and strings tests run the same in both configurations.
const fn marker(text: &'static str) -> &'static str {
    if cfg!(any(test, feature = "placeholders")) {
        text
    } else {
        ""
    }
}

/// The marker's words: the `MARK` row and its toast `MARK 3` over `FIELD LOG`.
/// They exist in the `fieldlog` build only.
#[cfg(feature = "fieldlog")]
pub const MARK_WORD: &str = "MARK";
#[cfg(feature = "fieldlog")]
const MARK_KIND: &str = "FIELD LOG";

/// The field-test build's mark on Standby and on Settings' top level; `+` when
/// the build records content.
#[cfg(feature = "fieldlog")]
pub const FIELD_WORD: &str = "FIELD";
#[cfg(feature = "fieldlog")]
pub const FIELD_CONTENT_WORD: &str = "FIELD+";

#[cfg(feature = "fieldlog")]
pub const fn field_mark() -> &'static str {
    if cfg!(feature = "fieldlog-content") {
        FIELD_CONTENT_WORD
    } else {
        FIELD_WORD
    }
}

/// The mark this build draws: empty in a product build, so no screen carries it.
pub const fn build_mark() -> &'static str {
    #[cfg(feature = "fieldlog")]
    {
        field_mark()
    }
    #[cfg(not(feature = "fieldlog"))]
    {
        ""
    }
}

pub const EN: Strings = Strings {
    no_card_title: "No memory card",
    memos_empty: "No memos yet",
    length_unknown: "--:--",

    rec_live: "LIVE",

    dialog_delete: "DELETE",
    dialog_delete_question: "Delete memo?",
    dialog_also_delete: "Also delete",
    dialog_drop_question: "Drop this question?",
    dialog_changed_since: ["Changed since.", "Undo anyway?"],
    dialog_reset: "RESET",
    dialog_reset_question: "Reset the device?",
    dialog_reset_goes: "WIFI, KEY, SETTINGS",
    dialog_reset_card_question: "Reset device and card?",
    dialog_reset_card_goes: "EVERYTHING ON IT GOES",
    dialog_reset_card_stays: "CARD STAYS ENCRYPTED",
    dialog_reset_key_goes: "FILES AND KEY GO",
    dialog_reset_password_question: ["Remove the", "page password?"],
    dialog_reset_password_goes: "AND EVERY API TOKEN",
    dialog_usb_flash: "USB FLASH",
    dialog_usb_flash_question: ["Restart as a", "USB device?"],
    dialog_usb_flash_goes: "NOTHING IS ERASED",
    dialog_card_encrypt: "FORMAT ENCRYPTED",
    dialog_card_encrypt_question: ["Erase and", "encrypt it?"],
    dialog_card_plain: "FORMAT",
    dialog_card_plain_question: ["Erase and", "format it?"],
    dialog_card_goes: "EVERYTHING ON IT GOES",
    card_context: "CARD",
    card_encrypting_top: "ENCRYPTING",
    card_encrypting_title: ["Encrypting", "the card"],
    card_formatting_top: "FORMATTING",
    card_formatting_title: ["Formatting", "the card"],
    card_keep_in: "DON'T REMOVE THE CARD",
    card_time_encrypt: "ABOUT 5 SECONDS",
    card_time_plain: "ABOUT 3 SECONDS",
    card_unreadable_plain: "PLAIN CARD",
    card_unreadable_other: "ANOTHER DEVICE'S CARD",
    card_unreadable_encrypted: "ENCRYPTED CARD",
    card_unreadable_unknown: "UNKNOWN CARD",
    card_unreadable_title: "Card not readable",
    card_choice_encrypt: "FORMAT ENCRYPTED",
    card_choice_encrypt_note: "ERASES IT, THEN ENCRYPTS",
    card_choice_plain: "USE PLAIN FOR NOW",
    card_choice_plain_note: "RECORDS UNENCRYPTED",
    card_choice_format: "FORMAT",
    card_choice_format_note: "ERASES IT, A PLAIN CARD",
    card_choice_leave: "LEAVE IT",
    card_choice_leave_note: "STAYS UNREAD",
    card_foot_untouched: "NOTHING ON IT IS CHANGED",
    card_foot_missing: "COUNTS AS MISSING",
    resetting_title: ["Resetting", "the device"],
    resetting_body: ["Do not switch it off.", "It restarts by itself."],
    resetting_erased: "files erased",

    setup_join_caption: "SCAN TO JOIN THE HOTSPOT",
    setup_page_caption: "SCAN TO OPEN THE PAGE",
    setup_text_caption: "TYPE THESE BY HAND",
    setup_fallback: "HOME WIFI NOT FOUND",
    setup_key_ssid: "HOTSPOT",
    setup_key_pass: "PASSWORD",
    setup_key_addr: "ADDRESS",

    ready_caption: "WEB PAGE READY",
    first_run_caption: "SET UP ON THE PAGE",
    local_suffix: ".local",
    joining_caption: "CONNECTING TO",
    joining_any: "a saved network",

    toast_setting_clock: ToastText {
        kind: "CLOCK",
        message: "Setting the clock\u{2026}",
        detail: None,
    },
    toast_card_full: ToastText {
        kind: "CARD",
        message: "Card full",
        detail: Some("NO FREE SPACE"),
    },
    toast_card_full_kept: ToastText {
        kind: "CARD",
        message: "Card full",
        detail: Some("RECORDING SAVED"),
    },
    toast_recording_limit: ToastText {
        kind: "LIMIT",
        message: "Recording limit",
        detail: Some("SAVED AT 59:59"),
    },
    toast_no_card: ToastText {
        kind: "CARD",
        message: "No memory card",
        detail: Some("INSERT A CARD"),
    },
    toast_save_failed: ToastText {
        kind: "RECORDING",
        message: "Could not save",
        detail: None,
    },
    toast_too_short: ToastText {
        kind: "RECORDING",
        message: "Too short, discarded",
        detail: None,
    },
    toast_cannot_play: ToastText {
        kind: "PLAYBACK",
        message: "Cannot play",
        detail: None,
    },
    toast_battery_low: ToastText {
        kind: "BATTERY",
        message: "Battery too low",
        detail: Some("CHARGE THE DEVICE"),
    },
    toast_delete_failed: ToastText {
        kind: "DELETE",
        message: "Could not delete",
        detail: None,
    },
    toast_web_battery_too_low: ToastText {
        kind: "WEB PAGE",
        message: "Battery too low",
        detail: None,
    },
    toast_web_closed_battery_low: ToastText {
        kind: "WEB PAGE CLOSED",
        message: "Battery low",
        detail: None,
    },
    toast_not_yet: ToastText {
        kind: marker("TODO"),
        message: marker("NOT YET"),
        detail: None,
    },
    toast_tx_key_rejected: ToastText {
        kind: "TRANSCRIBE",
        message: "Key rejected",
        detail: Some("CHECK THE KEY"),
    },
    toast_tx_no_credit: ToastText {
        kind: "TRANSCRIBE",
        message: "No credit left",
        detail: Some("CHECK THE ACCOUNT"),
    },
    toast_set_on_the_page: ToastText {
        kind: "API KEY",
        message: "Set on the page",
        detail: None,
    },
    toast_done: ToastText {
        kind: "TASK",
        message: "Done",
        detail: None,
    },
    toast_reopened: ToastText {
        kind: "TASK",
        message: "Reopened",
        detail: None,
    },
    toast_undone: ToastText {
        kind: "CHANGE",
        message: "Undone",
        detail: None,
    },
    toast_dropped: ToastText {
        kind: "QUESTION",
        message: "Dropped",
        detail: None,
    },
    toast_queued: ToastText {
        kind: "MEMO",
        message: "Queued",
        detail: None,
    },
    toast_agenda_full: ToastText {
        kind: "ORGANISE",
        message: "Agenda full",
        detail: None,
    },
    toast_usb_flash_busy: ToastText {
        kind: "USB FLASH",
        message: "Memo running",
        detail: Some("STOP IT FIRST"),
    },
    toast_card_ready_encrypted: ToastText {
        kind: "CARD",
        message: "Encrypted card ready",
        detail: Some("STARTS EMPTY"),
    },
    toast_card_ready_plain: ToastText {
        kind: "CARD",
        message: "Card ready",
        detail: Some("NOT ENCRYPTED"),
    },
    toast_card_adopted: ToastText {
        kind: "CARD",
        message: "Encrypted card opened",
        detail: Some("FILES KEPT"),
    },
    toast_card_failed: ToastText {
        kind: "CARD",
        message: "Card not formatted",
        detail: Some("TRY AGAIN"),
    },
    toast_card_gone: ToastText {
        kind: "CARD",
        message: "Card went away",
        detail: Some("PUT IT BACK"),
    },
    toast_card_too_small: ToastText {
        kind: "CARD",
        message: "Card too small",
        detail: Some("NEEDS ABOUT 2 GB"),
    },
    toast_card_too_large: ToastText {
        kind: "CARD",
        message: "Card too big",
        detail: Some("UP TO ABOUT 2 TB"),
    },
    toast_eject_first: ToastText {
        kind: "USB DRIVE",
        message: "Eject first",
        detail: Some("THEN RECORD"),
    },
    toast_card_repaired: ToastText {
        kind: "CARD",
        message: "Card repaired",
        detail: Some("AFTER THE DRIVE"),
    },
    toast_pulled: ToastText {
        // the card's heading, one word
        kind: nota_core::settings::sending::OUTLET,
        message: "changes from n8n",
        detail: Some("UNDO ON THE PAGE"),
    },
    toast_pulled_one: "1 change from n8n",
    toast_synced: ToastText {
        kind: "SYNCED",
        message: "changes",
        detail: Some("UNDO ON THE PAGE"),
    },
    toast_synced_one: "1 change",
    conn_caldav: "CALDAV",
    conn_microsoft: "MICROSOFT",
    conn_google: "GOOGLE",
    conn_page: "CONNECTIONS",
    conn_calendar: "CALENDAR",
    conn_tasks: "TASKS",
    conn_not_connected: "Not connected",
    conn_not_read: "Not read yet",
    conn_read: "Read",
    conn_revoked: "Sign-in expired",
    conn_password: "Password refused",
    conn_server: "Server not found",
    // the outlet's page says the same words for the same refusal
    conn_certificate: nota_core::settings::sending::refusal(
        nota_core::outlet::answer::Problem::Certificate,
    ),
    conn_calendar_gone: "Calendar gone",
    conn_list_gone: "List gone",
    conn_permission: "Permission missing",
    conn_connect_on_page: "CONNECT ON THE PAGE",
    conn_fix_on_page: "FIX ON THE PAGE",
    conn_waiting: "WAITING",
    conn_not_synced: "NOT SYNCED",
    conn_nothing_waiting: "NOTHING WAITING",
    conn_full: "FULL:",
    conn_left_out: "LEFT OUT",
    toast_join_failed: "COULD NOT JOIN",

    unsupported_title: ["Unsupported", "hardware"],
    unsupported_body: ["Needs 8 MB flash and", "8 MB PSRAM."],
    usb_flash_title: "USB flash",
    usb_flash_body: [
        "The computer can install",
        "firmware now. To leave:",
        "unplug and replug the USB",
        "cable. The screen stays as",
        "it is.",
    ],

    hello_word: "HELLO",
    word_start: "START",

    label_rec: "REC",
    label_stop: "STOP",
    label_cancel: "CANCEL",
    label_open: "OPEN",
    label_ok: "OK",
    label_done: "DONE",
    label_later: "LATER",
    label_dismiss: "CLOSE",
    label_del: "DEL",
    label_yes: "YES",
    label_no: "NO",
    label_up: "UP",
    label_down: "DOWN",
    label_back: "BACK",
    label_menu: "MENU",
    label_memos: "MEMOS",
    label_tasks: "TASKS",
    label_cal: "CAL",
    label_proj: "PROJ",
    label_web: "WEB",
    label_undo: "UNDO",
    label_drop: "DROP",
    label_retry: "RETRY",
    label_start: "START",
    label_resume: "RESUME",
    label_check: "CHECK",
    label_format: "FORMAT",
    label_plain: "PLAIN",
    label_clr: "CLR",
    label_week: "WEEK",
    label_month: "MONTH",
    label_today: "TODAY",
    label_overdue: "LATE",
    label_inbox: "INBOX",
    label_all: "ALL",
    label_day: "DAY",
    label_text: "TEXT",
    label_gist: "GIST",
    label_memo: "MEMO",
    card_transcript: "TRANSCRIPT",
    card_summary: "SUMMARY",
    card_tags: "TAGS",
    card_people: "PEOPLE",
    label_set: "SET",
    label_play: "PLAY",
    label_pause: "PAUSE",

    section_home: "HOME",
    section_memos: "MEMOS",
    section_tasks: "TASKS",
    section_calendar: "CALENDAR",
    section_projects: "PROJECTS",
    todo: marker("TODO"),
    not_yet: marker("NOT YET"),

    to_transcribe: "TO TRANSCRIBE",
    due_today: "TODAY",
    caption_open: "OPEN",

    pill_edits: "EDITS",
    word_moved: "MOVED",
    word_deleted: "GONE",
    word_asked: "ASKED",
    word_undone: "UNDONE",
    group_overdue: "OVERDUE",
    group_today: "TODAY",
    group_upcoming: "UPCOMING",
    group_no_date: "NO DATE",
    group_done: "DONE",
    tasks_empty: "No tasks",
    calendar_empty: "No events",
    questions_empty: "Nothing to clarify",
    all_day: "ALL DAY",
    word_due: "DUE",
    item_memo: "MEMO",
    item_answer: "ANSWER",
    answer_waiting: "Answer waiting",
    answer_failed: "Answer failed",
    answer_set_aside: "Answer set aside",
    aside_title: "Set aside",
    retry_title: "Will retry",
    aside_timeout: "No answer in time",
    aside_lost: "Connection lost",
    aside_source: "Card read failed",
    aside_unusable: "Reply unusable",
    aside_incomplete: "Answer too long",
    refuse_size: "Wrong file size",
    refuse_hash: "File damaged",
    refuse_unreadable: "File unreadable",
    refuse_not_image: "Not a firmware file",
    refuse_chip: "Not for this chip",
    refuse_not_ours: "Not our firmware",
    refuse_kind: "Not the app",
    refuse_board: "Another board",
    refuse_data: "Can't read your data",
    refuse_updater: "Updater too old",
    refuse_unsigned: "Not signed",
    refuse_key: "Unknown signer",
    refuse_signature: "Bad signature",
    look_no_answer: "No answer",
    look_bad_answer: "Answer unusable",
    upd_no_card: "Put in the card",
    upd_no_room: "Card too full",
    upd_low_battery: "Battery too low",
    upd_recording: "Recording now",
    upd_playing: "Playing a memo",
    upd_usb_needed: "USB install needed",
    upd_unusable: "Release not usable",
    upd_paused_recording: "Paused for recording",
    upd_paused_time: "Download paused",
    upd_paused_owner: "Stopped by you",
    upd_net_refused: "Download refused",
    upd_net_cut: "Connection lost",
    upd_card_error: "Card error",
    upd_keep_failed: "Old version not kept",
    upd_handover_failed: "Updater not started",
    upd_updated_to: "Updated to",
    upd_to: "UPDATE TO",
    upd_back_on: "Back on",
    setting_update: "UPDATE",
    upd_new_version: "NEW VERSION",
    upd_up_to_date: "UP TO DATE",
    upd_running: "RUNNING",
    upd_looked: "LOOKED",
    upd_look_failed: "LOOK FAILED",
    upd_never: "NEVER",
    upd_next_look: "NEXT LOOK",
    upd_with_a_sync: "WITH A SYNC",
    upd_takes: "TAKES ABOUT 1 MIN",
    upd_card_file: "FIRMWARE.BIN ON THE CARD",
    upd_stable: "STABLE CHANNEL",
    upd_preview: "PREVIEW CHANNEL",
    upd_mb: "MB",
    upd_of: "OF",
    upd_on_the_card: "ON THE CARD",
    dialog_install: "UPDATE",
    dialog_install_question: "Install",
    dialog_install_now: "now?",
    dialog_install_goes: "NO RECORDING FOR 1 MIN",
    upd_cant: "CAN'T UPDATE",
    upd_or_usb: "OR USB",
    upd_paused_kind: "DOWNLOAD PAUSED",
    upd_part_kept: "PART KEPT",
    upd_stopped_kind: "UPDATE STOPPED",
    upd_stays: "STAYS",
    upd_notice_kind: "UPDATE",
    upd_failed_tail: "FAILED",
    upd_not_offered: "NOT OFFERED AGAIN",
    upd_step_download: "DOWNLOAD",
    upd_step_check: "CHECK",
    upd_step_keep: "KEEP",
    upd_step_restart: "RESTART",
    upd_step_minute: "~1 MIN",
    upd_hold_to_record: "HOLD A TO RECORD: IT STOPS",
    upd_no_buttons: "NO BUTTONS UNTIL",
    upd_until_restart: "THE RESTART, ~1 MIN",
    updater_installing: "Updating",
    updater_to: "to",
    updater_going_back: "Going back",
    updater_did_not_start: "did not start.",
    updater_dont_remove: "Do not remove",
    updater_the_card: "the card.",
    updater_restarts: "It restarts by itself.",
    updater_insert: "Insert the card,",
    updater_then_a: "then press A.",
    updater_put_file: "Put a firmware file",
    updater_on_the_card: "on the card:",
    updater_then_press_a: "Then press A.",
    updater_file_there: "The file there:",
    updater_name: "Updater",
    setting_lock: "LOCK",
    lock_form: "DEVICE LOCK",
    lock_pattern: "PATTERN",
    lock_presses: "PRESSES",
    lock_titles: "TITLES WHILE LOCKED",
    lock_wipe: "WIPE AFTER",
    lock_tries: "TRIES",
    lock_continue: "CONTINUE",
    lock_turn_off: "TURN OFF",
    lock_new_pattern: "NEW PATTERN",
    lock_pattern_again: "PATTERN AGAIN",
    lock_current_pattern: "CURRENT PATTERN",
    lock_press: "Press",
    lock_times: "times",
    lock_buttons: "A, B OR BOTH TOGETHER",
    lock_clears: "B HELD CLEARS",
    lock_back: "A+B HELD GOES BACK",
    lock_for_pin: "A+B HELD FOR PIN",
    lock_pin: "PIN",
    lock_new_pin: "NEW PIN",
    lock_pin_again: "PIN AGAIN",
    lock_up: "UP",
    lock_down: "DOWN",
    lock_next: "NEXT",
    lock_ok: "OK",
    lock_too_simple: "TOO SIMPLE",
    lock_not_same: "NOT THE SAME",
    lock_wrong_pattern: "WRONG PATTERN",
    lock_wrong_pin: "WRONG PIN",
    lock_unlock: "UNLOCK",
    lock_locked: "LOCKED",
    lock_try_pin: "TRY THE PIN AGAIN IN",
    lock_min: "MIN",
    lock_hour: "HOUR",
    lock_failures: "WRONG TRIES",
    lock_shown_once: "SHOWN ONCE",
    lock_see_again: "PRESS A+B TO SEE IT AGAIN",
    lock_left: "LEFT",
    lock_try: "TRY",
    lock_wipe_note: [
        "WITHOUT CARD ENCRYPTION A",
        "WIPED FILE CAN STILL BE",
        "RECOVERED FROM THE CARD",
    ],
    setting_about: "ABOUT",
    about_device: "DEVICE",
    about_keys: "TRUSTED KEYS",
    about_firmware: "FIRMWARE",
    about_updater: "UPDATER",
    about_none: "NONE",
    about_open: "Open",
    about_open_note: "Any firmware runs",
    about_locked: "Locked",
    about_locked_note: "Signed only",
    about_partial: "Partly locked",
    about_partial_note: "Lock not finished",
    about_unread: "Unknown",
    about_unread_note: "Chip not read",
    key_project: "PROJECT",
    key_backup: "BACKUP",
    key_development: "DEVELOPMENT",
    key_owner: "OWNER",
    key_slot: "KEY",
    aside_service: "Service error",
    aside_offline: "No connection",
    reminder_title: "REMINDER",
    word_question: "QUESTION",
    word_questions: "CLARIFY",
    inbox: "Inbox",
    source_deleted: "source deleted",
    no_clock: "NO CLOCK",
    menu_questions: "Clarify",
    band_all: "ALL",
    reminder_hours_before: "H BEFORE",
    reminder_minutes_before: "MIN BEFORE",
    pending_done: "MARK DONE",
    pending_reopen: "REOPEN",
    pending_delete: "DELETE",
    pending_move: "MOVE TO",
    pending_repeat: "REPEAT:",
    pending_remind: "REMIND:",
    question_fallback: DEVICE_QUESTION,
    day_word_tomorrow: "Tomorrow",
    day_word_after: "The day after tomorrow",
    day_or: "or",

    home_no_card: "NO CARD",
    home_no_zone: "NO ZONE",
    home_plain_card: "PLAIN CARD",
    caption_events: "EVENTS",
    caption_bat: "BAT",
    caption_saver: "SAVER",
    unit_percent: "%",
    unit_more: "+",
    standby: "STANDBY",
    button_a: "A",
    button_b: "B",
    button_chord: "A+B",
    word_home: "HOME",

    menu_title: "MENU",
    menu_memos: "Memos",
    menu_tasks: "Tasks",
    menu_calendar: "Calendar",
    menu_projects: "Projects",
    menu_settings: "Settings",
    settings_title: "SETTINGS",
    setting_wifi: "WIFI",
    setting_zone: "ZONE",
    setting_web: "WEB UI",
    setting_volume: "VOLUME",
    setting_sleep: "SLEEP",
    setting_invert: "INVERT",
    setting_refresh: "REFRESH",
    setting_hold: "HOLD",
    setting_rail: "RAIL",
    setting_shortcut_a: "A SHORT",
    setting_shortcut_b: "B SHORT",
    setting_tutorial: "TUTORIAL",
    setting_transcribe: "TRANSCRIBE",
    setting_sending: "SENDING",
    more_lines: "more",
    setting_api_key: "API KEY",
    setting_organise: "ORGANISE",
    setting_costs: "COSTS",
    costs_this_month: "THIS MONTH",
    costs_total: "TOTAL",
    costs_estimate_in_usd: "ESTIMATE IN USD",
    costs_some_estimated: "~ SOME USE ESTIMATED",
    setting_reminders: "REMINDERS",
    setting_battery_saver: "BAT SAVER",
    setting_draw_mode: "DRAW MODE",
    setting_event_len: "EVENT LENGTH",
    setting_morning: "MORNING",
    setting_reset: "RESET",
    setting_defaults: "DEFAULTS",
    setting_display: "DISPLAY",
    setting_buttons: "BUTTONS",
    setting_advanced: "ADVANCED",
    setting_reset_settings: "SETTINGS ONLY",
    setting_reset_all: "SETTINGS AND CARD",
    setting_reset_password: "PAGE PASSWORD",
    setting_usb_flash: "USB FLASH",
    setting_usb_drive: "USB DRIVE",
    drive_top: "CARD ON THE COMPUTER",
    drive_free: "free",
    drive_of: "OF",
    drive_gb: "GB",
    drive_foot: "EJECT IT ON THE COMPUTER",
    drive_encrypted: "ENCRYPTED CARD",
    value_on: "ON",
    value_off: "OFF",
    value_hotspot: "HOTSPOT",
    value_joining: "JOINING",
    value_not_set_up: "NOT SET UP",
    value_zone_none: "NOT SET",
    value_saved: "SAVED",
    value_auto: "AUTO",
    value_slim: "SLIM",
    value_normal: "NORMAL",
    value_fast: "FAST",
    value_super_fast: "SUPER FAST",
    help_experimental: "EXPERIMENTAL",
    value_seen: "SEEN",
    value_new: "NEW",
    unit_ms: "MS",
    unit_s: "S",
    unit_min: "MIN",
    unit_h: "H",
    firmware: "FW",

    tutorial_title: "TUTORIAL",
    tutorial_note_short: "ON HOME: WEB",
    tutorial_note_long: "ON HOME: SETTINGS",
    tutorial_cards: [
        CardText {
            heading: "Move",
            lines: &["up", "down"],
        },
        CardText {
            heading: "Open and back",
            lines: &["back", "open, act"],
        },
        CardText {
            heading: "Views and Home",
            lines: &["next view", "Home"],
        },
        CardText {
            heading: "Record on Home",
            lines: &["record", "stop"],
        },
        CardText {
            heading: "Standby",
            lines: &["wake", "wake, record"],
        },
    ],
};

/// `60%`: a percent, the battery on Standby.
pub fn fmt_percent(percent: u8) -> String {
    format!("{percent}%")
}

/// `500 MS`, `20 S`: a settings value with its unit.
pub fn fmt_with_unit(value: u64, unit: &str) -> String {
    format!("{value} {unit}")
}

/// `30 MIN`, `1 H`, `2 H`: the length of an event (the `EVENT LENGTH` row).
pub fn fmt_event_len(strings: &Strings, length: Millis) -> String {
    let minutes = length.get() / 60_000;
    if minutes % 60 == 0 {
        fmt_with_unit(minutes / 60, strings.unit_h)
    } else {
        fmt_with_unit(minutes, strings.unit_min)
    }
}

/// `THU 22 OCT`: a date in the chrome's capitals; empty for a date the calendar cannot name.
fn day_caps(date: CivilDate) -> String {
    LocalTime::new(date.year(), date.month(), date.day(), 0, 0, 0)
        .map_or_else(String::new, |at| fmt_weekday_day(&at).to_uppercase())
}

/// `Thu 5 Nov`: a date as a sentence of the tables names it, the day without a leading zero.
fn day_mixed(date: CivilDate) -> String {
    format!(
        "{} {} {}",
        weekday_name(date.weekday()),
        date.day(),
        month_name(date.month())
    )
}

/// `THU` for a day of the coming week.
fn weekday_caps(date: CivilDate) -> String {
    weekday_name(date.weekday()).to_uppercase()
}

impl Strings {
    /// `ON 192.168.1.37`: the `WEB UI` value while the page has an address.
    pub fn fmt_web_on(&self, addr: Ipv4Addr) -> String {
        format!("{} {addr}", self.value_on)
    }

    /// `1500 files erased`: the running count of the `RESETTING` screen.
    pub fn fmt_erased(&self, files: u32) -> String {
        format!("{files} {}", self.resetting_erased)
    }

    /// A sum of the `COSTS ›` card: `$1.37`, `~$1.37` when it holds estimates;
    /// `<$0.01` when something was used but the cents round to nothing (`small`).
    pub fn fmt_cost_sum(&self, cents: Cents, estimated: bool, small: bool) -> String {
        let mark = if estimated { "~" } else { "" };
        if small {
            return format!("{mark}<$0.01");
        }
        format!("{mark}${cents}")
    }

    /// A part of a sum, without the dollar sign: `1.12`, `~1.12`, `<0.01` (`small`).
    pub fn fmt_cost_part(&self, cents: Cents, estimated: bool, small: bool) -> String {
        let mark = if estimated { "~" } else { "" };
        if small {
            return format!("{mark}<0.01");
        }
        format!("{mark}{cents}")
    }

    /// `+ 2 more`: what a card could not draw.
    pub fn fmt_more_lines(&self, count: usize) -> String {
        format!("+ {count} {}", self.more_lines)
    }

    /// `FW 0.1.0`: the Settings footer.
    pub fn fmt_firmware(&self, version: &str) -> String {
        format!("{} {version}", self.firmware)
    }

    /// `3 TASKS`, `1 TASK`: a count with the plural word of the table, which loses its final `S`
    /// for one (the pills of the workbench; English only).
    pub fn fmt_plural(&self, count: u32, plural: &str) -> String {
        let word = if count == 1 {
            plural.strip_suffix('S').unwrap_or(plural)
        } else {
            plural
        };
        nota_core::format::fmt_counted(count, word)
    }

    /// `TODAY · 3`: Tasks' header, the view and its open count.
    pub fn fmt_tasks_title(&self, view: &str, open: u32) -> String {
        format!("{view} \u{b7} {open}")
    }

    /// `3 DUE`: the Calendar's line of the day's due tasks.
    pub fn fmt_due(&self, count: u32) -> String {
        nota_core::format::fmt_counted(count, self.word_due)
    }

    /// `Thu 22 Oct  3 EVENTS`, `Thu 22 Oct  NO EVENTS`: the cursor's date and how many events it
    /// has, the status line of the week and the month.
    pub fn fmt_cal_status(&self, date: CivilDate, count: u32) -> String {
        let events = if count == 0 {
            self.calendar_empty.to_uppercase()
        } else {
            self.fmt_plural(count, self.caption_events)
        };
        format!(
            "{} {} {}  {events}",
            weekday_name(date.weekday()),
            date.day(),
            month_name(date.month())
        )
    }

    /// `1 H BEFORE`, `15 MIN BEFORE`: a reminder asked for relative to its event;
    /// whole hours say hours.
    pub fn fmt_before(&self, minutes: u32) -> String {
        if minutes >= 60 && minutes % 60 == 0 {
            format!("{} {}", minutes / 60, self.reminder_hours_before)
        } else {
            format!("{minutes} {}", self.reminder_minutes_before)
        }
    }

    /// The span in capitals: `THU 22 OCT  15:00-15:30`, `THU 22 OCT  15:00`, `THU 22 OCT  ALL DAY`,
    /// a trip's `THU 22 OCT - SUN 25 OCT`, a night's `THU 22 OCT  22:30 - FRI 06:45`; empty for an
    /// undated event, whose header says so.
    pub fn fmt_event_span(&self, span: EventSpan) -> String {
        match span {
            EventSpan::Undated => String::new(),
            EventSpan::AllDay { first, last } if first == last => {
                format!("{}  {}", day_caps(first), self.all_day)
            }
            EventSpan::AllDay { first, last } => {
                format!("{} - {}", day_caps(first), day_caps(last))
            }
            EventSpan::Timed {
                date,
                start_min,
                end,
            } => {
                let start = format!("{}  {}", day_caps(date), fmt_minutes(start_min));
                match end {
                    Some((end_date, end_min)) if end_date == date => {
                        format!("{start}-{}", fmt_minutes(end_min))
                    }
                    Some((end_date, end_min)) => {
                        format!(
                            "{start} - {} {}",
                            weekday_caps(end_date),
                            fmt_minutes(end_min)
                        )
                    }
                    None => start,
                }
            }
        }
    }

    /// A reminder as it was asked for: `THU 18:00`, `1 H BEFORE`, `15 MIN BEFORE`.
    pub fn fmt_reminder_when(&self, when: ReminderWhen) -> String {
        match when {
            ReminderWhen::At { date, minute } => {
                format!("{} {}", weekday_caps(date), fmt_minutes(minute))
            }
            ReminderWhen::Before(minutes) => self.fmt_before(minutes),
        }
    }

    /// The count of the further items of a change, `+1`.
    pub fn fmt_more(&self, n: u32) -> String {
        format!("{}{n}", self.unit_more)
    }

    /// What a question is waiting to do, in the chrome's capitals: `MARK DONE`, `REOPEN`,
    /// `MOVE TO THU 29 OCT 15:00`, `REPEAT: SPRINT REVIEW`, `REMIND: DENTIST`.
    pub fn fmt_pending(&self, pending: &PendingView) -> String {
        match pending {
            PendingView::Change {
                kind: ChangeKind::Done,
                ..
            } => self.pending_done.to_string(),
            PendingView::Change {
                kind: ChangeKind::Reopen,
                ..
            } => self.pending_reopen.to_string(),
            PendingView::Change {
                kind: ChangeKind::Delete,
                ..
            } => self.pending_delete.to_string(),
            PendingView::Change {
                new_date,
                new_minute,
                ..
            } => {
                let mut text = self.pending_move.to_string();
                if let Some(date) = new_date {
                    text.push(' ');
                    text.push_str(&day_caps(*date));
                }
                if let Some(minute) = new_minute {
                    text.push(' ');
                    text.push_str(&fmt_minutes(*minute));
                }
                text
            }
            PendingView::Series { title } => {
                format!("{} {}", self.pending_repeat, title.to_uppercase())
            }
            PendingView::Reminder { title } => {
                format!("{} {}", self.pending_remind, title.to_uppercase())
            }
            PendingView::Day(ask) => format!(
                "{} {} {}",
                day_caps(ask.began),
                self.day_or.to_uppercase(),
                day_caps(ask.other)
            ),
        }
    }

    /// The small hours' question as a sentence from the tables: `"Tomorrow": Wed 4 Nov or Thu 5
    /// Nov?`.
    pub fn fmt_day_question(&self, ask: &DayAsk) -> String {
        let word = match ask.word {
            DayWord::Tomorrow => self.day_word_tomorrow,
            DayWord::DayAfter => self.day_word_after,
        };
        format!(
            "\"{word}\": {} {} {}?",
            day_mixed(ask.began),
            self.day_or,
            day_mixed(ask.other)
        )
    }

    /// The day of a candidate in capitals: `THU 15:00` for a day of the coming week with a time,
    /// `THU 22 OCT` for one with none; empty without a day.
    pub fn fmt_candidate_when(&self, candidate: &CandidateLine) -> String {
        match (candidate.day, candidate.minute) {
            (Some(day), Some(minute)) => format!("{} {}", weekday_caps(day), fmt_minutes(minute)),
            (Some(day), None) => day_caps(day),
            (None, _) => String::new(),
        }
    }

    /// The Reminder's top line: `REMINDER 14:00` (the time it was due), or the word alone.
    pub fn fmt_reminder_head(&self, at: Option<(CivilDate, u16)>) -> String {
        match at {
            Some((_, minute)) => format!("{} {}", self.reminder_title, fmt_minutes(minute)),
            None => self.reminder_title.to_string(),
        }
    }

    /// The Reminder's line for the item: `DUE THU 14:00` for a task, `THU 15:00` for an event's
    /// start; `None` for an item with no date or time.
    pub fn fmt_reminder_item_when(
        &self,
        event: bool,
        date: Option<CivilDate>,
        minute: Option<u16>,
    ) -> Option<String> {
        let when = match (date, minute) {
            (Some(day), Some(minute)) => format!("{} {}", weekday_caps(day), fmt_minutes(minute)),
            (Some(day), None) => weekday_caps(day),
            (None, Some(minute)) => fmt_minutes(minute),
            (None, None) => return None,
        };
        Some(if event {
            when
        } else {
            format!("{} {when}", self.word_due)
        })
    }

    /// The cursor item of an event made by a memo: `MEMO 048`.
    pub fn fmt_memo_item(&self, memo: RecordingId) -> String {
        format!("{} {}", self.item_memo, fmt_number(memo.number()))
    }

    /// The people of an event on one line: `Ana, Jonas`.
    pub fn fmt_people(&self, people: &[String]) -> String {
        people.join(", ")
    }

    /// The memo state in words for the memo detail (`Failed: Rejected audio`).
    pub fn fmt_status_word(&self, word: StatusWord) -> String {
        nota_core::format::fmt_status_word(word)
    }

    /// The memo state as BODY lines of at most `max_lines` within `width`: the words
    /// of [`Strings::fmt_status_word`] wrapped, but a memo set aside says `Set
    /// aside` on a line of its own and the reason in words under it, so a reason is never split from its
    /// title in the middle (`Set aside: Service / error 503`). A queued memo that will be tried again
    /// is the same shape: `Will retry` and the reason under it.
    pub fn status_lines(&self, word: StatusWord, width: i32, max_lines: usize) -> Vec<String> {
        let (title, reason) = match word {
            StatusWord::SetAside(Reason::Transient(class))
            | StatusWord::OrganiseSetAside(OrgReason::Transient(class)) => {
                (self.aside_title, self.aside_words(class))
            }
            StatusWord::SetAside(reason) => (self.aside_title, reason.as_str().into_owned()),
            StatusWord::OrganiseSetAside(reason) => {
                (self.aside_title, reason.as_str().into_owned())
            }
            StatusWord::WillRetry(class) => (self.retry_title, self.aside_words(class)),
            _ => return font::wrap(Face::Body, &self.fmt_status_word(word), width, max_lines),
        };
        let mut lines = vec![title.to_owned()];
        lines.extend(font::wrap(
            Face::Body,
            &reason,
            width,
            max_lines.saturating_sub(1),
        ));
        lines
    }

    /// A set-aside memo's reason in words, from the class of its last failure: the
    /// network kinds that never count toward set aside (`dns` and the like) read `No connection`.
    pub fn aside_words(&self, class: Class) -> String {
        match class {
            Class::Net(NetKind::Timeout) => self.aside_timeout.to_owned(),
            Class::Net(NetKind::Lost) => self.aside_lost.to_owned(),
            Class::Net(NetKind::Source) => self.aside_source.to_owned(),
            Class::Net(_) => self.aside_offline.to_owned(),
            Class::Http(status) if status.get() == 200 => self.aside_unusable.to_owned(),
            Class::Incomplete => self.aside_incomplete.to_owned(),
            Class::Http(status) => format!("{} {}", self.aside_service, status.get()),
        }
    }

    /// An update image's refusal in words: the first stage of the check that failed.
    pub const fn refusal(&self, why: Refusal) -> &'static str {
        match why {
            Refusal::Size => self.refuse_size,
            Refusal::Hash => self.refuse_hash,
            Refusal::Unreadable => self.refuse_unreadable,
            Refusal::NotAnImage => self.refuse_not_image,
            Refusal::WrongChip => self.refuse_chip,
            Refusal::NoDescriptor => self.refuse_not_ours,
            Refusal::WrongKind => self.refuse_kind,
            Refusal::OtherBoard => self.refuse_board,
            Refusal::OlderData => self.refuse_data,
            Refusal::UpdaterTooOld => self.refuse_updater,
            Refusal::Unsigned => self.refuse_unsigned,
            Refusal::UnknownKey => self.refuse_key,
            Refusal::BadSignature => self.refuse_signature,
        }
    }

    /// Why the last update look failed, in words; the screen adds the time.
    pub const fn look_failure(&self, why: LookFailure) -> &'static str {
        match why {
            LookFailure::NoAnswer => self.look_no_answer,
            LookFailure::BadAnswer => self.look_bad_answer,
        }
    }

    /// `5.2 GB free`: the drive screen's TITLE.
    pub fn fmt_drive_free(&self, bytes: u64) -> String {
        format!("{} {} {}", gib(bytes), self.drive_gb, self.drive_free)
    }

    /// `OF 7.4 GB`: the volume's size under it.
    pub fn fmt_drive_of(&self, bytes: u64) -> String {
        format!("{} {} {}", self.drive_of, gib(bytes), self.drive_gb)
    }

    /// `4.4 MB`: one decimal of MiB, rounded half up.
    pub fn fmt_upd_size(&self, bytes: u64) -> String {
        format!("{} {}", mib(bytes), self.upd_mb)
    }

    /// `1.8 OF 4.4 MB ON THE CARD`: a kept part of a download.
    pub fn fmt_upd_part(&self, have: u64, size: u64) -> String {
        let size = self.fmt_upd_size(size);
        format!(
            "{} {} {size} {}",
            mib(have),
            self.upd_of,
            self.upd_on_the_card
        )
    }

    /// The line under an offered release: `4.4 MB · 12 NOV`, either alone, or nothing.
    pub fn fmt_upd_release(&self, size: Option<u64>, published: Option<&LocalTime>) -> String {
        let size = size.map(|bytes| self.fmt_upd_size(bytes));
        let date =
            published.map(|at| format!("{} {}", at.day(), month_name(at.month())).to_uppercase());
        match (size, date) {
            (Some(size), Some(date)) => format!("{size} \u{b7} {date}"),
            (one, other) => one.or(other).unwrap_or_default(),
        }
    }

    /// The channel's line on the `UPDATE` card.
    pub const fn upd_channel(&self, channel: UpdateChannel) -> &'static str {
        match channel {
            UpdateChannel::Stable => self.upd_stable,
            UpdateChannel::Preview => self.upd_preview,
        }
    }

    /// `ABOUT ›`'s state in TITLE and its note in BODY; `None` is a chip that could not be read.
    pub const fn about_state(&self, lock: Option<Lock>) -> (&'static str, &'static str) {
        match lock {
            Some(Lock::Open) => (self.about_open, self.about_open_note),
            Some(Lock::Locked) => (self.about_locked, self.about_locked_note),
            Some(Lock::Partial) => (self.about_partial, self.about_partial_note),
            None => (self.about_unread, self.about_unread_note),
        }
    }

    /// `4 PRESSES`: the pattern's length on the `LOCK` options card.
    pub fn fmt_lock_presses(&self, n: usize) -> String {
        format!("{n} {}", self.lock_presses)
    }

    /// `12 TRIES`: the wipe's threshold.
    pub fn fmt_lock_tries(&self, n: u8) -> String {
        format!("{n} {}", self.lock_tries)
    }

    /// `3 TRIES LEFT`, `1 TRY LEFT`: the combination lock's warning before the wipe.
    pub fn fmt_lock_tries_left(&self, n: u32) -> String {
        let word = if n == 1 {
            self.lock_try
        } else {
            self.lock_tries
        };
        format!("{n} {word} {}", self.lock_left)
    }

    /// `6 WRONG TRIES · SHOWN ONCE`: the wait screen's count of the failures in a row.
    pub fn fmt_lock_failures(&self, n: u32) -> String {
        format!("{n} {} \u{b7} {}", self.lock_failures, self.lock_shown_once)
    }

    /// `Press 4 times`: the pattern card's heading.
    pub fn fmt_lock_press(&self, n: usize) -> String {
        format!("{} {n} {}", self.lock_press, self.lock_times)
    }

    /// A trusted key's name: `PROJECT`, `OWNER`, `KEY 3`.
    pub fn key_name(&self, name: KeyName) -> String {
        match name {
            KeyName::Project => self.key_project.to_string(),
            KeyName::Backup => self.key_backup.to_string(),
            KeyName::Development => self.key_development.to_string(),
            KeyName::Owner => self.key_owner.to_string(),
            KeyName::Slot(slot) => format!("{} {}", self.key_slot, u16::from(slot) + 1),
        }
    }

    /// The first condition an update lacks, in words: the screen or the page that started it says it, nothing changes.
    pub const fn cannot_start(&self, missing: Missing) -> &'static str {
        match missing {
            Missing::Card => self.upd_no_card,
            Missing::Room => self.upd_no_room,
            Missing::Battery => self.upd_low_battery,
            Missing::Recording => self.upd_recording,
            Missing::Playing => self.upd_playing,
            Missing::Slot => self.upd_usb_needed,
            Missing::Fit(why) => self.misfit(why),
        }
    }

    /// Why a release does not install on this device, from `manifest::Refusal`.
    pub const fn misfit(&self, why: Misfit) -> &'static str {
        match why {
            Misfit::Inconsistent => self.upd_unusable,
            Misfit::Board => self.refuse_board,
            Misfit::Chip => self.refuse_chip,
            Misfit::UpdaterTooOld => self.upd_usb_needed,
            Misfit::DataGeneration => self.refuse_data,
        }
    }

    /// Why a download stopped with its part kept.
    pub const fn stopped(&self, why: Stop) -> &'static str {
        match why {
            Stop::Recording => self.upd_paused_recording,
            Stop::TimeUp => self.upd_paused_time,
            Stop::Owner => self.upd_paused_owner,
            Stop::Net(FetchError::Unreachable) => self.aside_offline,
            Stop::Net(FetchError::Refused) => self.upd_net_refused,
            Stop::Net(FetchError::Cut) => self.upd_net_cut,
        }
    }

    /// Why an update did not go on while the device runs unchanged.
    pub const fn install_failure(&self, why: Failure) -> &'static str {
        match why {
            Failure::Card => self.upd_card_error,
            Failure::Keep(Keep::Card) => self.upd_card_error,
            Failure::Keep(_) => self.upd_keep_failed,
            Failure::Handover => self.upd_handover_failed,
        }
    }

    /// The kind line of the notice shown once after an update ended: `UPDATE`, or
    /// `UPDATE TO 0.3.0 FAILED`.
    pub fn notice_kind(&self, notice: &Notice) -> String {
        match notice {
            Notice::Updated(_) => self.upd_notice_kind.to_owned(),
            Notice::Failed { failed, .. } => {
                format!("{} {failed} {}", self.upd_to, self.upd_failed_tail)
            }
        }
    }

    /// The message of that notice: `Updated to 0.3.0`, or `Back on 0.2.0`.
    pub fn notice_message(&self, notice: &Notice) -> String {
        match notice {
            Notice::Updated(version) => format!("{} {version}", self.upd_updated_to),
            Notice::Failed { back_on, .. } => format!("{} {back_on}", self.upd_back_on),
        }
    }

    /// `30 % OR USB`: the detail of the battery's missing condition, the other conditions need none.
    pub fn fmt_upd_battery(&self) -> String {
        format!("{P_UPD_BAT} % {}", self.upd_or_usb)
    }

    /// `0.1.0 STAYS`: the running version after a stopped update.
    pub fn fmt_upd_stays(&self, version: &nota_core::update::version::Version) -> String {
        format!("{version} {}", self.upd_stays)
    }

    /// `UPDATE TO 0.2.0`: the head of the list of steps.
    pub fn fmt_upd_to(&self, version: &nota_core::update::version::Version) -> String {
        format!("{} {version}", self.upd_to)
    }

    /// `KEEP 0.1.0`: the step that copies the running version aside.
    pub fn fmt_upd_keep(&self, version: &nota_core::update::version::Version) -> String {
        format!("{} {version}", self.upd_step_keep)
    }

    /// `1.8/4.4 MB`: the download's bytes so far on its row.
    pub fn fmt_upd_progress(&self, done: u64, total: u64) -> String {
        format!("{}/{} {}", mib(done), mib(total), self.upd_mb)
    }

    /// `0.2.0 now?`: the second line of the install question.
    pub fn fmt_install_now(&self, version: &nota_core::update::version::Version) -> String {
        format!("{version} {}", self.dialog_install_now)
    }

    /// `0.1.0 to 0.2.0`: B's second line while it copies forward.
    pub fn fmt_updater_versions(
        &self,
        from: &nota_core::update::version::Version,
        to: &nota_core::update::version::Version,
    ) -> String {
        format!("{from} {} {to}", self.updater_to)
    }

    /// `to 0.1.0`: B's second line while it puts the previous version back.
    pub fn fmt_updater_back_to(&self, to: &nota_core::update::version::Version) -> String {
        format!("{} {to}", self.updater_to)
    }

    /// `0.2.0 did not start.`: why B puts the previous version back.
    pub fn fmt_updater_failed(&self, failed: &nota_core::update::version::Version) -> String {
        format!("{failed} {}", self.updater_did_not_start)
    }

    /// `Updater 1`: B's version at the foot of its last-resort screen.
    pub fn fmt_updater_version(&self, version: u32) -> String {
        format!("{} {version}", self.updater_name)
    }

    /// `NOT SET`, `SET`, `REJECTED`, `NO CREDIT`: the `API KEY` row's value.
    pub fn fmt_key_state(&self, state: KeyState) -> &'static str {
        nota_core::format::fmt_key_state(state)
    }

    /// `MEMO 048  22 OCT`: the memo line of the question dialog; the day
    /// is left out when the memo's date is unknown.
    pub fn fmt_memo_dated(&self, memo: &str, day: Option<&str>) -> String {
        match day {
            Some(day) => format!("{}  {}", memo.to_uppercase(), day.to_uppercase()),
            None => memo.to_uppercase(),
        }
    }

    /// `3 TO TRANSCRIBE`, `99+ TO TRANSCRIBE`: the queue count of Standby.
    pub fn fmt_to_transcribe(&self, count: u32) -> String {
        format!(
            "{} {}",
            nota_core::format::fmt_count_capped(count, P_TX_COUNT_MAX),
            self.to_transcribe
        )
    }

    /// The name of a Menu entry.
    pub const fn menu_entry(&self, entry: MenuEntry) -> &'static str {
        match entry {
            MenuEntry::Memos => self.menu_memos,
            MenuEntry::Tasks => self.menu_tasks,
            MenuEntry::Calendar => self.menu_calendar,
            MenuEntry::Projects => self.menu_projects,
            MenuEntry::Questions => self.menu_questions,
            MenuEntry::Settings => self.menu_settings,
        }
    }

    /// The name of a Settings level: its sub-menu row's key.
    pub const fn settings_level(&self, level: SettingsLevel) -> &'static str {
        match level {
            SettingsLevel::Top => self.settings_title,
            SettingsLevel::Defaults => self.setting_defaults,
            SettingsLevel::Display => self.setting_display,
            SettingsLevel::Buttons => self.setting_buttons,
            SettingsLevel::Advanced => self.setting_advanced,
            SettingsLevel::Reset => self.setting_reset,
        }
    }

    /// The header context of a Settings level: `SETTINGS` at the top, the level's own name below
    /// it (`DISPLAY`).
    pub fn fmt_settings_title(&self, level: SettingsLevel) -> String {
        self.settings_level(level).to_string()
    }

    /// The key of a Settings row.
    pub const fn setting(&self, key: SettingKey) -> &'static str {
        match key {
            SettingKey::Wifi => self.setting_wifi,
            SettingKey::Zone => self.setting_zone,
            SettingKey::WebUi => self.setting_web,
            SettingKey::Volume => self.setting_volume,
            SettingKey::Sleep => self.setting_sleep,
            SettingKey::Invert => self.setting_invert,
            SettingKey::Refresh => self.setting_refresh,
            SettingKey::Hold => self.setting_hold,
            SettingKey::Rail => self.setting_rail,
            SettingKey::ShortcutA => self.setting_shortcut_a,
            SettingKey::ShortcutB => self.setting_shortcut_b,
            SettingKey::Tutorial => self.setting_tutorial,
            SettingKey::Transcribe => self.setting_transcribe,
            SettingKey::Sending => self.setting_sending,
            SettingKey::ApiKey => self.setting_api_key,
            SettingKey::Organise => self.setting_organise,
            SettingKey::Costs => self.setting_costs,
            SettingKey::Update => self.setting_update,
            SettingKey::About => self.setting_about,
            SettingKey::Lock => self.setting_lock,
            SettingKey::Reminders => self.setting_reminders,
            SettingKey::BatterySaver => self.setting_battery_saver,
            SettingKey::DrawMode => self.setting_draw_mode,
            SettingKey::Advanced => self.setting_advanced,
            SettingKey::EventLen => self.setting_event_len,
            SettingKey::Morning => self.setting_morning,
            SettingKey::Menu(level) => self.settings_level(level),
            SettingKey::ResetSettings => self.setting_reset_settings,
            SettingKey::ResetAll => self.setting_reset_all,
            SettingKey::ResetPassword => self.setting_reset_password,
            SettingKey::UsbFlash => self.setting_usb_flash,
            SettingKey::UsbDrive => self.setting_usb_drive,
            #[cfg(feature = "fieldlog")]
            SettingKey::Mark => MARK_WORD,
        }
    }

    /// The word of a button label.
    pub const fn label(&self, label: Label) -> &'static str {
        match label {
            Label::Up => self.label_up,
            Label::Down => self.label_down,
            Label::Back => self.label_back,
            Label::Rec => self.label_rec,
            Label::Stop => self.label_stop,
            Label::Cancel => self.label_cancel,
            Label::Open => self.label_open,
            Label::Ok => self.label_ok,
            Label::Done => self.label_done,
            Label::Later => self.label_later,
            Label::Dismiss => self.label_dismiss,
            Label::Del => self.label_del,
            Label::Yes => self.label_yes,
            Label::No => self.label_no,
            Label::Menu => self.label_menu,
            Label::Set => self.label_set,
            Label::Play => self.label_play,
            Label::Pause => self.label_pause,
            Label::Memos => self.label_memos,
            Label::Tasks => self.label_tasks,
            Label::Cal => self.label_cal,
            Label::Proj => self.label_proj,
            Label::Web => self.label_web,
            Label::Undo => self.label_undo,
            Label::Drop => self.label_drop,
            Label::Retry => self.label_retry,
            Label::Start => self.label_start,
            Label::Resume => self.label_resume,
            Label::Check => self.label_check,
            Label::Format => self.label_format,
            Label::Plain => self.label_plain,
            Label::Clr => self.label_clr,
            Label::Week => self.label_week,
            Label::Month => self.label_month,
            Label::Today => self.label_today,
            Label::Overdue => self.label_overdue,
            Label::Inbox => self.label_inbox,
            Label::All => self.label_all,
            Label::Day => self.label_day,
            Label::Text => self.label_text,
            Label::Gist => self.label_gist,
            Label::Memo => self.label_memo,
        }
    }

    /// The label words, named, for the tests that measure them.
    pub fn labels(&self) -> Vec<(&'static str, &'static str)> {
        Label::ALL
            .into_iter()
            .map(|label| (self.label_name(label), self.label(label)))
            .collect()
    }

    const fn label_name(&self, label: Label) -> &'static str {
        match label {
            Label::Up => "label_up",
            Label::Down => "label_down",
            Label::Back => "label_back",
            Label::Rec => "label_rec",
            Label::Stop => "label_stop",
            Label::Cancel => "label_cancel",
            Label::Open => "label_open",
            Label::Ok => "label_ok",
            Label::Done => "label_done",
            Label::Later => "label_later",
            Label::Dismiss => "label_dismiss",
            Label::Del => "label_del",
            Label::Yes => "label_yes",
            Label::No => "label_no",
            Label::Menu => "label_menu",
            Label::Set => "label_set",
            Label::Play => "label_play",
            Label::Pause => "label_pause",
            Label::Memos => "label_memos",
            Label::Tasks => "label_tasks",
            Label::Cal => "label_cal",
            Label::Proj => "label_proj",
            Label::Web => "label_web",
            Label::Undo => "label_undo",
            Label::Drop => "label_drop",
            Label::Retry => "label_retry",
            Label::Start => "label_start",
            Label::Resume => "label_resume",
            Label::Check => "label_check",
            Label::Format => "label_format",
            Label::Plain => "label_plain",
            Label::Clr => "label_clr",
            Label::Week => "label_week",
            Label::Month => "label_month",
            Label::Today => "label_today",
            Label::Overdue => "label_overdue",
            Label::Inbox => "label_inbox",
            Label::All => "label_all",
            Label::Day => "label_day",
            Label::Text => "label_text",
            Label::Gist => "label_gist",
            Label::Memo => "label_memo",
        }
    }

    /// The text of a toast; a failed setup join names the network.
    pub fn toast<'a>(&self, kind: &'a ToastKind) -> ToastText<'a> {
        match kind {
            ToastKind::SettingClock => self.toast_setting_clock,
            ToastKind::CardFull { kept: false } => self.toast_card_full,
            ToastKind::CardFull { kept: true } => self.toast_card_full_kept,
            ToastKind::RecordingLimit => self.toast_recording_limit,
            ToastKind::NoCard => self.toast_no_card,
            ToastKind::SaveFailed => self.toast_save_failed,
            ToastKind::TooShort => self.toast_too_short,
            ToastKind::CannotPlay => self.toast_cannot_play,
            ToastKind::BatteryLow => self.toast_battery_low,
            ToastKind::DeleteFailed => self.toast_delete_failed,
            ToastKind::WebBatteryTooLow => self.toast_web_battery_too_low,
            ToastKind::WebClosedBatteryLow => self.toast_web_closed_battery_low,
            ToastKind::NotYet => self.toast_not_yet,
            ToastKind::TxKeyRejected => self.toast_tx_key_rejected,
            ToastKind::TxNoCredit => self.toast_tx_no_credit,
            ToastKind::SetOnThePage => self.toast_set_on_the_page,
            ToastKind::Done => self.toast_done,
            ToastKind::Reopened => self.toast_reopened,
            ToastKind::Undone => self.toast_undone,
            ToastKind::Dropped => self.toast_dropped,
            ToastKind::Queued => self.toast_queued,
            ToastKind::AgendaFull => self.toast_agenda_full,
            ToastKind::Pulled(_) => self.toast_pulled,
            ToastKind::Synced(..) => self.toast_synced,
            ToastKind::UsbFlashBusy => self.toast_usb_flash_busy,
            ToastKind::CardReady(CardFormat::Encrypted) => self.toast_card_ready_encrypted,
            ToastKind::CardReady(CardFormat::Plain) => self.toast_card_ready_plain,
            ToastKind::CardAdopted => self.toast_card_adopted,
            ToastKind::CardFailed(CardFailure::Failed) => self.toast_card_failed,
            ToastKind::CardFailed(CardFailure::Gone) => self.toast_card_gone,
            ToastKind::CardFailed(CardFailure::TooSmall) => self.toast_card_too_small,
            ToastKind::CardFailed(CardFailure::TooLarge) => self.toast_card_too_large,
            ToastKind::EjectFirst => self.toast_eject_first,
            ToastKind::CardRepaired => self.toast_card_repaired,
            ToastKind::UpdateMissing(missing) => ToastText {
                kind: self.upd_cant,
                message: self.cannot_start(*missing),
                detail: None,
            },
            ToastKind::UpdatePaused(why) => ToastText {
                kind: self.upd_paused_kind,
                message: self.stopped(*why),
                detail: Some(self.upd_part_kept),
            },
            ToastKind::UpdateRefused { why, .. } => ToastText {
                kind: self.upd_stopped_kind,
                message: self.refusal(*why),
                detail: None,
            },
            ToastKind::UpdateFailed { why, .. } => ToastText {
                kind: self.upd_stopped_kind,
                message: self.install_failure(*why),
                detail: None,
            },
            ToastKind::UpdateNotice(Notice::Updated(_)) => ToastText {
                kind: self.upd_notice_kind,
                message: self.upd_updated_to,
                detail: None,
            },
            ToastKind::UpdateNotice(Notice::Failed { .. }) => ToastText {
                kind: self.upd_to,
                message: self.upd_back_on,
                detail: Some(self.upd_not_offered),
            },
            #[cfg(feature = "fieldlog")]
            ToastKind::Mark(_) => ToastText {
                kind: MARK_KIND,
                message: MARK_WORD,
                detail: None,
            },
            ToastKind::SetupJoinFailed(ssid) => ToastText {
                kind: self.toast_join_failed,
                message: ssid.as_str(),
                detail: None,
            },
        }
    }

    /// The message of a toast: its text, but for the pull's, which names the count (`3 changes from
    /// n8n`, `1 change from n8n`).
    pub fn toast_message(&self, kind: &ToastKind) -> String {
        match kind {
            ToastKind::Pulled(1) => self.toast_pulled_one.to_owned(),
            ToastKind::Pulled(n) => format!("{n} {}", self.toast_pulled.message),
            ToastKind::Synced(1, _) => self.toast_synced_one.to_owned(),
            ToastKind::Synced(n, _) => format!("{n} {}", self.toast_synced.message),
            ToastKind::UpdateNotice(notice) => self.notice_message(notice),
            #[cfg(feature = "fieldlog")]
            ToastKind::Mark(n) => format!("{MARK_WORD} {n}"),
            _ => self.toast(kind).message.to_owned(),
        }
    }

    /// A provider's word.
    pub fn conn_kind(&self, kind: nota_core::connect::Kind) -> &'static str {
        use nota_core::connect::Kind;
        match kind {
            Kind::CalDav => self.conn_caldav,
            Kind::Microsoft => self.conn_microsoft,
            Kind::Google => self.conn_google,
        }
    }

    /// A row's name on the connection page.
    pub fn conn_slot(&self, slot: nota_core::connect::Slot) -> &'static str {
        match slot {
            nota_core::connect::Slot::Cal => self.conn_calendar,
            nota_core::connect::Slot::Task => self.conn_tasks,
        }
    }

    /// The cause of a problem in BODY; a vanished calendar and a vanished list have their own words.
    pub fn conn_cause(
        &self,
        slot: nota_core::connect::Slot,
        problem: nota_core::connect::Problem,
    ) -> &'static str {
        use nota_core::connect::{Problem, Slot};
        match problem {
            Problem::Revoked => self.conn_revoked,
            Problem::Password => self.conn_password,
            Problem::Server => self.conn_server,
            Problem::Certificate => self.conn_certificate,
            Problem::Gone if slot == Slot::Cal => self.conn_calendar_gone,
            Problem::Gone => self.conn_list_gone,
            Problem::Permission => self.conn_permission,
        }
    }

    /// `Read today 14:32`, `Read yesterday 09:05`, `Read 21 Oct 18:40`; `Not read yet` while there is no time.
    pub fn fmt_conn_read(&self, read: Option<Stamp>) -> String {
        let Some(stamp) = read else {
            return self.conn_not_read.to_owned();
        };
        let text = stamp.text();
        match stamp.day {
            Day::On { .. } => format!("{} {text}", self.conn_read),
            _ => {
                let mut chars = text.chars();
                let lowered = chars
                    .next()
                    .map_or_else(String::new, |c| c.to_lowercase().chain(chars).collect());
                format!("{} {lowered}", self.conn_read)
            }
        }
    }

    /// The counts under a connected row: `2 WAITING`, `3 NOT SYNCED`, both joined with ` · `, or
    /// `NOTHING WAITING` when neither is over zero.
    pub fn fmt_conn_counts(&self, waiting: u32, not_synced: u32) -> String {
        let mut parts = Vec::new();
        if waiting > 0 {
            parts.push(format!("{waiting} {}", self.conn_waiting));
        }
        if not_synced > 0 {
            parts.push(format!("{not_synced} {}", self.conn_not_synced));
        }
        if parts.is_empty() {
            return self.conn_nothing_waiting.to_owned();
        }
        parts.join(" \u{b7} ")
    }

    /// `FIX ON THE PAGE`, with `5 WAITING · ` before it when the problem holds changes.
    pub fn fmt_conn_fix(&self, held: u32) -> String {
        if held == 0 {
            return self.conn_fix_on_page.to_owned();
        }
        format!(
            "{held} {} \u{b7} {}",
            self.conn_waiting, self.conn_fix_on_page
        )
    }

    /// `FULL: 40 EVENTS LEFT OUT`, `FULL: 1 TASK LEFT OUT`.
    pub fn fmt_conn_full(&self, slot: nota_core::connect::Slot, left_out: u32) -> String {
        let plural = match slot {
            nota_core::connect::Slot::Cal => self.caption_events,
            nota_core::connect::Slot::Task => self.conn_tasks,
        };
        format!(
            "{} {} {}",
            self.conn_full,
            self.fmt_plural(left_out, plural),
            self.conn_left_out
        )
    }

    /// The kind line of a toast: its text, but for the update's notice of a failure, which names the version.
    pub fn toast_kind(&self, kind: &ToastKind) -> String {
        match kind {
            ToastKind::UpdateNotice(notice) => self.notice_kind(notice),
            ToastKind::Synced(_, kinds) => kinds
                .iter()
                .map(|k| self.conn_kind(k))
                .collect::<Vec<_>>()
                .join(" · "),
            _ => self.toast(kind).kind.to_owned(),
        }
    }

    /// The detail line of a toast: its text, but for the update's, which name the battery or the running version.
    pub fn toast_detail(&self, kind: &ToastKind) -> Option<String> {
        match kind {
            ToastKind::UpdateMissing(Missing::Battery) => Some(self.fmt_upd_battery()),
            ToastKind::UpdateRefused { stays, .. } | ToastKind::UpdateFailed { stays, .. } => {
                Some(self.fmt_upd_stays(stays))
            }
            _ => self.toast(kind).detail.map(str::to_owned),
        }
    }

    /// Every fixed toast text, named, for the tests that measure them.
    pub fn toasts(&self) -> [(&'static str, ToastText<'static>); 34] {
        [
            ("toast_setting_clock", self.toast_setting_clock),
            ("toast_card_full", self.toast_card_full),
            ("toast_card_full_kept", self.toast_card_full_kept),
            ("toast_recording_limit", self.toast_recording_limit),
            ("toast_no_card", self.toast_no_card),
            ("toast_save_failed", self.toast_save_failed),
            ("toast_too_short", self.toast_too_short),
            ("toast_cannot_play", self.toast_cannot_play),
            ("toast_battery_low", self.toast_battery_low),
            ("toast_delete_failed", self.toast_delete_failed),
            ("toast_web_battery_too_low", self.toast_web_battery_too_low),
            (
                "toast_web_closed_battery_low",
                self.toast_web_closed_battery_low,
            ),
            ("toast_not_yet", self.toast_not_yet),
            ("toast_tx_key_rejected", self.toast_tx_key_rejected),
            ("toast_tx_no_credit", self.toast_tx_no_credit),
            ("toast_set_on_the_page", self.toast_set_on_the_page),
            ("toast_done", self.toast_done),
            ("toast_reopened", self.toast_reopened),
            ("toast_undone", self.toast_undone),
            ("toast_dropped", self.toast_dropped),
            ("toast_queued", self.toast_queued),
            ("toast_agenda_full", self.toast_agenda_full),
            ("toast_pulled", self.toast_pulled),
            ("toast_synced", self.toast_synced),
            ("toast_usb_flash_busy", self.toast_usb_flash_busy),
            (
                "toast_card_ready_encrypted",
                self.toast_card_ready_encrypted,
            ),
            ("toast_card_ready_plain", self.toast_card_ready_plain),
            ("toast_card_adopted", self.toast_card_adopted),
            ("toast_card_failed", self.toast_card_failed),
            ("toast_card_gone", self.toast_card_gone),
            ("toast_card_too_small", self.toast_card_too_small),
            ("toast_card_too_large", self.toast_card_too_large),
            ("toast_eject_first", self.toast_eject_first),
            ("toast_card_repaired", self.toast_card_repaired),
        ]
    }

    /// Every string with the face it is drawn in (a toast's kind and detail in LABEL, its message
    /// in TITLE). Destructures the whole struct, so a new field that is not listed here does not
    /// compile.
    pub fn entries(&self) -> Vec<Entry> {
        let Strings {
            no_card_title,
            memos_empty,
            length_unknown,
            rec_live,
            dialog_delete,
            dialog_delete_question,
            dialog_also_delete,
            dialog_drop_question,
            dialog_changed_since,
            dialog_reset,
            dialog_reset_question,
            dialog_reset_goes,
            dialog_reset_card_question,
            dialog_reset_card_goes,
            dialog_reset_card_stays,
            dialog_reset_key_goes,
            dialog_reset_password_question,
            dialog_reset_password_goes,
            dialog_usb_flash,
            dialog_usb_flash_question,
            dialog_usb_flash_goes,
            dialog_card_encrypt,
            dialog_card_encrypt_question,
            dialog_card_plain,
            dialog_card_plain_question,
            dialog_card_goes,
            card_context,
            card_encrypting_top,
            card_encrypting_title,
            card_formatting_top,
            card_formatting_title,
            card_keep_in,
            card_time_encrypt,
            card_time_plain,
            card_unreadable_plain,
            card_unreadable_other,
            card_unreadable_encrypted,
            card_unreadable_unknown,
            card_unreadable_title,
            card_choice_encrypt,
            card_choice_encrypt_note,
            card_choice_plain,
            card_choice_plain_note,
            card_choice_format,
            card_choice_format_note,
            card_choice_leave,
            card_choice_leave_note,
            card_foot_untouched,
            card_foot_missing,
            resetting_title,
            resetting_body,
            resetting_erased,
            setup_join_caption,
            setup_page_caption,
            setup_text_caption,
            setup_fallback,
            setup_key_ssid,
            setup_key_pass,
            setup_key_addr,
            ready_caption,
            first_run_caption,
            local_suffix,
            joining_caption,
            joining_any,
            toast_setting_clock,
            toast_card_full,
            toast_card_full_kept,
            toast_recording_limit,
            toast_no_card,
            toast_save_failed,
            toast_too_short,
            toast_cannot_play,
            toast_battery_low,
            toast_delete_failed,
            toast_web_battery_too_low,
            toast_web_closed_battery_low,
            toast_not_yet,
            toast_tx_key_rejected,
            toast_tx_no_credit,
            toast_set_on_the_page,
            toast_done,
            toast_reopened,
            toast_undone,
            toast_dropped,
            toast_queued,
            toast_agenda_full,
            toast_pulled,
            toast_usb_flash_busy,
            toast_card_ready_encrypted,
            toast_card_ready_plain,
            toast_card_adopted,
            toast_card_failed,
            toast_card_gone,
            toast_card_too_small,
            toast_card_too_large,
            toast_eject_first,
            toast_card_repaired,
            toast_pulled_one,
            toast_synced,
            toast_synced_one,
            conn_caldav,
            conn_microsoft,
            conn_google,
            conn_page,
            conn_calendar,
            conn_tasks,
            conn_not_connected,
            conn_not_read,
            conn_read,
            conn_revoked,
            conn_password,
            conn_server,
            conn_certificate,
            conn_calendar_gone,
            conn_list_gone,
            conn_permission,
            conn_connect_on_page,
            conn_fix_on_page,
            conn_waiting,
            conn_not_synced,
            conn_nothing_waiting,
            conn_full,
            conn_left_out,
            toast_join_failed,
            unsupported_title,
            unsupported_body,
            usb_flash_title,
            usb_flash_body,
            hello_word,
            word_start,
            label_rec,
            label_stop,
            label_cancel,
            label_open,
            label_ok,
            label_done,
            label_later,
            label_dismiss,
            label_del,
            label_yes,
            label_no,
            label_up,
            label_down,
            label_back,
            label_menu,
            label_memos,
            label_tasks,
            label_cal,
            label_proj,
            label_web,
            label_undo,
            label_drop,
            label_retry,
            label_start,
            label_resume,
            label_check,
            label_format,
            label_plain,
            label_clr,
            label_week,
            label_month,
            label_today,
            label_overdue,
            label_inbox,
            label_all,
            label_day,
            label_text,
            label_gist,
            label_memo,
            card_transcript,
            card_summary,
            card_tags,
            card_people,
            label_set,
            label_play,
            label_pause,
            section_home,
            section_memos,
            section_tasks,
            section_calendar,
            section_projects,
            todo,
            not_yet,
            to_transcribe,
            due_today,
            caption_open,
            pill_edits,
            word_moved,
            word_deleted,
            word_asked,
            word_undone,
            group_overdue,
            group_today,
            group_upcoming,
            group_no_date,
            group_done,
            tasks_empty,
            calendar_empty,
            questions_empty,
            all_day,
            word_due,
            item_memo,
            item_answer,
            answer_waiting,
            answer_failed,
            answer_set_aside,
            aside_title,
            retry_title,
            aside_timeout,
            aside_lost,
            aside_source,
            aside_unusable,
            aside_incomplete,
            refuse_size,
            refuse_hash,
            refuse_unreadable,
            refuse_not_image,
            refuse_chip,
            refuse_not_ours,
            refuse_kind,
            refuse_board,
            refuse_data,
            refuse_updater,
            refuse_unsigned,
            refuse_key,
            refuse_signature,
            look_no_answer,
            look_bad_answer,
            upd_no_card,
            upd_no_room,
            upd_low_battery,
            upd_recording,
            upd_playing,
            upd_usb_needed,
            upd_unusable,
            upd_paused_recording,
            upd_paused_time,
            upd_paused_owner,
            upd_net_refused,
            upd_net_cut,
            upd_card_error,
            upd_keep_failed,
            upd_handover_failed,
            upd_updated_to,
            upd_to,
            upd_back_on,
            setting_update,
            upd_new_version,
            upd_up_to_date,
            upd_running,
            upd_looked,
            upd_look_failed,
            upd_never,
            upd_next_look,
            upd_with_a_sync,
            upd_takes,
            upd_card_file,
            upd_stable,
            upd_preview,
            upd_mb,
            upd_of,
            upd_on_the_card,
            dialog_install,
            dialog_install_question,
            dialog_install_now,
            dialog_install_goes,
            upd_cant,
            upd_or_usb,
            upd_paused_kind,
            upd_part_kept,
            upd_stopped_kind,
            upd_stays,
            upd_notice_kind,
            upd_failed_tail,
            upd_not_offered,
            upd_step_download,
            upd_step_check,
            upd_step_keep,
            upd_step_restart,
            upd_step_minute,
            upd_hold_to_record,
            upd_no_buttons,
            upd_until_restart,
            updater_installing,
            updater_to,
            updater_going_back,
            updater_did_not_start,
            updater_dont_remove,
            updater_the_card,
            updater_restarts,
            updater_insert,
            updater_then_a,
            updater_put_file,
            updater_on_the_card,
            updater_then_press_a,
            updater_file_there,
            updater_name,
            setting_lock,
            lock_form,
            lock_pattern,
            lock_presses,
            lock_titles,
            lock_wipe,
            lock_tries,
            lock_continue,
            lock_turn_off,
            lock_new_pattern,
            lock_pattern_again,
            lock_current_pattern,
            lock_press,
            lock_times,
            lock_buttons,
            lock_clears,
            lock_back,
            lock_for_pin,
            lock_pin,
            lock_new_pin,
            lock_pin_again,
            lock_up,
            lock_down,
            lock_next,
            lock_ok,
            lock_too_simple,
            lock_not_same,
            lock_wrong_pattern,
            lock_wrong_pin,
            lock_unlock,
            lock_locked,
            lock_try_pin,
            lock_min,
            lock_hour,
            lock_failures,
            lock_shown_once,
            lock_see_again,
            lock_left,
            lock_try,
            lock_wipe_note,
            setting_about,
            about_device,
            about_keys,
            about_firmware,
            about_updater,
            about_none,
            about_open,
            about_open_note,
            about_locked,
            about_locked_note,
            about_partial,
            about_partial_note,
            about_unread,
            about_unread_note,
            key_project,
            key_backup,
            key_development,
            key_owner,
            key_slot,
            aside_service,
            aside_offline,
            reminder_title,
            word_question,
            word_questions,
            inbox,
            source_deleted,
            no_clock,
            menu_questions,
            band_all,
            reminder_hours_before,
            reminder_minutes_before,
            pending_done,
            pending_reopen,
            pending_delete,
            pending_move,
            pending_repeat,
            pending_remind,
            question_fallback,
            day_word_tomorrow,
            day_word_after,
            day_or,
            home_no_card,
            home_no_zone,
            home_plain_card,
            caption_events,
            caption_bat,
            caption_saver,
            unit_percent,
            unit_more,
            standby,
            button_a,
            button_b,
            button_chord,
            word_home,
            menu_title,
            menu_memos,
            menu_tasks,
            menu_calendar,
            menu_projects,
            menu_settings,
            settings_title,
            setting_wifi,
            setting_zone,
            setting_web,
            setting_volume,
            setting_sleep,
            setting_invert,
            setting_refresh,
            setting_hold,
            setting_rail,
            setting_shortcut_a,
            setting_shortcut_b,
            setting_tutorial,
            setting_transcribe,
            setting_sending,
            more_lines,
            setting_api_key,
            setting_organise,
            setting_costs,
            costs_this_month,
            costs_total,
            costs_estimate_in_usd,
            costs_some_estimated,
            setting_reminders,
            setting_battery_saver,
            setting_draw_mode,
            setting_event_len,
            setting_morning,
            setting_reset,
            setting_defaults,
            setting_display,
            setting_buttons,
            setting_advanced,
            setting_reset_settings,
            setting_reset_all,
            setting_reset_password,
            setting_usb_flash,
            setting_usb_drive,
            drive_top,
            drive_free,
            drive_of,
            drive_gb,
            drive_foot,
            drive_encrypted,
            value_on,
            value_off,
            value_hotspot,
            value_joining,
            value_not_set_up,
            value_zone_none,
            value_saved,
            value_auto,
            value_slim,
            value_normal,
            value_fast,
            value_super_fast,
            help_experimental,
            value_seen,
            value_new,
            unit_ms,
            unit_s,
            unit_min,
            unit_h,
            firmware,
            tutorial_title,
            tutorial_note_short,
            tutorial_note_long,
            tutorial_cards,
        } = *self;
        let singles = [
            ("no_card_title", no_card_title, Face::Title),
            ("memos_empty", memos_empty, Face::Title),
            ("length_unknown", length_unknown, Face::Label),
            ("rec_live", rec_live, Face::Label),
            ("dialog_delete", dialog_delete, Face::Label),
            (
                "dialog_delete_question",
                dialog_delete_question,
                Face::Title,
            ),
            ("dialog_also_delete", dialog_also_delete, Face::Title),
            ("dialog_drop_question", dialog_drop_question, Face::Title),
            ("dialog_changed_since", dialog_changed_since[0], Face::Title),
            ("dialog_changed_since", dialog_changed_since[1], Face::Title),
            ("dialog_reset", dialog_reset, Face::Label),
            ("dialog_reset_question", dialog_reset_question, Face::Title),
            ("dialog_reset_goes", dialog_reset_goes, Face::Label),
            (
                "dialog_reset_card_question",
                dialog_reset_card_question,
                Face::Title,
            ),
            (
                "dialog_reset_card_goes",
                dialog_reset_card_goes,
                Face::Label,
            ),
            (
                "dialog_reset_card_stays",
                dialog_reset_card_stays,
                Face::Label,
            ),
            ("dialog_reset_key_goes", dialog_reset_key_goes, Face::Label),
            (
                "dialog_reset_password_question",
                dialog_reset_password_question[0],
                Face::Title,
            ),
            (
                "dialog_reset_password_question",
                dialog_reset_password_question[1],
                Face::Title,
            ),
            (
                "dialog_reset_password_goes",
                dialog_reset_password_goes,
                Face::Label,
            ),
            ("dialog_usb_flash", dialog_usb_flash, Face::Label),
            (
                "dialog_usb_flash_question",
                dialog_usb_flash_question[0],
                Face::Title,
            ),
            (
                "dialog_usb_flash_question",
                dialog_usb_flash_question[1],
                Face::Title,
            ),
            ("dialog_usb_flash_goes", dialog_usb_flash_goes, Face::Label),
            ("dialog_card_encrypt", dialog_card_encrypt, Face::Label),
            (
                "dialog_card_encrypt_question",
                dialog_card_encrypt_question[0],
                Face::Title,
            ),
            (
                "dialog_card_encrypt_question",
                dialog_card_encrypt_question[1],
                Face::Title,
            ),
            ("dialog_card_plain", dialog_card_plain, Face::Label),
            (
                "dialog_card_plain_question",
                dialog_card_plain_question[0],
                Face::Title,
            ),
            (
                "dialog_card_plain_question",
                dialog_card_plain_question[1],
                Face::Title,
            ),
            ("dialog_card_goes", dialog_card_goes, Face::Label),
            ("card_context", card_context, Face::Label),
            ("card_encrypting_top", card_encrypting_top, Face::Label),
            (
                "card_encrypting_title",
                card_encrypting_title[0],
                Face::Title,
            ),
            (
                "card_encrypting_title",
                card_encrypting_title[1],
                Face::Title,
            ),
            ("card_formatting_top", card_formatting_top, Face::Label),
            (
                "card_formatting_title",
                card_formatting_title[0],
                Face::Title,
            ),
            (
                "card_formatting_title",
                card_formatting_title[1],
                Face::Title,
            ),
            ("card_keep_in", card_keep_in, Face::Label),
            ("card_time_encrypt", card_time_encrypt, Face::Label),
            ("card_time_plain", card_time_plain, Face::Label),
            ("card_unreadable_plain", card_unreadable_plain, Face::Label),
            ("card_unreadable_other", card_unreadable_other, Face::Label),
            (
                "card_unreadable_encrypted",
                card_unreadable_encrypted,
                Face::Label,
            ),
            (
                "card_unreadable_unknown",
                card_unreadable_unknown,
                Face::Label,
            ),
            ("card_unreadable_title", card_unreadable_title, Face::Title),
            ("card_choice_encrypt", card_choice_encrypt, Face::Label),
            (
                "card_choice_encrypt_note",
                card_choice_encrypt_note,
                Face::Label,
            ),
            ("card_choice_plain", card_choice_plain, Face::Label),
            (
                "card_choice_plain_note",
                card_choice_plain_note,
                Face::Label,
            ),
            ("card_choice_format", card_choice_format, Face::Label),
            (
                "card_choice_format_note",
                card_choice_format_note,
                Face::Label,
            ),
            ("card_choice_leave", card_choice_leave, Face::Label),
            (
                "card_choice_leave_note",
                card_choice_leave_note,
                Face::Label,
            ),
            ("card_foot_untouched", card_foot_untouched, Face::Label),
            ("card_foot_missing", card_foot_missing, Face::Label),
            ("resetting_title", resetting_title[0], Face::Title),
            ("resetting_title", resetting_title[1], Face::Title),
            ("resetting_body", resetting_body[0], Face::Body),
            ("resetting_body", resetting_body[1], Face::Body),
            ("resetting_erased", resetting_erased, Face::Body),
            ("toast_join_failed", toast_join_failed, Face::Label),
            ("unsupported_title", unsupported_title[0], Face::Title),
            ("unsupported_title", unsupported_title[1], Face::Title),
            ("unsupported_body", unsupported_body[0], Face::Body),
            ("unsupported_body", unsupported_body[1], Face::Body),
            ("usb_flash_title", usb_flash_title, Face::Title),
            ("usb_flash_body", usb_flash_body[0], Face::Body),
            ("usb_flash_body", usb_flash_body[1], Face::Body),
            ("usb_flash_body", usb_flash_body[2], Face::Body),
            ("usb_flash_body", usb_flash_body[3], Face::Body),
            ("usb_flash_body", usb_flash_body[4], Face::Body),
            ("hello_word", hello_word, Face::DisplayXl),
            ("word_start", word_start, Face::Label),
            ("setup_join_caption", setup_join_caption, Face::Label),
            ("setup_page_caption", setup_page_caption, Face::Label),
            ("setup_text_caption", setup_text_caption, Face::Label),
            ("setup_fallback", setup_fallback, Face::Label),
            ("setup_key_ssid", setup_key_ssid, Face::Label),
            ("setup_key_pass", setup_key_pass, Face::Label),
            ("setup_key_addr", setup_key_addr, Face::Label),
            ("ready_caption", ready_caption, Face::Label),
            ("first_run_caption", first_run_caption, Face::Label),
            ("local_suffix", local_suffix, Face::Title),
            ("joining_caption", joining_caption, Face::Label),
            ("joining_any", joining_any, Face::Title),
            ("label_rec", label_rec, Face::Label),
            ("label_stop", label_stop, Face::Label),
            ("label_cancel", label_cancel, Face::Label),
            ("label_open", label_open, Face::Label),
            ("label_ok", label_ok, Face::Label),
            ("label_done", label_done, Face::Label),
            ("label_later", label_later, Face::Label),
            ("label_dismiss", label_dismiss, Face::Label),
            ("label_del", label_del, Face::Label),
            ("label_yes", label_yes, Face::Label),
            ("label_no", label_no, Face::Label),
            ("label_up", label_up, Face::Label),
            ("label_down", label_down, Face::Label),
            ("label_back", label_back, Face::Label),
            ("label_menu", label_menu, Face::Label),
            ("label_memos", label_memos, Face::Label),
            ("label_tasks", label_tasks, Face::Label),
            ("label_cal", label_cal, Face::Label),
            ("label_proj", label_proj, Face::Label),
            ("label_web", label_web, Face::Label),
            ("label_undo", label_undo, Face::Label),
            ("label_drop", label_drop, Face::Label),
            ("label_retry", label_retry, Face::Label),
            ("label_start", label_start, Face::Label),
            ("label_resume", label_resume, Face::Label),
            ("label_check", label_check, Face::Label),
            ("label_format", label_format, Face::Label),
            ("label_plain", label_plain, Face::Label),
            ("label_clr", label_clr, Face::Label),
            ("label_week", label_week, Face::Label),
            ("label_month", label_month, Face::Label),
            ("label_today", label_today, Face::Label),
            ("label_overdue", label_overdue, Face::Label),
            ("label_inbox", label_inbox, Face::Label),
            ("label_all", label_all, Face::Label),
            ("label_day", label_day, Face::Label),
            ("label_text", label_text, Face::Label),
            ("label_gist", label_gist, Face::Label),
            ("label_memo", label_memo, Face::Label),
            ("card_transcript", card_transcript, Face::Label),
            ("card_summary", card_summary, Face::Label),
            ("card_tags", card_tags, Face::Label),
            ("card_people", card_people, Face::Label),
            ("label_set", label_set, Face::Label),
            ("label_play", label_play, Face::Label),
            ("label_pause", label_pause, Face::Label),
            ("section_home", section_home, Face::Label),
            ("section_memos", section_memos, Face::Label),
            ("section_tasks", section_tasks, Face::Label),
            ("section_calendar", section_calendar, Face::Label),
            ("section_projects", section_projects, Face::Label),
            ("todo", todo, Face::Label),
            ("not_yet", not_yet, Face::Label),
            ("to_transcribe", to_transcribe, Face::Label),
            ("due_today", due_today, Face::Label),
            ("caption_open", caption_open, Face::Label),
            ("pill_edits", pill_edits, Face::Label),
            ("word_moved", word_moved, Face::Label),
            ("word_deleted", word_deleted, Face::Label),
            ("word_asked", word_asked, Face::Label),
            ("word_undone", word_undone, Face::Label),
            ("group_overdue", group_overdue, Face::Label),
            ("group_today", group_today, Face::Label),
            ("group_upcoming", group_upcoming, Face::Label),
            ("group_no_date", group_no_date, Face::Label),
            ("group_done", group_done, Face::Label),
            ("tasks_empty", tasks_empty, Face::Title),
            ("calendar_empty", calendar_empty, Face::Title),
            ("questions_empty", questions_empty, Face::Title),
            ("all_day", all_day, Face::Label),
            ("word_due", word_due, Face::Label),
            ("item_memo", item_memo, Face::Label),
            ("item_answer", item_answer, Face::Label),
            ("answer_waiting", answer_waiting, Face::Body),
            ("answer_failed", answer_failed, Face::Body),
            ("answer_set_aside", answer_set_aside, Face::Body),
            ("aside_title", aside_title, Face::Body),
            ("retry_title", retry_title, Face::Body),
            ("aside_timeout", aside_timeout, Face::Body),
            ("aside_lost", aside_lost, Face::Body),
            ("aside_source", aside_source, Face::Body),
            ("aside_unusable", aside_unusable, Face::Body),
            ("aside_incomplete", aside_incomplete, Face::Body),
            ("refuse_size", refuse_size, Face::Body),
            ("refuse_hash", refuse_hash, Face::Body),
            ("refuse_unreadable", refuse_unreadable, Face::Body),
            ("refuse_not_image", refuse_not_image, Face::Body),
            ("refuse_chip", refuse_chip, Face::Body),
            ("refuse_not_ours", refuse_not_ours, Face::Body),
            ("refuse_kind", refuse_kind, Face::Body),
            ("refuse_board", refuse_board, Face::Body),
            ("refuse_data", refuse_data, Face::Body),
            ("refuse_updater", refuse_updater, Face::Body),
            ("refuse_unsigned", refuse_unsigned, Face::Body),
            ("refuse_key", refuse_key, Face::Body),
            ("refuse_signature", refuse_signature, Face::Body),
            ("look_no_answer", look_no_answer, Face::Body),
            ("look_bad_answer", look_bad_answer, Face::Body),
            ("upd_no_card", upd_no_card, Face::Body),
            ("upd_no_room", upd_no_room, Face::Body),
            ("upd_low_battery", upd_low_battery, Face::Body),
            ("upd_recording", upd_recording, Face::Body),
            ("upd_playing", upd_playing, Face::Body),
            ("upd_usb_needed", upd_usb_needed, Face::Body),
            ("upd_unusable", upd_unusable, Face::Body),
            ("upd_paused_recording", upd_paused_recording, Face::Body),
            ("upd_paused_time", upd_paused_time, Face::Body),
            ("upd_paused_owner", upd_paused_owner, Face::Body),
            ("upd_net_refused", upd_net_refused, Face::Body),
            ("upd_net_cut", upd_net_cut, Face::Body),
            ("upd_card_error", upd_card_error, Face::Body),
            ("upd_keep_failed", upd_keep_failed, Face::Body),
            ("upd_handover_failed", upd_handover_failed, Face::Body),
            ("upd_updated_to", upd_updated_to, Face::Title),
            ("upd_to", upd_to, Face::Label),
            ("upd_back_on", upd_back_on, Face::Title),
            ("setting_update", setting_update, Face::Label),
            ("upd_new_version", upd_new_version, Face::Label),
            ("upd_up_to_date", upd_up_to_date, Face::Label),
            ("upd_running", upd_running, Face::Label),
            ("upd_looked", upd_looked, Face::Label),
            ("upd_look_failed", upd_look_failed, Face::Label),
            ("upd_never", upd_never, Face::Label),
            ("upd_next_look", upd_next_look, Face::Label),
            ("upd_with_a_sync", upd_with_a_sync, Face::Label),
            ("upd_takes", upd_takes, Face::Label),
            ("upd_card_file", upd_card_file, Face::Label),
            ("upd_stable", upd_stable, Face::Label),
            ("upd_preview", upd_preview, Face::Label),
            ("upd_mb", upd_mb, Face::Label),
            ("upd_of", upd_of, Face::Label),
            ("upd_on_the_card", upd_on_the_card, Face::Label),
            ("dialog_install", dialog_install, Face::Label),
            (
                "dialog_install_question",
                dialog_install_question,
                Face::Title,
            ),
            ("dialog_install_now", dialog_install_now, Face::Title),
            ("dialog_install_goes", dialog_install_goes, Face::Label),
            ("upd_cant", upd_cant, Face::Label),
            ("upd_or_usb", upd_or_usb, Face::Label),
            ("upd_paused_kind", upd_paused_kind, Face::Label),
            ("upd_part_kept", upd_part_kept, Face::Label),
            ("upd_stopped_kind", upd_stopped_kind, Face::Label),
            ("upd_stays", upd_stays, Face::Label),
            ("upd_notice_kind", upd_notice_kind, Face::Label),
            ("upd_failed_tail", upd_failed_tail, Face::Label),
            ("upd_not_offered", upd_not_offered, Face::Label),
            ("upd_step_download", upd_step_download, Face::Label),
            ("upd_step_check", upd_step_check, Face::Label),
            ("upd_step_keep", upd_step_keep, Face::Label),
            ("upd_step_restart", upd_step_restart, Face::Label),
            ("upd_step_minute", upd_step_minute, Face::Label),
            ("upd_hold_to_record", upd_hold_to_record, Face::Label),
            ("upd_no_buttons", upd_no_buttons, Face::Label),
            ("upd_until_restart", upd_until_restart, Face::Label),
            ("updater_installing", updater_installing, Face::Body),
            ("updater_to", updater_to, Face::Body),
            ("updater_going_back", updater_going_back, Face::Body),
            ("updater_did_not_start", updater_did_not_start, Face::Body),
            ("updater_dont_remove", updater_dont_remove, Face::Body),
            ("updater_the_card", updater_the_card, Face::Body),
            ("updater_restarts", updater_restarts, Face::Body),
            ("updater_insert", updater_insert, Face::Body),
            ("updater_then_a", updater_then_a, Face::Body),
            ("updater_put_file", updater_put_file, Face::Body),
            ("updater_on_the_card", updater_on_the_card, Face::Body),
            ("updater_then_press_a", updater_then_press_a, Face::Body),
            ("updater_file_there", updater_file_there, Face::Body),
            ("updater_name", updater_name, Face::Body),
            ("setting_lock", setting_lock, Face::Label),
            ("lock_form", lock_form, Face::Label),
            ("lock_pattern", lock_pattern, Face::Label),
            ("lock_presses", lock_presses, Face::Label),
            ("lock_titles", lock_titles, Face::Label),
            ("lock_wipe", lock_wipe, Face::Label),
            ("lock_tries", lock_tries, Face::Label),
            ("lock_continue", lock_continue, Face::Label),
            ("lock_turn_off", lock_turn_off, Face::Label),
            ("lock_new_pattern", lock_new_pattern, Face::Label),
            ("lock_pattern_again", lock_pattern_again, Face::Label),
            ("lock_current_pattern", lock_current_pattern, Face::Label),
            ("lock_press", lock_press, Face::Title),
            ("lock_times", lock_times, Face::Title),
            ("lock_buttons", lock_buttons, Face::Label),
            ("lock_clears", lock_clears, Face::Label),
            ("lock_back", lock_back, Face::Label),
            ("lock_for_pin", lock_for_pin, Face::Label),
            ("lock_pin", lock_pin, Face::Label),
            ("lock_new_pin", lock_new_pin, Face::Label),
            ("lock_pin_again", lock_pin_again, Face::Label),
            ("lock_up", lock_up, Face::Label),
            ("lock_down", lock_down, Face::Label),
            ("lock_next", lock_next, Face::Label),
            ("lock_ok", lock_ok, Face::Label),
            ("lock_too_simple", lock_too_simple, Face::Label),
            ("lock_not_same", lock_not_same, Face::Label),
            ("lock_wrong_pattern", lock_wrong_pattern, Face::Label),
            ("lock_wrong_pin", lock_wrong_pin, Face::Label),
            ("lock_unlock", lock_unlock, Face::Label),
            ("lock_locked", lock_locked, Face::Label),
            ("lock_try_pin", lock_try_pin, Face::Label),
            ("lock_min", lock_min, Face::Label),
            ("lock_hour", lock_hour, Face::Label),
            ("lock_failures", lock_failures, Face::Label),
            ("lock_shown_once", lock_shown_once, Face::Label),
            ("lock_see_again", lock_see_again, Face::Label),
            ("lock_left", lock_left, Face::Label),
            ("lock_try", lock_try, Face::Label),
            ("lock_wipe_note", lock_wipe_note[0], Face::Label),
            ("lock_wipe_note", lock_wipe_note[1], Face::Label),
            ("lock_wipe_note", lock_wipe_note[2], Face::Label),
            ("setting_about", setting_about, Face::Label),
            ("about_device", about_device, Face::Label),
            ("about_keys", about_keys, Face::Label),
            ("about_firmware", about_firmware, Face::Label),
            ("about_updater", about_updater, Face::Label),
            ("about_none", about_none, Face::Label),
            ("about_open", about_open, Face::Title),
            ("about_open_note", about_open_note, Face::Body),
            ("about_locked", about_locked, Face::Title),
            ("about_locked_note", about_locked_note, Face::Body),
            ("about_partial", about_partial, Face::Title),
            ("about_partial_note", about_partial_note, Face::Body),
            ("about_unread", about_unread, Face::Title),
            ("about_unread_note", about_unread_note, Face::Body),
            ("key_project", key_project, Face::Label),
            ("key_backup", key_backup, Face::Label),
            ("key_development", key_development, Face::Label),
            ("key_owner", key_owner, Face::Label),
            ("key_slot", key_slot, Face::Label),
            ("aside_service", aside_service, Face::Body),
            ("aside_offline", aside_offline, Face::Body),
            ("reminder_title", reminder_title, Face::Label),
            ("word_question", word_question, Face::Label),
            ("word_questions", word_questions, Face::Label),
            ("inbox", inbox, Face::Row),
            ("source_deleted", source_deleted, Face::Body),
            ("no_clock", no_clock, Face::Label),
            ("menu_questions", menu_questions, Face::Row),
            ("band_all", band_all, Face::Label),
            ("reminder_hours_before", reminder_hours_before, Face::Label),
            (
                "reminder_minutes_before",
                reminder_minutes_before,
                Face::Label,
            ),
            ("pending_done", pending_done, Face::Label),
            ("pending_reopen", pending_reopen, Face::Label),
            ("pending_delete", pending_delete, Face::Label),
            ("pending_move", pending_move, Face::Label),
            ("pending_repeat", pending_repeat, Face::Label),
            ("pending_remind", pending_remind, Face::Label),
            ("question_fallback", question_fallback, Face::Row),
            ("day_word_tomorrow", day_word_tomorrow, Face::Row),
            ("day_word_after", day_word_after, Face::Row),
            ("day_or", day_or, Face::Row),
            ("home_no_card", home_no_card, Face::Label),
            ("home_no_zone", home_no_zone, Face::Label),
            ("home_plain_card", home_plain_card, Face::Label),
            ("caption_events", caption_events, Face::Label),
            ("caption_bat", caption_bat, Face::Label),
            ("caption_saver", caption_saver, Face::Label),
            ("unit_percent", unit_percent, Face::Label),
            ("unit_more", unit_more, Face::Label),
            ("standby", standby, Face::Label),
            ("button_a", button_a, Face::Label),
            ("button_b", button_b, Face::Label),
            ("button_chord", button_chord, Face::Label),
            ("word_home", word_home, Face::Label),
            ("menu_title", menu_title, Face::Label),
            ("menu_memos", menu_memos, Face::Row),
            ("menu_tasks", menu_tasks, Face::Row),
            ("menu_calendar", menu_calendar, Face::Row),
            ("menu_projects", menu_projects, Face::Row),
            ("menu_settings", menu_settings, Face::Row),
            ("settings_title", settings_title, Face::Label),
            ("setting_wifi", setting_wifi, Face::Label),
            ("setting_zone", setting_zone, Face::Label),
            ("setting_web", setting_web, Face::Label),
            ("setting_volume", setting_volume, Face::Label),
            ("setting_sleep", setting_sleep, Face::Label),
            ("setting_invert", setting_invert, Face::Label),
            ("setting_refresh", setting_refresh, Face::Label),
            ("setting_hold", setting_hold, Face::Label),
            ("setting_rail", setting_rail, Face::Label),
            ("setting_shortcut_a", setting_shortcut_a, Face::Label),
            ("setting_shortcut_b", setting_shortcut_b, Face::Label),
            ("setting_tutorial", setting_tutorial, Face::Label),
            ("setting_transcribe", setting_transcribe, Face::Label),
            ("setting_sending", setting_sending, Face::Label),
            ("more_lines", more_lines, Face::Body),
            ("setting_api_key", setting_api_key, Face::Label),
            ("setting_organise", setting_organise, Face::Label),
            ("setting_costs", setting_costs, Face::Label),
            ("costs_this_month", costs_this_month, Face::Label),
            ("costs_total", costs_total, Face::Label),
            ("costs_estimate_in_usd", costs_estimate_in_usd, Face::Label),
            ("costs_some_estimated", costs_some_estimated, Face::Label),
            ("setting_reminders", setting_reminders, Face::Label),
            ("setting_battery_saver", setting_battery_saver, Face::Label),
            ("setting_draw_mode", setting_draw_mode, Face::Label),
            ("setting_event_len", setting_event_len, Face::Label),
            ("setting_morning", setting_morning, Face::Label),
            ("setting_reset", setting_reset, Face::Label),
            ("setting_defaults", setting_defaults, Face::Label),
            ("setting_display", setting_display, Face::Label),
            ("setting_buttons", setting_buttons, Face::Label),
            ("setting_advanced", setting_advanced, Face::Label),
            (
                "setting_reset_settings",
                setting_reset_settings,
                Face::Label,
            ),
            ("setting_reset_all", setting_reset_all, Face::Label),
            (
                "setting_reset_password",
                setting_reset_password,
                Face::Label,
            ),
            ("setting_usb_flash", setting_usb_flash, Face::Label),
            ("setting_usb_drive", setting_usb_drive, Face::Label),
            ("drive_top", drive_top, Face::Label),
            ("drive_free", drive_free, Face::Title),
            ("drive_of", drive_of, Face::Label),
            ("drive_gb", drive_gb, Face::Title),
            ("drive_foot", drive_foot, Face::Label),
            ("drive_encrypted", drive_encrypted, Face::Label),
            ("value_on", value_on, Face::Label),
            ("value_off", value_off, Face::Label),
            ("value_hotspot", value_hotspot, Face::Label),
            ("value_joining", value_joining, Face::Label),
            ("value_not_set_up", value_not_set_up, Face::Label),
            ("value_zone_none", value_zone_none, Face::Label),
            ("value_saved", value_saved, Face::Label),
            ("value_auto", value_auto, Face::Label),
            ("value_slim", value_slim, Face::Label),
            ("value_normal", value_normal, Face::Label),
            ("value_fast", value_fast, Face::Label),
            ("value_super_fast", value_super_fast, Face::Label),
            ("help_experimental", help_experimental, Face::Label),
            ("value_seen", value_seen, Face::Label),
            ("value_new", value_new, Face::Label),
            ("toast_pulled_one", toast_pulled_one, Face::Title),
            ("toast_synced_one", toast_synced_one, Face::Title),
            ("conn_caldav", conn_caldav, Face::Label),
            ("conn_microsoft", conn_microsoft, Face::Label),
            ("conn_google", conn_google, Face::Label),
            ("conn_page", conn_page, Face::Label),
            ("conn_calendar", conn_calendar, Face::Label),
            ("conn_tasks", conn_tasks, Face::Label),
            ("conn_not_connected", conn_not_connected, Face::Body),
            ("conn_not_read", conn_not_read, Face::Body),
            ("conn_read", conn_read, Face::Body),
            ("conn_revoked", conn_revoked, Face::Body),
            ("conn_password", conn_password, Face::Body),
            ("conn_server", conn_server, Face::Body),
            ("conn_certificate", conn_certificate, Face::Body),
            ("conn_calendar_gone", conn_calendar_gone, Face::Body),
            ("conn_list_gone", conn_list_gone, Face::Body),
            ("conn_permission", conn_permission, Face::Body),
            ("conn_connect_on_page", conn_connect_on_page, Face::Label),
            ("conn_fix_on_page", conn_fix_on_page, Face::Label),
            ("conn_waiting", conn_waiting, Face::Label),
            ("conn_not_synced", conn_not_synced, Face::Label),
            ("conn_nothing_waiting", conn_nothing_waiting, Face::Label),
            ("conn_full", conn_full, Face::Label),
            ("conn_left_out", conn_left_out, Face::Label),
            ("unit_ms", unit_ms, Face::Label),
            ("unit_s", unit_s, Face::Label),
            ("unit_min", unit_min, Face::Label),
            ("unit_h", unit_h, Face::Label),
            ("firmware", firmware, Face::Label),
            ("tutorial_title", tutorial_title, Face::Label),
            ("tutorial_note_short", tutorial_note_short, Face::Label),
            ("tutorial_note_long", tutorial_note_long, Face::Label),
        ];
        let toasts = [
            ("toast_setting_clock", toast_setting_clock),
            ("toast_card_full", toast_card_full),
            ("toast_card_full_kept", toast_card_full_kept),
            ("toast_recording_limit", toast_recording_limit),
            ("toast_no_card", toast_no_card),
            ("toast_save_failed", toast_save_failed),
            ("toast_too_short", toast_too_short),
            ("toast_cannot_play", toast_cannot_play),
            ("toast_battery_low", toast_battery_low),
            ("toast_delete_failed", toast_delete_failed),
            ("toast_web_battery_too_low", toast_web_battery_too_low),
            ("toast_web_closed_battery_low", toast_web_closed_battery_low),
            ("toast_not_yet", toast_not_yet),
            ("toast_tx_key_rejected", toast_tx_key_rejected),
            ("toast_tx_no_credit", toast_tx_no_credit),
            ("toast_set_on_the_page", toast_set_on_the_page),
            ("toast_done", toast_done),
            ("toast_reopened", toast_reopened),
            ("toast_undone", toast_undone),
            ("toast_dropped", toast_dropped),
            ("toast_queued", toast_queued),
            ("toast_agenda_full", toast_agenda_full),
            ("toast_pulled", toast_pulled),
            ("toast_synced", toast_synced),
            ("toast_usb_flash_busy", toast_usb_flash_busy),
            ("toast_card_ready_encrypted", toast_card_ready_encrypted),
            ("toast_card_ready_plain", toast_card_ready_plain),
            ("toast_card_adopted", toast_card_adopted),
            ("toast_card_failed", toast_card_failed),
            ("toast_card_gone", toast_card_gone),
            ("toast_card_too_small", toast_card_too_small),
            ("toast_card_too_large", toast_card_too_large),
            ("toast_eject_first", toast_eject_first),
            ("toast_card_repaired", toast_card_repaired),
        ];
        let mut entries: Vec<Entry> = singles
            .into_iter()
            .map(|(name, text, face)| Entry { name, text, face })
            .collect();
        for card in tutorial_cards {
            entries.push(Entry {
                name: "tutorial_cards",
                text: card.heading,
                face: Face::Title,
            });
            entries.extend(card.lines.iter().map(|&text| Entry {
                name: "tutorial_cards",
                text,
                face: Face::Body,
            }));
        }
        for (name, toast) in toasts {
            entries.push(Entry {
                name,
                text: toast.kind,
                face: Face::Label,
            });
            entries.push(Entry {
                name,
                text: toast.message,
                face: Face::Title,
            });
            entries.extend(toast.detail.map(|text| Entry {
                name,
                text,
                face: Face::Label,
            }));
        }
        entries
    }
}

#[cfg(test)]
mod tests {
    use nota_core::params::P_LABEL_MAX;

    use super::*;

    /// Without the feature `fieldlog` no string of the marker exists.
    #[cfg(not(feature = "fieldlog"))]
    #[test]
    fn a_product_build_has_no_marker_string() {
        for (language, table) in TABLES {
            for entry in table.entries() {
                assert!(
                    entry.text != "MARK" && entry.text != "FIELD LOG",
                    "{language}: {}",
                    entry.text
                );
            }
        }
    }

    /// `FIELD` exists in the field-test build only, `FIELD+` with content.
    #[test]
    fn the_build_mark_is_empty_in_a_product_build_and_names_the_content_in_a_field_one() {
        #[cfg(not(feature = "fieldlog"))]
        assert_eq!(build_mark(), "");
        #[cfg(all(feature = "fieldlog", not(feature = "fieldlog-content")))]
        assert_eq!(build_mark(), "FIELD");
        #[cfg(feature = "fieldlog-content")]
        assert_eq!(build_mark(), "FIELD+");
    }

    #[cfg(feature = "fieldlog")]
    #[test]
    fn the_marker_toast_names_its_number_and_fits_its_lines() {
        let kind = ToastKind::Mark(7);
        assert_eq!(EN.toast_message(&kind), "MARK 7");
        assert_eq!(EN.toast(&kind).kind, "FIELD LOG");
        assert_eq!(EN.setting(SettingKey::Mark), "MARK");
        let kind = ToastKind::Mark(99);
        let used = crate::font::measure(crate::font::Face::Title, &EN.toast_message(&kind));
        assert!(used <= crate::screens::toast::LINE_W, "{used}");
    }

    /// The tables under test: every language instance goes here.
    const TABLES: [(&str, Strings); 1] = [("EN", EN)];

    /// Every string fits one line of the panel in its face (the screens' own tests check the
    /// narrower boxes), and none is empty.
    #[test]
    fn every_string_fits_the_panel_in_its_face() {
        let width = crate::shell::content_inner(nota_core::nav::Rail::None).w;
        for (language, table) in TABLES {
            for entry in table.entries() {
                let used = crate::font::measure(entry.face, entry.text);
                assert!(
                    used <= width,
                    "{language}.{}: {:?} needs {used} of {width} px",
                    entry.name,
                    entry.text
                );
                assert!(!entry.text.is_empty(), "{language}.{} is empty", entry.name);
            }
        }
    }

    /// Chrome (the LABEL face) is uppercase.
    #[test]
    fn every_label_face_string_is_uppercase() {
        for entry in EN.entries() {
            if entry.face == Face::Label {
                assert!(
                    !entry.text.chars().any(|c| c.is_ascii_lowercase()),
                    "{}: {:?}",
                    entry.name,
                    entry.text
                );
            }
        }
    }

    /// The status words and the key states are `nota_core::format`'s,
    /// the rest is this table's.
    #[test]
    fn the_transcription_words_are_the_cores_and_the_standby_count_is_capped() {
        use nota_core::transcribe::state::Reason;
        assert_eq!(
            EN.fmt_status_word(StatusWord::Failed(Reason::RejectedAudio)),
            "Failed: Rejected audio"
        );
        assert_eq!(
            EN.fmt_status_word(StatusWord::WaitingForWifi),
            "Waiting for Wi-Fi"
        );
        let states = [
            KeyState::NotSet,
            KeyState::Set,
            KeyState::Rejected,
            KeyState::NoCredit,
        ];
        assert_eq!(
            states.map(|state| EN.fmt_key_state(state)),
            ["NOT SET", "SET", "REJECTED", "NO CREDIT"]
        );
        assert_eq!(EN.fmt_to_transcribe(3), "3 TO TRANSCRIBE");
        assert_eq!(EN.fmt_to_transcribe(100), "99+ TO TRANSCRIBE");
        assert_eq!(EN.setting(SettingKey::Transcribe), "TRANSCRIBE");
        assert_eq!(EN.setting(SettingKey::ApiKey), "API KEY");
    }

    #[test]
    fn the_transcription_toasts_say_what_the_plan_says() {
        assert_eq!(EN.toast(&ToastKind::TxKeyRejected).message, "Key rejected");
        assert_eq!(EN.toast(&ToastKind::TxNoCredit).message, "No credit left");
        assert_eq!(
            EN.toast(&ToastKind::SetOnThePage).message,
            "Set on the page"
        );
    }

    #[test]
    fn every_toast_kind_has_its_text_and_the_failed_join_names_the_network() {
        assert_eq!(EN.toast(&ToastKind::NotYet).message, EN.not_yet);
        assert_eq!(
            EN.toast(&ToastKind::CardFull { kept: true }).detail,
            Some("RECORDING SAVED")
        );
        let ssid = nota_core::settings::Ssid::parse("Home").expect("valid name");
        let kind = ToastKind::SetupJoinFailed(ssid);
        let text = EN.toast(&kind);
        assert_eq!((text.kind, text.message), ("COULD NOT JOIN", "Home"));
        for (name, toast) in EN.toasts() {
            assert!(
                toast
                    .kind
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c == ' '),
                "{name}: the kind line is an uppercase LABEL"
            );
        }
    }

    /// A relative reminder says whole hours as hours and everything else in minutes.
    #[test]
    fn a_relative_reminder_says_hours_when_whole_and_minutes_otherwise() {
        assert_eq!(EN.band_all, "ALL");
        for (minutes, text) in [
            (15, "15 MIN BEFORE"),
            (60, "1 H BEFORE"),
            (90, "90 MIN BEFORE"),
            (120, "2 H BEFORE"),
            (0, "0 MIN BEFORE"),
        ] {
            assert_eq!(EN.fmt_before(minutes), text);
        }
    }

    fn date(day: u8) -> CivilDate {
        CivilDate::new(2026, 10, day).expect("date")
    }

    #[test]
    fn the_span_is_a_time_a_range_an_all_day_or_a_trip_and_an_undated_event_has_none() {
        let cases = [
            (
                EventSpan::Timed {
                    date: date(22),
                    start_min: 15 * 60,
                    end: Some((date(22), 15 * 60 + 30)),
                },
                "THU 22 OCT  15:00-15:30",
            ),
            (
                EventSpan::Timed {
                    date: date(22),
                    start_min: 15 * 60,
                    end: None,
                },
                "THU 22 OCT  15:00",
            ),
            (
                EventSpan::Timed {
                    date: date(22),
                    start_min: 22 * 60 + 30,
                    end: Some((date(23), 6 * 60 + 45)),
                },
                "THU 22 OCT  22:30 - FRI 06:45",
            ),
            (
                EventSpan::AllDay {
                    first: date(22),
                    last: date(22),
                },
                "THU 22 OCT  ALL DAY",
            ),
            (
                EventSpan::AllDay {
                    first: date(22),
                    last: date(25),
                },
                "THU 22 OCT - SUN 25 OCT",
            ),
            (EventSpan::Undated, ""),
        ];
        for (span, text) in cases {
            assert_eq!(EN.fmt_event_span(span), text);
        }
    }

    #[test]
    fn a_reminder_says_the_weekday_and_time_or_how_long_before() {
        let at = ReminderWhen::At {
            date: date(21),
            minute: 18 * 60,
        };
        assert_eq!(EN.fmt_reminder_when(at), "WED 18:00");
        assert_eq!(EN.fmt_reminder_when(ReminderWhen::Before(60)), "1 H BEFORE");
        assert_eq!(
            EN.fmt_reminder_when(ReminderWhen::Before(15)),
            "15 MIN BEFORE"
        );
    }

    #[test]
    fn the_memo_item_names_the_memo_by_its_number() {
        let memo = RecordingId::new(48).expect("id");
        assert_eq!(EN.fmt_memo_item(memo), "MEMO 048");
    }

    #[test]
    fn the_people_are_one_comma_separated_line() {
        let people = ["Ana".to_string(), "Jonas".to_string()];
        assert_eq!(EN.fmt_people(&people), "Ana, Jonas");
        assert_eq!(EN.fmt_people(&[]), "");
    }

    /// The words of the agenda's screens and the four toasts of the user's own
    /// actions.
    #[test]
    fn the_agenda_words_say_what_the_spec_says() {
        assert_eq!(EN.fmt_due(2), "2 DUE");
        assert_eq!(
            [
                EN.group_overdue,
                EN.group_today,
                EN.group_upcoming,
                EN.group_no_date,
                EN.group_done
            ],
            ["OVERDUE", "TODAY", "UPCOMING", "NO DATE", "DONE"]
        );
        assert_eq!(
            [EN.tasks_empty, EN.calendar_empty, EN.questions_empty],
            ["No tasks", "No events", "Nothing to clarify"]
        );
        assert_eq!(
            [EN.answer_waiting, EN.answer_failed],
            ["Answer waiting", "Answer failed"]
        );
        assert_eq!(EN.dialog_drop_question, "Drop this question?");
        assert_eq!(EN.dialog_changed_since, ["Changed since.", "Undo anyway?"]);
        let own = [
            (ToastKind::Done, "Done"),
            (ToastKind::Reopened, "Reopened"),
            (ToastKind::Undone, "Undone"),
            (ToastKind::Dropped, "Dropped"),
        ];
        for (kind, message) in own {
            assert_eq!(EN.toast(&kind).message, message);
            assert!(!kind.timed() || EN.toast(&kind).detail.is_none());
        }
        // The one toast that is not the user's own action.
        assert_eq!(EN.toast(&ToastKind::AgendaFull).message, "Agenda full");
        assert_eq!(
            EN.label(Label::Dismiss),
            "CLOSE",
            "the dismiss label fits P_LABEL_MAX"
        );
    }

    /// `Set aside` and the reason in words on two BODY lines, each
    /// reason on one line; `RETRY` and `Queued` are in the table.
    #[test]
    fn a_memo_set_aside_says_so_and_why_on_two_lines() {
        use nota_core::nav::Rail;
        let width = crate::shell::content_inner(Rail::Expanded).w;
        let tx = |class| StatusWord::SetAside(Reason::Transient(class));
        let cases = [
            (Class::Net(NetKind::Timeout), "No answer in time"),
            (Class::Net(NetKind::Lost), "Connection lost"),
            (Class::Net(NetKind::Source), "Card read failed"),
            (Class::http(200), "Reply unusable"),
            (Class::Incomplete, "Answer too long"),
            (Class::http(503), "Service error 503"),
            (Class::http(429), "Service error 429"),
            (Class::Net(NetKind::Dns), "No connection"),
        ];
        for (class, words) in cases {
            for word in [tx(class), StatusWord::organise(OrgReason::Transient(class))] {
                let lines = EN.status_lines(word, width, 3);
                assert_eq!(lines, ["Set aside", words], "{class}");
                assert!(crate::font::measure(Face::Body, words) <= width, "{words}");
            }
        }
        let other = EN.status_lines(StatusWord::SetAside(Reason::BadAnswer), width, 3);
        assert_eq!(other, ["Set aside", "Bad answer"]);
        let failed = EN.status_lines(StatusWord::Failed(Reason::BadAnswer), width, 3);
        assert_eq!(
            failed,
            ["Failed: Bad answer"],
            "a failure keeps one wrapped string"
        );
        assert_eq!(EN.label(Label::Retry), "RETRY");
        assert_eq!(EN.toast(&ToastKind::Queued).message, "Queued");
        assert_eq!(EN.toast(&ToastKind::Queued).kind, "MEMO");
        assert_eq!(EN.answer_set_aside, "Answer set aside");
    }

    /// A queued memo whose try failed says `Will retry` and the class
    /// words of the set-aside card under it, each line within the card's inner width (measured), and
    /// `Waiting for Wi-Fi` only for the memo that was not tried or that the network failed.
    #[test]
    fn a_queued_memo_says_it_will_retry_and_why_within_the_card() {
        use nota_core::nav::Rail;
        for rail in [Rail::Expanded, Rail::Slim] {
            let width = crate::shell::content_inner(rail).w;
            let cases = [
                (Class::Incomplete, "Answer too long"),
                (Class::http(503), "Service error 503"),
                (Class::http(429), "Service error 429"),
                (Class::http(200), "Reply unusable"),
                (Class::Net(NetKind::Timeout), "No answer in time"),
                (Class::Net(NetKind::Lost), "Connection lost"),
            ];
            for (class, words) in cases {
                let word = StatusWord::queued(Some(class));
                let lines = EN.status_lines(word, width, 3);
                assert_eq!(lines, ["Will retry", words], "{class}");
                for line in &lines {
                    assert!(crate::font::measure(Face::Body, line) <= width, "{line}");
                }
            }
        }
        let width = crate::shell::content_inner(Rail::Expanded).w;
        for why in [None, Some(Class::Net(NetKind::Dns))] {
            let lines = EN.status_lines(StatusWord::queued(why), width, 3);
            assert_eq!(lines, ["Waiting for Wi-Fi"], "{why:?}");
        }
    }

    /// Each refusal of the image check has its own reason, on one body line.
    #[test]
    fn every_image_refusal_has_its_own_reason_on_one_line() {
        use nota_core::nav::Rail;
        let all = [
            Refusal::Size,
            Refusal::Hash,
            Refusal::Unreadable,
            Refusal::NotAnImage,
            Refusal::WrongChip,
            Refusal::NoDescriptor,
            Refusal::WrongKind,
            Refusal::OtherBoard,
            Refusal::OlderData,
            Refusal::UpdaterTooOld,
            Refusal::Unsigned,
            Refusal::UnknownKey,
            Refusal::BadSignature,
        ];
        let width = crate::shell::content_inner(Rail::Expanded).w;
        let mut seen = Vec::new();
        for why in all {
            let words = EN.refusal(why);
            assert!(!seen.contains(&words), "{why:?} shares its words");
            assert!(crate::font::measure(Face::Body, words) <= width, "{words}");
            seen.push(words);
        }
    }

    /// Every missing condition of an update's start has its own plain words on one body line, and the
    /// once-shown notices name both versions.
    #[test]
    fn every_missing_condition_has_its_own_words_on_one_line() {
        use nota_core::nav::Rail;
        use nota_core::update::version::Version;
        let all = [
            Missing::Card,
            Missing::Room,
            Missing::Battery,
            Missing::Recording,
            Missing::Playing,
            Missing::Slot,
            Missing::Fit(Misfit::Inconsistent),
            Missing::Fit(Misfit::Board),
            Missing::Fit(Misfit::Chip),
            Missing::Fit(Misfit::DataGeneration),
        ];
        let width = crate::shell::content_inner(Rail::Expanded).w;
        let mut seen = Vec::new();
        for missing in all {
            let words = EN.cannot_start(missing);
            assert!(!seen.contains(&words), "{missing:?} shares its words");
            assert!(crate::font::measure(Face::Body, words) <= width, "{words}");
            seen.push(words);
        }
        assert_eq!(EN.cannot_start(Missing::Slot), "USB install needed");
        assert_eq!(
            EN.cannot_start(Missing::Fit(Misfit::UpdaterTooOld)),
            EN.cannot_start(Missing::Slot),
            "both say a USB install is needed"
        );
        let x = Version::new(0, 3, 0);
        let y = Version::new(0, 2, 0);
        let updated = Notice::Updated(x.clone());
        assert_eq!(EN.notice_kind(&updated), "UPDATE");
        assert_eq!(EN.notice_message(&updated), "Updated to 0.3.0");
        let failed = Notice::Failed {
            failed: x,
            back_on: y,
        };
        assert_eq!(EN.notice_kind(&failed), "UPDATE TO 0.3.0 FAILED");
        assert_eq!(EN.notice_message(&failed), "Back on 0.2.0");
    }

    #[test]
    fn every_percent_fits_and_reads_back() {
        for percent in 0..=100u8 {
            let text = fmt_percent(percent);
            assert!(text.chars().count() <= 4, "{text}");
            assert_eq!(text.trim_end_matches('%').parse::<u8>().ok(), Some(percent));
        }
        assert_eq!(fmt_percent(60), "60%");
    }

    /// `P_LABEL_MAX`: every label is a short uppercase word without punctuation.
    #[test]
    fn a_counted_plural_loses_its_s_for_one_only() {
        assert_eq!(EN.fmt_plural(0, EN.section_tasks), "0 TASKS");
        assert_eq!(EN.fmt_plural(1, EN.section_tasks), "1 TASK");
        assert_eq!(EN.fmt_plural(2, EN.caption_events), "2 EVENTS");
        assert_eq!(EN.fmt_plural(1, EN.caption_events), "1 EVENT");
        assert_eq!(EN.fmt_plural(1, EN.pill_edits), "1 EDIT");
        assert_eq!(EN.fmt_plural(3, EN.pill_edits), "3 EDITS");
    }

    #[test]
    fn the_connection_lines_count_only_what_is_over_zero() {
        use nota_core::connect::Slot;
        assert_eq!(EN.fmt_conn_counts(0, 0), "NOTHING WAITING");
        assert_eq!(EN.fmt_conn_counts(2, 0), "2 WAITING");
        assert_eq!(EN.fmt_conn_counts(0, 3), "3 NOT SYNCED");
        assert_eq!(EN.fmt_conn_counts(2, 3), "2 WAITING \u{b7} 3 NOT SYNCED");
        assert_eq!(EN.fmt_conn_fix(0), "FIX ON THE PAGE");
        assert_eq!(EN.fmt_conn_fix(5), "5 WAITING \u{b7} FIX ON THE PAGE");
        assert_eq!(EN.fmt_conn_full(Slot::Cal, 40), "FULL: 40 EVENTS LEFT OUT");
        assert_eq!(EN.fmt_conn_full(Slot::Task, 1), "FULL: 1 TASK LEFT OUT");
        assert_eq!(EN.fmt_conn_read(None), "Not read yet");
    }

    #[test]
    fn every_label_is_short_uppercase_and_unpunctuated() {
        for (language, table) in TABLES {
            for (name, text) in table.labels() {
                assert!(
                    text.chars().count() <= P_LABEL_MAX,
                    "{language}.{name}: {text:?} is longer than {P_LABEL_MAX}"
                );
                assert!(!text.is_empty(), "{language}.{name} is empty");
                assert!(
                    text.chars().all(|c| c.is_ascii_uppercase()),
                    "{language}.{name}: {text:?} is not an uppercase word"
                );
            }
            for text in [
                table.todo,
                table.not_yet,
                table.home_no_card,
                table.caption_events,
                table.caption_bat,
                table.caption_saver,
                table.standby,
                table.word_home,
                table.hello_word,
                table.word_start,
            ] {
                assert!(
                    text.chars().all(|c| c.is_ascii_uppercase() || c == ' '),
                    "{language}: {text:?}"
                );
            }
        }
    }

    /// The Settings keys and value words are chrome (LABEL, uppercase); the Menu
    /// entries are content and start with a capital.
    #[test]
    fn settings_words_are_uppercase_and_menu_entries_are_names() {
        use nota_core::view::{MenuEntry::*, SettingKey::*, SettingsLevel};
        let keys = [
            Wifi,
            Zone,
            WebUi,
            Volume,
            Sleep,
            Invert,
            Hold,
            Refresh,
            Rail,
            ShortcutA,
            ShortcutB,
            Tutorial,
            Transcribe,
            ApiKey,
            Organise,
            Reminders,
            BatterySaver,
            Advanced,
            DrawMode,
            EventLen,
            Morning,
            ResetSettings,
            ResetAll,
            ResetPassword,
            UsbFlash,
            Menu(SettingsLevel::Defaults),
            Menu(SettingsLevel::Display),
            Menu(SettingsLevel::Buttons),
            Menu(SettingsLevel::Advanced),
            Menu(SettingsLevel::Reset),
        ];
        let values = [
            EN.value_on,
            EN.value_off,
            EN.value_auto,
            EN.value_slim,
            EN.value_normal,
            EN.value_fast,
            EN.value_super_fast,
            EN.help_experimental,
            EN.value_seen,
            EN.value_new,
            EN.value_hotspot,
            EN.value_joining,
            EN.value_not_set_up,
            EN.value_zone_none,
            EN.value_saved,
            EN.unit_ms,
            EN.unit_s,
            EN.unit_min,
            EN.unit_h,
            EN.firmware,
            EN.menu_title,
            EN.settings_title,
        ];
        for text in keys.map(|k| EN.setting(k)).iter().chain(&values) {
            assert!(
                text.chars().all(|c| c.is_ascii_uppercase() || c == ' '),
                "{text:?}"
            );
        }
        for entry in [Memos, Tasks, Calendar, Projects, Settings] {
            let name = EN.menu_entry(entry);
            assert!(name.starts_with(|c: char| c.is_ascii_uppercase()), "{name}");
        }
        assert_eq!(fmt_with_unit(500, EN.unit_ms), "500 MS");
        assert_eq!(
            EN.fmt_web_on(Ipv4Addr::new(192, 168, 1, 37)),
            "ON 192.168.1.37"
        );
        assert_eq!(EN.fmt_firmware("0.4.1"), "FW 0.4.1");
    }

    #[test]
    fn every_label_has_its_own_word() {
        let mut words: Vec<&str> = EN.labels().into_iter().map(|(_, text)| text).collect();
        words.sort_unstable();
        words.dedup();
        assert_eq!(words.len(), Label::ALL.len());
        assert_eq!(EN.label(Label::Rec), "REC");
        assert_eq!(EN.label(Label::Pause), "PAUSE");
        assert_eq!(EN.todo, "TODO");
        assert_eq!(EN.not_yet, "NOT YET");
    }

    #[test]
    fn the_strings_are_plain_ascii_the_fonts_can_draw() {
        for entry in EN.entries() {
            assert!(
                entry
                    .text
                    .chars()
                    .all(|c| (' '..='~').contains(&c) || c == crate::font::ELLIPSIS),
                "{}: {:?}",
                entry.name,
                entry.text
            );
        }
    }

    /// The small hours' question is a sentence of the tables and two dates.
    #[test]
    fn the_small_hours_question_is_built_from_the_tables_and_the_two_days() {
        let ask = DayAsk {
            word: DayWord::Tomorrow,
            began: CivilDate::new(2026, 11, 4).expect("date"),
            other: CivilDate::new(2026, 11, 5).expect("date"),
        };
        assert_eq!(
            EN.fmt_day_question(&ask),
            "\"Tomorrow\": Wed 4 Nov or Thu 5 Nov?"
        );
        let after = DayAsk {
            word: DayWord::DayAfter,
            ..ask
        };
        assert_eq!(
            EN.fmt_day_question(&after),
            "\"The day after tomorrow\": Wed 4 Nov or Thu 5 Nov?"
        );
        assert_eq!(
            EN.fmt_pending(&PendingView::Day(ask)),
            "WED 04 NOV OR THU 05 NOV"
        );
    }

    /// What a question waits to do, a candidate's day and the
    /// Reminder's lines, in the chrome's capitals.
    #[test]
    fn a_pending_change_a_candidate_and_the_reminders_lines_are_worded() {
        let day = CivilDate::new(2026, 10, 29).expect("date");
        let moved = |new_date, new_minute| PendingView::Change {
            kind: ChangeKind::RescheduleEvent,
            new_date,
            new_minute,
        };
        let cases = [
            (
                PendingView::Change {
                    kind: ChangeKind::Done,
                    new_date: None,
                    new_minute: None,
                },
                "MARK DONE",
            ),
            (
                PendingView::Change {
                    kind: ChangeKind::Reopen,
                    new_date: None,
                    new_minute: None,
                },
                "REOPEN",
            ),
            (
                PendingView::Change {
                    kind: ChangeKind::Delete,
                    new_date: None,
                    new_minute: None,
                },
                "DELETE",
            ),
            (moved(Some(day), Some(15 * 60)), "MOVE TO THU 29 OCT 15:00"),
            (moved(Some(day), None), "MOVE TO THU 29 OCT"),
            (moved(None, Some(9 * 60 + 5)), "MOVE TO 09:05"),
            (
                PendingView::Series {
                    title: "Sprint review".to_string(),
                },
                "REPEAT: SPRINT REVIEW",
            ),
            (
                PendingView::Reminder {
                    title: "Dentist".to_string(),
                },
                "REMIND: DENTIST",
            ),
        ];
        for (pending, text) in cases {
            assert_eq!(EN.fmt_pending(&pending), text);
        }
        let candidate = |day, minute| CandidateLine {
            number: 1,
            title: String::new(),
            is_event: true,
            day,
            minute,
        };
        assert_eq!(
            EN.fmt_candidate_when(&candidate(Some(day), Some(15 * 60))),
            "THU 15:00"
        );
        assert_eq!(
            EN.fmt_candidate_when(&candidate(Some(day), None)),
            "THU 29 OCT"
        );
        assert_eq!(EN.fmt_candidate_when(&candidate(None, Some(60))), "");
        assert_eq!(EN.fmt_reminder_head(Some((day, 14 * 60))), "REMINDER 14:00");
        assert_eq!(EN.fmt_reminder_head(None), "REMINDER");
        assert_eq!(
            EN.fmt_reminder_item_when(false, Some(day), Some(14 * 60))
                .as_deref(),
            Some("DUE THU 14:00")
        );
        assert_eq!(
            EN.fmt_reminder_item_when(true, Some(day), Some(15 * 60))
                .as_deref(),
            Some("THU 15:00")
        );
        assert_eq!(EN.fmt_reminder_item_when(true, None, None), None);
    }
}
