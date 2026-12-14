#!/usr/bin/env python3
"""Publish an HTML report on the Rex host and read it through the HQ service."""

from contextlib import ExitStack
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4


def stop(process):
    if process.poll() is None:
        process.terminate()
        process.wait(timeout=8)


def prove(root, stack, binary):
    rex = shutil.which("rex")
    assert rex, "Rex is required for this proof"
    socket = root / "rex.sock"
    config = root / "init.lua"
    config.touch()
    server = subprocess.Popen([rex, "server", "run", "--listen", f"unix://{socket}", "--state-dir",
                               str(root / "rex"), "--config", str(config), "--restore=false"],
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    stack.callback(stop, server)
    until = time.monotonic() + 6
    while not socket.is_socket():
        assert server.poll() is None and time.monotonic() < until, "Rex did not start"
        time.sleep(.03)

    def target(name, output=None):
        command = ["/bin/cat"]
        if output is not None:
            output.touch()
            command = ["/usr/bin/tail", "-f", "-n", "+1", str(output)]
        payload = {"label": name, "initial_windows": [{"layout": {"block": {
            "flavor": "com.superlogical.terminal.shell", "options": {"shell": "none", "command": command},
        }}}]}
        result = json.loads(subprocess.check_output([rex, "--server", str(socket), "api", "call", "session.create", "-"],
                                                    input=json.dumps(payload), text=True))
        return result["session_id"], result["initial_windows"][0]["block_ids"][0]

    first_output = root / "first-terminal"
    blank_output = root / "blank-terminal"
    first = target("Report task", first_output)
    other = target("Other task")
    blank = target("Task without report", blank_output)
    host = [sys.executable, str(Path(__file__).with_name("hq-host.py"))]
    state = root / "hq"
    home = root / "home"
    home.mkdir(mode=0o700)
    env = dict(os.environ, REX_SERVER=str(socket), COLLIE_SOCKET=str(socket), COLLIE_HQ_STATE=str(state),
               HOME=str(home), XDG_CONFIG_HOME=str(root / "config"), XDG_STATE_HOME=str(root / "state"))
    for name in ("COLLIE_HTML", "COLLIE_REPORT_URL"):
        env.pop(name, None)
    service = subprocess.Popen(host + ["serve", "--port", "0"], env=env, stdout=subprocess.PIPE, text=True,
                               start_new_session=True)
    stack.callback(stop, service)
    endpoint = "http://" + service.stdout.readline().split()[-1]
    token_file = state / "token"
    authorization = {"Authorization": "Bearer " + token_file.read_text().strip()}

    block_only = os.environ.get("COLLIE_TEST_BLOCK_ONLY") == "1"

    def address(terminal):
        scoped = dict(env, REX_BLOCK=terminal[1])
        if block_only:
            scoped.pop("REX_SESSION", None)
        else:
            scoped["REX_SESSION"] = terminal[0]
        return scoped

    def cli(terminal, *args):
        return subprocess.run(host + list(args), cwd=root, env=address(terminal), text=True, capture_output=True)

    def reports():
        with urlopen(Request(endpoint + "/v1/attention", headers=authorization), timeout=6) as response:
            return json.load(response)["reports"]

    def get(location):
        with urlopen(endpoint + location, timeout=6) as response:
            return response.read(), response.headers

    page = root / "Review overview.html"
    initial = "<!doctype html><title>PR overview</title><h1>日本語 changes</h1>".encode()
    page.write_bytes(initial)
    assert reports() == []
    result = cli(first, "publish-report", page.name)
    assert result.returncode == 0 and "Published" in result.stdout, result.stderr
    if block_only:
        missing = cli((first[0], "block:00000000-0000-0000-0000-000000000000"),
                      "publish-report", page.name)
        assert missing.returncode != 0 and "could not find the session" in missing.stderr
    first_report, = reports()
    assert (first_report["session"], first_report["block"]) == first and first_report["modified"] > 0
    address_link = f"collie://report/{first_report['id']}"
    assert f"\x1b]8;;{address_link}\x1b\\Open task report in Collie\x1b]8;;\x1b\\" in result.stdout
    raw = cli(first, "publish-report", page.name, "--url")
    assert raw.returncode == 0 and raw.stdout.strip() == address_link, raw.stderr
    flow = root / "flow-fixture.html"
    flow.write_text("<!doctype html><title>Flow fixture</title><h1>Pin writer flow</h1>")
    file_link = flow.resolve().as_uri()
    first_output.write_text(result.stdout + "http://127.0.0.1:18000/browser/fixture?from=terminal\n"
                            + f"  Diagram: {file_link}.\n")
    blank_output.write_text(result.stdout)
    location = f"/reports/{first_report['id']}/"
    got, headers = get(location + "index.html")
    assert got == initial and headers.get_content_type() == "text/html"
    assert headers["Referrer-Policy"] == "no-referrer" and "form-action 'none'" in headers["Content-Security-Policy"]
    assert "frame-src 'self'" in headers["Content-Security-Policy"]
    assert "script-src" not in headers["Content-Security-Policy"]
    report_dir = Path(cli(first, "report-dir").stdout.strip())
    interactive = b"<output>static</output><script>document.querySelector('output').value='running'</script>"
    (report_dir / "meter.interactive.html").write_bytes(interactive)
    got, headers = get(location + "meter.interactive.html")
    policy = headers["Content-Security-Policy"]
    assert got == interactive and headers.get_content_type() == "text/html"
    assert "sandbox allow-scripts" in policy and "allow-same-origin" not in policy
    assert "script-src 'unsafe-inline'" in policy and "frame-src 'none'" in policy

    wrong = root / "wrong.txt"
    wrong.write_text("unpublished")
    assert cli(first, "publish-report", wrong.name).returncode != 0
    assert cli(first, "publish-report", "missing.html").returncode != 0
    assert get(location + "index.html")[0] == initial
    children = []
    pages = [initial]
    for index in range(3):
        path = root / f"updated-{index}.htm"
        payload = f"<h1>Updated {index}</h1>".encode() * 8192
        path.write_bytes(payload)
        pages.append(payload)
        child = subprocess.Popen(host + ["publish-report", path.name], cwd=root, env=address(first),
                                 stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        children.append(child)
        stack.callback(stop, child)
    while any(child.poll() is None for child in children):
        assert get(location + "index.html")[0] in pages, "A partial report was visible"
    assert all(child.returncode == 0 for child in children)
    replaced, = reports()
    assert replaced["id"] == first_report["id"] and replaced["modified"] >= first_report["modified"]

    registered = cli(other, "report-dir")
    assert registered.returncode == 0, registered.stderr
    folder = Path(registered.stdout.strip())
    assert len(reports()) == 1
    (folder / "index.html").write_text('<title>Another PR overview</title><link rel="stylesheet" href="overview%20style.css"><h1>Different report</h1>')
    (folder / "overview style.css").write_text("body { color: purple; }")
    assert len(reports()) == 2
    css, headers = get(f"/reports/{folder.name}/overview%20style.css")
    assert css == b"body { color: purple; }" and headers.get_content_type() == "text/css"
    appendix = folder / "details" / "build notes.html"
    appendix.parent.mkdir()
    appendix.write_bytes(b"<title>Build appendix</title>")
    html, headers = get(f"/reports/{folder.name}/details/build%20notes.html")
    assert html == b"<title>Build appendix</title>" and headers.get_content_type() == "text/html"
    appendix_tag = headers["ETag"]
    report_before = next(report for report in reports() if report["id"] == folder.name)
    assert appendix_tag and get(f"/reports/{folder.name}/details/build%20notes.html")[1]["ETag"] == appendix_tag
    appendix.write_bytes(b"<title>Revised build appendix</title>")
    revised_html, changed = get(f"/reports/{folder.name}/details/build%20notes.html")
    assert revised_html == b"<title>Revised build appendix</title>" and changed["ETag"] != appendix_tag
    assert next(report for report in reports() if report["id"] == folder.name) == report_before
    try:
        get(f"/reports/{folder.name}/%2e%2e/{first_report['id']}/index.html")
    except HTTPError as error:
        assert error.code == 404
    else:
        raise AssertionError("A report route served another task's HTML")
    (folder / "outside.html").symlink_to(page)
    try:
        get(f"/reports/{folder.name}/outside.html")
    except HTTPError as error:
        assert error.code == 404
    else:
        raise AssertionError("A report followed a file outside its directory")
    print("PASS stable task report links, atomic replacement, same-report pages and assets, and report scope")
    if binary:
        output = Path("artifacts/published-reports").resolve()
        ready = root / "report-version-read"
        with subprocess.Popen([str(binary), "--proof", str(output)], env=dict(
            env, COLLIE_HQ_URL=endpoint, COLLIE_HQ_TOKEN_FILE=str(token_file),
            COLLIE_REPORT_PROOF=f"{first[1]},{other[1]},{blank[1]}",
            COLLIE_REPORT_VERSION_READY=str(ready),
            COLLIE_FILE_LINK_PROOF=file_link,
        )) as ui:
            try:
                deadline = time.monotonic() + 30
                while not ready.is_file():
                    assert ui.poll() is None and time.monotonic() < deadline, "Collie did not read the report"
                    time.sleep(.03)
                active = folder / "index.html"
                original = active.stat()
                replacement = folder / "replacement.html"
                content = b"<h1>New report at the same timestamp</h1>"
                replacement.write_bytes(content)
                os.utime(replacement, ns=(original.st_atime_ns, original.st_mtime_ns))
                replacement.replace(active)
                assert get(f"/reports/{folder.name}/index.html")[0] == content
                assert ui.wait(timeout=20) == 0, "Collie kept the previous report source"
            finally:
                stop(ui)
        if os.environ.get("COLLIE_TEST_NATIVE_WINDOWS") == "1":
            event = {"hook_event_name": "SessionStart", "source": "startup",
                     "session_id": str(uuid4()), "cwd": str(root)}
            subprocess.run(host + ["claude-hook"], input=json.dumps(event), text=True,
                           env=address(other), check=True)
            assert cli(other, "link-pr", "sample/preview#5").returncode == 0

            def pid(target):
                payload = {"session_id": target[0], "block_id": target[1], "args": {}}
                return json.loads(subprocess.check_output(
                    [rex, "--server", str(socket), "api", "call", "com.superlogical.terminal.process", "-"],
                    input=json.dumps(payload), text=True,
                ))["child"]["pid"]

            original_shell, original_agent = pid(blank), pid(other)

            def target_data(pair):
                return {"session": pair[0], "block": pair[1]}

            fixture = {"shell": target_data(blank), "tracked": target_data(other),
                       "destination": first[0], "report": folder.name}
            subprocess.run([str(binary), "--proof", str(output)], check=True, timeout=45, env=dict(
                env, COLLIE_HQ_URL=endpoint, COLLIE_HQ_TOKEN_FILE=str(token_file),
                COLLIE_NATIVE_WINDOWS_PROOF=json.dumps(fixture),
            ))
            moved = (first[0], other[1])
            assert pid(blank) == original_shell and pid(moved) == original_agent
            url = endpoint + "/v1/attention?scope=live"
            with urlopen(Request(url, headers=authorization), timeout=6) as response:
                attention = json.load(response)
            agent, = [row for row in attention["agents"] if row["block"] == moved[1]]
            assert agent["session"] == moved[0]
            assert {"key": "sample/preview#5", "agent": agent["id"]} in attention["review_links"]
            print("PASS both processes keep their original PIDs, and the transferred task keeps its PR link")


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else None
    with ExitStack() as stack:
        scratch = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="collie-report-proof-")))
        prove(scratch, stack, binary)
