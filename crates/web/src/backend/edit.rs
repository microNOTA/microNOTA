// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The answer to an edit of the agenda:
//! the one outcome every page form of tasks, events, projects and tags ends in.
//!
//! The type is `EditOutcome`.

use nota_core::settings::Invalid;
use nota_core::web::WebReply;

/// What the application made of an edit (`nota_core::agenda::edit::Edit`), as the page words it.
/// The application answers with a [`WebReply`]; [`EditOutcome::of`] is the one mapping. A
/// refusal because the agenda is full is [`EditOutcome::Full`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditOutcome {
    /// On the card; the screens follow within `P_WEB_SYNC`.
    Saved,
    /// The item has another stamp than the form saw: nothing was written, the page shows the
    /// current values.
    ChangedSince,
    /// A field the page shows again with the reason.
    Invalid(Invalid),
    /// The item is not there any more.
    Gone,
    /// The device could not take it: no card, a busy device, a failed write.
    Failed,
    /// The agenda is full for the kind of item the edit adds: nothing was saved.
    Full,
}

impl EditOutcome {
    /// The outcome of the application's reply.
    pub fn of(reply: WebReply) -> EditOutcome {
        match reply {
            WebReply::Saved | WebReply::SavedAs(_) => EditOutcome::Saved,
            WebReply::ChangedSince => EditOutcome::ChangedSince,
            WebReply::Invalid(reason) => EditOutcome::Invalid(reason),
            WebReply::AlreadyGone => EditOutcome::Gone,
            WebReply::Full => EditOutcome::Full,
            WebReply::Deleted | WebReply::InUse | WebReply::Failed | WebReply::HasItems { .. } => {
                EditOutcome::Failed
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reply_has_one_outcome() {
        assert_eq!(EditOutcome::of(WebReply::Saved), EditOutcome::Saved);
        assert_eq!(
            EditOutcome::of(WebReply::ChangedSince),
            EditOutcome::ChangedSince
        );
        assert_eq!(EditOutcome::of(WebReply::AlreadyGone), EditOutcome::Gone);
        assert_eq!(EditOutcome::of(WebReply::Full), EditOutcome::Full);
        assert_eq!(
            EditOutcome::of(WebReply::Invalid(Invalid::TitleEmpty)),
            EditOutcome::Invalid(Invalid::TitleEmpty)
        );
        for reply in [
            WebReply::Failed,
            WebReply::Deleted,
            WebReply::InUse,
            WebReply::HasItems {
                tasks: 1,
                events: 0,
            },
        ] {
            assert_eq!(EditOutcome::of(reply), EditOutcome::Failed, "{reply:?}");
        }
    }
}
