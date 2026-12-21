//! Editor features over the CfxLua syntax tree. Each feature is a plain function
//! of a `Parse` (and the text) that returns `TextRange`-based data; the language
//! server converts it to LSP types.

pub mod api;
pub(crate) mod assist;
pub mod assets;
mod branch;
pub mod items;
mod consts;
mod diagnostics;
mod doc_complete;
mod docbind;
mod fields;
mod folding;
mod highlight;
pub mod library;
pub mod lint;
pub mod types;
mod inlay;
pub mod luacats;
mod luapat;
pub mod manifest;
pub mod plugin;
pub use plugin::callback_prefix;
mod plugins;
pub mod workspace;
mod names;
mod selection;
mod semantic;
mod sql_schema;
pub mod stream_audit;
mod symbols;
mod tlua;
pub mod tlua_eject;
pub mod tlua_meta;
pub mod tlua_migrate;
pub mod tlua_modules;
mod util;

pub use cfx_lua_syntax::{LuaVersion, Parse, TextRange, TextSize, parse, parse_dialect};
pub use assist::{
    CompleteOptions, Completion, CompletionKind, Completions, EventAt, FileCtx, Hover, ShowWord, Signature, SignatureHelp, api_definition, complete, complete_with, event_at,
    hover, hover_with, signature_help,
};
pub use diagnostics::{Diagnostic, MAX_DIAGNOSTICS, syntax_diagnostics};
pub use fields::{field_references, field_rename, function_references, rename};
pub use folding::{Fold, FoldKind, folding_ranges};
pub use highlight::{HighlightKind, highlights};
pub use names::{Access, Attrib, Decl, DeclKind, NameRef, Names, Symbol, Target, Value, Vararg, is_name, names};
pub use selection::{MAX_SELECTION_STEPS, selection_ranges};
pub use semantic::{HighlightToken, TOKEN_MODIFIERS, TOKEN_TYPES, TokenType, modifier, semantic_tokens};
pub use symbols::{DocumentSymbol, MAX_TEXT, SymbolKind, document_symbols};
pub use types::{FileTypes, TypeSettings, type_at, type_at_with};
pub use inlay::{InlayHint, InlayKind, MAX_INLAY_HINTS, inlay_hints};

/// A `.tlua` file (`docs/TLUA.md`): Lua with inline types, built to the `.lua`
/// next to it.
pub fn is_tlua(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tlua"))
}

/// The file's text read in the dialect its name says.
pub fn parse_file(path: &std::path::Path, text: &str) -> Parse {
    parse_dialect(text, is_tlua(path))
}

/// The path the manifest lists for a file: the `.lua` a `.tlua` builds to
/// ([`tlua_output`]), which FiveM loads; FiveM never sees the `.tlua`.
pub fn manifest_name(path: &std::path::Path) -> std::borrow::Cow<'_, std::path::Path> {
    if is_tlua(path) { tlua_output(path).into() } else { path.into() }
}

/// The folder of a `.tlua` project's sources, inside the resource folder
/// (`docs/TLUA.md`, "Project layout"): it holds `fxmanifest.tlua`.
pub const PROJECT_SRC: &str = "src";

/// A `.tlua` project's resource folder and the path under its `src` folder,
/// for a file inside `<resource>/src/` when `<resource>/src/fxmanifest.tlua`
/// exists.
pub fn project_split(path: &std::path::Path) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    path.ancestors().skip(1).find_map(|dir| {
        let src = dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case(PROJECT_SRC)) && dir.join("fxmanifest.tlua").is_file();
        src.then(|| Some((dir.parent()?.to_path_buf(), path.strip_prefix(dir).ok()?.to_path_buf()))).flatten()
    })
}

/// The `.lua` a `.tlua` builds to: in a project, `<resource>/src/a/b.tlua`
/// builds to `<resource>/a/b.lua`; elsewhere `x.tlua` builds to the `x.lua`
/// next to it.
pub fn tlua_output(path: &std::path::Path) -> std::path::PathBuf {
    match project_split(path) {
        Some((root, rel)) => root.join(rel).with_extension("lua"),
        None => path.with_extension("lua"),
    }
}

/// The `.tlua` a `.lua` is built from: the one next to it, or in a project
/// the one under `src` at the same path (looked for in every folder above
/// the file: a `src` folder holding `fxmanifest.tlua`).
pub fn tlua_source(lua: &std::path::Path) -> Option<std::path::PathBuf> {
    if !lua.extension().is_some_and(|e| e.eq_ignore_ascii_case("lua")) {
        return None;
    }
    let next = lua.with_extension("tlua");
    if next.is_file() {
        return Some(next);
    }
    lua.ancestors().skip(1).find_map(|dir| tlua_source_in(dir, lua))
}

/// [`tlua_source`] in a project whose resource folder is known.
pub fn tlua_source_in(root: &std::path::Path, lua: &std::path::Path) -> Option<std::path::PathBuf> {
    let src = root.join(PROJECT_SRC);
    if !src.join("fxmanifest.tlua").is_file() {
        return None;
    }
    let rel = lua.strip_prefix(root).ok()?;
    let file = src.join(rel).with_extension("tlua");
    file.is_file().then_some(file)
}

/// FiveM escrow (Asset Escrow) files are encrypted and start with `FXAP`: they are
/// never parsed and get no features.
pub fn is_escrow(text: &str) -> bool {
    text.starts_with("FXAP")
}

/// The hash maps of the crate: FxHash, as rustc and rust-analyzer use. Keys are
/// the workspace's own paths and names, so SipHash's resistance to crafted keys
/// buys nothing and costs a sixth of a check.
pub mod fx {
    pub type HashMap<K, V> = std::collections::HashMap<K, V, std::hash::BuildHasherDefault<rustc_hash::FxHasher>>;
    pub type HashSet<T> = std::collections::HashSet<T, std::hash::BuildHasherDefault<rustc_hash::FxHasher>>;
}
