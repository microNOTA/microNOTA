// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reading the follow-up's and the answer's verdicts against the candidates that were offered.
//!
//! The model names a candidate by its position in a numbered list, never by an id; [`Offers`] keeps
//! the items behind the numbers. Each change resolves to one [`Verdict`]: *apply* (one or more
//! candidates, and the answer says the match is clear), *ask* (several possible: the model's own
//! question text, the candidates kept) or *not found* (no possible candidate: nothing changes and the
//! memo notes it). A reply that contradicts itself is [`Inconsistent`], never read as a guess;
//! [`settle`] is what is left of it when the rounds are used up (a question).
//!
//! **Several numbers**: a clear follow-up entry with several
//! `matches` is applied to all of them without a question only for a change marked `all` whose
//! candidates are the same item twice ([`same_item`]); any other clear several is a question, so a
//! model that is too eager costs a question, never a wrong change. An answer to a question may name
//! several ("both"): the speaker has chosen, no further check.
//!
//! The model's words (the question texts) never reach a `Debug` print.
//!
//! A question the model was asked for always carries the model's text. The one exception is the
//! device's own question when the rounds are used up: it is stored with an
//! empty text and every screen, the page and the answer request show [`DEVICE_QUESTION`].
//!
//! `Verdict::Apply(Vec<ItemRef>)`, `AnswerVerdict::Resolve.items` and `ChangeItem.all` carry the
//! several items; the follow-up line says `· all` for such a change.

use std::fmt;

use crate::agenda::model::ItemRef;
use crate::date::{CivilDate, Clock};
use crate::normalise;
use crate::organise::answer::check::ChangeItem;
use crate::organise::request::{Candidate, CandidateSet};
use crate::organise::schema::{AnswerRound, ChangeMatch, FollowUp, Resolution};
use crate::params::{K_TEXT_MAX, P_EDIT_CANDIDATES};

/// The device's own question when `P_ORG_ROUNDS` are used up and a change is still unresolved
/// : English only, as the whole device; the stored text stays empty, so a
/// later wording needs no migration. Shown by the screens (`strings::question_fallback`), the page
/// and the answer request; a question the model was asked for never falls back to it.
pub const DEVICE_QUESTION: &str = "Which one did you mean?";

/// One task or event offered to the model: what it sees and the item behind it.
#[derive(Clone, PartialEq, Eq)]
pub struct Offer {
    pub item: ItemRef,
    pub shown: Candidate,
}

impl fmt::Debug for Offer {
    /// The title is the user's data: the item only.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Offer({:?})", self.item)
    }
}

/// The four candidate lists, nearest date first as `agenda::change::candidates` makes them. A list
/// is cut to `P_EDIT_CANDIDATES`, so the numbers the request shows and the numbers read back agree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Offers {
    pub open_tasks: Vec<Offer>,
    pub done_tasks: Vec<Offer>,
    pub events: Vec<Offer>,
    /// Open tasks and events together, for a delete.
    pub items: Vec<Offer>,
}

impl Offers {
    pub fn of(&self, set: CandidateSet) -> &[Offer] {
        let all = match set {
            CandidateSet::OpenTasks => &self.open_tasks,
            CandidateSet::DoneTasks => &self.done_tasks,
            CandidateSet::Events => &self.events,
            CandidateSet::Items => &self.items,
        };
        &all[..all.len().min(P_EDIT_CANDIDATES)]
    }

    /// What the model is shown, per list.
    pub(crate) fn shown(&self, set: CandidateSet) -> Vec<Candidate> {
        self.of(set).iter().map(|o| o.shown.clone()).collect()
    }
}

/// What one change came to.
#[derive(Clone, PartialEq, Eq)]
pub enum Verdict {
    /// One clear match, or several for a change marked `all` (the same item twice): apply the change
    /// to each as it is then, as one recorded change. Never empty.
    Apply(Vec<ItemRef>),
    /// Several could be meant: a question holding the change. `text` is the model's, in
    /// the memo's language; it is empty when the rounds were used up or the model named several
    /// candidates it should not have, and the device words it.
    Ask {
        text: String,
        candidates: Vec<ItemRef>,
    },
    /// No candidate fits: nothing is changed, the memo's result says so.
    NotFound,
}

impl fmt::Debug for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Verdict::Apply(items) => write!(f, "Apply({items:?})"),
            Verdict::Ask { candidates, .. } => write!(f, "Ask(<{} candidates>)", candidates.len()),
            Verdict::NotFound => f.write_str("NotFound"),
        }
    }
}

/// The verdict on `Checked::changes[change]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub change: usize,
    pub verdict: Verdict,
}

/// How an answer settled its question.
#[derive(Clone, PartialEq, Eq)]
pub enum AnswerVerdict {
    /// The question is settled. A pending change names its items (one, or several for "both"; empty
    /// for a series or a reminder); the date and the time are what the answer gave, as written and
    /// parsed (a change keeps its own where the answer gave none).
    Resolve {
        items: Vec<ItemRef>,
        new_date: Option<CivilDate>,
        new_time: Option<Clock>,
    },
    /// "Never mind": the pending change is discarded.
    Drop,
    /// Still unclear: this question takes the place of the one answered.
    Unclear { text: String },
}

impl fmt::Debug for AnswerVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AnswerVerdict::Resolve { items, .. } => write!(f, "Resolve({items:?})"),
            AnswerVerdict::Drop => f.write_str("Drop"),
            AnswerVerdict::Unclear { .. } => f.write_str("Unclear(<question>)"),
        }
    }
}

/// The reply contradicts itself or lacks what its verdict needs: it is not used (`clear` with no
/// match, a number outside the list, a question without its text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inconsistent;

/// The verdict on every change of the memo, in order. A change is judged on its own entry: the one
/// with its index, exactly once.
pub fn follow_up(
    changes: &[ChangeItem],
    offers: &Offers,
    reply: &FollowUp,
) -> Vec<Result<Verdict, Inconsistent>> {
    changes
        .iter()
        .enumerate()
        .map(|(index, change)| {
            let list = offers.of(CandidateSet::of(change.kind));
            let mut entries = entries_of(reply, index);
            match (entries.next(), entries.next()) {
                (Some(entry), None) => judge(list, entry, change.all),
                _ => Err(Inconsistent),
            }
        })
        .collect()
}

/// Like [`follow_up`] for the last round: what cannot be read becomes a question without text (the
/// device's own, [`DEVICE_QUESTION`]) and with the candidates the reply named validly, never a
/// guess.
pub fn settle(changes: &[ChangeItem], offers: &Offers, reply: &FollowUp) -> Vec<Verdict> {
    follow_up(changes, offers, reply)
        .into_iter()
        .zip(changes)
        .enumerate()
        .map(|(index, (verdict, change))| {
            verdict.unwrap_or_else(|Inconsistent| {
                let list = offers.of(CandidateSet::of(change.kind));
                Verdict::Ask {
                    text: String::new(),
                    candidates: salvage(list, entries_of(reply, index).next()),
                }
            })
        })
        .collect()
}

/// The verdict on an answer to a question. `change` is the candidate list when the question holds a
/// change (its `matches` must then name at least one, several for "both"), `None` for a series or a
/// reminder, which need a date or a time instead.
pub fn answer_round(
    change: Option<&[Offer]>,
    reply: &AnswerRound,
) -> Result<AnswerVerdict, Inconsistent> {
    match reply.resolution {
        Resolution::Drop => Ok(AnswerVerdict::Drop),
        Resolution::Unclear => Ok(AnswerVerdict::Unclear {
            text: clean(reply.question.as_deref()).ok_or(Inconsistent)?,
        }),
        Resolution::Resolve => {
            let new_date = reply.new_date.as_deref().and_then(CivilDate::parse);
            let new_time = reply.new_time.as_deref().and_then(Clock::parse);
            let items = match change {
                Some(list) => match pick_all(list, &reply.matches)? {
                    chosen if chosen.is_empty() => return Err(Inconsistent),
                    chosen => chosen.iter().map(|o| o.item).collect(),
                },
                None if new_date.is_none() && new_time.is_none() => return Err(Inconsistent),
                None => Vec::new(),
            };
            Ok(AnswerVerdict::Resolve {
                items,
                new_date,
                new_time,
            })
        }
    }
}

fn entries_of(reply: &FollowUp, index: usize) -> impl Iterator<Item = &ChangeMatch> {
    reply
        .changes
        .iter()
        .filter(move |m| usize::try_from(m.change).is_ok_and(|n| n == index))
}

fn judge(list: &[Offer], entry: &ChangeMatch, all: bool) -> Result<Verdict, Inconsistent> {
    let matched = pick_all(list, &entry.matches)?;
    let possible = pick_all(list, &entry.possible)?;
    if entry.clear {
        if matched.is_empty() || possible.iter().any(|p| !has(&matched, p.item)) {
            return Err(Inconsistent);
        }
        let items: Vec<ItemRef> = matched.iter().map(|o| o.item).collect();
        if matched.len() == 1 || (all && same_item(&matched)) {
            return Ok(Verdict::Apply(items));
        }
        // Several, but the speaker did not say all of them or they are different items: ask. The
        // model may have no question to give (it was told it was sure), then the device words it.
        return Ok(Verdict::Ask {
            text: clean(entry.question.as_deref()).unwrap_or_default(),
            candidates: items,
        });
    }
    let mut asked: Vec<ItemRef> = possible.iter().map(|o| o.item).collect();
    for (at, offer) in matched
        .iter()
        .filter(|offer| !has(&possible, offer.item))
        .enumerate()
    {
        asked.insert(at, offer.item);
    }
    if asked.is_empty() {
        return Ok(Verdict::NotFound);
    }
    Ok(Verdict::Ask {
        text: clean(entry.question.as_deref()).ok_or(Inconsistent)?,
        candidates: asked,
    })
}

/// Whether the offers are one item listed more than once: the same name by
/// `normalise::key` and the same date (a task: or none; an event: and the same time), and the same
/// kind. Two different things with one name on different days are not.
pub fn same_item(offers: &[&Offer]) -> bool {
    let Some((first, rest)) = offers.split_first() else {
        return false;
    };
    let key = normalise::key(&first.shown.title);
    rest.iter().all(|other| {
        let (a, b) = (&first.shown, &other.shown);
        a.event == b.event
            && normalise::key(&b.title) == key
            && a.date == b.date
            && (!a.event || a.clock == b.clock)
    })
}

/// The candidates an unreadable entry still named validly.
fn salvage(list: &[Offer], entry: Option<&ChangeMatch>) -> Vec<ItemRef> {
    let mut items = Vec::new();
    let Some(entry) = entry else { return items };
    for item in entry
        .matches
        .iter()
        .chain(&entry.possible)
        .filter_map(|n| pick(list, *n))
    {
        if !items.contains(&item) {
            items.push(item);
        }
    }
    items
}

/// The offers at these 1-based positions, each once, in the order named; a number outside the list
/// is [`Inconsistent`].
fn pick_all<'a>(list: &'a [Offer], numbers: &[i64]) -> Result<Vec<&'a Offer>, Inconsistent> {
    let mut chosen: Vec<&Offer> = Vec::new();
    for number in numbers {
        let offer = offer_at(list, *number).ok_or(Inconsistent)?;
        if !has(&chosen, offer.item) {
            chosen.push(offer);
        }
    }
    Ok(chosen)
}

fn has(offers: &[&Offer], item: ItemRef) -> bool {
    offers.iter().any(|o| o.item == item)
}

fn offer_at(list: &[Offer], number: i64) -> Option<&Offer> {
    let index = usize::try_from(number).ok()?.checked_sub(1)?;
    list.get(index)
}

/// The item at a 1-based position of the list shown.
fn pick(list: &[Offer], number: i64) -> Option<ItemRef> {
    offer_at(list, number).map(|offer| offer.item)
}

/// One line of the model's question, cut to `K_TEXT_MAX`; none when it is missing or empty.
fn clean(text: Option<&str>) -> Option<String> {
    let flat: String = text?
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flat = flat.trim();
    let cut: String = flat.chars().take(K_TEXT_MAX).collect();
    let cut = cut.trim_end();
    (!cut.is_empty()).then(|| cut.to_string())
}
