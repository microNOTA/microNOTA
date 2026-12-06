#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

# Self-test of the LAN fake: starts it on 127.0.0.1 with a throwaway CA in a temp
# directory and checks every scenario with `curl --cacert`. Touches nothing in this directory.
#
#   tools/fakeservice/selftest.sh
set -uo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
fixtures="$here/../../crates/core/src/transcribe/tests/fixtures"
tmp="$(mktemp -d)"
server_pid=""
cleanup() {
    [ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null
    rm -rf "$tmp"
}
trap cleanup EXIT

key="selftest-key-0123456789"
pass=0
fail=0
check() { # check <description> <ok: 0|1>
    if [ "$2" -eq 0 ]; then
        pass=$((pass + 1))
        printf 'PASS  %s\n' "$1"
    else
        fail=$((fail + 1))
        printf 'FAIL  %s\n' "$1"
    fi
}

"$here/make_ca.sh" 127.0.0.1 "$tmp/pki" >"$tmp/make_ca.out" 2>&1 || { cat "$tmp/make_ca.out"; exit 1; }
python3 - "$tmp/small.wav" <<'EOF'
import struct, sys
data = bytes(32000)
header = (b"RIFF" + struct.pack("<I", 36 + len(data)) + b"WAVEfmt " + struct.pack("<IHHIIHH", 16, 1, 1, 16000, 32000, 2, 16)
          + b"data" + struct.pack("<I", len(data)))
open(sys.argv[1], "wb").write(header + data)
EOF
head -c 8000000 /dev/zero >"$tmp/big8.bin"
head -c 12000000 /dev/zero >"$tmp/big12.bin"

# Request bodies of the organiser built from the evaluation set's cases, and the checks of an answer.
cat >"$tmp/org.py" <<'EOF'
import datetime, json, ssl, sys, urllib.request
from pathlib import Path

EVAL = Path(sys.argv[1]) / "tools/evalset"
HEAD = {"done": "open tasks", "reschedule_task": "open tasks", "reopen": "done tasks", "reschedule_event": "events", "delete": "open tasks and events"}


def case(cid):
    return json.loads((EVAL / "cases" / f"{cid}.json").read_text(encoding="utf-8"))


def body(name, user, model="gpt-6-luna", store=False, schema=None):
    return json.dumps({"model": model, "store": store, "reasoning": {"effort": "none"}, "max_output_tokens": 500,
                       "input": [{"role": "developer", "content": "Rules."}, {"role": "user", "content": user}],
                       "text": {"format": {"type": "json_schema", "name": name, "strict": True,
                                           "schema": schema or {"type": "object"}}}})


def real_schema(name):  # the schema the device sends: the files the Rust table generates
    return json.loads((Path(sys.argv[1]) / "crates/core/src/organise/schema" / f"{name}.json").read_text(encoding="utf-8"))


def round1(c, text=None, schema=None):
    names = lambda key: ", ".join(c.get(key) or []) or "(none)"
    recorded = c.get("recorded")
    if recorded:
        day = datetime.date.fromisoformat(recorded[:10]).strftime("%a")
        head = f"Recorded: {day} {recorded} ({c['zone']})\nCalendar:\n{day} {recorded[:10]} (+0)"
    else:
        head = "Recorded: unknown"
    return body("memo_round1", f"{head}\nProjects: {names('projects')}\nTags: {names('tags')}\n\n{text or c['transcript']}", schema=schema)


def follow_up(c, **kw):
    lines = []
    for n, ch in enumerate(c["expect"]["changes"]):
        extra = "".join(f" · new {k} {ch['new_' + k]}" for k in ("date", "time") if ch.get("new_" + k))
        every = " · all" if ch.get("all") else ""
        lines.append(f"{n}. {ch['kind']} · \"{ch['phrase']}\"{every}{extra} · {HEAD[ch['kind']]}")
    return body("memo_follow_up", "Changes:\n" + "\n".join(lines) + "\n\nOpen tasks:\n1. Buy milk · Inbox · no date", **kw)


def answer():
    return body("memo_answer", "Recorded: unknown\n\nQuestion: Until when?\nWaiting for: a series end\n\nAnswer:\nuntil Friday")


def post(url, ca, key, data):
    ctx = ssl.create_default_context(cafile=ca)
    req = urllib.request.Request(url, data=data.encode(), method="POST", headers={
        "Content-Type": "application/json", "Authorization": f"Bearer {key}"})
    return urllib.request.urlopen(req, context=ctx).read()


def envelope_text(raw):
    return next(p["text"] for p in json.loads(raw)["output"][0]["content"] if p["type"] == "output_text")


def main(argv):
    cmd, args = argv[2], argv[3:]
    if cmd == "round1":
        print(round1(case(args[0]), args[1] if len(args) > 1 else None))
    elif cmd == "round1_at":  # the case's request as if it had been recorded at args[1]
        print(round1(dict(case(args[0]), recorded=args[1])))
    elif cmd == "round1_real":  # the device's schema; args[1] is what to do with it: fits, breaks (title is no string), unknown
        schema = real_schema("round1")
        if args[1] == "breaks":
            schema["properties"]["title"]["type"] = "integer"
        if args[1] == "unknown":
            schema["properties"]["summary"]["minItems"] = 1
        print(round1(case(args[0]), schema=schema))
    elif cmd == "round1_other":  # the case's transcript, but other projects and another recording time (the fallback)
        print(round1(dict(case(args[0]), recorded="2026-12-24 08:00", projects=["Zeta", "Omega"]), schema=real_schema("round1")))
    elif cmd == "follow_up":
        print(follow_up(case(args[0])))
    elif cmd == "answer":
        print(answer())
    elif cmd == "badmodel":
        print(round1(case("001")).replace("gpt-6-luna", "gpt-4"))
    elif cmd == "store":
        print(round1(case("001")).replace('"store": false', '"store": true').replace('"store":false', '"store":true'))
    elif cmd == "replay":  # every stored answer is served for the request of its case
        url, ca, key = args
        ok = total = 0
        seen = set()  # Cases 067/068/070 differ only in what the agenda holds: one request, the first's answer
        for path in sorted((EVAL / "cases").glob("*.json")):
            c = json.loads(path.read_text(encoding="utf-8"))
            for kind, make in (("round1", round1), ("follow_up", follow_up)):
                stored = EVAL / "answers/gpt-6-luna-none" / f"{c['id']}.{kind}.json"
                if stored.is_file() and make(c) not in seen:
                    seen.add(make(c))
                    total += 1
                    ok += post(url, ca, key, make(c)) == stored.read_bytes()
        print(f"{ok} of {total}")
        return 0 if ok == total and total > 0 else 1
    elif cmd == "check":  # check <body-file> <what> [value]
        raw = Path(args[0]).read_bytes()
        what, value = args[1], (args[2] if len(args) > 2 else None)
        if what == "same":
            return 0 if raw == Path(value).read_bytes() else 1
        if what == "casetext":
            return 0 if json.loads(raw)["text"] == case(value)["transcript"] else 1
        if what == "errcode":
            return 0 if json.loads(raw)["error"]["code"] == value else 1
        env = json.loads(raw)
        if what == "status":
            return 0 if env["status"] == value else 1
        if what == "incomplete":
            return 0 if env["status"] == "incomplete" and env["incomplete_details"]["reason"] == "max_output_tokens" else 1
        if what == "part":
            return 0 if any(p["type"] == value for p in env["output"][0]["content"]) else 1
        text = envelope_text(raw)
        if what == "notjson":
            try:
                json.loads(text)
            except ValueError:
                return 0
            return 1
        data = json.loads(text)
        if what == "keys":
            return 0 if sorted(data) == sorted(value.split(",")) else 1
        if what == "empty":  # a generic round 1 finds nothing
            return 0 if all(data[k] == [] for k in ("events", "tasks", "changes")) and env["status"] == "completed" else 1
        if what == "changes":
            return 0 if len(data["changes"]) == int(value) and all(c["matches"] == [] and not c["clear"] for c in data["changes"]) else 1
        if what == "resolution":
            return 0 if data["resolution"] == value else 1
        if what == "due":
            return 0 if data["tasks"][0]["due_date"] == value else 1
        if what == "until":
            return 0 if data["tasks"][0]["repeat"]["until_date"] == value else 1
        if what == "new_date":
            return 0 if data["changes"][0]["new_date"] == value else 1
        if what == "match":
            return 0 if data["matches"] == ([] if value == "null" else [int(n) for n in value.split(",")]) else 1
    return 2


sys.exit(main(sys.argv))
EOF
org_py() { python3 -I "$tmp/org.py" "$here/../.." "$@"; }

python3 "$here/fakeservice.py" --listen 127.0.0.1 --port 0 \
    --tls-cert "$tmp/pki/server.local.pem" --tls-key "$tmp/pki/server.local.key" \
    --api-key "$key" --max-bytes 10000000 --stall-secs 30 --map r0000124=err_500 \
    --map r0000200=case-023 \
    --control "$tmp/control" --slow-kbps 2000 \
    --org-map 002=500 --org-map 023.follow_up=429-slow-down --org-map answer=answer-unclear \
    --org-control "$tmp/orgcontrol" --org-delay-secs 1 \
    >"$tmp/server.log" 2>&1 &
server_pid=$!
port=""
for _ in $(seq 50); do
    port="$(sed -n 's/.* listening .*port=\([0-9]*\).*/\1/p' "$tmp/server.log")"
    [ -n "$port" ] && break
    sleep 0.1
done
[ -n "$port" ] || { echo "server did not start"; cat "$tmp/server.log"; exit 1; }
base="https://127.0.0.1:$port"
ca=(--cacert "$tmp/pki/ca.local.pem")

post() { # post <file-name> [extra curl args...]: multipart upload of the small WAV
    local name="$1"
    shift
    curl -sS "${ca[@]}" -o "$tmp/body" -D "$tmp/headers" -w '%{http_code}' \
        -H "Authorization: Bearer $key" -F model=gpt-transcribe \
        -F "file=@$tmp/small.wav;filename=$name;type=audio/wav" "$@" "$base/v1/audio/transcriptions"
}

expect_fixture() { # expect_fixture <fixture-name> <status-got> <body-file> <headers-file>
    local file="$fixtures/$1.http" want ok=0
    want="$(sed -n '1s#^HTTP/1.1 \([0-9]*\).*#\1#p' "$file")"
    [ "$2" = "$want" ] || ok=1
    diff <(awk 'b{print} /^$/ && !b{b=1}' "$file" | head -c -1) "$3" >/dev/null || ok=1
    retry="$(sed -n 's/^Retry-After: *//p' "$file")"
    if [ -n "$retry" ]; then
        grep -qi "^Retry-After: *$retry" "$4" || ok=1
    fi
    return "$ok"
}

for file in "$fixtures"/*.http; do
    name="$(basename "$file" .http)"
    case "$name" in
    models_*)
        got="$(curl -sS "${ca[@]}" -o "$tmp/body" -D "$tmp/headers" -w '%{http_code}' \
            -H "Authorization: Bearer $key" -H "X-Fake-Scenario: $name" "$base/v1/models")"
        ;;
    *) got="$(post "$name.wav")" ;;
    esac
    expect_fixture "$name" "$got" "$tmp/body" "$tmp/headers"
    check "scenario $name -> $got" $?
done

# The key: GET /v1/models answers 200 or 401 by the expected key.
got="$(curl -sS "${ca[@]}" -o "$tmp/body" -w '%{http_code}' -H "Authorization: Bearer $key" "$base/v1/models")"
check "GET /v1/models with the key -> $got" "$([ "$got" = 200 ] && echo 0 || echo 1)"
got="$(curl -sS "${ca[@]}" -o "$tmp/body" -w '%{http_code}' -H "Authorization: Bearer wrong" "$base/v1/models")"
check "GET /v1/models with a wrong key -> $got" "$([ "$got" = 401 ] && echo 0 || echo 1)"
got="$(curl -sS "${ca[@]}" -o "$tmp/body" -w '%{http_code}' "$base/v1/models")"
check "GET /v1/models without a key -> $got" "$([ "$got" = 401 ] && echo 0 || echo 1)"
got="$(curl -sS "${ca[@]}" -o "$tmp/body" -w '%{http_code}' -H "Authorization: Bearer wrong" \
    -F model=gpt-transcribe -F "file=@$tmp/small.wav;filename=R0000123.WAV" "$base/v1/audio/transcriptions")"
check "POST with a wrong key -> $got" "$([ "$got" = 401 ] && echo 0 || echo 1)"

# Which answer: the default, a --map entry, the header, the file name.
got="$(post R0000123.WAV)"
expect_fixture ok_text_fr "$got" "$tmp/body" "$tmp/headers"
check "default scenario text for R0000123.WAV -> $got" $?
got="$(post R0000124.WAV)"
expect_fixture err_500 "$got" "$tmp/body" "$tmp/headers"
check "--map R0000124=err_500 -> $got" $?
got="$(post R0000123.WAV -H 'X-Fake-Scenario: 429-slow-down')"
expect_fixture err_429_slow_down "$got" "$tmp/body" "$tmp/headers"
check "header X-Fake-Scenario with an alias -> $got" $?

# The control file: read at every request, below the header and --map; no file or an unknown name changes nothing.
got="$(post R0000123.WAV)"
expect_fixture ok_text_fr "$got" "$tmp/body" "$tmp/headers"
check "no control file: the default scenario -> $got" $?
echo 500 >"$tmp/control"
got="$(post R0000123.WAV)"
expect_fixture err_500 "$got" "$tmp/body" "$tmp/headers"
check "control file '500' -> $got" $?
got="$(post R0000124.WAV)"
expect_fixture err_500 "$got" "$tmp/body" "$tmp/headers"
echo empty >"$tmp/control"
got="$(post R0000124.WAV)"
expect_fixture err_500 "$got" "$tmp/body" "$tmp/headers"
check "--map wins over the control file -> $got" $?
echo no-such-scenario >"$tmp/control"
got="$(post R0000123.WAV)"
expect_fixture ok_text_fr "$got" "$tmp/body" "$tmp/headers"
check "an unknown name in the control file is ignored -> $got" $?
echo slow >"$tmp/control"
got="$(post R0000123.WAV)"
expect_fixture ok_text_fr "$got" "$tmp/body" "$tmp/headers"
check "control file 'slow' reads slowly, then answers text -> $got" $?
grep -q 'scenario=slow .*status=200' "$tmp/server.log"
check "the log names the slow scenario" $?
rm -f "$tmp/control"

# digest: the text names the audio of the part (bytes and the SHA-256 after the 44-byte header).
got="$(post R0000129.WAV -H 'X-Fake-Scenario: digest')"
want="audio=32000 sha=$(head -c 32000 /dev/zero | sha256sum | cut -c1-12)"
grep -q "\"text\": \"$want\"" "$tmp/body"
rc=$?
[ "$got" = 200 ] || rc=1
check "scenario digest: '$want' -> $got" "$rc"

# The upload is checked: model, file part, size.
got="$(curl -sS "${ca[@]}" -o "$tmp/body" -w '%{http_code}' -H "Authorization: Bearer $key" \
    -F model=whisper-1 -F "file=@$tmp/small.wav;filename=R0000125.WAV" "$base/v1/audio/transcriptions")"
check "wrong model -> $got" "$([ "$got" = 400 ] && echo 0 || echo 1)"
got="$(curl -sS "${ca[@]}" -o "$tmp/body" -w '%{http_code}' -H "Authorization: Bearer $key" \
    -F model=gpt-transcribe "$base/v1/audio/transcriptions")"
check "no file part -> $got" "$([ "$got" = 400 ] && echo 0 || echo 1)"
got="$(curl -sS "${ca[@]}" -o "$tmp/body" -w '%{http_code}' -H "Authorization: Bearer $key" \
    -F model=gpt-transcribe -F "file=@$tmp/big12.bin;filename=R0000126.WAV" "$base/v1/audio/transcriptions")"
check "12 MB over --max-bytes 10 MB -> $got" "$([ "$got" = 413 ] && echo 0 || echo 1)"
got="$(curl -sS "${ca[@]}" -o "$tmp/body" -w '%{http_code}' -H "Authorization: Bearer $key" \
    -F model=gpt-transcribe -F "file=@$tmp/big8.bin;filename=R0000127.WAV" "$base/v1/audio/transcriptions")"
check "8 MB upload accepted -> $got" "$([ "$got" = 200 ] && echo 0 || echo 1)"

# Two requests on one connection (keep-alive; the client sends no `Connection: close` here).
reuse="$(curl -sS "${ca[@]}" -o /dev/null -w '%{num_connects}\n' -H "Authorization: Bearer $key" "$base/v1/models" \
    --next "${ca[@]}" -sS -o /dev/null -w '%{num_connects}\n' -H "Authorization: Bearer $key" "$base/v1/models" | tr '\n' ' ')"
check "keep-alive: new connections per request '$reuse'" "$([ "$reuse" = '1 0 ' ] && echo 0 || echo 1)"

# The stalls end only by the client's timeout (curl exit 28).
post stall.wav --max-time 3 >/dev/null 2>&1
rc=$?
check "scenario stall: the client times out (curl exit $rc)" "$([ $rc -eq 28 ] && echo 0 || echo 1)"
curl -sS "${ca[@]}" -o /dev/null --max-time 3 -H "Authorization: Bearer $key" -H 'X-Fake-Scenario: stall' "$base/v1/models" >/dev/null 2>&1
rc=$?
check "GET /v1/models stall: the client times out (curl exit $rc)" "$([ $rc -eq 28 ] && echo 0 || echo 1)"
curl -sS "${ca[@]}" -o /dev/null --max-time 3 -H "Authorization: Bearer $key" \
    -H 'X-Fake-Scenario: stall-read' -F model=gpt-transcribe -F "file=@$tmp/big8.bin;filename=R0000128.WAV" \
    "$base/v1/audio/transcriptions" >/dev/null 2>&1
rc=$?
check "scenario stall-read: the upload stalls (curl exit $rc)" "$([ $rc -eq 28 ] && echo 0 || echo 1)"

# POST /v1/responses, the language model of the organiser.
answers="$here/../evalset/answers/gpt-6-luna-none"
org() { # org <body-file> [extra curl args...]: POST to /v1/responses; the status on stdout, the answer in $tmp/body
    local file="$1"
    shift
    curl -sS "${ca[@]}" -o "$tmp/body" -D "$tmp/headers" -w '%{http_code}' \
        -H "Authorization: Bearer $key" -H 'Content-Type: application/json' \
        --data-binary @"$file" "$@" "$base/v1/responses"
}
sees() { # sees <description> <status-got> <status-want> <check args...>: the status and a property of the answer
    local desc="$1" got="$2" want="$3" rc=0
    shift 3
    [ "$got" = "$want" ] || rc=1
    [ "$#" -eq 0 ] || org_py check "$tmp/body" "$@" || rc=1
    check "$desc -> $got" "$rc"
}
for kind in 001 002 023 029 004; do org_py round1 "$kind" >"$tmp/r1_$kind.json"; done
org_py follow_up 023 >"$tmp/fu_023.json"
org_py follow_up 029 >"$tmp/fu_029.json"
org_py answer >"$tmp/answer.json"
org_py round1 001 'A memo that is in no case of the set.' >"$tmp/r1_unknown.json"

got="$(org "$tmp/r1_001.json")"
sees "recorded answer of case 001, as stored" "$got" 200 same "$answers/001.round1.json"
got="$(org "$tmp/r1_004.json")"
sees "case 004 has the transcript of case 003 and its own answer" "$got" 200 same "$answers/004.round1.json"
got="$(org "$tmp/r1_unknown.json")"
sees "no case: a valid answer that finds nothing" "$got" 200 empty
got="$(org "$tmp/r1_unknown.json")"
sees "generic round 1 has the schema's keys" "$got" 200 keys language,title,summary,tags,people,projects,events,tasks,changes
got="$(org "$tmp/r1_029.json")"
got="$(org "$tmp/fu_029.json")"
sees "follow-up of case 029 (its round 1 came last), as stored" "$got" 200 same "$answers/029.follow_up.json"

# --org-map: per memo and per round, then the header, the control file and the default.
got="$(org "$tmp/r1_002.json")"
expect_fixture err_500 "$got" "$tmp/body" "$tmp/headers"
check "--org-map 002=500 for the round 1 of case 002 -> $got" $?
got="$(org "$tmp/r1_023.json")"
sees "--org-map 023.follow_up=... leaves the round 1 of case 023" "$got" 200 same "$answers/023.round1.json"
got="$(org "$tmp/fu_023.json")"
expect_fixture err_429_slow_down "$got" "$tmp/body" "$tmp/headers"
check "--org-map 023.follow_up=429-slow-down for the follow-up of case 023 -> $got" $?
got="$(org "$tmp/answer.json")"
sees "--org-map answer=answer-unclear" "$got" 200 resolution unclear
got="$(org "$tmp/r1_002.json" -H 'X-Fake-Scenario: generic')"
sees "the header beats --org-map" "$got" 200 empty
echo refusal >"$tmp/orgcontrol"
got="$(org "$tmp/r1_001.json")"
sees "control file 'refusal'" "$got" 200 part refusal
got="$(org "$tmp/r1_002.json")"
expect_fixture err_500 "$got" "$tmp/body" "$tmp/headers"
check "--org-map wins over the control file -> $got" $?
echo no-such-scenario >"$tmp/orgcontrol"
got="$(org "$tmp/r1_001.json")"
sees "an unknown name in the control file is ignored" "$got" 200 same "$answers/001.round1.json"

# The scripts.
for script in incomplete refusal bad-json wrong-shape schema-400 generic answer-resolve answer-both answer-drop answer-unclear; do
    got="$(org "$tmp/r1_001.json" -H "X-Fake-Scenario: $script")"
    case "$script" in
    incomplete) sees "script $script" "$got" 200 incomplete ;;
    refusal) sees "script $script" "$got" 200 part refusal ;;
    bad-json) sees "script $script" "$got" 200 notjson ;;
    wrong-shape) sees "script $script" "$got" 200 keys result ;;
    schema-400) sees "script $script" "$got" 400 errcode invalid_json_schema ;;
    generic) sees "script $script" "$got" 200 empty ;;
    answer-resolve) sees "script $script" "$got" 200 resolution resolve ;;
    answer-both) sees "script $script" "$got" 200 resolution resolve ;;
    answer-drop) sees "script $script" "$got" 200 resolution drop ;;
    answer-unclear) sees "script $script" "$got" 200 resolution unclear ;;
    esac
done
got="$(org "$tmp/answer.json" -H 'X-Fake-Scenario: answer-resolve')"
sees "an answer round resolved to candidate 1" "$got" 200 match 1
got="$(org "$tmp/answer.json" -H 'X-Fake-Scenario: answer-both')"
sees "an answer round resolved to candidates 1 and 2 (\"both\")" "$got" 200 match 1,2
python3 -I - "$here" <<'EOF'
import sys

sys.path.insert(0, sys.argv[1])
import orgfake

raw = b'{"a":"{{rec+6m:time}}","b":"{{rec+60m:date}}","c":"{{rec+1h:time}}","d":"{{rec-10m:time}}"}'
want = b'{"a":"00:04","b":"2026-11-01","c":"00:58","d":"23:48"}'
sys.exit(0 if orgfake.fill_times(raw, "2026-10-31 23:58") == want else 1)
EOF
check "time holes {{rec+Nm:time}} are filled from the recording time, across midnight" $?
python3 -I -c 'import sys; sys.path.insert(0, sys.argv[1]); import orgfake; sys.exit(0 if orgfake.fill_times(b"{{rec+6m:time}}", None) == b"{{rec+6m:time}}" else 1)' "$here"
check "time holes stay as they are without a recording time" $?
python3 -I - "$here" <<'EOF'
import sys

sys.path.insert(0, sys.argv[1])
import orgfake

user = "Changes:\n0. done · \"the milk\" · open tasks\n\nOpen tasks:\n1. Call the dentist · Inbox · due 2026-10-23\n2. Buy Milk · Inbox · no date\n3. Buy oat milk · Inbox · no date\n"
raw = b'{"matches":[],"possible":[\\"{{pick:milk}}\\"],"x":[\\"{{pick:nothing}}\\"]}'
want = b'{"matches":[],"possible":[[2,3]],"x":[[]]}'
sys.exit(0 if orgfake.fill_picks(raw, user) == want else 1)
EOF
check "pick holes {{pick:word}} become the positions of the candidates with that word" $?
got="$(org "$tmp/fu_023.json" -H 'X-Fake-Scenario: generic')"
sees "generic follow-up: one unmatched verdict per change" "$got" 200 changes 1
got="$(org "$tmp/answer.json" -H 'X-Fake-Scenario: generic')"
sees "generic answer round: drop" "$got" 200 resolution drop
for file in "$fixtures"/*.http; do # every status and code of the fixtures, as the transcription loop does
    name="$(basename "$file" .http)"
    case "$name" in models_*) continue ;; esac
    got="$(org "$tmp/r1_001.json" -H "X-Fake-Scenario: $name")"
    expect_fixture "$name" "$got" "$tmp/body" "$tmp/headers"
    check "organising scenario $name -> $got" $?
done
for alias in 429-rate 429-slow-down 429-quota 429-credit 429-org-spend 429-project-spend 429-org-usage 500 503 401; do
    got="$(org "$tmp/r1_001.json" -H "X-Fake-Scenario: $alias")"
    want="$(case "$alias" in 500) echo 500 ;; 503) echo 503 ;; 401) echo 401 ;; *) echo 429 ;; esac)"
    check "organising alias $alias -> $got" "$([ "$got" = "$want" ] && echo 0 || echo 1)"
done

# delay answers recorded after --org-delay-secs; the stall ends only by the client's timeout.
echo delay >"$tmp/orgcontrol"
start=$(date +%s.%N)
got="$(org "$tmp/r1_001.json")"
secs="$(awk -v s="$start" -v e="$(date +%s.%N)" 'BEGIN { printf "%.2f", e - s }')"
sees "script delay answers the recorded answer" "$got" 200 same "$answers/001.round1.json"
awk -v s="$secs" 'BEGIN { exit !(s >= 0.9) }'
check "script delay waited about 1 s (${secs} s)" $?
echo stall >"$tmp/orgcontrol"
org "$tmp/r1_001.json" --max-time 3 >/dev/null 2>&1
rc=$?
check "script stall: the client times out (curl exit $rc)" "$([ $rc -eq 28 ] && echo 0 || echo 1)"
rm -f "$tmp/orgcontrol"

# The request is checked like the service would.
got="$(curl -sS "${ca[@]}" -o "$tmp/body" -w '%{http_code}' -H 'Authorization: Bearer wrong' \
    -H 'Content-Type: application/json' --data-binary @"$tmp/r1_001.json" "$base/v1/responses")"
check "organising request with a wrong key -> $got" "$([ "$got" = 401 ] && echo 0 || echo 1)"
org_py badmodel >"$tmp/bad.json"
got="$(org "$tmp/bad.json")"
check "organising request with another model -> $got" "$([ "$got" = 400 ] && echo 0 || echo 1)"
org_py store >"$tmp/bad.json"
got="$(org "$tmp/bad.json")"
check "organising request with store true -> $got" "$([ "$got" = 400 ] && echo 0 || echo 1)"
echo '{"model": "gpt-6-luna"}' >"$tmp/bad.json"
got="$(org "$tmp/bad.json")"
check "organising request without input and schema -> $got" "$([ "$got" = 400 ] && echo 0 || echo 1)"
echo 'not json' >"$tmp/bad.json"
got="$(org "$tmp/bad.json")"
check "organising request that is not JSON -> $got" "$([ "$got" = 400 ] && echo 0 || echo 1)"
got="$(curl -sS "${ca[@]}" -o "$tmp/body" -w '%{http_code}' -H "Authorization: Bearer $key" \
    -H 'Content-Type: text/plain' --data-binary @"$tmp/r1_001.json" "$base/v1/responses")"
check "organising request that is not application/json -> $got" "$([ "$got" = 400 ] && echo 0 || echo 1)"
got="$(curl -sS "${ca[@]}" -o "$tmp/body" -w '%{http_code}' -H "Authorization: Bearer $key" \
    -H 'Content-Type: application/json' --data-binary @"$tmp/r1_001.json" "$base/v1/responses/extra")"
check "unknown path under /v1/responses -> $got" "$([ "$got" = 404 ] && echo 0 || echo 1)"

# Servers of their own, without TLS and without the main server's --org-map entries.
start_plain() { # start_plain <log> [fakeservice args...]: sets $plain_pid and $plain_port
    local log="$1"
    shift
    python3 "$here/fakeservice.py" --no-tls --listen 127.0.0.1 --port 0 "$@" >"$log" 2>&1 &
    plain_pid=$!
    plain_port=""
    for _ in $(seq 50); do
        plain_port="$(sed -n 's/.* listening .*port=\([0-9]*\).*/\1/p' "$log")"
        [ -n "$plain_port" ] && break
        sleep 0.1
    done
}

# Every case's round 1 and follow-up gets its stored answer, byte for byte.
start_plain "$tmp/server2.log"
got="$(org_py replay "http://127.0.0.1:$plain_port/v1/responses" "$tmp/pki/ca.local.pem" "$key")"
check "all stored answers served as recorded ($got)" $?
kill "$plain_pid" 2>/dev/null

# The n-th request has its own key (--org-map nN).
start_plain "$tmp/server3.log" --org-map n2=500
codes=""
for _ in 1 2 3; do
    codes="$codes$(curl -sS -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $key" \
        -H 'Content-Type: application/json' --data-binary @"$tmp/r1_001.json" "http://127.0.0.1:$plain_port/v1/responses") "
done
kill "$plain_pid" 2>/dev/null
check "--org-map n2=500: the second request fails ('$codes')" "$([ "$codes" = '200 500 200 ' ] && echo 0 || echo 1)"

# The answer is checked against the schema the request carried (the device's own,
# round1.json), mismatches are logged with the case and the first failing path, and --org-schema decides what follows.
for mode in fits breaks unknown; do org_py round1_real 032 "$mode" >"$tmp/real_$mode.json"; done
got="$(org "$tmp/real_fits.json")"
sees "a recorded answer that fits the device's schema is served" "$got" 200 same "$answers/032.round1.json"
grep -q 'request method=POST path=/v1/responses .* case=032 .* schema=ok' "$tmp/server.log"
check "the log says schema=ok for it" $?
org_py round1_real 001 breaks >"$tmp/real_001.json"
got="$(org "$tmp/real_001.json")"
sees "--org-schema serve (the default): an answer that breaks the schema is served as stored" "$got" 200 same "$answers/001.round1.json"
grep -q 'org-schema round=round1 case=001 scenario=recorded at=\$.title errors=1 action=served' "$tmp/server.log"
check "and logged with the case and the first failing path" $?
grep -q 'request method=POST path=/v1/responses .* case=001 .* schema=mismatch schema_at=\$.title schema_errors=1 schema_action=served' "$tmp/server.log"
check "the request line carries the verdict too" $?
got="$(org "$tmp/real_unknown.json")"
sees "a schema with a keyword the checker lacks is served, not judged" "$got" 200 same "$answers/032.round1.json"
grep -q 'request method=POST path=/v1/responses .* case=032 .* schema=unsupported' "$tmp/server.log"
check "and the log says schema=unsupported" $?
start_plain "$tmp/server4.log" --org-schema reject
got="$(curl -sS -o "$tmp/body" -w '%{http_code}' -H "Authorization: Bearer $key" -H 'Content-Type: application/json' \
    --data-binary @"$tmp/real_001.json" "http://127.0.0.1:$plain_port/v1/responses")"
sees "--org-schema reject: the same request gets the 400 of schema-400" "$got" 400 errcode invalid_json_schema
got="$(curl -sS -o "$tmp/body" -w '%{http_code}' -H "Authorization: Bearer $key" -H 'Content-Type: application/json' \
    --data-binary @"$tmp/real_fits.json" "http://127.0.0.1:$plain_port/v1/responses")"
sees "--org-schema reject: an answer that fits is served" "$got" 200 same "$answers/032.round1.json"
got="$(curl -sS -o "$tmp/body" -w '%{http_code}' -H "Authorization: Bearer $key" -H 'Content-Type: application/json' \
    -H 'X-Fake-Scenario: wrong-shape' --data-binary @"$tmp/real_001.json" "http://127.0.0.1:$plain_port/v1/responses")"
sees "--org-schema reject: a script that is broken on purpose is not judged" "$got" 200 keys result
kill "$plain_pid" 2>/dev/null
grep -q 'org-schema round=round1 case=001 scenario=recorded at=\$.title errors=1 action=rejected' "$tmp/server4.log"
check "the log says action=rejected" $?
! grep -q 'scenario=wrong-shape .* schema=' "$tmp/server4.log"
check "and has no verdict for the script that is broken on purpose" $?
python3 "$here/fakeservice.py" --org-schema maybe >/dev/null 2>&1
rc=$?
check "--org-schema refuses a value other than serve and reject (exit $rc)" "$([ $rc -eq 2 ] && echo 0 || echo 1)"

# The fallback. A memo whose transcript is a case's but whose projects and recording
# time differ is answered with that case's answer; without Organiser.identify's `by_transcript` fallback it would get
# the generic empty answer, and this case fails.
org_py round1_other 032 >"$tmp/other.json"
got="$(org "$tmp/other.json")"
sees "the fallback: case 032's transcript with other projects and time gets case 032's answer" "$got" 200 same "$answers/032.round1.json"

# The transcription of a memo can be the text of a case: the memo then reaches the organiser as that case.
got="$(post R0000200.WAV)"
sees "--map r0000200=case-023 transcribes the transcript of case 023" "$got" 200 casetext 023
got="$(org "$tmp/r1_023.json")"
sees "and the organiser answers that case as recorded" "$got" 200 same "$answers/023.round1.json"

# Spelling hints: the keywords[] fields are logged by value, checked like the service would.
got="$(post R0000201.WAV -F 'keywords[]=Haus' -F 'keywords[]=Garten Bau')"
check "upload with two keywords -> $got" "$([ "$got" = 200 ] && echo 0 || echo 1)"
grep -q 'file=R0000201.WAV .*keywords=2 kw=Haus,Garten_Bau' "$tmp/server.log"
check "the log has the keywords" $?
got="$(post R0000202.WAV --form-string 'keywords[]=<Haus>')"
check "a keyword with < or > -> $got" "$([ "$got" = 400 ] && echo 0 || echo 1)"
many=()
for n in $(seq 50); do many+=(-F "keywords[]=k$n"); done
got="$(post R0000204.WAV "${many[@]}")"
check "50 keywords, the device's most, are taken -> $got" "$([ "$got" = 200 ] && echo 0 || echo 1)"
many+=(-F "keywords[]=k51")
got="$(post R0000203.WAV "${many[@]}")"
check "51 keywords over --max-keywords 50 -> $got" "$([ "$got" = 400 ] && echo 0 || echo 1)"

# The certificate is checked: without the CA the client refuses (curl exit 60), never skipped.
curl -sS -o /dev/null -H "Authorization: Bearer $key" "$base/v1/models" >/dev/null 2>&1
rc=$?
check "without --cacert the certificate is refused (curl exit $rc)" "$([ $rc -eq 60 ] && echo 0 || echo 1)"

# The log has sizes and timings, never the key or a body.
grep -q 'request method=POST .*recv=' "$tmp/server.log"
check "the log has sizes and timings" $?
grep -q 'upload-start file=R0000129.WAV len=' "$tmp/server.log"
check "the log has a line when an upload starts" $?
! grep -q -e "$key" -e 'Bonjour' "$tmp/server.log"
check "the log has neither the key nor a transcript" $?
grep -q 'request method=POST path=/v1/responses len=[0-9]* recv=[0-9]* round=round1 case=001 n=[0-9]* scenario=recorded input_bytes=[0-9]* schema_bytes=[0-9]* model=gpt-6-luna effort=none max_out=500 projects=[0-9]* tags=[0-9]*' "$tmp/server.log"
check "the log has the organising request's sizes and its case" $?
grep -q 'org-start round=follow_up case=023 len=[0-9]* scenario=err_429_slow_down' "$tmp/server.log"
check "the log has a line when an organising request starts" $?
! grep -q -F -e 'laundry' -e 'invoice' -e 'accountant' -e 'no case of the set' -e 'Garten Bau' -e 'dentist' "$tmp/server.log"
check "the log has no transcript, title or phrase of the organiser" $?

# --org-shift-dates moves a recorded round-1 answer by whole weeks to the request's own recording day.
python3 "$here/fakeservice.py" --listen 127.0.0.1 --port 0 \
    --tls-cert "$tmp/pki/server.local.pem" --tls-key "$tmp/pki/server.local.key" \
    --api-key "$key" --org-shift-dates >"$tmp/shift.log" 2>&1 &
shift_pid=$!
sport=""
for _ in $(seq 50); do
    sport="$(sed -n 's/.* listening .*port=\([0-9]*\).*/\1/p' "$tmp/shift.log")"
    [ -n "$sport" ] && break
    sleep 0.1
done
[ -n "$sport" ] || { echo "shift server did not start"; cat "$tmp/shift.log"; exit 1; }
base="https://127.0.0.1:$sport"
org_py round1_at 032 '2026-10-22 09:00' >"$tmp/at_same.json"
org_py round1_at 032 '2026-10-27 14:05' >"$tmp/at_late.json"
org_py round1_at 032 '2026-10-30 14:05' >"$tmp/at_later.json"
org_py round1_at 027 '2026-10-27 14:05' >"$tmp/at_027.json"
got="$(org "$tmp/at_same.json")"
sees "--org-shift-dates: a request recorded on the case's day gets the answer as stored" "$got" 200 same "$answers/032.round1.json"
got="$(org "$tmp/at_late.json")"
sees "--org-shift-dates: recorded 2026-10-27 (case 2026-10-22): first Monday moves 7 days to 2026-11-02" "$got" 200 due 2026-11-02
sees "--org-shift-dates: the end of the series moves with it" 200 200 until 2027-01-01
got="$(org "$tmp/at_later.json")"
sees "--org-shift-dates: recorded 2026-10-30 (8 days late): 14 days, to 2026-11-09" "$got" 200 due 2026-11-09
got="$(org "$tmp/at_027.json")"
sees "--org-shift-dates: the new date of a change moves too (Monday 2026-10-26 to 2026-11-02)" "$got" 200 new_date 2026-11-02
kill "$shift_pid" 2>/dev/null
grep -q 'shift_days=7' "$tmp/shift.log"
check "the log says how far the dates moved" $?

# POST /outlet, the user's n8n webhook (outletfake.py): checked requests, a record, scripted answers.
cat >"$tmp/outlet.py" <<'EOF'
import copy, json, sys
from pathlib import Path

repo, cmd, args = Path(sys.argv[1]), sys.argv[2], sys.argv[3:]
sys.path.insert(0, str(repo / "tools/fakeservice"))
import outletfake as of

EX = repo / "docs/outlet/examples"


def example(name):
    return json.loads((EX / name).read_text(encoding="utf-8"))


def put(path, data):
    Path(path).write_text(json.dumps(data), encoding="utf-8")


def errors_of(schema, value):
    return of.check(schema, value)


def unit():
    """The port of validate.rs: the same cases, then every published example against its schema."""
    bad = []

    def want(what, ok):
        if not ok:
            bad.append(what)

    def mentions(errors, text):
        return any(text in e for e in errors)

    schema = {"type": "integer"}
    want("integer", not errors_of(schema, 3) and mentions(errors_of(schema, "3"), "string where integer"))
    want("a fraction is no integer", mentions(errors_of(schema, 3.5), "number where integer"))
    want("true is no integer", mentions(errors_of(schema, True), "boolean where integer"))
    nullable = {"type": ["string", "null"]}
    want("nullable", not errors_of(nullable, None) and errors_of(nullable, 1))
    obj = {"type": "object", "properties": {"a": {"type": "string"}, "b": {"type": "integer"}}, "required": ["a"],
           "additionalProperties": False}
    want("required", mentions(errors_of(obj, {}), "a is missing"))
    want("extra key", mentions(errors_of(obj, {"a": "x", "c": 1}), "c is not in the schema"))
    want("property type", mentions(errors_of(obj, {"a": "x", "b": "1"}), "$.b: string where integer"))
    want("const", not errors_of({"const": 1}, 1) and errors_of({"const": 1}, 2) and errors_of({"const": 1}, True)
         and errors_of({"const": 1}, 1.0))
    e = {"type": ["string", "null"], "enum": ["a", None]}
    want("enum", not errors_of(e, None) and not errors_of(e, "a") and mentions(errors_of(e, "b"), "is none of"))
    arr = {"type": "array", "items": {"type": "integer"}}
    want("items", not errors_of(arr, [1, 2]) and mentions(errors_of(arr, [1, "x"]), "$[1]"))
    one = {"oneOf": [{"type": "integer"}, {"type": "number"}]}
    want("oneOf", mentions(errors_of(one, 1), "2 of 2") and not errors_of(one, 1.5) and mentions(errors_of(one, "x"), "0 of 2"))
    anyof = {"anyOf": [{"type": "integer"}, {"type": "number"}]}
    want("anyOf", not errors_of(anyof, 1) and errors_of(anyof, "x"))
    cond = {"type": "object", "allOf": [{"if": {"properties": {"k": {"enum": ["a"]}}, "required": ["k"]},
                                         "then": {"properties": {"v": {"type": "integer"}}, "required": ["v"]}}]}
    want("if/then", not errors_of(cond, {"k": "b"}) and not errors_of(cond, {"k": "a", "v": 1})
         and mentions(errors_of(cond, {"k": "a"}), "v is missing") and errors_of(cond, {"k": "a", "v": "x"}))
    ref = {"$defs": {"n": {"type": "integer"}}, "type": "object", "properties": {"a": {"$ref": "#/$defs/n", "const": 3}}}
    want("$ref with a sibling", not errors_of(ref, {"a": 3}) and errors_of(ref, {"a": 4}) and errors_of(ref, {"a": "3"}))
    date = {"type": "string", "format": "date"}
    want("date", not errors_of(date, "2026-10-23")
         and all(errors_of(date, b) for b in ("2026-13-01", "2026-10-32", "26-10-23", "2026-10-2x", "2026/10/23", "")))
    instant = {"type": "string", "format": "date-time"}
    want("date-time good", not any(errors_of(instant, g) for g in
                                   ("2026-11-01T14:02:11Z", "2026-11-01T15:02:11+01:00", "2026-11-01T09:32:11-04:30")))
    want("date-time bad", all(errors_of(instant, b) for b in
                              ("2026-11-01T14:02:11", "2026-11-01 14:02:11Z", "2026-11-01T24:02:11Z", "2026-11-01T14:60:11Z",
                               "2026-11-01T14:02:11+0100", "2026-11-01", "yesterday")))
    try:
        of.lint({"pattern": "x"})
        want("an unknown keyword stops the fake", False)
    except of.SchemaError as error:
        want("the unknown keyword is named", "keyword pattern" in str(error))
    schemas = of.load_schemas(repo / "docs/outlet/schema")
    for path in sorted(EX.glob("*.json")):
        name = path.name.split(".")[0]
        found = errors_of(schemas[name], json.loads(path.read_text(encoding="utf-8")))
        want(f"example {path.name} against {name}: {found[:2]}", not found)
    mutated = example("request.delivery.json")
    del mutated["device"]
    mutated["events"][0]["dropped"] = "forty"
    found = errors_of(schemas["request"], mutated)
    want("a mutated request fails", mentions(found, "device is missing") and len(found) > 1)
    print("; ".join(bad))
    return 1 if bad else 0


def wrap():  # wrap <out> <event example> [badkind|noid|dup]: a delivery holding that example event
    out, name = args[0], args[1]
    mutation = args[2] if len(args) > 2 else ""
    request = example("request.delivery.json")
    event = example(name)
    if mutation == "badkind":
        event["kind"] = "memo.sung"
    if mutation == "noid":
        del event["id"]
    request["events"] = [event, copy.deepcopy(event)] if mutation == "dup" else [event]
    put(out, request)
    return 0


def mutate():  # mutate <out> <what>: the delivery example with something wrong
    out, what = args
    request = example("request.delivery.json")
    if what == "format":
        request["format"] = 2
        del request["events"][2]["id"]
    elif what == "date":
        request["sent"] = "yesterday"
    put(out, request)
    return 0


def pull_after():  # pull_after <out> <batch>
    request = example("request.pull.json")
    request["pull"]["after"] = args[1]
    put(args[0], request)
    return 0


def meta():  # meta <out> <what>
    data = example("audio_meta.memo.json")
    if args[1] == "no-length":
        del data["length_s"]
    elif args[1] == "memo":
        data["memo"] = "R0000999"
    elif args[1] == "r124":
        data["memo"] = "R0000124"
    put(args[0], data)
    return 0


def walk(value, path):
    for part in path.split(".") if path else []:
        value = value[int(part)] if isinstance(value, list) else value[part]
    return value


def rec():  # rec <jsonl> <line|last> <path> <op> [value]
    lines = Path(args[0]).read_text(encoding="utf-8").splitlines()
    line = json.loads(lines[-1] if args[1] == "last" else lines[int(args[1]) - 1])
    path, op = args[2], args[3]
    value = args[4] if len(args) > 4 else None
    if op == "absent":
        try:
            walk(line, path)
        except (KeyError, IndexError):
            return 0
        return 1
    got = walk(line, path)
    if op == "eq":
        return 0 if json.dumps(got, sort_keys=True) == json.dumps(json.loads(value), sort_keys=True) else 1
    if op == "len":
        return 0 if len(got) == int(value) else 1
    if op == "has":  # a substring of the text, or of one item of a list
        return 0 if any(value in str(item) for item in (got if isinstance(got, list) else [got])) else 1
    return 2


sys.exit({"unit": unit, "wrap": wrap, "mutate": mutate, "pull_after": pull_after, "meta": meta, "rec": rec}[cmd]())
EOF
outlet_py() { python3 -I "$tmp/outlet.py" "$here/../.." "$@"; }
docs="$here/../../docs/outlet/examples"
otoken="outlet-token-0123456789"
orec="$tmp/outlet.jsonl"
oca=(--cacert "$tmp/pki/ca.local.pem")

msg="$(outlet_py unit)"
check "the checker port and every published example against its schema${msg:+ ($msg)}" $?

out() { # out <kind> <body-file> [extra curl args]: a JSON request as the device sends it; status on stdout, answer in $tmp/obody
    local kind="$1" file="$2" auth=(-H "Authorization: Bearer ${otok:-$otoken}")
    shift 2
    [ "${otok:-}" = none ] && auth=()
    curl -sS "${oca[@]}" -o "$tmp/obody" -D "$tmp/oheaders" -w '%{http_code}' "${auth[@]}" \
        -H "X-Nota-Format: ${ofmt:-1}" -H "X-Nota-Kind: $kind" -H "User-Agent: ${oagent:-microNOTA/0.1}" \
        -H 'Content-Type: application/json' --data-binary @"$file" "$@" "$obase/outlet"
}
outa() { # outa <meta-file> <wav-file> <file name> [extra curl args]: an audio request
    local metafile="$1" wav="$2" name="$3"
    shift 3
    curl -sS "${oca[@]}" -o "$tmp/obody" -D "$tmp/oheaders" -w '%{http_code}' -H "Authorization: Bearer $otoken" \
        -H 'X-Nota-Format: 1' -H 'X-Nota-Kind: audio' -H 'User-Agent: microNOTA/0.1' \
        -F "meta=<$metafile;type=application/json" -F "audio=@$wav;filename=$name;type=audio/wav" "$@" "$obase/outlet"
}
last() { # last <path> <op> [value]: a property of the newest line of the record
    outlet_py rec "$orec" last "$@"
}
start_outlet() { # start_outlet <log> [fakeservice args...]: sets $outlet_pid and $outlet_port
    local log="$1"
    shift
    python3 "$here/fakeservice.py" --listen 127.0.0.1 --port 0 "$@" >"$log" 2>&1 &
    outlet_pid=$!
    outlet_port=""
    for _ in $(seq 50); do
        outlet_port="$(sed -n 's/.* listening .*port=\([0-9]*\).*/\1/p' "$log")"
        [ -n "$outlet_port" ] && break
        sleep 0.1
    done
    [ -n "$outlet_port" ] || { echo "outlet server did not start"; cat "$log"; exit 1; }
}

outlet_py wrap "$tmp/o_transcribed.json" event.memo-transcribed.json
outlet_py wrap "$tmp/o_badkind.json" event.memo-recorded.json badkind
outlet_py wrap "$tmp/o_noid.json" event.memo-recorded.json noid
outlet_py wrap "$tmp/o_dup.json" event.memo-recorded.json dup
outlet_py mutate "$tmp/o_format.json" format
outlet_py mutate "$tmp/o_date.json" date
outlet_py pull_after "$tmp/o_after19.json" b-19
cp "$docs/pull_answer.every-op.json" "$tmp/o_commands.json"
cp "$tmp/small.wav" "$tmp/o_same.wav"
(cat "$tmp/small.wav"; printf x) >"$tmp/o_other.wav"
cp "$docs/audio_meta.memo.json" "$tmp/o_meta.json"
outlet_py meta "$tmp/o_meta_nolen.json" no-length
outlet_py meta "$tmp/o_meta_memo.json" memo
outlet_py meta "$tmp/o_meta_124.json" r124

start_outlet "$tmp/outlet.log" --tls-cert "$tmp/pki/server.local.pem" --tls-key "$tmp/pki/server.local.key" \
    --outlet-token "$otoken" --outlet-record "$orec" --outlet-commands "$tmp/o_commands.json" \
    --outlet-wav "R0000123=$tmp/o_same.wav" --outlet-retry-after 2 --outlet-delay-secs 1 \
    --stall-secs 30 --max-bytes 10000000
outlet_server_pid=$outlet_pid
obase="https://127.0.0.1:$outlet_port"
[ "$(wc -c <"$orec")" -eq 0 ]
check "the record is emptied at start" $?

# The device's own request bodies, headers and token: answered, recorded, valid.
got="$(out delivery "$docs/request.delivery.json")"
check "delivery example -> $got, body $(cat "$tmp/obody")" "$([ "$got" = 200 ] && [ "$(cat "$tmp/obody")" = '{"format":1}' ] && echo 0 || echo 1)"
last valid eq true && last errors len 0 && last token eq '"match"' && last kind eq '"delivery"' && last events len 4 \
    && last events.1.outcomes len 5 && last pull_after eq '"b-18"' && last script eq '"ok"'
check "  its record: valid, no errors, four events (gap, results, two), pull.after b-18" $?
got="$(out pull "$docs/request.pull.json")"
check "pull example -> $got" "$([ "$got" = 200 ] && echo 0 || echo 1)"
last valid eq true && last events len 0 && last pull eq true && last kind eq '"pull"'
check "  its record: valid, no events, a pull" $?
got="$(out test "$docs/request.test.json")"
check "test example -> $got" "$([ "$got" = 200 ] && echo 0 || echo 1)"
last valid eq true && last pull eq false && last kind eq '"test"' && last n eq 3
check "  its record: valid, no pull, the third request" $?
got="$(out delivery "$tmp/o_transcribed.json")"
last valid eq true && last events.0.kind eq '"memo.transcribed"'
check "an event with a transcript -> $got, valid" $?
got="$(out delivery "$docs/request.delivery.json" -H 'X-Fake-Scenario: no-such-script')"
check "an unknown name in the header is ignored -> $got" "$([ "$got" = 200 ] && echo 0 || echo 1)"

# A request that fails the format is recorded as failed and still answered.
got="$(out delivery "$tmp/o_format.json")"
check "wrong format and an event without id -> $got (the exchange is not failed)" "$([ "$got" = 200 ] && echo 0 || echo 1)"
last valid eq false && last errors has '$.format' && last errors has 'events[2]' && last errors has 'id is missing'
check "  its record: valid false, the errors name the path" $?
got="$(out delivery "$tmp/o_date.json")"
last valid eq false && last errors has 'not a date-time'
check "a sent time that is no date-time -> $got, recorded as failed" $?
got="$(out delivery "$tmp/o_badkind.json")"
last valid eq false && last errors has 'events[0]' && last errors has 'is none of'
check "an event of an unknown kind -> $got, recorded as failed" $?
got="$(out delivery "$tmp/o_noid.json")"
last valid eq false && last errors has 'id is missing'
check "an event without an id -> $got, recorded as failed" $?
got="$(out delivery "$tmp/o_dup.json")"
last valid eq false && last errors has 'twice in one request'
check "the same event id twice -> $got, recorded as failed" $?
got="$(out pull "$docs/request.delivery.json")"
last valid eq false && last errors has 'differs from X-Nota-Kind'
check "type delivery under X-Nota-Kind pull -> $got, recorded as failed" $?
got="$(ofmt=2 out delivery "$docs/request.delivery.json")"
last valid eq false && last errors has 'X-Nota-Format'
check "X-Nota-Format 2 -> $got, recorded as failed" $?
got="$(oagent=curl/8 out delivery "$docs/request.delivery.json")"
last valid eq false && last errors has 'User-Agent'
check "a User-Agent that is not microNOTA/ -> $got, recorded as failed" $?
echo '[1,2]' >"$tmp/o_array.json"
got="$(out delivery "$tmp/o_array.json")"
last valid eq false && last errors has 'array where object'
check "a body that is not an object -> $got, recorded as failed" $?
echo 'not json' >"$tmp/o_text.json"
got="$(out delivery "$tmp/o_text.json" -H 'Content-Type: text/plain')"
last valid eq false && last errors has 'not JSON'
check "a body that is not JSON -> $got, recorded as failed" $?

# The token: checked first, whatever the script says; never in the record or the log.
got="$(otok=none out delivery "$docs/request.delivery.json")"
check "no Authorization header -> $got" "$([ "$got" = 401 ] && echo 0 || echo 1)"
last token eq '"missing"' && last script eq '"token"' && last valid eq true
check "  recorded as token missing" $?
got="$(otok=wrong-token-value out delivery "$docs/request.delivery.json" -H 'X-Fake-Scenario: ok')"
check "a wrong token under the script ok -> $got" "$([ "$got" = 401 ] && echo 0 || echo 1)"
last token eq '"wrong"' && last script eq '"token"' && last status eq 401
check "  recorded as token wrong" $?
! grep -q -e "$otoken" -e wrong-token-value "$orec" "$tmp/outlet.log"
check "neither the token nor a wrong one is in the record or the log" $?

# The scripts: one request each, the answer a class of plan 6.4.
got="$(out delivery "$docs/request.delivery.json" -H 'X-Fake-Scenario: no-content')"
check "script no-content -> $got, empty body" "$([ "$got" = 204 ] && [ ! -s "$tmp/obody" ] && echo 0 || echo 1)"
got="$(out delivery "$docs/request.delivery.json" -H 'X-Fake-Scenario: not-json')"
check "script not-json -> $got, text/plain" "$([ "$got" = 200 ] && grep -qi '^content-type: text/plain' "$tmp/oheaders" && echo 0 || echo 1)"
for script in 408 429 429-long 500 503 401 403 404 410 413; do
    got="$(out delivery "$docs/request.delivery.json" -H "X-Fake-Scenario: $script")"
    want="${script%%-*}"
    rc=0
    [ "$got" = "$want" ] || rc=1
    last script eq "\"$script\"" && last status eq "$want" || rc=1
    check "script $script -> $got" "$rc"
done
got="$(out delivery "$docs/request.delivery.json" -H 'X-Fake-Scenario: 429')"
grep -qi '^retry-after: 2' "$tmp/oheaders"
check "script 429 has Retry-After 2 (--outlet-retry-after)" $?
got="$(out delivery "$docs/request.delivery.json" -H 'X-Fake-Scenario: 429-long')"
grep -qi '^retry-after: 3600' "$tmp/oheaders"
check "script 429-long has Retry-After 3600" $?
got="$(out delivery "$docs/request.delivery.json" -H 'X-Fake-Scenario: 500')"
! grep -qi '^retry-after' "$tmp/oheaders"
check "script 500 has no Retry-After" $?

got="$(out delivery "$docs/request.delivery.json" -H 'X-Fake-Scenario: commands')"
cmp -s "$tmp/obody" "$tmp/o_commands.json"
check "script commands (batch b-19 after b-18) -> $got, the file as it is" "$([ "$got" = 200 ] && echo 0 || echo 1)"
last answer_schema eq '"ok"' && last answer_bytes eq "$(wc -c <"$tmp/o_commands.json")"
check "  the record says the batch fits the shape" $?
got="$(out pull "$tmp/o_after19.json" -H 'X-Fake-Scenario: commands')"
check "script commands once pull.after names the batch -> $got, plain ok" "$([ "$got" = 200 ] && [ "$(cat "$tmp/obody")" = '{"format":1}' ] && echo 0 || echo 1)"
last notes has 'b-19 is done'
check "  the record says why" $?
got="$(out pull "$tmp/o_after19.json" -H 'X-Fake-Scenario: commands-again')"
cmp -s "$tmp/obody" "$tmp/o_commands.json"
check "script commands-again serves the batch after pull.after names it -> $got" $?
got="$(out test "$docs/request.test.json" -H 'X-Fake-Scenario: commands')"
check "script commands to a test request -> $got, plain ok" "$([ "$got" = 200 ] && [ "$(cat "$tmp/obody")" = '{"format":1}' ] && echo 0 || echo 1)"
got="$(out delivery "$docs/request.delivery.json" -H 'X-Fake-Scenario: bad-commands')"
last answer_schema eq '"failed"' && last answer_errors has 'string where array'
check "script bad-commands -> $got, valid JSON, the record says the batch fails its shape" $?
got="$(out delivery "$docs/request.delivery.json" -H 'X-Fake-Scenario: oversized')"
size="$(wc -c <"$tmp/obody")"
check "script oversized -> $got, $size B over 65536" "$([ "$got" = 200 ] && [ "$size" -gt 65536 ] && echo 0 || echo 1)"
last answer_schema eq '"ok"'
check "  a valid batch, only too long" $?

out delivery "$docs/request.delivery.json" -H 'X-Fake-Scenario: drop' >/dev/null 2>&1
rc=$?
check "script drop: the connection closes without an answer (curl exit $rc)" "$([ $rc -ne 0 ] && [ $rc -ne 28 ] && echo 0 || echo 1)"
last script eq '"drop"' && last action eq '"drop"' && last status eq null && last valid eq true
check "  the request was recorded before it was dropped" $?
out delivery "$docs/request.delivery.json" -H 'X-Fake-Scenario: stall' --max-time 3 >/dev/null 2>&1
rc=$?
check "script stall: the client times out (curl exit $rc)" "$([ $rc -eq 28 ] && echo 0 || echo 1)"
last script eq '"stall"' && last action eq '"stall"'
check "  recorded before the stall" $?
start=$(date +%s.%N)
got="$(out delivery "$docs/request.delivery.json" -H 'X-Fake-Scenario: delay')"
secs="$(awk -v s="$start" -v e="$(date +%s.%N)" 'BEGIN { printf "%.2f", e - s }')"
awk -v s="$secs" 'BEGIN { exit !(s >= 0.9) }'
check "script delay answered ok after about 1 s ($got, ${secs} s)" $?

# Audio: multipart, meta and audio, byte for byte against --outlet-wav.
got="$(outa "$tmp/o_meta.json" "$tmp/small.wav" R0000123.WAV)"
check "audio R0000123 equal to the given WAV -> $got" "$([ "$got" = 200 ] && echo 0 || echo 1)"
last valid eq true && last audio_match eq true && last audio_bytes eq 32044 && last memo eq '"R0000123"' \
    && last kind eq '"audio"' && last length_s eq 95 && last audio_sha eq "\"$(sha256sum "$tmp/small.wav" | cut -c1-12)\""
check "  its record: valid, audio_match true, 32044 B, the SHA-256" $?
# The device's own framing: `nota_core::outlet::audio` builds the request on the host
# from the same WAV and meta (an ignored test writes it), and the fake compares the audio part byte
# for byte. Needs cargo; skipped without it.
if command -v cargo >/dev/null 2>&1; then
    hb="$tmp/hostbuilt"
    (cd "$here/../.." && NOTA_AUDIO_WAV="$tmp/small.wav" NOTA_AUDIO_META="$tmp/o_meta.json" NOTA_AUDIO_OUT="$hb" \
        cargo test -p nota-core --locked --lib outlet::audio::tests::host_built_request -- --ignored >"$tmp/hostbuilt.log" 2>&1)
    check "the device's multipart body built on the host ($(wc -c <"$hb/body.bin" 2>/dev/null || echo 0) B)" "$([ -s "$hb/body.bin" ] && echo 0 || echo 1)"
    got="$(curl -sS "${oca[@]}" -o "$tmp/obody" -w '%{http_code}' -H "Authorization: Bearer $otoken" -H 'X-Nota-Format: 1' \
        -H 'X-Nota-Kind: audio' -H 'User-Agent: microNOTA/0.1' -H "Content-Type: $(cat "$hb/content-type.txt" 2>/dev/null)" \
        --data-binary @"$hb/body.bin" "$obase/outlet")"
    check "the host-built audio request -> $got" "$([ "$got" = 200 ] && echo 0 || echo 1)"
    last valid eq true && last audio_match eq true && last audio_bytes eq 32044 && last memo eq '"R0000123"' \
        && last event eq '"3f9a1c22-120"' && last length_s eq 95
    check "  its record: valid, audio_match true, 32044 B, the memo and the event of the meta part" $?
else
    echo "SKIP  the device's own multipart framing (no cargo)"
fi
got="$(outa "$tmp/o_meta.json" "$tmp/o_other.wav" R0000123.WAV)"
last valid eq false && last audio_match eq false && last errors has 'differs from the given WAV'
check "audio with one byte more -> $got, recorded as failed (audio_match false)" $?
got="$(outa "$tmp/o_meta_124.json" "$tmp/o_other.wav" R0000124.WAV)"
last valid eq true && last audio_match eq null
check "audio of a memo without a given WAV -> $got, audio_match null" $?
got="$(outa "$tmp/o_meta_memo.json" "$tmp/small.wav" R0000123.WAV)"
last valid eq false && last errors has 'differs from meta.memo'
check "audio file name against meta.memo -> $got, recorded as failed" $?
got="$(outa "$tmp/o_meta_nolen.json" "$tmp/small.wav" R0000123.WAV)"
last valid eq false && last errors has 'meta: $: length_s is missing'
check "meta without length_s -> $got, recorded as failed" $?
got="$(outa "$tmp/o_meta.json" "$tmp/small.wav" R0000123.WAV -H 'X-Fake-Scenario: 413')"
check "audio under script 413 -> $got" "$([ "$got" = 413 ] && echo 0 || echo 1)"
got="$(outa "$tmp/o_meta.json" "$tmp/small.wav" R0000123.WAV -H 'X-Fake-Scenario: commands')"
check "audio under script commands -> $got, plain ok (nothing comes back)" "$([ "$got" = 200 ] && [ "$(cat "$tmp/obody")" = '{"format":1}' ] && echo 0 || echo 1)"
got="$(curl -sS "${oca[@]}" -o "$tmp/obody" -w '%{http_code}' -H "Authorization: Bearer $otoken" -H 'X-Nota-Format: 1' \
    -H 'X-Nota-Kind: audio' -H 'User-Agent: microNOTA/0.1' -F "audio=@$tmp/small.wav;filename=R0000123.WAV;type=audio/wav" "$obase/outlet")"
last valid eq false && last errors has "parts ['audio']"
check "audio without a meta part -> $got, recorded as failed" $?
got="$(curl -sS "${oca[@]}" -o "$tmp/obody" -w '%{http_code}' -H "Authorization: Bearer $otoken" -H 'X-Nota-Format: 1' \
    -H 'X-Nota-Kind: audio' -H 'User-Agent: microNOTA/0.1' -F "meta=<$tmp/o_meta.json;type=application/json" \
    -F "audio=@$tmp/big12.bin;filename=R0000123.WAV;type=audio/wav" "$obase/outlet")"
last errors has 'over --max-bytes' && last status eq 413
check "12 MB over --max-bytes 10 MB -> $got, recorded" $?

! grep -q -e plumber -e invoice "$orec" "$tmp/outlet.log"
check "the record and the log hold no text of an event" $?
grep -q 'request method=POST path=/outlet len=[0-9]* recv=[0-9]* kind=delivery n=1 events=4 token=match valid=true errors=0 script=ok status=200' "$tmp/outlet.log"
check "the log has the request's kind, events, validity, script and status" $?
last n eq "$(wc -l <"$orec")"
check "one record line per outlet request, numbered from 1 ($(wc -l <"$orec"))" $?
kill "$outlet_server_pid" 2>/dev/null

# --outlet-script, --outlet-map (kind, nN, kind.nN), --outlet-control, --outlet-bodies on a server of its own.
echo 410 >"$tmp/outcontrol"
start_outlet "$tmp/outlet2.log" --no-tls --outlet-record "$tmp/outlet2.jsonl" --outlet-script 503 \
    --outlet-map pull=ok --outlet-map delivery.n2=429-long --outlet-map n5=404 --outlet-control "$tmp/outcontrol" \
    --outlet-bodies
outlet_server_pid=$outlet_pid
obase="http://127.0.0.1:$outlet_port"
orec="$tmp/outlet2.jsonl"
oca=()
got="$(out delivery "$docs/request.delivery.json")"
check "--outlet-script 503 and the control file '410': the control file wins -> $got" "$([ "$got" = 410 ] && echo 0 || echo 1)"
rm -f "$tmp/outcontrol"
got="$(out test "$docs/request.test.json")"
check "no control file: the default script 503 -> $got" "$([ "$got" = 503 ] && echo 0 || echo 1)"
got="$(out pull "$docs/request.pull.json")"
check "--outlet-map pull=ok -> $got" "$([ "$got" = 200 ] && echo 0 || echo 1)"
got="$(out delivery "$docs/request.delivery.json")"
check "--outlet-map delivery.n2=429-long: the second delivery -> $got" "$([ "$got" = 429 ] && echo 0 || echo 1)"
grep -qi '^retry-after: 3600' "$tmp/oheaders"
check "  with Retry-After 3600" $?
got="$(out test "$docs/request.test.json")"
check "--outlet-map n5=404: the fifth request -> $got" "$([ "$got" = 404 ] && echo 0 || echo 1)"
got="$(out pull "$docs/request.pull.json" -H 'X-Fake-Scenario: 500')"
check "the header beats --outlet-map -> $got" "$([ "$got" = 500 ] && echo 0 || echo 1)"
last body.type eq '"pull"' && last body.pull.after eq '"b-18"'
check "--outlet-bodies keeps the request body in the record" $?
kill "$outlet_server_pid" 2>/dev/null

# Start-up refuses what it cannot honor.
python3 "$here/fakeservice.py" --no-tls --port 0 --outlet-script no-such >"$tmp/o_start.log" 2>&1
rc=$?
check "an unknown --outlet-script is refused (exit $rc)" "$([ $rc -ne 0 ] && grep -q 'unknown outlet script' "$tmp/o_start.log" && echo 0 || echo 1)"
python3 "$here/fakeservice.py" --no-tls --port 0 --outlet-script commands --outlet-record "$tmp/o_none.jsonl" >"$tmp/o_start.log" 2>&1
rc=$?
check "the commands script without --outlet-commands is refused (exit $rc)" "$([ $rc -ne 0 ] && grep -q 'need --outlet-commands' "$tmp/o_start.log" && echo 0 || echo 1)"
python3 "$here/fakeservice.py" --no-tls --port 0 --outlet-map pull >"$tmp/o_start.log" 2>&1
rc=$?
check "a malformed --outlet-map is refused (exit $rc)" "$([ $rc -ne 0 ] && grep -q 'expected KEY=NAME' "$tmp/o_start.log" && echo 0 || echo 1)"
cp -r "$here/../../docs/outlet/schema" "$tmp/schemas"
python3 -I - "$tmp/schemas/request.json" <<'EOF'
import json, sys

path = sys.argv[1]
data = json.load(open(path))
data["pattern"] = "x"
json.dump(data, open(path, "w"))
EOF
python3 "$here/fakeservice.py" --no-tls --port 0 --outlet-schemas "$tmp/schemas" --outlet-record "$tmp/o_none.jsonl" >"$tmp/o_start.log" 2>&1
rc=$?
check "a schema keyword the checker does not know stops the fake (exit $rc)" "$([ $rc -ne 0 ] && grep -q 'keyword pattern' "$tmp/o_start.log" && echo 0 || echo 1)"

total=$((pass + fail))
printf '\n%d of %d checks passed\n' "$pass" "$total"
[ "$fail" -eq 0 ] || { echo '--- server log (tail) ---'; tail -n 15 "$tmp/server.log"; exit 1; }
