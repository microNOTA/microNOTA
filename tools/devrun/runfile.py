# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The run file of `tools/devrun`: read, validate, print as a runbook.

`load(path)` returns a `RunFile` or raises `RunFileError` listing every refusal at once, before anything is built: an
unreadable file, an unknown table or key, an unknown step kind, a `[[check]]` the analyser's registry refuses (its
`REGISTRY`, `OPS` and `load_checks` are imported from `tools/fieldlog/analyse.py`, never copied), `user_minutes` over
the limit (15 minutes), `wait` steps that add up to more than `user_minutes`. `runbook(rf)` prints the steps for the user (one place
for them); `agent_may_start(rf)` is true when no step needs the user. Standard library only.
"""

import importlib.util
import os
import re
import sys
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))
ANALYSE = os.path.join(os.path.dirname(HERE), "fieldlog", "analyse.py")

P_RUN_USER_MIN = 15  # the most minutes a run may ask of the user
STEP_KINDS = ("flash", "user", "wait", "http", "page", "improv", "card", "note", "fake")
SEEN_RE = re.compile(
    r"^(GET|POST) /\S* [1-5]\d\d$"
)  # a fake step's `expect` item: "POST /v1/responses 200"
WITHIN_MAX = 300
USER_KINDS = (
    "user",
    "card",
)  # a run file with one of these needs the user's hands
NAME_RE = re.compile(r"^[a-z0-9][a-z0-9_-]{0,39}$")
ENV_NAME_RE = re.compile(r"^[A-Z_][A-Z0-9_]*$")
FEATURE_RE = re.compile(r"^[a-z0-9][a-z0-9_-]*$")
BOARDSET_RE = re.compile(r"^[a-z0-9_]+$")
DO_RE = re.compile(
    r"^[a-z0-9][a-z0-9-]{0,39}$"
)  # a page step's action of the board set's conductor
# What the harness sets itself: a run file must not override it.
RESERVED_ENV = (
    "ESP_IDF_SDKCONFIG_DEFAULTS",
    "CARGO_TARGET_DIR",
    "RUSTFLAGS",
    "CARGO_ENCODED_RUSTFLAGS",
)

TOP_KEYS = ("extends", "run", "build", "fakes", "step", "check", "line")
RUN_KEYS = ("name", "user_minutes", "logs", "keep_card")
IMAGES = (
    "release",
    "field",
)  # `field`: the field-test image, `cargo +esp fw-field`'s profile and features
BUILD_KEYS = (
    "image",
    "features",
    "default_features",
    "sdkconfig",
    "rustflags",
    "target_dir",
    "env",
    "bin",
    "replace_rustflags",
    "updater",
    "sign_app",
)
BIN_RE = re.compile(r"^[a-z0-9][a-z0-9_-]*$")
FAKES_KEYS = ("lan", "caldav", "caldav_seed", "release")
LAN_KEYS = ("boardset", "args")
RELEASE_KEYS = ("set", "images", "make_args", "args")
RELEASE_SETS = (
    "all",
    "m2",
    "unfit",
    "older",
    "failure",
)  # the release board set's SETS
FAKE_LOGS = (
    "lan",
    "release",
)  # whose log a fake step reads: fakes/lan.log, fakes/release.log
LINE_SOURCES = ("console", "release", "lan", "card")
LINE_KEYS = ("name", "source", "pattern", "min", "max", "op", "limit")
LINE_OPS = ("<", "<=", "==", ">=", ">")
EXACTLY_RE = re.compile(
    r"^(GET|POST) /\S* [1-5]\d\d x\d{1,3}$"
)  # "GET /repos/o/r/releases 200 x1"
STEP_KEYS = {
    "flash": ("files",),
    "user": ("say",),
    "wait": ("seconds", "why"),
    "http": ("get",),
    "page": ("do", "token"),
    "improv": ("expect", "within"),
    "card": ("say", "encrypted"),
    "note": ("say",),
    "fake": ("expect", "within", "hint", "log", "exactly"),
}
STEP_REQUIRED = {
    "flash": (),
    "user": ("say",),
    "wait": ("seconds",),
    "http": ("get",),
    "page": ("do",),
    "improv": (),
    "card": (),
    "note": ("say",),
    "fake": (),
}


def load_improv():
    """improv.py as a module (by path, like the analyser): its `EXPECTS` and join limits are the step's valid values."""
    name = "devrun_improv"
    if name in sys.modules:
        return sys.modules[name]
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, "improv.py"))
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


class RunFileError(Exception):
    """The run file is refused; `problems` lists every reason."""

    def __init__(self, problems):
        self.problems = list(problems)
        super().__init__("; ".join(self.problems))


def load_analyser():
    """tools/fieldlog/analyse.py as a module (`python3 -I` puts no script directory on sys.path, so by path)."""
    name = "devrun_fieldlog_analyse"
    if name in sys.modules:
        return sys.modules[name]
    spec = importlib.util.spec_from_file_location(name, ANALYSE)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


class RunFile:
    """A validated run file. Attributes mirror the TOML; `checks` is the analyser's own validated list."""

    def __init__(self, path, doc, checks):
        self.path = path
        run, build, fakes = doc["run"], doc.get("build", {}), doc.get("fakes", {})
        self.name = run["name"]
        self.user_minutes = run["user_minutes"]
        self.logs = list(run.get("logs", []))
        self.keep_card = run.get("keep_card", False)  # true: the card is not emptied after its logs are copied
        self.features = list(build.get("features", []))
        self.image = build.get("image", "release")
        # the field-test image has `fieldlog` and none of the product's defaults (the placeholders)
        self.default_features = build.get("default_features", True) and not self.field
        self.sdkconfig = list(build.get("sdkconfig", []))
        self.rustflags = list(build.get("rustflags", []))
        self.target_dir = build.get("target_dir", "")
        self.env = dict(build.get("env", {}))
        self.bin = build.get("bin", "")
        self.replace_rustflags = build.get("replace_rustflags", False)
        self.updater = build.get(
            "updater", False
        )  # B is built from the same commit and flashed into `updater`
        self.sign_app = build.get("sign_app", False)  # A's padded image signed with the development key is written over app0 too
        self.extends = doc.get("extends", "")
        lan = fakes.get("lan")
        self.lan = (
            None
            if not lan
            else {"boardset": lan["boardset"], "args": list(lan.get("args", []))}
        )
        release = fakes.get("release")
        self.release = (
            None
            if not release
            else {
                "set": release["set"],
                "images": release.get("images", ""),
                "make_args": list(release.get("make_args", [])),
                "args": list(release.get("args", [])),
            }
        )
        self.caldav = bool(fakes.get("caldav", False))
        self.caldav_seed = list(fakes.get("caldav_seed", []))
        self.steps = [dict(s) for s in doc["step"]]
        self.checks = checks
        self.lines = [dict(t) for t in doc.get("line", [])]
        self.files = release_files(self.steps)

    @property
    def field(self):
        return self.image == "field"

    @property
    def cargo_profile(self):
        """The cargo profile of the image, and the folder its ELF is in."""
        return "release-fld" if self.field else "release"

    def has_kind(self, kind):
        return any(s["kind"] == kind for s in self.steps)

    def has_fakes(self):
        return self.lan is not None or self.release is not None or self.caldav


def release_files(steps):
    """The release folder of a `flash` step with `files` (`~` expanded), or "": the user installs from it, the harness builds nothing."""
    for s in steps:
        if s.get("kind") == "flash" and s.get("files"):
            return os.path.expanduser(s["files"])
    return ""


def agent_may_start(rf):
    """True when the agent may start the run itself: no `user` and no `card` step."""
    return not rf.files and not any(s["kind"] in USER_KINDS for s in rf.steps)


def _is_str_list(v):
    return isinstance(v, list) and all(isinstance(x, str) and x for x in v)


def _relative_clean(p):
    return (
        isinstance(p, str)
        and p
        and not os.path.isabs(p)
        and ".." not in p.split("/")
        and ";" not in p
    )


def _unknown(table, allowed, where):
    return [f"{where}: unknown key {k!r}" for k in table if k not in allowed]


def _check_run(doc, bad):
    run = doc.get("run")
    if not isinstance(run, dict):
        bad.append("[run] is missing")
        return
    bad += _unknown(run, RUN_KEYS, "[run]")
    name = run.get("name")
    if not isinstance(name, str) or not NAME_RE.match(name):
        bad.append(
            f"[run] name {name!r} must be 1 to 40 characters of a-z 0-9 _ - (it names the run folder)"
        )
    um = run.get("user_minutes")
    if isinstance(um, bool) or not isinstance(um, (int, float)) or um <= 0:
        bad.append(f"[run] user_minutes {um!r} must be a positive number")
    elif um > P_RUN_USER_MIN:
        bad.append(f"[run] user_minutes {um} is over the limit ({P_RUN_USER_MIN} min)")
    if not isinstance(run.get("keep_card", False), bool):
        bad.append("[run] keep_card must be true or false")
    logs = run.get("logs", [])
    if not _is_str_list(logs) or not all(_relative_clean(g) for g in logs):
        bad.append(
            "[run] logs must be a list of relative card globs (no '..', no leading '/')"
        )


def _check_build(doc, bad):
    build = doc.get("build", {})
    if not isinstance(build, dict):
        bad.append("[build] must be a table")
        return
    bad += _unknown(build, BUILD_KEYS, "[build]")
    feats = build.get("features", [])
    if not _is_str_list(feats) or not all(FEATURE_RE.match(f) for f in feats):
        bad.append("[build] features must be a list of cargo feature names")
    if not isinstance(build.get("default_features", True), bool):
        bad.append("[build] default_features must be true or false")
    image = build.get("image", "release")
    if image not in IMAGES:
        bad.append(f"[build] image must be one of {', '.join(IMAGES)}")
    elif image == "field":
        for key in ("default_features", "bin"):
            if key in build:
                bad.append(
                    f'[build] image = "field" has its own features: remove {key}'
                )
    ov = build.get("sdkconfig", [])
    if not _is_str_list(ov) or not all(_relative_clean(o) for o in ov):
        bad.append(
            "[build] sdkconfig must be a list of relative file names (no '..', no ';')"
        )
    flags = build.get("rustflags", [])
    if not _is_str_list(flags):
        bad.append("[build] rustflags must be a list of strings")
    td = build.get("target_dir", "")
    if not isinstance(td, str) or (td and not _relative_clean(td)):
        bad.append("[build] target_dir must be a relative folder name")
    elif flags and not td:
        bad.append(
            "[build] a non-empty rustflags needs a target_dir (the variant must not rebuild the default's cache)"
        )
    replace = build.get("replace_rustflags", False)
    if not isinstance(replace, bool):
        bad.append("[build] replace_rustflags must be true or false")
    elif replace and not flags:
        bad.append(
            "[build] replace_rustflags needs the rustflags that replace .cargo/config.toml's"
        )
    b = build.get("bin", "")
    if not isinstance(b, str) or (b and not BIN_RE.match(b)):
        bad.append("[build] bin must be the name of a [[bin]] of firmware/Cargo.toml")
    updater = build.get("updater", False)
    if not isinstance(updater, bool):
        bad.append("[build] updater must be true or false")
    elif updater and (b or image == "field"):
        bad.append(
            '[build] updater = true builds B beside A\'s release image: not with bin or image = "field"'
        )
    sign = build.get("sign_app", False)
    if not isinstance(sign, bool):
        bad.append("[build] sign_app must be true or false")
    elif sign and (b or image == "field"):
        bad.append(
            '[build] sign_app = true signs the release image of A: not with bin or image = "field"'
        )
    env = build.get("env", {})
    if not isinstance(env, dict):
        bad.append("[build] env must be a table")
        return
    for k, v in env.items():
        if not ENV_NAME_RE.match(k) or not isinstance(v, str):
            bad.append(f"[build] env {k!r}: a name in capitals and a string value")
        elif k in RESERVED_ENV:
            bad.append(f"[build] env {k} is set by the harness")


def _check_fakes(doc, bad):
    fakes = doc.get("fakes", {})
    if not isinstance(fakes, dict):
        bad.append("[fakes] must be a table")
        return
    bad += _unknown(fakes, FAKES_KEYS, "[fakes]")
    lan = fakes.get("lan", False)
    if isinstance(lan, dict):
        bad += _unknown(lan, LAN_KEYS, "[fakes] lan")
        bs = lan.get("boardset")
        if not isinstance(bs, str) or not BOARDSET_RE.match(bs):
            bad.append(
                f"[fakes] lan.boardset {bs!r} must be a board set's name (tools/fakeservice/boardsets/<name>.py)"
            )
        if not _is_str_list(lan.get("args", [])):
            bad.append("[fakes] lan.args must be a list of strings")
    elif lan is not False:
        bad.append("[fakes] lan must be a table (boardset, args) or false")
    release = fakes.get("release", False)
    if isinstance(release, dict):
        bad += _unknown(release, RELEASE_KEYS, "[fakes] release")
        if release.get("set") not in RELEASE_SETS:
            bad.append(
                f"[fakes] release.set must be one of {', '.join(RELEASE_SETS)} (the release board set's SETS)"
            )
        images = release.get("images", "")
        if not isinstance(images, str) or (images and not os.path.isabs(images)):
            bad.append(
                "[fakes] release.images must be an absolute folder of <tag>-a.bin and <tag>-b.bin files"
            )
        for key in ("make_args", "args"):
            if not _is_str_list(release.get(key, [])):
                bad.append(f"[fakes] release.{key} must be a list of strings")
    elif release is not False:
        bad.append(
            "[fakes] release must be a table (set, images, make_args, args) or false"
        )
    if not isinstance(fakes.get("caldav", False), bool):
        bad.append("[fakes] caldav must be true or false")
    seed = fakes.get("caldav_seed", [])
    if not _is_str_list(seed):
        bad.append(
            "[fakes] caldav_seed must be a list of strings (tools/caldav/seed.py's arguments)"
        )
    elif seed and fakes.get("caldav") is not True:
        bad.append("[fakes] caldav_seed needs caldav = true")


def _check_improv(where, s, bad):
    imp = load_improv()
    if s.get("expect", imp.EXPECTS[0]) not in imp.EXPECTS:
        bad.append(f"{where} (improv): expect must be one of {' '.join(imp.EXPECTS)}")
    within = s.get("within", imp.JOIN_S_DEFAULT)
    if (
        isinstance(within, bool)
        or not isinstance(within, int)
        or not imp.JOIN_S_MIN <= within <= imp.JOIN_S_MAX
    ):
        bad.append(
            f"{where} (improv): within must be {imp.JOIN_S_MIN} to {imp.JOIN_S_MAX} seconds"
        )


def _check_step(i, s, bad):
    where = f"step {i}"
    if not isinstance(s, dict) or s.get("kind") not in STEP_KINDS:
        kind = s.get("kind") if isinstance(s, dict) else s
        bad.append(f"{where}: unknown kind {kind!r} (one of {' '.join(STEP_KINDS)})")
        return 0
    kind = s["kind"]
    bad += _unknown(
        {k: v for k, v in s.items() if k != "kind"},
        STEP_KEYS[kind],
        f"{where} ({kind})",
    )
    for k in STEP_REQUIRED[kind]:
        if k not in s:
            bad.append(f"{where} ({kind}): missing {k!r}")
    for k in ("say", "why", "hint"):
        if k in s and (not isinstance(s[k], str) or not s[k].strip()):
            bad.append(f"{where} ({kind}): {k} must be a non-empty string")
    if kind == "improv":
        _check_improv(where, s, bad)
    if kind == "flash" and "files" in s:
        files = s["files"]
        if (
            not isinstance(files, str)
            or not files.startswith(("/", "~/"))
            or ".." in files.split("/")
            or any(c in files for c in ";\n\r\0 ")
        ):
            bad.append(
                f"{where} (flash): files must be an absolute folder (or ~/…) without spaces, '..' or ';'"
            )
    if kind == "card" and not isinstance(s.get("encrypted", False), bool):
        bad.append(f"{where} (card): encrypted must be true or false")
    if kind == "page" and not isinstance(s.get("token", True), bool):
        bad.append(f"{where} (page): token must be true or false")
    if kind == "fake":
        expect, within = s.get("expect", []), s.get("within", 0)
        exactly = s.get("exactly", [])
        if not expect and not exactly:
            bad.append(f"{where} (fake): expect or exactly is needed")
        if not _is_str_list(expect) or not all(SEEN_RE.match(e) for e in expect):
            bad.append(
                f'{where} (fake): expect must be a list of "METHOD /path STATUS" (e.g. "POST /v1/responses 200")'
            )
        if not _is_str_list(exactly) or not all(EXACTLY_RE.match(e) for e in exactly):
            bad.append(
                f'{where} (fake): exactly must be a list of "METHOD /path STATUS xN" (e.g. "GET /repos/o/r/releases 200 x1")'
            )
        if s.get("log", "lan") not in FAKE_LOGS:
            bad.append(f"{where} (fake): log must be one of {', '.join(FAKE_LOGS)}")
        if (
            isinstance(within, bool)
            or not isinstance(within, int)
            or not 0 <= within <= WITHIN_MAX
        ):
            bad.append(f"{where} (fake): within must be 0 to {WITHIN_MAX} seconds")
            return 0
        return within
    if kind == "http":
        get = s.get("get")
        if (
            not _is_str_list(get)
            or not get
            or not all(p.startswith("/") and " " not in p for p in get)
        ):
            bad.append(
                f"{where} (http): get must be a non-empty list of paths starting with '/'"
            )
    if kind == "page" and (
        not isinstance(s.get("do"), str) or not DO_RE.match(s["do"])
    ):
        bad.append(
            f"{where} (page): do must be an action of the board set's conductor (a-z 0-9 -)"
        )
    if kind == "wait":
        sec = s.get("seconds")
        if isinstance(sec, bool) or not isinstance(sec, int) or sec <= 0:
            bad.append(f"{where} (wait): seconds must be a positive integer")
            return 0
        return sec
    return 0


def _check_steps(doc, bad):
    steps = doc.get("step")
    if not isinstance(steps, list) or not steps:
        bad.append("no [[step]]")
        return
    waited = sum(_check_step(i, s, bad) for i, s in enumerate(steps, 1))
    kinds = [s.get("kind") for s in steps if isinstance(s, dict)]
    if release_files(steps) and (doc.get("build") or doc.get("run", {}).get("logs")):
        bad.append(
            "a flash step with files installs a release: it builds nothing, so [build] and [run] logs are not used"
        )
    if kinds.count("flash") != 1:
        bad.append(f"exactly one flash step is needed (found {kinds.count('flash')})")
    fakes = doc.get("fakes")
    for s in steps:
        if isinstance(s, dict) and s.get("kind") == "fake":
            which = s.get("log", "lan")
            if which in FAKE_LOGS and not (
                isinstance(fakes, dict) and fakes.get(which)
            ):
                bad.append(
                    f"a fake step (log = {which!r}) needs [fakes] {which}: it reads that fake's log"
                )
    if (
        "improv" in kinds
        and "flash" in kinds
        and kinds.index("improv") < kinds.index("flash")
    ):
        bad.append(
            "an improv step must come after the flash step (it talks to the new image on the console)"
        )
    if "page" in kinds and not (isinstance(fakes, dict) and fakes.get("lan")):
        bad.append(
            "a page step needs [fakes] lan: its conductor is the board set's (boardsets/<name>.py page <do>)"
        )
    um = (
        doc.get("run", {}).get("user_minutes")
        if isinstance(doc.get("run"), dict)
        else None
    )
    if isinstance(um, (int, float)) and not isinstance(um, bool) and waited > um * 60:
        bad.append(
            f"the wait steps add up to {waited} s, more than user_minutes ({um} min)"
        )


def _check_checks(path, doc, bad):
    """The `[[check]]` tables go through the analyser's own loader: one validator, the registry is not copied.
    A release install has no card log to assert on: its verdict is the improv and page tables, so it needs no check."""
    if release_files(doc.get("step", [])) and "check" not in doc:
        return []
    A = load_analyser()
    try:
        return A.load_checks(path)
    except A.CheckError as exc:
        bad.append(str(exc))
        return None


def _check_lines(doc, bad):
    """The `[[line]]` tables: a regular expression over the console or a fake's log, how often it must match and, with a
    group, the limit every matched number must keep (the update's lines exist on the console only)."""
    lines = doc.get("line", [])
    if not isinstance(lines, list) or not all(isinstance(t, dict) for t in lines):
        bad.append("[[line]] must be an array of tables")
        return
    names = set()
    for i, t in enumerate(lines, 1):
        where = f"[[line]] {i}"
        bad += _unknown(t, LINE_KEYS, where)
        name = t.get("name")
        if not isinstance(name, str) or not NAME_RE.match(name):
            bad.append(f"{where}: name must be 1 to 40 characters of a-z 0-9 _ -")
        elif name in names:
            bad.append(f"{where}: name {name!r} is used twice")
        else:
            names.add(name)
        if t.get("source", "console") not in LINE_SOURCES:
            bad.append(f"{where}: source must be one of {', '.join(LINE_SOURCES)}")
        compiled = None
        try:
            compiled = re.compile(t.get("pattern", ""))
        except (re.error, TypeError) as exc:
            bad.append(f"{where}: pattern is no regular expression ({exc})")
        if not isinstance(t.get("pattern"), str) or not t.get("pattern"):
            bad.append(f"{where}: pattern must be a non-empty string")
        lo, hi = t.get("min", 1), t.get("max")
        for key, v in (("min", lo), ("max", hi)):
            if v is not None and (
                isinstance(v, bool) or not isinstance(v, int) or v < 0
            ):
                bad.append(f"{where}: {key} must be a whole number, 0 or more")
        if (
            isinstance(lo, int)
            and isinstance(hi, int)
            and not isinstance(hi, bool)
            and hi < lo
        ):
            bad.append(f"{where}: max is below min")
        op, limit = t.get("op"), t.get("limit")
        if (op is None) != (limit is None):
            bad.append(f"{where}: op and limit come together")
        elif op is not None:
            if op not in LINE_OPS:
                bad.append(f"{where}: op must be one of {' '.join(LINE_OPS)}")
            if isinstance(limit, bool) or not isinstance(limit, (int, float)):
                bad.append(f"{where}: limit must be a number")
            if compiled is not None and compiled.groups < 1:
                bad.append(f"{where}: op needs a group in the pattern (the number)")


def validate(path, doc):
    bad = [f"unknown table {k!r}" for k in doc if k not in TOP_KEYS]
    _check_run(doc, bad)
    _check_build(doc, bad)
    _check_fakes(doc, bad)
    _check_lines(doc, bad)
    _check_steps(doc, bad)
    checks = _check_checks(path, doc, bad)
    return bad, checks


def read_doc(path):
    try:
        with open(path, "rb") as fh:
            return tomllib.load(fh)
    except (OSError, tomllib.TOMLDecodeError) as exc:
        raise RunFileError(
            [f"{path}: {getattr(exc, 'strerror', None) or exc}"]
        ) from exc


def base_path(path, doc):
    """The run file `extends` names (a file beside this one), or None; a bad name or a chain is refused."""
    name = doc.get("extends")
    if name is None:
        return None
    if (
        not isinstance(name, str)
        or not name.endswith(".toml")
        or "/" in name
        or name.startswith(".")
    ):
        raise RunFileError(
            [f"extends {name!r} must be the name of a run file beside this one"]
        )
    return os.path.join(os.path.dirname(os.path.abspath(path)), name)


def merged(path, doc):
    """A file that `extends` another is that file with this one's `[run]`, `[build]` and `[fakes]` keys over it, its
    `[[step]]` list if it has one, and the other's `[[check]]` tables but those of a value this one checks, then this one's
    (the analyser's `load_checks` reads the checks that way; this function leaves them to it). One level only."""
    base = base_path(path, doc)
    if base is None:
        return doc
    parent = read_doc(base)
    if "extends" in parent:
        raise RunFileError(
            [f"{os.path.basename(base)} extends another run file: one level only"]
        )
    out = {k: v for k, v in parent.items()}
    for table in ("run", "build", "fakes"):
        if isinstance(doc.get(table), dict) and isinstance(parent.get(table, {}), dict):
            out[table] = {**parent.get(table, {}), **doc[table]}
    if "step" in doc:
        out["step"] = doc["step"]
    out["extends"] = doc["extends"]
    return out


def load(path):
    doc = merged(path, read_doc(path))
    bad, checks = validate(path, doc)
    if bad:
        raise RunFileError(bad)
    return RunFile(path, doc, checks)


def describe_step(i, s):
    kind = s["kind"]
    if kind == "flash" and s.get("files"):
        return (
            f"{i}. INSTALL from the release files in {s['files']}: the harness checks them (`manifest.py verify`) and shows the "
            "documented flash line; YOU run it (after an erase if the board is to be blank), then press Enter"
        )
    if kind == "flash":
        return f"{i}. FLASH the board (the harness does it; nothing to do)"
    if kind == "user":
        return f"{i}. YOU: {s['say']} (then press Enter)"
    if kind == "wait":
        why = f" ({s['why']})" if s.get("why") else ""
        return f"{i}. WAIT {s['seconds']} s{why}: do not touch the board"
    if kind == "http":
        return (
            f"{i}. HTTP: the harness reads " + ", ".join(s["get"]) + " from the board"
        )
    if kind == "page":
        return (
            f"{i}. PAGE: the harness drives the board's page ({s['do']}: the board set's checks); "
            "the address is typed once, as the web screen shows it"
        )
    if kind == "improv":
        what = (
            "joins the network of board.local.toml and waits for the page's address"
            if s.get("expect", "joined") == "joined"
            else "tries the network with a wrong password and expects the failed join to be answered"
        )
        return f"{i}. IMPROV: the harness talks Improv Wi-Fi on the console port ({what}); do not touch the board"
    if kind == "fake":
        wait = f"up to {s['within']} s" if s.get("within") else "at once"
        which = "release stand-in's" if s.get("log") == "release" else "LAN fake's"
        wants = [
            *s.get("expect", []),
            *(
                f"{e[: e.rindex(' x')]} exactly {e[e.rindex(' x') + 2 :]} time(s)"
                for e in s.get("exactly", [])
            ),
        ]
        return (
            f"{i}. FAKE CHECK: the harness looks {wait} in the {which} log for "
            + ", ".join(wants)
            + "; if one is missing the run stops here and only the card is read"
        )
    if kind == "card":
        say = f" {s['say']}" if s.get("say") else ""
        if s.get("encrypted"):
            return (
                f"{i}. CARD (encrypted): put the card in the computer's reader, press Enter; the harness checks that the computer finds"
                " nothing on it, reads its start with `sudo dd` (your password) and decrypts it with recover.py (type the recovery code"
                f" at its prompt), then takes the logs out of the plain image.{say}"
            )
        return f"{i}. CARD: put the card in the computer's reader, press Enter; the harness copies the logs read-only.{say}"
    return f"{i}. NOTE: {s['say']}"


def runbook(rf):
    """The runbook text (markdown): the same steps the harness runs, printed."""
    who = (
        "the agent may start this run (no `user` or `card` step)"
        if agent_may_start(rf)
        else "the user starts this run (it has a `user` or `card` step)"
    )
    lines = [
        f"# Run `{rf.name}`",
        "",
        f"Run file: `{rf.path}`. Your time: at most {rf.user_minutes} min; {who}.",
        "",
        "Start (fish): `tools/devrun/devrun run " + rf.path + "`",
        "",
    ]
    lines += [describe_step(i, s) for i, s in enumerate(rf.steps, 1)]
    lines += [
        "",
        "Checks: "
        + ", ".join(f"`{c['value']} {c['op']} {c['limit']}`" for c in rf.checks),
        "",
    ]
    if rf.lines:
        lines += [
            "Line checks: "
            + ", ".join(
                f"`{t['name']}` ({t.get('source', 'console')})" for t in rf.lines
            ),
            "",
        ]
    return "\n".join(lines)
