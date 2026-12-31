"""python -m unittest -v test_updater   (from this folder). Needs ssh-keygen."""

import argparse
import contextlib
import gc
import hashlib
import io
import json
import os
import shutil
import sqlite3
import subprocess
import tempfile
import unittest
from pathlib import Path

import server
import updater

HERE = Path(__file__).resolve().parent


class FakeService:
    def __init__(self, good=True, on_start=None):
        self.good, self.on_start, self.log = good, on_start, []

    def stop(self):
        self.log.append("stop")

    def start(self):
        self.log.append("start")
        if self.on_start:
            self.on_start()

    def healthy(self):
        # `good` is about the new version. The old one comes back fine.
        return self.good or self.log.count("start") > 1


@unittest.skipUnless(shutil.which("ssh-keygen"), "ssh-keygen is not here")
class UpdateTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        base = Path(self.temp.name)
        self.here, self.root, self.release = base / "app", base / "data", base / "release"
        for folder in (self.here, self.release):
            folder.mkdir()
        for name in updater.FILES:
            shutil.copy(HERE / name, self.here / name)
        with contextlib.redirect_stdout(io.StringIO()):
            server.main(["--root", str(self.root), "init", "--quota-gb", "1"])
        # Windows won't replace an index that something still holds open.
        gc.collect()
        self.key, self.signers = self.make_key(base / "key")

    def tearDown(self):
        self.temp.cleanup()

    def make_key(self, path):
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(path)], check=True)
        signers = path.with_suffix(".signers")
        signers.write_text(f"{updater.SIGNER} {path.with_suffix('.pub').read_text()}")
        return path, signers

    def publish(self, version="99.0.0", extra="", key=None):
        text = (HERE / "server.py").read_text("utf-8")
        text = text.replace(f'VERSION = "{server.VERSION}"', f'VERSION = "{version}"') + extra
        (self.release / "server.py").write_text(text, "utf-8")
        shutil.copy(HERE / "updater.py", self.release / "updater.py")
        files = {n: hashlib.sha256((self.release / n).read_bytes()).hexdigest() for n in updater.FILES}
        manifest = self.release / "vault.json"
        manifest.write_text(json.dumps({"version": version, "files": files}))
        (self.release / "vault.json.sig").unlink(missing_ok=True)
        subprocess.run(["ssh-keygen", "-Y", "sign", "-f", str(key or self.key), "-n", updater.NAMESPACE,
                        str(manifest)], check=True, capture_output=True)

    def update(self, service, current=server.VERSION, check=False, signers=True):
        args = argparse.Namespace(source=str(self.release), check=check, service="x", port=1,
                                  signers=str(self.signers) if signers else None)
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = updater.run(self.root, self.here / "server.py", current, args, service)
        return code, out.getvalue() + err.getvalue()

    def installed(self):
        return (self.here / "server.py").read_bytes()

    def test_a_signed_newer_release_is_installed(self):
        self.publish()
        service = FakeService()
        code, said = self.update(service)
        self.assertEqual(code, 0, said)
        self.assertIn(b'VERSION = "99.0.0"', self.installed())
        self.assertEqual(service.log, ["stop", "start"])
        self.assertTrue((self.here / "previous" / "server.py").exists())

    def test_checking_changes_nothing(self):
        self.publish()
        before, service = self.installed(), FakeService()
        code, said = self.update(service, check=True)
        self.assertEqual((code, service.log, self.installed()), (0, [], before), said)
        self.assertIn("99.0.0 is available", said)

    def test_a_strangers_signature_is_refused(self):
        other, _ = self.make_key(Path(self.temp.name) / "other")
        self.publish(key=other)
        before, service = self.installed(), FakeService()
        code, said = self.update(service)
        self.assertEqual((code, service.log, self.installed()), (1, [], before), said)

    def test_a_file_changed_after_signing_is_refused(self):
        self.publish()
        with open(self.release / "server.py", "a", encoding="utf-8") as handle:
            handle.write("# changed\n")
        before, service = self.installed(), FakeService()
        code, said = self.update(service)
        self.assertEqual((code, service.log, self.installed()), (1, [], before), said)

    def test_it_never_goes_backwards(self):
        self.publish(version="0.9.0")
        before, service = self.installed(), FakeService()
        code, said = self.update(service)
        self.assertEqual((code, service.log, self.installed()), (0, [], before), said)

    def test_a_release_that_cannot_run_never_replaces_anything(self):
        self.publish(extra="\nthis is not python (\n")
        before, service = self.installed(), FakeService()
        code, said = self.update(service)
        self.assertEqual((code, service.log, self.installed()), (1, [], before), said)

    def test_an_unhealthy_start_puts_the_old_program_and_index_back(self):
        self.publish()
        index = self.root / "index.sqlite"
        server.upgrade_data(self.root).close()

        def damage():
            if b"99.0.0" in self.installed():
                db = sqlite3.connect(index)
                db.execute("DROP TABLE items")
                db.commit()
                db.close()

        before, service = self.installed(), FakeService(good=False, on_start=damage)
        code, said = self.update(service)
        self.assertEqual((code, self.installed()), (1, before), said)
        db = sqlite3.connect(index)
        self.assertEqual(db.execute("SELECT COUNT(*) FROM items").fetchone()[0], 0)
        db.close()

    def test_a_disk_that_fills_up_during_the_backup_harms_nothing(self):
        self.publish()
        index = self.root / "index.sqlite"
        before, data = self.installed(), index.read_bytes()
        original = updater.shutil.copy2

        def full(source, to):
            if Path(source) == index:
                Path(to).write_bytes(data[:100])
                raise OSError(28, "No space left on device")
            return original(source, to)

        updater.shutil.copy2 = full
        self.addCleanup(setattr, updater.shutil, "copy2", original)
        service = FakeService()
        code, said = self.update(service)
        self.assertEqual((code, self.installed()), (1, before), said)
        self.assertEqual(index.read_bytes(), data)
        self.assertEqual(service.log[-1], "start")

    def test_a_copy_does_not_follow_a_link_left_in_its_way(self):
        folder = Path(self.temp.name)
        outside, source, to = folder / "outside", folder / "source", folder / "copy"
        outside.write_text("mine")
        source.write_text("new")
        os.link(outside, folder / ".copy.copying")
        updater.copy_whole(source, to)
        self.assertEqual((outside.read_text(), to.read_text()), ("mine", "new"))

    def test_it_waits_while_someone_uploads(self):
        self.publish()
        (self.root / "uploads").mkdir(exist_ok=True)
        (self.root / "uploads" / "a.part").write_bytes(b"x")
        service = FakeService()
        code, said = self.update(service)
        self.assertEqual((code, service.log), (0, []), said)

    def test_the_built_in_key_refuses_anyone_elses_release(self):
        self.publish()
        service = FakeService()
        code, said = self.update(service, signers=False)
        self.assertEqual((code, service.log), (1, []), said)
        self.assertIn("signature is wrong", said)

    def test_without_a_release_key_nothing_is_installed(self):
        self.publish()
        built_in, updater.RELEASE_KEY = updater.RELEASE_KEY, ""
        self.addCleanup(setattr, updater, "RELEASE_KEY", built_in)
        service = FakeService()
        code, said = self.update(service, signers=False)
        self.assertEqual((code, service.log), (1, []), said)


class FormatTest(unittest.TestCase):
    def test_old_data_is_copied_before_it_is_changed_and_newer_data_is_left_alone(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            db = sqlite3.connect(root / "index.sqlite")
            db.execute("CREATE TABLE items (path TEXT PRIMARY KEY, is_dir INTEGER, owner TEXT, "
                       "size INTEGER, sha256 TEXT, added INTEGER)")
            db.commit()
            db.close()
            server.upgrade_data(root).close()
            self.assertEqual(len(list((root / "backups").glob("*.sqlite"))), 1)
            server.upgrade_data(root).close()
            self.assertEqual(len(list((root / "backups").glob("*.sqlite"))), 1)
            db = sqlite3.connect(root / "index.sqlite")
            db.execute(f"PRAGMA user_version = {server.FORMAT + 1}")
            db.close()
            with self.assertRaises(SystemExit):
                server.upgrade_data(root)


if __name__ == "__main__":
    unittest.main()
