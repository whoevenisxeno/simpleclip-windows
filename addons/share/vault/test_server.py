"""python -m unittest -v test_server   (from this folder)"""

import contextlib
import gzip
import hashlib
import http.client
import io
import json
import os
import socket
import time
import tempfile
import threading
import unittest
from pathlib import Path
from urllib.parse import quote

import server

CLIP = b"\0\0\0\x18ftypmp42" + bytes(range(256)) * 400


class VaultTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name) / "v"
        self.run_cli("init", "--quota-gb", "0.001", "--url", "http://127.0.0.1:1")
        self.config(reserve_gb=0)
        self.keys = {name: self.add(name, role) for name, role in
                     [("ann", "member"), ("bob", "member"), ("root", "admin"), ("eve", "viewer")]}
        self.vault = server.Vault(self.root)
        # Tests that want server-made previews switch this on themselves.
        self.vault.ffmpeg = None
        self.http = server.Server(("127.0.0.1", 0), self.vault, quiet=True)
        threading.Thread(target=self.http.serve_forever, daemon=True).start()

    def tearDown(self):
        self.http.shutdown()
        self.http.server_close()
        self.vault.db.close()
        with contextlib.suppress(OSError):
            self.temp.cleanup()

    def run_cli(self, *args):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            server.main(["--root", str(self.root), *args])
        return out.getvalue()

    def config(self, **changes):
        path = self.root / "config.json"
        path.write_text(json.dumps({**json.loads(path.read_text()), **changes}))

    def add(self, name, role):
        return self.token_in(self.run_cli("add-user", name, "--role", role))

    def vault_key(self, name):
        return self.token_in(self.run_cli("new-key", name))

    def token_in(self, said):
        key = next(line for line in said.splitlines() if line.startswith("SCV1-"))
        raw = key.removeprefix("SCV1-")
        return json.loads(server.base64.urlsafe_b64decode(raw + "=" * (-len(raw) % 4)))["t"]

    def call(self, who, method, path, body=None, headers=None, token=None):
        conn = http.client.HTTPConnection(*self.http.server_address, timeout=10)
        head = {"Authorization": f"Bearer {token or self.keys.get(who, who)}", **(headers or {})}
        if isinstance(body, dict):
            body = json.dumps(body).encode()
        conn.request(method, path, body=body, headers=head)
        res = conn.getresponse()
        data = res.read()
        conn.close()
        if res.getheader("Content-Type") == "application/json":
            data = json.loads(data)
        return res.status, data

    def upload(self, who, folder, name, data=CLIP, sha=None):
        sha = sha or hashlib.sha256(data).hexdigest()
        status, got = self.call(who, "POST", "/v1/upload",
                                {"folder": folder, "name": name, "size": len(data), "sha256": sha})
        if status != 200:
            return status, got
        half = len(data) // 2
        for offset, chunk in ((0, data[:half]), (half, data[half:])):
            status, answer = self.call(who, "PUT", f"/v1/upload/{got['id']}?offset={offset}", chunk)
            self.assertEqual(status, 200, answer)
        return self.call(who, "POST", f"/v1/upload/{got['id']}/finish", {})

    def names(self, who, path):
        status, got = self.call(who, "GET", f"/v1/list?path={quote(path)}")
        self.assertEqual(status, 200, got)
        return [e["name"] for e in got["entries"]]

    def test_upload_list_download(self):
        self.assertEqual(self.upload("ann", "shared", "ace.mp4"), (200, {"name": "ace.mp4"}))
        self.assertEqual(self.upload("ann", "shared", "ace.mp4")[1], {"name": "ace-2.mp4"})
        self.assertEqual(self.names("bob", "shared"), ["ace-2.mp4", "ace.mp4"])
        status, data = self.call("bob", "GET", "/v1/file?path=shared/ace.mp4")
        self.assertEqual((status, data), (200, CLIP))
        self.assertEqual(self.call("ann", "GET", "/v1/info")[1]["used"], 2 * len(CLIP))

    # -- the web page

    def test_a_password_sign_in_never_counts_as_the_key_once_it_is_gone(self):
        self.config(web_page=True)
        self.set_password("ann", "correct horse")
        user = next(u for u in self.vault.users() if u["name"] == "ann")
        token = self.vault.open_session(user, False, "password")
        self.assertEqual(self.vault.account(user, token)["how"], "password")
        self.vault.close_session(token)
        self.assertEqual(self.vault.account(user, token)["how"], "password")
        self.assertEqual(self.vault.account(user, "")["how"], "key")

    def web(self, method, path, body=None, cookie=None, **headers):
        """As a browser: no key in a header, and the whole answer back."""
        conn = http.client.HTTPConnection(*self.http.server_address, timeout=10)
        head = {"Cookie": cookie} if cookie else {}
        if body is not None:
            head["Content-Type"] = "application/json"
        conn.request(method, path, body=None if body is None else json.dumps(body),
                     headers={**head, **{k.replace("_", "-"): v for k, v in headers.items()}})
        res = conn.getresponse()
        data = res.read()
        conn.close()
        return res.status, res.headers, data

    def sign_in(self, who, **headers):
        self.config(web_page=True)
        key = server.make_key("https://vault.example.com", self.keys[who])
        status, got, _ = self.web("POST", "/v1/web/login", {"key": f" {key}\n"}, **headers)
        self.assertEqual(status, 200)
        return got["Set-Cookie"]

    def test_the_web_page_is_off_until_the_owner_turns_it_on(self):
        self.assertEqual(self.web("GET", "/")[0], 401)
        self.assertEqual(self.web("POST", "/v1/web/login", {"key": self.keys["ann"]})[0], 401)
        self.run_cli("web-page", "on")
        status, headers, body = self.web("GET", "/")
        self.assertEqual((status, headers["Content-Type"]), (200, "text/html; charset=utf-8"))
        self.assertIn(b"SimpleClip", body)
        self.assertIn("default-src 'none'", headers["Content-Security-Policy"])
        self.assertNotIn("unsafe", headers["Content-Security-Policy"])
        zipped = self.web("GET", "/", Accept_Encoding="gzip")
        self.assertEqual(gzip.decompress(zipped[2]), body)
        self.assertEqual(self.web("GET", "/", If_None_Match=headers["ETag"])[0], 304)
        self.assertEqual(self.web("GET", "/config.json")[0], 404)
        self.assertEqual(self.web("GET", "/../users.json")[0], 404)
        self.run_cli("web-page", "off")
        self.assertEqual(self.web("GET", "/")[0], 401)

    def test_the_packed_web_page_matches_its_sources(self):
        folder = Path(server.__file__).parent / "web"
        self.assertTrue(server.WEB)
        for name, (_, packed) in server.WEB.items():
            source = (folder / name[1:]).read_bytes()
            if not name.endswith((".woff2", ".png")):
                source = source.replace(b"\r\n", b"\n")
            self.assertEqual(gzip.decompress(server.base64.b64decode(packed)), source, f"run web/build.py: {name}")

    def test_a_browser_signs_in_with_a_key_and_can_only_look(self):
        self.upload("ann", "shared", "ace.mp4")
        self.upload("bob", "mine", "secret.mp4")
        cookie = self.sign_in("ann")
        self.assertIn("HttpOnly", cookie)
        self.assertIn("SameSite=Strict", cookie)
        self.assertNotIn(self.keys["ann"], cookie)
        cookie = cookie.split(";")[0]
        self.assertEqual(json.loads(self.web("GET", "/v1/info", cookie=cookie)[2])["user"], "ann")
        listed = json.loads(self.web("GET", "/v1/all?path=shared", cookie=cookie)[2])["entries"]
        self.assertEqual([e["path"] for e in listed], ["ace.mp4"])
        self.assertEqual(json.loads(self.web("GET", "/v1/all?path=mine", cookie=cookie)[2])["entries"], [])
        status, headers, data = self.web("GET", "/v1/file?path=shared/ace.mp4&view=1", cookie=cookie, Range="bytes=4-7")
        self.assertEqual((status, data, headers["Content-Type"]), (206, b"ftyp", "video/mp4"))
        self.assertTrue(headers["Content-Disposition"].startswith("inline"))
        self.assertIn("max-age", headers["Cache-Control"])
        same = self.web("GET", "/v1/file?path=shared/ace.mp4&view=1", cookie=cookie, Range="bytes=4-7", If_Range=headers["ETag"])
        self.assertEqual(same[0], 206)
        other = self.web("GET", "/v1/file?path=shared/ace.mp4&view=1", cookie=cookie, Range="bytes=4-7", If_Range='"old"')
        self.assertEqual((other[0], other[2]), (200, CLIP))
        self.assertEqual(self.web("POST", "/v1/web/trouble", {"what": "x\ny" * 500}, cookie)[0], 200)
        self.assertEqual(self.web("POST", "/v1/web/trouble", {"what": "x"})[0], 401)
        status, headers, data = self.web("GET", "/v1/file?path=shared/ace.mp4", cookie=cookie)
        self.assertEqual((data, headers["Content-Type"]), (CLIP, "application/octet-stream"))
        self.assertTrue(headers["Content-Disposition"].startswith("attachment"))
        for method, path in (("POST", "/v1/delete"), ("POST", "/v1/mkdir"), ("POST", "/v1/upload"), ("POST", "/v1/settings"),
                             ("PUT", "/v1/sharing"), ("PUT", "/v1/thumb?path=shared/ace.mp4"), ("GET", "/v1/sharing")):
            body = None if method == "GET" else {"path": "shared/ace.mp4"}
            self.assertEqual(self.web(method, path, body, cookie)[0], 403, path)
        self.assertEqual(self.names("ann", "shared"), ["ace.mp4"])

    def test_other_files_are_never_shown_in_the_browser(self):
        self.config(other_files=True)
        self.upload("ann", "shared", "page.html", b"<script>alert(1)</script>")
        cookie = self.sign_in("ann").split(";")[0]
        _, headers, _ = self.web("GET", "/v1/file?path=shared/page.html&view=1", cookie=cookie)
        self.assertEqual(headers["Content-Type"], "application/octet-stream")
        self.assertTrue(headers["Content-Disposition"].startswith("attachment"))

    def test_a_sign_in_ends_with_the_key_the_sign_out_or_the_time(self):
        def works(cookie):
            return self.web("GET", "/v1/info", cookie=cookie)[0] == 200

        one, two, three = (self.sign_in("ann").split(";")[0] for _ in range(3))
        self.assertNotIn(one.split("=")[1], self.vault.sessions_path.read_text())
        # A restart keeps people signed in.
        again = server.Vault(self.root)
        self.assertEqual(again.session_user(two.split("=")[1])["name"], "ann")
        again.db.close()
        self.assertEqual(self.web("POST", "/v1/web/logout", {}, one)[0], 200)
        self.assertEqual([works(one), works(two), works(three)], [False, True, True])
        self.vault.sessions[server.token_hash(two.split("=")[1])]["ends"] = 1
        self.assertEqual([works(two), works(three)], [False, True])
        self.run_cli("new-key", "ann")
        self.assertFalse(works(three))
        bob = self.sign_in("bob").split(";")[0]
        self.assertTrue(works(bob))
        self.run_cli("web-page", "off")
        self.assertFalse(works(bob))
        for _ in range(server.MAX_SESSIONS + 5):
            self.vault.open_session(self.vault.login(self.keys["bob"]), True)
        self.assertEqual(sum(s["user"] == "bob" for s in self.vault.sessions.values()), server.MAX_SESSIONS)

    def test_signing_in_is_guarded(self):
        cookie = self.sign_in("ann", X_Forwarded_Proto="https")
        self.assertTrue(cookie.startswith("__Host-scvault="))
        self.assertIn("; Secure", cookie)
        # Plain HTTP through a tunnel: the page moves to HTTPS, a key is refused.
        status, headers, _ = self.web("GET", "/", X_Forwarded_Proto="http", Host="vault.example.com")
        self.assertEqual((status, headers["Location"]), (308, "https://vault.example.com/"))
        self.assertEqual(self.web("POST", "/v1/web/login", {"key": self.keys["ann"]}, X_Forwarded_Proto="http")[0], 403)
        # The kinds another site could send without asking first.
        self.assertEqual(self.web("POST", "/v1/web/login", {"key": self.keys["ann"]}, Content_Type="text/plain")[0], 415)
        # Opening the page without a sign-in is not a guess. A wrong key is.
        for _ in range(server.FAIL_LIMIT + 3):
            self.assertEqual(self.web("GET", "/v1/info")[0], 401)
        for bad in ("SCV1-nonsense", "SCV1-" + "A" * 3000, 5, None, "", *["guess"] * server.FAIL_LIMIT):
            last = self.web("POST", "/v1/web/login", {"key": bad})[0]
        self.assertEqual(last, 429)

    def set_password(self, name, text, *more):
        stdin, server.sys.stdin = server.sys.stdin, io.StringIO(text + "\r\n")
        try:
            return self.run_cli("set-password", name, *more)
        finally:
            server.sys.stdin = stdin

    def test_a_password_works_on_the_web_page_only(self):
        self.config(web_page=True)

        def enter(name, password):
            status, headers, _ = self.web("POST", "/v1/web/login", {"name": name, "password": password})
            return status, (headers["Set-Cookie"] or "").split(";")[0]

        def works(cookie):
            return self.web("GET", "/v1/info", cookie=cookie)[0] == 200

        self.assertEqual(enter("ann", "")[0], 401)
        with self.assertRaises(SystemExit):
            self.set_password("ann", "short")
        with self.assertRaises(SystemExit):
            self.set_password("nobody", "long enough")
        self.set_password("ann", "corr\u00e8ct horse")
        self.assertNotIn("horse", self.vault.users_path.read_text())
        self.assertIn("password", self.run_cli("status"))
        status, cookie = enter(" Ann ", "corr\u00e8ct horse")
        self.assertEqual(status, 200)
        self.assertEqual(json.loads(self.web("GET", "/v1/info", cookie=cookie)[2])["user"], "ann")
        for name, password in (("ann", "wrong one"), ("bob", "corr\u00e8ct horse"), ("nobody", "x"), (5, None), ("ann", "x" * 999)):
            self.assertEqual(enter(name, password)[0], 401)
        # The app's side takes keys only, and the key goes on working.
        self.assertEqual(self.call("ann", "GET", "/v1/info", token="corr-ct horse")[0], 401)
        self.assertEqual(self.call("ann", "GET", "/v1/info")[0], 200)
        by_key = self.sign_in("ann").split(";")[0]
        self.set_password("ann", "another one")
        self.assertEqual([works(cookie), works(by_key)], [False, True])
        cookie = enter("ann", "another one")[1]
        # A stolen key could have been used to set the password, so a new key ends both.
        self.assertIn("password", self.run_cli("new-key", "ann"))
        self.assertEqual([works(cookie), works(by_key), enter("ann", "another one")[0]], [False, False, 401])
        self.assertNotIn("password", self.vault.users()[0])
        self.keys["ann"] = self.vault_key("ann")
        by_key = self.sign_in("ann").split(";")[0]
        self.set_password("ann", "another one")
        cookie = enter("ann", "another one")[1]
        self.set_password("ann", "", "--remove")
        self.assertEqual([works(cookie), works(by_key), enter("ann", "another one")[0]], [False, True, 401])

    def test_people_manage_their_own_sign_in_on_the_web_page(self):
        def account(cookie):
            status, _, data = self.web("GET", "/v1/web/account", cookie=cookie)
            return json.loads(data) if status == 200 else status

        def post(cookie, what, body, **headers):
            return self.web("POST", f"/v1/web/{what}", body, cookie, **headers)[0]

        def enter(password):
            status, headers, _ = self.web("POST", "/v1/web/login", {"name": "ann", "password": password},
                                          User_Agent="Mozilla/5.0 (Linux; Android 14) Firefox/130 <b>")
            return (headers["Set-Cookie"] or "").split(";")[0] if status == 200 else status

        key, bob = (self.sign_in(who).split(";")[0] for who in ("ann", "bob"))
        for what in ("password", "signout", "other-files", "nonsense"):
            self.assertEqual(post(None, what, {}), 401)
        self.assertEqual(account(None), 401)
        self.assertEqual(post(key, "password", {"password": "made up one"}, Content_Type="text/plain"), 415)
        for bad in ({}, {"password": "short"}, {"password": 5}, {"password": "x" * 201}):
            self.assertEqual(post(key, "password", bad), 400)
        self.assertFalse(account(key)["password"])
        self.assertEqual(post(key, "password", {"password": "made up one"}), 200)
        one, two = enter("made up one"), enter("made up one")
        got = account(key)
        self.assertEqual((got["password"], got["how"], len(got["sessions"]), got["sessions"][0]["here"]), (True, "key", 3, True))
        self.assertEqual(got["sessions"][1]["browser"], "Firefox on Android")
        self.assertNotIn(self.vault.sessions[server.token_hash(one.split("=")[1])]["key"], json.dumps(got))
        # A password can be guessed, so it only watches: it can't lock out the key or see where else it is used.
        for what, body in (("password", {"password": "made up two"}), ("password", {"password": None}), ("signout", {}), ("other-files", {"other_files": True})):
            self.assertEqual(post(one, what, body), 403)
        self.assertEqual([(s["how"], s["here"]) for s in account(one)["sessions"]], [("password", True)])
        # Nobody reaches anyone else's sign-ins.
        theirs = account(bob)["sessions"][0]["id"]
        self.assertEqual(post(key, "signout", {"id": theirs}), 200)
        self.assertEqual([account(bob)["how"], account(one)["how"]], ["key", "password"])
        self.assertEqual(post(key, "signout", {"id": account(one)["sessions"][0]["id"]}), 200)
        self.assertEqual([account(one), account(two)["how"]], [401, "password"])
        self.assertEqual(post(key, "signout", {}), 200)
        self.assertEqual([account(two), len(account(key)["sessions"]), account(bob)["how"]], [401, 1, "key"])
        one = enter("made up one")
        self.assertEqual(post(key, "password", {"password": "made up two"}), 200)
        self.assertEqual([account(one), enter("made up one")], [401, 401])
        self.assertEqual(post(key, "password", {"password": None}), 200)
        self.assertEqual([enter("made up two"), account(key)["password"]], [401, False])

    def test_the_app_manages_the_web_sign_ins_with_its_key(self):
        def web():
            return self.call("ann", "GET", "/v1/info")[1]["web"]

        json_type = {"Content-Type": "application/json"}
        self.assertIsNone(web())
        self.sign_in("ann")
        self.assertEqual(web(), {"password": False, "sessions": 1})
        self.assertEqual(self.call("ann", "POST", "/v1/web/password", {"password": "made up one"}, json_type)[0], 200)
        self.assertEqual(web(), {"password": True, "sessions": 1})
        self.assertEqual(self.call("ann", "POST", "/v1/web/signout", {}, json_type)[0], 200)
        self.assertEqual(self.call("ann", "POST", "/v1/web/password", {"password": None}, json_type)[0], 200)
        self.assertEqual(web(), {"password": False, "sessions": 0})
        self.assertEqual(self.call("nobody", "POST", "/v1/web/signout", {}, json_type)[0], 401)

    def test_clips_are_tagged_on_the_web_page_with_the_key(self):
        self.upload("ann", "shared", "ace.mp4")
        self.call("ann", "POST", "/v1/meta", {"path": "shared/ace.mp4", "meta": {"note": "kept", "game": "Apex"}})
        ann, bob, root = (self.sign_in(who).split(";")[0] for who in ("ann", "bob", "root"))
        self.set_password("ann", "long enough")
        weak = self.web("POST", "/v1/web/login", {"name": "ann", "password": "long enough"})[1]["Set-Cookie"].split(";")[0]

        def tag(cookie, name, on=True, path="shared/ace.mp4", color=(1, 2, 3)):
            status, _, data = self.web("POST", "/v1/web/tag", {"path": path, "tag": {"name": name, "color": color}, "on": on}, cookie)
            return [t["name"] for t in json.loads(data)["tags"]] if status == 200 else status

        self.assertEqual([tag(None, "Funny"), tag(weak, "Funny"), tag(bob, "Funny")], [401, 403, 403])
        self.assertEqual([tag(ann, "Funny"), tag(root, "Clutch"), tag(ann, "Funny")], [["Funny"], ["Funny", "Clutch"], ["Clutch", "Funny"]])
        self.assertEqual([tag(ann, "Clutch", False), tag(ann, "Never there", False)], [["Funny"]] * 2)
        meta = self.call("ann", "GET", "/v1/list?path=shared")[1]["entries"][0]["meta"]
        self.assertEqual((meta["note"], meta["game"], meta["tags"]), ("kept", "Apex", [{"name": "Funny", "color": [1, 2, 3]}]))
        self.assertEqual([tag(ann, " "), tag(ann, "x", 1), tag(ann, "x", color=[1, 2]), tag(ann, "x", path="shared/no.mp4"), tag(ann, "x", path="../users.json")][:4], [400, 400, 400, 404])
        for n in range(server.MAX_TAGS - 1):
            tag(ann, f"t{n}")
        self.assertEqual(tag(ann, "one too many"), 400)

    def test_only_an_admin_with_the_key_allows_other_files_on_the_web_page(self):
        self.config(web_page=True)
        self.set_password("root", "long enough")
        by_password = self.web("POST", "/v1/web/login", {"name": "root", "password": "long enough"})[1]["Set-Cookie"].split(";")[0]
        for cookie, status in ((self.sign_in("ann"), 403), (by_password, 403), (self.sign_in("root"), 200)):
            self.assertFalse(self.vault.other_files_setting())
            self.assertEqual(self.web("POST", "/v1/web/other-files", {"other_files": True}, cookie.split(";")[0])[0], status)
        self.assertTrue(self.vault.other_files_setting())

    def test_guessing_at_one_name_from_many_addresses_is_slowed(self):
        self.config(web_page=True)
        self.set_password("ann", "long enough")
        for n in range(server.NAME_FAIL_LIMIT):
            self.http.throttle.fail("name:ann")
        self.assertEqual(self.web("POST", "/v1/web/login", {"name": "ann", "password": "long enough"})[0], 429)
        self.assertEqual(self.web("POST", "/v1/web/login", {"key": self.keys["ann"]})[0], 200)

    def test_owner_commands_leave_running_uploads_alone(self):
        part = self.vault.uploads_dir / "x.part"
        part.touch()
        self.run_cli("status")
        self.assertTrue(part.exists())
        self.vault.forget_unfinished()
        self.assertFalse(part.exists())

    def test_clip_length_comes_from_the_header(self):
        def box(kind, body):
            return (len(body) + 8).to_bytes(4, "big") + kind + body

        old = box(b"mvhd", bytes(12) + (1000).to_bytes(4, "big") + (33500).to_bytes(4, "big") + bytes(80))
        new = box(b"mvhd", b"\1" + bytes(19) + (600).to_bytes(4, "big") + (7200).to_bytes(8, "big") + bytes(80))
        path = self.root / "x.mp4"
        for data, seconds in ((box(b"ftyp", b"mp42") + box(b"moov", old), 33.5),
                              (box(b"ftyp", b"mp42") + box(b"mdat", bytes(999)) + box(b"moov", new), 12.0),
                              (CLIP, None), (b"", None), (b"\0" * 64, None), (box(b"moov", old)[:30], None),
                              (b"\0\0\0\1free" + b"\xff" * 8, None)):
            path.write_bytes(data)
            self.assertEqual(server.clip_seconds(path), seconds)

    def test_wrong_keys_are_refused_and_slowed(self):
        statuses = [self.call("nobody", "GET", "/v1/info")[0] for _ in range(server.FAIL_LIMIT + 2)]
        self.assertEqual(statuses[0], 401)
        self.assertEqual(statuses[-1], 429)

    def test_removing_a_user_takes_effect_at_once(self):
        self.assertEqual(self.call("bob", "GET", "/v1/info")[0], 200)
        self.run_cli("remove-user", "bob")
        self.assertEqual(self.call("bob", "GET", "/v1/info")[0], 401)

    def test_a_reused_name_does_not_inherit_private_files(self):
        self.upload("bob", "mine", "secret.mp4")
        self.run_cli("remove-user", "bob")
        with self.assertRaises(SystemExit):
            self.add("bob", "member")
        self.assertIn("SCV1-", self.run_cli("add-user", "bob", "--reuse-folder"))

    def test_keys_are_not_stored(self):
        stored = (self.root / "users.json").read_text()
        for token in self.keys.values():
            self.assertNotIn(token, stored)

    def test_paths_cannot_escape(self):
        for path in ["../", "shared/../..", "shared/..%2f..", "private/ann", "shared/.hidden",
                     "/etc/passwd", "shared/a\\..\\..", "mine/../shared", "shared/CON", ""]:
            status, _ = self.call("ann", "GET", f"/v1/list?path={path}")
            self.assertIn(status, (400, 404), path)
        for folder, name in [("shared", "../x.mp4"), ("shared/..", "x.mp4"), ("shared", "a/b.mp4")]:
            self.assertIn(self.upload("ann", folder, name)[0], (400, 404))
        self.assertEqual(self.call("ann", "POST", "/v1/delete", {"path": "shared"})[0], 400)

    def test_private_folders_are_private(self):
        self.assertEqual(self.upload("ann", "mine", "secret.mp4")[0], 200)
        self.assertEqual(self.names("ann", "mine"), ["secret.mp4"])
        self.assertEqual(self.names("bob", "mine"), [])
        self.assertEqual(self.names("root", "mine"), [])
        self.assertEqual(self.call("bob", "GET", "/v1/file?path=mine/secret.mp4")[0], 404)
        self.assertEqual(self.call("eve", "GET", "/v1/list?path=mine")[0], 403)

    def test_members_only_change_their_own_things(self):
        self.upload("ann", "shared", "ann.mp4")
        self.assertEqual(self.call("bob", "POST", "/v1/delete", {"path": "shared/ann.mp4"})[0], 403)
        self.assertEqual(self.call("bob", "POST", "/v1/rename",
                                   {"path": "shared/ann.mp4", "name": "x.mp4"})[0], 403)
        self.assertEqual(self.call("root", "POST", "/v1/delete", {"path": "shared/ann.mp4"})[0], 200)
        self.assertEqual(len(list((self.root / "trash").rglob("ann.mp4"))), 1)

    def test_a_folder_with_someone_elses_clip_stays(self):
        self.call("ann", "POST", "/v1/mkdir", {"path": "shared/ann stuff"})
        self.upload("bob", "shared/ann stuff", "bob.mp4")
        gone = {"path": "shared/ann stuff"}
        self.assertEqual(self.call("ann", "POST", "/v1/delete", gone)[0], 403)
        self.assertEqual(self.call("bob", "POST", "/v1/delete", gone)[0], 403)
        self.assertEqual(self.call("ann", "POST", "/v1/rename", {**gone, "name": "new"})[0], 403)

    def test_renaming_a_folder_keeps_its_contents(self):
        self.call("ann", "POST", "/v1/mkdir", {"path": "shared/a"})
        self.upload("ann", "shared/a", "one.mp4")
        self.assertEqual(self.call("ann", "POST", "/v1/rename", {"path": "shared/a", "name": "b"})[0], 200)
        self.assertEqual(self.names("ann", "shared/b"), ["one.mp4"])
        self.assertEqual(self.call("ann", "POST", "/v1/rename",
                                   {"path": "shared/b/one.mp4", "name": "one.exe"})[0], 400)

    def test_viewers_cannot_write(self):
        self.assertEqual(self.upload("eve", "shared", "a.mp4")[0], 403)
        self.assertEqual(self.call("eve", "POST", "/v1/mkdir", {"path": "shared/a"})[0], 403)

    def test_only_real_media_gets_in(self):
        self.assertEqual(self.upload("ann", "shared", "tool.exe")[0], 415)
        self.assertEqual(self.upload("ann", "shared", "tool.mp4", b"MZ" + bytes(100))[0], 415)
        self.assertEqual(self.upload("ann", "shared", "bad.mp4", sha="0" * 64)[0], 422)
        self.assertEqual(self.names("ann", "shared"), [])
        self.assertEqual(list((self.root / "uploads").iterdir()), [])

    def test_other_files_are_off_until_the_owner_allows_them(self):
        note = b"just some text, not a clip"
        status, got = self.upload("ann", "shared", "notes.txt", note)
        self.assertEqual(status, 415, got)
        status, info = self.call("ann", "GET", "/v1/info")
        self.assertFalse(info["other_files"])
        self.assertNotIn("other_files_setting", info)
        self.assertIn("files", info["features"])
        # Only an admin can change it, and no restart is needed.
        self.assertEqual(self.call("ann", "POST", "/v1/settings", {"other_files": True})[0], 403)
        self.assertEqual(self.call("root", "POST", "/v1/settings", {"other_files": "yes"})[0], 400)
        self.assertEqual(self.call("root", "POST", "/v1/settings", {"other_files": True})[0], 200)
        self.assertTrue(self.call("root", "GET", "/v1/info")[1]["other_files_setting"])
        status, got = self.upload("ann", "shared", "notes.txt", note)
        self.assertEqual(status, 200, got)
        self.assertEqual(self.call("ann", "GET", "/v1/info")[1]["other_files"], True)
        # Viewers still only look.
        self.assertFalse(self.call("eve", "GET", "/v1/info")[1]["other_files"])
        self.assertEqual(self.upload("eve", "shared", "more.txt", note)[0], 403)

    def test_other_files_download_as_plain_attachments_and_get_no_preview(self):
        self.call("root", "POST", "/v1/settings", {"other_files": True})
        page = b"<html><script>alert(1)</script></html>"
        self.assertEqual(self.upload("ann", "shared", "page.html", page)[0], 200)
        self.assertEqual(self.upload("ann", "shared", "README", b"no extension")[0], 200)
        self.assertEqual(self.upload("ann", "shared", "README", b"again")[1]["name"], "README-2")
        listing = self.call("bob", "GET", "/v1/list?path=shared")[1]["entries"]
        by_name = {e["name"]: e for e in listing}
        self.assertTrue(by_name["page.html"]["other"])
        self.assertFalse(by_name["page.html"]["thumb"])
        self.assertIn("README", by_name)
        conn = http.client.HTTPConnection(*self.http.server_address, timeout=10)
        conn.request("GET", "/v1/file?path=shared/page.html",
                     headers={"Authorization": f"Bearer {self.keys['bob']}"})
        res = conn.getresponse()
        body = res.read()
        conn.close()
        self.assertEqual(body, page)
        self.assertEqual(res.getheader("Content-Type"), "application/octet-stream")
        self.assertEqual(res.getheader("X-Content-Type-Options"), "nosniff")
        self.assertTrue(res.getheader("Content-Disposition").startswith("attachment"))
        # No picture can be put on it, and no preview is made for it.
        picture = b"\x89PNG\r\n\x1a\n" + bytes(20)
        self.assertEqual(self.call("ann", "PUT", "/v1/thumb?path=shared/page.html", picture)[0], 404)
        self.assertNotIn("shared/page.html", self.vault.missing_previews())

    def test_a_clip_is_still_checked_when_other_files_are_allowed(self):
        self.call("root", "POST", "/v1/settings", {"other_files": True})
        self.assertEqual(self.upload("ann", "shared", "fake.mp4", b"this is not a video at all")[0], 415)

    def test_a_person_can_be_given_or_denied_other_files_on_their_own(self):
        note = b"hello there"
        self.run_cli("other-files", "on", "--user", "ann")
        self.assertEqual(self.upload("ann", "shared", "a.txt", note)[0], 200)
        self.assertEqual(self.upload("bob", "shared", "b.txt", note)[0], 415)
        self.call("root", "POST", "/v1/settings", {"other_files": True})
        self.run_cli("other-files", "off", "--user", "bob")
        self.assertEqual(self.upload("bob", "shared", "b.txt", note)[0], 415)
        self.run_cli("other-files", "default", "--user", "bob")
        self.assertEqual(self.upload("bob", "shared", "b.txt", note)[0], 200)
        self.run_cli("other-files", "off")
        self.assertFalse(self.call("root", "GET", "/v1/info")[1]["other_files_setting"])

    def test_other_files_keep_their_type_when_renamed(self):
        self.call("root", "POST", "/v1/settings", {"other_files": True})
        self.upload("ann", "shared", "notes.txt", b"words")
        self.assertEqual(self.call("ann", "POST", "/v1/rename",
                                   {"path": "shared/notes.txt", "name": "todo.exe"})[0], 400)
        self.assertEqual(self.call("ann", "POST", "/v1/rename",
                                   {"path": "shared/notes.txt", "name": "todo.TXT"})[0], 200)

    def test_the_quota_holds_even_for_uploads_in_flight(self):
        big = {"folder": "shared", "name": "a.mp4", "size": 700_000, "sha256": "0" * 64}
        self.assertEqual(self.call("ann", "POST", "/v1/upload", big)[0], 200)
        self.assertEqual(self.call("bob", "POST", "/v1/upload", big)[0], 507)

    def test_a_chunk_cannot_overrun_or_be_hijacked(self):
        body = {"folder": "shared", "name": "a.mp4", "size": 20, "sha256": "0" * 64}
        upload_id = self.call("ann", "POST", "/v1/upload", body)[1]["id"]
        url = f"/v1/upload/{upload_id}?offset=0"
        self.assertEqual(self.call("ann", "PUT", url, bytes(21))[0], 413)
        self.assertEqual(self.call("bob", "PUT", url, bytes(20))[0], 404)
        self.assertEqual(self.call("ann", "PUT", f"/v1/upload/{upload_id}?offset=18", bytes(5))[0], 413)
        self.assertEqual(self.call("ann", "PUT", f"/v1/upload/{upload_id}?offset=5", bytes(5))[0], 200)
        # Nothing may be written over what has already arrived. The very same
        # piece again means its answer got lost, so that is a success.
        self.assertEqual(self.call("ann", "PUT", f"/v1/upload/{upload_id}?offset=5", b"other")[0], 200)
        self.assertEqual(self.vault.uploads[upload_id]["part"].read_bytes(), bytes(10))
        self.assertEqual(self.vault.uploads[upload_id]["done"], 5)
        for offset, length in ((5, 4), (3, 3), (9, 4), (0, 20)):
            got = self.call("ann", "PUT", f"/v1/upload/{upload_id}?offset={offset}", bytes(length))
            self.assertEqual(got[0], 409, (offset, length))
        self.assertEqual(self.call("ann", "POST", f"/v1/upload/{upload_id}/finish", {})[0], 409)

    def test_pieces_may_arrive_out_of_order_and_together(self):
        data = CLIP
        body = {"folder": "shared", "name": "p.mp4", "size": len(data),
                "sha256": hashlib.sha256(data).hexdigest()}
        status, got = self.call("ann", "POST", "/v1/upload", body)
        self.assertEqual((status, got["pieces"]), (200, 4))
        step = len(data) // 7 + 1
        results = []

        def put(at):
            for _ in range(200):
                status = self.call("ann", "PUT", f"/v1/upload/{got['id']}?offset={at}",
                                   data[at:at + step])[0]
                # More than four at once are told to wait.
                if status != 409:
                    break
                time.sleep(0.02)
            results.append(status)

        threads = [threading.Thread(target=put, args=(at,))
                   for at in reversed(range(0, len(data), step))]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join()
        self.assertEqual(results, [200] * len(threads))
        status, saved = self.call("ann", "POST", f"/v1/upload/{got['id']}/finish", {})
        self.assertEqual(status, 200, saved)
        self.assertEqual(self.names("ann", "shared"), ["p.mp4"])

    def cut_off_piece(self):
        """An upload whose only piece stopped half way, with the line still open."""
        body = {"folder": "shared", "name": "p.mp4", "size": len(CLIP),
                "sha256": hashlib.sha256(CLIP).hexdigest()}
        upload_id = self.call("ann", "POST", "/v1/upload", body)[1]["id"]
        line = socket.create_connection(self.http.server_address, timeout=5)
        self.addCleanup(line.close)
        self.line = line
        line.sendall(f"PUT /v1/upload/{upload_id}?offset=0 HTTP/1.1\r\nHost: v\r\n"
                     f"Authorization: Bearer {self.keys['ann']}\r\n"
                     f"Content-Length: {len(CLIP)}\r\n\r\n".encode() + CLIP[:1000])
        for _ in range(100):
            if self.vault.uploads[upload_id]["busy"]:
                return upload_id
            time.sleep(0.02)
        self.fail("the piece never began")

    def test_a_piece_sent_again_after_the_line_went_dead_takes_over(self):
        upload_id = self.cut_off_piece()
        if os.name == "nt":
            # Windows does not wake a reader whose socket is shut down here.
            hang_up, server.hang_up = server.hang_up, lambda _: self.line.close()
            self.addCleanup(setattr, server, "hang_up", hang_up)
        began = time.monotonic()
        self.assertEqual(self.call("ann", "PUT", f"/v1/upload/{upload_id}?offset=0", CLIP)[0], 200)
        self.assertLess(time.monotonic() - began, 5)
        self.assertEqual(self.call("ann", "POST", f"/v1/upload/{upload_id}/finish", {})[0], 200)
        self.assertEqual(self.call("ann", "GET", "/v1/file?path=shared/p.mp4")[1], CLIP)

    def test_a_piece_whose_first_try_hangs_on_is_told_apart_from_a_wrong_one(self):
        upload_id = self.cut_off_piece()
        hang_up, server.hang_up = server.hang_up, lambda _: None
        self.addCleanup(setattr, server, "hang_up", hang_up)
        wait, server.PIECE_HANDOVER = server.PIECE_HANDOVER, 0.1
        self.addCleanup(setattr, server, "PIECE_HANDOVER", wait)
        self.assertEqual(self.call("ann", "PUT", f"/v1/upload/{upload_id}?offset=0", CLIP),
                         (409, {"error": server.STILL_ARRIVING}))

    def test_members_sharing_now_are_listed_to_the_others_only_for_a_while(self):
        code = "SC1-" + "A" * 60
        other = "SC1-" + "B" * 60
        self.assertEqual(self.call("ann", "PUT", "/v1/sharing", {"code": code})[0], 200)
        self.assertEqual(self.call("bob", "PUT", "/v1/sharing", {"code": other})[0], 200)
        got = self.call("bob", "GET", "/v1/sharing")[1]
        self.assertEqual(got, {"friends": [{"user": "ann", "code": code}]})
        for bad in ("", "SC1-short", "SC1-" + "A" * 700, "SC1-" + "<" * 60, 7, None):
            self.assertEqual(self.call("ann", "PUT", "/v1/sharing", {"code": bad})[0], 400, bad)
        self.assertEqual(self.call("ann", "DELETE", "/v1/sharing")[0], 200)
        self.assertEqual(self.call("bob", "GET", "/v1/sharing")[1], {"friends": []})
        # Silence for too long counts as gone.
        self.call("ann", "PUT", "/v1/sharing", {"code": code})
        kept, at = self.vault.sharing["ann"]
        self.vault.sharing["ann"] = (kept, at - server.SHARING_SECONDS - 1)
        self.assertEqual(self.call("bob", "GET", "/v1/sharing")[1], {"friends": []})

    def test_a_tunnel_that_was_reached_over_plain_http_is_refused(self):
        def ask(proto):
            auth = f"Host: v\r\nAuthorization: Bearer {self.keys['ann']}\r\nConnection: close\r\n"
            extra = f"X-Forwarded-Proto: {proto}\r\n" if proto else ""
            return self.raw(f"GET /v1/info HTTP/1.1\r\n{auth}{extra}\r\n")

        for fine in (None, "https"):
            got = ask(fine)
            self.assertTrue(got.startswith(b"HTTP/1.1 200"), got[:80])
            self.assertIn(b"Strict-Transport-Security: max-age=31536000", got)
        got = ask("HTTP")
        self.assertTrue(got.startswith(b"HTTP/1.1 403"), got[:80])
        self.assertIn(b"https address", got)

    def raw(self, text):
        """Everything the server sends back on one connection."""
        with socket.create_connection(self.http.server_address, timeout=5) as conn:
            conn.sendall(text.encode())
            got = b""
            while True:
                block = conn.recv(65536)
                if not block:
                    return got
                got += block

    def test_nothing_hidden_in_a_body_runs_as_a_second_request(self):
        hidden = "GET /v1/info HTTP/1.1\r\nHost: v\r\nX-Pad: "
        auth = f"Host: v\r\nAuthorization: Bearer {self.keys['ann']}\r\n"
        size = f"Content-Length: {len(hidden)}\r\n"
        cases = [
            f"GET /v1/info HTTP/1.1\r\n{auth}{size}\r\n{hidden}",
            f"GET /v1/list?path=shared HTTP/1.1\r\n{auth}{size}\r\n{hidden}",
            f"DELETE /v1/upload/{'0' * 32} HTTP/1.1\r\n{auth}{size}\r\n{hidden}",
            f"POST /v1/nothing HTTP/1.1\r\n{auth}{size}\r\n{hidden}",
            f"GET /v1/info HTTP/1.1\r\n{auth}Content-Length: 0\r\n{size}\r\n{hidden}",
            f"GET /v1/info HTTP/1.1\r\n{auth}Transfer-Encoding: chunked\r\n\r\n0\r\n\r\n{hidden}",
            f"GET /v1/info HTTP/1.1\r\n{auth}Transfer-Encoding:\r\n\r\n{hidden}",
            f"GET /v1/info HTTP/1.1\r\n{auth}X-Odd : 1\r\n{size}\r\n{hidden}",
            f"GET /v1/info HTTP/1.1\r\n{auth}Content-Length : {len(hidden)}\r\n\r\n{hidden}",
        ]
        for case in cases:
            answer = self.raw(case + "\r\n\r\n")
            self.assertEqual(answer.count(b"HTTP/1.1 "), 1, (case, answer))
            self.assertIn(b"Connection: close", answer)

    def test_an_answer_that_breaks_off_is_not_followed_by_another(self):
        self.upload("ann", "shared", "a.mp4")
        real_audit = server.Handler.audit

        def broken(handler, who, text):
            raise ValueError("trouble once the answer is on its way")

        server.Handler.audit = broken
        self.addCleanup(setattr, server.Handler, "audit", real_audit)
        with contextlib.redirect_stderr(io.StringIO()):
            answer = self.raw(f"GET /v1/file?path=shared/a.mp4 HTTP/1.1\r\nHost: v\r\n"
                              f"Authorization: Bearer {self.keys['ann']}\r\n\r\n")
        self.assertEqual(answer.count(b"HTTP/1.1 "), 1)
        self.assertTrue(answer.endswith(CLIP))

    def test_odd_digits_are_refused(self):
        upload = self.call("ann", "POST", "/v1/upload", {"folder": "shared", "name": "a.mp4", "size": len(CLIP),
                                                            "sha256": "0" * 64})[1]["id"]
        for offset in ("%C2%B2", "9" * 5000, "-1", ""):
            status, _ = self.call("ann", "PUT", f"/v1/upload/{upload}?offset={offset}", CLIP)
            self.assertEqual(status, 400, offset[:20])

    def test_a_code_with_a_line_break_is_refused(self):
        code = "SC1-" + "a" * 60
        self.assertEqual(self.call("ann", "PUT", "/v1/sharing", {"code": code + "\n"})[0], 400)
        self.assertEqual(self.call("ann", "PUT", "/v1/sharing", {"code": code})[0], 200)

    def test_a_settings_file_that_cannot_be_written_leaves_the_old_one_alone(self):
        path = self.root / "config.json"
        before = path.read_bytes()
        with self.assertRaises(TypeError):
            server.write_json(path, {"a": object()})
        self.assertEqual(path.read_bytes(), before)
        self.assertEqual([p.name for p in self.root.iterdir() if "tmp" in p.name], [])

    def test_a_repeated_long_name_can_still_be_deleted(self):
        for long in ["a" * 116 + ".mp4", "\u00e8" * 112 + ".mp4"]:
            first = self.upload("ann", "shared", long)
            second = self.upload("ann", "shared", long)
            self.assertEqual((first[0], second[0]), (200, 200), (first, second))
            for saved in (first[1]["name"], second[1]["name"]):
                self.assertEqual(
                    self.call("root", "POST", "/v1/delete", {"path": f"shared/{saved}"})[0], 200, saved)
        self.assertEqual(self.names("ann", "shared"), [])

    def post(self, who, path, body):
        return self.call(who, "POST", path, body)[0]

    def entries(self, who, route, path):
        status, got = self.call(who, "GET", f"/v1/{route}?path={quote(path)}")
        self.assertEqual(status, 200, got)
        return got["entries"]

    def test_notes_bookmarks_and_game_travel_with_a_clip(self):
        meta = {"note": "1v3 on B\nclip it", "game": "Valorant", "taken": 1700000000,
                "tags": [{"name": "Clutch", "color": [48, 209, 88]}, {"name": "x", "color": "red"}],
                "evil": "dropped"}
        body = {"folder": "shared", "name": "a.mp4", "size": len(CLIP),
                "sha256": hashlib.sha256(CLIP).hexdigest(), "meta": meta}
        upload_id = self.call("ann", "POST", "/v1/upload", body)[1]["id"]
        self.assertEqual(self.call("ann", "PUT", f"/v1/upload/{upload_id}?offset=0", CLIP)[0], 200)
        self.assertEqual(self.post("ann", f"/v1/upload/{upload_id}/finish", {}), 200)
        got = self.entries("bob", "list", "shared")[0]["meta"]
        self.assertEqual(got["tags"], [{"name": "Clutch", "color": [48, 209, 88]}])
        self.assertEqual((got["game"], got["taken"], "evil" in got), ("Valorant", 1700000000, False))
        self.assertEqual(self.post("bob", "/v1/meta", {"path": "shared/a.mp4", "meta": {}}), 403)
        self.assertEqual(self.post("ann", "/v1/meta", {"path": "shared/a.mp4", "meta": {"note": "new"}}), 200)
        self.assertEqual(self.entries("bob", "list", "shared")[0]["meta"], {"note": "new"})

    def test_previews(self):
        self.upload("ann", "shared", "a.mp4")
        png = b"\x89PNG\r\n\x1a\n" + bytes(50)
        url = "/v1/thumb?path=shared/a.mp4"
        self.assertEqual(self.call("ann", "GET", url)[0], 404)
        self.assertEqual(self.call("bob", "PUT", url, png)[0], 403)
        self.assertEqual(self.call("ann", "PUT", url, b"<html>")[0], 415)
        self.assertEqual(self.call("ann", "PUT", url, png + bytes(server.MAX_THUMB))[0], 413)
        self.assertEqual(self.call("ann", "PUT", url, png)[0], 200)
        self.assertEqual(self.call("eve", "GET", url), (200, png))
        self.assertTrue(self.entries("bob", "list", "shared")[0]["thumb"])
        self.upload("ann", "mine", "secret.mp4")
        self.assertEqual(self.call("bob", "GET", "/v1/thumb?path=mine/secret.mp4")[0], 404)

    def ranged(self, who, spec, path="shared/a.mp4"):
        conn = http.client.HTTPConnection(*self.http.server_address, timeout=10)
        conn.request("GET", f"/v1/file?path={path}",
                     headers={"Authorization": f"Bearer {self.keys[who]}", "Range": spec})
        res = conn.getresponse()
        got = (res.status, res.read(), res.getheader("Content-Range"))
        conn.close()
        return got

    def test_part_of_a_clip_can_be_watched(self):
        self.upload("ann", "shared", "a.mp4")
        size = len(CLIP)
        self.assertEqual(self.ranged("bob", "bytes=0-9"), (206, CLIP[:10], f"bytes 0-9/{size}"))
        self.assertEqual(self.ranged("eve", "bytes=100-")[1], CLIP[100:])
        self.assertEqual(self.ranged("bob", "bytes=-5")[1], CLIP[-5:])
        self.assertEqual(self.ranged("bob", f"bytes=5-{size * 9}")[1], CLIP[5:])
        for bad in (f"bytes={size}-", "bytes=9-2"):
            self.assertEqual(self.ranged("bob", bad)[0], 416, bad)
        # Anything stranger than one simple range gets the whole file.
        for odd in ("bytes=0-1,5-9", "items=0-3", "bytes=-"):
            self.assertEqual(self.ranged("bob", odd)[:2], (200, CLIP), odd)
        self.upload("ann", "mine", "secret.mp4")
        self.assertEqual(self.ranged("bob", "bytes=0-9", "mine/secret.mp4")[0], 404)

    def test_a_preview_that_cannot_be_made_smaller_is_not_tried_again(self):
        calls = []
        self.vault.ffmpeg = "ffmpeg"
        self.vault.run_ffmpeg = lambda *a, **k: calls.append(a) or b""
        (self.vault.thumbs / "broken").write_bytes(b"\x89PNG\r\n\x1a\nnot really")
        self.config(web_page=True)
        for _ in range(3):
            self.vault.make_missing_previews()
        self.assertEqual(len(calls), 1)

    def test_cleaning_up_survives_files_that_vanish_meanwhile(self):
        (self.vault.thumbs / "a.tmp").write_bytes(b"x")
        bin_dir = self.vault.trash / "1-abcd"
        bin_dir.mkdir()
        (bin_dir / "a.mp4").write_bytes(CLIP)
        stat, seen = Path.stat, []

        def gone(path, **options):
            if path.name in ("a.tmp", "a.mp4"):
                seen.append(path.name)
                raise FileNotFoundError(path)
            return stat(path, **options)

        Path.stat = gone
        try:
            self.vault.clean()
        finally:
            Path.stat = stat
        self.assertIn("a.tmp", seen)

    def test_the_server_makes_a_missing_preview_once(self):
        self.upload("ann", "shared", "a.mp4")
        png = b"\x89PNG\r\n\x1a\nmade here"
        calls = []

        def fake(source, ext):
            calls.append((Path(source).name, ext))
            return png

        self.vault.ffmpeg, self.vault.picture_of = "ffmpeg", fake
        self.assertTrue(self.entries("bob", "list", "shared")[0]["thumb"])
        self.assertEqual(self.vault.make_missing_previews(), 1)
        for _ in range(2):
            self.assertEqual(self.call("bob", "GET", "/v1/thumb?path=shared/a.mp4"), (200, png))
        self.assertEqual(calls, [("a.mp4", "mp4")])

    def test_a_clip_no_picture_can_come_from_is_not_retried(self):
        self.upload("ann", "shared", "a.mp4")
        calls = []
        self.vault.ffmpeg = "ffmpeg"
        self.vault.picture_of = lambda *a: calls.append(a)
        for _ in range(3):
            self.assertEqual(self.call("bob", "GET", "/v1/thumb?path=shared/a.mp4")[0], 404)
        self.assertEqual(len(calls), 1)
        self.assertFalse(self.entries("bob", "list", "shared")[0]["thumb"])

    def test_the_preview_command_pins_the_reader_and_the_protocol(self):
        seen = []
        original = server.subprocess.run

        def spy(command, **options):
            seen.append(command)
            raise OSError("not run here")

        server.subprocess.run = spy
        try:
            self.vault.ffmpeg = "ffmpeg"
            self.assertIsNone(self.vault.picture_of(Path("x.mp4"), "mp4"))
        finally:
            server.subprocess.run = original
        command = seen[0]
        self.assertEqual(command[command.index("-protocol_whitelist") + 1], "file")
        self.assertEqual(command[command.index("-f") + 1], "mov")
        self.assertLess(command.index("-f"), command.index("-i"))

    def test_the_whole_tree_in_one_go(self):
        self.post("ann", "/v1/mkdir", {"path": "shared/a"})
        self.upload("ann", "shared/a", "deep.mp4")
        self.upload("ann", "mine", "secret.mp4")
        self.assertEqual([e["path"] for e in self.entries("bob", "all", "shared")], ["a", "a/deep.mp4"])
        self.assertEqual(self.entries("bob", "all", "mine"), [])

    def test_moving_between_folders_follows_the_same_rules(self):
        self.post("ann", "/v1/mkdir", {"path": "shared/best"})
        self.upload("ann", "shared", "a.mp4")
        move = lambda who, path, folder: self.post(who, "/v1/move", {"path": path, "folder": folder})
        self.assertEqual(move("bob", "shared/a.mp4", "shared/best"), 403)
        self.assertEqual(move("ann", "shared/a.mp4", "shared/best"), 200)
        self.assertEqual(self.names("bob", "shared/best"), ["a.mp4"])
        self.assertEqual(move("ann", "shared/best", "shared/best"), 409)
        self.assertEqual(move("ann", "shared/best/a.mp4", "mine"), 200)
        self.assertEqual(self.names("bob", "shared/best"), [])
        self.assertEqual(self.names("ann", "mine"), ["a.mp4"])
        for folder in ("private/bob", "shared/..", "../x"):
            self.assertIn(move("ann", "mine/a.mp4", folder), (400, 404))
        self.assertEqual(move("eve", "shared/best", "shared"), 403)

    def test_a_copy_belongs_to_whoever_made_it_and_uses_space(self):
        self.upload("ann", "shared", "a.mp4")
        copy = {"path": "shared/a.mp4", "folder": "mine"}
        self.assertEqual(self.post("bob", "/v1/copy", copy), 200)
        self.assertEqual(self.entries("bob", "list", "mine")[0]["owner"], "bob")
        self.assertEqual(self.call("bob", "GET", "/v1/info")[1]["user_used"], len(CLIP))
        self.config(quota_gb=0.0000001)
        self.vault.config["quota_gb"] = 0.0000001
        self.assertEqual(self.post("bob", "/v1/copy", copy), 507)

    def test_a_long_copy_holds_its_space_and_leaves_the_vault_free(self):
        self.upload("ann", "shared", "a.mp4")
        go, begun, original = threading.Event(), threading.Event(), server.shutil.copyfileobj

        def slow(*args):
            begun.set()
            go.wait(10)
            return original(*args)

        server.shutil.copyfileobj = slow
        self.addCleanup(setattr, server.shutil, "copyfileobj", original)
        got = []
        copy = {"path": "shared/a.mp4", "folder": "mine"}
        thread = threading.Thread(target=lambda: got.append(self.post("bob", "/v1/copy", copy)))
        thread.start()
        try:
            self.assertTrue(begun.wait(5))
            self.assertEqual(self.names("ann", "shared"), ["a.mp4"])
            self.assertEqual(self.names("bob", "mine"), [])
            self.vault.config["quota_gb"] = 2.5 * len(CLIP) / server.GB
            self.assertEqual(self.post("ann", "/v1/copy", copy), 507)
            # The clip may go while it is being copied. The copy is still whole.
            if server.os.name != "nt":
                self.assertEqual(self.post("ann", "/v1/delete", {"path": "shared/a.mp4"}), 200)
        finally:
            go.set()
            thread.join()
        self.assertEqual(got, [200])
        self.assertEqual(self.call("bob", "GET", "/v1/file?path=mine/a.mp4")[1], CLIP)
        self.assertEqual((self.vault.copies, list(self.vault.uploads_dir.iterdir())), ({}, []))

    def test_forwarded_address_is_trusted_only_from_loopback(self):
        for _ in range(server.FAIL_LIMIT):
            self.call("nobody", "GET", "/v1/info", headers={"CF-Connecting-IP": "203.0.113.5"})
        self.assertEqual(self.call("ann", "GET", "/v1/info")[0], 200)
        blocked = self.call("ann", "GET", "/v1/info", headers={"CF-Connecting-IP": "203.0.113.5"})
        self.assertEqual(blocked[0], 429)

    def test_a_part_of_a_clip_still_names_the_whole_for_checking(self):
        self.upload("ann", "shared", "a.mp4")
        conn = http.client.HTTPConnection(*self.http.server_address, timeout=10)
        conn.request("GET", "/v1/file?path=shared/a.mp4",
                     headers={"Authorization": f"Bearer {self.keys['bob']}", "Range": "bytes=10-19"})
        res = conn.getresponse()
        res.read()
        conn.close()
        self.assertEqual(res.status, 206)
        self.assertEqual(res.getheader("X-SHA256"), hashlib.sha256(CLIP).hexdigest())
        self.assertEqual(res.getheader("X-Size"), str(len(CLIP)))

    def test_an_app_can_tell_this_vault_at_a_lan_address_before_sending_its_key(self):
        # No key needed, and the answer is useless without knowing the id.
        nonce = "ab" * 16
        conn = http.client.HTTPConnection(*self.http.server_address, timeout=10)
        conn.request("GET", f"/v1/hello?nonce={nonce}")
        res = conn.getresponse()
        proof = json.loads(res.read())["proof"]
        conn.close()
        self.assertEqual(res.status, 200)
        info = self.call("ann", "GET", "/v1/info")[1]
        self.assertEqual(len(info["id"]), 32)
        self.assertEqual(proof, hashlib.sha256(f"{info['id']}:{nonce}".encode()).hexdigest())
        self.assertNotIn(info["id"], json.dumps(proof))
        self.assertIn("lan", info["features"])
        for bad in ("", "xyz", "a" * 100):
            conn = http.client.HTTPConnection(*self.http.server_address, timeout=10)
            conn.request("GET", f"/v1/hello?nonce={bad}")
            self.assertEqual(conn.getresponse().status, 400, bad)
            conn.close()

    def test_the_proof_is_never_given_through_a_tunnel(self):
        for name in ("CF-Connecting-IP", "CF-Ray", "X-Forwarded-For"):
            got = self.raw(f"GET /v1/hello?nonce={'ab' * 16} HTTP/1.1\r\nHost: v\r\n"
                           f"Connection: close\r\n{name}: 203.0.113.5\r\n\r\n")
            self.assertTrue(got.startswith(b"HTTP/1.1 404"), got[:80])
            self.assertNotIn(b"proof", got)

    def test_the_vault_id_survives_a_restart(self):
        first = self.call("ann", "GET", "/v1/info")[1]["id"]
        again = server.Vault(self.root)
        self.assertEqual(again.config["id"], first)
        again.db.close()

    def test_only_a_home_network_address_is_offered_as_a_shortcut(self):
        self.assertEqual(self.call("ann", "GET", "/v1/info")[1]["lan"], [])


if __name__ == "__main__":
    unittest.main()
