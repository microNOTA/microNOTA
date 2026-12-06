// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tags pages: the chips
//! with their counts, the detail of one tag with its tasks and the memos that carry it, the form
//! that renames it, the picker of a merge and the confirmation before a delete. A tag is found by
//! the match key of its name (`/tag/{key}`); every word of one is the user's or the model's and
//! goes through [`Html::text`] and nowhere else.

use super::projects::{banner, memo_rows, task_rows, Banner, MemoRow};
use super::{layout, strings, Notice, Readouts, Section};
use crate::backend::{TagChip, TaskLine};
use crate::html::Html;

/// The list page: the chips.
#[derive(Debug, Clone, Copy)]
pub struct ListView<'a> {
    pub tags: &'a [TagChip],
    pub notice: Option<Notice>,
}

/// The detail page: the tag, its first tasks and memos, and the name as it is typed.
#[derive(Debug, Clone, Copy)]
pub struct DetailView<'a> {
    pub tag: &'a TagChip,
    pub tasks: &'a [TaskLine],
    pub memos: &'a [MemoRow],
    pub title: &'a str,
    pub banner: Banner<'a>,
    pub notice: Option<Notice>,
}

/// The list page (`/tags`): a chip is a link to the tag, with its count.
pub fn list(view: &ListView<'_>, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<div class=\"ttl\"><h1>")
        .text(strings::NAV_TAGS)
        .raw("<small>")
        .display(view.tags.len())
        .raw("</small></h1></div>");
    if view.tags.is_empty() {
        main.raw("<p class=\"empty\">")
            .text(strings::NO_TAGS)
            .raw("</p>");
    } else {
        main.raw("<div class=\"chips\">");
        for tag in view.tags {
            main.raw("<a class=\"row chip\" href=\"")
                .text(&strings::tag_card_link(tag.id))
                .raw("\" aria-label=\"")
                .text(&strings::tag_chip_label(&tag.title, tag.memos, tag.tasks))
                .raw("\">")
                .text(&tag.title)
                .raw("<span class=\"c\">")
                .display(tag.uses())
                .raw("</span></a>");
        }
        main.raw("</div>");
    }
    layout(
        Some(Section::Tags),
        strings::NAV_TAGS,
        view.notice,
        readouts,
        &main,
    )
}

/// The detail page (`/tag/{key}`).
pub fn detail(view: &DetailView<'_>, readouts: &Readouts) -> Html {
    layout(
        Some(Section::Tags),
        &view.tag.title,
        view.notice,
        readouts,
        &detail_body(view),
    )
}

/// What the detail page shows inside the shell, and what the edit card holds.
pub fn detail_body(view: &DetailView<'_>) -> Html {
    let tag = view.tag;
    let mut main = Html::new();
    main.raw("<div class=\"eyebrow lbl\"><span>")
        .text(strings::EYEBROW_TAG)
        .raw("</span><span>")
        .text(&strings::tag_counts(tag.memos, tag.tasks))
        .raw("</span></div><h2 class=\"big\">")
        .text(&tag.title)
        .raw("</h2>");
    banner(&mut main, view.banner);
    main.raw("<section class=\"sec\"><div class=\"lbl\"><span>")
        .text(strings::BLOCK_TAG_TASKS)
        .raw("</span><a href=\"")
        .text(&strings::tasks_of_tag(&tag.title))
        .raw("\">")
        .text(strings::ALL_TASKS_OF_TAG)
        .raw("</a></div>");
    task_rows(&mut main, view.tasks, strings::NO_TAG_TASKS);
    main.raw("</section><section class=\"sec\"><div class=\"lbl\"><span>")
        .text(strings::BLOCK_TAG_MEMOS)
        .raw("</span><a href=\"")
        .text(&strings::memos_of_tag(&tag.title))
        .raw("\">")
        .text(strings::ALL_MEMOS_OF_TAG)
        .raw("</a></div>");
    memo_rows(&mut main, view.memos, strings::NO_TAG_MEMOS);
    main.raw("</section>");
    forms(&mut main, view);
    main
}

const TEXT: &str = "<input type=\"text\" name=\"";
/// What follows an input's name (the constants follow the heads: the literal test reads them in
/// order and needs the tag still open).
const VALUE: &str = "\" value=\"";
const CLOSE: &str = "\"></label>";

/// The hidden field that carries the stamp the page showed.
fn stamp(main: &mut Html, tag: &TagChip) {
    main.raw("<input type=\"hidden\" name=\"")
        .text(strings::F_CHANGED)
        .raw("\" value=\"")
        .display(tag.changed.get())
        .raw("\">");
}

fn forms(main: &mut Html, view: &DetailView<'_>) {
    let tag = view.tag;
    let link = strings::tag_link(&tag.key());
    main.raw("<section class=\"card\"><form method=\"post\" action=\"")
        .text(&link)
        .raw("/rename\">");
    stamp(main, tag);
    main.raw("<div class=\"fields\"><label>")
        .text(strings::FIELD_TITLE)
        .raw(TEXT)
        .text(strings::F_TITLE)
        .raw(VALUE)
        .text(view.title)
        .raw(CLOSE);
    main.raw("<button type=\"submit\">")
        .text(strings::SAVE_TAG)
        .raw("</button></div></form></section><div class=\"actions\"><a class=\"button\" href=\"")
        .text(&link)
        .raw("/merge\">")
        .text(strings::MERGE_INTO_OTHER_TAG)
        .raw("</a><a class=\"button danger\" href=\"")
        .text(&link)
        .raw("/delete\">")
        .text(strings::DELETE)
        .raw("</a></div>");
}

/// The picker of a merge (`GET /tag/{key}/merge`): the tags the others can be given.
pub fn merge(
    tag: &TagChip,
    targets: &[&TagChip],
    banner_now: Banner<'_>,
    readouts: &Readouts,
) -> Html {
    let link = strings::tag_link(&tag.key());
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::TAG_MERGE_TITLE)
        .raw("</h1><section class=\"card\"><p class=\"when\">")
        .text(&tag.title)
        .raw("</p><p>")
        .text(&strings::tag_merge_question(
            &tag.title, tag.memos, tag.tasks,
        ))
        .raw("</p>");
    banner(&mut main, banner_now);
    if targets.is_empty() {
        main.raw("<p class=\"empty\">")
            .text(strings::NO_MERGE_TAG)
            .raw("</p>");
    } else {
        main.raw("<form method=\"post\" action=\"")
            .text(&link)
            .raw("/merge\">");
        stamp(&mut main, tag);
        main.raw("<div class=\"fields\"><label>")
            .text(strings::MERGE_INTO)
            .raw("<select name=\"")
            .text(strings::F_INTO)
            .raw("\">");
        for target in targets {
            main.raw("<option value=\"")
                .display(target.id.get())
                .raw("\">")
                .text(&target.title)
                .raw("</option>");
        }
        main.raw("</select></label><button type=\"submit\" class=\"danger\">")
            .text(strings::MERGE)
            .raw("</button></div></form>");
    }
    main.raw("<div class=\"actions\"><a class=\"button\" href=\"")
        .text(&link)
        .raw("\">")
        .text(strings::CANCEL)
        .raw("</a></div></section>");
    layout(
        Some(Section::Tags),
        strings::TAG_MERGE_TITLE,
        None,
        readouts,
        &main,
    )
}

/// The confirmation before a delete: it says what the tag is removed from.
pub fn confirm_delete(tag: &TagChip, readouts: &Readouts) -> Html {
    let link = strings::tag_link(&tag.key());
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::TAG_DELETE_TITLE)
        .raw("</h1><section class=\"card\"><p class=\"when\">")
        .text(&tag.title)
        .raw("</p><p>")
        .text(&strings::tag_delete_question(
            &tag.title, tag.memos, tag.tasks,
        ))
        .raw("</p><form method=\"post\" action=\"")
        .text(&link)
        .raw("/delete\">");
    stamp(&mut main, tag);
    main.raw("<button type=\"submit\" class=\"danger\">")
        .text(strings::DELETE)
        .raw("</button> <a class=\"button\" href=\"")
        .text(&link)
        .raw("\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Tags),
        strings::TAG_DELETE_TITLE,
        None,
        readouts,
        &main,
    )
}
