// Editor display preferences: font size (zoom) and font family.
//
// Pure logic + a keymap factory only — the settings modal, the status bar and
// localStorage live in entry.js, same split as mdTable.js / marpSlides.js. That
// split is what makes editorPrefs.test.mjs runnable under bare `node`.
//
// The values produced here are applied as CSS custom properties on :root
// (--editor-font-size / --editor-font-family), NOT through a Compartment.
// Font size holds no state and renders no decorations, so there is nothing to go
// stale — the same reasoning entry.js records for tablePaste's closure flag.
// Reconfiguring a Compartment would be a transaction and a ViewPlugin teardown
// for what is ultimately one CSS variable write.
//
// NOTE the caller must follow every size change with view.requestMeasure():
// CodeMirror caches character width and line height in its heightOracle, and
// EditorView.lineWrapping is on, so without a re-measure the wrap points and the
// caret drift apart from the rendered glyphs.

export const FONT_SIZE_MIN = 9;
export const FONT_SIZE_MAX = 32;
export const FONT_SIZE_DEFAULT = 15;   // the historical hard-coded value

// Integer px within [MIN, MAX]. Anything unparseable (null, '', 'abc', NaN,
// Infinity) falls back to the default rather than throwing, because this also
// guards values read back out of localStorage, which a user can hand-edit.
export function clampFontSize(n) {
  const v = typeof n === 'number' ? n : parseFloat(n);
  if (!isFinite(v)) return FONT_SIZE_DEFAULT;
  return Math.min(FONT_SIZE_MAX, Math.max(FONT_SIZE_MIN, Math.round(v)));
}

export function stepFontSize(cur, delta) {
  return clampFontSize(clampFontSize(cur) + (parseFloat(delta) || 0));
}

// Monospace-ish stacks that all render Japanese acceptably. Only the `key` is
// persisted. An installed font outside this list is persisted as
// `system:<family name>` instead (see systemFontName below).
//
// `labelKey` is an i18n key resolved at render time (the label must follow a
// language switch). ⚠️ `stack` is NOT copy — "BIZ UDゴシック" there is a real
// font name and translating it makes font selection fail silently.
export const FONT_FAMILIES = [
  {
    key: 'cascadia',
    labelKey: 'ed.font.cascadia',
    stack: '"Cascadia Code", "Source Han Code JP", "Yu Gothic UI", Consolas, monospace',
  },
  {
    key: 'consolas',
    labelKey: 'ed.font.consolas',
    stack: 'Consolas, "Yu Gothic UI", monospace',
  },
  {
    key: 'bizud',
    labelKey: 'ed.font.bizud',
    stack: '"BIZ UDGothic", "BIZ UDゴシック", "Yu Gothic UI", monospace',
  },
  {
    key: 'yugothic',
    labelKey: 'ed.font.yugothic',
    stack: '"Yu Gothic UI", "Yu Gothic", "Meiryo", monospace',
  },
];

export const FONT_FAMILY_DEFAULT = 'cascadia';

export function fontFamilyKeys() {
  return FONT_FAMILIES.map((f) => f.key);
}

// An installed font's name as a quoted CSS string, or '' when it is not a
// plausible family name. Rejects rather than escapes: localStorage is
// hand-editable, and no arbitrary CSS may reach a style attribute through it.
// Mirror: __cssFontName() in assets/index.html.
export function cssFontName(name) {
  const s = typeof name === 'string' ? name.trim() : '';
  return s && s.length <= 128 && !/["\\<>{};\u0000-\u001f\u007f]/.test(s) ? `"${s}"` : '';
}

export const SYSTEM_FONT_PREFIX = 'system:';

// The family name inside a `system:` key, or '' for a preset key or junk.
export function systemFontName(key) {
  if (typeof key !== 'string' || !key.startsWith(SYSTEM_FONT_PREFIX)) return '';
  const name = key.slice(SYSTEM_FONT_PREFIX.length).trim();
  return cssFontName(name) ? name : '';
}

export function isFontKey(key) {
  return fontFamilyKeys().indexOf(key) >= 0 || systemFontName(key) !== '';
}

// The `/system-fonts` list (src/fonts_win.rs) split into the picker's two groups.
// `value` is the persisted key; `label` follows the UI language and is display
// only.
export function groupSystemFonts(list, lang) {
  const out = { mono: [], other: [] };
  for (const f of Array.isArray(list) ? list : []) {
    if (!f || !cssFontName(f.name)) continue;
    (f.mono ? out.mono : out.other).push({
      value: SYSTEM_FONT_PREFIX + f.name,
      label: (lang === 'ja' && f.ja) || f.name,
    });
  }
  const byLabel = (a, b) => a.label.localeCompare(b.label, lang);
  out.mono.sort(byLabel);
  out.other.sort(byLabel);
  return out;
}

export function fontStackOf(key) {
  const name = systemFontName(key);
  // The default stack stays behind it, for the kana a Latin-only font lacks.
  if (name) return cssFontName(name) + ', ' + FONT_FAMILIES[0].stack;
  const hit = FONT_FAMILIES.find((f) => f.key === key);
  return (hit || FONT_FAMILIES[0]).stack;
}

// A CSS weight as a string, or '' (the font's regular) for anything else.
export function fontWeightValue(v) {
  const n = /^\d{1,4}$/.test(String(v == null ? '' : v)) ? Number(v) : 0;
  return n >= 1 && n <= 1000 ? String(n) : '';
}

// The conventional names of the CSS weights. Terms, not copy: the same in both
// UI languages. Mirror: __FONT_WEIGHT_NAMES in assets/index.html.
export const FONT_WEIGHT_NAMES = {
  100: 'Thin', 200: 'ExtraLight', 300: 'Light', 350: 'SemiLight', 400: 'Regular',
  500: 'Medium', 600: 'SemiBold', 700: 'Bold', 800: 'ExtraBold', 900: 'Black',
};
export function fontWeightLabel(w) {
  return w + (FONT_WEIGHT_NAMES[w] ? ' ' + FONT_WEIGHT_NAMES[w] : '');
}

// What the font behind `key` really offers: { weights: [300, 400, …], italic }.
// For a preset that is its stack's first installed family plus its first Japanese
// one, since a Latin face in front leaves the kana to the other. Empty until the
// `/system-fonts` list has arrived. Mirror: __bodyFontFaces() in assets/index.html.
export function fontFacesOf(list, key) {
  const fonts = Array.isArray(list) ? list : [];
  const find = (n) => fonts.find((f) =>
    [f.name, f.ja].some((x) => x && x.toLowerCase() === n.toLowerCase()));
  const own = systemFontName(key);
  const names = own ? [own]
    : fontStackOf(key).split(',').map((n) => n.trim().replace(/^"|"$/g, ''));
  const hits = names.map(find).filter(Boolean);
  const used = [hits[0], hits.find((f) => f.japanese)].filter(Boolean);
  return {
    weights: [...new Set(used.flatMap((f) => f.weights || []))].sort((a, b) => a - b),
    italic: used.length > 0 && !!used[0].italic,
  };
}

// `:fontsize` argument forms: absolute (`17`), relative (`+2` / `-2`), and
// reset (`reset` / `default` / omitted). Returns the resulting px, or null when
// the argument is present but unintelligible so the caller can report an error
// instead of silently resetting.
export function parseFontSizeArg(arg, cur) {
  const s = String(arg == null ? '' : arg).trim().toLowerCase();
  if (s === '' || s === 'reset' || s === 'default') return FONT_SIZE_DEFAULT;
  if (/^[+-]\d+$/.test(s)) return stepFontSize(cur, parseInt(s, 10));
  if (/^\d+$/.test(s)) return clampFontSize(parseInt(s, 10));
  return null;
}

// Non-Vim keybindings, spread into the editor's keymap.of([...]) before the
// default keymap.
//
// Two constraints shape this list:
//
//   1. Mod-Shift-- is NOT bound, and must never be: cells.js already owns it for
//      "split cell at cursor". Zoom-out is the SHIFT-LESS Mod-- only.
//   2. On a Japanese keyboard `=` is Shift+`-` and `+` is Shift+`;`, so which of
//      Mod-= / Mod-Shift-= / Mod-+ actually fires depends on the layout. All
//      three are bound so zoom-in works on JP and US layouts alike.
//
// A plain keymap layer is sufficient even with Vim on: @replit/codemirror-vim
// only swallows keys whose name is a single character in non-insert mode
// (dist/index.js — `key.length === 1`), and `<C-=>` / `<C-->` / `<C-0>` are
// longer. cells.js's pre-Vim keydown gate likewise returns false for any
// ctrl/meta/alt combo except Ctrl+r, and entry.js's document-level Esc chain
// bails on modifiers. So no Prec.highest(domEventHandlers) gate is needed here.
export function editorPrefsKeymap({ onZoomIn, onZoomOut, onZoomReset }) {
  return [
    { key: 'Mod-=', preventDefault: true, run: () => { onZoomIn(); return true; } },
    { key: 'Mod-Shift-=', preventDefault: true, run: () => { onZoomIn(); return true; } },
    { key: 'Mod-+', preventDefault: true, run: () => { onZoomIn(); return true; } },
    { key: 'Mod--', preventDefault: true, run: () => { onZoomOut(); return true; } },
    { key: 'Mod-0', preventDefault: true, run: () => { onZoomReset(); return true; } },
  ];
}
