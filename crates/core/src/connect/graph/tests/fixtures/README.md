# Graph fixtures (provisional)

Examples as Microsoft's reference pages print them, read 2026-11-20. A page's own example is shortened by Microsoft and
uses placeholder values; the files keep the page's property names and shapes. The recorded answers of the real service
replace them (the recording task).

| File | Page |
|------|------|
| `event_created.json` | <https://learn.microsoft.com/en-us/graph/api/user-post-events?view=graph-rest-1.0>, the 201 response with `Prefer: outlook.timezone="Pacific Standard Time"` |
| `calendars.json` | <https://learn.microsoft.com/en-us/graph/api/user-list-calendars?view=graph-rest-1.0>, the 200 response |
| `delta_page.json` | <https://learn.microsoft.com/en-us/graph/api/event-delta?view=graph-rest-1.0>, the response with an `@odata.nextLink`: the page prints one event with the properties it lists; the second entry here is the `@removed` shape the page describes (reason `deleted`) |

The `event` resource page (<https://learn.microsoft.com/en-us/graph/api/resources/event?view=graph-rest-1.0>) is the
source of the property names the scenario tests write; `dateTimeTimeZone`
(<https://learn.microsoft.com/en-us/graph/api/resources/datetimetimezone?view=graph-rest-1.0>) of the `dateTime` and
`timeZone` pair.

## To Do (read 2026-11-20)

| File | Page |
|------|------|
| `todo_delta_page.json` | <https://learn.microsoft.com/en-us/graph/api/todotask-delta?view=graph-rest-1.0>, the 200 response (page dated 2024-06-21): one task with its `@odata.etag`, no `dueDateTime`, no `categories`, no `linkedResources` (the page's request has no `$expand`); the page prints the `@odata.deltaLink` before `value` |
| `todo_created.json` | <https://learn.microsoft.com/en-us/graph/api/todotasklist-post-tasks?view=graph-rest-1.0>, the 201 response to a create with `categories` and one inline `linkedResources` entry (the page says the shape is shortened; it has no `externalId` because the request had none) |
| `todo_updated.json` | <https://learn.microsoft.com/en-us/graph/api/todotask-update?view=graph-rest-1.0>, the 200 response to the `PATCH` of `dueDateTime` (the page's due date is `04:00` UTC for a request in Eastern time: To Do's own reading of a date-only due is not settled by it) |
| `todo_lists_delta.json` | <https://learn.microsoft.com/en-us/graph/api/todotasklist-delta?view=graph-rest-1.0>, the 200 response (page dated 2024-06-21) |

The `todoTask` resource (<https://learn.microsoft.com/en-us/graph/api/resources/todotask?view=graph-rest-1.0>) and
`linkedResource` (<https://learn.microsoft.com/en-us/graph/api/resources/linkedresource?view=graph-rest-1.0>) pages are the
source of the property names the scenario tests write. The update page says a task's `body` accepts "only HTML type" on a
`PATCH`; the create and delta pages show `text`. Unsettled until the recordings.
