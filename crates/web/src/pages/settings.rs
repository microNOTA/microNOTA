// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The settings page: one section at a time, each at `/settings/<key>` (`SettingsSection`), with the
//! menu of the sections beside or above it (`menu`). `settings/` holds one function per section; this
//! file holds the page around them, a refused form's reason (it shows the section of the form) and the
//! questions that stand between a click and its effect.

mod access;
mod advanced;
mod card_crypt;
mod connections;
mod costs;
mod device;
mod keys;
mod menu;
mod rows;
mod section;
pub(crate) mod transcription;
mod update;
mod vocab;
mod wifi;

pub use card_crypt::{
    bad_code as card_bad_code, code as card_code, mismatch as card_mismatch,
    refused as card_refused, turn_off as card_turn_off, turn_on as card_turn_on,
    wrong_code as card_wrong_code,
};
pub use keys::{
    add as key_add, confirm as key_confirm, editable as keys_editable, remove as key_remove,
};
pub use section::SettingsSection;
pub use update::{confirm as update_confirm, Pick as UpdatePick};
pub(crate) use wifi::zone_select;

use nota_core::about::AboutFacts;
use nota_core::settings::{Invalid, Ssid};
use nota_core::usage::Prices;
use nota_core::vocab::Vocabulary;

use super::setup::REFRESH_SECS;
use super::{
    layout, layout_more, layout_refreshing, layout_refreshing_more, outlet, password, prices,
    strings, Notice, Readouts, Section,
};
use crate::backend::{
    CardView, ConnRow, OrgStatus, OutletView, SettingsSummary, SettingsView, SignPanel, TxStatus,
    UpdateView,
};
use crate::html::Html;

/// A form the device refused, shown again with its reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused<'a> {
    /// The network form, with the name as typed (never the password).
    Network {
        ssid: &'a str,
        reason: Invalid,
    },
    Zone {
        reason: Invalid,
    },
    /// The key form; what was typed is never shown again.
    Key {
        reason: Invalid,
    },
    /// The Outlet group: the form as typed, or the token's reason.
    Outlet(outlet::Refusal<'a>),
    /// The Password and API group: the reason, and the token's name as typed.
    Password(password::Refusal<'a>),
    /// The Prices group: the form as typed and the price that failed.
    Prices(prices::Refusal<'a>),
    /// The vocabulary card: the word as typed and why it was refused.
    Vocab {
        typed: &'a str,
        reason: nota_core::vocab::VocabRefused,
    },
}

impl Refused<'_> {
    /// The section whose form was refused: the page shows it again there.
    pub fn section(&self) -> SettingsSection {
        match self {
            Refused::Network { .. } | Refused::Zone { .. } => SettingsSection::Wifi,
            Refused::Key { .. } | Refused::Vocab { .. } => SettingsSection::Transcription,
            Refused::Outlet(_) => SettingsSection::Connections,
            Refused::Password(_) => SettingsSection::Access,
            Refused::Prices(_) => SettingsSection::Data,
        }
    }
}

/// What the page shows beside the device settings: the groups that ask the application.
#[derive(Clone, Copy)]
pub struct Groups<'a> {
    pub tx: &'a TxStatus,
    pub org: &'a OrgStatus,
    pub out: &'a OutletView,
    /// The two connections, read only for the Connections section.
    pub conns: &'a [ConnRow; 2],
    /// The sign-in's client ids and the Connect under way, read only for the Connections section.
    pub sign: &'a SignPanel,
    pub auth: &'a password::View,
    pub prices: &'a Prices,
    pub vocab: &'a Vocabulary,
    /// The menu's status lines.
    pub summary: &'a SettingsSummary,
    /// The Card section's state, read only when that section is shown.
    pub card: Option<CardView>,
    /// The Updates section's state, read only when that section is shown.
    pub update: Option<&'a UpdateView>,
    /// The signing keys card's facts, read only for that section.
    pub about: Option<&'a AboutFacts>,
}

/// One section of the settings page (the table of the groups).
pub fn page(
    section: SettingsSection,
    view: &SettingsView,
    groups: Groups<'_>,
    notice: Option<Notice>,
    refused: Option<Refused<'_>>,
    readouts: &Readouts,
) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::SETTINGS)
        .raw("</h1><p class=\"lede\">")
        .text(if groups.auth.password_set {
            strings::LOGIN_SET
        } else {
            strings::NO_LOGIN
        })
        .raw("</p>");
    menu::open(&mut main, section, groups.summary);
    match section {
        SettingsSection::Device => device::section(&mut main, view),
        SettingsSection::Wifi => wifi::section(&mut main, view, refused),
        SettingsSection::Transcription => {
            transcription::section(&mut main, groups.tx, groups.org, groups.vocab, refused);
        }
        SettingsSection::Connections => {
            connections::section(
                &mut main,
                groups.conns,
                groups.sign,
                groups.out,
                view,
                refused,
            );
        }
        SettingsSection::Access => access::section(&mut main, groups.auth, view, refused),
        SettingsSection::Data => costs::section(&mut main, groups.prices, refused),
        SettingsSection::Card => card_crypt::section(&mut main, groups.card),
        SettingsSection::Update => update::section(
            &mut main,
            groups.update,
            groups.about,
            update::Where {
                tz: &view.tz(),
                home: view.joined.is_some(),
            },
        ),
        SettingsSection::Advanced => advanced::section(&mut main, view.ui.draw),
    }
    menu::close(&mut main);
    if section == SettingsSection::Card && groups.card.is_some_and(|card| card.working.is_some()) {
        return layout_refreshing_more(
            Some(Section::Settings),
            strings::SETTINGS,
            REFRESH_SECS,
            readouts,
            &main,
        );
    }
    layout_more(
        Some(Section::Settings),
        strings::SETTINGS,
        notice,
        readouts,
        &main,
    )
}

/// The first question of the reset: its yes is a post that carries
/// `step=1`, which leads to the second question.
pub fn confirm_reset(readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::RESET_QUESTION)
        .raw("</h1><section class=\"card\"><p>")
        .text(strings::RESET_EFFECT)
        .raw("</p><form method=\"post\" action=\"/settings/reset\"><input type=\"hidden\" name=\"")
        .text(strings::FIELD_RESET_STEP)
        .raw("\" value=\"1\"><button type=\"submit\" class=\"danger\">")
        .text(strings::RESET_YES)
        .raw("</button> <a class=\"button\" href=\"/settings/advanced#reset\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Settings),
        strings::RESET_QUESTION,
        None,
        readouts,
        &main,
    )
}

/// The second question: one post per answer, each carrying `reset=1` (the first answer) and
/// its `scope`; a third link leaves without resetting.
pub fn confirm_reset_card(readouts: &Readouts) -> Html {
    let answer = |main: &mut Html, scope: &str, word: &str, danger: bool| {
        main.raw("<form method=\"post\" action=\"/settings/reset\"><input type=\"hidden\" name=\"")
            .text(strings::FIELD_RESET)
            .raw("\" value=\"1\"><input type=\"hidden\" name=\"")
            .text(strings::FIELD_SCOPE)
            .raw("\" value=\"")
            .text(scope)
            .raw(if danger {
                "\"><button type=\"submit\" class=\"danger\">"
            } else {
                "\"><button type=\"submit\">"
            })
            .text(word)
            .raw("</button></form> ");
    };
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::RESET_CARD_QUESTION)
        .raw("</h1><section class=\"card\"><p>")
        .text(strings::RESET_CARD_EFFECT)
        .raw("</p><div class=\"actions\">");
    answer(
        &mut main,
        strings::SCOPE_CARD,
        strings::RESET_CARD_YES,
        true,
    );
    answer(
        &mut main,
        strings::SCOPE_DEVICE,
        strings::RESET_CARD_NO,
        false,
    );
    main.raw("<a class=\"button\" href=\"/settings/advanced#reset\">")
        .text(strings::CANCEL)
        .raw("</a></div></section>");
    layout(
        Some(Section::Settings),
        strings::RESET_CARD_QUESTION,
        None,
        readouts,
        &main,
    )
}

/// The answer to a reset that was accepted: the device restarts after sending it.
pub fn resetting(readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::RESETTING_TITLE)
        .raw("</h1><p class=\"card progress\" role=\"status\">")
        .text(strings::RESETTING_NOTE)
        .raw("</p>");
    layout(
        Some(Section::Settings),
        strings::RESETTING_TITLE,
        None,
        readouts,
        &main,
    )
}

/// The confirmation before a saved network is removed; `last` = it is the only one,
/// so the device would not be set up any more.
pub fn confirm_remove(ssid: &Ssid, last: bool, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::REMOVE_NETWORK)
        .raw("</h1><section class=\"card\"><p>")
        .text(&strings::remove_question(ssid))
        .raw("</p><p>")
        .text(if last {
            strings::REMOVE_EFFECT_LAST
        } else {
            strings::REMOVE_EFFECT_OTHERS
        })
        .raw("</p><form method=\"post\" action=\"/settings/network/remove\">")
        .raw("<input type=\"hidden\" name=\"ssid\" value=\"")
        .text(ssid.as_str())
        .raw("\"><button type=\"submit\" class=\"danger\">")
        .text(strings::REMOVE)
        .raw("</button> <a class=\"button\" href=\"/settings/wifi\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Settings),
        strings::REMOVE_NETWORK,
        None,
        readouts,
        &main,
    )
}

/// The confirmation before the saved key is removed; the link that leads here asks
/// in the page with a script and posts `confirm=1` itself.
pub fn confirm_remove_key(readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::REMOVE_KEY)
        .raw("</h1><section class=\"card\"><p>")
        .text(strings::KEY_REMOVE_QUESTION)
        .raw("</p><p>")
        .text(strings::KEY_REMOVE_EFFECT)
        .raw("</p><form method=\"post\" action=\"/settings/key/remove\">")
        .raw("<input type=\"hidden\" name=\"confirm\" value=\"1\">")
        .raw("<button type=\"submit\" class=\"danger\">")
        .text(strings::REMOVE_KEY)
        .raw("</button> <a class=\"button\" href=\"/settings/transcription#transcription\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Settings),
        strings::REMOVE_KEY,
        None,
        readouts,
        &main,
    )
}

/// The key check while it runs: the page reloads itself like the setup join's.
pub fn key_check(readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::KEY_CHECK_TITLE)
        .raw("</h1><p class=\"card progress\" role=\"status\">")
        .text(&strings::key_checking())
        .raw("</p>");
    layout_refreshing(
        Some(Section::Settings),
        strings::KEY_CHECK_TITLE,
        REFRESH_SECS,
        readouts,
        &main,
    )
}
