/*
 * Lean 4 language definition for highlight.js  (in-house, hand-written)
 *
 * Loaded by assets/index.html immediately after libs/highlight.js/highlight.min.js
 * and self-registers as the `lean` language (alias: `lean4`).
 *
 * Why hand-written rather than fetched by tools/fetch-libs.ps1:
 *   - highlight.js core ships no Lean grammar — it is absent from the
 *     `languages/` set cdnjs/jsdelivr publish for 11.x, common or otherwise.
 *   - The npm plugin `highlightjs-lean` describes Lean 3 (`begin … end` proof
 *     blocks, `λ x,` binders) for hljs v10; Lean 4 syntax (`fun x =>`, `by`,
 *     `s!"…"`, `termination_by`) is what users write today.
 * So this file is in-house source, tracked in git, like hljs-modelica.js: the
 * .gitignore policy enumerates each generated artifact under assets/libs/
 * explicitly, so a hand-written file here is tracked by default. It needs no
 * THIRD_PARTY_LICENSES entry for the same reason.
 *
 * Load-bearing details:
 *   - `unicodeRegex: true` — hljs then compiles every regex of this language
 *     with the `u` flag, which is what makes `\p{L}` work. Lean identifiers are
 *     Unicode (`α`, `x₁`, `h'`, `List.map!`), so an ASCII `\w` keyword pattern
 *     would split them and colour fragments. Under `u`, an identity escape of a
 *     non-syntax character is a SyntaxError — keep every escape below strict.
 *   - `λ`, `Π`, `Σ` are letters to Unicode but NOT identifier characters to
 *     Lean, so `λx` is the keyword `λ` followed by `x` (the lookaheads in IDENT).
 *   - `/- … -/` comments NEST in Lean (`contains: ['self']`), so a commented-out
 *     block that itself holds a comment does not end at the inner `-/`.
 *   - A char literal `'a'` needs a lookbehind, because `'` is also an
 *     identifier character: in `f h' a'` there is no char literal.
 */
(function () {
    'use strict';

    function lean(hljs) {
        // An identifier start: `_`, `«`, or a letter other than λ Π Σ.
        const ID_START = '(?![λΠΣ])[\\p{L}_]';
        const ID_REST = '(?:(?![λΠΣ])[\\p{L}\\p{N}_\'!?])*';
        // A possibly dotted / «quoted» name, for declaration titles.
        const NAME = new RegExp(
            '(?:' + ID_START + ID_REST + '|«[^»\\n]*»)' +
            '(?:\\.(?:' + ID_START + ID_REST + '|«[^»\\n]*»))*'
        );

        const KEYWORDS = {
            $pattern: new RegExp('λ|' + ID_START + ID_REST),
            keyword: [
                'def', 'theorem', 'lemma', 'abbrev', 'example', 'instance', 'opaque',
                'axiom', 'structure', 'class', 'inductive', 'where', 'extends',
                'fun', 'λ', 'let', 'have', 'show', 'from', 'suffices', 'by', 'do',
                'if', 'then', 'else', 'match', 'with', 'at', 'calc', 'namespace',
                'section', 'end', 'open', 'export', 'variable', 'universe', 'import',
                'noncomputable', 'private', 'protected', 'partial', 'unsafe', 'mutual',
                'deriving', 'set_option', 'attribute', 'macro', 'syntax',
                'macro_rules', 'elab', 'notation', 'infix', 'infixl', 'infixr',
                'prefix', 'postfix', 'return', 'for', 'in', 'unless', 'mut',
                'termination_by', 'decreasing_by', 'nomatch', 'nofun', 'try',
                'catch', 'finally', 'break', 'continue'
            ],
            literal: ['true', 'false'],
            type: [
                'Type', 'Sort', 'Prop', 'Nat', 'Int', 'Float', 'String', 'Char',
                'Bool', 'List', 'Array', 'Option', 'Unit', 'IO', 'Fin', 'UInt8',
                'UInt32', 'UInt64', 'Except', 'StateM', 'ReaderM'
            ],
            built_in: [
                // tactics
                'rfl', 'simp', 'simp_all', 'dsimp', 'intro', 'intros', 'exact',
                'apply', 'refine', 'cases', 'rcases', 'obtain', 'induction', 'rw',
                'rewrite', 'constructor', 'omega', 'decide', 'norm_num', 'linarith',
                'nlinarith', 'ring', 'positivity', 'exists', 'use', 'contradiction',
                'exfalso', 'assumption', 'trivial', 'unfold', 'specialize',
                'subst', 'congr', 'ext', 'funext', 'aesop', 'gcongr',
                'first', 'repeat', 'all_goals', 'any_goals', 'case', 'next',
                'sorry', 'admit'
            ]
        };

        const LINE_COMMENT = hljs.COMMENT('--', '$');
        // Covers `/-- doc -/` and `/-! module doc -/` too: both start with `/-`.
        const BLOCK_COMMENT = hljs.COMMENT('/-', '-/', { contains: ['self'] });

        // `"…"` and the interpolated `s!"…"` / `f!"…"` / `m!"…"` forms.
        const STRING = {
            scope: 'string',
            begin: /(?:[sfm]!)?"/,
            end: /"/,
            contains: [hljs.BACKSLASH_ESCAPE]
        };

        const CHAR = {
            scope: 'string',
            begin: /(?<![\p{L}\p{N}_'!?])'(?:\\[^'\n]+|[^'\\\n])'/,
            relevance: 0
        };

        const NUMBER = {
            scope: 'number',
            begin: /\b(?:0x[0-9a-fA-F_]+|0b[01_]+|0o[0-7_]+|\d[\d_]*(?:\.\d+)?(?:[eE][+-]?\d+)?)/,
            relevance: 0
        };

        // `#check`, `#eval`, `#print`, `#reduce`, …
        const COMMAND = { scope: 'meta', begin: /#[A-Za-z_]+/ };

        // `@[simp]`, `@[simp, ext]`
        const ATTRIBUTE = { scope: 'meta', begin: /@\[/, end: /\]/ };

        const OPERATOR = {
            scope: 'operator',
            begin: /[→←↔↦∀∃⟨⟩≠≤≥∧∨¬×∘∣∈∉⊆⊂⊇⊃∪∩▸·⁻¹]|:=|=>|<\||\|>|<;>/,
            relevance: 0
        };

        return {
            name: 'Lean',
            aliases: ['lean4'],
            unicodeRegex: true,
            keywords: KEYWORDS,
            contains: [
                BLOCK_COMMENT,
                LINE_COMMENT,
                STRING,
                CHAR,
                ATTRIBUTE,
                COMMAND,
                // `def foo`, `theorem Nat.add_comm'`, `instance instFoo`, …
                // (an anonymous `instance : Foo` fails here and falls back to
                // the plain keyword).
                {
                    begin: [
                        /\b(?:def|theorem|lemma|abbrev|instance|opaque|axiom)\b/,
                        /\s+/,
                        NAME
                    ],
                    beginScope: { 1: 'keyword', 3: 'title.function' }
                },
                // `structure Point`, `inductive Tree`, `class Monoid`
                {
                    begin: [
                        /\b(?:structure|inductive|class)\b/,
                        /\s+/,
                        NAME
                    ],
                    beginScope: { 1: 'keyword', 3: 'title.class' }
                },
                NUMBER,
                OPERATOR
            ]
        };
    }

    if (typeof hljs !== 'undefined' && typeof hljs.registerLanguage === 'function') {
        try {
            hljs.registerLanguage('lean', lean);
        } catch (e) {
            console.warn('failed to register the lean hljs language', e);
        }
    }
})();
