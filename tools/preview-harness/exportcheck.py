#!/usr/bin/env python3
"""End-to-end check for the `X` → standalone HTML export (preview-harness).

The artifact is built by ``buildExportArtifact()`` in the page, so the whole
contract is reachable from a headless browser with no Rust host and no native
Save dialog: build the HTML in the live page, then LOAD IT BACK and compare what
it renders against what the preview renders.

Loading it back is the point. Everything this catches is a case where the HTML
is produced without error and merely renders differently — the export inlines
the theme's text into a <style>, so a stylesheet that relies on anything
resolved relative to its own URL quietly stops working:

  * bunko.css is `@import url("tategaki.css")` plus overrides. In the artifact
    that relative import resolved against the ARTIFACT's location, 404'd, and
    the entire vertical-writing base was lost — the export came out horizontal
    while every bunko-owned property (字数, 行数, ノンブル) still looked right,
    which is exactly why it went unnoticed.

The artifact is served back through Playwright's request interception, so
nothing is written to disk.

Usage:
    python tools/preview-harness/exportcheck.py [--channel msedge|chrome]

Requires: playwright (module) + a system Chromium (Edge/Chrome).
"""

import argparse
import json
import re
import os
import sys
import threading
from http.server import ThreadingHTTPServer

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import serve  # noqa: E402
import shoot  # noqa: E402

try:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")
except Exception:  # noqa: BLE001
    pass

FAILURES = []
CHECKS = 0

ARTIFACT_PATH = "/__artifact.html"


def check(label, cond, detail=""):
    global CHECKS
    CHECKS += 1
    if cond:
        print("  ok   %s" % label)
    else:
        print("  FAIL %s %s" % (label, detail))
        FAILURES.append(label)


# Properties that must survive the round trip. Deliberately a mix of what the
# theme itself owns and what it inherits from a theme it imports.
PROBE = """() => {
  const p = document.getElementById('preview');
  if (!p) return null;
  const cs = getComputedStyle(p);
  const first = p.querySelector(':scope > .md-page');
  return {
    writingMode: cs.writingMode,
    fontFamily: cs.fontFamily,
    fontWeight: cs.fontWeight,
    fontStyle: cs.fontStyle,
    fontSize: cs.fontSize,
    lineHeight: cs.lineHeight,
    height: cs.height,
    maxWidth: cs.maxWidth,
    textOrientation: cs.textOrientation,
    pageLines: (cs.getPropertyValue('--md-page-lines') || '').trim(),
    pages: p.querySelectorAll(':scope > .md-page').length,
    breaks: p.querySelectorAll(':scope > .md-page-break').length,
    nombre: first ? getComputedStyle(first, '::after').display : null,
    // Ruby: the annotation must survive as real markup AND keep its computed size --
    // the #preview rt rules live in the document's first <style>, which is what the
    // artifact inlines, so a change to how that block is snapshotted shows up here.
    rubyCount: p.querySelectorAll('ruby').length,
    rtCount: p.querySelectorAll('rt').length,
    rtFontSize: (() => { const rt = p.querySelector('rt');
                         return rt ? getComputedStyle(rt).fontSize : null; })(),
    rtPosition: (() => { const r = p.querySelector('ruby');
                         return r ? getComputedStyle(r).rubyPosition : null; })(),
    // bunko cancels the annotation's line-box reservation here; if that margin is lost
    // in the artifact, the 行取り grid silently drifts and `pages` above moves with it.
    rtMarginBlockStart: (() => { const rt = p.querySelector('rt');
                                 return rt ? getComputedStyle(rt).marginBlockStart : null; })(),
  };
}"""

# The ruby run is load-bearing, not decoration: <ruby> is the one inline element whose
# annotation reserves space outside the line box, so it is the thing most likely to make
# an exported bunko artifact paginate differently from the preview it was built from.
VERTICAL_MD = "# 縦組みの書き出し\n\n" + "".join(
    "## 第%d節\n\n%s\n\n%s\n\n" % (
        i + 1,
        "この文書は書き出したあとも縦組みのままでなければならない。" * 8,
        "｜雪国《ゆきぐに》の冬は朝が遅く、｜炉端《ろばた》では湯が沸いている。" * 4)
    for i in range(4))

PLAIN_MD = "# 横組みの文書\n\n本文本文本文。\n\n## 見出し\n\nもう少し本文。\n"


def start_harness(port, repo_root, assets_dir):
    httpd = ThreadingHTTPServer(("127.0.0.1", port), serve.Handler)
    httpd.repo_root = repo_root
    httpd.assets_dir = assets_dir
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    return httpd


def run_style(browser, base_url, doc, style, vertical, font_scale=None, width_scale=None,
              body_font=None):
    """Build the artifact under `style`, load it back, and diff the two.

    `font_scale` seeds the body text multiplier (Ctrl +/-/0) and `width_scale`
    the content width one (the S modal's 本文の幅 row). They matter here because
    buildExportArtifact() snapshots only the document's FIRST <style>, so
    #font-scale-style / #width-scale-style have to be carried out explicitly the
    way the @user-vars overrides are -- and at the default each of those elements
    is empty, which means every other case in this file would pass with the carry
    missing entirely.
    """
    ctx = browser.new_context(viewport={"width": 1440, "height": 900})
    page = ctx.new_page()
    page.set_default_timeout(20000)
    page.add_init_script(shoot.style_init_script(style))
    if font_scale is not None:
        page.add_init_script(
            "(() => { try { localStorage.setItem('fontScale', %s); } catch (e) {} })()"
            % json.dumps(str(font_scale)))
    if width_scale is not None:
        page.add_init_script(
            "(() => { try { localStorage.setItem('widthScale', %s); } catch (e) {} })()"
            % json.dumps(str(width_scale)))
    if body_font is not None:
        page.add_init_script(
            "(() => { try { localStorage.setItem('bodyFont', %s);"
            " localStorage.setItem('bodyFontWeight', '300');"
            " localStorage.setItem('bodyFontItalic', 'on'); } catch (e) {} })()"
            % json.dumps(body_font))
    page.goto(base_url + doc, wait_until="domcontentloaded")
    page.wait_for_function(
        "() => { const p=document.getElementById('preview'); return p && p.children.length>0; }")
    if vertical:
        page.wait_for_function(
            "() => /^vertical/.test(getComputedStyle(document.getElementById('preview')).writingMode)")
    page.wait_for_timeout(400)

    live = page.evaluate(PROBE)
    html = page.evaluate("async () => (await buildExportArtifact({})).html")

    # Serve the artifact back without touching the filesystem.
    failed = []
    page2 = ctx.new_page()
    page2.set_default_timeout(20000)
    page2.route("**" + ARTIFACT_PATH,
                lambda route: route.fulfill(status=200, content_type="text/html; charset=utf-8", body=html))
    page2.on("requestfailed", lambda r: failed.append(r.url))
    page2.goto(base_url.split("/index.html")[0] + ARTIFACT_PATH, wait_until="load")
    page2.wait_for_timeout(400)
    art = page2.evaluate(PROBE)

    label = style or "既定"
    if font_scale is not None:
        label += " @ %sx" % font_scale
    if width_scale is not None:
        label += " @ width %sx" % width_scale
    if body_font is not None:
        label += " @ " + body_font
    print("\n[%s]" % label)
    check("the artifact renders a #preview", art is not None, art)
    if art is None:
        ctx.close()
        return
    if body_font is not None:   # or the comparison below would hold vacuously
        check("the live preview is set in %s" % body_font,
              live["fontFamily"].strip('"').startswith(body_font), live["fontFamily"])
        check("...in weight 300 italic", (live["fontWeight"], live["fontStyle"]) == ("300", "italic"),
              (live["fontWeight"], live["fontStyle"]))
    for key in ("writingMode", "textOrientation", "fontFamily", "fontWeight", "fontStyle", "fontSize",
                "lineHeight", "height", "maxWidth", "pageLines", "pages", "breaks", "nombre",
                "rubyCount", "rtCount", "rtFontSize", "rtPosition", "rtMarginBlockStart"):
        check("%s survives the export (%s)" % (key, json.dumps(live[key], ensure_ascii=False)),
              art[key] == live[key], "artifact=%s" % json.dumps(art[key], ensure_ascii=False))
    # An unresolved relative @import is the failure this file exists for: it
    # produces no error, just a stylesheet that does half its job.
    check("no unresolved relative @import is left in the artifact",
          "@import" not in html or "url(\"tategaki.css\")" not in html,
          "found a bare relative @import")
    check("the artifact requests nothing that fails", not failed, failed[:3])
    ctx.close()


def run_cursor_block(browser, base_url, doc):
    """The editor's cursor-block tint must not reach paper or an artifact.

    Two independent kills, because they fail independently:

      * the HTML artifact strips the CLASS from the clone. Required, not
        belt-and-braces: buildExportArtifact() inlines the document's FIRST
        <style>, which is the one carrying the .md-cursor-line rule, so leaving
        the class ships the tint. It matters most in the workspace multi-file
        loop, which renders OTHER files while the reader's cursor line is still
        remembered and would stamp a tint into every exported page.
      * the PDF is killed by a rule in the existing @media print block, not by
        JS in __beforePdfPrint(). Asserted here with emulate_media rather than
        in pdfcheck.py because a computed background is a fact and a faint tint
        in a rendered PDF is a guess.
    """
    ctx = browser.new_context(viewport={"width": 1440, "height": 900})
    page = ctx.new_page()
    page.set_default_timeout(20000)
    page.goto(base_url + doc, wait_until="domcontentloaded")
    page.wait_for_function(
        "() => { const p=document.getElementById('preview'); return p && p.children.length>0; }")
    page.wait_for_timeout(300)

    line = page.evaluate(
        "() => { const e = document.querySelectorAll('#preview [data-line]');"
        " return e.length ? parseInt(e[e.length-1].getAttribute('data-line'),10) : 0; }")
    page.evaluate("() => localStorage.setItem('cursorBlock', 'on')")
    page.evaluate("(l) => window.applyEditorCursor(l)", line)
    page.wait_for_timeout(80)

    print("\n[cursor block]")
    tinted = page.evaluate("() => document.querySelectorAll('#preview .md-cursor-line').length")
    check("the live preview is tinted to begin with", tinted == 1, "got %d" % tinted)

    # @media print must neutralize it on the live DOM (the PDF path).
    page.emulate_media(media="print")
    page.wait_for_timeout(60)
    bg = page.evaluate(
        "() => { const el = document.querySelector('#preview .md-cursor-line');"
        " return el ? getComputedStyle(el).backgroundColor : null; }")
    check("@media print neutralizes the tint (%s)" % bg,
          bg in ("rgba(0, 0, 0, 0)", "transparent"), bg)
    page.emulate_media(media="screen")

    html = page.evaluate("async () => (await buildExportArtifact({})).html")
    # The RULE is expected in the artifact -- the first <style> is inlined
    # wholesale and carries it, inert, along with the @media print twin. What
    # must not survive is the class on an ELEMENT, so match the attribute rather
    # than the bare substring.
    worn = re.findall(r'class="[^"]*\bmd-cursor-line\b', html)
    check("no element in the artifact wears md-cursor-line",
          not worn, "%d element(s) kept the class" % len(worn))

    page2 = ctx.new_page()
    page2.set_default_timeout(20000)
    page2.route("**" + ARTIFACT_PATH,
                lambda route: route.fulfill(status=200, content_type="text/html; charset=utf-8", body=html))
    page2.goto(base_url.split("/index.html")[0] + ARTIFACT_PATH, wait_until="load")
    page2.wait_for_timeout(200)
    n = page2.evaluate("() => document.querySelectorAll('.md-cursor-line').length")
    check("the reloaded artifact tints nothing", n == 0, "got %d" % n)
    ctx.close()


PAGEBREAK_MD = "---\npagebreak: h2\n---\n\n# 表題\n\n前書き。\n\n\\newpage\n\n## 一章\n\n本文。\n\n## 二章\n\n本文。\n"


def run_pagebreak(browser, base_url, doc):
    """`\\newpage` markers and front-matter `pagebreak:` headings in the artifact.

    The break element and the heading class must ride along (printing the artifact
    from a browser should still break the page, and the print rules come with the
    inlined first <style>), but the on-screen dashed hint is an authoring aid and
    must not ship.
    """
    ctx = browser.new_context(viewport={"width": 1440, "height": 900})
    page = ctx.new_page()
    page.set_default_timeout(20000)
    page.goto(base_url + doc, wait_until="domcontentloaded")
    page.wait_for_function(
        "() => { const p=document.getElementById('preview'); return p && p.children.length>0; }")
    page.wait_for_timeout(300)
    print("\n[page break]")
    check("the live preview shows the dashed hint",
          page.evaluate("() => document.querySelectorAll('#preview .md-pagebreak-guide').length") == 1,
          "no guide")
    html = page.evaluate("async () => (await buildExportArtifact({})).html")
    check("the artifact keeps the break element",
          len(re.findall(r'class="[^"]*\bmd-pagebreak\b', html)) == 1, "missing .md-pagebreak")
    check("the artifact drops the on-screen hint",
          not re.findall(r'class="[^"]*\bmd-pagebreak-guide\b', html), "guide class shipped")
    check("the artifact keeps the heading break class",
          len(re.findall(r'class="[^"]*\bmd-break-before\b', html)) == 2, "md-break-before count")

    page2 = ctx.new_page()
    page2.set_default_timeout(20000)
    page2.route("**" + ARTIFACT_PATH,
                lambda route: route.fulfill(status=200, content_type="text/html; charset=utf-8", body=html))
    page2.goto(base_url.split("/index.html")[0] + ARTIFACT_PATH, wait_until="load")
    page2.emulate_media(media="print")
    page2.wait_for_timeout(100)
    got = page2.evaluate("""() => ({
      after: getComputedStyle(document.querySelector('.md-pagebreak')).breakAfter,
      before: [...document.querySelectorAll('.md-break-before')].map(e => getComputedStyle(e).breakBefore),
    })""")
    check("printing the artifact still breaks the page", got["after"] == "page"
          and got["before"] == ["page", "page"], got)
    ctx.close()


def run_toc_width(browser, base_url, doc):
    """A dragged TOC width rides into the artifact; the drag handle does not."""
    ctx = browser.new_context(viewport={"width": 1440, "height": 900})
    page = ctx.new_page()
    page.set_default_timeout(20000)
    page.add_init_script(
        "(() => { try { localStorage.setItem('tocWidth', '360'); } catch (e) {} })()")
    page.goto(base_url + doc, wait_until="domcontentloaded")
    page.wait_for_function(
        "() => { const p=document.getElementById('preview'); return p && p.children.length>0; }")
    page.wait_for_timeout(400)
    width_js = ("() => Math.round(document.getElementById('toc-sidebar')"
                ".getBoundingClientRect().width)")
    live_w = page.evaluate(width_js)
    html = page.evaluate("async () => (await buildExportArtifact({})).html")

    page2 = ctx.new_page()
    page2.route("**" + ARTIFACT_PATH,
                lambda route: route.fulfill(status=200, content_type="text/html; charset=utf-8", body=html))
    page2.goto(base_url.split("/index.html")[0] + ARTIFACT_PATH, wait_until="load")
    page2.wait_for_timeout(400)
    print("\n[TOC width]")
    check("the live TOC takes the saved width", live_w == 360, "got %d" % live_w)
    art_w = page2.evaluate(width_js)
    check("the artifact keeps the TOC width", art_w == live_w, "artifact=%d" % art_w)
    check("the artifact has no #toc-resizer",
          page2.evaluate("() => !document.getElementById('toc-resizer')"), "found one")
    ctx.close()


def run_model3d(browser, base_url, doc):
    """The ```model3d rasterization pass.

    A <canvas> serializes without its bitmap, so the artifact would carry an
    empty box unless buildExportArtifact() swaps in a PNG <img>. Two things make
    this different from kataskeve3d's otherwise identical pass and are the reason
    it gets its own checks:

      * the backing store is 2x the logical size, so the PNG's intrinsic width is
        2x and the <img> MUST carry an explicit width or the figure renders at
        double size;
      * that width is read off the clone's data-model3d-w rather than measured,
        because by export time the live canvas may sit in a display:none slide.

    The artifact must also stay fully self-contained: unlike plotly there is no
    CDN script to re-render from, so a request to anything external is a bug.
    """
    ctx = browser.new_context(viewport={"width": 1280, "height": 900})
    page = ctx.new_page()
    page.set_default_timeout(30000)
    page.goto(base_url + doc, wait_until="domcontentloaded")
    page.wait_for_function(
        "() => { const p=document.getElementById('preview'); return p && p.children.length>0; }")
    shoot.wait_for_render(page)

    print("\n[model3d]")
    if not page.evaluate("() => !!(window.Model3D && window.Model3D.available())"):
        print("SKIP model3d export checks: this browser has no WebGL2")
        ctx.close()
        return

    live = page.evaluate("""() => {
        const els = [...document.querySelectorAll('.model3d')];
        return els.map(el => {
            const cv = el.querySelector('canvas');
            return {
                w: Number(el.getAttribute('data-model3d-w')) || null,
                canvasW: cv ? cv.width : null,
            };
        }).filter(r => r.canvasW);
    }""")
    check("the live document has model3d canvases to rasterize", len(live) > 0, live)

    html = page.evaluate("async () => (await buildExportArtifact({})).html")

    failed = []
    external = []
    page2 = ctx.new_page()
    page2.set_default_timeout(30000)
    page2.route("**" + ARTIFACT_PATH,
                lambda route: route.fulfill(status=200, content_type="text/html; charset=utf-8", body=html))
    page2.on("requestfailed", lambda r: failed.append(r.url))
    page2.on("request", lambda r: external.append(r.url)
             if not r.url.startswith("http://127.0.0.1") and not r.url.startswith("data:")
             else None)
    page2.goto(base_url.split("/index.html")[0] + ARTIFACT_PATH, wait_until="load")
    page2.wait_for_timeout(600)

    art = page2.evaluate("""() => {
        const els = [...document.querySelectorAll('.model3d')];
        return els.map(el => {
            const img = el.querySelector('img');
            if (!img) return { img: false };
            return {
                img: true,
                dataUri: (img.getAttribute('src') || '').startsWith('data:image/png'),
                widthAttr: Number(img.getAttribute('width')) || null,
                naturalW: img.naturalWidth,
                complete: img.complete && img.naturalWidth > 0,
            };
        });
    }""")
    stray = page2.evaluate("() => document.querySelectorAll('canvas').length")
    check("no <canvas> element survives into the artifact", stray == 0,
          "%d canvas element(s) left" % stray)
    imgs = [a for a in art if a.get("img")]
    check("every rasterized block became an <img>", len(imgs) == len(live),
          "got %d img(s) for %d canvas(es)" % (len(imgs), len(live)))
    check("each <img> carries an inline data:image/png URI",
          all(a["dataUri"] for a in imgs), imgs[:2])
    check("each <img> actually decodes", all(a["complete"] for a in imgs), imgs[:2])
    want_w = [r["w"] for r in live]
    got_w = [a["widthAttr"] for a in imgs]
    check("each <img> pins its logical width", got_w == want_w,
          "got %r, want %r" % (got_w, want_w))
    # This is the assertion that catches dropping the width attribute: the PNG is
    # intrinsically 2x, so without the pin the figure would render twice as wide.
    got_n = [a["naturalW"] for a in imgs]
    want_n = [a["widthAttr"] * 2 for a in imgs if a["widthAttr"]]
    check("each PNG is intrinsically 2x the pinned width (the SS factor)",
          got_n == want_n, "got %r, want %r" % (got_n, want_n))
    check("the artifact requests nothing that fails", not failed, failed[:3])
    check("the artifact requests nothing external (no CDN, fully self-contained)",
          not external, external[:3])
    ctx.close()


MERMAID_MD = """# Mermaid inspector in the export

```mermaid
flowchart LR
  subgraph S[Plant]
    A_1[Grid] -->|100 kW| B[Inverter]
  end
  B -->|90 kW| C[Load]
  B -->|10 kW| D[Loss]
```

```mermaid
sequenceDiagram
  Alice->>Bob: Hi
```
"""


def run_mermaid_inspector(browser, base_url, doc, tmpdir):
    """The embedded Mermaid inspector (inspector.md, "Embedded in an HTML export").

    The artifact ships the inspector page but NOT mermaid: the exported SVG is
    reused, and the edge endpoints it cannot give back are snapshotted onto the
    figure as data-mermaid-graph at export time. Loaded from file:// on purpose —
    that is how a reader opens a saved export, and it makes the overlay's iframe
    an opaque origin, which is why the bridge is postMessage.
    """
    ctx = browser.new_context(viewport={"width": 1280, "height": 900})
    page = ctx.new_page()
    page.set_default_timeout(30000)
    page.goto(base_url + doc, wait_until="domcontentloaded")
    page.wait_for_function(
        "() => { const p=document.getElementById('preview'); return p && p.children.length>0; }")
    shoot.wait_for_render(page)

    print("\n[mermaid inspector]")
    html = page.evaluate("async () => (await buildExportArtifact({})).html")
    check("the artifact references no external script (mermaid is not shipped)",
          not re.search(r"<script[^>]+src=", html), re.findall(r"<script[^>]+src=[^>]*>", html)[:2])
    path = os.path.join(tmpdir, "mermaid-artifact.html")
    with open(path, "w", encoding="utf-8") as fh:
        fh.write(html)

    requests = []
    page2 = ctx.new_page()
    page2.set_default_timeout(30000)
    page2.on("request", lambda r: requests.append(r.url))
    page2.goto("file:///" + path.replace("\\", "/"), wait_until="load")

    info = page2.evaluate("""() => [...document.querySelectorAll('.mermaid')].map(el => ({
        btn: !!el.querySelector(':scope > .mdp-insp-btn'),
        graph: el.hasAttribute('data-mermaid-graph'),
    }))""")
    check("every exported mermaid figure gets an inspector button",
          len(info) == 2 and all(i["btn"] for i in info), info)
    check("only the flowchart carries a graph snapshot",
          [i["graph"] for i in info] == [True, False], info)

    def open_inspector(i):
        page2.locator(".mermaid").nth(i).hover()
        page2.locator(".mermaid .mdp-insp-btn").nth(i).click()
        page2.wait_for_selector(".mdp-insp-overlay iframe")
        fr = page2.frame_locator(".mdp-insp-overlay iframe")
        frame = [f for f in page2.frames if f != page2.main_frame][0]
        frame.wait_for_function("() => window.__inspector && window.__inspector.mounts() > 0")
        return fr, frame

    _, frame = open_inspector(0)
    st = frame.evaluate("""() => {
        const I = window.__inspector;
        return { isFlow: I.state.isFlow, embedded: document.body.classList.contains('embedded'),
                 noMermaid: typeof mermaid === 'undefined',
                 unmapped: ['A_1', 'B', 'C', 'D', 'S'].filter(n => !I.nodeEl(n)),
                 lang: document.documentElement.lang };
    }""")
    check("the inspector mounts the exported SVG with no mermaid loaded",
          st["isFlow"] and st["embedded"] and st["noMermaid"], st)
    check("every node (incl. an id with '_' and a subgraph) maps to the SVG", st["unmapped"] == [], st)
    check("the inspector takes the artifact's language", st["lang"] == page.evaluate("() => uiLang"), st)

    # A real mouse click, through the overlay's iframe offset.
    frame.wait_for_function("() => window.__inspector.settled")
    box = frame.evaluate("""() => { const r = window.__inspector.nodeEl('B').getBoundingClientRect();
        return [r.x + r.width / 2, r.y + r.height / 2]; }""")
    off = page2.evaluate("""() => { const r = document.querySelector('.mdp-insp-overlay iframe').getBoundingClientRect();
        return [r.x, r.y]; }""")
    page2.mouse.click(off[0] + box[0], off[1] + box[1])
    page2.wait_for_timeout(100)
    hl = frame.evaluate("() => window.__inspector.state")
    check("clicking a node highlights it and its neighbours (graph features work)",
          hl["a"] == "B" and {"A_1", "C", "D"} <= set(hl["nodes"]) and len(hl["edges"]) == 3, hl)

    frame.locator("#stage").press("Escape")   # clears the selection
    page2.wait_for_timeout(50)
    still = page2.locator(".mdp-insp-overlay").count()
    frame.locator("#stage").press("Escape")   # nothing selected → closes
    page2.wait_for_timeout(100)
    check("Esc clears first, then closes the overlay",
          still == 1 and page2.locator(".mdp-insp-overlay").count() == 0)

    _, frame = open_inspector(1)
    seq = frame.evaluate("() => ({ isFlow: window.__inspector.state.isFlow, svg: !!document.querySelector('#stage svg') })")
    check("a non-flowchart opens with pan/zoom only", seq == {"isFlow": False, "svg": True}, seq)
    frame.locator("#btn-close").click()
    page2.wait_for_timeout(100)
    check("the close button closes the overlay", page2.locator(".mdp-insp-overlay").count() == 0)

    external = [u for u in requests if not u.startswith(("file:", "data:", "about:"))]
    check("the artifact requests nothing over the network", not external, external[:3])

    page2.emulate_media(media="print")
    hidden = page2.evaluate("() => getComputedStyle(document.querySelector('.mdp-insp-btn')).display")
    check("the button is hidden on paper", hidden == "none", hidden)

    # A document without mermaid must not carry the inspector at all.
    plain = page.evaluate("""async () => { const keep = preview.innerHTML;
        preview.querySelectorAll('.mermaid').forEach(el => el.remove());
        const h = (await buildExportArtifact({})).html; preview.innerHTML = keep; return h; }""")
    check("no mermaid → nothing embedded", "mdp-inspector" not in plain)
    ctx.close()


def main():
    ap = argparse.ArgumentParser(description="HTML export fidelity check (preview-harness)")
    ap.add_argument("--channel", default=None, help="browser channel: msedge | chrome")
    ap.add_argument("--port", type=int, default=8774)
    args = ap.parse_args()

    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        sys.stderr.write("ERROR: playwright is not installed (pip install playwright)\n")
        sys.exit(2)

    script_dir = os.path.dirname(os.path.abspath(__file__))
    repo_root = os.path.abspath(os.path.join(script_dir, "..", ".."))
    assets_dir = os.path.join(repo_root, "assets")

    import tempfile
    tmp = tempfile.mkdtemp(prefix="mdp-exportcheck-")
    vertical = os.path.join(tmp, "vertical.md")
    plain = os.path.join(tmp, "plain.md")
    mermaid_md = os.path.join(tmp, "mermaid.md")
    pbreak = os.path.join(tmp, "pagebreak.md")
    for path, body in ((vertical, VERTICAL_MD), (plain, PLAIN_MD), (mermaid_md, MERMAID_MD),
                       (pbreak, PAGEBREAK_MD)):
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(body)

    httpd = start_harness(args.port, repo_root, assets_dir)
    base = "http://127.0.0.1:%d/index.html?file=" % args.port

    try:
        with sync_playwright() as p:
            channels = [args.channel] if args.channel else ["msedge", "chrome", None]
            browser = last_err = None
            for ch in channels:
                try:
                    browser = p.chromium.launch(channel=ch) if ch else p.chromium.launch()
                    break
                except Exception as e:  # noqa: BLE001
                    last_err = e
            if browser is None:
                sys.stderr.write("ERROR: could not launch a Chromium browser: %s\n" % last_err)
                sys.exit(3)

            # bunko.css is the regression case: it imports tategaki.css.
            run_style(browser, base, vertical, "bunko.css", True)
            run_style(browser, base, vertical, "tategaki.css", True)
            run_style(browser, base, plain, "parchment.css", False)
            run_style(browser, base, plain, None, False)
            # The scaled pair. tategaki is included because its own font size
            # composes with the multiplier, so the artifact has to reproduce a
            # product of two variables rather than one literal.
            run_style(browser, base, plain, None, False, font_scale=1.5)
            run_style(browser, base, vertical, "tategaki.css", True, font_scale=1.25)
            # The same argument for the width multiplier: #width-scale-style is empty
            # at the default, so only a case that sets it can catch a dropped cwCss.
            # tategaki again, because there the multiplier lands on `height` (the
            # inline axis under vertical-rl) rather than on max-width.
            run_style(browser, base, plain, None, False, width_scale=0.8)
            run_style(browser, base, vertical, "tategaki.css", True, width_scale=0.8)
            # And the body font: #body-font-style is empty at the default too.
            run_style(browser, base, plain, "classical.css", False, body_font="Impact")
            run_style(browser, base, vertical, "tategaki.css", True, body_font="Impact")
            run_toc_width(browser, base, plain)
            # The editor's cursor tint: absent from the artifact, dead on paper.
            run_cursor_block(browser, base, plain)
            run_pagebreak(browser, base, pbreak)
            # samples/model3d.md rather than a synthetic doc: it is the file that
            # already exercises every option and every error path, and it keeps this
            # check honest about what ships.
            run_model3d(browser, base, os.path.join(repo_root, "samples", "model3d.md").replace("\\", "/"))
            run_mermaid_inspector(browser, base, mermaid_md.replace("\\", "/"), tmp)

            browser.close()
    finally:
        httpd.shutdown()
        httpd.server_close()

    print("\n%d checks, %d failed" % (CHECKS, len(FAILURES)))
    if FAILURES:
        for f in FAILURES:
            print("  - %s" % f)
        sys.exit(1)


if __name__ == "__main__":
    main()
