//! Following the files' `api::Ref`s across files and resources: the fields of a
//! table (a framework object, ox_lib's `lib`, `Config`), a function's
//! parameters and the value it returns, a module's return, and each resource's
//! exports. Every query has a step budget and a visited set, so cycles and huge
//! workspaces stay bounded; what the budget cuts is simply not offered.

use super::{FileEntry, FileSide, Workspace, key};

mod refs;
pub use refs::{FileRanges, TypeTarget};
use crate::api::{self, Def, FuncDef, Owner, Ref};
use crate::luacats::{DocType, FunType};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use crate::fx::{HashMap, HashSet};
use std::path::{Path, PathBuf};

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
    Global { res: Option<usize>, side: FileSide, name: String },
    /// A local of `file`, read in the state of `side` (what other files
    /// write on it is seen only where they run).
    Local { file: String, decl: u32, side: FileSide },
    Table { file: String, id: u32 },
    /// A value of a `---@class` (seen from a resource: its own declaration
    /// first, then any in the workspace, then the library).
    Class { name: String, res: Option<usize>, side: FileSide },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Anchor {
    base: Base,
    path: Vec<String>,
}

#[derive(Debug, Clone)]
enum Val {
    Anchor(Anchor),
    Func { file: String, id: u32, cx: Cx },
    /// A function known only by its doc type (`---@field getMoney fun(): number`).
    Fun(Rc<FunType>, Cx),
}

/// Type names that are not classes worth following.
fn builtin_type(n: &str) -> bool {
    matches!(
        n,
        "nil" | "any" | "unknown" | "boolean" | "true" | "false" | "number" | "integer" | "string" | "table" | "function" | "thread" | "userdata" | "lightuserdata" | "self"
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
    /// `importers` by module file and exported local.
    importers: RefCell<HashMap<(String, u32), Importers<'a>>>,
    /// Each state file's first position in `state_files`.
    state_pos: RefCell<HashMap<(Option<usize>, FileSide), StatePos<'a>>>,
}

/// A resource's exports before they are shown: resource, members, the side
/// each is registered on, complete.
pub(crate) type RawExports = (usize, Vec<Member>, Vec<FileSide>, bool);

/// The files whose globals a Lua state sees.
type StateFiles<'a> = Rc<Vec<&'a str>>;
type StatePos<'a> = Rc<HashMap<&'a str, usize>>;
/// The files importing a module's local, with the local each declares.
type Importers<'a> = Vec<(&'a str, u32)>;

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
    imports: &'t [(crate::TextSize, DocType)],
    import_classes: &'t [crate::TextSize],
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
        if let Some((missing, _)) = found.iter().find(|(m, _)| !m.is_empty()).filter(|_| found.iter().all(|(m, _)| !m.is_empty())) {
            let list = missing.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join(", ");
            if named && !path.is_empty() {
                return Some((v.text_range(), format!(", but the table's `{}` lacks {list}.", path.trim_end_matches('.'))));
            }
            return Some((if named { v.text_range() } else { table.text_range() }, format!(", but the table lacks {list}.")));
        }
        if let Some((range, name)) = found[0].1.iter().find(|(_, n)| found.iter().all(|(_, e)| e.iter().any(|(_, x)| x == n))) {
            return Some(if named { (v.text_range(), format!(", which has no field `{path}{name}` (the table sent sets it).")) } else { (*range, format!(", which has no field `{name}`.")) });
        }
    } else if path.is_empty() {
        return None;
    }
    // A field whose value surely does not fit, in every one.
    let wrong: Vec<_> = wants.iter().map(|w| types.field_mismatches_against(table, w)).collect();
    if let Some((range, got, want)) = wrong[0].iter().find(|(r, _, _)| wrong.iter().all(|w| w.iter().any(|(x, _, _)| x == r))) {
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
        let path = if key.starts_with('[') { format!("{}{key}.", path.trim_end_matches('.')) } else { format!("{path}{key}.") };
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
fn library_arity(names: &crate::Names, callee: &cfx_lua_syntax::SyntaxNode) -> Option<(Option<usize>, crate::library::Origin)> {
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
            importers: RefCell::default(),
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

    /// A local of `file`; one an `import { a }` declares is the module's own
    /// exported local, so what the module writes on it is found.
    fn local_base(&self, cx: &Cx, decl: u32) -> Base {
        let file = cx.file.as_str();
        let here = Base::Local { file: file.to_string(), decl, side: cx.side };
        let Some((path, name)) = self.api(file).and_then(|a| a.imported.iter().find(|(d, _, _)| *d == decl)).map(|(_, p, n)| (p.clone(), n.clone())) else {
            return here;
        };
        self.module_local(cx, &path, &name).unwrap_or(here)
    }

    /// `m.name` with `m` an `import * as m`: the module's exported local `name`.
    fn namespace_base(&self, cx: &Cx, decl: u32, name: &str) -> Option<Base> {
        let path = self.api(&cx.file)?.imported_all.iter().find(|(d, _)| *d == decl)?.1.clone();
        self.module_local(cx, &path, name)
    }

    /// The exported local `name` of the module `path` (as an import writes it)
    /// of `cx`'s file.
    fn module_local(&self, cx: &Cx, path: &str, name: &str) -> Option<Base> {
        let (id, rel) = self.ws.files.get(cx.file.as_str()).and_then(|e| Some((e.resource?, e.rel.clone())))?;
        let k = crate::tlua_modules::resolve(&rel, path)?;
        let root = &self.ws.resources[id].root;
        // A project's source sits under `src`: looked up on disk only then.
        let module = Some(super::key(&root.join(format!("{k}.tlua")))).filter(|m| self.api(m).is_some()).unwrap_or_else(|| super::key(&self.ws.module_file(root, &k)));
        let (_, d) = self.api(&module)?.exported_locals.iter().find(|(n, _)| n == name)?;
        Some(Base::Local { file: module, decl: *d, side: cx.side })
    }

    /// The files of `file`'s resource that import its exported local `decl`,
    /// with the local each import declares (`import { M } from './m'`).
    fn importers(&self, file: &str, decl: u32) -> Vec<(&'a str, u32)> {
        if let Some(v) = self.importers.borrow().get(&(file.to_string(), decl)) {
            return v.clone();
        }
        let v = self.importers_uncached(file, decl);
        self.importers.borrow_mut().insert((file.to_string(), decl), v.clone());
        v
    }

    fn importers_uncached(&self, file: &str, decl: u32) -> Vec<(&'a str, u32)> {
        let Some(name) = self.api(file).and_then(|a| a.exported_locals.iter().find(|(_, d)| *d == decl)).map(|(n, _)| n.as_str()) else { return Vec::new() };
        let Some((id, module)) = self.entry(file).and_then(|e| Some((e.resource?, crate::tlua_modules::key_of(&e.rel)))) else { return Vec::new() };
        let mut out = Vec::new();
        for (f, rel) in self.resource_files(id) {
            let Some(api) = self.api(f) else { continue };
            for (d, path, item) in &api.imported {
                if item == name && crate::tlua_modules::resolve(rel, path).is_some_and(|k| k.eq_ignore_ascii_case(&module)) {
                    out.push((f, *d));
                }
            }
        }
        out
    }

    /// The files that `import * as m` the module `file`, with `m`'s
    /// declaration in each.
    fn namespace_importers(&self, file: &str) -> Vec<(&'a str, u32)> {
        let Some((id, module)) = self.entry(file).and_then(|e| Some((e.resource?, crate::tlua_modules::key_of(&e.rel)))) else { return Vec::new() };
        let mut out = Vec::new();
        for (f, rel) in self.resource_files(id) {
            let Some(api) = self.api(f) else { continue };
            for (d, path) in &api.imported_all {
                if crate::tlua_modules::resolve(rel, path).is_some_and(|k| k.eq_ignore_ascii_case(&module)) {
                    out.push((f, *d));
                }
            }
        }
        out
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
            Base::Class { name, res, .. } => self.class_files(name, *res).into_iter().map(|f| (f, self.cx_of(f, FileSide::Unknown))).collect(),
            Base::Local { file, .. } | Base::Table { file, .. } => {
                let Some(k) = self.ws.files.get_key_value(file.as_str()).map(|(k, _)| k.as_str()).or(self.overlay.map(|o| o.0))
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
                        let mut hits: Vec<(usize, &'a str)> =
                            o.iter().map(String::as_str).chain(edited).filter_map(|f| pos.get_key_value(f).map(|(k, i)| (*i, *k))).collect();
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

    /// The defs of the anchor itself or of its direct fields.
    fn defs(&self, a: &Anchor, fields: bool) -> Vec<(&'a Def, Cx)> {
        self.defs_at(a, &a.path, fields)
    }

    /// The defs of `a.base` + `path` (a prefix of the anchor's path).
    fn defs_at(&self, a: &Anchor, path: &[String], fields: bool) -> Vec<(&'a Def, Cx)> {
        let mut out = Vec::new();
        if let Base::Class { name, side: class_side, .. } = &a.base {
            let ok = |d: &Def| if fields { d.path.len() == path.len() + 1 && d.path.starts_with(path) } else { d.path == path };
            // A write of another file runs in that file's state: a read on one
            // side sees that side's files and the shared ones, a shared read
            // only the shared ones.
            let sees = |f: &str| match (class_side, self.entry(f).map(|e| e.side)) {
                (_, None | Some(FileSide::Shared | FileSide::Unknown)) => true,
                (FileSide::Client | FileSide::Server, Some(s)) => s == *class_side,
                _ => false,
            };
            for (file, cx) in self.anchor_files(a) {
                let Some(api) = self.api(file) else { continue };
                for (owner, _) in api.class_binds.iter().filter(|(_, c)| c == name) {
                    out.extend(api.defs_of(owner).iter().filter(|d| ok(d)).map(|d| (d, cx.clone())));
                    // The fields other files write on the table the class binds:
                    // the global's other files, the files importing the module's
                    // table (`function M:f()` in a third file). Not the table
                    // itself: another file's `G = ...` is that file's value.
                    if path.is_empty() && !fields {
                        continue;
                    }
                    match owner {
                        Owner::Global(g) => {
                            // On the side the class is read on (a shared file's global is both sides'),
                            // in the files that write the global.
                            let side = if matches!(class_side, FileSide::Client | FileSide::Server) { *class_side } else { cx.side };
                            let owners = self.ws.global_owners.get(g.as_str());
                            let edited = self.overlay.map(|o| o.0);
                            for f in self.state_files(cx.res, side).iter().filter(|f| **f != file && (owners.is_some_and(|o| o.contains(**f)) || edited == Some(**f)) && sees(f)) {
                                let Some(fapi) = self.api(f) else { continue };
                                let fcx = Cx { file: f.to_string(), res: cx.res, side };
                                out.extend(fapi.defs_of(owner).iter().filter(|d| ok(d)).map(|d| (d, fcx.clone())));
                            }
                        }
                        Owner::Local(d) => {
                            for (f, local) in self.importers(file, *d).into_iter().filter(|(f, _)| sees(f)) {
                                let Some(fapi) = self.api(f) else { continue };
                                let fcx = self.cx_of(f, FileSide::Unknown);
                                out.extend(fapi.defs_of(&Owner::Local(local)).iter().filter(|d| ok(d)).map(|d| (d, fcx.clone())));
                            }
                        }
                        Owner::Table(_) => {}
                    }
                }
            }
            // A table two files bind the class to: its writes once.
            let mut seen = HashSet::default();
            out.retain(|(d, c)| seen.insert((c.file.clone(), d.offset)));
            return out;
        }
        let owner = match &a.base {
            Base::Class { .. } => unreachable!(),
            Base::Global { name, .. } => Owner::Global(name.clone()),
            Base::Local { decl, .. } => Owner::Local(*decl),
            Base::Table { id, .. } => Owner::Table(*id),
        };
        // A global read on one side: a shared file's write to it runs in that
        // side's state (`Core = CoreExports:getCore()` in a shared file).
        let side = match &a.base {
            Base::Global { side: s @ (FileSide::Client | FileSide::Server), .. } => Some(*s),
            _ => None,
        };
        for (file, mut cx) in self.anchor_files(a) {
            if let Some(s) = side
                && matches!(cx.side, FileSide::Shared | FileSide::Unknown)
            {
                cx.side = s;
            }
            let Some(api) = self.api(file) else { continue };
            for d in api.defs_of(&owner) {
                let ok = if fields {
                        d.path.len() == path.len() + 1 && d.path.starts_with(path)
                    } else {
                        d.path == path
                    };
                if ok {
                    out.push((d, cx.clone()));
                }
            }
        }
        // A module's exported local: the fields the files importing it write
        // on it (`function M.helper()` in an importer), as a class-bound
        // table's are found above. Not the local itself: an importer's
        // `import { M }` is not a value of it.
        if let Base::Local { file, decl, side } = &a.base
            && (fields || !path.is_empty())
        {
            // On the side the table is read on, the importers that run there
            // (a shared read sees the shared ones).
            let sees = |f: &str| match (side, self.entry(f).map(|e| e.side)) {
                (_, None | Some(FileSide::Shared | FileSide::Unknown)) => true,
                (FileSide::Client | FileSide::Server, Some(s)) => s == *side,
                _ => false,
            };
            for (f, local) in self.importers(file, *decl).into_iter().filter(|(f, _)| sees(f)) {
                let Some(fapi) = self.api(f) else { continue };
                let fcx = self.cx_of(f, FileSide::Unknown);
                let ok = |d: &Def| if fields { d.path.len() == path.len() + 1 && d.path.starts_with(path) } else { d.path == path };
                out.extend(fapi.defs_of(&Owner::Local(local)).iter().filter(|d| ok(d)).map(|d| (d, fcx.clone())));
            }
        }
        out
    }

    fn resolve(&self, r: &Ref, cx: &Cx, out: &mut Vec<Val>) {
        let depth = self.nesting.get();
        if depth >= MAX_NESTING || !self.step() {
            return;
        }
        self.nesting.set(depth + 1);
        self.resolve_inner(r, cx, out);
        self.nesting.set(depth);
    }

    fn resolve_inner(&self, r: &Ref, cx: &Cx, out: &mut Vec<Val>) {
        match r {
            Ref::Unknown => {}
            Ref::Global(n) => {
                out.push(Val::Anchor(Anchor { base: Base::Global { res: cx.res, side: cx.side, name: n.clone() }, path: Vec::new() }))
            }
            Ref::Local(d) => out.push(Val::Anchor(Anchor { base: self.local_base(cx, *d), path: Vec::new() })),
            Ref::Table(t) => out.push(Val::Anchor(Anchor { base: Base::Table { file: cx.file.clone(), id: *t }, path: Vec::new() })),
            Ref::Func(f) => out.push(Val::Func { file: cx.file.clone(), id: *f, cx: cx.clone() }),
            Ref::Field(object, name) => {
                let mut inner = Vec::new();
                self.resolve(object, cx, &mut inner);
                for v in inner {
                    if let Val::Anchor(mut a) = v
                        && a.path.len() < 16
                    {
                        a.path.push(name.clone());
                        out.push(Val::Anchor(a));
                    }
                }
            }
            Ref::Call(callee) => {
                let mut funcs = Vec::new();
                self.funcs_of_ref(callee, cx, &mut funcs, &mut HashSet::default());
                let found = !funcs.is_empty();
                for (f, mut fcx) in funcs {
                    // A function of a shared file runs in the caller's state.
                    if matches!(fcx.side, FileSide::Shared | FileSide::Unknown) && matches!(cx.side, FileSide::Client | FileSide::Server) {
                        fcx.side = cx.side;
                    }
                    if let Some(ret) = &f.ret {
                        self.resolve(ret, &fcx, out);
                    }
                }
                let docs = self.doc_funs(callee, cx);
                for (f, fcx) in &docs {
                    if let Some(r) = f.rets.first() {
                        self.resolve_doc(&r.ty, fcx, out);
                    }
                }
                // A library function (`GetEntityCoords`): its `---@return`.
                if !found
                    && docs.is_empty()
                    && let Ref::Global(name) = &**callee
                    && crate::library::function_for(name, self.ws.game_of(&cx.file), cx.side).is_some()
                    && let Some(ty) = crate::library::returns_for(name, self.ws.game_of(&cx.file), cx.side, || self.ws.bridge_of(&cx.file)).into_iter().next()
                {
                    self.resolve_doc(&ty, cx, out);
                }
            }
            Ref::Method(object, m) => {
                self.resolve_inner(&Ref::Call(Box::new(Ref::Field(object.clone(), m.clone()))), cx, out);
                if self.returns_object(object, m, cx) {
                    self.resolve(object, cx, out);
                }
            }
            Ref::Doc(t) => self.resolve_doc(t, cx, out),
            Ref::Require(module) => {
                if let Some(file) = self.module(module, cx)
                    && let Some(ret) = self.api(file).and_then(|a| a.ret.as_ref())
                {
                    let mcx = Cx { file: file.to_string(), res: cx.res, side: cx.side };
                    self.resolve(ret, &mcx, out);
                }
            }
            Ref::Export(res, name) => {
                // An empty resource: the one the file runs in.
                let res = match (res.is_empty(), cx.res) {
                    (false, _) => res.as_str(),
                    (true, Some(id)) => self.ws.resources[id].name.as_str(),
                    (true, None) => return,
                };
                for (value, vcx) in self.export_values(res, name, cx.side) {
                    self.resolve(&value, &vcx, out);
                }
            }
            Ref::Callback(event) => self.callback_results(event, cx, out),
        }
    }

    /// What a callback waited for returns, for the type inference: the
    /// `---@return` types its handlers on the other side agree on, when every
    /// handler is a documented function of the caller's resource (not escrow).
    pub(crate) fn callback_returns(&self, cx: &Cx, event: &str) -> Option<Vec<DocType>> {
        let other = match cx.side {
            FileSide::Client => FileSide::Server,
            FileSide::Server => FileSide::Client,
            _ => return None,
        };
        let res = cx.res?;
        if self.ws.resources[res].escrow || self.ws.resources[res].manifest.dynamic {
            return None;
        }
        let mut rets: Option<Vec<DocType>> = None;
        for file in self.ws.event_handler_files.get(event)? {
            let hcx = self.cx_of(file, FileSide::Unknown);
            if !matches!(hcx.side, FileSide::Shared) && hcx.side != other {
                continue;
            }
            if hcx.res != Some(res) {
                return None;
            }
            let fapi = self.api(file)?;
            for (_, handler, _) in fapi.event_handlers.iter().filter(|(n, ..)| n == event) {
                let Ref::Func(id) = handler else { return None };
                let f = fapi.funcs.get(*id as usize)?;
                if f.returns.is_empty() || rets.as_ref().is_some_and(|r| *r != f.returns) {
                    return None;
                }
                rets = Some(f.returns.clone());
            }
        }
        rets
    }

    /// What the handlers of a callback on the other side return (a call from
    /// a client file gets the server's). Nothing while a resource named like
    /// the callback (`shop:buy`: `shop`) cannot be read: its own handler may
    /// be there.
    fn callback_results(&self, event: &str, cx: &Cx, out: &mut Vec<Val>) {
        let other = match cx.side {
            FileSide::Client => FileSide::Server,
            FileSide::Server => FileSide::Client,
            _ => return,
        };
        let ws = self.ws;
        let owner = event.split(':').next().unwrap_or("");
        let unread = |id: usize| ws.resources[id].escrow || ws.resources[id].manifest.dynamic;
        if ws.resources.iter().enumerate().any(|(id, r)| unread(id) && r.name.eq_ignore_ascii_case(owner)) {
            return;
        }
        let files = ws.event_handler_files.get(event).into_iter().flatten();
        // A handler handing on something other than a table: not known.
        if files.clone().filter_map(|f| self.api(f)).any(|a| a.callback_sent.iter().any(|(n, r)| n == event && *r == Ref::Unknown)) {
            return;
        }
        for file in files {
            let hcx = self.cx_of(file, FileSide::Unknown);
            if !matches!(hcx.side, FileSide::Shared) && hcx.side != other {
                continue;
            }
            let Some(fapi) = self.api(file) else { continue };
            let hcx = Cx { side: other, ..hcx.clone() };
            for (_, handler, _) in fapi.event_handlers.iter().filter(|(n, ..)| n == event) {
                self.resolve(&Ref::Call(Box::new(handler.clone())), &hcx, out);
            }
            for (_, sent) in fapi.callback_sent.iter().filter(|(n, _)| n == event) {
                self.resolve(sent, &hcx, out);
            }
        }
    }

    /// The values a doc type stands for: class instances and function types.
    fn resolve_doc(&self, t: &DocType, cx: &Cx, out: &mut Vec<Val>) {
        if !self.step() {
            return;
        }
        match t {
            DocType::Optional(inner) => self.resolve_doc(inner, cx, out),
            DocType::Union(parts) => {
                for p in parts {
                    self.resolve_doc(p, cx, out);
                }
            }
            DocType::Name(n) | DocType::Generic(n, _) => {
                if !builtin_type(n) && self.class_exists(n, cx.res) {
                    let base = Base::Class { name: n.clone(), res: cx.res, side: cx.side };
                    out.push(Val::Anchor(Anchor { base, path: Vec::new() }));
                } else if let Some(base) = self.typeof_bound(n, cx) {
                    out.push(Val::Anchor(Anchor { base, path: Vec::new() }));
                }
            }
            DocType::Fun(f) => out.push(Val::Fun(Rc::new((**f).clone()), cx.clone())),
            _ => {}
        }
    }

    /// The value `type name = typeof v` names, `v` of the file declaring
    /// it: the first of the resource's files, then of the resources it names.
    fn typeof_bound(&self, name: &str, cx: &Cx) -> Option<Base> {
        let files = self.ws.alias_files.get(name)?;
        let homes: Vec<Option<usize>> = match cx.res {
            Some(r) => std::iter::once(r).chain(self.ws.related(r)).map(Some).collect(),
            None => vec![None],
        };
        for home in homes {
            for f in files {
                let Some(res) = self.ws.files.get(f).map(|e| e.resource) else { continue };
                if home.is_some() && res != home {
                    continue;
                }
                let Some((owner, _)) = self.api(f).and_then(|a| a.typeof_binds.iter().find(|(_, n)| n == name)) else { continue };
                return match owner {
                    Owner::Local(d) => Some(Base::Local { file: f.clone(), decl: *d, side: cx.side }),
                    Owner::Global(g) => Some(Base::Global { res, side: cx.side, name: g.clone() }),
                    _ => None,
                };
            }
        }
        None
    }

    fn class_exists(&self, name: &str, res: Option<usize>) -> bool {
        self.row_fields(name, res).is_some()
            || crate::sql_schema::rows_element(name).is_some_and(|e| self.row_fields(&e, res).is_some())
            || !self.class_files(name, res).is_empty() || crate::library::classes().contains_key(name)
    }

    /// The files that declare a class or bind values to it: the resource's own
    /// when it has any, else those of the resources its manifest names
    /// (`dependency`, `@res/` imports), else every one in the workspace; the
    /// open file too.
    fn class_files(&self, name: &str, res: Option<usize>) -> Vec<&'a str> {
        let mut out: Vec<&'a str> = Vec::new();
        if let Some(files) = self.ws.classes.get(name) {
            let of = |set: &[usize]| -> Vec<&'a str> {
                files.iter().filter(|f| self.entry(f).and_then(|e| e.resource).is_some_and(|r| set.contains(&r))).map(String::as_str).collect()
            };
            // One file: every tier gives it.
            let res = res.filter(|_| files.len() > 1);
            let own = res.map(|r| of(&[r])).unwrap_or_default();
            let related = if own.is_empty() { res.map(|r| of(&self.ws.related(r))).unwrap_or_default() } else { Vec::new() };
            out = if !own.is_empty() {
                own
            } else if !related.is_empty() {
                related
            } else {
                files.iter().map(String::as_str).collect()
            };
        }
        if let Some((k, api)) = self.overlay
            && !out.contains(&k)
            && (api.classes.iter().any(|c| c.name == name) || api.class_binds.iter().any(|(o, c)| c == name && !api.cast_binds.contains(o)))
        {
            out.push(k);
        }
        out
    }

    /// A class's `---@field`s and parents: workspace declarations, else the
    /// library's.
    fn class_defs(&self, name: &str, res: Option<usize>) -> Vec<(&'a api::ClassDef, Option<&'a str>)> {
        let mut out = Vec::new();
        for f in self.class_files(name, res) {
            if let Some(api) = self.api(f) {
                out.extend(api.classes.iter().filter(|c| c.name == name).map(|c| (c, Some(f))));
            }
        }
        if out.is_empty()
            && let Some(lib) = crate::library::classes().get(name)
        {
            out.extend(lib.iter().map(|c| (c, None)));
        }
        out
    }

    /// The fields of a database row class (`crate::sql_schema::select_row`):
    /// name, type and the column they come from, typed by the table the
    /// workspace's `.sql` files create (the resource's own first); `any` for
    /// a column no file declares. `None`: not a row, or `SELECT *` of a table
    /// no file creates.
    fn row_fields(&self, name: &str, res: Option<usize>) -> Option<Vec<(String, DocType, String)>> {
        let (table, fields) = crate::sql_schema::parse_row_class(name)?;
        let columns = self.ws.sql_columns(&table, res);
        let any = || DocType::Name("any".into());
        Some(match fields {
            None => columns?.iter().map(|c| (c.name.clone(), c.ty.clone(), format!("`{table}`.`{}`", c.name))).collect(),
            Some(fs) => fs
                .into_iter()
                .map(|(n, c)| {
                    let ty = columns.and_then(|cs| cs.iter().find(|x| !c.is_empty() && x.name.eq_ignore_ascii_case(&c))).map_or_else(any, |x| x.ty.clone());
                    let desc = if c.is_empty() { String::new() } else { format!("`{table}`.`{c}`") };
                    (n, ty, desc)
                })
                .collect(),
        })
    }

    /// A database row as the editor shows it: `{ name: string, price: string, ... }`.
    fn row_view(&self, name: &str, res: Option<usize>) -> Option<String> {
        if let Some(e) = crate::sql_schema::rows_element(name) {
            return self.row_view(&e, res).map(|v| format!("{v}[]"));
        }
        let fs = self.row_fields(name, res)?;
        let mut parts: Vec<String> = fs.iter().take(8).map(|(n, t, _)| format!("{n}: {}", crate::luacats::view(t))).collect();
        if fs.len() > 8 {
            parts.push("...".into());
        }
        Some(format!("{{ {} }}", parts.join(", ")))
    }

    /// The database row (or list of rows) `r` holds, as a table type of its
    /// columns: what a hover lists under a local the file cannot type. The
    /// value is followed as completion follows it (`rows[1]`, a loop's row).
    fn row_type(&self, r: &Ref, cx: &Cx) -> Option<DocType> {
        if let Ref::Doc(DocType::Name(n)) = r {
            return self.row_type_named(n, cx.res);
        }
        let mut vals = Vec::new();
        self.resolve(r, cx, &mut vals);
        let mut members = Vec::new();
        let mut seen = HashSet::default();
        for v in vals {
            if let Val::Anchor(a) = v {
                self.members(&a, &mut members, &mut seen);
            }
        }
        // The row classes the value reached; none for any other value.
        seen.iter()
            .filter(|a| a.path.is_empty())
            .filter_map(|a| if let Base::Class { name, res, .. } = &a.base { Some((name, *res)) } else { None })
            .filter(|(name, res)| self.row_fields(name, *res).is_some())
            .min()
            .and_then(|(name, res)| self.row_type_named(name, res))
    }

    fn row_type_named(&self, name: &str, res: Option<usize>) -> Option<DocType> {
        if let Some(e) = crate::sql_schema::rows_element(name) {
            return self.row_type_named(&e, res).map(|t| DocType::Array(Box::new(t)));
        }
        let fields = self.row_fields(name, res)?;
        Some(DocType::Table(fields.into_iter().map(|(n, ty, _)| crate::luacats::TableField { key: crate::luacats::Key::Name(n), ty, optional: false }).collect()))
    }

    /// The declared types of a class field, parents included.
    fn class_field_types(&self, name: &str, res: Option<usize>, field: &str, cx: &Cx) -> Vec<(DocType, Cx)> {
        let mut out = Vec::new();
        // A list of rows: its elements.
        if let Some(e) = crate::sql_schema::rows_element(name) {
            if field == "[]" && self.row_fields(&e, res).is_some() {
                out.push((DocType::Name(e), cx.clone()));
            }
            return out;
        }
        if let Some(fs) = self.row_fields(name, res) {
            return fs.into_iter().filter(|(n, _, _)| n == field).map(|(_, t, _)| (t, cx.clone())).collect();
        }
        let mut todo = vec![name.to_string()];
        let mut seen = HashSet::default();
        let mut sides = Vec::new();
        while let Some(c) = todo.pop() {
            if !seen.insert(c.clone()) || seen.len() > 32 {
                continue;
            }
            for (def, file) in self.class_defs(&c, res) {
                let fcx = file.map_or_else(|| cx.clone(), |f| self.cx_of(f, cx.side));
                if !def.fields.is_empty() {
                    sides.push(fcx.side);
                }
                out.extend(def.fields.iter().filter(|f| f.name == field).map(|f| (f.ty.clone(), fcx.clone())));
                todo.extend(def.parents.iter().cloned());
            }
        }
        if let Some(other) = split_side(cx.side, sides.into_iter()) {
            out.retain(|(_, c)| c.side != other);
        }
        out
    }

    /// `---@field name fun(...)` of the classes bound to the anchor's table.
    /// Through other names for the table too: a script's `Api = exports.lib:get()`
    /// reaches the library's own table and its class.
    /// `side`: where the call is, which picks a server or client declaration.
    fn class_field_funs(&self, a: &Anchor, side: FileSide) -> Vec<Val> {
        let mut out = Vec::new();
        let mut todo = vec![a.clone()];
        let mut seen: Vec<Anchor> = Vec::new();
        while let Some(a) = todo.pop() {
            if seen.contains(&a) || seen.len() >= 8 {
                continue;
            }
            seen.push(a.clone());
            for alias in self.aliases(&a, true) {
                if let (Base::Class { name, res, .. }, [field]) = (&alias.base, alias.path.as_slice()) {
                    let cx = Cx { file: String::new(), res: *res, side };
                    for (ty, fcx) in self.class_field_types(name, *res, field, &cx) {
                        let mut inner = Vec::new();
                        self.resolve_doc(&ty, &fcx, &mut inner);
                        out.extend(inner.into_iter().filter(|v| matches!(v, Val::Fun(..))));
                    }
                } else if alias.path.len() == 1 {
                    todo.push(alias);
                }
            }
        }
        out
    }

    /// Function types a callee has from doc comments.
    /// `obj:m()` gives `obj` itself: `m`, a documented function on the
    /// object's table or on a class of it (parents included), returns the
    /// type its first parameter takes (`---@generic T`, `---@param class T`,
    /// `---@return T`: ox_lib's `Class:new()`).
    fn returns_object(&self, object: &Ref, m: &str, cx: &Cx) -> bool {
        let same = |p: Option<&DocType>, r: Option<&DocType>| match (p, r) {
            (Some(p), Some(DocType::Name(r))) => match p {
                DocType::Name(n) => n == r,
                DocType::Union(us) => us.iter().any(|u| matches!(u, DocType::Name(n) if n == r)),
                _ => false,
            },
            _ => false,
        };
        let callee = Ref::Field(Box::new(object.clone()), m.to_string());
        if self.doc_funs(&callee, cx).iter().any(|(f, _)| same(f.params.first().and_then(|p| p.ty.as_ref()), f.rets.first().map(|r| &r.ty))) {
            return true;
        }
        let gives = |funcs: &[(&FuncDef, Cx)]| funcs.iter().any(|(f, _)| !f.method && same(f.param_types.first().and_then(|t| t.as_ref()), f.returns.first()));
        let mut funcs = Vec::new();
        self.funcs_of_ref(&callee, cx, &mut funcs, &mut HashSet::default());
        if gives(&funcs) {
            return true;
        }
        let mut vals = Vec::new();
        self.resolve(object, cx, &mut vals);
        let mut todo: Vec<(String, Option<usize>, FileSide)> = Vec::new();
        for v in vals {
            let Val::Anchor(a) = v else { continue };
            if !a.path.is_empty() {
                continue;
            }
            if let Base::Class { name, res, side } = &a.base {
                todo.push((name.clone(), *res, *side));
            }
            for b in self.bound_classes(&a.base).iter() {
                if let Base::Class { name, res, side } = b {
                    todo.push((name.clone(), *res, *side));
                }
            }
        }
        let mut seen = HashSet::default();
        while let Some((c, res, side)) = todo.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            let anchor = Anchor { base: Base::Class { name: c.clone(), res, side }, path: vec![m.to_string()] };
            let mut funcs = Vec::new();
            self.funcs_of_val(&Val::Anchor(anchor), &mut funcs, &mut HashSet::default());
            if gives(&funcs) {
                return true;
            }
            for (def, _) in self.class_defs(&c, res) {
                todo.extend(def.parents.iter().map(|p| (p.clone(), res, side)));
            }
        }
        false
    }

    fn doc_funs(&self, r: &Ref, cx: &Cx) -> Vec<(Rc<FunType>, Cx)> {
        let mut vals = Vec::new();
        self.resolve(r, cx, &mut vals);
        let mut out = Vec::new();
        for v in vals {
            match v {
                Val::Fun(f, fcx) => out.push((f, fcx)),
                Val::Anchor(a) => {
                    if let (Base::Class { name, res, .. }, [field]) = (&a.base, a.path.as_slice()) {
                        for (ty, fcx) in self.class_field_types(name, *res, field, cx) {
                            let mut inner = Vec::new();
                            self.resolve_doc(&ty, &fcx, &mut inner);
                            out.extend(inner.into_iter().filter_map(|v| match v {
                                Val::Fun(f, c) => Some((f, c)),
                                _ => None,
                            }));
                        }
                    } else if a.path.len() == 1 {
                        // `b.copy` with `b` given a class value (`local b =
                        // make()`): that class's member.
                        out.extend(self.class_field_funs(&a, cx.side).into_iter().filter_map(|v| match v {
                            Val::Fun(f, c) => Some((f, c)),
                            _ => None,
                        }));
                    }
                }
                Val::Func { .. } => {}
            }
        }
        out
    }

    fn type_views(&self, r: &Ref, cx: &Cx, depth: usize, out: &mut Vec<String>) {
        let mut push = |s: String| {
            if !out.contains(&s) && out.len() < 4 {
                out.push(s);
            }
        };
        if let Ref::Doc(t) = r {
            match t {
                // A database row: its fields, or nothing for a table no file creates.
                DocType::Name(n) if crate::sql_schema::parse_row_class(n).is_some() || crate::sql_schema::rows_element(n).is_some() => {
                    if let Some(v) = self.row_view(n, cx.res) {
                        push(v);
                    }
                }
                _ => push(crate::luacats::view(t)),
            }
            return;
        }
        let mut vals = Vec::new();
        self.resolve(r, cx, &mut vals);
        for v in vals {
            match v {
                Val::Fun(f, _) => push(crate::luacats::view(&DocType::Fun(Box::new((*f).clone())))),
                Val::Anchor(a) => match (&a.base, a.path.as_slice()) {
                    (Base::Class { name, res, .. }, []) => push(self.row_view(name, *res).unwrap_or_else(|| name.clone())),
                    (Base::Class { name, res, .. }, [field]) => {
                        for (t, _) in self.class_field_types(name, *res, field, cx) {
                            push(crate::luacats::view(&t));
                        }
                    }
                    _ if depth < 3 => {
                        for (d, dcx) in self.defs(&a, false) {
                            let mut inner = Vec::new();
                            self.type_views(&d.value, &dcx, depth + 1, &mut inner);
                            for s in inner {
                                push(s);
                            }
                        }
                    }
                    _ => {}
                },
                Val::Func { .. } => {}
            }
        }
    }

    /// ox_lib's `require`: `a.b` in the resource, `@res.a.b` in another.
    fn module(&self, module: &str, cx: &Cx) -> Option<&'a str> {
        let (res, path) = match module.strip_prefix('@') {
            Some(rest) => {
                let (r, p) = rest.split_once('.')?;
                (*self.ws.by_name.get(&r.to_lowercase())?, p)
            }
            None => (cx.res?, module),
        };
        let rel = path.replace('.', "/").to_lowercase();
        let candidates = [format!("{rel}.lua"), format!("{rel}/init.lua")];
        self.ws.resources[res]
            .files
            .iter()
            .find(|f| self.entry(f).is_some_and(|e| candidates.iter().any(|c| e.rel.eq_ignore_ascii_case(c))))
            .map(String::as_str)
    }

    /// Whether `r` is `exports['res']`, directly or through a name holding it
    /// (`CoreExports = exports['core']`).
    fn is_exports_proxy(&self, r: &Ref, cx: &Cx) -> bool {
        let mut vals = Vec::new();
        self.resolve(r, cx, &mut vals);
        let proxy = |a: &Anchor| matches!(&a.base, Base::Global { name, .. } if name == "exports") && a.path.len() == 1;
        vals.iter().any(|v| matches!(v, Val::Anchor(a) if proxy(a) || self.aliases(a, true).iter().any(proxy)))
    }

    fn funcs_of_ref(&self, r: &Ref, cx: &Cx, out: &mut Vec<(&'a FuncDef, Cx)>, seen: &mut HashSet<Anchor>) {
        let mut vals = Vec::new();
        self.resolve(r, cx, &mut vals);
        for v in vals {
            self.funcs_of_val(&v, out, seen);
        }
    }

    /// Whether every value `r` may hold is a function of the workspace:
    /// false when one is not followed (`tgiCore.getPlayer = Framework.GetPlayer`
    /// next to a local function), so what the found ones return is not all it
    /// may return.
    fn funcs_complete(&self, r: &Ref, cx: &Cx, seen: &mut HashSet<Anchor>) -> bool {
        let mut vals = Vec::new();
        self.resolve(r, cx, &mut vals);
        !vals.is_empty() && vals.iter().all(|v| self.val_complete(v, seen))
    }

    /// Every value `r` may hold is a table constructor the workspace has
    /// (`Config = {}`, `Config.Items = { ... }`): none is a call's result, a
    /// parameter or a doc type.
    fn tables_complete(&self, r: &Ref, cx: &Cx, seen: &mut HashSet<Anchor>) -> bool {
        if matches!(r, Ref::Table(_)) {
            return true;
        }
        let mut vals = Vec::new();
        self.resolve(r, cx, &mut vals);
        !vals.is_empty() && vals.iter().all(|v| matches!(v, Val::Anchor(a) if self.table_complete(a, true, seen)))
    }

    /// `value` false: another name of a value already known (`Config = {}` for
    /// `Config.Language`), complete with nothing set through it.
    fn table_complete(&self, a: &Anchor, value: bool, seen: &mut HashSet<Anchor>) -> bool {
        if !seen.insert(a.clone()) {
            return true;
        }
        if !self.step() {
            return false;
        }
        match &a.base {
            Base::Table { .. } if a.path.is_empty() => return true,
            Base::Class { .. } => return false,
            _ => {}
        }
        let defs = self.defs(a, false);
        let aliases = self.aliases(a, false);
        (!value || !defs.is_empty() || !aliases.is_empty())
            && defs.iter().all(|(d, dcx)| self.tables_complete(&d.value, dcx, seen))
            && aliases.iter().all(|al| self.table_complete(al, false, seen))
    }

    fn val_complete(&self, v: &Val, seen: &mut HashSet<Anchor>) -> bool {
        match v {
            Val::Func { file, id, .. } => self.api(file).is_some_and(|a| a.funcs.get(*id as usize).is_some()),
            Val::Anchor(a) => self.anchor_complete(a, true, seen),
            Val::Fun(..) => false,
        }
    }

    /// `value` false: another name of a slot already known (`Meter = {}`'s
    /// `level` for `function Meter.level()`), complete with nothing set
    /// through it.
    fn anchor_complete(&self, a: &Anchor, value: bool, seen: &mut HashSet<Anchor>) -> bool {
        if !seen.insert(a.clone()) {
            return true;
        }
        if !self.step() {
            return false;
        }
        if let Base::Global { name, side, .. } = &a.base
            && name == "exports"
            && let [res, export] = a.path.as_slice()
        {
            let vs = self.export_values(res, export, *side);
            return !vs.is_empty() && vs.iter().all(|(value, vcx)| self.funcs_complete(value, vcx, seen));
        }
        let defs = self.defs(a, false);
        let aliases = self.aliases(a, false);
        (!value || !defs.is_empty() || !aliases.is_empty())
            && defs.iter().all(|(d, dcx)| self.funcs_complete(&d.value, dcx, seen))
            && aliases.iter().all(|al| self.anchor_complete(al, false, seen))
    }

    fn funcs_of_val(&self, v: &Val, out: &mut Vec<(&'a FuncDef, Cx)>, seen: &mut HashSet<Anchor>) {
        match v {
            Val::Func { file, id, cx } => {
                if let Some(f) = self.api(file).and_then(|a| a.funcs.get(*id as usize)) {
                    out.push((f, cx.clone()));
                }
            }
            Val::Anchor(a) => {
                if !seen.insert(a.clone()) || !self.step() {
                    return;
                }
                // `CoreExports = exports['core']` then `CoreExports:getCore()`: the export.
                if let Base::Global { name, side, .. } = &a.base
                    && name == "exports"
                    && let [res, export] = a.path.as_slice()
                {
                    for (value, vcx) in self.export_values(res, export, *side) {
                        self.funcs_of_ref(&value, &vcx, out, seen);
                    }
                    return;
                }
                for (d, cx) in self.defs(a, false) {
                    self.funcs_of_ref(&d.value, &cx, out, seen);
                }
                for alias in self.aliases(a, false) {
                    self.funcs_of_val(&Val::Anchor(alias), out, seen);
                }
            }
            Val::Fun(..) => {}
        }
    }

    /// A computed write (`t[k] = v`) on the table or another name of it.
    fn computed_write(&self, a: &Anchor, seen: &mut HashSet<Anchor>) -> bool {
        if !seen.insert(a.clone()) || !self.step() {
            return false;
        }
        self.defs(a, true).iter().any(|(d, _)| d.path.last().is_some_and(|n| n == "[]")) || self.aliases(a, false).iter().any(|al| self.computed_write(al, seen))
    }

    fn members(&self, a: &Anchor, out: &mut Vec<Member>, seen: &mut HashSet<Anchor>) {
        self.members_on(a, None, out, seen);
    }

    /// `members`, for the side the walk started on: a class reached through a
    /// table (`---@class` above `t = {}` in a shared file) takes that side.
    fn members_on(&self, a: &Anchor, asking: Option<FileSide>, out: &mut Vec<Member>, seen: &mut HashSet<Anchor>) {
        let asking = asking.or(match &a.base {
            Base::Global { side: s @ (FileSide::Client | FileSide::Server), .. } | Base::Class { side: s @ (FileSide::Client | FileSide::Server), .. } => Some(*s),
            _ => None,
        });
        let a = &match (&a.base, asking) {
            (Base::Class { name, res, side: FileSide::Shared | FileSide::Unknown }, Some(s)) => {
                Anchor { base: Base::Class { name: name.clone(), res: *res, side: s }, path: a.path.clone() }
            }
            _ => a.clone(),
        };
        if !seen.insert(a.clone()) || !self.step() || out.len() >= MAX_MEMBERS {
            return;
        }
        for (d, cx) in self.defs(a, true) {
            let Some(name) = d.path.last().filter(|n| *n != "[]") else { continue };
            let value = (d.value.clone(), cx.clone());
            match out.iter_mut().find(|m| m.name == *name) {
                Some(m) => {
                    m.values.push(value);
                    if m.doc.is_empty() {
                        m.doc = d.doc.clone();
                    }
                }
                None => out.push(Member {
                    name: name.clone(),
                    values: vec![value],
                    doc: d.doc.clone(),
                    location: Some((cx.file.clone(), d.offset)),
                }),
            }
        }
        // A database row: its columns.
        if let Base::Class { name, res, .. } = &a.base
            && a.path.is_empty()
            && let Some(fs) = self.row_fields(name, *res)
        {
            let cx = Cx { file: String::new(), res: *res, side: FileSide::Server };
            for (n, ty, desc) in fs {
                if !out.iter().any(|m| m.name == n) {
                    out.push(Member { name: n, values: vec![(Ref::Doc(ty), cx.clone())], doc: desc, location: None });
                }
            }
            return;
        }
        // A class: its `---@field`s, then its parents'.
        if let Base::Class { name, res, side } = &a.base
            && a.path.is_empty()
        {
            let defs = self.class_defs(name, *res);
            let cxs: Vec<Cx> = defs
                .iter()
                .map(|(_, file)| match file {
                    Some(f) => self.cx_of(f, *side),
                    None => Cx { file: String::new(), res: *res, side: *side },
                })
                .collect();
            // A class whose fields server files and client files declare apart
            // (a library's functions per side): only the asking side's.
            let other = split_side(*side, defs.iter().zip(&cxs).filter(|((d, _), _)| !d.fields.is_empty()).map(|(_, c)| c.side));
            for ((def, file), cx) in defs.iter().zip(&cxs) {
                let file = *file;
                if other == Some(cx.side) {
                    continue;
                }
                for f in &def.fields {
                    let value = (Ref::Doc(f.ty.clone()), cx.clone());
                    match out.iter_mut().find(|m| m.name == f.name) {
                        Some(m) => {
                            m.values.push(value);
                            if m.doc.is_empty() {
                                m.doc = f.desc.clone();
                            }
                        }
                        None => out.push(Member {
                            name: f.name.clone(),
                            values: vec![value],
                            doc: f.desc.clone(),
                            location: file.map(|k| (k.to_string(), f.offset)),
                        }),
                    }
                }
                for p in &def.parents {
                    let parent = Anchor { base: Base::Class { name: p.clone(), res: *res, side: *side }, path: Vec::new() };
                    self.members_on(&parent, asking, out, seen);
                }
            }
        }
        // Fields a system loads on first use (`lib.<module>`).
        if let Base::Global { name, side, .. } = &a.base
            && a.path.is_empty()
            && crate::plugin::hooked(name).next().is_some()
        {
            let files: Vec<&str> = self.anchor_files_in(a, true).into_iter().map(|(f, _)| f).collect();
            for p in crate::plugin::hooked(name) {
                for (module, file) in p.lazy_fields(self, *side, &files) {
                    if !out.iter().any(|m| m.name == module) {
                        let mut m = Member { name: module.to_string(), values: Vec::new(), doc: String::new(), location: Some((file.to_string(), 0)) };
                        // `function lib.name()` in the module file gives the doc and value.
                        let sub = Anchor { base: a.base.clone(), path: vec![module.to_string()] };
                        if let Some((d, cx)) = self.defs(&sub, false).into_iter().next() {
                            m.values.push((d.value.clone(), cx.clone()));
                            m.doc = d.doc.clone();
                            m.location = Some((cx.file.clone(), d.offset));
                        }
                        out.push(m);
                    }
                }
            }
        }
        for alias in self.aliases(a, true) {
            self.members_on(&alias, asking, out, seen);
        }
        // What a system takes from its global's members.
        if let Base::Global { name, res, side } = &a.base
            && a.path.is_empty()
        {
            for p in crate::plugin::hooked(name) {
                p.filter_members(self, *res, *side, out);
            }
        }
    }

    /// Other names for the anchor: where `base.path[..k]` is assigned a value,
    /// that value's anchors with the rest of the path (`local C = Core` makes
    /// `C.Functions` also `Core.Functions`). `exact`: `k` may be the whole path.
    fn aliases(&self, a: &Anchor, exact: bool) -> Vec<Anchor> {
        let mut out = Vec::new();
        // `xPlayer.job.` through `---@field job ESXJob`.
        if let Base::Class { name, res, side } = &a.base
            && !a.path.is_empty()
            && (exact || a.path.len() > 1)
        {
            let cx = Cx { file: String::new(), res: *res, side: *side };
            for (ty, fcx) in self.class_field_types(name, *res, &a.path[0], &cx) {
                let mut vals = Vec::new();
                self.resolve_doc(&ty, &fcx, &mut vals);
                for v in vals {
                    if let Val::Anchor(mut inner) = v
                        && inner.path.len() + a.path.len() <= 16
                    {
                        inner.path.extend(a.path[1..].iter().cloned());
                        out.push(inner);
                    }
                }
            }
        }
        // `---@class C` on the assignment (`C = {}`, `local M = setmetatable({}, mt)`):
        // C's `---@field`s.
        if exact || !a.path.is_empty() {
            for base in self.bound_classes(&a.base).iter() {
                out.push(Anchor { base: base.clone(), path: a.path.clone() });
            }
        }
        let top = if exact { a.path.len() } else { a.path.len().saturating_sub(1) };
        for k in 0..=top {
            if !exact && k == a.path.len() {
                break;
            }
            for (d, cx) in self.defs_at(a, &a.path[..k], false) {
                let mut vals = Vec::new();
                self.resolve(&d.value, &cx, &mut vals);
                for v in vals {
                    if let Val::Anchor(mut inner) = v
                        && inner.path.len() + a.path.len() - k <= 16
                    {
                        inner.path.extend(a.path[k..].iter().cloned());
                        out.push(inner);
                    }
                }
            }
        }
        out
    }

    fn bound_classes(&self, base: &Base) -> Rc<Vec<Base>> {
        if let Some(v) = self.bound.borrow().get(base) {
            return v.clone();
        }
        let owner = match base {
            Base::Global { name, .. } => Owner::Global(name.clone()),
            Base::Local { decl, .. } => Owner::Local(*decl),
            Base::Table { id, .. } => Owner::Table(*id),
            Base::Class { .. } => return Rc::default(),
        };
        let a = Anchor { base: base.clone(), path: Vec::new() };
        // A global read on one side keeps that side (see `defs_at`).
        let asking = match base {
            Base::Global { side: s @ (FileSide::Client | FileSide::Server), .. } => Some(*s),
            _ => None,
        };
        let mut out = Vec::new();
        for (file, cx) in self.anchor_files(&a) {
            let Some(api) = self.api(file) else { continue };
            let side = match (asking, cx.side) {
                (Some(s), FileSide::Shared | FileSide::Unknown) => s,
                _ => cx.side,
            };
            for (_, c) in api.class_binds.iter().filter(|(o, _)| *o == owner) {
                out.push(Base::Class { name: c.clone(), res: cx.res, side });
            }
        }
        let v = Rc::new(out);
        self.bound.borrow_mut().insert(base.clone(), v.clone());
        v
    }

    fn item(&self, m: &Member) -> ApiItem {
        let mut funcs = Vec::new();
        let mut seen = HashSet::default();
        for (r, cx) in &m.values {
            self.funcs_of_ref(r, cx, &mut funcs, &mut seen);
            if !funcs.is_empty() {
                break;
            }
        }
        let f = funcs.first().map(|(f, _)| *f);
        let declared = m.values.iter().find_map(|(r, _)| match r {
            Ref::Doc(t) => Some(t),
            _ => None,
        });
        let doc_fun = declared.and_then(|t| match t {
            DocType::Fun(f) => Some(&**f),
            DocType::Optional(inner) => match &**inner {
                DocType::Fun(f) => Some(&**f),
                _ => None,
            },
            _ => None,
        });
        // `exports('Name', fn)` documents nothing itself: the doc is where the
        // value is defined (`---@deprecated` above `local function fn`).
        let doc = if m.doc.is_empty() {
            m.values
                .iter()
                .find_map(|(r, cx)| {
                    let owner = match r {
                        Ref::Local(d) => Owner::Local(*d),
                        Ref::Global(n) => Owner::Global(n.clone()),
                        _ => return None,
                    };
                    let api = self.api(&cx.file)?;
                    api.defs_of(&owner).iter().find(|d| d.path.is_empty() && !d.doc.is_empty()).map(|d| d.doc.clone())
                })
                .unwrap_or_default()
        } else {
            m.doc.clone()
        };
        let params = f.map(|f| f.params.clone()).or_else(|| {
            doc_fun.map(|d| d.params.iter().filter(|p| p.name != "self").map(|p| p.name.clone()).collect())
        });
        let ty = declared.map(crate::luacats::view).or_else(|| {
            let f = f?;
            let parts: Vec<String> = f
                .params
                .iter()
                .enumerate()
                .map(|(i, p)| match f.param_types.get(i).and_then(Option::as_ref) {
                    Some(t) => format!("{p}: {}", crate::luacats::view(t)),
                    None => p.clone(),
                })
                .collect();
            let rets: Vec<String> = f.returns.iter().map(crate::luacats::view).collect();
            (!f.param_types.is_empty() || !f.returns.is_empty()).then(|| {
                let mut s = format!("fun({})", parts.join(", "));
                if !rets.is_empty() {
                    s.push(':');
                    s.push_str(&rets.join(", "));
                }
                s
            })
        });
        ApiItem {
            name: m.name.clone(),
            params,
            ty,
            method: f.is_some_and(|f| f.method),
            doc,
            // A TypeScript source is no entry: its path as written.
            location: m.location.as_ref().and_then(|(file, o)| {
                let path = self.entry(file).map(|e| e.path.clone()).or_else(|| Some(PathBuf::from(file)).filter(|p| p.is_absolute() && p.is_file()))?;
                Some((path, *o))
            }),
            side: FileSide::Unknown,
        }
    }

    /// A global: its definitions in the state.
    fn global_item(&self, cx: &Cx, name: &str) -> Option<ApiItem> {
        let a = Anchor { base: Base::Global { res: cx.res, side: cx.side, name: name.to_string() }, path: Vec::new() };
        let defs = self.defs(&a, false);
        let (d, dcx) = defs.iter().find(|(d, _)| !d.doc.is_empty()).or(defs.first())?;
        let m = Member {
            name: name.to_string(),
            values: defs.iter().map(|(d, c)| (d.value.clone(), c.clone())).collect(),
            doc: d.doc.clone(),
            location: Some((dcx.file.clone(), d.offset)),
        };
        Some(self.item(&m))
    }

    /// A `.tlua` class table (`T = { ... } as I`, a plugin's `Class('C') as I`
    /// at the top of the file) and the required `fun` members of the
    /// interface `I` itself that neither its constructor nor a write on it in
    /// any file of the resource (or a file importing it) gives: TypeScript's
    /// `class C implements I`. A parent's members are its own class table's.
    fn unimplemented_members(&self, cx: &Cx, k: &str, parse: &crate::Parse, text: &str, names: &crate::Names) -> Vec<(crate::TextRange, String, Vec<String>)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let mut out = Vec::new();
        for stat in parse.syntax().descendants().filter(|n| matches!(n.kind(), LOCAL_STAT | ASSIGN_STAT)) {
            if stat.ancestors().any(|a| a.kind() == FUNC_BODY) || api::leading_doc(text, stat.text_range()).contains("@class") {
                continue;
            }
            let Some(value) = stat.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()).filter(|v| v.kind() == CAST_EXPR) else { continue };
            let Some(inner) = value.first_child().filter(api::class_table_value) else { continue };
            let Some(DocType::Name(class)) = value.children().find(|c| c.kind() == AS_TYPE).and_then(|a| a.first_child()).and_then(|t| crate::tlua::doc_type(&t)) else { continue };
            let owner = if stat.kind() == LOCAL_STAT {
                let Some(t) = stat.children().find(|c| c.kind() == LOCAL_NAME).and_then(|c| c.first_token()) else { continue };
                let Some(d) = names.decls.iter().position(|d| d.range.start() == t.text_range().start()) else { continue };
                Owner::Local(d as u32)
            } else {
                let Some(target) = stat.children().find(|c| c.kind() == VAR_LIST).and_then(|l| l.first_child()).filter(|t| t.kind() == NAME_EXPR) else { continue };
                let Some(t) = target.first_token() else { continue };
                match api::name_target(names, t.text_range()) {
                    Some(crate::names::Target::Global) => Owner::Global(t.text().to_string()),
                    Some(crate::names::Target::Decl(d)) if names.decls.get(d).is_some_and(|x| x.kind == crate::names::DeclKind::Local) => Owner::Local(d as u32),
                    _ => continue,
                }
            };
            let defs = self.class_defs(&class, cx.res);
            if !defs.iter().any(|(d, _)| d.interface) {
                continue;
            }
            let mut required: Vec<String> = Vec::new();
            for f in defs.iter().flat_map(|(d, _)| d.fields.iter()) {
                if matches!(f.ty, DocType::Fun(_)) && !required.contains(&f.name) {
                    required.push(f.name.clone());
                }
            }
            if required.is_empty() {
                continue;
            }
            // Given: the constructor's named fields, then every write on the table.
            let mut given: HashSet<String> = inner
                .children()
                .filter(|f| f.kind() == FIELD_NAMED)
                .filter_map(|f| f.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME).map(|t| t.text().to_string()))
                .collect();
            let mut wrote = |api: &api::FileApi, o: &Owner| {
                for d in api.defs_of(o) {
                    if let [name] = d.path.as_slice() {
                        given.insert(name.clone());
                    }
                }
            };
            match &owner {
                Owner::Global(_) => {
                    let files = cx.res.map(|r| self.ws.resources[r].files.as_slice()).unwrap_or_default();
                    for f in files.iter().map(String::as_str).chain(std::iter::once(k)) {
                        if let Some(a) = self.api(f) {
                            wrote(a, &owner);
                        }
                    }
                }
                Owner::Local(d) => {
                    if let Some(a) = self.api(k) {
                        wrote(a, &owner);
                    }
                    for (f, local) in self.importers(k, *d) {
                        if let Some(a) = self.api(f) {
                            wrote(a, &Owner::Local(local));
                        }
                    }
                    // `function m.T.f()` through `import * as m`.
                    let var = self.api(k).and_then(|a| a.exported_locals.iter().find(|(_, x)| x == d)).map(|(n, _)| n.clone());
                    for (f, m) in var.as_ref().map(|_| self.namespace_importers(k)).unwrap_or_default() {
                        if let (Some(a), Some(var)) = (self.api(f), &var) {
                            given.extend(a.defs_of(&Owner::Local(m)).iter().filter(|x| x.path.len() == 2 && x.path[0] == *var).map(|x| x.path[1].clone()));
                        }
                    }
                }
                Owner::Table(_) => {}
            }
            let missing: Vec<String> = required.into_iter().filter(|r| !given.contains(r)).collect();
            if !missing.is_empty() {
                out.push((value.text_range(), class, missing));
            }
        }
        out
    }

    /// The arguments every definition of `root.fields...` takes: the most, and
    /// the fewest it requires (documented, not optional, not nil-able), `self`
    /// of a `:` method counted.
    fn arity(&self, cx: &Cx, root: &Ref, fields: &[String]) -> Arity {
        let mut values: Vec<(Ref, Cx)> = Vec::new();
        let mut docs: Vec<String> = Vec::new();
        // The member's places: the class bound to each declares it too.
        let mut members: Vec<Anchor> = Vec::new();
        // `m.f` with `m` an `import * as m`: the module's own `f`.
        let namespace = match (root, fields.split_first()) {
            (Ref::Local(d), Some((first, rest))) => self.namespace_base(cx, *d, first).map(|base| Anchor { base, path: rest.to_vec() }),
            _ => None,
        };
        match (fields.split_last(), namespace) {
            (_, Some(a)) => {
                for (d, dcx) in self.defs(&a, false) {
                    values.push((d.value.clone(), dcx));
                    docs.push(d.doc.clone());
                }
                members.push(a);
            }
            (None, None) => {
                let base = match root {
                    Ref::Global(n) => Base::Global { res: cx.res, side: cx.side, name: n.clone() },
                    Ref::Local(d) => self.local_base(cx, *d),
                    _ => return Arity::Unknown,
                };
                for (d, dcx) in self.defs(&Anchor { base, path: Vec::new() }, false) {
                    values.push((d.value.clone(), dcx));
                    docs.push(d.doc.clone());
                }
            }
            (Some((last, parent)), None) => {
                let r = parent.iter().fold(root.clone(), |r, f| Ref::Field(Box::new(r), f.clone()));
                let mut vals = Vec::new();
                self.resolve(&r, cx, &mut vals);
                for v in vals {
                    match v {
                        // A class has `---@field`s besides what code sets.
                        Val::Anchor(Anchor { base: Base::Class { .. }, .. }) => return Arity::Unknown,
                        Val::Anchor(mut a) => {
                            a.path.push(last.clone());
                            for (d, dcx) in self.defs(&a, false) {
                                values.push((d.value.clone(), dcx));
                                docs.push(d.doc.clone());
                            }
                            members.push(a);
                        }
                        // A value known by its doc type only.
                        _ => return Arity::Unknown,
                    }
                }
            }
        }
        if values.is_empty() {
            return if self.budget.get() == 0 { Arity::Unknown } else { Arity::NotFound };
        }
        if docs.iter().any(|d| d.contains("@overload") || d.contains("@type") || d.contains("@vararg")) {
            return Arity::Unknown;
        }
        let (mut max, mut min) = (0, usize::MAX);
        // `---@field f fun(a, b?)` (an interface's member) of the class the
        // table is: one more definition, as LuaLS counts every one.
        for a in &members {
            for alias in self.aliases(a, true) {
                let (Base::Class { name, res, .. }, [field]) = (&alias.base, alias.path.as_slice()) else { continue };
                for (ty, _) in self.class_field_types(name, *res, field, cx) {
                    // `f?: fun(...)`: the function when it is set.
                    let ty = match ty {
                        DocType::Optional(t) => *t,
                        t => t,
                    };
                    let DocType::Fun(f) = ty else { continue };
                    if f.params.iter().any(|p| p.name == "...") {
                        return Arity::Unknown;
                    }
                    let required = f.params.iter().rposition(|p| !p.optional && p.ty.as_ref().is_some_and(required_type)).map_or(0, |i| i + 1);
                    max = max.max(f.params.len());
                    min = min.min(required);
                }
            }
        }
        for (r, vcx) in &values {
            // Another resource's API (ox_lib, a core's `Functions`) is seen in part:
            // its other definitions may sit behind a side check or a lazy loader.
            if vcx.res != cx.res {
                return Arity::Unknown;
            }
            let Ref::Func(id) = r else { return Arity::Unknown };
            let Some(f) = self.api(&vcx.file).and_then(|a| a.funcs.get(*id as usize)) else { return Arity::Unknown };
            let Some((most, fewest)) = func_arity(f) else { return Arity::Unknown };
            max = max.max(most);
            min = min.min(fewest);
        }
        if self.budget.get() == 0 {
            return Arity::Unknown;
        }
        Arity::Known(max, min)
    }

    /// `root.fields...` (a global when `fields` is empty).
    fn member_item(&self, cx: &Cx, root: &Ref, fields: &[String]) -> Option<ApiItem> {
        let Some((last, parent)) = fields.split_last() else {
            let Ref::Global(name) = root else { return None };
            return self.global_item(cx, name);
        };
        let r = parent.iter().fold(root.clone(), |r, f| Ref::Field(Box::new(r), f.clone()));
        let mut vals = Vec::new();
        self.resolve(&r, cx, &mut vals);
        let mut members = Vec::new();
        let mut seen = HashSet::default();
        for v in vals {
            if let Val::Anchor(a) = v {
                self.members(&a, &mut members, &mut seen);
            }
        }
        members.iter().find(|m| m.name == *last).map(|m| self.item(m))
    }

    fn provider(&self, name: &str) -> Option<usize> {
        let lower = name.to_lowercase();
        self.ws.by_name.get(&lower).copied().or_else(|| {
            self.ws.resources.iter().position(|r| r.manifest.provides.iter().any(|p| p.eq_ignore_ascii_case(name)))
        })
    }

    /// Every export of the resource answering for `name`: (name, values, doc,
    /// location, side registered on).
    /// A fresh query budget (each lint's lookups are bounded).
    pub(crate) fn reset_budget(&self) {
        self.budget.set(BUDGET);
    }

    pub(crate) fn exports_raw(&self, name: &str) -> Option<Rc<RawExports>> {
        let key = name.to_lowercase();
        if let Some(v) = self.exports.borrow().get(&key) {
            return v.clone();
        }
        // A resource whose export registration reads its own exports
        // (`local core = exports['ai-core']` in one of its files) asks again while
        // the list is being built: that inner ask sees none, instead of building
        // the list again at every level until the budget runs out.
        self.exports.borrow_mut().insert(key.clone(), None);
        let v = self.exports_uncached(name).map(Rc::new);
        self.exports.borrow_mut().insert(key, v.clone());
        v
    }

    fn exports_uncached(&self, name: &str) -> Option<RawExports> {
        let id = self.provider(name)?;
        let r = &self.ws.resources[id];
        // Through `provide`, only exports registered under the provided name
        // answer: `exports(...)` registers under the resource's own name.
        let own = r.name.eq_ignore_ascii_case(name);
        let mut members: Vec<Member> = Vec::new();
        let mut sides: Vec<FileSide> = Vec::new();
        // TypeScript sources are scanned, not parsed: a computed name there is
        // not seen, so their list is never taken as complete.
        let mut complete = !r.escrow
            && !r.manifest.dynamic
            && !r.foreign
            && r.ts.exports.is_empty()
            && !self.ws.duplicate_names.contains(&r.name.to_lowercase());
        let add = |members: &mut Vec<Member>, sides: &mut Vec<FileSide>, m: Member, side: FileSide| {
            match members.iter().position(|x| x.name == m.name) {
                Some(i) => {
                    if sides[i] != side {
                        sides[i] = if sides[i] == FileSide::Unknown || side == FileSide::Unknown { FileSide::Unknown } else { FileSide::Shared };
                    }
                    if members[i].doc.is_empty() {
                        members[i].doc = m.doc;
                    }
                    members[i].values.extend(m.values);
                }
                None => {
                    members.push(m);
                    sides.push(side);
                }
            }
        };
        for f in &r.files {
            let (Some(e), Some(api)) = (self.entry(f), self.api(f)) else { continue };
            let side = e.side;
            if api.dynamic_exports && api.exports_from.is_empty() {
                complete = false;
            }
            let cx0 = Cx { file: f.clone(), res: Some(id), side };
            for callee in &api.dynamic_export_calls {
                let mut funcs = Vec::new();
                self.funcs_of_ref(callee, &cx0, &mut funcs, &mut HashSet::default());
                // A wrapper (or one that cannot be read) registering unknown names.
                if funcs.is_empty() || funcs.iter().any(|(f, _)| f.wrapper.is_some()) {
                    complete = false;
                }
            }
            let cx = Cx { file: f.clone(), res: Some(id), side };
            for x in api.exports.iter().filter(|_| own) {
                let m = Member { name: x.name.clone(), values: vec![(x.value.clone(), cx.clone())], doc: x.doc.clone(), location: Some((f.clone(), x.offset)) };
                add(&mut members, &mut sides, m, side);
            }
            for c in &api.export_calls {
                let mut funcs = Vec::new();
                self.funcs_of_ref(&c.callee, &cx, &mut funcs, &mut HashSet::default());
                let wrapper = funcs.iter().find_map(|(f, _)| f.wrapper.as_ref());
                let derived = wrapper.is_some_and(|w| w.derived);
                let ours = match (funcs.is_empty(), wrapper) {
                    // A wrapper that cannot be read: trust its name.
                    (true, _) => own,
                    (false, Some(w)) => match &w.resource {
                        Some(res) => res.eq_ignore_ascii_case(name),
                        None => own,
                    },
                    (false, None) => false,
                };
                if ours {
                    let mut names = vec![c.name.clone()];
                    if derived {
                        // Both casings of the first letter.
                        let mut chars = c.name.chars();
                        if let Some(first) = chars.next() {
                            let rest: String = chars.collect();
                            for v in [format!("{}{rest}", first.to_uppercase()), format!("{}{rest}", first.to_lowercase())] {
                                if !names.contains(&v) {
                                    names.push(v);
                                }
                            }
                        }
                    }
                    for n in names {
                        let m = Member { name: n, values: vec![(c.value.clone(), cx.clone())], doc: c.doc.clone(), location: Some((f.clone(), c.offset)) };
                        add(&mut members, &mut sides, m, side);
                    }
                }
            }
            for t in api.exports_from.iter().filter(|_| own) {
                let mut vals = Vec::new();
                self.resolve(t, &cx, &mut vals);
                let mut found = Vec::new();
                for v in vals {
                    if let Val::Anchor(a) = v {
                        self.members(&a, &mut found, &mut HashSet::default());
                    }
                }
                if found.is_empty() {
                    complete = false;
                }
                for m in found {
                    add(&mut members, &mut sides, m, side);
                }
            }
        }
        // `export 'Name'` / `server_export 'Name'`: global functions.
        let none = Vec::new();
        let (client, server) = if own { (&r.manifest.client_exports, &r.manifest.server_exports) } else { (&none, &none) };
        for (list, side) in [(client, FileSide::Client), (server, FileSide::Server)] {
            for n in list {
                let cx = Cx { file: String::new(), res: Some(id), side };
                let anchor = Anchor { base: Base::Global { res: Some(id), side, name: n.clone() }, path: Vec::new() };
                let def = self.defs(&anchor, false).into_iter().next();
                let m = Member {
                    name: n.clone(),
                    values: vec![(Ref::Global(n.clone()), cx)],
                    doc: def.as_ref().map(|(d, _)| d.doc.clone()).unwrap_or_default(),
                    location: def.as_ref().map(|(d, cx)| (cx.file.clone(), d.offset)),
                };
                add(&mut members, &mut sides, m, side);
            }
        }
        // Exports of the TypeScript sources: parameters and doc as written.
        for e in &r.ts.exports {
            let ours = match &e.provided {
                None => own,
                Some(p) => p.eq_ignore_ascii_case(name),
            };
            if !ours {
                continue;
            }
            let cx = Cx { file: String::new(), res: Some(id), side: e.side };
            let values = e.params.as_ref().map(|ps| vec![(Ref::Doc(ts_fun(ps, &e.param_types, e.ret.as_ref())), cx)]).unwrap_or_default();
            let mut doc = String::new();
            if let Some(ps) = &e.params {
                let list: Vec<String> = ps.iter().map(|(n, t, o)| format!("{n}{}{}", if *o && !n.starts_with("...") { "?" } else { "" }, t.as_ref().map(|t| format!(": {t}")).unwrap_or_default())).collect();
                doc = format!("```ts\n{}({})\n```\n", e.name, list.join(", "));
            }
            doc.push_str(&e.doc);
            let m = Member { name: e.name.clone(), values, doc, location: Some((e.file.to_string_lossy().into_owned(), e.offset)) };
            add(&mut members, &mut sides, m, e.side);
        }
        // Exports of the JavaScript scripts (no parameters known).
        for (n, side) in r.js_exports.iter().filter(|_| own) {
            let m = Member { name: n.clone(), values: Vec::new(), doc: String::new(), location: None };
            add(&mut members, &mut sides, m, *side);
        }
        // Exports registered by hand through the export event.
        let prefixes = [format!("__cfx_export_{name}_"), format!("__cfx_export_{}_", r.name)];
        if self.ws.export_events.keys().any(|s| !s.ends_with("%s") && prefixes.iter().any(|p| s.starts_with(p.as_str()))) {
            complete = false;
        }
        Some((id, members, sides, complete))
    }

    fn export_values(&self, res: &str, name: &str, side: FileSide) -> Vec<(Ref, Cx)> {
        let Some(raw) = self.exports_raw(res) else { return Vec::new() };
        let (_, members, sides, _) = &*raw;
        // Per value: an export registered on both sides has a value for each.
        members
            .iter()
            .zip(sides)
            .filter(|(m, s)| m.name == name && side_sees(side, **s))
            .flat_map(|(m, _)| m.values.iter().cloned())
            .filter(|(_, cx)| side_sees(side, cx.side))
            // A shared file's value, called from one side, lives in that side's
            // state: `ESX` returned by a shared export has only that side's fields.
            .map(|(r, mut cx)| {
                if matches!(cx.side, FileSide::Shared | FileSide::Unknown) && matches!(side, FileSide::Client | FileSide::Server) {
                    cx.side = side;
                }
                (r, cx)
            })
            .collect()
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
    let rets = ret.map(|t| vec![crate::luacats::FunRet { ty: t.clone(), name: None, optional: false }]).unwrap_or_default();
    DocType::Fun(Box::new(FunType { params, rets, is_async: false }))
}

/// The type a doc name is a typo of (`booleanab`, `strng`, `Playre`, `String`):
/// one edit away, two for names of five letters or more (six for a declared
/// name, which must also start with the same letter), case aside; a builtin
/// wins a tie. `others`: the declared classes, aliases and enums. `hidden`: a
/// file that cannot be read may declare any name, so only a lowercase name
/// near a builtin counts.
fn near_type(name: &str, others: &[&str], hidden: bool) -> Option<String> {
    const BUILTIN: &[&str] = &["nil", "any", "boolean", "number", "integer", "string", "table", "function", "thread", "userdata", "lightuserdata", "unknown"];
    if hidden && (!name.starts_with(|c: char| c.is_ascii_lowercase()) || name.contains('.')) {
        return None;
    }
    let len = name.chars().count();
    let near = |b: &str, most: usize| (b != name && b.len().abs_diff(name.len()) <= most).then(|| distance(name, b)).filter(|d| *d <= most);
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

impl Workspace {
    /// The signatures of the documented functions other files define that a
    /// file calls through a global (`Send(...)`, `UiUtility.sendNui(...)` after
    /// `UiUtility.sendNui = NuiSend`, `Obj:m(...)`), by the callee as written:
    /// the `---@overload`s, then the function itself, shaped for that call. A
    /// callee with more than one definition, or one in the file, is left out.
    /// `strict` (`cfx.strict`): a function without `---@return` returns what
    /// its own `return`s give (`FuncDef::inferred_ret`).
    /// Whether a type that resource `theirs` writes names a class that means
    /// another one in resource `home` (a class only theirs declares is read
    /// from there, `visible_classes`).
    fn names_unclear(&self, home: usize, theirs: usize, types: &[DocType]) -> bool {
        let mut used = Vec::new();
        for t in types {
            super::type_names(t, &mut used);
        }
        used.iter().any(|n| match self.class_home(home, n) {
            Some(h) => Some(h) != self.class_home(theirs, n),
            // Theirs alone: only when no other resource declares it too.
            None => self.class_home(theirs, n).is_some() && self.class_unique_home(n).is_none(),
        })
    }

    /// The types other files declare for globals a file uses (`---@type Cfg`
    /// above `Config = ...`), by name: every such write the file's state sees.
    /// A global no other file declares is left out.
    pub(crate) fn ext_globals(&self, path: &Path, side: Option<FileSide>, overlay: &api::FileApi, globals: &[String]) -> Vec<(String, DocType)> {
        let (k, cx) = self.query_cx_as(path, side);
        let q = Q::new(self, Some((k.as_str(), overlay)));
        let mut out = Vec::new();
        for g in globals {
            q.budget.set(BUDGET);
            let mut vals = Vec::new();
            q.resolve(&Ref::Global(g.clone()), &cx, &mut vals);
            let mut types: Vec<DocType> = Vec::new();
            for v in &vals {
                let Val::Anchor(a) = v else { continue };
                if !matches!(a.base, Base::Global { .. }) || !a.path.is_empty() {
                    continue;
                }
                for (d, dcx) in q.defs(a, false) {
                    // Its own `---@type` or cast, not a documented value it is
                    // given (`G = param`), which leaves out its other writes.
                    let Ref::Doc(t) = &d.value else { continue };
                    if !d.cast && !d.doc.lines().any(|l| l.trim_start().starts_with("@type")) {
                        continue;
                    }
                    if dcx.file == k || types.contains(t) {
                        continue;
                    }
                    if let (Some(home), Some(theirs)) = (cx.res, self.files.get(&dcx.file).and_then(|e| e.resource))
                        && home != theirs
                        && self.names_unclear(home, theirs, std::slice::from_ref(t))
                    {
                        continue;
                    }
                    types.push(t.clone());
                }
                // `---@class M` / `M = {}` in another file binds the global
                // to the class (LuaLS): `self` in `function M:f()` here.
                for (file, dcx) in q.anchor_files(a) {
                    if file == k.as_str() {
                        continue;
                    }
                    let Some(api) = q.api(file) else { continue };
                    for (_, c) in api.class_binds.iter().filter(|(o, _)| matches!(o, api::Owner::Global(n) if n == g)) {
                        let t = DocType::Name(c.clone());
                        if !types.contains(&t) && (cx.res == dcx.res || !cx.res.zip(dcx.res).is_some_and(|(h, t2)| self.names_unclear(h, t2, std::slice::from_ref(&t)))) {
                            types.push(t);
                        }
                    }
                }
            }
            if types.is_empty() {
                types = self.given_global_type(&q, &k, &cx, &vals);
            }
            match types.len() {
                0 => {}
                1 => out.push((g.clone(), types.remove(0))),
                _ => out.push((g.clone(), DocType::Union(types))),
            }
        }
        out
    }

    /// The globals of `globals` that no other file of the file's state writes,
    /// whole or a field of (`G = v`, `G.x = v`, `G[k] = v`).
    pub(crate) fn globals_only_here(&self, path: &Path, side: Option<FileSide>, overlay: &api::FileApi, globals: &[String]) -> Vec<String> {
        let (k, cx) = self.query_cx_as(path, side);
        let q = Q::new(self, Some((k.as_str(), overlay)));
        let files = q.state_files(cx.res, cx.side);
        globals
            .iter()
            .filter(|g| !files.iter().any(|f| *f != k.as_str() && self.global_owners.get(g.as_str()).is_some_and(|o| o.contains(*f))))
            .cloned()
            .collect()
    }

    /// What a global no file declares is given, when only other files write
    /// it and every write gives a class (a call's documented return, an
    /// export's: `G = mk()`, `Social = exports.lib:Social()`) or a type of its
    /// own (`written_type`); one other value (a table, a parameter, an
    /// unknown call) leaves it untyped.
    fn given_global_type(&self, q: &Q, k: &str, cx: &Cx, vals: &[Val]) -> Vec<DocType> {
        let mut types: Vec<DocType> = Vec::new();
        for v in vals {
            let Val::Anchor(a) = v else { return Vec::new() };
            if !matches!(a.base, Base::Global { .. }) || !a.path.is_empty() {
                return Vec::new();
            }
            for (d, dcx) in q.defs(a, false) {
                // A file that writes it reads its own value (one bridge file
                // of several, loaded at run time).
                if dcx.file == k {
                    return Vec::new();
                }
                let mut given = Vec::new();
                match (&d.value, written_type(d, q.ws.game_of(&dcx.file), dcx.side, &|| q.ws.bridge_of(&dcx.file))) {
                    // A literal (`G = 5`), not a parameter of that type; or a
                    // library call (`tostring(x)`).
                    (Ref::Doc(_), Some(t)) if q.api(&dcx.file).is_some_and(|a| a.literal_defs.contains(&d.offset)) => given.push(t),
                    (Ref::Call(_), Some(t)) => given.push(t),
                    // A call's value only: a documented parameter given to a
                    // global is left out on purpose (`global_from_a_typed_local`).
                    (Ref::Call(_) | Ref::Method(..), None) => {
                        let mut out = Vec::new();
                        q.resolve(&d.value, &dcx, &mut out);
                        for o in &out {
                            match o {
                                Val::Anchor(Anchor { base: Base::Class { name, .. }, path }) if path.is_empty() => given.push(DocType::Name(name.clone())),
                                _ => return Vec::new(),
                            }
                        }
                    }
                    _ => return Vec::new(),
                }
                if given.is_empty() {
                    return Vec::new();
                }
                for t in given {
                    if let (Some(home), Some(theirs)) = (cx.res, dcx.res)
                        && home != theirs
                        && self.names_unclear(home, theirs, std::slice::from_ref(&t))
                    {
                        return Vec::new();
                    }
                    if !types.contains(&t) {
                        types.push(t);
                    }
                }
            }
        }
        types
    }

    /// `Config.text.title` where every write of that field has a type of its
    /// own (`written_type`): those types, keyed by the path as the file writes
    /// it. A field any write gives another value (a parameter, a table) stays
    /// unknown.
    /// The second list: the paths whose type a `---@type` or a cast declares.
    pub(crate) fn ext_global_fields(&self, path: &Path, side: Option<FileSide>, overlay: &api::FileApi, reads: &[String]) -> (Vec<(String, DocType)>, Vec<String>) {
        let (k, cx) = self.query_cx_as(path, side);
        let q = Q::new(self, Some((k.as_str(), overlay)));
        let mut out = Vec::new();
        let mut declared_paths = Vec::new();
        'read: for read in reads {
            q.budget.set(BUDGET);
            let mut parts = read.split('.');
            let Some(root) = parts.next() else { continue };
            let r = parts.fold(Ref::Global(root.to_string()), |r, f| Ref::Field(Box::new(r), f.to_string()));
            let mut vals = Vec::new();
            q.resolve(&r, &cx, &mut vals);
            let mut types: Vec<DocType> = Vec::new();
            let mut all_declared = true;
            for v in &vals {
                let Val::Anchor(a) = v else { continue 'read };
                // Through each table the path passes (`Other.s.deep` in `Other = { s = { deep = true } }`).
                let mut anchors = vec![a.clone()];
                let mut i = 0;
                while i < anchors.len() && anchors.len() < 16 {
                    for alias in q.aliases(&anchors[i], true) {
                        if !anchors.contains(&alias) {
                            anchors.push(alias);
                        }
                    }
                    i += 1;
                }
                let defs: Vec<(&Def, Cx)> = anchors.iter().flat_map(|a| q.defs(a, false)).collect();
                // A field declared with `---@type` is that type, whatever is
                // written to it later (as in LuaLS).
                let declared: Vec<DocType> = defs.iter().filter_map(|(d, _)| declared_type(d).or_else(|| cast_type(d))).collect();
                if !declared.is_empty() {
                    for t in declared {
                        if !types.contains(&t) {
                            types.push(t);
                        }
                    }
                    continue;
                }
                all_declared = false;
                for (d, dcx) in defs {
                    let Some(t) = written_type_in(&q, d, &dcx.file, dcx.side) else { continue 'read };
                    if !types.contains(&t) {
                        types.push(t);
                    }
                }
            }
            // `integer` and `number` together read as `number`.
            if types.iter().any(|t| matches!(t, DocType::Name(n) if n == "number")) {
                types.retain(|t| !matches!(t, DocType::Name(n) if n == "integer"));
            }
            if !types.is_empty() && all_declared {
                declared_paths.push(read.clone());
            }
            match types.len() {
                0 => {}
                1 => out.push((read.clone(), types.remove(0))),
                _ => out.push((read.clone(), DocType::Union(types))),
            }
        }
        (out, declared_paths)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ext_calls(&self, path: &Path, side: Option<FileSide>, overlay: &api::FileApi, text: &str, names: &crate::Names, parse: &crate::Parse, strict: bool) -> Vec<(String, Vec<FunType>)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let mut out: Vec<(String, Vec<FunType>)> = Vec::new();
        let mut tried: HashSet<String> = HashSet::default();
        let (k, cx) = self.query_cx_as(path, side);
        let q = Q::new(self, Some((k.as_str(), overlay)));
        let declared = self.declared(path, overlay);
        // Callbacks waited for: the waiting function as documented, with what
        // the callback's handlers return.
        let mut callbacks: Vec<(String, String)> = Vec::new();
        // `pcall(F, a)` calls `F` too; `F.g` read as a value (`local f =
        // F.g`, `{ g = F.g }`) is kept for its signature, keyed as the callee
        // it would be.
        let sites = parse.syntax().descendants().filter(|n| matches!(n.kind(), CALL_EXPR | METHOD_CALL_EXPR)).flat_map(|c| {
            let inner = crate::types::pcall_target(text, &c).map(|(f, key, shift)| (c.clone(), Some((f, key, shift))));
            std::iter::once((c, None)).chain(inner)
        });
        let reads = parse.syntax().descendants().filter(crate::types::is_value_read).filter_map(|e| {
            let key = crate::types::callee_key(text, names, &e)?;
            Some((e.clone(), Some((e, key, 0))))
        });
        for (call, pcalled) in sites.chain(reads) {
            if self.cancelled() {
                break;
            }
            let value_read = call.kind() == INDEX_EXPR;
            let key = match &pcalled {
                Some((_, key, _)) => key.clone(),
                None => {
                    let Some(key) = crate::types::ext_call_key(text, names, &call) else { continue };
                    if let Some(cb) = crate::types::callback_key(text, &call)
                        && !callbacks.iter().any(|(c, _)| *c == cb)
                    {
                        callbacks.push((cb, key.clone()));
                    }
                    key
                }
            };
            if tried.contains(&key) {
                continue;
            }
            let Some(callee) = (match &pcalled {
                Some((f, _, _)) => Some(f.clone()),
                None => call.first_child(),
            }) else {
                continue;
            };
            let method_call = pcalled.is_none() && call.kind() == METHOD_CALL_EXPR;
            // A native or Lua library function.
            if !method_call && library_arity(names, &callee).is_some() {
                continue;
            }
            // No argument to check: kept for what it returns.
            let no_args = !value_read && call.children().find(|c| c.kind() == ARG_LIST).is_none_or(|a| a.children().nth(pcalled.as_ref().map_or(0, |p| p.2)).is_none());
            let Some((root, mut fields)) = self.callee_chain(&cx, text, names, &callee) else { continue };
            // A local of the same name (the callee is keyed by its text) is not the
            // global; a lone local holding a function is followed (`local send = F`).
            match root {
                Ref::Global(_) => {}
                Ref::Local(d) if crate::types::keyed_local(names, d as usize, &key) => {}
                _ => continue,
            }
            // A local inside a function is kept only as its first value
            // (`local api = exports.res` in a handler): that value.
            let root = match root {
                Ref::Local(d) => overlay.inner.binary_search_by_key(&d, |(x, _)| *x).ok().map_or(Ref::Local(d), |i| overlay.inner[i].1.clone()),
                r => r,
            };
            tried.insert(key.clone());
            // `exports.res:f(a)`: the `:` passes the proxy, which FiveM drops, so
            // `a` is f's first parameter; `exports.res.f(a)` loses `a` (left alone).
            q.budget.set(BUDGET);
            let object = fields.iter().take(fields.len().saturating_sub(usize::from(!method_call))).fold(root.clone(), |r, f| Ref::Field(Box::new(r), f.clone()));
            let export_call = q.is_exports_proxy(&object, &cx);
            if export_call && !method_call {
                continue;
            }
            // `declare export 'res'.name(a: T): R`: what the call takes and gives,
            // over what the resource's code says.
            if export_call
                && let Some(m) = api::method_name(&call)
                && let Ref::Field(_, res) = &object
                && let Some((.., f)) = declared.exports.iter().find(|(r, n, _)| r == res && n == m.text())
            {
                out.push((key.clone(), vec![f.clone()]));
                continue;
            }
            if method_call {
                let Some(m) = api::method_name(&call) else { continue };
                fields.push(m.text().to_string());
            }
            let r = fields.iter().fold(root, |r, f| Ref::Field(Box::new(r), f.clone()));
            let mut found: Vec<(&FuncDef, Cx)> = Vec::new();
            q.funcs_of_ref(&r, &cx, &mut found, &mut HashSet::default());
            // The same function reached more than once (`Core` set in a client and a
            // shared file); different functions only when their signatures agree.
            let mut defs: Vec<&(&FuncDef, Cx)> = Vec::new();
            for d in &found {
                if !defs.iter().any(|e| e.1.file == d.1.file && e.0.offset == d.0.offset) {
                    defs.push(d);
                }
            }
            // An export known only by its doc type (a TypeScript export's
            // signature): every value the callee may hold is that one type.
            if defs.is_empty() {
                let mut found = Vec::new();
                q.resolve(&r, &cx, &mut found);
                // `exports.res:f`: the values the export holds.
                let mut vals = Vec::new();
                for v in found {
                    match v {
                        Val::Anchor(Anchor { base: Base::Global { name, side, .. }, path }) if name == "exports" && path.len() == 2 => {
                            for (value, vcx) in q.export_values(&path[0], &path[1], side) {
                                q.resolve(&value, &vcx, &mut vals);
                            }
                        }
                        // `Api.f` where `---@class Api` sits on `Api = {}`: the
                        // class's `---@field f fun(...)`.
                        Val::Anchor(a) => {
                            let funs = q.class_field_funs(&a, cx.side);
                            if funs.is_empty() {
                                vals.push(Val::Anchor(a));
                            } else {
                                vals.extend(funs);
                            }
                        }
                        v => vals.push(v),
                    }
                }
                let funs: Vec<&FunType> = vals.iter().filter_map(|v| if let Val::Fun(f, _) = v { Some(f.as_ref()) } else { None }).collect();
                if let Some(&g) = funs.first()
                    && funs.len() == vals.len()
                    && funs.iter().all(|h| *h == g)
                    && (g.params.iter().any(|p| p.ty.is_some()) || !g.rets.is_empty())
                {
                    if no_args && g.rets.is_empty() {
                        tried.remove(&key);
                        continue;
                    }
                    let mut funs = vec![g.clone()];
                    // `obj:f(x)` on a `fun(self, x)` field: the `:` fills `self`.
                    if !export_call {
                        shift_self(&mut funs, false, method_call);
                    }
                    out.push((key, funs));
                }
                continue;
            }
            let Some(&&(f, _)) = defs.first() else { continue };
            // A type guard, under its own key (`Infer::guard_effect`).
            if let Some((i, ty)) = f.guard.clone().filter(|_| !defs.iter().any(|d| d.1.file == k) && defs.iter().all(|d| d.0.guard == f.guard)) {
                let p = crate::luacats::FunParam { name: i.to_string(), ty: Some(ty), optional: false };
                out.push((format!("{key} guard"), vec![FunType { params: vec![p], rets: Vec::new(), is_async: false }]));
            }
            let Some(mut funs) = self.signatures(&q, &k, &cx, &r, &defs, strict) else { continue };
            // A `---@field` of the table's class is one more definition (a
            // server-only signature beside a client function, read from a
            // shared file): checked only when it agrees.
            let mut found = Vec::new();
            q.resolve(&r, &cx, &mut found);
            let agree = found.into_iter().all(|v| match v {
                Val::Anchor(a) => q.class_field_funs(&a, cx.side).iter().all(|g| matches!(g, Val::Fun(g, _) if funs.contains(g))),
                _ => true,
            });
            if !agree {
                continue;
            }
            if no_args && funs.iter().all(|g| g.rets.is_empty()) {
                // A later call with arguments may still need the parameters.
                tried.remove(&key);
                continue;
            }
            if !export_call {
                shift_self(&mut funs, f.method, method_call);
            }
            out.push((key, funs));
        }
        for (cb, key) in callbacks {
            let Some(rets) = q.callback_returns(&cx, &cb) else { continue };
            let rets: Vec<_> = rets.into_iter().map(|t| crate::luacats::FunRet { ty: t, name: None, optional: false }).collect();
            // Any arguments when the waiting function has no docs: the handler's
            // parameters are checked by fivem/event-argument-*.
            let any = || vec![FunType { params: vec![crate::luacats::FunParam { name: "...".to_string(), ty: None, optional: true }], rets: Vec::new(), is_async: false }];
            let mut funs = out.iter().find(|(k, _)| *k == key).map_or_else(any, |(_, f)| f.clone());
            for g in &mut funs {
                g.rets = rets.clone();
            }
            out.push((cb, funs));
        }
        // A library's own annotations that are wrong (`Plugin::fixed_returns`).
        for (key, funs) in &mut out {
            if let Some(rets) = crate::plugins::ALL.iter().find_map(|p| p.fixed_returns(key)) {
                for f in funs.iter_mut() {
                    f.rets = rets.iter().map(|t| crate::luacats::FunRet { ty: t.clone(), name: None, optional: false }).collect();
                }
            }
        }
        out
    }

    /// What calling one of `defs` (the functions `r` may hold, the first
    /// standing for all) gives, as its docs say; None when the file itself
    /// defines one, none is documented, they disagree, or a name in them means
    /// another class in the caller's resource.
    fn signatures(&self, q: &Q<'_>, k: &str, cx: &Cx, r: &Ref, defs: &[&(&FuncDef, Cx)], strict: bool) -> Option<Vec<FunType>> {
        let &&(f, ref fcx) = defs.first()?;
        let inferred = |f: &FuncDef| if strict && f.returns.is_empty() { f.inferred_ret.clone() } else { None };
        if defs.iter().any(|d| d.1.file == k) || (f.param_types.is_empty() && f.overloads.is_empty() && f.returns.is_empty() && inferred(f).is_none()) {
            return None;
        }
        let signature = |f: &FuncDef| -> Vec<FunType> {
            let own = FunType {
                params: f
                    .params
                    .iter()
                    .enumerate()
                    .map(|(i, n)| {
                        let ty = f.param_types.get(i).cloned().flatten();
                        // With `---@overload`s the shorter calls are theirs: the
                        // function itself takes what its doc says (LuaLS picks by
                        // it), not what its body tests for nil.
                        let nil_ok = f.overloads.is_empty() && f.nil_ok.get(i).copied().unwrap_or(false);
                        let optional = nil_ok || matches!(ty, Some(DocType::Optional(_)));
                        crate::luacats::FunParam { name: n.clone(), ty, optional }
                    })
                    .collect(),
                rets: f
                    .returns
                    .iter()
                    .cloned()
                    .chain(inferred(f))
                    // No `---@return` and no type read from a `return` that gives a
                    // value (`return count`): it gives something unknown, not nothing.
                    .chain((f.returns.is_empty() && inferred(f).is_none() && f.ret.is_some()).then(|| DocType::Name("unknown".to_string())))
                    .map(|ty| crate::luacats::FunRet { ty, name: None, optional: false })
                    .collect(),
                is_async: false,
            };
            f.overloads.iter().cloned().chain(std::iter::once(own)).collect()
        };
        let mut funs = signature(f);
        if defs.iter().skip(1).any(|d| d.0.method != f.method || signature(d.0) != funs) {
            return None;
        }
        // A function of another resource (`@lib/file.lua`, an export) names its
        // types as that resource sees them: left out when a name means another
        // class here. A class only theirs declares is read from there
        // (`visible_classes`).
        if let (Some(home), Some(theirs)) = (cx.res, self.files.get(&fcx.file).and_then(|e| e.resource))
            && home != theirs
        {
            let types: Vec<DocType> = funs.iter().map(|g| DocType::Fun(Box::new(g.clone()))).collect();
            if self.names_unclear(home, theirs, &types) {
                return None;
            }
        }
        // What it returns only when every value the callee may hold is one
        // of the functions found.
        if funs.iter().any(|g| !g.rets.is_empty()) && !q.funcs_complete(r, cx, &mut HashSet::default()) {
            for g in &mut funs {
                g.rets.clear();
            }
        }
        Some(funs)
    }

    /// The signatures of method `m` of class `class` that other files write
    /// (`function C:m()` or `function C.m()` on the table `---@class C`
    /// names), shaped for a `:` call (`method_call`) or a `.` call from the
    /// file at `path`: for a value of the class the file holds in a way
    /// `ext_calls` cannot key (a local inside a function, a parameter).
    fn class_method(&self, path: &Path, side: Option<FileSide>, class: &str, m: &str, method_call: bool, strict: bool) -> Option<Vec<FunType>> {
        let (k, cx) = self.query_cx_as(path, side);
        let q = Q::new(self, None);
        q.budget.set(BUDGET);
        let r = Ref::Field(Box::new(Ref::Doc(DocType::Name(class.to_string()))), m.to_string());
        let mut found: Vec<(&FuncDef, Cx)> = Vec::new();
        q.funcs_of_ref(&r, &cx, &mut found, &mut HashSet::default());
        let mut defs: Vec<&(&FuncDef, Cx)> = Vec::new();
        for d in &found {
            if !defs.iter().any(|e| e.1.file == d.1.file && e.0.offset == d.0.offset) {
                defs.push(d);
            }
        }
        let mut funs = self.signatures(&q, &k, &cx, &r, &defs, strict)?;
        shift_self(&mut funs, defs.first()?.0.method, method_call);
        Some(funs)
    }

    /// The type other files write to field `f` of the tables `---@class class`
    /// names (`M.SELECT = SELECT_POST`), read from the file at `path`, as
    /// `ext_global_fields` reads a global's field: None when a write gives a
    /// value without a type of its own (a parameter, a call) or the file
    /// writes the field itself.
    fn class_field(&self, path: &Path, side: Option<FileSide>, class: &str, f: &str) -> Option<DocType> {
        let (k, cx) = self.query_cx_as(path, side);
        let q = Q::new(self, None);
        q.budget.set(BUDGET);
        let r = Ref::Field(Box::new(Ref::Doc(DocType::Name(class.to_string()))), f.to_string());
        let mut vals = Vec::new();
        q.resolve(&r, &cx, &mut vals);
        let mut types: Vec<DocType> = Vec::new();
        for v in &vals {
            let Val::Anchor(a) = v else { return None };
            for (d, dcx) in q.defs(a, false) {
                if dcx.file == k {
                    return None;
                }
                let t = declared_type(d).or_else(|| cast_type(d)).or_else(|| written_type_in(&q, d, &dcx.file, dcx.side))?;
                if let (Some(home), Some(theirs)) = (cx.res, self.files.get(&dcx.file).and_then(|e| e.resource))
                    && home != theirs
                    && self.names_unclear(home, theirs, std::slice::from_ref(&t))
                {
                    return None;
                }
                if !types.contains(&t) {
                    types.push(t);
                }
            }
        }
        if types.iter().any(|t| matches!(t, DocType::Name(n) if n == "number")) {
            types.retain(|t| !matches!(t, DocType::Name(n) if n == "integer"));
        }
        match types.len() {
            0 => None,
            1 => types.pop(),
            _ => Some(DocType::Union(types)),
        }
    }

    /// `class_field`, each (class, field) asked once per file.
    pub(crate) fn class_field_cached(&self, memo: &std::cell::RefCell<FieldMemo>, path: &Path, side: Option<FileSide>, class: &str, f: &str) -> Option<DocType> {
        let k = (class.to_string(), f.to_string());
        if let Some(v) = memo.borrow().get(&k) {
            return v.clone();
        }
        let v = self.class_field(path, side, class, f);
        memo.borrow_mut().insert(k, v.clone());
        v
    }

    /// `class_method`, each (class, method) asked once per file.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn class_method_cached(&self, memo: &std::cell::RefCell<MethodMemo>, path: &Path, side: Option<FileSide>, class: &str, m: &str, method_call: bool, strict: bool) -> Option<Vec<FunType>> {
        let k = (class.to_string(), m.to_string(), method_call);
        if let Some(v) = memo.borrow().get(&k) {
            return v.clone();
        }
        let v = self.class_method(path, side, class, m, method_call, strict);
        memo.borrow_mut().insert(k, v.clone());
        v
    }

    /// Diagnostics that need the index: exports a resource does not have or
    /// registers on the other side, and uses of `---@deprecated` definitions.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn api_lints(
        &self,
        path: &Path,
        parse: &crate::Parse,
        text: &str,
        names: &crate::Names,
        overlay: &api::FileApi,
        config: &crate::lint::LintConfig,
        calls: &[(String, Vec<FunType>)],
        globals: &[(String, DocType)],
        declared_fields: &[String],
        imports: &[(crate::TextSize, DocType)],
        import_classes: &[crate::TextSize],
        side: Option<FileSide>,
    ) -> Vec<crate::lint::Lint> {
        use cfx_lua_syntax::SyntaxKind::*;
        let mut out = Vec::new();
        let (k, cx) = self.query_cx_as(path, side);
        // The file's own `---@deprecated` names (the index may hold an older copy).
        let own_deprecated: HashSet<&str> = overlay.deprecated_names().collect();
        // A resource still using what it deprecates for others (ox_lib's
        // `lib.vehicle` inside ox_lib): a hint, still struck through, not a
        // warning.
        let mut own_uses: Vec<crate::TextRange> = Vec::new();
        let own_resource = |item: &ApiItem| {
            cx.res.is_some() && item.location.as_ref().is_some_and(|(p, _)| self.resource_of(p).map(|(id, _)| id) == cx.res)
        };
        let q = Q::new(self, Some((k.as_str(), overlay)));
        // The name a misspelt doc type becomes (`strng` -> `string`).
        let mut type_fixes: Vec<(crate::TextRange, String)> = Vec::new();
        let mut push = |code: &'static str, range: crate::TextRange, message: String, tag: Option<crate::lint::Tag>| {
            if let Some(l) = crate::lint::make(code, range, message, tag, config) {
                out.push(l);
            }
        };
        let deprecated_msg = |name: &str, advice: &str| {
            if advice.is_empty() { format!("`{name}` is deprecated.") } else { format!("`{name}` is deprecated: {advice}") }
        };
        // GTA V's names: not for a RedM resource.
        if config.game_assets && self.info(path).game != crate::library::Game::Rdr3 {
            crate::assets::lints(self, parse, text, &mut |code, range, message| push(code, range, message, None));
        }
        let mut arities = ArityCx { known: HashMap::default(), written: HashSet::default() };
        // The file's types: built on first use.
        let sql_column = |t: &str, c: &str| self.sql_column(path, t, c);
        let methods = std::cell::RefCell::new(HashMap::default());
        let class_method = |c: &str, m: &str, call: bool| self.class_method_cached(&methods, path, side, c, m, call, config.strict);
        let fields = std::cell::RefCell::new(HashMap::default());
        let class_field = |c: &str, f: &str| self.class_field_cached(&fields, path, side, c, f);
        let event_types = SendTypes {
            plain: Default::default(),
            by_wants: Default::default(),
            base: Default::default(),
            declared: Default::default(),
            overlay,
            side,
            calls,
            globals,
            declared_fields,
            imports,
            import_classes,
            sql: &sql_column,
            methods: &class_method,
            fields: &class_field,
        };
        // Functions called here that send the NUI page a message, by callee text.
        let mut nui_senders: HashMap<String, Vec<(String, u8)>> = HashMap::default();
        let mut translations: Option<Option<usize>> = None;
        // Each plugin's own per-file state for `Plugin::translation`.
        let mut translation_state: Vec<Option<Box<dyn std::any::Any>>> = crate::plugins::ALL.iter().map(|_| None).collect();
        arities.written = names
            .refs
            .iter()
            .filter(|r| matches!(r.access, crate::names::Access::Write | crate::names::Access::ReadWrite))
            .filter_map(|r| match r.target {
                crate::names::Target::Decl(d) => Some(d),
                crate::names::Target::Global => None,
            })
            .collect();
        let mut handled_events: Option<HashMap<String, Vec<String>>> = None;
        for n in parse.syntax().descendants() {
            if n.kind() == CALL_STAT
                && let Some(call) = n.first_child()
                && self.no_discard(&q, &cx, text, parse, names, &call)
            {
                push("discard-returns", call.text_range(), "The return values of this function cannot be discarded.".to_string(), None);
            }
            if matches!(n.kind(), CALL_EXPR | METHOD_CALL_EXPR) {
                for (code, range, message) in self.arity_lints(&q, &cx, text, names, &n, &mut arities) {
                    push(code, range, message, None);
                }
            }
            // Item names given to inventory calls.
            if matches!(n.kind(), CALL_EXPR | METHOD_CALL_EXPR) {
                for at in crate::items::call_items(self, Path::new(&cx.file), text, names, &n, cx.side) {
                    if at.closed
                        && let Some(message) = crate::items::unknown_item(self, &at.name)
                    {
                        push("fivem/unknown-item", at.content, message, None);
                    }
                }
            }
            // A state bag key no file sets, a letter from one that is set.
            if n.kind() == INDEX_EXPR
                && let Some((key, range)) = api::state_key(text, &n)
                && let Some(family) = n.first_child().and_then(|o| api::state_family(text, &o))
                && let Some(near) = self.near_state_key(&key, family, overlay)
            {
                push("fivem/unknown-state-key", range, format!("No code of the workspace sets or watches the state bag key `{key}`, but `{near}` is set: a typo reads nil."), None);
            }
            // A misspelt column of a table a `.sql` file creates.
            if n.kind() == CALL_EXPR
                && let Some(callee) = n.first_child().filter(|c| c.kind() == INDEX_EXPR)
            {
                let path: String = text[callee.text_range()].split_whitespace().collect();
                if let Some((sql, lit)) = crate::plugins::ALL.iter().find_map(|p| p.sql_statement(&path, &n, text)) {
                    for (range, message) in self.unknown_columns(&sql, lit, text, cx.res) {
                        push("fivem/unknown-column", range, message, None);
                    }
                }
            }
            // A translation call (`_U('key')`, `Lang:t('key')`, `t('key')`): the
            // first plugin that knows the function checks the key
            // (`Plugin::translation`).
            if matches!(n.kind(), CALL_EXPR | METHOD_CALL_EXPR)
                && let Some(callee) = n.first_child().filter(|c| c.kind() == NAME_EXPR)
                && callee.first_token().is_some_and(|t| api::is_global(names, t.text_range()))
                && let Some(first) = n.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.children().next())
                && first.kind() == LITERAL_EXPR
                && let Some(key) = crate::util::unquote(text[first.text_range()].trim()).filter(|k| !k.contains('\\'))
                && let Some(id) = translations.get_or_insert_with(|| self.locale_resource(&cx))
            {
                let method = n
                    .children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .skip_while(|t| t.kind() != COLON)
                    .find(|t| t.kind() == NAME)
                    .map(|t| t.text().to_string());
                let call = crate::plugin::TranslationCall {
                    name: &text[callee.text_range()],
                    method: method.as_deref(),
                    method_call: n.kind() == METHOD_CALL_EXPR,
                    key,
                    res: *id,
                    side: cx.side,
                };
                for (i, p) in crate::plugins::ALL.iter().enumerate() {
                    if let Some(found) = p.translation(self, &call, &mut translation_state[i]) {
                        if let Some((code, message)) = found {
                            push(code, first.text_range(), message, None);
                        }
                        break;
                    }
                }
            }
            match n.kind() {
                CALL_EXPR => {
                    if let Some((range, message)) = self.unknown_event_lint(text, names, &n, overlay, &mut handled_events) {
                        push("fivem/unknown-event", range, message, None);
                    }
                    if let Some((code, range, message)) = self.event_arity_lint(&q, &cx, &k, text, names, &n, overlay, &event_types, &event_types.declared, config, path) {
                        push(code, range, message, None);
                    }
                    for (code, range, message) in self.nui_lint(&q, &cx, text, names, &n, &mut nui_senders, &event_types, config, path) {
                        push(code, range, message, None);
                    }
                    for (code, range, message) in self.nui_callback_lints(&cx, text, names, &n, &event_types, config, path) {
                        push(code, range, message, None);
                    }
                    for (code, range, message) in self.event_field_lints(&cx, &k, text, names, &n, overlay) {
                        push(code, range, message, None);
                    }
                    let Some(callee) = n.first_child().filter(|c| c.kind() == NAME_EXPR) else { continue };
                    let callee_name = &text[callee.text_range()];
                    if matches!(callee_name, "RegisterNetEvent" | "RegisterServerEvent") && cx.side == FileSide::Server {
                        if let Some(l) = self.net_event_local_only(&n, text, &cx, overlay) {
                            push("fivem/net-event-same-side", l.0, l.1, None);
                        }
                        continue;
                    }
                }
                METHOD_CALL_EXPR => {
                    let (Some(object), Some(m)) = (n.first_child(), api::method_name(&n)) else { continue };
                    if let Some(res) = api::exports_resource_in(text, names, &object, cx.res.map(|id| self.resources[id].name.as_str())) {
                        q.budget.set(BUDGET);
                        let Some(raw) = q.exports_raw(&res) else { continue };
                        let (id, members, sides, complete) = &*raw;
                        let name = m.text();
                        let found: Vec<(&Member, FileSide)> =
                            members.iter().zip(sides.iter().copied()).filter(|(x, _)| x.name == name).collect();
                        if let Some((mem, _)) = found.iter().find(|(_, s)| side_sees(cx.side, *s)) {
                            if let Some(d) = q.item(mem).deprecated() {
                                push("deprecated", m.text_range(), deprecated_msg(name, d), Some(crate::lint::Tag::Deprecated));
                            }
                            continue;
                        }
                        if !complete {
                            continue;
                        }
                        let provider = &self.resources[*id].name;
                        let via = if provider.eq_ignore_ascii_case(&res) { String::new() } else { format!(" (`{res}` is provided by `{provider}`)") };
                        if let Some((_, s)) = found.first() {
                            if matches!(cx.side, FileSide::Client | FileSide::Server) && matches!(s, FileSide::Client | FileSide::Server) {
                                push(
                                    "fivem/export-wrong-side",
                                    m.text_range(),
                                    format!("`{name}` is a {} export of `{res}`{via}: a {} script cannot call it (each side has its own exports).", side_name(*s), side_name(cx.side)),
                                    None,
                                );
                            }
                            continue;
                        }
                        let close = members
                            .iter()
                            .zip(sides.iter().copied())
                            .filter(|(_, s)| side_sees(cx.side, *s))
                            .map(|(x, _)| (distance(&x.name, name), &x.name))
                            .filter(|(d, _)| *d <= 2)
                            .min();
                        let hint = close.map(|(_, c)| format!(" Did you mean `{c}`?")).unwrap_or_default();
                        push("fivem/unknown-export", m.text_range(), format!("`{res}` has no export `{name}`{via}.{hint}"), None);
                        continue;
                    }
                    if (self.deprecated.contains_key(m.text()) || own_deprecated.contains(m.text()))
                        && let Some((root, mut fields)) = crate::assist::chain(text, names, &object)
                    {
                        fields.push(m.text().to_string());
                        q.budget.set(BUDGET);
                        if let Some(item) = q.member_item(&cx, &root, &fields)
                            && let Some(d) = item.deprecated()
                        {
                            // As LuaLS marks it: `T:f`.
                            let range = crate::TextRange::new(object.text_range().start(), m.text_range().end());
                            if own_resource(&item) {
                                own_uses.push(range);
                            }
                            push("deprecated", range, deprecated_msg(m.text(), d), Some(crate::lint::Tag::Deprecated));
                        }
                    }
                }
                INDEX_EXPR => {
                    let Some(f) = crate::lint::field_name(&n) else { continue };
                    if !(self.deprecated.contains_key(f.text()) || own_deprecated.contains(f.text())) || n.parent().is_some_and(|p| p.kind() == VAR_LIST) {
                        continue;
                    }
                    let Some((root, fields)) = crate::assist::chain(text, names, &n) else { continue };
                    q.budget.set(BUDGET);
                    if let Some(item) = q.member_item(&cx, &root, &fields)
                        && let Some(d) = item.deprecated()
                    {
                        // As LuaLS marks it: `T.x`.
                        let range = crate::TextRange::new(n.text_range().start(), f.text_range().end());
                        if own_resource(&item) {
                            own_uses.push(range);
                        }
                        push("deprecated", range, deprecated_msg(f.text(), d), Some(crate::lint::Tag::Deprecated));
                    }
                }
                NAME_EXPR => {
                    let Some(t) = n.first_token() else { continue };
                    // `cfx.lualsCompat`: a library global of another Lua version
                    // (`unpack` is 5.1; CfxLua keeps it).
                    if config.luals_compat
                        && let Some(v) = crate::library::other_version(t.text())
                        && n.parent().is_none_or(|p| p.kind() != VAR_LIST)
                        && matches!(crate::assist::chain(text, names, &n), Some((Ref::Global(_), f)) if f.is_empty())
                    {
                        push("deprecated", t.text_range(), format!("Deprecated (defined in Lua {v})."), Some(crate::lint::Tag::Deprecated));
                        continue;
                    }
                    if !(self.deprecated.contains_key(t.text()) || own_deprecated.contains(t.text())) || n.parent().is_some_and(|p| p.kind() == VAR_LIST) {
                        continue;
                    }
                    let Some((Ref::Global(name), fields)) = crate::assist::chain(text, names, &n) else { continue };
                    q.budget.set(BUDGET);
                    if fields.is_empty()
                        && let Some(item) = q.global_item(&cx, &name)
                        && let Some(d) = item.deprecated()
                    {
                        if own_resource(&item) {
                            own_uses.push(t.text_range());
                        }
                        push("deprecated", t.text_range(), deprecated_msg(&name, d), Some(crate::lint::Tag::Deprecated));
                    }
                }
                _ => {}
            }
        }
        // An escrow file of the resource or of one it depends on, or an import
        // outside the workspace, may declare any class: then only a misspelt
        // builtin (`booleanab`) or another language's name (`int`) is reported,
        // which no file declares.
        if text.contains("---") || parse.is_tlua() {
            let hidden = self.doc_types_hidden(path);
            let undefined = self.undefined_doc_names(&parse.syntax(), text, overlay, parse.is_tlua());
            // Every declared type name, for "did you mean" (`Playre`).
            let declared: Vec<&str> = if undefined.is_empty() || hidden {
                Vec::new()
            } else {
                let lib = crate::library::doc_names();
                let mut all: Vec<&str> = overlay.classes.iter().map(|c| c.name.as_str()).chain(overlay.doc_names.iter().map(String::as_str)).collect();
                all.extend(self.classes.keys().chain(self.doc_names.keys()).chain(lib.iter()).map(String::as_str));
                all.sort_unstable();
                all.dedup();
                all
            };
            for (range, name, parent) in undefined {
                // `Object` may be a class an unreadable file declares.
                let lua = lua_type_name(&name).or_else(|| (!hidden).then(|| lua_type_name(&name.to_ascii_lowercase())).flatten());
                let near = near_type(&name, &declared, hidden);
                if hidden && lua.is_none() && near.is_none() {
                    continue;
                }
                if let Some(s) = lua.map(str::to_string).or_else(|| near.clone()) {
                    type_fixes.push((range, s));
                }
                if parent {
                    let message = match &near {
                        Some(c) => format!("Undefined class `{name}`. Did you mean `{c}`?"),
                        None => format!("Undefined class `{name}`."),
                    };
                    push("undefined-doc-class", range, message, None);
                    continue;
                }
                let message = match (lua, near) {
                    (Some(l), _) => format!("Undefined type or alias `{name}` (Lua's is `{l}`)."),
                    (None, Some(b)) => format!("Undefined type or alias `{name}`. Did you mean `{b}`?"),
                    (None, None) => format!("Undefined type or alias `{name}`."),
                };
                push("undefined-doc-name", range, message, None);
            }
        }
        if text.contains("require") {
            for range in self.different_requires(&q, &cx, k.as_str(), parse, text, names) {
                push("different-requires", range, "The same file is required with different names.".to_string(), None);
            }
        }
        // Under the strict profile, as TypeScript's other shape checks.
        if parse.is_tlua() && (config.tlua_profile || config.strict) {
            for (range, class, missing) in q.unimplemented_members(&cx, k.as_str(), parse, text, names) {
                let list = missing.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join(", ");
                push("missing-fields", range, format!("Missing required fields in type `{class}`: {list}"), None);
            }
        }
        if text.contains("@class") {
            for range in self.circular_classes(&parse.syntax(), text, &q, cx.res) {
                push("circle-doc-class", range, "Circularly inherited classes.".to_string(), None);
            }
        }
        // undefined-field without docs: `Config.Itmes` where the table's fields
        // (what its constructors and assignments give it) have `Items`.
        let shape_ranges = self.misspelt_fields(&q, &cx, k.as_str(), parse, text, names, self.info(path).globals_unknown, config.strict);
        for (range, near) in &shape_ranges {
            type_fixes.push((*range, near.clone()));
            push("undefined-field", *range, format!("Undefined field `{}`. Did you mean `{near}`?", &text[*range]), None);
        }
        // A file without docs may still hold a value of a class: what a
        // documented function of another file returns (`calls`), a global
        // another file declares (`globals`).
        let typed_calls = calls.iter().any(|(_, fs)| fs.iter().any(|f| !f.rets.is_empty()));
        // A declared event's handler takes its parameters' types (G3), and
        // the classes they name: in a file that names a declared event.
        let declared = event_types.declared.get_or_init(|| self.declared(path, overlay));
        let handles = declared.events.iter().any(|(n, ..)| text.contains(n.as_str()));
        if text.contains("---@") || parse.is_tlua() || typed_calls || !globals.is_empty() || handles {
            // undefined-field: a class only this file declares, or one only
            // other files of the resource or the resources it names declare
            // (their declarations merged); none of those while a file of the
            // resource cannot be read. inject-field: only the first kind.
            let file_types = || self.file_engine(&event_types, parse.syntax(), names, text, config, path, &[]);
            let types = file_types();
            let found = types.undefined_fields(&parse.syntax());
            let inject_types = file_types();
            let injected = inject_types.inject_fields();
            // Field names other files of the resource, or of the resources it
            // names, write (`AdminPanel.schema = x`).
            let related = cx.res.map(|r| self.related(r)).unwrap_or_default();
            let elsewhere: HashSet<&str> = if found.is_empty() && injected.is_empty() {
                HashSet::default()
            } else {
                self.files
                    .iter()
                    .filter(|(f, e)| (e.resource == cx.res || e.resource.is_some_and(|r| related.contains(&r))) && f.as_str() != k.as_str())
                    .filter_map(|(f, _)| q.api(f))
                    // A write on a `.tlua` class table defines nothing.
                    .flat_map(|a| a.defs.iter().filter(|d| !a.cast_binds.contains(&d.owner)).filter_map(|d| d.path.last().map(String::as_str)))
                    .collect()
            };
            // Another file's class: not when a resource declaring it has
            // files that cannot be read (escrow, a dynamic manifest).
            let unread = |f: &&str| q.entry(f).and_then(|e| e.resource).is_some_and(|r| self.resources[r].escrow || self.resources[r].manifest.dynamic);
            let checked = |c: &String| {
                let files = q.class_files(c, cx.res);
                files.iter().all(|f| *f == k.as_str()) || (!files.contains(&k.as_str()) && !files.iter().any(unread))
            };
            // A member the class's own files write on its table (`function Api.f()`
            // under `---@class Api`): a class read through the export of a resource
            // this one does not name brings only its `---@field`s.
            let written = |chain: &[String], field: &str| {
                chain.iter().any(|c| {
                    q.class_files(c, cx.res).iter().filter_map(|f| q.api(f)).any(|a| {
                        a.defs.iter().any(|d| d.path.len() == 1 && d.path[0] == field && !a.cast_binds.contains(&d.owner) && a.class_binds.iter().any(|(o, n)| *o == d.owner && n == c))
                    })
                })
            };
            for (range, chain) in found {
                // Lacking only on a string, number or boolean member: no write anywhere gives it one.
                let basic = !chain.is_empty() && chain.iter().all(|c| matches!(c.as_str(), "string" | "number" | "integer" | "boolean"));
                if (basic || !(elsewhere.contains(&text[range]) || written(&chain, &text[range]))) && chain.iter().all(checked) && !shape_ranges.iter().any(|(r, _)| *r == range) {
                    push("undefined-field", range, format!("Undefined field `{}`.", &text[range]), None);
                }
            }
            // An `(exact)` class gets fields only from its declarations and
            // writes on its own table (a `---@class` value), as in LuaLS: a
            // write through another file's typed value is an injection too.
            let ours = |e: &FileEntry| e.resource == cx.res || e.resource.is_some_and(|r| related.contains(&r));
            // A global a `---@class` names (`Framework.Player = {}` under
            // `---@class Player`): a write on it in any file defines the field.
            let class_globals: Vec<(String, Vec<String>, String)> = if injected.is_empty() {
                Vec::new()
            } else {
                self.files
                    .iter()
                    .filter(|(_, e)| ours(e))
                    .filter_map(|(f, _)| q.api(f))
                    .flat_map(|a| {
                        // A `.tlua` class table (`T = {} as I`): a write on it defines
                        // nothing, as an interface is closed in every file.
                        let bound = a.class_binds.iter().filter(|(o, _)| !a.cast_binds.contains(o)).filter_map(|(o, c)| match o {
                            Owner::Global(g) => Some((g.clone(), Vec::new(), c.clone())),
                            _ => None,
                        });
                        let placed = a.defs.iter().filter(|d| !d.path.is_empty() && d.doc.contains("@class")).filter_map(|d| {
                            let Owner::Global(g) = &d.owner else { return None };
                            let block: String = d.doc.lines().map(|l| format!("---{}\n", l.trim())).collect();
                            let tags: Vec<crate::luacats::Tag> = crate::luacats::parse_block(&block, crate::TextSize::from(0)).0.into_iter().map(|t| t.tag).collect();
                            let Some(crate::luacats::Own::Class(class)) = crate::luacats::own(&tags) else { return None };
                            Some((g.clone(), d.path.clone(), class.to_string()))
                        });
                        bound.chain(placed).collect::<Vec<_>>()
                    })
                    .collect()
            };
            let written_on_class = |name: &str, chain: &[String]| {
                let on_global = |g: &str, path: &[String]| {
                    let owner = Owner::Global(g.to_string());
                    self.files
                        .iter()
                        .filter(|(_, e)| ours(e))
                        .filter_map(|(f, _)| q.api(f))
                        .any(|a| a.defs_of(&owner).iter().any(|d| d.path.len() == path.len() + 1 && d.path[..path.len()] == *path && d.path[path.len()] == name))
                };
                class_globals.iter().any(|(g, path, c)| chain.contains(c) && on_global(g, path))
                    || self
                        .files
                        .iter()
                        .filter(|(f, e)| ours(e) && f.as_str() != k.as_str())
                        .filter_map(|(f, _)| q.api(f))
                        .any(|a| a.class_binds.iter().filter(|(o, c)| chain.contains(c) && !a.cast_binds.contains(o)).any(|(o, _)| a.defs_of(o).iter().any(|d| d.path.len() == 1 && d.path[0] == name)))
            };
            for (range, chain, message, excess) in injected {
                let own = |c: &String| q.class_files(c, cx.res).iter().all(|f| *f == k.as_str());
                let defined = written_on_class(&text[range], &chain) || (!excess && elsewhere.contains(&text[range]) && chain.iter().all(own));
                if !defined && chain.iter().all(checked) {
                    push("inject-field", range, message, None);
                }
            }
            // The class tables other files of the resource (and the resources
            // it names) make, globals and the locals this file imports: a
            // method written on one is its class's code here too.
            let mut class_tables: Vec<(String, String)> = Vec::new();
            let mut class_locals: Vec<(u32, String)> = Vec::new();
            let mut table_fields: Vec<(String, String)> = Vec::new();
            for (f, _) in self.files.iter().filter(|(f, e)| ours(e) && cx.res.is_some() && f.as_str() != k.as_str()) {
                let Some(a) = q.api(f) else { continue };
                for (o, c) in a.class_binds.iter().chain(&a.made_classes) {
                    table_fields.extend(a.defs_of(o).iter().filter(|d| d.path.len() == 1).map(|d| (c.clone(), d.path[0].clone())));
                    match o {
                        Owner::Global(g) => class_tables.push((g.clone(), c.clone())),
                        Owner::Local(d) => class_locals.extend(q.importers(f, *d).into_iter().filter(|(file, _)| *file == k.as_str()).map(|(_, l)| (l, c.clone()))),
                        Owner::Table(_) => {}
                    }
                }
            }
            let invisible_types = file_types().with_class_tables(&class_tables, &class_locals, &table_fields);
            for (range, _, message) in invisible_types.invisible_fields(&config.private_names, &config.protected_names, config.lua_name_patterns) {
                push("invisible", range, message, None);
            }
            if let Some(at) = [&types, &inject_types, &invisible_types].iter().filter_map(|t| t.skipped_at()).min_by_key(|r| r.start()) {
                push("flow-budget", at, crate::lint::FLOW_BUDGET_NOTE.to_string(), None);
            }
        }
        // invisible, `package`: a field of a class declared in another file that
        // only that file may use (`---@field package x`, a `---@package` above
        // `C.x = v`, or a name matching `doc.packageName`), as LuaLS's
        // `vm.isVisible` compares the files.
        if text.contains("---@") || parse.is_tlua() {
            let types = crate::types::FileTypes::from_root(parse.syntax(), names, text).with_config(config);
            for (range, class, field) in types.class_field_uses() {
                if let Some(file) = self.package_field(&q, cx.res, k.as_str(), &class, &field, config) {
                    push("invisible", range, format!("Field `{field}` can only be accessed in same file `{file}`."), None);
                }
            }
        }
        // The plugins' own rules over the whole file.
        let fcx = FileCx { ws: self, q: &q, cx: &cx, parse, text, names, overlay };
        for p in crate::plugins::ALL {
            p.file_lints(&fcx, &mut |code, range, message| push(code, range, message, None));
        }
        for l in out.iter_mut().filter(|l| l.code == "deprecated" && own_uses.contains(&l.range)) {
            l.severity = crate::lint::Severity::Hint;
        }
        for l in out.iter_mut().filter(|l| matches!(l.code, "undefined-doc-name" | "undefined-doc-class" | "undefined-field")) {
            if let Some((r, s)) = type_fixes.iter().find(|(r, _)| *r == l.range) {
                l.fix = Some(crate::lint::Fix { title: format!("Change to {s}"), edits: vec![(*r, s.clone())] });
            }
        }
        out
    }

    /// The file that alone may use `class.field` (or a parent's), when the
    /// field is package-visible there and `here` is another file; None if
    /// `here` declares the class or the field is not package-visible.
    fn package_field(&self, q: &Q, res: Option<usize>, here: &str, class: &str, field: &str, config: &crate::lint::LintConfig) -> Option<String> {
        let named = |n: &str| {
            config.package_names.iter().any(|g| if config.lua_name_patterns { crate::luapat::find(n, g) } else { crate::manifest::glob_exact(g, n) })
        };
        let mut todo = vec![class.to_string()];
        let mut seen = HashSet::default();
        while let Some(c) = todo.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            let files = q.class_files(&c, res);
            if files.contains(&here) {
                return None;
            }
            for file in files {
                let Some(api) = q.api(file) else { continue };
                for def in api.classes.iter().filter(|d| d.name == c) {
                    if let Some(f) = def.fields.iter().find(|f| f.name == field) {
                        return (f.visibility == Some(crate::luacats::Visibility::Package) || named(field)).then(|| file.to_string());
                    }
                    todo.extend(def.parents.iter().cloned());
                }
                for (owner, _) in api.class_binds.iter().filter(|(_, b)| *b == c) {
                    if let Some(d) = api.defs_of(owner).iter().find(|d| d.path.len() == 1 && d.path[0] == field) {
                        let tagged = d.doc.lines().any(|l| l.trim_start().starts_with("@package"));
                        return (tagged || named(field)).then(|| file.to_string());
                    }
                }
            }
        }
        None
    }

    /// undefined-field on a table no doc types: a field read (`Config.Itmes`)
    /// that none of the table's constructors and assignments gives, that no
    /// file of the resource (or of one it names) writes under that name, and
    /// that is a typo of exactly one of the table's fields (`Items`), with it.
    /// Nothing when a file the table may come from cannot be read (`unknown`).
    #[allow(clippy::too_many_arguments)]
    fn misspelt_fields(&self, q: &Q, cx: &Cx, k: &str, parse: &crate::Parse, text: &str, names: &crate::Names, unknown: bool, strict: bool) -> Vec<(crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let mut out = Vec::new();
        if unknown || cx.res.is_none() || !text.contains('.') {
            return out;
        }
        let lib = crate::library::library();
        // By chain: the table's field names and what it resolves to.
        type Shape = Option<(Vec<String>, Vec<Anchor>)>;
        let mut tables: HashMap<String, Shape> = HashMap::default();
        // The same table seen from another file (a global from another side).
        let same = |a: &Anchor, b: &Anchor| {
            a.path == b.path
                && match (&a.base, &b.base) {
                    (Base::Global { res: r1, name: n1, .. }, Base::Global { res: r2, name: n2, .. }) => r1 == r2 && n1 == n2,
                    (x, y) => x == y,
                }
        };
        let mut written: Option<HashSet<&str>> = None;
        // With `cfx.strict` the file's own pass reports the direct fields of a
        // local table it knows every key of (`closed_table_field`).
        let types = std::cell::OnceCell::new();
        let closed = |d: usize| strict && types.get_or_init(|| crate::types::FileTypes::new(parse, names, text)).closes(d);
        for n in parse.syntax().descendants().filter(|n| n.kind() == INDEX_EXPR) {
            let Some(f) = crate::lint::field_name(&n) else { continue };
            // A write (`t.x = 1`, `t.x += 1`) gives the field.
            if n.parent().is_some_and(|p| matches!(p.kind(), VAR_LIST | COMPOUND_ASSIGN_STAT)) {
                continue;
            }
            let Some((mut root, fields)) = crate::assist::chain(text, names, &n) else { continue };
            let Some((last, parent)) = fields.split_last() else { continue };
            match &root {
                // A library table (`string.x`): the workspace adds to it, it does not make it.
                Ref::Global(g) if g == "exports" || g == "_G" || lib.get(g).iter().next().is_some() => continue,
                Ref::Global(_) => {}
                // A local inside a function: its first value (`local r =
                // exports.x:get()` in a thread), when nothing writes it again.
                Ref::Local(d) if parent.is_empty() && closed(*d as usize) => continue,
                Ref::Local(d) => {
                    if let Some(first) = q.api(k).and_then(|a| a.inner.binary_search_by_key(d, |(x, _)| *x).ok().map(|i| a.inner[i].1.clone())) {
                        let d = *d as usize;
                        if names.refs.iter().any(|r| r.target == crate::names::Target::Decl(d) && r.access != crate::names::Access::Read) {
                            continue;
                        }
                        root = first;
                    }
                }
                _ => continue,
            }
            let members = tables.entry(format!("{root:?}{parent:?}")).or_insert_with(|| {
                q.budget.set(BUDGET);
                let r = parent.iter().fold(root.clone(), |r, f| Ref::Field(Box::new(r), f.clone()));
                let mut vals = Vec::new();
                q.resolve(&r, cx, &mut vals);
                // Only tables: not a function's value, not a doc type; and
                // every value the chain may hold known (`x = f()` is not).
                if vals.is_empty() || vals.iter().any(|v| !matches!(v, Val::Anchor(_))) || !q.tables_complete(&r, cx, &mut HashSet::default()) {
                    return None;
                }
                let mut ms = Vec::new();
                let mut seen = HashSet::default();
                for v in &vals {
                    if let Val::Anchor(a) = v {
                        q.members(a, &mut ms, &mut seen);
                    }
                }
                // Cut short: the list may miss fields. `[]`: a computed write.
                if ms.is_empty() || ms.len() >= MAX_MEMBERS || q.budget.get() == 0 || vals.iter().any(|v| matches!(v, Val::Anchor(a) if q.computed_write(a, &mut HashSet::default()))) {
                    return None;
                }
                let anchors: Vec<Anchor> = vals.into_iter().filter_map(|v| if let Val::Anchor(a) = v { Some(a) } else { None }).collect();
                Some((ms.into_iter().map(|m| m.name).collect::<Vec<_>>(), anchors))
            });
            let Some((members, anchors)) = members.as_ref() else { continue };
            if members.iter().any(|m| m == last) {
                continue;
            }
            let written = written.get_or_insert_with(|| {
                let related = cx.res.map(|r| self.related(r)).unwrap_or_default();
                self.files
                    .iter()
                    .filter(|(f, e)| e.resource == cx.res || e.resource.is_some_and(|r| related.contains(&r)) || f.as_str() == k)
                    .filter_map(|(f, _)| q.api(f))
                    .chain(q.api(k))
                    .flat_map(|a| a.defs.iter().filter_map(|d| d.path.last().map(String::as_str)).chain(a.name_strings.iter().map(String::as_str)))
                    .collect()
            });
            if written.contains(last.as_str()) {
                continue;
            }
            let Some(near) = near_field(last, members) else { continue };
            // Handed to a function that may add to it (only now: rare).
            let related = cx.res.map(|r| self.related(r)).unwrap_or_default();
            let given = self.files.iter().filter(|(f, e)| e.resource == cx.res || e.resource.is_some_and(|r| related.contains(&r)) || f.as_str() == k).any(|(f, _)| {
                let fcx = q.cx_of(f, cx.side);
                q.api(f).is_some_and(|a| {
                    // And a computed write through a local (`local d = Config; d[k] = v`).
                    let computed = a.defs.iter().filter(|d| matches!(d.owner, Owner::Local(_)) && d.path.last().is_some_and(|n| n == "[]")).filter_map(|d| {
                        let start = a.defs.iter().find(|s| s.owner == d.owner && s.path.is_empty())?;
                        Some(d.path[..d.path.len() - 1].iter().fold(start.value.clone(), |r, f| Ref::Field(Box::new(r), f.clone())))
                    });
                    a.passed.iter().cloned().chain(computed).any(|p| {
                        q.budget.set(BUDGET);
                        let mut vs = Vec::new();
                        q.resolve(&p, &fcx, &mut vs);
                        vs.iter().any(|v| matches!(v, Val::Anchor(a) if anchors.iter().any(|b| same(a, b))))
                    })
                })
            });
            if !given {
                out.push((f.text_range(), near));
            }
        }
        out
    }

    /// different-requires: `require 'x'` naming a file that this file or
    /// another file of the resource requires under another name (`a.b` and
    /// `a/b`, `@res.a` from inside `res`).
    fn different_requires(&self, q: &Q, cx: &Cx, k: &str, parse: &crate::Parse, text: &str, names: &crate::Names) -> Vec<crate::TextRange> {
        use cfx_lua_syntax::SyntaxKind::*;
        let mut out = Vec::new();
        let mut mine: Vec<(crate::TextRange, String)> = Vec::new();
        for call in parse.syntax().descendants().filter(|c| c.kind() == CALL_EXPR) {
            let Some(callee) = call.first_child().filter(|c| c.kind() == NAME_EXPR && &text[c.text_range()] == "require") else { continue };
            if callee.first_token().is_some_and(|t| names.refs.iter().any(|r| r.range == t.text_range() && r.target != crate::names::Target::Global)) {
                continue;
            }
            // `require('x')` holds a literal expression, `require 'x'` the string itself.
            let Some(args) = call.children().find(|c| c.kind() == ARG_LIST) else { continue };
            let tok = args.children_with_tokens().find_map(|e| match e {
                rowan::NodeOrToken::Node(n) => n.first_token().filter(|_| n.kind() == LITERAL_EXPR),
                rowan::NodeOrToken::Token(t) => (t.kind() == STRING).then_some(t),
            });
            let Some(tok) = tok else { continue };
            let Some(lit) = crate::util::unquote(tok.text()).map(str::to_string) else { continue };
            mine.push((tok.text_range(), lit));
        }
        if mine.is_empty() {
            return out;
        }
        fn walk(r: &Ref, out: &mut Vec<String>) {
            match r {
                Ref::Require(m) => out.push(m.clone()),
                Ref::Field(b, _) | Ref::Call(b) | Ref::Method(b, _) => walk(b, out),
                _ => {}
            }
        }
        // The names other files of the resource use, by the file they reach.
        let mut seen: HashMap<&str, String> = HashMap::default();
        let others = cx.res.map(|r| self.resources[r].files.as_slice()).unwrap_or_default();
        for f in others.iter().filter(|f| f.as_str() != k) {
            let Some(api) = q.api(f) else { continue };
            let mut lits = Vec::new();
            for d in &api.defs {
                walk(&d.value, &mut lits);
            }
            if let Some(r) = &api.ret {
                walk(r, &mut lits);
            }
            let fcx = Cx { file: f.clone(), res: cx.res, side: cx.side };
            for lit in lits {
                if let Some(target) = q.module(&lit, &fcx) {
                    seen.entry(target).or_insert(lit);
                }
            }
        }
        for (range, lit) in mine {
            let Some(target) = q.module(&lit, cx) else { continue };
            match seen.get(target) {
                Some(other) if *other != lit => out.push(range),
                Some(_) => {}
                None => {
                    seen.insert(target, lit);
                }
            }
        }
        out
    }

    /// redundant-parameter and missing-parameter for one call, against every
    /// definition of the function it calls (a call on a `:` method counts
    /// `self`). Silent unless every definition is a function of the workspace
    /// without `...`, `---@overload` or `---@type`; the Lua library's own
    /// functions are checked for extra arguments only.
    fn arity_lints(
        &self,
        q: &Q,
        cx: &Cx,
        text: &str,
        names: &crate::Names,
        call: &cfx_lua_syntax::SyntaxNode,
        arities: &mut ArityCx,
    ) -> Vec<(&'static str, crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let mut out = Vec::new();
        let Some(callee) = call.first_child() else { return out };
        let Some(args) = call.children().find(|c| c.kind() == ARG_LIST) else { return out };
        // `f'x'` and `f{...}` pass one argument.
        let parens = args.first_token().is_some_and(|t| t.kind() == L_PAREN);
        let values: Vec<cfx_lua_syntax::SyntaxNode> = args.children().collect();
        let ranges: Vec<crate::TextRange> = if parens { values.iter().map(|v| v.text_range()).collect() } else { vec![args.text_range()] };
        let method_call = call.kind() == METHOD_CALL_EXPR;
        // `exports.res:f(a)`: FiveM drops the proxy the `:` passes, so `a` is
        // f's first parameter (`exports.res.f(a)` is `fivem/export-dot-call`).
        let export_res = if method_call { api::exports_resource_in(text, names, &callee, cx.res.map(|id| self.resources[id].name.as_str())) } else { None };
        let export_call = method_call && api::exports_key(text, names, &callee).is_some();
        let target = if method_call {
            let Some(m) = api::method_name(call) else { return out };
            self.callee_chain(cx, text, names, &callee).map(|(root, mut fields)| {
                fields.push(m.text().to_string());
                (root, fields)
            })
        } else {
            crate::assist::chain(text, names, &callee)
        };
        let Some((root, fields)) = target else { return out };
        // A local called by name: a function it was declared with, never assigned
        // again (`local ok, f = pcall(...)` then `f = function() end` is not known).
        if let (Ref::Local(d), true) = (&root, fields.is_empty()) {
            let decl = &names.decls[*d as usize];
            // An `import { f }` is the module's own `f`, and is never assigned.
            let imported = q.api(&cx.file).is_some_and(|a| a.imported.iter().any(|(i, _, _)| i == d));
            let declared = matches!(decl.kind, crate::names::DeclKind::LocalFunction) || decl.function.is_some() || imported;
            if !declared || arities.written.contains(&(*d as usize)) {
                return out;
            }
        }
        let key = (root, fields, method_call);
        let known = match arities.known.get(&key) {
            Some(k) => *k,
            None => {
                q.budget.set(BUDGET);
                // The library's definition of a global counts too (`print = function() end`
                // does not make `print(a)` wrong: the library's `print` takes `...`).
                let lib = if method_call { None } else { library_arity(names, &callee) };
                let arity = match &export_res {
                    Some(res) => self.export_arity(q, cx, res, &key.0, &key.1),
                    None => q.arity(cx, &key.0, &key.1),
                };
                let k = match (arity, lib) {
                    (Arity::Unknown, _) | (_, Some((None, _))) => None,
                    (Arity::Known(max, min), None) => Some((max, min)),
                    (Arity::Known(max, _), Some((Some(n), _))) => Some((max.max(n), 0)),
                    (Arity::NotFound, Some((Some(n), crate::library::Origin::Lua))) => Some((n, 0)),
                    (Arity::NotFound, _) => None,
                };
                arities.known.insert(key, k);
                k
            }
        };
        let Some((max, min)) = known else { return out };
        let shift = usize::from(method_call && !export_call);
        let count = ranges.len() + shift;
        let open = parens && values.last().is_some_and(crate::util::multi_value);
        // `exports.res:Close(...)`: what it forwards may be nothing.
        if count > max && !(export_call && open && count - 1 <= max) {
            let msg = format!("This function expects a maximum of {max} argument(s) but instead it is receiving {count}.");
            for r in ranges.iter().skip(max.saturating_sub(shift)) {
                out.push(("redundant-parameter", *r, msg.clone()));
            }
        }
        if count < min && !open {
            let msg = format!("This function requires {min} argument(s) but instead it is receiving {count}.");
            out.push(("missing-parameter", call.text_range(), msg));
        }
        out
    }

    /// `exports.res:f`: the arity of the function the export registers, when
    /// every registration found agrees (no `...`, `---@overload` or method).
    fn export_arity(&self, q: &Q, cx: &Cx, res: &str, root: &Ref, fields: &[String]) -> Arity {
        // Every export of the resource known (no escrow file, no computed name).
        if !q.exports_raw(res).is_some_and(|raw| raw.3) {
            return Arity::Unknown;
        }
        let r = fields.iter().fold(root.clone(), |r, f| Ref::Field(Box::new(r), f.clone()));
        let mut found: Vec<(&FuncDef, Cx)> = Vec::new();
        q.funcs_of_ref(&r, cx, &mut found, &mut HashSet::default());
        let mut arity = None;
        for (f, _) in &found {
            if f.method || !f.overloads.is_empty() {
                return Arity::Unknown;
            }
            let Some(a) = func_arity(f) else { return Arity::Unknown };
            if arity.is_some_and(|x| x != a) {
                return Arity::Unknown;
            }
            arity = Some(a);
        }
        arity.map_or(Arity::Unknown, |(max, min)| Arity::Known(max, min))
    }

    /// fivem/unknown-state-key: a key read on a state bag that no file sets
    /// (`bag.k = v`, `bag:set('k', ...)`) or watches
    /// (`AddStateBagChangeHandler('k', ...)`), one letter or two swapped
    /// neighbours from one that is set (names of four letters or more; a
    /// trailing number, the letter case or `_` alone differing is left
    /// alone: another framework's key read for compatibility).
    fn near_state_key(&self, key: &str, family: &str, overlay: &api::FileApi) -> Option<String> {
        let js = || self.resources.iter().flat_map(|r| r.js_state_keys.iter().map(String::as_str));
        let known = |k: &str| overlay.state_keys.iter().any(|x| x == k) || self.state_key_files.contains_key(k) || js().any(|x| x == k);
        if key.len() < 4 || known(key) {
            return None;
        }
        let stem = |s: &str| s.trim_end_matches(|c: char| c.is_ascii_digit()).to_string();
        // `isDead` / `isdead` / `is_dead`: another framework's spelling of the
        // same key (read for compatibility), not a typo.
        let fold = |s: &str| s.replace('_', "").to_lowercase();
        let swapped = |a: &str, b: &str| {
            let (a, b): (Vec<char>, Vec<char>) = (a.to_lowercase().chars().collect(), b.to_lowercase().chars().collect());
            a.len() == b.len() && {
                let diff: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
                matches!(diff.as_slice(), [i, j] if *j == i + 1 && a[*i] == b[*j] && a[*j] == b[*i])
            }
        };
        let mut near: Vec<&str> = self
            .state_key_files
            .keys()
            .map(String::as_str)
            .chain(overlay.state_keys.iter().map(String::as_str))
            .chain(js())
            // Not an `open_state_key`: it stands for keys, it is none.
            .filter(|k| !k.starts_with('*') && stem(k) != stem(key) && fold(k) != fold(key) && (swapped(k, key) || distance(k, key) == 1))
            .collect();
        near.sort_unstable();
        near.dedup();
        let [one] = near.as_slice() else { return None };
        // A key written by a name (`Player(src).state[k] = v`, `bag:set(k, v,
        // true)`) on this kind of bag or one of unknown kind: it may be any
        // name-like string of the workspace (a key table, an event's or an
        // export's argument), or start as a key built from a literal does.
        let opens = self.state_key_files.keys().map(String::as_str).chain(overlay.state_keys.iter().map(String::as_str)).chain(js()).filter(|k| k.starts_with('*'));
        let held = || self.name_strings.contains_key(key) || overlay.name_strings.iter().any(|s| s == key) || self.resources.iter().any(|r| r.js_names.contains(key));
        for open in opens {
            let (kind, prefix) = open[1..].split_once(':').map_or((&open[1..], None), |(f, p)| (f, Some(p)));
            if kind != family && kind != "any" {
                continue;
            }
            match prefix {
                Some(p) if key.starts_with(p) => return None,
                None if held() => return None,
                _ => {}
            }
        }
        Some(one.to_string())
    }

    /// The columns a statement names that no `.sql` file of the workspace
    /// gives the table (`CREATE TABLE`, `ALTER TABLE ... ADD`), each a typo
    /// of one it has: one letter off or two neighbours swapped (two letters
    /// for a name of eight or more); a column the code adds at run time is
    /// rarely that close. The trailing number alone differing (`slot2`,
    /// `slot1`) and names under four letters are left alone.
    fn unknown_columns(&self, sql: &str, lit: crate::TextRange, text: &str, res: Option<usize>) -> Vec<(crate::TextRange, String)> {
        let mut out = Vec::new();
        let Some((table, used)) = crate::sql_schema::column_uses(sql) else { return out };
        if self.sql_columns(&table, res).is_none() {
            return out;
        }
        let columns = self.sql_column_names(&table);
        let source = &text[lit];
        let mut seen: Vec<&str> = Vec::new();
        for c in &used {
            // A column a Lua file adds at run time (`ALTER TABLE ... ADD` in a query string) is one too.
            let added = self.sql_column_files.contains_key(&format!("{}.{}", table.to_ascii_lowercase(), c.to_ascii_lowercase()));
            if added || columns.iter().any(|x| x.eq_ignore_ascii_case(c)) || seen.contains(&c.as_str()) || c.len() < 4 {
                continue;
            }
            seen.push(c);
            let stem = |s: &str| s.trim_end_matches(|ch: char| ch.is_ascii_digit()).to_ascii_lowercase();
            let swapped = |a: &str, b: &str| {
                let (a, b): (Vec<char>, Vec<char>) = (a.to_ascii_lowercase().chars().collect(), b.to_ascii_lowercase().chars().collect());
                a.len() == b.len() && {
                    let diff: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
                    matches!(diff.as_slice(), [i, j] if *j == i + 1 && a[*i] == b[*j] && a[*j] == b[*i])
                }
            };
            let allowed = if c.len() >= 8 { 2 } else { 1 };
            let near = columns
                .iter()
                .map(|x| (if swapped(x, c) { 1 } else { distance(x, c) }, *x))
                .filter(|(d, n)| *d <= allowed && stem(n) != stem(c))
                .min_by_key(|(d, _)| *d);
            let Some((_, near)) = near else { continue };
            // The name in the literal, as a whole word.
            let at = source.match_indices(c.as_str()).find(|(i, _)| {
                let before = source[..*i].chars().next_back();
                let after = source[i + c.len()..].chars().next();
                !before.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_') && !after.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            });
            let range = match at {
                Some((i, _)) => crate::TextRange::at(lit.start() + crate::TextSize::from(i as u32), crate::TextSize::from(c.len() as u32)),
                None => lit,
            };
            out.push((range, format!("Unknown column `{c}` of `{table}`: did you mean `{near}`? (the table as a `.sql` file of the workspace creates it)")));
        }
        out
    }

    /// The function a call calls is `---@nodiscard`: a local function of the
    /// file, a function of the workspace, or one of the library.
    fn no_discard(&self, q: &Q, cx: &Cx, text: &str, parse: &crate::Parse, names: &crate::Names, call: &cfx_lua_syntax::SyntaxNode) -> bool {
        use cfx_lua_syntax::SyntaxKind::*;
        let Some(callee) = call.first_child() else { return false };
        let target = match call.kind() {
            METHOD_CALL_EXPR => {
                if api::exports_key(text, names, &callee).is_some() {
                    return false;
                }
                let Some(m) = api::method_name(call) else { return false };
                crate::assist::chain(text, names, &callee).map(|(root, mut fields)| {
                    fields.push(m.text().to_string());
                    (root, fields)
                })
            }
            _ => crate::assist::chain(text, names, &callee),
        };
        let Some((root, fields)) = target else { return false };
        if let (Ref::Local(d), true) = (&root, fields.is_empty()) {
            let decl = &names.decls[*d as usize];
            let stat = crate::util::token_at(&parse.syntax(), decl.range.start())
                .and_then(|t| t.parent_ancestors().find(|a| matches!(a.kind(), LOCAL_FUNCTION_STAT | FUNCTION_STAT | LOCAL_STAT)));
            return stat.is_some_and(|s| api::leading_doc(text, s.text_range()).lines().any(|l| l.trim() == "@nodiscard"));
        }
        if call.kind() == CALL_EXPR
            && let Some(path) = crate::assist::expr_path(names, &callee)
        {
            let lib = crate::library::library();
            if let Some(item) = lib.get(&path).iter().find(|i| i.function) {
                return lib.doc(item).lines().any(|l| l.trim() == "@nodiscard");
            }
        }
        q.budget.set(BUDGET);
        q.member_item(cx, &root, &fields).is_some_and(|i| i.doc.lines().any(|l| l.trim() == "@nodiscard"))
    }

    /// `---@class A : B` lines of the file whose class, through its parents,
    /// inherits from itself.
    fn circular_classes(&self, root: &cfx_lua_syntax::SyntaxNode, text: &str, q: &Q, res: Option<usize>) -> Vec<crate::TextRange> {
        use crate::luacats::{DocType, Tag};
        let mut out = Vec::new();
        for g in crate::lint::code_doc_groups(root, text) {
            for t in &g.tags {
                let Tag::Class { name, parents, .. } = &t.tag else { continue };
                if parents.is_empty() {
                    continue;
                }
                let direct: Vec<String> = parents
                    .iter()
                    .filter_map(|p| match p {
                        DocType::Name(n) | DocType::Generic(n, _) => Some(n.clone()),
                        _ => None,
                    })
                    .collect();
                // Walk the parents; at most 64 classes.
                let mut seen: HashSet<String> = HashSet::default();
                let mut stack = direct;
                let mut circular = false;
                while let Some(c) = stack.pop() {
                    if c == *name {
                        circular = true;
                        break;
                    }
                    if seen.len() > 64 || !seen.insert(c.clone()) {
                        continue;
                    }
                    for (def, _) in q.class_defs(&c, res) {
                        stack.extend(def.parents.iter().cloned());
                    }
                }
                if circular && let Some(n) = t.name {
                    let line = &text[crate::TextRange::new(n.start(), t.range.end())];
                    out.push(crate::TextRange::at(n.start(), crate::TextSize::of(line.trim_end())));
                }
            }
        }
        out
    }

    /// Type names in the file's doc comments that no `---@class`, `---@alias`
    /// or `---@enum` of the workspace or the library declares, that are not
    /// builtin and not a generic the file declares.
    /// The third value: the name is a class's parent (`undefined-doc-class`).
    fn undefined_doc_names(&self, root: &cfx_lua_syntax::SyntaxNode, text: &str, overlay: &api::FileApi, tlua: bool) -> Vec<(crate::TextRange, String, bool)> {
        use crate::luacats::{DocType, Key, Tag};
        fn walk<'t>(t: &'t DocType, out: &mut Vec<&'t str>) {
            match t {
                DocType::Name(n) => out.push(n),
                // `typeof x`: `x` is a value, not a type.
                DocType::Generic(n, _) if n == crate::luacats::OP_TYPEOF => {}
                DocType::Generic(n, args) => {
                    // `A & B`, `keyof T`, `T['k']`; `Partial<T>` and the
                    // other utility types are known names.
                    if !n.starts_with('@') && !crate::luacats::UTILITY_TYPES.contains(&n.as_str()) {
                        out.push(n);
                    }
                    args.iter().for_each(|a| walk(a, out));
                }
                DocType::Array(i) | DocType::Optional(i) => walk(i, out),
                DocType::Union(ps) | DocType::Tuple(ps) => ps.iter().for_each(|p| walk(p, out)),
                DocType::Fun(f) => {
                    f.params.iter().filter_map(|p| p.ty.as_ref()).for_each(|p| walk(p, out));
                    f.rets.iter().for_each(|r| walk(&r.ty, out));
                }
                DocType::Table(fields) => {
                    for f in fields {
                        if let Key::Index(k) = &f.key {
                            walk(k, out);
                        }
                        walk(&f.ty, out);
                    }
                }
                _ => {}
            }
        }
        const BUILTIN: &[&str] = &[
            "nil", "any", "unknown", "never", "void", "boolean", "true", "false", "number", "integer", "string", "table", "function", "thread",
            "userdata", "lightuserdata", "self", "...", "fun",
            // `as const`, `--[[@as const]]`.
            "const",
        ];
        let tags: Vec<crate::luacats::DocTag> = crate::lint::code_doc_groups(root, text).into_iter().flat_map(|g| g.tags).collect();
        let mut generics: HashSet<&str> = HashSet::default();
        for t in &tags {
            match &t.tag {
                Tag::Generic { names } => generics.extend(names.iter().map(|(n, _)| n.as_str())),
                Tag::Class { generics: g, .. } | Tag::Alias { generics: g, .. } => generics.extend(g.iter().map(String::as_str)),
                _ => {}
            }
        }
        // `.tlua`: the `<T>` lists count as `---@generic` lines do (file-wide).
        let inline_generics = if tlua { crate::tlua::generic_names(root) } else { Vec::new() };
        generics.extend(inline_generics.iter().map(String::as_str));
        let lib = crate::library::doc_names();
        // The text as it is now: it may not be the one the index read.
        let own: HashSet<&str> = overlay.classes.iter().map(|c| c.name.as_str()).chain(overlay.doc_names.iter().map(String::as_str)).collect();
        let mut out = Vec::new();
        for t in &tags {
            let mut used = Vec::new();
            let parent = matches!(t.tag, Tag::Class { .. });
            match &t.tag {
                Tag::Class { parents, .. } => parents.iter().for_each(|p| walk(p, &mut used)),
                Tag::Field { key, ty, .. } => {
                    if let Key::Index(k) = key {
                        walk(k, &mut used);
                    }
                    walk(ty, &mut used);
                }
                Tag::Param { ty: Some(ty), .. } | Tag::AliasValue { ty, .. } | Tag::Overload(ty) | Tag::Vararg(ty) => walk(ty, &mut used),
                Tag::Alias { ty: Some(ty), .. } => walk(ty, &mut used),
                Tag::Return { rets, .. } => rets.iter().for_each(|r| walk(&r.ty, &mut used)),
                Tag::Type { tys } => tys.iter().for_each(|ty| walk(ty, &mut used)),
                Tag::Cast { ops, .. } => ops.iter().for_each(|(_, ty)| walk(ty, &mut used)),
                Tag::Generic { names } => names.iter().filter_map(|(_, b)| b.as_ref()).for_each(|b| walk(b, &mut used)),
                _ => {}
            }
            let mut seen: HashMap<&str, usize> = HashMap::default();
            for n in used {
                // The n-th use of a name in the line is its n-th whole-word match.
                let nth = {
                    let c = seen.entry(n).or_insert(0);
                    *c += 1;
                    *c - 1
                };
                if BUILTIN.contains(&n) || generics.contains(n) || own.contains(n) || self.classes.contains_key(n) || self.doc_names.contains_key(n) || lib.contains(n) {
                    continue;
                }
                // The name's place in the line.
                let line = &text[t.range];
                let found = line
                    .match_indices(n)
                    .filter(|(i, _)| {
                        let before = line[..*i].chars().next_back();
                        let after = line[i + n.len()..].chars().next();
                        let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '.'));
                        !word(before) && !word(after)
                    })
                    .nth(nth);
                let range = found.map_or(t.range, |(i, _)| {
                    crate::TextRange::at(t.range.start() + crate::TextSize::from(i as u32), crate::TextSize::of(n))
                });
                if !out.iter().any(|(r, _, _)| *r == range) {
                    out.push((range, n.to_string(), parent));
                }
            }
        }
        // `.tlua`: the names its inline types use.
        let inline = if tlua { crate::tlua::type_name_uses(root) } else { Vec::new() };
        for (range, n, parent) in inline {
            let n = n.as_str();
            if BUILTIN.contains(&n)
                || generics.contains(n)
                || own.contains(n)
                || self.classes.contains_key(n)
                || self.doc_names.contains_key(n)
                || lib.contains(n)
            {
                continue;
            }
            out.push((range, n.to_string(), parent));
        }
        out
    }

    /// fivem/unknown-event: a trigger of a literal name no handler of the
    /// workspace registers, while one registers it in other letter case or
    /// without the quotes or spaces around it (`'"res:open'`). Event names
    /// match exactly: the event reaches no one. Names only near another
    /// (`chat:addSuggestion`, `res:onReady`) are not reported: most are
    /// events for resources outside the workspace to listen to.
    /// `handled`: the handled names by their folded form, built once a file.
    fn unknown_event_lint(
        &self,
        text: &str,
        names: &crate::Names,
        call: &cfx_lua_syntax::SyntaxNode,
        overlay: &api::FileApi,
        handled: &mut Option<HashMap<String, Vec<String>>>,
    ) -> Option<(crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let callee = call.first_child().filter(|c| c.kind() == NAME_EXPR)?;
        if !matches!(&text[callee.text_range()], "TriggerEvent" | "TriggerServerEvent" | "TriggerClientEvent" | "TriggerLatentServerEvent" | "TriggerLatentClientEvent")
            || !callee.first_token().is_some_and(|t| api::is_global(names, t.text_range()))
        {
            return None;
        }
        let first = call.children().find(|c| c.kind() == ARG_LIST)?.children().next().filter(|a| a.kind() == LITERAL_EXPR)?;
        let name = crate::util::unquote(text[first.text_range()].trim()).filter(|n| !n.contains('\\') && !n.is_empty())?;
        let ts_handlers = || self.resources.iter().flat_map(|r| &r.ts.events).filter(|e| e.handler).map(|e| e.name.as_str());
        let own = || overlay.event_handlers.iter().map(|(e, ..)| e.as_str());
        if self.event_handler_files.contains_key(name) || own().any(|e| e == name) || ts_handlers().any(|e| e == name) {
            return None;
        }
        let fold = |n: &str| n.trim_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`')).to_lowercase();
        let map = handled.get_or_insert_with(|| {
            let mut m: HashMap<String, Vec<String>> = HashMap::default();
            for n in self.event_handler_files.keys().map(String::as_str).chain(own()).chain(ts_handlers()) {
                let v = m.entry(fold(n)).or_default();
                if !v.iter().any(|x| x == n) {
                    v.push(n.to_string());
                }
            }
            for v in m.values_mut() {
                v.sort();
            }
            m
        });
        let found = map.get(&fold(name))?.iter().find(|n| *n != name)?;
        let why = if found.eq_ignore_ascii_case(name) { "event names are case-sensitive" } else { "without the quotes or spaces" };
        Some((first.text_range(), format!("No handler is registered for `{name}`, but `{found}` has one ({why}): this event reaches no one.")))
    }

    /// `RegisterNetEvent('x', ...)` on the server for an event that only server
    /// code fires (`TriggerEvent`): no client in the workspace sends it, yet any
    /// client may. Silent when something else might send it: the name in another
    /// string (a wrapper's argument, a table of names), an escrow file in the
    /// resource or in one named like the event's prefix.
    /// fivem/event-argument-count and fivem/event-missing-arguments for one
    /// trigger (`TriggerServerEvent('e', a)`): its arguments against every
    /// handler of the event on the side it reaches. Silent unless the name is a
    /// literal no other string repeats, every handler is a function of the
    /// sender's resource without `...` and all of them agree, and no escrow
    /// resource is involved.
    #[allow(clippy::too_many_arguments)]
    fn event_arity_lint<'t>(
        &self,
        q: &Q,
        cx: &Cx,
        k: &str,
        text: &'t str,
        names: &'t crate::Names,
        call: &cfx_lua_syntax::SyntaxNode,
        overlay: &api::FileApi,
        types: &SendTypes<'t>,
        declared: &std::cell::OnceCell<api::Declared>,
        config: &crate::lint::LintConfig,
        path: &std::path::Path,
    ) -> Option<(&'static str, crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let callee = call.first_child()?;
        // A callback waited for (`lib.callback.await(name, delay, ...)`): its
        // handlers on the other side, the server's getting the sender first
        // (`ESX` may be a local).
        let callback = crate::plugin::callback_call(text[callee.text_range()].trim()).filter(|c| !c.register);
        if callback.is_none() && !callee.first_token().is_some_and(|t| api::is_global(names, t.text_range())) {
            return None;
        }
        // Arguments before the handler's own: the name, the target, the rate.
        let (mut skip, side) = match &text[callee.text_range()] {
            _ if let Some(c) = callback => match cx.side {
                FileSide::Client => (c.skip, Some(FileSide::Server)),
                FileSide::Server => (c.skip, Some(FileSide::Client)),
                _ => return None,
            },
            "TriggerEvent" => (1, None),
            "TriggerServerEvent" => (1, Some(FileSide::Server)),
            "TriggerLatentServerEvent" => (2, Some(FileSide::Server)),
            "TriggerClientEvent" => (2, Some(FileSide::Client)),
            "TriggerLatentClientEvent" => (3, Some(FileSide::Client)),
            _ => return None,
        };
        let net = side.is_some();
        // `TriggerEvent` stays in the caller's state; from a shared file, both.
        let side = side.or(match cx.side {
            s @ (FileSide::Client | FileSide::Server) => Some(s),
            _ => None,
        });
        let args = call.children().find(|c| c.kind() == ARG_LIST)?;
        if !args.first_token().is_some_and(|t| t.kind() == L_PAREN) {
            return None;
        }
        let values: Vec<cfx_lua_syntax::SyntaxNode> = args.children().collect();
        // `QBCore.Functions.TriggerCallback(name, 'a')`: no result function.
        if callback.is_some_and(|c| c.optional_cb) {
            match values.get(skip - 1).map(|v| v.kind()) {
                Some(FUNCTION_EXPR) => {}
                Some(LITERAL_EXPR | TABLE_EXPR) | None => skip -= 1,
                _ => return None,
            }
        }
        // `declare event 'x'(a: T)`: the declaration is what the handlers
        // take; its name may be in a local (`local addEvent = 'res:add'`).
        let first = values.first()?;
        let named = || crate::consts::fixed_string(&call.ancestors().last()?, names, text, first);
        let declared_name = callback.is_none().then(named).flatten().filter(|n| declared.get_or_init(|| self.declared(path, overlay)).events.iter().any(|(d, ..)| d == n));
        let shown: &str = match &declared_name {
            Some(n) => n,
            None => crate::util::unquote(text[first.text_range()].trim()).filter(|_| first.kind() == LITERAL_EXPR)?,
        };
        let declared = declared_name.as_ref().and_then(|n| declared.get()?.events.iter().find(|(d, ..)| d == n)).map(|(_, f, _)| f.clone());
        let mut found: Option<(usize, usize)> = None;
        // Each handler's `---@param` types from what is sent on (None: a handler
        // that is no documented function of the file).
        let mut typed: Vec<Option<Vec<Option<crate::luacats::DocType>>>> = Vec::new();
        if let Some(f) = declared {
            if values.len() < skip {
                return None;
            }
            let max = if f.params.iter().any(|p| p.name == "...") { usize::MAX } else { f.params.len() };
            // Required: up to the first parameter that may be nil.
            fn takes_nil(t: &crate::luacats::DocType) -> bool {
                use crate::luacats::DocType::*;
                match t {
                    Optional(_) => true,
                    Union(ms) => ms.iter().any(takes_nil),
                    Name(n) => matches!(n.as_str(), "nil" | "any" | "unknown"),
                    _ => false,
                }
            }
            let min = f.params.iter().take_while(|p| !p.optional && p.ty.as_ref().is_some_and(|t| !takes_nil(t))).count();
            found = Some((max, min));
            // The values sent are checked as the arguments of a call
            // (`param-type-mismatch`, `Infer::declared_event_arg`).
        } else {
            // A callback's name is in a string at its registration too.
            let repeated = callback.is_none() && (self.event_strings.contains_key(shown) || overlay.event_strings.iter().any(|n| n == shown));
            if values.len() < skip || repeated || self.ts_events.contains(shown) {
                return None;
            }
            let key = callback.map(|c| format!("{}{shown}", c.prefix));
            let name = key.as_deref().unwrap_or(shown);
            let escrow = |res: Option<usize>| {
                res.is_some_and(|id| self.resources[id].escrow || self.duplicate_names.contains(&self.resources[id].name.to_lowercase()))
            };
            let named = |res: &str| self.by_name.get(&res.to_lowercase()).is_some_and(|&id| escrow(Some(id)));
            if escrow(cx.res) || shown.split(':').next().is_some_and(named) {
                return None;
            }
            let mut files: Vec<&str> =
                self.event_handler_files.get(name).into_iter().flatten().map(String::as_str).filter(|f| *f != k).collect();
            if overlay.event_handlers.iter().any(|(n, ..)| n == name) {
                files.push(k);
            }
            for file in files {
                let hcx = q.cx_of(file, FileSide::Unknown);
                let opposite =
                    matches!((side, hcx.side), (Some(FileSide::Client), FileSide::Server) | (Some(FileSide::Server), FileSide::Client));
                if opposite {
                    continue;
                }
                // Another resource's event may have handlers this workspace does not
                // hold (cfx `chat`, a framework's `playerSpawned` listeners).
                if hcx.res != cx.res || escrow(hcx.res) {
                    return None;
                }
                let fapi = q.api(file)?;
                for (_, handler, sender_first) in fapi.event_handlers.iter().filter(|(n, ..)| n == name) {
                    q.budget.set(BUDGET);
                    // ai-lib passes the sender's id before what was sent, and a
                    // server callback's handler gets it too.
                    let shift = match (callback, hcx.side) {
                        (None, _) => usize::from(*sender_first),
                        (Some(c), FileSide::Server) => c.shift.0,
                        (Some(c), FileSide::Client) => c.shift.1?,
                        _ => return None,
                    };
                    // A function, or a local holding one function (`local function buy`).
                    let func = match handler {
                        Ref::Func(id) => fapi.funcs.get(*id as usize),
                        Ref::Local(d) => match q.defs(&Anchor { base: Base::Local { file: hcx.file.clone(), decl: *d, side: hcx.side }, path: Vec::new() }, false).as_slice() {
                            [(def, dcx)] => match &def.value {
                                Ref::Func(id) => q.api(&dcx.file).and_then(|a| a.funcs.get(*id as usize)),
                                _ => None,
                            },
                            _ => None,
                        },
                        _ => None,
                    };
                    typed.push(func.map(|f| f.param_types.iter().skip(shift).cloned().collect()));
                    let arity = match handler {
                        Ref::Func(id) => func_arity(fapi.funcs.get(*id as usize)?)?,
                        r => {
                            let mut fields = Vec::new();
                            let mut root = r;
                            while let Ref::Field(base, f) = root {
                                fields.push(f.clone());
                                root = base;
                            }
                            fields.reverse();
                            if !matches!(root, Ref::Global(_) | Ref::Local(_)) {
                                return None;
                            }
                            match q.arity(&hcx, root, &fields) {
                                Arity::Known(max, min) => (max, min),
                                _ => return None,
                            }
                        }
                    };
                    let arity = (arity.0.checked_sub(shift)?, arity.1.saturating_sub(shift));
                    if found.is_some_and(|f| f != arity) {
                        return None;
                    }
                    found = Some(arity);
                }
            }
        }
        let (max, min) = found?;
        let sent = &values[skip..];
        let open = sent.last().is_some_and(crate::util::multi_value);
        let fewest_sent = sent.len() - usize::from(open);
        // Trailing `nil` / `{}` placeholders carry nothing a handler could miss
        // (`TriggerClientEvent('x:refresh', src, {})` to a handler without
        // parameters).
        let carried = sent.len()
            - sent
                .iter()
                .rev()
                .take_while(|v| matches!(text[v.text_range()].split_whitespace().collect::<String>().as_str(), "nil" | "{}"))
                .count();
        // A `TriggerEvent` is often a hook other resources listen to, sent with
        // more than the resource's own handler reads (`ox_inventory:usedItem`).
        if fewest_sent > max && carried > max && net {
            let range = crate::TextRange::new(sent[max].text_range().start(), sent.last()?.text_range().end());
            return Some(("fivem/event-argument-count", range, format!("The handlers of `{shown}` take {max} argument(s), but {} are sent.", sent.len())));
        }
        if sent.len() < min && !open {
            return Some((
                "fivem/event-missing-arguments",
                call.text_range(),
                format!("The handlers of `{shown}` require {min} argument(s), but {} are sent.", sent.len()),
            ));
        }
        // fivem/event-argument-type: a literal or table sent where every
        // handler's `---@param` type surely takes no such value; a name a doc
        // types when none of its kinds fits.
        for (i, v) in sent.iter().enumerate() {
            let wants: Vec<&crate::luacats::DocType> = typed.iter().filter_map(|t| t.as_ref()?.get(i)?.as_ref()).collect();
            if wants.is_empty() || wants.len() != typed.len() {
                continue;
            }
            if let Some((range, tail)) = self.sent_against(v, &wants, call, text, names, types, config, path, None) {
                let want = crate::luacats::view(wants[0]);
                return Some(("fivem/event-argument-type", range, format!("The handlers of `{shown}` take `{want}` here{tail}")));
            }
        }
        None
    }

    /// A type engine of the file: its types with what the workspace gives
    /// them (see `SendTypes`), and the classes `wants` name.
    #[allow(clippy::too_many_arguments)]
    fn file_engine<'t>(
        &self,
        t: &SendTypes<'t>,
        root: cfx_lua_syntax::SyntaxNode,
        names: &'t crate::Names,
        text: &'t str,
        config: &crate::lint::LintConfig,
        path: &std::path::Path,
        wants: &[(String, DocType)],
    ) -> crate::types::FileTypes<'t> {
        let declared = t.declared.get_or_init(|| self.declared(path, t.overlay));
        let (aliases, ext) = t.base.get_or_init(|| {
            // A declared event's handler takes its parameters' types (G3), and
            // the classes they name: in a file that names a declared event.
            let mut named = t.globals.to_vec();
            named.extend(t.imports.iter().map(|(_, t)| (String::new(), t.clone())));
            if declared.events.iter().any(|(n, ..)| text.contains(n.as_str())) {
                named.extend(declared.events.iter().map(|(n, f, _)| (n.clone(), DocType::Fun(Box::new(f.clone())))));
            }
            let mut aliases = self.visible_aliases(path);
            let ext = if self.info(path).globals_unknown { Vec::new() } else { self.visible_classes(path, t.side, text, &aliases, t.calls, &named) };
            let far = self.far_aliases(&aliases, t.calls, &named, &ext);
            aliases.extend(far);
            (aliases, ext)
        });
        let mut types = crate::types::FileTypes::from_root(root, names, text)
            .with_config(config)
            .with_side(t.side.unwrap_or(FileSide::Unknown))
            .with_bridge(self.bridge_of(&path.to_string_lossy()))
            .with_game(self.game_of(&path.to_string_lossy()))
            .with_aliases(aliases)
            .with_classes(ext)
            .with_calls(t.calls)
            .with_globals(t.globals)
            .with_declared_fields(t.declared_fields)
            .with_imports(t.imports)
            .with_import_classes(t.import_classes)
            .with_declared(declared)
            .with_sql(t.sql)
            .with_methods(t.methods)
            .with_class_fields(t.fields);
        // The wanted classes, which the file need not name.
        if !wants.is_empty() {
            types = types.with_classes(&self.visible_classes(path, t.side, text, wants, &[], &[]));
        }
        types
    }

    /// A value sent where each of `wants` is the type taken: a table
    /// constructor against their table shape or class (fields it lacks in
    /// every one, a named field none has), a literal or a name a doc types
    /// against their kinds. The finding's range and the end of its message.
    /// `unchecked`: where the value is not weighed, with the end of a message
    /// saying so.
    #[allow(clippy::too_many_arguments)]
    fn sent_against<'t>(
        &self,
        v: &cfx_lua_syntax::SyntaxNode,
        wants: &[&crate::luacats::DocType],
        call: &cfx_lua_syntax::SyntaxNode,
        text: &'t str,
        names: &'t crate::Names,
        types: &SendTypes<'t>,
        config: &crate::lint::LintConfig,
        path: &std::path::Path,
        mut unchecked: Option<&mut Vec<(crate::TextRange, String)>>,
    ) -> Option<(crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let root = call.ancestors().last()?;
        if !wants.iter().all(|w| crate::types::FileTypes::concrete(w)) {
            unchecked = None;
        }
        let ctor = if v.kind() == TABLE_EXPR {
            Some(v.clone())
        } else {
            types.plain.get_or_init(|| self.file_engine(types, root.clone(), names, text, config, path, &[])).sent_constructor(v)
        };
        if let Some(table) = ctor.filter(|_| wants.iter().all(|w| doc_accepts(w, "table") != Some(false))) {
            if self.info(path).globals_unknown {
                if let Some(out) = unchecked {
                    out.push((v.text_range(), ", but the data is not checked: the resource imports a file that cannot be read.".to_string()));
                }
                return None;
            }
            // A local set to the constructor: found at the name sent.
            let named = table != *v;
            // The wanted classes, which the sending file need not name.
            let wanted: Vec<(String, crate::luacats::DocType)> = wants.iter().map(|w| (String::new(), (*w).clone())).collect();
            let types = self.file_engine(types, root.clone(), names, text, config, path, &wanted).weighing_inferred();
            let wants: Vec<crate::luacats::DocType> = wants.iter().map(|w| (*w).clone()).collect();
            if let Some(out) = unchecked
                && let [want] = wants.as_slice()
            {
                let mut fields = Vec::new();
                types.unchecked_against(&table, want, "", &mut fields);
                out.extend(fields.into_iter().map(|(r, p, w, settled)| {
                    let why = if settled { "the value is not weighed (a local written again, an operator, a field no doc types)" } else { "the value's type is not settled" };
                    (if named { v.text_range() } else { r }, format!(", but `{p}` (`{w}`) is not checked: {why}."))
                }));
            }
            return table_sent(&types, &table, &wants, v, named, text, "");
        }
        if let Some(out) = unchecked
            && sent_kind(v).is_none()
            && !types.plain.get_or_init(|| self.file_engine(types, root.clone(), names, text, config, path, &[])).settled(v)
        {
            out.push((v.text_range(), ", but the data is not checked: its type is not settled.".to_string()));
        }
        let (kinds, what) = match sent_kind(v) {
            Some(kind) => (vec![kind], format!("a {kind}")),
            None => match types.plain.get_or_init(|| self.file_engine(types, root.clone(), names, text, config, path, &[])).sent_kinds(v) {
                Some((kinds, shown)) if matches!(v.kind(), NAME_EXPR | INDEX_EXPR) => (kinds, format!("`{shown}`")),
                // Any other value (a call, an operator, a name the kinds do
                // not settle): what the type engine finds it surely is, as
                // a parameter takes it.
                _ => {
                    if self.info(path).globals_unknown {
                        return None;
                    }
                    // One engine a file for each set of wanted types.
                    let key: Vec<crate::luacats::DocType> = wants.iter().map(|w| (*w).clone()).collect();
                    if !types.by_wants.borrow().iter().any(|(k, _)| *k == key) {
                        let named: Vec<(String, crate::luacats::DocType)> = key.iter().map(|w| (String::new(), w.clone())).collect();
                        let engine = self.file_engine(types, root, names, text, config, path, &named);
                        types.by_wants.borrow_mut().push((key.clone(), engine));
                    }
                    let engines = types.by_wants.borrow();
                    let engine = &engines.iter().find(|(k, _)| *k == key)?.1;
                    let found: Vec<(String, String)> = wants.iter().map(|w| engine.doc_value_mismatch(v, w, false)).collect::<Option<_>>()?;
                    return Some((v.text_range(), format!(", but `{}` is sent.", found[0].0)));
                }
            },
        };
        if !kinds.iter().all(|kind| wants.iter().all(|w| doc_accepts(w, kind) == Some(false))) {
            return None;
        }
        Some((v.text_range(), format!(", but {what} is sent.")))
    }

    /// The NUI name or data field under the cursor, with what the resource's
    /// page has for it: an action sent (`SendNUIMessage({ action = '|' })`,
    /// `SendNui('|')`), a callback registered (`RegisterNUICallback('|')`), a
    /// field of the data sent with an action (`data = { | }`).
    pub fn nui_at(&self, path: &Path, parse: &crate::Parse, names: &crate::Names, text: &str, offset: crate::TextSize) -> Option<NuiAt> {
        use cfx_lua_syntax::SyntaxKind::*;
        let root = parse.syntax();
        let at = root.token_at_offset(offset);
        let string = [at.clone().left_biased(), at.clone().right_biased()]
            .into_iter()
            .flatten()
            .find(|t| t.kind() == STRING && t.text_range().start() < offset && offset <= t.text_range().end());
        // A place among a table constructor's entries: after `{` or `,`, or a
        // name being typed as an entry.
        let entry = || {
            let t = at.clone().left_biased()?;
            match t.parent()? {
                p if p.kind() == TABLE_EXPR => Some((p, None)),
                p if t.kind() == NAME && p.kind() == NAME_EXPR => {
                    let f = p.parent().filter(|f| f.kind() == FIELD_POS)?;
                    Some((f.parent().filter(|x| x.kind() == TABLE_EXPR)?, Some(t.text_range())))
                }
                _ => None,
            }
        };
        let table = if string.is_none() { Some(entry()?) } else { None };
        let (k, cx) = self.query_cx(path);
        if cx.side == FileSide::Server {
            return None;
        }
        let index = self.resources[cx.res?].nui.as_ref()?;
        let page = index.page.as_ref()?;
        let overlay = std::cell::OnceCell::new();
        let parts = |call: &cfx_lua_syntax::SyntaxNode| {
            let overlay = overlay.get_or_init(|| api::file_api_full(parse, text, names));
            let q = Q::new(self, Some((k.as_str(), overlay)));
            self.nui_parts(&q, &cx, text, names, page, call)
        };
        let call_of = |args: Option<cfx_lua_syntax::SyntaxNode>| args.filter(|a| a.kind() == ARG_LIST)?.parent().filter(|c| c.kind() == CALL_EXPR);
        let name_of = |n: &cfx_lua_syntax::SyntaxNode| (n.kind() == LITERAL_EXPR).then(|| crate::util::unquote(text[n.text_range()].trim()).map(str::to_string)).flatten();
        if let Some(tok) = string {
            let lit = tok.parent().filter(|l| l.kind() == LITERAL_EXPR)?;
            let quoted = tok.text_range();
            let s = tok.text();
            let closed = s.len() >= 2 && s.ends_with(&s[..1]);
            let content = crate::TextRange::new(quoted.start() + crate::TextSize::from(1), if closed { quoted.end() - crate::TextSize::from(1) } else { quoted.end() });
            if offset > content.end() {
                return None;
            }
            let written = text[content].to_string();
            let p = lit.parent()?;
            if p.kind() == ARG_LIST && p.first_child().as_ref() == Some(&lit) {
                let call = call_of(Some(p.clone()))?;
                let callee = call.first_child()?;
                let global = callee.kind() == NAME_EXPR && callee.first_token().is_some_and(|t| api::is_global(names, t.text_range()));
                if global && matches!(text[callee.text_range()].trim(), "RegisterNUICallback" | "RegisterNuiCallback") {
                    let items = index.requests.iter().map(|(n, r)| (n.clone(), format!("{} call(s) in the NUI page", r.len()))).collect();
                    let sites: Vec<(PathBuf, u32)> = index.requests.get(&written).map(|r| r.iter().map(|r| (r.file.clone(), r.offset)).collect()).unwrap_or_default();
                    let hover = index.requests.get(&written).map(|r| {
                        let reply = r.iter().filter_map(|r| page.reply.and_then(|i| r.generics.get(usize::from(i)))).next();
                        let reply = reply.map(|t| format!(", waiting for `{t}`")).unwrap_or_default();
                        format!("NUI callback: the page calls `{}('{written}')` {} time(s){reply}.", page.request, r.len())
                    });
                    return Some(NuiAt { target: NuiTarget::Callback, name: written, range: content, items, sites, hover });
                }
            }
            let call = if p.kind() == FIELD_NAMED { call_of(p.parent().filter(|t| t.kind() == TABLE_EXPR)?.parent())? } else { call_of(Some(p))? };
            let (action, _) = parts(&call)?;
            if action.as_ref() != Some(&lit) {
                return None;
            }
            let items = index.handlers.iter().map(|(n, t)| (n.clone(), t.as_ref().map(|(shown, _)| shown.clone()).unwrap_or_default())).collect();
            let sites = index.handler_sites.get(&written).cloned().unwrap_or_default();
            let hover = index.handlers.get(&written).map(|t| match t {
                Some((shown, ty)) => format!("NUI message: the page's `{}<{shown}>('{written}')` reads\n```lua\n{}\n```", page.listen, crate::luacats::view(ty)),
                None => format!("NUI message: the page's `{}('{written}')` handles it.", page.listen),
            });
            return Some(NuiAt { target: NuiTarget::Action, name: written, range: content, items, sites, hover });
        }
        let (table, typed) = table?;
        let p = table.parent()?;
        let call = if p.kind() == FIELD_NAMED { call_of(p.parent().filter(|t| t.kind() == TABLE_EXPR)?.parent())? } else { call_of(Some(p))? };
        let (action, data) = parts(&call)?;
        if data.as_ref() != Some(&table) {
            return None;
        }
        let name = name_of(&action?)?;
        let Some(Some((_, ty))) = index.handlers.get(&name) else { return None };
        let ty = match ty {
            crate::luacats::DocType::Optional(t) => t.as_ref(),
            t => t,
        };
        let crate::luacats::DocType::Table(fields) = ty else { return None };
        let given: Vec<String> = crate::util::named_fields(&table).into_iter().map(|(k, _)| k).collect();
        let items = fields
            .iter()
            .filter_map(|f| match &f.key {
                crate::luacats::Key::Name(n) if !given.contains(n) => Some((n.clone(), format!("{}{}", crate::luacats::view(&f.ty), if f.optional { "?" } else { "" }))),
                _ => None,
            })
            .collect();
        Some(NuiAt { target: NuiTarget::Field, name, range: typed.unwrap_or(crate::TextRange::empty(offset)), items, sites: Vec::new(), hover: None })
    }

    /// fivem/event-argument-field: a handler (`RegisterNetEvent('e',
    /// function(data) ... data.x ... end)`) reading a field of a parameter that
    /// no trigger of the event sends. Only when the name is a literal no other
    /// string repeats and no TypeScript source names, it starts with the
    /// handler's resource name (`res:...`; another resource's escrow files
    /// cannot be read), that resource is readable, and every trigger of the
    /// event is a `Trigger*Event` sending a table constructor there.
    fn event_field_lints(&self, cx: &Cx, k: &str, text: &str, names: &crate::Names, call: &cfx_lua_syntax::SyntaxNode, overlay: &api::FileApi) -> Vec<(&'static str, crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let mut out = Vec::new();
        // The handler, and for a callback's (`lib.callback.register(name, fn)`)
        // the net event it travels as and the parameters before what is sent.
        let Some((name, func, callback)) = (|| {
            let callee = call.first_child()?;
            let callee_text = text[callee.text_range()].trim();
            let cb = crate::plugin::callback_call(callee_text).filter(|c| c.register && callee.kind() == INDEX_EXPR);
            if cb.is_none() && (callee.kind() != NAME_EXPR || !matches!(callee_text, "RegisterNetEvent" | "AddEventHandler" | "RegisterServerEvent")) {
                return None;
            }
            // A callback's object may be a local (`local ESX = exports.es_extended:getSharedObject()`).
            if cb.is_none() && !callee.first_token().is_some_and(|t| api::is_global(names, t.text_range())) {
                return None;
            }
            let args: Vec<_> = call.children().find(|c| c.kind() == ARG_LIST)?.children().collect();
            let name = crate::util::unquote(text[args.first().filter(|a| a.kind() == LITERAL_EXPR)?.text_range()].trim())?.to_string();
            let callback = match cb {
                Some(c) => Some((
                    format!("{}{name}", c.prefix),
                    match cx.side {
                        FileSide::Server => c.shift.0,
                        FileSide::Client => c.shift.1?,
                        _ => return None,
                    },
                )),
                None => None,
            };
            Some((name, args.get(1).filter(|f| f.kind() == FUNCTION_EXPR)?.clone(), callback))
        })() else {
            return out;
        };
        let res = match cx.res {
            Some(r) if !self.resources[r].escrow && !self.resources[r].manifest.dynamic && !self.duplicate_names.contains(&self.resources[r].name.to_lowercase()) => &self.resources[r],
            _ => return out,
        };
        let own = name.split_once(':').is_some_and(|(prefix, _)| prefix.eq_ignore_ascii_case(&res.name));
        // The name in another string: a function may wait for it or trigger
        // it (`registerAction('res:x', ...)`).
        let repeated = self.event_strings.contains_key(&name) || overlay.event_strings.contains(&name);
        if !own || repeated || self.ts_events.contains(&name) {
            return out;
        }
        let (event, shift) = callback.clone().unwrap_or_else(|| (name.clone(), 0));
        let (shown, name) = (name, event);
        let senders = if callback.is_some() { "waits" } else { "triggers" };
        // Every trigger, this file's as it is now (a callback's: every wait,
        // and no other function reaching it).
        let mut sends: Vec<&api::EventSend> = Vec::new();
        for (path, e) in &self.files {
            let api = if path.as_str() == k { overlay } else { &e.api };
            let triggers = api.events_triggered.iter().filter(|(n, _)| *n == name).count();
            let before = sends.len();
            sends.extend(api.event_sends.iter().filter(|s| s.name == name));
            if (callback.is_none() && sends.len() - before != triggers) || (callback.is_some() && triggers > 0) {
                return out;
            }
        }
        if sends.is_empty() {
            return out;
        }
        let params: Vec<cfx_lua_syntax::SyntaxToken> = func
            .descendants()
            .find(|c| c.kind() == PARAM_LIST)
            .map(|l| l.children().filter(|p| p.kind() == PARAM).filter_map(|p| p.first_token()).filter(|t| t.kind() == NAME).collect())
            .unwrap_or_default();
        let root = func.ancestors().last();
        for (i, param) in params.iter().enumerate().skip(shift) {
            let i = i - shift;
            // The fields sent here: every trigger sends a table constructor.
            let Some(mut sent) = sends
                .iter()
                .map(|s| match s.args.get(i) {
                    Some(fields) => fields.clone(),
                    None => None,
                })
                .collect::<Option<Vec<Vec<String>>>>()
                .map(|v| v.concat())
            else {
                continue;
            };
            let Some(d) = names.decls.iter().position(|d| d.range == param.text_range()) else { continue };
            let refs: Vec<&crate::NameRef> = names.refs.iter().filter(|r| r.target == crate::Target::Decl(d)).collect();
            if refs.iter().any(|r| r.access != crate::Access::Read) {
                continue;
            }
            let field_of = |r: &crate::TextRange| {
                let n = root.as_ref()?.covering_element(*r).into_token()?.parent()?.parent().filter(|e| e.kind() == INDEX_EXPR)?;
                let key = n.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME)?;
                let assigned = n.parent().is_some_and(|p| p.kind() == VAR_LIST || (p.kind() == COMPOUND_ASSIGN_STAT && p.first_child().as_ref() == Some(&n)));
                Some((key, assigned))
            };
            let fields: Vec<(cfx_lua_syntax::SyntaxToken, bool)> = refs.iter().filter_map(|r| field_of(&r.range)).collect();
            sent.extend(fields.iter().filter(|(_, a)| *a).map(|(k, _)| k.text().to_string()));
            sent.sort();
            sent.dedup();
            for (key, _) in fields.iter().filter(|(k, a)| !a && !sent.iter().any(|s| s == k.text())) {
                let near = near_field(key.text(), &sent).map(|n| format!(" Did you mean `{n}`?")).unwrap_or_default();
                let what = sent.iter().map(|s| format!("`{s}`")).collect::<Vec<_>>().join(", ");
                let what = if what.is_empty() { "an empty table".to_string() } else { what };
                out.push(("fivem/event-argument-field", key.text_range(), format!("The {senders} of `{shown}` send {what} here: no `{}`.{near}", key.text())));
            }
        }
        out
    }

    /// `RegisterNUICallback('x', function(data, cb) ... end)` against the
    /// page's requests for `x`: a field of `data` no request sends (each sends
    /// an object literal or names its data type), and `cb(v)` against the reply
    /// type the requests that use the reply wait for (all the same, written).
    #[allow(clippy::too_many_arguments)]
    fn nui_callback_lints<'t>(
        &self,
        cx: &Cx,
        text: &'t str,
        names: &'t crate::Names,
        call: &cfx_lua_syntax::SyntaxNode,
        types: &SendTypes<'t>,
        config: &crate::lint::LintConfig,
        path: &std::path::Path,
    ) -> Vec<(&'static str, crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let mut out = Vec::new();
        let Some((index, page, name, func)) = (|| {
            if cx.side == FileSide::Server || call.kind() != CALL_EXPR {
                return None;
            }
            let callee = call.first_child().filter(|c| c.kind() == NAME_EXPR)?;
            if !matches!(text[callee.text_range()].trim(), "RegisterNUICallback" | "RegisterNuiCallback") || !callee.first_token().is_some_and(|t| api::is_global(names, t.text_range())) {
                return None;
            }
            let index = self.resources[cx.res?].nui.as_ref()?;
            let args: Vec<_> = call.children().find(|c| c.kind() == ARG_LIST)?.children().collect();
            let name = crate::util::unquote(text[args.first().filter(|a| a.kind() == LITERAL_EXPR)?.text_range()].trim())?.to_string();
            let func = args.get(1).filter(|f| f.kind() == FUNCTION_EXPR)?.clone();
            Some((index, index.page.as_ref()?, name, func))
        })() else {
            return out;
        };
        // The handler's types as the engine reads them (`nui_callbacks`):
        // this rule reports their uses in the handler, the engine does not
        // (`Infer::nui_handler_param`).
        let Some((_, sig)) = self.nui_callbacks(path).into_iter().find(|(n, _)| *n == name) else { return out };
        let contract = index.contract_callbacks.contains_key(&name).then(|| format!("{}['{name}']", page.callback_types.as_deref().unwrap_or_default()));
        let requests = index.requests.get(&name).map_or(&[][..], |r| r.as_slice());
        let params: Vec<cfx_lua_syntax::SyntaxToken> = func
            .descendants()
            .find(|c| c.kind() == PARAM_LIST)
            .map(|l| l.descendants_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect())
            .unwrap_or_default();
        let decl_of = |i: usize| {
            let t = params.get(i)?;
            names.decls.iter().position(|d| d.range == t.text_range())
        };
        // The reads of a parameter, unless the handler assigns it.
        let reads = |d: usize| -> Option<Vec<crate::TextRange>> {
            let refs: Vec<&crate::NameRef> = names.refs.iter().filter(|r| r.target == crate::Target::Decl(d)).collect();
            if refs.iter().any(|r| r.access != crate::Access::Read) {
                return None;
            }
            Some(refs.iter().map(|r| r.range).collect())
        };
        let request = &page.request;
        let said = contract.clone().unwrap_or_else(|| format!("{request}('{name}')"));
        // The data's fields.
        fn field_names(t: &crate::luacats::DocType) -> Option<Vec<String>> {
            match t {
                crate::luacats::DocType::Table(fields) => fields.iter().map(|f| match &f.key { crate::luacats::Key::Name(n) => Some(n.clone()), _ => None }).collect(),
                crate::luacats::DocType::Union(ts) => ts.iter().map(field_names).collect::<Option<Vec<_>>>().map(|v| v.concat()),
                _ => None,
            }
        }
        let sent = sig.params.first().and_then(|p| p.ty.as_ref()).and_then(field_names);
        if let (Some(mut sent), Some(uses)) = (sent, decl_of(0).and_then(reads)) {
            let root = func.ancestors().last();
            let field_of = |r: &crate::TextRange| {
                let n = root.as_ref()?.covering_element(*r).into_token()?.parent()?.parent().filter(|e| e.kind() == INDEX_EXPR)?;
                // `data.x` as a value, not `data.x = v`.
                let key = n.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME)?;
                let assigned = n.parent().is_some_and(|p| p.kind() == VAR_LIST || (p.kind() == COMPOUND_ASSIGN_STAT && p.first_child().as_ref() == Some(&n)));
                Some((key, assigned))
            };
            let fields: Vec<(cfx_lua_syntax::SyntaxToken, bool)> = uses.iter().filter_map(field_of).collect();
            sent.extend(fields.iter().filter(|(_, a)| *a).map(|(k, _)| k.text().to_string()));
            sent.sort();
            sent.dedup();
            for (key, _) in fields.iter().filter(|(k, a)| !a && !sent.iter().any(|s| s == k.text())) {
                let near = near_field(key.text(), &sent).map(|n| format!(" Did you mean `{n}`?")).unwrap_or_default();
                let what = if sent.is_empty() { "no data".to_string() } else { sent.iter().map(|s| format!("`{s}`")).collect::<Vec<_>>().join(", ") };
                out.push(("fivem/nui-callback-field", key.text_range(), format!("The NUI page's `{said}` sends {what}: no `{}` here.{near}", key.text())));
            }
        }
        // The reply the engine gives `cb` (the requests' type, all the same).
        let want = match sig.params.get(1).and_then(|p| p.ty.as_ref()) {
            Some(crate::luacats::DocType::Fun(cb)) => cb.params.first().and_then(|p| p.ty.clone()),
            _ => None,
        };
        let Some(want) = want.filter(|t| !matches!(t, crate::luacats::DocType::Name(n) if n == "any")) else { return out };
        // `cb`'s parameter is `reply?` (as the engine types it): a value that
        // may be nil is checked by the rest.
        let taken = crate::luacats::DocType::Optional(Box::new(want.clone()));
        let want = &want;
        let shown = requests.iter().filter(|r| r.used).find_map(|r| r.generics.get(usize::from(page.reply?)).cloned()).filter(|_| contract.is_none()).unwrap_or_else(|| crate::luacats::view(want));
        let head = contract.clone().unwrap_or_else(|| format!("{request}<{shown}>('{name}')"));
        let Some(uses) = decl_of(1).and_then(reads) else { return out };
        let root = func.ancestors().last();
        for r in uses {
            let Some(cb) = root
                .as_ref()
                .and_then(|n| n.covering_element(r).into_token())
                .and_then(|t| t.parent())
                .filter(|n| n.kind() == NAME_EXPR)
                .and_then(|n| n.parent())
                .filter(|c| c.kind() == CALL_EXPR)
            else {
                continue;
            };
            let Some(v) = cb.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.children().next()) else { continue };
            if let Some((range, tail)) = self.sent_against(&v, &[&taken], &cb, text, names, types, config, path, None) {
                out.push(("fivem/nui-callback-reply", range, format!("The NUI page's `{head}` waits for `{shown}` here{tail}")));
            }
        }
        out
    }

    /// The action and data a call sends the NUI page: `SendNUIMessage({ ... })`
    /// by the page library's keys, or a function sending its parameters as
    /// them.
    fn nui_parts(&self, q: &Q, cx: &Cx, text: &str, names: &crate::Names, page: &crate::plugin::NuiPage, call: &cfx_lua_syntax::SyntaxNode) -> Option<(Option<cfx_lua_syntax::SyntaxNode>, Option<cfx_lua_syntax::SyntaxNode>)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let callee = call.first_child()?;
        let args = call.children().find(|c| c.kind() == ARG_LIST).filter(|a| a.first_token().is_some_and(|t| t.kind() == L_PAREN))?;
        let values: Vec<cfx_lua_syntax::SyntaxNode> = args.children().collect();
        let global = callee.kind() == NAME_EXPR && callee.first_token().is_some_and(|t| api::is_global(names, t.text_range()));
        if global && text[callee.text_range()].trim() == "SendNUIMessage" {
            let fields = crate::util::named_fields(values.first()?);
            let get = |k: &str| fields.iter().find(|(f, _)| f == k).map(|(_, v)| v.clone());
            return Some((get(&page.action), get(&page.data)));
        }
        values.first().filter(|f| f.kind() == LITERAL_EXPR && text[f.text_range()].trim_start().starts_with(['"', '\'']))?;
        let sent = self.nui_sender(q, cx, text, names, &callee);
        let arg = |k: &str| sent.iter().find(|(f, _)| f == k).and_then(|(_, i)| values.get(usize::from(*i)).cloned());
        Some((arg(&page.action), arg(&page.data)))
    }

    /// The NUI page's side of `SendNUIMessage({ action = 'x', data = v })`, of
    /// a call to a function sending it (`SendNui('x', v)`) and of
    /// `RegisterNUICallback('x', cb)`, by the page library a plugin describes
    /// (its listener, request and message keys): an action the page has no
    /// listener for, the data against the type that listener reads, a
    /// callback the page never requests. Only when every listener and request
    /// of the page was read.
    #[allow(clippy::too_many_arguments)]
    fn nui_lint<'t>(
        &self,
        q: &Q,
        cx: &Cx,
        text: &'t str,
        names: &'t crate::Names,
        call: &cfx_lua_syntax::SyntaxNode,
        senders: &mut HashMap<String, Vec<(String, u8)>>,
        types: &SendTypes<'t>,
        config: &crate::lint::LintConfig,
        path: &std::path::Path,
    ) -> Vec<(&'static str, crate::TextRange, String)> {
        let mut out = Vec::new();
        let found = self.nui_call_lint(q, cx, text, names, call, senders, types, config, path, &mut out);
        out.splice(0..0, found);
        out
    }

    /// `nui_lint` for one call: its finding; the payload's unchecked fields
    /// go to `unchecked`.
    #[allow(clippy::too_many_arguments)]
    fn nui_call_lint<'t>(
        &self,
        q: &Q,
        cx: &Cx,
        text: &'t str,
        names: &'t crate::Names,
        call: &cfx_lua_syntax::SyntaxNode,
        senders: &mut HashMap<String, Vec<(String, u8)>>,
        types: &SendTypes<'t>,
        config: &crate::lint::LintConfig,
        path: &std::path::Path,
        unchecked: &mut Vec<(&'static str, crate::TextRange, String)>,
    ) -> Option<(&'static str, crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        if cx.side == FileSide::Server || call.kind() != CALL_EXPR {
            return None;
        }
        let index = self.resources[cx.res?].nui.as_ref().filter(|p| !p.handlers.is_empty())?;
        let page = index.page.as_ref()?;
        let callee = call.first_child()?;
        let args = call.children().find(|c| c.kind() == ARG_LIST).filter(|a| a.first_token().is_some_and(|t| t.kind() == L_PAREN))?;
        let values: Vec<cfx_lua_syntax::SyntaxNode> = args.children().collect();
        let global = callee.kind() == NAME_EXPR && callee.first_token().is_some_and(|t| api::is_global(names, t.text_range()));
        let callee_text = text[callee.text_range()].trim();
        if global && matches!(callee_text, "RegisterNUICallback" | "RegisterNuiCallback") {
            let first = values.first().filter(|f| f.kind() == LITERAL_EXPR)?;
            let name = crate::util::unquote(text[first.text_range()].trim())?;
            if !index.calls_known || index.requests.is_empty() || index.requests.contains_key(name) {
                return None;
            }
            let near = near_field(name, &index.requests.keys().cloned().collect::<Vec<_>>()).map(|n| format!(" Did you mean `{n}`?")).unwrap_or_default();
            let request = &page.request;
            return Some(("fivem/nui-callback-uncalled", first.text_range(), format!("The NUI page never calls `{request}('{name}')`: nothing reaches this callback.{near}")));
        }
        if !index.handlers_known {
            return None;
        }
        let (action, data) = if global && callee_text == "SendNUIMessage" {
            let fields = crate::util::named_fields(values.first()?);
            let get = |k: &str| fields.iter().find(|(f, _)| f == k).map(|(_, v)| v.clone());
            (get(&page.action)?, get(&page.data))
        } else {
            // Only a call whose first argument is a string may name an action.
            values.first().filter(|f| f.kind() == LITERAL_EXPR && text[f.text_range()].trim_start().starts_with(['"', '\'']))?;
            let sent = senders.entry(callee_text.to_string()).or_insert_with(|| self.nui_sender(q, cx, text, names, &callee));
            let arg = |k: &str| sent.iter().find(|(f, _)| f == k).and_then(|(_, i)| values.get(usize::from(*i)).cloned());
            (arg(&page.action)?, arg(&page.data))
        };
        if action.kind() != LITERAL_EXPR {
            return None;
        }
        let name = crate::util::unquote(text[action.text_range()].trim())?;
        let listen = &page.listen;
        match index.handlers.get(name) {
            None => {
                let near = near_field(name, &index.handlers.keys().cloned().collect::<Vec<_>>()).map(|n| format!(" Did you mean `{n}`?")).unwrap_or_default();
                Some(("fivem/nui-message-unhandled", action.text_range(), format!("The NUI page has no `{listen}('{name}')`: nothing handles this message.{near}")))
            }
            Some(Some((shown, want))) => {
                let code = "fivem/nui-payload-unchecked";
                let mut skipped = Vec::new();
                let on = config.rule_on(code);
                let found = self.sent_against(&data?, &[want], call, text, names, types, config, path, on.then_some(&mut skipped));
                let head = format!("The NUI page's `{listen}('{name}')` reads `{shown}` here");
                unchecked.extend(skipped.into_iter().map(|(range, tail)| (code, range, format!("{head}{tail}"))));
                let (range, tail) = found?;
                Some(("fivem/nui-message-type", range, format!("{head}{tail}")))
            }
            Some(None) => None,
        }
    }

    /// The fields a called function sends the NUI page from its parameters
    /// (`function SendNui(method, data) SendNUIMessage({ action = method, data
    /// = data }) end`): every function the name may hold sends the same ones.
    fn nui_sender(&self, q: &Q, cx: &Cx, text: &str, names: &crate::Names, callee: &cfx_lua_syntax::SyntaxNode) -> Vec<(String, u8)> {
        let Some((root, fields)) = crate::assist::chain(text, names, callee) else { return Vec::new() };
        let r = fields.into_iter().fold(root, |r, f| Ref::Field(Box::new(r), f));
        q.budget.set(BUDGET);
        if !q.funcs_complete(&r, cx, &mut HashSet::default()) {
            return Vec::new();
        }
        let mut found = Vec::new();
        q.funcs_of_ref(&r, cx, &mut found, &mut HashSet::default());
        let Some((first, _)) = found.first() else { return Vec::new() };
        if found.iter().all(|(f, _)| f.nui == first.nui && !f.method) { first.nui.clone() } else { Vec::new() }
    }

    fn net_event_local_only(&self, call: &cfx_lua_syntax::SyntaxNode, text: &str, cx: &Cx, overlay: &api::FileApi) -> Option<(crate::TextRange, String)> {
        use cfx_lua_syntax::SyntaxKind::*;
        let first = call.children().find(|c| c.kind() == ARG_LIST)?.children().next().filter(|f| f.kind() == LITERAL_EXPR)?;
        let name = crate::util::unquote(text[first.text_range()].trim())?;
        // The stored summary of this file is replaced by the current one.
        let stored = self.files.get(cx.file.as_str()).map(|e| &e.api);
        let count = |map: &HashMap<String, usize>, own: &dyn Fn(&api::FileApi) -> bool| {
            let total = map.get(name).copied().unwrap_or(0);
            let before = usize::from(stored.is_some_and(own));
            total - before.min(total) + usize::from(own(overlay))
        };
        let server_bound = count(&self.server_bound, &|a| a.server_bound.iter().any(|n| n == name));
        let fired = count(&self.fired_locally, &|a| a.fired_locally.iter().any(|n| n == name));
        let strings = count(&self.event_strings, &|a| a.event_strings.iter().any(|n| n == name));
        if server_bound > 0 || fired == 0 || strings > 0 || self.ts_events.contains(name) {
            return None;
        }
        let escrow = |res: &str| self.by_name.get(&res.to_lowercase()).is_some_and(|&id| self.resources[id].escrow);
        if cx.res.is_some_and(|id| self.resources[id].escrow) || name.split(':').next().is_some_and(escrow) {
            return None;
        }
        Some((
            first.text_range(),
            format!("Only server code fires `{name}` (`TriggerEvent`), but `RegisterNetEvent` lets every client send it too: use `AddEventHandler` unless clients should."),
        ))
    }

    /// The name of the resource answering for `name`.
    pub(crate) fn provider_name(&self, name: &str) -> Option<String> {
        let q = Q::new(self, None);
        q.provider(name).map(|id| self.resources[id].name.clone())
    }

    /// The declared types a value has (`xPlayer`, `vector3`,
    /// `fun(id: number):xPlayer?`), as the editor shows them; empty when none
    /// is known.
    /// The database row type `r` holds in `file` (see `Q::row_type`); `r` a
    /// `Ref::Doc` of a row class name the file's own types give.
    pub(crate) fn row_type(&self, file: &Path, overlay: Option<&api::FileApi>, r: &Ref) -> Option<DocType> {
        let (k, cx) = self.query_cx(file);
        let q = Q::new(self, overlay.map(|o| (k.as_str(), o)));
        q.row_type(r, &cx)
    }

    pub fn type_views(&self, file: &Path, overlay: Option<&api::FileApi>, r: &Ref) -> Vec<String> {
        let (k, cx) = self.query_cx(file);
        let q = Q::new(self, overlay.map(|o| (k.as_str(), o)));
        let mut out = Vec::new();
        q.type_views(r, &cx, 0, &mut out);
        out
    }

    /// Runs `f` with a query over the workspace and the file's key and state.
    pub(crate) fn with_query<R>(&self, file: &Path, f: impl FnOnce(&Q<'_>, &str, &Cx) -> R) -> R {
        let (k, cx) = self.query_cx(file);
        f(&Q::new(self, None), &k, &cx)
    }

    /// `crate::assist::chain` of a callee, with `exports[GetCurrentResourceName()]`
    /// (`api::ExportsKey::Own`) read as the file's own resource.
    fn callee_chain(&self, cx: &Cx, text: &str, names: &crate::Names, callee: &cfx_lua_syntax::SyntaxNode) -> Option<(Ref, Vec<String>)> {
        crate::assist::chain(text, names, callee).or_else(|| match api::exports_key(text, names, callee)? {
            api::ExportsKey::Own => Some((Ref::Global("exports".to_string()), vec![self.resources[cx.res?].name.clone()])),
            api::ExportsKey::Named(_) => None,
        })
    }

    fn query_cx(&self, file: &Path) -> (String, Cx) {
        self.query_cx_as(file, None)
    }

    /// `query_cx`, read as a file of `side` when given (a branch of a shared
    /// file that runs on one side, `crate::branch`).
    fn query_cx_as(&self, file: &Path, side: Option<FileSide>) -> (String, Cx) {
        let k = key(file);
        let q = Q::new(self, None);
        let mut cx = q.cx_of(&k, FileSide::Unknown);
        if let Some(s) = side {
            cx.side = s;
        }
        (k, cx)
    }

    /// The fields of `root.fields...` seen from a file. `root` is a `Ref` of the
    /// file (`Ref::Global`, `Ref::Local` by declaration index); `overlay` is the
    /// file's current summary when the stored one may be older.
    pub fn api_members(&self, file: &Path, overlay: Option<&api::FileApi>, root: &Ref, fields: &[String]) -> Vec<ApiItem> {
        let (k, cx) = self.query_cx(file);
        let q = Q::new(self, overlay.map(|o| (k.as_str(), o)));
        let mut vals = Vec::new();
        let r = fields.iter().fold(root.clone(), |r, f| Ref::Field(Box::new(r), f.clone()));
        q.resolve(&r, &cx, &mut vals);
        let mut members = Vec::new();
        let mut seen = HashSet::default();
        for v in vals {
            if let Val::Anchor(a) = v {
                q.members(&a, &mut members, &mut seen);
            }
        }
        members.sort_by(|a, b| a.name.cmp(&b.name));
        members.iter().map(|m| q.item(m)).collect()
    }

    /// One field (`fields` not empty) or global, seen from a file.
    pub fn api_item(&self, file: &Path, overlay: Option<&api::FileApi>, root: &Ref, fields: &[String]) -> Option<ApiItem> {
        let (k, cx) = self.query_cx(file);
        let q = Q::new(self, overlay.map(|o| (k.as_str(), o)));
        q.member_item(&cx, root, fields)
    }

    /// The exports of the resource answering for `resource`, seen from a file
    /// (its side picks which exports it can call). `None`: no such resource in
    /// the workspace.
    pub fn exports_of(&self, file: &Path, resource: &str) -> Option<Exports> {
        let (_, cx) = self.query_cx(file);
        self.exports_on(resource, cx.side)
    }

    /// One export, seen from a file (either side; `side` tells which).
    pub fn export_item(&self, file: &Path, resource: &str, name: &str) -> Option<ApiItem> {
        let q = Q::new(self, None);
        let raw = q.exports_raw(resource)?;
        let (_, members, sides, _) = &*raw;
        let (_, cx) = self.query_cx(file);
        let mut found: Vec<(&Member, FileSide)> =
            members.iter().zip(sides.iter().copied()).filter(|(m, _)| m.name == name).collect();
        found.sort_by_key(|(_, s)| !side_sees(cx.side, *s));
        let (m, s) = found.first()?;
        let mut item = q.item(m);
        item.side = *s;
        Some(item)
    }

    pub fn exports_on(&self, resource: &str, side: FileSide) -> Option<Exports> {
        let q = Q::new(self, None);
        let raw = q.exports_raw(resource)?;
        let (id, members, sides, complete) = &*raw;
        let mut out = Exports { resource: self.resources[*id].name.clone(), complete: *complete, ..Exports::default() };
        for (m, s) in members.iter().zip(sides) {
            let mut item = q.item(m);
            item.side = *s;
            if side_sees(side, *s) { out.items.push(item) } else { out.other_side.push(item) }
        }
        out.items.sort_by(|a, b| a.name.cmp(&b.name));
        out.other_side.sort_by(|a, b| a.name.cmp(&b.name));
        Some(out)
    }

    /// Resource names with exports (and the names they `provide`), for
    /// `exports.` completion.
    /// Every class, alias and enum name of the workspace.
    pub fn doc_type_names(&self) -> Vec<String> {
        self.classes.keys().chain(self.doc_names.keys()).cloned().collect()
    }

    /// Whether a file of the workspace declares the class.
    pub fn has_class(&self, name: &str) -> bool {
        self.classes.contains_key(name)
    }

    pub fn export_resources(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for r in &self.resources {
            let has = r.files.iter().any(|f| {
                self.files.get(f).is_some_and(|e| !e.api.exports.is_empty() || !e.api.export_calls.is_empty() || !e.api.exports_from.is_empty())
            }) || !r.manifest.client_exports.is_empty()
                || !r.manifest.server_exports.is_empty();
            if has {
                out.push(r.name.clone());
                out.extend(r.manifest.provides.iter().cloned());
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// Whether some file marks a definition with this name `---@deprecated`.
    pub fn has_deprecated(&self, name: &str) -> bool {
        self.deprecated.contains_key(name)
    }

    /// The members of a Lua expression evaluated at the end of a file
    /// (`QBCore.Functions`, `lib.callback`, `exports.qbx_core:GetCoreObject()`).
    /// `None`: the expression does not parse or resolves to nothing known.
    pub fn members_of_expression(&self, file: &Path, file_text: &str, expression: &str) -> Option<Vec<ApiItem>> {
        const NAME: &str = "__cfx_lua_ls_query";
        let expression = expression.trim().trim_end_matches(['.', ':']);
        if expression.is_empty() || expression.contains('\n') {
            return None;
        }
        let text = format!("{file_text}\nlocal {NAME} = {expression}\n");
        let p = crate::parse_file(file, &text);
        if !p.errors().is_empty() && crate::parse_file(file, file_text).errors().len() != p.errors().len() {
            return None;
        }
        let n = crate::names(&p, &text);
        let decl = n.decls.iter().rposition(|d| d.name == NAME)?;
        let overlay = api::file_api(&p, &text, &n);
        let items = self.api_members(file, Some(&overlay), &Ref::Local(decl as u32), &[]);
        (!items.is_empty()).then_some(items)
    }

    /// For each of `globals` (names the file can read): the value as an item
    /// (its parameters or type) and its members, read in one parse of the file.
    pub fn globals_overview(&self, file: &Path, file_text: &str, globals: &[String]) -> Vec<(Option<ApiItem>, Vec<ApiItem>)> {
        const NAME: &str = "__cfx_lua_ls_q";
        // `local all = { G = G, ... }`: its members are the globals as items.
        let fields: Vec<String> = globals.iter().map(|g| format!("{g} = {g}")).collect();
        let mut text = format!("{file_text}\nlocal {NAME} = {{ {} }}\n", fields.join(", "));
        for (i, g) in globals.iter().enumerate() {
            text.push_str(&format!("local {NAME}{i} = {g}\n"));
        }
        let p = crate::parse_file(file, &text);
        let n = crate::names(&p, &text);
        let overlay = api::file_api(&p, &text, &n);
        let local = |name: &str| n.decls.iter().rposition(|d| d.name == name).map(|d| Ref::Local(d as u32));
        let mut items = local(NAME).map(|r| self.api_members(file, Some(&overlay), &r, &[])).unwrap_or_default();
        globals
            .iter()
            .enumerate()
            .map(|(i, g)| {
                let item = items.iter().position(|it| it.name == *g).map(|at| items.swap_remove(at));
                let members = local(&format!("{NAME}{i}")).map(|r| self.api_members(file, Some(&overlay), &r, &[])).unwrap_or_default();
                (item, members)
            })
            .collect()
    }

    /// Globals, their fields, file-level local functions, exports and event
    /// handlers whose name matches `query` (fuzzy), best matches first.
    pub fn symbols(&self, query: &str, limit: usize) -> Vec<WsSymbol> {
        let query = query.trim();
        if query.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for e in self.files.values() {
            let api = &e.api;
            let res = e.resource.map(|id| self.resources[id].name.as_str()).unwrap_or("");
            for d in &api.defs {
                let (name, container) = match (&d.owner, d.path.split_last()) {
                    (Owner::Global(g), None) => (g.as_str(), String::new()),
                    (Owner::Global(g), Some((last, parent))) if parent.len() < 3 => {
                        (last.as_str(), std::iter::once(g.as_str()).chain(parent.iter().map(String::as_str)).collect::<Vec<_>>().join("."))
                    }
                    _ => continue,
                };
                if !fuzzy(name, query) {
                    continue;
                }
                let kind = match (&d.value, d.path.is_empty()) {
                    (Ref::Func(_), _) => WsSymbolKind::Function,
                    (_, true) => WsSymbolKind::Variable,
                    (_, false) => WsSymbolKind::Field,
                };
                out.push(WsSymbol { name: name.to_string(), container, kind, path: e.path.clone(), offset: d.offset });
            }
            let exports = api.exports.iter().map(|x| (&x.name, x.offset)).chain(api.export_calls.iter().map(|x| (&x.name, x.offset)));
            for (n, o) in exports {
                if fuzzy(n, query) {
                    out.push(WsSymbol { name: n.clone(), container: format!("exports.{res}"), kind: WsSymbolKind::Export, path: e.path.clone(), offset: o + 1 });
                }
            }
            for (n, o) in &api.events_handled {
                if fuzzy(n, query) {
                    out.push(WsSymbol { name: n.clone(), container: "event".into(), kind: WsSymbolKind::Event, path: e.path.clone(), offset: o + 1 });
                }
            }
        }
        let q = query.to_lowercase();
        out.sort_by_cached_key(|s| {
            let n = s.name.to_lowercase();
            (n != q, !n.starts_with(&q), !n.contains(&q), s.name.len(), s.name.clone(), s.path.clone(), s.offset)
        });
        out.truncate(limit);
        out
    }

    /// Every event name with the number of handlers and of triggers.
    pub fn event_names(&self) -> Vec<(String, usize, usize)> {
        let mut out: HashMap<&str, (usize, usize)> = HashMap::default();
        for e in self.files.values() {
            for (n, _) in &e.api.events_handled {
                out.entry(n).or_default().0 += 1;
            }
            for (n, _) in &e.api.events_triggered {
                out.entry(n).or_default().1 += 1;
            }
        }
        for e in self.resources.iter().flat_map(|r| &r.ts.events) {
            let c = out.entry(&e.name).or_default();
            if e.handler { c.0 += 1 } else { c.1 += 1 }
        }
        let mut v: Vec<(String, usize, usize)> = out.into_iter().map(|(n, (h, t))| (n.to_string(), h, t)).collect();
        v.sort();
        v
    }

    /// Where an event is registered (`true`) or triggered.
    /// The `.tlua` `declare event` of a name: its file, where the name starts,
    /// and the declaration as written (`declare event 'x'(a: T)`). None when
    /// no file or two files with different types declare it.
    pub fn event_declaration(&self, name: &str) -> Option<(PathBuf, u32, String)> {
        let mut found: Option<(PathBuf, u32, crate::luacats::FunType)> = None;
        for e in self.declaring.iter().filter_map(|f| self.files.get(f)) {
            for (_, f, at) in e.api.declared.events.iter().filter(|(n, ..)| n == name) {
                match &found {
                    Some((.., g)) if g != f => return None,
                    Some(_) => {}
                    None => found = Some((e.path.clone(), *at, f.clone())),
                }
            }
        }
        let (path, at, f) = found?;
        let sig = crate::luacats::view(&crate::luacats::DocType::Fun(Box::new(f)));
        Some((path, at, format!("declare event '{name}'{}", sig.strip_prefix("fun").unwrap_or(&sig))))
    }

    pub fn event_sites(&self, name: &str) -> Vec<(PathBuf, u32, bool)> {
        let mut out = Vec::new();
        for e in self.files.values() {
            out.extend(e.api.events_handled.iter().filter(|(n, _)| n == name).map(|(_, o)| (e.path.clone(), *o, true)));
            out.extend(e.api.events_triggered.iter().filter(|(n, _)| n == name).map(|(_, o)| (e.path.clone(), *o, false)));
        }
        out.extend(self.resources.iter().flat_map(|r| &r.ts.events).filter(|e| e.name == name).map(|e| (e.file.clone(), e.offset, e.handler)));
        out.sort();
        out
    }

    /// Event names the workspace registers or triggers, with where.
    pub fn events(&self) -> HashMap<String, Vec<(PathBuf, u32, bool)>> {
        let mut out: HashMap<String, Vec<(PathBuf, u32, bool)>> = HashMap::default();
        for e in self.files.values() {
            for (n, o) in &e.api.events_handled {
                out.entry(n.clone()).or_default().push((e.path.clone(), *o, true));
            }
            for (n, o) in &e.api.events_triggered {
                out.entry(n.clone()).or_default().push((e.path.clone(), *o, false));
            }
        }
        for e in self.resources.iter().flat_map(|r| &r.ts.events) {
            out.entry(e.name.clone()).or_default().push((e.file.clone(), e.offset, e.handler));
        }
        out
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
fn written_type(d: &Def, game: crate::library::Game, side: FileSide, bridge: &dyn Fn() -> crate::manifest::NativeBridge) -> Option<DocType> {
    match &d.value {
        Ref::Doc(t) => Some(t.clone()),
        Ref::Call(callee) => {
            let Ref::Global(g) = callee.as_ref() else { return None };
            let mut rets = crate::library::library().get(g).iter().filter(|i| i.function && crate::library::fits(i, game, side)).map(|i| crate::library::returns_in(g, i, bridge).into_iter().next());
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
            (true, false) => g.params.insert(0, crate::luacats::FunParam { name: "self".into(), ty: None, optional: false }),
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
        DocType::Generic(_, items) | DocType::Union(items) | DocType::Tuple(items) => items.iter_mut().for_each(|i| rename(i, from, to)),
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
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn local(ws_file: &Path, name: &str) -> Ref {
        let text = std::fs::read_to_string(ws_file).unwrap();
        let p = crate::parse(&text);
        let n = crate::names(&p, &text);
        Ref::Local(n.decls.iter().position(|d| d.name == name).unwrap() as u32)
    }

    fn names(items: &[ApiItem]) -> Vec<&str> {
        items.iter().map(|i| i.name.as_str()).collect()
    }

    /// Synthetic resources in the shapes the frameworks use: a core object
    /// returned by an export, functions exported in a `pairs` loop, a compat
    /// resource that `provide`s another name and registers exports through a
    /// required wrapper, and an ox_lib-like lazy `lib`.
    #[test]
    fn core_object_event_and_unknown_exports() {
        let root = std::env::temp_dir().join(format!("cfx-coreobj-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "qbx/fxmanifest.lua", "server_script 's.lua'\nprovide 'qb-core'\n");
        write(&root, "qbx/s.lua", "local function createQbExport(name, cb)\n  AddEventHandler(('__cfx_export_qb-core_%s'):format(name), function(set) set(cb) end)\nend\ncreateQbExport('GetCoreObject', function() return {} end)\n");
        write(&root, "half/fxmanifest.lua", "server_scripts { 's.lua', 'gone.lua' }\n");
        write(&root, "half/s.lua", "exports('A', function() end)\n");
        write(&root, "a/twice/fxmanifest.lua", "server_script 's.lua'\n");
        write(&root, "a/twice/s.lua", "exports('A', function() end)\n");
        write(&root, "b/twice/fxmanifest.lua", "server_script 's.lua'\n");
        write(&root, "b/twice/s.lua", "exports('B', function() end)\n");
        write(&root, "app/fxmanifest.lua", "server_script 's.lua'\n");
        let text = "TriggerEvent('QBCore:GetObject', function(o) QB = o end)\nexports.half:B()\nexports.twice:C()\n";
        write(&root, "app/s.lua", text);
        let lints = |ws: &Workspace| {
            let path = root.join("app/s.lua");
            let p = crate::parse(text);
            let n = crate::names(&p, text);
            crate::workspace::lint_file(ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
                .into_iter()
                .filter(|l| l.code.starts_with("qb/") || l.code.contains("export"))
                .map(|l| l.code)
                .collect::<Vec<_>>()
        };
        // `half` misses a script, `twice` has two copies: their exports are not known.
        assert_eq!(lints(&Workspace::scan(std::slice::from_ref(&root))), ["qb/core-object-event"]);
        write(&root, "qbx/h.lua", "AddEventHandler('QBCore:GetObject', function(cb) cb({}) end)\n");
        write(&root, "qbx/fxmanifest.lua", "server_scripts { 's.lua', 'h.lua' }\nprovide 'qb-core'\n");
        assert!(lints(&Workspace::scan(std::slice::from_ref(&root))).is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn event_argument_types() {
        let root = std::env::temp_dir().join(format!("cfx-evtype-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_script 's.lua'\nclient_script 'c.lua'\n");
        write(
            &root,
            "app/s.lua",
            "---@param amount integer\n---@param label? string\nlocal function buy(amount, label) print(amount, label) end\nRegisterNetEvent('app:buy', buy)\n---@param data table|string\nlocal function save(data) print(data) end\nRegisterNetEvent('app:save', save)\n---@param p Player\nlocal function hit(p) print(p) end\nRegisterNetEvent('app:hit', hit)\nRegisterNetEvent('app:raw', function(a) print(a) end)\n---@param n integer\nRegisterNetEvent('app:inline', function(n) print(n) end)\n",
        );
        let text = "TriggerServerEvent('app:buy', 'apple')\nTriggerServerEvent('app:buy', 2, 5)\nTriggerServerEvent('app:buy', 2, 'ok')\nTriggerServerEvent('app:save', {})\nTriggerServerEvent('app:save', true)\nTriggerServerEvent('app:hit', 'x')\nTriggerServerEvent('app:raw', 'x')\nlocal v = 'x'\nTriggerServerEvent('app:buy', v)\nTriggerServerEvent('app:inline', 'y')\n---@param name string\n---@param mixed string|number\nlocal function send(name, mixed)\n    TriggerServerEvent('app:buy', name)\n    TriggerServerEvent('app:buy', mixed)\nend\nsend('a', 1)\n";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<&str> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "fivem/event-argument-type")
            .map(|l| &text[l.range])
            .collect();
        // Left alone: a fitting value, a class type (`Player`), an undocumented
        // handler, one whose type partly fits. A name no doc types is checked
        // by what the type engine finds it is (`v` is a string).
        assert_eq!(found, ["'apple'", "5", "true", "v", "'y'", "name"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn export_argument_counts() {
        let root = std::env::temp_dir().join(format!("cfx-exparity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "server_script 's.lua'\n");
        write(
            &root,
            "lib/s.lua",
            "---@param amount integer\n---@param label? string\nlocal function give(amount, label) print(amount, label) end\nexports('give', give)\nexports('close', function() end)\nexports('any', function(...) print(...) end)\n",
        );
        write(&root, "shut/fxmanifest.lua", "server_script 's.lua'\nserver_script 'x.lua'\n");
        write(&root, "shut/s.lua", "exports('give', function(a) print(a) end)\n");
        write(&root, "shut/x.lua", "FXAP\u{1}\u{2}");
        write(&root, "app/fxmanifest.lua", "server_script 's.lua'\n");
        let text = "exports.lib:give()\nexports.lib:give(1, 'a', 3)\nexports.lib:give(1)\nexports.lib:close(...)\nexports.lib:close(1)\nexports.lib:any(1, 2, 3)\nexports.shut:give(1, 2)\n";
        write(&root, "app/s.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/s.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let got: Vec<(&str, &str)> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.ends_with("-parameter"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        // Left alone: `...` forwarded, a `...` export, an escrow resource.
        assert_eq!(got, [("missing-parameter", "exports.lib:give()"), ("redundant-parameter", "3"), ("redundant-parameter", "1")], "{got:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `cfx.strict`: an export without `---@return` returns what its own
    /// `return`s give; not without the switch, not when a value is unknown.
    #[test]
    fn strict_infers_the_returns_of_other_files() {
        let root = std::env::temp_dir().join(format!("cfx-inferret-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "server_script 's.lua'\n");
        write(
            &root,
            "lib/s.lua",
            "local players = {}
exports('getPlayer', function(id)
    if not players[id] then return nil end
    return { id = id }
end)
exports('isAdmin', function(id) return id == 1 end)
exports('count', function() return #players end)
exports('same', function(x) return x end)
exports('noReturn', function() print(1) end)
",
        );
        write(&root, "app/fxmanifest.lua", "server_script 's.lua'\n");
        let text = "local p = exports.lib:getPlayer(1)
print(p.id)
---@param s string
local function needs(s) print(s) end
needs(exports.lib:isAdmin(2))
needs(exports.lib:count())
needs(exports.lib:same(1))
";
        write(&root, "app/s.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/s.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found = |config: &crate::lint::LintConfig| -> Vec<String> {
            crate::workspace::lint_file(&ws, &path, &p, text, &n, config)
                .into_iter()
                .filter(|l| matches!(l.code, "need-check-nil" | "param-type-mismatch"))
                .map(|l| format!("{} {}", l.code, &text[l.range]))
                .collect()
        };
        assert!(found(&crate::lint::LintConfig::default()).is_empty());
        assert_eq!(
            found(&crate::lint::LintConfig { strict: true, ..Default::default() }),
            ["need-check-nil p", "param-type-mismatch exports.lib:isAdmin(2)", "param-type-mismatch exports.lib:count()"]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// fivem/event-argument-field: a handler reading a field no trigger sends.
    #[test]
    fn event_handler_fields_against_the_triggers() {
        let root = std::env::temp_dir().join(format!("cfx-evfield-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "myres/fxmanifest.lua", "client_script 'c.lua'\nserver_script 's.lua'\n");
        write(
            &root,
            "myres/c.lua",
            "TriggerServerEvent('myres:buy', { item = 'bread', count = 2 })
TriggerServerEvent('myres:buy', { item = 'water', count = 1, ['note'] = 'x' })
TriggerServerEvent('myres:sell', { item = 'bread' }, 5)
local d = { a = 1 }
TriggerServerEvent('myres:other', d)
TriggerServerEvent('free:buy', { item = 'x' })
TriggerServerEvent('myres:spread', { a = 1 }, table.unpack({}))
CreateThread(function()
    local r = lib.callback.await('myres:shop', false, { item = 'x', amout = 1 })
    lib.callback.await('myres:shop', false, { item = 'y', amout = 2 })
    lib.callback.await('myres:other2', false, { a = 1 })
    lib.callback.await('myres:wrapped', false, { a = 1 })
end)
registerAction('myres:wrapped', function(data) return data end)
local ESX = exports.es_extended:getSharedObject()
ESX.TriggerServerCallback('myres:esx', function() end, { a = 1 })
",
        );
        write(&root, "other/fxmanifest.lua", "client_script 'c.lua'\n");
        write(&root, "other/c.lua", "lib.callback.await(GetName(), false, { b = 1 })\n");
        let text = "RegisterNetEvent('myres:buy', function(data)
    print(data.item, data.count, data.note, data.itme)
end)
RegisterNetEvent('myres:sell', function(data, n)
    data.extra = 1
    print(data.item, data.amount, n)
end)
RegisterNetEvent('myres:other', function(data) print(data.b) end)
RegisterNetEvent('free:buy', function(data) print(data.zzz) end)
RegisterNetEvent('myres:spread', function(a, b) print(a.b, b.c) end)
lib.callback.register('myres:shop', function(source, data) return data.item, data.amount end)
lib.callback.register('myres:other2', function(source, data) return data.a end)
lib.callback.register('myres:wrapped', function(source, data) return data.b end)
local ESX = exports.es_extended:getSharedObject()
ESX.RegisterServerCallback('myres:esx', function(source, cb, data) cb(data.b) end)
";
        write(&root, "myres/s.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("myres/s.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let got: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "fivem/event-argument-field")
            .map(|l| format!("{} | {}", &text[l.range], l.message))
            .collect();
        // Silent: a table sent by name, another resource's prefix, a parameter
        // the handler writes, values after a call that spreads.
        assert_eq!(
            got,
            [
                "itme | The triggers of `myres:buy` send `count`, `item`, `note` here: no `itme`. Did you mean `item`?",
                "b | The triggers of `myres:spread` send `a` here: no `b`.",
                "amount | The waits of `myres:shop` send `amout`, `item` here: no `amount`. Did you mean `amout`?",
                "b | The waits of `myres:esx` send `a` here: no `b`.",
            ],
            "{got:#?}"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn event_tables_inside_tables() {
        // A handler's tables inside tables are checked as the top level is:
        // by a `{ ... }` shape and by a class of the resource.
        let root = std::env::temp_dir().join(format!("cfx-evnest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "shop/fxmanifest.lua", "server_script 's.lua'\nclient_script 'c.lua'\n");
        write(&root, "shop/s.lua", "---@class Item\n---@field name string\n---@field count integer\n\n---@param data { items: Item[] }\nRegisterNetEvent('shop:buy', function(data) print(data.items) end)\n---@param data { rows: { id: integer }[] }\nRegisterNetEvent('shop:rows', function(data) print(data.rows) end)\n");
        let text = "TriggerServerEvent('shop:buy', { items = { { name = 'a', count = 1 } } })\nTriggerServerEvent('shop:buy', { items = { { name = 'a', count = 'x' } } })\nTriggerServerEvent('shop:buy', { items = { { name = 'a' } } })\nTriggerServerEvent('shop:rows', { rows = { { id = 1 }, { id = 'x' } } })\nTriggerServerEvent('shop:rows', { rows = { {} } })\n";
        write(&root, "shop/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("shop/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "fivem/event-argument-type")
            .map(|l| format!("{} | {}", &text[l.range], l.message.split(" here").nth(1).unwrap_or_default()))
            .collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            found,
            [
                "count | , but `string` is given where `integer` fits.",
                "{ name = 'a' } | , but the table lacks `count`.",
                "id | , but `string` is given where `integer` fits.",
                "{} | , but the table lacks `id`.",
            ],
            "{found:?}"
        );
    }

    #[test]
    fn event_table_shapes() {
        let root = std::env::temp_dir().join(format!("cfx-evshape-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_script 's.lua'
client_script 'c.lua'
");
        write(
            &root,
            "app/s.lua",
            "---@class BuyData
---@field id integer
---@field amount number
---@field note? string

---@param data BuyData
RegisterNetEvent('app:buy', function(data) print(data.id, data.amount) end)
---@param info { name: string, count: integer }
RegisterNetEvent('app:give', function(info) print(info.name, info.count) end)
---@param any table
RegisterNetEvent('app:any', function(any) print(any) end)
",
        );
        let text = "TriggerServerEvent('app:buy', { id = 1 })
TriggerServerEvent('app:buy', { id = 1, amount = 2, price = 3 })
TriggerServerEvent('app:buy', { id = 1, amount = 2, note = 'x' })
TriggerServerEvent('app:give', { name = 'a' })
TriggerServerEvent('app:give', { name = 'a', count = 1 })
TriggerServerEvent('app:give', { name = 'a', count = 1, extra = true })
TriggerServerEvent('app:any', { x = 1 })
local k = 'id'
TriggerServerEvent('app:buy', { [k] = 1 })
";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "fivem/event-argument-type")
            .map(|l| format!("{} {}", &text[l.range], l.message.rsplit(' ').next().unwrap_or_default()))
            .collect();
        // Left alone: a full table, an optional field left out, a plain
        // `table`, a computed key.
        assert_eq!(found, ["{ id = 1 } `amount`.", "price `price`.", "{ name = 'a' } `count`.", "extra `extra`."], "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn nui_page_contract() {
        let root = std::env::temp_dir().join(format!("cfx-nui-ws-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'web/build/index.html'\nclient_scripts { 'client/nui.lua', 'client/main.lua' }\nfiles { 'web/build/index.html' }\n");
        write(&root, "app/web/package.json", "{}");
        write(
            &root,
            "app/web/src/types.ts",
            "export interface OpenData {\n  /** The row's id; a comment. */\n  id: number; // trailing comment\n  label: string\n  icon?: string;\n}\nexport type Mode = 'on' | 'off';\nexport interface Counts { [name: string]: number }\nexport interface Row { id: number; tags: string[]; note: string | null }\n",
        );
        write(
            &root,
            "app/web/src/App.tsx",
            "import { useNuiEvent, fetchNui } from 'fivem-nui-react';\nuseNuiEvent<OpenData>('open', () => {});\nuseNuiEvent<Mode>('mode', () => {});\nuseNuiEvent('close', () => {});\nuseNuiEvent<Record<string, number>>('rec', () => {});\nuseNuiEvent<Counts>('counts', () => {});\nuseNuiEvent<Row[]>('rows', () => {});\nuseNuiEvent<Row>('row', () => {});\nfetchNui('uiLoaded');\n",
        );
        // A type imported under another name reads as the declared one.
        write(&root, "app/web/src/Alias.tsx", "import {\n  type Mode as M,\n  OpenData as Data,\n} from './types';\nuseNuiEvent<M>('mode2', () => {});\nuseNuiEvent('data2', (d: Data) => {});\n");
        write(&root, "app/client/nui.lua", "function SendNui(method, data)\n    SendNUIMessage({ action = method, data = data })\nend\n");
        let text = "SendNui('open', { id = 1, label = 'x' })
SendNui('opne', { id = 1, label = 'x' })
SendNui('open', { id = 1 })
SendNui('open', { id = 1, label = 'x', lable = 2 })
SendNUIMessage({ action = 'mode', data = 5 })
SendNUIMessage({ action = 'mode', data = 'on' })
SendNUIMessage({ action = 'close' })
RegisterNUICallback('uiLoaded', function(_, cb) cb('ok') end)
RegisterNUICallback('uiLoadd', function(_, cb) cb('ok') end)
local function send(a, d) SendNUIMessage({ action = a, data = d }) end
send('nope', {})
print('opne')
SendNui('rec', { a = 1, b = 2 })
SendNui('counts', { a = 1 })
SendNui('rows', { { id = 1, tags = { 'x' } } })
SendNui('row', { id = 1, tags = {} })
SendNui('mode2', 7)
SendNui('data2', { id = 1 })
";
        write(&root, "app/client/main.lua", text);
        let mut ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/client/main.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/nui-"))
            .map(|l| format!("{} {} | {}", l.code, &text[l.range], l.message))
            .collect();
        assert_eq!(
            found,
            [
                "fivem/nui-message-unhandled 'opne' | The NUI page has no `useNuiEvent('opne')`: nothing handles this message. Did you mean `open`?",
                "fivem/nui-message-type { id = 1 } | The NUI page's `useNuiEvent('open')` reads `OpenData` here, but the table lacks `label`.",
                "fivem/nui-message-type lable | The NUI page's `useNuiEvent('open')` reads `OpenData` here, which has no field `lable`.",
                "fivem/nui-message-type 5 | The NUI page's `useNuiEvent('mode')` reads `Mode` here, but a number is sent.",
                "fivem/nui-callback-uncalled 'uiLoadd' | The NUI page never calls `fetchNui('uiLoadd')`: nothing reaches this callback. Did you mean `uiLoaded`?",
                "fivem/nui-message-unhandled 'nope' | The NUI page has no `useNuiEvent('nope')`: nothing handles this message.",
                "fivem/nui-message-type 7 | The NUI page's `useNuiEvent('mode2')` reads `Mode` here, but a number is sent.",
                "fivem/nui-message-type { id = 1 } | The NUI page's `useNuiEvent('data2')` reads `OpenData` here, but the table lacks `label`.",
            ],
            "{found:#?}"
        );
        // The editor's side: a name sent through the function, a field of the
        // data it sends, and nothing for a string that is no NUI name.
        let at = |needle: &str, after: usize| crate::TextSize::from((text.find(needle).unwrap() + after) as u32);
        let name = ws.nui_at(&path, &p, &n, text, at("'opne'", 2)).unwrap();
        assert_eq!((name.target, name.name.as_str()), (NuiTarget::Action, "opne"));
        assert!(name.items.iter().any(|(l, d)| l == "open" && d == "OpenData") && name.sites.is_empty() && name.hover.is_none(), "{name:?}");
        let open = ws.nui_at(&path, &p, &n, text, at("'open', { id = 1 }", 2)).unwrap();
        assert_eq!(open.sites.len(), 1, "{open:?}");
        let field = ws.nui_at(&path, &p, &n, text, at("{ id = 1 })", 1)).unwrap();
        assert_eq!(field.target, NuiTarget::Field);
        let mut labels: Vec<&str> = field.items.iter().map(|(l, _)| l.as_str()).collect();
        labels.sort();
        assert_eq!(labels, ["icon", "label"], "{field:?}");
        assert!(ws.nui_at(&path, &p, &n, text, at("print('opne')", 8)).is_none());
        // A page source edited: its index is read again.
        let app = root.join("app/web/src/App.tsx");
        write(&root, "app/web/src/App.tsx", "useNuiEvent<OpenData>('open', () => {});\nuseNuiEvent('opne', () => {});\n");
        assert!(ws.update_ts(&app));
        assert!(!ws.update_ts(&app));
        let again = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default());
        assert!(!again.iter().any(|l| l.code == "fivem/nui-message-unhandled" && &text[l.range] == "'opne'"), "{again:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn nui_payload_fields_left_unchecked() {
        // On by default (a hint): each field of a payload the page types
        // whose value the check cannot weigh (a parameter, a plain local, a
        // call of unknown result), inside nested tables too, and a whole
        // `data` of unknown type.
        let root = std::env::temp_dir().join(format!("cfx-nui-unchecked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'web/dist/index.html'\nclient_script 'c.lua'\n");
        write(&root, "app/web/package.json", "{}");
        write(
            &root,
            "app/web/src/types/nui.ts",
            "export interface Row { id: number }\nexport interface NuiMessages {\n  load: { opts: { fast: boolean }; rows: Row[]; name: string; extra: any };\n}\n",
        );
        write(
            &root,
            "app/web/src/nui.ts",
            "import type { NuiMessages } from './types/nui';\nexport function useNuiEvent<K extends keyof NuiMessages>(action: K, handler: (data: NuiMessages[K]) => void) {}\n",
        );
        let text = "local function send(v)\n    local count = 1\n    RegisterCommand('c', function() count = count + 1 end)\n    SendNUIMessage({ action = 'load', data = { opts = { fast = v }, rows = { { id = count } }, name = 'a', extra = v } })\n    SendNUIMessage({ action = 'load', data = v })\n    SendNUIMessage({ action = 'load', data = { opts = { fast = true }, rows = {}, name = tostring(count), extra = 1 } })\nend\nsend(1)\n";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let run = |config: &crate::lint::LintConfig| -> Vec<String> {
            crate::workspace::lint_file(&ws, &path, &p, text, &n, config)
                .into_iter()
                .filter(|l| l.code == "fivem/nui-payload-unchecked")
                .map(|l| format!("{} | {}", &text[l.range], l.message.split(" here").nth(1).unwrap_or_default()))
                .collect()
        };
        let on = run(&crate::lint::LintConfig::default());
        let mut config = crate::lint::LintConfig::default();
        config.severity.insert("fivem/nui-payload-unchecked".into(), None);
        let off = run(&config);
        let _ = std::fs::remove_dir_all(&root);
        assert!(off.is_empty(), "{off:?}");
        assert_eq!(
            on,
            [
                "fast | , but `opts.fast` (`boolean`) is not checked: the value's type is not settled.",
                "id | , but `rows[1].id` (`number`) is not checked: the value is not weighed (a local written again, an operator, a field no doc types).",
                "v | , but the data is not checked: its type is not settled.",
            ],
            "{on:?}"
        );
    }

    #[test]
    fn nui_payload_reads_what_other_files_type() {
        // A global another file of the resource types (`---@type AppConfig`
        // on `config = load()`) is weighed in a payload: a field that fits
        // is neither reported nor left unchecked, one that does not fit is
        // a mismatch.
        let root = std::env::temp_dir().join(format!("cfx-nui-globals-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'web/dist/index.html'\nshared_script 'config.lua'\nclient_script 'c.lua'\n");
        write(&root, "app/web/package.json", "{}");
        write(
            &root,
            "app/web/src/types/nui.ts",
            "export interface NuiMessages {\n  init: { lang: string; limits: { min: number; max: number }; count: number };\n}\n",
        );
        write(
            &root,
            "app/web/src/nui.ts",
            "import type { NuiMessages } from './types/nui';\nexport function useNuiEvent<K extends keyof NuiMessages>(action: K, handler: (data: NuiMessages[K]) => void) {}\n",
        );
        write(
            &root,
            "app/config.lua",
            "---@class AppConfig\n---@field lang string\n---@field limits { min: number, max: number }\n\n---@return table\nlocal function load() return {} end\n\n---@type AppConfig\nconfig = load()\n",
        );
        let text = "SendNUIMessage({ action = 'init', data = { lang = config.lang, limits = config.limits, count = config.lang } })\n";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/nui-"))
            .map(|l| format!("{} {} |{}", l.code, &text[l.range], l.message.split(" here").nth(1).unwrap_or_default()))
            .collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found, ["fivem/nui-message-type count |, but `string` is given where `number` fits."], "{found:?}");
    }

    #[test]
    fn nui_payload_weighs_inferred_values() {
        // A value whose type no doc gives but the code fixes (a comparison,
        // arithmetic, a local only its function writes) is weighed in a
        // payload too, reported only when no member of its type fits. One
        // that may hold more than the file shows (a local another function
        // writes, a field of a global or of a local table) stays unchecked.
        let root = std::env::temp_dir().join(format!("cfx-nui-inferred-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'web/dist/index.html'\nshared_scripts { 'config.lua', 'more.lua' }\nclient_script 'c.lua'\n");
        write(&root, "app/web/package.json", "{}");
        write(
            &root,
            "app/web/src/types/nui.ts",
            "export interface Row { id: number }\nexport interface NuiMessages {\n  init: { ok: boolean; total: number; label: string; count: string; mode: number; state: number; kmh: number; rows: Row[]; name: string; box: { n: number } };\n}\n",
        );
        write(
            &root,
            "app/web/src/nui.ts",
            "import type { NuiMessages } from './types/nui';\nexport function useNuiEvent<K extends keyof NuiMessages>(action: K, handler: (data: NuiMessages[K]) => void) {}\n",
        );
        write(&root, "app/config.lua", "config = {}\nconfig.kmh = 'fast'\n");
        write(&root, "app/more.lua", "config.kmh = 5\n");
        let text = "---@param a? number\nlocal function send(a)\n    local total = 0\n    total = total + 1\n    local name = 'x'\n    local rows = {}\n    rows[#rows + 1] = { id = 1 }\n    SendNUIMessage({ action = 'init', data = { ok = a ~= nil, total = a and total * 2 or 0, label = total, count = a and 'x' or 'y', mode = MODE, state = STATE.n, kmh = config.kmh, rows = rows, name = name, box = { n = 1 } } })\nend\nlocal mode = 'x'\nRegisterCommand('m', function() mode = 5 end)\nlocal st = { n = 'a' }\nRegisterCommand('n', function() st.n = 1 end)\nlocal st2 = { n = 'a' }\nRegisterCommand('o', function() st2.n = 1 end)\nSendNUIMessage({ action = 'init', data = { ok = true, total = 1, label = 'a', count = 'b', mode = mode, state = st.n, kmh = 1, rows = {}, name = 'c', box = st2 } })\nsend(1)\n";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/nui-"))
            .map(|l| format!("{} {}", l.code, &text[l.range]))
            .collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            found,
            [
                "fivem/nui-message-type label",
                "fivem/nui-payload-unchecked mode",
                "fivem/nui-payload-unchecked state",
                "fivem/nui-payload-unchecked kmh",
                "fivem/nui-payload-unchecked rows",
                "fivem/nui-payload-unchecked mode",
                "fivem/nui-payload-unchecked state",
                "fivem/nui-payload-unchecked box",
            ],
            "{found:?}"
        );
    }

    #[test]
    fn nui_payload_nested_tables_weigh_their_fields() {
        // A constructor inside a payload is weighed field by field, plain and
        // strict: one whose field may hold more than the file shows is left
        // unchecked, not weighed whole by what the file shows.
        let root = std::env::temp_dir().join(format!("cfx-nui-nested-inferred-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'web/dist/index.html'\nclient_script 'c.lua'\n");
        write(&root, "app/web/package.json", "{}");
        write(&root, "app/web/src/types/nui.ts", "export interface NuiMessages {\n  init: { box: { n: number }; pair: { n: number } };\n}\n");
        write(
            &root,
            "app/web/src/nui.ts",
            "import type { NuiMessages } from './types/nui';\nexport function useNuiEvent<K extends keyof NuiMessages>(action: K, handler: (data: NuiMessages[K]) => void) {}\n",
        );
        let text = "local mode = 'x'\nRegisterCommand('m', function() mode = 5 end)\nlocal st = { n = 'a' }\nRegisterCommand('n', function() st.n = 1 end)\nSendNUIMessage({ action = 'init', data = { box = { n = mode }, pair = { n = st.n } } })\n";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let mut strict = crate::lint::LintConfig::default();
        strict.make_strict(false);
        for config in [crate::lint::LintConfig::default(), strict] {
            let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &config)
                .into_iter()
                .filter(|l| l.code.starts_with("fivem/nui-"))
                .map(|l| format!("{} {}", l.code, &text[l.range]))
                .collect();
            assert_eq!(found, ["fivem/nui-payload-unchecked n", "fivem/nui-payload-unchecked n"], "{found:?}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_typed_global_keeps_the_fields_other_files_write() {
        // A global a `---@type` shape declares, with a field another file of
        // the resource writes: reading that field is no `undefined-field`,
        // plain or strict.
        let root = std::env::temp_dir().join(format!("cfx-shape-global-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'config.lua', 'extra.lua' }\nclient_script 'c.lua'\n");
        write(&root, "app/config.lua", "---@type { a: number }\nCfg = { a = 1 }\n");
        write(&root, "app/extra.lua", "Cfg.b = 2\n");
        let text = "print(Cfg.a, Cfg.b)\n";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let mut strict = crate::lint::LintConfig::default();
        strict.make_strict(false);
        for config in [crate::lint::LintConfig::default(), strict] {
            let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &config)
                .into_iter()
                .filter(|l| l.code == "undefined-field")
                .map(|l| text[l.range].to_string())
                .collect();
            assert_eq!(found, Vec::<String>::new());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn file_overlay_follows_the_text() {
        // The editor file's summary is kept for the next request on the same
        // text and worked out again when the text changes.
        let ws = Workspace::default();
        let path = std::path::Path::new("app/a.lua");
        let (a, b) = ("Foo = {}\nfunction Foo.a() end\n", "Foo = {}\nfunction Foo.b() end\n");
        let (pa, pb) = (crate::parse(a), crate::parse(b));
        let (na, nb) = (crate::names(&pa, a), crate::names(&pb, b));
        let first = ws.file_overlay(path, &pa, a, &na);
        assert!(std::sync::Arc::ptr_eq(&first, &ws.file_overlay(path, &pa, a, &na)));
        let other = ws.file_overlay(path, &pb, b, &nb);
        assert_eq!(*other, crate::api::file_api_full(&pb, b, &nb));
        assert_ne!(*first, *other);
    }

    #[test]
    fn nui_payload_weighs_declared_globals() {
        // A global a `---@type` declares, in its own file or another, is
        // weighed in a payload like a typed local: `t[k]` of a typed map too.
        let root = std::env::temp_dir().join(format!("cfx-nui-declared-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'web/dist/index.html'\nshared_script 'config.lua'\nclient_script 'c.lua'\n");
        write(&root, "app/web/package.json", "{}");
        write(&root, "app/web/src/types/nui.ts", "export interface NuiMessages {\n  init: { vol: string; lvl: number };\n  more: { name: string; plain: number };\n}\n");
        write(
            &root,
            "app/web/src/nui.ts",
            "import type { NuiMessages } from './types/nui';\nexport function useNuiEvent<K extends keyof NuiMessages>(action: K, handler: (data: NuiMessages[K]) => void) {}\n",
        );
        write(&root, "app/config.lua", "---@type table<string, number>\nVolume = {}\n---@type integer\nLabel = 1\nPlain = {}\n");
        let text = "---@type table<string, number>\nLevels = {}\nRegisterCommand('a', function(_, args) Levels[args[1]] = 1 end)\n---@param k string\nlocal function send(k)\n    SendNUIMessage({ action = 'init', data = { vol = Volume[k], lvl = Levels[k] } })\n    SendNUIMessage({ action = 'more', data = { name = Label, plain = Plain[k] } })\nend\nsend('a')\n";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/nui-"))
            .map(|l| format!("{} {}", l.code, &text[l.range]))
            .collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found, ["fivem/nui-message-type vol", "fivem/nui-message-type name", "fivem/nui-payload-unchecked plain"], "{found:?}");
    }

    #[test]
    fn native_bridge_follows_the_manifests_that_load_a_file() {
        // `use_experimental_fxv2_oal` counts in `fxmanifest.lua` whatever its
        // value (FiveM counts the entries), never in `__resource.lua`; a file
        // two resources load takes both bridges.
        let root = std::env::temp_dir().join(format!("cfx-oal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let text = "local _, hit = GetShapeTestResult(1)\nif hit == true then print(1) end\nif hit == 1 then print(2) end\n";
        write(&root, "typed/fxmanifest.lua", "use_experimental_fxv2_oal 'yes'\nclient_script 'c.lua'\n");
        write(&root, "typed/c.lua", text);
        write(&root, "any/fxmanifest.lua", "use_experimental_fxv2_oal 'no'\nclient_script 'c.lua'\n");
        write(&root, "any/c.lua", text);
        write(&root, "old/__resource.lua", "use_experimental_fxv2_oal 'yes'\nclient_script 'c.lua'\n");
        write(&root, "old/c.lua", text);
        write(&root, "lib/fxmanifest.lua", "client_script 'c.lua'\n");
        write(&root, "lib/c.lua", text);
        write(&root, "user/fxmanifest.lua", "use_experimental_fxv2_oal 'yes'\nclient_script '@lib/c.lua'\n");
        // A module others load (`files {}`, ox_lib's `imports/`): either.
        write(&root, "module/fxmanifest.lua", "use_experimental_fxv2_oal 'yes'\nfiles { 'c.lua' }\n");
        write(&root, "module/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found = |res: &str| -> Vec<String> {
            crate::workspace::lint_file(&ws, &root.join(res).join("c.lua"), &p, text, &n, &crate::lint::LintConfig::default())
                .into_iter()
                .filter(|l| l.code == "type/no-overlap")
                .map(|l| text[l.range].to_string())
                .collect()
        };
        let got = [found("typed"), found("any"), found("old"), found("lib"), found("module")];
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(got[0], ["hit == 1"]);
        assert_eq!(got[1], ["hit == 1"]);
        assert_eq!(got[2], ["hit == true"]);
        assert!(got[3].is_empty(), "{:?}", got[3]);
        assert!(got[4].is_empty(), "{:?}", got[4]);
    }

    #[test]
    fn nui_payload_weighs_a_native_by_the_bridge() {
        let root = std::env::temp_dir().join(format!("cfx-oal-nui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let text = "SendNUIMessage({ action = 'init', data = { male = IsPedMale(1) } })\n";
        for (res, oal) in [("typed", "use_experimental_fxv2_oal 'yes'\n"), ("old", "")] {
            write(&root, &format!("{res}/fxmanifest.lua"), &format!("{oal}ui_page 'web/dist/index.html'\nclient_script 'c.lua'\n"));
            write(&root, &format!("{res}/web/package.json"), "{}");
            write(&root, &format!("{res}/web/src/types/nui.ts"), "export interface NuiMessages {\n  init: { male: boolean };\n}\n");
            write(
                &root,
                &format!("{res}/web/src/nui.ts"),
                "import type { NuiMessages } from './types/nui';\nexport function useNuiEvent<K extends keyof NuiMessages>(action: K, handler: (data: NuiMessages[K]) => void) {}\n",
            );
            write(&root, &format!("{res}/c.lua"), text);
        }
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found = |res: &str| -> Vec<String> {
            crate::workspace::lint_file(&ws, &root.join(res).join("c.lua"), &p, text, &n, &crate::lint::LintConfig::default())
                .into_iter()
                .filter(|l| l.code.starts_with("fivem/nui-"))
                .map(|l| format!("{} {}", l.code, &text[l.range]))
                .collect()
        };
        let got = [found("typed"), found("old")];
        let _ = std::fs::remove_dir_all(&root);
        assert!(got[0].is_empty(), "{:?}", got[0]);
        assert!(!got[1].is_empty());
    }

    #[test]
    fn editor_features_follow_the_bridge() {
        // Hover, signature help and inlay hints show what the checks see.
        let root = std::env::temp_dir().join(format!("cfx-oal-editor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let text = "local male = IsPedMale(1)\nprint(male)\n";
        write(&root, "typed/fxmanifest.lua", "use_experimental_fxv2_oal 'yes'\nclient_script 'c.lua'\n");
        write(&root, "typed/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("typed/c.lua");
        let info = ws.info(&path);
        let cx = crate::FileCtx { game: info.game, side: info.side, bridge: info.bridge, ws: Some((&ws, path.as_path())) };
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let at = |s: &str| crate::TextSize::from(text.find(s).unwrap() as u32 + 1);
        let local = crate::hover(&p, &n, text, at("male)"), cx).map(|h| h.markdown).unwrap_or_default();
        let native = crate::hover(&p, &n, text, at("IsPedMale"), cx).map(|h| h.markdown).unwrap_or_default();
        let sig = crate::signature_help(&p, &n, text, at("1)"), cx).map(|s| s.signatures.iter().map(|s| s.doc.clone()).collect::<Vec<_>>().join("|")).unwrap_or_default();
        let hints: Vec<String> = crate::inlay_hints(&p, &n, text, crate::TextRange::up_to(crate::TextSize::of(text)), cx).into_iter().map(|h| h.label).collect();
        let _ = std::fs::remove_dir_all(&root);
        assert!(local.contains("boolean") && !local.contains("integer"), "{local}");
        assert!(native.contains("-> boolean") && native.contains("returns `boolean`") && !native.contains("false | integer"), "{native}");
        assert!(sig.contains("returns `boolean`"), "{sig}");
        assert!(hints.iter().any(|h| h.contains("boolean")) && !hints.iter().any(|h| h.contains("integer")), "{hints:?}");
    }

    #[test]
    fn a_new_file_takes_its_resources_bridge() {
        // A file the editor opens before any scan saw it (`track`: `ensure`,
        // then `update`) is the resource's at once.
        let root = std::env::temp_dir().join(format!("cfx-oal-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "typed/fxmanifest.lua", "use_experimental_fxv2_oal 'yes'\nclient_script 'client/*.lua'\n");
        write(&root, "typed/client/a.lua", "print(1)\n");
        let mut ws = Workspace::scan(std::slice::from_ref(&root));
        let text = "local _, hit = GetShapeTestResult(1)\nif hit == true then print(1) end\nif hit == 1 then print(2) end\n";
        let path = root.join("typed/client/new.lua");
        ws.ensure(&path);
        ws.update(&path, text);
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "type/no-overlap")
            .map(|l| text[l.range].to_string())
            .collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found, ["hit == 1"]);
    }

    #[test]
    fn a_global_set_from_a_native_follows_the_writing_files_bridge() {
        let root = std::env::temp_dir().join(format!("cfx-oal-global-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "typed/fxmanifest.lua", "use_experimental_fxv2_oal 'yes'\nclient_scripts { 'a.lua', 'b.lua' }\n");
        write(&root, "typed/a.lua", "Male = IsPedMale(1)\n");
        let text = "CreateThread(function()\n    if Male == true then print(1) end\n    if Male == 1 then print(2) end\nend)\n";
        write(&root, "typed/b.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &root.join("typed/b.lua"), &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "type/no-overlap")
            .map(|l| text[l.range].to_string())
            .collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found, ["Male == 1"]);
    }

    #[test]
    fn nui_payload_weighs_fields_a_library_types() {
        // A global's field a library plugin types (ox_lib's `cache.serverId`)
        // is weighed like a documented one; its `false` is the literal
        // (`cache.seat` is a number or `false`, never a string).
        let root = std::env::temp_dir().join(format!("cfx-nui-libfield-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'web/dist/index.html'\nshared_script '@ox_lib/init.lua'\nclient_script 'c.lua'\n");
        write(&root, "app/web/package.json", "{}");
        write(&root, "app/web/src/types/nui.ts", "export interface NuiMessages {\n  init: { id: boolean; veh: number | false };\n  seat: { n: string };\n  inside: { veh: number };\n}\n");
        write(
            &root,
            "app/web/src/nui.ts",
            "import type { NuiMessages } from './types/nui';\nexport function useNuiEvent<K extends keyof NuiMessages>(action: K, handler: (data: NuiMessages[K]) => void) {}\n",
        );
        let text = "SendNUIMessage({ action = 'init', data = { id = cache.serverId, veh = cache.vehicle } })\nSendNUIMessage({ action = 'seat', data = { n = cache.seat } })\nRegisterCommand('a', function()\n    if not cache.vehicle then return end\n    SendNUIMessage({ action = 'inside', data = { veh = cache.vehicle } })\nend)\n";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/nui-"))
            .map(|l| format!("{} {}", l.code, &text[l.range]))
            .collect();
        let first = found;
        // A table of the script's own under the same name, its field set by
        // the script: the script's value, not the library's type.
        write(&root, "own/fxmanifest.lua", "ui_page 'web/dist/index.html'\nclient_script 'c.lua'\n");
        write(&root, "own/web/package.json", "{}");
        write(&root, "own/web/src/types/nui.ts", "export interface NuiMessages {\n  init: { veh: number };\n}\n");
        write(
            &root,
            "own/web/src/nui.ts",
            "import type { NuiMessages } from './types/nui';\nexport function useNuiEvent<K extends keyof NuiMessages>(action: K, handler: (data: NuiMessages[K]) => void) {}\n",
        );
        let text = "cache = {}\ncache.vehicle = false\nSendNUIMessage({ action = 'init', data = { veh = cache.vehicle } })\n";
        write(&root, "own/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("own/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/nui-"))
            .map(|l| format!("{} {}", l.code, &text[l.range]))
            .collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(first, ["fivem/nui-message-type id", "fivem/nui-message-type n"], "{first:?}");
        assert_eq!(found, ["fivem/nui-payload-unchecked veh"], "{found:?}");
    }

    #[test]
    fn nui_payload_weighs_written_upvalues_by_their_declared_type() {
        // A `---@type` local another function writes holds its declared type
        // wherever it is read: weighed by it, unless the read narrows it.
        let root = std::env::temp_dir().join(format!("cfx-nui-upvalue-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'web/dist/index.html'\nclient_script 'c.lua'\n");
        write(&root, "app/web/package.json", "{}");
        write(&root, "app/web/src/types/nui.ts", "export interface NuiMessages {\n  init: { n: boolean };\n  more: { m: number };\n  str: { s: string };\n}\n");
        write(
            &root,
            "app/web/src/nui.ts",
            "import type { NuiMessages } from './types/nui';\nexport function useNuiEvent<K extends keyof NuiMessages>(action: K, handler: (data: NuiMessages[K]) => void) {}\n",
        );
        // Written before the read in the read's own function: the flow there is
        // followed (`kind`), as for a global. A write only on a branch does
        // not settle it: the rest of the type comes from outside (`v`).
        let text = "---@type integer\nlocal total = 0\n---@type integer?\nlocal last = nil\n---@type integer?\nlocal kind = nil\nRegisterCommand('a', function() total = 5 last = 1 end)\nRegisterCommand('b', function()\n    SendNUIMessage({ action = 'init', data = { n = total } })\n    if last then SendNUIMessage({ action = 'more', data = { m = last } }) end\n    kind = 2\n    SendNUIMessage({ action = 'more', data = { m = kind } })\nend)\n---@type integer|string\nlocal v = nil\nv = 0\nAddEventHandler('x', function(s) v = s end)\nRegisterCommand('c', function()\n    if GetGameTimer() > 0 then v = 1 end\n    SendNUIMessage({ action = 'str', data = { s = v } })\nend)\n";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/nui-"))
            .map(|l| format!("{} {}", l.code, &text[l.range]))
            .collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found, ["fivem/nui-message-type n", "fivem/nui-payload-unchecked m", "fivem/nui-payload-unchecked s"], "{found:?}");
    }

    #[test]
    fn nui_payload_weighs_fields_of_a_call_result() {
        // `f().x`, and `d.x` of a local set to a call and never written:
        // the field of what the callee returns, weighed as the call is (one
        // mismatch is told per message: `z`). A function of the file with no
        // `---@return` gives no doc: its fields stay unchecked (`state`).
        let root = std::env::temp_dir().join(format!("cfx-nui-callfield-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'web/dist/index.html'\nclient_scripts { 'e.lua', 'c.lua' }\n");
        write(&root, "app/web/package.json", "{}");
        write(&root, "app/web/src/types/nui.ts", "export interface NuiMessages {\n  open: { x: number; y: number; z: string; w: string };\n  state: { v: string; u: string };\n}\n");
        write(
            &root,
            "app/web/src/nui.ts",
            "import type { NuiMessages } from './types/nui';\nexport function useNuiEvent<K extends keyof NuiMessages>(action: K, handler: (data: NuiMessages[K]) => void) {}\n",
        );
        write(&root, "app/e.lua", "Editable = {}\n\n---@return { a: number, b: number }\nfunction Editable.get()\n    return { a = 1, b = 2 }\nend\n");
        let text = "local function state()\n    return { a = 0 }\nend\n\nRegisterCommand('a', function()\n    local d = Editable.get()\n    local m = Editable.get()\n    m.a = GetGameTimer()\n    SendNUIMessage({ action = 'open', data = { x = d.a, y = d.b, z = Editable.get().a, w = m.a } })\n    local s = state()\n    SendNUIMessage({ action = 'state', data = { v = state().a, u = s.a } })\nend)\n";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/nui-"))
            .map(|l| format!("{} {}", l.code, &text[l.range]))
            .collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            found,
            ["fivem/nui-message-type z", "fivem/nui-payload-unchecked w", "fivem/nui-payload-unchecked v", "fivem/nui-payload-unchecked u"],
            "{found:?}"
        );
    }

    #[test]
    fn nui_payload_weighs_typed_fields_of_a_table_global() {
        // A field a `---@type` declares on a global whose own type another
        // file gives (`config = {}`, `config = exports.lib:getConfig()`), and
        // the field of a local set to it that no code assigns again (`b.time`).
        let root = std::env::temp_dir().join(format!("cfx-nui-cfgfield-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'web/dist/index.html'\nshared_scripts { 'config.lua', 'data.lua' }\nclient_script 'c.lua'\n");
        write(&root, "app/web/package.json", "{}");
        write(&root, "app/web/src/types/nui.ts", "export interface NuiMessages {\n  open: { list: Record<string, number>; plain: boolean };\n  bar: { t: string; u: string };\n}\n");
        write(
            &root,
            "app/web/src/nui.ts",
            "import type { NuiMessages } from './types/nui';\nexport function useNuiEvent<K extends keyof NuiMessages>(action: K, handler: (data: NuiMessages[K]) => void) {}\n",
        );
        write(&root, "app/config.lua", "config = {}\nconfig.debug = false\n");
        write(&root, "app/data.lua", "---@type table<string, boolean>\nconfig.blacklist = {}\nconfig.other = {}\n---@type { time: number, name: string }\nconfig.bar = { time = 1, name = 'a' }\n");
        let text = "RegisterCommand('a', function()\n    SendNUIMessage({ action = 'open', data = { list = config.blacklist, plain = config.other } })\n    local b = config.bar\n    local w = config.bar\n    w.name = GetPlayerName(-1)\n    SendNUIMessage({ action = 'bar', data = { t = b.time, u = w.name } })\nend)\n";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/nui-"))
            .map(|l| format!("{} {}", l.code, &text[l.range]))
            .collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found, ["fivem/nui-message-type list", "fivem/nui-payload-unchecked plain", "fivem/nui-message-type t", "fivem/nui-payload-unchecked u"], "{found:?}");
    }

    #[test]
    fn nui_payload_checked_inside_nested_tables() {
        // A payload's tables inside tables are held to the page's type too:
        // a field of the wrong type, a required one left out, one the type
        // does not have, and each entry of a list.
        let root = std::env::temp_dir().join(format!("cfx-nui-nested-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'web/dist/index.html'\nclient_script 'c.lua'\n");
        write(&root, "app/web/package.json", "{}");
        write(
            &root,
            "app/web/src/types/nui.ts",
            "export interface Opts { fast: boolean; size: { w: number; h: number } }\nexport interface Row { id: number; tag?: string }\nexport interface NuiMessages {\n  load: { opts: Opts; rows: Row[] };\n}\n",
        );
        write(
            &root,
            "app/web/src/nui.ts",
            "import type { NuiMessages } from './types/nui';\nexport function useNuiEvent<K extends keyof NuiMessages>(action: K, handler: (data: NuiMessages[K]) => void) {}\n",
        );
        let text = "SendNUIMessage({ action = 'load', data = { opts = { fast = 'yes', size = { w = 1, h = 2 } }, rows = {} } })\nSendNUIMessage({ action = 'load', data = { opts = { fast = true, size = { w = 1 } }, rows = {} } })\nSendNUIMessage({ action = 'load', data = { opts = { fast = true, size = { w = 1, h = 2 }, fsat = 1 }, rows = {} } })\nSendNUIMessage({ action = 'load', data = { opts = { fast = true, size = { w = 1, h = 2 } }, rows = { { id = 1 }, { id = 'x' } } } })\nSendNUIMessage({ action = 'load', data = { opts = { fast = true, size = { w = 1, h = 2 } }, rows = { { id = 1, tag = 'a' } } } })\nlocal payload = { opts = { fast = true, size = { w = 1, h = 'tall' } }, rows = {} }\nSendNUIMessage({ action = 'load', data = payload })\nSendNUIMessage({ action = 'load', data = { opts = {} --[[@as any]], rows = {} } })\n";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/nui-"))
            .map(|l| format!("{} | {}", &text[l.range], l.message.split(" here").nth(1).unwrap_or_default()))
            .collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            found,
            [
                "fast | , but `string` is given where `boolean` fits.",
                "{ w = 1 } | , but the table lacks `h`.",
                "fsat | , which has no field `fsat`.",
                "id | , but `string` is given where `number` fits.",
                "payload | , but the table's `opts.size.h` is `string` where `number` fits.",
            ]
        );
    }

    #[test]
    fn nui_page_contract_types_both_sides() {
        // The page declares `NuiCallbacks` and `NuiMessages` and calls them
        // through hooks of its own: the contract types the callbacks and lists
        // the messages.
        let root = std::env::temp_dir().join(format!("cfx-nui-contract-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'web/dist/index.html'\nclient_script 'c.lua'\n");
        write(&root, "app/web/package.json", "{}");
        write(
            &root,
            "app/web/src/types/nui.ts",
            "export type Ack = 'ok';\nexport interface NuiMessages {\n  open: { id: number; label: string };\n  close: void;\n}\nexport interface NuiCallbacks {\n  buy: { data: { count: number }; reply: boolean };\n  quit: { data: void; reply: Ack };\n}\n",
        );
        write(
            &root,
            "app/web/src/lib/nui.ts",
            "import type { NuiCallbacks, NuiMessages } from '../types/nui';\nexport async function fetchNui<K extends keyof NuiCallbacks>(name: K, data?: NuiCallbacks[K]['data']): Promise<NuiCallbacks[K]['reply']> {\n  return (await fetch(`https://x/${name}`, { method: 'POST', body: JSON.stringify(data) })).json();\n}\n",
        );
        let text = "SendNUIMessage({ action = 'opne' })\nSendNUIMessage({ action = 'close' })\nlocal function five() return 5 end\nSendNUIMessage({ action = 'open', data = five() })\nSendNUIMessage({ action = 'open', data = { id = 'x', label = 'a' } })\nSendNUIMessage({ action = 'open', data = { id = 1, label = 'a' } })\nlocal payload = { id = 1 }\nSendNUIMessage({ action = 'open', data = payload })\n---@type { id: number, label: string }\nlocal typed = { id = 1, label = 'a' }\nSendNUIMessage({ action = 'open', data = typed })\nlocal filled = { id = 1 }\nfilled.label = 'a'\nSendNUIMessage({ action = 'open', data = filled })\nRegisterNUICallback('buy', function(data, cb)\n    ---@type string\n    local c = data.count\n    print(c)\n    cb('no')\n    cb(true)\nend)\nRegisterNUICallback('quit', function(_, cb)\n    cb('ok')\nend)\n";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "param-type-mismatch") || l.code.starts_with("fivem/nui-"))
            .map(|l| format!("{} {}", l.code, &text[l.range]))
            .collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found, ["fivem/nui-message-unhandled 'opne'", "fivem/nui-message-type five()", "fivem/nui-message-type id", "fivem/nui-message-type payload", "assign-type-mismatch c", "fivem/nui-callback-reply 'no'"]);
    }

    #[test]
    fn nui_page_kept_outside_its_resource() {
        // The page project lives elsewhere and builds into the resource's
        // `ui_page` folder: its build config names that folder.
        let root = std::env::temp_dir().join(format!("cfx-nui-outside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "res/app/fxmanifest.lua", "ui_page 'ui/build/index.html'\nclient_script 'c.lua'\n");
        write(&root, "src/app-ui/package.json", "{}");
        // An apostrophe in a comment does not pair with the quotes after it.
        write(&root, "src/app-ui/vite.config.ts", "// the script's own code goes to index.js\nexport default { build: { outDir: \"../../res/app/ui/build\" } };\n");
        write(&root, "src/app-ui/src/App.tsx", "import { fetchNui } from 'fivem-nui-react';\nfetchNui<boolean, { count: number }>('buy', data);\n");
        let text = "RegisterNUICallback('buy', function(data, cb)\n    ---@type string\n    local c1 = data.count\n    print(c1)\nend)\n";
        write(&root, "res/app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("res/app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "assign-type-mismatch")
            .map(|l| text[l.range].to_string())
            .collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found, ["c1"]);
    }

    #[test]
    fn nui_callback_parameters_take_the_page_types() {
        // `RegisterNUICallback('x', function(data, cb))`: `data` is what the
        // page's requests for `x` send, `cb` takes the reply they wait for,
        // and the page's own rule is the only finding on a misspelt field.
        let root = std::env::temp_dir().join(format!("cfx-nui-cbtypes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'web/dist/index.html'\nclient_script 'c.lua'\n");
        write(&root, "app/web/package.json", "{}");
        write(
            &root,
            "app/web/src/App.tsx",
            "import { fetchNui } from 'fivem-nui-react';\ninterface Buy { item: string; count: number }\nconst ok = await fetchNui<boolean, Buy>('buy', data);\nfetchNui('move', { a: 1 });\n",
        );
        let text = "RegisterNUICallback('buy', function(data, cb)
    ---@type string
    local c1 = data.count
    ---@type number
    local c2 = data.count
    print(c1, c2, data.cuont)
end)
RegisterNUICallback('move', function(data, cb)
    ---@type string
    local m1 = data.a
    print(m1)
end)
";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| matches!(l.code, "assign-type-mismatch" | "undefined-field" | "fivem/nui-callback-field"))
            .map(|l| format!("{} {}", l.code, &text[l.range]))
            .collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found, ["assign-type-mismatch c1", "fivem/nui-callback-field cuont", "assign-type-mismatch m1"]);
    }

    #[test]
    fn nui_callback_data_and_reply() {
        let root = std::env::temp_dir().join(format!("cfx-nui-cb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'web/dist/index.html'\nclient_script 'c.lua'\n");
        write(&root, "app/web/package.json", "{}");
        write(
            &root,
            "app/web/src/App.tsx",
            "import { fetchNui, useNuiEvent } from 'fivem-nui-react';\ninterface Buy { item: string; count: number }\nuseNuiEvent('open', () => {});\nconst ok = await fetchNui<boolean, Buy>('buy', data);\nfetchNui('ready');\nfetchNui<{ ok: boolean }>('sell', { id: 1, amount: 2 }).then((r) => r);\nfetchNui<boolean>('quiet', {});\nfetchNui('move', { a: 1 });\nfetchNui('move', { b: 'x' });\nfetchNui('raw', payload);\nfetchNui('again');\nfetchNui<any>('loose', { k: 1 });\n",
        );
        let text = "RegisterNUICallback('buy', function(data, cb)
    print(data.item, data.cuont)
    cb('yes')
end)
RegisterNUICallback('ready', function(data, cb)
    print(data.x)
    cb('ok')
end)
RegisterNUICallback('sell', function(data, cb)
    data.extra = 1
    print(data.id, data.amount, data.extra)
    cb({ ok = true })
    cb({ okk = true })
end)
RegisterNUICallback('move', function(data, cb)
    print(data.a, data.b, data.c)
end)
RegisterNUICallback('raw', function(data, cb)
    print(data.anything)
end)
RegisterNUICallback('again', function(data, cb)
    data = data or {}
    print(data.zzz)
end)
RegisterNUICallback('loose', function(data, cb)
    print(data.k)
    cb(5)
end)
RegisterNUICallback('quiet', function(_, cb)
    cb('not read')
end)
";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            // `cb` is typed by the page too: the engine leaves its calls to
            // this rule (no `param-type-mismatch` beside it).
            .filter(|l| l.code.starts_with("fivem/nui-callback-") || l.code == "param-type-mismatch")
            .map(|l| format!("{} {} | {}", l.code, &text[l.range], l.message))
            .collect();
        assert_eq!(
            found,
            [
                "fivem/nui-callback-field cuont | The NUI page's `fetchNui('buy')` sends `count`, `item`: no `cuont` here. Did you mean `count`?",
                "fivem/nui-callback-reply 'yes' | The NUI page's `fetchNui<boolean>('buy')` waits for `boolean` here, but a string is sent.",
                "fivem/nui-callback-field x | The NUI page's `fetchNui('ready')` sends no data: no `x` here.",
                "fivem/nui-callback-reply { okk = true } | The NUI page's `fetchNui<{ ok: boolean }>('sell')` waits for `{ ok: boolean }` here, but the table lacks `ok`.",
                "fivem/nui-callback-field c | The NUI page's `fetchNui('move')` sends `a`, `b`: no `c` here.",
            ],
            "{found:#?}"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn nui_contract_edges() {
        let root = std::env::temp_dir().join(format!("cfx-nui-edges-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for app in ["app", "open"] {
            write(&root, &format!("{app}/fxmanifest.lua"), "ui_page 'web/dist/index.html'\nclient_script 'c.lua'\n");
            write(&root, &format!("{app}/web/package.json"), "{}");
            write(&root, &format!("{app}/web/src/App.tsx"), "import { fetchNui, useNuiEvent } from 'fivem-nui-react';\nuseNuiEvent('open', () => {});\nfetchNui('toggle', { enabled: 0 < count, parts: 'a,b'.split(','), n: 3 });\n");
        }
        // `void` asks nothing; a quoted name is read whole.
        write(&root, "app/web/src/types.ts", "export interface NuiCallbacks {\n  close: { data: void; reply: void };\n  load: { data: { id: number }; reply: { ok: boolean; items: string[] } };\n}\nexport interface NuiMessages {\n  'hud:update': { hp: number };\n  open: { id: number };\n  quiet: void;\n}\n");
        // An index signature lets other messages through (a page with hooks
        // of its own: the contract alone lists the messages).
        write(&root, "open/web/src/App.tsx", "import type { NuiMessages } from './types';\nexport function onMsg<K extends keyof NuiMessages>(name: K, fn: (d: NuiMessages[K]) => void) {\n  window.addEventListener('message', (e) => { if (e.data.action === name) fn(e.data.data); });\n}\n");
        write(&root, "open/web/src/types.ts", "export interface NuiMessages {\n  open: { id: number };\n  [action: string]: unknown;\n}\n");
        let text = "RegisterNUICallback('close', function(_, cb)
    cb('ok')
end)
RegisterNUICallback('load', function(data, cb)
    print(data.id)
    cb({ ok = 'x', items = {} })
    ---@diagnostic disable-next-line: fivem/nui-callback-reply
    cb(false)
    cb(1)
end)
RegisterNUICallback('toggle', function(data, cb)
    if data.enabled == true then print(data.parts[1]) end
    print(data.n + 1)
end)
SendNUIMessage({ action = 'hud:update', data = { hp = 1 } })
SendNUIMessage({ action = 'quiet', data = {} })
";
        write(&root, "app/c.lua", text);
        let other = "SendNUIMessage({ action = 'anything', data = 1 })\n";
        write(&root, "open/c.lua", other);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found = |app: &str, text: &str| -> Vec<String> {
            let path = root.join(app).join("c.lua");
            let p = crate::parse(text);
            let n = crate::names(&p, text);
            crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
                .into_iter()
                .filter(|l| l.severity <= crate::lint::Severity::Warning)
                .map(|l| format!("{} {}", l.code, &text[l.range]))
                .collect()
        };
        // One report a use, by the rule that names the request.
        assert_eq!(found("app", text), ["fivem/nui-callback-reply ok", "fivem/nui-callback-reply 1"]);
        assert!(found("open", other).is_empty(), "{:?}", found("open", other));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn nui_page_sharing_the_resources_package_json() {
        // One `package.json` at the resource's root: the page's project is the
        // whole resource, and an edited client source still refreshes the
        // resource's TypeScript exports.
        let root = std::env::temp_dir().join(format!("cfx-nui-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "core/fxmanifest.lua", "ui_page 'web/dist/index.html'\nclient_script 'dist/client.js'\n");
        write(&root, "core/package.json", "{}");
        write(&root, "core/client/main.ts", "exports('Foo', () => 1);\n");
        write(&root, "core/web/src/App.tsx", "useNuiEvent('open', () => {});\n");
        write(&root, "app/fxmanifest.lua", "client_script 'c.lua'\n");
        write(&root, "app/c.lua", "");
        let mut ws = Workspace::scan(std::slice::from_ref(&root));
        let names = |ws: &Workspace| ws.exports_of(&root.join("app/c.lua"), "core").unwrap().items.into_iter().map(|i| i.name).collect::<Vec<_>>();
        assert_eq!(names(&ws), ["Foo"]);
        let client = root.join("core/client/main.ts");
        std::fs::write(&client, "exports('Bar', () => 1);\n").unwrap();
        assert!(ws.update_ts(&client));
        assert_eq!(names(&ws), ["Bar"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn nui_page_library_from_a_json_plugin() {
        let root = std::env::temp_dir().join(format!("cfx-nui-plugin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'web/dist/index.html'\nclient_script 'c.lua'\n");
        write(&root, "app/web/package.json", "{}");
        write(
            &root,
            "app/web/src/App.tsx",
            "import { onNui, callNui } from 'my-nui';\ninterface Open { id: number }\nonNui<Open>('open', () => {});\ncallNui('ready');\n",
        );
        let text = "SendNUIMessage({ type = 'opne', payload = { id = 1 } })
SendNUIMessage({ type = 'open', payload = {} })
SendNUIMessage({ action = 'opne' })
RegisterNUICallback('raedy', function(_, cb) cb('ok') end)
";
        write(&root, "app/c.lua", text);
        let mut ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found = |ws: &Workspace| -> Vec<String> {
            crate::workspace::lint_file(ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
                .into_iter()
                .filter(|l| l.code.starts_with("fivem/nui-"))
                .map(|l| format!("L{} {} {}", text[..usize::from(l.range.start())].matches('\n').count() + 1, &text[l.range], l.message))
                .collect()
        };
        // The built-in library is not this page's: nothing is checked.
        assert!(found(&ws).is_empty(), "{:?}", found(&ws));
        // A plugin naming the page's library and keys: the page is read again.
        let plugin = r#"{ "format": 1, "nuiPages": [ { "listen": "onNui", "request": "callNui", "action": "type", "data": "payload", "package": "my-nui" } ] }"#;
        assert!(ws.set_plugins(&[("my-nui.json".into(), plugin.into())]).is_empty());
        let got = found(&ws);
        assert_eq!(got.len(), 3, "{got:?}");
        assert!(got[0].starts_with("L1 'opne' The NUI page has no `onNui('opne')`") && got[0].ends_with("Did you mean `open`?"), "{got:?}");
        assert!(got[1].starts_with("L2 {} The NUI page's `onNui('open')` reads `Open` here, but the table lacks `id`."), "{got:?}");
        assert!(got[2].starts_with("L4 'raedy' The NUI page never calls `callNui('raedy')`"), "{got:?}");
        // Keys left out are `action` and `data`.
        let plugin = r#"{ "format": 1, "nuiPages": [ { "listen": "onNui", "request": "callNui" } ] }"#;
        assert!(ws.set_plugins(&[("my-nui.json".into(), plugin.into())]).is_empty());
        let got = found(&ws);
        // Only the `action` line is an action now; the callback is still uncalled.
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got[0].starts_with("L3 'opne' The NUI page has no `onNui('opne')`") && got[1].starts_with("L4 'raedy'"), "{got:?}");
        // Another package's `onNui`: the page's listeners are not this library's.
        let plugin = r#"{ "format": 1, "nuiPages": [ { "listen": "onNui", "request": "callNui", "package": "other" } ] }"#;
        assert!(ws.set_plugins(&[("my-nui.json".into(), plugin.into())]).is_empty());
        assert!(found(&ws).iter().all(|g| g.starts_with("L4 'raedy'")), "{:?}", found(&ws));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A JavaScript page with the built-in `fivem-nui-react-lib`: the name is
    /// the listener's second string (`useNuiEvent('app', 'x', ...)`), the
    /// message's key `method`, the requests `send` from `useNuiRequest()` and
    /// `useNuiCallback('app', 'x', ...)` (what it sends is not read). A
    /// page that does not import the library is not its own (`send` is no
    /// request there).
    #[test]
    fn nui_page_of_the_react_lib_in_javascript() {
        let root = std::env::temp_dir().join(format!("cfx-nui-lib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'ui/build/index.html'\nclient_script 'c.lua'\n");
        write(&root, "app/ui/package.json", r#"{ "dependencies": { "fivem-nui-react-lib": "^2.3.13" } }"#);
        write(
            &root,
            "app/ui/src/App.jsx",
            "import { useNuiEvent, useNuiRequest, useNuiCallback } from 'fivem-nui-react-lib';\nexport default function App() {\n  const { send } = useNuiRequest();\n  const [refresh] = useNuiCallback('app-main', 'refresh', (r) => {});\n  useNuiEvent('app-main', 'open', (d) => {});\n  socket.send('x');\n  return <button onClick={() => send('close', { id: 1 })} />;\n}\n",
        );
        write(&root, "app/ui/build/index.js", "useNuiEvent('app-main','built',()=>{})");
        let text = "SendNUIMessage({ app = 'app-main', method = 'opne', data = {} })
SendNUIMessage({ app = 'app-main', method = 'open', data = {} })
RegisterNUICallback('close', function(data, cb) print(data.id, data.idd) cb('ok') end)
RegisterNUICallback('clsoe', function(_, cb) cb('ok') end)
RegisterNUICallback('refresh', function(data, cb) cb(data.anything) end)
";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/nui-"))
            .map(|l| format!("{} {}", l.code, &text[l.range]))
            .collect();
        assert_eq!(found, ["fivem/nui-message-unhandled 'opne'", "fivem/nui-callback-field idd", "fivem/nui-callback-uncalled 'clsoe'"], "{found:?}");
        // Without the import, the page is not the library's: nothing is read.
        write(
            &root,
            "app/ui/src/App.jsx",
            "export default function App() {\n  useNuiEvent('app-main', 'open', (d) => {});\n  send('close');\n}\n",
        );
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default());
        assert!(!found.iter().any(|l| l.code.starts_with("fivem/nui-")), "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn nui_callbacks_reached_by_every_request_of_the_page() {
        // `useNuiCallback`, `sendNui`, `fetchNuiRetry` and `useSendNui` reach a
        // callback as `fetchNui` does.
        let root = std::env::temp_dir().join(format!("cfx-nui-requests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'web/build/index.html'\nclient_script 'c.lua'\n");
        write(&root, "app/web/package.json", "{}");
        write(
            &root,
            "app/web/src/App.tsx",
            "import { useNuiEvent, fetchNui, sendNui, fetchNuiRetry, useNuiCallback, useSendNui } from 'fivem-nui-react';\nuseNuiEvent('open', () => {});\nconst [loadRows] = useNuiCallback<Row[]>('loadRows', (rows) => {});\nconst [save] = useSendNui<Row>('saveRow');\nsendNui('ping');\nfetchNuiRetry('retry', { n: 1 });\nfetchNui('close');\n",
        );
        let text = "RegisterNUICallback('loadRows', function(_, cb) cb({}) end)
RegisterNUICallback('saveRow', function(_, cb) cb('ok') end)
RegisterNUICallback('ping', function(_, cb) cb('ok') end)
RegisterNUICallback('retry', function(_, cb) cb('ok') end)
RegisterNUICallback('close', function(_, cb) cb('ok') end)
RegisterNUICallback('nobody', function(_, cb) cb('ok') end)
";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/nui-"))
            .map(|l| format!("{} {}", l.code, &text[l.range]))
            .collect();
        assert_eq!(found, ["fivem/nui-callback-uncalled 'nobody'"], "{found:?}");
        // A page with a `sendNui` of its own (a mock that emits messages to
        // the page) calls none of the callbacks with it.
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "ui_page 'web/build/index.html'\nclient_script 'c.lua'\n");
        write(&root, "app/web/package.json", "{}");
        write(&root, "app/web/src/mock/transport.ts", "export const sendNui = (action: string, data?: unknown) => window.dispatchEvent(new MessageEvent('message', { data: { action, data } }));\n");
        write(&root, "app/web/src/App.tsx", "import { useNuiEvent } from 'fivem-nui-react';\nimport { sendNui } from './mock/transport';\nuseNuiEvent('open', () => {});\nsendNui('open', {});\n");
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/nui-"))
            .map(|l| format!("{} {}", l.code, &text[l.range]))
            .collect();
        assert_eq!(found, Vec::<String>::new(), "{found:?}");
        // One that hands the name on to the package's is a wrapper: its calls
        // reach the callback.
        write(&root, "app/web/src/lib/nui.ts", "import { fetchNuiRetry as retryFromPackage } from 'fivem-nui-react';\nexport function fetchNuiRetry(name: string): void {\n  void retryFromPackage(name);\n}\n");
        write(&root, "app/web/src/Boot.tsx", "import { fetchNuiRetry } from './lib/nui';\nfetchNuiRetry('close');\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/nui-callback-uncalled"))
            .map(|l| text[l.range].to_string())
            .collect();
        assert_eq!(found, ["'loadRows'", "'saveRow'", "'ping'", "'retry'", "'nobody'"], "{found:?}");
        // The mock's `sendNui` is its files' only: a file that takes the
        // package's calls the callback with it.
        write(&root, "app/web/src/Ping.tsx", "import { sendNui } from 'fivem-nui-react';\nsendNui('ping');\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/nui-callback-uncalled"))
            .map(|l| text[l.range].to_string())
            .collect();
        assert_eq!(found, ["'loadRows'", "'saveRow'", "'retry'", "'nobody'"], "{found:?}");
        let uncalled = || -> Vec<String> {
            let ws = Workspace::scan(std::slice::from_ref(&root));
            crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
                .into_iter()
                .filter(|l| l.code.starts_with("fivem/nui-callback-uncalled"))
                .map(|l| text[l.range].to_string())
                .collect()
        };
        // Taken from a page file that re-exports the package's: still the
        // package's.
        write(&root, "app/web/src/lib/send.ts", "export { sendNui } from 'fivem-nui-react';\n");
        write(&root, "app/web/src/Ping.tsx", "import { sendNui } from './lib/send';\nsendNui('ping');\n");
        assert_eq!(uncalled(), ["'loadRows'", "'saveRow'", "'retry'", "'nobody'"]);
        // Re-exported from the mock, or its default export: the mock's.
        write(&root, "app/web/src/lib/send.ts", "export { sendNui } from '../mock/transport';\n");
        assert_eq!(uncalled(), ["'loadRows'", "'saveRow'", "'ping'", "'retry'", "'nobody'"]);
        write(&root, "app/web/src/mock/emit.ts", "export default function sendNui(action: string): void {\n  window.dispatchEvent(new MessageEvent('message', { data: { action } }));\n}\n");
        write(&root, "app/web/src/Ping.tsx", "import sendNui from '@/mock/emit';\nsendNui('ping');\n");
        assert_eq!(uncalled(), ["'loadRows'", "'saveRow'", "'ping'", "'retry'", "'nobody'"]);
        // Through a barrel (`export * from`): the mock's.
        write(&root, "app/web/src/lib/send.ts", "export * from '../mock/transport';\n");
        write(&root, "app/web/src/Ping.tsx", "import { sendNui } from './lib/send';\nsendNui('ping');\n");
        assert_eq!(uncalled(), ["'loadRows'", "'saveRow'", "'ping'", "'retry'", "'nobody'"]);
        // A path alias it cannot follow: counted, as a call it cannot place.
        write(&root, "app/web/src/Ping.tsx", "import { sendNui } from '@mock/transport';\nsendNui('ping');\n");
        assert_eq!(uncalled(), ["'loadRows'", "'saveRow'", "'retry'", "'nobody'"]);
        // One the page's `tsconfig` names (comments, a trailing comma, the
        // `extends` of a Vite template): the mock's.
        write(&root, "app/web/tsconfig.json", "{ \"extends\": \"./tsconfig.base\" }\n");
        write(&root, "app/web/tsconfig.base.json", "{\n  // aliases\n  \"compilerOptions\": {\n    \"baseUrl\": \".\",\n    \"paths\": { \"@mock/*\": [\"src/mock/*\"], },\n  },\n}\n");
        assert_eq!(uncalled(), ["'loadRows'", "'saveRow'", "'ping'", "'retry'", "'nobody'"]);
        // An exact alias, without `*`, through a barrel it names.
        write(&root, "app/web/tsconfig.base.json", "{ \"compilerOptions\": { \"paths\": { \"@send\": [\"./src/lib/send.ts\"] } } }\n");
        write(&root, "app/web/src/lib/send.ts", "export * from '../mock/transport';\n");
        write(&root, "app/web/src/Ping.tsx", "import { sendNui } from '@send';\nsendNui('ping');\n");
        assert_eq!(uncalled(), ["'loadRows'", "'saveRow'", "'ping'", "'retry'", "'nobody'"]);
        std::fs::remove_file(root.join("app/web/tsconfig.json")).unwrap();
        std::fs::remove_file(root.join("app/web/tsconfig.base.json")).unwrap();
        // A barrel of the package's: the package's.
        write(&root, "app/web/src/lib/send.ts", "export * from 'fivem-nui-react';\n");
        write(&root, "app/web/src/Ping.tsx", "import { sendNui } from './lib/send';\nsendNui('ping');\n");
        assert_eq!(uncalled(), ["'loadRows'", "'saveRow'", "'retry'", "'nobody'"]);
        // A subpath of the package, or a page file whose own barrel lines
        // bind nothing in it: the package's.
        write(&root, "app/web/src/Ping.tsx", "import { sendNui } from 'fivem-nui-react/dist';\nsendNui('ping');\n");
        assert_eq!(uncalled(), ["'loadRows'", "'saveRow'", "'retry'", "'nobody'"]);
        write(&root, "app/web/src/Ping.tsx", "import { sendNui } from 'fivem-nui-react';\nexport * from '@mock/transport';\nsendNui('ping');\n");
        assert_eq!(uncalled(), ["'loadRows'", "'saveRow'", "'retry'", "'nobody'"]);
        // Another npm package: not the page's own mock.
        write(&root, "app/web/src/Ping.tsx", "import { sendNui } from 'other-nui';\nsendNui('ping');\n");
        assert_eq!(uncalled(), ["'loadRows'", "'saveRow'", "'retry'", "'nobody'"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn net_events_only_fired_by_the_server() {
        let root = std::env::temp_dir().join(format!("cfx-netev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_script 's.lua'\nclient_script 'c.lua'\n");
        let text = "RegisterNetEvent('app:local', function() end)\nRegisterNetEvent('app:fromClient', function() end)\nRegisterNetEvent('app:wrapped', function() end)\nRegisterNetEvent('app:unused', function() end)\nAddEventHandler('app:plain', function() end)\nTriggerEvent('app:local')\nTriggerEvent('app:fromClient')\nTriggerEvent('app:wrapped')\nTriggerEvent('app:plain')\n";
        write(&root, "app/s.lua", text);
        write(&root, "app/c.lua", "TriggerServerEvent('app:fromClient')\nlocal names = { 'app:wrapped' }\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/s.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<&str> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "fivem/net-event-same-side")
            .map(|l| &text[l.range])
            .collect();
        assert_eq!(found, ["'app:local'"]);
        // The same code on the client is not this rule's case, and a resource
        // with an escrow file may send the event from there.
        write(&root, "app2/fxmanifest.lua", "client_script 'c.lua'\n");
        write(&root, "app2/c.lua", "RegisterNetEvent('app2:local', function() end)\nTriggerEvent('app2:local')\n");
        write(&root, "locked/fxmanifest.lua", "server_scripts { 's.lua', 'x.lua' }\n");
        write(&root, "locked/s.lua", "RegisterNetEvent('locked:local', function() end)\nTriggerEvent('locked:local')\n");
        write(&root, "locked/x.lua", "FXAP\u{1}\u{2}");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        for file in ["app2/c.lua", "locked/s.lua"] {
            let text = std::fs::read_to_string(root.join(file)).unwrap();
            let p = crate::parse(&text);
            let n = crate::names(&p, &text);
            let hits = crate::workspace::lint_file(&ws, &root.join(file), &p, &text, &n, &crate::lint::LintConfig::default())
                .into_iter()
                .filter(|l| l.code == "fivem/net-event-same-side")
                .count();
            assert_eq!(hits, 0, "{file}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn event_arguments_against_the_handlers() {
        // ai-lib: `aiLib.onClientEvent` handlers take the sender's id first.
        let root = std::env::temp_dir().join(format!("cfx-evargs-ai-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_script 'c.lua'\nserver_script 's.lua'\n");
        write(&root, "app/s.lua", "aiLib.onClientEvent('app:pay', function(src, amount) print(src, amount) end)\n");
        let text = "TriggerServerEvent('app:pay', 1, 2)\nTriggerServerEvent('app:pay', 1)\nTriggerServerEvent('app:pay', 1, { })\nTriggerServerEvent('app:pay', 1, {}, nil)\n";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<&str> = crate::workspace::lint_file(&ws, &root.join("app/c.lua"), &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/event-"))
            .map(|l| &text[l.range])
            .collect();
        assert_eq!(found, ["2"]);
        assert_eq!(ws.event_sites("app:pay").len(), 5);
        std::fs::remove_dir_all(&root).unwrap();

        let root = std::env::temp_dir().join(format!("cfx-evargs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_script 'c.lua'\nserver_script 's.lua'\n");
        write(
            &root,
            "app/s.lua",
            "RegisterNetEvent('app:one', function(a) print(a) end)\n---@param n integer\nlocal function need(n) print(n) end\nRegisterNetEvent('app:need', need)\nRegisterNetEvent('app:any', function(...) print(...) end)\nAddEventHandler('app:local', function() end)\nRegisterNetEvent('app:two', function(a) print(a) end)\nRegisterNetEvent('app:two', function(a, b) print(a, b) end)\nRegisterNetEvent('other:ev', function() end)\n",
        );
        // `other:ev` has a handler in another resource too.
        write(&root, "other/fxmanifest.lua", "server_script 's.lua'\n");
        write(&root, "other/s.lua", "RegisterNetEvent('other:ev', function() end)\n");
        let text = "TriggerServerEvent('app:one', 1, 2)\nTriggerServerEvent('app:one', 1)\nTriggerServerEvent('app:need')\nTriggerServerEvent('app:need', f())\nTriggerServerEvent('app:any', 1, 2, 3)\nTriggerServerEvent('app:two', 1, 2, 3)\nTriggerServerEvent('other:ev', 1)\nTriggerLatentServerEvent('app:one', 5000, 1, 2)\n";
        write(&root, "app/c.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/c.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<(usize, &str)> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/event-"))
            .map(|l| (text[..usize::from(l.range.start())].matches('\n').count() + 1, l.code))
            .collect();
        assert_eq!(found, [(1, "fivem/event-argument-count"), (3, "fivem/event-missing-arguments"), (8, "fivem/event-argument-count")]);
        // A server `TriggerEvent` may be a hook other resources read more of;
        // a missing required argument still counts.
        let text = "TriggerEvent('app:local', 1)\nTriggerEvent('app:need')\n";
        let path = root.join("app/s2.lua");
        write(&root, "app/fxmanifest.lua", "client_script 'c.lua'\nserver_scripts { 's.lua', 's2.lua' }\n");
        write(&root, "app/s2.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<(usize, &str)> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/event-"))
            .map(|l| (text[..usize::from(l.range.start())].matches('\n').count() + 1, l.code))
            .collect();
        assert_eq!(found, [(2, "fivem/event-missing-arguments")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn item_names_against_inventory_lists() {
        let root = std::env::temp_dir().join(format!("cfx-items-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let hits = |ws: &Workspace, file: &str| {
            let text = std::fs::read_to_string(root.join(file)).unwrap();
            let p = crate::parse(&text);
            let n = crate::names(&p, &text);
            crate::workspace::lint_file(ws, &root.join(file), &p, &text, &n, &crate::lint::LintConfig::default())
                .into_iter()
                .filter(|l| l.code == "fivem/unknown-item")
                .map(|l| text[l.range].to_string())
                .collect::<Vec<_>>()
        };
        write(&root, "shop/fxmanifest.lua", "server_script 's.lua'\n");
        let calls = [
            "local xPlayer = ESX.GetPlayerFromId(1)",
            "tgiCore.addItem(xPlayer, 'breadd', 1)",
            "tgiCore.addItem(xPlayer, 'Bread', 1)",
            "xPlayer.addInventoryItem('fish', 1)",
            "xPlayer.addInventoryItem('nope', 1)",
            "exports.ox_inventory:AddItem(1, 'weapon_pistol', 1)",
            "exports.ox_inventory:Search(1, 'count', { 'burger', 'nope2' })",
            "exports['qs-inventory']:AddItem(1, 'nope3')",
            "exports['qb-inventory']:AddItem(1, 'nope4')",
            "local P = QBCore.Functions.GetPlayer(1)",
            "P.Functions.AddItem('phone', 1)",
            "P.Functions.HasItem({ phonee = 1 })",
            "Shop.Functions.RemoveItem('nope5')",
            "QBCore.Functions.AddItem('pizza', {})",
            "tgiCore.itemName('pizza')",
            "local Market = {}",
            "Market.Functions = { RemoveItem = nil }",
            "local m = Market",
            "m.Functions.RemoveItem('nope6')",
            "local tp = tgiLib.getPlayer(1)",
            "tp:addItem('nope7', 1)",
            "tp:search('count', 'nope8')",
            "tp:addItem('bread', 1)",
            "tp.addItem('nope9')",
            "local function addInventoryItem() end",
        ]
        .join("\n");
        write(&root, "shop/s.lua", &calls);
        // No item list in the workspace: nothing is checked.
        let ws = Workspace::scan(std::slice::from_ref(&root));
        assert!(hits(&ws, "shop/s.lua").is_empty());
        write(&root, "tgiann-inventory/fxmanifest.lua", "server_script 'x.lua'\n");
        write(
            &root,
            "tgiann-inventory/data/items.json",
            r#"{ "records": { "bread": { "label": { "en": "Bread" }, "weight": 200 } } }"#,
        );
        write(&root, "qb-core/fxmanifest.lua", "shared_script 'shared/items.lua'\n");
        write(&root, "qb-core/shared/items.lua", "QBShared = {}\nQBShared.Items = { ['phone'] = { label = 'Phone' } }\n");
        write(&root, "ox_inventory/fxmanifest.lua", "server_script 'x.lua'\n");
        write(&root, "ox_inventory/data/items.lua", "return { ['burger'] = { label = 'Burger' } }\n");
        write(&root, "ox_inventory/data/weapons.lua", "return { Weapons = { ['WEAPON_PISTOL'] = { label = 'Pistol' } } }\n");
        write(&root, "addon/fxmanifest.lua", "server_script 'x.lua'\n");
        write(&root, "addon/addon.sql", "INSERT INTO `items` (`name`, `label`) VALUES ('fish', 'Fish');\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        // Unknown names in the calls the item positions are known for; other
        // inventories' exports, an absent inventory and a resource's own
        // `Functions` table are left alone.
        assert_eq!(hits(&ws, "shop/s.lua"), ["breadd", "nope", "nope2", "phonee", "nope6", "nope7", "nope8"]);
        // The resource defining `RemoveItem` itself: its `m.Functions.RemoveItem` is its own.
        write(&root, "shop/own.lua", "local Market = {}\nMarket.RemoveItem = function() end\n");
        let mut ws = Workspace::scan(std::slice::from_ref(&root));
        assert_eq!(hits(&ws, "shop/s.lua"), ["breadd", "nope", "nope2", "phonee", "nope7", "nope8"]);
        // The JSON list changes on disk.
        let json = root.join("tgiann-inventory/data/items.json");
        std::fs::write(&json, r#"{ "records": { "bread": {}, "breadd": {} } }"#).unwrap();
        assert!(ws.update_item_file(&json, true));
        assert_eq!(hits(&ws, "shop/s.lua"), ["nope", "nope2", "phonee", "nope7", "nope8"]);
        // Typing in a locale file keeps the index; an item list edit rebuilds it.
        let before = ws.item_index().unwrap();
        let locale = root.join("shop/locales/en.lua");
        ws.update(&locale, "Locales['en'] = { hello = 'Hello' }
");
        ws.update(&locale, "Locales['en'] = { hello = 'Hello', bye = 'Bye' }
");
        assert!(std::sync::Arc::ptr_eq(&before, &ws.item_index().unwrap()));
        ws.update(&root.join("qb-core/shared/items.lua"), "QBShared = {}
QBShared.Items = { ['phonee'] = {} }
");
        assert!(!std::sync::Arc::ptr_eq(&before, &ws.item_index().unwrap()));
        assert_eq!(hits(&ws, "shop/s.lua"), ["nope", "nope2", "phone", "nope7", "nope8"]);
        // A list with a computed key turns the rule off.
        write(&root, "ox_inventory/data/items.lua", "local k = 'x'\nreturn { [k] = { label = 'X' } }\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        assert!(hits(&ws, "shop/s.lua").is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_json_plugin_teaches_a_system() {
        let root = std::env::temp_dir().join(format!("cfx-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let hits = |ws: &Workspace, file: &str, code: &str| {
            let text = std::fs::read_to_string(root.join(file)).unwrap();
            let p = crate::parse(&text);
            let n = crate::names(&p, &text);
            crate::workspace::lint_file(ws, &root.join(file), &p, &text, &n, &crate::lint::LintConfig::default())
                .into_iter()
                .filter(|l| l.code == code)
                .map(|l| text[l.range].to_string())
                .collect::<Vec<_>>()
        };
        write(&root, "shop/fxmanifest.lua", "server_scripts { '@my-core/import.lua', 's.lua' }
");
        write(
            &root,
            "shop/s.lua",
            "print(MyCore, Nope)
MyCore.giveItem(1, 'fishh')
MyCore.giveItem(1, 'fish')
exports['my-inv']:Give(1, 'nope')
RegisterNetEvent('a', function(amount)
  MyCore.player(source).grantCash(amount)
end)
",
        );
        write(&root, "my-inv/fxmanifest.lua", "server_script 'x.lua'
");
        write(&root, "qb-core/fxmanifest.lua", "shared_script 'shared/items.lua'
");
        write(&root, "qb-core/shared/items.lua", "QBShared = {}
QBShared.Items = { ['fish'] = { label = 'Fish' } }
");
        let mut ws = Workspace::scan(std::slice::from_ref(&root));
        // Unknown to the built-in plugins: an import whose globals are unknown, calls with no item argument.
        assert!(hits(&ws, "shop/s.lua", "undefined-global").is_empty());
        assert!(hits(&ws, "shop/s.lua", "fivem/unknown-item").is_empty());
        assert!(hits(&ws, "shop/s.lua", "fivem/unchecked-net-arg").is_empty());
        // The same system taught by a JSON plugin, no code.
        let pack = r#"{ "format": 1, "name": "my-core",
            "imports": { "@my-core/import.lua": ["MyCore"] },
            "itemCalls": { "MyCore.giveItem": 1 },
            "inventories": { "my-inv": { "Give": { "server": 1 } } },
            "netArgSinks": ["grantCash"] }"#;
        assert!(ws.set_plugins(&[("my-core.json".into(), pack.into())]).is_empty());
        let undefined = hits(&ws, "shop/s.lua", "undefined-global");
        let items = hits(&ws, "shop/s.lua", "fivem/unknown-item");
        let sinks = hits(&ws, "shop/s.lua", "fivem/unchecked-net-arg");
        assert_eq!(undefined, ["Nope"]);
        assert_eq!(items, ["fishh", "nope"]);
        assert_eq!(sinks, ["amount"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_json_plugin_names_item_lists() {
        let root = std::env::temp_dir().join(format!("cfx-lists-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let hits = |ws: &Workspace| {
            let text = std::fs::read_to_string(root.join("shop/s.lua")).unwrap();
            let p = crate::parse(&text);
            let n = crate::names(&p, &text);
            crate::workspace::lint_file(ws, &root.join("shop/s.lua"), &p, &text, &n, &crate::lint::LintConfig::default())
                .into_iter()
                .filter(|l| l.code == "fivem/unknown-item")
                .map(|l| text[l.range].to_string())
                .collect::<Vec<_>>()
        };
        write(&root, "shop/fxmanifest.lua", "server_scripts { '@my-core/import.lua', 's.lua' }\n");
        write(
            &root,
            "shop/s.lua",
            "MyCore.giveItem(1, 'fish')\nMyCore.giveItem(1, 'bread')\nMyCore.giveItem(1, 'gun')\nMyCore.giveItem(1, 'nope')\n",
        );
        write(&root, "my-inv/fxmanifest.lua", "shared_scripts { 'shared/list.lua', 'data/weapons.lua' }\n");
        write(&root, "my-inv/data/items.json", r#"{ "data": { "items": { "fish": { "label": { "en": "Fish" }, "weight": 100 } } } }"#);
        write(&root, "my-inv/shared/list.lua", "Shared = {}\nShared.Items = { ['bread'] = { label = 'Bread' } }\n");
        write(&root, "my-inv/data/weapons.lua", "return { gun = { label = 'Gun' } }\n");
        let plugin = |json_path: &str| {
            format!(
                r#"{{ "format": 1, "imports": {{ "@my-core/import.lua": ["MyCore"] }}, "itemCalls": {{ "MyCore.giveItem": 1 }},
                "itemLists": {{ "my-inv": [
                    {{ "file": "data/items.json", "json": "{json_path}" }},
                    {{ "file": "shared/list.lua", "table": "Shared.Items" }},
                    {{ "file": "data/weapons.lua" }} ] }} }}"#
            )
        };
        let mut ws = Workspace::scan(std::slice::from_ref(&root));
        // No list in the workspace: nothing is checked.
        assert!(hits(&ws).is_empty());
        assert!(ws.set_plugins(&[("my-core.json".into(), plugin("data.items"))]).is_empty());
        assert_eq!(hits(&ws), ["nope"]);
        let index = ws.item_index().unwrap();
        assert_eq!(index.items["fish"].0.label.as_deref(), Some("Fish"));
        assert_eq!(index.lists, ["my-inv/data/items.json", "my-inv/data/weapons.lua", "my-inv/shared/list.lua"]);
        // The Lua list edited in the editor.
        ws.update(&root.join("my-inv/shared/list.lua"), "Shared = {}\nShared.Items = { bread = {}, nope = {} }\n");
        assert!(hits(&ws).is_empty());
        ws.update(&root.join("my-inv/shared/list.lua"), "Shared = {}\nShared.Items = { bread = {} }\n");
        assert_eq!(hits(&ws), ["nope"]);
        // A list filled by code after an empty literal turns the rule off.
        ws.update(&root.join("my-inv/shared/list.lua"), "Shared = {}
Shared.Items = {}
Shared.Items['bread'] = {}
");
        assert!(hits(&ws).is_empty());
        ws.update(&root.join("my-inv/shared/list.lua"), "Shared = {}
Shared.Items = { bread = {} }
");
        // A manifest deleted rescans the workspace; the plugin's lists stay.
        write(&root, "other/fxmanifest.lua", "server_script 'x.lua'
");
        ws.update(&root.join("other/fxmanifest.lua"), "server_script 'x.lua'
");
        std::fs::remove_file(root.join("other/fxmanifest.lua")).unwrap();
        assert!(ws.remove(&root.join("other/fxmanifest.lua")));
        assert_eq!(hits(&ws), ["nope"]);
        // A list not where the plugin says turns the rule off.
        assert!(ws.set_plugins(&[("my-core.json".into(), plugin("records"))]).is_empty());
        assert!(hits(&ws).is_empty());
        // The plugin gone: so are its lists.
        assert!(ws.set_plugins(&[]).is_empty());
        assert!(ws.item_index().is_none());
        // A wrong entry is reported.
        let errors = ws.set_plugins(&[("bad.json".into(), r#"{ "format": 1, "itemLists": { "x": [ { "file": "a.lua", "json": "k" } ] } }"#.into())]);
        assert_eq!(errors.len(), 1, "{errors:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn translation_keys_of_esx_qb_and_own_tables() {
        let root = std::env::temp_dir().join(format!("cfx-translate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let hits = |ws: &Workspace, file: &str, code: &str| {
            let text = std::fs::read_to_string(root.join(file)).unwrap();
            let p = crate::parse(&text);
            let n = crate::names(&p, &text);
            crate::workspace::lint_file(ws, &root.join(file), &p, &text, &n, &crate::lint::LintConfig::default())
                .into_iter()
                .filter(|l| l.code == code)
                .map(|l| text[l.range].to_string())
                .collect::<Vec<_>>()
        };
        // ESX: `Locales[...]` in a listed file and a table a `locales/` file returns.
        write(&root, "es_extended/fxmanifest.lua", "shared_script 'locale.lua'\n");
        write(&root, "es_extended/locale.lua", "Locales = {}\nfunction _U(s) return s end\n");
        write(
            &root,
            "esx/fxmanifest.lua",
            "shared_scripts { '@es_extended/locale.lua', 'locales/en.lua' }\nclient_script 'c.lua'\n",
        );
        write(&root, "esx/locales/en.lua", "Locales['en'] = { ['hello'] = 'Hi', bye = 'Bye' }\n");
        write(&root, "esx/locales/de.lua", "return { only_de = 'Nur' }\n");
        write(
            &root,
            "esx/c.lua",
            "print(_U('hello'), _U('bye'), TranslateCap('only_de'), _U('nope'), _('nope2'), _U(k))\n",
        );
        // A computed key: no rule for the resource.
        write(
            &root,
            "esx2/fxmanifest.lua",
            "shared_scripts { '@es_extended/locale.lua', 'locales/en.lua' }\nclient_script 'c.lua'\n",
        );
        write(&root, "esx2/locales/en.lua", "Locales['en'] = { [Config.Key] = 'x' }\n");
        write(&root, "esx2/c.lua", "print(_U('nope'))\n");
        // qb-core: nested phrases through a local, every language.
        write(&root, "qb-core/fxmanifest.lua", "shared_script 'shared/locale.lua'\n");
        write(&root, "qb-core/shared/locale.lua", "Locale = {}\n");
        write(
            &root,
            "qb/fxmanifest.lua",
            "shared_scripts { '@qb-core/shared/locale.lua', 'locales/*.lua' }\nclient_script 'c.lua'\n",
        );
        write(
            &root,
            "qb/locales/en.lua",
            "local Translations = { error = { no_money = 'No money' }, info = 'Info' }\nLang = Lang or Locale:new({ phrases = Translations, warnOnMissing = true })\n",
        );
        write(&root, "qb/locales/de.lua", "Lang:extend({ success = { done = 'Fertig' } })\n");
        write(
            &root,
            "qb/c.lua",
            "print(Lang:t('error.no_money'), Lang:t('info'), Lang:t('success.done'), Lang:t('error'), Lang:t('nope'))\n",
        );
        // The resource's own `t` and a wrapper that only passes the key on the client.
        write(
            &root,
            "own/fxmanifest.lua",
            "shared_scripts { 'languages/*.lua', 'shared/lang.lua' }\nclient_script 'c.lua'\nserver_script 's.lua'\n",
        );
        write(
            &root,
            "own/languages/en.lua",
            "config.langs.en = { HELLO = 'Hi', company = { noMoney = 'No money' } }\n",
        );
        write(&root, "own/languages/tr.lua", "config.langs['tr'] = { ONLY_TR = 'Selam' }\n");
        write(
            &root,
            "own/shared/lang.lua",
            "function t(msg, ...) return config.langs[config.lang][msg] end\nif not IsDuplicityVersion() then\n  function Notify(msg, kind) notif(t(msg), kind) end\nelse\n  function Notify(src, ...) TriggerClientEvent('n', src, ...) end\nend\n",
        );
        write(
            &root,
            "own/c.lua",
            "print(t('HELLO'), t('ONLY_TR'), t('NOPE'), t('company'), t('company.noMoney'), t('company.nope'))\nNotify('MISSING', 'error')\nNotify('HELLO')\n",
        );
        write(&root, "own/s.lua", "print(t('NOPE_S'))\nNotify('a string, not a key', 'MISSING')\n");
        // `t` and `Notify` imported from another resource (tgiann-lib's lib/lang.lua), the tables the resource's own.
        write(&root, "lib/fxmanifest.lua", "files { 'lib/lang.lua' }
");
        write(
            &root,
            "lib/lib/lang.lua",
            "function t(key, ...) return LANG[key] end
if not IsDuplicityVersion() then
  function Notify(msg, kind) notif(t(msg), kind) end
else
  function Notify(src, msg, ...) TriggerClientEvent('n', src, msg, ...) end
end
",
        );
        write(
            &root,
            "user/fxmanifest.lua",
            "shared_scripts { 'languages/*.lua', '@lib/lib/lang.lua' }
client_script 'c.lua'
server_script 's.lua'
",
        );
        write(&root, "user/languages/en.lua", "config.langs.en = { HELLO = 'Hi', ONLY_EN = 'x' }
");
        write(&root, "user/languages/tr.lua", "config.langs.tr = { HELLO = 'Selam' }
");
        write(&root, "user/c.lua", "print(t('HELLO'), t('NOPE'))
Notify('MISSING')
Notify(ONLY_EN_LOCAL)
Notify('ONLY_EN')
");
        write(&root, "user/s.lua", "print(t('NOPE_S'))
Notify(1, 'not checked on the server')
");
        let mut ws = Workspace::scan(std::slice::from_ref(&root));
        assert_eq!(hits(&ws, "user/c.lua", "fivem/missing-translation"), ["'NOPE'", "'MISSING'"]);
        assert_eq!(hits(&ws, "user/s.lua", "fivem/missing-translation"), ["'NOPE_S'"]);
        assert_eq!(hits(&ws, "user/c.lua", "fivem/incomplete-translation"), ["'ONLY_EN'"]);
        // The imported file itself checks nothing (no tables of its own, and the importing resources' would count).
        assert!(hits(&ws, "lib/lib/lang.lua", "fivem/missing-translation").is_empty());
        assert_eq!(hits(&ws, "esx/c.lua", "esx/missing-locale"), ["'nope'", "'nope2'"]);
        assert!(hits(&ws, "esx2/c.lua", "esx/missing-locale").is_empty());
        assert_eq!(hits(&ws, "qb/c.lua", "qb/missing-locale"), ["'error'", "'nope'"]);
        assert_eq!(hits(&ws, "own/c.lua", "fivem/missing-translation"), ["'NOPE'", "'company.nope'", "'MISSING'"]);
        assert_eq!(hits(&ws, "own/s.lua", "fivem/missing-translation"), ["'NOPE_S'"]);
        // A key one language has and another lacks, where the code asks for it.
        assert_eq!(
            hits(&ws, "own/c.lua", "fivem/incomplete-translation"),
            ["'HELLO'", "'ONLY_TR'", "'company'", "'company.noMoney'", "'HELLO'"]
        );
        assert_eq!(hits(&ws, "esx/c.lua", "esx/incomplete-locale"), ["'hello'", "'bye'", "'only_de'"]);
        // A key added in the editor (a file that writes no global): other files' diagnostics change.
        let de = "Lang:extend({ success = { done = 'Fertig' }, nope = 'Nein' })\n";
        assert!(ws.update(&root.join("qb/locales/de.lua"), de));
        assert_eq!(hits(&ws, "qb/c.lua", "qb/missing-locale"), ["'error'"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn esx_shared_object_event() {
        let root = std::env::temp_dir().join(format!("cfx-esxev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let text = "ESX = nil\nTriggerEvent('esx:getSharedObject', function(obj) ESX = obj end)\nTriggerEvent('other:event')\n";
        write(&root, "app/fxmanifest.lua", "client_script 'c.lua'\n");
        write(&root, "app/c.lua", text);
        let hits = |ws: &Workspace| -> usize {
            let p = crate::parse(text);
            let n = crate::names(&p, text);
            crate::workspace::lint_file(ws, &root.join("app/c.lua"), &p, text, &n, &crate::lint::LintConfig::default())
                .into_iter()
                .filter(|l| l.code == "esx/shared-object-event")
                .count()
        };
        // Without ESX in the workspace nothing is known about the event.
        assert_eq!(hits(&Workspace::scan(std::slice::from_ref(&root))), 0);
        write(&root, "es_extended/fxmanifest.lua", "shared_script 'shared/main.lua'\n");
        write(
            &root,
            "es_extended/shared/main.lua",
            "ESX = {}\n\nexports(\"getSharedObject\", function()\n    return ESX\nend)\n\nAddEventHandler(\"esx:getSharedObject\", function(cb)\n    if ESX.IsFunctionReference(cb) then\n        cb(ESX)\n    end\nend)\n",
        );
        assert_eq!(hits(&Workspace::scan(std::slice::from_ref(&root))), 1);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn aliases_of_other_files() {
        let root = std::env::temp_dir().join(format!("cfx-alias-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'types.lua', 's.lua' }
");
        write(&root, "app/types.lua", "---@alias Mode 'on'|'off'
---@alias Own 'x'
");
        let text = "---@alias Own 'y'
---@param m Mode
---@param o Own
function Set(m, o) end
Set('bad', 'y')
Set('on', 'x')
";
        write(&root, "app/s.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &root.join("app/s.lua"), &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "param-type-mismatch")
            .map(|l| text[l.range].to_string())
            .collect();
        // `Mode` comes from types.lua; the file's own `Own` hides the other one.
        assert_eq!(found, ["'bad'", "'x'"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pcall_of_another_files_function() {
        let root = std::env::temp_dir().join(format!("cfx-pcall-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'lib.lua', 's.lua' }\n");
        write(&root, "app/lib.lua", "---@param id integer\n---@param label? string\n---@return string\nfunction GetItem(id, label) return tostring(id) .. (label or '') end\n");
        let text = "local ok, v = pcall(GetItem, 'x')\nlocal ok2, v2 = pcall(GetItem, 1, nil)\nlocal ok3 = xpcall(GetItem, print, 2, 3)\nprint(ok, v, ok2, v2, ok3)\n";
        write(&root, "app/s.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &root.join("app/s.lua"), &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "param-type-mismatch")
            .map(|l| text[l.range].to_string())
            .collect();
        assert_eq!(found, ["'x'", "3"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn nil_for_an_optional_overload_parameter_keeps_the_overload() {
        // `reg:get(1, 'player', nil, 1)`: the `nil` leaves `data?` out, so the
        // `'player'` overload still fits and its return is the call's.
        let root = std::env::temp_dir().join(format!("cfx-ovnil-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'lib.lua', 's.lua' }\n");
        write(
            &root,
            "app/lib.lua",
            "---@class Base\n---@class Special : Base\n\n---@class Reg\nReg = {}\n\n---@overload fun(self: Reg, id: number, kind: 'special', data?: table, src?: number): Special?\n---@param id number\n---@param kind? string\n---@param data? table\n---@param src? number\n---@return Base?\nfunction Reg:get(id, kind, data, src) return nil end\n",
        );
        let text = "---@param s Special\nlocal function use(s) return s end\n\nlocal function f()\n    local a = Reg:get(1, 'special', nil, 1)\n    if a then use(a) end\n    local b = Reg:get(1, 'other', nil, 1)\n    if b then use(b) end\nend\nreturn f\n";
        write(&root, "app/s.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let mut config = crate::lint::LintConfig::default();
        config.make_strict(false);
        let found: Vec<usize> = crate::workspace::lint_file(&ws, &root.join("app/s.lua"), &p, text, &n, &config)
            .into_iter()
            .filter(|l| l.code == "param-type-mismatch")
            .map(|l| text[..usize::from(l.range.start())].matches('\n').count() + 1)
            .collect();
        assert_eq!(found, [8]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn overloads_of_another_files_function_pair_its_returns() {
        let root = std::env::temp_dir().join(format!("cfx-ovpair-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'lib.lua', 's.lua' }\n");
        write(
            &root,
            "app/lib.lua",
            "---@class Item\n---@field name string\n\n---@param id integer\n---@return true\n---@return Item\n---@overload fun(id: integer): false, nil\nfunction FindItem(id) if id > 0 then return true, { name = 'x' } end return false, nil end\n",
        );
        let text = "local function use()\n    local f, w = FindItem(1)\n    print(w.name)\n    if f then print(w.name) end\n    local g, x = FindItem(2)\n    if not g then return end\n    print(x.name)\nend\nreturn use\n";
        write(&root, "app/s.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let config = crate::lint::LintConfig { weak_nil_check: Some(false), ..Default::default() };
        let found: Vec<usize> = crate::workspace::lint_file(&ws, &root.join("app/s.lua"), &p, text, &n, &config)
            .into_iter()
            .filter(|l| l.code == "need-check-nil")
            .map(|l| text[..usize::from(l.range.start())].matches('\n').count() + 1)
            .collect();
        // Only the use no test of `f` / `g` guards.
        assert_eq!(found, [3]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pcall_results() {
        let root = std::env::temp_dir().join(format!("cfx-pcallres-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'lib.lua', 's.lua' }\n");
        write(&root, "app/lib.lua", "---@class Box\n---@field v string\nBox = {}\n");
        let text = "---@param id integer\n---@return Box\nlocal function get(id) return setmetatable({ v = tostring(id) }, Box) end\n\n---@param x Box|number\nlocal function use(x)\n    local ok, res = pcall(get, 1)\n    print(res.v)\n    if ok then print(res.v) end\n    if not ok then print(res.message) return end\n    print(res.v, x.v)\nend\nreturn use\n";
        write(&root, "app/s.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let lines = |config: &crate::lint::LintConfig| -> Vec<(usize, String)> {
            crate::workspace::lint_file(&ws, &root.join("app/s.lua"), &p, text, &n, config)
                .into_iter()
                .filter(|l| l.code == "undefined-field")
                .map(|l| (text[..usize::from(l.range.start())].matches('\n').count() + 1, text[l.range].to_string()))
                .collect()
        };
        // The failure branch holds the error, whatever `error()` was given.
        assert_eq!(lines(&crate::lint::LintConfig::default()), []);
        // `cfx.strict`: `res` is `Box|string` until `ok` is tested; a field
        // a basic member lacks.
        let strict = crate::lint::LintConfig { strict: true, ..Default::default() };
        assert_eq!(lines(&strict), [(8, "v".to_string()), (11, "v".to_string())]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn undefined_doc_names() {
        let root = std::env::temp_dir().join(format!("cfx-udn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'types.lua', 's.lua' }\n");
        write(&root, "app/types.lua", "---@class Known\n---@alias Kind 'a'|'b'\n---@enum Colour\nColour = { red = 1 }\n");
        let text = "---@generic T\n---@param a T\n---@param b Known|Kind?\n---@param c Colour[]\n---@param d table<string, Missing>\n---@param e int\n---@param f vector3\n---@param g fun(x: Other): boolean\n---@param h fun(x: booleanab): booleanab\n---@generic U: strng\n---@return Known, string\nlocal function f(a, b, c, d, e, f, g, h) end\n";
        write(&root, "app/s.lua", text);
        // A resource with an escrow file may declare anything there.
        write(&root, "locked/fxmanifest.lua", "server_script 's.lua'\n");
        write(&root, "locked/s.lua", text);
        write(&root, "locked/x.lua", "FXAP\u{1}\u{2}");
        std::fs::write(root.join("locked/.fxap"), "x").unwrap();
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found = |res: &str| -> Vec<String> {
            crate::workspace::lint_file(&ws, &root.join(res).join("s.lua"), &p, text, &n, &crate::lint::LintConfig::default())
                .into_iter()
                .filter(|l| l.code == "undefined-doc-name")
                .map(|l| format!("{} {}", &text[l.range], l.message))
                .collect()
        };
        assert_eq!(
            found("app"),
            [
                "Missing Undefined type or alias `Missing`.",
                "int Undefined type or alias `int` (Lua's is `integer`).",
                "Other Undefined type or alias `Other`.",
                "booleanab Undefined type or alias `booleanab`. Did you mean `boolean`?",
                "booleanab Undefined type or alias `booleanab`. Did you mean `boolean`?",
                "strng Undefined type or alias `strng`. Did you mean `string`?"
            ]
        );
        // Only names no file declares: another language's, a misspelt builtin.
        assert_eq!(
            found("locked"),
            [
                "int Undefined type or alias `int` (Lua's is `integer`).",
                "booleanab Undefined type or alias `booleanab`. Did you mean `boolean`?",
                "booleanab Undefined type or alias `booleanab`. Did you mean `boolean`?",
                "strng Undefined type or alias `strng`. Did you mean `string`?"
            ]
        );
        // A resource depending on one with escrow files.
        write(&root, "user/fxmanifest.lua", "dependency 'locked'
server_script 's.lua'
");
        write(&root, "user/s.lua", text);
        write(&root, "plain/fxmanifest.lua", "dependency 'app'
server_script 's.lua'
");
        write(&root, "plain/s.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found = |res: &str| -> usize {
            crate::workspace::lint_file(&ws, &root.join(res).join("s.lua"), &p, text, &n, &crate::lint::LintConfig::default())
                .into_iter()
                .filter(|l| l.code == "undefined-doc-name")
                .count()
        };
        assert_eq!((found("user"), found("plain")), (4, 6));
        // A class declared in the unsaved text itself, not yet in the index.
        let fresh = "---@class Fresh
---@alias FreshKind 'x'
---@type Fresh|FreshKind
local v
";
        let p = crate::parse(fresh);
        let n = crate::names(&p, fresh);
        let hits = crate::workspace::lint_file(&ws, &root.join("app/s.lua"), &p, fresh, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "undefined-doc-name")
            .count();
        assert_eq!(hits, 0);
        // A typo of any declared name, case aside, with a quick fix; the
        // closest wins, a builtin on a tie. Not in a resource with escrow files.
        let typo = "---@class Admin: Knwn\n---@param a Kindd\n---@param b String\n---@param c Colours\n---@param d vectr3\n---@param e Object\nlocal function f(a, b, c, d, e) end\n";
        let p = crate::parse(typo);
        let n = crate::names(&p, typo);
        let fixes = |res: &str| -> Vec<String> {
            crate::workspace::lint_file(&ws, &root.join(res).join("s.lua"), &p, typo, &n, &crate::lint::LintConfig::default())
                .into_iter()
                .filter(|l| l.code.starts_with("undefined-doc"))
                .map(|l| format!("{} -> {}", &typo[l.range], l.fix.map_or(String::new(), |f| f.edits[0].1.clone())))
                .collect()
        };
        assert_eq!(fixes("app"), ["Knwn -> Known", "Kindd -> Kind", "String -> string", "Colours -> Colour", "vectr3 -> vector3", "Object -> table"]);
        assert_eq!(fixes("locked"), Vec::<String>::new());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn inlay_parameter_names_line_up() {
        let root = std::env::temp_dir().join(format!("cfx-inlay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_scripts { 'm.lua', 'use.lua' }
");
        write(&root, "app/m.lua", "M = {}
function M.f(self, a) end
function M:g(b) end
exports('Ex', function(x) end)
");
        let text = "M:f(1)
M.g(M, 2)
M:g(3)
exports.app:Ex(5)
local L = {}
function L.f(self, c) end
L:f(6)
local s = 'x'
local r = s:rep(7)
";
        write(&root, "app/use.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/use.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let cx = crate::FileCtx { game: crate::library::Game::Gta5, bridge: Default::default(), side: FileSide::Client, ws: Some((&ws, path.as_path())) };
        let hints: Vec<String> = crate::inlay_hints(&p, &n, text, crate::TextRange::up_to(crate::TextSize::of(text)), cx)
            .into_iter()
            .map(|h| format!("{}{}", h.label, &text[usize::from(h.offset)..usize::from(h.offset) + 1]))
            .collect();
        let names: Vec<&String> = hints.iter().filter(|h| !h.starts_with(": ")).collect();
        assert_eq!(names, ["a:1", "self:M", "b:2", "b:3", "x:5", "c:6"], "{hints:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn doc_types_and_classes() {
        let root = std::env::temp_dir().join(format!("cfx-types-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // ESX 1.12: `---@return table`, the player stored under a computed key,
        // the class on a local inside the constructor.
        write(&root, "esx12/fxmanifest.lua", "server_scripts { 'player.lua', 'functions.lua', 'main.lua', 'use.lua' }\nclient_script 'client.lua'\n");
        write(
            &root,
            "esx12/player.lua",
            "---@class xPlayer\n---@field identifier string\n---@field job table\n\nfunction CreateExtendedPlayer(playerId, identifier)\n    ---@class xPlayer\n    local self = {}\n    self.source = playerId\n    function self.getMoney()\n        return 0\n    end\n    return self\nend\n",
        );
        write(
            &root,
            "esx12/functions.lua",
            "ESX = {}\nESX.Players = {}\n---@param source number\n---@return table\nfunction ESX.GetPlayerFromId(source)\n    return ESX.Players[tonumber(source)]\nend\n",
        );
        let main = "local function load(playerId)\n    local xPlayer = CreateExtendedPlayer(playerId, 'id')\n    ESX.Players[playerId] = xPlayer\nend\n";
        write(&root, "esx12/main.lua", main);
        write(&root, "esx12/use.lua", "");
        let client = "local ped = PlayerPedId()\n";
        write(&root, "esx12/client.lua", client);
        // ESX 1.13: classes with `fun` fields and a parent.
        write(&root, "esx13/fxmanifest.lua", "server_scripts { 'player.lua', 'functions.lua' }\n");
        write(
            &root,
            "esx13/player.lua",
            "---@class StaticPlayer\n---@field getAccounts fun(minimal?: boolean): table\n---@field job ESXJob\n\n---@class xPlayer: StaticPlayer\n---@field name string\n\n---@class ESXJob\n---@field grade integer\n",
        );
        let f13 = "ESX13 = {}\n---@param id number\n---@return xPlayer?\nfunction ESX13.Get(id) end\n";
        write(&root, "esx13/functions.lua", f13);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let names = |file: &str, text: &str, expr: &str| -> Vec<String> {
            let mut v: Vec<String> =
                ws.members_of_expression(&root.join(file), text, expr).unwrap_or_default().into_iter().map(|i| i.name).collect();
            v.sort();
            v
        };
        assert_eq!(names("esx12/main.lua", main, "ESX.GetPlayerFromId(1)"), ["getMoney", "identifier", "job", "source"]);
        assert_eq!(names("esx13/functions.lua", f13, "ESX13.Get(1)"), ["getAccounts", "job", "name"]);
        assert_eq!(names("esx13/functions.lua", f13, "ESX13.Get(1).job"), ["grade"]);
        let items = ws.members_of_expression(&root.join("esx13/functions.lua"), f13, "ESX13.Get(1)").unwrap();
        let acc = items.iter().find(|i| i.name == "getAccounts").unwrap();
        assert_eq!(acc.params.as_deref(), Some(&["minimal".to_string()][..]));
        assert_eq!(acc.ty.as_deref(), Some("fun(minimal?: boolean):table"));
        let get = ws.api_item(&root.join("esx13/functions.lua"), None, &Ref::Global("ESX13".into()), &["Get".into()]).unwrap();
        assert_eq!(get.ty.as_deref(), Some("fun(id: number):xPlayer?"));
        // A native's `---@return vector3`.
        let coords = names("esx12/client.lua", client, "GetEntityCoords(ped)");
        assert!(["x", "y", "z", "xy", "xyz"].iter().all(|n| coords.iter().any(|c| c == n)), "{coords:?}");

        // The editor, on unsaved text (`$`: cursor), inside functions.
        let at = |file: &str, side: FileSide, t: &str| {
            let o = crate::TextSize::from(t.find('$').unwrap() as u32);
            let text = t.replacen('$', "", 1);
            (root.join(file), side, text, o)
        };
        let labels = |file: &str, side: FileSide, t: &str| -> Vec<String> {
            let (path, side, text, o) = at(file, side, t);
            let cx = crate::FileCtx { game: crate::library::Game::Gta5, bridge: Default::default(), side, ws: Some((&ws, &path)) };
            let p = crate::parse(&text);
            let n = crate::names(&p, &text);
            let mut v: Vec<String> = crate::complete(&p, &n, &text, o, cx).map(|c| c.items).unwrap_or_default().into_iter().map(|i| i.label).collect();
            v.sort();
            v
        };
        let hover = |file: &str, side: FileSide, t: &str| -> String {
            let (path, side, text, o) = at(file, side, t);
            let cx = crate::FileCtx { game: crate::library::Game::Gta5, bridge: Default::default(), side, ws: Some((&ws, &path)) };
            let p = crate::parse(&text);
            let n = crate::names(&p, &text);
            crate::hover(&p, &n, &text, o, cx).map(|h| h.markdown).unwrap_or_default()
        };
        let body = "local function f(src)\n    local xPlayer = ESX.GetPlayerFromId(src)\n    xPlayer.$\nend\n";
        let l = labels("esx12/use.lua", FileSide::Server, body);
        assert!(["getMoney", "identifier", "source"].iter().all(|n| l.iter().any(|x| x == n)), "{l:?}");
        let l = labels("esx12/use.lua", FileSide::Server, &body.replace("xPlayer.$", "xPlayer:$"));
        assert_eq!(l, ["getMoney"]);
        let h = hover("esx12/use.lua", FileSide::Server, "local function f(src)\n    local x$Player = ESX.GetPlayerFromId(src)\nend\n");
        assert!(h.contains("local xPlayer: xPlayer"), "{h}");
        let l = labels("esx12/client.lua", FileSide::Client, "local c = GetEntityCoords(PlayerPedId())\nprint(GetEntityCoords(PlayerPedId()).$)\n");
        assert!(["x", "y", "z"].iter().all(|n| l.iter().any(|x| x == n)), "{l:?}");
        let l = labels("esx12/client.lua", FileSide::Client, "local c = GetEntityCoords(PlayerPedId())\nprint(c.$)\n");
        assert!(["x", "y", "z"].iter().all(|n| l.iter().any(|x| x == n)), "{l:?}");
        let typed = "---@param p xPlayer\nlocal function g(p)\n    p.$\nend\n";
        assert_eq!(labels("esx13/functions.lua", FileSide::Server, typed), ["getAccounts", "job", "name"]);
        let h = hover("esx13/functions.lua", FileSide::Server, "---@param p xPlayer\nlocal function g($p)\nend\n");
        assert!(h.contains("(parameter) p: xPlayer"), "{h}");
        let h = hover("esx13/functions.lua", FileSide::Server, "---@param p xPlayer\nlocal function g(p)\n    p.getAcc$ounts()\nend\n");
        assert!(h.contains("function getAccounts(minimal?: boolean):table"), "{h}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn type_guards_of_other_files() {
        let root = std::env::temp_dir().join(format!("cfx-guards-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "g/fxmanifest.lua", "shared_script 'util.lua'
server_script 'server.lua'
");
        write(&root, "g/util.lua", "function IsFiniteNumber(v)
    return type(v) == 'number' and v == v and v ~= math.huge
end
function Loud(v)
    print(v)
    return type(v) == 'number'
end
");
        let src = "local a = tonumber('5')
if not IsFiniteNumber(a) or a < 0 then print(1) end
local b = tonumber('6')
if IsFiniteNumber(b) then print(b + 1) end
local c = tonumber('7')
if Loud(c) then print(c + 2) end
";
        write(&root, "g/server.lua", src);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("g/server.lua");
        let p = crate::parse(src);
        let n = crate::names(&p, src);
        let config = crate::lint::LintConfig { strict: true, ..Default::default() };
        let found: Vec<String> = crate::workspace::lint_file(&ws, &file, &p, src, &n, &config).iter().filter(|l| l.code == "need-check-nil").map(|l| src[l.range].to_string()).collect();
        // `Loud` does more than return a test: no guard.
        assert_eq!(found, ["c"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn misspelt_state_keys() {
        let root = std::env::temp_dir().join(format!("cfx-statekeys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "a/fxmanifest.lua", "server_script 'server.lua'
");
        write(&root, "a/server.lua", "Entity(1).state:set('fuelLevel', 1, true)
Player(1).state.isDead = false
GlobalState.weather = 'x'
AddStateBagChangeHandler('carKey', nil, print)
local state = Player(1).state
state:set('armour', 100, true)
local bag = Entity(5).state
bag.lockedOn = true
local veh = { state = {} }
veh.state.doorsLocked = true
Player(2).state.armor = 1
GlobalState.lockedOm = 1
GlobalState.doorLocked = 1
GlobalState.radioOm = 1
Player(2).state.stamina = 1
Player(3).state.staminb += 1
Player(2).state.oxygen = 1
SetStateBagValue('player:1', 'oxygem', '', 0, true)
Entity(9).state.engineOm = 1
Player(9).state.status_hungar = 1
Entity(9).state.lightsOm = 1
Player(9).state.hasBat = 1
GlobalState.vehicleLocked = true
");
        // What is no state bag writes no key and leaves the rule on: a table
        // named `...State`, a `:set` with no flag, a JavaScript `Map`, scripts
        // that cannot be read.
        write(&root, "c/fxmanifest.lua", "server_scripts { 'server.lua', 'server.js', 'Server.net.dll' }
client_scripts { 'client/*.js' }
");
        write(&root, "c/server.lua", "local PlayerState = {}
PlayerState[id] = true
cache:set(k, v)
local state = {}
state[src] = true
print('vehicleLocker')
");
        write(&root, "c/server.js", "const state = new Map();
state.set(id, 1);
");
        // Keys a JavaScript script sets count too.
        write(&root, "js/fxmanifest.lua", "server_script 'server.js'
");
        write(&root, "js/server.js", "Player(1).state.set('cuffed', true, true);
GlobalState.radioOn = true;
");
        write(&root, "b/fxmanifest.lua", "client_script 'client.lua'
");
        let src = "print(Entity(2).state.fuelLevle, LocalPlayer.state.isdead, GlobalState.weather, GlobalState['wether'], LocalPlayer.state.carKeys, Entity(3).state.fuelLevel)
print(Entity(4).state.speed2, LocalPlayer.state.is_dead, LocalPlayer.state.isDaed)
print(LocalPlayer.state.armour, Entity(6).state.lockedOn, Entity(7).state.doorsLocked, LocalPlayer.state.cuffed, GlobalState.radioOn, LocalPlayer.state.cuffd)
print(LocalPlayer.state.staminb, LocalPlayer.state.oxygem, Entity(8).state.entity)
print(Entity(3).state.engineOn, LocalPlayer.state.status_hunger, Entity(3).state.lightsOn, LocalPlayer.state.hasBag, GlobalState.vehicleLocker)
";
        write(&root, "b/client.lua", src);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("b/client.lua");
        let p = crate::parse(src);
        let n = crate::names(&p, src);
        let found: Vec<&str> = crate::workspace::lint_file(&ws, &file, &p, src, &n, &crate::lint::LintConfig::default())
            .iter()
            .filter(|l| l.code == "fivem/unknown-state-key")
            .map(|l| &src[l.range])
            .collect();
        assert_eq!(found, ["fuelLevle", "'wether'", "carKeys", "isDaed", "cuffd", "engineOn", "status_hunger", "lightsOn", "hasBag", "vehicleLocker"]);
        // A key set by a name (`bag:set(name, ...)`) is one of the strings
        // the writing resource holds, on that kind of bag only.
        let rescan = |extra: &str| {
            write(&root, "a/extra.lua", extra);
            write(&root, "a/fxmanifest.lua", "server_scripts { 'server.lua', 'extra.lua' }
");
            let ws = Workspace::scan(std::slice::from_ref(&root));
            let lints = crate::workspace::lint_file(&ws, &file, &p, src, &n, &crate::lint::LintConfig::default());
            lints.iter().filter(|l| l.code == "fivem/unknown-state-key").map(|l| src[l.range].to_string()).collect::<Vec<_>>()
        };
        assert_eq!(rescan("Entity(1).state:set(name, 1, true)
"), ["fuelLevle", "'wether'", "carKeys", "isDaed", "cuffd", "engineOn", "status_hunger", "lightsOn", "hasBag", "vehicleLocker"]);
        assert_eq!(rescan("local KEY = 'fuelLevle'
Entity(1).state:set(KEY, 1, true)
local names = { a = 'isDaed' }
local state = Player(src).state
state[names[k]] = amount
print('wether')
"), ["'wether'", "carKeys", "cuffd", "engineOn", "status_hunger", "lightsOn", "hasBag", "vehicleLocker"]);
        // A name another resource passes (an event's argument), a key built
        // from a literal start, a bag held in a variable or reached through a
        // nested call in JavaScript.
        write(&root, "setter/fxmanifest.lua", "server_script 'server.lua'
");
        write(&root, "setter/server.lua", "RegisterNetEvent('setter:set', function(k, v) Player(source).state:set(k, v, true) end)
");
        write(&root, "rd/fxmanifest.lua", "client_script 'client.lua'
");
        write(&root, "rd/client.lua", "TriggerServerEvent('setter:set', 'hasBag', true)
");
        write(&root, "jsn/fxmanifest.lua", "server_script 'server.js'
");
        write(&root, "jsn/server.js", "const KEYS = ['lightsOn'];
Entity(NetworkGetEntityFromNetworkId(netId)).state.set(KEYS[i], true, true);
");
        assert_eq!(rescan("local KEYS = { 'engineOn' }
local ent = Entity(5)
ent.state:set(KEYS[1], true, true)
Player(1).state['status_' .. n] = 1
local function put(ent, k) ent.state:set(k, 1, true) end
put(nil, 'wether')
"), ["fuelLevle", "carKeys", "isDaed", "cuffd"]);
        // A name held only by a JavaScript script that writes no key itself,
        // or only as a long string.
        write(&root, "rd/fxmanifest.lua", "client_scripts { 'client.lua', 'client.js' }
");
        write(&root, "rd/client.js", "emitNet('setter:set', 'isDaed', true);
");
        write(&root, "rd/client.lua", "TriggerServerEvent('setter:set', 'hasBag', true)
local LONG = { [[cuffd]] }
");
        assert_eq!(rescan("local KEYS = { 'engineOn' }
local ent = Entity(5)
ent.state:set(KEYS[1], true, true)
Player(1).state['status_' .. n] = 1
local function put(ent, k) ent.state:set(k, 1, true) end
put(nil, 'wether')
"), ["fuelLevle", "carKeys"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn closed_table_fields_once() {
        let root = std::env::temp_dir().join(format!("cfx-closedonce-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "r/fxmanifest.lua", "server_script 'a.lua'
");
        let src = "local Cfg = { shops = { items = 1, price = 2 }, jobs = 2 }
print(Cfg.shopz, Cfg.jobs, Cfg.shops.itmes)
";
        write(&root, "r/a.lua", src);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("r/a.lua");
        let p = crate::parse(src);
        let n = crate::names(&p, src);
        let found = |config: &crate::lint::LintConfig| {
            crate::workspace::lint_file(&ws, &file, &p, src, &n, config).iter().filter(|l| l.code == "undefined-field").map(|l| src[l.range].to_string()).collect::<Vec<_>>()
        };
        assert_eq!(found(&crate::lint::LintConfig::default()), ["shopz", "itmes"]);
        // With `cfx.strict` the file's pass reports `shopz` (the table is
        // closed), the workspace's the nested `itmes`: each once.
        assert_eq!(found(&crate::lint::LintConfig { strict: true, ..Default::default() }), ["shopz", "itmes"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn misspelt_sql_columns() {
        let root = std::env::temp_dir().join(format!("cfx-sqlcols-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "db/fxmanifest.lua", "server_script 'server.lua'
");
        write(&root, "db/install.sql", "CREATE TABLE `shops` (`id` INT NOT NULL, `name` VARCHAR(50) NOT NULL, `price` INT NOT NULL, `slot1` INT NULL, PRIMARY KEY (`id`));
");
        // A column another file adds when the server starts, and the names
        // `CHANGE` gives in a `.sql` file.
        write(&root, "db/migrate.lua", "MySQL.query([[Alter Table shops ADD COLUMN IF NOT EXISTS `prices` LONGTEXT]])
");
        write(&root, "db/fxmanifest.lua", "server_scripts { 'migrate.lua', 'server.lua' }
");
        write(&root, "db/update.sql", "ALTER TABLE shops CHANGE name names VARCHAR(50);
");
        let src = "MySQL.insert.await('INSERT INTO shops (name, prise) VALUES (?, ?)', { 'a', 1 })
MySQL.update.await('UPDATE shops SET price = ?, slot2 = ? WHERE nmae = ?', { 1, 2, 'a' })
MySQL.query.await('SELECT id, owner FROM shops WHERE id = ?', { 1 })
MySQL.query.await('SELECT prise FROM unknown_table', {})
MySQL.query.await('SELECT prices, names FROM shops WHERE nmae = ?', { 1 })
";
        write(&root, "db/server.lua", src);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("db/server.lua");
        let p = crate::parse(src);
        let n = crate::names(&p, src);
        let found: Vec<&str> = crate::workspace::lint_file(&ws, &file, &p, src, &n, &crate::lint::LintConfig::default())
            .iter()
            .filter(|l| l.code == "fivem/unknown-column")
            .map(|l| &src[l.range])
            .collect();
        // `slot2`: a trailing number only; `owner`: no column near it;
        // `prices` (added at run time) and `names` (`CHANGE`) are columns.
        assert_eq!(found, ["prise", "nmae", "nmae"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn database_rows_from_sql_files() {
        let root = std::env::temp_dir().join(format!("cfx-sqlrows-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "db/fxmanifest.lua", "server_script 'server.lua'\n");
        write(&root, "db/install.sql", "CREATE TABLE IF NOT EXISTS `shop_items` (\n  `name` VARCHAR(50) NOT NULL,\n  `price` DECIMAL(10,2) NOT NULL,\n  `stock` INT NULL,\n  `added` DATETIME NOT NULL,\n  PRIMARY KEY (`name`)\n);\nCREATE TABLE `wide` (`c1` INT, `c2` INT, `c3` INT, `c4` INT, `c5` INT, `c6` INT, `c7` INT, `c8` INT, `c9` INT, `last one` INT NOT NULL);\n");
        let src = "local all = MySQL.single.await('SELECT * FROM shop_items WHERE name = ?', { 'a' })\nlocal some = MySQL.single.await('SELECT name, stock AS left, COUNT(*) AS n FROM shop_items', {})\nlocal other = MySQL.single.await('SELECT a FROM unknown_table', {})\nlocal joined = MySQL.single.await('SELECT s.name FROM shop_items s JOIN x ON 1', {})\nlocal nowhere = MySQL.single.await('SELECT * FROM players', {})\nlocal wide = MySQL.single.await('SELECT * FROM wide', {})\nprint(wide.c1, wide.zz)\nlocal rows = MySQL.query.await('SELECT * FROM shop_items', {})\nlocal first = rows[1]\nfor _, r in ipairs(rows) do print(r.price) end\n";
        write(&root, "db/server.lua", src);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let server = root.join("db/server.lua");
        let view_in = |ws: &Workspace, n: &str| ws.api_members(&server, None, &local(&server, n), &[]).into_iter().map(|i| format!("{} {}", i.name, i.ty.unwrap_or_default())).collect::<Vec<_>>();
        let view = |n: &str| view_in(&ws, n);
        assert_eq!(view("all"), ["added number", "name string", "price string", "stock number?"]);
        assert_eq!(view("some"), ["left number?", "n any", "name string"]);
        assert_eq!(view("other"), ["a any"]);
        assert!(view("joined").is_empty());
        assert!(view("nowhere").is_empty());
        assert!(ws.type_views(&server, None, &local(&server, "nowhere")).is_empty());
        assert_eq!(ws.type_views(&server, None, &local(&server, "other")), ["{ a: any }"]);
        let d = ws.api_members(&server, None, &local(&server, "all"), &[]);
        assert_eq!(d.iter().find(|i| i.name == "price").unwrap().doc, "`shop_items`.`price`");
        // The editor: `row.` completes the columns; hovers read well.
        let text = format!("{src}print(all.)
print(all.price)
all.note = 'sold out'
for _, row in ipairs(MySQL.query.await('SELECT * FROM shop_items', {{}})) do print(row.price, row.zzz) end
");
        let p = crate::parse(&text);
        let n = crate::names(&p, &text);
        let cx = || crate::FileCtx { game: crate::library::Game::Gta5, bridge: Default::default(), side: FileSide::Server, ws: Some((&ws, &server)) };
        let o = crate::TextSize::from((text.find("all.)").unwrap() + 4) as u32);
        let mut labels: Vec<String> = crate::complete(&p, &n, &text, o, cx()).map(|c| c.items).unwrap_or_default().into_iter().map(|i| i.label).collect();
        labels.sort();
        assert_eq!(labels, ["added", "name", "note", "price", "stock"]);
        let hover = |at: usize| crate::hover(&p, &n, &text, crate::TextSize::from(at as u32), cx()).map(|h| h.markdown).unwrap_or_default();
        assert!(hover(text.find("all.price").unwrap() + 5).contains("(field) price: string"));
        let h = hover(text.find("local all").unwrap() + 7);
        assert!(h.contains("local all: { name: string, price: string, stock: number?, added: number }"), "{h}");
        // The columns typed (not the ones the file reads, as unknown), and
        // a field the file writes on the row too.
        assert!(!h.contains("unknown") && h.contains("price: string") && h.contains("note: string"), "{h}");
        // Each row of a query the loop walks.
        let h = hover(text.find("row in").unwrap() + 1);
        assert!(h.contains("price: string") && !h.contains("price: unknown"), "{h}");
        // A table of more columns than the type line shows, one with a space.
        let h = hover(text.find("local wide").unwrap() + 7);
        assert!(h.contains("c9?: number") && h.contains("last one: number") && !h.contains("c1: unknown"), "{h}");
        // A row reached through the list: as completion lists it.
        for at in [text.find("local first").unwrap() + 7, text.find("_, r in").unwrap() + 3] {
            let h = hover(at);
            assert!(h.contains("price: string") && h.contains("added: number") && !h.contains("unknown"), "{h}");
        }
        // Item lists read again (a plugin's): the tables stay.
        let mut ws = ws;
        ws.reread_user_lists();
        assert_eq!(view_in(&ws, "all").len(), 4);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn database_scalars() {
        let root = std::env::temp_dir().join(format!("cfx-sqlscalar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "db/fxmanifest.lua", "server_script 'server.lua'
");
        write(&root, "db/install.sql", "CREATE TABLE IF NOT EXISTS `shop_items` (
  `name` VARCHAR(50) NOT NULL,
  `price` DECIMAL(10,2) NOT NULL,
  `stock` INT NULL,
  PRIMARY KEY (`name`)
);
");
        let src = "local price = MySQL.scalar.await('SELECT price FROM shop_items WHERE name = ?', { 'a' })
local stock = MySQL.scalar.await('SELECT `stock` FROM shop_items', {})
local n = MySQL.scalar.await('SELECT COUNT(*) FROM shop_items', {})
local other = MySQL.scalar.await('SELECT a FROM unknown_table', {})
local all = MySQL.scalar.await('SELECT * FROM shop_items', {})
print(price:upper())
if price then print(price:upper()) end
print(n + 1)
print(other:upper())
local by = MySQL.scalar.await('SELECT COUNT(*) FROM shop_items GROUP BY stock', {})
print(by + 1)
---@class Dummy
if stock then print(stock:upper()) end
";
        write(&root, "db/server.lua", src);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let server = root.join("db/server.lua");
        let views = |n: &str| ws.type_views(&server, None, &local(&server, n));
        assert_eq!(views("price"), ["string"]);
        assert_eq!(views("stock"), ["number?"]);
        assert_eq!(views("n"), ["number"]);
        // `*` names no column: any value (the first column's type is not read).
        assert_eq!(views("all"), ["any"]);
        // With `cfx.strict`: no row gives nil, unless the query selects aggregates only.
        let p = crate::parse(src);
        let names = crate::names(&p, src);
        let nil_lines = |config: &crate::lint::LintConfig| -> Vec<usize> {
            crate::workspace::lint_file(&ws, &server, &p, src, &names, config)
                .into_iter()
                .filter(|l| l.code == "need-check-nil")
                .map(|l| src[..usize::from(l.range.start())].matches('\n').count() + 1)
                .collect()
        };
        assert!(nil_lines(&crate::lint::LintConfig::default()).is_empty());
        let strict = crate::lint::LintConfig { strict: true, ..Default::default() };
        assert_eq!(nil_lines(&strict), [6]);
        // The other rules see the column's type too.
        let fields: Vec<&str> = crate::workspace::lint_file(&ws, &server, &p, src, &names, &strict).into_iter().filter(|l| l.code == "undefined-field").map(|l| &src[l.range]).collect();
        assert_eq!(fields, ["upper"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `SELECT 1 FROM ...` (an existence check) gives an integer, a
    /// transaction whether it was committed.
    #[test]
    fn database_constant_scalars_and_transactions() {
        let root = std::env::temp_dir().join(format!("cfx-sqlconst-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "db/fxmanifest.lua", "server_script 'server.lua'\n");
        let src = "---@type string\nlocal one = MySQL.scalar.await('SELECT 1 FROM t WHERE a = ? LIMIT 1', { 1 })\n---@type string\nlocal ok = MySQL.transaction.await({ { query = 'DELETE FROM t' } })\nprint(one, ok)\n";
        write(&root, "db/server.lua", src);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let server = root.join("db/server.lua");
        let p = crate::parse(src);
        let names = crate::names(&p, src);
        let strict = crate::lint::LintConfig { strict: true, ..Default::default() };
        let found: Vec<String> = crate::workspace::lint_file(&ws, &server, &p, src, &names, &strict)
            .into_iter()
            .filter(|l| l.code == "assign-type-mismatch")
            .map(|l| l.message)
            .collect();
        assert_eq!(found, ["Cannot assign `integer?` to `string`.", "Cannot assign `boolean` to `string`."]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn unknown_events() {
        let root = std::env::temp_dir().join(format!("cfx-unknownev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_script 'c.lua'\nserver_script 's.lua'\n");
        write(&root, "app/c.lua", "RegisterNetEvent('app:openShop', function() end)\nRegisterNetEvent('app:Ready')\nAddEventHandler('app:Ready', function() end)\n");
        let text = "TriggerClientEvent('app:OpenShop', -1)\nTriggerClientEvent('\"app:openShop', -1)\nTriggerClientEvent('app:openShop', -1)\nTriggerEvent('app:onReady')\nTriggerEvent('app:READY')\nTriggerEvent('app:nothing')\nlocal TriggerEvent = print\nTriggerEvent('app:ready')\n";
        write(&root, "app/s.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/s.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<(usize, String)> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "fivem/unknown-event")
            .map(|l| (text[..usize::from(l.range.start())].matches('\n').count() + 1, l.message))
            .collect();
        assert_eq!(found.iter().map(|f| f.0).collect::<Vec<_>>(), [1, 2, 5], "{found:?}");
        assert!(found[0].1.contains("`app:openShop` has one (event names are case-sensitive)"), "{}", found[0].1);
        assert!(found[1].1.contains("without the quotes"), "{}", found[1].1);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn database_row_lists() {
        let root = std::env::temp_dir().join(format!("cfx-sqllists-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "db/fxmanifest.lua", "server_script 'server.lua'\n");
        write(&root, "db/install.sql", "CREATE TABLE `shop_items` (`name` VARCHAR(50) NOT NULL, `price` DECIMAL(10,2) NOT NULL, PRIMARY KEY (`name`));\n");
        let text = "RegisterNetEvent('x', function()\n    local rows = MySQL.query.await('SELECT name, price FROM shop_items', {})\n    for _, row in ipairs(rows) do\n        print(row.A)\n    end\n    print(rows[1].B)\n    local first = rows[1]\n    print(first.C)\n    print(rows.D)\n    for k, v in pairs(rows) do print(v.E, k) end\nend)\n";
        write(&root, "db/server.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let server = root.join("db/server.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let cx = || crate::FileCtx { game: crate::library::Game::Gta5, bridge: Default::default(), side: FileSide::Server, ws: Some((&ws, &server)) };
        let labels = |mark: &str| {
            let o = crate::TextSize::from(text.find(mark).unwrap() as u32);
            let mut l: Vec<String> = crate::complete(&p, &n, text, o, cx()).map(|c| c.items).unwrap_or_default().into_iter().map(|i| i.label).collect();
            l.sort();
            l
        };
        for mark in ["A)", "B)", "C)", "E,"] {
            assert_eq!(labels(mark), ["name", "price"], "{mark}");
        }
        assert!(!labels("D)").iter().any(|l| l == "[]"));
        let hover = |at: usize| crate::hover(&p, &n, text, crate::TextSize::from(at as u32), cx()).map(|h| h.markdown).unwrap_or_default();
        let h = hover(text.find("local rows").unwrap() + 7);
        assert!(h.contains("local rows: { name: string, price: string }[]"), "{h}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn manifest_against_the_disk() {
        let root = std::env::temp_dir().join(format!("cfx-manifest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "shared_script 'init.lua'\n");
        write(&root, "lib/init.lua", "X = 1\n");
        let manifest = "client_scripts { 'client/main.lua', 'client/Gone.lua', 'client/*.lua' }\nserver_script 'Server/main.lua'\nshared_scripts { '@lib/init.lua', '@lib/missing.lua', '@elsewhere/a.lua' }\nfiles { 'html/*.png', 'html/index.html', 'node_modules/pkg/index.js', 'node_modules/**/*.js', 'node_modules/gone.js' }\nui_page 'https://example.com/'\ndata_file 'VEHICLE_METADATA_FILE' 'data/vehicles.meta'\ndata_file 'HANDLING_FILE' 'data/handling.meta'\ndata_file 'CARCOLS_FILE' 'data/**/carcols.meta'\ndata_file 'DLC_ITYP_REQUEST' 'stream/props.ytyp'\ndata_file 'AUDIO_WAVEPACK' 'audio/sfx'\n";
        write(&root, "app/fxmanifest.lua", manifest);
        write(&root, "app/data/vehicles.meta", "<CVehicleModelInfo__InitDataList />\n");
        write(&root, "app/client/main.lua", "print(X)\n");
        write(&root, "app/server/main.lua", "print(X)\n");
        write(&root, "app/html/index.html", "<p></p>\n");
        write(&root, "app/node_modules/pkg/index.js", "\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/fxmanifest.lua");
        let p = crate::parse(manifest);
        let n = crate::names(&p, manifest);
        let found: Vec<(&str, &str)> = crate::workspace::lint_file(&ws, &path, &p, manifest, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .map(|l| (l.code, &manifest[l.range]))
            .collect();
        assert_eq!(
            found,
            [
                ("fivem/manifest-missing-file", "'client/Gone.lua'"),
                ("fivem/manifest-path-case", "'Server/main.lua'"),
                ("fivem/manifest-missing-import", "'@lib/missing.lua'"),
                ("fivem/manifest-no-match", "'html/*.png'"),
                ("fivem/manifest-missing-file", "'node_modules/gone.js'"),
                // Data files whose type names a file; a `.ytyp` request names a
                // streamed file and a wave pack a folder, so those are not looked up.
                ("fivem/manifest-missing-file", "'data/handling.meta'"),
                ("fivem/manifest-no-match", "'data/**/carcols.meta'"),
            ]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn frameworks_from_the_workspace() {
        let root = std::env::temp_dir().join(format!("cfx-api-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "mycore/fxmanifest.lua", "server_scripts { 'server/main.lua', 'server/functions.lua' }\nclient_script 'client/main.lua'\n");
        write(&root, "mycore/server/main.lua", "Core = {}\nCore.Functions = {}\nCore.Players = {}\nexports('GetCoreObject', function() return Core end)\n");
        write(
            &root,
            "mycore/server/functions.lua",
            "---Gets a player.\nfunction Core.Functions.GetPlayer(source) return Core.Players[source] end\n---@deprecated use GetPlayer\nfunction Core.Functions.OldGet(id) end\nfor name, fn in pairs(Core.Functions) do exports(name, fn) end\n",
        );
        write(&root, "mycore/client/main.lua", "exports('ClientOnly', function(a) end)\n");
        write(
            &root,
            "newcore/fxmanifest.lua",
            "server_script 'bridge/main.lua'\nfiles { 'bridge/export.lua', 'bridge/functions.lua' }\nprovide 'oldcore'\n",
        );
        write(
            &root,
            "newcore/bridge/export.lua",
            "return function(name, cb)\n  AddEventHandler(('__cfx_export_oldcore_%s'):format(name), function(set) set(cb) end)\nend\n",
        );
        write(&root, "newcore/bridge/functions.lua", "local functions = {}\n---@deprecated use lib.notify\nfunction functions.Notify(text) end\nreturn functions\n");
        write(
            &root,
            "newcore/bridge/main.lua",
            "local compat = {}\ncompat.Functions = require 'bridge.functions'\nlocal createExport = require 'bridge.export'\ncreateExport('GetCoreObject', function() return compat end)\n",
        );
        write(&root, "oxl/fxmanifest.lua", "shared_script 'resource/init.lua'\nfiles { 'init.lua', 'imports/**' }\n");
        write(&root, "oxl/init.lua", "lib = setmetatable({ name = 'oxl' }, {})\n");
        write(&root, "oxl/imports/notify/client.lua", "---Shows a notification.\nfunction lib.notify(data) end\nreturn lib.notify\n");
        write(&root, "oxl/imports/callback/server.lua", "lib.callback = {}\nfunction lib.callback.register(name, cb) end\n");
        write(&root, "app/fxmanifest.lua", "shared_script '@oxl/init.lua'\nclient_script 'client.lua'\nserver_script 'server.lua'\n");
        write(&root, "app/client.lua", "lib.notify({})\n");
        write(&root, "app/server.lua", "local C = exports.mycore:GetCoreObject()\nlocal Q = exports['oldcore']:GetCoreObject()\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let server = root.join("app/server.lua");
        let client = root.join("app/client.lua");

        let f = ws.api_members(&server, None, &local(&server, "C"), &["Functions".into()]);
        assert_eq!(names(&f), ["GetPlayer", "OldGet"]);
        assert_eq!(f[0].params.as_deref(), Some(&["source".to_string()][..]));
        assert_eq!(f[0].doc, "Gets a player.");
        assert_eq!(f[1].deprecated(), Some("use GetPlayer"));
        let core = ws.api_members(&server, None, &local(&server, "C"), &[]);
        assert_eq!(names(&core), ["Functions", "Players"]);

        let e = ws.exports_on("mycore", FileSide::Server).unwrap();
        assert_eq!(names(&e.items), ["GetCoreObject", "GetPlayer", "OldGet"]);
        assert_eq!(names(&e.other_side), ["ClientOnly"]);
        assert!(e.complete);

        let e = ws.exports_on("oldcore", FileSide::Server).unwrap();
        assert_eq!(e.resource, "newcore");
        assert_eq!(names(&e.items), ["GetCoreObject"]);
        let q = ws.api_members(&server, None, &local(&server, "Q"), &["Functions".into()]);
        assert_eq!(names(&q), ["Notify"]);
        assert_eq!(q[0].deprecated(), Some("use lib.notify"));

        let lib = Ref::Global("lib".into());
        let c = ws.api_members(&client, None, &lib, &[]);
        assert!(names(&c).contains(&"notify") && !names(&c).contains(&"callback"), "{:?}", names(&c));
        let n = c.iter().find(|i| i.name == "notify").unwrap();
        assert_eq!((n.params.as_deref(), n.doc.as_str()), (Some(&["data".to_string()][..]), "Shows a notification."));
        let s = ws.api_members(&server, None, &lib, &["callback".into()]);
        assert_eq!(names(&s), ["register"]);
        let item = ws.api_item(&server, None, &local(&server, "C"), &["Functions".into(), "GetPlayer".into()]).unwrap();
        assert!(item.location.unwrap().0.ends_with("functions.lua"));

        let s = ws.symbols("getpl", 10);
        assert_eq!((s[0].name.as_str(), s[0].container.as_str(), s[0].kind), ("GetPlayer", "Core.Functions", WsSymbolKind::Function), "{s:?}");
        assert!(ws.symbols("GetCoreObject", 10).iter().any(|s| s.kind == WsSymbolKind::Export && s.container == "exports.mycore"));
        assert!(ws.symbols("", 10).is_empty());
        let r = ws.export_resources();
        assert!(["mycore", "newcore", "oldcore"].iter().all(|n| r.contains(&n.to_string())), "{r:?}");
        assert!(ws.has_deprecated("OldGet") && ws.has_deprecated("Notify"));

        // The editor features over the same workspace, on unsaved text (`$`: cursor).
        let cx = crate::FileCtx { game: crate::library::Game::Gta5, bridge: Default::default(), side: FileSide::Server, ws: Some((&ws, &server)) };
        let doc = |t: &str| {
            let o = t.find('$').unwrap();
            let text = format!("local C = exports.mycore:GetCoreObject()\n{}", t.replacen('$', "", 1));
            let o = crate::TextSize::from((o + text.len() - t.len() + 1) as u32);
            (text, o)
        };
        let complete = |t: &str| {
            let (text, o) = doc(t);
            let p = crate::parse(&text);
            let n = crate::names(&p, &text);
            crate::complete(&p, &n, &text, o, cx).unwrap().items
        };
        let labels = |t: &str| complete(t).into_iter().map(|i| i.label).collect::<Vec<_>>();
        assert_eq!(labels("C.Functions.$"), ["GetPlayer", "OldGet"]);
        assert!(complete("C.Functions.$").iter().find(|i| i.label == "OldGet").unwrap().deprecated);
        let l = labels("exports.mycore:$");
        assert!(l.contains(&"GetPlayer".to_string()) && !l.contains(&"ClientOnly".to_string()), "{l:?}");
        assert_eq!(labels("exports['oldcore']:$"), ["GetCoreObject"]);
        let (text, o) = doc("C.Functions.GetPlayer(1, $");
        let (p, n) = (crate::parse(&text), crate::names(&crate::parse(&text), &text));
        let sig = crate::signature_help(&p, &n, &text, o, cx).unwrap();
        assert_eq!((sig.signatures[0].label.as_str(), sig.active_param), ("GetPlayer(source)", 1));
        let (text, o) = doc("C.Functions.GetPl$ayer(1)\nexports.mycore:GetCoreObject()");
        let p = crate::parse(&text);
        let n = crate::names(&p, &text);
        let h = crate::hover(&p, &n, &text, o, cx).unwrap();
        assert!(h.markdown.contains("function GetPlayer(source)") && h.markdown.contains("Gets a player.") && h.markdown.contains("mycore/server/functions.lua:2"), "{}", h.markdown);
        let (file, _) = crate::api_definition(&p, &n, &text, o, &ws, &server).unwrap();
        assert!(file.ends_with("functions.lua"));
        let o = crate::TextSize::from(text.rfind("GetCoreObject").unwrap() as u32);
        let h = crate::hover(&p, &n, &text, o, cx).unwrap();
        assert!(h.markdown.contains("exports['mycore']:GetCoreObject()"), "{}", h.markdown);

        // The workspace rules.
        let text = "local C = exports.mycore:GetCoreObject()\nC.Functions.OldGet(1)\nexports.mycore:GetPlayr(1)\nexports.mycore:ClientOnly()\nexports.oldcore:GetCoreObject()\nexports.newcore:GetCoreObject()\nexports.nowhere:Anything()\n";
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<(&str, &str, String)> = crate::workspace::lint_file(&ws, &server, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "deprecated" || l.code.contains("export"))
            .map(|l| (l.code, &text[l.range], l.message))
            .collect();
        let codes: Vec<(&str, &str)> = found.iter().map(|(c, t, _)| (*c, *t)).collect();
        // `newcore` registers its exports under `oldcore` only.
        assert_eq!(
            codes,
            [
                ("deprecated", "C.Functions.OldGet"),
                ("fivem/unknown-export", "GetPlayr"),
                ("fivem/export-wrong-side", "ClientOnly"),
                ("fivem/unknown-export", "GetCoreObject"),
            ],
            "{found:?}"
        );
        assert!(found[0].2.contains("use GetPlayer") && found[1].2.contains("Did you mean `GetPlayer`?"), "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A resource that registers exports through a name holding its own exports
    /// (`local core = exports['core']`, ai-core's bridge) builds its list once:
    /// the ask from inside the build sees none instead of starting it again.
    #[test]
    fn own_exports_read_while_registering() {
        let root = std::env::temp_dir().join(format!("cfx-ownexp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "core/fxmanifest.lua", "server_script 's.lua'
");
        let mut text = String::from("local core = exports['core']
");
        for i in 0..20 {
            text.push_str(&format!("core.registerExport('E{i}', function(a) end)
exports('D{i}', function(a) end)
"));
        }
        write(&root, "core/s.lua", &text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let q = Q::new(&ws, None);
        let raw = q.exports_raw("core").unwrap();
        let used = BUDGET - q.budget.get();
        assert!(used < 200, "budget used: {used}");
        assert!((0..20).all(|i| raw.1.iter().any(|m| m.name == format!("D{i}"))), "{:?}", raw.1.iter().map(|m| &m.name).collect::<Vec<_>>());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// What a resource deprecates for others is a hint inside it (ox_lib's
    /// `lib.vehicle`), still struck through; other resources get the warning.
    #[test]
    fn deprecated_inside_its_own_resource() {
        let root = std::env::temp_dir().join(format!("cfx-owndep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "shared_scripts { 'defs.lua', 'use.lua' }
");
        write(&root, "lib/defs.lua", "Lib = {}
---@deprecated
Lib.old = {}
---@deprecated
function OldThing() end
");
        let text = "local a = Lib.old
OldThing()
";
        write(&root, "lib/use.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<(&str, crate::lint::Severity)> = crate::workspace::lint_file(&ws, &root.join("lib/use.lua"), &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "deprecated")
            .map(|l| (&text[l.range], l.severity))
            .collect();
        assert_eq!(found, [("Lib.old", crate::lint::Severity::Hint), ("OldThing", crate::lint::Severity::Hint)]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A TypeScript resource's exports (`registerExport` with its twin, the
    /// parameters as written) reach Lua callers, and its events count as
    /// handled: no argument-count finding against a Lua handler.
    /// A TypeScript export's types reach Lua: an interface parameter as a
    /// table shape, a written return type, a function given by name; an
    /// `async` function's return is not followed, nor a type the export's file
    /// takes from a package (another file declares one of the same name), nor
    /// a value made by a call (`wrap(inner)` is not a signature).
    #[test]
    fn typescript_export_types() {
        let root = std::env::temp_dir().join(format!("cfx-ts-types-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "core/fxmanifest.lua", "server_script 'dist/server.js'\n");
        write(&root, "core/tsconfig.json", "{}");
        write(&root, "core/src/server/types.ts", "export interface Item { name: string; count: number }\nexport type Mode = 'add' | 'remove';\nexport interface Opts { a: number }\n");
        write(
            &root,
            "core/src/server/main.ts",
            "exports('Give', (src: number, item: Item, mode?: Mode) => true);\nexports('GetItem', (name: string): Item => ({ name, count: 1 }));\nexports('Later', async (n: number): Promise<Item> => ({ name: '', count: n }));\nfunction take(src: number, item: Item): boolean { return true }\nexports('Take', take);\n",
        );
        write(
            &root,
            "core/src/server/other.ts",
            "import { Opts } from '@lib/shared';\nimport type { Mode } from './types';\nexports('Configure', (o: Opts, m: Mode) => {});\nfunction inner(a: number) {}\nconst wrapped = wrap(inner);\nexports('Wrapped', wrapped);\n",
        );
        write(&root, "core/src/server/alias.ts", "import { type Mode as M } from './types';\nexports('Named', (m: M) => {});\n",
        );
        write(&root, "app/fxmanifest.lua", "server_script 's.lua'\n");
        let text = "exports.core:Give(1, { name = 'a', count = 1 }, 'add')
exports.core:Give(1, { name = 'a' }, 'add')
exports.core:Give(1, { name = 'a', count = 1 }, 'ad')
exports.core:Take(1, 'apple')
exports['core']:Take(2, 'pear')
local item = exports.core:GetItem('a')
print(item.nmae)
local later = exports.core:Later(1)
print(later.whatever)
---@param s string
local function needs(s) end
needs(exports.core:Take(1, { name = 'a', count = 1 }))
needs(exports.core:Later(1))
exports.core:Configure('loose', 'nope')
exports.core:Wrapped('x')
exports.core:Named('nope')
";
        write(&root, "app/s.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/s.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| !matches!(l.code, "unused-local" | "fivem/unknown-export"))
            .map(|l| format!("{} {} | {}", l.code, &text[l.range], l.message))
            .collect();
        assert_eq!(
            found,
            [
                "param-type-mismatch 'ad' | Cannot assign `'ad'` to parameter `('add'|'remove')?`.",
                "param-type-mismatch 'apple' | Cannot assign `string` to parameter `{ name: string, count: number }`.",
                "param-type-mismatch 'pear' | Cannot assign `string` to parameter `{ name: string, count: number }`.",
                "param-type-mismatch exports.core:Take(1, { name = 'a', count = 1 }) | Cannot assign `boolean` to parameter `string`.",
                "param-type-mismatch exports.core:Later(1) | Cannot assign `{ name: string, count: number }` to parameter `string`.",
                "param-type-mismatch 'nope' | Cannot assign `'nope'` to parameter `'add'|'remove'`.",
                "param-type-mismatch 'nope' | Cannot assign `'nope'` to parameter `'add'|'remove'`.",
            ],
            "{found:#?}"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn typescript_exports_and_events() {
        let root = std::env::temp_dir().join(format!("cfx-ts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "core/fxmanifest.lua", "client_script 'dist/client.js'
server_script 'dist/server.js'
");
        write(&root, "core/tsconfig.json", "{}");
        write(&root, "core/dist/server.js", "(()=>{var e=n=>exports(n,()=>1)})();
");
        write(
            &root,
            "core/resource/server/money.ts",
            "/** Adds money. */
registerExport(
  \"AddMoney\",
  (src: number, amount: number, reason?: string) => true,
);
onNet(\"core:pay\", (a: number) => {});
",
        );
        write(&root, "core/node_modules/x/index.ts", "registerExport('Hidden', () => 1);
");
        write(&root, "app/fxmanifest.lua", "client_script 'c.lua'
server_script 's.lua'
");
        write(&root, "app/s.lua", "RegisterNetEvent('core:pay', function(a) end)
");
        let text = "exports['core']:addMoney(1, 2)
TriggerServerEvent('core:pay', 1, 2, 3)
";
        write(&root, "app/c.lua", text);
        write(&root, "app/s2.lua", "");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let e = ws.exports_of(&root.join("app/s2.lua"), "core").unwrap();
        let mut names: Vec<&str> = e.items.iter().map(|i| i.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["AddMoney", "addMoney"]);
        assert!(!e.complete);
        let add = e.items.iter().find(|i| i.name == "AddMoney").unwrap();
        assert_eq!(add.params.as_deref(), Some(&["src".to_string(), "amount".into(), "reason".into()][..]));
        assert!(add.doc.contains("Adds money."), "{}", add.doc);
        let (path, _) = add.location.clone().unwrap();
        assert!(path.ends_with("money.ts"), "{path:?}");
        assert!(ws.event_names().iter().any(|(n, h, _)| n == "core:pay" && *h == 2));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<&str> = crate::workspace::lint_file(&ws, &root.join("app/c.lua"), &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/event-") || l.code.contains("export"))
            .map(|l| l.code)
            .collect();
        assert!(found.is_empty(), "{found:?}");
        // An edited, a new and a deleted TypeScript file are read again; a
        // file `index` skips changes nothing.
        let mut ws = ws;
        let money = root.join("core/resource/server/money.ts");
        std::fs::write(&money, "registerExport('Pay', (n: number) => 1);
").unwrap();
        assert!(ws.update_ts(&money));
        let names = |ws: &Workspace| {
            let mut v: Vec<String> = ws.exports_of(&root.join("app/s2.lua"), "core").unwrap().items.into_iter().map(|i| i.name).collect();
            v.sort();
            v
        };
        assert_eq!(names(&ws), ["Pay", "pay"]);
        assert!(!ws.event_names().iter().any(|(n, ..)| n == "core:pay" && ws.ts_events.contains(n)));
        let hidden = root.join("core/node_modules/x/index.ts");
        assert!(!ws.update_ts(&hidden));
        std::fs::remove_file(&money).unwrap();
        assert!(ws.remove(&money));
        assert!(names(&ws).is_empty());
        // The MCP server's refresh from the disk stamp sees TypeScript files too.
        let before = crate::workspace::stamp(std::slice::from_ref(&root));
        write(&root, "core/resource/client/x.ts", "registerExport('Show', () => 1);
");
        let after = crate::workspace::stamp(std::slice::from_ref(&root));
        ws.refresh(&before, &after);
        assert!(ws.exports_on("core", FileSide::Client).unwrap().items.iter().any(|i| i.name == "Show"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `---@class` on a global's assignment gives the global the class's
    /// `---@field`s in other files, whatever the value (`{}`, `setmetatable`)
    /// and with a `---@diagnostic` line in between (ai-lib's `aiLib`).
    #[test]
    fn class_on_global_assignment() {
        let root = std::env::temp_dir().join(format!("cfx-classglobal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "res/fxmanifest.lua", "shared_script 'defs.lua'\nclient_script 'use.lua'\n");
        write(
            &root,
            "res/defs.lua",
            "---@class A1\n---@field a fun(x: integer)\nA1 = {}\n\n---@class A2\n---@field a fun(x: integer)\n---@diagnostic disable-next-line: lowercase-global\nA2 = setmetatable({ side = 1 }, { __index = function() end })\n",
        );
        write(&root, "res/use.lua", "local x = 1\n");
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("res/use.lua");
        let text = std::fs::read_to_string(&file).unwrap();
        let of = |e: &str| ws.members_of_expression(&file, &text, e).unwrap_or_default();
        assert_eq!(names(&of("A1")), ["a"]);
        assert_eq!(names(&of("A2")), ["a", "side"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The arity rules beyond LuaLS: a parameter the body tests for nil is not
    /// required; a shadowed library function and a local assigned again are
    /// left alone.
    #[test]
    fn arity_beyond_luals() {
        let root = std::env::temp_dir().join(format!("cfx-arity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "lib/fxmanifest.lua", "shared_script 'l.lua'\n");
        write(&root, "lib/l.lua", "Lib = {}\nfunction Lib.one(a) end\n");
        write(&root, "app/fxmanifest.lua", "shared_scripts { '@lib/l.lua', 'a.lua', 's.lua' }\n");
        write(&root, "app/s.lua", "print = function() end\n");
        let text = "\
---@param key string
---@param subs table
local function t(key, subs)
    if not subs then return key end
    return key
end
t('a')
---@param a integer
---@param b integer
local function both(a, b) return a + b end
both(1)
both(1, 2, 3)
Lib.one(1, 2)
print(1, 2)
local ok, f = pcall(require, 'x')
if not ok then f = function() end end
f(1)
";
        write(&root, "app/a.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("app/a.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let lints = crate::workspace::lint_file(&ws, &file, &p, text, &n, &crate::lint::LintConfig::default());
        let got: Vec<(&str, &str)> = lints
            .iter()
            .filter(|l| l.code.ends_with("-parameter"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
        // `@lib/l.lua` in the manifest makes `Lib.one` part of the resource.
        assert_eq!(got, [("missing-parameter", "both(1)"), ("redundant-parameter", "3"), ("redundant-parameter", "2")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn exported_function_arity_in_its_own_module() {
        // A `.tlua` `export function f` is counted where its module calls it.
        let root = std::env::temp_dir().join(format!("cfx-ws-export-arity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_script 'a.lua'\n");
        let text = "export function one(a: integer) return a end\nprint(one(1, 2), one())\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("app/a.tlua");
        let p = crate::parse_dialect(text, true);
        let n = crate::names(&p, text);
        let lints = crate::workspace::lint_file(&ws, &file, &p, text, &n, &crate::lint::LintConfig::default());
        let got: Vec<(&str, &str)> = lints.iter().filter(|l| l.code.ends_with("-parameter")).map(|l| (l.code, &text[l.range])).collect();
        assert_eq!(got, [("redundant-parameter", "2"), ("missing-parameter", "one()")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn imported_function_arity() {
        // `import { one }` and `import * as m` call the module's function.
        let root = std::env::temp_dir().join(format!("cfx-ws-import-arity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_scripts { 'm.lua', 'a.lua' }\n");
        write(&root, "app/m.tlua", "export function one(a: integer): integer return a end\n");
        let text = "import { one } from './m'\nimport * as m from './m'\nprint(one(1, 2), one(), m.one(1, 2), m.one(), one(1))\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("app/a.tlua");
        let p = crate::parse_dialect(text, true);
        let n = crate::names(&p, text);
        let lints = crate::workspace::lint_file(&ws, &file, &p, text, &n, &crate::lint::LintConfig::default());
        let got: Vec<(&str, &str)> = lints.iter().filter(|l| l.code.ends_with("-parameter")).map(|l| (l.code, &text[l.range])).collect();
        assert_eq!(got, [("redundant-parameter", "2"), ("missing-parameter", "one()"), ("redundant-parameter", "2"), ("missing-parameter", "m.one()")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn imported_class_table_method_arity_is_the_same_by_both_imports() {
        // `import * as m` reads `m.T.f` as `import { T }` reads `T.f`: the
        // class's wider `---@field f fun(a, b?)` counts beside the body, as
        // LuaLS counts every definition; a third argument is still extra.
        let root = std::env::temp_dir().join(format!("cfx-ws-import-class-arity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "client_scripts { 'm.lua', 'a.lua' }\n");
        write(&root, "app/m.tlua", "---@class Tab23\n---@field f fun(a: integer, b?: integer): integer\nexport local T = {}\nfunction T.f(a: integer): integer return a end\n");
        let text = "import { T } from './m'\nimport * as m from './m'\nprint(T.f(1, 2), m.T.f(1, 2), T.f(1, 2, 3))\n";
        write(&root, "app/a.tlua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("app/a.tlua");
        let p = crate::parse_dialect(text, true);
        let n = crate::names(&p, text);
        let lints = crate::workspace::lint_file(&ws, &file, &p, text, &n, &crate::lint::LintConfig::default());
        let got: Vec<(&str, &str)> = lints.iter().filter(|l| l.code.ends_with("-parameter")).map(|l| (l.code, &text[l.range])).collect();
        assert_eq!(got, [("redundant-parameter", "3")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn declared_member_counts_beside_its_body() {
        // A `---@class` field and an interface member wider than the body,
        // in the file and from another; `self` of a `:` member counted.
        let root = std::env::temp_dir().join(format!("cfx-ws-member-arity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "server_scripts { 'a.lua', 'b.lua', 'c.lua' }\n");
        let a = "---@class Tab41\n---@field f fun(a: integer, b?: integer): integer\nTab41 = {}\n---@param a integer\n---@return integer\nfunction Tab41.f(a) return a end\nprint(Tab41.f(1, 2), Tab41.f(1, 2, 3))\n";
        write(&root, "app/a.lua", a);
        let b = "interface Tab42 { f: fun(a: integer, b?: integer): integer, m: fun(self: Tab42, a: integer, b?: integer) }\nTab42 = {} as Tab42\nfunction Tab42.f(a: integer): integer return a end\nfunction Tab42:m(a: integer) print(a) end\nprint(Tab42.f(1, 2), Tab42:m(1, 2), Tab42:m(1, 2, 3))\n";
        write(&root, "app/b.tlua", b);
        let c = "print(Tab41.f(1, 2), Tab42.f(1, 2), Tab42.f(1, 2, 3))\ninterface Tab43 { f?: fun(a: integer, b?: integer) }\nTab43 = {} as Tab43\nfunction Tab43.f(a: integer) print(a) end\nTab43.f(1, 2)\n";
        write(&root, "app/c.tlua", c);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let got = |file: &str, text: &str| -> Vec<(&'static str, String)> {
            let path = root.join("app").join(file);
            let p = crate::parse_file(&path, text);
            let n = crate::names(&p, text);
            crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
                .into_iter()
                .filter(|l| l.code.ends_with("-parameter"))
                .map(|l| (l.code, text[l.range].to_string()))
                .collect()
        };
        let r = |s: &str| ("redundant-parameter", s.to_string());
        assert_eq!(got("a.lua", a), [r("3")]);
        assert_eq!(got("b.tlua", b), [r("3")]);
        assert_eq!(got("c.tlua", c), [r("3")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn undefined_field_own_classes_only() {
        let root = std::env::temp_dir().join(format!("cfx-undef-field-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'a.lua', 'b.lua', 'c.lua' }\n");
        // Another file writes `Lib.state`; another declares `Shared` too.
        write(&root, "app/b.lua", "Lib.state = 1\n");
        write(&root, "app/c.lua", "---@class Shared\n---@field extra integer\n");
        let text = "---@class Lib\n---@field name string\nLib = {}\nfunction Lib:go() end\n\n---@class Shared\nlocal S = {}\n\n---@type Lib\nlocal l\n---@type Shared\nlocal s\nprint(l.name, l.state, l.missing, s.extra, s.other, S)\nl:go()\nl:gone()\n";
        write(&root, "app/a.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("app/a.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let lints = crate::workspace::lint_file(&ws, &file, &p, text, &n, &crate::lint::LintConfig::default());
        let got: Vec<&str> = lints.iter().filter(|l| l.code == "undefined-field").map(|l| &text[l.range]).collect();
        assert_eq!(got, ["missing", "gone"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn undefined_field_of_a_far_export_class_sees_its_written_members() {
        let root = std::env::temp_dir().join(format!("cfx-undef-far-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // `lib` is not named by `app`: its export's class is read from afar.
        write(&root, "lib/fxmanifest.lua", "server_script 'e.lua'\n");
        write(&root, "lib/e.lua", "---@class LibApi\n---@field listed fun(): string\nlocal Api = {}\n---@return string\nfunction Api.written() return '' end\nApi.listed = function() return '' end\n---@return LibApi\nlocal function get() return Api end\nexports('Api', get)\n");
        write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\n");
        let text = "local api = exports['lib']:Api()\nprint(api.listed(), api.written(), api.missing)\n";
        write(&root, "app/a.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("app/a.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let lints = crate::workspace::lint_file(&ws, &file, &p, text, &n, &crate::lint::LintConfig::default());
        let got: Vec<&str> = lints.iter().filter(|l| l.code == "undefined-field").map(|l| &text[l.range]).collect();
        assert_eq!(got, ["missing"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn private_and_protected_names() {
        let root = std::env::temp_dir().join(format!("cfx-docnames-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_script 'a.lua'\n");
        let text = "---@class A\n---@field _id_ number\n---@field _user number\n\n---@type A\nlocal t\nprint(t._id_, t._user)\n---@class B: A\nlocal t2\nprint(t2._id_, t2._user)\n";
        write(&root, "app/a.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("app/a.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let mut config = crate::lint::LintConfig::default();
        let invisible = |config: &crate::lint::LintConfig| -> Vec<&str> {
            crate::workspace::lint_file(&ws, &file, &p, text, &n, config).iter().filter(|l| l.code == "invisible").map(|l| &text[l.range]).collect()
        };
        assert!(invisible(&config).is_empty());
        config.private_names = vec!["_*_".into()];
        config.protected_names = vec!["_*".into()];
        // `t` is outside A: both hidden; in B (a subclass) only the private one.
        assert_eq!(invisible(&config), ["_id_", "_user", "_id_"]);
        // `Lua.doc.regengine` `lua`: Lua patterns, found anywhere in the name.
        // The globs read as Lua patterns: `_*_` finds a `_` in any name.
        config.lua_name_patterns = true;
        assert_eq!(invisible(&config), ["_id_", "_user", "_id_", "_user"]);
        // LuaLS's own case (test/diagnostics/invisible.lua).
        config.private_names = vec!["^_[%w_]*%w$".into()];
        config.protected_names = vec!["^_[%w_]*_$".into()];
        assert_eq!(invisible(&config), ["_id_", "_user", "_user"]);
        config.private_names = vec!["d_".into()];
        config.protected_names = vec![];
        assert_eq!(invisible(&config), ["_id_", "_id_"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn package_fields() {
        let root = std::env::temp_dir().join(format!("cfx-package-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'a.lua', 'b.lua' }
");
        // `---@field package`, a `---@package` above a field written on the
        // class, and a field named by `doc.packageName`.
        let a = "---@class A
---@field package id number
---@field name string
---@field _tag string
A = {}
---@package
A.count = 0
print(A.id)
";
        write(&root, "app/a.lua", a);
        let text = "---@type A
local t
print(t.id, t.name, t.count, t._tag)
";
        write(&root, "app/b.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let invisible = |file: &str, text: &str, config: &crate::lint::LintConfig| -> Vec<String> {
            let p = crate::parse(text);
            let n = crate::names(&p, text);
            crate::workspace::lint_file(&ws, &root.join(file), &p, text, &n, config).iter().filter(|l| l.code == "invisible").map(|l| text[l.range].to_string()).collect()
        };
        let mut config = crate::lint::LintConfig::default();
        assert_eq!(invisible("app/b.lua", text, &config), ["id", "count"]);
        // The declaring file may use them.
        assert!(invisible("app/a.lua", a, &config).is_empty());
        config.package_names = vec!["_*".into()];
        assert_eq!(invisible("app/b.lua", text, &config), ["id", "count", "_tag"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn private_names_on_table_fields() {
        let root = std::env::temp_dir().join(format!("cfx-docnames2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_script 'a.lua'\n");
        // A constructor field, a field written on the class, one written in a
        // method; `_Up` does not match `_u*` (case-sensitive, as LuaLS).
        let text = "---@class A\nlocal A = {\n    _id = 0,\n    _Up = 1,\n}\nA._count = 0\nfunction A:init() self._name = 'a' end\n\n---@type A\nlocal t\nprint(t._id, t._Up, t._count, t._name)\n";
        write(&root, "app/a.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("app/a.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let config = crate::lint::LintConfig { private_names: vec!["_i*".into(), "_c*".into(), "_n*".into(), "_u*".into()], ..Default::default() };
        let got: Vec<&str> =
            crate::workspace::lint_file(&ws, &file, &p, text, &n, &config).iter().filter(|l| l.code == "invisible").map(|l| &text[l.range]).collect();
        assert_eq!(got, ["_id", "_count", "_name"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn classes_from_dependencies_first() {
        // Two resources declare `Config`; `app` depends on `b`: `b`'s wins.
        let root = std::env::temp_dir().join(format!("cfx-scoped-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "a/fxmanifest.lua", "shared_script 'c.lua'\n");
        write(&root, "a/c.lua", "---@class Config\n---@field size string\nConfig = {}\n");
        write(&root, "b/fxmanifest.lua", "shared_script 'c.lua'\n");
        write(&root, "b/c.lua", "---@class Config\n---@field size integer\nConfig = {}\n");
        write(&root, "app/fxmanifest.lua", "dependency 'b'\nshared_script 'main.lua'\n");
        let text = "---@type Config\nlocal cfg\nlocal v = cfg.size\nprint(v)\n";
        write(&root, "app/main.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("app/main.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let v = n.decls.iter().position(|d| d.name == "v").unwrap();
        let overlay = crate::api::file_api_full(&p, text, &n);
        assert_eq!(ws.type_views(&file, Some(&overlay), &Ref::Local(v as u32)), ["integer"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// different-requires across the files of a resource; inject-field only on
    /// classes no other file declares.
    #[test]
    fn requires_and_injected_fields() {
        let root = std::env::temp_dir().join(format!("cfx-requires-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'a.lua', 'b.lua' }\nfiles { 'mod/*.lua' }\n");
        write(&root, "app/mod/util.lua", "return {}\n");
        write(&root, "app/b.lua", "local U = require 'mod.util'\nreturn U\n");
        let text = "local A = require 'mod/util'\nlocal B = require 'mod.util'\n---@class Box\n---@field size integer\nlocal Box = {}\nBox.kind = 1\n---@type Box\nlocal b\nb.size = 1\nb.kind = 2\nb.color = 3\nprint(A, B, b)\n";
        write(&root, "app/a.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("app/a.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let lints = crate::workspace::lint_file(&ws, &file, &p, text, &n, &crate::lint::LintConfig::default());
        let got: Vec<(&str, &str)> = lints.iter().filter(|l| matches!(l.code, "different-requires" | "inject-field")).map(|l| (l.code, &text[l.range])).collect();
        assert_eq!(got, [("different-requires", "'mod/util'"), ("inject-field", "color")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A global given a local declared with its own `---@type` is that type in
    /// the other files, even when the local or the global is written again
    /// (LuaLS); a global given a documented parameter is not, of a class or
    /// of a basic type.
    #[test]
    fn global_from_a_typed_local() {
        let root = std::env::temp_dir().join(format!("cfx-typed-local-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'a.lua', 'b.lua' }\n");
        write(
            &root,
            "app/a.lua",
            "---@class State\n---@field n integer\n---@type State\nlocal L = { n = 1 }\nGA = L\n---@type State\nlocal M = { n = 1 }\nM = { n = 2 }\nGM = M\nGT = L\nGT = {}\n---@param p State\nlocal function set(p) GP = p end\nset(L)\n---@param n integer\nlocal function setn(n) GN = n end\nsetn(1)\n",
        );
        let text = "GA.k = 1\nGM.k = 1\nGT.k = 1\nGP.k = 1\nlocal gn = GN\nprint(gn)\n";
        write(&root, "app/b.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("app/b.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let lines: Vec<usize> = crate::workspace::lint_file(&ws, &file, &p, text, &n, &crate::lint::LintConfig::default())
            .iter()
            .filter(|l| l.code == "inject-field")
            .map(|l| text[..usize::from(l.range.start())].matches('\n').count() + 1)
            .collect();
        assert_eq!(lines, [1, 2, 3]);
        // A documented `integer` parameter given to `GN` leaves it unknown too.
        let mut strict = crate::lint::LintConfig { strict: true, ..crate::lint::LintConfig::default() };
        strict.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        let unknown: Vec<&str> = crate::workspace::lint_file(&ws, &file, &p, text, &n, &strict).into_iter().filter(|l| l.code == "no-unknown").map(|l| &text[l.range]).collect();
        assert_eq!(unknown, ["gn"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A field written on a path of names (`Fw.P.zz = 1`) whose value a
    /// `---@type` gives is checked as a plain name's write, in its file and
    /// others; a path `---@class` gives is the class's own variable (LuaLS).
    #[test]
    fn nested_path_field_writes_are_checked() {
        let root = std::env::temp_dir().join(format!("cfx-nested-inject-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'a.lua', 'b.lua' }\n");
        let a = "---@class T4\n---@field k integer\n\nFw = {}\n---@type T4\nFw.P = { k = 1 }\nFw.P.zz = 1\n---@class Q4\nFw.Q = {}\nFw.Q.free = 1\nFw.P.k = 2\n";
        write(&root, "app/a.lua", a);
        let b = "Fw.P.yy = 2\nFw.Q.more = 1\n";
        write(&root, "app/b.lua", b);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let found = |name: &str, text: &str| -> Vec<String> {
            let file = root.join(name);
            let p = crate::parse(text);
            let n = crate::names(&p, text);
            crate::workspace::lint_file(&ws, &file, &p, text, &n, &crate::lint::LintConfig::default()).iter().filter(|l| l.code == "inject-field").map(|l| text[l.range].to_string()).collect()
        };
        assert_eq!(found("app/a.lua", a), ["zz"]);
        assert_eq!(found("app/b.lua", b), ["yy"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A global's field one file declares (`last = nil, ---@type L1`) and this
    /// file writes (`client.last = d`, `d: A1`) reads as both where no write
    /// of this file reaches the read: `A1|L1` (LuaLS), so `w` of `L1` is no
    /// injected field.
    #[test]
    fn field_written_here_and_declared_elsewhere() {
        let root = std::env::temp_dir().join(format!("cfx-field-both-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 't.lua', 'm.lua', 'a.lua' }\n");
        write(&root, "app/t.lua", "---@class A1\n---@field label string\n\n---@class L1 : A1\n---@field w boolean\n");
        write(&root, "app/m.lua", "OnX = 1\n\nclient = {\n    ui = false,\n    last = nil, ---@type L1\n}\n");
        let text = "---@param d A1\nfunction Send(d) client.last = d end\nfunction F() client.last.w = true end\nfunction H()\n    ---@type integer\n    local z = client.last\n    return z\nend\n";
        write(&root, "app/a.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("app/a.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let got: Vec<String> = crate::workspace::lint_file(&ws, &file, &p, text, &n, &crate::lint::LintConfig::default())
            .iter()
            .filter(|l| matches!(l.code, "inject-field" | "assign-type-mismatch"))
            .map(|l| l.message.clone())
            .collect();
        assert_eq!(got, ["Cannot assign `A1|L1` to `integer`."]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A doc block binds to what starts on the line after it, at any depth: a
    /// `---@param p` to the first function there with a parameter `p`, once
    /// (LuaLS `bindDocWithSources`); the types and `undefined-doc-param`
    /// agree. Each case is a LuaLS 3.19.2 result.
    #[test]
    fn doc_params_bind_the_next_line_s_functions() {
        let root = std::env::temp_dir().join(format!("cfx-doc-bind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src = "---@class Player\n---@field name string\n\nlocal Obj = {}\nfunction Obj.on(n, cb) return cb end\nfunction Obj:m(n, cb) return cb end\nlocal on = Obj.on\n\
    ---@param a Player\non('a', function(a) print(a.f_a) end)\n\
    ---@param b Player\non('b',\nfunction(b) print(b.f_b) end)\n\
    ---@param c Player\nlocal x = on('c',\nfunction(c) print(c.f_c) end)\n\
    ---@param d Player\non('d', function(q) on('e', function(d) print(d.f_d, q) end) end)\n\
    ---@param e Player\non('f', function(e) print(e.f_e1) end, function(e) print(e.f_e2) end)\n\
    ---@param g Player\nGX = on('g',\n    function(g) print(g.f_g) end)\n\
    ---@param k Player\nlocal mt = setmetatable({}, { __index = function(t, k) print(k.f_k, t) end })\n\
    local t = {\n    ---@param h Player\n    y = on('h', function(h) print(h.f_h) end),\n}\n\
    ---@param i Player\nObj:m('i', {\n    cb = function(i) print(i.f_i) end,\n})\n\
    ---@param j1 Player\n---@param j2 Player\nObj:m('j', function(j1) print(j1.f_j1) end, function(j2) print(j2.f_j2) end)\n\
    ---@param l Player\nif Obj:m('l', function(l) return l.f_l end) then print(1) end\n\
    ---@param n Player\non('n', function(z) return z end, function(n) return n.f_n end)\n\
    ---@param o Player\nreturn x, t, mt, on('o', function(o) print(o.f_o) end)\n";
        write(&root, "app/fxmanifest.lua", "client_script 'a.lua'\n");
        write(&root, "app/a.lua", src);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let (p, file) = (crate::parse(src), root.join("app").join("a.lua"));
        let n = crate::names(&p, src);
        let found = crate::workspace::lint_file(&ws, &file, &p, src, &n, &crate::lint::LintConfig::default());
        let named = |code: &str| {
            let mut v: Vec<&str> = found.iter().filter(|l| l.code == code).map(|l| &src[l.range]).collect();
            v.sort();
            v
        };
        assert_eq!(named("undefined-field"), ["f_a", "f_d", "f_e1", "f_h", "f_j1", "f_j2", "f_k", "f_l", "f_n", "f_o"]);
        assert_eq!(named("undefined-doc-param"), ["b", "c", "g", "i"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `---@class A` then `---@type B`: the variable is a `B`, read as one in
    /// its file and others (LuaLS: `a` is `A`'s field, so undefined on `B`).
    #[test]
    fn type_after_class_reads_the_type() {
        let root = std::env::temp_dir().join(format!("cfx-type-after-class-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'a.lua', 'b.lua' }\n");
        let a = "---@class B1\n---@field b integer\n\n---@class A1\n---@field a integer\n---@type B1\nlocal v = { b = 1 }\nprint(v.a, v.b, v.zz)\n---@class A2\n---@field a integer\n---@type B1\nGV = { b = 1 }\nprint(GV.a, GV.b, GV.zz)\nreturn v\n";
        let b = "print(GV.a, GV.b, GV.zz)\n";
        write(&root, "app/a.lua", a);
        write(&root, "app/b.lua", b);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let undefined = |name: &str, text: &str| -> Vec<String> {
            let (p, file) = (crate::parse(text), root.join("app").join(name));
            let n = crate::names(&p, text);
            crate::workspace::lint_file(&ws, &file, &p, text, &n, &crate::lint::LintConfig::default())
                .iter()
                .filter(|l| l.code == "undefined-field")
                .map(|l| format!("{}:{}", text[..usize::from(l.range.start())].matches('\n').count() + 1, &text[l.range]))
                .collect()
        };
        assert_eq!(undefined("a.lua", a), ["8:a", "8:zz", "13:a", "13:zz"]);
        assert_eq!(undefined("b.lua", b), ["1:a", "1:zz"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Stacked `---@class` lines: only the last binds the variable (LuaLS), so
    /// its functions are the last class's fields.
    #[test]
    fn stacked_classes_bind_the_last() {
        let root = std::env::temp_dir().join(format!("cfx-stacked-classes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_script 'a.lua'\n");
        let a = "---@class M1\n---@class M2\nM = {}\nfunction M.f(a) return a end\nlocal r = M.f(1)\nreturn r\n";
        write(&root, "app/a.lua", a);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let (p, file) = (crate::parse(a), root.join("app").join("a.lua"));
        let n = crate::names(&p, a);
        let found = crate::workspace::lint_file(&ws, &file, &p, a, &n, &crate::lint::LintConfig::default());
        assert!(found.iter().all(|l| l.code != "undefined-field"), "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `self` in `function M:m()` of another file than `---@class M` /
    /// `M = {}`: the class (LuaLS binds the global to it), so `self.f` and
    /// `self:g()` have their documented types.
    #[test]
    fn self_of_a_class_global_of_another_file() {
        let root = std::env::temp_dir().join(format!("cfx-self-class-global-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'a.lua', 'b.lua' }\n");
        let a = "---@class M\n---@field owner string\nM = {}\n---@return string[]\nfunction M:get() return {} end\n---@type boolean|nil\nM.ready = nil\n";
        let b = "function M:use()\n    ---@type integer\n    local w = self.owner\n    ---@type integer\n    local l = self:get()\n    ---@type integer\n    local r = M.ready\n    return w, l, r\nend\n";
        write(&root, "app/a.lua", a);
        write(&root, "app/b.lua", b);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let (p, file) = (crate::parse(b), root.join("app").join("b.lua"));
        let n = crate::names(&p, b);
        let found = crate::workspace::lint_file(&ws, &file, &p, b, &n, &crate::lint::LintConfig::default());
        let wrong: Vec<&str> = found.iter().filter(|l| l.code == "assign-type-mismatch").map(|l| &b[l.range]).collect();
        assert_eq!(wrong, ["w", "l", "r"], "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A method written in another file than its class (`---@class M` /
    /// `M = {}` in a.lua, `function M:size()` in b.lua) returns what its
    /// `---@return` lines say through a value of the class, both values of
    /// `---@return integer w, integer h`.
    #[test]
    fn method_of_a_class_of_another_file_returns_its_values() {
        let root = std::env::temp_dir().join(format!("cfx-method-other-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'a.lua', 'b.lua' }\n");
        let a = "---@class M\nM = {}\n";
        let b = "---@param n integer\n---@return integer w, integer h\nfunction M:size(n) return n, n end\n---@param a integer\n---@param b integer\nlocal function take(a, b) print(a, b) end\n---@param s string\nlocal function str(s) print(s) end\n---@param m M\nlocal function f(m)\n    local w, h = m:size(1)\n    take(w, h)\n    str(h)\nend\nreturn f\n";
        write(&root, "app/a.lua", a);
        write(&root, "app/b.lua", b);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let (p, file) = (crate::parse(b), root.join("app").join("b.lua"));
        let n = crate::names(&p, b);
        let mut config = crate::lint::LintConfig { strict: true, ..Default::default() };
        config.make_strict(false);
        let found = crate::workspace::lint_file(&ws, &file, &p, b, &n, &config);
        let codes: Vec<(&str, &str, &str)> = found.iter().filter(|l| matches!(l.code, "param-type-mismatch" | "assign-type-mismatch")).map(|l| (l.code, &b[l.range], l.message.as_str())).collect();
        assert_eq!(codes, [("param-type-mismatch", "h", "Cannot assign `integer` to parameter `string`.")], "{found:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A `---@type` after the block's `---@class` makes the variable a value of
    /// the class, not its table: a field written on it, in its file or another,
    /// is injected (LuaLS). A `---@type` before the `---@class` leaves it the
    /// class's table.
    #[test]
    fn type_after_class_is_a_reference() {
        let root = std::env::temp_dir().join(format!("cfx-type-after-class-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'a.lua', 'b.lua' }\n");
        let a = "---@class XState\n---@field n integer\n---@type XState\nGB = { n = 1 }\n---@type YState\n---@class YState\n---@field n integer\nGY = { n = 1 }\n---@class ZState\n---@field n integer\n---@type ZState\nlocal LZ = { n = 1 }\nLZ.z = 1\nGB.same = 1\nGY.own = 1\n";
        let b = "GB.k = 1\nGY.k = 1\n";
        write(&root, "app/a.lua", a);
        write(&root, "app/b.lua", b);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let injected = |name: &str, text: &str| -> Vec<usize> {
            let (p, file) = (crate::parse(text), root.join("app").join(name));
            let n = crate::names(&p, text);
            crate::workspace::lint_file(&ws, &file, &p, text, &n, &crate::lint::LintConfig::default())
                .iter()
                .filter(|l| l.code == "inject-field")
                .map(|l| text[..usize::from(l.range.start())].matches('\n').count() + 1)
                .collect()
        };
        assert_eq!(injected("a.lua", a), [13, 14]);
        assert_eq!(injected("b.lua", b), [1]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// undefined-field on basic types (a value a doc types; any with
    /// `cfx.strict`), and with `cfx.strict` a field only some classes of a union
    /// have; a computed write elsewhere in the file does not hide either.
    #[test]
    fn undefined_fields_of_basic_types_and_unions() {
        let root = std::env::temp_dir().join(format!("cfx-basicfields-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_script 'a.lua'
");
        let text = "---@class C1
---@field kind 'circle'
---@field r number

---@class C2
---@field kind 'square'
---@field side number

---@param sh C1|C2
local function area(sh)
    local a = sh.r
    if sh.kind == 'circle' then return sh.r + a end
    return sh.side
end

---@class Shown
---@field show true
---@field secs number

---@class Hidden
---@field show false

---@param d Shown|Hidden
local function warn(d)
    if d.show then print(d.secs) end
    print(d.show and d.secs, d.show == true and d.secs)
    if not d.show then return end
    return d.secs
end

---@param d Shown|Hidden
local function late(d)
    if d.show then print(1) end
    return d.secs
end

---@param n number
---@param s string
local function f(n, s)
    return n:upper(), s:upper(), s:nope(), ('x'):len()
end

---@alias Opts { name: string, count: number }
---@type { a: number }
local x = { a = 1 }
---@param o Opts
---@param m { [string]: number }
local function g(o, m) return o.nmae, o.name, m.any end
local t = { a = 1 }
print(area, f, warn, late, g, x.b, t.b, x.a)
";
        write(&root, "app/a.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("app/a.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let undefined = |config: &crate::lint::LintConfig| -> Vec<String> {
            crate::workspace::lint_file(&ws, &file, &p, text, &n, config).iter().filter(|l| l.code == "undefined-field").map(|l| text[l.range].to_string()).collect()
        };
        assert_eq!(undefined(&crate::lint::LintConfig::default()), ["upper", "nope", "nmae", "b"]);
        // LuaLS's own switches (nil checked) do not turn these on: `cfx.strict` does.
        assert_eq!(undefined(&crate::lint::LintConfig { weak_nil_check: Some(false), luals_compat: true, ..Default::default() }), ["upper", "nope", "nmae", "b"]);
        // `t.b`: with `cfx.strict` a table built from named fields is closed.
        assert_eq!(undefined(&crate::lint::LintConfig { strict: true, ..Default::default() }), ["r", "secs", "upper", "nope", "nmae", "b", "b"]);
        // The union's classes declared in another file of the resource.
        write(&root, "app/fxmanifest.lua", "shared_scripts { 't.lua', 'u.lua' }
");
        write(&root, "app/t.lua", "---@class UA
---@field kind 'a'
---@field r number

---@class UB
---@field kind 'b'
---@field s number
");
        let other = "---@param x UA|UB
local function h(x) return x.r end
print(h)
";
        write(&root, "app/u.lua", other);
        let ws2 = Workspace::scan(std::slice::from_ref(&root));
        let (p2, n2) = (crate::parse(other), crate::names(&crate::parse(other), other));
        let found: Vec<&str> = crate::workspace::lint_file(&ws2, &root.join("app/u.lua"), &p2, other, &n2, &crate::lint::LintConfig { strict: true, ..Default::default() })
            .iter()
            .filter(|l| l.code == "undefined-field")
            .map(|l| &other[l.range])
            .collect();
        assert_eq!(found, ["r"]);
        write(&root, "app/fxmanifest.lua", "shared_script 'a.lua'
");
        // A computed write (`t[k] = v`) may add any field to a class, not to a number.
        let text = "---@param n number
---@param k string
local function g(n, k)
    local t = {}
    t[k] = 1
    return n.x, t
end
print(g)
";
        write(&root, "app/a.lua", text);
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let got: Vec<&str> = crate::workspace::lint_file(&ws, &file, &p, text, &n, &crate::lint::LintConfig::default()).iter().filter(|l| l.code == "undefined-field").map(|l| &text[l.range]).collect();
        assert_eq!(got, ["x"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `cfx.strict`: a constructor given for classes
    /// with a field none of them has (a class's own table, and fields its
    /// variable defines, are not excess).
    #[test]
    fn excess_constructor_fields() {
        let root = std::env::temp_dir().join(format!("cfx-excess-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_script 'a.lua'
");
        let text = "---@class EA
---@field n number
---@field s? string

---@class EB : EA
---@field b boolean

---@param a EA
local function use(a) return a end

---@type EA
local x = { n = 1, s = 'a', extra = 2 }
---@type EB
local y = { n = 1, b = true }
---@type EA|EB
local z = { n = 1, b = false, other = 1 }
use({ n = 2, typo = 3 })

---@class EC
local EC = { own = 1 }
EC.more = 2
---@type EC
local w = { own = 2, more = 3, bad = 4 }

---@class EOpts
---@field colour? number

---@type EOpts
local o = { color = 1 }
print(x, y, z, w, o)
";
        write(&root, "app/a.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let file = root.join("app/a.lua");
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let excess = |config: &crate::lint::LintConfig| -> Vec<String> {
            crate::workspace::lint_file(&ws, &file, &p, text, &n, config).iter().filter(|l| l.code == "inject-field").map(|l| text[l.range].to_string()).collect()
        };
        assert!(excess(&crate::lint::LintConfig::default()).is_empty());
        assert!(excess(&crate::lint::LintConfig { check_table_shape: true, luals_compat: true, ..Default::default() }).is_empty());
        assert_eq!(excess(&crate::lint::LintConfig { strict: true, ..Default::default() }), ["extra", "other", "typo", "bad", "color"]);
        // A class of another file of the resource.
        write(&root, "app/fxmanifest.lua", "shared_scripts { 't.lua', 'b.lua' }
");
        write(&root, "app/t.lua", "---@class EOther
---@field id number
");
        // Sharing no field with another file's class: a doc that does not describe it.
        let other = "---@type EOther
local o = { id = 1, label = 'x' }
---@type EOther
local q = { name = 'y' }
print(o, q)
";
        write(&root, "app/b.lua", other);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let (p2, file2) = (crate::parse(other), root.join("app/b.lua"));
        let n2 = crate::names(&p2, other);
        let found: Vec<&str> = crate::workspace::lint_file(&ws, &file2, &p2, other, &n2, &crate::lint::LintConfig { strict: true, ..Default::default() })
            .iter()
            .filter(|l| l.code == "inject-field")
            .map(|l| &other[l.range])
            .collect();
        assert_eq!(found, ["label"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn generics_of_another_file() {
        // `---@generic T` of another file's function binds from the
        // arguments, and from the receiver of a `:` call on a function written
        // `C.new(class)` (ox_lib's `Class`), as LuaLS does.
        let root = std::env::temp_dir().join(format!("cfx-generic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(&root, "app/fxmanifest.lua", "shared_scripts { 'lib.lua', 'a.lua' }\n");
        write(
            &root,
            "app/lib.lua",
            "---@generic T\n---@param x T\n---@return T\nfunction Ident(x) return x end\n---@class Base\nlocal mixins = {}\n---@generic T\n---@param class T | Base\n---@return T\nfunction mixins.new(class, ...) return class end\n---@return Base\nfunction MakeBase() return mixins end\n",
        );
        let text = "---@type string\nlocal s = Ident(5)\n---@class Mgr : Base\n---@field size integer\nlocal Mgr = MakeBase()\nlocal o = Mgr:new()\n---@type string\nlocal t = o.size\n";
        write(&root, "app/a.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let found: Vec<&str> = crate::workspace::lint_file(&ws, &root.join("app/a.lua"), &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "assign-type-mismatch")
            .map(|l| &text[l.range])
            .collect();
        assert_eq!(found, ["s", "t"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
