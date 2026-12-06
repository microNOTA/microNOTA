// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The projects pages: the
//! cards with the 10-segment progress and the counts, the form of a new project, the detail with
//! its tasks and the memos that name it, the forms that rename, archive, merge and delete, the
//! "Other names" card, the "Sub-project of" card and the sub-projects' block
//! and the picker of a merge with its offer to keep the name. The list is
//! the device's tree: a parent's tile counts its sub-projects' tasks too, which stand below it. Every word of a project is the user's or the model's: it goes through
//! [`Html::text`] and nowhere else. `Inbox` shows no form that cannot work.

use nota_core::format::fmt_memo_title;
use nota_core::recording::RecordingId;

use super::{layout, layout_more, strings, Notice, Readouts, Section};
use crate::backend::{children_of, tree, ProjectCard, Row, TaskLine};
use crate::html::Html;

/// What stands above a form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Banner<'a> {
    None,
    /// The item changed after the form was opened: nothing was saved; the text names
    /// what it was.
    ChangedSince(&'a str),
    /// The form was refused or not taken, with the reason.
    Error(&'a str),
}

/// The name and description of the project form as typed (a refused form shows exactly this
/// again).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Values {
    pub title: String,
    pub description: String,
    /// The alias field of the edit card as typed.
    pub alias: String,
}

impl Values {
    pub fn of(card: &ProjectCard) -> Values {
        Values {
            title: card.title.clone(),
            description: card.description.clone(),
            alias: String::new(),
        }
    }
}

/// The list page: the cards, and the form of a new project.
#[derive(Debug, Clone, Copy)]
pub struct ListView<'a> {
    pub cards: &'a [ProjectCard],
    pub values: &'a Values,
    pub banner: Banner<'a>,
    pub notice: Option<Notice>,
}

/// A memo of the detail: its number and the generated title when it has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoRow {
    pub id: RecordingId,
    pub title: Option<String>,
}

/// What the detail shows besides the card: the first rows of its tasks and memos.
#[derive(Debug, Clone, Copy)]
pub struct DetailView<'a> {
    pub card: &'a ProjectCard,
    /// Every project: where the parent, the sub-projects and the parents on offer come from.
    pub cards: &'a [ProjectCard],
    pub tasks: &'a [TaskLine],
    pub memos: &'a [MemoRow],
    pub values: &'a Values,
    pub banner: Banner<'a>,
    pub notice: Option<Notice>,
}

/// The 10-segment progress bar (the same drawing as the device's).
pub fn segments(main: &mut Html, on: u8) {
    main.raw("<span class=\"segs\" aria-hidden=\"true\">");
    for cell in 0..10 {
        main.raw(if cell < on {
            "<i class=\"on\"></i>"
        } else {
            "<i></i>"
        });
    }
    main.raw("</span>");
}

pub fn banner(main: &mut Html, banner: Banner<'_>) {
    match banner {
        Banner::None => {}
        Banner::ChangedSince(text) => {
            main.raw("<section class=\"card\"><h2>")
                .text(strings::CHANGED_SINCE_TITLE)
                .raw("</h2><p class=\"error\" role=\"alert\">")
                .text(text)
                .raw("</p></section>");
        }
        Banner::Error(text) => super::form_error(main, text),
    }
}

// --- the list ---------------------------------------------------------------------------------

/// The list page (`/projects`).
pub fn list(view: &ListView<'_>, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<div class=\"ttl\"><h1>")
        .text(strings::NAV_PROJECTS)
        .raw("<small>")
        .display(view.cards.len())
        .raw("</small></h1></div>");
    grid(&mut main, &tree(view.cards));
    if view.cards.iter().any(|card| card.archived) {
        let archived: Vec<Row<'_>> = view
            .cards
            .iter()
            .filter(|card| card.archived)
            .map(|card| Row {
                card,
                child: false,
                open: card.open,
                done: card.done,
            })
            .collect();
        main.raw("<p class=\"lbl\">")
            .text(strings::GROUP_ARCHIVED)
            .raw("</p>");
        grid(&mut main, &archived);
    }
    new_form(&mut main, view);
    layout_more(
        Some(Section::Projects),
        strings::NAV_PROJECTS,
        view.notice,
        readouts,
        &main,
    )
}

/// The tiles; a parent with sub-projects is a family: its tile and theirs below it (`.fam`, `.sub`).
fn grid(main: &mut Html, rows: &[Row<'_>]) {
    main.raw("<div class=\"grid\">");
    let mut at = 0;
    while at < rows.len() {
        let end = rows[at + 1..]
            .iter()
            .position(|row| !row.child)
            .map_or(rows.len(), |n| at + 1 + n);
        let family = end > at + 1;
        if family {
            main.raw("<div class=\"fam\">");
        }
        for row in &rows[at..end] {
            tile(main, row);
        }
        if family {
            main.raw("</div>");
        }
        at = end;
    }
    main.raw("</div>");
}

fn tile(main: &mut Html, row: &Row<'_>) {
    let card = row.card;
    main.raw(match (card.archived, row.child) {
        (true, _) => "<a class=\"row tile dim\" href=\"",
        (false, true) => "<a class=\"row tile sub\" href=\"",
        (false, false) => "<a class=\"row tile\" href=\"",
    })
    .text(&strings::project_card_link(card.id))
    .raw("\"><span class=\"t\">")
    .text(&card.title)
    .raw("</span>");
    segments(main, row.progress_tenths());
    main.raw("<span class=\"meta lbl\">");
    for count in strings::project_counts(card.memos, row.open) {
        main.raw("<span>").text(&count).raw("</span>");
    }
    main.raw("</span></a>");
}

fn new_form(main: &mut Html, view: &ListView<'_>) {
    main.raw("<section class=\"card\"><h2>")
        .text(strings::NEW_PROJECT)
        .raw("</h2>");
    banner(main, view.banner);
    main.raw("<p class=\"hint\">")
        .text(strings::PROJECT_CREATE_HINT)
        .raw("</p><form method=\"post\" action=\"/projects\"><div class=\"fields\">");
    name_fields(main, view.values);
    main.raw("<button type=\"submit\">")
        .text(strings::CREATE_PROJECT)
        .raw("</button></div></form></section>");
}

const TEXT: &str = "<input type=\"text\" name=\"";
/// What follows an input's name (the constants follow the heads: the literal test reads them in
/// order and needs the tag still open).
const VALUE: &str = "\" value=\"";
const CLOSE: &str = "\"></label>";

/// The title and the description of a project.
fn name_fields(main: &mut Html, values: &Values) {
    main.raw("<label>")
        .text(strings::FIELD_TITLE)
        .raw(TEXT)
        .text(strings::F_TITLE)
        .raw(VALUE)
        .text(&values.title)
        .raw(CLOSE);
    main.raw("<label>")
        .text(strings::FIELD_DESCRIPTION)
        .raw("<textarea rows=\"4\" name=\"")
        .text(strings::F_DESCRIPTION)
        .raw("\">")
        .text(&values.description)
        .raw("</textarea></label>");
}

// --- the detail -------------------------------------------------------------------------------

/// The detail page (`/p/{id}`).
pub fn detail(view: &DetailView<'_>, readouts: &Readouts) -> Html {
    layout(
        Some(Section::Projects),
        &view.card.title,
        view.notice,
        readouts,
        &detail_body(view),
    )
}

/// What the detail page shows inside the shell, and what the edit card holds.
pub fn detail_body(view: &DetailView<'_>) -> Html {
    let card = view.card;
    let mut main = Html::new();
    main.raw("<div class=\"eyebrow lbl\"><span>")
        .text(strings::EYEBROW_PROJECT)
        .raw("</span>");
    for count in strings::project_counts(card.memos, card.open) {
        main.raw("<span>").text(&count).raw("</span>");
    }
    main.raw("</div><h2 class=\"big\">")
        .text(&card.title)
        .raw("</h2>");
    if let Some(parent) = card
        .parent
        .and_then(|id| view.cards.iter().find(|c| c.id == id))
    {
        main.raw("<p class=\"meta\">")
            .text(strings::SUB_PROJECT_OF)
            .raw("<a href=\"")
            .text(&strings::project_card_link(parent.id))
            .raw("\">")
            .text(&parent.title)
            .raw("</a></p>");
    }
    if card.archived {
        main.raw("<p class=\"meta\">")
            .text(strings::PROJECT_ARCHIVED_NOTE)
            .raw("</p>");
    }
    if card.is_inbox() {
        main.raw("<p class=\"meta\">")
            .text(strings::PROJECT_INBOX_NOTE)
            .raw("</p>");
    }
    if !card.description.is_empty() {
        main.raw("<p class=\"desc\">")
            .text(&card.description)
            .raw("</p>");
    }
    main.raw("<section class=\"sec\"><div class=\"lbl\"><span>")
        .text(strings::BLOCK_PROGRESS)
        .raw("</span><span>")
        .text(&strings::percent(card.progress_tenths()))
        .raw("</span></div>");
    segments(&mut main, card.progress_tenths());
    main.raw("</section>");
    banner(&mut main, view.banner);
    sub_projects(&mut main, view);
    task_block(&mut main, view);
    memo_block(&mut main, view);
    forms(&mut main, view);
    main
}

/// The block of a parent's sub-projects: link rows with their open counts.
fn sub_projects(main: &mut Html, view: &DetailView<'_>) {
    let children = children_of(view.cards, view.card.id);
    if children.is_empty() {
        return;
    }
    main.raw("<section class=\"sec\"><div class=\"lbl\"><span>")
        .text(strings::BLOCK_SUB_PROJECTS)
        .raw("</span></div><ol class=\"rows\">");
    for child in children {
        main.raw("<li><a class=\"row\" href=\"")
            .text(&strings::project_card_link(child.id))
            .raw("\"><span class=\"t\">")
            .text(&child.title)
            .raw("</span><span class=\"r\">")
            .text(&strings::project_counts(child.memos, child.open)[1])
            .raw("</span></a></li>");
    }
    main.raw("</ol><p class=\"note\">")
        .text(strings::SUB_PROJECTS_NOTE)
        .raw("</p></section>");
}

fn task_block(main: &mut Html, view: &DetailView<'_>) {
    main.raw("<section class=\"sec\"><div class=\"lbl\"><span>")
        .text(strings::BLOCK_PROJECT_TASKS)
        .raw("</span><a href=\"")
        .text(&strings::tasks_of_project(&view.card.title))
        .raw("\">")
        .text(strings::ALL_TASKS_OF_PROJECT)
        .raw("</a></div>");
    task_rows(main, view.tasks, strings::NO_PROJECT_TASKS);
    main.raw("</section>");
}

/// The tasks as link rows: the title and the due label; a done task is marked.
pub fn task_rows(main: &mut Html, tasks: &[TaskLine], empty: &str) {
    if tasks.is_empty() {
        main.raw("<p class=\"empty\">").text(empty).raw("</p>");
        return;
    }
    main.raw("<ol class=\"rows\">");
    for task in tasks {
        main.raw(if task.done {
            "<li><a class=\"row done\" href=\""
        } else {
            "<li><a class=\"row\" href=\""
        })
        .text(&strings::task_card_link(task.id))
        .raw("\"><span class=\"t\">")
        .text(&task.title)
        .raw("</span><span class=\"r\">")
        .text(&strings::due_word(task.due))
        .raw("</span></a></li>");
    }
    main.raw("</ol>");
}

fn memo_block(main: &mut Html, view: &DetailView<'_>) {
    main.raw("<section class=\"sec\"><div class=\"lbl\"><span>")
        .text(strings::BLOCK_PROJECT_MEMOS)
        .raw("</span><a href=\"")
        .text(&strings::memos_of_project(&view.card.title))
        .raw("\">")
        .text(strings::ALL_MEMOS_OF_PROJECT)
        .raw("</a></div>");
    memo_rows(main, view.memos, strings::NO_PROJECT_MEMOS);
    main.raw("</section>");
}

/// The memos as link rows: the generated title, or `Memo 048` until it has one.
pub fn memo_rows(main: &mut Html, memos: &[MemoRow], empty: &str) {
    if memos.is_empty() {
        main.raw("<p class=\"empty\">").text(empty).raw("</p>");
        return;
    }
    main.raw("<ol class=\"rows\">");
    for memo in memos {
        main.raw("<li><a class=\"row\" href=\"/r/")
            .display(memo.id.number())
            .raw("\"><span class=\"t\">")
            .text(
                &memo
                    .title
                    .clone()
                    .unwrap_or_else(|| fmt_memo_title(memo.id)),
            )
            .raw("</span></a></li>");
    }
    main.raw("</ol>");
}

/// The forms under the detail: rename (the name and the description), archive, merge and delete.
/// `Inbox` has none: it keeps its name and cannot go.
fn forms(main: &mut Html, view: &DetailView<'_>) {
    let card = view.card;
    if card.is_inbox() {
        return;
    }
    main.raw("<section class=\"card\"><form method=\"post\" action=\"/p/")
        .display(card.id.get())
        .raw("/rename\">");
    stamp(main, card);
    main.raw("<div class=\"fields\">");
    name_fields(main, view.values);
    main.raw("<button type=\"submit\">")
        .text(strings::SAVE_PROJECT)
        .raw("</button></div></form></section>");
    aliases(main, view);
    parent_card(main, view);
    main.raw("<div class=\"actions\"><form method=\"post\" action=\"/p/")
        .display(card.id.get())
        .raw("/archive\">");
    stamp(main, card);
    main.raw("<input type=\"hidden\" name=\"")
        .text(strings::F_ARCHIVE)
        .raw("\" value=\"")
        .text(if card.archived { "0" } else { "1" })
        .raw("\"><button type=\"submit\">")
        .text(if card.archived {
            strings::RESTORE
        } else {
            strings::ARCHIVE
        })
        .raw("</button></form><a class=\"button\" href=\"/p/")
        .display(card.id.get())
        .raw("/merge\">")
        .text(strings::MERGE_INTO_OTHER)
        .raw("</a><a class=\"button danger\" href=\"/p/")
        .display(card.id.get())
        .raw("/delete\">")
        .text(strings::DELETE)
        .raw("</a></div>");
}

/// The other names of a project: the list with a remove button each, and the
/// field that adds one. Every form carries the stamp, like the rename's.
fn aliases(main: &mut Html, view: &DetailView<'_>) {
    let card = view.card;
    main.raw("<section class=\"card\" id=\"aliases\"><h2>")
        .text(strings::ALIASES_TITLE)
        .raw("</h2><p class=\"note\">")
        .text(&strings::aliases_note())
        .raw("</p>");
    if card.aliases.is_empty() {
        main.raw("<p class=\"note\">")
            .text(strings::ALIASES_EMPTY)
            .raw("</p>");
    } else {
        main.raw("<ul class=\"words\">");
        for alias in &card.aliases {
            main.raw("<li><form method=\"post\" action=\"/p/")
                .display(card.id.get())
                .raw("/alias/remove\">");
            stamp(main, card);
            main.raw("<span class=\"word\">")
                .text(alias)
                .raw("</span> <input type=\"hidden\" name=\"")
                .text(strings::F_ALIAS)
                .raw("\" value=\"")
                .text(alias)
                .raw("\"><button type=\"submit\" aria-label=\"")
                .text(&strings::alias_remove_label(alias))
                .raw("\">")
                .text(strings::ALIAS_REMOVE)
                .raw("</button></form></li>");
        }
        main.raw("</ul>");
    }
    main.raw("<form method=\"post\" action=\"/p/")
        .display(card.id.get())
        .raw("/alias\">");
    stamp(main, card);
    main.raw("<div class=\"fields\"><label>")
        .text(strings::ALIAS_FIELD)
        .raw(TEXT)
        .text(strings::F_ALIAS)
        .raw(VALUE)
        .text(&view.values.alias)
        .raw(CLOSE);
    main.raw("<button type=\"submit\">")
        .text(strings::ALIAS_ADD)
        .raw("</button></div></form></section>");
}

/// The parents a project can go under: the live top-level projects but itself and `Inbox`.
fn offered<'a>(cards: &'a [ProjectCard], card: &ProjectCard) -> Vec<&'a ProjectCard> {
    cards
        .iter()
        .filter(|other| {
            other.id != card.id && !other.is_inbox() && other.parent.is_none() && !other.archived
        })
        .collect()
}

/// The card that puts a project under a parent or takes it out again: a select of
/// the parents on offer, the current one first. A project with sub-projects of its own says why
/// it has no select.
fn parent_card(main: &mut Html, view: &DetailView<'_>) {
    let card = view.card;
    main.raw("<section class=\"card\" id=\"parent\"><h2>")
        .text(strings::PARENT_TITLE)
        .raw("</h2><p class=\"note\">")
        .text(strings::PARENT_NOTE)
        .raw("</p>");
    let has_children = view.cards.iter().any(|c| c.parent == Some(card.id));
    let parents = offered(view.cards, card);
    let current = card
        .parent
        .and_then(|id| view.cards.iter().find(|c| c.id == id));
    if has_children {
        main.raw("<p class=\"note\">")
            .text(&strings::parent_has_children(&card.title))
            .raw("</p></section>");
        return;
    }
    if parents.is_empty() && current.is_none() {
        main.raw("<p class=\"note\">")
            .text(strings::PARENT_NONE_OFFERED)
            .raw("</p></section>");
        return;
    }
    main.raw("<form method=\"post\" action=\"/p/")
        .display(card.id.get())
        .raw("/parent\">");
    stamp(main, card);
    main.raw("<div class=\"fields\"><label>")
        .text(strings::PARENT_FIELD)
        .raw("<select name=\"")
        .text(strings::F_PARENT)
        .raw("\"><option value=\"\"")
        .raw(if current.is_none() { " selected" } else { "" })
        .raw(">")
        .text(strings::PARENT_NONE)
        .raw("</option>");
    let listed = parents
        .iter()
        .copied()
        .chain(current.filter(|c| !parents.iter().any(|p| p.id == c.id)));
    for parent in listed {
        main.raw("<option value=\"")
            .display(parent.id.get())
            .raw(if Some(parent.id) == card.parent {
                "\" selected>"
            } else {
                "\">"
            })
            .text(&parent.title)
            .raw("</option>");
    }
    main.raw("</select></label><button type=\"submit\">")
        .text(strings::PARENT_SAVE)
        .raw("</button></div></form></section>");
}

/// The hidden field that carries the stamp the page showed.
pub fn stamp(main: &mut Html, card: &ProjectCard) {
    main.raw("<input type=\"hidden\" name=\"")
        .text(strings::F_CHANGED)
        .raw("\" value=\"")
        .display(card.changed.get())
        .raw("\">");
}

// --- the merge and the delete -----------------------------------------------------------------

/// The picker of a merge (`GET /p/{id}/merge`): the projects the tasks can move to.
pub fn merge(
    card: &ProjectCard,
    (targets, children): (&[&ProjectCard], usize),
    banner_now: Banner<'_>,
    readouts: &Readouts,
) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::PROJECT_MERGE_TITLE)
        .raw("</h1><section class=\"card\"><p class=\"when\">")
        .text(&card.title)
        .raw("</p><p>")
        .text(&strings::project_merge_question(&card.title, card.tasks()))
        .raw("</p>");
    lifted(&mut main, children);
    banner(&mut main, banner_now);
    if targets.is_empty() {
        main.raw("<p class=\"empty\">")
            .text(strings::NO_MERGE_PROJECT)
            .raw("</p>");
    } else {
        merge_form(&mut main, card, targets);
    }
    main.raw("<div class=\"actions\"><a class=\"button\" href=\"/p/")
        .display(card.id.get())
        .raw("\">")
        .text(strings::CANCEL)
        .raw("</a></div></section>");
    layout_more(
        Some(Section::Projects),
        strings::PROJECT_MERGE_TITLE,
        None,
        readouts,
        &main,
    )
}

/// What happens to a parent's sub-projects when it goes.
fn lifted(main: &mut Html, children: usize) {
    if children > 0 {
        main.raw("<p>")
            .text(&strings::sub_projects_lifted(children))
            .raw("</p>");
    }
}

fn merge_form(main: &mut Html, card: &ProjectCard, targets: &[&ProjectCard]) {
    main.raw("<form method=\"post\" action=\"/p/")
        .display(card.id.get())
        .raw("/merge\">");
    stamp(main, card);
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
    main.raw("</select></label><label class=\"chk\"><input type=\"checkbox\" name=\"")
        .text(strings::F_ALIAS)
        .raw("\" value=\"1\" checked><span>")
        .text(&strings::alias_keep_label(&card.title))
        .raw("</span></label><p class=\"hint\">")
        .text(&strings::alias_keep_hint())
        .raw("</p><button type=\"submit\" class=\"danger\">")
        .text(strings::MERGE)
        .raw("</button></div></form>");
}

/// The confirmation before a delete: it says where the tasks go.
pub fn confirm_delete(card: &ProjectCard, children: usize, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::PROJECT_DELETE_TITLE)
        .raw("</h1><section class=\"card\"><p class=\"when\">")
        .text(&card.title)
        .raw("</p><p>")
        .text(&strings::project_delete_question(&card.title))
        .raw("</p><p>")
        .text(&strings::project_delete_tasks(card.tasks()))
        .raw("</p>");
    lifted(&mut main, children);
    main.raw("<form method=\"post\" action=\"/p/")
        .display(card.id.get())
        .raw("/delete\">");
    stamp(&mut main, card);
    main.raw("<button type=\"submit\" class=\"danger\">")
        .text(strings::DELETE)
        .raw("</button> <a class=\"button\" href=\"/p/")
        .display(card.id.get())
        .raw("\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Projects),
        strings::PROJECT_DELETE_TITLE,
        None,
        readouts,
        &main,
    )
}
