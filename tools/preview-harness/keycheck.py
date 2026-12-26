#!/usr/bin/env python3
"""Functional check for the preview's keyboard shortcuts.

The DOM digest (``domdump.py``) proves the *render* is unchanged, but it cannot
see keyboard behavior — so a refactor of the shortcut plumbing needs its own
gate. This drives real keydown events in the harness and asserts the observable
effect of each shortcut, including the negative cases that the modifier and
text-entry guards exist for.

Usage::

    python tools/preview-harness/keycheck.py [--channel msedge|chrome]

Exits non-zero and prints ``FAIL:`` lines if any expectation is unmet.
"""

import argparse
import base64
import json
import os
import struct
import sys
import xml.dom.minidom

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import shoot  # noqa: E402

# Collects the IPC messages the harness bootstrap would otherwise only console.debug.
_TAP_IPC = """() => {
  window.__sentIpc = [];
  const prev = window.ipc && window.ipc.postMessage;
  window.ipc = window.ipc || {};
  window.ipc.postMessage = (m) => { window.__sentIpc.push(m); if (prev) try { prev(m); } catch (e) {} };
}"""


def press(page, key, **mods):
    """Dispatch a trusted-enough keydown through the CDP input domain."""
    modifiers = []
    if mods.get("ctrl"):
        modifiers.append("Control")
    if mods.get("shift"):
        modifiers.append("Shift")
    if mods.get("alt"):
        modifiers.append("Alt")
    combo = "+".join(modifiers + [key]) if modifiers else key
    page.keyboard.press(combo)
    page.wait_for_timeout(120)


def body_has(page, cls):
    return page.evaluate("(c) => document.body.classList.contains(c)", cls)


def main():
    ap = argparse.ArgumentParser(description="preview-harness keyboard shortcut check")
    ap.add_argument("--channel", default=None)
    ap.add_argument("--port", type=int, default=8773)
    ap.add_argument("--doc", default="samples/sample.md")
    ap.add_argument("--marp-doc", default="samples/marp.md")
    args = ap.parse_args()

    script_dir = os.path.dirname(os.path.abspath(__file__))
    repo_root = os.path.abspath(os.path.join(script_dir, "..", ".."))
    assets_dir = os.path.join(repo_root, "assets")

    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        sys.stderr.write("ERROR: playwright is not installed\n")
        sys.exit(2)

    failures = []

    def check(name, got, want):
        if got != want:
            failures.append("FAIL: %s -> got %r, want %r" % (name, got, want))
        else:
            print("ok   %s" % name)

    httpd = shoot.start_harness(args.port, repo_root, assets_dir)
    try:
        with sync_playwright() as p:
            channels = [args.channel] if args.channel else ["msedge", "chrome", None]
            browser = None
            for ch in channels:
                try:
                    browser = p.chromium.launch(channel=ch) if ch else p.chromium.launch()
                    break
                except Exception:  # noqa: BLE001
                    pass
            if browser is None:
                sys.stderr.write("ERROR: no Chromium available\n")
                sys.exit(3)

            ctx = browser.new_context(viewport={"width": 1440, "height": 900},
                                      locale="ja-JP")
            page = ctx.new_page()
            page.add_init_script(shoot.ui_lang_init_script("ja"))
            page.set_default_timeout(20000)

            def load(doc):
                url = "http://127.0.0.1:%d/index.html?file=%s" % (
                    args.port, os.path.join(repo_root, doc).replace("\\", "/"))
                page.goto(url, wait_until="domcontentloaded")
                page.wait_for_function(
                    "() => { const p=document.getElementById('preview');"
                    " return p && p.children.length>0; }")
                shoot.wait_for_render(page)
                page.evaluate(_TAP_IPC)
                page.evaluate("() => document.body.focus()")

            def load_in_page(doc):
                """Open a second document WITHOUT a page.goto — the only way to make
                the app push a history entry (a goto would reset the document, and
                with it the index the back/forward menu items read)."""
                path = os.path.join(repo_root, doc).replace("\\", "/")
                page.evaluate("""async (p) => {
                  const r = await fetch('/__doc?path=' + encodeURIComponent(p));
                  const text = await r.text();
                  window.loadFileFromRust({
                    filename: p.slice(p.lastIndexOf('/') + 1),
                    filepath: p, content: text, raw: text });
                }""", path)
                shoot.wait_for_render(page)

            # ---------- plain body-class toggles (L / W / N) ----------
            load(args.doc)
            for key, cls, store in [("l", "show-line-numbers", "showLineNumbers"),
                                    ("w", "wide", "wide"),
                                    ("n", "numbered", "numbered")]:
                before = body_has(page, cls)
                press(page, key)
                check("%s toggles body.%s" % (key.upper(), cls), body_has(page, cls), not before)
                check("%s persists localStorage.%s" % (key.upper(), store),
                      page.evaluate("(k) => localStorage.getItem(k)", store),
                      "true" if not before else "false")
                press(page, key)  # restore
                check("%s toggles back" % key.upper(), body_has(page, cls), before)

            # ---------- uppercase / caps must work too ----------
            press(page, "W")
            check("Shift+W still toggles (case-insensitive)", body_has(page, "wide"), True)
            press(page, "W")

            # ---------- TOC sidebar width (drag #toc-resizer) ----------
            def toc_w():
                return page.evaluate(
                    "() => Math.round(document.getElementById('toc-sidebar')"
                    ".getBoundingClientRect().width)")

            def drag_resizer_to(x):
                box = page.locator("#toc-resizer").bounding_box()
                page.mouse.move(box["x"] + box["width"] / 2, box["y"] + 100)
                page.mouse.down()
                page.mouse.move(x, box["y"] + 120, steps=5)
                page.mouse.up()
                page.wait_for_timeout(400)  # outlast the collapse transition

            check("TOC default width is 280px", toc_w(), 280)
            drag_resizer_to(400)
            check("dragging the resizer widens the TOC", toc_w(), 400)
            check("TOC width persists in localStorage.tocWidth",
                  page.evaluate("() => localStorage.getItem('tocWidth')"), "400")
            drag_resizer_to(20)
            check("TOC width clamps at 160px", toc_w(), 160)
            drag_resizer_to(1400)
            check("TOC width clamps at 600px", toc_w(), 600)
            check("drag leaves no resizing class behind",
                  page.evaluate("() => document.body.classList.contains('toc-resizing')"
                                " || document.getElementById('toc-sidebar')"
                                ".classList.contains('resizing')"), False)
            page.locator("#toc-toggle").click()
            page.wait_for_timeout(400)
            check("collapsed TOC ignores the saved width", toc_w(), 50)
            check("resizer is hidden while collapsed",
                  page.locator("#toc-resizer").is_visible(), False)
            page.locator("#toc-toggle").click()
            page.wait_for_timeout(400)
            check("expanding restores the saved width", toc_w(), 600)
            page.locator("#toc-resizer").dblclick()
            page.wait_for_timeout(400)
            check("double-click resets the TOC to 280px", toc_w(), 280)
            check("double-click clears localStorage.tocWidth",
                  page.evaluate("() => localStorage.getItem('tocWidth')"), None)
            page.evaluate("() => document.body.focus()")  # the toggle clicks moved focus

            # ---------- dark mode (M) ----------
            before_dark = body_has(page, "dark-mode")
            press(page, "m")
            page.wait_for_timeout(400)  # M re-renders
            check("M toggles body.dark-mode", body_has(page, "dark-mode"), not before_dark)
            press(page, "m")
            page.wait_for_timeout(400)

            # ---------- autofit (A) ----------
            before_fit = page.evaluate("() => localStorage.getItem('marpAutofit')")
            press(page, "a")
            after_fit = page.evaluate("() => localStorage.getItem('marpAutofit')")
            check("A flips localStorage.marpAutofit", after_fit != before_fit, True)
            press(page, "a")

            # ---------- modals (S / H / Escape) ----------
            press(page, "s")
            check("S opens the style modal",
                  page.evaluate("() => !!document.querySelector('#style-modal.visible')"), True)
            # The ⚙ button is added asynchronously (the @user-vars spec comes
            # from fetching the CSS), so wait for it rather than sampling.
            page.wait_for_function(
                "() => document.querySelectorAll('#style-modal .style-gear').length > 0")
            gears = page.evaluate(
                "() => [...document.querySelectorAll('#style-modal tr.style-row')]"
                ".filter(tr => tr.querySelector('.style-gear'))"
                ".map(tr => tr.dataset.style).sort()")
            check("only styles declaring @user-vars get a gear",
                  gears, ["bunko.css", "tategaki.css"])

            page.evaluate(
                "() => document.querySelector"
                "('tr.style-row[data-style=\"bunko.css\"] .style-gear').click()")
            page.wait_for_function("() => !document.getElementById('style-vars-pane').hidden")
            # Read the expectation out of the page's own I18N table rather than
            # hard-coding the copy: this asserts the WIRING (that the title goes
            # through t('style.settingsFor', {name})) and survives a wording change.
            check("the gear opens the settings pane for that style",
                  page.evaluate("() => document.getElementById('style-modal-title').textContent"),
                  page.evaluate("() => window.__I18N['style.settingsFor'].ja"
                                ".replace('{name}', 'bunko.css')"))
            check("...and hides the style list",
                  page.evaluate("() => document.querySelector('#style-modal table').hidden"), True)
            check("...with one control per declared variable",
                  page.evaluate(
                      "() => document.querySelectorAll('#style-vars-pane .sv-row').length"), 10)
            # The nombre is a select whose value IS the CSS `display`, so the
            # pane's own control is what turns the page numbers on and off.
            check("every page carries a nombre by default",
                  page.evaluate(
                      "() => [...document.querySelectorAll('#preview > .md-page')]"
                      ".every(p => getComputedStyle(p, '::after').display === 'block')"), True)
            page.evaluate(
                "() => { const sels=[...document.querySelectorAll('#style-vars-pane select')];"
                " const el=sels[sels.length-1]; el.value='none';"
                " el.dispatchEvent(new Event('change', {bubbles:true})); }")
            page.wait_for_timeout(200)
            check("turning the nombre off hides every page number",
                  page.evaluate(
                      "() => [...document.querySelectorAll('#preview > .md-page')]"
                      ".every(p => getComputedStyle(p, '::after').display === 'none')"), True)
            check("...without re-splitting the document",
                  page.evaluate("() => document.querySelectorAll('#preview > .md-page').length > 1"), True)
            # Live-apply: the 版面 is driven purely by the CSS custom properties,
            # so moving a slider must resize #preview with no re-render.
            page.evaluate(
                "() => { const el = document.querySelector('#style-vars-pane input[type=range]');"
                " el.value = '30';"
                " el.dispatchEvent(new Event('input', {bubbles:true}));"
                " el.dispatchEvent(new Event('change', {bubbles:true})); }")
            page.wait_for_timeout(200)
            check("a slider retunes the live layout",
                  page.evaluate("() => getComputedStyle(preview).height"), "510px")  # 30 chars x 17px
            check("...and persists per style",
                  page.evaluate("() => JSON.parse(localStorage.getItem('styleVars:bunko.css'))"
                                "['--bunko-chars']"), "30")
            page.evaluate("() => document.querySelector('#style-vars-pane .sv-reset').click()")
            page.wait_for_timeout(200)
            check("the reset button clears the override",
                  page.evaluate("() => localStorage.getItem('styleVars:bunko.css')"), None)
            check("...and restores the CSS default",
                  page.evaluate("() => getComputedStyle(preview).height"), "663px")  # 39 chars
            press(page, "Escape")
            check("Escape closes the style modal",
                  page.evaluate("() => !!document.querySelector('#style-modal.visible')"), False)
            # Reopening must land on the list, never mid-form.
            press(page, "s")
            check("reopening starts on the style list",
                  page.evaluate("() => document.getElementById('style-vars-pane').hidden"), True)
            press(page, "Escape")
            # Leave the document on the baseline style for the checks that follow.
            page.evaluate("() => applyUserStyle(null)")
            shoot.wait_for_render(page)

            # ---------- body text scale (Ctrl +/-/0, Ctrl+Wheel) ----------
            # MUST come after the bunko block above: one context is reused for the
            # whole run, so a scale left persisted in localStorage would corrupt the
            # 510px/663px 版面 assertions. The style is back to the baseline here.
            def fs_px():
                return page.evaluate(
                    "() => getComputedStyle(document.getElementById('preview')).fontSize")
            def fs_stored():
                return page.evaluate("() => localStorage.getItem('fontScale')")

            check("the baseline preview starts at the UA default", fs_px(), "16px")
            check("...with nothing persisted", fs_stored(), None)
            # `=` is the unshifted US key for `+`; the handler must accept it so the
            # shortcut works without Shift on a US layout.
            press(page, "=", ctrl=True)
            check("Ctrl+= steps the body text up one rung", fs_px(), "17.6px")
            check("...and persists the multiplier, not a px size", fs_stored(), "1.1")
            press(page, "+", ctrl=True, shift=True)
            check("Ctrl+Shift++ (the physical US `+`) steps again", fs_px(), "20px")
            press(page, "-", ctrl=True)
            check("Ctrl+- steps back down", fs_px(), "17.6px")
            # ONLY the type scales. A cap that grew with the text would just be the
            # old browser zoom again (same line, bigger everything); the point of a
            # layout multiplier is that the 版面 holds its width and a larger size
            # fits fewer characters on a line.
            check("...while the column keeps its width",
                  page.evaluate(
                      "() => getComputedStyle(document.getElementById('preview')).maxWidth"),
                  "900px")
            check("...and so does its padding",
                  page.evaluate(
                      "() => getComputedStyle(document.getElementById('preview')).padding"),
                  "40px 20px")
            press(page, "0", ctrl=True)
            check("Ctrl+0 returns to the default", fs_px(), "16px")
            check("...and clears the stored value", fs_stored(), None)

            # Touchpad pinch. WebView2 delivers it as a stream of small Ctrl+wheel
            # events that still carry wheelDeltaY = 120 (measured over CDP in the
            # real app) — PINCH_JS reproduces exactly that shape. 17 × -2.4 is
            # Σ = -40.8, i.e. a ×1.5 pinch, which must take TWO rungs (accumulated
            # per 18), not seventeen.
            PINCH_JS = """([sel, n, dy, x, y]) => { const el = document.querySelector(sel); let all = true;
                for (let i = 0; i < n; i++) {
                    const e = new WheelEvent('wheel', {deltaY: dy, deltaMode: 0, ctrlKey: true,
                        clientX: x, clientY: y, bubbles: true, cancelable: true});
                    Object.defineProperty(e, 'wheelDeltaY', {value: 120});
                    all = !el.dispatchEvent(e) && all;   // dispatchEvent → false once cancelled
                } return all; }"""
            def pinch(n, dy, sel="#preview", x=400, y=300):
                return page.evaluate(PINCH_JS, [sel, n, dy, x, y])
            check("a pinch-out gesture is cancelled (no page-scale zoom)", pinch(17, -2.4), True)
            check("...and steps the body text two rungs, not seventeen", fs_px(), "20px")
            page.wait_for_timeout(500)
            pinch(17, 2.4)
            check("pinching back in returns two rungs", fs_px(), "16px")
            page.wait_for_timeout(500)
            pinch(5, -2.0)
            page.wait_for_timeout(500)
            pinch(5, -2.0)
            check("two tiny pinches separated by a pause do not add up to a rung", fs_px(), "16px")
            page.mouse.move(400, 300)
            page.keyboard.down("Control")
            page.mouse.wheel(0, -100)
            page.keyboard.up("Control")
            page.wait_for_timeout(150)
            check("a real mouse Ctrl+wheel notch is still exactly one rung", fs_px(), "17.6px")
            press(page, "0", ctrl=True)
            # Pinch is ON in WebView2 now, so ANY uncancelled Ctrl+wheel page-zooms
            # the UI — including over chrome the font-scale handler never sees.
            check("Ctrl+wheel over the sidebar is cancelled too", pinch(1, -3.0, sel="#toc-sidebar"), True)
            check("...and leaves the body text alone", fs_px(), "16px")
            # The scale is a layout property, so it has to be a real declaration the
            # export can carry - not a viewport zoom the document cannot see.
            press(page, "=", ctrl=True)
            check("the scale is declared in a carryable <style>",
                  page.evaluate(
                      "() => (document.getElementById('font-scale-style')||{}).textContent"),
                  "body:not(.marp) #preview{--md-font-scale:1.1 !important;}")
            check("...and the artifact carries it",
                  page.evaluate(
                      "async () => { const a = await buildExportArtifact();"
                      " const h = typeof a === 'string' ? a : a.html;"
                      " return h.includes('--md-font-scale:1.1'); }"), True)
            press(page, "0", ctrl=True)
            check("the default stamps nothing at all",
                  page.evaluate(
                      "() => (document.getElementById('font-scale-style')||{}).textContent"), "")

            # The modal row is the discoverable half of the same setting.
            press(page, "s")
            check("the style modal carries a body-text-size row",
                  page.evaluate("() => !document.getElementById('font-scale-row').hidden"), True)
            page.evaluate(
                "() => document.querySelector('#font-scale-row [data-act=\"font-scale-up\"]').click()")
            page.wait_for_timeout(150)
            check("its + button drives the same value", fs_px(), "17.6px")
            # The readout is an <input> now, not a <span>: with no bound to step to,
            # typing a percentage has to be possible, so the field IS the readout.
            check("...and the readout follows",
                  page.evaluate("() => document.getElementById('font-scale-value').value"),
                  "110")
            # ---- no upper / lower bound -------------------------------------------
            # The anchors are a familiar-rungs list, not a range. Travel continues
            # past both ends forever, so neither stepper may ever disable itself at
            # an end — only bunko's fixed 版面 can turn one off (checked below).
            def fs_click(act):
                page.evaluate(
                    "() => document.querySelector('#font-scale-row [data-act=\"%s\"]').click()" % act)
                page.wait_for_timeout(150)
            page.evaluate("() => setFontScale(2.5, { quiet: true })")
            page.wait_for_timeout(150)
            check("the top anchor does not disable the + button",
                  page.evaluate(
                      "() => document.querySelector('#font-scale-row [data-act=\"font-scale-up\"]').disabled"),
                  False)
            fs_click('font-scale-up')
            check("...and pressing it goes past the old 250% ceiling", fs_stored(), "2.75")
            fs_click('font-scale-up')
            check("...by a fixed rung, without end", fs_stored(), "3")
            fs_click('font-scale-down')
            check("...and coming back down snaps onto the anchors", fs_stored(), "2.75")
            fs_click('font-scale-down')
            check("...landing on the top anchor itself", fs_stored(), "2.5")
            fs_click('font-scale-down')
            check("...which then keeps walking the anchors inward", fs_stored(), "2")
            page.evaluate("() => setFontScale(0.6, { quiet: true })")
            page.wait_for_timeout(150)
            check("the bottom anchor does not disable the − button",
                  page.evaluate(
                      "() => document.querySelector('#font-scale-row [data-act=\"font-scale-down\"]').disabled"),
                  False)
            fs_click('font-scale-down')
            # Geometric below the bottom anchor, not additive: it approaches 0
            # without ever reaching it, because a 0x multiplier is not a size.
            check("...and pressing it goes below the old 60% floor", fs_stored(), "0.54")
            fs_click('font-scale-down')
            check("...shrinking geometrically", fs_stored(), "0.486")
            # An off-anchor value is legitimate now, so it must SURVIVE the read-back
            # validator instead of being coerced to 1 as ladder membership did.
            page.evaluate("() => setFontScale(3.7, { quiet: true })")
            page.wait_for_timeout(150)
            check("an off-anchor scale is stored as itself", fs_stored(), "3.7")
            check("...and reaches the document",
                  page.evaluate(
                      "() => (document.getElementById('font-scale-style')||{}).textContent"),
                  "body:not(.marp) #preview{--md-font-scale:3.7 !important;}")
            # The typable readout: the only way to reach an arbitrary scale in one go.
            def fs_type(text):
                page.evaluate(
                    "() => { const el = document.getElementById('font-scale-value');"
                    " el.value = %s; el.dispatchEvent(new Event('change', { bubbles: true })); }"
                    % json.dumps(text))
                page.wait_for_timeout(150)
            fs_type("400")
            check("typing a percentage sets the scale", fs_stored(), "4")
            check("...and it reaches the document", fs_px(), "64px")
            fs_type("35")
            check("...in the shrinking direction too", fs_stored(), "0.35")
            # Not a value to store — the field goes back to the live scale rather
            # than arming something the reader cannot see.
            fs_type("0")
            check("a sub-minimum entry is refused", fs_stored(), "0.35")
            check("...and the field is repainted from the live scale",
                  page.evaluate("() => document.getElementById('font-scale-value').value"), "35")
            fs_type("")
            check("a blank entry is refused too", fs_stored(), "0.35")
            check("...and repainted as well",
                  page.evaluate("() => document.getElementById('font-scale-value').value"), "35")
            page.evaluate(
                "() => document.querySelector('#font-scale-row [data-act=\"font-scale-reset\"]').click()")
            page.wait_for_timeout(150)
            check("its reset button restores the default", fs_px(), "16px")
            # The row belongs to the document, not to the style being configured, so
            # it shares the list's visibility rather than the pane's.
            page.evaluate(
                "() => document.querySelector('tr.style-row[data-style=\"bunko.css\"] .style-gear').click()")
            page.wait_for_function("() => !document.getElementById('style-vars-pane').hidden")
            check("the gear pane hides the body-text-size row",
                  page.evaluate("() => document.getElementById('font-scale-row').hidden"), True)
            # bunko defines its 版面 in CHARACTERS and so opts out of the multiplier
            # entirely (its PDF rescale would cancel it out exactly). The row has to
            # say so rather than silently storing a value that does nothing.
            page.evaluate("() => document.querySelector('#style-vars-pane .sv-back').click()")
            page.wait_for_timeout(150)
            check("...and shows it again on the way back",
                  page.evaluate("() => document.getElementById('font-scale-row').hidden"), False)
            check("under a character-defined 版面 the row reports itself inactive",
                  page.evaluate(
                      "() => !document.querySelector('#font-scale-row .fs-fixed').hidden"), True)
            check("...with its stepper disabled",
                  page.evaluate(
                      "() => document.querySelector('#font-scale-row [data-act=\"font-scale-up\"]').disabled"),
                  True)
            # The typable readout is the third way into the same setting, so the
            # refusal has to reach it too — an enabled field there would invite an
            # entry that silently does nothing.
            check("...and its readout field disabled with them",
                  page.evaluate("() => document.getElementById('font-scale-value').disabled"), True)
            press(page, "Escape")
            press(page, "=", ctrl=True)
            check("...and the shortcut stores nothing there either", fs_stored(), None)
            check("...leaving the 版面 exactly as the theme set it",
                  page.evaluate(
                      "() => getComputedStyle(document.getElementById('preview')).height"), "663px")
            page.evaluate("() => applyUserStyle(null)")
            shoot.wait_for_render(page)

            # ---------- content width (S modal 本文の幅) ----------
            # MUST come after the two blocks above for the same reason they are
            # ordered: one context for the whole run, so a width left in
            # localStorage would move the 900px / 510px / 663px 版面 assertions.
            def cw_max():
                return page.evaluate(
                    "() => getComputedStyle(document.getElementById('preview')).maxWidth")
            def cw_stored():
                return page.evaluate("() => localStorage.getItem('widthScale')")

            check("the baseline column starts at its authored width", cw_max(), "900px")
            check("...with nothing persisted", cw_stored(), None)
            press(page, "s")
            check("the style modal carries a content-width row",
                  page.evaluate("() => !document.getElementById('content-width-row').hidden"), True)
            page.evaluate(
                "() => document.querySelector('#content-width-row [data-act=\"width-scale-down\"]').click()")
            page.wait_for_timeout(150)
            check("its − button narrows the column", cw_max(), "810px")   # 0.9 x 900
            check("...and persists the multiplier, not a px width", cw_stored(), "0.9")
            check("...and the readout follows",
                  page.evaluate("() => document.getElementById('width-scale-value').value"),
                  "90")
            # ONLY the measure moves. The gutter between the 版面 and the edge of the
            # paper-white is a constant reading margin, so it stays put under BOTH
            # multipliers — scaling it would make the narrow end unreadable.
            check("...while the padding stays put",
                  page.evaluate(
                      "() => getComputedStyle(document.getElementById('preview')).padding"),
                  "40px 20px")
            check("the width is declared in a carryable <style>",
                  page.evaluate(
                      "() => (document.getElementById('width-scale-style')||{}).textContent"),
                  "body:not(.marp) #preview{--md-width-scale:0.9 !important;}")
            check("...and the artifact carries it",
                  page.evaluate(
                      "async () => { const a = await buildExportArtifact();"
                      " const h = typeof a === 'string' ? a : a.html;"
                      " return h.includes('--md-width-scale:0.9'); }"), True)
            # ---- no upper / lower bound (twin of the font block above) ------------
            def cw_click(act):
                page.evaluate(
                    "() => document.querySelector('#content-width-row [data-act=\"%s\"]').click()" % act)
                page.wait_for_timeout(150)
            page.evaluate("() => setWidthScale(2.0)")
            page.wait_for_timeout(150)
            check("the top anchor does not disable the + button",
                  page.evaluate(
                      "() => document.querySelector('#content-width-row [data-act=\"width-scale-up\"]').disabled"),
                  False)
            cw_click('width-scale-up')
            check("...and pressing it goes past the old 200% ceiling", cw_stored(), "2.25")
            check("...widening the column past it too", cw_max(), "2025px")   # 2.25 x 900
            cw_click('width-scale-down')
            check("...and coming back down lands on the top anchor", cw_stored(), "2")
            page.evaluate("() => setWidthScale(0.6)")
            page.wait_for_timeout(150)
            check("the bottom anchor does not disable the − button",
                  page.evaluate(
                      "() => document.querySelector('#content-width-row [data-act=\"width-scale-down\"]').disabled"),
                  False)
            cw_click('width-scale-down')
            check("...and pressing it goes below the old 60% floor", cw_stored(), "0.54")
            page.evaluate(
                "() => { const el = document.getElementById('width-scale-value');"
                " el.value = '300'; el.dispatchEvent(new Event('change', { bubbles: true })); }")
            page.wait_for_timeout(150)
            check("typing a percentage sets the width", cw_stored(), "3")
            check("...and it reaches the column", cw_max(), "2700px")
            page.evaluate(
                "() => document.querySelector('#content-width-row [data-act=\"width-scale-reset\"]').click()")
            page.wait_for_timeout(150)
            check("its reset button restores the authored width", cw_max(), "900px")
            check("...clearing the stored value", cw_stored(), None)
            check("...and stamping nothing at all",
                  page.evaluate(
                      "() => (document.getElementById('width-scale-style')||{}).textContent"), "")
            # body.wide is `max-width: none` at (1,1,0) and outranks every theme's own
            # cap, so the two are controls of the same quantity. Adjusting the width
            # therefore CLEARS 全幅表示 rather than storing a value that does nothing.
            press(page, "w")
            check("W turns on the full-width layout",
                  page.evaluate("() => document.body.classList.contains('wide')"), True)
            check("...and the width row says so",
                  page.evaluate(
                      "() => !document.querySelector('#content-width-row .cw-wide').hidden"), True)
            check("...without disabling its stepper",
                  page.evaluate(
                      "() => document.querySelector('#content-width-row [data-act=\"width-scale-down\"]').disabled"),
                  False)
            page.evaluate(
                "() => document.querySelector('#content-width-row [data-act=\"width-scale-down\"]').click()")
            page.wait_for_timeout(150)
            check("...and pressing it releases the full-width layout",
                  page.evaluate("() => document.body.classList.contains('wide')"), False)
            check("...persisting that release too",
                  page.evaluate("() => localStorage.getItem('wide')"), "false")
            check("...so the multiplier actually reaches the column", cw_max(), "810px")
            page.evaluate(
                "() => document.querySelector('#content-width-row [data-act=\"width-scale-reset\"]').click()")
            page.wait_for_timeout(150)
            press(page, "Escape")
            # A vertical theme's inline axis is `height`, and the container scrolls
            # horizontally with overflow-y: hidden — so the 版面 can be shortened but
            # never lengthened past the viewport, where it would be unreachable.
            page.evaluate("async () => { await applyUserStyle('tategaki.css'); }")
            shoot.wait_for_render(page)
            page.wait_for_timeout(200)
            def cw_height():
                return page.evaluate(
                    "() => getComputedStyle(document.getElementById('preview')).height")
            check("a vertical theme starts at the full viewport line length",
                  cw_height(), "860px")   # 900 viewport - 40
            page.evaluate("() => setWidthScale(0.8)")
            page.wait_for_timeout(150)
            check("...and the multiplier shortens the line", cw_height(), "688px")
            page.evaluate("() => setWidthScale(1.5)")
            page.wait_for_timeout(150)
            check("...but is clamped at 1.0 on the way up", cw_height(), "860px")
            page.evaluate("() => setWidthScale(1)")
            page.wait_for_timeout(150)
            # bunko defines its 版面 in CHARACTERS, so it refuses the width multiplier
            # for exactly the reason it refuses the font one — its ⚙ is the control.
            page.evaluate("async () => { await applyUserStyle('bunko.css'); }")
            shoot.wait_for_render(page)
            page.wait_for_timeout(200)
            press(page, "s")
            check("under a character-defined 版面 the width row reports itself inactive",
                  page.evaluate(
                      "() => !document.querySelector('#content-width-row .cw-fixed').hidden"), True)
            check("...with its stepper disabled",
                  page.evaluate(
                      "() => document.querySelector('#content-width-row [data-act=\"width-scale-down\"]').disabled"),
                  True)
            check("...and its readout field disabled with them",
                  page.evaluate("() => document.getElementById('width-scale-value').disabled"), True)
            press(page, "Escape")
            page.evaluate("() => setWidthScale(0.8)")
            page.wait_for_timeout(150)
            check("...storing nothing there either", cw_stored(), None)
            check("...leaving the 版面 exactly as the theme set it", cw_height(), "663px")
            page.evaluate("() => applyUserStyle(null)")
            shoot.wait_for_render(page)

            # ---------- body font (S modal 本文のフォント) ----------
            # The list is serve.py's fixed SYSTEM_FONTS. After the 版面 assertions
            # above for the same reason the width block is.
            def bf_family(sel="#preview"):
                return page.evaluate(
                    "(s) => getComputedStyle(document.querySelector(s)).fontFamily", sel)
            def bf_stored():
                return page.evaluate("() => localStorage.getItem('bodyFont')")
            bf_default = bf_family()
            press(page, "s")
            page.wait_for_function("() => document.querySelectorAll('#body-font-select optgroup').length === 2")
            check("the font list is grouped, Japanese first, under localized names",
                  page.evaluate(
                      "() => [...document.querySelectorAll('#body-font-select optgroup')]"
                      ".map(g => [...g.children].map(o => o.value + '=' + o.textContent))"),
                  [["MS Gothic=ＭＳ ゴシック", "Yu Gothic=游ゴシック"],
                   ["Consolas=Consolas", "Impact=Impact"]])
            check("...starting on the style's own face",
                  page.evaluate("() => document.getElementById('body-font-select').value"), "")
            page.select_option("#body-font-select", "Impact")
            page.wait_for_timeout(150)
            check("picking a font puts it first in the body stack",
                  bf_family().split(",")[0].strip('"'), "Impact")
            check("...persisted by family name", bf_stored(), "Impact")
            check("...with the baseline stack behind it",
                  "Segoe UI" in bf_family(), True)
            check("...and code keeps its monospace face",
                  page.evaluate(
                      "() => { const c = document.createElement('code');"
                      " document.getElementById('preview').appendChild(c);"
                      " const f = getComputedStyle(c).fontFamily; c.remove(); return f; }")
                  .startswith("Consolas"), True)
            # Type-ahead in the list must not reach the single-key shortcuts.
            dark = page.evaluate("() => document.body.classList.contains('dark-mode')")
            page.focus("#body-font-select")
            page.keyboard.press("m")
            page.wait_for_timeout(100)
            check("type-ahead in the font list does not toggle the theme",
                  page.evaluate("() => document.body.classList.contains('dark-mode')"), dark)
            page.evaluate("() => setBodyFont({ name: 'Impact' })")
            page.evaluate("async () => { await applyUserStyle('tategaki.css'); }")
            shoot.wait_for_render(page)
            page.wait_for_timeout(200)
            check("under a theme the pick still wins, with the theme's own stack behind it",
                  [s.strip().strip('"') for s in bf_family().split(",")][:2], ["Impact", "Yu Mincho"])
            page.evaluate("async () => { await applyUserStyle('bunko.css'); }")
            shoot.wait_for_render(page)
            page.wait_for_timeout(200)
            check("bunko takes the font without its 版面 moving",
                  [bf_family().split(",")[0].strip('"'), cw_height()], ["Impact", "663px"])
            page.evaluate("() => applyUserStyle(null)")
            shoot.wait_for_render(page)
            page.evaluate("() => setBodyFont({ name: 'x\"; } body { display: none' })")
            page.wait_for_timeout(100)
            check("a name that could leave the CSS string is refused",
                  [bf_stored(), bf_family()], [None, bf_default])
            page.evaluate("() => setBodyFont({ name: 'No Such Font' })")
            check("an uninstalled font is still shown as the current choice",
                  page.evaluate("() => document.getElementById('body-font-select').value"),
                  "No Such Font")
            page.evaluate("() => document.querySelector('[data-act=\"body-font-reset\"]').click()")
            page.wait_for_timeout(100)
            check("reset returns to the style's own face", [bf_stored(), bf_family()],
                  [None, bf_default])
            # Weight and italic, in the same row.
            def bf_opts():
                return page.evaluate(
                    "() => { const w = document.getElementById('body-font-weight');"
                    " return [[...w.options].map(o => o.value + '=' + o.textContent).slice(1),"
                    " w.value, w.disabled,"
                    " document.getElementById('body-font-italic-label').textContent"
                    " === t('style.bodyFontItalicSynth')]; }")
            # (weight, style) of nodes appended to #preview, so the result does not
            # depend on what the sample document happens to contain.
            def bf_probe():
                return page.evaluate("""() => {
                    const d = document.createElement('div');
                    d.innerHTML = '<p>a<em>b</em><code>c</code><strong><code>d</code></strong></p>'
                        + '<h2>e<em>f</em></h2><pre>g</pre><svg><text>h</text></svg>';
                    document.getElementById('preview').appendChild(d);
                    const out = {};
                    for (const s of ['p', 'p > em', 'p > code', 'strong', 'strong > code', 'h2', 'h2 > em',
                                     'pre', 'svg > text']) {
                        const c = getComputedStyle(d.querySelector(s));
                        out[s] = c.fontWeight + ' ' + c.fontStyle;
                    }
                    d.remove();
                    return out;
                }""")
            bf_base = bf_probe()
            page.select_option("#body-font-select", "MS Gothic")
            check("a font with one weight offers no choice, and says its italic is synthesized",
                  bf_opts(), [["400=400 Regular"], "", True, True])
            page.select_option("#body-font-select", "Consolas")
            check("...one with a real italic does not", bf_opts()[2:], [False, False])
            page.select_option("#body-font-select", "Yu Gothic")
            check("the weights listed are the font's own", bf_opts()[0],
                  ["300=300 Light", "400=400 Regular", "500=500 Medium", "700=700 Bold"])
            page.select_option("#body-font-weight", "300")
            page.wait_for_timeout(100)
            check("a weight reaches the text but not code, headings, bold or figures",
                  bf_probe(), {**bf_base, "p": "300 normal", "p > em": "300 italic"})
            page.check("#body-font-italic")
            page.wait_for_timeout(100)
            check("italic does too, and emphasis inside it turns upright",
                  bf_probe(), {**bf_base, "p": "300 italic", "p > em": "300 normal",
                                "strong": "700 italic"})
            check("both are persisted",
                  page.evaluate("() => [localStorage.bodyFontWeight, localStorage.bodyFontItalic]"),
                  ["300", "on"])
            page.select_option("#body-font-select", "Consolas")
            check("a weight the next font lacks is dropped",
                  [bf_opts()[1], page.evaluate("() => localStorage.getItem('bodyFontWeight')")],
                  ["", None])
            page.evaluate("() => setBodyFont({ weight: '400;} body{display:none' })")
            check("a weight that is not a number is refused",
                  page.evaluate("() => bodyFont.weight"), "")
            page.evaluate("() => document.querySelector('[data-act=\"body-font-reset\"]').click()")
            page.wait_for_timeout(100)
            check("reset clears weight and italic too",
                  [bf_probe(), page.evaluate(
                      "() => ['bodyFont', 'bodyFontWeight', 'bodyFontItalic']"
                      ".map(k => localStorage.getItem(k))")],
                  [bf_base, [None, None, None]])
            page.evaluate("async () => { await applyUserStyle('tategaki.css'); }")
            shoot.wait_for_render(page)
            page.evaluate("() => __updateBodyFontUI()")
            check("with no font chosen, the style's own stack decides the weights",
                  page.evaluate("() => __bodyFontFaces().weights"),
                  page.evaluate(
                      "() => { const s = getComputedStyle(document.getElementById('preview')).fontFamily;"
                      " return /Yu Gothic/.test(s) ? [300, 400, 500, 700]"
                      " : /MS Gothic/.test(s) ? [400] : []; }"))
            page.evaluate("() => applyUserStyle(null)")
            shoot.wait_for_render(page)
            check("...leaving nothing for the export to carry",
                  page.evaluate("() => document.getElementById('body-font-style').textContent"), "")
            press(page, "Escape")

            press(page, "h")
            check("H opens the help modal",
                  page.evaluate("() => !!document.querySelector('#help-modal.visible')"), True)
            press(page, "Escape")
            check("Escape closes the help modal",
                  page.evaluate("() => !!document.querySelector('#help-modal.visible')"), False)

            # ---------- IPC-posting shortcuts (E / X / Ctrl+N / Ctrl+D) ----------
            page.evaluate("() => { window.__sentIpc.length = 0; }")
            press(page, "e")
            sent = page.evaluate("() => window.__sentIpc.slice()")
            check("E posts openeditor:", any(m.startswith("openeditor:") for m in sent), True)

            page.evaluate("() => { window.__sentIpc.length = 0; }")
            press(page, "n", ctrl=True)
            sent = page.evaluate("() => window.__sentIpc.slice()")
            check("Ctrl+N posts newfile:", "newfile:" in sent, True)

            page.evaluate("() => { window.__sentIpc.length = 0; }")
            press(page, "d", ctrl=True)
            sent = page.evaluate("() => window.__sentIpc.slice()")
            check("Ctrl+D posts openinstalldir:", "openinstalldir:" in sent, True)

            # ---------- referenced-file reload (assetwatch / F5 / Ctrl+R) ----------
            # samples/sample.md references images/test.png; the first render
            # must have reported it, and at generation 0 no `?v=` may appear
            # (that is what keeps every domdump digest unchanged).
            img_src = "() => document.querySelector('#preview img[src*=\"test.png\"]').getAttribute('src')"
            check("gen 0: image URL carries no ?v=", "?v=" in page.evaluate(img_src), False)
            check("the referenced-file set was reported to the host",
                  page.evaluate("() => !!__assetWatchSent"
                                " && JSON.parse(__assetWatchSent).some(p => p.endsWith('images/test.png'))"),
                  True)
            # A re-render with the same set must not post again (live-edit keystrokes).
            page.evaluate("() => { window.__sentIpc.length = 0; }")
            page.evaluate("async () => { await renderMarkdown(currentMarkdown); }")
            sent = page.evaluate("() => window.__sentIpc.slice()")
            check("an unchanged set posts no assetwatch:",
                  any(m.startswith("assetwatch:") for m in sent), False)
            # Host-side change notification: debounced, then re-fetch with ?v=1.
            page.evaluate("() => { window.__survivor = 1; window.__onAssetChanged(); window.__onAssetChanged(); }")
            page.wait_for_function("() => /\\?v=1$/.test(document.querySelector('#preview img[src*=\"test.png\"]').getAttribute('src'))")
            check("__onAssetChanged bumps the generation once (debounced)",
                  page.evaluate("() => __assetGen"), 1)
            # F5 / Ctrl+R: app reload, never the browser's page reload.
            for label, key, ctrl in [("F5", "F5", False), ("Ctrl+R", "r", True)]:
                page.evaluate("() => { window.__sentIpc.length = 0; }")
                gen = page.evaluate("() => __assetGen")
                press(page, key, ctrl=ctrl)
                sent = page.evaluate("() => window.__sentIpc.slice()")
                check("%s posts reload:" % label, "reload:" in sent, True)
                check("%s bumps the generation" % label, page.evaluate("() => __assetGen"), gen + 1)
                check("%s does not reload the page" % label,
                      page.evaluate("() => window.__survivor"), 1)
            # In a text field the browser reload is still suppressed, but the
            # app does nothing.
            page.evaluate("""() => { const i = document.createElement('input');
                i.id = '__f5probe'; document.body.appendChild(i); i.focus();
                window.__sentIpc.length = 0; }""")
            press(page, "F5")
            check("F5 in a text field posts nothing and keeps the page",
                  page.evaluate("() => [window.__sentIpc.length, window.__survivor]"), [0, 1])
            page.evaluate("() => { document.getElementById('__f5probe').remove(); document.body.focus(); }")

            # ---------- negative: modifiers must suppress plain keys ----------
            page.evaluate("() => { window.__sentIpc.length = 0; }")
            before = body_has(page, "wide")
            press(page, "w", ctrl=True)
            check("Ctrl+W does NOT toggle wide", body_has(page, "wide"), before)
            press(page, "w", alt=True)
            check("Alt+W does NOT toggle wide", body_has(page, "wide"), before)

            # Shift is excluded from the Ctrl-combos on purpose.
            page.evaluate("() => { window.__sentIpc.length = 0; }")
            press(page, "n", ctrl=True, shift=True)
            sent = page.evaluate("() => window.__sentIpc.slice()")
            check("Ctrl+Shift+N posts nothing", sent, [])

            # ---------- negative: text-entry focus must suppress shortcuts ----------
            page.evaluate("""() => {
              const d = document.createElement('div');
              d.id = 'kc-edit'; d.contentEditable = 'true'; d.textContent = 'x';
              document.body.appendChild(d); d.focus();
            }""")
            before = body_has(page, "wide")
            press(page, "w")
            check("W in a contenteditable does NOT toggle wide", body_has(page, "wide"), before)
            page.evaluate("() => { window.__sentIpc.length = 0; }")
            press(page, "n", ctrl=True)
            check("Ctrl+N in a contenteditable posts nothing",
                  page.evaluate("() => window.__sentIpc.slice()"), [])
            page.evaluate("() => { const d=document.getElementById('kc-edit'); d && d.remove(); }")

            # ---------- positive: a focused task checkbox must NOT suppress shortcuts ----
            # A task-list checkbox is interactive (clicking it writes back to the .md) and
            # Chromium focuses it on click. It is an <input>, so the text-entry guard used
            # to swallow every single-letter shortcut after one click — and permanently if
            # the toggle was refused, since nothing then re-renders #preview.
            focused = page.evaluate("""() => {
              const b = document.querySelector('#preview li.task-list-item input[type=checkbox]');
              if (!b) return 'NO TASK CHECKBOX IN FIXTURE';
              b.focus();
              return document.activeElement === b;
            }""")
            check("a task checkbox can take focus", focused, True)
            before = body_has(page, "wide")
            press(page, "w")
            check("W with a task checkbox focused still toggles wide",
                  body_has(page, "wide"), not before)
            press(page, "w")   # restore
            page.evaluate("() => document.activeElement.blur()")

            # ---------- Marp deck navigation (P / arrows) ----------
            load(args.marp_doc)
            press(page, "p")
            mode1 = page.evaluate(
                "() => document.body.classList.contains('deck-mode') ? 'deck'"
                " : document.body.classList.contains('list-mode') ? 'list' : 'scroll'")
            check("P changes the Marp view mode", mode1 != "scroll", True)
            # Get into deck mode regardless of where the cycle started.
            for _ in range(3):
                if page.evaluate("() => document.body.classList.contains('deck-mode')"):
                    break
                press(page, "p")
            check("P reaches deck mode",
                  page.evaluate("() => document.body.classList.contains('deck-mode')"), True)
            ACTIVE_IDX = ("() => { const all = [...document.querySelectorAll("
                          "'div.marpit > svg[data-marpit-svg]')];"
                          " return all.findIndex(s => s.classList.contains('active')); }")
            idx0 = page.evaluate(ACTIVE_IDX)
            press(page, "ArrowRight")
            check("ArrowRight advances the deck",
                  page.evaluate(ACTIVE_IDX), idx0 + 1)
            press(page, "ArrowLeft")
            check("ArrowLeft goes back",
                  page.evaluate(ACTIVE_IDX), idx0)
            press(page, "End")
            last = page.evaluate(
                "() => document.querySelectorAll('div.marpit > svg[data-marpit-svg]').length - 1")
            check("End jumps to the last slide",
                  page.evaluate(ACTIVE_IDX), last)
            press(page, "Home")
            check("Home jumps to the first slide",
                  page.evaluate(ACTIVE_IDX), 0)

            # ---------- deck slide counter (C) ----------
            COUNTER = ("() => [getComputedStyle(document.getElementById('slide-counter')).display,"
                       " localStorage.getItem('marpHideCounter')]")
            check("the slide counter is visible by default", page.evaluate(COUNTER), ["block", None])
            press(page, "c")
            check("C hides the slide counter", page.evaluate(COUNTER), ["none", "true"])
            load(args.marp_doc)
            check("the hidden counter survives a reload",
                  [body_has(page, "deck-mode")] + page.evaluate(COUNTER), [True, "none", "true"])
            press(page, "c")
            check("C shows it again", page.evaluate(COUNTER), ["block", "false"])
            press(page, "p")
            press(page, "p")   # deck -> list -> scroll
            press(page, "c")
            check("C is inert outside deck mode",
                  [body_has(page, "deck-mode")] + page.evaluate(COUNTER), [False, "none", "false"])
            press(page, "p")   # back to deck for the checks below

            # The bundled family numbers pages as current / total; Marp's built-ins
            # keep the bare number. Marpit silently comments out a `content` it does
            # not recognise, so read the computed value, not the stylesheet.
            page_no = page.evaluate("""async () => {
              const out = {}, marp = await getMarp();
              for (const th of ['magenta', 'dark', 'default']) {
                const r = marp.render('---\\nmarp: true\\ntheme: ' + th +
                  '\\npaginate: true\\n---\\n\\n# a\\n\\n---\\n\\n# b\\n\\n---\\n\\n# c\\n');
                const host = document.createElement('div');
                host.attachShadow({mode: 'open'}).innerHTML = '<style>' + r.css + '</style>' + r.html;
                document.body.appendChild(host);
                const s = host.shadowRoot.querySelectorAll('section')[1];
                out[th] = [getComputedStyle(s, '::after').content,
                           s.getAttribute('data-marpit-pagination'),
                           s.getAttribute('data-marpit-pagination-total')];
                host.remove();
              }
              return out;
            }""")
            print("  page number:", page_no)
            for th in ("magenta", "dark"):
                check("%s numbers pages as current / total" % th, page_no[th][0], '"2 / 3"')
            check("default keeps the bare page number", page_no["default"][0], '"2"')
            check("Marpit stamps current and total", page_no["magenta"][1:], ["2", "3"])

            # Deck zoom under a pinch follows the fingers: exp(-Σ/100), no easing.
            # (×1.15 per event — the mouse rung — would be ~×10 for this gesture.)
            ctr = page.evaluate("() => { const r = document.querySelector('div.marpit > svg.active').getBoundingClientRect();"
                                " return [r.left + r.width / 2, r.top + r.height / 2]; }")
            pinch(17, -2.4, sel="div.marpit > svg.active", x=ctr[0], y=ctr[1])
            check("a pinch zooms the deck slide by the pinch's own scale",
                  round(page.evaluate("() => __marpZoom.scale"), 3), round(__import__("math").exp(0.408), 3))
            check("...with no easing in the way",
                  page.evaluate("() => document.querySelector('div.marpit > svg.active').style.transition"), "none")
            z0 = page.evaluate("() => __marpZoom.scale")
            page.mouse.move(ctr[0], ctr[1])
            page.keyboard.down("Control")
            page.mouse.wheel(0, -100)
            page.keyboard.up("Control")
            check("a mouse notch keeps the 1.15 rung",
                  round(page.evaluate("() => __marpZoom.scale") / z0, 3), 1.15)
            page.evaluate("() => __resetMarpZoom()")

            # ---------- Marp colour themes: one ⚙ picker drives the palette ----------
            # Every bundled assets/marp/*.css declares a single @user-vars control,
            # --theme-color, and derives all other tokens from it with oklch relative
            # colours (lightness fixed, hue/chroma follow). The DOM digest cannot see
            # any of this: computed colours are not recorded, and the picker changes
            # no markup at all.
            CANVAS_HEX = """(css) => { const cv=document.createElement('canvas'); cv.width=cv.height=1;
              const ctx=cv.getContext('2d'); ctx.fillStyle='#000'; ctx.fillStyle=css; ctx.fillRect(0,0,1,1);
              const d=ctx.getImageData(0,0,1,1).data;
              return '#'+[d[0],d[1],d[2]].map(x=>x.toString(16).padStart(2,'0')).join(''); }"""

            def token_hex(name):
                # getComputedStyle hands relative colours back in oklch() form, so
                # normalize through a 1x1 canvas instead of parsing.
                css = page.evaluate(
                    "(n) => getComputedStyle(document.querySelector('#preview [data-marpit-svg] section'))"
                    ".getPropertyValue(n)", name)
                return page.evaluate(CANVAS_HEX, css)

            check("magenta's derived --accent reproduces the designed hex",
                  token_hex("--accent"), "#c2185b")
            check("...and so does the rule colour (second hue, dH about -160 deg)",
                  token_hex("--rule"), "#00838f")
            press(page, "s")
            page.wait_for_function(
                "() => document.querySelectorAll('#style-modal tr.style-row[data-marp-file] .style-gear').length > 0")
            marp_gears = page.evaluate(
                "() => [...document.querySelectorAll('#style-modal tr.style-row[data-marp-file]')]"
                ".filter(tr => tr.querySelector('.style-gear')).map(tr => tr.dataset.marpTheme)")
            check("every bundled Marp colour theme gets a gear, listed by name",
                  marp_gears, ["black", "dark", "gold", "green", "indigo", "magenta", "purple", "silver"])
            page.evaluate(
                "() => document.querySelector"
                "('tr.style-row[data-marp-theme=\"magenta\"] .style-gear').click()")
            page.wait_for_function("() => !document.getElementById('style-vars-pane').hidden")
            check("the gear opens the pane for the active Marp theme (titled by theme name)",
                  page.evaluate("() => document.getElementById('style-modal-title').textContent"),
                  page.evaluate("() => window.__I18N['style.settingsFor'].ja"
                                ".replace('{name}', 'magenta')"))
            check("...with exactly one control, the theme colour",
                  page.evaluate("() => document.querySelectorAll('#style-vars-pane .sv-row').length"), 1)
            lines_before = page.evaluate(
                "() => [...document.querySelectorAll('#preview [data-line]')].map(e => e.dataset.line).join(',')")
            page.evaluate(
                "() => { const el = document.querySelector('#style-vars-pane input[type=color]');"
                " el.value = '#1e88e5';"
                " el.dispatchEvent(new Event('input', {bubbles:true}));"
                " el.dispatchEvent(new Event('change', {bubbles:true})); }")
            page.wait_for_timeout(200)
            check("picking a blue re-derives the accent at the designed lightness",
                  token_hex("--accent"), "#006dc8")
            check("...the rule hue follows at its designed offset",
                  token_hex("--rule"), "#85723a")
            check("...and the ::: message border follows the same token",
                  page.evaluate(CANVAS_HEX, page.evaluate(
                      "() => getComputedStyle(document.querySelector('#preview .md-message')).borderTopColor")),
                  "#006dc8")
            check("...persisted under the marp/ key",
                  page.evaluate("() => JSON.parse(localStorage.getItem('styleVars:marp/magenta.css'))"
                                "['--theme-color']"), "#1e88e5")
            check("...with no re-render (only custom properties moved)",
                  page.evaluate(
                      "() => [...document.querySelectorAll('#preview [data-line]')].map(e => e.dataset.line).join(',')"),
                  lines_before)
            check("...and the artifact carries the override",
                  page.evaluate("async () => (await buildExportArtifact()).html.includes"
                                "('--theme-color:#1e88e5 !important')"), True)
            page.evaluate("() => document.querySelector('#style-vars-pane .sv-reset').click()")
            page.wait_for_timeout(200)
            check("reset restores the designed palette",
                  token_hex("--accent"), "#c2185b")
            check("...and clears the stored value",
                  page.evaluate("() => localStorage.getItem('styleVars:marp/magenta.css')"), None)
            press(page, "Escape")
            check("Escape closes the Marp theme modal",
                  page.evaluate("() => !!document.querySelector('#style-modal.visible')"), False)

            # ---------- autofit leaves no residual scrollbar (A) ----------
            # fitMarpSlides() sizes the .marp-fit-body scroll region from its own
            # measurement of the body's content height, so if the two disagree the
            # slide keeps a scrollbar on content the fit report calls fitted. The DOM
            # digest cannot see this (it records the inline px, not whether they hold
            # the content), and it is exactly how the marp.md 定義リスト slide broke:
            # the measurement ran with overflow:visible, which collapses the body's
            # trailing margin OUT of scrollHeight, while the applied overflow-y:auto
            # makes the wrapper a BFC and contains it -- 16px of overflow.
            FIT_STATE = """() => [...document.querySelectorAll(
              'div.marpit > svg[data-marpit-svg] > foreignObject > section')]
              .map((s, i) => {
                const b = s.querySelector(':scope > .marp-fit-body');
                if (!b) return null;
                const m = /scale\(([\d.]+)\)/.exec(b.style.transform || '');
                return { i: i + 1, fitted: !!b.style.height,
                         scale: m ? parseFloat(m[1]) : 1,
                         scrolls: b.scrollHeight > b.clientHeight + 0.5 };
              }).filter(Boolean)"""

            def fit_state():
                """Measure every slide in scroll layout (a display:none deck slide
                reports 0 and is skipped by the fit pass)."""
                page.evaluate("() => { document.body.classList.remove('deck-mode','list-mode');"
                              " fitMarpSlides(); }")
                page.wait_for_timeout(200)
                page.evaluate("() => fitMarpSlides()")
                return page.evaluate(FIT_STATE)

            def want_autofit(on):
                for _ in range(2):
                    cur = page.evaluate("() => localStorage.getItem('marpAutofit')") != "false"
                    if cur == on:
                        return
                    press(page, "a")

            want_autofit(True)
            st = fit_state()
            check("autofit shrinks at least one slide", any(s["fitted"] for s in st), True)
            check("no shrunk-to-fit slide keeps a scrollbar",
                  [s["i"] for s in st if s["scale"] > 0.5001 and s["scrolls"]], [])
            check("a slide floored at the 0.5 minimum stays scrollable",
                  any(s["scale"] <= 0.5001 and s["scrolls"] for s in st), True)
            want_autofit(False)
            check("with autofit off an overflowing body scrolls instead of clipping",
                  any(s["fitted"] and s["scrolls"] and s["scale"] == 1 for s in fit_state()), True)
            want_autofit(True)

            # ---------- context menus (__createContextMenu) ----------
            load("samples/math.md")
            MENU = "() => document.querySelectorAll('.app-context-menu .app-menu-item').length"
            VISIBLE = ("() => { const m = document.querySelector('.app-context-menu');"
                       " return !!m && m.style.display !== 'none'; }")

            def right_click_center(selector):
                """Right-click an element's center via raw mouse coords.

                Playwright's actionability check rejects `.katex` (its own inner
                spans "intercept" pointer events), but the app resolves the target
                with closest('.katex'), so hitting a descendant is equivalent.

                ⚠ The scroll is its own step with a settle wait, NOT folded into the
                measuring evaluate. __createContextMenu() dismisses on scroll in the
                capture phase, and Chromium delivers the scroll event a frame or two
                after scrollIntoView() returns — so a right-click issued in the same
                breath opens the menu and then has it closed again under it. That is
                a ~1-in-3 flake, and it looks exactly like "the menu never opened".
                """
                page.evaluate("(sel) => { const el = document.querySelector(sel);"
                              " if (el) el.scrollIntoView({ block: 'center' }); }", selector)
                page.wait_for_timeout(350)
                box = page.evaluate("""(sel) => {
                  const el = document.querySelector(sel);
                  if (!el) return null;
                  const r = el.getBoundingClientRect();
                  return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
                }""", selector)
                assert box, "selector not found: %s" % selector
                page.mouse.click(box["x"], box["y"], button="right")
                page.wait_for_timeout(150)

            def menu_labels():
                return page.evaluate(
                    "() => [...document.querySelectorAll('.app-context-menu > .app-menu-item')]"
                    ".map(i => i.textContent)")

            def i18n_ja(*keys):
                return page.evaluate("(ks) => ks.map(k => window.__I18N[k].ja)", list(keys))

            def click_menu_item(index):
                page.evaluate("(i) => document.querySelectorAll("
                              "'.app-context-menu > .app-menu-item')[i].click()", index)

            def saved_figures():
                """Every `savefigure:` payload the IPC tap recorded, decoded."""
                out = []
                for msg in page.evaluate(
                        "() => window.__sentIpc.filter(m => m.startsWith('savefigure:'))"):
                    p = json.loads(msg[len("savefigure:"):])
                    p["bytes"] = base64.b64decode(p["data"])
                    out.append(p)
                return out

            def copied_figures():
                """Every `copyfigure:` payload the IPC tap recorded, decoded."""
                out = []
                for msg in page.evaluate(
                        "() => window.__sentIpc.filter(m => m.startsWith('copyfigure:'))"):
                    p = json.loads(msg[len("copyfigure:"):])
                    p["bytes"] = base64.b64decode(p["data"])
                    if p.get("dib"):
                        p["dib_bytes"] = base64.b64decode(p["dib"])
                    out.append(p)
                return out

            def saved_figure_batches():
                """Every `savefigures:` payload the IPC tap recorded, decoded."""
                out = []
                for msg in page.evaluate(
                        "() => window.__sentIpc.filter(m => m.startsWith('savefigures:'))"):
                    p = json.loads(msg[len("savefigures:"):])
                    for it in p["items"]:
                        it["bytes"] = base64.b64decode(it["data"])
                    out.append(p)
                return out

            # Right-clicking rendered math opens the copy menu...
            right_click_center("#preview .katex")
            check("right-click on KaTeX opens the menu", page.evaluate(VISIBLE), True)
            check("...with two copy items", page.evaluate(MENU), 2)
            labels = page.evaluate(
                "() => [...document.querySelectorAll('.app-context-menu .app-menu-item')]"
                ".map(i => i.textContent)")
            # Expected copy comes from the page's own table, so this asserts the
            # wiring rather than the wording (the harness pins uiLang=ja).
            check("...labelled Copy MathML / Copy LaTeX", labels,
                  page.evaluate("() => [window.__I18N['menu.copyMathML'].ja,"
                                " window.__I18N['menu.copyLatex'].ja]"))
            check("...and neither is disabled",
                  page.evaluate("() => [...document.querySelectorAll("
                                "'.app-context-menu .app-menu-item.disabled')].length"), 0)

            # Escape dismisses it.
            press(page, "Escape")
            check("Escape dismisses the context menu", page.evaluate(VISIBLE), False)

            # ⚠ INVERTED ON PURPOSE. Plain prose used to fall through to WebView2's
            # native menu; empty preview space is now the app's own menu, because it
            # is where "save every figure" lives. The fall-through survives only for
            # the targets the native menu still does better — asserted further down,
            # next to the batch save that motivated the change.
            right_click_center("#preview p:not(:has(.katex))")
            check("right-click on prose opens the app menu", page.evaluate(VISIBLE), True)
            check("...offering save-all / back / forward", menu_labels(),
                  i18n_ja("menu.saveAllFigures", "menu.historyBack", "menu.historyForward"))
            # math.md carries no figure at all, so all three items are inert here.
            check("...all inert in a figureless document with one history entry",
                  page.evaluate("() => [...document.querySelectorAll("
                                "'.app-context-menu .app-menu-item')].map("
                                "i => i.classList.contains('disabled'))"),
                  [True, True, True])
            press(page, "Escape")

            # Clamped inside the viewport even when opened at the far corner.
            box = page.evaluate("() => { const k = document.querySelector('#preview .katex');"
                                " k.scrollIntoView(); const r = k.getBoundingClientRect();"
                                " return {x: r.left + 2, y: r.top + 2}; }")
            page.mouse.move(box["x"], box["y"])
            page.mouse.click(box["x"], box["y"], button="right")
            page.wait_for_timeout(150)
            fits = page.evaluate("""() => {
              const m = document.querySelector('.app-context-menu');
              if (!m || m.style.display === 'none') return null;
              const r = m.getBoundingClientRect();
              return r.right <= window.innerWidth && r.bottom <= window.innerHeight
                  && r.left >= 0 && r.top >= 0;
            }""")
            check("the menu is clamped inside the viewport", fits, True)
            press(page, "Escape")

            # ---------- right-click figure save (savefigure:) ----------
            # The DOM digest cannot see any of this: the menu lives in <body>, not in
            # #preview, and the payload never touches the DOM at all. Asserting the
            # decoded bytes is the only thing that proves the serializer produced a
            # standalone document rather than the live element's markup.
            want_svg, want_png = i18n_ja("menu.saveSvg", "menu.savePng")
            want_csvg, want_cpng = i18n_ja("menu.copySvg", "menu.copyPng")
            # A mermaid figure alone also offers the inspector window, first.
            (want_insp, want_layout) = i18n_ja("menu.openInspector", "menu.mmdLayout")

            load(args.doc)          # samples/sample.md carries mermaid

            # A selection now belongs to the app's menu (review comments,
            # preview-review.md) — which is why that menu must carry its own Copy:
            # taking the event removes WebView2's native one.
            (want_copy, want_comment) = i18n_ja("menu.copy", "menu.addComment")
            page.evaluate("() => { const p = document.querySelector("
                          "'#preview p:not(:has(.katex))');"
                          " const r = document.createRange(); r.selectNodeContents(p);"
                          " const s = getSelection(); s.removeAllRanges(); s.addRange(r); }")
            right_click_center("#preview p:not(:has(.katex))")
            check("right-click on a text selection opens the app menu", page.evaluate(VISIBLE), True)
            check("...offering Copy and Add comment", menu_labels(), [want_copy, want_comment])
            press(page, "Escape")
            page.evaluate("() => getSelection().removeAllRanges()")
            # The fall-through case the app menu deliberately does NOT take: an
            # <img> keeps 「画像を保存」, which this menu does not offer.
            right_click_center("#preview img")
            check("right-click on an image stays native", page.evaluate(VISIBLE), False)
            # ...while empty space in a document that HAS figures offers the batch.
            right_click_center("#preview p:not(:has(.katex))")
            check("save-all is enabled where there are figures to save",
                  page.evaluate("() => document.querySelector("
                                "'.app-context-menu .app-menu-item').classList"
                                ".contains('disabled')"), False)
            press(page, "Escape")

            right_click_center("#preview .mermaid svg")
            check("right-click on a mermaid figure opens the menu",
                  page.evaluate(VISIBLE), True)
            check("...offering the inspector, Layout, then Save / Copy as SVG / PNG", menu_labels(),
                  [want_insp, want_layout, want_svg, want_png, want_csvg, want_cpng])
            click_menu_item(2)
            page.wait_for_function("() => window.__sentIpc.some("
                                   "m => m.startsWith('savefigure:'))", timeout=15000)
            figs = saved_figures()
            check("one savefigure: is posted", len(figs), 1)
            svg_fig = figs[0]
            check("...named <doc>-<kind><n>.svg", svg_fig["suggestedName"], "sample-mermaid1.svg")
            check("...with ext svg", svg_fig["ext"], "svg")

            doc_el = xml.dom.minidom.parseString(svg_fig["bytes"]).documentElement
            check("the payload is a parseable SVG document", doc_el.tagName, "svg")
            # __abcMakeResponsive leaves width="100%" and applyMermaidScale writes a
            # style max-width, neither of which sizes a standalone file.
            check("...with a numeric width/height",
                  [float(doc_el.getAttribute("width")) > 0,
                   float(doc_el.getAttribute("height")) > 0], [True, True])
            kids = [n for n in doc_el.childNodes if n.nodeType == n.ELEMENT_NODE]
            backdrop = next((n for n in kids if n.tagName == "rect"), None)
            check("...carrying a backdrop <rect>", backdrop is not None, True)
            # ⚠ The rect must cover the viewBox, not 0,0,100%,100%. mermaid's viewBox
            # starts at -8,-8, so a 0-origin rect would leave the figure's own margin
            # unpainted — the exact bug this geometry exists to prevent.
            vb = [float(x) for x in doc_el.getAttribute("viewBox").replace(",", " ").split()]
            check("...covering the whole viewBox, origin included",
                  [float(backdrop.getAttribute(a)) for a in ("x", "y", "width", "height")], vb)
            light_fill = backdrop.getAttribute("fill")
            check("...painted an opaque colour", bool(light_fill), True)

            # The saved figure follows the reader's theme, ink and paper alike.
            press(page, "m")
            page.wait_for_timeout(500)
            shoot.wait_for_render(page)
            right_click_center("#preview .mermaid svg")
            click_menu_item(2)
            page.wait_for_function("() => window.__sentIpc.filter("
                                   "m => m.startsWith('savefigure:')).length > 1", timeout=15000)
            dark_el = xml.dom.minidom.parseString(saved_figures()[1]["bytes"]).documentElement
            dark_rect = next(n for n in dark_el.childNodes
                             if n.nodeType == n.ELEMENT_NODE and n.tagName == "rect")
            check("a dark-mode save carries the dark backdrop",
                  dark_rect.getAttribute("fill") != light_fill, True)
            press(page, "m")        # restore: one context serves the whole run
            page.wait_for_timeout(500)

            # A canvas engine has no vector form, so it must offer PNG only.
            load("samples/kataskeve3d.md")
            right_click_center("#preview .kataskeve3d canvas")
            check("a canvas figure offers PNG only", menu_labels(), [want_png, want_cpng])
            click_menu_item(0)
            page.wait_for_function("() => window.__sentIpc.some("
                                   "m => m.startsWith('savefigure:'))", timeout=15000)
            png_fig = saved_figures()[0]
            check("...saved as .png", png_fig["ext"], "png")
            check("...with real PNG bytes", png_fig["bytes"][:8], b"\x89PNG\r\n\x1a\n")

            # ---------- copy one figure (copyfigure:) ----------
            # The host writes the clipboard; the payload is all the webview owns.
            # PNG travels with a CF_DIB the webview decoded, since the host has no
            # PNG decoder — assert its header agrees with the PNG it came from.
            right_click_center("#preview .kataskeve3d canvas")
            click_menu_item(1)
            page.wait_for_function("() => window.__sentIpc.some("
                                   "m => m.startsWith('copyfigure:'))", timeout=15000)
            cp = copied_figures()[0]
            check("Copy as PNG posts the same PNG bytes as the save",
                  [cp["ext"], cp["bytes"] == png_fig["bytes"]], ["png", True])
            dib = cp["dib_bytes"]
            png_w, png_h = struct.unpack(">II", cp["bytes"][16:24])
            dib_hdr = struct.unpack("<IiiHHI", dib[:20])
            check("...plus a 24 bpp bottom-up CF_DIB of the same size",
                  dib_hdr, (40, png_w, png_h, 1, 24, 0))
            check("...whose pixel rows are padded to 4 bytes",
                  len(dib), 40 + ((png_w * 3 + 3) & ~3) * png_h)
            press(page, "Escape")
            load(args.doc)
            right_click_center("#preview .mermaid svg")
            click_menu_item(4)
            page.wait_for_function("() => window.__sentIpc.some("
                                   "m => m.startsWith('copyfigure:'))", timeout=15000)
            cp_svg = copied_figures()[-1]
            check("Copy as SVG posts a standalone SVG and no DIB",
                  [cp_svg["ext"], "dib" in cp_svg,
                   xml.dom.minidom.parseString(cp_svg["bytes"]).documentElement.tagName],
                  ["svg", False, "svg"])
            # ⚠ Office drops <foreignObject>, which is where mermaid's labels live:
            # the copy must carry them as <text>, and every word must survive.
            # The SAVE keeps the exact HTML labels (browsers render them).
            cp_doc = xml.dom.minidom.parseString(cp_svg["bytes"])
            # Whitespace-free comparison: a wrapped label becomes several <text>.
            live_text = page.evaluate(
                "() => [...document.querySelector('#preview .mermaid svg')"
                ".querySelectorAll('foreignObject')].map(f => f.textContent).join('')"
                ".replace(/\\s+/g, '')")
            copied_text = "".join(n.firstChild.data for n in cp_doc.getElementsByTagName("text")
                                  if n.firstChild).replace(" ", "")
            check("...with mermaid's HTML labels flattened to <text>",
                  [len(cp_doc.getElementsByTagName("foreignObject")),
                   copied_text, len(live_text) > 0],
                  [0, live_text, True])
            check("...while the save keeps the HTML labels",
                  b"<foreignObject" in svg_fig["bytes"], True)
            for ok, key in [(True, "toast.figureCopied"), (False, "toast.figureCopyFail")]:
                page.evaluate("(ok) => window.__figureCopyDone(ok)", ok)
                check("__figureCopyDone(%s) toasts %s" % (ok, key),
                      page.evaluate("() => document.getElementById('toast').textContent"),
                      i18n_ja(key)[0])

            # ⚠ Regression net for the merged menu. feynmark draws KaTeX inside a
            # <foreignObject>, so a click there matches .katex AND .feynman-block —
            # two separate __createContextMenu() instances would both open.
            load("samples/feynman.md")
            right_click_center("#preview .feynmark-equation svg")
            check("math inside a figure offers every item, from ONE menu",
                  menu_labels(), i18n_ja("menu.copyMathML", "menu.copyLatex",
                                         "menu.saveSvg", "menu.savePng",
                                         "menu.copySvg", "menu.copyPng"))
            check("...and only one menu is open", page.evaluate(
                "() => [...document.querySelectorAll('.app-context-menu')]"
                ".filter(m => m.style.display !== 'none').length"), 1)
            press(page, "Escape")

            # A table is not a figure: no <svg>, no <canvas>, so no save items — the
            # rule that also keeps error boxes and a still-compiling tikz placeholder
            # out. What opens is the plain empty-area menu, and since this document
            # has no figures at all, its save-all item is greyed out too.
            load("samples/csv-tsv.md")
            right_click_center("#preview .csv-table td")
            check("right-click on a csv table offers no per-figure save",
                  menu_labels(),
                  i18n_ja("menu.saveAllFigures", "menu.historyBack", "menu.historyForward"))
            check("...and save-all is disabled in a figureless document",
                  page.evaluate("() => document.querySelector("
                                "'.app-context-menu .app-menu-item').classList"
                                ".contains('disabled')"), True)
            press(page, "Escape")

            # ---------- save EVERY figure (savefigures:) ----------
            # One folder dialog, N files. The harness IPC only logs, so the payload
            # is the whole observable — and the only place the per-kind numbering of
            # the batch can be compared against the single save's.
            load(args.doc)
            right_click_center("#preview p:not(:has(.katex))")
            click_menu_item(0)
            page.wait_for_function("() => window.__sentIpc.some("
                                   "m => m.startsWith('savefigures:'))", timeout=30000)
            batch = saved_figure_batches()[0]
            want_n = page.evaluate("() => document.querySelectorAll(__FIGURE_SEL).length")
            check("one savefigures: carries every figure", len(batch["items"]), want_n)
            check("...with nothing reported as failed", batch["failed"], 0)
            names = [it["name"] for it in batch["items"]]
            check("...named in document order, numbered per kind",
                  [n for n in names if "mermaid" in n],
                  ["sample-mermaid%d.svg" % i for i in range(1, 1 + len(
                      [n for n in names if "mermaid" in n]))])
            # ⚠ byte-identical to the name the single save produced above. Two
            # numbering schemes would disagree the moment a reader used both.
            check("...and the first name matches the single save exactly",
                  names[0], svg_fig["suggestedName"])
            first = xml.dom.minidom.parseString(batch["items"][0]["bytes"]).documentElement
            check("every batched .svg is a standalone document", first.tagName, "svg")
            check("...carrying a backdrop <rect>",
                  any(n.nodeType == n.ELEMENT_NODE and n.tagName == "rect"
                      for n in first.childNodes), True)

            # Format policy: a canvas engine is saved as PNG rather than skipped.
            load("samples/kataskeve3d.md")
            right_click_center("#preview p:not(:has(.katex))")
            click_menu_item(0)
            page.wait_for_function("() => window.__sentIpc.some("
                                   "m => m.startsWith('savefigures:'))", timeout=30000)
            canvas_batch = saved_figure_batches()[0]
            check("a canvas-only document batches as PNG",
                  sorted({it["ext"] for it in canvas_batch["items"]}), ["png"])
            check("...with real PNG bytes",
                  [it["bytes"][:8] for it in canvas_batch["items"]],
                  [b"\x89PNG\r\n\x1a\n"] * len(canvas_batch["items"]))

            # ⚠ Figures inside a display:none Marp slide. The batch is the only path
            # that reaches them (a hidden figure cannot be right-clicked), and a
            # measured box is 0x0 there — viewBox / the canvas bitmap / Plotly's own
            # _fullLayout are what keep the bytes alive.
            load(args.marp_doc)
            right_click_center("#preview p:not(:has(.katex))")
            click_menu_item(0)
            page.wait_for_function("() => window.__sentIpc.some("
                                   "m => m.startsWith('savefigures:'))", timeout=30000)
            scroll_batch = saved_figure_batches()[0]
            # Into deck mode regardless of where the persisted cycle starts.
            for _ in range(3):
                if page.evaluate("() => document.body.classList.contains('deck-mode')"):
                    break
                press(page, "p")
                page.wait_for_timeout(400)
            check("deck mode hides all but the current slide",
                  page.evaluate("() => document.body.classList.contains('deck-mode')"), True)
            right_click_center("#preview-container")
            click_menu_item(0)
            page.wait_for_function("() => window.__sentIpc.filter("
                                   "m => m.startsWith('savefigures:')).length > 1", timeout=30000)
            deck_batch = saved_figure_batches()[1]
            check("a hidden slide's figures are batched all the same",
                  [it["name"] for it in deck_batch["items"]],
                  [it["name"] for it in scroll_batch["items"]])
            check("...with non-empty bytes for every one",
                  all(len(it["bytes"]) > 0 for it in deck_batch["items"]), True)
            # Back to scroll — one context serves the whole run.
            for _ in range(3):
                if page.evaluate("() => !document.body.classList.contains('deck-mode')"
                                 " && !document.body.classList.contains('list-mode')"):
                    break
                press(page, "p")
                page.wait_for_timeout(400)

            # The result toast. Asserts the wiring, not the wording (CLAUDE.md #26).
            load(args.doc)
            for saved, failed, key in [(3, 0, "toast.figuresSaved"),
                                       (2, 1, "toast.figuresSavedPartial"),
                                       (0, 4, "toast.figuresSaveFail")]:
                page.evaluate("([s, f]) => window.__figuresSaveDone(s, f)", [saved, failed])
                want = page.evaluate(
                    "([k, s, f]) => window.__I18N[k].ja.replace('{count}', s)"
                    ".replace('{failed}', f)", [key, saved, failed])
                check("__figuresSaveDone(%d, %d) toasts %s" % (saved, failed, key),
                      page.evaluate("() => document.getElementById('toast').textContent"), want)

            # ---------- the menu's back / forward (history.state.idx) ----------
            # These replace the WebView2 items the empty-area menu displaced, so
            # "greyed out at the ends of the chain" is the whole contract.
            def history_disabled():
                right_click_center("#preview p:not(:has(.katex))")
                out = page.evaluate("() => [...document.querySelectorAll("
                                    "'.app-context-menu .app-menu-item')].slice(1)"
                                    ".map(i => i.classList.contains('disabled'))")
                press(page, "Escape")
                return out

            load(args.doc)
            check("one entry: neither back nor forward", history_disabled(), [True, True])
            load_in_page("samples/csv-tsv.md")
            check("after a second document: back only", history_disabled(), [False, True])
            right_click_center("#preview p:not(:has(.katex))")
            click_menu_item(1)                      # 戻る
            page.wait_for_function("() => window.__sentIpc.some("
                                   "m => m.startsWith('openmd:'))", timeout=15000)
            back_to = page.evaluate("() => window.__sentIpc.filter("
                                    "m => m.startsWith('openmd:')).pop().slice('openmd:'.length)")
            check("戻る routes the FIRST document back to the host",
                  back_to.replace("\\", "/").endswith(args.doc), True)
            # The host would answer with a load; the harness has no host, so replay
            # it. The index already moved on popstate, so the ends have swapped.
            load_in_page(args.doc)
            check("...leaving forward offered and back exhausted",
                  history_disabled(), [True, False])

            # ---------- diagram memoization (__diagCacheHit / __diagSource) ----------
            # The DOM digest only proves the FIRST render. These caches are keyed by
            # (theme-salt + source), so a dark→light round trip must miss on the dark
            # key and then HIT the original light key, landing back on identical DOM.
            # NOTE .kataskeve3d is deliberately absent from this loop: it rasterizes
            # to a <canvas>, whose innerHTML is byte-identical in both themes no
            # matter what the pixels do, so every assertion here would pass
            # vacuously. Its memoization lives in the library and is checked below
            # by comparing actual pixels.
            for doc, sel in [("samples/sample.md", ".mermaid"),
                             ("samples/abcjs.md", ".abc-notation"),
                             ("samples/markwhen.md", ".markwhen-timeline"),
                             ("samples/kataskeve.md", ".kataskeve")]:
                load(doc)
                snap = ("(s) => [...document.querySelectorAll(s)]"
                        ".map(e => e.innerHTML).join('\\u0000')")
                before = page.evaluate(snap, sel)
                check("%s renders content" % sel, len(before) > 100, True)
                press(page, "m")          # -> dark: fresh key, cache miss
                page.wait_for_timeout(500)
                shoot.wait_for_render(page)
                dark = page.evaluate(snap, sel)
                press(page, "m")          # -> light: must HIT the original key
                page.wait_for_timeout(500)
                shoot.wait_for_render(page)
                after = page.evaluate(snap, sel)
                check("%s is byte-identical after a dark/light round trip" % sel,
                      after, before)
                if sel == ".abc-notation":
                    # abc's key is deliberately un-salted (its SVG is recoloured by
                    # CSS only), so the dark render must be the SAME cached bytes.
                    check("abc cache is theme-independent", dark, before)
                elif sel == ".mermaid":
                    # mermaid re-renders per theme, so dark must actually differ.
                    check("mermaid cache is theme-salted", dark != before, True)
                elif sel == ".kataskeve":
                    # Only the grid and axis colours are baked, so this assertion
                    # holds ONLY because samples/kataskeve.md's FIRST block declares
                    # grid: on / axes: on. A grid-less diagram is byte-identical in
                    # both themes and this would fail for a reason that is not a bug.
                    check("kataskeve cache is theme-salted", dark != before, True)

            # kataskeve3d: the app holds no cache for it (see renderKataskeve3dBlocks),
            # so the only observable is pixels. This is what would catch someone
            # "simplifying" the 3D path onto __diagCacheHit, which would blank every
            # block from the second render on.
            load("samples/kataskeve3d.md")
            snap3 = ("() => [...document.querySelectorAll('.kataskeve3d canvas')]"
                     ".map(c => c.toDataURL('image/png')).join('\\u0000')")
            before = page.evaluate(snap3)
            check("kataskeve3d renders pixels", len(before) > 1000, True)
            press(page, "m")
            page.wait_for_timeout(500)
            shoot.wait_for_render(page)
            dark = page.evaluate(snap3)
            check("kataskeve3d ink follows the theme", dark != before, True)
            press(page, "m")
            page.wait_for_timeout(500)
            shoot.wait_for_render(page)
            check("kataskeve3d is pixel-identical after a dark/light round trip",
                  page.evaluate(snap3), before)

            # ---------- model3d ----------
            # Like kataskeve3d the app holds no innerHTML cache for it, so pixels
            # are the only observable. Unlike kataskeve3d it drives WebGL through a
            # single shared renderer that lives OUTSIDE #preview, so this block also
            # carries the leak assertions — the ones that catch the failure mode a
            # DOM digest can never see: "the app freezes after a few minutes of
            # editing" because every render leaked a context or a shader program.
            load("samples/model3d.md")
            if not page.evaluate("() => !!(window.Model3D && window.Model3D.available())"):
                # A headless browser with no WebGL2 renders every block as an error
                # box, which _FIGURES_READY_JS accepts as settled. That is a real
                # environment, not a failure, so assert the graceful path instead of
                # the pixels and say so loudly.
                print("SKIP model3d pixel checks: this browser has no WebGL2")
                check("model3d degrades to an error box without WebGL2",
                      page.evaluate("() => document.querySelectorAll("
                                    "'.model3d .model3d-error').length > 0"), True)
            else:
                snapM = ("() => [...document.querySelectorAll('.model3d canvas')]"
                         ".map(c => c.toDataURL('image/png')).join('\\u0000')")
                before = page.evaluate(snapM)
                check("model3d renders pixels", len(before) > 1000, True)

                # The backing store is 2x the logical size (see __MODEL3D_SS): that
                # is what makes --png-scale 2 rasterize 1:1 instead of resampling,
                # and what obliges the HTML export to pin the <img> width. If
                # somebody "simplifies" it to 1x, this is the check that notices.
                check("model3d canvas backing store is 2x its logical width",
                      page.evaluate("""() => {
                          const el = document.querySelector('.model3d');
                          const cv = el && el.querySelector('canvas');
                          if (!cv) return null;
                          return cv.width === Number(el.getAttribute('data-model3d-w')) * 2
                              && cv.height === Number(el.getAttribute('data-model3d-h')) * 2;
                      }"""), True)

                press(page, "m")          # -> dark
                page.wait_for_timeout(500)
                shoot.wait_for_render(page)
                dark = page.evaluate(snapM)
                # The default mesh / edge / grid colours are theme-derived, so the
                # rendered bitmap cache MUST be theme-salted or the M key would
                # leave the light-mode pixels on screen.
                check("model3d bitmap cache is theme-salted", dark != before, True)
                press(page, "m")          # -> light: must hit the original key
                page.wait_for_timeout(500)
                shoot.wait_for_render(page)
                check("model3d is pixel-identical after a dark/light round trip",
                      page.evaluate(snapM), before)

                # Sustained-edit soak. Each toggle is a full renderMarkdown, i.e. a
                # complete #preview innerHTML rebuild plus an unmountAll/mount cycle
                # for every block — the same shape as a live-edit keystroke.
                stats0 = page.evaluate("() => window.Model3D._debug.stats()")
                for _ in range(6):
                    press(page, "m")
                    page.wait_for_timeout(120)
                    shoot.wait_for_render(page)
                stats1 = page.evaluate("() => window.Model3D._debug.stats()")
                check("model3d holds exactly one WebGL context after 6 rebuilds",
                      stats1.get("contexts"), 1)
                # The real leak: a material created per render would add a
                # WebGLPrograms entry each time, since a program is only released
                # when its material is disposed. Flat, not monotonic.
                check("model3d compiles no new shader programs across rebuilds",
                      stats1.get("programs") <= stats0.get("programs"), True)
                check("model3d bitmap cache stays within its cap",
                      stats1.get("bitmaps") <= 12, True)
                check("model3d model cache stays within its cap",
                      stats1.get("models") <= 8, True)
                check("model3d leaves no pending render handle",
                      [stats1.get("pendingRaf"), stats1.get("pendingTimeout")],
                      [False, False])
                # unmountAll() must leave nothing registered, or the next render
                # would double-render every block.
                page.evaluate("() => window.Model3D.unmountAll()")
                check("model3d unmountAll empties the registry",
                      page.evaluate("() => window.Model3D._debug.stats().blocks"), 0)
                check("model3d unmountAll is idempotent",
                      page.evaluate("() => { window.Model3D.unmountAll();"
                                    " return window.Model3D._debug.stats().blocks; }"), 0)

            # Every error path in samples/model3d.md must land as an in-place error
            # box and leave the surrounding document alone.
            load("samples/model3d.md")
            check("model3d error blocks render in place",
                  page.evaluate("() => document.querySelectorAll('.model3d-error').length"), 3)
            check("model3d error text is localized through err.prefix",
                  page.evaluate("() => [...document.querySelectorAll('.model3d-error')]"
                                ".every(e => e.textContent.indexOf('Model3D') === 0)"), True)

            errors = page.evaluate("() => (window.__kcErrors || [])")
            check("no uncaught page errors recorded", errors, [])

            ctx.close()
            browser.close()
    finally:
        httpd.shutdown()
        httpd.server_close()

    if failures:
        print()
        for f in failures:
            print(f)
        print("\n%d check(s) FAILED" % len(failures))
        sys.exit(1)
    print("\nall keyboard checks passed")


if __name__ == "__main__":
    main()
