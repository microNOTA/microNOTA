# Google fixtures (provisional)

Read 2026-11-20 from Google's Calendar API reference. The reference pages print the *shapes* of the resources (property
names, nesting, types), not sample values, so the success files keep the page's property names and nesting with values made
up for these tests; the error bodies are the JSON the errors guide prints, verbatim. The recorded answers of the real service
replace them (the recording of the real service).

| File | Page |
|------|------|
| `events_page.json` | <https://developers.google.com/workspace/calendar/api/v3/reference/events/list>, the response (`calendar#events`: `kind`, `etag`, `summary`, `updated`, `timeZone`, `accessRole`, `defaultReminders`, `nextPageToken`, `items`) with items shaped as the `Event` resource <https://developers.google.com/workspace/calendar/api/v3/reference/events>: a timed event with `start.timeZone`, a whole-day event (`date`), one with reminder overrides, one with attendees (never read), and a `cancelled` one (*only the `id` is guaranteed*) |
| `event_created.json` | the `insert` response <https://developers.google.com/workspace/calendar/api/v3/reference/events/insert> (an `Event` resource) |
| `calendar_list.json` | <https://developers.google.com/workspace/calendar/api/v3/reference/calendarList/list>, the response (`calendar#calendarList`) with the `CalendarListEntry` properties `id`, `summary`, `summaryOverride`, `accessRole`, `primary`, `deleted` |
| `error_*.json` | <https://developers.google.com/workspace/calendar/api/guides/errors>: `403 userRateLimitExceeded`, `403 rateLimitExceeded` (the page also gives it as `429`), `403 quotaExceeded`, `403 forbiddenForNonOrganizer`, `409 duplicate`, `410 updatedMinTooLongAgo` and `fullSyncRequired`, `410 deleted`, `412 conditionNotMet`, `404 notFound` |

Things the pages say that the rules rely on: `timeMin` is exclusive on an event's *end*, `timeMax` exclusive on its *start*;
`updatedMin` always includes entries deleted since; a `cancelled` event is a deletion and is only guaranteed to carry its `id`;
an event id is lower-case `a` to `v` and digits, 5 to 1 024 characters; `If-Match` takes the `etag` as the resource gives it and
a mismatch is a `412`; `patch` replaces the fields it names and leaves the others.

## Tasks

Read 2026-11-20 from Google's Tasks API reference. As for Calendar the pages print the shapes (property names, nesting,
types), not sample values, so the success files keep the page's names and nesting with values made up for these tests. The
errors are the same envelope as the Calendar errors above (`error.errors[].reason`), so the `error_*.json` files stand for
Tasks too. The reference gives `https://tasks.googleapis.com/tasks/v1/...` for every method, which is the host the code uses.

| File | Page |
|------|------|
| `tasks_page.json` | <https://developers.google.com/workspace/tasks/reference/rest/v1/tasks/list>, the response (`tasks#tasks`: `kind`, `etag`, `nextPageToken`, `items`) with items shaped as the `Task` resource <https://developers.google.com/workspace/tasks/reference/rest/v1/tasks>: a task with notes and a `due` (a timestamp at midnight, the time part is discarded), a task completed in a first-party client (`hidden`, with `completed`), a subtask (`parent`, `links`), and a `deleted` one |
| `task_created.json` | the `insert` response <https://developers.google.com/workspace/tasks/reference/rest/v1/tasks/insert> (a `Task` resource) |
| `task_lists.json` | <https://developers.google.com/workspace/tasks/reference/rest/v1/tasklists/list>, the response (`tasks#taskLists`) with `TaskList` items (`id`, `etag`, `title`, `updated`, `selfLink`) |
| `task_list_created.json` | the `insert` response of <https://developers.google.com/workspace/tasks/reference/rest/v1/tasklists/insert> (a `TaskList` resource) |

Things the pages say that the rules rely on: `due` records the date only and *the time portion of the timestamp is discarded when
setting this field*; `showCompleted` needs `showHidden` too to show tasks completed in first-party clients; `showDeleted` and
`updatedMin` are query parameters of `tasks.list`; `maxResults` is 20 by default and 100 at most; `title` is at most 1 024 and
`notes` at most 8 192 characters; a task has no priority, tags or reminders; `completed` is omitted for a task not completed.
The pages do not say whether `If-Match` is honoured on `patch` and `delete`, nor how old an `updatedMin` may be.
