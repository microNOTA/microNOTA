#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The paid evaluation run.

Posts the request bodies written by

    cargo test -p nota-core --test evalset -- --ignored write

to the Responses API and stores the answers in tools/evalset/answers/<model>-<effort>/.
It spends real credits, so it refuses to send anything without --consent, and it prints the number of
requests and the estimated cost first. The key comes from an environment variable (default
OPENAI_API_KEY); it is never printed, stored or written to a file. Standard library only.
"""

import argparse
import json
import os
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent

# Plan 0.3 item 1: a round is about 4 000 input and 600 output tokens; prices in USD per million tokens.
TOKENS_IN, TOKENS_OUT = 4000, 600
PRICE_IN, PRICE_OUT = 0.10, 0.50

# Fields of a response that name the account or the request, not the answer.
REDACT_KEYS = {
    "id",
    "safety_identifier",
    "prompt_cache_key",
    "user",
    "previous_response_id",
    "request_id",
}
LOCAL_HOSTS = {"localhost", "127.0.0.1", "::1"}


def parse_args(argv):
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument(
        "--requests",
        type=Path,
        default=ROOT / "target/evalset/requests",
        help="the directory written by the 'write' test",
    )
    p.add_argument(
        "--out",
        type=Path,
        default=HERE / "answers",
        help="where <model>-<effort>/ is made",
    )
    p.add_argument(
        "--consent",
        action="store_true",
        help="you agree to spend credits on exactly this run; without it nothing is sent",
    )
    p.add_argument(
        "--key-env",
        default="OPENAI_API_KEY",
        help="the environment variable that holds the key",
    )
    p.add_argument(
        "--base-url",
        default="https://api.openai.com",
        help="plain http is accepted for localhost only (the LAN fake, tests)",
    )
    p.add_argument(
        "--only", nargs="*", default=[], help="case ids to run, for example 001 003"
    )
    p.add_argument(
        "--again",
        action="store_true",
        help="send requests that already have a stored answer",
    )
    p.add_argument("--timeout", type=float, default=120.0, help="seconds per request")
    return p.parse_args(argv)


def request_files(directory, only):
    files = sorted(directory.glob("*.json"))
    if only:
        files = [f for f in files if f.name.split(".")[0] in only]
    return files


def model_and_effort(files):
    seen = set()
    for f in files:
        body = json.loads(f.read_text(encoding="utf-8"))
        seen.add((body.get("model"), (body.get("reasoning") or {}).get("effort")))
    if len(seen) != 1 or None in next(iter(seen)):
        sys.exit(
            f"the requests must share one model and one reasoning effort, found {sorted(seen, key=str)}"
        )
    return next(iter(seen))


def estimate(count):
    cost = count * (TOKENS_IN * PRICE_IN + TOKENS_OUT * PRICE_OUT) / 1e6
    return cost


def check_base_url(base):
    parts = urllib.parse.urlsplit(base)
    if parts.scheme == "https":
        return
    if parts.scheme == "http" and parts.hostname in LOCAL_HOSTS:
        return
    sys.exit(
        "refusing a base URL that would send the key unencrypted: use https (http only for localhost)"
    )


def redact(node):
    if isinstance(node, dict):
        return {
            k: ("<redacted>" if k in REDACT_KEYS and isinstance(v, str) else redact(v))
            for k, v in node.items()
        }
    if isinstance(node, list):
        return [redact(v) for v in node]
    return node


def post(url, key, body, timeout):
    req = urllib.request.Request(
        url,
        data=body,
        method="POST",
        headers={
            "Content-Type": "application/json",
            "Authorization": f"Bearer {key}",
        },
    )
    started = time.monotonic()
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return resp.status, resp.read(), time.monotonic() - started
    except urllib.error.HTTPError as e:
        return e.code, e.read(), time.monotonic() - started


def error_words(raw):
    """The type and code of an error body, never its message."""
    try:
        error = json.loads(raw).get("error") or {}
        return f"{error.get('type')}/{error.get('code')}"
    except (ValueError, AttributeError):
        return "unreadable body"


def main(argv):
    args = parse_args(argv)
    files = request_files(args.requests, args.only)
    if not files:
        sys.exit(
            f"no request in {args.requests}: run the 'write' test first (see the README)"
        )
    model, effort = model_and_effort(files)
    out = args.out / f"{model}-{effort}"
    todo = [f for f in files if args.again or not (out / f.name).exists()]
    print(
        f"{len(files)} requests found, {len(todo)} to send to {model} (effort {effort})"
    )
    print(
        f"estimated cost: about ${estimate(len(todo)):.4f} "
        f"({TOKENS_IN} input and {TOKENS_OUT} output tokens each, ${PRICE_IN}/${PRICE_OUT} per million)"
    )
    if not args.consent:
        print("nothing sent: pass --consent to spend these credits")
        return 2
    check_base_url(args.base_url)
    key = os.environ.get(args.key_env)
    if not key:
        print(f"nothing sent: the environment variable {args.key_env} is empty")
        return 2
    url = args.base_url.rstrip("/") + "/v1/responses"
    out.mkdir(parents=True, exist_ok=True)
    failed = 0
    tokens = [0, 0]
    with open(out / "timings.tsv", "a", encoding="utf-8") as timings:
        for f in todo:
            status, raw, seconds = post(url, key, f.read_bytes(), args.timeout)
            usage = {}
            if status == 200:
                answer = json.loads(raw)
                usage = answer.get("usage") or {}
                text = json.dumps(redact(answer), indent=2, ensure_ascii=False) + "\n"
                if key in text:
                    sys.exit("the key is in the answer: nothing stored, stopping")
                (out / f.name).write_text(text, encoding="utf-8")
            else:
                failed += 1
                print(f"  {f.name}: HTTP {status} {error_words(raw)}")
            tokens[0] += usage.get("input_tokens", 0)
            tokens[1] += usage.get("output_tokens", 0)
            timings.write(
                f"{f.name}\t{status}\t{seconds:.2f}\t{usage.get('input_tokens', '')}\t{usage.get('output_tokens', '')}\n"
            )
            timings.flush()
            print(f"  {f.name}: {status} in {seconds:.1f} s")
            if status in (401, 403) or (status == 429 and "quota" in error_words(raw)):
                print("stopping: the account or key is refused")
                return 1
    print(
        f"done: {len(todo) - failed} stored in {out}, {failed} failed; {tokens[0]} input and {tokens[1]} output tokens"
    )
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
