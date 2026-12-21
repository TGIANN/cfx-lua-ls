//! The type of a name in one file, as LuaLS shows it (`integer`, `string|nil`,
//! `xPlayer`, `fun(a: string):boolean`): literals and operators, a local's
//! first value (or every value written when it starts empty), `---@type`,
//! `---@class`, `---@param`, `---@return` and `---@alias`, what a function of the
//! file returns, fields of table constructors and classes, `pairs` / `ipairs`
//! loops, and the library's `---@return` for globals the file does not define.
//! Other files are not read here: the workspace query does that.
//!
//! Every step is depth capped; what the cap or a missing rule leaves is
//! `unknown`.

use crate::fx::HashMap;
use crate::luacats::{DocType as T, FunType, Key, Tag};
use crate::names::{Access, DeclKind, Names, Target};
use crate::{Parse, TextRange, TextSize};
use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::{SyntaxNode, SyntaxToken};
use std::cell::{Cell, RefCell};

mod hover;
mod infer;
mod infer_bodies;
mod infer_calls;
mod infer_effects;
mod infer_exprs;
mod infer_fields;
mod infer_flow;
mod infer_globals;
mod infer_library;
mod infer_ops;
mod infer_params;
mod infer_tables;
mod infer_values;
mod lint_assign;
mod lint_async;
mod lint_fields;
mod lint_nil;
mod lint_operands;
mod lint_signatures;
mod lint_strict;
mod lint_tables;
mod view;

/// Calls that read a table without giving it keys (`pairs(M)`, `print(M)`,
/// sending it: `json.encode(M)`, `TriggerClientEvent('x', src, M)`).
const KEY_SAFE_CALLS: &[&str] = &[
    "pairs",
    "ipairs",
    "next",
    "print",
    "type",
    "tostring",
    "json.encode",
    "msgpack.pack",
    "TriggerEvent",
    "TriggerClientEvent",
    "TriggerServerEvent",
    "TriggerLatentClientEvent",
    "TriggerLatentServerEvent",
];

const MAX_DEPTH: usize = 40;
const FLOW_BUDGET: usize = 20_000;
/// The statements the flow walk may look at in a whole file, all reads and
/// checks together: past it each read keeps what it has (an obfuscated
/// one-line file has millions of reads).
const FLOW_TOTAL: usize = 4_000_000;

/// One `return` of a function, for two of its positions: whether the
/// tested one is truthy, whether the other is set (None: not known), and
/// whether the tested one is a literal `false`.
type Pair = (Option<bool>, Option<bool>, bool);
/// Every `return` of a function as a `Pair`; None when a count is open.
type Pairs = Option<Vec<Pair>>;

/// What an earlier statement does to a local, seen from a later read.
#[derive(Clone)]
enum Effect {
    /// Sets it (or declares it): the walk stops here with this type.
    Set(T),
    /// The read only happens when it is not nil (`x ~= nil`).
    NonNil,
    /// The read only happens when it is truthy (`if x`, `not x or ...`): not
    /// nil, not `false`.
    Truthy,
    /// It may hold these values too (written inside a branch or loop).
    Also(Vec<T>),
    /// `if not x then x = V end`: not nil, or `V`.
    Fill(Vec<T>),
    /// `---@cast x +string, -?`.
    Cast(Vec<(char, T)>),
    /// `if type(x) == 'string' then x = f(x) end`: what the condition being
    /// false leaves, or the value written in the branch.
    Either(Box<Effect>, Vec<T>),
    /// `if type(x) == 'string' then`.
    Narrow(T),
    /// `if type(x) ~= 'string' then`, the `else` of `if type(x) == 'string'`:
    /// not of that type.
    Exclude(T),
    /// The read only happens when it is falsy (`if not x`, the `else` of
    /// `if x`): nil or `false`.
    Falsy,
    /// The read only happens when it is nil (`if x == nil`).
    Nil,
    /// Not this class (`obj.type == 'a'` false where only `A` has `type: 'a'`).
    Drop(T),
    /// The read cannot happen (`not x and x`): nothing is left.
    Never,
    /// An `if` above tested it (`if x ~= nil then ... end`): LuaLS's two
    /// branches merge back as `T|nil`, no longer `T?`.
    Split,
    /// These, in order (`while not x do x = f() end`: what the loop writes,
    /// then what its ending says).
    Then(Vec<Effect>),
    /// One of these held (`type(x) == 'table' or type(x) == 'string'`): what
    /// each leaves, together.
    Any(Vec<Effect>),
    /// It holds one of these values (what the returns of `local ok, v = f()`
    /// that fit a test of `ok` give for `v`): the members of its type no such
    /// value can be go.
    Within(T),
}

/// Whether the effect writes the local (rather than telling what a test
/// found).
fn writes_in(e: &Effect) -> bool {
    match e {
        Effect::Set(_) | Effect::Also(_) | Effect::Fill(_) | Effect::Either(..) | Effect::Cast(_) => true,
        Effect::Then(es) | Effect::Any(es) => es.iter().any(writes_in),
        _ => false,
    }
}

/// Without nil and `false` (`boolean` is `true`).
fn truthy(t: T) -> T {
    match non_nil(t) {
        T::Union(parts) => {
            let kept: Vec<T> = parts
                .into_iter()
                .filter(|p| !matches!(p, T::Bool(false)))
                .map(|p| if is(&p, "boolean") { T::Bool(true) } else { p })
                .collect();
            // Nothing left (`false|nil`): no value gets there, as `Effect::Never`.
            if kept.is_empty() { unknown() } else { union(kept) }
        }
        t if is(&t, "boolean") => T::Bool(true),
        // `local x = false` / `local x = nil`, `x and x.y`: no value gets
        // there (LuaLS reports nothing).
        T::Bool(false) => unknown(),
        t if is(&t, "nil") => unknown(),
        t => t,
    }
}

/// What a message shows of a field read `truthy` leaves: its type without nil
/// and `false`, `boolean` kept (LuaLS shows `true`, which the field never
/// promised).
fn truthy_shown(t: T) -> T {
    let kept: Vec<T> =
        members_of(&non_nil(t)).into_iter().filter(|p| !matches!(p, T::Bool(false)) && !is(p, "nil")).collect();
    if kept.is_empty() { unknown() } else { union(kept) }
}

/// LuaLS's `node:alwaysTruthy()`: a known type none of whose members may be nil
/// or false (`boolean`, `any` and `unknown` may).
fn always_truthy(t: &T) -> bool {
    let members = members_of(t);
    !members.is_empty()
        && members.iter().all(|m| match m {
            T::Name(n) => !matches!(n.as_str(), "nil" | "false" | "any" | "boolean" | "unknown"),
            T::Bool(b) => *b,
            T::Dots => false,
            _ => true,
        })
}

/// Only nil and `false` (`boolean` is `false`); `nil_only`: only nil.
fn falsy(t: T, nil_only: bool) -> T {
    if has_unknown(&t) || mentions_any(&t) {
        return t;
    }
    let kept: Vec<T> = members_of(&t)
        .into_iter()
        .filter_map(|m| match m {
            T::Name(n) if n == "nil" => Some(name("nil")),
            T::Name(n) if n == "boolean" && !nil_only => Some(T::Bool(false)),
            T::Bool(false) if !nil_only => Some(T::Bool(false)),
            _ => None,
        })
        .collect();
    union(kept)
}

/// A table by the local holding it (its declaration) or by its global name.
type TableId = (Option<usize>, String);

/// What a write adds to a table (`Infer::added_value`): nothing, part of the
/// value, or all of it.
enum Added {
    Own,
    Part(T),
    Whole,
}

/// The writes into a table (`Infer::table_writes`).
type TableWrites = Vec<(Option<Key>, T)>;

/// The members of a type (`A` of `A`, `A` and nil of `A?`, the parts of `A|B`).
fn members_of(t: &T) -> Vec<T> {
    match t {
        // `(string|false)?`: its members are `string`, `false` and `nil`.
        T::Optional(i) => members_of(i).into_iter().chain(std::iter::once(name("nil"))).collect(),
        T::Union(ps) => ps.iter().flat_map(members_of).collect(),
        t => vec![t.clone()],
    }
}

/// A union where `boolean` takes in `true` and `false`.
fn bool_union(parts: Vec<T>) -> T {
    let has_bool = parts.iter().flat_map(members_of).any(|m| is(&m, "boolean"));
    let parts = parts.iter().flat_map(members_of).filter(|m| !(has_bool && matches!(m, T::Bool(_)))).collect();
    union(parts)
}

/// The first names of the `typeof x.y` types in the file's doc comments.
pub(crate) fn typeof_heads(root: &SyntaxNode) -> Vec<String> {
    let mut out = Vec::new();
    for t in root.descendants_with_tokens().filter_map(|e| e.into_token()) {
        let words: Vec<&str> = if t.kind() == COMMENT && t.text().starts_with("---") && t.text().contains("typeof") {
            t.text().split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.')).collect()
        } else {
            continue;
        };
        for w in words.windows(2).filter(|w| w[0] == "typeof") {
            let head = w[1].split('.').next().unwrap_or_default();
            if !head.is_empty() {
                out.push(head.to_string());
            }
        }
    }
    out
}

/// Whether a table constructor sets the named field (`{ id = 1 }`).
fn sets_field(table: &SyntaxNode, field: &str) -> bool {
    table.children().filter(|f| f.kind() == FIELD_NAMED).any(|f| {
        f.children_with_tokens()
            .filter_map(|x| x.into_token())
            .find(|t| t.kind() == NAME)
            .is_some_and(|t| t.text() == field)
    })
}

/// `v as const` written with literals only, read from the syntax: a table
/// constructor as a shape of `readonly` literal fields, a list as a tuple. None
/// when a value is not a literal. Other files see a global's `as const` so.
pub(crate) fn const_literal_shape(v: &SyntaxNode, depth: usize) -> Option<T> {
    let v = unwrap_value(v.clone());
    if v.kind() != TABLE_EXPR {
        return const_literal(&v);
    }
    if depth > 8 {
        return None;
    }
    let fields: Vec<SyntaxNode> = v.children().collect();
    if !fields.is_empty() && fields.iter().all(|f| f.kind() == FIELD_POS) {
        return fields
            .iter()
            .map(|f| f.first_child().and_then(|x| const_literal_shape(&x, depth + 1)))
            .collect::<Option<Vec<_>>>()
            .map(T::Tuple);
    }
    let mut out = Vec::new();
    let mut pos = 0;
    for f in &fields {
        let key = const_key(f, &mut pos)?;
        let ty = const_literal_shape(&f.children().last()?, depth + 1)?;
        out.push(crate::luacats::TableField { key, ty: readonly(ty), optional: false });
    }
    Some(T::Table(out))
}

/// A field's key in an `as const` shape: its name, or `[n]` for the n-th
/// positional value (`{ 'a', x = 1 }` is `{ [1]: 'a', x: 1 }`).
fn const_key(f: &SyntaxNode, pos: &mut i64) -> Option<Key> {
    match f.kind() {
        FIELD_POS => {
            *pos += 1;
            Some(Key::Index(T::Int(*pos)))
        }
        FIELD_NAMED => f
            .children_with_tokens()
            .filter_map(|x| x.into_token())
            .find(|t| t.kind() == NAME)
            .map(|t| Key::Name(t.text().to_string())),
        _ => None,
    }
}

/// A literal as `as const` keeps it: `-1` too, a fractional number as `number`.
fn const_literal(v: &SyntaxNode) -> Option<T> {
    if v.kind() == UNARY_EXPR && v.first_token().is_some_and(|t| t.kind() == MINUS) {
        return match const_literal(&v.first_child()?)? {
            T::Int(i) => i.checked_neg().map(T::Int),
            t if is(&t, "number") => Some(t),
            _ => None,
        };
    }
    literal_type(v).or_else(|| {
        (v.kind() == LITERAL_EXPR && v.first_token().is_some_and(|t| t.kind() == NUMBER)).then(|| name("number"))
    })
}

/// `v --@as const`, `v --[[@as const]]`.
fn is_const_cast(v: &SyntaxNode) -> bool {
    cast_after(v).is_some_and(|t| is(&t, "const"))
}

/// The value inside `(v)`, `v as T`, `v!` and `v satisfies T`.
fn unwrap_value(v: SyntaxNode) -> SyntaxNode {
    match v.kind() {
        PAREN_EXPR => match v.first_child() {
            Some(inner) => unwrap_value(inner),
            None => v,
        },
        _ => v,
    }
}

/// `T` as a `readonly` field's type.
fn readonly(t: T) -> T {
    if is_readonly(&t) { t } else { T::Generic(crate::luacats::OP_READONLY.to_string(), vec![t]) }
}

fn is_readonly(t: &T) -> bool {
    match t {
        T::Generic(n, _) => n == crate::luacats::OP_READONLY,
        T::Optional(inner) => is_readonly(inner),
        _ => false,
    }
}

/// The operator of a binary expression.
/// A memo answer of `Infer`, for `open_memo` / `close_memo`.
#[derive(Clone, PartialEq, Eq, Hash)]
enum MemoKey {
    Decl(usize),
    Global(String),
    Expr((TextRange, cfx_lua_syntax::SyntaxKind)),
    Body(TextRange),
    Pair((TextRange, usize, usize)),
}

/// Whether `e` is the literal `nil`.
fn is_nil_literal(e: &SyntaxNode) -> bool {
    e.kind() == LITERAL_EXPR && e.first_token().is_some_and(|t| t.kind() == NIL_KW)
}

/// How code a call runs may reach a local table (`Infer::reachable_table`).
#[derive(Default)]
struct Reach {
    /// Stored elsewhere, or handed on by a function that captures it: any
    /// field.
    anywhere: bool,
    /// The fields functions that capture it write (None: a computed key).
    fields: Vec<Option<String>>,
}

/// One field of one local, followed through the statements before a read
/// (`Infer::field_flow`).
struct FieldFlow<'i, 'a> {
    inf: &'i Infer<'a>,
    d: usize,
    field: &'i str,
    same: &'i dyn Fn(&SyntaxNode) -> bool,
    /// Other code may reach the table (`Infer::reachable_table`): any call
    /// may set the field.
    reachable: bool,
    /// The field's declared type: a write narrows it to the members the value
    /// may be; one that cannot be any leaves it (the write is the mismatch,
    /// as LuaLS keeps the field's type).
    declared: &'i T,
}

impl FieldFlow<'_, '_> {
    /// What statement `s` does to the field: Some(None) nothing, None what
    /// the walk cannot follow.
    fn stat(&self, s: &SyntaxNode) -> Option<Option<Effect>> {
        let inf = self.inf;
        let home = s.ancestors().find(|a| a.kind() == FUNC_BODY);
        let r = s.text_range();
        // The local written again (not in a function `s` makes).
        let from = inf.names.refs.partition_point(|x| x.range.start() < r.start());
        let local_written = inf.names.refs[from..].iter().take_while(|x| x.range.start() < r.end()).any(|x| {
            x.target == Target::Decl(self.d)
                && matches!(x.access, Access::Write | Access::ReadWrite)
                && r.contains_range(x.range)
                && crate::util::token_at(&inf.root, x.range.start())
                    .and_then(|t| t.parent_ancestors().find(|a| a.kind() == FUNC_BODY))
                    == home
        });
        if local_written {
            return None;
        }
        // The local handed to a call (an argument, a method's receiver), here
        // or in a function `s` makes: the call may set the field to anything
        // its type allows, so the walk starts from the declared type there.
        let handed = inf.names.refs[from..].iter().take_while(|x| x.range.start() < r.end()).any(|x| {
            x.target == Target::Decl(self.d)
                && r.contains_range(x.range)
                && crate::util::token_at(&inf.root, x.range.start()).and_then(|t| t.parent()).is_some_and(|e| {
                    e.kind() == NAME_EXPR
                        && e.parent().is_some_and(|p| {
                            p.kind() == ARG_LIST
                                || (p.kind() == METHOD_CALL_EXPR && p.first_child().as_ref() == Some(&e))
                        })
                })
        });
        if handed {
            return Some(Some(Effect::Set(self.declared.clone())));
        }
        // A call here, when other code holds the table (a closure that sets
        // the field, a global): it may have set it. A write of the field
        // after its value's call (`t.f = get()`) still gives that value.
        if self.reachable
            && self.calls(s)
            && !(s.kind() == ASSIGN_STAT
                && s.children().find(|c| c.kind() == VAR_LIST).is_some_and(|l| l.children().any(|v| (self.same)(&v))))
        {
            return Some(Some(Effect::Set(self.declared.clone())));
        }
        if !inf.text[r].contains(self.field) {
            return Some(None);
        }
        match s.kind() {
            ASSIGN_STAT => {
                let vars: Vec<SyntaxNode> =
                    s.children().find(|c| c.kind() == VAR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                let Some(i) = vars.iter().rposition(|v| (self.same)(v)) else { return Some(None) };
                let values: Vec<SyntaxNode> =
                    s.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                match values.get(i) {
                    // The last value of a list fills the rest: a call's later returns.
                    Some(v)
                        if i + 1 < values.len() || !matches!(v.kind(), CALL_EXPR | METHOD_CALL_EXPR | VARARG_EXPR) =>
                    {
                        // A table constructor, a value of no known type: the
                        // declared type (as a typed local keeps it).
                        if v.kind() == TABLE_EXPR {
                            return Some(Some(Effect::Set(non_nil(self.declared.clone()))));
                        }
                        let t = inf.expr_type(v);
                        if has_unknown(&t) || mentions_any(&t) {
                            return Some(Some(Effect::Set(self.declared.clone())));
                        }
                        // The members of the declared type the value may be:
                        // `true` in `boolean|Snd|nil` leaves `boolean`, a
                        // `table` in `table<K, V>` leaves `table<K, V>`; none
                        // (the write is the mismatch) leaves it all.
                        let vals = members_of(&t);
                        let kept: Vec<T> = inf
                            .open_aliases(members_of(self.declared))
                            .into_iter()
                            .filter(|m| vals.iter().any(|v| inf.cast(v, m, 0) != Some(false)))
                            .collect();
                        Some(Some(Effect::Set(if kept.is_empty() { self.declared.clone() } else { union(kept) })))
                    }
                    Some(_) => None,
                    None if values
                        .last()
                        .is_some_and(|v| matches!(v.kind(), CALL_EXPR | METHOD_CALL_EXPR | VARARG_EXPR)) =>
                    {
                        None
                    }
                    None => Some(Some(Effect::Set(name("nil")))),
                }
            }
            IF_STAT => self.branches(s),
            _ => (!self.writes(s)).then_some(None),
        }
    }

    /// Whether `node` makes a call, outside the functions it makes.
    fn calls(&self, node: &SyntaxNode) -> bool {
        let home = node.ancestors().find(|a| a.kind() == FUNC_BODY);
        node.descendants()
            .filter(|n| matches!(n.kind(), CALL_EXPR | METHOD_CALL_EXPR))
            .any(|n| n.ancestors().find(|a| a.kind() == FUNC_BODY) == home)
    }

    /// Whether `node` writes the field, outside the functions it makes.
    fn writes(&self, node: &SyntaxNode) -> bool {
        let home = node.ancestors().find(|a| a.kind() == FUNC_BODY);
        node.descendants()
            .filter(|n| matches!(n.kind(), VAR_LIST | COMPOUND_ASSIGN_STAT))
            .filter(|n| n.ancestors().find(|a| a.kind() == FUNC_BODY) == home)
            .any(|n| n.children().any(|v| (self.same)(&v)))
    }

    /// An `if`: for each branch that falls through, the tests it passed and
    /// what its statements do.
    fn branches(&self, s: &SyntaxNode) -> Option<Option<Effect>> {
        let inf = self.inf;
        let leaves = |block: &SyntaxNode| {
            block.children().last().is_some_and(|l| {
                matches!(l.kind(), RETURN_STAT | BREAK_STAT | GOTO_STAT)
                    || l.kind() == CALL_STAT
                        && l.first_child()
                            .and_then(|c| c.first_child())
                            .is_some_and(|c| matches!(inf.builtin(&c).as_ref(), "error" | "os.exit"))
            })
        };
        let block_of = |c: &SyntaxNode| c.children().find(|b| b.kind() == BLOCK);
        let mut arms: Vec<(SyntaxNode, SyntaxNode)> = vec![(s.first_child()?, block_of(s)?)];
        for c in s.children().filter(|c| c.kind() == ELSEIF_CLAUSE) {
            arms.push((c.first_child()?, block_of(&c)?));
        }
        let else_block = s.children().find(|c| c.kind() == ELSE_CLAUSE).and_then(|c| block_of(&c));
        let test = |c: &SyntaxNode, truth: bool| inf.field_type_effect(c, self.same, truth);
        let tests = arms.iter().any(|(c, _)| test(c, true).is_some() || test(c, false).is_some());
        if !tests && !self.writes(s) {
            return Some(None);
        }
        // What a branch's statements do, in order.
        let inner = |block: &SyntaxNode| -> Option<Vec<Effect>> {
            let mut out = Vec::new();
            for st in block.children() {
                out.extend(self.stat(&st)?);
            }
            Some(out)
        };
        let mut kept = Vec::new();
        let mut before: Vec<Effect> = Vec::new();
        for (cond, block) in &arms {
            if !leaves(block) {
                let mut steps = before.clone();
                steps.extend(test(cond, true));
                steps.extend(inner(block)?);
                kept.push(Effect::Then(steps));
            }
            before.extend(test(cond, false));
        }
        match &else_block {
            Some(block) if leaves(block) => {}
            Some(block) => {
                before.extend(inner(block)?);
                kept.push(Effect::Then(before));
            }
            None => kept.push(Effect::Then(before)),
        }
        // Every branch leaves: nothing gets past the `if`.
        Some(Some(if kept.is_empty() { Effect::Never } else { Effect::Any(kept) }))
    }
}

/// See `FileTypes::weighed`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Weighed {
    /// Its own type, which the expression fixes (a literal, a call).
    Plain,
    /// A type a doc gives it: reported when no member fits.
    Doc,
    /// Only inferred, where the inference holds: reported when no member fits.
    Inferred,
    /// Not weighed.
    Not,
}

fn bin_op(e: &SyntaxNode) -> Option<cfx_lua_syntax::SyntaxKind> {
    e.children_with_tokens()
        .filter_map(|x| x.into_token())
        .find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))
        .map(|t| t.kind())
}

/// The parts `and` joins in `cond`, through parentheses (`(a and b) and c`:
/// all three); `cond` itself when it is no `and`.
fn conjuncts(cond: &SyntaxNode, out: &mut Vec<SyntaxNode>) {
    // A stack, not recursion: a generated `a and b and ...` can be thousands deep.
    let mut stack = vec![cond.clone()];
    while let Some(c) = stack.pop() {
        match c.kind() {
            PAREN_EXPR if let Some(inner) = c.first_child() => stack.push(inner),
            BINARY_EXPR if bin_op(&c) == Some(AND_KW) => {
                stack.extend(c.children().collect::<Vec<_>>().into_iter().rev())
            }
            _ => out.push(c),
        }
    }
}

fn non_nil(t: T) -> T {
    match t {
        T::Optional(inner) => *inner,
        T::Union(parts) => union(parts.into_iter().filter(|p| !is(p, "nil")).collect()),
        t => t,
    }
}

fn name(s: &str) -> T {
    T::Name(s.to_string())
}

fn unknown() -> T {
    name("unknown")
}

fn is(t: &T, n: &str) -> bool {
    matches!(t, T::Name(x) if x == n)
}

/// `a|b|c`, flattened and without repeats; one member stays itself. A `T?`
/// part counts as `T|nil`, and one type with nil from such a part shows as
/// `T?` again.
fn union(parts: Vec<T>) -> T {
    fn add(out: &mut Vec<T>, t: T) {
        if !out.contains(&t) {
            out.push(t);
        }
    }
    let mut out: Vec<T> = Vec::new();
    let mut optional = false;
    for p in parts {
        match p {
            T::Union(inner) => inner.into_iter().for_each(|i| add(&mut out, i)),
            T::Optional(inner) => {
                optional = true;
                add(&mut out, *inner);
                add(&mut out, name("nil"));
            }
            p => add(&mut out, p),
        }
    }
    // `true|false` is `boolean` (as LuaLS shows it).
    if let Some(t) = out.iter().position(|p| matches!(p, T::Bool(true)))
        && let Some(f) = out.iter().position(|p| matches!(p, T::Bool(false)))
    {
        out[t.min(f)] = name("boolean");
        out.remove(t.max(f));
        if out.iter().filter(|p| is(p, "boolean")).count() > 1 {
            out.remove(out.iter().rposition(|p| is(p, "boolean")).unwrap_or_default());
        }
    }
    // `boolean|false` is `boolean`.
    if out.iter().any(|p| is(p, "boolean")) {
        out.retain(|p| !matches!(p, T::Bool(_)));
    }
    if optional
        && out.len() == 2
        && let Some(i) = out.iter().position(|t| is(t, "nil"))
    {
        out.remove(i);
        return T::Optional(Box::new(out.remove(0)));
    }
    match out.len() {
        0 => unknown(),
        1 => out.pop().unwrap_or_else(unknown),
        _ => T::Union(out),
    }
}

/// Integer, float or neither.
fn numeric(t: &T) -> Option<bool> {
    match t {
        T::Name(n) if n == "integer" => Some(true),
        T::Name(n) if n == "number" => Some(false),
        T::Int(_) => Some(true),
        _ => None,
    }
}

/// An operand of arithmetic, as LuaLS's `hasType` reads its trimmed view: a
/// `number` member makes it number (`integer|number` trims to `number`), else
/// an `integer` member integer (`integer?`). A literal type (`---@type 1`,
/// `1|2`) is no named type there: neither (the code's `1` is typed `integer`).
fn numeric_member(t: &T) -> Option<bool> {
    let ms = members_of(t);
    if ms.iter().any(|m| matches!(m, T::Name(n) if n == "number")) {
        Some(false)
    } else if ms.iter().any(|m| matches!(m, T::Name(n) if n == "integer")) {
        Some(true)
    } else {
        None
    }
}

/// The type of a column of a table (lower case), given the table and column.
pub(crate) type SqlColumn<'a> = dyn Fn(&str, &str) -> Option<T> + 'a;

/// The signatures other files give a method of a class: `(class, method)`.
pub(crate) type ClassMethod<'a> = dyn Fn(&str, &str, bool) -> Option<Vec<FunType>> + 'a;

/// Whether a position of `changes` (in order) falls in `r`.
fn changed_in(changes: &[TextSize], r: TextRange) -> bool {
    changes.get(changes.partition_point(|w| *w < r.start())).is_some_and(|w| *w < r.end())
}

/// The start of the function `n` runs in (none in the main chunk).
fn home_of(n: &SyntaxNode) -> Option<TextSize> {
    n.ancestors().find(|a| a.kind() == FUNC_BODY).map(|f| f.text_range().start())
}

/// The `global_marks` key of the calls that yield to the runtime.
const YIELDS: &str = "\0yield";
/// Where a file writes a global and where an `if` condition reads it, in order.
type GlobalMarks = (Vec<TextSize>, Vec<TextSize>);

/// The type other files write to a field of a class: `(class, field)`.
pub(crate) type ClassField<'a> = dyn Fn(&str, &str) -> Option<T> + 'a;

struct Infer<'a> {
    text: &'a str,
    names: &'a Names,
    root: SyntaxNode,
    classes: HashMap<String, crate::api::ClassDef>,
    /// `---@class`es of the resource's other files and the resources its
    /// manifest names (none the file declares itself): known as types, so a
    /// table or value given where one is expected is checked against its
    /// `---@field`s, but never a reason to call a field undefined or injected
    /// (methods and fields set in code are not in a `ClassDef`).
    ext_classes: HashMap<String, crate::api::ClassDef>,
    /// Signatures of functions other files define, by the callee as the file
    /// writes it (`UiUtility.sendNui`, `Obj:m`): `---@overload`s first, the
    /// function itself last, shaped for that call (`self` added or dropped).
    ext_calls: HashMap<String, Vec<FunType>>,
    /// `---@event` / `---@state` of the workspace
    /// (`with_declared`).
    decl_events: HashMap<String, FunType>,
    /// `RegisterNUICallback('x', fn)`: the signature the resource's NUI page
    /// gives `fn` (`Declared::nui_callbacks`).
    decl_nui: HashMap<String, FunType>,
    decl_states: HashMap<(String, String), T>,
    /// `declare global name: T` in the file's resource.
    decl_globals: HashMap<String, T>,
    /// The types other files declare for globals (`---@type Cfg` above
    /// `Config = ...`): a global's type wherever it is set, as in LuaLS.
    ext_globals: HashMap<String, T>,
    /// The field paths of `ext_globals` a `---@type` or a cast declares
    /// (`Config.mode`), not a written value's type.
    declared_fields: crate::fx::HashSet<String>,
    /// The globals no other file writes, whole or a field of (`global_ctor`).
    /// Empty outside a workspace query: there any file may write a global.
    globals_only_here: crate::fx::HashSet<String>,
    /// The type of a column of a table the workspace's `.sql` files create.
    sql_column: Option<&'a SqlColumn<'a>>,
    /// The methods other files write on a class of `ext_classes`, for a value
    /// of it `ext_calls` has no key for (a local inside a function, a parameter).
    class_method: Option<&'a ClassMethod<'a>>,
    /// The values other files write to a field of a class of `ext_classes`
    /// (`M.SELECT = SELECT_POST`).
    class_field: Option<&'a ClassField<'a>>,
    aliases: HashMap<String, T>,
    /// `---@alias Callback<T> ...`: `T`.
    alias_generics: HashMap<String, Vec<String>>,
    depth: Cell<usize>,
    /// Statements the flow walk may still look at.
    flow_budget: Cell<usize>,
    /// The flow budget ran out: later answers may miss a narrowing.
    exhausted: Cell<bool>,
    /// What is left of `FLOW_TOTAL`.
    flow_total: Cell<usize>,
    /// The first read or check skipped because its budget ran out.
    skipped_at: Cell<Option<TextRange>>,
    /// `function a.b()` / `function a:b()` / `function f()` of the file by
    /// name (`a.b`, `f`), first one kept: its body.
    functions: std::cell::OnceCell<HashMap<String, SyntaxNode>>,
    /// Fields written on the variable a `---@class` sits on, by class: the
    /// values (or the `FUNC_NAME` of `function V.f()`).
    class_members: std::cell::OnceCell<HashMap<String, HashMap<String, Vec<SyntaxNode>>>>,
    /// `a.b.c = v` targets of the file by their path (`a.b.c`), in order.
    path_writes: std::cell::OnceCell<HashMap<String, Vec<SyntaxNode>>>,
    /// Where the file writes each global, in order.
    global_writes: std::cell::OnceCell<HashMap<String, Vec<TextRange>>>,
    /// Per global, in order: where the file writes it (`G = v`, `G ..= v`)
    /// and where an `if` condition reads it, the statements that may narrow
    /// a later read (`global_guarded`); per field of a global (`G.f`) the
    /// same for the field (`G.f = v`, `if not G.f`).
    global_marks: std::cell::OnceCell<HashMap<String, GlobalMarks>>,
    /// The names the file's `---@cast` lines cast, found once: a global read
    /// looks for its cast only when one names it.
    cast_names: std::cell::OnceCell<crate::fx::HashSet<String>>,
    /// The yields (`global_marks`' `YIELDS`) by the start of the function
    /// they run in (none in the main chunk), in order.
    yields: std::cell::OnceCell<HashMap<Option<TextSize>, Vec<TextSize>>>,
    /// `class_var` of every class tagged on a statement, computed once.
    class_vars: std::cell::OnceCell<HashMap<String, String>>,
    /// Locals written after their declaration.
    written: std::cell::OnceCell<crate::fx::HashSet<usize>>,
    /// `Infer::reachable_table`'s answers for the whole file, by local.
    reach: std::cell::OnceCell<HashMap<usize, Reach>>,
    /// Field writes on a name (`o.f = v`, `o[k] = v`, `function o.f()`), by
    /// field name (`""` for a key that is not a name): the name's reference
    /// and the `INDEX_EXPR` or `FUNC_NAME`.
    name_field_writes: std::cell::OnceCell<HashMap<String, Vec<(TextRange, SyntaxNode)>>>,
    /// `table_writes` by the table's local (its declaration) or global name.
    table_writes: RefCell<HashMap<TableId, TableWrites>>,
    /// The call arguments that name a local (`work(cb)`), by its declaration.
    local_args: std::cell::OnceCell<HashMap<usize, Vec<SyntaxNode>>>,
    /// Field writes with a `---@type` above them, by field name: (the object
    /// written to, the type).
    typed_fields: std::cell::OnceCell<HashMap<String, Vec<(SyntaxNode, T)>>>,
    /// The statement declaring each local asked.
    decl_stats: RefCell<HashMap<usize, Option<SyntaxNode>>>,
    /// nil is checked against declared types (`Lua.type.weakNilCheck` off).
    strict_nil: Cell<bool>,
    /// `runtime.special`: names that behave as builtins.
    special: RefCell<Vec<(String, String)>>,
    /// `hover.expandAlias`: hover shows what an alias stands for.
    expand_alias: Cell<bool>,
    /// A local typed by its first value keeps that type.
    first_value: Cell<bool>,
    /// `Lua.type.inferParamType`.
    infer_params: Cell<bool>,
    /// A member of `C<args>` is being looked up: `C`'s generics are bound.
    generic_args: Cell<bool>,
    /// `---@class C` above `C = ...`: the statement, by global name.
    class_globals: std::cell::OnceCell<HashMap<String, SyntaxNode>>,
    weak_union: Cell<bool>,
    number_to_integer: Cell<bool>,
    table_shape: Cell<bool>,
    unchecked_index: Cell<bool>,
    /// `cfx.strict`: see `LintConfig::strict`.
    ts_strict: Cell<bool>,
    /// The strict profile (`LintConfig::strict_profile`).
    strict_profile: Cell<bool>,
    /// The file's side, for a plugin's callback types (`with_side`).
    side: Cell<crate::manifest::FileSide>,
    /// How the file's native calls reach Lua (`with_bridge`).
    bridge: Cell<crate::manifest::NativeBridge>,
    /// The game whose natives the file calls (`with_game`).
    game: Cell<crate::library::Game>,
    /// Locals whose unseen writes are being worked out: a write reading the
    /// local itself (`n = n + 1`) takes what the flow gives.
    widening: RefCell<Vec<(usize, usize)>>,
    /// Answers already worked out; `None` while one is being worked out, so a
    /// cycle (`local function f() return f() end`) ends as `unknown`.
    decls: RefCell<HashMap<usize, Option<T>>>,
    globals: RefCell<HashMap<String, Option<T>>>,
    bodies: RefCell<HashMap<TextRange, Option<Vec<T>>>>,
    /// Per function body and two return positions: whether each `return`
    /// gives a truthy value at the second and a non-nil one at the first
    /// (None: not known); None when a return's count is open.
    pairs: RefCell<HashMap<(TextRange, usize, usize), Pairs>>,
    /// The type of each expression node asked (its type depends on where it
    /// is, so the node is the key).
    exprs: RefCell<HashMap<(TextRange, cfx_lua_syntax::SyntaxKind), Option<T>>>,
    /// `scan_back` by statement and local.
    scans: RefCell<HashMap<(TextRange, usize), Scan>>,
    /// How many answers were given before they were known: an expression,
    /// local, global, body or table still being typed, a depth cap. A
    /// `scan_back` that saw one is not kept.
    guesses: Cell<u64>,
    /// How many memo answers are being worked out now, one inside another.
    level: Cell<usize>,
    /// The lowest level of an answer still being worked out that the answer
    /// being worked out now met (`usize::MAX`: none).
    low: Cell<usize>,
    /// The level of each memo answer being worked out.
    open: RefCell<HashMap<MemoKey, usize>>,
    /// Answers kept only while the answer at the level they met is worked
    /// out: (that level, the answer's key).
    provisional: RefCell<Vec<(usize, MemoKey)>>,
    /// The tables whose writes `table_writes` is collecting.
    collecting: RefCell<crate::fx::HashSet<TableId>>,
}

/// The statements of a block from one back to the block's start, for one
/// local: the value the nearest of them sets (and whether that is its
/// declaration), None when none does, and what the ones after it do.
type Scan = (Option<(T, bool)>, Vec<Effect>);

/// A parameter of an inferred signature: its name, type and whether a call
/// leaves it out (`name?`).
pub type InferredParam = (String, String, bool);

/// The doc a function at `body_start` (its `FUNC_BODY`) lacks, from what
/// the file shows: each parameter from the calls of it in the file (the
/// union of what they pass, `any` when not known or wider than three
/// types), its returns from its `return` statements. `self` is left out.
pub fn inferred_signature(
    parse: &Parse,
    names: &Names,
    text: &str,
    body_start: TextSize,
    cx: &crate::FileCtx,
) -> Option<(Vec<InferredParam>, Vec<String>)> {
    let root = parse.syntax();
    let body = root.descendants().find(|n| n.kind() == FUNC_BODY && n.text_range().start() == body_start)?;
    let (params, rets) = cx.typed(FileTypes::from_root(root, names, text)).inferred_signature(&body);
    if !rets.iter().any(|r| r == "any") || params.iter().all(|p| p.1 == "any") {
        return Some((params, rets));
    }
    // The returns again with the parameters typed: the doc lines put above the
    // function's first line in a copy of the text.
    // Anything that does not line up keeps the first reading.
    let again = || -> Option<Vec<String>> {
        let stat = body
            .ancestors()
            .find(|a| matches!(a.kind(), FUNCTION_STAT | LOCAL_FUNCTION_STAT | LOCAL_STAT | ASSIGN_STAT))?;
        let first = stat
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| !matches!(t.kind(), COMMENT | WHITESPACE))?;
        let at = text[..usize::from(first.text_range().start())].rfind('\n').map_or(0, |i| i + 1);
        let doc: String =
            params.iter().map(|(p, t, opt)| format!("---@param {p}{} {t}\n", if *opt { "?" } else { "" })).collect();
        let copy = format!("{}{doc}{}", &text[..at], &text[at..]);
        let parse2 = crate::parse(&copy);
        let names2 = crate::names(&parse2, &copy);
        let start2 = body_start + TextSize::from(doc.len() as u32);
        let body2 =
            parse2.syntax().descendants().find(|n| n.kind() == FUNC_BODY && n.text_range().start() == start2)?;
        let (_, rets2) = cx.typed(FileTypes::from_root(parse2.syntax(), &names2, &copy)).inferred_signature(&body2);
        (rets2.len() == rets.len()).then_some(rets2)
    };
    let rets = match again() {
        Some(rets2) => rets.into_iter().zip(rets2).map(|(a, b)| if a == "any" { b } else { a }).collect(),
        None => rets,
    };
    Some((params, rets))
}

/// The named fields of the table constructor at `table_start`, each with the
/// type its value shows for a `---@field` line (`'a'` as `string`), `any`
/// where it cannot be told or is too long to write.
pub fn constructor_fields(
    parse: &Parse,
    names: &Names,
    text: &str,
    table_start: TextSize,
    cx: &crate::FileCtx,
) -> Option<Vec<(String, String)>> {
    let root = parse.syntax();
    let table = root.descendants().find(|n| n.kind() == TABLE_EXPR && n.text_range().start() == table_start)?;
    let ft = cx.typed(FileTypes::from_root(root, names, text));
    let mut out = Vec::new();
    for f in table.children() {
        if f.kind() != FIELD_NAMED {
            return None;
        }
        let name = f.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME)?;
        let ty = f.children().last().map_or_else(|| "any".to_string(), |v| ft.written_view(&v));
        out.push((name.text().to_string(), ty));
    }
    (!out.is_empty()).then_some(out)
}

impl FileTypes<'_> {
    /// The type of the value `v` as a `---@field` line writes it (`'a'` as
    /// `string`), `any` where it cannot be told, is only `nil` or is too
    /// long to write.
    pub(crate) fn written_view(&self, v: &SyntaxNode) -> String {
        let t = widen_deep(&self.inf.expr_type(v));
        let view = crate::luacats::view(&t);
        if has_unknown(&t) || mentions_any(&t) || view == "nil" || view.contains('\n') || view.len() > 60 {
            "any".to_string()
        } else {
            view
        }
    }
}

/// The type of the name (or `function` keyword) at `offset`, LuaLS style.
pub fn type_at(parse: &Parse, names: &Names, text: &str, offset: TextSize) -> Option<String> {
    type_at_with(parse, names, text, offset, &TypeSettings::default())
}

/// LuaLS's settings that change an inferred type or its view.
#[derive(Debug, Clone)]
pub struct TypeSettings {
    /// `Lua.hover.expandAlias`: an alias shows what it stands for.
    pub expand_alias: bool,
    /// `Lua.hover.enumsLimit`: union members shown before `...(+N)`.
    pub enums_limit: usize,
    /// `Lua.runtime.special`: names that behave as builtins (`xx.assert` as
    /// `assert`).
    pub special: Vec<(String, String)>,
    /// `Lua.type.inferParamType`: an undocumented parameter takes the type of
    /// the arguments the file passes.
    pub infer_param_type: bool,
}

impl Default for TypeSettings {
    fn default() -> Self {
        TypeSettings { expand_alias: true, enums_limit: 5, special: Vec::new(), infer_param_type: false }
    }
}

/// `type_at` with LuaLS's settings.
pub fn type_at_with(
    parse: &Parse,
    names: &Names,
    text: &str,
    offset: TextSize,
    settings: &TypeSettings,
) -> Option<String> {
    FileTypes::new(parse, names, text).type_view_at(offset, settings)
}

impl FileTypes<'_> {
    /// `type_at_with` in this file's context (its side, game, native bridge).
    pub(crate) fn type_view_at(&self, offset: TextSize, settings: &TypeSettings) -> Option<String> {
        type_view_with(&self.inf, offset, settings)
    }
}

fn type_view_with(inf: &Infer, offset: TextSize, settings: &TypeSettings) -> Option<String> {
    let tok = crate::util::token_at(&inf.root, offset)?;
    inf.infer_params.set(settings.infer_param_type);
    *inf.special.borrow_mut() = settings.special.clone();
    let mut t = match inf.token_type(&tok) {
        Some(t) => t,
        None if tok.kind() == COMMENT => inf.doc_self_type(&tok, offset)?,
        None => return None,
    };
    if settings.expand_alias {
        t = inf.view_aliases(&t);
    }
    Some(infer_view(&t, settings.enums_limit))
}

/// `a.b.c` of a chain of names and `.name` fields, without spaces.
fn name_path(text: &str, e: &SyntaxNode) -> Option<String> {
    // A loop, not recursion: `a.b.b.b...` may be thousands of links long.
    let mut parts = Vec::new();
    let mut e = e.clone();
    while e.kind() == INDEX_EXPR {
        parts.push(crate::lint::field_name(&e)?.text().to_string());
        e = e.first_child()?;
    }
    if e.kind() != NAME_EXPR {
        return None;
    }
    parts.push(text[e.text_range()].to_string());
    parts.reverse();
    Some(parts.join("."))
}

/// The functions of a field declared more than once (`---@field on fun(a: 'x')`
/// / `---@field on fun(a: 'y')`), when there are several.
fn field_funs(t: &T) -> Option<Vec<FunType>> {
    let T::Union(ps) = t else { return None };
    let fs: Vec<FunType> = ps
        .iter()
        .filter_map(|p| match p {
            T::Fun(f) => Some((**f).clone()),
            _ => None,
        })
        .collect();
    (fs.len() >= 2).then_some(fs)
}

/// A type of the library as LuaLS's hover shows it: its aliases expanded
/// (`hover.expandAlias`), a union's members in LuaLS's order.
pub(crate) fn lib_hover_view(t: &T) -> String {
    infer_view(&expand_with(t, &HashMap::default(), 0), 5)
}

/// `t` with the aliases of `own` (then the library's) replaced by what they
/// stand for.
fn expand_with(t: &T, own: &HashMap<String, T>, depth: usize) -> T {
    if depth > 8 {
        return t.clone();
    }
    match t {
        T::Name(n) => match own.get(n).or_else(|| crate::library::aliases().get(n)) {
            Some(a) if !matches!(a, T::Generic(g, _) if g == OPAQUE_ENUM) => expand_with(a, own, depth + 1),
            _ => t.clone(),
        },
        T::Union(ps) => {
            let mut out = Vec::new();
            for p in ps {
                match expand_with(p, own, depth + 1) {
                    T::Union(inner) => out.extend(inner),
                    x => out.push(x),
                }
            }
            T::Union(out)
        }
        T::Optional(inner) => T::Optional(Box::new(expand_with(inner, own, depth + 1))),
        t => t.clone(),
    }
}

/// An inferred type as LuaLS prints it: a union's members once each, basic
/// types first (`boolean`, `string`, `number`, `integer`, `function`,
/// `table`), `true`, `false`, the rest by name, `nil` last; more than five
/// members end in `...(+N)` (`Lua.hover.enumsLimit`).
pub(crate) fn infer_view(t: &T, limit: usize) -> String {
    if matches!(t, T::Table(fields) if fields.is_empty()) {
        return "table".to_string();
    }
    let (members, optional) = match t {
        T::Union(ps) => (ps.clone(), false),
        T::Optional(inner) => match &**inner {
            T::Union(ps) => (ps.clone(), true),
            _ => return crate::luacats::view(t),
        },
        _ => return crate::luacats::view(t),
    };
    let mut views: Vec<String> = Vec::new();
    for m in &members {
        let v = crate::luacats::view(m);
        if !views.contains(&v) {
            views.push(v);
        }
    }
    // LuaLS's trim: `boolean` takes in `true` and `false`.
    if views.iter().any(|v| v == "boolean") {
        views.retain(|v| v != "true" && v != "false");
    }
    let rank = |v: &str| -> i32 {
        match v {
            "boolean" => -100,
            "string" => -99,
            "number" => -98,
            "integer" => -97,
            "function" => -96,
            "table" => -95,
            "true" => 1,
            "false" => 2,
            "nil" => 100,
            _ => 0,
        }
    };
    views.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.cmp(b)));
    let max = views.len();
    let mut view =
        if max > limit { format!("{}...(+{})", views[..limit].join("|"), max - limit) } else { views.join("|") };
    if optional {
        view = if max > 1 { format!("({view})?") } else { format!("{view}?") };
    }
    view
}

/// The declared or inferred type of a local, for hover; `None` when nothing is
/// known.
pub fn decl_type(parse: &Parse, names: &Names, text: &str, decl: usize) -> Option<String> {
    let inf = Infer::new(parse.syntax(), names, text);
    let t = inf.decl_type(decl);
    (!is(&t, "unknown") && !is(&t, "any")).then(|| crate::luacats::view(&t))
}

/// A literal type as its base type (`'x'` as `string`, `1` as `integer`).
fn widen(t: &T) -> T {
    match t {
        T::Str(..) => name("string"),
        T::Int(_) => name("integer"),
        T::Bool(_) => name("boolean"),
        t => t.clone(),
    }
}

/// The fields a hover lists at most.
const HOVER_FIELDS: usize = 50;

/// One entry of a hover shape: its types and values from every place.
#[derive(Default)]
struct ShapeEntry {
    types: Vec<T>,
    values: Vec<SyntaxNode>,
    optional: bool,
    visibility: Option<crate::luacats::Visibility>,
    /// The class that declares it.
    class: Option<String>,
    /// Typed by a `---@field`.
    declared: bool,
    /// Values whose field's own `---@type` gives the type: shown, not typed.
    typed_values: Vec<SyntaxNode>,
}

#[derive(Default)]
struct Shape {
    entries: Vec<(String, ShapeEntry)>,
}

impl Shape {
    fn entry(&mut self, key: String) -> &mut ShapeEntry {
        let i = match self.entries.iter().position(|(k, _)| *k == key) {
            Some(i) => i,
            None => {
                self.entries.push((key, ShapeEntry::default()));
                self.entries.len() - 1
            }
        };
        &mut self.entries[i].1
    }

    fn lines(self, ft: &FileTypes) -> Option<Vec<String>> {
        let inf = &ft.inf;
        // `['x']` hides a bare `x` (LuaLS `getVisibleKeyMap`).
        let raw: Vec<String> = self
            .entries
            .iter()
            .filter_map(|(k, _)| {
                k.strip_prefix("['")
                    .or_else(|| k.strip_prefix("[\""))
                    .and_then(|r| r.get(..r.len().checked_sub(2)?))
                    .map(str::to_string)
            })
            .collect();
        let mut entries = self.entries;
        entries.retain(|(k, _)| !raw.contains(k));
        if entries.is_empty() {
            return None;
        }
        let mut rows: Vec<(String, String, Option<String>)> = Vec::new();
        for (key, e) in entries {
            let mut types = e.types;
            for v in &e.values {
                types.push(if v.kind() == FUNCTION_EXPR { name("function") } else { widen(&inf.expr_type(v)) });
            }
            types.retain(|t| !is(t, "unknown") || false);
            let ty = if types.is_empty() { unknown() } else { union(types) };
            let shown: Vec<SyntaxNode> = e.values.iter().chain(&e.typed_values).cloned().collect();
            let literal = crate::consts::literals_shown(&inf.root, inf.names, inf.text, &shown);
            // `T?` shows as an optional key (`f?: file*`).
            let (ty, optional) = match ty {
                T::Optional(i) => (*i, true),
                t => (t, e.optional),
            };
            let key = if optional { format!("{key}?") } else { key };
            rows.push((key, ft.hover_view(&ty), literal));
        }
        let rank = |k: &str| (if k.starts_with('_') { 10 } else { 0 }) + i32::from(k.starts_with('['));
        let numbers: Option<Vec<f64>> =
            rows.iter().map(|r| r.2.as_deref().and_then(|l| l.parse::<f64>().ok())).collect();
        match numbers {
            Some(_) => rows.sort_by(|a, b| {
                let (x, y): (f64, f64) = (
                    a.2.as_deref().unwrap_or("0").parse().unwrap_or(0.0),
                    b.2.as_deref().unwrap_or("0").parse().unwrap_or(0.0),
                );
                x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal)
            }),
            None => rows.sort_by(|a, b| rank(&a.0).cmp(&rank(&b.0)).then_with(|| a.0.cmp(&b.0))),
        }
        let more = rows.len().saturating_sub(HOVER_FIELDS);
        rows.truncate(HOVER_FIELDS);
        let mut out: Vec<String> = rows
            .into_iter()
            .map(|(k, t, l)| match l {
                Some(l) => format!("{k}: {t} = {l}"),
                None => format!("{k}: {t}"),
            })
            .collect();
        if more > 0 {
            out.push(format!("...(+{more})"));
        }
        Some(out)
    }
}

/// One file's types, shared by many questions (inlay hints): the file's
/// classes and aliases are read once.
pub struct FileTypes<'a> {
    inf: Infer<'a>,
    /// `global_classes`, computed once.
    globals: std::cell::OnceCell<HashMap<String, String>>,
    /// `written_field` by (class, field, constructor only).
    written: RefCell<HashMap<(String, String, bool), Option<T>>>,
    class_writes: std::cell::OnceCell<ClassWrites>,
    /// `closed_keys` by local.
    closed: RefCell<HashMap<usize, Option<Vec<String>>>>,
    /// Globals other files of the resource make class tables (`---@class C`
    /// above `C = {}`), by name: whose code
    /// `function C:m()` is, for `private` / `protected` (`with_class_tables`).
    ext_class_tables: HashMap<String, String>,
    /// A value whose type is only inferred (no doc gives it) is weighed too,
    /// where the inference holds (`inferred_sound`): for data sent to an NUI
    /// page or a handler, whose types are the contract (`weighing_inferred`).
    weigh_inferred: bool,
    /// (class, field) another file writes on the class's own table.
    ext_table_fields: crate::fx::HashSet<(String, String)>,
}

/// A `---@param`'s type with the `---| "a"` lines under it.
/// Whether a documented return is truthy: None when not known.
fn doc_truthy(inf: &Infer, t: &T) -> Option<bool> {
    let parts = inf.open_aliases(members_of(t));
    if has_unknown(t) || mentions_any(t) || parts.is_empty() {
        return None;
    }
    if parts.iter().all(|m| is(m, "nil") || matches!(m, T::Bool(false))) {
        Some(false)
    } else if parts.iter().all(|m| !is(m, "nil") && !is(m, "boolean") && !matches!(m, T::Bool(false))) {
        Some(true)
    } else {
        None
    }
}

/// Whether a documented return is set (not nil): None when not known.
fn doc_set(inf: &Infer, t: &T) -> Option<bool> {
    let parts = inf.open_aliases(members_of(t));
    if has_unknown(t) || mentions_any(t) || parts.is_empty() {
        return None;
    }
    if parts.iter().all(|m| is(m, "nil")) {
        Some(false)
    } else if !maybe_nil(t) {
        Some(true)
    } else {
        None
    }
}

/// A `fun(...)` parameter's type, `T?` when it is optional (`x?: T`).
fn fun_param_type(p: &crate::luacats::FunParam) -> Option<T> {
    let ty = p.ty.clone()?;
    Some(if p.optional && !matches!(ty, T::Optional(_)) { T::Optional(Box::new(ty)) } else { ty })
}

fn param_doc_type(tags: &[Tag], n: &str) -> Option<T> {
    let i = tags.iter().position(|t| matches!(t, Tag::Param { name, ty: Some(_), .. } if name == n))?;
    let Tag::Param { ty: Some(ty), .. } = &tags[i] else { return None };
    let more: Vec<T> = tags[i + 1..]
        .iter()
        .map_while(|t| match t {
            Tag::AliasValue { ty, .. } => Some(ty.clone()),
            _ => None,
        })
        .collect();
    if more.is_empty() {
        return Some(ty.clone());
    }
    Some(union(std::iter::once(ty.clone()).chain(more).collect()))
}

/// `a.b.c` of a name or a chain of `.` fields.
fn dotted(e: &SyntaxNode) -> Option<String> {
    match e.kind() {
        NAME_EXPR => Some(e.first_token()?.text().to_string()),
        INDEX_EXPR => Some(format!("{}.{}", dotted(&e.first_child()?)?, crate::lint::field_name(e)?.text())),
        _ => None,
    }
}

/// The kind of a field `member_items` offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MemberKind {
    Field,
    /// A literal value.
    Enum,
    Function,
}

/// A value `value_choices` offers.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Choice {
    /// A string, by its content.
    Str(String),
    /// Written as is (`1`, `true`, `T.x`).
    Code(String),
    /// A `fun(a: T)` type: its view and parameter names.
    Fun { label: String, params: Vec<String> },
}

/// Class -> field -> (a constructor entry, the value written).
type ClassWrites = HashMap<String, HashMap<String, Vec<(bool, Option<SyntaxNode>)>>>;

impl<'a> FileTypes<'a> {
    pub fn new(parse: &Parse, names: &'a Names, text: &'a str) -> FileTypes<'a> {
        FileTypes {
            inf: Infer::new(parse.syntax(), names, text),
            globals: Default::default(),
            written: Default::default(),
            class_writes: Default::default(),
            closed: Default::default(),
            ext_class_tables: HashMap::default(),
            ext_table_fields: Default::default(),
            weigh_inferred: false,
        }
    }

    pub(crate) fn from_root(root: SyntaxNode, names: &'a Names, text: &'a str) -> FileTypes<'a> {
        FileTypes {
            inf: Infer::new(root, names, text),
            globals: Default::default(),
            written: Default::default(),
            class_writes: Default::default(),
            closed: Default::default(),
            ext_class_tables: HashMap::default(),
            ext_table_fields: Default::default(),
            weigh_inferred: false,
        }
    }

    /// The type-check settings: nil checked against declared types, a local
    /// typed by its first value (LuaLS), `weakUnionCheck`,
    /// `castNumberToInteger`, `checkTableShape`.
    /// The file's side (client, server): a callback's types may differ.
    pub(crate) fn with_side(self, side: crate::manifest::FileSide) -> FileTypes<'a> {
        self.inf.side.set(side);
        self
    }

    pub(crate) fn with_bridge(self, bridge: crate::manifest::NativeBridge) -> FileTypes<'a> {
        self.inf.bridge.set(bridge);
        self
    }

    pub(crate) fn with_game(self, game: crate::library::Game) -> FileTypes<'a> {
        self.inf.game.set(game);
        self
    }

    pub(crate) fn with_config(self, c: &crate::lint::LintConfig) -> FileTypes<'a> {
        self.inf.strict_nil.set(c.strict_nil());
        self.inf.first_value.set(c.luals_compat);
        self.inf.weak_union.set(c.weak_union_check);
        self.inf.number_to_integer.set(c.cast_number_to_integer);
        self.inf.table_shape.set(c.check_table_shape);
        self.inf.unchecked_index.set(c.unchecked_index);
        self.inf.ts_strict.set(c.strict);
        self.inf.strict_profile.set(c.strict_profile);
        *self.inf.special.borrow_mut() = c.special.clone();
        self
    }

    /// Aliases another file of the resource (or one its manifest names)
    /// declares; the file's own of the same name win.
    pub(crate) fn with_aliases(mut self, ext: &[(String, T)]) -> FileTypes<'a> {
        for (n, t) in ext {
            self.inf.aliases.entry(n.clone()).or_insert_with(|| t.clone());
        }
        self
    }

    /// The column types of the workspace's `.sql` files (a plugin's query call).
    pub(crate) fn with_sql(mut self, column: &'a SqlColumn<'a>) -> FileTypes<'a> {
        self.inf.sql_column = Some(column);
        self
    }

    /// Methods other files write on classes (see `Infer::class_method`).
    pub(crate) fn with_methods(mut self, lookup: &'a ClassMethod<'a>) -> FileTypes<'a> {
        self.inf.class_method = Some(lookup);
        self
    }

    /// Fields other files write on classes (see `Infer::class_field`).
    pub(crate) fn with_class_fields(mut self, lookup: &'a ClassField<'a>) -> FileTypes<'a> {
        self.inf.class_field = Some(lookup);
        self
    }

    /// The workspace's `declare event` and `declare state` (`declare export`
    /// reaches the engine as a call signature, `with_calls`).
    pub(crate) fn with_declared(mut self, d: &crate::api::Declared) -> FileTypes<'a> {
        self.inf.decl_events.extend(d.events.iter().map(|(n, f, _)| (n.clone(), f.clone())));
        self.inf.decl_nui.extend(d.nui_callbacks.iter().cloned());
        self.inf.decl_states.extend(d.states.iter().map(|(b, k, t)| ((b.clone(), k.clone()), t.clone())));
        self.inf.decl_globals.extend(d.globals.iter().map(|(n, t, _)| (n.clone(), t.clone())));
        self
    }

    /// See `FileTypes::weigh_inferred`.
    pub(crate) fn weighing_inferred(mut self) -> FileTypes<'a> {
        self.weigh_inferred = true;
        self
    }

    /// Signatures of functions of other files (see `Infer::ext_calls`).
    pub(crate) fn with_calls(mut self, ext: &[(String, Vec<FunType>)]) -> FileTypes<'a> {
        for (k, fs) in ext {
            self.inf.ext_calls.entry(k.clone()).or_insert_with(|| fs.clone());
        }
        self
    }

    /// Types other files declare for globals (see `Infer::ext_globals`).
    pub(crate) fn with_globals(mut self, ext: &[(String, T)]) -> FileTypes<'a> {
        self.inf.ext_globals.extend(ext.iter().cloned());
        self
    }

    /// See `Infer::globals_only_here`.
    pub(crate) fn with_globals_only_here(mut self, globals: &[String]) -> FileTypes<'a> {
        self.inf.globals_only_here.extend(globals.iter().cloned());
        self
    }

    /// See `Infer::declared_fields`.
    pub(crate) fn with_declared_fields(mut self, paths: &[String]) -> FileTypes<'a> {
        self.inf.declared_fields.extend(paths.iter().cloned());
        self
    }

    /// See `FileTypes::ext_class_tables`.
    pub(crate) fn with_class_tables(mut self, ext: &[(String, String)], fields: &[(String, String)]) -> FileTypes<'a> {
        self.ext_class_tables.extend(ext.iter().cloned());
        self.ext_table_fields.extend(fields.iter().cloned());
        self
    }

    /// Classes declared in other files (see `Infer::ext_classes`); the file's
    /// own declaration of a name wins.
    pub(crate) fn with_classes(mut self, ext: &[crate::api::ClassDef]) -> FileTypes<'a> {
        for c in ext {
            if !self.inf.classes.contains_key(&c.name) && !self.inf.aliases.contains_key(&c.name) {
                self.inf.ext_classes.entry(c.name.clone()).or_insert_with(|| c.clone());
            }
        }
        self
    }
}

/// The alias of an `---@enum` whose values are not literals.
const OPAQUE_ENUM: &str = "<enum>";

/// `---@enum A` on a table of literal values: `A` is one of the values
/// (`---@enum(key) A`: one of the keys). An enum with any other value is left
/// out (its type is not known).
/// The `---@alias` and `---@enum` types a file declares, sorted by name.
pub(crate) fn file_aliases(root: &SyntaxNode, text: &str) -> Vec<(String, T)> {
    if !text.contains("@alias") && !text.contains("@enum") {
        return Vec::new();
    }
    let mut out: Vec<(String, T)> = doc_aliases(text).0.into_iter().chain(enum_aliases(root, text)).collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn enum_aliases(root: &SyntaxNode, text: &str) -> HashMap<String, T> {
    let mut out = HashMap::default();
    if !text.contains("@enum") {
        return out;
    }
    for stat in root.descendants().filter(|n| matches!(n.kind(), LOCAL_STAT | ASSIGN_STAT)) {
        let Some((name, key)) = stat_tags(text, &stat).into_iter().find_map(|t| match t {
            Tag::Enum { name, key } => Some((name, key)),
            _ => None,
        }) else {
            continue;
        };
        let Some(table) = stat
            .children()
            .find(|c| c.kind() == EXPR_LIST)
            .and_then(|l| l.first_child())
            .filter(|t| t.kind() == TABLE_EXPR)
        else {
            continue;
        };
        let mut members = Vec::new();
        let mut known = true;
        for field in table.children() {
            let m = if key {
                match field.kind() {
                    FIELD_NAMED => field
                        .children_with_tokens()
                        .filter_map(|x| x.into_token())
                        .find(|t| t.kind() == NAME)
                        .map(|t| T::Str(t.text().to_string(), Default::default())),
                    FIELD_INDEXED => field.first_child().and_then(|k| literal_type(&k)),
                    _ => None,
                }
            } else {
                match field.kind() {
                    FIELD_NAMED | FIELD_INDEXED | FIELD_POS => field.children().last().and_then(|v| literal_type(&v)),
                    _ => None,
                }
            };
            match m {
                Some(m) => members.push(m),
                None => known = false,
            }
        }
        if known && !members.is_empty() {
            out.insert(name, union(members));
        } else if !key {
            // Values the type cannot spell (tables): a fresh table is none of them.
            out.insert(name, T::Generic(OPAQUE_ENUM.to_string(), Vec::new()));
        }
    }
    out
}

/// The value a local is declared with (`local x = v`).
fn first_value_of(inf: &Infer, d: usize) -> Option<SyntaxNode> {
    let stat = inf.decl_stat(d).filter(|s| s.kind() == LOCAL_STAT)?;
    let range = inf.names.decls[d].range;
    let i = stat.children().filter(|c| c.kind() == LOCAL_NAME).position(|n| n.text_range().contains_range(range))?;
    stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i)
}

/// The keys a table constructor gives (`[1]` for positional ones); None
/// with a computed key, which may be any of them.
fn given_fields(table: &SyntaxNode) -> Option<Vec<String>> {
    let mut given: Vec<String> = Vec::new();
    let mut pos = 0;
    for field in table.children() {
        match field.kind() {
            FIELD_NAMED => given.extend(
                field
                    .children_with_tokens()
                    .filter_map(|x| x.into_token())
                    .find(|t| t.kind() == NAME)
                    .map(|t| t.text().to_string()),
            ),
            FIELD_POS => {
                pos += 1;
                given.push(format!("[{pos}]"));
            }
            FIELD_INDEXED => {
                let key = field.children().next().filter(|k| k.kind() == LITERAL_EXPR).and_then(|k| k.first_token());
                let k = key.as_ref()?;
                match k.kind() {
                    NUMBER => given.push(format!("[{}]", k.text())),
                    _ => given.push(crate::util::unquote(k.text())?.to_string()),
                }
            }
            _ => {}
        }
    }
    Some(given)
}

/// The call giving local `d` its value: its own (`local v = f()`), or the
/// last value spreading over it (`local ok, v = f()`).
/// What Lua can do with a value, for `type/bad-operand` and
/// `type/format-argument`: `Other` for a class or vector (it may have
/// metamethods).
#[derive(Clone, Copy, PartialEq)]
enum K {
    Num,
    Str,
    Bool,
    Fun,
    Tab,
    Other,
}

fn value_kind(m: &T) -> K {
    match m {
        T::Int(_) => K::Num,
        T::Str(..) => K::Str,
        T::Bool(_) => K::Bool,
        T::Fun(_) => K::Fun,
        T::Table(_) | T::Array(_) | T::Tuple(_) => K::Tab,
        T::Name(n) => match n.as_str() {
            "number" | "integer" => K::Num,
            "string" => K::Str,
            "boolean" => K::Bool,
            "function" => K::Fun,
            "table" => K::Tab,
            _ => K::Other,
        },
        T::Generic(n, _) if n == "table" => K::Tab,
        _ => K::Other,
    }
}

fn call_of(inf: &Infer, d: usize) -> Option<SyntaxNode> {
    let stat = inf.decl_stat(d).filter(|s| s.kind() == LOCAL_STAT)?;
    let range = inf.names.decls[d].range;
    let i = stat.children().filter(|c| c.kind() == LOCAL_NAME).position(|n| n.text_range().contains_range(range))?;
    let values: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST)?.children().collect();
    let v = match values.get(i) {
        Some(v) => v.clone(),
        None if i >= values.len() => values.last().cloned()?,
        None => return None,
    };
    matches!(v.kind(), CALL_EXPR | METHOD_CALL_EXPR).then_some(v)
}

/// Literal types as their base types, through unions (`'A'|'B'` is `string`).
fn widen_deep(t: &T) -> T {
    match t {
        T::Union(ps) => union(ps.iter().map(widen_deep).collect()),
        T::Optional(i) => T::Optional(Box::new(widen_deep(i))),
        t => widen(t),
    }
}

/// `x` of `setmetatable({...}, { __index = x })`.
fn setmetatable_index(inf: &Infer, call: &SyntaxNode) -> Option<SyntaxNode> {
    if call.kind() != CALL_EXPR || inf.builtin(&call.first_child()?) != "setmetatable" {
        return None;
    }
    let args: Vec<SyntaxNode> = call.children().find(|c| c.kind() == ARG_LIST)?.children().collect();
    let [first, meta] = args.as_slice() else { return None };
    if first.kind() != TABLE_EXPR || meta.kind() != TABLE_EXPR {
        return None;
    }
    meta.children()
        .filter(|f| f.kind() == FIELD_NAMED)
        .find(|f| {
            f.children_with_tokens()
                .filter_map(|x| x.into_token())
                .find(|t| t.kind() == NAME)
                .is_some_and(|t| t.text() == "__index")
        })?
        .first_child()
}

/// The literal type of a literal expression (`3`, `'x'`, `true`).
/// `Config.text.title` as written, when every key is a name and `Config` is
/// a global.
fn global_field_path(text: &str, names: &Names, e: &SyntaxNode) -> Option<String> {
    let mut keys = Vec::new();
    let mut n = e.clone();
    while n.kind() == INDEX_EXPR {
        keys.push(crate::lint::field_name(&n)?.text().to_string());
        n = n.first_child()?;
    }
    if n.kind() != NAME_EXPR || keys.is_empty() || !crate::api::is_global(names, n.first_token()?.text_range()) {
        return None;
    }
    keys.push(text[n.text_range()].to_string());
    keys.reverse();
    Some(keys.join("."))
}

/// The global field paths the file reads (`global_field_path`) whose global it
/// uses without a declared type (`globals`), for `Workspace::ext_global_fields`;
/// a global typed by a class name too (`---@class M` / `M = {}` in another
/// file): fields other files write on it need not be in the class.
pub(crate) fn global_field_reads(
    parse: &Parse,
    text: &str,
    names: &Names,
    used: &[String],
    globals: &[(String, T)],
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in parse.syntax().descendants().filter(|n| n.kind() == INDEX_EXPR) {
        let Some(p) = global_field_path(text, names, &e) else { continue };
        let root = p.split('.').next().unwrap_or_default();
        if used.iter().any(|u| u == root)
            && !globals.iter().any(|(g, t)| g == root && !matches!(t, T::Name(_)))
            && !out.contains(&p)
        {
            out.push(p);
            if out.len() >= 4096 {
                break;
            }
        }
    }
    out
}

fn literal_type(e: &SyntaxNode) -> Option<T> {
    if e.kind() != LITERAL_EXPR {
        return None;
    }
    let t = e.first_token()?;
    match t.kind() {
        NUMBER => t.text().parse::<i64>().ok().map(T::Int),
        STRING => crate::util::unquote(t.text())
            .filter(|_| !t.text().contains('\\'))
            .map(|s| T::Str(s.to_string(), Default::default())),
        TRUE_KW => Some(T::Bool(true)),
        FALSE_KW => Some(T::Bool(false)),
        _ => None,
    }
}

/// A table type a class may take its keys from: `{ [K]: V }`, `T[]`,
/// `table<K, V>`.
fn table_like(t: &T) -> bool {
    matches!(t, T::Table(_) | T::Array(_)) || matches!(t, T::Generic(n, args) if n == "table" && args.len() == 2)
}

/// A decimal number literal with a fraction (`1.5`, not `2.0` or `1e3`).
fn fractional_literal(e: &SyntaxNode) -> bool {
    e.kind() == LITERAL_EXPR
        && e.first_token().is_some_and(|t| {
            let s = t.text();
            t.kind() == NUMBER
                && !s.starts_with("0x")
                && !s.starts_with("0X")
                && s.parse::<f64>().is_ok_and(|v| v.fract() != 0.0)
        })
}

/// Whether a fractional number fits none of the type's members while
/// `integer` is one of them.
fn float_misfits(t: &T) -> bool {
    fn members<'t>(t: &'t T, out: &mut Vec<&'t T>) {
        match t {
            T::Optional(i) => members(i, out),
            T::Union(ps) => ps.iter().for_each(|p| members(p, out)),
            t => out.push(t),
        }
    }
    let mut ms = Vec::new();
    members(t, &mut ms);
    ms.iter().any(|m| is(m, "integer"))
        && ms.iter().all(|m| match m {
            T::Name(n) => BASIC.contains(&n.as_str()) && !matches!(n.as_str(), "number" | "any" | "unknown"),
            T::Str(..) | T::Int(_) | T::Bool(_) => true,
            _ => false,
        })
}

/// `---@alias Name T` (with `---|` lines adding members), and the generic
/// names of `---@alias Name<T> ...`.
/// An alias declared again (`---@alias (partial) A boolean`) adds its type.
fn add_alias(out: &mut HashMap<String, T>, n: String, t: T) {
    let t = match out.remove(&n) {
        Some(old) => union(vec![old, t]),
        None => t,
    };
    out.insert(n, t);
}

pub(crate) fn doc_aliases(text: &str) -> (HashMap<String, T>, HashMap<String, Vec<String>>) {
    let mut out = HashMap::default();
    let mut gens = HashMap::default();
    let mut run: Vec<(TextSize, &str)> = Vec::new();
    let mut flush = |run: &mut Vec<(TextSize, &str)>| {
        if run.iter().any(|(_, l)| l.contains("@alias")) {
            let (tags, _) = crate::luacats::parse_lines(run.drain(..));
            let mut cur: Option<(String, Vec<T>)> = None;
            for t in tags {
                match t.tag {
                    Tag::Alias { name, ty, generics } => {
                        if let Some((n, parts)) = cur.take() {
                            add_alias(&mut out, n, union(parts));
                        }
                        if !generics.is_empty() {
                            gens.insert(name.clone(), generics);
                        }
                        cur = Some((name, ty.into_iter().collect()));
                    }
                    Tag::AliasValue { ty, .. } => {
                        if let Some((_, parts)) = &mut cur {
                            parts.push(ty);
                        }
                    }
                    _ => {}
                }
            }
            if let Some((n, parts)) = cur {
                add_alias(&mut out, n, union(parts));
            }
        }
        run.clear();
    };
    let mut at = 0usize;
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        let t = body.trim_start();
        if t.starts_with("---") {
            let lead = body.len() - t.len();
            run.push((TextSize::from((at + lead + 2) as u32), &t[2..]));
        } else {
            flush(&mut run);
        }
        at += line.len();
    }
    flush(&mut run);
    (out, gens)
}

/// What the statements before a read say about a global (`flow_value`).
enum Flow {
    /// No write of it.
    None,
    /// A write with its own type, or `function G()`: the declared type alone.
    Typed,
    /// A write of a value with no type of its own.
    Value(T),
    /// Writes in some branches of an `if`: their values, with what came before.
    Partial(T),
}

/// The `---@` tags of the comments a statement starts with.
fn stat_tags(text: &str, n: &SyntaxNode) -> Vec<Tag> {
    let mut lines = Vec::new();
    for e in n.children_with_tokens() {
        match e {
            rowan::NodeOrToken::Token(t) if t.kind() == COMMENT => {
                if let Some(rest) = text[t.text_range()].strip_prefix("--") {
                    lines.push((t.text_range().start() + TextSize::from(2), rest));
                }
            }
            // A blank line: the comments above it are not this statement's (LuaLS).
            rowan::NodeOrToken::Token(t) if t.kind() == WHITESPACE && t.text().matches('\n').count() > 1 => {
                lines.clear()
            }
            rowan::NodeOrToken::Token(t) if t.kind() == WHITESPACE => {}
            _ => break,
        }
    }
    // `local x ---@type T`, `a = {}, ---@type T`: after it on its line.
    if let Some(t) = crate::util::trailing_type_comment(n) {
        lines.push((t.text_range().start() + TextSize::from(2), &text[t.text_range()][2..]));
    }
    let mut out: Vec<Tag> = Vec::new();
    for t in crate::luacats::parse_lines(lines).0.into_iter().map(|t| t.tag) {
        // `---| "a"` lines under a `---@type T` add to its union.
        if let (Tag::AliasValue { ty, .. }, Some(Tag::Type { tys })) = (&t, out.last_mut())
            && let Some(first) = tys.first_mut()
        {
            let mut parts = match std::mem::replace(first, unknown()) {
                T::Union(ps) => ps,
                x => vec![x],
            };
            parts.push(ty.clone());
            *first = T::Union(parts);
            continue;
        }
        out.push(t);
    }
    out
}

/// A table field's own `---@type` (above it, or after it on its line): its
/// type whatever the value (LuaLS).
fn field_doc_type(text: &str, field: &SyntaxNode) -> Option<T> {
    stat_tags(text, field).into_iter().find_map(|t| match t {
        Tag::Type { tys } => tys.into_iter().next(),
        _ => None,
    })
}

/// `expr --[[@as T]]`, or `expr --@as T` ending the line.
pub(crate) fn cast_after(e: &SyntaxNode) -> Option<T> {
    let mut t = cfx_lua_syntax::next_token(&e.last_token()?);
    let mut newline = false;
    while let Some(tok) = &t {
        if tok.kind() != WHITESPACE {
            break;
        }
        newline |= tok.text().contains('\n');
        t = cfx_lua_syntax::next_token(tok);
    }
    let tok = t.filter(|t| t.kind() == BLOCK_COMMENT || (t.kind() == COMMENT && !newline))?;
    let (inner, _) = crate::luacats::as_comment(tok.text())?;
    let (tags, _) = crate::luacats::parse_block(&format!("---@type {inner}"), TextSize::from(0));
    tags.into_iter().find_map(|t| match t.tag {
        Tag::Type { tys } => tys.into_iter().next(),
        _ => None,
    })
}

/// The class a `---@class` tag of a statement declares.
/// The last `---@class` of a statement's doc block: the one its variable is.
/// Stacked `---@class` lines bind only the last (LuaLS); none when a
/// `---@type` after it makes the variable a value (`luacats::own`).
fn class_tag(text: &str, st: &SyntaxNode) -> Option<String> {
    match crate::luacats::own(&stat_tags(text, st))? {
        crate::luacats::Own::Class(c) => Some(c.to_string()),
        crate::luacats::Own::Type(_) => None,
    }
}

fn token_kind_type(t: &SyntaxToken) -> Option<T> {
    Some(match t.kind() {
        NIL_KW => name("nil"),
        TRUE_KW | FALSE_KW => name("boolean"),
        STRING | LONG_STRING => name("string"),
        // CfxLua: `` `WEAPON_PISTOL` `` is the name's joaat hash.
        HASH_STRING => name("integer"),
        NUMBER => {
            let s = t.text();
            let hex = s.starts_with("0x") || s.starts_with("0X");
            let float = if hex { s.contains(['.', 'p', 'P']) } else { s.contains(['.', 'e', 'E']) };
            name(if float { "number" } else { "integer" })
        }
        _ => return None,
    })
}

fn fun_rets(f: &FunType) -> Vec<T> {
    f.rets.iter().map(|r| if matches!(r.ty, T::Dots) { unknown() } else { r.ty.clone() }).collect()
}

/// Type names in `t` that are neither builtin nor a known class or alias:
/// generics of a `fun` type without `---@generic`.
fn open_names(t: &T, out: &mut Vec<String>, inf: &Infer) {
    match t {
        T::Name(n) => {
            let builtin = matches!(
                n.as_str(),
                "nil"
                    | "any"
                    | "unknown"
                    | "boolean"
                    | "number"
                    | "integer"
                    | "string"
                    | "table"
                    | "function"
                    | "thread"
                    | "userdata"
            );
            if !builtin && inf.class_def(n).is_none() && !inf.aliases.contains_key(n) && !out.contains(n) {
                out.push(n.clone());
            }
        }
        T::Optional(i) | T::Array(i) => open_names(i, out, inf),
        T::Union(ps) => ps.iter().for_each(|p| open_names(p, out, inf)),
        T::Generic(_, args) => args.iter().for_each(|a| open_names(a, out, inf)),
        _ => {}
    }
}

/// What a call needs to know about the function called.
/// A class with its parents, and the `---@field` names they declare.
/// A table against a type: the required fields it lacks, its named fields
/// the type does not have.
pub(crate) type TableFit = (Vec<String>, Vec<(TextRange, String)>);
type ClassChain = (Vec<String>, crate::fx::HashSet<String>);

/// `T?`, `T|nil` or `nil`.
fn maybe_nil(t: &T) -> bool {
    match t {
        T::Optional(_) => true,
        T::Name(n) => n == "nil",
        T::Union(ps) => ps.iter().any(maybe_nil),
        _ => false,
    }
}

fn mentions_any(t: &T) -> bool {
    match t {
        T::Name(n) => n == "any",
        T::Union(ps) => ps.iter().any(mentions_any),
        T::Optional(i) => mentions_any(i),
        _ => false,
    }
}

/// A field a table may leave out: optional, nil-able, `any` or `unknown`.
fn nil_able(t: &T) -> bool {
    match t {
        T::Optional(_) => true,
        T::Name(n) => matches!(n.as_str(), "nil" | "any" | "unknown"),
        T::Union(ps) => ps.iter().any(nil_able),
        _ => false,
    }
}

/// A database row class the workspace gives its columns (`sql.row:t`).
fn is_row_class(t: &T) -> bool {
    matches!(t, T::Name(n) if crate::sql_schema::parse_row_class(n).is_some() || crate::sql_schema::rows_element(n).is_some())
}

fn has_unknown(t: &T) -> bool {
    match t {
        T::Name(n) => n == "unknown",
        T::Union(ps) => ps.iter().any(has_unknown),
        T::Optional(i) => has_unknown(i),
        _ => false,
    }
}

/// The types `cast` compares by name (`true` / `false` are `boolean`).
const BASIC: &[&str] =
    &["nil", "boolean", "number", "integer", "string", "table", "function", "thread", "userdata", "lightuserdata"];

enum Kind {
    Basic(&'static str),
    /// A `---@class` of this file.
    Class(String),
    Unknown,
}

struct Callee {
    params: Vec<Option<T>>,
    rets: Vec<T>,
    generics: Vec<String>,
    /// `function C:f()`: the implicit `self` (its `---@param self T`), which a
    /// `C.f(obj)` call passes first.
    self_param: Option<Option<T>>,
}

/// The `type()` name a value of type `m` surely has, when known.
fn type_kind(m: &T) -> Option<&str> {
    match m {
        T::Fun(_) => Some("function"),
        T::Str(..) => Some("string"),
        T::Bool(_) => Some("boolean"),
        T::Int(_) => Some("integer"),
        T::Table(_) | T::Array(_) | T::Tuple(_) => Some("table"),
        T::Generic(g, _) if g == "table" => Some("table"),
        T::Name(n)
            if matches!(
                n.as_str(),
                "string" | "number" | "integer" | "boolean" | "table" | "function" | "nil" | "thread" | "userdata"
            ) =>
        {
            Some(n)
        }
        _ => None,
    }
}

/// Local `d` is the file's only declaration of its name and is never written
/// after it: a call through it is keyed by its name (`ext_calls`).
pub(crate) fn lone_local(names: &Names, d: usize) -> bool {
    let decl = &names.decls[d];
    decl.kind == DeclKind::Local
        && names.decls.iter().filter(|o| o.name == decl.name).count() == 1
        && !names.refs.iter().any(|r| r.target == Target::Decl(d) && r.access == Access::Write)
}

/// Local `d` is never written after its declaration, though another local
/// of the file has its name: a call through it is keyed by its name and `#d`.
fn set_once_local(names: &Names, d: usize) -> bool {
    names.decls[d].kind == DeclKind::Local
        && !names.refs.iter().any(|r| r.target == Target::Decl(d) && r.access == Access::Write)
}

/// Whether the call key `key` may stand for the callee rooted at local `d`:
/// the file's one local of that name, or one keyed by its declaration.
pub(crate) fn keyed_local(names: &Names, d: usize, key: &str) -> bool {
    lone_local(names, d) || key.split(' ').next().is_some_and(|k| k.ends_with(&format!("#{d}")))
}

/// The callee of a call as `ext_calls` keys it: `F`, `A.b.c`, `A:m` (names
/// and dots only, spaces dropped), with `#d` after it when the root is a
/// local set once whose name another local of the file shares; None for
/// any other callee.
pub(crate) fn ext_call_key(text: &str, names: &Names, call: &SyntaxNode) -> Option<String> {
    let method = if call.kind() == METHOD_CALL_EXPR { Some(crate::api::method_name(call)?) } else { None };
    key_of(text, names, &call.first_child()?, method.as_ref().map(|m| m.text()))
}

/// A function read as a value (`F.g` of `local f = F.g`) as `ext_calls`
/// keys a call through it (`ext_call_key`).
pub(crate) fn callee_key(text: &str, names: &Names, callee: &SyntaxNode) -> Option<String> {
    key_of(text, names, callee, None)
}

fn key_of(text: &str, names: &Names, callee: &SyntaxNode, method: Option<&str>) -> Option<String> {
    let mut key: String = text[callee.text_range()].split_whitespace().collect();
    // Names, fields and string keys (`exports['my-res']`), and the running
    // resource's name as an `exports` key (`exports[GetCurrentResourceName()]`).
    if !key
        .replace("[GetCurrentResourceName()]", "")
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '[' | ']' | '\'' | '"' | '-'))
        || key.is_empty()
    {
        return None;
    }
    if let Some(m) = method {
        key.push(':');
        key.push_str(m);
    }
    let root = callee.descendants_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME)?;
    if let Ok(i) = names.refs.binary_search_by_key(&root.text_range().start(), |r| r.range.start())
        && let Target::Decl(d) = names.refs[i].target
        && !lone_local(names, d)
        && set_once_local(names, d)
    {
        key.push_str(&format!("#{d}"));
    }
    Some(key)
}

/// `F.g` read as a value: an index no call, index, assignment or `function`
/// name takes as its callee, object or target.
pub(crate) fn is_value_read(e: &SyntaxNode) -> bool {
    e.kind() == INDEX_EXPR
        && !e.parent().is_some_and(|p| match p.kind() {
            CALL_EXPR | METHOD_CALL_EXPR | INDEX_EXPR => p.first_child().as_ref() == Some(e),
            VAR_LIST => true,
            _ => false,
        })
}

/// `pcall(f, ...)` / `xpcall(f, h, ...)` by its text: `f` (a name or a
/// dotted field), and how many arguments come before `f`'s own.
pub(crate) fn pcall_target(text: &str, call: &SyntaxNode) -> Option<(SyntaxNode, String, usize)> {
    if call.kind() != CALL_EXPR {
        return None;
    }
    let callee = call.first_child().filter(|c| c.kind() == NAME_EXPR)?;
    let shift = match &text[callee.text_range()] {
        "pcall" => 1,
        "xpcall" => 2,
        _ => return None,
    };
    let f = call
        .children()
        .find(|c| c.kind() == ARG_LIST)?
        .first_child()
        .filter(|f| matches!(f.kind(), NAME_EXPR | INDEX_EXPR))?;
    let key: String = text[f.text_range()].split_whitespace().collect();
    if key.is_empty() || !key.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.') {
        return None;
    }
    Some((f, key, shift))
}

/// A callback waited for (`lib.callback.await('shop:data', ...)`) by the
/// callback, whose handlers give what it returns.
pub(crate) fn callback_key(text: &str, call: &SyntaxNode) -> Option<String> {
    let callee = call.first_child().filter(|_| call.kind() == CALL_EXPR)?;
    let c = crate::plugin::callback_call(text[callee.text_range()].trim()).filter(|c| !c.register && c.returns)?;
    let first = call.children().find(|c| c.kind() == ARG_LIST)?.first_child().filter(|a| a.kind() == LITERAL_EXPR)?;
    let name = crate::util::unquote(text[first.text_range()].trim())?;
    Some(format!("{}{name}", c.prefix))
}

/// One type when every overload kept agrees on it.
/// The one `fun(...)` of a type: itself, or the only function of an optional
/// or a union (`fun()?`, the `table|fun(t, k): any` of `__index`).
fn one_fun(t: T) -> Option<Box<FunType>> {
    match t {
        T::Fun(f) => Some(f),
        T::Optional(i) => one_fun(*i),
        T::Union(ms) => {
            let mut funs = ms.into_iter().filter_map(one_fun);
            let f = funs.next()?;
            funs.next().is_none().then_some(f)
        }
        _ => None,
    }
}

/// The type a contextual `fun(...)` gives the parameter at `i`: its own, the
/// `...` one past the list, `any` when it names the parameter but gives no
/// type (`fun(t, k)`). An untyped `...` gives nothing: the arguments of a
/// `RegisterNetEvent` handler (`fun(...)`) come from the network and are
/// typed by hand (`implicit-any`).
fn context_param(f: &FunType, i: usize) -> Option<T> {
    let p = f.params.get(i).or_else(|| f.params.last().filter(|p| p.name == "..."))?;
    match &p.ty {
        Some(t) => Some(t.clone()),
        None => (p.name != "...").then(|| name("any")),
    }
}

fn agreed(mut ts: impl Iterator<Item = Option<T>>) -> Option<T> {
    let first = ts.next()??;
    ts.all(|t| t.as_ref() == Some(&first)).then_some(first)
}

fn fun_info(t: &T) -> Option<Callee> {
    match t {
        T::Fun(f) => Some(Callee {
            params: f.params.iter().map(fun_param_type).collect(),
            rets: fun_rets(f),
            generics: Vec::new(),
            self_param: None,
        }),
        T::Optional(inner) => fun_info(inner),
        _ => None,
    }
}

fn generics(tags: &[Tag]) -> Vec<String> {
    tags.iter()
        .filter_map(|t| match t {
            Tag::Generic { names } => Some(names.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>()),
            _ => None,
        })
        .flatten()
        .collect()
}

/// The flow placeholder for a local declared without a value, before any write.
const UNSET: &str = "<unset>";

/// The `<K>` names (generics left unbound by an earlier call) in a type.
fn open_generics(t: &T, out: &mut Vec<String>) {
    match t {
        T::Name(n) if n.starts_with('<') && n.ends_with('>') => {
            if !out.contains(n) {
                out.push(n.clone());
            }
        }
        T::Optional(i) | T::Array(i) => open_generics(i, out),
        T::Union(ps) | T::Generic(_, ps) | T::Tuple(ps) => ps.iter().for_each(|p| open_generics(p, out)),
        T::Fun(f) => {
            for p in &f.params {
                if let Some(t) = &p.ty {
                    open_generics(t, out);
                }
            }
            for r in &f.rets {
                open_generics(&r.ty, out);
            }
        }
        _ => {}
    }
}

/// Generic names in `pattern` take their part of `actual`.
fn bind(pattern: &T, actual: &T, gens: &[String], out: &mut HashMap<String, T>) {
    match (pattern, actual) {
        (T::Name(g), a) if gens.contains(g) => {
            if !is(a, "unknown") && !is(a, "nil") && !is(a, "any") {
                out.entry(g.clone()).or_insert_with(|| a.clone());
            }
        }
        // `x: T?` given `boolean?`: `T` is `boolean`.
        (T::Optional(p), a) => bind(p, &non_nil(a.clone()), gens, out),
        (T::Union(ps), a) => {
            // `K|integer` given an integer binds nothing.
            let plain = ps.iter().any(|p| p == a || (numeric(p).is_some() && numeric(a).is_some()));
            if !plain {
                for p in ps {
                    bind(p, a, gens, out);
                }
            }
        }
        (T::Generic(pn, pa), T::Generic(an, aa)) if pn == an && pa.len() == aa.len() => {
            for (p, a) in pa.iter().zip(aa) {
                bind(p, a, gens, out);
            }
        }
        (T::Generic(pn, pa), T::Array(e)) if pn == "table" && pa.len() == 2 => {
            bind(&pa[0], &name("integer"), gens, out);
            bind(&pa[1], e, gens, out);
        }
        (T::Array(p), T::Array(a)) => bind(p, a, gens, out),
        (T::Table(pf), T::Table(af)) => {
            for p in pf {
                if let Some(a) = af.iter().find(|a| a.key == p.key) {
                    bind(&p.ty, &a.ty, gens, out);
                }
            }
        }
        (T::Array(p), T::Generic(an, aa)) if an == "table" && aa.len() == 2 => bind(p, &aa[1], gens, out),
        // `{ [1]?: T1, [2]?: T2 }` given `[A, B]`.
        (T::Table(pf), T::Tuple(items)) => {
            for p in pf {
                if let Key::Index(T::Int(i)) = &p.key
                    && let Some(a) = usize::try_from(*i).ok().and_then(|i| i.checked_sub(1)).and_then(|i| items.get(i))
                {
                    bind(&p.ty, a, gens, out);
                }
            }
        }
        (T::Fun(pf), T::Fun(af)) => {
            for (p, a) in pf.params.iter().zip(&af.params) {
                if let (Some(p), Some(a)) = (&p.ty, &a.ty) {
                    bind(p, a, gens, out);
                }
            }
            for (p, a) in pf.rets.iter().zip(&af.rets) {
                bind(&p.ty, &a.ty, gens, out);
            }
        }
        _ => {}
    }
}

/// Bound generics replaced; an unbound one is `unknown` at the top and `<T>`
/// inside another type, as LuaLS shows them.
fn subst(t: &T, map: &HashMap<String, T>, gens: &[String], top: bool) -> T {
    let s = |x: &T| subst(x, map, gens, false);
    match t {
        T::Name(g) if gens.contains(g) => map.get(g).cloned().unwrap_or_else(|| {
            if top {
                unknown()
            } else if g.starts_with('<') {
                name(g)
            } else {
                name(&format!("<{g}>"))
            }
        }),
        T::Optional(i) => T::Optional(Box::new(s(i))),
        T::Union(ps) => union(ps.iter().map(|p| subst(p, map, gens, top)).collect()),
        T::Array(i) => T::Array(Box::new(s(i))),
        T::Generic(n, args) => T::Generic(n.clone(), args.iter().map(s).collect()),
        T::Tuple(items) => T::Tuple(items.iter().map(s).collect()),
        // `{ [K]: V }`: the key type is put in too.
        T::Table(fields) => T::Table(
            fields
                .iter()
                .map(|f| crate::luacats::TableField {
                    key: match &f.key {
                        Key::Index(k) => Key::Index(s(k)),
                        k => k.clone(),
                    },
                    ty: s(&f.ty),
                    optional: f.optional,
                })
                .collect(),
        ),
        T::Fun(f) => {
            let mut f = (**f).clone();
            for p in &mut f.params {
                p.ty = p.ty.as_ref().map(s);
            }
            for r in &mut f.rets {
                r.ty = s(&r.ty);
            }
            T::Fun(Box::new(f))
        }
        _ => t.clone(),
    }
}

/// An operator expression that raises an error on a nil operand: arithmetic,
/// bitwise, `..`, `<` / `<=` / `>` / `>=`, unary `-` / `~` and `#` (not `==`,
/// `~=`, `and`, `or`, `not`).
fn nil_fails_operand(op: &SyntaxNode) -> bool {
    has_op(
        op,
        &[PLUS, MINUS, STAR, SLASH, SLASH2, PERCENT, CARET, AMP, TILDE, PIPE, SHL, SHR, DOT2, LT, LTEQ, GT, GTEQ, HASH],
    )
}

/// A binary expression whose operator is one of `ops`.
fn has_op(e: &SyntaxNode, ops: &[cfx_lua_syntax::SyntaxKind]) -> bool {
    e.children_with_tokens().filter_map(|x| x.into_token()).any(|t| ops.contains(&t.kind()))
}

#[cfg(test)]
mod tests;
