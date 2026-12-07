# Review comments and the document health check

**Owns:** the `__review*` / `__health*` block of `assets/index.html`, `#review-panel` and `#review-modal`, the `savesidecar:` / `sidecarwatch:` / `checkcli:` IPC and the sidecar watcher in `src/main.rs`, the `--check` CLI mode, `samples/review.md` + `samples/review.review.yaml`, `tools/preview-harness/reviewcheck.py`, and the skill's `references/review.md`
**Read before:** touching any of the above, adding a new figure engine (its error box must join `__FIG_ERROR_SEL`), or changing what `--check` reports.
**Related:** preview-core.md (context menu, render loop), rust-host.md (watcher, `.mdx` repack), authoring-skill.md (the agent half), export.md

---

## Why it exists

The product question that produced this feature: a `.md` file is increasingly written by an
**AI agent**, and the reader's job has turned into "read it rendered, say what is wrong,
have the agent fix it". The loop is: **comment in the preview → the agent edits the
`.md` and resolves the comment → both files reload live**. Claude Code is the agent the
loop is designed for: the shipped skill carries the protocol in `references/review.md`.
The app itself never calls an AI service. The only contract is two files on disk.

## Storage: a sidecar, never the document

`<stem>.review.yaml` sits next to the document (`report.md` → `report.review.yaml`). The
schema is documented for the agent in the skill's `references/review.md`; that file is
the contract. Choices that are load-bearing:

- **The body text never goes into the `.md`.** HTML-comment markers in the source were the
  alternative (md-redline does this). They were rejected because every pipeline pass,
  the `data-line` fidelity rule (CLAUDE.md #5) and every source splice would have to
  learn to skip them.
- **The host derives the write path; the page never names it.** `savesidecar:{content}`
  carries content only. `sidecar_path_for(current_file)` in `src/main.rs` is the target,
  so the IPC cannot write an arbitrary path. The JS twin `__reviewSidecarPath()` is used
  only to *read* through `/userfile/`. ⚠ The two must agree (stem = name minus its last
  extension). This is an unchecked mirror.
- ⚠ **Not `savefile:`.** That arm posts `EditorSavedContent`, which would load the YAML as
  the document and push it into the paired editor.
- An empty `content` deletes the file, so a document with no comments leaves no sidecar.
- `.mdx`: the entry is the temp-dir `index.md`, so the sidecar lands in the temp dir and
  `SidecarSaved` calls `maybe_repack_mdx`. The comments therefore travel inside the
  bundle.
- **A sidecar that does not parse is never overwritten from the page.**
  `__review.error` blocks `__reviewSave()`. An agent's half-written or hand-broken file
  must not cost the reviewer their comments.

## Anchoring: line + quote + context, re-located on every render

A comment stores the `data-line` of the block where the selection *started*, the selected
text (`quote`), and up to `__REVIEW_CTX` (32) characters of `prefix` / `suffix`. All three
are **rendered text**, from `__reviewTextIndex()`, which skips `.katex-mathml` (KaTeX's
hidden twin would otherwise double every formula), `script`, `style` and the copy
buttons. `__reviewLocate()` scores every occurrence of the quote in every `[data-line]`
block, using three terms:
- context overlap × 1000;
- minus the distance in lines;
- plus 500 for the original line.

Context dominates, so a comment follows its text when lines are inserted above it. The
line term only breaks ties between identical contexts. No occurrence means **orphan**: the
comment is kept and listed under 「位置が見つからない」. It is never auto-deleted, because
"the agent rewrote that sentence" is the expected, successful case.

The paint is the **CSS Custom Highlight API** (`review-open` / `review-resolved` /
`review-focus`), the same API the Marp selection marker uses. This choice carries three
of the feature's guarantees:
- `#preview`'s DOM is never touched, so the `innerHTML` rebuild on every keystroke
  (CLAUDE.md #4) strands nothing. `__reviewRepaint()` simply runs again from
  `__reviewAfterRender()` at the end of both pipelines.
- No `cloneNode` export can carry a comment (the HTML export also strips `#review-panel`
  from its sidebar clone).
- `domdump.py` digests are unchanged. The one leak is **print**: `__beforePdfPrint()`
  prints the live page, so an `@media print` rule switches the highlights off.

## Writing a comment

The selection branch in `setupPreviewContextMenu()` runs **before** the
`__nativeMenuWins` fall-through, so a live selection gets the app's menu.
- ⚠ That menu must offer **Copy** itself. Taking the event removes WebView2's native
  menu, which was the only way to copy prose (preview-core.md).
- `__reviewSelectionTarget()` declines in four cases, so their native menus are kept:
  - media, `a[href]`, inputs and `[contenteditable]`;
  - a selection that does not contain the click target;
  - capture mode;
  - no `window.ipc`.

The dialog is a self-contained preview modal (own Esc, focus trap and backdrop click, the
markwhen-dialog pattern). The editor's three-place modal registration (CLAUDE.md #12)
does not apply, because nothing here runs in the editor window. `R` (`reviewPanel` in
localStorage) toggles the panel. In Marp, the selection highlighter clears the selection
about 2 s after mouse-up, so the right-click has to land inside that window (a documented
limit).

## External changes: a watcher of its own

`sidecarwatch:` is posted by `__reviewOnDocument()` whenever a *different* document
loads. Rust then re-targets a **dedicated** `RecommendedWatcher` on the document's
**folder**, non-recursive, whose handler keeps only events for the one target path.
- Why the folder: notify cannot watch a file that does not exist yet, and "the agent
  creates the sidecar" is the main case.
- Why its own watcher: putting the folder on the shared watcher would have sent every
  sibling file's events through the single-file / workspace routing in the main watcher
  thread.
- Self-writes are filtered against `SuppressedSaves` with `paths_equal`.
- The page debounces `__reviewOnSidecarChanged` by 250 ms, because one external save is
  several notify events.

## Health check

`__healthCollect()` reports six kinds of problem:

| Kind | What it catches |
|---|---|
| `figure` | an element matching `__FIG_ERROR_SEL` |
| `image` | an `<img>` that finished loading with `naturalWidth` 0 |
| `video` | a `<video>` with an error or `NETWORK_NO_SOURCE` |
| `link` | a local link target that 404s |
| `anchor` | an `#id` link with no element |
| `footnote` | a literal `[^x]` left in prose (marked leaves an undefined reference as text) |

- The `link` check is a one-byte ranged GET on `/userfile/`, so no new IPC was needed. The
  normal pipeline has already rewritten relative links to `file:///` URLs, so that scheme
  is unwrapped first.
- ⚠ **`__FIG_ERROR_SEL` is the single list of every engine's error box.** A new engine's
  box must be added there, or its failures are invisible to the panel *and* to `--check`.
  Mermaid's failure `<pre>` got a `mermaid-error` class for this.
- The panel recomputes 300 ms after each render, and again when an `<img>` / `<video>`
  fires `error` later.

`--check <out.json>` is `--export-html`'s twin. It has the same parts:
- a hidden window, with `window.__captureConfig = { scale: 1, check: true }` (the scale
  pins hold, the update check is skipped, and review comments are not loaded);
- the same watchdog (`HTML_EXPORT_WATCHDOG_MS`);
- the same argv refusals (exit code 2 before any window is created).

The run goes: `renderdone:` → `CheckStart` → `__healthCheckHeadless()`. That function
waits for TikZ and for the images to settle (up to 5 s), then posts `checkcli:{…}`.
Rust then writes the JSON pretty-printed and exits with one of three codes:

| Exit code | Meaning |
|---|---|
| `0` | no issues |
| `1` | issues were found and listed in the JSON |
| `2` | the check could not run |

⚠ The exe is a windowed app. A caller that needs the exit code must use
`Start-Process -Wait -PassThru`, because `&` returns immediately. The skill says so.

## Verification

`python tools/preview-harness/reviewcheck.py` covers the page half end to end. It
copies the sample to a temp folder first, because it rewrites the sidecar on disk. It
checks:
- the load and paint buckets;
- the selection menu, the add dialog and its YAML payload;
- resolve, and the two-step delete;
- re-location after lines move, and orphaning after the quote is rewritten;
- that a disk rewrite reloads the list;
- the refusal to overwrite a broken sidecar;
- that the export carries no panel;
- every kind of health-check issue, and the `checkcli:` report shape.

`cargo test sidecar` pins `sidecar_path_for`. The host's watcher and the `--check` exit
codes can only be seen by driving the real exe.
