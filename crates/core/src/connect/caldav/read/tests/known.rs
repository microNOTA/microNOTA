// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The table of links the read compares with.

use super::super::{Known, KnownLink, NoLinks, Table, Versions};

fn link(id: &str, version: &str, occ: Option<&str>) -> KnownLink {
    KnownLink {
        id: id.to_owned(),
        version: version.to_owned(),
        occ: occ.map(str::to_owned),
    }
}

#[test]
fn links_are_found_by_the_decoded_address_whatever_the_order_they_were_given_in() {
    let table = Versions::new([
        ("/c/z.ics".to_owned(), link("z", "1", None)),
        ("/c/caf%C3%A9.ics".to_owned(), link("cafe", "2", None)),
        ("/c/s.ics".to_owned(), link("s", "3", Some("a"))),
        ("/c/s.ics".to_owned(), link("s", "3", Some("b"))),
    ]);
    assert_eq!(table.len(), 4);
    assert_eq!(table.links("/c/café.ics"), [link("cafe", "2", None)]);
    assert_eq!(table.links("/c/caf%c3%a9.ics"), [link("cafe", "2", None)]);
    assert_eq!(table.links("/c/s.ics").len(), 2);
    assert!(
        table.links("/c/s").is_empty(),
        "a prefix is not the address"
    );
    assert!(table.links("/c/s.ics2").is_empty());
    assert!(
        table.links("/c/%zz").is_empty(),
        "a bad escape matches nothing"
    );
}

#[test]
fn an_address_that_does_not_decode_is_left_out() {
    let table = Versions::new([("/c/%zz.ics".to_owned(), link("x", "1", None))]);
    assert!(table.is_empty());
}

#[test]
fn nothing_is_known_to_a_first_read() {
    assert!(NoLinks.links("/c/a.ics").is_empty());
}

fn table(rows: &[(&str, KnownLink)]) -> Table {
    let mut table = Table::new();
    for (href, link) in rows {
        table.add(href, link);
    }
    table.sorted()
}

#[test]
fn the_packed_table_answers_as_the_plain_one_does() {
    let rows = [
        ("/c/z.ics", link("z", "1", None)),
        ("/c/caf%C3%A9.ics", link("cafe", "\"2\"", None)),
        ("/c/s.ics", link("s", "3", Some("20261207T100000"))),
        ("/c/s.ics", link("s", "3", Some("20261214T100000"))),
        ("/c/%zz.ics", link("x", "1", None)),
        ("/c/nul.ics", link("a\0b", "1", None)),
    ];
    let packed = table(&rows);
    let plain = Versions::new(rows.iter().map(|(h, l)| ((*h).to_owned(), l.clone())));
    assert_eq!(packed.len(), 4, "a bad escape and a zero byte are left out");
    assert_eq!(plain.len(), 5);
    for href in [
        "/c/z.ics",
        "/c/café.ics",
        "/c/caf%c3%a9.ics",
        "/c/s.ics",
        "/c/s",
        "/c/s.ics2",
        "/c/%zz.ics",
        "/c/nope.ics",
        "",
    ] {
        let mut a = packed.links(href);
        let mut b = plain.links(href);
        a.sort_by(|x, y| x.occ.cmp(&y.occ));
        b.sort_by(|x, y| x.occ.cmp(&y.occ));
        assert_eq!(a, b, "{href}");
    }
    assert_eq!(packed.links("/c/s.ics").len(), 2);
    assert!(table(&[]).links("/c/z.ics").is_empty());
}

#[test]
fn a_thousand_links_cost_their_text_in_two_blocks() {
    let mut packed = Table::new();
    for n in 0..3_000 {
        packed.add(
            &format!(
                "/remote.php/dav/calendars/greg/personal/{n:08}-0000-4000-8000-000000000000.ics"
            ),
            &link(
                &format!("{n:08}-0000-4000-8000-000000000000"),
                "\"3f9a1c2255aa\"",
                None,
            ),
        );
    }
    let packed = packed.sorted();
    assert_eq!(packed.len(), 3_000);
    // about 130 B a link here (address 80, id 36, version 14, one terminator each and the index), not four strings of 24 B
    // of header and a block each
    assert!(
        packed.bytes() / 3_000 < 140,
        "{} B a link",
        packed.bytes() / 3_000
    );
    assert_eq!(
        packed
            .links(
                "/remote.php/dav/calendars/greg/personal/00002999-0000-4000-8000-000000000000.ics"
            )
            .len(),
        1
    );
    assert_eq!(
        format!("{packed:?}"),
        format!("Table(3000 links, {} B)", packed.bytes())
    );
}

#[test]
fn a_shared_table_is_known_too() {
    let shared = std::sync::Arc::new(table(&[("/c/a.ics", link("a", "1", None))]));
    assert_eq!(shared.links("/c/a.ics").len(), 1);
}
