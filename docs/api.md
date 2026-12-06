# The device API and the MCP server

While web mode runs on your home network, the device also answers two machine interfaces on the same address as its page: a
small **JSON API** for your own programs and an **MCP server** for AI agents. Both read what the device knows (memos with their
transcripts and audio, tasks, events, projects, tags, questions, status, usage) and, with a token that is allowed to write,
change the agenda.

This page is the guide to using them: when they answer, how to get a token, a first request, what is protected and how. **The
complete, tested contract** (every route, query word, record, error and limit, with JSON schemas and examples) is
[outlet/README.md](outlet/README.md#the-device-api); this page does not repeat it. The page the same server shows to a browser is
described in [web.md](web.md).

- [Three ways in and out](#three-ways-in-and-out)
- [When it answers](#when-it-answers)
- [Getting a token](#getting-a-token)
- [A first request](#a-first-request)
- [Reading](#reading)
- [Writing](#writing)
- [The MCP server](#the-mcp-server)
- [What it costs the battery](#what-it-costs-the-battery)
- [Protection](#protection)
- [Limits](#limits)

## Three ways in and out

| | Direction | Who starts it | When | Described in |
|---|-----------|---------------|------|--------------|
| **Outlet** | the device sends events to your URL | the device | in its sync sessions (after a recording, at a wake with work, during web mode), never periodically | [outlet/README.md](outlet/README.md#the-outlet-what-the-device-sends) |
| **Pull** | the device asks your workflow for commands (create or change tasks and events) | the device | inside the same sessions, with a delivery | [outlet/README.md](outlet/README.md#the-pull-commands-from-n8n) |
| **API and MCP** | your program or agent reads, and with a write token changes, the device | you | **only while web mode runs** | this page |

The device never listens for the outlet's workflow and never polls it; the API is the opposite door, open only while the device
is awake in web mode.

## When it answers

**Only in web mode, and only on your home network.** The device's Wi-Fi, server and `nota.local` name exist only then. A device
that sleeps answers nothing: a client sees no connection at all, which is not an error of the API. Wake the device and start web
mode first (both buttons together on Home), then ask.

- On the device's **own hotspot**, in **setup mode** and in the hotspot fallback, `/api/…` and `/mcp` answer a plain **404**,
  whatever token is sent.
- Until a **page password** exists they answer **403** `setup required` (404 off the home network).
- Every API request counts as a visitor for web mode's idle limit (5 minutes without one ends it), so a tool that keeps reading
  keeps web mode open.

The address is `http://nota.local/` (or the fallback name `nota-xxxx.local`, or the numeric address shown on the device's
web-ready screen). It is **plain HTTP**, see [Protection](#protection).

## Getting a token

Every request needs an **API token**. Tokens are made on the page, in **Settings › Access** (the *Password and API* group), and
only while a page password is set.

1. Enter a name (at most 24 bytes; it is only for you) and choose **Make token** (read) or **Make write token**.
2. A write token asks for a confirmation that says what it allows. The scope cannot be changed later: to change it, revoke the token
   and make another.
3. The token is shown **once**. It is `nota_` and 32 lowercase letters and digits (160 random bits). The device keeps only its hash,
   so a lost token cannot be shown again.

Up to three tokens exist at once. The list shows each token's name, scope and when it was made and last used. **Revoke** works from
the next request, and removing the page password revokes every token. A token reaches only `/api/v1/…` and `/mcp`: **never** a
page, so no token can read the settings, the secrets or the other tokens.

## A first request

With the device in web mode on your network:

```text
curl -H "Authorization: Bearer nota_xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx" http://nota.local/api/v1/status
```

answers a JSON object such as:

```json
{"format":1,"firmware":"0.1.0","time":"2026-12-05T09:12:44Z","battery":{"percent":87,"millivolts":4012},
 "storage":{"free":6012345344,"total":7948206080,"memos":212},"questions":0,
 "transcription":{"on":true,"key":"set","problem":null,"waiting":0,"failed":0,"not_queued":0,"last_done":"2026-12-05T08:50:10Z"},
 "outlet":{"on":false,"state":"off","waiting":0,"last":null,"problem":null,"gap":null},
 "sync":{"clock":"2026-12-05T09:12:40Z","transcription":"2026-12-05T08:50:08Z","delivery":null,"pull":null}}
```

(the values are an example; the fields are described in [the status object](outlet/README.md#routes)). Times are UTC, and `null`
means never or not known. The status holds no network name, address, URL, token or key.

Every answer carries `{"format":1,…}` (the number of [the published format](outlet/README.md#versions-and-the-addition-rule);
ignore keys you do not know, and check `format` before you trust a shape) and is sent with `Cache-Control: no-store`.

## Reading

All reads are `GET`. Any other method on a read-only path is `405` with `Allow: GET`.

| Route | Answer |
|-------|--------|
| `/api/v1/status` | battery, card space, the transcription and outlet state, the times of the last syncs |
| `/api/v1/memos` | memo records, newest first (no transcript text in the list) |
| `/api/v1/memos/{id}` | one memo with its **whole** transcript |
| `/api/v1/memos/{id}/audio` | the recording as `audio/wav`, `Range` supported |
| `/api/v1/tasks`, `/events`, `/projects`, `/tags`, `/questions` | the agenda's records |
| `/api/v1/usage` | months of usage and its estimated cost |
| `/api/v1/export` | the whole [data file](outlet/README.md#the-data-file-the-archive-and-the-restore) |

Lists come in pages of 50 (`?page=2`); the answer's `next` is the number of the next page or `null`. The filters are query words:
`state` (`open`, `done`, `all`), `project` and `tag` (a name, matched ignoring case and punctuation), `from` and `to` (a day,
`YYYY-MM-DD`, both ends included) and `q` for memos (a text in the title, summary or a tag; not the transcript). The records are
the ones the outlet's events carry, with schemas in [outlet/schema/](outlet/schema/) and examples in [outlet/examples/](outlet/examples/).

Errors are `{"error":"<word>"}` with the status: `bad_request` (400), `unauthorised` (401), `forbidden` (403), `not_found` (404),
`method_not_allowed` (405), `locked` (429), `unavailable` (503: the list or the agenda is not ready, **never an empty list that
looks true**) and `read_failed` (500). A word of your request is never echoed back.

## Writing

A **write** token can `POST` (with a JSON body of at most 8 KiB and `Content-Type: application/json`) to change the agenda: make,
change, finish, reopen and delete tasks and events; create, rename, archive, merge and delete projects and tags; answer a
waiting question; queue a memo's missing step again or delete a memo. The full table is
[in the contract](outlet/README.md#writes). A read token that tries any of it gets `403` before the body is looked at.

A task or an event is the **same command a pull carries**, so one vocabulary and one set of rules serve the workflow and your
program (a project or tag a task names must exist, dates have the same forms):

```text
curl -H "Authorization: Bearer nota_…" -H "Content-Type: application/json" \
     -d '{"fields":{"title":"Call Anna"}}' http://nota.local/api/v1/tasks
```

To **change** an item you must send `"seen"`, the item's `changed` stamp as you read it. If the item changed since (on the device, on
the page, by a connection), nothing happens and the answer is `409` `{"error":"stale","current":{…}}` with the item as it is now:
read it, decide, send again. A refusal by the device's rules is `409` `{"error":"refused","reason":"…"}`, a body that is wrong is
`400` `{"error":"invalid","reason":"…"}`, and a device that cannot take the change now is `503`. A change made this way is an
ordinary change in the journal, and it is an event for the outlet like a change on the page.

**A write token lets a program change and delete the tasks, events, projects, tags and memos of the device**, over plain HTTP on
your home network. Keep a backup (`GET /api/v1/export`), and revoke the token when it is not needed. Settings, the data import,
passwords, keys, the other tokens and updates are out of reach of every token. The API sends no CORS headers, so a web page
cannot use a token.

## The MCP server

The same data is offered to AI agents as a [Model Context Protocol](https://modelcontextprotocol.io/) server.

| Setting | Value |
|---------|-------|
| URL | `http://nota.local/mcp` |
| Transport | Streamable HTTP, `POST` only, JSON answers only: no session and no event stream (`GET` and `DELETE` answer 405) |
| Authentication | the header `Authorization: Bearer nota_…`, the same tokens as the API |
| Protocol versions | `2026-07-28` (stateless) and `2025-11-25`; another version is refused with `-32022` and the list of supported ones |

A client's settings call these things by different names; the three values are the URL, the HTTP transport and the header. A
request with an `Origin` that is not the device itself is refused (`403`: a web page on another site cannot use it); a client
that sends none passes.

**Read tools** (a read token gets these nine): `get_status`, `list_memos`, `get_memo`, `get_transcript`, `list_tasks`,
`list_events`, `list_projects`, `list_tags`, `list_questions`. They return the same JSON as the API's routes, as structured content
and as a text copy, and fail the same way (a tool error result, never a quietly empty answer).

**Write tools** (a write token also gets these; a read token does not see them): `create_task`, `update_task`, `set_task_done`,
`delete_task`, `create_event`, `update_event`, `delete_event`, `edit_project`, `edit_tag`, `answer_question`, `memo_action`.
They answer as the REST writes do, and the tools that delete or merge are marked destructive so a client can ask before it acts.

The details of the newer protocol version were written from its published changelog and third-party descriptions and have been
exercised against a script, not against a released client; if a client refuses the handshake, the older version is the one to try.

## What it costs the battery

The device does not sleep while web mode runs, and the radio stays on. A tool that polls every few seconds therefore keeps the
device awake for as long as it runs. Read what you need, once, and let web mode end (5 minutes without a request). On the board
a page of 50 records answers in about 0.1 s and one memo with a 128 KiB transcript in about half a second, twice that over MCP,
which writes the JSON twice (measured on the board).

## Protection

- **Plain HTTP.** The token crosses the network unencrypted; anyone who can read your network's traffic can read it. The device
  serves no TLS; it is a home-network tool.
- **Tokens are hashed** (SHA-256) in the device's encrypted settings; a token is shown once, logged never, and in no export. Tokens
  start with `nota_` so a leak is recognisable.
- **A wrong token counts.** A request with no token is `401` with `WWW-Authenticate: Bearer` and counts for nothing; a presented
  token that is wrong counts as a failure, and after five in a row the API answers `429` with `Retry-After` for five minutes,
  for every client and for the right token too, and again after each further failure.
- **The scopes are enforced by the device**, in one place before any route: the gate checks the token, and a route only reads the
  scope the gate found.
- **A leaked token** can read everything the API shows (memos with their transcripts and audio, tasks, events); a write token can
  change it. Revoke it on the page and make a new one.
- **The device logs** states, counts, ids, classes and times, never a token, a transcript or an event's content.

The full security notes are in [outlet/README.md](outlet/README.md#security).

## Limits

| What | Value |
|------|-------|
| Tokens at once | 3 |
| Records to a page | 50 |
| Failed tokens before the wait | 5, for 5 minutes |
| A write's body | 8 KiB |
| Workers answering at once | 2 (a third request waits) |
| Idle before web mode ends | 5 minutes |
