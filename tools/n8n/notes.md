# The notes workflow (`notes.json`)

Turns every memo the microNOTA device organises into a Markdown note on your own storage:

* **one file per memo**, numbered by the memo: front matter with the date and the tags, then the title, the summary and the
  transcript;
* **one collected file per project**, listing that project's memos with their summaries and a link to each note;
* stored in **OpenCloud (or any WebDAV server)** or in an **Obsidian vault folder**, whichever you set;
* a memo deleted on the device **marks** its note as deleted (the default) or **removes** it.

It is a sub-flow of [the receiver](receiver.md): the receiver answers the device and calls this workflow with the events
`memo.organised` and `memo.deleted`. Read [`docs/outlet/README.md`](../../docs/outlet/README.md) for the events; this guide is
about the workflow.

**Read this first: it was not run in n8n.** n8n is not installed where this was written. The nodes follow n8n's published source
(the `n8n-io/n8n` repository at `master`, read on 2026-11-03, the version of the receiver's guide: `Execute Workflow Trigger`
v1.1, `Code` v2, `Filter` v2, `If` v2, `Data Table` v1, `Convert to File` v1.1, `Read/Write Files from Disk` v1.1,
`HTTP Request` v4.2, `Sticky Note` v1) and OpenCloud's WebDAV documentation (`docs.opencloud.eu`, *WebDAV*). Parameter names were
copied from that source, none was guessed. What was done instead of a live run is under [What was tried](#what-was-tried). The
first import into a real n8n is still to come; until it has passed, treat a wrong parameter or a node your n8n does not know
as likely, and tell the project.

## What you need

* The [receiver](receiver.md), set up and active, with its **Data Tables** feature.
* **One more Data Table**, `nota_notes`, with these columns (all of type **string**; the names are exact):

  | Table | Columns |
  |-------|---------|
  | `nota_notes` | `memo`, `state`, `title`, `projects`, `summary`, `date`, `sort`, `note`, `seen` |

  It is this workflow's memory: one row per memo (its number, `kept` or `deleted`, the title, the project names and the
  summary as JSON text, the local date, the recording's moment, the whole note and when it was last seen). The project files
  are rebuilt from it, so nothing is ever read back from your storage.
* **Either** a WebDAV space **or** a vault folder that n8n can write to (below).

## Set it up

1. **Import.** *Workflows → Import from file* → `notes.json`. (Do not activate it: a sub-flow is called by the receiver.)
2. **Data table.** Create `nota_notes` as above.
3. **Settings.** Open the **Settings** node (a Code node; edit the text) and change:

   | Value | Meaning |
   |-------|---------|
   | `target` | `'webdav'` (OpenCloud, Nextcloud, any WebDAV server) or `'obsidian'` (a vault folder on the n8n machine). |
   | `webdav_base` | WebDAV only: the address of the space or folder, ending in a slash (below). |
   | `vault_folder` | Obsidian only: the vault's folder **as n8n sees it** (below). |
   | `folder` | The folder inside the space or vault that holds the notes: `microNOTA`, or a path such as `Notes/microNOTA`. |
   | `on_delete` | `'mark'` (the default) or `'delete'` (WebDAV only). See [A deleted memo](#a-deleted-memo). |

4. **Folders.** Create `<folder>/Notes` and `<folder>/Projects` in the space or the vault by hand, once. A WebDAV `PUT` into
   a folder that does not exist fails; the workflow does not make folders.
5. **WebDAV: the credential.** Create a credential of the type **Basic Auth** (user name and an app password, below) and choose it
   in both the **Put file** and the **Delete file** node. The credential is the only place the password is stored; it is
   never in the workflow file. (With `obsidian` these two nodes are never reached.)
6. **Hook it up.** In the receiver, open **Run notes**, choose this workflow in *Workflow* and enable the node
   ([the receiver's guide](receiver.md#set-it-up), step 5).

### OpenCloud (WebDAV)

* **Address.** In OpenCloud's *Account settings* turn on *Show WebDAV info in details view*, then open the space or folder's
  info panel and copy its WebDAV address, such as
  `https://cloud.example.com/remote.php/dav/spaces/<space id>/`. Put it in `webdav_base`; the id contains a `$`, which must be
  written `%24` (the workflow encodes the folder and file names it adds, not this address). A shorter address without a `$`,
  `https://cloud.example.com/remote.php/dav/files/<user name>/`, is reported to work for the personal space (an issue in
  `opencloud-eu/web`, #1795); it was not tried.
* **Password.** OpenCloud wants an **app token** as the WebDAV password, created in your account's settings (its *WebDAV*
  documentation page says how); the user name is the one your account shows. A plain password works only if the administrator
  turned on basic authentication (`PROXY_ENABLE_BASIC_AUTH`), which OpenCloud does not recommend.
* Any other WebDAV server works the same way (the requests are a plain `PUT` and `DELETE`).

### Obsidian

n8n writes the files into the vault's folder with its *Read/Write Files from Disk* node, so the vault must be **on the machine
where n8n runs**, and n8n must be allowed to write there:

* n8n lets that node reach only `~/.n8n-files` by default (`N8N_RESTRICT_FILE_ACCESS_TO`, in n8n's configuration source). Put the
  vault below it, or set that variable to the vault's parent folder.
* In Docker, mount the vault into the container and use the path **inside** the container as `vault_folder`
  (`/home/node/.n8n-files/vault`).
* The vault can be synced to your devices by whatever you already use (Obsidian Sync, Syncthing, a cloud folder).
* **An Obsidian vault never deletes a note**: n8n's file node can only write, and the node that could remove a file
  (*Execute Command*) is off by default in n8n 2 and is not used here. With `on_delete: 'delete'` the Obsidian target marks.

## What it makes

For the memo with the number 7 and the example event
[`event.memo-organised.json`](../../docs/outlet/examples/event.memo-organised.json):

```text
<folder>/Notes/0007.md              the note of memo 7
<folder>/Projects/home-garden.md    the collected file of the project "Home & Garden"
```

* **The note's name is the memo's number**, padded to four digits (`0007.md`; `12345.md` when it is longer). It is the same
  every time that memo is sent, so a resent event (*Send existing data* sends everything again under new event ids) **overwrites**
  its note, and a delete finds it. The title is not in the name because a delete event has no title; it is in the front matter as
  `title` and `aliases` (Obsidian finds a note by its aliases) and as the heading.
* **The project file's name** is the project's name in ASCII: accents dropped (`Büro` → `buro`), every other run of characters
  a dash, at most 40 characters (`Home & Garden` → `home-garden`). A name with no Latin letter or digit (`日本語`) becomes
  `p-` and a hash of the name, so it still has a file of its own. Two names that give the same text share one file.

The note:

```markdown
---
title: "Plumber and invoice"
aliases:
  - "Plumber and invoice"
date: 2026-10-14
recorded: "2026-10-14 19:46:40"
tags:
  - "calls"
projects:
  - "Home & Garden"
people:
  - "Ana"
memo: 7
file: "R0000007"
device: "nota-1a2b"
length_s: 95
model: "test-model"
organised: "2026-10-14T17:51:40Z"
---

# Plumber and invoice

## Summary

- Call the plumber
- Invoice is out

## Transcript

Call the plumber about the leak on Thursday, and remind me to send the invoice on Friday.
```

| Front matter | From the event |
|--------------|----------------|
| `title`, `aliases` | `data.title` (`Memo <number>` when there is none) |
| `date`, `recorded` | `data.started` in the device's own zone (`zone`), UTC if the zone is not known; `date` falls back to the day of the event when the memo has no recording time, and `recorded` is then left out |
| `tags` | `data.tags`: spaces become dashes, other signs but letters, digits, `_`, `/` and `-` are dropped, a tag of digits only gets `tag-` in front (Obsidian's tag rules); every other value is written as a quoted text, so a title with a colon or a quote stays valid YAML |
| `projects`, `people` | `data.projects`, `data.people` |
| `memo`, `file`, `device`, `length_s`, `model`, `organised` | `data.id`, `data.file`, `device`, `data.length_s`, `data.model`, `data.organised_at` (a key whose value is missing is left out) |

* **A transcript that is missing.** `data.text` is absent when the transcript was switched off, removed from the card or never
  made ([the format guide](../../docs/outlet/README.md#events)); the note then says so and gives the size
  (`data.text_len`). A transcript the device cut (`text_cut`) is written as far as it came, and the note says it was cut. The
  whole text is on the device (its API, [the guide](../../docs/outlet/README.md)).
* **The project file** has `project` and `memos` (the count) in its front matter and one section per memo, **newest first**: the
  date, the title, the summary and a relative link to the note (`../Notes/0007.md`, which Obsidian and Markdown viewers follow).
  It holds no transcripts. A memo with several projects is in every one of their files. A project file is never removed: when its
  last memo goes it says *No notes at the moment.*
* **A memo organised again** (the user changed it on the device and sent it again) rewrites its note and the project files it was
  in and is now in; the one it left no longer lists it.

### A deleted memo

`memo.deleted` carries only the memo's number (and `file`), so this workflow finds the memo in `nota_notes`; a memo it never had
(deleted before it was organised, or before this workflow ran) changes nothing.

* **`'mark'` (default).** The note stays and gets `deleted: "<date>"` in its front matter and a line *Deleted on the device on
  <date>. This note is what was kept.* under it; the project files drop the memo. This is the default because the note is
  worth keeping when a recording was thrown away by mistake or to save space on the card, and a wrong `delete` cannot be undone.
* **`'delete'`** (WebDAV only). The note is removed with a `DELETE` request and its text is emptied in `nota_notes`
  (the row stays, state `deleted`, so a second delete does nothing). If the file is already gone the server answers `404` and
  the execution fails; look in *Executions*.

## How it works

```text
When called by the receiver ─ Settings ─ Notes known ─ Plan the notes ─ Table rows ─ Save row ─ Files to write ─ Obsidian vault? ─yes─ Text to file ─ Write to vault
                                                                                                                              └no─ Delete on the server? ─yes─ Delete file
                                                                                                                                                          └no─ Put file
```

* **Plan the notes** is the only place that decides (one Code node): it reads the events of this call in the order the device
  sent them, the settings and every row of `nota_notes`, applies the events to the rows in memory, and returns the rows that
  changed, then one item per file to write: the notes first, then the project files of every project a changed memo is or was in.
  Nothing else in the workflow chooses a name or a text.
* **The rows are saved before any file is written** (`Save row`, an upsert on `memo`), so a failure while writing never leaves
  a project file that the table does not know about; sending the memo again repairs it.
* The receiver has already answered the device and dropped repeated event ids; a failure here is in *Executions* and the device
  does not send again. To redo it, use **Send existing data** on the device's page: everything is overwritten with the same text.

## Limits and things to know

* **Numbers start again.** The memo number is a recording number on the card. After the device's reset or with a new card they
  begin at 1 again and would overwrite old notes of the same numbers. Use one `folder` (and one `nota_notes` row set; empty the
  table) per card, or delete the old notes first.
* **A renamed folder or project.** Changing `folder` leaves the notes already written where they were; the next send writes new
  ones. A project the user renames on the device is a new file; the file of the old name keeps its last text.
* **Table size.** `nota_notes` keeps every note's text, transcripts too (the longest is 128 KiB). Whether n8n's Data Tables hold
  a cell that size was not tried; the first import is still to come. The table is read whole at every call, which is fine for
  hundreds of memos.
* **One call at a time.** The workflow reads the table, plans and writes; two calls running at the same moment could each plan
  from the same rows. The device sends one request at a time, so this does not happen in normal use.
* **Content in executions.** Every execution keeps the events and the notes, transcripts included, until n8n prunes it
  ([the receiver's note](receiver.md#limits-and-things-to-know)).
* **The `date`** needs the full time-zone data of Node's `Intl`; without it the date is UTC (the official n8n images have it).
* **File names** are made for plain WebDAV and for Obsidian: no space, no sign that a file system refuses. The folder names you
  choose are encoded in the WebDAV address (a space becomes `%20`).

## What was tried

* `crates/core/tests/n8n_workflows.rs` (a host test, runs with `cargo test -p nota-core`) reads `notes.json` with the other
  workflows: a valid n8n export, no secret (the Basic Auth credential only as a placeholder id and a name), a trigger that
  accepts all data, the receiver's `Kinds for notes` filter (exactly `memo.organised` and `memo.deleted`) and `Run notes`; and for
  this file: the note named from the memo's number alone, the delete handled and marking by default, the rows saved before any
  node that writes, the two WebDAV nodes on Basic Auth and the table named `nota_notes`.
* `tools/n8n/replay_notes.mjs` (run by that test when `node` is installed, or by hand: `node tools/n8n/replay_notes.mjs`): **not
  n8n**, a small interpreter of the eight node types the file uses, which runs the file's own Code nodes, filters, expressions,
  table operations, file writes and HTTP requests on the memo events of `docs/outlet/examples/` and variations of them. It
  plays: an organised memo (the note's text and front matter read back, the project file, the row, the credential used and the
  content type), the same memo sent again under a new id, the vault target, a delete that marks, a delete that removes, the
  vault with `delete` set, a delete of a memo it never had, an organise and a delete in one call, a memo moved to another
  project, a project file with two memos and a memo in two projects, a transcript that is absent or cut, awkward titles, tags and
  project names (quotes, colons, accents, Japanese), a number over four digits, a folder with a space, and events that are no
  memo. Deliberate breakages of the workflow (the name taken from another field, the delete ignored, a token-like text in the
  file) each fail it or the host test.
* What this does not show: that n8n accepts the file, that a parameter means to n8n what the source says, that a WebDAV
  server or OpenCloud takes the requests as the interpreter assumes, that the Data Table keeps the longest note, or that the Code
  node's sandbox runs the plan the way Node does here.
