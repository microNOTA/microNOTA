# The evaluation set

Transcripts with the result a person expects, a scorer that replays the model's stored answers through the device's own
rules, and the one script that spends credits. **Nothing here sends a request unless you pass `--consent` to `run.py`.**

```
cases/NNN.json                     one case (format below); the file name is the id
answers/<model>-<effort>/          stored answers: NNN.round1.json, NNN.follow_up.json, timings.tsv (committed after each paid run)
convert_schema3.py                 the one-off that converted the stored answers from schema 2 to 3
run.py                             the paid run (standard library only)
```

## Commands (from the workspace root)

| Purpose | Command |
|---------|---------|
| Check the cases, the scorer and the request builders | `cargo test -p nota-core --test evalset` (part of `cargo test --locked`) |
| Write the exact request bodies the device would send | `cargo test -p nota-core --test evalset -- --ignored write` → `target/evalset/requests/NNN.round1.json`, `NNN.follow_up.json` |
| Show what a paid run would send and cost | `python3 tools/evalset/run.py` (sends nothing, exits 2) |
| The paid run | `env OPENAI_API_KEY=… python3 tools/evalset/run.py --consent` (fish: `env VAR=x cmd`); `--only 001 003`, `--again`, `--key-env NAME` |
| Score the stored answers | `cargo test -p nota-core --test evalset -- --nocapture stored_answers` (`EVALSET_ANSWERS_DIR=dir` scores another directory) |

`run.py` prints the number of requests and the estimated cost (about 4 000 input and 600 output tokens a round,
$0.10 and $0.50 per million), refuses without `--consent`, reads the key from the environment only (never printed, stored or
logged), accepts plain `http` for localhost only, skips requests that already have an answer, stops on a refused key, and stores the
answers with the account-bound fields (`id`, `user`, ...) replaced by `<redacted>`. `timings.tsv` keeps the seconds and tokens of
every request (the service time and the longest answer are read from it). **Check an answer before you commit it** (the transcripts
must hold no personal data; the scorer prints nothing of an answer).

## A case

```json
{
  "id": "001", "group": "relative-date", "lang": "en",
  "note": "free text, for the reader", "borderline": "set when the key itself is unsure",
  "transcript": "Tomorrow at three I need to send the invoice.",
  "recorded": "2026-10-22 23:50",        // local time in `zone`; null = the clock was not set
  "zone": "Europe/Berlin",
  "organised": "2026-10-24 10:00",       // documentation only: the request carries no "today"
  "projects": ["Haus"], "tags": [],      // the user's names, most recently used first
  "existing": {                          // what a change can mean; only followed by a follow-up request
    "tasks":  [{"title": "Call the dentist", "project": null, "due": "2026-10-23", "time": null, "done": false}],
    "events": [{"title": "Lunch", "start": "2026-10-23", "time": "12:00"}]
  },
  "expect": {
    "tasks": [{"words": ["invoice"], "due": "2026-10-23", "time": "15:00", "origin": "relative",
               "project": "Inbox", "parent": "Work", "priority": 0, "reminders": 0, "repeat": {"instances": 9, "last": "2026-12-21"},
               "remind": [{"at": {"date": "2026-10-23", "time": "09:00"}} | {"before": 30}]}],
    "events": [{"words": ["dentist"], "start": "2026-10-23", "time": "10:00", "origin": "relative",
                "end": "point" | {"length": 60} | {"until": {"date": "2026-10-24", "time": "02:00"}}}],
    "changes": [{"kind": "done" | "delete" | ..., "phrase": "the dentist call", "new_date": null, "new_time": null,
                 "match": 1, "question": false,
                 "all": true, "matches": [2, 3]}],       // "both" said in the memo; several positions
    "already_listed": ["Buy milk"],                      // titles the result says `Already on the list` for
    "questions": ["series_end", "series_cap", "series_rule", "reminder_time", "change", "day"],
    "must_not": {"words": ["tax"], "any_date": true}
  }
}
```

* Unknown keys are an error. `due`, `time`, `start`, `new_date`, `new_time` left out or `null` mean **no such date**: a date in the
  result there is an *invented date*. `origin` is required (`none` for no date; `tomorrow` and `day_after_tomorrow` are the words of the small hours, below).
* `existing` also feeds `already_listed` (below): the memo is committed by the device's own `commit::build` against an agenda made from it.
* `parent` (optional, with `project`): the existing top-level project a new sub-project is filed under (`Work › Gamma` is `project: "Gamma"`, `parent: "Work"`).
* `words`: every word must occur in the title (lower case, no other check of wording). `project`, `priority`, `reminders`, `repeat`,
  `end` are compared only when present.
* `changes`: `match` is the 1-based position of the clear match in the candidate list of the follow-up (open tasks for `done` and
  `reschedule_task`, done tasks for `reopen`, events from the recording day for `reschedule_event`, open tasks and events together
  for `delete`; nearest date first, undated last). `all` is the memo saying "both" (the follow-up line says `· all`); `matches` are
  two or more positions that are **one item twice** (the same title key and date, an event also the same time), applied without a
  question. Several clear positions without `all`, or for different items, are a question. `"question": true` with `"match": null` is several candidates that could be meant (add `"change"` to `questions`); neither is
  "nothing found". The follow-up request is built **from the expected changes**, not from what the model answered in round 1.
* `remind` (task or event, optional) lists the reminders as the device works them out (`at` date and time, or `before` minutes), in order;
  `reminders` only counts them. `already_listed` (even `[]`) switches on the duplicate check: the titles of the
  items the result does not make again, and the number made is compared too; not together with `changes`.
* `questions` lists the kinds the memo raises, in any order: the device's from `check` (`series_end`, `series_cap`, `series_rule`,
  `reminder_time`), `change` for an unclear follow-up and `day` for the small hours' question, which one memo raises at most
  once, for a memo recorded between midnight and six with an item placed by a word of the next days.
* Dates and lengths are worked out by `check` with the fixed defaults of the keys (morning 09:00, event length 1 h, the parts of the
  day and the weekend day; `key_defaults()` in the scorer): a model that answers `day_part`, `weekend` or a time with a null date is
  judged on what the device makes of it.
* `must_not.any_date`: no date of any kind in the result (an unsure date is dropped).

## The score

Per case, all of these must hold (the report lists each failed line): the answer classifies as an answer (`incomplete`, a refusal,
broken JSON fail the case), then after the device's `check`: task, event and change **counts exact**, **every date and time exact**,
origins, the follow-up's match position, the question kinds, no forbidden word, and no date where the key expects none. The report
prints `ok/total` per group, the share right in full, and which cases hold an **invented date**. It judges nothing: the go criteria
(no invented date; all date cases right; at least 90 % right in full) are read from it. Answer rounds (a spoken answer to a
question) are not in the set yet.

## The cases of the small changes

Cases 047 to 070 (groups `time-no-day`, `day-part`, `weekend`, `delete`, `several`, `duplicate`) are built from descriptions of field-day
memos, with names, places and numbers invented (the German kept); a case from the real file replaces its transcript when the card is lent.
They were first without stored answers, and the scorer reports such cases as
`without stored answers, not scored`. The test `the_keys_of_the_new_cases_agree_with_the_rules_of_the_device`
scores, for each of them, the answer of a model that follows the rules, so a wrong key is found before a credit is spent.

## Schema version 3 and the re-recorded answers

Schema version 3 adds `delete`, `all`, `day_part` and `weekend` and turns `match` into the list `matches`. The
schema-2 answers were first converted with `convert_schema3.py` (each new key with its "nothing said" value) and then **replaced with real schema-3 answers** of
`gpt-6-luna` (all 70 cases, 86 requests, consent per run). `answers/<model>-<effort>/PROMPT.sha` is the SHA-256 of the rules and schemas the
answers were recorded with (`ROUND1_RULES`, `FOLLOW_UP_RULES` and the two schemas as the request bodies carry them): the test
`the_stored_answers_were_recorded_with_this_prompt` fails after any change of a rule or schema, until the answers are re-recorded and
`UPDATE_PROMPT_SHA=1 cargo test -p nota-core --test evalset -- the_stored_answers_were` writes the new hash. The go criteria
(no invented date, every date case right, at least 90 % of the cases right in full, every case answered) are asserted by
`stored_answers_are_scored_per_group`. `convert_schema3.py` is kept as the record of that conversion (it needs no key and sends nothing).

**A prompt change that merges before its paid run:** the agent has no key, so `answers/<model>-<effort>/PROMPT.pending` may hold the hash of the changed prompt; the hash test then passes and prints that the re-record is pending, fails for any other prompt and for a leftover file once `PROMPT.sha` matches, and `UPDATE_PROMPT_SHA=1` writes `PROMPT.sha` and removes the file. Cases 089 (a 2 700-word diary, 14 tasks) and 090 (25 dictated tasks, 8.1 KB; group `long`) are the long cases: their length gives the long limits (`Limits::of`), so a request carries `Limits: summary 8, tasks 25, …` and the scorer checks with the same numbers.

**Cases that await a recording:** cases 071 to 086 have no stored answer yet. They are listed in `AWAITING_RECORDING` in
`crates/core/tests/evalset.rs`: the go criteria skip them (the report prints them as `without stored answers, not scored`), `ideal(..)` and
the scorer tests still check their keys, and `only_the_listed_cases_await_their_recording` fails when a case without an answer is not listed.
071 is a memo of four items, one an explicit "remind me". 072 to 082 and 086 (group `small-hours`) are
recorded on Wed 2026-11-04 at 00:10, 02:30, 05:50 and 06:10 (German and English; 078 at 06:10 and 079 and 080's "heute Morgen" are the
contrast: nothing moves), with "tomorrow" and "the day after tomorrow" as a task, a reminder alone and an event; 074 and 075 are field-memo shapes, 086 is 071's at 02:30. 083 to 085 (group `reminder-day`) are the reminder-gives-a-day cases. Both groups are in
`DATE_GROUPS`. **Their keys are what the device makes of the answer of a model that follows the changed prompt's rules:** the model resolves the date
against `Recorded:` (the next calendar day) and answers `date_origin: tomorrow` (or `day_after_tomorrow`), the check moves it back one day
in the small hours, so the key says the day that has just begun and `"origin": "tomorrow"`. A key of `"origin": "relative"` also accepts the
two words (so the cases recorded before the two words keep their keys); a key naming the word accepts only that word. The one Clarify question the
small hours raise is not in the keys yet: it is to be added as a question kind and to every `small-hours` key that moves an item.
One paid run records the answers of the changed prompt and empties the list.
