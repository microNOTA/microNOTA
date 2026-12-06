# The receiver workflow (`receiver.json`)

The front door for everything the microNOTA device sends to your own n8n. It

* checks the bearer token (n8n's Header Auth on the Webhook node),
* answers the device in time: `200 {"format":1}`, or, to a request that asked for commands, the oldest queued batch,
* records the results of the commands the device applied,
* drops event ids it has seen before, ignores the events the device made because of a command (`source` `outlet`), and
* hands the other events to your sub-flows: the notes, messages and Vikunja workflows, or your own.

Read [`docs/outlet/README.md`](../../docs/outlet/README.md) for the format; this guide is about the workflow.

**Read this first: it was not run in n8n.** n8n is not installed where this was written. The nodes follow n8n's published
source (the `n8n-io/n8n` repository at `master`, package version **2.47.0**, read on 2026-11-03: `Webhook` v2,
`Code` v2, `If` v2, `Filter` v2, `Remove Duplicates` v2, `Data Table` v1, `Respond to Webhook` v1, `Execute Workflow` v1.2,
`Sticky Note` v1) and its documentation (`docs.n8n.io`, the Remove Duplicates, Data Table and Row operations pages). Parameter
names were copied from that source, none was guessed. What was done instead of a live run is under
[What was tried](#what-was-tried). The first import into a real n8n is still to come; until it has passed, treat a wrong
parameter or a node your n8n does not know as likely, and tell the project. n8n's own import says which node it cannot open.
The minimum version is not tested; Remove Duplicates v2 needs n8n 1.64.0 or later (its documentation), and the Data Table node
did not exist before August 2025 (the commit history of the node).

## What you need

* An n8n you run yourself, reachable from the internet over **HTTPS with a certificate from a public authority** (the device
  checks the certificate and accepts no private one; a redirect is a wrong URL).
* The **Data Tables** feature (a project's *Data tables* tab).
* A **token**: any text of up to 256 printable characters without a space. Make a long one: `openssl rand -hex 24`.

## Set it up

1. **Import.** *Workflows → Import from file* → `receiver.json`. (Do not activate it yet.)
2. **Credential.** Create a credential of the type **Header Auth**: name **`Authorization`**, value **`Bearer `** followed by
   your token (`Bearer 3f9a…`; one space). Name the credential what you like. Open the **Webhook** node and choose it. This is
   the only place the token is stored in n8n; it is never in the workflow file.
3. **Path.** Open the **Webhook** node and replace the **Path** (`microNOTA-REPLACE-WITH-A-LONG-RANDOM-STRING`) with a long
   random string. The path is part of the address and is a secret too: the device never logs it, and the export of the device
   leaves the address out.
4. **Data tables.** In the project's *Data tables* tab create two tables. Every column is of type **string**; the names are
   exact (or change them in the Data Table nodes):

   | Table | Columns |
   |-------|---------|
   | `nota_commands` | `batch`, `items`, `state` |
   | `nota_results` | `cmd`, `batch`, `outcome`, `reason`, `sent` |

5. **Sub-flows.** The three **Run …** nodes (*Run notes*, *Run messages*, *Run vikunja*) are shipped **disabled**. For each
   workflow you import ([`notes.md`](notes.md), [`messages.md`](messages.md), [`vikunja.md`](vikunja.md) when they exist):
   open its **Run …** node, pick that workflow in *Workflow*, and enable the node. A Run node you leave disabled passes the
   events on to nothing; the device is answered all the same.
6. **Activate** the workflow. Its **production URL** is `https://<your n8n>/webhook/<your path>` (the *test* URL
   `…/webhook-test/…` works only while you listen for a test event in the editor; do not put that on the device).
7. **On the device's page,** *Settings → Outlet*: the URL, the token (the same text as in step 2), then **Send test**. It
   passes when the page shows *delivered*. An outlet problem names why: `token` (the Header Auth credential or the token),
   `not-found` (the path, or the workflow is not active), `certificate`, `too-large` (see [Limits](#limits-and-things-to-know)).

## What it does

```text
Webhook (token) ─ Read request ─┬─ Command results to rows ─ Record result            (upsert nota_results by cmd)
                                └─ Asks for commands? ─yes─ Mark finished batch ─ Next queued batch ─┐
                                                        no ───────────────────────────────────────────┤
                                       Build the answer ─ Too many commands? ─yes─ Keep the first 50 ─ Queue the rest ─┐
                                                          no ──────────────────────────────────────────────────────────┤
                                                                          Respond  (the device has its answer here)  ◄──┘
   Respond ─ Events to hand over ─ Not an echo ─ Drop repeated ids ─┬─ Kinds for notes ─ Run notes
                                                                    ├─ Kinds for messages ─ Run messages
                                                                    └─ Kinds for vikunja ─ Run vikunja
```

Left of **Respond** decides the answer; the device waits 20 seconds at most (its request timeout), and the left half is three table
operations. Right of it the sub-flows run **after** the device has been answered, as the format guide advises ("respond first
and work after"). A sub-flow that fails therefore never makes the device send the same events again; look in *Executions*.

* **Read request** accepts the JSON body of a delivery, a pull or a test, and the multipart body of an audio request (it only
  acknowledges that: the recording is not stored; add a branch on the Webhook's binary data if you want it). A body that does
  not read gets the plain answer.
* **Records of the results.** A delivery may start with a `command.result` record (it has no event `id`). **Command results to
  rows** turns it into one row per command (`cmd` is `<batch>/<index>`, `outcome`, `reason` is the refusal's `class`), and
  **Record result** upserts on `cmd`, so a repeated record (a lost answer) adds no row.
* **The pull responder.** A request asks for commands when its `pull` is not `null`; only then are commands sent
  (the device ignores them in any other answer). `pull.after` is the id of the last batch the device *finished*.
  **Mark finished batch** sets the row with that `batch` to `done`; **Next queued batch** reads the oldest row with state
  `queued`. A batch the device has is therefore never sent again, a batch it has not finished (the answer was lost, the power
  was cut) is sent again, and the device resumes it without applying anything twice. An empty queue gives `{"format":1}`.
* **Batches of at most 50 commands.** The device applies at most 50 commands of a batch and, for a longer one,
  does not mark it finished, so n8n would send it for ever. **Build the answer** therefore sends the first 50 and the
  workflow rewrites the row to those 50 and queues the rest as a new batch (`<batch>+`, then `<batch>++`, …).
* **Not an echo.** A change the device makes because of a command is reported with `source` `outlet`
  ([the format guide](../../docs/outlet/README.md#events)). That filter drops such events, so no sub-flow can answer a
  command with a command. The results of the commands are recorded separately (above).
* **Drop repeated ids** is **Remove Duplicates**, *Remove Items Processed in Previous Executions*, *Value Is New*, on
  `{{ $json.id }}`, scope *Node*, history 20 000. An event is delivered at least once with the same id on every repeat;
  this is the whole rule.
* **Kinds for …** filters hand each sub-flow only the kinds it takes (below); **Run …** calls it once per request, with those
  events in the order the device sent them.

## Queue commands for the device

Insert a row into `nota_commands` (from a workflow, or by hand in the Data tables tab):

| Column | Value |
|--------|-------|
| `batch` | an id of yours, unique, any text (`b-001`) |
| `items` | the commands as JSON text: the `items` array of [the pull answer](../../docs/outlet/README.md#the-answer) |
| `state` | `queued` |

The device takes it at its next sync session or in web mode (nothing wakes it). Its result comes back in the next delivery and
lands in `nota_results`; the row turns `done` at the pull after that. The sub-flows that queue commands (Vikunja) do exactly this.

## For the sub-flows (notes, messages, Vikunja, yours)

A sub-flow is a workflow whose trigger is **When Executed by Another Workflow** with *Input data mode* **Accept all data**.

* **What it receives.** One item per event: `$json` is the event exactly as the device wrote it (`id`, `kind`, `format`, `at`,
  `zone`, `local`, `device`, `source`, `command` and `op` where they apply, and the item in `data`; see
  [the examples](../../docs/outlet/examples/)). Only events whose `kind` it takes, never one with `source` `outlet`, never an id
  seen before, in the order sent, in one call per request. Nothing else is added.
* **Which kinds.** These are set in the receiver's **Kinds for …** filters; change them there.

  | Sub-flow | File | Takes |
  |----------|------|-------|
  | notes | `notes.json` | `memo.organised`, `memo.deleted` |
  | messages | `messages.json` | `memo.organised`, `task.changed`, `event.changed` |
  | vikunja | `vikunja.json` | `task.changed` |

* **Key on the item, not on the event.** *Send existing data* sends a memo or item again under **new** event ids, so the
  receiver cannot tell it from a new event; a sub-flow that must not do the same work twice keys on `data.id` (with
  `data.file` for a memo) and writes by overwriting.
* **A memo without text.** `memo.organised` arrives without `data.text` when the transcript was cut, switched off, or removed
  from the card (`text_cut`, `text_len`); the whole text is on the device (its API).
* **Add your own.** Save the workflow as `tools/n8n/<name>.json` with a guide `<name>.md`, copy a **Kinds for …** filter and its
  **Run …** node in the receiver (the names must be `Kinds for <name>` and `Run <name>`), and list your kinds. The host test
  `crates/core/tests/n8n_workflows.rs` picks the file up by itself: valid JSON, no secret, a trigger that accepts all data, the
  two nodes in the receiver.

## Limits and things to know

* **Duplicate history.** The Remove Duplicates node keeps the last 20 000 ids and **refuses an input that would pass that
  size** ("the number of items to be processed exceeds the maximum history size"; read in n8n's source, not met in a run). The
  device sends tens of events a day, so that takes a long time, but when the node first warns that its history is more than
  half full, raise *History Size*, or empty it with a Remove Duplicates node set to *Clear Deduplication History* run by hand.
  Emptying it is safe while the device's outbox is empty (check **Settings → Outlet** on the page: nothing waiting); an event
  repeated in that moment would be handed on a second time.
* **Proxy and payload limits.** Events are small (a request is up to 320 KiB), but **audio is large** (about 1.9 MB a minute).
  Raise your reverse proxy's body limit (nginx: `client_max_body_size`, 1 MiB by default) and, for audio, n8n's
  `N8N_PAYLOAD_SIZE_MAX` before you turn on *send audio* on the device. A `413` is an outlet problem (`too-large`) that stops
  **every** outlet request, events too, until you fix it and press **Send test**.
* **Content in executions.** Every execution keeps the events it received, transcripts included, until n8n prunes it.
  *Settings → Save successful executions* (n8n's workflow settings) can be set to *do not save* once everything works.
* **The Webhook's own checks.** A missing or wrong token is refused by the Webhook node before the workflow runs; the
  device shows the outlet problem `token` for the `401`/`403`. The token is in the `Authorization` header only, never in the
  body, and n8n does not show that header in an execution.
* **Several devices.** Every event carries `device`, and the queue has no device column: with two devices the first one that
  pulls takes the batch. Use one receiver (path, token, tables) per device.
* **The gap record** (events the device dropped from a full outbox) is read and not kept; add a branch to **Read request**
  if you want to be told.

## What was tried

* `crates/core/tests/n8n_workflows.rs` (a host test, runs with `cargo test -p nota-core`): every `tools/n8n/*.json` is a valid
  n8n export with no secret (no key naming one, no token-looking text, only placeholder credential ids, a placeholder webhook
  path); the receiver has the bearer-token webhook, the dedupe on `{{ $json.id }}` across executions that no sub-flow can
  bypass, the echo filter, the answer before the sub-flows, the responder's queue rules and the batch limit equal to the
  device's `P_PULL_MAX`, and the results upsert on `cmd`.
* `tools/n8n/replay.mjs` (run by that test when `node` is installed, or by hand: `node tools/n8n/replay.mjs`): **not n8n**,
  a small interpreter of the seven node types the receiver uses, which runs the receiver's own Code nodes, filters, expressions,
  Data Table operations and dedupe on the requests and answers of `docs/outlet/examples/` (the same files the LAN fake
  `tools/fakeservice/outletfake.py` is tested with; its recorded request file is git-ignored and was not available). It plays
  an empty queue, a queued batch (asked twice, then finished), two batches in order, a request that did not ask, a batch of 120
  commands, a damaged queue row, a delivery with command results and the echo of a command (sent twice), every event kind
  against the three sub-flows, a test request and an audio request. The answers of the pull scenarios are read back in the
  host test through the device's own answer reader (`nota_core::outlet::answer::classify`). Deliberate breakages of the
  workflow (the echo filter reversed, the dedupe on another field, the finished batch never marked, the batch limit 60, the
  results inserted instead of upserted, the queue read newest first, the two answers of the “asks for commands?” question swapped) each fail it.
* What this does not show: that n8n accepts the file, that a parameter means to n8n what the source says, or that a real
  Data Table, Webhook or Remove Duplicates node behaves as the interpreter does.
