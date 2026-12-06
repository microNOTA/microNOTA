// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The published guide `docs/outlet/README.md` kept honest:
//!
//! * every relative link resolves, and so does every anchor to a heading;
//! * every `schema/…`, `examples/…` and `crates/…` path the text names in code exists,
//!   and every schema file is named;
//! * every `json` block is the content of a file of `docs/outlet/examples/` (which the schema tests
//!   of `outlet::tests::conforms` check against the schemas and read back through the wire types);
//! * the format version the first section names is `K_OUT_FORMAT`;
//! * the Limits table equals `params.rs`, row for row.
//!
//! Reads `docs/outlet/README.md`: every relative link and anchor, every `schema/`,
//! `examples/` and `crates/` path named in code, every `json` block equal to a file of
//! `examples/`, the format version and the Limits table against `params.rs`; a new schema file must be named
//! in the guide.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use nota_core::params::{
    K_IMP_HOLD, K_IMP_MAX, K_OUT_ANSWER_MAX, K_OUT_BODY_MAX, K_OUT_FORMAT, K_OUT_TOKEN_MAX,
    K_OUT_URL_MAX, K_OUT_WEB_DELAY, P_API_PAGE, P_API_TOKENS, P_AUTH_LOCK, P_AUTH_MIN,
    P_AUTH_TRIES, P_EXT_REF_MAX, P_OUT_AUDIO_MAX, P_OUT_BATCH, P_OUT_MAX, P_OUT_TEXT_MAX,
    P_OUT_TIMEOUT, P_OUT_TRIES, P_PULL_MAX,
};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn outlet_dir() -> PathBuf {
    repo().join("docs/outlet")
}

fn guide() -> String {
    let path = outlet_dir().join("README.md");
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The lines of the text that are not inside a fenced block, and the blocks (`lang`, body).
fn split(text: &str) -> (String, Vec<(String, String)>) {
    let mut prose = String::new();
    let mut blocks = Vec::new();
    let mut open: Option<(String, String)> = None;
    for line in text.lines() {
        match (&mut open, line.strip_prefix("```")) {
            (None, Some(lang)) => open = Some((lang.trim().to_owned(), String::new())),
            (Some(_), Some(_)) => blocks.extend(open.take()),
            (Some((_, body)), None) => {
                body.push_str(line);
                body.push('\n');
            }
            (None, None) => {
                prose.push_str(line);
                prose.push('\n');
            }
        }
    }
    assert!(open.is_none(), "a fenced block is never closed");
    (prose, blocks)
}

/// GitHub's anchor of a heading: lower case, spaces to hyphens, punctuation dropped.
fn slug(heading: &str) -> String {
    heading
        .trim()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            c if c.is_alphanumeric() => Some(c.to_ascii_lowercase()),
            _ => None,
        })
        .collect()
}

fn anchors(markdown: &str) -> Vec<String> {
    split(markdown)
        .0
        .lines()
        .filter(|l| l.starts_with('#'))
        .map(|l| slug(l.trim_start_matches('#').replace('`', "").as_str()))
        .collect()
}

/// The targets of `[text](target)` in prose.
fn links(prose: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = prose;
    while let Some(at) = rest.find("](") {
        rest = &rest[at + 2..];
        if let Some(end) = rest.find(')') {
            found.push(rest[..end].to_owned());
            rest = &rest[end..];
        }
    }
    found
}

/// The text between backticks, one span at a time.
fn code_spans(prose: &str) -> Vec<String> {
    prose
        .split('`')
        .enumerate()
        .filter(|(i, _)| i % 2 == 1)
        .map(|(_, s)| s.to_owned())
        .collect()
}

#[test]
fn every_relative_link_and_anchor_resolves() {
    let text = guide();
    let (prose, _) = split(&text);
    let own = anchors(&text);
    let all = links(&prose);
    assert!(
        all.len() >= 10,
        "the guide links its own sections and files"
    );
    for target in all {
        if target.starts_with("http://") || target.starts_with("https://") {
            continue;
        }
        let (path, fragment) = match target.split_once('#') {
            Some((p, f)) => (p, Some(f)),
            None => (target.as_str(), None),
        };
        if path.is_empty() {
            let f = fragment.expect("a link to nothing");
            assert!(own.iter().any(|a| a == f), "no heading for #{f}");
            continue;
        }
        let file = outlet_dir().join(path);
        assert!(
            file.exists(),
            "link {target}: {} is not there",
            file.display()
        );
        if let Some(f) = fragment {
            let there = fs::read_to_string(&file).expect("a text file to link into");
            assert!(
                anchors(&there).iter().any(|a| a == f),
                "link {target}: no heading"
            );
        }
    }
}

#[test]
fn every_path_the_text_names_exists_and_every_schema_is_named() {
    let (prose, _) = split(&guide());
    let mut named = 0;
    for span in code_spans(&prose) {
        let rooted = ["schema/", "examples/"]
            .iter()
            .any(|p| span.starts_with(p) && span.ends_with(".json"));
        let repo_path = span.starts_with("crates/");
        if span.contains(['<', '*', ' ']) || !(rooted || repo_path) {
            continue;
        }
        let base = if rooted { outlet_dir() } else { repo() };
        assert!(base.join(&span).exists(), "`{span}` is named but not there");
        named += 1;
    }
    assert!(named >= 20, "the guide names its files ({named})");
    for entry in fs::read_dir(outlet_dir().join("schema")).expect("schema/") {
        let name = entry
            .expect("an entry")
            .file_name()
            .to_string_lossy()
            .into_owned();
        assert!(
            prose.contains(&format!("`schema/{name}`"))
                || prose.contains(&format!("](schema/{name})")),
            "schema/{name} is not named in the guide"
        );
    }
}

#[test]
fn every_json_block_is_the_content_of_an_example_file() {
    let (_, blocks) = split(&guide());
    let examples = outlet_dir().join("examples");
    let files: Vec<(String, String)> = fs::read_dir(&examples)
        .expect("examples/")
        .map(|e| {
            let name = e
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned();
            let text = fs::read_to_string(examples.join(&name)).expect("readable");
            (name, text)
        })
        .collect();
    let mut shown = 0;
    for (lang, body) in blocks {
        match lang.as_str() {
            "json" => {
                serde_json::from_str::<serde_json::Value>(&body).expect("a json block is JSON");
                assert!(
                    files
                        .iter()
                        .any(|(_, text)| text.trim_end() == body.trim_end()),
                    "a json block is no file of examples/:\n{}",
                    body.lines().take(4).collect::<Vec<_>>().join("\n")
                );
                shown += 1;
            }
            "text" | "sh" => {}
            other => panic!("a block of language {other:?}: use json (an example file) or text"),
        }
    }
    assert!(shown >= 8, "the guide shows its examples ({shown})");
}

#[test]
fn the_format_version_the_guide_names_is_the_code_s() {
    let text = guide();
    let version = format!("`K_OUT_FORMAT` (`crates/core/src/params.rs`), **{K_OUT_FORMAT}** today");
    assert!(
        text.contains(&version),
        "the first section names {version:?}"
    );
    let again = format!("`K_OUT_FORMAT` is **{K_OUT_FORMAT}**");
    assert!(
        text.contains(&again),
        "the Versions section names {again:?}"
    );
}

/// What the Limits table says for each parameter, from `params.rs`.
fn expected() -> BTreeMap<&'static str, String> {
    let minutes = |ms: u64| ms / 60_000;
    let kib = |b: u64| b / 1024;
    let mib = |b: u64| b / (1024 * 1024);
    BTreeMap::from([
        (
            "P_OUT_MAX",
            format!(
                "{} events or {} MiB",
                P_OUT_MAX.events,
                mib(P_OUT_MAX.bytes.get())
            ),
        ),
        (
            "P_OUT_BATCH",
            format!(
                "{} events or {} KiB",
                P_OUT_BATCH.events,
                kib(P_OUT_BATCH.bytes.get())
            ),
        ),
        ("P_OUT_TIMEOUT", format!("{} s", P_OUT_TIMEOUT.get() / 1000)),
        ("P_OUT_TRIES", P_OUT_TRIES.to_string()),
        (
            "P_OUT_AUDIO_MAX",
            format!("{} minutes", minutes(P_OUT_AUDIO_MAX.get())),
        ),
        (
            "P_OUT_TEXT_MAX",
            format!("{} KiB", kib(P_OUT_TEXT_MAX.get())),
        ),
        ("P_PULL_MAX", format!("{P_PULL_MAX} commands")),
        ("P_EXT_REF_MAX", format!("{P_EXT_REF_MAX} bytes")),
        ("P_API_PAGE", format!("{P_API_PAGE} items")),
        ("P_API_TOKENS", format!("{P_API_TOKENS} tokens")),
        ("P_AUTH_MIN", format!("{P_AUTH_MIN} characters")),
        ("P_AUTH_TRIES", P_AUTH_TRIES.to_string()),
        (
            "P_AUTH_LOCK",
            format!("{} minutes", minutes(P_AUTH_LOCK.get())),
        ),
        ("K_OUT_URL_MAX", format!("{K_OUT_URL_MAX} bytes")),
        ("K_OUT_TOKEN_MAX", format!("{K_OUT_TOKEN_MAX} characters")),
        (
            "K_OUT_BODY_MAX",
            format!("{} KiB", kib(K_OUT_BODY_MAX.get())),
        ),
        (
            "K_OUT_ANSWER_MAX",
            format!("{} KiB", kib(K_OUT_ANSWER_MAX.get())),
        ),
        (
            "K_OUT_WEB_DELAY",
            format!("{} s", K_OUT_WEB_DELAY.get() / 1000),
        ),
        ("K_IMP_MAX", format!("{} MiB", mib(K_IMP_MAX.get()))),
        (
            "K_IMP_HOLD",
            format!("{} minutes", minutes(K_IMP_HOLD.get())),
        ),
    ])
}

#[test]
fn the_limits_table_equals_params() {
    let text = guide();
    let (prose, _) = split(&text);
    let table = prose.split("## Limits").nth(1).expect("a Limits section");
    let table = table.split("\n## ").next().expect("its end");
    let mut found = BTreeMap::new();
    for line in table.lines().filter(|l| l.starts_with("| `")) {
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        assert_eq!(cells.len(), 2, "{line}");
        let name = cells[0].trim_matches('`').to_owned();
        assert!(
            found.insert(name.clone(), cells[1].to_owned()).is_none(),
            "{name} twice"
        );
    }
    let want = expected();
    assert_eq!(
        found.keys().map(String::as_str).collect::<Vec<_>>(),
        want.keys().copied().collect::<Vec<_>>(),
        "the table lists the parameters this test knows"
    );
    for (name, value) in want {
        assert_eq!(found[name], value, "{name}");
    }
}

#[test]
fn the_helpers_see_what_they_should() {
    let sample =
        "# Top\n\ntext [a](#top) [b](x.json#y)\n\n```json\n[](nope)\n```\n\n## The pull: `n8n`\n";
    let (prose, blocks) = split(sample);
    assert_eq!(
        links(&prose),
        ["#top", "x.json#y"],
        "links in a block are not links"
    );
    assert_eq!(blocks.len(), 1);
    assert_eq!(anchors(sample), ["top", "the-pull-n8n"]);
    assert_eq!(code_spans("a `b` c `d e`"), ["b", "d e"]);
}
