# The Vikunja workflow (`vikunja.json`)

Your device's tasks in [Vikunja](https://vikunja.io), and what you do to them there brought back. It
is a **COULD** workflow and a preview: a later Vikunja connector may replace it.

* **Device → Vikunja.** A task made or changed on the device (`task.changed`) is created or updated in Vikunja. The Vikunja id
  goes back to the device as the task's **external reference** `vk:<id>`, by a `set_ref` command.
* **Vikunja → device.** Every 10 minutes the workflow looks at the Vikunja tasks that changed lately. A task that you marked
  done, reopened, renamed, re-dated or re-prioritised in Vikunja and that the device has a reference for becomes a command
  (`done`, `reopen`, `change`) in the receiver's queue; the device takes it at its next sync session.

It is a sub-flow of [the receiver](receiver.md) (the first half) with a schedule of its own (the second half). Read
[`docs/outlet/README.md`](../../docs/outlet/README.md) for the events it reads and the commands it writes.

**Read this first: it was not run in n8n or against a Vikunja.** Neither was available where this was written. What was
followed instead:

* **n8n**, the `n8n-io/n8n` repository at `master` (package version **2.47.0**, read on 2026-11-03): `HTTP Request` (the
  parameter names of `V3/Description.ts`: `sendQuery`, `queryParameters`, `sendBody`, `contentType`, `specifyBody`, `jsonBody`,
  and `options.pagination` with `updateAParameterInEachRequest`, `paginationCompleteWhen: other`, `completeExpression`,
  `limitPagesFetched`, `maxRequests`; version 4.2 as in the other workflows), `Schedule Trigger` 1.2 (`rule.interval` with
  `field: minutes` and `minutesInterval`), and the receiver's `Execute Workflow Trigger` 1.1, `Code` 2, `If` 2 and `Data Table` 1.
* **Vikunja**, its published API description (`https://try.vikunja.io/api/v1/docs.json`, version `v2.7.1-139`, fetched
  2026-11-03) and source: the task fields, `GET /tasks` with `filter`, `sort_by`, `page` and `per_page`, `PUT /projects/{id}/tasks`,
  `POST /tasks/bulk` and `DELETE /tasks/{id}`; `pkg/models/tasks.go` for what an update does with a field it is not sent (see
  [Why the bulk route](#why-the-bulk-route)); and the route tables of the tags `v0.24.0`, `v1.0.0` and `v2.0.0`.
* **Why the HTTP Request node and not a Vikunja node.** n8n has no built-in Vikunja node. There is a *verified community node*
  (`n8n-nodes-vikunja`, by Vikunja's maintainer; its docs are at `vikunja.io/docs/n8n`), but it has to be installed first, it is
  not an `n8n-nodes-base` node (so it could not be checked the way the other nodes were) and its trigger is a webhook that
  Vikunja must be able to reach. The HTTP Request node with a Header Auth credential works on any n8n and needs only a token.

What was done instead of a live run is under [What was tried](#what-was-tried). The first real run is the owner's own and still to come; until it has passed, treat a wrong parameter as possible and tell the project.

## What you need

* The [receiver](receiver.md), set up and working (**Send test** on the device's page passes), with the pull on.
* **Vikunja 1.0.0 or later.** The workflow uses `GET /tasks` (called `/tasks/all` before 1.0.0) and `POST /tasks/bulk` with
  `fields` (it has had them since 1.0.0; checked in the route tables, not on a running Vikunja).
* An **API token** from Vikunja (*Settings → API Tokens*) that may read projects and read, create, update and delete tasks (tick
  the groups the page offers for projects and tasks; if it lists a separate group for the bulk update, tick that too). It lives
  in an n8n credential only, never in a file of this repository.
* The project that gets a task whose project Vikunja does not have: look at its number in the address bar (`…/projects/7/…`).

## Set it up

1. **Import** `vikunja.json` (*Workflows → Import from file*).
2. **Credential.** Create a credential of type **Header Auth** with *Name* `Authorization` and *Value* `Bearer ` followed by your
   token, and choose it in the three **HTTP Request** nodes (**Projects**, **Vikunja write**, **Changed in Vikunja**; they ship
   with the name *Vikunja API token for microNOTA* and a placeholder id).
3. **Data Table.** Create `nota_vikunja` with these columns, all of type *string*, and nothing else:
   `item`, `task`, `vk`, `state`, `changed`, `sig`, `zone`. (`nota_commands` is the receiver's; it exists.)
4. **Settings.** Open the **Settings** node and edit the first lines of its code:

   | Line | Meaning |
   |------|---------|
   | `base` | your Vikunja's API address with `/api/v1` and no slash at the end |
   | `default_project` | the number of the project for a task whose project Vikunja does not have |
   | `window` | how far back each poll looks for changed tasks: `12h`, `1d` (the default), `3d` |
   | `series` | `skip` (the default): the instances of a repeating series stay on the device; `all`: every one goes to Vikunja |
   | `on_delete` | `keep` (the default): a task deleted on the device stays in Vikunja; `delete`: it is deleted there too |

5. **Hook it to the receiver.** Open the receiver, its **Run vikunja** node: pick *microNOTA Vikunja* in *Workflow* and
   **enable** the node (it ships disabled).
6. **Activate** this workflow. The receiver calls it whatever its state, but the schedule only runs while it is active.
7. Say "remind me to call the plumber on Thursday" to the device and let it sync. The task appears in Vikunja within the sync
   session; at the **next** sync the device shows `vk:<id>` on the task's page card. Tick it in Vikunja: the next sync after the
   next poll marks it done on the device.

## Device → Vikunja

The receiver hands over `task.changed` events (never the echo of a command, never an id seen before). All events of one request
are planned together, one task at a time, from **the last event of that task**, because every event carries the task in full.

| The task | Vikunja |
|----------|---------|
| is new (no row, no reference), open | **created** in the project of the same name (case ignored; an archived or unknown project, or none, gets `default_project`), with title, description, priority and due date. A `set_ref` for the device's task id, `vk:<new id>`, is queued. The task is a `pending` row |
| is done or deleted and Vikunja never had it | nothing: not worth a copy |
| has a row, or a `vk:` reference | **updated** (title, description, done, priority, due date, and the project when Vikunja has one of that name). The row becomes `linked` once an event carries the reference |
| has no reference but a `linked` row | updated, and the `set_ref` is queued again (the device lost the reference) |
| is deleted | with `keep`: left in Vikunja and forgotten (`gone`); with `delete`: deleted there too |
| carries a reference that is not `vk:<digits>` | not ours: left alone |
| is an instance of a repeating series | left alone, unless `series` is `all` |
| is gone in Vikunja (a 404) | the row turns `gone` and the task is left alone |

How the fields travel:

* **Due date.** The device's date and time in the zone they were meant in become an instant (`Intl`, the same zone data as
  Node). **A whole-day due date is written as noon** in that zone, so a Vikunja in another zone shows the same day. In the
  other direction a due time of exactly 12:00 in the device's zone goes back as a whole day.
* **Description.** Plain text on the device, HTML in Vikunja: each line becomes `<p>…</p>` with `&`, `<`, `>` escaped. It goes
  **one way**: an edit of the description in Vikunja is not brought back.
* **Priority.** The same scale on both sides (0 unset, 1 low … 5 do now).
* **Tags, reminders, people** are not synced.

### Why the bulk route

Vikunja's plain update (`POST /tasks/{id}`) **clears** the done flag, the priority, the description and the due date when the
body does not have them (read in `updateSingleTask`), and a workflow cannot send every field a task has. `POST /tasks/bulk` with
`fields` changes only the fields it names, so a task's other fields (percent done, colour, repeat) stay as you set them. It is
a request of one task (`task_ids` with a single number).

## Vikunja → device

Every 10 minutes (the **Every 10 minutes** node; change it there), the workflow asks Vikunja for the tasks changed in the
last `window` (`updated > now-1d`, by id, 50 a page, at most 20 pages) and compares each with its row. It looks only at the
rows that are `linked`: **tasks that Vikunja has and the device does not know are never imported.** The row holds `sig`, the
title, done flag, due date and priority **as the workflow last wrote or read them**; a task whose four values still equal it
(which is what a task the workflow wrote itself looks like when it comes back) changes nothing. Otherwise:

| Changed in Vikunja | Command |
|--------------------|---------|
| title, due date or priority | one `change` with only the fields that differ; a due date in the device's wall clock (`{"date"}` for noon, `{"date","time"}` otherwise), no date as `null`, priority held to 0 to 5 |
| done | `done`, or `reopen` when it was done |

The commands go to the receiver's queue (`nota_commands`, `state` `queued`) in batches of at most 50, the device's
batch limit, and the receiver's pull responder gives them to the device. Their results come back into `nota_results`.

### `seen`, and the loops

`seen` makes the device **refuse a command as stale** when the task changed on the device after the time you give (README,
[Commands](../../docs/outlet/README.md#commands)); the device's version then wins and is sent again as a `snapshot`, which this
workflow writes to Vikunja. Here:

* `seen` is the `changed` stamp of the last **device** event for the task, kept in the row. So a change that you make in
  Vikunja loses to a change that you made on the device and that was not delivered yet.
* Only the **first** command of a task carries it: once it is applied the device's stamp has moved, and a second `seen` would be
  refused. After queuing, the row's `changed` is empty (unknown) until the next device event of the task; a command made then
  goes without `seen` and is applied over whatever is there. That is a window in which a device change that has not been
  delivered yet is overwritten, and it ends with the first delivery.
* A task with a command **still waiting** in a queued batch is skipped at the poll (it is re-read at the next one), so a second
  command never goes out beside the first.
* **No loop.** The device's report of a command has `source` `outlet` and the receiver drops it before this workflow
  (this workflow refuses it again). What the workflow writes to Vikunja changes the task there, so the next poll sees it:
  that is why `sig` is taken from what was **sent**, and a change that equals it sends nothing.

## Limits and things to know

* **At least once, not exactly once.** A command is queued and the row's `sig` is updated; if the device refuses it (`stale`,
  `invalid`, `unknown`) nothing queues it again. See `nota_results`. A refused-as-stale command is the device winning, and its
  snapshot overwrites the Vikunja side.
* **A deleted Vikunja task is not noticed** by the poll (Vikunja lists no deleted tasks). The device's task stays; the next
  device event of it finds the 404 and the row turns `gone`.
* **`pending` forever.** A new task stays `pending` until an event of the device carries its reference. If the `set_ref` was
  refused (the task was deleted on the device meanwhile) or the device is never synced, the row stays. Vikunja changes of a
  `pending` task are not brought back until it is `linked`. To make the workflow forget a task, delete its row from
  `nota_vikunja`; the next event creates a **second** task in Vikunja.
* **Two writes without a transaction.** The rows and the queue are two Data Table writes. If n8n stops between them a
  `set_ref` can be missing (the row stays `pending`) or a command can go out twice (the second finds the item as asked:
  `unchanged`).
* **Rows are keyed by the device's number and the task's creation time**, so the numbers a reset device starts again at do not
  meet old rows. A Vikunja task that you delete by hand and a device that still has the reference: see above.
* **Time zones.** `Intl` in the Code node must know the device's zone names (Node does; n8n's Code node sandbox was not
  checked). A zone it does not know stops the execution with an error rather than writing a wrong time.
* **One device.** The queue has no device column (see the receiver's guide).
* **Delay.** A change in Vikunja reaches the queue within 10 minutes and the device at its next session after that; a change on
  the device reaches Vikunja at the device's next session. Nothing here wakes the device.
* **Your token and address** are yours: the file has a placeholder address and only the name of a credential, and the host test
  refuses anything that looks like a token.

## What was tried

* `crates/core/tests/n8n_workflows.rs` (a host test): the checks for every workflow (a valid import, no secret, placeholder
  ids, a guide, a trigger that accepts all data, the receiver's `Kinds for vikunja` and `Run vikunja`), and for this one: two
  entries and no webhook, three HTTP Request nodes that all use a named Header Auth credential and take their address from the
  one Settings node, every command ending in the one node that cuts batches at 50 commands, the `set_ref` naming the device
  id, `seen` only on the first command, the update through the bulk route, one table of rows with its seven columns, the echo
  refused, and the two planners sharing the same comparison code.
* `tools/n8n/replay_vikunja.mjs` (`node tools/n8n/replay_vikunja.mjs`; **not n8n**, and the Vikunja in it is a fake of the
  routes above): runs this file's own Code nodes, expressions, tests, Data Table operations and paginated requests against the
  events of `docs/outlet/examples/` and a fake Vikunja. It shows, among others: a new task created with the right body and its
  `set_ref`; the same task sent again changing nothing; a project mapped by name; the bulk update leaving other fields alone;
  what the workflow wrote not coming back as a command; a done task and a change of title, due date and priority in Vikunja
  becoming the right commands with `seen` on the first only; a task with a waiting command left alone; a device change
  delivered later winning; 120 changed tasks cut into batches of 50, 50 and 20; Vikunja unreachable. The host test runs it, and
  reads every batch it queued through the device's own answer reader and command check (`nota_core::outlet::answer::classify`,
  `outlet::command::check`: none is refused).
* What this does not show: that n8n accepts the file or means by a parameter what its source says, that a Data Table or the
  HTTP Request node's pagination behaves as the interpreter does, that Vikunja answers as the fake does (the bulk route's
  answer, the filter `updated > now-1d`, the error item of a 404), or what the Vikunja or the device screens then show.
