// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tags' routes: `GET /tags` (the chips), `/tag/{key}` (the detail), `POST /tag/{key}/rename`,
//! `/tag/{key}/merge` (the picker, then `POST` with the target) and `/tag/{key}/delete` (a
//! confirmation, then `POST`). The key is `normalise::key` of the name, percent-encoded as the page
//! writes it: the raw request target is split at its slashes before it is decoded, so a name with a
//! `/` stays one key. Every `POST` passes the cross-site rule first and carries the `changed` stamp
//! the page showed (`Changed since`).

use nota_core::agenda::model::TagId;
use nota_core::normalise;
use nota_core::params::K_WEB_ROWS;
use nota_core::settings::Invalid;
use nota_core::time::UnixSecs;

use super::super::settings::changing_form;
use super::super::{
    not_allowed, notice_of, page, readouts, rejected, see_other, GET, GET_POST, POST,
};
use super::projects::memo_rows;
use super::tasks::stamp_of;
use crate::backend::{EditOutcome, MemoFilter, TagChip, TagEdit, TaskFilter, WebBackend};
use crate::guard::parse_number;
use crate::http::{percent_decode, Form, Method, Reject, Request, Response, StatusCode};
use crate::pages::card;
use crate::pages::projects::Banner;
use crate::pages::tags::{self as tags_page, DetailView, ListView};
use crate::pages::{problem, strings, Notice};

/// `None` for a path that is not the tags'.
pub(super) fn respond(request: &Request<'_>, backend: &dyn WebBackend) -> Option<Response> {
    let reads = matches!(request.method(), Method::Get | Method::Head);
    let posts = request.method() == Method::Post;
    if request.path() == "/tags" {
        return Some(if reads {
            list(request, backend)
        } else {
            not_allowed(GET)
        });
    }
    let (key, action) = tag_target(request)?;
    let answer = match action {
        Action::Detail if reads => show(request, backend, &key),
        Action::Detail => not_allowed(GET),
        Action::Rename if posts => rename(request, backend, &key),
        Action::Rename => not_allowed(POST),
        Action::Merge if reads => merge_picker(backend, &key),
        Action::Merge if posts => merge(request, backend, &key),
        Action::Merge => not_allowed(GET_POST),
        Action::Delete if reads => confirm_delete(backend, &key),
        Action::Delete if posts => delete(request, backend, &key),
        Action::Delete => not_allowed(GET_POST),
    };
    Some(answer)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Detail,
    Rename,
    Merge,
    Delete,
}

/// `/tag/{key}` and `/tag/{key}/{rename|merge|delete}` from the request target as sent: the key is
/// the first segment, decoded (`%2F` stays inside it). Anything else is not ours.
fn tag_target(request: &Request<'_>) -> Option<(String, Action)> {
    let target = request.head().target();
    let raw = target.split_once('?').map_or(target, |(path, _)| path);
    let rest = raw.strip_prefix("/tag/")?;
    let (key, tail) = match rest.split_once('/') {
        Some((key, tail)) => (key, Some(tail)),
        None => (rest, None),
    };
    let action = match tail {
        None => Action::Detail,
        Some("rename") => Action::Rename,
        Some("merge") => Action::Merge,
        Some("delete") => Action::Delete,
        Some(_) => return None,
    };
    let key = String::from_utf8(percent_decode(key.as_bytes(), false)?).ok()?;
    (!key.is_empty() && !key.chars().any(char::is_control)).then_some((key, action))
}

fn not_found() -> Response {
    page(StatusCode::NOT_FOUND, problem(strings::TAG_NOT_FOUND))
}

fn tag_location(title: &str, notice: Notice) -> String {
    format!(
        "{}?msg={}",
        strings::tag_link(&normalise::key(title)),
        notice.code()
    )
}

fn list_location(notice: Notice) -> String {
    format!("/tags?msg={}", notice.code())
}

fn gone() -> Response {
    see_other(list_location(Notice::TagGone))
}

/// The tag with this id as it is now, whatever it is called.
fn by_id(backend: &dyn WebBackend, id: TagId) -> Option<TagChip> {
    backend.tags().into_iter().find(|chip| chip.id == id)
}

// --- reading -----------------------------------------------------------------------------------

/// `edit=<id>` of the list's query: `None` without it, 400 when it is not a tag number.
fn card_id(request: &Request<'_>) -> Result<Option<TagId>, Reject> {
    let Some(text) = request.query().get(strings::Q_EDIT) else {
        return Ok(None);
    };
    match parse_number(text).and_then(TagId::new) {
        Some(id) => Ok(Some(id)),
        None => Err(Reject::BadRequest),
    }
}

/// `GET /tags`; `?edit=<id>` opens the tag's card over it.
fn list(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let Ok(asked) = card_id(request) else {
        return rejected(Reject::BadRequest);
    };
    let card = asked.map(|id| by_id(backend, id));
    let tags = backend.tags();
    let view = ListView {
        tags: &tags,
        notice: notice_of(request).or(matches!(card, Some(None)).then_some(Notice::TagGone)),
    };
    let html = tags_page::list(&view, &readouts(backend));
    let html = match card.flatten() {
        Some(tag) => {
            let body = with_detail(backend, &tag, &tag.title, Banner::None, None, |view| {
                tags_page::detail_body(view)
            });
            card::over(html, &body, "/tags")
        }
        None => html,
    };
    page(StatusCode::OK, html)
}

/// `build` on the detail of `tag`: `title` is the name as typed, `tag` carries the stamp the form
/// will send.
fn with_detail<R>(
    backend: &dyn WebBackend,
    tag: &TagChip,
    title: &str,
    banner: Banner<'_>,
    notice: Option<Notice>,
    build: impl FnOnce(&DetailView<'_>) -> R,
) -> R {
    let tasks = backend
        .tasks(
            &TaskFilter {
                tag: Some(tag.title.clone()),
                ..TaskFilter::default()
            },
            0,
            K_WEB_ROWS,
        )
        .rows;
    let memos = memo_rows(
        backend,
        &MemoFilter {
            tag: Some(tag.title.clone()),
            ..MemoFilter::default()
        },
    );
    let view = DetailView {
        tag,
        tasks: &tasks,
        memos: &memos,
        title,
        banner,
        notice,
    };
    build(&view)
}

/// The detail with `status`.
fn render_detail(
    backend: &dyn WebBackend,
    status: StatusCode,
    tag: &TagChip,
    title: &str,
    banner: Banner<'_>,
    notice: Option<Notice>,
) -> Response {
    let html = with_detail(backend, tag, title, banner, notice, |view| {
        tags_page::detail(view, &readouts(backend))
    });
    page(status, html)
}

fn show(request: &Request<'_>, backend: &dyn WebBackend, key: &str) -> Response {
    let Some(tag) = backend.tag(key) else {
        return not_found();
    };
    render_detail(
        backend,
        StatusCode::OK,
        &tag,
        &tag.title,
        Banner::None,
        notice_of(request),
    )
}

/// The detail after `Changed since`: the current name and stamp, nothing saved.
fn changed_since(backend: &dyn WebBackend, id: TagId) -> Response {
    let Some(tag) = by_id(backend, id) else {
        return gone();
    };
    render_detail(
        backend,
        StatusCode::OK,
        &tag,
        &tag.title,
        Banner::ChangedSince(strings::TAG_CHANGED_SINCE_TEXT),
        None,
    )
}

/// The detail again with why the post was refused (400) or not taken (503); the form keeps what
/// was typed and the stamp it was opened with.
fn refused(
    backend: &dyn WebBackend,
    id: TagId,
    seen: UnixSecs,
    title: &str,
    text: &str,
    status: StatusCode,
) -> Response {
    let Some(tag) = by_id(backend, id) else {
        return gone();
    };
    let shown = TagChip {
        changed: seen,
        ..tag
    };
    render_detail(backend, status, &shown, title, Banner::Error(text), None)
}

fn invalid_text(reason: Invalid) -> String {
    strings::not_saved(&reason)
}

// --- the posts ---------------------------------------------------------------------------------

/// The form of a tag post, the stamp it carries and the tag it is for.
struct Target {
    id: TagId,
    seen: UnixSecs,
    tag: TagChip,
    form: Form,
}

/// A tag that is gone is answered here, as a missing or broken stamp is.
fn target(request: &Request<'_>, backend: &dyn WebBackend, key: &str) -> Result<Target, Response> {
    let form = changing_form(request)?;
    let Some(seen) = stamp_of(form.get(strings::F_CHANGED)) else {
        return Err(rejected(Reject::BadRequest));
    };
    let Some(tag) = backend.tag(key) else {
        return Err(gone());
    };
    Ok(Target {
        id: tag.id,
        seen,
        tag,
        form,
    })
}

/// What the device made of an edit of tag `id`, as a redirect to `saved` or the page again.
fn finish(
    backend: &dyn WebBackend,
    outcome: EditOutcome,
    id: TagId,
    seen: UnixSecs,
    title: &str,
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
            title,
            &invalid_text(reason),
            StatusCode::BAD_REQUEST,
        ),
        EditOutcome::Failed => refused(
            backend,
            id,
            seen,
            title,
            strings::NOT_TAKEN,
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        EditOutcome::Full => refused(
            backend,
            id,
            seen,
            title,
            strings::AGENDA_FULL,
            StatusCode::SERVICE_UNAVAILABLE,
        ),
    }
}

/// `POST /tag/{key}/rename`.
fn rename(request: &Request<'_>, backend: &dyn WebBackend, key: &str) -> Response {
    let Target { id, seen, form, .. } = match target(request, backend, key) {
        Ok(target) => target,
        Err(refusal) => return refusal,
    };
    let title = form.get(strings::F_TITLE).unwrap_or_default().to_string();
    let new_key = normalise::key(&title);
    let problem = if new_key.is_empty() {
        Some(invalid_text(Invalid::TitleEmpty))
    } else {
        backend
            .tags()
            .iter()
            .any(|other| other.id != id && other.key() == new_key)
            .then(|| strings::TAG_NAME_TAKEN_MERGE.to_string())
    };
    if let Some(text) = problem {
        return refused(backend, id, seen, &title, &text, StatusCode::BAD_REQUEST);
    }
    let outcome = backend.edit_tag(TagEdit::Rename {
        id,
        seen,
        title: title.clone(),
    });
    finish(
        backend,
        outcome,
        id,
        seen,
        &title,
        tag_location(&title, Notice::TagRenamed),
    )
}

/// The tags a merge can give the others of `tag` to: every other one.
fn targets(chips: &[TagChip], tag: &TagChip) -> Vec<TagChip> {
    chips
        .iter()
        .filter(|other| other.id != tag.id)
        .cloned()
        .collect()
}

fn render_merge(
    backend: &dyn WebBackend,
    status: StatusCode,
    tag: &TagChip,
    banner: Banner<'_>,
) -> Response {
    let chips = backend.tags();
    let targets = targets(&chips, tag);
    let picks: Vec<&TagChip> = targets.iter().collect();
    page(
        status,
        tags_page::merge(tag, &picks, banner, &readouts(backend)),
    )
}

/// `GET /tag/{key}/merge`: the picker of the target.
fn merge_picker(backend: &dyn WebBackend, key: &str) -> Response {
    match backend.tag(key) {
        Some(tag) => render_merge(backend, StatusCode::OK, &tag, Banner::None),
        None => gone(),
    }
}

/// `POST /tag/{key}/merge` (`into` = the target's number).
fn merge(request: &Request<'_>, backend: &dyn WebBackend, key: &str) -> Response {
    let Target {
        id,
        seen,
        tag,
        form,
    } = match target(request, backend, key) {
        Ok(target) => target,
        Err(refusal) => return refusal,
    };
    let into = form
        .get(strings::F_INTO)
        .and_then(|text| parse_number(text.trim()))
        .and_then(TagId::new);
    let chips = backend.tags();
    let picked = into.and_then(|into| targets(&chips, &tag).into_iter().find(|t| t.id == into));
    let Some(picked) = picked else {
        let shown = TagChip {
            changed: seen,
            ..tag
        };
        let banner = Banner::Error(strings::TAG_PICK_TARGET);
        return render_merge(backend, StatusCode::BAD_REQUEST, &shown, banner);
    };
    let outcome = backend.edit_tag(TagEdit::Merge {
        id,
        seen,
        into: picked.id,
    });
    finish(
        backend,
        outcome,
        id,
        seen,
        &tag.title,
        tag_location(&picked.title, Notice::TagMerged),
    )
}

/// `GET /tag/{key}/delete`: the confirmation.
fn confirm_delete(backend: &dyn WebBackend, key: &str) -> Response {
    match backend.tag(key) {
        Some(tag) => page(
            StatusCode::OK,
            tags_page::confirm_delete(&tag, &readouts(backend)),
        ),
        None => gone(),
    }
}

/// `POST /tag/{key}/delete`: the tag is removed from its memos and tasks.
fn delete(request: &Request<'_>, backend: &dyn WebBackend, key: &str) -> Response {
    let Target { id, seen, tag, .. } = match target(request, backend, key) {
        Ok(target) => target,
        Err(refusal) => return refusal,
    };
    let outcome = backend.edit_tag(TagEdit::Delete { id, seen });
    finish(
        backend,
        outcome,
        id,
        seen,
        &tag.title,
        list_location(Notice::TagDeleted),
    )
}

#[cfg(test)]
mod tests;
