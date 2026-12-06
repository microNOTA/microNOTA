// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The iCalendar reader: the seed's objects, `tools/caldav/seed.py`'s, RFC 5545's examples, hostile and cut input, every limit at and one past
//! its edge, and the property that any way to cut the input gives the same events and the same raw ranges.

use proptest::prelude::*;

use super::*;
use crate::text::testing::{chunks, cuts, mutated, split_at, two_ways};
use crate::text::xml;

mod back;
mod splicing;
mod values;
mod writer;
mod zones;

/// `K_CONN_ITEM_MAX`: the bound the xml scanner and this reader get.
pub(super) const ITEM_MAX: usize = crate::params::K_CONN_ITEM_MAX;

pub(super) struct Fixture {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// Every file under `tests/fixtures/ical/` (a directory per source), sorted by path.
pub(super) fn fixtures() -> Vec<Fixture> {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/text/tests/fixtures/ical");
    let mut found = Vec::new();
    for dir in std::fs::read_dir(&root).unwrap() {
        let dir = dir.unwrap().path();
        if !dir.is_dir() {
            continue;
        }
        for file in std::fs::read_dir(&dir).unwrap() {
            let path = file.unwrap().path();
            let name = format!(
                "{}/{}",
                dir.file_name().unwrap().to_string_lossy(),
                path.file_name().unwrap().to_string_lossy()
            );
            found.push(Fixture {
                name,
                bytes: std::fs::read(&path).unwrap(),
            });
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    assert!(
        found.len() >= 40,
        "the fixtures are missing: {}",
        found.len()
    );
    found
}

pub(super) fn fixture(name: &str) -> Vec<u8> {
    fixtures()
        .into_iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no fixture {name}"))
        .bytes
}

/// One line per event: components as `<NAME` and `>NAME`, a property as `parent NAME [params] value @raw`; the parameters as `name=v1|v2` joined by `;`.
pub(super) fn line(event: &Event<'_>) -> String {
    match event {
        Event::Begin { comp, raw } => format!("<{comp:?} @{}..{}", raw.start, raw.end),
        Event::End { comp, raw } => format!(">{comp:?} @{}..{}", raw.start, raw.end),
        Event::Property(p) => {
            let params: Vec<String> = p
                .params()
                .map(|param| {
                    format!(
                        "{}={}",
                        param.name(),
                        param.values().collect::<Vec<_>>().join("|")
                    )
                })
                .collect();
            format!(
                "{:?} {} [{}] {} @{}..{}",
                p.parent(),
                p.name(),
                params.join(";"),
                p.value(),
                p.raw().start,
                p.raw().end
            )
        }
    }
}

pub(super) type Outcome = (Vec<String>, Result<(), Error>);

pub(super) fn read_into(
    reader: &mut Reader,
    pieces: &[&[u8]],
    out: &mut Vec<String>,
) -> Result<(), Error> {
    let sink = &mut |event: Event<'_>| {
        out.push(line(&event));
        Ok(())
    };
    for piece in pieces {
        reader.feed(piece, sink)?;
    }
    reader.finish(sink)
}

pub(super) fn read_with(pieces: &[&[u8]], max: usize) -> Outcome {
    let mut reader = Reader::new(max);
    let mut out = Vec::new();
    let result = read_into(&mut reader, pieces, &mut out);
    (out, result)
}

pub(super) fn read(bytes: &[u8]) -> Outcome {
    read_with(&[bytes], ITEM_MAX)
}

pub(super) fn lines(bytes: &[u8]) -> Vec<String> {
    let (out, result) = read(bytes);
    assert_eq!(result, Ok(()), "{}", String::from_utf8_lossy(bytes));
    out
}

pub(super) fn failure(bytes: &[u8]) -> Error {
    read(bytes).1.unwrap_err()
}

/// `inner` as the lines of one `VEVENT` in a `VCALENDAR`.
pub(super) fn event(inner: &str) -> Vec<u8> {
    format!("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\n{inner}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n")
        .into_bytes()
}

/// The properties (not the components) of an object as `NAME=value`.
fn props(bytes: &[u8]) -> Vec<String> {
    let mut found = Vec::new();
    let mut reader = Reader::new(ITEM_MAX);
    let sink = &mut |e: Event<'_>| {
        if let Event::Property(p) = e {
            found.push(format!("{}={}", p.name(), p.value()));
        }
        Ok(())
    };
    reader.feed(bytes, sink).unwrap();
    reader.finish(sink).unwrap();
    found
}

/// `start..end` of the first `needle` in `object`.
pub(super) fn span(object: &[u8], needle: &str) -> String {
    let start = object
        .windows(needle.len())
        .position(|w| w == needle.as_bytes())
        .unwrap();
    format!("{start}..{}", start + needle.len())
}

#[test]
fn a_small_object_gives_its_components_and_lines_with_their_places() {
    let o = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:a@b\r\nSUMMARY:Hi\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    assert_eq!(
        lines(o),
        [
            format!("<Calendar @{}", span(o, "BEGIN:VCALENDAR")),
            format!("Calendar VERSION [] 2.0 @{}", span(o, "VERSION:2.0")),
            format!("<Event @{}", span(o, "BEGIN:VEVENT")),
            format!("Event UID [] a@b @{}", span(o, "UID:a@b")),
            format!("Event SUMMARY [] Hi @{}", span(o, "SUMMARY:Hi")),
            format!(">Event @{}", span(o, "END:VEVENT")),
            format!(">Calendar @{}", span(o, "END:VCALENDAR")),
        ]
    );
    assert_eq!(span(o, "UID:a@b"), "44..51");
}

#[test]
fn lines_end_with_lf_or_crlf_or_nothing() {
    let crlf = lines(b"BEGIN:VCALENDAR\r\nX-A:1\r\nEND:VCALENDAR\r\n");
    let lf = lines(b"BEGIN:VCALENDAR\nX-A:1\nEND:VCALENDAR\n");
    let bare = lines(b"BEGIN:VCALENDAR\nX-A:1\nEND:VCALENDAR");
    assert_eq!(crlf[1], "Calendar X-A [] 1 @17..22");
    assert_eq!(lf[1], "Calendar X-A [] 1 @16..21");
    assert_eq!(lf, bare);
    // a CR at the very end is a line break whose LF was lost
    assert_eq!(
        lines(b"BEGIN:VCALENDAR\nEND:VCALENDAR\r"),
        lines(b"BEGIN:VCALENDAR\nEND:VCALENDAR")
    );
}

#[test]
fn a_folded_line_is_one_line_in_crlf_lf_and_with_a_tab() {
    for fold in ["\r\n ", "\n ", "\r\n\t", "\n\t"] {
        let object = event(&format!(
            "DESCRIPTION:This is a lo{fold}ng description{fold} that exists"
        ));
        assert_eq!(
            props(&object),
            ["DESCRIPTION=This is a long description that exists"],
            "{fold:?}"
        );
    }
}

#[test]
fn a_fold_may_sit_in_the_name_the_parameters_the_value_and_inside_a_character() {
    let folded = "DT\r\n START;TZ\r\n ID=Europe/Be\r\n rlin:2026\r\n 1110T09\r\n 0000";
    let object = event(folded);
    assert_eq!(
        lines(&object)[2],
        format!(
            "Event DTSTART [TZID=Europe/Berlin] 20261110T090000 @{}",
            span(&object, folded)
        )
    );
    let mut object = event("SUMMARY:Caf");
    let at = object
        .windows(11)
        .position(|w| w == b"SUMMARY:Caf")
        .unwrap()
        + 11;
    object.splice(at..at, *b"\xc3\r\n \xa9");
    assert_eq!(props(&object), ["SUMMARY=Caf\u{e9}"]);
}

#[test]
fn folds_before_a_piece_boundary_and_after_it_are_the_same_fold() {
    let object = event("DESCRIPTION:one\r\n two\r\n\tthree\n four");
    let whole = read(&object);
    assert_eq!(props(&object)[0], "DESCRIPTION=onetwothreefour");
    for pieces in two_ways(&object) {
        assert_eq!(read_with(&pieces, ITEM_MAX), whole);
    }
    for size in [1, 2, 3, 5] {
        assert_eq!(read_with(&chunks(&object, size), ITEM_MAX), whole);
    }
}

#[test]
fn a_blank_line_ends_a_logical_line_and_is_otherwise_ignored() {
    assert_eq!(
        props(&event("A:1\r\n\r\nB:2\r\n\r\n\r\nC:3")),
        ["A=1", "B=2", "C=3"]
    );
    // a fold after a blank line continues the blank line, not the line before it
    assert_eq!(props(&event("A:1\r\n\r\n B:2")), ["A=1", "B=2"]);
}

#[test]
fn names_parameters_and_values() {
    let object =
        event("x-lower;x-param=a,b;X-QUOTED=\"\";Q=\"a:b;c,d\",plain,\"e\":val:ue;with,odd:chars");
    let want = "x-lower;x-param=a,b;X-QUOTED=\"\";Q=\"a:b;c,d\",plain,\"e\":val:ue;with,odd:chars";
    assert_eq!(
        lines(&object)[2],
        format!(
            "Event x-lower [x-param=a|b;X-QUOTED=;Q=a:b;c,d|plain|e] val:ue;with,odd:chars @{}",
            span(&object, want)
        )
    );
}

#[test]
fn a_property_answers_for_its_name_parameters_and_forms() {
    let object = event("dtstart;value=date;TZID=\"Europe/Berlin\":20261110");
    let mut seen = 0;
    let mut reader = Reader::new(ITEM_MAX);
    let sink = &mut |e: Event<'_>| {
        if let Event::Property(p) = e {
            seen += 1;
            assert!(p.is("DTSTART") && p.is("dtstart") && !p.is("DTEND"));
            assert_eq!(p.name(), "dtstart");
            assert_eq!(p.param("VALUE"), Some("date"));
            assert_eq!(p.param("tzid"), Some("Europe/Berlin"));
            assert_eq!(p.param("CN"), None);
            assert_eq!(p.value(), "20261110");
            assert_eq!(p.parent(), Comp::Event);
            assert_eq!(p.when(), None, "VALUE=DATE with a zone is a contradiction");
        }
        Ok(())
    };
    reader.feed(&object, sink).unwrap();
    reader.finish(sink).unwrap();
    assert_eq!(seen, 1);
}

#[test]
fn a_param_with_several_values_and_an_empty_one() {
    let object = event("ATTENDEE;MEMBER=\"mailto:a@x\",\"mailto:b@x\";CN=;X-E=a,:mailto:c@x");
    let found = lines(&object);
    assert!(
        found[2].contains("[MEMBER=mailto:a@x|mailto:b@x;CN=;X-E=a|]"),
        "{}",
        found[2]
    );
    // a trailing semicolon after the last parameter is tolerated
    assert_eq!(props(&event("X;A=b;:v")), ["X=v"]);
}

fn bad_line(inner: &str) -> Error {
    failure(&event(inner))
}

#[test]
fn lines_that_are_no_properties_are_refused() {
    for inner in [
        "NOCOLON",
        "X A:1",
        ":1",
        "X;A=\"b:1",
        "X;A=b\"c\":1",
        "X;A=\"b\"c:1",
        "X;A:1",
        "X;:1",
        "X;A=b;;B=c:1",
        "X;=b:1",
        "X;A=\"b\",\"c\"d:1",
        "BEGIN:",
        "END: VEVENT",
        "X\u{e9}:1",
    ] {
        let found = bad_line(inner);
        assert_eq!(found, Error::BadLine, "{inner:?}");
    }
}

#[test]
fn a_name_may_be_64_bytes_and_a_line_32_parameters() {
    let name = "N".repeat(MAX_NAME);
    assert_eq!(props(&event(&format!("{name}:1"))).len(), 1);
    assert_eq!(bad_line(&format!("{name}N:1")), Error::BadLine);
    assert_eq!(bad_line(&format!("X;{name}N=1:v")), Error::BadLine);
    let params = |n: usize| (0..n).map(|i| format!(";P{i}=v")).collect::<String>();
    assert_eq!(
        props(&event(&format!("X{}:v", params(MAX_PARAMS)))).len(),
        1
    );
    assert_eq!(
        bad_line(&format!("X{}:v", params(MAX_PARAMS + 1))),
        Error::TooLong
    );
}

#[test]
fn bytes_that_do_not_belong_in_a_line_are_refused() {
    assert_eq!(
        failure(b"BEGIN:VCALENDAR\r\nX:a\x00b\r\nEND:VCALENDAR"),
        Error::Control
    );
    assert_eq!(
        failure(b"BEGIN:VCALENDAR\r\nX:a\x7fb\r\nEND:VCALENDAR"),
        Error::Control
    );
    assert_eq!(
        failure(b"BEGIN:VCALENDAR\r\nX:a\x1bb\r\nEND:VCALENDAR"),
        Error::Control
    );
    assert_eq!(
        failure(b"BEGIN:VCALENDAR\r\nX:1\rX:2\r\nEND:VCALENDAR"),
        Error::BadBreak
    );
    assert_eq!(
        failure(b"BEGIN:VCALENDAR\r\nX:a\xffb\r\nEND:VCALENDAR"),
        Error::BadUtf8
    );
    assert_eq!(
        failure(b"BEGIN:VCALENDAR\r\nX:a\xc3\r\n \r\nEND:VCALENDAR"),
        Error::BadUtf8
    );
    // the tab is fine
    assert_eq!(props(&event("X:a\tb")), ["X=a\tb"]);
}

#[test]
fn components_pair_and_nest_within_the_limit() {
    let cases: [(&[u8], Error); 13] = [
        (b"", Error::Truncated),
        (b"\r\n\r\n", Error::Truncated),
        (b"BEGIN:VCALENDAR\r\n", Error::Truncated),
        (
            b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nEND:VEVENT\r\n",
            Error::Truncated,
        ),
        (
            b"X:1\r\nBEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n",
            Error::BadStructure,
        ),
        (b"BEGIN:VEVENT\r\nEND:VEVENT\r\n", Error::BadStructure),
        (b"END:VCALENDAR\r\n", Error::BadStructure),
        (
            b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
            Error::BadStructure,
        ),
        (b"BEGIN:VCALENDAR\r\nEND:VEVENT\r\n", Error::BadStructure),
        (
            b"BEGIN:VCALENDAR\r\nBEGIN:VCALENDAR\r\nEND:VCALENDAR\r\nEND:VCALENDAR\r\n",
            Error::BadStructure,
        ),
        (
            b"BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\nBEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n",
            Error::BadStructure,
        ),
        (
            b"BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\nX:1\r\n",
            Error::BadStructure,
        ),
        (
            b"BEGIN:VCALENDAR\r\nBEGIN:X-A\r\nEND:X-B\r\nEND:VCALENDAR\r\n",
            Error::BadStructure,
        ),
    ];
    for (object, want) in cases {
        assert_eq!(failure(object), want, "{}", String::from_utf8_lossy(object));
    }
}

#[test]
fn nesting_up_to_eight_levels_and_names_in_any_case() {
    let nested = |inner: usize| {
        let mut object = String::from("BEGIN:VCALENDAR\r\n");
        object += &(0..inner)
            .map(|i| format!("BEGIN:X-L{i}\r\n"))
            .collect::<String>();
        object += &(0..inner)
            .rev()
            .map(|i| format!("END:x-l{i}\r\n"))
            .collect::<String>();
        object + "END:VCALENDAR\r\n"
    };
    assert_eq!(read(nested(MAX_DEPTH - 1).as_bytes()).1, Ok(()));
    assert_eq!(read(nested(MAX_DEPTH).as_bytes()).1, Err(Error::TooDeep));
    assert_eq!(
        read(b"begin:vcalendar\r\nBegin:Vevent\r\nEND:vEVENT\r\nend:VCalendar\r\n").1,
        Ok(())
    );
}

#[test]
fn every_component_kind_is_told_and_unknown_ones_are_other() {
    let object = b"BEGIN:VCALENDAR\r\nBEGIN:VTIMEZONE\r\nBEGIN:STANDARD\r\nEND:STANDARD\r\nBEGIN:DAYLIGHT\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nBEGIN:VALARM\r\nEND:VALARM\r\nEND:VEVENT\r\nBEGIN:VTODO\r\nEND:VTODO\r\nBEGIN:VJOURNAL\r\nEND:VJOURNAL\r\nBEGIN:VFREEBUSY\r\nEND:VFREEBUSY\r\nEND:VCALENDAR\r\n";
    let begun: Vec<String> = lines(object)
        .iter()
        .filter_map(|l| l.strip_prefix('<'))
        .map(|l| l.split(' ').next().unwrap().to_owned())
        .collect();
    assert_eq!(
        begun,
        [
            "Calendar", "Timezone", "Standard", "Daylight", "Event", "Alarm", "Todo", "Journal",
            "Other"
        ]
    );
}

#[test]
fn a_sink_that_refuses_ends_the_read_and_a_reset_starts_over() {
    let object = event("A:1\r\nB:2");
    let mut reader = Reader::new(ITEM_MAX);
    let refuse = &mut |e: Event<'_>| match e {
        Event::Property(p) if p.is("B") => Err(Reject),
        _ => Ok(()),
    };
    assert_eq!(reader.feed(&object, refuse), Err(Error::Rejected));
    assert_eq!(reader.feed(b"", refuse), Err(Error::Rejected));
    assert_eq!(reader.finish(refuse), Err(Error::Rejected));
    reader.reset();
    let mut out = Vec::new();
    assert_eq!(read_into(&mut reader, &[&object], &mut out), Ok(()));
    assert_eq!(out.len(), 6);
}

#[test]
fn a_failed_reader_stays_failed_until_reset() {
    let mut reader = Reader::new(ITEM_MAX);
    let sink = &mut |_: Event<'_>| Ok(());
    assert_eq!(
        reader.feed(b"BEGIN:VCALENDAR\r\nX:a\x01\r\n", sink),
        Err(Error::Control)
    );
    assert_eq!(reader.feed(b"END:VCALENDAR\r\n", sink), Err(Error::Control));
    assert_eq!(reader.finish(sink), Err(Error::Control));
    reader.reset();
    assert_eq!(
        reader.feed(b"BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n", sink),
        Ok(())
    );
    assert_eq!(reader.finish(sink), Ok(()));
}

/// `BEGIN:VCALENDAR`, one long property and the end, `total` bytes in all.
fn padded(total: usize) -> Vec<u8> {
    let (head, tail) = ("BEGIN:VCALENDAR\r\nX-PAD:", "\r\nEND:VCALENDAR\r\n");
    let fill = total - head.len() - tail.len();
    [
        head.as_bytes(),
        "a".repeat(fill).as_bytes(),
        tail.as_bytes(),
    ]
    .concat()
}

#[test]
fn an_object_of_the_bound_is_read_and_one_byte_more_is_refused_in_any_pieces() {
    let at_bound = padded(ITEM_MAX);
    let over = padded(ITEM_MAX + 1);
    assert_eq!(at_bound.len(), ITEM_MAX);
    for pieces in [
        chunks(&at_bound, ITEM_MAX),
        chunks(&at_bound, 1000),
        chunks(&at_bound, 7),
    ] {
        assert_eq!(read_with(&pieces, ITEM_MAX).1, Ok(()));
    }
    for pieces in [
        chunks(&over, ITEM_MAX + 1),
        chunks(&over, 1000),
        chunks(&over, 7),
    ] {
        assert_eq!(read_with(&pieces, ITEM_MAX).1, Err(Error::TooLong));
    }
    // folded lines count their folds: the bound is on the bytes sent
    let folded = event(&"X-A:1\r\n 2\r\n".repeat(ITEM_MAX / 10));
    assert!(folded.len() > ITEM_MAX);
    assert_eq!(read(&folded).1, Err(Error::TooLong));
    assert_eq!(read_with(&[&at_bound], ITEM_MAX - 1).1, Err(Error::TooLong));
}

#[test]
fn the_reader_holds_one_line_not_the_object_and_gives_a_big_buffer_back() {
    let mut reader = Reader::new(ITEM_MAX);
    let sink = &mut |_: Event<'_>| Ok(());
    let object = event(&"SUMMARY:one line of some length that repeats itself, so the line is a kilobyte or so........\r\n".repeat(600));
    assert!(object.len() > 50_000);
    for piece in object.chunks(1000) {
        reader.feed(piece, sink).unwrap();
    }
    reader.finish(sink).unwrap();
    assert!(reader.line.capacity() <= 512, "{}", reader.line.capacity());
    reader.reset();
    reader.feed(&padded(ITEM_MAX), sink).unwrap();
    assert!(reader.line.capacity() >= ITEM_MAX - 40);
    reader.reset();
    assert!(reader.line.capacity() <= KEEP);
    assert_eq!(reader.len(), 0);
    assert!(
        std::mem::size_of::<Reader>() <= 1024,
        "{}",
        std::mem::size_of::<Reader>()
    );
}

#[test]
fn debug_prints_names_and_lengths_never_a_value() {
    let object = event("SUMMARY;LANGUAGE=de:Zahnarzt Geheim\r\nDESCRIPTION:secret words");
    let mut reader = Reader::new(ITEM_MAX);
    let mut shown = String::new();
    {
        let sink = &mut |e: Event<'_>| {
            shown += &format!("{e:?}\n");
            Ok(())
        };
        reader.feed(&object, sink).unwrap();
        reader.finish(sink).unwrap();
    }
    shown += &format!("{reader:?}");
    assert!(
        shown.contains("SUMMARY") && shown.contains("Begin(Event)"),
        "{shown}"
    );
    for secret in ["Zahnarzt", "Geheim", "secret", "words", "LANGUAGE"] {
        assert!(!shown.contains(secret), "{secret}: {shown}");
    }
}

fn all() -> &'static [Fixture] {
    static ALL: std::sync::OnceLock<Vec<Fixture>> = std::sync::OnceLock::new();
    ALL.get_or_init(fixtures)
}

#[test]
fn every_fixture_reads_to_the_end() {
    for f in all() {
        let (found, result) = read(&f.bytes);
        assert_eq!(result, Ok(()), "{}", f.name);
        assert!(
            found.first().is_some_and(|l| l.starts_with("<Calendar")),
            "{}",
            f.name
        );
        assert!(
            found.last().is_some_and(|l| l.starts_with(">Calendar")),
            "{}",
            f.name
        );
    }
}

/// Every event's place and, for a property, its `NAME=value`.
fn places(bytes: &[u8]) -> Vec<(std::ops::Range<usize>, Option<String>)> {
    let mut found = Vec::new();
    let mut reader = Reader::new(ITEM_MAX);
    let sink = &mut |e: Event<'_>| {
        match e {
            Event::Begin { raw, .. } | Event::End { raw, .. } => found.push((raw, None)),
            Event::Property(p) => {
                found.push((p.raw(), Some(format!("{}={}", p.name(), p.value()))))
            }
        }
        Ok(())
    };
    reader.feed(bytes, sink).unwrap();
    reader.finish(sink).unwrap();
    found
}

#[test]
fn the_place_of_every_line_is_its_own_text_in_order_and_reads_back_alone() {
    let mut properties = 0;
    for f in all() {
        let mut end = 0;
        for (raw, property) in places(&f.bytes) {
            let between = &f.bytes[end..raw.start];
            assert!(
                (1..=2).contains(&between.len()) || end == 0 && between.is_empty(),
                "{}: {between:?}",
                f.name
            );
            assert!(
                between.iter().all(|b| matches!(b, b'\r' | b'\n')),
                "{}",
                f.name
            );
            assert!(
                raw.start < raw.end && f.bytes[raw.end - 1] != b'\n',
                "{}",
                f.name
            );
            end = raw.end;
            if let Some(want) = property {
                let text = std::str::from_utf8(&f.bytes[raw.clone()]).unwrap();
                assert_eq!(props(&event(text)), [want], "{}: {text:?}", f.name);
                properties += 1;
            }
        }
        assert!(
            f.bytes[end..].iter().all(|b| matches!(b, b'\r' | b'\n')),
            "{}",
            f.name
        );
    }
    assert!(properties > 500, "{properties}");
}

#[test]
fn the_folding_example_of_the_rfc_with_a_tab_and_utf8() {
    let o = fixture("rfc/folding.ics");
    let found = lines(&o);
    assert_eq!(found.len(), 13);
    assert_eq!(
        found[8],
        format!(
            "Event DESCRIPTION [] This is a long description that exists on a long line. @{}",
            span(
                &o,
                "DESCRIPTION:This is a lo\r\n ng description\r\n  that exists on a long line."
            )
        )
    );
    assert_eq!(
        found[9],
        format!(
            "Event LOCATION [] Caf\u{e9} M\u{fc}ller @{}",
            span(&o, "LOCATION:Caf\u{e9} M\u{fc}ller")
        )
    );
    assert_eq!(
        found[10],
        format!("Event X-TAB [] onetwo @{}", span(&o, "X-TAB:one\r\n\ttwo"))
    );
}

#[test]
fn the_parameter_examples_of_the_rfc() {
    let o = fixture("rfc/params.ics");
    let found = lines(&o);
    let at = |name: &str| {
        found
            .iter()
            .find(|l| l.starts_with(&format!("Event {name} ")))
            .unwrap()
            .clone()
    };
    let strip = |l: String| l.rsplit_once(" @").unwrap().0.to_owned();
    assert_eq!(
        strip(at("ATTENDEE")),
        "Event ATTENDEE [DELEGATED-TO=mailto:jdoe@example.com|mailto:jqpublic@example.com] mailto:jsmith@example.com"
    );
    assert_eq!(
        strip(at("ORGANIZER")),
        "Event ORGANIZER [CN=John Smith: Sales; West] mailto:jsmith@example.com"
    );
    assert_eq!(
        strip(at("DESCRIPTION")),
        "Event DESCRIPTION [ALTREP=cid:part1.0001@example.org] The Fall'98 Wild Wizards Conference - - Las Vegas\\, NV\\, USA"
    );
    assert_eq!(
        strip(at("x-lower")),
        "Event x-lower [x-param=a|b;X-QUOTED=] kept"
    );
    let want =
        "Project XYZ Final Review\nConference Room - 3B\nCome Prepared.\\ Bring a backslash.";
    assert_eq!(
        unescape(
            at("SUMMARY")
                .split(" [] ")
                .nth(1)
                .unwrap()
                .rsplit_once(" @")
                .unwrap()
                .0
        ),
        want
    );
}

#[test]
fn the_event_with_alarms_and_the_task_with_one() {
    let found = lines(&fixture("rfc/event_alarm.ics"));
    let kinds: Vec<&str> = found
        .iter()
        .filter(|l| l.starts_with(['<', '>']))
        .map(|l| l.split(' ').next().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "<Calendar",
            "<Event",
            "<Alarm",
            ">Alarm",
            "<Alarm",
            ">Alarm",
            ">Event",
            ">Calendar"
        ]
    );
    assert!(found
        .iter()
        .any(|l| l.starts_with("Alarm TRIGGER [RELATED=END] PT5M ")));
    assert!(found.iter().any(|l| l.starts_with("Event DESCRIPTION [] Networld+Interop Conference and Exhibit\\nAtlanta World Congress Center\\nAtlanta\\, Georgia @")));
    let todo = lines(&fixture("rfc/todo_alarm.ics"));
    assert!(todo
        .iter()
        .any(|l| l.starts_with("Alarm TRIGGER [VALUE=DATE-TIME] 19980403T120000Z ")));
    assert!(todo
        .iter()
        .any(|l| l.starts_with("Todo DUE [] 19980415T000000 ")));
    assert!(todo.iter().any(|l| l.starts_with(
        "Alarm ATTACH [FMTTYPE=audio/basic] http://example.com/pub/audio-files/ssbanner.aud "
    )));
}

#[test]
fn the_seed_objects_have_their_components_and_the_zone() {
    for (name, events, todos) in [("seed/calendar.ics", 5, 0), ("seed/tasks.ics", 0, 3)] {
        let found = lines(&fixture(name));
        let count = |kind: &str| {
            found
                .iter()
                .filter(|l| l.starts_with(&format!("<{kind} ")))
                .count()
        };
        assert_eq!(
            (count("Event"), count("Todo"), count("Timezone")),
            (events, todos, 1),
            "{name}"
        );
        assert_eq!((count("Standard"), count("Daylight")), (1, 1), "{name}");
    }
    let found = lines(&fixture("seed/calendar.ics"));
    assert!(found
        .iter()
        .any(|l| l.starts_with("Event RECURRENCE-ID [TZID=Europe/Berlin] 20261116T180000 ")));
    assert!(found
        .iter()
        .any(|l| l.starts_with("Event EXDATE [TZID=Europe/Berlin] 20261123T180000 ")));
    assert!(found
        .iter()
        .any(|l| l.starts_with("Event SUMMARY [] Anna's birthday ")));
}

#[test]
fn the_objects_seed_py_makes_have_times_that_mean_something() {
    let mut kinds = std::collections::BTreeSet::new();
    let mut escapes = 0;
    let mut folds = 0;
    let mut long = false;
    for f in all().iter().filter(|f| f.name.starts_with("seed_py/")) {
        let mut reader = Reader::new(ITEM_MAX);
        let mut zoned = Vec::new();
        let sink = &mut |e: Event<'_>| {
            let Event::Property(p) = e else { return Ok(()) };
            if matches!(p.parent(), Comp::Event | Comp::Todo)
                && [
                    "DTSTART",
                    "DTEND",
                    "DUE",
                    "EXDATE",
                    "RECURRENCE-ID",
                    "COMPLETED",
                ]
                .iter()
                .any(|n| p.is(n))
            {
                let when = p.when().unwrap_or_else(|| panic!("{}: {p:?}", f.name));
                kinds.insert(match when {
                    When::Date(_) => "date",
                    When::Floating(_) => "floating",
                    When::Utc(_) => "utc",
                    When::Zoned(..) => "zoned",
                });
                if let Some(id) = when.tzid() {
                    zoned.push((id.to_owned(), *when.local()));
                }
            }
            escapes += usize::from(p.value().contains('\\'));
            long |= unescape(p.value()).starts_with("A long description that goes on and on so that the line has to be folded by the writer, at least once, somewhere around the seventy-fifth octet, with \u{fc}mlauts and commas, to be sure.");
            Ok(())
        };
        reader.feed(&f.bytes, sink).unwrap();
        reader.finish(sink).unwrap();
        folds += f.bytes.windows(3).filter(|w| w == b"\r\n ").count();
        for (id, _) in zoned {
            assert!(reader.zones().resolve(&id).is_some(), "{}: {id}", f.name);
        }
    }
    assert_eq!(
        kinds.into_iter().collect::<Vec<_>>(),
        ["date", "utc", "zoned"],
        "no floating time in what seed.py writes"
    );
    assert!(escapes > 3 && folds > 3 && long);
}

/// The `calendar-data` objects of a `multistatus` answer, read in pieces of `size` through the xml scanner into this reader: as the connectors do.
fn through_xml(answer: &[u8], size: usize) -> Vec<Vec<String>> {
    let mut scanner = xml::Scanner::new(ITEM_MAX);
    let mut reader = Reader::new(ITEM_MAX);
    let (mut objects, mut current) = (Vec::new(), Vec::new());
    let sink = &mut |e: xml::Event<'_>| {
        let inner = &mut |ev: Event<'_>| {
            current.push(line(&ev));
            Ok(())
        };
        match e {
            xml::Event::DataStart => reader.reset(),
            xml::Event::Data(s) => reader.feed(s.as_bytes(), inner).map_err(|_| Reject)?,
            xml::Event::DataEnd => {
                reader.finish(inner).map_err(|_| Reject)?;
                objects.push(std::mem::take(&mut current));
            }
            _ => {}
        }
        Ok(())
    };
    for piece in answer.chunks(size) {
        scanner.feed(piece, sink).unwrap();
    }
    scanner.finish().unwrap();
    objects
}

#[test]
fn objects_come_through_the_xml_scanner_in_pieces_of_any_size() {
    for name in [
        "radicale/multiget.xml",
        "radicale/multiget_escaped.xml",
        "rfc/multiget_cdata.xml",
    ] {
        let answer = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/text/tests/fixtures")
                .join(name),
        )
        .unwrap();
        let whole = through_xml(&answer, answer.len());
        assert!(!whole.is_empty(), "{name}");
        for size in [1, 2, 7, 64, 255] {
            assert_eq!(through_xml(&answer, size), whole, "{name} in {size}");
        }
        for object in &whole {
            assert!(
                object.first().is_some_and(|l| l.starts_with("<Calendar"))
                    && object.iter().any(|l| l.contains(" SUMMARY ")),
                "{name}"
            );
        }
    }
    let multiget = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/text/tests/fixtures/radicale/multiget.xml"),
    )
    .unwrap();
    let objects = through_xml(&multiget, 33);
    assert!(objects[0]
        .iter()
        .any(|l| l.starts_with("Event DTSTART [TZID=Europe/Berlin] 20261110T090000 ")));
    assert!(objects[0]
        .iter()
        .any(|l| l.starts_with("Event SUMMARY [] Dentist ")));
}

/// Success is the same in any pieces, and so is what it gave (the lines and their places); a failure is a failure.
fn agrees(bytes: &[u8], cuts: &[usize]) -> Result<(), TestCaseError> {
    let whole = read(bytes);
    let split = read_with(&split_at(bytes, cuts), ITEM_MAX);
    match (&whole.1, &split.1) {
        (Ok(()), Ok(())) => prop_assert_eq!(whole.0, split.0),
        (Err(_), Err(_)) => {}
        (a, b) => prop_assert!(false, "whole {a:?} but in pieces {b:?}"),
    }
    Ok(())
}

/// Lines of the vocabulary of an object, in any order and any mix.
fn soup() -> impl Strategy<Value = Vec<u8>> {
    const WORDS: [&str; 29] = [
        "BEGIN:VCALENDAR",
        "END:VCALENDAR",
        "BEGIN:VEVENT",
        "END:VEVENT",
        "BEGIN:VTIMEZONE",
        "END:VTIMEZONE",
        "BEGIN:STANDARD",
        "END:STANDARD",
        "BEGIN:DAYLIGHT",
        "END:DAYLIGHT",
        "TZID",
        "TZOFFSETTO:+0100",
        "TZOFFSETFROM:-0530",
        "DTSTART:20261110T090000",
        "RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU",
        ";",
        "=",
        ":",
        "\"",
        ",",
        " ",
        "\r\n",
        "\n",
        "\t",
        "\\",
        "X-A",
        "DTSTART;TZID=",
        "\r",
        "\u{e9}",
    ];
    prop::collection::vec(prop::sample::select(WORDS.to_vec()), 0..60)
        .prop_map(|w| w.concat().into_bytes())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn any_cut_of_a_fixture_gives_the_same_events_and_places(which in 0..all().len(), cuts in cuts()) {
        let bytes = &all()[which].bytes;
        prop_assert_eq!(read_with(&split_at(bytes, &cuts), ITEM_MAX), read(bytes));
    }

    #[test]
    fn a_damaged_fixture_is_an_error_or_the_same_in_any_pieces(
        which in 0..all().len(),
        edits in prop::collection::vec((any::<usize>(), any::<u8>(), any::<u8>()), 1..6),
        cuts in cuts(),
    ) {
        agrees(&mutated(&all()[which].bytes, &edits), &cuts)?;
    }

    #[test]
    fn damage_made_of_syntax_characters_is_found_the_same_way(
        which in 0..all().len(),
        edits in prop::collection::vec((any::<usize>(), any::<u8>(), prop::sample::select(b";:=\",\\ \t\r\n\xc3\xa9-X".to_vec())), 1..8),
        cuts in cuts(),
    ) {
        agrees(&mutated(&all()[which].bytes, &edits), &cuts)?;
    }

    #[test]
    fn soup_of_the_words_of_an_object_never_panics_and_agrees_in_pieces(bytes in soup(), cuts in cuts()) {
        agrees(&bytes, &cuts)?;
    }

    #[test]
    fn any_bytes_in_any_pieces_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..300), cuts in cuts()) {
        agrees(&bytes, &cuts)?;
    }

    #[test]
    fn an_object_is_refused_exactly_when_it_is_over_the_bound(which in 0..all().len(), cuts in cuts()) {
        let bytes = &all()[which].bytes;
        let pieces = split_at(bytes, &cuts);
        prop_assert_eq!(read_with(&pieces, bytes.len()).1, Ok(()));
        prop_assert_eq!(read_with(&pieces, bytes.len() - 1).1, Err(Error::TooLong));
    }

    #[test]
    fn a_value_folded_anywhere_in_any_pieces_reads_back_whole(
        value in "\\PC{0,150}",
        folds in prop::collection::vec((any::<usize>(), 0..4usize), 0..8),
        cuts in cuts(),
    ) {
        let mut text = value.clone().into_bytes();
        let mut at: Vec<_> = folds.iter().map(|(p, s)| (p % (text.len() + 1), *s)).collect();
        at.sort_unstable_by(|a, b| b.cmp(a));
        for (p, style) in at {
            text.splice(p..p, [&b"\r\n "[..], b"\n ", b"\r\n\t", b"\n\t"][style].iter().copied());
        }
        let object = [&b"BEGIN:VCALENDAR\r\nX-V:"[..], &text, b"\r\nEND:VCALENDAR\r\n"].concat();
        let mut got = None;
        let mut reader = Reader::new(ITEM_MAX);
        let sink = &mut |e: Event<'_>| {
            if let Event::Property(p) = e {
                got = Some(p.value().to_owned());
            }
            Ok(())
        };
        for piece in split_at(&object, &cuts) {
            reader.feed(piece, sink).unwrap();
        }
        reader.finish(sink).unwrap();
        prop_assert_eq!(got, Some(value));
    }

    #[test]
    fn parameter_values_in_quotes_read_back_whatever_they_hold(
        name in "[A-Za-z][A-Za-z0-9-]{0,12}",
        values in prop::collection::vec("[a-z0-9:;,= /@.]{0,12}", 1..4),
        cuts in cuts(),
    ) {
        let quoted: Vec<String> = values.iter().map(|v| format!("\"{v}\"")).collect();
        let object = event(&format!("X;{name}={}:val", quoted.join(",")));
        let (found, result) = read_with(&split_at(&object, &cuts), ITEM_MAX);
        prop_assert_eq!(result, Ok(()));
        prop_assert!(found[2].starts_with(&format!("Event X [{name}={}] val ", values.join("|"))), "{}", found[2]);
    }
}

#[test]
fn nextcloud_objects_come_through_the_scanner_whole_in_pieces_of_any_size() {
    let answer = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/connect/tests/fixtures/caldav/nextcloud/73-multiget_all.body.xml"),
    )
    .unwrap();
    let whole = through_xml(&answer, answer.len());
    assert_eq!(whole.len(), 8);
    for size in [1, 2, 7, 64, 255] {
        assert_eq!(through_xml(&answer, size), whole, "in {size}");
    }
    let has = |needle: &str| {
        whole
            .iter()
            .any(|object| object.iter().any(|l| l.starts_with(needle)))
    };
    assert!(
        has("Event SUMMARY [] Caf\u{e9} \u{2615} & <b>bold</b> "),
        "XML entities and non-ASCII text are the object's own"
    );
    assert!(has("Event UID [] t038-a&b<c>@nota.test "));
    assert!(
        has("Event DTSTART [TZID=W. Europe Standard Time] 20261112T140000 "),
        "a Windows zone name is kept as written"
    );
    assert!(has("Timezone TZID [] W. Europe Standard Time "));
    assert!(has("Event DTSTART [] 20261109T100000 "), "a floating start");
    assert!(has(
        "Event RECURRENCE-ID [TZID=Europe/Berlin] 20261116T180000 "
    ));
    assert!(has("Event EXDATE [TZID=Europe/Berlin] 20261123T180000 "));
    assert_eq!(
        whole
            .iter()
            .flatten()
            .filter(|l| l.starts_with("Alarm X-NOTA [] 1 "))
            .count(),
        1,
        "the marker is read back from the server's copy"
    );
}
