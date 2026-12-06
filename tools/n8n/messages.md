# The messages workflow (`messages.json`)

A Telegram message for every memo the device organised and for every task or event you made by voice:
the title and the summary, nothing else. It is **send-only**: nothing in it listens to Telegram, the bot answers nobody, and the
transcript is never sent.

It is a sub-flow of [the receiver](receiver.md) and works only behind it. Read
[`docs/outlet/README.md`](../../docs/outlet/README.md) for the events it reads.

**Read this first: it was not run in n8n.** n8n and Telegram were not available where this was written. The nodes follow
n8n's published source (the `n8n-io/n8n` repository at `master`, package version **2.47.0**, read on 2026-11-03): `Telegram`
v1.2 (`Telegram.node.ts` and `GenericFunctions.ts`: the `sendMessage` parameters, and what `addAdditionalFields` does with
`parse_mode`, `appendAttribution` and the link preview), `Execute Workflow Trigger` v1.1 (`inputSource: passthrough`), `Filter`
v2, `Code` v2 and `Remove Duplicates` v2, as in the receiver's guide. What was done instead of a live run is under
[What was tried](#what-was-tried). The first real run is still to come; until it has passed, treat a wrong
parameter as possible and tell the project.

## What you need

* The [receiver](receiver.md), set up and working (**Send test** on the device's page passes).
* A **Telegram bot**: talk to `@BotFather`, `/newbot`, and keep the bot's token (it looks like `123456789:AA…`). It lives in an
  n8n credential only, never in a file of this repository.
* Your **chat id**: write one message to your bot first (a bot cannot start a chat with you), then ask `@get_id_bot` for your id
  (the Telegram node's own hint) or read it from the bot's `getUpdates`. A group's id is negative.

## Set it up

1. **Import** `messages.json` (*Workflows → Import from file*). It has no trigger of its own: the receiver calls it.
2. **Credential.** Open the **Send message** node, create a credential of type **Telegram API** (*Access Token*: your bot's
   token) and choose it.
3. **Chat ID.** In the same node replace `REPLACE-WITH-YOUR-CHAT-ID` with your chat id.
4. **Hook it to the receiver.** Open the receiver, its **Run messages** node: pick *microNOTA messages* in *Workflow* and
   **enable** the node (it ships disabled).
5. Make a memo on the device with something to organise ("remind me to call the plumber on Thursday") and let it sync. Within
   the sync session you get one message for the memo and one for the task.

The messages workflow does not have to be active for the receiver to call it (n8n runs a called workflow in any state; this
was not verified here: if your n8n refuses, activate it).

## What it sends

| Event (kind, op) | Message | Text |
|------------------|---------|------|
| `memo.organised` | one per organised memo | **bold** `Memo: <title>`, then the summary, one `•` line each |
| `task.changed`, `op` `created` | one per task made by voice | **bold** `Task: <title>`, `Due <date> <time>` when it has one, `Repeats` for a series, the description |
| `event.changed`, `op` `created` | one per event made by voice | **bold** `Event: <title>`, the start, `At <place>`, the notes |

```text
Memo: Plumber and invoice          (bold)
• Call the plumber
• Invoice is out
```

The rules, in the order the events meet them:

1. **The receiver's rules:** an event id seen before is dropped (a repeated delivery sends nothing again), and so is
   any event with `source` `outlet` (the device's own report of a command from n8n).
2. **`Voice only`** keeps `source` `voice`: the spoken organising. This is what makes *Send existing data* silent: it sends
   the memos with `source` `device` and the tasks and events as `snapshot`s, none of which is told, so switching it on does not
   flood your chat with old items. Changes from the page, the buttons or n8n are not told either.
3. **`Pick what to tell`** (the Code node) chooses and writes: every `memo.organised`; a `task.changed` or `event.changed`
   **only with `op` `created`**. A voice change that only edits, completes or deletes an item (`changed`, `done`, `reopened`,
   `deleted`, `undone`) says nothing. A memo that makes two tasks gives three messages: the memo and each task.
4. **`Once per item`** (Remove Duplicates, across executions) is the second guard, on the **item** and not the event: a memo is
   told once per `organised_at` (organised again, you get a new message; the same result sent again under a new event id,
   you do not), a task once per `id` and `created`, an event likewise. A **repeating task** is made as up to 100 instances at
   once (the device's repeat limit); it is told **once for the series**, with the first instance's date.
5. **`Send message`** (Telegram, `sendMessage`) sends the text in **HTML** parse mode and without n8n's “sent automatically
   with n8n” line. The node's default parse mode is the legacy Markdown, which rejects a title with an `_` or `*`; the Code node
   escapes `&`, `<` and `>` instead. The link preview is off. A message is cut at 4 000 characters (Telegram allows 4 096) and
   ends with `…`.

Change what is told in the first lines of the Code node: `const TELL = { memo: true, task: true, event: true };` and set a
kind to `false`. To get the memo's message only, set `task` and `event` to `false`.

## Limits and things to know

* **A failed message is not retried.** The dedupe node records an item before Telegram has it, and **Send message** is set to
  *continue on error*: one failed message (Telegram down, the bot blocked, a rate limit: Telegram allows about one message a
  second to one chat) never stops the next and never makes the device send again, but it is also lost. Look in *Executions*.
* **Telegram is not private to you.** A bot's messages are not end-to-end encrypted and Telegram keeps them. The title and
  summary of a memo can be personal; the transcript is never sent, and n8n keeps the events it received in its executions
  (see the receiver's guide).
* **Duplicate history.** The dedupe keeps the last 20 000 items and refuses an input past that; see the receiver's guide for
  what to do when n8n warns.
* **Chat id and bot token** are yours: the file has a placeholder for the id and only the name of a credential, and the host
  test refuses anything that looks like a token.

## What was tried

* `crates/core/tests/n8n_workflows.rs` (a host test): the same checks as for every workflow (valid import, no secret, placeholder
  ids, a guide, a trigger that accepts all data, the receiver's `Kinds for messages` and `Run messages`), and for this one: a
  single Telegram node doing `sendMessage` with a placeholder chat id, a credential by name, HTML, no attribution and
  *continue on error*; no trigger but the call from the receiver; nothing reaches it that did not pass the `source = voice`
  filter and the dedupe on the item key; tasks and events only on `op` `created`.
* `tools/n8n/replay.mjs` (`node tools/n8n/replay.mjs`; **not n8n**): runs this file's own Code node, filter and dedupe on the
  events of `docs/outlet/examples/` (changed field by field), alone and behind the receiver's own nodes, and records what the
  Telegram node would send. It shows: one message with the exact text for a memo, a task and an event made by voice; none for
  the same memo again under a new event id, for a memo organised again with the same result, for `device`, `page` and `outlet`
  sources, for a `snapshot`, `changed`, `done`, `reopened`, `deleted` or `undone`, or for a kind it does not take; one message
  for a series of three instances; titles with `&` and `<`; no empty line for an empty field; a 300-line summary and a
  6 000-character description cut under Telegram's limit without half a surrogate pair; and, through the receiver, one message
  per voice item and none when the request is sent again.
* What this does not show: that n8n accepts the file, that Telegram accepts the text (the replay checks the markup it uses,
  `<b>` and the three escapes, against Telegram's rules as documented), that the Telegram node behaves as the interpreter
  reads its source, or what a real chat shows.
