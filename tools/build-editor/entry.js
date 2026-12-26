// Editor entrypoint. Bundled as IIFE -> window.MdEditor.create(target, opts).
//
// Wire:
//   window.__initialFile = { path, content }   (injected by Rust)
//   window.__loadFile({path, content})         (called by Rust on switch / save echo)
//   window.__previewScrolledTo(line)           (preview→editor cursor sync)
//   window.__confirmClose(quitApp)             (Rust asks before closing/quitting)
//   window.ipc.postMessage('editor:ready')
//   window.ipc.postMessage('editor:save:' + JSON.stringify({path, content}))
//   window.ipc.postMessage('editor:cursor:' + line)
//   window.ipc.postMessage('editor:close:')
//   window.ipc.postMessage('editor:closeconfirm:<save|discard|cancel>:<editor|app>')

import { EditorState, Compartment, StateEffect, Transaction, Prec } from '@codemirror/state';
import {
  EditorView, keymap, lineNumbers, drawSelection, highlightActiveLine,
  highlightActiveLineGutter,
} from '@codemirror/view';
import {
  foldGutter, foldService, foldedRanges, foldEffect, unfoldEffect,
  unfoldAll, indentOnInput, syntaxHighlighting,
  defaultHighlightStyle, bracketMatching,
} from '@codemirror/language';
import { markdown, markdownLanguage } from '@codemirror/lang-markdown';
import { history, historyKeymap, defaultKeymap, indentWithTab } from '@codemirror/commands';
import { search, searchKeymap } from '@codemirror/search';
import { autocompletion, completionKeymap, startCompletion, completionStatus } from '@codemirror/autocomplete';
import { oneDark } from '@codemirror/theme-one-dark';
import { vim, Vim, getCM } from '@replit/codemirror-vim';

import { mathInputAssistKeymap, isInsideMath, leftRightAutoPair } from './mathInputAssist.js';
import { charCount } from './charCount.js';
import { texEnvCompletionSource } from './texEnvComplete.js';
import { katexCommandCompletionSource } from './katexCommandComplete.js';
import { pathCompletionSource } from './pathComplete.js';
import { fencedDivCompletionSource } from './fencedDivComplete.js';
import { fenceTemplateCompletionSource } from './fenceTemplateComplete.js';
import { spanStyleCompletionSource } from './spanStyleComplete.js';
import { frontMatterCompletionSource, frontMatterBlankFieldAt } from './frontMatterComplete.js';
import { installJpWordMotion } from './jpWordMotion.js';
import {
  KEY_LAYOUTS, DEFAULT_KEY_LAYOUT, keyLayoutKeys, applyKeyLayout,
} from './keyLayout.js';
import { t, applyI18n, initLang, setLang, readLangPref, getLang } from './i18n.js';
import { numberedListIndentKeymap } from './numberedListIndent.js';
import { installClipboardSync } from './clipboardSync.js';
import {
  isMarpDocument, insertSlideAfter, copySlide, cutSlide,
  marpSlideKeymap, SLIDE_CLASSES, SLIDE_TEMPLATES,
  insertSlideTemplate, insertDeckTemplate,
} from './marpSlides.js';
import {
  insertTable, tableColumnHighlight, mdTableKeymap, TABLE_ALIGNS,
} from './mdTable.js';
import { tablePaste, plainPasteKeymap } from './tablePaste.js';
import {
  FONT_SIZE_MIN, FONT_SIZE_MAX, FONT_SIZE_DEFAULT,
  clampFontSize, stepFontSize, parseFontSizeArg,
  FONT_FAMILIES, FONT_FAMILY_DEFAULT, fontStackOf,
  isFontKey, systemFontName, groupSystemFonts,
  fontWeightValue, fontWeightLabel, fontFacesOf,
  editorPrefsKeymap,
} from './editorPrefs.js';
import {
  cellMode, cellModeOf, setCellMode, cellList, cellAt, cellIndexAt, cellRunLine,
  insertCellBelow, selectNextCell, installCellMotions, CELL_HELP,
} from './cells.js';

// ---------- ATX heading fold service ----------
function headingLevel(line) {
  const m = /^(#{1,6})\s/.exec(line);
  return m ? m[1].length : 0;
}
function computeHeadingFoldRange(state, headingLineNum) {
  const startLine = state.doc.line(headingLineNum);
  const lvl = headingLevel(startLine.text);
  if (lvl === 0) return null;
  let end = startLine.to;
  for (let i = startLine.number + 1; i <= state.doc.lines; i++) {
    const ln = state.doc.line(i);
    const lv = headingLevel(ln.text);
    if (lv > 0 && lv <= lvl) break;
    end = ln.to;
  }
  if (end <= startLine.to) return null;
  return { from: startLine.to, to: end };
}
const headingFold = foldService.of((state, lineStart) => {
  const startLine = state.doc.lineAt(lineStart);
  return computeHeadingFoldRange(state, startLine.number);
});

function findHeadingLine(state, fromLine, dir) {
  const total = state.doc.lines;
  let i = fromLine + dir;
  while (i >= 1 && i <= total) {
    if (headingLevel(state.doc.line(i).text) > 0) return i;
    i += dir;
  }
  return 0;
}
function enclosingHeadingLine(state, fromLine) {
  for (let i = fromLine; i >= 1; i--) {
    if (headingLevel(state.doc.line(i).text) > 0) return i;
  }
  return 0;
}
function moveToHeading(view, dir) {
  if (!view) return;
  const state = view.state;
  const curLine = state.doc.lineAt(state.selection.main.head).number;
  const target = findHeadingLine(state, curLine, dir);
  if (!target) return;
  const pos = state.doc.line(target).from;
  view.dispatch({ selection: { anchor: pos }, scrollIntoView: true });
}
function isRangeFolded(state, range) {
  let found = false;
  foldedRanges(state).between(range.from, range.to, (from, to) => {
    if (from === range.from && to === range.to) { found = true; return false; }
  });
  return found;
}
function toggleSectionFold(view) {
  if (!view) return;
  const state = view.state;
  const curLine = state.doc.lineAt(state.selection.main.head).number;
  const headingLn = enclosingHeadingLine(state, curLine);
  if (!headingLn) return;
  const range = computeHeadingFoldRange(state, headingLn);
  if (!range) return;
  const effect = isRangeFolded(state, range)
    ? unfoldEffect.of(range)
    : foldEffect.of(range);
  view.dispatch({ effects: effect });
}
function computeBodyOnlyFoldRange(state, headingLineNum) {
  const startLine = state.doc.line(headingLineNum);
  if (headingLevel(startLine.text) === 0) return null;
  let end = startLine.to;
  for (let i = startLine.number + 1; i <= state.doc.lines; i++) {
    const ln = state.doc.line(i);
    if (headingLevel(ln.text) > 0) break;
    end = ln.to;
  }
  if (end <= startLine.to) return null;
  return { from: startLine.to, to: end };
}
function toggleAllHeadingFolds(view) {
  if (!view) return;
  const state = view.state;
  let anyFolded = false;
  foldedRanges(state).between(0, state.doc.length, () => { anyFolded = true; return false; });
  if (anyFolded) { unfoldAll(view); return; }
  const effects = [];
  for (let i = 1; i <= state.doc.lines; i++) {
    if (headingLevel(state.doc.line(i).text) === 0) continue;
    const range = computeBodyOnlyFoldRange(state, i);
    if (range) effects.push(foldEffect.of(range));
  }
  if (effects.length) view.dispatch({ effects });
}

// ---------- IPC helpers ----------
function ipcSend(msg) {
  try { window.ipc && window.ipc.postMessage && window.ipc.postMessage(msg); } catch (_) {}
}

export function create(root, opts = {}) {
  const status = document.createElement('div');
  status.className = 'status-bar';
  const statusFile = document.createElement('span');
  statusFile.className = 'status-file';
  const statusRight = document.createElement('span');
  statusRight.className = 'status-right';
  const statusInfo = document.createElement('span');
  statusInfo.className = 'status-info';
  statusInfo.style.cursor = 'pointer';
  statusInfo.dataset.i18nAttr = 'title:ed.status.charCountHint';
  const statusCtrls = document.createElement('span');
  statusCtrls.className = 'status-ctrls';
  // The bar carries ACTIONS only. Every preference (font size / family, theme,
  // line numbers, Vim, cell mode, table column highlight, table paste, live
  // preview) lives in the settings modal instead — the bar had grown to seven
  // controls, which is what previously forced `editor:tablePaste` to be
  // reachable through `:set notablepaste` alone, with no UI at all.
  const btnSettings = document.createElement('button');
  btnSettings.className = 'status-btn';
  btnSettings.type = 'button';
  btnSettings.dataset.i18n = 'ed.status.settings';
  btnSettings.dataset.i18nAttr = 'title:ed.status.settingsTitle';
  // Markdown table insert. An action, not a preference, so it stays on the bar.
  // Unlike the Marp trio it is visible in every document: inserting a table is
  // meaningful anywhere.
  const btnTable = document.createElement('button');
  btnTable.className = 'status-btn';
  btnTable.type = 'button';
  btnTable.dataset.i18n = 'ed.status.table';
  btnTable.dataset.i18nAttr = 'title:ed.status.tableTitle';
  // Marp slide helpers — only shown for Marp documents (see updateMarpButtons).
  const btnSlideAdd = document.createElement('button');
  btnSlideAdd.className = 'status-btn';
  btnSlideAdd.type = 'button';
  btnSlideAdd.dataset.i18n = 'ed.status.slideAdd';
  btnSlideAdd.dataset.i18nAttr = 'title:ed.status.slideAddTitle';
  btnSlideAdd.style.display = 'none';
  const btnSlideCopy = document.createElement('button');
  btnSlideCopy.className = 'status-btn';
  btnSlideCopy.type = 'button';
  btnSlideCopy.dataset.i18n = 'ed.status.slideCopy';
  btnSlideCopy.dataset.i18nAttr = 'title:ed.status.slideCopyTitle';
  btnSlideCopy.style.display = 'none';
  const btnSlideCut = document.createElement('button');
  btnSlideCut.className = 'status-btn';
  btnSlideCut.type = 'button';
  btnSlideCut.dataset.i18n = 'ed.status.slideCut';
  btnSlideCut.dataset.i18nAttr = 'title:ed.status.slideCutTitle';
  btnSlideCut.style.display = 'none';
  // The non-Marp counterpart of the trio: turn the document into a deck.
  const btnMarpDeck = document.createElement('button');
  btnMarpDeck.className = 'status-btn';
  btnMarpDeck.type = 'button';
  btnMarpDeck.dataset.i18n = 'ed.status.marp';
  btnMarpDeck.dataset.i18nAttr = 'title:ed.status.marpTitle';
  btnMarpDeck.style.display = 'none';
  statusCtrls.append(btnSettings, btnTable, btnMarpDeck,
                     btnSlideAdd, btnSlideCopy, btnSlideCut);
  statusRight.append(statusInfo, statusCtrls);
  status.appendChild(statusFile);
  status.appendChild(statusRight);

  // Hot-zone strip at the very top of the window that re-opens the status bar
  // on hover (the bar itself auto-hides; see editor.css).
  const hotzone = document.createElement('div');
  hotzone.className = 'status-hotzone';

  const editorHost = document.createElement('div');
  editorHost.className = 'editor-host';

  root.appendChild(editorHost);
  root.appendChild(hotzone);
  root.appendChild(status);

  // Modal for character count (opened by clicking the status bar — `C` is Vim's
  // change-to-EOL operator, so it is deliberately not bound; see the note next to
  // the Vim mapping block below).
  const modal = document.createElement('div');
  modal.className = 'cc-modal';
  modal.style.display = 'none';
  modal.innerHTML = `
    <div class="cc-panel" role="dialog" aria-modal="true">
      <button class="cc-close" type="button" data-i18n-attr="aria-label:common.close">&times;</button>
      <h2 data-i18n="ed.cc.title"></h2>
      <table class="cc-table"><tbody></tbody></table>
      <div class="cc-hint" data-i18n-html="ed.cc.hint"></div>
    </div>`;
  document.body.appendChild(modal);
  modal.querySelector('.cc-close').addEventListener('click', () => closeModal());
  modal.addEventListener('click', (e) => { if (e.target === modal) closeModal(); });
  function openModal() {
    document.body.classList.add('status-pinned');
    const text = view.state.doc.toString();
    const sel = view.state.selection.main;
    const selText = sel.empty ? '' : view.state.sliceDoc(sel.from, sel.to);
    const stats = charCount(text);
    const rows = [
      [t('ed.cc.charsAll'), stats.charsAll],
      [t('ed.cc.charsNoSpace'), stats.charsNoSpace],
      [t('ed.cc.bodyChars'), stats.bodyChars],
      [t('ed.cc.words'), stats.words],
      [t('ed.cc.lines'), stats.lines],
      [t('ed.cc.paragraphs'), stats.paragraphs],
    ];
    if (selText) {
      const s = charCount(selText);
      rows.push(['—', '']);
      rows.push([t('ed.cc.selChars'), s.charsNoSpace]);
      rows.push([t('ed.cc.selWords'), s.words]);
    }
    const tbody = modal.querySelector('tbody');
    tbody.innerHTML = rows.map(([k, v]) =>
      `<tr><td>${k}</td><td class="num">${v}</td></tr>`).join('');
    modal.style.display = 'flex';
  }
  function closeModal() {
    modal.style.display = 'none';
    document.body.classList.remove('status-pinned');
  }

  // Marp slide-class picker modal (mirrors the cc-modal pattern).
  const slideModal = document.createElement('div');
  slideModal.className = 'cc-modal';
  slideModal.style.display = 'none';
  slideModal.innerHTML = `
    <div class="cc-panel" role="dialog" aria-modal="true">
      <button class="cc-close" type="button" data-i18n-attr="aria-label:common.close">&times;</button>
      <h2 data-i18n="ed.slide.title"></h2>
      <h3 class="slide-grid-label" data-i18n="ed.slide.templates"></h3>
      <div class="slide-class-grid slide-tpl-grid"></div>
      <h3 class="slide-grid-label" data-i18n="ed.slide.classes"></h3>
      <div class="slide-class-grid slide-cls-grid"></div>
      <div class="cc-hint" data-i18n-html="ed.slide.hint"></div>
    </div>`;
  document.body.appendChild(slideModal);
  slideModal.querySelector('.cc-close').addEventListener('click', () => closeSlideModal());
  slideModal.addEventListener('click', (e) => { if (e.target === slideModal) closeSlideModal(); });
  // Placeholder copy for the templates, resolved at insert time (UI language).
  const tplText = (k) => t('ed.tpl.ph.' + k);
  {
    const grid = slideModal.querySelector('.slide-tpl-grid');
    SLIDE_TEMPLATES.forEach((tpl) => {
      const b = document.createElement('button');
      b.className = 'slide-class-btn';
      b.type = 'button';
      b.dataset.i18n = 'ed.tpl.' + tpl.id;
      b.addEventListener('click', () => {
        closeSlideModal();
        insertSlideTemplate(view, tpl, tplText);
        if (tpl.path) setTimeout(() => startCompletion(view), 0);
      });
      grid.appendChild(b);
    });
  }
  {
    const grid = slideModal.querySelector('.slide-cls-grid');
    SLIDE_CLASSES.forEach((name) => {
      const b = document.createElement('button');
      b.className = 'slide-class-btn';
      b.type = 'button';
      if (name === 'none') b.dataset.i18n = 'ed.slide.noClass'; else b.textContent = name;
      b.addEventListener('click', () => {
        closeSlideModal();
        insertSlideAfter(view, name === 'none' ? '' : name);
      });
      grid.appendChild(b);
    });
  }
  function openSlideModal() {
    // Every "insert slide" gesture (+ Slide, :slide, gsi, Ctrl+Alt+N, cell mode)
    // lands here; in a document that is not a deck yet, offer to make it one.
    if (!isMarpDocument(view.state.doc.toString())) { openDeckModal(); return; }
    document.body.classList.add('status-pinned');
    slideModal.style.display = 'flex';
    const first = slideModal.querySelector('.slide-class-btn');
    if (first) setTimeout(() => first.focus(), 0);
  }
  function closeSlideModal() {
    slideModal.style.display = 'none';
    document.body.classList.remove('status-pinned');
    setTimeout(() => view.focus(), 0);
  }

  // Marp deck template (mirrors the table picker). Offered where the slide
  // picker would be meaningless: a document that is not a Marp deck yet.
  const deckModal = document.createElement('div');
  deckModal.className = 'cc-modal';
  deckModal.style.display = 'none';
  deckModal.innerHTML = `
    <div class="cc-panel" role="dialog" aria-modal="true">
      <button class="cc-close" type="button" data-i18n-attr="aria-label:common.close">&times;</button>
      <h2 data-i18n="ed.deck.title"></h2>
      <div class="table-size-form deck-form">
        <label><span data-i18n="ed.deck.theme"></span><select class="deck-theme">
          <option value="" data-i18n="ed.deck.themeDefault"></option>
        </select></label>
        <label><span data-i18n="ed.deck.paginate"></span><input type="checkbox" class="deck-paginate" checked></label>
      </div>
      <div class="cc-actions"><button class="cc-btn deck-insert" type="button" data-i18n="ed.deck.insert"></button></div>
      <div class="cc-hint" data-i18n-html="ed.deck.hint"></div>
    </div>`;
  document.body.appendChild(deckModal);
  const deckTheme = deckModal.querySelector('.deck-theme');
  const deckPaginate = deckModal.querySelector('.deck-paginate');
  deckModal.querySelector('.cc-close').addEventListener('click', () => closeDeckModal());
  deckModal.addEventListener('click', (e) => { if (e.target === deckModal) closeDeckModal(); });
  deckModal.querySelector('.deck-insert').addEventListener('click', () => commitDeckModal());
  // Enter submits; Escape bubbles to the global modal-Esc chain.
  deckModal.querySelector('.table-size-form').addEventListener('keydown', (e) => {
    if (e.key === 'Enter') { e.preventDefault(); commitDeckModal(); }
  });
  function commitDeckModal() {
    const opts = { theme: deckTheme.value, paginate: deckPaginate.checked };
    closeDeckModal();
    insertDeckTemplate(view, opts, tplText);
    updateMarpButtons();
  }
  function openDeckModal() {
    // Theme names are data (marp-core built-ins + the assets/marp/*.css themes
    // the host injected as __marpUserThemes), rebuilt per open; the first,
    // i18n'd "(default)" option stays.
    const names = ['default', 'gaia', 'uncover'];
    for (const n of (Array.isArray(window.__marpUserThemes) ? window.__marpUserThemes : [])) {
      if (typeof n === 'string' && n && !names.includes(n)) names.push(n);
    }
    while (deckTheme.options.length > 1) deckTheme.remove(1);
    for (const n of names) deckTheme.add(new Option(n, n));
    deckTheme.value = names.includes('magenta') ? 'magenta' : '';
    document.body.classList.add('status-pinned');
    deckModal.style.display = 'flex';
    setTimeout(() => deckTheme.focus(), 0);
  }
  function closeDeckModal() {
    deckModal.style.display = 'none';
    document.body.classList.remove('status-pinned');
    setTimeout(() => view.focus(), 0);
  }

  // Table size picker (mirrors the cc-modal pattern). "Rows" counts the header
  // row; the delimiter row is structural and never counted.
  const tableModal = document.createElement('div');
  tableModal.className = 'cc-modal';
  tableModal.style.display = 'none';
  tableModal.innerHTML = `
    <div class="cc-panel" role="dialog" aria-modal="true">
      <button class="cc-close" type="button" data-i18n-attr="aria-label:common.close">&times;</button>
      <h2 data-i18n="ed.table.title"></h2>
      <div class="table-size-form">
        <label><span data-i18n="ed.table.rows"></span><input type="number" class="tbl-rows" min="1" max="50" value="3"></label>
        <label><span data-i18n="ed.table.cols"></span><input type="number" class="tbl-cols" min="1" max="20" value="3"></label>
        <label><span data-i18n="ed.table.align"></span><select class="tbl-align">
          <option value="" data-i18n="ed.table.alignDefault"></option>
          ${TABLE_ALIGNS.map((a) => `<option value="${a}">${a}</option>`).join('')}
        </select></label>
      </div>
      <div class="cc-actions"><button class="cc-btn tbl-insert" type="button" data-i18n="ed.table.insert"></button></div>
      <div class="cc-hint" data-i18n-html="ed.table.hint"></div>
    </div>`;
  document.body.appendChild(tableModal);
  const tblRows = tableModal.querySelector('.tbl-rows');
  const tblCols = tableModal.querySelector('.tbl-cols');
  const tblAlign = tableModal.querySelector('.tbl-align');
  tableModal.querySelector('.cc-close').addEventListener('click', () => closeTableModal());
  tableModal.addEventListener('click', (e) => { if (e.target === tableModal) closeTableModal(); });
  tableModal.querySelector('.tbl-insert').addEventListener('click', () => commitTableModal());
  // Enter submits from any field. Escape is deliberately NOT handled here so it
  // bubbles to the global modal-Esc chain below.
  tableModal.querySelector('.table-size-form').addEventListener('keydown', (e) => {
    if (e.key === 'Enter') { e.preventDefault(); commitTableModal(); }
  });
  function commitTableModal() {
    const r = parseInt(tblRows.value, 10);
    const c = parseInt(tblCols.value, 10);
    closeTableModal();
    insertTable(view, Number.isFinite(r) ? r : 3, Number.isFinite(c) ? c : 3,
                { align: tblAlign.value || null });
  }
  function openTableModal(rows, cols, align) {
    if (Number.isFinite(rows)) tblRows.value = String(rows);
    if (Number.isFinite(cols)) tblCols.value = String(cols);
    if (align) tblAlign.value = align;
    document.body.classList.add('status-pinned');
    tableModal.style.display = 'flex';
    setTimeout(() => { tblRows.focus(); tblRows.select(); }, 0);
  }
  function closeTableModal() {
    tableModal.style.display = 'none';
    document.body.classList.remove('status-pinned');
    setTimeout(() => view.focus(), 0);
  }

  // Cell-mode key list (reuses the cc-modal shell). Built from CELL_HELP so the
  // keymap in cells.js and this list cannot drift apart.
  const cellHelpModal = document.createElement('div');
  cellHelpModal.className = 'cc-modal';
  cellHelpModal.style.display = 'none';
  cellHelpModal.innerHTML = `
    <div class="cc-panel" role="dialog" aria-modal="true">
      <button class="cc-close" type="button" data-i18n-attr="aria-label:common.close">&times;</button>
      <h2 data-i18n="ed.cells.title"></h2>
      <div class="cell-help-grid">
        ${CELL_HELP.map(([k, key]) =>
          `<div class="cell-help-key">${k}</div><div class="cell-help-desc" data-i18n="${key}"></div>`).join('')}
      </div>
      <div class="cc-hint" data-i18n-html="ed.cells.hint"></div>
    </div>`;
  document.body.appendChild(cellHelpModal);
  cellHelpModal.querySelector('.cc-close').addEventListener('click', () => closeCellHelp());
  cellHelpModal.addEventListener('click', (e) => {
    if (e.target === cellHelpModal) closeCellHelp();
  });
  function openCellHelp() {
    document.body.classList.add('status-pinned');
    cellHelpModal.style.display = 'flex';
  }
  function closeCellHelp() {
    cellHelpModal.style.display = 'none';
    document.body.classList.remove('status-pinned');
    setTimeout(() => view.focus(), 0);
  }

  // ---------- Settings modal (reuses the cc-modal shell) ----------
  // The single home for every preference. It only ever calls the existing
  // setters, so the Vim `:set` / `gtc` / `gmc` paths keep working untouched and
  // there is exactly one place that owns each pref's state.
  //
  // Each row carries its shortcut / ex-command as a hint: before this modal the
  // status-bar buttons' title= tooltips were the only documentation surface for
  // them, and consolidating the buttons away would otherwise have lost that.
  const settingsModal = document.createElement('div');
  settingsModal.className = 'cc-modal';
  settingsModal.style.display = 'none';
  // data-i18n on each <option>, not a resolved label: this innerHTML is assigned
  // ONCE at boot, so a resolved string would freeze the language. applyI18n()
  // rewrites option text in place, which keeps every cached element reference
  // (settingsCtl) valid — that is what makes live switching possible here
  // without rebuilding any modal.
  const fontOptions = FONT_FAMILIES
    .map((f) => `<option value="${f.key}" data-i18n="${f.labelKey}"></option>`).join('');
  const keyLayoutOptions = keyLayoutKeys()
    .map((k) => `<option value="${k}" data-i18n="${KEY_LAYOUTS[k].labelKey}"></option>`).join('');
  settingsModal.innerHTML = `
    <div class="cc-panel" role="dialog" aria-modal="true" data-modal="settings" data-i18n-attr="aria-label:ed.settings.aria">
      <button class="cc-close" type="button" data-i18n-attr="aria-label:common.close">&times;</button>
      <h2 data-i18n="ed.settings.title"></h2>
      <div class="settings-body">
        <div class="settings-section">
          <h3 data-i18n="ed.settings.secDisplay"></h3>
          <div class="settings-row">
            <span class="settings-label"><span data-i18n="ed.settings.lang"></span>
              <span class="settings-hint" data-i18n="ed.settings.langHint"></span>
            </span>
            <span class="settings-control">
              <span class="settings-seg" data-seg="uiLang">
                <button type="button" data-val="auto" data-i18n="common.lang.auto"></button>
                <button type="button" data-val="ja" data-i18n="common.lang.ja"></button>
                <button type="button" data-val="en" data-i18n="common.lang.en"></button>
              </span>
            </span>
          </div>
          <div class="settings-row">
            <span class="settings-label"><span data-i18n="ed.settings.fontSize"></span>
              <span class="settings-hint" data-i18n-html="ed.settings.fontSizeHint"></span>
            </span>
            <span class="settings-control">
              <button class="settings-step" type="button" data-act="font-minus" data-i18n-attr="aria-label:ed.settings.smaller">−</button>
              <span class="settings-value" data-el="font-value">15px</span>
              <button class="settings-step" type="button" data-act="font-plus" data-i18n-attr="aria-label:ed.settings.larger">＋</button>
              <button class="settings-reset" type="button" data-act="font-reset" data-i18n="ed.settings.reset"></button>
            </span>
          </div>
          <div class="settings-row">
            <span class="settings-label"><span data-i18n="ed.settings.fontFamily"></span>
              <span class="settings-hint" data-i18n="ed.settings.fontFamilyHint"></span>
            </span>
            <span class="settings-control">
              <select data-el="font-family" data-i18n-attr="aria-label:ed.settings.fontFamily">${fontOptions}</select>
            </span>
          </div>
          <div class="settings-row">
            <span class="settings-label"><span data-i18n="ed.settings.fontWeight"></span>
              <span class="settings-hint" data-i18n="ed.settings.fontWeightHint"></span>
            </span>
            <span class="settings-control">
              <select data-el="font-weight" data-i18n-attr="aria-label:ed.settings.fontWeight"></select>
            </span>
          </div>
          <div class="settings-row">
            <span class="settings-label"><span data-i18n="ed.settings.fontItalic"></span>
              <span class="settings-hint" data-i18n="ed.settings.fontItalicHint"></span>
            </span>
            <span class="settings-control"><input type="checkbox" data-el="font-italic" data-i18n-attr="aria-label:ed.settings.fontItalic"></span>
          </div>
          <div class="settings-row">
            <span class="settings-label" data-i18n="ed.settings.theme"></span>
            <span class="settings-control">
              <span class="settings-seg" data-seg="theme">
                <button type="button" data-val="light">Light</button>
                <button type="button" data-val="dark">Dark</button>
              </span>
            </span>
          </div>
          <div class="settings-row">
            <span class="settings-label"><span data-i18n="ed.settings.lineNo"></span>
              <span class="settings-hint"><code>:set nu</code> / <code>rnu</code> / <code>nonu</code></span>
            </span>
            <span class="settings-control">
              <span class="settings-seg" data-seg="lineNo">
                <button type="button" data-val="absolute" data-i18n="ed.settings.lineNoAbs"></button>
                <button type="button" data-val="relative" data-i18n="ed.settings.lineNoRel"></button>
                <button type="button" data-val="off" data-i18n="ed.settings.lineNoOff"></button>
              </span>
            </span>
          </div>
        </div>
        <div class="settings-section">
          <h3 data-i18n="ed.settings.secEditing"></h3>
          <div class="settings-row">
            <span class="settings-label"><span data-i18n="ed.settings.vim"></span>
              <span class="settings-hint" data-i18n="ed.settings.vimHint"></span>
            </span>
            <span class="settings-control"><input type="checkbox" data-el="vim" data-i18n-attr="aria-label:ed.settings.vim"></span>
          </div>
          <div class="settings-row">
            <span class="settings-label"><span data-i18n="ed.settings.keyLayout"></span>
              <span class="settings-hint" data-i18n-html="ed.settings.keyLayoutHint"></span>
            </span>
            <span class="settings-control">
              <select data-el="key-layout" data-i18n-attr="aria-label:ed.settings.keyLayout">${keyLayoutOptions}</select>
            </span>
          </div>
          <div class="settings-row">
            <span class="settings-label"><span data-i18n="ed.settings.cells"></span>
              <span class="settings-hint" data-i18n-html="ed.settings.cellsHint"></span>
            </span>
            <span class="settings-control"><input type="checkbox" data-el="cells" data-i18n-attr="aria-label:ed.settings.cells"></span>
          </div>
          <div class="settings-row">
            <span class="settings-label"><span data-i18n="ed.settings.tableCol"></span>
              <span class="settings-hint"><code>:tablecol</code> / <code>gtc</code> / <code>Ctrl</code>+<code>Alt</code>+<code>H</code></span>
            </span>
            <span class="settings-control"><input type="checkbox" data-el="table-col" data-i18n-attr="aria-label:ed.settings.tableCol"></span>
          </div>
          <div class="settings-row">
            <span class="settings-label"><span data-i18n="ed.settings.tablePaste"></span>
              <span class="settings-hint" data-i18n-html="ed.settings.tablePasteHint"></span>
            </span>
            <span class="settings-control"><input type="checkbox" data-el="table-paste" data-i18n-attr="aria-label:ed.settings.tablePaste"></span>
          </div>
        </div>
        <div class="settings-section">
          <h3 data-i18n="ed.settings.secIntegration"></h3>
          <div class="settings-row">
            <span class="settings-label"><span data-i18n="ed.settings.live"></span>
              <span class="settings-hint" data-i18n="ed.settings.liveHint"></span>
            </span>
            <span class="settings-control"><input type="checkbox" data-el="live" data-i18n-attr="aria-label:ed.settings.live"></span>
          </div>
          <div class="settings-row">
            <span class="settings-label"><span data-i18n="ed.settings.cursorBlock"></span>
              <span class="settings-hint" data-i18n-html="ed.settings.cursorBlockHint"></span>
            </span>
            <span class="settings-control"><input type="checkbox" data-el="cursor-block" data-i18n-attr="aria-label:ed.settings.cursorBlock"></span>
          </div>
        </div>
      </div>
      <div class="cc-hint" data-i18n-html="ed.settings.hint"></div>
    </div>`;
  document.body.appendChild(settingsModal);

  // Handles for updateSettingsUI(). Declared with `let` and assigned here so
  // updateSettingsUI can no-op safely if a setter fires before this point.
  let settingsCtl = null;
  {
    const q = (sel) => settingsModal.querySelector(sel);
    const segButtons = (name) =>
      Array.from(settingsModal.querySelectorAll(`[data-seg="${name}"] button`));
    settingsCtl = {
      fontValue: q('[data-el="font-value"]'),
      fontMinus: q('[data-act="font-minus"]'),
      fontPlus: q('[data-act="font-plus"]'),
      fontFamily: q('[data-el="font-family"]'),
      fontWeight: q('[data-el="font-weight"]'),
      fontItalic: q('[data-el="font-italic"]'),
      keyLayout: q('[data-el="key-layout"]'),
      vim: q('[data-el="vim"]'),
      cells: q('[data-el="cells"]'),
      tableCol: q('[data-el="table-col"]'),
      tablePaste: q('[data-el="table-paste"]'),
      live: q('[data-el="live"]'),
      cursorBlock: q('[data-el="cursor-block"]'),
      setSeg: (name, val) => {
        segButtons(name).forEach((b) => b.classList.toggle('active', b.dataset.val === val));
      },
    };
    // `quiet` on every call: the modal already shows the value, and a toast would
    // pin the status bar behind the backdrop. It also keeps the setters from
    // stealing focus back into the editor mid-interaction.
    q('[data-act="font-minus"]').addEventListener('click', () => zoomFont(-1, true));
    q('[data-act="font-plus"]').addEventListener('click', () => zoomFont(+1, true));
    q('[data-act="font-reset"]').addEventListener('click', () => resetFont(true));
    settingsCtl.fontFamily.addEventListener('change', (e) => setFontFamily(e.target.value, true));
    settingsCtl.fontWeight.addEventListener('change', (e) => setFontWeight(e.target.value));
    settingsCtl.fontItalic.addEventListener('change', (e) => setFontItalic(e.target.checked));
    segButtons('theme').forEach((b) =>
      b.addEventListener('click', () => setTheme(b.dataset.val)));
    segButtons('lineNo').forEach((b) =>
      b.addEventListener('click', () => setLineNo(b.dataset.val)));
    settingsCtl.vim.addEventListener('change', (e) => setVim(e.target.checked));
    settingsCtl.cells.addEventListener('change', (e) => setCells(e.target.checked));
    settingsCtl.tableCol.addEventListener('change', (e) => setTableCol(e.target.checked));
    settingsCtl.tablePaste.addEventListener('change', (e) => setTablePaste(e.target.checked));
    settingsCtl.keyLayout.addEventListener('change', (e) => setKeyLayout(e.target.value));
    settingsCtl.live.addEventListener('change', (e) => setLive(e.target.checked));
    settingsCtl.cursorBlock.addEventListener('change', (e) => setCursorBlock(e.target.checked));
    segButtons('uiLang').forEach((b) =>
      b.addEventListener('click', () => setUiLangPref(b.dataset.val === 'auto' ? null : b.dataset.val)));
  }
  settingsModal.querySelector('.cc-close').addEventListener('click', () => closeSettings());
  settingsModal.addEventListener('click', (e) => {
    if (e.target === settingsModal) closeSettings();
  });
  // The installed fonts, listed after the presets in the font <select>. Fetched
  // from the host (src/fonts_win.rs) when the modal first opens, never at boot; a
  // failure leaves the presets alone and is retried on the next open.
  // 202 = the host is still reading the font files; ask again, for up to 15 s.
  let systemFonts = null;
  let systemFontsLoading = false;
  async function loadSystemFonts() {
    if (systemFonts || systemFontsLoading) return;
    systemFontsLoading = true;
    try {
      for (let i = 0; i < 100; i++) {
        const r = await fetch('/system-fonts', { cache: 'no-store' });
        if (r.status !== 202) {
          const list = r.ok ? await r.json() : null;
          if (Array.isArray(list) && list.length) systemFonts = list;
          break;
        }
        await new Promise((res) => setTimeout(res, 150));
      }
    } catch (_) {}
    systemFontsLoading = false;
    if (systemFonts) { renderSystemFontOptions(); updateSettingsUI(); }
  }
  // Only the generated nodes are replaced: the preset options carry data-i18n and
  // applyI18n() owns their text. The labels here follow the language too, which is
  // why relabelChrome() calls this again.
  function renderSystemFontOptions() {
    const sel = settingsCtl.fontFamily;
    sel.querySelectorAll('[data-system-font]').forEach((el) => el.remove());
    const groups = groupSystemFonts(systemFonts, getLang());
    for (const [key, items] of [['ed.font.groupMono', groups.mono], ['ed.font.groupOther', groups.other]]) {
      if (!items.length) continue;
      const g = document.createElement('optgroup');
      g.dataset.systemFont = '';
      g.label = t(key);
      for (const it of items) g.appendChild(new Option(it.label, it.value));
      sel.appendChild(g);
    }
  }
  // A selected font that is not in the list (uninstalled, or the list has not
  // arrived) still gets an option, or the control would show blank.
  function ensureCurrentFontOption() {
    const sel = settingsCtl.fontFamily;
    const name = systemFontName(fontFamilyState);
    if (!name || Array.from(sel.options).some((o) => o.value === fontFamilyState)) return;
    const o = new Option(name, fontFamilyState);
    o.dataset.systemFont = '';
    sel.insertBefore(o, sel.querySelector('optgroup'));
  }
  // Rebuilt on every settings refresh: the weights depend on the font, and the
  // default's label on the language. A stored weight the font lacks is still shown.
  function renderFontWeightOptions() {
    const sel = settingsCtl.fontWeight;
    const weights = fontFacesOf(systemFonts, fontFamilyState).weights;
    const cur = Number(fontWeightState);
    if (cur && !weights.includes(cur)) weights.push(cur);
    sel.replaceChildren(new Option(t('ed.settings.fontWeightDefault'), ''),
      ...weights.sort((a, b) => a - b).map((w) => new Option(fontWeightLabel(w), String(w))));
    sel.value = fontWeightState;
    sel.disabled = !cur && weights.length < 2;
  }
  function openSettings() {
    updateSettingsUI();
    loadSystemFonts();
    document.body.classList.add('status-pinned');
    settingsModal.style.display = 'flex';
  }
  function closeSettings() {
    settingsModal.style.display = 'none';
    document.body.classList.remove('status-pinned');
    setTimeout(() => view.focus(), 0);
  }

  // ---------- Unsaved-changes confirm on close (reuses the cc-modal shell) ----
  //
  // The ONLY place that decides what a close does while the buffer is dirty.
  // Rust owns the three close gestures but not the answer: the editor window's
  // X button and the preview window's X both stop in the Rust event loop, call
  // `__confirmClose(quitApp)` below and destroy nothing until the answer comes
  // back as `editor:closeconfirm:<action>:<scope>`. Vim `:q` never reaches Rust
  // at all and opens this modal directly; `:q!` bypasses it.
  //
  // Why the decision lives here and not in a native Rust dialog: the strings
  // belong to the `ed.*` i18n table (CLAUDE.md invariant 14), and `dirty` is
  // owned by this file — Rust's mirror flips true on `editor:change:` and is
  // only corrected on transitions, so it can be spuriously dirty. The re-check
  // in `__confirmClose` is what absorbs that skew.
  const quitModal = document.createElement('div');
  quitModal.className = 'cc-modal';
  quitModal.style.display = 'none';
  quitModal.innerHTML = `
    <div class="cc-panel" role="dialog" aria-modal="true">
      <button class="cc-close" type="button" data-i18n-attr="aria-label:common.close">&times;</button>
      <h2 data-i18n="ed.quit.title"></h2>
      <p class="quit-body"><span class="quit-file"></span></p>
      <p class="quit-body" data-i18n="ed.quit.body"></p>
      <div class="cc-actions">
        <button class="cc-btn quit-cancel" type="button" data-i18n="ed.quit.cancel"></button>
        <button class="cc-btn quit-discard" type="button" data-i18n="ed.quit.discard"></button>
        <button class="cc-btn primary quit-save" type="button" data-i18n="ed.quit.save"></button>
      </div>
      <div class="cc-hint" data-i18n-html="ed.quit.hint"></div>
    </div>`;
  document.body.appendChild(quitModal);
  // 'editor' = close just the editor window, 'app' = quit the whole app. Rust
  // needs it back so the answer lands on the gesture that asked the question.
  let quitScope = 'editor';
  quitModal.querySelector('.cc-close').addEventListener('click', () => answerQuit('cancel'));
  quitModal.addEventListener('click', (e) => { if (e.target === quitModal) answerQuit('cancel'); });
  quitModal.querySelector('.quit-cancel').addEventListener('click', () => answerQuit('cancel'));
  quitModal.querySelector('.quit-discard').addEventListener('click', () => answerQuit('discard'));
  quitModal.querySelector('.quit-save').addEventListener('click', () => answerQuit('save'));
  function openQuitConfirm(scope) {
    quitScope = scope === 'app' ? 'app' : 'editor';
    quitModal.querySelector('.quit-file').textContent =
      currentPath.split(/[\\/]/).pop() || t('ed.status.untitled');
    document.body.classList.add('status-pinned');
    quitModal.style.display = 'flex';
    setTimeout(() => quitModal.querySelector('.quit-save').focus(), 0);
  }
  // Unlike every other modal here, this one can be STACKED: Rust asks whenever
  // the user reaches for a close, which may be while the settings modal is up.
  // So the pin and the focus hand-back are conditional — an unconditional
  // remove() would unpin the status bar out from under the modal still on screen.
  function closeQuitConfirm() {
    quitModal.style.display = 'none';
    if (isModalOpen()) return;
    document.body.classList.remove('status-pinned');
    setTimeout(() => view.focus(), 0);
  }
  // `doSave()` is fire-and-forget, but `editor:save:` and the message below
  // travel the same IPC channel in order and Rust's save arm writes the file
  // synchronously before it returns — the same ordering `:wq` already relies on.
  function answerQuit(action) {
    closeQuitConfirm();
    if (action === 'save') doSave();
    ipcSend('editor:closeconfirm:' + action + ':' + quitScope);
  }

  // Rust asks before tearing the window (or the app) down. Never destroys
  // anything by itself — every exit from here is one `editor:closeconfirm:`.
  window.__confirmClose = (quitApp) => {
    const scope = quitApp ? 'app' : 'editor';
    if (!dirty) {
      // Rust's mirror of `dirty` can be stale-true (see the comment above);
      // correct it first so the close does not trigger a pointless revert.
      ipcSend('editor:dirty:false');
      lastDirtyPushed = false;
      quitScope = scope;
      ipcSend('editor:closeconfirm:discard:' + scope);
      return;
    }
    openQuitConfirm(scope);
  };

  // The cell-mode key gate must stand down while any of these owns the keyboard:
  // openModal() does not move focus, so contentDOM keeps it and the gate would
  // otherwise fire in parallel with the Esc chain below.
  function isModalOpen() {
    return quitModal.style.display === 'flex'
      || settingsModal.style.display === 'flex'
      || cellHelpModal.style.display === 'flex'
      || tableModal.style.display === 'flex'
      || deckModal.style.display === 'flex'
      || slideModal.style.display === 'flex'
      || modal.style.display === 'flex';
  }

  document.addEventListener('keydown', (e) => {
    // Newest modal first (same ordering rule that put slideModal ahead of the
    // char-count modal). This chain is hard-coded, so a new modal must be added.
    // The close confirm is deliberately ahead of everything: it is the only one
    // Rust is blocking on, and Esc there means "cancel the close".
    if (e.key === 'Escape' && quitModal.style.display === 'flex') {
      e.preventDefault();
      answerQuit('cancel');
      return;
    }
    if (e.key === 'Escape' && settingsModal.style.display === 'flex') {
      e.preventDefault();
      closeSettings();
      return;
    }
    if (e.key === 'Escape' && cellHelpModal.style.display === 'flex') {
      e.preventDefault();
      closeCellHelp();
      return;
    }
    if (e.key === 'Escape' && tableModal.style.display === 'flex') {
      e.preventDefault();
      closeTableModal();
      return;
    }
    if (e.key === 'Escape' && deckModal.style.display === 'flex') {
      e.preventDefault();
      closeDeckModal();
      return;
    }
    if (e.key === 'Escape' && slideModal.style.display === 'flex') {
      e.preventDefault();
      closeSlideModal();
      return;
    }
    if (e.key === 'Escape' && modal.style.display === 'flex') {
      e.preventDefault();
      closeModal();
      return;
    }
    // Dismiss Vim ex-command/search result messages (e.g. errors like
    // "E492: Not an editor command: set number") with a keypress instead of
    // requiring a mouse click. Triggered for any non-modifier key so typing
    // continues to clear the prompt naturally; mouse click still works too.
    if (e.ctrlKey || e.altKey || e.metaKey) return;
    let dismissed = false;
    const panels = document.querySelectorAll('.cm-vim-panel, .cm-panel-vim');
    panels.forEach((p) => {
      const input = p.querySelector('input, textarea');
      const isInputActive = input && document.activeElement === input;
      if (isInputActive) return;
      // The notification dialog (child of .cm-vim-panel) holds the proper
      // onclick → close() that also clears cm.state.dialog /
      // cm.state.currentNotificationClose. Just removing the panel DOM leaves
      // those refs stale, so the next Vim action re-renders the message.
      const dialog = p.querySelector('div[class=""], div:not([class])') || p.firstElementChild;
      if (dialog && typeof dialog.onclick === 'function') {
        try { dialog.onclick({ preventDefault() {} }); dismissed = true; return; } catch (_) {}
      }
      try {
        const cm = view.cm;
        if (cm && cm.state && typeof cm.state.currentNotificationClose === 'function') {
          cm.state.currentNotificationClose();
          dismissed = true;
          return;
        }
      } catch (_) {}
      if (p.parentNode) { p.parentNode.removeChild(p); dismissed = true; }
    });
    if (dismissed && e.key === 'Escape') {
      e.preventDefault();
    }
  });
  statusInfo.addEventListener('click', openModal);

  // ---------- Editor state ----------
  let currentPath = '';
  let savedDoc = '';
  let dirty = false;
  let lastDirtyPushed = null; // last dirty value sent over `editor:dirty:` IPC (de-dupes title flips)
  let suppressEcho = false; // ignore the next __loadFile echo from Rust after our save

  // ---------- Persisted UI prefs ----------
  const LS_VIM = 'editor:vim';
  const LS_LN = 'editor:lineNumbers';
  const LS_THEME = 'editor:theme';
  const LS_LIVE = 'editor:livePreview';
  const LS_TABLECOL = 'editor:tableColHighlight';
  const LS_TABLEPASTE = 'editor:tablePaste';
  const LS_CELLS = 'editor:cellMode';
  const LS_FONTSIZE = 'editor:fontSize';
  const LS_FONTFAMILY = 'editor:fontFamily';
  const LS_FONTWEIGHT = 'editor:fontWeight';
  const LS_FONTITALIC = 'editor:fontItalic';
  const LS_KEYLAYOUT = 'editor:keyLayout';
  // ⚠ UNPREFIXED, deliberately — the same break with the `editor:*` convention
  // the shared `uiLang` key makes, and for the same reason. Every key above is
  // read only by this window; this one is WRITTEN here and READ by the preview
  // (assets/index.html, __cursorLineEnabled), which is the same origin in the
  // same WebView2 user-data folder and therefore shares localStorage. Renaming
  // it to `editor:cursorBlock` would silently disconnect the toggle from the
  // thing it toggles.
  const LS_CURSORBLOCK = 'cursorBlock';
  function readPref(key, valid, fallback) {
    try {
      const v = localStorage.getItem(key);
      if (v && valid.indexOf(v) >= 0) return v;
    } catch (_) {}
    return fallback;
  }
  // readPref validates against an enum, which cannot express a font size. This is
  // the only numeric pref in the file; clampFontSize absorbs every junk form
  // (missing, '', 'abc', out of range), including a hand-edited localStorage.
  function readFontSizePref() {
    try {
      const v = localStorage.getItem(LS_FONTSIZE);
      if (v != null && v !== '') return clampFontSize(v);
    } catch (_) {}
    return FONT_SIZE_DEFAULT;
  }
  // Likewise not an enum: besides the preset keys it may be `system:<family>`.
  function readFontFamilyPref() {
    try {
      const v = localStorage.getItem(LS_FONTFAMILY);
      if (isFontKey(v)) return v;
    } catch (_) {}
    return FONT_FAMILY_DEFAULT;
  }
  // '' = the font's regular; otherwise a CSS weight.
  function readFontWeightPref() {
    try { return fontWeightValue(localStorage.getItem(LS_FONTWEIGHT)); } catch (_) {}
    return '';
  }
  let vimState = readPref(LS_VIM, ['on', 'off'], 'off') === 'on';
  let lineNoState = readPref(LS_LN, ['absolute', 'relative', 'off'], 'absolute');
  let themeState = readPref(LS_THEME, ['light', 'dark'], 'light');
  let liveState = readPref(LS_LIVE, ['on', 'off'], 'on') === 'on';
  // Default OFF: it tints the reader's document, so an existing install must
  // look exactly as it did until someone asks for it.
  let cursorBlockState = readPref(LS_CURSORBLOCK, ['on', 'off'], 'off') === 'on';
  let tableColState = readPref(LS_TABLECOL, ['on', 'off'], 'on') === 'on';
  // No status-bar button, deliberately: the bar already carries seven controls,
  // and this behaviour is right almost always. The per-paste escape hatch is
  // Mod-Shift-V (plus a single Ctrl+Z); this pref is the permanent opt-out for
  // the rare user who wants it gone, reachable via `:set notablepaste`.
  let tablePasteState = readPref(LS_TABLEPASTE, ['on', 'off'], 'on') === 'on';
  let cellState = readPref(LS_CELLS, ['on', 'off'], 'off') === 'on';
  let fontSizeState = readFontSizePref();
  let fontFamilyState = readFontFamilyPref();
  let fontWeightState = readFontWeightPref();
  let fontItalicState = readPref(LS_FONTITALIC, ['on', 'off'], 'off') === 'on';
  let keyLayoutState = readPref(LS_KEYLAYOUT, keyLayoutKeys(), DEFAULT_KEY_LAYOUT);

  const vimComp = new Compartment();
  const lineNoComp = new Compartment();
  const themeComp = new Compartment();
  // A Compartment is required, not optional: the highlight's ViewPlugin only
  // recomputes on doc / selection / syntax-tree change, so gating it behind a
  // plain flag would leave stale decorations on screen until the next edit.
  // Reconfiguring to [] destroys the plugin and drops its marks in the same
  // transaction.
  const tableColComp = new Compartment();
  // Cell mode's ON/OFF axis. A Compartment (not a flag) so OFF means literally
  // zero extensions — no decorations, no gutter, and crucially the Prec.highest
  // pre-Vim key gate is not even registered, so a user who never turns cell mode
  // on cannot be affected by it. The Edit/Command axis inside is a StateField and
  // its *look* is a body class; see the header comment in cells.js.
  const cellComp = new Compartment();

  // Apply chrome theme class on initial paint (before any toggle click).
  document.body.classList.toggle('theme-dark', themeState === 'dark');
  document.body.classList.toggle('cell-mode', cellState);
  document.body.classList.toggle('cellmode-edit', cellState);
  // Typography is CSS variables rather than a Compartment: it holds no state and
  // renders no decorations, so there is nothing to go stale — the same rule
  // setTablePaste follows below. Applied here, before `new EditorView`, so a
  // persisted size never flashes at 15px first.
  applyFontVars();

  function applyFontVars() {
    const root = document.documentElement;
    root.style.setProperty('--editor-font-size', fontSizeState + 'px');
    root.style.setProperty('--editor-font-family', fontStackOf(fontFamilyState));
    root.style.setProperty('--editor-font-weight', fontWeightState || 'normal');
    root.style.setProperty('--editor-font-style', fontItalicState ? 'italic' : 'normal');
  }

  // Setters hand focus back to the editor so a status-bar click doesn't leave the
  // caret stranded. That is wrong while the settings modal owns the screen: it
  // would pull focus out from under the control the user just clicked and send
  // their next keystroke into the editor behind the backdrop. Every setter that
  // the modal can invoke routes its focus restore through here.
  function refocusEditor() {
    if (settingsModal.style.display === 'flex') return;
    setTimeout(() => view.focus(), 0);
  }

  function lineNumberExt(mode) {
    if (mode === 'off') return [];
    if (mode === 'relative') {
      return lineNumbers({
        formatNumber: (lineNo, st) => {
          const cur = st.doc.lineAt(st.selection.main.head).number;
          return lineNo === cur ? String(lineNo) : String(Math.abs(lineNo - cur));
        },
      });
    }
    return lineNumbers();
  }

  // Reflect current state into the settings modal's controls. Every setter calls
  // this, so a preference changed from anywhere — a Vim `:set`, a `gtc` mapping,
  // a Ctrl+= keypress — shows up correctly the next time the modal is opened.
  // Cheap enough to run unconditionally: the modal is a handful of nodes, and
  // guarding on "is it open" would leave the DOM stale for openSettings() to fix
  // anyway.
  function updateSettingsUI() {
    if (!settingsCtl) return;   // called before the modal is built
    settingsCtl.fontValue.textContent = fontSizeState + 'px';
    settingsCtl.fontMinus.disabled = fontSizeState <= FONT_SIZE_MIN;
    settingsCtl.fontPlus.disabled = fontSizeState >= FONT_SIZE_MAX;
    ensureCurrentFontOption();
    settingsCtl.fontFamily.value = fontFamilyState;
    renderFontWeightOptions();
    settingsCtl.fontItalic.checked = fontItalicState;
    settingsCtl.keyLayout.value = keyLayoutState;
    settingsCtl.setSeg('theme', themeState);
    settingsCtl.setSeg('lineNo', lineNoState);
    settingsCtl.vim.checked = vimState;
    settingsCtl.cells.checked = cellState;
    settingsCtl.tableCol.checked = tableColState;
    settingsCtl.tablePaste.checked = tablePasteState;
    settingsCtl.live.checked = liveState;
    settingsCtl.cursorBlock.checked = cursorBlockState;
    settingsCtl.setSeg('uiLang', readLangPref() || 'auto');
  }
  function setVim(on) {
    vimState = !!on;
    try { localStorage.setItem(LS_VIM, vimState ? 'on' : 'off'); } catch (_) {}
    view.dispatch({ effects: vimComp.reconfigure(vimState ? vim() : []) });
    if (!vimState) {
      window.__vimMode = '';
      __vimSubAttached = null; // CM5 adapter is gone; force re-attach next time on.
    } else {
      // Defer until after the reconfigure flushes; getCM needs the adapter.
      setTimeout(attachVimModeListener, 0);
    }
    updateSettingsUI();
    updateStatus();
    refocusEditor();
  }
  function setLineNo(mode) {
    if (['absolute', 'relative', 'off'].indexOf(mode) < 0) return;
    lineNoState = mode;
    try { localStorage.setItem(LS_LN, mode); } catch (_) {}
    view.dispatch({ effects: lineNoComp.reconfigure(lineNumberExt(mode)) });
    updateSettingsUI();
  }
  function cycleLineNo() {
    setLineNo({ absolute: 'relative', relative: 'off', off: 'absolute' }[lineNoState]);
  }
  function setTheme(next) {
    if (next !== 'light' && next !== 'dark') return;
    themeState = next;
    try { localStorage.setItem(LS_THEME, themeState); } catch (_) {}
    view.dispatch({ effects: themeComp.reconfigure(themeState === 'dark' ? oneDark : []) });
    document.body.classList.toggle('theme-dark', themeState === 'dark');
    updateSettingsUI();
    refocusEditor();
  }
  function setLive(on) {
    liveState = !!on;
    try { localStorage.setItem(LS_LIVE, liveState ? 'on' : 'off'); } catch (_) {}
    if (liveState) {
      // Flush the current buffer to the preview immediately so re-enabling
      // doesn't leave a stale render until the next edit.
      pushLiveNow();
    } else if (liveTimer) {
      clearTimeout(liveTimer);
      liveTimer = 0;
    }
    updateSettingsUI();
    refocusEditor();
  }
  // Cursor-block highlight in the PREVIEW. The only setter here with no effect
  // step: the localStorage write IS the effect. The preview is the same origin
  // in the same user-data folder, so it sees the write as a `storage` event and
  // re-applies itself (assets/index.html, __applyCursorLineHighlight) — no IPC,
  // no Rust, nothing to reconfigure on this side.
  function setCursorBlock(on) {
    cursorBlockState = !!on;
    try { localStorage.setItem(LS_CURSORBLOCK, cursorBlockState ? 'on' : 'off'); } catch (_) {}
    // Same modal-aware hint as setTablePaste: `:set nocursorblock` needs
    // feedback, but inside the modal the checkbox is the feedback and the hint
    // would render behind the backdrop.
    if (settingsModal.style.display !== 'flex') {
      showHint(t('ed.hint.cursorBlock', { state: t(cursorBlockState ? 'common.on' : 'common.off') }));
    }
    updateSettingsUI();
    refocusEditor();
  }
  function setTableCol(on) {
    tableColState = !!on;
    try { localStorage.setItem(LS_TABLECOL, tableColState ? 'on' : 'off'); } catch (_) {}
    view.dispatch({
      effects: tableColComp.reconfigure(tableColState ? tableColumnHighlight() : []),
    });
    updateSettingsUI();
    refocusEditor();
  }
  // No reconfigure: tablePaste() reads this through an isEnabled closure. It
  // holds no state and renders nothing, so unlike the column highlight above
  // there are no stale decorations to drop.
  function setTablePaste(on) {
    tablePasteState = !!on;
    try { localStorage.setItem(LS_TABLEPASTE, tablePasteState ? 'on' : 'off'); } catch (_) {}
    // `:set notablepaste` has no other feedback, but inside the modal the
    // checkbox is the feedback and the hint would render behind the backdrop.
    if (settingsModal.style.display !== 'flex') {
      showHint(t('ed.hint.tablePaste', { state: t(tablePasteState ? 'common.on' : 'common.off') }));
    }
    refocusEditor();
  }
  // UI language. Shared with the preview window through the unprefixed `uiLang`
  // localStorage key (same origin, same user-data folder), so this setter also
  // changes the preview's language and vice versa — see i18n.js's initLang().
  // No Compartment: applyI18n only rewrites text and attributes, never
  // structure, so every cached settingsCtl reference stays valid.
  function setUiLangPref(pref) {
    setLang(pref, true);
    relabelChrome();
    updateSettingsUI();
    if (settingsModal.style.display !== 'flex') {
      showHint(t('ed.hint.lang', { lang: t('common.lang.' + (readLangPref() || 'auto')) }));
    }
    refocusEditor();
  }

  // Re-translate every piece of chrome. The editor assigns each modal's and the
  // status bar's innerHTML ONCE at boot, so without this a language change would
  // leave all of it stale.
  function relabelChrome() {
    applyI18n(document);
    renderSystemFontOptions();
    renderFontWeightOptions();
    updateMarpButtons();
    updateStatus();
  }

  // Keyboard-layout translation for Vim command mode. No Compartment and no
  // reconfigure: this drives Vim's global `langmap`, which lives on the Vim
  // singleton and renders nothing, so there is no state to go stale — the same
  // reasoning as setTablePaste above. Independent of vimComp, so it is also
  // correct to set while Vim mode is OFF.
  function setKeyLayout(name) {
    if (keyLayoutKeys().indexOf(name) < 0) return;
    keyLayoutState = name;
    try { localStorage.setItem(LS_KEYLAYOUT, keyLayoutState); } catch (_) {}
    try { applyKeyLayout(Vim, keyLayoutState); } catch (_) {}
    updateSettingsUI();
    if (settingsModal.style.display !== 'flex') {
      showHint(t('ed.hint.keyLayout', { name: t(KEY_LAYOUTS[keyLayoutState].labelKey) }));
    }
    refocusEditor();
  }
  // Typography. No reconfigure for the same reason as setTablePaste above — but
  // unlike it, a size change invalidates CodeMirror's cached character width and
  // line height, so requestMeasure() is mandatory: EditorView.lineWrapping is on,
  // and without a re-measure the wrap points and the caret drift away from the
  // rendered glyphs. `quiet` suppresses the toast when the settings modal is the
  // caller (the value is already visible there) and keeps focus in the modal.
  function setFontSize(px, quiet) {
    const next = clampFontSize(px);
    const changed = next !== fontSizeState;
    fontSizeState = next;
    try { localStorage.setItem(LS_FONTSIZE, String(fontSizeState)); } catch (_) {}
    applyFontVars();
    if (view) view.requestMeasure();
    updateSettingsUI();
    if (!quiet) {
      // At a clamp boundary say so, otherwise a repeated keypress looks broken.
      showHint(t(changed ? 'ed.hint.fontSize' : 'ed.hint.fontSizeLimit', { size: fontSizeState }));
      setTimeout(() => view.focus(), 0);
    }
  }
  function zoomFont(delta, quiet) {
    setFontSize(stepFontSize(fontSizeState, delta), quiet);
  }
  function resetFont(quiet) {
    setFontSize(FONT_SIZE_DEFAULT, quiet);
  }
  function setFontFamily(key, quiet) {
    if (!isFontKey(key)) return;
    fontFamilyState = key;
    try { localStorage.setItem(LS_FONTFAMILY, fontFamilyState); } catch (_) {}
    // A weight the new font has no face for is dropped, or CSS matching would show
    // a neighbour under the old label.
    const has = fontFacesOf(systemFonts, key).weights;
    if (fontWeightState && has.length && !has.includes(Number(fontWeightState))) {
      fontWeightState = '';
      try { localStorage.removeItem(LS_FONTWEIGHT); } catch (_) {}
    }
    applyFontVars();
    // A different family means a different advance width, so re-measure too.
    if (view) view.requestMeasure();
    updateSettingsUI();
    if (!quiet) setTimeout(() => view.focus(), 0);
  }
  // Settings-modal only, hence no `quiet`: focus must stay on the control.
  function setFontWeight(weight) {
    fontWeightState = fontWeightValue(weight);
    try {
      if (fontWeightState) localStorage.setItem(LS_FONTWEIGHT, fontWeightState);
      else localStorage.removeItem(LS_FONTWEIGHT);
    } catch (_) {}
    applyFontVars();
    if (view) view.requestMeasure();
    updateSettingsUI();
  }
  function setFontItalic(on) {
    fontItalicState = !!on;
    try { localStorage.setItem(LS_FONTITALIC, fontItalicState ? 'on' : 'off'); } catch (_) {}
    applyFontVars();
    if (view) view.requestMeasure();
    updateSettingsUI();
  }
  // Cell mode's callback bundle: cells.js stays free of chrome (modals, body
  // classes, IPC), exactly like marpSlides.js / mdTable.js.
  function cellCallbacks() {
    return {
      isModalOpen,
      isMarp: () => isMarpDoc,
      onSave: () => doSave(),
      onCycleLineNo: () => cycleLineNo(),
      onHelp: () => openCellHelp(),
      onClassPicker: () => openSlideModal(),
      onHint: (msg) => showHint(msg),
      onEnterCommand: () => {
        // Mirror the Vim-NORMAL behaviour so `i` starts in half-width.
        try { ipcSend('editor:ime:off'); } catch (_) {}
      },
      onEnterInsert: (v) => {
        // With Vim on, `i` should also mean INSERT there, so the two agree.
        try { if (vimState) Vim.handleKey(getCM(v), 'i', 'user'); } catch (_) {}
      },
      onModeChange: (mode) => {
        document.body.classList.toggle('cellmode-command', mode === 'command');
        document.body.classList.toggle('cellmode-edit', mode !== 'command');
        updateStatus();
      },
      onRun: (v, mode) => runCell(mode),
    };
  }
  function setCells(on) {
    cellState = !!on;
    try { localStorage.setItem(LS_CELLS, cellState ? 'on' : 'off'); } catch (_) {}
    view.dispatch({
      effects: cellComp.reconfigure(cellState ? cellMode(cellCallbacks()) : []),
    });
    document.body.classList.toggle('cell-mode', cellState);
    // Leaving cell mode must not strand the Command-mode look.
    document.body.classList.toggle('cellmode-command', false);
    document.body.classList.toggle('cellmode-edit', cellState);
    updateSettingsUI();
    updateStatus();
    refocusEditor();
  }

  btnSettings.addEventListener('click', () => openSettings());
  btnTable.addEventListener('click', () => openTableModal());
  btnSlideAdd.addEventListener('click', () => openSlideModal());
  btnMarpDeck.addEventListener('click', () => openDeckModal());
  btnSlideCopy.addEventListener('click', () => copySlide(view));
  btnSlideCut.addEventListener('click', () => cutSlide(view));

  // Show the Marp slide buttons only for Marp documents.
  let isMarpDoc = false;
  function updateMarpButtons() {
    let marp = false;
    try { marp = isMarpDocument(view.state.doc.toString()); } catch (_) {}
    isMarpDoc = marp;
    const disp = marp ? '' : 'none';
    btnSlideAdd.style.display = disp;
    btnSlideCopy.style.display = disp;
    btnSlideCut.style.display = disp;
    btnMarpDeck.style.display = marp ? 'none' : '';
  }

  function updateTitle() {
    const base = currentPath.split(/[\\/]/).pop() || 'Untitled';
    document.title = `${dirty ? '• ' : ''}${base} — Editor`;
    statusFile.textContent = (dirty ? '• ' : '') + base;
    // Push dirty flips to the Rust host so the OS window title (chrome / taskbar)
    // can show the unsaved marker too — the auto-hiding status bar isn't enough.
    if (dirty !== lastDirtyPushed) {
      lastDirtyPushed = dirty;
      try { ipcSend('editor:dirty:' + (dirty ? 'true' : 'false')); } catch (_) {}
    }
  }
  // Transient one-line message in the status bar (pinned so it is actually seen).
  // Used for cell-mode keys that are deliberately inert in the current document.
  let hintMsg = '';
  let hintTimer = 0;
  function showHint(msg) {
    hintMsg = msg || '';
    document.body.classList.add('status-pinned');
    if (hintTimer) clearTimeout(hintTimer);
    hintTimer = setTimeout(() => {
      hintTimer = 0;
      hintMsg = '';
      if (!isModalOpen()) document.body.classList.remove('status-pinned');
      updateStatus();
    }, 1800);
    updateStatus();
  }

  function updateStatus() {
    if (!view) return;
    const sel = view.state.selection.main;
    const line = view.state.doc.lineAt(sel.head);
    const col = sel.head - line.from + 1;
    const total = view.state.doc.length;
    const mode = (window.__vimMode || '').toUpperCase();
    const modeStr = mode ? ` · ${mode}` : '';
    let cellStr = '';
    if (cellState) {
      const cs = cellModeOf(view.state);
      const n = cellIndexAt(view.state, sel.head) + 1;
      cellStr = ` · CELL ${n}${cs.mode === 'command' ? ' CMD' : ''}${cs.pending ? ' ' + cs.pending : ''}`;
    }
    const hintStr = hintMsg ? ` · ${hintMsg}` : '';
    statusInfo.textContent =
      `Ln ${line.number}, Col ${col} · ${total} chars${modeStr}${cellStr}${hintStr}`;
  }

  // Save command
  function doSave() {
    const content = view.state.doc.toString();
    if (liveTimer) { clearTimeout(liveTimer); liveTimer = 0; }
    ipcSend('editor:save:' + JSON.stringify({ path: currentPath, content }));
    savedDoc = content;
    lastPushedDoc = content; // Rust re-renders the preview from this save
    dirty = false;
    updateTitle();
  }

  // Debounced live-content push to the preview (no disk write).
  let liveTimer = 0;
  let marpTimer = 0; // debounces Marp-button visibility re-checks on edit
  // Last document text the preview was given. Lets cell-mode "run" ask for a
  // scroll-only sync when nothing changed — see runCell().
  let lastPushedDoc = null;
  function pushLiveNow(lineOverride) {
    if (!currentPath || suppressEcho) return;
    const content = view.state.doc.toString();
    const head = view.state.selection.main.head;
    const line = lineOverride == null ? view.state.doc.lineAt(head).number : lineOverride;
    lastPushedDoc = content;
    ipcSend('editor:change:' + JSON.stringify({ path: currentPath, content, line }));
  }
  function schedulePushLive() {
    if (!liveState) return;
    if (liveTimer) clearTimeout(liveTimer);
    liveTimer = setTimeout(() => {
      liveTimer = 0;
      pushLiveNow();
    }, 150);
  }

  // ---------- cell "run" = sync the preview to a cell ----------
  //
  // No new Rust IPC: `editor:change:` already re-renders AND scrolls in one
  // concatenated script (CustomEvent::EditorLiveContent), and `editor:cursor:`
  // scrolls alone (EditorCursorMoved).
  //
  // Two deliberate choices:
  //  - cancel the 150ms live debounce, or it fires straight after with the
  //    CURSOR's line instead of the cell's and undoes the scroll (doSave() sets
  //    the same precedent);
  //  - when the document is unchanged, send `editor:cursor:` instead of
  //    `editor:change:`. That skips a full re-render, but more importantly avoids
  //    a real side effect: the `editor:change:` handler calls mark_dirty(), and
  //    the JS side only pushes `editor:dirty:` on TRANSITIONS, so a spurious
  //    mark_dirty() is never corrected and close_take_dirty_path() would reload an
  //    unedited file from disk when the editor closes.
  //
  // Note pushLiveNow() has no `liveState` gate (only schedulePushLive does), so
  // running works with Live: OFF — that combination is a fully manual,
  // run-driven preview, the closest this app gets to real Jupyter semantics.
  function flushRun(line) {
    if (liveTimer) { clearTimeout(liveTimer); liveTimer = 0; }
    if (view.state.doc.toString() === lastPushedDoc) {
      ipcSend('editor:cursor:' + line);
    } else {
      pushLiveNow(line);
    }
  }
  function runCell(mode) {
    const st0 = view.state;
    const cells0 = cellList(st0);
    const idx0 = cellIndexAt(st0, st0.selection.main.head, cells0);

    if (mode === 'insert') {
      // Insert FIRST, then flush, so the preview renders the document that
      // contains the new cell and can actually scroll to it.
      insertCellBelow(view);
      view.dispatch({ effects: setCellMode.of('edit') });
      const st1 = view.state;
      flushRun(cellRunLine(st1, cellAt(st1, st1.selection.main.head)));
      return;
    }
    if (mode === 'next') {
      selectNextCell(view);
      view.dispatch({ effects: setCellMode.of('command') });
      const st1 = view.state;
      flushRun(cellRunLine(st1, cellAt(st1, st1.selection.main.head)));
      return;
    }
    // 'stay'
    view.dispatch({ effects: setCellMode.of('command') });
    flushRun(cellRunLine(st0, cells0[idx0]));
  }
  // `:table` / `:tbl` argument forms:
  //   (none)          -> open the modal
  //   3 4             -> 3 rows x 4 cols
  //   3x4             -> same (also X / * / ,)
  //   4               -> 4x4 (square — unambiguous to explain)
  //   ... center|c|l|r -> alignment as the last argument
  // The two size forms consume a different number of arguments, so the alignment
  // argument's index differs — parse explicitly rather than joining, which is what
  // made `:table 3 4` silently mean 3x3.
  // Unparseable args open the modal instead of erroring, so no Vim error-message
  // plumbing is needed (no existing handler reports errors either).
  const TBL_NUM = /^\d+$/;
  const TBL_PAIR = /^(\d+)[x×*,](\d+)$/i;
  function parseAlignArg(a) {
    const s = String(a || '').trim().toLowerCase();
    if (!s) return null;
    return TABLE_ALIGNS.find((x) => x === s || x[0] === s) || null;
  }
  function runTableEx(_cm, params) {
    const args = ((params && params.args) || []).map((a) => String(a).trim()).filter(Boolean);
    const pair = TBL_PAIR.exec(args[0] || '');
    if (pair) {
      insertTable(view, +pair[1], +pair[2], { align: parseAlignArg(args[1]) });
    } else if (TBL_NUM.test(args[0] || '') && TBL_NUM.test(args[1] || '')) {
      insertTable(view, +args[0], +args[1], { align: parseAlignArg(args[2]) });
    } else if (TBL_NUM.test(args[0] || '')) {
      insertTable(view, +args[0], +args[0], { align: parseAlignArg(args[1]) });
    } else {
      openTableModal();
    }
  }

  // Hook Vim :w / :wq to save.
  try {
    Vim.defineEx('write', 'w', doSave);
    Vim.defineEx('wq', undefined, () => { doSave(); ipcSend('editor:close:'); });
    // `:q` asks when the buffer is dirty; `:q!` keeps the old unconditional
    // discard. The bang is not part of the command name — parseInput_ matches
    // the name with /^\w+/ and parseCommandArgs_ drops the rest into argString,
    // so `:q!` arrives here as argString === '!'.
    Vim.defineEx('quit', 'q', (_cm, params) => {
      const bang = String((params && params.argString) || '').trim().startsWith('!');
      if (bang || !dirty) { ipcSend('editor:close:'); return; }
      openQuitConfirm('editor');
    });
    Vim.defineEx('set', undefined, (_cm, params) => {
      const arg = (params && params.args && params.args[0]) || '';
      switch (arg) {
        case 'number': case 'nu':              setLineNo('absolute'); break;
        case 'nonumber': case 'nonu':          setLineNo('off');      break;
        case 'relativenumber': case 'rnu':     setLineNo('relative'); break;
        case 'norelativenumber': case 'nornu': setLineNo('absolute'); break;
        case 'tablecolumn': case 'tcol':       setTableCol(true);     break;
        case 'notablecolumn': case 'notcol':   setTableCol(false);    break;
        case 'tablepaste': case 'tpaste':      setTablePaste(true);   break;
        case 'notablepaste': case 'notpaste':  setTablePaste(false);  break;
        case 'cellmode': case 'cells':         setCells(true);        break;
        case 'nocellmode': case 'nocells':     setCells(false);       break;
        case 'dvorak':                         setKeyLayout('dvorak'); break;
        case 'nodvorak':                       setKeyLayout('qwerty'); break;
        // ⚠ NOT `cursorline`. That name is already taken by meaning: this
        // editor runs @codemirror/view's highlightActiveLine(), so a Vim user
        // typing `:set nocursorline` means "stop highlighting MY current line",
        // not "stop tinting the preview". Named for what it does, like every
        // other option in this switch.
        case 'cursorblock': case 'cblock':     setCursorBlock(true);   break;
        case 'nocursorblock': case 'nocblock': setCursorBlock(false);  break;
        default: break;
      }
    });
    // Marp slide helpers (ex-commands — guaranteed no conflict with normal keys).
    Vim.defineEx('slide',     undefined, () => openSlideModal());
    Vim.defineEx('marp',      undefined, () => openDeckModal());
    Vim.defineEx('slideyank', undefined, () => copySlide(view));
    Vim.defineEx('slidecut',  undefined, () => cutSlide(view));
    // Table helpers. No 1-letter shortName (`:t` is real Vim's :copy). The
    // package matches ex-commands with
    //   name.indexOf(input) === 0 && input.indexOf(shortName) === 0
    // so `:tab` does not reach `table` and `:table` is not ambiguous with
    // `tablecol`.
    Vim.defineEx('table',    undefined, runTableEx);
    Vim.defineEx('tbl',      undefined, runTableEx);
    Vim.defineEx('tablecol', undefined, (_cm, params) => {
      const a = ((params && params.args && params.args[0]) || '').toLowerCase();
      setTableCol(a === 'on' ? true : a === 'off' ? false : !tableColState);
    });
    // Cell mode. ONE name only: registering both `cell` and `cellmode` would make
    // `:cell` ambiguous under the prefix rule above. With one, `:cell` / `:cellm` /
    // `:cellmode` all resolve to it.
    Vim.defineEx('cellmode', undefined, (_cm, params) => {
      const a = ((params && params.args && params.args[0]) || '').toLowerCase();
      setCells(a === 'on' ? true : a === 'off' ? false : !cellState);
    });
    // Font size: `:fontsize 17` / `:fontsize +2` / `:fontsize -2` / `:fontsize`
    // (reset). No existing ex-command starts with `f`, so `:font` resolves here
    // unambiguously under the package's prefix rule documented above.
    Vim.defineEx('fontsize', undefined, (_cm, params) => {
      const arg = (params && params.args && params.args[0]) || '';
      const next = parseFontSizeArg(arg, fontSizeState);
      if (next == null) {
        showHint(t('ed.hint.badFontSize', { arg: arg }));
        return;
      }
      setFontSize(next);
    });
    // Keyboard layout for Vim command mode: `:keylayout dvorak` / `:keylayout
    // qwerty`, or no argument to report the current one. No other ex-command
    // starts with `k`, so `:key` resolves here under the prefix rule above.
    Vim.defineEx('keylayout', undefined, (_cm, params) => {
      const arg = ((params && params.args && params.args[0]) || '').toLowerCase();
      if (!arg) {
        showHint(t('ed.hint.keyLayout', { name: t(KEY_LAYOUTS[keyLayoutState].labelKey) }));
        return;
      }
      if (keyLayoutKeys().indexOf(arg) < 0) {
        showHint(t('ed.hint.badKeyLayout', { arg: arg }));
        return;
      }
      setKeyLayout(arg);
    });
    // Opens the settings modal. Deliberately NOT named `settings` / `set…`:
    // the package resolves with name.indexOf(input) === 0, so any name starting
    // with "set" would make `:set` itself ambiguous and break every option above.
    Vim.defineEx('pref', undefined, () => openSettings());
  } catch (_) {}

  // Heading navigation + section folding (NORMAL mode).
  try {
    Vim.defineAction('mdNextHeading',       (cm) => moveToHeading(cm.cm6, +1));
    Vim.defineAction('mdPrevHeading',       (cm) => moveToHeading(cm.cm6, -1));
    Vim.defineAction('mdToggleSectionFold', (cm) => toggleSectionFold(cm.cm6));
    Vim.defineAction('mdToggleAllFolds',    (cm) => toggleAllHeadingFolds(cm.cm6));
    Vim.mapCommand(']]', 'action', 'mdNextHeading',       {}, { context: 'normal' });
    Vim.mapCommand('[[', 'action', 'mdPrevHeading',       {}, { context: 'normal' });
    Vim.mapCommand('za', 'action', 'mdToggleSectionFold', {}, { context: 'normal' });
    Vim.mapCommand('zA', 'action', 'mdToggleAllFolds',    {}, { context: 'normal' });
  } catch (_) {}

  // Marp slide helpers — NORMAL-mode `gs` leader (gsi insert / gsy yank / gsd
  // cut). `gs*` is unused by @replit/codemirror-vim's default keymap and by our
  // own `]] [[ za zA`, and is not bracket-prefixed so it can't collide with the
  // `]<char>` / `[<char>` catch-all motions.
  try {
    Vim.defineAction('marpSlideInsert', () => openSlideModal());
    Vim.defineAction('marpSlideYank',   (cm) => copySlide(cm.cm6));
    Vim.defineAction('marpSlideCut',    (cm) => cutSlide(cm.cm6));
    Vim.mapCommand('gsi', 'action', 'marpSlideInsert', {}, { context: 'normal' });
    Vim.mapCommand('gsy', 'action', 'marpSlideYank',   {}, { context: 'normal' });
    Vim.mapCommand('gsd', 'action', 'marpSlideCut',    {}, { context: 'normal' });
  } catch (_) {}

  // Table helpers — NORMAL-mode `gt` leader (gti insert / gtc column highlight).
  // Same rationale as `gs*` above: `gt*` is unused by @replit/codemirror-vim's
  // default keymap — real Vim's gt/gT tab-switching is not bound here — and is not
  // bracket-prefixed. No digit after `gt`, which would fight Vim's count parsing.
  // `C` remains unbound throughout: it is Vim's change-to-EOL operator.
  try {
    Vim.defineAction('mdTableInsert',    () => openTableModal());
    Vim.defineAction('mdTableColToggle', () => setTableCol(!tableColState));
    Vim.mapCommand('gti', 'action', 'mdTableInsert',    {}, { context: 'normal' });
    Vim.mapCommand('gtc', 'action', 'mdTableColToggle', {}, { context: 'normal' });
  } catch (_) {}

  // Cell mode — NORMAL-mode `gm` leader, the slot previously reserved here for a
  // future feature. Only `gmc` is taken; once cell mode is on, its own key gate
  // (which runs BEFORE Vim) owns the single-letter commands, so no further Vim
  // mappings are needed.
  try {
    Vim.defineAction('mdCellModeToggle', () => setCells(!cellState));
    Vim.mapCommand('gmc', 'action', 'mdCellModeToggle', {}, { context: 'normal' });
  } catch (_) {}

  // Japanese-aware w/b/e/W/B/E (and dw/cw/yw/daw/...) — segment by
  // hiragana / katakana / han / ASCII-word / punctuation class boundaries.
  try { installJpWordMotion(Vim); } catch (_) {}
  // Cell-scoped `gg` / `G` (and with them dG / dgg / yG / vG). Registered
  // unconditionally for the same reason as applyKeyLayout below: `Vim` is a
  // module singleton independent of vimComp. The override is inert unless
  // cellsField is present, i.e. unless cell mode is on.
  try { installCellMotions(Vim); } catch (_) {}
  // Vim is a module-level singleton independent of the vimComp Compartment, so
  // the layout is applied unconditionally at boot — including while Vim mode is
  // OFF, so turning it on later already has the right langmap.
  try { applyKeyLayout(Vim, keyLayoutState); } catch (_) {}

  // OS-clipboard-backed yank/paste (unnamedplus): plain y/d/c/x mirror to the
  // OS clipboard, and `p`/`P` paste it (synced in on window focus). Routed
  // through Rust IPC since navigator.clipboard is unavailable on app://.
  try { installClipboardSync({ Vim, ipcSend }); } catch (_) {}

  const saveKey = {
    key: 'Mod-s',
    preventDefault: true,
    run: () => { doSave(); return true; },
  };

  // (Char-count is opened via the status bar — no keybinding to avoid
  // conflicting with Vim's `c` change operator.)

  // Track Vim mode changes (for the status bar).
  let lastGutterCursorLine = -1;
  // Auto-open the completion popup when the caret lands on a *blank* YAML
  // front-matter field, so options (marp / theme / paginate / …) are presented
  // without the user having to type or know them. Guarded to fire only on an
  // actual cursor move or edit (not on e.g. an Escape that closed the popup at
  // the same position) so pressing Esc doesn't immediately reopen it.
  let fmLastAutoPos = -1;
  const modeListener = EditorView.updateListener.of((u) => {
    if (u.docChanged) {
      const cur = u.state.doc.toString();
      const isDirty = cur !== savedDoc;
      if (isDirty !== dirty) { dirty = isDirty; updateTitle(); }
      schedulePushLive();
      if (marpTimer) clearTimeout(marpTimer);
      marpTimer = setTimeout(() => { marpTimer = 0; updateMarpButtons(); }, 300);
    }
    if (u.selectionSet || u.docChanged) {
      updateStatus();
      // Notify preview of cursor line.
      if (!u.docChanged) {
        const head = u.state.selection.main.head;
        const line = u.state.doc.lineAt(head).number;
        ipcSend('editor:cursor:' + line);
      }
      // Front-matter blank-field auto-suggest. Suppressed in cell Command mode:
      // j/k can land on the front-matter pseudo-cell, and the popup that would
      // open there cannot be interacted with (the gate holds the keyboard).
      const sel = u.state.selection.main;
      const inCellCommand = cellModeOf(u.state).mode === 'command';
      if (sel.empty && !inCellCommand && (u.docChanged || sel.head !== fmLastAutoPos)) {
        fmLastAutoPos = sel.head;
        if (!completionStatus(u.state) && frontMatterBlankFieldAt(u.state, sel.head)) {
          setTimeout(() => startCompletion(view), 0);
        }
      } else if (!sel.empty) {
        fmLastAutoPos = -1;
      }
      // Force the line-number gutter to refresh in relative mode (CodeMirror
      // doesn't re-call formatNumber for non-active lines on selection change).
      if (lineNoState === 'relative') {
        const head = u.state.selection.main.head;
        const line = u.state.doc.lineAt(head).number;
        if (line !== lastGutterCursorLine) {
          lastGutterCursorLine = line;
          Promise.resolve().then(() => {
            if (lineNoState === 'relative') {
              view.dispatch({ effects: lineNoComp.reconfigure(lineNumberExt('relative')) });
            }
          });
        }
      }
    }
  });

  // ---------- Build state ----------
  const state = EditorState.create({
    doc: '',
    extensions: [
      vimComp.of(vimState ? vim() : []),    // Vim must come first per docs
      lineNoComp.of(lineNumberExt(lineNoState)),
      // Jupyter-style cell mode. Position matters twice:
      //  - gutter order is extension order, so sitting after lineNoComp and
      //    before foldGutter() yields [line numbers][cell numbers][fold arrows],
      //    and cycling the line-number mode only adds/removes the leftmost one;
      //  - its run keymap must precede the main keymap.of([… defaultKeymap …])
      //    below to take `Mod-Enter` from insertBlankLine and `Shift-Enter` from
      //    Enter's shift binding.
      // Its key gate carries its OWN Prec.highest, which is what puts it ahead of
      // vimPlugin's keydown handler — being listed after vimComp here does not
      // change that (see the header comment in cells.js).
      cellComp.of(cellState ? cellMode(cellCallbacks()) : []),
      themeComp.of(themeState === 'dark' ? oneDark : []),
      foldGutter(),
      headingFold,
      history(),
      drawSelection(),
      highlightActiveLine(),
      highlightActiveLineGutter(),
      // Tints only `background`, so it composes with highlightActiveLine's line
      // background and leaves syntaxHighlighting's colors alone.
      tableColComp.of(tableColState ? tableColumnHighlight() : []),
      indentOnInput(),
      bracketMatching(),
      syntaxHighlighting(defaultHighlightStyle, { fallback: true }),
      markdown({ base: markdownLanguage }),
      // Ctrl+V of an Office / HTML <table> or an Excel TSV range becomes a GFM
      // pipe table. Prec.highest (inside tablePaste) is what puts it ahead of
      // lang-markdown's pasteURLAsLink, which markdown() above registers by
      // default; the built-in handlers.paste is appended after ALL plugins by
      // computeHandlers(), so it is already behind us. Array position here is
      // irrelevant. No Compartment: the extension holds no state and renders
      // nothing, so a closure flag is correct (unlike tableColComp below).
      tablePaste({
        isEnabled: () => tablePasteState,
        onConvert: (rows, cols) =>
          showHint(t('ed.hint.tablePasted', { rows: rows, cols: cols })),
      }),
      search(),
      autocompletion({
        override: [frontMatterCompletionSource, fencedDivCompletionSource, fenceTemplateCompletionSource, spanStyleCompletionSource, texEnvCompletionSource, katexCommandCompletionSource, pathCompletionSource(() => currentPath)],
        activateOnTyping: true,
        defaultKeymap: false,
      }),
      leftRightAutoPair(),
      EditorView.lineWrapping,
      // 補完ポップアップ表示中の Enter / 矢印キー等を、markdown の
      // insertNewlineContinueMarkup (Prec.high) より優先させる。
      // acceptCompletion 等はポップアップ非表示時 false を返すので、
      // リスト継続・改行など通常挙動には干渉しない。
      Prec.highest(keymap.of(completionKeymap)),
      // Ctrl+wheel font zoom. The editor webview builds WITHOUT
      // .with_hotkeys_zoom(), and wry defaults zoom_hotkeys_enabled to false ->
      // SetIsZoomControlEnabled(false), so there is no WebView2 browser zoom to
      // fight here — but preventDefault is still needed to stop the scroll.
      // A wheel listener on an element is not passive by default (only the ones
      // on window/document/body are), so preventDefault takes effect.
      EditorView.domEventHandlers({
        wheel(e) {
          if (!e.ctrlKey && !e.metaKey) return false;
          e.preventDefault();
          zoomFont(e.deltaY < 0 ? +1 : -1);
          return true;
        },
      }),
      keymap.of([
        saveKey,
        // Ctrl+= / Ctrl+- / Ctrl+0. A plain keymap layer is enough even with Vim
        // on — see the header comment in editorPrefs.js for why these survive
        // @replit/codemirror-vim's non-insert key swallowing.
        ...editorPrefsKeymap({
          onZoomIn: () => zoomFont(+1),
          onZoomOut: () => zoomFont(-1),
          onZoomReset: () => resetFont(),
        }),
        ...mathInputAssistKeymap(),
        ...numberedListIndentKeymap(),
        ...marpSlideKeymap({
          onInsert: () => openSlideModal(),
          onCopy: () => copySlide(view),
          onCut: () => cutSlide(view),
        }),
        ...mdTableKeymap({
          onInsert: () => openTableModal(),
          onToggleColumn: () => setTableCol(!tableColState),
        }),
        // Arms a one-shot "paste as plain text" flag and returns false so the
        // native paste still runs. Must precede defaultKeymap; Vim sees this as
        // <C-S-V>, not <C-v>, so visual-block is unaffected.
        ...plainPasteKeymap(),
        indentWithTab,
        ...searchKeymap,
        ...defaultKeymap,
        ...historyKeymap,
      ]),
      modeListener,
      // Typography reads the :root CSS variables that setFontSize /
      // setFontFamily write (see editorPrefs.js for why variables rather than a
      // Compartment). The fallbacks keep this correct if the stylesheet ever
      // fails to load. Only `&` (.cm-editor) and .cm-scroller are affected, so
      // the status bar / modals / Vim ex prompt stay at their fixed sizes.
      EditorView.theme({
        '&': { height: '100%', fontSize: 'var(--editor-font-size, 15px)' },
        '.cm-scroller': {
          fontFamily: 'var(--editor-font-family, "Cascadia Code", "Source Han Code JP", "Yu Gothic UI", Consolas, monospace)',
          fontWeight: 'var(--editor-font-weight, normal)',
          fontStyle: 'var(--editor-font-style, normal)',
          lineHeight: '1.6',
        },
        '.cm-content': { padding: '12px 16px' },
        '.cm-gutters': { background: 'transparent', border: 'none' },
      }),
    ],
  });
  const view = new EditorView({ state, parent: editorHost });
  // Resolve the shared language and translate all the chrome built above. Also
  // starts following the preview window: a change there arrives as a storage
  // event (both windows are app://localhost), with a focus re-read as a fallback
  // for any environment where that event does not cross two WebView2 windows.
  initLang(() => relabelChrome());
  relabelChrome();
  updateSettingsUI();
  updateMarpButtons();

  // Track CodeMirror Vim mode via event hook (replit-codemirror-vim exposes it on CM).
  try {
    Vim.defineRegister && null; // smoke
  } catch (_) {}
  // Poll the cm-vim mode-name from the DOM attribute. Cheap.
  function pollVimMode() {
    try {
      const cm = view.dom;
      const m = cm.querySelector('.cm-vim-panel');
      // mode is exposed via classes added to the editor when in operator-pending etc.
      // Simpler: listen for Vim events.
    } catch (_) {}
  }
  // Subscribe to Vim mode changes via the CM5 adapter that
  // `@replit/codemirror-vim` attaches when the `vim()` extension is active.
  // The `vim-mode-change` event fires on every INSERT / NORMAL / VISUAL
  // transition (including Esc, Ctrl+[, `:stopinsert`, etc.); we use it to
  // flip the OS IME back to half-width whenever the user leaves INSERT.
  //
  // The CM5 adapter only exists while `vim()` is in the editor's extensions,
  // and a fresh one is created whenever vimComp is reconfigured. So we
  // (re)attach on each Vim-on transition (see `setVim`), plus once now in
  // case Vim is already ON from a previous session.
  //
  // NOTE: this package's `Vim.onChangeMode` is undefined — only the per-cm5
  // `vim-mode-change` event works.
  let __vimSubAttached = null; // the cm5 we currently have a listener on
  function attachVimModeListener() {
    if (!vimState) return;
    let cm5 = null;
    try { cm5 = getCM(view); } catch (_) {}
    if (!cm5 || typeof cm5.on !== 'function') return;
    if (__vimSubAttached === cm5) return;
    __vimSubAttached = cm5;
    cm5.on('vim-mode-change', (modeObj) => {
      const mode = modeObj && modeObj.mode ? modeObj.mode : '';
      window.__vimMode = mode;
      updateStatus();
      if (mode !== 'insert') {
        try { window.ipc && window.ipc.postMessage && window.ipc.postMessage('editor:ime:off'); } catch (_) {}
      }
    });
  }
  setTimeout(attachVimModeListener, 0);

  // Rust-side IME poller pushes open-status changes here so we can tint the
  // cursor in both INSERT (cm-cursor) and NORMAL (cm-fat-cursor) modes. See
  // editor.css's `body.ime-open` rules. Boolean: true = 全角/IME open.
  window.__setImeOpen = (open) => {
    try { document.body.classList.toggle('ime-open', !!open); } catch (_) {}
  };

  // ---------- File loading ----------
  function loadFile(payload) {
    if (suppressEcho) { suppressEcho = false; return; }
    if (!payload || typeof payload.content !== 'string') return;
    if (dirty && payload.path !== currentPath) {
      // Different file & dirty: warn instead of swapping silently.
      const ok = window.confirm(
        `Preview switched to "${payload.path}".\nDiscard unsaved changes in "${currentPath}"?`
      );
      if (!ok) return;
    }
    currentPath = payload.path || '';
    view.dispatch({
      changes: { from: 0, to: view.state.doc.length, insert: payload.content },
      annotations: Transaction.addToHistory.of(false),
      // Never land in a new file in cell Command mode with a stale pending latch.
      effects: setCellMode.of('edit'),
    });
    savedDoc = payload.content;
    // The preview is showing exactly this content, so a cell "run" on an untouched
    // buffer can take the cheap scroll-only path.
    lastPushedDoc = payload.content;
    dirty = false;
    updateTitle();
    updateStatus();
    updateMarpButtons();
  }
  window.__loadFile = loadFile;

  // Preview→editor cursor sync.
  window.__previewScrolledTo = (line) => {
    try {
      const total = view.state.doc.lines;
      const target = Math.max(1, Math.min(total, line | 0));
      const pos = view.state.doc.line(target).from;
      view.dispatch({
        selection: { anchor: pos },
        effects: EditorView.scrollIntoView(pos, { y: 'center' }),
      });
    } catch (_) {}
  };

  // Initial file injection from Rust.
  if (window.__initialFile) {
    loadFile(window.__initialFile);
    // Place the cursor where the preview was looking (E key passes the line).
    // Deferred to next frame so the editor layout is settled before scrollIntoView.
    const initLine = window.__initialFile.line | 0;
    if (initLine > 0) {
      requestAnimationFrame(() => window.__previewScrolledTo(initLine));
    }
  }

  // Last-resort dirty guard for an actual document unload (a reload in the
  // harness / devtools). It does NOT cover the real close gestures: the window
  // is destroyed by Rust dropping the WebView, not by a navigation, so WebView2
  // never runs beforeunload for it. Those go through `__confirmClose` above.
  window.addEventListener('beforeunload', (e) => {
    if (dirty) {
      e.preventDefault();
      e.returnValue = '';
    }
  });

  // Focus the editor on startup.
  setTimeout(() => view.focus(), 0);

  // Pin the status bar whenever a Vim ex/search panel is visible.
  const vimPanelObserver = new MutationObserver(() => {
    const open = !!document.querySelector('.cm-vim-panel, .cm-panel-vim');
    document.body.classList.toggle('vim-panel-open', open);
  });
  vimPanelObserver.observe(document.body, { childList: true, subtree: true });

  ipcSend('editor:ready');
  return view;
}

// Expose under MdEditor.create (IIFE globalName=MdEditor).
export default { create };
