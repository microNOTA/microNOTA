// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The answer classes.

use super::super::{classify, Class, Ctx, Failure, Flow, Head, Hook, NoHook, Op, Probe};
use crate::connect::{Kind, Outcome, Problem, Reason};
use crate::params::{K_CONN_BODY_MAX, K_CONN_PIECE};
use crate::transcribe::answer::NetKind;

const OPS: [Op; 6] = [
    Op::Discover,
    Op::Token,
    Op::Read,
    Op::Create,
    Op::Update,
    Op::Delete,
];

fn class(kind: Kind, op: Op, status: u16) -> Class {
    classify(Ctx { kind, op }, &Head::status(status), b"", &NoHook)
}

fn again(retry_after: Option<u32>) -> Class {
    Class::TryAgain { retry_after }
}

#[test]
fn success_is_ok_for_every_kind_and_op() {
    for kind in Kind::ALL {
        for op in OPS {
            for status in [200, 201, 204, 207, 299] {
                assert_eq!(
                    class(kind, op, status),
                    Class::Ok,
                    "{kind:?} {op:?} {status}"
                );
            }
        }
    }
}

#[test]
fn what_may_clear_is_try_again_with_the_servers_retry_after() {
    for kind in Kind::ALL {
        for op in OPS {
            for status in [408, 425, 429, 500, 502, 503, 504] {
                let head = Head {
                    status,
                    retry_after: Some(7),
                    ..Head::default()
                };
                assert_eq!(
                    classify(Ctx { kind, op }, &head, b"", &NoHook),
                    again(Some(7)),
                    "{status}"
                );
                assert_eq!(class(kind, op, status), again(None), "{status}");
            }
        }
    }
}

#[test]
fn a_refused_sign_in_is_a_problem_by_kind() {
    for op in [Op::Discover, Op::Read, Op::Create, Op::Update, Op::Delete] {
        assert_eq!(
            class(Kind::CalDav, op, 401),
            Class::Problem(Problem::Password)
        );
        assert_eq!(
            class(Kind::Microsoft, op, 401),
            Class::Problem(Problem::Revoked)
        );
        assert_eq!(
            class(Kind::Google, op, 401),
            Class::Problem(Problem::Revoked)
        );
    }
    for status in [400, 401, 403] {
        assert_eq!(
            class(Kind::Google, Op::Token, status),
            Class::Problem(Problem::Revoked),
            "{status}"
        );
        assert_eq!(
            class(Kind::Microsoft, Op::Token, status),
            Class::Problem(Problem::Revoked)
        );
    }
}

#[test]
fn a_missing_permission_is_a_problem() {
    for kind in Kind::ALL {
        for op in [Op::Read, Op::Create, Op::Update, Op::Delete] {
            assert_eq!(class(kind, op, 403), Class::Problem(Problem::Permission));
        }
    }
}

#[test]
fn a_calendar_or_list_that_is_gone_is_a_problem_but_an_item_that_is_gone_is_not() {
    for status in [404, 410] {
        assert_eq!(
            class(Kind::CalDav, Op::Read, status),
            Class::Problem(Problem::Gone)
        );
        assert_eq!(
            class(Kind::Google, Op::Create, status),
            Class::Problem(Problem::Gone)
        );
        assert_eq!(
            class(Kind::Microsoft, Op::Update, status),
            Class::ItemRefused(Reason::Conflict)
        );
        assert_eq!(class(Kind::CalDav, Op::Delete, status), Class::Ok);
        assert_eq!(
            class(Kind::CalDav, Op::Discover, status),
            Class::Problem(Problem::Server)
        );
        assert_eq!(
            class(Kind::Google, Op::Token, status),
            Class::Problem(Problem::Server)
        );
    }
}

#[test]
fn one_item_the_other_side_refuses_is_marked_and_the_connection_goes_on() {
    for kind in Kind::ALL {
        for op in [Op::Create, Op::Update] {
            assert_eq!(class(kind, op, 400), Class::ItemRefused(Reason::Rejected));
            assert_eq!(class(kind, op, 415), Class::ItemRefused(Reason::Rejected));
            assert_eq!(class(kind, op, 422), Class::ItemRefused(Reason::Rejected));
            assert_eq!(class(kind, op, 413), Class::ItemRefused(Reason::TooLong));
            assert_eq!(class(kind, op, 409), Class::ItemRefused(Reason::Conflict));
            assert_eq!(class(kind, op, 412), Class::ItemRefused(Reason::Conflict));
            assert_eq!(class(kind, op, 507), Class::ItemRefused(Reason::Rejected));
        }
    }
}

#[test]
fn the_same_refusal_on_a_read_stops_the_connection_instead() {
    for status in [400, 405, 409, 412, 413, 422, 501, 507] {
        assert_eq!(
            class(Kind::CalDav, Op::Read, status),
            Class::Problem(Problem::Server),
            "{status}"
        );
    }
}

#[test]
fn a_redirect_is_followed_by_nobody_but_discovery() {
    for status in [301, 302, 307, 308] {
        assert_eq!(class(Kind::CalDav, Op::Discover, status), Class::Ok);
        for op in [Op::Token, Op::Read, Op::Create, Op::Update, Op::Delete] {
            assert_eq!(
                class(Kind::CalDav, op, status),
                Class::Problem(Problem::Server)
            );
        }
    }
}

#[test]
fn a_status_no_server_gives_is_try_again_and_the_table_is_total() {
    for status in [0, 100, 199, 600, 999] {
        assert_eq!(
            class(Kind::Google, Op::Read, status),
            again(None),
            "{status}"
        );
    }
    for kind in Kind::ALL {
        for op in OPS {
            for status in 0..=1_000u16 {
                let c = class(kind, op, status);
                assert_eq!(
                    matches!(c, Class::Ok),
                    (200..300).contains(&status)
                        || (op == Op::Discover && (300..400).contains(&status))
                        || (op == Op::Delete && matches!(status, 404 | 410)),
                    "{kind:?} {op:?} {status}"
                );
                if let Class::ItemRefused(_) = c {
                    assert!(op.is_item(), "{kind:?} {op:?} {status}");
                }
            }
        }
    }
}

#[test]
fn the_card_keeps_a_coarser_word_than_the_phase_acts_on() {
    assert_eq!(Class::Ok.outcome(), Outcome::Ok);
    assert_eq!(Class::ItemRefused(Reason::TooLong).outcome(), Outcome::Ok);
    assert_eq!(again(Some(3)).outcome(), Outcome::TryAgain);
    assert_eq!(
        Class::Problem(Problem::Gone).outcome(),
        Outcome::Problem(Problem::Gone)
    );
    assert_eq!(Class::Ok.word(), "ok");
    assert_eq!(Class::TRY_AGAIN.word(), "again");
    assert_eq!(Class::Problem(Problem::Revoked).word(), "revoked");
    assert_eq!(Class::ItemRefused(Reason::TooLong).word(), "too_long");
}

struct GoogleLike;

impl Hook for GoogleLike {
    fn special(&self, ctx: &Ctx, head: &Head, body: &[u8]) -> Option<Class> {
        let rate = body.windows(17).any(|w| w == b"rateLimitExceeded");
        (ctx.kind == Kind::Google && head.status == 403 && rate).then_some(Class::TRY_AGAIN)
    }
}

#[test]
fn a_hook_looks_first_and_the_table_decides_the_rest() {
    let ctx = Ctx {
        kind: Kind::Google,
        op: Op::Read,
    };
    let head = Head::status(403);
    assert_eq!(
        classify(
            ctx,
            &head,
            br#"{"reason":"rateLimitExceeded"}"#,
            &GoogleLike
        ),
        Class::TRY_AGAIN
    );
    assert_eq!(
        classify(ctx, &head, br#"{"reason":"forbidden"}"#, &GoogleLike),
        Class::Problem(Problem::Permission)
    );
    assert_eq!(
        classify(ctx, &Head::status(200), b"rateLimitExceeded", &GoogleLike),
        Class::Ok
    );
}

#[test]
fn a_failure_is_a_class_by_its_cause() {
    let dns = Failure::Net(NetKind::Dns);
    assert_eq!(dns.class(Op::Discover), Class::Problem(Problem::Server));
    assert_eq!(dns.class(Op::Read), Class::TRY_AGAIN);
    assert_eq!(
        Failure::Net(NetKind::CertVerify).class(Op::Read),
        Class::Problem(Problem::Certificate)
    );
    for kind in [
        NetKind::Connect,
        NetKind::Tls,
        NetKind::CertTime,
        NetKind::Timeout,
        NetKind::Lost,
        NetKind::NoMemory,
        NetKind::Source,
    ] {
        assert_eq!(
            Failure::Net(kind).class(Op::Read),
            Class::TRY_AGAIN,
            "{kind:?}"
        );
    }
    assert_eq!(
        Failure::Host.class(Op::Read),
        Class::Problem(Problem::Server)
    );
    assert_eq!(Failure::TooLarge.class(Op::Read), Class::TRY_AGAIN);
    assert_eq!(Failure::Malformed.class(Op::Update), Class::TRY_AGAIN);
}

fn ctx(op: Op) -> Ctx {
    Ctx {
        kind: Kind::CalDav,
        op,
    }
}

#[test]
fn a_probe_counts_a_good_body_and_keeps_an_error_bodys_start() {
    let mut ok = Probe::new();
    assert_eq!(
        ok.class(ctx(Op::Read), &NoHook),
        Class::TRY_AGAIN,
        "no head yet"
    );
    assert_eq!(ok.head(&Head::status(207)), Flow::Read);
    for _ in 0..10 {
        assert_eq!(ok.piece(&[b'x'; K_CONN_PIECE]), Flow::Read);
    }
    assert_eq!(ok.seen(), 10 * K_CONN_PIECE as u64);
    assert_eq!(ok.class(ctx(Op::Read), &NoHook), Class::Ok);

    let mut bad = Probe::new();
    bad.head(&Head::status(403));
    assert_eq!(bad.piece(b"{\"reason\":\"rateLimitExceeded\""), Flow::Read);
    assert_eq!(bad.piece(&[b' '; K_CONN_PIECE]), Flow::Stop);
    assert_eq!(bad.answered().map(|h| h.status), Some(403));
    assert_eq!(
        bad.class(
            Ctx {
                kind: Kind::Google,
                op: Op::Read
            },
            &GoogleLike
        ),
        Class::TRY_AGAIN
    );
}

#[test]
fn a_probe_stops_a_body_over_the_limit_and_the_request_fails() {
    let mut p = Probe::new();
    p.head(&Head::status(200));
    let piece = [b'x'; K_CONN_PIECE];
    let mut delivered = 0usize;
    while p.piece(&piece) == Flow::Read {
        delivered += piece.len();
        assert!(delivered <= K_CONN_BODY_MAX);
    }
    assert_eq!(delivered, K_CONN_BODY_MAX);
    assert_eq!(p.class(ctx(Op::Read), &NoHook), Class::TRY_AGAIN);
}

#[test]
fn a_bounded_probe_stops_at_its_own_bound_and_a_plain_one_at_the_body_limit() {
    for (mut p, bound) in [
        (Probe::bounded(3 * K_CONN_BODY_MAX), 3 * K_CONN_BODY_MAX),
        (Probe::new(), K_CONN_BODY_MAX),
    ] {
        p.head(&Head::status(200));
        let piece = [b'x'; K_CONN_PIECE];
        let mut delivered = 0usize;
        while p.piece(&piece) == Flow::Read {
            delivered += piece.len();
        }
        assert_eq!(delivered, bound);
        assert!(p.exceeded());
        assert_eq!(p.class(ctx(Op::Read), &NoHook), Class::TRY_AGAIN);
    }
}
