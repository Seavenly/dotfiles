"""Exercise the same loopback manifest and APK requests as Check for updates."""

from functools import partial
import gzip
import hashlib
from http.server import HTTPServer, SimpleHTTPRequestHandler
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


class FeedTest(unittest.TestCase):
    def test_missing_installer_permission_stops_app_publication(self):
        badging = ("package: name='io.github.seavenly.collie' versionCode='218' "
                   "versionName='0.2.216'\nnative-code: 'arm64-v8a'")
        with patch.object(publisher.subprocess, "check_output", return_value=badging):
            with self.assertRaisesRegex(ValueError, "REQUEST_INSTALL_PACKAGES"):
                publisher.publish(Path("unused.apk"), Path("."), Path("."), "abc", app=True)

    def test_new_package_never_replaces_legacy_feed(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            apk = root / "signed.apk"
            apk.write_bytes(b"new release")
            manifest = root / publisher.MANIFEST
            manifest.write_bytes(b"previous release")
            badging = ("package: name='io.github.seavenly.collie' versionCode='214' "
                       "versionName='0.2.212'\nnative-code: 'arm64-v8a'\n"
                       "uses-permission: name='android.permission.REQUEST_INSTALL_PACKAGES'")
            with (patch.object(publisher.subprocess, "check_output",
                               side_effect=[badging, badging, "certificate SHA-256 digest: abc"]),
                  patch.object(publisher.subprocess, "run")):
                with self.assertRaises(ValueError):
                    publisher.publish(apk, root, root, "abc")
                download = publisher.publish(apk, root, root, "abc", app=True)
            self.assertEqual(download.parent, root / "app")
            self.assertEqual(manifest.read_bytes(), b"previous release")
            self.assertEqual(json.loads((download.parent / publisher.MANIFEST).read_text())["versionCode"], 214)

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
            for label in ("Connected", "Details", "Check for updates"):
                self.assertIn(label, preview)
            self.assertIn(f'{data["bytes"]:,} bytes', preview)

    def test_served_update(self):
        with tempfile.TemporaryDirectory() as directory:
            handler = partial(SimpleHTTPRequestHandler, directory=directory)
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
        compressed_path.write_bytes(gzip.compress(b"wrong build!"))
        with self.assertRaisesRegex(ValueError, "compressed APK"):
            publisher.verify_served(expected, port)
        compressed_path.write_bytes(compressed)
        download.write_bytes(b"x" * len(apk))
        with self.assertRaisesRegex(ValueError, "APK"):
            publisher.verify_served(expected, port)


if __name__ == "__main__":
    unittest.main()
