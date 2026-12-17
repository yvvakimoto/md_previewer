#!/usr/bin/env python3
"""End-to-end check for the `X` → PDF export path (preview-harness + Playwright).

The PDF is produced by printing the LIVE DOM through CDP `Page.printToPDF`, so
the only thing that decides whether a Marp deck comes out as "one page per slide,
no margins" is the state ``__beforePdfPrint()`` leaves the document in — plus the
paper size the host derives from the ``pdfprintready:`` ack. Both are reachable
from a headless browser, so the whole contract is testable with no Rust host and
no native Save dialog:

    real assets/index.html  →  __beforePdfPrint()  →  ack payload
                            →  Page.printToPDF(params)  →  pymupdf assertions

What it pins:
  * a deck prints one page per slide **from every view mode** — deck mode used to
    yield a single page (inactive slides are display:none), list mode a grid
  * the page is the slide box (16:9 → 960×540pt, 4:3 → 720×540pt), not A4
  * zero margins: a full-bleed slide background reaches all four page corners
  * a non-Marp document still prints A4 portrait with its 0.4in margins
  * __afterPdfPrint() restores the view (classes, inline sizing, injected @page)
  * a vertical-writing theme prints A4 LANDSCAPE, multi-page, losing no text --
    bunko.css at 2 pages per sheet with a nombre under each, tategaki.css with
    its line length taken from the paper. Both are the case a naive
    `break-after: page` silently truncates, so the text-completeness assertion
    is the load-bearing one here.

MIRROR: ``print_params`` below reproduces ``print_params()`` in src/pdf_win.rs.
Keep the two in sync — this file is what proves the params actually produce the
intended geometry.

Usage:
    python tools/preview-harness/pdfcheck.py [--channel msedge|chrome] [--keep]

Requires: playwright (module) + a system Chromium (Edge/Chrome) + pymupdf.
"""

import argparse
import base64
import json
import os
import sys
import tempfile
import threading
from http.server import ThreadingHTTPServer

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import serve  # noqa: E402

# Labels and asserted document text are Japanese; a Windows console defaults to
# cp932 and would raise on the first em dash.
try:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")
except Exception:  # noqa: BLE001
    pass

CSS_PX_PER_IN = 96.0
PT_PER_IN = 72.0

FAILURES = []
CHECKS = 0


def check(label, cond, detail=""):
    global CHECKS
    CHECKS += 1
    if cond:
        print("  ok   %s" % label)
    else:
        print("  FAIL %s %s" % (label, detail))
        FAILURES.append(label)


def approx(a, b, tol=1.0):
    return abs(a - b) <= tol


def print_params(page_px):
    """MIRROR of print_params() in src/pdf_win.rs."""
    if page_px:
        w_in, h_in, margin = page_px[0] / CSS_PX_PER_IN, page_px[1] / CSS_PX_PER_IN, 0.0
    else:
        w_in, h_in, margin = 8.27, 11.69, 0.4
    return {
        "landscape": False,
        "printBackground": True,
        "generateDocumentOutline": True,
        "preferCSSPageSize": True,
        "scale": 1,
        "marginTop": margin,
        "marginBottom": margin,
        "marginLeft": margin,
        "marginRight": margin,
        "paperWidth": w_in,
        "paperHeight": h_in,
    }


# A deck with a full-bleed background colour: any print margin shows up as white
# at the page corners, which a rasterized corner sample detects directly.
DECK_MD = """---
marp: true
theme: default
backgroundColor: #123456
color: #ffffff
---

# スライド 1

一枚目の本文。

---

# スライド 2

二枚目の本文。

---

# スライド 3

三枚目の本文。
"""

DECK_43_MD = DECK_MD.replace("theme: default", "theme: default\nsize: 4:3")

# Long enough to need several 文庫 pages: the whole point is multi-page output.
VERTICAL_MD = "# 縦組みの文書\n\n" + "".join(
    "## 第%d節\n\n%s\n\n" % (i + 1, ("この文書は縦組みテーマの印刷経路を確かめるためのものである。"
                                       "行は右から左へ進み、紙は横に置かれる。") * 6)
    for i in range(6))

PLAIN_MD = """# 通常のドキュメント

これは Marp ではないので A4 縦のままであるべき。

## 見出し 2

本文本文本文。
"""

# Long enough to run past one A4 page once the body text is scaled up, so the
# "does the multiplier actually reach the paper" check has a page count to move.
SCALED_MD = """# 文字サイズのスケール

""" + ("""
本文の文字サイズは `--md-font-scale` という倍率で決まる。これは表示上のズームでは
なくレイアウト上の文字サイズなので、PDF を書き出したときにも紙面の字がそのまま大き
くなる。従来の WebView2 のブラウザズームは viewport だけの device scale だったため、
CDP の Page.printToPDF が紙のサイズで組み直す PDF にはまったく届かなかった。

""" * 8)

# Wider than an A4 column, both at top level and inside a list (whose indent the
# fit must honour), plus a short equation that must NOT be shrunk and a code line
# that must wrap rather than scroll.
OVERFLOW_MD = """# はみ出しの検査

$$
f(x) = a_0 + a_1 x + a_2 x^2 + a_3 x^3 + a_4 x^4 + a_5 x^5 + a_6 x^6 + a_7 x^7 + a_8 x^8 + a_9 x^9 + a_{10} x^{10} + a_{11} x^{11} + a_{12} x^{12} + a_{13} x^{13} + a_{14} x^{14} + a_{15} x^{15} + a_{16} x^{16} + a_{17} x^{17} + a_{18} x^{18}
$$

- リストの中:

  $$
  g(y) = b_0 + b_1 y + b_2 y^2 + b_3 y^3 + b_4 y^4 + b_5 y^5 + b_6 y^6 + b_7 y^7 + b_8 y^8 + b_9 y^9 + b_{10} y^{10} + b_{11} y^{11} + b_{12} y^{12} + b_{13} y^{13} + b_{14} y^{14} + b_{15} y^{15}
  $$

$$
E = mc^2
$$

```text
LONGCODELINE_0123456789_abcdefghijklmnopqrstuvwxyz_0123456789_abcdefghijklmnopqrstuvwxyz_0123456789_abcdefghijklmnopqrstuvwxyz_END
```
"""

# Explicit page breaks: the three marker spellings, plus a marker inside a code
# fence that must stay literal text (and must NOT break the page).
PAGEBREAK_MD = r"""# 改ページの検査

一ページ目 PBPAGEONE の本文。

\newpage

二ページ目 PBPAGETWO の本文。

<!-- pagebreak -->

三ページ目 PBPAGETHREE の本文。

\pagebreak

## 四ページ目 PBPAGEFOUR

```text
\newpage
```

フェンスの後も PBSTILLFOUR 同じページ。
"""

# front-matter `pagebreak: h2` — h1 AND h2 start a page, h3 does not, the
# document's first heading does not (no blank page 1), and a marker right in
# front of a tagged heading costs no extra (blank) page.
PB_HEADING_MD = r"""---
pagebreak: h2
---

# 表題 PBTITLE

前書き。

## 一章 PBCHAPONE

本文。

\newpage

## 二章 PBCHAPTWO

本文。

### 小節 PBSUBSEC

本文。

## 三章 PBCHAPTHREE

本文。
"""

# A marker inside a Marp deck: no extra page, and no literal `\newpage` text.
PB_DECK_MD = DECK_MD.replace("二枚目の本文。", "二枚目の本文。\n\n\\newpage\n\n続き。")

# A vertical-theme document with a marker in the middle; the text after it must
# open a new page (tategaki) / a new 文庫 page (bunko).
PB_VERTICAL_MD = "# 縦組みの改ページ\n\n短い一段落目。\n\n\\newpage\n\nPBVNEXTの段落はここから始まる。\n\n" + (
    "縦組みの改ページを確かめるための文章である。" * 8) + "\n"


# Record every IPC message the page posts, so the ack payload is inspectable.
# Slide 2 is fitted (shrinks but fits); slide 3 is far past the 0.5 floor, so on
# screen its body keeps a scrollbar to reach the rest. Neither may print one.
AUTOFIT_DECK_MD = """---
marp: true
theme: default
---

# 収まるスライド

短い本文。

---

# 縮小して収まるスライド

""" + "\n".join("- 自動縮小で収まる程度の行 %d" % i for i in range(16)) + """

---

# 下限まで縮小しても溢れるスライド

""" + "\n".join("- 下限 0.5 でも収まらない行 %d" % i for i in range(60)) + "\n"


RECORD_IPC_JS = """() => {
  window.__ipcLog = [];
  const prev = window.ipc && window.ipc.postMessage;
  window.ipc = window.ipc || {};
  window.ipc.postMessage = (m) => { window.__ipcLog.push(m); if (prev) { try { prev(m); } catch (e) {} } };
}"""


def start_harness(port, repo_root, assets_dir):
    httpd = ThreadingHTTPServer(("127.0.0.1", port), serve.Handler)
    httpd.repo_root = repo_root
    httpd.assets_dir = assets_dir
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    return httpd


def open_styled(browser, style):
    """A fresh context whose localStorage picks a user style, as startup would.

    A style cannot be switched mid-page here: the S-key modal is the only UI for
    it, and add_init_script only runs on navigation. A per-style context is also
    what keeps each case's localStorage from leaking into the next.
    """
    ctx = browser.new_context(viewport={"width": 1440, "height": 900})
    page = ctx.new_page()
    page.set_default_timeout(20000)
    page.add_init_script(
        "(() => { try { localStorage.setItem('styleName', %s); } catch (e) {} })()" % json.dumps(style))
    return ctx, page, ctx.new_cdp_session(page)


def open_scaled(browser, scale, width_scale=None, style=None):
    """A fresh context whose localStorage carries a body text scale (and optionally a
    content width and a user style), as a returning reader's would. Same shape (and
    same reason) as open_styled: add_init_script only runs on navigation, and a
    per-case context keeps the value from leaking.

    `style` is here because a theme's own @media print block sits LATER than the
    baseline's at equal specificity, so whether the width multiplier survives to
    paper is a per-theme fact, not a global one — hakuro-modern.css discarded it
    for months behind a bare `max-width: 100%`.
    """
    ctx = browser.new_context(viewport={"width": 1440, "height": 900})
    page = ctx.new_page()
    page.set_default_timeout(20000)
    page.add_init_script(
        "(() => { try { localStorage.setItem('fontScale', %s); } catch (e) {} })()"
        % json.dumps(str(scale)))
    if width_scale is not None:
        page.add_init_script(
            "(() => { try { localStorage.setItem('widthScale', %s); } catch (e) {} })()"
            % json.dumps(str(width_scale)))
    if style is not None:
        page.add_init_script(
            "(() => { try { localStorage.setItem('styleName', %s); } catch (e) {} })()"
            % json.dumps(style))
    return ctx, page, ctx.new_cdp_session(page)


def body_font_pt(doc, page_index=0):
    """The most common span size on a page — i.e. the body text size, in points."""
    sizes = {}
    for block in doc[page_index].get_text("dict")["blocks"]:
        for line in block.get("lines", []):
            for span in line.get("spans", []):
                n = len(span.get("text", "").strip())
                if n:
                    sizes[round(span["size"], 2)] = sizes.get(round(span["size"], 2), 0) + n
    return max(sizes.items(), key=lambda kv: kv[1])[0] if sizes else None


def body_text_extent(doc, page_index=0):
    """(x0, x1) of every non-blank span on a page, in points — the printed 版面 width.

    Japanese body text justifies to the measure, so the widest line reaches both
    edges of the column; taking the extreme over all spans is therefore the measure
    itself and not a per-line accident.
    """
    x0 = x1 = None
    for block in doc[page_index].get_text("dict")["blocks"]:
        for line in block.get("lines", []):
            for span in line.get("spans", []):
                if not span.get("text", "").strip():
                    continue
                bx0, _, bx1, _ = span["bbox"]
                x0 = bx0 if x0 is None else min(x0, bx0)
                x1 = bx1 if x1 is None else max(x1, bx1)
    return (x0, x1)


def load_vertical(page, url):
    """Load a doc under a vertical theme and wait for the split to settle."""
    page.goto(url, wait_until="domcontentloaded")
    page.wait_for_function(
        "() => { const p=document.getElementById('preview'); return p && p.children.length>0; }")
    page.wait_for_function(
        "() => /^vertical/.test(getComputedStyle(document.getElementById('preview')).writingMode)")
    page.wait_for_timeout(400)
    page.evaluate(RECORD_IPC_JS)


def flat_text(doc):
    return ["".join(doc[i].get_text().split()) for i in range(doc.page_count)]


def load(page, url, marp, style=None):
    page.goto(url, wait_until="domcontentloaded")
    page.wait_for_function(
        "() => { const p=document.getElementById('preview'); return p && p.children.length>0; }"
    )
    if style:
        # The theme arrives as a separate <link id="user-style"> fetch, which the
        # render wait above says nothing about. Printing before it parses would
        # silently measure the BASELINE and pass every per-theme assertion.
        page.wait_for_function(
            "() => { const l = document.getElementById('user-style');"
            " try { return !!(l && l.sheet && l.sheet.cssRules.length); }"
            " catch (e) { return false; } }"
        )
    if marp:
        page.wait_for_function(
            "() => document.querySelectorAll('div.marpit > svg[data-marpit-svg]').length > 0"
        )
    page.wait_for_timeout(250)
    page.evaluate(RECORD_IPC_JS)


def run_export(page, client, out_path):
    """Drive the real handshake and write the PDF. Returns the ack payload dict."""
    page.evaluate("() => window.__beforePdfPrint()")
    acks = [m for m in page.evaluate("() => window.__ipcLog || []")
            if m.startswith("pdfprintready:")]
    if not acks:
        raise AssertionError("no pdfprintready: ack was posted")
    payload = json.loads(acks[-1][len("pdfprintready:"):] or "{}")
    page_px = None
    if isinstance(payload.get("pageW"), (int, float)) and isinstance(payload.get("pageH"), (int, float)):
        if payload["pageW"] > 0 and payload["pageH"] > 0:
            page_px = (float(payload["pageW"]), float(payload["pageH"]))
    res = client.send("Page.printToPDF", print_params(page_px))
    with open(out_path, "wb") as fh:
        fh.write(base64.b64decode(res["data"]))
    return payload


def corners(pix):
    """The four corner pixels as (r,g,b), inset by 2px to dodge AA at the edge."""
    def at(x, y):
        return tuple(pix.pixel(x, y)[:3])
    w, h = pix.width - 1, pix.height - 1
    return [at(2, 2), at(w - 2, 2), at(2, h - 2), at(w - 2, h - 2)]


def near(rgb, want, tol=12):
    return all(abs(a - b) <= tol for a, b in zip(rgb, want))


def main():
    ap = argparse.ArgumentParser(description="PDF export check (preview-harness)")
    ap.add_argument("--channel", default=None, help="browser channel: msedge | chrome")
    ap.add_argument("--port", type=int, default=8773)
    ap.add_argument("--keep", action="store_true", help="keep the generated PDFs")
    args = ap.parse_args()

    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        sys.stderr.write("ERROR: playwright is not installed (pip install playwright)\n")
        sys.exit(2)
    try:
        import fitz
    except ImportError:
        sys.stderr.write("ERROR: pymupdf is not installed (pip install pymupdf)\n")
        sys.exit(2)

    script_dir = os.path.dirname(os.path.abspath(__file__))
    repo_root = os.path.abspath(os.path.join(script_dir, "..", ".."))
    assets_dir = os.path.join(repo_root, "assets")

    tmp = tempfile.mkdtemp(prefix="mdp-pdfcheck-")
    deck = os.path.join(tmp, "deck.md")
    deck43 = os.path.join(tmp, "deck43.md")
    plain = os.path.join(tmp, "plain.md")
    vertical = os.path.join(tmp, "vertical.md")
    scaled = os.path.join(tmp, "scaled.md")
    overflow = os.path.join(tmp, "overflow.md")
    pbreak = os.path.join(tmp, "pagebreak.md")
    pbhead = os.path.join(tmp, "pagebreak-heading.md")
    pbdeck = os.path.join(tmp, "pagebreak-deck.md")
    pbvert = os.path.join(tmp, "pagebreak-vertical.md")
    afdeck = os.path.join(tmp, "autofit-deck.md")
    for path, body in ((deck, DECK_MD), (deck43, DECK_43_MD), (plain, PLAIN_MD),
                       (vertical, VERTICAL_MD), (scaled, SCALED_MD),
                       (overflow, OVERFLOW_MD), (pbreak, PAGEBREAK_MD),
                       (pbhead, PB_HEADING_MD), (pbdeck, PB_DECK_MD),
                       (pbvert, PB_VERTICAL_MD),
                       (afdeck, AUTOFIT_DECK_MD)):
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

            ctx = browser.new_context(viewport={"width": 1440, "height": 900})
            page = ctx.new_page()
            page.set_default_timeout(20000)
            client = ctx.new_cdp_session(page)

            # ---- Marp deck, from each of the three view modes ------------------
            for mode in ("scroll", "deck", "list"):
                print("\n[Marp 16:9 — %s モード]" % mode)
                load(page, base + deck, marp=True)
                page.evaluate("(m) => window.setMarpView && setMarpView(m)", mode)
                page.wait_for_timeout(200)
                n = page.evaluate(
                    "() => document.querySelectorAll('div.marpit > svg[data-marpit-svg]').length")
                out = os.path.join(tmp, "deck-%s.pdf" % mode)
                payload = run_export(page, client, out)

                check("ack reports the slide box",
                      payload.get("pageW") == 1280 and payload.get("pageH") == 720, payload)

                doc = fitz.open(out)
                check("1 page per slide (%d slides)" % n, doc.page_count == n,
                      "got %d pages" % doc.page_count)
                r = doc[0].rect
                check("page is 960x540pt (13.333x7.5in)",
                      approx(r.width, 960) and approx(r.height, 540),
                      "got %.1fx%.1f" % (r.width, r.height))
                pix = doc[0].get_pixmap(dpi=48)
                cs = corners(pix)
                check("no margin: slide bleeds to all 4 corners",
                      all(near(c, (0x12, 0x34, 0x56)) for c in cs), cs)
                check("text is still selectable", "スライド" in doc[0].get_text(),
                      repr(doc[0].get_text()[:40]))
                doc.close()

                # Restore must put the view back exactly as it was.
                page.evaluate("() => window.__afterPdfPrint()")
                page.wait_for_timeout(150)
                state = page.evaluate("""() => {
                  const b = document.body, s = document.querySelector('div.marpit > svg[data-marpit-svg]');
                  return {
                    pdfPrint: b.classList.contains('pdf-print'),
                    deck: b.classList.contains('deck-mode'),
                    list: b.classList.contains('list-mode'),
                    pageStyle: !!document.getElementById('pdf-page-style'),
                    inlineW: s ? s.style.width : 'n/a',
                  };
                }""")
                check("restore: .pdf-print dropped", state["pdfPrint"] is False, state)
                check("restore: @page style removed", state["pageStyle"] is False, state)
                check("restore: inline slide sizing cleared", state["inlineW"] == "", state)
                check("restore: view mode is back to %s" % mode,
                      state["deck"] == (mode == "deck") and state["list"] == (mode == "list"), state)

            # ---- 4:3 deck ------------------------------------------------------
            print("\n[Marp 4:3]")
            load(page, base + deck43, marp=True)
            out = os.path.join(tmp, "deck43.pdf")
            payload = run_export(page, client, out)
            check("ack reports the 4:3 slide box",
                  payload.get("pageW") == 960 and payload.get("pageH") == 720, payload)
            doc = fitz.open(out)
            r = doc[0].rect
            check("page is 720x540pt (10x7.5in)",
                  approx(r.width, 720) and approx(r.height, 540),
                  "got %.1fx%.1f" % (r.width, r.height))
            cs = corners(doc[0].get_pixmap(dpi=48))
            check("no margin on a 4:3 deck", all(near(c, (0x12, 0x34, 0x56)) for c in cs), cs)
            doc.close()

            ctx.close()

            # ---- Marp autofit body: no scrollbar on paper ----------------------
            # fitMarpSlides() leaves an overflowing body as an overflow-y:auto box,
            # and Chromium's printer paints a scroll container's bar. It printed on
            # every slide floored at 0.5 -- and, in headful Edge (= WebView2), on
            # slides fitted EXACTLY on screen, because print text metrics wrap a
            # few px taller. Headless hides scrollbars by default, so this block
            # gets its own browser with that switch removed, and compares the PDF
            # against one printed with every scrollbar suppressed: any bar is a
            # pixel difference. The headful-only case cannot be reproduced here, so
            # the print rule's computed values are asserted directly as well.
            print("\n[Marp 自動縮小 — PDF にスクロールバーを出さない]")
            sbrowser = (p.chromium.launch(channel=ch, ignore_default_args=["--hide-scrollbars"])
                        if ch else p.chromium.launch(ignore_default_args=["--hide-scrollbars"]))
            sctx = sbrowser.new_context(viewport={"width": 1440, "height": 900})
            spage = sctx.new_page()
            spage.set_default_timeout(20000)
            sclient = sctx.new_cdp_session(spage)
            load(spage, base + afdeck, marp=True)
            spage.evaluate("() => window.setMarpView && setMarpView('scroll')")
            spage.wait_for_timeout(200)
            FIT_JS = """() => [...document.querySelectorAll(
                'div.marpit > svg[data-marpit-svg] > foreignObject > section')].map((s, i) => {
                    const b = s.querySelector(':scope > .marp-fit-body');
                    const cs = b && getComputedStyle(b);
                    return b && { i, scroller: b.style.overflowY, oy: cs.overflowY, sbw: cs.scrollbarWidth,
                        bleed: parseFloat(b.style.getPropertyValue('--mdp-pdf-bleed')) || 0,
                        rep: (__marpFitReport[i] || {}) };
                })"""
            out_a = os.path.join(tmp, "autofit.pdf")
            run_export(spage, sclient, out_a)
            spage.emulate_media(media="print")
            fits = [f for f in spage.evaluate(FIT_JS) if f]
            # "null", not "screen": a pinned screen emulation would also lay out the
            # printToPDF below in screen media (one page, no @page box).
            spage.emulate_media(media="null")
            fitted = [f for f in fits if f["rep"].get("overflow") and not f["rep"].get("flooredAtMin")]
            floored = [f for f in fits if f["rep"].get("flooredAtMin")]
            check("the deck has a fitted and a floored slide", fitted and floored, fits)
            check("every autofit body is a scroll region on screen",
                  all(f["scroller"] == "auto" for f in fitted + floored), fits)
            check("on paper every autofit body clips with no scrollbar",
                  all(f["oy"] == "clip" and f["sbw"] == "none" for f in fitted + floored), fits)
            check("a fitted body may bleed into the bottom padding, a floored one may not",
                  all(f["bleed"] > 0 for f in fitted) and all(f["bleed"] == 0 for f in floored), fits)
            spage.evaluate("() => window.__afterPdfPrint()")
            after = [f for f in spage.evaluate(FIT_JS) if f]
            check("restore: the bleed variable is removed", all(f["bleed"] == 0 for f in after), after)
            spage.add_style_tag(content="@media print { #preview * { scrollbar-width: none !important; } }")
            out_b = os.path.join(tmp, "autofit-nobars.pdf")
            run_export(spage, sclient, out_b)
            da, db = fitz.open(out_a), fitz.open(out_b)
            diff = [i + 1 for i in range(min(da.page_count, db.page_count))
                    if da[i].get_pixmap(dpi=72).samples != db[i].get_pixmap(dpi=72).samples]
            check("no page of the PDF carries a scrollbar", da.page_count == 3 and not diff,
                  "pages=%d/%d differing=%s" % (da.page_count, db.page_count, diff))
            da.close()
            db.close()
            sctx.close()
            sbrowser.close()

            # ---- vertical-writing themes: A4 landscape ------------------------
            for style, per, label in (("bunko.css", 2, "bunko"), ("tategaki.css", 1, "tategaki")):
                print("\n[%s — A4 横]" % label)
                vctx, vpage, vclient = open_styled(browser, style)
                load_vertical(vpage, base + vertical)
                body_chars = vpage.evaluate(
                    "() => document.getElementById('preview').innerText.replace(/\\s+/g,'').length")
                out = os.path.join(tmp, "%s.pdf" % label)
                payload = run_export(vpage, vclient, out)
                sheets = vpage.evaluate(
                    "() => document.querySelectorAll('#preview .md-sheet-end').length + 1")
                npages = vpage.evaluate(
                    "() => document.querySelectorAll('#preview > .md-page').length")

                check("ack reports A4 landscape in CSS px",
                      payload.get("pageW") == 1122 and payload.get("pageH") == 793, payload)
                doc = fitz.open(out)
                r = doc[0].rect
                check("page is A4 landscape (841.5x594.75pt)",
                      approx(r.width, 841.5) and approx(r.height, 594.75),
                      "got %.1fx%.1f" % (r.width, r.height))
                check("more than one page", doc.page_count > 1, doc.page_count)

                texts = flat_text(doc)
                total = sum(len(t) for t in texts)
                # The orthogonal-flow failure this whole path exists to avoid loses
                # most of the body silently, so completeness is the real assertion.
                check("no text is lost (%d chars over %d pages)" % (total, doc.page_count),
                      total >= body_chars, "pdf=%d preview=%d" % (total, body_chars))
                check("every page carries text", all(len(t) > 0 for t in texts),
                      [len(t) for t in texts])
                check("page 1 starts at the top of the document",
                      texts[0].startswith("縦組みの文書"), texts[0][:20])

                area = fitz.Rect(28.5, 28.5, r.width - 28.5, r.height - 28.5)
                worst = None
                for i in range(doc.page_count):
                    for b in doc[i].get_text("blocks"):
                        bb = fitz.Rect(b[:4])
                        if not (bb.x0 >= area.x0 - 2 and bb.x1 <= area.x1 + 2
                                and bb.y0 >= area.y0 - 2 and bb.y1 <= area.y1 + 2):
                            worst = (i + 1, tuple(round(v, 1) for v in b[:4]))
                check("nothing spills outside the printable area", worst is None, worst)

                # body's #f5f5f5 desk colour propagates to the page canvas, while
                # #preview-container paints white only as far as its own box — so
                # the tail of the last page used to come out grey.
                pix = doc[doc.page_count - 1].get_pixmap(dpi=48)
                w, h = pix.width - 1, pix.height - 1
                probes = [(2, 2), (w - 2, 2), (2, h - 2), (w - 2, h - 2),
                          (w // 2, h // 2), (w // 6, h // 2), (w // 3, h // 4)]
                greys = [tuple(pix.pixel(x, y)[:3]) for x, y in probes]
                check("the last page is paper white after the body ends",
                      all(near(g, (255, 255, 255)) for g in greys), greys)

                if style == "bunko.css":
                    check("the deck is packed %d pages to a sheet" % per,
                          doc.page_count == sheets and sheets <= -(-npages // per) + 1,
                          "pages=%d sheets=%d 文庫pages=%d" % (doc.page_count, sheets, npages))
                    nombres = [[int(w) for w in doc[i].get_text().split()
                                if w.isdigit() and 1 <= int(w) <= npages] for i in range(doc.page_count)]
                    seen = [n for page_ns in nombres for n in page_ns]
                    check("every 文庫 page's nombre appears exactly once",
                          all(seen.count(k) >= 1 for k in range(1, npages + 1)), seen)
                doc.close()

                vpage.evaluate("() => window.__afterPdfPrint()")
                vpage.wait_for_timeout(150)
                state = vpage.evaluate("""() => ({
                  pdfPrint: document.body.classList.contains('pdf-print'),
                  vertical: document.body.classList.contains('pdf-vertical'),
                  src: document.getElementById('preview').classList.contains('pdf-vertical-src'),
                  pageStyle: !!document.getElementById('pdf-page-style'),
                  preStyle: !!document.getElementById('pdf-vertical-style'),
                  marks: document.querySelectorAll('#preview .md-sheet-end').length,
                })""")
                check("restore: every print-only class and style is gone",
                      not any(state[k] for k in ("pdfPrint", "vertical", "src", "pageStyle", "preStyle"))
                      and state["marks"] == 0, state)
                vctx.close()

            ctx = browser.new_context(viewport={"width": 1440, "height": 900})
            page = ctx.new_page()
            page.set_default_timeout(20000)
            client = ctx.new_cdp_session(page)

            # ---- non-Marp regression ------------------------------------------
            print("\n[非 Marp — 現状維持]")
            load(page, base + plain, marp=False)
            out = os.path.join(tmp, "plain.pdf")
            payload = run_export(page, client, out)
            check("ack carries no page size", payload == {}, payload)
            doc = fitz.open(out)
            r = doc[0].rect
            check("page is A4 portrait (595x842pt)",
                  approx(r.width, 595, 2) and approx(r.height, 842, 2),
                  "got %.1fx%.1f" % (r.width, r.height))
            cs = corners(doc[0].get_pixmap(dpi=48))
            check("margins are still white", all(near(c, (255, 255, 255)) for c in cs), cs)
            pix = doc[0].get_pixmap(dpi=48)
            w, h = pix.width - 1, pix.height - 1
            tail = [tuple(pix.pixel(x, y)[:3]) for x, y in
                    ((w // 2, int(h * 0.85)), (w // 4, int(h * 0.95)), (w - 4, int(h * 0.7)))]
            check("no grey desk colour below the end of the body",
                  all(near(t, (255, 255, 255)) for t in tail), tail)
            check("bookmarks still generated", len(doc.get_toc()) >= 2, doc.get_toc())
            doc.close()

            # ---- the body text scale actually reaches the paper ---------------
            # This is the whole point of --md-font-scale, and nothing else here can
            # see it: every other assertion in this file runs at the default scale,
            # where the feature is a no-op by construction. The old WebView2 browser
            # zoom would pass a page-count check too (it changes nothing), so the
            # load-bearing assertion is the measured span size in POINTS.
            print("\n[本文の文字サイズ倍率 — PDF に届くか]")
            sizes, pages = {}, {}
            for scale in (1.0, 1.5):
                sctx, spage, sclient = open_scaled(browser, scale)
                load(spage, base + scaled, marp=False)
                out = os.path.join(tmp, "scaled-%s.pdf" % scale)
                run_export(spage, sclient, out)
                doc = fitz.open(out)
                sizes[scale], pages[scale] = body_font_pt(doc), doc.page_count
                doc.close()
                sctx.close()
            check("a default-scale export is unchanged (12pt body = 16 CSS px)",
                  approx(sizes[1.0], 12, 0.4), sizes)
            check("a 1.5x reader gets 1.5x type on paper",
                  sizes[1.5] is not None and approx(sizes[1.5] / sizes[1.0], 1.5, 0.05),
                  sizes)
            check("...and the same text therefore needs more sheets",
                  pages[1.5] > pages[1.0], pages)

            # ---- the content width reaches the paper too ----------------------
            # Same argument as the block above, one axis over: every other assertion
            # in this file runs at the default width, where the feature is a no-op by
            # construction. A vertical theme is the documented exception —
            # __verticalPrepareForPdf() forces max-width:none so the text can flow
            # across the sheet — so this case is horizontal on purpose.
            # It has to run PER THEME, not once. A theme's own @media print block
            # is later in the cascade than the baseline's at equal specificity, so
            # any theme that re-declares #preview's max-width on paper decides for
            # itself whether the multiplier survives — and hakuro-modern.css, the
            # only bundled theme that does, discarded it behind a bare
            # `max-width: 100%` until its print rule was given the same min() form.
            # parchment / classical declare no print cap and are covered by 既定.
            print("\n[本文の幅倍率 — PDF に届くか]")
            for style, label in ((None, "既定"), ("hakuro-modern.css", "hakuro-modern")):
                extents, sheet_w = {}, None
                for w in (1.0, 0.7):
                    wctx, wpage, wclient = open_scaled(
                        browser, 1.0, width_scale=w, style=style)
                    load(wpage, base + scaled, marp=False, style=style)
                    out = os.path.join(tmp, "width-%s-%s.pdf" % (label, w))
                    run_export(wpage, wclient, out)
                    doc = fitz.open(out)
                    extents[w] = body_text_extent(doc)
                    sheet_w = doc[0].rect.width
                    doc.close()
                    wctx.close()
                full = extents[1.0][1] - extents[1.0][0]
                narrow = extents[0.7][1] - extents[0.7][0]
                check("%s: a default-width export still fills the page box" % label,
                      full is not None and full > sheet_w * 0.7, (full, sheet_w))
                check("%s: a 0.7x reader gets a 0.7x measure on paper" % label,
                      approx(narrow / full, 0.7, 0.06), (narrow, full))
                check("%s: ...and it is still centred on the sheet" % label,
                      approx(extents[0.7][0], sheet_w - extents[0.7][1], 4.0), extents[0.7])

            # ---- nothing scrolls on paper -------------------------------------
            # Chromium prints a scroll container's scrollbar, so a long equation or
            # code line used to carry a dead bar on paper. Headless Chromium hides
            # scrollbars, so the bar itself cannot be seen here; what is asserted is
            # its cause — under print media, after __beforePdfPrint(), nothing that
            # can scroll overflows — plus that the ink stays inside the page box.
            # Per theme, because the column the fit divides into includes the
            # theme's own print padding (hakuro-modern drops #preview's to 0).
            print("\n[長い数式・コード — PDF で横にはみ出さない]")
            OVERFLOW_JS = """() => [...document.querySelectorAll(
                '#preview .katex-display, #preview pre')].map(e => ({
                    tag: e.tagName, sw: e.scrollWidth, cw: e.clientWidth,
                    fs: parseFloat(getComputedStyle(e.querySelector('.katex') || e).fontSize)}))"""
            for style, label in ((None, "既定"), ("hakuro-modern.css", "hakuro-modern")):
                octx, opage, oclient = open_scaled(browser, 1.0, style=style)
                load(opage, base + overflow, marp=False, style=style)
                opage.wait_for_function(
                    "() => document.querySelectorAll('#preview .katex-display .katex').length >= 3")
                screen = opage.evaluate(OVERFLOW_JS)
                out = os.path.join(tmp, "overflow-%s.pdf" % label)
                run_export(opage, oclient, out)
                # Print media alone keeps the 1440px window as the layout width;
                # narrow it to the A4 column (8.27in - 2 x 0.4in, in CSS px) so the
                # overflow assertion is about the paper and not vacuous.
                opage.set_viewport_size({"width": 717, "height": 900})
                opage.emulate_media(media="print")
                printed = opage.evaluate(OVERFLOW_JS)
                bad = [b for b in printed if b["sw"] > b["cw"] + 1]
                check("%s: no equation or code block overflows its box on paper" % label,
                      not bad, bad)
                maths = [i for i, b in enumerate(printed) if b["tag"] != "PRE"]
                check("%s: the long equations were shrunk to fit" % label,
                      printed[maths[0]]["fs"] < screen[maths[0]]["fs"] - 0.5
                      and printed[maths[1]]["fs"] < screen[maths[1]]["fs"] - 0.5,
                      (screen, printed))
                check("%s: a short equation keeps its size" % label,
                      approx(printed[maths[2]]["fs"], screen[maths[2]]["fs"], 0.05),
                      (screen[maths[2]], printed[maths[2]]))
                opage.emulate_media(media="screen")
                doc = fitz.open(out)
                sheet_w = doc[0].rect.width
                x0, x1 = body_text_extent(doc)
                text = "".join(doc[i].get_text() for i in range(doc.page_count))
                doc.close()
                # 2pt slack: hakuro-modern prints with zero #preview padding, so a
                # glyph's side bearing at the column edge reads ~1pt past it.
                margin = 0.4 * 72
                check("%s: the printed ink stays inside the page margins" % label,
                      x0 >= margin - 2 and x1 <= sheet_w - margin + 2,
                      (x0, x1, sheet_w))
                check("%s: the long code line wraps instead of being cut" % label,
                      "_END" in text, "the code line's tail is missing")
                opage.evaluate("() => window.__afterPdfPrint()")
                check("%s: the fit stamps are removed after printing" % label,
                      opage.evaluate("() => document.querySelectorAll('[data-pdf-fit]').length") == 0,
                      "stamps left behind")
                octx.close()

            # A toast is on screen for 1400 ms, so whether it lands in the PDF is purely
            # a race between the reader and the timer -- and it WAS landing there: the
            # @media print block hid #slide-counter / #laser-canvas / #update-banner
            # but not #toast, even though its comment claimed parity with the body.capturing
            # set (which does hide it). PDF prints the live DOM, so a capture-only rule
            # never applied. Print with a toast deliberately up.
            tctx, tpage, tclient = open_scaled(browser, 1.0)
            load(tpage, base + scaled, marp=False)
            tpage.evaluate("() => showToast('PRINTCHROMEPROBE')")
            check("a toast really is on screen when we print",
                  tpage.evaluate("() => document.getElementById('toast').classList.contains('visible')"), True)
            out = os.path.join(tmp, "toast.pdf")
            run_export(tpage, tclient, out)
            doc = fitz.open(out)
            printed = "".join(doc[i].get_text() for i in range(doc.page_count))
            doc.close()
            tctx.close()
            check("...but no preview-only toast is painted onto the paper",
                  "PRINTCHROMEPROBE" not in printed, "the toast printed")

            # ---- explicit page breaks -----------------------------------------
            print("\n[改ページ — \\newpage / \\pagebreak / <!-- pagebreak -->]")
            load(page, base + pbreak, marp=False)
            dom = page.evaluate("""() => ({
              n: document.querySelectorAll('#preview > .md-pagebreak').length,
              lines: [...document.querySelectorAll('#preview > .md-pagebreak')].map(e => e.dataset.line),
              literal: [...document.querySelectorAll('#preview pre code')].some(c => c.textContent.includes('\\\\newpage')),
            })""")
            check("three markers become three break elements", dom["n"] == 3, dom)
            check("each marker carries its own source line", dom["lines"] == ["5", "9", "13"], dom)
            check("a marker inside a code fence stays literal", dom["literal"], dom)
            out = os.path.join(tmp, "pagebreak.pdf")
            run_export(page, client, out)
            doc = fitz.open(out)
            texts = flat_text(doc)
            doc.close()
            want = ["PBPAGEONE", "PBPAGETWO", "PBPAGETHREE", "PBPAGEFOUR"]
            check("one page per marked section (4 pages)", len(texts) == 4, [t[:30] for t in texts])
            check("each section lands on its own page",
                  len(texts) == 4 and all(w in texts[i] for i, w in enumerate(want))
                  and not any(w in texts[i] for i in range(len(texts))
                              for j, w in enumerate(want) if j != i),
                  [t[:40] for t in texts])
            check("the fenced \\newpage did not break the page",
                  len(texts) == 4 and "PBSTILLFOUR" in texts[3], [t[-40:] for t in texts])
            check("no marker text is printed",
                  not any("pagebreak" in t for t in texts[:3]), [t[:40] for t in texts])
            page.evaluate("() => window.__afterPdfPrint()")

            print("\n[改ページ — front-matter pagebreak: h2]")
            load(page, base + pbhead, marp=False)
            tagged = page.evaluate(
                "() => [...document.querySelectorAll('#preview .md-break-before')].map(e => e.tagName)")
            check("h1/h2 are tagged except the first element", tagged == ["H2", "H2", "H2"], tagged)
            out = os.path.join(tmp, "pagebreak-heading.pdf")
            run_export(page, client, out)
            doc = fitz.open(out)
            texts = flat_text(doc)
            doc.close()
            check("4 pages: title + three chapters (no blank page)", len(texts) == 4,
                  [t[:30] for t in texts])
            check("page 1 opens with the title, not a blank page",
                  bool(texts) and texts[0].startswith("表題PBTITLE"), [t[:30] for t in texts])
            check("every chapter heading opens its page",
                  len(texts) == 4 and texts[1].startswith("一章PBCHAPONE")
                  and texts[2].startswith("二章PBCHAPTWO") and texts[3].startswith("三章PBCHAPTHREE"),
                  [t[:30] for t in texts])
            check("an h3 does not break", len(texts) >= 3 and "PBSUBSEC" in texts[2],
                  [t[:60] for t in texts])
            page.evaluate("() => window.__afterPdfPrint()")

            print("\n[改ページ — Marp では無視]")
            load(page, base + pbdeck, marp=True)
            out = os.path.join(tmp, "pagebreak-deck.pdf")
            run_export(page, client, out)
            doc = fitz.open(out)
            texts = flat_text(doc)
            doc.close()
            check("a deck with a marker still prints 1 page per slide", len(texts) == 3, len(texts))
            check("no literal \\newpage on the slide", not any("newpage" in t for t in texts),
                  [t[:40] for t in texts])
            page.evaluate("() => window.__afterPdfPrint()")

            for style, label in (("tategaki.css", "tategaki"), ("bunko.css", "bunko")):
                print("\n[改ページ — %s]" % label)
                vctx, vpage, vclient = open_styled(browser, style)
                load_vertical(vpage, base + pbvert)
                if style == "bunko.css":
                    first = vpage.evaluate("""() => [...document.querySelectorAll('#preview > .md-page')]
                        .map(p => (p.firstElementChild && p.firstElementChild.textContent || '').slice(0, 7))""")
                    check("bunko: the paragraph after the marker opens a 文庫 page",
                          "PBVNEXT" in first, first)
                out = os.path.join(tmp, "pagebreak-%s.pdf" % label)
                run_export(vpage, vclient, out)
                doc = fitz.open(out)
                texts = flat_text(doc)
                doc.close()
                if style == "tategaki.css":
                    check("tategaki: the paragraph after the marker opens a page",
                          len(texts) >= 2 and texts[1].startswith("PBVNEXT"), [t[:20] for t in texts])
                else:
                    check("bunko: a marker does not force a new SHEET",
                          len(texts) == 1, [t[:20] for t in texts])
                vpage.evaluate("() => window.__afterPdfPrint()")
                vctx.close()

            # ---- model3d ------------------------------------------------------
            # export.md claims PDF and --export-png need no work for a canvas
            # figure because both print the LIVE DOM, where the pixels are already
            # there. That is a claim worth holding to, not assuming: a canvas that
            # printed blank would look exactly like a correct run in every other
            # check here. So assert the raster actually lands on the page.
            print("\n[model3d]")
            m3doc = os.path.join(repo_root, "samples", "model3d.md").replace(os.sep, "/")
            load(page, base + m3doc, marp=False)
            has_gl = page.evaluate("() => !!(window.Model3D && window.Model3D.available())")
            if not has_gl:
                print("  SKIP model3d PDF checks: this browser has no WebGL2")
            else:
                nblocks = page.evaluate(
                    "() => document.querySelectorAll('.model3d canvas').length")
                check("the live document has model3d canvases", nblocks > 0, nblocks)
                out = os.path.join(tmp, "model3d.pdf")
                run_export(page, client, out)
                doc = fitz.open(out)
                # __beforePdfPrint() must NOT have swapped the canvas for an <img>
                # the way it does for <video>: that path is PDF-only chrome for
                # elements that print blank, and a canvas is not one of them.
                # Chromium embeds the canvas bitmap as a page image.
                imgs = []
                for pno in range(doc.page_count):
                    imgs.extend(doc[pno].get_images(full=True))
                check("the canvas bitmap is embedded as a PDF image",
                      len(imgs) >= nblocks,
                      "got %d image(s) for %d canvas(es)" % (len(imgs), nblocks))
                # And it must carry real resolution, not a 1x1 placeholder. The
                # backing store is 2x the 680 logical default, so the widest
                # embedded image should be comfortably over 680px.
                widest = max((im[2] for im in imgs), default=0)
                check("the embedded raster keeps its 2x resolution",
                      widest >= 680, "widest embedded image is %dpx" % widest)
                # Finally: something non-white actually printed where the first
                # figure sits. This is the assertion that fails if the canvas
                # prints blank.
                pix = doc[0].get_pixmap(dpi=72)
                nonwhite = 0
                for y in range(0, pix.height, 3):
                    for x in range(0, pix.width, 3):
                        if not near(tuple(pix.pixel(x, y)[:3]), (255, 255, 255), 8):
                            nonwhite += 1
                check("the printed page is not blank where the figure sits",
                      nonwhite > 200, "only %d non-white sample(s)" % nonwhite)
                # __afterPdfPrint() must leave the live canvas intact and still
                # rendered, since the preview keeps running after an export.
                page.evaluate("() => window.__afterPdfPrint && window.__afterPdfPrint()")
                check("the live canvases survive the print round trip",
                      page.evaluate("() => [...document.querySelectorAll('.model3d canvas')]"
                                    ".every(c => c.width > 0 && c.height > 0)"), True)
                doc.close()

            ctx.close()
            browser.close()
    finally:
        httpd.shutdown()
        httpd.server_close()

    print("\n%d checks, %d failed" % (CHECKS, len(FAILURES)))
    if args.keep:
        print("artifacts: %s" % tmp)
    if FAILURES:
        for f in FAILURES:
            print("  - %s" % f)
        sys.exit(1)


if __name__ == "__main__":
    main()
