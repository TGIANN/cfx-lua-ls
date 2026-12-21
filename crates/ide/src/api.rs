//! What a file defines for other files to use: values assigned to globals,
//! locals and table fields, function signatures, the module a file returns and
//! the exports it registers. Values are kept as references (`Ref`) that a query
//! follows later across files and resources (`api_query.rs`), so a framework
//! object (`local QBCore = exports['qb-core']:GetCoreObject()`), ox_lib's `lib`
//! or `exports.res:Name` resolve against the workspace's own copy of the
//! resource at run time. Nothing from a framework is embedded.
//!
//! The summary holds no syntax nodes. Expressions are followed to a fixed depth,
//! so deep chains and nested tables stay cheap.

use crate::luacats::{DocType, Key, Tag};
use crate::names::{DeclKind, Names, Target};
use crate::{Parse, TextRange, TextSize};
use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::{SyntaxNode, SyntaxToken};
use crate::fx::HashMap;

/// A value as far as one file can tell.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ref {
    Unknown,
    Global(String),
    /// A local of this file, by its index in `Names::decls`.
    Local(u32),
    /// A table constructor of this file (`FileApi::tables` counts them).
    Table(u32),
    /// A function of this file, by index in `FileApi::funcs`.
    Func(u32),
    Field(Box<Ref>, String),
    /// The first value a call returns.
    Call(Box<Ref>),
    /// The first value a method call returns (`obj:m()`): as `Call` of
    /// `Field(obj, m)`, and a documented method returning the type its first
    /// parameter takes (`---@generic T`, `---@param class T`, `---@return T`,
    /// ox_lib's `Class:new()`) gives the object.
    Method(Box<Ref>, String),
    /// `require 'a.b'` / `require '@res.a.b'` (ox_lib's module loader).
    Require(String),
    /// `exports.res:Name` / `exports['res']:Name`: the exported function. An
    /// empty resource is the one the file runs in
    /// (`exports[GetCurrentResourceName()]:Name`).
    Export(String, String),
    /// What the handlers of a callback return, by the net event it travels
    /// as (`lib.callback.await('shop:buy')`: `__ox_cb_shop:buy`).
    Callback(String),
    /// A value of a type a doc comment declares (`---@type xPlayer`,
    /// `---@return vector3`, a `---@class` local).
    Doc(DocType),
}

/// Pairs the locals and table constructors of two versions of a file by
/// where they are referred to (`FileApi::same_shape`): one declared before
/// them shifts their numbers, not what they are.
/// Each number paired one way and the other.
type Pairs = std::cell::RefCell<(crate::fx::HashMap<u32, u32>, crate::fx::HashMap<u32, u32>)>;

#[derive(Default)]
struct Renumbered {
    locals: Pairs,
    tables: Pairs,
}

impl Renumbered {
    fn pair(maps: &Pairs, a: u32, b: u32) -> bool {
        let (ab, ba) = &mut *maps.borrow_mut();
        *ab.entry(a).or_insert(b) == b && *ba.entry(b).or_insert(a) == a
    }

    fn same_local(&self, a: u32, b: u32) -> bool {
        Self::pair(&self.locals, a, b)
    }

    fn same_owner(&self, a: &Owner, b: &Owner) -> bool {
        match (a, b) {
            (Owner::Local(x), Owner::Local(y)) => self.same_local(*x, *y),
            (Owner::Table(x), Owner::Table(y)) => Self::pair(&self.tables, *x, *y),
            _ => a == b,
        }
    }

    fn same_opt(&self, a: &Option<Ref>, b: &Option<Ref>) -> bool {
        match (a, b) {
            (Some(x), Some(y)) => self.same_ref(x, y),
            _ => a.is_none() && b.is_none(),
        }
    }

    fn same_ref(&self, a: &Ref, b: &Ref) -> bool {
        match (a, b) {
            (Ref::Local(x), Ref::Local(y)) => self.same_local(*x, *y),
            (Ref::Table(x), Ref::Table(y)) => Self::pair(&self.tables, *x, *y),
            (Ref::Field(x, f), Ref::Field(y, g)) | (Ref::Method(x, f), Ref::Method(y, g)) => f == g && self.same_ref(x, y),
            (Ref::Call(x), Ref::Call(y)) => self.same_ref(x, y),
            _ => a == b,
        }
    }
}

/// What a definition is attached to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Owner {
    Global(String),
    Local(u32),
    Table(u32),
}

/// `owner.path... = value`; an empty path defines the owner itself (`X = v`,
/// `local x = v`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Def {
    pub owner: Owner,
    pub path: Vec<String>,
    pub value: Ref,
    /// The defined name's token.
    pub offset: u32,
    /// The comment lines above the statement, dashes removed.
    pub doc: String,
    /// The value is a cast (`G = {...} as T`, `--[[@as T]]`), or a local
    /// declared with its own `---@type` (`G = L`): its type is declared, as a
    /// `---@type` declares it.
    pub cast: bool,
}

/// A function that registers an export under its first parameter with its
/// second as the value (`exports(name, fn)` inside, or the `__cfx_export_res_%s`
/// event); `resource`: the resource whose export it registers, when named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wrapper {
    pub resource: Option<String>,
    /// The name registered is computed from the name parameter
    /// (`exports(name:sub(1, 1):upper() .. name:sub(2), fn)`): tgiann-core's
    /// `Export` registers both first-letter casings this way.
    pub derived: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuncDef {
    /// Parameter names, `...` included; no `self`.
    pub params: Vec<String>,
    /// `function a:b()`.
    pub method: bool,
    /// The first `return` with a value in the function's own body.
    pub ret: Option<Ref>,
    pub wrapper: Option<Wrapper>,
    pub offset: u32,
    /// `---@param` types by parameter (empty when none is documented).
    pub param_types: Vec<Option<DocType>>,
    /// `---@return` types.
    pub returns: Vec<DocType>,
    /// Without `---@return`: what the function's own `return`s give, read
    /// from their values (see [`inferred_return`]); `cfx.strict` uses it.
    pub inferred_ret: Option<DocType>,
    /// By parameter (with `param_types`): the body tests it for nil (`if not
    /// x`, `x or d`, `x == nil`, `type(x)`), so a caller may leave it out
    /// whatever its doc type says.
    pub nil_ok: Vec<bool>,
    /// `---@overload fun(...)` lines above the function.
    pub overloads: Vec<crate::luacats::FunType>,
    /// A type guard (see [`guard_of`]): the parameter and the type it holds
    /// when the function returns true.
    pub guard: Option<(usize, DocType)>,
    /// It sends the NUI page `SendNUIMessage({ k = p, ... })` with some of its
    /// parameters as fields: each key with the parameter's index
    /// (`SendNui(method, data)` sending `{ action = method, data = data }`).
    pub nui: Vec<(String, u8)>,
}

/// `---@class Name: Parent` with the `---@field`s under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassDef {
    pub name: String,
    pub parents: Vec<String>,
    /// The parents as written (`Foo<integer>`): their generic arguments.
    pub parent_types: Vec<DocType>,
    pub fields: Vec<DocField>,
    /// `---@operator add(vector3|number): vector3`: (operator, operand, result).
    pub operators: Vec<(String, Option<DocType>, DocType)>,
    /// `---@field [integer] boolean`: (key type, value type).
    pub indexes: Vec<(DocType, DocType)>,
    /// `---@class Box<T>`: `T`.
    pub generics: Vec<String>,
    /// `---@class (exact) Name`: no field beyond the declared ones.
    pub exact: bool,
    /// `---@class (partial) Name: Parent`: the parent's fields are not required.
    pub partial: bool,
    /// A `.tlua` `interface`: a shape, which a class value with its fields
    /// fits (TypeScript's structural check); a `---@class` stays nominal.
    pub interface: bool,
    pub offset: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocField {
    pub name: String,
    pub ty: DocType,
    pub desc: String,
    /// `---@field private x`, `protected`, `package`; None: public.
    pub visibility: Option<crate::luacats::Visibility>,
    pub offset: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportDef {
    pub name: String,
    pub value: Ref,
    pub offset: u32,
    pub doc: String,
}

/// `wrapper('Name', value)`: a call that may register an export through a
/// function found elsewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportCall {
    pub callee: Ref,
    pub name: String,
    pub value: Ref,
    pub offset: u32,
    pub doc: String,
}

/// One `TriggerServerEvent('e', ...)`: per value sent, the named fields of a
/// table constructor (None: another value, or a computed key); `spread` when
/// the last value is a call or `...` (any number of values).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventSend {
    pub name: String,
    pub args: Vec<Option<Vec<String>>>,
    pub spread: bool,
}

/// The `.tlua` `declare` statements of a file (`docs/TLUA.md`, "FiveM
/// declarations"): types only, for the whole workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Declared {
    /// `declare event 'name'(a: T)`: the name, its parameters, where the
    /// name's string starts.
    pub events: Vec<(String, crate::luacats::FunType, u32)>,
    /// `declare state player.key: T`: the bag (`player`, `entity`, `global`),
    /// the key, its type.
    pub states: Vec<(String, String, DocType)>,
    /// `declare export 'res'.name(a: T): R`: the resource, the name, the
    /// signature.
    pub exports: Vec<(String, String, crate::luacats::FunType)>,
    /// `declare global name: T`: the name, its type, where the name starts.
    /// Seen by the files of the declaring file's resource only (one Lua state).
    pub globals: Vec<(String, DocType, u32)>,
    /// What is declared twice with different types, as `tlua::declare_key`
    /// names it (`event shop:buy`): left out of the lists above.
    pub conflicts: Vec<String>,
    /// The NUI callbacks the resource's page requests, as the handler's
    /// signature (`function(data: D, cb: fun(reply: R))`): set for a client
    /// file from the page's types, not from a `declare`.
    pub nui_callbacks: Vec<(String, crate::luacats::FunType)>,
}

impl Declared {
    pub fn is_empty(&self) -> bool {
        self.events.is_empty() && self.states.is_empty() && self.exports.is_empty() && self.globals.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileApi {
    /// Sorted by owner (stable): a query finds an owner's defs by binary search.
    pub defs: Vec<Def>,
    /// The offsets of the defs whose value is written as a literal (`G = 5`,
    /// `G = 'x'`): a literal and a parameter of a basic type give the same
    /// `Ref::Doc`.
    pub literal_defs: Vec<u32>,
    pub funcs: Vec<FuncDef>,
    pub tables: u32,
    /// The value the chunk returns (a module for `require`).
    pub ret: Option<Ref>,
    pub exports: Vec<ExportDef>,
    pub export_calls: Vec<ExportCall>,
    /// Callees of `wrapper(name, value)` calls whose name is not a literal
    /// (`Export(names[i], fn)` in a loop): what they register is not known.
    pub dynamic_export_calls: Vec<Ref>,
    /// `for k, v in pairs(T) do exports(k, v) end`: every function in `T`.
    pub exports_from: Vec<Ref>,
    /// `exports(name, ...)` with a name that is not known.
    pub dynamic_exports: bool,
    /// String literals naming an export event (`__cfx_export_res_...`): exports
    /// registered by hand, for any resource.
    pub export_events: Vec<String>,
    /// Event names the file registers a handler for, with the literal's offset.
    pub events_handled: Vec<(String, u32)>,
    /// The handler functions among them (`AddEventHandler('e', fn)`), and
    /// whether the handler takes the sender's id first (ai-lib's
    /// `aiLib.onClientEvent('e', function(source, ...))`).
    pub event_handlers: Vec<(String, Ref, bool)>,
    /// The state bag keys the file sets or watches (see [`state_writes`]).
    pub state_keys: Vec<String>,
    /// Columns its SQL strings create or add at run time (`MySQL.query('ALTER
    /// TABLE users ADD COLUMN x ...')`), as `table.column` in lower case.
    pub sql_columns: Vec<String>,
    /// Event names the file triggers.
    pub events_triggered: Vec<(String, u32)>,
    /// What each `Trigger*Event` with a literal name sends after the name (and
    /// the target or rate): see [`EventSend`].
    pub event_sends: Vec<EventSend>,
    /// What the handlers of callbacks give their result's function
    /// (`cb(result)` in `ESX.RegisterServerCallback(name, function(source, cb))`),
    /// by the net event the callback travels as: a table, or `Unknown` for
    /// anything else but a literal.
    pub callback_sent: Vec<(String, Ref)>,
    /// The first value of each local declared inside a function, by its
    /// declaration (sorted): for the file's own checks only, so not compared
    /// in the equality other files' checks depend on.
    pub inner: Vec<(u32, Ref)>,
    /// Of those, the ones sent to the server (`TriggerServerEvent`,
    /// `TriggerLatentServerEvent`) and the ones fired in the same state
    /// (`TriggerEvent`), each name once.
    pub server_bound: Vec<String>,
    pub fired_locally: Vec<String>,
    /// Other string literals that look like event names (`a:b`, no spaces): an
    /// event name passed to a wrapper or kept in a table, each once.
    pub event_strings: Vec<String>,
    /// String literals that are a Lua name (`'seat'`), each once: a field a
    /// table may get through a key (`cache:set('seat', i)`, `t[k] = v`).
    pub name_strings: Vec<String>,
    /// Tables handed to a function that may add fields to them (`Merge(Config,
    /// t)`, `setmetatable(Config, mt)`, `rawset`): not a Lua or FiveM library
    /// function that only reads them. Also the object of a method that writes
    /// `self[k] = v`.
    pub passed: Vec<Ref>,
    /// The `---@class` blocks of the file.
    pub classes: Vec<ClassDef>,
    /// Values a `---@class` comment names (`---@class xPlayer` above
    /// `local self = {}`): what is set on them belongs to the class.
    pub class_binds: Vec<(Owner, String)>,
    /// The owners of `class_binds` a `.tlua` `{ ... } as T` binds, not a
    /// `---@class`: a write on them defines no field (an interface is closed),
    /// and the file is not one of the class's (`Workspace::classes`): those
    /// declare it.
    pub cast_binds: Vec<Owner>,
    /// `C = Class('C') as C` (a plugin's class constructor cast to its
    /// interface), by owner: the class table its methods are written on, for
    /// `invisible` (whose code `function C:m()` is). Its other rules come from
    /// the cast type the local or global takes.
    pub made_classes: Vec<(Owner, String)>,
    /// `---@alias` and `---@enum` names of the file.
    pub doc_names: Vec<String>,
    /// What each `---@alias` and `---@enum` of the file stands for.
    pub aliases: Vec<(String, DocType)>,
    /// `.tlua` `declare` statements.
    pub declared: Declared,
    /// `.tlua` `import { a } from 'x'`: the local it declares, the path as
    /// written and the exported name.
    pub imported: Vec<(u32, String, String)>,
    /// `.tlua` `import * as m from 'x'`: the local `m` and the path as written.
    pub imported_all: Vec<(u32, String)>,
    /// `.tlua` `export local` / `export function`: the name and its local.
    pub exported_locals: Vec<(String, u32)>,
    /// `.tlua` `type X = typeof v`: the value `v` (a local outside any
    /// function, else a global) and `X`, so what reads a value through `X`
    /// reaches `v`.
    pub typeof_binds: Vec<(Owner, String)>,
}

impl FileApi {
    /// The globals the file defines, gives a field or binds a class to.
    pub fn global_owners(&self) -> impl Iterator<Item = &str> {
        let mut names: Vec<&str> = self
            .defs
            .iter()
            .map(|d| &d.owner)
            .chain(self.class_binds.iter().map(|(o, _)| o))
            .filter_map(|o| match o {
                Owner::Global(n) => Some(n.as_str()),
                _ => None,
            })
            .collect();
        names.sort_unstable();
        names.dedup();
        names.into_iter()
    }

    /// The defs attached to an owner.
    pub fn defs_of(&self, owner: &Owner) -> &[Def] {
        let lo = self.defs.partition_point(|d| d.owner < *owner);
        let hi = lo + self.defs[lo..].partition_point(|d| d.owner == *owner);
        &self.defs[lo..hi]
    }

    /// Equal but for offsets and the numbers of locals and table
    /// constructors: an edit that moves definitions without changing them,
    /// or declares a local in a function body before them, does not touch
    /// other files.
    pub fn same_shape(&self, other: &FileApi) -> bool {
        fn all<T>(a: &[T], b: &[T], eq: impl Fn(&T, &T) -> bool) -> bool {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| eq(x, y))
        }
        let ids = Renumbered::default();
        let refs = |a: &[Ref], b: &[Ref]| all(a, b, |x, y| ids.same_ref(x, y));
        all(&self.defs, &other.defs, |a, b| {
            ids.same_owner(&a.owner, &b.owner) && a.path == b.path && ids.same_ref(&a.value, &b.value) && deprecated(&a.doc) == deprecated(&b.doc)
        }) && all(&self.funcs, &other.funcs, |a, b| {
            a.params == b.params
                && a.method == b.method
                && ids.same_opt(&a.ret, &b.ret)
                && a.wrapper == b.wrapper
                && a.param_types == b.param_types
                && a.returns == b.returns
                && a.inferred_ret == b.inferred_ret
                && a.nil_ok == b.nil_ok
                && a.overloads == b.overloads
                && a.guard == b.guard
        }) && all(&self.classes, &other.classes, |a, b| {
            a.name == b.name
                && a.parents == b.parents
                && all(&a.fields, &b.fields, |x, y| x.name == y.name && x.ty == y.ty && x.desc == y.desc)
                && a.operators == b.operators
                && a.indexes == b.indexes
                && a.generics == b.generics
                && a.exact == b.exact
                && a.partial == b.partial
                && a.interface == b.interface
        }) && all(&self.class_binds, &other.class_binds, |a, b| ids.same_owner(&a.0, &b.0) && a.1 == b.1)
            && all(&self.cast_binds, &other.cast_binds, |a, b| ids.same_owner(a, b))
            && all(&self.imported, &other.imported, |a, b| ids.same_local(a.0, b.0) && a.1 == b.1 && a.2 == b.2)
            && all(&self.imported_all, &other.imported_all, |a, b| ids.same_local(a.0, b.0) && a.1 == b.1)
            && all(&self.exported_locals, &other.exported_locals, |a, b| a.0 == b.0 && ids.same_local(a.1, b.1))
            && all(&self.typeof_binds, &other.typeof_binds, |a, b| ids.same_owner(&a.0, &b.0) && a.1 == b.1)
            && self.doc_names == other.doc_names
            && self.aliases == other.aliases
            && all(&self.exports, &other.exports, |a, b| a.name == b.name && ids.same_ref(&a.value, &b.value) && deprecated(&a.doc) == deprecated(&b.doc))
            && all(&self.export_calls, &other.export_calls, |a, b| ids.same_ref(&a.callee, &b.callee) && a.name == b.name && ids.same_ref(&a.value, &b.value))
            && refs(&self.dynamic_export_calls, &other.dynamic_export_calls)
            && all(&self.events_handled, &other.events_handled, |a, b| a.0 == b.0)
            && all(&self.event_handlers, &other.event_handlers, |a, b| a.0 == b.0 && ids.same_ref(&a.1, &b.1) && a.2 == b.2)
            && self.state_keys == other.state_keys
            && self.declared == other.declared
            && self.sql_columns == other.sql_columns
            && all(&self.events_triggered, &other.events_triggered, |a, b| a.0 == b.0)
            && self.event_sends == other.event_sends
            && all(&self.callback_sent, &other.callback_sent, |a, b| a.0 == b.0 && ids.same_ref(&a.1, &b.1))
            && self.server_bound == other.server_bound
            && self.fired_locally == other.fired_locally
            && self.event_strings == other.event_strings
            && self.name_strings == other.name_strings
            && refs(&self.passed, &other.passed)
            && ids.same_opt(&self.ret, &other.ret)
            && refs(&self.exports_from, &other.exports_from)
            && self.dynamic_exports == other.dynamic_exports
            && self.export_events == other.export_events
    }

    pub fn deprecated_names(&self) -> impl Iterator<Item = &str> {
        let defs = self.defs.iter().filter(|d| deprecated(&d.doc).is_some()).filter_map(|d| match (&d.owner, d.path.last()) {
            (_, Some(n)) => Some(n.as_str()),
            (Owner::Global(n), None) => Some(n.as_str()),
            _ => None,
        });
        let exports = self.exports.iter().filter(|e| deprecated(&e.doc).is_some()).map(|e| e.name.as_str());
        let calls = self.export_calls.iter().filter(|e| deprecated(&e.doc).is_some()).map(|e| e.name.as_str());
        defs.chain(exports).chain(calls)
    }
}

/// The text after `@deprecated` (possibly empty), when the doc has the tag.
pub fn deprecated(doc: &str) -> Option<&str> {
    doc.lines().find_map(|l| l.trim().strip_prefix("@deprecated")).map(|d| d.trim().trim_start_matches('#').trim_start())
}

/// A declared type that says more than the code: not `table`, `any` or the
/// like (ESX 1.12's `---@return table` must not hide the value returned).
pub fn strong_type(t: &DocType) -> bool {
    match t {
        DocType::Name(n) => !matches!(n.as_str(), "table" | "any" | "unknown" | "nil" | "function" | "userdata" | "lightuserdata" | "thread"),
        DocType::Optional(inner) => strong_type(inner),
        DocType::Union(parts) => parts.iter().any(strong_type),
        DocType::Dots => false,
        _ => true,
    }
}

/// The names `---@alias Name` and `---@enum Name` lines of a text declare.
pub fn doc_type_names(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some(doc) = line.trim_start().strip_prefix("---") else { continue };
        let doc = doc.trim_start();
        let Some(rest) = doc.strip_prefix("@alias").or_else(|| doc.strip_prefix("@enum")) else { continue };
        if !rest.starts_with([' ', '\t']) {
            continue;
        }
        let rest = rest.trim_start();
        // `---@enum (key) Name`.
        let rest = rest.strip_prefix("(key)").map_or(rest, str::trim_start);
        let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '-')).collect();
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// The `---@class` blocks of a text: runs of `---` lines, each `---@field`
/// joining the class above it in the run.
pub fn doc_classes(text: &str) -> Vec<ClassDef> {
    fn flush(run: &mut Vec<(TextSize, &str)>, has_class: &mut bool, out: &mut Vec<ClassDef>) {
        if std::mem::take(has_class) {
            let (tags, _) = crate::luacats::parse_lines(run.drain(..));
            let mut cur = None;
            for t in tags {
                let offset = u32::from(t.name.map_or(t.range.start(), |r| r.start()));
                match t.tag {
                    Tag::Class { name, parents: parent_types, generics, exact, partial } => {
                        let parents = parent_types
                            .iter()
                            .filter_map(|p| match p {
                                DocType::Name(n) | DocType::Generic(n, _) => Some(n.clone()),
                                _ => None,
                            })
                            .collect();
                        out.push(ClassDef { name, parents, parent_types, fields: Vec::new(), operators: Vec::new(), indexes: Vec::new(), generics, exact, partial, interface: false, offset });
                        cur = Some(out.len() - 1);
                    }
                    Tag::Operator { op, param, ret: Some(ret) } => {
                        if let Some(c) = cur {
                            out[c].operators.push((op, param, ret));
                        }
                    }
                    Tag::Field { key: Key::Name(name), ty, desc, optional, visibility } => {
                        if let Some(c) = cur {
                            let ty = if optional { DocType::Optional(Box::new(ty)) } else { ty };
                            let visibility = visibility.filter(|v| *v != crate::luacats::Visibility::Public);
                            out[c].fields.push(DocField { name, ty, desc, visibility, offset });
                        }
                    }
                    Tag::Field { key: Key::Index(k), ty, optional, .. } => {
                        if let Some(c) = cur {
                            let ty = if optional { DocType::Optional(Box::new(ty)) } else { ty };
                            out[c].indexes.push((k, ty));
                        }
                    }
                    _ => {}
                }
            }
        }
        run.clear();
    }
    let mut out = Vec::new();
    let mut run = Vec::new();
    let mut has_class = false;
    let mut at = 0usize;
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        let t = body.trim_start();
        if let Some(doc) = t.strip_prefix("---") {
            let lead = body.len() - t.len();
            run.push((TextSize::from((at + lead + 2) as u32), &t[2..]));
            has_class |= doc.trim_start().starts_with("@class");
        } else {
            flush(&mut run, &mut has_class, &mut out);
        }
        at += line.len();
    }
    flush(&mut run, &mut has_class, &mut out);
    out
}

/// `r` is built on the local `d`.
fn mentions(r: &Ref, d: u32) -> bool {
    match r {
        Ref::Local(x) => *x == d,
        Ref::Field(inner, _) | Ref::Call(inner) | Ref::Method(inner, _) => mentions(inner, d),
        _ => false,
    }
}

/// How deeply a `Ref` nests.
fn ref_depth(r: &Ref) -> usize {
    match r {
        Ref::Field(inner, _) | Ref::Call(inner) | Ref::Method(inner, _) => 1 + ref_depth(inner),
        _ => 0,
    }
}

/// Expressions are followed this deep (fields, calls, nested tables).
const MAX_DEPTH: usize = 12;
/// A constructor with more keyed fields than this is data: the tables under
/// its keys are not followed.
const MAX_RECORD_FIELDS: usize = 32;
/// Parents walked up to find the function a `return` belongs to.
const MAX_UP: usize = 64;

struct Builder<'a> {
    /// The result's function parameter of a callback's handler, by its
    /// declaration: the net event of the callback.
    cb_params: HashMap<u32, String>,
    text: &'a str,
    names: &'a Names,
    root: SyntaxNode,
    api: FileApi,
    /// Function index by its `FUNC_BODY` start; table index by its start.
    funcs: HashMap<TextSize, u32>,
    tables: HashMap<TextSize, u32>,
    /// Local declaration index by its name token start.
    decls: HashMap<TextSize, u32>,
    /// Locals declared in the chunk's own block: only their values are kept
    /// (another file reaches a local only through a module or export that
    /// returns it, and those are nearly always file-level).
    top: crate::fx::HashSet<u32>,
    returns: Vec<(TextSize, Ref)>,
    wrappers: Vec<(TextSize, Wrapper)>,
    nui_senders: Vec<(TextSize, Vec<(String, u8)>)>,
    /// The file is `.tlua`.
    tlua: bool,
    /// Locals with a declared type (`---@type`, `---@param`).
    typed: HashMap<u32, DocType>,
    /// Locals a `---@class` comment names.
    bound: HashMap<u32, String>,
    /// The first value of a local inside a function: another file reaches it
    /// only through what the function returns or stores (`ESX.Players[id] =
    /// xPlayer`), so that value stands in for it.
    inner: HashMap<u32, Ref>,
    /// Where the name of a callback's registration or wait is written: not an
    /// event-like string elsewhere.
    callback_names: Vec<u32>,
}

/// The comment lines a statement starts with (its node begins at the comments
/// above it).
pub(crate) fn leading_doc(text: &str, owner: TextRange) -> String {
    text[owner]
        .lines()
        .take_while(|l| l.trim_start().starts_with("--"))
        .map(|l| l.trim_start().trim_start_matches('-').trim())
        // Checker directives, not documentation.
        .filter(|l| !l.starts_with("@diagnostic"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The type a cast gives a value (`v --[[@as T]]`, `.tlua` `v as T`), unless
/// it says less than the value (`as table`, `as any`), as for `---@type`.
fn cast_type(e: &SyntaxNode) -> Option<crate::luacats::DocType> {
    let t = match e.kind() {
        CAST_EXPR => e.children().find(|c| c.kind() == AS_TYPE).and_then(|a| a.children().find_map(|c| crate::tlua::doc_type(&c))),
        _ => crate::types::cast_after(e),
    };
    // `as const`: the literal shape, when the value is written with literals.
    if t.as_ref().is_some_and(|t| *t == crate::luacats::DocType::Name("const".to_string())) {
        let value = if e.kind() == CAST_EXPR { e.first_child()? } else { e.clone() };
        return crate::types::const_literal_shape(&value, 0);
    }
    t.filter(strong_type)
}

/// The value a class table is made of: a table constructor, or a call a
/// plugin says makes one (ox_lib's `Class('C')`).
pub(crate) fn class_table_value(e: &SyntaxNode) -> bool {
    match e.kind() {
        TABLE_EXPR => true,
        CALL_EXPR => e.first_child().is_some_and(|c| {
            let callee: String = c.text().to_string().split_whitespace().collect();
            crate::plugins::ALL.iter().any(|p| p.class_constructor(&callee))
        }),
        _ => false,
    }
}

/// `{ ... } as T`: `T`, the class the table is (the class table an
/// interface's methods sit on), as `crate::types` reads it in the file.
fn cast_table_class(e: &SyntaxNode) -> Option<String> {
    if e.kind() != CAST_EXPR || e.first_child().is_none_or(|c| c.kind() != TABLE_EXPR) {
        return None;
    }
    cast_name(e)
}

/// `Class('C') as T` (a call a plugin says makes a class table): `T`.
fn made_class(e: &SyntaxNode) -> Option<String> {
    if e.kind() != CAST_EXPR || e.first_child().is_none_or(|c| c.kind() != CALL_EXPR || !class_table_value(&c)) {
        return None;
    }
    cast_name(e)
}

fn cast_name(e: &SyntaxNode) -> Option<String> {
    match e.children().find(|c| c.kind() == AS_TYPE)?.first_child().and_then(|t| crate::tlua::doc_type(&t))? {
        DocType::Name(n) if n != "const" => Some(n),
        _ => None,
    }
}

fn string_value(text: &str, t: &SyntaxToken) -> Option<String> {
    (t.kind() == STRING).then(|| crate::util::unquote(&text[t.text_range()]).map(str::to_string)).flatten()
}

/// A string literal expression (or the bare string argument of `f 'x'`).
fn literal_string(text: &str, e: &cfx_lua_syntax::SyntaxElement) -> Option<String> {
    match e {
        rowan::NodeOrToken::Token(t) => string_value(text, t),
        rowan::NodeOrToken::Node(n) if n.kind() == LITERAL_EXPR => string_value(text, &n.first_token()?),
        _ => None,
    }
}

/// The arguments of a call: expressions, and a bare string or table argument.
/// What a function returns, read from its own `return`s as TypeScript infers
/// a return type: each gives one value whose kind is plain (`nil`, a literal,
/// a table constructor, a comparison, `not`, `..`, `#`) and the body ends
/// with a `return`. None otherwise, and for a function returning only `nil`.
/// A type guard: a body of one `return` whose value holds only when a
/// parameter has a type (`return type(v) == 'number' and v == v`; `type(v) ==
/// 'string' or type(v) == 'table'` gives both). The parameter's index and
/// that type.
pub(crate) fn guard_of(body: &SyntaxNode, params: &[String]) -> Option<(usize, DocType)> {
    fn op(n: &SyntaxNode) -> Option<cfx_lua_syntax::SyntaxKind> {
        n.children_with_tokens().filter_map(|x| x.into_token()).find(|t| !matches!(t.kind(), WHITESPACE | COMMENT)).map(|t| t.kind())
    }
    fn strip(n: SyntaxNode) -> SyntaxNode {
        if n.kind() == PAREN_EXPR { n.first_child().map_or(n, strip) } else { n }
    }
    // `a and b` / `a or b`: the sides.
    fn sides(n: &SyntaxNode, kind: cfx_lua_syntax::SyntaxKind, out: &mut Vec<SyntaxNode>) {
        let n = strip(n.clone());
        if n.kind() == BINARY_EXPR && op(&n) == Some(kind) {
            n.children().for_each(|c| sides(&c, kind, out));
        } else {
            out.push(n);
        }
    }
    // `type(p) == 'x'`: (p, x).
    fn test(n: &SyntaxNode) -> Option<(String, String)> {
        if n.kind() != BINARY_EXPR || op(n)? != EQ2 {
            return None;
        }
        let mut k = n.children();
        let (a, b) = (strip(k.next()?), strip(k.next()?));
        let (call, lit) = if a.kind() == CALL_EXPR { (a, b) } else { (b, a) };
        let callee = call.first_child().filter(|c| c.kind() == NAME_EXPR && c.text() == "type")?;
        let args: Vec<SyntaxNode> = call.children().find(|c| c.kind() == ARG_LIST)?.children().collect();
        let [p] = args.as_slice() else { return None };
        let _ = callee;
        let t = crate::util::unquote(&lit.text().to_string()).filter(|_| lit.kind() == LITERAL_EXPR)?.to_string();
        (p.kind() == NAME_EXPR && matches!(t.as_str(), "number" | "string" | "table" | "boolean" | "function" | "userdata" | "thread")).then(|| (p.text().to_string().trim().to_string(), t))
    }
    let stats: Vec<SyntaxNode> = body.children().find(|c| c.kind() == BLOCK)?.children().collect();
    let [ret] = stats.as_slice() else { return None };
    let values: Vec<SyntaxNode> = ret.children().find(|c| c.kind() == EXPR_LIST).filter(|_| ret.kind() == RETURN_STAT)?.children().collect();
    let [e] = values.as_slice() else { return None };
    let mut all = Vec::new();
    sides(e, AND_KW, &mut all);
    let (p, types) = all.iter().find_map(|c| {
        let mut any = Vec::new();
        sides(c, OR_KW, &mut any);
        let tests = any.iter().map(test).collect::<Option<Vec<_>>>()?;
        let p = tests.first()?.0.clone();
        tests.iter().all(|(q, _)| *q == p).then(|| (p, tests.into_iter().map(|(_, t)| DocType::Name(t)).collect::<Vec<_>>()))
    })?;
    let i = params.iter().position(|n| *n == p)?;
    Some((i, if types.len() == 1 { types.into_iter().next()? } else { DocType::Union(types) }))
}

fn inferred_return(body: &SyntaxNode) -> Option<DocType> {
    fn kind(v: &SyntaxNode) -> Option<&'static str> {
        let op = || v.children_with_tokens().filter_map(|x| x.into_token()).find(|t| !matches!(t.kind(), WHITESPACE | COMMENT)).map(|t| t.kind());
        Some(match v.kind() {
            PAREN_EXPR | NON_NULL_EXPR | SATISFIES_EXPR => kind(&v.first_child()?)?,
            TABLE_EXPR => "table",
            LITERAL_EXPR => match v.first_token()?.kind() {
                NIL_KW => "nil",
                TRUE_KW | FALSE_KW => "boolean",
                NUMBER if v.first_token()?.text().chars().all(|c| c.is_ascii_digit()) => "integer",
                NUMBER => "number",
                STRING | LONG_STRING => "string",
                _ => return None,
            },
            UNARY_EXPR => match op()? {
                NOT_KW => "boolean",
                HASH => "integer",
                _ => return None,
            },
            BINARY_EXPR => match op()? {
                EQ2 | NEQ | LT | LTEQ | GT | GTEQ => "boolean",
                DOT2 => "string",
                _ => return None,
            },
            _ => return None,
        })
    }
    let block = body.children().find(|c| c.kind() == BLOCK)?;
    let own_returns = || block.descendants().filter(|n| n.kind() == RETURN_STAT && n.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() == Some(body));
    // A body that returns no value gives nil; an empty one declares the
    // function (a stub filled in later) and one that only raises never
    // returns: they say nothing.
    let raises_only = || own_returns().next().is_none() && crate::util::end_unreachable(&block);
    if block.children().any(|s| s.kind() != EMPTY_STAT)
        && own_returns().all(|r| r.children().find(|c| c.kind() == EXPR_LIST).is_none_or(|l| l.children().next().is_none()))
        && !raises_only()
    {
        return Some(DocType::Name("nil".to_string()));
    }
    if block.children().last().is_none_or(|l| l.kind() != RETURN_STAT) {
        return None;
    }
    let mut kinds: Vec<&str> = Vec::new();
    for r in block.descendants().filter(|n| n.kind() == RETURN_STAT && n.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() == Some(body)) {
        let values: Vec<SyntaxNode> = r.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
        let k = match values.as_slice() {
            [] => "nil",
            [v] => kind(v)?,
            _ => return None,
        };
        if !kinds.contains(&k) {
            kinds.push(k);
        }
    }
    if kinds.contains(&"integer") && kinds.contains(&"number") {
        kinds.retain(|k| *k != "integer");
    }
    match kinds.as_slice() {
        [] | ["nil"] => None,
        [one] => Some(DocType::Name(one.to_string())),
        _ => Some(DocType::Union(kinds.iter().map(|k| DocType::Name(k.to_string())).collect())),
    }
}

/// A table constructor's named keys (`{ a = 1, ['b'] = 2 }`); None with a
/// computed key.
fn table_keys(t: &SyntaxNode) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for f in t.children() {
        match f.kind() {
            FIELD_NAMED => out.extend(f.children_with_tokens().filter_map(|x| x.into_token()).find(|x| x.kind() == NAME).map(|x| x.text().to_string())),
            FIELD_INDEXED => {
                let key = f.children().next().filter(|k| k.kind() == LITERAL_EXPR).and_then(|k| k.first_token())?;
                out.push(crate::util::unquote(key.text())?.to_string());
            }
            _ => {}
        }
    }
    Some(out)
}

fn args(call: &SyntaxNode) -> Vec<cfx_lua_syntax::SyntaxElement> {
    let Some(list) = call.children().find(|c| c.kind() == ARG_LIST) else { return Vec::new() };
    list.children_with_tokens()
        .filter(|e| match e {
            rowan::NodeOrToken::Node(_) => true,
            rowan::NodeOrToken::Token(t) => matches!(t.kind(), STRING | LONG_STRING),
        })
        .collect()
}

/// The resource an `exports` proxy names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExportsKey {
    Named(String),
    /// The resource the file runs in: `exports[GetCurrentResourceName()]`, or
    /// a system's own name for it (`Plugin::own_resource_name`).
    Own,
}

/// `exports.res` / `exports['res']` / `exports[RES]` with a local given the
/// name once and never assigned again, or the file's own resource.
pub(crate) fn exports_key(text: &str, names: &Names, e: &SyntaxNode) -> Option<ExportsKey> {
    if e.kind() != INDEX_EXPR {
        return None;
    }
    let object = e.first_child()?;
    if !is_exports(text, names, &object) {
        return None;
    }
    if let Some(f) = crate::lint::field_name(e) {
        return Some(ExportsKey::Named(f.text().to_string()));
    }
    let key = e.children().nth(1)?;
    match key.kind() {
        LITERAL_EXPR => string_value(text, &key.first_token()?).map(ExportsKey::Named),
        NAME_EXPR => crate::consts::fixed_string(&e.ancestors().last()?, names, text, &key).map(ExportsKey::Named),
        _ if names_own_resource(text, names, &key) => Some(ExportsKey::Own),
        _ => None,
    }
}

/// `exports_key` when it names a resource.
pub(crate) fn exports_resource(text: &str, names: &Names, e: &SyntaxNode) -> Option<String> {
    match exports_key(text, names, e)? {
        ExportsKey::Named(n) => Some(n),
        ExportsKey::Own => None,
    }
}

/// `exports_key`'s resource, `own` standing for the file's own.
pub(crate) fn exports_resource_in(text: &str, names: &Names, e: &SyntaxNode, own: Option<&str>) -> Option<String> {
    match exports_key(text, names, e)? {
        ExportsKey::Named(n) => Some(n),
        ExportsKey::Own => own.map(str::to_string),
    }
}

/// `GetCurrentResourceName()`, or what a plugin names the running resource.
fn names_own_resource(text: &str, names: &Names, key: &SyntaxNode) -> bool {
    if key.kind() == CALL_EXPR {
        return key.first_child().is_some_and(|c| c.kind() == NAME_EXPR && text[c.text_range()].trim() == "GetCurrentResourceName" && is_global(names, c.text_range()))
            && key.children().find(|c| c.kind() == ARG_LIST).is_some_and(|a| a.children().next().is_none());
    }
    let expr: String = text[key.text_range()].split_whitespace().collect();
    crate::plugins::ALL.iter().any(|p| p.own_resource_name(&expr))
}

/// `exports` naming FiveM's exports table: the global, or a local set from it
/// (`local exports = assert(exports)`), not a module's own `local exports = {}`.
pub(crate) fn is_exports(text: &str, names: &Names, name: &SyntaxNode) -> bool {
    // The kind first: `first_token` walks down to the leftmost leaf, which a
    // long chain (`a.b.b...`) makes deep enough to overflow the stack.
    if name.kind() != NAME_EXPR {
        return false;
    }
    let Some(t) = name.first_token() else { return false };
    if t.text() != "exports" {
        return false;
    }
    match name_target(names, t.text_range()) {
        Some(Target::Global) => true,
        Some(Target::Decl(d)) => {
            let stat = &text[names.decls[d].owner];
            stat.trim_start().starts_with("local")
                && stat.split_once('=').is_some_and(|(_, rhs)| {
                    rhs.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| w == "exports")
                })
        }
        None => false,
    }
}

pub(crate) fn is_global(names: &Names, r: TextRange) -> bool {
    names
        .refs
        .binary_search_by_key(&r.start(), |x| x.range.start())
        .is_ok_and(|i| names.refs[i].target == Target::Global)
}

/// `_G.X` and `_ENV.X` (no local `_ENV`) are the global `X`, as in LuaLS: ox_lib
/// builds `local lib` and publishes it with `_ENV.lib = lib`.
fn env_global(mut owner: Owner, mut path: Vec<String>) -> (Owner, Vec<String>) {
    while matches!(&owner, Owner::Global(g) if g == "_G" || g == "_ENV") && !path.is_empty() {
        owner = Owner::Global(path.remove(0));
    }
    (owner, path)
}

pub(crate) fn name_target(names: &Names, r: TextRange) -> Option<Target> {
    names.refs.binary_search_by_key(&r.start(), |x| x.range.start()).ok().map(|i| names.refs[i].target)
}

/// The method name token of `a:b(...)`.
pub(crate) fn method_name(call: &SyntaxNode) -> Option<SyntaxToken> {
    let mut colon = false;
    for t in call.children_with_tokens().filter_map(|e| e.into_token()) {
        if t.kind() == COLON {
            colon = true;
        } else if colon && t.kind() == NAME {
            return Some(t);
        }
    }
    None
}

impl Builder<'_> {
    fn owner_of(&self, name: &SyntaxToken) -> Option<Owner> {
        match name_target(self.names, name.text_range())? {
            Target::Global => Some(Owner::Global(name.text().to_string())),
            Target::Decl(d) => Some(Owner::Local(d as u32)),
        }
    }

    /// `a`, `a.b.c`, `a['b']`: the owner and the field path.
    fn place(&self, e: &SyntaxNode) -> Option<(Owner, Vec<String>, u32)> {
        let mut path = Vec::new();
        let mut e = e.clone();
        let mut offset = None;
        while e.kind() == INDEX_EXPR {
            if path.len() == MAX_DEPTH {
                return None;
            }
            let (name, at) = match crate::lint::field_name(&e) {
                Some(f) => (f.text().to_string(), f.text_range().start()),
                None => {
                    let key = e.children().nth(1)?;
                    // A computed key (`t[id]`) is any element: `[]`.
                    let s = (key.kind() == LITERAL_EXPR)
                        .then(|| string_value(self.text, &key.first_token()?))
                        .flatten()
                        .unwrap_or_else(|| "[]".to_string());
                    (s, key.text_range().start())
                }
            };
            offset.get_or_insert(u32::from(at));
            path.push(name);
            e = e.first_child()?;
        }
        if e.kind() != NAME_EXPR {
            return None;
        }
        let t = e.first_token()?;
        path.reverse();
        let (owner, path) = env_global(self.owner_of(&t)?, path);
        Some((owner, path, offset.unwrap_or(u32::from(t.text_range().start()))))
    }

    fn func(&mut self, body: &SyntaxNode, method: bool, offset: TextSize) -> u32 {
        if let Some(&i) = self.funcs.get(&body.text_range().start()) {
            return i;
        }
        let params: Vec<String> = body
            .children()
            .find(|c| c.kind() == PARAM_LIST)
            .map(|l| {
                l.children()
                    .filter(|p| p.kind() == PARAM)
                    .filter_map(|p| p.first_token().map(|t| t.text().to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let i = self.api.funcs.len() as u32;
        let guard = guard_of(body, &params);
        self.api.funcs.push(FuncDef {
            guard,
            params,
            method,
            ret: None,
            wrapper: None,
            offset: u32::from(offset),
            param_types: Vec::new(),
            returns: Vec::new(),
            inferred_ret: inferred_return(body),
            nil_ok: Vec::new(),
            overloads: Vec::new(),
            nui: Vec::new(),
        });
        self.funcs.insert(body.text_range().start(), i);
        // `.tlua`: a function's own annotations type it wherever it is (an
        // export, a handler, a table field); a doc block read later adds to them.
        let inline = crate::tlua::function_tags(body);
        if !inline.is_empty() {
            self.func_tags(i, &inline);
        }
        i
    }

    /// A defined value: the type a cast gives it (`G = {...} as T`, as a
    /// `---@type` above it), else what it is.
    fn cast_value(&mut self, e: &SyntaxNode) -> Ref {
        match cast_type(e) {
            Some(t) => Ref::Doc(t),
            None => self.reference(e, 0),
        }
    }

    fn reference(&mut self, e: &SyntaxNode, depth: usize) -> Ref {
        if depth > MAX_DEPTH {
            return Ref::Unknown;
        }
        match e.kind() {
            // `v as T`: what `v` is (a definition takes the cast, `cast_value`);
            // `v!` and `v satisfies T` too.
            CAST_EXPR | NON_NULL_EXPR | SATISFIES_EXPR => e.first_child().map(|c| self.reference(&c, depth + 1)).unwrap_or(Ref::Unknown),
            NAME_EXPR => {
                let Some(t) = e.first_token() else { return Ref::Unknown };
                match name_target(self.names, t.text_range()) {
                    Some(Target::Global) => Ref::Global(t.text().to_string()),
                    Some(Target::Decl(d)) => self.local_ref(d as u32),
                    None => Ref::Unknown,
                }
            }
            PAREN_EXPR => e.first_child().map(|c| self.reference(&c, depth + 1)).unwrap_or(Ref::Unknown),
            // `next(Core) and Core or nil`, `ok and value`: the value the
            // expression gives when it gives one.
            BINARY_EXPR => {
                let op = e.children_with_tokens().filter_map(|x| x.into_token()).find(|t| !matches!(t.kind(), WHITESPACE | COMMENT)).map(|t| t.kind());
                let mut kids = e.children();
                let (Some(l), Some(r)) = (kids.next(), kids.next()) else { return Ref::Unknown };
                match op {
                    Some(AND_KW) => self.reference(&r, depth + 1),
                    Some(OR_KW) if r.kind() == LITERAL_EXPR && r.first_token().is_some_and(|t| matches!(t.kind(), NIL_KW | FALSE_KW)) => self.reference(&l, depth + 1),
                    _ => Ref::Unknown,
                }
            }
            INDEX_EXPR => {
                let Some(object) = e.first_child() else { return Ref::Unknown };
                let field = match crate::lint::field_name(e) {
                    Some(f) => f.text().to_string(),
                    None => match e.children().nth(1).filter(|k| k.kind() == LITERAL_EXPR).and_then(|k| string_value(self.text, &k.first_token()?)) {
                        Some(s) => s,
                        None => "[]".to_string(),
                    },
                };
                Ref::Field(Box::new(self.reference(&object, depth + 1)), field)
            }
            FUNCTION_EXPR => match e.children().find(|c| c.kind() == FUNC_BODY) {
                Some(body) => Ref::Func(self.func(&body, false, e.text_range().start())),
                None => Ref::Unknown,
            },
            TABLE_EXPR => {
                let start = e.text_range().start();
                if let Some(&i) = self.tables.get(&start) {
                    return Ref::Table(i);
                }
                let i = self.api.tables;
                self.api.tables += 1;
                self.tables.insert(start, i);
                // A data table (vehicle lists, item lists) keeps its keys, not the
                // tables under them.
                let data = e.children().filter(|f| matches!(f.kind(), FIELD_NAMED | FIELD_INDEXED)).nth(MAX_RECORD_FIELDS).is_some();
                for field in e.children() {
                    let (name, at, value) = match field.kind() {
                        FIELD_NAMED => {
                            let Some(n) = field.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME) else { continue };
                            (n.text().to_string(), n.text_range().start(), field.children().last())
                        }
                        FIELD_INDEXED => {
                            let mut c = field.children();
                            let Some(key) = c.next().filter(|k| k.kind() == LITERAL_EXPR) else { continue };
                            let Some(s) = key.first_token().and_then(|t| string_value(self.text, &t)) else { continue };
                            (s, key.text_range().start(), c.next())
                        }
                        _ => continue,
                    };
                    let cast = value.as_ref().and_then(cast_type);
                    let value = match (value, cast.clone()) {
                        (_, Some(t)) => Ref::Doc(t),
                        (Some(v), None) if !(data && v.kind() == TABLE_EXPR) => self.reference(&v, depth + 1),
                        _ => Ref::Unknown,
                    };
                    let cast = cast.is_some();
                    let mut doc = leading_doc(self.text, field.text_range());
                    // `a = {}, ---@type T`: the type after it on its line.
                    if let Some(t) = crate::util::trailing_type_comment(&field) {
                        if !doc.is_empty() {
                            doc.push('\n');
                        }
                        doc.push_str(self.text[t.text_range()].trim_start_matches('-').trim());
                    }
                    self.api.defs.push(Def { owner: Owner::Table(i), path: vec![name], value, offset: u32::from(at), doc, cast });
                }
                Ref::Table(i)
            }
            CALL_EXPR => {
                let Some(callee) = e.first_child() else { return Ref::Unknown };
                // A database row (`MySQL.single.await('SELECT ...')`).
                if callee.kind() == INDEX_EXPR {
                    let path: String = self.text[callee.text_range()].split_whitespace().collect();
                    if let Some(c) = crate::plugins::ALL.iter().find_map(|p| p.row_class(&path, e, self.text)) {
                        return Ref::Doc(crate::luacats::DocType::Name(c));
                    }
                    // The first column of the first row (a plugin's query call).
                    match crate::plugins::ALL.iter().find_map(|p| p.scalar(&path, e, self.text)) {
                        Some(crate::plugin::Scalar::Column(t, c)) => {
                            return Ref::Field(Box::new(Ref::Doc(crate::luacats::DocType::Name(crate::sql_schema::column_row(&t, &c)))), c);
                        }
                        Some(crate::plugin::Scalar::Type(t)) => return Ref::Doc(t),
                        None => {}
                    }
                }
                if let Some(event) = self
                    .callback(e, &callee, false)
                    .filter(|_| crate::plugin::callback_call(self.text[callee.text_range()].trim()).is_some_and(|c| c.returns && c.result_arg.is_none()))
                {
                    return Ref::Callback(event);
                }
                if callee.kind() == NAME_EXPR && callee.first_token().is_some_and(|t| is_global(self.names, t.text_range())) {
                    let a = args(e);
                    match &self.text[callee.text_range()] {
                        "require" => {
                            if let Some(s) = a.first().and_then(|x| literal_string(self.text, x)) {
                                return Ref::Require(s);
                            }
                            return Ref::Unknown;
                        }
                        "setmetatable" => {
                            return match a.first() {
                                Some(rowan::NodeOrToken::Node(n)) => self.reference(n, depth + 1),
                                _ => Ref::Unknown,
                            };
                        }
                        _ => {}
                    }
                }
                Ref::Call(Box::new(self.reference(&callee, depth + 1)))
            }
            // `Config.distance = 15.0`: what another file reads there.
            LITERAL_EXPR => {
                let name = match e.first_token().map(|t| (t.kind(), t)) {
                    Some((NUMBER, t)) if t.text().parse::<i64>().is_ok() || t.text().starts_with("0x") || t.text().starts_with("0X") => "integer",
                    Some((NUMBER, _)) => "number",
                    Some((STRING | LONG_STRING, _)) => "string",
                    Some((TRUE_KW | FALSE_KW, _)) => "boolean",
                    _ => return Ref::Unknown,
                };
                Ref::Doc(crate::luacats::DocType::Name(name.into()))
            }
            METHOD_CALL_EXPR => {
                let (Some(object), Some(m)) = (e.first_child(), method_name(e)) else { return Ref::Unknown };
                match exports_key(self.text, self.names, &object) {
                    Some(ExportsKey::Named(res)) => return Ref::Call(Box::new(Ref::Export(res, m.text().to_string()))),
                    Some(ExportsKey::Own) => return Ref::Call(Box::new(Ref::Export(String::new(), m.text().to_string()))),
                    None => {}
                }
                Ref::Method(Box::new(self.reference(&object, depth + 1)), m.text().to_string())
            }
            _ => Ref::Unknown,
        }
    }

    fn def(&mut self, owner: Owner, path: Vec<String>, value: Ref, offset: u32, stat: &SyntaxNode, cast: bool) {
        if let Owner::Local(d) = owner
            && ((!self.top.contains(&d) && !self.bound.contains_key(&d)) || (path.is_empty() && mentions(&value, d)))
        {
            // Not kept, or defined through itself (`x = x[k]`, `s = s:gsub(...)`):
            // nothing to follow there but a cycle.
            return;
        }
        let doc = leading_doc(self.text, stat.text_range());
        self.api.defs.push(Def { owner, path, value, offset, doc, cast });
    }

    fn stat(&mut self, n: &SyntaxNode) {
        match n.kind() {
            LOCAL_STAT => {
                let locals: Vec<SyntaxToken> = n
                    .children()
                    .filter(|c| c.kind() == LOCAL_NAME)
                    .filter_map(|c| c.first_token())
                    .collect();
                let values: Vec<SyntaxNode> =
                    n.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                let tags = self.stat_tags(n);
                if let Some(d0) = locals.first().and_then(|t| self.decls.get(&t.text_range().start()).copied()) {
                    self.declare(d0, &tags);
                }
                for (i, (t, v)) in locals.iter().zip(values.iter()).enumerate() {
                    let Some(&d) = self.decls.get(&t.text_range().start()) else { continue };
                    let mut value = self.reference(v, 0);
                    // `local C = Class('C') as C`: the local is declared a `C`,
                    // as by `local C: C` (a cast table keeps its fields, a
                    // `require` its module).
                    let inner = if v.kind() == CAST_EXPR { v.first_child() } else { Some(v.clone()) };
                    if !self.typed.contains_key(&d)
                        && !matches!(value, Ref::Require(_))
                        && inner.is_some_and(|c| c.kind() != TABLE_EXPR)
                        && let Some(t) = cast_type(v)
                    {
                        self.typed.insert(d, t);
                    }
                    if i == 0
                        && let Some(c) = cast_table_class(v)
                    {
                        self.bind_cast_table(Owner::Local(d), &value, c);
                    }
                    if i == 0
                        && let Some(c) = made_class(v)
                    {
                        self.api.made_classes.push((Owner::Local(d), c));
                    }
                    if let (Some(c), Ref::Table(i)) = (self.bound.get(&d), &value) {
                        self.api.class_binds.push((Owner::Table(*i), c.clone()));
                    }
                    if let Some(f) = self.func_of(v) {
                        self.func_tags(f, &tags);
                    }
                    if let Some(ty) = self.typed.get(&d) {
                        value = Ref::Doc(ty.clone());
                    }
                    if !self.top.contains(&d) && value != Ref::Unknown && ref_depth(&value) <= MAX_DEPTH {
                        self.inner.entry(d).or_insert_with(|| value.clone());
                    }
                    if value != Ref::Unknown {
                        self.def(Owner::Local(d), Vec::new(), value, u32::from(t.text_range().start()), n, false);
                    }
                }
                // `---@type A` over `local t` with no value: the type is its value.
                for t in locals.iter().skip(values.len()) {
                    let Some(&d) = self.decls.get(&t.text_range().start()) else { continue };
                    if let Some(ty) = self.typed.get(&d).cloned() {
                        self.def(Owner::Local(d), Vec::new(), Ref::Doc(ty), u32::from(t.text_range().start()), n, false);
                    }
                }
            }
            // `for _, v in ipairs(t)` / `pairs(t)`: `v` is an element of `t`.
            GENERIC_FOR_STAT => {
                let vars: Vec<SyntaxToken> =
                    n.children_with_tokens().filter_map(|e| e.into_token()).take_while(|t| t.kind() != IN_KW).filter(|t| t.kind() == NAME).collect();
                let Some(&d) = vars.get(1).and_then(|t| self.decls.get(&t.text_range().start())) else { return };
                let Some(iter) = n.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()).filter(|c| c.kind() == CALL_EXPR) else { return };
                let Some(callee) = iter.first_child().filter(|c| matches!(&self.text[c.text_range()], "ipairs" | "pairs")) else { return };
                if !callee.first_token().is_some_and(|t| is_global(self.names, t.text_range())) {
                    return;
                }
                let Some(table) = iter.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.first_child()) else { return };
                let value = Ref::Field(Box::new(self.reference(&table, 0)), "[]".into());
                if matches!(value, Ref::Field(ref o, _) if **o == Ref::Unknown) || ref_depth(&value) > MAX_DEPTH {
                    return;
                }
                self.inner.entry(d).or_insert_with(|| value.clone());
                self.def(Owner::Local(d), Vec::new(), value, u32::from(vars[1].text_range().start()), n, false);
            }
            LOCAL_FUNCTION_STAT => {
                let Some(t) = n.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME) else { return };
                let (Some(&d), Some(body)) = (self.decls.get(&t.text_range().start()), n.children().find(|c| c.kind() == FUNC_BODY))
                else {
                    return;
                };
                let f = self.func(&body, false, t.text_range().start());
                let tags = self.stat_tags(n);
                self.func_tags(f, &tags);
                if !self.top.contains(&d) {
                    self.inner.entry(d).or_insert(Ref::Func(f));
                }
                self.def(Owner::Local(d), Vec::new(), Ref::Func(f), u32::from(t.text_range().start()), n, false);
            }
            FUNCTION_STAT => {
                let (Some(name), Some(body)) = (n.children().find(|c| c.kind() == FUNC_NAME), n.children().find(|c| c.kind() == FUNC_BODY))
                else {
                    return;
                };
                let parts: Vec<SyntaxToken> =
                    name.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
                let method = name.children_with_tokens().any(|e| e.kind() == COLON);
                let (Some(first), Some(last)) = (parts.first(), parts.last()) else { return };
                if parts.len() > MAX_DEPTH {
                    return;
                }
                // A `.tlua` `export function f` declares the local `f`.
                let Some(owner) = self.owner_of(first).or_else(|| self.decls.get(&first.text_range().start()).map(|&d| Owner::Local(d))) else {
                    return;
                };
                let f = self.func(&body, method, last.text_range().start());
                let tags = self.stat_tags(n);
                self.func_tags(f, &tags);
                let (owner, path) = env_global(owner, parts[1..].iter().map(|t| t.text().to_string()).collect());
                self.def(owner, path, Ref::Func(f), u32::from(last.text_range().start()), n, false);
            }
            GLOBAL_STAT => {
                // Lua 5.5 `global x, y = a, b`: a global assignment; `---@type`
                // or `---@class` above it types the first name.
                let names: Vec<SyntaxToken> =
                    n.children().filter(|c| c.kind() == GLOBAL_NAME).filter_map(|c| c.first_token()).filter(|t| t.kind() == NAME).collect();
                let values: Vec<SyntaxNode> =
                    n.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                let tags = self.stat_tags(n);
                for (i, t) in names.iter().enumerate() {
                    let Some(owner) = self.owner_of(t) else { continue };
                    let mut value = values.get(i).map(|v| self.cast_value(v)).unwrap_or(Ref::Unknown);
                    if i == 0 {
                        if let Some(f) = values.first().and_then(|v| self.func_of(v)) {
                            self.func_tags(f, &tags);
                        }
                        if let Some(crate::luacats::Own::Class(name)) = crate::luacats::own(&tags) {
                            self.api.class_binds.push((owner.clone(), name.to_string()));
                            if let Ref::Table(id) = value {
                                self.api.class_binds.push((Owner::Table(id), name.to_string()));
                            }
                        }
                        for tag in &tags {
                            match tag {
                                Tag::Type { tys } if tys.first().is_some_and(strong_type) => value = Ref::Doc(tys[0].clone()),
                                _ => {}
                            }
                        }
                    }
                    if value != Ref::Unknown {
                        let cast = values.get(i).is_some_and(|v| cast_type(v).is_some() || self.declared_local(v));
                        self.def(owner, Vec::new(), value, u32::from(t.text_range().start()), n, cast);
                    }
                }
            }
            ASSIGN_STAT => {
                let targets: Vec<SyntaxNode> =
                    n.children().find(|c| c.kind() == VAR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                let values: Vec<SyntaxNode> =
                    n.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                let tags = if n.first_token().is_some_and(|t| t.kind() == COMMENT) { self.stat_tags(n) } else { Vec::new() };
                for (i, t) in targets.iter().enumerate() {
                    let Some((owner, path, offset)) = self.place(t) else { continue };
                    let mut value = values.get(i).map(|v| self.cast_value(v)).unwrap_or(Ref::Unknown);
                    if values.get(i).is_some_and(|v| v.kind() == LITERAL_EXPR) {
                        self.api.literal_defs.push(offset);
                    }
                    if i == 0 {
                        if let Some(f) = values.first().and_then(|v| self.func_of(v)) {
                            self.func_tags(f, &tags);
                        }
                        // Under a `---@class` the comment binds it (an open class).
                        let own = crate::luacats::own(&tags).is_some_and(|o| matches!(o, crate::luacats::Own::Class(_)));
                        if path.is_empty()
                            && !own
                            && t.kind() == NAME_EXPR
                            && let Some(c) = values.first().and_then(cast_table_class)
                            && match &owner {
                                Owner::Global(_) => true,
                                Owner::Local(d) => self.names.decls.get(*d as usize).is_some_and(|x| x.kind == DeclKind::Local),
                                _ => false,
                            }
                        {
                            self.bind_cast_table(owner.clone(), &value, c);
                        }
                        if path.is_empty()
                            && !own
                            && let Owner::Global(_) = &owner
                            && let Some(c) = values.first().and_then(made_class)
                        {
                            self.api.made_classes.push((owner.clone(), c));
                        }
                        if path.is_empty()
                            && let Some(crate::luacats::Own::Class(name)) = crate::luacats::own(&tags)
                        {
                            self.api.class_binds.push((owner.clone(), name.to_string()));
                            if let Ref::Table(id) = value {
                                self.api.class_binds.push((Owner::Table(id), name.to_string()));
                            }
                        }
                        for tag in &tags {
                            match tag {
                                Tag::Type { tys } if tys.first().is_some_and(strong_type) => value = Ref::Doc(tys[0].clone()),
                                _ => {}
                            }
                        }
                    }
                    // `self[k] = v` in `function cache:set(k, v)`: cache gets
                    // fields by a computed key.
                    if path.last().is_some_and(|f| f == "[]")
                        && let Owner::Local(d) = &owner
                        && let Some(object) = self.self_object(*d)
                    {
                        let r = path[..path.len() - 1].iter().fold(object, |r, f| Ref::Field(Box::new(r), f.clone()));
                        self.api.passed.push(r);
                    }
                    // `self.x = v` in a method: a field of the method's object.
                    let owner = match &owner {
                        Owner::Local(d) if !path.is_empty() => self.self_owner(*d).unwrap_or(owner),
                        _ => owner,
                    };
                    let cast = values.get(i).is_some_and(|v| cast_type(v).is_some() || self.declared_local(v));
                    self.def(owner, path, value, offset, n, cast);
                }
            }
            RETURN_STAT => {
                let Some(e) = n.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()) else { return };
                // The function the `return` belongs to, or the chunk.
                let mut up = n.parent();
                for _ in 0..MAX_UP {
                    let Some(p) = up else { return };
                    match p.kind() {
                        FUNC_BODY => {
                            let r = self.reference(&e, 0);
                            self.returns.push((p.text_range().start(), r));
                            return;
                        }
                        SOURCE_FILE => {
                            if self.api.ret.is_none() {
                                self.api.ret = Some(self.reference(&e, 0));
                            }
                            return;
                        }
                        _ => up = p.parent(),
                    }
                }
            }
            // `---@param` above `RegisterNetEvent('e', function(a) ... end)`:
            // the doc block is the call's one function argument's (LuaLS).
            CALL_STAT if n.first_token().is_some_and(|t| t.kind() == COMMENT) => {
                let funcs: Vec<SyntaxNode> = n
                    .first_child()
                    .and_then(|c| c.children().find(|a| a.kind() == ARG_LIST))
                    .map(|a| a.children().filter(|v| v.kind() == FUNCTION_EXPR).collect())
                    .unwrap_or_default();
                if let [v] = funcs.as_slice()
                    && let Some(body) = v.children().find(|c| c.kind() == FUNC_BODY)
                {
                    let f = self.func(&body, false, v.text_range().start());
                    let tags = crate::tlua::with_body(self.stat_tags(n), &body);
                    self.func_tags(f, &tags);
                }
            }
            CALL_EXPR => {
                self.passed(n);
                self.call(n);
            }
            METHOD_CALL_EXPR => self.passed(n),
            _ => {}
        }
    }

    /// The net event of a callback call with a literal name that registers a
    /// handler (`register`) or waits for its result.
    fn callback(&self, call: &SyntaxNode, callee: &SyntaxNode, register: bool) -> Option<String> {
        if callee.kind() != INDEX_EXPR {
            return None;
        }
        // `local ESX = exports.es_extended:getSharedObject()` too.
        callee.first_token().filter(|t| t.kind() == NAME)?;
        let c = crate::plugin::callback_call(self.text[callee.text_range()].trim())?;
        if c.register != register {
            return None;
        }
        let name = args(call).first().and_then(|x| literal_string(self.text, x))?;
        Some(format!("{}{name}", c.prefix))
    }

    /// `FileApi::passed`: the names and fields a call gets as arguments,
    /// unless the callee is a library function other than `setmetatable` and
    /// `rawset` (of `setmetatable(obj, M)` only `obj`: `M` is read).
    fn passed(&mut self, call: &SyntaxNode) {
        let Some(callee) = call.first_child() else { return };
        let mut only_first = false;
        if call.kind() == CALL_EXPR && matches!(callee.kind(), NAME_EXPR | INDEX_EXPR) {
            let name = &self.text[callee.text_range()];
            let root = callee.first_token().filter(|t| t.kind() == NAME);
            let global = root.is_some_and(|t| is_global(self.names, t.text_range()));
            if global && !matches!(name, "setmetatable" | "rawset") && crate::library::library().get(name).iter().next().is_some() {
                return;
            }
            only_first = global && name == "setmetatable";
        }
        for a in args(call).into_iter().take(if only_first { 1 } else { usize::MAX }) {
            let rowan::NodeOrToken::Node(a) = a else { continue };
            if !matches!(a.kind(), NAME_EXPR | INDEX_EXPR) {
                continue;
            }
            let mut r = self.reference(&a, 0);
            // `rawset(self, k, v)` in a method: the method's object.
            if let Ref::Local(d) = r
                && let Some(object) = self.self_object(d)
            {
                r = object;
            }
            if matches!(r, Ref::Global(_) | Ref::Local(_) | Ref::Field(..)) {
                self.api.passed.push(r);
            }
        }
    }

    /// The `---@` tags of the comments a statement starts with.
    fn stat_tags(&self, n: &SyntaxNode) -> Vec<Tag> {
        let mut lines = Vec::new();
        for e in n.children_with_tokens() {
            match e {
                rowan::NodeOrToken::Token(t) if t.kind() == COMMENT => {
                    if let Some(rest) = self.text[t.text_range()].strip_prefix("--") {
                        lines.push((t.text_range().start() + TextSize::from(2), rest));
                    }
                }
                rowan::NodeOrToken::Token(t) if t.kind() == WHITESPACE => {}
                _ => break,
            }
        }
        let tags = if lines.is_empty() { Vec::new() } else { crate::luacats::parse_lines(lines).0.into_iter().map(|t| t.tag).collect() };
        // `.tlua`: the statement's inline types.
        crate::tlua::merge(tags, n)
    }

    /// The first `{ ... } as T` written to a local or a global makes it the
    /// class table of `T`, as a `---@class` above it does: another file
    /// reaches `T`'s members through it.
    fn bind_cast_table(&mut self, owner: Owner, value: &Ref, class: String) {
        if self.api.class_binds.iter().any(|(o, _)| *o == owner) {
            return;
        }
        if let Ref::Table(id) = value {
            self.api.class_binds.push((Owner::Table(*id), class.clone()));
            self.api.cast_binds.push(Owner::Table(*id));
        }
        self.api.cast_binds.push(owner.clone());
        self.api.class_binds.push((owner, class));
    }

    /// A local's `---@class` or `---@type`.
    fn declare(&mut self, d: u32, tags: &[Tag]) {
        if let Some(crate::luacats::Own::Class(name)) = crate::luacats::own(tags) {
            self.bound.insert(d, name.to_string());
            self.api.class_binds.push((Owner::Local(d), name.to_string()));
            return;
        }
        for tag in tags {
            match tag {
                Tag::Type { tys } if tys.first().is_some_and(strong_type) => {
                    self.typed.insert(d, tys[0].clone());
                }
                _ => {}
            }
        }
    }

    /// A local as a value: its declared type, its class, or (inside a
    /// function) its first value.
    /// A local of its own `---@type` (not a parameter a `---@param` types):
    /// the type stays whatever it is given later.
    fn declared_local(&self, v: &SyntaxNode) -> bool {
        v.kind() == NAME_EXPR
            && v.first_token().and_then(|t| name_target(self.names, t.text_range())).is_some_and(|target| {
                matches!(target, Target::Decl(d) if self.names.decls.get(d).is_some_and(|x| x.kind == DeclKind::Local) && self.typed.contains_key(&(d as u32)))
            })
    }

    fn local_ref(&self, d: u32) -> Ref {
        if let Some(c) = self.bound.get(&d) {
            return Ref::Doc(DocType::Name(c.clone()));
        }
        if let Some(t) = self.typed.get(&d) {
            return Ref::Doc(t.clone());
        }
        if !self.top.contains(&d)
            && let Some(r) = self.inner.get(&d)
        {
            return r.clone();
        }
        Ref::Local(d)
    }

    /// The owner `self.x = v` in `function obj:m()` writes on: `obj` (LuaLS
    /// gives the class of `obj` the field).
    fn self_owner(&self, d: u32) -> Option<Owner> {
        let decl = self.names.decls.get(d as usize).filter(|x| x.kind == DeclKind::SelfParam)?;
        match decl.self_of? {
            Target::Decl(o) => Some(Owner::Local(o as u32)),
            Target::Global => {
                let r = self.names.refs.iter().rev().find(|r| r.range.end() <= decl.range.start())?;
                Some(Owner::Global(self.text[r.range].to_string()))
            }
        }
    }

    /// The object of `function obj:m()` that local `d`, its `self`, stands for.
    fn self_object(&self, d: u32) -> Option<Ref> {
        let decl = self.names.decls.get(d as usize).filter(|x| x.kind == DeclKind::SelfParam)?;
        match decl.self_of? {
            Target::Decl(o) => Some(self.local_ref(o as u32)),
            // The object's name: the last reference before the `:`.
            Target::Global => {
                let r = self.names.refs.iter().rev().find(|r| r.range.end() <= decl.range.start())?;
                Some(Ref::Global(self.text[r.range].to_string()))
            }
        }
    }

    /// The function a `function () end` expression is.
    fn func_of(&self, v: &SyntaxNode) -> Option<u32> {
        if v.kind() != FUNCTION_EXPR {
            return None;
        }
        let body = v.children().find(|c| c.kind() == FUNC_BODY)?;
        self.funcs.get(&body.text_range().start()).copied()
    }

    /// `---@param` / `---@return` on a function.
    fn func_tags(&mut self, f: u32, tags: &[Tag]) {
        if tags.is_empty() {
            return;
        }
        let Some(&body_start) = self.funcs.iter().find(|(_, i)| **i == f).map(|(s, _)| s) else { return };
        let params: Vec<(String, Option<u32>)> = self.param_decls(body_start);
        let mut types = vec![None; params.len()];
        let mut returns = Vec::new();
        // `---@generic T`: the signature other files read names it `<T>`, which
        // no class can be, so a caller binds it from its arguments.
        let gens: Vec<String> = tags
            .iter()
            .filter_map(|t| match t {
                Tag::Generic { names } => Some(names.iter().map(|(g, _)| g.clone())),
                _ => None,
            })
            .flatten()
            .collect();
        let open = |t: &DocType| {
            let mut t = t.clone();
            crate::luacats::open_generic_names(&mut t, &gens);
            t
        };
        for tag in tags {
            match tag {
                Tag::Param { name, ty: Some(ty), optional, .. } => {
                    let Some(i) = params.iter().position(|(p, _)| p == name) else { continue };
                    if strong_type(ty)
                        && let Some(d) = params[i].1
                    {
                        self.typed.insert(d, ty.clone());
                        // The editor's full summary keeps every local: the
                        // parameter's type is its value there.
                        if self.top.contains(&d) {
                            let offset = u32::from(self.names.decls[d as usize].range.start());
                            self.api.defs.push(Def { owner: Owner::Local(d), path: Vec::new(), value: Ref::Doc(ty.clone()), offset, doc: String::new(), cast: false });
                        }
                    }
                    types[i] = Some(if *optional { DocType::Optional(Box::new(open(ty))) } else { open(ty) });
                }
                Tag::Return { rets, .. } => returns.extend(rets.iter().map(|r| open(&r.ty))),
                Tag::Overload(o @ DocType::Fun(_)) => {
                    if let DocType::Fun(o) = open(o) {
                        self.api.funcs[f as usize].overloads.push(*o);
                    }
                }
                _ => {}
            }
        }
        let body = crate::util::token_at(&self.root, body_start)
            .and_then(|t| t.parent_ancestors().find(|a| a.kind() == FUNC_BODY && a.text_range().start() == body_start))
            .map(|b| b.text_range());
        let nil_ok: Vec<bool> = match body {
            Some(body) if types.iter().any(Option::is_some) => params.iter().map(|(_, d)| d.is_some_and(|d| self.nil_tested(d, body))).collect(),
            _ => Vec::new(),
        };
        let fd = &mut self.api.funcs[f as usize];
        if types.iter().any(Option::is_some) {
            fd.param_types = types;
            fd.nil_ok = nil_ok;
        }
        if let Some(first) = returns.first()
            && strong_type(first)
            && fd.ret.is_none()
        {
            fd.ret = Some(Ref::Doc(first.clone()));
        }
        fd.returns = returns;
    }

    /// A local the code tests for nil: `not x`, `x == nil` / `x ~= nil`, `x or
    /// d`, `x and ...`, `if x then`, `type(x)`.
    fn nil_tested(&self, d: u32, body: TextRange) -> bool {
        let refs = &self.names.refs;
        let from = refs.partition_point(|r| r.range.start() < body.start());
        refs[from..].iter().take_while(|r| r.range.start() < body.end()).filter(|r| r.target == Target::Decl(d as usize)).any(|r| {
            let Some(n) = crate::util::token_at(&self.root, r.range.start()).and_then(|t| t.parent()) else { return false };
            if n.kind() != NAME_EXPR {
                return false;
            }
            let Some(p) = n.parent() else { return false };
            let op = || p.children_with_tokens().filter_map(|e| e.into_token()).find(|t| !t.kind().is_trivia()).map(|t| t.kind());
            match p.kind() {
                UNARY_EXPR => op() == Some(NOT_KW),
                BINARY_EXPR => match op() {
                    Some(OR_KW | AND_KW) => p.first_child().as_ref() == Some(&n),
                    Some(EQ2 | NEQ) => p.children().any(|c| c != n && c.kind() == LITERAL_EXPR && c.first_token().is_some_and(|t| t.kind() == NIL_KW)),
                    _ => false,
                },
                IF_STAT | ELSEIF_CLAUSE | WHILE_STAT => true,
                ARG_LIST => p.parent().and_then(|c| c.first_child()).is_some_and(|c| c.text() == "type"),
                _ => false,
            }
        })
    }

    /// The parameters of the function whose body starts there, with their
    /// declaration index.
    fn param_decls(&self, body_start: TextSize) -> Vec<(String, Option<u32>)> {
        let Some(tok) = crate::util::token_at(&self.root, body_start) else { return Vec::new() };
        let Some(body) = tok.parent_ancestors().find(|a| a.kind() == FUNC_BODY && a.text_range().start() == body_start) else {
            return Vec::new();
        };
        body.children()
            .find(|c| c.kind() == PARAM_LIST)
            .map(|l| {
                l.children()
                    .filter(|p| p.kind() == PARAM)
                    .filter_map(|p| p.first_token())
                    .map(|t| (t.text().to_string(), self.decls.get(&t.text_range().start()).copied()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The declaration of parameter `i` of a function expression.
    fn param_decl(&self, f: &SyntaxNode, i: usize) -> Option<u32> {
        if f.kind() != FUNCTION_EXPR {
            return None;
        }
        let t = f.children().find(|c| c.kind() == FUNC_BODY)?.children().find(|c| c.kind() == PARAM_LIST)?.children().filter(|p| p.kind() == PARAM).nth(i)?.first_token()?;
        self.decls.get(&t.text_range().start()).copied()
    }

    fn enclosing_body(n: &SyntaxNode) -> Option<SyntaxNode> {
        let mut up = n.parent();
        for _ in 0..MAX_UP {
            let p = up?;
            if p.kind() == FUNC_BODY {
                return Some(p);
            }
            up = p.parent();
        }
        None
    }

    fn param_index(body: &SyntaxNode, name: &str) -> Option<usize> {
        body.children()
            .find(|c| c.kind() == PARAM_LIST)?
            .children()
            .filter(|p| p.kind() == PARAM)
            .position(|p| p.first_token().is_some_and(|t| t.text() == name))
    }

    fn call(&mut self, call: &SyntaxNode) {
        let Some(callee) = call.first_child() else { return };
        let a = args(call);
        let first_string = a.first().and_then(|x| literal_string(self.text, x));
        let first_offset = a.first().map(|x| u32::from(x.text_range().start())).unwrap_or(0);
        let doc = || {
            call.parent()
                .filter(|p| p.kind() == CALL_STAT)
                .map(|p| leading_doc(self.text, p.text_range()))
                .unwrap_or_default()
        };
        let global = callee.kind() == NAME_EXPR && callee.first_token().is_some_and(|t| is_global(self.names, t.text_range()));
        let callee_text = &self.text[callee.text_range()];
        // `local exports = assert(exports)`: still the global.
        let global = global || (callee_text == "exports" && is_exports(self.text, self.names, &callee));
        if global {
            match callee_text {
                "exports" => {
                    let value = match a.get(1) {
                        Some(rowan::NodeOrToken::Node(v)) => self.reference(v, 0),
                        _ => Ref::Unknown,
                    };
                    if let Some(name) = first_string {
                        let doc = doc();
                        self.api.exports.push(ExportDef { name, value, offset: first_offset, doc });
                        return;
                    }
                    // `exports(name, fn)` inside a function taking both: a wrapper.
                    let arg_name = |i: usize| match a.get(i) {
                        Some(rowan::NodeOrToken::Node(n)) if n.kind() == NAME_EXPR => Some(self.text[n.text_range()].to_string()),
                        _ => None,
                    };
                    let (k, v) = (arg_name(0), arg_name(1));
                    if let (Some(k), Some(v)) = (&k, &v)
                        && let Some(body) = Self::enclosing_body(call)
                    {
                        let key_param = Self::param_index(&body, k) == Some(0);
                        // `exports(upperName, fn)` with `fn` the second parameter.
                        let derived = !key_param && Self::param_index(&body, v) == Some(1);
                        if key_param || derived {
                            self.wrappers.push((body.text_range().start(), Wrapper { resource: None, derived }));
                            return;
                        }
                    }
                    // `for k, v in pairs(T) do exports(k, v) end`.
                    if let Some(k) = k
                        && let Some(table) = pairs_table(call, &k)
                    {
                        let r = self.reference(&table, 0);
                        self.api.exports_from.push(r);
                    }
                    self.api.dynamic_exports = true;
                }
                // `SendNUIMessage({ k = p })` with parameters of the function it
                // is in: a function other code sends the page through.
                "SendNUIMessage" => {
                    if let Some(rowan::NodeOrToken::Node(t)) = a.first()
                        && let Some(body) = Self::enclosing_body(call)
                    {
                        let fields: Vec<(String, u8)> = crate::util::named_fields(t)
                            .into_iter()
                            .filter(|(_, v)| v.kind() == NAME_EXPR)
                            .filter_map(|(k, v)| Some((k, u8::try_from(Self::param_index(&body, &self.text[v.text_range()])?).ok()?)))
                            .collect();
                        if !fields.is_empty() {
                            self.nui_senders.push((body.text_range().start(), fields));
                        }
                    }
                }
                "RegisterNetEvent" | "AddEventHandler" | "RegisterServerEvent" => {
                    if let Some(name) = first_string.clone() {
                        if let Some(rowan::NodeOrToken::Node(v)) = a.get(1) {
                            let handler = self.reference(v, 0);
                            self.api.event_handlers.push((name.clone(), handler, false));
                        }
                        self.api.events_handled.push((name, first_offset));
                    }
                }
                "TriggerEvent" | "TriggerServerEvent" | "TriggerClientEvent" | "TriggerLatentClientEvent"
                | "TriggerLatentServerEvent" => {
                    if let Some(name) = first_string.clone() {
                        let list = match callee_text {
                            "TriggerEvent" => Some(&mut self.api.fired_locally),
                            "TriggerServerEvent" | "TriggerLatentServerEvent" => Some(&mut self.api.server_bound),
                            _ => None,
                        };
                        if let Some(list) = list
                            && !list.contains(&name)
                        {
                            list.push(name.clone());
                        }
                        let skip = match callee_text {
                            "TriggerEvent" | "TriggerServerEvent" => 1,
                            "TriggerClientEvent" | "TriggerLatentServerEvent" => 2,
                            _ => 3,
                        };
                        let sent = a.get(skip..).unwrap_or_default();
                        let spread = matches!(sent.last(), Some(rowan::NodeOrToken::Node(n)) if crate::util::multi_value(n));
                        let args = sent
                            .iter()
                            .map(|v| match v {
                                rowan::NodeOrToken::Node(t) if t.kind() == TABLE_EXPR => table_keys(t),
                                _ => None,
                            })
                            .collect();
                        self.api.event_sends.push(EventSend { name: name.clone(), args, spread });
                        self.api.events_triggered.push((name, first_offset));
                    }
                }
                _ => {}
            }
        }
        // A callback's handler (`lib.callback.register(name, fn)`): kept with
        // the event handlers under the net event the callback travels as.
        if self.callback(call, &callee, true).or_else(|| self.callback(call, &callee, false)).is_some() {
            self.callback_names.push(first_offset);
        }
        if let Some(event) = self.callback(call, &callee, true)
            && let Some(rowan::NodeOrToken::Node(v)) = a.get(1)
        {
            // A handler handing its result to a function (`cb(result)`).
            if let Some(c) = crate::plugin::callback_call(callee_text).filter(|c| !c.returns && c.shift.0 > 0)
                && let Some(d) = self.param_decl(v, c.shift.0 - 1)
            {
                self.cb_params.insert(d, event.clone());
            }
            let r = self.reference(v, 0);
            self.api.event_handlers.push((event, r, false));
        }
        // `cb(result)` in such a handler: the callback's result.
        if callee.kind() == NAME_EXPR
            && let Some(event) = callee.first_token().and_then(|t| match name_target(self.names, t.text_range()) {
                Some(Target::Decl(d)) => self.cb_params.get(&(d as u32)).cloned(),
                _ => None,
            })
            && let Some(rowan::NodeOrToken::Node(v)) = a.first()
            && v.kind() != LITERAL_EXPR
        {
            // A table, else `Unknown`: the result is not known.
            let r = self.reference(v, 0);
            let r = if matches!(r, Ref::Table(_)) { r } else { Ref::Unknown };
            self.api.callback_sent.push((event, r));
        }
        // What a callback's waiting call sends (after the name, the delay or
        // the result's function), as for `Trigger*Event`.
        if let Some(event) = self.callback(call, &callee, false)
            && let Some(c) = crate::plugin::callback_call(callee_text)
        {
            let mut skip = Some(c.skip);
            if c.optional_cb {
                skip = match a.get(c.skip - 1) {
                    Some(rowan::NodeOrToken::Node(n)) if n.kind() == FUNCTION_EXPR => skip,
                    Some(rowan::NodeOrToken::Node(n)) if matches!(n.kind(), LITERAL_EXPR | TABLE_EXPR) => Some(c.skip - 1),
                    None => Some(c.skip - 1),
                    // A name there may be the function: what is sent is not known.
                    _ => None,
                };
            }
            let sent = skip.map(|s| a.get(s..).unwrap_or_default()).unwrap_or_default();
            let spread = skip.is_none() || matches!(sent.last(), Some(rowan::NodeOrToken::Node(n)) if crate::util::multi_value(n));
            let args = sent
                .iter()
                .map(|v| match v {
                    rowan::NodeOrToken::Node(t) if t.kind() == TABLE_EXPR => table_keys(t),
                    _ => None,
                })
                .collect();
            // The result's function: its first parameter is the result.
            if let Some(i) = c.result_arg
                && let Some(rowan::NodeOrToken::Node(f)) = a.get(i)
                && let Some(d) = self.param_decl(f, 0)
            {
                self.inner.insert(d, Ref::Callback(event.clone()));
            }
            self.api.event_sends.push(EventSend { name: event, args, spread });
        }
        // A system's event functions (`aiLib.onClientEvent`); a callback
        // travels as the net event `<callback prefix><name>`.
        if callee.kind() == INDEX_EXPR
            && let Some(root) = callee.first_child().filter(|r| r.kind() == NAME_EXPR)
            && root.first_token().is_some_and(|t| is_global(self.names, t.text_range()))
            && let Some(call) = crate::plugin::event_call(callee_text)
            && let Some(name) = first_string.clone()
        {
            let event = if call.callback { format!("{}{name}", crate::plugin::callback_prefix()) } else { name };
            if call.handler {
                if !call.callback
                    && let Some(rowan::NodeOrToken::Node(v)) = a.get(1)
                {
                    let r = self.reference(v, 0);
                    self.api.event_handlers.push((event.clone(), r, call.sender_first));
                }
                self.api.events_handled.push((event, first_offset));
            } else {
                if call.server_bound && !self.api.server_bound.contains(&event) {
                    self.api.server_bound.push(event.clone());
                }
                self.api.events_triggered.push((event, first_offset));
            }
        }
        // `wrapper('Name', value)`: a function whose name says export.
        let last = callee_text.rsplit(['.', ':']).next().unwrap_or("");
        // A name computed at run time; not a table (`server_exports { ... }` in a manifest).
        let computed = matches!(a.first(), Some(rowan::NodeOrToken::Node(n)) if matches!(n.kind(), NAME_EXPR | INDEX_EXPR | CALL_EXPR | METHOD_CALL_EXPR | BINARY_EXPR | PAREN_EXPR));
        if last != "exports" && last.to_ascii_lowercase().contains("export") && first_string.is_none() && computed {
            let callee_ref = self.reference(&callee, 0);
            if !self.api.dynamic_export_calls.contains(&callee_ref) {
                self.api.dynamic_export_calls.push(callee_ref);
            }
        }
        if last != "exports"
            && last.to_ascii_lowercase().contains("export")
            && let Some(name) = first_string
        {
            let value = match a.get(1) {
                Some(rowan::NodeOrToken::Node(v)) => self.reference(v, 0),
                _ => Ref::Unknown,
            };
            let callee_ref = self.reference(&callee, 0);
            let doc = doc();
            self.api.export_calls.push(ExportCall { callee: callee_ref, name, value, offset: first_offset, doc });
        }
    }

    /// `'__cfx_export_res_%s'` inside a function: a wrapper for `res`.
    fn export_event(&mut self, t: &SyntaxToken) {
        let Some(s) = string_value(self.text, t) else { return };
        let Some(rest) = s.strip_prefix("__cfx_export_") else { return };
        self.api.export_events.push(s.clone());
        if let Some(res) = rest.strip_suffix("_%s")
            && let Some(parent) = t.parent()
            && let Some(body) = Self::enclosing_body(&parent)
        {
            self.wrappers.push((body.text_range().start(), Wrapper { resource: Some(res.to_string()), derived: false }));
        }
    }
}

/// The table of `for k, v in pairs(T)` around a call, when `k` is its key variable.
fn pairs_table(call: &SyntaxNode, key: &str) -> Option<SyntaxNode> {
    let mut up = call.parent();
    for _ in 0..MAX_UP {
        let p = up?;
        if p.kind() == GENERIC_FOR_STAT {
            let names: Vec<String> = p
                .children_with_tokens()
                .filter_map(|e| e.into_token())
                .take_while(|t| t.kind() != IN_KW)
                .filter(|t| t.kind() == NAME)
                .map(|t| t.text().to_string())
                .collect();
            if names.first().map(String::as_str) != Some(key) {
                return None;
            }
            let iter = p.children().find(|c| c.kind() == EXPR_LIST)?.first_child()?;
            if iter.kind() != CALL_EXPR {
                return None;
            }
            let callee = iter.first_child()?;
            if !matches!(callee.first_token().map(|t| t.text().to_string()).as_deref(), Some("pairs")) {
                return None;
            }
            return iter.children().find(|c| c.kind() == ARG_LIST)?.first_child();
        }
        up = p.parent();
    }
    None
}

/// The API summary of a file.
/// A state bag: `GlobalState`, `LocalPlayer.state`, `Entity(e).state`,
/// `Player(src).state`.
pub(crate) fn state_bag(text: &str, o: &SyntaxNode) -> bool {
    state_family(text, o).is_some()
}

/// The kind of bag a state bag expression is: `global` (`GlobalState`),
/// `player` (`LocalPlayer.state`, `Player(src).state`) or `entity`.
pub(crate) fn state_family(text: &str, o: &SyntaxNode) -> Option<&'static str> {
    let t: String = text[o.text_range()].split_whitespace().collect();
    match () {
        _ if t == "GlobalState" => Some("global"),
        _ if t == "LocalPlayer.state" || (t.starts_with("Player(") && t.ends_with(").state")) => Some("player"),
        _ if t.starts_with("Entity(") && t.ends_with(").state") => Some("entity"),
        _ => None,
    }
}

/// The key standing for "a key of this family's bags written in a way that
/// cannot be read" (`Player(src).state[name] = v`): that family's keys are
/// then not all known. `any` for a receiver of unknown family; `prefix` for a
/// key built from a literal start (`'status_' .. n`, `('job_%s'):format(x)`).
pub(crate) fn open_state_key(family: &str) -> String {
    format!("*{family}")
}

fn open_state_prefix(family: &str, prefix: &str) -> String {
    format!("*{family}:{prefix}")
}

/// The literal start of a key built at run time: `'status_' .. n`,
/// `('job_%s'):format(x)`, `string.format('job_%s', x)`.
fn key_prefix(text: &str, a: &SyntaxNode) -> Option<String> {
    let lit = |n: &SyntaxNode| {
        let n = if n.kind() == PAREN_EXPR { n.first_child()? } else { n.clone() };
        (n.kind() == LITERAL_EXPR).then(|| crate::util::unquote(text[n.text_range()].trim()).map(str::to_string)).flatten()
    };
    let before_format = |s: String| s.split('%').next().map(str::to_string);
    let prefix = match a.kind() {
        BINARY_EXPR if a.children_with_tokens().any(|c| c.kind() == DOT2) => lit(&a.first_child()?),
        METHOD_CALL_EXPR if method_name(a).is_some_and(|m| m.text() == "format") => lit(&a.first_child()?).and_then(before_format),
        CALL_EXPR if a.first_child().is_some_and(|c| text[c.text_range()].split_whitespace().collect::<String>() == "string.format") => {
            lit(&a.children().find(|x| x.kind() == ARG_LIST)?.first_child()?).and_then(before_format)
        }
        _ => None,
    }?;
    (!prefix.is_empty()).then_some(prefix)
}

/// Whether a string is the key of `bag['key']` on a state bag: a read names
/// a key, it does not hold one a computed write may use.
fn state_read_key(text: &str, t: &SyntaxToken) -> bool {
    let Some(lit) = t.parent().filter(|l| l.kind() == LITERAL_EXPR) else { return false };
    lit.parent().is_some_and(|i| i.kind() == INDEX_EXPR && i.children().nth(1).as_ref() == Some(&lit) && i.first_child().is_some_and(|o| state_bag(text, &o)))
}

/// The key of `bag.key` / `bag['key']` on a state bag, and its range.
pub(crate) fn state_key(text: &str, e: &SyntaxNode) -> Option<(String, TextRange)> {
    if e.kind() != INDEX_EXPR || !state_bag(text, &e.first_child()?) {
        return None;
    }
    if e.children_with_tokens().any(|c| c.kind() == DOT) {
        let t = e.children_with_tokens().filter_map(|c| c.into_token()).filter(|t| t.kind() == NAME).last()?;
        return Some((t.text().to_string(), t.text_range()));
    }
    let k = e.children().nth(1).filter(|k| k.kind() == LITERAL_EXPR)?;
    Some((crate::util::unquote(text[k.text_range()].trim())?.to_string(), k.text_range()))
}

/// What may be a state bag where a key is written: `Some(Some(family))` for
/// a bag `state_family` reads, the `state` of a local set to `Entity(...)` or
/// `Player(...)` (`ent.state`), or a local set to one of these (`local bag =
/// Entity(veh).state`); `Some(None)` for another name ending in `state`
/// (`veh.state`, `entState`, a table `state`), whose literal keys count but
/// whose computed keys say nothing.
fn state_bag_like(text: &str, names: &Names, root: &SyntaxNode, o: &SyntaxNode) -> Option<Option<&'static str>> {
    // The value a local name is declared with.
    let init = |v: &SyntaxNode| {
        let tok = v.first_token().filter(|_| v.kind() == NAME_EXPR)?;
        let i = names.refs.partition_point(|r| r.range.start() < tok.text_range().start());
        let Target::Decl(d) = names.refs.get(i).filter(|r| r.range == tok.text_range())?.target else { return None };
        let decl = names.decls[d].range;
        let stat = crate::util::token_at(root, decl.start())?.parent_ancestors().find(|a| a.kind() == LOCAL_STAT)?;
        let at = stat.children().filter(|c| c.kind() == LOCAL_NAME).position(|c| c.text_range().contains_range(decl))?;
        stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(at)
    };
    let family = |v: &SyntaxNode| {
        if let Some(f) = state_family(text, v) {
            return Some(Some(f));
        }
        let t = text[v.text_range()].split_whitespace().collect::<String>();
        if !t.to_ascii_lowercase().ends_with("state") {
            return None;
        }
        // `ent.state` with `local ent = Entity(veh)`.
        let handle = (v.kind() == INDEX_EXPR && t.ends_with(".state")).then(|| v.first_child().and_then(|x| init(&x))).flatten();
        let call: Option<String> = handle.map(|h| text[h.text_range()].split_whitespace().collect());
        Some(match call.as_deref() {
            Some(c) if c.starts_with("Entity(") => Some("entity"),
            Some(c) if c.starts_with("Player(") => Some("player"),
            _ => None,
        })
    };
    // A local's declared value first: `local state = Player(src).state` is a
    // player bag, not a name that merely ends in `state`.
    match (family(o), init(o).and_then(|v| family(&v))) {
        (_, Some(Some(f))) => Some(Some(f)),
        (direct, declared) => direct.or(declared),
    }
}

/// A key `n` sets on a state bag or watches: `bag.key = v`, `bag.key += v`,
/// `bag:set('key', v, true)` (any receiver given a `replicated` flag),
/// `SetStateBagValue(bag, 'key', ...)`, `AddStateBagChangeHandler('key', ...)`;
/// `open_state_key` of the bag's family for a key that is no literal, on a
/// bag whose family is known. `bag` reads a receiver as `state_bag_like`.
fn state_writes(text: &str, n: &SyntaxNode, bag: impl Fn(&SyntaxNode) -> Option<Option<&'static str>>) -> Option<String> {
    let args = |c: &SyntaxNode| c.children().find(|x| x.kind() == ARG_LIST).map(|l| l.children().collect::<Vec<_>>()).unwrap_or_default();
    let key = |a: &SyntaxNode, family: Option<&str>| match a.kind() {
        LITERAL_EXPR => crate::util::unquote(text[a.text_range()].trim()).map(str::to_string),
        _ => family.map(|f| key_prefix(text, a).map_or_else(|| open_state_key(f), |p| open_state_prefix(f, &p))),
    };
    let literal = |a: Option<&SyntaxNode>| a.filter(|a| a.kind() == LITERAL_EXPR).and_then(|a| key(a, None));
    match n.kind() {
        INDEX_EXPR => {
            let compound = n.parent().is_some_and(|p| p.kind() == COMPOUND_ASSIGN_STAT && p.first_child().as_ref() == Some(n));
            if !compound {
                let stat = n.parent().filter(|p| p.kind() == ASSIGN_STAT).or_else(|| n.parent()?.parent().filter(|p| p.kind() == ASSIGN_STAT))?;
                let eq = stat.children_with_tokens().find(|c| c.kind() == EQ)?;
                if n.text_range().end() > eq.text_range().start() {
                    return None;
                }
            }
            let family = bag(&n.first_child()?)?;
            if n.children_with_tokens().any(|c| c.kind() == DOT) {
                let t = n.children_with_tokens().filter_map(|c| c.into_token()).filter(|t| t.kind() == NAME).last()?;
                return Some(t.text().to_string());
            }
            key(&n.children().nth(1)?, family)
        }
        METHOD_CALL_EXPR if method_name(n).is_some_and(|m| m.text() == "set") => {
            let a = args(n);
            let replicated = a.len() == 3 && a[2].kind() == LITERAL_EXPR && matches!(text[a[2].text_range()].trim(), "true" | "false");
            match bag(&n.first_child()?) {
                Some(Some(family)) => key(a.first()?, Some(family)),
                // A `replicated` flag on a receiver of unknown kind (`bag:set(k,
                // v, true)`, `ent.state:set(...)` with `bag`, `ent` parameters).
                _ if replicated => key(a.first()?, Some("any")),
                Some(None) => key(a.first()?, None),
                None => None,
            }
        }
        CALL_EXPR => match n.first_child().filter(|c| c.kind() == NAME_EXPR).map(|c| c.text().to_string()).as_deref() {
            Some("AddStateBagChangeHandler") => literal(args(n).first()),
            Some("SetStateBagValue") => literal(args(n).get(1)),
            _ => None,
        },
        _ => None,
    }
}

pub fn file_api(parse: &Parse, text: &str, names: &Names) -> FileApi {
    with_modules(finish(build(parse, text, names, false)), parse, names)
}

/// A `.tlua` module's links: the locals its imports declare and the locals
/// it exports, so a value read through an import is the module's own local.
fn with_modules(mut api: FileApi, parse: &Parse, names: &Names) -> FileApi {
    if !parse.is_tlua() {
        return api;
    }
    for imp in crate::tlua_modules::imports(parse, names) {
        if imp.all {
            if let Some(d) = imp.items.first().and_then(|i| i.decl) {
                api.imported_all.push((d as u32, imp.path.clone()));
            }
            continue;
        }
        for item in &imp.items {
            if let Some(d) = item.decl {
                api.imported.push((d as u32, imp.path.clone(), item.name.clone()));
            }
        }
    }
    for e in crate::tlua_modules::exports(parse, names).into_iter().filter(|e| !e.is_type) {
        if let Some(d) = e.decl {
            api.exported_locals.push((e.name, d as u32));
        }
    }
    let root = parse.syntax();
    for (alias, t) in &api.aliases {
        let DocType::Generic(op, args) = t else { continue };
        let [DocType::Name(v)] = args.as_slice() else { continue };
        if op != crate::luacats::OP_TYPEOF || v.contains('.') {
            continue;
        }
        let top = |d: &crate::names::Decl| root.covering_element(d.owner).ancestors().all(|a| a.kind() != FUNC_BODY);
        let owner = match names.decls.iter().position(|d| d.name == *v && matches!(d.kind, DeclKind::Local | DeclKind::LocalFunction) && top(d)) {
            Some(d) => Owner::Local(d as u32),
            None => Owner::Global(v.clone()),
        };
        api.typeof_binds.push((owner, alias.clone()));
    }
    api
}

/// The summary with every local kept, not only the file-level ones: the open
/// file's view, where the cursor is usually inside a function.
pub fn file_api_full(parse: &Parse, text: &str, names: &Names) -> FileApi {
    with_modules(finish(build(parse, text, names, true)), parse, names)
}

/// The full summary (`file_api_full`) and what the expression `e` is in it.
pub fn expr_ref(parse: &Parse, text: &str, names: &Names, e: &SyntaxNode) -> (FileApi, Ref) {
    let mut b = build(parse, text, names, true);
    let r = b.reference(e, 0);
    (with_modules(finish(b), parse, names), r)
}

fn build<'a>(parse: &Parse, text: &'a str, names: &'a Names, all: bool) -> Builder<'a> {
    let decls = names
        .decls
        .iter()
        .enumerate()
        .map(|(i, d)| (d.range.start(), i as u32))
        .collect();
    let root = parse.syntax();
    let decls: HashMap<TextSize, u32> = decls;
    let top = if all {
        (0..names.decls.len() as u32).collect()
    } else {
        root
        .children()
        .find(|c| c.kind() == BLOCK)
        .into_iter()
        .flat_map(|b| b.children())
        .filter(|s| {
            matches!(s.kind(), LOCAL_STAT | LOCAL_FUNCTION_STAT)
                || s.kind() == FUNCTION_STAT && s.children_with_tokens().any(|e| e.kind() == EXPORT_KW)
        })
        .flat_map(|s| {
            // `local a, b` names, the name of `local function f` or of a
            // `.tlua` `export function f`.
            let names: Vec<SyntaxToken> = match s.kind() {
                LOCAL_STAT => s.children().filter(|c| c.kind() == LOCAL_NAME).filter_map(|c| c.first_token()).collect(),
                FUNCTION_STAT => s.children().find(|c| c.kind() == FUNC_NAME).and_then(|n| n.first_token()).into_iter().collect(),
                _ => s.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).take(1).collect(),
            };
            names.into_iter().filter_map(|t| decls.get(&t.text_range().start()).copied()).collect::<Vec<_>>()
        })
        // A `.tlua` import is a file-level local too (`function M:f()` on
        // an imported class table adds to it, as on its global).
        .chain(crate::tlua_modules::imports(parse, names).into_iter().flat_map(|i| i.items).filter_map(|i| i.decl).map(|d| d as u32))
        .collect()
    };
    let mut b = Builder {
        text,
        names,
        root: root.clone(),
        typed: HashMap::default(),
        bound: HashMap::default(),
        inner: HashMap::default(),
        callback_names: Vec::new(),
        cb_params: HashMap::default(),
        api: FileApi::default(),
        funcs: HashMap::default(),
        tables: HashMap::default(),
        top,
        decls,
        returns: Vec::new(),
        wrappers: Vec::new(),
        nui_senders: Vec::new(),
        tlua: parse.is_tlua(),
    };
    let mut event_like: Vec<(u32, String)> = Vec::new();
    let mut name_seen = crate::fx::HashSet::default();
    let tlua = parse.is_tlua();
    for e in root.descendants_with_tokens() {
        match e {
            // `.tlua` types are no values: `declare event 'a:b'(...)` names no
            // event the code passes around, a `'a' | 'b'` type no string key.
            rowan::NodeOrToken::Token(t) if tlua && matches!(t.kind(), STRING | LONG_STRING) && t.parent_ancestors().any(|a| a.kind().is_erased()) => {}
            rowan::NodeOrToken::Node(n) => {
                if let Some(k) = state_writes(text, &n, |o| state_bag_like(text, names, &root, o)).filter(|k| !b.api.state_keys.contains(k)) {
                    b.api.state_keys.push(k);
                }
                b.stat(&n)
            }
            rowan::NodeOrToken::Token(t) => {
                if t.kind() == STRING && t.text().contains("__cfx_export_") {
                    b.export_event(&t);
                }
                if matches!(t.kind(), STRING | LONG_STRING) && t.text().as_bytes().windows(5).any(|w| w.eq_ignore_ascii_case(b"table")) {
                    let lower = t.text().to_ascii_lowercase();
                    if lower.contains("alter") || lower.contains("create table") {
                        for (table, cols) in crate::sql_schema::tables(t.text()) {
                            let table = table.strip_prefix(crate::sql_schema::ALTERED).unwrap_or(&table).to_string();
                            for c in cols {
                                let k = format!("{table}.{}", c.name.to_ascii_lowercase());
                                if !b.api.sql_columns.contains(&k) {
                                    b.api.sql_columns.push(k);
                                }
                            }
                        }
                    }
                }
                if t.kind() == STRING
                    && t.text().len() <= 130
                    && t.text().contains(':')
                    && let Some(s) = string_value(text, &t)
                    && !s.contains(char::is_whitespace)
                    && !s.contains("//")
                {
                    event_like.push((u32::from(t.text_range().start()), s));
                }
                if matches!(t.kind(), STRING | LONG_STRING)
                    && t.text().len() <= 70
                    && !state_read_key(text, &t)
                    && let Some(s) = string_value(text, &t).or_else(|| crate::util::long_body(t.text()).map(str::to_string))
                    && s.len() <= 64
                    && s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && name_seen.insert(s.clone())
                {
                    b.api.name_strings.push(s);
                }
            }
        }
    }
    let mut seen = crate::fx::HashSet::default();
    b.api.passed.retain(|r| seen.insert(r.clone()));
    // Event-like strings that are not the name argument of an event call.
    let calls: crate::fx::HashSet<u32> =
        b.api.events_handled.iter().chain(&b.api.events_triggered).map(|(_, o)| *o).chain(b.callback_names.iter().copied()).collect();
    for (o, s) in event_like {
        if !calls.contains(&o) && !b.api.event_strings.contains(&s) {
            b.api.event_strings.push(s);
        }
    }
    b
}

fn finish(mut b: Builder) -> FileApi {
    // Returns and wrappers of functions met as values.
    for (body, r) in std::mem::take(&mut b.returns) {
        if let Some(&f) = b.funcs.get(&body) {
            let f = &mut b.api.funcs[f as usize];
            if f.ret.is_none() {
                f.ret = Some(r);
            }
        }
    }
    for (body, w) in std::mem::take(&mut b.wrappers) {
        if let Some(&f) = b.funcs.get(&body) {
            b.api.funcs[f as usize].wrapper = Some(w);
        }
    }
    for (body, n) in std::mem::take(&mut b.nui_senders) {
        if let Some(&f) = b.funcs.get(&body) {
            b.api.funcs[f as usize].nui = n;
        }
    }
    // A field set again to a value the summary cannot follow adds nothing.
    let mut seen = crate::fx::HashSet::default();
    let defs = std::mem::take(&mut b.api.defs);
    b.api.defs = defs
        .into_iter()
        .filter(|d| d.value != Ref::Unknown || seen.insert((d.owner.clone(), d.path.clone())))
        .collect();
    // `.tlua` `declare global name: T`: the global has that type, as a
    // `---@type` above its definition gives it.
    if b.text.contains("declare") {
        for (name, ty, at) in crate::tlua::declarations(&b.root).globals {
            b.api.defs.push(Def { owner: Owner::Global(name), path: Vec::new(), value: Ref::Doc(ty), offset: at, doc: String::new(), cast: true });
        }
    }
    b.api.defs.sort_by(|a, b| a.owner.cmp(&b.owner));
    b.api.defs.shrink_to_fit();
    b.api.classes = doc_classes(b.text);
    b.api.doc_names = doc_type_names(b.text);
    // `.tlua`: `interface` and `type`.
    if b.text.contains("interface") {
        b.api.classes.extend(crate::tlua::interfaces(&b.root));
    }
    if b.text.contains("type") {
        b.api.doc_names.extend(crate::tlua::type_aliases(&b.root).into_iter().map(|(n, ..)| n));
    }
    b.api.aliases = crate::types::file_aliases(&b.root, b.text);
    // `.tlua` `declare`: a declared state key counts as set.
    // `.lua`: `---@event`, `---@state`, `---@export` tags.

    let tlua = b.tlua;
    let tags = !tlua && (b.text.contains("---@event") || b.text.contains("---@state") || b.text.contains("---@export"));
    if (tlua && b.text.contains("declare")) || tags {
        b.api.declared = if tags { crate::luacats::fivem_declarations(b.text) } else { crate::tlua::declarations(&b.root) };
        for (_, key, _) in &b.api.declared.states {
            if !b.api.state_keys.contains(key) {
                b.api.state_keys.push(key.clone());
            }
        }
    }
    b.api.funcs.shrink_to_fit();
    let mut inner: Vec<(u32, Ref)> = b.inner.drain().collect();
    inner.sort_unstable_by_key(|(d, _)| *d);
    b.api.inner = inner;
    b.api
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api(text: &str) -> FileApi {
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        file_api(&p, text, &n)
    }

    /// An `interface` and an exact `---@class` with the same fields differ:
    /// one fits by shape, the other by name, so dependents are checked again.
    #[test]
    fn an_interface_is_another_shape_than_an_exact_class() {
        let tapi = |text: &str| {
            let p = cfx_lua_syntax::parse_tlua(text);
            let n = crate::names(&p, text);
            file_api(&p, text, &n)
        };
        let i = tapi("interface X { a: number }\n");
        let mut c = i.clone();
        c.classes[0].interface = false;
        assert!(!i.same_shape(&c));
    }

    /// A local declared in a function body shifts the numbers of the locals
    /// after it, not what the file defines; a definition that now refers to
    /// another local differs.
    #[test]
    fn a_local_in_a_body_keeps_the_shape() {
        let a = api("local function f()\n  return 1\nend\nlocal M = {}\nM.f = f\nM.t = {}\nreturn M\n");
        let b = api("local function f()\n  local x = {}\n  return 1\nend\nlocal M = {}\nM.f = f\nM.t = {}\nreturn M\n");
        assert!(a.same_shape(&b));
        let c = api("local function f()\n  return 1\nend\nlocal M = {}\nlocal g = f\nM.f = M\nM.t = {}\nreturn M\n");
        assert!(!a.same_shape(&c));
    }

    #[test]
    fn casts_type_what_they_define() {
        // A cast on a definition is its type; a cast on `require` in a field
        // keeps the module, and only a weak cast leaves a table as it is.
        let a = api("local M = {}\nM.lib = require 'mod.a' --[[@as Narrow]]\nM.t = { x = 1 } --[[@as table]]\nA, B = 1, {} --[[@as State]]\nreturn M\n");
        let lib = a.defs.iter().find(|d| d.path == ["lib"]).unwrap();
        assert_eq!(lib.value, Ref::Doc(crate::luacats::DocType::Name("Narrow".into())));
        assert!(lib.cast);
        assert!(a.defs.iter().any(|d| d.path == ["t"] && !d.cast && matches!(d.value, Ref::Table(_))));
        assert!(a.defs.iter().any(|d| d.owner == Owner::Global("B".into()) && d.cast));
        assert!(a.defs.iter().any(|d| d.owner == Owner::Global("A".into()) && !d.cast));
        // A local's `require` keeps its module, cast or not: `return lib` is it.
        let b = api("local lib = require 'mod.a' --[[@as Narrow]]\nreturn lib\n");
        assert_eq!(b.ret, Some(Ref::Local(0)));
        let c = api("local lib = require 'mod.a' --[[@as Narrow]]\nlocal M = { lib = lib }\nreturn M\n");
        assert!(c.defs.iter().any(|d| d.path == ["lib"] && d.value == Ref::Local(0)));
    }

    #[test]
    fn defs_and_values() {
        let a = api(
            "---Adds money.\n---@deprecated use Pay\nfunction Core.Functions.AddMoney(src, amount) end\nlocal M = {}\nM.x = require 'mod.a'\nlocal T = setmetatable({ a = 1, b = function(y) return y end }, mt)\nreturn M\n",
        );
        let d = &a.defs[0];
        assert_eq!((d.owner.clone(), d.path.clone()), (Owner::Global("Core".into()), vec!["Functions".into(), "AddMoney".into()]));
        assert_eq!(deprecated(&d.doc), Some("use Pay"));
        assert_eq!(a.funcs[0].params, ["src", "amount"]);
        assert!(a.defs.iter().any(|d| d.path == ["x"] && d.value == Ref::Require("mod.a".into())));
        assert!(a.defs.iter().any(|d| d.owner == Owner::Table(1) && d.path == ["b"]));
        assert_eq!(a.ret, Some(Ref::Local(2)), "params src, amount come first");
        assert_eq!(a.deprecated_names().collect::<Vec<_>>(), ["AddMoney"]);
    }

    #[test]
    fn env_and_g_fields_are_globals() {
        let a = api("local t = {}
_ENV.T = t
_G.U = 1
_ENV._G.V = 2
function _G.W.f() end
");
        let globals: Vec<(String, Vec<String>)> = a
            .defs
            .iter()
            .filter_map(|d| match &d.owner {
                Owner::Global(g) => Some((g.clone(), d.path.clone())),
                _ => None,
            })
            .collect();
        for want in [("T", vec![]), ("U", vec![]), ("V", vec![]), ("W", vec!["f".to_string()])] {
            assert!(globals.contains(&(want.0.to_string(), want.1.clone())), "{want:?} in {globals:?}");
        }
        assert!(!globals.iter().any(|(g, _)| g == "_ENV" || g == "_G"), "{globals:?}");
        // A local `_ENV` is a table like any other.
        let a = api("local _ENV = {}
_ENV.X = 1
");
        assert!(!a.defs.iter().any(|d| d.owner == Owner::Global("X".into())));
    }

    #[test]
    fn exports_and_wrappers() {
        let a = api(
            "local Core = {}\nexports('GetCore', function() return Core end)\nlocal function reg(name, fn) exports(name, fn) end\nreg('Other', print)\nfor k, v in pairs(Core.Functions) do exports(k, v) end\nlocal X = exports['qb-core']:GetCoreObject()\nlocal function w(n, cb) AddEventHandler(('__cfx_export_other-res_%s'):format(n), function(set) set(cb) end) end\nTriggerServerEvent('a:b', 1)\nRegisterNetEvent('c:d', function() end)\n",
        );
        assert_eq!(a.exports[0].name, "GetCore");
        let Ref::Func(f) = a.exports[0].value else { panic!() };
        assert_eq!(a.funcs[f as usize].ret, Some(Ref::Local(0)));
        assert!(a.funcs.iter().any(|f| f.wrapper == Some(Wrapper { resource: None, derived: false })));
        assert!(a.funcs.iter().any(|f| f.wrapper == Some(Wrapper { resource: Some("other-res".into()), derived: false })));
        assert_eq!(a.export_calls.len(), 0, "`reg` does not say export");
        assert_eq!(a.exports_from, [Ref::Field(Box::new(Ref::Local(0)), "Functions".into())]);
        assert!(a.dynamic_exports);
        assert!(a.defs.iter().any(|d| d.value == Ref::Call(Box::new(Ref::Export("qb-core".into(), "GetCoreObject".into())))));
        assert_eq!(a.events_triggered[0].0, "a:b");
        assert_eq!(a.events_handled[0].0, "c:d");
        let a = api("TriggerEvent('a:b')\nTriggerServerEvent('c:d', 1)\nTriggerServerEvent('c:d', 2)\nlocal names = { buy = 'res:buy', url = 'https://x.y', sql = 'a: b' }\nRegisterNetEvent('e:f')\n");
        assert_eq!((a.fired_locally.as_slice(), a.server_bound.as_slice(), a.event_strings.as_slice()), (&["a:b".to_string()][..], &["c:d".to_string()][..], &["res:buy".to_string()][..]));
        let a = api("function Export(name, fn)\n  local upper = name:sub(1, 1):upper() .. name:sub(2)\n  exports(upper, fn)\nend\n");
        assert_eq!(a.funcs[0].wrapper, Some(Wrapper { resource: None, derived: true }));
        let a = api("for i = 1, #names do Export(names[i], fn) end\n");
        assert_eq!(a.dynamic_export_calls, [Ref::Global("Export".into())]);
        let a = api("local createExport = require 'export-function'\ncreateExport('GetCoreObject', function() return 1 end)\n");
        assert_eq!(a.export_calls[0].name, "GetCoreObject");
        assert_eq!(a.export_calls[0].callee, Ref::Local(0));
    }

    #[test]
    fn deep_input_stays_bounded() {
        let mut t = String::from("x = ");
        t.push_str(&"{ a = ".repeat(5_000));
        t.push('1');
        t.push_str(&" }".repeat(5_000));
        t.push_str("\ny = a");
        t.push_str(&".b".repeat(20_000));
        t.push('\n');
        let a = api(&t);
        assert!(a.defs.len() < 100);
    }
}
