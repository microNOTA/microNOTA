# microNOTA's interfaces: the outlet, the device API, the data file

This is the guide for people who build something on the other side of a microNOTA: a receiver for the events the device
sends (the **outlet**, made for the user's own n8n), the commands it can answer with (the **pull**), a tool or an agent that
reads the device (the **API** and the **MCP server**), and the files the page exports and imports (the **data file**). It is
the published contract: every JSON shape in it has a machine-readable schema and an example that a host test checks.

The format version is `K_OUT_FORMAT` (`crates/core/src/params.rs`), **1** today. Every top-level message the device writes
carries it as `format` (and a request carries it as the header `X-Nota-Format`). How the version changes is in
[Versions](#versions-and-the-addition-rule).

- [Files](#files)
- [The outlet: what the device sends](#the-outlet-what-the-device-sends)
- [The pull: commands from n8n](#the-pull-commands-from-n8n)
- [The device API](#the-device-api)
- [The MCP server](#the-mcp-server)
- [Calendar files](#calendar-files)
- [The data file, the archive and the restore](#the-data-file-the-archive-and-the-restore)
- [Limits](#limits)
- [Versions and the addition rule](#versions-and-the-addition-rule)
- [Security](#security)
- [Kept honest by host tests](#kept-honest-by-host-tests)

## Files

| Path | What |
|------|------|
| `schema/request.json` | The request to the outlet: `type` `delivery`, `pull` or `test`, the device, `pull`, and `events` (a gap record, the command results, then events). Holds every shape a request can contain. |
| `schema/event.json` | One event: the seven kinds, `op`, `source`, `command`, `change` and the item in `data`. |
| `schema/gap.json` | The gap record: events dropped from a full outbox. |
| `schema/command_results.json` | The results of one command batch, sent at the head of the next delivery. |
| `schema/audio_meta.json` | The `meta` part of an audio request (`multipart/form-data`). |
| `schema/task.json`, `schema/calendar_event.json`, `schema/memo.json`, `schema/question.json` | The records: the `data` of an event, and what the device API and the data file show. |
| `schema/data.json` | The data file (`NOTA <date>.json`) that the page exports and imports. |
| `schema/pull_answer.json` | What n8n answers with: a batch of commands. The only shape n8n writes. |
| `examples/<schema>.<what>.json` | One example per event kind, the gap, the results, a request of each type, command batches (one with every op), the audio `meta`, a sample data file. The name before the first dot is the schema file the example is checked against. |

The schemas are JSON Schema 2020-12. Every object is closed (`additionalProperties: false`) so the device's own output is held
to the table; a receiver should still ignore a key it does not know, because a format version grows by adding optional keys,
values and event kinds. The list envelopes of the API (`{"format":1,"tasks":[…],"next":2}`) and the API's status
and usage objects have no schema file; they are described in words below, and the records inside them are the schemas above.

## The outlet: what the device sends

microNOTA tells the user's n8n what happens on the device, as **events**, and n8n can answer with **commands** (next section).
The device is always the one that calls: it never listens for n8n.

### Setting it up

On the device's page, **Settings › Connections**, group **Outlet**: `OUTLET` on, the **URL**, the **token** and the switches. The URL must be an
`https://` address with a certificate from a public authority (the device checks it; it does not accept a private one), at
most 512 bytes, with no user name or password in it, and **redirects are not followed** (a `3xx` is a wrong URL). The token is
at most 256 printable characters without a space; the page never shows it again. Every request carries it as

```text
Authorization: Bearer <token>
```

so a receiver needs only the **bearer token** check; in n8n that is a Webhook node with *Header Auth* whose header name is
`Authorization` and whose value is `Bearer ` and the token. The other headers of a request are `Content-Type`
(`application/json`, or `multipart/form-data` for audio), `X-Nota-Format` (the format version), `X-Nota-Kind` (`delivery`,
`pull`, `test` or `audio`) and `User-Agent: microNOTA/<firmware version>`. The URL's path and query are the user's secret as
well (a webhook's path is one); the device never logs them and the data file leaves the URL out.

Turning `OUTLET` on, or changing the URL, does **not** send what happened before. The page offers that on purpose (see
[Send existing data](#send-test-and-send-existing-data)). Changing the URL asks whether to empty the outbox; turning
`OUTLET` off keeps the outbox and sends nothing.

### When the device sends

The device uses the radio only in short **sync sessions** and in web mode, and the outlet rides on them:

- after a recording is kept, when a wake has work, and while web mode runs on the home network, on the same conditions as the
  transcription sessions (a saved home network, enough battery, the battery saver, the join cooldown);
- never on the device's own hotspot, never at a wake of its own, never periodically, and **never because n8n has something to
  say**: a device that makes no session makes no request. An untouched device catches up at its next recording, wake with work
  or web mode. A session is also started for the outlet alone: `TRANSCRIBE` off or no key does not matter.

In a session the outlet's requests come after the transcription and organising requests, one connection at a time: first the
**deliveries** (events, in batches), then the **audio** if it is on, then the **pull** (the last delivery carries it, or a
request of its own). The session ends when the outbox is empty (or waiting, see below) and the pull is done.

While web mode runs on the home network an event is delivered about **10 seconds** after it happened (several events of one
action go together; a burst is held at most twice that), and the pull runs at the start of web mode and after each delivery.

### The outbox

An event is written to the **outbox** on the card in the same step that makes the change it reports, so after a power loss
either both exist or neither does. The outbox survives sleep, reboot and power loss; an event leaves it only after the
receiver answered with a success. It holds at most `P_OUT_MAX` events or bytes (see [Limits](#limits)); when it is full the oldest
events are dropped and the next delivery says so with a [gap record](#gaps-and-order). A memo that is deleted takes its events
and its audio still in the outbox with it: its content is not sent after the user deleted it, and `memo.deleted` is sent
instead. The page's **Clear** empties the outbox.

### The request

A request is a `POST` of JSON:

| Key | Meaning |
|-----|---------|
| `format` | The format version. |
| `type` | `delivery` (events, perhaps with the pull), `pull` (only a request for commands, `events` empty) or `test` (the page's Send test, no events). |
| `device` | The device's name on the network (`nota`, or `nota-1a2b` when that was taken). |
| `sent` | When the request was made (UTC). |
| `pull` | `{"after": …}` where this request asks for commands, else `null`. `after` is the id of the last command batch the device finished, or `null`. |
| `events` | A [gap record](#gaps-and-order) if one is owed, the [command results](#results), then the events in order. |

A request of each type, as the device writes it (the first has an event, so the pull flag is set and `after` is still
`null`; more examples are in `examples/`, among them [`request.delivery.json`](examples/request.delivery.json) with a gap, results and
two events):

```json
{
  "format": 1,
  "type": "delivery",
  "device": "nota-1a2b",
  "sent": "2026-11-01T14:02:11Z",
  "pull": {
    "after": null
  },
  "events": [
    {
      "id": "3f9a1c22-121",
      "kind": "memo.transcribed",
      "format": 1,
      "at": "2026-11-01T14:02:11Z",
      "zone": "Europe/Berlin",
      "local": "2026-11-01T15:02:11+01:00",
      "device": "nota-1a2b",
      "source": "voice",
      "data": {
        "id": 7,
        "file": "R0000007",
        "started": "2026-11-01T14:02:11Z",
        "length_s": 12,
        "states": {
          "transcribe": "done",
          "organise": "not_organised"
        },
        "title": null,
        "summary": [],
        "tags": [],
        "people": [],
        "projects": [],
        "tasks": [],
        "events": [],
        "changes": [],
        "notes": [],
        "model": null,
        "organised_at": null,
        "usage": null,
        "audio": null,
        "text": "Call the plumber about the leak on Thursday, and remind me to send the invoice on Friday.",
        "text_len": 89
      }
    }
  ]
}
```

```json
{
  "format": 1,
  "type": "pull",
  "device": "nota-1a2b",
  "sent": "2026-11-01T14:02:11Z",
  "pull": {
    "after": "b-18"
  },
  "events": []
}
```

```json
{
  "format": 1,
  "type": "test",
  "device": "nota-1a2b",
  "sent": "2026-11-01T14:02:11Z",
  "pull": null,
  "events": []
}
```

### Events

Every event carries a **stable `id`**, the `kind`, the `format`, the time it happened (`at` in UTC, `local` on the device's wall
clock with its offset, and the `zone`), the `device`, the `source` and the data of its kind in `data`. **`data` is the item
after the change, in full**, so a receiver needs no earlier event to use it. Nothing in `data` says what changed; `op` does
(for the two item kinds).

| Kind | When | `data` |
|------|------|--------|
| `memo.recorded` | a recording is kept | the memo: id, `file` (`R0000007`), `started`, `length_s`, the two `states` |
| `memo.transcribed` | a transcript is stored | the memo and the transcript (below) |
| `memo.organised` | a memo's result is committed | the memo with `title`, `summary`, `tags`, `people`, `projects`, the ids of the `tasks` and `events` it made, its `changes` and `usage` |
| `memo.deleted` | a memo is deleted | the memo's `id` and `file` (the other fields are only what the device still knew) |
| `task.changed` | a task is created, changed, done, reopened or deleted, by any source | the task in full ([`schema/task.json`](schema/task.json)) |
| `event.changed` | the same for an event of the calendar | the event in full ([`schema/calendar_event.json`](schema/calendar_event.json)) |
| `question.settled` | a question is answered or dropped | the question, its `outcome` and the `change` its answer made ([`schema/question.json`](schema/question.json)) |

Each kind has its own switch on the page (all on by default). A voice change that touches several items gives one event per
item in one delivery, each naming the change (`change`, `ch-12`); its undo gives the events of the restored state.

- **`op`** (only `task.changed` and `event.changed`, always there): `created`, `changed`, `done`, `reopened`, `deleted`,
  `undone` (an undo gave the old state back) or `snapshot` (the current state, sent for [Send existing data](#send-test-and-send-existing-data) and for a [stale command](#commands)).
- **`source`**: `voice` (the spoken organising), `device` (the buttons and the recording itself), `page` (the web page, also an
  import), `outlet` (a command from n8n) or `connector` (a change that came from the other side of a calendar or task
  connection). A change the device makes because of a command is an event like any other, with
  source `outlet` and `command` set to the command's id (`b-18/2`), so a workflow can ignore its own changes and needs no
  memory to avoid a loop. A `connector` change is the same for a workflow that also reads the calendar or the task list the
  connection syncs with: it can ignore the changes that provider already told it about.
- **`links`** in a task's and an event's `data` (`[]` for none): where the item is kept on the other side of a connection, as
  `{"connection":"calendar"|"tasks","id":…,"href":…|null,"occurrence":…|null}` (the provider's id, its address within the server
  where it has one, the occurrence of a series where it tells them apart). The remote version and the sync's bookkeeping stay on
  the device. The items of a device without a connection have `[]`.
- **Items carry their own `source`** (`page`, `memo` with the memo's number, or `deleted`): where the item came
  from, not who made this change. A task a command creates has the item source `page` and the event source `outlet`.
- **Transcripts.** With **include transcripts** on (the default) `memo.transcribed` and `memo.organised` carry the transcript in
  `data.text` and its size in bytes in `data.text_len`. A transcript longer than `P_OUT_TEXT_MAX`, or one that would make the
  request bigger than the device's body limit, is cut at a character boundary and `text_cut` is `true` (the same flag for both
  cuts; `text_len` stays the whole size). With transcripts off there is `text_len` and no `text`. A transcript that was removed
  from the card before its delivery arrives **without `text`** (and without `text_cut`). The whole text stays on the card and in
  the API.
- The `usage` of a memo is `{tx_s, in, out, est}`: seconds of audio transcribed and tokens of the language model, with `est`
  naming the figures the device estimated because the service reported none.

An event, as it is written:

```json
{
  "id": "3f9a1c22-121",
  "kind": "memo.transcribed",
  "format": 1,
  "at": "2026-11-01T14:02:11Z",
  "zone": "Europe/Berlin",
  "local": "2026-11-01T15:02:11+01:00",
  "device": "nota-1a2b",
  "source": "voice",
  "data": {
    "id": 7,
    "file": "R0000007",
    "started": "2026-11-01T14:02:11Z",
    "length_s": 12,
    "states": {
      "transcribe": "done",
      "organise": "not_organised"
    },
    "title": null,
    "summary": [],
    "tags": [],
    "people": [],
    "projects": [],
    "tasks": [],
    "events": [],
    "changes": [],
    "notes": [],
    "model": null,
    "organised_at": null,
    "usage": null,
    "audio": null,
    "text": "Call the plumber about the leak on Thursday, and remind me to send the invoice on Friday.",
    "text_len": 89
  }
}
```

The other kinds are in `examples/event.memo-recorded.json`, `examples/event.memo-organised.json`,
`examples/event.memo-deleted.json`, `examples/event.task-changed.json`, `examples/event.event-changed.json` and
`examples/event.question-settled.json`.

### Ids and repeats

An event's `id` is `<epoch>-<n>`: eight hex digits drawn once for the outbox (a card wipe starts a new one) and the number of
the outbox line, which only grows. **The id is the same on every repeat.** Delivery is
**at least once**: a request whose answer was lost, or that got a non-success answer, is made again with the same events and
the same ids, in this session or the next. A receiver must drop an id it has seen: *Remove Duplicates* on `id`, kept across
executions, is the whole rule. The command results and the gap record have no `id`; a repeated results record is the same
`batch`.

A retry is built again from the outbox, so it may carry more events than the failed try did; the events that were in both keep
their ids.

### Gaps and order

Events are delivered **in the order they happened**, in requests of at most `P_OUT_BATCH` events or bytes; the records of one
journal change (all the events a single voice change or import made) are never split between two requests, and a group that
is larger than a request goes alone. Within one device a receiver can rely on that order as long as no gap is reported.

At the head of a request, before any event, come two kinds of record that have no `id`:

- the **command results** of the last batch the device applied ([Results](#results)); and
- the **gap** record when events were dropped from a full outbox (a gap goes first, then the results):

```json
{
  "kind": "gap",
  "format": 1,
  "dropped": 40,
  "from": "2026-11-01T02:26:40Z",
  "to": "2026-11-01T14:02:11Z"
}
```

`dropped` is how many events were lost and `from`/`to` the time span they covered. **`dropped: 0` means the count is unknown**
(a damaged line, a lost state file); a gap never has 0 otherwise. The data is not lost: the export and the API still have it.
The page's status shows the gap too.

### What the device does with the answer

Any `2xx` is a success: the events of the request are delivered and leave the outbox. The body is read only when it is JSON
and holds `commands` ([the pull](#the-pull-commands-from-n8n)); a plain `OK`, `{}` or an empty body is fine. Everything else is
sorted into three classes:

| Answer | Class | The device |
|--------|-------|------------|
| any `2xx` | **delivered** | removes the events |
| no connection, DNS or TLS failure, a timeout (`P_OUT_TIMEOUT`), a lost answer, `408`, `409`, `425`, `429`, any `5xx` | **try again** | keeps the events, waits (`Retry-After` if it is at least a second and fits the session, else a short pause), and tries again up to `P_OUT_TRIES` failed requests in this session; then it waits for the next session. A certificate that is not valid yet or has expired is a try again too (the clock is synced first in the next session). |
| `401`, `403` | **outlet problem**: `token` | stops deliveries and pulls |
| `404`, `410`, `405`, any `3xx` | outlet problem: `not-found` | the same |
| `413` | outlet problem: `too-large` | the same |
| any other `4xx` (`400`, `415`, `422`, …) | outlet problem: `unreadable` | the same: a retry would send the same thing |
| a certificate that does not verify | outlet problem: `certificate` | the same |
| a `2xx` whose body is over 64 KiB, is cut, holds `commands` that are not a batch, or names a newer `format` | outlet problem: `unreadable` | the same; the request is not counted as delivered |

An **outlet problem** stops the outlet until the user changes the URL or the token or presses **Send test** and it passes;
the page and the device's `SENDING ›` card show it, and **it never stops transcription or organising**. Nothing is shown at
every failed try.

Answer fast: a request gives up after 20 seconds. If a workflow is slow, respond first and work after (n8n's *Respond to
Webhook* node, or the Webhook node set to respond immediately); a late answer is a try again, and the repeat is harmless
because of the [ids](#ids-and-repeats).

### Audio

With **send audio** on (default off), each recording kept while the switch is on is sent once, as its own request after the
session's deliveries. It is a `multipart/form-data` request with two parts: **`meta`** (`application/json`) and **`audio`**
(the file `R0000123.WAV`, `audio/wav`, exactly as it lies on the card). The `X-Nota-Kind` header is `audio`.

```json
{
  "format": 1,
  "type": "audio",
  "device": "nota-1a2b",
  "memo": "R0000123",
  "event": "3f9a1c22-120",
  "length_s": 95
}
```

- `memo` is the file name without the extension and `event` the `id` of the memo's `memo.recorded` event, so a workflow can
  join the audio to the event it has already received. **`event` is the empty string where `memo.recorded` is switched off**
  (no such event is sent), and also for the audio of an existing recording whose latest event is not `memo.recorded`.
- A recording longer than `P_OUT_AUDIO_MAX` is not sent; its `memo.recorded` says `"audio": "too_long"` and no audio request
  is made. That is only said while the switch is on; the limit itself is sent.
- The file is read from the card in pieces, never held whole. It is kept in the outbox until a success, and sent again whole after
  a failure (up to `P_OUT_TRIES` in a session). The answer's body is never read. Audio is never sent while the switch is off,
  also not by a retry; turning it off drops the audio still waiting. Recordings made before the switch was turned on are not sent
  by it: **Send existing data** offers them as a separate choice with their total size.

**The proxy's body limit.** Audio is large: about 1.9 MB a minute, 4 MB for a two-minute memo, 58 MB for the longest that is
sent (30 minutes). A reverse proxy in front of n8n usually limits request bodies, and nginx defaults to **1 MiB**
(`client_max_body_size`); n8n has a payload limit of its own (`N8N_PAYLOAD_SIZE_MAX`). **Raise both before you turn on send
audio.** The events are small (a request is up to 320 KiB, usually a few KB), so they pass either way. A `413` is an outlet
problem (`too-large`): it stops the whole outlet, events too, until you fix the limit and press Send test. The device allows
about 20 seconds plus one second per 50 KB for an audio request.

### Send test and Send existing data

**Send test** (on the page, while web mode runs on the home network) sends one request of `type` `test` with no events at
once and shows the class and the HTTP status on the page. It needs the URL, the token and the home network; it never enters the
outbox, is no delivery and no try, and a pass lifts an outlet problem and lets the waiting events go. Answer it like a delivery
(any `2xx`).

**Send existing data** puts into the outbox what was there before the outlet was on: one `memo.organised` per organised memo
(or `memo.transcribed` for a transcribed one, or `memo.recorded`), the memo's *furthest* event, and one `task.changed` and
`event.changed` with `op` `snapshot` per open task and per event. A kind that is switched off is not sent. The lines are
delivered like any others, in slices; the page asks first and names the counts. An optional box adds the audio of the existing
recordings (only while send audio is on). Two points for a receiver: their `at` is **the moment of the run**, and the memo's
own recording time stays in `data.started`; and **sending twice sends twice**, with new ids, so a workflow should key on the
item (`data.id`), not only on the event id.

## The pull: commands from n8n

How a change made elsewhere (a task done in Vikunja, an event made in a calendar) gets to the device without the device ever
listening: the device **asks**, n8n **answers with commands**.

### When it asks

With `OUTLET` and **pull** on (the default), every session that reaches the outlet ends with a pull: the last delivery of the
session carries `"pull": {"after": …}`, or, when there was nothing to deliver, one request of `type` `pull` does. In web mode the
pull also runs at its start. **Commands are taken only from the answer of a request that asked** (`pull` not `null`); a batch in
any other answer is ignored. A device that makes no session makes no pull, and nothing wakes it for one.

`pull.after` is the `batch` id of the last batch the device **finished**. So the rule for n8n is simple: queue a batch under an
id of your own; if the request's `pull.after` is that id, the device has it, so answer without commands; otherwise answer with
it. A lost answer therefore never applies a batch twice, and neither does a power cut in the middle of one (the device resumes
a batch it sees again and reports what it already did as `applied`).

### The answer

The answer is any `2xx` with a JSON body. Without a `commands` key (or without JSON) it is a plain acknowledgement.

```json
{
  "format": 1,
  "commands": {
    "batch": "b-21",
    "items": [
      {
        "id": "1",
        "op": "create",
        "item": "task",
        "fields": {
          "title": "Call the plumber",
          "due": {
            "date": "2026-11-05",
            "time": "15:00"
          },
          "project": "Home"
        },
        "ref": "vk:77"
      },
      {
        "id": "2",
        "op": "done",
        "item": "task",
        "target": {
          "ref": "vk:42"
        }
      }
    ]
  }
}
```

`commands.batch` is your id for the batch (any string; the device reports it back); `items` are applied in order. Send only
objects: the device tolerates something else in the list (`null`, a string) by reporting that position `refused`/`malformed`,
but the schema does not allow it. `format` may be left out (it reads as the current one); a newer one is an outlet problem.
An empty batch is fine:

```json
{
  "format": 1,
  "commands": {
    "batch": "b-20",
    "items": []
  }
}
```

At most `P_PULL_MAX` commands of one batch are applied. For a longer one the first `P_PULL_MAX` are applied and reported, the
batch is **not** marked finished (so `pull.after` does not move to it) and the rest get no result: keep batches short and
send the remainder as a new batch.

### Commands

Each command has `op`, `item` (`task` or `event`) and, except for `create`, a `target`.

| `op` | Meaning | Needs |
|------|---------|-------|
| `create` | make a task or an event | `fields` with a `title`; optional `ref` |
| `change` | change fields of one | `target`, `fields` (only the named fields change) |
| `done`, `reopen` | finish or reopen a **task** | `target` |
| `delete` | delete a task or an event | `target` |
| `set_ref` | set the item's external reference (an empty `ref` clears it) | `target`, `ref` |

- **`target`** is `{"id": 12}` (the device's number, as in the records) **or** `{"ref": "vk:42"}` (the external reference), never
  both. A reference is looked up among the items of the command's kind.
- **`fields`**: `title`, `description` (task), `due` (task, `{"date": "YYYY-MM-DD", "time": "HH:MM"}`, the time optional),
  `start` and `end` (event; `end` is `{"until": {…}}` or `{"minutes": 45}`), `place`, `people`, `notes` (event), `priority`
  (task, 0 to 5), `project` and `tags` (task; **by name, and the name must exist**: a command never makes a project or a tag),
  `reminders` (the whole list: `{"before": 30}` minutes before, or `{"at": {"date", "time"}}`). Dates are on the **device's
  wall clock** in its zone. A field that is absent stays as it is; `null` clears `due`, `start` and `end`; lists and
  `reminders` replace the whole list. A task's `source` and ids cannot be set.
- **`seen`** is optional: the item's `changed` stamp as you last saw it. If the item changed on the device after that time the
  command is **refused as stale**, the device's version wins, and its current state is sent again as a `snapshot` event.
  Without `seen` a change is applied over whatever is there.
- Text over 2000 characters, a name over 40, more than 5 reminders or a reference over `P_EXT_REF_MAX` bytes is `refused` with
  class `limit`.
- A command works like a page edit: it is journaled at once, visible on the device's screens, and the event it makes has
  source `outlet`. **A command never deletes a memo, a recording or a transcript, never changes a setting, and never touches
  the outlet, the page password or the API tokens**: only tasks and events exist for it.

### Results

Every command's outcome comes back in the **next delivery**, in one record per batch, before any other event:

```json
{
  "kind": "command.result",
  "format": 1,
  "batch": "b-18",
  "results": [
    {
      "cmd": "b-18/0",
      "outcome": "applied"
    },
    {
      "cmd": "b-18/1",
      "outcome": "unchanged"
    },
    {
      "cmd": "b-18/2",
      "outcome": "stale"
    },
    {
      "cmd": "b-18/3",
      "outcome": "refused",
      "class": "unknown"
    },
    {
      "cmd": "b-18/4",
      "outcome": "refused",
      "class": "malformed"
    }
  ]
}
```

| `outcome` | Meaning |
|-----------|---------|
| `applied` | done; the item's event follows (`source` `outlet`, `command` `b-18/0`) |
| `unchanged` | the item already was as asked (done when done, a change that sets what is there, a `create` whose `ref` an item of that kind already carries); nothing changed, so re-sending a `create` is safe |
| `stale` | the item changed on the device after `seen`; nothing changed and a `snapshot` of the item follows |
| `refused` | with a `class`: `unknown` (no such item), `ambiguous` (two items carry the reference), `invalid` (a rule of the device: a date it refuses, an end not after the start, an unknown project or tag, a bad priority, an empty title), `limit` (a length or a count), `malformed` (not a command) |

`cmd` is `<batch>/<index>`, the position in your batch counted from 0. Nothing in one command is applied halfway.

**When the results arrive.** They go with the next delivery of a session that still has a request to make, or with the next
session. After a pull in web mode the applied commands' events are delivered about 10 seconds later; a batch that made no event
(only `unchanged`, `unknown` and the like) writes its results line but does not start a delivery. **A batch applied in a session
outside web mode is reported in the next session's first delivery, which may be hours later**, so n8n answers by `pull.after`
and never re-applies on its own.

### External references

A task or an event carries at most one **external reference** (`ref`, at most `P_EXT_REF_MAX` bytes, `null` for none), set by
a `create` or a `set_ref`, kept through every change, and sent in every record of the item. The device never interprets it. It
lets a workflow map device ids to Vikunja ids or calendar uids without a store of its own; a command that names an item by a
reference that two items of its kind carry is refused (`ambiguous`). The page shows references read-only on an item's edit
card.

### What the user sees

When the screen is on and commands changed something, the device shows one toast, `N changes from n8n`; asleep, nothing is
shown and no wake is made. Every change by a command can be undone on the page (**Settings › Connections › Outlet › Changes from n8n**, the
last 100): the undo goes out as an ordinary page edit. The list has no Clear (deleting `NOTA/OUT/UNDO.JSL` or a card wipe
empties it), and the settings page grows by about 12 KB with 100 listed changes.

## The device API

A JSON API for other tools and agents. A token of the **read** scope only reads; a token of the **write** scope can also change the
agenda (tasks, events, projects, tags, waiting questions) and process or delete memos, see [Writes](#writes). Everything else (settings,
the data import, passwords, keys, the other tokens, updates) is out of reach of every token. n8n's changes still come by the
[pull](#the-pull-commands-from-n8n).

### When it answers

**Only while web mode runs on the home network.** The device's Wi-Fi, web server and `nota.local` name exist only then; a
device that sleeps answers nothing, and a client that tries finds no connection at all (that is not an error of the API: wake
the device with both buttons on Home, then ask). On the device's own hotspot, in setup mode and in the hotspot fallback `/api/…`
and `/mcp` are a plain 404, whatever token is sent. Every API request counts as a visitor for web mode's idle limit (5 minutes
without one ends it), so a tool that keeps reading keeps web mode open, and the battery pays for it.

The address is `http://nota.local/` (or the fallback name `nota-xxxx.local`, or the numeric address shown on the web-ready
screen). It is plain HTTP; see [Security](#security).

### Tokens

Every request needs an **API token**: `Authorization: Bearer nota_…`. Tokens are made on the page (**Settings › Access**, the *Password and API*
group), only while a page password is set, named, up to `P_API_TOKENS` at once. A token is `nota_` and 32 characters (160 random
bits) and is **shown once**; the device keeps only its hash. A token has a **scope**, chosen when it is made: `read` (the default) or
`write`. A write token needs a confirmation on the page that says what it allows; the scope cannot be changed later (revoke the token and
make another), and tokens made before scopes existed are read tokens. Revoking a token works from the next request; removing the page
password revokes them all.

- No valid `Authorization: Bearer` header: `401`, `WWW-Authenticate: Bearer`, `{"error":"unauthorised"}`, and nothing else; also when
  the page has no password. A request with no token counts for nothing.
- A token that is presented and wrong counts as a failure; after `P_AUTH_TRIES` in a row the API answers `429` with
  `Retry-After` (seconds) and `{"error":"locked"}` for `P_AUTH_LOCK`, for every client and also for the right token, and again
  after each further failure.

### Routes

The reads below are `GET` (`405`, `Allow: GET`, for any other method of a path that has no write; a read token that tries a write is `403`, see [Writes](#writes)). Every answer is JSON with
`Cache-Control: no-store`, apart from the audio.

| Route | Answer |
|-------|--------|
| `GET /api/v1/status` | the status object (below) |
| `GET /api/v1/memos` | memo records, newest first |
| `GET /api/v1/memos/{id}` | one memo with its whole transcript |
| `GET /api/v1/memos/{id}/audio` | the recording as `audio/wav`, with `Range` |
| `GET /api/v1/tasks` | task records |
| `GET /api/v1/events` | calendar event records |
| `GET /api/v1/projects`, `/tags`, `/questions` | projects, tags, the waiting questions (one page each) |
| `GET /api/v1/usage` | months and total of the usage and its cost (below) |
| `GET /api/v1/export` | the [data file](#the-data-file-the-archive-and-the-restore) |
| `POST /mcp` | the [MCP server](#the-mcp-server) |

**Lists** are `{"format":1,"<key>":[…],"next":2}` with `<key>` one of `memos`, `tasks`, `events`, `projects`, `tags`, `questions`;
`P_API_PAGE` records to a page, `next` the number of the next page or `null` on the last. A page past the end is an empty list
with `next` `null`. The records of tasks, events, questions and memos are exactly the records of the events' `data`
([`schema/task.json`](schema/task.json), [`schema/calendar_event.json`](schema/calendar_event.json),
[`schema/question.json`](schema/question.json), [`schema/memo.json`](schema/memo.json)). A project is
`{"name","description","archived","aliases","open","done","memos"}` (`aliases`: the other names it answers to, an empty list for none) plus, for a sub-project, `"parent"` (its parent's name; the key is absent for a top-level project, like a task's `project_parent`), and a tag `{"name","tasks","memos"}`; they have no ids, because
everything refers to them by name.

| Query word | Where | Meaning |
|------------|-------|---------|
| `page` | lists | 1 and up |
| `state` | tasks | `open` (the default), `done` or `all`; tasks come in the order of their numbers |
| `project`, `tag` | tasks, memos | a name, matched ignoring case and punctuation; both together are an AND |
| `from`, `to` | events, memos | `YYYY-MM-DD`, both ends included, either may be left open |
| `q` | memos | a text found in the title, a line of the summary or a tag; **not** the transcript, the people or the notes, so only organised memos match |

Events are ordered by the minute they begin; one that spans midnight is in every day it covers; **undated events come last and are
listed only when both ends are open**. For memos `from`/`to` are the **local days of the recording's start**; a memo recorded
before the clock was set is listed only when both ends are open. A list item of `memos` has no `text` and no `text_len`; `memos/{id}`
is `{"format":1,"memo":{…}}` with `text` and `text_len`, the **whole** transcript (not the outlet's cut). The audio route answers
`206` with `Content-Range` (or `416`) for a `Range`. An answer recording (the reply to a question), a deleted memo and an unknown id
are `404`, as is anything that is not a plain number.

**Errors** are `{"error":"…"}`: `bad_request` (400, a query that does not parse), `not_found` (404), `method_not_allowed` (405),
`unauthorised` (401), `locked` (429), `unavailable` (503, the list or the agenda is not ready or did not answer: never an empty list
that looks true) and `read_failed` (500).

**The status object** has `format`, `firmware`, `time` (UTC, or `null` without a clock), `battery` (`{"percent","millivolts"}`),
`storage` (`{"free","total","memos"}`, bytes and count; `null` without a card), `questions`, `transcription` (`on`, `key`
`not_set`/`set`/`rejected`/`no_credit`, `problem`, `waiting`, `failed`, `not_queued`, `last_done`), `outlet` (`on`, `state`
`off`/`idle`/`waiting`, `waiting`, and the one note the page shows: `last` `{"at","result"}`, `problem`, `gap`) and `sync`, the four
times of the last clock sync, transcription session, delivery and pull (UTC, `null` for never). It holds no network name,
address, URL, token or key.

**The usage object** has `format`, `currency` (`USD`), `unit` (`micro`: millionths), `estimate` (`true`: it is an estimate), the
three `prices`, `months` (newest first, each with `month` `YYYY-MM`), `earlier`, `undated` and `total`. A row is `usage` (the counts
the service reported and the ones the device estimated, kept apart: `tx_s`, `tx_s_est`, `in`, `in_est`, `out`, `out_est`), `cost`
(`transcription`, `organising`, `total` in micro-USD, and `estimated`), `memos`, `recorded_s`, `tasks_created` and `tasks_done`.
Money is worked out when asked from the counts and the prices in force. The counts of memos and tasks come from what is on the device,
so a deleted memo or task leaves its month's counts; the money of a deleted memo stays.

On the board a page of 50 records answers in about 0.1 s and one memo with a 128 KiB transcript in about half a second, twice that over MCP, which writes the JSON twice (measured on the board, 2026-11-02).

### Writes

For a token of the **write** scope, `POST` with a JSON body (`Content-Type: application/json`, at most 8 KiB). A read token that
sends any of these is `403` `{"error":"forbidden"}` before its body is looked at; `PUT`, `PATCH` and `DELETE` are not used.

| Route | What it does |
|-------|--------------|
| `POST /api/v1/tasks` | make a task: `{"fields":{"title":"…",…}}` |
| `POST /api/v1/tasks/{id}` | change fields: `{"fields":{…},"seen":"<changed>"}` |
| `POST /api/v1/tasks/{id}/done`, `/reopen`, `/delete` | `{"seen":"<changed>"}` |
| `POST /api/v1/events`, `/events/{id}`, `/events/{id}/delete` | the same for an event |
| `POST /api/v1/projects` | `{"op":"create"\|"rename"\|"archive"\|"merge"\|"delete"\|"add_alias"\|"remove_alias"\|"set_parent","project":"<name>",…}` (`create` takes `name`, `rename` and `merge` take `to`/`into`) |
| `POST /api/v1/tags` | `{"op":"rename"\|"merge"\|"delete","tag":"<name>","to":"<name>"}` |
| `POST /api/v1/questions/{id}/yes`, `/pick` (`{"n":1}`), `/drop` | answer a waiting question |
| `POST /api/v1/memos/{id}/process-again`, `/delete` | queue a memo's missing step again, or delete it with its recording (a memo that made tasks or events is refused, `has_items`) |

A task's or an event's `fields` and `seen` are exactly those of the [pull's commands](#commands): the same names, limits and
date forms; the device's own rules decide (a project or tag a task names must exist). **`seen` is required** for a change, done,
reopen and delete: the item's `changed` as you read it; an item that changed since is `409` `{"error":"stale","current":{…}}` and
nothing changes. Projects and tags are named, not numbered, and their `seen` is optional (left out, the current stamp is used). The
answer is the item's record as the reads show it (after a delete or an action `{"format":1,"ok":true}`); a refusal of the device's rules
is `409` `{"error":"refused","reason":"…"}`, a body that is wrong `400` `{"error":"invalid","reason":"…"}`, an item that is not there `404`, a
device that cannot take it now `503`. A change made this way is a page change in the journal and the pull's events. The API sends no CORS
headers, so a web page cannot use a token. **A write token lets a program change and delete the tasks, events, projects, tags and memos
of the device**, over plain HTTP on the home network: keep a backup (`GET /api/v1/export`) and revoke the token when it is not needed.

## The MCP server

The same data is offered to agents as an MCP server on the same address, with the same token, limits and answer times. A read token gets
the nine read tools; a write token also gets the write tools below. A client that connects while the device sleeps finds nothing.

- **Endpoint:** `POST http://nota.local/mcp` with `Authorization: Bearer nota_…` and a JSON-RPC 2.0 body. The server is stateless:
  no session, no event stream (`GET` and `DELETE` are `405`). A request with an `Origin` header that is not the device itself is
  `403` (a page on another site cannot use it); a client without one passes.
- **Versions:** `2026-07-28` (the stateless protocol: `MCP-Protocol-Version`, `Mcp-Method` and `Mcp-Name` headers that must agree
  with the body, `_meta` with the version and `clientCapabilities`, `server/discover`, `ttlMs` and `cacheScope` on lists;
  `initialize` and `ping` do not exist and answer `-32601`) and `2025-11-25` (no version header, or that value: `initialize`
  without a session id, `ping`, notifications answered `202`). Any other version is `400` with `-32022` and the supported list.
  The details of the newer version were written from its changelog and third-party descriptions and have been exercised only
  against a script, not a real client.
- **Tools** (all read-only; every result is both `structuredContent` and a text copy): `get_status`; `list_memos` (`page`,
  `from`, `to`, `tag`, `project`, `text`); `get_memo` (`id`), which returns what `GET /api/v1/memos/{id}` returns, with the whole
  transcript; `get_transcript` (`id`), which returns `{"format":1,"id":7,"text":"…"}` (`text` is `null` before there is a
  transcript); `list_tasks` (`state`, `project`, `tag`, `page`); `list_events` (`from`, `to`, `page`); `list_projects`;
  `list_tags`; `list_questions`. They return the same JSON as the API's routes, and fail the same way (a tool error with
  `bad_request`, `not_found`, `unavailable` or `read_failed`).
- **Write tools** (a write token only; a read token does not see them and a call is an error result, nothing changes; the deleting and
  merging ones are marked destructive, so a client can ask first): `create_task`, `update_task` (`id`, `seen`, `fields`),
  `set_task_done` (`id`, `seen`, `done`), `delete_task` (`id`, `seen`), `create_event`, `update_event`, `delete_event`,
  `edit_project` and `edit_tag` (the body of `POST /api/v1/projects` and `/tags`), `answer_question` (`id`, `action` `yes`, `pick`
  or `drop`, `n`) and `memo_action` (`id`, `action` `process_again` or `delete`). They answer as the REST writes do.

## Calendar files

Two page routes (not API routes: they need a browser's login when a page password is set, and an API token does not open them):

- `GET /e/{id}.ics`: one iCalendar file for one event, from **Download .ics** on the event's edit card. The `UID` is
  `<created hex>-e<id>@<host>`, `DTSTAMP` the event's last change. A timed event is told in **its own zone**, else the device's, else
  UTC, with a `VTIMEZONE` built from the zone's rule; events have no series, so **no `RRULE`**; reminders become `VALARM`s; text is
  escaped and lines are folded at 75 octets. An undated event has no file (`404`).
- `GET /calendar.ics?week=YYYY-Www` or `?month=YYYY-MM`: every dated event of that Monday-to-Sunday week or of that month in one
  file, one `VTIMEZONE` per zone used. A bad or missing span is `400`; a span with no dated event has no file (`404`).

## The data file, the archive and the restore

### Export

On the page, **Settings › Data and costs**: **Export data** downloads the **data file**, `NOTA <date>.json` (`NOTA.json` while the clock is
not set), also at `GET /api/v1/export` with a token. It is `application/json`, written in pieces, with these keys in this order:

| Key | Holds |
|-----|-------|
| `format`, `kind` | the format version and `"nota-data"` |
| `device` | the device's name: a merge knows a file from the same device by it |
| `exported` | when (UTC), or `null` without a clock |
| `settings` | the zone, volume, hold and sleep times, display and button settings, defaults, reminders, saver, draw mode, `transcribe`, `organise`, the outlet's choices (`kinds`, `transcripts`, `audio`, `pull`), the prices and the `vocab` list (the user's own words for the transcription, an array of strings; an import without it leaves the list alone) |
| `connections` | the calendar and the task connection (`{"calendar":…,"tasks":…}`, `null` for none): `kind` (`caldav`, `microsoft`, `google`), `url` (CalDAV only, **without any user info**), `user`, `label`, `tenant`, `remind`, `same_account`. **Never a password, a token or a client secret**; an import reads none of it (it never connects the device) |
| `agenda` | `tasks`, `events` (the same records as above, with series, reminders, `ref` and `links`), `projects` (`name`, `description`, `archived`, and when it has them `aliases` and `parent`; no `Inbox`), `tags` and the waiting `questions` |
| `memos` | every memo oldest first, with the organised ones' result and the **whole** transcript in `text` |
| `usage` | the months of usage as the device keeps them, and `older` |

**No secret is in it, and not the outlet's address**: no Wi-Fi password or network name, no transcription key, no outlet token or
URL (a webhook's path is a secret), no page password, no API token, no calendar or task connection's password, token or client secret. After a restore the user enters those again. The file is the
user's data in plain text, though: keep it as you would the card. A sample is [`examples/data.sample.json`](examples/data.sample.json),
checked against [`schema/data.json`](schema/data.json).

**Export everything** (`GET /data/export.tar`, `NOTA <date>.tar`, `application/x-tar`) is a ustar archive of `DATA.JSON` (the
same file) and then `NOTA/R0000123.WAV` for every recording, in id order, under the card's own names. It holds no `.TXT` or `.TXS`
files: transcripts are only in `DATA.JSON`. The page names the size before the download starts (an estimate; the
`Content-Length` of the download is exact) and a browser shows a real progress bar. A memo that changes while the download runs
(a transcript arriving, a recording deleted) ends it with an error rather than a quietly damaged file: the user repeats it. The
download is about 570 KB/s on the board.

### Import

**Import data** on the same page takes a data file. The device reads the **whole file and checks it before it changes
anything**; a file it does not accept changes nothing, and the answer names the first fault. A file of a newer format version
is refused with a message. The steps:

1. `POST /data/import` with the file as the body: `Content-Type: application/json`, a `Content-Length` of 1 byte up to 8 MiB (the
   device parses it while it streams). The keys may come in any order. The answer is JSON `{"ok":true,"message":…,"tasks":n,"events":n,
   "projects":n,"tags":n,"questions":n,"next":"/data/import/preview"}`, or `{"ok":false,"message":…}` with `400` (unreadable or cut),
   `413`, `415`, `422` (refused) or `503` (the list is not ready). A file of a newer format whose agenda comes *before* its `format`
   key and has another shape reads as damaged, not as newer. An upload without a login is read in full before the login redirect.
2. `GET /data/import/preview` shows what would happen: the counts **added**, **updated** and **left out**, the left-out titles, the
   waiting questions a restore cannot bring, a link to **download the current data first**, and the box *Also take the settings from
   the file*, ticked only for a restore. The plan is held for 5 minutes (`K_IMP_HOLD`), one at a time: a new upload replaces it.
3. `POST /data/import/apply` (`plan`, and `settings=1` if ticked) applies it as **one step**: after a power loss either the old or
   the imported agenda exists. `409 The list changed. Preview again.` if the device's list moved since the preview. The answer
   page asks for the transcription key, the outlet's token and the Wi-Fi passwords again.

The device writes the events of every item an import added or changed to the outbox (source `page`).

**Restore or merge.** Onto an **empty** agenda (no task, event, user project, tag or question) the import is a **restore**: every
item comes back with the id it had, the counters follow, and the settings are taken. Onto a used agenda it is a **merge**, and the
settings only if the user ticks the box:

- *Match.* When the file comes **from this device** (its `device` equals this device's name), an item is matched by `id`; otherwise
  by its external `ref`. Another device's ids are never compared. A reference that two items of the list carry matches nothing.
  Of a matched pair the file wins only with a strictly later `changed`; a tie keeps the device's. An update keeps the device's id,
  `created`, `source` and series.
- *Duplicates.* An unmatched task is left out when the list has a task with the same title (ignoring case, accents and runs of spaces) and
  the same due date that is **open**, or that is done when the file's is done. So merging the same file twice adds no task without
  a reference. **Events have no such key**: events without a `ref` are added again by a second merge.
- *Names.* Projects and tags are matched by name and added when missing; nothing is ever deleted by a merge. A project the
  list answers to already, by its name or by one of its other names, is the list's own, and what the file says of it
  (`aliases`, `parent`) is not applied. A **new** project keeps its `aliases` and its `parent`: the **check**
  refuses a file whose `aliases` are more than five, empty, repeated, `Inbox`, another project's name or other name, or whose
  `parent` is not the name of a top-level project of the same file (not itself, not `Inbox`, not a sub-project; one level), and names the project;
  the **merge** then leaves out of a new project an alias that the list's projects answer to already, and puts a project at the top level
  when its parent is a project of the list that is a sub-project there (no report line for either). A restore keeps all of them.
- *Series* are merged whole or not at all: a series with no match is added whole under a new series id; instances matched to one
  series of the list join it; matches in two series, or too many instances, leave the whole series out.
- *Memo links.* A task's `source` `memo` link stays only when the file is this device's own and that recording is on the card;
  otherwise the item becomes `source deleted`. Memos themselves are never imported.
- *Links and connections.* A file brings no link and takes none away: the `links` of its records and its `connections` are read
  by the check and ignored, an item added by an import has no link, and an item it replaces keeps the link it had (so the next
  sync does not take it for a new item). A restore relinks the items at the next first read of a connection.
- *Questions.* A merge adds none. A restore brings back those whose memo is on the card and that the file can rebuild (reminder,
  done, reopen and delete questions); reschedule and series questions are left out and counted.

### Restoring memos from a card

Memos, transcripts and recordings are **not imported over the page**. To put the recordings back: unpack the archive on a
computer, switch the device off, put its card in a card reader and copy the files from the `NOTA` folder of the archive into the
`NOTA` folder on the card. A recording with the same number on the card is replaced. The transcripts and results stay in
`DATA.JSON` for you to keep; the device does not read them back. Put the recordings back **before** you import `DATA.JSON`, so
that the tasks of a restore keep their link to the memos they came from (this works for a file from the same device).

## Limits

Numbers the text above refers to (a host test checks this table against the code).

| Parameter | Value |
|-----------|-------|
| `P_OUT_MAX` | 2000 events or 4 MiB |
| `P_OUT_BATCH` | 20 events or 64 KiB |
| `P_OUT_TIMEOUT` | 20 s |
| `P_OUT_TRIES` | 3 |
| `P_OUT_AUDIO_MAX` | 30 minutes |
| `P_OUT_TEXT_MAX` | 128 KiB |
| `P_PULL_MAX` | 50 commands |
| `P_EXT_REF_MAX` | 128 bytes |
| `P_API_PAGE` | 50 items |
| `P_API_TOKENS` | 3 tokens |
| `P_AUTH_MIN` | 8 characters |
| `P_AUTH_TRIES` | 5 |
| `P_AUTH_LOCK` | 5 minutes |
| `K_OUT_URL_MAX` | 512 bytes |
| `K_OUT_TOKEN_MAX` | 256 characters |
| `K_OUT_BODY_MAX` | 320 KiB |
| `K_OUT_ANSWER_MAX` | 64 KiB |
| `K_OUT_WEB_DELAY` | 10 s |
| `K_IMP_MAX` | 8 MiB |
| `K_IMP_HOLD` | 5 minutes |

## Versions and the addition rule

`K_OUT_FORMAT` is **1**. It is the version of the events, the gap record, the command batch and results, the API's records and
the data file. Within one version the format only **grows**:

- a new **optional key**, a new **value** of an enumeration (an `op`, an outcome, a class) and a new **event kind** (behind its
  own switch) are additions and do not change the version;
- a **removal**, a change of a type or of what a key means, or a key that stops being there, is a **new version**. The device
  then writes the new number in every request (`format` and `X-Nota-Format`) and in every file, and a receiver that wants
  the old one is told by the number.

Added within version 1 so far: `connector` as a `source`, `links` in a task and an event record and `connections` in the data file (a receiver that ignores keys it does not know and treats an unknown `source` as "not for me" never notices; a firmware
older than this reads a data file that has them as if the keys were not there), and `project_parent` in a task record (the name of the project's parent, absent for a
project of the top level and `Inbox`; it reaches the outlet's `task.changed` `data`, the API's and MCP's task lists and the data
file), and `aliases` and `parent` (a project's name) in the data file's `projects` and in the API's project list (`aliases` always, `parent` only for a sub-project). A file or an event without
them is today's, and reads as no aliases and no parents. A firmware older than this addition imports a data file with `aliases` and `parent` as
if the keys were not there (the projects come in flat, with their own names only); the other side reads the same way: an n8n workflow written
before them never looks at the keys.

So a receiver must ignore a key it does not know, treat an unknown `kind` or `op` as "not for me", and check `format` before it
trusts the shape. The other direction is held tight: the device reads a command batch or a data file with a `format` above its own
as unreadable (an outlet problem for a batch, a refusal for an import), and a missing `format` in a pull answer reads as the current one.

The rule is enforced by tests, not by good will: `compat` fails the build when a schema file loses a key, a value or a type unless
`K_OUT_FORMAT` was raised.

## Security

- **The device's page is plain HTTP.** It is served on your home network (or on the device's own hotspot) without TLS, so
  the page password, the session cookie and the API tokens cross the network **unencrypted**. Anyone who can read the
  network's traffic can read them.
- **What the page password protects:** the page and the device API against other people on the home network who do not
  listen to its traffic. A browser sees only the login form until the password is entered; an API request needs a token,
  and a token can be made only while a password is set. After five wrong passwords in a row the login waits five minutes
  (for every browser); wrong tokens count the same way for the API.
- **What it does not protect against:** someone who reads the network's traffic (see above), and someone who has the
  device in hand: *Settings › RESET › PAGE PASSWORD* on the device clears the password and every API token.
- **Where secrets live:** the password only as a salted hash, the API tokens only as hashes, the outlet token (the bearer
  token the device sends to your n8n) as it is, all of them in the device's encrypted settings. None is
  logged, shown again, or put in an export. A new API token is shown once, when it is made.
- **Changing the password logs every browser out,** the one that changed it too. Removing the password also revokes every
  API token. A revoked token is refused from its next request.
- **The outlet is different:** the device sends to *your* URL over HTTPS with a public certificate checked; the token it
  sends there is the outlet token, not an API token.

More that a builder should know:

- **A read token only reads; a write token can also change the agenda** (tasks, events, projects, tags, waiting questions, and
  process or delete memos). Settings, the data import, the password, keys, the other tokens, the outlet and updates are out of
  reach of every token. n8n's pull is separate: a command is limited to tasks and events (it can never touch a memo, a recording,
  a setting, the outlet, the password or a token).
- **They answer only on the home network,** never on the hotspot, and only while web mode runs. The MCP endpoint refuses a browser
  request from another origin.
- **A leaked token** can read everything the API shows (memos with their transcripts and audio, tasks, events). Revoke it on
  the page and make a new one there. Tokens start with `nota_` so a leak is recognisable.
- **The outlet token and the URL** go only to the URL the user saved, over TLS that must verify; they are never in the log, the
  status, an export or an API answer. The outbox, the events and the audio hold the user's own content and are sent to that
  URL and nowhere else.
- **The export holds your data** (every memo's transcript, every task) in plain text and no secret; treat the file like the card.
- **The device logs states, counts, ids, classes and times**, never the URL's path or query, a token, or any event content.

## Kept honest by host tests

`crates/core/src/outlet/tests/schema.rs` holds the field table the schemas are generated from. The tests in
`crates/core/src/outlet/tests/` fail when a schema file is not what the table generates, when the table takes
something away from the published files without raising `K_OUT_FORMAT`, when an example does not fit its schema (or
does not read back through the wire types), and when the encoder writes something a schema does not allow. Never edit
a schema file by hand: change the table, run `UPDATE_SCHEMAS=1 cargo test -p nota-core outlet::`, then run the tests
again, and review the diff of `schema/`.

`crates/core/tests/outlet_readme.rs` reads this file: every relative link and every `schema/` or `examples/` file it names
must exist, every `json` block must be the content of a file in `examples/` (which is the one the schema tests check), every
schema file is named, the format version in the first section is `K_OUT_FORMAT`, and the Limits table equals `params.rs`.
The device API, the data file and the import are covered by the tests of `nota-web` and `nota-core` and by runs on the board.
