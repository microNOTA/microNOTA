# The card: files and formats

Everything microNOTA keeps is a plain file on the microSD card. There is no database and no hidden catalogue: the
recordings, the transcripts, the agenda and the queues are ordinary files in a folder you can open on any computer, and the
card is the only place the data lives (the settings and the secrets are in the device's own encrypted flash, not on the card).
This page says what each file is, how it is written, and what a power cut can and cannot do to it.

How the pieces fit together is in [architecture.md](architecture.md); the same files are listed beside the board's other
facts in [hardware.md](hardware.md). The published formats the device sends and accepts (the outlet, the API, the data file)
are in [outlet/README.md](outlet/README.md).

- [Reading the card](#reading-the-card)
- [The layout](#the-layout)
- [How files are written](#how-files-are-written)
- [Recordings](#recordings)
- [Transcripts and memo states](#transcripts-and-memo-states)
- [The agenda](#the-agenda)
- [The outlet's files](#the-outlets-files)
- [The connections' files](#the-connections-files)
- [The update's files](#the-updates-files)
- [Statistics](#statistics)
- [Files only field-test and developer builds write](#files-only-field-test-and-developer-builds-write)
- [The encrypted card](#the-encrypted-card)
- [Resets and wipes](#resets-and-wipes)

## Reading the card

Put the card in a reader (with the device switched off or asleep, not recording), or connect the device to a computer: in a
product build the card shows up as a USB drive after the computer's first start-of-frame, and the device cannot use the card
until you eject it or pull the cable. The card is FAT; the device never formats it. A card that is encrypted does not
mount on a computer until it is [decrypted](#the-encrypted-card).

**Treat the card as read-mostly.** Copying a recording off, reading a transcript or opening the agenda is safe. Editing or
deleting other files while the device is off is possible, but the device trusts what it finds only as far as each format below
says; a file that does not check is ignored or, for the agenda, makes the device refuse to start from it rather than write over
it (see [The agenda](#the-agenda)).

## The layout

The device writes only inside one folder, `NOTA`. Names are 8.3 and upper case: FAT on this board has **no long file names**.

```text
NOTA/
  R0000123.WAV          a recording                                  (capture)
  R0000123.TXT          its transcript                               (transcription)
  R0000123.ORG          its organised result, a readable copy        (organising)
  R0000123.TMP, .OTM    files being written; removed or promoted at the next start
  TX/R0000123.TXS       the memo's transcription state, one line
  ORG/R0000123.OGS      the memo's organising state, one line
  DATA/                 the agenda
    BASE.JSL              the snapshot: the master copy
    LOG.JSL               the journal: changes since the snapshot
    BASE.IMG              a binary image of the folded agenda (derived)
    INDEX.JSN             a small summary for the wake path (derived)
  OUT/                  the outlet
    OUTBOX.JSL            the events waiting to be sent
    STATE.JSN             the outbox's counters and last results
    UNDO.JSL              the before-rows of changes made by commands
  CONN/                 the calendar and task connections
    C1.JSN, C2.JSN        a connection's state (C1 the calendar, C2 the task list)
    C1.PND, C2.PND        the listing of a read that was not finished
  UPD/                  an update in progress
    NEW.TMP, NEW.BIN, OLD.BIN, PLAN.TXT
  FIRMWARE.BIN          a firmware file you put here to install from the card
  STATS.JSN             usage months and the times of the last syncs
  LOG/FLD_nnnn.LOG      field-test builds only
  TELEM.TXT             field-test and developer builds only
```

A file the device does not know is left alone, and so is a folder: the recordings' folder may hold notes of your own. Only
names that match a pattern below count.

## How files are written

FAT's `rename` **fails when the target exists**, so the device never relies on an atomic replace. Every file that is replaced is
written like this: write a temporary file (`.TMP`, or a name of the same stem), `sync` it, remove the old file, rename the
temporary one into place. A power cut between the remove and the rename leaves a whole temporary file and no real one, so each
reader promotes a complete temporary file when its real file is missing, and removes any other leftover. At worst the old or the
new file is there, never half of one.

Files that only grow (the journal, the outbox, the listing of a connection) are appended in one write followed by a `sync`; the
`sync` is the commit point. A line that was cut short is recognised by its checksum or its missing line end and is not read.

Three of the formats use the same **sealed line**: the JSON text of the line, one space, the CRC-32 of that text in lower-case
hexadecimal (8 digits), and a line feed. The agenda's journal, the outbox and the undo list are sealed lines. A line whose
checksum does not match is not trusted.

Nothing on the card is written from the audio path. A recording's own file is written by the capture, and the card thread does
all other writes between jobs.

## Recordings

`NOTA/R0000123.WAV`: `R`, seven digits, `.WAV`. The number counts up from 1. The next capture takes **one above the highest
number found in the folder**, so the number of a deleted recording is reused only when it was the highest; at `R9999999` the
card counts as full.

The file is a canonical **mono, 16-bit, 16 kHz PCM WAV with the 44-byte header and no other chunk**:

| Offset | Bytes | Holds |
|--------|-------|-------|
| 0 | 4 | `RIFF` |
| 4 | 4 | the RIFF size, `36 + data length`, little endian |
| 8 | 4 | `WAVE` |
| 12 | 4 | `fmt ` |
| 16 | 4 | 16 (the size of the format block) |
| 20 | 2 | 1 (PCM) |
| 22 | 2 | 1 (mono) |
| 24 | 4 | 16 000 (the sample rate) |
| 28 | 4 | 32 000 (bytes per second) |
| 32 | 2 | 2 (the block alignment) |
| 34 | 2 | 16 (bits per sample) |
| 36 | 4 | `data` |
| 40 | 4 | the data length |

Any player opens it. A recording is written so that a power loss never destroys it:

- The file is created under the next free number and never opened for writing if it already exists. Its header (data length 0)
  is synced before the first sample, so from the first instant it is a valid, empty WAV.
- Audio is appended in blocks. At least every 5 seconds the header is made valid for everything written so far and synced, so a
  power loss leaves a playable file that lacks only the audio since the last checkpoint.
- When the recording ends, the final header is written and the file's date is set to **the time the recording started** (a plain
  close would stamp the end). A recording shorter than 3 seconds is treated as accidental and removed. A recording stops by
  itself at 59 minutes 59 seconds, and gracefully below 1 MiB of free space; a new one does not start below 4 MiB.
- A recording whose header disagrees with its size (a power loss after the last checkpoint) is **repaired** at the next start
  from the real file size: one write of the two length fields, the audio is never changed, and the file's date is put back. An
  odd trailing byte stays; players ignore it.

A file counts as a recording only if it is larger than the 44-byte header. You can copy recordings in, named by the same pattern,
and they appear in the list (this is how a restore from [the export archive](outlet/README.md#the-data-file-the-archive-and-the-restore)
works). An answer to a question that Nota asked is also a recording: it is an ordinary `R…WAV` that the application treats as
the answer.

## Transcripts and memo states

**`NOTA/R0000123.TXT`**: the transcript, UTF-8 with line feed ends and no header. The parts of a long recording are joined by one
blank line. Any computer reads it. **Its existence means the memo is transcribed**; a recording without speech has none, and
an empty file is ignored. It is written as `R0000123.TMP`, synced, renamed (a leftover `.TMP` is removed by the next scan).

**`NOTA/TX/R0000123.TXS`**: the memo's state, one ASCII line and a line feed:

```text
1|D|1793541731|example-model|
```

| Field | Holds |
|-------|-------|
| version | `1`, or `2` for a done memo that also records its audio length |
| state | `Q` queued, `N` no speech, `F` failed, `D` done, `S` set aside after repeated failures |
| utc | seconds since 1970 of the last change, `0` if the clock was not set |
| model | the model id used (empty before any request) |
| reason | with `F` one of `Rejected audio`, `Too large`, `File missing`, `Bad answer`, or a short service error code; with `S` the class of the last failure (`net-…`, `http-…`, `incomplete`); at most 24 characters |
| extra | a queued line may end in `|f<n>`, the sessions in a row that failed; a version 2 line ends in the audio seconds, with `e` when they were estimated, not reported |

A missing or unreadable line reads as *not queued* or, if the recording exists, *queued*; a `.TXT` always means *done*. *Working*
is never stored, so a restart turns it into *queued*. Lines with the extra fields are read by older firmware as damaged, which
is *queued*: a downgrade just tries again. A state is written like any replaced file inside `TX/`, and a complete `.TMP` there
whose `.TXS` is missing is promoted by the scan.

**`NOTA/ORG/R0000123.OGS`**: the organising state of a memo **that is not organised yet**, same shape: `1|<Q|F|S>|<utc>|<model>|<reason>`,
with `F` reasons `Refused`, `Too long`, `No transcript`, `Bad answer` or `Agenda full`. A memo whose result is committed has no
`.OGS` (the agenda says organised), and a stale one is removed at the next start.

## The agenda

Tasks, events, projects, tags, the memos' results and the waiting questions are kept as a **master copy** made of two files in
`NOTA/DATA/`, a snapshot and a journal. Everything else in the folder is derived and can be rebuilt. The format is text, so any
editor opens it; **do not edit it by hand** while the device may start from it.

**`BASE.JSL`, the snapshot.** JSON lines. Line 1 is the header, then one line per item, and the last line closes it:

```text
{"kind":"nota-agenda","schema":1,"seq":812,"next":{"task":97,"event":31,"project":9,"tag":22,"question":14,"change":140,"series":6}}
{"t":"project",…}
{"t":"task",…}
…
{"end":204,"crc":"1f3a9c52"}
```

`seq` is the last journal record folded into it; `next` holds the counters that keep an id from being used twice. The item lines
are `project`, `tag`, `task`, `event`, `memo` (a memo's organised result), `question`, `change` (a change the organising applied,
which the page can undo), and, for the connections, `gone` and `pend`. The end line holds the number of lines before it and
their CRC-32. **A file without a correct end line is not a snapshot.** If the device cannot read an existing `BASE.JSL`, it
refuses to start the agenda and writes nothing over it, so the file stays for you to look at; moving `NOTA/DATA/` away lets the
device start with an empty agenda.

**`LOG.JSL`, the journal.** One record per sealed line (`<json> <crc32>`), `seq` counting up by one. Records at or below the
snapshot's `seq` are ignored. A record is a flat JSON object with `seq`, `at` (UTC seconds), `op` and the operation's fields. The
operations are `commit` (a memo's whole result), `task.set`, `task.done`, `task.delete`, `event.set`, `event.delete`,
`series.set`, `project.set`, `project.merge`, `project.delete`, `tag.set`, `tag.merge`, `tag.delete`, `question.answer`,
`question.yes`, `question.pick`, `question.drop`, `question.tie`, `memo.delete`, `change.undo`, `zone.reread`, `zone.undo` and the
connections' `link.set`, `link.drop`, `link.gone`, `conn.pending`, `conn.trim`. **A memo's whole result is one record, and so is
a series made, changed or ended on the page**, so after a power loss a memo is organised completely or not at all. A last line
whose checksum fails is dropped (and the file rewritten without it); a failing line earlier ends the journal there. Records are
checked against the agenda before they are appended, so a record on the card always applies.

**Compaction** folds the journal into a new snapshot: `BASE.TMP` is written whole and synced, the old `BASE.JSL` removed,
`BASE.TMP` renamed, `LOG.JSL` removed. At the next start a `BASE.TMP` beside a `BASE.JSL` is removed; one alone and whole is
renamed to `BASE.JSL`; one that is not whole is removed. `LOG.TMP` (the journal rewritten without a torn last line) is promoted
the same way when `LOG.JSL` is missing.

**`BASE.IMG`, the image.** Derived, never the master copy: the binary image of the folded agenda, so a start need not parse the
text. A 48-byte header (`PLAI`, schema 1, the snapshot's `seq`, a tie to `BASE.JSL`: its length, line count and the CRC-32 of its
end line, and the sizes of the agenda's tables), the zone and model names, the next ids, every table in id order with its text
inline (little endian), and a CRC-32 of the rest. It is used only when its tie matches the `BASE.JSL` on the card and its checksum
holds; otherwise it is ignored (the text is read) and rewritten at the next compaction. `BASE.IMT` is an image being written and is
removed at the next load.

**`INDEX.JSN`.** Derived: the counts, the next reminders, today's events and due tasks, memo titles and organise marks that the
wake path needs. Rebuilt from the agenda when missing, damaged or stale (`INDEX.TMP` while written).

**`NOTA/R0000123.ORG`.** The memo's result as readable, pretty-printed JSON with a final line feed: `memo`, `title`, `summary`
(lines), `tags`, `people`, `projects`, `tasks`, `events`, `changes`, `questions`, `notes`, `model`, `schema`, `at` and, when the
service reported it, `usage`. It is the record **as organised**: written once, not rewritten when an item changes later (the live
state is the agenda's). The device never reads it back, and rewrites it at the next start if it is missing (`R0000123.OTM` is
the copy being written; do not confuse it with the transcript's `.TMP`).

The agenda is capped (memos, tasks, events and so on have fixed capacities in `nota-core`'s `params.rs`); a full agenda refuses
the next commit and says so rather than dropping data.

## The outlet's files

`NOTA/OUT/` is made with the first event the outlet keeps; a card that never had the outlet on has no such folder. What the events and requests look like is in
[outlet/README.md](outlet/README.md); these are the files that keep them safe.

**`OUTBOX.JSL`.** One sealed line per event or audio entry, numbered by `n`, which only grows:

```text
{"n":123,"src":{"j":456},"kind":"task.changed","at":1793541731,"event":{…}}
{"n":125,"kind":"audio","at":1793541800,"memo":7,"size":812344,"event":124}
```

The event is kept as the JSON text the derivation made; a transcript inside it is a reference that is filled in when a request
is built. An event's id is `<epoch>-<n>`, built when the request is made. Only a 24-byte index of the pending lines is kept in
memory; a line is read from the card when its request is built. The outbox holds at most 2 000 events or 4 MiB; beyond that
the oldest events are dropped and a gap record says so. A line longer than 256 KiB is not accepted.

**`STATE.JSN`.** The counters (`epoch`, `n`, `sent`, `jseq`, `rec`), the last command batch done, a gap or problem note, the
last delivery and pull, and the memos withdrawn while lines of theirs were undelivered. **It is the commit point:** lines are
appended first (one write, one `sync`) and then the state that counts them, so lines past the state's `n` were never counted and
are cut off at the next load. A delivery is recorded in the state before the file is tidied, so a cut in between repeats nothing.
`OUTBOX.TMP` is the file rewritten without delivered lines; a whole one without `OUTBOX.JSL` is promoted.

**`UNDO.JSL`.** The before-rows of the changes that commands (and the connections) made, so that the page's **Changes from n8n**
can undo them. Sealed lines, newest last, at most 100 lines and 256 KiB (the oldest go first):

```text
{"n":4,"at":1793541731,"cmd":"b-7/0","item":{"task":3},"op":"done","title":"Call Anna","after":1793541731,"before":{…}}
```

`before` is the item's row before the change (`null` for a create), `after` the stamp the change gave it. A change that a
connection made has `"src":"connector"` and no `cmd`. The file is a convenience: deleting it loses only the undo list.

## The connections' files

`NOTA/CONN/` holds what a calendar or task connection needs to carry on. **No secret is in it**: the passwords, tokens and client
secrets are in the encrypted settings, and a cursor or an address in these files is the other side's name for an item, not a
credential.

- `C1.JSN` (the calendar) and `C2.JSN` (the task list): the connection's state, JSON with a version: its kind and epoch, the
  chosen calendar or lists, the read cursor and the time window, the last read, the problem that stops it, the events that did not
  fit and the items the other side refused. A file that is missing, does not read, or belongs to another connection or epoch is read
  as a first sync (nothing doubles, because links match).
- `C1.PND`, `C2.PND`: the listing of an unfinished read, text, one `<address> <etag>` per line (`%` and control characters
  escaped, a space in the address too), appended a batch at a time with one `sync`, at most 2 000 lines and 256 KiB. A listing that
  would not fit is not written, and the read then draws no conclusion about deleted items from it.

A card wipe, a reset and **Disconnect** remove the folder's files.

## The update's files

`NOTA/UPD/` is the staging area of an update (see [release.md](release.md) for what an update is and
[architecture.md](architecture.md) for how the two images hand over):

- `NEW.TMP`: the download in progress. It grows in pieces, each synced, so its length is where a resumed download continues.
- `NEW.BIN`: the whole image that passed the check and waits to be installed.
- `OLD.BIN`: the running image, kept so a failed update can go back. It is read back and compared with its SHA-256 before it is
  trusted.
- `PLAN.TXT`: the line the application and the updater hand the update to each other with, one ASCII line:

  ```text
  1|<step>|<new version>|<new sha256>|<old version>|<old sha256>|<tries>|<result>
  ```

  `step` is one of `copy-new`, `trial-new`, `copy-old`, `trial-old`, `done`, `stuck`; `result` is `ok` or `failed:<version>`. It is
  written to `PLAN.TMP`, synced and renamed like any replaced file; a complete `PLAN.TMP` is taken when `PLAN.TXT` is missing. The
  reader refuses anything that is not exactly this shape.

**`NOTA/FIRMWARE.BIN`** is the one file there that you put on the card yourself: a signed firmware image from a release. The
device checks it (no manifest is needed: the signature and the image descriptor are checked), offers it like a download, and
moves it to `UPD/NEW.BIN` when you start the install. A file that fails the check is reported once.

## Statistics

**`NOTA/STATS.JSN`**: one small JSON object that the cost page and the status read:

```json
{"v":1,"months":[{"m":"2026-11","tx_s":90,"tx_s_est":0,"in":0,"in_est":0,"out":0,"out_est":0}],"older":{"tx_s":0,"tx_s_est":0,"in":0,"in_est":0,"out":0,"out_est":0},"sync":{"clock":1793541731,"tx":1793541800}}
```

`months` holds the newest 24 months (local months, `m` as `YYYY-MM`) of the service's usage: seconds transcribed (`tx_s`) and the
tokens in and out, each with an `_est` count for the part the device had to estimate; `older` is everything before. `sync` holds
the times of the last clock sync and the last transcription session that reached the service. The file may also hold `last` (what
the status shows of the last transcription and failures) and `orgsince` (when organising was switched on). A file that does not
read (a bad month, not JSON, another version, over 64 KiB) starts empty, and the next write replaces it. It is cleared only by
the full reset.

## Files only field-test and developer builds write

A release build writes none of these.

- `NOTA/LOG/FLD_nnnn.LOG`: the field log's events and crash records, text, appended once per session. At most 16 files; when the
  newest is full the lowest-numbered goes and the numbering runs on (`FLD_0017.LOG`). A write never takes the card below the room a
  recording needs and counts what it could not keep.
- `NOTA/TELEM.TXT`: one text line per session.
- `NOTA/LOG/<TAG>_<nnnn>.LOG`: the run logs of the developer's device checks.

## The encrypted card

When **Card encryption** is on (Settings on the page), the card is not a FAT volume to the outside. Sector 0 holds a header and
the volume follows it, encrypted:

- Header (sector 0): the magic `NOTACRYP`, the format number 1, the sector size 512, the cipher `AES-128-XTS`, the sector where the
  volume starts (2 048) and its length in sectors, a key check, and a CRC-32.
- The volume: FAT without a partition table, each 512-byte sector encrypted with AES-128-XTS; the sector's number, counted from
  the start of the volume, is the 128-bit little-endian tweak.
- The key is derived from a 128-bit secret that lives in the device's encrypted settings. The page shows it **once**, as a
  **recovery code** of 26 symbols plus a check symbol (Crockford base32, in groups of four, typing errors are refused).

If the device is gone, `tools/cardcrypt/recover.py` turns an image of the card and the recovery code into a plain image a
computer can mount; see [tools/cardcrypt/README.md](../tools/cardcrypt/README.md). It never writes to the card, never prints the
code, and needs the Python package `cryptography`.

## Resets and wipes

The device's reset asks how far it should go. The reset of the device alone (settings, networks, key, clock, crash dump) keeps the
card. The reset **with the card** removes **everything on the card**, not only `NOTA`: all files first, then the folders from the
deepest up, so copy anything of yours off first. **A plain card is never formatted.** The wipe can be run again after a cut, and
the device does so at the next start (the reset's request is removed only as its last step): every folder is listed again until
it is empty, and an entry that is already gone is not an error. The card is judged by its first sector, not by the settings:
**an encrypted card** (a header of this device or another's) is erased with the card's own erase command and formatted plain,
which is how its key is gone for good; a card the device does not recognise is left alone. The reset of the page password and
the API tokens touches no file.
