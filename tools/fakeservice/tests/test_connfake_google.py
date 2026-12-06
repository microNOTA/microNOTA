# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/fakeservice/connfake.py, Google's sign-in, token, revoke, Calendar and Tasks.

Started for real through `fakeservice.make_server` like test_connfake.py (127.0.0.1, port 0, no TLS, the browser's plain-http port beside
it). Every scripted failure has a control served intact, and `MutantTests` takes a check out of the stand-in and demands that the test
for it fails. The shapes are provisional, as `FakeGoogle`'s are: the tests pin what the fake does, not what Google does.

python3 -I -m unittest discover -s tools/fakeservice/tests -p 'test_*.py'
"""

import json
import os
import sys
import unittest
from pathlib import Path
from unittest import mock
from urllib.parse import parse_qs, quote, urlencode, urlsplit

HERE = Path(os.path.abspath(__file__)).parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))

import connfake  # noqa: E402
from test_connfake import JSON, REDIRECT, STATE, VERIFIER, Stand  # noqa: E402

GA = "https://www.googleapis.com/auth/"
SCOPE = f"openid email {GA}calendar {GA}tasks"
FORM = {"Content-Type": "application/x-www-form-urlencoded"}
DAY = 1_795_000_000 - 1_795_000_000 % 86400  # a day in 2026
CAL = "cal1"


class Clock:
    def __init__(self, t):
        self.t = float(t)

    def __call__(self):
        return self.t


def z(secs):
    return connfake.zulu(secs)


def reason(body):
    return body["error"]["errors"][0]["reason"]


class GStand(Stand):
    """A `Stand` with Google's calls."""

    def gauth(self, decision="allow", state=STATE, scope=SCOPE, **over):
        q = {
            "client_id": "gclient-1",
            "response_type": "code",
            "redirect_uri": REDIRECT,
            "scope": scope,
            "state": state,
            "code_challenge": connfake.sha256_challenge(VERIFIER),
            "code_challenge_method": "S256",
            "access_type": "offline",
            "prompt": "consent",
            "response_mode": "query",
            "decision": decision,
        }
        q.update(over)
        q = {k: v for k, v in q.items() if v is not None}
        return self.ask(
            "GET",
            connfake.G_AUTH + "?" + urlencode(q, quote_via=quote),
            port=self.http_port,
        )

    def gcode(self, **over):
        status, head, _ = self.gauth(**over)
        assert status == 302, status
        return parse_qs(urlsplit(head["Location"]).query)["code"][0]

    def gtoken(self, **form):
        form.setdefault("client_id", "gclient-1")
        form = {k: v for k, v in form.items() if v is not None}
        status, _, body = self.ask("POST", connfake.G_TOKEN, urlencode(form), FORM)
        return status, (json.loads(body) if body else None)

    def gredeem(self, auth=None, **over):
        form = {
            "grant_type": "authorization_code",
            "code": self.gcode(**(auth or {})),
            "redirect_uri": REDIRECT,
            "code_verifier": VERIFIER,
        }
        form.update(over)
        return self.gtoken(**form)

    def grefresh(self, token, **over):
        return self.gtoken(grant_type="refresh_token", refresh_token=token, **over)

    def grevoke(self, token, headers=FORM, body=None):
        raw = urlencode({"token": token}) if body is None else body
        status, _, answer = self.ask("POST", connfake.G_REVOKE, raw, headers)
        return status, (json.loads(answer) if answer else None)

    def sign_in(self, auth=None):
        status, body = self.gredeem(auth)
        assert status == 200, body
        self.tokens = body
        self.bearer_g = {"Authorization": "Bearer " + body["access_token"]}
        return body

    def api(self, prefix, method, path, body=None, headers=None, bearer=None):
        h = dict(self.bearer_g if bearer is None else bearer)
        h.update(headers or {})
        data = json.dumps(body) if isinstance(body, (dict, list)) else body
        status, head, raw = self.ask(method, prefix + path, data, h)
        try:
            return status, head, json.loads(raw) if raw else None
        except ValueError:  # an HTML page, or an answer that was cut
            return status, head, raw

    def cal(self, method, path, body=None, headers=None, bearer=None):
        return self.api(connfake.G_CAL, method, path, body, headers, bearer)

    def tasks(self, method, path, body=None, headers=None, bearer=None):
        return self.api(connfake.G_TASKS, method, path, body, headers, bearer)

    def events(self, cal=CAL, query=""):
        return self.cal(
            "GET",
            f"calendars/{quote(cal, safe='')}/events" + (f"?{query}" if query else ""),
        )


def ready(test, *extra, zone="UTC", seed=False):
    stand = GStand(test, *extra, seed=seed)
    stand.sign_in()
    stand.clock = Clock(DAY + 8 * 3600)
    stand.fake.clock = stand.clock
    stand.g = stand.fake.google
    stand.g.add_calendar(CAL, "Cal", tz=zone)
    return stand


def decode_claims(id_token):
    part = id_token.split(".")[1]
    return json.loads(connfake.base64.urlsafe_b64decode(part + "=" * (-len(part) % 4)))


class SignInTests(unittest.TestCase):
    def test_the_code_flow_gives_tokens_the_granted_scope_and_the_email(self):
        stand = GStand(self)
        status, head, _ = stand.gauth()
        self.assertEqual(status, 302)
        location = urlsplit(head["Location"])
        self.assertEqual(
            f"{location.scheme}://{location.netloc}{location.path}", REDIRECT
        )
        query = parse_qs(location.query)
        self.assertEqual(query["state"], [STATE])
        self.assertEqual(query["scope"], [SCOPE])
        status, body = stand.gtoken(
            grant_type="authorization_code",
            code=query["code"][0],
            redirect_uri=REDIRECT,
            code_verifier=VERIFIER,
        )
        self.assertEqual(status, 200, body)
        self.assertEqual(
            (body["token_type"], body["expires_in"], body["scope"]),
            ("Bearer", 3599, SCOPE),
        )
        self.assertTrue(
            body["access_token"].startswith("ya29.")
            and body["refresh_token"].startswith("1//")
        )
        claims = decode_claims(body["id_token"])
        self.assertEqual(
            (claims["iss"], claims["email"], claims["email_verified"]),
            ("https://accounts.google.com", "ada@example.com", True),
        )
        self.assertNotIn("name", claims)

    def test_there_is_no_refresh_token_without_offline_access(self):
        stand = GStand(self)
        status, body = stand.gredeem({"access_type": None})
        self.assertEqual(status, 200)
        self.assertNotIn("refresh_token", body)
        _, offline = GStand(self).gredeem()
        self.assertIn("refresh_token", offline)

    def test_the_sign_in_page_shows_the_scopes_and_the_choices_without_a_click(self):
        stand = GStand(self)
        status, _, page = stand.gauth(decision=None)
        self.assertEqual(status, 200)
        for text in (
            b"calendar",
            b"tasks",
            b"Allow Calendar only",
            b"Allow Tasks only",
            b"Deny",
            b"ada@example.com",
        ):
            self.assertIn(text, page)

    def test_conn_auto_answers_without_a_click_and_a_deny_is_access_denied(self):
        stand = GStand(self, "--conn-auto", "allow")
        status, head, _ = stand.gauth(decision=None)
        self.assertEqual(
            (status, "code" in parse_qs(urlsplit(head["Location"]).query)), (302, True)
        )
        for decision, error in (
            ("deny", "access_denied"),
            ("admin", "admin_policy_enforced"),
            ("login", "login_required"),
        ):
            status, head, _ = stand.gauth(decision=decision)
            query = parse_qs(urlsplit(head["Location"]).query)
            self.assertEqual(
                (status, query["error"], query["state"]), (302, [error], [STATE])
            )

    def test_a_partial_grant_gives_a_token_for_one_service_only(self):
        stand = GStand(self)
        body = stand.sign_in({"decision": "calendar"})
        self.assertEqual(
            sorted(body["scope"].split()), sorted(["openid", "email", GA + "calendar"])
        )
        stand.fake.google.add_calendar(CAL, "Cal")
        self.assertEqual(stand.cal("GET", "users/me/calendarList")[0], 200)
        status, _, err = stand.tasks("GET", "users/@me/lists")
        self.assertEqual(
            (status, reason(err), err["error"]["status"]),
            (403, "insufficientPermissions", "PERMISSION_DENIED"),
        )
        tasks_only = GStand(self)
        tasks_only.sign_in({"decision": "tasks"})
        self.assertEqual(tasks_only.tasks("GET", "users/@me/lists")[0], 200)
        self.assertEqual(
            reason(tasks_only.cal("GET", "users/me/calendarList")[2]),
            "insufficientPermissions",
        )

    def test_a_request_that_is_no_valid_code_flow_is_an_error_page_never_a_redirect(
        self,
    ):
        stand = GStand(self, "--g-redirect", REDIRECT, "--g-client", "gclient-1")
        cases = {
            "scope": (dict(scope=f"openid {GA}drive"), b"invalid_scope"),
            "empty scope": (dict(scope=""), b"invalid_scope"),
            "redirect": (
                dict(redirect_uri="http://evil.example/connect/"),
                b"redirect_uri_mismatch",
            ),
            "client": (dict(client_id="other"), b"invalid_client"),
            "response type": (dict(response_type="token"), b"invalid_request"),
            "challenge method": (
                dict(code_challenge_method="plain"),
                b"invalid_request",
            ),
        }
        for name, (over, text) in cases.items():
            status, head, page = stand.gauth(**over)
            self.assertEqual(status, 400, name)
            self.assertNotIn("Location", head, name)
            self.assertIn(text, page, name)
        self.assertEqual(stand.gauth()[0], 302, "the control, served intact")

    def test_a_request_without_a_challenge_needs_no_verifier(self):
        stand = GStand(self)
        status, body = stand.gtoken(
            grant_type="authorization_code",
            code=stand.gcode(code_challenge=None, code_challenge_method=None),
            redirect_uri=REDIRECT,
        )
        self.assertEqual(status, 200, body)

    def test_a_wrong_verifier_is_invalid_grant(self):
        stand = GStand(self)
        status, body = stand.gredeem(code_verifier="x" * 43)
        self.assertEqual(
            (status, body["error"], body["error_description"]),
            (400, "invalid_grant", "Invalid code verifier."),
        )
        status, body = stand.gredeem(code_verifier=None)
        self.assertEqual(
            (status, body["error_description"]), (400, "Missing code verifier.")
        )
        self.assertEqual(stand.gredeem()[0], 200, "the control")

    def test_a_code_is_used_once_and_must_come_back_with_its_redirect_uri(self):
        stand = GStand(self)
        code = stand.gcode()
        form = dict(
            grant_type="authorization_code",
            code=code,
            redirect_uri=REDIRECT,
            code_verifier=VERIFIER,
        )
        self.assertEqual(stand.gtoken(**form)[0], 200)
        status, body = stand.gtoken(**form)
        self.assertEqual(
            (status, body["error"], body["error_description"]),
            (400, "invalid_grant", "Bad Request"),
        )
        status, body = stand.gtoken(
            **{
                **form,
                "code": stand.gcode(),
                "redirect_uri": "http://192.168.1.6:8081/connect/",
            }
        )
        self.assertEqual((status, body["error"]), (400, "redirect_uri_mismatch"))
        self.assertEqual(
            stand.gtoken(**{**form, "code": "nonsense"})[1]["error_description"],
            "Bad Request",
        )
        self.assertEqual(
            stand.gtoken(grant_type="authorization_code")[1]["error"], "invalid_request"
        )

    def test_the_client_must_be_the_registered_one(self):
        stand = GStand(self, "--g-client", "gclient-1")
        self.assertEqual(stand.gredeem()[0], 200)
        status, body = stand.gtoken(
            grant_type="refresh_token", refresh_token="x", client_id="other"
        )
        self.assertEqual(
            (status, body["error"], body["error_description"]),
            (401, "invalid_client", "The OAuth client was not found."),
        )
        self.assertEqual(
            stand.gtoken(grant_type="refresh_token", refresh_token="x", client_id="")[
                0
            ],
            401,
        )

    def test_a_registered_secret_is_needed_and_without_one_a_sent_secret_shows_in_the_log(
        self,
    ):
        stand = GStand(self, "--g-secret", "s3cret")
        status, body = stand.gredeem()
        self.assertEqual(
            (status, body["error"], body["error_description"]),
            (400, "invalid_request", "client_secret is missing."),
        )
        self.assertEqual(stand.gredeem(client_secret="wrong")[0], 401)
        self.assertEqual(stand.gredeem(client_secret="s3cret")[0], 200)
        open_stand = GStand(self)
        self.assertEqual(open_stand.gredeem(client_secret="anything")[0], 200)
        sent = [
            json.loads(l)
            for l in open_stand.record.read_text().splitlines()
            if '"g-redeem"' in l
        ]
        self.assertIn("client_secret", sent[0]["form"])
        without = GStand(self)
        without.gredeem()
        redeem = [json.loads(l) for l in without.record.read_text().splitlines() if '"g-redeem"' in l]
        self.assertNotIn("client_secret", redeem[0]["form"])

    def test_the_token_endpoint_wants_a_form_post_and_a_known_grant_type(self):
        stand = GStand(self)
        status, _, raw = stand.ask(
            "POST", connfake.G_TOKEN, json.dumps({"client_id": "gclient-1"}), JSON
        )
        self.assertEqual((status, json.loads(raw)["error"]), (400, "invalid_request"))
        self.assertEqual(stand.ask("GET", connfake.G_TOKEN)[0], 405)
        status, body = stand.gtoken(grant_type="password")
        self.assertEqual((status, body["error"]), (400, "unsupported_grant_type"))
        self.assertEqual(
            stand.gtoken()[1]["error_description"],
            "Missing required parameter: grant_type",
        )

    def test_a_refresh_answers_an_access_token_and_never_a_new_refresh_token(self):
        stand = GStand(self)
        first = stand.sign_in()
        status, body = stand.grefresh(first["refresh_token"])
        self.assertEqual(status, 200, body)
        self.assertNotIn("refresh_token", body)
        self.assertEqual(body["scope"], SCOPE)
        self.assertEqual(
            stand.grefresh(first["refresh_token"])[0],
            200,
            "the same refresh token goes on working",
        )
        self.assertNotEqual(body["access_token"], first["access_token"])

    def test_a_strict_stand_in_rotates_the_refresh_token_and_a_lenient_one_keeps_the_old_one(
        self,
    ):
        strict = GStand(self, "--g-rotation", "strict")
        old = strict.sign_in()["refresh_token"]
        status, body = strict.grefresh(old)
        self.assertEqual(status, 200)
        self.assertNotEqual(body["refresh_token"], old)
        self.assertEqual(strict.grefresh(old)[1]["error"], "invalid_grant")
        self.assertEqual(strict.grefresh(body["refresh_token"])[0], 200)
        lenient = GStand(self, "--g-rotation", "lenient")
        old = lenient.sign_in()["refresh_token"]
        new = lenient.grefresh(old)[1]["refresh_token"]
        self.assertNotEqual(new, old)
        self.assertEqual(lenient.grefresh(old)[0], 200)

    def test_an_unknown_refresh_token_is_bad_request_and_a_missing_one_invalid_request(
        self,
    ):
        stand = GStand(self)
        status, body = stand.grefresh("1//nonsense")
        self.assertEqual(
            (status, body["error"], body["error_description"]),
            (400, "invalid_grant", "Bad Request"),
        )
        self.assertEqual(
            stand.gtoken(grant_type="refresh_token")[1]["error"], "invalid_request"
        )

    def test_the_user_taking_the_access_back_ends_the_refresh_and_the_api(self):
        stand = ready(self)
        self.assertEqual(stand.events()[0], 200)
        stand.g.revoke_grants()
        status, body = stand.grefresh(stand.tokens["refresh_token"])
        self.assertEqual(
            (status, body["error"], body["error_description"]),
            (400, "invalid_grant", "Token has been expired or revoked."),
        )
        status, _, err = stand.events()
        self.assertEqual(
            (status, reason(err), err["error"]["status"]),
            (401, "authError", "UNAUTHENTICATED"),
        )
        stand.g.restore_grants()
        self.assertEqual(stand.events()[0], 200)

    def test_the_control_file_revokes_the_grants_and_only_for_google(self):
        ctl = Path(self.id() + ".ctl")
        self.addCleanup(lambda: ctl.exists() and ctl.unlink())
        ctl.write_text("# the user takes it back\n")
        stand = GStand(self, "--conn-control", str(ctl))
        stand.sign_in()
        ms = stand.bearer()
        self.assertEqual(stand.grefresh(stand.tokens["refresh_token"])[0], 200)
        ctl.write_text("google-revoke-grants\n")
        self.assertEqual(
            stand.grefresh(stand.tokens["refresh_token"])[1]["error"], "invalid_grant"
        )
        self.assertEqual(
            stand.graph("GET", "calendars", bearer=ms)[0],
            200,
            "Microsoft's grants are not Google's",
        )
        ctl.write_text("revoke-grants\n")
        self.assertEqual(
            stand.grefresh(stand.tokens["refresh_token"])[0],
            200,
            "and Microsoft's line is not Google's",
        )
        ctl.write_text("")
        self.assertEqual(stand.grefresh(stand.tokens["refresh_token"])[0], 200)


class RevokeTests(unittest.TestCase):
    def test_revoking_the_refresh_token_ends_the_grant_with_an_empty_200(self):
        stand = ready(self)
        status, _, raw = stand.ask(
            "POST",
            connfake.G_REVOKE,
            urlencode({"token": stand.tokens["refresh_token"]}),
            FORM,
        )
        self.assertEqual((status, raw), (200, b""))
        status, body = stand.grefresh(stand.tokens["refresh_token"])
        self.assertEqual(
            (status, body["error_description"]),
            (400, "Token has been expired or revoked."),
        )
        self.assertEqual(
            stand.events()[0], 401, "the access token of the grant is gone too"
        )

    def test_revoking_the_access_token_ends_the_whole_grant(self):
        stand = ready(self)
        self.assertEqual(stand.grevoke(stand.tokens["access_token"]), (200, None))
        self.assertEqual(
            stand.grefresh(stand.tokens["refresh_token"])[1]["error"], "invalid_grant"
        )

    def test_any_other_token_and_a_second_revoke_are_invalid_token(self):
        stand = ready(self)
        for token in ("1//nonsense", "ya29.nonsense", ""):
            status, body = stand.grevoke(token)
            self.assertEqual(
                (status, body["error"], body["error_description"]),
                (400, "invalid_token", "Token expired or revoked"),
                token,
            )
        refresh = stand.tokens["refresh_token"]
        self.assertEqual(stand.grevoke(refresh)[0], 200)
        self.assertEqual(stand.grevoke(refresh)[1]["error"], "invalid_token")

    def test_a_revoke_needs_a_form_post_with_a_token(self):
        stand = ready(self)
        self.assertEqual(
            stand.grevoke("x", headers=JSON, body='{"token":"x"}')[1]["error"],
            "invalid_request",
        )
        self.assertEqual(
            stand.grevoke("x", body="other=1")[1]["error"], "invalid_request"
        )
        self.assertEqual(stand.ask("GET", connfake.G_REVOKE)[0], 405)
        self.assertEqual(
            stand.events()[0], 200, "the control: nothing above revoked it"
        )

    def test_a_revoke_of_one_grant_leaves_another_alone(self):
        stand = ready(self)
        second = stand.gredeem()[1]
        stand.grevoke(stand.tokens["refresh_token"])
        self.assertEqual(stand.grefresh(second["refresh_token"])[0], 200)


class AccessTests(unittest.TestCase):
    def test_the_api_needs_a_bearer_token_that_lives(self):
        stand = ready(self)
        self.assertEqual(stand.cal("GET", "users/me/calendarList", bearer={})[0], 401)
        self.assertEqual(
            stand.cal(
                "GET",
                "users/me/calendarList",
                bearer={"Authorization": "Bearer nonsense"},
            )[0],
            401,
        )
        self.assertEqual(stand.cal("GET", "users/me/calendarList")[0], 200)
        stand.fake.google.expire_access()
        self.assertEqual(stand.cal("GET", "users/me/calendarList")[0], 401)
        stand.fake.google.set_access_requests(2)
        stand.sign_in()
        self.assertEqual(
            [stand.cal("GET", "users/me/calendarList")[0] for _ in range(3)],
            [200, 200, 401],
        )

    def test_a_token_in_the_query_is_not_a_bearer_token_and_the_system_names_are_accepted(
        self,
    ):
        stand = ready(self)
        token = stand.tokens["access_token"]
        status, _, _ = stand.cal(
            "GET", "users/me/calendarList?access_token=" + token, bearer={}
        )
        self.assertEqual(status, 401)
        self.assertEqual(
            stand.cal(
                "GET",
                "users/me/calendarList?prettyPrint=false&alt=json&quotaUser=a&key=k",
            )[0],
            200,
        )

    def test_a_microsoft_token_is_no_google_token(self):
        stand = ready(self)
        ms = stand.bearer()
        self.assertEqual(stand.cal("GET", "users/me/calendarList", bearer=ms)[0], 401)
        self.assertEqual(
            stand.graph("GET", "calendars", bearer={})[0],
            401,
            "and Google's is none of Microsoft's",
        )

    def test_the_browser_port_serves_the_sign_in_and_nothing_of_the_api(self):
        stand = ready(self)
        for path in (
            connfake.G_TOKEN,
            connfake.G_REVOKE,
            connfake.G_CAL + "users/me/calendarList",
            connfake.G_TASKS + "users/@me/lists",
        ):
            self.assertEqual(stand.ask("GET", path, port=stand.http_port)[0], 404, path)

    def test_a_path_or_a_verb_that_is_not_served_is_googles_html_404(self):
        stand = ready(self)
        for method, path in (
            ("GET", "nothing"),
            ("DELETE", f"calendars/{CAL}/events"),
            ("PATCH", f"calendars/{CAL}/events"),
        ):
            status, head, raw = stand.cal(method, path)
            self.assertEqual(status, 404, path)
            self.assertIn("text/html", head["Content-Type"])
            self.assertIn(b"404", raw)
        self.assertEqual(stand.tasks("POST", "lists/x/tasks/y/move")[0], 404)


class CalendarListTests(unittest.TestCase):
    def test_the_list_has_roles_the_primary_and_hides_what_the_user_hid_or_removed(
        self,
    ):
        stand = ready(self, seed=True)
        g = stand.g
        g.add_calendar("w", "Writer", role="writer")
        g.add_calendar("h", "Hidden", hidden=True)
        g.add_calendar("gone", "Removed")
        g.remove_calendar("gone")
        status, _, body = stand.cal("GET", "users/me/calendarList")
        self.assertEqual(status, 200)
        self.assertEqual(body["kind"], "calendar#calendarList")
        ids = [c["id"] for c in body["items"]]
        self.assertNotIn("h", ids)
        self.assertNotIn("gone", ids)
        self.assertEqual(
            {c["id"]: c["accessRole"] for c in body["items"]}["w"], "writer"
        )
        primary = [c for c in body["items"] if c.get("primary")]
        self.assertEqual([c["id"] for c in primary], ["ada@example.com"])
        self.assertIn(
            "h",
            [
                c["id"]
                for c in stand.cal("GET", "users/me/calendarList?showHidden=true")[2][
                    "items"
                ]
            ],
        )
        shown = stand.cal("GET", "users/me/calendarList?showDeleted=true")[2]["items"]
        self.assertTrue([c for c in shown if c["id"] == "gone"][0]["deleted"])
        floor = stand.cal("GET", "users/me/calendarList?minAccessRole=writer")[2][
            "items"
        ]
        self.assertNotIn(
            "en.usa#holiday@group.v.calendar.google.com", [c["id"] for c in floor]
        )
        self.assertIn("w", [c["id"] for c in floor])

    def test_an_id_is_percent_encoded_in_a_path_and_primary_names_the_primary_calendar(
        self,
    ):
        stand = ready(self, seed=True)
        holiday = quote("en.usa#holiday@group.v.calendar.google.com", safe="")
        self.assertEqual(holiday, "en.usa%23holiday%40group.v.calendar.google.com")
        status, _, entry = stand.cal("GET", f"users/me/calendarList/{holiday}")
        self.assertEqual((status, entry["accessRole"]), (200, "reader"))
        self.assertEqual(
            stand.events("en.usa#holiday@group.v.calendar.google.com")[0], 200
        )
        self.assertEqual(stand.events("primary")[2]["summary"], "ada@example.com")
        self.assertEqual(stand.cal("GET", "users/me/calendarList/nothing")[0], 404)
        stand.g.remove_calendar(CAL)
        self.assertEqual(stand.cal("GET", f"users/me/calendarList/{CAL}")[0], 404)
        self.assertEqual(stand.events(CAL)[0], 404)

    def test_the_list_comes_in_pages_and_a_token_belongs_to_its_query(self):
        stand = ready(self)
        for i in range(4):
            stand.g.add_calendar(f"c{i}", f"C{i}")
        seen, token, pages = [], None, 0
        while True:
            _, _, body = stand.cal(
                "GET",
                "users/me/calendarList?maxResults=2"
                + (f"&pageToken={token}" if token else ""),
            )
            seen += [c["id"] for c in body["items"]]
            pages += 1
            token = body.get("nextPageToken")
            if not token:
                break
        self.assertEqual((seen, pages), ([CAL, "c0", "c1", "c2", "c3"], 3))
        first = stand.cal("GET", "users/me/calendarList?maxResults=2")[2][
            "nextPageToken"
        ]
        status, _, err = stand.cal(
            "GET", f"users/me/calendarList?showHidden=true&pageToken={first}"
        )
        self.assertEqual((status, reason(err)), (400, "invalid"))
        self.assertEqual(stand.cal("GET", "users/me/calendarList?pageToken=zz")[0], 400)
        self.assertEqual(stand.cal("GET", "users/me/calendarList?maxResults=0")[0], 400)

    def test_empty_pages_come_first_when_asked_to_and_a_name_that_is_not_modelled_is_a_400(
        self,
    ):
        stand = ready(self, "--g-empty-pages", "2")
        body = stand.cal("GET", "users/me/calendarList")[2]
        self.assertEqual((body["items"], "nextPageToken" in body), ([], True))
        token = body["nextPageToken"]
        body = stand.cal("GET", f"users/me/calendarList?pageToken={token}")[2]
        self.assertEqual(body["items"], [])
        body = stand.cal(
            "GET", f"users/me/calendarList?pageToken={body['nextPageToken']}"
        )[2]
        self.assertEqual([c["id"] for c in body["items"]], [CAL])
        status, _, err = stand.cal("GET", "users/me/calendarList?colour=red")
        self.assertEqual((status, reason(err)), (400, "invalid"))
        self.assertIn("Unknown name", err["error"]["message"])


class EventListTests(unittest.TestCase):
    def add(self, stand, summary, start, end, **kw):
        return stand.g.add_event(CAL, summary, start, end, **kw)

    def ids(self, stand, query=""):
        status, _, body = stand.events(CAL, query)
        self.assertEqual(status, 200, body)
        return [e["id"] for e in body["items"]]

    def test_the_window_bounds_are_exclusive_timemin_on_the_end_timemax_on_the_start(
        self,
    ):
        stand = ready(self)
        a = self.add(stand, "A", DAY + 9 * 3600, DAY + 10 * 3600, id="event0001")
        self.assertEqual(
            self.ids(
                stand, f"timeMin={z(DAY + 10 * 3600 - 1)}&timeMax={z(DAY + 12 * 3600)}"
            ),
            [a],
        )
        self.assertEqual(
            self.ids(
                stand, f"timeMin={z(DAY + 10 * 3600)}&timeMax={z(DAY + 12 * 3600)}"
            ),
            [],
        )
        self.assertEqual(
            self.ids(stand, f"timeMin={z(DAY)}&timeMax={z(DAY + 9 * 3600 + 1)}"), [a]
        )
        self.assertEqual(
            self.ids(stand, f"timeMin={z(DAY)}&timeMax={z(DAY + 9 * 3600)}"), []
        )

    def test_a_time_needs_an_offset_and_an_empty_range_is_refused(self):
        stand = ready(self)
        for query in (
            "timeMin=2026-11-20T09:00:00",
            "timeMax=2026-11-20",
            "updatedMin=nonsense",
            "timeMin=2026-11-20%2009:00:00Z",
        ):
            status, _, err = stand.events(CAL, query)
            self.assertEqual((status, reason(err)), (400, "invalid"), query)
        both = f"timeMin={z(DAY + 100)}&timeMax={z(DAY + 100)}"
        status, _, err = stand.events(CAL, both)
        self.assertEqual((status, reason(err)), (400, "timeRangeEmpty"))
        offset = quote("2026-11-20T10:00:00+01:00", safe="")
        self.assertEqual(stand.events(CAL, f"timeMin={offset}")[0], 200)

    def test_an_event_is_googles_shape_with_empty_texts_left_out(self):
        stand = ready(self, zone="Europe/Berlin")
        self.add(
            stand,
            "Dentist",
            DAY + 9 * 3600,
            DAY + 10 * 3600,
            zone="Europe/Berlin",
            id="event0001",
            location="Main Street 1",
        )
        self.add(stand, "", DAY + 11 * 3600, DAY + 12 * 3600, id="event0002")
        items = stand.events(CAL, "orderBy=startTime&singleEvents=true")[2]["items"]
        full, bare = items
        self.assertEqual(full["summary"], "Dentist")
        self.assertEqual(full["location"], "Main Street 1")
        self.assertNotIn("description", full)
        self.assertNotIn("summary", bare)
        self.assertEqual(full["start"]["timeZone"], "Europe/Berlin")
        self.assertTrue(full["start"]["dateTime"].endswith("+01:00"))
        self.assertEqual(bare["start"]["dateTime"][-1], "Z")
        self.assertEqual(
            (full["status"], full["reminders"], full["kind"]),
            ("confirmed", {"useDefault": True}, "calendar#event"),
        )
        for key in (
            "etag",
            "iCalUID",
            "htmlLink",
            "created",
            "updated",
            "creator",
            "organizer",
            "sequence",
        ):
            self.assertIn(key, full)

    def test_whole_days_are_read_in_the_calendars_zone_for_the_window(self):
        stand = ready(self, zone="Europe/Berlin")
        self.add(stand, "Holiday", "2026-11-20", "2026-11-21", id="event0001")
        midnight = (
            connfake.secs_of(2026, 11, 20) - 3600
        )  # Berlin's midnight, 2026-11-19 23:00 UTC
        end = midnight + 86400
        self.assertEqual(self.ids(stand, f"timeMin={z(end - 1)}"), ["event0001"])
        self.assertEqual(self.ids(stand, f"timeMin={z(end)}"), [])
        self.assertEqual(self.ids(stand, f"timeMax={z(midnight + 1)}"), ["event0001"])
        self.assertEqual(self.ids(stand, f"timeMax={z(midnight)}"), [])
        event = stand.events(CAL)[2]["items"][0]
        self.assertEqual(
            (event["start"], event["end"]),
            ({"date": "2026-11-20"}, {"date": "2026-11-21"}),
        )

    def test_the_timezone_parameter_converts_every_time_written(self):
        stand = ready(self)
        self.add(stand, "A", DAY + 9 * 3600, DAY + 10 * 3600, id="event0001")
        new_york = stand.events(CAL, "timeZone=America/New_York")[2]["items"][0]
        self.assertEqual(new_york["start"]["timeZone"], "America/New_York")
        self.assertTrue(new_york["start"]["dateTime"].endswith("-05:00"))
        self.assertEqual(stand.events(CAL, "timeZone=Nowhere/Land")[0], 400)
        single = stand.cal(
            "GET", f"calendars/{CAL}/events/event0001?timeZone=Europe/Berlin"
        )[2]
        self.assertTrue(single["start"]["dateTime"].endswith("+01:00"))

    def test_updatedmin_is_inclusive_and_always_tells_the_cancelled_ones(self):
        stand = ready(self)
        t0 = stand.clock.t
        old = self.add(stand, "Old", DAY + 9 * 3600, DAY + 10 * 3600, id="event0001")
        stand.clock.t = t0 + 60
        new = self.add(stand, "New", DAY + 11 * 3600, DAY + 12 * 3600, id="event0002")
        self.assertEqual(
            self.ids(stand, f"updatedMin={z(t0 + 60)}"),
            [new],
            "an event updated exactly then is in, an older one is out",
        )
        self.assertEqual(self.ids(stand, f"updatedMin={z(t0)}"), [old, new])
        stand.clock.t = t0 + 120
        stand.g.remove_event(CAL, old)
        got = stand.events(CAL, f"updatedMin={z(t0 + 100)}")[2]["items"]
        self.assertEqual(
            [(e["id"], e["status"]) for e in got],
            [(old, "cancelled")],
            "no showDeleted needed",
        )
        self.assertEqual(
            self.ids(stand), [new], "without updatedMin a cancelled event is not listed"
        )
        self.assertEqual(self.ids(stand, "showDeleted=true"), [old, new])
        short = stand.events(CAL, "showDeleted=true")[2]["items"][0]
        self.assertEqual(set(short), {"kind", "etag", "id", "status"})

    def test_an_updatedmin_older_than_the_server_remembers_is_410(self):
        stand = ready(self)
        stand.g.forget_before(stand.clock.t - 10)
        status, _, err = stand.events(CAL, f"updatedMin={z(stand.clock.t - 3600)}")
        self.assertEqual((status, reason(err)), (410, "updatedMinTooLongAgo"))
        self.assertEqual(stand.events(CAL, f"updatedMin={z(stand.clock.t)}")[0], 200)

    def test_a_series_is_listed_as_instances_and_only_with_singleevents(self):
        stand = ready(self)
        ids = stand.g.add_series(
            CAL, "series1", "Stand-up", DAY + 9 * 3600, DAY + 9 * 3600 + 900, count=3
        )
        status, _, err = stand.events(CAL)
        self.assertEqual((status, reason(err)), (400, "invalid"))
        items = stand.events(CAL, "singleEvents=true&orderBy=startTime")[2]["items"]
        self.assertEqual([e["id"] for e in items], ids)
        self.assertTrue(ids[0].startswith("series1_2026"))
        self.assertEqual({e["recurringEventId"] for e in items}, {"series1"})
        self.assertIn("originalStartTime", items[0])
        self.assertEqual(
            stand.cal("GET", f"calendars/{CAL}/events/series1")[0],
            404,
            "the master is never readable",
        )
        self.assertEqual(stand.events(CAL, "orderBy=startTime")[0], 400)
        status, _, _ = stand.cal("DELETE", f"calendars/{CAL}/events/{ids[1]}")
        self.assertEqual(status, 204)
        got = stand.events(CAL, "singleEvents=true&showDeleted=true")[2]["items"]
        cancelled = [e for e in got if e["status"] == "cancelled"]
        self.assertEqual(
            [(e["id"], e["recurringEventId"]) for e in cancelled], [(ids[1], "series1")]
        )
        self.assertIn("originalStartTime", cancelled[0])
        self.assertEqual(len(stand.events(CAL, "singleEvents=true")[2]["items"]), 2)

    def test_pages_follow_maxresults_and_the_token_of_another_query_is_refused(self):
        stand = ready(self)
        for i in range(5):
            self.add(
                stand, f"E{i}", DAY + i * 3600, DAY + i * 3600 + 600, id=f"event000{i}"
            )
        seen, token = [], None
        while True:
            _, _, body = stand.events(
                CAL,
                "maxResults=2&singleEvents=true"
                + (f"&pageToken={token}" if token else ""),
            )
            seen.append([e["id"] for e in body["items"]])
            token = body.get("nextPageToken")
            if not token:
                self.assertIn("nextSyncToken", body)
                break
            self.assertNotIn("nextSyncToken", body)
        self.assertEqual([len(p) for p in seen], [2, 2, 1])
        first = stand.events(CAL, "maxResults=2")[2]["nextPageToken"]
        status, _, err = stand.events(
            CAL, f"maxResults=2&showDeleted=true&pageToken={first}"
        )
        self.assertEqual((status, reason(err)), (400, "invalid"))
        self.assertEqual(len(stand.events(CAL, "maxResults=999999")[2]["items"]), 5)

    def test_empty_pages_do_not_end_a_list(self):
        stand = ready(self, "--g-empty-pages", "3")
        self.add(stand, "A", DAY, DAY + 600, id="event0001")
        collected, token, pages = [], None, 0
        while True:
            _, _, body = stand.events(
                CAL, "maxResults=10" + (f"&pageToken={token}" if token else "")
            )
            collected += body["items"]
            pages += 1
            token = body.get("nextPageToken")
            if not token:
                break
        self.assertEqual((len(collected), pages), (1, 4))

    def test_a_sync_token_lists_what_changed_cancelled_events_included(self):
        stand = ready(self)
        a = self.add(stand, "A", DAY, DAY + 600, id="event0001")
        b = self.add(stand, "B", DAY + 3600, DAY + 4200, id="event0002")
        body = stand.events(CAL)[2]
        token = body["nextSyncToken"]
        stand.g.edit_event(CAL, a, summary="A changed")
        stand.g.remove_event(CAL, b)
        got = stand.events(CAL, f"syncToken={token}")[2]
        self.assertEqual(
            [(e["id"], e["status"]) for e in got["items"]],
            [(a, "confirmed"), (b, "cancelled")],
        )
        self.assertIn("nextSyncToken", got)
        self.assertEqual(
            stand.events(CAL, f"syncToken={got['nextSyncToken']}")[2]["items"], []
        )

    def test_a_sync_token_cannot_be_combined_and_expires_as_410_full_sync_required(
        self,
    ):
        stand = ready(self)
        token = stand.events(CAL)[2]["nextSyncToken"]
        for extra in (
            f"timeMin={z(DAY)}",
            f"timeMax={z(DAY)}",
            f"updatedMin={z(DAY)}",
            "orderBy=updated",
        ):
            self.assertEqual(
                stand.events(CAL, f"syncToken={token}&{extra}")[0], 400, extra
            )
        self.assertEqual(stand.events(CAL, "syncToken=nonsense")[0], 400)
        self.assertNotIn("nextSyncToken", stand.events(CAL, f"timeMin={z(DAY)}")[2])
        single = stand.events(CAL, "singleEvents=true")[2]["nextSyncToken"]
        status, _, err = stand.events(CAL, f"syncToken={single}")
        self.assertEqual((status, reason(err)), (410, "fullSyncRequired"), "asked the other way")
        stand.g.expire_sync_tokens()
        status, _, err = stand.events(CAL, f"syncToken={token}")
        self.assertEqual((status, reason(err)), (410, "fullSyncRequired"))
        self.assertIn(
            "nextSyncToken", stand.events(CAL)[2], "a full list gives a new one"
        )

    def test_fields_is_a_partial_response_that_the_stand_in_can_honour_ignore_or_refuse(
        self,
    ):
        mask = "items(id,start/dateTime),nextPageToken"
        stand = ready(self)
        self.add(stand, "A", DAY, DAY + 600, id="event0001")
        got = stand.events(CAL, "fields=" + quote(mask))[2]
        self.assertEqual(
            got,
            {
                "items": [
                    {
                        "id": "event0001",
                        "start": {"dateTime": z(DAY).replace("Z", "") + "Z"},
                    }
                ]
            },
        )
        self.assertEqual(stand.events(CAL, "fields=" + quote("items(id"))[0], 400)
        self.assertEqual(stand.events(CAL, "fields=" + quote("items/"))[0], 400)
        ignoring = ready(self, "--g-fields", "ignore")
        self.add(ignoring, "A", DAY, DAY + 600, id="event0001")
        self.assertIn(
            "summary", ignoring.events(CAL, "fields=" + quote(mask))[2]["items"][0]
        )
        refusing = ready(self, "--g-fields", "refuse")
        status, _, err = refusing.events(CAL, "fields=" + quote(mask))
        self.assertEqual((status, reason(err)), (400, "invalidParameter"))
        self.assertEqual(refusing.events(CAL)[0], 200)


class EventWriteTests(unittest.TestCase):
    def body(self, **over):
        v = {
            "id": "event0001",
            "summary": "Dentist",
            "start": {"dateTime": "2026-11-20T09:00:00Z"},
            "end": {"dateTime": "2026-11-20T10:00:00Z"},
        }
        v.update(over)
        return {k: x for k, x in v.items() if x is not None}

    def insert(self, stand, body=None, cal=CAL, headers=JSON):
        return stand.cal(
            "POST",
            f"calendars/{cal}/events",
            self.body() if body is None else body,
            headers,
        )

    def test_an_insert_keeps_the_clients_own_id_and_answers_200_with_the_etag_header(
        self,
    ):
        stand = ready(self)
        status, head, event = self.insert(
            stand, self.body(location="Main Street 1", description="Teeth")
        )
        self.assertEqual(
            (status, event["id"], event["summary"], event["location"]),
            (200, "event0001", "Dentist", "Main Street 1"),
        )
        self.assertEqual(head["ETag"], event["etag"])
        self.assertEqual(
            stand.cal("GET", f"calendars/{CAL}/events/event0001")[2], event
        )
        self.assertEqual(event["start"]["dateTime"], "2026-11-20T09:00:00Z")

    def test_an_id_that_exists_is_a_conflict_a_cancelled_one_too(self):
        stand = ready(self)
        self.assertEqual(self.insert(stand)[0], 200)
        status, _, err = self.insert(stand)
        self.assertEqual((status, reason(err)), (409, "duplicate"))
        self.assertEqual(
            stand.cal("DELETE", f"calendars/{CAL}/events/event0001")[0], 204
        )
        self.assertEqual(self.insert(stand)[0], 409, "the tombstone keeps the id")
        stand.g.purge_cancelled(CAL)
        self.assertEqual(self.insert(stand)[0], 200)
        stand.g.add_calendar("other", "Other")
        self.assertEqual(
            self.insert(stand, cal="other")[0], 200, "ids are per calendar"
        )

    def test_an_event_without_an_id_gets_one_and_a_bad_id_is_refused(self):
        stand = ready(self)
        status, _, event = self.insert(stand, self.body(id=None))
        self.assertEqual(status, 200)
        self.assertRegex(event["id"], r"^[0-9a-v]{5,}$")
        for bad in ("abc", "x" * 5, "UPPER1", "a b c d e", "a" * 1025, 17):
            status, _, err = self.insert(stand, self.body(id=bad))
            self.assertEqual((status, reason(err)), (400, "invalid"), bad)
        self.assertEqual(self.insert(stand, self.body(id="a" * 1024))[0], 200)

    def test_start_and_end_are_required_and_must_agree(self):
        stand = ready(self)
        cases = {
            "no start": (self.body(start=None), "required"),
            "no end": (self.body(end=None), "required"),
            "local time without a zone": (
                self.body(start={"dateTime": "2026-11-20T09:00:00"}),
                "required",
            ),
            "date and dateTime": (
                self.body(
                    start={"date": "2026-11-20", "dateTime": "2026-11-20T09:00:00Z"}
                ),
                "invalid",
            ),
            "mixed kinds": (self.body(start={"date": "2026-11-20"}), "invalid"),
            "end before start": (
                self.body(end={"dateTime": "2026-11-20T08:00:00Z"}),
                "timeRangeEmpty",
            ),
            "empty whole day": (
                self.body(start={"date": "2026-11-20"}, end={"date": "2026-11-20"}),
                "timeRangeEmpty",
            ),
            "bad date": (
                self.body(start={"date": "20-11-2026"}, end={"date": "2026-11-21"}),
                "invalid",
            ),
        }
        for name, (body, want) in cases.items():
            status, _, err = self.insert(stand, body)
            self.assertEqual((status, reason(err)), (400, want), name)
        local = self.body(
            start={"dateTime": "2026-11-20T09:00:00", "timeZone": "Europe/Berlin"},
            end={"dateTime": "2026-11-20T10:00:00", "timeZone": "Europe/Berlin"},
        )
        status, _, event = self.insert(stand, local)
        self.assertEqual(
            (status, event["start"]["dateTime"], event["start"]["timeZone"]),
            (200, "2026-11-20T09:00:00+01:00", "Europe/Berlin"),
        )
        self.assertEqual(
            self.insert(
                stand,
                self.body(id="event0002", end={"dateTime": "2026-11-20T09:00:00Z"}),
            )[0],
            200,
            "a zero length is allowed",
        )

    def test_a_name_the_resource_does_not_have_and_a_series_are_refused(self):
        stand = ready(self)
        for extra in (
            {"colour": "red"},
            {"recurrence": ["RRULE:FREQ=DAILY"]},
            {"status": "cancelled"},
        ):
            status, _, err = self.insert(stand, self.body(**extra))
            self.assertEqual((status, reason(err)), (400, "invalid"), extra)
        self.assertEqual(
            self.insert(stand, self.body(status="tentative"))[2]["status"], "tentative"
        )

    def test_the_body_must_be_json_of_the_allowed_size_and_the_calendar_writable(self):
        stand = ready(self)
        self.assertEqual(self.insert(stand, headers={})[0], 415)
        self.assertEqual(
            stand.cal("POST", f"calendars/{CAL}/events", "{not json", JSON)[2]["error"][
                "errors"
            ][0]["reason"],
            "parseError",
        )
        self.assertEqual(
            stand.cal("POST", f"calendars/{CAL}/events", "[1]", JSON)[0], 400
        )
        stand.fake.google.item_max = 200
        self.assertEqual(self.insert(stand, self.body(description="x" * 300))[0], 413)
        self.assertEqual(self.insert(stand)[0], 200, "the control")
        stand.g.add_calendar("ro", "Read only", role="reader")
        status, _, err = self.insert(stand, cal="ro")
        self.assertEqual((status, reason(err)), (403, "forbidden"))
        self.assertEqual(
            stand.cal("PATCH", "calendars/ro/events/x", {"summary": "x"}, JSON)[0], 403
        )
        self.assertEqual(stand.cal("DELETE", "calendars/ro/events/x")[0], 403)
        self.assertEqual(self.insert(stand, cal="nowhere")[0], 404)

    def test_reminders_and_attendees_are_stored_and_a_bad_one_is_refused(self):
        stand = ready(self)
        reminders = {
            "useDefault": False,
            "overrides": [{"method": "popup", "minutes": 30}],
        }
        status, _, event = self.insert(
            stand,
            self.body(reminders=reminders, attendees=[{"email": "bob@example.com"}]),
        )
        self.assertEqual(
            (status, event["reminders"], event["attendees"][0]["email"]),
            (200, reminders, "bob@example.com"),
        )
        for bad in (
            {"useDefault": False, "overrides": [{"method": "sms", "minutes": 5}]},
            {"useDefault": False, "overrides": [{"method": "popup", "minutes": 5}] * 6},
            "x",
        ):
            self.assertEqual(
                self.insert(stand, self.body(id="event0002", reminders=bad))[0], 400
            )
        self.assertEqual(
            self.insert(stand, self.body(id="event0003", attendees=[{"name": "x"}]))[0],
            400,
        )

    def test_a_patch_replaces_the_named_fields_clears_null_and_keeps_the_rest(self):
        stand = ready(self)
        self.insert(
            stand,
            self.body(
                description="Teeth",
                location="Main Street 1",
                attendees=[{"email": "bob@example.com"}],
                reminders={
                    "useDefault": False,
                    "overrides": [{"method": "popup", "minutes": 5}],
                },
            ),
        )
        status, _, event = stand.cal(
            "PATCH",
            f"calendars/{CAL}/events/event0001",
            {"summary": "Dentist 2", "description": None},
            JSON,
        )
        self.assertEqual((status, event["summary"]), (200, "Dentist 2"))
        self.assertNotIn("description", event)
        self.assertEqual(event["location"], "Main Street 1")
        self.assertEqual(event["attendees"][0]["email"], "bob@example.com")
        self.assertEqual(event["reminders"]["overrides"][0]["minutes"], 5)
        self.assertEqual(event["sequence"], 1)
        status, _, moved = stand.cal(
            "PATCH",
            f"calendars/{CAL}/events/event0001",
            {"start": {"dateTime": "2026-11-20T09:30:00Z"}},
            JSON,
        )
        self.assertEqual(
            (status, moved["start"]["dateTime"], moved["end"]["dateTime"]),
            (200, "2026-11-20T09:30:00Z", "2026-11-20T10:00:00Z"),
        )
        late = {"start": {"dateTime": "2026-11-20T11:00:00Z"}}
        self.assertEqual(
            stand.cal("PATCH", f"calendars/{CAL}/events/event0001", late, JSON)[2][
                "error"
            ]["errors"][0]["reason"],
            "timeRangeEmpty",
        )
        self.assertEqual(
            stand.cal(
                "PATCH", f"calendars/{CAL}/events/event0001", {"id": "other0001"}, JSON
            )[0],
            400,
        )
        self.assertEqual(
            stand.cal(
                "PATCH", f"calendars/{CAL}/events/nothing", {"summary": "x"}, JSON
            )[0],
            404,
        )
        self.assertEqual(
            stand.cal(
                "PATCH", f"calendars/{CAL}/events/event0001", {"colour": "red"}, JSON
            )[0],
            400,
        )

    def test_if_match_that_is_not_the_current_etag_is_412_on_both_writes(self):
        stand = ready(self)
        _, head, _ = self.insert(stand)
        stale = head["ETag"]
        stand.cal(
            "PATCH",
            f"calendars/{CAL}/events/event0001",
            {"summary": "other client"},
            JSON,
        )
        for method, body in (("PATCH", {"summary": "mine"}), ("DELETE", None)):
            status, _, err = stand.cal(
                method,
                f"calendars/{CAL}/events/event0001",
                body,
                {**JSON, "If-Match": stale},
            )
            self.assertEqual((status, reason(err)), (412, "conditionNotMet"), method)
        current = stand.cal("GET", f"calendars/{CAL}/events/event0001")[1]["ETag"]
        status, _, event = stand.cal(
            "PATCH",
            f"calendars/{CAL}/events/event0001",
            {"summary": "mine"},
            {**JSON, "If-Match": current},
        )
        self.assertEqual((status, event["summary"]), (200, "mine"))
        self.assertEqual(
            stand.cal(
                "DELETE",
                f"calendars/{CAL}/events/event0001",
                None,
                {"If-Match": event["etag"]},
            )[0],
            204,
        )

    def test_a_delete_leaves_a_tombstone_that_reads_200_and_cannot_be_written(self):
        stand = ready(self)
        self.insert(stand)
        status, _, raw = stand.cal("DELETE", f"calendars/{CAL}/events/event0001")
        self.assertEqual((status, raw), (204, None))
        status, _, event = stand.cal("GET", f"calendars/{CAL}/events/event0001")
        self.assertEqual(
            (status, event["status"], "summary" in event), (200, "cancelled", False)
        )
        for method, body in (("PATCH", {"summary": "x"}), ("DELETE", None)):
            status, _, err = stand.cal(
                method, f"calendars/{CAL}/events/event0001", body, JSON
            )
            self.assertEqual((status, reason(err)), (410, "deleted"), method)
        self.assertEqual(stand.cal("GET", f"calendars/{CAL}/events/nothing")[0], 404)
        self.assertEqual(stand.cal("DELETE", f"calendars/{CAL}/events/nothing")[0], 404)

    def test_a_query_name_the_call_does_not_know_is_a_400_and_a_known_one_is_accepted(
        self,
    ):
        stand = ready(self)
        self.assertEqual(
            stand.cal(
                "POST",
                f"calendars/{CAL}/events?sendUpdates=none&conferenceDataVersion=0",
                self.body(),
                JSON,
            )[0],
            200,
        )
        status, _, err = stand.cal(
            "POST",
            f"calendars/{CAL}/events?sendUpdate=none",
            self.body(id="event0002"),
            JSON,
        )
        self.assertEqual((status, reason(err)), (400, "invalid"))
        self.assertEqual(
            stand.cal("GET", f"calendars/{CAL}/events/event0001?singleEvents=true")[0],
            400,
        )


class TasksTests(unittest.TestCase):
    def setUp(self):
        self.stand = ready(self)
        self.lid = self.stand.g.add_list("My Tasks")

    def task(self, body=None, **over):
        v = {"title": "Water the cactus"}
        v.update(body or {})
        v.update(over)
        return self.stand.tasks("POST", f"lists/{self.lid}/tasks", v, JSON)

    def items(self, query=""):
        status, _, body = self.stand.tasks(
            "GET", f"lists/{self.lid}/tasks" + (f"?{query}" if query else "")
        )
        self.assertEqual(status, 200, body)
        return body["items"]

    def test_the_lists_can_be_made_renamed_read_and_deleted(self):
        stand = self.stand
        status, _, made = stand.tasks(
            "POST", "users/@me/lists", {"title": "Shopping"}, JSON
        )
        self.assertEqual(
            (status, made["title"], made["kind"]), (200, "Shopping", "tasks#taskList")
        )
        status, _, renamed = stand.tasks(
            "PATCH", f"users/@me/lists/{made['id']}", {"title": "Groceries"}, JSON
        )
        self.assertEqual((status, renamed["title"]), (200, "Groceries"))
        titles = [l["title"] for l in stand.tasks("GET", "users/@me/lists")[2]["items"]]
        self.assertEqual(titles, ["My Tasks", "Groceries"])
        self.assertIn("nextPageToken", stand.tasks("GET", "users/@me/lists?maxResults=1")[2])
        self.assertEqual(stand.tasks("DELETE", f"users/@me/lists/{made['id']}")[0], 204)
        self.assertEqual(stand.tasks("GET", f"users/@me/lists/{made['id']}")[0], 404)
        self.assertEqual(
            stand.tasks("POST", "users/@me/lists", {}, JSON)[2]["error"]["errors"][0][
                "reason"
            ],
            "required",
        )
        self.assertEqual(
            stand.tasks("POST", "users/@me/lists", {"title": "x", "colour": 1}, JSON)[
                0
            ],
            400,
        )
        self.assertEqual(
            stand.tasks("POST", "users/@me/lists", {"title": "x" * 1025}, JSON)[0], 400
        )

    def test_a_task_has_no_client_id_so_the_same_body_twice_is_two_tasks(self):
        first = self.task(id="event0001", title="Same")[2]
        second = self.task(id="event0001", title="Same")[2]
        self.assertNotEqual((first["id"], second["id"]), ("event0001", "event0001"))
        self.assertNotEqual(first["id"], second["id"])
        self.assertEqual([t["title"] for t in self.items()], ["Same", "Same"])
        self.assertEqual(
            (first["kind"], first["status"]), ("tasks#task", "needsAction")
        )
        self.assertNotIn("notes", first)
        self.assertNotIn("due", first)

    def test_due_keeps_the_date_part_of_the_timestamp_and_drops_the_time(self):
        for given in (
            "2026-11-24T10:30:00.000+01:00",
            "2026-11-24T23:30:00-08:00",
            "2026-11-24T00:00:00Z",
        ):
            self.assertEqual(
                self.task(due=given)[2]["due"], "2026-11-24T00:00:00.000Z", given
            )
        for bad in ("2026-11-24", "tomorrow", 5):
            status, _, err = self.task(due=bad)
            self.assertEqual((status, reason(err)), (400, "invalid"), bad)
        made = self.task(due="2026-11-24T00:00:00Z")[2]
        cleared = self.stand.tasks(
            "PATCH", f"lists/{self.lid}/tasks/{made['id']}", {"due": None}, JSON
        )[2]
        self.assertNotIn("due", cleared)

    def test_the_limits_and_the_names_of_a_task(self):
        self.assertEqual(self.task(title="x" * 1024)[0], 200)
        self.assertEqual(self.task(title="x" * 1025)[0], 400)
        self.assertEqual(self.task(notes="n" * 8192)[0], 200)
        self.assertEqual(self.task(notes="n" * 8193)[0], 400)
        for extra in (
            {"priority": "high"},
            {"tags": ["a"]},
            {"reminder": "x"},
            {"status": "notStarted"},
        ):
            self.assertEqual(self.task(extra)[0], 400, extra)
        self.assertEqual(
            self.stand.tasks(
                "POST",
                f"lists/{self.lid}/tasks?parent=x&previous=y",
                {"title": "t"},
                JSON,
            )[0],
            200,
        )
        self.assertEqual(
            self.stand.tasks(
                "POST", f"lists/{self.lid}/tasks?move=1", {"title": "t"}, JSON
            )[0],
            400,
        )
        self.assertEqual(
            self.stand.tasks("POST", "lists/nowhere/tasks", {"title": "t"}, JSON)[0],
            404,
        )

    def test_completing_sets_the_time_and_reopening_clears_it(self):
        made = self.task()[2]
        url = f"lists/{self.lid}/tasks/{made['id']}"
        done = self.stand.tasks("PATCH", url, {"status": "completed"}, JSON)[2]
        self.assertEqual(done["status"], "completed")
        self.assertEqual(done["completed"], rfc_of(self.stand.clock.t))
        self.assertNotIn("hidden", done, "completed through the API is not hidden")
        again = self.stand.tasks("PATCH", url, {"status": "needsAction"}, JSON)[2]
        self.assertEqual(
            (again["status"], "completed" in again), ("needsAction", False)
        )
        given = self.task(status="completed", completed="2026-11-19T08:00:00.000Z")[2]
        self.assertEqual(given["completed"], "2026-11-19T08:00:00.000Z")
        self.assertEqual(self.task(status="done")[0], 400)

    def test_a_task_completed_in_googles_own_app_is_hidden_until_asked_for(self):
        made = self.task()[2]
        self.stand.g.complete_task_first_party(self.lid, made["id"])
        self.assertEqual(self.items(), [])
        shown = self.items("showHidden=true")
        self.assertEqual(
            (len(shown), shown[0]["hidden"], shown[0]["status"]), (1, True, "completed")
        )
        self.assertEqual(self.items("showHidden=true&showCompleted=false"), [])
        api = self.task()[2]
        self.stand.tasks(
            "PATCH",
            f"lists/{self.lid}/tasks/{api['id']}",
            {"status": "completed"},
            JSON,
        )
        self.assertEqual(
            [t["id"] for t in self.items()],
            [api["id"]],
            "completed through the API stays listed",
        )

    def test_a_deleted_task_is_listed_only_with_showdeleted_and_cannot_be_written(self):
        made = self.task()[2]
        url = f"lists/{self.lid}/tasks/{made['id']}"
        self.assertEqual(self.stand.tasks("DELETE", url)[0], 204)
        self.assertEqual(self.items(), [])
        gone = self.items("showDeleted=true")
        self.assertEqual(
            (len(gone), gone[0]["deleted"], gone[0]["title"]),
            (1, True, "Water the cactus"),
        )
        status, _, one = self.stand.tasks("GET", url)
        self.assertEqual((status, one["deleted"]), (200, True))
        self.assertEqual(self.stand.tasks("PATCH", url, {"title": "x"}, JSON)[0], 404)
        self.assertEqual(self.stand.tasks("DELETE", url)[0], 404)
        self.stand.g.purge_deleted_tasks(self.lid)
        self.assertEqual(self.stand.tasks("GET", url)[0], 404)

    def test_updatedmin_is_inclusive_and_pages_follow_maxresults(self):
        t0 = self.stand.clock.t
        old = self.task(title="old")[2]["id"]
        self.stand.clock.t = t0 + 60
        new = self.task(title="new")[2]["id"]
        self.assertEqual(
            [t["id"] for t in self.items(f"updatedMin={z(t0 + 60)}")], [new]
        )
        self.assertEqual(
            [t["id"] for t in self.items(f"updatedMin={z(t0)}")], [old, new]
        )
        self.assertEqual(
            self.stand.tasks("GET", f"lists/{self.lid}/tasks?updatedMin=2026-11-20")[0],
            400,
        )
        for i in range(4):
            self.task(title=f"t{i}")
        seen, token = [], None
        while True:
            body = self.stand.tasks(
                "GET",
                f"lists/{self.lid}/tasks?maxResults=4"
                + (f"&pageToken={token}" if token else ""),
            )[2]
            seen.append(len(body["items"]))
            token = body.get("nextPageToken")
            if not token:
                break
        self.assertEqual(seen, [4, 2])
        self.assertEqual(
            self.stand.tasks("GET", f"lists/{self.lid}/tasks?showCompleted=maybe")[0],
            400,
        )

    def test_the_filters_the_stand_in_does_not_model_are_refused_and_an_empty_list_has_items(
        self,
    ):
        for name in (
            "dueMin",
            "dueMax",
            "completedMin",
            "completedMax",
            "showAssigned",
        ):
            self.assertEqual(
                self.stand.tasks("GET", f"lists/{self.lid}/tasks?{name}=x")[0],
                400,
                name,
            )
        empty = self.stand.tasks("GET", f"lists/{self.lid}/tasks")[2]
        self.assertEqual(empty["items"], [])

    def test_if_match_works_on_tasks_too(self):
        made = self.task()[2]
        url = f"lists/{self.lid}/tasks/{made['id']}"
        self.stand.tasks("PATCH", url, {"title": "other client"}, JSON)
        status, _, err = self.stand.tasks(
            "PATCH", url, {"title": "mine"}, {**JSON, "If-Match": made["etag"]}
        )
        self.assertEqual((status, reason(err)), (412, "conditionNotMet"))
        self.assertEqual(
            self.stand.tasks("DELETE", url, None, {"If-Match": made["etag"]})[0], 412
        )

    def test_a_read_only_grant_cannot_write(self):
        stand = self.stand
        stand.sign_in(
            {"scope": f"openid email {GA}tasks.readonly {GA}calendar.readonly"}
        )
        self.assertEqual(stand.tasks("GET", f"lists/{self.lid}/tasks")[0], 200)
        status, _, err = stand.tasks(
            "POST", f"lists/{self.lid}/tasks", {"title": "x"}, JSON
        )
        self.assertEqual((status, reason(err)), (403, "insufficientPermissions"))
        self.assertEqual(stand.events()[0], 200)
        self.assertEqual(
            stand.cal("POST", f"calendars/{CAL}/events", {"summary": "x"}, JSON)[0], 403
        )


def rfc_of(secs):
    return connfake.rfc(int(secs * 1000))


class FaultTests(unittest.TestCase):
    def test_every_scripted_status_has_googles_body_and_a_control_served_intact(self):
        expect = {
            "401": (401, "authError"), "403": (403, "forbidden"), "404": (404, "notFound"), "409": (409, "duplicate"),
            "410": (410, "deleted"), "412": (412, "conditionNotMet"), "413": (413, "requestEntityTooLarge"),
            "429": (429, "rateLimitExceeded"), "500": (500, "backendError"), "502": (502, "backendError"),
            "503": (503, "backendError"), "504": (504, "backendError"), "rate": (403, "rateLimitExceeded"),
            "userrate": (403, "userRateLimitExceeded"), "fullsync": (410, "fullSyncRequired"),
        }  # fmt: skip
        stand = ready(self)
        for name, (status, why) in expect.items():
            stand.fake.script(f"g-events={name}*1")
            got, head, body = stand.events()
            self.assertEqual((got, reason(body)), (status, why), name)
            self.assertEqual(body["error"]["code"], status)
            wait = head.get("Retry-After")
            self.assertEqual(wait, "5" if name in ("429", "503") else None, name)
            self.assertEqual(stand.events()[0], 200, f"{name}: the control")

    def test_a_status_script_hits_the_route_it_names_and_the_groups_it_belongs_to(self):
        stand = ready(self)
        stand.fake.script("g-create=500*1")
        self.assertEqual(stand.events()[0], 200, "another route is untouched")
        self.assertEqual(
            stand.cal("POST", f"calendars/{CAL}/events", {"summary": "x"}, JSON)[0], 500
        )
        stand.fake.script("g-api=503*1")
        self.assertEqual(stand.tasks("GET", "users/@me/lists")[0], 503)
        stand.fake.script("google=429*1")
        self.assertEqual(stand.cal("GET", "users/me/calendarList")[0], 429)
        stand.fake.script("api=500*1")
        self.assertEqual(stand.events()[0], 200, "`api` is Microsoft's")
        self.assertEqual(stand.graph("GET", "calendars", bearer=stand.bearer())[0], 500)

    def test_a_token_route_fails_with_googles_oauth_error_bodies(self):
        stand = GStand(self)
        first = stand.sign_in()
        cases = {
            "invalid_grant": (
                400,
                "invalid_grant",
                "Token has been expired or revoked.",
            ),
            "invalid_client": (
                401,
                "invalid_client",
                "The OAuth client was not found.",
            ),
            "consent": (400, "invalid_grant", "Bad Request"),
            "admin": (400, "admin_policy_enforced", None),
            "500": (500, "internal_failure", None),
            "429": (429, "rate_limit_exceeded", None),
        }
        for name, (status, error, text) in cases.items():
            stand.fake.script(f"g-refresh={name}*1")
            got, body = stand.grefresh(first["refresh_token"])
            self.assertEqual((got, body["error"]), (status, error), name)
            if text:
                self.assertEqual(body["error_description"], text)
            self.assertEqual(
                stand.grefresh(first["refresh_token"])[0], 200, f"{name}: the control"
            )
        stand.fake.script("g-redeem=invalid_grant*1")
        self.assertEqual(stand.gredeem()[0], 400)
        self.assertEqual(stand.gredeem()[0], 200)
        stand.fake.script("g-token=500*2")
        self.assertEqual(stand.grefresh(first["refresh_token"])[0], 500)
        self.assertEqual(
            stand.grevoke(first["refresh_token"])[0], 500, "`g-token` is all three"
        )
        self.assertEqual(stand.grevoke(first["refresh_token"])[0], 200)

    def test_a_revoke_can_be_made_to_fail(self):
        stand = ready(self)
        stand.fake.script("g-revoke=500*1")
        self.assertEqual(stand.grevoke(stand.tokens["refresh_token"])[0], 500)
        self.assertEqual(
            stand.grefresh(stand.tokens["refresh_token"])[0],
            200,
            "a failed revoke ended nothing",
        )
        self.assertEqual(stand.grevoke(stand.tokens["refresh_token"])[0], 200)

    def test_oversized_garbage_and_redirect_answers(self):
        stand = ready(self)
        stand.g.add_event(CAL, "A", DAY, DAY + 600, id="event0001")
        stand.fake.script("g-events=oversized*1")
        status, _, raw = stand.cal("GET", f"calendars/{CAL}/events")
        self.assertEqual(status, 200)
        self.assertGreater(len(json.dumps(raw)), connfake.BODY_MAX)
        self.assertIn("event0001", [e["id"] for e in raw["items"]])
        stand.fake.script("g-calendar=oversized*1")
        status, _, raw = stand.cal("GET", f"users/me/calendarList/{CAL}")
        self.assertGreater(len(json.dumps(raw)), connfake.BODY_MAX)
        stand.fake.script("g-events=garbage*1")
        status, head, raw = stand.cal("GET", f"calendars/{CAL}/events")
        self.assertEqual(
            (status, head["Content-Type"].split(";")[0]), (200, "text/html")
        )
        stand.fake.script("g-events=redirect*1")
        status, head, _ = stand.cal("GET", f"calendars/{CAL}/events")
        self.assertEqual(
            (status, head["Location"].startswith("https://accounts.google.com/")),
            (302, True),
        )
        stand.fake.script("g-refresh=oversized*1")
        status, body = stand.grefresh(stand.tokens["refresh_token"])
        self.assertEqual(status, 200)
        self.assertGreater(len(json.dumps(body)), connfake.BODY_MAX)

    def test_a_cut_answer_stops_half_way_and_a_lost_one_was_carried_out(self):
        stand = ready(self)
        stand.fake.script("g-events=cut*1")
        status, _, raw = stand.cal("GET", f"calendars/{CAL}/events")
        self.assertEqual(status, 200)
        self.assertIsInstance(raw, (bytes, str))
        self.assertEqual(stand.events()[0], 200)
        stand.fake.script("g-create=lost*1")
        body = {
            "id": "event0001",
            "summary": "Lost",
            "start": {"dateTime": "2026-11-20T09:00:00Z"},
            "end": {"dateTime": "2026-11-20T10:00:00Z"},
        }
        self.assertEqual(
            stand.cal("POST", f"calendars/{CAL}/events", body, JSON)[0], None
        )
        self.assertEqual(
            stand.cal("GET", f"calendars/{CAL}/events/event0001")[2]["summary"],
            "Lost",
            "the server applied it",
        )
        self.assertEqual(
            stand.cal("POST", f"calendars/{CAL}/events", body, JSON)[0],
            409,
            "the retry finds the id",
        )

    def test_a_failed_connection_carried_nothing_out(self):
        stand = ready(self)
        stand.fake.script("g-create=fail*1")
        body = {
            "id": "event0001",
            "summary": "Never",
            "start": {"dateTime": "2026-11-20T09:00:00Z"},
            "end": {"dateTime": "2026-11-20T10:00:00Z"},
        }
        self.assertEqual(
            stand.cal("POST", f"calendars/{CAL}/events", body, JSON)[0], None
        )
        self.assertEqual(stand.cal("GET", f"calendars/{CAL}/events/event0001")[0], 404)
        self.assertEqual(
            stand.cal("POST", f"calendars/{CAL}/events", body, JSON)[0], 200
        )

    def test_the_request_header_and_the_control_file_script_a_failure(self):
        ctl = Path(self.id() + ".ctl")
        self.addCleanup(lambda: ctl.exists() and ctl.unlink())
        ctl.write_text("")
        stand = ready(self, "--conn-control", str(ctl))
        self.assertEqual(
            stand.cal("GET", "users/me/calendarList", None, {"X-Fake-Conn": "503"})[0],
            503,
        )
        ctl.write_text("g-calendars=429  # for as long as the line is there\n")
        self.assertEqual(
            [stand.cal("GET", "users/me/calendarList")[0] for _ in range(2)], [429, 429]
        )
        self.assertEqual(stand.events()[0], 200)
        ctl.write_text("")
        self.assertEqual(stand.cal("GET", "users/me/calendarList")[0], 200)

    def test_a_count_orders_a_script_and_ok_lets_a_request_through(self):
        stand = ready(self)
        for rule in ("g-events=ok*1", "g-events=500*1", "g-events=404*1"):
            stand.fake.script(rule)
        self.assertEqual([stand.events()[0] for _ in range(4)], [200, 500, 404, 200])

    def test_a_name_that_only_googles_errors_have_is_not_a_rule_for_microsofts_routes(
        self,
    ):
        stand = GStand(self)
        for target in ("calendars", "api", "token", "view"):
            with self.assertRaises(ValueError, msg=target):
                stand.fake.script(f"{target}=rate")
        ms = stand.bearer()
        stand.fake.script("g-events=rate")
        stand.fake.script("any=fullsync*1")
        status, _, body = stand.graph("GET", "calendars", bearer=ms)
        self.assertEqual(
            status, 500, "a name that is not Microsoft's meets the generic error"
        )
        stand.fake.clear_script()
        with self.assertRaises(ValueError):
            stand.fake.script("g-events=nonsense")
        with self.assertRaises(ValueError):
            stand.fake.script("g-nothing=500")

    def test_a_409_can_be_scripted_for_microsoft_too(self):
        stand = GStand(self)
        stand.fake.script("calendars=409*1")
        status, _, body = stand.graph("GET", "calendars", bearer=stand.bearer())
        self.assertEqual((status, body["error"]["code"]), (409, "ErrorItemExists"))


class LogTests(unittest.TestCase):
    def test_the_log_names_routes_and_form_fields_and_never_a_secret(self):
        stand = GStand(self, "--g-secret", "s3cret-value")
        code = stand.gcode()
        status, tokens = stand.gtoken(
            grant_type="authorization_code",
            code=code,
            redirect_uri=REDIRECT,
            code_verifier=VERIFIER,
            client_secret="s3cret-value",
        )
        self.assertEqual(status, 200, tokens)
        stand.bearer_g = {"Authorization": "Bearer " + tokens["access_token"]}
        stand.fake.google.add_calendar(CAL, "Cal")
        stand.cal(
            "POST",
            f"calendars/{CAL}/events",
            {
                "id": "event0001",
                "summary": "A private subject",
                "start": {"dateTime": "2026-11-20T09:00:00Z"},
                "end": {"dateTime": "2026-11-20T10:00:00Z"},
            },
            JSON,
        )
        stand.events()
        stand.tasks("GET", "users/@me/lists")
        stand.grefresh(tokens["refresh_token"], client_secret="s3cret-value")
        stand.grevoke(tokens["refresh_token"])
        log = stand.record.read_text()
        for secret in (
            code,
            VERIFIER,
            STATE,
            tokens["access_token"],
            tokens["refresh_token"],
            tokens["id_token"],
            "s3cret-value",
            "A private subject",
            "ada@example.com",
        ):
            self.assertNotIn(secret, log)
        entries = [json.loads(l) for l in log.splitlines()]
        routes = [e["route"] for e in entries]
        for route in (
            "g-authorize",
            "g-redeem",
            "g-create",
            "g-events",
            "g-lists",
            "g-refresh",
            "g-revoke",
        ):
            self.assertIn(route, routes)
        redeem = [e for e in entries if e["route"] == "g-redeem"][0]
        self.assertEqual(
            redeem["form"],
            [
                "client_id",
                "client_secret",
                "code",
                "code_verifier",
                "grant_type",
                "redirect_uri",
            ],
        )
        self.assertEqual(
            (redeem["host"], redeem["status"], redeem["bearer"]), ("oauth", 200, False)
        )
        create = [e for e in entries if e["route"] == "g-create"][0]
        self.assertEqual(
            (create["host"], create["status"], create["bearer"], "form" in create),
            ("calendar", 200, True, False),
        )
        self.assertEqual(
            [e for e in entries if e["route"] == "g-lists"][0]["host"], "tasks"
        )
        auth = [e for e in entries if e["route"] == "g-authorize"][0]
        self.assertEqual(
            (auth["host"], "state" in auth["params"], "access_type" in auth["params"]),
            ("browser", True, True),
        )

    def test_the_log_shows_a_fault_and_a_lost_answer(self):
        stand = ready(
            self,
            "--conn-fault",
            "g-calendars=lost*1",
            "--conn-fault",
            "g-calendars=429*1",
        )
        stand.cal("GET", "users/me/calendarList")
        stand.cal("GET", "users/me/calendarList")
        entries = [
            json.loads(l)
            for l in stand.record.read_text().splitlines()
            if '"g-calendars"' in l
        ]
        self.assertEqual(
            [(e["status"], e["fault"]) for e in entries], [(0, "lost"), (429, "429")]
        )


class SeedTests(unittest.TestCase):
    def test_a_seeded_account_holds_a_calendar_with_two_events_a_reader_calendar_and_a_task(
        self,
    ):
        stand = GStand(self, seed=True)
        stand.sign_in()
        items = stand.cal("GET", "users/me/calendarList")[2]["items"]
        self.assertEqual(
            [(c["id"], c["accessRole"]) for c in items],
            [
                ("ada@example.com", "owner"),
                ("en.usa#holiday@group.v.calendar.google.com", "reader"),
            ],
        )
        events = stand.events("primary", "singleEvents=true&orderBy=startTime")[2][
            "items"
        ]
        self.assertEqual([e["summary"] for e in events], ["Dentist", "Team lunch"])
        lists = stand.tasks("GET", "users/@me/lists")[2]["items"]
        self.assertEqual([l["title"] for l in lists], ["My Tasks"])
        self.assertEqual(
            [
                t["title"]
                for t in stand.tasks("GET", f"lists/{lists[0]['id']}/tasks")[2]["items"]
            ],
            ["Water the cactus"],
        )

    def test_the_seed_is_off_with_the_empty_seed_and_microsofts_part_is_untouched(self):
        stand = GStand(self)
        stand.sign_in()
        self.assertEqual(stand.cal("GET", "users/me/calendarList")[2]["items"], [])
        seeded = GStand(self, seed=True)
        ms = seeded.bearer()
        self.assertEqual(
            [
                c["name"]
                for c in seeded.graph("GET", "calendars", bearer=ms)[2]["value"]
            ],
            ["Calendar", "Birthdays"],
        )


class MutantTests(unittest.TestCase):
    """The tests above are only worth what they catch: each takes a check out of the stand-in and demands that the test for it fails."""

    def fails_with(self, case, name, patched):
        suite = unittest.TestLoader().loadTestsFromName(name, case)
        control = unittest.TestResult()
        suite.run(control)
        self.assertTrue(
            control.wasSuccessful(),
            f"the stand-in as it is passes {name}: {control.failures + control.errors}",
        )
        with patched:
            broken = unittest.TestResult()
            unittest.TestLoader().loadTestsFromName(name, case).run(broken)
        self.assertFalse(
            broken.wasSuccessful(),
            f"a stand-in with the check taken out must fail {name}",
        )

    def test_a_stand_in_that_skips_the_pkce_check_is_caught(self):
        self.fails_with(
            SignInTests, "test_a_wrong_verifier_is_invalid_grant",
            mock.patch.object(connfake.GoogleSide, "check_pkce", staticmethod(lambda verifier, challenge: True)),
        )  # fmt: skip

    def test_a_stand_in_that_ignores_if_match_is_caught(self):
        self.fails_with(
            EventWriteTests, "test_if_match_that_is_not_the_current_etag_is_412_on_both_writes",
            mock.patch.object(connfake.GoogleSide, "precondition", lambda self, c, current: None),
        )  # fmt: skip

    def test_a_stand_in_whose_revoke_ends_nothing_is_caught(self):
        orig = connfake.GoogleSide.revoke_endpoint

        def forgets(self, method, headers, body):
            out = orig(self, method, headers, body)
            for grant in self.grants.values():
                grant["dead"] = False
            return out

        self.fails_with(
            RevokeTests, "test_revoking_the_refresh_token_ends_the_grant_with_an_empty_200",
            mock.patch.object(connfake.GoogleSide, "revoke_endpoint", forgets),
        )  # fmt: skip

    def test_a_stand_in_that_rotates_when_it_should_not_is_caught(self):
        orig = connfake.GoogleSide.do_refresh

        def rotates(self, form):
            self.rotation = "strict"
            return orig(self, form)

        self.fails_with(
            SignInTests, "test_a_refresh_answers_an_access_token_and_never_a_new_refresh_token",
            mock.patch.object(connfake.GoogleSide, "do_refresh", rotates),
        )  # fmt: skip


if __name__ == "__main__":
    unittest.main()
