// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The example n8n workflows `tools/n8n/*.json` kept honest.
//!
//! Every file, the receiver and the sub-flows (a new file needs no new case here):
//!
//! * is valid JSON in the shape of an n8n export, with unique node names, connections between nodes
//!   that exist, `active` false and no pinned data or instance id;
//! * holds no secret: no key that names one, no token-looking text, credentials only as a
//!   placeholder id and a name, a webhook path and a sub-workflow id that are placeholders;
//! * has its guide beside it (`<name>.md`);
//! * a sub-flow starts at an *Execute Workflow Trigger* that accepts all data, and the receiver has
//!   the `Kinds for <name>` filter and the `Run <name>` call that hand it its kinds.
//!
//! `receiver.json` has its own checks: the bearer-token webhook, the dedupe on the event `id`, the
//! echo filter, the order (answer first, sub-flows after), the pull responder's queue rules and the
//! results' upsert. `tools/n8n/replay.mjs` runs the receiver's own Code nodes, filters and queue
//! operations on the examples of `docs/outlet/examples/` in a small interpreter (not n8n) when
//! `node` is on the path; the answers it produces are read back through the device's own answer
//! reader. Set `NOTA_REQUIRE_NODE=1` to fail instead of skip when `node` is missing.
//!
//! `messages.json` has one case: the Telegram node is send-only, its text is HTML and
//! carries no attribution, a failing message stops no other, and nothing reaches it that did not
//! pass the `source = voice` filter and the once-per-item dedupe. What the messages say, and for
//! which events, is in the replay.
//!
//! `vikunja.json` has two entries (the receiver's call and a schedule), talks to Vikunja
//! only through HTTP Request nodes with a named Header Auth credential, and queues its commands
//! (`set_ref` for a new task, `done` and `change` for what changed in Vikunja) through one node that
//! cuts batches at the device's `P_PULL_MAX`. `tools/n8n/replay_vikunja.mjs` runs it against a fake
//! Vikunja; the batches it queues are read back here through the device's own command check.
//!
//! Also: the receiver's batch limit equals `P_PULL_MAX`, and its answers are read through
//! `outlet::answer::classify`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use nota_core::outlet::answer::{classify, Answer, Headers};
use nota_core::outlet::command::{check, Step};
use nota_core::outlet::state::{Epoch, OutletState};
use nota_core::params::{P_EXT_REF_MAX, P_PULL_MAX};
use serde_json::Value;

const EVENT_KINDS: [&str; 7] = [
    "memo.recorded",
    "memo.transcribed",
    "memo.organised",
    "memo.deleted",
    "task.changed",
    "event.changed",
    "question.settled",
];

/// Keys that would hold a secret (compared lower case, outside `credentials`).
const BANNED_KEYS: [&str; 9] = [
    "password",
    "passwd",
    "secret",
    "apikey",
    "api_key",
    "accesstoken",
    "access_token",
    "bearertoken",
    "token",
];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn n8n_dir() -> PathBuf {
    repo().join("tools/n8n")
}

/// The stem and the parsed content of every `tools/n8n/*.json`.
fn workflows() -> BTreeMap<String, Value> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(n8n_dir()).expect("tools/n8n/") {
        let path = entry.expect("an entry").path();
        if path.extension().is_some_and(|e| e == "json") {
            let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
            let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{stem}: {e}"));
            let value: Value =
                serde_json::from_str(&text).unwrap_or_else(|e| panic!("{stem}.json: {e}"));
            found.insert(stem, value);
        }
    }
    found
}

fn receiver() -> Value {
    workflows()
        .remove("receiver")
        .expect("tools/n8n/receiver.json")
}

fn nodes(wf: &Value) -> &Vec<Value> {
    wf["nodes"].as_array().expect("nodes")
}

fn node<'a>(wf: &'a Value, name: &str) -> &'a Value {
    nodes(wf)
        .iter()
        .find(|n| n["name"] == name)
        .unwrap_or_else(|| panic!("no node named {name}"))
}

fn of_type<'a>(wf: &'a Value, ty: &str) -> Vec<&'a Value> {
    nodes(wf).iter().filter(|n| n["type"] == ty).collect()
}

fn params<'a>(wf: &'a Value, name: &str) -> &'a Value {
    &node(wf, name)["parameters"]
}

fn text<'a>(v: &'a Value, what: &str) -> &'a str {
    v.as_str().unwrap_or_else(|| panic!("{what} is not text"))
}

/// The connections as node → nodes it feeds, outputs and indices flattened.
fn edges(wf: &Value) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (from, kinds) in wf["connections"].as_object().expect("connections") {
        for outputs in kinds["main"].as_array().expect("main") {
            for c in outputs.as_array().expect("an output") {
                out.entry(from.clone())
                    .or_default()
                    .push(text(&c["node"], "a target").to_owned());
            }
        }
    }
    out
}

/// What can be reached from `from` without going through a node of `blocked`.
fn reach(wf: &Value, from: &str, blocked: &[&str]) -> BTreeSet<String> {
    let edges = edges(wf);
    let mut seen = BTreeSet::new();
    let mut todo = vec![from.to_owned()];
    while let Some(at) = todo.pop() {
        if blocked.contains(&at.as_str()) || !seen.insert(at.clone()) {
            continue;
        }
        todo.extend(edges.get(&at).cloned().unwrap_or_default());
    }
    seen
}

fn run_nodes(wf: &Value) -> BTreeSet<String> {
    of_type(wf, "n8n-nodes-base.executeWorkflow")
        .iter()
        .map(|n| text(&n["name"], "a name").to_owned())
        .collect()
}

fn reached_runs(wf: &Value, from: &str, blocked: &[&str]) -> BTreeSet<String> {
    let runs = run_nodes(wf);
    reach(wf, from, blocked)
        .into_iter()
        .filter(|n| runs.contains(n))
        .collect()
}

// ---- secrets ----

fn walk(v: &Value, path: &str, visit: &mut impl FnMut(&str, Option<&str>, &Value)) {
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                let here = format!("{path}/{k}");
                visit(&here, Some(k), child);
                walk(child, &here, visit);
            }
        }
        Value::Array(items) => {
            for (i, child) in items.iter().enumerate() {
                let here = format!("{path}/{i}");
                visit(&here, None, child);
                walk(child, &here, visit);
            }
        }
        _ => {}
    }
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "._~+/-=".contains(c)
}

/// Why a string looks like a secret (an empty list when it does not).
fn secret_text(s: &str) -> Vec<String> {
    let mut why = Vec::new();
    let placeholder = s.contains("REPLACE");
    for (at, _) in s.match_indices("Bearer ") {
        let run: String = s[at + 7..]
            .chars()
            .take_while(|c| is_token_char(*c))
            .collect();
        if run.len() >= 8 && !run.starts_with("REPLACE") {
            why.push("a bearer token".to_owned());
        }
    }
    for (at, _) in s.match_indices("nota_") {
        let run = s[at + 5..]
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .count();
        if run >= 16 {
            why.push("a device API token".to_owned());
        }
    }
    for (at, _) in s.match_indices(':') {
        let digits = s[..at]
            .chars()
            .rev()
            .take_while(char::is_ascii_digit)
            .count();
        let tail = s[at + 1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .count();
        if digits >= 8 && tail >= 30 {
            why.push("a Telegram bot token".to_owned());
        }
    }
    let opaque = s.len() >= 40 && s.chars().all(|c| is_token_char(c) || c == '_');
    if opaque && !placeholder {
        why.push("a long opaque string".to_owned());
    }
    why
}

/// Everything in a workflow that looks like a secret, as `path: why`.
fn secrets_in(wf: &Value) -> Vec<String> {
    let mut found = Vec::new();
    walk(wf, "", &mut |path, key, value| {
        if path.contains("/credentials") {
            return;
        }
        if let Some(k) = key {
            if BANNED_KEYS.contains(&k.to_ascii_lowercase().as_str()) {
                found.push(format!("{path}: a key that names a secret"));
            }
        }
        if let Some(s) = value.as_str() {
            found.extend(secret_text(s).into_iter().map(|w| format!("{path}: {w}")));
        }
    });
    for n in nodes(wf) {
        let Some(creds) = n.get("credentials") else {
            continue;
        };
        for (ty, c) in creds.as_object().expect("credentials") {
            let keys: BTreeSet<&str> = c
                .as_object()
                .expect("a credential")
                .keys()
                .map(String::as_str)
                .collect();
            let id = c["id"].as_str().unwrap_or_default();
            if keys != BTreeSet::from(["id", "name"]) || !id.contains("REPLACE") {
                found.push(format!(
                    "{}: credential {ty} is not a placeholder",
                    n["name"]
                ));
            }
        }
    }
    found
}

// ---- every workflow ----

#[test]
fn the_checker_of_secrets_sees_what_it_should() {
    let clean = serde_json::json!({
        "nodes": [{ "name": "a", "parameters": { "path": "microNOTA-REPLACE-WITH-A-LONG-RANDOM-STRING",
            "id": "5d0c0a6e-6d4f-4b0e-9f7c-0d6c5e2a7a01", "text": "`Bearer ` + the token", "t": "nota_results" },
            "credentials": { "httpHeaderAuth": { "id": "REPLACE-WITH-YOUR-CREDENTIAL-ID", "name": "n" } } }]
    });
    assert_eq!(secrets_in(&clean), Vec::<String>::new());
    for bad in [
        serde_json::json!({ "nodes": [{ "parameters": { "v": "Bearer abcdefghij0123456789" } }] }),
        serde_json::json!({ "nodes": [{ "parameters": { "v": "nota_0123456789abcdef0123" } }] }),
        serde_json::json!({ "nodes": [{ "parameters": { "v": "123456789:AAEhBP0av18PnLDcbW5xyzABCDEFGHIJKLM" } }] }),
        serde_json::json!({ "nodes": [{ "parameters": { "v": "aGVsbG8gd29ybGQsIHRoaXMgaXMgbm90IGEgcGxhY2Vob2xkZXI" } }] }),
        serde_json::json!({ "nodes": [{ "parameters": { "apiKey": "x" } }] }),
        serde_json::json!({ "nodes": [{ "name": "n", "credentials": { "httpHeaderAuth": { "id": "1", "name": "n" } } }] }),
        serde_json::json!({ "nodes": [{ "name": "n", "credentials": { "httpHeaderAuth": { "id": "REPLACE", "name": "n", "value": "x" } } }] }),
    ] {
        assert!(!secrets_in(&bad).is_empty(), "missed: {bad}");
    }
}

#[test]
fn every_workflow_is_an_import_without_a_secret() {
    let all = workflows();
    assert!(all.contains_key("receiver"), "receiver.json is there");
    for (stem, wf) in &all {
        assert!(
            n8n_dir().join(format!("{stem}.md")).exists(),
            "{stem}.json has no guide {stem}.md"
        );
        assert!(
            wf["name"]
                .as_str()
                .is_some_and(|n| n.starts_with("microNOTA")),
            "{stem}: name"
        );
        assert_eq!(wf["active"], false, "{stem}: imported inactive");
        assert!(
            wf["pinData"].as_object().is_none_or(|p| p.is_empty()),
            "{stem}: pinned data"
        );
        assert!(
            wf.get("staticData").is_none_or(Value::is_null),
            "{stem}: static data"
        );
        assert!(
            wf.pointer("/meta/instanceId").is_none(),
            "{stem}: an instance id"
        );

        let mut names = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for n in nodes(wf) {
            let name = text(&n["name"], "a name");
            assert!(names.insert(name), "{stem}: node name {name} twice");
            assert!(ids.insert(text(&n["id"], "an id")), "{stem}: node id twice");
            assert!(
                n["type"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("n8n-nodes-base.")),
                "{stem}/{name}: type"
            );
            assert!(n["typeVersion"].is_number(), "{stem}/{name}: typeVersion");
            assert!(n["parameters"].is_object(), "{stem}/{name}: parameters");
            assert_eq!(
                n["position"].as_array().map(Vec::len),
                Some(2),
                "{stem}/{name}: position"
            );
        }
        for (from, to) in edges(wf)
            .iter()
            .flat_map(|(f, ts)| ts.iter().map(move |t| (f, t)))
        {
            assert!(
                names.contains(from.as_str()),
                "{stem}: connection from {from}"
            );
            assert!(names.contains(to.as_str()), "{stem}: connection to {to}");
        }

        let secrets = secrets_in(wf);
        assert!(secrets.is_empty(), "{stem}: {secrets:?}");
        for w in of_type(wf, "n8n-nodes-base.webhook") {
            let path = text(&w["parameters"]["path"], "a webhook path");
            assert!(
                path.contains("REPLACE"),
                "{stem}: the webhook path is a secret, ship a placeholder"
            );
        }
        for r in of_type(wf, "n8n-nodes-base.executeWorkflow") {
            let id = r["parameters"]["workflowId"]["value"]
                .as_str()
                .unwrap_or_default();
            assert!(
                id.is_empty() || id.contains("REPLACE"),
                "{stem}: a sub-workflow id"
            );
        }
    }
}

#[test]
fn a_sub_flow_takes_all_data_and_the_receiver_calls_it_for_its_kinds() {
    let all = workflows();
    let rx = &all["receiver"];
    for (stem, wf) in all.iter().filter(|(s, _)| *s != "receiver") {
        let triggers = of_type(wf, "n8n-nodes-base.executeWorkflowTrigger");
        assert_eq!(triggers.len(), 1, "{stem}: one Execute Workflow Trigger");
        assert_eq!(
            triggers[0]["parameters"]["inputSource"], "passthrough",
            "{stem}: accepts all data"
        );
        assert!(
            of_type(wf, "n8n-nodes-base.webhook").is_empty(),
            "{stem}: only the receiver listens"
        );
        let kinds = format!("Kinds for {stem}");
        let run = format!("Run {stem}");
        assert!(
            nodes(rx).iter().any(|n| n["name"] == kinds.as_str()),
            "receiver.json has no `{kinds}` filter for {stem}.json"
        );
        assert!(edges(rx)[&kinds].contains(&run), "{kinds} feeds {run}");
    }
    for n in of_type(rx, "n8n-nodes-base.filter") {
        let Some(stem) = text(&n["name"], "a name").strip_prefix("Kinds for ") else {
            continue;
        };
        let conditions = n["parameters"]["conditions"]["conditions"]
            .as_array()
            .expect("conditions");
        assert!(!conditions.is_empty(), "{stem}: takes some kind");
        assert_eq!(
            n["parameters"]["conditions"]["combinator"], "or",
            "{stem}: any of its kinds"
        );
        for c in conditions {
            assert_eq!(c["leftValue"], "={{ $json.kind }}");
            assert_eq!(c["operator"]["operation"], "equals");
            let kind = text(&c["rightValue"], "a kind");
            assert!(
                EVENT_KINDS.contains(&kind),
                "{stem}: {kind} is no event kind"
            );
        }
        let run = node(rx, &format!("Run {stem}"));
        assert_eq!(run["type"], "n8n-nodes-base.executeWorkflow");
        assert_eq!(
            run["parameters"]["mode"], "once",
            "one call with the batch, in order"
        );
        assert_eq!(
            run["onError"], "continueRegularOutput",
            "one failing sub-flow stops no other"
        );
    }
}

// ---- the receiver ----

#[test]
fn the_webhook_checks_the_bearer_token_and_answers_from_a_node() {
    let rx = receiver();
    let hooks = of_type(&rx, "n8n-nodes-base.webhook");
    assert_eq!(hooks.len(), 1);
    let p = &hooks[0]["parameters"];
    assert_eq!(p["httpMethod"], "POST");
    assert_eq!(p["authentication"], "headerAuth");
    assert_eq!(p["responseMode"], "responseNode");
    assert!(hooks[0]["credentials"]["httpHeaderAuth"].is_object());
    let responders = of_type(&rx, "n8n-nodes-base.respondToWebhook");
    assert_eq!(responders.len(), 1);
    assert_eq!(responders[0]["parameters"]["respondWith"], "json");
    assert_eq!(responders[0]["parameters"]["options"]["responseCode"], 200);
}

#[test]
fn repeated_event_ids_are_dropped_across_executions_before_any_sub_flow() {
    let rx = receiver();
    let dedupers = of_type(&rx, "n8n-nodes-base.removeDuplicates");
    assert_eq!(dedupers.len(), 1, "one dedupe node");
    let d = dedupers[0];
    let p = &d["parameters"];
    assert_eq!(d["typeVersion"], 2);
    assert_eq!(
        p["operation"], "removeItemsSeenInPreviousExecutions",
        "across executions"
    );
    assert_eq!(p["logic"], "removeItemsWithAlreadySeenKeyValues");
    assert_eq!(p["dedupeValue"], "={{ $json.id }}", "keyed on the event id");
    // The node refuses an input once its history is full, so the history must hold well over
    // the outbox's 2000 events (`P_OUT_MAX`) and the guide says what to do near its end.
    assert!(p["options"]["historySize"].as_u64().unwrap() >= 10_000);

    let name = text(&d["name"], "a name");
    assert!(!run_nodes(&rx).is_empty());
    assert_eq!(
        reached_runs(&rx, "Webhook", &[name]),
        BTreeSet::new(),
        "a sub-flow is reachable past the dedupe"
    );
    assert_eq!(
        edges(&rx)[name].len(),
        run_nodes(&rx).len(),
        "the kept items feed every sub-flow's filter"
    );
}

#[test]
fn the_echo_of_a_command_is_not_handed_on_but_its_result_is_recorded() {
    let rx = receiver();
    let filter = params(&rx, "Not an echo");
    let c = &filter["conditions"]["conditions"][0];
    assert_eq!(c["leftValue"], "={{ $json.source }}");
    assert_eq!(c["operator"]["operation"], "notEquals");
    assert_eq!(c["rightValue"], "outlet");
    assert_eq!(
        filter["conditions"]["conditions"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        reached_runs(&rx, "Webhook", &["Not an echo"]),
        BTreeSet::new()
    );

    // The results branch ends in the table and never reaches a sub-flow.
    assert_eq!(
        reached_runs(&rx, "Command results to rows", &[]),
        BTreeSet::new()
    );
    assert!(reach(&rx, "Command results to rows", &[]).contains("Record result"));
    let rows = text(&params(&rx, "Command results to rows")["jsCode"], "code");
    assert!(rows.contains("read.results") && rows.contains("r.cmd") && rows.contains("r.outcome"));
    let rec = params(&rx, "Record result");
    assert_eq!(
        rec["operation"], "upsert",
        "a repeated results record adds no row"
    );
    assert_eq!(rec["dataTableId"]["value"], "nota_results");
    assert_eq!(rec["filters"]["conditions"][0]["keyName"], "cmd");
    assert_eq!(
        rec["filters"]["conditions"][0]["keyValue"],
        "={{ $json.cmd }}"
    );
    let read = text(&params(&rx, "Read request")["jsCode"], "code");
    assert!(
        read.contains("'command.result'") && read.contains("e.id"),
        "results have no id and are told apart by kind"
    );
}

#[test]
fn the_device_has_its_answer_before_any_sub_flow_runs() {
    let rx = receiver();
    assert_eq!(reached_runs(&rx, "Webhook", &["Respond"]), BTreeSet::new());
    assert_eq!(edges(&rx)["Respond"], ["Events to hand over"]);
    // Everything the answer needs comes before the Respond node, from both ends of the question.
    let ask = &edges(&rx)["Asks for commands?"];
    assert_eq!(ask.len(), 2);
    for first in ask {
        assert!(
            reach(&rx, first, &[]).contains("Build the answer"),
            "{first} leads to the answer"
        );
    }
    let body = text(&params(&rx, "Respond")["responseBody"], "body");
    assert!(body.contains("$('Build the answer')") && body.contains(".answer"));
}

#[test]
fn the_pull_responder_answers_by_pull_after_in_batches_of_at_most_the_limit() {
    let rx = receiver();
    let ask = params(&rx, "Asks for commands?");
    assert_eq!(
        ask["conditions"]["conditions"][0]["leftValue"],
        "={{ $json.asks_pull }}"
    );
    let read = text(&params(&rx, "Read request")["jsCode"], "code");
    assert!(
        read.contains("body.pull") && read.contains("pull.after"),
        "commands only for a request that asked"
    );

    let mark = params(&rx, "Mark finished batch");
    assert_eq!(mark["operation"], "update");
    assert_eq!(mark["dataTableId"]["value"], "nota_commands");
    assert_eq!(mark["filters"]["conditions"][0]["keyName"], "batch");
    assert!(text(&mark["filters"]["conditions"][0]["keyValue"], "after").contains(".json.after"));
    assert_eq!(mark["columns"]["value"]["state"], "done");

    let next = params(&rx, "Next queued batch");
    assert_eq!(next["operation"], "get");
    assert_eq!(next["dataTableId"]["value"], "nota_commands");
    assert_eq!(next["filters"]["conditions"][0]["keyName"], "state");
    assert_eq!(next["filters"]["conditions"][0]["keyValue"], "queued");
    assert_eq!(next["limit"], 1);
    assert_eq!(next["orderByColumn"], "createdAt");
    assert_eq!(next["orderByDirection"], "ASC", "the oldest batch first");
    for n in ["Mark finished batch", "Next queued batch"] {
        assert_eq!(
            node(&rx, n)["alwaysOutputData"],
            true,
            "{n}: an empty table must not end the branch"
        );
    }
    // The device is asked first: the finished batch is marked before the next is read.
    assert_eq!(edges(&rx)["Mark finished batch"], ["Next queued batch"]);
    assert_eq!(edges(&rx)["Next queued batch"], ["Build the answer"]);

    let build = text(&params(&rx, "Build the answer")["jsCode"], "code");
    assert!(
        build.contains(&format!("const MAX = {P_PULL_MAX};")),
        "the batch limit is the device's P_PULL_MAX"
    );
    assert!(build.contains("items.slice(0, MAX)") && build.contains("rest = items.slice(MAX)"));
    assert!(build.contains("read.asks_pull"));

    // The rest of a longer batch waits as a batch of its own.
    let keep = params(&rx, "Keep the first 50");
    assert_eq!(keep["operation"], "update");
    assert_eq!(
        keep["columns"]["value"]["items"],
        "={{ JSON.stringify($json.keep) }}"
    );
    let rest = params(&rx, "Queue the rest");
    assert_eq!(rest["operation"], "insert");
    assert_eq!(rest["columns"]["value"]["state"], "queued");
    assert_eq!(edges(&rx)["Too many commands?"].len(), 2);
}

#[test]
fn the_receiver_names_its_two_tables_and_nothing_else_is_stored() {
    let rx = receiver();
    let mut tables = BTreeSet::new();
    for n in of_type(&rx, "n8n-nodes-base.dataTable") {
        assert_eq!(n["parameters"]["resource"], "row");
        assert_eq!(n["parameters"]["dataTableId"]["mode"], "name");
        tables.insert(text(&n["parameters"]["dataTableId"]["value"], "a table").to_owned());
    }
    assert_eq!(
        tables,
        BTreeSet::from(["nota_commands".to_owned(), "nota_results".to_owned()])
    );
    // The sub-flows are shipped switched off: the user picks and enables each (the guide says so).
    for n in of_type(&rx, "n8n-nodes-base.executeWorkflow") {
        assert_eq!(n["disabled"], true, "{}: shipped disabled", n["name"]);
    }
}

// ---- the messages workflow ----

#[test]
fn messages_send_only_what_the_voice_made_once_per_item_and_listen_to_nothing() {
    let wf = workflows()
        .remove("messages")
        .expect("tools/n8n/messages.json");
    let trigger = text(
        &of_type(&wf, "n8n-nodes-base.executeWorkflowTrigger")[0]["name"],
        "the trigger",
    )
    .to_owned();
    // send-only: no trigger but the call from the receiver, no node that waits for an answer
    for n in nodes(&wf) {
        let ty = text(&n["type"], "a type");
        assert!(
            ty == "n8n-nodes-base.executeWorkflowTrigger"
                || !ty.to_ascii_lowercase().contains("trigger"),
            "{ty} listens"
        );
    }
    let sends = of_type(&wf, "n8n-nodes-base.telegram");
    assert_eq!(sends.len(), 1, "one Telegram node");
    let send = sends[0];
    let p = &send["parameters"];
    assert_eq!(p["resource"], "message");
    assert_eq!(p["operation"], "sendMessage");
    assert!(
        text(&p["chatId"], "the chat id").contains("REPLACE"),
        "the chat id is the user's"
    );
    // Telegram's node defaults to legacy Markdown, which chokes on `_` and `*` in a title, and
    // appends "sent automatically with n8n"; the text is escaped for HTML.
    assert_eq!(p["additionalFields"]["parse_mode"], "HTML");
    assert_eq!(p["additionalFields"]["appendAttribution"], false);
    assert_eq!(
        send["onError"], "continueRegularOutput",
        "one bad message stops no other"
    );
    let creds = send["credentials"].as_object().expect("credentials");
    assert_eq!(creds.keys().collect::<Vec<_>>(), ["telegramApi"]);

    let send_name = text(&send["name"], "a name");
    let voice = nodes(&wf)
        .iter()
        .find(|n| {
            n["type"] == "n8n-nodes-base.filter"
                && n["parameters"]["conditions"]["combinator"] == "and"
                && n["parameters"]["conditions"]["conditions"]
                    .as_array()
                    .is_some_and(|cs| {
                        cs.iter().any(|c| {
                            c["leftValue"] == "={{ $json.source }}"
                                && c["rightValue"] == "voice"
                                && c["operator"]["operation"] == "equals"
                        })
                    })
        })
        .expect("a filter on source = voice");
    let voice = text(&voice["name"], "a name");
    assert!(
        !reach(&wf, &trigger, &[voice]).contains(send_name),
        "a message is reachable past the voice filter"
    );

    let dedupers = of_type(&wf, "n8n-nodes-base.removeDuplicates");
    assert_eq!(dedupers.len(), 1);
    let d = dedupers[0];
    assert_eq!(
        d["parameters"]["operation"],
        "removeItemsSeenInPreviousExecutions"
    );
    assert_eq!(d["parameters"]["dedupeValue"], "={{ $json.key }}");
    assert!(d["parameters"]["options"]["historySize"].as_u64().unwrap() >= 10_000);
    assert!(
        !reach(&wf, &trigger, &[text(&d["name"], "a name")]).contains(send_name),
        "a message is reachable past the dedupe"
    );

    // tasks and events only when created: the Code node names the op, and not the others
    let code = text(
        &of_type(&wf, "n8n-nodes-base.code")[0]["parameters"]["jsCode"],
        "the code",
    );
    assert_eq!(code.matches("e.op === 'created'").count(), 2);
    for other in ["'changed'", "'done'", "'snapshot'", "'deleted'"] {
        assert!(!code.contains(other), "{other}");
    }
}

// ---- the notes workflow ----

fn notes() -> Value {
    workflows().remove("notes").expect("tools/n8n/notes.json")
}

#[test]
fn the_notes_workflow_names_a_file_after_the_memo_and_deals_with_the_delete() {
    let nt = notes();
    let plan = text(&params(&nt, "Plan the notes")["jsCode"], "code");
    // The file is named by the memo's number alone: a delete knows nothing else of the memo.
    assert!(plan.contains("const noteName = (id) => String(id).padStart(4, '0') + '.md';"));
    assert!(plan.contains("const key = String(e.data.id);"));
    assert!(plan.contains("noteName(key)") && !plan.contains("noteName(n.title)"));
    for kind in ["'memo.organised'", "'memo.deleted'"] {
        assert!(plan.contains(kind), "{kind} is handled");
    }
    // A delete marks by default (the safer one), and an Obsidian vault can only mark.
    let settings = text(&params(&nt, "Settings")["jsCode"], "code");
    assert!(settings.contains("on_delete: 'mark'") && settings.contains("target: 'webdav'"));
    assert!(plan.contains("cfg.on_delete === 'delete' && target === 'webdav'"));
    assert!(plan.contains("op: 'delete'") && plan.contains("marked(old.note, when)"));

    // The receiver hands the notes exactly these two kinds.
    let rx = receiver();
    let kinds: Vec<&str> = node(&rx, "Kinds for notes")["parameters"]["conditions"]["conditions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["rightValue"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["memo.organised", "memo.deleted"]);
}

#[test]
fn the_notes_rows_are_saved_before_any_file_is_written_and_both_targets_exist() {
    let nt = notes();
    for n in ["Notes known", "Save row"] {
        assert_eq!(params(&nt, n)["dataTableId"]["value"], "nota_notes");
    }
    let save = params(&nt, "Save row");
    assert_eq!(save["operation"], "upsert", "a resent memo adds no row");
    assert_eq!(save["filters"]["conditions"][0]["keyName"], "memo");
    assert_eq!(params(&nt, "Notes known")["returnAll"], true);
    // Nothing that writes a file is reachable from the plan except through the saved rows.
    let writers = ["Write to vault", "Put file", "Delete file"];
    let before_rows = reach(&nt, "Plan the notes", &["Save row"]);
    for w in writers {
        assert!(
            !before_rows.contains(w),
            "{w} runs before the rows are saved"
        );
    }
    let after_rows = reach(&nt, "Save row", &[]);
    for w in writers {
        assert!(after_rows.contains(w), "{w} is reached after the rows");
    }
    // The WebDAV side: Basic Auth by a named credential, a placeholder id (the generic check above
    // refuses a value), and the vault side needs none.
    for n in ["Put file", "Delete file"] {
        let p = params(&nt, n);
        assert_eq!(p["authentication"], "genericCredentialType");
        assert_eq!(p["genericAuthType"], "httpBasicAuth");
        assert!(node(&nt, n)["credentials"]["httpBasicAuth"].is_object());
    }
    assert_eq!(params(&nt, "Put file")["method"], "PUT");
    assert_eq!(params(&nt, "Delete file")["method"], "DELETE");
    assert!(node(&nt, "Write to vault").get("credentials").is_none());
    assert!(
        fs::read_to_string(n8n_dir().join("notes.md"))
            .unwrap()
            .contains("nota_notes"),
        "the guide names the table"
    );
}

#[test]
fn the_memo_events_replayed_through_the_notes_workflow_give_the_files_the_guide_describes() {
    let script = n8n_dir().join("replay_notes.mjs");
    assert!(script.exists());
    let out = match Command::new("node").arg(&script).output() {
        Ok(out) => out,
        Err(e) if std::env::var_os("NOTA_REQUIRE_NODE").is_none() => {
            eprintln!("skipped: no `node` to run tools/n8n/replay_notes.mjs ({e})");
            return;
        }
        Err(e) => panic!("NOTA_REQUIRE_NODE is set and node cannot run: {e}"),
    };
    assert!(
        out.status.success(),
        "replay_notes.mjs failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

// ---- the Vikunja workflow ----

fn vikunja() -> Value {
    workflows()
        .remove("vikunja")
        .expect("tools/n8n/vikunja.json")
}

/// The part of a Code node between the two markers of the helper block both planners carry.
fn shared_block(code: &str) -> &str {
    let start = code
        .find("// ---- shared with")
        .expect("the shared block starts");
    let end = code.find("// ---- end shared ----").expect("it ends");
    &code[start..end]
}

#[test]
fn the_vikunja_workflow_has_two_entries_and_reaches_vikunja_only_by_a_named_credential() {
    let wf = vikunja();
    let schedules = of_type(&wf, "n8n-nodes-base.scheduleTrigger");
    assert_eq!(schedules.len(), 1, "one poll");
    let interval = &schedules[0]["parameters"]["rule"]["interval"][0];
    assert_eq!(interval["field"], "minutes");
    assert!(
        interval["minutesInterval"].as_u64().unwrap() >= 5,
        "a poll every few minutes at most"
    );
    // every request goes through the credential; the address comes from the one Settings node
    let https = of_type(&wf, "n8n-nodes-base.httpRequest");
    assert_eq!(https.len(), 3, "projects, the writes, the changed tasks");
    for h in https {
        let p = &h["parameters"];
        assert_eq!(p["authentication"], "genericCredentialType");
        assert_eq!(p["genericAuthType"], "httpHeaderAuth");
        assert!(h["credentials"]["httpHeaderAuth"]["name"]
            .as_str()
            .is_some_and(|n| n.contains("Vikunja")));
        assert_eq!(h["onError"], "continueRegularOutput", "{}", h["name"]);
        let url = text(&p["url"], "a url");
        assert!(
            url.contains("$('Settings').first().json.cfg.base") || url == "={{ $json.url }}",
            "{}: {url}",
            h["name"]
        );
        for q in p["queryParameters"]["parameters"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let v = text(&q["value"], "a query value");
            assert!(!v.to_ascii_lowercase().contains("token"), "{v}");
        }
    }
    let settings = text(&params(&wf, "Settings")["jsCode"], "code");
    assert!(settings.contains("https://REPLACE-WITH-YOUR-VIKUNJA/api/v1"));
    assert!(settings.contains("on_delete: 'keep'") && settings.contains("series: 'skip'"));
}

#[test]
fn the_vikunja_commands_are_queued_in_batches_the_device_applies_whole() {
    let wf = vikunja();
    let queue = text(&params(&wf, "Queue commands")["jsCode"], "code");
    assert!(
        queue.contains(&format!("const MAX = {P_PULL_MAX};")),
        "the batch limit is the device's P_PULL_MAX"
    );
    assert!(queue.contains("state: 'queued'") && queue.contains("JSON.stringify(items)"));
    let insert = params(&wf, "Queue batch");
    assert_eq!(insert["operation"], "insert");
    assert_eq!(insert["dataTableId"]["value"], "nota_commands");
    let cols = insert["columns"]["value"].as_object().unwrap();
    assert_eq!(
        cols.keys().map(String::as_str).collect::<Vec<_>>(),
        ["batch", "items", "state"]
    );
    // both ways a command is made end in that one node, and nothing writes the queue otherwise
    for from in ["After the write", "Plan the poll"] {
        assert!(reach(&wf, from, &[]).contains("Queue commands"), "{from}");
    }
    for entry in ["When Executed by Another Workflow", "Every 10 minutes"] {
        assert!(
            !reach(&wf, entry, &["Queue commands"]).contains("Queue batch"),
            "{entry} reaches the queue past the batch node"
        );
    }
    assert!(of_type(&wf, "n8n-nodes-base.dataTable")
        .iter()
        .filter(|n| n["parameters"]["operation"] == "insert")
        .all(|n| n["name"] == "Queue batch"));

    // a new task is told its Vikunja id by a set_ref that names the device id
    let after = text(&params(&wf, "After the write")["jsCode"], "code");
    assert!(after.contains("const REF = 'vk:';"));
    assert!(after.contains("op: 'set_ref', item: 'task', target: { id: ctx.task }, ref: REF + id"));
    assert!(
        3 + u64::MAX.to_string().len() <= P_EXT_REF_MAX,
        "vk:<id> fits"
    );

    // what changed in Vikunja names the item by its reference; `seen` goes on the first command only
    let poll = text(&params(&wf, "Plan the poll")["jsCode"], "code");
    assert!(poll.contains("const target = { ref: REF + t.id };"));
    assert!(poll.contains("seen = undefined;") && poll.contains("row.changed || undefined"));
    assert!(
        poll.contains("r.state === 'linked'"),
        "only tasks the device has a reference for"
    );
    assert!(poll.contains("waiting.has(REF + t.id)"));
    let get = params(&wf, "Changed in Vikunja");
    let filter = &get["queryParameters"]["parameters"][0];
    assert_eq!(filter["name"], "filter");
    assert!(text(&filter["value"], "filter").contains("'updated > now-'"));
    assert_eq!(
        get["options"]["pagination"]["pagination"]["maxRequests"],
        20
    );
}

#[test]
fn the_vikunja_tasks_are_kept_in_one_table_and_the_echo_never_makes_work() {
    let wf = vikunja();
    let save = params(&wf, "Save row");
    assert_eq!(save["operation"], "upsert");
    assert_eq!(save["dataTableId"]["value"], "nota_vikunja");
    assert_eq!(save["filters"]["conditions"][0]["keyName"], "item");
    assert_eq!(
        save["columns"]["value"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["changed", "item", "sig", "state", "task", "vk", "zone"]
    );
    for n in ["Rows known", "Rows (poll)"] {
        assert_eq!(params(&wf, n)["dataTableId"]["value"], "nota_vikunja");
        assert_eq!(params(&wf, n)["returnAll"], true);
    }
    let waiting = params(&wf, "Waiting commands");
    assert_eq!(waiting["dataTableId"]["value"], "nota_commands");
    assert_eq!(waiting["filters"]["conditions"][0]["keyValue"], "queued");

    let plan = text(&params(&wf, "Plan the sync")["jsCode"], "code");
    assert!(
        plan.contains("e.source === 'outlet'"),
        "an echo is refused again here"
    );
    assert!(plan.contains("e.kind !== 'task.changed'"));
    assert!(
        plan.contains("'/tasks/bulk'"),
        "a partial update, not one that clears the rest"
    );
    // the two planners compare the same fields the same way
    assert_eq!(
        shared_block(plan),
        shared_block(text(&params(&wf, "Plan the poll")["jsCode"], "code"))
    );
    let guide = fs::read_to_string(n8n_dir().join("vikunja.md")).unwrap();
    for needed in ["nota_vikunja", "nota_commands", "set_ref", "seen", "1.0"] {
        assert!(guide.contains(needed), "the guide names {needed}");
    }
}

#[test]
fn the_vikunja_workflow_replayed_against_a_fake_vikunja_gives_commands_the_device_accepts() {
    let script = n8n_dir().join("replay_vikunja.mjs");
    assert!(script.exists());
    let queued = Path::new(env!("CARGO_TARGET_TMPDIR")).join("n8n-vikunja-batches.jsonl");
    let _ = fs::remove_file(&queued);
    let ran = Command::new("node")
        .arg(&script)
        .arg("--commands")
        .arg(&queued)
        .output();
    let out = match ran {
        Ok(out) => out,
        Err(e) if std::env::var_os("NOTA_REQUIRE_NODE").is_none() => {
            eprintln!("skipped: no `node` to run tools/n8n/replay_vikunja.mjs ({e})");
            return;
        }
        Err(e) => panic!("NOTA_REQUIRE_NODE is set and node cannot run: {e}"),
    };
    assert!(
        out.status.success(),
        "replay_vikunja.mjs failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let state = OutletState::new(Epoch(1), 0, 0);
    let (mut batches, mut commands, mut with_seen) = (0, 0, 0);
    for line in fs::read_to_string(&queued).expect("the batches").lines() {
        let a: Value = serde_json::from_str(line).expect("a line of JSON");
        let body = serde_json::to_vec(&a["body"]).unwrap();
        let Answer::Delivered(Some(batch)) = classify(200, &Headers::default(), &body) else {
            panic!("{}: the device does not read it as commands", a["scenario"]);
        };
        assert!(
            batch.items.len() <= P_PULL_MAX as usize,
            "{}",
            a["scenario"]
        );
        for step in check(&batch, &state) {
            assert!(
                matches!(step.step, Step::Run(_)),
                "{}: command {} is refused: {:?}",
                a["scenario"],
                step.index,
                step.step
            );
            commands += 1;
        }
        with_seen += a["body"]["commands"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c.get("seen").is_some())
            .count();
        batches += 1;
    }
    assert!(
        batches >= 10 && commands >= 150 && with_seen >= 5,
        "{batches} batches, {commands} commands, {with_seen} with seen"
    );
}

// ---- the replay ----

#[test]
fn the_examples_replayed_through_the_receiver_give_answers_the_device_reads() {
    let script = n8n_dir().join("replay.mjs");
    assert!(script.exists());
    let answers = Path::new(env!("CARGO_TARGET_TMPDIR")).join("n8n-replay-answers.jsonl");
    let _ = fs::remove_file(&answers);
    let ran = Command::new("node")
        .arg(&script)
        .arg("--responses")
        .arg(&answers)
        .output();
    let out = match ran {
        Ok(out) => out,
        Err(e) if std::env::var_os("NOTA_REQUIRE_NODE").is_none() => {
            eprintln!("skipped: no `node` to run tools/n8n/replay.mjs ({e})");
            return;
        }
        Err(e) => panic!("NOTA_REQUIRE_NODE is set and node cannot run: {e}"),
    };
    assert!(
        out.status.success(),
        "replay.mjs failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let mut with_commands = 0;
    let mut plain = 0;
    for line in fs::read_to_string(&answers).expect("the answers").lines() {
        let a: Value = serde_json::from_str(line).expect("a line of JSON");
        assert_eq!(a["status"], 200);
        let body = serde_json::to_vec(&a["body"]).unwrap();
        match classify(200, &Headers::default(), &body) {
            Answer::Delivered(None) => plain += 1,
            Answer::Delivered(Some(batch)) => {
                with_commands += 1;
                assert!(!batch.batch.is_empty());
                assert!(
                    batch.items.len() <= P_PULL_MAX as usize,
                    "{}",
                    a["scenario"]
                );
            }
            other => panic!("{}: the device reads {other:?}", a["scenario"]),
        }
    }
    assert!(
        with_commands >= 3 && plain >= 3,
        "{with_commands} with commands, {plain} plain"
    );
}
