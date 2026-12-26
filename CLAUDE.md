# CLAUDE.md

Guidance for Claude Code (claude.ai/code) working in this repository.

**This file holds only what is true everywhere.** Per-area detail — the non-obvious
invariants that reading the code does *not* reveal — lives in one owning file under
`.claude/docs/`. User-facing documentation (what the app does, how to use it) lives in
`README.md`; never restate it here.

**Notation.** A rule marked ⚠ has a recorded failure behind it: the simpler-looking
alternative has already been tried and did not work. Do not "simplify" it without a new
measurement. `[m]` marks a number obtained by measuring real hardware — reproduce before
changing it.

---

## Read before you edit

**Before your first edit to a file in the left column, read the doc in the middle column.**
Not afterwards, and not "if something looks odd". Every one of these areas has already been
broken by an edit that looked locally correct. A grep hit and a nearby function are not a
substitute.

⚠ **STOP — these six have cost real breakage when edited unread:** `assets/index.html`,
`tools/build-editor/entry.js` + `assets/editor.css`, `assets/marp/*.css`, `src/main.rs`,
`tools/release-on-main.ps1`, `docs/index.html`.

| About to edit / debug | Read first | Answers, among others |
|---|---|---|
| `assets/index.html` — render loop, `__*` shared helpers, diagram caches, `data-line` | `.claude/docs/preview-core.md` | Why is my DOM node gone after a keystroke? Which helper already does this? Why did my diagram stop re-rendering? |
| `assets/index.html` — a ` ```lang ` fence; `assets/libs/<engine>` | `.claude/docs/preview-blocks.md` | How do I add an engine? Why must it go through `awaitLib`? Why is the SVG cached without a theme salt? Why does `model3d` share one WebGL context and blit into a 2D canvas? Where does a tikz Japanese label get its colour from? |
| `assets/index.html` — a `marked` extension, a DOM post-pass, new Markdown syntax | `.claude/docs/preview-markdown-ext.md` | Where are the other implementations? When do I need a sentinel pre-pass? |
| `assets/index.html` — Copy table / Edit table, anything splicing source by `data-line` | `.claude/docs/preview-tables.md` | Why does edit mode refuse this table? Why is the emitter formatting-preserving? |
| `assets/index.html` — review comments (`__review*`), the health check (`__health*`, `__FIG_ERROR_SEL`); `savesidecar:` / sidecar watcher / `--check` in `src/main.rs` | `.claude/docs/preview-review.md` | Why is the sidecar path derived by the host? Why a watcher of its own on the folder? Why Highlight API and not `<mark>`? Why won't it overwrite a broken YAML? |
| `assets/index.html` — `/userfile/` URLs, images, video, cross-file links, history, drag & drop | `.claude/docs/preview-files-media.md` | Why is my Japanese-path image 404ing? Why is `..` resolved to an absolute path? |
| `assets/marp/*.css`; `renderMarp()` | `.claude/docs/marp.md` | Why did my theme's `pre` never render? Why is a slide clipped instead of scrolling? |
| `assets/*.css` (not `editor.css`); `@user-vars`; pagination; watermark | `.claude/docs/styles-theming.md` | Why is my 版面 off by one line? How does a theme expose its own settings? |
| `assets/editor.*`; `tools/build-editor/entry.js`; status bar; settings modal; IME | `.claude/docs/editor-core.md` | Why did focus jump out of the modal? Why is the live channel not `editor:change:`? |
| `tools/build-editor/` — any key binding | `.claude/docs/editor-keymaps.md` | Why does Vim swallow my key? Why is Dvorak done with `langmap` and not `Vim.map`? |
| `tools/build-editor/cells.js`, `mdBlocks.js` | `.claude/docs/editor-cells.md` | Why is the gate a DOM handler and not a keymap? Why did my op become two undos? |
| `tools/build-editor/mdTable.js`, `tablePaste.js` | `.claude/docs/editor-tables.md` | Why is the column resolver tree-based? Why does paste decline this clipboard? |
| `tools/build-editor/*Complete.js` | `.claude/docs/editor-autocomplete.md` | Why is `completionKeymap` its own `Prec.highest` layer? |
| `assets/inspector.html`, `assets/inspector/*`, `src/inspector_registry.rs`; the preview's `__inspector*` helpers | `.claude/docs/inspector.md` | Why does the window render mermaid itself instead of taking the preview's SVG? Why must the zoom glide be linear in s? Why is the minimap a clone, not `<use>`? |
| ANY user-visible string; the help modal; settings labels | `.claude/docs/i18n.md` | Which table owns this key? Why did the labels go stale until restart? |
| `buildExportArtifact()`, `__beforePdfPrint()`, `src/pdf_win.rs`, `src/png_win.rs` | `.claude/docs/export.md` | Why is my figure missing from the export? Why does a vertical theme print landscape? |
| `src/main.rs`, `src/mdx.rs`, `src/editor_registry.rs`, `src/*_win.rs` | `.claude/docs/rust-host.md` | What does the `/userfile/` route do with `..`? How does `.mdx` repack? |
| `src/updater.rs`, `src/http_win.rs`, `assets/update.json`, `#update-banner` | `.claude/docs/auto-update.md` | Why is the check released by `renderdone:`? Why is the banner stashed? Why is `as_ready()` an `Option`? |
| `tools/preview-harness/**`, `*.test.mjs`, `*.test.cjs` | `.claude/docs/harness-testing.md` | How do I see what I changed without a `cargo build`? |
| `docs/**` (the PUBLISHED site), `tools/preview-harness/shoot-docs.py` | `.claude/docs/docs-site.md` | Why is the gallery snippet machine-checked? Why WebP at `--g-cap`? |
| `tools/fetch-libs.ps1`, `tools/build-*/`, `installer/`, `build.rs`, `assets/libs/` | `.claude/docs/build-and-deps.md` | What are the five places a new library must be registered? |
| `tools/release-on-main.ps1`, `tools/hooks/`, `HISTORY.md` | `.claude/docs/release.md` | Why does `-Finalize` refuse? Why is the notes hash LF-normalized? |
| `.claude/skills/md-previewer-author/**` — the shipped authoring skill | `.claude/docs/authoring-skill.md` | Why are there two `samples/` copies? Why must the installer task stay unchecked? |

`assets/index.html` is one 670KB file behind six of these rows — pick by **what you are
changing**, not by the filename. Each doc opens with `Owns:` / `Read before:` / `Related:`,
so `grep -l "Owns:.*<path>" .claude/docs/` is a working reverse lookup.

---

## Project Overview

A standalone desktop Markdown previewer in Rust, **Windows only**, **offline for viewing**
(every rendering dependency bundled; no CDN at runtime). ⚠ **The offline guarantee covers
*viewing*, not updating** — the update check contacts GitHub Releases by default
(`auto-update.md`), and a ` ```linkcard ` fence fetches its page's OGP fields (an S-modal toggle turns
that off; `preview-blocks.md`), so never write "never touches the internet" in user-facing text.
Two optional components — the TikZ engine and the ABC playback sound bank — are fetched by the
**installer**, not at runtime; once installed, viewing and playback are fully offline.
One line per feature, for routing only — user-facing descriptions live in
README.md 「対応している記法・機能」.

| Feature | Detail |
|---|---|
| GFM preview, auto-reload on external change, sidebar TOC | `preview-core.md` |
| Diagram / figure fences: `mermaid` (ELK layout by default; right-click 「レイアウト」 writes a per-block ELK strategy / dagre override into the `.md`), `plotly`, `abc` (+ playback), `markwhen` (+ drag / dialog item editing and a timeline ⇄ calendar toggle in the preview — Marp slides included — written back to the `.md`), `tikz`/`tikzcd`, `kataskeve`/`kataskeve3d`, `feynman`, `model3d` (3D mesh files, interactive), `csv`/`tsv`, KaTeX math, highlight.js (+ in-house Modelica / Lean 4 grammars) | `preview-blocks.md` |
| ` ```linkcard ` OGP link cards — host-fetched (HTTPS), disk-cached, thumbnail served from the cache, S-modal fetch toggle | `preview-blocks.md`, `rust-host.md` |
| Footnotes, `::: center/right/left/message/vcenter/columns` fenced divs, `[text]{color=…}` inline spans, definition lists, ruby (`｜猫《ねこ》`), task lists, CJK soft-break join, CJK-friendly `**` emphasis, PDF page breaks (`\newpage` / front-matter `pagebreak: hN`) | `preview-markdown-ext.md` |
| Copy table for PowerPoint (rich-HTML clipboard); Edit table (writes back to the `.md`) | `preview-tables.md` |
| Review comments for the agent loop: select → right-click 「コメントを追加…」 → `<stem>.review.yaml` sidecar, `R` panel, live reload when an agent rewrites it; document health check (panel tab + headless `--check <out.json>`) | `preview-review.md` |
| Right-click a rendered figure → save it alone as SVG / PNG, or copy it to the clipboard as SVG / PNG (canvas engines: PNG only); right-click **empty** preview space → save every figure into one picked folder, plus the app's own back / forward (which that menu displaced) | `preview-blocks.md`, `preview-files-media.md` |
| Clickable task-list checkboxes — a click rewrites that one `- [ ]` line in the `.md` (both pipelines; inert in every export) | `preview-markdown-ext.md` |
| Images via the `/userfile/` route with `\|WxH` sizing and `../` paths; referenced images / video re-fetched when overwritten on disk (`assetwatch:` + `?v=` cache generation) and `F5` / `Ctrl+R` manual reload; video + YouTube embeds; cross-file `.md` links with back/forward history; `Ctrl`+click opens a new window; drag & drop; `Ctrl+N` new file; `Ctrl+D` install dir | `preview-files-media.md` |
| Marp slides (`marp: true`), 3 views (`P`), autofit (`A`), laser pointer (`Z`), 8-colour theme family, selection highlighter | `marp.md` |
| Body text size (`Ctrl` `+`/`-`/`0`, `Ctrl`+wheel, and an `S`-modal row) — a layout multiplier, so it reaches the PDF / HTML export | `styles-theming.md` |
| Body font (an `S`-modal row) and the editor's font picker — any installed family, with its weight and italic | `styles-theming.md`, `editor-core.md` |
| Content width (an `S`-modal row) — the second layout multiplier; `W` full-width is released when it is used | `styles-theming.md` |
| Dark/light (`M`), style picker (`S`) with a per-style ⚙ `@user-vars` pane, `bunko.css` 文庫本 / `tategaki.css` 縦書き, section numbering (`N`), wide layout (`W`), `confidential:` / `watermark:` overlay | `styles-theming.md` |
| Companion editor (`E`): CodeMirror 6, Vim, live preview, cursor-block highlight in the preview, cell mode, Office-table paste, autocomplete, fence / Marp templates, font zoom, ⚙ settings | `editor-*.md` |
| Mermaid inspector window (right-click a mermaid figure): pan/zoom, node / path / upstream-downstream highlighting, edge-label balance, search, minimap; follows live edits. Also embedded in every HTML export as an in-page overlay (exported SVG + a db snapshot, no mermaid shipped) | `inspector.md` |
| UI language toggle (ja / en), one shared `uiLang` key across both windows | `i18n.md` |
| Export to standalone HTML or PDF (`X`); headless `--export-html <out.html>` (same artifact, no window); headless `--export-png` for agents | `export.md` |
| Workspace (directory) mode with file tree and `_toc.md`; `.mdx` ZIP bundles | `rust-host.md` |
| Auto-update: GitHub Releases by default (ON, via the shipped `assets/update.json`), or an intranet file share with `provider: "share"` | `auto-update.md` |
| Help modal (`H`) | `preview-core.md` |
| Claude Code authoring skill, shipped by the installer as an opt-in task (OFF by default) | `authoring-skill.md` |

---

## Architecture map

`file → responsibility → owning doc`. **Adding a source file obliges you to add a row here.**
A file with no owning doc is an anomaly.

| File / directory | Responsibility | Doc |
|---|---|---|
| `src/main.rs` | window + event loop (`tao`), WebView2 host (`wry`), `pulldown-cmark` initial render, `notify` watcher, `app://` protocol and the `/userfile/` route, workspace state. ⚠ `with_hotkeys_zoom(false)` + a one-shot `webview.zoom(1.0)`: WebView2 browser zoom is deliberately OFF (the preview owns `Ctrl` `+`/`-`/`0` itself) — and `enable_touchpad_pinch()` turns pinch back ON after build, because wry ties it to the same flag (`styles-theming.md`) | `rust-host.md` |
| `src/editor_registry.rs` | the one paired editor `WebView`; preview↔editor IPC routing | `editor-core.md` |
| `src/inspector_registry.rs` | the one read-only Mermaid inspector `WebView`; payload validation, spawn / push / close | `inspector.md` |
| `src/mdx.rs` | `.mdx` ZIP extract-to-temp and repack | `rust-host.md` |
| `src/updater.rs` | auto-update: provider dispatch (`github` / `share`), detect + fetch + silent install | `auto-update.md` |
| `src/http_win.rs` | blocking HTTPS GET over WinHTTP — the GitHub provider's only transport, and the link-card fetch's | `auto-update.md` |
| `src/linkcard.rs` | ` ```linkcard ` metadata: OGP fetch + parse, charset decode, `%TEMP%\mdp-linkcard\` cache, the `/linkcard-img/` bytes | `rust-host.md`, `preview-blocks.md` |
| `src/cdp_win.rs` | shared WebView2 DevTools-Protocol plumbing | `export.md` |
| `src/pdf_win.rs` / `src/png_win.rs` | PDF via `Page.printToPDF` / PNG via `Page.captureScreenshot` | `export.md` |
| `src/fonts_win.rs` | the installed font families and their real weights / italics (DirectWrite), served as JSON at `/system-fonts` to both windows' font pickers | `rust-host.md`, `styles-theming.md` |
| `src/clipboard_win.rs` | Win32 clipboard behind the editor's `unnamedplus` yank/paste, and the preview's figure copy (`set_figure`) | `editor-keymaps.md`, `preview-blocks.md` |
| `src/ime_win.rs` | IMM32 bridge (auto half-width on Vim NORMAL, caret tint) | `editor-core.md` |
| `assets/index.html` | the preview UI. ~11k lines, ONE inline `<script>` | `preview-*.md`, `marp.md`, `styles-theming.md`, `i18n.md`, `export.md` |
| `assets/editor.html`, `assets/editor.css` | editor window shell and chrome | `editor-core.md` |
| `assets/inspector.html`, `assets/inspector/` | the Mermaid inspector window (`graph.js` pure graph logic, `inspector.js` the window). Stylesheet inline on purpose — a top-level `assets/*.css` joins the M-key style cycle | `inspector.md` |
| `assets/*.css` | user styles (`parchment`, `classical`, `hakuro-modern`, `tategaki`, `bunko`) | `styles-theming.md` |
| `assets/marp/*.css` | the 8-theme Marp colour family (`magenta` is the base) | `marp.md` |
| `assets/libs/**` | bundled third-party JS/CSS (+ the ABC sound bank's MP3s) — **git-ignored, fetched/built** | `build-and-deps.md` |
| `assets/libs/hljs-modelica.js`, `assets/libs/hljs-lean.js` | in-house highlight.js grammars — **tracked, hand-written** | `preview-blocks.md` |
| `assets/THIRD_PARTY_LICENSES.txt` | generated, git-ignored | `build-and-deps.md` |
| `tools/build-editor/` | CodeMirror 6 + Vim bundle and its modules | `editor-*.md` |
| `tools/build-marp/`, `tools/build-markwhen/`, `tools/build-three/` | esbuild IIFE bundles (`build-three` is three.js + the whole `model3d` facade) | `build-and-deps.md` |
| `tools/fetch-libs.ps1`, `install-deps.ps1`, `collect-licenses.ps1`, `make-icon/`, `make-3d-samples/` | dependency and asset toolchain | `build-and-deps.md` |
| `tools/preview-harness/` | build-free browser harness + every verification script | `harness-testing.md` |
| `tools/release-on-main.ps1`, `tools/hooks/` | release automation | `release.md` |
| `installer/`, `build.rs`, `app.rc` | Inno Setup installer, icon embedding | `build-and-deps.md` |
| `build.ps1`, `build-installer.ps1` | one-shot build wrappers | `build-and-deps.md`, `release.md` |
| `docs/` | **the published GitHub Pages site** | `docs-site.md` |
| `samples/` | one focused file per feature area — part of the feature | all |
| `.claude/skills/md-previewer-author/` | the Claude authoring skill — **shipped** by the installer as an opt-in task | `authoring-skill.md` |
| `README.md`, `HISTORY.md` | user guide, release notes (both shipped by the installer) | `release.md` |

---

## Cross-cutting invariants

Rules you can violate while working in *any* area. The most expensive ones are here rather
than in a detail doc, so that a missed pointer is not fatal.

### Structure

1. **`assets/index.html` is an ~11k-line monolith with one inline `<script>`.** No `import`,
   no modules, everything global. The editor is a separate esbuild bundle in a separate
   window. ⚠ The mirrored implementations below are the deliberate cost of that shape, not an
   oversight — "just import it" does not apply here.
2. **Use the shared helpers; do not write a sixth copy.** In `assets/index.html`:
   `__makeMdLineScanner` / `__rewriteMdLines` (front-matter- and fence-aware line walking —
   previously hand-rolled five times), `__isSentinelP` / `__unwrapSentinelRegions`,
   `buildSpanStyle`, `scanDefList`, `buildRubyHtml`, `__isTypingTarget` / `onPlainKey` /
   `onCtrlKey` / `onShortcutKey` / `bindBodyClassToggle` (the text-entry guard was retyped 12
   times), `__createContextMenu` (+ its `addSubmenu`), `__fenceLocate` / `__fenceCommit`
   (a figure engine writing its own fence body back to the `.md` — markwhen editing and the
   mermaid layout menu share it), `__diagKey` / `__diagCacheSet` / `__diagCacheHit`,
   `copyTextViaTextarea`, `__blockForLine` (source line → the block it falls in —
   the scroll sync and the cursor-block tint must never disagree),
   `toUserfileUrl` / `encodePathForUserfile`,
   `__blobToDataUrl` / `__inlineFontFaceCss` (the HTML export and the right-click figure
   save both need a bundled woff2 as a `data:` URI — one helper, two callers). In Rust:
   `write_suppressed` / `suppress_watcher`, `js_call` / `eval_js_fn`, `build_load_file_script`.
   Fenced-div keywords go in `ALIGN_KW_SRC` **only**.

### Rendering

3. ⚠ **A content feature is done when it works in BOTH pipelines and BOTH exports.**
   Implement it for `marked` (normal) *and* marp-core (usually a sentinel pre-pass + DOM
   post-pass), then check it survives `buildExportArtifact()` (HTML) and `__beforePdfPrint()`
   (PDF). **Rendering in the preview but not in an export is this repo's most common silent
   bug** — an unresolved `@import` shipped a horizontal `bunko` export for months.
4. **`#preview` is rebuilt wholesale by `innerHTML` on every render**, including every
   ~150 ms live-edit keystroke. Anything holding a node reference, an in-DOM editing session,
   or an expensive un-memoized render must re-establish or abandon itself.
5. ⚠ **Every preprocessing pass in `renderMarkdown()` must preserve the line count** — replace
   consumed lines with blank lines, never delete them. `data-line` is a faithful 1-based index
   into the LF-normalized source and is the precondition for editor↔preview scroll sync, the
   `jumpto:` reverse jump, cell-run sync, and every `data-line`-keyed source splice. Drift is
   silent. Net: `domdump.py`. Two corollaries: a page-split tail **drops** its `data-line`, and
   **never stamp `data-line` on a wrapper** (`__tableLocate()`'s `lineEl.contains(tableEl)`
   would then match every table and refuse to edit any of them).

5b. **A theme that wants the reader's body-text scale must route its own `font-size` through `var(--md-font-scale, 1)`** — the same "theme declares, the app implements" shape as `--md-page-lines`, and the same multiplier trick as `--md-print-scale`. A theme that does not is simply never scaled, which is a deliberate choice for `bunko.css` (its 版面 is defined in characters, and the PDF rescale would cancel the multiplier out exactly). ⚠ **Scale the type only** — a theme must NOT route `max-width` / `padding` through the variable: the 版面 holds its width and a larger size fits fewer characters per line. Scaling the cap too just reproduces the browser zoom this replaced — the reader who wants a different measure has the SECOND multiplier instead. **`--md-width-scale`** is that one: a theme opts in by routing its own `max-width` (or, under `vertical-rl`, its `height`) through it, `padding` follows neither, and `bunko` refuses both through the shared `__previewIsFixedLayout()`. Detail: `styles-theming.md`.

### Adding a figure engine — the three-part checklist

6. ⚠ **Never bare-`await` an `ensureX()` / `loadLib()` promise in a figure branch — use
   `awaitLib()`.** `loadLib()` rejects on a 404, which rejects `renderMarkdown()`, so
   `loadFileFromRust()` never reveals `#app-container` and the app sits on the 「読み込み中…」
   splash **forever** — with nothing on screen and nothing in the console, because release
   builds have no devtools. A missing optional engine must cost that engine's blocks, never
   the document.
7. ⚠ **Never bare-`await` a `requestAnimationFrame` — use `__nextPaint()`.** rAF does not fire
   in the hidden window `--export-png` renders into, nor in a backgrounded tab: the same
   eternal splash by a second route.
8. ⚠ **Register a new async figure kind in `shoot.py`'s `_FIGURES_READY_JS`**, or its output is
   silently missing from every screenshot and every DOM digest.
8a. **Add the engine's error-box class to `__FIG_ERROR_SEL`**, or its failures are invisible to the review panel's check tab and to `--check` (`preview-review.md`).
8b. ⚠ **A `<canvas>` figure must never be sized from layout, and never gets a WebGL context of
   its own.** `kataskeve3d` and `model3d` both take their size from the fence spec, because
   `clientWidth` is 0 on a `display:none` deck slide, untransformed in list mode, and different
   again after `__marpPrepareForPdf()` / `__prepareCapture()` — a layout-derived figure's pixel
   size depends on which view mode rendered it, which makes the harness digests view-mode
   dependent. And `model3d` drives **one** shared renderer outside `#preview`, blitting into
   per-block 2D canvases: a renderer per block would leak a context per keystroke and blow past
   Chromium's ~16-context cap, whose only symptom is older figures going blank in silence.

### Editor

9. **`Prec.highest(EditorView.domEventHandlers)` beats Vim; `Prec.highest(keymap.of(...))`
   does not.** The whole `keymap` facet is served by one `Prec.default` DOM handler, so `Prec`
   inside it only reorders bindings among themselves.
10. ⚠ **A multi-step dispatch must carry a `userEvent` that does NOT match
    `/^(input\.type|delete)($|\.)/`** (`@codemirror/commands`' `joinableUserEvent`) — use
    `cell.*`, `table.paste`, `slide.cut`. A matching name lets two nearby ops collapse into one
    undo step, invisible until a user presses undo twice. Related trap: `@replit/codemirror-vim`
    dispatches **every** Vim edit, deletions included, as `input.type.compose`.
11. **Every disk write costs a 1.5 s watcher-suppression entry plus a full re-render.**
    Per-keystroke saving is never an option; batch to one write per commit.
12. **A new modal must register in three places, and omitting any one is a bug:**
    `isModalOpen()` (so cell mode's key gate stands down), the hard-coded newest-first Esc
    chain in `entry.js`, and `body.status-pinned` on open/close.
13. **A new toggle needs** a `localStorage` key, a settings-modal row stating its
    shortcut/ex-command, and an i18n pair.

### Strings and i18n

14. **Every user-visible string** goes in the owning table — `tools/build-editor/i18n.js` owns
    `ed.*`, `assets/inspector/inspector.js` owns `insp.*`, `assets/index.html` owns the rest; the
    namespaces are disjoint by construction and
    only the six `common.*` keys must be byte-identical. Add a `data-i18n` attribute for static
    markup. `applyI18n` rewrites text and attributes, **never structure**, so cached DOM
    references and `<select>` values must survive a language switch.
15. **⚠️ DO NOT TRANSLATE:** regex character classes (`RUBY_KANJI_SRC`, `allow_re`), real font
    names (`stack` in `editorPrefs.js`), `--confidential-label` (document content), identifiers
    used as data (`SLIDE_CLASSES`, `TABLE_ALIGNS`), localStorage values (`marpView` =
    `scroll|deck|list`), CSS class names, `dataset.style`, and the editor's `data-el` /
    `data-val` / `data-seg`. **Generative rule: never key a lookup — least of all a reverse
    lookup — off a label.** `t('marp.view.' + v)` is the safe pattern.

### Paths, export, threads

16. ⚠ **`encodeURI()` is not idempotent — never re-encode a path that came from `marked`.**
    `%E6` becomes `%25E6` and Rust's single `urlencoding::decode()` cannot recover it. Every
    `/userfile/` URL goes through `encodePathForUserfile()`.
17. **Only the IPC handler holds the `&Window`.** Off-thread work (`spawn_new_previewer`,
    `openinstalldir:`, the export dialogs) receives already-computed values, never a handle.
18. ⚠ **CSS delivered by `<link>` vanishes from every HTML export.** `buildExportArtifact()`
    inlines only the document's **first** `<style>`. A new library's container/error chrome must
    be replicated into that block — which is why neither kataskeve package's `.css` is fetched.
19. **Export survives only `cloneNode`-safe DOM.** A `<canvas>` loses its bitmap (rasterize it),
    `@import` must be spliced not shipped, and a style with an `_export.js` takes over entirely.

### Platform, dependencies, docs

20. **Windows only.** WebView2, `*_win.rs`, no console subsystem on release builds. Do not write
    portable-looking abstractions for a second platform.
21. **Assets are read at runtime, not embedded** — they must sit next to the exe. `assets/libs/`
    is git-ignored, so a fresh clone needs `install-deps.ps1` before anything runs.
22. ⚠ **Adding or bumping a bundled library is a SEVEN-place change** — it was documented as
    five until an audit found two more, both of which had already drifted:
    (1) the pin in `fetch-libs.ps1` — and its **URL**, because upstream moves dist paths
    (marked dropped `marked.min.js` at v16, js-yaml moved the browser build under
    `dist/browser/` at v5; the old URL 404s and `fetch-libs.ps1` then `throw`s);
    (2) `$libsSentinels` in `build.ps1` (**one entry per library, never a representative
    sample** — a missing entry means `install-deps.ps1` is never re-run for it on an existing
    checkout, and the built tree 404s; the entry must be the file fetched **last**, since it is
    the only one that means “complete”);
    (3) `.gitignore` (generated artifacts are enumerated **explicitly**, so hand-written
    in-house source under `assets/libs/` stays tracked by default);
    (4) the hard-coded `Version=` in `collect-licenses.ps1`'s `$direct` array — **re-running the
    script is not enough**, it does not read `fetch-libs.ps1`;
    (5) re-run `collect-licenses.ps1` to regenerate `assets/THIRD_PARTY_LICENSES.txt`;
    (6) the `EXPORT_*_CDN` constants in `assets/index.html` — the CDN URLs **baked into every
    HTML export**, which is a user-visible artifact, not a dev convenience;
    (7) for tikzjax, the independent version + SHA-256 pin in `installer/md-previewer.iss`.
    ⚠ Steps 4 and 6 **had both already gone stale** before the audit, which is why steps
    1 / 2 / 4 / 6 / 7 now pair under `python tools/preview-harness/pincheck.py` — run it after
    any bump. (It is offline by construction, so step 7's SHA-256 stays unverified.)
    A bump is only observable through the harness — `assets/libs/**` and
    `THIRD_PARTY_LICENSES.txt` are git-ignored, so the committed diff is the pin files alone.
    ⚠ And `fetch-libs.ps1` **skips files that already exist**: re-fetch with
    `install-deps.ps1 -Force` (or `build.ps1 -ForceDeps`). A bare `build.ps1` sees the
    sentinels present and silently keeps the OLD library.
23. **`docs/` is the published GitHub Pages root** (served from `main`). Never put development
    notes there — they go in `.claude/docs/`. `.claude/worktrees/` is a live git worktree; do not
    edit inside it.
24. **The keyboard-shortcut list has three surfaces in this authority order:** the app's help
    modal in `assets/index.html` (source of truth) → `README.md` → `docs/index.html` (machine-
    checked against the first by `docskeycheck.py`). Add a shortcut to all three.
25. **A baseline must never out-specify a theme** — the `:where()` heading-margin wrap and
    `body.dark-mode { --md-dl-accent }` are the precedents.
26. **A harness that asserts UI text must pin the language** — `shoot.ui_lang_init_script(lang)`
    plus `locale=` on the context, or it passes in Japan and fails on an en-US machine. Prefer
    reading expected copy out of `window.__I18N` so the check asserts wiring, not wording.
27. **`samples/` is part of the feature.** A change that leaves its sample stale is incomplete.

### Working in this repo

28. **Start on a dedicated branch, never the default branch** — before editing, not after.
    Merging into `main` is what fires the `post-merge` release hook.
29. **Match commit-message syntax to the shell actually running it.** Bash tool → heredoc
    (`git commit -F - <<'EOF'`). PowerShell tool → `@'…'@`. Mixing them leaks a stray `@` onto
    the subject line.
30. **The release is two-phase and `-Finalize` refuses an unreviewed draft**, so raw commit
    subjects can never reach a user. Any task ending in a merge to `main` inherits this.

---

## Mirror implementations — change both sides

Thirty-four pairs. **The thirteen with no machine check are the real invariant surface**; the
twenty-one that are checked (or partly checked) can rely on the harness remembering.

| A | B | Checked by |
|---|---|---|
| `isParagraphLine()` — `tools/build-editor/mdBlocks.js` | `__isMdParagraphLine()` — `assets/index.html` | indirect (`cells.test.mjs`) |
| CJK-friendly emphasis — the `marked` `emStrong` tokenizer wrapper — `assets/index.html` | the markdown-it `scanDelims` wrapper in `getMarp()` — `assets/index.html` (same relax-only rule, `*` only, shared `__CJK_EMPH_RE`) | ❌ |
| task-list marker rule — upstream `marked` (`/^\[[ xX]\] /` after the marker is stripped, plus `h > 4 ? 1 : h` on the post-marker indent) | `MD_TASK_LINE_RE` + `applyTaskLists`'s `markerRe` — `assets/index.html`. ⚠ `markerRe` used `\s+`, which matched a NEWLINE, so Marp rendered a checkbox where marked renders literal text | ✅ `taskcheck.py` (a disagreement shows up as a refused toggle) |
| `emitTable` / `escapeTableCell` / `displayWidth` — `mdTable.js` | `tblEmitRow` / `tblEscapeCell` / `tblPadCell` / `tblDisplayWidth` — `assets/index.html` | per-side only |
| `__editorI18n` (`ed.*`) — `tools/build-editor/i18n.js` | `__I18N` — `assets/index.html`; six `common.*` byte-identical | ✅ `i18ncheck.py` |
| `slugify()` — `src/main.rs` | `generateHeadingId()` — `assets/index.html` | ❌ **already diverged**: `# Café` → `café` (Rust `\w` is Unicode-aware) vs `caf` (JS `\w` is ASCII). Pinned as-is by a test; fixing it needs its own change window |
| `Get-NotesHash` — `build-installer.ps1` (writes the stamp) | `Get-NotesHash` — `tools/release-on-main.ps1` (checks it); hashed over **LF-normalized** content because `core.autocrlf=true` | ❌ misfired on v0.30.0 |
| `print_params()` — `src/pdf_win.rs` | its mirror inside `tools/preview-harness/pdfcheck.py` | ❌ the check validates against its own copy |
| Vim absolute-motion branch — `tools/build-editor/cells.js` | upstream `@replit/codemirror-vim` `dist/index.js` (5 lines copied; `Vim` exposes no `motions` getter) | partial (`cellcheck.py`) |
| `parseLangmap` mirror — `keyLayout.test.mjs` | upstream `parseLangmap` | ✅ round-trip. ⚠ upstream builds a *different* keymap on a bad escape rather than erroring |
| `section.invert` — `assets/marp/magenta.css` | `:root` — `assets/marp/dark.css` (byte-identical) | ❌ |
| `$TikzjaxVersion` — `tools/fetch-libs.ps1` | `#define TikzjaxVersion` / `TikzjaxSha256` — `installer/md-previewer.iss` (the `.iss` cannot read the script) | ✅ `pincheck.py` — the **version** only; the SHA-256 is unverifiable offline |
| tikzjax tarball extraction — `installer/md-previewer.iss` `[Code]` | `tools/fetch-libs.ps1` | ❌ |
| `$AbcSoundfontNotes` + base URL — `tools/fetch-libs.ps1` | `AbcSfNotes()` + `AbcSfBaseUrl` — `installer/md-previewer.iss` (88 note names; flats only, `C8` last) | ❌ |
| `#keys` list — `docs/index.html` | the `<table>` in `#help-modal` — `assets/index.html`, paired by i18n-key **suffix, not position** | ✅ `docskeycheck.py` |
| `GALLERY` — `tools/preview-harness/shoot-docs.py` | gallery snippet literals — `docs/index.html` | ⚠ warn-only |
| kataskeve / kataskeve3d / model3d container + error CSS | hand-carried into `assets/index.html`'s first `<style>` | ❌ |
| `SS` — `tools/build-three/entry.js` | `__MODEL3D_SS` — `assets/index.html` (the export pass pins the `<img>` width against it) | ✅ `exportcheck.py` asserts the PNG is intrinsically 2× the pinned width |
| baseline `#preview { font-size: calc(var(--md-font-scale,1) * 16px) }` — `assets/index.html` | each bundled theme's own `font-size` (`classical` / `hakuro-modern` / `tategaki`; `bunko` opts out on purpose) | partial (`exportcheck.py` runs two scaled cases; a theme that silently stopped consuming the variable would not be caught) |
| baseline `#preview { max-width: calc(var(--md-width-scale,1) * 900px) }` + its `@media print` twin — `assets/index.html` | `hakuro-modern.css`'s `40rem` cap **and its own `@media print` `min()`** and `tategaki.css`'s clamped `height` (`parchment` / `classical` inherit the baseline; `bunko` opts out on purpose). ⚠ A theme's `@media print` block is **later than the baseline's at equal specificity**, so a bare `max-width: 100%` there silently discards the multiplier on paper — hakuro did exactly that | partial (`keycheck.py` + `exportcheck.py`'s two `width_scale` cases + `pdfcheck.py`'s x-extent, now run per theme for 既定 + hakuro-modern; a theme that silently stopped consuming the variable would not be caught) |
| the CJK colour-marker contract — `__tikzJpPreamble`'s 1sp `\vrule` + `__tikzAdoptJpFill`'s tiny-rect test and its black/white regexes — `assets/index.html` | `putRule()`'s unconditional `<rect fill="<this.color>">` — `run-tex.js`; `He()` / `Fe` / `Le` — `tikzjax.js` (both upstream, **git-ignored and re-fetched**, so they cannot be patched — that is why the marker lives in the TeX) | ✅ `tikzcheck.py` |
| `_FIGURES_READY_JS` — `tools/preview-harness/shoot.py` | the set of async figure kinds — `assets/index.html` | ❌ silent |
| `CELL_HELP` — `tools/build-editor/cells.js` | the newest-first Esc chain — `entry.js` | ❌ |
| `$libsSentinels` — `build.ps1` | the library set fetched by `tools/fetch-libs.ps1` | ✅ `pincheck.py` (both directions: a fetched tree with no sentinel, and a sentinel nothing fetches or builds) |
| the `$XVersion` pins — `tools/fetch-libs.ps1` | the hard-coded `Version=` entries in `$direct` — `tools/collect-licenses.ps1` (it cannot read the script; this feeds the shipped `THIRD_PARTY_LICENSES.txt`, so drift is a false legal notice) | ✅ `pincheck.py` — **had already diverged**: KaTeX read `0.16.x` and Mermaid `(bundled)`, i.e. no pin at all |
| the `$XVersion` pins — `tools/fetch-libs.ps1` | `EXPORT_KATEX_CSS_CDN` / `EXPORT_HLJS_CSS_CDN` / `EXPORT_PLOTLY_JS_CDN` — `assets/index.html` (the CDN URLs embedded in every HTML export) | ✅ `pincheck.py` — **had already diverged**: hljs read `11.10.0` against a fetched `11.9.0` |
| `mermaidBaseConfig()` + `MERMAID_FONT_STACK` / `MERMAID_LAYOUT` / `MERMAID_THEME_CSS` — `assets/index.html` | `mermaidConfig()` + its own three copies — `assets/inspector/inspector.js` (the inspector must lay out what the preview laid out; the `--md-mermaid-*` palette is deliberately preview-only) | ❌ |
| `parseMermaidScale()` — `assets/index.html` | `stripScale()` — `assets/inspector/inspector.js` (body only; the factor is meaningless there) | ❌ |
| `isTouchpadWheel()` — `assets/inspector/inspector.js` | `__isTouchpadWheel()` — `assets/index.html` (mouse notch vs. touchpad pinch; ⚠ a pinch reports `wheelDeltaY` 120 like a notch) | partial (`inspectorcheck.py` and `keycheck.py` each feed the measured pinch shape to their own copy) |
| `sidecar_path_for()` — `src/main.rs` (the WRITE path) | `__reviewSidecarPath()` — `assets/index.html` (the READ path; stem = name minus its last extension) | per-side only (`cargo test sidecar`, `reviewcheck.py`) |
| `__FIG_ERROR_SEL` — `assets/index.html` | every engine's error-box class (`.tikz-error`, `.mermaid-error`, …) | partial (`reviewcheck.py` fails a mermaid figure) |
| `__cssFontName()` — `assets/index.html` | `cssFontName()` — `tools/build-editor/editorPrefs.js` (which installed-font names may be interpolated into CSS) | per-side only (`keycheck.py`, `editorPrefs.test.mjs`) |
| `__bodyFontFaces()` / `__fontWeightValue()` / `__FONT_WEIGHT_NAMES` — `assets/index.html` | `fontFacesOf()` / `fontWeightValue()` / `FONT_WEIGHT_NAMES` — `tools/build-editor/editorPrefs.js` (which weights a font is offered in, and their labels) | per-side only (`keycheck.py`, `editorPrefs.test.mjs`) |
| `samples/` | the skill's committed snapshot — `.claude/skills/md-previewer-author/samples/` (the installer sources the repo's copy directly, so only the snapshot can drift) | ✅ `skillcheck.py` |

---

## What to run after you touch X

| Touched | Run |
|---|---|
| the render pipeline, any preprocessing pass | `python tools/preview-harness/domdump.py` (+ `gate.sh <label> <files…>` to diff against `_dom/base`) |
| shortcuts, context menus, Marp autofit, `@user-vars` | `python tools/preview-harness/keycheck.py` |
| the figure save / copy — `__FIGURE_KINDS`, `__serializeFigureSvg`, `savefigure:`, `copyfigure:` (`__figurePngToDib`), and the batch (`__allFigures`, `savefigures:`) | `keycheck.py` (it decodes both payloads — the DOM digest cannot see any of this) |
| the preview context menu's reach (`__nativeMenuWins`) or the history index (`__histCanGo`, `history.state.idx`) | `keycheck.py` (+ `tablecheck.py` for the `.table-editing` guard) |
| `--md-font-scale` / `--md-width-scale`, a theme's base `font-size` or `max-width`, `with_hotkeys_zoom` | `keycheck.py` + `exportcheck.py` + `pdfcheck.py` (the scaled cases are the only ones that can see either) |
| the font pickers — `src/fonts_win.rs`, `/system-fonts`, `setBodyFont()`, `__bodyFontCss()`, `--md-font-fallback`, the editor's `system:` keys | `keycheck.py` + `prefscheck.py` + `exportcheck.py` + `cargo test system_fonts` + `node editorPrefs.test.mjs` (the harness serves a fixed list; the 202-then-200 answer needs the real exe) |
| preview table edit mode | `python tools/preview-harness/tablecheck.py` + `node tools/preview-harness/table-model.test.cjs` |
| review comments, the health check, `savesidecar:` / `--check` | `python tools/preview-harness/reviewcheck.py` + `cargo test sidecar` (the sidecar watcher and `--check` exit codes need the real exe) |
| markwhen item editing — the `data-mw-*` stamps in `__mwBuildTimeline` / `__mwBuildCalendar`, `__mwFlatten`'s `idx`, the `__mw*` edit model, `__mwLocate` / `__mwCommit`, `#mw-edit-modal` | `python tools/preview-harness/markwhencheck.py` + `node tools/preview-harness/markwhen-edit.test.cjs` |
| the mermaid layout menu — `__mermaidLayoutOf` / `__mermaidSetLayout`, `__mermaidMenuLayout`, `addSubmenu`; the shared `__fenceLocate` / `__fenceCommit` (also run the markwhen pair); `mermaidBaseConfig()`'s `layout` | `python tools/preview-harness/mermaidlayoutcheck.py` + `node tools/preview-harness/mermaid-layout.test.cjs` |
| the CJK soft-break join (`applyCjkSoftBreakJoin`, its skip list), or a fence that keeps its source as host text | `python tools/preview-harness/softbreakcheck.py` |
| task-list checkboxes, `applyTaskLists()`, `__isTypingTarget()` | `python tools/preview-harness/taskcheck.py` (+ `keycheck.py` for the focus case, `flickercheck.py` for the echo skip) |
| `renderMarp()`'s rebuild — anything before its first `await`, the height / scroll hold, the plotly carry-over, `loadFileFromRust()`'s reload path | `python tools/preview-harness/flickercheck.py` (the only check that sees intermediate frames: a deck frame with no `.active` slide is the black flash) |
| tikz / tikzcd — the `__tikzJpPreamble()` TeX macros, `__tikzFillJpText` / `__tikzAdoptJpFill`, `renderTikzCached` | `python tools/preview-harness/tikzcheck.py` (the ONLY check that can see tikz: `domdump.py` collapses the `<svg>`, and `shoot.py` counts a `.tikz-error` as settled) |
| `model3d` / `tools/build-three/` | `python tools/preview-harness/keycheck.py` (pixels, theme salt, **and the leak nets: one WebGL context, flat shader-program count**) + `exportcheck.py` + `pdfcheck.py` |
| the editor's close paths (`__confirmClose`, `editor:closeconfirm:`, `WindowEvent::CloseRequested`, Vim `:q`) | `python tools/preview-harness/quitcheck.py` + `cargo test` (the Rust veto itself is invisible to both — drive the real app and send it a `WM_CLOSE`) |
| cell mode | `python tools/preview-harness/cellcheck.py` + `cd tools/build-editor && node cells.test.mjs` |
| the Mermaid inspector (`assets/inspector*`, `renderMermaidCached`'s source stamp, the figure menu's mermaid item) | `python tools/preview-harness/inspectorcheck.py` + `node tools/preview-harness/inspector-graph.test.cjs` (+ `keycheck.py` for the menu order, `exportcheck.py` for the embedded export copy) |
| editor↔preview scroll sync (either axis), `applyEditorScroll` / `applyEditorCursor` / `__blockForLine`, the cursor-block tint | `python tools/preview-harness/synccheck.py` (+ `exportcheck.py` / `prefscheck.py` for the tint's export and settings halves) |
| Office-table paste | `python tools/preview-harness/pastecheck.py` + `cd tools/build-editor && node tablePaste.test.mjs` |
| HTML export / PDF export | `python tools/preview-harness/exportcheck.py` / `pdfcheck.py` |
| ` ```linkcard ` — `__linkCard*`, the `linkcard:` IPC, `src/linkcard.rs`, `/linkcard-img/` | `python tools/preview-harness/linkcardcheck.py` + `cargo test linkcard` |
| either i18n table | `python tools/preview-harness/i18ncheck.py` |
| Vim key layout | `python tools/preview-harness/dvorakcheck.py` + `cd tools/build-editor && node keyLayout.test.mjs` |
| editor font zoom, settings modal | `python tools/preview-harness/prefscheck.py` |
| `docs/` landing page, or the help modal | `python tools/preview-harness/docskeycheck.py` (stdlib only, sub-second) |
| the ruby grammar | `node tools/preview-harness/ruby-model.test.cjs` |
| `samples/`, the authoring skill, or the installer's skill task | `python tools/preview-harness/skillcheck.py` (stdlib only, sub-second) |
| a bundled library's version — `tools/fetch-libs.ps1`, `tools/collect-licenses.ps1`, the `EXPORT_*_CDN` constants, `build.ps1`'s `$libsSentinels`, `installer/md-previewer.iss` | `python tools/preview-harness/pincheck.py` (stdlib only, offline, sub-second — it is the only check that can see invariant 22's unchecked mirrors) |
| Rust pure helpers | `cargo test` |
| markdown table model | `cd tools/build-editor && node mdTable.test.mjs` |
| editor prefs model | `cd tools/build-editor && node editorPrefs.test.mjs` |
| fence templates, fence-body path completion, Marp slide / deck templates | `cd tools/build-editor && node templates.test.mjs` |
| anything visual, for actual pixels | `python tools/preview-harness/shoot.py <file.md>` (or `--export-png` for byte-exact WebView2) |

Details of how the harness works, and its intentional no-ops: `.claude/docs/harness-testing.md`.

---

## Tuned constants

Measured or chosen values that a future edit will want to find. All in `assets/index.html`
unless noted.

| Constant | Value | Why |
|---|---|---|
| live-edit debounce | 150 ms | every keystroke rebuilds `#preview` |
| `SAVE_SUPPRESS_MS` (`src/main.rs`) | 1500 | watcher-suppression window after a self-write |
| `UPDATE_WATCHDOG_MS` (`src/main.rs`) | 5000 | floor for the update check when `renderdone:` never arrives |
| `HTML_EXPORT_WATCHDOG_MS` (`src/main.rs`) | 120000 | `--export-html` exits 1 if it has not finished by then; must exceed the page's own tikz wait (`__TIKZ_RENDER_TIMEOUT_MS` + 5 s) |
| `minCheckIntervalMinutes` default (`src/updater.rs`) | 360 | ⚠ GitHub allows 60 unauthenticated req/h **per IP**; a NATted office would burn it and go silently un-notified |
| `timeoutMs` default (`src/updater.rs`) | 4000 share / 8000 github | HTTPS pays DNS + TLS before the first byte |
| `NOTES_MAX_CHARS` / `MANIFEST_MAX_BYTES` / `INSTALLER_MAX_BYTES` (`src/updater.rs`) | 160 / 2 MB / 200 MB | banner card width; caps on anything read off the network |
| `__REVIEW_CTX` | 32 | chars of rendered prefix / suffix stored with a review comment; context overlap outranks line distance when re-locating |
| `LINKCARD_WAIT_MS` | 6000 | how long a render waits for link-card answers before leaving the fallback card (a late answer still patches). Must exceed the host's 5 s page cap so the usual slow fetch lands inside it |
| `PAGE_TIMEOUT_MS` / `IMAGE_TIMEOUT_MS` / `PAGE_MAX_BYTES` / `IMAGE_MAX_BYTES` / `CACHE_TTL` (`src/linkcard.rs`) | 5 s / 8 s / 1 MB (truncated) / 5 MB / 7 days | link-card fetch caps; a failure is never cached on disk |
| `__DIAGRAM_CACHE_MAX` | 200 | FIFO cap bounding diagram memory across long sessions |
| `__TIKZ_SCALE` / `__TIKZ_RENDER_TIMEOUT_MS` | 1.6 / 30000 | tikz renders small; a bad diagram must not wait forever |
| `__TIKZ_BASE_PACKAGES` | `amsmath`, `amssymb` | the `\usepackage` lines **every** tikz/tikzcd block gets (`tikz-cd` is appended for `cd`). The core dump preloads standalone + inputenc + tikz/pgf and **no AMS layer**, so `\mathbb` / `\text{}` / `\dfrac` need it. ⚠ **Never re-split this by fence kind** — that asymmetry is exactly what made `\mathbb` work in `tikzcd` and fail in `tikz` with a misleading "check your TeX syntax". Detail: `preview-blocks.md` |
| `_TIKZ_WAIT_MS` (`shoot.py`) | 45000 | must exceed the 30 s in-page timeout so a failure resolves |
| `__TIKZ_JP_RE` / `__TIKZ_JP_HALF_RE` | CJK ranges / halfwidth forms | which codepoints the app takes over from LaTeX, and which advance 0.5em instead of 1em. ⚠ **Not "all non-ASCII"**: `inputenc` already sets é / ü with real Computer Modern glyphs, so rerouting Latin-1 through an SVG `<text>` would be a regression. ⚠ **Never yields a zero-width box** — a zero advance lets two `dvisvgm:raw` specials merge and land at one x (`preview-blocks.md`) |
| `\mdpJp`'s 0.88 / 0.12 em (`__tikzJpPreamble`) | ascent / depth | the ideographic em box's split about the baseline. This is what tikzcd row spacing and arrow anchors are computed from, so it is layout, not looks — a strut of the wrong height mis-spaces the whole diagram |
| `SPIN_FRAMES` / `SPIN_DURATION_MS` / `SPIN_AMPLITUDE_DEG` (`shoot-docs.py`) | 20 / 90 / 50° | the landing page's two looping "a mouse is doing this" figures (`model3d`, Marp slide 12's Plotly surface). An **oscillation**, not a revolution: loops with no repeated closing frame and keeps the union ink box — and therefore `--g-cap` — where the still already put it. ⚠ The animation is **exactly** half the still, or the `<picture>` swap shifts the layout |
| `SPIN_ENCODE['kmax']` (`shoot-docs.py`) | 0 | ⚠ the one animated-WebP flag that matters. libwebp already emits per-frame rectangles, but its periodic **keyframes** cost 282 KB vs 182 KB on the 1600×900 slide. With them off, animating a whole slide costs the changed rectangle + ~1 keyframe, which is what removes the need for a hand-aligned overlay |
| `__MARP_FIT_MIN` | 0.5 | autofit shrink floor; below it the body scrolls instead |
| `__MARP_ZOOM_MIN` / `MAX` | 1 / 8 | deck-mode `Ctrl`+wheel zoom range |
| `__FONT_SCALE_STEPS` | `[0.6 … 2.5]` | body-text `--md-font-scale` **anchor rungs** (`Ctrl` `+`/`-`/`0`) — ⚠ **not a range**: these are the familiar browser-zoom ratios, and `__scaleStep()` travels past both ends without limit. Reset is exact because 1 is an anchor. ⚠ Pinned to 1 under `--export-png`, or the PNG depends on the operator's localStorage |
| `__WIDTH_SCALE_STEPS` | `[0.6 … 2.0]` | content-width `--md-width-scale` anchor rungs (`S`-modal row only). The font anchors minus the top one: 2.5 × 900px is already off screen on every realistic window, so it need not be a *familiar* rung — travel continues past 2.0 regardless. Same ⚠ pin to 1 under `--export-png` — more load-bearing there, since this one moves the emitted PNG's pixel width. `tategaki` clamps it at 1.0 in CSS |
| `__SCALE_COARSE` / `__SCALE_SHRINK` | 0.25 / 0.9 | the rungs **outside** the anchors, shared by both scales. Additive going up (unbounded); multiplicative going down, so it approaches 0 without reaching it. Asymmetric on purpose: the useful enlarging range is linear, the useful shrinking range is not |
| `__SCALE_MIN` | 0.01 | ⚠ a **positivity guard, not a lower limit** — a 0× or negative multiplier is not a size. It is also the floor of `__scaleSanitize()`, which replaced anchor-membership validation once an arbitrary typed percentage became legitimate |
| `__MARKER_LIFE_MS` / `FADE_MS` / `ALPHA` | 2000 / 500 / 0.55 | Marp selection highlighter |
| `__LASER_TRAIL_MS` / `HEAD_R` | 260 / 7 | laser pointer comet trail |
| `__ABC_RESUME_TIMEOUT_MS` | 1500 | ⚠ `AudioContext.resume()` settles only once the autoplay policy is satisfied — an unbounded await hangs the play button on 「音源を読み込み中」 forever |
| `__MW_HOLIDAY_TIMEOUT_MS` / `__MW_CAL_MAX_MONTHS` / `__MW_CAL_MAX_LANES` | 4000 / 36 / 6 | markwhen calendar: online holidays are best-effort; wide spans fall back to the timeline; a week row grows to 6 event lanes before `+N` |
| `__PDF_IMG_MAX_EDGE` / `TARGET_SCALE` / `SLACK` / `JPEG_QUALITY` | 1600 / 2 / 1.25 / 0.82 | PDF image downscale — Chromium embeds the live decoded bitmap verbatim |
| `__PDF_V_PAPER_W` / `_H` / `_MARGIN` / `_MIN_SCALE` | 1122 / 793 / 76 / 0.5 | vertical-writing PDF: A4 landscape floored to whole CSS px (⚠ a fraction taller emits a blank page per sheet) |
| `__MODEL3D_SS` (+ `SS` in `tools/build-three/entry.js`) | 2 | model3d backing-store multiplier. ⚠ A literal 2, NOT `devicePixelRatio`: `--png-scale` is already 2, so this rasterizes 1:1 instead of resampling, while real DPR would make exported PNG bytes machine-dependent |
| `MODEL_CACHE_MAX` / `BITMAP_CACHE_MAX` (`tools/build-three/entry.js`) | 8 / 12 | parsed meshes / rendered bitmaps. ⚠ The bitmap cap is 12, not kataskeve3d's 64: an entry is ~5MB at 680×460 SS=2, so 64 would be ~320MB |
| `MAX_BYTES` / `FETCH_TIMEOUT_MS` (`tools/build-three/entry.js`) | 64MB / 15000 | model3d is the only engine that is I/O-bound on the awaited path, so an unbounded fetch could wedge the 「読み込み中…」 splash |
| `MAX_LOGICAL_W` / `_H` (`tools/build-three/entry.js`) | 1024 / 1024 | keeps the shared GL canvas within 2048 per axis at SS = 2 |
| `__PAGE_MAX_ITER` / `__CSS_IMPORT_MAX_DEPTH` | 4000 / 4 | pagination loop guard; `@import` splice depth cap |
| `CASCADE_STEP` / `CASCADE_CYCLE` (`src/main.rs`) | 36.0 / 6 | `Ctrl`+click window cascade, in logical px `[m]` |

---

## Build & Run Commands

Full prose walkthrough — prerequisites, the manual step-by-step, ISCC resolution — is in
README.md 「ソースからビルドする場合（開発者向け）」. Toolchain internals are in
`.claude/docs/build-and-deps.md`; the release flow is in `.claude/docs/release.md`.

⚠ **A fresh clone must run `install-deps.ps1` first** — `assets/libs/` is git-ignored.

```powershell
.\build.ps1                     # release build from a fresh clone (deps + icon + cargo + asset copy)
.\build.ps1 -DebugBuild         # -> target\debug\
.\build.ps1 -Clean              # cargo clean + wipe assets\libs\ first
.\build.ps1 -ForceDeps          # force install-deps.ps1 -Force
.\build.ps1 -SkipAssetCopy      # cargo build only

pwsh -File tools\install-deps.ps1            # populate assets/libs/ (-Force, -SkipNode, -Licenses)
pwsh -File tools\collect-licenses.ps1        # regenerate assets/THIRD_PARTY_LICENSES.txt
```

```bash
cargo build --release
cp -Force .\assets\* .\target\release\assets\   # assets are read at runtime, not embedded
cargo run --release path/to/file.md
cargo test                                       # pure helpers in main.rs / mdx.rs / updater.rs
```

```powershell
.\build-installer.ps1                        # build + licenses + iscc -> dist\MdPreviewer-Setup-<ver>.exe
.\build-installer.ps1 -SkipBuild -SkipLicenses

pwsh -NoProfile -File tools\release-on-main.ps1 -DryRun    # -Bump / -Finalize / -Verify / -Publish
```

---

## User-facing documentation lives in README.md

CLAUDE.md explains *how it is built*; README.md is the authority on *what it does*. Do not
restate these here — link to them.

| README heading | Owns |
|---|---|
| 他の Markdown ビューアとの違い / 動作環境 / 配布物の中身 / インストールと起動 | positioning, requirements, install |
| 対応している記法・機能 | the user-facing feature and syntax list |
| キーボードショートカット（共通 / Marp スライドモード） | the full shortcut tables |
| ワークスペース（フォルダ）モード, `_toc.md` の書式 | workspace usage and `_toc.md` syntax |
| `.mdx` バンドル形式 / 自動更新 / 表示言語 | bundle format, update UX, language toggle |
| テーマのカスタマイズ / 通常プレビュー / Marp スライドのテーマ / 機密表示（Confidential） | theme usage and the watermark front-matter |
| エディタウィンドウ（`E` キー） | editor features from a user's view |
| HTML / PDF エクスポート（`X`）, `--export-html`, PNG 出力（`--export-png`） | export usage and CLI flags |
| `samples/` フォルダの見方 / トラブルシューティング / 既知の制限 | sample guide, troubleshooting, limits |
| ライセンス・サードパーティ表記 / ソースからビルドする場合 | licensing, full build walkthrough |

---

## Git commit conventions

- **Start work on a dedicated branch, not `main`.** If the current branch is the default,
  create/switch first (e.g. `git switch -c work`). This keeps `main` clean for the release
  flow — merging into `main` is what fires the `post-merge` hook (`.claude/docs/release.md`).
  Do this at the *start* of the task, before editing files.
- **Messages are Japanese**, following the existing history: a concise `<type>: <要約>` subject
  (`feat:` / `fix:`, or a plain Japanese summary such as `リリース v0.14.0`), a blank line,
  then Japanese bullet points.
- **Multi-line messages via the Bash tool must use a Bash heredoc** — `git commit -F - <<'EOF'
  … EOF`, or repeated `-m`. ⚠ **Do NOT use PowerShell here-string syntax (`@'…'@`) there**:
  in Bash those are literal characters, so a stray `@` lands on the subject line and pushes the
  real subject to line 2. Fix with `git commit --amend -F - <<'EOF' … EOF`. From the PowerShell
  tool the `@'…'@` form *is* correct — match the syntax to the shell actually running.
- End every message with `Co-Authored-By: <model> <noreply@anthropic.com>`, naming **the model
  actually authoring the commit** (from the current environment), not one copied off the
  previous commit.
- Commit or push only when the user asks.

---

## Documentation maintenance

⚠ **Default to updating the owning `.claude/docs/*.md`, not this file.** Appending here out of
habit is exactly how CLAUDE.md reached 369KB.

Touch CLAUDE.md **only** when: a cross-cutting invariant changed, a source file was added /
removed / repurposed (architecture map), a new doc needs a routing row, a constant moved, or a
mirror pair appeared.

- **Single owner.** Never describe the same mechanism twice. The doc owning the file where the
  mechanism *lives* holds the text; every other doc gets a one-line link. (`serve.py` was once
  documented twice at 8KB apiece — that is what this rule prevents.)
- **Size guard: if CLAUDE.md exceeds ~60KB, detail has leaked back in.** Move it out.
- A new `.claude/docs/*.md` needs an `Owns:` / `Read before:` / `Related:` header and a routing
  row here.

## Maintenance reminder

At the end of every task, review whether the **owning `.claude/docs/*.md`**, this file, and
`README.md` still match reality (features, build steps, architecture). If anything has drifted,
update it as part of the same task before declaring the task complete.

Also review `samples/`: when a feature is added, changed, or removed, update the relevant sample
so it keeps demonstrating current behaviour. Keep samples concise — one focused file per feature
area, no duplicated content.

Cutting a release is **automated** by the `main`-branch `post-merge` hook: merging into `main`
auto-bumps the version in all three places and prepends a draft `## v<X.Y.Z>` section to
`HISTORY.md`; the installer build, commit and tag happen afterwards via `-Finalize` (no
auto-push). The merge writes only a draft, and `-Finalize` refuses while it is unreviewed — so
raw commit subjects cannot reach a user. Full flow: `.claude/docs/release.md`.

After updating any bundled third-party library, rerun `pwsh -File tools/collect-licenses.ps1`
to regenerate `assets/THIRD_PARTY_LICENSES.txt` before building the installer. The file is
git-ignored, so there is no commit step.
