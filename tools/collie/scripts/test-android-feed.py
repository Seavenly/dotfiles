"""Exercise the same loopback manifest and APK requests as Check for updates."""

from contextlib import closing
from http.client import HTTPConnection
from functools import partial
import gzip
import hashlib
from http.server import HTTPServer
from importlib.util import module_from_spec, spec_from_file_location
import json
from pathlib import Path
import tempfile
from threading import Thread
import unittest
from unittest.mock import patch


spec = spec_from_file_location("publisher", Path(__file__).with_name("publish-android-update.py"))
publisher = module_from_spec(spec)
spec.loader.exec_module(publisher)


server_spec = spec_from_file_location("feed", Path(__file__).with_name("serve-android-update.py"))
feed = module_from_spec(server_spec)
server_spec.loader.exec_module(feed)
ReleaseHandler = feed.ReleaseHandler


class FeedTest(unittest.TestCase):
    def test_resume_uses_exact_bytes_of_one_immutable_apk(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "app").mkdir()
            path = "/app/collie-android-0.2.222-arm64-v8a.apk.gz"
            file = root / path[1:]
            payload = gzip.compress(b"test release" * 100)
            file.write_bytes(payload)
            (root / "app/index.html").write_text("Current")
            (root / "index.html").write_text("Classic")
            (root / "app/.collie-update.lock").touch()
            (root / "app/install-1.0.1.html").symlink_to(root / "index.html")
            handler = partial(ReleaseHandler, directory=directory)
            with HTTPServer(("127.0.0.1", 0), handler) as server:
                thread = Thread(target=server.serve_forever, daemon=True)
                thread.start()
                def get(url, headers=None, method="GET"):
                    with closing(HTTPConnection("127.0.0.1", server.server_port, timeout=2)) as client:
                        client.request(method, url, headers=headers or {})
                        with client.getresponse() as response:
                            return response.status, response.headers, response.read()

                try:
                    status, headers, body = get(path)
                    self.assertEqual((status, body), (200, payload))
                    self.assertEqual(headers["Accept-Ranges"], "bytes")
                    tag = headers["ETag"]
                    self.assertTrue(tag.startswith('"'))
                    self.assertEqual(get(path, method="HEAD")[2], b"")
                    request = {"Range": "bytes=13-", "If-Range": tag}
                    status, headers, body = get(path, request)
                    self.assertEqual((status, body), (206, payload[13:]))
                    self.assertEqual(headers["ETag"], tag)
                    self.assertEqual(headers["Content-Range"], f"bytes 13-{len(payload)-1}/{len(payload)}")
                    self.assertEqual(get(path, {"Range": "bytes=0-0"})[2], payload[:1])
                    self.assertEqual(get(path, {"Range": "bytes=-7"})[2], payload[-7:])
                    self.assertEqual(get(path, {"Range": "bytes=900-"})[0], 416)
                    self.assertEqual(get(path, {"Range": "bytes=3-1"})[0], 416)
                    self.assertEqual(get("/app/")[2], b"Current")
                    self.assertEqual(get("/")[2], b"Classic")
                    for invalid in ["/app/.collie-update.lock", "/app/install-1.0.1.html", "/app/../index.html"]:
                        self.assertEqual(get(invalid)[0], 404)
                    publisher.replace(file, lambda output: output.write(payload[::-1]))
                    status, headers, body = get(path, request)
                    self.assertEqual((status, body), (200, payload[::-1]))
                    self.assertNotEqual(headers["ETag"], tag)
                finally:
                    server.shutdown()
                    thread.join()

    def test_installer_permission_stops_publication(self):
        badging = ("package: name='io.github.seavenly.collie' versionCode='218' "
                   "versionName='0.2.216'\nnative-code: 'arm64-v8a'\n"
                   "uses-permission: name='android.permission.REQUEST_INSTALL_PACKAGES'")
        with patch.object(publisher.subprocess, "check_output", return_value=badging):
            with self.assertRaisesRegex(ValueError, "installation privileges"):
                publisher.publish(Path("unused.apk"), Path("."), Path("."), "abc", app=True)

    def test_new_package_never_replaces_legacy_feed(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            apk = root / "signed.apk"
            apk.write_bytes(b"new release")
            manifest = root / publisher.MANIFEST
            manifest.write_bytes(b"previous release")
            badging = ("package: name='io.github.seavenly.collie' versionCode='214' "
                       "versionName='0.2.212'\nnative-code: 'arm64-v8a'")
            with (patch.object(publisher.subprocess, "check_output",
                               side_effect=[badging, badging, "certificate SHA-256 digest: abc"]),
                  patch.object(publisher.subprocess, "run")):
                with self.assertRaises(ValueError):
                    publisher.publish(apk, root, root, "abc")
                download = publisher.publish(apk, root, root, "abc", app=True)
            self.assertEqual(download.parent, root / "app")
            self.assertEqual(manifest.read_bytes(), b"previous release")
            self.assertEqual(json.loads((download.parent / publisher.MANIFEST).read_text())["versionCode"], 214)

    def test_read_only_check_compares_the_signed_build_without_republishing(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            app = root / "app"
            app.mkdir()
            apk = root / "signed.apk"
            apk.write_bytes(b"release")
            manifest = app / publisher.MANIFEST
            data = dict(version="0.2.236", versionCode=238, bytes=7, gzipBytes=6,
                        sha256=publisher.digest(apk))
            manifest.write_text(json.dumps(data))
            badging = ("package: name='io.github.seavenly.collie' versionCode='238' "
                       "versionName='0.2.236'\nnative-code: 'arm64-v8a'")
            with (patch.object(publisher.subprocess, "check_output",
                               side_effect=[badging, "certificate SHA-256 digest: abc"] * 2),
                  patch.object(publisher.subprocess, "run"),
                  patch.object(publisher, "verify_served") as verify):
                publisher.check_live(apk, root, root, "abc", app=True)
                verify.assert_called_once_with(data, prefix="/app", directory=app)
                apk.write_bytes(b"changed")
                with self.assertRaisesRegex(ValueError, "signed build"):
                    publisher.check_live(apk, root, root, "abc", app=True)
                self.assertEqual(verify.call_count, 1)
            self.assertEqual(list(app.iterdir()), [manifest])
            self.assertEqual(json.loads(manifest.read_text()), data)

    def test_visual_failure_preserves_live_feed(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            apk = root / "signed.apk"
            apk.write_bytes(b"new release")
            manifest = root / publisher.MANIFEST
            manifest.write_bytes(b"previous release")
            outputs = [
                "package: name='dev.collie.prototype' versionCode='205' "
                "versionName='0.2.203'\nnative-code: 'arm64-v8a'",
                "certificate SHA-256 digest: abc",
            ]
            with (patch.object(publisher.subprocess, "check_output", side_effect=outputs),
                  patch.object(publisher.subprocess, "run"),
                  patch.object(publisher, "verify_visuals", side_effect=ValueError("drift")) as check,
                  self.assertRaisesRegex(ValueError, "drift")):
                publisher.publish(apk, root, root, "abc", live=True)
            check.assert_called_once_with("0.2.203")
            self.assertEqual(manifest.read_bytes(), b"previous release")
            self.assertEqual(set(root.iterdir()), {manifest, apk})

    def test_compressed_package_preserves_manual_install_and_old_clients(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            apk = root / "signed.apk"
            apk.write_bytes(b"native library " * 50000)
            outputs = [
                "package: name='dev.collie.prototype' versionCode='208' "
                "versionName='0.2.206'\nnative-code: 'arm64-v8a'",
                "certificate SHA-256 digest: abc",
            ]
            stale = root / "collie-android-0.2.205-arm64-v8a.apk.gz"
            stale.write_bytes(b"old")
            with (patch.object(publisher.subprocess, "check_output", side_effect=outputs),
                  patch.object(publisher.subprocess, "run")):
                download = publisher.publish(apk, root, root, "abc")
            self.assertFalse(stale.exists())
            self.assertEqual(download.read_bytes(), apk.read_bytes())
            data = json.loads((root / publisher.MANIFEST).read_text())
            compact = Path(str(download) + ".gz")
            self.assertEqual(data["gzipBytes"], compact.stat().st_size)
            self.assertLess(data["gzipBytes"], data["bytes"])
            self.assertEqual(gzip.decompress(compact.read_bytes()), apk.read_bytes())
            preview = (root / "index.html").read_text()
            self.assertEqual(preview, (root / "install-0.2.206.html").read_text())
            self.assertIn(f'href="{download.name}" download', preview)
            self.assertIn(data["sha256"], preview)
            for label in ("Settings", "About Collie", "Connected", "Details", "Check for updates", "Downloads"):
                self.assertIn(label, preview)
            self.assertIn(f'{data["bytes"]:,} bytes', preview)

    def test_failed_live_check_restores_entire_feed(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            apk = root / "signed.apk"
            feed = root / "app"

            def snapshot():
                return {p.name: p.read_bytes() for p in feed.iterdir() if not p.name.startswith(".")}

            def publish(code, fail):
                apk.write_bytes(f"release-{code}".encode() * 1024)
                badging = (f"package: name='io.github.seavenly.collie' versionCode='{code}' "
                           f"versionName='0.2.{code}'\nnative-code: 'arm64-v8a'")

                def verify(expected, prefix, directory):
                    self.assertEqual(directory, feed)
                    self.assertEqual(prefix, "/app")
                    self.assertEqual(json.loads((feed / publisher.MANIFEST).read_text()), expected)
                    self.assertIn(expected["sha256"], (feed / "index.html").read_text())
                    if fail:
                        raise ValueError("fixture verification failed")

                with (patch.object(publisher.subprocess, "check_output",
                                   side_effect=[badging, "certificate SHA-256 digest: abc"]),
                      patch.object(publisher.subprocess, "run"),
                      patch.object(publisher, "verify_visuals"),
                      patch.object(publisher, "verify_served", side_effect=verify)):
                    publisher.publish(apk, root, root, "abc", app=True, live=True)

            with self.assertRaisesRegex(ValueError, "fixture verification"):
                publish(220, True)
            self.assertEqual(snapshot(), {})
            publish(220, False)
            previous = snapshot()
            with self.assertRaisesRegex(ValueError, "fixture verification"):
                publish(221, True)
            self.assertEqual(snapshot(), previous)
            publish(221, False)
            self.assertEqual(json.loads((feed / publisher.MANIFEST).read_text())["versionCode"], 221)

    def test_served_update(self):
        with tempfile.TemporaryDirectory() as directory:
            handler = partial(ReleaseHandler, directory=directory)
            with HTTPServer(("127.0.0.1", 0), handler) as server:
                worker = Thread(target=server.serve_forever, daemon=True)
                worker.start()
                try:
                    self.check_feed(Path(directory), server.server_port)
                finally:
                    server.shutdown()
                    worker.join()

    def check_feed(self, root, port):
        apk = b"signed build"
        expected = dict(version="0.2.201", versionCode=203, bytes=len(apk),
                        sha256=hashlib.sha256(apk).hexdigest())
        manifest = root / publisher.MANIFEST
        download = root / "collie-android-0.2.201-arm64-v8a.apk"
        download.write_bytes(apk)
        manifest.write_text(json.dumps(dict(expected, version="0.2.200", versionCode=202)))
        with self.assertRaisesRegex(ValueError, "manifest"):
            publisher.verify_served(expected, port)
        manifest.write_text(json.dumps(expected))
        publisher.verify_served(expected, port)
        compressed = gzip.compress(apk)
        compressed_path = Path(str(download) + ".gz")
        compressed_path.write_bytes(compressed)
        expected["gzipBytes"] = len(compressed)
        manifest.write_text(json.dumps(expected))
        publisher.verify_served(expected, port)
        install = publisher.write_preview(root, expected, download.name)
        publisher.verify_served(expected, port, directory=root)
        page = install.read_bytes()
        for path in (install, root / "index.html"):
            path.write_bytes(page.replace(download.name.encode(), b"old-release.apk"))
            with self.assertRaisesRegex(ValueError, "download page"):
                publisher.verify_served(expected, port, directory=root)
            path.write_bytes(page)
        original = ReleaseHandler.copyfile

        def broken_resume(handler, source, target):
            if handler.start and handler.path.endswith(".gz"):
                target.write(b"x" * handler.count)
            else:
                original(handler, source, target)

        with patch.object(ReleaseHandler, "copyfile", broken_resume):
            with self.assertRaisesRegex(ValueError, "resume"):
                publisher.verify_served(expected, port, directory=root)
        compressed_path.write_bytes(gzip.compress(b"wrong build!"))
        with self.assertRaisesRegex(ValueError, "compressed APK"):
            publisher.verify_served(expected, port)
        compressed_path.write_bytes(compressed)
        download.write_bytes(b"x" * len(apk))
        with self.assertRaisesRegex(ValueError, "APK"):
            publisher.verify_served(expected, port)


if __name__ == "__main__":
    unittest.main()
