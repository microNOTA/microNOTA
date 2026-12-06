// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `PLAN.TXT` line codec. The file is outside bytes: a round trip of every plan, and
//! malformed lines (cut, edited, random) are refused with a `PlanError`, never a panic.

use crate::update::plan::{Outcome, Plan, PlanError, Step, MAX_LINE, NO_OLD};
use crate::update::version::Version;
use proptest::prelude::*;

const SHA_A: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const SHA_B: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

fn line(step: &str, tries: &str, outcome: &str) -> String {
    format!("1|{step}|0.2.0|{SHA_A}|0.1.0|{SHA_B}|{tries}|{outcome}\n")
}

fn decode(text: &str) -> Result<Plan, PlanError> {
    Plan::decode(text.as_bytes())
}

#[test]
fn the_documented_line_decodes_and_encodes_back_to_the_same_bytes() {
    let text = line("copy-new", "0", "ok");
    let plan = decode(&text).expect("a good line");
    assert_eq!(plan.step, Step::CopyNew);
    assert_eq!(plan.new, Version::new(0, 2, 0));
    assert_eq!(plan.old, Version::new(0, 1, 0));
    assert_eq!(plan.tries, 0);
    assert_eq!(plan.outcome, Outcome::Ok);
    assert_eq!(plan.new_sha[0], 0x01);
    assert_eq!(plan.old_sha[31], 0x10);
    assert_eq!(plan.encode(), text.as_bytes());
}

#[test]
fn every_step_and_a_failed_result_round_trip() {
    for (step, name) in [
        (Step::CopyNew, "copy-new"),
        (Step::TrialNew, "trial-new"),
        (Step::CopyOld, "copy-old"),
        (Step::TrialOld, "trial-old"),
        (Step::Done, "done"),
        (Step::Stuck, "stuck"),
    ] {
        let text = line(name, "1", "failed:0.2.0-rc.1");
        let plan = decode(&text).expect("a good line");
        assert_eq!(plan.step, step);
        assert_eq!(
            plan.outcome,
            Outcome::Failed(Version::parse("0.2.0-rc.1").expect("a version"))
        );
        assert_eq!(plan.encode(), text.as_bytes());
    }
}

#[test]
fn the_closing_line_break_is_optional_and_nothing_follows_it() {
    let text = line("done", "0", "ok");
    assert!(decode(text.trim_end()).is_ok());
    assert_eq!(decode(&format!("{text}{text}")), Err(PlanError::Text));
    assert_eq!(decode(&format!("{text}\n")), Err(PlanError::Text));
    assert_eq!(
        decode(&text.replace('\n', "\r\n")),
        Err(PlanError::Text),
        "a carriage return is no part of the line"
    );
}

#[test]
fn a_plan_without_a_previous_version_has_all_zeros() {
    let plan = Plan::new(
        Step::CopyNew,
        Version::new(1, 0, 0),
        [7; 32],
        Version::new(0, 0, 0),
        NO_OLD,
    );
    assert!(!plan.has_old());
    assert_eq!(Plan::decode(&plan.encode()), Ok(plan));
}

#[test]
fn malformed_lines_are_refused_with_their_reason() {
    let good = line("copy-new", "0", "ok");
    let cases: Vec<(String, PlanError)> = vec![
        (String::new(), PlanError::Length),
        ("\n".into(), PlanError::Fields),
        ("x".repeat(MAX_LINE + 1), PlanError::Length),
        (good.replacen("1|", "2|", 1), PlanError::Format),
        (good.replacen("1|", "01|", 1), PlanError::Format),
        (good.replace("copy-new", "copy"), PlanError::Step),
        (good.replace("copy-new", "COPY-NEW"), PlanError::Step),
        (good.replace("0.2.0", "0.2"), PlanError::Version),
        (good.replace("0.1.0", "v0.1.0"), PlanError::Version),
        (good.replace(SHA_A, &SHA_A[1..]), PlanError::Hash),
        (good.replace(SHA_A, &SHA_A.to_uppercase()), PlanError::Hash),
        (
            good.replace(SHA_A, &SHA_A.replace('0', "g")),
            PlanError::Hash,
        ),
        (good.replace("|0|ok", "|-1|ok"), PlanError::Tries),
        (good.replace("|0|ok", "|00|ok"), PlanError::Tries),
        (good.replace("|0|ok", "||ok"), PlanError::Tries),
        (good.replace("|0|ok", "|4294967296|ok"), PlanError::Tries),
        (good.replace("|ok", "|OK"), PlanError::Outcome),
        (good.replace("|ok", "|failed:"), PlanError::Outcome),
        (good.replace("|ok", "|failed:x"), PlanError::Outcome),
        (good.replace("|ok", "|failed:1.0.0|1"), PlanError::Fields),
        (good.replace("|ok", ""), PlanError::Fields),
        (good.replace("1|copy", "1|\tcopy"), PlanError::Text),
        (good.replace("copy-new", "cöpy-new"), PlanError::Text),
    ];
    for (text, why) in cases {
        assert_eq!(decode(&text), Err(why), "{text:?}");
    }
    assert_eq!(Plan::decode(&[0xFF, 0xFE]), Err(PlanError::Text));
}

#[test]
fn a_tries_value_at_the_top_of_u32_round_trips() {
    let text = line("copy-old", "4294967295", "ok");
    assert_eq!(decode(&text).map(|p| p.tries), Ok(u32::MAX));
}

fn version() -> impl Strategy<Value = Version> {
    (
        0u32..50,
        0u32..50,
        0u32..50,
        proptest::option::of("[a-z][a-z0-9]{0,6}"),
    )
        .prop_map(|(a, b, c, pre)| {
            let text = match pre {
                Some(pre) => format!("{a}.{b}.{c}-{pre}"),
                None => format!("{a}.{b}.{c}"),
            };
            Version::parse(&text).expect("the strategy makes versions")
        })
}

fn plan() -> impl Strategy<Value = Plan> {
    let step = prop_oneof![
        Just(Step::CopyNew),
        Just(Step::TrialNew),
        Just(Step::CopyOld),
        Just(Step::TrialOld),
        Just(Step::Done),
        Just(Step::Stuck),
    ];
    let outcome = prop_oneof![Just(Outcome::Ok), version().prop_map(Outcome::Failed)];
    (
        step,
        version(),
        any::<[u8; 32]>(),
        version(),
        any::<[u8; 32]>(),
        any::<u32>(),
        outcome,
    )
        .prop_map(|(step, new, new_sha, old, old_sha, tries, outcome)| Plan {
            step,
            new,
            new_sha,
            old,
            old_sha,
            tries,
            outcome,
        })
}

proptest! {
    #[test]
    fn a_plan_reads_back_from_its_line(plan in plan()) {
        let bytes = plan.encode();
        prop_assert!(bytes.len() <= MAX_LINE);
        prop_assert_eq!(Plan::decode(&bytes), Ok(plan));
    }

    #[test]
    fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..400)) {
        let _ = Plan::decode(&bytes);
    }

    #[test]
    fn an_edited_line_is_refused_or_reads_as_a_plan_that_encodes_back(
        plan in plan(),
        at in 0usize..400,
        byte in any::<u8>(),
        cut in 0usize..400,
    ) {
        let mut bytes = plan.encode();
        let at = at % bytes.len();
        bytes[at] = byte;
        bytes.truncate(1 + cut % bytes.len());
        if let Ok(read) = Plan::decode(&bytes) {
            prop_assert_eq!(Plan::decode(&read.encode()), Ok(read));
        }
    }

    #[test]
    fn a_line_cut_anywhere_before_its_end_is_refused(plan in plan(), cut in 0usize..400) {
        let bytes = plan.encode();
        let body = bytes.len() - 1;
        // The result field is the last: a cut inside it can still be a plan (`failed:1.2` of `failed:1.2.3`), every other cut is not.
        let cut = cut % body;
        let outcome_at = bytes.iter().rposition(|b| *b == b'|').map_or(0, |i| i + 1);
        if cut < outcome_at {
            prop_assert!(Plan::decode(&bytes[..cut]).is_err());
        }
    }
}
