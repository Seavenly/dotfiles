#!/usr/bin/env python3
"""Exercise report navigation and Review links in a real WKWebView."""

from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import plistlib
import subprocess
import sys
import tempfile
import threading
import time


REPORT_ROOT = f"/reports/{'2' * 48}/"
REPORT_PATH = REPORT_ROOT + "index.html"
APPENDIX_PATH = REPORT_ROOT + "details/build%20notes.html"
OTHER_PATH = f"/reports/{'3' * 48}/index.html"
REPORT = b"""<!doctype html><title>Collie report fixture</title>
<style>body { margin: 0; font: 18px system-ui; } a { display: block; padding: 16px; }
  main { min-height: 800px; } .spacer { height: 920px; }</style>
<a href="#finding">Jump to the finding</a><div class="spacer"></div>
<main id="finding"><a href="#collie-review?pr=sample%2Falpha%2342&amp;file=src%2Fpatch%20sample.rs&amp;line=7&amp;side=old">View removed line</a>
<a href="details/build%20notes.html">Open the build appendix</a></main>
"""
APPENDIX = f"""<!doctype html><title>Build appendix</title>
<style>body {{ margin: 0; font: 18px system-ui; }} a {{ display: block; padding: 16px; }}</style>
<a href="../index.html#collie-review?pr=sample%2Falpha%2342&amp;file=src%2Fpatch%20sample.rs&amp;line=7&amp;side=old">View removed line</a>
<a href="{OTHER_PATH}">Other task's report</a>
<p>A saved comment marks this sentence.</p>
""".encode()
BROWSER = """<!doctype html><title>Terminal overview</title>
<style>body {{ margin: 0; font: 18px system-ui; }} a {{ display: block; padding: 16px; }}</style>
<a href="/browser/start">Open build details</a>
<a href="http://localhost:{port}/browser/outside">Outside this origin</a>
"""


class ReportServer(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path in (OTHER_PATH, "/browser/outside"):
            self.server.crossed_scope = True
        if self.path == "/browser/start":
            self.send_response(302)
            self.send_header("Location", "/browser/detail.html?via=redirect")
            self.end_headers()
            return
        body = {REPORT_PATH: REPORT, APPENDIX_PATH: APPENDIX,
                OTHER_PATH: b"<title>Other task</title>",
                "/browser/index.html?from=terminal": BROWSER.format(port=self.server.server_port).encode(),
                "/browser/detail.html?via=redirect": b"<title>Build details</title><p>Build identifier</p><p>Build identifier from backup</p>"}.get(self.path)
        if body is None:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def run(root):
    source = Path(__file__).resolve().parent.parent / "native" / "report_bridge_smoke.m"
    app = root / "Collie Mac Report Fixture.app"
    executable = app / "Contents" / "MacOS" / "report-bridge"
    executable.parent.mkdir(parents=True)
    with (app / "Contents" / "Info.plist").open("wb") as metadata:
        plistlib.dump({
            "CFBundleExecutable": executable.name,
            "CFBundleIdentifier": "org.collie.report-bridge-smoke",
            "CFBundleName": "Collie Mac Report Fixture",
            "CFBundlePackageType": "APPL", "LSUIElement": True,
        }, metadata)
    subprocess.run(["xcrun", "clang", "-fobjc-arc", str(source), "-o", str(executable),
                    "-framework", "AppKit", "-framework", "WebKit",
                    "-framework", "UniformTypeIdentifiers"], check=True, timeout=30)
    with ExitStack() as stack:
        servers = [stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), ReportServer)) for _ in range(2)]
        for server, filename in zip(servers, ("url.txt", "rebound.txt")):
            server.crossed_scope = False
            threading.Thread(target=server.serve_forever, daemon=True).start()
            stack.callback(server.shutdown)
            (root / filename).write_text(f"http://127.0.0.1:{server.server_port}{REPORT_PATH}")
        pages = root / "overview pages"
        pages.mkdir()
        (pages / "sibling.html").write_text("<title>Sibling file</title>")
        page = pages / "flow fixture.html"
        page.write_text('<!doctype html><title>File fixture</title><style>body { margin: 0; font: 18px system-ui; }'
                        ' a { display: block; padding: 16px; }</style><a href="sibling.html">Sibling file</a>')
        (root / "file.txt").write_text(page.resolve().as_uri())
        (root / "selection.js").write_text((Path(__file__).resolve().parent.parent / "native" / "report_selection.js").read_text())
        subprocess.run(["/usr/bin/open", "-g", "-n", str(app)], check=True, timeout=10)
        result = root / "result.txt"
        deadline = time.monotonic() + 32
        while not result.is_file() and time.monotonic() < deadline:
            time.sleep(0.15)
        outcome = result.read_text() if result.is_file() else "No result from the Mac report fixture"
        print(outcome.strip())
        crossed_scope = any(server.crossed_scope for server in servers)
        if crossed_scope:
            print("WebKit requested a page outside the preview's scope.")
        return outcome.startswith("PASS ") and not crossed_scope


if __name__ == "__main__":
    if sys.platform != "darwin":
        sys.exit("Run this WebKit smoke check on macOS.")
    with tempfile.TemporaryDirectory(prefix="collie-report-bridge-") as folder:
        sys.exit(0 if run(Path(folder)) else 1)
