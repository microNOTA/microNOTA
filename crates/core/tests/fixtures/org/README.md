# Organising fixtures

Bodies of the Responses API for `organise::answer::classify`, in the transcription fixtures' format (`crates/core/src/transcribe/tests/fixtures/README.md`):
a status line, the headers (`Content-Type`, `Retry-After` where the row has one), one blank line, the body verbatim up to the end
of the file (one trailing LF is not part of it). Written on 2026-10-25 from the documentation, **no credits spent**; nothing in
these files is a real key, organization or request id. Source of every file: `shape` (the structure is documented, the wording
and values are ours) except **`real`**: `ok_round1.http` (case 001, round 1) and `ok_follow_up.http` (case 003, follow-up) are the
bodies `gpt-6-luna` (effort `none`) returned in the paid evaluation run of 2026-10-26, ids redacted by `tools/evalset/run.py`, headers
reduced to `Content-Type`. The real bodies have **no reasoning item** and echo the whole schema (about 23 KB for a round 1 answer);
`ok_reasoning_item_round1.http` keeps the documented shape with a reasoning item. The error rows stay `shape`: the paid run
raised none of them (no 400 on the schemas, no 429).

**Schema version 3:** the answer text of `ok_follow_up.http` (real) and `ok_answer_round.http` was *converted* by hand, `"match": n` → `"matches": [n]`; the echoed schema in the real body is still version 2 (nothing reads it). `ok_round1.http` has no field that changed that its answer uses (the parser reads a missing `day_part` and `weekend` as null and false).

`organise/tests/answer.rs` has one row per file (and fails on a file without a row): the expected class is there, not here.
