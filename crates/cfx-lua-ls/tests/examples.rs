//! The example resources in `examples/resources` are documentation and a test
//! bed at once: `plain-bakery` (LuaCATS under `cfx.strict`) and
//! `strict-bakery` (the strict profile, `cfx.strict: "full"`, from its
//! `.luarc.json`). This test holds them to that:
//! - `check --level hint --all-files` finds nothing in either: the clean files
//!   are clean (files no manifest loads too), and every
//!   `---@diagnostic expect-error` in the mistakes files fires;
//! - the examples use every syntax node, every LuaCATS tag and every check of
//!   the strict profile. When a new one is added, add it to an example (or,
//!   with a reason, below).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use cfx_lua_ide::luacats::{Tag, Visibility};
use cfx_lua_syntax::SyntaxKind::{self, *};

/// Syntax kinds the examples leave out, and why.
const KINDS_LEFT_OUT: &[(SyntaxKind, &str)] =
    &[(GLOBAL_STAT, "Lua 5.5 only: examples run on CfxLua 5.4 too"), (GLOBAL_NAME, "Lua 5.5 only")];

/// LuaCATS tags the examples leave out, and why.
const TAGS_LEFT_OUT: &[(&str, &str)] = &[("Module", "`---@module` types a `require`, which FiveM's Lua does not have")];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn examples() -> PathBuf {
    root().join("examples/resources")
}

fn run(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_cfx-lua-ls")).args(args).output().unwrap();
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            files(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn with_ext(ext: &str) -> Vec<PathBuf> {
    let mut all = Vec::new();
    files(&examples(), &mut all);
    all.retain(|p| p.extension().is_some_and(|e| e == ext));
    all.sort();
    all
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap().replace("\r\n", "\n")
}

#[test]
fn examples_check_clean() {
    let plain = examples().join("plain-bakery");
    let out = run(&["check", plain.to_str().unwrap(), "--strict", "--level", "hint", "--all-files"]);
    assert!(out.contains(", 0 diagnostics in "), "{out}");
    let strict = examples().join("strict-bakery");
    let out = run(&["check", strict.to_str().unwrap(), "--level", "hint", "--all-files"]);
    assert!(out.contains(", 0 diagnostics in "), "{out}");
}

#[test]
fn examples_use_every_syntax_kind() {
    let mut seen: BTreeSet<u16> = BTreeSet::new();
    for p in &with_ext("lua") {
        let text = read(p);
        let parse = cfx_lua_syntax::parse(&text);
        for e in parse.syntax().descendants_with_tokens() {
            seen.insert(e.kind() as u16);
        }
    }
    let wanted = SOURCE_FILE as u16..=FIELD_SET as u16;
    let left: BTreeSet<u16> = KINDS_LEFT_OUT.iter().map(|(k, _)| *k as u16).collect();
    let missing: Vec<String> = wanted.filter(|k| !seen.contains(k) && !left.contains(k)).map(kind_name).collect();
    assert!(missing.is_empty(), "no example uses: {missing:?}");
    let unneeded: Vec<String> = left.iter().filter(|k| seen.contains(k)).map(|k| kind_name(*k)).collect();
    assert!(unneeded.is_empty(), "used now, take out of KINDS_LEFT_OUT: {unneeded:?}");
    for t in [QUESTION, PLUS_EQ] {
        assert!(seen.contains(&(t as u16)), "no example uses {t:?}");
    }
}

fn kind_name(k: u16) -> String {
    let k: SyntaxKind = <cfx_lua_syntax::CfxLua as rowan::Language>::kind_from_raw(rowan::SyntaxKind(k));
    format!("{k:?}")
}

/// A tag's name; a new variant does not compile until it is named here.
fn tag_names(t: &Tag) -> Vec<String> {
    let one = match t {
        Tag::Class { exact: true, .. } => vec!["Class", "Class exact"],
        Tag::Class { generics, .. } if !generics.is_empty() => vec!["Class", "Class generic"],
        Tag::Class { parents, .. } if !parents.is_empty() => vec!["Class", "Class parents"],
        Tag::Class { .. } => vec!["Class"],
        Tag::Field { visibility: Some(v), .. } => vec!["Field", vis(v)],
        Tag::Field { optional: true, .. } => vec!["Field", "Field optional"],
        Tag::Field { .. } => vec!["Field"],
        Tag::Param { optional: true, .. } => vec!["Param", "Param optional"],
        Tag::Param { name, .. } if name == "..." => vec!["Param", "Param ..."],
        Tag::Param { .. } => vec!["Param"],
        Tag::Return { .. } => vec!["Return"],
        Tag::Type { .. } => vec!["Type"],
        Tag::Alias { .. } => vec!["Alias"],
        Tag::AliasValue { .. } => vec!["AliasValue"],
        Tag::Enum { .. } => vec!["Enum"],
        Tag::Generic { .. } => vec!["Generic"],
        Tag::Overload(_) => vec!["Overload"],
        Tag::Vararg(_) => vec!["Vararg"],
        Tag::Cast { .. } => vec!["Cast"],
        Tag::Operator { .. } => vec!["Operator"],
        Tag::Deprecated(_) => vec!["Deprecated"],
        Tag::Nodiscard => vec!["Nodiscard"],
        Tag::Async => vec!["Async"],
        Tag::Meta => vec!["Meta"],
        Tag::Visibility(v) => vec!["Visibility", vis(v)],
        Tag::Module(_) => vec!["Module"],
        Tag::Diagnostic(_) => vec!["Diagnostic"],
        Tag::Other(_) => vec!["Other"],
    };
    one.into_iter().map(String::from).collect()
}

fn vis(v: &Visibility) -> &'static str {
    match v {
        Visibility::Public => "public",
        Visibility::Protected => "protected",
        Visibility::Private => "private",
        Visibility::Package => "package",
    }
}

#[test]
fn examples_use_every_luacats_tag() {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let (mut inline_cast, mut line_cast) = (false, false);
    for p in &with_ext("lua") {
        let text = read(p);
        for g in cfx_lua_ide::luacats::doc_groups(&text) {
            for t in &g.tags {
                seen.extend(tag_names(&t.tag));
            }
        }
        inline_cast |= text.contains("--[[@as ");
        line_cast |= text.contains(" --@as ");
    }
    assert!(inline_cast, "no example uses `--[[@as T]]`");
    assert!(line_cast, "no example uses `--@as T`");
    let wanted = [
        "Class",
        "Class exact",
        "Class generic",
        "Class parents",
        "Field",
        "Field optional",
        "public",
        "protected",
        "private",
        "package",
        "Param",
        "Param optional",
        "Param ...",
        "Return",
        "Type",
        "Alias",
        "AliasValue",
        "Enum",
        "Generic",
        "Overload",
        "Vararg",
        "Cast",
        "Operator",
        "Deprecated",
        "Nodiscard",
        "Async",
        "Meta",
        "Visibility",
        "Module",
        "Diagnostic",
        "Other",
    ];
    let left: Vec<&str> = TAGS_LEFT_OUT.iter().map(|(t, _)| *t).collect();
    let missing: Vec<&str> = wanted.iter().copied().filter(|t| !seen.contains(*t) && !left.contains(t)).collect();
    assert!(missing.is_empty(), "no example uses: {missing:?}");
    let unneeded: Vec<&str> = left.iter().copied().filter(|t| seen.contains(*t)).collect();
    assert!(unneeded.is_empty(), "used now, take out of TAGS_LEFT_OUT: {unneeded:?}");
}

#[test]
fn examples_expect_every_strict_check() {
    let mut expected: BTreeSet<String> = BTreeSet::new();
    let mut strict = Vec::new();
    files(&examples().join("strict-bakery"), &mut strict);
    for p in strict.iter().filter(|p| p.extension().is_some_and(|e| e == "lua")) {
        for line in read(p).lines() {
            if let Some(codes) = line.trim_start().strip_prefix("---@diagnostic expect-error:") {
                expected.extend(codes.split(',').map(|c| c.trim().to_string()));
            }
        }
    }
    // `unused-expect-error` is what a wrong expectation gives: the check
    // above proves it by finding none.
    let missing: Vec<&str> = cfx_lua_ide::lint::STRICT_CODES
        .iter()
        .copied()
        .filter(|c| *c != "unused-expect-error" && !expected.contains(*c))
        .collect();
    assert!(missing.is_empty(), "no strict-bakery example expects: {missing:?}");
}
