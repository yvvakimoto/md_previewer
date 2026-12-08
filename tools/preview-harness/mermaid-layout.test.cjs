// Regression tests for the preview's mermaid layout model (the front-matter rewrite
// behind the figure menu's 「レイアウト」 submenu).
//
//   node tools/preview-harness/mermaid-layout.test.cjs      (run from the repo root)
//
// The model lives inside assets/index.html's inline <script>, between the
// `---- mermaid layout model (pure) ----` markers; it is extracted textually and eval'd
// — no browser. Every rewrite is checked TWICE: the exact output text, and that the
// front matter still parses (bundled js-yaml) to the config that was asked for, with
// every other key intact. Needs assets/libs/js-yaml.min.js (install-deps).
const fs = require('fs');
const vm = require('vm');

const html = fs.readFileSync('assets/index.html', 'utf8').replace(/\r\n/g, '\n');
const L = html.split('\n');
const ms = L.findIndex((l) => l.includes('---- mermaid layout model (pure) ----'));
const me = L.findIndex((l) => l.includes('---- end mermaid layout model ----'));
if (ms < 0 || me < 0) throw new Error('model markers not found');

const ctx = { console };
ctx.window = ctx; ctx.self = ctx; ctx.globalThis = ctx;
vm.createContext(ctx);
vm.runInContext(fs.readFileSync('assets/libs/js-yaml.min.js', 'utf8'), ctx);
vm.runInContext(L.slice(ms, me + 1).join('\n') +
  '\nthis.api = {__mermaidLayoutOf,__mermaidSetLayout,__MMD_LAYOUT_CHOICES};', ctx);
const A = ctx.api;
const yaml = ctx.jsyaml;

let fail = 0;
const eq = (label, got, want) => {
  const ok = JSON.stringify(got) === JSON.stringify(want);
  if (!ok) { fail++; console.log('FAIL ' + label + '\n        got  ' + JSON.stringify(got) + '\n        want ' + JSON.stringify(want)); }
  else console.log('ok   ' + label);
};
// The front matter as mermaid would read it (after the scale:/blank lines).
const fmOf = (src) => {
  const m = src.replace(/^(\s*\n|scale:.*\n)*/, '').match(/^---\n([\s\S]*?)\n---(\n|$)/);
  return m ? JSON.parse(JSON.stringify(yaml.load(m[1]) || {})) : null;
};
const J = (...a) => a.join('\n');

const BODY = J('graph LR', '  A --> B');

// --- no front matter -------------------------------------------------------------
eq('plain: reads default', A.__mermaidLayoutOf(BODY), 'default');
eq('plain: default is a no-op', A.__mermaidSetLayout(BODY, 'default'), BODY);
const dg = A.__mermaidSetLayout(BODY, 'dagre');
eq('plain → dagre text', dg, J('---', 'config:', '  layout: dagre', '---', 'graph LR', '  A --> B'));
eq('plain → dagre yaml', fmOf(dg), { config: { layout: 'dagre' } });
eq('plain → dagre reads back', A.__mermaidLayoutOf(dg), 'dagre');
const ns = A.__mermaidSetLayout(BODY, 'elk:NETWORK_SIMPLEX');
eq('plain → elk:NS text', ns, J('---', 'config:', '  layout: elk', '  elk:', '    nodePlacementStrategy: NETWORK_SIMPLEX', '---', 'graph LR', '  A --> B'));
eq('plain → elk:NS yaml', fmOf(ns), { config: { layout: 'elk', elk: { nodePlacementStrategy: 'NETWORK_SIMPLEX' } } });
eq('plain → elk:NS reads back', A.__mermaidLayoutOf(ns), 'elk:NETWORK_SIMPLEX');

// --- round trips back to nothing ----------------------------------------------------
eq('dagre → default removes the front matter', A.__mermaidSetLayout(dg, 'default'), BODY);
eq('elk:NS → default removes the front matter', A.__mermaidSetLayout(ns, 'default'), BODY);
const ns2dg = A.__mermaidSetLayout(ns, 'dagre');
eq('elk:NS → dagre drops the elk block', ns2dg, dg);
const dg2s = A.__mermaidSetLayout(dg, 'elk:SIMPLE');
eq('dagre → elk:SIMPLE', fmOf(dg2s), { config: { layout: 'elk', elk: { nodePlacementStrategy: 'SIMPLE' } } });
eq('every choice reads back as itself', A.__MMD_LAYOUT_CHOICES.map((c) => A.__mermaidLayoutOf(A.__mermaidSetLayout(BODY, c))),
   Array.from(A.__MMD_LAYOUT_CHOICES));

// --- scale: lines stay first ---------------------------------------------------------
const SC = J('', 'scale: 1.5', BODY);
const scd = A.__mermaidSetLayout(SC, 'dagre');
eq('scale: kept above the front matter', scd, J('', 'scale: 1.5', '---', 'config:', '  layout: dagre', '---', 'graph LR', '  A --> B'));
eq('scale: round trip', A.__mermaidSetLayout(scd, 'default'), SC);

// --- existing front matter: other keys untouched -------------------------------------
const FM = J('---', 'title: 図の題', 'config:', '    theme: forest   # 4-space indent', '    flowchart:',
             '        curve: basis', '    elk:', '        mergeEdges: true', '---', BODY);
eq('rich: reads default', A.__mermaidLayoutOf(FM), 'default');
const fm1 = A.__mermaidSetLayout(FM, 'elk:LINEAR_SEGMENTS');
eq('rich → elk:LS text (indent followed)', fm1, J('---', 'title: 図の題', 'config:', '    layout: elk',
   '    theme: forest   # 4-space indent', '    flowchart:', '        curve: basis', '    elk:', '        mergeEdges: true',
   '        nodePlacementStrategy: LINEAR_SEGMENTS', '---', BODY));
eq('rich → elk:LS yaml', fmOf(fm1), { title: '図の題', config: { layout: 'elk', theme: 'forest', flowchart: { curve: 'basis' },
   elk: { mergeEdges: true, nodePlacementStrategy: 'LINEAR_SEGMENTS' } } });
const fm2 = A.__mermaidSetLayout(fm1, 'default');
eq('rich → default restores the original bytes', fm2, FM);
const fm3 = A.__mermaidSetLayout(fm1, 'elk:BRANDES_KOEPF');
eq('strategy replaced in place', fmOf(fm3).config.elk, { mergeEdges: true, nodePlacementStrategy: 'BRANDES_KOEPF' });
eq('strategy replaced in place: one line', fm3.split('\n').filter((l) => /nodePlacementStrategy/.test(l)).length, 1);

// title only, no config:
const TO = J('---', 'title: T', '---', BODY);
const to1 = A.__mermaidSetLayout(TO, 'dagre');
eq('title-only → dagre appends config:', to1, J('---', 'title: T', 'config:', '  layout: dagre', '---', BODY));
eq('title-only → default round trip', A.__mermaidSetLayout(to1, 'default'), TO);

// existing layout line is replaced in place, its trailing comment line kept
const LY = J('---', 'config:', '  look: handDrawn', '  layout: "dagre"', '  # keep me', '---', BODY);
eq('quoted layout reads', A.__mermaidLayoutOf(LY), 'dagre');
eq('layout replaced in place', A.__mermaidSetLayout(LY, 'elk:SIMPLE'),
   J('---', 'config:', '  look: handDrawn', '  layout: elk', '  # keep me', '  elk:', '    nodePlacementStrategy: SIMPLE', '---', BODY));
eq('only a comment left keeps the front matter',
   A.__mermaidSetLayout(J('---', '# note', 'config:', '  layout: dagre', '---', BODY), 'default'),
   J('---', '# note', '---', BODY));

// layout: elk without a strategy is the default; an unknown value ticks nothing
eq('explicit elk reads default', A.__mermaidLayoutOf(J('---', 'config:', '  layout: elk', '---', BODY)), 'default');
eq('strategy without layout reads elk:S', A.__mermaidLayoutOf(J('---', 'config:', '  elk:', '    nodePlacementStrategy: SIMPLE', '---', BODY)), 'elk:SIMPLE');
eq('unknown layout', A.__mermaidLayoutOf(J('---', 'config:', '  layout: tidy-tree', '---', BODY)), 'other:tidy-tree');

// --- refusals ----------------------------------------------------------------------
const refuse = (label, src) => {
  eq('refuse ' + label + ' (read)', A.__mermaidLayoutOf(src), null);
  eq('refuse ' + label + ' (write)', A.__mermaidSetLayout(src, 'dagre'), null);
};
refuse('unclosed front matter', J('---', 'config:', '  layout: elk', BODY));
refuse('flow-style config', J('---', 'config: { layout: elk }', '---', BODY));
refuse('flow-style elk', J('---', 'config:', '  elk: { nodePlacementStrategy: SIMPLE }', '---', BODY));
refuse('init directive with layout', J('%%{init: {"layout": "elk"}}%%', BODY));
eq('init directive without layout is fine', A.__mermaidSetLayout(J('%%{init: {"theme": "forest"}}%%', BODY), 'dagre') !== null, true);
eq('"layout" in a label after a directive is fine',
   A.__mermaidLayoutOf(J('%%{init: {"theme": "forest"}}%%', 'graph LR', '  A[layout] --> B')), 'default');
eq('unknown choice refused', A.__mermaidSetLayout(BODY, 'elk:FOO'), null);

console.log(fail ? `\n${fail} FAILED` : '\nall passed');
process.exit(fail ? 1 : 0);
