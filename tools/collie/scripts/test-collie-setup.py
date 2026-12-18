#!/usr/bin/env python3
"""Exercise the remote setup command with disposable SSH and Rex fixtures."""
import importlib.util
import json
from http.server import BaseHTTPRequestHandler, HTTPServer
from threading import Thread
from unittest.mock import patch
from types import SimpleNamespace
import os
from pathlib import Path
import socket
import select
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("collie-setup.py").resolve()


class Health(BaseHTTPRequestHandler):
    def do_GET(self):
        ok = self.path == "/v1/attention?scope=live" and self.headers.get("Authorization") == "Bearer " + "a" * 64
        self.send_response(200 if ok else 404)
        self.send_header("Content-Type", "application/json")
        self.end_headers()

    def log_message(self, *_):
        pass


class Setup(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.root = root
        spec = importlib.util.spec_from_file_location("collie_setup", SCRIPT)
        self.helper = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.helper)
        self.key = root / "host"
        subprocess.run(["ssh-keygen", "-qt", "ed25519", "-N", "", "-f", self.key], check=True)
        self.token = root / ".local/state/collie-hq/token"
        self.token.parent.mkdir(parents=True)
        self.token.write_text("a" * 64)
        self.sock = root / "rex.sock"
        listener = socket.socket(socket.AF_UNIX)
        self.addCleanup(listener.close)
        listener.bind(str(self.sock))
        for cmd, data in [("netbird", {"netbirdIp": "100.64.2.7/16"}),
                          ("rex", {"endpoint": "unix://" + str(self.sock)})]:
            exe = root / cmd
            exe.write_text("#!/bin/sh\necho '" + json.dumps(data) + "'\n")
            exe.chmod(0o700)
        self.env = dict(os.environ, HOME=str(root), PATH=str(root) + ":" + os.environ["PATH"])

    def generate(self, *args, fail=False):
        # The subprocess must never probe the developer's own HQ service.
        if "--include-hq" not in args:
            args = (*args, "--skip-hq-check")
        else:
            args = (*args, "--hq-port", str(self.port))
        result = subprocess.run([sys.executable, SCRIPT, "--host-key", str(self.key) + ".pub", *args],
                                text=True, capture_output=True, env=self.env)
        self.assertNotIn(self.token.read_text(), result.stderr)
        if fail:
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, "")
            return
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(result.stdout.startswith("collie-v1:"))
        return json.loads(result.stdout.split(":", 1)[1])

    def test_defaults(self):
        data = self.generate()
        self.assertEqual(data["host"], "100.64.2.7")
        self.assertEqual(data["socket"], str(self.sock))
        self.assertEqual(data["port"], 22)
        self.assertRegex(data["fingerprint"], "^SHA256:.{43}$")
        self.assertNotIn("hq_token", data)
        self.assertNotIn("hq_port", data)

    def start_hq(self):
        service = HTTPServer(("127.0.0.1", 0), Health)
        self.port = service.server_port
        self.addCleanup(service.server_close)
        self.addCleanup(service.shutdown)
        Thread(target=service.serve_forever, args=(.02,), daemon=True).start()

    def test_qr(self):
        self.start_hq()
        self.generate("--qr", "--include-hq", fail=True)
        (self.root / "segno.py").write_text(
            "def make_qr(code, error):\n"
            "    class QR:\n"
            "        def terminal(self, compact): print(code)\n"
            "    return QR()\n")
        self.env["PYTHONPATH"] = str(self.root)
        self.assertEqual(self.generate("--qr"), self.generate())

    def test_private_opt_in(self):
        self.start_hq()
        data = self.generate("--host", "studio", "--port", "2222", "--include-hq")
        self.assertEqual((data["host"], data["port"]), ("studio", 2222))
        self.assertEqual(data["hq_token"], self.token.read_text())
        self.assertEqual(data["hq_port"], self.port)

    def test_health(self):
        self.start_hq()
        self.assertTrue(self.helper.hq_ready(self.port, self.token))
        self.token.write_text("b" * 64)
        args = SimpleNamespace(skip_hq_check=False, hq_port=self.port, hq_token_file=self.token, install_hq=True)
        with patch.object(self.helper, "install_hq") as install, self.assertRaisesRegex(SystemExit, "occupied"):
            self.helper.ensure_hq(args)
        install.assert_not_called()

    def test_install_is_explicit(self):
        args = SimpleNamespace(skip_hq_check=False, hq_port=8765, hq_token_file=self.helper.DEFAULT_TOKEN, install_hq=False)
        with patch.object(self.helper, "hq_ready", side_effect=[False, False, True, True]), \
             patch.object(self.helper.socket, "create_connection", side_effect=ConnectionRefusedError), \
             patch.object(sys.stdin, "isatty", return_value=False), \
             patch.object(self.helper, "install_hq") as install:
            with self.assertRaisesRegex(SystemExit, "--install-hq"):
                self.helper.ensure_hq(args)
            install.assert_not_called()
            args.install_hq = True
            self.helper.ensure_hq(args)
            self.helper.ensure_hq(args)
            install.assert_called_once()

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux install")
    def test_linux_install(self):
        stub = self.root / "systemctl"
        stub.write_text('#!/bin/sh\necho "$@" >> "$HOME/commands"\n')
        stub.chmod(0o700)
        with patch.dict(os.environ, self.env):
            self.helper.install_hq()
            binary = self.root / ".local/bin/collie-hq"
            self.assertTrue(os.access(binary, os.X_OK))
            self.assertTrue((binary.parent / "hq_schema.py").is_file())
            binary.write_text("already installed")
            self.helper.install_hq()
            self.assertEqual(binary.read_text(), "already installed")
        self.assertIn("--user enable --now collie-hq.service", (self.root / "commands").read_text())

    def test_new_hq_service(self):
        self.token.unlink()
        # Use a fresh state directory, no inherited Rex session or push configuration.
        env = {"HOME": str(self.root), "PATH": str(self.root) + ":/usr/bin:/bin"}
        with subprocess.Popen([sys.executable, SCRIPT.with_name("hq-host.py"), "serve", "--port", "0"],
                              env=env, stdout=subprocess.PIPE, text=True) as hq:
            try:
                self.assertTrue(select.select([hq.stdout], [], [], 10)[0])
                line = hq.stdout.readline().strip()
                self.assertTrue(line.startswith("HQ listening on 127.0.0.1:"), line)
                port = int(line.split(":")[-1])
                self.assertTrue(self.helper.hq_ready(port, self.token))
                self.assertEqual(self.token.stat().st_mode & 0o777, 0o600)
            finally:
                hq.terminate()

    def test_invalid(self):
        self.start_hq()
        self.generate("--port", "0", fail=True)
        self.generate("--socket", str(self.key), fail=True)
        self.token.write_text("invalid-token")
        self.generate("--include-hq", fail=True)


if __name__ == "__main__":
    unittest.main()
