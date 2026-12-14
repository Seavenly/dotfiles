#!/usr/bin/env python3
"""Exercise the report selection script against real browser ranges."""
import json
import subprocess
import sys
import tempfile
from pathlib import Path


def main(chromium, browser_flags):
    native = Path(__file__).resolve().parents[1] / "native"
    script = (native / "report_selection.js").read_text()
    channel = (native / "report_draft_channel.js").read_text()
    html = r"""
<!doctype html>
<meta charset="utf-8">
<body>
<p id="first">The café uses a safe <b>parser</b>.</p>
<div style="height:150vh"></div>
<p id="second">The café uses a safe <b>parser</b>.</p>
<p id="third">Keep this result.</p>
<output id="result">WAITING</output>
<script>
const run = new Function("action", "span", "quote", "address", "marks", "paint", "heading",
                         "readingPoint", `SCRIPT_BODY`);
const first = document.getElementById("first");
const second = document.getElementById("second");
const third = document.getElementById("third");
const selection = getSelection();
function select(a, from, b, to) {
    const range = new Range();
    range.setStart(a, from);
    range.setEnd(b, to);
    selection.removeAllRanges();
    selection.addRange(range);
}
function check(value, description) {
    if (!value) throw new Error(description);
}
try {
    select(second.firstChild, 4, third.firstChild, 4);
    const saved = JSON.parse(run("capture"));
    check(saved.text.includes("café uses a safe parser."), "include nested inline text");
    check(saved.text.endsWith("Keep"), "bound a quote across block elements");
    select(first.firstChild, 4, first.firstChild, 8);
    check(run("reveal", saved.span, saved.text, document.URL), "restore the saved range");
    check(selection.anchorNode === second.firstChild, "select the second occurrence");
    check(selection.focusNode === third.firstChild, "restore the end across blocks");
    check(second.getBoundingClientRect().top < window.innerHeight, "scroll to the quote");
    const selected = selection.toString();
    check(!run("reveal", saved.span, "a changed quote", document.URL), "check the text");
    check(selection.toString() === selected, "keep existing selection on mismatch");
    check(!run("reveal", saved.span, saved.text, document.URL + "#another"),
          "reject selection on a different route");
    check(!run("reveal", {start: {path: [99999], offset: 0}, end: saved.span.end},
               saved.text, document.URL), "fall back when the DOM path is missing");
    const marks = [
        {span: saved.span, quote: saved.text},
        {span: saved.span, quote: "An earlier note whose quote changed"}
    ];
    check(run("mark", null, null, document.URL, marks), "paint a verified local draft");
    const local = CSS.highlights.get("collie-review-drafts");
    check(local.size === 1, "only the current quote gets a draft marker");
    check([...local][0].startContainer === second.firstChild, "mark the exact occurrence");
    check(selection.toString() === selected, "marks must leave live text selection alone");
    check(run("mark", null, null, document.URL, []), "clear deleted draft marks");
    check(!CSS.highlights.has("collie-review-drafts"), "deleted marks disappear");
    const collapsed = document.createElement("details");
    collapsed.setAttribute("name", "findings");
    collapsed.open = true;
    collapsed.innerHTML = `<summary>Report finding</summary>
        <details open><summary>Supporting code</summary><p>Inspect the nested case.</p></details>`;
    document.body.append(collapsed);
    const nested = collapsed.querySelector("details");
    const hiddenText = nested.querySelector("p").firstChild;
    select(hiddenText, 0, hiddenText, hiddenText.length);
    const foldedQuote = JSON.parse(run("capture"));
    nested.open = false;
    collapsed.open = false;
    const peer = document.createElement("details");
    peer.setAttribute("name", "findings");
    peer.open = true;
    peer.innerHTML = "<summary>Another finding</summary><p>Keep this section open.</p>";
    document.body.append(peer);
    const peerText = peer.querySelector("p").firstChild;
    select(peerText, 0, peerText, 4);
    check(run("mark", null, null, document.URL, [{span: foldedQuote.span, quote: foldedQuote.text}]),
          "keep the draft marker ready inside collapsed sections");
    check(CSS.highlights.get("collie-review-drafts").size === 1 && !collapsed.open && peer.open,
          "painting marks leaves disclosures alone");
    check(!run("reveal", foldedQuote.span, "A different quote", document.URL), "verify before showing a quote");
    check(!collapsed.open && !nested.open && peer.open && selection.anchorNode === peerText,
          "restore the section group and existing selection when the saved quote has changed");
    const summary = collapsed.querySelector("summary").firstChild;
    select(summary, 0, summary, summary.length);
    const foldedSummary = JSON.parse(run("capture"));
    check(run("reveal", foldedSummary.span, foldedSummary.text, document.URL) && !collapsed.open && peer.open,
          "a visible summary quote leaves its section closed");
    check(run("reveal", foldedQuote.span, foldedQuote.text, document.URL),
          "reopen a saved quote inside collapsed report sections");
    check(collapsed.open && nested.open && selection.anchorNode === hiddenText,
          "expand both sections and restore the exact quote");
    const pre = document.createElement("pre");
    pre.style.cssText = "height:100px; width:300px; overflow:auto";
    const prefix = "1234567890".repeat(30) + "\n" + "Before\n".repeat(140);
    pre.textContent = prefix + " ".repeat(150) + "Inspect this code";
    document.body.append(pre);
    select(pre.firstChild, prefix.length + 150, pre.firstChild, pre.textContent.length);
    const code = JSON.parse(run("capture"));
    selection.removeAllRanges();
    check(run("reveal", code.span, code.text, document.URL), "restore a quote inside scrollable code");
    check(pre.scrollTop > 0 && pre.scrollLeft > 0, "scroll both axes inside the code pane");
    const codeRect = selection.getRangeAt(0).getBoundingClientRect();
    const pane = pre.getBoundingClientRect();
    check(codeRect.top >= pane.top && codeRect.bottom <= pane.bottom, "reveal code inside the pane");
    const long = document.createTextNode("x".repeat(8191) + "🐕".repeat(30));
    document.body.append(long);
    select(long, 0, long, long.length);
    const shortened = JSON.parse(run("capture"));
    check(shortened.text.length === 8191 && shortened.span === null,
          "bound large selections without keeping a truncated surrogate or span");
    document.body.insertAdjacentHTML("afterbegin",
        '<h1>Report outline</h1><h2 hidden>Hidden heading</h2><h2>Common <b>finding</b></h2>');
    document.body.insertAdjacentHTML("beforeend",
        '<h2 id="other-heading">Common finding</h2><h3 aria-hidden="true">Decorative heading</h3>');
    const headings = JSON.parse(run("outline", null, null, document.URL));
    check(headings.map(({level, title}) => [level, title].join(" ")).join(",") ===
          "1 Report outline,2 Common finding,2 Common finding", "scan visible document headings");
    const target = document.getElementById("other-heading");
    check(headings[1].index !== headings[2].index, "distinguish repeated headings");
    check(!run("section", null, null, document.URL + "#old", null, null, headings[2]),
          "ignore a stale document request");
    check(!run("section", null, null, document.URL, null, null, {...headings[2], title: "Changed"}),
          "check the selected heading");
    window.scrollTo(0, 0);
    check(run("section", null, null, document.URL, null, null, headings[2]), "jump to a heading");
    check(location.hash === "#other-heading", "name the selected heading in the portable report link");
    check(target.getBoundingClientRect().top < window.innerHeight * 0.95, "show the correct heading");
    check(document.activeElement === target && target.tabIndex === -1,
          "focus the exact heading without adding a tab stop");
    const continuation = document.createElement("a");
    continuation.href = "#linked-diff";
    continuation.textContent = "Review related code";
    target.after(continuation);
    continuation.focus();
    check(document.activeElement === continuation, "focus a related link after returning to the report");
    const inserted = target.cloneNode(true);
    inserted.id = "inserted-heading";
    inserted.removeAttribute("tabindex");
    target.before(inserted);
    check(run("section", null, null, document.URL, null, null, headings[2])
          && document.activeElement === target, "keep the exact heading after inserting a duplicate");
    target.remove();
    check(!run("section", null, null, document.URL, null, null, headings[2]),
          "ignore a removed heading even when an identical title remains at its old index");
    inserted.replaceWith(target);
    for (let index = 0; index < 180; index++) {
        const section = document.createElement("h3");
        section.textContent = `Generated finding ${index + 1}`;
        document.body.append(section);
    }
    const last = document.createElement("h2");
    last.textContent = "Final changes to review";
    last.setAttribute("tabindex", "0");
    document.body.append(last);
    const longOutline = JSON.parse(run("outline", null, null, document.URL));
    check(longOutline.length === 184 && longOutline.at(-1).title === last.textContent,
          "include the final heading of a long report");
    check(run("section", null, null, document.URL, null, null, longOutline.at(-1)),
          "jump past the first 64 headings");
    check(location.hash === "", "clear the previous fragment for a heading without an ID");
    check(last.getBoundingClientRect().top < window.innerHeight, "reveal the final heading");
    check(document.activeElement === last && last.getAttribute("tabindex") === "0",
          "honor a report's existing keyboard behavior");
    check(!target.hasAttribute("tabindex"), "remove the previous heading's temporary focus anchor");
    const outlineSection = document.createElement("details");
    outlineSection.innerHTML = `<summary>Follow-up findings</summary>
        <h3 id="folded-heading">Follow-up context</h3>
        <div style="display:none"><h4>Excluded context</h4></div>`;
    document.body.append(outlineSection);
    const outlineWithFolded = JSON.parse(run("outline", null, null, document.URL));
    const foldedHeading = outlineWithFolded.find(entry => entry.title === "Follow-up context");
    check(foldedHeading && !outlineSection.open, "find a heading inside a closed report section");
    check(!outlineWithFolded.some(entry => entry.title === "Excluded context"),
          "omit a deliberately hidden heading inside a closed section");
    check(run("section", null, null, document.URL, null, null, foldedHeading) && outlineSection.open,
          "open only the section that holds the requested heading");
    check(document.activeElement.id === "folded-heading",
          "focus the requested heading after opening the section");
    check(location.hash === "#folded-heading", "open the portable section inside a disclosure");
    const reserved = document.createElement("h3");
    reserved.id = "collie-review?line=1";
    reserved.textContent = "An authored heading with a reserved ID";
    document.body.append(reserved);
    const reservedHeading = JSON.parse(run("outline", null, null, document.URL)).at(-1);
    check(run("section", null, null, document.URL, null, null, reservedHeading) && !location.hash,
          "keep an authored heading ID from becoming a Review action");
    check(last.getAttribute("tabindex") === "0", "preserve an existing tab stop after blur");
    const reading = document.createElement("details");
    reading.open = true;
    reading.innerHTML = '<summary>Reading position</summary>';
    for (let index = 0; index < 8; index++) {
        const paragraph = document.createElement("p");
        paragraph.textContent = `Finding ${index + 1} explains its changes. `.repeat(18);
        reading.append(paragraph);
    }
    document.body.append(reading);
    const readingTarget = reading.querySelectorAll("p")[5];
    const fixed = document.createElement("p");
    fixed.style = "position:fixed;top:0;left:0;right:0;margin:0;background:white";
    fixed.textContent = "Persistent page navigation";
    document.body.append(fixed);
    const tail = document.createElement("div");
    tail.style.height = "100vh";
    document.body.append(tail);
    readingTarget.scrollIntoView({behavior: "instant"});
    const savedReading = run("reading-point", null, null, document.URL);
    check(savedReading?.path?.reduce((node, index) => node.childNodes[index], document.body)
          === readingTarget.firstChild, "remember the visible report text instead of fixed chrome");
    const nativeScroll = window.scrollY;
    reading.style.width = "260px";
    reading.open = false;
    window.scrollTo(0, 0);
    check(!run("reveal-reading-point", null, null, document.URL + "#elsewhere",
               null, null, null, savedReading), "ignore a stale reading restore");
    check(!reading.open && window.scrollY === 0, "keep the page still on a stale reading restore");
    const focusedBeforeReadingRestore = document.activeElement;
    check(run("reveal-reading-point", null, null, document.URL, null, null, null, savedReading),
          "restore the visible text after layout reflow");
    check(reading.open && readingTarget.getBoundingClientRect().top <= 48
          && readingTarget.getBoundingClientRect().bottom > 0 && window.scrollY !== nativeScroll,
          "reopen the disclosure and restore the same paragraph at a new offset");
    check(document.activeElement === focusedBeforeReadingRestore,
          "restoring reading must leave keyboard focus alone");
    // The first click can arrive before the host transfers its port. The next click
    // arrives long after the old tap-delay window would have done its one read.
    new Function(`DRAFT_CHANNEL`)();
    const drafts = globalThis.collieAndroidDraftChannel;
    const messages = [];
    const messageChannel = new MessageChannel();
    messageChannel.port1.onmessage = event => {
        messages.push(JSON.parse(event.data));
        if (messages.length === 2) {
            document.getElementById("result").textContent =
                messages[0].paint === 7 && messages[0].index === 3
                && messages[0].rect.join() === "4,8,32,16"
                && messages[1].paint === 8 && messages[1].index === null ? "PASS" : "FAIL lost draft identity";
        }
    };
    drafts.postMessage({ paint: 7, index: 3, rect: [4, 8, 32, 16] });
    const widget = document.body.appendChild(document.createElement("iframe"));
    const widgetChannel = new MessageChannel();
    window.dispatchEvent(new MessageEvent("message", {
        source: widget.contentWindow,
        data: "collie-report-drafts",
        ports: [widgetChannel.port2],
    }));
    widget.remove();
    widgetChannel.port1.close();
    widgetChannel.port2.close();
    window.postMessage("collie-report-drafts", "*", [messageChannel.port2]);
    setTimeout(() => drafts.postMessage({ paint: 8, index: null, rect: null }), 75);
} catch (error) {
    document.getElementById("result").textContent = `FAIL ${error}`;
}
</script>
</body>
"""
    # Embed the JavaScript source as a string without changing its escapes.
    html = html.replace("`SCRIPT_BODY`", json.dumps(script))
    html = html.replace("`DRAFT_CHANNEL`", json.dumps(channel))
    with tempfile.TemporaryDirectory(prefix="collie-report-selection-") as directory:
        fixture = Path(directory) / "report.html"
        fixture.write_text(html, encoding="utf-8")
        result = subprocess.run(
            [
                chromium,
                "--headless",
                "--disable-gpu",
                "--disable-dev-shm-usage",
                *browser_flags,
                f"--user-data-dir={directory}/profile",
                "--virtual-time-budget=1000",
                "--dump-dom",
                fixture.as_uri(),
            ],
            text=True,
            capture_output=True,
            timeout=25,
            check=False,
        )
        if result.returncode or '<output id="result">PASS</output>' not in result.stdout:
            rendered = next((line for line in result.stdout.splitlines() if "<output" in line), "")
            raise SystemExit(rendered or result.stderr)
    print("PASS report ranges, heading jumps, reflowed reading positions, and draft messages")


if __name__ == "__main__":
    if len(sys.argv) < 2:
        raise SystemExit("Usage: test-report-selection.py /path/to/chromium [BROWSER_FLAGS ...]")
    main(sys.argv[1], sys.argv[2:])
