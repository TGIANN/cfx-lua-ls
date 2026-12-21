//! Following the files' `api::Ref`s across files and resources: the fields of a
//! table (a framework object, ox_lib's `lib`, `Config`), a function's
//! parameters and the value it returns, a module's return, and each resource's
//! exports. Every query has a step budget and a visited set, so cycles and huge
//! workspaces stay bounded; what the budget cuts is simply not offered.

use super::{FileEntry, FileSide, Workspace, key};

mod class_lookup;
mod classes;
mod exports;
mod globals;
mod items;
mod lint_api;
mod lint_events;
mod lint_resource;
mod members;
mod public;
mod refs;
mod resolve;
use crate::api::{self, Def, FuncDef, Owner, Ref};
use crate::fx::{HashMap, HashSet};
use crate::luacats::{DocType, FunType};
pub use refs::{FileRanges, TypeTarget};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Steps one query may take.
const BUDGET: usize = 6_000;
/// Members listed at most.
const MAX_MEMBERS: usize = 400;
/// Nested `resolve` calls at most: a value defined through itself
/// (`err = err:gsub(...)`) would otherwise recurse until the budget runs out,
/// deeper than the stack.
const MAX_NESTING: usize = 48;

/// What a plugin's file rules see (`Plugin::file_lints`).
pub(crate) struct FileCx<'a> {
    pub(crate) ws: &'a Workspace,
    pub(crate) q: &'a Q<'a>,
    pub(crate) cx: &'a Cx,
    pub(crate) parse: &'a crate::Parse,
    pub(crate) text: &'a str,
    pub(crate) names: &'a crate::Names,
    pub(crate) overlay: &'a api::FileApi,
}

/// The Lua state a value lives in, and the file whose locals a `Ref` names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Cx {
    pub(crate) file: String,
    pub(crate) res: Option<usize>,
    pub(crate) side: FileSide,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Base {
    Global {
        res: Option<usize>,
        side: FileSide,
        name: String,
    },
    /// A local of `file`, read in the state of `side` (what other files
    /// write on it is seen only where they run).
    Local {
        file: String,
        decl: u32,
        side: FileSide,
    },
    Table {
        file: String,
        id: u32,
    },
    /// A value of a `---@class` (seen from a resource: its own declaration
    /// first, then any in the workspace, then the library).
    Class {
        name: String,
        res: Option<usize>,
        side: FileSide,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Anchor {
    base: Base,
    path: Vec<String>,
}

#[derive(Debug, Clone)]
enum Val {
    Anchor(Anchor),
    Func {
        file: String,
        id: u32,
        cx: Cx,
    },
    /// A function known only by its doc type (`---@field getMoney fun(): number`).
    Fun(Rc<FunType>, Cx),
}

/// Type names that are not classes worth following.
fn builtin_type(n: &str) -> bool {
    matches!(
        n,
        "nil"
            | "any"
            | "unknown"
            | "boolean"
            | "true"
            | "false"
            | "number"
            | "integer"
            | "string"
            | "table"
            | "function"
            | "thread"
            | "userdata"
            | "lightuserdata"
            | "self"
    )
}

/// What a NUI name or field under the cursor is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NuiTarget {
    /// An action sent to the page.
    Action,
    /// A callback the page calls.
    Callback,
    /// A field of the data sent with an action.
    Field,
}

/// A NUI name or data field under the cursor ([`Workspace::nui_at`]).
#[derive(Debug, Clone, PartialEq)]
pub struct NuiAt {
    pub target: NuiTarget,
    /// The name written (for a field: the action it is sent with).
    pub name: String,
    /// What a completion replaces: the string's contents, the name typed.
    pub range: crate::TextRange,
    /// The names to offer, each with a detail.
    pub items: Vec<(String, String)>,
    /// The page's places for the name: its listeners or its requests.
    pub sites: Vec<(PathBuf, u32)>,
    pub hover: Option<String>,
}

/// A field, global or export as the editor shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiItem {
    pub name: String,
    /// The parameters when the value is a function (`...` included, no `self`).
    pub params: Option<Vec<String>>,
    /// Declared with `:` (called with `:`).
    pub method: bool,
    pub doc: String,
    /// The defining file and the name's byte offset.
    pub location: Option<(PathBuf, u32)>,
    /// For exports: the side that registers it (`Shared` for both, `Unknown`
    /// when not known).
    pub side: FileSide,
    /// The declared type (`string`, `fun(minimal?: boolean): table`).
    pub ty: Option<String>,
}

impl ApiItem {
    pub fn deprecated(&self) -> Option<&str> {
        api::deprecated(&self.doc)
    }

    /// `name(a, b)` or `name`.
    pub fn signature(&self) -> String {
        match &self.params {
            Some(p) => format!("{}({})", self.name, p.join(", ")),
            None => self.name.clone(),
        }
    }
}

/// What `workspace/symbol` finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsSymbolKind {
    Function,
    Variable,
    Field,
    Export,
    Event,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsSymbol {
    pub name: String,
    /// `QBCore.Functions`, `exports.qb-core`, `event`; empty for a global.
    pub container: String,
    pub kind: WsSymbolKind,
    pub path: PathBuf,
    /// The name's byte offset.
    pub offset: u32,
}

/// `query`'s characters appear in `name` in order, case aside.
fn fuzzy(name: &str, query: &str) -> bool {
    let mut q = query.chars().flat_map(char::to_lowercase).peekable();
    for c in name.chars().flat_map(char::to_lowercase) {
        if q.peek() == Some(&c) {
            q.next();
        }
    }
    q.peek().is_none()
}

/// A resource's exports seen from one side.
#[derive(Debug, Clone, Default)]
pub struct Exports {
    /// The resource that answers for the name (itself, or the one that
    /// `provide`s it).
    pub resource: String,
    /// Callable from the asking side.
    pub items: Vec<ApiItem>,
    /// Registered only on the other side.
    pub other_side: Vec<ApiItem>,
    /// Every export is known: no escrow file, no export with a computed name, no
    /// export registered by hand.
    pub complete: bool,
}

pub(crate) struct Q<'a> {
    ws: &'a Workspace,
    /// The open file's current summary, over the stored one.
    overlay: Option<(&'a str, &'a api::FileApi)>,
    budget: Cell<usize>,
    nesting: Cell<usize>,
    states: RefCell<HashMap<(Option<usize>, FileSide), StateFiles<'a>>>,
    exports: RefCell<HashMap<String, Option<Rc<RawExports>>>>,
    /// The classes `---@class` binds to a global, local or table.
    bound: RefCell<HashMap<Base, Rc<Vec<Base>>>>,
    /// Each state file's first position in `state_files`.
    state_pos: RefCell<HashMap<(Option<usize>, FileSide), StatePos<'a>>>,
}

/// A resource's exports before they are shown: resource, members, the side
/// each is registered on, complete.
pub(crate) type RawExports = (usize, Vec<Member>, Vec<FileSide>, bool);

/// The files whose globals a Lua state sees.
type StateFiles<'a> = Rc<Vec<&'a str>>;
type StatePos<'a> = Rc<HashMap<&'a str, usize>>;

/// `Workspace::class_method` answers of one file, by (class, method).
pub(crate) type MethodMemo = HashMap<(String, String, bool), Option<Vec<FunType>>>;

/// `Workspace::class_field` answers of one file, by (class, field).
pub(crate) type FieldMemo = HashMap<(String, String), Option<DocType>>;

/// One member while it is being collected.
/// One file's arity checks: locals assigned after their declaration, and what
/// each callee takes once found.
struct ArityCx {
    written: HashSet<usize>,
    /// (root, fields, `:` call) -> (most arguments, fewest required).
    known: HashMap<Callee, Option<(usize, usize)>>,
}

type Callee = (Ref, Vec<String>, bool);

enum Arity {
    /// No definition in the workspace.
    NotFound,
    /// A definition that is not a plain function, takes `...`, or is out of budget.
    Unknown,
    /// (most arguments, fewest required).
    Known(usize, usize),
}

/// A documented parameter a caller must pass: not optional, not nil-able, not
/// `any`.
/// (most arguments, fewest required) of a function, `self` counted; `None`
/// when it takes `...`. A parameter is required only when its doc type says so
/// and the body does not test it for nil.
/// What a sent value surely is: a literal string, number or boolean, or a
/// table constructor.
fn sent_kind(v: &cfx_lua_syntax::SyntaxNode) -> Option<&'static str> {
    use cfx_lua_syntax::SyntaxKind::*;
    match v.kind() {
        TABLE_EXPR => Some("table"),
        LITERAL_EXPR => match v.first_token()?.kind() {
            STRING => Some("string"),
            NUMBER => Some("number"),
            TRUE_KW | FALSE_KW => Some("boolean"),
            _ => None,
        },
        _ => None,
    }
}

/// What a file's type engines read of the workspace (other files'
/// functions, globals, imports, aliases, classes, methods, fields, SQL
/// columns, declared events), each worked out once: the engine of the
/// file's field checks and those of its sent-value checks are built alike
/// (`Workspace::file_engine`). The sent-value checks share a plain engine
/// and one for each set of wanted types.
type EngineBase = (Vec<(String, DocType)>, Vec<crate::api::ClassDef>);

pub(crate) struct SendTypes<'t> {
    plain: std::cell::OnceCell<crate::types::FileTypes<'t>>,
    by_wants: std::cell::RefCell<Vec<(Vec<crate::luacats::DocType>, crate::types::FileTypes<'t>)>>,
    /// The aliases and classes the file's names reach.
    base: std::cell::OnceCell<EngineBase>,
    pub(crate) declared: std::cell::OnceCell<api::Declared>,
    overlay: &'t api::FileApi,
    side: Option<FileSide>,
    calls: &'t [(String, Vec<FunType>)],
    globals: &'t [(String, DocType)],
    /// The global fields a `---@type` declares (`Infer::declared_fields`).
    declared_fields: &'t [String],
    sql: &'t crate::types::SqlColumn<'t>,
    methods: &'t crate::types::ClassMethod<'t>,
    fields: &'t crate::types::ClassField<'t>,
}

/// A table constructor sent where each of `wants` is taken: the fields it
/// lacks in every one, then a named field none has, then a field whose value
/// surely does not fit, then the same inside its tables. `v`: the value
/// sent; `named`: it is a local set to the constructor, so the finding goes
/// on `v`; `path`: the keys from the value sent to this table (`opts.`).
fn table_sent(
    types: &crate::types::FileTypes<'_>,
    table: &cfx_lua_syntax::SyntaxNode,
    wants: &[crate::luacats::DocType],
    v: &cfx_lua_syntax::SyntaxNode,
    named: bool,
    text: &str,
    path: &str,
) -> Option<(crate::TextRange, String)> {
    // A class or a `{ a: T }` shape: missing in every one, or extra in every one.
    if let Some(found) = wants.iter().map(|w| types.table_against(table, w)).collect::<Option<Vec<_>>>() {
        if let Some((missing, _)) =
            found.iter().find(|(m, _)| !m.is_empty()).filter(|_| found.iter().all(|(m, _)| !m.is_empty()))
        {
            let list = missing.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join(", ");
            if named && !path.is_empty() {
                return Some((
                    v.text_range(),
                    format!(", but the table's `{}` lacks {list}.", path.trim_end_matches('.')),
                ));
            }
            return Some((
                if named { v.text_range() } else { table.text_range() },
                format!(", but the table lacks {list}."),
            ));
        }
        if let Some((range, name)) =
            found[0].1.iter().find(|(_, n)| found.iter().all(|(_, e)| e.iter().any(|(_, x)| x == n)))
        {
            return Some(if named {
                (v.text_range(), format!(", which has no field `{path}{name}` (the table sent sets it)."))
            } else {
                (*range, format!(", which has no field `{name}`."))
            });
        }
    } else if path.is_empty() {
        return None;
    }
    // A field whose value surely does not fit, in every one.
    let wrong: Vec<_> = wants.iter().map(|w| types.field_mismatches_against(table, w)).collect();
    if let Some((range, got, want)) =
        wrong[0].iter().find(|(r, _, _)| wrong.iter().all(|w| w.iter().any(|(x, _, _)| x == r)))
    {
        if named {
            let key = text[*range].trim_matches(['[', ']']);
            return Some((v.text_range(), format!(", but the table's `{path}{key}` is `{got}` where `{want}` fits.")));
        }
        return Some((*range, format!(", but `{got}` is given where `{want}` fits.")));
    }
    // The tables inside, against what every one takes there.
    let inner: Vec<_> = wants.iter().map(|w| types.nested_against(table, w)).collect();
    for (node, first, key) in &inner[0] {
        let mut taken = vec![first.clone()];
        for other in &inner[1..] {
            let Some((_, t, _)) = other.iter().find(|(n, _, _)| n == node) else { break };
            taken.push(t.clone());
        }
        if taken.len() != wants.len() || taken.iter().any(|t| doc_accepts(t, "table") == Some(false)) {
            continue;
        }
        let path = if key.starts_with('[') {
            format!("{}{key}.", path.trim_end_matches('.'))
        } else {
            format!("{path}{key}.")
        };
        if let Some(found) = table_sent(types, node, &taken, v, named, text, &path) {
            return Some(found);
        }
    }
    None
}

/// Whether a value of `kind` fits a `---@param` type: None when the type has
/// a member that is no basic type (a class, an alias, `any`).
fn doc_accepts(t: &crate::luacats::DocType, kind: &str) -> Option<bool> {
    use crate::luacats::DocType as D;
    let mut stack = vec![t];
    let mut fits = false;
    while let Some(t) = stack.pop() {
        let k = match t {
            D::Union(ps) => {
                stack.extend(ps);
                continue;
            }
            D::Optional(i) => {
                stack.push(i);
                continue;
            }
            D::Str(..) => "string",
            D::Int(_) => "number",
            D::Bool(_) => "boolean",
            D::Fun(_) => "function",
            D::Table(_) | D::Array(_) | D::Tuple(_) => "table",
            D::Generic(n, _) if n == "table" => "table",
            D::Name(n) => match n.as_str() {
                "integer" | "number" => "number",
                "string" => "string",
                "boolean" => "boolean",
                "nil" => "nil",
                "table" => "table",
                "function" => "function",
                _ => return None,
            },
            _ => return None,
        };
        fits |= k == kind;
    }
    Some(fits)
}

fn func_arity(f: &api::FuncDef) -> Option<(usize, usize)> {
    if f.params.iter().any(|p| p == "...") {
        return None;
    }
    let shift = usize::from(f.method);
    let required = f
        .param_types
        .iter()
        .enumerate()
        .rposition(|(i, t)| t.as_ref().is_some_and(required_type) && !f.nil_ok.get(i).copied().unwrap_or(false))
        .map_or(0, |i| i + 1);
    Some((f.params.len() + shift, required + shift))
}

fn required_type(t: &DocType) -> bool {
    match t {
        DocType::Optional(_) => false,
        DocType::Name(n) => !matches!(n.as_str(), "nil" | "any" | "unknown" | "..."),
        DocType::Union(ps) => ps.iter().all(required_type),
        DocType::Dots => false,
        _ => true,
    }
}

/// The most arguments a library function takes (its `---@overload`s included;
/// `None` for `...` or several declarations), and where it comes from. `None`:
/// not a library function.
fn library_arity(
    names: &crate::Names,
    callee: &cfx_lua_syntax::SyntaxNode,
) -> Option<(Option<usize>, crate::library::Origin)> {
    let path = crate::assist::expr_path(names, callee)?;
    let lib = crate::library::library();
    let items = lib.get(&path);
    let item = items.iter().find(|i| i.function)?;
    Some((library_max(lib, item, items.len()), item.origin))
}

fn library_max(lib: &crate::library::Library, item: &crate::library::LibItem, declarations: usize) -> Option<usize> {
    if declarations != 1 {
        return None;
    }
    let mut max = 0;
    let decl = lib.declaration(item);
    let doc = lib.doc(item);
    let lists = std::iter::once(decl.split_once('(')?.1)
        .chain(doc.lines().filter_map(|l| l.trim().strip_prefix("@overload")?.trim().strip_prefix("fun(")));
    for list in lists {
        // The parameter list up to its closing parenthesis.
        let mut depth = 0;
        let mut count = 0;
        let mut any = false;
        for c in list.chars() {
            match c {
                '(' | '<' | '{' | '[' => depth += 1,
                ')' | '>' | '}' | ']' if depth > 0 => depth -= 1,
                ')' => break,
                ',' if depth == 0 => count += 1,
                c if !c.is_whitespace() => any = true,
                _ => {}
            }
        }
        if list.split(')').next().is_some_and(|l| l.contains("...")) {
            return None;
        }
        max = max.max(if any { count + 1 } else { 0 });
    }
    Some(max)
}

pub(crate) struct Member {
    pub(crate) name: String,
    values: Vec<(Ref, Cx)>,
    doc: String,
    location: Option<(String, u32)>,
}

pub(crate) fn side_sees(asking: FileSide, other: FileSide) -> bool {
    match asking {
        FileSide::Client => matches!(other, FileSide::Client | FileSide::Shared | FileSide::Unknown),
        FileSide::Server => matches!(other, FileSide::Server | FileSide::Shared | FileSide::Unknown),
        FileSide::Shared | FileSide::Unknown => true,
    }
}

impl<'a> Q<'a> {
    fn new(ws: &'a Workspace, overlay: Option<(&'a str, &'a api::FileApi)>) -> Q<'a> {
        Q {
            ws,
            overlay,
            budget: Cell::new(BUDGET),
            nesting: Cell::new(0),
            states: RefCell::default(),
            exports: RefCell::default(),
            bound: RefCell::default(),
            state_pos: RefCell::default(),
        }
    }

    fn step(&self) -> bool {
        let b = self.budget.get();
        if b == 0 {
            return false;
        }
        self.budget.set(b - 1);
        true
    }

    /// A local of `file`.
    fn local_base(&self, cx: &Cx, decl: u32) -> Base {
        Base::Local { file: cx.file.clone(), decl, side: cx.side }
    }

    pub(crate) fn api(&self, file: &str) -> Option<&'a api::FileApi> {
        if let Some((k, a)) = self.overlay
            && k == file
        {
            return Some(a);
        }
        self.ws.files.get(file).map(|e| &e.api)
    }

    fn entry(&self, file: &str) -> Option<&'a FileEntry> {
        self.ws.files.get(file)
    }

    /// A file's resource and its path in it.
    pub(crate) fn file_place(&self, file: &str) -> Option<(usize, &'a str)> {
        self.entry(file).and_then(|e| Some((e.resource?, e.rel.as_str())))
    }

    /// The paths of a resource's files, relative to it.
    pub(crate) fn resource_rels(&self, id: usize) -> impl Iterator<Item = &'a str> + '_ {
        self.ws.resources[id].files.iter().filter_map(|f| self.entry(f)).map(|e| e.rel.as_str())
    }

    /// A resource's files: key and path relative to the resource.
    pub(crate) fn resource_files(&self, id: usize) -> impl Iterator<Item = (&'a str, &'a str)> + '_ {
        self.ws.resources[id].files.iter().filter_map(|f| Some((f.as_str(), self.entry(f)?.rel.as_str())))
    }

    /// A resource's folder.
    pub(crate) fn resource_root(&self, id: usize) -> &'a Path {
        &self.ws.resources[id].root
    }

    /// The state a file's own code runs in.
    fn cx_of(&self, file: &str, fallback: FileSide) -> Cx {
        match self.entry(file).and_then(|e| Some((e.resource?, e.side))) {
            Some((id, side)) => {
                let side = match side {
                    FileSide::Unknown => fallback,
                    s => s,
                };
                Cx { file: file.to_string(), res: Some(id), side }
            }
            None => Cx { file: file.to_string(), res: None, side: fallback },
        }
    }

    /// The files whose globals the state sees: the resource's files of that
    /// side and the manifest's `@res/file` imports.
    pub(crate) fn state_files(&self, res: Option<usize>, side: FileSide) -> Rc<Vec<&'a str>> {
        if let Some(v) = self.states.borrow().get(&(res, side)) {
            return v.clone();
        }
        let v = Rc::new(self.state_files_uncached(res, side));
        self.states.borrow_mut().insert((res, side), v.clone());
        v
    }

    fn state_pos(&self, res: Option<usize>, side: FileSide, files: &[&'a str]) -> StatePos<'a> {
        self.state_pos
            .borrow_mut()
            .entry((res, side))
            .or_insert_with(|| {
                let mut pos: HashMap<&'a str, usize> = HashMap::default();
                for (i, f) in files.iter().enumerate() {
                    pos.entry(*f).or_insert(i);
                }
                Rc::new(pos)
            })
            .clone()
    }

    fn state_files_uncached(&self, res: Option<usize>, side: FileSide) -> Vec<&'a str> {
        let ws = self.ws;
        let Some(id) = res else {
            return ws.files.iter().filter(|(_, e)| e.resource.is_none()).map(|(k, _)| k.as_str()).collect();
        };
        let r = &ws.resources[id];
        let mut out: Vec<&str> = r
            .files
            .iter()
            .filter(|f| ws.files.get(*f).is_some_and(|e| r.manifest.dynamic || side_sees(side, e.side)))
            .map(String::as_str)
            .collect();
        let m = &r.manifest;
        let lists: Vec<&Vec<String>> = match side {
            FileSide::Client => vec![&m.shared, &m.client],
            FileSide::Server => vec![&m.shared, &m.server],
            _ => vec![&m.shared, &m.client, &m.server],
        };
        for entry in lists.into_iter().flatten().filter(|p| p.starts_with('@')) {
            let Some((res, file)) = entry[1..].split_once('/') else { continue };
            let Some(&other) = ws.by_name.get(&res.to_lowercase()) else { continue };
            for f in &ws.resources[other].files {
                if ws.files.get(f).is_some_and(|e| crate::manifest::glob(file, &e.rel)) {
                    out.push(f.as_str());
                }
            }
        }
        for p in crate::plugins::ALL {
            p.state_files(self, side, &mut out);
        }
        out
    }

    /// The files that may define the anchor or its fields, with their state.
    fn anchor_files(&self, a: &Anchor) -> Vec<(&'a str, Cx)> {
        self.anchor_files_in(a, false)
    }

    /// `anchor_files`; for a global with `all`, every file of its state, not
    /// only those the index says define it (what a plugin's lazy fields read).
    fn anchor_files_in(&self, a: &Anchor, all: bool) -> Vec<(&'a str, Cx)> {
        match &a.base {
            Base::Class { name, res, .. } => {
                self.class_files(name, *res).into_iter().map(|f| (f, self.cx_of(f, FileSide::Unknown))).collect()
            }
            Base::Local { file, .. } | Base::Table { file, .. } => {
                let Some(k) =
                    self.ws.files.get_key_value(file.as_str()).map(|(k, _)| k.as_str()).or(self.overlay.map(|o| o.0))
                else {
                    return Vec::new();
                };
                vec![(k, self.cx_of(k, FileSide::Unknown))]
            }
            Base::Global { res, side, name } => {
                let files = self.state_files(*res, *side);
                // Only the files that define the global or a field of it, or
                // bind a class to it, hold its defs; the edited file's index
                // entry may be older than its overlay.
                let owners = self.ws.global_owners.get(name.as_str());
                let edited = self.overlay.map(|o| o.0);
                let mut out: Vec<(&str, Cx)> = match owners {
                    // Few owners: look them up instead of walking every file.
                    Some(o) if !all && o.len() < files.len() => {
                        let pos = self.state_pos(*res, *side, &files);
                        let mut hits: Vec<(usize, &'a str)> = o
                            .iter()
                            .map(String::as_str)
                            .chain(edited)
                            .filter_map(|f| pos.get_key_value(f).map(|(k, i)| (*i, *k)))
                            .collect();
                        hits.sort_unstable();
                        hits.dedup();
                        hits.into_iter().map(|(_, f)| (f, Cx { file: f.to_string(), res: *res, side: *side })).collect()
                    }
                    _ => files
                        .iter()
                        .filter(|f| all || owners.is_some_and(|o| o.contains(**f)) || edited == Some(**f))
                        .map(|f| (*f, Cx { file: f.to_string(), res: *res, side: *side }))
                        .collect(),
                };
                // The file being edited, before the index has it (a new, unsaved file).
                if let Some((k, _)) = self.overlay
                    && !self.ws.files.contains_key(k)
                    && self.cx_of(k, *side).res == *res
                {
                    out.push((k, Cx { file: k.to_string(), res: *res, side: *side }));
                }
                for p in crate::plugin::hooked(name) {
                    p.global_files(self, &a.path, *res, *side, &files, &mut out);
                }
                out
            }
        }
    }
}

/// A TypeScript function's signature as a doc function type: the types read
/// with the resource's declarations (`types`, by parameter; objects become
/// table shapes), the others left untyped.
fn ts_fun(params: &[(String, Option<String>, bool)], types: &[Option<DocType>], ret: Option<&DocType>) -> DocType {
    let params = params
        .iter()
        .enumerate()
        .map(|(i, (n, _, optional))| {
            let rest = n.starts_with("...");
            let ty = types.get(i).cloned().flatten().filter(|_| !rest);
            crate::luacats::FunParam { name: if rest { "...".into() } else { n.clone() }, ty, optional: *optional }
        })
        .collect();
    let rets =
        ret.map(|t| vec![crate::luacats::FunRet { ty: t.clone(), name: None, optional: false }]).unwrap_or_default();
    DocType::Fun(Box::new(FunType { params, rets, is_async: false }))
}

/// The type a doc name is a typo of (`booleanab`, `strng`, `Playre`, `String`):
/// one edit away, two for names of five letters or more (six for a declared
/// name, which must also start with the same letter), case aside; a builtin
/// wins a tie. `others`: the declared classes, aliases and enums. `hidden`: a
/// file that cannot be read may declare any name, so only a lowercase name
/// near a builtin counts.
fn near_type(name: &str, others: &[&str], hidden: bool) -> Option<String> {
    const BUILTIN: &[&str] = &[
        "nil",
        "any",
        "boolean",
        "number",
        "integer",
        "string",
        "table",
        "function",
        "thread",
        "userdata",
        "lightuserdata",
        "unknown",
    ];
    if hidden && (!name.starts_with(|c: char| c.is_ascii_lowercase()) || name.contains('.')) {
        return None;
    }
    let len = name.chars().count();
    let near = |b: &str, most: usize| {
        (b != name && b.len().abs_diff(name.len()) <= most).then(|| distance(name, b)).filter(|d| *d <= most)
    };
    let builtin = BUILTIN.iter().filter_map(|b| near(b, if len >= 5 { 2 } else { 1 }).map(|d| (d, false, *b)));
    // A declared name: same first letter (`OxItem` is not `ESXItem`), two
    // edits only from six letters (`order` is not `Offer`).
    let first = |s: &str| s.chars().next().map(|c| c.to_ascii_lowercase());
    let others = others
        .iter()
        .filter(|b| !hidden && first(b) == first(name))
        .filter_map(|b| near(b, if len >= 6 { 2 } else { 1 }).map(|d| (d, true, *b)));
    builtin.chain(others).min().map(|(_, _, b)| b.to_string())
}

/// The one field a misspelt field name stands for (`Itmes`, `items` for
/// `Items`): same first letter, one edit away, two from six letters; none on a
/// tie.
fn near_field(name: &str, fields: &[String]) -> Option<String> {
    let first = |s: &str| s.chars().next().map(|c| c.to_ascii_lowercase());
    let most = if name.chars().count() >= 6 { 2 } else { 1 };
    let mut best: Vec<(usize, &String)> = fields
        .iter()
        .filter(|f| first(f) == first(name) && f.len().abs_diff(name.len()) <= most)
        .map(|f| (if f.eq_ignore_ascii_case(name) { 0 } else { swap_distance(name, f) }, f))
        .filter(|(d, _)| *d <= most)
        .collect();
    best.sort();
    match best.as_slice() {
        [(_, f)] => Some((*f).clone()),
        [(a, f), (b, _), ..] if a < b => Some((*f).clone()),
        _ => None,
    }
}

/// Edit distance counting two neighbours swapped (`Itmes`) as one edit.
fn swap_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.to_lowercase().chars().collect(), b.to_lowercase().chars().collect());
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

/// Another language's name for a Lua type (`int`, `Object`).
fn lua_type_name(name: &str) -> Option<&'static str> {
    match name {
        "int" | "long" => Some("integer"),
        "float" | "double" => Some("number"),
        "bool" => Some("boolean"),
        "str" | "char" => Some("string"),
        "object" | "array" | "list" | "dict" | "map" | "record" => Some("table"),
        "func" | "callback" | "delegate" => Some("function"),
        "undefined" | "null" => Some("nil"),
        _ => None,
    }
}

/// Edit distance, for "did you mean" (short names only).
pub(crate) fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.to_lowercase().chars().collect(), b.to_lowercase().chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut prev = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let cur = row[j];
            row[j] = (prev + usize::from(a[i - 1] != b[j - 1])).min(row[j] + 1).min(row[j - 1] + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

fn side_name(s: FileSide) -> &'static str {
    match s {
        FileSide::Client => "client",
        FileSide::Server => "server",
        FileSide::Shared => "shared",
        FileSide::Unknown => "unknown",
    }
}

/// A signature written as `function A:m(x)` (`method`) shaped for a call
/// with `:` (`method_call`) or `.`: `self` added or dropped.
/// The side whose fields a class hides from `side`: the other one, when server
/// files and client files both declare fields of it.
fn split_side(side: FileSide, declared: impl Iterator<Item = FileSide>) -> Option<FileSide> {
    let other = match side {
        FileSide::Server => FileSide::Client,
        FileSide::Client => FileSide::Server,
        _ => return None,
    };
    let declared: Vec<FileSide> = declared.collect();
    (declared.contains(&side) && declared.contains(&other)).then_some(other)
}

/// The `---@type` above a write (`---@type 'day'|'night'|false` on a table field).
fn declared_type(d: &Def) -> Option<DocType> {
    if !d.doc.contains("@type") {
        return None;
    }
    // The index keeps the comment without its dashes.
    let block: String = d.doc.lines().map(|l| format!("---{l}\n")).collect();
    let (tags, _) = crate::luacats::parse_block(&block, crate::TextSize::from(0));
    tags.into_iter().find_map(|t| match t.tag {
        crate::luacats::Tag::Type { tys } => tys.into_iter().next(),
        _ => None,
    })
}

/// A field written as a cast (`a = {} as T`): the type it declares.
fn cast_type(d: &Def) -> Option<DocType> {
    match &d.value {
        Ref::Doc(t) if d.cast => Some(t.clone()),
        _ => None,
    }
}

/// The type a write gives its field: a literal (`15.0`, `'Shop'`), a
/// documented value, or what a library function returns (`vector3(...)`,
/// `joaat(...)`), for the writing file's game and native bridge.
fn written_type(
    d: &Def,
    game: crate::library::Game,
    side: FileSide,
    bridge: &dyn Fn() -> crate::manifest::NativeBridge,
) -> Option<DocType> {
    match &d.value {
        Ref::Doc(t) => Some(t.clone()),
        Ref::Call(callee) => {
            let Ref::Global(g) = callee.as_ref() else { return None };
            let mut rets = crate::library::library()
                .get(g)
                .iter()
                .filter(|i| i.function && crate::library::fits(i, game, side))
                .map(|i| crate::library::returns_in(g, i, bridge).into_iter().next());
            let first = rets.next()??;
            rets.all(|r| r.as_ref() == Some(&first)).then_some(first)
        }
        _ => None,
    }
}

/// `written_type`, and a top-level local of the writing file given as the
/// value (`M.SELECT = SELECT_POST` after `local SELECT_POST = "..."`): what
/// every write of that local gives.
fn written_type_in(q: &Q, d: &Def, file: &str, side: FileSide) -> Option<DocType> {
    let game = q.ws.game_of(file);
    let bridge = || q.ws.bridge_of(file);
    let Ref::Local(l) = &d.value else { return written_type(d, game, side, &bridge) };
    let api = q.api(file)?;
    let mut types: Vec<DocType> = Vec::new();
    for x in api.defs.iter().filter(|x| x.owner == api::Owner::Local(*l) && x.path.is_empty()) {
        let t = written_type(x, game, side, &bridge)?;
        if !types.contains(&t) {
            types.push(t);
        }
    }
    match types.len() {
        0 => None,
        1 => types.pop(),
        _ => Some(DocType::Union(types)),
    }
}

fn shift_self(funs: &mut [FunType], method: bool, method_call: bool) {
    // `signatures` gives the `---@overload`s first, the function last: an
    // overload is a plain `fun(self: A, x)`, only the function itself is `A:m`.
    let last = funs.len().saturating_sub(1);
    for (i, g) in funs.iter_mut().enumerate() {
        match (method && i == last, method_call) {
            // `function A:m(x)` called as `A.m(obj, x)`.
            (true, false) => {
                g.params.insert(0, crate::luacats::FunParam { name: "self".into(), ty: None, optional: false })
            }
            // `function A.m(self, x)` called as `A:m(x)`. A generic the
            // first parameter names is the receiver's type: `self` (ox_lib's
            // `new(class: <T> | OxClass): <T>` gives the class `obj:new()` is
            // called on).
            (false, true) if !g.params.is_empty() => {
                let first = g.params.remove(0);
                let mut gens = Vec::new();
                if let Some(t) = &first.ty {
                    generic_names(t, &mut gens);
                }
                if !gens.is_empty() {
                    for p in &mut g.params {
                        if let Some(t) = &mut p.ty {
                            rename(t, &gens, "self");
                        }
                    }
                    for r in &mut g.rets {
                        rename(&mut r.ty, &gens, "self");
                    }
                }
            }
            _ => {}
        }
    }
}

/// The `<T>` names (a `---@generic` of another file's function) a type holds
/// at its top, or as a member of a top union.
fn generic_names(t: &DocType, out: &mut Vec<String>) {
    match t {
        DocType::Name(n) if n.starts_with('<') && n.ends_with('>') => out.push(n.clone()),
        DocType::Optional(i) => generic_names(i, out),
        DocType::Union(ms) => ms.iter().for_each(|m| generic_names(m, out)),
        _ => {}
    }
}

/// Each name of `from` in `t` renamed `to`.
fn rename(t: &mut DocType, from: &[String], to: &str) {
    match t {
        DocType::Name(n) if from.contains(n) => *n = to.to_string(),
        DocType::Generic(_, items) | DocType::Union(items) | DocType::Tuple(items) => {
            items.iter_mut().for_each(|i| rename(i, from, to))
        }
        DocType::Array(i) | DocType::Optional(i) => rename(i, from, to),
        DocType::Table(fields) => fields.iter_mut().for_each(|f| rename(&mut f.ty, from, to)),
        DocType::Fun(f) => {
            for p in &mut f.params {
                if let Some(t) = &mut p.ty {
                    rename(t, from, to);
                }
            }
            for r in &mut f.rets {
                rename(&mut r.ty, from, to);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
