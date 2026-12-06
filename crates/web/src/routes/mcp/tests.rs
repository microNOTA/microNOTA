// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! MCP (the host half): both protocol versions, every header error, the nine read-only tools
//! against the API's own answers, the escaping of the text copy, and the token over real sockets.

use std::io::Write;

use nota_core::outlet::wire::json::{from_slice, json, Value};
use nota_core::params::K_MCP_VERSIONS;
use nota_core::recording::RecordingId;

use super::super::test_http::{dechunk, get, request, Answer};
use crate::backend::{MemoResult, Transcript, WebBackend};
use crate::device::tests::{ts, world, NOW};
use crate::fake::FakeBackend;
use crate::service::tests::{answer, connect, header, run};

const META_V: &str = "io.modelcontextprotocol/protocolVersion";
const META_C: &str = "io.modelcontextprotocol/clientCapabilities";

const NINE: [&str; 9] = [
    "get_status",
    "list_memos",
    "get_memo",
    "get_transcript",
    "list_tasks",
    "list_events",
    "list_projects",
    "list_tags",
    "list_questions",
];

fn rec(n: u32) -> RecordingId {
    RecordingId::new(n).expect("an id")
}

/// Five recordings, the agenda of the device tests and results on memos 1 and 5.
fn device() -> FakeBackend {
    let fake = FakeBackend::new(5);
    fake.set_api_agenda(Some(world().agenda), Some(ts(NOW)));
    fake.set_result(
        rec(1),
        MemoResult {
            summary: vec!["First line".to_owned()],
            tags: vec!["Work".to_owned()],
            projects: vec!["Kitchen".to_owned()],
            ..MemoResult::titled("Kitchen plans")
        },
    );
    fake.set_result(
        rec(5),
        MemoResult {
            tags: vec!["Home".to_owned()],
            projects: vec!["Garden".to_owned()],
            ..MemoResult::titled("Garden notes")
        },
    );
    fake.set_transcript(
        rec(1),
        said("Buy \"paint\" and a brush,\nthen call Sam \\ today. Grüße"),
    );
    fake
}

fn said(text: &str) -> Transcript {
    Transcript {
        text: text.to_owned(),
        at: Some(ts(NOW)),
        model: "whisper-test".to_owned(),
    }
}

fn body_of(a: &Answer) -> Value {
    let bytes = if a.header("transfer-encoding") == Some("chunked") {
        dechunk(&a.body)
    } else {
        a.body.clone()
    };
    assert!(
        bytes.iter().all(|&b| b >= 0x20),
        "a raw control character in the JSON"
    );
    from_slice(&bytes).expect("the body is JSON")
}

fn rpc(fake: &FakeBackend, headers: &str, body: &str) -> Answer {
    request(
        fake,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: nota.local\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
}

/// A `2026-07-28` request with the headers a client sends.
fn modern(fake: &FakeBackend, method: &str, mut params: Value, name: Option<&str>) -> Answer {
    params["_meta"] = json!({META_V: "2026-07-28", META_C: {}});
    let body = json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params}).to_string();
    let name = name.map_or(String::new(), |n| format!("Mcp-Name: {n}\r\n"));
    let headers = format!("MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: {method}\r\n{name}");
    rpc(fake, &headers, &body)
}

fn tool(fake: &FakeBackend, name: &str, arguments: Value) -> Answer {
    let params = json!({"name": name, "arguments": arguments});
    modern(fake, "tools/call", params, Some(name))
}

/// The `result` of a tool call that worked.
fn worked(a: &Answer) -> Value {
    assert_eq!(a.code, 200, "{}", a.text());
    let answer = body_of(a);
    assert_eq!(answer["jsonrpc"], "2.0");
    assert_ne!(answer["result"]["isError"], true, "{answer}");
    assert_eq!(answer["result"]["resultType"], "complete");
    answer["result"].clone()
}

/// The text item parsed, which must equal `structuredContent`.
fn structured(result: &Value) -> Value {
    let items = result["content"].as_array().expect("content");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["type"], "text");
    let text: Value =
        from_slice(items[0]["text"].as_str().expect("text").as_bytes()).expect("JSON text");
    assert_eq!(
        text, result["structuredContent"],
        "the text and structuredContent differ"
    );
    text
}

fn api(fake: &FakeBackend, target: &str) -> Value {
    let a = get(fake, target);
    assert_eq!(a.code, 200, "{target}");
    body_of(&a)
}

fn error_code(a: &Answer) -> i64 {
    body_of(a)["error"]["code"].as_i64().expect("an error code")
}

// --- the tools -------------------------------------------------------------------------------------

#[test]
fn the_tools_are_nine_and_read_only_and_answer_the_apis_own_json() {
    let fake = device();
    let before = (fake.ids(), fake.edit_count());

    let listed = worked(&modern(&fake, "tools/list", json!({}), None));
    let names: Vec<&str> = listed["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, NINE, "no tool but the nine, in this order");
    for tool in listed["tools"].as_array().unwrap() {
        assert_eq!(
            tool["annotations"]["readOnlyHint"], true,
            "{}",
            tool["name"]
        );
        assert_eq!(tool["annotations"]["destructiveHint"], false);
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    }
    assert_eq!(listed["ttlMs"], 60_000);
    assert_eq!(listed["cacheScope"], "private");
    let again = worked(&modern(&fake, "tools/list", json!({}), None));
    assert_eq!(listed, again, "tools/list is deterministic");

    let memos = worked(&tool(&fake, "list_memos", json!({})));
    assert_eq!(structured(&memos), api(&fake, "/api/v1/memos"));
    let memo = worked(&tool(&fake, "get_memo", json!({"id": 1})));
    assert_eq!(structured(&memo), api(&fake, "/api/v1/memos/1"));
    assert_eq!(
        memo["structuredContent"]["memo"]["text"],
        "Buy \"paint\" and a brush,\nthen call Sam \\ today. Grüße"
    );

    let same = [
        ("get_status", json!({}), "/api/v1/status"),
        (
            "list_tasks",
            json!({"state": "all"}),
            "/api/v1/tasks?state=all",
        ),
        ("list_tasks", json!({}), "/api/v1/tasks"),
        ("list_events", json!({}), "/api/v1/events"),
        ("list_projects", json!({}), "/api/v1/projects"),
        ("list_tags", json!({}), "/api/v1/tags"),
        ("list_questions", json!({}), "/api/v1/questions"),
        (
            "list_memos",
            json!({"tag": "Work"}),
            "/api/v1/memos?tag=Work",
        ),
        (
            "list_memos",
            json!({"text": "garden", "page": 1}),
            "/api/v1/memos?q=garden&page=1",
        ),
        (
            "list_memos",
            json!({"project": "Kitchen"}),
            "/api/v1/memos?project=Kitchen",
        ),
    ];
    for (name, arguments, target) in same {
        let result = worked(&tool(&fake, name, arguments));
        assert_eq!(
            structured(&result),
            api(&fake, target),
            "{name} against {target}"
        );
    }
    assert_eq!(
        (fake.ids(), fake.edit_count()),
        before,
        "nothing on the device changed"
    );
}

#[test]
fn a_dated_list_and_the_events_take_their_days_like_the_api() {
    let fake = device();
    let result = worked(&tool(
        &fake,
        "list_events",
        json!({"from": "2026-01-01", "to": "2030-01-01"}),
    ));
    assert_eq!(
        structured(&result),
        api(&fake, "/api/v1/events?from=2026-01-01&to=2030-01-01")
    );
    let result = worked(&tool(&fake, "list_memos", json!({"from": "2020-01-01"})));
    assert_eq!(
        structured(&result),
        api(&fake, "/api/v1/memos?from=2020-01-01")
    );
}

#[test]
fn get_transcript_is_the_words_and_null_without_a_transcript() {
    let fake = device();
    let result = worked(&tool(&fake, "get_transcript", json!({"id": 1})));
    let words = structured(&result);
    assert_eq!(words["format"], 1);
    assert_eq!(words["id"], 1);
    assert_eq!(
        words["text"],
        "Buy \"paint\" and a brush,\nthen call Sam \\ today. Grüße"
    );
    let none = worked(&tool(&fake, "get_transcript", json!({"id": 2})));
    assert_eq!(structured(&none)["text"], Value::Null);
}

#[test]
fn a_long_transcript_with_escapes_survives_the_two_copies() {
    let fake = device();
    let text = "A \"quoted\" line, a back\\slash,\ttab\nnew line \u{1}ctl ünï €. ".repeat(3_000);
    assert!(text.len() > 128 * 1024);
    fake.set_transcript(rec(2), said(&text));
    for name in ["get_transcript", "get_memo"] {
        let a = tool(&fake, name, json!({"id": 2}));
        let result = worked(&a);
        let inner = structured(&result);
        let got = if name == "get_memo" {
            &inner["memo"]["text"]
        } else {
            &inner["text"]
        };
        assert_eq!(got.as_str(), Some(text.as_str()), "{name}");
    }
}

#[test]
fn without_a_token_mcp_is_unauthorised_and_a_token_reads_over_a_socket() {
    let fake = device();
    fake.set_password("correct horse battery").unwrap();
    let token = fake.add_token("agent").unwrap();
    let running = run(fake, |service| service);
    let host = running.host();
    let ask = |bearer: Option<&str>| {
        let auth = bearer.map_or(String::new(), |t| format!("Authorization: Bearer {t}\r\n"));
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        let mut stream = connect(
            running.addr(),
            format!(
                "POST /mcp HTTP/1.1\r\nHost: {host}\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        );
        stream.flush().expect("flushed");
        answer(stream)
    };
    let (code, head, body) = ask(None);
    assert_eq!(code, 401);
    assert!(header(&head, "www-authenticate").is_some_and(|c| c.starts_with("Bearer")));
    assert_eq!(body, br#"{"error":"unauthorised"}"#);
    let (code, _, body) = ask(Some("nota_wrong"));
    assert_eq!(code, 401);
    assert_eq!(body, br#"{"error":"unauthorised"}"#);
    let (code, _, body) = ask(Some(&token));
    assert_eq!(code, 200);
    let tools: Value = from_slice(&body).expect("JSON");
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 9);
}

#[test]
fn a_write_token_gets_the_write_tools_and_a_read_token_does_not() {
    let fake = device();
    fake.set_password("correct horse battery").unwrap();
    let read = fake.add_token("reader").unwrap();
    let write = fake
        .add_token_scoped("writer", nota_core::auth::Scope::Write)
        .unwrap();
    let running = run(fake, |service| service);
    let host = running.host();
    let ask = |token: &str, path: &str, body: &str| {
        let mut stream = connect(
            running.addr(),
            format!(
                "POST {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        );
        stream.flush().expect("flushed");
        answer(stream)
    };
    let list = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
    let tools = |token: &str| -> Vec<Value> {
        let (code, _, body) = ask(token, "/mcp", list);
        assert_eq!(code, 200);
        let value: Value = from_slice(&body).expect("JSON");
        value["result"]["tools"].as_array().unwrap().clone()
    };
    assert_eq!(tools(&read).len(), 9);
    let all = tools(&write);
    assert_eq!(all.len(), 20);
    let delete = all.iter().find(|t| t["name"] == "delete_task").unwrap();
    assert_eq!(delete["annotations"]["destructiveHint"], true);
    assert_eq!(delete["annotations"]["readOnlyHint"], false);
    let create = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"create_task","arguments":{"fields":{"title":"Milk"}}}}"#;
    let (_, _, body) = ask(&read, "/mcp", create);
    let refused: Value = from_slice(&body).expect("JSON");
    assert_eq!(
        refused["result"]["isError"], true,
        "a read token cannot call a write tool"
    );
    // REST: scope first, then the body, then the device (the fake has no agenda to write to).
    let task = r#"{"fields":{"title":"Milk"}}"#;
    assert_eq!(ask(&read, "/api/v1/tasks", task).0, 403);
    assert_eq!(ask(&write, "/api/v1/tasks", "{").0, 400);
    assert_eq!(
        ask(&write, "/api/v1/tasks/1", task).0,
        400,
        "a change needs seen"
    );
    assert_eq!(ask(&write, "/api/v1/tasks", task).0, 503);
}

// --- 2025-11-25 ------------------------------------------------------------------------------------

#[test]
fn the_older_version_initialises_without_a_session_and_calls_tools_without_a_result_type() {
    let fake = device();
    let init = rpc(
        &fake,
        "",
        &json!({"jsonrpc": "2.0", "id": "a", "method": "initialize",
                "params": {"protocolVersion": "2025-11-25", "capabilities": {},
                           "clientInfo": {"name": "t", "version": "1"}}})
        .to_string(),
    );
    assert_eq!(init.code, 200);
    assert_eq!(init.header("mcp-session-id"), None, "no session");
    let init = body_of(&init);
    assert_eq!(init["id"], "a");
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    assert_eq!(init["result"]["serverInfo"]["name"], "microNOTA");
    assert_eq!(init["result"].get("resultType"), None);

    let note = rpc(
        &fake,
        "MCP-Protocol-Version: 2025-11-25\r\n",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    );
    assert_eq!(note.code, 202);
    assert!(note.body.is_empty());

    let v = "MCP-Protocol-Version: 2025-11-25\r\n";
    let ping = body_of(&rpc(
        &fake,
        v,
        r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
    ));
    assert_eq!(ping["result"], json!({}));

    let list = body_of(&rpc(
        &fake,
        v,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
    ));
    assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 9);
    assert_eq!(list["result"].get("ttlMs"), None);
    assert_eq!(list["result"].get("resultType"), None);

    let call = rpc(
        &fake,
        v,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"list_memos","arguments":{}}}"#,
    );
    assert_eq!(call.code, 200);
    let call = body_of(&call);
    assert_eq!(call["result"]["isError"], false);
    assert_eq!(call["result"].get("resultType"), None);
    assert_eq!(structured(&call["result"]), api(&fake, "/api/v1/memos"));

    let modern_only = rpc(
        &fake,
        v,
        r#"{"jsonrpc":"2.0","id":5,"method":"server/discover"}"#,
    );
    assert_eq!(
        error_code(&modern_only),
        -32601,
        "discover belongs to the new version"
    );
}

// --- 2026-07-28 -------------------------------------------------------------------------------------

#[test]
fn discover_names_the_versions_the_tools_capability_and_the_server() {
    let fake = device();
    let found = worked(&modern(&fake, "server/discover", json!({}), None));
    assert_eq!(found["supportedVersions"], json!(K_MCP_VERSIONS));
    assert!(found["capabilities"]["tools"].is_object());
    assert_eq!(
        found["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "microNOTA"
    );
    assert_eq!(found["ttlMs"], 60_000);
    assert_eq!(found["cacheScope"], "private");
    let initialize = modern(&fake, "initialize", json!({}), None);
    assert_eq!(
        error_code(&initialize),
        -32601,
        "no handshake in the new version"
    );
    let ping = modern(&fake, "ping", json!({}), None);
    assert_eq!(error_code(&ping), -32601);
}

#[test]
fn a_request_in_the_new_version_must_agree_with_its_headers() {
    let fake = device();
    let body = |method: &str, name: Option<&str>| {
        let mut params = json!({"_meta": {META_V: "2026-07-28", META_C: {}}});
        if let Some(name) = name {
            params["name"] = Value::from(name);
            params["arguments"] = json!({});
        }
        json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string()
    };
    let with = "MCP-Protocol-Version: 2026-07-28\r\n";

    // The method header: missing, or another method.
    let a = rpc(&fake, with, &body("tools/list", None));
    assert_eq!((a.code, error_code(&a)), (400, -32020), "no Mcp-Method");
    let a = rpc(
        &fake,
        &format!("{with}Mcp-Method: tools/call\r\n"),
        &body("tools/list", None),
    );
    assert_eq!(
        (a.code, error_code(&a)),
        (400, -32020),
        "another Mcp-Method"
    );
    // The name: missing on a call, another tool, or a name on a method that has none.
    let h = format!("{with}Mcp-Method: tools/call\r\n");
    let a = rpc(&fake, &h, &body("tools/call", Some("list_tags")));
    assert_eq!((a.code, error_code(&a)), (400, -32020), "no Mcp-Name");
    let h = format!("{with}Mcp-Method: tools/call\r\nMcp-Name: list_memos\r\n");
    let a = rpc(&fake, &h, &body("tools/call", Some("list_tags")));
    assert_eq!((a.code, error_code(&a)), (400, -32020), "another Mcp-Name");
    let h = format!("{with}Mcp-Method: tools/list\r\nMcp-Name: list_memos\r\n");
    let a = rpc(&fake, &h, &body("tools/list", None));
    assert_eq!(
        (a.code, error_code(&a)),
        (400, -32020),
        "a name where none belongs"
    );
    // The right ones pass.
    let h = format!("{with}Mcp-Method: tools/call\r\nMcp-Name: list_tags\r\n");
    assert_eq!(
        rpc(&fake, &h, &body("tools/call", Some("list_tags"))).code,
        200
    );

    // The version: the header against `_meta`, in both directions, and no header at all.
    let h = "MCP-Protocol-Version: 2025-11-25\r\nMcp-Method: tools/list\r\n";
    let a = rpc(&fake, h, &body("tools/list", None));
    assert_eq!(
        (a.code, error_code(&a)),
        (400, -32020),
        "header older than _meta"
    );
    let a = rpc(
        &fake,
        "Mcp-Method: tools/list\r\n",
        &body("tools/list", None),
    );
    assert_eq!((a.code, error_code(&a)), (400, -32020), "no version header");
    let legacy_meta = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list",
                             "params": {"_meta": {META_V: "2025-11-25"}}})
    .to_string();
    let a = rpc(
        &fake,
        &format!("{with}Mcp-Method: tools/list\r\n"),
        &legacy_meta,
    );
    assert_eq!(
        (a.code, error_code(&a)),
        (400, -32020),
        "_meta older than the header"
    );

    // `_meta` itself: the version and the capabilities are required.
    for params in [
        json!({}),
        json!({"_meta": {META_V: "2026-07-28"}}),
        json!({"_meta": {META_C: {}}}),
    ] {
        let text = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": params})
            .to_string();
        let a = rpc(&fake, &format!("{with}Mcp-Method: tools/list\r\n"), &text);
        assert_eq!(a.code, 400, "{text}");
        assert!(matches!(error_code(&a), -32602 | -32020), "{text}");
    }
    let a = rpc(
        &fake,
        &format!("{with}Mcp-Method: tools/list\r\n"),
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {"_meta": {META_V: "2026-07-28"}}}).to_string(),
    );
    assert_eq!(error_code(&a), -32602, "no capabilities");
}

#[test]
fn an_unknown_version_is_refused_with_the_ones_we_speak() {
    let fake = device();
    for version in ["1900-01-01", "2026-07-29", "x"] {
        let a = rpc(
            &fake,
            &format!("MCP-Protocol-Version: {version}\r\n"),
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        );
        assert_eq!(a.code, 400);
        let error = &body_of(&a)["error"];
        assert_eq!(error["code"], -32022);
        assert_eq!(error["data"]["supported"], json!(K_MCP_VERSIONS));
        assert_eq!(error["data"]["requested"], version);
    }
    let long = "9".repeat(200);
    let a = rpc(
        &fake,
        &format!("MCP-Protocol-Version: {long}\r\n"),
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
    );
    let error = body_of(&a);
    assert_eq!(error["error"]["code"], -32022);
    assert_eq!(
        error["error"]["data"].get("requested"),
        None,
        "a long text is not echoed"
    );
    assert!(!a.text().contains(&long));
}

// --- the transport ----------------------------------------------------------------------------------

#[test]
fn only_post_is_answered_and_a_foreign_origin_is_forbidden() {
    let fake = device();
    for method in ["GET", "DELETE", "PUT", "HEAD"] {
        let a = request(
            &fake,
            &format!("{method} /mcp HTTP/1.1\r\nHost: nota.local\r\n\r\n"),
        );
        assert_eq!(a.code, 405, "{method}");
        assert_eq!(a.header("allow"), Some("POST"));
    }
    let list = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
    for origin in [
        "http://evil.example",
        "http://nota.local.evil.example",
        "http://nota.local:8080",
        "https://nota.local",
        "null",
        "http://nota.local/path",
    ] {
        let a = rpc(&fake, &format!("Origin: {origin}\r\n"), list);
        assert_eq!(a.code, 403, "{origin}");
        assert_eq!(a.text(), r#"{"error":"forbidden"}"#);
    }
    for origin in ["http://nota.local", "HTTP://NOTA.LOCAL"] {
        let a = rpc(&fake, &format!("Origin: {origin}\r\n"), list);
        assert_eq!(a.code, 200, "{origin}");
    }
    assert_eq!(
        rpc(&fake, "", list).code,
        200,
        "no Origin: a script or an agent"
    );
    assert_eq!(
        request(&fake, "GET /mcp/x HTTP/1.1\r\nHost: nota.local\r\n\r\n").code,
        404
    );
}

#[test]
fn a_message_that_is_not_a_request_is_refused_or_ignored() {
    let fake = device();
    let a = rpc(&fake, "", "{not json");
    assert_eq!((a.code, error_code(&a)), (400, -32700));
    assert_eq!(body_of(&a)["id"], Value::Null);
    for text in [
        r#"[{"jsonrpc":"2.0","id":1,"method":"tools/list"}]"#,
        r#"{"id":1,"method":"tools/list"}"#,
        r#"{"jsonrpc":"1.0","id":1,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":null,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":[1],"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":1}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":5}"#,
    ] {
        let a = rpc(&fake, "", text);
        assert_eq!((a.code, error_code(&a)), (400, -32600), "{text}");
    }
    for text in [
        r#"{"jsonrpc":"2.0","id":1,"result":{}}"#,
        r#"{"jsonrpc":"2.0","id":1,"error":{"code":1,"message":"x"}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{}}"#,
    ] {
        let a = rpc(&fake, "", text);
        assert_eq!(a.code, 202, "{text}");
        assert!(a.body.is_empty());
    }
    let a = rpc(
        &fake,
        "",
        r#"{"jsonrpc":"2.0","id":1,"method":"resources/list"}"#,
    );
    assert_eq!((a.code, error_code(&a)), (200, -32601));
    assert_eq!(body_of(&a)["id"], 1);
}

// --- the tools' errors ------------------------------------------------------------------------------

#[test]
fn a_tool_that_cannot_answer_says_so_in_a_result_and_never_echoes_the_request() {
    let fake = device();
    let failed = |a: &Answer, word: &str| {
        assert_eq!(a.code, 200);
        let result = body_of(a)["result"].clone();
        assert_eq!(result["isError"], true, "{result}");
        assert_eq!(result["resultType"], "complete");
        assert!(result.get("structuredContent").is_none());
        assert_eq!(
            result["content"][0]["text"],
            format!(r#"{{"error":"{word}"}}"#)
        );
    };
    failed(&tool(&fake, "get_memo", json!({"id": 99})), "not_found");
    failed(
        &tool(&fake, "get_transcript", json!({"id": 99})),
        "not_found",
    );
    failed(&tool(&fake, "get_memo", json!({})), "bad_request");
    failed(
        &tool(&fake, "get_memo", json!({"id": "1/../2"})),
        "bad_request",
    );
    failed(
        &tool(&fake, "get_memo", json!({"id": "../1"})),
        "bad_request",
    );
    failed(&tool(&fake, "get_memo", json!({"id": 0})), "bad_request");
    failed(&tool(&fake, "get_memo", json!({"id": -1})), "bad_request");
    failed(&tool(&fake, "get_memo", json!({"id": 1.5})), "bad_request");
    failed(
        &tool(&fake, "get_memo", json!({"id": 1, "extra": true})),
        "bad_request",
    );
    failed(
        &tool(&fake, "list_memos", json!({"page": "two"})),
        "bad_request",
    );
    failed(
        &tool(&fake, "list_memos", json!({"page": 0})),
        "bad_request",
    );
    failed(
        &tool(&fake, "list_memos", json!({"from": "2026-13-01"})),
        "bad_request",
    );
    failed(&tool(&fake, "list_memos", json!({"q": "x"})), "bad_request");
    failed(
        &tool(&fake, "list_memos", json!({"tag": ["a"]})),
        "bad_request",
    );
    failed(
        &tool(&fake, "list_tasks", json!({"state": "everything"})),
        "bad_request",
    );
    failed(&tool(&fake, "list_tags", json!([1])), "bad_request");
    failed(&tool(&fake, "list_events", json!("x")), "bad_request");

    let silent = FakeBackend::new(2);
    failed(&tool(&silent, "list_tasks", json!({})), "unavailable");
    failed(&tool(&silent, "list_questions", json!({})), "unavailable");

    // A name no tool has is a protocol error, and not a word of it comes back.
    let a = tool(&fake, "delete_memo", json!({"id": 1}));
    assert_eq!((a.code, error_code(&a)), (200, -32602));
    assert!(!a.text().contains("delete_memo"));
    let a = modern(&fake, "tools/call", json!({"arguments": {}}), None);
    assert_eq!(error_code(&a), -32602);
}

#[test]
fn null_arguments_are_left_out_and_an_empty_text_is_no_filter() {
    let fake = device();
    let result = worked(&tool(
        &fake,
        "list_memos",
        json!({"page": null, "from": null, "tag": null, "text": ""}),
    ));
    assert_eq!(structured(&result), api(&fake, "/api/v1/memos"));
}

#[test]
fn every_tool_is_declared_read_only_and_no_name_suggests_a_write() {
    let fake = device();
    let listed = worked(&modern(&fake, "tools/list", json!({}), None));
    for tool in listed["tools"].as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        assert!(
            name.starts_with("get_") || name.starts_with("list_"),
            "{name} is not a read"
        );
        assert_eq!(tool["annotations"]["readOnlyHint"], true, "{name}");
        assert!(tool["description"].as_str().is_some_and(|d| !d.is_empty()));
    }
    let id = listed["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "get_memo")
        .unwrap();
    assert_eq!(id["inputSchema"]["required"], json!(["id"]));
}

// --- times ----------------------------------------------------------------------------------------

#[test]
fn one_page_of_50_and_one_memo_with_a_128_kib_transcript_answer_within_p_web_action() {
    use nota_core::params::{P_API_PAGE, P_WEB_ACTION};
    use std::time::Instant;

    let fake = FakeBackend::new(120);
    fake.set_api_agenda(Some(world().agenda), Some(ts(NOW)));
    let text = "The quick brown fox, \"quoted\" and \\ escaped,\njumps. ".repeat(3_000);
    assert!(text.len() > 128 * 1024);
    fake.set_transcript(rec(1), said(&text));
    let limit = std::time::Duration::from_millis(P_WEB_ACTION.get());

    let started = Instant::now();
    let page = tool(&fake, "list_memos", json!({}));
    let page_time = started.elapsed();
    let listed = structured(&worked(&page));
    assert_eq!(listed["memos"].as_array().unwrap().len(), P_API_PAGE);

    let started = Instant::now();
    let one = tool(&fake, "get_memo", json!({"id": 1}));
    let memo_time = started.elapsed();
    let memo = structured(&worked(&one));
    assert_eq!(memo["memo"]["text"].as_str(), Some(text.as_str()));

    println!(
        "host timing: list_memos page of {P_API_PAGE} {page_time:?} ({} B), get_memo with {} B of transcript {memo_time:?} ({} B)",
        page.body.len(),
        text.len(),
        one.body.len()
    );
    assert!(page_time < limit && memo_time < limit);
}
