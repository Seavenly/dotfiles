// This is the function body passed to WebKit's isolated report world.
const selection = window.getSelection();
if (!selection || !document.body) return null;

function point(node, offset) {
    const path = [];
    while (node !== document.body) {
        const parent = node.parentNode;
        if (!parent || path.length === 32) return null;
        path.push(Array.prototype.indexOf.call(parent.childNodes, node));
        node = parent;
    }
    return { path: path.reverse(), offset };
}

function resolve(point) {
    if (!point || !Array.isArray(point.path) || point.path.length > 32) return null;
    let node = document.body;
    for (const index of point.path) {
        if (!Number.isSafeInteger(index) || index < 0) return null;
        node = node.childNodes[index];
        if (!node) return null;
    }
    const length = node.nodeType === Node.TEXT_NODE ? node.length : node.childNodes.length;
    if (!Number.isSafeInteger(point.offset) || point.offset < 0 || point.offset > length) {
        return null;
    }
    return node;
}

if (action === "capture") {
    if (!selection.rangeCount || selection.isCollapsed) return null;
    const quote = String(selection);
    if (!quote) return null;
    const range = selection.getRangeAt(0);
    const start = point(range.startContainer, range.startOffset);
    const end = point(range.endContainer, range.endOffset);
    const text = quote.slice(0, 8192).replace(/[\uD800-\uDBFF]$/, "");
    const span = start && end && text === quote ? { start, end } : null;
    const box = range.getBoundingClientRect();
    const rect = [box.left, box.top, box.width, box.height].every(Number.isFinite)
        ? [box.left, box.top, box.width, box.height] : null;
    return JSON.stringify({ text, span, rect });
}

if (action === "reading-point") {
    if (document.URL !== address || window.scrollY <= 0 || !document.caretRangeFromPoint) {
        return null;
    }
    // Sample readable text near the top, skipping space between sections and
    // persistent navigation that moves with the reader.
    for (let y = 20; y <= Math.min(100, window.innerHeight - 1); y += 20) {
        for (const fraction of [0.1, 0.5, 0.9]) {
            const range = document.caretRangeFromPoint(window.innerWidth * fraction, y);
            const node = range?.startContainer;
            if (node?.nodeType !== Node.TEXT_NODE || !node.textContent.trim()) continue;
            const box = range.getBoundingClientRect();
            if (box.height <= 0 || y < box.top - 2 || y > box.bottom + 2) continue;
            let pinned = false;
            for (let element = node.parentElement; element; element = element.parentElement) {
                const {position} = getComputedStyle(element);
                if (position === "fixed" || position === "sticky") {
                    pinned = true;
                    break;
                }
            }
            if (!pinned) {
                const saved = point(node, range.startOffset);
                if (saved) return saved;
            }
        }
    }
    return null;
}

if (action === "reveal-reading-point") {
    if (document.URL !== address) return false;
    const node = resolve(readingPoint);
    if (node?.nodeType !== Node.TEXT_NODE || !node.textContent.trim()) return false;
    const range = document.createRange();
    range.setStart(node, readingPoint.offset);
    range.collapse(true);
    const restore = expandDetails(closedDetails([node]));
    const box = range.getBoundingClientRect();
    if (box.height <= 0 || !Number.isFinite(box.top) || closedDetails([node]).length) {
        restore();
        return false;
    }
    window.scrollBy({top: box.top - 20, behavior: "instant"});
    return true;
}

if (action === "outline" || action === "section") {
    if (document.URL !== address) return null;
    const nodes = document.querySelectorAll("h1,h2,h3,h4,h5,h6");
    const describe = (element, index) => {
        if (!element || element.closest("[hidden],[aria-hidden=true]")
            || getComputedStyle(element).visibility !== "visible") {
            return null;
        }
        let headingText = element.innerText;
        if (!element.getClientRects().length || !headingText.trim()) {
            if (!closedDetails([element]).length) return null;
            for (let ancestor = element; ancestor; ancestor = ancestor.parentElement) {
                const style = getComputedStyle(ancestor);
                if (style.display === "none" || style.contentVisibility === "hidden") return null;
            }
            headingText = element.textContent;
        }
        const title = headingText.replace(/\s+/g, " ").trim()
            .slice(0, 160).replace(/[\uD800-\uDBFF]$/, "");
        return title ? {index, title, level: Number(element.tagName[1])} : null;
    };
    if (action === "outline") {
        const headings = [];
        const anchors = new WeakMap();
        for (let index = 0; index < Math.min(nodes.length, 2048); index++) {
            const entry = describe(nodes[index], index);
            if (entry) {
                anchors.set(nodes[index], index);
                headings.push(entry);
            }
        }
        globalThis.collieOutlineSnapshot = {address, anchors};
        return JSON.stringify(headings);
    }
    if (!Number.isSafeInteger(heading?.index) || heading.index < 0 || heading.index >= 2048) {
        return false;
    }
    const snapshot = globalThis.collieOutlineSnapshot;
    if (!snapshot || snapshot.address !== address) return false;
    const target = Array.prototype.find.call(nodes, node => snapshot.anchors.get(node) === heading.index);
    const current = describe(target, heading.index);
    if (!current || current.level !== heading.level || current.title !== heading.title) return false;
    const restore = expandDetails(closedDetails([target]));
    if (!target.getClientRects().length || closedDetails([target]).length) {
        restore();
        return false;
    }
    const previousFocus = globalThis.collieOutlineFocus;
    if (previousFocus && previousFocus.target !== target) previousFocus.clear();
    if (!target.hasAttribute("tabindex")) {
        target.setAttribute("tabindex", "-1");
        const clear = () => {
            target.removeEventListener("blur", clear);
            globalThis.collieOutlineFocus = null;
            if (target.getAttribute("tabindex") === "-1") target.removeAttribute("tabindex");
        };
        globalThis.collieOutlineFocus = {target, clear};
        target.addEventListener("blur", clear);
    }
    target.focus({preventScroll: true});
    if (document.activeElement !== target && globalThis.collieOutlineFocus?.target === target) {
        globalThis.collieOutlineFocus.clear();
    }
    target.scrollIntoView({behavior: "instant", block: "start", inline: "nearest"});
    const id = target.id;
    let fragment = "";
    if (id && id.length <= 1024 && !/^(collie|rune)-review\?/.test(id)
        && !/[\u0000-\u001F\u007F-\u009F]/.test(id)
        && document.querySelectorAll("#" + CSS.escape(id)).length === 1) {
        const encoded = encodeURIComponent(id);
        if (encoded.length <= 1024) fragment = "#" + encoded;
    }
    if (location.hash !== fragment) {
        const destination = new URL(address);
        destination.hash = fragment;
        history.replaceState(history.state, "", destination);
        snapshot.address = document.URL;
    }
    return true;
}

function savedRange(span) {
    const start = resolve(span?.start);
    const end = resolve(span?.end);
    if (!start || !end) return null;
    const range = document.createRange();
    range.setStart(start, span.start.offset);
    range.setEnd(end, span.end.offset);
    return range.collapsed ? null : range;
}

function bringIntoView(range) {
    const scrollable = /^(auto|scroll|hidden)$/;
    const start = range.startContainer;
    const first = start.nodeType === Node.ELEMENT_NODE ? start : start.parentElement;
    for (let element = first; element && element !== document.scrollingElement;
         element = element.parentElement) {
        const style = getComputedStyle(element);
        const rect = range.getClientRects()[0];
        const bounds = element.getBoundingClientRect();
        const top = bounds.top + element.clientTop;
        const left = bounds.left + element.clientLeft;
        if (element.scrollHeight > element.clientHeight && scrollable.test(style.overflowY)
            && (rect.top < top || rect.bottom > top + element.clientHeight)) {
            element.scrollTop += rect.top - top - element.clientHeight / 3;
        }
        if (element.scrollWidth > element.clientWidth && scrollable.test(style.overflowX)
            && (rect.left < left || rect.left >= left + element.clientWidth)) {
            element.scrollLeft += rect.left - left - element.clientWidth / 3;
        }
    }
    const rect = range.getClientRects()[0];
    window.scrollBy(
        rect.left < 0 || rect.left >= window.innerWidth ? rect.left - window.innerWidth / 3 : 0,
        rect.top - window.innerHeight / 3
    );
}

function closedDetails(nodes) {
    const sections = new Set();
    for (const node of nodes) {
        const first = node.nodeType === Node.ELEMENT_NODE ? node : node.parentElement;
        for (let child = first; child?.parentElement; child = child.parentElement) {
            const parent = child.parentElement;
            if (parent.tagName === "DETAILS" && !parent.open &&
                child !== parent.querySelector(":scope > summary")) {
                sections.add(parent);
            }
        }
    }
    return [...sections];
}

function expandDetails(sections) {
    const groupNames = new Set(sections.map(section => section.getAttribute("name")).filter(Boolean));
    const openPeers = groupNames.size ? [...document.querySelectorAll("details[open][name]")]
        .filter(section => groupNames.has(section.getAttribute("name"))) : [];
    for (const section of sections) section.open = true;
    return () => {
        for (const section of sections) section.open = false;
        for (const section of openPeers) section.open = true;
    };
}

const HOVER = "collie-draft-hover";

// The saved comments under a point, leaving links and controls to themselves.
function commentsAt(x, y, target = document.elementFromPoint(x, y)) {
    const entries = globalThis.collieDraftClickState?.entries ?? [];
    if (!entries.length || target?.closest?.("a, button, input, select, textarea, summary")) return [];
    return entries.filter(({ range }) => Array.from(range.getClientRects()).some(
        rect => rect.left <= x && x < rect.right && rect.top <= y && y < rect.bottom
    ));
}

function trackDraftClicks(entries, paint) {
    const channel = globalThis.collieAndroidDraftChannel ?? window.webkit?.messageHandlers?.collieDraft;
    if (!channel) return;
    const state = globalThis.collieDraftClickState ??= { listening: false };
    state.entries = entries;
    state.paint = paint;
    if (state.listening) return;
    state.listening = true;
    const hits = event => event.ctrlKey || event.metaKey || event.shiftKey
        ? [] : commentsAt(event.clientX, event.clientY, event.target);
    // A saved comment opens with a plain click, so show it can be clicked.
    document.addEventListener("mousemove", event => {
        if (event.buttons) return;
        document.documentElement.classList.toggle(HOVER, hits(event).length > 0);
    }, { capture: true, passive: true });
    document.addEventListener("click", event => {
        if (!event.isTrusted || event.button !== 0) return;
        // Dragging across a comment selects text rather than opening it.
        if (!window.getSelection()?.isCollapsed) return;
        const found = hits(event);
        if (!found.length) return;
        event.preventDefault();
        const box = found[0].range.getBoundingClientRect();
        const rect = [box.left, box.top, box.width, box.height].every(Number.isFinite)
            ? [box.left, box.top, box.width, box.height] : null;
        channel.postMessage({
            paint: state.paint,
            index: found.length === 1 ? found[0].index : null,
            rect,
        });
    }, true);
}

if (new URL(address).href !== document.URL) return false;
if (action === "hover") {
    const over = Number.isFinite(x) && Number.isFinite(y) && commentsAt(x, y).length > 0;
    document.documentElement.classList.toggle(HOVER, over);
    return over;
}
if (action === "step") {
    // The next comment below the reading line, a third of the way down, or the one above it.
    const line = window.innerHeight / 3;
    const placed = (globalThis.collieDraftClickState?.entries ?? [])
        .map(entry => ({ range: entry.range, top: entry.range.getClientRects()[0]?.top }))
        .filter(entry => Number.isFinite(entry.top))
        .sort((a, b) => a.range.compareBoundaryPoints(Range.START_TO_START, b.range));
    if (!placed.length) return false;
    const target = direction > 0
        ? placed.find(entry => entry.top > line + 2) ?? placed[0]
        : placed.findLast(entry => entry.top < line - 2) ?? placed[placed.length - 1];
    bringIntoView(target.range);
    selection.removeAllRanges();
    selection.addRange(target.range);
    return true;
}
if (action === "mark") {
    if (!CSS.highlights || typeof Highlight !== "function" || !Array.isArray(marks)) return false;
    const name = "collie-review-drafts";
    const activeName = "collie-review-active";
    const unspaced = text => text.replace(/\s+/g, "");
    const entries = marks.slice(0, 128).flatMap(({ span, quote, active }, index) => {
        const range = savedRange(span);
        return range && unspaced(range.toString()) === unspaced(quote)
            ? [{ index, range, active: active === true }] : [];
    });
    trackDraftClicks(entries.filter(entry => !entry.active), paint);
    if (!document.getElementById(name)) {
        const style = document.createElement("style");
        style.id = name;
        // Saved comments read clearly on light and dark pages; the one being written takes
        // a selection's blue, so it stands apart from them.
        style.textContent = `::highlight(${name}) {
            background-color: rgba(167, 128, 240, 0.38);
            text-decoration: underline solid #a47ff0;
        }
        ::highlight(${activeName}) {
            background-color: rgba(90, 140, 255, 0.5);
            text-decoration: underline solid #6f9dff;
        }
        html.${HOVER}, html.${HOVER} * { cursor: pointer !important; }`;
        document.head.append(style);
    }
    const paintAll = (highlight, ranges) => ranges.length
        ? CSS.highlights.set(highlight, new Highlight(...ranges))
        : CSS.highlights.delete(highlight);
    paintAll(name, entries.filter(entry => !entry.active).map(entry => entry.range));
    paintAll(activeName, entries.filter(entry => entry.active).map(entry => entry.range));
    if (!entries.some(entry => !entry.active)) {
        document.documentElement.classList.remove(HOVER);
    }
    return true;
}
if (action !== "reveal") return false;
const range = savedRange(span);
if (!range) return false;
const sections = closedDetails([range.startContainer, range.endContainer]);
const previous = Array.from(
    { length: selection.rangeCount },
    (_, index) => selection.getRangeAt(index).cloneRange()
);
const restore = expandDetails(sections);
const visible = range.getClientRects().length > 0;
if (visible) {
    selection.removeAllRanges();
    selection.addRange(range);
}
// Selection text includes visual line breaks that Range.toString() can omit.
if (!visible || String(selection) !== quote) {
    restore();
    if (visible || sections.length) {
        selection.removeAllRanges();
        for (const saved of previous) selection.addRange(saved);
    }
    return false;
}
bringIntoView(range);
return true;
