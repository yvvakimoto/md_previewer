"""End-to-end check of the Mermaid figure menu's 「レイアウト」 submenu, and of ELK
being the default layout engine.

The pure front-matter rewrite has its own unit test (mermaid-layout.test.cjs); this one
owns everything between the right-click and the `savefile:` payload: that the row is
offered exactly where the shared fence commit can succeed (top-level block, normal
pipeline, an open file), the tick on the current choice, the submenu panel opening
inside the window, the locate/cross-check, the pending guard, the refusal toast, and
that the payload changes only the block's front matter. It also proves the default is
really ELK: the same graph laid out by the default config and by `layout: dagre` must
come out different.

No Rust host, so a commit never comes back as a re-render: the block stays
`.mmd-pending`, the in-flight window that guard exists for. The UI language is pinned
to English (CLAUDE.md #26) and labels are read out of window.__I18N.
"""
import json, os, sys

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

PORT = 8798
BASE = os.path.join(REPO, "samples", "sample.md")
URL = "http://127.0.0.1:%d/index.html?file=%s" % (PORT, BASE.replace("\\", "/"))

TAP = """() => {
  window.__sentIpc = [];
  const prev = window.__ipcOrig || (window.ipc && window.ipc.postMessage);
  window.__ipcOrig = prev;
  window.ipc = window.ipc || {};
  window.ipc.postMessage = (m) => { window.__sentIpc.push(m); if (prev) try { prev(m); } catch (e) {} };
}"""

failures = []
def check(name, got, want):
    if got != want:
        failures.append(name)
        print("FAIL %s\n       got  %r\n       want %r" % (name, got, want))
    else:
        print("ok   %s" % name)

SETTLED = """() => {
  const els = [...document.querySelectorAll('#preview .mermaid')];
  return els.length > 0 && els.every(e => e.querySelector('svg, .mermaid-error'));
}"""

def load_doc(pg, raw, path="C:/tmp/mmd.md"):
    pg.evaluate(TAP)
    pg.evaluate("""(a) => window.loadFileFromRust({ filename: 'mmd.md', filepath: a.path,
        content: a.raw.replace(/\\r\\n/g, '\\n'), raw: a.raw })""", {"raw": raw, "path": path})
    pg.wait_for_function(SETTLED, timeout=20000)
    pg.wait_for_timeout(300)
    pg.evaluate(TAP)

def saves(pg):
    return [json.loads(m[len("savefile:"):])["content"].replace("\r\n", "\n")
            for m in pg.evaluate("() => window.__sentIpc.filter(m => m.indexOf('savefile:') === 0)")]

def toast(pg):
    return pg.evaluate("() => document.getElementById('toast').textContent")

def right_click(pg, idx, at_right=False):
    r = pg.evaluate("""(a) => {
      const el = document.querySelectorAll('#preview .mermaid')[a.i];
      el.scrollIntoView({ block: 'center' });
      const r = el.querySelector('svg').getBoundingClientRect();
      return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
    }""", {"i": idx})
    x = 1270 if at_right else r["x"]
    if at_right:
        # Right-click the figure, but report the event at the window's right edge.
        pg.evaluate("""(a) => {
          const el = document.querySelectorAll('#preview .mermaid')[a.i].querySelector('svg');
          el.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true,
            clientX: a.x, clientY: a.y, button: 2 }));
        }""", {"i": idx, "x": x, "y": r["y"]})
    else:
        pg.mouse.click(r["x"], r["y"], button="right")
    pg.wait_for_timeout(150)

MENU = """() => {
  const m = [...document.querySelectorAll('.app-context-menu')].find(m => m.style.display !== 'none');
  if (!m) return null;
  const top = [...m.querySelectorAll(':scope > .app-menu-item')].map(i => i.textContent);
  const sub = m.querySelector(':scope > .app-menu-sub');
  return { top, sub: sub ? [...sub.querySelectorAll('.app-menu-item')].map(i =>
             (i.classList.contains('checked') ? '* ' : '  ') + i.textContent) : null };
}"""

def open_layout(pg):
    """Hover the Layout row; return the panel's geometry."""
    lab = I18N["menu.mmdLayout"]
    box = pg.evaluate("""(lab) => {
      const m = [...document.querySelectorAll('.app-context-menu')].find(m => m.style.display !== 'none');
      const row = [...m.querySelectorAll(':scope > .app-menu-item')].find(i => i.textContent === lab);
      const r = row.getBoundingClientRect();
      return { x: r.left + 10, y: r.top + r.height / 2 };
    }""", lab)
    pg.mouse.move(box["x"], box["y"])
    pg.wait_for_timeout(80)
    return pg.evaluate("""() => {
      const s = document.querySelector('.app-context-menu .app-menu-sub.open');
      if (!s) return null;
      const r = s.getBoundingClientRect();
      return { open: true, flip: s.classList.contains('flip'), inside: r.left >= 0 && r.right <= innerWidth };
    }""")

def pick(pg, label):
    pg.evaluate("""(lab) => [...document.querySelectorAll('.app-context-menu .app-menu-sub.open .app-menu-item')]
        .find(i => i.textContent === lab).click()""", label)
    pg.wait_for_timeout(150)

BODY = "graph TD\n  A[開始] --> B{判定}\n  B -->|はい| C[処理1]\n  B -->|いいえ| D[処理2]\n  C --> E[終了]\n  D --> E\n  A --> E"
DOC = ("# t\n\n```mermaid\n" + BODY + "\n```\n\n"
       "```mermaid\n---\ntitle: 比較用\nconfig:\n  layout: dagre\n---\n" + BODY + "\n```\n\n"
       "> ```mermaid\n> graph LR\n>   Q --> R\n> ```\n\n"
       "```mermaid\n%%{init: {\"layout\": \"dagre\"}}%%\ngraph LR\n  P --> S\n```\n")

httpd = shoot.start_harness(PORT, REPO, os.path.join(REPO, "assets"))
try:
    with sync_playwright() as p:
        b = p.chromium.launch(channel="msedge", headless=True)
        pg = b.new_page(viewport={"width": 1280, "height": 900}, locale="en-US")
        pg.add_init_script(shoot.ui_lang_init_script("en"))
        errors = []
        pg.on("pageerror", lambda e: errors.append(str(e)))
        pg.goto(URL)
        pg.wait_for_function(SETTLED, timeout=30000)
        I18N = pg.evaluate("() => { const o = {}; for (const k in window.__I18N) "
                           "if (k.startsWith('menu.mmd') || k.startsWith('mmd.') || k === 'menu.openInspector') "
                           "o[k] = window.__I18N[k].en; return o; }")
        L_DEF = I18N["menu.mmdLayoutDefault"]
        L_DAG = I18N["menu.mmdLayoutDagre"]
        L_ELK = lambda s: I18N["menu.mmdLayoutElk"].replace("{s}", s)
        ALL = [L_DEF] + [L_ELK(s) for s in ["BRANDES_KOEPF", "NETWORK_SIMPLEX", "LINEAR_SEGMENTS", "SIMPLE"]] + [L_DAG]

        # ================= ELK is the default =================
        load_doc(pg, DOC)
        check("default config asks for ELK", pg.evaluate("() => mermaidBaseConfig().layout"), "elk")
        geo = pg.evaluate("""() => [...document.querySelectorAll('#preview .mermaid')].slice(0, 2).map(e =>
            [...e.querySelectorAll('g.node')].map(n => n.getAttribute('transform')).join('|'))""")
        check("same graph: default (ELK) and dagre lay out differently", geo[0] != geo[1] and bool(geo[0]), True)
        # The strategy key must reach ELK, not just the source.
        load_doc(pg, "```mermaid\n" + BODY + "\n```\n\n```mermaid\n---\nconfig:\n  elk:\n"
                     "    nodePlacementStrategy: SIMPLE\n---\n" + BODY + "\n```\n")
        geo = pg.evaluate("""() => [...document.querySelectorAll('#preview .mermaid')].map(e =>
            [...e.querySelectorAll('g.node')].map(n => n.getAttribute('transform')).join('|'))""")
        check("ELK placement strategy changes the layout", geo[0] != geo[1] and bool(geo[1]), True)
        load_doc(pg, DOC)

        # ================= menu: offered + ticked =================
        right_click(pg, 0)
        m = pg.evaluate(MENU)
        check("Layout row right after Open in inspector", m["top"][:2], [I18N["menu.openInspector"], I18N["menu.mmdLayout"]])
        check("top-level rows carry no submenu text", I18N["menu.mmdLayout"] in m["top"], True)
        geom = open_layout(pg)
        check("submenu opens", geom and geom["open"], True)
        check("plain block: ELK (default) ticked", pg.evaluate(MENU)["sub"], ["* " + ALL[0]] + ["  " + l for l in ALL[1:]])

        # ================= pick dagre on the plain block =================
        pick(pg, L_DAG)
        s = saves(pg)
        check("dagre: one savefile:", len(s), 1)
        if s:
            want = DOC.replace("# t\n\n```mermaid\n" + BODY,
                               "# t\n\n```mermaid\n---\nconfig:\n  layout: dagre\n---\n" + BODY, 1)
            check("dagre: front matter inserted, nothing else touched", s[0], want)
        check("pending after commit", pg.evaluate("() => document.querySelectorAll('#preview .mermaid')[0].classList.contains('mmd-pending')"), True)
        right_click(pg, 0); open_layout(pg); pick(pg, L_DEF)
        check("pending: second pick refused", [len(saves(pg)), toast(pg)], [1, I18N["mmd.layout.errPending"]])

        # ================= dagre block → ELK strategy / default =================
        load_doc(pg, DOC)
        right_click(pg, 1); open_layout(pg)
        check("dagre block: dagre ticked", [l for l in pg.evaluate(MENU)["sub"] if l.startswith("*")], ["* " + L_DAG])
        pick(pg, L_ELK("NETWORK_SIMPLEX"))
        s = saves(pg)
        if len(s) == 1:
            check("strategy: layout replaced in place, elk block added, title kept",
                  "---\ntitle: 比較用\nconfig:\n  layout: elk\n  elk:\n    nodePlacementStrategy: NETWORK_SIMPLEX\n---\n" + BODY in s[0], True)
        else:
            check("strategy: one savefile:", len(s), 1)
        load_doc(pg, DOC)
        right_click(pg, 1); open_layout(pg); pick(pg, L_DEF)
        s = saves(pg)
        if len(s) == 1:
            check("default: config removed, title kept",
                  "```mermaid\n---\ntitle: 比較用\n---\n" + BODY + "\n```" in s[0], True)
        else:
            check("default: one savefile:", len(s), 1)

        # ================= refusals and gating =================
        load_doc(pg, DOC)
        right_click(pg, 2)
        m = pg.evaluate(MENU)
        check("nested block: inspector yes, Layout no",
              [I18N["menu.openInspector"] in m["top"], I18N["menu.mmdLayout"] in m["top"]], [True, False])
        pg.keyboard.press("Escape")
        right_click(pg, 3); open_layout(pg)
        check("init-directive block: nothing ticked", [l for l in pg.evaluate(MENU)["sub"] if l.startswith("*")], [])
        pick(pg, L_DAG)
        check("init-directive block: refused with a toast", [len(saves(pg)), toast(pg)], [0, I18N["mmd.layout.errUnsupported"]])

        # Submenu near the right edge flips left and stays inside the window.
        load_doc(pg, DOC)
        right_click(pg, 0, at_right=True)
        geom = open_layout(pg)
        check("submenu at the right edge flips inside the window", [geom["flip"], geom["inside"]], [True, True])
        pg.keyboard.press("Escape")

        # Marp: no Layout row.
        load_doc(pg, "---\nmarp: true\n---\n\n```mermaid\ngraph LR\n  A --> B\n```\n")
        pg.wait_for_timeout(500)
        has = pg.evaluate("() => document.querySelectorAll('#preview .mermaid svg').length > 0")
        if has:
            right_click(pg, 0)
            m = pg.evaluate(MENU)
            check("Marp: no Layout row", I18N["menu.mmdLayout"] in (m["top"] if m else []), False)
        else:
            check("Marp: mermaid rendered", has, True)

        check("no uncaught page errors", errors, [])
        b.close()
finally:
    httpd.shutdown()

print()
print("%d FAILURES: %s" % (len(failures), ", ".join(failures)) if failures else "ALL PASS")
sys.exit(1 if failures else 0)
