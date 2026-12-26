#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fs;
use std::env;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    window::WindowBuilder,
};
use wry::webview::WebViewBuilder;
use wry::http::Response;
use serde::{Deserialize, Serialize};
use notify::{Watcher, RecursiveMode, RecommendedWatcher, recommended_watcher};
use regex::Regex;
use std::collections::{HashMap, HashSet};

#[cfg(windows)]
mod cdp_win;
mod clipboard_win;
mod editor_registry;
#[cfg(windows)]
mod fonts_win;
#[cfg(windows)]
mod http_win;
mod ime_win;
mod inspector_registry;
mod linkcard;
mod mdx;
#[cfg(windows)]
mod pdf_win;
#[cfg(windows)]
mod png_win;
mod updater;
use editor_registry::EditorRegistry;
use inspector_registry::InspectorRegistry;

// Path to a markdown file currently being viewed. Wrapped in Arc<Mutex>
// for sharing between the event loop, IPC handler, and file watcher.
pub(crate) type CurrentFile = Arc<Mutex<Option<PathBuf>>>;

#[derive(Serialize, Deserialize)]
struct FileData {
    filename: String,
    filepath: String,
    /// The markdown the webview renders. Local images used to be inlined here as
    /// base64; they are now served lazily through the `/userfile/` protocol route
    /// instead (see `.claude/docs/preview-files-media.md`), so this equals `raw`.
    content: String,
    /// The canonical source markdown. Kept as a separate channel — the webview
    /// holds it as `currentMarkdownRaw` and it is what any host-bound save
    /// (e.g. the Marp theme picker's `savefile:`) writes back to disk, so a
    /// future display-only rewrite of `content` can never leak into the `.md`.
    raw: String,
}

#[derive(Serialize, Clone, Debug)]
struct HeadingEntry {
    level: u8,
    text: String,
    slug: String,
}

#[derive(Serialize, Clone, Debug)]
struct TocNode {
    kind: String, // "file" or "dir"
    name: String,
    #[serde(rename = "relPath")]
    rel_path: String,
    #[serde(rename = "absPath")]
    abs_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    children: Option<Vec<TocNode>>,
    // File-only: the document's h1 title (first h1 in the source) and the full
    // list of headings used to build the foldable sub-tree in the sidebar.
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    headings: Vec<HeadingEntry>,
}

#[derive(Serialize, Clone, Debug)]
struct Workspace {
    root: String,
    tree: Vec<TocNode>,
    #[serde(rename = "fromToc")]
    from_toc: bool,
    #[serde(rename = "firstFile", skip_serializing_if = "Option::is_none")]
    first_file: Option<String>,
}

#[derive(Debug, Clone)]
enum CustomEvent {
    FileChanged(PathBuf),
    OpenFile(PathBuf),
    OpenDirectory(PathBuf),
    OpenImage(PathBuf),
    DirectoryChanged,
    ToggleFullscreen,
    // Editor window lifecycle.
    OpenEditorWindow { line: u32 },
    // Mermaid inspector window (src/inspector_registry.rs). `json` is the
    // already-validated payload, `file` its document path (for the title).
    OpenInspectorWindow { json: String, file: String },
    InspectorCloseRequested,
    EditorCloseRequested,
    // The editor JS answered the "save before closing?" dialog that a close
    // gesture put up (`EditorRegistry::request_close_confirm`). `close` is false
    // for Cancel; `quit_app` is true when the gesture was the preview window's
    // own close, i.e. the whole app was on its way out.
    EditorCloseDecision { close: bool, quit_app: bool },
    // Editor → preview: cursor moved to line.
    EditorCursorMoved { line: u32 },
    // Editor saved file → tell preview to re-render from in-memory content
    // without touching disk again.
    EditorSavedContent { path: PathBuf, content: String },
    // Editor live (unsaved) content → re-render preview without disk write,
    // and re-anchor scroll to cursor `line`.
    EditorLiveContent { path: PathBuf, content: String, line: u32 },
    // OS IME open-status changed for the editor window. Posted by the polling
    // thread spawned alongside the editor; main loop pushes the bool down to
    // the editor JS (`window.__setImeOpen`) so it can tint the cursor.
    EditorImeStatus(bool),
    // Preview JS reports an external CSV/TSV file referenced by a `plotly`
    // block. Main loop adds it to the filesystem watcher so live-edits in
    // the CSV trigger a re-render. CsvWatchReset is fired at the start of
    // every render to flush the prior set.
    CsvWatch(PathBuf),
    CsvWatchReset,
    // Preview JS reports the full set of local files its rendered DOM references
    // (images, videos) — posted only when the set changed. Main loop diffs it
    // against the current watches. When one changes on disk the watcher thread
    // sends AssetChanged and the preview re-renders from memory with a cache-busted
    // URL (`window.__onAssetChanged`).
    AssetWatchSet(Vec<PathBuf>),
    AssetChanged,
    // F5 / Ctrl+R in the preview: re-read the current document from disk
    // (the `.mdx` archive when one is open) exactly as an external save would.
    ReloadRequested,
    // PDF export: print the document currently in the webview to `PathBuf`
    // via WebView2's CDP `Page.printToPDF` (see `pdf_win`). PdfExportDone is
    // posted from the async completion handler so the preview can toast.
    // PrintPdf stashes the target path and asks the preview to rasterize any
    // <video> to its chosen frame (`__beforePdfPrint`); the JS posts
    // `pdfprintready:` when the DOM is ready → PrintPdfNow runs the actual print.
    // That ack carries the paper size the preview laid itself out for, in CSS px
    // (a Marp deck reports its slide box so one slide fills one page); `None`
    // means "no preference" and keeps the A4 default.
    PrintPdf(PathBuf),
    PrintPdfNow { page_px: Option<(f64, f64)> },
    PdfExportDone { ok: bool, path: PathBuf },
    // A single rendered figure (mermaid / tikz / kataskeve / model3d / …) was
    // right-clicked and saved via the `savefigure:` IPC. The worker thread runs
    // the Save dialog and writes the bytes; this comes back so the preview can
    // toast. Only posted once a path was actually chosen — cancelling the dialog
    // sends nothing, so the user sees no message for their own cancel.
    FigureSaveDone { ok: bool, name: String },
    // The same right-click menu's 「SVG / PNG としてコピー」 (`copyfigure:` IPC):
    // the worker thread wrote the clipboard. Always posted — there is no dialog
    // to cancel, so silence would only ever mean a lost message.
    FigureCopyDone { ok: bool },
    // A ```linkcard fence's metadata (`linkcard:` IPC). The worker thread ran
    // `linkcard::resolve`; `url` echoes the request (several are in flight at
    // once) and `json` is the serialized `linkcard::Meta`. Always posted.
    LinkCardDone { url: String, json: String },
    // Every figure in the document was saved at once via the `savefigures:` IPC
    // (right-click on empty preview space). One folder dialog, N files, one
    // result: `failed` already carries the figures the webview could not
    // serialize, so a single toast can report the whole batch. Cancelling the
    // folder dialog sends nothing, exactly like `FigureSaveDone`.
    FiguresSaveDone { saved: usize, failed: usize },
    // PNG capture (headless `--export-png` mode). The preview JS posts
    // `renderdone:` once the initial render (incl. async Marp/mermaid/KaTeX)
    // settles → CaptureStart initializes the capture loop. For each target
    // slide the JS posts `captureready:` with the clip rect + layout metrics →
    // CaptureReady runs CDP `Page.captureScreenshot` (see `png_win`).
    // CaptureDone is posted from the async completion handler; the loop then
    // advances to the next slide, or writes `layout.json` and exits.
    CaptureStart { marp: bool, slides: usize },
    CaptureReady { index: usize, clip: CaptureClip, layout: Option<SlideLayout> },
    CaptureDone { index: usize, ok: bool },
    // Headless `--export-html <out.html>`. `renderdone:` → HtmlExportStart asks
    // the preview to build the artifact (`__exportHtmlHeadless`); the
    // `exporthtmlcli:` answer is written on the IPC thread → HtmlExportDone
    // exits with 0 / 1. The watchdog posts HtmlExportDone{ok:false} too, so a
    // render that never settles cannot leave a hidden process behind.
    HtmlExportStart,
    HtmlExportDone { ok: bool },
    // Review comments (`.claude/docs/preview-review.md`). `savesidecar:` wrote
    // `<stem>.review.yaml` on the IPC thread → SidecarSaved lets the loop repack
    // an `.mdx` and answer the preview. `sidecarwatch:` (sent after every
    // document load) → SidecarWatch re-targets the dedicated sidecar watcher;
    // its handler posts SidecarChanged when someone else (an agent) rewrites,
    // creates or deletes the file.
    SidecarSaved { path: PathBuf, ok: bool },
    SidecarWatch,
    SidecarChanged,
    // Headless `--check <out.json>`: the same hidden-window shape as
    // `--export-html`. `renderdone:` → CheckStart asks the preview for its
    // health report (`__healthCheckHeadless`); the `checkcli:` answer is
    // written on the IPC thread → CheckDone exits with `code`
    // (0 clean, 1 problems found, 2 could not run).
    CheckStart,
    CheckDone { code: i32 },
    // Auto-update (see `updater`). The background check — kicked off only after
    // the first render, see StartUpdateCheck — found a newer version upstream
    // (GitHub Releases by default, or an internal share) → show the preview's
    // update banner. QuitForUpdate exits the app after the silent installer has
    // been launched so the running exe unlocks for in-place replacement.
    UpdateAvailable { version: String, notes: String },
    QuitForUpdate,
    // The user pressed "今すぐ更新" while the installer was still downloading.
    // The install is reserved; this only tells the banner to say so.
    UpdateInstallPending,
    // The install the user asked for cannot happen: the installer download
    // failed, or launching it did. Only ever posted when someone is actually
    // waiting on it, so the banner can put its button back rather than sit on
    // "更新中…" forever.
    UpdateInstallFailed,
    // Content-first update trigger. Posted either by the preview's `renderdone:`
    // IPC (the normal path — the document is on screen, so share I/O can no
    // longer delay it) or by the startup watchdog for a page that never reports
    // render-done. Whichever arrives first wins; the loop ignores the other.
    // `watchdog` distinguishes them in the log only.
    StartUpdateCheck { watchdog: bool },
}

/// CLI `--export-png` configuration, parsed from argv in `main()`.
#[derive(Clone, Debug)]
struct CaptureConfig {
    out_dir: PathBuf,
    /// 1-based slide spec like "1,3,5-7"; None = all slides. Marp only.
    slides_spec: Option<String>,
    /// Screenshot zoom factor (CDP clip.scale). Default 2.0.
    scale: f64,
}

/// Screenshot region reported by the preview JS (`captureready:`), in CSS px.
#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
struct CaptureClip {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// Per-slide layout metrics reported by the preview JS (from `fitMarpSlides()`),
/// written into `layout.json`. `file` is filled in by the host after capture.
#[derive(Serialize, Deserialize, Clone, Debug)]
struct SlideLayout {
    // Filled in by the host after capture (JS doesn't send these two).
    #[serde(default)]
    index: usize,
    #[serde(default)]
    file: String,
    overflow: bool,
    scale: f64,
    #[serde(rename = "flooredAtMin")]
    floored_at_min: bool,
    #[serde(rename = "contentH")]
    content_h: f64,
    avail: f64,
}

/// Live capture-loop progress, initialized on `CaptureStart`.
struct CaptureState {
    out_dir: PathBuf,
    scale: f64,
    marp: bool,
    /// 0-based slide indices to capture, in output order.
    indices: Vec<usize>,
    /// Position within `indices` currently being captured.
    cursor: usize,
    /// Collected per-slide metrics (Marp only), written to `layout.json`.
    layouts: Vec<SlideLayout>,
}

/// Resolve a 1-based `--slides` spec ("1,3,5-7") against `count` slides into a
/// deduped, order-preserving list of 0-based indices. None/empty → all slides.
/// Out-of-range values are silently dropped.
fn parse_slides_spec(spec: &Option<String>, count: usize) -> Vec<usize> {
    let spec = match spec {
        Some(s) if !s.trim().is_empty() => s,
        _ => return (0..count).collect(),
    };
    let mut out: Vec<usize> = Vec::new();
    let mut seen: HashSet<usize> = HashSet::new();
    let push = |n: usize, out: &mut Vec<usize>, seen: &mut HashSet<usize>| {
        if n >= 1 && n <= count {
            let idx = n - 1;
            if seen.insert(idx) {
                out.push(idx);
            }
        }
    };
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((a, b)) = part.split_once('-') {
            if let (Ok(a), Ok(b)) = (a.trim().parse::<usize>(), b.trim().parse::<usize>()) {
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                for n in lo..=hi {
                    push(n, &mut out, &mut seen);
                }
            }
        } else if let Ok(n) = part.parse::<usize>() {
            push(n, &mut out, &mut seen);
        }
    }
    out
}

/// Output filename for a captured slide: `slide-NN.png` (Marp, 1-based) or
/// `page.png` (a non-Marp full-page capture).
fn slide_png_name(marp: bool, index: usize) -> String {
    if marp {
        format!("slide-{:02}.png", index + 1)
    } else {
        "page.png".to_string()
    }
}

const APP_NAME: &str = "Markdown Previewer";

/// How long after the webview is built to force the update check if the preview
/// never posts `renderdone:` — a JS error before the signal, a hung render, or
/// simply no file to open (the drop zone renders nothing). Deliberately
/// generous: a big Marp deck with mermaid can legitimately take a few seconds,
/// and losing this race only means the check overlaps the tail of that render.
/// Do not drop below ~3s.
const UPDATE_WATCHDOG_MS: u64 = 5_000;

/// Upper bound on a whole `--export-html` run. Generous: the page itself waits
/// up to ~35 s for tikz before building the artifact.
const HTML_EXPORT_WATCHDOG_MS: u64 = 120_000;

// Forensic log written next to the exe. Truncated on each launch. Used to
// diagnose "works in target/release, broken when copied" reports — release
// builds run under windows_subsystem="windows", so eprintln! is swallowed.
static DBG_LOG: OnceLock<Mutex<Option<fs::File>>> = OnceLock::new();
/// Set once in `dbg_log_init` so every line can carry `[+Nms]`. Without it a
/// "startup stalled" report is unmeasurable — the ordering of the lines is
/// visible but not the gaps between them, which is exactly what such a report
/// is about. Nothing parses this file, so the format is ours to choose.
static DBG_START: OnceLock<std::time::Instant> = OnceLock::new();

/// Can this process create files in `dir`? Probed by actually creating (and
/// removing) a file: ACLs, read-only media and UAC all answer the same way, and
/// no metadata check covers every one of them.
fn dir_is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".mdp-write-probe-{}", std::process::id()));
    match fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(f) => {
            drop(f);
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Where this process keeps the files it writes for itself: the log and the
/// WebView2 user data folder (`md-previewer.exe.WebView2`, which holds every
/// `localStorage` setting).
///
/// A per-user install (`%LOCALAPPDATA%\Programs\MdPreviewer`) and a dev build can
/// write next to the exe, and keep doing so — moving the folder would silently
/// reset every existing user's settings. An all-users install lives under
/// `Program Files`, which a normal user cannot write; there WebView2 cannot
/// create its default folder next to the exe and the window never appears. So
/// fall back to a per-user `%LOCALAPPDATA%\MdPreviewer`, which also keeps each
/// user's settings their own.
fn runtime_data_dir(exe_dir: &Path, writable: bool, local_app_data: Option<PathBuf>) -> PathBuf {
    if writable {
        return exe_dir.to_path_buf();
    }
    match local_app_data {
        Some(base) => base.join("MdPreviewer"),
        None => env::temp_dir().join("MdPreviewer"),
    }
}

fn dbg_log_init(data_dir: &Path) {
    let path = data_dir.join("md-previewer.log");
    let file = fs::File::create(&path).ok();
    let _ = DBG_START.set(std::time::Instant::now());
    let _ = DBG_LOG.set(Mutex::new(file));
}

pub(crate) fn dbg_log_write(msg: &str) {
    if let Some(lock) = DBG_LOG.get() {
        if let Ok(mut guard) = lock.lock() {
            if let Some(f) = guard.as_mut() {
                let elapsed = DBG_START
                    .get()
                    .map(|t| t.elapsed().as_millis())
                    .unwrap_or(0);
                let _ = writeln!(f, "[+{:>6}ms] {}", elapsed, msg);
                let _ = f.flush();
            }
        }
    }
}

macro_rules! dbg_log {
    ($($arg:tt)*) => { dbg_log_write(&format!($($arg)*)) };
}

fn format_title(filename: Option<&str>) -> String {
    match filename {
        Some(name) if !name.is_empty() => format!("{} — {}", name, APP_NAME),
        _ => APP_NAME.to_string(),
    }
}

// Thread-safe storage for the current markdown file's parent directory
pub(crate) type CurrentDir = Arc<Mutex<Option<PathBuf>>>;

/// Paths we wrote ourselves, whose next `notify` event must be ignored so a save
/// does not bounce back as an external change and re-render (or loop).
pub(crate) type SuppressedSaves = Arc<Mutex<HashSet<PathBuf>>>;

/// How long a self-written path stays suppressed. A safety net rather than a
/// handshake: if the watcher event never arrives, the entry simply expires.
const SAVE_SUPPRESS_MS: u64 = 1500;

/// Mark `path` as self-written and schedule the mark's removal on a detached
/// thread. Idempotent and non-blocking; call it *before* writing so the watcher
/// can never observe a partial write.
pub(crate) fn suppress_watcher(path: &Path, suppressed: &SuppressedSaves) {
    suppressed.lock().unwrap().insert(path.to_path_buf());
    let suppressed = suppressed.clone();
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(SAVE_SUPPRESS_MS));
        suppressed.lock().unwrap().remove(&path);
    });
}

/// [`suppress_watcher`] followed by `fs::write`. Returns the write's result
/// unchanged so each caller keeps its own error message and follow-up work.
pub(crate) fn write_suppressed(
    path: &Path,
    content: &[u8],
    suppressed: &SuppressedSaves,
) -> std::io::Result<()> {
    suppress_watcher(path, suppressed);
    fs::write(path, content)
}

/// Parent directory of the currently-previewed file, if any. Used to seed native
/// Save-As dialogs and to resolve document-relative paths off the IPC thread.
fn current_file_dir(current_file: &CurrentFile) -> Option<PathBuf> {
    current_file
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

/// Apply `dir` as the dialog's starting directory when one is known.
fn with_initial_dir(dialog: rfd::FileDialog, dir: Option<PathBuf>) -> rfd::FileDialog {
    match dir {
        Some(d) => dialog.set_directory(d),
        None => dialog,
    }
}

/// Build `if (typeof window.<f> === 'function') { window.<f>(<args…>); }`.
///
/// The guard matters because the host can push before `index.html`'s script has
/// run. `args` are already-serialized JS expressions (`serde_json` output, or a
/// number / bool rendered with `to_string()`) and are inserted verbatim — this
/// does no escaping, so never pass unsanitized text.
pub(crate) fn js_call(f: &str, args: &[&str]) -> String {
    format!(
        "if (typeof window.{f} === 'function') {{ window.{f}({}); }}",
        args.join(", ")
    )
}

/// [`js_call`] + `evaluate_script`, discarding the always-ignored result. Takes
/// `&WebView` (not the `Arc<Mutex<…>>`) so both the preview and the editor
/// registry can use it after their own locking.
pub(crate) fn eval_js_fn(webview: &wry::webview::WebView, f: &str, args: &[&str]) {
    let _ = webview.evaluate_script(&js_call(f, args));
}

/// Tell the preview there is no longer an editor cursor, so the opt-in
/// cursor-block tint clears. `applyEditorCursor(0)` is that contract — line 0 is
/// not a line, so it clears without scrolling.
///
/// Called from every gesture that destroys the editor window. ⚠ It takes the
/// `Arc<Mutex<…>>` and scopes the guard itself: every call site goes on to call
/// `load_and_render`, which locks internally, and a guard still held there would
/// deadlock the single-threaded event loop.
/// ⚠ wry 0.24 maps `with_hotkeys_zoom(false)` onto BOTH `IsZoomControlEnabled`
/// and `IsPinchZoomEnabled`, and with pinch disabled WebView2 drops a touchpad
/// pinch before the page ever sees it — measured over CDP
/// (`Input.synthesizePinchGesture`): zero wheel events. Re-enabling pinch alone
/// makes Chromium deliver it as a cancelable Ctrl+wheel. Every page that calls
/// this MUST `preventDefault` every Ctrl+wheel document-wide (and block
/// touchscreen pinch with `touch-action`), or a pinch page-scales the whole UI.
/// Ctrl +/-/0 stay off: IsZoomControlEnabled is untouched. Used by the preview
/// and the Mermaid inspector.
#[cfg(windows)]
pub(crate) fn enable_touchpad_pinch(webview: &wry::webview::WebView) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings5;
    use windows::core::Interface;
    use wry::webview::WebviewExtWindows;
    let result = unsafe {
        webview
            .controller()
            .CoreWebView2()
            .and_then(|core| core.Settings())
            .and_then(|settings| settings.cast::<ICoreWebView2Settings5>())
            .and_then(|s5| s5.SetIsPinchZoomEnabled(true))
    };
    if let Err(e) = result {
        eprintln!("could not enable touchpad pinch: {}", e);
    }
}

/// The inspector window went away: tell the preview to stop posting
/// `inspector:update:` for the block it was following.
fn stop_inspector_follow(webview: &Arc<Mutex<wry::webview::WebView>>) {
    if let Ok(wv) = webview.lock() {
        eval_js_fn(&wv, "__inspectorTarget", &["null"]);
    }
}

fn clear_editor_cursor(webview: &Arc<Mutex<wry::webview::WebView>>) {
    if let Ok(wv) = webview.lock() {
        eval_js_fn(&wv, "applyEditorCursor", &["0"]);
    }
}

/// Serialize a [`FileData`] and wrap it in the guarded `loadFileFromRust(...)`
/// call — the one step every render path shares. `raw` is set equal to
/// `content`; the two stay distinct fields so the webview's save channel
/// (`currentMarkdownRaw` → `savefile:`) keeps its own source of truth.
///
/// Callers keep what actually differs between them: where the content came
/// from, and whether they also set the title / `current_file` / `current_dir`
/// or push to the paired editor.
fn build_load_file_script(filename: &str, filepath: &str, content: &str) -> String {
    let file_data = FileData {
        filename: filename.to_string(),
        filepath: filepath.to_string(),
        content: content.to_string(),
        raw: content.to_string(),
    };
    let json = serde_json::to_string(&file_data).unwrap_or_else(|_| "null".into());
    js_call("loadFileFromRust", &[&json])
}

// Compare two filesystem paths for equality. Case-insensitive on Windows
// to match the OS, so editors using a different drive-letter case still match.
pub(crate) fn paths_equal(a: &Path, b: &Path) -> bool {
    let na = a.to_string_lossy().to_lowercase().replace('/', "\\");
    let nb = b.to_string_lossy().to_lowercase().replace('/', "\\");
    na == nb
}

/// Fold `.` / `..` out of a path without touching the disk (the file may not
/// exist yet, and `canonicalize` would add a `\\?\` prefix `paths_equal` cannot
/// match against notify's event paths). A `..` above the root is dropped.
fn normalize_lexically(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => { out.pop(); }
            other => out.push(other),
        }
    }
    out
}

/// Resolve a referenced-file path reported by the preview (`assetwatch:`): an
/// absolute path as-is, a relative one against the document's directory, both
/// with `..` folded. `None` when it is relative and no document is open.
fn resolve_asset_path(raw: &str, doc_dir: Option<&Path>) -> Option<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let p = PathBuf::from(raw.replace('/', std::path::MAIN_SEPARATOR_STR));
    let abs = if p.is_absolute() { p } else { doc_dir?.join(p) };
    Some(normalize_lexically(&abs))
}

/// The review-comment sidecar of `doc`: `<stem>.review.yaml` in the same
/// folder (`report.md` → `report.review.yaml`). The preview never names this
/// path — the host derives it from the open document, so a `savesidecar:`
/// payload can only ever write this one file. `None` when `doc` has no stem.
fn sidecar_path_for(doc: &Path) -> Option<PathBuf> {
    let stem = doc.file_stem()?.to_str()?;
    if stem.is_empty() {
        return None;
    }
    let name = format!("{stem}.review.yaml");
    Some(match doc.parent() {
        Some(dir) => dir.join(name),
        None => PathBuf::from(name),
    })
}

/// Does `p` lie inside `root` (or equal it)? Case-insensitive like [`paths_equal`].
/// Used to skip a per-file watch for a referenced file the workspace's recursive
/// root watch already covers.
fn path_is_under(p: &Path, root: &Path) -> bool {
    let np = p.to_string_lossy().to_lowercase().replace('/', "\\");
    let mut nr = root.to_string_lossy().to_lowercase().replace('/', "\\");
    if np == nr {
        return true;
    }
    if !nr.ends_with('\\') {
        nr.push('\\');
    }
    np.starts_with(&nr)
}

/// Is a notify event path one of the preview's referenced files (and not the
/// document itself, nor a plotly/model3d file — those already re-render from disk
/// through `FileChanged`)? Then the preview must re-fetch it: `AssetChanged`.
fn is_changed_asset(p: &Path, assets: &HashSet<PathBuf>, active: Option<&Path>, csvs: &HashSet<PathBuf>) -> bool {
    if active.map_or(false, |a| paths_equal(p, a)) {
        return false;
    }
    if csvs.iter().any(|c| paths_equal(p, c)) {
        return false;
    }
    assets.iter().any(|a| paths_equal(p, a))
}

/// Format a file's mtime as an RFC 7231 IMF-fixdate (`Sun, 06 Nov 1994 08:49:37 GMT`),
/// the format an HTTP `Last-Modified` header takes. Hand-rolled from the Unix
/// timestamp rather than pulling in `httpdate`/`chrono`: this is the only date
/// formatting in the crate, and the civil-from-days conversion is a well-known
/// closed form. Falls back to the epoch for a file whose mtime is unavailable or
/// pre-1970, which is harmless — a constant validator simply never invalidates.
pub(crate) fn http_date(meta: &fs::Metadata) -> String {
    let secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    http_date_from_secs(secs)
}

/// The pure half of `http_date`, split out so it can be unit-tested without a
/// real file on disk.
pub(crate) fn http_date_from_secs(secs: i64) -> String {
    const DAY: i64 = 86400;
    let days = secs.div_euclid(DAY);
    let tod = secs.rem_euclid(DAY);
    let (h, mi, sec) = (tod / 3600, (tod % 3600) / 60, tod % 60);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    const WD: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MON: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{}, {:02} {} {} {:02}:{:02}:{:02} GMT",
        WD[days.rem_euclid(7) as usize],
        d,
        MON[(m - 1) as usize],
        year,
        h,
        mi,
        sec
    )
}

/// The `/system-fonts` route, shared by the preview's and the editor's `app://`
/// handlers: a JSON array of `fonts_win::FontFamily`, or 202 while the list is
/// still being built (the page asks again).
pub(crate) fn system_fonts_response() -> wry::Result<Response<std::borrow::Cow<'static, [u8]>>> {
    #[cfg(windows)]
    let list = fonts_win::json();
    #[cfg(not(windows))]
    let list: Option<&'static [u8]> = Some(b"[]");
    let (status, body) = match list {
        Some(json) => (200, json),
        None => (202, &b""[..]),
    };
    Ok(Response::builder()
        .status(status)
        .header("Content-Type", "application/json")
        .header("Access-Control-Allow-Origin", "*")
        .body(body.into())
        .unwrap())
}

// Determine MIME type based on file extension
pub(crate) fn get_mime_type(path: &PathBuf) -> &'static str {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        // Web assets
        Some("html") | Some("htm") => "text/html",
        Some("css") => "text/css",
        Some("js") => "application/javascript",

        // Fonts
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("eot") => "application/vnd.ms-fontobject",

        // Images
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("bmp") => "image/bmp",
        Some("tiff") | Some("tif") => "image/tiff",
        Some("avif") => "image/avif",

        // Video
        Some("mov") => "video/quicktime",
        Some("mp4") | Some("m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("ogv") | Some("ogg") => "video/ogg",

        // Audio (abcjs playback sound bank lives in assets/libs/abcjs/soundfont/)
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("m4a") => "audio/mp4",

        // WebAssembly (TikZJax WASM TeX engine, served from assets/libs/tikzjax/)
        Some("wasm") => "application/wasm",

        // 3D mesh formats served to the ```model3d engine. Not strictly required
        // (three's FileLoader sets its own responseType and ignores Content-Type,
        // so the octet-stream default works), but the route should still describe
        // what it serves. .obj / .mtl are plain text; the rest are binary or, for
        // .gltf, JSON with a registered model/* type.
        Some("stl") => "model/stl",
        Some("obj") | Some("mtl") => "text/plain; charset=utf-8",
        Some("ply") => "application/octet-stream",
        Some("gltf") => "model/gltf+json",
        Some("glb") => "model/gltf-binary",
        Some("3mf") => "model/3mf",

        // Other common types
        Some("json") => "application/json",
        Some("xml") => "application/xml",
        Some("pdf") => "application/pdf",
        Some("txt") => "text/plain; charset=utf-8",
        Some("csv") => "text/csv; charset=utf-8",
        Some("tsv") => "text/tab-separated-values; charset=utf-8",

        // Default
        _ => "application/octet-stream",
    }
}

/// Parse the `pdfprintready:` ack payload into a paper size in CSS px.
///
/// The preview sends `{"pageW":1280,"pageH":720}` once it has laid a Marp deck
/// out as one slide per page, and `{}` for an ordinary document. Anything else —
/// a missing key, a malformed body, a non-finite or non-positive number — means
/// "no preference" and yields `None`, which keeps the historical A4 output.
fn parse_pdf_page_size(payload: &str) -> Option<(f64, f64)> {
    let v: serde_json::Value = serde_json::from_str(payload.trim()).ok()?;
    let w = v.get("pageW")?.as_f64()?;
    let h = v.get("pageH")?.as_f64()?;
    if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 {
        Some((w, h))
    } else {
        None
    }
}

/// One right-clicked figure, ready to be written: the file extension the webview
/// asked for and the decoded bytes. See the `savefigure:` IPC arm.
struct FigurePayload {
    ext: String,
    bytes: Vec<u8>,
}

/// Validate and decode a `savefigure:` payload.
///
/// The extension decides the Save dialog's filter and therefore the file the user
/// ends up with, so it is checked against a closed list rather than trusted — the
/// webview is our own code, but this is the one field that reaches the filesystem.
/// `data` is always base64 (SVG text and PNG bytes alike), so one shape carries both.
fn parse_figure_payload(ext: &str, data: &str) -> Result<FigurePayload, String> {
    use base64::Engine as _;
    if ext != "svg" && ext != "png" {
        return Err(format!("unsupported extension {:?}", ext));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.as_bytes())
        .map_err(|e| format!("base64 decode failed: {}", e))?;
    if bytes.is_empty() {
        return Err("empty figure payload".to_string());
    }
    Ok(FigurePayload { ext: ext.to_string(), bytes })
}

/// Validate and decode the optional `dib` of a `copyfigure:` payload: a packed
/// `CF_DIB` (BITMAPINFOHEADER + pixels) the webview built from the PNG. Only the
/// header size is checked — the clipboard copies the bytes, it does not parse them.
fn parse_figure_dib(data: &str) -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.as_bytes())
        .map_err(|e| format!("dib base64 decode failed: {}", e))?;
    if bytes.len() <= 40 || bytes[..4] != 40u32.to_le_bytes() {
        return Err("dib is not a BITMAPINFOHEADER bitmap".to_string());
    }
    Ok(bytes)
}

/// One item of a `savefigures:` batch: a validated file name and its bytes.
struct FigureFile {
    name: String,
    bytes: Vec<u8>,
}

/// Reduce a batch item's file name to one proven-safe path component.
///
/// ⚠ This is the one place the single-figure save has no counterpart for. There,
/// the user sees the name in a Save dialog and can correct it; here the name goes
/// straight into the folder they picked. So it is validated, and **refused rather
/// than repaired** — every name comes from `__figureFileName()`, which builds it
/// from the document stem and a `kind` literal, so anything surprising is a bug on
/// our side, not user input to be salvaged.
fn sanitize_figure_name(name: &str, ext: &str) -> Result<String, String> {
    // Windows silently drops trailing spaces, which would make the written file
    // name differ from the one we report back.
    if name != name.trim_end_matches(' ') {
        return Err("trailing space".to_string());
    }
    if name.is_empty() || name.chars().count() > 120 {
        return Err(format!("bad length ({} chars)", name.chars().count()));
    }
    if name
        .chars()
        .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    {
        return Err("illegal character".to_string());
    }
    // Kills `.` and `..` outright, and the hidden-file / trailing-dot forms with them.
    if name.starts_with('.') || name.ends_with('.') {
        return Err("leading or trailing dot".to_string());
    }
    let suffix = format!(".{}", ext);
    if !name.to_ascii_lowercase().ends_with(&suffix) {
        return Err(format!("name does not end in {:?}", suffix));
    }
    let stem = &name[..name.len() - suffix.len()];
    if stem.is_empty() {
        return Err("empty stem".to_string());
    }
    // A reserved DOS device name is reserved with ANY extension (`CON.svg` too).
    let dev = stem.split('.').next().unwrap_or("").to_ascii_uppercase();
    let is_numbered_device = dev.len() == 4
        && (dev.starts_with("COM") || dev.starts_with("LPT"))
        && dev.as_bytes()[3].is_ascii_digit()
        && dev.as_bytes()[3] != b'0';
    if matches!(dev.as_str(), "CON" | "PRN" | "AUX" | "NUL") || is_numbered_device {
        return Err(format!("reserved device name {:?}", dev));
    }
    Ok(name.to_string())
}

/// Validate one `savefigures:` batch item. Layered on `parse_figure_payload` so
/// the closed `svg`/`png` list, the base64 decode and the empty check keep one home.
fn parse_figure_batch_item(name: &str, ext: &str, data: &str) -> Result<FigureFile, String> {
    let fig = parse_figure_payload(ext, data)?;
    Ok(FigureFile { name: sanitize_figure_name(name, &fig.ext)?, bytes: fig.bytes })
}

/// Parse a single HTTP `Range` header value into an inclusive `(start, end)`
/// byte range clamped to `total`. Supports `bytes=start-end`, `bytes=start-`,
/// and the suffix form `bytes=-N` (last N bytes). Returns `None` for malformed
/// or unsatisfiable ranges so the caller can fall back to a full 200 response.
fn parse_byte_range(header: &str, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let spec = header.trim().strip_prefix("bytes=")?;
    let first = spec.split(',').next()?.trim();
    let (s, e) = first.split_once('-')?;
    let (start, end) = if s.is_empty() {
        let n: u64 = e.trim().parse().ok()?;
        if n == 0 {
            return None;
        }
        let n = n.min(total);
        (total - n, total - 1)
    } else {
        let start: u64 = s.trim().parse().ok()?;
        let end = if e.trim().is_empty() {
            total - 1
        } else {
            e.trim().parse::<u64>().ok()?.min(total - 1)
        };
        (start, end)
    };
    if start > end || start >= total {
        return None;
    }
    Some((start, end))
}

/// A local file to copy alongside an exported HTML artifact. `src` is an
/// absolute filesystem path; `dest` is the destination path relative to the
/// export root (e.g. `media/clip.mp4`).
#[derive(Deserialize)]
struct MediaItem {
    src: String,
    dest: String,
}

/// Copy each media file into `base_dir`/`dest`, creating parent directories.
/// Used by both the single-file and workspace HTML export handlers so local
/// videos referenced by `<video>` embeds are bundled with the artifact.
fn copy_export_media(base_dir: &Path, media: &[MediaItem]) {
    for item in media {
        let rel = item.dest.trim_start_matches(['/', '\\']);
        let target = base_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let src = PathBuf::from(item.src.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Err(e) = std::fs::copy(&src, &target) {
            eprintln!("export: failed to copy media {} -> {}: {}", src.display(), target.display(), e);
        }
    }
}

/// Open a just-exported file with its OS default program (既定のプログラムで開く).
/// Mirrors the `openinstalldir:` pattern; `explorer <file>` uses the default handler.
fn open_with_default(path: &Path) {
    if let Err(e) = std::process::Command::new("explorer").arg(path).spawn() {
        eprintln!("open exported: failed to open {}: {}", path.display(), e);
    }
}

/// Run an update that was reserved with "終了後に更新", called from the
/// CloseRequested arm just before `ControlFlow::Exit`.
///
/// **Synchronous on purpose**: the process is about to exit, so a detached
/// worker thread (the shape `update:install` uses) could be killed before its
/// `spawn()` completes. `Command::spawn` returns immediately, so this does not
/// hold up the quit. No relaunch — the user closed the app deliberately, so the
/// new version simply shows up the next time they start it.
#[cfg(windows)]
fn run_deferred_update(
    install_on_exit: &Arc<Mutex<bool>>,
    update_ready: &Arc<Mutex<Option<updater::UpdateReady>>>,
) {
    if !*install_on_exit.lock().unwrap() {
        return;
    }
    let ready = update_ready.lock().unwrap().clone();
    match ready {
        Some(r) => {
            if let Err(e) = updater::launch_installer(&r.setup_temp, None) {
                let msg = format!("updater: failed to launch installer on exit: {}", e);
                dbg_log_write(&msg);
                eprintln!("{}", msg);
            }
        }
        // Reserved, but nothing to run: the GitHub download had not landed by
        // the time the user quit (a share path would always have been here).
        // The banner simply comes back next launch.
        None => dbg_log_write("updater: install was reserved but no installer is ready; skipping"),
    }
}

/// Launch a second instance of this exe on `target` — i.e. open that document in
/// a NEW previewer window (Ctrl+click on a `.md` link).
///
/// This is deliberately the very entry point Explorer's double-click and the CLI
/// argument use, so the new window builds its own watcher, history, `current_dir`
/// and editor pairing and shares no state with this one. Nothing needs
/// coordinating: there is no single-instance guard, and the WebView2 user-data
/// folder is left unpinned, so concurrent instances are already the norm
/// (double-clicking two `.md` files in Explorer does the same thing).
fn spawn_new_previewer(exe: &Path, target: &Path, origin: Option<(f64, f64)>) {
    let mut cmd = std::process::Command::new(exe);
    cmd.arg(target);
    if let Some((x, y)) = origin {
        cmd.arg("--window-pos").arg(format!("{},{}", x, y));
    }
    match cmd.spawn() {
        Ok(_) => dbg_log!("openmdnew: spawned {:?} for {:?} at {:?}", exe, target, origin),
        Err(e) => {
            eprintln!("openmdnew: failed to spawn {}: {}", exe.display(), e);
            dbg_log!("openmdnew: spawn failed: {}", e);
        }
    }
}

/// How far down-right each Ctrl+click-spawned window sits from the one it came
/// from, and how many steps before the cascade starts over. Logical px, so the
/// offset looks the same on a high-DPI display.
const CASCADE_STEP: f64 = 36.0;
const CASCADE_CYCLE: usize = 6;
/// Room left below a window so it never hides under the taskbar. Matches the
/// allowance `clamped_window_geometry` centres within.
const WINDOW_BOTTOM_MARGIN: f64 = 80.0;
/// Count of windows this process has spawned, for the cascade above.
static CASCADE_SEQ: AtomicUsize = AtomicUsize::new(0);

/// Pick where a cascaded window goes: `step` down-right of the window it came
/// from if that still fits on the monitor, else wrapped back to the monitor's
/// top-left corner plus the same step — which is what Windows' own "cascade
/// windows" does.
///
/// Wrapping, rather than clamping to the edge, is the load-bearing part. This
/// app's window is 1200x800 logical, which on a 1536x960 logical display (a
/// 1920x1200 panel at 125%, i.e. an ordinary laptop) leaves well under one step
/// of slack on either axis. A clamp then saturates and hands back the parent's
/// own position — the new window opens exactly on top of the old one, which is
/// the whole thing the cascade exists to avoid. Verified: it was doing that.
fn cascade_origin(
    parent_origin: (f64, f64),
    win_size: (f64, f64),
    mon_origin: (f64, f64),
    mon_size: (f64, f64),
    step: f64,
) -> (f64, f64) {
    let stepped = (parent_origin.0 + step, parent_origin.1 + step);
    let fits = stepped.0 >= mon_origin.0
        && stepped.1 >= mon_origin.1
        && stepped.0 + win_size.0 <= mon_origin.0 + mon_size.0
        && stepped.1 + win_size.1 <= mon_origin.1 + mon_size.1 - WINDOW_BOTTOM_MARGIN;
    if fits {
        stepped
    } else {
        (mon_origin.0 + step, mon_origin.1 + step)
    }
}

/// Where a Ctrl+click-spawned window should open: offset down-right of the
/// window it came from, so both documents stay visible instead of the new one
/// landing exactly on top (every window is otherwise centred on its monitor by
/// `clamped_window_geometry`). Repeated Ctrl+clicks from one window step further
/// along the cascade rather than stacking. `None` (position unavailable) simply
/// falls back to the centred default in the child.
///
/// The decision is made here, in the parent, because this is the only place that
/// knows both where that window sits and which monitor it sits on.
fn next_cascade_origin(parent: &tao::window::Window) -> Option<(f64, f64)> {
    let scale = parent.scale_factor();
    let pos = parent.outer_position().ok()?.to_logical::<f64>(scale);
    let size = parent.outer_size().to_logical::<f64>(scale);
    let n = (CASCADE_SEQ.fetch_add(1, Ordering::Relaxed) % CASCADE_CYCLE) + 1;
    let step = CASCADE_STEP * n as f64;
    match parent.current_monitor().as_ref().map(monitor_logical_bounds) {
        Some((mon_origin, mon_size)) => Some(cascade_origin(
            (pos.x, pos.y),
            (size.width, size.height),
            mon_origin,
            mon_size,
            step,
        )),
        // No monitor info: offset blindly; the child clamps defensively anyway.
        None => Some((pos.x + step, pos.y + step)),
    }
}

/// Parse a `--window-pos <x>,<y>` value (logical px) as handed to a spawned
/// previewer by `next_cascade_origin`.
fn parse_window_pos(s: &str) -> Option<(f64, f64)> {
    let (xs, ys) = s.split_once(',')?;
    let x: f64 = xs.trim().parse().ok()?;
    let y: f64 = ys.trim().parse().ok()?;
    (x.is_finite() && y.is_finite()).then_some((x, y))
}

/// Keep a requested window origin inside a monitor, so a cascaded child can
/// never open with its title bar off-screen (the cascade walks down-right, and
/// a parent already near the bottom-right corner would push it out). All values
/// are logical px; `margin_h` matches `clamped_window_geometry`'s taskbar
/// allowance. A window larger than the monitor is pinned to its origin.
fn clamp_window_origin(
    req: (f64, f64),
    size: (f64, f64),
    mon_origin: (f64, f64),
    mon_size: (f64, f64),
    margin_h: f64,
) -> (f64, f64) {
    let max_x = mon_origin.0 + (mon_size.0 - size.0).max(0.0);
    let max_y = mon_origin.1 + (mon_size.1 - margin_h - size.1).max(0.0);
    (
        req.0.clamp(mon_origin.0, max_x),
        req.1.clamp(mon_origin.1, max_y),
    )
}

fn monitor_logical_bounds(m: &tao::monitor::MonitorHandle) -> ((f64, f64), (f64, f64)) {
    let scale = m.scale_factor();
    let p = m.position().to_logical::<f64>(scale);
    let sz = m.size().to_logical::<f64>(scale);
    ((p.x, p.y), (sz.width, sz.height))
}

/// Resolve a `--window-pos` request against whichever monitor contains it
/// (so a cascade off a window on a secondary display stays on that display),
/// clamped to stay reachable.
///
/// The result must be applied with `Window::set_outer_position`, NOT with
/// `WindowBuilder::with_position`: measured on Windows, `with_position` lands
/// roughly the *client* origin while `outer_position()` (what
/// `next_cascade_origin` reads off the parent) returns the window rect, ~20
/// logical px higher. Mixing the two silently ate that much of the vertical
/// step on every hop — the first child came out 36px right but only 16px down.
fn cascaded_window_pos(
    event_loop: &tao::event_loop::EventLoopWindowTarget<CustomEvent>,
    req: (f64, f64),
    w: f64,
    h: f64,
) -> tao::dpi::LogicalPosition<f64> {
    let mons: Vec<_> = event_loop.available_monitors().collect();
    let bounds = mons
        .iter()
        .map(monitor_logical_bounds)
        .find(|((mx, my), (mw, mh))| {
            req.0 >= *mx && req.0 < mx + mw && req.1 >= *my && req.1 < my + mh
        })
        .or_else(|| event_loop.primary_monitor().as_ref().map(monitor_logical_bounds))
        .or_else(|| mons.first().map(monitor_logical_bounds));
    let (x, y) = match bounds {
        Some((origin, size)) => {
            clamp_window_origin(req, (w, h), origin, size, WINDOW_BOTTOM_MARGIN)
        }
        None => req,
    };
    tao::dpi::LogicalPosition::new(x, y)
}

// Normalize a path to absolute without the `\\?\` Windows prefix.
fn to_abs(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(p)
    }
}

fn is_markdown_ext(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
        .unwrap_or(false)
}

/// A path this app can open as a document in a window of its own: markdown or an
/// `.mdx` bundle. Extension-only (touches no filesystem) so it stays a pure unit;
/// callers pair it with their own `is_file()` check.
fn is_previewable_ext(p: &Path) -> bool {
    is_markdown_ext(p) || mdx::is_mdx_ext(p)
}

fn is_image_ext(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            let e = e.to_ascii_lowercase();
            matches!(
                e.as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg"
                    | "bmp" | "ico" | "avif" | "tif" | "tiff"
            )
        })
        .unwrap_or(false)
}

// Mirror of `generateHeadingId` in assets/index.html. Keep these two in sync —
// the exported HTML relies on the JS-generated `id` matching the slug we wrote
// into sidebar `<a href="...html#slug">` links.
fn slugify(text: &str, existing: &mut std::collections::HashSet<String>) -> String {
    let lower = text.to_lowercase();
    let trimmed = lower.trim();
    // Replace any run of whitespace with a single hyphen.
    let space_re = Regex::new(r"\s+").unwrap();
    let s1 = space_re.replace_all(trimmed, "-").to_string();
    // Strip everything that isn't word-class, CJK/Kana/Hangul block, or hyphen.
    let allow_re = Regex::new(r"[^\w぀-ゟ゠-ヿ一-龯㐀-䶿\-]").unwrap();
    let s2 = allow_re.replace_all(&s1, "").to_string();
    let dash_re = Regex::new(r"^-|-$").unwrap();
    let s3 = dash_re.replace_all(&s2, "").to_string();
    let mut base = if s3.is_empty() { "heading".to_string() } else { s3 };
    let stem = base.clone();
    let mut counter = 1;
    while existing.contains(&base) {
        base = format!("{}-{}", stem, counter);
        counter += 1;
    }
    existing.insert(base.clone());
    base
}

fn extract_headings_from_md(md: &str) -> Vec<HeadingEntry> {
    use pulldown_cmark::{Parser, Event, Tag, HeadingLevel};
    let mut out: Vec<HeadingEntry> = Vec::new();
    let mut in_heading: Option<u8> = None;
    let mut buf = String::new();
    let parser = Parser::new(md);
    for ev in parser {
        match ev {
            Event::Start(Tag::Heading(level, _, _)) => {
                in_heading = Some(match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                });
                buf.clear();
            }
            Event::End(Tag::Heading(_, _, _)) => {
                if let Some(level) = in_heading {
                    let text = buf.trim().to_string();
                    if !text.is_empty() {
                        out.push(HeadingEntry { level, text, slug: String::new() });
                    }
                }
                in_heading = None;
            }
            Event::Text(t) | Event::Code(t) => {
                if in_heading.is_some() { buf.push_str(&t); }
            }
            _ => {}
        }
    }
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for h in out.iter_mut() {
        h.slug = slugify(&h.text, &mut seen);
    }
    out
}

// Read the file and return (h1 title, headings). Returns empty values on error.
fn read_file_headings(path: &Path) -> (Option<String>, Vec<HeadingEntry>) {
    match fs::read_to_string(path) {
        Ok(md) => {
            let headings = extract_headings_from_md(&md);
            let title = headings.iter().find(|h| h.level == 1).map(|h| h.text.clone());
            (title, headings)
        }
        Err(_) => (None, Vec::new()),
    }
}

// Skip dot-prefixed names and common noise directories.
fn is_skipped_entry(name: &str) -> bool {
    if name.starts_with('.') { return true; }
    matches!(name, "node_modules" | "target" | "dist" | "build")
}

// Build a TocNode tree by walking the directory. Dirs first, files second; both
// alphabetical (case-insensitive). Skips hidden / noise dirs. A dir branch with
// no markdown descendants is dropped.
fn walk_tree(dir: &Path, root: &Path) -> Vec<TocNode> {
    let entries = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(_) => return Vec::new(),
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut files: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        let name = match p.file_name().and_then(|n| n.to_str()) {
            Some(n) => n.to_string(),
            None => continue,
        };
        if is_skipped_entry(&name) { continue; }
        if p.is_dir() {
            dirs.push(p);
        } else if p.is_file() && is_markdown_ext(&p) {
            // Hide the special _toc.md from the listing — it's metadata.
            if name.eq_ignore_ascii_case("_toc.md") { continue; }
            files.push(p);
        }
    }
    dirs.sort_by(|a, b| {
        a.file_name().unwrap_or_default().to_string_lossy().to_lowercase()
            .cmp(&b.file_name().unwrap_or_default().to_string_lossy().to_lowercase())
    });
    files.sort_by(|a, b| {
        a.file_name().unwrap_or_default().to_string_lossy().to_lowercase()
            .cmp(&b.file_name().unwrap_or_default().to_string_lossy().to_lowercase())
    });

    let mut out: Vec<TocNode> = Vec::new();
    for d in dirs {
        let children = walk_tree(&d, root);
        if children.is_empty() { continue; }
        let name = d.file_name().unwrap_or_default().to_string_lossy().to_string();
        let rel = d.strip_prefix(root).unwrap_or(&d).to_string_lossy().replace('\\', "/");
        out.push(TocNode {
            kind: "dir".to_string(),
            name,
            rel_path: rel,
            abs_path: d.to_string_lossy().to_string(),
            children: Some(children),
            title: None,
            headings: Vec::new(),
        });
    }
    for f in files {
        let name = f.file_name().unwrap_or_default().to_string_lossy().to_string();
        let rel = f.strip_prefix(root).unwrap_or(&f).to_string_lossy().replace('\\', "/");
        let (title, headings) = read_file_headings(&f);
        out.push(TocNode {
            kind: "file".to_string(),
            name,
            rel_path: rel,
            abs_path: f.to_string_lossy().to_string(),
            children: None,
            title,
            headings,
        });
    }
    out
}

// Find the first file node, depth-first.
fn first_file_node(tree: &[TocNode]) -> Option<&TocNode> {
    for n in tree {
        if n.kind == "file" { return Some(n); }
        if let Some(c) = n.children.as_ref() {
            if let Some(f) = first_file_node(c) { return Some(f); }
        }
    }
    None
}

// Parse `_toc.md` (a nested markdown bullet list of `[Title](relative/path.md)`
// links) into a TocNode tree. Sub-lists become folder groups whose label comes
// from the parent line's link text (or plain text). Files not referenced are
// appended at the end via `append_unlisted_files`.
fn parse_toc_md(root: &Path, toc_text: &str) -> Vec<TocNode> {
    use pulldown_cmark::{Parser, Event, Tag};

    // We model the parse as a stack of "current list level" vectors.
    let mut stack: Vec<Vec<TocNode>> = vec![Vec::new()];
    // For each open <item>, store the pending node (built from the link/text on that line).
    // When the item closes, if it accumulated children from a nested list, attach them and
    // upgrade kind to "dir".
    let mut item_stack: Vec<Option<TocNode>> = Vec::new();
    // Buffer for current item's text/link.
    let mut cur_text = String::new();
    let mut cur_href: Option<String> = None;
    // `cur_text` / `cur_href` are single shared buffers that every Start(Item)
    // clears, so an item's own text does not survive its nested list — the
    // parent would end up named after its LAST child. Stash the enclosing
    // item's text/href across each nested list and restore it on the way out.
    let mut outer_item: Vec<(String, Option<String>)> = Vec::new();
    let mut in_item = false;
    let mut in_link = false;

    let parser = Parser::new(toc_text);
    for ev in parser {
        match ev {
            Event::Start(Tag::List(_)) => {
                stack.push(Vec::new());
                outer_item.push((std::mem::take(&mut cur_text), cur_href.take()));
            }
            Event::End(Tag::List(_)) => {
                let level = stack.pop().unwrap_or_default();
                // Restore the enclosing item's own text/href, which this list's
                // items overwrote, before End(Tag::Item) reads them for the name.
                if let Some((text, href)) = outer_item.pop() {
                    cur_text = text;
                    cur_href = href;
                }
                // Attach to the currently-open item, if any. The slot may not
                // exist yet (item only had text + nested list, no link), in which
                // case create a placeholder dir node now and let End(Tag::Item)
                // fill in the name.
                if let Some(slot) = item_stack.last_mut() {
                    if let Some(node) = slot.as_mut() {
                        node.kind = "dir".to_string();
                        node.children = Some(level);
                    } else {
                        *slot = Some(TocNode {
                            kind: "dir".to_string(),
                            name: String::new(),
                            rel_path: String::new(),
                            abs_path: String::new(),
                            children: Some(level),
                            title: None,
                            headings: Vec::new(),
                        });
                    }
                    continue;
                }
                // Not inside an item: merge into outer list level.
                if let Some(outer) = stack.last_mut() {
                    outer.extend(level);
                } else {
                    stack.push(level);
                }
            }
            Event::Start(Tag::Item) => {
                in_item = true;
                cur_text.clear();
                cur_href = None;
                item_stack.push(None);
            }
            Event::End(Tag::Item) => {
                in_item = false;
                let slot = item_stack.pop().unwrap_or(None);
                let text = cur_text.trim().to_string();
                let href = cur_href.take();
                // Build the node if not already built by a nested list.
                let node = if let Some(mut n) = slot {
                    // nested-list path already attached; just update name if empty.
                    if n.name.is_empty() && !text.is_empty() { n.name = text.clone(); }
                    // Use the href as path if file-style link.
                    if let Some(h) = href.as_ref() {
                        if is_markdown_href(h) && n.children.is_none() {
                            n.kind = "file".to_string();
                            let rel = normalize_rel(h);
                            let abs = root.join(&rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                            let (title, headings) = read_file_headings(&abs);
                            n.rel_path = rel;
                            n.abs_path = abs.to_string_lossy().to_string();
                            n.title = title;
                            n.headings = headings;
                        }
                    }
                    n
                } else if let Some(h) = href.filter(|h| is_markdown_href(h)) {
                    // Non-markdown hrefs (external URLs, assets) are ignored the
                    // same way the nested-list branch above ignores them, so they
                    // fall through to the plain-label node instead of becoming a
                    // "file" whose relPath is a URL that resolves nowhere.
                    let rel = normalize_rel(&h);
                    let abs = root.join(&rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                    let (title, headings) = read_file_headings(&abs);
                    TocNode {
                        kind: "file".to_string(),
                        name: if text.is_empty() {
                            std::path::Path::new(&rel).file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or(rel.clone())
                        } else { text },
                        rel_path: rel,
                        abs_path: abs.to_string_lossy().to_string(),
                        children: None,
                        title,
                        headings,
                    }
                } else {
                    TocNode {
                        kind: "dir".to_string(),
                        name: text,
                        rel_path: String::new(),
                        abs_path: String::new(),
                        children: Some(Vec::new()),
                        title: None,
                        headings: Vec::new(),
                    }
                };
                if let Some(level) = stack.last_mut() {
                    level.push(node);
                }
            }
            Event::Start(Tag::Link(_, dest, _)) => {
                in_link = true;
                cur_href = Some(dest.to_string());
            }
            Event::End(Tag::Link(_, _, _)) => { in_link = false; }
            Event::Text(t) => {
                if in_item { cur_text.push_str(&t); }
                let _ = in_link;
            }
            Event::Code(t) => { if in_item { cur_text.push_str(&t); } }
            _ => {}
        }
    }

    let mut result = stack.pop().unwrap_or_default();
    append_unlisted_files(root, &mut result);
    result
}

fn is_markdown_href(href: &str) -> bool {
    let h = href.split('#').next().unwrap_or("");
    let lower = h.to_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown")
}

fn normalize_rel(href: &str) -> String {
    let h = href.split('#').next().unwrap_or("").trim_start_matches("./");
    h.replace('\\', "/")
}

// Collect every relPath already present in the tree (recursively).
fn collect_paths(tree: &[TocNode], acc: &mut std::collections::HashSet<String>) {
    for n in tree {
        if n.kind == "file" && !n.rel_path.is_empty() {
            acc.insert(n.rel_path.to_lowercase());
        }
        if let Some(c) = n.children.as_ref() { collect_paths(c, acc); }
    }
}

// Append .md files present on disk but not referenced in _toc.md, preserving
// their on-disk structure (alphabetical).
fn append_unlisted_files(root: &Path, tree: &mut Vec<TocNode>) {
    let mut listed: std::collections::HashSet<String> = std::collections::HashSet::new();
    collect_paths(tree, &mut listed);
    let auto = walk_tree(root, root);
    // Recursively filter out anything already listed.
    fn filter(node: TocNode, listed: &std::collections::HashSet<String>) -> Option<TocNode> {
        match node.kind.as_str() {
            "file" => {
                if listed.contains(&node.rel_path.to_lowercase()) { None } else { Some(node) }
            }
            "dir" => {
                if let Some(children) = node.children {
                    let filtered: Vec<TocNode> = children.into_iter()
                        .filter_map(|c| filter(c, listed)).collect();
                    if filtered.is_empty() { None } else {
                        Some(TocNode { children: Some(filtered), ..node })
                    }
                } else { None }
            }
            _ => None,
        }
    }
    let leftover: Vec<TocNode> = auto.into_iter().filter_map(|n| filter(n, &listed)).collect();
    if !leftover.is_empty() {
        tree.push(TocNode {
            kind: "dir".to_string(),
            name: "Other".to_string(),
            rel_path: String::new(),
            abs_path: String::new(),
            children: Some(leftover),
            title: None,
            headings: Vec::new(),
        });
    }
}

fn build_workspace(root: &Path) -> Workspace {
    let abs_root = to_abs(root);
    let toc_path = abs_root.join("_toc.md");
    let (tree, from_toc) = if toc_path.is_file() {
        match fs::read_to_string(&toc_path) {
            Ok(s) => (parse_toc_md(&abs_root, &s), true),
            Err(_) => (walk_tree(&abs_root, &abs_root), false),
        }
    } else {
        (walk_tree(&abs_root, &abs_root), false)
    };
    let first_file = first_file_node(&tree).map(|n| n.abs_path.clone());
    Workspace {
        root: abs_root.to_string_lossy().to_string(),
        tree,
        from_toc,
        first_file,
    }
}

/// Read the markdown file at `path` and push the resulting `FileData` into the
/// webview via `loadFileFromRust`. Also updates `current_dir` so subsequent
/// relative-path lookups (images / CSV / video via `/userfile/`) resolve.
fn load_and_render(
    path: &Path,
    webview: &Arc<Mutex<wry::webview::WebView>>,
    current_dir: &CurrentDir,
    current_file: &CurrentFile,
    editor_registry: &EditorRegistry,
) {
    load_and_render_named(path, None, webview, current_dir, current_file, editor_registry);
}

/// Like [`load_and_render`], but `display_name`, when `Some`, overrides the
/// shown filename (window title + `FileData.filename`) without changing the
/// real `path` used for disk reads / `current_file` / editor pairing. Used for
/// `.mdx` bundles, whose extracted entry is e.g. `index.md` on disk but should
/// display as `foo.mdx`.
fn load_and_render_named(
    path: &Path,
    display_name: Option<&str>,
    webview: &Arc<Mutex<wry::webview::WebView>>,
    current_dir: &CurrentDir,
    current_file: &CurrentFile,
    editor_registry: &EditorRegistry,
) {
    let base_dir = path.parent().map(|p| p.to_path_buf());
    if let Some(ref parent) = base_dir {
        *current_dir.lock().unwrap() = Some(parent.clone());
    }

    match fs::read_to_string(path) {
        Ok(content) => {
            let filename = display_name
                .map(|s| s.to_string())
                .or_else(|| path.file_name().map(|n| n.to_string_lossy().to_string()))
                .unwrap_or_else(|| "Unknown".to_string());
            let filepath = path.to_string_lossy().to_string();
            // Not `eval_js_fn`: this is the one site that surfaces the error.
            let script = build_load_file_script(&filename, &filepath, &content);

            if let Ok(webview_guard) = webview.lock() {
                webview_guard.window().set_title(&format_title(Some(&filename)));
                if let Err(e) = webview_guard.evaluate_script(&script) {
                    eprintln!("Failed to update webview: {}", e);
                }
            }

            *current_file.lock().unwrap() = Some(path.to_path_buf());

            // If a paired editor window is open, propagate the file switch.
            editor_registry.push_file_to_editor(path, &content);
        }
        Err(e) => eprintln!("Failed to read file {:?}: {}", path, e),
    }
}

/// If the just-saved `saved_path` belongs to an open `.mdx` bundle (it is the
/// entry file or lives inside the bundle's temp dir), repack the temp dir back
/// into the original `.mdx`. The `.mdx` path is added to `suppressed_saves` for
/// ~1.5s (same mechanism as `editor:save:` / `savefile:`) so our own write does
/// not trigger a watcher reload loop.
fn maybe_repack_mdx(
    saved_path: &Path,
    mdx_session: &Arc<Mutex<Option<mdx::MdxSession>>>,
    suppressed_saves: &SuppressedSaves,
) {
    let (temp_dir, mdx_path) = {
        let guard = mdx_session.lock().unwrap();
        match guard.as_ref() {
            Some(sess)
                if paths_equal(saved_path, &sess.entry)
                    || saved_path.starts_with(sess.temp.path()) =>
            {
                (sess.temp.path().to_path_buf(), sess.mdx_path.clone())
            }
            _ => return,
        }
    };
    // Suppress-only: the write itself is `repack_mdx`, not `fs::write`.
    suppress_watcher(&mdx_path, suppressed_saves);
    if let Err(e) = mdx::repack_mdx(&temp_dir, &mdx_path) {
        eprintln!("mdx: repack failed for {:?}: {}", mdx_path, e);
    }
}

fn main() -> wry::Result<()> {
    // Check for command-line arguments (file or directory path)
    let args: Vec<String> = env::args().collect();

    // Separate flags from the single positional path. `--export-png <dir>`
    // enables headless PNG capture (see CaptureConfig / png_win); `--slides`
    // and `--png-scale` refine it. Everything else stays back-compatible: the
    // first non-flag argument is the file/dir/mdx to open, as before.
    let mut positional: Option<String> = None;
    let mut cap_out: Option<PathBuf> = None;
    let mut cap_slides: Option<String> = None;
    let mut cap_scale: f64 = 2.0;
    // `--export-html <out.html>`: headless single-file HTML export (export.md).
    let mut html_out: Option<PathBuf> = None;
    // `--check <out.json>`: headless document health report (preview-review.md).
    let mut check_out: Option<PathBuf> = None;
    // Set by the parent when this process was spawned from a Ctrl+click
    // (`openmdnew:`): where to put the window instead of centring it.
    let mut win_pos: Option<(f64, f64)> = None;
    {
        let mut i = 1;
        while i < args.len() {
            match args[i].as_str() {
                "--export-png" => {
                    cap_out = args.get(i + 1).map(PathBuf::from);
                    i += 2;
                }
                "--export-html" => {
                    html_out = args.get(i + 1).map(PathBuf::from);
                    i += 2;
                }
                "--check" => {
                    check_out = args.get(i + 1).map(PathBuf::from);
                    i += 2;
                }
                "--slides" => {
                    cap_slides = args.get(i + 1).cloned();
                    i += 2;
                }
                "--png-scale" => {
                    cap_scale = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(2.0);
                    i += 2;
                }
                "--window-pos" => {
                    win_pos = args.get(i + 1).and_then(|s| parse_window_pos(s));
                    i += 2;
                }
                a => {
                    if positional.is_none() && !a.starts_with("--") {
                        positional = Some(a.to_string());
                    }
                    i += 1;
                }
            }
        }
    }
    let capture_config: Option<CaptureConfig> = cap_out.map(|out_dir| CaptureConfig {
        out_dir,
        slides_spec: cap_slides,
        scale: if cap_scale > 0.0 { cap_scale } else { 2.0 },
    });

    let cli_path: Option<PathBuf> = positional.map(PathBuf::from);

    // If the CLI arg is an `.mdx` bundle, extract it now; the extracted entry
    // `.md` then flows through the normal single-file path below. `mdx_initial`
    // holds the live session (kept alive in `mdx_session`); `mdx_display_name`
    // is the `.mdx` filename to show instead of the extracted `index.md`.
    let mut mdx_initial: Option<mdx::MdxSession> = None;
    let mut mdx_display_name: Option<String> = None;

    // Distinguish file vs directory. A directory opens as a workspace; a file
    // opens directly (back-compat with existing CLI / double-click flow).
    let (file_path, dir_path): (Option<PathBuf>, Option<PathBuf>) = match cli_path.as_ref() {
        Some(p) if p.is_dir() => (None, Some(to_abs(p))),
        Some(p) if mdx::is_mdx_ext(p) && p.is_file() => {
            let abs = to_abs(p);
            match mdx::open_mdx(&abs) {
                Ok(sess) => {
                    mdx_display_name =
                        abs.file_name().map(|n| n.to_string_lossy().to_string());
                    let entry = sess.entry.clone();
                    mdx_initial = Some(sess);
                    (Some(entry), None)
                }
                Err(e) => {
                    eprintln!("Failed to open .mdx {:?}: {}", abs, e);
                    (None, None)
                }
            }
        }
        Some(p) if p.is_file() => (Some(p.clone()), None),
        _ => (None, None),
    };

    // `--export-html` takes one document (a `.md` or an `.mdx`). A folder, a
    // missing file, or a combination with `--export-png` is refused up front
    // with exit code 2, before any window exists. Release builds have no
    // console and the log is not open yet, so the exit code is the report.
    let html_out: Option<PathBuf> = html_out.map(|p| to_abs(&p));
    if html_out.is_some() {
        let why = if capture_config.is_some() {
            Some("--export-html cannot be combined with --export-png")
        } else if dir_path.is_some() {
            Some("--export-html takes a single .md / .mdx file, not a folder")
        } else if file_path.is_none() {
            Some("--export-html: no readable input file")
        } else {
            None
        };
        if let Some(why) = why {
            eprintln!("{}", why);
            std::process::exit(2);
        }
    }
    // `--check` takes the same single document and is exclusive with both
    // other headless modes; same exit-2-before-any-window contract.
    let check_out: Option<PathBuf> = check_out.map(|p| to_abs(&p));
    if check_out.is_some() {
        let why = if capture_config.is_some() || html_out.is_some() {
            Some("--check cannot be combined with --export-png / --export-html")
        } else if dir_path.is_some() {
            Some("--check takes a single .md / .mdx file, not a folder")
        } else if file_path.is_none() {
            Some("--check: no readable input file")
        } else {
            None
        };
        if let Some(why) = why {
            eprintln!("{}", why);
            std::process::exit(2);
        }
    }

    // If a directory was supplied, also queue its first file (if any) for
    // initial rendering.
    let initial_workspace: Option<Workspace> = dir_path.as_ref().map(|d| build_workspace(d));
    let initial_workspace_file: Option<PathBuf> = initial_workspace
        .as_ref()
        .and_then(|w| w.first_file.as_ref().map(PathBuf::from));
    let effective_file_path: Option<PathBuf> = file_path.clone().or(initial_workspace_file.clone());

    // Read file content if provided
    let initial_file: Option<FileData> = effective_file_path.as_ref().and_then(|path| {
        if path.exists() && path.is_file() {
            let filename = mdx_display_name
                .clone()
                .or_else(|| path.file_name().map(|n| n.to_string_lossy().to_string()))?;
            // Convert to absolute path for proper relative image resolution
            // Use current_dir().join() instead of canonicalize() to avoid \\?\ prefix on Windows
            let abs_path = if path.is_absolute() {
                path.to_path_buf()
            } else {
                std::env::current_dir().unwrap_or_default().join(path)
            };
            let filepath = abs_path.to_string_lossy().to_string();
            // A file with no parent directory is not something we can serve
            // `/userfile/` assets for, so bail out exactly as before.
            abs_path.parent()?;

            match fs::read_to_string(&path) {
                Ok(raw) => Some(FileData { filename, filepath, content: raw.clone(), raw }),
                Err(e) => {
                    eprintln!("Error reading file: {}", e);
                    None
                }
            }
        } else {
            eprintln!("File does not exist or is not a file: {:?}", path);
            None
        }
    });

    // Create thread-safe storage for current file directory (for relative image paths)
    // Must use absolute path to properly resolve relative image paths
    let current_dir: CurrentDir = Arc::new(Mutex::new(
        effective_file_path.as_ref().and_then(|p| {
            let abs_path = to_abs(p);
            abs_path.parent().map(|d| d.to_path_buf())
        })
    ));

    // Workspace state shared with the event loop and file watcher.
    let workspace: Arc<Mutex<Option<Workspace>>> = Arc::new(Mutex::new(initial_workspace.clone()));

    // The open `.mdx` bundle (if any). Holds the extracted temp dir alive and
    // maps the extracted entry back to the original `.mdx` for title display,
    // watching, and save-time repacking.
    let mdx_session: Arc<Mutex<Option<mdx::MdxSession>>> = Arc::new(Mutex::new(mdx_initial));

    // Create event loop and window
    let event_loop = EventLoop::<CustomEvent>::with_user_event();
    let event_proxy = event_loop.create_proxy();
    let initial_title = format_title(
        mdx_display_name
            .clone()
            .or_else(|| {
                effective_file_path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .as_deref(),
    );
    // Clamp the initial window size to fit within the primary monitor's visible
    // area (minus a margin for the taskbar / window chrome), then center it.
    // Without this, on smaller / high-DPI displays the bottom of the 800-logical-px
    // window can fall off-screen behind the taskbar. Shared with the editor window.
    let (init_w, init_h, init_pos) =
        editor_registry::clamped_window_geometry(&event_loop, 1200.0, 800.0);
    // A window spawned by Ctrl+click (`openmdnew:`) asks to be cascaded off its
    // parent instead of centred, so the two documents are both visible. It is
    // applied with `set_outer_position` after build() rather than through
    // `with_position` — see `cascaded_window_pos`.
    let cascade_pos = win_pos.map(|req| cascaded_window_pos(&event_loop, req, init_w, init_h));
    let mut window_builder = WindowBuilder::new()
        .with_title(&initial_title)
        .with_inner_size(tao::dpi::LogicalSize::new(init_w, init_h));
    if let Some(pos) = init_pos {
        window_builder = window_builder.with_position(pos);
    }
    // In `--export-png` capture mode the window is a throwaway render surface —
    // keep it hidden so the user never sees it flash. CDP `Page.captureScreenshot`
    // with `captureBeyondViewport:true` rasterizes off the renderer, not the
    // window surface, so a hidden window still produces valid PNGs.
    if capture_config.is_some() || html_out.is_some() || check_out.is_some() {
        window_builder = window_builder.with_visible(false);
    }
    let window = window_builder.build(&event_loop).unwrap();
    if let Some(pos) = cascade_pos {
        window.set_outer_position(pos);
    }

    // Prepare initialization script: optional workspace payload + optional file load.
    let workspace_init = if let Some(ref w) = initial_workspace {
        let json = serde_json::to_string(w).unwrap();
        format!(
            "if (typeof window.loadDirectoryFromRust === 'function') {{ window.loadDirectoryFromRust({}); }} else {{ window.__pendingWorkspace = {}; }}",
            json, json
        )
    } else {
        String::new()
    };

    let init_script = if let Some(ref file_data) = initial_file {
        let json_data = serde_json::to_string(file_data).unwrap();
        format!(
            r#"
            window.addEventListener('DOMContentLoaded', function() {{
                {ws}
                console.log('Loading file from command line...');
                if (typeof window.loadFileFromRust === 'function') {{
                    window.loadFileFromRust({fd});
                }} else {{
                    setTimeout(function() {{
                        if (typeof window.loadFileFromRust === 'function') {{
                            window.loadFileFromRust({fd});
                        }}
                    }}, 100);
                }}
            }});
            "#,
            ws = workspace_init, fd = json_data
        )
    } else if !workspace_init.is_empty() {
        // Workspace but no first file: render the tree, leave preview empty/drop-zone.
        format!(
            r#"
            window.addEventListener('DOMContentLoaded', function() {{
                {ws}
                if (typeof window.__showDropZone === 'function') {{
                    window.__showDropZone();
                }}
            }});
            "#,
            ws = workspace_init
        )
    } else {
        r#"
        window.addEventListener('DOMContentLoaded', function() {
            if (typeof window.__showDropZone === 'function') {
                window.__showDropZone();
            }
        });
        "#.to_string()
    };

    // Get the current executable directory to locate assets
    let exe_path = env::current_exe().unwrap();
    let exe_dir = exe_path.parent().unwrap();
    let assets_dir = exe_dir.join("assets");

    // All-users installs sit in Program Files: see runtime_data_dir. Decided
    // before any webview exists, because WebView2 reads the variable when the
    // first environment is created and every window (preview, editor,
    // inspector) must share one folder or `localStorage` splits between them.
    let exe_dir_writable = dir_is_writable(exe_dir);
    let data_dir = runtime_data_dir(
        exe_dir,
        exe_dir_writable,
        env::var_os("LOCALAPPDATA").map(PathBuf::from),
    );
    if !exe_dir_writable {
        let _ = fs::create_dir_all(&data_dir);
        if env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_none() {
            env::set_var(
                "WEBVIEW2_USER_DATA_FOLDER",
                data_dir.join("md-previewer.exe.WebView2"),
            );
        }
    }

    dbg_log_init(&data_dir);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    dbg_log!("=== launch unix={} ===", stamp);
    dbg_log!("exe_path     = {:?}", exe_path);
    dbg_log!("assets_dir   = {:?}", assets_dir);
    dbg_log!("data_dir     = {:?} (exe dir writable: {})", data_dir, exe_dir_writable);
    dbg_log!("assets meta  = {:?}", assets_dir.metadata().map(|m| m.is_dir()));
    let marp_dir = assets_dir.join("marp");
    dbg_log!("marp_dir     = {:?}", marp_dir);
    dbg_log!("marp meta    = {:?}", marp_dir.metadata().map(|m| m.is_dir()));

    // Discover user-defined style sheets dropped into assets/. `editor.css`
    // is reserved for the editor window and excluded from the preview's
    // M-key style cycle.
    let user_styles: Vec<String> = match fs::read_dir(&assets_dir) {
        Ok(rd) => rd
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.is_file() && p.extension().and_then(|s| s.to_str()).map(|s| s.eq_ignore_ascii_case("css")).unwrap_or(false) {
                    let name = p.file_name().and_then(|n| n.to_str()).map(String::from);
                    match name.as_deref() {
                        Some(n) if n.eq_ignore_ascii_case("editor.css") => None,
                        _ => name,
                    }
                } else { None }
            })
            .collect(),
        Err(e) => {
            dbg_log!("read_dir(assets_dir) FAILED: {}", e);
            Vec::new()
        }
    };
    let user_styles_json = serde_json::to_string(&user_styles).unwrap_or_else(|_| "[]".into());
    dbg_log!("user_styles  = {}", user_styles_json);

    // For each <base>.css discovered above, probe for a sibling <base>_export.js.
    // If present, the css participates in the style-specific exporter dispatch
    // performed by exportHtml() in assets/index.html. The general export path
    // is used when no entry exists for the active style.
    let mut style_exporters: HashMap<String, String> = HashMap::new();
    for css in &user_styles {
        if let Some(base) = css.strip_suffix(".css").or_else(|| css.strip_suffix(".CSS")) {
            let js_name = format!("{}_export.js", base);
            if assets_dir.join(&js_name).is_file() {
                style_exporters.insert(css.clone(), js_name);
            }
        }
    }
    let style_exporters_json = serde_json::to_string(&style_exporters).unwrap_or_else(|_| "{}".into());
    dbg_log!("style_exporters = {}", style_exporters_json);

    // Discover user-defined Marp themes dropped into assets/marp/
    let marp_themes: Vec<String> = match fs::read_dir(&marp_dir) {
        Ok(rd) => rd
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.is_file() && p.extension().and_then(|s| s.to_str()).map(|s| s.eq_ignore_ascii_case("css")).unwrap_or(false) {
                    p.file_name().and_then(|n| n.to_str()).map(String::from)
                } else { None }
            })
            .collect(),
        Err(e) => {
            dbg_log!("read_dir(assets/marp) FAILED: {}", e);
            Vec::new()
        }
    };
    let marp_themes_json = serde_json::to_string(&marp_themes).unwrap_or_else(|_| "[]".into());
    dbg_log!("marp_themes  = {}", marp_themes_json);

    // The TikZ engine is NOT bundled by the installer: it is GPL/LPPL, so the
    // "tikz" task fetches it from upstream at install time instead (see
    // installer/md-previewer.iss). Probe for it the same way style_exporters
    // probes for its sibling .js and tell the preview, so a document with a
    // tikz block can say "not installed" rather than "failed to load", and so
    // ensureTikz() can skip injecting a <script> that could only 404.
    let tikz_available = assets_dir.join("libs/tikzjax/dist/tikzjax.js").is_file();
    dbg_log!("tikz_available = {}", tikz_available);

    let app_version_json =
        serde_json::to_string(env!("CARGO_PKG_VERSION")).unwrap_or_else(|_| "\"\"".into());
    // In capture mode, tell the preview to emit `renderdone:` after the initial
    // render settles and to expose `window.__prepareCapture(index)`.
    let capture_init = match &capture_config {
        Some(c) => format!("window.__captureConfig = {{ scale: {} }};\n", c.scale),
        // `--export-html` shares the capture-mode pins (font / width scale at
        // 1, no update check) but never calls __prepareCapture.
        None if html_out.is_some() => "window.__captureConfig = { scale: 1, html: true };\n".to_string(),
        // `--check` shares the same pins; `check` tells the preview to skip the
        // review sidecar (a report is about the document, not the comments).
        None if check_out.is_some() => "window.__captureConfig = { scale: 1, check: true };\n".to_string(),
        None => String::new(),
    };
    let init_script = format!(
        "window.__appVersion = {};\nwindow.__userStyles = {};\nwindow.__marpThemes = {};\nwindow.__styleExporters = {};\nwindow.__tikzAvailable = {};\n{}{}",
        app_version_json, user_styles_json, marp_themes_json, style_exporters_json, tikz_available, capture_init, init_script
    );

    // Opt-in auto-update (Windows-only, off unless an `update.json` config is
    // present — see `updater`). Holds the prefetched installer info once the
    // background check confirms a newer version; the `update:install` IPC reads
    // it. Absent config ⇒ no thread, no network, offline as before.
    let update_ready: Arc<Mutex<Option<updater::UpdateReady>>> = Arc::new(Mutex::new(None));
    // Set by the `update:onexit` IPC ("終了後に更新"): the update is reserved and
    // run — without a relaunch — from the CloseRequested arm of the event loop.
    // `Arc<Mutex<bool>>` rather than an atomic purely so it reads like
    // `update_ready` next to it; both locks are taken together at exit.
    let install_on_exit: Arc<Mutex<bool>> = Arc::new(Mutex::new(false));
    // ⚠ Only the share provider can publish `update_ready` before its transfer
    // finishes — an `https://` asset is not a file until it is downloaded, so
    // for the GitHub default `update_ready` stays `None` for the first few
    // seconds the banner is up. These two cover that window: `update_fetching`
    // says the download is still in flight (so a click can wait rather than be
    // told "no"), and `install_when_ready` records a click that arrived during
    // it, which the prefetch worker honours as soon as it has a path.
    // ⚠ Both are read under the `update_ready` lock, always taken FIRST, so a
    // click landing exactly as the worker publishes cannot see a torn state.
    let update_fetching: Arc<Mutex<bool>> = Arc::new(Mutex::new(false));
    let install_when_ready: Arc<Mutex<bool>> = Arc::new(Mutex::new(false));
    // Whether this process is in `--export-png` capture mode. `capture_config`
    // itself moves into the event loop further down, and the IPC handler is
    // built before that, so both need this plain flag instead. `bool: Copy`, so
    // the `move` IPC closure copies it and it stays usable for the watchdog.
    // `--export-html` is headless too: same hidden window, same update ban.
    let is_capture = capture_config.is_some() || html_out.is_some() || check_out.is_some();
    let is_html_export = html_out.is_some();
    let is_check = check_out.is_some();
    // Owned inputs for the update worker, which no longer runs here: the check
    // is kicked off only once the preview reports its initial render (see the
    // `StartUpdateCheck` arm). `load_config` used to run on this thread before
    // the webview even existed — two untimed `fs::read` ahead of first paint —
    // and the worker used to start before `build()` below, so its share I/O
    // competed with webview creation and with the `app://` asset reads for the
    // document the user is waiting on. Both now happen after content is up.
    // `assets_dir` moves into `editor_assets_dir` later, so clone it here.
    let upd_exe_dir = exe_dir.to_path_buf();
    let upd_assets_dir = assets_dir.clone();

    // Clone current_dir for use in the protocol handler closure
    let current_dir_clone = current_dir.clone();
    let assets_dir_for_proto = assets_dir.clone();

    // Create webview with custom protocol handler
    let mut webview_builder = WebViewBuilder::new(window)?
        .with_custom_protocol("app".into(), move |request| {
            let assets_dir = &assets_dir_for_proto;
            let path = request.uri().path();

            // JS-side forensic log bridge: GET app://localhost/__log/<percent-encoded msg>
            // writes the decoded message to md-previewer.log.
            if let Some(rest) = path.strip_prefix("/__log/") {
                let decoded = urlencoding::decode(rest)
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| rest.to_string());
                dbg_log!("[js] {}", decoded);
                return Ok(Response::builder()
                    .status(204)
                    .header("Access-Control-Allow-Origin", "*")
                    .body(Vec::<u8>::new().into())
                    .unwrap());
            }

            // The installed font families, for the S modal's 本文のフォント row. The
            // editor's own handler serves the same route.
            if path == "/system-fonts" {
                return system_fonts_response();
            }

            // ```linkcard thumbnails, downloaded by `linkcard::resolve` into the
            // card cache. The segment must be exactly a cache key (16 hex) — never
            // a path — and this arm only reads disk: the network was the worker's.
            if let Some(key) = path.strip_prefix("/linkcard-img/") {
                if linkcard::is_valid_key(key) {
                    if let Ok(bytes) = fs::read(linkcard::image_path(&linkcard::cache_dir(), key)) {
                        if let Some(mime) = linkcard::sniff_image_mime(&bytes) {
                            return Ok(Response::builder()
                                .header("Content-Type", mime)
                                .header("Access-Control-Allow-Origin", "*")
                                .header("Cache-Control", "no-cache")
                                .body(bytes.into())
                                .unwrap());
                        }
                    }
                }
                return Ok(Response::builder()
                    .status(404)
                    .body(Vec::<u8>::new().into())
                    .unwrap());
            }

            // Check if this is a user file request (for relative images)
            if path.starts_with("/userfile/") {
                let file_path_str = &path["/userfile/".len()..];

                // URL decode the path (handle spaces, special characters)
                let decoded_path = urlencoding::decode(file_path_str)
                    .unwrap_or_else(|_| file_path_str.into());

                // Normalize path separators for Windows (convert / to \)
                let normalized_path = decoded_path.replace("/", std::path::MAIN_SEPARATOR_STR);
                let file_path = PathBuf::from(&normalized_path);

                // Resolve the path
                let resolved_path = if file_path.is_absolute() {
                    file_path
                } else {
                    // Resolve relative to current markdown file's directory
                    let current = current_dir_clone.lock().unwrap();
                    match current.as_ref() {
                        Some(dir) => {
                            // Normalize the path (handle ../ and ./)
                            let mut resolved = dir.clone();
                            for component in file_path.components() {
                                match component {
                                    std::path::Component::ParentDir => {
                                        resolved.pop();
                                    }
                                    std::path::Component::Normal(name) => {
                                        resolved.push(name);
                                    }
                                    std::path::Component::CurDir => {
                                        // Do nothing for ./
                                    }
                                    _ => {
                                        resolved.push(component);
                                    }
                                }
                            }
                            resolved
                        }
                        None => {
                            return Ok(Response::builder()
                                .status(404)
                                .body("No file loaded".as_bytes().to_vec().into())
                                .unwrap());
                        }
                    }
                };

                // Read and serve the user file. Honor an HTTP `Range` request so
                // WebView2 can seek/scrub videos (a full-body 200 makes the player
                // re-download from byte 0 on every seek and breaks duration probing).
                let range_header = request
                    .headers()
                    .get("Range")
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.to_string());

                match fs::metadata(&resolved_path) {
                    Ok(meta) => {
                        let total = meta.len();
                        let mime_type = get_mime_type(&resolved_path);
                        // The route previously sent no HTTP validator at all, which
                        // left a webview-side cache no way to tell a re-exported
                        // file from the one it already holds. The ```model3d engine
                        // keys its parsed-mesh LRU on this, so without it a model
                        // re-exported from a CAD tool would keep showing the stale
                        // mesh for the life of the session.
                        let last_modified = http_date(&meta);

                        match range_header.as_deref().and_then(|h| parse_byte_range(h, total)) {
                            Some((start, end)) => {
                                use std::io::{Read, Seek, SeekFrom};
                                let len = end - start + 1;
                                let body = (|| -> std::io::Result<Vec<u8>> {
                                    let mut f = std::fs::File::open(&resolved_path)?;
                                    f.seek(SeekFrom::Start(start))?;
                                    let mut buf = vec![0u8; len as usize];
                                    f.read_exact(&mut buf)?;
                                    Ok(buf)
                                })();
                                match body {
                                    Ok(buf) => Ok(Response::builder()
                                        .status(206)
                                        .header("Content-Type", mime_type)
                                        .header("Access-Control-Allow-Origin", "*")
                                        .header("Accept-Ranges", "bytes")
                                        .header("Content-Range", format!("bytes {}-{}/{}", start, end, total))
                                        .header("Content-Length", len.to_string())
                                        .header("Last-Modified", last_modified.clone())
                                        .body(buf.into())
                                        .unwrap()),
                                    Err(e) => {
                                        eprintln!("Failed to read range of {:?}: {}", resolved_path, e);
                                        Ok(Response::builder()
                                            .status(500)
                                            .body(format!("Read error: {:?}", resolved_path).into_bytes().into())
                                            .unwrap())
                                    }
                                }
                            }
                            None => match fs::read(&resolved_path) {
                                Ok(content) => Ok(Response::builder()
                                    .header("Content-Type", mime_type)
                                    .header("Access-Control-Allow-Origin", "*")
                                    .header("Accept-Ranges", "bytes")
                                    .header("Last-Modified", last_modified.clone())
                                    .body(content.into())
                                    .unwrap()),
                                Err(e) => {
                                    eprintln!("Failed to read user file {:?}: {}", resolved_path, e);
                                    dbg_log!("userfile 404 uri={} resolved={:?} err={}", path, resolved_path, e);
                                    Ok(Response::builder()
                                        .status(404)
                                        .body(format!("File not found: {:?}", resolved_path).into_bytes().into())
                                        .unwrap())
                                }
                            },
                        }
                    }
                    Err(e) => {
                        eprintln!("Failed to stat user file {:?}: {}", resolved_path, e);
                        dbg_log!("userfile 404 uri={} resolved={:?} err={}", path, resolved_path, e);
                        Ok(Response::builder()
                            .status(404)
                            .body(format!("File not found: {:?}", resolved_path).into_bytes().into())
                            .unwrap())
                    }
                }
            } else {
                // Original asset file handling
                let file_path = if path == "/" || path == "/index.html" {
                    assets_dir.join("index.html")
                } else {
                    // Remove leading slash and construct path
                    assets_dir.join(&path[1..])
                };

                // Read the file
                match fs::read(&file_path) {
                    Ok(content) => {
                        let mime_type = get_mime_type(&file_path);
                        Ok(Response::builder()
                            .header("Content-Type", mime_type)
                            .header("Access-Control-Allow-Origin", "*")
                            .body(content.into())
                            .unwrap())
                    }
                    Err(e) => {
                        eprintln!("Failed to read file {:?}: {}", file_path, e);
                        // /libs/ is included so a missing (never-downloaded) TikZ
                        // engine is diagnosable from md-previewer.log; a windowed
                        // release build has no console for the eprintln! above.
                        if path.starts_with("/marp/") || path.starts_with("/libs/") || path.ends_with(".css") {
                            dbg_log!("protocol 404 uri={} resolved={:?} err={}", path, file_path, e);
                        }
                        Ok(Response::builder()
                            .status(404)
                            .body(format!("File not found: {:?}", file_path).into_bytes().into())
                            .unwrap())
                    }
                }
            }
        })
        .with_url("app://localhost/index.html")?
        // Ctrl +/-/0 is NOT WebView2 browser zoom any more. That zoom is a
        // viewport-level device scale with no document representation, so it
        // never reached the PDF (CDP Page.printToPDF re-lays out for the paper
        // box at a fixed scale of 1). The preview now owns those keys itself
        // and drives --md-font-scale, a real layout multiplier that the PDF and
        // --export-png paths inherit because both print the live DOM.
        // This matches the editor window, which has never enabled it either
        // (src/editor_registry.rs) and implements its own font zoom.
        // Caveat: wry maps this one flag to both SetIsZoomControlEnabled and
        // SetIsPinchZoomEnabled. ⚠ That kills a precision-touchpad pinch too:
        // measured over CDP (Input.synthesizePinchGesture) it reaches the page as
        // ZERO wheel events while pinch is disabled. So pinch is switched back ON
        // right after build (enable_touchpad_pinch); the page then receives it as
        // cancelable Ctrl+wheel and cancels every one of them itself.
        .with_hotkeys_zoom(false);

    // Tracks which markdown file the previewer is currently rendering.
    let current_file: CurrentFile = Arc::new(Mutex::new(
        effective_file_path.as_ref().and_then(|p| {
            let abs_path = to_abs(p);
            if abs_path.exists() { Some(abs_path) } else { None }
        }),
    ));

    // Editor↔preview pairing registry. The editor window (when open) is held
    // here and routed only to/from this preview — no broadcast, no WS, no
    // chance of cross-file mixing.
    let editor_registry: EditorRegistry = EditorRegistry::new();
    // The (at most one) Mermaid inspector window. Read-only: it never writes
    // the document, so it takes no part in the save / suppression machinery.
    let inspector_registry: InspectorRegistry = InspectorRegistry::new();

    // Set of file paths whose next `notify` event should be suppressed because
    // we just wrote them ourselves (from the editor's Ctrl+S). Entries are
    // checked by the watcher thread and cleared on use; we also clear stale
    // entries on a 1.5s timeout to avoid lockout if the OS event never arrives.
    let suppressed_saves: SuppressedSaves = Arc::new(Mutex::new(HashSet::new()));

    // Capture-loop progress for `--export-png` mode; owned by the event loop.
    let capture_state: Arc<Mutex<Option<CaptureState>>> = Arc::new(Mutex::new(None));

    // Target path for an in-flight PDF export, stashed by PrintPdf while the
    // preview rasterizes its videos (__beforePdfPrint) and consumed by
    // PrintPdfNow once the JS posts `pdfprintready:`.
    let pending_pdf: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(None));

    let ipc_event_proxy = event_proxy.clone();
    let ipc_html_out = html_out.clone();
    let ipc_check_out = check_out.clone();
    let ipc_current_file = current_file.clone();
    let ipc_editor_registry = editor_registry.clone();
    let ipc_inspector_registry = inspector_registry.clone();
    let ipc_suppressed_saves = suppressed_saves.clone();
    // Owned copy of the install directory (exe_dir is a borrowed &Path) so the
    // `openinstalldir:` IPC branch can open it in Explorer from the move closure.
    let ipc_install_dir = exe_dir.to_path_buf();
    // Owned copy of this exe's own path so the `openmdnew:` branch can spawn a
    // second instance of it. `ipc_exe_path` below is #[cfg(windows)]-gated for
    // the updater, so this branch keeps its own un-gated clone.
    let ipc_self_exe = exe_path.clone();
    // Auto-update: the prefetched-installer handle + this exe's path, so the
    // `update:install` IPC branch can launch the silent installer + relaunch
    // (Windows-only; the install branch below is cfg-gated).
    #[cfg(windows)]
    let ipc_update_ready = update_ready.clone();
    #[cfg(windows)]
    let ipc_exe_path = exe_path.clone();
    // `update:onexit` only flips this flag; the install itself happens at exit.
    #[cfg(windows)]
    let ipc_install_on_exit = install_on_exit.clone();
    #[cfg(windows)]
    let ipc_update_fetching = update_fetching.clone();
    #[cfg(windows)]
    let ipc_install_when_ready = install_when_ready.clone();
    webview_builder = webview_builder.with_ipc_handler(move |window, message| {
        if let Some(name) = message.strip_prefix("settitle:") {
            window.set_title(&format_title(Some(name)));
        } else if let Some(path_str) = message.strip_prefix("openmdnew:") {
            // Ctrl+click on a `.md` link: open the target in a NEW previewer
            // window instead of navigating this one. No CustomEvent is involved
            // — this window's watcher / history / current_file stay untouched;
            // we merely start another process. Placed ahead of the `openmd:`
            // branch so the two prefixes can never be confused.
            let path = to_abs(&PathBuf::from(path_str));
            if path.is_file() && is_previewable_ext(&path) {
                let exe = ipc_self_exe.clone();
                // Read the parent's position here (the handler has the Window;
                // the worker thread must not touch it).
                let origin = next_cascade_origin(window);
                // Off-thread like the other spawn / dialog handlers so a slow
                // process launch never blocks the IPC thread.
                std::thread::spawn(move || spawn_new_previewer(&exe, &path, origin));
            } else {
                eprintln!("openmdnew: not a previewable file: {:?}", path);
                dbg_log!("openmdnew: rejected {:?}", path);
            }
        } else if let Some(path_str) = message.strip_prefix("openmd:") {
            let path = PathBuf::from(path_str);
            if path.is_dir() {
                if let Err(e) = ipc_event_proxy.send_event(CustomEvent::OpenDirectory(path)) {
                    eprintln!("Failed to dispatch OpenDirectory: {}", e);
                }
            } else if let Err(e) = ipc_event_proxy.send_event(CustomEvent::OpenFile(path)) {
                eprintln!("Failed to dispatch OpenFile: {}", e);
            }
        } else if let Some(path_str) = message.strip_prefix("opendir:") {
            let path = PathBuf::from(path_str);
            if let Err(e) = ipc_event_proxy.send_event(CustomEvent::OpenDirectory(path)) {
                eprintln!("Failed to dispatch OpenDirectory: {}", e);
            }
        } else if let Some(payload) = message.strip_prefix("exportdir:") {
            // Webview asks the host to write a folder of HTML pages mirroring the
            // workspace tree. Payload is JSON:
            // { "pages": [{"relPath":"foo/bar.html", "html":"<...>"}], "indexHtml": "<...>" }
            #[derive(Deserialize)]
            struct PagePayload { #[serde(rename = "relPath")] rel_path: String, html: String }
            #[derive(Deserialize)]
            struct ExportDirPayload {
                pages: Vec<PagePayload>,
                #[serde(rename = "indexHtml", default)]
                index_html: String,
                #[serde(rename = "rootName", default)]
                root_name: String,
                #[serde(default)]
                media: Vec<MediaItem>,
            }
            match serde_json::from_str::<ExportDirPayload>(payload) {
                Ok(p) => {
                    std::thread::spawn(move || {
                        let dialog = rfd::FileDialog::new()
                            .set_title(&format!("Choose output folder for {}", if p.root_name.is_empty() { "export" } else { &p.root_name }));
                        if let Some(out_dir) = dialog.pick_folder() {
                            for page in &p.pages {
                                let rel = page.rel_path.trim_start_matches(['/', '\\']);
                                let target = out_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                                if let Some(parent) = target.parent() {
                                    let _ = std::fs::create_dir_all(parent);
                                }
                                if let Err(e) = std::fs::write(&target, page.html.as_bytes()) {
                                    eprintln!("exportdir: failed to write {}: {}", target.display(), e);
                                }
                            }
                            copy_export_media(&out_dir, &p.media);
                            if !p.index_html.is_empty() {
                                let idx = out_dir.join("index.html");
                                match std::fs::write(&idx, p.index_html.as_bytes()) {
                                    Ok(()) => open_with_default(&idx),
                                    Err(e) => eprintln!("exportdir: failed to write index: {}", e),
                                }
                            }
                        }
                    });
                }
                Err(e) => eprintln!("exportdir: bad payload: {}", e),
            }
        } else if let (Some(payload), Some(out)) = (message.strip_prefix("exporthtmlcli:"), ipc_html_out.as_ref()) {
            // `--export-html`: the artifact, built headless. No dialog — the
            // path came from argv. Media is copied next to it exactly as the
            // dialog export does, so a local video still plays.
            #[derive(Deserialize)]
            struct CliExportPayload {
                #[serde(default)]
                html: Option<String>,
                #[serde(default)]
                media: Vec<MediaItem>,
                #[serde(default)]
                error: Option<String>,
            }
            let ok = match serde_json::from_str::<CliExportPayload>(payload) {
                Ok(CliExportPayload { html: Some(html), media, error: None }) => {
                    if let Some(parent) = out.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    match std::fs::write(out, html.as_bytes()) {
                        Ok(()) => {
                            if let Some(base) = out.parent() {
                                copy_export_media(base, &media);
                            }
                            dbg_log!("export-html: wrote {:?}", out);
                            true
                        }
                        Err(e) => {
                            dbg_log!("export-html: failed to write {:?}: {}", out, e);
                            false
                        }
                    }
                }
                Ok(p) => {
                    dbg_log!("export-html: page reported an error: {}", p.error.unwrap_or_default());
                    false
                }
                Err(e) => {
                    dbg_log!("export-html: bad payload: {}", e);
                    false
                }
            };
            let _ = ipc_event_proxy.send_event(CustomEvent::HtmlExportDone { ok });
        } else if let (Some(payload), Some(out)) = (message.strip_prefix("checkcli:"), ipc_check_out.as_ref()) {
            // `--check`: the preview's health report. The JSON is written as-is
            // (pretty-printed when it parses); the exit code says whether it
            // listed any problem, so a caller can branch without reading it.
            #[derive(Deserialize)]
            struct CheckPayload {
                #[serde(default)]
                issues: Vec<serde_json::Value>,
                #[serde(default)]
                error: Option<String>,
            }
            let code = match serde_json::from_str::<CheckPayload>(payload) {
                Ok(CheckPayload { error: Some(e), .. }) => {
                    dbg_log!("check: page reported an error: {}", e);
                    2
                }
                Ok(p) => {
                    let pretty = serde_json::from_str::<serde_json::Value>(payload)
                        .ok()
                        .and_then(|v| serde_json::to_string_pretty(&v).ok())
                        .unwrap_or_else(|| payload.to_string());
                    if let Some(parent) = out.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    match std::fs::write(out, pretty.as_bytes()) {
                        Ok(()) => {
                            dbg_log!("check: wrote {:?} ({} issue(s))", out, p.issues.len());
                            if p.issues.is_empty() { 0 } else { 1 }
                        }
                        Err(e) => {
                            dbg_log!("check: failed to write {:?}: {}", out, e);
                            2
                        }
                    }
                }
                Err(e) => {
                    dbg_log!("check: bad payload: {}", e);
                    2
                }
            };
            let _ = ipc_event_proxy.send_event(CustomEvent::CheckDone { code });
        } else if let Some(payload) = message.strip_prefix("savesidecar:") {
            // Review comments: rewrite (or, for an empty `content`, delete) the
            // open document's `<stem>.review.yaml`. The path is derived here,
            // never taken from the payload — see `sidecar_path_for`. Suppressed
            // like every self-write so the sidecar watcher does not echo it.
            // ⚠ Not `savefile:`: its EditorSavedContent arm would load the YAML
            // as the document.
            #[derive(Deserialize)]
            struct SidecarPayload { content: String }
            let target = ipc_current_file
                .lock()
                .unwrap()
                .as_deref()
                .and_then(sidecar_path_for);
            match (serde_json::from_str::<SidecarPayload>(payload), target) {
                (Ok(p), Some(path)) => {
                    let res = if p.content.trim().is_empty() {
                        suppress_watcher(&path, &ipc_suppressed_saves);
                        match fs::remove_file(&path) {
                            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                            _ => Ok(()),
                        }
                    } else {
                        write_suppressed(&path, p.content.as_bytes(), &ipc_suppressed_saves)
                    };
                    if let Err(e) = &res {
                        eprintln!("savesidecar: write failed for {:?}: {}", path, e);
                    }
                    let _ = ipc_event_proxy.send_event(CustomEvent::SidecarSaved { path, ok: res.is_ok() });
                }
                (Err(e), _) => eprintln!("savesidecar: bad payload: {}", e),
                (_, None) => eprintln!("savesidecar: no document open"),
            }
        } else if message == "sidecarwatch:" {
            let _ = ipc_event_proxy.send_event(CustomEvent::SidecarWatch);
        } else if let Some(payload) = message.strip_prefix("exporthtml:") {
            // Webview asks the host to save an HTML artifact via a native Save-As dialog.
            // Payload is JSON: { "suggestedName": "...", "html": "..." }.
            #[derive(Deserialize)]
            struct ExportPayload {
                #[serde(rename = "suggestedName")] suggested_name: String,
                html: String,
                #[serde(default)]
                media: Vec<MediaItem>,
            }
            match serde_json::from_str::<ExportPayload>(payload) {
                Ok(p) => {
                    let initial_dir = current_file_dir(&ipc_current_file);
                    let export_proxy = ipc_event_proxy.clone();
                    // rfd's save_file() blocks; run on a worker thread so we don't tie up
                    // the IPC handler and (more importantly) so dialog errors don't
                    // propagate as a hung webview.
                    std::thread::spawn(move || {
                        // Two filters so the user picks the format in the Save dialog.
                        // If the chosen path is `.pdf` we print the live webview to
                        // PDF instead (the pre-built HTML artifact is discarded).
                        let dialog = with_initial_dir(
                            rfd::FileDialog::new()
                                .add_filter("HTML", &["html"])
                                .add_filter("PDF", &["pdf"])
                                .set_file_name(&p.suggested_name),
                            initial_dir,
                        );
                        if let Some(path) = dialog.save_file() {
                            let is_pdf = path
                                .extension()
                                .map(|e| e.eq_ignore_ascii_case("pdf"))
                                .unwrap_or(false);
                            if is_pdf {
                                // PDF must be produced on the UI thread (COM STA);
                                // hand off to the main loop.
                                let _ = export_proxy.send_event(CustomEvent::PrintPdf(path));
                            } else {
                                match std::fs::write(&path, p.html.as_bytes()) {
                                    Ok(()) => {
                                        if let Some(base) = path.parent() {
                                            copy_export_media(base, &p.media);
                                        }
                                        open_with_default(&path);
                                    }
                                    Err(e) => eprintln!("export: failed to write {}: {}", path.display(), e),
                                }
                            }
                        }
                    });
                }
                Err(e) => eprintln!("export: bad payload: {}", e),
            }
        } else if let Some(payload) = message.strip_prefix("savefigure:") {
            // Right-click → "Save as SVG / PNG" on one rendered figure. The webview
            // has already produced the bytes (XMLSerializer for an inline <svg>,
            // canvas.toDataURL for kataskeve3d / model3d, Plotly.toImage for a
            // chart) and hands them over base64-encoded, so one payload shape covers
            // both the text and the binary format.
            #[derive(Deserialize)]
            struct SaveFigurePayload {
                #[serde(rename = "suggestedName")] suggested_name: String,
                ext: String,
                data: String,
            }
            match serde_json::from_str::<SaveFigurePayload>(payload)
                .map_err(|e| format!("bad payload: {}", e))
                .and_then(|p| {
                    // Decode up front, so a malformed payload never gets as far as
                    // showing the user a dialog it cannot honour.
                    parse_figure_payload(&p.ext, &p.data).map(|f| (p.suggested_name, f))
                })
            {
                Ok((suggested_name, fig)) => {
                    // Read the window-owned state HERE; the worker gets values only.
                    let initial_dir = current_file_dir(&ipc_current_file);
                    let fig_proxy = ipc_event_proxy.clone();
                    // rfd's save_file() blocks — same worker-thread pattern as the
                    // `exporthtml:` / `newfile:` handlers.
                    std::thread::spawn(move || {
                        let filter = fig.ext.to_ascii_uppercase();
                        let dialog = with_initial_dir(
                            rfd::FileDialog::new()
                                .add_filter(&filter, &[fig.ext.as_str()])
                                .set_file_name(&suggested_name),
                            initial_dir,
                        );
                        // No path chosen: the user cancelled. Post nothing, so they
                        // get no message about their own cancel.
                        let mut path = match dialog.save_file() { Some(x) => x, None => return };
                        // The format was chosen by the menu item, not by the typed
                        // name, so make the name agree (same guard as `newfile:`).
                        let has_ext = path
                            .extension()
                            .map(|e| e.eq_ignore_ascii_case(&fig.ext))
                            .unwrap_or(false);
                        if !has_ext {
                            path.set_extension(&fig.ext);
                        }
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default();
                        // No watcher suppression is needed: a non-.md Create is
                        // ignored in workspace mode, and single-file mode only fires
                        // for the watched path itself.
                        let ok = match std::fs::write(&path, &fig.bytes) {
                            Ok(()) => true,
                            Err(e) => {
                                eprintln!("savefigure: failed to write {}: {}", path.display(), e);
                                false
                            }
                        };
                        let _ = fig_proxy.send_event(CustomEvent::FigureSaveDone { ok, name });
                    });
                }
                Err(e) => eprintln!("savefigure: {}", e),
            }
        } else if let Some(payload) = message.strip_prefix("copyfigure:") {
            // Right-click → "Copy as SVG / PNG": `savefigure:`'s payload without the
            // name, plus (for PNG) a CF_DIB the webview decoded for us — the host
            // has no PNG decoder. A bad `dib` costs only that format, not the copy.
            #[derive(Deserialize)]
            struct CopyFigurePayload {
                ext: String,
                data: String,
                #[serde(default)]
                dib: Option<String>,
            }
            match serde_json::from_str::<CopyFigurePayload>(payload)
                .map_err(|e| format!("bad payload: {}", e))
                .and_then(|p| parse_figure_payload(&p.ext, &p.data).map(|f| (f, p.dib)))
            {
                Ok((fig, dib)) => {
                    let dib = dib.and_then(|d| {
                        parse_figure_dib(&d).map_err(|e| eprintln!("copyfigure: {}", e)).ok()
                    });
                    let copy_proxy = ipc_event_proxy.clone();
                    // Off the IPC thread: Clipboard::new_attempts() retries while
                    // another process holds the clipboard.
                    std::thread::spawn(move || {
                        let ok = match crate::clipboard_win::set_figure(&fig.ext, &fig.bytes, dib.as_deref()) {
                            Ok(()) => true,
                            Err(e) => {
                                eprintln!("copyfigure: {}", e);
                                false
                            }
                        };
                        let _ = copy_proxy.send_event(CustomEvent::FigureCopyDone { ok });
                    });
                }
                Err(e) => {
                    eprintln!("copyfigure: {}", e);
                    let _ = ipc_event_proxy.send_event(CustomEvent::FigureCopyDone { ok: false });
                }
            }
        } else if let Some(payload) = message.strip_prefix("linkcard:") {
            // ```linkcard metadata request: `{url, cacheOnly}`. The fetch (page +
            // thumbnail, each under its own wall-clock cap) runs off the IPC
            // thread and is always answered, so the preview's pending card never
            // waits on a lost message — it has its own timeout regardless.
            #[derive(Deserialize)]
            struct LinkCardPayload {
                url: String,
                #[serde(default, rename = "cacheOnly")]
                cache_only: bool,
            }
            match serde_json::from_str::<LinkCardPayload>(payload) {
                Ok(p) => {
                    let lc_proxy = ipc_event_proxy.clone();
                    std::thread::spawn(move || {
                        let meta = linkcard::resolve(&p.url, p.cache_only);
                        let json = serde_json::to_string(&meta)
                            .unwrap_or_else(|_| r#"{"ok":false}"#.to_string());
                        let _ = lc_proxy.send_event(CustomEvent::LinkCardDone { url: p.url, json });
                    });
                }
                Err(e) => eprintln!("linkcard: bad payload: {}", e),
            }
        } else if let Some(payload) = message.strip_prefix("savefigures:") {
            // Right-click on empty preview space → "save every figure". The whole
            // batch arrives in ONE payload and the host runs ONE folder dialog —
            // the `exportdir:` shape, not a streamed session. A session would need
            // host-side state with a lifetime (what if the document reloads between
            // the pick and the writes?) and would have to break the "a cancelled
            // dialog says nothing" contract to report the cancel back.
            #[derive(Deserialize)]
            struct BatchItem { name: String, ext: String, data: String }
            #[derive(Deserialize)]
            struct SaveFiguresPayload {
                items: Vec<BatchItem>,
                // Figures the webview itself could not serialize. Carried through
                // so one toast covers serialization, validation and write failures.
                #[serde(default)]
                failed: usize,
            }
            match serde_json::from_str::<SaveFiguresPayload>(payload) {
                Ok(p) => {
                    // Decode and validate every item up front, same as the single
                    // save: a dialog we cannot honour is never shown.
                    let mut files: Vec<FigureFile> = Vec::with_capacity(p.items.len());
                    let mut failed = p.failed;
                    for it in &p.items {
                        match parse_figure_batch_item(&it.name, &it.ext, &it.data) {
                            Ok(f) => files.push(f),
                            Err(e) => {
                                eprintln!("savefigures: dropped {:?}: {}", it.name, e);
                                failed += 1;
                            }
                        }
                    }
                    if files.is_empty() {
                        // Nothing to write: report instead of opening a picker, or
                        // the preview would sit waiting on an ack that never comes.
                        let _ = ipc_event_proxy
                            .send_event(CustomEvent::FiguresSaveDone { saved: 0, failed });
                    } else {
                        // Window-owned state read HERE; the worker gets values only.
                        let initial_dir = current_file_dir(&ipc_current_file);
                        let figs_proxy = ipc_event_proxy.clone();
                        std::thread::spawn(move || {
                            let dialog = with_initial_dir(
                                rfd::FileDialog::new().set_title("Choose a folder for the figures"),
                                initial_dir,
                            );
                            // Cancelled: post nothing (the `savefigure:` contract).
                            let dir = match dialog.pick_folder() { Some(d) => d, None => return };
                            let mut saved = 0usize;
                            for f in &files {
                                // One path component, proven by sanitize_figure_name —
                                // so no create_dir_all, and no escape from `dir`.
                                // An existing file is overwritten: the names are
                                // deterministic, so re-running is a refresh, not litter.
                                let target = dir.join(&f.name);
                                match std::fs::write(&target, &f.bytes) {
                                    Ok(()) => saved += 1,
                                    Err(e) => {
                                        eprintln!("savefigures: failed to write {}: {}", target.display(), e);
                                        failed += 1;
                                    }
                                }
                            }
                            let _ = figs_proxy
                                .send_event(CustomEvent::FiguresSaveDone { saved, failed });
                        });
                    }
                }
                Err(e) => eprintln!("savefigures: bad payload ({} bytes): {}", payload.len(), e),
            }
        } else if message == "fullscreen:toggle" {
            if let Err(e) = ipc_event_proxy.send_event(CustomEvent::ToggleFullscreen) {
                eprintln!("Failed to dispatch ToggleFullscreen: {}", e);
            }
        } else if let Some(payload) = message.strip_prefix("pdfprintready:") {
            // Preview finished preparing the DOM (video → still frames, and for a
            // Marp deck the one-slide-per-page layout); run the print now. The
            // payload reports the paper size that layout expects, in CSS px.
            // Anything unparseable or non-positive falls back to the A4 default.
            let page_px = parse_pdf_page_size(payload);
            if let Err(e) = ipc_event_proxy.send_event(CustomEvent::PrintPdfNow { page_px }) {
                eprintln!("Failed to dispatch PrintPdfNow: {}", e);
            }
        } else if message == "openinstalldir:" {
            // Open the install directory (exe + assets) in Explorer (Ctrl+D).
            // Off-thread like the other dialog/spawn handlers so the IPC thread
            // is never blocked.
            let dir = ipc_install_dir.clone();
            std::thread::spawn(move || {
                if let Err(e) = std::process::Command::new("explorer").arg(&dir).spawn() {
                    eprintln!("openinstalldir: failed to open {}: {}", dir.display(), e);
                }
            });
        } else if message == "update:install" {
            // User accepted the update banner. Launch the (prefetched) silent
            // installer + relaunch, then quit so the running exe unlocks for
            // in-place replacement. Windows-only (updater is cfg(windows)).
            #[cfg(windows)]
            {
                // ⚠ One lock for both reads. `update_ready` first, matching the
                // prefetch worker, so "not published yet" and "still fetching"
                // are observed as one consistent answer.
                let ready_guard = ipc_update_ready.lock().unwrap();
                let ready = ready_guard.clone();
                let fetching = *ipc_update_fetching.lock().unwrap();
                drop(ready_guard);

                match ready {
                    Some(r) => {
                        let exe = ipc_exe_path.clone();
                        let open_file = ipc_current_file.lock().unwrap().clone();
                        let proxy = ipc_event_proxy.clone();
                        std::thread::spawn(move || {
                            match updater::launch_installer_and_relaunch(
                                &r.setup_temp,
                                &exe,
                                open_file.as_deref(),
                            ) {
                                Ok(()) => {
                                    let _ = proxy.send_event(CustomEvent::QuitForUpdate);
                                }
                                Err(e) => {
                                    eprintln!("update:install: failed to launch installer: {}", e);
                                    dbg_log_write(&format!(
                                        "updater: failed to launch installer: {}",
                                        e
                                    ));
                                    let _ = proxy.send_event(CustomEvent::UpdateInstallFailed);
                                }
                            }
                        });
                    }
                    // Nothing launchable yet. If the download is still running,
                    // reserve the install and let the worker finish the job;
                    // otherwise it already failed, so say so instead of leaving
                    // the button spinning.
                    None if fetching => {
                        *ipc_install_when_ready.lock().unwrap() = true;
                        dbg_log_write("updater: install requested during download; reserved");
                        let _ = ipc_event_proxy.send_event(CustomEvent::UpdateInstallPending);
                    }
                    None => {
                        dbg_log_write("updater: install requested but no installer is available");
                        let _ = ipc_event_proxy.send_event(CustomEvent::UpdateInstallFailed);
                    }
                }
            }
        } else if message == "update:onexit" {
            // "終了後に更新": reserve only — keep working, and install when the
            // user closes the app. No thread and no `update_ready` read here;
            // the CloseRequested arm does the work (and does NOT relaunch).
            #[cfg(windows)]
            {
                *ipc_install_on_exit.lock().unwrap() = true;
                dbg_log_write("updater: install deferred to app exit");
            }
        } else if message == "newfile:" {
            // New document (Ctrl+N) — pick a save location via a native dialog,
            // create a blank `.md`, then open it through the normal OpenFile flow.
            let initial_dir = current_file_dir(&ipc_current_file);
            let proxy = ipc_event_proxy.clone();
            // rfd's save_file() blocks; run it off the IPC thread (same pattern as
            // the `exporthtml:` / `exportdir:` handlers).
            std::thread::spawn(move || {
                let dialog = with_initial_dir(
                    rfd::FileDialog::new()
                        .add_filter("Markdown", &["md", "markdown"])
                        .set_file_name("untitled.md"),
                    initial_dir,
                );
                if let Some(mut path) = dialog.save_file() {
                    // Ensure a markdown extension so the OpenFile handler accepts it.
                    let ok_ext = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|e| {
                            let e = e.to_ascii_lowercase();
                            e == "md" || e == "markdown"
                        })
                        .unwrap_or(false);
                    if !ok_ext {
                        path.set_extension("md");
                    }
                    // Create an empty file only for a new path. If the chosen path
                    // already exists, open it as-is (never truncate existing content).
                    if !path.exists() {
                        if let Err(e) = std::fs::write(&path, b"") {
                            eprintln!("newfile: failed to create {}: {}", path.display(), e);
                            return;
                        }
                    }
                    let _ = proxy.send_event(CustomEvent::OpenFile(path));
                }
            });
        } else if let Some(raw) = message.strip_prefix("openinspector:") {
            // Right-click → 「インスペクタで開く」. Spawning needs the event
            // loop's window target, so it goes through a CustomEvent.
            match inspector_registry::parse_inspector_payload(raw) {
                Some((json, file)) => {
                    let _ = ipc_event_proxy.send_event(CustomEvent::OpenInspectorWindow { json, file });
                }
                None => eprintln!("openinspector: unparsable payload"),
            }
        } else if let Some(raw) = message.strip_prefix("inspector:update:") {
            // The followed block was re-rendered with a new source. Pushed
            // straight from here (the IPC handler runs on the UI thread, as
            // `jumpto:` relies on too); a no-op when no inspector is open.
            if let Some((json, file)) = inspector_registry::parse_inspector_payload(raw) {
                ipc_inspector_registry.push(&json, &file, false);
            }
        } else if let Some(line_str) = message.strip_prefix("openeditor:") {
            let line = line_str.trim().parse::<u32>().unwrap_or(1);
            if let Err(e) = ipc_event_proxy.send_event(CustomEvent::OpenEditorWindow { line }) {
                eprintln!("Failed to dispatch OpenEditorWindow: {}", e);
            }
        } else if let Some(line_str) = message.strip_prefix("jumpto:") {
            // Preview click → tell the paired editor to jump to this line.
            if let Ok(line) = line_str.trim().parse::<u32>() {
                let cur = ipc_current_file.lock().unwrap().clone();
                if let Some(path) = cur {
                    ipc_editor_registry.push_jump_to_editor(&path, line);
                }
            }
        } else if let Some(payload) = message.strip_prefix("editor:save:") {
            // Editor saved → write to disk, suppress watcher, then re-render preview.
            #[derive(Deserialize)]
            struct SavePayload { path: String, content: String }
            match serde_json::from_str::<SavePayload>(payload) {
                Ok(p) => {
                    let path = PathBuf::from(&p.path);
                    match write_suppressed(&path, p.content.as_bytes(), &ipc_suppressed_saves) {
                        Ok(()) => {
                            let _ = ipc_event_proxy.send_event(CustomEvent::EditorSavedContent {
                                path,
                                content: p.content,
                            });
                        }
                        Err(e) => eprintln!("editor:save: failed: {}", e),
                    }
                }
                Err(e) => eprintln!("editor:save: bad payload: {}", e),
            }
        } else if let Some(payload) = message.strip_prefix("savefile:") {
            // Preview-initiated file write (currently used by the S-key Marp
            // theme picker to rewrite the front-matter `theme:` line). Same
            // disk write + watcher suppression as `editor:save:`, but also
            // pushes the new content into the paired editor (if any) so its
            // buffer doesn't drift from disk.
            #[derive(Deserialize)]
            struct SaveFilePayload { path: String, content: String }
            match serde_json::from_str::<SaveFilePayload>(payload) {
                Ok(p) => {
                    let path = PathBuf::from(&p.path);
                    match write_suppressed(&path, p.content.as_bytes(), &ipc_suppressed_saves) {
                        Ok(()) => {
                            ipc_editor_registry.push_file_to_editor(&path, &p.content);
                            let _ = ipc_event_proxy.send_event(CustomEvent::EditorSavedContent {
                                path,
                                content: p.content,
                            });
                        }
                        Err(e) => eprintln!("savefile: write failed: {}", e),
                    }
                }
                Err(e) => eprintln!("savefile: bad payload: {}", e),
            }
        } else if let Some(line_str) = message.strip_prefix("editor:cursor:") {
            if let Ok(line) = line_str.trim().parse::<u32>() {
                let _ = ipc_event_proxy.send_event(CustomEvent::EditorCursorMoved { line });
            }
        } else if message == "editor:close:" {
            let _ = ipc_event_proxy.send_event(CustomEvent::EditorCloseRequested);
        } else if message == "reload:" {
            let _ = ipc_event_proxy.send_event(CustomEvent::ReloadRequested);
        } else if let Some(json) = message.strip_prefix("assetwatch:") {
            match serde_json::from_str::<Vec<String>>(json) {
                Ok(list) => {
                    let dir = current_file_dir(&ipc_current_file);
                    let paths: Vec<PathBuf> = list
                        .iter()
                        .filter_map(|s| resolve_asset_path(s, dir.as_deref()))
                        .collect();
                    let _ = ipc_event_proxy.send_event(CustomEvent::AssetWatchSet(paths));
                }
                Err(e) => eprintln!("assetwatch: bad payload: {}", e),
            }
        } else if message == "csvwatchreset:" {
            let _ = ipc_event_proxy.send_event(CustomEvent::CsvWatchReset);
        } else if let Some(rel) = message.strip_prefix("csvwatch:") {
            // Resolve the (probably-relative) path against the directory of the
            // currently-loaded .md so the watcher can monitor it.
            let raw = PathBuf::from(rel);
            let abs = if raw.is_absolute() {
                Some(raw)
            } else {
                current_file_dir(&ipc_current_file).map(|d| d.join(&raw))
            };
            if let Some(p) = abs {
                let _ = ipc_event_proxy.send_event(CustomEvent::CsvWatch(p));
            }
        } else if let Some(payload) = message.strip_prefix("renderdone:") {
            // The initial render (incl. async Marp/mermaid/KaTeX) has settled,
            // and the reveal in loadFileFromRust has already run — the document
            // is on screen. Two consumers now:
            //   capture mode -> drive the per-slide capture loop (as before);
            //   normal mode  -> this is the "content is visible" moment, and the
            //                   only point at which the update check may touch
            //                   the share. The marp/slides payload is
            //                   capture-only, so there is nothing to parse here.
            if is_html_export {
                let _ = ipc_event_proxy.send_event(CustomEvent::HtmlExportStart);
            } else if is_check {
                let _ = ipc_event_proxy.send_event(CustomEvent::CheckStart);
            } else if is_capture {
                #[derive(Deserialize)]
                struct RenderDoneMsg { marp: bool, slides: usize }
                match serde_json::from_str::<RenderDoneMsg>(payload) {
                    Ok(m) => {
                        let _ = ipc_event_proxy.send_event(CustomEvent::CaptureStart {
                            marp: m.marp,
                            slides: m.slides,
                        });
                    }
                    Err(e) => dbg_log!("renderdone: bad payload: {}", e),
                }
            } else {
                let _ = ipc_event_proxy
                    .send_event(CustomEvent::StartUpdateCheck { watchdog: false });
            }
        } else if let Some(payload) = message.strip_prefix("captureready:") {
            // Capture mode: the preview has isolated slide `index` at 1280x720
            // and reports its clip rect + layout metrics. Hand off to the event
            // loop, which owns the webview lock for the CDP screenshot call.
            #[derive(Deserialize)]
            struct CaptureReadyMsg {
                index: usize,
                clip: CaptureClip,
                #[serde(default)]
                layout: Option<SlideLayout>,
            }
            match serde_json::from_str::<CaptureReadyMsg>(payload) {
                Ok(m) => {
                    let _ = ipc_event_proxy.send_event(CustomEvent::CaptureReady {
                        index: m.index,
                        clip: m.clip,
                        layout: m.layout,
                    });
                }
                Err(e) => dbg_log!("captureready: bad payload: {}", e),
            }
        }
    });

    // Drag-and-drop opening. On Windows, WebView2's own HTML5 drag-drop consumes
    // file drops over the webview, so JS `drop` events never carry a file path
    // (and only folders, which HTML5 can't accept, used to bubble up to tao's
    // `WindowEvent::DroppedFile`). Registering a wry file-drop handler revokes
    // WebView2's drop target and hands us the dropped items' real absolute paths —
    // the only way to learn a dropped file's path. We route them through the same
    // OpenDirectory / OpenFile / OpenImage pipelines as double-click / CLI /
    // cross-file navigation, so `current_dir` / `current_file`, the file watcher,
    // and the editor pairing are all set up identically (pressing `E` then opens
    // the companion editor on a dropped file). Preference: directory > markdown >
    // image; other files are ignored. NOTE: this disables the webview's HTML5
    // drag-drop, so the JS `handleDrop` path in assets/index.html is now a
    // no-op fallback only.
    let file_drop_event_proxy = event_proxy.clone();
    webview_builder = webview_builder.with_file_drop_handler(move |_window, event| {
        if let wry::webview::FileDropEvent::Dropped(paths) = event {
            if let Some(dir) = paths.iter().find(|p| p.is_dir()) {
                let _ = file_drop_event_proxy.send_event(CustomEvent::OpenDirectory(dir.clone()));
            } else if let Some(md) = paths.iter().find(|p| is_markdown_ext(p)) {
                let _ = file_drop_event_proxy.send_event(CustomEvent::OpenFile(md.clone()));
            } else if let Some(mdx) = paths.iter().find(|p| mdx::is_mdx_ext(p)) {
                let _ = file_drop_event_proxy.send_event(CustomEvent::OpenFile(mdx.clone()));
            } else if let Some(img) = paths.iter().find(|p| is_image_ext(p)) {
                let _ = file_drop_event_proxy.send_event(CustomEvent::OpenImage(img.clone()));
            }
        }
        // The return value is ignored by wry's Windows webview2 file-drop impl
        // (the drop is always consumed since WebView2's HTML5 DnD was revoked).
        false
    });

    // Add initialization script if we have a file to load
    if !init_script.is_empty() {
        webview_builder = webview_builder.with_initialization_script(&init_script);
    }

    let webview = webview_builder.build()?;
    #[cfg(windows)]
    enable_touchpad_pinch(&webview);
    // Clear any zoom factor WebView2 persisted per-origin in the user data
    // folder while `with_hotkeys_zoom(true)` was still set: turning the zoom
    // control off stops the USER changing it but does not reset it, so an
    // upgrading install could otherwise be stuck at whatever it last pressed
    // with no way back. SetZoomFactor is independent of IsZoomControlEnabled.
    // Not repeated later: the StartUpdateCheck arm is the only post-render
    // hook with the webview in scope, and it documents that it takes no
    // webview lock so it cannot stall the loop.
    webview.zoom(1.0);
    let webview = Arc::new(Mutex::new(webview));

    // Update-check watchdog. The check is normally kicked off by the preview's
    // `renderdone:` (see the IPC branch) so that content always wins the race,
    // but a page that dies before that signal, a render that hangs, or a launch
    // with no file at all would then never check. This one-shot timer is the
    // floor; the event loop takes whichever trigger arrives first. Timed from
    // here, not from process start, so it measures "time since the UI existed".
    // Never in capture mode: `--export-png` must stay completely update-free.
    if !is_capture {
        let proxy = event_proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(UPDATE_WATCHDOG_MS));
            let _ = proxy.send_event(CustomEvent::StartUpdateCheck { watchdog: true });
        });
    }
    // `--export-html` must always end: a render that never reports done (or a
    // page that never answers) exits 1 here instead of idling hidden forever.
    if is_html_export {
        let proxy = event_proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(HTML_EXPORT_WATCHDOG_MS));
            dbg_log_write("export-html: watchdog fired");
            let _ = proxy.send_event(CustomEvent::HtmlExportDone { ok: false });
        });
    }
    if is_check {
        // Same budget as --export-html: it must outlast the page's own tikz wait.
        let proxy = event_proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(HTML_EXPORT_WATCHDOG_MS));
            dbg_log_write("check: watchdog fired");
            let _ = proxy.send_event(CustomEvent::CheckDone { code: 2 });
        });
    }

    // Setup swappable file watcher
    let (watcher_tx, watcher_rx) = std::sync::mpsc::channel();
    let watcher: Arc<Mutex<Option<RecommendedWatcher>>> = Arc::new(Mutex::new(
        recommended_watcher(watcher_tx).map_err(|e| {
            eprintln!("Failed to create file watcher: {}", e);
            e
        }).ok()
    ));
    let watched_path: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(None));
    // Tracks whether the active watch is a directory (workspace mode) or a file.
    let watched_is_dir: Arc<Mutex<bool>> = Arc::new(Mutex::new(false));
    // External CSV/TSV files referenced by ```plotly blocks in the current
    // document. The preview JS re-populates this set every render via the
    // CsvWatch / CsvWatchReset events. Used by the watcher thread to trigger
    // a re-render of the active .md when any tracked CSV changes on disk.
    let watched_csvs: Arc<Mutex<HashSet<PathBuf>>> = Arc::new(Mutex::new(HashSet::new()));
    // Local files the rendered preview references (images, videos), replaced
    // wholesale by every `assetwatch:` (AssetWatchSet). Membership is what the
    // watcher thread tests; `asset_own_watches` is the subset that holds a watch
    // of its own — in workspace mode a file under the root is already covered by
    // the recursive root watch, so only files outside it get one.
    let watched_assets: Arc<Mutex<HashSet<PathBuf>>> = Arc::new(Mutex::new(HashSet::new()));
    let mut asset_own_watches: HashSet<PathBuf> = HashSet::new();

    // Initial watch: directory if workspace was provided, else the file.
    if let Some(ref dpath) = dir_path {
        if let Some(w) = watcher.lock().unwrap().as_mut() {
            match w.watch(dpath, RecursiveMode::Recursive) {
                Ok(()) => {
                    *watched_path.lock().unwrap() = Some(dpath.clone());
                    *watched_is_dir.lock().unwrap() = true;
                }
                Err(e) => eprintln!("Failed to watch directory: {}", e),
            }
        }
    } else if let Some(ref path) = file_path {
        // For an `.mdx` bundle, watch the archive itself (not the extracted
        // temp entry) so external edits to the `.mdx` trigger a re-extract.
        let watch_target = mdx_session
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.mdx_path.clone())
            .unwrap_or_else(|| path.clone());
        if let Some(w) = watcher.lock().unwrap().as_mut() {
            match w.watch(&watch_target, RecursiveMode::NonRecursive) {
                Ok(()) => *watched_path.lock().unwrap() = Some(watch_target),
                Err(e) => eprintln!("Failed to watch file: {}", e),
            }
        }
    }

    // Spawn receiver thread that forwards notify events to the event loop.
    // In dir mode: distinguish between "active file modified" (FileChanged) and
    // "other .md file created/removed/renamed" (DirectoryChanged → tree rebuild).
    {
        let event_proxy_clone = event_proxy.clone();
        let watched_path_clone = watched_path.clone();
        let watched_is_dir_clone = watched_is_dir.clone();
        let current_file_clone = current_file.clone();
        let suppressed = suppressed_saves.clone();
        let watched_csvs_clone = watched_csvs.clone();
        let watched_assets_clone = watched_assets.clone();
        std::thread::spawn(move || {
            loop {
                match watcher_rx.recv() {
                    Ok(Ok(event)) => {
                        let is_dir = *watched_is_dir_clone.lock().unwrap();
                        let kind = event.kind.clone();
                        let paths = event.paths.clone();
                        // Suppress events for paths we just saved ourselves.
                        let all_suppressed = {
                            let s = suppressed.lock().unwrap();
                            !paths.is_empty() && paths.iter().all(|p| s.contains(p))
                        };
                        if all_suppressed { continue; }
                        // A referenced image / video was rewritten → the preview
                        // re-fetches it (independent of, and in addition to, any
                        // re-render of the document itself below).
                        let asset_dirty = matches!(
                            kind,
                            notify::EventKind::Modify(_) | notify::EventKind::Create(_)
                        ) && {
                            let assets = watched_assets_clone.lock().unwrap();
                            if assets.is_empty() {
                                false
                            } else {
                                let csvs = watched_csvs_clone.lock().unwrap();
                                let active = if is_dir {
                                    current_file_clone.lock().unwrap().clone()
                                } else {
                                    watched_path_clone.lock().unwrap().clone()
                                };
                                paths.iter().any(|p| is_changed_asset(p, &assets, active.as_deref(), &csvs))
                            }
                        };
                        if asset_dirty {
                            let _ = event_proxy_clone.send_event(CustomEvent::AssetChanged);
                        }
                        if is_dir {
                            // Workspace mode: branch by event kind.
                            let mut tree_dirty = false;
                            let mut active_dirty = false;
                            let cur = current_file_clone.lock().unwrap().clone();
                            let csvs = watched_csvs_clone.lock().unwrap().clone();
                            for p in &paths {
                                let is_md = is_markdown_ext(p);
                                let is_tracked_csv = csvs.iter().any(|c| paths_equal(p, c));
                                match &kind {
                                    notify::EventKind::Create(_) | notify::EventKind::Remove(_) => {
                                        if is_md || p.is_dir() { tree_dirty = true; }
                                    }
                                    notify::EventKind::Modify(notify::event::ModifyKind::Name(_)) => {
                                        tree_dirty = true;
                                    }
                                    notify::EventKind::Modify(_) => {
                                        if let Some(c) = cur.as_ref() {
                                            if paths_equal(p, c) { active_dirty = true; }
                                        }
                                        if is_tracked_csv { active_dirty = true; }
                                        // Any .md edit may change its heading list,
                                        // so refresh the sidebar tree too.
                                        if is_md { tree_dirty = true; }
                                    }
                                    _ => {}
                                }
                            }
                            if active_dirty {
                                if let Some(p) = cur {
                                    let _ = event_proxy_clone.send_event(CustomEvent::FileChanged(p));
                                }
                            }
                            if tree_dirty {
                                let _ = event_proxy_clone.send_event(CustomEvent::DirectoryChanged);
                            }
                            std::thread::sleep(Duration::from_millis(150));
                            while watcher_rx.try_recv().is_ok() {}
                        } else {
                            match kind {
                                notify::EventKind::Modify(_) | notify::EventKind::Create(_) => {
                                    // Event paths from notify may belong to the watched
                                    // .md, a tracked CSV, or noise we don't care about.
                                    // In all "fire a re-render" cases we re-render the
                                    // active .md, since the CSV is consumed by its
                                    // ```plotly blocks.
                                    let active = watched_path_clone.lock().unwrap().clone();
                                    let csvs = watched_csvs_clone.lock().unwrap().clone();
                                    let should_fire = paths.iter().any(|p| {
                                        active.as_ref().map_or(false, |a| paths_equal(p, a))
                                            || csvs.iter().any(|c| paths_equal(p, c))
                                    }) || paths.is_empty(); // empty path list → fall back to active
                                    if should_fire {
                                        if let Some(p) = active {
                                            if let Err(e) = event_proxy_clone.send_event(CustomEvent::FileChanged(p)) {
                                                eprintln!("Failed to send file change event: {}", e);
                                                break;
                                            }
                                        }
                                    }
                                    std::thread::sleep(Duration::from_millis(100));
                                    while watcher_rx.try_recv().is_ok() {}
                                }
                                _ => {}
                            }
                        }
                    }
                    Ok(Err(e)) => eprintln!("Watch error: {}", e),
                    Err(e) => {
                        eprintln!("Channel error: {}", e);
                        break;
                    }
                }
            }
        });
    }

    // Editor-window builder context. The editor is spawned lazily on the first
    // 'E' keypress and lives in `editor_registry` thereafter. Only these two need
    // their own binding: `assets_dir` is not otherwise used inside the event loop
    // (so it moves), and `suppressed_saves` is reached only through this alias.
    // `event_proxy` / `current_file` / `current_dir` are captured by the closure
    // directly, so aliasing them here would just be an extra clone.
    let editor_assets_dir = assets_dir;
    // Also used by the event loop to repack saves back into an open `.mdx` bundle.
    let evloop_suppressed = suppressed_saves.clone();
    // Capture config consumed by the CaptureStart arm (moved in — unused after).
    let evloop_capture_config = capture_config;
    // The update check runs at most once per process. Both triggers funnel
    // through the single-threaded StartUpdateCheck arm below, so this plain
    // `bool` owned by the event loop *is* the whole idempotency story — no
    // AtomicBool, no Once, nothing to reason about across threads.
    let mut update_check_started = false;
    // Review-comment sidecar watch (preview-review.md). A watcher of its own,
    // not a path on the shared one: the sidecar usually does not exist yet when
    // the document opens (an agent creates it), and notify cannot watch a
    // missing file — so this watches the document's FOLDER, non-recursively,
    // and its handler keeps only events for the one target path. Keeping it
    // off the shared watcher leaves that thread's single-file / workspace
    // routing untouched. Re-targeted on every `sidecarwatch:`; dropping the
    // watcher is the unwatch.
    let mut sidecar_watch: Option<(PathBuf, RecommendedWatcher)> = None;
    let sidecar_target: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(None));

    // Run event loop
    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                window_id,
                ..
            } => {
                // The inspector is read-only, so its close is unconditional. It
                // MUST be tested before the editor/preview split below, whose
                // `else` arm treats any other window as the preview and exits.
                if inspector_registry.is_inspector_window(window_id) {
                    inspector_registry.close();
                    stop_inspector_follow(&webview);
                    return;
                }
                // If the editor window was closed, just drop it. If the preview
                // (main) window was closed, exit.
                //
                // Either way, an editor holding unsaved edits gets to ask first
                // — `request_close_confirm` returning true means the answer is
                // still coming, and nothing here may destroy anything until it
                // arrives as `CustomEvent::EditorCloseDecision`. tao does not
                // close the window by itself, so simply returning is the veto.
                if editor_registry.is_editor_window(window_id) {
                    if editor_registry.is_dirty() && editor_registry.request_close_confirm(false) {
                        return;
                    }
                    // The editor is going away for real now (the veto above is
                    // the only thing that could have stopped it). Clear before
                    // the possible re-render below, so that render already sees
                    // no cursor and stamps no tint.
                    clear_editor_cursor(&webview);
                    if let Some(path) = editor_registry.close_take_dirty_path() {
                        if path.exists() {
                            load_and_render(&path, &webview, &current_dir, &current_file, &editor_registry);
                        }
                    }
                } else {
                    // Closing the preview takes the editor's unsaved buffer down
                    // with the process, so it is the same question.
                    if editor_registry.is_dirty() && editor_registry.request_close_confirm(true) {
                        return;
                    }
                    // "終了後に更新" was chosen earlier: this is the only
                    // user-initiated quit, so run the reserved install here.
                    #[cfg(windows)]
                    run_deferred_update(&install_on_exit, &update_ready);
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::WindowEvent {
                event: WindowEvent::DroppedFile(path),
                ..
            } => {
                // Drag-drop is normally handled by the wry file-drop handler
                // registered on the webview (see `with_file_drop_handler` above),
                // which has the real paths and routes folders / markdown / images.
                // This tao-level event is a fallback for any drop that bypasses it;
                // keep it folder-only as before.
                if path.is_dir() {
                    let _ = event_proxy.send_event(CustomEvent::OpenDirectory(path));
                }
            }
            Event::UserEvent(CustomEvent::ToggleFullscreen) => {
                if let Ok(wv) = webview.lock() {
                    let win = wv.window();
                    let next = if win.fullscreen().is_some() {
                        None
                    } else {
                        Some(tao::window::Fullscreen::Borderless(None))
                    };
                    win.set_fullscreen(next);
                }
            }
            Event::UserEvent(CustomEvent::FileChanged(path)) => {
                if mdx::is_mdx_ext(&path) {
                    // The watched `.mdx` changed on disk (external edit) —
                    // re-extract into a fresh temp dir and re-render its entry.
                    match mdx::open_mdx(&path) {
                        Ok(sess) => {
                            let entry = sess.entry.clone();
                            let display = path
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string());
                            *mdx_session.lock().unwrap() = Some(sess);
                            load_and_render_named(
                                &entry,
                                display.as_deref(),
                                &webview,
                                &current_dir,
                                &current_file,
                                &editor_registry,
                            );
                        }
                        Err(e) => eprintln!("mdx: re-extract failed for {:?}: {}", path, e),
                    }
                } else {
                    load_and_render(&path, &webview, &current_dir, &current_file, &editor_registry);
                }
            }
            Event::UserEvent(CustomEvent::AssetWatchSet(list)) => {
                let next: HashSet<PathBuf> = list.into_iter().collect();
                // In workspace mode the root's recursive watch already reports
                // every file under it; only a file outside it needs its own.
                let root = if *watched_is_dir.lock().unwrap() {
                    watched_path.lock().unwrap().clone()
                } else {
                    None
                };
                let want: HashSet<PathBuf> = next
                    .iter()
                    .filter(|p| root.as_deref().map_or(true, |r| !path_is_under(p, r)))
                    .cloned()
                    .collect();
                // Never unwatch a path some other role still needs (the document
                // itself, or a plotly / model3d file on the csvwatch channel).
                let active = watched_path.lock().unwrap().clone();
                let csvs = watched_csvs.lock().unwrap().clone();
                if let Some(w) = watcher.lock().unwrap().as_mut() {
                    for p in asset_own_watches.difference(&want) {
                        let shared = active.as_deref().map_or(false, |a| paths_equal(p, a))
                            || csvs.iter().any(|c| paths_equal(p, c));
                        if !shared {
                            let _ = w.unwatch(p);
                        }
                    }
                    for p in want.difference(&asset_own_watches) {
                        if let Err(e) = w.watch(p, RecursiveMode::NonRecursive) {
                            dbg_log!("assetwatch: cannot watch {:?}: {}", p, e);
                        }
                    }
                }
                asset_own_watches = want;
                *watched_assets.lock().unwrap() = next;
            }
            Event::UserEvent(CustomEvent::AssetChanged) => {
                if let Ok(wv) = webview.lock() {
                    eval_js_fn(&wv, "__onAssetChanged", &[]);
                }
            }
            Event::UserEvent(CustomEvent::ReloadRequested) => {
                let target = mdx_session
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|s| s.mdx_path.clone())
                    .or_else(|| current_file.lock().unwrap().clone());
                if let Some(t) = target {
                    let _ = event_proxy.send_event(CustomEvent::FileChanged(t));
                }
            }
            Event::UserEvent(CustomEvent::CsvWatchReset) => {
                // Flush all CSV watches. In workspace mode the root is watched
                // recursively so unwatching individual files would error — just
                // clear the membership set so the watcher thread stops triggering
                // re-renders for the previous document's CSVs.
                let prev: Vec<PathBuf> = {
                    let mut set = watched_csvs.lock().unwrap();
                    let v = set.iter().cloned().collect();
                    set.clear();
                    v
                };
                if !*watched_is_dir.lock().unwrap() {
                    if let Some(w) = watcher.lock().unwrap().as_mut() {
                        for p in &prev { let _ = w.unwatch(p); }
                    }
                }
            }
            Event::UserEvent(CustomEvent::CsvWatch(path)) => {
                let already = {
                    let mut set = watched_csvs.lock().unwrap();
                    if set.contains(&path) { true } else { set.insert(path.clone()); false }
                };
                if !already && !*watched_is_dir.lock().unwrap() {
                    if let Some(w) = watcher.lock().unwrap().as_mut() {
                        if let Err(e) = w.watch(&path, RecursiveMode::NonRecursive) {
                            eprintln!("Failed to watch CSV {:?}: {}", path, e);
                        }
                    }
                }
            }
            Event::UserEvent(CustomEvent::PrintPdf(path)) => {
                // Stash the target and ask the preview to rasterize its <video>
                // elements to still frames; the JS posts `pdfprintready:` when the
                // DOM is ready → PrintPdfNow performs the actual print. The handshake
                // is a no-op (immediate ready) for documents without videos.
                *pending_pdf.lock().unwrap() = Some(path);
                if let Ok(wv) = webview.lock() {
                    let _ = wv.evaluate_script("window.__beforePdfPrint && window.__beforePdfPrint()");
                }
            }
            Event::UserEvent(CustomEvent::PrintPdfNow { page_px }) => {
                let path = pending_pdf.lock().unwrap().take();
                if let Some(path) = path {
                    // Print the live webview to PDF on the UI thread (COM STA).
                    #[cfg(windows)]
                    {
                        if let Ok(wv) = webview.lock() {
                            pdf_win::print_current_to_pdf(&wv, path, page_px, event_proxy.clone());
                        }
                    }
                    #[cfg(not(windows))]
                    {
                        let _ = (path, page_px);
                    }
                }
            }
            Event::UserEvent(CustomEvent::PdfExportDone { ok, path }) => {
                // Restore the swapped-out <video> elements (undo __beforePdfPrint).
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let name_js = serde_json::to_string(&name).unwrap_or_else(|_| "\"\"".to_string());
                let script = format!(
                    "window.__afterPdfPrint && window.__afterPdfPrint(); window.__pdfExportDone && window.__pdfExportDone({}, {});",
                    ok, name_js
                );
                if let Ok(wv) = webview.lock() {
                    let _ = wv.evaluate_script(&script);
                }
                if ok {
                    open_with_default(&path);
                }
            }
            Event::UserEvent(CustomEvent::FigureSaveDone { ok, name }) => {
                // Toast only — unlike the document exports this deliberately does NOT
                // open_with_default(): saving several figures in a row would launch
                // the image viewer each time.
                if let Ok(wv) = webview.lock() {
                    let name_js =
                        serde_json::to_string(&name).unwrap_or_else(|_| "\"\"".to_string());
                    eval_js_fn(&wv, "__figureSaveDone", &[&ok.to_string(), &name_js]);
                }
            }
            Event::UserEvent(CustomEvent::FigureCopyDone { ok }) => {
                if let Ok(wv) = webview.lock() {
                    eval_js_fn(&wv, "__figureCopyDone", &[&ok.to_string()]);
                }
            }
            Event::UserEvent(CustomEvent::LinkCardDone { url, json }) => {
                if let Ok(wv) = webview.lock() {
                    let url_js = serde_json::to_string(&url).unwrap_or_else(|_| "null".into());
                    eval_js_fn(&wv, "__linkCardDone", &[&url_js, &json]);
                }
            }
            Event::UserEvent(CustomEvent::FiguresSaveDone { saved, failed }) => {
                // Toast only, for the same reason FigureSaveDone opens nothing: a
                // batch save would otherwise launch an Explorer window the reader
                // did not ask for.
                if let Ok(wv) = webview.lock() {
                    eval_js_fn(
                        &wv,
                        "__figuresSaveDone",
                        &[&saved.to_string(), &failed.to_string()],
                    );
                }
            }
            Event::UserEvent(CustomEvent::UpdateAvailable { version, notes }) => {
                // Background startup check found a newer version → show the
                // preview's update banner (the JS gates on its own opt-out flag).
                dbg_log_write(&format!("updater: banner dispatched (version={})", version));
                let info = serde_json::to_string(&serde_json::json!({
                    "version": version,
                    "notes": notes,
                }))
                .unwrap_or_else(|_| "{}".to_string());
                // The check now starts only after the preview reports its
                // initial render, so `__updateAvailable` is normally long since
                // defined. The stash is still required for the watchdog path,
                // which can fire while a slow document is still parsing.
                // Same pattern as `__pendingWorkspace`; a bare guarded call
                // would be silently dropped instead.
                let script = format!(
                    "if (typeof window.__updateAvailable === 'function') {{ window.__updateAvailable({info}); }} else {{ window.__pendingUpdate = {info}; }}",
                    info = info
                );
                if let Ok(wv) = webview.lock() {
                    let _ = wv.evaluate_script(&script);
                }
            }
            Event::UserEvent(CustomEvent::UpdateInstallPending) => {
                // "今すぐ更新" arrived mid-download: the banner's button already
                // reads "更新中…", so all this does is say *why* it is waiting.
                if let Ok(wv) = webview.lock() {
                    let _ = wv.evaluate_script(
                        "window.__updateInstallPending && window.__updateInstallPending();",
                    );
                }
            }
            Event::UserEvent(CustomEvent::UpdateInstallFailed) => {
                // Put the button back so the user can retry, and say so — the
                // alternative is a card stuck on "更新中…" with nothing coming.
                if let Ok(wv) = webview.lock() {
                    let _ = wv.evaluate_script(
                        "window.__updateInstallFailed && window.__updateInstallFailed();",
                    );
                }
            }
            Event::UserEvent(CustomEvent::QuitForUpdate) => {
                // The silent installer has been launched; exit so the running
                // exe unlocks for in-place replacement (the installer relaunches
                // the new exe afterwards).
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(CustomEvent::StartUpdateCheck { watchdog }) => {
                // Content is on screen (or the watchdog gave up waiting for it),
                // so the update check may now touch the share. Runs at most once
                // per process; this arm does no I/O and takes no webview lock,
                // so it cannot stall the loop.
                if update_check_started {
                    return; // the other trigger already won
                }
                update_check_started = true;
                dbg_log!(
                    "updater: check triggered by {}",
                    if watchdog { "watchdog" } else { "renderdone" }
                );
                let exe_dir = upd_exe_dir.clone();
                let assets_dir = upd_assets_dir.clone();
                let ready = update_ready.clone();
                let proxy = event_proxy.clone();
                #[cfg(windows)]
                let fetching = update_fetching.clone();
                #[cfg(windows)]
                let when_ready = install_when_ready.clone();
                #[cfg(windows)]
                let upd_exe = exe_path.clone();
                #[cfg(windows)]
                let upd_file = current_file.clone();
                std::thread::spawn(move || {
                    // (1) Config load — this is the pair of `fs::read` that used
                    // to run on the main thread before the webview existed. No
                    // `update.json`, or `enabled:false`, ⇒ we stop here having
                    // touched neither the network nor a share.
                    let cfg = match updater::load_config(&exe_dir, &assets_dir) {
                        Some(c) => c,
                        None => return,
                    };
                    // (2) Phase 1 — one timed read plus a semver compare. No
                    // download.
                    let found = match updater::check_manifest(&cfg, env!("CARGO_PKG_VERSION")) {
                        Some(f) => f,
                        None => return,
                    };
                    // Publish and notify BEFORE the download. For a share,
                    // `as_ready()` points at the share itself, which
                    // `update:install` and the exit-time path already accept, so
                    // a click during the copy is merely slower, never broken.
                    // ⚠ For GitHub it is `None` — an https asset is not a file —
                    // so `update_fetching` marks that gap instead, and the banner
                    // still goes up now rather than after the download.
                    let published = found.as_ready();
                    if let Ok(mut g) = ready.lock() {
                        *g = published;
                        #[cfg(windows)]
                        {
                            *fetching.lock().unwrap() = g.is_none();
                        }
                    }
                    let _ = proxy.send_event(CustomEvent::UpdateAvailable {
                        version: found.version.clone(),
                        notes: found.notes.clone(),
                    });
                    // (3) Phase 2 — fetch, then store the local path so a later
                    // click installs from %TEMP% instead of re-reading the
                    // installer over SMB or HTTPS.
                    let fetched = updater::prefetch_installer(&found);
                    // ⚠ `update_ready` lock first, `update_fetching` inside it —
                    // the same order the IPC uses, so a click cannot observe
                    // "not ready" and "not fetching" from either side of this.
                    #[allow(unused_mut, unused_assignments)]
                    let mut reserved = false;
                    if let Ok(mut g) = ready.lock() {
                        if let Some(temp) = fetched {
                            match g.as_mut() {
                                Some(r) => r.setup_temp = temp,
                                // The GitHub case: this is the first launchable
                                // path there has ever been.
                                None => *g = Some(updater::UpdateReady { setup_temp: temp }),
                            }
                        }
                        #[cfg(windows)]
                        {
                            *fetching.lock().unwrap() = false;
                            reserved = *when_ready.lock().unwrap();
                        }
                    }

                    #[cfg(windows)]
                    {
                        // Failure is soft for a share — the published share path
                        // still installs — but terminal for GitHub, where there
                        // is no fallback. Either way it only becomes the reader's
                        // problem if they are waiting on it.
                        let ready_path = ready.lock().ok().and_then(|g| g.clone());
                        match (reserved, ready_path) {
                            (false, _) => {}
                            (true, Some(r)) => {
                                let open_file = upd_file.lock().unwrap().clone();
                                dbg_log_write(
                                    "updater: honouring the install reserved during download",
                                );
                                match updater::launch_installer_and_relaunch(
                                    &r.setup_temp,
                                    &upd_exe,
                                    open_file.as_deref(),
                                ) {
                                    Ok(()) => {
                                        let _ = proxy.send_event(CustomEvent::QuitForUpdate);
                                    }
                                    Err(e) => {
                                        dbg_log_write(&format!(
                                            "updater: reserved install failed to launch: {}",
                                            e
                                        ));
                                        let _ =
                                            proxy.send_event(CustomEvent::UpdateInstallFailed);
                                    }
                                }
                            }
                            (true, None) => {
                                dbg_log_write("updater: reserved install has nothing to run");
                                let _ = proxy.send_event(CustomEvent::UpdateInstallFailed);
                            }
                        }
                    }
                });
            }
            Event::UserEvent(CustomEvent::HtmlExportStart) => {
                dbg_log!("export-html: render done, building artifact");
                if let Ok(wv) = webview.lock() {
                    let _ = wv.evaluate_script(
                        "if (typeof window.__exportHtmlHeadless === 'function') { window.__exportHtmlHeadless(); } \
                         else { window.ipc.postMessage('exporthtmlcli:' + JSON.stringify({ error: 'no __exportHtmlHeadless' })); }",
                    );
                }
            }
            Event::UserEvent(CustomEvent::HtmlExportDone { ok }) => {
                *control_flow = ControlFlow::ExitWithCode(if ok { 0 } else { 1 });
            }
            Event::UserEvent(CustomEvent::CheckStart) => {
                dbg_log!("check: render done, collecting the report");
                if let Ok(wv) = webview.lock() {
                    let _ = wv.evaluate_script(
                        "if (typeof window.__healthCheckHeadless === 'function') { window.__healthCheckHeadless(); } \
                         else { window.ipc.postMessage('checkcli:' + JSON.stringify({ error: 'no __healthCheckHeadless' })); }",
                    );
                }
            }
            Event::UserEvent(CustomEvent::CheckDone { code }) => {
                *control_flow = ControlFlow::ExitWithCode(code);
            }
            Event::UserEvent(CustomEvent::SidecarSaved { path, ok }) => {
                // An `.mdx` keeps its sidecar inside the bundle: repack exactly
                // as a document save does.
                if ok {
                    maybe_repack_mdx(&path, &mdx_session, &evloop_suppressed);
                }
                if let Ok(wv) = webview.lock() {
                    eval_js_fn(&wv, "__reviewSaved", &[&ok.to_string()]);
                }
            }
            Event::UserEvent(CustomEvent::SidecarWatch) => {
                let target = current_file.lock().unwrap().as_deref().and_then(sidecar_path_for);
                let dir = target.as_ref().and_then(|t| t.parent().map(|d| d.to_path_buf()));
                *sidecar_target.lock().unwrap() = target;
                let same_dir = match (&dir, sidecar_watch.as_ref().map(|(d, _)| d)) {
                    (Some(a), Some(b)) => paths_equal(a, b),
                    (None, None) => true,
                    _ => false,
                };
                if !same_dir {
                    sidecar_watch = None;
                    if let Some(d) = dir {
                        let proxy = event_proxy.clone();
                        let tgt = sidecar_target.clone();
                        let sup = evloop_suppressed.clone();
                        let handler = move |res: notify::Result<notify::Event>| {
                            let Ok(ev) = res else { return };
                            if !matches!(
                                ev.kind,
                                notify::EventKind::Modify(_)
                                    | notify::EventKind::Create(_)
                                    | notify::EventKind::Remove(_)
                            ) {
                                return;
                            }
                            let Some(t) = tgt.lock().unwrap().clone() else { return };
                            let hit = {
                                let s = sup.lock().unwrap();
                                ev.paths.iter().any(|p| {
                                    paths_equal(p, &t) && !s.iter().any(|q| paths_equal(p, q))
                                })
                            };
                            if hit {
                                let _ = proxy.send_event(CustomEvent::SidecarChanged);
                            }
                        };
                        match recommended_watcher(handler) {
                            Ok(mut w) => match w.watch(&d, RecursiveMode::NonRecursive) {
                                Ok(()) => sidecar_watch = Some((d, w)),
                                Err(e) => dbg_log!("sidecar: cannot watch {:?}: {}", d, e),
                            },
                            Err(e) => dbg_log!("sidecar: watcher failed: {}", e),
                        }
                    }
                }
            }
            Event::UserEvent(CustomEvent::SidecarChanged) => {
                // The preview debounces: one external save can be several events.
                if let Ok(wv) = webview.lock() {
                    eval_js_fn(&wv, "__reviewOnSidecarChanged", &[]);
                }
            }
            Event::UserEvent(CustomEvent::CaptureStart { marp, slides }) => {
                // `--export-png`: the initial render settled. Build the capture
                // plan and ask the preview to isolate the first target slide.
                let cfg = match &evloop_capture_config {
                    Some(c) => c.clone(),
                    None => return,
                };
                if let Err(e) = std::fs::create_dir_all(&cfg.out_dir) {
                    dbg_log!("capture: create_dir_all {:?} failed: {}", cfg.out_dir, e);
                    *control_flow = ControlFlow::Exit;
                    return;
                }
                // Marp: one PNG per (selected) slide. Non-Marp: a single
                // full-page PNG (index 0).
                let indices: Vec<usize> = if marp {
                    parse_slides_spec(&cfg.slides_spec, slides)
                } else {
                    vec![0]
                };
                if indices.is_empty() {
                    dbg_log!("capture: no slides to capture (marp={}, slides={})", marp, slides);
                    *control_flow = ControlFlow::Exit;
                    return;
                }
                let first = indices[0];
                *capture_state.lock().unwrap() = Some(CaptureState {
                    out_dir: cfg.out_dir.clone(),
                    scale: cfg.scale,
                    marp,
                    indices,
                    cursor: 0,
                    layouts: Vec::new(),
                });
                dbg_log!("capture: start marp={} slides={} first={}", marp, slides, first);
                if let Ok(wv) = webview.lock() {
                    let _ = wv.evaluate_script(&format!("window.__prepareCapture({});", first));
                }
            }
            Event::UserEvent(CustomEvent::CaptureReady { index, clip, layout }) => {
                // The preview isolated slide `index`; capture it via CDP.
                dbg_log!("capture: ready index={} clip=({},{},{},{})", index, clip.x, clip.y, clip.width, clip.height);
                let (out_path, scale) = {
                    let mut guard = capture_state.lock().unwrap();
                    let st = match guard.as_mut() {
                        Some(s) => s,
                        None => return,
                    };
                    if let Some(mut l) = layout {
                        l.index = index + 1;
                        l.file = slide_png_name(st.marp, index);
                        st.layouts.push(l);
                    }
                    (st.out_dir.join(slide_png_name(st.marp, index)), st.scale)
                };
                #[cfg(windows)]
                {
                    dbg_log!("capture: invoking CDP screenshot -> {:?}", out_path);
                    if let Ok(wv) = webview.lock() {
                        png_win::capture_clip_to_png(
                            &wv,
                            out_path,
                            (clip.x, clip.y, clip.width, clip.height),
                            scale,
                            index,
                            event_proxy.clone(),
                        );
                    }
                }
                #[cfg(not(windows))]
                {
                    let _ = (out_path, scale, clip);
                    let _ = event_proxy.send_event(CustomEvent::CaptureDone { index, ok: false });
                }
            }
            Event::UserEvent(CustomEvent::CaptureDone { index, ok }) => {
                if !ok {
                    dbg_log!("capture: slide index={} FAILED", index);
                }
                // Advance the loop: next slide, or finish (write layout.json, exit).
                let next: Option<usize> = {
                    let mut guard = capture_state.lock().unwrap();
                    match guard.as_mut() {
                        Some(st) => {
                            st.cursor += 1;
                            st.indices.get(st.cursor).copied()
                        }
                        None => None,
                    }
                };
                match next {
                    Some(n) => {
                        if let Ok(wv) = webview.lock() {
                            let _ = wv.evaluate_script(&format!("window.__prepareCapture({});", n));
                        }
                    }
                    None => {
                        if let Some(st) = capture_state.lock().unwrap().as_ref() {
                            let report = serde_json::json!({
                                "marp": st.marp,
                                "slides": st.layouts,
                            });
                            let path = st.out_dir.join("layout.json");
                            match serde_json::to_string_pretty(&report) {
                                Ok(s) => {
                                    if let Err(e) = std::fs::write(&path, s.as_bytes()) {
                                        dbg_log!("capture: write layout.json failed: {}", e);
                                    }
                                }
                                Err(e) => dbg_log!("capture: serialize layout.json failed: {}", e),
                            }
                            dbg_log!("capture: done, {} PNG(s) in {:?}", st.indices.len(), st.out_dir);
                        }
                        *control_flow = ControlFlow::Exit;
                    }
                }
            }
            Event::UserEvent(CustomEvent::OpenEditorWindow { line }) => {
                if editor_registry.is_open() {
                    editor_registry.focus();
                    // Re-sync the already-open editor's cursor to the previewed line.
                    let cur = current_file.lock().unwrap().clone();
                    if let Some(path) = cur {
                        editor_registry.push_jump_to_editor(&path, line);
                    }
                    return;
                }
                let cur = current_file.lock().unwrap().clone();
                if let Some(path) = cur {
                    if let Err(e) = editor_registry::spawn_editor_window(
                        target,
                        &editor_assets_dir,
                        event_proxy.clone(),
                        editor_registry.clone(),
                        current_file.clone(),
                        evloop_suppressed.clone(),
                        &path,
                        line,
                    ) {
                        eprintln!("Failed to spawn editor window: {}", e);
                    }
                } else {
                    eprintln!("openeditor: no file is currently loaded");
                }
            }
            Event::UserEvent(CustomEvent::OpenInspectorWindow { json, file }) => {
                if inspector_registry.is_open() {
                    inspector_registry.push(&json, &file, true);
                } else if let Err(e) = inspector_registry::spawn_inspector_window(
                    target,
                    &editor_assets_dir,
                    event_proxy.clone(),
                    inspector_registry.clone(),
                    &json,
                    &file,
                ) {
                    eprintln!("Failed to spawn inspector window: {}", e);
                    // The preview set its follow target optimistically.
                    stop_inspector_follow(&webview);
                }
            }
            Event::UserEvent(CustomEvent::InspectorCloseRequested) => {
                if inspector_registry.close() {
                    stop_inspector_follow(&webview);
                }
            }
            Event::UserEvent(CustomEvent::EditorCloseRequested) => {
                clear_editor_cursor(&webview);
                if let Some(path) = editor_registry.close_take_dirty_path() {
                    if path.exists() {
                        load_and_render(&path, &webview, &current_dir, &current_file, &editor_registry);
                    }
                }
            }
            Event::UserEvent(CustomEvent::EditorCloseDecision { close, quit_app }) => {
                editor_registry.clear_close_pending();
                if !close {
                    // Cancel: the window the user was closing simply stays.
                    return;
                }
                // Past the cancel guard above, so the editor really is closing.
                // Skipped when quitting: the whole process is going away, and
                // the preview webview with it.
                if !quit_app {
                    clear_editor_cursor(&webview);
                }
                // "Save & close" already wrote the file over `editor:save:`, so
                // the buffer is clean here and this yields None — the preview was
                // re-rendered by `EditorSavedContent` and needs no revert. Only
                // "close without saving" reaches the reload below, and only when
                // the app is staying up to see it.
                if let Some(path) = editor_registry.close_take_dirty_path() {
                    if !quit_app && path.exists() {
                        load_and_render(&path, &webview, &current_dir, &current_file, &editor_registry);
                    }
                }
                if quit_app {
                    #[cfg(windows)]
                    run_deferred_update(&install_on_exit, &update_ready);
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(CustomEvent::EditorImeStatus(open)) => {
                editor_registry.push_ime_status(open);
            }
            Event::UserEvent(CustomEvent::EditorCursorMoved { line }) => {
                // Editor → preview: scroll preview to mirror cursor line, and
                // move the opt-in cursor-block tint with it.
                //
                // ⚠ `applyEditorCursor`, NOT `applyEditorScroll`. The latter is
                // also the preview's own Back/Forward view restore, which has no
                // editor cursor behind it — see the comment on applyEditorCursor
                // in assets/index.html.
                if let Ok(wv) = webview.lock() {
                    eval_js_fn(&wv, "applyEditorCursor", &[&line.to_string()]);
                }
            }
            Event::UserEvent(CustomEvent::EditorSavedContent { path, content }) => {
                // Update current_dir for relative image resolution.
                if let Some(parent) = path.parent() {
                    *current_dir.lock().unwrap() = Some(parent.to_path_buf());
                }
                // If this save belongs to an open `.mdx`, keep the `.mdx` name in
                // the title instead of the extracted entry's name.
                let mdx_name: Option<String> = {
                    let g = mdx_session.lock().unwrap();
                    g.as_ref()
                        .filter(|s| {
                            paths_equal(&path, &s.entry) || path.starts_with(s.temp.path())
                        })
                        .and_then(|s| {
                            s.mdx_path.file_name().map(|n| n.to_string_lossy().to_string())
                        })
                };
                let filename = mdx_name
                    .or_else(|| path.file_name().map(|n| n.to_string_lossy().to_string()))
                    .unwrap_or_else(|| "Unknown".to_string());
                let script = build_load_file_script(
                    &filename, &path.to_string_lossy(), &content,
                );
                if let Ok(wv) = webview.lock() {
                    wv.window().set_title(&format_title(Some(&filename)));
                    let _ = wv.evaluate_script(&script);
                }
                *current_file.lock().unwrap() = Some(path.clone());
                // Persist the edit back into the source `.mdx` bundle, if any.
                maybe_repack_mdx(&path, &mdx_session, &evloop_suppressed);
            }
            Event::UserEvent(CustomEvent::EditorLiveContent { path, content, line }) => {
                // Live (unsaved) editor content — re-render preview from memory
                // and re-anchor scroll to the cursor line. Skip disk, title,
                // and current_file updates (path is already the paired file).
                let filename = path.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Unknown".to_string());
                // One script, so the re-render and the scroll re-anchor land in
                // the same evaluation and the preview never paints in between.
                let script = format!(
                    "{} {}",
                    build_load_file_script(&filename, &path.to_string_lossy(), &content),
                    js_call("applyEditorCursor", &[&line.to_string()]),
                );
                if let Ok(wv) = webview.lock() {
                    let _ = wv.evaluate_script(&script);
                }
            }
            Event::UserEvent(CustomEvent::OpenFile(path)) => {
                let abs_path = to_abs(&path);

                if !abs_path.exists() || !abs_path.is_file() {
                    eprintln!("OpenFile: not a file: {:?}", abs_path);
                    return;
                }

                // `.mdx` bundle: extract to a temp dir, watch the archive (so
                // external edits re-extract), and render its entry `.md`.
                if mdx::is_mdx_ext(&abs_path) {
                    match mdx::open_mdx(&abs_path) {
                        Ok(sess) => {
                            let entry = sess.entry.clone();
                            let display =
                                abs_path.file_name().map(|n| n.to_string_lossy().to_string());
                            let in_workspace = workspace.lock().unwrap().is_some();
                            if !in_workspace {
                                if let Some(w) = watcher.lock().unwrap().as_mut() {
                                    let old = watched_path.lock().unwrap().clone();
                                    if let Some(old_path) = old {
                                        let _ = w.unwatch(&old_path);
                                    }
                                    match w.watch(&abs_path, RecursiveMode::NonRecursive) {
                                        Ok(()) => {
                                            *watched_path.lock().unwrap() = Some(abs_path.clone());
                                            *watched_is_dir.lock().unwrap() = false;
                                        }
                                        Err(e) => eprintln!("Failed to watch .mdx: {}", e),
                                    }
                                }
                            }
                            *mdx_session.lock().unwrap() = Some(sess);
                            load_and_render_named(
                                &entry,
                                display.as_deref(),
                                &webview,
                                &current_dir,
                                &current_file,
                                &editor_registry,
                            );
                        }
                        Err(e) => eprintln!("OpenFile: failed to open .mdx {:?}: {}", abs_path, e),
                    }
                    return;
                }

                if !is_markdown_ext(&abs_path) {
                    eprintln!("OpenFile: not a markdown file: {:?}", abs_path);
                    return;
                }

                // Switching to a plain `.md` ends any active `.mdx` session
                // (drops the temp dir).
                *mdx_session.lock().unwrap() = None;

                // Swap watcher target only if we are NOT in workspace mode.
                // In workspace mode the recursive watch on the root already
                // covers every file, so we keep that watch alive.
                let in_workspace = workspace.lock().unwrap().is_some();
                if !in_workspace {
                    if let Some(w) = watcher.lock().unwrap().as_mut() {
                        let old = watched_path.lock().unwrap().clone();
                        if let Some(old_path) = old {
                            let _ = w.unwatch(&old_path);
                        }
                        match w.watch(&abs_path, RecursiveMode::NonRecursive) {
                            Ok(()) => {
                                *watched_path.lock().unwrap() = Some(abs_path.clone());
                                *watched_is_dir.lock().unwrap() = false;
                            }
                            Err(e) => eprintln!("Failed to watch new file: {}", e),
                        }
                    }
                }

                load_and_render(&abs_path, &webview, &current_dir, &current_file, &editor_registry);

                // Highlight the active file in the file tree.
                if in_workspace {
                    let abs_str = serde_json::to_string(&abs_path.to_string_lossy().to_string())
                        .unwrap_or_else(|_| "\"\"".into());
                    if let Ok(wv) = webview.lock() {
                        eval_js_fn(&wv, "__setActiveFile", &[&abs_str]);
                    }
                }
            }
            Event::UserEvent(CustomEvent::OpenImage(path)) => {
                let abs_path = to_abs(&path);
                if !abs_path.exists() || !abs_path.is_file() {
                    eprintln!("OpenImage: not a file: {:?}", abs_path);
                    return;
                }
                // Point current_dir at the image's folder so the `/userfile/` route
                // resolves the bare filename, then ask the webview to display it.
                if let Some(parent) = abs_path.parent() {
                    *current_dir.lock().unwrap() = Some(parent.to_path_buf());
                }
                // A dropped image is not a markdown document: clear current_file so
                // the editor has nothing to (incorrectly) pair with.
                *current_file.lock().unwrap() = None;
                let name = abs_path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let name_json = serde_json::to_string(&name).unwrap_or_else(|_| "\"\"".into());
                if let Ok(wv) = webview.lock() {
                    wv.window().set_title(&format_title(Some(&name)));
                    eval_js_fn(&wv, "loadImageFromRust", &[&name_json]);
                }
            }
            Event::UserEvent(CustomEvent::OpenDirectory(path)) => {
                let abs_path = to_abs(&path);
                if !abs_path.exists() || !abs_path.is_dir() {
                    eprintln!("OpenDirectory: not a directory: {:?}", abs_path);
                    return;
                }
                let ws = build_workspace(&abs_path);
                let first = ws.first_file.clone();
                *workspace.lock().unwrap() = Some(ws.clone());

                // Swap watcher: drop any previous (file or dir) watch, install recursive.
                if let Some(w) = watcher.lock().unwrap().as_mut() {
                    let old = watched_path.lock().unwrap().clone();
                    if let Some(old_path) = old {
                        let _ = w.unwatch(&old_path);
                    }
                    match w.watch(&abs_path, RecursiveMode::Recursive) {
                        Ok(()) => {
                            *watched_path.lock().unwrap() = Some(abs_path.clone());
                            *watched_is_dir.lock().unwrap() = true;
                        }
                        Err(e) => eprintln!("Failed to watch directory: {}", e),
                    }
                }

                // Push workspace to the webview.
                let json = serde_json::to_string(&ws).unwrap_or_else(|_| "null".into());
                if let Ok(wv) = webview.lock() {
                    eval_js_fn(&wv, "loadDirectoryFromRust", &[&json]);
                }

                if let Some(first) = first {
                    let p = PathBuf::from(first);
                    load_and_render(&p, &webview, &current_dir, &current_file, &editor_registry);
                    let abs_str = serde_json::to_string(&p.to_string_lossy().to_string())
                        .unwrap_or_else(|_| "\"\"".into());
                    if let Ok(wv) = webview.lock() {
                        eval_js_fn(&wv, "__setActiveFile", &[&abs_str]);
                    }
                }
            }
            Event::UserEvent(CustomEvent::DirectoryChanged) => {
                // Rebuild the workspace tree (preserve root) and push to webview.
                let root = workspace.lock().unwrap().as_ref().map(|w| PathBuf::from(&w.root));
                if let Some(root) = root {
                    if root.is_dir() {
                        let ws = build_workspace(&root);
                        *workspace.lock().unwrap() = Some(ws.clone());
                        let json = serde_json::to_string(&ws).unwrap_or_else(|_| "null".into());
                        if let Ok(wv) = webview.lock() {
                            eval_js_fn(&wv, "refreshFileTree", &[&json]);
                        }
                    }
                }
            }
            _ => (),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- parse_figure_payload ----------------------------------------------

    #[test]
    fn figure_payload_round_trips_both_formats() {
        // "<svg/>" and the 8-byte PNG signature, base64 as the webview sends them.
        let svg = parse_figure_payload("svg", "PHN2Zy8+").unwrap();
        assert_eq!(svg.ext, "svg");
        assert_eq!(svg.bytes, b"<svg/>");
        let png = parse_figure_payload("png", "iVBORw0KGgo=").unwrap();
        assert_eq!(png.bytes, vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    }

    #[test]
    fn figure_payload_rejects_anything_but_svg_or_png() {
        // The extension picks the dialog filter and thus the file on disk, so it is
        // checked rather than trusted — including a path-ish value.
        for ext in ["exe", "SVG", "", "svg.exe", "../x"] {
            assert!(parse_figure_payload(ext, "PHN2Zy8+").is_err(), "accepted {:?}", ext);
        }
    }

    #[test]
    fn figure_payload_rejects_undecodable_or_empty_data() {
        assert!(parse_figure_payload("png", "not base64!!").is_err());
        assert!(parse_figure_payload("svg", "").is_err());
    }

    #[test]
    fn figure_dib_needs_a_bitmapinfoheader_and_pixels() {
        use base64::Engine as _;
        let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let mut dib = vec![0u8; 44];
        dib[0] = 40;
        assert_eq!(parse_figure_dib(&b64(&dib)).unwrap().len(), 44);
        // A header with no pixels, a BITMAPCOREHEADER, and junk are all refused.
        assert!(parse_figure_dib(&b64(&dib[..40])).is_err());
        dib[0] = 12;
        assert!(parse_figure_dib(&b64(&dib)).is_err());
        assert!(parse_figure_dib("not base64!!").is_err());
    }

    // ---- sanitize_figure_name / parse_figure_batch_item ---------------------

    #[test]
    fn figure_name_accepts_what_figure_file_name_produces() {
        // `<stem>-<kind><n>.<ext>`, including the Japanese stems this app is for.
        for name in [
            "sample-mermaid1.svg",
            "sample-tikzcd12.svg",
            "kataskeve3d-model3d1.png",
            "日本語ファイル-tikz1.svg",
            "a.b-feynman1-2.svg",
        ] {
            let ext = if name.ends_with(".png") { "png" } else { "svg" };
            assert_eq!(sanitize_figure_name(name, ext).unwrap(), name);
        }
    }

    #[test]
    fn figure_name_refuses_anything_that_is_not_one_path_component() {
        // The name reaches the filesystem without a dialog the user could correct,
        // so traversal and the Windows-specific traps are refused, not repaired.
        for name in [
            "../evil.svg",
            "..\\evil.svg",
            "sub/evil.svg",
            "C:\\evil.svg",
            "..",
            ".",
            ".hidden.svg",
            "trailing.svg.",
            "star*.svg",
            "quote\".svg",
            "pipe|.svg",
            "nul\u{0}.svg",
            "",
            ".svg",
            "spaced.svg ",
        ] {
            assert!(sanitize_figure_name(name, "svg").is_err(), "accepted {:?}", name);
        }
        assert!(sanitize_figure_name(&"x".repeat(200), "svg").is_err());
    }

    #[test]
    fn figure_name_refuses_reserved_device_names_with_any_extension() {
        for name in ["CON.svg", "con.svg", "nul.svg", "com1.png", "LPT9.svg", "aux.tar.svg"] {
            let ext = if name.ends_with(".png") { "png" } else { "svg" };
            assert!(sanitize_figure_name(name, ext).is_err(), "accepted {:?}", name);
        }
        // COM0 is not a device, and a device name is only reserved on its own.
        assert!(sanitize_figure_name("com0.svg", "svg").is_ok());
        assert!(sanitize_figure_name("console.svg", "svg").is_ok());
    }

    #[test]
    fn figure_name_must_agree_with_the_declared_extension() {
        assert!(sanitize_figure_name("figure.png", "svg").is_err());
        assert!(sanitize_figure_name("figure", "svg").is_err());
        // The extension's own case does not matter; the name is kept verbatim.
        assert_eq!(sanitize_figure_name("figure.SVG", "svg").unwrap(), "figure.SVG");
    }

    #[test]
    fn figure_batch_item_inherits_the_payload_rules() {
        let f = parse_figure_batch_item("sample-mermaid1.svg", "svg", "PHN2Zy8+").unwrap();
        assert_eq!(f.name, "sample-mermaid1.svg");
        assert_eq!(f.bytes, b"<svg/>");
        // Bad extension, bad base64, empty data and a bad name all fail the item.
        assert!(parse_figure_batch_item("x.exe", "exe", "PHN2Zy8+").is_err());
        assert!(parse_figure_batch_item("x.svg", "svg", "not base64!!").is_err());
        assert!(parse_figure_batch_item("x.svg", "svg", "").is_err());
        assert!(parse_figure_batch_item("../x.svg", "svg", "PHN2Zy8+").is_err());
    }

    // ---- parse_slides_spec -------------------------------------------------

    fn slides(spec: &str, count: usize) -> Vec<usize> {
        parse_slides_spec(&Some(spec.to_string()), count)
    }

    #[test]
    fn slides_spec_absent_or_blank_selects_everything() {
        assert_eq!(parse_slides_spec(&None, 3), vec![0, 1, 2]);
        assert_eq!(slides("", 3), vec![0, 1, 2]);
        assert_eq!(slides("   ", 3), vec![0, 1, 2]);
        assert_eq!(parse_slides_spec(&None, 0), Vec::<usize>::new());
    }

    #[test]
    fn slides_spec_parses_lists_and_ranges() {
        assert_eq!(slides("1,3", 5), vec![0, 2]);
        assert_eq!(slides("5-7", 8), vec![4, 5, 6]);
        assert_eq!(slides("1, 2 , 3", 5), vec![0, 1, 2]);
        assert_eq!(slides("2-2", 5), vec![1]);
    }

    #[test]
    fn slides_spec_reverses_descending_ranges_but_keeps_ascending_output() {
        // `5-3` is accepted and normalized to 3..=5, so the emitted order is
        // ascending -- NOT the reversed 5,4,3 one might expect from the spelling.
        assert_eq!(slides("5-3", 8), vec![2, 3, 4]);
    }

    #[test]
    fn slides_spec_dedupes_and_preserves_first_seen_order() {
        assert_eq!(slides("1,1,2", 5), vec![0, 1]);
        assert_eq!(slides("3,1", 5), vec![2, 0]);
        assert_eq!(slides("2-4,3", 5), vec![1, 2, 3]);
    }

    #[test]
    fn slides_spec_drops_out_of_range_and_malformed_parts() {
        assert_eq!(slides("0,99", 3), Vec::<usize>::new()); // 1-based: 0 is invalid
        assert_eq!(slides("1,99", 3), vec![0]);
        assert_eq!(slides("abc", 3), Vec::<usize>::new());
        assert_eq!(slides("1,,2", 3), vec![0, 1]);
        // Open-ended ranges are NOT supported: `split_once('-')` succeeds but the
        // empty side fails to parse, so the whole part is silently dropped.
        assert_eq!(slides("-3", 5), Vec::<usize>::new());
        assert_eq!(slides("3-", 5), Vec::<usize>::new());
    }

    // ---- slide_png_name ----------------------------------------------------

    #[test]
    fn slide_png_name_is_one_based_and_zero_padded() {
        // layout.json consumers depend on this exact naming.
        assert_eq!(slide_png_name(true, 0), "slide-01.png");
        assert_eq!(slide_png_name(true, 9), "slide-10.png");
        assert_eq!(slide_png_name(true, 99), "slide-100.png");
        assert_eq!(slide_png_name(false, 5), "page.png");
    }

    // ---- format_title ------------------------------------------------------

    #[test]
    fn format_title_uses_em_dash_and_falls_back_to_app_name() {
        assert_eq!(format_title(Some("a.md")), "a.md \u{2014} Markdown Previewer");
        assert_eq!(format_title(Some("")), "Markdown Previewer");
        assert_eq!(format_title(None), "Markdown Previewer");
    }

    // ---- paths_equal -------------------------------------------------------

    #[test]
    fn resolve_asset_path_joins_relative_and_folds_dotdot() {
        let dir = Path::new(r"C:\docs\sub");
        assert_eq!(resolve_asset_path("img/a.png", Some(dir)), Some(PathBuf::from(r"C:\docs\sub\img\a.png")));
        assert_eq!(resolve_asset_path("../img/./a.png", Some(dir)), Some(PathBuf::from(r"C:\docs\img\a.png")));
        assert_eq!(resolve_asset_path("C:/x/y.png", None), Some(PathBuf::from(r"C:\x\y.png")));
        assert_eq!(resolve_asset_path("img/a.png", None), None);
        assert_eq!(resolve_asset_path("  ", Some(dir)), None);
    }

    #[test]
    fn path_is_under_needs_a_separator_boundary() {
        let root = Path::new(r"C:\Work");
        assert!(path_is_under(Path::new(r"c:\work\img\a.png"), root));
        assert!(path_is_under(Path::new(r"C:\Work"), root));
        assert!(!path_is_under(Path::new(r"C:\Workbench\a.png"), root));
        assert!(!path_is_under(Path::new(r"C:\other\a.png"), root));
    }

    #[test]
    fn sidecar_path_sits_next_to_the_document_with_its_stem() {
        assert_eq!(
            sidecar_path_for(Path::new(r"C:\docs\report.md")),
            Some(PathBuf::from(r"C:\docs\report.review.yaml"))
        );
        // Only the last extension is the stem's: `a.b.md` → `a.b.review.yaml`.
        assert_eq!(
            sidecar_path_for(Path::new(r"C:\docs\a.b.md")),
            Some(PathBuf::from(r"C:\docs\a.b.review.yaml"))
        );
        // Japanese names pass through untouched.
        assert_eq!(
            sidecar_path_for(Path::new(r"C:\資料\報告.md")),
            Some(PathBuf::from(r"C:\資料\報告.review.yaml"))
        );
        // An `.mdx` session's entry lives in its temp dir; the sidecar follows
        // it there, which is what makes the repack carry it.
        assert_eq!(
            sidecar_path_for(Path::new(r"C:\tmp\mdx123\index.md")),
            Some(PathBuf::from(r"C:\tmp\mdx123\index.review.yaml"))
        );
        assert_eq!(sidecar_path_for(Path::new(r"C:\")), None);
    }

    #[test]
    fn is_changed_asset_excludes_the_document_and_csvwatch_files() {
        let assets: HashSet<PathBuf> = [PathBuf::from(r"C:\d\a.png"), PathBuf::from(r"C:\d\m.csv")].into_iter().collect();
        let csvs: HashSet<PathBuf> = [PathBuf::from(r"C:\d\m.csv")].into_iter().collect();
        let doc = Path::new(r"C:\d\doc.md");
        assert!(is_changed_asset(Path::new(r"c:\D\A.png"), &assets, Some(doc), &csvs));
        assert!(!is_changed_asset(Path::new(r"C:\d\m.csv"), &assets, Some(doc), &csvs));
        assert!(!is_changed_asset(doc, &assets, Some(doc), &csvs));
        assert!(!is_changed_asset(Path::new(r"C:\d\b.png"), &assets, None, &csvs));
    }

    #[test]
    fn paths_equal_folds_case_and_separators() {
        assert!(paths_equal(Path::new(r"C:\a\B.md"), Path::new(r"c:\A\b.md")));
        assert!(paths_equal(Path::new("C:/a/b.md"), Path::new(r"C:\a\b.md")));
        assert!(!paths_equal(Path::new(r"C:\a\b.md"), Path::new(r"C:\a\c.md")));
    }

    // ---- get_mime_type -----------------------------------------------------

    #[test]
    fn mime_type_covers_served_kinds_and_defaults_to_octet_stream() {
        let mime = |p: &str| get_mime_type(&PathBuf::from(p));
        assert_eq!(mime("a.html"), "text/html");
        assert_eq!(mime("a.PNG"), "image/png"); // extension match is case-insensitive
        assert_eq!(mime("a.mp4"), "video/mp4");
        assert_eq!(mime("a.csv"), "text/csv; charset=utf-8");
        assert_eq!(mime("a.tsv"), "text/tab-separated-values; charset=utf-8");
        assert_eq!(mime("a.txt"), "text/plain; charset=utf-8");
        assert_eq!(mime("a.wasm"), "application/wasm"); // TikZJax WASM engine
        assert_eq!(mime("C4.mp3"), "audio/mpeg"); // abcjs playback sound bank
        // TikZJax's gzipped assets (tex.wasm.gz / core.dump.gz / tex_files/*.gz)
        // are served raw and decompressed in JS, so .gz stays the octet default.
        assert_eq!(mime("core.dump.gz"), "application/octet-stream");
        // The default is why a non-image extension can never be usefully inlined.
        assert_eq!(mime("a.unknown"), "application/octet-stream");
        assert_eq!(mime("noext"), "application/octet-stream");
        // ```model3d mesh formats.
        assert_eq!(mime("part.stl"), "model/stl");
        assert_eq!(mime("part.STL"), "model/stl");
        assert_eq!(mime("part.obj"), "text/plain; charset=utf-8");
        assert_eq!(mime("part.mtl"), "text/plain; charset=utf-8");
        assert_eq!(mime("part.gltf"), "model/gltf+json");
        assert_eq!(mime("part.glb"), "model/gltf-binary");
        assert_eq!(mime("part.3mf"), "model/3mf");
        // .ply may be binary, so it keeps the octet default rather than a text type.
        assert_eq!(mime("part.ply"), "application/octet-stream");
    }

    // ---- http_date ---------------------------------------------------------

    #[test]
    fn http_date_formats_imf_fixdate() {
        // Verified against the RFC 7231 example date, which is also the format's
        // canonical illustration: 784111777 = Sun, 06 Nov 1994 08:49:37 GMT.
        assert_eq!(
            http_date_from_secs(784_111_777),
            "Sun, 06 Nov 1994 08:49:37 GMT"
        );
        // The epoch itself, which is also the unavailable-mtime fallback.
        assert_eq!(http_date_from_secs(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        // A leap day, the case a hand-rolled civil-from-days gets wrong.
        assert_eq!(
            http_date_from_secs(1_582_934_400),
            "Sat, 29 Feb 2020 00:00:00 GMT"
        );
        // Y2038-adjacent, to show the i64 arithmetic does not wrap.
        assert_eq!(
            http_date_from_secs(2_147_483_647),
            "Tue, 19 Jan 2038 03:14:07 GMT"
        );
    }

    // ---- parse_byte_range --------------------------------------------------

    #[test]
    fn byte_range_handles_open_closed_and_suffix_forms() {
        assert_eq!(parse_byte_range("bytes=0-", 10), Some((0, 9)));
        assert_eq!(parse_byte_range("bytes=2-5", 10), Some((2, 5)));
        assert_eq!(parse_byte_range("bytes=5-999", 10), Some((5, 9))); // clamped
        assert_eq!(parse_byte_range("bytes=-3", 10), Some((7, 9))); // last 3 bytes
        assert_eq!(parse_byte_range("bytes=-100", 10), Some((0, 9))); // clamped
        assert_eq!(parse_byte_range(" bytes=2-5 ", 10), Some((2, 5)));
    }

    #[test]
    fn byte_range_rejects_unsatisfiable_and_malformed() {
        assert_eq!(parse_byte_range("bytes=0-5", 0), None); // empty resource
        assert_eq!(parse_byte_range("bytes=-0", 10), None); // zero-length suffix
        assert_eq!(parse_byte_range("bytes=100-200", 10), None); // past the end
        assert_eq!(parse_byte_range("bytes=5-2", 10), None); // start > end
        assert_eq!(parse_byte_range("bytes=abc", 10), None);
        assert_eq!(parse_byte_range("0-5", 10), None); // missing unit
        assert_eq!(parse_byte_range("", 10), None);
    }

    #[test]
    fn byte_range_uses_only_the_first_of_a_multi_range() {
        assert_eq!(parse_byte_range("bytes=0-1,5-6", 10), Some((0, 1)));
    }

    // ---- parse_pdf_page_size -----------------------------------------------

    #[test]
    fn pdf_page_size_reads_the_marp_slide_box() {
        assert_eq!(
            parse_pdf_page_size("{\"pageW\":1280,\"pageH\":720}"),
            Some((1280.0, 720.0))
        );
        // 4:3 decks (front-matter `size: 4:3`).
        assert_eq!(
            parse_pdf_page_size("{\"pageW\":960,\"pageH\":720}"),
            Some((960.0, 720.0))
        );
    }

    #[test]
    fn pdf_page_size_falls_back_to_none_for_anything_unproven() {
        // A non-Marp document sends an empty object.
        assert_eq!(parse_pdf_page_size("{}"), None);
        // Legacy / empty ack (the payload-less form this handler used to match).
        assert_eq!(parse_pdf_page_size(""), None);
        assert_eq!(parse_pdf_page_size("not json"), None);
        assert_eq!(parse_pdf_page_size("{\"pageW\":1280}"), None); // half a size
        assert_eq!(parse_pdf_page_size("{\"pageW\":0,\"pageH\":720}"), None);
        assert_eq!(parse_pdf_page_size("{\"pageW\":-1280,\"pageH\":720}"), None);
        // JSON.stringify(NaN) === "null", so a bad measurement arrives as null.
        assert_eq!(parse_pdf_page_size("{\"pageW\":null,\"pageH\":720}"), None);
        assert_eq!(parse_pdf_page_size("{\"pageW\":\"1280\",\"pageH\":720}"), None);
    }

    // ---- js_call / build_load_file_script ----------------------------------

    #[test]
    fn js_call_reproduces_the_hand_written_guard_strings_byte_for_byte() {
        // These are the exact strings the call sites used before extraction; the
        // spacing (incl. ", " between args) must not drift.
        assert_eq!(
            js_call("loadFileFromRust", &["X"]),
            "if (typeof window.loadFileFromRust === 'function') { window.loadFileFromRust(X); }"
        );
        assert_eq!(
            js_call("__listDirResult", &["7", "[]"]),
            "if (typeof window.__listDirResult === 'function') { window.__listDirResult(7, []); }"
        );
        assert_eq!(
            js_call("__showDropZone", &[]),
            "if (typeof window.__showDropZone === 'function') { window.__showDropZone(); }"
        );
    }

    #[test]
    fn load_file_script_sets_raw_equal_to_content_and_escapes_json() {
        let script = build_load_file_script("a\"b.md", r"C:\d\a.md", "# Hi\n");
        assert!(script.starts_with(
            "if (typeof window.loadFileFromRust === 'function') { window.loadFileFromRust({"
        ));
        assert!(script.ends_with("); }"));
        // Quotes / backslashes / newlines must arrive as valid JSON, not raw text.
        assert!(script.contains(r#"\"b.md"#), "{script}");
        assert!(script.contains(r"C:\\d\\a.md"), "{script}");
        assert!(script.contains(r##""content":"# Hi\n""##), "{script}");
        assert!(script.contains(r##""raw":"# Hi\n""##), "{script}");
    }

    // ---- slugify -----------------------------------------------------------

    fn slug(text: &str) -> String {
        slugify(text, &mut std::collections::HashSet::new())
    }

    #[test]
    fn slugify_lowercases_and_hyphenates() {
        assert_eq!(slug("Hello World"), "hello-world");
        assert_eq!(slug("  Spaced   Out  "), "spaced-out"); // whitespace runs collapse
        assert_eq!(slug("A/B:C"), "abc"); // punctuation dropped
    }

    #[test]
    fn slugify_keeps_cjk_and_strips_edge_hyphens() {
        assert_eq!(slug("\u{65E5}\u{672C}\u{8A9E} \u{898B}\u{51FA}\u{3057}"),
                   "\u{65E5}\u{672C}\u{8A9E}-\u{898B}\u{51FA}\u{3057}");
        // Only ONE hyphen is stripped per end, not a run — `^-|-$`, not `^-+|-+$`.
        // The JS `generateHeadingId` uses the same regex, so the two agree.
        assert_eq!(slug("- leading and trailing -"), "-leading-and-trailing-");
    }

    #[test]
    fn slugify_falls_back_to_heading_and_dedupes() {
        let mut seen = std::collections::HashSet::new();
        assert_eq!(slugify("!!!", &mut seen), "heading");
        assert_eq!(slugify("???", &mut seen), "heading-1");
        assert_eq!(slugify("***", &mut seen), "heading-2");

        let mut seen = std::collections::HashSet::new();
        assert_eq!(slugify("Intro", &mut seen), "intro");
        assert_eq!(slugify("Intro", &mut seen), "intro-1");
        assert_eq!(slugify("Intro", &mut seen), "intro-2");
    }

    #[test]
    fn runtime_data_dir_stays_next_to_a_writable_exe() {
        let exe = Path::new(r"C:\Users\u\AppData\Local\Programs\MdPreviewer");
        let lad = Some(PathBuf::from(r"C:\Users\u\AppData\Local"));
        assert_eq!(runtime_data_dir(exe, true, lad), exe.to_path_buf());
    }

    #[test]
    fn runtime_data_dir_moves_to_local_app_data_under_program_files() {
        let exe = Path::new(r"C:\Program Files\MdPreviewer");
        let lad = Some(PathBuf::from(r"C:\Users\u\AppData\Local"));
        assert_eq!(
            runtime_data_dir(exe, false, lad),
            PathBuf::from(r"C:\Users\u\AppData\Local\MdPreviewer")
        );
        assert_eq!(runtime_data_dir(exe, false, None), env::temp_dir().join("MdPreviewer"));
    }

    #[test]
    fn dir_is_writable_probes_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        assert!(dir_is_writable(dir.path()));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        assert!(!dir_is_writable(&dir.path().join("missing")));
    }

    #[test]
    fn slugify_unicode_word_class_diverges_from_js_generate_heading_id() {
        // KNOWN PRE-EXISTING DIVERGENCE -- pinning current behavior, not endorsing it.
        // Rust's `regex` treats `\w` as Unicode-aware, so the accented letter is
        // kept; the JS `generateHeadingId` in assets/index.html uses JS `\w`, which
        // is ASCII-only, and produces "caf". An exported HTML artifact's sidebar
        // anchor (Rust-generated) therefore misses the in-page id (JS-generated)
        // for accented non-CJK headings. Fixing it is a behavior change and needs
        // its own change window; see CLAUDE.md.
        assert_eq!(slug("Caf\u{00E9}"), "caf\u{00E9}");
    }

    // ---- is_markdown_href / normalize_rel / extension helpers --------------

    #[test]
    fn markdown_href_detection_ignores_fragments_and_case() {
        assert!(is_markdown_href("a.md"));
        assert!(is_markdown_href("a.MARKDOWN"));
        assert!(is_markdown_href("dir/a.md#section"));
        assert!(!is_markdown_href("a.txt"));
        assert!(!is_markdown_href("https://example.com/"));
    }

    #[test]
    fn previewable_ext_accepts_markdown_and_mdx_only() {
        // What `openmdnew:` will hand to a freshly spawned previewer.
        assert!(is_previewable_ext(Path::new(r"C:\d\a.md")));
        assert!(is_previewable_ext(Path::new(r"C:\d\a.MARKDOWN")));
        assert!(is_previewable_ext(Path::new(r"C:\d\bundle.mdx")));
        assert!(!is_previewable_ext(Path::new(r"C:\d\notes.txt")));
        assert!(!is_previewable_ext(Path::new(r"C:\d\pic.png")));
        // A directory (no extension) is not a document; workspace mode opens
        // those through `opendir:` instead.
        assert!(!is_previewable_ext(Path::new(r"C:\d\folder")));
    }

    #[test]
    fn window_pos_parses_pairs_and_rejects_junk() {
        assert_eq!(parse_window_pos("120,80"), Some((120.0, 80.0)));
        assert_eq!(parse_window_pos(" -12.5 , 0 "), Some((-12.5, 0.0)));
        assert_eq!(parse_window_pos("120"), None);
        assert_eq!(parse_window_pos("120,"), None);
        assert_eq!(parse_window_pos("a,b"), None);
        assert_eq!(parse_window_pos("inf,0"), None);
    }

    #[test]
    fn cascade_steps_when_there_is_room_and_wraps_when_there_is_not() {
        let mon_origin = (0.0, 0.0);
        let mon = (2560.0, 1440.0);
        let size = (1216.0, 840.0);
        // Roomy display: each step just offsets down-right of the parent.
        assert_eq!(cascade_origin((300.0, 80.0), size, mon_origin, mon, 36.0), (336.0, 116.0));
        assert_eq!(cascade_origin((300.0, 80.0), size, mon_origin, mon, 72.0), (372.0, 152.0));
        // The real 1920x1200-at-125% laptop case: a 1216x840 window in 1536x960
        // has under one step of slack, so stepping would run off the monitor and
        // the cascade wraps to the top-left instead of saturating on the parent.
        let small = (1536.0, 960.0);
        assert_eq!(cascade_origin((300.0, 80.0), size, mon_origin, small, 36.0), (36.0, 36.0));
        // Successive wrapped steps still land somewhere different.
        assert_eq!(cascade_origin((300.0, 80.0), size, mon_origin, small, 72.0), (72.0, 72.0));
        // A secondary monitor's origin is respected on both paths.
        assert_eq!(
            cascade_origin((1920.0, 0.0), size, (1920.0, 0.0), small, 36.0),
            (1956.0, 36.0)
        );
    }

    #[test]
    fn cascaded_origin_is_clamped_into_the_monitor() {
        let size = (1200.0, 800.0);
        let origin = (0.0, 0.0);
        let mon = (1920.0, 1080.0);
        // Room to cascade: the request is honoured as-is.
        assert_eq!(clamp_window_origin((36.0, 36.0), size, origin, mon, 80.0), (36.0, 36.0));
        // Bottom-right parent: pulled back so the window stays on screen
        // (1920-1200 = 720 across, 1080-80-800 = 200 down).
        assert_eq!(clamp_window_origin((1800.0, 900.0), size, origin, mon, 80.0), (720.0, 200.0));
        // Above/left of the monitor is pulled back to its origin.
        assert_eq!(clamp_window_origin((-50.0, -50.0), size, origin, mon, 80.0), (0.0, 0.0));
        // A secondary monitor's origin is respected, not assumed to be 0,0.
        assert_eq!(clamp_window_origin((1920.0, 0.0), size, (1920.0, 0.0), mon, 80.0), (1920.0, 0.0));
        // A window bigger than the monitor pins to the origin rather than
        // producing an inverted clamp range (which would panic).
        assert_eq!(clamp_window_origin((100.0, 100.0), (4000.0, 3000.0), origin, mon, 80.0), (0.0, 0.0));
    }

    #[test]
    fn normalize_rel_drops_fragment_and_dot_slash_and_folds_separators() {
        assert_eq!(normalize_rel("./dir/a.md"), "dir/a.md");
        assert_eq!(normalize_rel("dir/a.md#frag"), "dir/a.md");
        assert_eq!(normalize_rel(r"dir\a.md"), "dir/a.md");
    }

    #[test]
    fn markdown_and_image_ext_detection() {
        assert!(is_markdown_ext(Path::new("a.MD")));
        assert!(is_markdown_ext(Path::new("a.markdown")));
        assert!(!is_markdown_ext(Path::new("a.mdx"))); // .mdx is a separate format
        assert!(is_image_ext(Path::new("a.JPEG")));
        assert!(!is_image_ext(Path::new("a.mp4")));
    }

    // ---- extract_headings_from_md -----------------------------------------

    #[test]
    fn headings_capture_level_text_and_slug() {
        let hs = extract_headings_from_md("# Title\n\ntext\n\n## Sub A\n\n### Deep\n");
        let got: Vec<_> = hs.iter().map(|h| (h.level, h.text.as_str(), h.slug.as_str())).collect();
        assert_eq!(got, vec![
            (1, "Title", "title"),
            (2, "Sub A", "sub-a"),
            (3, "Deep", "deep"),
        ]);
    }

    #[test]
    fn headings_include_inline_code_text_and_support_setext() {
        let hs = extract_headings_from_md("Title\n=====\n\n## Use `foo()`\n");
        assert_eq!(hs.len(), 2);
        assert_eq!((hs[0].level, hs[0].text.as_str()), (1, "Title"));
        assert_eq!((hs[1].level, hs[1].text.as_str()), (2, "Use foo()"));
    }

    #[test]
    fn headings_skip_fenced_code_and_empty_headings() {
        let hs = extract_headings_from_md("# Real\n\n```\n# Not a heading\n```\n\n##\n");
        let got: Vec<_> = hs.iter().map(|h| h.text.as_str()).collect();
        assert_eq!(got, vec!["Real"]);
    }

    #[test]
    fn headings_dedupe_slugs_across_the_document() {
        let hs = extract_headings_from_md("## Setup\n\n## Setup\n");
        assert_eq!(hs[0].slug, "setup");
        assert_eq!(hs[1].slug, "setup-1");
    }

    // ---- parse_toc_md ------------------------------------------------------
    //
    // Against an EMPTY root every `read_file_headings` misses and
    // `append_unlisted_files` contributes nothing, so the output is a pure
    // function of `toc_text` -- no markdown fixtures on disk are needed.

    fn toc(text: &str) -> Vec<TocNode> {
        let dir = tempfile::tempdir().unwrap();
        parse_toc_md(dir.path(), text)
    }

    #[test]
    fn toc_flat_list_of_links_becomes_files() {
        let t = toc("- [Intro](intro.md)\n- [Next](sub/next.md)\n");
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].kind.as_str(), t[0].name.as_str(), t[0].rel_path.as_str()),
                   ("file", "Intro", "intro.md"));
        assert_eq!((t[1].kind.as_str(), t[1].name.as_str(), t[1].rel_path.as_str()),
                   ("file", "Next", "sub/next.md"));
        assert!(t[0].children.is_none());
    }

    #[test]
    fn toc_nested_list_upgrades_the_parent_to_a_dir() {
        let t = toc("- Chapters\n  - [One](a.md)\n  - [Two](b.md)\n");
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].kind.as_str(), t[0].name.as_str()), ("dir", "Chapters"));
        let kids = t[0].children.as_ref().unwrap();
        assert_eq!(kids.len(), 2);
        assert_eq!(kids[0].rel_path, "a.md");
        assert_eq!(kids[1].rel_path, "b.md");
    }

    #[test]
    fn toc_bullet_with_both_link_and_children_stays_a_dir_and_ignores_the_href() {
        // The `n.children.is_none()` guard means a parent that also carries a link
        // keeps its `dir` kind and never gets a rel_path.
        let t = toc("- [Group](group.md)\n  - [Inner](inner.md)\n");
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].kind.as_str(), t[0].name.as_str()), ("dir", "Group"));
        assert_eq!(t[0].rel_path, "");
        assert_eq!(t[0].children.as_ref().unwrap()[0].rel_path, "inner.md");
    }

    #[test]
    fn toc_link_without_text_falls_back_to_the_file_name() {
        let t = toc("- [](sub/page.md)\n");
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].kind.as_str(), t[0].name.as_str()), ("file", "page.md"));
    }

    #[test]
    fn toc_childless_plain_text_bullet_is_an_empty_dir() {
        let t = toc("- Just a label\n");
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].kind.as_str(), t[0].name.as_str()), ("dir", "Just a label"));
        assert_eq!(t[0].children.as_ref().unwrap().len(), 0);
    }

    #[test]
    fn toc_non_markdown_href_is_not_treated_as_a_file() {
        let t = toc("- [Site](https://example.com/)\n");
        assert_eq!(t.len(), 1);
        // No .md/.markdown suffix -> the file branch is skipped entirely, so the
        // URL never leaks into relPath/absPath. The bullet keeps its label.
        assert_eq!((t[0].kind.as_str(), t[0].name.as_str()), ("dir", "Site"));
        assert_eq!(t[0].rel_path, "");
        assert_eq!(t[0].abs_path, "");
    }

    #[test]
    fn toc_group_name_survives_its_nested_list() {
        // Regression: `cur_text` is shared across items, so before the outer_item
        // save/restore the group below was named "Third" (its last child).
        let t = toc("- Group\n  - [First](a.md)\n  - [Second](b.md)\n  - [Third](c.md)\n");
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].name, "Group");
        assert_eq!(t[0].children.as_ref().unwrap().len(), 3);
    }

    #[test]
    fn toc_group_names_survive_two_levels_of_nesting() {
        let t = toc("- Outer\n  - Inner\n    - [Leaf](a.md)\n  - [Sibling](b.md)\n");
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].name, "Outer");
        let kids = t[0].children.as_ref().unwrap();
        assert_eq!(kids.len(), 2);
        assert_eq!(kids[0].name, "Inner");
        assert_eq!(kids[0].children.as_ref().unwrap()[0].name, "Leaf");
        assert_eq!(kids[1].name, "Sibling");
    }

    #[test]
    fn toc_real_workspace_sample_labels_its_group_correctly() {
        // End-to-end against the shipped sample, which is what surfaced the bug.
        let root = Path::new("samples/workspace");
        let txt = fs::read_to_string(root.join("_toc.md")).unwrap();
        let t = parse_toc_md(root, &txt);
        let names: Vec<_> = t.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, vec!["Introduction", "Chapters", "Conclusion", "Other"]);
    }

    #[test]
    fn toc_strips_dot_slash_and_fragments_from_hrefs() {
        let t = toc("- [A](./docs/a.md#intro)\n");
        assert_eq!(t[0].rel_path, "docs/a.md");
    }

    #[test]
    fn toc_appends_on_disk_files_missing_from_the_list_under_other() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("listed.md"), "# Listed\n").unwrap();
        fs::write(dir.path().join("stray.md"), "# Stray\n").unwrap();

        let t = parse_toc_md(dir.path(), "- [Listed](listed.md)\n");
        // The listed file keeps its position and now resolves its real headings.
        assert_eq!(t[0].rel_path, "listed.md");
        assert_eq!(t[0].title.as_deref(), Some("Listed"));
        // The unlisted one is appended in a synthetic trailing group.
        let other = t.last().unwrap();
        assert_eq!(other.kind, "dir");
        let names: Vec<_> = other.children.as_ref().unwrap()
            .iter().map(|n| n.rel_path.as_str()).collect();
        assert!(names.contains(&"stray.md"), "expected stray.md in {:?}", names);
        assert!(!names.contains(&"listed.md"), "listed.md must not be duplicated");
    }
}
