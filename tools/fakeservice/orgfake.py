# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The scripted answers of `POST /v1/responses` for the LAN fake.

Pure functions and one small stateful class; `fakeservice.py` owns the sockets and the log. Python 3
standard library only. Nothing here returns or keeps a transcript for the log: the request's text is
read to find the memo (its evaluation-set case) and then dropped.

A request is a case of the evaluation set (`tools/evalset/`) when its transcript equals the case's
(round 1), or when its numbered changes are the phrases of a case that has a recorded follow-up. A case's
recorded answer is served as stored (or, with `--org-shift-dates`, with its dates moved by whole weeks
to the request's own recording day). A request no case matches (a memo of the user's own) gets a
synthesized, valid, empty answer, so a board run never fails for want of a script.

A board run may bring a set of its own (`--evalset-cases`, `--evalset-answers`; a board set, a Python module under `boardsets/`, writes one).
Its answers may hold two kinds of hole, filled when the answer is served: `{{rec+6m:time}}` /
`{{rec+1h:date}}` (the request's recording time moved, `fill_times`) and `{{pick:word}}` (the positions of the
candidates whose title holds the word, `fill_picks`).

The answer about to be served is checked against the `json_schema` the request carried (`schemacheck.py`): `judge` says `ok`, `mismatch` (with the first failing path) or `unchecked`. `--org-schema`
decides what a mismatch does: `serve` (the default, so the device's own check is under test) or `reject`, the 400
of `schema-400`.
"""

import datetime
import hashlib
import json
import math
import re
import threading
from pathlib import Path

import schemacheck

HERE = Path(__file__).resolve().parent
EVALSET = HERE / "../evalset"
ANSWERS_DIR = EVALSET / "answers/gpt-6-luna-none"

PATH_RESPONSES = "/v1/responses"
ORG_MODEL = "gpt-6-luna"
BODY_MAX = 4 * 1024 * 1024
ROUNDS = {
    "memo_round1": "round1",
    "memo_follow_up": "follow_up",
    "memo_answer": "answer",
}

# The answers this module builds itself or reads from the evaluation set; any other name is a fixture
# of crates/core/src/transcribe/tests/fixtures/ (or one of fakeservice.py's aliases of them).
SCRIPTS = (
    "recorded",  # the case's stored answer, else `generic`
    "generic",  # a valid answer that finds nothing
    "incomplete",  # status `incomplete` (max_output_tokens), the text cut short
    "refusal",  # completed, a `refusal` part
    "bad-json",  # completed, the text is not JSON
    "wrong-shape",  # completed, JSON of another shape
    "schema-400",  # 400 `invalid_json_schema`
    "answer-resolve",  # an answer round: resolve, candidate 1
    "answer-both",  # an answer round: resolve, candidates 1 and 2 ("both")
    "answer-drop",  # an answer round: never mind
    "answer-unclear",  # an answer round: asks again
    "delay",  # `recorded` after --org-delay-secs
    "stall",  # read the whole request, then never answer
)
# The scripts whose answer is meant to fit the request's schema; the others are broken on purpose (the device's
# handling of them is the test), so `judge` leaves them alone.
JUDGED = ("recorded", "generic", "delay")
SCHEMA_MODES = ("serve", "reject")

CHANGE_LINE = re.compile(
    r'^\d+\. (\w+) · "(.*?)"(?: · all)?(?: · new date \S+)?(?: · new time \S+)? · [a-z ]+$'
)
TIME_HOLE = re.compile(r"\{\{rec([+-]\d+)([mh]):(date|time)\}\}")
PICK_HOLE = re.compile(
    r'\\"\{\{pick:([^}"\\]+)\}\}\\"'
)  # inside the envelope's text, so its quotes are escaped
PHRASE_MAX = 80
RECENT = 8
# The fields of a round-1 answer (and its changes) that hold a local date; `--org-shift-dates` moves them.
DATE_KEYS = frozenset(
    ("due_date", "start_date", "end_date", "at_date", "until_date", "new_date")
)


def norm(text):
    return " ".join(text.split())


def request_phrase(phrase):
    """How `organise::request` writes a phrase into a line: control characters to spaces, cut, no `"`."""
    flat = "".join(" " if ord(c) < 32 or ord(c) == 127 else c for c in phrase)
    return flat.strip()[:PHRASE_MAX].replace('"', "'")


class Evalset:
    """The cases and recorded answers: which memo a request is, and what the model answered."""

    def __init__(self, cases_dir=EVALSET / "cases", answers_dir=ANSWERS_DIR):
        self.answers_dir = Path(answers_dir)
        self.texts = {}  # case id -> transcript
        self.recorded = {}  # case id -> `2026-10-22 09:00`, None when the case has no clock
        self.by_transcript = {}  # normalised transcript -> first case id
        self.by_context = {}  # (transcript, recorded, projects, tags) -> case id
        self.signatures = {}  # case id -> set of change signatures of its follow-up
        for path in sorted(Path(cases_dir).glob("*.json")):
            case = json.loads(path.read_text(encoding="utf-8"))
            cid = case["id"]
            self.texts[cid] = case["transcript"]
            self.recorded[cid] = case.get("recorded")
            self.by_transcript.setdefault(norm(case["transcript"]), cid)
            self.by_context.setdefault(
                (
                    norm(case["transcript"]),
                    case.get("recorded"),
                    tuple(case.get("projects", [])),
                    tuple(case.get("tags", [])),
                ),
                cid,
            )
            if not self.answer_path(cid, "follow_up").is_file():
                continue
            sigs = {self.signature(case["expect"].get("changes", []))}
            recorded = self.round1_changes(cid)
            if recorded:
                sigs.add(self.signature(recorded))
            self.signatures[cid] = sigs

    def answer_path(self, cid, round_name):
        return self.answers_dir / f"{cid}.{round_name}.json"

    def answer(self, cid, round_name):
        path = self.answer_path(cid, round_name)
        return path.read_bytes() if cid and path.is_file() else None

    def has_case(self, scenario):
        return scenario.startswith("case-") and scenario[5:] in self.texts

    def transcript(self, scenario):
        return self.texts[scenario[5:]]

    @staticmethod
    def signature(changes):
        return tuple((c["kind"], request_phrase(c["phrase"])) for c in changes)

    def round1_changes(self, cid):
        raw = self.answer(cid, "round1")
        if raw is None:
            return []
        try:
            parts = json.loads(raw)["output"][0]["content"]
            text = next(p["text"] for p in parts if p.get("type") == "output_text")
            return json.loads(text).get("changes", [])
        except (ValueError, KeyError, IndexError, StopIteration):
            return []


def parse_request(raw, model):
    """(info, None) for a well-formed organising request, else (None, why not)."""
    try:
        body = json.loads(raw)
    except ValueError:
        return None, "body is not JSON"
    if not isinstance(body, dict):
        return None, "body is not an object"
    if body.get("model") != model:
        return None, "wrong model"
    if body.get("store") is not False:
        return None, "store is not false"
    messages = body.get("input")
    if (
        not isinstance(messages, list)
        or [m.get("role") if isinstance(m, dict) else None for m in messages]
        != ["developer", "user"]
        or not all(isinstance(m.get("content"), str) for m in messages)
    ):
        return None, "input is not a developer and a user message"
    fmt = (body.get("text") or {}).get("format") or {}
    if fmt.get("type") != "json_schema" or fmt.get("strict") is not True:
        return None, "text.format is not a strict json_schema"
    if fmt.get("name") not in ROUNDS or not isinstance(fmt.get("schema"), dict):
        return None, "unknown schema name"
    effort = (body.get("reasoning") or {}).get("effort")
    limit = body.get("max_output_tokens")
    if not isinstance(effort, str) or not isinstance(limit, int) or limit <= 0:
        return None, "no reasoning effort or output limit"
    user = messages[1]["content"]
    return {
        "round": ROUNDS[fmt["name"]],
        "model": body["model"],
        "effort": effort,
        "max_out": limit,
        "developer_bytes": len(messages[0]["content"].encode("utf-8")),
        "input_bytes": len(user.encode("utf-8")),
        "schema": fmt["schema"],
        "schema_bytes": len(json.dumps(fmt["schema"]).encode("utf-8")),
        "projects": count_names(user, "Projects"),
        "tags": count_names(user, "Tags"),
        "user": user,
    }, None


def names_of(user, label):
    match = re.search(rf"^{label}: (.*)$", user, re.M)
    if not match or match.group(1) == "(none)":
        return []
    return match.group(1).split(", ")


def count_names(user, label):
    return len(names_of(user, label))


def recorded_of(user):
    """`2026-10-22 18:00` from the Recorded line, None when the clock was unknown."""
    match = re.search(r"^Recorded: \w+ (\d{4}-\d\d-\d\d \d\d:\d\d)", user, re.M)
    return match.group(1) if match else None


def changes_of(user):
    """The (kind, phrase) of each numbered change of a follow-up request."""
    block = user.split("Changes:\n", 1)[-1].split("\n\n", 1)[0]
    found = [CHANGE_LINE.match(line) for line in block.splitlines()]
    return tuple((m.group(1), m.group(2)) for m in found if m)


def transcript_of(info):
    user = info["user"]
    if info["round"] == "round1":
        match = re.search(r"\nTags: [^\n]*\n(?:Spelling: [^\n]*\n)?\n(.*)\Z", user, re.S)
        return match.group(1) if match else None
    return None


class Organiser:
    """Which memo a request is, and the count of requests so far (the keys of `--org-map`)."""

    def __init__(self, evalset):
        self.evalset = evalset
        self.lock = threading.Lock()
        self.ordinal = 0
        self.recent = []  # the cases of the latest round-1 requests, oldest first

    def identify(self, info):
        """(case id or None, the request's number since the start).

        Round 1 is the case with the same transcript, recording time and names (else the first case with
        the same transcript). A follow-up is a case whose changes are the same; where several cases have
        the same, the one whose round 1 came last."""
        case = None
        user = info["user"]
        if info["round"] == "round1":
            text = transcript_of(info)
            if text:
                key = (
                    norm(text),
                    recorded_of(user),
                    tuple(names_of(user, "Projects")),
                    tuple(names_of(user, "Tags")),
                )
                case = self.evalset.by_context.get(key)
                case = case or self.evalset.by_transcript.get(norm(text))
        elif info["round"] == "follow_up":
            sig = changes_of(user)
            found = [c for c, sigs in self.evalset.signatures.items() if sig in sigs]
            with self.lock:
                last = [c for c in reversed(self.recent) if c in found]
            case = (last or found or [None])[0]
        with self.lock:
            self.ordinal += 1
            if info["round"] == "round1":
                self.recent = (self.recent + [case])[-RECENT:]
            return case, self.ordinal


class MemoOrder:
    """The N-th memo a fake sees, for `--timeout-memo N`: every request of that memo runs into the client's timeout.

    A memo is numbered when its key is first seen, from 1, and keeps its number on a retry. Transcription keys are the
    upload's file name stem. An organising request has no file name or memo number, so a round-1 request's key is the digest
    of its text (a retry sends the same), and a follow-up or an answer belongs to the latest round-1 memo: the organiser
    works one memo at a time. The two fakes count apart: the 2nd upload and the 2nd round-1 memo are the same memo only when
    the organiser queue holds the same memos in the same order."""

    def __init__(self, targets):
        self.targets = frozenset(targets)
        self.lock = threading.Lock()
        self.numbers = {}
        self.current = 0

    def number(self, key):
        with self.lock:
            return self.numbers.setdefault(key, len(self.numbers) + 1)

    def upload(self, stem):
        """(the memo's number, whether its request must time out)."""
        n = self.number(stem)
        return n, n in self.targets

    def request(self, info):
        """The same for an organising request, from `parse_request`'s info."""
        with self.lock:
            if info["round"] == "round1":
                key = hashlib.sha256(info["user"].encode("utf-8")).hexdigest()
                self.current = self.numbers.setdefault(key, len(self.numbers) + 1)
            n = self.current
        return n, n in self.targets


def map_keys(case, ordinal, round_name):
    """The `--org-map` keys of a request, most specific first."""
    keys = []
    for key in (case, f"n{ordinal}"):
        if key:
            keys += [f"{key}.{round_name}", key]
    return keys + [round_name]


def pick_scenario(args, header, control, case, ordinal, round_name, known):
    """First match wins: the header, `--org-map`, the control file, `--org-scenario`."""
    mapped = [
        args.org_map[k]
        for k in map_keys(case, ordinal, round_name)
        if k in args.org_map
    ]
    for candidate in [header, *mapped[:1], control]:
        found = known(candidate) if candidate else None
        if found:
            return found
    return args.org_scenario


def envelope(info, text=None, parts=None, status="completed", incomplete=None):
    if parts is None:
        parts = [{"type": "output_text", "annotations": [], "text": text}]
    tokens_out = math.ceil(len(text or "") / 4)
    tokens_in = math.ceil(info["input_bytes"] / 4)
    return {
        "id": "resp_fake",
        "object": "response",
        "status": status,
        "incomplete_details": incomplete,
        "error": None,
        "model": info["model"],
        "output": [
            {
                "id": "msg_fake",
                "type": "message",
                "status": status,
                "role": "assistant",
                "content": parts,
            }
        ],
        "usage": {
            "input_tokens": tokens_in,
            "output_tokens": tokens_out,
            "total_tokens": tokens_in + tokens_out,
        },
    }


def compact(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False)


def generic_text(info):
    """A valid answer of the request's round that finds nothing."""
    if info["round"] == "round1":
        return compact(
            {
                "language": "en",
                "title": "Memo",
                "summary": [],
                "tags": [],
                "people": [],
                "projects": [],
                "events": [],
                "tasks": [],
                "changes": [],
            }
        )
    if info["round"] == "follow_up":
        return compact(
            {
                "changes": [
                    {
                        "change": n,
                        "matches": [],
                        "clear": False,
                        "possible": [],
                        "question": None,
                    }
                    for n in range(len(changes_of(info["user"])))
                ]
            }
        )
    return answer_text("drop")


def answer_text(resolution):
    matches = {"resolve": [1], "both": [1, 2]}.get(resolution, [])
    question = "Which one do you mean?" if resolution == "unclear" else None
    return compact(
        {
            "resolution": "resolve" if resolution == "both" else resolution,
            "matches": matches,
            "new_date": None,
            "new_time": None,
            "question": question,
        }
    )


def shift_days(evalset, info, case):
    """Days to move a stored round-1 answer by: whole weeks, so the case's recording day lands on or after
    the day the request says it was recorded (the weekdays stay right and nothing is in the past). 0 for
    any other round, when either clock is unknown, or when the case is not late."""
    if info["round"] != "round1" or not case:
        return 0
    then, now = evalset.recorded.get(case), recorded_of(info["user"])
    if not then or not now:
        return 0
    gap = (
        datetime.date.fromisoformat(now[:10]) - datetime.date.fromisoformat(then[:10])
    ).days
    return 7 * max(0, -(-gap // 7))


def shift_dates(value, days):
    """`value` with every date under a `DATE_KEYS` key moved by `days`."""
    if isinstance(value, list):
        return [shift_dates(v, days) for v in value]
    if not isinstance(value, dict):
        return value
    moved = {}
    for key, item in value.items():
        if key in DATE_KEYS and isinstance(item, str):
            try:
                item = (
                    datetime.date.fromisoformat(item) + datetime.timedelta(days=days)
                ).isoformat()
            except ValueError:
                pass
        moved[key] = shift_dates(item, days)
    return moved


def shift_answer(raw, days):
    """The stored response with the dates of its answer text moved; the rest is as stored."""
    response = json.loads(raw)
    for message in response["output"]:
        for part in message["content"]:
            if part.get("type") == "output_text":
                part["text"] = compact(shift_dates(json.loads(part["text"]), days))
    return compact(response).encode()


def fill_times(raw, recorded):
    """`raw` with every `{{rec+6m:time}}` / `{{rec+1h:date}}` replaced by the request's recording time moved by
    that much, as local `HH:MM` or `YYYY-MM-DD`. A board run needs a reminder "in six minutes" whatever the
    day; the stored answers hold none. Without a recording time the text stays as it is."""
    if not recorded or b"{{rec" not in raw:
        return raw
    base = datetime.datetime.strptime(recorded, "%Y-%m-%d %H:%M")

    def one(match):
        step = int(match.group(1)) * (60 if match.group(2) == "h" else 1)
        moved = base + datetime.timedelta(minutes=step)
        return moved.strftime("%Y-%m-%d" if match.group(3) == "date" else "%H:%M")

    return TIME_HOLE.sub(one, raw.decode()).encode()


def candidate_titles(user):
    """The titles of the numbered candidates of a follow-up request's last block, in order."""
    lines = user.rstrip("\n").split("\n\n")[-1].splitlines()[1:]
    found = [re.match(r"^\d+\. (.*)$", line) for line in lines]
    return [m.group(1).split(" · ")[0] for m in found if m]


def fill_picks(raw, user):
    """`raw` with every `{{pick:climbing}}` (a JSON string in the answer's text) replaced by the list of the 1-based positions of the candidates
    whose title holds that word (the model's job: the device's candidates are the nearest items of the real
    agenda, so a board run cannot know a position beforehand). The hole stands for a whole JSON value."""
    if b"{{pick:" not in raw:
        return raw
    titles = [t.lower() for t in candidate_titles(user)]

    def one(match):
        word = match.group(1).lower()
        return compact([n for n, title in enumerate(titles, 1) if word in title])

    return PICK_HOLE.sub(one, raw.decode()).encode()


def answer_of(body):
    """The parsed answer text of a response body, `None` when there is none to parse (not completed, a refusal)."""
    parts = json.loads(body)["output"][0]["content"]
    text = next((p["text"] for p in parts if p.get("type") == "output_text"), None)
    return None if text is None else json.loads(text)


def judge(scenario, info, body):
    """`(state, first failing path, number of errors)` of the answer in `body` against the request's schema.

    State `ok`, `mismatch`, `unsupported` (the schema uses a keyword the checker does not know: nothing is said about
    the answer) or `None` for a script that is broken on purpose (not judged). A path is the schema's own
    (`$.tasks[0].title`), never a value of the answer, so the log can carry it."""
    if scenario not in JUDGED and not scenario.startswith("answer-"):
        return None, None, 0
    try:
        schemacheck.lint(info["schema"])
        answer = answer_of(body)
        if answer is None:
            return None, None, 0
        errors = schemacheck.check(info["schema"], answer)
    except (schemacheck.SchemaError, RecursionError):
        return "unsupported", None, 0
    except (ValueError, KeyError, IndexError):
        return "mismatch", "$", 1
    if not errors:
        return "ok", None, 0
    return "mismatch", errors[0].split(": ", 1)[0], len(errors)


def build(scenario, info, case, evalset, days=0):
    """(status, body bytes) of a scenario that this module builds, or None for a fixture or a stall."""
    if scenario in ("recorded", "delay"):
        stored = evalset.answer(case, info["round"])
        if stored is not None:
            stored = shift_answer(stored, days) if days else stored
            stored = fill_picks(stored, info["user"])
            return 200, fill_times(stored, recorded_of(info["user"]))
        scenario = "generic"
    if scenario == "generic":
        return 200, compact(envelope(info, generic_text(info))).encode()
    if scenario == "incomplete":
        text = generic_text(info)
        cut = envelope(
            info,
            text[: len(text) // 2],
            status="incomplete",
            incomplete={"reason": "max_output_tokens"},
        )
        return 200, compact(cut).encode()
    if scenario == "refusal":
        parts = [{"type": "refusal", "refusal": "I can't help with that."}]
        return 200, compact(envelope(info, parts=parts)).encode()
    if scenario == "bad-json":
        return 200, compact(envelope(info, "I could not organise that memo.")).encode()
    if scenario == "wrong-shape":
        return 200, compact(envelope(info, compact({"result": "done"}))).encode()
    if scenario.startswith("answer-"):
        return 200, compact(envelope(info, answer_text(scenario[7:]))).encode()
    if scenario == "schema-400":
        error = {
            "message": "Invalid schema for response_format 'memo': check the schema.",
            "type": "invalid_request_error",
            "param": "text.format.schema",
            "code": "invalid_json_schema",
        }
        return 400, compact({"error": error}).encode()
    return None
