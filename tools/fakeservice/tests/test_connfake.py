# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/fakeservice/connfake.py, Microsoft's sign-in and Graph.

The stand-in is started for real through `fakeservice.make_server` on 127.0.0.1 (port 0, no TLS: the test CA is `make_ca.sh`'s and
needs `openssl`), with the browser's plain-http port beside it. Every scripted failure has a control served intact, and
`test_a_stand_in_that_skips_the_pkce_check_is_caught` runs a test against a stand-in with a check taken out and demands that it fails.
The forwarding page's script runs under `node` when there is one (skipped without).

python3 -I -m unittest discover -s tools/fakeservice/tests -p 'test_*.py'
"""

import http.client
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest import mock
from urllib.parse import parse_qs, quote, urlencode, urlsplit

HERE = Path(os.path.abspath(__file__)).parent
sys.path.insert(0, str(HERE.parent))

import connfake  # noqa: E402
import fakeservice  # noqa: E402

VERIFIER = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"
REDIRECT = "http://192.168.1.5:8081/connect/"
SCOPE = "openid profile offline_access Calendars.ReadWrite"
STATE = "abcdefghijklmnopqrstuv.nota-1a2b.local"
JSON = {"Content-Type": "application/json"}
WINDOW = "startDateTime=2026-11-01T00:00:00Z&endDateTime=2026-12-31T00:00:00Z"
DAY = 1_795_000_000 - 1_795_000_000 % 86400  # a day in 2026


class Stand:
    """The stand-in on free ports: `tls_port` (here plain) and the browser's `http_port`."""

    def __init__(self, test, *extra, seed=False):
        patch = mock.patch.object(fakeservice, "log", lambda *a, **k: None)
        patch.start()
        test.addCleanup(patch.stop)
        self.dir = Path(tempfile.mkdtemp())
        test.addCleanup(shutil.rmtree, self.dir, True)
        self.record = self.dir / "connfake.jsonl"
        self.server = fakeservice.make_server(
            [
                "--listen", "127.0.0.1",
                "--port", "0",
                "--no-tls",
                "--outlet-record", str(self.dir / "outlet.jsonl"),
                "--conn-record", str(self.record),
                "--conn-seed", "default" if seed else "empty",
                *extra,
            ]
        )  # fmt: skip
        self.fake = self.server.conn
        self.port = self.server.server_address[1]
        self.browser = connfake.browser_server(self.fake, "127.0.0.1", 0)
        self.http_port = self.browser.server_address[1]
        self.threads = [
            threading.Thread(target=s.serve_forever, args=(0.01,), daemon=True)
            for s in (self.server, self.browser)
        ]
        for t in self.threads:
            t.start()
        test.addCleanup(self.close)

    def close(self):
        for s in (self.server, self.browser):
            s.shutdown()
            s.server_close()

    def ask(self, method, path, body=None, headers=None, port=None):
        """`(status, headers, body bytes)`; a connection that gives no answer is `(None, {}, b"")`."""
        conn = http.client.HTTPConnection("127.0.0.1", port or self.port, timeout=5)
        try:
            conn.request(method, path, body=body, headers=headers or {})
            res = conn.getresponse()
            return res.status, dict(res.getheaders()), res.read()
        except (http.client.RemoteDisconnected, ConnectionError):
            return None, {}, b""
        except http.client.IncompleteRead as cut:
            return res.status, dict(res.getheaders()), cut.partial
        finally:
            conn.close()

    # -- sign-in --------------------------------------------------------------------------------------------------------

    def authorize(self, decision="allow", state=STATE, scope=SCOPE, **over):
        q = {
            "client_id": "client-1",
            "response_type": "code",
            "redirect_uri": REDIRECT,
            "scope": scope,
            "state": state,
            "code_challenge": connfake.sha256_challenge(VERIFIER),
            "code_challenge_method": "S256",
            "response_mode": "query",
            "decision": decision,
        }
        q.update(over)
        q = {k: v for k, v in q.items() if v is not None}
        return self.ask(
            "GET",
            "/common/oauth2/v2.0/authorize?" + urlencode(q, quote_via=quote),
            port=self.http_port,
        )

    def code(self):
        status, head, _ = self.authorize()
        assert status == 302, status
        return parse_qs(urlsplit(head["Location"]).query)["code"][0]

    def token(self, **form):
        form.setdefault("client_id", "client-1")
        status, head, body = self.ask(
            "POST",
            "/common/oauth2/v2.0/token",
            urlencode(form),
            {"Content-Type": "application/x-www-form-urlencoded"},
        )
        return status, (json.loads(body) if body else None)

    def redeem(self, **over):
        form = {
            "grant_type": "authorization_code",
            "code": self.code(),
            "redirect_uri": REDIRECT,
            "code_verifier": VERIFIER,
        }
        form.update(over)
        return self.token(**form)

    def bearer(self):
        status, body = self.redeem()
        assert status == 200, body
        return {"Authorization": "Bearer " + body["access_token"]}

    # -- Graph ----------------------------------------------------------------------------------------------------------

    def graph(self, method, path, body=None, headers=None, bearer=None):
        h = dict(self.auth if bearer is None else bearer)
        h.update(headers or {})
        data = json.dumps(body) if isinstance(body, (dict, list)) else body
        status, head, raw = self.ask(method, "/v1.0/me/" + path, data, h)
        try:
            return status, head, json.loads(raw)
        except ValueError:  # no body, or one that was cut
            return status, head, raw

    def signed_in(self):
        self.auth = self.bearer()
        return self

    def calendar_id(self):
        return self.graph("GET", "calendars")[2]["value"][0]["id"]


def decode_claims(id_token):
    part = id_token.split(".")[1]
    return json.loads(connfake.base64.urlsafe_b64decode(part + "=" * (-len(part) % 4)))


class SignInTests(unittest.TestCase):
    def test_the_code_flow_gives_tokens_and_the_account(self):
        stand = Stand(self)
        status, head, _ = stand.authorize()
        self.assertEqual(status, 302)
        location = urlsplit(head["Location"])
        self.assertEqual(
            f"{location.scheme}://{location.netloc}{location.path}", REDIRECT
        )
        query = parse_qs(location.query)
        self.assertEqual(query["state"], [STATE])
        status, body = stand.token(
            grant_type="authorization_code",
            code=query["code"][0],
            redirect_uri=REDIRECT,
            code_verifier=VERIFIER,
        )
        self.assertEqual(status, 200, body)
        self.assertEqual(body["token_type"], "Bearer")
        self.assertIn("refresh_token", body)
        self.assertEqual(
            decode_claims(body["id_token"])["preferred_username"], "ada@example.com"
        )

    def test_the_sign_in_page_is_served_without_a_click_when_asked_to_and_shows_the_scopes_otherwise(
        self,
    ):
        stand = Stand(self)
        status, _, page = stand.authorize(decision=None)
        self.assertEqual(status, 200)
        self.assertIn(b"Calendars.ReadWrite", page)
        self.assertIn(b"decision=allow", page)
        stand.fake.auto = "allow"
        self.assertEqual(stand.authorize(decision=None)[0], 302)

    def test_a_wrong_verifier_is_invalid_grant(self):
        stand = Stand(self)
        status, body = stand.redeem(code_verifier="x" * 43)
        self.assertEqual((status, body["error"]), (400, "invalid_grant"))
        self.assertIn("AADSTS50148", body["error_description"])
        self.assertEqual(
            stand.redeem()[0], 200, "the control: the right verifier is accepted"
        )

    def test_a_code_is_good_once_and_only_for_its_redirect(self):
        stand = Stand(self)
        code = stand.code()
        form = {
            "grant_type": "authorization_code",
            "redirect_uri": REDIRECT,
            "code_verifier": VERIFIER,
        }
        self.assertEqual(stand.token(code=code, **form)[0], 200)
        self.assertEqual(stand.token(code=code, **form)[1]["error"], "invalid_grant")
        status, body = stand.token(
            code=stand.code(), **{**form, "redirect_uri": "http://other/connect/"}
        )
        self.assertEqual((status, body["error"]), (400, "invalid_grant"))
        self.assertEqual(stand.token(code="nonsense", **form)[0], 400)

    def test_a_public_client_refuses_a_secret_and_a_confidential_one_demands_it(self):
        public = Stand(self)
        self.assertEqual(public.redeem(client_secret="s")[1]["error"], "invalid_client")
        self.assertEqual(public.redeem()[0], 200, "the control: no secret")
        secret = Stand(self, "--ms-secret", "shh")
        self.assertEqual(secret.redeem()[1]["error"], "invalid_client")
        self.assertEqual(secret.redeem(client_secret="shh")[0], 200)

    def test_a_refresh_rotates_the_refresh_token(self):
        stand = Stand(self)
        _, first = stand.redeem()
        status, second = stand.token(
            grant_type="refresh_token", refresh_token=first["refresh_token"]
        )
        self.assertEqual(status, 200)
        self.assertNotEqual(second["refresh_token"], first["refresh_token"])
        self.assertNotEqual(second["access_token"], first["access_token"])
        status, body = stand.token(
            grant_type="refresh_token", refresh_token=first["refresh_token"]
        )
        self.assertEqual(
            (status, body["error"]), (400, "invalid_grant"), "the old one is dead"
        )
        self.assertEqual(
            stand.token(
                grant_type="refresh_token", refresh_token=second["refresh_token"]
            )[0],
            200,
        )

    def test_the_other_rotations(self):
        lenient = Stand(self, "--ms-rotation", "lenient")
        _, first = lenient.redeem()
        lenient.token(grant_type="refresh_token", refresh_token=first["refresh_token"])
        self.assertEqual(
            lenient.token(
                grant_type="refresh_token", refresh_token=first["refresh_token"]
            )[0],
            200,
        )
        absent = Stand(self, "--ms-rotation", "absent")
        _, first = absent.redeem()
        status, body = absent.token(
            grant_type="refresh_token", refresh_token=first["refresh_token"]
        )
        self.assertEqual(status, 200)
        self.assertNotIn("refresh_token", body)

    def test_a_refresh_may_ask_for_less_but_not_more(self):
        stand = Stand(self)
        _, first = stand.redeem()
        less = stand.token(
            grant_type="refresh_token",
            refresh_token=first["refresh_token"],
            scope="Calendars.ReadWrite",
        )
        self.assertEqual(less[0], 200)
        more = stand.token(
            grant_type="refresh_token",
            refresh_token=less[1]["refresh_token"],
            scope="Mail.Read",
        )
        self.assertEqual(more[1]["error"], "invalid_scope")

    def test_a_revoked_grant_is_invalid_grant(self):
        stand = Stand(self)
        _, first = stand.redeem()
        stand.fake.revoke_grants()
        body = stand.token(
            grant_type="refresh_token", refresh_token=first["refresh_token"]
        )[1]
        self.assertEqual(body["error"], "invalid_grant")
        self.assertIn("AADSTS50173", body["error_description"])
        stand.fake.restore_grants()
        self.assertEqual(
            stand.token(
                grant_type="refresh_token", refresh_token=first["refresh_token"]
            )[0],
            200,
        )

    def test_the_control_file_revokes_the_grant_while_the_line_is_there(self):
        control = Path(tempfile.mkdtemp()) / "control"
        self.addCleanup(shutil.rmtree, control.parent, True)
        stand = Stand(self, "--conn-control", str(control))
        _, first = stand.redeem()
        control.write_text("# the user revokes it\nrevoke-grants\n")
        self.assertEqual(
            stand.token(
                grant_type="refresh_token", refresh_token=first["refresh_token"]
            )[1]["error"],
            "invalid_grant",
        )
        control.write_text("")
        self.assertEqual(
            stand.token(
                grant_type="refresh_token", refresh_token=first["refresh_token"]
            )[0],
            200,
        )

    def test_the_request_has_to_be_a_valid_code_flow(self):
        stand = Stand(self)
        for what, over in (
            ("no PKCE", {"code_challenge": None, "code_challenge_method": None}),
            ("plain PKCE", {"code_challenge_method": "plain"}),
            ("a token response type", {"response_type": "token"}),
            ("a fragment", {"response_mode": "fragment"}),
            ("no client", {"client_id": ""}),
            ("no redirect", {"redirect_uri": "javascript:alert(1)"}),
        ):
            status, head, body = stand.authorize(**over)
            self.assertEqual(status, 400, what)
            self.assertNotIn("Location", head, what)
        self.assertEqual(stand.authorize()[0], 302, "the control")

    def test_only_the_registered_client_and_redirect_are_served(self):
        stand = Stand(self, "--ms-client", "mine", "--ms-redirect", REDIRECT)
        self.assertEqual(stand.authorize(client_id="client-1")[0], 400)
        self.assertEqual(
            stand.authorize(client_id="mine", redirect_uri="http://evil/connect/")[0],
            400,
        )
        self.assertEqual(stand.authorize(client_id="mine")[0], 302)

    def test_a_scope_beyond_calendar_and_tasks_is_refused_at_the_redirect(self):
        stand = Stand(self)
        status, head, _ = stand.authorize(scope="openid offline_access Mail.Read")
        self.assertEqual(status, 302)
        query = parse_qs(urlsplit(head["Location"]).query)
        self.assertEqual(query["error"], ["invalid_scope"])
        self.assertEqual(query["state"], [STATE])
        self.assertNotIn("code", query)

    def test_a_decision_other_than_allow_comes_back_as_an_error_with_the_state(self):
        stand = Stand(self)
        for decision, error, aadsts in (
            ("deny", "access_denied", "AADSTS65004"),
            ("admin", "access_denied", "AADSTS90094"),
            ("login", "login_required", "AADSTS50058"),
        ):
            status, head, _ = stand.authorize(decision=decision)
            query = parse_qs(urlsplit(head["Location"]).query)
            self.assertEqual(
                (status, query["error"], query["state"]),
                (302, [error], [STATE]),
                decision,
            )
            self.assertIn(aadsts, query["error_description"][0])
            self.assertNotIn("code", query)

    def test_the_browser_port_serves_the_two_pages_and_nothing_else(self):
        stand = Stand(self, seed=True)
        for path in (
            "/common/oauth2/v2.0/token",
            "/v1.0/me/calendars",
            "/",
            "/v1/models",
        ):
            self.assertEqual(stand.ask("GET", path, port=stand.http_port)[0], 404, path)
        self.assertEqual(
            stand.ask("POST", "/common/oauth2/v2.0/token", "", port=stand.http_port)[0],
            404,
        )
        self.assertEqual(stand.ask("GET", "/connect/", port=stand.http_port)[0], 200)
        self.assertEqual(
            stand.ask(
                "GET", "/common/oauth2/v2.0/authorize?client_id=x", port=stand.http_port
            )[0],
            400,
        )

    def test_the_transcription_paths_are_still_served_beside_it(self):
        stand = Stand(self)
        self.assertEqual(
            stand.ask("GET", "/v1/models", headers={"Authorization": "Bearer k"})[0],
            200,
        )


class ForwardingTests(unittest.TestCase):
    ACCEPTED = (
        "nota.local",
        "nota-1a2b.local",
        "a.local",
        "x" * 57 + ".local",
        "10.0.0.7",
        "172.16.0.1",
        "172.31.255.254",
        "192.168.50.23",
    )
    REFUSED = (
        "",
        "x" * 58 + ".local",
        "-a.local",
        "a-.local",
        "A.local",
        "a_b.local",
        "a.b.local",
        "a.local:80",
        "user@a.local",
        "a.local/x",
        "evil.example",
        "8.8.8.8",
        "172.15.0.1",
        "172.32.0.1",
        "192.169.0.1",
        "169.254.1.1",
        "127.0.0.1",
        "010.0.0.1",
        "10.0.0.256",
        "10.0.0.1.1",
        "10.0.0.1:8080",
        "[::1]",
        "javascript:alert(1)",
        "//evil.example",
        "a.local\\@evil.example",
    )

    def test_the_address_rule(self):
        for address in self.ACCEPTED:
            self.assertEqual(
                connfake.forward_address("abcdefghijklmnopqrstuv." + address),
                address,
                address,
            )
        for address in self.REFUSED:
            self.assertIsNone(
                connfake.forward_address("abcdefghijklmnopqrstuv." + address),
                repr(address),
            )
        self.assertIsNone(connfake.forward_address("nodot"))
        self.assertIsNone(connfake.forward_address(None))

    def page(self):
        stand = Stand(self)
        status, head, body = stand.ask("GET", "/connect/", port=stand.http_port)
        return status, head, body.decode()

    def test_the_page_is_static_and_keeps_nothing(self):
        status, head, page = self.page()
        self.assertEqual(status, 200)
        self.assertEqual(head["Referrer-Policy"], "no-referrer")
        self.assertEqual(head["Cache-Control"], "no-store")
        self.assertTrue(head["Content-Type"].startswith("text/html"))
        for word in ("localStorage", "sessionStorage", "document.cookie", "indexedDB", "fetch(", "XMLHttpRequest", "sendBeacon",
                     "<link", "<img", "src=", "href=", "@import", "favicon"):  # fmt: skip
            self.assertNotIn(word, page, word)
        self.assertEqual(page.count("<script"), 1)
        self.assertIn("location.replace", page)

    def test_the_page_is_also_served_on_the_tls_port(self):
        stand = Stand(self)
        self.assertEqual(stand.ask("GET", "/connect/")[0], 200)

    def run_script(self, search):
        """What the page's script does with an address query: the `location.replace` argument, or None (it refused)."""
        script = re.search(r"<script>\n(.*)</script>", self.page()[2], re.S).group(1)
        code = (
            "const out = {replaced: null, shown: false};\n"
            f"const location = {{search: {json.dumps(search)}, replace(u) {{ out.replaced = u; }}}};\n"
            "const document = {getElementById() { return {set hidden(v) { out.shown = !v; }}; }};\n"
            + script
            + "\nconsole.log(JSON.stringify(out));"
        )
        done = subprocess.run(
            ["node", "-e", code], capture_output=True, text=True, timeout=20, check=True
        )
        return json.loads(done.stdout)

    @unittest.skipUnless(shutil.which("node"), "needs node to run the page's script")
    def test_the_script_sends_the_query_on_unchanged_to_an_accepted_address_and_no_other(
        self,
    ):
        for address in self.ACCEPTED:
            query = f"?code=abc&state=abcdefghijklmnopqrstuv.{address}&session_state=1"
            done = self.run_script(query)
            self.assertEqual(
                done["replaced"], f"http://{address}/connect/back{query}", address
            )
        for address in self.REFUSED:
            done = self.run_script(f"?code=abc&state=abcdefghijklmnopqrstuv.{address}")
            self.assertIsNone(done["replaced"], repr(address))
            self.assertTrue(done["shown"], address)
        done = self.run_script(
            "?error=access_denied&state=abcdefghijklmnopqrstuv.nota.local"
        )
        self.assertEqual(
            done["replaced"],
            "http://nota.local/connect/back?error=access_denied&state=abcdefghijklmnopqrstuv.nota.local",
        )
        self.assertIsNone(self.run_script("?code=abc")["replaced"], "no state")


class GraphTests(unittest.TestCase):
    def test_a_request_needs_a_valid_bearer(self):
        stand = Stand(self, seed=True).signed_in()
        self.assertEqual(stand.graph("GET", "calendars")[0], 200)
        for what, bearer in (
            ("none", {}),
            ("unknown", {"Authorization": "Bearer nope"}),
            ("basic", {"Authorization": "Basic eDp5"}),
        ):
            status, _, body = stand.graph("GET", "calendars", bearer=bearer)
            self.assertEqual(
                (status, body["error"]["code"]),
                (401, "InvalidAuthenticationToken"),
                what,
            )

    def test_an_expired_access_token_is_401_until_the_next_refresh(self):
        stand = Stand(self, seed=True)
        _, tokens = stand.redeem()
        auth = {"Authorization": "Bearer " + tokens["access_token"]}
        stand.fake.expire_access()
        self.assertEqual(stand.graph("GET", "calendars", bearer=auth)[0], 401)
        _, fresh = stand.token(
            grant_type="refresh_token", refresh_token=tokens["refresh_token"]
        )
        self.assertEqual(
            stand.graph(
                "GET",
                "calendars",
                bearer={"Authorization": "Bearer " + fresh["access_token"]},
            )[0],
            200,
        )

    def test_an_access_token_that_serves_n_requests(self):
        stand = Stand(self, seed=True)
        stand.fake.set_access_requests(2)
        stand.signed_in()
        self.assertEqual(
            [stand.graph("GET", "calendars")[0] for _ in range(3)], [200, 200, 401]
        )

    def test_calendars_are_listed_with_can_edit_and_paged(self):
        stand = Stand(self, seed=True).signed_in()
        value = stand.graph("GET", "calendars")[2]["value"]
        self.assertEqual(
            [(c["name"], c["canEdit"], c["isDefaultCalendar"]) for c in value],
            [("Calendar", True, True), ("Birthdays", False, False)],
        )
        stand.fake.page = 1
        body = stand.graph("GET", "calendars")[2]
        self.assertEqual(len(body["value"]), 1)
        link = urlsplit(body["@odata.nextLink"])
        self.assertEqual(
            stand.graph("GET", link.path[len("/v1.0/me/") :] + "?" + link.query)[2][
                "value"
            ][0]["name"],
            "Birthdays",
        )

    def view(self, stand, cal, extra="", headers=None, window=WINDOW):
        return stand.graph(
            "GET",
            f"calendars/{cal}/calendarView/delta?{window}{extra}",
            headers=headers,
        )

    def follow(self, stand, url, headers=None):
        link = urlsplit(url)
        self.assertEqual(
            f"{link.scheme}://{link.netloc}", "https://graph.microsoft.com"
        )
        return stand.graph(
            "GET", link.path[len("/v1.0/me/") :] + "?" + link.query, headers=headers
        )

    def test_the_view_pages_and_ends_with_a_delta_link_that_lists_only_changes(self):
        stand = Stand(self).signed_in()
        cal = stand.fake.add_calendar("Calendar")
        ids = [
            stand.fake.add_event(cal, f"E{i}", DAY + 3600 * i, DAY + 3600 * i + 1800)
            for i in range(5)
        ]
        stand.fake.page = 2
        seen, body = [], self.view(stand, cal)[2]
        while "@odata.nextLink" in body:
            seen += [e["subject"] for e in body["value"]]
            body = self.follow(stand, body["@odata.nextLink"])[2]
        seen += [e["subject"] for e in body["value"]]
        self.assertEqual(sorted(seen), [f"E{i}" for i in range(5)])
        delta = body["@odata.deltaLink"]
        self.assertEqual(self.follow(stand, delta)[2]["value"], [], "nothing changed")
        stand.fake.edit_event(cal, ids[1], subject="Changed")
        stand.fake.remove_event(cal, ids[2])
        got = self.follow(stand, delta)[2]
        self.assertEqual(
            {e.get("subject", "-") for e in got["value"]}, {"Changed", "-"}
        )
        removed = [e for e in got["value"] if "@removed" in e]
        self.assertEqual([r["@removed"]["reason"] for r in removed], ["deleted"])
        self.assertEqual(
            removed[0]["id"],
            connfake.mutable_id(ids[2]),
            "ids are the mutable form without the Prefer",
        )

    def test_prefer_gives_immutable_ids_text_bodies_and_the_page_size(self):
        stand = Stand(self).signed_in()
        cal = stand.fake.add_calendar("Calendar")
        for i in range(4):
            stand.fake.add_event(
                cal, f"E{i}", DAY, DAY + 3600, html=True, notes="<p>Hello</p>"
            )
        prefer = 'IdType="ImmutableId", outlook.timezone="UTC", outlook.body-content-type="text", odata.maxpagesize=3'
        body = self.view(stand, cal, headers={"Prefer": prefer})[2]
        self.assertEqual(len(body["value"]), 3)
        self.assertTrue(body["value"][0]["id"].startswith("AAkA"))
        self.assertEqual(
            body["value"][0]["body"], {"contentType": "text", "content": "Hello"}
        )
        plain = self.view(stand, cal)[2]["value"][0]
        self.assertTrue(plain["id"].startswith("AAMk"))
        self.assertEqual(plain["body"]["contentType"], "html")
        self.assertEqual(
            self.view(
                stand, cal, headers={"Prefer": 'outlook.timezone="Europe/Berlin"'}
            )[0],
            400,
        )

    def test_the_window_decides_what_is_listed_and_is_required(self):
        stand = Stand(self).signed_in()
        cal = stand.fake.add_calendar("Calendar")
        stand.fake.add_event(cal, "In", DAY, DAY + 3600)
        stand.fake.add_event(cal, "Out", DAY + 90 * 86400, DAY + 90 * 86400 + 3600)
        day = time.strftime("%Y-%m-%d", time.gmtime(DAY))
        got = self.view(
            stand,
            cal,
            window=f"startDateTime={day}T00:00:00Z&endDateTime={day}T23:00:00%2B01:00",
        )[2]
        self.assertEqual([e["subject"] for e in got["value"]], ["In"])
        self.assertEqual(
            stand.graph("GET", f"calendars/{cal}/calendarView/delta")[0], 400
        )

    def test_a_delta_link_that_expired_is_410_a_foreign_one_is_400(self):
        stand = Stand(self).signed_in()
        cal = stand.fake.add_calendar("Calendar")
        other = stand.fake.add_calendar("Other")
        link = self.view(stand, cal)[2]["@odata.deltaLink"]
        foreign = self.view(stand, other)[2]["@odata.deltaLink"]
        self.assertEqual(self.follow(stand, link)[0], 200, "the control")
        self.assertEqual(self.follow(stand, foreign.replace(other, cal))[0], 400)
        self.assertEqual(self.follow(stand, link[:-4] + "zz")[0], 200)
        self.assertEqual(self.follow(stand, link.split("=")[0] + "=nonsense")[0], 400)
        stand.fake.expire_events()
        status, _, body = self.follow(stand, link)
        self.assertEqual((status, body["error"]["code"]), (410, "syncStateNotFound"))
        self.assertEqual(self.view(stand, cal)[0], 200, "a new first request is served")

    def test_create_patch_delete_an_event(self):
        stand = Stand(self).signed_in()
        cal = stand.fake.add_calendar("Calendar")
        new = {
            "subject": "Dentist",
            "body": {"contentType": "text", "content": "Bring the card"},
            "start": {
                "dateTime": "2026-11-20T09:00:00",
                "timeZone": "W. Europe Standard Time",
            },
            "end": {
                "dateTime": "2026-11-20T10:00:00",
                "timeZone": "W. Europe Standard Time",
            },
            "location": {"displayName": "Main Street 1"},
            "isReminderOn": True,
            "reminderMinutesBeforeStart": 30,
            "transactionId": "key-1",
        }
        status, head, event = stand.graph("POST", f"calendars/{cal}/events", new, JSON)
        self.assertEqual(status, 201)
        self.assertEqual(
            event["start"],
            {"dateTime": "2026-11-20T08:00:00.0000000", "timeZone": "UTC"},
        )
        self.assertEqual(event["originalStartTimeZone"], "W. Europe Standard Time")
        self.assertIn(event["id"], head["Location"])
        self.assertEqual(
            stand.graph("POST", f"calendars/{cal}/events", new, JSON)[2]["id"],
            event["id"],
            "the transactionId finds it again",
        )
        self.assertEqual(len(self.view(stand, cal)[2]["value"]), 1)
        patched = stand.graph(
            "PATCH",
            f"calendars/{cal}/events/{event['id']}",
            {"subject": "Dentist (moved)"},
            JSON,
        )[2]
        self.assertEqual(
            (
                patched["subject"],
                patched["location"]["displayName"],
                patched["reminderMinutesBeforeStart"],
            ),
            ("Dentist (moved)", "Main Street 1", 30),
        )
        self.assertEqual(
            stand.graph("GET", f"events/{event['id']}")[2]["subject"], "Dentist (moved)"
        )
        self.assertEqual(
            stand.graph("DELETE", f"calendars/{cal}/events/{event['id']}")[0], 204
        )
        self.assertEqual(stand.graph("GET", f"events/{event['id']}")[0], 404)
        stand.fake.dedupe = False
        a = stand.graph("POST", f"calendars/{cal}/events", new, JSON)[2]["id"]
        self.assertNotEqual(
            a, stand.graph("POST", f"calendars/{cal}/events", new, JSON)[2]["id"]
        )

    def test_event_errors(self):
        stand = Stand(self, seed=True).signed_in()
        cal, read_only = [c["id"] for c in stand.graph("GET", "calendars")[2]["value"]]
        ok = {
            "subject": "x",
            "start": {"dateTime": "2026-11-20T09:00:00", "timeZone": "UTC"},
            "end": {"dateTime": "2026-11-20T10:00:00", "timeZone": "UTC"},
        }
        self.assertEqual(
            stand.graph("POST", f"calendars/{cal}/events", ok, JSON)[0],
            201,
            "the control",
        )
        self.assertEqual(
            stand.graph("POST", f"calendars/{read_only}/events", ok, JSON)[0], 403
        )
        self.assertEqual(stand.graph("POST", f"calendars/{cal}/events", ok)[0], 415)
        self.assertEqual(
            stand.graph("POST", f"calendars/{cal}/events", "{", JSON)[0], 400
        )
        self.assertEqual(
            stand.graph(
                "POST", f"calendars/{cal}/events", {**ok, "subject": "x" * 256}, JSON
            )[0],
            400,
        )
        self.assertEqual(
            stand.graph(
                "POST",
                f"calendars/{cal}/events",
                {**ok, "end": ok["start"], "start": ok["end"]},
                JSON,
            )[0],
            400,
        )
        self.assertEqual(
            stand.graph(
                "POST", f"calendars/{cal}/events", {**ok, "isAllDay": True}, JSON
            )[0],
            400,
            "an all-day event is at midnight",
        )
        self.assertEqual(
            stand.graph(
                "POST",
                f"calendars/{cal}/events",
                {
                    **ok,
                    "start": {
                        "dateTime": "2026-11-20T09:00:00",
                        "timeZone": "Mars/Base",
                    },
                },
                JSON,
            )[0],
            400,
        )
        self.assertEqual(stand.graph("GET", f"calendars/nope/events/AAkA1")[0], 404)
        self.assertEqual(stand.graph("GET", "nonsense")[0], 400)
        stand.fake.item_max = 100
        self.assertEqual(
            stand.graph(
                "POST", f"calendars/{cal}/events", {**ok, "subject": "y" * 200}, JSON
            )[0],
            413,
        )

    def test_a_stale_if_match_is_412(self):
        stand = Stand(self, seed=True).signed_in()
        cal = stand.calendar_id()
        event = stand.graph("GET", f"calendars/{cal}/calendarView/delta?{WINDOW}")[2][
            "value"
        ][0]
        path = f"calendars/{cal}/events/{event['id']}"
        self.assertEqual(
            stand.graph(
                "PATCH",
                path,
                {"subject": "a"},
                {**JSON, "If-Match": event["@odata.etag"]},
            )[0],
            200,
        )
        self.assertEqual(
            stand.graph(
                "PATCH",
                path,
                {"subject": "b"},
                {**JSON, "If-Match": event["@odata.etag"]},
            )[0],
            412,
        )
        self.assertEqual(
            stand.graph("DELETE", path, headers={"If-Match": event["@odata.etag"]})[0],
            412,
        )

    def test_an_occurrence_has_its_own_id_and_a_patch_makes_it_an_exception(self):
        stand = Stand(self).signed_in()
        cal = stand.fake.add_calendar("Calendar")
        occ = stand.fake.add_event(cal, "Weekly", DAY, DAY + 3600, series="AAkAmaster")
        listed = self.view(stand, cal)[2]["value"][0]
        self.assertEqual(
            (listed["type"], listed["seriesMasterId"]), ("occurrence", "AAMkmaster")
        )
        patched = stand.graph(
            "PATCH",
            f"calendars/{cal}/events/{occ}",
            {"subject": "Weekly (moved)"},
            JSON,
        )[2]
        self.assertEqual(patched["type"], "exception")

    def test_select_is_honoured_ignored_or_refused(self):
        stand = Stand(self).signed_in()
        cal = stand.fake.add_calendar("Calendar")
        stand.fake.add_event(cal, "E", DAY, DAY + 3600)
        got = self.view(stand, cal, "&$select=subject")[2]["value"][0]
        self.assertEqual(
            sorted(k for k in got if not k.startswith("@")), ["id", "subject"]
        )
        stand.fake.select = "ignore"
        self.assertIn("body", self.view(stand, cal, "&$select=subject")[2]["value"][0])
        stand.fake.select = "refuse"
        self.assertEqual(self.view(stand, cal, "&$select=subject")[0], 400)

    # To Do

    def test_lists_and_tasks(self):
        stand = Stand(self, seed=True).signed_in()
        lists = stand.graph("GET", "todo/lists")[2]["value"]
        self.assertEqual(
            [l["wellknownListName"] for l in lists], ["defaultList", "flaggedEmails"]
        )
        default = lists[0]["id"]
        self.assertEqual(stand.graph("DELETE", f"todo/lists/{default}")[0], 403)
        made = stand.graph("POST", "todo/lists", {"displayName": "Errands"}, JSON)[2]
        self.assertEqual(
            stand.graph(
                "PATCH", f"todo/lists/{made['id']}", {"displayName": "Chores"}, JSON
            )[2]["displayName"],
            "Chores",
        )
        self.assertEqual(stand.graph("DELETE", f"todo/lists/{made['id']}")[0], 204)
        self.assertEqual(stand.graph("GET", f"todo/lists/{made['id']}")[0], 404)
        self.assertEqual(stand.graph("POST", "todo/lists", {}, JSON)[0], 400)

    def test_a_task_keeps_its_date_only_and_a_reminder_needs_both_fields(self):
        stand = Stand(self, seed=True).signed_in()
        lst = stand.graph("GET", "todo/lists")[2]["value"][0]["id"]
        link = {
            "webUrl": "https://example.com/n/1",
            "applicationName": "microNOTA",
            "displayName": "Memo",
            "externalId": "key-9",
        }
        body = {
            "title": "Call",
            "dueDateTime": {"dateTime": "2026-11-21T17:30:00", "timeZone": "UTC"},
            "linkedResources": [link],
            "importance": "high",
        }
        status, _, task = stand.graph("POST", f"todo/lists/{lst}/tasks", body, JSON)
        self.assertEqual(status, 201)
        self.assertEqual(task["dueDateTime"]["dateTime"], "2026-11-21T00:00:00.0000000")
        self.assertEqual(task["linkedResources"][0]["externalId"], "key-9")
        self.assertNotIn(
            "linkedResources",
            stand.graph("GET", f"todo/lists/{lst}/tasks/{task['id']}")[2],
            "only with $expand",
        )
        expanded = stand.graph(
            "GET", f"todo/lists/{lst}/tasks/{task['id']}?$expand=linkedResources"
        )[2]
        self.assertEqual(len(expanded["linkedResources"]), 1)
        tpath = f"todo/lists/{lst}/tasks/{task['id']}"
        self.assertEqual(
            stand.graph(
                "PATCH",
                tpath,
                {
                    "reminderDateTime": {
                        "dateTime": "2026-11-21T08:00:00",
                        "timeZone": "UTC",
                    }
                },
                JSON,
            )[0],
            200,
        )
        self.assertEqual(
            stand.graph("GET", tpath)[2]["isReminderOn"],
            False,
            "a reminder date without isReminderOn is not kept",
        )
        both = {
            "isReminderOn": True,
            "reminderDateTime": {"dateTime": "2026-11-21T08:00:00", "timeZone": "UTC"},
        }
        self.assertEqual(
            stand.graph("PATCH", tpath, both, JSON)[2]["reminderDateTime"]["dateTime"],
            "2026-11-21T08:00:00.0000000",
        )
        self.assertEqual(
            stand.graph("PATCH", tpath, {"isReminderOn": False}, JSON)[2][
                "isReminderOn"
            ],
            False,
        )
        self.assertEqual(
            stand.graph("PATCH", tpath, {"isReminderOn": True}, JSON)[0],
            400,
            "on with no date",
        )
        done = stand.graph("PATCH", tpath, {"status": "completed"}, JSON)[2]
        self.assertIn("completedDateTime", done)
        self.assertNotIn(
            "completedDateTime",
            stand.graph("PATCH", tpath, {"status": "notStarted"}, JSON)[2],
        )
        self.assertEqual(
            stand.graph("PATCH", tpath, {"dueDateTime": None}, JSON)[2].get(
                "dueDateTime"
            ),
            None,
        )
        self.assertEqual(
            stand.graph("PATCH", tpath, {"status": "nonsense"}, JSON)[0], 400
        )
        self.assertEqual(
            stand.graph("POST", f"todo/lists/{lst}/tasks", {"importance": "low"}, JSON)[
                0
            ],
            400,
            "a title is required",
        )

    def test_a_linked_resource_may_be_added_afterwards(self):
        stand = Stand(self, seed=True).signed_in()
        lst = stand.graph("GET", "todo/lists")[2]["value"][0]["id"]
        task = stand.graph("POST", f"todo/lists/{lst}/tasks", {"title": "x"}, JSON)[2]
        status, _, link = stand.graph(
            "POST",
            f"todo/lists/{lst}/tasks/{task['id']}/linkedResources",
            {"externalId": "k", "webUrl": "https://e"},
            JSON,
        )
        self.assertEqual((status, link["externalId"]), (201, "k"))
        self.assertEqual(
            len(
                stand.graph(
                    "GET", f"todo/lists/{lst}/tasks/{task['id']}/linkedResources"
                )[2]["value"]
            ),
            1,
        )
        stand.fake.inline_linked = False
        again = stand.graph(
            "POST",
            f"todo/lists/{lst}/tasks",
            {"title": "y", "linkedResources": [{"externalId": "z"}]},
            JSON,
        )[2]
        self.assertEqual(
            again["linkedResources"],
            [],
            "an inline link is dropped when the service does not take it",
        )

    def test_the_task_delta_tells_changes_and_a_move_is_a_delete_and_a_new_task(self):
        stand = Stand(self, seed=True).signed_in()
        lists = stand.graph("GET", "todo/lists")[2]["value"]
        first_list, second_list = lists[0]["id"], lists[1]["id"]
        path = f"todo/lists/{first_list}/tasks/delta"
        body = stand.graph("GET", path)[2]
        self.assertEqual([t["title"] for t in body["value"]], ["Water the cactus"])
        delta = body["@odata.deltaLink"]
        task = body["value"][0]["id"]
        moved = stand.fake.move_task(first_list, task, second_list)
        link = urlsplit(delta)
        got = stand.graph("GET", link.path[len("/v1.0/me/") :] + "?" + link.query)[2][
            "value"
        ]
        self.assertEqual(got, [{"id": task, "@removed": {"reason": "deleted"}}])
        self.assertEqual(
            stand.graph("GET", f"todo/lists/{second_list}/tasks/{moved}")[0], 200
        )
        lists_delta = stand.graph("GET", "todo/lists/delta")[2]
        self.assertEqual(len(lists_delta["value"]), 2)
        stand.fake.expire_tasks(first_list)
        self.assertEqual(
            stand.graph("GET", link.path[len("/v1.0/me/") :] + "?" + link.query)[0], 410
        )
        stand.fake.expire_lists()
        link = urlsplit(lists_delta["@odata.deltaLink"])
        self.assertEqual(
            stand.graph("GET", link.path[len("/v1.0/me/") :] + "?" + link.query)[0], 410
        )


class FaultTests(unittest.TestCase):
    """Each fault has a control: the same request without it is served."""

    def events(self, stand):
        return stand.graph("GET", f"calendars/{stand.cal}/calendarView/delta?{WINDOW}")

    def stand(self, *extra):
        """A signed-in stand-in; the `--conn-fault` rules are set after the set-up requests, which they would otherwise meet."""
        rest, rules = [], []
        for i, word in enumerate(extra):
            (rules if extra[i - 1 : i] == ("--conn-fault",) else rest).append(word)
        rest = [w for w in rest if w != "--conn-fault"]
        stand = Stand(self, *rest, seed=True).signed_in()
        stand.cal = stand.calendar_id()
        for rule in rules:
            stand.fake.script(rule)
        return stand

    def test_the_status_faults_carry_graphs_error_body(self):
        for name, status, code in (("403", 403, "ErrorAccessDenied"), ("404", 404, "ErrorItemNotFound"), ("410", 410, "syncStateNotFound"),
                                   ("500", 500, "generalException"), ("502", 502, "ErrorBadGateway"), ("504", 504, "ErrorTimeoutExpired")):  # fmt: skip
            stand = self.stand("--conn-fault", f"view={name}*1")
            got = self.events(stand)
            self.assertEqual((got[0], got[2]["error"]["code"]), (status, code), name)
            self.assertEqual(
                self.events(stand)[0], 200, f"{name}: the control, the count is used up"
            )

    def test_429_and_503_say_how_long_to_wait(self):
        for name in ("429", "503"):
            stand = self.stand(
                "--conn-fault", f"api={name}*1", "--conn-retry-after", "7"
            )
            status, head, _ = self.events(stand)
            self.assertEqual((status, head["Retry-After"]), (int(name), "7"), name)
            self.assertNotIn("Retry-After", self.events(stand)[1])

    def test_a_401_once_then_the_request_goes_through_with_the_same_token(self):
        stand = self.stand("--conn-fault", "api=401*1")
        self.assertEqual([self.events(stand)[0] for _ in range(2)], [401, 200])

    def test_a_target_limits_the_fault(self):
        stand = self.stand("--conn-fault", "create=500")
        self.assertEqual(self.events(stand)[0], 200, "a read is not touched")
        cal = stand.cal
        ok = {
            "subject": "x",
            "start": {"dateTime": "2026-11-20T09:00:00", "timeZone": "UTC"},
            "end": {"dateTime": "2026-11-20T10:00:00", "timeZone": "UTC"},
        }
        self.assertEqual(
            stand.graph("POST", f"calendars/{cal}/events", ok, JSON)[0], 500
        )
        self.assertEqual(stand.graph("GET", "todo/lists")[0], 200)

    def test_an_ok_rule_orders_a_script(self):
        stand = self.stand("--conn-fault", "view=ok*1", "--conn-fault", "view=500*1")
        self.assertEqual([self.events(stand)[0] for _ in range(3)], [200, 500, 200])

    def test_oversized_is_a_valid_answer_over_the_body_limit(self):
        stand = self.stand("--conn-fault", "view=oversized*1")
        status, _, body = self.events(stand)
        self.assertEqual(status, 200)
        self.assertGreater(len(json.dumps(body)), connfake.BODY_MAX)
        self.assertIn("@odata.deltaLink", body)
        self.assertLess(len(json.dumps(self.events(stand)[2])), connfake.BODY_MAX)

    def test_garbage_and_redirect_are_not_graph(self):
        stand = self.stand(
            "--conn-fault", "view=garbage*1", "--conn-fault", "view=redirect*1"
        )
        status, head, body = self.events(stand)
        self.assertEqual(
            (status, head["Content-Type"].startswith("text/html")), (200, True)
        )
        self.assertIn(b"Sign in", body)
        status, head, _ = self.events(stand)
        self.assertEqual(status, 302)
        self.assertIn("login.microsoftonline.com", head["Location"])
        self.assertEqual(self.events(stand)[0], 200)

    def test_cut_stops_the_body_half_way(self):
        stand = self.stand("--conn-fault", "view=cut*1")
        status, head, body = self.events(stand)
        self.assertEqual(status, 200)
        self.assertIsInstance(body, bytes)
        self.assertLess(len(body), int(head["Content-Length"]))
        self.assertEqual(self.events(stand)[0], 200)

    def test_lost_applies_the_request_and_gives_no_answer_and_fail_does_nothing(self):
        stand = self.stand(
            "--conn-fault", "create=lost*1", "--conn-fault", "create=fail*1"
        )
        cal = stand.cal
        ok = {
            "subject": "Lost",
            "start": {"dateTime": "2026-11-20T09:00:00", "timeZone": "UTC"},
            "end": {"dateTime": "2026-11-20T10:00:00", "timeZone": "UTC"},
            "transactionId": "k",
        }
        count = lambda: len(
            [e for e in self.events(stand)[2]["value"] if e["subject"] == "Lost"]
        )  # noqa: E731
        self.assertEqual(
            stand.graph("POST", f"calendars/{cal}/events", ok, JSON)[0], None
        )
        self.assertEqual(count(), 1, "lost: the event was made")
        self.assertEqual(
            stand.graph("POST", f"calendars/{cal}/events", ok, JSON)[0], None
        )
        self.assertEqual(count(), 1, "fail: nothing was done")
        status, _, again = stand.graph("POST", f"calendars/{cal}/events", ok, JSON)
        self.assertEqual(status, 201)
        self.assertEqual(count(), 1, "the retry found the event by its transactionId")

    def test_token_faults(self):
        for name, status, error, code in (("invalid_grant", 400, "invalid_grant", "AADSTS50173"), ("consent", 400, "invalid_grant", "AADSTS65001"),
                                          ("admin", 400, "invalid_grant", "AADSTS90094"), ("invalid_client", 401, "invalid_client", "AADSTS7000215"),
                                          ("500", 500, "temporarily_unavailable", "AADSTS90033"), ("429", 429, "temporarily_unavailable", "")):  # fmt: skip
            stand = Stand(self, "--conn-fault", f"redeem={name}*1")
            got = stand.redeem()
            self.assertEqual((got[0], got[1]["error"]), (status, error), name)
            self.assertIn(code, got[1]["error_description"], name)
            self.assertEqual(stand.redeem()[0], 200, f"{name}: the control")

    def test_a_refresh_fault_does_not_touch_the_redeem(self):
        stand = Stand(self, "--conn-fault", "refresh=invalid_grant")
        _, first = stand.redeem()
        self.assertEqual(
            stand.token(
                grant_type="refresh_token", refresh_token=first["refresh_token"]
            )[0],
            400,
        )
        self.assertEqual(stand.redeem()[0], 200)
        stand.fake.clear_script()
        self.assertEqual(
            stand.token(
                grant_type="refresh_token", refresh_token=first["refresh_token"]
            )[0],
            200,
        )

    def test_the_header_and_the_control_file_script_a_request(self):
        control = Path(tempfile.mkdtemp()) / "control"
        self.addCleanup(shutil.rmtree, control.parent, True)
        stand = self.stand("--conn-control", str(control))
        self.assertEqual(
            stand.graph("GET", "calendars", headers={"X-Fake-Conn": "503"})[0], 503
        )
        self.assertEqual(
            stand.graph("GET", "calendars")[0], 200, "the header is for one request"
        )
        control.write_text("view=410\n")
        self.assertEqual(
            [self.events(stand)[0] for _ in range(2)],
            [410, 410],
            "while the line is there",
        )
        control.write_text("")
        self.assertEqual(self.events(stand)[0], 200)
        control.write_text("view=nonsense\nnonsense=410\n")
        self.assertEqual(
            self.events(stand)[0], 200, "a line that is no rule changes nothing"
        )

    def test_a_bad_rule_stops_the_start(self):
        for rule in ("view", "view=nonsense", "nonsense=500", "view=500*x"):
            with (
                self.assertRaises(SystemExit, msg=rule),
                mock.patch.object(fakeservice, "log", lambda *a, **k: None),
            ):
                fakeservice.make_server(
                    ["--no-tls", "--conn-record", os.devnull, "--conn-fault", rule]
                )


class LogTests(unittest.TestCase):
    def test_the_request_log_holds_no_secret(self):
        stand = Stand(self, seed=True)
        secrets_seen = []
        code = stand.code()
        status, tokens = stand.token(
            grant_type="authorization_code",
            code=code,
            redirect_uri=REDIRECT,
            code_verifier=VERIFIER,
        )
        auth = {"Authorization": "Bearer " + tokens["access_token"]}
        stand.auth = auth
        cal = stand.calendar_id()
        stand.graph(
            "POST",
            f"calendars/{cal}/events",
            {
                "subject": "A private subject",
                "start": {"dateTime": "2026-11-20T09:00:00", "timeZone": "UTC"},
                "end": {"dateTime": "2026-11-20T10:00:00", "timeZone": "UTC"},
            },
            JSON,
        )
        stand.token(
            grant_type="refresh_token",
            refresh_token=tokens["refresh_token"],
            client_secret="a-secret",
        )
        secrets_seen += [
            code,
            VERIFIER,
            STATE,
            tokens["access_token"],
            tokens["refresh_token"],
            tokens["id_token"],
            "a-secret",
            "A private subject",
            "ada@example.com",
        ]
        log = stand.record.read_text()
        self.assertGreater(len(log.splitlines()), 4)
        for secret in secrets_seen:
            self.assertNotIn(secret, log)
        entries = [json.loads(l) for l in log.splitlines()]
        self.assertIn(
            {"authorize", "redeem", "refresh", "create", "calendars"},
            [
                {e["route"] for e in entries}
                & {"authorize", "redeem", "refresh", "create", "calendars"}
            ],
        )
        self.assertTrue(
            any(
                e["route"] == "create" and e["status"] == 201 and e["bearer"]
                for e in entries
            )
        )
        self.assertTrue(
            any(
                e["route"] == "authorize"
                and "state" in e["params"]
                and e["host"] == "browser"
                for e in entries
            )
        )

    def test_the_log_shows_a_fault_and_a_lost_answer(self):
        stand = Stand(
            self, "--conn-fault", "calendars=lost*1", "--conn-fault", "calendars=429*1"
        )
        stand.auth = stand.bearer()
        stand.graph("GET", "calendars")
        stand.graph("GET", "calendars")
        entries = [
            json.loads(l)
            for l in stand.record.read_text().splitlines()
            if '"calendars"' in l
        ]
        self.assertEqual(
            [(e["status"], e["fault"]) for e in entries], [(0, "lost"), (429, "429")]
        )


class TlsTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("openssl"), "needs openssl for the test CA")
    def test_the_token_and_graph_are_served_over_the_test_ca_and_the_browser_pages_in_the_clear(self):
        import ssl

        pki = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, pki, True)
        subprocess.run([str(HERE.parent / "make_ca.sh"), "127.0.0.1", str(pki)], check=True, capture_output=True)
        with mock.patch.object(fakeservice, "log", lambda *a, **k: None):
            server = fakeservice.make_server(
                [
                    "--listen", "127.0.0.1", "--port", "0",
                    "--tls-cert", str(pki / "server.local.pem"), "--tls-key", str(pki / "server.local.key"),
                    "--outlet-record", str(pki / "outlet.jsonl"), "--conn-record", str(pki / "conn.jsonl"),
                ]
            )  # fmt: skip
        browser = connfake.browser_server(server.conn, "127.0.0.1", 0)
        for s in (server, browser):
            threading.Thread(target=s.serve_forever, args=(0.01,), daemon=True).start()
            self.addCleanup(s.server_close)
            self.addCleanup(s.shutdown)
        ctx = ssl.create_default_context(cafile=str(pki / "ca.local.pem"))
        conn = http.client.HTTPSConnection("127.0.0.1", server.server_address[1], context=ctx, timeout=5)
        conn.request("GET", "/v1.0/me/calendars")
        res = conn.getresponse()
        self.assertEqual((res.status, json.loads(res.read())["error"]["code"]), (401, "InvalidAuthenticationToken"))
        conn.request("GET", "/connect/")
        res = conn.getresponse()
        res.read()
        self.assertEqual(res.status, 200)
        conn.close()
        plain = http.client.HTTPConnection("127.0.0.1", browser.server_address[1], timeout=5)
        plain.request("GET", "/connect/")
        res = plain.getresponse()
        res.read()
        self.assertEqual(res.status, 200)
        plain.close()
        # the browser does not trust the test CA: without it the TLS port refuses the handshake
        with self.assertRaises(ssl.SSLError):
            http.client.HTTPSConnection("127.0.0.1", server.server_address[1], context=ssl.create_default_context(), timeout=5).request("GET", "/connect/")


class MutantTests(unittest.TestCase):
    """The tests above are only worth what they catch: this one takes a check out of the stand-in and demands that a test fails."""

    def test_a_stand_in_that_skips_the_pkce_check_is_caught(self):
        suite = unittest.TestLoader().loadTestsFromName(
            "test_a_wrong_verifier_is_invalid_grant", SignInTests
        )
        result = unittest.TestResult()
        suite.run(result)
        self.assertTrue(result.wasSuccessful(), "the stand-in as it is passes")
        with mock.patch.object(
            connfake.ConnFake,
            "check_pkce",
            staticmethod(lambda verifier, challenge: True),
        ):
            broken = unittest.TestResult()
            unittest.TestLoader().loadTestsFromName(
                "test_a_wrong_verifier_is_invalid_grant", SignInTests
            ).run(broken)
        self.assertFalse(
            broken.wasSuccessful(),
            "a stand-in without the PKCE check must fail the verifier test",
        )

    def test_a_stand_in_that_never_rotates_is_caught(self):
        name = "test_a_refresh_rotates_the_refresh_token"
        orig = connfake.ConnFake.do_refresh

        def never_rotates(self, form):
            old = first_of(form)
            out = orig(self, form)
            self.refresh.setdefault(old, "x")
            return out

        def first_of(form):
            return connfake.first(form, "refresh_token")

        with mock.patch.object(connfake.ConnFake, "do_refresh", never_rotates):
            broken = unittest.TestResult()
            unittest.TestLoader().loadTestsFromName(name, SignInTests).run(broken)
        self.assertFalse(broken.wasSuccessful())


if __name__ == "__main__":
    unittest.main()
