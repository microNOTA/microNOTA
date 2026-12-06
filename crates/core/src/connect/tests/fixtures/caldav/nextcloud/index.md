# Nextcloud recording

Recorded 2026-11-19 by the throwaway recorder; anonymised (server `cloud.example.test`, user `user`, ETags and sync-token numbers made up, other calendars renamed `Calendar N`).

| n | files | request | status |
|---|-------|---------|--------|
| 1 | `01-probe_wellknown` | `PROPFIND /.well-known/caldav` | 308 |
| 2 | `02-probe_root` | `PROPFIND /remote.php/dav/` | 207 |
| 3 | `03-unauth_probe` | `PROPFIND /remote.php/dav/` | 401 |
| 4 | `04-principal_home` | `PROPFIND /remote.php/dav/principals/users/user/` | 207 |
| 5 | `05-home_listing` | `PROPFIND /remote.php/dav/calendars/user/` | 207 |
| 6 | `06-mkcol_calendar` | `MKCOL /remote.php/dav/calendars/user/nota-t038-cal/` | 201 |
| 7 | `07-mkcol_tasks` | `MKCOL /remote.php/dav/calendars/user/nota-t038-tasks/` | 201 |
| 8 | `08-probe_calendar` | `PROPFIND /remote.php/dav/calendars/user/nota-t038-cal/` | 207 |
| 9 | `09-probe_tasks` | `PROPFIND /remote.php/dav/calendars/user/nota-t038-tasks/` | 207 |
| 10 | `10-mkcol_exists` | `MKCOL /remote.php/dav/calendars/user/nota-t038-cal/` | 405 |
| 11 | `11-proppatch_calendar` | `PROPPATCH /remote.php/dav/calendars/user/nota-t038-cal/` | 207 |
| 12 | `12-proppatch_tasks` | `PROPPATCH /remote.php/dav/calendars/user/nota-t038-tasks/` | 207 |
| 13 | `13-home_listing_after` | `PROPFIND /remote.php/dav/calendars/user/` | 207 |
| 14 | `14-put_event_timed` | `PUT /remote.php/dav/calendars/user/nota-t038-cal/timed.ics` | 201 |
| 15 | `15-put_event_allday` | `PUT /remote.php/dav/calendars/user/nota-t038-cal/allday.ics` | 201 |
| 16 | `16-put_event_series` | `PUT /remote.php/dav/calendars/user/nota-t038-cal/series.ics` | 201 |
| 17 | `17-put_event_alarm` | `PUT /remote.php/dav/calendars/user/nota-t038-cal/alarm.ics` | 201 |
| 18 | `18-put_event_cafe_x` | `PUT /remote.php/dav/calendars/user/nota-t038-cal/caf%C3%A9%20x.ics` | 201 |
| 19 | `19-put_event_floating` | `PUT /remote.php/dav/calendars/user/nota-t038-cal/floating.ics` | 201 |
| 20 | `20-put_event_windows` | `PUT /remote.php/dav/calendars/user/nota-t038-cal/windows.ics` | 201 |
| 21 | `21-put_event_utc` | `PUT /remote.php/dav/calendars/user/nota-t038-cal/utc.ics` | 201 |
| 22 | `22-put_task_open` | `PUT /remote.php/dav/calendars/user/nota-t038-tasks/open.ics` | 201 |
| 23 | `23-put_task_due-date` | `PUT /remote.php/dav/calendars/user/nota-t038-tasks/due-date.ics` | 201 |
| 24 | `24-put_task_due-time` | `PUT /remote.php/dav/calendars/user/nota-t038-tasks/due-time.ics` | 201 |
| 25 | `25-put_task_start-due` | `PUT /remote.php/dav/calendars/user/nota-t038-tasks/start-due.ics` | 201 |
| 26 | `26-put_task_prio-cat` | `PUT /remote.php/dav/calendars/user/nota-t038-tasks/prio-cat.ics` | 201 |
| 27 | `27-put_task_done` | `PUT /remote.php/dav/calendars/user/nota-t038-tasks/done.ics` | 201 |
| 28 | `28-put_task_alarm` | `PUT /remote.php/dav/calendars/user/nota-t038-tasks/alarm.ics` | 201 |
| 29 | `29-get_event_timed` | `GET /remote.php/dav/calendars/user/nota-t038-cal/timed.ics` | 200 |
| 30 | `30-get_event_allday` | `GET /remote.php/dav/calendars/user/nota-t038-cal/allday.ics` | 200 |
| 31 | `31-get_event_series` | `GET /remote.php/dav/calendars/user/nota-t038-cal/series.ics` | 200 |
| 32 | `32-get_event_alarm` | `GET /remote.php/dav/calendars/user/nota-t038-cal/alarm.ics` | 200 |
| 33 | `33-get_event_cafe_x` | `GET /remote.php/dav/calendars/user/nota-t038-cal/caf%C3%A9%20x.ics` | 200 |
| 34 | `34-get_event_floating` | `GET /remote.php/dav/calendars/user/nota-t038-cal/floating.ics` | 200 |
| 35 | `35-get_event_windows` | `GET /remote.php/dav/calendars/user/nota-t038-cal/windows.ics` | 200 |
| 36 | `36-get_event_utc` | `GET /remote.php/dav/calendars/user/nota-t038-cal/utc.ics` | 200 |
| 37 | `37-get_task_open` | `GET /remote.php/dav/calendars/user/nota-t038-tasks/open.ics` | 200 |
| 38 | `38-get_task_due-date` | `GET /remote.php/dav/calendars/user/nota-t038-tasks/due-date.ics` | 200 |
| 39 | `39-get_task_due-time` | `GET /remote.php/dav/calendars/user/nota-t038-tasks/due-time.ics` | 200 |
| 40 | `40-get_task_start-due` | `GET /remote.php/dav/calendars/user/nota-t038-tasks/start-due.ics` | 200 |
| 41 | `41-get_task_prio-cat` | `GET /remote.php/dav/calendars/user/nota-t038-tasks/prio-cat.ics` | 200 |
| 42 | `42-get_task_done` | `GET /remote.php/dav/calendars/user/nota-t038-tasks/done.ics` | 200 |
| 43 | `43-get_task_alarm` | `GET /remote.php/dav/calendars/user/nota-t038-tasks/alarm.ics` | 200 |
| 44 | `44-put_exists` | `PUT /remote.php/dav/calendars/user/nota-t038-cal/timed.ics` | 412 |
| 45 | `45-put_wrong_etag` | `PUT /remote.php/dav/calendars/user/nota-t038-cal/timed.ics` | 412 |
| 47 | `47-put_match` | `PUT /remote.php/dav/calendars/user/nota-t038-cal/timed.ics` | 204 |
| 48 | `48-put_overwrite` | `PUT /remote.php/dav/calendars/user/nota-t038-cal/timed.ics` | 204 |
| 49 | `49-put_garbage` | `PUT /remote.php/dav/calendars/user/nota-t038-cal/garbage.ics` | 415 |
| 50 | `50-put_wrong_component` | `PUT /remote.php/dav/calendars/user/nota-t038-cal/wrong.ics` | 403 |
| 51 | `51-get_missing` | `GET /remote.php/dav/calendars/user/nota-t038-cal/nothing.ics` | 404 |
| 52 | `52-delete_missing` | `DELETE /remote.php/dav/calendars/user/nota-t038-cal/nothing.ics` | 404 |
| 53 | `53-delete_wrong_etag` | `DELETE /remote.php/dav/calendars/user/nota-t038-cal/allday.ics` | 412 |
| 54 | `54-sync_initial` | `REPORT /remote.php/dav/calendars/user/nota-t038-cal/` | 507 |
| 55 | `55-sync_initial_nolimit` | `REPORT /remote.php/dav/calendars/user/nota-t038-cal/` | 207 |
| 56 | `56-sync_nochange` | `REPORT /remote.php/dav/calendars/user/nota-t038-cal/` | 207 |
| 57 | `57-sync_nochange_limit` | `REPORT /remote.php/dav/calendars/user/nota-t038-cal/` | 207 |
| 58 | `58-put_late` | `PUT /remote.php/dav/calendars/user/nota-t038-cal/late.ics` | 201 |
| 60 | `60-put_update` | `PUT /remote.php/dav/calendars/user/nota-t038-cal/timed.ics` | 204 |
| 62 | `62-delete_match` | `DELETE /remote.php/dav/calendars/user/nota-t038-cal/utc.ics` | 204 |
| 63 | `63-sync_changes` | `REPORT /remote.php/dav/calendars/user/nota-t038-cal/` | 207 |
| 64 | `64-sync_changes_limit` | `REPORT /remote.php/dav/calendars/user/nota-t038-cal/` | 207 |
| 65 | `65-sync_changes_limit1` | `REPORT /remote.php/dav/calendars/user/nota-t038-cal/` | 207 |
| 66 | `66-sync_changes_limit1_next` | `REPORT /remote.php/dav/calendars/user/nota-t038-cal/` | 207 |
| 67 | `67-sync_bad_token` | `REPORT /remote.php/dav/calendars/user/nota-t038-cal/` | 207 |
| 68 | `68-sync_garbage_token` | `REPORT /remote.php/dav/calendars/user/nota-t038-cal/` | 403 |
| 69 | `69-listing_calendar` | `PROPFIND /remote.php/dav/calendars/user/nota-t038-cal/` | 207 |
| 70 | `70-query_range` | `REPORT /remote.php/dav/calendars/user/nota-t038-cal/` | 207 |
| 72 | `72-multiget_some` | `REPORT /remote.php/dav/calendars/user/nota-t038-cal/` | 207 |
| 73 | `73-multiget_all` | `REPORT /remote.php/dav/calendars/user/nota-t038-cal/` | 207 |
| 74 | `74-sync_initial_tasks` | `REPORT /remote.php/dav/calendars/user/nota-t038-tasks/` | 507 |
| 75 | `75-sync_initial_tasks_nolimit` | `REPORT /remote.php/dav/calendars/user/nota-t038-tasks/` | 207 |
| 76 | `76-listing_tasks` | `PROPFIND /remote.php/dav/calendars/user/nota-t038-tasks/` | 207 |
| 78 | `78-multiget_tasks` | `REPORT /remote.php/dav/calendars/user/nota-t038-tasks/` | 207 |
| 79 | `79-home_listing_end` | `PROPFIND /remote.php/dav/calendars/user/` | 207 |
| 80 | `80-cleanup_tasks` | `DELETE /remote.php/dav/calendars/user/nota-t038-tasks/` | 204 |
| 81 | `81-cleanup_calendar` | `DELETE /remote.php/dav/calendars/user/nota-t038-cal/` | 204 |
| 82 | `82-after_delete_probe` | `PROPFIND /remote.php/dav/calendars/user/nota-t038-cal/` | 207 |
| 83 | `83-after_delete_home` | `PROPFIND /remote.php/dav/calendars/user/` | 207 |
| 84 | `84-after_delete_trash` | `PROPFIND /remote.php/dav/calendars/user/trashbin/` | 207 |
| 85 | `85-purge_home_1` | `DELETE /remote.php/dav/calendars/user/nota-t038-tasks/` | 204 |
| 86 | `86-purge_home_2` | `DELETE /remote.php/dav/calendars/user/nota-t038-cal/` | 204 |

## Facts the recorder read off the answers

- Server: {'version': '33.0.11.2', 'versionstring': '33.0.11', 'edition': '', 'productname': 'Nextcloud'}.
- PROPFIND without a credential: 401, Location None, WWW-Authenticate 'Basic realm="Nextcloud", charset="UTF-8"', Content-Type 'application/xml; charset=utf-8'.
- PROPFIND of /.well-known/caldav: 308, Location 'https://cloud.example.test/remote.php/dav/', WWW-Authenticate None, Content-Type None.
- mkcol_calendar: 201, ETag header None, Location None.
- mkcol_tasks: 201, ETag header None, Location None.
- mkcol_exists: 405, ETag header None, Location None.
- proppatch_calendar: 207, ETag header None, Location None.
- proppatch_tasks: 207, ETag header None, Location None.
- put_wrong_component: 403, ETag header None, Location None.
- put_garbage: 415, ETag header None, Location None.
- put_exists: 412, ETag header None, Location None.
- put_wrong_etag: 412, ETag header '"6ad09fae52f0df76ba9ddfd727b744e4"', Location None.
- put_match: 204, ETag header '"465485f773529adc9a6f2e043bdddac3"', Location None.
- put_overwrite: 204, ETag header '"6ad09fae52f0df76ba9ddfd727b744e4"', Location None.
- put_late: 201, ETag header None, Location None.
- put_update: 204, ETag header '"981628f4d6518d51d6166249373e7b6f"', Location None.
- delete_wrong_etag: 412, ETag header '"57a8e193ebb053c1e04ce395b30daff2"', Location None.
- delete_match: 204, ETag header None, Location None.
- delete_missing: 404, ETag header None, Location None.
- get_missing: 404, ETag header None, Location None.
- cleanup_calendar: 204, ETag header None, Location None.
- cleanup_tasks: 204, ETag header None, Location None.
- after_delete_probe: 207, ETag header None, Location None.
- PROPPATCH 207 body holds `200 OK`: True.
- PUT of 15 new objects: statuses [201]; ETag header on 0 of them; OC-ETag header on 15.
- GET get_event_timed: 200, identical to what was put: True.
- GET get_event_allday: 200, identical to what was put: True.
- GET get_event_series: 200, identical to what was put: True.
- GET get_event_alarm: 200, identical to what was put: True.
- GET get_event_cafe_x: 200, identical to what was put: True.
- GET get_event_floating: 200, identical to what was put: True.
- GET get_event_windows: 200, identical to what was put: True.
- GET get_event_utc: 200, identical to what was put: True.
- GET get_task_open: 200, identical to what was put: True.
- GET get_task_due-date: 200, identical to what was put: True.
- GET get_task_due-time: 200, identical to what was put: True.
- GET get_task_start-due: 200, identical to what was put: True.
- GET get_task_prio-cat: 200, identical to what was put: True.
- GET get_task_done: 200, identical to what was put: True.
- GET get_task_alarm: 200, identical to what was put: True.
- get_event_alarm: our `X-NOTA:1` kept: True; the other alarm kept: True.
- get_task_alarm: our `X-NOTA:1` kept: True; the other alarm kept: True.
- get_event_windows: `W. Europe Standard Time` kept: True.
- get_event_floating: `DTSTART:20261109T100000` kept: True.
- get_event_series: `EXDATE` kept: True.
- sync_initial: 507, 0 response elements, sync-token None, body '<?xml version="1.0" encoding="utf-8"?>\n<d:error xmlns:d="DAV:" xmlns:s="http://sabredav.org/ns">\n  <s:exception>OCA\\DAV\\Exception\\UnsupportedLimitOnInitialSyncException</s:exception>\n  <s:message/>\n  <d:number-of-matches-within-limits/>\n</d:error>\n'.
- sync_initial_nolimit: 207, 8 response elements, sync-token 'http://sabre.io/ns/sync/5'.
- sync_nochange: 207, 0 response elements, sync-token 'http://sabre.io/ns/sync/5'.
- sync_nochange_limit: 207, 0 response elements, sync-token 'http://sabre.io/ns/sync/5'.
- sync_changes: 207, 3 response elements, sync-token 'http://sabre.io/ns/sync/6', status lines ['HTTP/1.1 404 Not Found'].
- sync_changes_limit: 207, 3 response elements, sync-token 'http://sabre.io/ns/sync/6', status lines ['HTTP/1.1 404 Not Found'].
- sync_changes_limit1: 207, 1 response elements, sync-token 'http://sabre.io/ns/sync/6'.
- sync_changes_limit1_next: 207, 0 response elements, sync-token 'http://sabre.io/ns/sync/6'.
- sync_bad_token: 207, 0 response elements, sync-token 'http://sabre.io/ns/sync/6'.
- sync_garbage_token: 403, 0 response elements, sync-token None, body '<?xml version="1.0" encoding="utf-8"?>\n<d:error xmlns:d="DAV:" xmlns:s="http://sabredav.org/ns">\n  <s:exception>Sabre\\DAV\\Exception\\InvalidSyncToken</s:exception>\n  <s:message>Invalid or unknown sync token</s:message>\n  <d:valid-sync-token/>\n</d:error>\n'.
- sync_initial_tasks: 507, 0 response elements, sync-token None, body '<?xml version="1.0" encoding="utf-8"?>\n<d:error xmlns:d="DAV:" xmlns:s="http://sabredav.org/ns">\n  <s:exception>OCA\\DAV\\Exception\\UnsupportedLimitOnInitialSyncException</s:exception>\n  <s:message/>\n  <d:number-of-matches-within-limits/>\n</d:error>\n'.
- sync_initial_tasks_nolimit: 207, 7 response elements, sync-token 'http://sabre.io/ns/sync/4'.
- query_range: 207, 8 response elements, sync-token None.
- multiget_some: 207, 2 response elements, sync-token None.
- multiget_all: 207, 8 response elements, sync-token None.
- multiget_tasks: 207, 7 response elements, sync-token None.
- listing_calendar: 207, 9 response elements, sync-token None.
- listing_tasks: 207, 8 response elements, sync-token None.
- limit 1 on a token: 1 elements against 3 without a limit; status 207; the answer's token differs from the full answer's: False.
- put_late: OC-ETag header present; equals the ETag the listing then gives: True.
- put_update: OC-ETag header present; equals the ETag the listing then gives: True.
- multiget answered hrefs (path forms as the server writes them): caf%c3%a9%20x.ics, timed.ics.
- Response header names seen: allow, alt-svc, cf-cache-status, cf-ray, connection, content-disposition, content-length, content-security-policy, content-type, date, dav, etag, last-modified, location, nel, oc-etag, referrer-policy, report-to, server, set-cookie, strict-transport-security, transfer-encoding, vary, www-authenticate, x-content-type-options, x-frame-options, x-permitted-cross-domain-policies, x-powered-by, x-request-id, x-robots-tag, x-user-id.
- Cleanup: LEFT BEHIND on the server (see the console): 2 path(s).
