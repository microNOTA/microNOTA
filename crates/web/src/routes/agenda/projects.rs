// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The projects' routes: `GET /projects` (the cards) and `POST /projects` (a new project),
//! `/p/{id}` (the detail), `POST /p/{id}/rename` and `/p/{id}/archive`, `/p/{id}/merge` (the
//! picker, then `POST` with the target and the offer to keep the name as an alias), `/p/{id}/alias`
//! and `/p/{id}/alias/remove`, `/p/{id}/parent` (a sub-project of a parent or out again) and
//! `/p/{id}/delete` (a confirmation, then `POST`). Every `POST` passes the cross-site rule first
//! and carries the `changed` stamp the page showed: the device refuses a save whose stamp is not
//! the project's own (`Changed since`) and the page then shows the current values, never
//! overwriting. Names and aliases are matched by `normalise::key`: one another project answers to
//! is refused here naming that project, and by the device again.

use nota_core::agenda::model::ProjectId;
use nota_core::normalise;
use nota_core::params::{K_WEB_ROWS, P_ALIASES_MAX};
use nota_core::settings::Invalid;
use nota_core::time::UnixSecs;

use super::super::settings::changing_form;
use super::super::{
    not_allowed, notice_of, page, readouts, rejected, see_other, GET, GET_POST, POST,
};
use super::tasks::stamp_of;
use crate::backend::{EditOutcome, MemoFilter, ProjectCard, ProjectEdit, TaskFilter, WebBackend};
use crate::guard::parse_number;
use crate::html::Html;
use crate::http::{Form, Method, Reject, Request, Response, StatusCode};
use crate::pages::card;
use crate::pages::projects::{
    self as projects_page, Banner, DetailView, ListView, MemoRow, Values,
};
use crate::pages::{problem, strings, Notice};

/// `None` for a path that is not the projects'.
pub(super) fn respond(request: &Request<'_>, backend: &dyn WebBackend) -> Option<Response> {
    let reads = matches!(request.method(), Method::Get | Method::Head);
    let posts = request.method() == Method::Post;
    let answer = match request.path() {
        "/projects" if reads => list(request, backend),
        "/projects" if posts => create(request, backend),
        "/projects" => not_allowed(GET_POST),
        path => {
            let (id, action) = project_target(path)?;
            match action {
                Action::Detail if reads => show(request, backend, id),
                Action::Detail => not_allowed(GET),
                Action::Rename if posts => rename(request, backend, id),
                Action::Rename => not_allowed(POST),
                Action::Archive if posts => archive(request, backend, id),
                Action::Archive => not_allowed(POST),
                Action::Merge if reads => merge_picker(backend, id),
                Action::Merge if posts => merge(request, backend, id),
                Action::Merge => not_allowed(GET_POST),
                Action::Alias if posts => alias(request, backend, id, true),
                Action::AliasRemove if posts => alias(request, backend, id, false),
                Action::Alias | Action::AliasRemove => not_allowed(POST),
                Action::Parent if posts => parent(request, backend, id),
                Action::Parent => not_allowed(POST),
                Action::Delete if reads => confirm_delete(backend, id),
                Action::Delete if posts => delete(request, backend, id),
                Action::Delete => not_allowed(GET_POST),
            }
        }
    };
    Some(answer)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Detail,
    Rename,
    Archive,
    Merge,
    Alias,
    AliasRemove,
    Parent,
    Delete,
}

/// `/p/{id}` and `/p/{id}/{rename|archive|merge|alias|alias/remove|parent|delete}`; anything else is not ours.
fn project_target(path: &str) -> Option<(ProjectId, Action)> {
    let rest = path.strip_prefix("/p/")?;
    let (number, tail) = match rest.split_once('/') {
        Some((number, tail)) => (number, Some(tail)),
        None => (rest, None),
    };
    let id = ProjectId::new(parse_number(number)?)?;
    let action = match tail {
        None => Action::Detail,
        Some("rename") => Action::Rename,
        Some("archive") => Action::Archive,
        Some("merge") => Action::Merge,
        Some("alias") => Action::Alias,
        Some("alias/remove") => Action::AliasRemove,
        Some("parent") => Action::Parent,
        Some("delete") => Action::Delete,
        Some(_) => return None,
    };
    Some((id, action))
}

fn not_found() -> Response {
    page(StatusCode::NOT_FOUND, problem(strings::PROJECT_NOT_FOUND))
}

fn project_location(id: ProjectId, notice: Notice) -> String {
    format!("/p/{}?msg={}", id.get(), notice.code())
}

fn list_location(notice: Notice) -> String {
    format!("/projects?msg={}", notice.code())
}

fn gone() -> Response {
    see_other(list_location(Notice::ProjectGone))
}

// --- reading -----------------------------------------------------------------------------------

fn list_html(
    backend: &dyn WebBackend,
    values: &Values,
    banner: Banner<'_>,
    notice: Option<Notice>,
) -> Html {
    let cards = backend.projects();
    let view = ListView {
        cards: &cards,
        values,
        banner,
        notice,
    };
    projects_page::list(&view, &readouts(backend))
}

fn render_list(
    backend: &dyn WebBackend,
    status: StatusCode,
    values: &Values,
    banner: Banner<'_>,
    notice: Option<Notice>,
) -> Response {
    page(status, list_html(backend, values, banner, notice))
}

/// `edit=<id>` of the list's query: `None` without it, 400 when it is not a project number.
fn card_id(request: &Request<'_>) -> Result<Option<ProjectId>, Reject> {
    let Some(text) = request.query().get(strings::Q_EDIT) else {
        return Ok(None);
    };
    match parse_number(text).and_then(ProjectId::new) {
        Some(id) => Ok(Some(id)),
        None => Err(Reject::BadRequest),
    }
}

/// `GET /projects`; `?edit=<id>` opens the project's card over it.
fn list(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let Ok(asked) = card_id(request) else {
        return rejected(Reject::BadRequest);
    };
    let card = asked.map(|id| backend.project(id));
    let notice = notice_of(request).or(matches!(card, Some(None)).then_some(Notice::ProjectGone));
    let html = list_html(backend, &Values::default(), Banner::None, notice);
    let html = match card.flatten() {
        Some(project) => {
            let body = with_detail(
                backend,
                &project,
                &Values::of(&project),
                Banner::None,
                None,
                projects_page::detail_body,
            );
            card::over(html, &body, "/projects")
        }
        None => html,
    };
    page(StatusCode::OK, html)
}

/// The first memos of a filter as link rows (shared with the tags' detail).
pub(super) fn memo_rows(backend: &dyn WebBackend, filter: &MemoFilter) -> Vec<MemoRow> {
    let Ok(listed) = backend.list_filtered(filter, 0, K_WEB_ROWS) else {
        return Vec::new();
    };
    let ids: Vec<_> = listed
        .rows
        .iter()
        .map(nota_core::recording::Meta::id)
        .collect();
    let orgs = backend.row_orgs(&ids);
    ids.into_iter()
        .enumerate()
        .map(|(at, id)| MemoRow {
            id,
            title: orgs.get(at).and_then(|org| org.title.clone()),
        })
        .collect()
}

/// `build` on the detail of `card`: `values` is the form as typed, `card` carries the stamp the
/// form will send.
fn with_detail<R>(
    backend: &dyn WebBackend,
    card: &ProjectCard,
    values: &Values,
    banner: Banner<'_>,
    notice: Option<Notice>,
    build: impl FnOnce(&DetailView<'_>) -> R,
) -> R {
    let cards = backend.projects();
    let tasks = backend
        .tasks(
            &TaskFilter {
                project: Some(card.title.clone()),
                ..TaskFilter::default()
            },
            0,
            K_WEB_ROWS,
        )
        .rows;
    let memos = memo_rows(
        backend,
        &MemoFilter {
            project: Some(card.title.clone()),
            ..MemoFilter::default()
        },
    );
    let view = DetailView {
        card,
        cards: &cards,
        tasks: &tasks,
        memos: &memos,
        values,
        banner,
        notice,
    };
    build(&view)
}

/// The detail with `status`.
fn render_detail(
    backend: &dyn WebBackend,
    status: StatusCode,
    card: &ProjectCard,
    values: &Values,
    banner: Banner<'_>,
    notice: Option<Notice>,
) -> Response {
    let html = with_detail(backend, card, values, banner, notice, |view| {
        projects_page::detail(view, &readouts(backend))
    });
    page(status, html)
}

fn show(request: &Request<'_>, backend: &dyn WebBackend, id: ProjectId) -> Response {
    let Some(card) = backend.project(id) else {
        return not_found();
    };
    render_detail(
        backend,
        StatusCode::OK,
        &card,
        &Values::of(&card),
        Banner::None,
        notice_of(request),
    )
}

/// The detail after `Changed since`: the current values and the current stamp, nothing saved.
fn changed_since(backend: &dyn WebBackend, id: ProjectId) -> Response {
    let Some(card) = backend.project(id) else {
        return gone();
    };
    render_detail(
        backend,
        StatusCode::OK,
        &card,
        &Values::of(&card),
        Banner::ChangedSince(strings::PROJECT_CHANGED_SINCE_TEXT),
        None,
    )
}

/// The detail again with why the post was refused (400) or not taken (503); the form keeps what
/// was typed and the stamp it was opened with, so a retry is still checked.
fn refused(
    backend: &dyn WebBackend,
    id: ProjectId,
    seen: UnixSecs,
    values: &Values,
    text: &str,
    status: StatusCode,
) -> Response {
    let Some(card) = backend.project(id) else {
        return gone();
    };
    let shown = ProjectCard {
        changed: seen,
        ..card
    };
    render_detail(backend, status, &shown, values, Banner::Error(text), None)
}

fn invalid_text(reason: Invalid) -> String {
    strings::not_saved(&reason)
}

// --- reading the form ----------------------------------------------------------------------

fn values_of(form: &Form) -> Values {
    Values {
        title: form.get(strings::F_TITLE).unwrap_or_default().to_string(),
        description: form
            .get(strings::F_DESCRIPTION)
            .unwrap_or_default()
            .to_string(),
        alias: String::new(),
    }
}

/// The refusal that names the project answering to `key`, if there is one other than `own`
/// (`merge`: a rename may point to the merge).
fn held_by_other(
    cards: &[ProjectCard],
    key: &str,
    own: Option<ProjectId>,
    merge: bool,
) -> Option<String> {
    let holder = cards
        .iter()
        .find(|card| Some(card.id) != own && card.answers_to(key))?;
    Some(strings::project_name_held(
        &holder.title,
        holder.key() != key,
        merge,
    ))
}

/// Why a name cannot be used before the device is asked: it keeps no letter, or another project
/// has it as its name or alias (`normalise::key`). `own` is the
/// project the name is for.
fn name_problem(
    backend: &dyn WebBackend,
    title: &str,
    own: Option<ProjectId>,
    merge: bool,
) -> Option<String> {
    let key = normalise::key(title);
    if key.is_empty() {
        return Some(invalid_text(Invalid::TitleEmpty));
    }
    held_by_other(&backend.projects(), &key, own, merge)
}

/// Why an alias cannot be added to `card`: it keeps no letter, the project answers to it already,
/// another project does (named), or the project has all it may.
fn alias_problem(backend: &dyn WebBackend, card: &ProjectCard, text: &str) -> Option<String> {
    let key = normalise::key(text);
    if key.is_empty() {
        return Some(invalid_text(Invalid::TitleEmpty));
    }
    let cards = backend.projects();
    if let Some(text) = held_by_other(&cards, &key, Some(card.id), false) {
        return Some(text);
    }
    if card.answers_to(&key) {
        return Some(strings::ALIAS_OWN.to_string());
    }
    (card.aliases.len() >= P_ALIASES_MAX).then(strings::alias_full)
}

/// Why `card` cannot go under `parent` before the device is asked, in words that name the
/// project in the way (the device's own rules: `Agenda::check_parent`, an archived parent too).
fn parent_problem(cards: &[ProjectCard], card: &ProjectCard, parent: ProjectId) -> Option<String> {
    if card.parent == Some(parent) {
        return None;
    }
    if parent == card.id {
        return Some(strings::PARENT_SELF.to_string());
    }
    if parent == ProjectId::INBOX {
        return Some(strings::PARENT_INBOX.to_string());
    }
    let Some(target) = cards.iter().find(|c| c.id == parent) else {
        return Some(strings::PARENT_PICK.to_string());
    };
    if target.parent.is_some() {
        return Some(strings::parent_is_sub(&target.title));
    }
    if target.archived {
        return Some(strings::parent_archived(&target.title));
    }
    (sub_projects(cards, card) > 0).then(|| strings::parent_has_children(&card.title))
}

// --- the posts ---------------------------------------------------------------------------------

/// `POST /projects`: a new project.
fn create(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let form = match changing_form(request) {
        Ok(form) => form,
        Err(refusal) => return refusal,
    };
    let values = values_of(&form);
    let again =
        |text: &str, status| render_list(backend, status, &values, Banner::Error(text), None);
    if let Some(text) = name_problem(backend, &values.title, None, false) {
        return again(&text, StatusCode::BAD_REQUEST);
    }
    let edit = ProjectEdit::New {
        title: values.title.clone(),
        description: values.description.clone(),
    };
    match backend.edit_project(edit) {
        EditOutcome::Saved => see_other(list_location(Notice::ProjectCreated)),
        EditOutcome::Invalid(reason) => again(&invalid_text(reason), StatusCode::BAD_REQUEST),
        EditOutcome::Full => again(strings::AGENDA_FULL, StatusCode::SERVICE_UNAVAILABLE),
        EditOutcome::ChangedSince | EditOutcome::Gone | EditOutcome::Failed => {
            again(strings::NOT_TAKEN, StatusCode::SERVICE_UNAVAILABLE)
        }
    }
}

/// The form of a project post and the stamp it carries; `Inbox` and a project that is gone are
/// answered here.
struct Target {
    form: Form,
    seen: UnixSecs,
    card: ProjectCard,
}

fn target(
    request: &Request<'_>,
    backend: &dyn WebBackend,
    id: ProjectId,
) -> Result<Target, Response> {
    let form = changing_form(request)?;
    let Some(seen) = stamp_of(form.get(strings::F_CHANGED)) else {
        return Err(rejected(Reject::BadRequest));
    };
    let Some(card) = backend.project(id) else {
        return Err(gone());
    };
    Ok(Target { form, seen, card })
}

/// `Inbox` stays as it is: a form for it is refused with the reason.
fn inbox_fixed(backend: &dyn WebBackend, card: &ProjectCard) -> Response {
    render_detail(
        backend,
        StatusCode::BAD_REQUEST,
        card,
        &Values::of(card),
        Banner::Error(strings::PROJECT_INBOX_FIXED),
        None,
    )
}

/// What the device made of an edit of project `id`, as a redirect to `saved` or the page again.
fn finish(
    backend: &dyn WebBackend,
    outcome: EditOutcome,
    id: ProjectId,
    seen: UnixSecs,
    values: &Values,
    saved: String,
) -> Response {
    match outcome {
        EditOutcome::Saved => see_other(saved),
        EditOutcome::ChangedSince => changed_since(backend, id),
        EditOutcome::Gone => gone(),
        EditOutcome::Invalid(reason) => refused(
            backend,
            id,
            seen,
            values,
            &invalid_text(reason),
            StatusCode::BAD_REQUEST,
        ),
        EditOutcome::Failed => refused(
            backend,
            id,
            seen,
            values,
            strings::NOT_TAKEN,
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        EditOutcome::Full => refused(
            backend,
            id,
            seen,
            values,
            strings::AGENDA_FULL,
            StatusCode::SERVICE_UNAVAILABLE,
        ),
    }
}

/// `POST /p/{id}/rename`: the name and the description.
fn rename(request: &Request<'_>, backend: &dyn WebBackend, id: ProjectId) -> Response {
    let Target { form, seen, card } = match target(request, backend, id) {
        Ok(target) => target,
        Err(refusal) => return refusal,
    };
    if card.is_inbox() {
        return inbox_fixed(backend, &card);
    }
    let values = values_of(&form);
    if let Some(text) = name_problem(backend, &values.title, Some(id), true) {
        return refused(backend, id, seen, &values, &text, StatusCode::BAD_REQUEST);
    }
    let outcome = backend.edit_project(ProjectEdit::Rename {
        id,
        seen,
        title: values.title.clone(),
        description: values.description.clone(),
    });
    finish(
        backend,
        outcome,
        id,
        seen,
        &values,
        project_location(id, Notice::ProjectSaved),
    )
}

/// `POST /p/{id}/archive` (`archive` = `1` or `0`).
fn archive(request: &Request<'_>, backend: &dyn WebBackend, id: ProjectId) -> Response {
    let Target { form, seen, card } = match target(request, backend, id) {
        Ok(target) => target,
        Err(refusal) => return refusal,
    };
    let archived = match form.get(strings::F_ARCHIVE) {
        Some("1") => true,
        Some("0") => false,
        _ => return rejected(Reject::BadRequest),
    };
    if card.is_inbox() {
        return inbox_fixed(backend, &card);
    }
    let outcome = backend.edit_project(ProjectEdit::Archive { id, seen, archived });
    let notice = if archived {
        Notice::ProjectArchived
    } else {
        Notice::ProjectRestored
    };
    finish(
        backend,
        outcome,
        id,
        seen,
        &Values::of(&card),
        project_location(id, notice),
    )
}

/// The projects a merge can move the tasks of `card` to: the others that are not archived.
fn targets(cards: &[ProjectCard], card: &ProjectCard) -> Vec<ProjectCard> {
    cards
        .iter()
        .filter(|other| other.id != card.id && !other.archived)
        .cloned()
        .collect()
}

/// How many sub-projects `card` has, archived ones too: they all become projects of their own
/// when it is merged or deleted.
fn sub_projects(cards: &[ProjectCard], card: &ProjectCard) -> usize {
    cards.iter().filter(|c| c.parent == Some(card.id)).count()
}

fn render_merge(
    backend: &dyn WebBackend,
    status: StatusCode,
    card: &ProjectCard,
    banner: Banner<'_>,
) -> Response {
    let cards = backend.projects();
    let targets = targets(&cards, card);
    let picks: Vec<&ProjectCard> = targets.iter().collect();
    let children = sub_projects(&cards, card);
    page(
        status,
        projects_page::merge(card, (&picks, children), banner, &readouts(backend)),
    )
}

/// `GET /p/{id}/merge`: the picker of the target.
fn merge_picker(backend: &dyn WebBackend, id: ProjectId) -> Response {
    let Some(card) = backend.project(id) else {
        return gone();
    };
    if card.is_inbox() {
        return inbox_fixed(backend, &card);
    }
    render_merge(backend, StatusCode::OK, &card, Banner::None)
}

/// `POST /p/{id}/merge` (`into` = the target's number).
fn merge(request: &Request<'_>, backend: &dyn WebBackend, id: ProjectId) -> Response {
    let Target { form, seen, card } = match target(request, backend, id) {
        Ok(target) => target,
        Err(refusal) => return refusal,
    };
    if card.is_inbox() {
        return inbox_fixed(backend, &card);
    }
    let into = form
        .get(strings::F_INTO)
        .and_then(|text| parse_number(text.trim()))
        .and_then(ProjectId::new);
    let allowed = backend.projects();
    let Some(into) = into.filter(|into| targets(&allowed, &card).iter().any(|t| t.id == *into))
    else {
        let shown = ProjectCard {
            changed: seen,
            ..card
        };
        let banner = Banner::Error(strings::PROJECT_PICK_TARGET);
        return render_merge(backend, StatusCode::BAD_REQUEST, &shown, banner);
    };
    let alias = form.get(strings::F_ALIAS) == Some("1");
    let outcome = backend.edit_project(ProjectEdit::Merge {
        id,
        seen,
        into,
        alias,
    });
    finish(
        backend,
        outcome,
        id,
        seen,
        &Values::of(&card),
        project_location(into, Notice::ProjectMerged),
    )
}

/// `POST /p/{id}/alias` (`add`) and `/p/{id}/alias/remove`: one name in the field `alias`. A
/// refused name shows the card again with the name as typed and the project that holds it.
fn alias(request: &Request<'_>, backend: &dyn WebBackend, id: ProjectId, add: bool) -> Response {
    let Target { form, seen, card } = match target(request, backend, id) {
        Ok(target) => target,
        Err(refusal) => return refusal,
    };
    if card.is_inbox() {
        return inbox_fixed(backend, &card);
    }
    let typed = form.get(strings::F_ALIAS).unwrap_or_default();
    let values = Values {
        alias: typed.to_string(),
        ..Values::of(&card)
    };
    if add {
        if let Some(text) = alias_problem(backend, &card, typed) {
            return refused(backend, id, seen, &values, &text, StatusCode::BAD_REQUEST);
        }
    }
    let alias = typed.to_string();
    let (edit, notice) = if add {
        (
            ProjectEdit::AddAlias { id, seen, alias },
            Notice::AliasAdded,
        )
    } else {
        (
            ProjectEdit::RemoveAlias { id, seen, alias },
            Notice::AliasRemoved,
        )
    };
    let outcome = backend.edit_project(edit);
    finish(
        backend,
        outcome,
        id,
        seen,
        &values,
        project_location(id, notice),
    )
}

/// `POST /p/{id}/parent`: `parent` is the number of the project to go under,
/// empty to be a project of its own. A refusal shows the card again, naming the project in the way.
fn parent(request: &Request<'_>, backend: &dyn WebBackend, id: ProjectId) -> Response {
    let Target { form, seen, card } = match target(request, backend, id) {
        Ok(target) => target,
        Err(refusal) => return refusal,
    };
    if card.is_inbox() {
        return inbox_fixed(backend, &card);
    }
    let picked = form.get(strings::F_PARENT).unwrap_or_default().trim();
    let parent = match picked {
        "" => None,
        number => match parse_number(number).and_then(ProjectId::new) {
            Some(parent) => Some(parent),
            None => return rejected(Reject::BadRequest),
        },
    };
    let values = Values::of(&card);
    if let Some(parent) = parent {
        if let Some(text) = parent_problem(&backend.projects(), &card, parent) {
            return refused(backend, id, seen, &values, &text, StatusCode::BAD_REQUEST);
        }
    }
    let outcome = backend.edit_project(ProjectEdit::SetParent { id, seen, parent });
    finish(
        backend,
        outcome,
        id,
        seen,
        &values,
        project_location(id, Notice::ParentSaved),
    )
}

/// `GET /p/{id}/delete`: the confirmation.
fn confirm_delete(backend: &dyn WebBackend, id: ProjectId) -> Response {
    let Some(card) = backend.project(id) else {
        return gone();
    };
    if card.is_inbox() {
        return inbox_fixed(backend, &card);
    }
    let children = sub_projects(&backend.projects(), &card);
    page(
        StatusCode::OK,
        projects_page::confirm_delete(&card, children, &readouts(backend)),
    )
}

/// `POST /p/{id}/delete`: the tasks move to `Inbox`.
fn delete(request: &Request<'_>, backend: &dyn WebBackend, id: ProjectId) -> Response {
    let Target { seen, card, .. } = match target(request, backend, id) {
        Ok(target) => target,
        Err(refusal) => return refusal,
    };
    if card.is_inbox() {
        return inbox_fixed(backend, &card);
    }
    let outcome = backend.edit_project(ProjectEdit::Delete { id, seen });
    finish(
        backend,
        outcome,
        id,
        seen,
        &Values::of(&card),
        list_location(Notice::ProjectDeleted),
    )
}

#[cfg(test)]
mod tests;
