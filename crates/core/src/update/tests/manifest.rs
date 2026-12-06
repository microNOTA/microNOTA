// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! GitHub's list kept to what the device needs whatever the pieces, the manifest of format 2 and
//! what it refuses, the offer's rules one by one, the page's list. The fixtures are in crates/core/tests/fixtures/update/README.txt.

use crate::params::{UpdateChannel, K_BOARD_ID, P_UPD_LIST};
use crate::time::UnixSecs;
use crate::update::manifest::json::{Event, JsonError, Tokenizer, MAX_DEPTH, MAX_TEXT};
use crate::update::manifest::releases::{ListError, ListReader, Release, MAX_KEPT};
use crate::update::manifest::{
    offer, page_list, Device, Manifest, ManifestError, ManifestReader, Ota, Refusal, Relation,
    Unreachable, CHIP,
};
use crate::update::version::Version;

const LIST: &[u8] = include_bytes!("../../../tests/fixtures/update/github-releases.json");
const MANIFEST: &[u8] = include_bytes!("../../../tests/fixtures/update/manifest-2.json");

pub(super) fn read_list(bytes: &[u8], chunk: usize) -> Result<Vec<Release>, ListError> {
    let mut reader = ListReader::new();
    for piece in bytes.chunks(chunk.max(1)) {
        reader.feed(piece)?;
    }
    reader.finish()
}

pub(super) fn read_manifest(bytes: &[u8], chunk: usize) -> Result<Manifest, ManifestError> {
    let mut reader = ManifestReader::new();
    for piece in bytes.chunks(chunk.max(1)) {
        reader.feed(piece)?;
    }
    reader.finish()
}

fn v(text: &str) -> Version {
    Version::parse(text).unwrap_or_else(|e| panic!("{text}: {e:?}"))
}

/// A release object of the documented shape with both assets (manifest 100 B, firmware 1000 B).
fn release_json(tag: &str, draft: bool, prerelease: bool) -> String {
    format!(
        r#"{{"tag_name":"{tag}","draft":{draft},"prerelease":{prerelease},"assets":[
        {{"name":"manifest.json","browser_download_url":"https://h/{tag}/manifest.json","size":100,"state":"uploaded"}},
        {{"name":"FIRMWARE.BIN","browser_download_url":"https://h/{tag}/FIRMWARE.BIN","size":1000,"state":"uploaded"}}]}}"#
    )
}

fn list_json(items: &[String]) -> String {
    format!("[{}]", items.join(","))
}

pub(super) fn releases(items: &[(&str, bool)]) -> Vec<Release> {
    let items: Vec<String> = items
        .iter()
        .map(|(tag, pre)| release_json(tag, false, *pre))
        .collect();
    read_list(list_json(&items).as_bytes(), 4096).expect("a good list")
}

pub(super) fn manifest_of(r: &Release) -> Manifest {
    Manifest {
        version: r.version.clone(),
        board: K_BOARD_ID.into(),
        chip: CHIP.into(),
        ota: Ota {
            size: r.firmware.size,
            sha256: [7; 32],
            data_generation: 1,
            min_updater: 1,
        },
    }
}

fn device() -> Device<'static> {
    Device::this(1, 1)
}

// --- GitHub's list ------------------------------------------------------------------------

#[test]
fn the_documented_list_keeps_only_what_the_device_needs() {
    let list = read_list(LIST, LIST.len()).expect("the fixture parses");
    let tags: Vec<&str> = list.iter().map(|r| r.tag.as_str()).collect();
    assert_eq!(
        tags,
        ["v0.3.0-rc.1", "v0.2.0", "v0.1.0"],
        "the draft, the release without manifest.json and the http one are skipped"
    );
    let r = &list[1];
    assert_eq!(r.version, v("0.2.0"));
    assert_eq!(r.name.as_deref(), Some("microNOTA 0.2.0 é🚀"));
    assert!(!r.prerelease && list[0].prerelease);
    assert_eq!(r.published, Some(UnixSecs::new(1_793_523_720)));
    assert_eq!(
        r.notes_url.as_deref(),
        Some("https://github.com/microNOTA/microNOTA/releases/tag/v0.2.0")
    );
    assert_eq!(
        r.manifest.url,
        "https://github.com/microNOTA/microNOTA/releases/download/v0.2.0/manifest.json"
    );
    assert_eq!((r.manifest.size, r.firmware.size), (2411, 4_400_000));
    assert!(r.firmware.url.ends_with("/v0.2.0/FIRMWARE.BIN"));
}

#[test]
fn the_list_is_the_same_in_pieces_of_any_size() {
    let whole = read_list(LIST, LIST.len()).expect("whole");
    for chunk in [1, 2, 3, 7, 64, 255, 4096] {
        assert_eq!(read_list(LIST, chunk).as_ref(), Ok(&whole), "chunk {chunk}");
    }
}

#[test]
fn drafts_and_incomplete_releases_are_skipped() {
    let ok = release_json("v1.0.0", false, false);
    let items = [
        release_json("v1.1.0", true, false),
        r#"{"tag_name":"v1.2.0","prerelease":false,"assets":[]}"#.into(),
        r#"{"tag_name":"v1.3.0","draft":false,"assets":[]}"#.into(),
        ok.replace("\"draft\":false,", ""),
        ok.replace("\"prerelease\":false,", ""),
        ok.replace("manifest.json", "other.json"),
        ok.replace("FIRMWARE.BIN", "firmware.bin"),
        ok.replace("tag_name\":\"v1.0.0", "tag_name\":\"nightly"),
        ok.replace("\"state\":\"uploaded\"", "\"state\":\"open\""),
        ok.replace("\"size\":100,", "\"size\":0,"),
        ok.replace("\"size\":100,", "\"size\":70000,"),
        ok.replace("\"size\":1000,", "\"size\":-5,"),
        ok.replace("\"draft\":false", "\"draft\":\"false\""),
        ok.replace("https://h/v1.0.0/manifest", "http://h/v1.0.0/manifest"),
        ok.replace("https://h/v1.0.0/FIRMWARE", "https://h/v1.0.0/\\\"FIRMWARE"),
        ok.clone(),
    ];
    let got = read_list(list_json(&items).as_bytes(), 5).expect("a list");
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].tag, "v1.0.0");
}

#[test]
fn a_release_without_a_name_date_or_notes_link_still_counts() {
    let json = release_json("v1.0.0", false, false).replace(
        "{\"tag_name\"",
        "{\"name\":null,\"published_at\":null,\"html_url\":\"ftp://x\",\"tag_name\"",
    );
    let got = read_list(list_json(&[json]).as_bytes(), 3).expect("a list");
    assert_eq!(got.len(), 1);
    assert_eq!(
        (&got[0].name, got[0].published, &got[0].notes_url),
        (&None, None, &None)
    );
}

#[test]
fn published_times_are_real_dates_or_nothing() {
    let at = |t: &str| {
        let json = release_json("v1.0.0", false, false).replace(
            "{\"tag_name\"",
            &format!("{{\"published_at\":\"{t}\",\"tag_name\""),
        );
        read_list(list_json(&[json]).as_bytes(), 9).expect("a list")[0].published
    };
    assert_eq!(
        at("2024-02-29T23:59:59Z"),
        Some(UnixSecs::new(1_709_251_199))
    );
    for bad in [
        "2023-02-29T00:00:00Z",
        "2024-04-31T00:00:00Z",
        "2024-13-01T00:00:00Z",
        "2024-00-10T00:00:00Z",
        "2024-01-01T24:00:00Z",
        "2024-01-01T00:60:00Z",
        "2024-01-01 00:00:00Z",
        "2024-01-01T00:00:00+01:00",
        "2024-01-0aT00:00:00Z",
        "",
    ] {
        assert_eq!(at(bad), None, "{bad}");
    }
}

#[test]
fn escapes_in_keys_and_texts_are_decoded() {
    let json = release_json("v1.0.0", false, false).replace(
        "\"tag_name\":\"v1.0.0\"",
        "\"tag\\u005fname\":\"v1\\u002e0\\u002e\\u0030\",\"name\":\"a\\n\\\"b\\\" \\ud83d\\ude80 \\u00e9 a\\/b\"",
    );
    let got = read_list(list_json(&[json]).as_bytes(), 1).expect("a list");
    assert_eq!(got[0].tag, "v1.0.0");
    assert_eq!(got[0].name.as_deref(), Some("a\n\"b\" 🚀 é a/b"));
}

#[test]
fn only_the_first_asset_of_a_name_counts() {
    let json = release_json("v1.0.0", false, false).replace(
        "]}",
        r#",{"name":"manifest.json","browser_download_url":"https://evil/m.json","size":5}]}"#,
    );
    let got = read_list(list_json(&[json]).as_bytes(), 8).expect("a list");
    assert_eq!(got[0].manifest.url, "https://h/v1.0.0/manifest.json");
}

#[test]
fn what_is_not_a_list_is_refused() {
    for (text, why) in [
        (
            r#"{"message":"Not Found","status":"404"}"#,
            ListError::NotAList,
        ),
        (r#""text""#, ListError::NotAList),
        ("17", ListError::NotAList),
        ("[", ListError::Json(JsonError::Truncated)),
        ("", ListError::Json(JsonError::Truncated)),
        ("[] []", ListError::Json(JsonError::Syntax)),
        ("[{]", ListError::Json(JsonError::Syntax)),
        ("[1,]", ListError::Json(JsonError::Syntax)),
        (r#"[{"a" 1}]"#, ListError::Json(JsonError::Syntax)),
        (r#"["\ud83d"]"#, ListError::Json(JsonError::Escape)),
        (r#"["\x"]"#, ListError::Json(JsonError::Escape)),
        ("[01]", ListError::Json(JsonError::Syntax)),
        ("[tru]", ListError::Json(JsonError::Syntax)),
    ] {
        assert_eq!(read_list(text.as_bytes(), 2), Err(why), "{text}");
    }
    assert_eq!(read_list(b"[]", 1), Ok(vec![]));
    assert_eq!(
        read_list(b"[\"\xff\"]", 3),
        Err(ListError::Json(JsonError::Utf8))
    );
}

#[test]
fn the_list_is_bounded() {
    let many: Vec<String> = (0..100)
        .map(|i| release_json(&format!("v1.0.{i}"), false, false))
        .collect();
    let got = read_list(list_json(&many).as_bytes(), 4096).expect("a list");
    assert_eq!(got.len(), MAX_KEPT);
    assert_eq!(got[0].tag, "v1.0.0");

    let deep = format!("{}{}", "[".repeat(MAX_DEPTH + 1), "]".repeat(MAX_DEPTH + 1));
    assert_eq!(
        read_list(deep.as_bytes(), 7),
        Err(ListError::Json(JsonError::Depth))
    );
    let level = "[".repeat(MAX_DEPTH) + &"]".repeat(MAX_DEPTH);
    assert!(
        read_list(level.as_bytes(), 7).is_ok(),
        "exactly MAX_DEPTH is fine"
    );

    let huge_note = release_json("v1.0.0", false, false).replace(
        "{\"tag_name\"",
        &format!("{{\"body\":\"{}\",\"tag_name\"", "x".repeat(300_000)),
    );
    assert_eq!(
        read_list(list_json(&[huge_note]).as_bytes(), 4096).map(|l| l.len()),
        Ok(1)
    );
    let too_big = "[".to_owned() + &" ".repeat(600_000) + "]";
    assert_eq!(
        read_list(too_big.as_bytes(), 4096),
        Err(ListError::Json(JsonError::TooLarge))
    );
}

#[test]
fn a_long_text_is_not_kept() {
    let long = "n".repeat(MAX_TEXT + 1);
    let named = release_json("v1.0.0", false, false).replace(
        "{\"tag_name\"",
        &format!("{{\"name\":\"{long}\",\"tag_name\""),
    );
    let got = read_list(list_json(&[named]).as_bytes(), 100).expect("a list");
    assert_eq!((got.len(), &got[0].name), (1, &None));
    let tagged = release_json(&format!("v{long}"), false, false);
    assert!(read_list(list_json(&[tagged]).as_bytes(), 100)
        .expect("a list")
        .is_empty());
    let keyed = release_json("v1.0.0", false, false)
        .replace("\"tag_name\"", &format!("\"{long}\":1,\"tag_name\""));
    assert_eq!(
        read_list(list_json(&[keyed]).as_bytes(), 100).map(|l| l.len()),
        Ok(1)
    );
}

#[test]
fn the_tokenizer_poisons_itself_after_an_error() {
    let mut tok = Tokenizer::new(1000);
    let mut seen = Vec::new();
    let mut sink = |e: Event<'_>| seen.push(format!("{e:?}"));
    assert_eq!(tok.feed(b"[1,", &mut sink), Ok(()));
    assert_eq!(tok.feed(b"}", &mut sink), Err(JsonError::Syntax));
    assert_eq!(tok.feed(b"]", &mut sink), Err(JsonError::Syntax));
    assert_eq!(tok.finish(&mut sink), Err(JsonError::Syntax));
    assert_eq!(seen, ["ArrStart", "Num(Some(1))"]);
}

#[test]
fn numbers_come_as_an_integer_or_nothing() {
    let mut nums = Vec::new();
    let mut tok = Tokenizer::new(1000);
    let text = b"[0,12,-3,1.5,2e3,18446744073709551615,18446744073709551616,0.0,-0]";
    let mut sink = |e: Event<'_>| {
        if let Event::Num(n) = e {
            nums.push(n);
        }
    };
    tok.feed(text, &mut sink).expect("valid");
    tok.finish(&mut sink).expect("complete");
    assert_eq!(
        nums,
        [
            Some(0),
            Some(12),
            None,
            None,
            None,
            Some(u64::MAX),
            None,
            None,
            None
        ]
    );
}

// --- The manifest -------------------------------------------------------------------------

#[test]
fn the_manifest_keeps_format_version_board_chip_and_ota() {
    let m = read_manifest(MANIFEST, MANIFEST.len()).expect("the fixture parses");
    assert_eq!(m.version, v("0.1.0"));
    assert_eq!((m.board.as_str(), m.chip.as_str()), (K_BOARD_ID, CHIP));
    assert_eq!(m.ota.size, 8192, "the app part's size is not the ota's");
    assert_eq!(m.ota.data_generation, 1);
    assert_eq!(m.ota.min_updater, 1);
    assert_eq!(m.ota.sha256[0], 0xe9);
    assert_eq!(m.ota.sha256[31], 0x9c);
    for chunk in [1, 5, 100, 4096] {
        assert_eq!(
            read_manifest(MANIFEST, chunk).as_ref(),
            Ok(&m),
            "chunk {chunk}"
        );
    }
}

fn manifest_text(edit: impl Fn(String) -> String) -> String {
    edit(String::from_utf8(MANIFEST.to_vec()).expect("utf-8"))
}

/// The first `from` after the `ota` object's key: the parts above it carry the same names.
fn ota_edit(from: &str, to: &str) -> String {
    manifest_text(|t| {
        let at = t.find("\"ota\": {").expect("the ota object");
        format!("{}{}", &t[..at], t[at..].replacen(from, to, 1))
    })
}

#[test]
fn a_manifest_without_the_fields_is_ignored() {
    let top = [
        ("\"format\": 2", "format"),
        ("\"version\": \"0.1.0\"", "version"),
        ("\"board\":", "board"),
        ("\"chip\":", "chip"),
        ("\"ota\":", "ota.file"),
    ];
    for (needle, why) in top {
        let renamed = manifest_text(|t| t.replacen(needle, &needle.replacen('"', "\"x_", 1), 1));
        assert_eq!(
            read_manifest(renamed.as_bytes(), 9),
            Err(ManifestError::Field(why)),
            "{needle}"
        );
    }
    let ota = [
        ("\"file\":", "ota.file"),
        ("\"size\":", "ota.size"),
        ("\"sha256\":", "ota.sha256"),
        ("\"data_generation\":", "ota.data_generation"),
        ("\"min_updater\":", "ota.min_updater"),
    ];
    for (needle, why) in ota {
        let renamed = ota_edit(needle, &needle.replacen('"', "\"x_", 1));
        assert_eq!(
            read_manifest(renamed.as_bytes(), 9),
            Err(ManifestError::Field(why)),
            "{needle}"
        );
    }
}

#[test]
fn a_manifest_with_a_wrong_value_is_ignored() {
    let edit = |from: &str, to: &str| manifest_text(|t| t.replacen(from, to, 1));
    for (text, why) in [
        (edit("\"format\": 2", "\"format\": 1"), "format"),
        (edit("\"format\": 2", "\"format\": \"2\""), "format"),
        (edit("\"format\": 2", "\"format\": 3"), "format"),
        (edit("\"0.1.0\"", "\"v0.1.0\""), "version"),
        (edit("\"0.1.0\"", "\"0.1\""), "version"),
        (edit("\"chip\": \"esp32s3\"", "\"chip\": \"\""), "chip"),
        (edit("\"chip\": \"esp32s3\"", "\"chip\": 9"), "chip"),
        (ota_edit("\"FIRMWARE.BIN\"", "\"UPDATER.BIN\""), "ota.file"),
        (ota_edit("\"size\": 8192", "\"size\": 0"), "ota.size"),
        (ota_edit("\"size\": 8192", "\"size\": -1"), "ota.size"),
        (ota_edit("\"e972", "\"e97"), "ota.sha256"),
        (ota_edit("\"e972", "\"g972"), "ota.sha256"),
        (
            ota_edit("\"data_generation\": 1", "\"data_generation\": 4294967296"),
            "ota.data_generation",
        ),
        (
            ota_edit("\"min_updater\": 1", "\"min_updater\": 1.5"),
            "ota.min_updater",
        ),
        (edit("\"ota\": {", "\"ota\": [1], \"x\": {"), "ota.file"),
    ] {
        assert_eq!(
            read_manifest(text.as_bytes(), 17),
            Err(ManifestError::Field(why)),
            "{why}"
        );
    }
    assert_eq!(read_manifest(b"[]", 1), Err(ManifestError::Shape));
    assert_eq!(read_manifest(b"7", 1), Err(ManifestError::Shape));
    assert_eq!(read_manifest(b"\"x\"", 1), Err(ManifestError::Shape));
    assert_eq!(
        read_manifest(b"{\"format\":2", 1),
        Err(ManifestError::Json(JsonError::Truncated))
    );
}

#[test]
fn fields_of_other_objects_do_not_count() {
    let text = manifest_text(|t| {
        t.replacen(
            "\"updater\": {",
            "\"updater\": { \"size\": 5, \"min_updater\": 9, \"data_generation\": 9, \"x\": [{\"size\": 3}],",
            1,
        )
    });
    let m = read_manifest(text.as_bytes(), 11).expect("still good");
    assert_eq!(
        (m.ota.size, m.ota.min_updater, m.ota.data_generation),
        (8192, 1, 1)
    );
}

// --- fit ----------------------------------------------------------------------------------

#[test]
fn a_manifest_fits_by_board_chip_updater_and_data_generation() {
    let r = &releases(&[("v1.0.0", false)])[0];
    let good = manifest_of(r);
    assert_eq!(good.fit(r, &device()), Ok(()));

    let mut m = good.clone();
    m.board = "other-board".into();
    assert_eq!(m.fit(r, &device()), Err(Refusal::Board));
    let mut m = good.clone();
    m.chip = "esp32".into();
    assert_eq!(m.fit(r, &device()), Err(Refusal::Chip));
    let mut m = good.clone();
    m.version = v("1.0.1");
    assert_eq!(m.fit(r, &device()), Err(Refusal::Inconsistent));
    let mut m = good.clone();
    m.ota.size += 1;
    assert_eq!(m.fit(r, &device()), Err(Refusal::Inconsistent));

    let mut m = good.clone();
    m.ota.min_updater = 2;
    assert_eq!(m.fit(r, &Device::this(1, 1)), Err(Refusal::UpdaterTooOld));
    assert_eq!(
        m.fit(r, &Device::this(2, 1)),
        Ok(()),
        "B at the needed version is enough"
    );
    assert_eq!(m.fit(r, &Device::this(3, 1)), Ok(()));

    let mut m = good;
    m.ota.data_generation = 2;
    assert_eq!(m.fit(r, &Device::this(1, 3)), Err(Refusal::DataGeneration));
    assert_eq!(
        m.fit(r, &Device::this(1, 2)),
        Ok(()),
        "the same generation reads the data"
    );
    assert_eq!(
        m.fit(r, &Device::this(1, 1)),
        Ok(()),
        "a newer generation is fine"
    );
}

// --- the offer ----------------------------------------------------------------------------

/// Runs `offer` and returns the version offered and the tags whose manifests it fetched.
fn run_offer(
    list: &[Release],
    channel: UpdateChannel,
    running: &str,
    failed: &[&str],
    device: &Device<'_>,
    tweak: impl Fn(&mut Manifest),
) -> (Option<String>, Vec<String>) {
    let failed: Vec<Version> = failed.iter().map(|f| v(f)).collect();
    let mut fetched = Vec::new();
    let got = offer(list, channel, &v(running), &failed, device, |r| {
        fetched.push(r.tag.clone());
        let mut m = manifest_of(r);
        tweak(&mut m);
        Ok(Some(m))
    })
    .expect("reachable");
    (got.map(|o| o.release.version.to_string()), fetched)
}

fn tags() -> Vec<Release> {
    releases(&[
        ("v0.1.0", false),
        ("v0.3.0", false),
        ("v0.2.0", false),
        ("v0.4.0-rc.1", true),
    ])
}

#[test]
fn the_newest_release_newer_than_the_running_one_is_offered() {
    let list = tags();
    let (got, fetched) = run_offer(
        &list,
        UpdateChannel::Stable,
        "0.1.0",
        &[],
        &device(),
        |_| {},
    );
    assert_eq!(got.as_deref(), Some("0.3.0"));
    assert_eq!(fetched, ["v0.3.0"], "the newest first, one fetch");
}

#[test]
fn nothing_newer_means_no_offer_and_no_fetch() {
    let list = tags();
    for running in ["0.3.0", "0.3.1", "1.0.0", "0.3.0+build"] {
        let (got, fetched) = run_offer(
            &list,
            UpdateChannel::Stable,
            running,
            &[],
            &device(),
            |_| {},
        );
        assert_eq!((got, fetched.len()), (None, 0), "running {running}");
    }
    let (got, _) = run_offer(
        &list,
        UpdateChannel::Stable,
        "0.2.9",
        &[],
        &device(),
        |_| {},
    );
    assert_eq!(got.as_deref(), Some("0.3.0"));
}

#[test]
fn a_release_marked_failed_is_not_offered_again() {
    let list = tags();
    let (got, fetched) = run_offer(
        &list,
        UpdateChannel::Stable,
        "0.1.0",
        &["0.3.0"],
        &device(),
        |_| {},
    );
    assert_eq!(got.as_deref(), Some("0.2.0"));
    assert_eq!(fetched, ["v0.2.0"], "a failed one is not even fetched");
    let (got, _) = run_offer(
        &list,
        UpdateChannel::Stable,
        "0.1.0",
        &["0.3.0", "0.2.0"],
        &device(),
        |_| {},
    );
    assert_eq!(got, None);
}

#[test]
fn a_release_that_does_not_fit_gives_way_to_the_next_one() {
    let list = tags();
    type Tweak = fn(&mut Manifest);
    let cases: [(&str, Tweak, Device<'static>); 6] = [
        ("board", |m| m.board = "x".into(), device()),
        ("chip", |m| m.chip = "x".into(), device()),
        ("updater", |m| m.ota.min_updater = 2, device()),
        (
            "data generation",
            |m| m.ota.data_generation = 0,
            Device::this(1, 1),
        ),
        ("size", |m| m.ota.size += 1, device()),
        ("version", |m| m.version = v("9.9.9"), device()),
    ];
    for (name, tweak, dev) in cases {
        let (got, fetched) = run_offer(&list, UpdateChannel::Stable, "0.1.0", &[], &dev, |m| {
            if m.version == v("0.3.0") {
                tweak(m);
            }
        });
        assert_eq!(got.as_deref(), Some("0.2.0"), "{name}");
        assert_eq!(fetched, ["v0.3.0", "v0.2.0"], "{name}");
    }
}

#[test]
fn an_ignored_manifest_is_skipped_and_no_answer_stops_the_look() {
    let list = tags();
    let mut asked = Vec::new();
    let got = offer(
        &list,
        UpdateChannel::Stable,
        &v("0.1.0"),
        &[],
        &device(),
        |r| {
            asked.push(r.tag.clone());
            Ok(if r.tag == "v0.3.0" {
                None
            } else {
                Some(manifest_of(r))
            })
        },
    );
    assert_eq!(
        got.map(|o| o.map(|o| o.release.tag)),
        Ok(Some("v0.2.0".into()))
    );
    assert_eq!(asked, ["v0.3.0", "v0.2.0"]);

    let mut asked = 0;
    let got = offer(
        &list,
        UpdateChannel::Stable,
        &v("0.1.0"),
        &[],
        &device(),
        |_| {
            asked += 1;
            Err(Unreachable)
        },
    );
    assert_eq!(
        (got.map(|o| o.map(|o| o.release.tag)), asked),
        (Err(Unreachable), 1)
    );
}

#[test]
fn the_channel_decides_which_releases_count() {
    let list = tags();
    let (stable, _) = run_offer(
        &list,
        UpdateChannel::Stable,
        "0.3.0",
        &[],
        &device(),
        |_| {},
    );
    let (preview, fetched) = run_offer(
        &list,
        UpdateChannel::Preview,
        "0.3.0",
        &[],
        &device(),
        |_| {},
    );
    assert_eq!(stable, None);
    assert_eq!(preview.as_deref(), Some("0.4.0-rc.1"));
    assert_eq!(fetched, ["v0.4.0-rc.1"]);
    // Nothing is cached, so the same list answers the new channel at the next look.
    let (back, _) = run_offer(
        &list,
        UpdateChannel::Stable,
        "0.3.0",
        &[],
        &device(),
        |_| {},
    );
    assert_eq!(back, None);
}

#[test]
fn a_pre_release_version_is_not_stable_even_when_github_says_it_is() {
    let list = releases(&[("v0.5.0-beta.1", false)]);
    let (stable, _) = run_offer(
        &list,
        UpdateChannel::Stable,
        "0.1.0",
        &[],
        &device(),
        |_| {},
    );
    assert_eq!(stable, None);
    let (preview, _) = run_offer(
        &list,
        UpdateChannel::Preview,
        "0.1.0",
        &[],
        &device(),
        |_| {},
    );
    assert_eq!(preview.as_deref(), Some("0.5.0-beta.1"));
}

#[test]
fn a_pre_release_is_older_than_its_release_for_the_offer() {
    let list = releases(&[("v0.3.0", false), ("v0.3.0-rc.1", true)]);
    let (got, _) = run_offer(
        &list,
        UpdateChannel::Preview,
        "0.3.0-rc.1",
        &[],
        &device(),
        |_| {},
    );
    assert_eq!(got.as_deref(), Some("0.3.0"));
    let (got, _) = run_offer(
        &list,
        UpdateChannel::Stable,
        "0.3.0-rc.1",
        &[],
        &device(),
        |_| {},
    );
    assert_eq!(got.as_deref(), Some("0.3.0"));
    let (got, _) = run_offer(
        &list,
        UpdateChannel::Preview,
        "0.3.0",
        &[],
        &device(),
        |_| {},
    );
    assert_eq!(got, None);
}

// --- the page's list ----------------------------------------------------------------------

fn many(count: usize) -> Vec<Release> {
    let items: Vec<(String, bool)> = (0..count).map(|i| (format!("v0.{i}.0"), false)).collect();
    let items: Vec<(&str, bool)> = items.iter().map(|(t, p)| (t.as_str(), *p)).collect();
    releases(&items)
}

#[test]
fn the_page_lists_the_newest_p_upd_list_releases_with_downgrades_marked() {
    let list = many(15);
    let rows = page_list(&list, UpdateChannel::Stable, &v("0.8.0"), &[v("0.12.0")]);
    assert_eq!(rows.len(), P_UPD_LIST);
    let shown: Vec<String> = rows.iter().map(|r| r.release.version.to_string()).collect();
    assert_eq!(
        shown,
        [
            "0.14.0", "0.13.0", "0.12.0", "0.11.0", "0.10.0", "0.9.0", "0.8.0", "0.7.0", "0.6.0",
            "0.5.0"
        ]
    );
    let relations: Vec<Relation> = rows.iter().map(|r| r.relation).collect();
    assert_eq!(relations[..6], [Relation::Newer; 6]);
    assert_eq!(relations[6], Relation::Running);
    assert_eq!(relations[7..], [Relation::Older; 3]);
    let failed: Vec<bool> = rows.iter().map(|r| r.failed).collect();
    assert_eq!(failed.iter().filter(|f| **f).count(), 1);
    assert!(failed[2], "0.12.0 is the failed one");
}

#[test]
fn the_page_list_follows_the_channel_and_repeats_no_version() {
    let list = releases(&[
        ("v0.3.0-rc.1", true),
        ("v0.2.0", false),
        ("v0.2.0", false),
        ("v0.1.0", false),
    ]);
    let versions = |channel| -> Vec<String> {
        page_list(&list, channel, &v("0.2.0"), &[])
            .iter()
            .map(|r| r.release.version.to_string())
            .collect()
    };
    assert_eq!(versions(UpdateChannel::Stable), ["0.2.0", "0.1.0"]);
    assert_eq!(
        versions(UpdateChannel::Preview),
        ["0.3.0-rc.1", "0.2.0", "0.1.0"]
    );
}

#[test]
fn a_release_the_data_cannot_follow_is_refused_with_its_reason_when_picked() {
    let list = releases(&[("v0.1.0", false), ("v0.2.0", false)]);
    let rows = page_list(&list, UpdateChannel::Stable, &v("0.2.0"), &[]);
    let old = rows
        .iter()
        .find(|r| r.relation == Relation::Older)
        .expect("a downgrade row");
    let mut m = manifest_of(old.release);
    m.ota.data_generation = 1;
    assert_eq!(
        m.fit(old.release, &Device::this(1, 2)),
        Err(Refusal::DataGeneration)
    );
    assert_eq!(m.fit(old.release, &Device::this(1, 1)), Ok(()));
}
