---
name: md-previewer-author
description: Author a Markdown document or a slide deck for this repo's md_previewer (a feature-rich Windows Markdown previewer). Use when the user wants to write/draft/generate a `.md` document, notes, a report, a technical doc, or slides/a deck/a presentation (プレゼン/スライド/資料) — especially in this md_previewer project. The skill first decides whether to lean on the previewer's rich extensions (Marp slides, fenced-div columns/alignment, inline styled spans, footnotes, definition lists, mermaid, markwhen timelines, csv/tsv, plotly, abc music, TikZ/commutative diagrams, geometry and Feynman figures, KaTeX math, image sizing, video/YouTube embeds, vertical-writing) or stay within portable standard Markdown, then writes the file. Also use to address/resolve review comments on a .md (the .review.yaml next to it; レビューコメントに対応して) or to check a doc for broken links and figures. Do NOT use for editing the previewer's source code or for non-Markdown deliverables (.docx/.pptx/.pdf/.xlsx).
---

# md_previewer authoring

Write a Markdown document or slide deck that renders well in **this repo's md_previewer**.
The previewer supports CommonMark + GFM plus many extensions; this skill helps you decide
how much of that to use, then produces a clean `.md` file.

> **Review comments instead of a new document?** If the user asks you to address the review
> comments on an existing `.md`, or a `<stem>.review.yaml` file sits next to it with open
> comments, follow `references/review.md`. Skip Steps 1–2 and edit the document in place.

## Step 1 — Decide the mode, state it, proceed

Before writing, pick **target mode** and **format**, state your choice in one line with a
short rationale, then write. Switch if the user asks.

**Target mode — full features vs standard Markdown:**

- **Standard / portable Markdown** when the output is for GitHub, a PR, a README, another
  Markdown renderer, or the user explicitly asks for plain/portable/普通の Markdown. Stay
  within CommonMark + GFM only: headings, lists, tables, fenced code, links, images,
  blockquotes, task lists. No `:::` divs, no `[x]{...}` spans, no Marp, no custom blocks.
- **Full previewer features** when the user is clearly writing *for this previewer*: they
  mention slides/Marp, ask for diagrams, charts, math, columns, styling, vertical writing,
  reference the previewer/this project, or the content obviously benefits — tabular data →
  `csv`/`tsv` or `plotly`, a process/architecture → `mermaid`, formulas → KaTeX, a
  presentation → Marp.
- When genuinely ambiguous, default to **standard Markdown** (portable, degrades cleanly)
  and mention the richer features are available on request.

**Format — slides vs document (only relevant in full-feature mode):**

- **Marp deck** (`marp: true` front-matter) when the user says slides / deck / presentation
  / プレゼン / スライド / 発表資料, or the content is inherently presentation-shaped (short
  punchy points, one idea per screen). See `references/marp-slides.md`.
- **Flowing document** otherwise. See `references/features.md`.

Example opening line to the user:
> *Writing a Marp slide deck using full previewer features (you asked for slides on this previewer). Say the word if you'd rather have a plain document or portable Markdown.*

## Step 2 — Write the content

- Read the relevant reference for exact syntax:
  - `references/features.md` — all normal-pipeline extensions (fenced divs, inline spans,
    footnotes, definition lists, ruby/振り仮名, mermaid, markwhen, csv/tsv, plotly, abc,
    tikz/tikzcd, kataskeve/kataskeve3d, feynman, model3d (3D mesh files), linkcard
    (OGP link cards), KaTeX,
    image sizing, video/YouTube,
    blockquote attribution, soft-break rules, cross-file links, workspace `_toc.md`,
    `confidential:`/`watermark:` front-matter, PDF page breaks, `.mdx` bundles).
  - `references/marp-slides.md` — Marp deck authoring (front-matter, separators, `_class`
    layouts, columns, per-slide footnotes, themes, view modes).
- Canonical worked examples are **bundled with this skill** under `samples/` (e.g.
  `samples/marp.md`, `samples/alignment.md`, `samples/inline-style.md`, `samples/ruby.md`,
  `samples/plotly.md`, `samples/deflist.md`, `samples/markwhen.md`, `samples/tikzcd.md`,
  `samples/kataskeve.md`, `samples/feynman.md`, `samples/model3d.md`,
  `samples/confidential.md`, `samples/pagebreak.md`,
  `samples/footnotes.md`, `samples/math.md`, plus `samples/workspace/` and the
  `samples/data/` CSVs the plotly example reads). Paths are relative to this skill
  directory, so they resolve even when the skill is used outside the md_previewer repo.
  Read them when unsure how a feature reads in practice; don't blindly copy — produce
  content for the user's actual topic.
- Use a feature because it *fits the content*, not to show it off. A clean standard-Markdown
  doc is better than one stuffed with unused extensions.

## Conventions (always)

- **Match the language of the request and surrounding document.** Write Japanese content
  for a Japanese request (and when the existing doc/workspace is in Japanese); write English
  for an English request. When the request and the existing content disagree, follow the
  request.
- **CJK soft-breaks.** A single newline inside a paragraph is a *soft break*: between CJK
  characters it joins with no space, at a CJK↔Latin boundary it keeps one space, and
  between Latin words it joins with a space (the previewer uses `breaks: false`). Separate
  paragraphs with a blank line; use two trailing spaces or a trailing `\` only when you
  truly want a hard line break.
- **Save to a `.md` file.** Use the filename the user gives; otherwise derive a short
  descriptive name and tell them the path. Skip the file only if the user clearly wants the
  content inline in chat.
- **External assets must exist.** `plotly` blocks reference an external `.csv`/`.tsv` by
  `file:` (path relative to the `.md`); images/videos resolve relative to the `.md` too. If
  you reference data/media that doesn't exist yet, create a small placeholder file or tell
  the user what to drop in alongside the `.md`.
- **Stay within documented features.** Do not invent syntax. If unsure a construct is
  supported, fall back to standard Markdown rather than guessing.
- **Don't fight the previewer.** Avoid raw HTML except where the references say it's needed;
  the previewer's extensions cover most styling needs without it.

## Step 3 — Verify

After writing, re-read the file and confirm it is structurally sound: Marp front-matter (if
any) is the very first block; fenced divs are balanced (`:::` opens and closes); `+++` only
appears inside a `columns`/`split` context; code fences are closed; KaTeX `$`/`$$` are
balanced; referenced images/data/media paths exist relative to the `.md`.

### Marp decks — check the rendered layout and self-correct (do this)

A Marp slide is a fixed 1280×720 box, so **overflow is the main failure mode**: too many
bullets / too much text / an oversized figure makes the body spill past the slide. The
previewer auto-shrinks an overflowing body down to a 0.5 floor, but past that the content is
clipped/scrolled — which looks broken in an exported deck. The previewer has a **headless
PNG-capture mode** built exactly so you can *see* your own slides and fix them without a human
in the loop. **After authoring a Marp deck, run it** — but first figure out which of these two
contexts you're in, since this skill is used both inside the md_previewer source repo and (via
the installer) on machines that only have the installed app:

- **Inside the md_previewer repo** (a `tools/preview-harness/shoot.py` exists at the repo root
  above your working directory): use the build-free harness, or `cargo run` for the byte-exact
  WebView2 path.

  ```powershell
  python tools/preview-harness/shoot.py <deck.md> --out <outdir> [--slides 3,5-7] [--scale 1]
  # byte-exact WebView2 alternative (needs a built assets/ tree — see the repo's build.ps1):
  cargo run --release -- <deck.md> --export-png <outdir>
  ```

  `shoot.py` renders the deck in a **real headless browser** (Playwright + system Edge/Chrome
  — no `cargo build`, no `playwright install`) and writes the **same** `slide-NN.png` +
  `layout.json`. Prefer it for quick iteration.

- **Everywhere else** (a normal project, no md_previewer checkout): `md-previewer.exe` is
  **not on PATH** — the installer places it under `%LOCALAPPDATA%\Programs\MdPreviewer\`
  (per-user, the default) or `%ProgramFiles%\MdPreviewer\` (all-users), with no PATH or App
  Paths registration, so the bare command name will not resolve. Locate the installed
  executable at runtime instead:

  ```powershell
  $exe = (Get-Command md-previewer.exe -ErrorAction SilentlyContinue).Source
  if (-not $exe) {
    $exe = @(
      (Join-Path $env:LOCALAPPDATA 'Programs\MdPreviewer\md-previewer.exe'),
      (Join-Path $env:ProgramFiles 'MdPreviewer\md-previewer.exe')
    ) | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
  }
  if ($exe) {
    & $exe <deck.md> --export-png <outdir>
  }
  ```

  If `$exe` is still empty, no build or install was found — skip PNG verification and rely on
  the structural re-read at the top of this step instead of guessing at a path.

Either command writes one `slide-NN.png` per slide plus a `layout.json`, then exits. Then:

1. **Read `<outdir>/layout.json` first** (cheap, deterministic). Each slide entry has
   `overflow` (body exceeded the box), `scale` (applied autofit factor; `<1` = it had to
   shrink), and **`flooredAtMin: true`** = even at the 0.5 floor it still overflows — the
   definite "this slide is broken, fix it" signal. Also treat a low `scale` (e.g. `< 0.7`) as
   "cramped, probably worth splitting."
2. **Read the PNGs for the flagged slides** (and spot-check a couple of others) to judge what
   metrics can't: awkward wrapping, an undersized diagram, poor balance, text collisions.
3. **Fix the Markdown** — split a dense slide into two, cut words, shorten bullets, resize a
   figure (`![alt|600](img.png)`), or move detail into speaker content — then re-run
   `--export-png` and repeat until no slide is `flooredAtMin` (and ideally none is badly
   cramped).

Useful flags: `--slides 3,5-7` to re-capture only the slides you just changed; and for image
size, `--png-scale 1` (`--export-png`) / `--scale 1` (`shoot.py`) — default 2× is crisper for
reading fine text.

For a **flowing (non-Marp) document**, both commands write a single `page.png` capturing the
full `#preview` column (the earlier blank-tail on tall docs — an overflow clip, not mermaid —
is fixed). `shoot.py` is the reliable choice for plain docs in the repo; otherwise the
structural re-read above or the GUI below also works.

### Confirm it renders in the GUI (optional, heavier)

Launches a real window (also needs the built `assets/` tree) — repo-only; outside the repo,
launch the installed `md-previewer.exe` found above directly instead:

```powershell
cargo run --release -- <path-to-file.md>
```
