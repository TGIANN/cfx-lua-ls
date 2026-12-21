# Roadmap

Goal: everything lua-language-server (LuaLS) does, rewritten in Rust for FiveM's
CfxLua (Lua 5.4 + power patches), at a fraction of the memory, plus a FiveM layer
LuaLS does not have.

Each phase ends with something usable and a check that proves it.

## Baseline (LuaLS 3.19.2, 2026-11-15)

`lua-language-server --check --checklevel=Warning`, peak memory summed over its
two processes:

| folder | files | LuaLS 3.19.2 | target | cfx-lua-ls (2026-11-19) |
|---|---|---|---|---|
| corpus A `[scripts]/[tgiann]` without escrow files | 623 (6.3 MB) | 1,021 MB, 33-36 s | < 300 MB, < 2 s | 70 MB, 1.18-1.20 s |
| same folder as installed, 68 % escrow files | 1,955 | 1,673 MB, 25 s | | same: escrow files are skipped |

cfx-lua-ls column: `cfx-lua-ls check <folder> --all-files --level warning` on
16 threads, wall time and peak working set over three runs (the command itself
reports 0.91 s); the target is met.

FiveM escrow files (encrypted, `FXAP` header) are `.lua` files, and LuaLS has no
check for them. During the run on the installed folder LuaLS also hit an internal
error ("invalid UTF-8 code").

## Phases

- [x] **0. Setup:** cargo workspace, LuaLS / EmmyLuaCodeStyle / CfxLua sources in `ref/`.
- [x] **1. Parser:** lossless CfxLua lexer and parser with error recovery.
  - Check: every non-escrow `.lua` in three server trees (about 9,600 files,
    71 MB) round-trips byte for byte, and no valid file gets an error. Every file
    that does get one was checked by hand: pasted emote snippets, a diff, a JSON
    file named `.lua`, real unterminated strings. corpus A `resources` alone: 3,969
    files, 24.8 MB in 255 ms on 16 threads.
  - Tests cover CfxLua syntax, error recovery, doc-comment attachment (including
    same-line comments that must not attach) and operator precedence shapes.
- [x] **1b. Compile-time checks:** errors Lua reports when loading a chunk (rules
  from `ref/cfxlua/lparser.c`): `break` outside a loop, `...` outside a vararg
  function, goto without a visible label, goto into a local's scope, duplicate
  labels, assignment to `<const>`/`<close>` locals (compound and `in` assignment
  included), unknown attributes, more than one `<close>`, more than 200 active
  locals, keywords used as names. Targeted messages for syntax from other Lua
  versions (`local <const> x`, `...name`, `function t[k]()`, `"x":f()`, `..=`).
  Every error has a stable code (LuaLS type names where one exists).
  - Check: all 62 Lua 5.4 cases of LuaLS `test/parser_test/syntax_check.lua`
    pass with the same code and range (extracted to JSON under the LuaLS binary,
    `tools/extract_luals_syntax_check.lua`); skip list empty. The corpus gives no
    new error. Single-thread parse of corpus A `resources` (`examples/bench.rs`):
    +4-6 % with the checks (836-865 ms against 803-814 ms).
  - 20,000-level `a.b.b...` / `a + a + ...` chains (valid Lua) parse and free
    without overflowing the stack: the green tree is built without rowan's
    `GreenNodeBuilder` (its node cache rehashes recursively) and `Parse` frees
    deep trees iteratively.
- [x] **2. LSP shell + VS Code extension:** stdio server, document sync, syntax
  diagnostics, document symbols, folding, selection range, semantic tokens.
  - Done: stdio server with incremental sync, UTF-8 / UTF-16 positions and syntax
    diagnostics (LuaLS codes and source); escrow files get nothing.
  - Done: document symbols, a port of LuaLS `core/document-symbol.lua`. Check: all
    31 cases of LuaLS `test/document_symbol` match name, detail, kind, ranges and
    nesting (`tools/extract_luals_document_symbol.lua`); the corpus (A, B,
    C: 1.7 million symbols) has no symbol outside its file, its range or its
    parent (`crates/ide/examples/gate.rs`). The symbol pass takes about 1 s
    for all 3,968 corpus A files on one thread; through the server, the largest file
    (800 KB of data) answers in 360-500 ms with 4.9 MB of JSON, most of it
    conversion and serialization, not the symbol pass (about 40 ms).
  - 20,000-link call chains (`f(...)(...)...`, `a:b(...):c(...)...`) stay linear:
    only nodes that take comments search for leading trivia
    (`SyntaxKind::attaches_comments`).
  - Done: folding ranges, a port of LuaLS `core/folding.lua` with its line rule (a
    block's closing line stays visible; comments and regions fold whole). LuaLS has
    no folding fixtures; unit and protocol tests cover each construct. Doc blocks:
    every run of two or more `---` lines folds (LuaLS folds the bound ones; docs are
    parsed in phase 5). Corpus: 447,000 folds, none outside its file; corpus A takes
    about 0.8 s on one thread, most of it walking the red tree token by token.
  - Done: selection ranges (LuaLS has none): the token under the cursor (a string's
    contents first), then each enclosing node without its comments, up to the file;
    each step strictly holds the one before; chains over 200 steps keep their
    inner and outer 100. Corpus: 785,000 positions, every chain nested and ending
    at the whole file; about 3 µs a position.
  - Done: semantic tokens (full document), LuaLS legend and the rules of
    `core/semantic-tokens.lua` the syntax tree decides: keywords, operators,
    integer / float numbers, strings with valid / invalid escapes, comments and the
    LuaCATS `@tag`, parameter and local declarations (`<const>`, `<close>`,
    function values), fields, methods, `goto` / labels. Uses of locals, globals and
    library globals wait for name resolution (phase 4); `` `hash` `` colours as a
    string. `true`, `false` and `nil` get no token (LuaLS sends them only with
    `Lua.semantic.keyword`, off by default): as `keyword` they took VS Code's
    control-keyword colour, purple in Dark+ like `if`; the grammar's
    `constant.language` colour stays (2026-12-04). Tokens over several lines go out one piece per line. Corpus: 4.3
    million tokens, ordered and disjoint; the largest file (800 KB) answers in
    54 ms through the server.
  - Done: VS Code extension in `editors/vscode` (vscode-languageclient 9, esbuild):
    server from `cfxLuaLs.server.path` (user settings only, absolute), else a bundled
    `server/` binary, else an absolute `PATH` folder; never a bare name (Windows
    would look in the workspace first); restart command; trace setting. A
    workspace `cfxLuaLs.server.path` is ignored (checked in VS Code). Checked in VS Code 1.146 with an
    isolated profile: initialize, diagnostics, document symbols, folding and
    semantic tokens round-trip with no client error (protocol log). Checked by
    eye in the editor (2026-11-16): token types and modifiers (parameter /
    function declaration, method, `<const>` read-only, hash string), the syntax
    error squiggle, region fold, expand selection and the restart command. The
    `"` in a CfxLua `/* " */` comment does not leak into later lines: the
    TextMate scopes there stay `source.lua` and the semantic `comment` token
    colours the line, so no injection grammar is needed. Marketplace publishing
    is phase 7.
- [x] **3. Formatter:** EmmyLuaCodeStyle behaviour and options (`.editorconfig`,
  `Lua.format.defaultConfig`), indent first.
  - Done: `crates/fmt` (`cfx-lua-fmt`), a port of EmmyLuaCodeStyle (commit
    `fdbaa0f`, MIT, credited in `NOTICE`): its tree, the seven analyzers (space,
    line break, indent, align, token, semicolon, doc comments incl.
    `---@format disable`), every style option, range formatting and the
    `.editorconfig` reader. Deep expressions are walked with explicit stacks, not
    recursion. Escrow files and files with syntax errors are never formatted.
  - Check: EmmyLuaCodeStyle's test cases, 201 of 209 pass (5 of them range
    formatting); the 8 skipped are syntax errors in CfxLua (trailing comma in call
    arguments, `return` before the end of a block, non-ASCII names, table fields
    without separators), listed with the reason in `crates/fmt/tests/codestyle.rs`.
  - Check against LuaLS 3.19.2's own formatter (`code_format`, run by
    `tools/luals_format.lua`) on every file it formats: corpus A 3,939 of 3,944 files
    byte-identical, corpus B 3,524 of 3,531, corpus C 2,016 of 2,020. Every
    difference is the one deliberate deviation: inside a long string (`[[ ]]`)
    trailing spaces are kept, LuaLS drops them and so changes the string's value
    (in long comments both drop them). No output with syntax errors, no token or comment changed.
    Range formatting (5 ranges per corpus A file): 19,716 of 19,720 identical, the 4
    others the same long-string case.
  - LuaLS is not idempotent: a break it adds inside a one-line `if ... end` opens
    the whole block on the next run (corpus A 688 files, corpus B 529, corpus C 412
    change on a second run). The check is therefore "our second run equals LuaLS's
    second run", and it holds with the same exceptions; the original "idempotent
    on the corpus" check would have meant deviating from LuaLS.
  - Done: `textDocument/formatting` and `rangeFormatting` (the asked lines grown
    to whole tokens, replaced from column 0 to the start of the next line, as
    LuaLS). Settings are LuaLS's own keys, pushed by `workspace/didChangeConfiguration`
    (`Lua.format.enable`, `Lua.format.defaultConfig`); the VS Code extension syncs
    the `Lua.format` section and does not declare it (the sumneko extension does).
    The nearest `.editorconfig` from the file's folder up to its workspace folder
    replaces `defaultConfig`; the editor's `tabSize` / `insertSpaces` apply last.
- [x] **4. Names:** scopes, locals, globals, go to definition, references, rename,
  highlight. Diagnostics: `undefined-global`, `unused-local`, `redefined-local`,
  `lowercase-global`, ...
  - Done: name resolution inside a file (`ide/src/names.rs`, one iterative
    preorder walk): locals, `local function`, parameters, loop variables, method
    `self`, CfxLua `local a, b in t`, labels and `goto` (within the function),
    globals; read / write / field-set access per reference; shadowed locals;
    used and unused varargs. Definition (a local's declaration, its function value
    and its assignments, as LuaLS), references, document highlight (names, keyword
    partners, literals) and rename (with prepare), in the server.
  - Check: LuaLS `test/definition` (local, label, arg, set, function),
    `references`, `highlight` and `rename`: 122 of 136 cases pass (`_G.x` as
    the global `x`, `self` with its object's declaration, a returned function
    found in the locals that receive it); the 14 not scored are a duplicate
    label (a compile error in Lua 5.4), Lua 5.5 `global`, two cases commented
    out in LuaLS, a rename of a global's field (refused: other files may use
    it) and nine renames to a non-name (refused: LuaLS writes `_ENV["!!!"]`,
    and `mt:!!!()` in two of them, which is not Lua); each listed with the
    reason in `crates/ide/tests/luals_names.rs` (`tools/extract_luals_names.py`).
  - Done: field references, highlight and rename inside a file
    (`ide/src/fields.rs`). A field is named by its path from a local or a
    global: `t.a`, `t['a']`, `t[ [[a]] ]`, constructor fields under `local t =`
    / `t =` (nested too), `function t.a()`, `function mt:x()` with `self.x` /
    `self:x()` in its methods. Rename only for a direct field of a local
    table built in the file (`local t` or `local t = { ... }`; not a
    parameter, a loop variable or a call's result) that stays there: never
    passed, returned, reassigned to a non-table or indexed with a computed
    key, and `t:m()` only for a `function t:m()` of the file. A global's field
    is refused, other files may use it. Gate on corpus A: 11,771 positions, every set the same from each
    of its members, 0.55 ms a call, slowest 18 ms.
  - Done: renaming a parameter also renames its `---@param` line, and the
    rename can start on that line. Corpus
    gate: 966,000 references, each a name token resolving to an earlier
    declaration of its name; corpus A in 0.6 s on one thread.
  - Done: references and rename by type across the workspace
    (`ide/src/workspace/query/refs.rs`, LuaLS `core/reference.lua` /
    `core/rename.lua`). Class, alias and enum names: their declarations and
    every type written in a doc comment (`---@param x A|B[]`, a class's
    parents, `--[[@as A]]`), not where a `---@generic` of the same name
    shadows them. Class fields: `---@field`, `C.x = v`, `function C:x()`,
    constructor keys of a value of the class, `o.x` / `o:x()` / `o["x"]` on a
    value of the class or a subclass (`---@type`, `---@param`, `---@return`,
    a field's type, `xs[i]` / `local v = xs[i]` / `for _, v in ipairs(xs)` of
    an `A[]` or `table<K, A>`), owned by the class in the chain that declares
    the field. A name counts in the files that see the same declaring files
    (two resources' own `Config` classes stay apart); a field is looked for
    only in the resources that name its class. The open documents' text wins
    over the disk. Rename refuses a library or builtin name, a taken or
    invalid new name, an escrow resource in scope, a search over the step
    budget, a field name the class chain already has, a site whose value may
    also be another class with the field (`---@type A|B`), and a field when
    any same-named access in scope is on a value of unknown type (an untyped
    parameter, a call's result, a value stored in a field, a constructor,
    local or global table handed to a call, returned or stored elsewhere); LuaLS
    renames what it finds instead. Continued doc lines (`---@type {` over
    several lines) keep each name's own offset. On corpus D a field
    search reads the server in 0.5 to 0.9 s. A call's later values
    (`local a, b = f()`) and a `---@generic T` returned as `T` (the argument's
    class) are followed too.
  - Done: lint (`crates/ide/src/lint`, one walk over the tree feeds every rule):
    15 LuaLS diagnostics that need no types (`undefined-global`, `lowercase-global`,
    `unused-local`, `redefined-local`, `duplicate-index`, `count-down-loop`, `deprecated`, ...)
    and 50 FiveM / sandbox / manifest / export / framework / ox_lib / performance / naming rules, listed with
    levels and fixes in [RULES.md](RULES.md); a test fails when a rule has no row
    there. Globals are resolved across files per resource and side (phase 6).
  - Check: unit tests for every rule (most with negative cases), and the corpus:
    hits on corpora A, B and C were read rule by rule (every hit of the
    rare rules, samples of the frequent ones such as `trailing-space` or
    `fivem/backtick-hash`), and each false-positive class found was fixed or the
    rule narrowed (manifest directives, globals used across files or by escrow
    files, ox_lib / framework imports, `for` headers, `exports["x"]`, count-down
    loops with negative literals, own functions named like natives). The hits
    read include real bugs in those servers' code
    (undefined `ok` / `multiplier`, a trailing comma that turns a call into a
    value, `source` after `Wait`, `local _, b = c and f() or g()` truncating to
    one value, duplicate table keys).
- [x] **5. Types:** LuaCATS doc parser, type engine (semantics of LuaLS `script/vm`,
  not its memory model), Lua 5.4 standard library meta, hover, completion,
  signature help, type diagnostics.
  - Done: the embedded library (`crates/ide/library`, 150 files, 5 MB): LuaLS's
    Lua 5.4 meta and fivem-lls-addon's natives (about 14,700 functions with game
    and side) and runtime, generated by `tools/gen_library.lua` (applies the
    `---#if` / `#DES` templating of LuaLS meta) and indexed on first use.
  - Done without types: hover (library declarations and docs, locals with their
    leading comments), completion (locals in scope, the file's globals, keywords,
    library globals filtered by side and game, `a.` fields from the library and
    from the file) and signature help (library functions, active parameter, even
    in an unclosed call), in `crates/ide/src/assist.rs`.
  - Done: the LuaCATS parser (`crates/ide/src/luacats.rs`: every tag of LuaLS's
    doc grammar, the full type syntax, multi-line `{`/`(` types; over the
    corpora 17,059 files and 124,992 tags parse, the only errors are the
    authors'), `---@class` / `---@field` / `---@operator` / `[K]` index fields /
    class generics in the file summary.
  - Done: types across the workspace in the query (`Base::Class`, `fun` types,
    weak `---@return table` not hiding the value returned, values stored under a
    computed key, class bound to a local inside a constructor, library classes
    such as `vector3`, natives' `---@return`): completion after any expression,
    `: type` on hover for locals and parameters. ESX 1.12.4
    `ESX.GetPlayerFromId(1).` lists the 74 members of `xPlayer` in about 5 ms;
    1.13.4 (`---@class xPlayer: StaticPlayer`) its 79.
  - Done: single-file inference (`crates/ide/src/types.rs`): literals and
    operators (with `---@operator`), multiple returns, `---@generic` binding from
    arguments and iterator state, `pairs` / `ipairs` and other iterators, flow
    narrowing (`if x then`, `x and`, `if not x then return end`, `assert(x)`,
    `type(x) == 'string'`, writes in earlier branches), `---@cast`,
    `--[[@as T]]`, aliases; memoized per expression, so `s = s:gsub():gsub()`
    chains stay linear. Checked by `crates/ide/tests/luals_types.rs` against
    LuaLS's `test/type_inference` (610 cases, extracted by
    `tools/extract_luals_types.py` with the LuaLS settings each runs under:
    `expandAlias`, `enumsLimit`, `inferParamType`, `runtime.special`): all 608
    scored cases pass. Not scored, each with its reason in `NOT_SCORED`: the
    `??` operator case (`runtime.nonstandardSymbol`; CfxLua's lexer,
    `ref/cfxlua/llex.h`, has no `??` token, and its `?` is only safe
    navigation) and `function f(...args)` (Lua 5.5 named
    varargs). The list of passing cases is kept so a regression fails the test. The inferred type prints as LuaLS prints it:
    union members sorted (basic types first, `nil` last), five then
    `...(+N)`, aliases expanded.
  - Done: `undefined-doc-name`, silent when the resource or one it depends on
    or imports from has escrow files (corpus A's tgiann-core declares
    `ChangeClotheData` in an escrow file). 128 hits on the five corpora, all
    read: ox_inventory / ox_target types their releases do not ship
    (`inventory`, `OxServerItem`, `OxTargetBoxZone`, ...), Qbox's `Source` in a
    server without qbx_core, a type from prp-minigames that is not installed,
    descriptions written where the type goes (esx_license's
    `---@param licenseType license type`), `func(t: Item)` for `fun(...)`.
  - Done: the type diagnostics, on a compatibility check after LuaLS's
    `vm.canCastType` (`Infer::cast`: nil is not checked, as with
    `Lua.type.weakNilCheck`; `unknown` anywhere keeps a rule silent; integer and
    number mix; a class and a table fit each other): `param-type-mismatch`,
    `assign-type-mismatch`, `cast-local-type`, `return-type-mismatch`,
    `missing-fields`, `need-check-nil`, `undefined-field`, plus
    `missing-parameter` / `redundant-parameter` across the workspace,
    `missing-return` / `missing-return-value` / `redundant-return-value`,
    `discard-returns`, `duplicate-set-field`, `close-non-object`,
    `newfield-call`, `undefined-doc-class`, `circle-doc-class`,
    `duplicate-doc-alias`. Each is narrower than LuaLS where the inference
    would guess (RULES.md lists every deviation): `undefined-field` on
    classes this file alone declares or only other readable files declare,
    values the flow may have narrowed (`a or b`, names unless a doc types
    them and none of their members fits) left alone,
    upvalues not followed. LuaLS's `test/diagnostics` (537 cases, each run
    with the LuaLS switches its test sets, `crates/ide/tests/luals_diags.rs`):
    529 pass by default and all 537 with `cfx.lualsCompat` on (the
    deliberate deviations below, LuaLS's behaviour behind one switch: nil
    checked as LuaLS does, a local typed by its first value, `unpack`
    deprecated, empty bodies, every unknown `---@diagnostic` code); the Lua
    5.5 `global` case is not scored (CfxLua is 5.4). Over the five corpora the
    new rules give 440 hits (194 `redundant-parameter`, 86
    `missing-parameter`, 52 `missing-return-value`, 32 `duplicate-set-field`,
    31 `need-check-nil`, the rest under 20 each), read in buckets by cause,
    every hit of the rarer rules read (`need-check-nil`: 18 where the doc
    allows nil and nothing checks it, 13 behind a flag variable or a
    `#(x or {})` loop, the known gaps); they include real bugs
    (a `---@return boolean` function with no final return, calls with more
    arguments than the function takes, a number passed to a `---@param`
    string, a field ESX's own progress bar reads but its class does not
    declare).
  - Done: the rest of LuaLS's diagnostic codes: `inject-field`, `invisible`,
    `cast-type-mismatch`, `global-in-nil-env`, `undefined-env-child`,
    `different-requires`, and off by default as in LuaLS `await-in-sync`,
    `not-yieldable`, `incomplete-signature-doc`, `missing-global-doc`,
    `missing-local-export-doc`, `global-element`, `no-unknown` (a configured
    severity or `diagnostics.neededFileStatus` turns them on). Also off by
    default: `name-style-check` (`Lua.nameStyle.config`), `spell-check` (LuaLS's
    two dictionaries, `Lua.spell.dict`, quick fixes) and `codestyle-check` (the
    formatter run in EmmyLuaCodeStyle's diagnostic mode, with the file's
    `.editorconfig`); on 158 server files all three give LuaLS 3.19.2's
    findings (9,862 of them, with and without a name-style config), the one
    difference the end column of "must end with new line". `codestyle-check`
    was also compared on 42 of those files under four more `.editorconfig`s
    (tabs, 2 and 3 space indent, both quote styles, the three semicolon modes,
    call parentheses `always` and `remove`, `insert_final_newline = false`):
    4,531 to 7,819 findings each, same as LuaLS but for that end column; the
    run found one difference, fixed: LuaLS keeps only the first finding of a
    code at one place (`mark[result.start]`), which now holds for every code.
    `diagnostics.groupSeverity` / `groupFileStatus` work with LuaLS's groups
    and precedence. `unnecessary-assert` too, which LuaLS 3.19.2 has but does
    not register; ours only flags values the code fixes (literals, table and
    function expressions, library functions present on the file's side and
    in Lua 5.4), because LuaLS's type-based version flags guarded lookups and
    `---@param` checks (on the test servers: 113 findings, all of the
    `local lower = assert(string.lower)` kind, in menuv). `deprecated` also
    sees the file's own `---@deprecated` definitions and marks `T.x` / `T:f` whole, as
    LuaLS does. `inject-field` takes the object's type where it is written
    (`x = x or {}` makes it `C|table`, which takes anything). Over the five
    corpora: 19 hits, all fields ox_inventory and ox_target write that their
    classes do not declare. LuaLS 3.19.2 (`neededFileStatus` `Any!`) on the
    same resources gives 17 of them and about 80 more; ours stays narrower
    (one class per file, no shapes guessed).
  - Done: LuaLS's hover and completion cases
    (`crates/ide/tests/luals_assist.rs`, extracted by
    `tools/extract_luals_cases.lua`), with a list of passing cases. Hover moved
    to LuaLS's layout: `function f(a: any)` plus `  -> T` return lines,
    `local x: T = literal`, loop variables as locals, `(parameter) a: any`, a
    constructor's fields in source order or a class's `---@field`s by name (50
    at most); 25 -> 75 of 190 cases exact, 66 -> 92 of 140 on the type alone.
    Completion: 54 of 207 (CFX natives dropped from our list, LuaLS's call
    snippets from its); `s:` on a string offers the string library, nothing
    while naming a parameter. The rest is LuaLS-specific: word completion
    (`Text`), its item kinds (`Enum`, `Property`), snippets, string enum
    arguments.
  - Done: completion 54 -> 207 of 207 (`crates/ide/src/doc_complete.rs` and
    `assist.rs`): LuaLS's fuzzy `matchKey`, its item kinds (a global or field
    given a literal is `Enum`, a function `Function`, one only read here
    `Text`, table keys `Property`, values `EnumMember`), word completion
    (`showWord`: `Fallback` in the editor as LuaLS ships it, `Enable` in the
    harness as its tests run), doc comments (tags, types, `@param` names,
    `@cast` locals, `@diagnostic` modes and codes, `@operator`, the `---`
    function snippet), literal values and table keys a position takes
    (`---@alias`, `---@enum`, `---|` lines, overloads, class `---@overload`s,
    `` `T` `` generics bound from a string), the trigger rules (after `(`,
    `,`, `{`, `#`, `@`, `|` or a space only those values), `continue`, the
    `do` of a `while` / `for`, names with non-ASCII characters (read with a
    `UNICODE_NAME` error, as LuaLS does). How the harness scores: snippets and
    LuaLS's `function` call snippets are dropped on both sides (ours are
    written for CfxLua), globals score as `Field`, the trigger is the
    character before the cursor as in LuaLS's tests. Two of the three cases
    run with a switch are scored too (`runtime.version` and `unicodeName`
    only change the `textEdit`): 209 of 209. Not scored: the `callSnippet`
    case (it lists only a call snippet, which is left out on both sides),
    LuaLS's `ContinueTyping` follow-up requests and its `<function>`
    placeholder items. A completion in a 1 MB data table costs about 25 ms; the
    re-parse with a probe name runs only where a typed value is asked for.
  - Done: hover 75 -> 184 of 184 scored cases exact (`crates/ide/src/types/hover.rs`,
    `consts.rs`): LuaLS's titles (`(global)`, `(field)`, `(upvalue)`,
    `(self)`, `(method)`), literal values (`= 1|2`, escapes, `0xff` as `255`,
    constants folded through operators and calls), table shapes sorted as
    LuaLS sorts them (50 at most, `...(+n)`), fields reached through
    `setmetatable` and `__index`, library signatures with their doc types and
    aliases expanded, a library table global with its members, `require` of a
    library module, string types with the quote they were written with,
    union members in LuaLS's order, `{...}` as an array of the vararg type,
    `---@vararg`, `---@param` above a `for`, a `---@type` at the end of the
    line, `---|` lines under a `---@type`, names inside doc comments
    (`(class) A`, `(enum) A`, `(alias) A Expand to T`, `---@see A.x`), the
    `function` keyword, a method of a string value (`('x'):sub`), and a call
    that only an `---@overload` fits (`local f: fun(x: number):number`). Not
    scored, with their reason in `HOVER_NOT_SCORED`: 29, 30 and 107 (LuaLS's
    Chinese locale text), 40 and 43 (CfxLua's `utf8` has `strcmputf8i` and
    `strlenutf8`), 58 (`_G` holds the natives in FiveM), 191 (Lua 5.5 named
    vararg), 192 (Lua 5.5 `global *`), 139 (LuaLS reads `//` as a comment
    under `runtime.nonstandardSymbol`; in CfxLua `1 // 2` is floor division,
    0). Case 140 runs with `Lua.hover.expandAlias` off, which the server reads
    from the client's settings (`local uri: uri` instead of `string`).
  - Done: inference 374 -> 397: `---@overload` resolution by argument count and
    types (literals compared as literals), a parameter without `---@param`
    typed from its overloads, an overriding method's parameters from the class
    or a parent (depth-bounded), `C:new()` on `function C.new(self)` binding
    `---@param self T`, a function returned under `---@return fun(...)`, a
    function in a `---@type {[integer]: fun}` constructor, `...` under
    `---@param ... T`. No change on the corpora.
  - Done: inference 397 -> 408: a `---@cast` standing alone between blank
    lines, `local x ---@type T` on one line, `a and b` / `a or b` as LuaLS
    types them (`b` plus what of `a` is falsy; what of `a` is truthy plus `b`),
    `true` / `false` locals never written again read as their value. On the
    corpora two new `param-type-mismatch` hits, both real (a `table<string, _>`
    key passed as a `number`, a value that may be `false` passed on).
  - Done: inference 408 -> 414: the falsy side narrows (`if not x`, the
    `else` of `if x`, `x == nil`, `not x and x`), a truthy `boolean` is
    `true`, a `type(x)` test inside `a and b` narrows. On the corpora one
    `param-type-mismatch` false alarm gone (`x ~= nil and type(x) == 'number'`).
  - Done: inference 414 -> 608 of 608: values past a call's last `---@return`
    (`unknown`, `unknown|nil` when another `return` is fixed), operators of
    generic classes (`Box<string>`, open `<T>` on a bare generic class, an
    operand taking a subclass), `stringlib` members on string values, overload
    choice (by argument types and literals, method overloads through the
    object, a method written twice chosen by its arguments), generics bound
    through returned `fun`s, callbacks and functions passed by name, a
    `list<T>` return carrying its parent table, members written onto a class
    table seen through an instance (all writes of an `a.b.c` path, `function
    a.b.c()`, the class variable), discriminated unions (`obj.type == 'a'`),
    nil comparisons splitting `T|nil`, contradictions (`not x and x`),
    `x or error()`, `os.exit` / `error` leaving a branch, `---@cast` on
    globals and `+?`, `(partial)` aliases, the alias view as LuaLS shows it
    (`Lua.hover.expandAlias`), union print order, `---@type _`, and
    `Lua.runtime.special` (a name standing for `assert`, `error`, `os.exit`,
    `type`, `setmetatable`, `pcall`, `xpcall`, `rawset` or `require`; read from
    `.luarc.json` and the client's settings, used by the diagnostics and hover). No `+` / `-` line on the five corpora at the end.
  - Done: `Lua.doc.privateName` / `protectedName` globs for `invisible`, from
    `.luarc.json` or the client's settings, on `---@field`s and on the class's
    own table fields (LuaLS fixtures 6-9 give the same results through the
    CLI; the diagnostic harness does not score cases with settings), and
    with `Lua.doc.regengine` `lua` as Lua patterns (`string.find`; a port of
    `lstrlib.c`'s matcher, `ide/src/luapat.rs`; fixture 10 in a unit test).
  - Done: `package` visibility across files, as LuaLS's `vm.isVisible`
    compares them: a `---@field package` field, a field written on the class
    under `---@package`, or one named by `Lua.doc.packageName`, used from a
    file other than the one declaring the class, reports `invisible` (`Field
    `x` can only be accessed in same file ...`).
- [x] **6. FiveM layer:** `fxmanifest.lua` resource model, client / server / shared
  sides, natives, exports, events, resource-scoped types (below), escrow files
  skipped.
  - Natives and runtime globals come from overextended/fivem-lls-addon (MIT,
    regenerated weekly): `library/natives/**` carries a `client` / `server` tag
    per native (for wrong-side calls), `library/runtime/*.lua` types `Citizen`,
    `exports`, events, `json`, `msgpack`, `promise`, vectors and the manifest
    directives.
  - Done: manifest reader (sides, `files`, globs incl. `**`, `@res/file` imports,
    dynamic manifests detected), workspace model (`crates/ide/src/workspace.rs`:
    every resource under the workspace folders, escrow files, per-file side, game
    and visible globals, updated on change, delete and manifest edits), side-aware
    native checks, the sandbox rules and the ox_lib suggestions.
  - Done: the workspace API index (`crates/ide/src/api.rs`, `workspace/query.rs`).
    Each file keeps a summary of what it defines: globals, file-level locals,
    table fields, function signatures, the module's return, exports (`exports()`
    calls, manifest `export` entries, `for k, v in pairs(T) do exports(k, v)`,
    wrappers registering `__cfx_export_<res>_%s`), events and leading doc
    comments. A query follows these across files and resources under a step
    budget: `exports.res:Name()` through `provide`, values returned by exports,
    `require`d modules, ox_lib's lazily loaded `lib` modules. It feeds completion,
    hover, signature help and go-to-definition, the export / deprecation /
    framework rules and the MCP `exports` / `members` / `events` tools. Literal
    exports of JavaScript scripts are read too; a resource with a computed
    JavaScript export or a .NET script counts as not fully known.
  - Done: event names (completion inside event calls, definition from a trigger
    to its handlers and back, references), fxmanifest.lua checked against the
    disk.
  - Measured: corpus A `check` 2.2 s and about 140 MB peak (1.8 s and 117 MB before the
    rules; 66 MB before the index); editor features at every 20th `.` / `:` of
    corpus A, 19,336 positions, slowest 83 ms. After the type layer (2026-11-17,
    warm, against the commit before it): corpus A `check` 2.8-3.3 s either way;
    the slowest editor position is still `exports["tgiann-phone"]:` in
    tgiann-realparking (152 exports): complete + hover + definition about
    85 ms in both builds, 79-138 ms in gate runs depending on machine load, so
    the 100 ms line is not met there every run. After the inference work of
    2026-11-19, interleaved with the v1.0.0 build: corpus A `check` 3.7-3.9 s in
    both (the machine is slower than in the earlier lines), gate slowest 96 ms
    at the same position. With inference at 608 of 608 (2026-11-19,
    interleaved with the v1.0.0 build, three runs each over the whole test
    server): `check` 3.04-3.09 s against 2.72-2.86 s for v1.0.0; gate 0 bad,
    slowest editor position 82 ms (the same one), slowest inlay window 60 ms.
  - Checked against: corpus A (Qbox: qbx_core 1.23 with its qb bridge, ox_lib 3.39),
    corpus B (qb-core). ESX: see the ESX Legacy 1.12.4 / 1.13.4 check below.
  - Done: `fivem/net-event-same-side` (a server net event that only server code
    fires). On the corpus it found `esx_license:addLicense` in ESX's own addons
    (any client can grant itself a licence), Discord-log events and framework
    `PlayerLoaded` handlers clients can send.
  - Checked against ESX Legacy 1.12.4 and 1.13.4 (two test servers): `ESX` from
    `exports.es_extended:getSharedObject()` / `@es_extended/imports.lua`
    completes per side; exports registered through tgiann-core's `Export`
    (both first-letter casings) and minified JavaScript with an aliased `exports`
    are handled.
  - Done: `esx/shared-object-event` (Information): `TriggerEvent('esx:getSharedObject', cb)`
    when the workspace's `es_extended` exports `getSharedObject`. Both versions
    still answer the event; 1.12.4 prints a warning on every use. Two hits on
    an ESX Legacy corpus (tgiann-sellnpc, dpemotes).
  - Done: `fivem/unchecked-net-arg` (Warning): a server net handler passing a
    parameter it never read before into `addMoney`, `addAccountMoney`,
    `addInventoryItem`, `AddItem`, `setJob` and the like. 23 hits on the five
    corpora, read one by one: most are item names and amounts the client
    chooses (`tgiann-chair:give-chair`, `opod-artHeist:GiveInventoryItem`,
    `zeu:rcCarAl`), `qb-admin:giveWeapon` with no permission check, a stash
    deposit that adds any weapon and count the client names before removing
    it from the player (`tgiann-stashhouse:putStockItems`), item metadata from
    the client. Where something is checked first (an item removed, a distance
    to the heist), the item name or the count still comes from the client;
    an unused `key` parameter checks nothing. `setJob`'s duty flag
    (codem-phone) is no longer reported. `fivem/source-65535` and
    `fivem/client-net-no-source-check` not adopted (reasons in RULES.md).
  - Done: `perf/closure-in-loop` (Hint; a closure given to a Lua library
    function in a loop that never waits, capturing nothing of the loop: 10
    hits, all `table.sort` / `pcall` comparators) and `perf/global-in-loop`
    (off: about 700 hits per server, mostly loops that run once).
  - Done: resource-scoped types. A class is looked up in the file's own
    resource, then in the resources its manifest names (`dependency`, `@res/`
    imports), then in the whole workspace; two resources declaring the same
    `Config` no longer mix. Globals were already per resource and side.
  - Done: aliases across files. A file's `---@alias` and `---@enum` types are
    kept in its summary; the type diagnostics of a file see those of the other
    files of its resource and of the resources its manifest names (the file's
    own of the same name win). On the corpora this adds one real finding, twice
    (two copies of tgiann-bank): a payload typed `businessName:
    BankHistoryText` (`string | table<string, string>`) passed to a handler
    whose doc says `businessName: string`.
- [x] **7. Rest of LuaLS + release:** code actions, inlay hints, workspace
  diagnostics, `.luarc.json` and `Lua.*` settings compatibility, CLI `check`,
  GitHub Action (SARIF), GitHub release, VS Code Marketplace (publisher `tgiann`,
  owner decision).
  - Done: quick fixes and "disable for this line / file" code actions;
    `.luarc.json` / `.luarc.jsonc` and `Lua.diagnostics` (`enable`, `disable`,
    `severity`, `globals`, flat or nested keys); `---@diagnostic` comments.
  - Done: `cfx-lua-ls check <paths>` with `--format text|json|sarif`, `--level`,
    `--fail-on`, `--fix`, `--all-files`. corpus A (3,922 files, 404 resources) in
    1.1-1.6 s and about 65 MB peak; LuaLS needs 33 s and 1 GB on a sixth of it, but
    it also infers types; with the type layer done, corpus A's `check` takes
    3.7-3.9 s (phase 6).
  - Done: `cfx-lua-ls mcp`, a Model Context Protocol server (stdio) for AI
    agents: `check` (diagnostics of a path or unsaved text, with fixed text),
    `lint_snippet` (code before it is written to a file), `native` (look up or
    search natives with side and docs), `rules`, `resource_info`, and over a
    folder of resources `exports`, `members`, `events`.
  - Done: workspace symbols (globals, their fields, exports, event handlers;
    fuzzy), the MCP `symbols` tool, exports in `resource_info`, and a kept MCP
    workspace: a folder scanned once is refreshed from file sizes and times
    (corpus A: first call 1.2 s, later ones about 0.27 s, most of it listing the
    folder).
  - Done: inlay hints (parameter names of natives, library, file and workspace
    functions; the type of a local whose value does not show it), off unless
    `Lua.hint.enable`, as in LuaLS; `Lua.hint.paramName: "Disable"` leaves the
    names out; the VS Code extension sends `Lua.hint`, and the server asks the
    client to fetch hints again when it changes. Labels drop `unknown`, skip
    unbound generics and show long table shapes as `table`; parameter names
    line up for `obj:f()` on `function obj.f(self, a)` and the reverse.
    Questions to the workspace stop after 40 ms per request (so a request
    near the limit may show a hint more or less from one run to the next).
    Gate, a 4 KB window at a time: corpus A 163,935 hints, slowest window 62 ms;
    ESX 1.12.4 184,522, slowest 85-149 ms by machine load (the 149 ms window,
    tgiann-phone-apps arcade, measures 44-66 ms alone); ESX 1.13.4 32,605,
    slowest 34 ms.
  - Done: `.github/workflows/ci.yml` (tests and clippy on
    Linux and Windows, the extension's type check and build);
    `.github/workflows/release.yml` (release-please; on a release, the server
    for Windows x64, Linux x64 and macOS arm64 / x64 attached to the GitHub
    release, a VS Code extension per platform with the server inside, and the
    Marketplace upload through Trusted Publishing); `action.yml`, the
    repository as an action (downloads a release, runs `check`, uploads SARIF
    to code scanning, fails at `fail-on`).
  - Done: the repository is pushed (private, a fresh history without local
    paths) and v1.0.0 is released: the server for the four targets and a
    `.vsix` per platform on the GitHub release; CI runs on every push.
  - Marketplace: the `tgiann` publisher has a Trusted Publishing policy for
    this repository and `release.yml`; the release workflow's `publish` job
    sends each platform's `.vsix` with `vsce publish --oidc` (vsce 4.1.1), so
    no token is stored (first upload: v1.1.0). Azure DevOps global PATs, the
    earlier `VSCE_PAT` route, are being retired. The same job sends them to
    Open VSX (Cursor, VSCodium, Windsurf) with `ovsx publish
    --trusted-publishing`; Open VSX trusts a publisher only for an extension
    that already exists, so its first version is uploaded once by hand with a
    token.
  - Done: ai-lib (ai-core's library). `aiLib.` lists the modules of the
    file's side (`lua/<side>/<name>.lua`, else `lua/shared/`), `ai/wrong-side`
    reports a module of the other side, `ai/cache-*` point at `aiLib.cache`
    (ox_lib's `cache` rules stay off in those files), `aiLib.onClientEvent` /
    `onClientCallback` handlers take the sender first (unchecked-net-arg and
    the argument count skip it), and callbacks join the event index as
    `aicore:cb:<name>` (completion without the prefix, definition).
  - Done: TypeScript resources (`tsconfig.json` or `package.json` beside the
    manifest). A scan of their `.ts` sources (comments, strings, templates and
    regular expressions stepped over; `node_modules`, `dist`, `web` and test
    files skipped; the side from a `client` / `server` / `shared` folder) reads
    `exports(...)`, `registerExport(...)` with its twin casing and
    `provideExport(...)` with the parameters and JSDoc, and the events of
    `onNet` / `emitNet` and the lib's callbacks. Their export list never
    counts as complete (a computed name is not seen), and their events
    silence the argument-count and same-side rules. An edited, new or deleted
    `.ts` file reads its resource's index again (the editor's file watcher,
    the MCP server's disk stamp).
  - Done: each file's manifest side is kept in its entry; matching the
    manifest's globs again for every file of a state was most of a check on
    ai-core (5.5 s to 4.2 s for 1,322 files).
- [x] **8. Game assets:** stream files and the game's own model and animation
  names (owner request, 2026-12-02). Readers written from scratch (see
  `CLAUDE.md`). Each step ships off by default until its check passes.
  - Rule for "does not exist": a diagnostic on correct code is a bug, and most
    servers hold escrow stream files that cannot be read. So a name is known
    from a file name even when the file is encrypted (`my_prop.ydr` proves
    the model, `x@y.ycd` the dict); an unknown clip is reported only when the
    dict's clip list was actually read; an unknown model or dict only as a near
    miss ("did you mean"); and only on literal arguments of natives that take a
    model or an animation, never on a bare `joaat` or back-tick hash.
  - 8a. Container: classify every stream file by its header (`FXAP` escrow,
    `RSC7` with the resource version its type expects, XML, empty, unknown)
    and give the reason it is skipped; `RSC7` sizes from the flags, raw
    deflate with a cap; every offset, count and pointer bounds-checked, no
    panic. Check: a gate over every stream file of corpora A-E plus truncated
    and bit-flipped copies, zero panics.
    Done: crate `cfx-lua-assets` (`open`, `classify`, bounds-checked pointer
    reads), `cargo run --release -p cfx-lua-assets --example assets_gate -- <folders>`.
    The page-size formula matches the inflated length of 56,611 of 56,630
    resources; the other 19 hold a little more data than declared, and the
    declared pages are kept. Corpora A-E: 135,347 files, 62,170 read, 73,072
    escrow, 94 not a resource (zero headers), 3 empty, 8 XML; 435,190 damaged
    copies, 0 panics (28 min with the copies). Every resource has one version
    per type (165 ydr / ydd, 162 yft, 13 ytd, 46 ycd, 43 ybn, 2 ymap / ytyp);
    no Gen9 file in the corpora.
  - 8b. Names: workspace index of stream file names (models, dicts, `ytyp`
    archetypes; file names only at startup, contents on demand); game lists
    generated offline by a `tools/` script from Legacy and Enhanced (their
    union), names only, compressed into the binary; completion and a hover
    that says where a name comes from (game or resource). Check: size of the
    embedded lists, corpus A startup against the 70 MB / 1.2 s baseline.
    Done, behind `Lua.cfx.gameAssets` (on by default):
    `tools/gen_game_names.ps1` writes `crates/assets/data/*.deflate` (Legacy
    then Enhanced into the same folder: 123,747 models, 159,500 archetype
    hashes, 21,533 dicts, 290,693 clips with lengths; 2.1 MB in the binary,
    inflated on first use in 30 ms, about 12 MB once loaded). Archetype
    names in `.ytyp` are hashes only, so a model is known by its `.ydr` /
    `.yft` file name or by the hash of the name written. `ide::assets` finds
    the model / dict / clip arguments of 30 natives and ox_lib calls
    (`joaat` / `GetHashKey` only inside a model argument); the workspace
    indexes `stream/` of every resource by name (corpus A: about 95,000 files,
    +10 MB, no measurable time); completion (stream names first) and hover
    (GTA V / which resource, `(encrypted)` for escrow files, clip length).
    The file watcher and `update_stream` keep the index current; the MCP
    server reads the stream folders again before an asset question
    (`reindex_stream`). MCP tools `asset` (where a model / dict / clip comes from, with LOD and clip facts) and `stream_audit` (8d). On by default since 4efed55 (owner decision).
  - 8c. Clips: `ycd` clip names and durations; the unknown-clip rule above.
    Done (behind `cfx.gameAssets`): `ycd::clips` (layout in its module doc,
    found from known names, hashes and times in real files). Against
    CodeWalker's export of all 9,133 readable `.ycd` of corpora A-E: 13,633
    single and 5,287 list clips, every name, start, end, rate and length
    equal. Some files keep a clip by hash only (no name pointer) and some
    list clips declare length 0 (the longest part is used); the generator
    marks dicts with unnamed clips (`*`, none in the game today). The
    `idle_a:1 / idle_b:10 / idle_c:15` lengths of a game dict were checked
    against their parts (15.03-16.03 s and so on). A stream `.ycd` replaces
    the game's dict of its name; an unreadable one silences the rule.
    `fivem/unknown-anim-clip` (warning; "did you mean", or the sibling dict
    that has the clip), `fivem/unknown-model` and `fivem/unknown-anim-dict`
    (hints, only with a name within two edits). On corpora A-E: 2 findings,
    both real (`RemoveAnimDict('apickup_object')`, and `exit` asked of
    `amb@prop_human_bum_bin@idle_b`, which only has `idle_d`). Gate with page
    damage (`assets_gate`, every 3rd resource): 269,555 damaged copies, 0
    panics, 3.7 min.
    Models widened (2026-12-04): the model positions are the 112 GTA V and
    CFX natives whose model parameter the native library types
    `integer | string` (was 12), plus the ESX, QBCore, ox_lib and
    tgiann-core spawn helpers; backticks count like `joaat`; a hash in a
    table field named like a model is checked. Only completed and hovered: a
    plain string in such a field (on the five corpora 20,675 `model = '...'`
    fields, many not game models), a `GetEntityModel` comparison and the
    natives that ask (`IsVehicleModel`, `IsPedModel`, `IsModelValid`, ...):
    a HUD asking `IsVehicleModel(v, `windsurf`)` is correct on a server
    without that addon, and the first run flagged exactly that (5 of 7
    findings). A number in a model position hovers as the model with that
    hash. Short names (up to four letters) allow one edit, not two (`gtr` was
    offered `fcr`). The asset lints, hover and completion are off in RedM
    resources (they were not gated before). On corpora A-E: 2 new findings,
    `tampa5` and `bimx` in a rental config that spawns them on a server
    without those models; check times unchanged (base and new back to back).
    A config of 1,000 unknown names alone takes 0.27 s (0.07 s without the
    rule): the "did you mean" scan uses a bounded distance (heap for names
    over 128 letters; game dict names reach 102), a character-set filter and
    the game's names indexed by length (7.5 s with the old full distance).
    `.ytyp` archetype names and `vehicles.meta` `modelName` were not added:
    no finding on the corpora depends on them.
  - 8d. Asset facts and stream audit: `ydr` / `yft` / `ydd` (polygons,
    vertices, LODs, embedded textures), `ytd` (texture names, sizes, formats)
    in hover; `stream/*` rules (oversized `ytd`, the same stream file in two
    resources, ...) from the CLI and on request in the editor.
    Done: `ytd::textures` (name, size, format, mip levels) and
    `drawable::{ydr, yft, ydd}` (LOD models, geometries, vertices, indices,
    triangles, shaders, embedded textures), layouts in the module docs. Against
    CodeWalker on every readable file of corpora A-E: 20,341 of 20,342 `.ytd`
    (93,448 textures; the other has a name that is not UTF-8, now read
    lossy), all 10,943 `.ydr` and 813 `.ydd`, 8,461 of 8,462 `.yft` (the
    other has an empty geometry, count 0 in both places, whose vertex data
    pointer is the same as another geometry's; CodeWalker reports that one's
    5,035 vertices for it, ours the file's 0). `read_system`
    inflates the system pages a piece at a time (a 40 MB `.ytd` costs a few
    KB of reading; equal to the whole-file read on all 62,170 files in the
    gate). Model hover adds the stream file's LODs, triangles and embedded
    textures. `stream_audit`: `stream/unreadable`, `stream/oversized`
    (FiveM's 16 MiB warning; sizes equal to the server log on all 274 warned
    files of corpus A still the same; the other warned files are escrow, gone,
    or changed after the log), `stream/duplicate` (one per name;
    information when the sizes match); CLI `cfx-lua-ls stream`, the
    `cfx-lua-ls/streamAudit` request behind "CfxLua: Check Stream Folders"
    (findings in Problems on the stream files), MCP `stream_audit`; results
    cached by size and time. Resources inside another resource's folder are
    left out of the stream index and the audit (FiveM does not start them;
    the server log has no warning for a 32 MiB `.ytd` in one). A version
    GTA V Legacy does not have is a warning (it may be an Enhanced file).
    Corpus A: 40,486 files (21,354 escrow) in 7.1 s, 3.3 s again; 48
    unreadable (45 extracted copies without the header, 2 saved as text, 1
    empty), 275 oversized, 2,180 conflicting and 416 same-size duplicates.
  - 8e. Viewer: a VS Code custom editor fed by the server (no second parser in
    TypeScript): 3D model, `ytd` texture preview, `ycd` clip list with
    durations and bones; an `FXAP` file shows "encrypted, no preview".
    Done: `ydr` / `yft` / `ydd` / `ytd` / `ycd` open in the CfxLua Asset
    Viewer by default (owner request: no "open anyway" for a binary file;
    "Open With" still offers the text editor). The page asks the
    `cfx-lua-ls/assetView` request one part at a time (`info`, `mesh` per LOD,
    `texture` per texture); the extension puts the document's own path on
    every request. Meshes are positions and indices only (WebGL 2, flat
    shading from screen derivatives); textures go to the GPU as they are
    (DXT1/3/5, BC4/5/7; the first mip at most 1024 wide) or as RGBA8 for the
    plain formats, "no preview on this GPU" when the extension is missing.
    The vertex data pointer is `+0x20` of the vertex buffer: `+0x10` is the
    same in most files and null in 179 of 1,559 sampled geometries. Mesh
    reader on corpora A-E (`assets_mesh` example): 21,527 files, 25,190
    drawables, 113,324 geometries, 2 left out (the `pbgjv` empty geometry
    above); the decoded box equals the stored one on 23,376 drawables, lies
    inside it on 510 and goes outside on 1,298 (372 `ydr`, mostly map
    pieces). The outside case is the file's own box: CodeWalker reads the
    same vertices (`cs4_07_glue_02.ydr`: one geometry, the same 4 vertices)
    outside the box the file stores. `media/fixture.html` runs the page in a
    browser with a cube, a checker texture and a clip list. The mesh and
    every texture mip are in the damage gate (gate3: 0 panics).
  - 8f. Playback (owner request): the freemode skeletons (`mp_m` / `mp_f`:
    bone names, ids, parents, rest pose; a few KB, generated by the tools
    script like the name lists) embedded, and `ycd` animation channels
    decoded to play a clip on a stick figure in the viewer. No ped mesh is
    embedded.
    Done: `tools/gen_skeletons.ps1` writes `crates/assets/data/skeletons.txt`
    (128 bones per ped: name, tag, parent, rest translation and rotation;
    24 KB). `anim` (layout in its module doc): the animation map, the
    sequences and their channels (static quaternion / vector / float,
    quantized float, indirect quantized float through a table, quaternions
    with one component rebuilt or stored whole), and FK by bone tag on the
    embedded skeleton. Checks: a Python decoder written first against
    CodeWalker's XML export of 600 sampled stream `.ycd` and one game dict
    (2,030 sequences, every frame): 208,737 quantized, 97,585 indirect,
    30,859 static float and 94,865 static vector channels and 15,086
    quaternion slots equal; of 48,229 static quaternions 389 differ, all in
    `w` only (at most 0.0002 against 0, float rounding where x, y, z are
    nearly unit). The same holds on the 176 sequences whose slot lists end
    before the block does (filler after them) and on the 613 with a coded
    channel (below), whose 16,578 coded slots are left out of the count.
    The Rust decoder agrees with the Python one on 1,416 animations at the
    first, middle and last frame (4,199 frames, within f32 rounding). The game's
    `cellphone@self` `selfie` at frame 10 puts `PH_R_Hand` at (-0.463,
    -0.538, 0.524), the anchor the ped-anim skill measured in game is
    (-0.462, -0.538, 0.525) (`assets_anim` example). Sequences share one
    frame at each joint: of 611 joints in 216 animations, 610 repeat the
    last frame of one sequence as the first of the next and 1 moves by one
    frame step (quaternions compared up to sign, coded ones left out). The
    animation's frame count is the sum with the shared frames counted once
    in 192 of them and the plain sum in 24. A sequence of 0 frames at the end
    of a dict (16 sequences, one dance) declares bits anyway and is skipped.
    The coded float kind (list 6, in 7.6% of files and 2.3% of channels,
    mostly body bone translations and rotations) is second differences in
    blocks of 64 frames, Rice coded (layout in `anim::linear`). The header
    shape came from rage9-re's notes on GTA VI's class 10 (MIT / Apache-2.0,
    documentation only); the GTA V codes differ (one stream, a Rice
    parameter in place of 8 lanes) and were found from the values. All
    16,578 coded channels of the 600 sampled files equal CodeWalker's export
    (each walked by its length word, which ends exactly at the block's frame
    data); the Rust decoder equals the Python one at the first, middle and
    last frame of the 1,416 animations (1,017 samples with a coded channel);
    the selfie anchor above is unchanged. A channel that does not read
    (damage) stays at rest and the viewer counts it.
    The viewer asks `pose` per clip: the server samples the clip at 30 fps
    (at most 450 frames, lower rate for longer clips) and sends the world
    positions of the 55 `SKEL_*` bones plus the line pairs (about 300 KB for
    the longest clip); the page only draws lines and points, with play /
    pause, a frame slider and the orbit camera. A list clip is shown with the
    part that moves the most body bones; a clip with fewer than half of its
    bone tracks on the ped (an object, a door) says so instead of playing.
    Decoder and FK are in the damage gate: every stream file under the test
    servers folder, 254,867 files, 149,139 read, 645,957 damaged copies
    (every 3rd resource), 0 panics, 8.6 min; again with the coded kind
    decoded: the same counts, 0 panics, 8.3 min.

- [x] **9. Typed CfxLua (`.tlua`):** removed 2026-12-21 (owner decision): plain
  `.lua` with `"cfx.strict": "full"` replaces it; what it added that `.lua` can
  use moved over (the strict profile, `---@event` / `---@state` / `---@export`,
  `--@as T`, `table-shape`, `implicit-any`, `missing-return-type`). The notes
  below are its history. CfxLua with inline LuaCATS types, erased by
  `cfx-lua-ls build` to line-preserving CfxLua, checked by the engine under a
  strict profile (spec: `docs/TLUA.md`). Steps T0-T6 there.
  - [x] T0: spec, tag histogram of the tgiann pack, contextual-word collisions
    over corpora A-E, trial set; owner decisions recorded (2026-12-12).
  - [x] T1: `parse_tlua` (the same parser, types as syntax nodes; `>>` / `>=` /
    `>>=` closing a generic list are cut), `erase` (the build), `cfx-lua-ls
    build` / `watch` (2026-12-12).
    - Check: superset, every `.lua` of corpora A-E (15,873 files) read as
      `.tlua` gives the same tree and errors and builds to itself: 0
      differences. The build at scale: `: any` after every local name,
      parameter and parameter list of the 15,690 files without errors
      (377,226 annotations) builds back to each file: 0 differences. Erasure
      fixtures (`tlua_tests.rs`) compare the built file's tree with the
      source's minus the type nodes, line of every token included.
  - [x] T2: `check` and the language server read `.tlua` (`x.tlua` takes the
    manifest entry of `x.lua`, the built `.lua` is not indexed); inline types
    lower to the tags `---@` comments give; type names get hover, definition,
    references, rename, completion and colours as comment ones do (2026-12-12).
    - Check: an LSP test gives a comment type name and an inline one the same
      hover, definition, references, rename and completion; the `gate`
      example asks definition, hover and references at each `.tlua` type
      name (88 in the trial scripts and their libraries: none bad, every
      name without a declaration a builtin, a generic or `vector3`;
      definition + hover at most 3 ms, they read the editor's tree;
      references of `vector3` 240 ms, as in a comment).
    - Check: `.lua` output of corpora A and D byte-identical; corpus D as
      typed `.tlua` gives the plain diagnostics but for what `any` silences;
      trial: `tgiann-ped-scale` written in `.tlua` (branch `tlua-trial` of its
      repo, merged into its main 2026-12-13) checks clean and builds to the
      same code.
    - Speed, measured 2026-12-12 at one position of a 150 KB file
      (`NativeUI.lua`, 3,942 lines) with every local and parameter `any` and
      every function `...`: signature help 17 ms plain, 50 ms with the same
      types as `---@` comments, 80 ms as inline types; hover 51 / 90 / 110
      ms. Most of it is the typed path, which comments pay too; the 30 ms
      `.tlua` adds on top is not explained (computing the inline tags is not
      it: computed and dropped, the time is that of no tags). Left as is
      (2026-12-13): it is the worst case, a 150 KB file with every local and
      parameter typed, and the editor gate stays under 100 ms (88.9 ms).
      Plain `.lua`: `check` on A, 5 runs each, median 9.3 s before T2 and
      9.8 s after on a busy machine; measured again on a quiet one
      (2026-12-13, a test server's `[tgiann]`, 3,779 files, `--all-files --level
      warning`, 5 alternating runs, medians): 9.70 s before T2 (30cdc06),
      10.14 s after (f130c1e, +4.5 %), 8.74 s on 1.18.0 (0faebef).
    - Trials: `tgiann-exit-sleeping` and `tgiann-siren-control` too
      (branch `tlua-trial` of each, merged into main 2026-12-13): the same code built, the
      same diagnostics. Injected errors: 7 of 7 and 4 of 5 caught, the same
      in `.tlua` and in the `---@` `.lua` (the fifth reads `config`, which
      no doc types), after the field fixes below.
    - Field fixes (2026-12-12), found by the trials, LuaLS's behaviour each
      (checked with the reference binary): a computed write (`t[k] = v`)
      hides a field only on values of the type it writes on, not in the
      whole file; a union none of whose classes has the field is reported
      without `cfx.strict`; a field write is checked against a class of
      any file (`assign-type-mismatch`); `self.x = v` in a method of
      another file makes `x` known on the object. `inject-field` and
      `invisible` get their own flow budget (typing every field read of a
      large file exhausted the shared one: ox_inventory lost 16
      `inject-field`). Corpora A-E against the build before: 7 more
      warnings, all of them LuaLS's too (`ox_target` x6, `npc-life`
      `noGain`); time +3 % on A, +6 % on D, +10 % on `ox_inventory`.
      With `--strict`: 34 more over A-E, none removed: the strict union
      rule (a field some members lack, `menuv` `Menu|string` narrowed by its
      own `Typeof`), `any?` into a class field of another file, and
      declared types the code does not keep (`tgiann-nails` `NailsZone?`
      into `NailsZone`, `ox_lib` a function into `__index: table`): what
      files without a computed write got before.
  - [x] T3: strict profile and contextual typing built (2026-12-12; closed
    2026-12-13, every item below ticked): the
    profile per `.tlua` file (`for_file`), `implicit-any`, callback parameter
    types from library overloads and generics, native callbacks, plugins
    (`callback_type`) and optional / union `fun` fields. 2026-12-13:
    `---@diagnostic expect-error` with `unused-expect-error`, run on all of a
    file's diagnostics (`expect_errors` in `lint_file`); `build` / `watch`
    stop on strict errors, checked against the path's server
    (`server.cfg`) or `--root` with the settings of the nearest
    `.luarc.json`, and print the silenced count; `runtime.version` read by
    `build`; `watch` builds every `.tlua` again on any change under its
    paths (`.lua` too). Interface rules: a function's own signature against
    the `fun` its place gives (`signature_mismatch`: a method against its
    member, a value against its local / field / table field / argument;
    `.tlua` and `cfx.strict`), `X.f = function` typed by the field as LuaLS
    does, `inject-field` on an `(exact)` class or interface of another file
    (LuaLS too) with a `.tlua` wording.
    - Check: `function_signature_against_its_target` (6 positives, 6 fitting
      shapes, `.lua` silent, `cfx.strict` `x?: T` against `T?`),
      `field_written_with_a_function_types_its_parameters`; A-E default and
      `--strict` unchanged before the cross-file `(exact)` change (the first
      draft gave 2 on Qbox locale methods, `x?: T` not taking nil: fixed);
      rerun after it on the closing list.
    - Check: `expect_error_silences_the_next_line` (used, other code, stale),
      `strict_errors_stop_the_build` (server root, `@dep` file, silenced
      count, `nostrict`), `watch_rebuilds_what_another_file_breaks_and_mends`; a trial copy built against a test server gives the
      2 findings of the full-server check, in 2.4 s.
    - Check: rule tests with negative cases (`tlua_strict_profile`,
      `tlua_implicit_any`, `tlua_context_types_callbacks`); trial run 31 to
      12 findings, every one read (TLUA.md); corpora A and D as `.lua`
      unchanged but one LuaLS-confirmed warning on A.
    - LuaLS parity fixes found on the way, each checked with the reference
      binary: `---@param` above a function in a table field wins over the
      field type of the table's class (a subclass parameter gave false
      `undefined-field`); a parameter typed only by its context takes any
      value in plain `.lua` (no `cast-local-type`), with `cfx.strict` too.
    - Generics of another file (2026-12-12, LuaLS's behaviour, checked
      with the reference binary): a `---@generic T` of another file's
      function reaches the caller as `<T>` and binds from the arguments
      (`Ident(5)` is an integer); a function written `C.new(class)` and
      called `obj:new()` (ox_lib's `Class`), in this file or another, binds
      the generic its first parameter names to the receiver; a class of
      this file finds a method on a parent of another file. Corpora: A
      unchanged, D 3 warnings more, all LuaLS's too (`tgiann-okey` passes
      `"info"` where its own doc says `"primary"|"success"|"error"`); time
      unchanged (D 16-18 s, before and after).
    - With `cfx.strict`, against the build before T3, over A-E: 337
      `no-unknown` gone (locals a callback's context now types), 25 added:
      12 `assign-type-mismatch` / `param-type-mismatch` of strict nil
      (`nil|integer` into `integer`, a value now typed from its callback),
      6 `undefined-field` of the strict union rule (`menuv`'s `t: Menu|string`
      now bound from the field's own `---@param`), the rest as in default
      mode. Default mode: 6 more over A-E, each LuaLS's (`tgiann-okey` x3,
      `tgiann-supplyruns`) or LuaLS's rule (`tgiann-core` writes `'info'`
      into a parameter its doc types `"primary"|"success"|"error"`; an old
      `tgiann-ped-scale` passes `playerJoining`'s first argument, a string
      on docs.fivem.net, where its doc takes a number; the new version
      silences that line).
    - The FiveM event overloads and native callback types were checked
      against docs.fivem.net (event pages, `natives_cfx.json` descriptions
      and examples); events and natives the docs do not give were left
      out (`explosionEvent` and four other OneSync events,
      `RegisterConsoleListener`, `RegisterRawNuiCallback`), and the
      deprecated `rconCommand`.

## Closing list (2026-12-13)

Everything left, in order; each line is done only with the check it names.

- T3 leftovers:
  - [x] Rerun A-E default / `--strict`, the `t2gate` and the trial count after
    `signature_mismatch` and the cross-file `(exact)` `inject-field`: A-E 0
    differences both ways (C's paths aside), `t2gate` as before (A and D
    unchanged, typed 6,538, strict profile +103), 2026-12-13. After G1 and
    G7 (2026-12-13, against those outputs): every changed line is read in
    the G7 note; `t2gate` typed 6,543, added 2, removed 87 (the 50 more are
    the new `inject-field`, which the typed copy's `: any` takes away), strict
    profile +93: the same 93 lines with 722ac83 (T4 + G1) and with G7, so the
    10 fewer came with G1, not attributed line by line (no T4-only binary).
    `check` time A 8.0 s both, D 20.9 s → 21.6 s (alternating, within the
    noise); hot editor gate 88.7 ms (under 100 ms).
  - [x] Inline-typed callbacks in call arguments (2026-12-13): a callback
    written in the call is reported as `param-type-mismatch`
    (`typed_callback_argument_against_its_parameter`: `table.sort`, a
    multi-letter `---@generic`); another file's `---@generic` is bound by
    the other arguments as this file's is
    (`inline_callback_against_another_files_generic`).
  - [x] Workspace test (2026-12-13): `exact_class_of_another_file_takes_no_new_field`
    (`(exact)` class and `.tlua` interface of another file, the `.tlua`
    wording, a `.lua` file without it).
  - [x] `local a, b: T` (2026-12-13): `typed-after-untyped` (error) on a type
    after an untyped local; test `tlua_local_lists`.
  - [x] `local f: fun(): A, B = g` (2026-12-13): `fun-return-local` (warning)
    on a capitalised or built-in-named local after a `fun` type with returns;
    test `tlua_local_lists`.
  - [x] A visible notice when the flow budget runs out (with G4,
    2026-12-13): `flow-budget` (information), once a file, where the first
    check was skipped; tests `flow_budget_is_per_check`.
- [x] T4 `import` / `export` (2026-12-13): parser (`from` and the string on
  the line, as `as`); superset check over A-E 15,873 files, 0 differences
  (no `.lua` reads otherwise, so no collision); the build's rewrites with
  the erasure invariant (`edits_keep_lines`, `modules_build_to_a_registry_table`:
  lines kept, live exports, a multi-line import, `export local function`);
  imported values typed from the module (`tlua_imports_carry_their_types`);
  load order, sides, cycles and 200 locals in the editor and the build; A-E
  default / `--strict` 0 differences. In game on a test server:
  `tgiann-exit-sleeping`'s `SleepDb` exported from `server/database.tlua`
  and imported in `server/main.tlua`: the resource started, a logout wrote
  the sleeping row through it and logging back in deleted it, no script
  error on the server or the client.
- [x] T5 `declare event` / `state` / `export` (2026-12-13): parser
  (`declarations`: the four forms, erased lines kept, the forms that stay
  Lua, a bag that is no bag); workspace test
  `declared_events_states_and_exports` (handler types, values sent checked
  as a call's arguments, count and missing arguments with no handler in the
  workspace, state reads, writes and `:set`, an export against its
  declaration, `undeclared-event` in the strict profile only, a name held
  in a local, `declaration-conflict` at both declarations, the class a
  declaration names seen by a sender); LSP test
  `declared_event_hover_and_definition`; `exported_locals_are_used` (an
  `export local` was `unused-local`, found by the trial; a parameter or loop
  variable inside an exported function still is). Superset over A-E 15,875
  files, 0 differences; A-E default / `--strict` 0 differences. `t2gate`: A
  and D unchanged but armPose (G7), strict profile +141, the 48 more all in
  NativeUI's three copies, which the per-check flow budget (G4) now
  reaches. Trial: the three trial scripts declare their net events, build
  with no code line changed and start on a test server with no script error; in
  game exit-sleeping's logout wrote the sleeping row and login deleted it.
  Injected errors, 7 of 7 found (see TLUA.md "FiveM declarations"); two
  were missed at first and fixed at the root: a `tostring(id)` (values sent
  became a call's arguments) and the same through `local removeEvent =
  '...'` (event names followed through such locals). 6,000 sends, 3,000 of
  them declared: `check` 280 ms against 225 ms without declarations.
- [x] T6 `---@meta` emit, `migrate`, VS Code grammar, formatter on `.tlua`:
  migration check, formatter corpus check. Done 2026-12-13. `migrate`
  dry-run on A-E: 3,738 files, 45,388 tags inline, 14,481 kept, 182 with
  syntax errors skipped, 0 unsafe; B-E migrated for real, `check` before
  and after: 0 added, 0 removed in each (B 30,327, C 24,985, D 6,625, E
  4,348 lines). The first runs found what was fixed at the root: a dotted
  alias, several `---@generic` lines, a description on the next line, an
  alias inside a table constructor and a twice-documented parameter in
  `migrate`; a meta file's `---@tlua` first line (`is_meta`), inline
  generics a comment names, and backtick hashes inside types in the
  checker. A-E default / `--strict` after all of it: 0 differences.
  Formatter (`corpus tlua`) on the 2,141 migrated D and E files: 1 left
  alone, 0 ranges that break a file (10,623 ok, 77 refused); against the
  same files as `.lua`, 4 change again only as `.tlua` (lines the types
  make long enough for the `.lua` formatter's lazy breaks), 0 only as
  `.lua`. It found a `.lua` bug, fixed: a range that grows up to a
  multi-line string's first line lost that line's code (17 files). `check
  --fix`, "Add types", "Generate interface", "Add to interface" and "Add
  the missing members" on `.tlua` (tests `fixes_reach_tlua_files`,
  `tlua_generates_inline_types`, `tlua_interface_quick_fixes`); LSP
  formatting and range formatting (`tlua_documents`). Grammar: 27 samples
  through vscode-textmate (`npm run test:grammar`). Meta files: test
  `tlua_meta_files_stand_for_the_sources` (sources against an escrowed
  copy with only the meta files: the same diagnostics in a server and a
  client user and the resource's own open file, the same export types, a
  meta file written again read again; untyped, function-valued and
  conditional globals, a method, a table export, a computed export name, a
  `declare event`; a `types/*.d.lua` the tool did not write is read on its
  own), LSP test `escrowed_script_read_as_its_meta_file` (definition lands in
  the meta file, a rename edits neither file), and the same by hand with
  the CLI (`escrow_ignore` note, a manifest that loads `types/` refused).
  On the final build: A-E default / `--strict` 0 differences, editor gate
  88.9 ms (under 100 ms, 0 bad), trial scripts' `check` identical to
  3d33c24 (16 lines, all theirs).
- [x] Open gaps G2, G3, G5, G6, G8, G9, each with its probe and test (2026-12-13).
- [x] Doc binding and the last three open gaps, each probed against LuaLS
  3.19.2 with a test (2026-12-14). One resolver, `docbind.rs`, binds a doc
  block's `---@param` and `---@return` lines for the types and the doc lints
  (LuaLS `bindDocWithSources`): to the functions starting on the line after
  the block, at any depth, each `---@param p` once, to the first of them with
  a `p` (tests `doc_params_bind_the_next_line_s_functions`, the audit's
  probes line by line). It replaced three rules that disagreed (the
  argument's block, the statement's first function on any line, the lint's
  first function of the statement); a vararg function takes only
  `---@param ...`. `G = L`, with `L` a local of its own `---@type`, types `G`
  in other files like a `---@type` on `G` (`Def::cast`); a global given a
  documented parameter still is not (LuaLS types it too). What a block makes
  its variable is one answer, `luacats::own`: a `---@type` after the last
  `---@class` makes a value of that type (a reference), not the class's
  table, and of stacked `---@class` lines only the last binds the variable,
  for every reader (the index's declarations and class placements, field
  writes, assigned values, path classes, `local` mismatches). `{} --[[@as T]]` asks for T's missing
  fields. On the way: `members_of` opened `(A|B)?` only one level, so
  `x or nil` with `x: (string|false)?` kept `false`. A-E against 1.19.0:
  75 strict `no-unknown` on callback parameters (a block above
  `return function(ctx)` binds too) and 3 strict `cast-local-type` on `T?`
  locals set to nil gone; 12 new findings, each a documented callback
  parameter now checked (LuaLS gives the same where it can resolve the call)
  or one partial row cast `--[[@as Row]]`. `.tlua`: `incomplete-signature-doc`
  reads inline types as the tags (before, a migrated file lost its findings
  on functions whose tags all moved inline, 10 in two `.tlua` scripts, and
  got one on every `return` of a function whose return type moved inline,
  ~1,050 on a 207-file migration). Editor gate 71.4 ms.
- [x] `check` of one resource reads what it imports (2026-12-13). A
  resource checked alone saw no `@ox_lib/init.lua`: a strict `.tlua` file
  had `implicit-any` on callbacks ox_lib types (11 in the three trial
  scripts). `check` (and `build`, `stream`, the MCP tool) now reads the
  resources the checked manifests import or depend on and the paths do not
  hold, from the nearest folder named `resources`, as library: their types
  count, their files are not checked. Test `single_resource_reads_its_imports`
  (without the library the callback is `implicit-any`). A test server's `[tgiann]`:
  670 findings → 78; the 50 a whole-server check gives for those files are
  all among them, the other 28 (`fivem/unknown-export`) were there before;
  11.7 s against 8.74 s, about the time of a whole-server check (12.5 s); `stream` reads only the paths it is given.
- [x] `stream_enhanced/` (2026-12-13): the model index, the file watcher and the
  stream audit read it next to `stream/`. Its files are the Enhanced copies of
  the `stream/` ones: their own resource version (159 for a drawable, against
  165) is not reported, and they are compared for duplicates only with each
  other. Test `stream_enhanced_is_the_enhanced_copy`; on a test server's
  `[tgiann]` (7,953 stream files, 3,271 Enhanced drawables) no version warning,
  the new findings are the duplicates and broken files the `stream/` copies
  already had.
- [x] Long files stay linear (2026-12-17). Three per-item costs grew with the
  file: a token found by offset scanned every child of each level
  (`util::token_at` searches them), a read of a `local function` looked back
  past its own statement to the top of the file, and every read looked back
  over the whole run of statements before it (`scan_back` keeps that look
  back per statement and local, so the next read stops where the one before
  ended; not kept when a read inside ran out of flow budget, or met an
  answer still being worked out or a depth cap:
  `a_look_back_through_an_unfinished_answer_is_not_reused`). Tests
  `documented_functions_of_a_long_file_stay_linear`,
  `calls_of_local_functions_stay_linear`,
  `a_table_filled_field_by_field_stays_linear` (4x the file in under 7x the
  time; 12.9x, 14.6x and 11.7x before) and `tests/token_lookup.rs`. A made-up
  file of 8,000 documented functions: 395 s → 3.7 s (2,000: 36.6 s → 0.9 s).
  Whole server: nothing new or lost in plain mode; in strict mode 46
  `no-unknown` hints on three copies of one menu library's `for _, m in
  pairs(self.Menus)` loops, which the old code also gives with a 100x flow
  budget: they were cut short by the budget before, now the reads fit in it.
  Editor gate on a test server: highest warm median 167 ms (see the open gap
  below; at its slowest positions the code before these three commits takes
  the same time, within run-to-run noise).
- [x] A field read follows the statements before it (2026-12-17). After `if
  type(t.s) == 'table' then t.s = true end`, `t.s` held the table type still,
  and strict mode reported a field set back to `true` as `boolean|Snd` where
  a `boolean` is expected. `Infer::field_flow` walks back from a read of a
  field a doc declares (`---@field`, a shape's key) on a local, when the
  function writes that field before the read: a write narrows the declared
  type to the members the value may be (none: the declared type, the write
  is the mismatch; LuaLS keeps the declared type), an `if` gives each branch
  that falls through with the tests it passed (`t.s == nil` now tests the
  field too). The walk stops at a loop, the function, the local written
  again, or a write it cannot follow; a read in a `while` / `repeat`
  condition keeps the declared type (it runs again after the body and after
  whatever set the field meanwhile: a polling loop), and a statement that
  hands the local to a call (an argument, a method's receiver) starts the
  walk from the declared type there, as the call may set the field. A field
  no doc declares keeps LuaLS's type (the parity cases `common 341`-`344`).
  Tests `a_field_read_follows_the_ifs_before_it`,
  `a_loop_condition_reads_the_fields_its_body_writes`,
  `a_field_handed_to_a_call_is_not_settled_by_writes_before`. Whole server: one
  strict false positive gone, nothing new.
- [x] An answer met while it is still being worked out is not kept by the
  answers worked out through it (2026-12-17). `local mode = Load()`, with
  `Load` reading `mode` through `current()`: `current()` met `mode` still
  open, got `unknown`, and kept it, so after a hover on `mode` a later
  `local j = current()` was `unknown` (asked alone: `string`). Each memo
  (`decls`, `globals`, `exprs`, `bodies`, `pairs`) now opens a level; an
  answer that met an open one at a lower level (or a local whose unseen
  writes are being worked out, `widening`) is kept only until that one
  closes, then dropped, so the next read works it out with what is then
  known; the outer answer itself is kept. Test
  `answers_do_not_depend_on_the_order_they_are_asked` asks every pair of
  names of six cyclic files, plain and strict, and compares each with the
  name asked alone; it fails on the code before, and without the widening
  level (the case of `5615d78`). Whole server: one strict `no-unknown` gone
  (a counter read in a command handler, now inferred).
- [x] A request function the page defines itself is its own files' only
  (2026-12-17). A mock's `const sendNui = ...` left the package's `sendNui`
  out for the whole page, so a file importing it from the package called no
  callback. Now the name is left out only in the file that defines it and
  in the files that take it from there: a named or default import, or a
  re-export between page files or an `export * from` barrel, followed to
  the file it names (`own_binding`, `resolve`: relative, `@/`, `~/`, the
  usual extensions and `index`); a page file that re-exports the package's
  is the package's, and a source the walk cannot read (the package or a
  subpath of it, another npm package, a path alias) is not the page's own:
  a call it cannot place is counted. A file's own `export *` lines bind
  nothing in it.
  Test `nui_callbacks_reached_by_every_request_of_the_page`. Whole server:
  nothing new or lost.
- [x] A payload value read from a global a `---@type` declares is weighed
  (2026-12-17). `volume[k]` of `---@type table<K, number>` `volume = {}`, or
  a typed global itself, was left unchecked as an untyped global; now a
  global whose type a doc gives (this file's `---@type` / `---@class` on a
  statement that sets it, or another file's) counts as doc-typed
  (`declared_global`) in every check that asks `doc_typed_value` (sent
  tables, assignments, parameters, returns, `type()` compares). Tests
  `nui_payload_weighs_declared_globals`,
  `a_typed_global_keeps_the_fields_other_files_write`. Whole server: two
  hints gone, nothing else changed, both
  `number` sent where the page wants `number`.
- [x] A global's field a library plugin types (ox_lib's `cache.serverId`,
  `cache.vehicle`) counts as doc-typed in every check that asks
  `doc_typed_value`, as a `---@type` would (`Infer::system_field`, shared
  with the field's type), where the read takes that type: a script's own
  table of the same name, its field set by the script, keeps its own value.
  The `false` of ox_lib's `cache.vehicle` / `cache.seat` is the literal
  (`DocType::Bool`), as a doc's `false` is: a guard drops it and a send of
  it where a string fits is a mismatch (it was a name no check knew). Whole
  server: four `param-type-mismatch` and one `type/bad-operand` where a
  `cache` handle reaches a native or arithmetic with no guard; one strict
  `no-unknown` gone.
  Test `nui_payload_weighs_fields_a_library_types`.
- A guard on a global's field (`if not cache.vehicle then return end`), the
  `if` branch or `and` right side its condition guards, and a write to it
  narrow its reads, as for the global itself (`FileTypes::global_field_guarded`
  and the shared `global_branches`, the field's marks in `global_marks`; a
  write to the global ends them). A field a system types is set by the
  runtime, which runs only when the script yields: a `Wait`,
  `Citizen.Wait` or `Citizen.Await` in the read's own function between, or
  in a loop around the read, ends the narrowing (one in a function made
  there runs in its own thread; one inside a called function is not seen).
  What the leaving branch of a guard does (a write, a `Wait`) never reaches
  the read; a branch's narrowing stops at a function made in it, and ends at
  a compound write (`G += 1`) as a guard does. Such a field is doc-typed for
  the payload checks when its read starts from the plugin's type, narrowed or
  not, and the file writes neither it nor the global. Whole server: one
  `param-type-mismatch` gone (a handle read after its guard). Tests
  `global_field_guards_narrow`, `nui_payload_weighs_fields_a_library_types`.
  Whole server: two payload hints gone, both a `cache` field the page reads
  as its type; nothing new.
- [x] A native's `BOOL` results follow the Lua bridge the file runs under.
  FiveM's old bridge gives a `BOOL` result as `false` or an integer and a
  `BOOL*` out as 0 / 1; with `use_experimental_fxv2_oal` in an
  `fxmanifest.lua` (any value, FiveM counts the entries; never in
  `__resource.lua`) the typed bridge gives them as booleans, for the natives
  it takes (`isSafeNative` of `codegen_out_native_lua.lua`, ported to
  `tools/gen_native_facts.py` as the `oal` facts with the positions that are
  booleans). A file's bridge is that of the manifests loading it: its own
  script lists and every `@res/file` importer; one no script list names
  (a `files {}` module, ox_lib's `imports/`) or one loaded both ways takes
  `boolean|integer`, so neither `== 1` nor `== true` is reported
  (`NativeBridge`, `Workspace::bridge`, `library::returns_in`, used by the
  call returns, the payload checks and another file's writes). Of several
  natives of one name the call takes the one of the file's game and side
  (`library::function_for`: `GetCurrentPedWeapon` is a client `BOOL` and a
  server Hash, `IsPedOnMount` one of GTA V and one of RedM; before, the
  first one loaded), and the facts are per side; a shared file runs on
  both sides and gets each value of either, `nil` past the shorter list;
  one no script list names runs on one of them, not known which, so a
  value only one side gives is `any` there (`library::returns_for`; test
  `a_native_of_both_sides_in_a_file_of_unknown_side`). Whole server: seven
  `assign-type-mismatch` in ox_lib and three `no-overlap` in an OAL
  resource gone (booleans there); ox_lib's `imports/raycast` returns a
  `boolean|integer` hit, reported in strict only. Tests
  `native_bool_results_follow_the_bridge`,
  `native_bridge_follows_the_manifests_that_load_a_file`,
  `a_global_set_from_a_native_follows_the_writing_files_bridge`,
  `nui_payload_weighs_a_native_by_the_bridge`.
  Hover, signature help, completion and inlay hints build their types from
  the file's game, side and bridge too (`FileCtx::types`), and a native's
  own hover and signature help show its `---@return` as the bridge gives it
  (`Library::signature_in`, `doc_in`); test
  `editor_features_follow_the_bridge`. What the code-writing helpers write
  follows it as well: a function's generated doc, a generated class, the
  `---@field` of an undefined field's fix, a `.tlua` file's meta globals and
  a `.tlua` module's exports (`FileCtx::typed`; every module with exports
  is typed again in its own context, `Workspace::typed_module`; tests
  `written_types_follow_the_bridge`,
  `a_modules_exports_follow_its_native_bridge`,
  `meta_types_a_global_by_the_native_bridge`). The `---@field` fix and a
  meta global's `---@type` write a call's value by its result
  (`FileTypes::written_view`, `value_view`), not the callee's `function`
  (whole server: four meta lines of three `.tlua` scripts change, each to
  the value's type or to none where the result is not known). Two modules that import each other read each
  other's summary, typed without the file's context.
  Under the typed bridge each argument is one parameter of a native it
  takes: a vector given for another type is a `param-type-mismatch`
  (`SetEntityCoords(ped, coords)` passes 0s), a native it leaves to the old
  bridge still spreads one (`library::typed_native`, the facts list every
  native the typed bridge takes; test
  `a_vector_is_not_spread_under_the_typed_bridge`; whole server: none).
  The native's item is picked by the file's game and side, so a native of
  one name on the client and the server is checked too. RedM's natives take facts of their own (`oal <name> rdr3`) from
  `natives_rdr3.lua`, the codegen definitions FiveM builds RedM's typed
  bridge from, and the CFX natives of RedM or of every game; 40 whose library
  function lists other values (the library's RedM signatures come from
  another source) are left out. A file the editor opens before a scan saw it
  takes its resource's bridge at once (`track`; test
  `a_new_file_takes_its_resources_bridge`).
- [x] A global is narrowed by the statements before its read in its
  function, as TypeScript narrows a module variable (a call between does
  not undo it): an `if` whose branch leaves where its condition fails
  (`if not G then return end`, `G == nil`, `not G or X`, `type(G) ~= 'x'`),
  and the last write of a value its declared type holds (`G = 1` in
  `integer?`). Not in a function made after them, nor in a loop that writes
  it; a compound assignment (`G += 1`) ends the narrowing (`global_guarded`,
  `global_written`; `global_test` takes `not` / `and` / `or` and a failing
  test). The statements are found from the global's writes and the `if`
  conditions that read it, so a read costs what they do, not the file's
  length. Tests `global_guards_and_writes_narrow`,
  `reads_of_a_global_stay_linear`. Whole
  server: nothing new or lost; a typed nullable global sent to a NUI page
  after a guard is no longer `G?` in strict mode.
- [x] A `---@type` local or `---@param` another function writes counts as
  doc-typed where the read keeps its declared type (`doc_typed_value`): the
  declared type holds at every read; a narrowing at the read is followed
  when a write in the read's own function always runs before the read (a
  statement before it in a block around it, as for a global), not after a
  write on a branch or in a closure. Test
  `nui_payload_weighs_written_upvalues_by_their_declared_type`.
  Whole server: one payload hint gone (a `---@param string` the page reads
  as `string`), nothing new.
- [x] A field of what a call returns is weighed as the call is: `f().x`,
  and `d.x` of a local set to a call that no code assigns again and whose
  `x` no code writes (`FileTypes::value_field`). Test
  `nui_payload_weighs_fields_of_a_call_result`. Whole server: three payload
  hints gone (fields of a documented `Editable` function's result), nothing
  new.
- [x] The same for a local set to a doc-typed value (`local p =
  config.bar`, then `p.time`): its fields are weighed as the value's are,
  unless code assigns the local again or writes the field. Test
  `nui_payload_weighs_typed_fields_of_a_table_global`.
- [x] The NUI and event payload checks see the global fields a `---@type`
  declares in another file (`config.blacklist`): `SendTypes` carries the
  file's `declared_fields` into its engine, as the lint engine already had.
  Test `nui_payload_weighs_typed_fields_of_a_table_global`. Whole server:
  one payload hint gone, nothing new.
- [x] The editor gate is under 100 ms again (2026-12-17): highest warm
  median 69.8 ms (was 150-167 ms quiet, 231 ms under load). Completion,
  hover, signature help and definition each worked out the open file's
  summary (`api::file_api_full`, ~13 ms on a 4,000-line menu library) for
  the same text; `Workspace::file_overlay` keeps the last one with the file
  and the exact text it is of, so the requests at one position share it and
  any change of the text works it out again. Test
  `file_overlay_follows_the_text`.

## Owner requests (2026-12-18, not started)

Raised by the owner after using `.tlua` in real scripts. The aim stays the
same: a type-safe Lua for FiveM. Nothing below is decided in detail yet; each
item needs a design pass before code.

- [x] **No globals in `.tlua`.** (Done 2026-12-20: `module-global`, error, with `declare global name: T` for a global other code reads; docs/TLUA.md "FiveM declarations".) A `.tlua` file is a module (TypeScript-like
  import / export); declaring a global there must be an error, not allowed.
  Everything a file gives others goes through `export`.
- [x] **Arrays and objects are declared with an instance type.** (Done 2026-12-20: `table-shape`, strict profile, its fix and `migrate --tlua` write the type; docs/TLUA.md "Strict profile".) A table literal
  in `.tlua` gets its type at the declaration (an array or object instance),
  not inferred later from writes. The converters (Lua → `.tlua`) must emit
  that form.
- [x] **A `.lua` built from a `.tlua` is not checked.** (Done 2026-12-20: the workspace already skipped it; an open one and one named to `check` / MCP now report nothing.) When `x.tlua` and `x.lua`
  sit side by side, the `.lua` is build output: skip its diagnostics.
  Example: tgiann-phone `client/admin.lua` reports lib errors (ox_lib not
  defined, …) that belong to the generated file, not to the source.
- [x] **A better module system than exports.** (Answered 2026-12-20: `export` already writes to `__tlua`, private to the resource's Lua state, never to FiveM `exports`; owner chose this "one table" design. docs/TLUA.md "Privacy".) The owner likes the current
  import / require form, but every module is exported, which opens those
  exports to other resources too. Look for a way that keeps modules private
  to the resource and still works under escrow (see the escrow notes in
  [TLUA.md](TLUA.md)).
- [x] **Project folder separate from build output.** (Done 2026-12-20: `src/fxmanifest.tlua` marks a project, `src/x.tlua` builds to `x.lua`, `migrate --project` moves a resource; folder name fixed as `src`; Portal Push must leave `src` out of escrow uploads. docs/TLUA.md "Project layout".) Sources and the built Lua in
  the same folder is still unwelcome. Wanted: a FiveM-shaped project layout,
  e.g. `my-script/<project-name>/` holding all `.tlua` files in their own
  folders, plus an fxmanifest builder; the build writes the Lua to a chosen
  folder (or the parent, the resource root), so the project files stay clean.
- [x] **Ideas to study:** (Done 2026-12-20, summary: Teal requires `global` declarations and builds from `tlconfig.lua` `source_dir` / `build_dir`; Luau leaves a literal table open (unsealed) until its scope ends; Sol makes an undeclared global a compile error. Taken: `declare global`, the `src` layout; the TypeScript table rule over Luau's at the owner's request.) [Teal](https://github.com/teal-language) (typed Lua
  dialect compiling to Lua, records / interfaces / generics, `tl` build
  config), [Sol](https://github.com/emilk/sol) (typed Lua that compiles to
  Lua, strict globals), [Luau](https://github.com/luau-lang/luau) (gradual
  types, `--!strict`, `export type`, `require` by path).

## Open gaps

- A request name the page imports from a workspace package that holds a
  mock is counted as the package's: the walk reads no workspace package, so
  such a mock's calls may hide an uncalled callback. (A `tsconfig` `paths`
  alias is followed since 2026-12-20: `tsconfig.json` and
  `tsconfig.app.json`, their relative `extends`, comments and trailing
  commas; test `nui_callbacks_reached_by_every_request_of_the_page`.)
- [x] A field read after a call that may set it without being given the
  table (2026-12-20): when a closure that captures the local writes the
  field (or a computed key), stores or hands on the table, or the table is
  stored elsewhere (`G = t`, `x.t = t`, `{ t }`, `return t`), a call between
  the write and the read gives the field its declared type again; a closure
  that only reads it changes nothing (test
  `field_read_after_a_call_that_may_set_it`). A-E: no finding changed.

- A global given a documented parameter (`---@param p State`, then `G = p`)
  is not typed in other files; LuaLS types it. Left out on purpose: such a
  global is usually written with other values elsewhere.
- A global another file sets to a constructor is not looped or read by its
  values (`for _, f in ipairs(FILES)` in a file that does not set `FILES`);
  LuaLS types it from every file's writes. Left out on purpose: the
  workspace gives such a global no type, because giving it the constructor's
  shape would report the fields other files add (`undefined-field`,
  `inject-field`); its positional values are not kept in a file's API
  either. 68 `no-unknown` hints on a test server's own scripts.

## Done notes (moved out of the open gaps, 2026-12-13)

These describe finished checks and what they leave out on purpose.

- Strict pass over the tgiann scripts (2026-12-13). Strict false reports
  in `tgiann-lib` and a gap met on the way, each fixed at its root with a test:
  a local that is only nil, tested (`if x`, `x ~= nil`, `if not x then return
  end`), kept `nil` past the test, so `use(x)` was "nil to table" (`truthy`
  and `NonNil` now leave no value, as they did for `false`; LuaLS gives
  `no-unknown` there too, probed); arithmetic took a union operand as
  unknown (`integer|number`, `integer?`; corrected the same day, see the
  review note below);
  `not ok or not res or res.x` after `pcall` kept the error text in `res`
  (the `and` / `or` operand applies what the test says beyond nil under
  `cfx.strict`); and the end of a function that falls off it was an open row
  in the sibling pairing (it returns nothing: `local name, key = f()`, `if
  not name then return end` leaves `key` set). Default mode: no line changes
  on A to E (D loses 14 in `.claude`, see Design decisions). Strict: 322
  lines go (254 `no-unknown`, 50 `param-type-mismatch`, 16 `need-check-nil`,
  1 `cast-local-type`, 1 `undefined-field`; D counted on one source, both
  binaries),
  20 come: 14 `no-unknown` where a narrowed nil leaves no value (LuaLS's),
  6 `need-check-nil` behind `tonumber` / `number|false|nil` values that were
  unknown before (ox_lib cron `day`, rcore `baseCost`). Two other changes
  were tried and dropped: counting a closure's writes at a read in the
  declaring function (LuaLS does not, and a closure only made, not run,
  gave `nil`), and a closure's own later writes.
- Independent review of `feat/tlua` (2026-12-13), each finding reproduced,
  fixed at its root and tested:
  - The build left statements joinable: an erased `declare`, the module line
    and a rewritten import (an empty one too) before a line starting with
    `(` made one call (`print(print)('y')`, run in Lua). They end with `;`
    now (`built_modules_keep_statements_apart`).
  - `x += 1` was not a write: an export so changed was not live (importers
    read a stale copy) and an importer's `count += 1` was not
    `readonly-import`.
  - `import ... from './Utils'` found `utils.tlua` on Windows but wrote the
    key `Utils`, nil at run time: the case must match (as on Linux).
  - A `'` in a resource folder broke the key string (escaped now); the module
    line went before a BOM or `#!` line (now before the first code).
  - `watch` built a file against the old types of one built after it (every
    changed `.tlua` is indexed first); `build` / `migrate` entered dot folders
    (`.claude/worktrees`), now `workspace::skipped_dir`.
  - Arithmetic, measured against LuaLS on 126 operand mixes
    (`arithmetic_types_as_luals_gives_them`): LuaLS reads the trimmed union,
    so a `number` member wins (`integer|number + 1` is `number`), then an
    `integer` one (`integer? + 1`); a literal type (`---@type 1`, `1|2`) is
    neither, so unknown; `//` of two numbers is `integer`. The first fix
    above took any member and literals, which LuaLS does not.
  - The function-end row turned the sibling pairing on where it had been
    off, and the flow did not follow it through `assert(name)`, an
    `if not name then error() end` branch or a `while not name do name, key
    = f() end` loop: those now narrow `key` as `if not name then return end`
    does (`sibling_set_after_assert_error_and_a_rerun_loop`). On the probe
    the default mode reports only the use the code leaves open (`if name
    then ... end` then `key:len()`); LuaLS, which pairs no siblings,
    reports all six uses. An `error()` branch now narrows the tested local
    as LuaLS does (`if type(x) ~= 'number' then error() end`). A loop left
    by `goto` is not such a loop (`name` may still be nil after it).
  - A follow-up review found the module line inserted before the first code
    took over a `---@` block above it; it now starts line 1 (after a BOM
    and a `#!` line).
  - The reported LSP hang (full CPU after 6-9k `.tlua` files in one
    session) is no hang: the reviewer's 8,972-file session (one resource)
    ran to the end on the binaries before and after this round, every
    request answered, memory flat at 84-90 MB, and the reviewer's own
    script finished with 0 errors. The slow requests were the server's own
    work, measured with its CPU time beside the wall time on a set rebuilt
    by the reviewer's recipe (9,190 files: 50 line-deletion variants of 163
    repository sources, 1,040 prefixes of one; not the reviewer's files,
    which were deleted). Opening a file waited 0.4-4 s on `lint_file`, and
    timers per phase put most of it in `ext_calls` and `ext_globals`: each
    lookup of a global walked every file of the Lua state (692 lookups
    times 9,190 files for one open). The cost followed the files sharing
    the state, not the session: 3 ms with 51 files, 43-91 ms in
    `tgiann-npc-life` (678 files, the largest resource of B-E), the same
    open repeated 300 times stayed flat. Fixed at the root: the workspace
    keeps, per global, the files that define it or a field of it or bind a
    class to it (`global_owners`, kept by `insert` / `forget` beside
    `classes`), and a lookup reads only those, plus the edited file's
    overlay; a plugin's lazy fields still get every file. The heavy opens
    went from 1.8-2.5 s to 0.27-0.44 s; A-E at hint level, both modes, no
    line changes; test `global_fields_follow_the_files_that_define_them`.
    What is left per open is the file's own lint and the load order, which
    is read again for the whole resource (25 ms of `tgiann-npc-life`'s
    80 ms, 0.25 s at 9,190 files): kept, as no real resource comes near.
  - A file opened in the editor under another case (`UTILS.tlua` for
    `utils.tlua`, Windows) renamed its module, so `./utils` imports failed:
    a file already indexed keeps the path the disk walk gave it
    (`a_module_opened_in_another_case_keeps_its_name`).
  - Lua 5.1 has no empty statement, so the build's `;` would not parse
    there. That target does not exist here: the tool knows CfxLua 5.4 and
    5.5 only (`LuaVersion`; any other `runtime.version` reads as 5.4), where
    `;` alone is a statement, and `build` parses its own output before
    writing it.
  - Corpora A to E against the binary before these fixes: default mode no
    line changes; strict only 2 `no-unknown` gone in E (`ox_inventory`, the
    `error()` narrowing above).

- G2 (fixed by 2026-12-13, test `class_with_a_parent_of_another_file`). A
  class whose parent another file declares is checked against a basic type
  (`---@class Mgr : OxClass` assigned to an `integer`). A parent declared
  nowhere is `undefined-doc-class` already; the class is then left
  unchecked against basic types, as the parent may be one.
- G3 (fixed 2026-12-13, test `parameters_typed_by_their_context`). A doc
  block right above a function passed as an argument types its parameters
  (the line after the block, `docbind.rs`);
  a declared event's handler gets `undefined-field` on its parameters in
  `.lua` too (the field check gets the declared events in a file that names
  one); a parameter typed by a `fun(...)` it is passed as was already
  checked. Opening the check in more files found a fault it had in every
  file it ran on: `local x = false` then `x and x.y` reported `y` (in D,
  `lumilandemotes` +15 with `--strict` while the declarations reached every
  file). The literal was widened to `boolean`, which `x and` narrows to
  `true`; LuaLS narrows the literal away and reports nothing. Now
  `read_type` narrows the declaration's `false` as the literal and shows
  what is left as `boolean` (test `field_read_behind_a_false_local`, run
  against LuaLS 3.19.2 on the same probe: `x and x.y` silent, `x.y` on a
  `false` or a number reported, by both); hover stays `boolean` (test
  `false_local_hover`).
- G5 (fixed 2026-12-13, test `inline_type_names`). `x as` ending the line
  (before the end of the file or a name or keyword) is a cast with its type
  missing: `MISS_TYPE` at `as` (so `cfx-lua-ls build` fails there instead
  of erasing it; test `casts`), and completion offers types; `x as` newline
  `(y)` stays Lua, a call of `as`. Superset over A-E after it: 15,875
  files, 0 differences.
- G8 (fixed 2026-12-13, test `field_read_after_a_write_in_its_block`). A
  field read takes the last write that always runs before it (a statement of
  a block holding the read, same function) and the writes between them;
  when those give nothing known, every write of the file, as LuaLS reads
  a field (`integer|unknown`, LuaLS case common 336).
- G9 (fixed 2026-12-13, test `inject_field_on_a_returned_shape`). A shape
  any doc gives (a `---@return` read through `pcall` and `ipairs`, this
  file's or another's) takes no new field; a constructor is a `table` and
  takes any. A-E after G2-G9: +2 in A and +6 in B, all `inject-field` on
  shapes a `---@type` or `---@return` gives, each read: fields the code
  adds and the doc lacks (`prompt_prison_escape` `cleanupTimer`,
  `unscrewed`, `lastUnscrewedCount`; prp-bridge `ptfxAsset`, `ptfx`, the
  same file in A and B); C, D, E and every `--strict` run but those 0.
  LuaLS 3.19.2 on the G9 probe gives the same `inject-field` at the same
  place. `check` of A: 8.52 / 8.00 s for 4c84765, 8.54 / 8.44 s after.
  Editor gate on A, the two builds run in turn on a machine with other
  work: 4c84765 87.8, 91.3, 91.6, 92.3, 95.8, 99.9 ms; after 86.4, 88.6,
  90.0, 94.6, 99.1, 100.3, 103.8, 108.8, 111.4 ms (0 bad in every run).
  The gate's highest median swings by 20 ms on this machine. The same
  slowest positions timed call by call inside the gate's own warm loop
  (completion, hover, signature, definition, medians summed over the six
  positions both builds ranked slowest): 516.6 ms before, 513.7 ms after,
  and `at_probe` on all of A at four of them shows no difference either.
  Final, after the last change, the two builds in turn under the same load
  (the game client open): 4c84765 102.3, 90.1, 94.3 ms; after 90.7, 89.5,
  90.9 ms, 0 bad. `migrate` on fresh copies of D and E after it: `check`
  before and after the same in each file (codes per file, lines move with
  the docs: D 1,588, E 1,962 warnings), 0 unsafe; formatter on the 2,141
  migrated files: 1 left alone, ranges 10,623 ok, 77 refused, 0 break the
  file, as at T6.
  A-E after the last change, against 4c84765's: A +2, B +6 (the
  `inject-field` lines above), D `--strict` +2, all else 0. The two in D are
  `no-unknown` on `local options = x` in `lumilandemotes`, inside `if x and
  x.ExitEmote`, where `x` is `local x = false` given an untyped value in
  another function: its type is not known, which the check now says
  instead of the `boolean` it assumed before.
- G6 (fixed 2026-12-13). `token_at` gives a token at every offset, next to
  an empty node too (test `a_token_at_every_offset`); rowan's `prev_token` /
  `next_token` stop at an empty node (`function f(): end`, `else end`), so
  `cfx_lua_syntax::prev_token` / `next_token` step over it and every caller
  uses them; `doc_complete::inline_type` no longer walks back by offset.
  Rowan's `first_token` / `last_token` also stop at an empty first or last
  child: measured over D and its migrated copy, in files without syntax
  errors that is only an `else` / `elseif` clause's last token and a file's
  first token when it starts with comments, which no caller asks for;
  `cfx_lua_syntax::first_token` / `last_token` give them when needed.

- G4 (fixed 2026-12-13). In a large file `undefined-field` stopped where the
  flow budget ran out (`FLOW_BUDGET`, shared by the file's field reads): a
  typo on a documented class at the end of `ox_inventory`
  `modules/inventory/server.lua` (2,764 lines) was not reported. Now each
  read and each check has its own budget (the lint walk gives each node a
  fresh one, the whole-file checks each item), with a total of 4,000,000
  statements a file (`FLOW_TOTAL`, for obfuscated one-line files); a type
  worked out while a budget ran out is not cached, and a check whose budget
  ran out reports nothing (no answer from a half-followed flow) and the
  file gets one `flow-budget` notice there. The probe's end typo is
  reported. With the per-file budget 14 files of A-E ran out (A 2, B 3, C 4
  obfuscated, D 5: NativeUI x3, `tabSettings.lua`, `game.lua`); with this
  change none does, default or `--strict` (`flow-budget` at `--level
  information`: 0 in each corpus), and the notice is tested on a read that
  walks back over 25,000 statements.
  Corpora A-E: default unchanged; under `cfx.strict` D +72 (NativeUI x3,
  24 each: `tonumber(...)` and `math.round` results used where nil fails,
  as everywhere else under strict) and A +3 (not read). `check` time
  (alternating with the build before, x3): A 8.3 s both, D 21.7 → 22.1 s,
  C 3.8 → 4.0 s; hot editor gate alternating with the build before, with
  the FiveM client running: 108.4 / 105.2 ms before, 103.2 / 93.3 ms after.

- G7 (fixed 2026-12-13). `inject-field` on a value of another file's class
  (`---@param c Conv` then `c.noGain = true`) gave nothing. Every class is
  now checked where it is written through, as LuaLS does; a field counts as
  defined when the class declares it or a file of the resource (or of one it
  names) writes it on the class's own table: a `---@class` local, or a global
  path such as `Framework.Player` (`field_written_on_a_class_global_elsewhere_is_no_injection`).
  On the corpora, per resource against LuaLS with the resources it names:
  every new line of B and E, and of D's `tgiann-npc-life`, `tgiann-event` and
  `tgiann-motel`, is one LuaLS gives. D's `tgiann-phone-apps` adds 38 that
  LuaLS cannot give: the values come from `exports['tgiann-phone-lib']`,
  which only we type (as with the export calls of 2026-12-08). Found on the
  way and fixed: a `---@overload fun(self: C, ...)` of a `function C:m()`
  in another file was dropped for `obj:m(...)` (its `self` was not taken
  by the receiver, `method_overload_of_another_file_takes_the_receiver_as_self`);
  `need-check-nil` on `x.f = v` (LuaLS checks reads and calls only; still
  checked under `cfx.strict`); `need-check-nil` skipped the second of
  `local r, l = f(), g()` after a test of the first (the sibling rule is for
  locals one call gives values to; `tgiann-hold-hands` `armPose.lua:54:32`,
  `need_check_nil_on_each_local_of_a_list`). Corpus A's sources are not read
  (owner rule), so its lines are checked from our output alone (2026-12-13):
  its 15 default `inject-field` lines are 2 of `prp-bridge` (the same
  lines in B, read there), 12 `VehicleProperties` fields in `qbx_core`'s
  bridge, a class of ox_lib (read in D) that declares none of them, and 1
  `steam` on Qbox's `PlayerEntity`, whose class is not read. Both are the
  same rule, a field set on a reference to a declared class, which a probe
  built from the message gives in LuaLS too, column for column. 13 of A's
  57 `inject-field` / `need-check-nil` lines have the same file, code and
  message in B to E; 88 of `prp-horde`'s 97 strict lines are
  `fivem/backtick-hash`, which the text proves. Six `need-check-nil` lines
  are in two of our own scripts (`tgiann-ambulance` `condom` and `teeth`,
  `tgiann-npc-core` `queue`) whose only copy of those files is in A: B and
  C hold `tgiann-ambulance` without them, D and E neither script. With the
  owner's leave (2026-12-13) they were read in A. None is a bug at run
  time, and none is a fault of the tool: each value is nullable by its
  type and safe only through something types cannot carry. `finish` and
  `consume` read a player that `validate` proved in the same tick (nothing
  between them yields); `seen[mSrc] = true` is guarded through `xMember`,
  set only when `mSrc` is (LuaLS reports the same column, probed); two
  strict lines in `killWave` index `GetNpc(...)` of an index built once
  from the config. The scripts now state those facts (the failure return
  of `CondomInstantSurgery`, the existing failure path, `not mSrc`, `npc and
  npc.coords`), with no
  change where the code runs; both give no `need-check-nil` in either
  mode. The rest stand on the rules the per-resource
  LuaLS runs above check. Under `cfx.strict` D gets 26 more: constructor fields
  no class declares (`NailsPendingAction` takes `started`, `seconds`; a call
  gives `key`, `kind`, `qty`, `ref`), which any write of the same name
  anywhere used to hide; two strict `nil` to `ItemInfo` lines went, both
  after `info and` (false before). One LuaLS line of D's per-resource runs is
  right to miss: `tgiann-event`'s `constructor`, which ox_lib's `OxClass`
  declares (LuaLS ran without ox_lib there); `org.circles` is G9.

- G1 (fixed 2026-12-13). A global another file sets to `Class:new()` stayed
  untyped (`vehicleState` of `tgiann-siren-control`): the index did not tell
  `obj:m()` from `obj.m()`. A method call is now `Ref::Method`, and a
  documented method on the object's table or class (parents included) that
  returns the type its first parameter takes (ox_lib's `---@generic T`,
  `---@param class T`, `---@return T`) gives the object. Test
  `method_call_global_takes_the_class_new_gives`; the trial's `lightbar.tlua`
  callback takes `fun(veh: number, value: any)` from it.

- Translation keys: `ox/missing-locale` (ox_lib JSON), `esx/missing-locale`
  (`Locales['en'] = {...}` and `locales/*.lua` files that return a table),
  `qb/missing-locale` (`Locale:new` / `Lang:extend` phrases, nested keys
  joined with `.`) and `fivem/missing-translation` (a resource's own `t` over
  `<config>.langs.<lang>` tables, plus functions passing their first
  parameter to it, by side) are done. Each file's keys are read once with its
  summary, so a check costs nothing measurable (corpus A 4.1 s before and
  after). On the five test corpora: 20 findings (17 places; the ESX addons
  are in two corpora), every one a key no language file has: the ESX addons'
  own bugs, keys missing from tgiann language files, and in an old
  tgiann-core `company.noMoney` (only `noMoneyCompany` exists) and
  `company.removeCommandParamDesc` (it is under `company.command`). The `_U`
  users of the other corpora define `_U` themselves (rcore, gksphone), so the
  rule stays off there. 357 `Lang:t` calls in six qbcore-framework resources
  gave none, and a key planted there was found. A language file edited in the
  editor re-checks the open files. Still not checked, on purpose: keys built at
  run time (`_U('x_' .. n)`), tables written with a computed key (the rule
  turns off for that resource), and a translation function another resource
  exports.
- Keys one language lacks (2026-12-04): `fivem/incomplete-translation`
  (warning) and `esx/incomplete-locale` (hint) at the call, when the key is in
  some language of the resource and not in another. A first version compared
  each language table with the union of all languages and reported on the
  table: 318 ESX findings, most of them keys left in some locales that no code
  asks for any more (`esx_identity`'s `create_a_character` flagged in every
  language). Asking only for keys the code uses removed that noise. On the
  five corpora: 14 in one tgiann script whose `en.lua` lacks every key added
  after its first version (all confirmed by grep), 376 ESX hints in the
  official addons (`esx_property`'s `fr.lua` has no `height`, and so on;
  checked by hand on several). qb-core is left out: its `Lang:t` falls back to
  the fallback locale. The empty `en.lua` of tgiann-support (fixed on
  2026-12-04) is the case this was made for.
- Item names (2026-12-04): `fivem/unknown-item` checks the item argument of
  tgiann-core, ESX and qb-core player calls and of the ox_inventory,
  tgiann-inventory and qb-inventory exports against the workspace's item
  lists, with hover (label, weight, list) and completion. Measured first with a
  throwaway script on the five corpora. Taking every `X.Functions.AddItem`
  gave about 400 findings on one corpus, most of them a market script's own
  `Data.Functions.RemoveItem('market_sell', ...)` and the items of an older
  tgiann-inventory kept in an `itemsData` table; the player must now be a
  local, a resource that defines the method itself is skipped, and `itemsData`
  is read. Exports are checked only when the inventory is in the workspace (a
  bridge's `exports.ox_inventory:AddItem(src, 'money')` on a server without ox
  said nothing true), and `INSERT INTO items` names from `.sql` files count, so
  stock ESX addons stay quiet. Result: 0, 20, 37, 18 and 0 findings, every one
  read: store scripts whose items were never added to the inventory, two typos
  with the right "did you mean" (`kirmizi_kkart`, `hackv22`), and a fuel and a
  weapons script missing their items in a qb-core list. Check times unchanged.
- Addon vehicles (2026-12-04): `data_file` paths are manifest entries now, so
  `fivem/manifest-missing-file` and `fivem/manifest-no-match` check them as
  you type, but only for the types whose path names a file of the resource.
  A first measurement over every type gave 400 to 850 "missing" files per
  corpus: `DLC_ITYP_REQUEST` names a streamed `.ytyp` wherever it is,
  `AUDIO_WAVEPACK` a folder, the audio `.dat` types a `.dat151.rel` file. With
  the path types only: 8, 122, 13 findings, all real (layout and carcols files
  a pack lists and never shipped; 115 of the 122 in ten subpacks of one
  styling pack). The stream audit gained `stream/vehicle-without-model`: a
  `vehicles.meta` its resource lists defines a vehicle whose model is neither a
  streamed `.yft` nor a GTA V model (2, 2, 2 files: police packs whose models
  were left out, and a pack copy dropped inside another resource whose
  `stream/` folder is not at the resource root). Left out: a `.yft` that no
  `vehicles.meta` names (modkit parts are `.yft` files named only in
  `carcols.meta`), and whether a data file is also in `files` (none of the
  five corpora missed one).
- Weapons (2026-12-04, owner asked for the FiveM docs' game references): the
  names come from the game, not the docs. The docs' weapon page lists 113 player
  weapons; on the five corpora it lacks real hashes scripts use
  (`GADGET_PARACHUTE`, `WEAPON_FALL`, `WEAPON_RUN_OVER_BY_CAR`, vehicle weapons).
  `gen_game_names.ps1` now also writes `weapons.deflate`: the `<Name>` items of
  the weapon, ammo, pickup and loadout metas, Legacy and Enhanced (1,112 names;
  Enhanced adds `WEAPON_NEWSPAPER`). The same run picked up 60 models of the
  latest game update. `tools/gen_game_refs.py` writes `refs.txt` from the docs at
  a pinned commit: the docs repository has no licence, so only names, ids and
  short in-game labels are taken, never descriptions or images; hovers link to
  the page. `fivem/unknown-weapon` checks the weapon, component, ammo and pickup
  arguments of 90 natives found from the native library's parameter names and
  checked by signature (`blip`, `pickup`, `checkpoint` there are handles;
  `componentHash` of the shop natives is clothing). In the corpora weapon
  arguments are almost never literals (14-27 per server, all backtick or
  `joaat`, all valid): 0 findings, same check time. Hover is where it pays: a
  game weapon name anywhere, the label, the hash as Lua sees it (signed), and
  `GetSelectedPedWeapon(ped) == -1569615261` reads as `WEAPON_UNARMED`.
- **Game references (2026-12-04).** `refs.txt` now holds the rest of the docs'
  game references: controls (361), blip sprites (966) and colours (86), markers
  (44), checkpoints (190), HUD colours (212), vehicle colours (159), gamer tag
  components, profile settings, radio stations (36), zones (93), `data_file`
  types (90), the `~r~` text colours and the 26 input mappers with their keys.
  The positions come from native signatures (`control`, `spriteId`,
  `hudColorIndex`, `radioStation`, ...), not names: `GetZoneFromNameId` takes
  the zone's name id (`PrLog`), not the short name `GetNameOfZone` returns, so
  it is not read as a zone. Numbers are only hovered and completed, never
  linted: the lists are the docs' and they lag the game. Strings get a
  near-miss lint where the list is closed: radio stations, zone names compared
  with `GetNameOfZone(...)` (a lower-case one never matches), and
  `RegisterKeyMapping` mappers and keys (68 calls in the corpora: 33 lower
  case, 4 with an empty default key, all valid, so case is ignored and `''`
  allowed); those two are hints (a resource can add radio stations, and the
  docs' lists lag the game), the zone rule a warning. A one-character key is not
  checked (one edit from every other one). The docs' radio index column depends
  on the game build, so indexes are not read. `data_file` types are hover only: the corpora use five real types
  the docs miss (`DLCTEXT_FILE`, `CARCOLS_GEN9_FILE`, ...). Formatting codes
  (`~INPUT_CONTEXT~`, `~HC_13~`, `~r~`) are hovered and completed inside any
  string. A string call argument (`data_file 'X'`) now counts as argument 0
  for every asset position. Five corpora: 0 new findings, same check time.
- A resource's own exports (2026-12-15): `exports[GetCurrentResourceName()]` and
  a plugin's name for the running resource (`Plugin::own_resource_name`,
  ox_lib's `cache.resource`) reach its exports like `exports['res']`: typed
  calls, arity, `unknown-export`, a `declare export` of a JavaScript export.
- A library import's deferred files (2026-12-15, `Plugin::init_defers`): the
  tgiann-lib admin lib loads its side modules when the script calls
  `AdminPanel.Define`, so their globals are nil (`fivem/load-order`) in code
  that runs before that call; with no load-time call they count from the
  import, as before.
- A `.tlua` export built from the module's own imports (2026-12-15): a
  module that imports others keeps its text, and an importer reads its
  exports typed again with those imports' types, the workspace's classes
  and their methods (`make()`, `Ctl.new()` of an imported class table,
  ox_lib's `Class:new()`). Modules of one import cycle read each other's
  own summaries, so the result does not depend on where the walk starts
  and every module is typed once per change. Whole server: no line
  changes, about 1 s more (21.6 s to 22.6 s).
- A documented function field of a local table (2026-12-15): `t.f(...)` on a
  local never assigned again whose only write of `f` is a function, in the
  constructor (doc above the field) or by `t.f = function`, is that
  function (`local_member_body`): its parameters are checked, its returns
  typed, as for `function t.f` (LuaLS).
- Writes on a path of names (2026-12-15): `Fw.P.zz = 1` with `Fw.P` a
  `---@type T` reference is an `inject-field`, in its file and others; a
  path `---@class` gives is the class's own variable (`path_classes`).
  A global's field this file writes where no write reaches the read is
  also what other files write or declare (`path_write`): `A1|L1` for a
  field declared `---@type L1` elsewhere and given an `A1` here (LuaLS).
  A union is not checked for `inject-field` yet (LuaLS reports a field
  none of its members has).
- A function given by name to a `fun` member (2026-12-15): `{ clip = Clip }`
  where the constructor's type asks for one `fun(...)` checks the local
  function `Clip` as one written in place (`named_function_mismatch`,
  `.tlua` and `cfx.strict`).
- A constructor field read (2026-12-15): `o.f` with `o` a local never
  assigned again and `f` a field of its constructor no `o.f = v`,
  `function o.f()` or `o[k] = v` writes again, holding a literal, a call, a
  function or a doc-typed value, is checked as a doc-typed value
  (`settled_field`); `plain.now()` with `{ now = now }` is `now`'s call.
  The seven LuaLS reports of the probe now match (`a.n` shows `integer`
  where LuaLS says `number`).
- A module table given for an interface (2026-12-15, `.tlua` and
  `cfx.strict`): `local c: Api = Mod` with `Mod` a local never assigned
  again whose keys the file writes by name only (constructor, `Mod.f = v`,
  `function Mod.f()` / `Mod:f()`) is checked by its fields
  (`module_shape_mismatches`): a missing member is `missing-fields`, a
  member of another type `assign-type-mismatch`; a computed key, or the
  table passed to a call (`setmetatable(Mod, { __index = Base })`, a helper
  that fills it), leaves it alone.
- A native's own `BOOL` result is typed `false | integer` (2026-12-15): the
  Lua runtime returns `false` for 0 and the integer otherwise, never `true`
  (measured on a test server: `IsDuplicityVersion()` and `IsAceAllowed` give
  `number:1`). `x == true` on one is `type/no-overlap`, and a `boolean` field
  or parameter given one is a mismatch (JSON and NUI see `1`). Arguments stay
  `boolean`: the native argument check takes integers. `boolean|false`
  shows as `boolean`.
- A class value given where an `interface` is expected fits it when it has
  every field the interface (and its parents) needs, of a fitting type, as in
  TypeScript (`fits_interface`, 2026-12-15); a `---@class` stays nominal.
  An optional field the class has must fit too, and an all-optional
  interface needs at least one field in common (TypeScript's weak type
  check; an empty class fits it).
- Review fixes (2026-12-16): module typing reads other files' aliases as
  written, so two files whose `typeof` aliases name each other give the same
  result on every thread order (the shared "typing now" set is gone);
  `import-order` counts a read inside a local function the top level calls
  (`load_order::load_time_reads`, the analysis `fivem/load-order` uses);
  fields an importer writes on a module's exported table (`function M.h()`
  in `b.tlua`) are found for its reads, calls and arity; `written_ctor` and
  `settled_field` read one per-file map of field writes (`name_field_writes`)
  instead of walking the tree per read. Same-name classes of several
  resources stay exact when any declaration is: LuaLS's `inject-field` reads
  `isExact` from any of the class's sets, so no change.
- `type X = typeof v` across files and resources (2026-12-15): a `.tlua`
  alias with a `typeof x` keeps its text in the summary and is resolved in
  the declaring file with its imports (`Workspace::aliases_of`, cached with
  the module's exports, `modules_typing` guarding a walk that comes back),
  so `declare export 'res'.F(): X` in another resource sees `v`'s shape.
- The imported `---@class` module table's string field read as unknown in
  one importer (`M.SELECT .. 'x'`, 2026-12-15) does not reproduce on the
  resource with the current build: closed without a test of its own.
- A name no code assigns again (2026-12-15): a local or loop variable never
  written after its declaration, whose value has a known type that is not a
  table or function (a table may still get fields), is checked as a doc-typed
  one (`doc_typed_value`, `settled_name`): `for _, id in ipairs(ids)` with
  `ids: string[]` then `local n: integer = id`, `local n = count()` then a
  mismatch, `no-overlap`, arithmetic. A local set from a native's `BOOL`
  result is left out: FiveM gives it to Lua as `false` or the game's integer
  (`1`), not a boolean (`ScriptInvoker.h`, `ReturnResultAnyway`), while the
  native data says `boolean`; typing those returns truly is an open question.
  Whole server: the new reports were read; the false ones came from the
  `BOOL*` out arguments typed `boolean` (fixed: integer), ox_lib's
  `lib.raycast` docs (fixed in its plugin) and `type(x) == 's' and f(x) or x`
  (narrowed now); the rest are real (dead `hit == true` tests on integers,
  wrong `---@return` docs).
- Review fixes (2026-12-16, second round): only an `interface` is checked by
  its shape; a `---@class` with methods does not fit a weak (all-optional)
  interface it shares no field with, and each (class, interface) pair is
  checked once (`fits`). Fields an importer writes on a module table are seen
  only by files of the importer's side. The RDR3 library copy writes a
  native's `BOOL` result as `false | integer` too (`gen_library.lua`).
- `typeof` of a module table (2026-12-16): a field holding a local function
  reads as its signature (`value_shape`), and a table built in steps
  (`local M = {}`, then `M.x = v`, `function M:m()`) has the fields the file
  writes on it by name (`written_fields`). A value read through `type X =
  typeof v` of another file reaches `v` (`FileApi::typeof_binds`), and a
  module's aliases and export types see other files' function signatures
  (`ModuleContext`). A function another file writes on a global table, read
  as a value (`local f = lib.table.deepclone`), has the signature its calls
  get (`ext_calls` keeps value reads). Whole server: 11 `no-unknown` lines
  go, all such reads; none come.
- `.tlua` casts declare fields (2026-12-16): `a.b = v as T` and `{ k = v as
  T }` give the field `T` as a `---@type` above them does: later writes are
  checked against it, reads elsewhere in the file and in importers see it
  (`written_member`, `typed_field`, `declared_fields_of`, `export_value`),
  and an importer's mismatch on it is reported. `as const` gives the literal
  it holds. Whole server: no line changes.
- `.tlua` cast check (2026-12-16): `v as T` where neither `v`'s type nor `T`
  fits the other is `cast-type-mismatch` (TypeScript's 2352): `5 as string`,
  and a constructor's entries each against `T`'s members, nested ones too
  (`{ phone = 5 } as table<string, string>`). A literal outside a literal
  union is one as well (`'nonee' as State`, `{ 'a', 'typo' } as Plan[]`),
  which TypeScript lets through by widening it. A field the constructor
  lacks is not checked (a cast may start a table filled later), nor `nil`,
  functions or unknown values. Whole server: no line changes.
- `migrate --tlua` writes a `---@class` table (`local T = {}`, `T = {}`,
  ox_lib's `Class('T')` through the plugin hook `class_constructor`) as an
  `interface` the table is cast to (`migrate_classes`, a second pass per
  resource): the values written on it (typed by a cast, a function's
  signature, a typed local or a literal), its `---@field`s, then the
  functions written on it in every file of the resource (through `import {
  T }` for an export), a parent's member not declared again. A class whose
  writes it cannot all type stays, printed with why (an untyped parameter, a
  function without its return type, `T[k] =`, a write from a `.lua` file,
  the same function twice, a table built with fields, a class inside a
  block). On the phone's files before their hand conversion it gives the
  committed interfaces, member order included (trailing commas not
  compared); what differs: five API classes it keeps and that were
  converted by hand (two inside a function, three tables built with
  fields), two member descriptions and the device store's `constructor`
  written by hand, and the config files, whose `---@type` lines it turns
  into `as` while the owner keeps them (run it per file in `configs/`).
  siren-control's conversion comes out the same (2026-12-16).
- `migrate --tlua` (2026-12-16): a fun with several returns inside another
  type is written in parentheses (`(fun(): A, B)|false`, `table<K, (fun():
  A, B)>`), an interface member keeps the type text of its tag, a described
  alias becomes `type X = T` with its text on a line above, and a `---@type`
  above a constructor field or an assignment (`a.b = v`, `G = v`) becomes a
  cast on the value. A constructor with fields keeps its tag unless the type
  is a map or a list whose entries are not tables: the tag also asks a
  constructor for every required field, a cast does not. On the tgiann
  phone: 25 tags inline, the built Lua has the same tokens, and broken
  entries (a wrong type, a typo'd literal) fail on both forms.
- A doc-typed `table<string, V>` or `{ [string]: V }` read by a name (`t.a`)
  is checked as `t['a']` is (2026-12-16; LuaLS checks both). Whole server:
  no line changes.
- Review fixes (2026-12-16): `migrate` skips an escrowed or manifest
  `.tlua` file as it does a `.lua` one; a `---@class` and an `interface` of
  one name in a file merge as an interface; a class turning into an
  interface changes its file's shape, so importers are checked again; a
  class-to-interface fit that the depth limit cut is not kept for the pair
  (a cut inside `type_op` or a nil check under the fit was tried and not
  reproduced); `function M.a.b()` is no write of field `a` on `M`, so
  `typeof M` does not make `a` that function; the reads at load walk the
  local functions called there from a work list (a chain of 4,000 calls
  overflowed a 64 KiB stack). Whole server: no line changes, `check` 32 s
  to 27 s.
- Every signature typed in a `.tlua` file (2026-12-16): the strict profile
  asks a function that returns a value for its return type
  (`missing-return-type`, error; its fix writes the inferred type, refused
  when that is unknown, `any` or a bare `table`), and `_` and a bare `...`
  for theirs (`implicit-any`). A function typed by its context (`fun(...)`
  parameter, `---@type`) or by a tag is not asked; `return log(x)` of a
  function that returns nothing is an early exit. Another file's function
  whose body returns no value gives `nil` (it gave unknown).
  `incomplete-signature-doc` leaves a file under the profile to these two.
  `migrate --tlua` writes `e --[[@as T]]` as `e as T`; an operand keeps the
  comment. Whole server: only `.tlua` lines lost once the five `.tlua`
  resources were typed, `no-unknown` lost on reads of typed exports.
  Review round: `---@vararg T` types `...`; a method its class types (a
  `fun` field, a parent's method with declared returns) and a local
  function passed by name to a `fun(...)` parameter are not asked (the
  latter shares `context_funs` with the parameters); the fix marks every
  value nil-able when the body's end can be reached and refuses `return
  ...`; another file's function that only raises gives no nil.
  `migrate --tlua` moves a `---@type` after a field or `local` inline. A
  local function passed by name to a library or plugin function
  (`table.sort(xs, less)`, `lib.callback.register(name, handle)`) takes its
  parameters and return from there, as a function expression does.
  Second review round: the return fix and another file's nil read the
  stricter `end_unreachable` (a loop that may run no time, a `while true`
  with a `break`, reaches the end); `missing-return` keeps LuaLS's looser
  check. Call arguments naming a local are indexed once per file.
- Example resources (2026-12-16): `examples/resources/typed-bakery`
  (`.tlua`) and `plain-bakery` (`.lua` + LuaCATS), with a mistakes file per
  dialect where `---@diagnostic expect-error` proves each check fires;
  `tests/examples.rs` holds them to a clean strict run, to the committed
  build output, and to using every syntax node, `.tlua` keyword and type
  node, LuaCATS tag (`---@module` left out: FiveM has no `require`) and
  `.tlua` strict check. Writing them found and fixed: a `.tlua` class table
  (`local T = { ... } as T`) not seeing its interface's private members in
  its methods; no arity check on an imported function; another file's
  `---@overload`s picked by the nil tests of the body instead of the
  documented parameters; `fivem/unloaded-global` on a `---@meta` file.
  Third and fourth review rounds: a `repeat` body that cannot finish ends
  the function, a `goto` leaves a loop only to a label outside it; the
  `.tlua` class table is the first `{ ... } as T` written to a `local` or a
  global (not a parameter), from a per-file index.
  The workspace summary binds that class table too (`cast_binds`), so a
  value reached through a global of another file or another resource's
  export has the interface's members; a write on it still defines nothing
  (found converting the phone's namespace tables to interfaces).
  A cast table bound in another file does not make that file one of the
  interface's (its own `invisible` / `undefined-field` stay with the
  declaring file), and a `---@class` line above a cast keeps the comment's
  open class.
  `local C = Class('C') as C` (any cast but a table or a `require`)
  declares the local a `C` in the summary, as `local C: C` does, so
  `G = C:new()` reaches other files; `obj:m(cb)` on a member typed
  `fun(self, ...)` with no body in the file types `cb` past the object
  (both found converting an ox_lib class to an interface).
  A method called on a local or global given a class value in another
  file (`local b = make()`, `G = b:copy()`) resolves through that value to
  the class's member (`doc_funs` follows the anchor as `class_field_funs`
  does), so `G` is typed where another file reads it.
  `redundant-parameter` / `missing-parameter` count a member's declared
  `fun` type (`---@field f fun(a, b?)`, an interface's member) beside its
  body, as LuaLS's `countParamsOfNode` takes the widest definition.
  A `.tlua` class table implements its interface: a required `fun` member
  of the interface itself left unwritten across the resource is
  `missing-fields` on the cast (TypeScript's `implements`); ox_lib's
  `Class('C') as C` counts as a class table through the plugin hook
  `class_constructor`. Whole server: no line changes (the phone's classes
  are complete); a renamed phone-lib method is reported.
  `invisible` reads every class, not only the file's own, as LuaLS does: a
  method written on a class table another file of the resource makes
  (`---@class C` above `C = {}`, `C = {} as C`) is the class's code there
  too (`with_class_tables`, used only by `invisible`, so the class stays
  closed for field definitions as c219460 decided), and so is one on an
  ox_lib `Class('C') as C` table (`FileApi::made_classes`), a local
  importing a class table, and a library's class table the resource
  extends. A field a class's own table is given (constructor, `C.f = v`,
  `self.f = v`, in any file of the resource) is that class's own and hides
  a parent's `---@field private`, as LuaLS's definitions do: ox_lib's
  `RemoteClassConsumer.__index = index` and a subclass's `Sub.secret = {}`
  are not reported, a `---@type Base` value's `.secret` is (checked against
  LuaLS 3.19.2 `--check`, same two lines). Whole server: no line changes.
  A class table on a path (`---@class Ped : OxClass` above `lib.ped =
  lib.class('Ped')`) is its class's code where the path is read
  (`lib.ped.__name`), as LuaLS's `getDefinedClass` (a review found 4 such
  false lines in an ox_lib copy once other files' classes were read; the
  test server's ox_lib had none before or after, the unit test holds the
  shape). A method written through `import * as m` (`function m.T.f()`)
  implements `T`'s interface member. `self.x` in a method on a path class
  table of another file (`function MyRes.Foo:m()`) is reported by neither
  tool (made-up case, LuaLS 3.19.2 `--check`).

- `function u() end` on a `---@type string` local is `cast-local-type`,
  `function h.name() end` over a class's `string` field
  `assign-type-mismatch` (`function_stat_mismatch`), as LuaLS 3.19.2; a
  global and a `:` method are not checked there either (ox_lib's
  `function GameEntity:__index()` over OxClass's `table` field). Whole
  server: no line changes (2026-12-16).

- `inject-field` on a union of classes (`A1|L1`, `A1|string`): a field no
  member has, named by the union, as LuaLS; a `table`, `any`, `unknown` or
  shape member takes any field (`union_injected`). Whole server: no line
  changes (2026-12-16).

- A field a `---@type` or a cast declares on a table that is no class
  (`L.list = {} as Item[]`, `---@type T` above `G.list = {}`) checks its
  other writes against that type: of the same local or global in the file,
  and for a global in the other files of the resource
  (`declared_field_type`, the `declared_fields` the reads use). LuaLS
  checks the local's only. Whole server, strict: one new line, a real one
  (a parent class written to a field declared as its subclass in another
  file) (2026-12-16).

- A global no file declares, written only in other files, each write a
  call that gives a class (a documented return, an export's, `Lib:Social()`
  through `Lib = exports.lib`) or a literal or library call's own type, is
  that type (a union for several) where it is read (`given_global_type`).
  LuaLS types the local function's call, not an export's. A documented
  parameter given to a global stays left out, of a basic type too (the
  summary marks literal writes, `FileApi::literal_defs`: `G = 5` and
  `G = n` with `---@param n integer` gave the same `Ref::Doc`), and a file that writes the
  global reads its own value: one bridge file of several loaded at run time
  would otherwise see the other bridges' classes (strict `undefined-field`).
  Whole server, strict: 17 `no-unknown` lines go (literal globals such as
  `FINGER_COUNT = 10` read in other files), none come; the whole-server
  check takes about 1 s more of 33 (2026-12-16).

- `type MT = typeof M` names what `typeof M` stands for: `p.nope` with
  `p: MT` is `undefined-field` as with `p: typeof M` (`expand` opens an alias
  of a type operator, any one: `keyof`, `Partial<>`, `&` too). A local table code gives keys no name shows (`M[k] =
  v`, `rawset(M, ...)`, `setmetatable(M, ...)`) has a `[string]: any` part in
  its `typeof`, so any key reads; before, `p.dyn` was reported on such a
  table. `local M = {}` built in steps by name is closed under `cfx.strict`
  (`.tlua` and strict `.lua`) like a constructor of named fields (`M.nope`: "`M` is built with `x`, `f`").
  Whole server: no change (2026-12-16).

- `tools/gen_library.lua` gives the checked-in library again, byte for byte
  but line ends: our additions to the reference sources (`table.insert`'s
  element type, the parameters of FiveM's own events on `AddEventHandler`,
  `io.readdir`) were written into the output by hand; they are the
  generator's `EDITS` now, each applied where its text matches exactly once,
  so an upstream change that moves one stops the run instead of dropping it.
  A change to the embedded library goes there, not into
  `crates/ide/library` (2026-12-16).

- A table is closed (`undefined-field` on a key it never gets, `typeof`
  with no `[string]: any` part) only when no code may give it other keys:
  what `function M:m()` writes on `self` by name is a key of `M`; a
  computed write on `self`, `self` passed on or returned, and `M` given to a
  call that is not one of `KEY_SAFE_CALLS` (`pairs`, `print`, `json.encode`,
  `Trigger*Event`, ...: a mixin, `setmetatable(M, ...)`, `rawset`) leave it
  open; `setmetatable(obj, M)` only reads `M` (for the table-filling check
  of `FileApi::passed` too), and a local named like one of those calls
  counts as any call. `function M.sub:m()` writes on
  `M.sub`, not on `M`. Before, the closed-table check
  missed `self` writes (`M.running` after `self.running = true` was
  reported) and `typeof` stayed closed for a table given to a mixin. Whole
  server: no change (2026-12-16).

- A field write with its own `---@type` or cast declares the field: it is
  not checked against another declaration of that field (two typed writes of
  `S.mode` no longer report each other). Whole server: no change
  (2026-12-16).

- `function p() end` on a parameter typed only by the `fun(...)` its
  function is passed as is silent in `.lua`, as `p = function() end` is
  (LuaLS); a `---@param` or a `.tlua` type still reports it. Whole server: no
  change (2026-12-16).

- A global is narrowed by each part of an `and` in an `if` / `elseif`
  condition (`if G and DoesEntityExist(G) then`, `(a and G) and b`), by
  `G ~= nil`, and on the right side of `G and f(G)`; before, only a bare
  `if G then` and `type(G) == 'x'` narrowed it, as LuaLS does all of them.
  Whole server: 4 false `param-type-mismatch` gone (2026-12-16).

- A local filled again in the branch that saw it nil is set after an `if`
  with `elseif` / `else` branches too, when only that branch writes it (`if
  h == nil then h = pick(); if not h then return end elseif h > 3 then ...
  end`): the other branches saw it set. A write in a nested block of that
  branch counts only when the branch's statements leave no nil (`if c then
  h = a else h = b end`, or a check after it), not `if c then h = a end`; a
  `do ... end` block counts as its statements in turn (without a `goto` in
  it). Before, only an `if` with no other branch counted. Whole server: one
  false `need-check-nil` gone in ox_lib's `init.lua` (`fn()` after `if not fn
  or err then if shared then fn, err = load(...) end if not fn or err then
  return error(...) end end`: set on every path that goes on). Whole server: 1 false `param-type-mismatch` gone
  (2026-12-16).

- `string.strsplit` returns strings (`---@return string ...`); before, its
  library entry said only `...`. Whole server: 21 `no-unknown` hints gone
  (2026-12-16).

- A table constructor read with a key the code computes gives the values its
  keys hold, as LuaLS: a `string` key the values of its named and `['x'] =`
  fields, literal keys (`k: 'a'|'b'`) only theirs, an `any` key (an
  undocumented parameter) every value. A key of unknown type (`local k` with
  no value) and a number key on named fields stay unknown, as in LuaLS.
  Before, only a literal or number key was read. Whole server: 73
  `no-unknown` hints gone, nothing new (2026-12-16).

- A read that stands for any of a constructor's values (a computed or number
  key, `pairs` / `ipairs` over it) also takes what the file writes into the
  table later (`t.x = v`, `t[k] = v`, `t[#t + 1] = v`, `function t.f()`), as
  LuaLS merges them; a `nil` write removes and adds nothing (`t[k] = c and v
  or nil` adds `v`). What the table already holds adds nothing: a write
  keyed by the key of a `pairs` / `next` loop over it (`for k in pairs(t) do
  t[k] = v end`) adds no key, and a value read from it (`t[new] = t[old]`,
  `local e = t[k] or {}` then `t[k] = e`: only the `{}`; not when the local
  is set again, `+=` included) no value, so the reads do not wait on
  themselves. A read of the table typed while its writes are being
  collected (inside one of their values, `local x = t[a]` before `t[b] =
  f(x)`) gets an unknown part, never the constructor's values alone. Open:
  which read comes first decides whether it is that or the full type, as for
  an expression inside its own typing. A global's writes are matched by its name. Before, only the
  constructor's own fields counted, so `cache[k]` after `cache.extra = 'x'`
  was `integer` alone. Only a table a plain name holds (`M.LIST[k] = v` is
  not followed). Whole server: 789 `no-unknown` hints gone (`local t = {}`
  filled later), nothing new (2026-12-16).

- A list written in the loop (`for _, g in ipairs({ 'day', 'night' })`)
  gives its strings their literal types (`'day'|'night'`), so a read with
  the value takes only those fields (`M[g]` with `M = { enabled = false, day
  = {}, night = {} }` is a table, not `boolean|table`). LuaLS gives
  `string`; such a list cannot change, so the literal is exact. A list a
  local holds may be added to and still gives `string` (2026-12-16).

- A global the file sets once to a constructor, with no `---@type` or
  `---@class` over it (`KIND = { A = 1 }`), is looped and read as a local
  constructor (`pairs(KIND)`, `NAMES[i]`); the global's own type is
  unchanged. Only when no other file of its state writes it or a field of
  it (`Items.water = 5` elsewhere: the loop stays unknown, not the
  constructor's values alone), which only a workspace query knows; hover
  and inlay hints without one leave it out. Whole server: 24 `no-unknown`
  hints gone, nothing new (2026-12-17).

- Values past the listed returns of a library function are what its
  `---@return T ...` repeats (`local a, b = s:match('(x)(y)')`: `b` is
  `any`, as in LuaLS); before, they were `nil`. Whole server: 9 false
  `param-type-mismatch` gone (`nil` to `string`); the `no-unknown` hints
  that came with them are LuaLS's too (2026-12-16).

- A `:` call of a `function C:m()` of the same file with `---@overload
  fun(self: C, ...)` lines returns what the overloads the arguments fit
  return (`self` is the receiver), as a call of another file's method
  already did; before, the method's own `---@return` was used. Whole
  server: nothing changed (2026-12-16).

- An explicit `nil` for an optional parameter of an `---@overload`
  (`reg:get(1, 'player', nil, src)` with `data?: table`) leaves it out, so
  that overload still fits and its return is the call's; before, the
  overload was dropped and the function's own wider return used. Whole
  server: 1 false `param-type-mismatch` gone, nothing new (2026-12-16).

- A local table built in steps (`local e = { name = 'x' }`, then `e.id =
  5` in the same function before the call) fits a `---@class` parameter:
  the strict shape check counts the fields written by name after the
  constructor too, when the write is a statement of a block around the call,
  of a `do` block in one, or of a `repeat` body whose `until` holds the call
  (it runs before the call on every path). A write after the call, in a
  branch (`if c then e.id = 5 end`), after a `goto` of that function whose
  label (the one of its name in a block around the `goto`) comes after the
  write (it may skip it), or in another function does not count. Whole server: 2 false `param-type-mismatch` gone, nothing new
  (2026-12-16).

- A documented function of another file with no `---@return`, whose
  `return` gives a value no type is read from (`local count = 0 ... return
  count`, `return f()`), gives `unknown` to its caller, not nothing; before,
  the call was `nil` (`Fail('x', shelf:stock(k))` reported "Cannot assign
  `nil`"). A body that returns no value still gives nil. Whole server: 1
  false `param-type-mismatch` gone, 7 `no-unknown` hints where the value was
  `nil` before (`pcall(lib.callback.await, ...)`, whose `await` has no
  `---@return`) (2026-12-16).

## Design decisions

- **`a or b` with `a` of unknown type stays unknown** (2026-12-16). LuaLS
  drops an unknown left side and gives `b` (`cfg.cooldown or 0` is
  `integer` when `cfg` comes from `json.decode`); the value may still be
  whatever `a` holds, so the result is not known either, and under
  `cfx.strict` the `no-unknown` hint points at the untyped value to type
  (as `any || 0` is `any` in TypeScript). A left side with a known type
  keeps LuaLS's rules (`x or 1` with `x: integer?` is `integer`). In eight
  resources of a test server this was 153 of the 704 `no-unknown` hints
  LuaLS does not give.

- **A field read's mismatch message names `boolean`** (2026-12-15). A
  field read is checked without its nil and `false` members, as LuaLS does,
  but LuaLS 3.19.2 then names a `boolean` field `true` (`Cannot assign
  \`true\` to \`string\``), which the field never promised; the message
  shows `boolean` (`truthy_shown`). What is reported does not change.

- **Dot folders are not scanned** (2026-12-13). `.git`, `.vscode`, `.claude`
  and every other folder whose name starts with a dot hold tools, not
  resources: `walk`, `stamp` and the `.tlua` meta scan skip them
  (`workspace::skipped_dir`). LuaLS reads them unless the root's
  `.gitignore` names them; its `useGitIgnore` is not ported on purpose,
  since the `[tgiann]` repository's `.gitignore` names `[tgiann-lib]`,
  which would untype every script.

- **Lua 5.4 / CfxLua only.** The CfxLua syntax is taken from
  `ref/cfxlua/lparser.c` and the defines FiveM builds with (`code/vendor/lua.lua`
  in citizenfx/fivem): compound operators, `in` unpacking, set constructors, safe
  navigation `?.`/`?[`, C block comments, back-tick hashes. `defer` is a function
  in FiveM, not a keyword.
- **Lua 5.5 for GTA V Enhanced, behind `runtime.version`** (2026-12-03; Enhanced
  moved to 5.5 that day, Legacy and RedM stay on 5.4). One parse serves both:
  `global` is a declaration only at a statement start before `<`, a name, `*`
  or `function` (5.5's `LUA_COMPAT_GLOBAL` reading, which LuaLS's 5.5 tests
  follow), and each syntax error is tagged as 5.4 only, 5.5 only or both, so
  `errors_in(version)` picks the view. The 5.5 compile rules (`buildvar` /
  `searchvar`, const globals, `<close>` on a global, `_ENV` named by a
  `global` at a global access, the read-only `...args`, a leading attribute as
  the default of every local, declarations taking no register) follow
  `lparser.c` of Lua 5.5.1. The default stays 5.4, byte for byte on the
  corpora; the `fivem/lua55-*` rules warn there and are errors in 5.5 mode.
  Declared globals reach the workspace index and document symbols. LuaLS's
  5.5 cases are scored: syntax 36 (one skipped: LuaLS flags `global _ENV` at a
  later declaration, Lua 5.5 only at a global access), definition, hover,
  types, `lowercase-global`.
- **Lossless tree** (rowan). Comments and whitespace are part of the tree, so the
  formatter and doc comments work on the same tree as everything else. LuaCATS
  comment blocks directly above a statement or table field belong to that node.
- **A class's declarations follow the side** (2026-12-15). One class often
  types each side's functions in its own file (a library's `---@class Lib` in a
  client file and again in a server file). A client file takes the declarations
  of the files it runs with (client, shared, unlisted), a server file likewise;
  only when none of those declares the class does it take the other side's (a
  type one side declares and the other receives over the network). A shared
  file takes them all. LuaLS has no sides and merges every declaration.
  A shared file's one-side branches (`if IsDuplicityVersion()`, `not`, their
  `else`, the rest of a block after `if IsDuplicityVersion() then return end`,
  `crate::branch`) are checked again as a file of that side: classes, globals,
  the functions and fields other files write, the side's natives; each finding
  comes from the pass of the branch it sits in. Hover and completion still read
  the shared view.
- **Every global, class and alias is keyed by (resource, name).** Lookup order:
  the open file's resource, then resources it imports through the manifest
  (`@res/file.lua`, `dependency`), then the rest. The same type in two resources
  is a warning, not a duplicate error; the same type twice in one resource stays
  an error.
- **Quality rules are on by default.** Rules that improve code structure (for
  example global names starting with an upper-case letter, `lowercase-global`)
  ship enabled. The FiveM, performance and naming rules beyond LuaLS, with their
  sources, are listed in [RULES.md](RULES.md).
- **LuaLS behaviour is ported, not its design.** LuaLS keeps full ASTs and lazy
  caches for every file. Here a closed file keeps only a compact declaration index.
