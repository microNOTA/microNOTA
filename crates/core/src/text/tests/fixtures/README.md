# Fixtures of the scanners

| Folder | What | Where and when |
|--------|------|----------------|
| `radicale/` | **Recorded** answers of Radicale 3.9.0 (`tools/caldav/`, its seed plus one `PUT` of an event with `& <` in its UID, one of a file named `café x.ics`, one `DELETE`), requests as RFC 4791 and 6578 give them | recorded on the host, 2026-11-13; test user and test data only |
| `rfc/` | **Hand-written from the RFC examples** (RFC 4791 §6.2.1, §7.9, §5.2.3; RFC 6578 §3.8, §4; adapted and shortened, not verbatim; the CDATA and numeric-reference forms are what several servers send) | 2026-11-13 |
| `shapes/` | **Hand-written, not recorded**: the shape sabre/dav and Nextcloud use (many prefixes, foreign properties, `s:exception`), and a document that rebinds the default namespace | 2026-11-13; Nextcloud's recording (`connect/tests/fixtures/caldav/nextcloud/`) confirms it |
| `ical/seed/` | `tools/caldav/seed/calendar.ics` and `tasks.ics` as they are in the repository (LF; all-day, zoned, a series with `EXDATE`, a moved occurrence, a night across the clock change) | copied 2026-11-13 |
| `ical/seed_py/` | 33 objects made by `tools/caldav/seed.py`'s own functions (`event`, `series`, `task`; CRLF, folded lines, escapes, non-ASCII, UTC, zoned and date-only forms, `EXDATE`, a moved occurrence, open-ended series): `random.Random("1:fill")` in the order `fill` uses (14 events, 3 series, 16 tasks), `--base 2026-11-13` | generated 2026-11-13; recorded from the generator, not from a server |
| `ical/rfc/` | **Hand-written from the RFC 5545 examples** (§3.1 folding, §3.2 parameters, §3.3.11 text, §3.6.1, §3.6.2 and §3.8.6.3, adapted and shortened, not verbatim; UTF-8 and a tab added) | 2026-11-13 |
| `ical/zones/` | `VTIMEZONE`s: `rfc_new_york.ics` is RFC 5545 §3.6.5's example (shortened to the `VEVENT` it carries); `outlook_pacific.ics`, `southern.ics` and `fixed.ics` are **hand-written** in the shape Outlook, a southern-hemisphere zone and a zone without rules take; none recorded | 2026-11-13; Nextcloud's recording returns Berlin and a Windows-named zone unchanged |
| `rrule/rfc.txt` | **Hand-written from RFC 5545 §3.8.5.3's examples** (fields `start`, `rule`, `exdates`, `dates` separated by a bar; forever-rules given an `UNTIL` or `COUNT`; one list corrected after a cross-check with dateutil: the RFC's first Sundays of November 1997 and March 1998 are the 2nd and the 1st); all 29 rows were also run through python-dateutil 2.9.0 and agree | 2026-11-19 |
| `rrule/dateutil.txt` | **Generated once** with python-dateutil 2.9.0 (`rrulestr('RRULE:…', dtstart=<date> 09:00, naive).between(1970-01-01, end)`), 39 rules chosen to cover intervals, `WKST`, ordinals, negative days, `BYSETPOS`, leap days, month ends; each `DTSTART` matches its rule (dateutil does not add one the rule does not give) | 2026-11-19 |

Anonymised: the user is `user`, the host `example.test`, the ETags and the sync tokens' hashes made up (64 hex digits as before), no name, address or id of a real account.
Radicale writes LF in `calendar-data`; the RFC and shape files exercise `&#13;`.
The radicale `multiget*.xml` files above are also read by `text::ical`'s tests (the `calendar-data` objects, through `text::xml`).
