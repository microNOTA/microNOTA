// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The RTC slot: seal and read back, what an unsealed or damaged slot reads as, the reason mapping and the
//! stack pointer check.

use crate::crash::{classify, settle, stack_sane, Reason, Slot, SLOT_WORDS};
use crate::time::UnixSecs;
use proptest::prelude::*;

const RST_PANIC: u32 = 4;
const RST_INT_WDT: u32 = 5;
const RST_TASK_WDT: u32 = 6;
const RST_WDT: u32 = 7;
const RST_BROWNOUT: u32 = 9;

fn sealed(reason: Reason) -> Slot {
    let mut slot = Slot::empty();
    slot.set_location("crates/core/src/crash/slot.rs", 77);
    slot.seal(reason, "0.1.0", &[0x8200_1234, 0x4037_e68c, 0x4200_5678]);
    slot
}

#[test]
fn a_panic_reads_back_with_its_place_and_its_addresses() {
    let saved = sealed(Reason::Panic).read().expect("sealed");
    assert_eq!(saved.reason(), Reason::Panic);
    let record = saved.into_record(Some(UnixSecs::new(1_792_000_000)), "panic");
    assert_eq!(record.reason(), Reason::Panic);
    let at = record.location().expect("a place");
    assert_eq!(
        (at.file(), at.line()),
        ("crates/core/src/crash/slot.rs", 77)
    );
    // the window bits of the first address are restored
    assert_eq!(record.pcs(), [0x4200_1234, 0x4037_e68c, 0x4200_5678]);
}

/// The platform's panic hook hands `PanicHookInfo::location()` to `Slot::set_location`: the same call on a panic that really
/// happened, through the seal and the read, keeps the file and the line the compiler wrote into the panic.
#[test]
fn a_real_panics_location_is_what_the_record_keeps() {
    use std::cell::RefCell;
    thread_local!(static SEEN: RefCell<Option<(String, u32)>> = const { RefCell::new(None) });
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(at) = info.location() {
            SEEN.with(|s| *s.borrow_mut() = Some((at.file().to_string(), at.line())));
        }
        previous(info);
    }));
    let line = line!() + 2;
    let caught = std::panic::catch_unwind(|| {
        panic!("a message the record must never hold");
    });
    assert!(caught.is_err());
    let (file, seen_line) = SEEN.with(|s| s.borrow_mut().take()).expect("the hook ran");
    assert_eq!(seen_line, line);
    let mut slot = Slot::empty();
    slot.set_location(&file, seen_line);
    slot.seal(Reason::Panic, "0.1.0", &[0x4200_1234]);
    let record = slot
        .read()
        .expect("sealed")
        .into_record(Some(UnixSecs::new(1_792_000_000)), "panic");
    let at = record.location().expect("a place");
    assert!(at.file().ends_with("crash/tests/slot.rs"), "{}", at.file());
    assert_eq!(at.line(), line);
}

#[test]
fn the_version_is_the_crashed_images_not_the_one_that_reads_it() {
    let mut slot = Slot::empty();
    slot.seal(Reason::Panic, "0.2.0-rc.1+build 7", &[]);
    let saved = slot.read().expect("sealed");
    assert_eq!(saved.version(), "0.2.0-rc.1+build 7");
    // the record cleans it as every version
    assert_eq!(
        saved.into_record(None, "sw").version(),
        "0.2.0-rc.1+build_7"
    );
    let mut slot = Slot::empty();
    slot.seal(Reason::Panic, &"9".repeat(80), &[]);
    let record = slot.read().expect("sealed").into_record(None, "sw");
    assert_eq!(record.version().len(), 32);
}

#[test]
fn a_fault_keeps_no_place_from_an_earlier_panic() {
    let saved = sealed(Reason::Exception(29)).read().expect("sealed");
    let record = saved.into_record(None, "panic");
    assert_eq!(record.reason(), Reason::Exception(29));
    assert!(record.location().is_none());
}

#[test]
fn a_location_without_the_seal_is_no_crash() {
    let mut slot = Slot::empty();
    slot.set_location("crates/core/src/x.rs", 3);
    assert!(slot.read().is_none());
    let mut slot = sealed(Reason::Panic);
    slot.set_location("crates/core/src/y.rs", 4);
    assert!(slot.read().is_none(), "a new hook call unseals the slot");
}

#[test]
fn memory_that_was_never_a_slot_reads_as_nothing() {
    assert!(Slot::empty().read().is_none());
    assert!(Slot::from_words([0xFFFF_FFFF; SLOT_WORDS]).read().is_none());
    let mut words = [0u32; SLOT_WORDS];
    for (i, word) in words.iter_mut().enumerate() {
        *word = (i as u32).wrapping_mul(0x9E37_79B9);
    }
    assert!(Slot::from_words(words).read().is_none());
}

#[test]
fn every_single_flipped_bit_of_a_sealed_slot_is_refused() {
    let slot = sealed(Reason::Panic);
    for word in 0..SLOT_WORDS {
        for bit in 0..32 {
            let mut words = *slot.words();
            words[word] ^= 1 << bit;
            assert!(
                Slot::from_words(words).read().is_none(),
                "word {word} bit {bit}"
            );
        }
    }
}

#[test]
fn bounds_the_seal_writes_are_the_bounds_the_read_demands() {
    let mut slot = Slot::empty();
    slot.set_location(&format!("{}x.rs", "a/".repeat(60)), 1);
    let long: Vec<u32> = (0..40).map(|i| 0x4200_0000 + i).collect();
    slot.seal(Reason::Panic, "1", &long);
    let record = slot.read().expect("sealed").into_record(None, "panic");
    assert_eq!(record.pcs().len(), 16);
    assert!(record.location().is_some_and(|l| l.file().len() <= 48));
}

#[test]
fn the_tail_of_a_long_path_is_kept() {
    let mut slot = Slot::empty();
    let path = format!("{}/crates/platform/src/crashcap.rs", "d".repeat(100));
    slot.set_location(&path, 9);
    slot.seal(Reason::Panic, "1", &[]);
    let record = slot.read().expect("sealed").into_record(None, "panic");
    let file = record.location().expect("a place").file();
    assert!(file.ends_with("crates/platform/src/crashcap.rs"), "{file}");
    assert_eq!(file.len(), 48);
}

#[test]
fn a_file_cut_in_the_middle_of_a_character_is_not_a_failure() {
    let mut slot = Slot::empty();
    slot.set_location(&format!("{}/é.rs", "ü".repeat(40)), 5);
    slot.seal(Reason::Panic, "1", &[]);
    let record = slot.read().expect("sealed").into_record(None, "panic");
    assert!(record.fields().is_ascii());
}

#[test]
fn the_wrap_classifies_what_the_handler_knows() {
    // watchdogs through the handler's exception code or the hint IDF set before
    assert_eq!(classify(1, 0, false, false, 0), Reason::IntWdt);
    assert_eq!(classify(2, 0, true, false, 0), Reason::TaskWdt);
    assert_eq!(classify(4, RST_TASK_WDT, true, false, 0), Reason::TaskWdt);
    assert_eq!(classify(4, RST_INT_WDT, true, false, 0), Reason::IntWdt);
    assert_eq!(classify(4, RST_WDT, true, false, 0), Reason::Wdt);
    assert_eq!(classify(4, RST_BROWNOUT, false, false, 0), Reason::Brownout);
    // a Rust panic and an assertion abort; the hook-less cause of the abort's illegal instruction is no cause
    assert_eq!(classify(4, 0, true, false, 0), Reason::Panic);
    // a fault keeps the frame's cause
    assert_eq!(classify(4, 0, false, false, 29), Reason::Exception(29));
    assert_eq!(classify(4, 0, false, false, 0), Reason::Exception(0));
    // a special cause is no EXCCAUSE, nor is a number that does not fit
    assert_eq!(classify(4, 0, false, true, 29), Reason::Panic);
    assert_eq!(classify(4, 0, false, false, 256), Reason::Panic);
    // the panic hint IDF sets later is not a watchdog
    assert_eq!(
        classify(4, RST_PANIC, false, false, 28),
        Reason::Exception(28)
    );
}

#[test]
fn the_reset_reason_wins_when_it_names_a_crash() {
    for (word, want) in [
        ("int_wdt", Reason::IntWdt),
        ("task_wdt", Reason::TaskWdt),
        ("wdt", Reason::Wdt),
        ("brownout", Reason::Brownout),
    ] {
        assert_eq!(settle(Reason::Exception(28), word), want, "{word}");
        assert_eq!(settle(Reason::Panic, word), want, "{word}");
    }
    assert_eq!(
        settle(Reason::Exception(28), "panic"),
        Reason::Exception(28)
    );
    assert_eq!(settle(Reason::Panic, "panic"), Reason::Panic);
    assert_eq!(settle(Reason::TaskWdt, "panic"), Reason::Panic);
}

#[test]
fn another_image_between_leaves_the_wraps_reason() {
    for word in ["sw", "deep_sleep", "power_on", "ext", "unknown"] {
        assert_eq!(settle(Reason::TaskWdt, word), Reason::TaskWdt, "{word}");
        assert_eq!(settle(Reason::Exception(7), word), Reason::Exception(7));
    }
}

#[test]
fn only_data_ram_with_room_below_starts_a_backtrace() {
    assert!(stack_sane(0x3FC9_0000));
    assert!(stack_sane(0x3C10_0010));
    assert!(stack_sane(0x3FCF_FFFC));
    assert!(!stack_sane(0x3FC9_0001), "unaligned");
    assert!(!stack_sane(0), "zero");
    assert!(
        !stack_sane(0x3FC8_8008),
        "the save area would leave the RAM"
    );
    assert!(!stack_sane(0x3FD0_0000), "past the end");
    assert!(!stack_sane(0x4200_1000), "code is no stack");
    assert!(!stack_sane(u32::MAX - 3));
}

proptest! {
    #[test]
    fn any_words_read_without_a_panic_and_a_sealed_slot_reads_back(
        words in proptest::array::uniform32(any::<u32>()),
        file in ".{0,90}",
        line in any::<u32>(),
        pcs in proptest::collection::vec(any::<u32>(), 0..30),
        cause in any::<u8>(),
    ) {
        let mut padded = [0u32; SLOT_WORDS];
        padded[..32].copy_from_slice(&words);
        let _ = Slot::from_words(padded).read();
        let mut slot = Slot::empty();
        slot.set_location(&file, line);
        slot.seal(Reason::Exception(cause), "1", &pcs);
        let saved = slot.read().expect("sealed");
        prop_assert_eq!(saved.reason(), Reason::Exception(cause));
        let record = saved.into_record(None, "sw");
        prop_assert!(record.pcs().len() <= 16);
        prop_assert!(record.fields().is_ascii());
    }
}
