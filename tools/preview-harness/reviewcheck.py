"""End-to-end check of review comments and the document health check (preview-review.md).

Drives the real assets/index.html in the build-free harness against a COPY of
samples/review.md + its sidecar in a temp folder (the sidecar-changed case rewrites
the YAML on disk, and the repo's copy must never be touched).

What is asserted, and why only an end-to-end run can see it:
  * the sidecar is fetched through /userfile/ and each comment is painted as a CSS
    Custom Highlight range -- open / resolved / orphaned land in the right buckets;
  * selection -> right-click -> 「コメントを追加…」 -> dialog -> save posts ONE
    `savesidecar:` whose YAML keeps every earlier comment and anchors the new one by
    line + quote + context (and the menu still offers Copy, which taking over the
    native menu would otherwise remove);
  * after the source moves (lines inserted above) the comments are re-located, and
    after the quoted text is rewritten that comment becomes an orphan;
  * resolve and the two-step delete each post exactly one write;
  * `__reviewOnSidecarChanged` (what the host calls when an agent rewrites the file)
    reloads the list from disk;
  * the HTML export carries no review panel, and #preview's DOM is unchanged by
    comments (they are paint only);
  * the health check reports a broken image, a broken .md link, a broken in-page
    anchor, an undefined footnote and a failed mermaid figure, and the headless
    `--check` entry point posts them as `checkcli:` JSON.
"""
import json, os, shutil, sys, tempfile

for _stream in (sys.stdout, sys.stderr):
    try:
        _stream.reconfigure(encoding="utf-8", errors="replace")
    except Exception:  # noqa: BLE001
        pass

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(SCRIPT_DIR, "..", ".."))
sys.path.insert(0, SCRIPT_DIR)
import shoot  # noqa: E402
from playwright.sync_api import sync_playwright  # noqa: E402
import yaml  # noqa: E402  (PyYAML: parse the payload the page wrote)

PORT = 8797
TMP = tempfile.mkdtemp(prefix="mdp-reviewcheck-")
DOC = os.path.join(TMP, "review.md")
SIDE = os.path.join(TMP, "review.review.yaml")
shutil.copyfile(os.path.join(REPO, "samples", "review.md"), DOC)
shutil.copyfile(os.path.join(REPO, "samples", "review.review.yaml"), SIDE)
with open(DOC, encoding="utf-8") as fh:
    SRC = fh.read()

HEALTH = os.path.join(TMP, "health.md")
with open(HEALTH, "w", encoding="utf-8") as fh:
    fh.write("\n".join([
        "# Health",
        "",
        "![missing picture](no-such-image.png)",
        "",
        "[a missing file](no-such-doc.md) and [an existing one](review.md)",
        "",
        "[a broken anchor](#no-such-heading) and [a good one](#health)",
        "",
        "Undefined note here[^nope].",
        "",
        "```mermaid",
        "graph TD",
        "  A -->",
        "```",
        "",
    ]))


def url(path):
    return "http://127.0.0.1:%d/index.html?file=%s" % (PORT, path.replace("\\", "/"))


TAP = """() => {
  window.__sentIpc = [];
  const prev = window.__ipcOrig || (window.ipc && window.ipc.postMessage);
  window.__ipcOrig = prev;
  window.ipc = window.ipc || {};
  window.ipc.postMessage = (m) => { window.__sentIpc.push(m); if (prev) try { prev(m); } catch (e) {} };
}"""

STATE = """() => ({
  open: CSS.highlights.get('review-open').size,
  resolved: CSS.highlights.get('review-resolved').size,
  located: __review.ranges.size,
  total: __review.comments.length,
  error: __review.error,
})"""

failures = []


def check(name, got, want):
    if got != want:
        failures.append(name)
        print("FAIL %s\n       got  %r\n       want %r" % (name, got, want))
    else:
        print("ok   %s" % name)


def sent(pg, prefix):
    return pg.evaluate("(p) => window.__sentIpc.filter(m => m.indexOf(p) === 0)", prefix)


def sidecar_of(msg):
    return yaml.safe_load(json.loads(msg[len("savesidecar:"):])["content"])


def fresh(pg, path=DOC):
    pg.goto(url(path))
    pg.wait_for_selector("#preview h1", timeout=20000)
    pg.wait_for_function("() => __review.forPath === currentFilePath", timeout=10000)
    pg.wait_for_timeout(300)
    pg.evaluate(TAP)


SELECT_AND_MENU = """(needle) => {
  const w = document.createTreeWalker(document.getElementById('preview'), NodeFilter.SHOW_TEXT);
  for (let n = w.nextNode(); n; n = w.nextNode()) {
    const i = n.nodeValue.indexOf(needle);
    if (i < 0) continue;
    const r = document.createRange();
    r.setStart(n, i); r.setEnd(n, i + needle.length);
    const sel = window.getSelection(); sel.removeAllRanges(); sel.addRange(r);
    const rect = r.getBoundingClientRect();
    n.parentElement.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true,
      clientX: rect.left + 2, clientY: rect.top + 2, button: 2 }));
    return [...document.querySelectorAll('.app-context-menu .app-menu-item')]
      .filter(e => e.offsetParent !== null).map(e => e.textContent);
  }
  return null;
}"""

CLICK_MENU = """(label) => {
  const it = [...document.querySelectorAll('.app-context-menu .app-menu-item')]
    .find(e => e.offsetParent !== null && e.textContent === label);
  if (!it) return false;
  it.click();
  return true;
}"""

httpd = shoot.start_harness(PORT, REPO, os.path.join(REPO, "assets"))
try:
    with sync_playwright() as p:
        b = p.chromium.launch(channel="msedge", headless=True)
        pg = b.new_page(viewport={"width": 1280, "height": 900})
        pg.add_init_script(shoot.ui_lang_init_script("en"))
        errors = []
        pg.on("pageerror", lambda e: errors.append(str(e)))

        # ============ load + paint ============
        fresh(pg)
        st = pg.evaluate(STATE)
        check("sidecar loads all three comments", st["total"], 3)
        check("two comments locate, one is orphaned", st["located"], 2)
        check("one open highlight, one resolved", (st["open"], st["resolved"]), (1, 1))
        check("the open range covers the quote",
              pg.evaluate("() => [...CSS.highlights.get('review-open')][0].toString()"), "前年比 30% 増")
        check("comments never touch #preview's DOM",
              pg.evaluate("() => document.querySelectorAll('#preview mark, #preview [data-comment]').length"), 0)

        # ============ panel ============
        pg.keyboard.press("r")
        pg.wait_for_timeout(150)
        check("R opens the review panel", pg.evaluate("() => document.body.classList.contains('review-panel')"), True)
        check("panel lists open / orphan / resolved groups",
              pg.evaluate("() => [...document.querySelectorAll('#review-list .rv-group')].map(e => e.textContent)"),
              ["Open (1)", "Position lost (1)", "Resolved (1)"])
        check("comments tab counts open comments",
              pg.evaluate("() => document.getElementById('review-tab-comments').textContent"), "Comments 2")

        # ============ add via the context menu ============
        items = pg.evaluate(SELECT_AND_MENU, "新製品の投入")
        check("selection menu offers Copy and Add comment", items, ["Copy", "Add comment…"])
        check("Add comment opens the dialog", pg.evaluate(CLICK_MENU, "Add comment…"), True)
        check("dialog shows the quote",
              pg.evaluate("() => document.getElementById('review-modal-quote').textContent"), "新製品の投入")
        pg.fill("#review-modal-body", "投入時期も書く")
        pg.click("#review-modal-save")
        pg.wait_for_timeout(300)
        s = sent(pg, "savesidecar:")
        check("one savesidecar: per add", len(s), 1)
        if s:
            doc = sidecar_of(s[0])
            new = [c for c in doc["comments"] if c["body"] == "投入時期も書く"]
            check("earlier comments are kept", len(doc["comments"]), 4)
            check("new comment anchored by line + quote",
                  [(c["line"], c["quote"], c["status"], c["author"]) for c in new],
                  [(19, "新製品の投入", "open", "reviewer")])
            check("new comment carries context",
                  bool(new) and new[0]["prefix"].endswith("を見込む。") and new[0]["suffix"].startswith("と既存顧客"), True)
            check("source hash recorded", bool(new) and len(new[0].get("srcHash", "")) == 8, True)
        check("dialog closed after save", pg.evaluate("() => document.getElementById('review-modal').classList.contains('visible')"), False)
        check("new comment painted", pg.evaluate(STATE)["open"], 2)

        # ============ resolve + two-step delete ============
        fresh(pg)
        pg.evaluate("() => __reviewSetPanel(true)")
        pg.click(".rv-item.rv-open button[data-act=resolve]")
        pg.wait_for_timeout(200)
        s = sent(pg, "savesidecar:")
        check("resolve posts one write", len(s), 1)
        if s:
            check("resolve flips the status",
                  [c["status"] for c in sidecar_of(s[0])["comments"] if c["id"] == "c-20261207-100000"], ["resolved"])
        pg.evaluate(TAP)
        pg.click(".rv-item.rv-orphan button[data-act=delete]")
        check("first delete click only arms", len(sent(pg, "savesidecar:")), 0)
        pg.click(".rv-item.rv-orphan button[data-act=delete]")
        pg.wait_for_timeout(200)
        s = sent(pg, "savesidecar:")
        check("second delete click writes", len(s), 1)
        if s:
            check("orphan removed", [c["id"] for c in sidecar_of(s[0])["comments"]],
                  ["c-20261207-100000", "c-20261207-100500"])

        # ============ re-location after edits ============
        fresh(pg)
        moved = "# 追加の見出し\n\n追加の段落。\n\n" + SRC
        pg.evaluate("(t) => loadFileFromRust({ filename: 'review.md', filepath: currentFilePath, content: t, raw: t })", moved)
        pg.wait_for_timeout(500)
        check("comments follow text moved down 4 lines", pg.evaluate(STATE)["located"], 2)
        edited = SRC.replace("前年比 30% 増", "前年比 25% 増")
        pg.evaluate("(t) => loadFileFromRust({ filename: 'review.md', filepath: currentFilePath, content: t, raw: t })", edited)
        pg.wait_for_timeout(500)
        st = pg.evaluate(STATE)
        check("rewritten quote becomes an orphan", (st["located"], st["open"], st["resolved"]), (1, 0, 1))

        # ============ an agent rewrites the sidecar ============
        fresh(pg)
        with open(SIDE, encoding="utf-8") as fh:
            ydoc = yaml.safe_load(fh)
        for c in ydoc["comments"]:
            c["status"] = "resolved"
            c["reply"] = "対応しました"
        with open(SIDE, "w", encoding="utf-8") as fh:
            yaml.safe_dump(ydoc, fh, allow_unicode=True, sort_keys=False)
        pg.evaluate("() => window.__reviewOnSidecarChanged()")
        pg.wait_for_function("() => __review.comments.every(c => c.status === 'resolved')", timeout=5000)
        st = pg.evaluate(STATE)
        check("external rewrite reloads the list", (st["open"], st["resolved"]), (0, 2))
        check("reply shown in the panel",
              pg.evaluate("() => { __reviewSetPanel(true); return document.querySelectorAll('#review-list .rv-reply').length; }"), 3)

        # A broken sidecar must never be overwritten from the page.
        with open(SIDE, "w", encoding="utf-8") as fh:
            fh.write("comments: [unclosed\n")
        pg.evaluate("() => window.__reviewOnSidecarChanged()")
        pg.wait_for_function("() => !!__review.error", timeout=5000)
        pg.evaluate(TAP)
        pg.evaluate("() => __reviewSave()")
        check("an unreadable sidecar is never overwritten", len(sent(pg, "savesidecar:")), 0)

        # ============ export ============
        fresh(pg)
        pg.evaluate("() => __reviewSetPanel(true)")
        html = pg.evaluate("async () => (await buildExportArtifact()).html")
        check("HTML export carries no review panel", "review-panel" in html and 'id="review-panel"' in html, False)

        # ============ health check ============
        fresh(pg, HEALTH)
        pg.wait_for_timeout(1500)
        issues = pg.evaluate("async () => (await __healthCollect()).map(i => i.kind)")
        check("health check finds each kind",
              sorted(issues), sorted(["image", "link", "anchor", "footnote", "figure"]))
        pg.evaluate("() => window.__healthCheckHeadless()")
        pg.wait_for_function("() => window.__sentIpc.some(m => m.startsWith('checkcli:'))", timeout=10000)
        rep = json.loads(sent(pg, "checkcli:")[0][len("checkcli:"):])
        check("--check report shape", (rep["ok"], len(rep["issues"]), rep["counts"].get("link")), (False, 5, 1))

        fresh(pg)
        pg.wait_for_timeout(800)
        check("a clean document has no issues", pg.evaluate("async () => (await __healthCollect()).length"), 0)

        check("no page errors", errors, [])
        b.close()
finally:
    httpd.shutdown()
    shutil.rmtree(TMP, ignore_errors=True)

print()
print("FAILED: %d" % len(failures) if failures else "all review checks passed")
sys.exit(1 if failures else 0)
