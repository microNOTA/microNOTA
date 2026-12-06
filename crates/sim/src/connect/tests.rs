// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the generic other side: what it holds, what a push does, every class, the three ways a connection breaks, and the
//! record.

use nota_core::connect::conv::{Class, Conversation, Failure, RemoteFields, RemoteItem, Step};
use nota_core::connect::{Problem, Reason};
use nota_core::params::{K_CONN_BATCH, K_CONN_ITEM_MAX, P_CONN_TIMEOUT};
use nota_core::transcribe::answer::NetKind;
use nota_core::{Millis, UnixSecs};

use super::{Call, FakeRemote, Order, Put, Said};

fn titled(title: &str) -> RemoteFields {
    RemoteFields {
        title: title.to_owned(),
        ..RemoteFields::default()
    }
}

fn create(key: &str, title: &str) -> Put {
    Put::Create {
        key: key.to_owned(),
        fields: titled(title),
    }
}

fn update(id: &str, version: Option<&str>, title: &str) -> Put {
    Put::Update {
        id: id.to_owned(),
        version: version.map(str::to_owned),
        occ: None,
        href: None,
        fields: titled(title),
    }
}

fn delete(id: &str, version: Option<&str>) -> Put {
    Put::Delete {
        id: id.to_owned(),
        version: version.map(str::to_owned),
        occ: None,
        href: None,
    }
}

fn at() -> Millis {
    Millis::new(1_000)
}

fn read(remote: &mut FakeRemote, cursor: Option<&str>) -> super::Settled {
    remote.serve(at(), &Order::read(cursor)).settle()
}

fn push(remote: &mut FakeRemote, puts: Vec<Put>) -> super::Settled {
    remote.serve(at(), &Order::Push(puts)).settle()
}

fn titles(items: &[RemoteItem]) -> Vec<&str> {
    items.iter().map(|i| i.fields.title.as_str()).collect()
}

// ---- reads ----------------------------------------------------------------------------------------------------------

#[test]
fn a_full_read_lists_the_live_items_with_versions_and_change_times() {
    let mut remote = FakeRemote::new();
    remote.set_utc(UnixSecs::new(5_000));
    let a = remote.add(titled("a"));
    remote.set_utc(UnixSecs::new(6_000));
    let b = remote.add(titled("b"));
    remote.remove(&a.id);

    let got = read(&mut remote, None);
    assert_eq!(titles(&got.items), ["b"]);
    assert_ne!(a.version, b.version);
    assert_eq!(got.items[0].link, b);
    assert_eq!(got.items[0].modified, Some(UnixSecs::new(6_000)));
    assert!(got.full && got.failed.is_none());
    assert_eq!(got.cursor.as_deref(), Some(remote.cursor().as_str()));
    assert_eq!(got.after, Millis::new(400));
}

#[test]
fn a_read_with_a_cursor_lists_what_changed_after_it_and_deletes_have_no_time() {
    let mut remote = FakeRemote::new();
    let a = remote.add(titled("a"));
    let b = remote.add(titled("b"));
    let first = read(&mut remote, None);
    let cursor = first.cursor.unwrap();

    remote.set_utc(UnixSecs::new(9_000));
    let a2 = remote.edit(&a.id, |f| f.title = "a2".into()).unwrap();
    remote.remove(&b.id);
    let got = read(&mut remote, Some(&cursor));

    assert!(!got.full);
    assert_eq!(got.items.len(), 2);
    assert_eq!(got.items[0].link, a2);
    assert_eq!(got.items[0].modified, Some(UnixSecs::new(9_000)));
    assert!(got.items[1].deleted);
    assert_eq!(got.items[1].link.id, b.id);
    assert_eq!(got.items[1].modified, None);
    assert!(got.items[1].fields.title.is_empty());

    let again = read(&mut remote, got.cursor.as_deref());
    assert!(again.items.is_empty() && again.failed.is_none());
}

#[test]
fn a_delete_carries_a_time_when_the_other_side_gives_one() {
    let mut remote = FakeRemote::new();
    remote.delete_times = true;
    remote.set_utc(UnixSecs::new(7_000));
    let a = remote.add(titled("a"));
    let cursor = read(&mut remote, None).cursor.unwrap();
    remote.set_utc(UnixSecs::new(8_000));
    remote.remove(&a.id);
    let got = read(&mut remote, Some(&cursor));
    assert_eq!(got.items[0].modified, Some(UnixSecs::new(8_000)));
}

#[test]
fn an_untimed_other_side_gives_no_change_times_and_hrefs_follow_the_flag() {
    let mut remote = FakeRemote::new();
    remote.timed = false;
    remote.hrefs = true;
    let a = remote.add(titled("a"));
    assert_eq!(
        a.href.as_deref(),
        Some(format!("/cal/{}.ics", a.id).as_str())
    );
    assert_eq!(read(&mut remote, None).items[0].modified, None);
}

#[test]
fn items_come_in_batches_of_the_limit_in_the_order_they_changed() {
    let mut remote = FakeRemote::new();
    for n in 0..(2 * K_CONN_BATCH + 5) {
        remote.add(titled(&format!("t{n}")));
    }
    let got = read(&mut remote, None);
    assert_eq!(got.batches, [K_CONN_BATCH, K_CONN_BATCH, 5]);
    assert_eq!(got.items[0].fields.title, "t0");
    assert_eq!(got.items[44].fields.title, "t44");
}

#[test]
fn a_read_can_be_for_one_list() {
    let mut remote = FakeRemote::new();
    let mut work = titled("w");
    work.list = Some("L1".into());
    let mut home = titled("h");
    home.list = Some("L2".into());
    remote.add(work);
    remote.add(home);
    let order = Order::Read {
        cursor: None,
        list: Some("L2".into()),
    };
    assert_eq!(titles(&remote.serve(at(), &order).settle().items), ["h"]);
}

#[test]
fn a_forgotten_cursor_makes_the_next_cursor_read_a_full_one() {
    let mut remote = FakeRemote::new();
    remote.add(titled("a"));
    let cursor = read(&mut remote, None).cursor.unwrap();
    remote.expire_cursors();
    let got = read(&mut remote, Some(&cursor));
    assert!(got.full);
    assert_eq!(titles(&got.items), ["a"]);
    assert!(!read(&mut remote, Some(&cursor)).full);
}

#[test]
fn an_item_over_the_limit_is_refused_and_the_read_goes_on() {
    let mut remote = FakeRemote::new();
    remote.add(titled("fine"));
    remote.add(titled(&"x".repeat(K_CONN_ITEM_MAX + 1)));
    remote.add(titled("also fine"));
    let got = read(&mut remote, None);
    assert_eq!(titles(&got.items), ["fine", "also fine"]);
    assert_eq!(got.refused.len(), 1);
    assert_eq!(got.refused[0].reason, Reason::TooLong);
    assert!(got.failed.is_none());
}

#[test]
fn the_keys_of_the_devices_creates_come_back_on_the_items() {
    let mut remote = FakeRemote::new();
    remote.add_keyed("k-1", titled("mine"));
    remote.add(titled("theirs"));
    let got = read(&mut remote, None);
    assert_eq!(got.items[0].key.as_deref(), Some("k-1"));
    assert_eq!(got.items[1].key, None);
}

// ---- pushes ---------------------------------------------------------------------------------------------------------

#[test]
fn a_create_gives_the_item_its_key_and_a_link() {
    let mut remote = FakeRemote::new();
    let got = push(&mut remote, vec![create("k-1", "new")]);
    assert_eq!(got.pushed.len(), 1);
    assert_eq!(got.pushed[0].key, "k-1");
    let link = got.pushed[0].remote.clone().unwrap();
    assert_eq!(remote.item(&link.id).unwrap().link, link);
    assert_eq!(remote.id_of_key("k-1"), Some(link.id.as_str()));
    assert_eq!(remote.live(), 1);
}

#[test]
fn a_create_whose_key_is_there_is_a_conflict_and_changes_nothing() {
    let mut remote = FakeRemote::new();
    remote.add_keyed("k-1", titled("there"));
    let got = push(&mut remote, vec![create("k-1", "again")]);
    assert!(got.pushed.is_empty());
    assert_eq!(got.refused[0].id, "k-1");
    assert_eq!(got.refused[0].reason, Reason::Conflict);
    assert_eq!(remote.live(), 1);
    assert!(remote.applied().is_empty());
}

#[test]
fn an_update_needs_the_current_version_unless_it_names_none() {
    let mut remote = FakeRemote::new();
    let a = remote.add(titled("a"));
    let stale = remote.edit(&a.id, |f| f.title = "theirs".into()).unwrap();

    let got = push(&mut remote, vec![update(&a.id, Some(&a.version), "mine")]);
    assert_eq!(got.refused[0].reason, Reason::Conflict);
    assert_eq!(remote.fields(&a.id).unwrap().title, "theirs");

    let got = push(
        &mut remote,
        vec![update(&a.id, Some(&stale.version), "mine")],
    );
    let now = got.pushed[0].remote.clone().unwrap();
    assert_ne!(now.version, stale.version);
    assert_eq!(remote.fields(&a.id).unwrap().title, "mine");

    push(&mut remote, vec![update(&a.id, None, "unconditional")]);
    assert_eq!(remote.fields(&a.id).unwrap().title, "unconditional");
}

#[test]
fn an_update_of_what_the_other_side_deleted_is_a_conflict() {
    let mut remote = FakeRemote::new();
    let a = remote.add(titled("a"));
    remote.remove(&a.id);
    let got = push(&mut remote, vec![update(&a.id, None, "mine")]);
    assert_eq!(got.refused[0].reason, Reason::Conflict);
    assert_eq!(remote.live(), 0);
}

#[test]
fn a_delete_is_done_when_the_item_is_not_there_and_a_conflict_on_a_stale_version() {
    let mut remote = FakeRemote::new();
    let a = remote.add(titled("a"));
    let b = remote.add(titled("b"));
    remote.edit(&b.id, |f| f.title = "b2".into());

    let got = push(
        &mut remote,
        vec![delete(&b.id, Some(&b.version)), delete("nobody", None)],
    );
    assert_eq!(got.refused[0].id, b.id);
    assert_eq!(got.pushed.len(), 1);
    assert_eq!(got.pushed[0].remote, None);
    assert_eq!(remote.live(), 2);
    assert_eq!(remote.applied().len(), 0);

    let got = push(&mut remote, vec![delete(&a.id, Some(&a.version))]);
    assert_eq!(got.pushed[0].key, a.id);
    assert_eq!(remote.ids(), [b.id.as_str()]);
    assert_eq!(remote.applied().len(), 1);
}

#[test]
fn a_put_over_the_servers_limit_is_too_long_and_a_rejected_one_is_refused_once() {
    let mut remote = FakeRemote::new();
    remote.item_max = 10;
    let got = push(&mut remote, vec![create("k-1", "far too long a title")]);
    assert_eq!(got.refused[0].reason, Reason::TooLong);

    remote.item_max = 1_000;
    remote.reject("k-2", Reason::Rejected);
    let got = push(&mut remote, vec![create("k-2", "x"), create("k-3", "y")]);
    assert_eq!(got.refused[0].reason, Reason::Rejected);
    assert_eq!(got.pushed[0].key, "k-3");
    let got = push(&mut remote, vec![create("k-2", "x")]);
    assert_eq!(got.pushed.len(), 1);
}

#[test]
fn a_push_answers_each_put_in_order() {
    let mut remote = FakeRemote::new();
    let a = remote.add(titled("a"));
    let got = push(
        &mut remote,
        vec![
            create("k-1", "n"),
            update(&a.id, None, "a2"),
            delete(&a.id, None),
        ],
    );
    let keys: Vec<&str> = got.pushed.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(keys, ["k-1", a.id.as_str(), a.id.as_str()]);
    assert_eq!(remote.applied().len(), 3);
}

// ---- the classes ----------------------------------------------------------------------------------------------------

fn said_class(said: Said, order: &Order) -> (Class, Millis) {
    let mut remote = FakeRemote::new();
    remote.script(Call::Read, [said.clone()]);
    remote.script(Call::Push, [said]);
    let talk = remote.serve(at(), order);
    let after = talk.after();
    (talk.settle().failed.expect("it fails"), after)
}

#[test]
fn every_class_comes_back_on_a_read_and_on_a_push_with_nothing_applied() {
    let read_order = Order::read(None);
    let push_order = Order::Push(vec![create("k", "x")]);
    let cases = [
        (Said::TryAgain, Class::TRY_AGAIN),
        (
            Said::Throttled(30),
            Class::TryAgain {
                retry_after: Some(30),
            },
        ),
        (
            Said::Problem(Problem::Password),
            Class::Problem(Problem::Password),
        ),
        (Said::Problem(Problem::Gone), Class::Problem(Problem::Gone)),
        (
            Said::Fail(Failure::Net(NetKind::CertVerify)),
            Class::Problem(Problem::Certificate),
        ),
        (Said::Fail(Failure::Net(NetKind::Lost)), Class::TRY_AGAIN),
        (Said::Fail(Failure::TooLarge), Class::TRY_AGAIN),
        (Said::Fail(Failure::Host), Class::Problem(Problem::Server)),
    ];
    for (said, class) in cases {
        for order in [&read_order, &push_order] {
            assert_eq!(said_class(said.clone(), order).0, class, "{said:?}");
        }
    }
    let mut remote = FakeRemote::new();
    remote.script(Call::Push, [Said::TryAgain]);
    remote.serve(at(), &push_order);
    assert_eq!(remote.live(), 0);
}

#[test]
fn a_failure_takes_the_time_it_takes_and_a_reply_can_choose_its_own() {
    let order = Order::read(None);
    assert_eq!(said_class(Said::TryAgain, &order).1, Millis::new(400));
    assert_eq!(
        said_class(Said::Fail(Failure::Net(NetKind::Dns)), &order).1,
        Millis::new(300)
    );
    assert_eq!(
        said_class(Said::Hang, &Order::Push(vec![])).1,
        P_CONN_TIMEOUT
    );

    let mut remote = FakeRemote::new();
    remote.script(Call::Read, [Said::Ok.after(Millis::new(5_000))]);
    assert_eq!(remote.serve(at(), &order).after(), Millis::new(5_000));
}

#[test]
fn scripts_come_first_then_the_standing_failure_then_ok() {
    let mut remote = FakeRemote::new();
    remote.add(titled("a"));
    remote.script(Call::Read, [Said::Throttled(5)]);
    remote.set_down(Some(Said::Problem(Problem::Password)));
    let order = Order::read(None);

    let first = remote.serve(at(), &order).settle();
    assert_eq!(
        first.failed,
        Some(Class::TryAgain {
            retry_after: Some(5)
        })
    );
    for _ in 0..3 {
        let got = remote.serve(at(), &order).settle();
        assert_eq!(got.failed, Some(Class::Problem(Problem::Password)));
    }
    assert_eq!(remote.unused(), 0);

    remote.set_down(None);
    assert!(remote.serve(at(), &order).settle().failed.is_none());
    remote.script(Call::Push, [Said::Ok]);
    assert_eq!(remote.unused(), 1);
}

// ---- a connection that breaks ---------------------------------------------------------------------------------------

#[test]
fn a_dropped_answer_leaves_the_puts_applied_and_the_device_with_no_confirmation() {
    let mut remote = FakeRemote::new();
    remote.script(Call::Push, [Said::Dropped]);
    let got = push(&mut remote, vec![create("k-1", "a"), create("k-2", "b")]);
    assert!(got.pushed.is_empty() && got.refused.is_empty());
    assert_eq!(got.failed, Some(Class::TRY_AGAIN));
    assert_eq!(remote.live(), 2);
    assert_eq!(remote.applied().len(), 2);
    assert_eq!(remote.requests()[0].answered, 0);

    // the retry: the keys are there, so the device reads and links instead of making them twice
    let got = push(&mut remote, vec![create("k-1", "a"), create("k-2", "b")]);
    assert_eq!(got.refused.len(), 2);
    assert!(got.refused.iter().all(|r| r.reason == Reason::Conflict));
    assert_eq!(remote.live(), 2);
    assert_eq!(remote.applied().len(), 2);
    let items = read(&mut remote, None).items;
    assert_eq!(items[0].key.as_deref(), Some("k-1"));
}

#[test]
fn a_hang_applies_too_and_ends_at_the_timeout() {
    let mut remote = FakeRemote::new();
    remote.script(Call::Push, [Said::Hang]);
    let talk = remote.serve(at(), &Order::Push(vec![create("k-1", "a")]));
    assert_eq!(talk.after(), P_CONN_TIMEOUT);
    assert_eq!(talk.settle().failed, Some(Class::TRY_AGAIN));
    assert_eq!(remote.live(), 1);
}

#[test]
fn a_cut_push_answers_the_first_puts_and_loses_the_rest() {
    let puts = || vec![create("k-1", "a"), create("k-2", "b"), create("k-3", "c")];
    for (done, lost, answered, live) in [
        (0, false, 0, 0),
        (0, true, 0, 1),
        (1, false, 1, 1),
        (1, true, 1, 2),
        (2, true, 2, 3),
        (3, false, 3, 3),
        (3, true, 3, 3),
    ] {
        let mut remote = FakeRemote::new();
        remote.script(Call::Push, [Said::Cut { done, lost }]);
        let got = push(&mut remote, puts());
        assert_eq!(got.pushed.len(), answered, "done {done} lost {lost}");
        assert_eq!(got.failed, Some(Class::TRY_AGAIN));
        assert_eq!(remote.live(), live, "done {done} lost {lost}");
        assert_eq!(remote.applied().len(), live);
    }
}

#[test]
fn a_cut_read_serves_the_first_items_and_gives_no_cursor() {
    let mut remote = FakeRemote::new();
    for n in 0..5 {
        remote.add(titled(&format!("t{n}")));
    }
    remote.script(
        Call::Read,
        [Said::Cut {
            done: 3,
            lost: false,
        }],
    );
    let got = read(&mut remote, None);
    assert_eq!(titles(&got.items), ["t0", "t1", "t2"]);
    assert_eq!(got.failed, Some(Class::TRY_AGAIN));
    assert_eq!(got.cursor, None);

    remote.script(Call::Read, [Said::Dropped]);
    let got = read(&mut remote, None);
    assert!(got.items.is_empty() && got.failed.is_some());
}

// ---- the record and the seam ----------------------------------------------------------------------------------------

#[test]
fn every_read_and_push_is_recorded() {
    let mut remote = FakeRemote::new();
    remote.add(titled("a"));
    read(&mut remote, None);
    push(&mut remote, vec![create("k-1", "n")]);
    remote
        .serve(Millis::new(7), &Order::read(Some("c1")))
        .settle();

    assert_eq!(remote.requests().len(), 3);
    assert_eq!(remote.reads().len(), 2);
    assert_eq!(remote.pushes().len(), 1);
    assert_eq!(remote.requests()[2].at, Millis::new(7));
    assert_eq!(remote.requests()[0].answered, 1);
    assert_eq!(remote.applied(), [&create("k-1", "n")]);
    assert_eq!(
        remote.requests()[2].order,
        Order::Read {
            cursor: Some("c1".into()),
            list: None
        }
    );
}

#[test]
fn a_talk_is_a_conversation_that_ends_in_done_and_stays_there() {
    let mut remote = FakeRemote::new();
    remote.add(titled("a"));
    let mut talk = remote.serve(at(), &Order::read(None));
    assert!(matches!(talk.step(), Step::Items(b) if b.len() == 1));
    assert!(matches!(talk.step(), Step::Done));
    assert!(matches!(talk.step(), Step::Done));
}

// ---- lists ----------------------------------------------------------------------------------------------

fn listed(remote: &mut FakeRemote) -> super::Settled {
    remote.serve(at(), &Order::Lists).settle()
}

fn names(lists: &[nota_core::connect::RemoteList]) -> Vec<&str> {
    lists.iter().map(|l| l.name.as_str()).collect()
}

fn in_list(title: &str, list: &str) -> RemoteFields {
    RemoteFields {
        list: Some(list.to_owned()),
        ..titled(title)
    }
}

#[test]
fn the_other_user_makes_renames_and_deletes_lists_and_a_lists_request_lists_them() {
    let mut remote = FakeRemote::new();
    remote.set_utc(UnixSecs::new(5_000));
    let work = remote.add_list("Work");
    let home = remote.add_list("Home");
    let got = listed(&mut remote);
    assert_eq!(names(&got.lists), ["Work", "Home"]);
    assert_eq!(got.lists[0].changed, Some(UnixSecs::new(5_000)));
    assert!(got.failed.is_none() && got.items.is_empty());

    remote.set_utc(UnixSecs::new(6_000));
    assert!(remote.rename_list(&work, "Office"));
    assert!(!remote.rename_list("l99", "x") && !remote.rename_list("junk", "x"));
    let got = listed(&mut remote);
    assert_eq!(names(&got.lists), ["Office", "Home"]);
    assert_eq!(got.lists[0].changed, Some(UnixSecs::new(6_000)));

    assert!(remote.remove_list(&home));
    assert!(!remote.remove_list(&home));
    assert_eq!(names(&listed(&mut remote).lists), ["Office"]);
}

#[test]
fn deleting_a_list_deletes_its_items_and_a_moved_item_gets_a_new_id() {
    let mut remote = FakeRemote::new();
    let work = remote.add_list("Work");
    let home = remote.add_list("Home");
    let pay = remote.add(in_list("Pay", &work));
    remote.add(in_list("Cook", &home));
    let first = read(&mut remote, None);
    let cursor = first.cursor.unwrap();

    let moved = remote.move_item(&pay.id, &home).unwrap();
    assert_ne!(moved.id, pay.id);
    assert_eq!(remote.items_in(&work).len(), 0);
    assert_eq!(
        titles(&remote.items_in(&home).into_iter().collect::<Vec<_>>()),
        ["Cook", "Pay"]
    );
    assert!(remote.move_item("nope", &home).is_none());
    assert!(remote.move_item(&moved.id, "l99").is_none());

    let got = read(&mut remote, Some(&cursor));
    let gone: Vec<_> = got
        .items
        .iter()
        .filter(|i| i.deleted)
        .map(|i| &i.link.id)
        .collect();
    assert_eq!(gone, [&pay.id], "one list's feed shows the delete");
    assert!(got
        .items
        .iter()
        .any(|i| !i.deleted && i.link.id == moved.id));

    assert!(remote.remove_list(&home));
    let got = read(&mut remote, Some(&got.cursor.unwrap()));
    assert_eq!(got.items.iter().filter(|i| i.deleted).count(), 2);
    assert_eq!(remote.live(), 0);
}

#[test]
fn the_device_makes_and_renames_lists_by_push() {
    let mut remote = FakeRemote::new();
    let work = remote.add_list("Work");
    let got = push(
        &mut remote,
        vec![
            Put::MakeList {
                key: "p7".into(),
                name: "Garden".into(),
            },
            Put::RenameList {
                id: work.clone(),
                name: "Office".into(),
            },
            Put::RenameList {
                id: "l99".into(),
                name: "Lost".into(),
            },
        ],
    );
    assert_eq!(got.pushed.len(), 2);
    assert_eq!(got.pushed[0].key, "p7");
    assert_eq!(got.pushed[0].remote.as_ref().unwrap().id, "l2");
    assert_eq!(got.refused.len(), 1);
    assert_eq!(got.refused[0].reason, Reason::Conflict);
    assert_eq!(names(&remote.lists()), ["Office", "Garden"]);
    assert_eq!(remote.applied().len(), 2);
}

#[test]
fn a_lists_request_fails_and_breaks_like_a_read() {
    let mut remote = FakeRemote::new();
    remote.add_list("a");
    remote.add_list("b");
    remote.script(
        Call::Read,
        [
            Said::TryAgain,
            Said::Cut {
                done: 1,
                lost: false,
            },
            Said::Problem(Problem::Password),
        ],
    );
    let got = listed(&mut remote);
    assert_eq!(got.failed, Some(Class::TRY_AGAIN));
    assert!(got.lists.is_empty());
    let got = listed(&mut remote);
    assert_eq!(names(&got.lists), ["a"]);
    assert_eq!(got.failed, Some(Class::TRY_AGAIN));
    let got = listed(&mut remote);
    assert_eq!(got.failed, Some(Class::Problem(Problem::Password)));
    assert_eq!(
        remote.reads().len(),
        3,
        "a lists request is a read of the record"
    );
}
