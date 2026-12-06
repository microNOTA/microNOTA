// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The driver of the `tx` thread over scripted conversations and a fake carrier: what each order reports, the host rule,
//! the meter, and a held order.

use std::cell::Cell;
use std::collections::VecDeque;

use crate::connect::conv::{
    Answer, Batcher, Class, Conversation, Failure, Flow, Head, Host, Hosts, Pushed, Refusal,
    RemoteFields, RemoteItem, RemoteRef, Request, Step, Transport, Verb,
};
use crate::connect::phase::{ConnOrder, ConnReply, Put, Puts, ReadAsk};
use crate::connect::run::{
    Carrier, Driver, Fault, Listing, Provider, ReadEnd, Reading, REQUEST_HEAD_BYTES,
};
use crate::connect::tests::caldav;
use crate::connect::{Kind, Problem, ReadCursor, Reason, RemoteList, Secret, Seen, Slot, WireOp};
use crate::ports::Clock;
use crate::time::Millis;
use crate::transcribe::answer::NetKind;

const HOST: &str = "dav.example.net";

fn host(name: &str) -> Host {
    Host::new(name, 443).unwrap()
}

fn request(name: &str) -> Request {
    Request::new(Verb::Get, host(name), "/x").unwrap()
}

/// Answers every request with a status and a body in two pieces, or fails; counts what it was asked.
struct Net {
    status: u16,
    body: &'static [u8],
    fail: Option<NetKind>,
    sent: Vec<String>,
    closed: u32,
    basic: Option<String>,
    bearer: bool,
    opened: Option<u32>,
}

impl Net {
    fn new() -> Net {
        Net {
            status: 207,
            body: b"abcdef",
            fail: None,
            sent: Vec::new(),
            closed: 0,
            basic: None,
            bearer: false,
            opened: Some(41_000),
        }
    }
}

impl Transport for Net {
    fn send(&mut self, request: &Request, answer: &mut dyn Answer) -> Result<(), NetKind> {
        self.sent.push(request.host.name().to_owned());
        if let Some(kind) = self.fail {
            return Err(kind);
        }
        if answer.head(&Head::status(self.status)) == Flow::Stop {
            return Ok(());
        }
        for piece in self.body.chunks(self.body.len().div_ceil(2)) {
            if answer.piece(piece) == Flow::Stop {
                break;
            }
        }
        Ok(())
    }
}

impl Carrier for Net {
    fn set_basic(&mut self, user: &str, _password: &Secret) {
        self.basic = Some(user.to_owned());
    }

    fn set_bearer(&mut self, _token: &Secret) {
        self.bearer = true;
    }

    fn close(&mut self) {
        self.closed += 1;
    }

    fn opened(&mut self) -> Option<u32> {
        self.opened.take()
    }
}

/// Five milliseconds pass at every look.
struct Tick(Cell<u64>);

impl Clock for Tick {
    fn now(&self) -> Millis {
        self.0.set(self.0.get() + 5);
        Millis::new(self.0.get())
    }
}

/// A conversation that replays steps; a `Send` goes out for real and the answer is noted.
struct Script {
    steps: VecDeque<Step>,
    statuses: Vec<u16>,
    failures: Vec<Failure>,
    ends: u32,
    resume: Option<ReadCursor>,
    lists: Vec<RemoteList>,
    listing_fault: Option<Fault>,
    /// Lines handed over after the step numbered by the first of each pair.
    listed: Vec<(usize, Vec<Seen>)>,
    steps_taken: usize,
}

impl Script {
    fn new(steps: Vec<Step>) -> Script {
        Script {
            steps: steps.into(),
            statuses: Vec::new(),
            failures: Vec::new(),
            ends: 0,
            resume: None,
            lists: Vec::new(),
            listing_fault: None,
            listed: Vec::new(),
            steps_taken: 0,
        }
    }
}

impl Answer for Script {
    fn head(&mut self, head: &Head) -> Flow {
        self.statuses.push(head.status);
        Flow::Read
    }

    fn piece(&mut self, _bytes: &[u8]) -> Flow {
        Flow::Read
    }
}

impl Conversation for Script {
    fn step(&mut self) -> Step {
        self.steps_taken += 1;
        self.steps.pop_front().unwrap_or(Step::Done)
    }

    fn end(&mut self) {
        self.ends += 1;
    }

    fn failed(&mut self, failure: Failure) {
        self.failures.push(failure);
        // a request that failed ends the try
        self.steps.clear();
        self.steps
            .push_back(Step::Failed(failure.class(crate::connect::conv::Op::Read)));
    }
}

impl Reading for Script {
    fn resume(&self) -> Option<ReadCursor> {
        self.resume.clone()
    }

    fn take_listed(&mut self) -> Vec<Seen> {
        let taken = self.steps_taken;
        let at = self.listed.iter().position(|(n, _)| *n <= taken);
        at.map(|at| self.listed.remove(at).1).unwrap_or_default()
    }

    fn finished(&mut self) -> ReadEnd {
        ReadEnd {
            cursor: Some(ReadCursor {
                token: Some("t2".to_owned()),
                ..ReadCursor::default()
            }),
            full: true,
            margin: None,
        }
    }
}

impl Listing for Script {
    fn lists(&mut self) -> Result<Vec<RemoteList>, Fault> {
        match self.listing_fault {
            Some(fault) => Err(fault),
            None => Ok(self.lists.clone()),
        }
    }
}

/// Hands out one script per order, once.
#[derive(Default)]
struct Kinds {
    connected: bool,
    push: Option<Script>,
    read: Option<Script>,
    list: Option<Script>,
    revoke: Option<Script>,
    refresh: Option<Fault>,
    entered: Vec<Slot>,
    /// What a renewal after a `401` answers (`None`: the kind has no access token), and how many were made.
    renew: Option<Result<(), Fault>>,
    renewals: u32,
}

impl Kinds {
    fn connected() -> Kinds {
        Kinds {
            connected: true,
            ..Kinds::default()
        }
    }
}

impl Provider for Kinds {
    fn kind(&self, _slot: Slot) -> Option<Kind> {
        self.connected.then_some(Kind::CalDav)
    }

    fn hosts(&self, _slot: Slot) -> Option<Hosts> {
        let settings = caldav();
        self.connected.then(|| Hosts::of(&settings, None).unwrap())
    }

    fn enter(&mut self, slot: Slot, net: &mut dyn Carrier) -> Result<(), Fault> {
        self.entered.push(slot);
        net.set_basic("greg", &Secret::from_text("pw").unwrap());
        Ok(())
    }

    fn refresh(&mut self, _slot: Slot, net: &mut dyn Carrier) -> Result<(), Fault> {
        match self.refresh.take() {
            Some(fault) => Err(fault),
            None => {
                net.set_bearer(&Secret::from_text("token").unwrap());
                Ok(())
            }
        }
    }

    fn renew(&mut self, _slot: Slot, net: &mut dyn Carrier) -> Option<Result<(), Fault>> {
        let answer = self.renew?;
        self.renewals += 1;
        if answer.is_ok() {
            net.set_bearer(&Secret::from_text("new-token").unwrap());
        }
        Some(answer)
    }

    fn push(&mut self, _slot: Slot, _puts: Puts) -> Option<Box<dyn Conversation>> {
        self.push
            .take()
            .map(|s| Box::new(s) as Box<dyn Conversation>)
    }

    fn read(&mut self, _slot: Slot, _ask: &ReadAsk) -> Option<Box<dyn Reading>> {
        self.read.take().map(|s| Box::new(s) as Box<dyn Reading>)
    }

    fn fetch(&mut self, slot: Slot, _hrefs: &[String]) -> Option<Box<dyn Reading>> {
        self.read(
            slot,
            &ReadAsk {
                cursor: None,
                list: None,
                spot: None,
            },
        )
    }

    fn list(&mut self, _slot: Slot) -> Option<Box<dyn Listing>> {
        self.list.take().map(|s| Box::new(s) as Box<dyn Listing>)
    }

    fn revoke(&mut self, _slot: Slot) -> Option<Box<dyn Conversation>> {
        self.revoke
            .take()
            .map(|s| Box::new(s) as Box<dyn Conversation>)
    }
}

struct Rig {
    driver: Driver,
    kinds: Kinds,
    net: Net,
    clock: Tick,
    replies: Vec<ConnReply>,
    held: Cell<bool>,
}

impl Rig {
    fn new(kinds: Kinds) -> Rig {
        Rig {
            driver: Driver::new(),
            kinds,
            net: Net::new(),
            clock: Tick(Cell::new(0)),
            replies: Vec::new(),
            held: Cell::new(false),
        }
    }

    fn order(&mut self, order: &ConnOrder) -> Vec<ConnReply> {
        let mut got = Vec::new();
        let held = || self.held.get();
        self.driver.order(
            order,
            &mut self.kinds,
            &mut self.net,
            &self.clock,
            &held,
            &mut |r| got.push(r),
        );
        self.replies.extend(got.iter().cloned());
        got
    }
}

fn read_order() -> ConnOrder {
    ConnOrder::Read {
        slot: Slot::Cal,
        ask: ReadAsk {
            cursor: None,
            list: None,
            spot: None,
        },
    }
}

fn next() -> ConnOrder {
    ConnOrder::Next { slot: Slot::Cal }
}

fn item(id: &str) -> RemoteItem {
    RemoteItem::new(RemoteRef::new(id, "v1"), RemoteFields::default())
}

fn batch(ids: &[&str]) -> crate::connect::conv::Batch {
    let mut batcher = Batcher::new();
    for id in ids {
        assert!(batcher.push(&item(id)).unwrap().is_none());
    }
    batcher.finish().unwrap()
}

fn puts(keys: &[&str]) -> Puts {
    let rows: Vec<Put> = keys
        .iter()
        .map(|k| Put::Delete {
            id: (*k).to_owned(),
            version: None,
            occ: None,
            href: None,
        })
        .collect();
    Puts::from_slice(&rows).unwrap()
}

fn wire(replies: &[ConnReply]) -> Vec<crate::connect::Wire> {
    replies
        .iter()
        .filter_map(|r| match r {
            ConnReply::Wire(w) => Some(*w),
            _ => None,
        })
        .collect()
}

#[test]
fn a_read_answers_a_batch_at_a_time_and_goes_on_at_next() {
    let mut script = Script::new(vec![
        Step::Send(request(HOST)),
        Step::Items(batch(&["a", "b"])),
        Step::Send(request(HOST)),
        Step::Refused(Refusal {
            id: "z".to_owned(),
            reason: Reason::TooLong,
        }),
        Step::Items(batch(&["c"])),
        Step::Done,
    ]);
    script.resume = Some(ReadCursor {
        page: Some("p2".to_owned()),
        ..ReadCursor::default()
    });
    let mut rig = Rig::new(Kinds {
        read: Some(script),
        ..Kinds::connected()
    });

    let first = rig.order(&read_order());
    assert!(matches!(first[0], ConnReply::Wire(_)), "{first:?}");
    let ConnReply::Items {
        slot,
        batch,
        resume,
    } = &first[1]
    else {
        panic!("{first:?}");
    };
    assert_eq!((*slot, batch.len()), (Slot::Cal, 2));
    assert_eq!(resume.as_ref().and_then(|r| r.page.as_deref()), Some("p2"));
    assert_eq!(first.len(), 2);
    assert!(rig.driver.is_reading());

    let second = rig.order(&next());
    assert!(
        matches!(&second[1], ConnReply::Items { batch, .. } if batch.len() == 1),
        "{second:?}"
    );

    let last = rig.order(&next());
    // nothing was requested since the last report: no Wire, one ReadDone
    assert_eq!(last.len(), 1, "{last:?}");
    let ConnReply::ReadDone {
        cursor,
        full,
        refused,
        ..
    } = &last[0]
    else {
        panic!("{last:?}");
    };
    assert_eq!(cursor.as_ref().and_then(|c| c.token.as_deref()), Some("t2"));
    assert!(*full);
    assert_eq!(refused.len(), 1);
    assert!(!rig.driver.is_reading());
}

#[test]
fn a_request_is_metered_and_a_new_client_reports_its_heap_once() {
    let script = Script::new(vec![
        Step::Send(request(HOST)),
        Step::Items(batch(&["a"])),
        Step::Done,
    ]);
    let mut rig = Rig::new(Kinds {
        read: Some(script),
        ..Kinds::connected()
    });
    let first = rig.order(&read_order());
    let w = wire(&first);
    assert_eq!(w.len(), 1);
    assert_eq!(
        (w[0].op, w[0].status, w[0].items),
        (WireOp::Read, Some(207), 1)
    );
    assert_eq!(w[0].bytes, REQUEST_HEAD_BYTES + 6);
    assert_eq!(w[0].took, Millis::new(5));
    assert_eq!(w[0].heap, Some(41_000));
    assert_eq!(w[0].kind, Kind::CalDav);
    assert_eq!(w[0].class, Class::Ok);
    // the line the log carries holds numbers and words only
    assert_eq!(
        w[0].to_string(),
        "Conn s=1 k=caldav op=read st=207 n=1 b=306 t=0.0s cls=ok"
    );
}

#[test]
fn a_push_runs_to_its_end_and_settles_what_was_confirmed() {
    let pushed = |k: &str| {
        Step::Pushed(Pushed {
            key: k.to_owned(),
            remote: Some(RemoteRef::new(k, "v1")),
            occ: None,
        })
    };
    let script = Script::new(vec![
        Step::Send(request(HOST)),
        pushed("k1"),
        Step::Send(request(HOST)),
        Step::Refused(Refusal {
            id: "k2".to_owned(),
            reason: Reason::Rejected,
        }),
        pushed("k3"),
        Step::Done,
    ]);
    let mut rig = Rig::new(Kinds {
        push: Some(script),
        ..Kinds::connected()
    });
    let got = rig.order(&ConnOrder::Push {
        slot: Slot::Cal,
        puts: puts(&["k1", "k2", "k3"]),
    });
    assert_eq!(got.len(), 2, "{got:?}");
    let w = wire(&got);
    assert_eq!(
        (w[0].op, w[0].items, w[0].class),
        (WireOp::Push, 3, Class::Ok)
    );
    assert_eq!(rig.net.sent.len(), 2);
    let ConnReply::Pushed {
        settle,
        end,
        status,
        ..
    } = &got[1]
    else {
        panic!("{got:?}");
    };
    assert_eq!((settle.confirmed.len(), settle.refused.len()), (2, 1));
    assert_eq!(*end, Class::Ok);
    assert_eq!(*status, Some(207));
}

#[test]
fn a_push_that_stops_keeps_what_was_confirmed_before() {
    let script = Script::new(vec![
        Step::Pushed(Pushed {
            key: "k1".to_owned(),
            remote: None,
            occ: None,
        }),
        Step::Send(request(HOST)),
    ]);
    let mut rig = Rig::new(Kinds {
        push: Some(script),
        ..Kinds::connected()
    });
    rig.net.fail = Some(NetKind::Timeout);
    let got = rig.order(&ConnOrder::Push {
        slot: Slot::Cal,
        puts: puts(&["k1", "k2"]),
    });
    let ConnReply::Pushed { settle, end, .. } = got.last().unwrap() else {
        panic!("{got:?}");
    };
    assert_eq!(settle.confirmed.len(), 1);
    assert_eq!(*end, Class::TRY_AGAIN);
    // a failed request still reports its numbers
    assert_eq!(wire(&got)[0].status, None);
}

#[test]
fn a_failed_read_drops_the_conversation_and_a_repeat_makes_a_new_one() {
    let first = Script::new(vec![Step::Send(request(HOST))]);
    let mut rig = Rig::new(Kinds {
        read: Some(first),
        ..Kinds::connected()
    });
    rig.net.fail = Some(NetKind::Lost);
    let got = rig.order(&read_order());
    assert!(
        matches!(got.last(), Some(ConnReply::Failed { class, status: None, .. }) if *class == Class::TRY_AGAIN),
        "{got:?}"
    );
    assert!(!rig.driver.is_reading());
    // the next Next has no read: a failure to try again, not a hang
    let lost = rig.order(&next());
    assert!(matches!(lost[0], ConnReply::Failed { .. }), "{lost:?}");
    // the repeat of the order asks the provider again
    rig.kinds.read = Some(Script::new(vec![Step::Done]));
    rig.net.fail = None;
    let again = rig.order(&read_order());
    assert!(
        matches!(again.last(), Some(ConnReply::ReadDone { .. })),
        "{again:?}"
    );
}

#[test]
fn a_problem_of_the_conversation_is_reported_as_a_problem() {
    let script = Script::new(vec![Step::Failed(Class::Problem(Problem::Password))]);
    let mut rig = Rig::new(Kinds {
        read: Some(script),
        ..Kinds::connected()
    });
    let got = rig.order(&read_order());
    assert!(
        matches!(
            got.last(),
            Some(ConnReply::Failed {
                class: Class::Problem(Problem::Password),
                ..
            })
        ),
        "{got:?}"
    );
}

#[test]
fn a_conversation_cannot_report_ok_as_a_failure() {
    let script = Script::new(vec![Step::Failed(Class::Ok)]);
    let mut rig = Rig::new(Kinds {
        read: Some(script),
        ..Kinds::connected()
    });
    let got = rig.order(&read_order());
    assert!(
        matches!(got.last(), Some(ConnReply::Failed { class, .. }) if *class == Class::TRY_AGAIN)
    );
}

#[test]
fn a_request_to_another_host_is_never_sent() {
    let script = Script::new(vec![Step::Send(request("evil.example.org"))]);
    let mut rig = Rig::new(Kinds {
        read: Some(script),
        ..Kinds::connected()
    });
    let got = rig.order(&read_order());
    assert!(rig.net.sent.is_empty());
    assert!(
        matches!(
            got.last(),
            Some(ConnReply::Failed {
                class: Class::Problem(Problem::Server),
                ..
            })
        ),
        "{got:?}"
    );
    // no request, no numbers
    assert!(wire(&got).is_empty());
}

#[test]
fn an_order_the_kind_has_no_conversation_for_fails_to_try_again() {
    let mut rig = Rig::new(Kinds::connected());
    for order in [
        read_order(),
        ConnOrder::Push {
            slot: Slot::Cal,
            puts: puts(&["k"]),
        },
        ConnOrder::List { slot: Slot::Cal },
        ConnOrder::Fetch {
            slot: Slot::Cal,
            hrefs: vec!["/a".to_owned()],
        },
    ] {
        let got = rig.order(&order);
        assert!(
            matches!(got.as_slice(), [ConnReply::Failed { class, .. }] if *class == Class::TRY_AGAIN),
            "{order:?}: {got:?}"
        );
    }
}

#[test]
fn a_row_that_is_not_connected_makes_no_request() {
    let mut rig = Rig::new(Kinds::default());
    let got = rig.order(&read_order());
    assert!(
        matches!(got.as_slice(), [ConnReply::Failed { .. }]),
        "{got:?}"
    );
    assert!(rig.net.sent.is_empty());
}

#[test]
fn close_drops_the_read_and_the_connection() {
    let script = Script::new(vec![Step::Items(batch(&["a"])), Step::Done]);
    let mut rig = Rig::new(Kinds {
        read: Some(script),
        ..Kinds::connected()
    });
    rig.order(&read_order());
    assert!(rig.driver.is_reading());
    let got = rig.order(&ConnOrder::Close { slot: Slot::Cal });
    assert!(matches!(got.as_slice(), [ConnReply::Closed(Slot::Cal)]));
    assert!(!rig.driver.is_reading());
    assert_eq!(rig.net.closed, 1);
}

#[test]
fn the_credentials_are_set_when_the_slot_changes_not_at_every_order() {
    let mut rig = Rig::new(Kinds::connected());
    rig.order(&read_order());
    rig.order(&read_order());
    assert_eq!(rig.kinds.entered, vec![Slot::Cal]);
    assert_eq!(rig.net.basic.as_deref(), Some("greg"));
    rig.order(&ConnOrder::Refresh { slot: Slot::Task });
    assert_eq!(rig.kinds.entered, vec![Slot::Cal, Slot::Task]);
    // after a close the same slot is entered again
    rig.order(&ConnOrder::Close { slot: Slot::Task });
    rig.order(&ConnOrder::Refresh { slot: Slot::Task });
    assert_eq!(rig.kinds.entered.len(), 3);
}

#[test]
fn a_refresh_reports_ok_or_the_fault() {
    let mut rig = Rig::new(Kinds::connected());
    let ok = rig.order(&ConnOrder::Refresh { slot: Slot::Cal });
    assert!(
        matches!(ok.as_slice(), [ConnReply::Refreshed(Slot::Cal)]),
        "{ok:?}"
    );
    assert!(rig.net.bearer);

    rig.kinds.refresh = Some(Fault {
        class: Class::Problem(Problem::Revoked),
        status: Some(400),
    });
    let bad = rig.order(&ConnOrder::Refresh { slot: Slot::Cal });
    assert!(
        matches!(
            bad.as_slice(),
            [ConnReply::Failed {
                class: Class::Problem(Problem::Revoked),
                status: Some(400),
                ..
            }]
        ),
        "{bad:?}"
    );
}

#[test]
fn a_list_answers_the_accounts_lists() {
    let mut script = Script::new(vec![Step::Send(request(HOST)), Step::Done]);
    script.lists = vec![RemoteList {
        id: "/c/".to_owned(),
        name: "Home".to_owned(),
        changed: None,
    }];
    let mut rig = Rig::new(Kinds {
        list: Some(script),
        ..Kinds::connected()
    });
    let got = rig.order(&ConnOrder::List { slot: Slot::Cal });
    assert!(
        matches!(&got[1], ConnReply::Lists { lists, .. } if lists.len() == 1),
        "{got:?}"
    );
}

#[test]
fn a_revoke_is_reported_as_tried_whatever_the_provider_said() {
    let mut rig = Rig::new(Kinds {
        revoke: Some(Script::new(vec![Step::Send(request(HOST)), Step::Done])),
        ..Kinds::connected()
    });
    let got = rig.order(&ConnOrder::Revoke { slot: Slot::Cal });
    assert!(
        matches!(got.last(), Some(ConnReply::Revoked(Slot::Cal))),
        "{got:?}"
    );

    rig.net.fail = Some(NetKind::Dns);
    rig.kinds.revoke = Some(Script::new(vec![Step::Send(request(HOST)), Step::Done]));
    let lost = rig.order(&ConnOrder::Revoke { slot: Slot::Cal });
    assert!(
        matches!(lost.last(), Some(ConnReply::Revoked(Slot::Cal))),
        "{lost:?}"
    );
    // a stand-in without a revoke says the same
    let mut none = Rig::new(Kinds::connected());
    let got = none.order(&ConnOrder::Revoke { slot: Slot::Cal });
    assert!(matches!(got.last(), Some(ConnReply::Revoked(_))), "{got:?}");
}

#[test]
fn an_order_held_back_says_nothing_and_sends_nothing() {
    let script = Script::new(vec![Step::Send(request(HOST)), Step::Items(batch(&["a"]))]);
    let mut rig = Rig::new(Kinds {
        read: Some(script),
        ..Kinds::connected()
    });
    rig.held.set(true);
    let got = rig.order(&read_order());
    assert!(got.is_empty(), "{got:?}");
    assert!(rig.net.sent.is_empty());
    assert!(!rig.driver.is_reading());
}

#[test]
fn not_run_answers_what_the_phase_expects() {
    for slot in Slot::ALL {
        assert!(matches!(ConnOrder::Close { slot }.not_run(), ConnReply::Closed(s) if s == slot));
        assert!(matches!(ConnOrder::Revoke { slot }.not_run(), ConnReply::Revoked(s) if s == slot));
        assert!(matches!(
            ConnOrder::List { slot }.not_run(),
            ConnReply::Failed { .. }
        ));
    }
}

#[test]
fn no_debug_of_an_order_or_a_reply_prints_a_word_of_the_account() {
    let order = ConnOrder::Fetch {
        slot: Slot::Cal,
        hrefs: vec!["/cal/secret-meeting.ics".to_owned()],
    };
    assert_eq!(format!("{order:?}"), "Fetch(1, 1 hrefs)");
    let reply = ConnReply::Lists {
        slot: Slot::Task,
        lists: vec![RemoteList {
            id: "x".to_owned(),
            name: "Therapy".to_owned(),
            changed: None,
        }],
    };
    assert_eq!(format!("{reply:?}"), "Lists(2, 1 lists)");
}

#[test]
fn the_lines_a_step_listed_go_first_and_the_batch_waits_for_next() {
    let mut script = Script::new(vec![
        Step::Send(request(HOST)),
        Step::Items(batch(&["a"])),
        Step::Items(batch(&["b"])),
        Step::Done,
    ]);
    script.listed = vec![(
        2,
        vec![Seen {
            href: "/c/a.ics".to_owned(),
            etag: "e1".to_owned(),
        }],
    )];
    let mut rig = Rig::new(Kinds {
        read: Some(script),
        ..Kinds::connected()
    });
    let first = rig.order(&read_order());
    assert!(matches!(first[0], ConnReply::Wire(_)), "{first:?}");
    assert!(
        matches!(&first[1], ConnReply::Listed { lines, .. } if lines.len() == 1),
        "{first:?}"
    );
    assert_eq!(first.len(), 2, "the batch is held back");
    let second = rig.order(&next());
    assert!(
        matches!(&second[..], [ConnReply::Items { batch, .. }] if batch.len() == 1),
        "{second:?}"
    );
    let third = rig.order(&next());
    assert!(matches!(&third[..], [ConnReply::Items { .. }]), "{third:?}");
    let last = rig.order(&next());
    assert!(
        matches!(&last[..], [ConnReply::ReadDone { .. }]),
        "{last:?}"
    );
}

#[test]
fn a_listing_that_fails_reports_the_fault() {
    let mut script = Script::new(vec![Step::Done]);
    script.listing_fault = Some(Fault::problem(Problem::Password));
    let mut rig = Rig::new(Kinds {
        list: Some(script),
        ..Kinds::connected()
    });
    let got = rig.order(&ConnOrder::List { slot: Slot::Cal });
    assert!(
        matches!(
            got.last(),
            Some(ConnReply::Failed {
                class: Class::Problem(Problem::Password),
                ..
            })
        ),
        "{got:?}"
    );
}

/// A conversation whose one request the API answers with `401`: the table makes it the problem *revoked*.
fn refused_read() -> Script {
    Script::new(vec![
        Step::Send(request(HOST)),
        Step::Failed(Class::Problem(Problem::Revoked)),
    ])
}

#[test]
fn a_401_is_answered_with_a_new_access_token_and_the_order_is_tried_again() {
    let mut rig = Rig::new(Kinds {
        read: Some(refused_read()),
        renew: Some(Ok(())),
        ..Kinds::connected()
    });
    rig.net.status = 401;
    let got = rig.order(&read_order());
    assert_eq!(rig.kinds.renewals, 1);
    let ops: Vec<WireOp> = wire(&got).iter().map(|w| w.op).collect();
    assert_eq!(
        ops,
        [WireOp::Read],
        "the fake's renewal sends nothing: {got:?}"
    );
    assert!(
        matches!(got.last(), Some(ConnReply::Failed { class, status: Some(401), .. }) if *class == Class::TRY_AGAIN),
        "{got:?}"
    );
    assert!(rig.net.bearer, "the carrier holds the new token");
}

#[test]
fn a_second_401_before_any_answer_is_the_problem_revoked() {
    let mut rig = Rig::new(Kinds {
        read: Some(refused_read()),
        renew: Some(Ok(())),
        ..Kinds::connected()
    });
    rig.net.status = 401;
    rig.order(&read_order());
    rig.kinds.read = Some(refused_read());
    let got = rig.order(&read_order());
    assert_eq!(rig.kinds.renewals, 1, "no second renewal");
    assert!(
        matches!(got.last(), Some(ConnReply::Failed { class, status: Some(401), .. }) if *class == Class::Problem(Problem::Revoked)),
        "{got:?}"
    );
}

#[test]
fn an_answer_that_is_not_a_401_makes_the_next_one_renewable_again() {
    let mut rig = Rig::new(Kinds {
        read: Some(refused_read()),
        renew: Some(Ok(())),
        ..Kinds::connected()
    });
    rig.net.status = 401;
    rig.order(&read_order());
    rig.net.status = 207;
    rig.kinds.read = Some(Script::new(vec![Step::Send(request(HOST)), Step::Done]));
    rig.order(&read_order());
    rig.net.status = 401;
    rig.kinds.read = Some(refused_read());
    let got = rig.order(&read_order());
    assert_eq!(rig.kinds.renewals, 2, "{got:?}");
    assert!(
        matches!(got.last(), Some(ConnReply::Failed { class, .. }) if *class == Class::TRY_AGAIN),
        "{got:?}"
    );
}

#[test]
fn a_renewal_the_provider_refuses_is_the_failure_of_the_order() {
    for (fault, class) in [
        (
            Fault::problem(Problem::Revoked),
            Class::Problem(Problem::Revoked),
        ),
        (Fault::TRY_AGAIN, Class::TRY_AGAIN),
    ] {
        let mut rig = Rig::new(Kinds {
            read: Some(refused_read()),
            renew: Some(Err(fault)),
            ..Kinds::connected()
        });
        rig.net.status = 401;
        let got = rig.order(&read_order());
        assert!(
            matches!(got.last(), Some(ConnReply::Failed { class: c, .. }) if *c == class),
            "{got:?}"
        );
    }
}

#[test]
fn a_401_in_a_push_keeps_what_was_confirmed_and_asks_for_the_next_try() {
    let confirmed = Step::Pushed(Pushed {
        key: "k1".to_owned(),
        remote: None,
        occ: None,
    });
    let script = Script::new(vec![
        Step::Send(request(HOST)),
        confirmed,
        Step::Send(request(HOST)),
        Step::Failed(Class::Problem(Problem::Revoked)),
    ]);
    let mut rig = Rig::new(Kinds {
        push: Some(script),
        renew: Some(Ok(())),
        ..Kinds::connected()
    });
    rig.net.status = 401;
    let got = rig.order(&ConnOrder::Push {
        slot: Slot::Cal,
        puts: puts(&["k1", "k2"]),
    });
    let Some(ConnReply::Pushed {
        settle,
        end,
        status,
        ..
    }) = got.last()
    else {
        panic!("{got:?}");
    };
    assert_eq!(settle.confirmed.len(), 1);
    assert_eq!((*end, *status), (Class::TRY_AGAIN, Some(401)));
    assert_eq!(rig.kinds.renewals, 1);
}

#[test]
fn a_kind_without_an_access_token_keeps_its_401() {
    let mut rig = Rig::new(Kinds {
        read: Some(refused_read()),
        ..Kinds::connected()
    });
    rig.net.status = 401;
    let got = rig.order(&read_order());
    assert!(
        matches!(got.last(), Some(ConnReply::Failed { class, .. }) if *class == Class::Problem(Problem::Revoked)),
        "{got:?}"
    );
}
