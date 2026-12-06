# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The LAN stand-in of Microsoft's sign-in and Graph and of Google's sign-in, Calendar and Tasks.

`fakeservice.py` serves it with the test CA on its TLS port (one origin for both Microsoft hosts: the paths tell them apart), and on a
plain-`http` port for the browser (`--conn-http-port`, which does not trust the test CA). Python 3 standard library only. The shapes
are the reference pages' reading of Microsoft's v2.0 endpoints and Graph, as `crates/sim/src/connect/graph.rs` (`FakeGraph`) reads them:
provisional until the recordings of M7, and the two fakes are kept to the same shapes.

TLS port and plain port (browser):
  GET  /{tenant}/oauth2/v2.0/authorize   the sign-in: checks the request (client, `response_type=code`, PKCE S256, the registered
                                         `redirect_uri`, the scopes), then shows a page with Allow, Deny, Admin and Sign-in-again
                                         (`--conn-auto allow|deny|admin|login` answers at once) and redirects to the `redirect_uri` with
                                         `code` and `state` (or `error`, `error_description`, `state`), `response_mode=query`
  GET  /connect/                         the LAN copy of the forwarding page: a static page with an inline script that
                                         reads `code`, `state`, `error` from the query, takes the address from `state` (`<22 base64url>.
                                         <address>`: a `.local` name of at most 63 characters or an RFC 1918 IPv4 literal; else it
                                         explains) and `location.replace`s `http://<address>/connect/back?<query unchanged>`; no
                                         storage, no cookie, `Referrer-Policy: no-referrer`, `Cache-Control: no-store`
TLS port only:
  POST /{tenant}/oauth2/v2.0/token       `authorization_code` (PKCE S256 checked, one use, the `redirect_uri` of the authorize) and
                                         `refresh_token` (rotating: `--ms-rotation strict|lenient|absent`); a public client refuses a
                                         `client_secret`; Microsoft's error bodies (`error`, `error_description` with `AADSTSnnn`)
  /v1.0/me/…                             Graph with `Authorization: Bearer`: `calendars`, `calendars/{id}/calendarView/delta` (window,
                                         `nextLink`, `deltaLink`, `@removed`, `410 syncStateNotFound`), `calendars/{id}/events` and
                                         `events/{id}` (create with `transactionId`, `GET`, `PATCH`, `DELETE`, `If-Match`), `todo/lists`,
                                         `todo/lists/delta`, `todo/lists/{id}/tasks`, `…/tasks/delta`, `…/tasks/{id}`, `…/linkedResources`
Nothing else is served; a path of the browser's port that is not the first two (or Google's authorize) is `404` (the token and the API stay on TLS).

Google (provisional shapes, as `crates/sim/src/connect/google.rs` (`FakeGoogle`) reads Google's reference pages, which the Python port
keeps; one origin serves oauth2.googleapis.com, www.googleapis.com and tasks.googleapis.com, so Calendar and Tasks answer under the same base):
  GET  /o/oauth2/v2/auth                 browser port (and TLS): the sign-in. Checks the client, the registered `redirect_uri`, `response_type=code`,
                                         the scopes (Calendar, Tasks, `openid email profile`; else an error page) and an optional S256 challenge; the
                                         page offers Allow, Deny, Allow Calendar only, Allow Tasks only (`--conn-auto allow|deny|calendar|tasks|admin|
                                         login`); the redirect carries `code`, `scope` (what was granted: a partial grant is real) and `state`, or
                                         `error=access_denied|admin_policy_enforced|login_required`. A refresh token comes only with `access_type=offline`
  POST /token                            `authorization_code` (`code` once, `redirect_uri`, `code_verifier` S256 when a challenge was sent) and
                                         `refresh_token`; form posts only; `--g-secret` makes the secret needed (400 without, 401 wrong), without it
                                         one that is sent is accepted and shows in the log; the answer is `{access_token, expires_in 3599, scope,
                                         token_type, refresh_token?, id_token?}` with **no new refresh token on a refresh** (`--g-rotation strict|lenient`
                                         model a rotating server); `id_token` claims `email`, `email_verified`; errors are `{error, error_description}`
  POST /revoke                           `token=` (a live refresh or access token ends the grant: `200` with an empty body; else `400 invalid_token`)
  /calendar/v3/…                         `users/me/calendarList[/{id}]`, `calendars/{id}/events` (window `timeMin` (end) / `timeMax` (start) with an offset,
                                         `updatedMin`, `showDeleted`, `singleEvents` (series are held as instances), `orderBy`, `timeZone`, `maxResults`,
                                         `pageToken`, `syncToken`, `fields`), `POST` with the client's own `id` (`409 duplicate`, also for a cancelled
                                         event), `GET|PATCH|DELETE …/events/{id}` (`If-Match`, `412`; `DELETE` is `204` and leaves a cancelled tombstone)
  /tasks/v1/…                            `users/@me/lists[/{id}]`, `lists/{id}/tasks` (`updatedMin`, `showCompleted`, `showDeleted`, `showHidden`: a task done in
                                         Google's own app is hidden) and `…/tasks/{id}`; no client id, `due` keeps the date part only
Every query name a call does not model is `400` (so a typo fails a test), a path or verb that is not served is Google's HTML `404`, a token whose
scope lacks the call's is `403 insufficientPermissions`, errors are Google's `{"error": {"code", "message", "errors": [{message, domain, reason}]}}`.

Scripted failures (first match wins): the request header `X-Fake-Conn: NAME`; the rules of `--conn-fault TARGET=NAME[*COUNT]`
(repeatable, each used COUNT times, then dropped; no count means every time); the lines of `--conn-control
FILE`, read at every request (`TARGET=NAME` for as long as the line is there, `revoke-grants` for Microsoft's grants, `google-revoke-grants` for Google's,
`#` comments). TARGET is `any`, `api`
(every Graph request), `token`, `redeem`, `refresh`, or a route (Google's start with `g-`: `google` is all of them, `g-api` Calendar and Tasks,
`g-token` the three oauth2 calls, `g-redeem`, `g-refresh`, `g-revoke`, `g-calendars`, `g-calendar`, `g-events`, `g-create`, `g-event`, `g-patch`,
`g-delete`, `g-lists`, `g-list`, `g-tasks`, `g-addtask`, `g-task`, `g-taskpatch`, `g-taskdelete`), or a Graph route: `calendars`, `view`, `create`, `event`, `patch`, `delete`, `lists`,
`listsdelta`, `list`, `tasks`, `tasksdelta`, `task`, `taskpatch`, `taskdelete`, `linked`. NAME is `ok` (let this request through, so a
count orders a script), `invalid_grant`, `invalid_client`, `consent`, `admin`, `401`, `403`, `404`, `410`, `412`, `413`, `429` (with
`Retry-After` `--conn-retry-after`), `500`, `502`, `503` (with `Retry-After`), `504`, `oversized` (a valid answer over the body limit),
`garbage` (a `200` sign-in page), `redirect` (a `302` to the login page), `cut` (the answer's body stops half way), `lost` (the request is
carried out and the connection closes with no answer), `fail` (the connection closes before anything is done). Also `409` (Google: `duplicate`;
Graph: `ErrorItemExists`) and three names that are Google's alone (not for a Microsoft target; `any` meets Graph's `500`): `rate` (`403
rateLimitExceeded`, no `Retry-After`), `userrate` (`403 userRateLimitExceeded`) and `fullsync` (`410 fullSyncRequired`). On Google `invalid_grant` is
`400 invalid_grant` "Token has been expired or revoked." on a token call, `403` is `forbidden`, `410` is `deleted`, `429` and `503` carry `Retry-After`.

The request log (`--conn-record`, default `connfake.local.jsonl`, emptied at start, git-ignored by the `*.local.*` rule) holds one line
per request: time, host kind, method, route, path without its query, the query's parameter names, the status, the fault, whether a
bearer was sent, and for Google's token and revoke calls the names of the form fields (so a test sees that a `client_secret` was sent). Never a
code, a state, a verifier, a token, a secret or a body: the log is safe to attach to a report.
"""

import base64
import hashlib
import hmac
import html
import json
import re
import secrets
import threading
import time
from dataclasses import dataclass, field, replace
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import quote, unquote, urlencode, urlsplit

try:
    from zoneinfo import ZoneInfo
except ImportError:  # pragma: no cover
    ZoneInfo = None

HERE = Path(__file__).resolve().parent
GRAPH = "https://graph.microsoft.com"
BODY_MAX = 256 * 1024  # the device's limit on a connector body
ITEM_MAX = 64 * 1024  # the device's limit on one item
REQUEST_MAX = 1024 * 1024
CODE_LIFE = 600
RECORD_MAX = 4000
TITLE_MAX = 255
SCOPES = {
    "openid",
    "profile",
    "email",
    "offline_access",
    "Calendars.ReadWrite",
    "Tasks.ReadWrite",
}
TOKEN_RE = re.compile(r"^/([^/]+)/oauth2/v2\.0/(token|authorize)$")
TENANT_RE = re.compile(r"^[A-Za-z0-9.-]{1,64}$")
GRAPH_PREFIX = "/v1.0/me/"
PATH_FORWARD = "/connect/"

# the forwarding page's address rule: the page and `forward_address` below hold the same rule
LOCAL_RE = r"^[a-z0-9]([a-z0-9-]*[a-z0-9])?\.local$"
ADDRESS_MAX = 63

WINDOWS = {
    "UTC": "UTC",
    "W. Europe Standard Time": "Europe/Berlin",
    "Pacific Standard Time": "America/Los_Angeles",
    "Eastern Standard Time": "America/New_York",
    "GMT Standard Time": "Europe/London",
}
RULE_NAMES = (
    "ok invalid_grant invalid_client consent admin 401 403 404 409 410 412 413 429 500 502 503 504 "
    "oversized garbage redirect cut lost fail rate userrate fullsync"
).split()
GOOGLE_ONLY_NAMES = ("rate", "userrate", "fullsync")
TARGETS = (
    "any api token redeem refresh calendars view create event patch delete lists listsdelta list tasks "
    "tasksdelta task taskpatch taskdelete linked "
    "google g-api g-token g-redeem g-refresh g-revoke g-calendars g-calendar g-events g-create g-event g-patch g-delete "
    "g-lists g-list g-tasks g-addtask g-task g-taskpatch g-taskdelete"
).split()
STATUS_ERRORS = {
    "401": (
        401,
        "InvalidAuthenticationToken",
        "Access token has expired or is not yet valid.",
    ),
    "403": (
        403,
        "ErrorAccessDenied",
        "Access is denied. Check credentials and try again.",
    ),
    "404": (
        404,
        "ErrorItemNotFound",
        "The specified object was not found in the store.",
    ),
    "409": (409, "ErrorItemExists", "The item already exists."),
    "410": (
        410,
        "syncStateNotFound",
        "The sync state generation is not found. Reset your sync state and retry.",
    ),
    "412": (
        412,
        "PreconditionFailed",
        "The If-Match header does not match the current version.",
    ),
    "413": (413, "RequestEntityTooLarge", "The request is too large."),
    "429": (
        429,
        "ApplicationThrottled",
        "Application is over its MailboxConcurrency limit.",
    ),
    "500": (500, "generalException", "An internal error occurred."),
    "502": (502, "ErrorBadGateway", "The gateway could not reach the service."),
    "503": (503, "serviceNotAvailable", "The service is unavailable."),
    "504": (504, "ErrorTimeoutExpired", "The request timed out."),
}


def rule_fits(target, name):
    """Whether `TARGET=NAME` is a rule: a name that only Google's errors have is not for Microsoft's routes."""
    if target not in TARGETS or name not in RULE_NAMES:
        return False
    return name not in GOOGLE_ONLY_NAMES or target in ("any", "google") or target.startswith("g-")


# ---- the answer and small helpers ----------------------------------------------------------------------------------------


@dataclass
class Answer:
    """What the stand-in says: a status and a body, or what the connection does instead (`close`: no answer; `cut`: the body stops there)."""

    status: int = 200
    body: bytes = b""
    ctype: str = "application/json"
    headers: list = field(default_factory=list)
    close: bool = False
    cut: int | None = None

    def json(self):
        return json.loads(self.body)


def jout(status, value, **headers):
    return Answer(
        status,
        json.dumps(value, separators=(",", ":")).encode(),
        headers=list(headers.items()),
    )


def b64url(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def sha256_challenge(verifier):
    return b64url(hashlib.sha256(verifier.encode()).digest())


def now_stamp(t):
    return time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime(t))


def stamp(t):
    """Graph's `dateTime` of a `dateTimeTimeZone`: `2026-11-20T09:00:00.0000000`."""
    return now_stamp(t) + ".0000000"


def zulu(t):
    return now_stamp(t) + "Z"


def secs_of(y, mo, d, h=0, mi=0, s=0):
    return int(datetime(y, mo, d, h, mi, s, tzinfo=timezone.utc).timestamp())


WALL_RE = re.compile(
    r"^(\d{4})-(\d\d)-(\d\d)(?:[T ](\d\d):(\d\d)(?::(\d\d)(?:\.\d+)?)?)?(Z|z|[+\- ]\d\d:\d\d)?$"
)


def parse_wall(text):
    """`(wall seconds, offset seconds or None)` of `YYYY-MM-DD[Thh:mm[:ss[.f]]][Z|±hh:mm]`, else None."""
    m = WALL_RE.match(text)
    if not m:
        return None
    y, mo, d, h, mi, s, tail = m.groups()
    try:
        wall = secs_of(int(y), int(mo), int(d), int(h or 0), int(mi or 0), int(s or 0))
    except ValueError:
        return None
    if tail is None:
        return wall, None
    if tail in "Zz":
        return wall, 0
    east = int(tail[1:3]) * 3600 + int(tail[4:6]) * 60
    return wall, -east if tail[
        0
    ] == "-" else east  # a decoded `+` in a query is a space


def zone_to_utc(wall, zone):
    """The UTC instant of a wall clock in a zone named the Windows way or the IANA way; None for a zone the fake does not know."""
    name = WINDOWS.get(zone, zone)
    if name in ("UTC", "Etc/UTC", "GMT", "Z"):
        return wall
    if ZoneInfo is None:
        return None
    try:
        tz = ZoneInfo(name)
    except Exception:  # unknown key, or no tz database on this machine
        return None
    naive = datetime(1970, 1, 1) + timedelta(seconds=wall)
    return int(naive.replace(tzinfo=tz).timestamp())


def strip_html(text):
    text = re.sub(r"(?is)<head.*?</head>", "", text)
    return html.unescape(re.sub(r"<[^>]*>", "", text)).strip()


def mutable_id(i):
    return "AAMk" + i[4:] if i.startswith("AAkA") else i


def immutable_id(i):
    return "AAkA" + i[4:] if i.startswith("AAMk") else i


def change_key(seq):
    return f"DwAAABYAAA{seq:06x}"


def etag_of(seq):
    return f'W/"{change_key(seq)}"'


def parse_query(text, plus=False):
    pairs = []
    for part in text.split("&"):
        if not part:
            continue
        key, _, value = part.partition("=")
        if plus:
            key, value = key.replace("+", " "), value.replace("+", " ")
        pairs.append((unquote(key), unquote(value)))
    return pairs


def first(pairs, name):
    return next((v for k, v in pairs if k == name), None)


def forward_address(state):
    """The address the forwarding page may send the browser to for a `state`, else None."""
    _, dot, address = (state or "").partition(".")
    if not dot or not address:
        return None
    if re.fullmatch(LOCAL_RE, address) and len(address) <= ADDRESS_MAX:
        return address
    m = re.fullmatch(r"(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})", address)
    if not m or any(len(p) > 1 and p[0] == "0" for p in m.groups()):
        return None
    o = [int(p) for p in m.groups()]
    if any(n > 255 for n in o):
        return None
    private = (
        o[0] == 10
        or (o[0] == 172 and 16 <= o[1] <= 31)
        or (o[0] == 192 and o[1] == 168)
    )
    return address if private else None


# ---- the forwarding page and the sign-in page ----------------------------------------------------------------------------

PAGE_HEAD = (
    '<!doctype html><html lang="en"><head><meta charset="utf-8">'
    '<meta name="viewport" content="width=device-width,initial-scale=1">'
    '<meta name="referrer" content="no-referrer"><title>{title}</title></head><body>'
)

FORWARD_SCRIPT = (
    "(function () {\n"
    "  var query = location.search;\n"
    "  var state = new URLSearchParams(query).get('state') || '';\n"
    "  var dot = state.indexOf('.');\n"
    "  var address = dot < 0 ? '' : state.slice(dot + 1);\n"
    "  function allowed(a) {\n"
    "    if (new RegExp("
    + json.dumps(LOCAL_RE)
    + ").test(a) && a.length <= "
    + str(ADDRESS_MAX)
    + ") { return true; }\n"
    "    var m = /^(\\d{1,3})\\.(\\d{1,3})\\.(\\d{1,3})\\.(\\d{1,3})$/.exec(a);\n"
    "    if (!m) { return false; }\n"
    "    var parts = m.slice(1);\n"
    "    if (parts.some(function (p) { return p.length > 1 && p.charAt(0) === '0'; })) { return false; }\n"
    "    var o = parts.map(Number);\n"
    "    if (o.some(function (n) { return n > 255; })) { return false; }\n"
    "    return o[0] === 10 || (o[0] === 172 && o[1] >= 16 && o[1] <= 31) || (o[0] === 192 && o[1] === 168);\n"
    "  }\n"
    "  if (allowed(address)) {\n"
    "    location.replace('http://' + address + '/connect/back' + query);\n"
    "  } else {\n"
    "    document.getElementById('refused').hidden = false;\n"
    "  }\n"
    "})();\n"
)


def forward_page():
    """The LAN copy of `https://micronota.io/connect/`: a static page, one inline script, no other resource."""
    return (
        PAGE_HEAD.format(title="microNOTA: back to your device")
        + "<h1>Going back to your microNOTA</h1>"
        "<p>This page sends your browser back to the device on your home network. It keeps nothing.</p>"
        "<p>If nothing happens, copy the whole address of this page from the address bar into the box on the "
        "device's own page (Connections, Paste the address).</p>"
        '<p id="refused" hidden>The sign-in does not name a device on your home network, so this page goes nowhere. '
        "Start again from the device's page.</p>"
        "<script>\n" + FORWARD_SCRIPT + "</script></body></html>\n"
    )


def error_page(text):
    return (
        PAGE_HEAD.format(title="Sign in")
        + "<h1>Sign-in error</h1><p>"
        + html.escape(text)
        + "</p></body></html>\n"
    ).encode()


def html_answer(status, body, extra=()):
    ans = Answer(
        status,
        body if isinstance(body, bytes) else body.encode(),
        "text/html; charset=utf-8",
    )
    ans.headers = [
        ("Cache-Control", "no-store"),
        ("Referrer-Policy", "no-referrer"),
        *extra,
    ]
    return ans


# ---- what the stand-in holds ---------------------------------------------------------------------------------------------


@dataclass
class Slot:
    value: object
    seq: int
    born: int
    gone: bool = False


@dataclass
class Coll:
    slots: dict = field(default_factory=dict)
    floor: int = 0

    def live(self, ident):
        slot = self.slots.get(ident)
        return slot if slot and not slot.gone else None


@dataclass
class Cal:
    id: str
    name: str
    can_edit: bool = True
    default: bool = False


@dataclass
class ListMeta:
    name: str
    wellknown: str = "none"


@dataclass
class Linked:
    id: str = ""
    web_url: str = ""
    app: str = ""
    display: str = ""
    external_id: str = ""


@dataclass
class Event:
    id: str = ""
    subject: str = ""
    notes: str = ""
    html: bool = False
    start: int = 0
    end: int = 0
    all_day: bool = False
    zone: str = "UTC"
    zone_end: str = "UTC"
    place: str = ""
    reminder_on: bool = False
    reminder_minutes: int = 15
    txn: str | None = None
    series: str | None = None
    exception: bool = False
    attendees: list = field(default_factory=list)
    categories: list = field(default_factory=list)
    importance: str = "normal"
    created: int = 0
    modified: int = 0


@dataclass
class Task:
    id: str = ""
    title: str = ""
    notes: str = ""
    importance: str = "normal"
    status: str = "notStarted"
    reminder: tuple | None = None
    due: tuple | None = None
    completed: tuple | None = None
    categories: list = field(default_factory=list)
    linked: list = field(default_factory=list)
    created: int = 0
    modified: int = 0


@dataclass
class Rule:
    target: str
    name: str
    left: int | None = None  # None: every time


class BadRequest(Exception):
    """A Graph error answer raised inside a handler."""

    def __init__(self, status, code, message):
        super().__init__(message)
        self.answer = gerr(status, code, message)


def gerr(status, code, message):
    return jout(
        status,
        {
            "error": {
                "code": code,
                "message": message,
                "innerError": {
                    "date": "2026-11-19T10:00:00",
                    "request-id": "0b1c2d3e-0000-0000-0000-000000000001",
                    "client-request-id": "0b1c2d3e-0000-0000-0000-000000000002",
                },
            }
        },
    )


def oerr(status, error, code, text, **headers):
    return jout(
        status,
        {
            "error": error,
            "error_description": f"AADSTS{code}: {text}\r\nTrace ID: 0b1c2d3e-0000-0000-0000-000000000001\r\n"
            "Correlation ID: 0b1c2d3e-0000-0000-0000-000000000002\r\nTimestamp: 2026-11-19 10:00:00Z",
            "error_codes": [code],
            "timestamp": "2026-11-19 10:00:00Z",
            "trace_id": "0b1c2d3e-0000-0000-0000-000000000001",
            "correlation_id": "0b1c2d3e-0000-0000-0000-000000000002",
            "error_uri": f"https://login.microsoftonline.com/error?code={code}",
        },
        **headers,
    )


# ---- the stand-in --------------------------------------------------------------------------------------------------------


class ConnFake:
    """Microsoft's sign-in and Graph. `handle` answers one request; the rest is what a test or a board run acts through."""

    def __init__(
        self, record=None, control=None, log=None, clock=time.time, retry_after=5
    ):
        self.lock = threading.RLock()
        self.clock = clock
        self.log = log or (lambda *a, **k: None)
        self.record_path = Path(record) if record else None
        self.control = Path(control) if control else None
        self.retry_after = retry_after
        self.requests = []
        self.rules = []
        self.auto = "ask"
        # the app registration and the account
        self.client = None  # None: any client id is the registered one
        self.secret = None  # None: a public client
        self.tenant = None  # None: any well-formed tenant
        self.redirects = []  # empty: any http(s) redirect_uri
        self.account = ("Ada Lovelace", "ada@example.com")
        self.rotation = "strict"
        self.lifetime = None  # requests an access token serves; None: until expired
        self.access_len, self.refresh_len = 1200, 800
        self.codes = {}
        self.refresh = {}  # refresh token -> scope
        self.access = {}  # access token -> requests left (None: no limit)
        self.revoked = False
        self.counter = 0
        self.redeemed = self.refreshed = 0
        # Graph
        self.seq = 0
        self.ids = 0
        self.cals = []
        self.events = {}
        self.lists = Coll()
        self.tasks = {}
        self.page = None
        self.select = "honour"
        self.dedupe = True
        self.title_max = TITLE_MAX
        self.item_max = ITEM_MAX
        self.link_pad = 0
        self.inline_linked = True
        self.mark_revoked_file = False
        self.google = GoogleSide(self)

    # -- the registration -------------------------------------------------------------------------------------------------

    def set_client(self, client=None, secret=None):
        self.client, self.secret = client, secret

    def expire_access(self):
        self.access.clear()

    def set_access_requests(self, n):
        self.lifetime = n

    def revoke_grants(self):
        self.revoked = True

    def restore_grants(self):
        self.revoked = False

    def script(self, text):
        """Adds the rules of `TARGET=NAME[*COUNT]`."""
        target, _, rest = text.partition("=")
        name, _, count = rest.partition("*")
        if not rule_fits(target, name) or (count and not count.isdigit()):
            raise ValueError(
                f"bad rule {text!r}: TARGET={'|'.join(TARGETS)} NAME={'|'.join(RULE_NAMES)} [*COUNT]"
            )
        self.rules.append(Rule(target, name, int(count) if count else None))

    def clear_script(self):
        self.rules.clear()

    def token(self, tag, length):
        self.counter += 1
        t = f"{tag}{self.counter:04d}" + secrets.token_hex(4)
        return t + "a" * max(0, length - len(t))

    # -- the other user's side (what a test or the run acts through) -----------------------------------------------------

    def bump(self):
        self.seq += 1
        return self.seq

    def next_id(self, prefix):
        self.ids += 1
        return f"{prefix}{self.ids:06d}"

    def add_calendar(self, name, can_edit=True, default=False):
        cal = Cal(self.next_id("AAMkCal"), name, can_edit, default or not self.cals)
        self.cals.append(cal)
        self.events[cal.id] = Coll()
        return cal.id

    def add_event(self, cal, subject, start, end, **fields):
        now = int(self.clock())
        event = Event(
            self.next_id("AAkAEv"),
            subject,
            start=start,
            end=end,
            created=now,
            modified=now,
            **fields,
        )
        seq = self.bump()
        self.events[cal].slots[event.id] = Slot(event, seq, seq)
        return event.id

    def edit_event(self, cal, ident, **fields):
        slot = self.events[cal].live(ident)
        for k, v in fields.items():
            setattr(slot.value, k, v)
        slot.value.modified = int(self.clock())
        slot.seq = self.bump()

    def remove_event(self, cal, ident):
        slot = self.events[cal].live(ident)
        slot.gone, slot.seq = True, self.bump()

    def add_list(self, name, wellknown="none"):
        ident = self.next_id("AQMkList")
        seq = self.bump()
        self.lists.slots[ident] = Slot(ListMeta(name, wellknown), seq, seq)
        self.tasks[ident] = Coll()
        return ident

    def add_task(self, list_id, title, **fields):
        now = int(self.clock())
        task = Task(self.next_id("AAkATsk"), title, created=now, modified=now, **fields)
        seq = self.bump()
        self.tasks[list_id].slots[task.id] = Slot(task, seq, seq)
        return task.id

    def edit_task(self, list_id, ident, **fields):
        slot = self.tasks[list_id].live(ident)
        for k, v in fields.items():
            setattr(slot.value, k, v)
        slot.value.modified = int(self.clock())
        slot.seq = self.bump()

    def remove_task(self, list_id, ident):
        slot = self.tasks[list_id].live(ident)
        slot.gone, slot.seq = True, self.bump()

    def move_task(self, source, ident, target):
        """Another client moves a task: a deleted task in the old list, a new one (a new id) in the new."""
        old = self.tasks[source].live(ident).value
        self.remove_task(source, ident)
        return self.add_task(
            target, old.title, notes=old.notes, importance=old.importance, status=old.status, due=old.due,
            reminder=old.reminder, categories=list(old.categories),
            linked=[Linked(self.next_id("link-"), l.web_url, l.app, l.display, l.external_id) for l in old.linked],
        )  # fmt: skip

    def expire_events(self, cal=None):
        self.bump()
        for c in [self.events[cal]] if cal else self.events.values():
            c.floor = self.seq

    def expire_lists(self):
        self.bump()
        self.lists.floor = self.seq

    def expire_tasks(self, list_id=None):
        self.bump()
        for c in [self.tasks[list_id]] if list_id else self.tasks.values():
            c.floor = self.seq

    def seed(self):
        """What a fresh account holds: a calendar with two events around now, the To Do default list with a task, a read-only calendar."""
        now = int(self.clock())
        day = now - now % 86400
        cal = self.add_calendar("Calendar", default=True)
        self.add_calendar("Birthdays", can_edit=False)
        self.add_event(
            cal,
            "Dentist",
            day + 86400 + 9 * 3600,
            day + 86400 + 10 * 3600,
            place="Main Street 1",
            reminder_on=True,
        )
        self.add_event(
            cal,
            "Team lunch",
            day + 2 * 86400 + 12 * 3600,
            day + 2 * 86400 + 13 * 3600,
            html=True,
            notes="<p>Pizza</p>",
        )
        tasks = self.add_list("Tasks", "defaultList")
        self.add_list("Flagged Emails", "flaggedEmails")
        self.add_task(tasks, "Water the cactus")
        self.google.seed()
        return cal, tasks

    # -- the request log and the scripts ---------------------------------------------------------------------------------

    def record(self, entry):
        self.requests.append(entry)
        del self.requests[:-RECORD_MAX]
        if self.record_path:
            with self.record_path.open("a", encoding="utf-8") as fh:
                fh.write(json.dumps(entry, separators=(",", ":")) + "\n")

    def control_rules(self):
        """The `TARGET=NAME` lines of the control file and whether it says `revoke-grants`."""
        if not self.control:
            return [], False
        try:
            lines = self.control.read_text().splitlines()
        except OSError:
            return [], False
        rules, revoke = [], False
        for line in lines:
            line = line.split("#", 1)[0].strip()
            if line == "revoke-grants":
                revoke = True
            elif "=" in line:
                target, _, name = line.partition("=")
                if rule_fits(target, name):
                    rules.append(Rule(target, name))
        return rules, revoke

    def control_flag(self, word):
        """Whether a line of the control file is exactly `word` (`google-revoke-grants`)."""
        if not self.control:
            return False
        try:
            lines = self.control.read_text().splitlines()
        except OSError:
            return False
        return any(line.split("#", 1)[0].strip() == word for line in lines)

    def pick_fault(self, route, headers):
        hooked = (headers.get("X-Fake-Conn") or "").strip()
        if hooked in RULE_NAMES:
            return hooked
        groups = {route, "any"}
        if route.startswith("g-"):
            groups.add("google")
            groups.add("g-token" if route in G_TOKEN_ROUTES else "g-api")
        elif route in ("redeem", "refresh"):
            groups.add("token")
        elif route != "token":
            groups.add("api")
        for rule in self.rules:
            if rule.target in groups and rule.left != 0:
                if rule.left is not None:
                    rule.left -= 1
                return rule.name
        rules, _ = self.control_rules()
        return next((r.name for r in rules if r.target in groups), None)

    # -- one request ------------------------------------------------------------------------------------------------------

    def handle(self, method, target, headers, body=b"", browser=False):
        split = urlsplit(target)
        path, query = split.path, split.query
        with self.lock:
            if (
                browser
                and not (
                    TOKEN_RE.match(path)
                    and TOKEN_RE.match(path).group(2) == "authorize"
                )
                and path not in (PATH_FORWARD, G_AUTH)
            ):
                host, route, fault, ans = (
                    "browser",
                    "none",
                    None,
                    Answer(404, b"not found\n", "text/plain"),
                )
            else:
                host, route, fault, ans = self.dispatch(
                    method, path, query, headers, body, browser
                )
            entry = {
                "at": time.strftime("%H:%M:%S", time.gmtime(self.clock())),
                "host": host,
                "method": method,
                "route": route,
                "path": path,
                "params": sorted({k for k, _ in parse_query(query)}),
                "status": 0 if ans.close else ans.status,
                "fault": fault or "-",
                "bearer": (headers.get("Authorization") or "").startswith("Bearer "),
            }
            if route in G_TOKEN_ROUTES:
                names = parse_query(body.decode("utf-8", "replace"), plus=True)
                entry["form"] = sorted({k for k, _ in names})
            self.record(entry)
            self.log(
                "conn",
                host=host,
                method=method,
                route=route,
                status=ans.status,
                fault=fault or "-",
            )
            return ans

    def dispatch(self, method, path, query, headers, body, browser):
        m = TOKEN_RE.match(path)
        if path == PATH_FORWARD:
            return "browser", "forward", None, self.forward(method)
        if m and m.group(2) == "authorize":
            return (
                "browser",
                "authorize",
                None,
                self.authorize(method, m.group(1), query),
            )
        if m:
            return self.timed(
                "login",
                "token",
                method,
                headers,
                body,
                lambda r: self.token_endpoint(method, m.group(1), headers, body),
                token=True,
            )
        if path == G_AUTH:
            return (
                "browser",
                "g-authorize",
                None,
                self.google.authorize(method, query),
            )
        if path in (G_TOKEN, G_REVOKE):
            return self.google_oauth(path, method, headers, body)
        if path.startswith((G_CAL, G_TASKS)):
            return self.google_api(path, method, query, headers, body)
        if path.startswith(GRAPH_PREFIX):
            segs = [unquote(s) for s in path[len(GRAPH_PREFIX) :].split("/")]
            route = route_of(method, segs)
            return self.timed(
                "graph",
                route,
                method,
                headers,
                body,
                lambda r: self.api(method, route, segs, path, query, headers, body),
            )
        return (
            "graph",
            "unknown",
            None,
            gerr(400, "BadRequest", "Resource not found for the segment."),
        )

    def google_oauth(self, path, method, headers, body):
        form = parse_query(body.decode("utf-8", "replace"), plus=True)
        route, run = "g-revoke", self.google.revoke_endpoint
        if path == G_TOKEN:
            route = {
                "authorization_code": "g-redeem",
                "refresh_token": "g-refresh",
            }.get(first(form, "grant_type"), "g-token")
            run = self.google.token_endpoint
        return self.timed(
            "oauth", route, method, headers, body,
            lambda r: run(method, headers, body), google=True,
        )  # fmt: skip

    def google_api(self, path, method, query, headers, body):
        host = "calendar" if path.startswith(G_CAL) else "tasks"
        route, segs = google_route(method, path)
        if route == "g-unknown":
            return host, route, None, not_served()
        return self.timed(
            host, route, method, headers, body,
            lambda r: self.google.api(route, segs, method, query, headers, body), google=True,
        )  # fmt: skip

    def timed(self, host, route, method, headers, body, run, token=False, google=False):
        """Applies a scripted fault around `run` (the real answer)."""
        if token:
            grant = first(
                parse_query(body.decode("utf-8", "replace"), plus=True), "grant_type"
            )
            route = {"authorization_code": "redeem", "refresh_token": "refresh"}.get(
                grant, "token"
            )
        fault = self.pick_fault(route, headers)
        if fault == "fail":
            return host, route, fault, Answer(close=True)
        if fault in (None, "ok", "lost", "cut", "oversized"):
            ans = run(route)
            if fault == "lost":
                return host, route, fault, Answer(close=True)
            if fault == "cut":
                ans.cut = max(1, len(ans.body) // 2)
            if fault == "oversized":
                ans = oversize(ans)
            return host, route, fault, ans
        if google:
            wait = str(self.retry_after)
            return host, route, fault, self.google.fault_answer(fault, route in G_TOKEN_ROUTES, wait)
        return host, route, fault, self.fault_answer(fault, token)

    def fault_answer(self, fault, token):
        wait = str(self.retry_after)
        if fault == "garbage":
            return html_answer(200, "<html><body>Sign in to your account</body></html>")
        if fault == "redirect":
            return Answer(
                302,
                b"",
                "text/plain",
                [
                    (
                        "Location",
                        "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
                    )
                ],
            )
        if token:
            return {
                "invalid_grant": lambda: oerr(
                    400,
                    "invalid_grant",
                    50173,
                    "The provided grant has expired due to it being revoked, a fresh auth token is needed.",
                ),
                "invalid_client": lambda: oerr(
                    401, "invalid_client", 7000215, "Invalid client secret provided."
                ),
                "consent": lambda: oerr(
                    400,
                    "invalid_grant",
                    65001,
                    "The user or administrator has not consented to use the application.",
                ),
                "admin": lambda: oerr(
                    400,
                    "invalid_grant",
                    90094,
                    "Admin consent is required to access this resource.",
                ),
            }.get(fault, lambda: self.token_status(fault, wait))()
        status, code, text = STATUS_ERRORS.get(
            fault, (500, "generalException", "An internal error occurred.")
        )
        ans = gerr(status, code, text)
        if status in (429, 503):
            ans.headers.append(("Retry-After", wait))
        return ans

    def token_status(self, fault, wait):
        status = int(fault) if fault.isdigit() else 400
        ans = oerr(
            status,
            "temporarily_unavailable" if status >= 429 else "invalid_request",
            90033 if status >= 500 else 900144,
            "A scripted failure.",
        )
        if status in (429, 503):
            ans.headers.append(("Retry-After", wait))
        return ans

    # -- the browser's side ------------------------------------------------------------------------------------------------

    def forward(self, method):
        if method != "GET":
            return Answer(405, b"", "text/plain")
        return html_answer(200, forward_page())

    def authorize(self, method, tenant, query):
        if method != "GET":
            return Answer(405, b"", "text/plain")
        q = parse_query(query)
        bad = self.check_authorize(tenant, q)
        if bad:
            return html_answer(400, error_page(bad))
        redirect, state = first(q, "redirect_uri"), first(q, "state")
        scope = first(q, "scope") or ""
        asked = [s for s in scope.split(" ") if s]
        decision = first(q, "decision") or (self.auto if self.auto != "ask" else None)
        if any(s not in SCOPES for s in asked):
            return back(
                redirect,
                state,
                error="invalid_scope",
                error_description="AADSTS70011: The provided value for the input parameter 'scope' is not valid.",
            )
        if decision is None:
            return html_answer(200, self.sign_in_page(q, tenant, asked))
        return {
            "allow": lambda: self.grant(q, redirect, state, scope),
            "deny": lambda: back(
                redirect,
                state,
                error="access_denied",
                error_description="AADSTS65004: The user declined to consent to access the app.",
            ),
            "admin": lambda: back(
                redirect,
                state,
                error="access_denied",
                error_description="AADSTS90094: Admin consent is required for this application.",
            ),
            "login": lambda: back(
                redirect,
                state,
                error="login_required",
                error_description="AADSTS50058: A silent sign-in request was sent but no user is signed in.",
            ),
        }.get(decision, lambda: html_answer(400, error_page("unknown decision")))()

    def check_authorize(self, tenant, q):
        redirect = first(q, "redirect_uri") or ""
        if tenant not in ("common", "organizations", "consumers") and (
            not TENANT_RE.match(tenant) or self.tenant not in (None, tenant)
        ):
            return "AADSTS90002: Tenant not found."
        if self.tenant is not None and tenant not in ("common", self.tenant):
            return "AADSTS90002: Tenant not found."
        client = first(q, "client_id") or ""
        if not client or (self.client is not None and client != self.client):
            return "AADSTS700016: Application was not found in the directory."
        if not redirect.startswith(("http://", "https://")) or (
            self.redirects and redirect not in self.redirects
        ):
            return "AADSTS50011: The redirect URI specified in the request does not match the redirect URIs configured for the application."
        if first(q, "response_type") != "code":
            return "AADSTS70007: The response type is not supported."
        if first(q, "response_mode") not in (None, "query"):
            return "AADSTS70007: This stand-in answers response_mode=query only."
        challenge = first(q, "code_challenge") or ""
        if first(q, "code_challenge_method") != "S256" or not re.fullmatch(
            r"[A-Za-z0-9_-]{43}", challenge
        ):
            return "AADSTS9002325: Proof Key for Code Exchange is required (S256)."
        return None

    def grant(self, q, redirect, state, scope):
        code = self.token("code", 400)
        self.codes[code] = {
            "redirect": redirect,
            "challenge": first(q, "code_challenge"),
            "scope": scope,
            "client": first(q, "client_id"),
            "at": self.clock(),
            "used": False,
        }
        return back(redirect, state, code=code)

    def sign_in_page(self, q, tenant, asked):
        base = f"/{tenant}/oauth2/v2.0/authorize?" + "&".join(
            f"{quote(k, safe='')}={quote(v, safe='')}" for k, v in q if k != "decision"
        )
        name, address = self.account
        links = "".join(
            f'<li><a href="{html.escape(base)}&amp;decision={d}">{label}</a></li>'
            for d, label in (
                ("allow", "Allow"),
                ("deny", "Deny"),
                ("admin", "Admin consent required"),
                ("login", "Sign-in required"),
            )
        )
        scopes = "".join(f"<li>{html.escape(s)}</li>" for s in asked)
        return (
            PAGE_HEAD.format(title="Sign in")
            + f"<h1>microNOTA test sign-in</h1><p>Account: {html.escape(name)} ({html.escape(address)})</p>"
            f"<p>The device asks for:</p><ul>{scopes}</ul><p>Choose what the account does:</p><ul>{links}</ul></body></html>\n"
        )

    # -- the token endpoint ------------------------------------------------------------------------------------------------

    def token_endpoint(self, method, tenant, headers, body):
        if method != "POST":
            return Answer(405, b"", "text/plain")
        if self.tenant is not None and tenant not in (self.tenant, "common"):
            return oerr(400, "invalid_request", 90002, "Tenant not found.")
        if not (headers.get("Content-Type") or "").startswith(
            "application/x-www-form-urlencoded"
        ):
            return oerr(
                400,
                "invalid_request",
                900144,
                "The request body must contain the following parameter: 'grant_type'.",
            )
        form = parse_query(body.decode("utf-8", "replace"), plus=True)
        client = first(form, "client_id")
        if not client or (self.client is not None and client != self.client):
            return oerr(
                400,
                "unauthorized_client",
                700016,
                "Application with identifier was not found in the directory.",
            )
        sent = first(form, "client_secret")
        if self.secret is None and sent is not None:
            return oerr(
                401,
                "invalid_client",
                700025,
                "Client is public so neither 'client_assertion' nor 'client_secret' should be presented.",
            )
        if self.secret is not None and not (
            sent is not None and hmac.compare_digest(sent, self.secret)
        ):
            return oerr(
                401, "invalid_client", 7000215, "Invalid client secret provided."
            )
        grant = first(form, "grant_type")
        if grant == "authorization_code":
            return self.redeem(form)
        if grant == "refresh_token":
            return self.do_refresh(form)
        if grant is None:
            return oerr(
                400,
                "invalid_request",
                900144,
                "The request body must contain the following parameter: 'grant_type'.",
            )
        return oerr(
            400,
            "unsupported_grant_type",
            70003,
            "The app requested an unsupported grant type.",
        )

    def redeem(self, form):
        code, redirect, verifier = (
            first(form, "code"),
            first(form, "redirect_uri"),
            first(form, "code_verifier"),
        )
        if code is None or redirect is None:
            return oerr(
                400,
                "invalid_request",
                900144,
                "The request body must contain the following parameter: 'code'.",
            )
        known = self.codes.get(code)
        if known is None or self.clock() - known["at"] > CODE_LIFE:
            return oerr(
                400,
                "invalid_grant",
                70000,
                "The provided value for the 'code' parameter is not valid.",
            )
        if known["used"]:
            return oerr(
                400,
                "invalid_grant",
                54005,
                "OAuth2 Authorization code was already redeemed, please retry with a new valid code or use an existing refresh token.",
            )
        known["used"] = True
        if known["redirect"] != redirect:
            return oerr(
                400,
                "invalid_grant",
                50011,
                "The redirect URI specified in the request does not match.",
            )
        if verifier is None:
            return oerr(
                400,
                "invalid_request",
                9002325,
                "Proof Key for Code Exchange is required.",
            )
        if not self.check_pkce(verifier, known["challenge"]):
            return oerr(
                400,
                "invalid_grant",
                50148,
                "The code_verifier does not match the code_challenge supplied in the authorization request for PKCE.",
            )
        self.redeemed += 1
        scope = known["scope"]
        refresh = None
        if "offline_access" in scope.split(" "):
            refresh = self.token("0.A", self.refresh_len)
            self.refresh[refresh] = scope
        return self.tokens(scope, refresh)

    @staticmethod
    def check_pkce(verifier, challenge):
        return hmac.compare_digest(sha256_challenge(verifier), challenge)

    def do_refresh(self, form):
        old = first(form, "refresh_token")
        if old is None:
            return oerr(
                400,
                "invalid_request",
                900144,
                "The request body must contain the following parameter: 'refresh_token'.",
            )
        if self.revoked or self.control_rules()[1]:
            return oerr(
                400,
                "invalid_grant",
                50173,
                "The provided grant has expired due to it being revoked, a fresh auth token is needed.",
            )
        granted = self.refresh.get(old)
        if granted is None:
            return oerr(
                400,
                "invalid_grant",
                70000,
                "The provided value for the 'refresh_token' is not valid.",
            )
        scope = first(form, "scope") or granted
        if any(s not in granted.split(" ") for s in scope.split(" ")):
            return oerr(
                400,
                "invalid_scope",
                70011,
                "The provided value for the input parameter 'scope' is not valid.",
            )
        self.refreshed += 1
        new = None
        if self.rotation != "absent":
            new = self.token("0.A", self.refresh_len)
            if self.rotation == "strict":
                del self.refresh[old]
            self.refresh[new] = granted
        return self.tokens(scope, new)

    def tokens(self, scope, refresh):
        access = self.token("EwA", self.access_len)
        self.access[access] = self.lifetime
        body = {
            "token_type": "Bearer",
            "scope": scope,
            "expires_in": 3599,
            "ext_expires_in": 3599,
            "access_token": access,
        }
        if refresh:
            body["refresh_token"] = refresh
        if "openid" in scope.split(" "):
            body["id_token"] = self.id_token()
        return jout(200, body, **{"Cache-Control": "no-store"})

    def id_token(self):
        name, upn = self.account
        claims = {
            "aud": self.client or "client",
            "iss": "https://login.microsoftonline.com/9188040d-6c67-4c5b-b112-36a304b66dad/v2.0",
            "sub": "AAAAAAAAAAAAAAAAAAAAAIkzqFVrSaSaFHy782bbtaQ",
            "oid": "00000000-0000-0000-1234-5678abcdef01",
            "tid": "9188040d-6c67-4c5b-b112-36a304b66dad",
            "name": name,
            "preferred_username": upn,
            "ver": "2.0",
        }
        parts = ({"typ": "JWT", "alg": "RS256", "kid": "fake"}, claims)
        return ".".join(
            [
                *(b64url(json.dumps(p).encode()) for p in parts),
                b64url(b"signature-not-checked"),
            ]
        )

    # -- Graph -------------------------------------------------------------------------------------------------------------

    def check_bearer(self, headers):
        auth = headers.get("Authorization") or ""
        token = auth[7:].strip() if auth.startswith("Bearer ") else ""
        if token not in self.access:
            return gerr(
                401,
                "InvalidAuthenticationToken",
                "Access token has expired or is not yet valid."
                if token
                else "Access token is empty.",
            )
        left = self.access[token]
        if left is not None:
            if left <= 0:
                del self.access[token]
                return gerr(
                    401,
                    "InvalidAuthenticationToken",
                    "Access token has expired or is not yet valid.",
                )
            self.access[token] = left - 1
        return None

    def api(self, method, route, segs, path, query, headers, body):
        denied = self.check_bearer(headers)
        if denied:
            return denied
        call = Call(
            method,
            path,
            segs,
            parse_query(query),
            Prefer.parse(headers.get("Prefer")),
            headers.get("Content-Type"),
            headers.get("If-Match"),
            body,
        )
        try:
            return self.api_route(route, call)
        except BadRequest as bad:
            return bad.answer

    def api_route(self, route, c):
        s = c.segs
        table = {
            "calendars": lambda: self.calendars(c),
            "view": lambda: self.view_delta(c, s[1]),
            "create": lambda: self.create_event(c, s[1]),
            "event": lambda: self.event_op(c, s[1] if len(s) == 4 else None, s[-1]),
            "patch": lambda: self.event_op(c, s[1] if len(s) == 4 else None, s[-1]),
            "delete": lambda: self.event_op(c, s[1] if len(s) == 4 else None, s[-1]),
            "lists": lambda: (
                self.create_list(c) if c.method == "POST" else self.lists_all()
            ),
            "listsdelta": lambda: self.delta_out(
                self.lists,
                "ls",
                c,
                None,
                lambda i, sl, since, win: removed(i) if sl.gone else list_json(i, sl),
            ),
            "list": lambda: self.list_op(c, s[2]),
            "tasks": lambda: (
                self.create_task(c, s[2])
                if c.method == "POST"
                else self.tasks_all(c, s[2])
            ),
            "tasksdelta": lambda: self.tasks_delta(c, s[2]),
            "task": lambda: self.task_op(c, s[2], s[4]),
            "taskpatch": lambda: self.task_op(c, s[2], s[4]),
            "taskdelete": lambda: self.task_op(c, s[2], s[4]),
            "linked": lambda: self.linked_op(c, s[2], s[4]),
        }
        if route not in table:
            raise BadRequest(
                400,
                "BadRequest",
                f"Resource not found for the segment '{s[0] if s else ''}'.",
            )
        return table[route]()

    def page_size(self, c):
        top = first(c.query, "$top")
        return max(
            1,
            min(
                1000,
                self.page
                or c.prefer.page
                or (int(top) if top and top.isdigit() else None)
                or 50,
            ),
        )

    def make_view(self, c):
        select = first(c.query, "$select")
        if select and self.select == "refuse":
            raise BadRequest(
                400, "BadRequest", "The query option $select is not supported here."
            )
        if c.prefer.zone not in (None, "UTC"):
            raise BadRequest(
                400, "ErrorInvalidTimeZone", "The fake answers in UTC only."
            )
        return View(
            c.prefer.immutable,
            c.prefer.text,
            [x.strip() for x in select.split(",")]
            if select and self.select == "honour"
            else None,
            "linkedResources" in (first(c.query, "$expand") or ""),
        )

    def json_body(self, c):
        if len(c.body) > self.item_max:
            raise BadRequest(413, "RequestEntityTooLarge", "The request is too large.")
        if not (c.content_type or "").startswith("application/json"):
            raise BadRequest(
                415,
                "UnsupportedMediaType",
                "The request needs a Content-Type of application/json.",
            )
        try:
            value = json.loads(c.body)
        except ValueError:
            raise BadRequest(
                400, "BadRequest", "Unable to read JSON request payload."
            ) from None
        if not isinstance(value, dict):
            raise BadRequest(400, "BadRequest", "Unable to read JSON request payload.")
        return value

    @staticmethod
    def precondition(c, seq):
        if c.if_match and c.if_match != etag_of(seq):
            raise BadRequest(
                412,
                "PreconditionFailed",
                "The If-Match header does not match the current version.",
            )

    # calendars and events

    def calendars(self, c):
        size = self.page or (
            int(first(c.query, "$top"))
            if (first(c.query, "$top") or "").isdigit()
            else 1 << 30
        )
        skip = (
            int(first(c.query, "$skip") or 0)
            if (first(c.query, "$skip") or "0").isdigit()
            else 0
        )
        shown = [calendar_json(x) for x in self.cals][skip : skip + size]
        out = {"@odata.context": f"{GRAPH}/v1.0/$metadata#me/calendars", "value": shown}
        if skip + size < len(self.cals):
            out["@odata.nextLink"] = f"{GRAPH}{c.path}?$top={size}&$skip={skip + size}"
        return jout(200, out)

    def window(self, c):
        got = []
        for name in ("startDateTime", "endDateTime"):
            text = first(c.query, name)
            if text is None:
                raise BadRequest(
                    400,
                    "BadRequest",
                    f"The parameter {name} is required for the calendarView.",
                )
            wall = parse_wall(text)
            if wall is None:
                raise BadRequest(
                    400, "BadRequest", f"The parameter {name} cannot be read."
                )
            got.append(wall[0] - wall[1] if wall[1] is not None else wall[0])
        if got[1] < got[0]:
            raise BadRequest(400, "BadRequest", "The window ends before it starts.")
        return tuple(got)

    def calendar(self, ident):
        cal = next((x for x in self.cals if x.id == ident), None)
        if cal is None:
            raise not_found()
        return cal

    def view_delta(self, c, cal):
        self.calendar(cal)
        view = self.make_view(c)
        given = first(c.query, "$skiptoken") or first(c.query, "$deltatoken")
        win = self.window(c) if given is None else None

        def render(ident, slot, since, win):
            if slot.gone:
                return removed(view.event_id(ident))
            if win is None:
                return None
            e = slot.value
            if e.start < win[1] and e.end > win[0]:
                return event_json(slot, view)
            return (
                None
                if since == 0 or slot.born > since
                else removed(view.event_id(ident))
            )

        return self.delta_out(self.events[cal], f"ev/{cal}", c, win, render)

    def find_event(self, cal, ident):
        ident = immutable_id(ident)
        if cal is not None:
            self.calendar(cal)
        for cid in [cal] if cal else self.events:
            slot = self.events.get(cid, Coll()).live(ident)
            if slot:
                return cid, slot
        raise not_found()

    def event_answer(self, status, slot, view):
        ans = jout(status, event_json(slot, view), ETag=etag_of(slot.seq))
        if status == 201:
            ans.headers.append(
                ("Location", f"{GRAPH}/v1.0/me/events/{view.event_id(slot.value.id)}")
            )
        return ans

    def create_event(self, c, cal):
        view = self.make_view(c)
        if not self.calendar(cal).can_edit:
            raise denied()
        event = Event()
        apply_event(event, self.json_body(c), True, self.title_max)
        if self.dedupe and event.txn:
            held = next(
                (
                    s
                    for s in self.events[cal].slots.values()
                    if not s.gone and s.value.txn == event.txn
                ),
                None,
            )
            if held:
                return self.event_answer(201, held, view)
        now = int(self.clock())
        event.created = event.modified = now
        event.id = self.next_id("AAkAEv")
        seq = self.bump()
        slot = self.events[cal].slots[event.id] = Slot(event, seq, seq)
        return self.event_answer(201, slot, view)

    def event_op(self, c, cal, ident):
        view = self.make_view(c)
        cid, slot = self.find_event(cal, ident)
        if c.method == "GET":
            return self.event_answer(200, slot, view)
        if not self.calendar(cid).can_edit:
            raise denied()
        self.precondition(c, slot.seq)
        if c.method == "DELETE":
            self.remove_event(cid, slot.value.id)
            return Answer(204)
        if c.method == "PATCH":
            event = Event(**vars(slot.value))
            apply_event(event, self.json_body(c), False, self.title_max)
            event.exception = event.series is not None
            event.modified = int(self.clock())
            slot.value, slot.seq = event, self.bump()
            return self.event_answer(200, slot, view)
        raise BadRequest(405, "ErrorInvalidMethod", "The method is not allowed.")

    # To Do

    def list_slot(self, ident):
        slot = self.lists.live(ident)
        if slot is None:
            raise not_found()
        return slot

    def task_slot(self, list_id, ident):
        self.list_slot(list_id)
        slot = self.tasks.get(list_id, Coll()).live(ident)
        if slot is None:
            raise not_found()
        return slot

    def lists_all(self):
        value = [list_json(i, s) for i, s in self.lists.slots.items() if not s.gone]
        return jout(
            200,
            {"@odata.context": f"{GRAPH}/v1.0/$metadata#me/todo/lists", "value": value},
        )

    def list_answer(self, status, ident, slot):
        return jout(status, list_json(ident, slot), ETag=etag_of(slot.seq))

    def create_list(self, c):
        name = list_name(self.json_body(c), self.title_max)
        if name is None:
            raise BadRequest(
                400, "BadRequest", "The displayName of a list is required."
            )
        ident = self.add_list(name)
        return self.list_answer(201, ident, self.lists.slots[ident])

    def list_op(self, c, list_id):
        slot = self.list_slot(list_id)
        if c.method == "GET":
            return self.list_answer(200, list_id, slot)
        self.precondition(c, slot.seq)
        if c.method == "DELETE":
            if slot.value.wellknown != "none":
                raise denied()
            slot.gone, slot.seq = True, self.bump()
            return Answer(204)
        if c.method == "PATCH":
            name = list_name(self.json_body(c), self.title_max)
            if name is not None:
                slot.value.name, slot.seq = name, self.bump()
            return self.list_answer(200, list_id, slot)
        raise BadRequest(405, "ErrorInvalidMethod", "The method is not allowed.")

    def tasks_all(self, c, list_id):
        self.list_slot(list_id)
        view = self.make_view(c)
        value = [
            task_json(s, view)
            for s in self.tasks.get(list_id, Coll()).slots.values()
            if not s.gone
        ]
        return jout(200, {"value": value})

    def tasks_delta(self, c, list_id):
        self.list_slot(list_id)
        view = self.make_view(c)
        return self.delta_out(
            self.tasks[list_id], f"tk/{list_id}", c, None,
            lambda i, sl, since, win: removed(i) if sl.gone else task_json(sl, view),
        )  # fmt: skip

    def task_answer(self, status, slot, view):
        return jout(status, task_json(slot, view), ETag=etag_of(slot.seq))

    def create_task(self, c, list_id):
        self.list_slot(list_id)
        body = self.json_body(c)
        if "title" not in body:
            raise BadRequest(400, "BadRequest", "The title of a task is required.")
        task = Task()
        apply_task(task, body, self.title_max, int(self.clock()), self.inline_linked)
        now = int(self.clock())
        task.created = task.modified = now
        task.id = self.next_id("AAkATsk")
        for link in task.linked:
            link.id = self.next_id("link-")
        seq = self.bump()
        slot = self.tasks[list_id].slots[task.id] = Slot(task, seq, seq)
        return self.task_answer(201, slot, View(linked=True))

    def task_op(self, c, list_id, ident):
        view = self.make_view(c)
        slot = self.task_slot(list_id, ident)
        if c.method == "GET":
            return self.task_answer(200, slot, view)
        self.precondition(c, slot.seq)
        if c.method == "DELETE":
            self.remove_task(list_id, ident)
            return Answer(204)
        if c.method == "PATCH":
            task = Task(**vars(slot.value))
            task.linked = list(task.linked)
            apply_task(
                task, self.json_body(c), self.title_max, int(self.clock()), False
            )
            task.modified = int(self.clock())
            slot.value, slot.seq = task, self.bump()
            return self.task_answer(200, slot, view)
        raise BadRequest(405, "ErrorInvalidMethod", "The method is not allowed.")

    def linked_op(self, c, list_id, ident):
        slot = self.task_slot(list_id, ident)
        if c.method == "GET":
            return jout(200, {"value": [linked_json(x) for x in slot.value.linked]})
        if c.method != "POST":
            raise BadRequest(405, "ErrorInvalidMethod", "The method is not allowed.")
        link = linked_of(self.json_body(c))
        link.id = self.next_id("link-")
        slot.value.linked.append(link)
        slot.seq = self.bump()
        return jout(201, linked_json(link))

    # delta

    def delta_out(self, coll, name, c, first_win, render):
        """One page of a delta query over `coll`; a link of another collection is 400, one older than the floor 410."""
        given = first(c.query, "$skiptoken") or first(c.query, "$deltatoken")
        if given is None:
            since, upto, offset, win = 0, self.seq, 0, first_win
        else:
            cur = parse_cursor(given)
            if cur is None:
                raise BadRequest(400, "BadRequest", "The delta link is not valid.")
            kind, born, since0, upto0, offset, cname, win = cur
            if cname != name:
                raise BadRequest(
                    400, "BadRequest", "The delta link belongs to another resource."
                )
            if born < coll.floor:
                raise BadRequest(410, "syncStateNotFound", STATUS_ERRORS["410"][2])
            since, upto = (since0, upto0) if kind == "p" else (since0, self.seq)
            offset = offset if kind == "p" else 0
        first_read = since == 0
        found = sorted(
            (
                (i, s)
                for i, s in coll.slots.items()
                if since < s.seq <= upto
                and not (s.gone and (first_read or s.born > since))
            ),
            key=lambda p: (p[1].seq, p[0]),
        )
        size, values, used = self.page_size(c), [], 0
        for ident, slot in found[offset:]:
            if len(values) >= size:
                break
            used += 1
            v = render(ident, slot, since, win)
            if v is not None:
                values.append(v)
        more = offset + used < len(found)
        out = {"@odata.context": f"{GRAPH}/v1.0/$metadata#Collection", "value": values}
        pad = self.link_pad
        if more:
            out["@odata.nextLink"] = (
                f"{GRAPH}{c.path}?$skiptoken={cursor_text('p', upto, since, upto, offset + used, name, win, pad)}"
            )
        else:
            out["@odata.deltaLink"] = (
                f"{GRAPH}{c.path}?$deltatoken={cursor_text('d', upto, upto, upto, 0, name, win, pad)}"
            )
        return jout(200, out)


# ---- request, routes, cursors ---------------------------------------------------------------------------------------------


@dataclass
class Call:
    method: str
    path: str
    segs: list
    query: list
    prefer: "Prefer"
    content_type: str | None
    if_match: str | None
    body: bytes


@dataclass
class Prefer:
    immutable: bool = False
    text: bool = False
    zone: str | None = None
    page: int | None = None

    @staticmethod
    def parse(value):
        p = Prefer()
        for entry in re.findall(r'(?:[^,"]|"[^"]*")+', value or ""):
            key, _, val = entry.strip().partition("=")
            val = val.strip().strip('"')
            if key == "IdType":
                p.immutable = val == "ImmutableId"
            elif key == "outlook.body-content-type":
                p.text = val == "text"
            elif key == "outlook.timezone":
                p.zone = val
            elif key == "odata.maxpagesize" and val.isdigit():
                p.page = int(val)
        return p


@dataclass
class View:
    immutable: bool = False
    text: bool = False
    select: list | None = None
    linked: bool = False

    def event_id(self, ident):
        return ident if self.immutable else mutable_id(ident)

    def pick(self, value):
        if self.select is None:
            return value
        return {
            k: v
            for k, v in value.items()
            if k == "id" or k.startswith("@") or k in self.select
        }


def route_of(method, s):
    if s == ["calendars"]:
        return "calendars"
    if len(s) == 4 and s[0] == "calendars" and s[2:] == ["calendarView", "delta"]:
        return "view"
    verbs = {"GET": "event", "PATCH": "patch", "DELETE": "delete"}
    if len(s) == 3 and s[0] == "calendars" and s[2] == "events":
        return "create" if method == "POST" else "unknown"
    if (len(s) == 4 and s[0] == "calendars" and s[2] == "events") or (
        len(s) == 2 and s[0] == "events"
    ):
        return verbs.get(method, "unknown")
    if s[:2] == ["todo", "lists"]:
        n = len(s)
        if n == 2:
            return "lists"
        if n == 3:
            return "listsdelta" if s[2] == "delta" else "list"
        if n == 4 and s[3] == "tasks":
            return "tasks"
        if n == 5 and s[3] == "tasks":
            return (
                "tasksdelta"
                if s[4] == "delta"
                else {"GET": "task", "PATCH": "taskpatch", "DELETE": "taskdelete"}.get(
                    method, "unknown"
                )
            )
        if n == 6 and s[3] == "tasks" and s[5] == "linkedResources":
            return "linked"
    return "unknown"


def hexs(text):
    return text.encode().hex()


def cursor_text(kind, born, since, upto, offset, name, win, pad):
    w = f"{win[0]}|{win[1]}" if win else "-|-"
    t = hexs(f"{kind}|{born}|{since}|{upto}|{offset}|{name}|{w}")
    return t + "z" * max(0, pad - len(t))


def parse_cursor(token):
    try:
        text = bytes.fromhex(token.split("z")[0]).decode()
        kind, born, since, upto, offset, name, a, b = text.split("|")
        win = (int(a), int(b)) if a != "-" else None
        return kind, int(born), int(since), int(upto), int(offset), name, win
    except ValueError:
        return None


def not_found():
    return BadRequest(
        404, "ErrorItemNotFound", "The specified object was not found in the store."
    )


def denied():
    return BadRequest(
        403, "ErrorAccessDenied", "Access is denied. Check credentials and try again."
    )


def back(redirect, state, **params):
    if state is not None:
        params["state"] = state
    sep = "&" if "?" in redirect else "?"
    return Answer(
        302,
        b"",
        "text/plain",
        [
            ("Location", redirect + sep + urlencode(params, quote_via=quote)),
            ("Cache-Control", "no-store"),
        ],
    )


def oversize(ans):
    """Pads a valid JSON answer past the body limit (filler entries in `value`, else a long property)."""
    if ans.status >= 300:
        return ans
    value = ans.json()
    filler = {"id": "AAkAfiller", "subject": "x" * 2000, "title": "x" * 2000, "summary": "x" * 2000}
    key = "value" if isinstance(value.get("value"), list) else "items"
    if isinstance(value.get(key), list):
        while len(json.dumps(value)) <= BODY_MAX:
            value[key].append(dict(filler))
    elif "kind" in value:
        value["description"] = "x" * (BODY_MAX + 1)
    else:
        value["bodyPreview"] = "x" * (BODY_MAX + 1)
    out = jout(ans.status, value)
    out.headers = ans.headers + out.headers
    return out


# ---- Graph's shapes -----------------------------------------------------------------------------------------------------


def removed(ident):
    return {"id": ident, "@removed": {"reason": "deleted"}}


def event_json(slot, view):
    e = slot.value
    if view.text:
        ctype, content = "text", strip_html(e.notes) if e.html else e.notes
    elif e.html:
        ctype, content = "html", e.notes
    else:
        content = (
            '<html>\r\n<head>\r\n<meta http-equiv="Content-Type" content="text/html; charset=utf-8">\r\n</head>\r\n<body>'
            + html.escape(e.notes, quote=False)
            + "</body>\r\n</html>\r\n"
        )
        ctype = "html"
    kind = (
        "singleInstance"
        if e.series is None
        else ("exception" if e.exception else "occurrence")
    )
    v = {
        "@odata.etag": etag_of(slot.seq),
        "id": view.event_id(e.id),
        "createdDateTime": zulu(e.created),
        "lastModifiedDateTime": zulu(e.modified),
        "changeKey": change_key(slot.seq),
        "categories": e.categories,
        "originalStartTimeZone": e.zone,
        "originalEndTimeZone": e.zone_end,
        "iCalUId": "040000008200E00074C5B7101A82E008" + e.id,
        "reminderMinutesBeforeStart": e.reminder_minutes,
        "isReminderOn": e.reminder_on,
        "hasAttachments": False,
        "subject": e.subject,
        "bodyPreview": strip_html(e.notes)[:255],
        "importance": e.importance,
        "sensitivity": "normal",
        "isAllDay": e.all_day,
        "isCancelled": False,
        "isOrganizer": True,
        "showAs": "busy",
        "type": kind,
        "body": {"contentType": ctype, "content": content},
        "start": {"dateTime": stamp(e.start), "timeZone": "UTC"},
        "end": {"dateTime": stamp(e.end), "timeZone": "UTC"},
        "location": {
            "displayName": e.place,
            "locationType": "default",
            "uniqueIdType": "unknown",
        },
        "locations": [],
        "recurrence": None,
        "attendees": [
            {
                "type": "required",
                "status": {"response": "none", "time": "0001-01-01T00:00:00Z"},
                "emailAddress": {"name": a, "address": a},
            }
            for a in e.attendees
        ],
        "organizer": {
            "emailAddress": {"name": "Ada Lovelace", "address": "ada@example.com"}
        },
    }
    if e.txn:
        v["transactionId"] = e.txn
    if e.series:
        v["seriesMasterId"] = view.event_id(e.series)
    return view.pick(v)


def linked_json(l):
    return {
        "@odata.etag": 'W/"link"',
        "id": l.id,
        "webUrl": l.web_url,
        "applicationName": l.app,
        "displayName": l.display,
        "externalId": l.external_id,
    }


def task_json(slot, view):
    t = slot.value
    v = {
        "@odata.etag": etag_of(slot.seq),
        "id": t.id,
        "title": t.title,
        "body": {"content": t.notes, "contentType": "text"},
        "importance": t.importance,
        "status": t.status,
        "isReminderOn": t.reminder is not None,
        "createdDateTime": zulu(t.created),
        "lastModifiedDateTime": zulu(t.modified),
        "bodyLastModifiedDateTime": zulu(t.modified),
        "hasAttachments": False,
        "categories": t.categories,
    }
    if t.due:
        v["dueDateTime"] = {
            "dateTime": f"{t.due[0]}T00:00:00.0000000",
            "timeZone": t.due[1],
        }
    if t.reminder:
        v["reminderDateTime"] = {"dateTime": t.reminder[0], "timeZone": t.reminder[1]}
    if t.completed:
        v["completedDateTime"] = {
            "dateTime": t.completed[0],
            "timeZone": t.completed[1],
        }
    if view.linked:
        v["linkedResources"] = [linked_json(x) for x in t.linked]
    return view.pick(v)


def list_json(ident, slot):
    return {
        "@odata.etag": etag_of(slot.seq),
        "id": ident,
        "displayName": slot.value.name,
        "isOwner": True,
        "isShared": False,
        "wellknownListName": slot.value.wellknown,
    }


def calendar_json(c):
    return {
        "id": c.id,
        "name": c.name,
        "color": "auto",
        "hexColor": "",
        "isDefaultCalendar": c.default,
        "changeKey": "DwAAABYAAAA",
        "canShare": c.can_edit,
        "canViewPrivateItems": True,
        "canEdit": c.can_edit,
        "owner": {"name": "Ada Lovelace", "address": "ada@example.com"},
    }


# ---- reading a create or a PATCH body -------------------------------------------------------------------------------------


def bad(text):
    return BadRequest(400, "BadRequest", text)


def dtz(v):
    """`(utc, wall, zone)` of a `dateTimeTimeZone`."""
    if not isinstance(v, dict) or not isinstance(v.get("dateTime"), str):
        raise bad("The dateTime of a dateTimeTimeZone is missing.")
    zone = v.get("timeZone") or "UTC"
    parsed = parse_wall(v["dateTime"])
    if parsed is None:
        raise bad("The dateTime cannot be read.")
    wall, offset = parsed
    if offset is not None:
        return wall - offset, wall, zone
    utc = zone_to_utc(wall, zone)
    if utc is None:
        raise BadRequest(400, "ErrorInvalidTimeZone", "The time zone is not supported.")
    return utc, wall, zone


def text_of(v, key):
    got = v.get(key)
    if got is None:
        return None
    if not isinstance(got, str):
        raise bad(f"The property '{key}' must be a string.")
    return got


def flag_of(v, key):
    got = v.get(key)
    if got is None:
        return None
    if not isinstance(got, bool):
        raise bad(f"The property '{key}' must be a boolean.")
    return got


def strings_of(v, key):
    got = v.get(key)
    if got is None:
        return None
    if not isinstance(got, list) or not all(isinstance(x, str) for x in got):
        raise bad(f"The property '{key}' must hold strings.")
    return got


def body_of(v):
    got = v.get("body")
    if got is None:
        return None
    if not isinstance(got, dict):
        raise bad("The property 'body' must be an object.")
    kind = (text_of(got, "contentType") or "text").lower()
    if kind not in ("text", "html"):
        raise bad("The contentType of a body is text or html.")
    return text_of(got, "content") or "", kind == "html"


def title_check(title, maximum):
    if len(title) > maximum:
        raise BadRequest(400, "ErrorInvalidRequest", "The property is too long.")


def check_importance(v):
    got = text_of(v, "importance")
    if got is not None and got not in ("low", "normal", "high"):
        raise bad("The importance is low, normal or high.")
    return got


def apply_event(e, v, create, title_max):
    subject = text_of(v, "subject")
    if subject is not None:
        title_check(subject, title_max)
        e.subject = subject
    body = body_of(v)
    if body:
        e.notes, e.html = body
    if (on := flag_of(v, "isAllDay")) is not None:
        e.all_day = on
    place = (
        (v.get("location") or {}).get("displayName")
        if isinstance(v.get("location"), dict)
        else None
    )
    if isinstance(place, str):
        e.place = place
    if (on := flag_of(v, "isReminderOn")) is not None:
        e.reminder_on = on
    minutes = v.get("reminderMinutesBeforeStart")
    if isinstance(minutes, int) and not isinstance(minutes, bool):
        e.reminder_minutes = minutes
    if (txn := text_of(v, "transactionId")) is not None:
        e.txn = txn
    if (cats := strings_of(v, "categories")) is not None:
        e.categories = cats
    if (imp := check_importance(v)) is not None:
        e.importance = imp
    if isinstance(v.get("attendees"), list):
        e.attendees = [
            a["emailAddress"]["address"]
            for a in v["attendees"]
            if isinstance(a, dict)
            and isinstance(a.get("emailAddress"), dict)
            and "address" in a["emailAddress"]
        ]
    start = dtz(v["start"]) if "start" in v else None
    end = dtz(v["end"]) if "end" in v else None
    if create and (start is None or end is None):
        raise bad("The start and the end of an event are required.")
    for attr, zattr, given in (("start", "zone", start), ("end", "zone_end", end)):
        if given is None:
            continue
        utc, wall, zone = given
        if e.all_day:
            if wall % 86400:
                raise bad(
                    "The start and the end of an all-day event must be at midnight."
                )
            setattr(e, attr, wall)
        else:
            setattr(e, attr, utc)
        setattr(e, zattr, zone)
    if e.end < e.start:
        raise bad("The end of an event cannot be before its start.")


def local_of(v, key):
    """`None` (absent), `False` (null: clear) or `(stamp, zone)`."""
    if key not in v:
        return None
    if v[key] is None:
        return False
    _, wall, zone = dtz(v[key])
    return stamp(wall), zone


def due_of(v):
    got = local_of(v, "dueDateTime")
    return got if got is None or got is False else (got[0][:10], got[1])


def linked_of(v):
    if not isinstance(v, dict):
        raise bad("A linked resource must be an object.")
    return Linked(
        "",
        *(
            text_of(v, k) or ""
            for k in ("webUrl", "applicationName", "displayName", "externalId")
        ),
    )


def apply_task(t, v, title_max, now, inline_linked):
    title = text_of(v, "title")
    if title is not None:
        title_check(title, title_max)
        t.title = title
    body = body_of(v)
    if body:
        t.notes = body[0]
    if (imp := check_importance(v)) is not None:
        t.importance = imp
    status = text_of(v, "status")
    if status is not None:
        if status not in (
            "notStarted",
            "inProgress",
            "completed",
            "waitingOnOthers",
            "deferred",
        ):
            raise bad("The status is not one of the task statuses.")
        t.status = status
    if (cats := strings_of(v, "categories")) is not None:
        t.categories = cats
    due = due_of(v)
    if due is not None:
        t.due = due or None
    given = local_of(v, "reminderDateTime")
    on = flag_of(v, "isReminderOn")
    on = t.reminder is not None if on is None else on
    at = t.reminder if given is None else (given or None)
    if on and at is None:
        raise bad("A reminder needs a reminderDateTime.")
    t.reminder = at if on else None
    done = local_of(v, "completedDateTime")
    if done is not None:
        t.completed = done or None
    if t.status == "completed":
        t.completed = t.completed or (stamp(now), "UTC")
    else:
        t.completed = None
    if inline_linked and isinstance(v.get("linkedResources"), list):
        t.linked.extend(linked_of(x) for x in v["linkedResources"])


def list_name(v, title_max):
    name = text_of(v, "displayName")
    if name is not None:
        title_check(name, title_max)
    return name


# ---- Google --------------------------------------------------------------------------------------------------------------
# Provisional shapes, as `crates/sim/src/connect/google.rs` (`FakeGoogle`) reads Google's reference pages; the two fakes are kept
# to the same shapes. One origin serves oauth2.googleapis.com, www.googleapis.com and tasks.googleapis.com: the paths tell them apart.

G_AUTH = "/o/oauth2/v2/auth"
G_TOKEN = "/token"
G_REVOKE = "/revoke"
G_CAL = "/calendar/v3/"
G_TASKS = "/tasks/v1/"
GA = "https://www.googleapis.com/auth/"
G_IDENTITY = {
    "openid",
    "email",
    "profile",
    GA + "userinfo.email",
    GA + "userinfo.profile",
}


def scopes_of(*names):
    return {GA + n for n in names}


G_CAL_SCOPES = scopes_of(
    "calendar",
    "calendar.readonly",
    "calendar.events",
    "calendar.events.readonly",
    "calendar.calendarlist",
    "calendar.calendarlist.readonly",
)
G_TASKS_SCOPES = scopes_of("tasks", "tasks.readonly")
G_SCOPES = G_IDENTITY | G_CAL_SCOPES | G_TASKS_SCOPES
G_NEEDS = {  # route -> (scopes that allow a read, scopes that allow a write)
    "g-calendars": scopes_of("calendar", "calendar.readonly", "calendar.calendarlist", "calendar.calendarlist.readonly"),
    "events": scopes_of("calendar", "calendar.readonly", "calendar.events", "calendar.events.readonly"),
    "events-write": scopes_of("calendar", "calendar.events"),
    "tasks": scopes_of("tasks", "tasks.readonly"),
    "tasks-write": scopes_of("tasks"),
}  # fmt: skip
G_TOKEN_ROUTES = ("g-token", "g-redeem", "g-refresh", "g-revoke")
G_SYSTEM = {
    "fields",
    "alt",
    "prettyPrint",
    "quotaUser",
    "key",
    "access_token",
    "userIp",
}
G_ALLOWED = {
    "g-calendars": {"minAccessRole", "showHidden", "showDeleted", "maxResults", "pageToken"},
    "g-events": {"singleEvents", "timeMin", "timeMax", "updatedMin", "showDeleted", "orderBy", "timeZone", "maxResults", "pageToken", "syncToken"},
    "g-create": {"sendUpdates", "sendNotifications", "supportsAttachments", "conferenceDataVersion", "maxAttendees"},
    "g-event": {"timeZone", "alwaysIncludeEmail", "maxAttendees"},
    "g-patch": {"sendUpdates", "sendNotifications", "supportsAttachments", "conferenceDataVersion", "maxAttendees", "alwaysIncludeEmail"},
    "g-delete": {"sendUpdates", "sendNotifications"},
    "g-lists": {"maxResults", "pageToken"},
    "g-tasks": {"updatedMin", "showCompleted", "showDeleted", "showHidden", "maxResults", "pageToken"},
    "g-addtask": {"parent", "previous"},
}  # fmt: skip
G_STATUS = {  # fault name -> (status, reason, message, status text)
    "401": (401, "authError", "Invalid Credentials", "UNAUTHENTICATED"),
    "403": (403, "forbidden", "Forbidden", "PERMISSION_DENIED"),
    "404": (404, "notFound", "Not Found", "NOT_FOUND"),
    "409": (409, "duplicate", "The requested identifier already exists.", "ALREADY_EXISTS"),
    "410": (410, "deleted", "Resource has been deleted", ""),
    "412": (412, "conditionNotMet", "Precondition Failed", "FAILED_PRECONDITION"),
    "413": (413, "requestEntityTooLarge", "Request Entity Too Large", ""),
    "429": (429, "rateLimitExceeded", "Rate Limit Exceeded", "RESOURCE_EXHAUSTED"),
    "500": (500, "backendError", "Internal Error", "INTERNAL"),
    "502": (502, "backendError", "Bad Gateway", "UNAVAILABLE"),
    "503": (503, "backendError", "The service is currently unavailable.", "UNAVAILABLE"),
    "504": (504, "backendError", "Gateway Timeout", "DEADLINE_EXCEEDED"),
    "rate": (403, "rateLimitExceeded", "Calendar usage limits exceeded.", "PERMISSION_DENIED"),
    "userrate": (403, "userRateLimitExceeded", "User Rate Limit Exceeded.", "PERMISSION_DENIED"),
    "fullsync": (410, "fullSyncRequired", "Sync token is no longer valid, a full sync is required.", ""),
}  # fmt: skip
UTC_NAMES = ("UTC", "Etc/UTC", "GMT")
ROLES = ("freeBusyReader", "reader", "writer", "owner")
EVENT_ID_RE = re.compile(r"^[0-9a-v]{5,1024}$")
DATE_RE = re.compile(r"^\d{4}-\d\d-\d\d$")


class GBad(Exception):
    """A Google error answer raised inside a handler."""

    def __init__(self, status, reason, message, state=""):
        super().__init__(message)
        self.answer = gerror(status, reason, message, state)


def gerror(status, reason, message, state=""):
    error = {
        "code": status,
        "message": message,
        "errors": [{"message": message, "domain": "global", "reason": reason}],
    }
    if state:
        error["status"] = state
    return jout(status, {"error": error})


def gtoken_error(status, error, description, **headers):
    return jout(
        status,
        {"error": error, "error_description": description},
        **{"Cache-Control": "no-store", **headers},
    )


def rfc(ms):
    return now_stamp(ms // 1000) + f".{ms % 1000:03d}Z"


def parse_rfc(text):
    """Seconds of an RFC 3339 time with an offset (`T` and `Z` or `±hh:mm` required), else None."""
    if not isinstance(text, str) or "T" not in text.upper():
        return None
    got = parse_wall(text)
    if got is None or got[1] is None:
        return None
    return got[0] - got[1]


def valid_zone(name):
    if name in UTC_NAMES:
        return True
    if ZoneInfo is None or not isinstance(name, str) or not name:
        return False
    try:
        ZoneInfo(name)
    except Exception:  # unknown key, or no tz database on this machine
        return False
    return True


def local_json(secs, zone):
    if zone in UTC_NAMES:
        return now_stamp(secs) + "Z"
    off = int(datetime.fromtimestamp(secs, ZoneInfo(zone)).utcoffset().total_seconds())
    sign, mag = ("+", off) if off >= 0 else ("-", -off)
    return f"{now_stamp(secs + off)}{sign}{mag // 3600:02d}:{mag % 3600 // 60:02d}"


def date_secs(text):
    """UTC midnight seconds of `YYYY-MM-DD`, else None."""
    if not isinstance(text, str) or not DATE_RE.match(text):
        return None
    try:
        return secs_of(int(text[:4]), int(text[5:7]), int(text[8:10]))
    except ValueError:
        return None


def when(v, zone="UTC"):
    """A time of the other user's side: a `YYYY-MM-DD` string is a whole day, seconds are an instant in `zone`."""
    return ("date", v) if isinstance(v, str) else ("dt", int(v), zone)


def parse_mask(text):
    """`fields=items(id,start/dateTime),nextPageToken` as a tree (None: the whole value); ValueError if it does not parse."""
    pos = [0]

    def one():
        begin = pos[0]
        while pos[0] < len(text) and text[pos[0]] not in ",()/":
            pos[0] += 1
        name = text[begin : pos[0]]
        if not name:
            raise ValueError("empty name")
        node = None
        if text[pos[0] : pos[0] + 1] == "/":
            pos[0] += 1
            node = one()
        elif text[pos[0] : pos[0] + 1] == "(":
            pos[0] += 1
            node = many()
            if text[pos[0] : pos[0] + 1] != ")":
                raise ValueError("missing )")
            pos[0] += 1
        return {name: node}

    def many():
        tree = dict(one())
        while text[pos[0] : pos[0] + 1] == ",":
            pos[0] += 1
            tree.update(one())
        return tree

    tree = many()
    if pos[0] != len(text):
        raise ValueError("trailing text")
    return tree


def apply_mask(value, tree):
    if tree is None:
        return value
    if isinstance(value, list):
        return [apply_mask(v, tree) for v in value]
    if isinstance(value, dict):
        return {k: apply_mask(value[k], sub) for k, sub in tree.items() if k in value}
    return value


@dataclass
class GCal:
    id: str
    summary: str
    tz: str = "UTC"
    role: str = "owner"
    primary: bool = False
    hidden: bool = False
    deleted: bool = False
    events: dict = field(default_factory=dict)


@dataclass
class GEvent:
    id: str = ""
    status: str = "confirmed"
    summary: str = ""
    description: str = ""
    location: str = ""
    start: tuple = ("date", "1970-01-01")
    end: tuple = ("date", "1970-01-02")
    recurring: str | None = None
    original: tuple | None = None
    reminders: list | None = None  # None: the calendar's defaults
    attendees: list = field(default_factory=list)
    created: int = 0
    updated: int = 0  # ms
    changed: int = 0  # the server's change counter at the last change
    sequence: int = 0


@dataclass
class GList:
    id: str
    title: str
    updated: int = 0
    changed: int = 0
    tasks: dict = field(default_factory=dict)


@dataclass
class GTask:
    id: str = ""
    title: str = ""
    notes: str = ""
    status: str = "needsAction"
    due: str | None = None  # YYYY-MM-DD: the date part is all that is kept
    completed: int | None = None
    hidden: bool = False
    deleted: bool = False
    updated: int = 0
    changed: int = 0
    position: int = 0


@dataclass
class GCall:
    method: str
    segs: list
    query: list
    content_type: str | None
    if_match: str | None
    body: bytes


def google_route(method, path):
    """`(route, segments)` of a Calendar or Tasks path; route `g-unknown` for a path or verb that is not served."""
    if path.startswith(G_CAL):
        s = [unquote(x) for x in path[len(G_CAL) :].split("/")]
        if s[:2] == ["users", "me"] and s[2:3] == ["calendarList"]:
            if len(s) == 3:
                return ("g-calendars" if method == "GET" else "g-unknown"), s
            if len(s) == 4:
                return ("g-calendar" if method == "GET" else "g-unknown"), s
        if s[0] == "calendars" and s[2:3] == ["events"]:
            if len(s) == 3:
                return {"GET": "g-events", "POST": "g-create"}.get(
                    method, "g-unknown"
                ), s
            if len(s) == 4:
                return {"GET": "g-event", "PATCH": "g-patch", "DELETE": "g-delete"}.get(
                    method, "g-unknown"
                ), s
    else:
        s = [unquote(x) for x in path[len(G_TASKS) :].split("/")]
        if s[:3] == ["users", "@me", "lists"]:
            if len(s) == 3:
                return {"GET": "g-lists", "POST": "g-lists"}.get(method, "g-unknown"), s
            if len(s) == 4:
                return {"GET": "g-list", "PATCH": "g-list", "DELETE": "g-list"}.get(
                    method, "g-unknown"
                ), s
        if s[0] == "lists" and s[2:3] == ["tasks"]:
            if len(s) == 3:
                return {"GET": "g-tasks", "POST": "g-addtask"}.get(
                    method, "g-unknown"
                ), s
            if len(s) == 4:
                return {
                    "GET": "g-task",
                    "PATCH": "g-taskpatch",
                    "DELETE": "g-taskdelete",
                }.get(method, "g-unknown"), s
    return "g-unknown", s


def not_served():
    return html_answer(
        404,
        "<!DOCTYPE html><html><head><title>Error 404 (Not Found)!!1</title></head><body>404. That's an error.</body></html>",
    )


class GoogleSide:
    """Google's sign-in, token and revoke endpoints, Calendar and Tasks. `ConnFake` hands the requests over; the rest is what a test acts through."""

    def __init__(self, fake):
        self.fake = fake
        self.client = None  # None: any client id is the registered one
        self.secret = None  # None: no secret registered (one that is sent is accepted)
        self.redirects = []  # empty: any http(s) redirect_uri
        self.account = ("Ada Lovelace", "ada@example.com")
        self.rotation = "never"  # never | strict | lenient
        self.lifetime = None  # requests an access token serves; None: until expired
        self.access_len, self.refresh_len = 200, 103
        self.select = "honour"  # `fields`: honour | ignore | refuse
        self.item_max = ITEM_MAX
        self.title_max = 1024
        self.empty_pages = 0
        self.reset_state()

    def reset_state(self):
        self.codes = {}
        self.refresh = {}  # refresh token -> grant
        self.access = {}  # access token -> [grant, requests left]
        self.grants = {}  # grant -> {"scope", "dead"}
        self.revoked = False
        self.redeemed = self.refreshed = 0
        self.seq = 0
        self.ids = 0
        self.sync_floor = 0
        self.updated_floor_ms = 0
        self.cals = {}
        self.lists = {}

    # -- the registration -------------------------------------------------------------------------------------------------

    def set_client(self, client=None, secret=None):
        self.client, self.secret = client, secret

    def expire_access(self):
        self.access.clear()

    def set_access_requests(self, n):
        self.lifetime = n

    def revoke_grants(self):
        """The user takes the access back in their account: a refresh is `invalid_grant`, the API `401`."""
        self.revoked = True

    def restore_grants(self):
        self.revoked = False

    def expire_sync_tokens(self):
        self.sync_floor = self.bump()

    def forget_before(self, secs):
        """An `updatedMin` older than `secs` is `410 updatedMinTooLongAgo`."""
        self.updated_floor_ms = int(secs) * 1000

    # -- the other user's side (what a test or the run acts through) -----------------------------------------------------

    def now_ms(self):
        return int(self.fake.clock() * 1000)

    def bump(self):
        self.seq += 1
        return self.seq

    def new_id(self):
        self.ids += 1
        return f"{self.ids:08x}{secrets.token_hex(8)}"

    def add_calendar(
        self, ident, summary, role="owner", tz="UTC", primary=False, hidden=False
    ):
        self.cals[ident] = GCal(
            ident, summary, tz, role, primary or not self.cals, hidden
        )
        return ident

    def remove_calendar(self, ident):
        self.cals[ident].deleted = True

    def cal(self, ident):
        if ident == "primary":
            ident = next((c.id for c in self.cals.values() if c.primary), ident)
        found = self.cals.get(ident)
        return found if found and not found.deleted else None

    def add_event(self, cal, summary, start, end, zone="UTC", **fields):
        c = self.cal(cal)
        now = self.now_ms()
        e = GEvent(
            fields.pop("id", None) or self.new_id(),
            summary=summary,
            created=now,
            updated=now,
            changed=self.bump(),
        )
        e.start, e.end = when(start, zone), when(end, zone)
        for k, v in fields.items():
            setattr(e, k, v)
        c.events[e.id] = e
        return e.id

    def add_series(
        self,
        cal,
        master,
        summary,
        start,
        end,
        count=3,
        step=86400,
        zone="UTC",
        **fields,
    ):
        """The instances of a series (the fake holds a series only as them): `<master>_<start>` with `recurringEventId`."""
        out = []
        for i in range(count):
            a, b = start + i * step, end + i * step
            ident = f"{master}_{time.strftime('%Y%m%dT%H%M%SZ', time.gmtime(a))}"
            self.add_event(
                cal,
                summary,
                a,
                b,
                zone,
                id=ident,
                recurring=master,
                original=when(a, zone),
                **fields,
            )
            out.append(ident)
        return out

    def edit_event(self, cal, ident, **fields):
        e = self.cal(cal).events[ident]
        zone = e.start[2] if e.start[0] == "dt" else "UTC"
        for k, v in fields.items():
            setattr(e, k, when(v, zone) if k in ("start", "end") else v)
        self.touch(e)

    def remove_event(self, cal, ident):
        e = self.cal(cal).events[ident]
        e.status = "cancelled"
        self.touch(e)

    def purge_cancelled(self, cal):
        c = self.cal(cal)
        c.events = {k: e for k, e in c.events.items() if e.status != "cancelled"}

    def touch(self, e):
        e.updated, e.changed, e.sequence = self.now_ms(), self.bump(), e.sequence + 1

    def add_list(self, title):
        now = self.now_ms()
        lst = GList(self.new_id(), title, now, self.bump())
        self.lists[lst.id] = lst
        return lst.id

    def add_task(self, list_id, title, **fields):
        now = self.now_ms()
        t = GTask(
            self.new_id(), title, updated=now, changed=self.bump(), position=self.ids
        )
        for k, v in fields.items():
            setattr(t, k, v)
        self.lists[list_id].tasks[t.id] = t
        return t.id

    def edit_task(self, list_id, ident, **fields):
        t = self.lists[list_id].tasks[ident]
        for k, v in fields.items():
            setattr(t, k, v)
        self.touch_task(t)

    def complete_task_first_party(self, list_id, ident):
        """Completed in Google's own app: the task is `hidden` and listed only with `showHidden=true`."""
        t = self.lists[list_id].tasks[ident]
        t.status, t.completed, t.hidden = "completed", self.now_ms(), True
        self.touch_task(t)

    def remove_task(self, list_id, ident):
        t = self.lists[list_id].tasks[ident]
        t.deleted = True
        self.touch_task(t)

    def purge_deleted_tasks(self, list_id=None):
        for lst in [self.lists[list_id]] if list_id else self.lists.values():
            lst.tasks = {k: t for k, t in lst.tasks.items() if not t.deleted}

    def touch_task(self, t):
        t.updated, t.changed = self.now_ms(), self.bump()

    def seed(self):
        """What a fresh account holds: the primary calendar with two events around now, a read-only calendar, a task list with a task."""
        now = int(self.fake.clock())
        day = now - now % 86400
        mail = self.account[1]
        cal = self.add_calendar(mail, mail, tz="Europe/Berlin", primary=True)
        self.add_calendar(
            "en.usa#holiday@group.v.calendar.google.com",
            "Holidays in United States",
            "reader",
        )
        self.add_event(
            cal,
            "Dentist",
            day + 86400 + 9 * 3600,
            day + 86400 + 10 * 3600,
            "Europe/Berlin",
            location="Main Street 1",
        )
        self.add_event(
            cal,
            "Team lunch",
            day + 2 * 86400 + 12 * 3600,
            day + 2 * 86400 + 13 * 3600,
            "Europe/Berlin",
            description="Pizza",
        )
        tasks = self.add_list("My Tasks")
        self.add_task(tasks, "Water the cactus")
        return cal, tasks

    # -- the browser's side ------------------------------------------------------------------------------------------------

    def authorize(self, method, query):
        if method != "GET":
            return Answer(405, b"", "text/plain")
        q = parse_query(query)
        bad = self.check_authorize(q)
        if bad:
            return html_answer(400, error_page(bad))
        redirect, state = first(q, "redirect_uri"), first(q, "state")
        asked = [s for s in (first(q, "scope") or "").split(" ") if s]
        decision = first(q, "decision") or (
            self.fake.auto if self.fake.auto != "ask" else None
        )
        if decision is None:
            return html_answer(200, self.sign_in_page(q, asked))
        refused = {
            "deny": "access_denied",
            "admin": "admin_policy_enforced",
            "login": "login_required",
        }
        if decision in refused:
            return back(redirect, state, error=refused[decision])
        granted = {
            "allow": asked,
            "calendar": [s for s in asked if s in G_IDENTITY or s in G_CAL_SCOPES],
            "tasks": [s for s in asked if s in G_IDENTITY or s in G_TASKS_SCOPES],
        }.get(decision)
        if granted is None:
            return html_answer(400, error_page("unknown decision"))
        scope = " ".join(granted)
        code = self.fake.token("4/0A", 90)
        self.codes[code] = {
            "redirect": redirect,
            "challenge": first(q, "code_challenge"),
            "scope": scope,
            "client": first(q, "client_id"),
            "offline": first(q, "access_type") == "offline",
            "at": self.fake.clock(),
            "used": False,
        }
        return back(redirect, state, code=code, scope=scope)

    def check_authorize(self, q):
        redirect = first(q, "redirect_uri") or ""
        client = first(q, "client_id") or ""
        if not client or (self.client is not None and client != self.client):
            return "Error 401: invalid_client. The OAuth client was not found."
        if not redirect.startswith(("http://", "https://")) or (
            self.redirects and redirect not in self.redirects
        ):
            return "Error 400: redirect_uri_mismatch. The redirect URI in the request does not match the ones authorized for the OAuth client."
        if first(q, "response_type") != "code":
            return "Error 400: invalid_request. Missing required parameter: response_type=code."
        scopes = [s for s in (first(q, "scope") or "").split(" ") if s]
        if not scopes or any(s not in G_SCOPES for s in scopes):
            return "Error 400: invalid_scope. Some requested scopes were invalid."
        challenge = first(q, "code_challenge")
        if challenge is not None and (
            first(q, "code_challenge_method") != "S256"
            or not re.fullmatch(r"[A-Za-z0-9_-]{43}", challenge)
        ):
            return "Error 400: invalid_request. Invalid code_challenge (S256 only)."
        return None

    def sign_in_page(self, q, asked):
        base = (
            G_AUTH
            + "?"
            + "&".join(
                f"{quote(k, safe='')}={quote(v, safe='')}"
                for k, v in q
                if k != "decision"
            )
        )
        name, address = self.account
        links = "".join(
            f'<li><a href="{html.escape(base)}&amp;decision={d}">{label}</a></li>'
            for d, label in (
                ("allow", "Allow"),
                ("deny", "Deny"),
                ("calendar", "Allow Calendar only"),
                ("tasks", "Allow Tasks only"),
            )
        )
        scopes = "".join(f"<li>{html.escape(s)}</li>" for s in asked)
        return (
            PAGE_HEAD.format(title="Sign in with Google")
            + f"<h1>microNOTA test sign-in (Google)</h1><p>Account: {html.escape(name)} ({html.escape(address)})</p>"
            f"<p>The device asks for:</p><ul>{scopes}</ul><p>Choose what the account does:</p><ul>{links}</ul></body></html>\n"
        ).encode()

    # -- the token and revoke endpoints ---------------------------------------------------------------------------------------

    def form_request(self, method, headers, body):
        """`(form, None)` of a valid form post, else `(None, the error answer)`."""
        if method != "POST":
            return None, Answer(405, b"", "text/plain")
        if not (headers.get("Content-Type") or "").startswith(
            "application/x-www-form-urlencoded"
        ):
            return None, gtoken_error(
                400,
                "invalid_request",
                "Invalid Content-Type: the body must be application/x-www-form-urlencoded.",
            )
        return parse_query(body.decode("utf-8", "replace"), plus=True), None

    def token_endpoint(self, method, headers, body):
        form, bad = self.form_request(method, headers, body)
        if bad:
            return bad
        client = first(form, "client_id")
        if not client or (self.client is not None and client != self.client):
            return gtoken_error(
                401, "invalid_client", "The OAuth client was not found."
            )
        sent = first(form, "client_secret")
        if self.secret is not None:
            if sent is None:
                return gtoken_error(400, "invalid_request", "client_secret is missing.")
            if not hmac.compare_digest(sent, self.secret):
                return gtoken_error(401, "invalid_client", "Unauthorized")
        grant = first(form, "grant_type")
        if grant == "authorization_code":
            return self.redeem(form)
        if grant == "refresh_token":
            return self.do_refresh(form)
        if grant is None:
            return gtoken_error(
                400, "invalid_request", "Missing required parameter: grant_type"
            )
        return gtoken_error(
            400, "unsupported_grant_type", f"Invalid grant_type: {grant}"
        )

    def redeem(self, form):
        code, redirect, verifier = (
            first(form, "code"),
            first(form, "redirect_uri"),
            first(form, "code_verifier"),
        )
        if code is None:
            return gtoken_error(
                400, "invalid_request", "Missing required parameter: code"
            )
        known = self.codes.get(code)
        if (
            known is None
            or known["used"]
            or self.fake.clock() - known["at"] > CODE_LIFE
        ):
            return gtoken_error(400, "invalid_grant", "Bad Request")
        known["used"] = True
        if redirect is None:
            return gtoken_error(
                400, "invalid_request", "Missing required parameter: redirect_uri"
            )
        if known["redirect"] != redirect:
            return gtoken_error(400, "redirect_uri_mismatch", "Bad Request")
        if known["challenge"] is not None:
            if verifier is None:
                return gtoken_error(400, "invalid_grant", "Missing code verifier.")
            if not self.check_pkce(verifier, known["challenge"]):
                return gtoken_error(400, "invalid_grant", "Invalid code verifier.")
        self.redeemed += 1
        grant = self.fake.token("g", 8)
        self.grants[grant] = {"scope": known["scope"], "dead": False}
        refresh = None
        if known["offline"]:
            refresh = self.fake.token("1//", self.refresh_len)
            self.refresh[refresh] = grant
        return self.tokens(grant, refresh)

    @staticmethod
    def check_pkce(verifier, challenge):
        return hmac.compare_digest(sha256_challenge(verifier), challenge)

    def do_refresh(self, form):
        old = first(form, "refresh_token")
        if old is None:
            return gtoken_error(
                400, "invalid_request", "Missing required parameter: refresh_token"
            )
        grant = self.refresh.get(old)
        if grant is None:
            return gtoken_error(400, "invalid_grant", "Bad Request")
        if self.is_revoked(grant):
            return gtoken_error(
                400, "invalid_grant", "Token has been expired or revoked."
            )
        self.refreshed += 1
        new = None
        if self.rotation != "never":
            new = self.fake.token("1//", self.refresh_len)
            if self.rotation == "strict":
                del self.refresh[old]
            self.refresh[new] = grant
        return self.tokens(grant, new)

    def is_revoked(self, grant):
        return (
            self.revoked
            or self.grants[grant]["dead"]
            or self.fake.control_flag("google-revoke-grants")
        )

    def tokens(self, grant, refresh):
        scope = self.grants[grant]["scope"]
        access = self.fake.token("ya29.", self.access_len)
        self.access[access] = [grant, self.lifetime]
        body = {
            "access_token": access,
            "expires_in": 3599,
            "scope": scope,
            "token_type": "Bearer",
        }
        if refresh:
            body["refresh_token"] = refresh
        if "openid" in scope.split(" "):
            body["id_token"] = self.id_token(scope.split(" "))
        return jout(200, body, **{"Cache-Control": "no-store"})

    def id_token(self, scopes):
        name, address = self.account
        claims = {
            "iss": "https://accounts.google.com",
            "aud": self.client or "client",
            "sub": "110169484474386276334",
            "iat": int(self.fake.clock()),
            "exp": int(self.fake.clock()) + 3599,
        }
        if "email" in scopes or GA + "userinfo.email" in scopes:
            claims.update(email=address, email_verified=True)
        if "profile" in scopes or GA + "userinfo.profile" in scopes:
            claims["name"] = name
        parts = ({"alg": "RS256", "kid": "fake", "typ": "JWT"}, claims)
        return ".".join(
            [
                *(b64url(json.dumps(p).encode()) for p in parts),
                b64url(b"signature-not-checked"),
            ]
        )

    def revoke_endpoint(self, method, headers, body):
        form, bad = self.form_request(method, headers, body)
        if bad:
            return bad
        token = first(form, "token")
        if token is None:
            return gtoken_error(
                400, "invalid_request", "Missing required parameter: token"
            )
        grant = self.refresh.get(token) or (self.access.get(token) or [None])[0]
        if grant is None or self.is_revoked(grant):
            return gtoken_error(400, "invalid_token", "Token expired or revoked")
        self.grants[grant]["dead"] = True
        self.access = {t: v for t, v in self.access.items() if v[0] != grant}
        return Answer(200, b"", "application/json; charset=utf-8")

    # -- faults -----------------------------------------------------------------------------------------------------------

    def fault_answer(self, fault, token, wait):
        if fault == "garbage":
            return html_answer(
                200, "<html><body>Sign in - Google Accounts</body></html>"
            )
        if fault == "redirect":
            return Answer(
                302,
                b"",
                "text/plain",
                [("Location", "https://accounts.google.com/signin/v2/identifier")],
            )
        if token:
            return {
                "invalid_grant": lambda: gtoken_error(
                    400, "invalid_grant", "Token has been expired or revoked."
                ),
                "invalid_client": lambda: gtoken_error(
                    401, "invalid_client", "The OAuth client was not found."
                ),
                "consent": lambda: gtoken_error(400, "invalid_grant", "Bad Request"),
                "admin": lambda: gtoken_error(
                    400,
                    "admin_policy_enforced",
                    "The administrator has restricted this application.",
                ),
            }.get(fault, lambda: self.token_status(fault, wait))()
        status, reason, message, state = G_STATUS.get(fault, G_STATUS["500"])
        ans = gerror(status, reason, message, state)
        if fault in ("429", "503"):
            ans.headers.append(("Retry-After", wait))
        return ans

    @staticmethod
    def token_status(fault, wait):
        status = int(fault) if fault.isdigit() else 400
        if status >= 500:
            ans = gtoken_error(status, "internal_failure", "Backend Error")
        elif status == 429:
            ans = gtoken_error(status, "rate_limit_exceeded", "Too many requests")
        else:
            ans = gtoken_error(status, "invalid_request", "A scripted failure.")
        if status in (429, 503):
            ans.headers.append(("Retry-After", wait))
        return ans

    # -- Calendar and Tasks -----------------------------------------------------------------------------------------------

    def check_bearer(self, headers, need):
        auth = headers.get("Authorization") or ""
        token = auth[7:].strip() if auth.startswith("Bearer ") else ""
        entry = self.access.get(token)
        if entry is None or self.is_revoked(entry[0]):
            raise GBad(401, "authError", "Invalid Credentials", "UNAUTHENTICATED")
        left = entry[1]
        if left is not None:
            if left <= 0:
                del self.access[token]
                raise GBad(401, "authError", "Invalid Credentials", "UNAUTHENTICATED")
            entry[1] = left - 1
        if not set(self.grants[entry[0]]["scope"].split(" ")) & need:
            raise GBad(
                403,
                "insufficientPermissions",
                "Request had insufficient authentication scopes.",
                "PERMISSION_DENIED",
            )

    def api(self, route, segs, method, query, headers, body):
        c = GCall(
            method,
            segs,
            parse_query(query),
            headers.get("Content-Type"),
            headers.get("If-Match"),
            body,
        )
        try:
            self.check_bearer(headers, self.need(route, method))
            self.check_query(route, method, c)
            mask = self.mask(c)
            ans = getattr(self, "do_" + route[2:].replace("-", "_"))(c, segs)
            if mask is not None and ans.status == 200 and ans.body:
                out = jout(200, apply_mask(ans.json(), mask))
                out.headers = ans.headers + out.headers
                ans = out
            return ans
        except GBad as bad:
            return bad.answer

    @staticmethod
    def need(route, method):
        if route in ("g-calendars", "g-calendar"):
            return G_NEEDS["g-calendars"]
        write = method != "GET"
        if route in ("g-events", "g-event", "g-create", "g-patch", "g-delete"):
            return G_NEEDS["events-write" if write else "events"]
        return G_NEEDS["tasks-write" if write else "tasks"]

    def check_query(self, route, method, c):
        allowed = set()
        if (route, method) != ("g-lists", "POST"):
            allowed = G_ALLOWED.get(route, set())
        for k, _ in c.query:
            if k not in allowed and k not in G_SYSTEM:
                raise GBad(
                    400,
                    "invalid",
                    f"Unknown name \"{k}\": Cannot bind query parameter. Field '{k}' could not be found in request message.",
                    "INVALID_ARGUMENT",
                )

    def mask(self, c):
        text = first(c.query, "fields")
        if text is None or self.select == "ignore":
            return None
        if self.select == "refuse":
            raise GBad(
                400,
                "invalidParameter",
                "Invalid field selection " + text,
                "INVALID_ARGUMENT",
            )
        try:
            return parse_mask(text)
        except ValueError:
            raise GBad(
                400,
                "invalidParameter",
                "Invalid field selection " + text,
                "INVALID_ARGUMENT",
            ) from None

    def invalid(self, message):
        return GBad(400, "invalid", message, "INVALID_ARGUMENT")

    def qbool(self, c, name, default):
        v = first(c.query, name)
        if v is None:
            return default
        if v not in ("true", "false"):
            raise self.invalid(f"Invalid value for: {name}")
        return v == "true"

    def qtime(self, c, name):
        v = first(c.query, name)
        if v is None:
            return None
        secs = parse_rfc(v)
        if secs is None:
            raise self.invalid(
                f"Bad Request: {name} must be an RFC 3339 timestamp with a mandatory time zone offset."
            )
        return secs

    def qsize(self, c, default, top):
        v = first(c.query, "maxResults")
        if v is None:
            return default
        if not v.isdigit() or int(v) < 1:
            raise self.invalid("Invalid value for: maxResults")
        return min(int(v), top)

    def json_object(self, c):
        if (c.content_type or "").split(";")[0].strip().lower() != "application/json":
            raise GBad(415, "unsupportedMediaType", "Unsupported Media Type")
        if len(c.body) > self.item_max:
            raise GBad(413, "requestEntityTooLarge", "Request Entity Too Large")
        try:
            v = json.loads(c.body)
        except ValueError:
            raise GBad(400, "parseError", "Parse Error") from None
        if not isinstance(v, dict):
            raise GBad(400, "parseError", "Parse Error")
        return v

    # paging: a token belongs to its query and carries the position and how many empty pages were already answered

    def page(self, c, items, size):
        sig = hashlib.sha256(
            json.dumps(
                sorted(
                    (k, v)
                    for k, v in c.query
                    if k not in ("pageToken", "maxResults", "fields")
                )
            ).encode()
        ).hexdigest()[:12]
        token, offset, empties = first(c.query, "pageToken"), 0, 0
        if token:
            try:
                got, off, emp = bytes.fromhex(token).decode().split("|")
                offset, empties = int(off), int(emp)
            except ValueError:
                raise self.invalid("Invalid Value") from None
            if got != sig:
                raise self.invalid("Invalid Value")
        if empties < self.empty_pages:
            return [], hexs(f"{sig}|{offset}|{empties + 1}")
        page = items[offset : offset + size]
        nxt = (
            hexs(f"{sig}|{offset + size}|{empties}")
            if offset + size < len(items)
            else None
        )
        return page, nxt

    # -- the calendar list ------------------------------------------------------------------------------------------------

    def do_calendars(self, c, segs):
        show_hidden, show_deleted = (
            self.qbool(c, "showHidden", False),
            self.qbool(c, "showDeleted", False),
        )
        floor = first(c.query, "minAccessRole")
        if floor is not None and floor not in ROLES:
            raise self.invalid("Invalid value for: minAccessRole")
        items = [
            self.calendar_json(k)
            for k in self.cals.values()
            if (show_hidden or not k.hidden)
            and (show_deleted or not k.deleted)
            and (floor is None or ROLES.index(k.role) >= ROLES.index(floor))
        ]
        page, nxt = self.page(c, items, self.qsize(c, 100, 250))
        out = {"kind": "calendar#calendarList", "etag": '"p33g1"', "items": page}
        if nxt:
            out["nextPageToken"] = nxt
        return jout(200, out)

    def do_calendar(self, c, segs):
        k = self.cal(segs[3])
        if k is None:
            raise GBad(404, "notFound", "Not Found", "NOT_FOUND")
        return jout(200, self.calendar_json(k))

    @staticmethod
    def calendar_json(k):
        out = {
            "kind": "calendar#calendarListEntry",
            "etag": '"p33g1"',
            "id": k.id,
            "summary": k.summary,
            "timeZone": k.tz,
            "accessRole": k.role,
            "defaultReminders": [{"method": "popup", "minutes": 10}],
            "selected": True,
        }
        if k.primary:
            out["primary"] = True
        if k.hidden:
            out["hidden"] = True
        if k.deleted:
            out["deleted"] = True
        return out

    def calendar_of(self, ident, write=False):
        k = self.cal(ident)
        if k is None:
            raise GBad(404, "notFound", "Not Found", "NOT_FOUND")
        if write and ROLES.index(k.role) < ROLES.index("writer"):
            raise GBad(403, "forbidden", "Forbidden", "PERMISSION_DENIED")
        return k

    # -- events -------------------------------------------------------------------------------------------------------------

    def instant(self, t, cal):
        if t[0] == "dt":
            return t[1]
        return zone_to_utc(date_secs(t[1]), cal.tz)

    def when_json(self, t, cal, zone):
        if t[0] == "date":
            return {"date": t[1]}
        zone = zone or t[2]
        return {"dateTime": local_json(t[1], zone), "timeZone": zone}

    def event_json(self, cal, e, zone=None):
        out = {
            "kind": "calendar#event",
            "etag": f'"{e.changed:016d}"',
            "id": e.id,
            "status": e.status,
        }
        if e.status == "cancelled":
            if e.recurring:
                out["recurringEventId"] = e.recurring
                out["originalStartTime"] = self.when_json(
                    e.original or e.start, cal, zone
                )
            return out
        out["htmlLink"] = f"https://www.google.com/calendar/event?eid={e.id}"
        out["created"], out["updated"] = rfc(e.created), rfc(e.updated)
        for k, v in (
            ("summary", e.summary),
            ("description", e.description),
            ("location", e.location),
        ):
            if v:
                out[k] = v
        out["creator"] = {"email": self.account[1], "self": True}
        out["organizer"] = {
            "email": cal.id,
            "displayName": cal.summary,
            "self": cal.role == "owner",
        }
        out["start"], out["end"] = (
            self.when_json(e.start, cal, zone),
            self.when_json(e.end, cal, zone),
        )
        if e.recurring:
            out["recurringEventId"] = e.recurring
            out["originalStartTime"] = self.when_json(e.original or e.start, cal, zone)
        out["iCalUID"], out["sequence"] = f"{e.id}@google.com", e.sequence
        if e.attendees:
            out["attendees"] = e.attendees
        out["reminders"] = (
            {"useDefault": True}
            if e.reminders is None
            else {
                "useDefault": False,
                "overrides": [{"method": m, "minutes": n} for m, n in e.reminders],
            }
        )
        out["eventType"] = "default"
        return out

    def event_answer(self, cal, e, zone=None, status=200):
        return jout(status, self.event_json(cal, e, zone), ETag=f'"{e.changed:016d}"')

    def do_events(self, c, segs):
        k = self.calendar_of(segs[1])
        q = c.query
        sync = first(q, "syncToken")
        if sync is not None:
            for name in ("timeMin", "timeMax", "updatedMin", "orderBy"):
                if first(q, name) is not None:
                    raise self.invalid(f"The syncToken cannot be combined with {name}.")
        single, show_deleted = (
            self.qbool(c, "singleEvents", False),
            self.qbool(c, "showDeleted", False),
        )
        tmin, tmax, umin = (
            self.qtime(c, "timeMin"),
            self.qtime(c, "timeMax"),
            self.qtime(c, "updatedMin"),
        )
        if tmin is not None and tmax is not None and tmax <= tmin:
            raise GBad(
                400,
                "timeRangeEmpty",
                "The specified time range is empty.",
                "INVALID_ARGUMENT",
            )
        if umin is not None and umin * 1000 < self.updated_floor_ms:
            raise GBad(
                410,
                "updatedMinTooLongAgo",
                "The requested minimum modification time lies too far in the past.",
            )
        order = first(q, "orderBy")
        if order == "startTime" and not single:
            raise self.invalid(
                "The requested ordering is not available for the particular query."
            )
        if order not in (None, "startTime", "updated"):
            raise self.invalid("Invalid value for: orderBy")
        zone = first(q, "timeZone")
        if zone is not None and not valid_zone(zone):
            raise self.invalid("Invalid value for: timeZone")
        size = self.qsize(c, 250, 2500)
        if not single and any(e.recurring for e in k.events.values()):
            raise self.invalid(
                "This stand-in lists a calendar's series only with singleEvents=true."
            )
        since = None
        if sync is not None:
            since = self.parse_sync(sync, k.id, single)

        def kept(e):
            if since is not None:
                return e.changed > since
            if e.status == "cancelled" and not (show_deleted or umin is not None):
                return False
            s, en = self.instant(e.start, k), self.instant(e.end, k)
            return (
                (tmin is None or en > tmin)
                and (tmax is None or s < tmax)
                and (umin is None or e.updated >= umin * 1000)
            )

        chosen = [e for e in k.events.values() if kept(e)]
        if since is not None:
            chosen.sort(key=lambda e: e.changed)
        elif order == "updated":
            chosen.sort(key=lambda e: (e.updated, e.id))
        else:
            chosen.sort(key=lambda e: (self.instant(e.start, k), e.id))
        page, nxt = self.page(c, [self.event_json(k, e, zone) for e in chosen], size)
        out = {
            "kind": "calendar#events", "etag": f'"{self.seq}"', "summary": k.summary, "updated": rfc(self.now_ms()),
            "timeZone": k.tz, "accessRole": k.role, "defaultReminders": [{"method": "popup", "minutes": 10}], "items": page,
        }  # fmt: skip
        if nxt:
            out["nextPageToken"] = nxt
        elif not any(
            first(q, n) is not None
            for n in ("timeMin", "timeMax", "updatedMin", "orderBy")
        ):
            out["nextSyncToken"] = hexs(f"sync|{k.id}|{self.seq}|{int(single)}")
        return jout(200, out)

    def parse_sync(self, token, cal_id, single):
        try:
            tag, cid, seq, was_single = bytes.fromhex(token).decode().split("|")
            seq = int(seq)
        except ValueError:
            raise self.invalid("Invalid sync token.") from None
        if tag != "sync" or cid != cal_id:
            raise self.invalid("Invalid sync token.")
        if seq < self.sync_floor or was_single != str(int(single)):
            raise GBad(
                410,
                "fullSyncRequired",
                "Sync token is no longer valid, a full sync is required.",
            )
        return seq

    def event_of(self, k, ident):
        e = k.events.get(ident)
        if e is None:
            raise GBad(404, "notFound", "Not Found", "NOT_FOUND")
        return e

    def do_event(self, c, segs):
        k = self.calendar_of(segs[1])
        zone = first(c.query, "timeZone")
        if zone is not None and not valid_zone(zone):
            raise self.invalid("Invalid value for: timeZone")
        return self.event_answer(k, self.event_of(k, segs[3]), zone)

    def do_create(self, c, segs):
        k = self.calendar_of(segs[1], write=True)
        v = self.json_object(c)
        e = GEvent(created=self.now_ms())
        ident = v.get("id")
        if ident is not None and (
            not isinstance(ident, str) or not EVENT_ID_RE.match(ident)
        ):
            raise GBad(400, "invalid", "Invalid resource id value.", "INVALID_ARGUMENT")
        e.id = ident or self.new_id()
        if e.id in k.events:
            raise GBad(
                409,
                "duplicate",
                "The requested identifier already exists.",
                "ALREADY_EXISTS",
            )
        self.fill_event(v, k, e, True)
        e.updated, e.changed = e.created, self.bump()
        k.events[e.id] = e
        return self.event_answer(k, e)

    def fill_event(self, v, k, e, creating):
        for name in v:
            if name not in (
                "id",
                "summary",
                "description",
                "location",
                "start",
                "end",
                "reminders",
                "attendees",
                "status",
            ):
                raise GBad(
                    400,
                    "invalid",
                    f'Invalid JSON payload received. Unknown name "{name}": Cannot find field.',
                    "INVALID_ARGUMENT",
                )
        for name in ("summary", "description", "location"):
            if name in v:
                if v[name] is None and not creating:
                    setattr(e, name, "")
                elif isinstance(v[name], str):
                    setattr(e, name, v[name])
                else:
                    raise self.invalid(f"Invalid value for: {name}")
        if "status" in v:
            if v["status"] not in ("confirmed", "tentative"):
                raise self.invalid("Invalid value for: status")
            e.status = v["status"]
        if "attendees" in v:
            e.attendees = self.attendees_of(v["attendees"])
        if "reminders" in v:
            e.reminders = self.reminders_of(v["reminders"])
        for name in ("start", "end"):
            if name in v:
                setattr(e, name, self.when_of(v[name], k, name))
            elif creating:
                raise GBad(400, "required", f"Missing {name} time.", "INVALID_ARGUMENT")
        self.check_span(e)

    def when_of(self, v, k, name):
        if not isinstance(v, dict) or any(
            key not in ("date", "dateTime", "timeZone") for key in v
        ):
            raise self.invalid(f"Invalid value for: {name}")
        if "date" in v and "dateTime" in v:
            raise self.invalid(
                f"The {name} time must have either a date or a dateTime, not both."
            )
        if "date" in v:
            if date_secs(v["date"]) is None:
                raise self.invalid(f"Invalid value for: {name}.date")
            return ("date", v["date"])
        text, zone = v.get("dateTime"), v.get("timeZone")
        if not isinstance(text, str) or "T" not in text.upper():
            raise GBad(400, "required", f"Missing {name} time.", "INVALID_ARGUMENT")
        got = parse_wall(text)
        if got is None:
            raise self.invalid(f"Invalid value for: {name}.dateTime")
        if zone is not None and not valid_zone(zone):
            raise self.invalid(f"Invalid value for: {name}.timeZone")
        if got[1] is None:
            if zone is None:
                raise GBad(
                    400,
                    "required",
                    f"Missing time zone definition for {name} time.",
                    "INVALID_ARGUMENT",
                )
            secs = zone_to_utc(got[0], zone)
        else:
            secs = got[0] - got[1]
        return ("dt", secs, zone or k.tz)

    def attendees_of(self, v):
        if v is None:
            return []
        if not isinstance(v, list) or not all(
            isinstance(a, dict) and isinstance(a.get("email"), str) for a in v
        ):
            raise self.invalid("Invalid value for: attendees")
        return [
            {**a, "responseStatus": a.get("responseStatus", "needsAction")} for a in v
        ]

    def reminders_of(self, v):
        if v is None or (isinstance(v, dict) and v.get("useDefault") is True):
            return None
        if not isinstance(v, dict) or v.get("useDefault") is not False:
            raise self.invalid("Invalid value for: reminders")
        out = v.get("overrides") or []
        if (
            not isinstance(out, list)
            or len(out) > 5
            or not all(
                isinstance(o, dict)
                and o.get("method") in ("popup", "email")
                and isinstance(o.get("minutes"), int)
                and 0 <= o["minutes"] <= 40320
                for o in out
            )
        ):
            raise self.invalid("Invalid value for: reminders.overrides")
        return [(o["method"], o["minutes"]) for o in out]

    def check_span(self, e):
        if e.start[0] != e.end[0]:
            raise self.invalid(
                "The start and end times must both be dates or both be dateTimes."
            )
        ok = e.end[1] > e.start[1] if e.start[0] == "date" else e.end[1] >= e.start[1]
        if not ok:
            raise GBad(
                400,
                "timeRangeEmpty",
                "The specified time range is empty.",
                "INVALID_ARGUMENT",
            )

    def precondition(self, c, current):
        if c.if_match is not None and c.if_match != current:
            raise GBad(
                412, "conditionNotMet", "Precondition Failed", "FAILED_PRECONDITION"
            )

    def do_patch(self, c, segs):
        k = self.calendar_of(segs[1], write=True)
        e = self.event_of(k, segs[3])
        if e.status == "cancelled":
            raise GBad(410, "deleted", "Resource has been deleted")
        self.precondition(c, f'"{e.changed:016d}"')
        v = self.json_object(c)
        if v.get("id", e.id) != e.id:
            raise self.invalid("The event id cannot be changed.")
        draft = replace(e)
        self.fill_event({n: x for n, x in v.items() if n != "id"}, k, draft, False)
        draft.updated, draft.changed, draft.sequence = (
            self.now_ms(),
            self.bump(),
            e.sequence + 1,
        )
        k.events[e.id] = draft
        return self.event_answer(k, draft)

    def do_delete(self, c, segs):
        k = self.calendar_of(segs[1], write=True)
        e = self.event_of(k, segs[3])
        if e.status == "cancelled":
            raise GBad(410, "deleted", "Resource has been deleted")
        self.precondition(c, f'"{e.changed:016d}"')
        e.status = "cancelled"
        self.touch(e)
        return Answer(204, b"", "application/json; charset=utf-8")

    # -- tasks --------------------------------------------------------------------------------------------------------------

    def list_json(self, lst):
        return {
            "kind": "tasks#taskList",
            "id": lst.id,
            "etag": f'"{lst.changed}"',
            "title": lst.title,
            "updated": rfc(lst.updated),
            "selfLink": f"https://www.googleapis.com/tasks/v1/users/@me/lists/{lst.id}",
        }

    def task_json(self, lst, t):
        out = {
            "kind": "tasks#task", "id": t.id, "etag": f'"{t.changed}"', "title": t.title, "updated": rfc(t.updated),
            "selfLink": f"https://www.googleapis.com/tasks/v1/lists/{lst.id}/tasks/{t.id}", "position": f"{t.position:020d}",
            "status": t.status,
        }  # fmt: skip
        if t.notes:
            out["notes"] = t.notes
        if t.due:
            out["due"] = t.due + "T00:00:00.000Z"
        if t.completed is not None:
            out["completed"] = rfc(t.completed)
        if t.hidden:
            out["hidden"] = True
        if t.deleted:
            out["deleted"] = True
        out["links"] = []
        return out

    def list_of(self, ident):
        lst = self.lists.get(ident)
        if lst is None:
            raise GBad(404, "notFound", "Not Found", "NOT_FOUND")
        return lst

    def do_lists(self, c, segs):
        if c.method == "POST":
            lst = GList(self.new_id(), self.list_title(c), self.now_ms(), self.bump())
            self.lists[lst.id] = lst
            return jout(200, self.list_json(lst))
        page, nxt = self.page(
            c, [self.list_json(x) for x in self.lists.values()], self.qsize(c, 20, 100)
        )
        out = {"kind": "tasks#taskLists", "etag": f'"{self.seq}"', "items": page}
        if nxt:
            out["nextPageToken"] = nxt
        return jout(200, out)

    def do_list(self, c, segs):
        lst = self.list_of(segs[3])
        if c.method == "DELETE":
            del self.lists[lst.id]
            return Answer(204, b"", "application/json; charset=utf-8")
        if c.method == "PATCH":
            lst.title = self.list_title(c)
            lst.updated, lst.changed = self.now_ms(), self.bump()
        return jout(200, self.list_json(lst))

    def title_of(self, v, name, maximum=None):
        title = v.get(name)
        if not isinstance(title, str) or len(title) > (maximum or self.title_max):
            raise self.invalid(f"Invalid value for: {name}")
        return title

    def list_title(self, c):
        v = self.json_object(c)
        for name in v:
            if name != "title":
                raise GBad(
                    400,
                    "invalid",
                    f'Invalid JSON payload received. Unknown name "{name}": Cannot find field.',
                    "INVALID_ARGUMENT",
                )
        if v.get("title") is None:
            raise GBad(400, "required", "Required", "INVALID_ARGUMENT")
        return self.title_of(v, "title")

    def do_tasks(self, c, segs):
        lst = self.list_of(segs[1])
        umin = self.qtime(c, "updatedMin")
        shows = {
            n: self.qbool(c, n, d)
            for n, d in (
                ("showCompleted", True),
                ("showDeleted", False),
                ("showHidden", False),
            )
        }
        size = self.qsize(c, 20, 100)
        chosen = sorted(
            (t for t in lst.tasks.values()
             if (shows["showDeleted"] or not t.deleted) and (shows["showHidden"] or not t.hidden)
             and (shows["showCompleted"] or t.status != "completed") and (umin is None or t.updated >= umin * 1000)),
            key=lambda t: t.position,
        )  # fmt: skip
        page, nxt = self.page(c, [self.task_json(lst, t) for t in chosen], size)
        out = {"kind": "tasks#tasks", "etag": f'"{self.seq}"', "items": page}
        if nxt:
            out["nextPageToken"] = nxt
        return jout(200, out)

    def do_addtask(self, c, segs):
        lst = self.list_of(segs[1])
        v = self.json_object(c)
        t = GTask(self.new_id(), position=self.ids)
        self.fill_task(v, t, True)
        t.updated, t.changed = self.now_ms(), self.bump()
        lst.tasks[t.id] = t
        return jout(200, self.task_json(lst, t), ETag=f'"{t.changed}"')

    def fill_task(self, v, t, creating):
        for name in v:
            if name not in ("id", "title", "notes", "status", "due", "completed"):
                raise GBad(
                    400,
                    "invalid",
                    f'Invalid JSON payload received. Unknown name "{name}": Cannot find field.',
                    "INVALID_ARGUMENT",
                )
        if "title" in v:
            t.title = "" if v["title"] is None else self.title_of(v, "title")
        if "notes" in v:
            t.notes = (
                "" if v["notes"] is None else self.title_of(v, "notes", maximum=8192)
            )
        if "status" in v:
            if v["status"] not in ("needsAction", "completed"):
                raise self.invalid("Invalid value for: status")
            if v["status"] == "completed" and t.status != "completed":
                t.completed = self.now_ms()
            if v["status"] == "needsAction":
                t.completed, t.hidden = None, False
            t.status = v["status"]
        if "completed" in v and t.status == "completed":
            secs = (
                parse_rfc(v["completed"]) if isinstance(v["completed"], str) else None
            )
            if secs is None:
                raise self.invalid("Invalid value for: completed")
            t.completed = secs * 1000
        if "due" in v:
            if v["due"] is None:
                t.due = None
            else:
                secs = parse_rfc(v["due"]) if isinstance(v["due"], str) else None
                if secs is None:
                    raise self.invalid(
                        "Invalid value for: due (an RFC 3339 timestamp with an offset)"
                    )
                t.due = v["due"][:10]

    def task_of(self, lst, ident):
        t = lst.tasks.get(ident)
        if t is None:
            raise GBad(404, "notFound", "Not Found", "NOT_FOUND")
        return t

    def do_task(self, c, segs):
        lst = self.list_of(segs[1])
        return jout(200, self.task_json(lst, self.task_of(lst, segs[3])))

    def do_taskpatch(self, c, segs):
        lst = self.list_of(segs[1])
        t = self.task_of(lst, segs[3])
        if t.deleted:
            raise GBad(404, "notFound", "Not Found", "NOT_FOUND")
        self.precondition(c, f'"{t.changed}"')
        v = self.json_object(c)
        draft = replace(t)
        self.fill_task({n: x for n, x in v.items() if n != "id"}, draft, False)
        draft.updated, draft.changed = self.now_ms(), self.bump()
        lst.tasks[t.id] = draft
        return jout(200, self.task_json(lst, draft), ETag=f'"{draft.changed}"')

    def do_taskdelete(self, c, segs):
        lst = self.list_of(segs[1])
        t = self.task_of(lst, segs[3])
        if t.deleted:
            raise GBad(404, "notFound", "Not Found", "NOT_FOUND")
        self.precondition(c, f'"{t.changed}"')
        t.deleted = True
        self.touch_task(t)
        return Answer(204, b"", "application/json; charset=utf-8")


# ---- serving --------------------------------------------------------------------------------------------------------------


def owns(path):
    """Whether a request path is the stand-in's (the TLS port of `fakeservice.py` hands these over)."""
    path = path.split("?", 1)[0]
    return (
        path in (PATH_FORWARD, G_AUTH, G_TOKEN, G_REVOKE)
        or path.startswith((GRAPH_PREFIX, G_CAL, G_TASKS))
        or bool(TOKEN_RE.match(path))
    )


def serve(h, fake, browser=False):
    """Answers the request of a `BaseHTTPRequestHandler` from `fake`."""
    length = h.headers.get("Content-Length")
    length = int(length) if length and length.isdigit() else 0
    if length > REQUEST_MAX:
        h.send_response(413)
        h.send_header("Content-Length", "0")
        h.send_header("Connection", "close")
        h.end_headers()
        h.close_connection = True
        return
    body = h.rfile.read(length) if length else b""
    ans = fake.handle(h.command, h.path, h.headers, body, browser=browser)
    if ans.close:
        h.close_connection = True
        return
    h.send_response(ans.status)
    h.send_header("Content-Type", ans.ctype)
    for k, v in ans.headers:
        h.send_header(k, v)
    h.send_header("Content-Length", str(len(ans.body)))
    if ans.cut is not None:
        h.send_header("Connection", "close")
        h.close_connection = True
    h.end_headers()
    h.wfile.write(ans.body if ans.cut is None else ans.body[: ans.cut])
    h.wfile.flush()


class BrowserHandler(BaseHTTPRequestHandler):
    """The plain-`http` port: the sign-in page and the forwarding page only."""

    protocol_version = "HTTP/1.1"
    timeout = 60

    def log_message(self, format, *args):  # noqa: A002 (the stdlib's name)
        pass

    def do_GET(self):
        serve(self, self.server.fake, browser=True)

    do_POST = do_PATCH = do_DELETE = do_GET


class BrowserServer(ThreadingHTTPServer):
    daemon_threads = True

    def handle_error(self, request, client_address):
        """A browser that drops the connection is not a traceback."""


def browser_server(fake, host, port):
    server = BrowserServer((host, port), BrowserHandler)
    server.fake = fake
    return server


# ---- command line ----------------------------------------------------------------------------------------------------------


def add_arguments(parser):
    g = parser.add_argument_group("Microsoft's sign-in and Graph (connfake.py)")
    g.add_argument(
        "--conn-http-port",
        type=int,
        default=0,
        help="the plain-http port of the browser's two pages (0: off)",
    )
    g.add_argument(
        "--conn-auto",
        default="ask",
        choices=("ask", "allow", "deny", "admin", "login", "calendar", "tasks"),
        help="what the sign-in page does without a click (calendar and tasks: Google only, the user grants one of the two)",
    )
    g.add_argument(
        "--conn-fault",
        action="append",
        default=[],
        metavar="TARGET=NAME[*N]",
        help="a scripted failure, repeatable",
    )
    g.add_argument(
        "--conn-control",
        help="a file of TARGET=NAME lines (and `revoke-grants`), read at every request",
    )
    g.add_argument(
        "--conn-record",
        default=str(HERE / "connfake.local.jsonl"),
        help="the request log (no secrets)",
    )
    g.add_argument(
        "--conn-retry-after",
        type=int,
        default=5,
        help="the Retry-After seconds of a 429 or 503",
    )
    g.add_argument(
        "--conn-seed",
        default="default",
        choices=("default", "empty"),
        help="what the account holds at the start",
    )
    g.add_argument("--ms-client", help="the registered client id (default: any)")
    g.add_argument(
        "--ms-secret", help="makes it a confidential client (default: public)"
    )
    g.add_argument(
        "--ms-tenant",
        help="the one tenant that is served besides common (default: any)",
    )
    g.add_argument(
        "--ms-redirect",
        action="append",
        default=[],
        help="a registered redirect_uri, repeatable (default: any http or https)",
    )
    g.add_argument(
        "--ms-rotation", default="strict", choices=("strict", "lenient", "absent")
    )
    g.add_argument(
        "--ms-account",
        default="Ada Lovelace=ada@example.com",
        help="NAME=ADDRESS of the id_token's claims",
    )


def add_google_arguments(parser):
    g = parser.add_argument_group("Google's sign-in, Calendar and Tasks (connfake.py)")
    g.add_argument("--g-client", help="the registered client id (default: any)")
    g.add_argument(
        "--g-secret",
        help="a registered client secret: redeem and refresh then need it (default: none registered, one that is sent is accepted)",
    )
    g.add_argument(
        "--g-redirect",
        action="append",
        default=[],
        help="a registered redirect_uri, repeatable (default: any http or https)",
    )
    g.add_argument(
        "--g-rotation",
        default="never",
        choices=("never", "strict", "lenient"),
        help="never: a refresh answers no refresh token (Google's way)",
    )
    g.add_argument(
        "--g-account",
        default="Ada Lovelace=ada@example.com",
        help="NAME=ADDRESS of the id_token's claims and the primary calendar",
    )
    g.add_argument(
        "--g-fields",
        default="honour",
        choices=("honour", "ignore", "refuse"),
        help="what a `fields` mask does",
    )
    g.add_argument(
        "--g-empty-pages",
        type=int,
        default=0,
        help="the first N pages of every list are empty with a next page token",
    )


def from_args(args, log=None):
    """The configured `ConnFake` of the parsed arguments (exits on a bad rule)."""
    fake = ConnFake(
        record=args.conn_record,
        control=args.conn_control,
        log=log,
        retry_after=args.conn_retry_after,
    )
    fake.auto = args.conn_auto
    fake.set_client(args.ms_client, args.ms_secret)
    fake.tenant, fake.redirects, fake.rotation = (
        args.ms_tenant,
        list(args.ms_redirect),
        args.ms_rotation,
    )
    name, _, address = args.ms_account.partition("=")
    fake.account = (name, address or "ada@example.com")
    google = fake.google
    google.set_client(args.g_client, args.g_secret)
    google.redirects, google.rotation = list(args.g_redirect), args.g_rotation
    google.select, google.empty_pages = args.g_fields, args.g_empty_pages
    name, _, address = args.g_account.partition("=")
    google.account = (name, address or "ada@example.com")
    try:
        for rule in args.conn_fault:
            fake.script(rule)
        Path(args.conn_record).write_text("")
    except (ValueError, OSError) as error:
        raise SystemExit(f"connfake: {error}") from None
    if args.conn_seed == "default":
        fake.seed()
    return fake
