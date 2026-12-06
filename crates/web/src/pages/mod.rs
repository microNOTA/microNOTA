// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The page's HTML: server-rendered, plain links and forms,
//! so every action works without a script. Every text comes from [`strings`]; every value goes
//! through [`Html`], so it is escaped. The shell around every page is [`layout`].

pub mod calendar;
pub mod card;
pub mod conn;
pub mod conn_caldav;
pub mod conn_sign;
pub mod crash;
pub mod data;
pub mod event;
pub mod first_run;
pub mod import;
pub mod layout;
pub mod login;
pub mod memos;
pub mod organise;
pub mod outlet;
pub mod password;
pub mod prices;
pub mod projects;
pub mod questions;
pub mod settings;
pub mod setup;
pub mod stats;
pub mod status;
pub mod strings;
pub mod tags;
pub mod tasks;
pub mod undo;

pub use layout::{
    layout, layout_more, layout_refreshing, layout_refreshing_more, Readouts, Section,
};

use crate::html::Html;

/// A message after a redirect (`?msg=…`), shown once at the top of the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    Deleted,
    Gone,
    InUse,
    Failed,
    NetworkSaved,
    NetworkRemoved,
    /// The last saved network was removed: the device is not set up.
    NetworkRemovedLast,
    ZoneSaved,
    /// The first zone's re-read was undone, or had nothing left to undo.
    ZoneUndone,
    ZoneUndoGone,
    NotSaved,
    ClockSet,
    ClockFailed,
    /// A device setting changed from the page.
    SettingSaved,
    /// The transcription's answers.
    Queued,
    QueuedN,
    NotQueued,
    TranscribeOff,
    NoKey,
    Retrying,
    KeySaved,
    KeyRemoved,
    KeyOk,
    KeyRejected,
    KeyUnreachable,
    KeyCheckOffline,
    KeyInvalid,
    /// The organising's answers.
    OrgQueued,
    OrgQueuedN,
    OrgOff,
    OrgNotQueued,
    AlreadyOrganised,
    Undone,
    UndoGone,
    /// The events' answers.
    EventSaved,
    EventDeleted,
    EventGone,
    /// The moves of the week view.
    EventMoved,
    TaskMoved,
    MoveUndone,
    MoveInvalid,
    MoveChanged,
    MoveFailed,
    /// The tasks page's answers.
    TaskSaved,
    TaskDone,
    TaskReopened,
    TaskDeleted,
    TaskGone,
    /// The questions page's answers.
    QuestionDropped,
    QuestionYes,
    QuestionPicked,
    QuestionGone,
    QuestionNotTaken,
    /// The projects' and tags' answers.
    ProjectCreated,
    ProjectSaved,
    ProjectArchived,
    ProjectRestored,
    ProjectMerged,
    ProjectDeleted,
    ProjectGone,
    /// The aliases of a project.
    AliasAdded,
    AliasRemoved,
    /// A project's parent.
    ParentSaved,
    TagRenamed,
    TagMerged,
    TagDeleted,
    TagGone,
    /// The outlet group's answers.
    OutletSaved,
    OutletTokenSaved,
    OutletTokenRemoved,
    OutletCleared,
    /// The Password and API group's answers.
    PasswordSaved,
    PasswordRemoved,
    TokenRevoked,
    TokenGone,
    /// The Prices group's answers.
    PricesSaved,
    PricesReset,
    OutletExisting,
    OutletUndone,
    OutletUndoGone,
    /// The vocabulary list's answers.
    VocabAdded,
    VocabRemoved,
    /// The Updates section's answers.
    UpdateChecking,
    UpdateStarted,
    UpdateChannel,
    UpdateGone,
    UpdateNotNow,
    /// The Card section's answers.
    CardStarted,
    CardCancelled,
    CardNotNow,
    CardAdopted,
    /// The owner's key was added or removed.
    KeyAdded,
    KeyRemovedOwn,
    /// The Connections group's answers.
    ConnSaved,
    ConnDisconnected,
    ConnSyncing,
    ConnNotNow,
    /// The sign-in's answers.
    ConnNeedsClient,
    ConnClientBad,
    ConnSignBack,
    ConnSignExpired,
    ConnPasteBad,
}

impl Notice {
    const ALL: &'static [Notice] = &[
        Notice::Deleted,
        Notice::Gone,
        Notice::InUse,
        Notice::Failed,
        Notice::NetworkSaved,
        Notice::NetworkRemoved,
        Notice::NetworkRemovedLast,
        Notice::ZoneSaved,
        Notice::ZoneUndone,
        Notice::ZoneUndoGone,
        Notice::NotSaved,
        Notice::ClockSet,
        Notice::ClockFailed,
        Notice::SettingSaved,
        Notice::Queued,
        Notice::QueuedN,
        Notice::NotQueued,
        Notice::TranscribeOff,
        Notice::NoKey,
        Notice::Retrying,
        Notice::KeySaved,
        Notice::KeyRemoved,
        Notice::KeyOk,
        Notice::KeyRejected,
        Notice::KeyUnreachable,
        Notice::KeyCheckOffline,
        Notice::KeyInvalid,
        Notice::OrgQueued,
        Notice::OrgQueuedN,
        Notice::OrgOff,
        Notice::OrgNotQueued,
        Notice::AlreadyOrganised,
        Notice::Undone,
        Notice::UndoGone,
        Notice::EventSaved,
        Notice::EventDeleted,
        Notice::EventGone,
        Notice::EventMoved,
        Notice::TaskMoved,
        Notice::MoveUndone,
        Notice::MoveInvalid,
        Notice::MoveChanged,
        Notice::MoveFailed,
        Notice::TaskSaved,
        Notice::TaskDone,
        Notice::TaskReopened,
        Notice::TaskDeleted,
        Notice::TaskGone,
        Notice::QuestionDropped,
        Notice::QuestionYes,
        Notice::QuestionPicked,
        Notice::QuestionGone,
        Notice::QuestionNotTaken,
        Notice::ProjectCreated,
        Notice::ProjectSaved,
        Notice::ProjectArchived,
        Notice::ProjectRestored,
        Notice::ProjectMerged,
        Notice::ProjectDeleted,
        Notice::ProjectGone,
        Notice::AliasAdded,
        Notice::AliasRemoved,
        Notice::ParentSaved,
        Notice::TagRenamed,
        Notice::TagMerged,
        Notice::TagDeleted,
        Notice::TagGone,
        Notice::OutletSaved,
        Notice::OutletTokenSaved,
        Notice::OutletTokenRemoved,
        Notice::OutletCleared,
        Notice::PasswordSaved,
        Notice::PasswordRemoved,
        Notice::TokenRevoked,
        Notice::TokenGone,
        Notice::PricesSaved,
        Notice::PricesReset,
        Notice::OutletExisting,
        Notice::OutletUndone,
        Notice::OutletUndoGone,
        Notice::VocabAdded,
        Notice::VocabRemoved,
        Notice::UpdateChecking,
        Notice::UpdateStarted,
        Notice::UpdateChannel,
        Notice::UpdateGone,
        Notice::UpdateNotNow,
        Notice::CardStarted,
        Notice::CardCancelled,
        Notice::CardNotNow,
        Notice::CardAdopted,
        Notice::KeyAdded,
        Notice::KeyRemovedOwn,
        Notice::ConnSaved,
        Notice::ConnDisconnected,
        Notice::ConnSyncing,
        Notice::ConnNotNow,
        Notice::ConnNeedsClient,
        Notice::ConnClientBad,
        Notice::ConnSignBack,
        Notice::ConnSignExpired,
        Notice::ConnPasteBad,
    ];

    /// The code in the redirect's query.
    pub fn code(self) -> &'static str {
        match self {
            Notice::Deleted => strings::MSG_DELETED,
            Notice::Gone => strings::MSG_GONE,
            Notice::InUse => strings::MSG_IN_USE,
            Notice::Failed => strings::MSG_FAILED,
            Notice::NetworkSaved => strings::MSG_NETWORK_SAVED,
            Notice::NetworkRemoved => strings::MSG_NETWORK_REMOVED,
            Notice::NetworkRemovedLast => strings::MSG_NETWORK_REMOVED_LAST,
            Notice::ZoneSaved => strings::MSG_ZONE_SAVED,
            Notice::ZoneUndone => strings::MSG_ZONE_UNDONE,
            Notice::ZoneUndoGone => strings::MSG_ZONE_UNDO_GONE,
            Notice::NotSaved => strings::MSG_NOT_SAVED,
            Notice::ClockSet => strings::MSG_CLOCK_SET,
            Notice::ClockFailed => strings::MSG_CLOCK_FAILED,
            Notice::SettingSaved => strings::MSG_SETTING_SAVED,
            Notice::Queued => strings::MSG_QUEUED,
            Notice::QueuedN => strings::MSG_QUEUED_N,
            Notice::NotQueued => strings::MSG_NOT_QUEUED,
            Notice::TranscribeOff => strings::MSG_TRANSCRIBE_OFF,
            Notice::NoKey => strings::MSG_NO_KEY,
            Notice::Retrying => strings::MSG_RETRYING,
            Notice::KeySaved => strings::MSG_KEY_SAVED,
            Notice::KeyRemoved => strings::MSG_KEY_REMOVED,
            Notice::KeyOk => strings::MSG_KEY_OK,
            Notice::KeyRejected => strings::MSG_KEY_REJECTED,
            Notice::KeyUnreachable => strings::MSG_KEY_UNREACHABLE,
            Notice::KeyCheckOffline => strings::MSG_KEY_CHECK_OFFLINE,
            Notice::KeyInvalid => strings::MSG_KEY_INVALID,
            Notice::OrgQueued => strings::MSG_ORG_QUEUED,
            Notice::OrgQueuedN => strings::MSG_ORG_QUEUED_N,
            Notice::OrgOff => strings::MSG_ORG_OFF,
            Notice::OrgNotQueued => strings::MSG_ORG_NOT_QUEUED,
            Notice::AlreadyOrganised => strings::MSG_ALREADY_ORGANISED,
            Notice::Undone => strings::MSG_UNDONE,
            Notice::UndoGone => strings::MSG_UNDO_GONE,
            Notice::EventSaved => strings::MSG_EVENT_SAVED,
            Notice::EventDeleted => strings::MSG_EVENT_DELETED,
            Notice::EventGone => strings::MSG_EVENT_GONE,
            Notice::EventMoved => strings::MSG_EVENT_MOVED,
            Notice::TaskMoved => strings::MSG_TASK_MOVED,
            Notice::MoveUndone => strings::MSG_MOVE_UNDONE,
            Notice::MoveInvalid => strings::MSG_MOVE_INVALID,
            Notice::MoveChanged => strings::MSG_MOVE_CHANGED,
            Notice::MoveFailed => strings::MSG_MOVE_FAILED,
            Notice::TaskSaved => strings::MSG_TASK_SAVED,
            Notice::TaskDone => strings::MSG_TASK_DONE,
            Notice::TaskReopened => strings::MSG_TASK_REOPENED,
            Notice::TaskDeleted => strings::MSG_TASK_DELETED,
            Notice::TaskGone => strings::MSG_TASK_GONE,
            Notice::QuestionDropped => strings::MSG_QST_DROPPED,
            Notice::QuestionYes => strings::MSG_QST_YES,
            Notice::QuestionPicked => strings::MSG_QST_PICKED,
            Notice::QuestionGone => strings::MSG_QST_GONE,
            Notice::QuestionNotTaken => strings::MSG_QST_NOT_TAKEN,
            Notice::ProjectCreated => strings::MSG_PROJECT_CREATED,
            Notice::ProjectSaved => strings::MSG_PROJECT_SAVED,
            Notice::ProjectArchived => strings::MSG_PROJECT_ARCHIVED,
            Notice::ProjectRestored => strings::MSG_PROJECT_RESTORED,
            Notice::ProjectMerged => strings::MSG_PROJECT_MERGED,
            Notice::ProjectDeleted => strings::MSG_PROJECT_DELETED,
            Notice::ProjectGone => strings::MSG_PROJECT_GONE,
            Notice::AliasAdded => strings::MSG_ALIAS_ADDED,
            Notice::AliasRemoved => strings::MSG_ALIAS_REMOVED,
            Notice::ParentSaved => strings::MSG_PARENT_SAVED,
            Notice::TagRenamed => strings::MSG_TAG_RENAMED,
            Notice::TagMerged => strings::MSG_TAG_MERGED,
            Notice::TagDeleted => strings::MSG_TAG_DELETED,
            Notice::TagGone => strings::MSG_TAG_GONE,
            Notice::OutletSaved => strings::MSG_OUTLET_SAVED,
            Notice::OutletTokenSaved => strings::MSG_OUTLET_TOKEN_SAVED,
            Notice::OutletTokenRemoved => strings::MSG_OUTLET_TOKEN_REMOVED,
            Notice::OutletCleared => strings::MSG_OUTLET_CLEARED,
            Notice::PasswordSaved => strings::MSG_PASSWORD_SAVED,
            Notice::PasswordRemoved => strings::MSG_PASSWORD_REMOVED,
            Notice::TokenRevoked => strings::MSG_TOKEN_REVOKED,
            Notice::TokenGone => strings::MSG_TOKEN_GONE,
            Notice::PricesSaved => strings::MSG_PRICES_SAVED,
            Notice::PricesReset => strings::MSG_PRICES_RESET,
            Notice::OutletExisting => strings::MSG_OUTLET_EXISTING,
            Notice::OutletUndone => strings::MSG_OUTLET_UNDONE,
            Notice::OutletUndoGone => strings::MSG_OUTLET_UNDO_GONE,
            Notice::VocabAdded => strings::MSG_VOCAB_ADDED,
            Notice::VocabRemoved => strings::MSG_VOCAB_REMOVED,
            Notice::UpdateChecking => strings::MSG_UPD_CHECKING,
            Notice::UpdateStarted => strings::MSG_UPD_STARTED,
            Notice::UpdateChannel => strings::MSG_UPD_CHANNEL,
            Notice::UpdateGone => strings::MSG_UPD_GONE,
            Notice::UpdateNotNow => strings::MSG_UPD_NOT_NOW,
            Notice::CardStarted => strings::MSG_CARD_STARTED,
            Notice::CardCancelled => strings::MSG_CARD_CANCELLED,
            Notice::CardNotNow => strings::MSG_CARD_NOT_NOW,
            Notice::CardAdopted => strings::MSG_CARD_ADOPTED,
            Notice::KeyAdded => strings::MSG_KEY_ADDED,
            Notice::KeyRemovedOwn => strings::MSG_KEY_REMOVED_OWN,
            Notice::ConnSaved => strings::MSG_CONN_SAVED,
            Notice::ConnDisconnected => strings::MSG_CONN_DISCONNECTED,
            Notice::ConnSyncing => strings::MSG_CONN_SYNCING,
            Notice::ConnNotNow => strings::MSG_CONN_NOT_NOW,
            Notice::ConnNeedsClient => strings::MSG_CONN_NEEDS_CLIENT,
            Notice::ConnClientBad => strings::MSG_CONN_CLIENT_BAD,
            Notice::ConnSignBack => strings::MSG_CONN_SIGN_BACK,
            Notice::ConnSignExpired => strings::MSG_CONN_SIGN_EXPIRED,
            Notice::ConnPasteBad => strings::MSG_CONN_PASTE_BAD,
        }
    }

    /// An unknown code shows nothing.
    pub fn parse(code: &str) -> Option<Notice> {
        Notice::ALL.iter().copied().find(|n| n.code() == code)
    }

    pub fn text(self) -> &'static str {
        match self {
            Notice::Deleted => strings::NOTICE_DELETED,
            Notice::Gone => strings::NOTICE_GONE,
            Notice::InUse => strings::NOTICE_IN_USE,
            Notice::Failed => strings::NOTICE_FAILED,
            Notice::NetworkSaved => strings::NOTICE_NETWORK_SAVED,
            Notice::NetworkRemoved => strings::NOTICE_NETWORK_REMOVED,
            Notice::NetworkRemovedLast => strings::NOTICE_NETWORK_REMOVED_LAST,
            Notice::ZoneSaved => strings::NOTICE_ZONE_SAVED,
            Notice::ZoneUndone => strings::NOTICE_ZONE_UNDONE,
            Notice::ZoneUndoGone => strings::NOTICE_ZONE_UNDO_GONE,
            Notice::NotSaved => strings::NOTICE_NOT_SAVED,
            Notice::ClockSet => strings::NOTICE_CLOCK_SET,
            Notice::ClockFailed => strings::NOTICE_CLOCK_FAILED,
            Notice::SettingSaved => strings::NOTICE_SETTING_SAVED,
            Notice::Queued => strings::NOTICE_QUEUED,
            Notice::QueuedN => strings::NOTICE_QUEUED_N,
            Notice::NotQueued => strings::NOTICE_NOT_QUEUED,
            Notice::TranscribeOff => strings::NOTICE_TRANSCRIBE_OFF,
            Notice::NoKey => strings::NOTICE_NO_KEY,
            Notice::Retrying => strings::NOTICE_RETRYING,
            Notice::KeySaved => strings::NOTICE_KEY_SAVED,
            Notice::KeyRemoved => strings::NOTICE_KEY_REMOVED,
            Notice::KeyOk => strings::NOTICE_KEY_OK,
            Notice::KeyRejected => strings::NOTICE_KEY_REJECTED,
            Notice::KeyUnreachable => strings::NOTICE_KEY_UNREACHABLE,
            Notice::KeyCheckOffline => strings::NOTICE_KEY_CHECK_OFFLINE,
            Notice::KeyInvalid => strings::NOTICE_KEY_INVALID,
            Notice::OrgQueued => strings::NOTICE_ORG_QUEUED,
            Notice::OrgQueuedN => strings::NOTICE_ORG_QUEUED_N,
            Notice::OrgOff => strings::NOTICE_ORG_OFF,
            Notice::OrgNotQueued => strings::NOTICE_ORG_NOT_QUEUED,
            Notice::AlreadyOrganised => strings::NOTICE_ALREADY_ORGANISED,
            Notice::Undone => strings::NOTICE_UNDONE,
            Notice::UndoGone => strings::NOTICE_UNDO_GONE,
            Notice::EventSaved => strings::NOTICE_EVENT_SAVED,
            Notice::EventDeleted => strings::NOTICE_EVENT_DELETED,
            Notice::EventGone => strings::NOTICE_EVENT_GONE,
            Notice::EventMoved => strings::NOTICE_EVENT_MOVED,
            Notice::TaskMoved => strings::NOTICE_TASK_MOVED,
            Notice::MoveUndone => strings::NOTICE_MOVE_UNDONE,
            Notice::MoveInvalid => strings::NOTICE_MOVE_INVALID,
            Notice::MoveChanged => strings::NOTICE_MOVE_CHANGED,
            Notice::MoveFailed => strings::NOTICE_MOVE_FAILED,
            Notice::TaskSaved => strings::NOTICE_TASK_SAVED,
            Notice::TaskDone => strings::NOTICE_TASK_DONE,
            Notice::TaskReopened => strings::NOTICE_TASK_REOPENED,
            Notice::TaskDeleted => strings::NOTICE_TASK_DELETED,
            Notice::TaskGone => strings::NOTICE_TASK_GONE,
            Notice::QuestionDropped => strings::NOTICE_QST_DROPPED,
            Notice::QuestionYes => strings::NOTICE_QST_YES,
            Notice::QuestionPicked => strings::NOTICE_QST_PICKED,
            Notice::QuestionGone => strings::NOTICE_QST_GONE,
            Notice::QuestionNotTaken => strings::NOTICE_QST_NOT_TAKEN,
            Notice::ProjectCreated => strings::NOTICE_PROJECT_CREATED,
            Notice::ProjectSaved => strings::NOTICE_PROJECT_SAVED,
            Notice::ProjectArchived => strings::NOTICE_PROJECT_ARCHIVED,
            Notice::ProjectRestored => strings::NOTICE_PROJECT_RESTORED,
            Notice::ProjectMerged => strings::NOTICE_PROJECT_MERGED,
            Notice::ProjectDeleted => strings::NOTICE_PROJECT_DELETED,
            Notice::ProjectGone => strings::NOTICE_PROJECT_GONE,
            Notice::AliasAdded => strings::NOTICE_ALIAS_ADDED,
            Notice::AliasRemoved => strings::NOTICE_ALIAS_REMOVED,
            Notice::ParentSaved => strings::NOTICE_PARENT_SAVED,
            Notice::TagRenamed => strings::NOTICE_TAG_RENAMED,
            Notice::TagMerged => strings::NOTICE_TAG_MERGED,
            Notice::TagDeleted => strings::NOTICE_TAG_DELETED,
            Notice::TagGone => strings::NOTICE_TAG_GONE,
            Notice::OutletSaved => strings::NOTICE_OUTLET_SAVED,
            Notice::OutletTokenSaved => strings::NOTICE_OUTLET_TOKEN_SAVED,
            Notice::OutletTokenRemoved => strings::NOTICE_OUTLET_TOKEN_REMOVED,
            Notice::OutletCleared => strings::NOTICE_OUTLET_CLEARED,
            Notice::PasswordSaved => strings::NOTICE_PASSWORD_SAVED,
            Notice::PasswordRemoved => strings::NOTICE_PASSWORD_REMOVED,
            Notice::TokenRevoked => strings::NOTICE_TOKEN_REVOKED,
            Notice::TokenGone => strings::NOTICE_TOKEN_GONE,
            Notice::PricesSaved => strings::NOTICE_PRICES_SAVED,
            Notice::PricesReset => strings::NOTICE_PRICES_RESET,
            Notice::OutletExisting => strings::NOTICE_OUTLET_EXISTING,
            Notice::OutletUndone => strings::NOTICE_OUTLET_UNDONE,
            Notice::OutletUndoGone => strings::NOTICE_OUTLET_UNDO_GONE,
            Notice::VocabAdded => strings::NOTICE_VOCAB_ADDED,
            Notice::VocabRemoved => strings::NOTICE_VOCAB_REMOVED,
            Notice::UpdateChecking => strings::NOTICE_UPD_CHECKING,
            Notice::UpdateStarted => strings::NOTICE_UPD_STARTED,
            Notice::UpdateChannel => strings::NOTICE_UPD_CHANNEL,
            Notice::UpdateGone => strings::NOTICE_UPD_GONE,
            Notice::UpdateNotNow => strings::NOTICE_UPD_NOT_NOW,
            Notice::CardStarted => strings::NOTICE_CARD_STARTED,
            Notice::CardCancelled => strings::NOTICE_CARD_CANCELLED,
            Notice::CardNotNow => strings::NOTICE_CARD_NOT_NOW,
            Notice::CardAdopted => strings::NOTICE_CARD_ADOPTED,
            Notice::KeyAdded => strings::NOTICE_KEY_ADDED,
            Notice::KeyRemovedOwn => strings::NOTICE_KEY_REMOVED_OWN,
            Notice::ConnSaved => strings::NOTICE_CONN_SAVED,
            Notice::ConnDisconnected => strings::NOTICE_CONN_DISCONNECTED,
            Notice::ConnSyncing => strings::NOTICE_CONN_SYNCING,
            Notice::ConnNotNow => strings::NOTICE_CONN_NOT_NOW,
            Notice::ConnNeedsClient => strings::NOTICE_CONN_NEEDS_CLIENT,
            Notice::ConnClientBad => strings::NOTICE_CONN_CLIENT_BAD,
            Notice::ConnSignBack => strings::NOTICE_CONN_SIGN_BACK,
            Notice::ConnSignExpired => strings::NOTICE_CONN_SIGN_EXPIRED,
            Notice::ConnPasteBad => strings::NOTICE_CONN_PASTE_BAD,
        }
    }

    /// Whether the notice reports a refusal or a failure.
    pub fn is_problem(self) -> bool {
        matches!(
            self,
            Notice::InUse
                | Notice::Failed
                | Notice::NotSaved
                | Notice::ClockFailed
                | Notice::NotQueued
                | Notice::TranscribeOff
                | Notice::NoKey
                | Notice::KeyRejected
                | Notice::KeyUnreachable
                | Notice::KeyCheckOffline
                | Notice::KeyInvalid
                | Notice::OrgOff
                | Notice::OrgNotQueued
                | Notice::UndoGone
                | Notice::EventGone
                | Notice::MoveInvalid
                | Notice::MoveChanged
                | Notice::MoveFailed
                | Notice::TaskGone
                | Notice::QuestionGone
                | Notice::QuestionNotTaken
                | Notice::ProjectGone
                | Notice::TagGone
                | Notice::TokenGone
                | Notice::ConnNotNow
                | Notice::ConnNeedsClient
                | Notice::ConnClientBad
                | Notice::ConnSignExpired
                | Notice::ConnPasteBad
        )
    }
}

/// Where the answer to the clock form goes back to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Back {
    Memos,
    Status,
}

impl Back {
    /// The form's `from` value.
    pub fn code(self) -> &'static str {
        match self {
            Back::Memos => strings::FROM_MEMOS,
            Back::Status => strings::FROM_STATUS,
        }
    }

    pub fn parse(code: Option<&str>) -> Back {
        if code == Some(Back::Status.code()) {
            Back::Status
        } else {
            Back::Memos
        }
    }
}

/// The offer to set the clock from the browser's time: the script fills `utc` and
/// shows the form; without a script the page says why it cannot.
pub fn clock_offer(main: &mut Html, back: Back) {
    main.raw("<section class=\"card offer\" id=\"clock\"><h2>")
        .text(strings::CLOCK_OFFER_TITLE)
        .raw("</h2><p>")
        .text(strings::CLOCK_OFFER_TEXT)
        .raw("</p><form method=\"post\" action=\"/clock\" data-clock hidden>")
        .raw("<input type=\"hidden\" name=\"utc\" value=\"\">")
        .raw("<input type=\"hidden\" name=\"from\" value=\"")
        .text(back.code())
        .raw("\"><button type=\"submit\">")
        .text(strings::SET_CLOCK)
        .raw("</button></form><noscript><p>")
        .text(strings::CLOCK_NEEDS_SCRIPT)
        .raw("</p></noscript></section>");
}

/// A problem shown next to the form it belongs to.
pub fn form_error(main: &mut Html, text: &str) {
    main.raw("<p class=\"error\" role=\"alert\">")
        .text(text)
        .raw("</p>");
}

/// A page that says what went wrong, with a way back. It is answered before (or instead of)
/// asking the device, so its readouts are empty.
pub fn problem(text: &str) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::ERROR_TITLE)
        .raw("</h1><p>")
        .text(text)
        .raw("</p><p><a href=\"/\">")
        .text(strings::BACK)
        .raw("</a></p>");
    layout(
        None,
        strings::ERROR_TITLE,
        None,
        &Readouts::unknown(),
        &main,
    )
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;
    use std::path::Path;

    use super::*;

    /// The string literals of one line (`\"` kept as `"`); pages use no raw strings and no `'"'`.
    fn literals(line: &str) -> Vec<String> {
        let mut found = Vec::new();
        let mut chars = line.chars();
        while chars.any(|c| c == '"') {
            let mut text = String::new();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => text.extend(chars.next()),
                    '"' => break,
                    c => text.push(c),
                }
            }
            found.push(text);
        }
        found
    }

    /// The literals, in the order of the file, that show text a reader could see: the markup of
    /// a page is split into pieces around values (`<a href="/r/` value `.wav">`), so whether a
    /// piece is inside a tag carries over from the piece before.
    fn showing_text(literals: &[String]) -> Vec<String> {
        let mut in_tag = false;
        let mut found = Vec::new();
        for literal in literals {
            let mut shows = false;
            for c in literal.chars() {
                match (in_tag, c) {
                    (false, '<') => in_tag = true,
                    (true, '>') => in_tag = false,
                    (false, c) if c.is_alphabetic() => shows = true,
                    _ => {}
                }
            }
            if shows {
                found.push(literal.clone());
            }
        }
        found
    }

    fn texts(pieces: &[&str]) -> Vec<String> {
        let pieces: Vec<String> = pieces.iter().map(|p| p.to_string()).collect();
        showing_text(&pieces)
    }

    #[test]
    fn the_literal_rule() {
        let markup = [
            "<p class=\"notice\" role=\"status\">",
            "</p><audio controls src=\"/r/",
            ".wav\" aria-label=\"",
            "\"></audio><a href=\"/r/",
            "/delete?page=",
            "\">",
            "</a> · ",
        ];
        assert!(texts(&markup).is_empty());
        assert_eq!(texts(&["<p>", "Delete", "</p>"]), ["Delete"]);
        assert_eq!(texts(&["<p>Delete</p>"]), ["<p>Delete</p>"]);
        assert_eq!(texts(&["</a>Older"]), ["</a>Older"]);
        assert_eq!(
            texts(&["<a href=\"", "\">", "/delete?page="]),
            ["/delete?page="]
        );
        assert_eq!(
            literals(r#"x.raw("<a href=\"/\">").text(y, "z")"#),
            ["<a href=\"/\">", "z"]
        );
    }

    /// No text outside `strings.rs`. The code of every other file under `pages/`, up
    /// to its test module and without comment and attribute lines (a `#[cfg(feature = "…")]`
    /// names no text), holds only markup and URL pieces.
    #[test]
    fn no_text_outside_the_string_table() -> io::Result<()> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/pages");
        let mut checked = 0;
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
            if path.extension().is_none_or(|e| e != "rs") || name.as_deref() == Some("strings.rs") {
                continue;
            }
            checked += 1;
            let source = fs::read_to_string(&path)?;
            let code = source.split("#[cfg(test)]").next().unwrap_or_default();
            let found: Vec<String> = code
                .lines()
                .map(str::trim_start)
                .filter(|line| !line.starts_with("//") && !line.starts_with("#["))
                .flat_map(literals)
                .collect();
            assert!(!found.is_empty(), "{name:?} has no markup");
            let text = showing_text(&found);
            assert!(
                text.is_empty(),
                "{name:?}: text outside strings.rs: {text:?}"
            );
        }
        assert!(checked >= 2, "checked {checked} files");
        Ok(())
    }

    #[test]
    fn notices_round_trip() {
        for &notice in Notice::ALL {
            assert_eq!(Notice::parse(notice.code()), Some(notice));
        }
        assert_eq!(Notice::parse("<script>"), None);
        assert_eq!(Notice::parse(""), None);
    }

    #[test]
    fn the_problem_page_carries_the_shell_without_readouts() {
        let html = problem("Nope <b>").into_string();
        assert!(html.contains("<header class=\"hdr\">"));
        assert!(html.contains("<aside class=\"rail\">"));
        assert!(html.contains("<p>Nope &lt;b&gt;</p>"));
        assert!(!html.contains("aria-current"));
    }
}
