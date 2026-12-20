# Review instructions

cfx-lua-ls: a Rust language server for FiveM Lua and `.tlua` (typed Lua), with VS Code and Zed extensions and an MCP mode. Full rules are in `CLAUDE.md` and `docs/`; the lines below are the ones a review must always apply.

## What Important means here

- Important: a panic or hang on any input file, a wrong diagnostic on valid code (a false positive users will see), a diagnostic that stops firing, a `.tlua` build whose `.lua` behaves differently from its source, or a broken rule from "Always check".
- Everything else is a Nit at most. Report at most five Nits per review.
- A behaviour claim needs a `file:line` in the source, not an inference from a name.

## Always check

- Escrow files (FXAP header) are never parsed.
- The core knows FiveM and Lua only: framework and library names (ox_lib, ESX, tgiann-core and others) live in plugins (`crates/ide/tests/plugin_boundary.rs` guards this).
- Manifest paths are read only as plain relative paths: no absolute path, UNC path or `..`.
- A new lint rule (`crates/ide/src/lint`) gets a `RULES` entry, a `RULE_DOCS` line, a row in `docs/RULES.md` and unit tests with negative cases.
- Speed first: report as Important a change that makes an editor request, a check or the scan do work on every keystroke that it did not before, clear a cache more widely than the edit needs, or turn a linear walk quadratic.
- Fixes go into the code path that owns the behaviour. Report as Important a fix that only hides the symptom: a special case for the one reported file, a guard or early return that hides why a type is wrong, a retry. Name the function that owns the real fix.

## Do not report

- `ref/` (reference copies), `target/`, `Cargo.lock`, `editors/vscode/package-lock.json`.
- Data and fixtures: `crates/assets/data/`, `crates/ide/data/native_facts.txt`, `crates/ide/tests/data/`, `crates/fmt/tests/data/`.
- Style, naming and comments.
