// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Updates section and the install's question: the running A and B, the channel, the last look or its failure, Check now, the
//! release on offer with its date and notes link, the file on the card, the kept previous version, the newest `P_UPD_LIST` releases of
//! the channel with an install link each (a downgrade says so; a failed version is marked "not offered"), and the question before an
//! install: a downgrade's confirmation, or the reason the update cannot start, in plain words. Server-rendered, no script, no new style.
//! Every word is in `strings/update.rs`; a release's asset addresses are never written (only its notes link, and only when it is
//! `https`).

use nota_core::about::AboutFacts;
use nota_core::format::{fmt_date_time, fmt_day};
use nota_core::params::UpdateChannel;
use nota_core::time::UnixSecs;
use nota_core::tz::TzRule;
use nota_core::update::flow::store::LookStatus;
use nota_core::update::manifest::{page_list, Relation};
use nota_core::update::version::Version;

use crate::backend::{UpdateCannot, UpdateStart, UpdateView};
use crate::html::Html;
use crate::pages::{layout, strings, Notice, Readouts, Section};

/// What the section shows around the view.
#[derive(Clone, Copy)]
pub struct Where<'a> {
    pub tz: &'a TzRule,
    /// The device is on the home network (a look and a download need it).
    pub home: bool,
}

pub(super) fn section(
    main: &mut Html,
    update: Option<&UpdateView>,
    about: Option<&AboutFacts>,
    at: Where<'_>,
) {
    update_cards(main, update, at);
    super::keys::card(main, about);
}

fn update_cards(main: &mut Html, update: Option<&UpdateView>, at: Where<'_>) {
    let Some(update) = update else {
        main.raw("<section class=\"card\" id=\"update\"><h2>")
            .text(strings::UPD_TITLE)
            .raw("</h2><p>")
            .text(strings::UPD_UNAVAILABLE)
            .raw("</p></section>");
        return;
    };
    versions(main, update);
    look(main, update, at);
    offer(main, update, at.tz);
    card_file(main, update);
    previous(main, update);
    list(main, update, at.tz);
    channel(main, update);
}

fn when(tz: &TzRule, at: Option<UnixSecs>) -> Option<String> {
    at.and_then(|at| tz.local_from_utc(at))
        .map(|local| fmt_date_time(&local))
}

fn day(tz: &TzRule, at: Option<UnixSecs>) -> Option<String> {
    at.and_then(|at| tz.local_from_utc(at))
        .map(|local| fmt_day(&local))
}

fn heading(main: &mut Html, id: &'static str, title: &str) {
    main.raw("<section class=\"card\" id=\"")
        .raw(id)
        .raw("\"><h2>")
        .text(title)
        .raw("</h2>");
}

fn versions(main: &mut Html, update: &UpdateView) {
    let updater = update
        .updater
        .map_or_else(|| strings::UPD_NO_UPDATER.to_string(), strings::upd_updater);
    main.raw("<dl class=\"card facts\" id=\"update-versions\">");
    for (term, value) in [
        (strings::UPD_APP, update.running.to_string()),
        (strings::UPD_UPDATER, updater),
        (
            strings::UPD_CHANNEL_TITLE,
            strings::upd_channel(update.channel).to_string(),
        ),
    ] {
        main.raw("<dt>")
            .text(term)
            .raw("</dt><dd>")
            .text(&value)
            .raw("</dd>");
    }
    main.raw("</dl>");
}

fn look(main: &mut Html, update: &UpdateView, at: Where<'_>) {
    heading(main, "update-look", strings::UPD_LOOK_TITLE);
    let line = match update.result {
        None => strings::UPD_LOOK_NEVER.to_string(),
        Some(LookStatus::Answered) => {
            strings::upd_look_answered(when(at.tz, update.look).as_deref())
        }
        Some(LookStatus::Failed(failure)) => {
            strings::upd_look_failed(when(at.tz, update.look).as_deref(), failure)
        }
    };
    main.raw("<p>").text(&line).raw("</p>");
    if at.home {
        main.raw("<p class=\"note\">")
            .text(strings::UPD_CHECK_NOTE)
            .raw("</p><form method=\"post\" action=\"/settings/update/check\"><button type=\"submit\">")
            .text(strings::UPD_CHECK_NOW)
            .raw("</button></form>");
    } else {
        main.raw("<p class=\"note\">")
            .text(strings::UPD_HOTSPOT_NOTE)
            .raw("</p>");
    }
    main.raw("</section>");
}

fn notes_link(main: &mut Html, url: Option<&str>) {
    if let Some(url) = url.filter(|url| url.starts_with("https://")) {
        main.raw("<a href=\"")
            .text(url)
            .raw("\" rel=\"noreferrer\">")
            .text(strings::UPD_NOTES)
            .raw("</a>");
    }
}

fn install_link(main: &mut Html, from: &str, version: Option<&Version>) {
    main.raw("<a class=\"button\" href=\"/settings/update/install?")
        .text(strings::F_UPD_FROM)
        .raw("=")
        .text(from);
    if let Some(version) = version {
        main.raw("&amp;")
            .text(strings::F_UPD_VERSION)
            .raw("=")
            .display(version);
    }
    main.raw("\">").text(strings::UPD_INSTALL).raw("</a>");
}

fn offer(main: &mut Html, update: &UpdateView, tz: &TzRule) {
    heading(main, "update-offer", strings::UPD_OFFER_TITLE);
    match &update.offered {
        None => {
            main.raw("<p>")
                .text(strings::UPD_NOTHING_OFFERED)
                .raw("</p>");
        }
        Some(offered) => {
            main.raw("<p>")
                .text(&strings::upd_offered(&offered.version))
                .raw("</p>");
            if let Some(date) = day(tz, offered.published) {
                main.raw("<p class=\"note\">")
                    .text(strings::UPD_PUBLISHED)
                    .raw(" ")
                    .text(&date)
                    .raw("</p>");
            }
            main.raw("<p class=\"actions\">");
            install_link(main, strings::UPD_FROM_RELEASE, Some(&offered.version));
            main.raw(" ");
            notes_link(main, offered.notes_url.as_deref());
            main.raw("</p>");
        }
    }
    main.raw("</section>");
}

fn card_file(main: &mut Html, update: &UpdateView) {
    let Some(card) = &update.card else {
        return;
    };
    heading(main, "update-card", strings::UPD_CARD_TITLE);
    main.raw("<p>")
        .text(&strings::upd_card_line(
            &card.version,
            card.relation,
            card.failed,
        ))
        .raw("</p><p class=\"actions\">");
    install_link(main, strings::UPD_FROM_CARD, None);
    main.raw("</p></section>");
}

fn previous(main: &mut Html, update: &UpdateView) {
    heading(main, "update-previous", strings::UPD_PREVIOUS_TITLE);
    match &update.previous {
        None => {
            main.raw("<p>").text(strings::UPD_PREVIOUS_NONE).raw("</p>");
        }
        Some(version) => {
            main.raw("<p>")
                .text(&strings::upd_previous(version))
                .raw("</p><p class=\"note\">")
                .text(strings::UPD_PREVIOUS_NOTE)
                .raw("</p><p class=\"actions\">");
            install_link(main, strings::UPD_FROM_PREVIOUS, None);
            main.raw("</p>");
        }
    }
    main.raw("</section>");
}

fn list(main: &mut Html, update: &UpdateView, tz: &TzRule) {
    heading(main, "update-list", strings::UPD_LIST_TITLE);
    let entries = page_list(
        &update.releases,
        update.channel,
        &update.running,
        &update.failed,
    );
    if entries.is_empty() {
        main.raw("<p>").text(strings::UPD_LIST_NONE).raw("</p>");
    } else {
        main.raw("<ul>");
        for entry in &entries {
            let release = entry.release;
            main.raw("<li><strong>")
                .text(&strings::upd_release_title(
                    &release.version,
                    release.name.as_deref(),
                ))
                .raw("</strong> · ")
                .text(match entry.relation {
                    Relation::Newer => strings::UPD_REL_NEWER,
                    Relation::Running => strings::UPD_REL_RUNNING,
                    Relation::Older => strings::UPD_REL_OLDER,
                });
            if let Some(date) = day(tz, release.published) {
                main.raw(" · ").text(&date);
            }
            if entry.failed {
                main.raw(" · ").text(strings::UPD_FAILED_MARK);
            }
            main.raw(" ");
            if entry.relation != Relation::Running {
                install_link(main, strings::UPD_FROM_RELEASE, Some(&release.version));
                main.raw(" ");
            }
            notes_link(main, release.notes_url.as_deref());
            main.raw("</li>");
        }
        main.raw("</ul>");
    }
    if !update.failed.is_empty() {
        main.raw("<p class=\"note\">")
            .text(&strings::upd_failed_line(&update.failed))
            .raw("</p>");
    }
    main.raw("</section>");
}

fn channel(main: &mut Html, update: &UpdateView) {
    heading(main, "update-channel", strings::UPD_CHANNEL_TITLE);
    main.raw("<form method=\"post\" action=\"/settings/update/channel\" class=\"fields\">");
    for channel in [UpdateChannel::Stable, UpdateChannel::Preview] {
        main.raw("<label><input type=\"radio\" name=\"")
            .text(strings::F_UPD_CHANNEL)
            .raw("\" value=\"")
            .text(strings::upd_channel_value(channel))
            .raw("\"");
        if channel == update.channel {
            main.raw(" checked");
        }
        main.raw("> ")
            .text(strings::upd_channel(channel))
            .raw("</label> ");
    }
    main.raw("<p class=\"note\">")
        .text(strings::UPD_CHANNEL_NOTE)
        .raw("</p><button type=\"submit\">")
        .text(strings::UPD_SAVE)
        .raw("</button></form></section>");
}

/// What the install's question is about.
pub enum Pick<'a> {
    /// A listed release; its relation to the running version and whether it failed here before.
    Release {
        version: &'a Version,
        relation: Relation,
        failed: bool,
    },
    Previous(Option<&'a Version>),
    Card {
        version: &'a Version,
        relation: Relation,
        failed: bool,
    },
}

impl Pick<'_> {
    /// An older version, and the previous version always, is a downgrade that needs the confirmation.
    pub fn is_downgrade(&self) -> bool {
        match self {
            Pick::Release { relation, .. } | Pick::Card { relation, .. } => {
                *relation == Relation::Older
            }
            Pick::Previous(_) => true,
        }
    }

    fn needs_network(&self) -> bool {
        matches!(self, Pick::Release { .. })
    }
}

/// `GET /settings/update/install`: the question before an install (or why the update cannot start). `cannot` is the device's answer
/// to the pick; with a reason there is no button.
pub fn confirm(
    pick: &Pick<'_>,
    start: &UpdateStart,
    running: &Version,
    cannot: Option<UpdateCannot>,
    notice: Option<Notice>,
    readouts: &Readouts,
) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(if cannot.is_some() {
            strings::UPD_CANNOT_TITLE
        } else {
            strings::UPD_CONFIRM_TITLE
        })
        .raw("</h1><section class=\"card\"><p><strong>")
        .text(&match pick {
            Pick::Release { version, .. } | Pick::Card { version, .. } => {
                strings::upd_confirm_target(version)
            }
            Pick::Previous(version) => strings::upd_confirm_previous(*version),
        })
        .raw("</strong></p>");
    if let Some(cannot) = cannot {
        main.raw("<p class=\"error\">")
            .text(&strings::upd_cannot(cannot))
            .raw("</p><p class=\"note\">")
            .text(strings::UPD_CANNOT_NOTE)
            .raw("</p>");
    } else {
        if pick.is_downgrade() {
            main.raw("<p class=\"error\">")
                .text(&strings::upd_downgrade(running))
                .raw("</p>");
        }
        if matches!(
            pick,
            Pick::Release { failed: true, .. } | Pick::Card { failed: true, .. }
        ) {
            main.raw("<p>").text(strings::UPD_FAILED_BEFORE).raw("</p>");
        }
        main.raw("<p>")
            .text(if pick.needs_network() {
                strings::UPD_CONFIRM_DOWNLOAD
            } else {
                strings::UPD_CONFIRM_LOCAL
            })
            .raw("</p>");
        form(&mut main, pick, start);
    }
    main.raw("<p><a class=\"button\" href=\"/settings/update\">")
        .text(strings::UPD_BACK)
        .raw("</a></p></section>");
    layout(
        Some(Section::Settings),
        strings::UPD_TITLE,
        notice,
        readouts,
        &main,
    )
}

fn form(main: &mut Html, pick: &Pick<'_>, start: &UpdateStart) {
    main.raw("<form method=\"post\" action=\"/settings/update/install\" class=\"fields\">");
    let (from, version) = match start {
        UpdateStart::Release(version) => (strings::UPD_FROM_RELEASE, Some(version)),
        UpdateStart::Previous => (strings::UPD_FROM_PREVIOUS, None),
        UpdateStart::Card => (strings::UPD_FROM_CARD, None),
    };
    hidden(main, strings::F_UPD_FROM, from);
    if let Some(version) = version {
        hidden(main, strings::F_UPD_VERSION, &version.to_string());
    }
    hidden(main, strings::F_UPD_CONFIRM, "1");
    main.raw("<button type=\"submit\"")
        .raw(if pick.is_downgrade() {
            " class=\"danger\">"
        } else {
            ">"
        })
        .text(if pick.is_downgrade() {
            strings::UPD_CONFIRM_DOWNGRADE_YES
        } else {
            strings::UPD_CONFIRM_YES
        })
        .raw("</button> <a class=\"button\" href=\"/settings/update\">")
        .text(strings::CANCEL)
        .raw("</a></form>");
}

fn hidden(main: &mut Html, name: &str, value: &str) {
    main.raw("<input type=\"hidden\" name=\"")
        .text(name)
        .raw("\" value=\"")
        .text(value)
        .raw("\">");
}
