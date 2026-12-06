# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/fakeservice/releasefake.py, make_releases.py.

The stand-in is started for real on 127.0.0.1 (port 0), once without TLS for the list, the redirect, `Range` and the faults, and once
with the test CA of `make_ca.sh` for the two certificates (skipped without `openssl`). The fixture-release builder runs with a
throwaway key (skipped without the IDF python env of `.embuild/`). Every fault has a control that is served intact.

python3 -I -m unittest discover -s tools/fakeservice/tests -p 'test_*.py'
"""

import hashlib
import http.client
import json
import os
import shutil
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from contextlib import redirect_stdout
from io import StringIO
from pathlib import Path
from unittest import mock
from urllib.parse import urlsplit

HERE = Path(os.path.abspath(__file__)).parent
sys.path.insert(0, str(HERE.parent))

import make_releases  # noqa: E402
import releasefake  # noqa: E402

API = "/repos/microNOTA/microNOTA/releases"
DOWNLOAD = "/microNOTA/microNOTA/releases/download"
SIZE = 10000
UA = {"User-Agent": "test"}


def blob(tag):
    return hashlib.sha256(tag.encode()).digest() * (SIZE // 32 + 1)


def write_release(root, tag, date, prerelease=False, extra=None):
    folder = Path(root) / tag
    folder.mkdir(parents=True)
    manifest = {
        "format": 2,
        "version": tag.lstrip("v"),
        "tag": tag,
        "prerelease": prerelease,
    }
    (folder / "manifest.json").write_text(json.dumps(manifest))
    (folder / "FIRMWARE.BIN").write_bytes(blob(tag)[:SIZE])
    (folder / "release.json").write_text(
        json.dumps({"published_at": date, **(extra or {})})
    )


class Stand:
    """A running stand-in; `get` talks to the API port and the files port without following redirects."""

    def __init__(self, test, *extra, tls=None):
        self.root = tempfile.mkdtemp()
        test.addCleanup(shutil.rmtree, self.root)
        write_release(self.root, "v0.1.0", "2026-10-01T08:00:00Z")
        write_release(self.root, "v0.2.0", "2026-10-15T08:00:00Z")
        write_release(self.root, "v0.3.0-rc.1", "2026-11-05T08:00:00Z", True)
        patch = mock.patch.object(releasefake, "log", lambda *a, **k: None)
        patch.start()
        test.addCleanup(patch.stop)
        argv = [
            "--dir",
            self.root,
            "--listen",
            "127.0.0.1",
            "--port",
            "0",
            "--files-port",
            "0",
            *extra,
        ]
        self.context = None
        if tls:
            argv += [
                "--tls-cert",
                tls["cert"],
                "--tls-key",
                tls["key"],
                "--ca-cert",
                tls["ca"],
                "--ca-key",
                tls["ca_key"],
            ]
            self.context = ssl.create_default_context(cafile=tls["ca"])
        else:
            argv.append("--no-tls")
        self.running = releasefake.make_servers(argv)
        self.running.start()
        test.addCleanup(self.running.close)
        self.api_port, self.files_port = self.running.ports

    def connect(self, port):
        if self.context:
            return http.client.HTTPSConnection(
                "127.0.0.1", port, timeout=10, context=self.context
            )
        return http.client.HTTPConnection("127.0.0.1", port, timeout=10)

    def get(self, path, port=None, headers=UA, method="GET"):
        """(status, headers, body) of one request; a body that stops early raises `http.client.IncompleteRead`."""
        conn = self.connect(port or self.api_port)
        try:
            conn.request(method, path, headers=headers)
            response = conn.getresponse()
            return response.status, response, response.read()
        finally:
            conn.close()

    def list(self, query=""):
        status, response, body = self.get(f"{API}{query}")
        return status, response, json.loads(body) if status == 200 else None

    def location(self, tag, name):
        status, response, _ = self.get(f"{DOWNLOAD}/{tag}/{name}")
        assert status == 302, status
        return response.getheader("Location")

    def fetch(self, tag, name="FIRMWARE.BIN", headers=None, method="GET"):
        """Follow the redirect by hand: (status, headers, body) of the files port."""
        split = urlsplit(self.location(tag, name))
        return self.get(
            f"{split.path}?{split.query}", split.port, headers or UA, method
        )


class ListTest(unittest.TestCase):
    def test_asset_links_name_the_stand_ins_own_port_whatever_host_the_client_sent(
        self,
    ):
        """esp_http_client writes `Host: <ip>` without the port once the handle's host changed (IDF's set_url): a link built from it
        points at port 443, where the LAN's firewall drops the board's SYN for 18 s."""
        stand = Stand(self, "--files-host", "127.0.0.1")
        for host in ("127.0.0.1", f"127.0.0.1:{stand.api_port}", "elsewhere.example"):
            status, _, body = stand.get(f"{API}", headers={**UA, "Host": host})
            urls = [
                a["browser_download_url"] for r in json.loads(body) for a in r["assets"]
            ]
            self.assertTrue(urls)
            for url in urls:
                self.assertTrue(
                    url.startswith(f"http://127.0.0.1:{stand.api_port}/"), (host, url)
                )

    def test_without_files_host_the_links_follow_the_host_header(self):
        stand = Stand(self)
        _, _, body = stand.get(f"{API}", headers={**UA, "Host": "somewhere:9"})
        urls = [
            a["browser_download_url"] for r in json.loads(body) for a in r["assets"]
        ]
        self.assertTrue(all(u.startswith("http://somewhere:9/") for u in urls))

    def test_the_list_is_githubs_shape_newest_first(self):
        stand = Stand(self)
        status, response, releases = stand.list()
        self.assertEqual(status, 200)
        self.assertIn("application/json", response.getheader("Content-Type"))
        self.assertEqual(
            [r["tag_name"] for r in releases], ["v0.3.0-rc.1", "v0.2.0", "v0.1.0"]
        )
        self.assertEqual([r["prerelease"] for r in releases], [True, False, False])
        self.assertEqual([r["draft"] for r in releases], [False] * 3)
        names = {a["name"]: a for a in releases[1]["assets"]}
        self.assertEqual(sorted(names), ["FIRMWARE.BIN", "manifest.json"])
        self.assertEqual(names["FIRMWARE.BIN"]["size"], SIZE)
        self.assertEqual(names["FIRMWARE.BIN"]["state"], "uploaded")
        self.assertEqual(
            names["manifest.json"]["browser_download_url"],
            f"http://127.0.0.1:{stand.api_port}{DOWNLOAD}/v0.2.0/manifest.json",
        )
        self.assertEqual(
            releases[1]["html_url"],
            f"http://127.0.0.1:{stand.api_port}/microNOTA/microNOTA/releases/tag/v0.2.0",
        )

    def test_per_page_and_page_with_a_link_to_the_next(self):
        stand = Stand(self)
        _, response, first = stand.list("?per_page=2")
        self.assertEqual([r["tag_name"] for r in first], ["v0.3.0-rc.1", "v0.2.0"])
        self.assertIn('rel="next"', response.getheader("Link"))
        self.assertIn("per_page=2&page=2", response.getheader("Link"))
        _, response, second = stand.list("?per_page=2&page=2")
        self.assertEqual([r["tag_name"] for r in second], ["v0.1.0"])
        self.assertIsNone(response.getheader("Link"), "the last page has no next")
        _, _, beyond = stand.list("?per_page=2&page=3")
        self.assertEqual(beyond, [])

    def test_a_bad_per_page_falls_back_to_the_default(self):
        stand = Stand(self)
        for query in ("?per_page=0", "?per_page=x", "?per_page=101", ""):
            self.assertEqual(len(stand.list(query)[2]), 3, query)

    def test_a_request_without_a_user_agent_is_refused_as_github_does(self):
        stand = Stand(self)
        conn = stand.connect(stand.api_port)
        conn.putrequest("GET", API, skip_accept_encoding=True)
        conn.endheaders()
        self.assertEqual(conn.getresponse().status, 403)
        self.assertEqual(
            stand.list()[0],
            200,
            "the control: with the header the same request is answered",
        )

    def test_only_lists_some_tags_and_other_repositories_are_not_found(self):
        stand = Stand(self, "--only", "v0.2.0,v0.1.0")
        self.assertEqual([r["tag_name"] for r in stand.list()[2]], ["v0.2.0", "v0.1.0"])
        self.assertEqual(stand.get("/repos/someone/else/releases")[0], 404)
        self.assertEqual(stand.get("/nothing")[0], 404)

    def test_a_draft_and_a_folder_without_a_manifest_are_handled(self):
        stand = Stand(self)
        write_release(
            stand.root, "v0.4.0", "2026-11-06T08:00:00Z", extra={"draft": True}
        )
        (Path(stand.root) / "scratch").mkdir()
        releases = stand.list()[2]
        self.assertEqual(
            [r["tag_name"] for r in releases][:2], ["v0.4.0", "v0.3.0-rc.1"]
        )
        self.assertTrue(releases[0]["draft"])
        self.assertNotIn("scratch", [r["tag_name"] for r in releases])


class RedirectTest(unittest.TestCase):
    def test_a_download_is_a_302_to_the_files_port_with_a_long_query(self):
        stand = Stand(self)
        status, response, body = stand.get(f"{DOWNLOAD}/v0.2.0/FIRMWARE.BIN")
        self.assertEqual((status, body), (302, b""))
        location = urlsplit(response.getheader("Location"))
        self.assertEqual(
            (location.hostname, location.port), ("127.0.0.1", stand.files_port)
        )
        self.assertNotEqual(stand.files_port, stand.api_port)
        self.assertEqual(
            location.path, "/files/microNOTA/microNOTA/v0.2.0/FIRMWARE.BIN"
        )
        self.assertGreaterEqual(len(response.getheader("Location")), 500)
        status, _, body = stand.fetch("v0.2.0")
        self.assertEqual((status, body), (200, blob("v0.2.0")[:SIZE]))

    def test_the_files_port_wants_the_whole_query(self):
        stand = Stand(self)
        split = urlsplit(stand.location("v0.2.0", "FIRMWARE.BIN"))
        self.assertEqual(stand.get(split.path, split.port)[0], 403)
        self.assertEqual(
            stand.get(split.path + "?X-Fake-Token=" + split.query[-40:], split.port)[0],
            403,
        )
        self.assertEqual(
            stand.get(split.path + "?" + split.query, split.port)[0], 200, "the control"
        )
        self.assertEqual(
            stand.get(f"{DOWNLOAD}/v0.2.0/FIRMWARE.BIN", stand.files_port)[0],
            404,
            "the API's path is not on this port",
        )

    def test_the_files_host_flag_names_the_redirect(self):
        stand = Stand(self, "--files-host", "files.example")
        self.assertTrue(
            stand.location("v0.2.0", "manifest.json").startswith(
                f"http://files.example:{stand.files_port}/files/"
            )
        )

    def test_unknown_files_and_tags_are_not_found(self):
        stand = Stand(self)
        for tag, name in (
            ("v9.9.9", "FIRMWARE.BIN"),
            ("v0.2.0", "nothing.bin"),
            ("..", "manifest.json"),
            ("v0.2.0", "release.json"),
        ):
            self.assertEqual(stand.get(f"{DOWNLOAD}/{tag}/{name}")[0], 404, (tag, name))
        self.assertEqual(
            stand.get(
                "/files/microNOTA/microNOTA/v0.2.0/release.json?X-Fake-Token=x",
                stand.files_port,
            )[0],
            404,
        )


class RangeTest(unittest.TestCase):
    def ranged(self, stand, spec):
        return stand.fetch("v0.2.0", headers={**UA, "Range": spec})

    def test_a_range_is_a_206_with_its_content_range(self):
        stand = Stand(self)
        whole = blob("v0.2.0")[:SIZE]
        for spec, start, end in (("bytes=100-199", 100, 199), ("bytes=9000-", 9000, SIZE - 1), ("bytes=-300", SIZE - 300, SIZE - 1),
                                 ("bytes=9990-99999", 9990, SIZE - 1), ("bytes=0-0", 0, 0), ("bytes=-99999", 0, SIZE - 1)):  # fmt: skip
            status, response, body = self.ranged(stand, spec)
            self.assertEqual(status, 206, spec)
            self.assertEqual(
                response.getheader("Content-Range"), f"bytes {start}-{end}/{SIZE}", spec
            )
            self.assertEqual(body, whole[start : end + 1], spec)
        self.assertEqual(stand.fetch("v0.2.0")[1].getheader("Accept-Ranges"), "bytes")

    def test_a_range_past_the_end_is_a_416(self):
        stand = Stand(self)
        for spec in (f"bytes={SIZE}-", f"bytes={SIZE + 5}-{SIZE + 9}", "bytes=-0"):
            status, response, _ = self.ranged(stand, spec)
            self.assertEqual(status, 416, spec)
            self.assertEqual(response.getheader("Content-Range"), f"bytes */{SIZE}")

    def test_a_range_that_is_not_one_range_gets_the_whole_body(self):
        stand = Stand(self)
        for spec in ("bytes=1-2,5-6", "items=1-2", "bytes=5-2", "bytes=-", "garbage"):
            status, _, body = self.ranged(stand, spec)
            self.assertEqual((status, len(body)), (200, SIZE), spec)

    def test_head_gives_the_headers_only(self):
        stand = Stand(self)
        status, response, body = stand.fetch("v0.2.0", method="HEAD")
        self.assertEqual(
            (status, body, response.getheader("Content-Length")), (200, b"", str(SIZE))
        )
        status, response, body = stand.fetch(
            "v0.2.0", headers={**UA, "Range": "bytes=10-19"}, method="HEAD"
        )
        self.assertEqual(
            (status, body, response.getheader("Content-Length")), (206, b"", "10")
        )


class FaultTest(unittest.TestCase):
    def test_cut_at_breaks_the_first_body_and_a_resume_completes_it(self):
        stand = Stand(self, "--cut-at", "3000")
        whole = blob("v0.2.0")[:SIZE]
        with self.assertRaises(http.client.IncompleteRead) as cut:
            stand.fetch("v0.2.0")
        self.assertEqual(cut.exception.partial, whole[:3000])
        status, response, rest = stand.fetch(
            "v0.2.0", headers={**UA, "Range": "bytes=3000-"}
        )
        self.assertEqual(
            (status, response.getheader("Content-Range")),
            (206, f"bytes 3000-{SIZE - 1}/{SIZE}"),
        )
        self.assertEqual(cut.exception.partial + rest, whole)
        self.assertEqual(
            stand.fetch("v0.2.0")[2], whole, "only the first response is cut"
        )

    def test_cut_count_zero_cuts_every_response_and_the_manifest_is_never_cut(self):
        stand = Stand(self, "--cut-at", "10", "--cut-count", "0")
        for _ in range(3):
            with self.assertRaises(http.client.IncompleteRead):
                stand.fetch("v0.2.0")
        self.assertEqual(stand.fetch("v0.2.0", "manifest.json")[0], 200)
        self.assertEqual(
            len(stand.fetch("v0.2.0", "manifest.json")[2]),
            len(Path(stand.root, "v0.2.0", "manifest.json").read_bytes()),
        )

    def test_bad_hash_flips_one_byte_in_the_middle_and_keeps_the_size(self):
        stand = Stand(self, "--bad-hash")
        whole = blob("v0.2.0")[:SIZE]
        body = stand.fetch("v0.2.0")[2]
        self.assertEqual(len(body), SIZE)
        self.assertEqual([i for i in range(SIZE) if body[i] != whole[i]], [SIZE // 2])
        self.assertNotEqual(
            hashlib.sha256(body).digest(), hashlib.sha256(whole).digest()
        )
        ranged = stand.fetch(
            "v0.2.0", headers={**UA, "Range": f"bytes={SIZE // 2 - 1}-{SIZE // 2 + 1}"}
        )[2]
        self.assertEqual(
            ranged,
            body[SIZE // 2 - 1 : SIZE // 2 + 2],
            "a resumed part carries the same flaw",
        )
        manifest = stand.fetch("v0.2.0", "manifest.json")[2]
        self.assertEqual(
            manifest,
            Path(stand.root, "v0.2.0", "manifest.json").read_bytes(),
            "the manifest is not touched",
        )

    def test_ignore_range_answers_the_whole_body(self):
        stand = Stand(self, "--ignore-range")
        status, response, body = stand.fetch(
            "v0.2.0", headers={**UA, "Range": "bytes=5000-"}
        )
        self.assertEqual(
            (status, len(body), response.getheader("Content-Range")), (200, SIZE, None)
        )
        control = Stand(self)
        self.assertEqual(
            control.fetch("v0.2.0", headers={**UA, "Range": "bytes=5000-"})[0], 206
        )

    def test_slow_paces_the_body(self):
        stand = Stand(self, "--slow", "50")
        started = time.monotonic()
        body = stand.fetch("v0.2.0")[2]
        self.assertEqual(len(body), SIZE)
        self.assertGreaterEqual(
            time.monotonic() - started, 0.15, "10 000 B at 50 KiB/s take 0.19 s"
        )
        started = time.monotonic()
        stand.fetch("v0.2.0", "manifest.json")
        self.assertLess(
            time.monotonic() - started, 0.15, "the control: the manifest is not paced"
        )

    def test_fault_file_star_applies_to_every_file(self):
        stand = Stand(self, "--bad-hash", "--fault-file", "*")
        manifest = Path(stand.root, "v0.2.0", "manifest.json").read_bytes()
        self.assertNotEqual(stand.fetch("v0.2.0", "manifest.json")[2], manifest)

    def test_bad_options_are_refused(self):
        for argv in (["--cut-at", "-1"], ["--slow", "0"]):
            with self.assertRaises(SystemExit), mock.patch("sys.stderr", StringIO()):
                releasefake.parse_args(["--no-tls", *argv])


def have_openssl():
    return shutil.which("openssl") is not None


@unittest.skipUnless(have_openssl(), "openssl is not installed")
class TlsTest(unittest.TestCase):
    def setUp(self):
        self.ca_dir = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.ca_dir)
        subprocess.run(
            [str(HERE.parent / "make_ca.sh"), "127.0.0.1", self.ca_dir],
            check=True,
            capture_output=True,
        )
        self.tls = {
            "cert": f"{self.ca_dir}/server.local.pem",
            "key": f"{self.ca_dir}/server.local.key",
            "ca": f"{self.ca_dir}/ca.local.pem",
            "ca_key": f"{self.ca_dir}/ca.local.key",
        }

    def certificate(self, port):
        context = ssl.create_default_context(cafile=self.tls["ca"])
        with context.wrap_socket(
            __import__("socket").create_connection(("127.0.0.1", port), timeout=5),
            server_hostname="127.0.0.1",
        ) as s:
            return s.getpeercert(binary_form=True), s.getpeercert()

    def test_the_two_ports_have_two_certificates_of_the_same_ca(self):
        stand = Stand(self, tls=self.tls)
        api_der, api = self.certificate(stand.api_port)
        files_der, files = self.certificate(stand.files_port)
        self.assertNotEqual(api_der, files_der)
        self.assertEqual(
            dict(x[0] for x in files["subject"])["commonName"],
            "microNOTA release files",
        )
        self.assertNotEqual(api["subject"], files["subject"])
        self.assertEqual(api["issuer"], files["issuer"])

    def test_the_list_and_a_download_work_over_tls_and_an_unknown_ca_is_refused(self):
        stand = Stand(self, tls=self.tls)
        self.assertEqual([r["tag_name"] for r in stand.list()[2]][0], "v0.3.0-rc.1")
        status, _, body = stand.fetch("v0.2.0")
        self.assertEqual((status, body), (200, blob("v0.2.0")[:SIZE]))
        stranger = ssl.create_default_context()
        for port in (stand.api_port, stand.files_port):
            with self.assertRaises(ssl.SSLError):
                http.client.HTTPSConnection(
                    "127.0.0.1", port, timeout=5, context=stranger
                ).request("GET", "/")

    def test_a_client_that_speaks_plain_http_gets_no_answer(self):
        stand = Stand(self, tls=self.tls)
        conn = http.client.HTTPConnection("127.0.0.1", stand.api_port, timeout=5)
        with self.assertRaises((http.client.HTTPException, ConnectionError, OSError)):
            conn.request("GET", API, headers=UA)
            conn.getresponse()


def idf_python():
    try:
        return make_releases.FIX.python()
    except SystemExit:
        return None


@unittest.skipUnless(idf_python(), "no .embuild python env (espsecure)")
class MakeReleasesTest(unittest.TestCase):
    def test_the_fixture_releases_carry_their_faults_and_the_stand_in_lists_them(self):
        tmp = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, tmp)
        signer = make_releases.Signer(
            tmp, os.path.join(tmp, "dev.pem"), os.path.join(tmp, "dev.pub.pem")
        )
        signer.run(
            "generate_signing_key",
            "--version",
            "2",
            "--scheme",
            "rsa3072",
            signer.sign_key,
        )
        signer.run(
            "extract_public_key",
            "--version",
            "2",
            "--keyfile",
            signer.sign_key,
            signer.project_key,
        )
        out = os.path.join(tmp, "releases")
        tags = ["v0.2.1", "v0.2.2", "v0.2.3", "v0.3.0-rc.1"]
        argv = [
            "--out",
            out,
            "--only",
            ",".join(tags),
            "--sign-key",
            signer.sign_key,
            "--project-key",
            signer.project_key,
            "--a-size",
            "2000",
        ]
        with redirect_stdout(StringIO()):
            make_releases.main(argv)

        def manifest(tag):
            return json.loads(Path(out, tag, "manifest.json").read_text())

        self.assertEqual(manifest("v0.2.1")["board"], "other-board-v9")
        self.assertEqual(manifest("v0.2.2")["ota"]["data_generation"], 0)
        self.assertTrue(manifest("v0.3.0-rc.1")["prerelease"])
        self.assertEqual(manifest("v0.3.0-rc.1")["channel"], "preview")
        crashing = Path(out, "v0.2.3", "FIRMWARE.BIN").read_bytes()
        self.assertIn(make_releases.CRASH_WORD, crashing)
        self.assertNotIn(
            make_releases.CRASH_WORD,
            Path(out, "v0.2.2", "FIRMWARE.BIN").read_bytes(),
            "the control",
        )
        for tag in tags:
            self.assertEqual(manifest(tag)["signer"], "test")
            self.assertEqual(
                manifest(tag)["board"],
                "other-board-v9" if tag == "v0.2.1" else make_releases.M.BOARD,
            )
            sums = Path(out, tag, "SHA256SUMS").read_text()
            self.assertIn(
                hashlib.sha256(
                    Path(out, tag, "manifest.json").read_bytes()
                ).hexdigest(),
                sums,
                "the sums follow the edited manifest",
            )
        listed = releasefake.load_releases(out, set())
        self.assertEqual(
            [r["tag"] for r in listed], ["v0.3.0-rc.1", "v0.2.3", "v0.2.2", "v0.2.1"]
        )
        self.assertIn("FIRMWARE.BIN", listed[0]["files"])
        with (
            self.assertRaises(SystemExit),
            redirect_stdout(StringIO()),
            mock.patch("sys.stderr", StringIO()),
        ):
            make_releases.main(argv)  # the folders exist and --force is not given


if __name__ == "__main__":
    unittest.main()
