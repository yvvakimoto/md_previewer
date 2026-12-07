# Responding to review comments

A reader reviews a document in md_previewer by selecting text and choosing
**「コメントを追加…」 / "Add comment…"**. The comments are stored **next to the
document**, never inside it:

```
report.md                ← the document (you edit this)
report.review.yaml       ← its review comments (you update status / reply)
```

The previewer watches both files. When you save either one, the open window reloads it,
so the reviewer sees your fix and your answer without doing anything.

## Schema

```yaml
version: 1
source: report.md
comments:
  - id: c-20261207-100000     # unique; never change it
    line: 19                  # 1-based source line of the block, at review time (a hint)
    quote: 前年比 30% 増        # the exact text the reviewer selected, as rendered
    prefix: 来期の売上は         # up to 32 chars of rendered text before the quote
    suffix: を見込む。           # up to 32 chars after it
    body: この数字の根拠を添えて   # the request
    author: reviewer          # who wrote the comment: reviewer | agent
    status: open              # open | resolved   ← the only two values
    reply: ""                 # your answer (optional until you resolve)
    created: '2026-12-07T10:00:00Z'
    srcHash: 1a2b3c4d         # hash of the .md at review time; leave it alone
```

`status`, `author` and the key names are **data read by the app**: never translate them.

`quote` is **rendered text**, not Markdown source. `**太字**` in the source appears as
`太字` in the quote, and a link appears as its label. To find a comment's place in the
source, search for the quote's words near `line`.

## Workflow

1. **Read** `<stem>.review.yaml` and list the comments with `status: open`. If the file
   does not exist, there are no comments.
2. **Fix the `.md`** for each open comment. Make the smallest edit that answers the request,
   and keep the rest of the document as it was.
3. **Update the comment**. In the same YAML file:
   - set `status: resolved`;
   - write a one- or two-sentence `reply` saying what you changed. If you decided **not**
     to change the text, say why. Write the reply in the comment's language.

   Leave `id`, `line`, `quote`, `prefix`, `suffix`, `created` and `srcHash` as they are.
   The previewer re-locates each comment by its quote. If your edit removed the quoted
   text, the comment moves to the panel's "position lost" group, which is expected for a
   resolved comment.
4. **Do not delete comments.** The reviewer deletes them in the app once they have read
   your reply. If a comment is unclear, leave it `open`, write the question in `reply`,
   and tell the user.
5. **Check the document** with the health check (below). Then summarise for the user:
   - how many comments you resolved;
   - any you left open, and why.

Keep the YAML valid. If the file stops parsing, the previewer shows an error and
**refuses to save comments** until it is fixed, so that the reviewer's comments are
never overwritten. A plain rewrite with any YAML library is fine; key order and the
leading comment line do not matter.

To add a comment of your own, for example a question to the reviewer, append an entry:
- `author: agent`, `status: open`;
- a new unique `id`;
- `quote` set to the exact rendered text it is about, and `line` set to that text's
  source line.

## Health check

`--check` renders the document headlessly and writes a JSON report. It lists:
- broken images and videos;
- links to `.md` or other files that do not exist;
- in-page `#anchor` links with no matching heading;
- undefined footnotes (`[^x]` with no definition);
- figures that failed to render (mermaid, TikZ, plotly, and so on).

Exit code `0` = no problems, `1` = problems listed in the report, `2` = could not run.

```powershell
$exe = (Get-Command md-previewer.exe -ErrorAction SilentlyContinue).Source
if (-not $exe) {
  $candidate = Join-Path $env:LOCALAPPDATA 'Programs\MdPreviewer\md-previewer.exe'
  if (Test-Path -LiteralPath $candidate) { $exe = $candidate }
}
if ($exe) {
  $out = Join-Path $env:TEMP 'mdp-check.json'
  $p = Start-Process -FilePath $exe -ArgumentList @('"report.md"', '--check', "`"$out`"") -Wait -PassThru
  "exit $($p.ExitCode)"; Get-Content -Raw $out
}
```

`Start-Process -Wait` matters: `md-previewer.exe` is a windowed app, so calling it with
`&` returns at once, before the exit code exists. Each entry in `issues` has:
- `kind`: `image`, `video`, `link`, `anchor`, `footnote` or `figure`;
- `line`: the source line of the block, `0` when unknown;
- `message`.

Fix what the report lists, or tell the user why an entry is intended. One example of an
intended entry is a link to a file that the user will add later.
