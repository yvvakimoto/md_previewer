"""Check that the CJK soft-break join (applyCjkSoftBreakJoin) joins prose but never
reaches a figure fence's source, in BOTH pipelines.

The join is a synchronous DOM post-pass over #preview's text nodes. Mermaid is the
one engine whose fence source rides as the div's TEXT (every other engine keeps it in
a data-*-source attribute), and mermaid renders only after the pass has run -- so a
stateDiagram whose lines end and start with kanji once reached mermaid as
`[*] --> 待機待機 --> 実行中: 開始…` and failed to parse. Marp was NOT hit, only by
ordering: renderMarp() runs the join before it turns a mermaid <pre> into its .mermaid
div. The Marp case pins that, so reordering the passes cannot reintroduce the bug.

What this asserts, per pipeline: the fence renders an <svg> (no .mermaid-error), and
the source kept for the inspector (data-mermaid-source) still has its newlines. The
normal pipeline also asserts that prose in the same fixture is still joined, so the
fix cannot pass by switching the join off.

    python tools/preview-harness/softbreakcheck.py
"""
import os, sys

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

DOC = os.path.join(REPO, "samples", "softbreak.md")
PORT = 8797
URL = "http://127.0.0.1:%d/index.html?file=%s" % (PORT, DOC.replace("\\", "/"))

FENCE = ("stateDiagram-v2\n"
         "  [*] --> 待機\n"
         "  待機 --> 実行中: 開始\n"
         "  実行中 --> 待機: 停止\n")
MARP_DOC = ("---\nmarp: true\n---\n\n# 状態遷移\n\n```mermaid\n" + FENCE + "```\n")

MERMAID_STATE = """() => [...document.querySelectorAll('#preview .mermaid')].map(el => {
    let src = null;
    try { src = decodeURIComponent(el.getAttribute('data-mermaid-source') || ''); } catch (e) {}
    return {
        svg: !!el.querySelector('svg'),
        error: (el.querySelector('.mermaid-error') || {}).textContent || null,
        src,
    };
})"""

failures = []
def check(name, got, want):
    if got != want:
        failures.append(name)
        print("FAIL %s\n       got  %r\n       want %r" % (name, got, want))
    else:
        print("ok   %s" % name)

def assert_fence(pg, label):
    states = pg.evaluate(MERMAID_STATE)
    cjk = [s for s in states if s["src"] and "待機" in s["src"]]
    check(label + ": the CJK state diagram is present", len(cjk), 1)
    if not cjk:
        return
    s = cjk[0]
    check(label + ": renders without a mermaid error", s["error"], None)
    check(label + ": renders an svg", s["svg"], True)
    check(label + ": source keeps its newlines", s["src"].strip("\n"), FENCE.strip("\n"))

httpd = shoot.start_harness(PORT, REPO, os.path.join(REPO, "assets"))
try:
    with sync_playwright() as p:
        b = p.chromium.launch(channel="msedge", headless=True)
        pg = b.new_page(viewport={"width": 1280, "height": 900})
        errors = []
        pg.on("pageerror", lambda e: errors.append(str(e)))

        # ================= normal pipeline (marked) =================
        pg.goto(URL)
        shoot.wait_for_render(pg)
        assert_fence(pg, "normal")
        joined = pg.evaluate("() => document.getElementById('preview').textContent")
        check("normal: prose CJK soft breaks are still joined",
              "吾輩は猫である。名前はまだ無い。どこで生れたかとんと見当がつかぬ。" in joined, True)

        # ================= Marp pipeline (marp-core) =================
        pg.evaluate("""(raw) => window.loadFileFromRust({ filename: 'state.md',
            filepath: '', content: raw, raw: raw })""", MARP_DOC)
        pg.wait_for_function("() => document.body.classList.contains('marp')", timeout=20000)
        shoot.wait_for_render(pg)
        assert_fence(pg, "marp")

        check("no uncaught page errors", errors, [])
        b.close()
finally:
    httpd.shutdown()

print()
print("%d FAILURES: %s" % (len(failures), ", ".join(failures)) if failures else "ALL PASS")
sys.exit(1 if failures else 0)
