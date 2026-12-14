#!/usr/bin/env python3
"""Exercise a locally generated Collie gallery at phone and desktop widths."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile


HARNESS = """<!doctype html><meta charset="utf-8">
<output id="result">Waiting for gallery</output>
<iframe height="650"></iframe>
<script>
const pane = document.querySelector('iframe');
const result = document.querySelector('output');
pane.onload = () => {
  try {
    const doc = pane.contentDocument;
    const control = id => doc.getElementById(id);
    const check = (condition, message) => {
      if (!condition) throw new Error(pane.width + 'px: ' + message);
    };
    const key = name => doc.activeElement.dispatchEvent(new KeyboardEvent('keydown',
      {key:name, bubbles:true, cancelable:true}));
    const layout = control('layout');
    const mobile = control('mobile');
    const image = control('preview');
    for (const width of [205, 320, 412, 540, 541, 1080]) {
      pane.width = width;
      const fits = () => doc.documentElement.scrollWidth <= doc.documentElement.clientWidth;
      check(fits(), 'gallery overflows');
      check(image.naturalWidth > 0, 'first capture missing');
      check(control('zoom'), 'missing original size control');
      const fitted = image.width;
      control('zoom').click();
      check(fits() && image.width === image.naturalWidth, 'original size overflows or scales');
      control('frame').focus();
      key('Escape');
      check(image.width === fitted && doc.activeElement === control('zoom'), 'Fit or focus');
      if (width <= 540) {
        for (const field of [layout, mobile]) {
          check(field.offsetHeight >= 44 && field.offsetWidth === layout.parentElement.clientWidth,
                'selector cramped ' + field.id + ' ' + field.offsetWidth + ' × ' + field.offsetHeight);
        }
        check(mobile.length > 1, 'first group needs several views');
        const start = mobile.value;
        for (const id of ['next', 'previous']) {
          check(control(id)?.offsetHeight >= 44, id + ' missing or too short');
          control(id).click();
          check((mobile.value === start) === (id === 'previous'), id + ' navigation');
        }
      }
      const first = mobile.value;
      key('ArrowLeft');
      check(first !== mobile.value, 'keyboard did not wrap');
      key('ArrowRight');
      check(first === mobile.value, 'keyboard did not return');
    }
    result.textContent = 'PASS';
  } catch (error) {
    result.textContent = String(error);
  }
  pane.remove();
};
pane.srcdoc = __GALLERY__;
document.currentScript.remove();
</script>"""


def main(chromium, gallery, flags):
    source = json.dumps(Path(gallery).read_text(encoding="utf-8")).replace("<", r"\u003c")
    with tempfile.TemporaryDirectory(prefix="collie-gallery-") as directory:
        page = Path(directory) / "check.html"
        page.write_text(HARNESS.replace("__GALLERY__", source), encoding="utf-8")
        run = subprocess.run([
            chromium, "--headless", "--disable-gpu", *flags,
            f"--user-data-dir={directory}/profile", "--virtual-time-budget=3000",
            "--dump-dom", page.as_uri(),
        ], text=True, capture_output=True, timeout=30)
        if run.returncode or '<output id="result">PASS</output>' not in run.stdout:
            raise SystemExit((run.stdout or run.stderr)[:800])
    print("PASS gallery width, touch controls, zoom, keyboard navigation and focus")


if __name__ == "__main__":
    if len(sys.argv) < 3:
        raise SystemExit("Usage: test-component-gallery.py CHROMIUM GALLERY.html [BROWSER_FLAGS ...]")
    main(sys.argv[1], sys.argv[2], sys.argv[3:])
