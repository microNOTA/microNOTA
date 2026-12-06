# Service fixtures

One file per answer shape of the service's table, for `transcribe::answer::classify` and the LAN fake's self-test.
Written from the service's public documentation (no credits spent); the rows marked `real` were replaced by bodies the
service sent on 2026-10-25 (keys redacted, the transcripts are the owner's own test memos).

**Format.** `NAME.http`, LF line endings: a status line (`HTTP/1.1 429`), the headers (`Content-Type`, `Retry-After` where
the row has one), one blank line, then the body verbatim up to the end of the file (one trailing LF is not part of the body).
Nothing in these files is a real key, organization or request id.

**Source column.** `real`: the body the service sent; `shape`: the structure is documented and the
wording or values are ours; `synthetic`: nothing is documented about this body, the file exercises the row.

| File | Status | Row it covers | Source | Note |
|------|--------|---------------|--------|------|
| `ok_text_fr.http` | 200 | 2xx with text: done | shape | a transcription with a one-language `languages` list; the wording is ours |
| `ok_usage_duration.http` | 200 | 2xx with text: done (usage object ignored) | real | the English memo of the real run: one line of JSON, `text`, `languages`, `usage` of type `duration` (whole seconds); the same for 16-bit, 8-bit and µ-law WAV |
| `ok_text_de.http` | 200 | 2xx with text: done (UTF-8 umlauts and `ß` unescaped) | real | the German memo of the real run |
| `ok_usage_tokens.http` | 200 | 2xx with text: done (no languages key, tokens usage) | shape | the documented tokens usage block; the transcript and the counts are ours |
| `ok_languages_empty.http` | 200 | 2xx with text: done (`languages: []`) | shape | the documented empty array for no reliable prediction; the text is ours |
| `ok_languages_two.http` | 200 | 2xx with text: done (two languages) | shape | a memo that mixes German and English |
| `ok_escapes.http` | 200 | 2xx with text: done (JSON escapes, `\uXXXX` pair) | synthetic | exercises `extract_json_string` |
| `ok_text_key_later.http` | 200 | 2xx with text: done (key order) | synthetic | the extractor must not assume `text` comes first |
| `ok_text_in_nested.http` | 200 | 2xx with text: done (a nested key named like the field) | synthetic | the extractor reads the top-level `text` |
| `ok_empty_text.http` | 200 | 2xx with empty text: no speech | shape | silence |
| `ok_whitespace_text.http` | 200 | 2xx with whitespace text: no speech | synthetic | only whitespace |
| `bad_answer_not_json.http` | 200 | 2xx not decodable: `Bad answer` | synthetic | a proxy page |
| `bad_answer_no_text.http` | 200 | 2xx not decodable: `Bad answer` | synthetic | no `text` key |
| `bad_answer_text_not_string.http` | 200 | 2xx not decodable: `Bad answer` | synthetic | `text` is not a string |
| `err_400_invalid_request.http` | 400 | 400: memo-permanent `Rejected audio` | shape | BadRequestError shape; the wording is ours; a real body would replace it |
| `err_400_languages.http` | 400 | 400: memo-permanent `Rejected audio` | synthetic | a rejected optional field (a later request might send them) |
| `err_413_too_large.http` | 413 | 413: memo-permanent `Too large` | synthetic | the docs name no 413 body; a real run may not trigger it (it would need 25 MB) |
| `err_413_html.http` | 413 | 413: memo-permanent `Too large` (not JSON) | synthetic | a proxy in front answers without JSON |
| `err_415.http` | 415 | 415: memo-permanent `Rejected audio` | synthetic |  |
| `err_422.http` | 422 | 422: memo-permanent `Rejected audio` | synthetic |  |
| `err_4xx_unknown.http` | 451 | unknown 4xx: memo-permanent `Bad answer` | synthetic |  |
| `err_401_incorrect_key.http` | 401 | 401: key rejected | real | A made-up wrong key on `POST /v1/audio/transcriptions` (unbilled, answered after 218 ms of body); the message echoes a masked key, redacted here; the body ends with `"status": 401` |
| `err_401_no_permission.http` | 401 | 401: key rejected (a restricted key on `GET /v1/models`) | synthetic | the documentation lists a key without the endpoint's permission under 401; the wording is ours |
| `err_401_no_org.http` | 401 | 401: key rejected | shape | the documented 401 for an account without an organization; the wording is ours |
| `err_401_ip.http` | 401 | 401: key rejected | shape | the documented 401 for a request from an address that is not allowed; the wording is ours |
| `err_403_region.http` | 403 | 403: key rejected | shape | the documented 403 for an unsupported country or region; the wording is ours, the code is from earlier API behaviour |
| `err_429_credit_balance_exhausted.http` | 429 | 429 `credit_balance_exhausted`: no credit | shape | docs: code `credit_balance_exhausted`, type may be `insufficient_quota`; message ours |
| `err_429_org_spend_limit.http` | 429 | 429 `organization_spend_limit_exceeded`: no credit | shape | docs: code |
| `err_429_project_spend_limit.http` | 429 | 429 `project_spend_limit_exceeded`: no credit | shape | docs: code |
| `err_429_org_usage_limit.http` | 429 | 429 `organization_usage_limit_exceeded`: no credit | shape | docs: code |
| `err_429_insufficient_quota.http` | 429 | 429 type `insufficient_quota`: no credit | shape | docs: the broader `error.type` can still be `insufficient_quota`; the old wording |
| `err_429_type_only.http` | 429 | 429 type `insufficient_quota`, no code: no credit | synthetic | the `code` key may be missing |
| `err_429_rate_limit.http` | 429 | 429 `rate_limit_exceeded`: transient (Retry-After honoured) | shape | docs: a rate-limit message for requests (Retry-After header when present); the wording is ours |
| `err_429_slow_down.http` | 429 | 429 `slow_down`: transient (Retry-After honoured) | shape | docs: type `rate_limit_error`, code `slow_down` |
| `err_429_rate_limit_no_header.http` | 429 | 429 `rate_limit_error` without Retry-After: transient (fixed wait) | synthetic | the header is optional |
| `err_429_retry_after_long.http` | 429 | 429 with Retry-After above 4 × `P_TX_RETRY_WAIT`: transient (fixed wait) | synthetic | 3 600 s is not honoured |
| `err_429_unknown.http` | 429 | 429 with an unknown type and code: unknown 4xx, memo-permanent `Bad answer` | synthetic | only the listed 429s are transient or credit |
| `err_408.http` | 408 | 408: transient | synthetic |  |
| `err_409.http` | 409 | 409: transient | synthetic |  |
| `err_425.http` | 425 | 425: transient | synthetic |  |
| `err_500.http` | 500 | 500: transient | shape | docs: a 500 for a server error; the wording is ours |
| `err_502.http` | 502 | 502: transient (not JSON) | synthetic |  |
| `err_503_overloaded.http` | 503 | 503 `server_is_overloaded`: transient (Retry-After honoured) | shape | docs: type `service_unavailable_error`, code `server_is_overloaded` |
| `err_503_no_header.http` | 503 | 503 without Retry-After: transient (fixed wait) | synthetic |  |
| `err_504.http` | 504 | 504: transient (empty body) | synthetic |  |
| `err_5xx_unknown.http` | 507 | unknown 5xx: transient | synthetic |  |
| `models_200.http` | 200 | `GET /v1/models` 200: key accepted | shape | the shape of the documented model list; the `gpt-transcribe` entry is the real one of the real run (the real list held 133 models, 21 280 B) |
| `models_401.http` | 401 | `GET /v1/models` 401: key rejected | shape | see err_401_incorrect_key |
| `models_403_region.http` | 403 | `GET /v1/models` 403: key rejected | shape | see err_403_region |
| `models_429_credit.http` | 429 | `GET /v1/models` 429 no credit: key accepted? (the list is not billed; a 429 here still reads as no credit) | synthetic | what the key check shows is decided in `answer.rs` |
