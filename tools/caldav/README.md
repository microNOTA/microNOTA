# tools/caldav: a CalDAV test server for the CalDAV connector

**Radicale 3.9.0**, installed with pip into a git-ignored
virtual environment, serving a seeded calendar and task list over HTTPS with the LAN fake's test CA, so the CalDAV client is
tested against a real server. Test credentials only; nothing of a real account.

| File | What |
|------|------|
| `install.sh` | `venv.local/` and `pip install --require-hashes` of `requirements.txt` (Radicale and its 13 dependencies, hypercorn 0.17.3 and its 6, hashes from PyPI; 0.18.0's WSGI wrapper answers a `PUT`'s empty 201 or 204 with a 500) |
| `start.sh` | the server in the foreground: `0.0.0.0:5232`, TLS by `tools/fakeservice/server.local.pem`/`.key`, user `nota`, request log to a file; under hypercorn (`[server] type = hypercorn`), which keeps connections open like a real server (Radicale's built-in one answers HTTP/1.0 and closes after every request) |
| `reset.sh` | stops the server that `start.sh` runs (pid file) and rewrites the storage from `seed/`; it does not start it |
| `seedload.py` | what `reset.sh` runs: splits `seed/*.ics` into Radicale's item files (stdlib only; the target must be `config.local/collections`) |
| `seed.py` | fills a running server with big calendars through its own `PUT`s and edits it (below); stdlib only |
| `seed/` | `calendar.ics` and `tasks.ics`: see below |
| `selftest.py` | discovery, ranged queries, tasks, `PUT` with `If-Match`, `DELETE`, a wrong password and a client without the CA, one PASS/FAIL line each |
| `tests/` | the unit tests of `seedload.py`, the seed and `seed.py` (against a stub server) (the `py` step of `tools/check.sh`; the self-test starts a server, so it is not in the check set) |
| `venv.local/`, `config.local/` | generated and git-ignored: the environment; `config`, `users`, `secret` (mode 600), `collections/`, `radicale.log`, `radicale.pid` |

## Commands (fish-safe)

```fish
# once: the LAN fake's test CA and server certificate (tools/fakeservice/README.md), then the server
ip -4 -br addr
tools/fakeservice/make_ca.sh 192.168.1.5
tools/caldav/install.sh

# start from the seed (foreground; Ctrl-C stops it)
tools/caldav/reset.sh && tools/caldav/start.sh
# in the background of this shell instead
tools/caldav/reset.sh && tools/caldav/start.sh &

# reset to the seed later (stops a running server; start it again afterwards)
tools/caldav/reset.sh

# the self-test: resets, starts, tests and stops the server (PASS/FAIL per line, exit 1 on a FAIL)
python3 -I tools/caldav/selftest.py --spawn
# against a server that is already running
python3 -I tools/caldav/selftest.py
# the proof that the wrong-password case can fail: it sends the right secret, prints a FAIL, exits 1
python3 -I tools/caldav/selftest.py --spawn --mutate-wrong-password

# another port or request log (the harness uses these)
env CALDAV_PORT=5233 CALDAV_LOG=/tmp/opencode/caldav.log tools/caldav/start.sh
```

The user is `nota`; the secret is generated on the first start into `config.local/secret` (read it with `cat tools/caldav/config.local/secret`;
the server masks passwords in its log). The address a client uses is `https://<LAN IP>:5232/` with the test CA
(`tools/fakeservice/ca.local.pem`); the certificate's names are the LAN address given to `make_ca.sh`, `127.0.0.1` and `localhost`. A firewall
that drops 5232 makes a board's connect fail (`tools/fakeservice/README.md` on port 8443): open it for the home network only.

```fish
set s (cat tools/caldav/config.local/secret)
curl --cacert tools/fakeservice/ca.local.pem -u nota:$s -X PROPFIND -H 'Depth: 1' https://127.0.0.1:5232/nota/
```

## The seed

Discovery: `/.well-known/caldav` redirects to `/`; the principal and the calendar-home-set are `/nota/`.

| Collection | Item (UID) | What |
|------------|------------|------|
| `/nota/calendar/` (VEVENT) | `seed-single` | 2026-11-10 09:00 to 10:00 Europe/Berlin |
| | `seed-allday` | the all-day event 2026-11-15 |
| | `seed-series` | every Monday 18:00 from 2026-11-02, 10 times; 2026-11-16 moved to 19:30 (`RECURRENCE-ID`, "Choir (moved)"); 2026-11-23 cancelled (`EXDATE`) |
| | `seed-dst` | 2027-03-27 23:00 to 2027-03-28 04:00 Berlin, across the spring change (5 h on the wall, 4 h elapsed) |
| `/nota/tasks/` (VTODO) | `seed-open`, `seed-done`, `seed-due` | open; done (`COMPLETED`); open with `DUE` 2026-11-30 12:00 Berlin |

Add a case by editing `seed/*.ics` (no folded lines; one `VTIMEZONE` per file is copied into every item) and run `reset.sh`.

## Big calendars and edits: `seed.py`

`seedload.py` writes Radicale's files; `seed.py` talks to the **running** server (`PUT`, `MKCALENDAR`, `PROPPATCH`, `DELETE`), so
sync tokens and ETags advance as for a real client. Reset first (a second fill fails with `412 … run reset.sh`). Reads the secret
from `config.local/secret` and trusts the test CA like `selftest.py`; `--base-url`, `--cafile` and `--secret-file` change them
(plain `http` only to `127.0.0.1` or `localhost`). Exit 0 and a `done:` line, or exit 1 and `seed.py: <why>` on stderr.

```fish
# the big-calendar test's calendars: 1 000 events, 20 weekly series, 2 000 tasks over 4 lists (about 7 minutes under hypercorn)
tools/caldav/reset.sh && tools/caldav/start.sh &
python3 -I tools/caldav/seed.py --events 1000 --series 20 --tasks 2000 --lists 4
# later, between two reads: 200 objects changed, 20 deleted, then the board runs' small edits
python3 -I tools/caldav/seed.py --change 200 --remove 20
python3 -I tools/caldav/seed.py --edit all
```

| Option | What |
|--------|------|
| `--events N` | N single events in `/nota/calendar/` (`gen-ev-nnnnn`): from 30 days before `--base` to 400 days after it (inside the read window and beyond); 60 % Berlin time, 15 % UTC, 15 % one all-day, 10 % several days; location, escaped and folded descriptions, non-ASCII summaries |
| `--series K` | K weekly series (`gen-se-nnn`), extra to `--events`: Berlin time, one `EXDATE` and one moved occurrence (`RECURRENCE-ID`) each; `COUNT`, `UNTIL` and open-ended in turn |
| `--tasks N --lists L` | N tasks (`gen-td-nnnnn`) spread over L lists: `/nota/tasks/` (the seed's), then `/nota/tasks-2/` (title "Generated list 2") and so on; half with a due date (day, Berlin time or UTC), priorities, categories, 20 % done, 5 % in process |
| `--seed S`, `--base D` | the random seed (default `1`) and the centre date (default `2026-11-01`): the same pair gives byte-identical objects; the clock is never read for them |
| `--change M`, `--remove R` | M generated objects get ` (edited)` and a `SEQUENCE` bump (`PUT` with `If-Match`), R others are deleted (`If-Match`); the picks are fixed by `--seed` |
| `--edit task-done` | the seed's open task (`seed-open`) becomes done (`COMPLETED`); fails once it is |
| `--edit event-tomorrow [--today D]` | the event `edit-tomorrow` (10:00 to 11:00 Berlin) on the day after `--today` (default: the clock); a second run replaces it |
| `--edit list-rename` | `/nota/tasks/` is called "Renamed list" (`PROPPATCH`) |
| `--edit all` | the three edits |

## Updating Radicale

Install the new version into a scratch venv, `pip freeze`, and take each file's sha256 from `https://pypi.org/pypi/<name>/<version>/json`
into `requirements.txt` (the sdist, the pure-Python wheels and the Linux CPython 3.13 wheels). A version bump needs the owner's approval.
