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

use crate::luacats::{DocType as T, FunType, Key, Tag};
use crate::names::{Access, DeclKind, Names, Target};
use crate::{Parse, TextRange, TextSize};
use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::{SyntaxNode, SyntaxToken};
use std::cell::{Cell, RefCell};
use crate::fx::HashMap;

mod hover;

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
            let kept: Vec<T> = parts.into_iter().filter(|p| !matches!(p, T::Bool(false))).map(|p| if is(&p, "boolean") { T::Bool(true) } else { p }).collect();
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
    let kept: Vec<T> = members_of(&non_nil(t)).into_iter().filter(|p| !matches!(p, T::Bool(false)) && !is(p, "nil")).collect();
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

/// The first names of the `typeof x.y` types in the file: `.tlua` inline
/// types and doc comments.
pub(crate) fn typeof_heads(root: &SyntaxNode) -> Vec<String> {
    let mut out = Vec::new();
    for t in root.descendants_with_tokens().filter_map(|e| e.into_token()) {
        let words: Vec<&str> = if t.kind() == COMMENT && t.text().starts_with("---") && t.text().contains("typeof") {
            t.text().split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.')).collect()
        } else if t.parent().is_some_and(|p| p.kind() == TYPE_TYPEOF) && t.text() == "typeof" {
            let next = t.parent().and_then(|p| p.children_with_tokens().filter_map(|e| e.into_token()).find(|x| x.kind() == NAME && x.text() != "typeof"));
            if let Some(n) = next {
                out.push(n.text().to_string());
            }
            continue;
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
    table.children().filter(|f| f.kind() == FIELD_NAMED).any(|f| f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).is_some_and(|t| t.text() == field))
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
        return fields.iter().map(|f| f.first_child().and_then(|x| const_literal_shape(&x, depth + 1))).collect::<Option<Vec<_>>>().map(T::Tuple);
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
        FIELD_NAMED => f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).map(|t| Key::Name(t.text().to_string())),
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
    literal_type(v).or_else(|| (v.kind() == LITERAL_EXPR && v.first_token().is_some_and(|t| t.kind() == NUMBER)).then(|| name("number")))
}

/// `v as const`, `v --[[@as const]]`.
fn is_const_cast(v: &SyntaxNode) -> bool {
    let cast = match v.kind() {
        CAST_EXPR => v.children().find(|c| c.kind() == AS_TYPE).and_then(|a| a.children().find_map(|c| crate::tlua::doc_type(&c))),
        _ => cast_after(v),
    };
    cast.is_some_and(|t| is(&t, "const"))
}

/// The value inside `(v)`, `v as T`, `v!` and `v satisfies T`.
fn unwrap_value(v: SyntaxNode) -> SyntaxNode {
    match v.kind() {
        PAREN_EXPR | CAST_EXPR | NON_NULL_EXPR | SATISFIES_EXPR => match v.first_child() {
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

/// The `T` of `v satisfies T`.
fn satisfies_type(e: &SyntaxNode) -> Option<T> {
    e.children().find(|c| c.kind() == AS_TYPE).and_then(|a| a.children().find_map(|c| crate::tlua::doc_type(&c)))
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
                && crate::util::token_at(&inf.root, x.range.start()).and_then(|t| t.parent_ancestors().find(|a| a.kind() == FUNC_BODY)) == home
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
                    e.kind() == NAME_EXPR && e.parent().is_some_and(|p| p.kind() == ARG_LIST || (p.kind() == METHOD_CALL_EXPR && p.first_child().as_ref() == Some(&e)))
                })
        });
        if handed {
            return Some(Some(Effect::Set(self.declared.clone())));
        }
        // A call here, when other code holds the table (a closure that sets
        // the field, a global): it may have set it. A write of the field
        // after its value's call (`t.f = get()`) still gives that value.
        if self.reachable && self.calls(s) && !(s.kind() == ASSIGN_STAT && s.children().find(|c| c.kind() == VAR_LIST).is_some_and(|l| l.children().any(|v| (self.same)(&v)))) {
            return Some(Some(Effect::Set(self.declared.clone())));
        }
        if !inf.text[r].contains(self.field) {
            return Some(None);
        }
        match s.kind() {
            ASSIGN_STAT => {
                let vars: Vec<SyntaxNode> = s.children().find(|c| c.kind() == VAR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                let Some(i) = vars.iter().rposition(|v| (self.same)(v)) else { return Some(None) };
                let values: Vec<SyntaxNode> = s.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                match values.get(i) {
                    // The last value of a list fills the rest: a call's later returns.
                    Some(v) if i + 1 < values.len() || !matches!(v.kind(), CALL_EXPR | METHOD_CALL_EXPR | VARARG_EXPR) => {
                        // A table constructor, a value of no known type: the
                        // declared type (as a typed local keeps it).
                        if crate::util::type_kept(v).kind() == TABLE_EXPR {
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
                        let kept: Vec<T> = inf.open_aliases(members_of(self.declared)).into_iter().filter(|m| vals.iter().any(|v| inf.cast(v, m, 0) != Some(false))).collect();
                        Some(Some(Effect::Set(if kept.is_empty() { self.declared.clone() } else { union(kept) })))
                    }
                    Some(_) => None,
                    None if values.last().is_some_and(|v| matches!(v.kind(), CALL_EXPR | METHOD_CALL_EXPR | VARARG_EXPR)) => None,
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
                    || l.kind() == CALL_STAT && l.first_child().and_then(|c| c.first_child()).is_some_and(|c| matches!(inf.builtin(&c).as_ref(), "error" | "os.exit"))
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
    e.children_with_tokens().filter_map(|x| x.into_token()).find(|t| !matches!(t.kind(), WHITESPACE | COMMENT)).map(|t| t.kind())
}

/// The parts `and` joins in `cond`, through parentheses (`(a and b) and c`:
/// all three); `cond` itself when it is no `and`.
fn conjuncts(cond: &SyntaxNode, out: &mut Vec<SyntaxNode>) {
    // A stack, not recursion: a generated `a and b and ...` can be thousands deep.
    let mut stack = vec![cond.clone()];
    while let Some(c) = stack.pop() {
        match c.kind() {
            PAREN_EXPR if let Some(inner) = c.first_child() => stack.push(inner),
            BINARY_EXPR if bin_op(&c) == Some(AND_KW) => stack.extend(c.children().collect::<Vec<_>>().into_iter().rev()),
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
    if optional && out.len() == 2 && let Some(i) = out.iter().position(|t| is(t, "nil")) {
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
    /// `.tlua` `declare event` / `declare state` of the workspace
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
    /// `.tlua` imports: the type of each imported local, by the start of its
    /// name, from the module that exports it (`with_imports`).
    ext_imports: HashMap<TextSize, T>,
    /// The imported locals that are a class's own table, by the start of the
    /// name (`with_import_classes`): writes on them define the class's fields.
    import_classes: crate::fx::HashSet<TextSize>,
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
    /// `.tlua`: the file writes a type inline (`crate::tlua::has_types`).
    inline_types: std::cell::OnceCell<bool>,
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
    /// `fits_interface` results by (class, interface), and the pairs being
    /// checked now with the lowest of them a check reached again.
    fits: RefCell<HashMap<(String, String), Option<bool>>>,
    fitting: RefCell<Vec<(String, String)>>,
    fit_low: Cell<usize>,
    /// Set when a `cast` below gave up at the depth limit: an unsure fit
    /// found under it is not kept.
    fit_cut: Cell<bool>,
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
    /// The `.tlua` strict profile (`LintConfig::tlua_profile`).
    tlua: Cell<bool>,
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
pub fn inferred_signature(parse: &Parse, names: &Names, text: &str, body_start: TextSize, cx: &crate::FileCtx) -> Option<(Vec<InferredParam>, Vec<String>)> {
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
        let stat = body.ancestors().find(|a| matches!(a.kind(), FUNCTION_STAT | LOCAL_FUNCTION_STAT | LOCAL_STAT | ASSIGN_STAT))?;
        let first = stat.descendants_with_tokens().filter_map(|e| e.into_token()).find(|t| !matches!(t.kind(), COMMENT | WHITESPACE))?;
        let at = text[..usize::from(first.text_range().start())].rfind('\n').map_or(0, |i| i + 1);
        let doc: String = params.iter().map(|(p, t, opt)| format!("---@param {p}{} {t}\n", if *opt { "?" } else { "" })).collect();
        let copy = format!("{}{doc}{}", &text[..at], &text[at..]);
        let parse2 = crate::parse_dialect(&copy, parse.is_tlua());
        let names2 = crate::names(&parse2, &copy);
        let start2 = body_start + TextSize::from(doc.len() as u32);
        let body2 = parse2.syntax().descendants().find(|n| n.kind() == FUNC_BODY && n.text_range().start() == start2)?;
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
pub fn constructor_fields(parse: &Parse, names: &Names, text: &str, table_start: TextSize, cx: &crate::FileCtx) -> Option<Vec<(String, String)>> {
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
        if has_unknown(&t) || mentions_any(&t) || view == "nil" || view.contains('\n') || view.len() > 60 { "any".to_string() } else { view }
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
pub fn type_at_with(parse: &Parse, names: &Names, text: &str, offset: TextSize, settings: &TypeSettings) -> Option<String> {
    FileTypes::new(parse, names, text).type_view_at(offset, settings)
}

impl FileTypes<'_> {
    /// `type_at_with` in this file's context (its side, game, native bridge).
    pub(crate) fn type_view_at(&self, offset: TextSize, settings: &TypeSettings) -> Option<String> {
        type_view_with(&self.inf, offset, settings)
    }

    /// The type of the value `v` as `type_view_at` shows a name's.
    pub(crate) fn value_view(&self, v: &SyntaxNode, settings: &TypeSettings) -> String {
        self.inf.infer_params.set(settings.infer_param_type);
        *self.inf.special.borrow_mut() = settings.special.clone();
        let mut t = self.inf.expr_type(v);
        if settings.expand_alias {
            t = self.inf.view_aliases(&t);
        }
        infer_view(&t, settings.enums_limit)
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
    let mut view = if max > limit { format!("{}...(+{})", views[..limit].join("|"), max - limit) } else { views.join("|") };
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
            .filter_map(|(k, _)| k.strip_prefix("['").or_else(|| k.strip_prefix("[\"")).and_then(|r| r.get(..r.len().checked_sub(2)?)).map(str::to_string))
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
        let numbers: Option<Vec<f64>> = rows.iter().map(|r| r.2.as_deref().and_then(|l| l.parse::<f64>().ok())).collect();
        match numbers {
            Some(_) => rows.sort_by(|a, b| {
                let (x, y): (f64, f64) = (a.2.as_deref().unwrap_or("0").parse().unwrap_or(0.0), b.2.as_deref().unwrap_or("0").parse().unwrap_or(0.0));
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
    /// `cast_tables`, computed once.
    cast_tables: std::cell::OnceCell<CastTables>,
    /// Globals other files of the resource make class tables (`---@class C`
    /// above `C = {}`, `.tlua` `C = {} as C`), by name: whose code
    /// `function C:m()` is, for `private` / `protected` (`with_class_tables`).
    ext_class_tables: HashMap<String, String>,
    /// A value whose type is only inferred (no doc gives it) is weighed too,
    /// where the inference holds (`inferred_sound`): for data sent to an NUI
    /// page or a handler, whose types are the contract (`weighing_inferred`).
    weigh_inferred: bool,
    /// Locals importing another file's class table, by declaration.
    ext_class_locals: HashMap<usize, String>,
    /// (class, field) another file writes on the class's own table.
    ext_table_fields: crate::fx::HashSet<(String, String)>,
}

/// `.tlua` class tables: the class the first `{ ... } as T` written to a
/// local (by declaration) or a global (by name) is cast to.
#[derive(Default)]
struct CastTables {
    locals: HashMap<usize, String>,
    globals: HashMap<String, String>,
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
        FileTypes { inf: Infer::new(parse.syntax(), names, text), globals: Default::default(), written: Default::default(), class_writes: Default::default(), closed: Default::default(), cast_tables: Default::default(), ext_class_tables: HashMap::default(), ext_class_locals: HashMap::default(), ext_table_fields: Default::default(), weigh_inferred: false }
    }

    pub(crate) fn from_root(root: SyntaxNode, names: &'a Names, text: &'a str) -> FileTypes<'a> {
        FileTypes { inf: Infer::new(root, names, text), globals: Default::default(), written: Default::default(), class_writes: Default::default(), closed: Default::default(), cast_tables: Default::default(), ext_class_tables: HashMap::default(), ext_class_locals: HashMap::default(), ext_table_fields: Default::default(), weigh_inferred: false }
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
        self.inf.tlua.set(c.tlua_profile);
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

    /// The types of a `.tlua` file's imported locals, by the start of each
    /// name (see `Infer::ext_imports`).
    pub(crate) fn with_imports(mut self, ext: &[(TextSize, T)]) -> FileTypes<'a> {
        self.inf.ext_imports.extend(ext.iter().cloned());
        self
    }

    /// The `---@class` a local's statement names.
    pub(crate) fn decl_class(&self, d: usize) -> Option<String> {
        self.inf.decl_stat(d).and_then(|st| class_tag(self.inf.text, &st))
    }

    /// The fields of a local's table a `---@type` or a cast declares: in its
    /// constructor (`local M = { ---@type T x = {} }`) or written by name
    /// (`M.x = {} as T`).
    pub(crate) fn declared_fields_of(&self, d: usize) -> Vec<String> {
        let inf = &self.inf;
        let cast = |v: &SyntaxNode| v.kind() == CAST_EXPR || cast_after(v).is_some();
        let mut out: Vec<String> = Vec::new();
        if let Some(table) = inf.decl_stat(d).and_then(|s| s.children().find(|c| c.kind() == EXPR_LIST)).and_then(|l| l.first_child()).filter(|t| t.kind() == TABLE_EXPR) {
            out.extend(
                table
                    .children()
                    .filter(|f| f.kind() == FIELD_NAMED)
                    .filter(|f| field_doc_type(inf.text, f).is_some() || f.children().last().is_some_and(|v| cast(&v)))
                    .filter_map(|f| f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).map(|t| t.text().to_string())),
            );
        }
        for r in inf.names.refs.iter().filter(|r| r.target == Target::Decl(d)) {
            let Some(var) = crate::util::token_at(&inf.root, r.range.start()).and_then(|t| t.parent()).and_then(|n| n.parent()) else { continue };
            let Some(list) = var.parent().filter(|l| var.kind() == INDEX_EXPR && l.kind() == VAR_LIST) else { continue };
            let Some(field) = crate::lint::field_name(&var) else { continue };
            let i = list.children().position(|c| c == var).unwrap_or(0);
            let Some(stat) = list.parent() else { continue };
            let value = stat.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.children().nth(i));
            let typed = (i == 0 && field_doc_type(inf.text, &stat).is_some()) || value.is_some_and(|v| cast(&v));
            if typed && !out.iter().any(|f| f == field.text()) {
                out.push(field.text().to_string());
            }
        }
        out
    }

    /// `M.x.y` of a name a `.tlua` import declares, as `M.x.y`.
    fn import_field_path(&self, e: &SyntaxNode) -> Option<String> {
        let inf = &self.inf;
        let mut keys = Vec::new();
        let mut n = e.clone();
        while n.kind() == INDEX_EXPR {
            keys.push(crate::lint::field_name(&n)?.text().to_string());
            n = n.first_child()?;
        }
        let Some(Target::Decl(d)) = (n.kind() == NAME_EXPR).then(|| n.first_token()).flatten().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target) else { return None };
        if keys.is_empty() || !inf.ext_imports.contains_key(&inf.names.decls[d].range.start()) {
            return None;
        }
        keys.push(inf.text[n.text_range()].to_string());
        keys.reverse();
        Some(keys.join("."))
    }

    /// See `FileTypes::ext_class_tables`.
    pub(crate) fn with_class_tables(mut self, ext: &[(String, String)], locals: &[(u32, String)], fields: &[(String, String)]) -> FileTypes<'a> {
        self.ext_class_tables.extend(ext.iter().cloned());
        self.ext_class_locals.extend(locals.iter().map(|(d, c)| (*d as usize, c.clone())));
        self.ext_table_fields.extend(fields.iter().cloned());
        self
    }

    /// See `Infer::import_classes`.
    pub(crate) fn with_import_classes(mut self, starts: &[TextSize]) -> FileTypes<'a> {
        self.inf.import_classes.extend(starts.iter().copied());
        self
    }

    /// The type each value export of a module has, by name: a function's
    /// signature from its own types, a local's type.
    /// A type with each `typeof x` replaced by what `x` is in this file, where
    /// that is known: an alias of the file as other files see it.
    pub(crate) fn resolve_typeofs(&self, t: &T) -> T {
        let go = |x: &T| self.resolve_typeofs(x);
        match t {
            T::Generic(n, a) if n == crate::luacats::OP_TYPEOF => self.inf.type_op(n, a, 0).filter(|r| !has_unknown(r)).unwrap_or_else(|| t.clone()),
            T::Generic(n, a) => T::Generic(n.clone(), a.iter().map(go).collect()),
            T::Array(i) => T::Array(Box::new(go(i))),
            T::Optional(i) => T::Optional(Box::new(go(i))),
            T::Union(ms) => T::Union(ms.iter().map(go).collect()),
            T::Tuple(ms) => T::Tuple(ms.iter().map(go).collect()),
            T::Table(fs) => T::Table(fs.iter().map(|f| crate::luacats::TableField { ty: go(&f.ty), ..f.clone() }).collect()),
            T::Fun(f) => {
                let mut f = (**f).clone();
                for p in &mut f.params {
                    p.ty = p.ty.as_ref().map(go);
                }
                for r in &mut f.rets {
                    r.ty = go(&r.ty);
                }
                T::Fun(Box::new(f))
            }
            _ => t.clone(),
        }
    }

    pub(crate) fn export_types(&self, exports: &[crate::tlua_modules::Export]) -> Vec<(String, T)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        for e in exports.iter().filter(|e| !e.is_type) {
            let Some(d) = e.decl else { continue };
            let t = match inf.names.decls[d].kind {
                DeclKind::LocalFunction => crate::util::token_at(&inf.root, e.range.start())
                    .and_then(|tok| tok.parent_ancestors().find(|a| matches!(a.kind(), FUNCTION_STAT | LOCAL_FUNCTION_STAT)))
                    .and_then(|stat| stat.children().find(|c| c.kind() == FUNC_BODY))
                    .map_or_else(|| name("function"), |body| T::Fun(Box::new(self.export_signature(&body)))),
                // A `---@class` on it: the class, which every file sees.
                _ => match inf.decl_stat(d).and_then(|st| class_tag(inf.text, &st)) {
                    Some(class) => name(&class),
                    None => self.with_written_fields(d, inf.decl_type(d)),
                },
            };
            out.push((e.name.clone(), t));
        }
        out
    }

    /// What an importer sees of a module's function: its written signature,
    /// with the values its body returns when no return type is written (as a
    /// call in the module itself sees them).
    fn export_signature(&self, body: &SyntaxNode) -> FunType {
        let mut f = self.documented_signature(body).unwrap_or_else(|| FunType {
            params: body
                .children()
                .filter(|c| c.kind() == PARAM_LIST)
                .flat_map(|l| l.children().filter(|p| p.kind() == PARAM).collect::<Vec<_>>())
                .filter_map(|p| p.first_token())
                .map(|t| crate::luacats::FunParam { name: if t.kind() == DOT3 { "...".to_string() } else { t.text().to_string() }, ty: None, optional: false })
                .collect(),
            rets: Vec::new(),
            is_async: false,
        });
        if f.rets.is_empty() {
            f.rets = self.inf.body_returns(body).into_iter().map(|ty| crate::luacats::FunRet { ty, name: None, optional: false }).collect();
        }
        f
    }

    /// The type an importer sees of a value the module stores: a function's
    /// signature (a `function` expression, or the name of a local function),
    /// else the value's type.
    fn export_value(&self, v: &SyntaxNode) -> T {
        let inf = &self.inf;
        // `M.x = v as T`: `T`, as a `---@type` above it gives.
        if v.kind() == CAST_EXPR || cast_after(v).is_some() {
            let t = inf.expr_type(v);
            if !has_unknown(&t) {
                return t;
            }
        }
        let body = match v.kind() {
            FUNCTION_EXPR => v.children().find(|c| c.kind() == FUNC_BODY),
            NAME_EXPR => v
                .first_token()
                .and_then(|tok| inf.names.refs.iter().find(|r| r.range == tok.text_range()))
                .and_then(|r| match r.target {
                    Target::Decl(d) if inf.names.decls[d].kind == DeclKind::LocalFunction => Some(d),
                    _ => None,
                })
                .and_then(|d| crate::util::token_at(&inf.root, inf.names.decls[d].range.start()))
                .and_then(|tok| tok.parent_ancestors().find(|a| matches!(a.kind(), FUNCTION_STAT | LOCAL_FUNCTION_STAT)))
                .and_then(|stat| stat.children().find(|c| c.kind() == FUNC_BODY)),
            _ => None,
        };
        if body.is_none()
            && let Some(shape) = inf.ctor_shape(v)
        {
            return shape;
        }
        body.map_or_else(|| inf.expr_type(v), |b| T::Fun(Box::new(self.export_signature(&b))))
    }

    /// An exported local table with the fields the module writes on it after
    /// its constructor (`function M.f()`, `M.x = v`): the importer reads them
    /// as the module's own code does. A method (`function M:f()`) and a field
    /// the constructor already has are left as they are.
    fn with_written_fields(&self, d: usize, t: T) -> T {
        let mut fields = match &t {
            T::Table(f) => f.clone(),
            T::Name(n) if n == "table" => Vec::new(),
            _ => return t,
        };
        let inf = &self.inf;
        let known = fields.len();
        // A constructor field's own `---@type` (or cast) is its type, as the
        // module's reads see it.
        let mut retyped = false;
        if let Some(table) = inf.decl_stat(d).and_then(|s| s.children().find(|c| c.kind() == EXPR_LIST)).and_then(|l| l.first_child()).filter(|t| t.kind() == TABLE_EXPR) {
            for f in table.children().filter(|f| f.kind() == FIELD_NAMED) {
                let Some(n) = f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME) else { continue };
                let cast = f.children().last().filter(|v| v.kind() == CAST_EXPR || cast_after(v).is_some()).map(|v| inf.expr_type(&v)).filter(|t| !has_unknown(t));
                let Some(ty) = field_doc_type(inf.text, &f).or(cast) else { continue };
                match fields.iter_mut().find(|x| matches!(&x.key, Key::Name(k) if k == n.text())) {
                    Some(field) => field.ty = ty,
                    None => fields.push(crate::luacats::TableField { key: Key::Name(n.text().to_string()), ty, optional: false }),
                }
                retyped = true;
            }
        }
        for r in inf.names.refs.iter().filter(|r| r.target == Target::Decl(d)) {
            let Some(tok) = crate::util::token_at(&inf.root, r.range.start()) else { continue };
            let Some(parent) = tok.parent() else { continue };
            let written = if parent.kind() == FUNC_NAME {
                let parts: Vec<SyntaxToken> = parent.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
                if parts.len() != 2 || parts[0] != tok || parent.children_with_tokens().any(|e| e.kind() == COLON) {
                    continue;
                }
                let sig = parent.parent().and_then(|s| s.children().find(|c| c.kind() == FUNC_BODY)).map(|b| self.export_signature(&b));
                sig.map(|f| (parts[1].text().to_string(), T::Fun(Box::new(f))))
            } else {
                let Some(var) = parent.parent().filter(|v| v.kind() == INDEX_EXPR && v.parent().is_some_and(|l| l.kind() == VAR_LIST)) else { continue };
                let Some(field) = crate::lint::field_name(&var) else { continue };
                let i = var.parent().and_then(|l| l.children().position(|c| c == var)).unwrap_or(0);
                let stat = var.parent().and_then(|l| l.parent());
                // `---@type` above `M.f = ...`: the field's type whatever the value (LuaLS).
                match stat.as_ref().filter(|_| i == 0).and_then(|s| field_doc_type(inf.text, s)) {
                    Some(ty) => Some((field.text().to_string(), ty)),
                    None => {
                        let value = stat.and_then(|s| s.children().find(|c| c.kind() == EXPR_LIST)).and_then(|l| l.children().nth(i));
                        value.map(|v| (field.text().to_string(), self.export_value(&v)))
                    }
                }
            };
            let Some((key, ty)) = written else { continue };
            if !fields.iter().any(|f| matches!(&f.key, Key::Name(n) if *n == key)) {
                fields.push(crate::luacats::TableField { key: Key::Name(key), ty, optional: false });
            }
        }
        if fields.len() == known && !retyped { t } else { T::Table(fields) }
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

    /// What a value surely is, as FiveM's native bridge sees it: each member
    /// of its type as `number`, `string`, `boolean`, `nil`, `table`, `function`
    /// or `vector`. None when one member is anything else (a class, `any`, a
    /// type the inference cannot tell).
    pub(crate) fn value_kinds(&self, e: &SyntaxNode) -> Option<Vec<&'static str>> {
        let t = self.inf.expr_type(e);
        if self.inf.exhausted.get() {
            return None;
        }
        let mut out: Vec<&'static str> = Vec::new();
        for m in members_of(&t) {
            let kind = match &m {
                T::Int(_) => "number",
                T::Str(..) => "string",
                T::Bool(_) => "boolean",
                T::Fun(_) => "function",
                T::Table(_) | T::Array(_) | T::Tuple(_) => "table",
                T::Generic(n, _) if n == "table" => "table",
                T::Name(n) => match n.as_str() {
                    "number" | "integer" => "number",
                    "string" => "string",
                    "boolean" => "boolean",
                    "nil" => "nil",
                    "table" => "table",
                    "function" => "function",
                    "vector2" | "vector3" | "vector4" | "quat" => "vector",
                    _ => return None,
                },
                _ => return None,
            };
            if !out.contains(&kind) {
                out.push(kind);
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// The expression is a string (`('%s'):`, a local holding one).
    pub(crate) fn is_string(&self, e: &SyntaxNode) -> bool {
        let t = non_nil(self.inf.expr_type(e));
        is(&t, "string") || matches!(t, T::Str(..))
    }

    /// The fields completion offers after `e.` by its type: a class's
    /// `---@field`s with its parents' (Field), a shape's names, the entries of
    /// the table constructor the local was declared with (Enum for a literal
    /// value, Function for a function). Private fields show only on the class's
    /// own variable, protected ones on a variable of the class or a child
    /// class it declares. The second list: the fields hidden that way.
    pub(crate) fn member_items(&self, e: &SyntaxNode) -> (Vec<(String, MemberKind)>, Vec<String>) {
        use crate::luacats::Visibility;
        let inf = &self.inf;
        let mut out: Vec<(String, MemberKind)> = Vec::new();
        let mut hidden = Vec::new();
        let decl = (e.kind() == NAME_EXPR)
            .then(|| e.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target))
            .flatten()
            .and_then(|t| match t {
                Target::Decl(d) => Some(d),
                Target::Global => None,
            });
        // `---@class B` on the variable's own statement.
        let own = decl.and_then(|d| inf.decl_stat(d)).and_then(|s| class_tag(inf.text, &s));
        let mut t = inf.expand_aliases(&non_nil(inf.expr_type(e)), 0);
        // A table global of the library (`utf8`): its class.
        if has_unknown(&t)
            && e.kind() == NAME_EXPR
            && decl.is_none()
            && let Some(c) = crate::library::global_class(&inf.text[e.text_range()])
        {
            t = name(&c);
        }
        if let T::Name(class) | T::Generic(class, _) = &t {
            let mut stack = vec![class.clone()];
            let mut seen: Vec<String> = Vec::new();
            while let Some(c) = stack.pop() {
                if seen.contains(&c) || seen.len() > 16 {
                    continue;
                }
                let defs: Vec<&crate::api::ClassDef> = match inf.classes.get(&c) {
                    Some(d) => vec![d],
                    None => crate::library::classes().get(&c).map(|v| v.iter().collect()).unwrap_or_default(),
                };
                for def in defs {
                    for f in &def.fields {
                        let visible = match f.visibility {
                            Some(Visibility::Private) => own.as_deref() == Some(def.name.as_str()),
                            Some(Visibility::Protected) => own.is_some() && own.as_deref() == Some(class.as_str()),
                            _ => true,
                        };
                        if !visible {
                            hidden.push(f.name.clone());
                        } else if !out.iter().any(|(n, _)| *n == f.name) {
                            out.push((f.name.clone(), MemberKind::Field));
                        }
                    }
                    // `---@field ['with quotes'] integer`.
                    for (k, _) in &def.indexes {
                        if let T::Str(s, _) = k
                            && !out.iter().any(|(n, _)| n == s)
                        {
                            out.push((s.clone(), MemberKind::Field));
                        }
                    }
                    stack.extend(def.parents.iter().rev().cloned());
                }
                seen.push(c);
            }
        }
        if let T::Table(shape) = &t {
            for f in shape {
                let name = match &f.key {
                    Key::Name(n) => n.clone(),
                    Key::Index(T::Int(i)) => i.to_string(),
                    Key::Index(T::Str(s, _)) => s.clone(),
                    _ => continue,
                };
                out.push((name, MemberKind::Field));
            }
        }
        let value = decl
            .and_then(|d| inf.decl_stat(d))
            .filter(|s| s.kind() == LOCAL_STAT)
            .and_then(|s| s.children().find(|c| c.kind() == EXPR_LIST))
            .and_then(|l| l.first_child());
        // `setmetatable(t, mt)` with `mt.__index = mt`: what the metatable's
        // `__index` table holds.
        if let Some(call) = value.as_ref().filter(|v| v.kind() == CALL_EXPR)
            && call.first_child().is_some_and(|c| inf.builtin(&c) == "setmetatable")
            && let Some(mt) = call.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.children().nth(1))
            && let Some(Target::Decl(m)) = mt.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target)
        {
            let written = self.local_fields(m);
            if let Some(Some(index)) = written.iter().find(|(n, _)| n == "__index").map(|(_, v)| v.clone())
                && let Some(Target::Decl(target)) = index.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target)
            {
                for (n, _) in self.local_fields(target) {
                    if !out.iter().any(|(o, _)| *o == n) {
                        out.push((n, MemberKind::Field));
                    }
                }
            }
        }
        // The constructor the local was declared with.
        if let Some(table) = value.filter(|t| t.kind() == TABLE_EXPR) {
            for f in table.children() {
                let key = match f.kind() {
                    FIELD_NAMED => f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).map(|t| t.text().to_string()),
                    FIELD_INDEXED => f
                        .first_child()
                        .filter(|k| k.kind() == LITERAL_EXPR)
                        .and_then(|k| k.first_token())
                        .filter(|t| t.kind() == STRING)
                        .map(|t| crate::util::lua_string(t.text())),
                    _ => None,
                };
                let (Some(key), Some(v)) = (key, f.children().last()) else { continue };
                let kind = match v.kind() {
                    LITERAL_EXPR if v.first_token().is_some_and(|t| t.kind() != NIL_KW) => MemberKind::Enum,
                    FUNCTION_EXPR => MemberKind::Function,
                    _ => MemberKind::Field,
                };
                if !out.iter().any(|(n, _)| *n == key) {
                    out.push((key, kind));
                }
            }
        }
        (out, hidden)
    }

    /// The fields a local's table gets: its constructor's and `x.f = v`
    /// writes, with the value when it is a name (`mt.__index = mt`).
    fn local_fields(&self, d: usize) -> Vec<(String, Option<SyntaxNode>)> {
        let inf = &self.inf;
        let mut out: Vec<(String, Option<SyntaxNode>)> = Vec::new();
        if let Some(table) = inf
            .decl_stat(d)
            .and_then(|s| s.children().find(|c| c.kind() == EXPR_LIST))
            .and_then(|l| l.first_child())
            .filter(|t| t.kind() == TABLE_EXPR)
        {
            for f in table.children().filter(|f| f.kind() == FIELD_NAMED) {
                if let Some(n) = f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME) {
                    out.push((n.text().to_string(), f.children().last().filter(|v| v.kind() == NAME_EXPR)));
                }
            }
        }
        for r in inf.names.refs.iter().filter(|r| r.target == Target::Decl(d)) {
            let Some(var) = crate::util::token_at(&inf.root, r.range.start()).and_then(|t| t.parent()).and_then(|n| n.parent()) else { continue };
            if var.kind() != INDEX_EXPR || var.parent().is_none_or(|l| l.kind() != VAR_LIST) {
                continue;
            }
            let Some(field) = crate::lint::field_name(&var) else { continue };
            let stat = var.parent().and_then(|l| l.parent());
            let i = var.parent().and_then(|l| l.children().position(|c| c == var)).unwrap_or(0);
            let v = stat.and_then(|s| s.children().find(|c| c.kind() == EXPR_LIST)).and_then(|l| l.children().nth(i)).filter(|v| v.kind() == NAME_EXPR);
            out.push((field.text().to_string(), v));
        }
        out
    }

    /// The keys a table constructor may still get from the type its position
    /// asks for (a class's `---@field`s with its parents', a `{ x: T }`
    /// shape's names), sorted, each with whether it is optional.
    /// Whether the position of a table constructor asks for a type.
    pub(crate) fn wants_type(&self, table: &SyntaxNode) -> bool {
        self.inf.expected_type(table).is_some()
    }

    pub(crate) fn table_keys(&self, table: &SyntaxNode) -> Vec<(String, bool)> {
        let inf = &self.inf;
        let Some(want) = inf.expected_type(table) else { return Vec::new() };
        let want = inf.expand_aliases(&non_nil(want), 0);
        let mut keys: Vec<(String, bool)> = Vec::new();
        match &want {
            // A class of the library (`iolib`).
            T::Name(class) if !inf.classes.contains_key(class) => {
                for def in crate::library::classes().get(class).into_iter().flatten() {
                    for f in def.fields.iter().filter(|f| f.visibility.is_none()) {
                        if !keys.iter().any(|(n, _)| *n == f.name) {
                            keys.push((f.name.clone(), matches!(f.ty, T::Optional(_))));
                        }
                    }
                }
            }
            T::Name(class) => {
                let mut stack = vec![class.clone()];
                let mut seen = Vec::new();
                while let Some(c) = stack.pop() {
                    if seen.contains(&c) || seen.len() > 16 {
                        continue;
                    }
                    let Some(def) = inf.classes.get(&c) else { continue };
                    for f in def.fields.iter().filter(|f| f.visibility.is_none()) {
                        if !keys.iter().any(|(n, _)| *n == f.name) {
                            keys.push((f.name.clone(), matches!(f.ty, T::Optional(_))));
                        }
                    }
                    stack.extend(def.parents.iter().rev().cloned());
                    seen.push(c);
                }
            }
            T::Table(shape) => {
                for f in shape {
                    if let Key::Name(n) = &f.key {
                        keys.push((n.clone(), f.optional || matches!(f.ty, T::Optional(_))));
                    }
                }
            }
            _ => {}
        }
        let written: Vec<String> = table
            .children()
            .filter(|f| f.kind() == FIELD_NAMED)
            .filter_map(|f| f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).map(|t| t.text().to_string()))
            .collect();
        keys.retain(|(n, _)| !written.contains(n));
        keys.sort();
        keys
    }

    /// The literal values the position of `e` takes (LuaLS's enum completion):
    /// a call argument, the right side of `==` / `~=`, an assigned value, a
    /// constructor entry. `"a"` of `"a"|"b"` through aliases (the library's
    /// too), and an `---@enum`'s fields (`T.x`) and values, or its keys for
    /// `---@enum(key)`.
    pub(crate) fn value_choices(&self, e: &SyntaxNode) -> Vec<Choice> {
        let inf = &self.inf;
        let Some(want) = inf.value_want(e) else { return Vec::new() };
        self.choices_of(&want)
    }

    /// The values of `f 'x'`'s string, the call's only argument.
    pub(crate) fn bare_arg_choices(&self, call: &SyntaxNode) -> Vec<Choice> {
        let inf = &self.inf;
        let Some(callee) = call.first_child() else { return Vec::new() };
        let want = if call.kind() == CALL_EXPR && inf.function_body(&callee).is_none() && let Some(t) = inf.library_param(&callee, 0) {
            Some(t)
        } else {
            inf.callee_info(&callee).and_then(|i| i.params.first().cloned().flatten())
        };
        want.map(|w| self.choices_of(&w)).unwrap_or_default()
    }

    fn choices_of(&self, want: &T) -> Vec<Choice> {
        let inf = &self.inf;
        let mut out = Vec::new();
        inf.choices(want, &mut out, 0);
        let mut seen = crate::fx::HashSet::default();
        out.retain(|c| seen.insert(c.clone()));
        out
    }

    /// The fields LuaLS's hover lists under a local (`core/hover/table.lua`):
    /// the entries of its constructor, the fields read or written on it, its
    /// class's `---@field`s and the members written on the class's own
    /// variables (parents' too), a shape's or a tuple's members. Private and
    /// protected members show only where LuaLS shows them. Sorted as LuaLS
    /// sorts them (names, then `[keys]`, `_names` last; by value when every
    /// entry is a number), `key: type = literal`; past `HOVER_FIELDS` a last
    /// `...(+n)`. None when there are none, or the value is a string.
    pub(crate) fn hover_fields(&self, d: usize, shown: Option<&str>, row: Option<T>) -> Option<Vec<String>> {
        let inf = &self.inf;
        let mut shape = Shape::default();
        let own = inf.decl_stat(d).and_then(|s| class_tag(inf.text, &s));
        self.local_shape(d, &mut shape, None);
        self.metatable_shape(d, &mut shape);
        let mut t = inf.expand_aliases(&non_nil(inf.decl_type(d)), 0);
        // A database row only the workspace types: its columns in place of
        // the unknown fields the file reads on it.
        if (has_unknown(&t) || is(&t, "any") || is_row_class(&t))
            && let Some(r) = row
        {
            t = r;
        }
        // The type the hover shows when the file alone does not know it (a
        // class of the workspace or the library).
        if (has_unknown(&t) || is(&t, "any"))
            && let Some(c) = shown.filter(|c| inf.classes.contains_key(*c) || crate::library::classes().contains_key(*c))
        {
            t = name(c);
        }
        if is(&t, "string") || matches!(t, T::Str(..)) {
            return None;
        }
        self.type_shape(&t, own.as_deref(), &mut shape, Some(d));
        shape.lines(self)
    }

    /// A type as LuaLS's hover shows it: aliases expanded, union members in
    /// LuaLS's order.
    pub(crate) fn hover_view(&self, t: &T) -> String {
        if !self.inf.expand_alias.get() {
            return infer_view(t, 5);
        }
        infer_view(&expand_with(t, &self.inf.aliases, 0), 5)
    }

    /// `hover.expandAlias` off: hover shows an alias by its name.
    pub(crate) fn expand_alias(self, on: bool) -> Self {
        self.inf.expand_alias.set(on);
        self
    }

    /// The shape of the class `self` stands for in a method of it.
    pub(crate) fn class_hover_fields(&self, class: &str) -> Option<Vec<String>> {
        let mut shape = Shape::default();
        self.type_shape(&name(class), Some(class), &mut shape, None);
        shape.lines(self)
    }

    /// What a local's own table holds: its constructor's entries and the
    /// fields read or written on it (`t.x = v`, `function t.f()`, `t.y`).
    fn local_shape(&self, d: usize, shape: &mut Shape, class: Option<&str>) {
        let inf = &self.inf;
        if let Some(st) = inf.decl_stat(d).filter(|s| s.kind() == LOCAL_STAT)
            && let Some(index) = st.children().filter(|c| c.kind() == LOCAL_NAME).position(|n| n.text_range().contains_range(inf.names.decls[d].range))
            && let Some(table) = st.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.children().nth(index)).filter(|v| v.kind() == TABLE_EXPR)
        {
            self.constructor_shape(&table, shape);
        }
        for r in inf.names.refs.iter().filter(|r| r.target == Target::Decl(d)) {
            let Some(tok) = crate::util::token_at(&inf.root, r.range.start()) else { continue };
            let Some(e) = tok.parent().filter(|p| p.kind() == NAME_EXPR) else {
                // `function t.f()` / `function t:f()`.
                if let Some(fname) = tok.parent().filter(|p| p.kind() == FUNC_NAME)
                    && fname.first_token().as_ref() == Some(&tok)
                {
                    let parts: Vec<SyntaxToken> = fname.children_with_tokens().filter_map(|x| x.into_token()).filter(|t| t.kind() == NAME).collect();
                    if let [_, f] = parts.as_slice()
                        && let Some(stat) = fname.parent()
                    {
                        let vis = stat_tags(inf.text, &stat).into_iter().find_map(|t| match t {
                            Tag::Visibility(v) => Some(v),
                            _ => None,
                        });
                        let e = shape.entry(f.text().to_string());
                        e.types.push(name("function"));
                        e.visibility = e.visibility.or(vis);
                        e.class = e.class.clone().or(class.map(str::to_string));
                    }
                }
                continue;
            };
            let Some(parent) = e.parent() else { continue };
            if !matches!(parent.kind(), INDEX_EXPR | METHOD_CALL_EXPR) || parent.first_child().as_ref() != Some(&e) {
                continue;
            }
            let key = if parent.kind() == METHOD_CALL_EXPR {
                crate::api::method_name(&parent).map(|t| t.text().to_string())
            } else {
                match crate::lint::field_name(&parent) {
                    Some(n) => Some(n.text().to_string()),
                    None => parent.children().nth(1).and_then(|k| self.key_text(&k)),
                }
            };
            let Some(key) = key else { continue };
            // Written: `t.x = v` (a `---@type` above it gives the type).
            let mut value = None;
            let mut doc = None;
            let mut vis = None;
            if let Some(vars) = parent.parent().filter(|p| p.kind() == VAR_LIST)
                && let Some(stat) = vars.parent().filter(|s| s.kind() == ASSIGN_STAT)
            {
                let i = vars.children().position(|v| v == parent).unwrap_or(0);
                value = stat.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.children().nth(i));
                for t in stat_tags(inf.text, &stat) {
                    match t {
                        Tag::Type { tys } if doc.is_none() => doc = tys.into_iter().next(),
                        Tag::Visibility(v) => vis = Some(v),
                        _ => {}
                    }
                }
            }
            let entry = shape.entry(key);
            entry.class = entry.class.clone().or(class.map(str::to_string));
            entry.visibility = entry.visibility.or(vis);
            match (doc, value) {
                (Some(t), _) => entry.types.push(t),
                (None, Some(v)) => entry.values.push(v),
                (None, None) => {}
            }
        }
    }

    /// `[k]` of a constructor or an index, by its literal value: written
    /// literals and the constants names hold (`[enum.a]`), not computed keys.
    fn key_text(&self, k: &SyntaxNode) -> Option<String> {
        if !matches!(k.kind(), LITERAL_EXPR | UNARY_EXPR | NAME_EXPR | INDEX_EXPR | PAREN_EXPR) || (k.kind() == UNARY_EXPR && k.first_token().is_some_and(|t| t.kind() == HASH)) {
            return None;
        }
        let v = crate::consts::literal_shown(&self.inf.root, self.inf.names, self.inf.text, k)?;
        Some(format!("[{v}]"))
    }

    fn constructor_shape(&self, table: &SyntaxNode, shape: &mut Shape) {
        let mut position = 0;
        for f in table.children() {
            let (key, value) = match f.kind() {
                FIELD_NAMED => {
                    let Some(name) = f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME) else { continue };
                    (name.text().to_string(), f.children().last())
                }
                FIELD_INDEXED => {
                    let parts: Vec<SyntaxNode> = f.children().collect();
                    let [k, v] = parts.as_slice() else { continue };
                    let Some(k) = self.key_text(k) else { continue };
                    (k, Some(v.clone()))
                }
                // `...` has no key of its own.
                FIELD_POS if f.first_child().is_some_and(|v| v.kind() == VARARG_EXPR) => continue,
                FIELD_POS => {
                    position += 1;
                    (format!("[{position}]"), f.children().next())
                }
                _ => continue,
            };
            if f.kind() != FIELD_POS
                && let Some(t) = field_doc_type(self.inf.text, &f)
            {
                let entry = shape.entry(key);
                entry.types.push(t);
                entry.typed_values.extend(value);
            } else if let Some(v) = value {
                shape.entry(key).values.push(v);
            }
        }
    }

    /// The members a type gives: a class's (with its parents'), a shape's, a
    /// tuple's.
    fn type_shape(&self, t: &T, own: Option<&str>, shape: &mut Shape, skip: Option<usize>) {
        use crate::luacats::Visibility;
        let inf = &self.inf;
        match t {
            T::Name(class) | T::Generic(class, _) if inf.classes.contains_key(class) || crate::library::classes().contains_key(class) => {
                // Parents of the variable's own class, for `---@protected`.
                let own_line = own.map(|o| self.class_line(o)).unwrap_or_default();
                for c in self.class_line(class) {
                    let defs: Vec<&crate::api::ClassDef> = match inf.classes.get(&c) {
                        Some(d) => vec![d],
                        None => crate::library::classes().get(&c).map(|v| v.iter().collect()).unwrap_or_default(),
                    };
                    for def in defs {
                        for f in &def.fields {
                            let (ty, optional) = match &f.ty {
                                T::Optional(i) => ((**i).clone(), true),
                                t => (t.clone(), false),
                            };
                            let e = shape.entry(f.name.clone());
                            // A child's `---@field` hides its parent's.
                            if e.declared {
                                continue;
                            }
                            e.declared = true;
                            e.types.push(ty);
                            e.optional |= optional;
                            e.visibility = e.visibility.or(f.visibility);
                            e.class = e.class.clone().or(Some(c.clone()));
                        }
                        for (k, v) in &def.indexes {
                            let key = match k {
                                T::Int(i) => format!("[{i}]"),
                                T::Str(s, _) => s.clone(),
                                _ => continue,
                            };
                            let (ty, optional) = match v {
                                T::Optional(i) => ((**i).clone(), true),
                                t => (t.clone(), false),
                            };
                            let e = shape.entry(key);
                            e.types.push(ty);
                            e.optional |= optional;
                        }
                    }
                    // The functions a library class's table holds (`utf8.char`).
                    if !inf.classes.contains_key(&c) {
                        for (k, ty) in crate::library::class_members(&c) {
                            let e = shape.entry(k);
                            if e.types.is_empty() && e.values.is_empty() {
                                e.declared = true;
                                e.class = e.class.clone().or(Some(c.clone()));
                                match ty {
                                    T::Optional(i) => {
                                        e.types.push(*i);
                                        e.optional = true;
                                    }
                                    t => e.types.push(t),
                                }
                            }
                        }
                    }
                    // Members written on the class's own variables.
                    for (i, decl) in inf.names.decls.iter().enumerate() {
                        if Some(i) == skip || !matches!(decl.kind, DeclKind::Local) {
                            continue;
                        }
                        let own_variable = |s: SyntaxNode| matches!(crate::luacats::own(&stat_tags(inf.text, &s)), Some(crate::luacats::Own::Class(n)) if n == c.as_str());
                        if inf.decl_stat(i).is_some_and(own_variable) {
                            self.local_shape(i, shape, Some(&c));
                        }
                    }
                }
                // Hide what the variable may not see.
                shape.entries.retain(|(_, e)| match (e.visibility, &e.class) {
                    (Some(Visibility::Private), Some(c)) => own == Some(c.as_str()),
                    (Some(Visibility::Protected), Some(c)) => own_line.contains(c),
                    _ => true,
                });
            }
            T::Tuple(items) => {
                for (i, ty) in items.iter().enumerate() {
                    shape.entry(format!("[{}]", i + 1)).types.push(ty.clone());
                }
            }
            T::Table(fields) => {
                for f in fields {
                    let key = match &f.key {
                        Key::Name(n) => n.clone(),
                        Key::Index(k) => format!("[{}]", crate::luacats::view(k)),
                    };
                    let e = shape.entry(key);
                    e.types.push(f.ty.clone());
                    e.optional |= f.optional;
                }
            }
            _ => {}
        }
    }

    /// A class and its parents, nearest first.
    fn class_line(&self, class: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut stack = vec![class.to_string()];
        while let Some(c) = stack.pop() {
            if out.contains(&c) || out.len() > 16 {
                continue;
            }
            let parents: Vec<String> = match self.inf.classes.get(&c) {
                Some(d) => d.parents.clone(),
                None => crate::library::classes().get(&c).map(|v| v.iter().flat_map(|d| d.parents.clone()).collect()).unwrap_or_default(),
            };
            stack.extend(parents.into_iter().rev());
            out.push(c);
        }
        out
    }

    /// A function's signature as LuaLS's hover writes it: `(a: any, b?: T,
    /// ...any)`, its return lines (`  -> T`, `  2. name: T`) and whether it
    /// is `---@async`.
    pub(crate) fn signature(&self, body: &SyntaxNode) -> (String, Vec<String>, bool) {
        let inf = &self.inf;
        let stat = body.parent().and_then(|h| match h.kind() {
            FUNCTION_STAT | LOCAL_FUNCTION_STAT => Some(h),
            FUNCTION_EXPR => h.ancestors().find(|a| matches!(a.kind(), LOCAL_STAT | ASSIGN_STAT)),
            _ => None,
        });
        let tags = crate::tlua::with_body(stat.map(|s| stat_tags(inf.text, &s)).unwrap_or_default(), body);
        let mut params = Vec::new();
        for p in body.children().filter(|c| c.kind() == PARAM_LIST).flat_map(|l| l.children().filter(|p| p.kind() == PARAM).collect::<Vec<_>>()) {
            let Some(tok) = p.first_token() else { continue };
            if tok.kind() == DOT3 {
                let ty = tags
                    .iter()
                    .find_map(|t| match t {
                        Tag::Param { name, ty: Some(ty), .. } if name == "..." => Some(crate::luacats::view(ty)),
                        _ => None,
                    })
                    .unwrap_or_else(|| "any".to_string());
                // Lua 5.5 names the varargs: `...args: T`.
                match p.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME) {
                    Some(name) => params.push(format!("...{}: {ty}", name.text())),
                    None => params.push(format!("...{ty}")),
                }
                continue;
            }
            params.push(match inf.param_type(&tok) {
                T::Optional(i) => format!("{}?: {}", tok.text(), crate::luacats::view(&i)),
                t => format!("{}: {}", tok.text(), crate::luacats::view(&t)),
            });
        }
        let doc: Vec<crate::luacats::FunRet> = tags
            .iter()
            .filter_map(|t| match t {
                Tag::Return { rets, .. } => Some(rets.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        // A generic of the function shows open: `x: <T>`.
        let generics: Vec<String> = tags
            .iter()
            .filter_map(|t| match t {
                Tag::Generic { names } => Some(names.iter().map(|(g, _)| g.clone()).collect::<Vec<_>>()),
                _ => None,
            })
            .flatten()
            .collect();
        let open = |t: &T| {
            if generics.is_empty() {
                return crate::luacats::view(t);
            }
            let map: HashMap<String, T> = generics.iter().map(|g| (g.clone(), name(&format!("<{g}>")))).collect();
            crate::luacats::view(&subst(t, &map, &generics, true))
        };
        for (p, raw) in params.iter_mut().zip(body.children().filter(|c| c.kind() == PARAM_LIST).flat_map(|l| l.children().filter(|p| p.kind() == PARAM).collect::<Vec<_>>())) {
            if let Some(tok) = raw.first_token().filter(|t| t.kind() == NAME)
                && !generics.is_empty()
            {
                *p = match inf.param_type(&tok) {
                    T::Optional(i) => format!("{}?: {}", tok.text(), open(&i)),
                    t => format!("{}: {}", tok.text(), open(&t)),
                };
            }
        }
        let rets: Vec<(Option<String>, String)> = if doc.is_empty() {
            // `return y()` of a function nothing knows gives no value.
            let unknown_calls = body.children().find(|c| c.kind() == BLOCK).is_some_and(|b| {
                let rs: Vec<SyntaxNode> = b.descendants().filter(|n| n.kind() == RETURN_STAT && n.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() == Some(body)).collect();
                !rs.is_empty()
                    && rs.iter().all(|r| {
                        r.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.children().last()).is_some_and(|e| {
                            e.kind() == CALL_EXPR
                                && e.first_child().filter(|c| c.kind() == NAME_EXPR).and_then(|c| c.first_token()).is_some_and(|t| {
                                    inf.ref_at(t.text_range()).is_some_and(|r| r.target == Target::Global)
                                        && crate::library::library().get(t.text()).is_empty()
                                        && !inf.file_functions().contains_key(t.text())
                                })
                        })
                    })
            });
            let found = inf.body_returns(body);
            if unknown_calls && found.iter().all(|t| is(t, "unknown")) {
                Vec::new()
            } else {
                found.iter().map(|t| (None, open(t))).collect()
            }
        } else {
            doc.into_iter()
                .map(|r| {
                    let ty = if r.optional && !matches!(r.ty, T::Optional(_)) { T::Optional(Box::new(r.ty)) } else { r.ty };
                    if ty == T::Dots { (Some("...".to_string()), "unknown".to_string()) } else { (r.name, open(&ty)) }
                })
                .collect()
        };
        let lines = rets
            .into_iter()
            .enumerate()
            .map(|(i, (n, ty))| {
                let head = if i == 0 { "  -> ".to_string() } else { format!("  {}. ", i + 1) };
                match n.as_deref() {
                    Some("...") => format!("{head}...{ty}"),
                    Some(n) => format!("{head}{n}: {ty}"),
                    None => format!("{head}{ty}"),
                }
            })
            .collect();
        let is_async = tags.iter().any(|t| matches!(t, Tag::Async));
        (format!("({})", params.join(", ")), lines, is_async)
    }

    /// A table constructor where a `---@class` of this file is expected that
    /// leaves out required `---@field`s (not optional, not nil-able), parents'
    /// included: (the class, the missing names).
    pub(crate) fn missing_fields(&self, table: &SyntaxNode) -> Option<(String, Vec<String>)> {
        let inf = &self.inf;
        if inf.exhausted.get() || inf.nui_reply_value(table) {
            return None;
        }
        // `{} --@as T` is an assertion, as TypeScript's `{} as T`: the table
        // is filled later (`function T.f()`), so its fields are not checked.
        if cast_after(table).is_some() {
            return None;
        }
        let want = non_nil(inf.expected_type(table)?);
        // `cfx.strict`: a `{ a: T }` shape (or an alias of one), as TypeScript
        // checks an object literal; LuaLS does not. Not an empty `{}`: Lua
        // code gives one for "none" and fills one later.
        if let T::Table(fs) = inf.expand(&want)
            && inf.ts_strict.get()
            && !fs.is_empty()
            && table.children().next().is_some()
            && fs.iter().all(|f| matches!(f.key, Key::Name(_)))
        {
            let given = given_fields(table)?;
            let missing: Vec<String> = fs
                .iter()
                .filter_map(|f| match &f.key {
                    Key::Name(n) if !f.optional && !nil_able(&f.ty) && !given.contains(n) => Some(n.clone()),
                    _ => None,
                })
                .collect();
            return (!missing.is_empty()).then(|| (crate::luacats::view(&want), missing));
        }
        // `A|B`: the table must have what one of them needs.
        let classes: Vec<String> = match want {
            T::Name(c) => vec![c],
            T::Union(ps) => ps.into_iter().filter(|p| !is(p, "nil")).map(|p| if let T::Name(c) = p { Some(c) } else { None }).collect::<Option<Vec<String>>>()?,
            _ => return None,
        };
        let given = given_fields(table)?;
        let mut best: Option<(String, Vec<String>)> = None;
        for class in classes {
            let missing = self.class_missing(&class, &given)?;
            if missing.is_empty() {
                return None;
            }
            if best.as_ref().is_none_or(|(_, m)| missing.len() < m.len()) {
                best = Some((class, missing));
            }
        }
        best
    }

    fn inferred_signature(&self, body: &SyntaxNode) -> (Vec<InferredParam>, Vec<String>) {
        let inf = &self.inf;
        let params: Vec<String> = body
            .children()
            .filter(|c| c.kind() == PARAM_LIST)
            .flat_map(|l| l.children().filter(|p| p.kind() == PARAM).collect::<Vec<_>>())
            .filter_map(|p| p.first_token().map(|t| t.text().to_string()))
            .collect();
        let mut seen: Vec<Vec<T>> = vec![Vec::new(); params.len()];
        let mut open = vec![false; params.len()];
        let mut short = vec![false; params.len()];
        for call in inf.root.descendants().filter(|n| matches!(n.kind(), CALL_EXPR | METHOD_CALL_EXPR)) {
            let Some(callee) = call.first_child() else { continue };
            let target = match call.kind() {
                CALL_EXPR => inf.function_body(&callee),
                _ => crate::api::method_name(&call).and_then(|m| inf.method_body(&callee, m.text())).filter(|b| !inf.dot_defined(b)),
            };
            // `A.m(obj, x)` on `function A:m(x)`: its arguments are shifted.
            let colon = body.parent().is_some_and(|h| h.kind() == FUNCTION_STAT) && !inf.dot_defined(body);
            if target.as_ref() != Some(body) || (call.kind() == CALL_EXPR && colon) {
                continue;
            }
            let Some(list) = call.children().find(|c| c.kind() == ARG_LIST) else { continue };
            let args: Vec<SyntaxNode> = if list.first_token().is_some_and(|t| t.kind() == L_PAREN) { list.children().collect() } else { vec![list.clone()] };
            for k in 0..params.len() {
                match args.get(k) {
                    // `f(g())`: the rest may be anything.
                    Some(a) if k + 1 == args.len() && crate::util::multi_value(a) => open[k] = true,
                    Some(a) => seen[k].push(widen_deep(&inf.expr_type(a))),
                    None if args.last().is_some_and(crate::util::multi_value) => open[k] = true,
                    None => short[k] = true,
                }
            }
        }
        let shown = |t: &T| -> Option<String> {
            let parts = members_of(&non_nil(t.clone()));
            if parts.is_empty() || has_unknown(t) || mentions_any(t) || parts.len() > 3 {
                return None;
            }
            let v = crate::luacats::view(&non_nil(t.clone()));
            (!v.contains('\n') && v.len() <= 60).then_some(v)
        };
        let params = params
            .into_iter()
            .enumerate()
            .map(|(k, p)| {
                if p == "..." || open[k] || seen[k].is_empty() {
                    return (p, "any".to_string(), false);
                }
                let mut t = union(seen[k].clone());
                // `1` and `0.5` passed: a `number`.
                if members_of(&t).iter().any(|m| is(m, "number")) {
                    t = union(members_of(&t).into_iter().filter(|m| !is(m, "integer")).collect());
                }
                let optional = short[k] || maybe_nil(&t);
                match shown(&t) {
                    Some(v) => (p, v, optional),
                    None => (p, "any".to_string(), false),
                }
            })
            .collect();
        let returns = body.descendants().any(|n| {
            n.kind() == RETURN_STAT && n.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() == Some(body) && n.children().any(|c| c.kind() == EXPR_LIST)
        });
        let rets = if returns {
            inf.body_returns(body)
                .iter()
                .map(|t| {
                    let w = widen_deep(t);
                    match shown(&w) {
                        Some(v) if maybe_nil(&w) => format!("{v}?"),
                        Some(v) => v,
                        None if members_of(&w).iter().all(|m| is(m, "nil")) && !has_unknown(&w) => "nil".to_string(),
                        None => "any".to_string(),
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        (params, rets)
    }

    /// A table constructor against a type it is sent as (an event handler's
    /// `---@param`): the required fields it leaves out, and its named fields
    /// the type does not have (only when it shares one with the type). A
    /// class (another file's too) or a `{ a: T }` shape; None for anything
    /// else, a computed key, a class with `[K]` fields.
    pub(crate) fn table_against(&self, table: &SyntaxNode, want: &T) -> Option<TableFit> {
        let inf = &self.inf;
        if table.kind() != TABLE_EXPR || inf.exhausted.get() {
            return None;
        }
        let given = given_fields(table)?;
        let (missing, known): (Vec<String>, crate::fx::HashSet<String>) = match non_nil(want.clone()) {
            T::Name(c) => {
                if inf.class_def(&c).is_some_and(|d| !d.indexes.is_empty()) {
                    return None;
                }
                let missing = self.class_missing(&c, &given)?;
                let (_, fields) = self.class_chain(&c)?;
                (missing, fields)
            }
            T::Table(shape) => {
                let mut missing = Vec::new();
                let mut known = crate::fx::HashSet::default();
                for f in &shape {
                    let Key::Name(n) = &f.key else { return None };
                    known.insert(n.clone());
                    if !f.optional && !maybe_nil(&f.ty) && !given.contains(n) {
                        missing.push(n.clone());
                    }
                }
                (missing, known)
            }
            _ => return None,
        };
        let named: Vec<SyntaxToken> = table
            .children()
            .filter(|f| f.kind() == FIELD_NAMED)
            .filter_map(|f| f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME))
            .collect();
        let excess = if named.iter().any(|t| known.contains(t.text())) {
            named.iter().filter(|t| !known.contains(t.text())).map(|t| (t.text_range(), t.text().to_string())).collect()
        } else {
            Vec::new()
        };
        Some((missing, excess))
    }

    /// The required fields of a class of this file (parents included) not in
    /// `given`; None when the class or a parent is not all known here.
    fn class_missing(&self, class: &str, given: &[String]) -> Option<Vec<String>> {
        let inf = &self.inf;
        let class = class.to_string();
        let own = inf.declared_class(&class)?;
        let mut required: Vec<String> = Vec::new();
        // `---@class (partial) B: A`: A's fields are not required.
        let partial = own.partial || inf.text.lines().any(|l| {
            let t = l.trim_start().trim_start_matches('-').trim_start();
            t.starts_with("@class") && t.contains("partial") && t.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.')).any(|w| w == class)
        });
        let mut stack = vec![class.clone()];
        let mut seen = crate::fx::HashSet::default();
        let mut declared = crate::fx::HashSet::default();
        while let Some(c) = stack.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            // A parent declared outside the resource may add fields: not told.
            let def = inf.declared_class(&c)?;
            for f in &def.fields {
                // A class's own `---@field x? T` hides a parent's required `x`.
                if declared.insert(f.name.clone()) && !nil_able(&f.ty) {
                    required.push(f.name.clone());
                }
            }
            // `---@field [1] string`.
            for (k, v) in &def.indexes {
                if let T::Int(n) = k
                    && !nil_able(v)
                {
                    required.push(format!("[{n}]"));
                }
            }
            if !partial {
                stack.extend(def.parents.iter().filter(|p| !BASIC.contains(&p.as_str())).cloned());
            }
        }
        Some(required.into_iter().filter(|r| !given.contains(r)).collect())
    }

    /// `Lua.type.checkTableShape`: a local holding an untyped table
    /// constructor, given where a `---@class` of this file is expected, that
    /// lacks a required field or holds one of another type (nested
    /// constructors checked the same way).
    pub(crate) fn shape_mismatch(&self, e: &SyntaxNode, want: &T) -> Option<(String, String)> {
        let inf = &self.inf;
        if !inf.table_shape.get() || e.kind() != NAME_EXPR {
            return None;
        }
        let T::Name(class) = non_nil(want.clone()) else { return None };
        inf.declared_class(&class)?;
        let Target::Decl(d) = inf.ref_at(e.first_token()?.text_range())?.target else { return None };
        let stat = inf.decl_stat(d)?;
        if stat_tags(inf.text, &stat).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. })) {
            return None;
        }
        let table = first_value_of(inf, d).filter(|t| t.kind() == TABLE_EXPR)?;
        // Built in steps: `entry.id = f()` after the constructor, in its function
        // and before the call, gives the table that field too; only a statement of
        // a block around the call, so it runs before the call on every path.
        let home = |n: &SyntaxNode| n.ancestors().find(|a| a.kind() == FUNC_BODY).map(|b| b.text_range());
        // `do ... end` runs straight through; a `repeat` body runs before its `until`.
        // A `goto` of this function between the constructor and the write
        // may skip it when its label (the one of its name in a block around
        // it) comes after the write; a label it cannot find counts as one.
        let own = stat.ancestors().find(|a| a.kind() == FUNC_BODY);
        let body = own.clone().unwrap_or_else(|| inf.root.clone());
        let mine = |n: &SyntaxNode| n.ancestors().find(|a| a.kind() == FUNC_BODY) == own;
        let label = |n: &SyntaxNode| n.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).map(|t| t.text().to_string());
        let labels: Vec<(Option<String>, TextSize, TextRange)> = body
            .descendants()
            .filter(|n| n.kind() == LABEL_STAT && mine(n))
            .filter_map(|n| Some((label(&n), n.text_range().start(), n.parent()?.text_range())))
            .collect();
        let gotos: Vec<(TextRange, Option<String>)> = body.descendants().filter(|n| n.kind() == GOTO_STAT && mine(n)).map(|n| (n.text_range(), label(&n))).collect();
        let around = |n: &SyntaxNode| {
            let at = n.text_range().start();
            let skips = |g: &TextRange, to: &Option<String>| {
                labels.iter().find(|(l, _, block)| to.is_some() && l == to && block.contains_range(*g)).is_none_or(|(_, p, _)| *p > at)
            };
            if gotos.iter().any(|(g, to)| g.start() >= table.text_range().end() && g.end() <= at && skips(g, to)) {
                return false;
            }
            let mut block = n.parent();
            while let Some(b) = block {
                if e.ancestors().any(|a| a == b) {
                    return true;
                }
                let Some(owner) = b.parent() else { return false };
                match owner.kind() {
                    DO_STAT => block = owner.parent(),
                    REPEAT_STAT => return e.ancestors().any(|a| a == owner),
                    _ => return false,
                }
            }
            false
        };
        let later: Vec<(String, Option<SyntaxNode>)> = inf
            .names
            .refs
            .iter()
            .filter(|r| r.target == Target::Decl(d) && r.range.start() >= table.text_range().end() && r.range.end() <= e.text_range().start())
            .filter_map(|r| {
                let object = crate::util::token_at(&inf.root, r.range.start())?.parent()?;
                let index = object.parent().filter(|p| p.kind() == INDEX_EXPR && p.first_child().as_ref() == Some(&object))?;
                let field = crate::lint::field_name(&index)?;
                let targets = index.parent().filter(|p| p.kind() == VAR_LIST)?;
                let assign = targets.parent().filter(|p| p.kind() == ASSIGN_STAT && home(p) == home(&stat) && around(p))?;
                let at = targets.children().position(|c| c == index)?;
                let value = assign.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.children().nth(at));
                Some((field.text().to_string(), value))
            })
            .collect();
        self.table_misfits(&table, &class, 0, &later).then(|| ("table".to_string(), class))
    }

    fn table_misfits(&self, table: &SyntaxNode, class: &str, depth: usize, later: &[(String, Option<SyntaxNode>)]) -> bool {
        let inf = &self.inf;
        if depth > 8 {
            return false;
        }
        let mut given = Vec::new();
        let mut values: Vec<(String, SyntaxNode)> = Vec::new();
        for f in table.children().filter(|f| f.kind() == FIELD_NAMED) {
            let Some(n) = f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME) else { continue };
            given.push(n.text().to_string());
            if let Some(v) = f.first_child() {
                values.push((n.text().to_string(), v));
            }
        }
        for (n, v) in later {
            given.push(n.clone());
            if let Some(v) = v {
                values.push((n.clone(), v.clone()));
            }
        }
        if self.class_missing(class, &given).is_none_or(|m| !m.is_empty()) {
            return self.class_missing(class, &given).is_some();
        }
        for (name, v) in values {
            let Some(ty) = self.class_field_type(class, &name) else { continue };
            if v.kind() == TABLE_EXPR
                && let T::Name(inner) = non_nil(ty.clone())
                && inf.declared_class(&inner).is_some()
            {
                if self.table_misfits(&v, &inner, depth + 1, &[]) {
                    return true;
                }
                continue;
            }
            let got = inf.expr_type(&v);
            if !has_unknown(&ty) && !mentions_any(&ty) && inf.cast(&got, &ty, 0) == Some(false) {
                return true;
            }
        }
        false
    }

    /// The `---@field` type of a class of this file or a parent of it.
    fn class_field_type(&self, class: &str, field: &str) -> Option<T> {
        let inf = &self.inf;
        let mut stack = vec![class.to_string()];
        let mut seen = crate::fx::HashSet::default();
        while let Some(c) = stack.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            let def = inf.declared_class(&c)?;
            if let Some(f) = def.fields.iter().find(|f| f.name == field) {
                return Some(f.ty.clone());
            }
            stack.extend(def.parents.iter().cloned());
        }
        None
    }

    /// Fields read (`v.f`, `v:m()`) on a value of a `---@class` of this file
    /// that neither the class (parents included) declares nor any code of the
    /// file writes under that name: (the name's range, the class, its chain).
    /// Silent for a class with `[K]` index fields, a parent outside the file
    /// or a basic parent (`table`): the caller still checks that no other file
    /// declares one of the chain.
    pub(crate) fn undefined_fields(&self, root: &SyntaxNode) -> Vec<(TextRange, Vec<String>)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        let enums = if inf.text.contains("@enum") { self.enum_fields() } else { Vec::new() };
        if inf.classes.is_empty()
            && inf.ext_classes.is_empty()
            && enums.is_empty()
            && !inf.text.contains("@type")
            && !inf.text.contains("@param")
            && !*inf.inline_types.get_or_init(|| crate::tlua::has_types(&inf.root))
        {
            return out;
        }
        // A computed write somewhere: a field a class or shape lacks stays
        // unknown only when such a write may be on a value of that type
        // (`computed_on`).
        let mut computed = false;
        let mut computed_on: Vec<SyntaxNode> = Vec::new();
        // Every name the file writes as a field, anywhere, with what it is
        // written on: a write on a value of another class does not hide it.
        enum Writer {
            Unknown,
            Node(SyntaxNode),
            Token(SyntaxToken),
        }
        let mut written: HashMap<&str, Vec<Writer>> = HashMap::default();
        for n in root.descendants() {
            let name = match n.kind() {
                INDEX_EXPR if n.parent().is_some_and(|p| p.kind() == VAR_LIST) => {
                    crate::lint::field_name(&n).map(|f| (f, n.first_child().map_or(Writer::Unknown, Writer::Node)))
                }
                FIELD_NAMED => n.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).map(|f| (f, Writer::Unknown)),
                FUNC_NAME => {
                    let parts: Vec<SyntaxToken> = n.children_with_tokens().filter_map(|x| x.into_token()).filter(|t| t.kind() == NAME).collect();
                    let w = if parts.len() == 2 { Writer::Token(parts[0].clone()) } else { Writer::Unknown };
                    parts.last().cloned().map(|f| (f, w))
                }
                _ => None,
            };
            if let Some((t, w)) = name {
                written.entry(self.text_of(t.text_range())).or_default().push(w);
            }
            // A computed write (`t[k] = v`, `rawset`) may set any name.
            if n.kind() == INDEX_EXPR && n.parent().is_some_and(|p| p.kind() == VAR_LIST) && crate::lint::field_name(&n).is_none() {
                computed = true;
                computed_on.extend(n.first_child());
            }
        }
        // The types computed writes write on, asked once and only on a miss.
        let computed_types: std::cell::OnceCell<Vec<T>> = std::cell::OnceCell::new();
        let computed_types = || computed_types.get_or_init(|| computed_on.iter().map(|o| non_nil(inf.expr_type(o))).collect());
        // `rec[k] = v` with `rec` a `Rec` may set any field of `Rec`; a write on
        // another table (or on a value of no known type) does not (LuaLS).
        let computed_hides_class = |names: &[String]| computed && computed_types().iter().any(|t| matches!(t, T::Name(c) if names.contains(c)));
        let globals = self.global_classes();
        let mut chains: HashMap<String, Option<ClassChain>> = HashMap::default();
        // Whether a write of the name may be on a value of these classes.
        let hidden = |field: &str, names: &[String]| {
            written.get(field).is_some_and(|ws| {
                ws.iter().any(|w| {
                    let class = match w {
                        Writer::Unknown => None,
                        Writer::Node(o) => match non_nil(inf.expr_type(o)) {
                            T::Name(c) => Some(c),
                            _ => None,
                        },
                        Writer::Token(t) => self.token_class(t, &globals),
                    };
                    class.is_none_or(|c| names.contains(&c) || inf.declared_class(&c).is_none())
                })
            })
        };
        let mut item = None;
        for n in root.descendants() {
            let (object, field) = match n.kind() {
                INDEX_EXPR if n.parent().is_none_or(|p| p.kind() != VAR_LIST) => match (n.first_child(), crate::lint::field_name(&n)) {
                    (Some(o), Some(f)) => (o, f),
                    _ => continue,
                },
                METHOD_CALL_EXPR => {
                    let Some(o) = n.first_child() else { continue };
                    let Some(f) = n.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME) else { continue };
                    (o, f)
                }
                _ => continue,
            };
            // A NUI handler's `data`: `fivem/nui-callback-field`.
            if n.children_with_tokens().any(|c| c.kind() == QUESTION) || inf.nui_handler_param(&object) == Some(0) {
                continue;
            }
            if !inf.next_item(&mut out, &mut item, n.text_range()) {
                return out;
            }
            // `X.C` on an `---@enum X` without `C`.
            if !computed && let Some((name, keys)) = self.enum_of(&object, &enums) {
                if !keys.contains(field.text()) && !written.contains_key(field.text()) {
                    out.push((field.text_range(), vec![name]));
                }
                continue;
            }
            // Without `cfx.strict` a basic type is checked only on values a doc types.
            let doc_typed = (!inf.ts_strict.get()).then(|| self.doc_typed_value(&object));
            let ot = non_nil(inf.expr_type(&object));
            // `n:upper()` on a `number`, `s:nope()` on a `string`: a value a doc
            // types (any value with `cfx.strict`) that is only
            // numbers, booleans and strings, and a field strings lack too.
            let parts = inf.open_aliases(members_of(&ot));
            let basic = |m: &T| matches!(m, T::Int(_) | T::Str(..) | T::Bool(_)) || ["number", "integer", "boolean", "string"].iter().any(|b| is(m, b));
            if !parts.is_empty()
                && parts.iter().all(basic)
                && doc_typed != Some(false)
                && !written.contains_key(field.text())
                && !(parts.iter().any(|m| matches!(m, T::Str(..)) || is(m, "string")) && !crate::library::library().get(&format!("string.{}", field.text())).is_empty())
            {
                out.push((field.text_range(), Vec::new()));
                continue;
            }
            // `---@type { name: string }`, `item.nmae`: a value a doc types as a
            // shape (an alias of one, or a union of them) without `[K]` fields,
            // none of which has the field, and no code writes the name.
            let shape = |m: &T| matches!(m, T::Table(fs) if !fs.is_empty() && fs.iter().all(|f| matches!(f.key, Key::Name(_))));
            let parts: Vec<T> = parts.into_iter().flat_map(|m| members_of(&inf.expand(&m))).collect();
            if !parts.is_empty() && parts.iter().all(shape) {
                let lacks = |m: &T| matches!(m, T::Table(fs) if !fs.iter().any(|f| matches!(&f.key, Key::Name(n) if n == field.text())));
                if parts.iter().all(lacks)
                    && !written.contains_key(field.text())
                    && doc_typed.unwrap_or_else(|| self.doc_typed_value(&object))
                    && !(computed && computed_types().iter().any(|t| parts.contains(t) || *t == ot))
                {
                    out.push((field.text_range(), Vec::new()));
                }
                continue;
            }
            // `---@param sh Circle|Square`, `sh.radius`: a field only some of
            // the classes have (`cfx.strict`; `sh.kind == 'circle'` narrows
            // first), or none of them (always, as LuaLS).
            // A basic member has no fields but a string's library functions
            // (`Box|string`, `res.v` after `pcall` without testing `ok`).
            if let T::Union(ms) = &ot
                && let Some(rows) = inf.open_aliases(ms.clone()).iter().map(|m| match m {
                    T::Name(c) if inf.declared_class(c).is_some() => self.class_chain(c).map(|(chain, fields)| (chain, fields.contains(field.text()), false)),
                    m if basic(m) => {
                        let stringy = matches!(m, T::Str(..)) || is(m, "string");
                        let has = stringy && !crate::library::library().get(&format!("string.{}", field.text())).is_empty();
                        Some((vec![crate::luacats::view(&widen(m))], has, true))
                    }
                    _ => None,
                }).collect::<Option<Vec<(Vec<String>, bool, bool)>>>()
            {
                // A write of the name may be on one of the classes; no write gives
                // a string or a number a field.
                let lacking: Vec<&(Vec<String>, bool, bool)> = rows.iter().filter(|(_, has, _)| !has).collect();
                let classes: Vec<String> = lacking.iter().filter(|r| !r.2).flat_map(|(chain, _, _)| chain.iter().cloned()).collect();
                let open = !classes.is_empty() && (hidden(field.text(), &classes) || computed_hides_class(&classes));
                // None has it: a basic member alone (`string|Box`, no write gives a
                // string a field) does not make it known.
                let none = lacking.len() == rows.len() && !classes.is_empty() && !open;
                if none {
                    out.push((field.text_range(), classes));
                } else if inf.ts_strict.get() && !lacking.is_empty() && lacking.len() < rows.len() && (!open || lacking.iter().any(|r| r.2)) {
                    let names: Vec<String> = lacking.iter().filter(|r| r.2 || !open).flat_map(|(chain, _, _)| chain.iter().cloned()).collect();
                    out.push((field.text_range(), names));
                }
                continue;
            }
            let T::Name(class) = ot else { continue };
            // A library module's class (`---@type tablelib`): its functions.
            if inf.declared_class(&class).is_none()
                && let Some(members) = crate::library::module_members(&class)
            {
                if !members.contains(field.text()) && !hidden(field.text(), std::slice::from_ref(&class)) {
                    out.push((field.text_range(), Vec::new()));
                }
                continue;
            }
            // `---@generic T: A|B`: a field of neither.
            let classes = if inf.declared_class(&class).is_some() { vec![class] } else { self.generic_bound_classes(&object, &class) };
            if classes.is_empty() {
                continue;
            }
            let mut names = Vec::new();
            let mut known = false;
            for class in &classes {
                let Some(chain) = chains.entry(class.clone()).or_insert_with(|| self.class_chain(class)).clone() else {
                    known = true;
                    break;
                };
                if chain.1.contains(field.text()) {
                    known = true;
                    break;
                }
                names.extend(chain.0);
            }
            if !known && !hidden(field.text(), &names) && !computed_hides_class(&names) {
                out.push((field.text_range(), names));
            }
        }
        inf.end_items(&mut out, item);
        out
    }

    /// The `---@enum`s of the file whose table has only named fields: (the
    /// variable's declaration or global name, the enum, its keys).
    fn enum_fields(&self) -> Vec<(Result<usize, String>, String, crate::fx::HashSet<String>)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        for st in inf.root.descendants().filter(|n| matches!(n.kind(), LOCAL_STAT | ASSIGN_STAT)) {
            let Some(name) = stat_tags(inf.text, &st).into_iter().find_map(|t| match t {
                Tag::Enum { name, .. } => Some(name),
                _ => None,
            }) else {
                continue;
            };
            let Some(table) = st.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()).filter(|t| t.kind() == TABLE_EXPR) else { continue };
            if table.children().any(|f| f.kind() != FIELD_NAMED) {
                continue;
            }
            let keys = table.children().filter_map(|f| f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME)).map(|t| t.text().to_string()).collect();
            let target = match st.kind() {
                LOCAL_STAT => {
                    let Some(n) = st.children().find(|c| c.kind() == LOCAL_NAME) else { continue };
                    let Some(d) = inf.decl_at(n.first_token().map_or(n.text_range(), |t| t.text_range())) else { continue };
                    Ok(d)
                }
                _ => {
                    let Some(v) = st.children().find(|c| c.kind() == VAR_LIST).and_then(|l| l.first_child()).filter(|v| v.kind() == NAME_EXPR) else { continue };
                    Err(inf.text[v.text_range()].to_string())
                }
            };
            out.push((target, name, keys));
        }
        out
    }

    /// The enum a name reads, with its keys.
    fn enum_of<'e>(&self, object: &SyntaxNode, enums: &'e [(Result<usize, String>, String, crate::fx::HashSet<String>)]) -> Option<(String, &'e crate::fx::HashSet<String>)> {
        let inf = &self.inf;
        if object.kind() != NAME_EXPR || enums.is_empty() {
            return None;
        }
        let target = inf.ref_at(object.first_token()?.text_range())?.target;
        enums
            .iter()
            .find(|(t, _, _)| match (t, target) {
                (Ok(d), Target::Decl(x)) => *d == x,
                (Err(g), Target::Global) => *g == inf.text[object.text_range()],
                _ => false,
            })
            .map(|(_, n, k)| (n.clone(), k))
    }

    /// The classes a `---@generic T: A|B` of the function around `e` is bound to.
    fn generic_bound_classes(&self, e: &SyntaxNode, g: &str) -> Vec<String> {
        let inf = &self.inf;
        let Some(st) = e.ancestors().find(|a| a.kind() == FUNC_BODY).and_then(|b| inf.doc_stat_of(&b)) else { return Vec::new() };
        let bound = stat_tags(inf.text, &st).into_iter().find_map(|t| match t {
            Tag::Generic { names } => names.into_iter().find(|(n, _)| n == g).and_then(|(_, b)| b),
            _ => None,
        });
        let members = match bound {
            Some(T::Name(c)) => vec![c],
            Some(T::Union(ps)) => ps.into_iter().filter_map(|p| if let T::Name(c) = p { Some(c) } else { None }).collect(),
            _ => return Vec::new(),
        };
        if members.iter().all(|c| inf.classes.contains_key(c)) { members } else { Vec::new() }
    }

    /// The class a name token's variable defines: `---@class C` above its
    /// `local` or global assignment, and `self` in `function v:m()` of such a
    /// variable.
    fn token_class(&self, tok: &SyntaxToken, globals: &HashMap<String, String>) -> Option<String> {
        let inf = &self.inf;
        match inf.ref_at(tok.text_range())?.target {
            Target::Global => globals.get(tok.text()).cloned(),
            Target::Decl(d) => {
                let decl = &inf.names.decls[d];
                match decl.kind {
                    // An imported class table: the class's own variable.
                    DeclKind::Local if inf.import_classes.contains(&decl.range.start()) => match inf.ext_imports.get(&decl.range.start()) {
                        Some(T::Name(c)) => Some(c.clone()),
                        _ => None,
                    },
                    DeclKind::Local => {
                        let st = inf.decl_stat(d)?;
                        // Only the first name of the statement takes the tag.
                        let first = st.children().find(|c| c.kind() == LOCAL_NAME)?;
                        if first.text_range() != decl.range && !first.text_range().contains_range(decl.range) {
                            return None;
                        }
                        class_tag(inf.text, &st)
                    }
                    DeclKind::SelfParam => {
                        let colon = crate::util::token_at(&inf.root, decl.range.start())?;
                        let fname = colon.parent().filter(|p| p.kind() == FUNC_NAME)?;
                        let parts: Vec<SyntaxToken> = fname.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
                        if parts.len() != 2 {
                            return None;
                        }
                        self.token_class(&parts[0], globals)
                    }
                    _ => None,
                }
            }
        }
    }

    /// Field names of each class's own table in this file: the constructor
    /// under `---@class C` and the writes on a variable of the class.
    fn class_table_fields(&self, globals: &HashMap<String, String>) -> HashMap<String, crate::fx::HashSet<String>> {
        let inf = &self.inf;
        let mut out: HashMap<String, crate::fx::HashSet<String>> = HashMap::default();
        for st in inf.root.descendants().filter(|s| matches!(s.kind(), LOCAL_STAT | ASSIGN_STAT)) {
            let Some(class) = class_tag(inf.text, &st) else { continue };
            let Some(table) = st.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()).filter(|v| v.kind() == TABLE_EXPR) else { continue };
            let names = table.children().filter(|f| f.kind() == FIELD_NAMED).filter_map(|f| crate::fields::table_key(&f).map(|(k, ..)| k));
            out.entry(class).or_default().extend(names);
        }
        for (o, f, _, _) in self.field_writes() {
            if let Some(class) = self.token_class(&o, globals) {
                out.entry(class).or_default().insert(f.text().to_string());
            }
        }
        out
    }

    /// Globals a `---@class` tag sits on (`---@class C` above `C = {}`).
    fn global_classes(&self) -> HashMap<String, String> {
        self.globals.get_or_init(|| self.global_classes_inner()).clone()
    }

    fn global_classes_inner(&self) -> HashMap<String, String> {
        let inf = &self.inf;
        let mut out = HashMap::default();
        for st in inf.root.descendants().filter(|s| s.kind() == ASSIGN_STAT) {
            let Some(target) = st.children().find(|c| c.kind() == VAR_LIST).and_then(|v| v.first_child()).filter(|t| t.kind() == NAME_EXPR) else { continue };
            let Some(tok) = target.first_token() else { continue };
            if inf.ref_at(tok.text_range()).is_some_and(|r| r.target == Target::Global)
                && let Some(c) = class_tag(inf.text, &st)
            {
                out.insert(tok.text().to_string(), c);
            }
        }
        out
    }

    /// The writes of the file as (object token, field token, a `:` method, the
    /// object expression of `o.f = v`): `o.f = v` and `function o.f()` /
    /// `function o:f()` on a plain name, and `a.b.f = v` on a path of names
    /// (the token its first name).
    fn field_writes(&self) -> Vec<(SyntaxToken, SyntaxToken, bool, Option<SyntaxNode>)> {
        let mut out = Vec::new();
        for n in self.inf.root.descendants() {
            match n.kind() {
                INDEX_EXPR if n.parent().is_some_and(|p| p.kind() == VAR_LIST) => {
                    let (Some(o), Some(f)) = (n.first_child().filter(|o| self.name_path(o).is_some()), crate::lint::field_name(&n)) else { continue };
                    if let Some(t) = o.first_token() {
                        out.push((t, f, false, Some(o)));
                    }
                }
                FUNC_NAME => {
                    let parts: Vec<SyntaxToken> = n.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
                    if parts.len() == 2 {
                        let colon = n.children_with_tokens().any(|e| e.kind() == COLON);
                        out.push((parts[0].clone(), parts[1].clone(), colon, None));
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// `a.b.c` written as names and dots only: the path, spaces left out.
    fn name_path(&self, e: &SyntaxNode) -> Option<String> {
        let path: String = self.inf.text[e.text_range()].split_whitespace().collect();
        let ok = matches!(e.kind(), NAME_EXPR | INDEX_EXPR)
            && path.split('.').all(|p| p.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        ok.then_some(path)
    }

    /// The classes `---@class C` gives a path of names (`---@class C` above
    /// `Fw.P = {}`): the path, the class.
    fn path_classes(&self) -> HashMap<String, String> {
        let inf = &self.inf;
        let mut out = HashMap::default();
        for st in inf.root.descendants().filter(|s| s.kind() == ASSIGN_STAT) {
            let Some(target) = st.children().find(|c| c.kind() == VAR_LIST).and_then(|v| v.first_child()).filter(|t| t.kind() == INDEX_EXPR) else { continue };
            if let (Some(path), Some(c)) = (self.name_path(&target), class_tag(inf.text, &st)) {
                out.insert(path, c);
            }
        }
        out
    }

    /// The table constructor a class-defining statement assigns first.
    fn class_constructor(st: &SyntaxNode) -> Option<SyntaxNode> {
        st.children().find(|c| c.kind() == EXPR_LIST)?.first_child().filter(|v| v.kind() == TABLE_EXPR)
    }

    /// inject-field: a field written on a value of a `---@class` of this file
    /// (or a `---@type { a: T }` local) that the type does not declare and no
    /// code of the file defines on the class's own variable; with `(exact)`
    /// also writes on that variable and its constructor's fields. (The
    /// field's range, the class chain, the message, whether it is an excess
    /// constructor field of `cfx.strict` or a write on an `(exact)` class or
    /// `interface`.) The caller checks no other file declares the chain; for
    /// those two kinds, that the files declaring it can be read, as for
    /// undefined-field.
    /// A new flow budget for the next check (see `Infer::fresh_flow`).
    pub(crate) fn fresh_flow(&self) {
        self.inf.fresh_flow();
    }

    /// A check at `at` is done: if its budget ran out, the place is noted.
    pub(crate) fn check_done(&self, at: TextRange) {
        if self.inf.exhausted.get() {
            self.inf.gave_up(at);
        }
    }

    /// The first place a check was skipped because its flow budget ran out.
    pub(crate) fn skipped_at(&self) -> Option<TextRange> {
        self.inf.skipped_at.get()
    }

    pub(crate) fn inject_fields(&self) -> Vec<(TextRange, Vec<String>, String, bool)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        // A shape a doc gives: this file's (`---@type {`, `---@return {`, an
        // inline type), or another file's function's return (G9).
        let shape_doc = inf.text.contains("---@") && inf.text.contains('{');
        let tables = shape_doc
            || *inf.inline_types.get_or_init(|| crate::tlua::has_types(&inf.root))
            || inf.ext_calls.values().flatten().any(|f| f.rets.iter().any(|r| crate::luacats::view(&r.ty).contains('{')));
        // Excess constructor fields, and writes on an `(exact)` class or
        // `interface`: another file's classes too.
        if inf.classes.is_empty() && !tables && inf.ext_classes.is_empty() {
            return out;
        }
        let globals = self.global_classes();
        let writes = self.field_writes();
        let paths = self.path_classes();
        // `a.b.f = v`: the class `a.b`'s own variable is of, if any.
        let own_class = |o: &SyntaxToken, object: &Option<SyntaxNode>| match object {
            Some(e) if e.kind() == INDEX_EXPR => self.name_path(e).and_then(|p| paths.get(&p).cloned()),
            _ => self.token_class(o, &globals),
        };
        // Names defined on each class's own variable.
        let mut defined: HashMap<String, crate::fx::HashSet<String>> = HashMap::default();
        for (o, f, _, object) in &writes {
            if let Some(c) = own_class(o, object) {
                defined.entry(c).or_default().insert(f.text().to_string());
            }
        }
        let mut exact_tables = Vec::new();
        let mut own_tables = Vec::new();
        for st in inf.root.descendants().filter(|s| matches!(s.kind(), LOCAL_STAT | ASSIGN_STAT)) {
            let Some(c) = class_tag(inf.text, &st) else { continue };
            let Some(table) = Self::class_constructor(&st) else { continue };
            own_tables.push(table.clone());
            let names: Vec<SyntaxToken> = table
                .children()
                .filter(|f| f.kind() == FIELD_NAMED)
                .filter_map(|f| f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME))
                .collect();
            if inf.classes.get(&c).is_some_and(|d| d.exact) {
                exact_tables.push((c.clone(), names.clone()));
            }
            defined.entry(c).or_default().extend(names.iter().map(|t| t.text().to_string()));
        }
        let message = |class: &str, field: &str, fix: String| format!("Fields cannot be injected into the reference of `{class}` for `{field}`. {fix}").trim_end().to_string();
        for (c, names) in exact_tables {
            let Some((chain, fields)) = self.class_chain(&c) else { continue };
            for t in names.iter().filter(|t| !fields.contains(t.text())) {
                out.push((t.text_range(), chain.clone(), message(&c, t.text(), String::new()), false));
            }
        }
        // `cfx.strict`: a constructor given where classes are expected
        // (`---@type C`, a parameter, a field), not a class's own table: a
        // named field none of them has (TypeScript's excess property check).
        let mut table_item = None;
        if inf.ts_strict.get() {
            for table in inf.root.descendants().filter(|n| n.kind() == TABLE_EXPR && !own_tables.contains(n)) {
                if !inf.next_item(&mut out, &mut table_item, table.text_range()) {
                    return out;
                }
                let classes: Vec<String> = match inf.expected_type(&table).map(non_nil) {
                    Some(T::Name(c)) => vec![c],
                    Some(T::Union(ps)) => {
                        let Some(cs) = ps.into_iter().filter(|p| !is(p, "nil")).map(|p| if let T::Name(c) = p { Some(c) } else { None }).collect::<Option<Vec<String>>>() else { continue };
                        cs
                    }
                    _ => continue,
                };
                let Some(chains) = classes.iter().map(|c| self.class_chain(c)).collect::<Option<Vec<ClassChain>>>() else { continue };
                let known = |f: &str| chains.iter().any(|(chain, fields)| fields.contains(f) || chain.iter().any(|c| defined.get(c).is_some_and(|d| d.contains(f))));
                let all: Vec<String> = chains.iter().flat_map(|(chain, _)| chain.iter().cloned()).collect();
                let view = classes.join("|");
                let named: Vec<SyntaxToken> = table
                    .children()
                    .filter(|f| f.kind() == FIELD_NAMED)
                    .filter_map(|f| f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME))
                    .collect();
                // A constructor sharing no field with the classes: a doc that
                // does not describe it (ox_target's `OxTargetOption` declares
                // only `resource`).
                if !named.iter().any(|t| known(t.text())) && classes.iter().all(|c| !inf.classes.contains_key(c)) {
                    continue;
                }
                for t in named {
                    if !known(t.text()) {
                        out.push((t.text_range(), all.clone(), message(&view, t.text(), String::new()), true));
                    }
                }
            }
        }
        let mut item = None;
        inf.end_items(&mut out, table_item);
        for (o, f, method, object) in &writes {
            if !inf.next_item(&mut out, &mut item, f.text_range()) {
                return out;
            }
            let own = own_class(o, object);
            let nested = object.as_ref().is_some_and(|e| e.kind() == INDEX_EXPR);
            if let Some(c) = &own {
                let self_node = inf.ref_at(o.text_range()).is_some_and(|r| matches!(r.target, Target::Decl(d) if inf.names.decls[d].kind == DeclKind::SelfParam));
                if !inf.classes.get(c).is_some_and(|d| d.exact) || (*method && !self_node) {
                    continue;
                }
            }
            // The object's type where it is written (LuaLS's view there: `x = x or {}`
            // makes it `C|table`, which takes any field).
            let target = inf.ref_at(o.text_range()).map(|r| r.target);
            // A global no class or shape types (its cached type) has nothing to
            // check: its writes skip the read at the write.
            if target == Some(Target::Global)
                && !nested
                && !members_of(&inf.expand_aliases(&non_nil(inf.global_type(o.text())), 0)).iter().any(|m| matches!(m, T::Table(_)) || matches!(m, T::Name(n) if self.class_chain(n).is_some()))
            {
                continue;
            }
            let t = match (object, target) {
                (Some(e), Some(Target::Decl(_) | Target::Global)) => inf.expr_type(e),
                (None, Some(Target::Decl(d))) => inf.decl_type(d),
                // `function G.f()` on a global `---@type C` (or a cast) gives.
                (None, Some(Target::Global)) => match o.parent() {
                    Some(n) => inf.global_read(&n, o.text()),
                    None => inf.global_type(o.text()),
                },
                _ => continue,
            };
            // `---@type Al` with `---@alias Al State`: the class.
            let t = match inf.expand_aliases(&non_nil(t), 0) {
                T::Union(parts) => {
                    let parts: Vec<T> = parts.into_iter().filter(|p| !is(p, "nil") && !matches!(p, T::Bool(false)) && !is(p, "false")).collect();
                    if parts.len() != 1 {
                        if own.is_none() && !nested
                            && let Some((chain, msg)) = self.union_injected(&parts, f.text(), &defined)
                        {
                            let var = object.as_ref().and_then(|e| self.name_path(e)).unwrap_or_else(|| o.text().to_string());
                            out.push((f.text_range(), chain, message(&msg, f.text(), format!("To do so, use `---@class` for `{var}`.")), false));
                        }
                        continue;
                    }
                    parts.into_iter().next().unwrap_or_else(unknown)
                }
                t => t,
            };
            match t {
                T::Name(class) => {
                    let Some((chain, fields)) = self.class_chain(&class) else { continue };
                    if fields.contains(f.text()) {
                        continue;
                    }
                    // A reference: what the class's own variable defines counts too.
                    if own.is_none() && chain.iter().any(|c| defined.get(c).is_some_and(|d| d.contains(f.text()))) {
                        continue;
                    }
                    // An `interface` (or `(exact)` class) is a closed shape, of
                    // whatever file: checked against its declaration
                    // wherever that is, and in `.tlua` told so.
                    let exact = chain.iter().any(|c| inf.declared_class(c).is_some_and(|d| d.exact));
                    let msg = if exact && inf.tlua.get() {
                        format!("`{class}` has no field `{}`: declare it in `{class}`.", f.text())
                    } else if own.is_none() {
                        let var = object.as_ref().and_then(|e| self.name_path(e)).unwrap_or_else(|| o.text().to_string());
                        message(&class, f.text(), format!("To do so, use `---@class` for `{var}`."))
                    } else {
                        message(&class, f.text(), String::new())
                    };
                    out.push((f.text_range(), chain, msg, exact));
                }
                T::Table(shape) if own.is_none() && !nested => {
                    // A shape is a doc's (`---@type`, a `---@return` read through
                    // `pcall` and `ipairs`, G9): a constructor is a `table`, which
                    // takes any field.
                    let Some(Target::Decl(_)) = inf.ref_at(o.text_range()).map(|r| r.target) else { continue };
                    if shape.iter().any(|s| !matches!(s.key, Key::Name(_))) || shape.iter().any(|s| matches!(&s.key, Key::Name(n) if n == f.text())) {
                        continue;
                    }
                    let view = crate::luacats::view(&T::Table(shape));
                    out.push((f.text_range(), Vec::new(), message(&view, f.text(), "To allow injection, add `[any]: any` to the definition.".to_string()), false));
                }
                _ => {}
            }
        }
        inf.end_items(&mut out, item);
        out
    }

    /// A field written on a value of a union of classes (`A1|L1`, `A1|string`)
    /// that no member has, as LuaLS's inject-field: none if a member is
    /// `table`, `any`, `unknown` or a shape, or a member is no class or
    /// primitive. (Every member's chain, the union's view.)
    fn union_injected(&self, parts: &[T], field: &str, defined: &HashMap<String, crate::fx::HashSet<String>>) -> Option<(Vec<String>, String)> {
        let mut chains = Vec::new();
        for p in parts {
            match p {
                T::Name(n) if matches!(n.as_str(), "string" | "number" | "integer" | "boolean" | "function" | "true") => {
                    // `s.len = v` on a string: a string library name.
                    if n == "string" && !crate::library::library().get(&format!("string.{field}")).is_empty() {
                        return None;
                    }
                }
                T::Name(n) => {
                    let (chain, fields) = self.class_chain(n)?;
                    if fields.contains(field) || chain.iter().any(|c| defined.get(c).is_some_and(|d| d.contains(field))) {
                        return None;
                    }
                    chains.extend(chain);
                }
                T::Str(..) | T::Int(_) | T::Bool(_) => {}
                _ => return None,
            }
        }
        (!chains.is_empty()).then(|| (chains, crate::luacats::view(&T::Union(parts.to_vec()))))
    }

    /// invisible: a `---@field private` / `protected` field of a class of
    /// this file read or written outside that class (its own variable, `self`
    /// or a function stored on it), or for `protected` outside its
    /// subclasses: (the field's range, the class declaring it, the message).
    /// `private` / `protected`: `doc.privateName` / `doc.protectedName` globs
    /// for the fields without a visibility of their own, `---@field`s or
    /// fields of the class's own table (its constructor, `C.f = v`,
    /// `function C:f()`, `self.f = v` in its methods).
    /// `lua`: the names are Lua patterns found anywhere in the field name
    /// (`Lua.doc.regengine` `lua`), else whole-name globs.
    pub(crate) fn invisible_fields(&self, private: &[String], protected: &[String], lua: bool) -> Vec<(TextRange, String, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        let named = !private.is_empty() || !protected.is_empty();
        if !named
            && !inf.classes.values().chain(inf.ext_classes.values()).any(|c| c.fields.iter().any(|f| matches!(f.visibility, Some(crate::luacats::Visibility::Private | crate::luacats::Visibility::Protected))))
        {
            return out;
        }
        let globals = self.global_classes();
        let table_fields = self.class_table_fields(&globals);
        // A field the class's own table is given (constructor, `C.f = v`,
        // `self.f = v` in its methods, here or in another file).
        let own_table = |c: &str, f: &str| table_fields.get(c).is_some_and(|s| s.contains(f)) || self.ext_table_fields.contains(&(c.to_string(), f.to_string()));
        let mut item = None;
        for n in inf.root.descendants() {
            let (object, field) = match n.kind() {
                INDEX_EXPR => match (n.first_child(), crate::lint::field_name(&n)) {
                    (Some(o), Some(f)) => (o, f),
                    _ => continue,
                },
                METHOD_CALL_EXPR => match (n.first_child(), crate::api::method_name(&n)) {
                    (Some(o), Some(f)) => (o, f),
                    _ => continue,
                },
                _ => continue,
            };
            if !inf.next_item(&mut out, &mut item, n.text_range()) {
                return out;
            }
            let T::Name(class) = non_nil(inf.expr_type(&object)) else { continue };
            let Some((owner, vis)) = self.field_owner(&class, field.text(), &own_table) else { continue };
            use crate::luacats::Visibility as V;
            // `doc.privateName` before `doc.protectedName`, as LuaLS reads them.
            let by_name = |names: &[String]| names.iter().any(|g| if lua { crate::luapat::find(field.text(), g) } else { crate::manifest::glob_exact(g, field.text()) });
            let vis = vis.or_else(|| {
                if by_name(private) {
                    Some(V::Private)
                } else if by_name(protected) {
                    Some(V::Protected)
                } else {
                    None
                }
            });
            let Some(vis) = vis else { continue };
            if !matches!(vis, V::Private | V::Protected) {
                continue;
            }
            // Whose code this is: the object's own class, else the class of the
            // variable the enclosing function is stored on.
            let mine = match object.kind() {
                NAME_EXPR => object.first_token().and_then(|t| self.code_class(&t, &globals)),
                // `lib.ped.__name` with `---@class Ped` on `lib.ped = ...`.
                INDEX_EXPR => self.name_path(&object).and_then(|p| self.inf.path_class(&p)),
                _ => None,
            }
            .or_else(|| self.env_class(&n, &globals));
            let visible = match &mine {
                None => false,
                Some(m) if *m == owner => true,
                Some(m) => vis == V::Protected && self.class_chain(m).is_some_and(|(chain, _)| chain.contains(&owner)),
            };
            if !visible {
                let message = match vis {
                    V::Private => format!("Field `{}` is private, it can only be accessed in class `{owner}`.", field.text()),
                    _ => format!("Field `{}` is protected, it can only be accessed in class `{owner}` and its subclasses.", field.text()),
                };
                out.push((field.text_range(), owner, message));
            }
        }
        inf.end_items(&mut out, item);
        out
    }

    /// Every `obj.x` / `obj:x()` of the file whose object is of a class:
    /// (the field's range, the class, the field).
    pub(crate) fn class_field_uses(&self) -> Vec<(TextRange, String, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        let mut item = None;
        for n in inf.root.descendants() {
            let (object, field) = match n.kind() {
                INDEX_EXPR => match (n.first_child(), crate::lint::field_name(&n)) {
                    (Some(o), Some(f)) => (o, f),
                    _ => continue,
                },
                METHOD_CALL_EXPR => match (n.first_child(), crate::api::method_name(&n)) {
                    (Some(o), Some(f)) => (o, f),
                    _ => continue,
                },
                _ => continue,
            };
            if !inf.next_item(&mut out, &mut item, n.text_range()) {
                break;
            }
            if let T::Name(class) = non_nil(inf.expr_type(&object)) {
                out.push((field.text_range(), class, field.text().to_string()));
            }
        }
        inf.end_items(&mut out, item);
        out
    }

    /// unnecessary-assert (LuaLS's `script/core/diagnostics/unnecessary-assert.lua`):
    /// the callee of each `assert(x, ...)` whose first argument is always truthy.
    /// Narrower than LuaLS's: only a value the code itself fixes (a literal, a
    /// table or function expression, a library or native function such as
    /// `assert(string.lower)`). A local, field, index or call whose type says
    /// truthy is left alone: it is what LuaLS leaves the check unregistered over
    /// (`assert(arg[1])`), and on the test servers those asserts guard lookups
    /// (`CLASSES[invType]`), `---@param` values checked at run time and locals
    /// assigned in a loop. A library function comes with its name, for the
    /// caller's game, version and side checks.
    pub(crate) fn unnecessary_asserts(&self) -> Vec<(TextRange, Option<String>)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        let mut item = None;
        for call in inf.root.descendants().filter(|c| c.kind() == CALL_EXPR) {
            let Some(callee) = call.first_child() else { continue };
            if inf.builtin(&callee) != "assert" {
                continue;
            }
            let Some(arg) = call.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.first_child()) else { continue };
            if !inf.next_item(&mut out, &mut item, call.text_range()) {
                break;
            }
            match arg.kind() {
                LITERAL_EXPR if literal_type(&arg).is_some_and(|t| always_truthy(&t)) => out.push((callee.text_range(), None)),
                TABLE_EXPR | FUNCTION_EXPR => out.push((callee.text_range(), None)),
                NAME_EXPR | INDEX_EXPR => {
                    if let Some(path) = self.library_function(&arg) {
                        out.push((callee.text_range(), Some(path)));
                    }
                }
                _ => {}
            }
        }
        inf.end_items(&mut out, item);
        out
    }

    /// A function of Lua's own library (`math.floor`, `string.format`,
    /// `table.insert`, `ipairs`, `tonumber`), not a native or a framework's.
    fn lua_library_function(&self, e: &SyntaxNode) -> bool {
        self.library_function(e).is_some_and(|p| crate::library::library().get(&p).iter().any(|i| i.function && i.origin == crate::library::Origin::Lua))
    }

    /// `string.lower`, `GetHashKey`: a global (not shadowed by a local) or a field
    /// path on one that the library defines as a function.
    fn library_function(&self, e: &SyntaxNode) -> Option<String> {
        let inf = &self.inf;
        let mut root = e.clone();
        while root.kind() == INDEX_EXPR {
            // Only `a.b` paths: `a[k]` is a lookup.
            if !root.children_with_tokens().any(|c| c.kind() == DOT) {
                return None;
            }
            root = root.first_child()?;
        }
        if root.kind() != NAME_EXPR
            || !root.first_token().and_then(|t| inf.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Global)
        {
            return None;
        }
        let path: String = inf.text[e.text_range()].split_whitespace().collect();
        crate::library::library().get(&path).iter().any(|i| i.function).then_some(path)
    }

    /// await-in-sync and not-yieldable, over `---@async` functions of the file
    /// and the library's (`coroutine.yield`): (range, code, message).
    pub(crate) fn async_calls(&self) -> Vec<(TextRange, &'static str, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        if !inf.text.contains("async") && !inf.text.contains("coroutine.yield") {
            return out;
        }
        for call in inf.root.descendants().filter(|c| c.kind() == CALL_EXPR) {
            let Some(callee) = call.first_child() else { continue };
            let args: Vec<SyntaxNode> = call.children().find(|c| c.kind() == ARG_LIST).map(|a| a.children().collect()).unwrap_or_default();
            let body = self.callee_body(&callee);
            // The main chunk counts as async.
            let sync = call.ancestors().find(|a| a.kind() == FUNC_BODY).and_then(|b| b.parent()).is_some_and(|h| !self.function_async(&h));
            let linked = |i: usize| body.as_ref().is_some_and(|b| self.param_called(b, i));
            if sync && (self.value_async(&callee) || args.iter().enumerate().any(|(i, a)| self.value_async(a) && linked(i))) {
                out.push((callee.text_range(), "await-in-sync", "Async function can only be called in async function.".to_string()));
            }
            for (i, a) in args.iter().enumerate() {
                if self.value_async(a) && !linked(i) && !self.yieldable(&callee, body.as_ref(), i) {
                    out.push((
                        a.text_range(),
                        "not-yieldable",
                        format!(
                            "The {}th parameter of this function was not marked as yieldable, but an async function was passed in. (Use `---@param name async fun()` to mark as yieldable)",
                            i + 1
                        ),
                    ));
                }
            }
        }
        out
    }

    /// The function body a callee names: a local function, a `local f =
    /// function`, `function f()` / `function M.f()` of the file.
    fn callee_body(&self, callee: &SyntaxNode) -> Option<SyntaxNode> {
        let inf = &self.inf;
        inf.function_body(callee).or_else(|| {
            if callee.kind() != INDEX_EXPR {
                return None;
            }
            let key: String = inf.text[callee.text_range()].split_whitespace().collect();
            inf.file_functions().get(&key).cloned()
        })
    }

    /// `---@async` on a function: above its statement, or on its header's line
    /// (`function () ---@async`).
    fn function_async(&self, holder: &SyntaxNode) -> bool {
        let inf = &self.inf;
        let stat = match holder.kind() {
            FUNCTION_STAT | LOCAL_FUNCTION_STAT => Some(holder.clone()),
            FUNCTION_EXPR => holder.ancestors().find(|a| matches!(a.kind(), LOCAL_STAT | ASSIGN_STAT)).filter(|s| {
                s.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()).is_some_and(|f| f == *holder)
            }),
            _ => None,
        };
        if stat.is_some_and(|s| stat_tags(inf.text, &s).iter().any(|t| matches!(t, Tag::Async))) {
            return true;
        }
        let Some(body) = holder.children().find(|c| c.kind() == FUNC_BODY) else { return false };
        let Some(close) = body.children().find(|c| c.kind() == PARAM_LIST).map(|p| p.text_range().end()) else { return false };
        let rest = &inf.text[usize::from(close)..];
        rest[..rest.find('\n').unwrap_or(rest.len())].contains("---@async")
    }

    /// A value that is an async function: a function expression, a name of
    /// one, a local or parameter typed `async fun()`, a library function.
    fn value_async(&self, e: &SyntaxNode) -> bool {
        let inf = &self.inf;
        match e.kind() {
            FUNCTION_EXPR => self.function_async(e),
            PAREN_EXPR | NON_NULL_EXPR | SATISFIES_EXPR => e.first_child().is_some_and(|c| self.value_async(&c)),
            NAME_EXPR | INDEX_EXPR => {
                if let Some(h) = self.callee_body(e).and_then(|b| b.parent()) {
                    return self.function_async(&h);
                }
                if e.kind() == NAME_EXPR
                    && let Some(Target::Decl(d)) = e.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target)
                {
                    return matches!(non_nil(inf.decl_type(d)), T::Fun(f) if f.is_async);
                }
                let path: String = inf.text[e.text_range()].split_whitespace().collect();
                let lib = crate::library::library();
                lib.get(&path).iter().any(|item| lib.doc(item).contains("@async"))
            }
            _ => false,
        }
    }

    /// Whether the `i`th parameter of a function is called in it (or handed
    /// to `pcall` / `xpcall`).
    fn param_called(&self, body: &SyntaxNode, i: usize) -> bool {
        let inf = &self.inf;
        let Some(param) = body.children().find(|c| c.kind() == PARAM_LIST).and_then(|l| l.children().filter(|p| p.kind() == PARAM).nth(i)) else { return false };
        let Some(tok) = param.first_token().filter(|t| t.kind() == NAME) else { return false };
        let Some(d) = inf.decl_at(tok.text_range()) else { return false };
        inf.names.refs.iter().filter(|r| r.target == Target::Decl(d)).any(|r| {
            let Some(e) = crate::util::token_at(&inf.root, r.range.start()).and_then(|t| t.parent()).filter(|e| e.kind() == NAME_EXPR) else { return false };
            if e.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() != Some(body) {
                return false;
            }
            let Some(p) = e.parent() else { return false };
            match p.kind() {
                CALL_EXPR => p.first_child().as_ref() == Some(&e),
                ARG_LIST => {
                    p.first_child().as_ref() == Some(&e)
                        && p.parent().and_then(|c| c.first_child()).is_some_and(|f| matches!(inf.builtin(&f).as_ref(), "pcall" | "xpcall"))
                }
                _ => false,
            }
        })
    }

    /// Whether the `i`th parameter of the called function takes an async
    /// function: typed `any` or `async fun()`, untyped, or `...`; a callee
    /// with no known definition takes anything.
    fn yieldable(&self, callee: &SyntaxNode, body: Option<&SyntaxNode>, i: usize) -> bool {
        let inf = &self.inf;
        if let Some(body) = body {
            let params: Vec<SyntaxNode> = body.children().find(|c| c.kind() == PARAM_LIST).map(|l| l.children().filter(|p| p.kind() == PARAM).collect()).unwrap_or_default();
            let Some(param) = params.get(i).or_else(|| params.last().filter(|p| p.first_token().is_some_and(|t| t.kind() == DOT3))) else { return true };
            let Some(tok) = param.first_token() else { return true };
            if tok.kind() == DOT3 {
                return true;
            }
            return match inf.param_type(&tok) {
                T::Fun(f) => f.is_async,
                t => is(&t, "any") || is(&t, "unknown"),
            };
        }
        let path: String = inf.text[callee.text_range()].split_whitespace().collect();
        let lib = crate::library::library();
        let Some(item) = lib.get(&path).first() else { return true };
        match lib.params(item).get(i) {
            None => true,
            Some((name, ty)) => name == "..." || ty.as_deref().is_none_or(|t| t == "any" || t.starts_with("async")),
        }
    }

    /// The class of the chain from `class` that declares `field`, with the
    /// field's visibility: a `---@field`, or a field its own table is given
    /// (`own_table`), which hides a parent's `---@field` as LuaLS's
    /// definitions do.
    fn field_owner(&self, class: &str, field: &str, own_table: &dyn Fn(&str, &str) -> bool) -> Option<(String, Option<crate::luacats::Visibility>)> {
        let mut stack = vec![class.to_string()];
        let mut seen = crate::fx::HashSet::default();
        while let Some(c) = stack.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            let def = self.inf.declared_class(&c)?;
            if let Some(f) = def.fields.iter().find(|f| f.name == field) {
                return Some((c, f.visibility));
            }
            if own_table(&c, field) {
                return Some((c, None));
            }
            stack.extend(def.parents.iter().cloned());
        }
        None
    }

    /// The class whose variable stores the function around `n`
    /// (`function C:m()`, `function C.m()`, `C.m = function()`).
    fn env_class(&self, n: &SyntaxNode, globals: &HashMap<String, String>) -> Option<String> {
        let body = n.ancestors().find(|a| a.kind() == FUNC_BODY)?;
        let holder = body.parent()?;
        match holder.kind() {
            FUNCTION_STAT => {
                let fname = holder.children().find(|c| c.kind() == FUNC_NAME)?;
                let parts: Vec<SyntaxToken> = fname.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
                if parts.len() > 2 {
                    // `function lib.array:from()` with `---@class Array` on `lib.array = ...`.
                    let prefix: Vec<&str> = parts[..parts.len() - 1].iter().map(|t| t.text()).collect();
                    return self.inf.path_class(&prefix.join("."));
                }
                (parts.len() == 2).then(|| self.code_class(&parts[0], globals)).flatten()
            }
            FUNCTION_EXPR => {
                let list = holder.parent().filter(|p| p.kind() == EXPR_LIST)?;
                let stat = list.parent().filter(|p| p.kind() == ASSIGN_STAT)?;
                let i = list.children().position(|c| c == holder)?;
                let target = stat.children().find(|c| c.kind() == VAR_LIST)?.children().nth(i)?;
                let object = target.first_child().filter(|o| target.kind() == INDEX_EXPR && o.kind() == NAME_EXPR)?;
                self.code_class(&object.first_token()?, globals)
            }
            _ => None,
        }
    }

    /// The class whose own code a name stands for, for `private` and
    /// `protected`: the class its variable holds (`token_class`), or, in
    /// `.tlua`, the one a table constructor is cast to (`local T = { ... } as
    /// T`, the class table an interface's methods are written on, as on a
    /// table under `---@class T`), or a global another file of the resource
    /// makes one, or a local importing one. `self` in a method takes its object's.
    fn code_class(&self, tok: &SyntaxToken, globals: &HashMap<String, String>) -> Option<String> {
        if let Some(c) = self.token_class(tok, globals) {
            return Some(c);
        }
        let inf = &self.inf;
        let tables = self.cast_tables.get_or_init(|| self.cast_tables_inner());
        match inf.ref_at(tok.text_range())?.target {
            Target::Decl(d) if inf.names.decls[d].kind == DeclKind::SelfParam => {
                let colon = crate::util::token_at(&inf.root, inf.names.decls[d].range.start())?;
                let fname = colon.parent().filter(|p| p.kind() == FUNC_NAME)?;
                let parts: Vec<SyntaxToken> = fname.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
                let [object, _] = parts.as_slice() else { return None };
                self.code_class(object, globals)
            }
            Target::Decl(d) => tables.locals.get(&d).or_else(|| self.ext_class_locals.get(&d)).cloned(),
            Target::Global => tables.globals.get(tok.text()).or_else(|| self.ext_class_tables.get(tok.text())).cloned(),
        }
    }

    fn cast_tables_inner(&self) -> CastTables {
        let inf = &self.inf;
        let mut out = CastTables::default();
        for st in inf.root.descendants().filter(|s| matches!(s.kind(), LOCAL_STAT | ASSIGN_STAT)) {
            // The first target, which takes the first value.
            let Some(target) = (match st.kind() {
                LOCAL_STAT => st.children().find(|c| c.kind() == LOCAL_NAME),
                _ => st.children().find(|c| c.kind() == VAR_LIST).and_then(|v| v.first_child()).filter(|t| t.kind() == NAME_EXPR),
            }) else {
                continue;
            };
            let Some(tok) = target.first_token() else { continue };
            let Some(value) = st.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()).filter(|v| v.kind() == CAST_EXPR) else { continue };
            if value.first_child().is_none_or(|e| !crate::api::class_table_value(&e)) {
                continue;
            }
            let Some(T::Name(c)) = value.children().find(|c| c.kind() == AS_TYPE).and_then(|a| a.first_child()).and_then(|t| crate::tlua::doc_type(&t)) else { continue };
            if inf.declared_class(&c).is_none() {
                continue;
            }
            let target = if st.kind() == LOCAL_STAT { inf.decl_at(tok.text_range()).map(Target::Decl) } else { inf.ref_at(tok.text_range()).map(|r| r.target) };
            match target {
                // A `local`, not a parameter or loop variable given a table.
                Some(Target::Decl(d)) if inf.names.decls[d].kind == DeclKind::Local => {
                    out.locals.entry(d).or_insert(c);
                }
                Some(Target::Global) => {
                    out.globals.entry(tok.text().to_string()).or_insert(c);
                }
                _ => {}
            }
        }
        out
    }

    /// A class of this file with its parents (all of this file) and their
    /// `---@field` names; None when the chain leaves the file, extends a basic
    /// type or has `[K]` index fields.
    fn class_chain(&self, class: &str) -> Option<ClassChain> {
        let inf = &self.inf;
        let mut names = Vec::new();
        let mut fields = crate::fx::HashSet::default();
        let mut stack = vec![class.to_string()];
        while let Some(c) = stack.pop() {
            if names.contains(&c) {
                continue;
            }
            if names.len() > 16 || BASIC.contains(&c.as_str()) {
                return None;
            }
            let def = inf.declared_class(&c)?;
            if !def.indexes.is_empty() {
                return None;
            }
            fields.extend(def.fields.iter().map(|f| f.name.clone()));
            stack.extend(def.parents.iter().cloned());
            names.push(c);
        }
        Some((names, fields))
    }

    fn text_of(&self, r: TextRange) -> &'a str {
        &self.inf.text[r]
    }

    /// A local used as an object (`x.f`, `x:m()`, `x()`) or written key
    /// (`t[x] = v`) that may still be nil there, after the checks around it.
    /// Only a local whose doc comment says it may be nil: `---@type T?` (or
    /// `T|nil`), `---@param x? T`.
    /// `.tlua` strict profile (`implicit-any`): a parameter nothing types,
    /// neither its own annotation, a doc tag, an override nor the `fun(...)`
    /// its function is passed as; `_` and `...` too, as in TypeScript (7006,
    /// 7019). Lua 5.5's `...args` is a table.
    pub(crate) fn implicit_any(&self, param: &SyntaxNode) -> bool {
        let Some(tok) = param.first_token().filter(|t| t.kind() == NAME || t.kind() == DOT3) else { return false };
        if tok.kind() == DOT3 && param.children_with_tokens().any(|e| e.kind() == NAME) {
            return false;
        }
        self.inf.given_param_type(&tok).is_none()
    }

    /// `.tlua` strict profile (`missing-return-type`): a function that
    /// returns a value and whose returns nothing declares: no `): T`, no
    /// `---@return`, no `---@type fun(...)` or `---@overload` on it, and no
    /// `fun(...)` type where it is passed or put.
    pub(crate) fn missing_return_type(&self, body: &SyntaxNode) -> bool {
        let inf = &self.inf;
        if body.children().any(|c| c.kind() == TYPE_ANNOT) {
            return false;
        }
        // `return f()` of a function that returns nothing (or only nil) is an
        // early exit.
        let returns_value = body
            .descendants()
            .filter(|r| r.kind() == RETURN_STAT && r.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() == Some(body))
            .any(|r| {
                let values: Vec<SyntaxNode> = r.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                match values.as_slice() {
                    [] => false,
                    [v] if matches!(v.kind(), CALL_EXPR | METHOD_CALL_EXPR) => !inf.call_returns(v).iter().all(|t| is(t, "nil")),
                    _ => true,
                }
            });
        if !returns_value {
            return false;
        }
        if crate::docbind::function_tags(&inf.root, inf.text, body).iter().any(|t| matches!(t, Tag::Return { .. })) {
            return false;
        }
        if inf.doc_stat_of(body).is_some_and(|s| stat_tags(inf.text, &s).iter().any(|t| matches!(t, Tag::Return { .. } | Tag::Overload(..) | Tag::Type { .. }))) {
            return false;
        }
        let Some(holder) = body.parent() else { return false };
        match holder.kind() {
            FUNCTION_EXPR | LOCAL_FUNCTION_STAT => inf.context_funs(&holder).is_empty(),
            FUNCTION_STAT => !inf.inherited_return(&holder, body),
            _ => true,
        }
    }

    /// The `.tlua` return list (`number, string?`) of what a function's
    /// `return`s give, literals widened, `integer` inside `number`, nil
    /// written `?`; None when one of them is unknown, `any` or a bare
    /// `table` (a constructor's fields would be lost: an interface types
    /// it), or does not read back as an inline type.
    pub(crate) fn inferred_return_text(&self, body: &SyntaxNode) -> Option<String> {
        let rets = self.inf.body_returns(body);
        if rets.is_empty() || self.inf.exhausted.get() {
            return None;
        }
        let own_returns = || body.descendants().filter(|r| r.kind() == RETURN_STAT && r.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() == Some(body));
        // `return ...` passes on any number of values: `): ...` by hand.
        if own_returns().any(|r| r.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.last_child()).is_some_and(|v| v.kind() == VARARG_EXPR)) {
            return None;
        }
        // The end of the body returns nothing: every value may be nil.
        let falls = body.children().find(|c| c.kind() == BLOCK).is_some_and(|b| !crate::util::end_unreachable(&b));
        let mut out = Vec::new();
        for t in &rets {
            let t = widen_deep(t);
            if has_unknown(&t) || mentions_any(&t) {
                return None;
            }
            let mut parts: Vec<T> = match t {
                T::Union(ps) => ps,
                T::Optional(i) => vec![*i, name("nil")],
                t => vec![t],
            };
            if parts.iter().any(|p| is(p, "table")) {
                return None;
            }
            let nil = falls || parts.iter().any(|p| is(p, "nil"));
            if parts.iter().any(|p| is(p, "number")) {
                parts.retain(|p| !is(p, "integer"));
            }
            parts.retain(|p| !is(p, "nil"));
            let text = match (parts.as_slice(), nil) {
                ([], _) => "nil".to_string(),
                ([one], true) => format!("{}?", crate::tlua_migrate::inline_type(&crate::luacats::view(one))?),
                (_, true) => format!("{}|nil", crate::tlua_migrate::inline_type(&crate::luacats::view(&T::Union(parts.clone())))?),
                (_, false) => crate::tlua_migrate::inline_type(&crate::luacats::view(&T::Union(parts.clone())))?,
            };
            out.push(text);
        }
        Some(out.join(", "))
    }

    /// The `.tlua` type text of what the expressions give together, by the
    /// rules of `inferred_return_text` (literals widened, `integer` inside
    /// `number`, nil as `?`); None when one is unknown, `any` or a bare
    /// `table`. For `table-shape`'s fix.
    /// A value that is a function (`t.f = other.f`): `table-shape` takes it
    /// as a module table's function, as it does `t.f = function() end`.
    pub(crate) fn function_value(&self, v: &SyntaxNode) -> bool {
        let t = non_nil(self.inf.expr_type(v));
        !self.inf.exhausted.get() && (matches!(t, T::Fun(_)) || is(&t, "function"))
    }

    /// See `Infer::appended_values`: `table-shape` leaves such a local alone.
    pub(crate) fn evolving_array(&self, d: usize) -> bool {
        self.inf.appended_values(d).is_some()
    }

    pub(crate) fn values_text(&self, values: &[SyntaxNode]) -> Option<String> {
        let mut parts: Vec<T> = Vec::new();
        for v in values {
            let t = widen_deep(&self.inf.expr_type(v));
            if self.inf.exhausted.get() || has_unknown(&t) || mentions_any(&t) {
                return None;
            }
            for p in match t {
                T::Union(ps) => ps,
                T::Optional(i) => vec![*i, name("nil")],
                t => vec![t],
            } {
                if !parts.contains(&p) {
                    parts.push(p);
                }
            }
        }
        if parts.is_empty() || parts.iter().any(|p| is(p, "table")) {
            return None;
        }
        let nil = parts.iter().any(|p| is(p, "nil"));
        if parts.iter().any(|p| is(p, "number")) {
            parts.retain(|p| !is(p, "integer"));
        }
        parts.retain(|p| !is(p, "nil"));
        match (parts.as_slice(), nil) {
            ([], _) => None,
            ([one], true) => Some(format!("{}?", crate::tlua_migrate::inline_type(&crate::luacats::view(one))?)),
            ([one], false) => crate::tlua_migrate::inline_type(&crate::luacats::view(one)),
            (_, true) => Some(format!("{}|nil", crate::tlua_migrate::inline_type(&crate::luacats::view(&T::Union(parts.clone())))?)),
            (_, false) => crate::tlua_migrate::inline_type(&crate::luacats::view(&T::Union(parts.clone()))),
        }
    }

    pub(crate) fn need_check_nil(&self, e: &SyntaxNode) -> bool {
        let inf = &self.inf;
        if e.kind() != NAME_EXPR || inf.exhausted.get() {
            return false;
        }
        let Some(parent) = e.parent() else { return false };
        // `x?.f`, `x?:m()`, `x?.()`: checked by the operator.
        let safe = parent.children_with_tokens().any(|c| c.kind() == QUESTION);
        let used = match parent.kind() {
            // `x.f = v` is not checked by LuaLS; `cfx.strict` checks it (TypeScript does).
            INDEX_EXPR if parent.first_child().as_ref() == Some(e) && parent.parent().is_some_and(|p| p.kind() == VAR_LIST) => !safe && inf.ts_strict.get(),
            INDEX_EXPR | METHOD_CALL_EXPR | CALL_EXPR if parent.first_child().as_ref() == Some(e) => !safe,
            INDEX_EXPR => parent.parent().is_some_and(|p| p.kind() == VAR_LIST),
            // `cfx.strict`: an operand nil makes fail (`n + 1`, `'x' .. s`, `n < 3`, `#t`).
            BINARY_EXPR | UNARY_EXPR => inf.ts_strict.get() && nil_fails_operand(&parent),
            _ => false,
        };
        if !used {
            return false;
        }
        let Some(Target::Decl(d)) = e.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target) else { return false };
        // An upvalue: the code between its writes and this function's calls is not followed.
        let decl = &inf.names.decls[d];
        let inner = e.ancestors().find(|a| a.kind() == FUNC_BODY).map(|b| b.text_range());
        if inner.is_some_and(|b| !b.contains_range(decl.range)) {
            return false;
        }
        let declared = match decl.kind {
            DeclKind::Local => inf.decl_stat(d).is_some_and(|st| stat_tags(inf.text, &st).iter().any(|t| matches!(t, Tag::Type { .. }))),
            DeclKind::Param => true,
            _ => false,
        };
        // `local f = io.open(p)`: a call whose `---@return` (or, with
        // `cfx.strict`, whose body) says it may give nil, and some value too (a
        // function that returns nothing is another matter).
        let from_call = !declared
            && decl.kind == DeclKind::Local
            && call_of(inf, d).is_some_and(|v| inf.strict_nil.get() || inf.documented_call(&v));
        // `cfx.noUncheckedIndexedAccess`: `local v = map[k]` (see `decl_type`).
        let from_index = !declared
            && decl.kind == DeclKind::Local
            && (first_value_of(inf, d).is_some_and(|v| inf.index_may_miss(&v))
                || inf.names.refs.iter().filter(|r| r.target == Target::Decl(d) && r.access == Access::Write).any(|r| {
                    crate::util::token_at(&inf.root, r.range.start()).and_then(|t| t.parent()).and_then(|n| inf.write_value(&n)).is_some_and(|v| inf.index_may_miss(&v))
                }));
        if !(declared || from_call || from_index) || !maybe_nil(&inf.decl_type(d)) {
            return false;
        }
        let t = inf.expr_type(e);
        if from_call && members_of(&inf.decl_type(d)).iter().all(|m| is(m, "nil")) {
            return false;
        }
        // `local v, err = f(); if not err then ... end`: a value tested by its
        // sibling, which the flow does not tie to it (left to `cfx.strict`).
        if from_call && !inf.strict_nil.get() && self.sibling_tested(d, e) && !inf.paired(d) {
            return false;
        }
        !inf.exhausted.get() && maybe_nil(&t) && !has_unknown(&t) && !mentions_any(&t)
    }

    /// `cfx.strict`: a call whose `---@return` (or library signature) may give
    /// nil, used straight away where nil fails (`find().x`, `f():m()`,
    /// `tonumber(s) + 1`).
    pub(crate) fn call_result_nil(&self, e: &SyntaxNode) -> bool {
        let inf = &self.inf;
        if !matches!(e.kind(), CALL_EXPR | METHOD_CALL_EXPR) || !inf.ts_strict.get() || inf.exhausted.get() {
            return false;
        }
        let Some(parent) = e.parent() else { return false };
        let safe = parent.children_with_tokens().any(|c| c.kind() == QUESTION);
        let used = match parent.kind() {
            INDEX_EXPR | METHOD_CALL_EXPR | CALL_EXPR if parent.first_child().as_ref() == Some(e) => !safe,
            BINARY_EXPR | UNARY_EXPR => nil_fails_operand(&parent),
            _ => false,
        };
        if !used || !inf.documented_call(e) {
            return false;
        }
        let t = inf.expr_type(e);
        !inf.exhausted.get() && maybe_nil(&t) && !has_unknown(&t) && !mentions_any(&t) && !members_of(&t).iter().all(|m| is(m, "nil"))
    }

    /// `cfx.noUncheckedIndexedAccess`: `map[k].x`, `map[k]:m()`, `map[k]()` on
    /// a map read (see `map_read`) whose same text no earlier condition of the
    /// function tests (`if map[k] then`, `map[k] and map[k].x`, `assert(map[k])`,
    /// `if not map[k] then return end`), with no write to it in between.
    pub(crate) fn unchecked_index_use(&self, e: &SyntaxNode) -> bool {
        let inf = &self.inf;
        if e.kind() != INDEX_EXPR || inf.exhausted.get() {
            return false;
        }
        let Some(parent) = e.parent() else { return false };
        let safe = parent.children_with_tokens().any(|c| c.kind() == QUESTION);
        if safe || !matches!(parent.kind(), INDEX_EXPR | METHOD_CALL_EXPR | CALL_EXPR) || parent.first_child().as_ref() != Some(e) {
            return false;
        }
        // Also as the target of a write (`map[k].x = v` creates nothing, but
        // a missing `map[k]` fails there too).
        inf.index_may_miss(e)
    }

    /// Whether another name of `d`'s `local a, b = f()` is read in a condition
    /// (`if`, `elseif`, `while`, `assert`, an `and` / `or` operand) between it
    /// and `at`. Only names the same call gives values to: in `local a, b =
    /// f(), g()` each has its own.
    fn sibling_tested(&self, d: usize, at: &SyntaxNode) -> bool {
        let inf = &self.inf;
        let Some(stat) = inf.decl_stat(d) else { return false };
        let own = inf.names.decls[d].range;
        let last = stat.children().find(|c| c.kind() == EXPR_LIST).map_or(0, |l| l.children().count()).saturating_sub(1);
        let names: Vec<TextRange> = stat.children().filter(|c| c.kind() == LOCAL_NAME).map(|c| c.text_range()).collect();
        if names.iter().position(|r| r.contains_range(own)).is_none_or(|i| i < last) {
            return false;
        }
        let siblings: Vec<TextRange> = names.iter().enumerate().filter(|&(i, r)| i >= last && !r.contains_range(own)).map(|(_, r)| *r).collect();
        if siblings.is_empty() {
            return false;
        }
        let ids: Vec<usize> = inf.names.decls.iter().enumerate().filter(|(_, x)| siblings.iter().any(|r| r.contains_range(x.range))).map(|(i, _)| i).collect();
        let (from, to) = (stat.text_range().end(), at.text_range().start());
        inf.names.refs.iter().filter(|r| r.range.start() >= from && r.range.end() <= to && matches!(r.target, Target::Decl(i) if ids.contains(&i))).any(|r| {
            let Some(tok) = crate::util::token_at(&inf.root, r.range.start()) else { return false };
            tok.parent_ancestors().take_while(|a| !matches!(a.kind(), BLOCK | FUNC_BODY)).any(|a| {
                let parent = a.parent();
                let cond = parent.as_ref().is_some_and(|p| matches!(p.kind(), IF_STAT | ELSEIF_CLAUSE | WHILE_STAT) && p.first_child().as_ref() == Some(&a));
                let assert = a.kind() == CALL_EXPR && a.first_child().is_some_and(|c| inf.builtin(&c) == "assert");
                // `hit ~= nil and normal.x`, `local rel = z and z - feet`.
                let joined = parent.as_ref().is_some_and(|p| {
                    p.kind() == BINARY_EXPR && p.children_with_tokens().filter_map(|x| x.into_token()).any(|t| matches!(t.kind(), AND_KW | OR_KW))
                });
                cond || assert || joined
            })
        })
    }

    /// A value that surely does not fit a declared type: (its type, the
    /// declared one).
    pub(crate) fn value_mismatch(&self, e: &SyntaxNode, want: &T) -> Option<(String, String)> {
        self.value_mismatch_in(e, want, false)
    }

    /// What a value a doc types may be, as `type()` names it (`string`,
    /// `number`, `boolean`, `table`, `function`; nil left out), with its type
    /// shown; None when a member is of another kind or not known.
    pub(crate) fn sent_kinds(&self, e: &SyntaxNode) -> Option<(Vec<&'static str>, String)> {
        let inf = &self.inf;
        if !self.doc_typed_value(e) {
            return None;
        }
        let t = non_nil(inf.expr_type(e));
        if inf.exhausted.get() || has_unknown(&t) || mentions_any(&t) {
            return None;
        }
        let mut kinds = Vec::new();
        for m in inf.open_aliases(members_of(&t)) {
            let k = match &m {
                T::Str(..) => "string",
                T::Int(_) => "number",
                T::Bool(_) => "boolean",
                T::Fun(_) => "function",
                T::Table(_) | T::Array(_) | T::Tuple(_) => "table",
                T::Generic(g, _) if g == "table" => "table",
                T::Name(n) => match n.as_str() {
                    "string" => "string",
                    "number" | "integer" => "number",
                    "boolean" => "boolean",
                    "function" => "function",
                    "table" => "table",
                    "nil" => continue,
                    _ => return None,
                },
                _ => return None,
            };
            if !kinds.contains(&k) {
                kinds.push(k);
            }
        }
        (!kinds.is_empty()).then(|| (kinds, crate::luacats::view(&t)))
    }

    /// type/bad-operand: an operand Lua raises an error on (`'x' .. ok` with
    /// `ok: boolean`, `#n` with `n: number`, `true + 1`, `n < '3'`). Only a
    /// value whose type is sure (a literal, a doc-typed local or field, a
    /// documented call; with `cfx.strict` any): by default every member but
    /// nil must fail, with `cfx.strict` one is enough, and a string in
    /// arithmetic counts too (Lua converts it at run time). (Range, message.)
    pub(crate) fn bad_operands(&self, e: &SyntaxNode) -> Vec<(TextRange, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        if inf.exhausted.get() {
            return out;
        }
        let Some(op) = e.children_with_tokens().filter_map(|x| x.into_token()).find(|t| !matches!(t.kind(), WHITESPACE | COMMENT)) else { return out };
        let operands: Vec<SyntaxNode> = e.children().collect();
        let unary = e.kind() == UNARY_EXPR;
        let strict = inf.ts_strict.get();
        let kinds = |x: &SyntaxNode| self.sure_kinds(x);
        let fails = |ks: &[K], bad: &dyn Fn(K) -> bool| if strict { ks.iter().any(|k| bad(*k)) } else { ks.iter().all(|k| bad(*k)) };
        let sym = op.text().to_string();
        match (unary, op.kind()) {
            (true, HASH) => {
                if let Some(x) = operands.first()
                    && let Some((ks, ty)) = kinds(x)
                    && fails(&ks, &|k| matches!(k, K::Num | K::Bool | K::Fun))
                {
                    out.push((x.text_range(), format!("Cannot take the length of `{ty}`: `#` works on strings and tables.")));
                }
            }
            (true, MINUS) | (false, PLUS | MINUS | STAR | SLASH | SLASH2 | PERCENT | CARET | AMP | TILDE | PIPE | SHL | SHR) => {
                for x in &operands {
                    let Some((ks, ty)) = kinds(x) else { continue };
                    if fails(&ks, &|k| matches!(k, K::Bool | K::Fun | K::Tab)) {
                        out.push((x.text_range(), format!("Cannot use `{ty}` in arithmetic (`{sym}`): Lua raises an error.")));
                    } else if strict && ks.contains(&K::Str) {
                        out.push((x.text_range(), format!("`{ty}` in arithmetic (`{sym}`) is converted at run time: use `tonumber()`.")));
                    }
                }
            }
            (false, DOT2) => {
                for x in &operands {
                    let Some((ks, ty)) = kinds(x) else { continue };
                    if fails(&ks, &|k| matches!(k, K::Bool | K::Fun | K::Tab)) {
                        out.push((x.text_range(), format!("Cannot concatenate `{ty}`: Lua raises an error, use `tostring()`.")));
                    }
                }
            }
            (false, LT | LTEQ | GT | GTEQ) => {
                let both: Vec<Option<(Vec<K>, String)>> = operands.iter().map(kinds).collect();
                for (x, k) in operands.iter().zip(&both) {
                    if let Some((ks, ty)) = k
                        && fails(ks, &|k| matches!(k, K::Bool | K::Fun | K::Tab))
                    {
                        out.push((x.text_range(), format!("Cannot compare `{ty}` with `{sym}`: Lua raises an error.")));
                    }
                }
                // `n < '3'`: a number and a string are never ordered.
                if out.is_empty()
                    && let [Some((a, at)), Some((b, bt))] = both.as_slice()
                {
                    let num = |ks: &[K]| ks.iter().all(|k| *k == K::Num);
                    let st = |ks: &[K]| ks.iter().all(|k| *k == K::Str);
                    if (num(a) && st(b)) || (st(a) && num(b)) {
                        out.push((e.text_range(), format!("Cannot compare `{at}` with `{bt}`: Lua raises an error, convert one with `tonumber()` or `tostring()`.")));
                    }
                }
            }
            _ => {}
        }
        out
    }

    /// The value kinds of `x` (nil left out) when a contract gives its type,
    /// with the type shown; none when a member is not a plain Lua kind (a
    /// class, a vector: it may have metamethods).
    fn sure_kinds(&self, x: &SyntaxNode) -> Option<(Vec<K>, String)> {
        let inf = &self.inf;
        if !self.contract_typed(x) {
            return None;
        }
        let t = inf.expr_type(x);
        if has_unknown(&t) || mentions_any(&t) || inf.exhausted.get() {
            return None;
        }
        let parts = inf.open_aliases(members_of(&non_nil(t.clone())));
        let ks: Vec<K> = parts.iter().map(value_kind).collect();
        (!ks.is_empty() && !ks.contains(&K::Other)).then(|| (ks, crate::luacats::view(&non_nil(t))))
    }

    /// `string.format('%d %s', a)` and `('%d'):format(a)` with a literal
    /// format: a value missing for a conversion, more values than it uses,
    /// a conversion Lua does not know, and a value a conversion raises an
    /// error on (`%d` given a boolean or `1.5`, `%q` a table). (Range, message.)
    pub(crate) fn format_mismatches(&self, call: &SyntaxNode) -> Vec<(TextRange, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        let Some(list) = call.children().find(|c| c.kind() == ARG_LIST) else { return out };
        let mut args: Vec<SyntaxNode> = list.children().collect();
        let fmt = match call.kind() {
            CALL_EXPR => {
                if call.first_child().and_then(|c| self.library_function(&c)).as_deref() != Some("string.format") || args.is_empty() {
                    return out;
                }
                args.remove(0)
            }
            METHOD_CALL_EXPR if crate::api::method_name(call).is_some_and(|m| m.text() == "format") => {
                let Some(mut o) = call.first_child() else { return out };
                while o.kind() == PAREN_EXPR {
                    let Some(i) = o.first_child() else { return out };
                    o = i;
                }
                o
            }
            _ => return out,
        };
        let lit = &inf.text[fmt.text_range()];
        if fmt.kind() != LITERAL_EXPR || !(lit.starts_with('"') || lit.starts_with('\'')) {
            return out;
        }
        let text = crate::util::lua_string(lit);
        // The conversions, in order: `d`, `s`, ...
        let mut convs = Vec::new();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '%' {
                continue;
            }
            if chars.peek() == Some(&'%') {
                chars.next();
                continue;
            }
            while chars.peek().is_some_and(|c| "-+ #0".contains(*c) || c.is_ascii_digit() || *c == '.') {
                chars.next();
            }
            let Some(conv) = chars.next() else {
                out.push((fmt.text_range(), "The format ends with a lone `%`: Lua raises an error, write `%%` for a percent sign.".to_string()));
                return out;
            };
            if !"cdiouxXaAfFeEgGqsp".contains(conv) {
                out.push((fmt.text_range(), format!("`%{conv}` is not a conversion Lua knows: it raises an error.")));
                return out;
            }
            convs.push(conv);
        }
        let open = args.last().is_some_and(crate::util::multi_value);
        if args.len() < convs.len() && !open {
            let n = convs.len();
            out.push((call.text_range(), format!("The format takes {n} value{}, {} given: Lua raises an error.", if n == 1 { "" } else { "s" }, args.len())));
        } else if args.len() > convs.len() && !(open && args.len() == convs.len() + 1) {
            for a in &args[convs.len()..] {
                out.push((a.text_range(), "The format has no conversion for this value: it is left out.".to_string()));
            }
        }
        let strict = inf.ts_strict.get();
        for (conv, a) in convs.iter().zip(&args) {
            let integer = "cdiouxX".contains(*conv);
            if integer
                && a.kind() == LITERAL_EXPR
                && let Ok(v) = inf.text[a.text_range()].parse::<f64>()
                && v.fract() != 0.0
            {
                out.push((a.text_range(), format!("`%{conv}` takes an integer: Lua raises an error on a number with a fraction.")));
                continue;
            }
            let Some((ks, ty)) = self.sure_kinds(a) else { continue };
            let fails = |bad: &dyn Fn(K) -> bool| if strict { ks.iter().any(|k| bad(*k)) } else { ks.iter().all(|k| bad(*k)) };
            if "cdiouxXaAfFeEgG".contains(*conv) {
                if fails(&|k| matches!(k, K::Bool | K::Fun | K::Tab)) {
                    out.push((a.text_range(), format!("`%{conv}` takes a number, `{ty}` given: Lua raises an error.")));
                } else if strict && ks.contains(&K::Str) {
                    out.push((a.text_range(), format!("`%{conv}` takes a number, `{ty}` is converted at run time: use `tonumber()`.")));
                }
            } else if *conv == 'q' && fails(&|k| matches!(k, K::Fun | K::Tab)) {
                out.push((a.text_range(), format!("`%q` takes a string, number, boolean or nil, `{ty}` given: Lua raises an error.")));
            }
        }
        out
    }

    /// `p.w` on a `vector3`, `v.z` on a `vector2`: a swizzle (`xyzw` or
    /// `rgba` letters, up to four) naming a component the vector lacks (each
    /// member of a union), not as a test (`coords.w or 0.0`). The message,
    /// for `undefined-field`.
    pub(crate) fn vector_field(&self, e: &SyntaxNode) -> Option<String> {
        let inf = &self.inf;
        if e.parent().is_some_and(|p| p.kind() == VAR_LIST) {
            return None;
        }
        let field = crate::lint::field_name(e)?;
        let f = field.text();
        let set = if f.chars().all(|c| "xyzw".contains(c)) { "xyzw" } else if f.chars().all(|c| "rgba".contains(c)) { "rgba" } else { return None };
        if f.len() > 4 || !f.chars().any(|c| "zwba".contains(c)) || inf.exhausted.get() {
            return None;
        }
        let object = e.first_child()?;
        if !self.contract_typed(&object) {
            return None;
        }
        let t = non_nil(inf.expr_type(&object));
        let dims: Vec<usize> = members_of(&t)
            .iter()
            .map(|m| match m {
                T::Name(n) if n == "vector2" => Some(2),
                T::Name(n) if n == "vector3" => Some(3),
                T::Name(n) if n == "vector4" || n == "quat" => Some(4),
                _ => None,
            })
            .collect::<Option<Vec<usize>>>()?;
        // `coords.w or 0.0`, `if p.w then`: a test whether it is there (a
        // `vector3` gives nil).
        let tested = e.parent().is_some_and(|p| match p.kind() {
            BINARY_EXPR => p.first_child().as_ref() == Some(e) && p.children_with_tokens().any(|t| matches!(t.kind(), AND_KW | OR_KW)),
            UNARY_EXPR => p.first_token().is_some_and(|t| t.kind() == NOT_KW),
            IF_STAT | ELSEIF_CLAUSE | WHILE_STAT => p.first_child().as_ref() == Some(e),
            _ => false,
        });
        if tested {
            return None;
        }
        // `vector3|vector4`: only a component none has.
        let dim = *dims.iter().max()?;
        let has: Vec<char> = set.chars().take(dim).collect();
        let missing = f.chars().find(|c| !has.contains(c))?;
        let list = has.iter().map(|c| format!("`{c}`")).collect::<Vec<_>>().join(", ");
        Some(format!("Undefined field `{missing}`: a `{}` has {list}.", crate::luacats::view(&t)))
    }

    /// `cfx.strict`: `Cfg.shopz` with `local Cfg = { shops = ..., jobs = ... }`,
    /// a key the constructor does not give and the file never writes (LuaLS
    /// leaves a table it infers open). The range of the key and the message,
    /// for `undefined-field`.
    pub(crate) fn closed_table_field(&self, e: &SyntaxNode) -> Option<(TextRange, String)> {
        let inf = &self.inf;
        if !inf.ts_strict.get() || e.parent().is_some_and(|p| p.kind() == VAR_LIST) {
            return None;
        }
        let object = e.first_child().filter(|o| o.kind() == NAME_EXPR && inf.nui_handler_param(o) != Some(0))?;
        let (key, range) = match crate::lint::field_name(e) {
            Some(f) => (f.text().to_string(), f.text_range()),
            None => {
                let k = e.children().nth(1).filter(|k| k.kind() == LITERAL_EXPR)?;
                (crate::util::unquote(&inf.text[k.text_range()])?.to_string(), k.text_range())
            }
        };
        let Target::Decl(d) = inf.ref_at(object.first_token()?.text_range())?.target else { return None };
        let keys = self.closed_keys(d)?;
        if keys.contains(&key) {
            return None;
        }
        let name = &inf.text[object.text_range()];
        let near = keys.iter().filter(|k| crate::workspace::query::distance(k, &key) <= 2).min_by_key(|k| crate::workspace::query::distance(k, &key));
        let list = keys.iter().map(|k| format!("`{k}`")).collect::<Vec<_>>().join(", ");
        Some((range, match near {
            Some(n) => format!("Undefined field `{key}`: did you mean `{n}`? `{name}` is built with {list} and no other key is set."),
            None => format!("Undefined field `{key}`: `{name}` is built with {list} and no other key is set."),
        }))
    }

    /// Whether `closed_keys` knows every key of local `d`.
    pub(crate) fn closes(&self, d: usize) -> bool {
        self.closed_keys(d).is_some()
    }

    /// The keys of a local set to a table constructor of named fields only
    /// (or `{}`, a table built in steps), never assigned again, whose every use is a field read or write by
    /// name (`Cfg.x`, `Cfg['x']`, `function Cfg.f()`, `Cfg:m()`) or a read
    /// that adds nothing (`pairs(Cfg)`, `#Cfg`): the constructor's names and
    /// the names written. None when it escapes (passed on, returned, stored).
    fn closed_keys(&self, d: usize) -> Option<Vec<String>> {
        if let Some(k) = self.closed.borrow().get(&d) {
            return k.clone();
        }
        let k = self.closed_keys_inner(d);
        self.closed.borrow_mut().insert(d, k.clone());
        k
    }

    fn closed_keys_inner(&self, d: usize) -> Option<Vec<String>> {
        let inf = &self.inf;
        let decl = &inf.names.decls[d];
        if decl.kind != DeclKind::Local {
            return None;
        }
        let stat = inf.decl_stat(d).filter(|s| s.kind() == LOCAL_STAT)?;
        if !stat_tags(inf.text, &stat).is_empty() {
            return None;
        }
        let i = stat.children().filter(|c| c.kind() == LOCAL_NAME).position(|n| n.text_range().contains_range(decl.range))?;
        let ctor = stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i).filter(|v| v.kind() == TABLE_EXPR)?;
        let mut keys = Vec::new();
        for f in ctor.children() {
            if f.kind() != FIELD_NAMED {
                return None;
            }
            keys.push(f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME)?.text().to_string());
        }
        for r in inf.names.refs.iter().filter(|r| r.target == Target::Decl(d)) {
            if !matches!(r.access, Access::Read | Access::FieldSet) {
                return None;
            }
            let tok = crate::util::token_at(&inf.root, r.range.start())?;
            let user = tok.parent()?;
            // `function Cfg.f()` / `function Cfg:m()`, and what `m` writes on `self`.
            if user.kind() == FUNC_NAME {
                keys.push(user.children_with_tokens().filter_map(|x| x.into_token()).filter(|t| t.kind() == NAME).nth(1)?.text().to_string());
                keys.extend(inf.self_keys(&user)?);
                continue;
            }
            let at = user.parent()?;
            match at.kind() {
                INDEX_EXPR if at.first_child().as_ref() == Some(&user) => {
                    let name = match crate::lint::field_name(&at) {
                        Some(f) => Some(f.text().to_string()),
                        None => at.children().nth(1).filter(|k| k.kind() == LITERAL_EXPR).and_then(|k| crate::util::unquote(&inf.text[k.text_range()]).map(str::to_string)),
                    };
                    let written = at.parent().is_some_and(|p| p.kind() == VAR_LIST);
                    match (name, written) {
                        (Some(n), true) => keys.push(n),
                        // `Cfg[k] = v` may set any key.
                        (None, true) => return None,
                        _ => {}
                    }
                }
                METHOD_CALL_EXPR if at.first_child().as_ref() == Some(&user) => {}
                UNARY_EXPR if at.first_token().is_some_and(|t| t.kind() == HASH) => {}
                ARG_LIST if inf.arg_keeps_keys(&user, &at) => {}
                _ => return None,
            }
        }
        // `local M = {}` with no key written by name: nothing to compare with.
        if keys.is_empty() {
            return None;
        }
        let mut seen = crate::fx::HashSet::default();
        keys.retain(|k| seen.insert(k.clone()));
        Some(keys)
    }

    /// A value whose type a contract gives, not a guess the flow walk may
    /// get wrong: a literal, a doc-typed local or class field (not written
    /// earlier in the function), a documented call, or a local set once from
    /// a literal or a documented call.
    fn contract_typed(&self, x: &SyntaxNode) -> bool {
        let inf = &self.inf;
        match x.kind() {
            PAREN_EXPR | NON_NULL_EXPR | SATISFIES_EXPR => x.first_child().is_some_and(|i| self.contract_typed(&i)),
            LITERAL_EXPR | FUNCTION_EXPR | TABLE_EXPR => true,
            CALL_EXPR | METHOD_CALL_EXPR => inf.documented_call(x),
            // `if type(f.s) ~= 'table' then f.s = { f.s } end`: the write is not followed.
            INDEX_EXPR => {
                self.doc_typed_value(x)
                    && !name_path(inf.text, x).and_then(|p| inf.path_writes_map().get(&p)).is_some_and(|ws| {
                        let home = x.ancestors().find(|a| a.kind() == FUNC_BODY).map(|b| b.text_range());
                        ws.iter().any(|w| w.text_range().end() <= x.text_range().start() && home.is_none_or(|h| h.contains_range(w.text_range())))
                    })
            }
            NAME_EXPR => {
                self.doc_typed_value(x)
                    || (self.narrowed_by_tests(x)
                        && x.first_token().and_then(|t| inf.ref_at(t.text_range())).is_some_and(|r| match r.target {
                            Target::Decl(d) => call_of(inf, d).is_some_and(|c| inf.documented_call(&c)) || inf.decl_stat(d).is_some_and(|st| {
                                st.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()).is_some_and(|v| v.kind() == LITERAL_EXPR)
                            }),
                            _ => false,
                        }))
            }
            _ => false,
        }
    }

    /// type/no-overlap: `x == 'c'` (or `~=`) where `x` can never hold the
    /// literal: neither its declared type nor its type at the test takes it
    /// (`---@param kind 'car'|'boat'`, `kind == 'bike'`). Only a value a doc
    /// types; silent on `nil`, and when a member is not
    /// known (unknown, `any`, a generic). (The literal, the type, whether the
    /// test is `==`.)
    pub(crate) fn no_overlap(&self, e: &SyntaxNode) -> Option<(String, String, bool, bool)> {
        let inf = &self.inf;
        if e.kind() != BINARY_EXPR || inf.exhausted.get() {
            return None;
        }
        let op = e.children_with_tokens().filter_map(|x| x.into_token()).find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))?.kind();
        if !matches!(op, EQ2 | NEQ) {
            return None;
        }
        let mut kids = e.children();
        let (l, r) = (kids.next()?, kids.next()?);
        let lit_of = |n: &SyntaxNode| {
            literal_type(n).or_else(|| (n.kind() == LITERAL_EXPR && n.first_token().is_some_and(|t| t.kind() == NUMBER)).then(|| name("number")))
        };
        let (value, lit) = match (lit_of(&l), lit_of(&r)) {
            (None, Some(t)) => (l, t),
            (Some(t), None) => (r, t),
            _ => return None,
        };
        // `type(x) == 'tabel'`: a name `type` never gives, one or two edits
        // from one it does (CfxLua adds `vector3`, `quat` and more, left alone).
        if value.kind() == CALL_EXPR
            && value.first_child().is_some_and(|c| inf.builtin(&c) == "type")
            && let T::Str(want, _) = &lit
        {
            const NAMES: [&str; 8] = ["nil", "number", "string", "boolean", "table", "function", "thread", "userdata"];
            let typo = !NAMES.contains(&want.as_str()) && NAMES.iter().any(|n| crate::workspace::query::distance(n, want) <= 2);
            return typo.then(|| (crate::luacats::view(&lit), "type()".to_string(), op == EQ2, false));
        }
        // Only a type a doc gives: an inferred one misses writes elsewhere
        // (`local busy = false`, set to a string in a callback).
        if !self.doc_typed_value(&value) {
            return None;
        }
        let declared = match value.kind() {
            NAME_EXPR => match value.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target) {
                Some(Target::Decl(d)) => self.declared_local(d).unwrap_or_else(|| inf.decl_type(d)),
                _ => inf.expr_type(&value),
            },
            _ => inf.expr_type(&value),
        };
        let at = inf.expr_type(&value);
        // Every member known (`Some(true)`: none takes the literal).
        let fits = |t: &T| {
            let parts = inf.open_aliases(members_of(&non_nil(t.clone())));
            let known = |m: &T| match m {
                T::Str(..) | T::Int(_) | T::Bool(_) | T::Table(_) | T::Array(_) | T::Tuple(_) | T::Fun(_) => true,
                T::Name(n) => BASIC.contains(&n.as_str()) || inf.class_def(n).is_some(),
                _ => false,
            };
            (!parts.is_empty() && !has_unknown(t) && !mentions_any(t) && parts.iter().all(known)).then(|| parts.iter().all(|m| inf.cast(&lit, m, 0) == Some(false)))
        };
        if inf.exhausted.get() || fits(&at) != Some(true) {
            return None;
        }
        match fits(&declared) {
            Some(true) => Some((crate::luacats::view(&lit), crate::luacats::view(&non_nil(declared)), op == EQ2, false)),
            // `if kind == 'car' then ... elseif kind == 'car'`: the type takes
            // it, an earlier test of the same local in this function left it
            // out (a local never written, so only tests narrowed it).
            Some(false) if self.narrowed_by_tests(&value) => Some((crate::luacats::view(&lit), crate::luacats::view(&non_nil(at)), op == EQ2, true)),
            _ => None,
        }
    }

    /// `x == 'a'`, `'a' == x`, `x == 'a' or x == 'b'` (parentheses too): the
    /// local or parameter tested, never written after its declaration, and the
    /// literals it is compared with, shown as LuaCATS writes them.
    pub(crate) fn literal_cases(&self, cond: &SyntaxNode) -> Option<(usize, Vec<String>)> {
        let inf = &self.inf;
        match cond.kind() {
            PAREN_EXPR => self.literal_cases(&cond.first_child()?),
            BINARY_EXPR if has_op(cond, &[OR_KW]) => {
                let mut kids = cond.children();
                let (l, r) = (self.literal_cases(&kids.next()?)?, self.literal_cases(&kids.next()?)?);
                (l.0 == r.0).then(|| (l.0, l.1.into_iter().chain(r.1).collect()))
            }
            BINARY_EXPR if has_op(cond, &[EQ2]) => {
                let mut kids = cond.children();
                let (a, b) = (kids.next()?, kids.next()?);
                let (value, lit) = match (literal_type(&a), literal_type(&b)) {
                    (None, Some(t)) => (a, t),
                    (Some(t), None) => (b, t),
                    _ => return None,
                };
                if !self.narrowed_by_tests(&value) {
                    return None;
                }
                let Some(Target::Decl(d)) = value.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target) else { return None };
                Some((d, vec![crate::luacats::view(&lit)]))
            }
            _ => None,
        }
    }

    /// The members of `d`'s declared type when every one is a literal (or nil,
    /// or `boolean` as `true` and `false`): the cases an `if` chain may cover.
    pub(crate) fn literal_members(&self, d: usize) -> Option<Vec<String>> {
        let inf = &self.inf;
        let t = self.declared_local(d)?;
        let mut out = Vec::new();
        // `k?: 'a'|'b'` is `Optional(Union)`: nil and each member.
        fn flatten(t: &T, out: &mut Vec<T>) {
            match t {
                T::Optional(inner) => {
                    out.push(name("nil"));
                    flatten(inner, out);
                }
                T::Union(ms) => ms.iter().for_each(|m| flatten(m, out)),
                m => out.push(m.clone()),
            }
        }
        let mut parts = Vec::new();
        flatten(&t, &mut parts);
        for m in inf.open_aliases(parts) {
            match &m {
                T::Str(..) | T::Int(_) | T::Bool(_) => out.push(crate::luacats::view(&m)),
                T::Name(n) if n == "nil" => out.push("nil".to_string()),
                T::Name(n) if n == "boolean" => out.extend(["true".to_string(), "false".to_string()]),
                _ => return None,
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// A local or parameter read in the function that declares it, never
    /// written after its declaration.
    fn narrowed_by_tests(&self, e: &SyntaxNode) -> bool {
        let inf = &self.inf;
        if e.kind() != NAME_EXPR {
            return false;
        }
        let Some(Target::Decl(d)) = e.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target) else { return false };
        let decl = &inf.names.decls[d];
        if !matches!(decl.kind, DeclKind::Local | DeclKind::Param) {
            return false;
        }
        let home = e.ancestors().find(|a| a.kind() == FUNC_BODY).map(|b| b.text_range());
        let decl_home = crate::util::token_at(&inf.root, decl.range.start()).and_then(|t| t.parent_ancestors().find(|a| a.kind() == FUNC_BODY)).map(|b| b.text_range());
        // A parameter's name sits in its own function's parameter list.
        if home != decl_home {
            return false;
        }
        !inf.names.refs.iter().any(|r| r.target == Target::Decl(d) && matches!(r.access, Access::Write | Access::ReadWrite))
    }

    /// A name or field read whose type a doc gives and the flow walk follows:
    /// a `---@param` parameter, a `---@type` local, a `---@field` of a class
    /// (`(x)` too). An upvalue written somewhere counts only where the read
    /// keeps its declared type: the code between its writes and this read is
    /// not followed.
    pub(crate) fn doc_typed_value(&self, e: &SyntaxNode) -> bool {
        let inf = &self.inf;
        match e.kind() {
            PAREN_EXPR | NON_NULL_EXPR | SATISFIES_EXPR => e.first_child().is_some_and(|i| self.doc_typed_value(&i)),
            CAST_EXPR => true,
            NAME_EXPR => {
                let Some(target) = e.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target) else { return false };
                let d = match target {
                    Target::Decl(d) => d,
                    // A global a `---@type` or `---@class` declares, in this file
                    // or another: its type wherever it is read, as in LuaLS.
                    Target::Global => return inf.declared_global(&inf.text[e.text_range()]),
                };
                let decl = &inf.names.decls[d];
                let declared = matches!(decl.kind, DeclKind::Local | DeclKind::Param).then(|| self.declared_local(d)).flatten();
                let Some(want) = declared else { return self.settled_name(d) };
                let inner = e.ancestors().find(|a| a.kind() == FUNC_BODY).map(|b| b.text_range());
                let Some(inner) = inner.filter(|b| !b.contains_range(decl.range)) else { return true };
                if !inf.written_decls().contains(&d) {
                    return true;
                }
                // An upvalue another function writes: its declared type holds
                // at every read. A narrowing at the read is followed when a
                // write in the read's own function always runs before it (a
                // statement before the read in a block around it): the flow
                // walk ends there, as for a global. A write on a branch or in
                // a closure leaves the rest to code outside, which is not walked.
                let at = e.text_range().start();
                let from = inf.names.refs.partition_point(|r| r.range.start() < inner.start());
                let written_here = inf.names.refs[from..]
                    .iter()
                    .take_while(|r| r.range.start() < at)
                    .filter(|r| r.target == Target::Decl(d) && matches!(r.access, Access::Write | Access::ReadWrite))
                    .any(|r| {
                        let Some(n) = crate::util::token_at(&inf.root, r.range.start()).and_then(|t| t.parent()) else { return false };
                        let stat = n.parent().filter(|p| p.kind() == VAR_LIST).and_then(|l| l.parent()).unwrap_or_else(|| n.parent().unwrap_or(n));
                        matches!(stat.kind(), ASSIGN_STAT | COMPOUND_ASSIGN_STAT)
                            && stat.text_range().end() <= at
                            && stat.parent().is_some_and(|b| {
                                b.kind() == BLOCK
                                    && b.text_range().contains_range(e.text_range())
                                    && b.ancestors().find(|a| a.kind() == FUNC_BODY).is_some_and(|f| f.text_range() == inner)
                            })
                    });
                written_here || inf.expr_type(e) == want
            }
            INDEX_EXPR => {
                let Some(object) = e.first_child() else { return false };
                // `t[k]` of a `table<K, V>`, `V[]` or `{ [K]: V }` a doc gives.
                let Some(field) = crate::lint::field_name(e) else {
                    return table_like(&non_nil(inf.expr_type(&object))) && self.doc_typed_value(&object);
                };
                // `t.a` of a `table<string, V>` or `{ [string]: V }` a doc gives, as `t['a']`.
                let string_map = match non_nil(inf.expr_type(&object)) {
                    T::Generic(n, args) => n == "table" && args.first().is_some_and(|k| is(k, "string")),
                    T::Table(fields) => fields.iter().any(|f| matches!(&f.key, Key::Index(k) if is(k, "string"))),
                    _ => false,
                };
                if string_map && self.doc_typed_value(&object) {
                    return true;
                }
                // `Player(src).state.job` with `declare state player.job: T`.
                if let Some(bag) = crate::api::state_family(inf.text, &object)
                    && inf.decl_states.contains_key(&(bag.to_string(), field.text().to_string()))
                {
                    return true;
                }
                // A global table's field a `---@type` or a cast declares, or
                // one of a table a `.tlua` module exports.
                if global_field_path(inf.text, inf.names, e).or_else(|| self.import_field_path(e)).is_some_and(|p| inf.declared_fields.contains(&p)) {
                    return true;
                }
                // A global's field a system types (`Plugin::global_field`), where
                // the read starts from that type (narrowed or not): the script
                // has no table of its own there and writes neither the global
                // nor the field anywhere in the file (a handler's write may run
                // before any read, so where it stands says nothing).
                if inf.system_field(&object, field.text()).is_some()
                    && has_unknown(&inf.index_type(&object, &Key::Name(field.text().to_string())))
                    && inf.global_changes(&format!("{}.{}", &inf.text[object.text_range()], field.text()), None).is_empty()
                {
                    return true;
                }
                // A constructor field no code writes again, holding a value of a
                // fixed type (`---@class A` `local a = { n = 1 }`, then `a.n`).
                if self.settled_field(&object, field.text()) {
                    return true;
                }
                // A constructor field with its own `---@type` or a cast.
                if let Some(ctor) = inf.constructor(&object)
                    && ctor.children().filter(|f| f.kind() == FIELD_NAMED).any(|f| {
                        f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).is_some_and(|t| t.text() == field.text())
                            && (field_doc_type(inf.text, &f).is_some() || f.children().last().is_some_and(|v| v.kind() == CAST_EXPR || cast_after(&v).is_some()))
                    })
                {
                    return true;
                }
                // `---@type Al` with `---@alias Al State`: the class's;
                // `Partial<State>`, `A & B`: the shape they stand for.
                let ot = inf.expand_aliases(&non_nil(inf.expr_type(&object)), 0);
                let ot = match &ot {
                    T::Generic(n, _) if inf.is_type_op(n) => inf.expand(&ot),
                    _ => ot,
                };
                match ot {
                    // A field of the class or of a parent (`Item: Base`).
                    T::Name(c) | T::Generic(c, _) => {
                        let mut stack = vec![c];
                        let mut seen = crate::fx::HashSet::default();
                        while let Some(c) = stack.pop() {
                            if !seen.insert(c.clone()) || seen.len() > 16 {
                                continue;
                            }
                            let Some(def) = inf.class_def(&c) else { continue };
                            if def.fields.iter().any(|f| f.name == field.text()) {
                                return true;
                            }
                            stack.extend(def.parents.iter().cloned());
                        }
                        false
                    }
                    // A field of a shape a doc gives the object (`state.job.grade`),
                    // or of what a call returns.
                    T::Table(fields) => fields.iter().any(|f| f.key == Key::Name(field.text().to_string())) && (self.doc_typed_value(&object) || self.value_field(&object, field.text())),
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// `o.f` where `o` is a local no code assigns again, `f` a field of its
    /// constructor that no `o.f = v`, `function o.f()` or `o[k] = v` writes
    /// again, holding a literal, a call, a function or a doc-typed value: the
    /// field's type stands as a doc's would (LuaLS reads it so).
    fn settled_field(&self, object: &SyntaxNode, field: &str) -> bool {
        let inf = &self.inf;
        if object.kind() != NAME_EXPR {
            return false;
        }
        let Some(Target::Decl(d)) = object.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target) else { return false };
        if inf.names.decls[d].kind != DeclKind::Local || inf.written_decls().contains(&d) {
            return false;
        }
        let Some(table) = inf.local_value(object).filter(|t| t.kind() == TABLE_EXPR) else { return false };
        let Some(v) = table
            .children()
            .filter(|f| f.kind() == FIELD_NAMED)
            .find(|f| f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).is_some_and(|t| t.text() == field))
            .and_then(|f| f.children().last())
        else {
            return false;
        };
        // `o.f = v`, `o[k] = v`, `function o.f()`, `function o:f()`.
        let writes = inf.name_field_writes();
        let written = [field, ""].iter().filter_map(|f| writes.get(*f)).flatten().any(|(r, _)| inf.ref_at(*r).is_some_and(|r| r.target == Target::Decl(d)));
        if written {
            return false;
        }
        match v.kind() {
            LITERAL_EXPR => v.first_token().is_some_and(|t| t.kind() != NIL_KW),
            CALL_EXPR | METHOD_CALL_EXPR | FUNCTION_EXPR => true,
            // `local function f`, never assigned again.
            NAME_EXPR => {
                let local_function = v.first_token().and_then(|t| inf.ref_at(t.text_range())).is_some_and(|r| matches!(r.target, Target::Decl(f) if inf.names.decls[f].kind == DeclKind::LocalFunction && !inf.written_decls().contains(&f)));
                local_function || self.doc_typed_value(&v)
            }
            INDEX_EXPR => self.doc_typed_value(&v),
            _ => false,
        }
    }

    /// `f().x`, or `o.x` where `o` is a local no code assigns again set to a
    /// call or to a doc-typed value (`local p = config.bar`) and no `o.x = v`,
    /// `o[k] = v` or `function o.x()` writes `x`: the field of what the callee
    /// returns or of that value, weighed as the call or the value itself is.
    fn value_field(&self, object: &SyntaxNode, field: &str) -> bool {
        let inf = &self.inf;
        let call = |n: &SyntaxNode| matches!(crate::util::type_kept(n).kind(), CALL_EXPR | METHOD_CALL_EXPR);
        if call(object) {
            return true;
        }
        if object.kind() != NAME_EXPR {
            return false;
        }
        let Some(Target::Decl(d)) = object.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target) else { return false };
        if inf.names.decls[d].kind != DeclKind::Local || inf.written_decls().contains(&d) || !inf.local_value(object).is_some_and(|v| call(&v) || self.doc_typed_value(&v)) {
            return false;
        }
        let writes = inf.name_field_writes();
        ![field, ""].iter().filter_map(|f| writes.get(*f)).flatten().any(|(r, _)| inf.ref_at(*r).is_some_and(|r| r.target == Target::Decl(d)))
    }

    /// `value_mismatch_in` for a `doc_typed_value`: only when none of its
    /// members other than nil fits (`string|number` given for `string` is
    /// left alone, as a narrowing the flow walk misses would leave it), unless
    /// nil is checked (`cfx.strict`, `type.weakNilCheck` off), which takes
    /// every mismatch.
    pub(crate) fn doc_value_mismatch(&self, e: &SyntaxNode, want: &T, drop_nil: bool) -> Option<(String, String)> {
        let found = self.value_mismatch_in(e, want, drop_nil)?;
        if self.inf.strict_nil.get() {
            return Some(found);
        }
        self.surely_misfits(e, want).then_some(found)
    }

    /// No member of what `e` holds, nil left out, can be a `want`.
    fn surely_misfits(&self, e: &SyntaxNode, want: &T) -> bool {
        let inf = &self.inf;
        let mut got = inf.expr_type(e);
        if e.kind() == INDEX_EXPR {
            got = truthy(got);
        }
        // A class given for another class may still have its fields (Lua
        // tables are not nominal): left to `cfx.strict`.
        let class = |m: &T| matches!(m, T::Name(c) | T::Generic(c, _) if !BASIC.contains(&c.as_str()) && c != "table" && inf.class_def(c).is_some());
        let wants_class = members_of(&inf.expand(want)).iter().any(class);
        let parts: Vec<T> = members_of(&got).into_iter().filter(|m| !is(m, "nil")).collect();
        let parts = inf.open_aliases(parts);
        !parts.is_empty() && parts.iter().all(|m| !(wants_class && class(m)) && inf.cast(m, want, 0) == Some(false))
    }

    /// How a constructor's entry is weighed against the type its slot takes:
    /// one answer for the mismatch check and for the list of entries left
    /// unchecked, so an entry is in exactly one of them.
    fn weighed(&self, value: &SyntaxNode) -> Weighed {
        let inf = &self.inf;
        if matches!(crate::util::type_kept(value).kind(), LITERAL_EXPR | FUNCTION_EXPR | CALL_EXPR | METHOD_CALL_EXPR | UNARY_EXPR) || inf.fixed_doc_local(value) {
            Weighed::Plain
        } else if self.doc_typed_value(value) {
            Weighed::Doc
        } else if self.weigh_inferred && self.settled(value) && self.inferred_sound(value) {
            Weighed::Inferred
        } else {
            Weighed::Not
        }
    }

    /// Whether what the engine infers for `e` is all it can hold at run
    /// time: built of literals, calls, operators, tables, doc-typed values
    /// and locals holding a string, number or boolean that only the function
    /// reading them writes. A comparison is a boolean whatever its sides; a
    /// global, a field no doc types, a local another function writes or a
    /// table local (any function may set its fields) may hold what this file
    /// does not show.
    fn inferred_sound(&self, e: &SyntaxNode) -> bool {
        let inf = &self.inf;
        let e = crate::util::type_kept(e);
        match e.kind() {
            LITERAL_EXPR | FUNCTION_EXPR | CALL_EXPR | METHOD_CALL_EXPR | UNARY_EXPR | TABLE_EXPR => true,
            PAREN_EXPR => e.first_child().is_some_and(|i| self.inferred_sound(&i)),
            BINARY_EXPR => matches!(bin_op(&e), Some(EQ2 | NEQ | LT | LTEQ | GT | GTEQ)) || e.children().all(|c| self.inferred_sound(&c)),
            NAME_EXPR => {
                if inf.fixed_doc_local(&e) || self.doc_typed_value(&e) {
                    return true;
                }
                let Some(Target::Decl(d)) = e.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target) else { return false };
                let decl = &inf.names.decls[d];
                if decl.kind != DeclKind::Local {
                    return false;
                }
                let scalar = |m: &T| matches!(m, T::Str(..) | T::Int(_) | T::Bool(_)) || ["string", "number", "integer", "boolean"].iter().any(|n| is(m, n));
                if !members_of(&non_nil(inf.expr_type(&e))).iter().all(scalar) {
                    return false;
                }
                let func = |at: TextRange| inf.root.covering_element(at).ancestors().find(|a| a.kind() == FUNC_BODY).map(|b| b.text_range());
                let here = func(e.text_range());
                func(decl.range) == here
                    && inf.names.refs.iter().all(|r| r.target != Target::Decl(d) || !matches!(r.access, Access::Write | Access::ReadWrite) || func(r.range) == here)
            }
            _ => self.doc_typed_value(&e),
        }
    }

    /// `e` only inferred, against `want`: reported when no member of its
    /// type fits, in strict mode too.
    fn inferred_value_mismatch(&self, e: &SyntaxNode, want: &T, drop_nil: bool) -> Option<(String, String)> {
        let found = self.value_mismatch_in(e, want, drop_nil)?;
        self.surely_misfits(e, want).then_some(found)
    }

    /// `drop_nil`: the slot takes nil whatever its type (`{ a, nil }`, `t[1] = v`).
    fn value_mismatch_in(&self, e: &SyntaxNode, want: &T, drop_nil: bool) -> Option<(String, String)> {
        let inf = &self.inf;
        if inf.exhausted.get() {
            return None;
        }
        if let Some(found) = self.shape_mismatch(e, want) {
            return Some(found);
        }
        let mut got = inf.expr_type(e);
        // `x = 3` under `---@type 1|2`: the literal, not `integer`.
        if let Some(lit) = literal_type(e).filter(|_| inf.wants_literal(want, 0)) {
            got = lit;
        }
        if inf.exhausted.get() {
            return None;
        }
        // A field read is not narrowed: its falsy members are left out (LuaLS).
        let mut shown = None;
        if matches!(e.kind(), INDEX_EXPR) {
            shown = Some(truthy_shown(got.clone()));
            got = truthy(got);
        }
        if drop_nil {
            if is(&got, "nil") {
                return None;
            }
            got = non_nil(got);
        }
        // `1.5` where only `integer` fits (LuaLS: a float is not an integer).
        if fractional_literal(e) && float_misfits(want) && !inf.number_to_integer.get() {
            return Some(("number".to_string(), crate::luacats::view(want)));
        }
        if inf.can_cast(&got, want) != Some(false) {
            return None;
        }
        Some((crate::luacats::view(shown.as_ref().unwrap_or(&got)), crate::luacats::view(want)))
    }

    /// The writes of an assignment that surely do not fit: (target, code,
    /// message). A local keeps the type it was declared with (`cast-local-type`);
    /// a field of a `---@class` (of any file, parents included) takes its
    /// `---@field` type (`assign-type-mismatch`).
    pub(crate) fn assign_mismatches(&self, stat: &SyntaxNode) -> Vec<(TextRange, &'static str, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        let vars: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == VAR_LIST).map(|v| v.children().collect()).unwrap_or_default();
        let values: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST).map(|v| v.children().collect()).unwrap_or_default();
        let stat_types: Vec<T> = stat_tags(inf.text, stat)
            .into_iter()
            .find_map(|t| match t {
                Tag::Type { tys } => Some(tys),
                _ => None,
            })
            .unwrap_or_default();
        for (i, var) in vars.iter().enumerate() {
            // `---@type string` above `x = f()`: the comment says what is written.
            if let Some(got) = stat_types.get(i).filter(|t| !has_unknown(t) && !mentions_any(t))
                && var.kind() == NAME_EXPR
                && let Some(Target::Decl(d)) = var.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target)
                && let Some(want) = self.declared_local(d)
            {
                // A declared `number` may be fractional: it does not fit `integer`.
                let float = is(got, "number") && float_misfits(&want) && !inf.number_to_integer.get();
                if (float || inf.can_cast(got, &want) == Some(false)) && !inf.exhausted.get() {
                    let (got, want) = (crate::luacats::view(got), crate::luacats::view(&want));
                    out.push((var.text_range(), "cast-local-type", format!("This variable is defined as type `{want}`. Cannot convert its type to `{got}`.")));
                }
                continue;
            }
            // A call last spreads; only plain one-to-one values are checked, and
            // not names or `a or b` (the flow inference may miss a narrowing);
            // `n and tostring(n)` is (`string?` when `n` may be nil).
            let Some(value) = values.get(i).filter(|v| !(i + 1 == values.len() && vars.len() > values.len() && matches!(v.kind(), CALL_EXPR | METHOD_CALL_EXPR))) else { continue };
            let and = var.kind() == NAME_EXPR && value.kind() == BINARY_EXPR && value.children_with_tokens().filter_map(|x| x.into_token()).any(|t| t.kind() == AND_KW);
            let plain = matches!(crate::util::type_kept(value).kind(), LITERAL_EXPR | TABLE_EXPR | FUNCTION_EXPR | CALL_EXPR | METHOD_CALL_EXPR | UNARY_EXPR)
                || and
                || inf.fixed_doc_local(value)
                || (inf.table_shape.get() && value.kind() == NAME_EXPR);
            // A parameter, local or field a doc types: see `doc_value_mismatch`.
            let doc_only = !plain && self.doc_typed_value(value);
            if !plain && !doc_only {
                continue;
            }
            let mismatch = |value: &SyntaxNode, want: &T, drop_nil: bool| {
                if doc_only { self.doc_value_mismatch(value, want, drop_nil) } else { self.value_mismatch_in(value, want, drop_nil) }
            };
            if inf.exhausted.get() {
                return out;
            }
            let nil_value = value.kind() == LITERAL_EXPR && value.first_token().is_some_and(|t| t.kind() == NIL_KW);
            if nil_value && (var.kind() == INDEX_EXPR || !stat_types.is_empty()) {
                continue;
            }
            match var.kind() {
                NAME_EXPR => {
                    let target = var.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target);
                    // `G = v` with `declare global G: T`.
                    if target == Some(Target::Global)
                        && let Some(want) = inf.decl_globals.get(&inf.text[var.text_range()])
                    {
                        if let Some((got, want)) = mismatch(value, want, false) {
                            out.push((var.text_range(), "assign-type-mismatch", format!("Cannot assign `{got}` to `{want}`.")));
                        }
                        continue;
                    }
                    let Some(Target::Decl(d)) = target else { continue };
                    // Only a local whose type a doc comment declares: one typed by its
                    // first value is reused freely (`local found = false`, then
                    // `found = item`), and one declared empty takes every value.
                    let decl = &inf.names.decls[d];
                    if decl.kind == DeclKind::Local {
                        let tagged = inf.decl_stat(d).is_some_and(|st| {
                            stat_tags(inf.text, &st).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. }))
                        });
                        if !tagged && !inf.first_value.get() {
                            continue;
                        }
                        if !tagged {
                            // LuaLS: the type of its first value, widened (`0` is `integer`).
                            let Some(init) = first_value_of(inf, d) else { continue };
                            let want = widen_deep(&inf.expr_type(&init));
                            if has_unknown(&want) || mentions_any(&want) || is(&want, "nil") || (nil_value && init.kind() == TABLE_EXPR) {
                                continue;
                            }
                            if let Some((got, want)) = mismatch(value, &want, false) {
                                out.push((var.text_range(), "cast-local-type", format!("This variable is defined as type `{want}`. Cannot convert its type to `{got}`.")));
                            }
                            continue;
                        }
                    } else if decl.kind != DeclKind::Param {
                        continue;
                    } else if !inf.tlua.get()
                        && inf.root.covering_element(decl.range).into_token().filter(|tok| tok.kind() == NAME).is_some_and(|tok| inf.own_param_type(&tok).is_none())
                    {
                        // LuaLS: a parameter typed only by the `fun(...)` its
                        // function is passed as takes any value (`args =
                        // table.concat(args)`, a common Lua idiom, so with
                        // `cfx.strict` too); `.tlua` holds it to that type (TS).
                        continue;
                    }
                    let want = inf.decl_type(d);
                    if is(&want, "nil") || has_unknown(&want) {
                        continue;
                    }
                    if let Some((got, want)) = mismatch(value, &want, false) {
                        out.push((var.text_range(), "cast-local-type", format!("This variable is defined as type `{want}`. Cannot convert its type to `{got}`.")));
                    }
                }
                INDEX_EXPR => {
                    let (Some(object), Some(field)) = (var.first_child(), crate::lint::field_name(var)) else { continue };
                    // `Player(src).state.job = v` with `declare state player.job: T`.
                    if let Some(bag) = crate::api::state_family(inf.text, &object)
                        && let Some(want) = inf.decl_states.get(&(bag.to_string(), field.text().to_string()))
                    {
                        if let Some((got, want)) = mismatch(value, want, false) {
                            out.push((var.text_range(), "assign-type-mismatch", format!("Cannot assign `{got}` to `{want}`.")));
                        }
                        continue;
                    }
                    let class_want = match non_nil(inf.expr_type(&object)) {
                        T::Name(class) => self
                            .class_field_type(&class, field.text())
                            .or_else(|| self.typed_field(&class, field.text()))
                            .or_else(|| self.written_field(&class, field.text(), &object)),
                        _ => None,
                    };
                    let Some(want) = class_want.or_else(|| self.declared_field_type(var, stat)) else { continue };
                    if has_unknown(&want) || mentions_any(&want) {
                        continue;
                    }
                    // `t[k] = v`: the slot takes nil.
                    let bracket = var.children_with_tokens().any(|e| e.kind() == L_BRACK);
                    if let Some((got, want)) = mismatch(value, &want, bracket) {
                        out.push((var.text_range(), "assign-type-mismatch", format!("Cannot assign `{got}` to `{want}`.")));
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// The values of `---@type T` `local x = v` that surely do not fit:
    /// (the name, its type, the declared one). The values checked are those
    /// of `assign_mismatches`.
    /// Writes to a `readonly` field: (target, field). The function that
    /// makes the table may fill it: a write through a local of the same
    /// function set to a `setmetatable` call, or to a table constructor that
    /// does not set that field (a cast of either too), is not one; `as const`
    /// makes none.
    pub(crate) fn readonly_writes(&self, stat: &SyntaxNode) -> Vec<(TextRange, String)> {
        let inf = &self.inf;
        let Some(vars) = stat.children().find(|c| c.kind() == VAR_LIST) else { return Vec::new() };
        let scope = |n: &SyntaxNode| n.ancestors().find(|a| a.kind() == FUNC_BODY);
        let mut out = Vec::new();
        for var in vars.children().filter(|v| v.kind() == INDEX_EXPR) {
            let (Some(obj), Some(field)) = (var.first_child(), crate::lint::field_name(&var)) else { continue };
            let key = Key::Name(field.text().to_string());
            if !inf.readonly_member(&inf.expr_type(&obj), &key) {
                continue;
            }
            let making = if obj.kind() == NAME_EXPR
                && let Some(Target::Decl(d)) = obj.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target)
                && let Some(decl) = inf.decl_stat(d)
                && scope(&decl) == scope(stat)
                && let Some(raw) = decl.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child())
                && !is_const_cast(&raw)
                && let value = unwrap_value(raw)
                && ((value.kind() == TABLE_EXPR && !sets_field(&value, field.text())) || (value.kind() == CALL_EXPR && value.first_child().is_some_and(|c| inf.text[c.text_range()].trim() == "setmetatable")))
            {
                true
            } else {
                false
            };
            if !making {
                out.push((var.text_range(), field.text().to_string()));
            }
        }
        out
    }

    /// `v satisfies T` where `v` does not fit `T`: (got, want). A table
    /// constructor is checked field by field as any table with an expected
    /// type (`field_mismatches`, `missing_fields`).
    /// `.tlua` `v as T` where neither `v`'s type nor `T` fits the other
    /// (TypeScript's "conversion may be a mistake"): (where, got, want). A
    /// table constructor is checked entry by entry against `T`'s members, its
    /// nested constructors too; a field it lacks is not (a cast may start a
    /// table filled later), and `nil`, functions and unknown values are left
    /// alone. A literal outside a literal union is one (TypeScript widens it).
    pub(crate) fn cast_mismatches(&self, e: &SyntaxNode) -> Vec<(TextRange, String, String)> {
        let mut out = Vec::new();
        let Some(want) = e.children().find(|c| c.kind() == AS_TYPE).and_then(|a| a.children().find_map(|c| crate::tlua::doc_type(&c))) else { return out };
        if let (Some(value), false) = (e.first_child(), matches!(&want, T::Name(n) if n == "const")) {
            self.cast_value_mismatches(&value, &want, &mut out);
        }
        out
    }

    fn cast_value_mismatches(&self, value: &SyntaxNode, want: &T, out: &mut Vec<(TextRange, String, String)>) {
        let inf = &self.inf;
        if inf.exhausted.get() || has_unknown(want) || mentions_any(want) {
            return;
        }
        let value = crate::util::type_kept(value);
        match value.kind() {
            TABLE_EXPR => {
                let mut pos = 0i64;
                for field in value.children() {
                    let (key, v) = match field.kind() {
                        FIELD_POS => {
                            pos += 1;
                            (Key::Index(T::Int(pos)), field.first_child())
                        }
                        FIELD_NAMED => {
                            let Some(k) = field.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME) else { continue };
                            (Key::Name(k.text().to_string()), field.children().last())
                        }
                        _ => continue,
                    };
                    let (Some(v), Some(member)) = (v, inf.member_of_type(want, &key)) else { continue };
                    self.cast_value_mismatches(&v, &member, out);
                }
            }
            FUNCTION_EXPR | CAST_EXPR => {}
            _ => {
                // A literal as written (`'nonee'`), not widened.
                let got = literal_type(&value).unwrap_or_else(|| inf.expr_type(&value));
                if has_unknown(&got) || mentions_any(&got) || is(&got, "nil") {
                    return;
                }
                if inf.can_cast(&got, want) == Some(false) && inf.can_cast(want, &got) == Some(false) {
                    out.push((value.text_range(), crate::luacats::view(&got), crate::luacats::view(want)));
                }
            }
        }
    }

    pub(crate) fn satisfies_mismatch(&self, e: &SyntaxNode) -> Option<(String, String)> {
        let value = e.first_child().filter(|v| v.kind() != TABLE_EXPR)?;
        let want = satisfies_type(e)?;
        if is(&want, "nil") || has_unknown(&want) || mentions_any(&want) {
            return None;
        }
        let plain = matches!(crate::util::type_kept(&value).kind(), LITERAL_EXPR | FUNCTION_EXPR | CALL_EXPR | METHOD_CALL_EXPR | UNARY_EXPR) || self.inf.fixed_doc_local(&value);
        if plain {
            self.value_mismatch(&value, &want)
        } else if self.doc_typed_value(&value) {
            self.doc_value_mismatch(&value, &want, false)
        } else {
            None
        }
    }

    pub(crate) fn local_mismatches(&self, stat: &SyntaxNode) -> Vec<(TextRange, String, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        let tags = stat_tags(inf.text, stat);
        // `---@class B` above `local b = a`: `b` is a `B`.
        let (class, tys) = match crate::luacats::own(&tags) {
            Some(crate::luacats::Own::Class(c)) => (tags.iter().any(|t| matches!(t, Tag::Class { name, generics, .. } if name == c && generics.is_empty())).then(|| c.to_string()), None),
            Some(crate::luacats::Own::Type(tys)) => (None, Some(tys.to_vec())),
            None => (None, None),
        };
        let Some(tys) = tys else {
            let Some(class) = class else { return out };
            let (Some(target), Some(value)) = (stat.children().find(|c| c.kind() == LOCAL_NAME), stat.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child())) else {
                return out;
            };
            // `setmetatable({}, { __index = a })`: what `a` is.
            let value = match setmetatable_index(inf, &value) {
                Some(index) => index,
                None => value,
            };
            if !inf.fixed_doc_local(&value) {
                return out;
            }
            let (want, got) = (name(&class), inf.expr_type(&value));
            // Only classes unrelated either way (`---@class Child: Parent` on a parent's value is left alone).
            if !inf.exhausted.get() && inf.cast(&got, &want, 0) == Some(false) && inf.cast(&want, &got, 0) == Some(false) {
                out.push((target.text_range(), crate::luacats::view(&got), crate::luacats::view(&want)));
            }
            return out;
        };
        let names: Vec<SyntaxNode> = stat.children().filter(|c| c.kind() == LOCAL_NAME).collect();
        let values: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST).map(|v| v.children().collect()).unwrap_or_default();
        for ((name, value), want) in names.iter().zip(&values).zip(&tys) {
            let plain = matches!(crate::util::type_kept(value).kind(), LITERAL_EXPR | FUNCTION_EXPR | CALL_EXPR | METHOD_CALL_EXPR | UNARY_EXPR) || inf.fixed_doc_local(value);
            if !plain && !self.doc_typed_value(value) {
                continue;
            }
            if is(want, "nil") || has_unknown(want) || mentions_any(want) {
                continue;
            }
            let found = if plain { self.value_mismatch(value, want) } else { self.doc_value_mismatch(value, want, false) };
            if let Some((got, want)) = found {
                out.push((name.text_range(), got, want));
            }
        }
        out
    }

    /// The type a doc comment declares for a local (`---@type`, `---@class`)
    /// or a parameter (`---@param`); None for a local typed by its value.
    /// A local or loop variable no code assigns again, whose value has a known
    /// type that no later write can widen (not a table, which may get fields,
    /// nor a function): its value's type stands as a doc's would
    /// (`for _, id in ipairs(ids)` with `ids: string[]`, `local n = count()`).
    fn settled_name(&self, d: usize) -> bool {
        let inf = &self.inf;
        if !matches!(inf.names.decls[d].kind, DeclKind::Local | DeclKind::ForVar) || inf.written_decls().contains(&d) {
            return false;
        }
        let t = non_nil(inf.decl_type(d));
        let members = inf.open_aliases(members_of(&t));
        !members.is_empty()
            && !has_unknown(&t)
            && !mentions_any(&t)
            && members.iter().all(|m| !table_like(m) && !matches!(m, T::Fun(_) | T::Tuple(_)) && !matches!(m, T::Name(n) if matches!(n.as_str(), "nil" | "table" | "function" | "userdata" | "thread")))
    }

    /// A local whose statement carries `---@type` or `---@class`.
    pub(crate) fn local_doc_typed(&self, d: usize) -> bool {
        let inf = &self.inf;
        inf.decl_stat(d).is_some_and(|st| stat_tags(inf.text, &st).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. })))
    }

    fn declared_local(&self, d: usize) -> Option<T> {
        let inf = &self.inf;
        let decl = &inf.names.decls[d];
        let tagged = match decl.kind {
            DeclKind::Local => inf.decl_stat(d).is_some_and(|st| stat_tags(inf.text, &st).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. }))),
            DeclKind::Param => true,
            _ => false,
        };
        let want = inf.decl_type(d);
        (tagged && !is(&want, "nil") && !has_unknown(&want) && !mentions_any(&want)).then_some(want)
    }

    /// The type of a field the class's own variable is given in this file
    /// (`---@class A local m = { x = 1 }`, `m.x = 1`): the union of the
    /// values, when each is a literal, constructor or function. A write on
    /// the variable itself is checked against its constructor alone.
    fn written_field(&self, class: &str, field: &str, object: &SyntaxNode) -> Option<T> {
        let globals = self.globals.get_or_init(|| self.global_classes_inner());
        let own = |o: &SyntaxNode| o.kind() == NAME_EXPR && o.first_token().is_some_and(|t| self.token_class(&t, globals).as_deref() == Some(class));
        let constructor_only = own(object);
        let key = (class.to_string(), field.to_string(), constructor_only);
        if let Some(known) = self.written.borrow().get(&key) {
            return known.clone();
        }
        let inf = &self.inf;
        let mut found: Vec<T> = Vec::new();
        let t = 'found: {
            for (ctor, v) in self.class_writes().get(class).and_then(|m| m.get(field)).into_iter().flatten() {
                if constructor_only && !ctor {
                    continue;
                }
                match v.as_ref().map(|v| (v.kind(), v)) {
                    Some((LITERAL_EXPR, v)) if v.first_token().is_some_and(|t| t.kind() == NIL_KW) => {}
                    Some((LITERAL_EXPR | TABLE_EXPR | FUNCTION_EXPR, v)) => found.push(inf.expr_type(v)),
                    _ => break 'found None,
                }
            }
            if found.is_empty() || found.iter().any(|t| has_unknown(t) || mentions_any(t)) {
                break 'found None;
            }
            Some(union(found.iter().map(widen).collect()))
        };
        self.written.borrow_mut().insert(key, t.clone());
        t
    }

    /// What the file writes on each class's fields, in order: entries of the
    /// constructor under `---@class C` (true) and `v.f = x` on a value `v` of
    /// the class (false; None when the statement has no value for it).
    fn class_writes(&self) -> &ClassWrites {
        self.class_writes.get_or_init(|| {
            let inf = &self.inf;
            let globals = self.globals.get_or_init(|| self.global_classes_inner());
            let mut out: ClassWrites = HashMap::default();
            for st in inf.root.descendants().filter(|s| matches!(s.kind(), LOCAL_STAT | ASSIGN_STAT)) {
                let values: Vec<SyntaxNode> = st.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                if let Some(class) = class_tag(inf.text, &st)
                    && let Some(table) = values.first().filter(|v| v.kind() == TABLE_EXPR)
                {
                    for f in table.children().filter(|f| f.kind() == FIELD_NAMED) {
                        if let Some(name) = f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME)
                            && let Some(v) = f.first_child()
                        {
                            out.entry(class.clone()).or_default().entry(name.text().to_string()).or_default().push((true, Some(v)));
                        }
                    }
                }
                if st.kind() != ASSIGN_STAT {
                    continue;
                }
                let vars: Vec<SyntaxNode> = st.children().find(|c| c.kind() == VAR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                for (i, var) in vars.iter().enumerate() {
                    if var.kind() == INDEX_EXPR
                        && let Some(field) = crate::lint::field_name(var)
                        && let Some(o) = var.first_child().filter(|o| o.kind() == NAME_EXPR)
                        && let Some(class) = o.first_token().and_then(|t| self.token_class(&t, globals))
                    {
                        out.entry(class).or_default().entry(field.text().to_string()).or_default().push((false, values.get(i).cloned()));
                    }
                }
            }
            out
        })
    }

    /// The type a `---@type` comment gives a field of a class of this file where
    /// it is written (`---@type integer` above `m.x = 1`, `m` a value of `class`).
    fn typed_field(&self, class: &str, field: &str) -> Option<T> {
        let inf = &self.inf;
        if !inf.classes.contains_key(class) {
            return None;
        }
        self.typed_fields().get(field)?.iter().find_map(|(object, ty)| (non_nil(inf.expr_type(object)) == T::Name(class.to_string())).then(|| ty.clone()))
    }

    /// The type a `---@type` or a cast declares for a field of a table that
    /// is no class, written elsewhere (`L.list = {} as Item[]`, `---@type T`
    /// above `G.list = {}`): of the same local or global in this file (not
    /// the statement `stat` itself), else for a global what another file of
    /// the resource declares (`Infer::declared_fields`).
    fn declared_field_type(&self, var: &SyntaxNode, stat: &SyntaxNode) -> Option<T> {
        let inf = &self.inf;
        let object = var.first_child().filter(|o| o.kind() == NAME_EXPR)?;
        let field = crate::lint::field_name(var)?;
        let target = inf.ref_at(object.first_token()?.text_range())?.target;
        let same = |o: &SyntaxNode| {
            o.kind() == NAME_EXPR
                && o.first_token().and_then(|t| inf.ref_at(t.text_range())).map(|r| r.target) == Some(target)
                && (target != Target::Global || inf.text[o.text_range()] == inf.text[object.text_range()])
                && o.ancestors().find(|a| a.kind() == ASSIGN_STAT).as_ref() != Some(stat)
        };
        // A write with its own `---@type` or cast declares the field itself.
        if self.typed_fields().get(field.text()).is_some_and(|ws| ws.iter().any(|(o, _)| o.ancestors().find(|a| a.kind() == ASSIGN_STAT).as_ref() == Some(stat))) {
            return None;
        }
        if let Some(t) = self.typed_fields().get(field.text()).and_then(|ws| ws.iter().find(|(o, _)| same(o))).map(|(_, t)| t.clone()) {
            return Some(t);
        }
        let path = global_field_path(inf.text, inf.names, var)?;
        inf.declared_fields.contains(&path).then(|| inf.ext_globals.get(&path).cloned()).flatten()
    }

    /// The fields a `---@type` or a cast types where they are written
    /// (`---@type integer` above `m.x = 1`, `m.x = v as T`), by field name:
    /// the object written on and the type.
    fn typed_fields(&self) -> &HashMap<String, Vec<(SyntaxNode, T)>> {
        let inf = &self.inf;
        inf.typed_fields.get_or_init(|| {
            let mut out: HashMap<String, Vec<(SyntaxNode, T)>> = HashMap::default();
            for stat in inf.root.descendants().filter(|n| n.kind() == ASSIGN_STAT) {
                // `.tlua`: `M.f = v as T` declares it as a `---@type` does.
                let cast = stat.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()).filter(|v| v.kind() == CAST_EXPR);
                // Only statements that start with a comment carry a `---@type`.
                if cast.is_none() && stat.first_token().is_none_or(|t| t.kind() != COMMENT) {
                    continue;
                }
                let Some(var) = stat.children().find(|c| c.kind() == VAR_LIST).and_then(|v| v.first_child()) else { continue };
                let (Some(f), Some(object)) = (crate::lint::field_name(&var).filter(|_| var.kind() == INDEX_EXPR), var.first_child()) else { continue };
                let tagged = stat_tags(inf.text, &stat).into_iter().find_map(|t| match t {
                    Tag::Type { tys } => tys.into_iter().next(),
                    _ => None,
                });
                // The cast's type as the value reads (`as const`: its literal).
                let ty = tagged.or_else(|| cast.map(|v| inf.expr_type(&v)).filter(|t| !has_unknown(t)));
                if let Some(ty) = ty {
                    out.entry(f.text().to_string()).or_default().push((object, ty));
                }
            }
            out
        })
    }

    /// The entries of a table constructor whose value surely does not fit the
    /// type the constructor is declared with (`---@type T[]`, a `---@field`,
    /// `{ x: T, [1]: U }`): (where, its type, the declared one). `{ v }` is
    /// `[1] = v`; the values checked are those of `assign_mismatches`.
    pub(crate) fn field_mismatches(&self, table: &SyntaxNode) -> Vec<(TextRange, String, String)> {
        if self.inf.nui_reply_value(table) {
            return Vec::new();
        }
        match self.inf.expected_type(table) {
            Some(outer) => self.field_mismatches_against(table, &outer),
            None => Vec::new(),
        }
    }

    /// The table constructor a sent value is: the value itself, or a local
    /// set to one that nothing else reads, writes or fills and no doc types
    /// (`local data = { ... }` then `send(data)`; a `---@type` local is
    /// checked by its type).
    pub(crate) fn sent_constructor(&self, e: &SyntaxNode) -> Option<SyntaxNode> {
        let inf = &self.inf;
        if e.kind() == TABLE_EXPR {
            return Some(e.clone());
        }
        let tok = e.first_token().filter(|_| e.kind() == NAME_EXPR)?;
        let Target::Decl(d) = inf.ref_at(tok.text_range())?.target else { return None };
        if inf.decl_stat(d).is_some_and(|st| stat_tags(inf.text, &st).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. }))) {
            return None;
        }
        // `---@cast data T` types it too.
        let cast = |t: &SyntaxToken| t.kind() == COMMENT && t.text().trim_start_matches('-').trim_start().strip_prefix("@cast").and_then(|r| r.split_whitespace().next()) == Some(tok.text());
        if inf.text.contains("@cast") && inf.root.descendants_with_tokens().filter_map(|x| x.into_token()).any(|t| cast(&t)) {
            return None;
        }
        let mut refs = inf.names.refs.iter().filter(|r| r.target == Target::Decl(d));
        let only = refs.next().filter(|r| r.range == tok.text_range() && r.access == crate::names::Access::Read)?;
        (refs.next().is_none() && only.range == tok.text_range()).then(|| inf.constructor(e))?
    }

    /// `field_mismatches` against a type the constructor is sent as (an
    /// event handler's `---@param`, the data a NUI page reads).
    pub(crate) fn field_mismatches_against(&self, table: &SyntaxNode, outer: &T) -> Vec<(TextRange, String, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        if inf.exhausted.get() {
            return out;
        }
        let outer = outer.clone();
        if has_unknown(&outer) || mentions_any(&outer) {
            return out;
        }
        let mut pos = 0i64;
        for field in table.children() {
            let tokens: Vec<SyntaxToken> = field.children_with_tokens().filter_map(|x| x.into_token()).collect();
            let (key, value, at) = match field.kind() {
                FIELD_POS => {
                    pos += 1;
                    let Some(v) = field.first_child() else { continue };
                    let at = v.text_range();
                    (Key::Index(T::Int(pos)), v, at)
                }
                FIELD_NAMED => {
                    let (Some(k), Some(v)) = (tokens.iter().find(|t| t.kind() == NAME), field.first_child()) else { continue };
                    (Key::Name(k.text().to_string()), v, k.text_range())
                }
                FIELD_INDEXED => {
                    let nodes: Vec<SyntaxNode> = field.children().collect();
                    let (Some(k), Some(v)) = (nodes.first(), nodes.get(1)) else { continue };
                    let (Some(open), Some(close)) = (tokens.iter().find(|t| t.kind() == L_BRACK), tokens.iter().find(|t| t.kind() == R_BRACK)) else { continue };
                    let lit = k.first_token().filter(|_| k.kind() == LITERAL_EXPR);
                    let key = match lit.as_ref().map(|t| (t.kind(), t.text())) {
                        Some((NUMBER, n)) => match n.parse::<i64>() {
                            Ok(i) => Key::Index(T::Int(i)),
                            Err(_) => continue,
                        },
                        Some((STRING, s)) => match crate::util::unquote(s) {
                            Some(s) if crate::names::is_name(s) => Key::Name(s.to_string()),
                            _ => continue,
                        },
                        Some(_) => continue,
                        None => Key::Index(inf.expr_type(k)),
                    };
                    (key, v.clone(), TextRange::new(open.text_range().start(), close.text_range().end()))
                }
                _ => continue,
            };
            // As an assignment weighs it: a parameter, local or field a doc
            // types only when no member of its type fits.
            let how = self.weighed(&value);
            if how == Weighed::Not {
                continue;
            }
            let Some(want) = inf.member_of_type(&outer, &key) else { continue };
            if is(&want, "nil") || has_unknown(&want) || mentions_any(&want) {
                continue;
            }
            let drop_nil = field.kind() == FIELD_POS;
            let found = match how {
                Weighed::Plain => self.value_mismatch_in(&value, &want, drop_nil),
                Weighed::Doc => self.doc_value_mismatch(&value, &want, drop_nil),
                Weighed::Inferred | Weighed::Not => self.inferred_value_mismatch(&value, &want, drop_nil),
            };
            if let Some((got, want)) = found {
                out.push((at, got, want));
            }
        }
        out
    }

    /// The table constructors inside a constructor sent as `outer` (`{ a =
    /// { ... } }`, the entries of `{ { ... } }`), each with the type its
    /// field takes there and its key as shown (`a`, `[2]`).
    pub(crate) fn nested_against(&self, table: &SyntaxNode, outer: &T) -> Vec<(SyntaxNode, T, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        if inf.exhausted.get() {
            return out;
        }
        let mut pos = 0i64;
        for field in table.children() {
            let (key, value, shown) = match field.kind() {
                FIELD_POS => {
                    pos += 1;
                    let Some(v) = field.first_child() else { continue };
                    (Key::Index(T::Int(pos)), v, format!("[{pos}]"))
                }
                FIELD_NAMED => {
                    let (Some(k), Some(v)) = (field.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME), field.first_child()) else { continue };
                    (Key::Name(k.text().to_string()), v, k.text().to_string())
                }
                _ => continue,
            };
            // `{} --[[@as T]]`: typed by its writer, not by the field.
            if inf.cast_after(&value).is_some() {
                continue;
            }
            let value = crate::util::type_kept(&value);
            if value.kind() != TABLE_EXPR {
                continue;
            }
            let Some(want) = inf.member_of_type(outer, &key).map(non_nil) else { continue };
            if is(&want, "nil") || has_unknown(&want) || mentions_any(&want) {
                continue;
            }
            out.push((value, want, shown));
        }
        out
    }

    /// The fields of a constructor sent as `outer` that `table_sent` does not
    /// weigh: the type wants something there, and the value is one whose type
    /// is not settled (a parameter no doc types, a call of unknown result) or
    /// one `field_mismatches_against` passes over (a local written again, an
    /// operator, a field no doc types).
    /// Tables inside are walked. (where, the field's path from `path`, the
    /// type wanted, whether the value's type is settled).
    pub(crate) fn unchecked_against(&self, table: &SyntaxNode, outer: &T, path: &str, out: &mut Vec<(TextRange, String, String, bool)>) {
        let inf = &self.inf;
        if inf.exhausted.get() || has_unknown(outer) || mentions_any(outer) {
            return;
        }
        let mut pos = 0i64;
        for field in table.children() {
            let (key, value, at, shown) = match field.kind() {
                FIELD_POS => {
                    pos += 1;
                    let Some(v) = field.first_child() else { continue };
                    (Key::Index(T::Int(pos)), v.clone(), v.text_range(), format!("{}[{pos}]", path.trim_end_matches('.')))
                }
                FIELD_NAMED => {
                    let (Some(k), Some(v)) = (field.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME), field.first_child()) else { continue };
                    (Key::Name(k.text().to_string()), v, k.text_range(), format!("{path}{}", k.text()))
                }
                _ => continue,
            };
            let Some(want) = inf.member_of_type(outer, &key).map(non_nil) else { continue };
            if is(&want, "nil") || has_unknown(&want) || mentions_any(&want) || inf.cast_after(&value).is_some() {
                continue;
            }
            let kept = crate::util::type_kept(&value);
            if kept.kind() == TABLE_EXPR {
                self.unchecked_against(&kept, &want, &format!("{shown}."), out);
                continue;
            }
            if matches!(kept.kind(), LITERAL_EXPR | FUNCTION_EXPR) {
                continue;
            }
            let judged = self.weighed(&value) != Weighed::Not;
            let settled = self.settled(&value);
            if !judged || !settled {
                out.push((at, shown, crate::luacats::view(&want), settled));
            }
        }
    }

    /// Whether a value's type is known here: not unknown, not `any`.
    pub(crate) fn settled(&self, e: &SyntaxNode) -> bool {
        let t = non_nil(self.inf.expr_type(e));
        !self.inf.exhausted.get() && !has_unknown(&t) && !mentions_any(&t)
    }

    /// Whether a type says what it wants: not unknown, not `any`.
    pub(crate) fn concrete(t: &T) -> bool {
        !has_unknown(t) && !mentions_any(t)
    }

    /// The `---@return` lines of the function of this file a plain call
    /// reaches; None without them, or with `---@overload` / `---@generic`.
    pub(crate) fn call_doc_returns(&self, call: &SyntaxNode) -> Option<Vec<crate::luacats::FunRet>> {
        let inf = &self.inf;
        if call.kind() != CALL_EXPR {
            return None;
        }
        let body = inf.function_body(&call.first_child()?)?;
        let tags = stat_tags(inf.text, &inf.doc_stat_of(&body)?);
        if tags.iter().any(|t| matches!(t, Tag::Overload(..) | Tag::Generic { .. })) {
            return None;
        }
        let rets: Vec<crate::luacats::FunRet> = tags
            .into_iter()
            .filter_map(|t| match t {
                Tag::Return { rets, .. } => Some(rets),
                _ => None,
            })
            .flatten()
            .collect();
        (!rets.is_empty()).then_some(rets)
    }

    /// Whether a declared type surely does not fit another: (both shown).
    pub(crate) fn type_mismatch(&self, got: &T, want: &T) -> Option<(String, String)> {
        let inf = &self.inf;
        if has_unknown(got) || has_unknown(want) || mentions_any(want) || inf.can_cast(got, want) != Some(false) || inf.exhausted.get() {
            return None;
        }
        Some((crate::luacats::view(got), crate::luacats::view(want)))
    }

    /// An argument of a call to a function of this file whose parameter type
    /// it surely does not fit: (the argument's type, the parameter's).
    pub(crate) fn param_mismatch(&self, arg: &SyntaxNode) -> Option<(String, String)> {
        let found = self.signature_param_mismatch(arg)?;
        // An `---@overload` of the function that takes it (LuaLS).
        let inf = &self.inf;
        let call = arg.parent()?.parent()?;
        let callee = call.first_child()?;
        let body = match call.kind() {
            CALL_EXPR => inf.function_body(&callee),
            _ => crate::api::method_name(&call).and_then(|m| inf.method_body(&callee, m.text())),
        };
        let i = arg.parent()?.children().position(|c| c == *arg)?;
        let got = inf.expr_type(arg);
        let taken = body.and_then(|b| inf.doc_stat_of(&b)).is_some_and(|st| {
            stat_tags(inf.text, &st).into_iter().any(|t| match t {
                // A `:` call passes the object as the overload's `self`.
                Tag::Overload(T::Fun(f)) => {
                    let skip = usize::from(call.kind() != CALL_EXPR && f.params.first().is_some_and(|p| p.name == "self"));
                    f.params.get(i + skip).is_some_and(|p| p.ty.as_ref().is_none_or(|w| inf.can_cast(&got, w) != Some(false)))
                }
                _ => false,
            })
        });
        (!taken).then_some(found)
    }

    fn signature_param_mismatch(&self, arg: &SyntaxNode) -> Option<(String, String)> {
        let inf = &self.inf;
        if inf.exhausted.get() {
            return None;
        }
        let call = arg.parent()?.parent()?;
        let mut callee = call.first_child()?;
        if inf.nui_handler_param(&callee) == Some(1) {
            return None;
        }
        // `pcall(f, a)`: `a` against `f`'s parameters (not `f` itself).
        if let Some((f, _, shift)) = pcall_target(inf.text, &call).filter(|_| matches!(inf.builtin(&callee).as_ref(), "pcall" | "xpcall")) {
            let at = arg.parent()?.children().position(|c| c == *arg)?;
            if at < shift {
                return None;
            }
            let own = inf.function_body(&f).is_some() || inf.file_functions().contains_key(&inf.text[f.text_range()].split_whitespace().collect::<String>());
            if !own && inf.pcall_funs(&call).is_none() {
                return None;
            }
            callee = f;
        }
        let pcalled = callee != call.first_child()?;
        let local = pcalled || match call.kind() {
            // A local function, or `function M.f()` / `function F()` of this
            // file, or one of the Lua library's (`math.floor`, `ipairs`).
            CALL_EXPR => {
                inf.function_body(&callee).is_some()
                    || {
                        let want: String = inf.text[callee.text_range()].split_whitespace().collect();
                        inf.file_functions().contains_key(&want)
                    }
                    || self.lua_library_function(&callee)
            }
            METHOD_CALL_EXPR => {
                callee.kind() == NAME_EXPR
                    && crate::api::method_name(&call).is_some_and(|m| inf.file_functions().contains_key(&format!("{}.{}", &inf.text[callee.text_range()], m.text())))
            }
            _ => false,
        };
        // A value a doc types as one function (`---@param cb fun(x: T)`,
        // `---@type fun(x: T)`): its parameters (LuaLS).
        let typed_fun = call.kind() == CALL_EXPR && !pcalled && matches!(non_nil(inf.fun_value_type(&callee)), T::Fun(_));
        // A documented function of another file counts as the file's own, and
        // a state bag's `:set` of a declared key.
        if !local && !typed_fun && inf.ext_funs(&call).is_none() && inf.declared_state_set(&call).is_none() && inf.declared_send(&call).is_none() {
            return self.class_call_mismatch(&call, &callee, arg);
        }
        let library = !pcalled && call.kind() == CALL_EXPR && self.lua_library_function(&callee);
        let mut want = if library {
            let args: Vec<SyntaxNode> = arg.parent()?.children().collect();
            inf.library_arg_type(&callee, &args, args.iter().position(|c| c == arg)?)?
        } else {
            inf.expected_type(arg)?
        };
        // `---@generic T: string|table` and `---@param x T`: the bound.
        if let T::Name(g) = &want {
            let body = match call.kind() {
                CALL_EXPR => inf.function_body(&callee),
                _ => crate::api::method_name(&call).and_then(|m| inf.method_body(&callee, m.text())),
            };
            let bound = body.and_then(|b| inf.doc_stat_of(&b)).and_then(|st| {
                stat_tags(inf.text, &st).into_iter().find_map(|t| match t {
                    Tag::Generic { names } => names.into_iter().find(|(n, _)| n == g).map(|(_, b)| b),
                    _ => None,
                })
            });
            match bound {
                Some(Some(b)) => want = b,
                Some(None) => return None,
                None => {}
            }
        }
        // A table constructor is none of an enum's table values.
        if arg.kind() == TABLE_EXPR
            && let T::Name(n) = &want
            && matches!(inf.aliases.get(n), Some(T::Generic(g, _)) if g == OPAQUE_ENUM)
        {
            return Some(("table".to_string(), n.clone()));
        }
        if let Some(found) = self.shape_mismatch(arg, &want) {
            return Some(found);
        }
        let mut got = inf.expr_type(arg);
        if let Some(lit) = literal_type(arg).filter(|_| inf.wants_literal(&want, 0)) {
            got = lit;
        }
        // A field read is not narrowed: its falsy members are left out (LuaLS).
        if arg.kind() == INDEX_EXPR {
            got = truthy(got);
        }
        // `math.ceil(os.date('%H'))`: Lua turns a string into the number a
        // library function takes. By default (LuaLS) a string counts as that
        // number unless it is a literal that is none (`math.floor('x')`);
        // `cfx.strict` asks for the `tonumber()`.
        let literal = &inf.text[arg.text_range()];
        let long = || {
            let eq = literal.strip_prefix('[')?.bytes().take_while(|&b| b == b'=').count();
            literal.get(eq + 2..literal.len().checked_sub(eq + 2)?)
        };
        let no_number = arg.kind() == LITERAL_EXPR && crate::util::unquote(literal).or_else(long).is_some_and(|v| !crate::util::lua_number(v));
        // What is checked; the message shows the argument's own type.
        let shown = if arg.kind() == INDEX_EXPR { truthy_shown(inf.expr_type(arg)) } else { got.clone() };
        if library
            && !inf.ts_strict.get()
            && !no_number
            && let Some(num) = members_of(&want).into_iter().find(|m| value_kind(m) == K::Num)
        {
            let coerce = |m: T| match &m {
                T::Str(v, _) if !crate::util::lua_number(v) => m,
                _ if value_kind(&m) == K::Str => num.clone(),
                _ => m,
            };
            got = union(members_of(&got).into_iter().map(coerce).collect());
        }
        // A documented function passed where a `fun(...)` is wanted: its
        // parameters and returns against that shape.
        if let T::Fun(wf) = non_nil(want.clone())
            && arg.kind() == NAME_EXPR
            && let Some(gf) = inf.function_body(arg).and_then(|b| self.documented_signature(&b))
        {
            let mismatch = !inf.exhausted.get() && self.callback_mismatch(&wf, &gf);
            return mismatch.then(|| (crate::luacats::view(&T::Fun(Box::new(gf))), crate::luacats::view(&non_nil(want))));
        }
        if inf.exhausted.get() || inf.can_cast(&got, &want) != Some(false) {
            return None;
        }
        Some((crate::luacats::view(&shown), crate::luacats::view(&want)))
    }

    /// A function's own doc as a `fun(...)` type: its parameters in order
    /// (untyped where no `---@param` names one) and `---@return`s. None
    /// without a `---@param` or `---@return`.
    fn documented_signature(&self, body: &SyntaxNode) -> Option<FunType> {
        let inf = &self.inf;
        // A `.tlua` function's inline types, also where no statement binds it
        // (`{ f = function(x: integer) end }`).
        let tags = crate::tlua::with_body(inf.doc_stat_of(body).map(|s| stat_tags(inf.text, &s)).unwrap_or_default(), body);
        if !tags.iter().any(|t| matches!(t, Tag::Param { .. } | Tag::Return { .. })) {
            return None;
        }
        let mut params = Vec::new();
        for p in body.children().filter(|c| c.kind() == PARAM_LIST).flat_map(|l| l.children().filter(|p| p.kind() == PARAM).collect::<Vec<_>>()) {
            let tok = p.first_token()?;
            let n = if tok.kind() == DOT3 { "...".to_string() } else { tok.text().to_string() };
            let (ty, optional) = tags
                .iter()
                .find_map(|t| match t {
                    Tag::Param { name, optional, ty, .. } if *name == n => Some((ty.clone(), *optional)),
                    _ => None,
                })
                .unwrap_or((None, false));
            params.push(crate::luacats::FunParam { name: n, ty, optional });
        }
        let rets = tags
            .into_iter()
            .filter_map(|t| match t {
                Tag::Return { rets, .. } => Some(rets),
                _ => None,
            })
            .flatten()
            .collect();
        Some(FunType { params, rets, is_async: false })
    }

    /// A callback `got` that surely does not fit the function type `want`:
    /// a parameter not taking what `want` passes there, a parameter it
    /// requires that `want` never passes, or a return `want` cannot use.
    fn callback_mismatch(&self, want: &FunType, got: &FunType) -> bool {
        if got.params.first().is_some_and(|p| p.name == "self") || want.params.first().is_some_and(|p| p.name == "self") {
            return false;
        }
        self.fun_mismatch(want, got)
    }

    /// `callback_mismatch` without its `self` guard: the parameters in the
    /// order given.
    fn fun_mismatch(&self, want: &FunType, got: &FunType) -> bool {
        let inf = &self.inf;
        let known = |t: &T| !has_unknown(t) && !mentions_any(t) && !matches!(t, T::Name(n) if n.len() == 1);
        let open = want.params.iter().any(|p| p.name == "...");
        for (i, gp) in got.params.iter().enumerate() {
            if gp.name == "..." {
                break;
            }
            match want.params.get(i) {
                Some(wp) if wp.name == "..." => break,
                Some(wp) => {
                    if let (Some(e), Some(p)) = (&wp.ty, &gp.ty)
                        && known(e)
                        && known(p)
                    {
                        // `x?: T` takes nil too.
                        let p = if gp.optional && !maybe_nil(p) { T::Optional(Box::new(p.clone())) } else { p.clone() };
                        if inf.cast(e, &p, 0) == Some(false) {
                            return true;
                        }
                    }
                }
                // A parameter `want` never passes: nil there, which its type
                // must take.
                None if !open => {
                    if let Some(p) = &gp.ty
                        && !gp.optional
                        && known(p)
                        && !maybe_nil(p)
                    {
                        return true;
                    }
                }
                None => break,
            }
        }
        // A `void` return takes any (TypeScript: the value is ignored).
        want.rets.iter().zip(&got.rets).any(|(w, g)| known(&w.ty) && known(&g.ty) && !matches!(g.ty, T::Dots) && !matches!(w.ty, T::Dots) && !is(&w.ty, "void") && inf.cast(&g.ty, &w.ty, 0) == Some(false))
    }

    /// `function u() end` / `function h.f() end` writes a function where a
    /// `---@type` local or a class's `---@field` takes another type: as an
    /// assignment of a function value (`assign_mismatches`), (where, code,
    /// message). A global and a `:` method (`function C:__index()` over a
    /// `table` field) are left alone, as LuaLS.
    pub(crate) fn function_stat_mismatch(&self, n: &SyntaxNode) -> Option<(TextRange, &'static str, String)> {
        let inf = &self.inf;
        let fname = n.children().find(|c| c.kind() == FUNC_NAME)?;
        let parts: Vec<SyntaxToken> = fname.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
        let got = name("function");
        let fits = |want: &T| has_unknown(want) || mentions_any(want) || inf.can_cast(&got, want) != Some(false) || inf.exhausted.get();
        match parts.as_slice() {
            [one] => {
                let Some(Target::Decl(d)) = inf.ref_at(one.text_range()).map(|r| r.target) else { return None };
                // As `p = function() end`: in `.lua` a parameter typed only by
                // the `fun(...)` its function is passed as takes any value.
                if inf.names.decls[d].kind == DeclKind::Param
                    && !inf.tlua.get()
                    && inf.root.covering_element(inf.names.decls[d].range).into_token().filter(|tok| tok.kind() == NAME).is_some_and(|tok| inf.own_param_type(&tok).is_none())
                {
                    return None;
                }
                let want = self.declared_local(d)?;
                (!fits(&want)).then(|| (one.text_range(), "cast-local-type", format!("This variable is defined as type `{}`. Cannot convert its type to `function`.", crate::luacats::view(&want))))
            }
            [object, field] if !fname.children_with_tokens().any(|e| e.kind() == COLON) => {
                let class = match inf.ref_at(object.text_range()).map(|r| r.target) {
                    Some(Target::Decl(d)) => non_nil(inf.decl_type(d)),
                    _ => return None,
                };
                let T::Name(class) = class else { return None };
                let want = self.class_field_type(&class, field.text())?;
                (!fits(&want)).then(|| (fname.text_range(), "assign-type-mismatch", format!("Cannot assign `function` to `{}`.", crate::luacats::view(&want))))
            }
            _ => None,
        }
    }

    /// A function whose own types (`: T`, `---@param`, `---@return`) do not
    /// fit the `fun(...)` its place gives, TypeScript's check of a function
    /// value against its target: `function A:m(x: integer)` against the
    /// `---@field` / interface member `m: fun(self: A, x: string)` (of `A` or
    /// a parent), a `function` value against the `fun` of the local, field,
    /// table field or parameter it is written to. A parameter not taking
    /// what the target passes, one it requires that the target never passes,
    /// a return the target cannot use (`callback_mismatch`). Under the
    /// `.tlua` strict profile and `cfx.strict` (LuaLS checks none of them).
    /// (where, the function's type, the target's), `self` left out of both
    /// for a `:` method.
    pub(crate) fn signature_mismatch(&self, n: &SyntaxNode) -> Option<(TextRange, String, String)> {
        let inf = &self.inf;
        if !(inf.tlua.get() || inf.ts_strict.get()) || inf.exhausted.get() {
            return None;
        }
        let body = n.children().find(|c| c.kind() == FUNC_BODY)?;
        let mut got = self.documented_signature(&body)?;
        let (want, colon, range) = match n.kind() {
            FUNCTION_EXPR => (inf.expected_type(n).map(non_nil).and_then(one_fun)?, false, n.first_token()?.text_range()),
            FUNCTION_STAT => {
                let fname = n.children().find(|c| c.kind() == FUNC_NAME)?;
                let parts: Vec<SyntaxToken> = fname.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
                let [object, method] = parts.as_slice() else { return None };
                let class = match inf.ref_at(object.text_range()).map(|r| r.target) {
                    Some(Target::Decl(d)) => non_nil(inf.decl_type(d)),
                    _ => name(object.text()),
                };
                let T::Name(_) = class else { return None };
                let want = inf.member_of_type(&class, &Key::Name(method.text().to_string())).map(non_nil).and_then(one_fun)?;
                (want, fname.children_with_tokens().any(|e| e.kind() == COLON), fname.text_range())
            }
            _ => return None,
        };
        let mut want = *want;
        let is_self = |f: &FunType| f.params.first().is_some_and(|p| p.name == "self");
        if colon {
            // `obj:m(x)` passes `obj` first: a member without `self` is
            // another shape.
            if !is_self(&want) {
                return None;
            }
            want.params.remove(0);
        } else if is_self(&want) && is_self(&got) {
            want.params.remove(0);
            got.params.remove(0);
        }
        self.fun_mismatch(&want, &got)
            .then(|| (range, crate::luacats::view(&T::Fun(Box::new(got))), crate::luacats::view(&T::Fun(Box::new(want)))))
    }

    /// `local c: Api = Mod` (`.tlua`, `cfx.strict`): `Mod` a local table no
    /// code assigns again, whose fields the file writes by name only (its
    /// constructor, `Mod.f = v`, `function Mod.f()`), given where an
    /// `interface` (or `(exact)` class) is expected: its fields against the
    /// type's, as TypeScript checks a value's shape. (The value's range, the
    /// code, the message.)
    pub(crate) fn module_shape_mismatches(&self, stat: &SyntaxNode) -> Vec<(TextRange, &'static str, String)> {
        let inf = &self.inf;
        let mut out = Vec::new();
        if !(inf.tlua.get() || inf.ts_strict.get()) || inf.exhausted.get() {
            return out;
        }
        let values = stat.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().filter(|v| v.kind() == NAME_EXPR).collect::<Vec<_>>()).unwrap_or_default();
        for value in values {
            let Some(T::Name(class)) = inf.expected_type(&value).map(non_nil) else { continue };
            if !inf.declared_class(&class).is_some_and(|d| d.exact) {
                continue;
            }
            let Some(fields) = self.module_fields(&value) else { continue };
            let given: Vec<String> = fields.iter().map(|(n, _)| n.clone()).collect();
            if let Some(missing) = self.class_missing(&class, &given).filter(|m| !m.is_empty()) {
                let list = missing.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join(", ");
                out.push((value.text_range(), "missing-fields", format!("Missing required fields in type `{class}`: {list}")));
            }
            let own = &inf.text[value.text_range()];
            for (field, node) in &fields {
                let Some(member) = inf.member_of_type(&name(&class), &Key::Name(field.clone())).map(non_nil) else { continue };
                let body = match node.kind() {
                    FUNC_BODY => Some(node.clone()),
                    FUNCTION_EXPR | NAME_EXPR => inf.function_body(node),
                    _ => None,
                };
                let found = match (body, one_fun(member.clone())) {
                    (Some(body), Some(want)) => {
                        let Some(mut got) = self.documented_signature(&body) else { continue };
                        let mut want = *want;
                        let is_self = |f: &FunType| f.params.first().is_some_and(|p| p.name == "self");
                        // `function Mod:f()` takes the object first: a member
                        // without `self` is another shape.
                        let colon = body.parent().and_then(|s| s.children().find(|c| c.kind() == FUNC_NAME)).is_some_and(|n| n.children_with_tokens().any(|e| e.kind() == COLON));
                        if colon {
                            if !is_self(&want) {
                                continue;
                            }
                            want.params.remove(0);
                        } else if is_self(&want) && is_self(&got) {
                            want.params.remove(0);
                            got.params.remove(0);
                        }
                        self.fun_mismatch(&want, &got).then(|| (crate::luacats::view(&T::Fun(Box::new(got))), crate::luacats::view(&T::Fun(Box::new(want)))))
                    }
                    (None, _) if node.kind() != FUNC_BODY => {
                        let got = inf.expr_type(node);
                        (!has_unknown(&got) && !mentions_any(&got) && inf.can_cast(&got, &member) == Some(false)).then(|| (crate::luacats::view(&got), crate::luacats::view(&member)))
                    }
                    _ => None,
                };
                if let Some((got, want)) = found {
                    out.push((value.text_range(), "assign-type-mismatch", format!("Cannot assign `{own}` to `{class}`: its `{field}` is `{got}`, not `{want}`.")));
                }
            }
        }
        out
    }

    /// The fields a local table no code assigns again gets, each with its value
    /// (a `function M.f()`'s body): its constructor's named fields, `M.f = v`
    /// and `function M.f()`. None when another key or a computed one is
    /// written, or when the table is passed to a call, which may give it fields
    /// or a metatable (`setmetatable(M, { __index = Base })`, `fill(M)`).
    fn module_fields(&self, value: &SyntaxNode) -> Option<Vec<(String, SyntaxNode)>> {
        let inf = &self.inf;
        let Target::Decl(d) = inf.ref_at(value.first_token()?.text_range())?.target else { return None };
        if inf.names.decls[d].kind != DeclKind::Local || inf.written_decls().contains(&d) {
            return None;
        }
        let table = inf.local_value(value).filter(|t| t.kind() == TABLE_EXPR)?;
        let mut out: Vec<(String, SyntaxNode)> = Vec::new();
        for f in table.children() {
            if f.kind() != FIELD_NAMED {
                return None;
            }
            let n = f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME)?;
            out.push((n.text().to_string(), f.children().last()?));
        }
        for r in inf.names.refs.iter().filter(|r| r.target == Target::Decl(d)) {
            let n = crate::util::token_at(&inf.root, r.range.start()).and_then(|t| t.parent())?;
            if n.parent().is_some_and(|a| a.kind() == ARG_LIST) {
                return None;
            }
            if n.kind() == FUNC_NAME {
                let field = n.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).nth(1)?;
                out.push((field.text().to_string(), n.parent()?.children().find(|c| c.kind() == FUNC_BODY)?));
                continue;
            }
            let Some(var) = n.parent().filter(|i| i.kind() == INDEX_EXPR && i.parent().is_some_and(|l| l.kind() == VAR_LIST)) else { continue };
            let field = crate::lint::field_name(&var)?;
            let i = var.parent()?.children().position(|c| c == var)?;
            let v = var.parent()?.parent()?.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i)?;
            out.push((field.text().to_string(), v));
        }
        Some(out)
    }

    /// `{ clip = Clip }` where the constructor's type asks for one `fun(...)`
    /// there: the function `Clip` names against it, as a function written in
    /// its place is (`signature_mismatch`).
    pub(crate) fn named_function_mismatch(&self, e: &SyntaxNode) -> Option<(TextRange, String, String)> {
        let inf = &self.inf;
        if !(inf.tlua.get() || inf.ts_strict.get()) || inf.exhausted.get() || !e.parent().is_some_and(|p| matches!(p.kind(), FIELD_NAMED | FIELD_INDEXED | FIELD_POS)) {
            return None;
        }
        let body = inf.function_body(e)?;
        let mut got = self.documented_signature(&body)?;
        let mut want = *inf.expected_type(e).map(non_nil).and_then(one_fun)?;
        let is_self = |f: &FunType| f.params.first().is_some_and(|p| p.name == "self");
        if is_self(&want) && is_self(&got) {
            want.params.remove(0);
            got.params.remove(0);
        }
        self.fun_mismatch(&want, &got)
            .then(|| (e.text_range(), crate::luacats::view(&T::Fun(Box::new(got))), crate::luacats::view(&T::Fun(Box::new(want)))))
    }

    /// `C(x)` on a local `---@class C` with `---@overload fun(x: T): C`: an
    /// argument no overload takes.
    fn class_call_mismatch(&self, call: &SyntaxNode, callee: &SyntaxNode, arg: &SyntaxNode) -> Option<(String, String)> {
        let inf = &self.inf;
        if call.kind() != CALL_EXPR || callee.kind() != NAME_EXPR {
            return None;
        }
        let Target::Decl(d) = inf.ref_at(callee.first_token()?.text_range())?.target else { return None };
        let tags = stat_tags(inf.text, &inf.decl_stat(d)?);
        if !tags.iter().any(|t| matches!(t, Tag::Class { .. })) {
            return None;
        }
        let i = arg.parent()?.children().position(|c| c == *arg)?;
        let wants: Vec<T> = tags
            .into_iter()
            .filter_map(|t| match t {
                Tag::Overload(T::Fun(f)) => Some(f.params.get(i).map(|p| p.ty.clone())),
                _ => None,
            })
            .collect::<Option<Vec<Option<T>>>>()?
            .into_iter()
            .collect::<Option<Vec<T>>>()?;
        let got = inf.expr_type(arg);
        let first = wants.first()?.clone();
        for w in &wants {
            if has_unknown(w) || mentions_any(w) || inf.can_cast(&got, w) != Some(false) {
                return None;
            }
        }
        (!inf.exhausted.get()).then(|| (crate::luacats::view(&got), crate::luacats::view(&first)))
    }

    /// `C:f()` on `function C.f(a)` of this file: the object is passed as `a`,
    /// and does not fit its `---@param`: (the `:`, its type, the parameter's).
    pub(crate) fn self_mismatch(&self, call: &SyntaxNode) -> Option<(TextRange, String, String)> {
        let inf = &self.inf;
        let object = call.first_child()?;
        let m = crate::api::method_name(call)?;
        let body = inf.method_body(&object, m.text())?;
        if !inf.dot_defined(&body) {
            return None;
        }
        let want = inf.body_info(&body).params.first().cloned().flatten()?;
        let colon = call.children_with_tokens().find(|e| e.kind() == COLON)?.text_range();
        let got = inf.expr_type(&object);
        if has_unknown(&want) || mentions_any(&want) || inf.exhausted.get() || inf.cast(&got, &want, 0) != Some(false) {
            return None;
        }
        Some((colon, crate::luacats::view(&got), crate::luacats::view(&want)))
    }

    /// `---@cast x T` on a local whose doc comment declares its type, when `T`
    /// does not fit that type: (declared, `T`).
    pub(crate) fn cast_mismatch(&self, d: usize, ty: &T) -> Option<(String, String)> {
        let inf = &self.inf;
        let decl = &inf.names.decls[d];
        let declared = match decl.kind {
            DeclKind::Local => inf.decl_stat(d).is_some_and(|st| stat_tags(inf.text, &st).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. }))),
            DeclKind::Param => true,
            _ => false,
        };
        if !declared {
            return None;
        }
        let def = inf.decl_type(d);
        if has_unknown(&def) || mentions_any(&def) || is(&def, "any") {
            return None;
        }
        // As LuaLS's `canCastType`: `T` must fit the declared type (a subclass,
        // one member of a union); nil is not checked.
        let fails = inf.cast(ty, &def, 0) == Some(false);
        (!inf.exhausted.get() && fails).then(|| (crate::luacats::view(&def), crate::luacats::view(ty)))
    }

    /// no-unknown: a local whose type nothing tells (`unknown`, not `any`).
    pub(crate) fn unknown_decl(&self, d: usize) -> bool {
        let t = self.inf.decl_type(d);
        !self.inf.exhausted.get() && is(&t, "unknown")
    }

    /// A local's type; `None` when it is not known.
    pub fn decl(&self, d: usize) -> Option<String> {
        let t = self.inf.decl_type(d);
        (!is(&t, "unknown") && !is(&t, "any")).then(|| crate::luacats::view(&t))
    }
}

/// The alias of an `---@enum` whose values are not literals.
const OPAQUE_ENUM: &str = "<enum>";

/// `---@enum A` on a table of literal values: `A` is one of the values
/// (`---@enum(key) A`: one of the keys). An enum with any other value is left
/// out (its type is not known).
/// The `---@alias` and `---@enum` types a file declares, sorted by name.
pub(crate) fn file_aliases(root: &SyntaxNode, text: &str) -> Vec<(String, T)> {
    let own: Vec<(String, T)> = if text.contains("type") { crate::tlua::type_aliases(root).into_iter().map(|(n, _, t)| (n, t)).collect() } else { Vec::new() };
    if own.is_empty() && !text.contains("@alias") && !text.contains("@enum") {
        return Vec::new();
    }
    let mut out: Vec<(String, T)> = doc_aliases(text).0.into_iter().chain(enum_aliases(root, text)).chain(own).collect();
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
        let Some(table) = stat.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()).filter(|t| t.kind() == TABLE_EXPR) else { continue };
        let mut members = Vec::new();
        let mut known = true;
        for field in table.children() {
            let m = if key {
                match field.kind() {
                    FIELD_NAMED => field.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).map(|t| T::Str(t.text().to_string(), Default::default())),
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
            FIELD_NAMED => given.extend(field.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).map(|t| t.text().to_string())),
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
    let v = crate::util::erased_inner(&v);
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
        .find(|f| f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).is_some_and(|t| t.text() == "__index"))?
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
pub(crate) fn global_field_reads(parse: &Parse, text: &str, names: &Names, used: &[String], globals: &[(String, T)]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in parse.syntax().descendants().filter(|n| n.kind() == INDEX_EXPR) {
        let Some(p) = global_field_path(text, names, &e) else { continue };
        let root = p.split('.').next().unwrap_or_default();
        if used.iter().any(|u| u == root) && !globals.iter().any(|(g, t)| g == root && !matches!(t, T::Name(_))) && !out.contains(&p) {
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
        STRING => crate::util::unquote(t.text()).filter(|_| !t.text().contains('\\')).map(|s| T::Str(s.to_string(), Default::default())),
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
            t.kind() == NUMBER && !s.starts_with("0x") && !s.starts_with("0X") && s.parse::<f64>().is_ok_and(|v| v.fract() != 0.0)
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
            rowan::NodeOrToken::Token(t) if t.kind() == WHITESPACE && t.text().matches('\n').count() > 1 => lines.clear(),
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
    // `.tlua`: the statement's inline types.
    crate::tlua::merge(out, n)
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

impl<'a> Infer<'a> {
    /// A new flow budget for the next read or check; none once `FLOW_TOTAL`
    /// is spent (then the answer is false: stop).
    fn fresh_flow(&self) -> bool {
        if self.flow_total.get() == 0 {
            self.exhausted.set(true);
            return false;
        }
        self.flow_budget.set(FLOW_BUDGET);
        self.exhausted.set(false);
        true
    }

    /// The item a whole-file check is on, each with its own budget: what the
    /// one before gave is dropped if its budget ran out (its answers may miss
    /// a narrowing), and the place noted for the `flow-budget` notice. False:
    /// the file's total is spent.
    fn next_item<X>(&self, out: &mut Vec<X>, item: &mut Option<(usize, TextRange)>, at: TextRange) -> bool {
        self.end_items(out, item.take());
        if !self.fresh_flow() {
            return false;
        }
        *item = Some((out.len(), at));
        true
    }

    fn end_items<X>(&self, out: &mut Vec<X>, item: Option<(usize, TextRange)>) {
        if let Some((mark, at)) = item
            && self.exhausted.get()
        {
            out.truncate(mark);
            self.gave_up(at);
        }
    }

    /// The first place a check was skipped for its budget.
    fn gave_up(&self, at: TextRange) {
        if self.skipped_at.get().is_none() {
            self.skipped_at.set(Some(at));
        }
    }

    fn new(root: SyntaxNode, names: &'a Names, text: &'a str) -> Infer<'a> {
        // A class declared in several blocks of the file is one class.
        let mut classes: HashMap<String, crate::api::ClassDef> = HashMap::default();
        let interfaces = if text.contains("interface") { crate::tlua::interfaces(&root) } else { Vec::new() };
        for c in crate::api::doc_classes(text).into_iter().chain(interfaces) {
            match classes.get_mut(&c.name) {
                Some(have) => {
                    have.fields.extend(c.fields);
                    have.parents.extend(c.parents);
                    have.operators.extend(c.operators);
                    have.indexes.extend(c.indexes);
                    have.exact |= c.exact;
                    have.partial |= c.partial;
                    have.interface |= c.interface;
                }
                None => {
                    classes.insert(c.name.clone(), c);
                }
            }
        }
        let (mut aliases, mut alias_generics) = doc_aliases(text);
        aliases.extend(enum_aliases(&root, text));
        for (n, gens, t) in if text.contains("type") { crate::tlua::type_aliases(&root) } else { Vec::new() } {
            if !gens.is_empty() {
                alias_generics.insert(n.clone(), gens);
            }
            aliases.insert(n, t);
        }
        Infer { text, names, root, classes, ext_classes: HashMap::default(), ext_calls: HashMap::default(), decl_events: HashMap::default(), decl_nui: HashMap::default(), decl_states: HashMap::default(), decl_globals: HashMap::default(), ext_globals: HashMap::default(), declared_fields: Default::default(), globals_only_here: Default::default(), ext_imports: HashMap::default(), import_classes: Default::default(), sql_column: None, class_method: None, class_field: None, aliases, alias_generics, depth: Cell::new(0), flow_budget: Cell::new(FLOW_BUDGET),
            exhausted: Cell::new(false),
            flow_total: Cell::new(FLOW_TOTAL),
            skipped_at: Cell::new(None),
            functions: std::cell::OnceCell::new(),
            class_members: std::cell::OnceCell::new(),
            inline_types: std::cell::OnceCell::new(),
            path_writes: std::cell::OnceCell::new(), global_writes: Default::default(), global_marks: Default::default(), cast_names: Default::default(), yields: Default::default(),
            class_vars: std::cell::OnceCell::new(),
            written: std::cell::OnceCell::new(),
            reach: std::cell::OnceCell::new(),
            name_field_writes: std::cell::OnceCell::new(),
            table_writes: RefCell::default(),
            local_args: std::cell::OnceCell::new(),
            typed_fields: std::cell::OnceCell::new(),
            decl_stats: RefCell::default(),
            fits: RefCell::default(),
            fitting: RefCell::default(),
            fit_low: Cell::new(usize::MAX),
            fit_cut: Cell::new(false),
            strict_nil: Cell::new(false),
            special: RefCell::new(Vec::new()),
            expand_alias: Cell::new(true),
            first_value: Cell::new(false),
            infer_params: Cell::new(false),
            generic_args: Cell::new(false),
            class_globals: std::cell::OnceCell::new(),
            weak_union: Cell::new(false),
            number_to_integer: Cell::new(false),
            table_shape: Cell::new(false),
            unchecked_index: Cell::new(false),
            ts_strict: Cell::new(false),
            tlua: Cell::new(false),
            side: Cell::new(crate::manifest::FileSide::Unknown),
            bridge: Cell::new(crate::manifest::NativeBridge::Old),
            game: Cell::new(crate::library::Game::Gta5),
            widening: RefCell::new(Vec::new()),
            level: Cell::new(0),
            low: Cell::new(usize::MAX),
            open: RefCell::default(),
            provisional: RefCell::default(),
            decls: RefCell::default(),
            globals: RefCell::default(),
            bodies: RefCell::default(),
            pairs: RefCell::default(),
            exprs: RefCell::default(),
            scans: RefCell::default(),
            guesses: Cell::new(0),
            collecting: RefCell::default(),
        }
    }

    /// An answer given before it is known (see `guesses`).
    fn guess(&self) {
        self.guesses.set(self.guesses.get() + 1);
    }

    /// A memo answer met while it is still being worked out: what it gives
    /// now is not final for the answers worked out inside it.
    fn met_open(&self, key: &MemoKey) {
        self.guess();
        if let Some(&l) = self.open.borrow().get(key) {
            self.low.set(self.low.get().min(l));
        }
    }

    /// Starts working out the memo answer `key`: its level, and the `low`
    /// of the answer around it.
    fn open_memo(&self, key: MemoKey) -> (usize, usize) {
        let k = self.level.get() + 1;
        self.level.set(k);
        self.open.borrow_mut().insert(key, k);
        (k, self.low.replace(usize::MAX))
    }

    /// Ends the memo answer `key` opened at level `k`. One that met an
    /// answer around it still being worked out (`local mode = Load()`, with
    /// `Load` reading `mode` through `current()`: `current()` meets `mode`)
    /// is kept only until that answer is done; then it and the others kept
    /// for it are dropped, so a later read works them out with what is then
    /// known.
    fn close_memo(&self, key: &MemoKey, k: usize, saved: usize) {
        let met = self.low.get();
        self.open.borrow_mut().remove(key);
        self.level.set(k - 1);
        let fin = met >= k;
        if !fin {
            self.provisional.borrow_mut().push((met, key.clone()));
        }
        self.low.set(saved.min(if fin { usize::MAX } else { met }));
        // The answers kept while this one was worked out.
        let gone: Vec<MemoKey> = {
            let mut p = self.provisional.borrow_mut();
            let (drop, keep): (Vec<_>, Vec<_>) = p.drain(..).partition(|(l, _)| *l >= k);
            *p = keep;
            drop.into_iter().map(|(_, key)| key).collect()
        };
        for key in gone {
            match key {
                MemoKey::Decl(d) => _ = self.decls.borrow_mut().remove(&d),
                MemoKey::Global(g) => _ = self.globals.borrow_mut().remove(&g),
                MemoKey::Expr(e) => _ = self.exprs.borrow_mut().remove(&e),
                MemoKey::Body(b) => _ = self.bodies.borrow_mut().remove(&b),
                MemoKey::Pair(p) => _ = self.pairs.borrow_mut().remove(&p),
            }
        }
    }

    /// Runs `f` one level deeper, or gives `unknown` past the cap.
    fn deeper(&self, f: impl FnOnce() -> T) -> T {
        let d = self.depth.get();
        if d >= MAX_DEPTH {
            self.guess();
            return unknown();
        }
        self.depth.set(d + 1);
        let t = f();
        self.depth.set(d);
        t
    }

    fn decl_at(&self, r: TextRange) -> Option<usize> {
        self.names.decls.iter().position(|d| d.range == r && d.kind != DeclKind::SelfParam)
    }

    fn ref_at(&self, r: TextRange) -> Option<&crate::names::NameRef> {
        let i = self.names.refs.binary_search_by_key(&r.start(), |x| x.range.start()).ok()?;
        Some(&self.names.refs[i])
    }

    fn token_type(&self, tok: &SyntaxToken) -> Option<T> {
        let parent = tok.parent()?;
        if tok.kind() == FUNCTION_KW {
            if parent.kind() != FUNCTION_EXPR {
                return Some(name("function"));
            }
            // The `fun(...)` the place it is given to expects (LuaLS).
            if let Some(t @ T::Fun(_)) = self.expected_type(&parent).map(non_nil) {
                return Some(t);
            }
            return Some(self.expr_type(&parent));
        }
        // The `{` of a table given where a class is expected: that class.
        if tok.kind() == L_CURLY && parent.kind() == TABLE_EXPR {
            return self.expected_type(&parent).filter(|t| !has_unknown(t));
        }
        if tok.kind() != NAME {
            return None;
        }
        // A local `---@enum A` sits on: LuaLS shows it as `enum A`.
        if matches!(parent.kind(), LOCAL_NAME | NAME_EXPR)
            && let Some(d) = self.decl_at(tok.text_range()).or_else(|| match self.ref_at(tok.text_range())?.target {
                Target::Decl(d) => Some(d),
                Target::Global => None,
            })
            && let Some(e) = self.decl_stat(d).and_then(|st| {
                stat_tags(self.text, &st).into_iter().find_map(|t| match t {
                    Tag::Enum { name: n, .. } => Some(n),
                    _ => None,
                })
            })
        {
            return Some(name(&format!("enum {e}")));
        }
        Some(match parent.kind() {
            LOCAL_NAME | PARAM | NUMERIC_FOR_STAT | GENERIC_FOR_STAT => self.decl_type(self.decl_at(tok.text_range())?),
            LOCAL_FUNCTION_STAT | FUNC_NAME => self.function_name_type(&parent),
            NAME_EXPR => {
                let r = self.ref_at(tok.text_range());
                if let Some(r) = r.filter(|r| r.access == Access::Write) {
                    // `t = {}` with `---@type table<number, boolean>` on the local: a
                    // table written takes the declared type.
                    if let Target::Decl(d) = r.target
                        && self.write_value(&parent).is_some_and(|v| v.kind() == TABLE_EXPR)
                        && self.decl_stat(d).is_some_and(|st| stat_tags(self.text, &st).iter().any(|t| matches!(t, Tag::Type { .. })))
                    {
                        return Some(self.decl_type(d));
                    }
                    if let Some(v) = self.assigned_value(&parent) {
                        return Some(v);
                    }
                }
                self.expr_type(&parent)
            }
            INDEX_EXPR => {
                // `m.x = true` where the class declares `x`: the declared type.
                if self.assigned_value(&parent).is_some()
                    && let Some(object) = parent.first_child()
                    && let T::Name(c) = non_nil(self.expr_type(&object))
                    && let Some(f) = self.class_def(&c).and_then(|def| def.fields.iter().find(|f| f.name == tok.text()).cloned())
                {
                    return Some(f.ty);
                }
                if let Some(v) = self.assigned_value(&parent) {
                    // `mt.x = nil`: LuaLS shows the field as `unknown`.
                    return Some(if is(&v, "nil") { unknown() } else { v });
                }
                self.expr_type(&parent)
            }
            METHOD_CALL_EXPR => {
                let object = parent.first_child()?;
                let t = self.index_type(&object, &Key::Name(tok.text().to_string()));
                if is(&t, "unknown") { name("function") } else { t }
            }
            FIELD_NAMED => match parent.children().last() {
                Some(v) => self.expr_type(&v),
                // `{ x = , }` while typing: the field the table's place declares.
                None => parent
                    .parent()
                    .filter(|t| t.kind() == TABLE_EXPR)
                    .and_then(|t| self.expected_type(&t))
                    .and_then(|t| self.member_of_type(&t, &Key::Name(tok.text().to_string())))
                    .unwrap_or_else(unknown),
            },
            _ => return None,
        })
    }

    /// `function f()`, `function a.b()`, `local function f()`.
    fn function_name_type(&self, n: &SyntaxNode) -> T {
        let stat = if n.kind() == FUNC_NAME { n.parent() } else { Some(n.clone()) };
        if let Some(stat) = stat {
            for tag in stat_tags(self.text, &stat) {
                if let Tag::Type { tys } = tag
                    && let Some(t) = tys.into_iter().next()
                {
                    return t;
                }
            }
        }
        name("function")
    }

    /// The type a system's plugin gives `global.field` (`cache.serverId`):
    /// a value its code sets under a computed key, as its documentation gives it.
    fn system_field(&self, object: &SyntaxNode, field: &str) -> Option<T> {
        if object.kind() != NAME_EXPR || !object.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Global) {
            return None;
        }
        let path = format!("{}.{field}", &self.text[object.text_range()]);
        crate::plugins::ALL.iter().find_map(|p| p.global_field(&path))
    }

    /// The value written by the assignment whose target is `target`.
    /// A global whose type a doc gives: another file's (`ext_globals`) or a
    /// `---@type` / `---@class` above a statement of this file that sets it.
    fn declared_global(&self, global: &str) -> bool {
        self.ext_globals.contains_key(global)
            || self.names.refs.iter().filter(|r| r.target == Target::Global && r.access == Access::Write && &self.text[r.range] == global).any(|r| {
                let Some(e) = crate::util::token_at(&self.root, r.range.start()).and_then(|t| t.parent()) else { return false };
                let Some(list) = e.parent().filter(|p| p.kind() == VAR_LIST) else { return false };
                list.first_child().as_ref() == Some(&e)
                    && list.parent().filter(|p| p.kind() == ASSIGN_STAT).is_some_and(|stat| crate::luacats::own(&stat_tags(self.text, &stat)).is_some())
            })
    }

    fn assigned_value(&self, target: &SyntaxNode) -> Option<T> {
        let list = target.parent().filter(|p| p.kind() == VAR_LIST)?;
        let stat = list.parent().filter(|p| p.kind() == ASSIGN_STAT)?;
        let i = list.children().position(|c| c == *target)?;
        let values: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
        if i == 0 {
            match crate::luacats::own(&stat_tags(self.text, &stat)) {
                Some(crate::luacats::Own::Class(c)) => return Some(name(c)),
                Some(crate::luacats::Own::Type(tys)) => return Some(tys[0].clone()),
                None => {}
            }
        }
        // `cfx.noUncheckedIndexedAccess`: `v = map[k]` may be nil.
        if let Some(v) = values.get(i).filter(|v| self.index_may_miss(v)) {
            return Some(union(vec![self.expr_type(v), name("nil")]));
        }
        Some(self.value_at(&values, i))
    }

    /// `.tlua`, TypeScript's evolving array: a local with no type made from
    /// `{}` and only ever given elements (`t[#t + 1] = v`, `t[i] = v` with a
    /// number `i`, `table.insert(t, v)`) is `E[]`, E what they give. The appended values; None when the
    /// local is anything else, or written another way.
    pub(crate) fn appended_values(&self, d: usize) -> Option<Vec<SyntaxNode>> {
        if !self.tlua.get() {
            return None;
        }
        let decl = &self.names.decls[d];
        if decl.kind != DeclKind::Local {
            return None;
        }
        let tok = crate::util::token_at(&self.root, decl.range.start())?;
        let local = tok.parent().filter(|p| p.kind() == LOCAL_NAME)?;
        if local.children().any(|c| c.kind() == TYPE_ANNOT) {
            return None;
        }
        let stat = local.parent().filter(|p| p.kind() == LOCAL_STAT)?;
        let i = stat.children().filter(|c| c.kind() == LOCAL_NAME).position(|c| c == local)?;
        // Typed by a doc, as `decl_type` reads it: the class on the first local,
        // the `---@type` entry at its place.
        if stat_tags(self.text, &stat).iter().any(|t| match t {
            Tag::Class { .. } => i == 0,
            Tag::Type { tys } => tys.get(i).is_some(),
            _ => false,
        }) {
            return None;
        }
        let table = stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i).filter(|v| v.kind() == TABLE_EXPR)?;
        if table.children().any(|c| matches!(c.kind(), FIELD_NAMED | FIELD_INDEXED | FIELD_POS)) {
            return None;
        }
        let mut out = Vec::new();
        for r in self.names.refs.iter().filter(|r| r.target == Target::Decl(d)) {
            if r.access == Access::Write {
                return None;
            }
            let parent = crate::util::token_at(&self.root, r.range.start()).and_then(|t| t.parent())?;
            if parent.kind() == FUNC_NAME {
                return None;
            }
            let Some(up) = parent.parent().filter(|_| parent.kind() == NAME_EXPR) else { continue };
            // `table.insert(t, v)`, `table.insert(t, i, v)`
            if up.kind() == ARG_LIST
                && up.children().next().as_ref() == Some(&parent)
                && up.parent().and_then(|c| c.first_child()).is_some_and(|f| self.builtin(&f) == "table.insert")
            {
                out.push(up.children().last().filter(|v| *v != parent)?);
                continue;
            }
            // `t[k] = v`: only a number `k` (`t[#t + 1]`, `t[i]`).
            if up.kind() == INDEX_EXPR && up.first_child().as_ref() == Some(&parent) && up.parent().is_some_and(|p| p.kind() == VAR_LIST) {
                let key = up.children().nth(1)?;
                let append = key.kind() == BINARY_EXPR && self.text[key.text_range()].split_whitespace().collect::<String>() == format!("#{}+1", tok.text());
                let k = widen(&non_nil(self.expr_type(&key)));
                if !append && !(is(&k, "integer") || is(&k, "number")) {
                    return None;
                }
                out.push(self.write_value(&up)?);
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// The expression written to an assignment target, when it has its own.
    fn write_value(&self, target: &SyntaxNode) -> Option<SyntaxNode> {
        let list = target.parent().filter(|p| p.kind() == VAR_LIST)?;
        let stat = list.parent().filter(|p| p.kind() == ASSIGN_STAT)?;
        let i = list.children().position(|c| c == *target)?;
        stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i)
    }

    /// The `i`th value of an expression list (the last expression spreads).
    fn value_at(&self, values: &[SyntaxNode], i: usize) -> T {
        let Some(last) = values.len().checked_sub(1) else { return name("nil") };
        if i < last {
            return self.expr_type(&values[i]);
        }
        let k = i - last;
        if let Some(t) = self.cast_after(&values[last]) {
            // `--[[@as const]]`: the value's literal shape.
            let t = if is(&t, "const") { self.expr_type(&values[last]) } else { t };
            return if k == 0 { t } else { name("nil") };
        }
        // `f()!`, `f() satisfies T`, `f() as T`: the wrapper types the first
        // value, the call gives the rest.
        let inner = crate::util::erased_inner(&values[last]);
        let wrapped = inner != values[last];
        match inner.kind() {
            _ if k == 0 && wrapped => self.expr_type(&values[last]),
            CALL_EXPR | METHOD_CALL_EXPR => self.call_returns(&inner).get(k).cloned().or_else(|| self.call_tail(&inner)).unwrap_or_else(|| name("nil")),
            VARARG_EXPR => self.vararg_type(&inner),
            _ if k == 0 => self.expr_type(&values[last]),
            _ => name("nil"),
        }
    }

    /// What a call gives past its listed returns: the type a `---@return T ...`
    /// (or `fun(): ...: T`) repeats, `unknown` for `---@return ...` or a
    /// function whose `return` ends in `...` or a call; None: nil.
    fn call_tail(&self, call: &SyntaxNode) -> Option<T> {
        let callee = call.first_child()?;
        let tail = |rets: &[crate::luacats::FunRet]| -> Option<T> {
            let last = rets.last()?;
            match &last.ty {
                T::Dots => Some(unknown()),
                t if last.name.as_deref() == Some("...") => Some(t.clone()),
                _ => None,
            }
        };
        let body = if call.kind() == METHOD_CALL_EXPR {
            crate::api::method_name(call).and_then(|m| self.method_body(&callee, m.text()))
        } else {
            self.function_body(&callee)
        };
        if let Some(body) = body {
            if let Some(stat) = self.doc_stat_of(&body) {
                let rets: Vec<crate::luacats::FunRet> = stat_tags(self.text, &stat)
                    .into_iter()
                    .filter_map(|t| match t {
                        Tag::Return { rets, .. } => Some(rets),
                        _ => None,
                    })
                    .flatten()
                    .collect();
                if !rets.is_empty() {
                    return tail(&rets);
                }
            }
            // `return a, ...` / `return a, f()`; with another `return` of fixed
            // values also nil (LuaLS: `unknown|nil`).
            let own: Vec<SyntaxNode> = body.descendants().filter(|n| n.kind() == RETURN_STAT && n.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() == Some(&body)).collect();
            let is_open = |r: &SyntaxNode| {
                r.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.children().last()).is_some_and(|v| crate::util::multi_value(&v))
            };
            if !own.iter().any(is_open) {
                return None;
            }
            return Some(if own.iter().all(is_open) { unknown() } else { T::Union(vec![unknown(), name("nil")]) });
        }
        // A function of the library (`string.match(s, p)`, `s:match(p)` on a
        // string): what its `---@return T ...` repeats.
        let lib_path = if call.kind() == METHOD_CALL_EXPR {
            let ms = members_of(&non_nil(self.expr_type(&callee)));
            (!ms.is_empty() && ms.iter().all(|t| is(t, "string") || matches!(t, T::Str(..)))).then(|| crate::api::method_name(call).map(|m| format!("string.{}", m.text()))).flatten()
        } else {
            let global = matches!(callee.kind(), NAME_EXPR | INDEX_EXPR)
                && callee.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Global);
            global.then(|| self.text[callee.text_range()].split_whitespace().collect())
        };
        if let Some(item) = lib_path.and_then(|p| crate::library::function_for(&p, self.game.get(), self.side.get()).cloned()) {
            return tail(&crate::library::return_list(&item));
        }
        match non_nil(self.expr_type(&callee)) {
            T::Fun(f) => tail(&f.rets),
            // A value nothing types, or a bare `function` (not the library's,
            // whose returns are listed), may return any number of values (LuaLS).
            t if members_of(&t).iter().any(|m| is(m, "unknown") || is(m, "any") || is(m, "function"))
                && crate::library::library().get(&self.text[callee.text_range()]).is_empty() =>
            {
                Some(unknown())
            }
            _ => None,
        }
    }

    fn decl_type(&self, d: usize) -> T {
        if let Some(known) = self.decls.borrow().get(&d) {
            if known.is_none() {
                self.met_open(&MemoKey::Decl(d));
            }
            return known.clone().unwrap_or_else(unknown);
        }
        self.decls.borrow_mut().insert(d, None);
        let (k, saved) = self.open_memo(MemoKey::Decl(d));
        let t = self.deeper(|| self.decl_type_inner(d));
        // `---@type _, number`: LuaLS gives `_` no type.
        let t = if is(&t, "_") { unknown() } else { t };
        // An answer the budget cut short is not kept: a later read with its
        // own budget works it out again.
        if self.exhausted.get() {
            self.decls.borrow_mut().remove(&d);
        } else {
            self.decls.borrow_mut().insert(d, Some(t.clone()));
        }
        self.close_memo(&MemoKey::Decl(d), k, saved);
        t
    }

    fn decl_type_inner(&self, d: usize) -> T {
        let decl = &self.names.decls[d];
        if let Some(t) = self.ext_imports.get(&decl.range.start()) {
            return t.clone();
        }
        let Some(tok) = crate::util::token_at(&self.root, decl.range.start()) else { return unknown() };
        match decl.kind {
            DeclKind::LocalFunction => name("function"),
            DeclKind::Label => unknown(),
            DeclKind::SelfParam => self.self_type(&tok),
            DeclKind::Param => self.param_type(&tok),
            DeclKind::ForVar => self.for_var_type(&tok),
            DeclKind::Local => {
                let Some(stat) = tok.parent_ancestors().find(|a| a.kind() == LOCAL_STAT) else { return unknown() };
                let locals: Vec<SyntaxToken> =
                    stat.children().filter(|c| c.kind() == LOCAL_NAME).filter_map(|c| c.first_token()).collect();
                let i = locals.iter().position(|t| t.text_range() == decl.range).unwrap_or(0);
                if i == 0 {
                    // Of several `---@class` lines the last one is the variable's.
                    if let Some(c) = class_tag(self.text, &stat) {
                        return name(&c);
                    }
                    for tag in stat_tags(self.text, &stat) {
                        if let Tag::Type { tys } = tag
                            && let Some(t) = tys.into_iter().next()
                        {
                            return t;
                        }
                    }
                } else {
                    for tag in stat_tags(self.text, &stat) {
                        if let Tag::Type { tys } = tag
                            && let Some(t) = tys.get(i)
                        {
                            return t.clone();
                        }
                    }
                }
                let values: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                if let Some(appended) = self.appended_values(d) {
                    return T::Array(Box::new(union(appended.iter().map(|v| widen_deep(&self.expr_type(v))).collect())));
                }
                if !values.is_empty() {
                    let t = self.value_at(&values, i);
                    // `cfx.noUncheckedIndexedAccess`: `local v = map[k]` may find no entry.
                    if values.get(i).is_some_and(|v| self.index_may_miss(v)) && !has_unknown(&t) && !mentions_any(&t) {
                        return union(vec![t, name("nil")]);
                    }
                    return t;
                }
                // Declared empty: the first value written to it.
                for r in self.names.refs.iter().filter(|r| r.target == Target::Decl(d) && r.access == Access::Write) {
                    let Some(e) = crate::util::token_at(&self.root, r.range.start()).and_then(|t| t.parent()) else { continue };
                    if let Some(v) = self.assigned_value(&e) {
                        return v;
                    }
                }
                unknown()
            }
        }
    }

    /// What every condition in `conds` being false says of `d`.
    fn all_false(&self, conds: &[SyntaxNode], d: usize) -> Vec<Effect> {
        let mut out = Vec::new();
        if let Some(c) = conds.iter().find(|c| self.checks(c, d) == Some(false)) {
            out.push(self.guard(c, d));
        } else if let Some(f) = conds.iter().find_map(|c| self.falsy_when(c, d, false)) {
            out.push(f);
        }
        // `type(x) == 'table'` false: not a table.
        out.extend(conds.iter().filter_map(|c| self.type_effect(c, d, false)));
        out
    }

    /// A local read at `e`: the last write before it in the same or an
    /// enclosing block, narrowed by the checks around it (`if x then`,
    /// `x and x.y`, `if not x then return end`, `assert(x)`) and widened by
    /// writes inside earlier branches. Loops and closures are not followed back.
    fn read_type(&self, e: &SyntaxNode, d: usize) -> T {
        let mut effects: Vec<Effect> = Vec::new();
        let mut node = e.clone();
        // The read is in a function nested in the one declaring the local:
        // the outermost such function.
        let mut closure = false;
        let mut outer: Option<TextRange> = None;
        // The base is the declaration's value (not a later write's).
        let mut from_decl = true;
        let base = 'walk: loop {
            let Some(parent) = node.parent() else { break self.decl_type(d) };
            match parent.kind() {
                BLOCK => {
                    for c in [self.cast_of(&node, d), self.detached_cast(&node, d)].into_iter().flatten() {
                        effects.push(c);
                    }
                    if let Some(last) = node.prev_sibling() {
                        let (set, more) = match self.scan_back(last, d) {
                            Ok(scan) => scan,
                            Err(partial) => {
                                effects.extend(partial);
                                break 'walk self.decl_type(d);
                            }
                        };
                        effects.extend(more);
                        if let Some((t, declared)) = set {
                            from_decl = declared;
                            break 'walk t;
                        }
                    }
                    let Some(owner) = parent.parent() else { break self.decl_type(d) };
                    match owner.kind() {
                        IF_STAT | ELSEIF_CLAUSE if owner.first_child().is_some_and(|c| self.contradicts(&c, d)) => effects.push(Effect::Never),
                        IF_STAT | ELSEIF_CLAUSE if let Some(f) = owner.first_child().and_then(|c| self.field_effect(&c, d, true)) => effects.push(f),
                        ELSE_CLAUSE
                            if let Some(i) = owner.parent().filter(|i| !i.children().any(|c| c.kind() == ELSEIF_CLAUSE))
                                && let Some(f) = i.first_child().and_then(|c| self.field_effect(&c, d, false)) =>
                        {
                            effects.push(f)
                        }
                        IF_STAT | ELSEIF_CLAUSE | WHILE_STAT if let Some(t) = owner.first_child().and_then(|c| self.type_check(&c, d)) => {
                            effects.push(Effect::Narrow(t))
                        }
                        IF_STAT | ELSEIF_CLAUSE | WHILE_STAT if let Some(f) = owner.first_child().and_then(|c| self.type_effect(&c, d, true)) => {
                            effects.push(f)
                        }
                        IF_STAT | ELSEIF_CLAUSE | WHILE_STAT if let Some(c) = owner.first_child().filter(|c| self.checks(c, d) == Some(true)) => {
                            effects.push(self.guard(&c, d))
                        }
                        IF_STAT | ELSEIF_CLAUSE | WHILE_STAT if let Some(f) = owner.first_child().and_then(|c| self.falsy_when(&c, d, true)) => {
                            effects.push(f)
                        }
                        ELSE_CLAUSE => {
                            let conds: Vec<SyntaxNode> = owner
                                .parent()
                                .into_iter()
                                .flat_map(|i| {
                                    std::iter::once(i.first_child()).chain(i.children().filter(|c| c.kind() == ELSEIF_CLAUSE).map(|c| c.first_child()))
                                })
                                .flatten()
                                .collect();
                            effects.extend(self.all_false(&conds, d));
                        }
                        FUNC_BODY if self.names.decls[d].range.start() >= owner.text_range().start() && owner.text_range().contains_range(self.names.decls[d].range) => {
                            break self.decl_type(d)
                        }
                        FUNC_BODY => {
                            closure = true;
                            outer = Some(owner.text_range());
                        }
                        SOURCE_FILE => break self.decl_type(d),
                        _ => {}
                    }
                }
                BINARY_EXPR => {
                    let op = parent.children_with_tokens().filter_map(|x| x.into_token()).find(|t| matches!(t.kind(), AND_KW | OR_KW)).map(|t| t.kind());
                    let left = parent.first_child();
                    // `if n ---@cast n table and n.type` (the cast on its own line
                    // between the operands).
                    if left.as_ref() != Some(&node) {
                        let lines: Vec<(TextSize, &str)> = parent
                            .children_with_tokens()
                            .filter_map(|x| x.into_token())
                            .filter(|t| t.kind() == COMMENT && t.text_range().end() <= node.text_range().start())
                            .filter_map(|t| self.text[t.text_range()].strip_prefix("--").map(|rest| (t.text_range().start() + TextSize::from(2), rest)))
                            .collect();
                        if lines.iter().any(|(_, l)| l.contains("@cast"))
                            && let Some(c) = self.cast_in(crate::luacats::parse_lines(lines).0.into_iter().map(|t| t.tag).collect(), d)
                        {
                            effects.push(c);
                        }
                    }
                    if left.as_ref() != Some(&node)
                        && let Some(l) = left
                    {
                        match (op, self.checks(&l, d)) {
                            // `sh.kind == 'circle' and sh.radius`, `d.show and d.seconds`.
                            (Some(AND_KW), _) if let Some(f) = self.field_effect(&l, d, true) => effects.push(f),
                            (Some(OR_KW), _) if let Some(f) = self.field_effect(&l, d, false) => effects.push(f),
                            // `type(x) == 'string' and joaat(x) or x`: the `and` side always
                            // truthy, the `or` side runs only when its test was false.
                            (Some(OR_KW), _) if let Some(f) = self.and_test_false(&l, d) => effects.push(f),
                            // `type(x) == 'string' and x`.
                            (Some(AND_KW), _) if let Some(t) = self.type_check(&l, d) => effects.push(Effect::Narrow(t)),
                            // `type(x) ~= 'table' or #x`.
                            (Some(OR_KW), _) if let Some(f) = self.type_effect(&l, d, false).filter(|f| matches!(f, Effect::Narrow(_))) => effects.push(f),
                            // `not ok or not res or res.x` (`cfx.strict`): what the test
                            // says beyond nil too (`ok` of `pcall` leaves no error text).
                            (Some(AND_KW), Some(true)) | (Some(OR_KW), Some(false)) => {
                                let g = self.guard(&l, d);
                                match self.type_effect(&l, d, op == Some(AND_KW)).filter(|_| self.ts_strict.get()) {
                                    Some(f) => effects.push(Effect::Then(vec![g, f])),
                                    None => effects.push(g),
                                }
                            }
                            // `not x and x`, `x or x`.
                            (Some(AND_KW), _) if let Some(f) = self.falsy_when(&l, d, true) => effects.push(f),
                            (Some(OR_KW), _) if let Some(f) = self.falsy_when(&l, d, false) => effects.push(f),
                            // `err == nil and v.x`, `k == 'a' and ...`: one way only.
                            (Some(AND_KW), _) if let Some(f) = self.type_effect(&l, d, true) => effects.push(f),
                            (Some(OR_KW), _) if let Some(f) = self.type_effect(&l, d, false) => effects.push(f),
                            _ => {}
                        }
                    }
                }
                // In an `elseif` (its condition or block) the conditions before it were false.
                ELSEIF_CLAUSE => {
                    let earlier = parent.parent().into_iter().flat_map(|i| {
                        let before = parent.text_range().start();
                        std::iter::once(i.first_child())
                            .chain(i.children().filter(move |c| c.kind() == ELSEIF_CLAUSE && c.text_range().start() < before).map(|c| c.first_child()))
                    });
                    let earlier: Vec<SyntaxNode> = earlier.flatten().collect();
                    effects.extend(self.all_false(&earlier, d));
                }
                FUNC_BODY if parent.text_range().contains_range(self.names.decls[d].range) => break self.decl_type(d),
                _ => {}
            }
            node = parent;
        };
        // In a closure, a local declared without a value is what its first
        // write in the declaring function gives (LuaLS).
        let base = if closure && is(&base, UNSET) { self.first_write(d) } else { base };
        // `local x = false`: narrowed as the literal (`x and x.y` leaves
        // nothing, as LuaLS), shown as `boolean`.
        let false_init = from_decl && self.false_init(d);
        let base = if false_init { T::Bool(false) } else { base };
        // A closure runs later: it also sees what other functions write
        // (`local pos = 0`, `pos = GetEntityCoords(ped)` in a handler) and
        // what its own function writes after it.
        // With `cfx.strict` only: LuaLS shows the closure the first value.
        let base = match outer.filter(|_| self.ts_strict.get()) {
            // `any` takes in the rest (`nil|any` is `any`).
            Some(at) => match self.unseen_writes(d, at) {
                Some(w) if mentions_any(&w) => name("any"),
                Some(w) => union(vec![base, w]),
                None => base,
            },
            None => base,
        };
        let mut t = base;
        for x in effects.into_iter().rev() {
            t = self.apply_effect(t, x);
        }
        if false_init {
            t = union(members_of(&t).into_iter().map(|m| if m == T::Bool(false) { name("boolean") } else { m }).collect());
        }
        if is(&t, UNSET) { unknown() } else { t }
    }

    /// `local x = false`: the declaration of local `d` gives it the literal.
    fn false_init(&self, d: usize) -> bool {
        let decl = &self.names.decls[d];
        if decl.kind != DeclKind::Local {
            return false;
        }
        let Some(stat) = self.decl_stat(d).filter(|s| s.kind() == LOCAL_STAT) else { return false };
        let locals: Vec<TextRange> = stat.children().filter(|c| c.kind() == LOCAL_NAME).filter_map(|c| c.first_token()).map(|t| t.text_range()).collect();
        let Some(i) = locals.iter().position(|r| *r == decl.range) else { return false };
        stat.children()
            .find(|c| c.kind() == EXPR_LIST)
            .and_then(|l| l.children().nth(i))
            .is_some_and(|v| v.kind() == LITERAL_EXPR && v.first_token().is_some_and(|t| t.kind() == FALSE_KW))
            && stat_tags(self.text, &stat).iter().all(|t| !matches!(t, Tag::Type { .. } | Tag::Class { .. }))
    }

    /// Local type `t` after effect `x` (see [`Effect`]).
    fn apply_effect(&self, t: T, x: Effect) -> T {
        match x {
            // `x ~= nil` on a bare nil: no value gets there, as `truthy`.
            Effect::NonNil if is(&t, "nil") => unknown(),
            Effect::NonNil => non_nil(t),
            Effect::Truthy => truthy(t),
            Effect::Falsy => falsy(t, false),
            Effect::Nil => falsy(t, true),
            Effect::Also(v) => union(std::iter::once(t).chain(v).filter(|t| !is(t, UNSET)).collect()),
            Effect::Drop(c) => {
                let parts: Vec<T> = members_of(&t).iter().flat_map(|m| members_of(&self.expand(m))).filter(|m| *m != c).collect();
                if parts.is_empty() { t } else { union(parts) }
            }
            Effect::Split => match t {
                T::Optional(inner) => union(members_of(&inner).into_iter().chain(std::iter::once(name("nil"))).collect()),
                // `local x` with nothing in it: the `== nil` branch is nil, the
                // other has nothing left (LuaLS: `unknown|nil`).
                t if is(&t, UNSET) => T::Union(vec![unknown(), name("nil")]),
                t => t,
            },
            Effect::Never => unknown(),
            Effect::Then(xs) => xs.into_iter().fold(t, |t, x| self.apply_effect(t, x)),
            Effect::Any(xs) => {
                let all: Vec<T> = xs.into_iter().map(|x| self.apply_effect(t.clone(), x)).collect();
                // A `local x` no branch set counts for nothing next to one a
                // branch set, as `Also` leaves it out.
                if all.iter().any(|t| !is(t, UNSET)) { union(all.into_iter().filter(|t| !is(t, UNSET)).collect()) } else { union(all) }
            }
            Effect::Fill(v) => union(std::iter::once(non_nil(t)).chain(v).filter(|t| !is(t, UNSET)).collect()),
            // `x == 'a' or x == 'b'` on `'a'|'b'|'c'`: the literals tested; a
            // member that is no literal (`string`) stays as it is.
            Effect::Narrow(n) if members_of(&n).iter().all(|l| matches!(l, T::Str(..) | T::Int(_) | T::Bool(_))) => {
                let lits = members_of(&n);
                let parts = members_of(&non_nil(t.clone()));
                let kept: Vec<T> = parts
                    .into_iter()
                    .filter(|m| match m {
                        T::Str(..) | T::Int(_) | T::Bool(_) => lits.contains(m),
                        _ => lits.iter().any(|l| type_kind(l).is_some_and(|k| type_kind(m) == Some(k) || (k == "integer" && type_kind(m) == Some("number")))),
                    })
                    .collect();
                if kept.is_empty() { union(lits.iter().map(widen).collect()) } else { union(kept) }
            }
            // `type(x) == 'table' or type(x) == 'string'`: each test keeps its own.
            Effect::Narrow(T::Union(ns)) => union(ns.into_iter().map(|n| self.apply_effect(t.clone(), Effect::Narrow(n))).collect()),
            Effect::Narrow(n) => {
                // The members of the known type that the check keeps.
                let fits = |m: &T| {
                    let kind = match m {
                        T::Fun(_) => Some("function"),
                        T::Str(..) => Some("string"),
                        T::Bool(_) => Some("boolean"),
                        T::Int(_) => Some("integer"),
                        T::Table(_) | T::Array(_) | T::Tuple(_) => Some("table"),
                        T::Generic(g, _) if g == "table" => Some("table"),
                        // A `---@class` value is a table: `type(x) == 'table'` keeps it.
                        T::Name(c) if self.table_class(c) => Some("table"),
                        _ => None,
                    };
                    *m == n || is(&n, "number") && numeric(m).is_some() || kind.is_some_and(|k| is(&n, k) || (k == "integer" && is(&n, "number")))
                };
                let parts: Vec<T> = match non_nil(t.clone()) {
                    T::Union(ps) => ps,
                    m => vec![m],
                };
                let parts = self.open_aliases(parts);
                let kept: Vec<T> = parts.into_iter().filter(fits).collect();
                if kept.is_empty() { n } else { union(kept) }
            }
            Effect::Within(vals) => {
                let vals = self.open_aliases(members_of(&vals));
                let kinds: Vec<&str> = vals.iter().filter_map(|v| self.value_kind(v)).collect();
                // A value of no known kind may be any member.
                if kinds.len() < vals.len() {
                    return t;
                }
                let nil = vals.iter().any(|v| is(v, "nil"));
                let parts = self.open_aliases(members_of(&non_nil(t.clone())));
                let count = parts.len();
                // A member of no known kind stays: it may be any of the values.
                let kept: Vec<T> = parts.into_iter().filter(|m| self.value_kind(m).is_none_or(|k| kinds.contains(&k))).collect();
                if (kept.len() == count && (nil || !nil_able(&t))) || kept.is_empty() && !nil {
                    return t;
                }
                union(kept.into_iter().chain(nil.then(|| name("nil"))).collect())
            }
            Effect::Exclude(n) => {
                // The members surely of the type tested go (`integer` with `number`).
                let gone = |m: &T| {
                    *m == n
                        || type_kind(m).is_some_and(|k| is(&n, k) || (k == "integer" && is(&n, "number")))
                        || is(&n, "table") && matches!(m, T::Name(c) if self.table_class(c))
                        || is(&n, "number") && numeric(m).is_some()
                };
                let parts: Vec<T> = match t.clone() {
                    T::Union(ps) => ps,
                    T::Optional(inner) => members_of(&inner).into_iter().chain(std::iter::once(name("nil"))).collect(),
                    m => vec![m],
                };
                let parts = self.open_aliases(parts);
                let count = parts.len();
                let kept: Vec<T> = parts.into_iter().filter(|m| !gone(m)).collect();
                if kept.len() == count {
                    return t;
                }
                match kept.is_empty() {
                    // `'a'|'b'` after `x == 'a' or x == 'b'` was false: nothing is
                    // left (TypeScript's `never`), as `Effect::Never`.
                    true if matches!(n, T::Str(..) | T::Int(_) | T::Bool(_)) => unknown(),
                    true => t,
                    false => union(kept),
                }
            }
            Effect::Cast(ops) => {
                let mut t = t;
                for (op, c) in ops {
                    t = match op {
                        '+' => union(vec![t, c]),
                        '?' => match t {
                            T::Optional(_) => t,
                            t => T::Optional(Box::new(t)),
                        },
                        '-' => {
                            let gone = |p: &T| *p == c;
                            match t {
                                T::Optional(inner) if is(&c, "nil") => *inner,
                                T::Union(parts) => union(parts.into_iter().filter(|p| !gone(p)).collect()),
                                t => t,
                            }
                        }
                        _ => c,
                    };
                }
                t
            }
            Effect::Set(t) => t,
            Effect::Either(f, v) => union(std::iter::once(self.apply_effect(t, *f)).chain(v).filter(|t| !is(t, UNSET)).collect()),
        }
    }

    /// The value of the first write to local `d` when it is in the function
    /// that declares `d`, else unknown.
    /// What the writes to `d` a closure at `at` cannot follow give: those in
    /// another function than the declaring one, and those of the declaring
    /// function after the closure (none inside it). None for a local with a
    /// declared type, or a parameter.
    fn unseen_writes(&self, d: usize, at: TextRange) -> Option<T> {
        // `local items ---@type Item[]`: the declared type holds everywhere.
        let declared = self.names.decls[d].kind != DeclKind::Local
            || self.decl_stat(d).is_some_and(|st| stat_tags(self.text, &st).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. })));
        if declared {
            return None;
        }
        // Still being widened: what it holds is not known yet.
        if let Some(&(_, l)) = self.widening.borrow().iter().find(|(w, _)| *w == d) {
            self.guess();
            self.low.set(self.low.get().min(l));
            return None;
        }
        self.widening.borrow_mut().push((d, self.level.get()));
        let found = self.unseen_writes_inner(d, at);
        self.widening.borrow_mut().retain(|(w, _)| *w != d);
        found
    }

    fn unseen_writes_inner(&self, d: usize, at: TextRange) -> Option<T> {
        let home = |pos: TextSize| crate::util::token_at(&self.root, pos).and_then(|t| t.parent_ancestors().find(|a| a.kind() == FUNC_BODY)).map(|b| b.text_range());
        let decl_home = home(self.names.decls[d].range.start());
        let mut found = Vec::new();
        for w in self.names.refs.iter().filter(|r| r.target == Target::Decl(d) && r.access == Access::Write) {
            if at.contains_range(w.range) || (home(w.range.start()) == decl_home && w.range.start() < at.start()) {
                continue;
            }
            let v = crate::util::token_at(&self.root, w.range.start())
                .and_then(|t| t.parent())
                .and_then(|e| if e.kind() == FUNC_NAME { Some(name("function")) } else { self.assigned_value(&e) })
                .unwrap_or_else(unknown);
            // A value not typed adds nothing known (it would make every use
            // `unknown`).
            if !has_unknown(&v) {
                found.push(v);
            }
        }
        (!found.is_empty()).then(|| union(found))
    }

    fn first_write(&self, d: usize) -> T {
        let decl = self.names.decls[d].range;
        let home = |at: TextSize| crate::util::token_at(&self.root, at).and_then(|t| t.parent_ancestors().find(|a| a.kind() == FUNC_BODY));
        let Some(w) = self.names.refs.iter().find(|r| r.target == Target::Decl(d) && r.access == Access::Write) else { return unknown() };
        if home(w.range.start()) != home(decl.start()) {
            return unknown();
        }
        crate::util::token_at(&self.root, w.range.start())
            .and_then(|t| t.parent())
            // `function f() end` sets it too.
            .and_then(|e| if e.kind() == FUNC_NAME { Some(name("function")) } else { self.assigned_value(&e) })
            .unwrap_or_else(unknown)
    }

    /// Whether `cond` being true means local `d` is set (`Some(true)`: `x`,
    /// `x ~= nil`, `x and ...`) or nil (`Some(false)`: `not x`, `x == nil`).
    fn checks(&self, cond: &SyntaxNode, d: usize) -> Option<bool> {
        let is_d = |n: &SyntaxNode| {
            n.kind() == NAME_EXPR && n.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Decl(d))
        };
        match cond.kind() {
            PAREN_EXPR => self.checks(&cond.first_child()?, d),
            NAME_EXPR if is_d(cond) => Some(true),
            NAME_EXPR => self.checks(&self.condition_alias(cond, d)?, d),
            UNARY_EXPR if cond.first_token().is_some_and(|t| t.kind() == NOT_KW) => self.checks(&cond.first_child()?, d).map(|b| !b),
            // `x?.f` / `x?:m()` true: `x` is set (as `x and x.f`).
            INDEX_EXPR | METHOD_CALL_EXPR if cond.children_with_tokens().any(|c| c.kind() == QUESTION) => {
                self.checks(&cond.first_child()?, d).filter(|&b| b)
            }
            BINARY_EXPR => {
                let mut kids = cond.children();
                let (l, r) = (kids.next()?, kids.next()?);
                let op = cond.children_with_tokens().filter_map(|x| x.into_token()).find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))?.kind();
                let nil_side = |a: &SyntaxNode, b: &SyntaxNode| is_d(a) && b.kind() == LITERAL_EXPR && b.first_token().is_some_and(|t| t.kind() == NIL_KW);
                match op {
                    AND_KW => match (self.checks(&l, d), self.checks(&r, d)) {
                        (Some(true), _) | (_, Some(true)) => Some(true),
                        (Some(false), Some(false)) => Some(false),
                        _ => None,
                    },
                    // `not x or ...` false: every side is false. `type(x) == 'a' or type(x) == 'b'`: x is set.
                    OR_KW => match (self.checks(&l, d), self.checks(&r, d)) {
                        (Some(false), _) | (_, Some(false)) => Some(false),
                        (Some(true), Some(true)) => Some(true),
                        _ => None,
                    },
                    NEQ if nil_side(&l, &r) || nil_side(&r, &l) => Some(true),
                    EQ2 if nil_side(&l, &r) || nil_side(&r, &l) => Some(false),
                    // `type(x) == 'table'` true, `type(x) ~= 'table'` false: x is set.
                    EQ2 | NEQ if let Some(lit) = self.type_test(&l, &r, d).or_else(|| self.type_test(&r, &l, d)) => {
                        Some((op == EQ2) != (lit == "nil"))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// An index that may find nothing and no earlier condition of the
    /// function rules out (see `index_tested`): a map read with
    /// `cfx.noUncheckedIndexedAccess`, a first row with `cfx.strict`.
    fn index_may_miss(&self, e: &SyntaxNode) -> bool {
        (self.unchecked_index.get() && self.map_read(e) && !self.index_tested(e, TextSize::from(0), false)) || self.rows_index(e)
    }

    /// Whether code of `e`'s function between `from` and `e` tests the index
    /// `e`: its same text in a condition or an `and` / `or` / `assert` /
    /// `not`, or written (`map[k] = map[k] or {}`); with `list`, also the
    /// length of the indexed name or a call given it (`#rows == 0`,
    /// `next(rows)`, `table.empty(rows)`), or a local holding that length
    /// (`local n = #rows` ... `if n == 0`). Code outside the range is skipped.
    fn index_tested(&self, e: &SyntaxNode, from: TextSize, list: bool) -> bool {
        let Some(object) = e.first_child() else { return false };
        let me: String = self.text[e.text_range()].split_whitespace().collect();
        let name = self.text[object.text_range()].trim();
        let home = e.ancestors().find(|a| a.kind() == FUNC_BODY).unwrap_or_else(|| self.root.clone());
        let (start, end) = (home.text_range().start().max(from), e.text_range().start());
        // The list's own local (`rows`), not another of the same name.
        let target = |c: &SyntaxNode| c.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target);
        let list_target = (object.kind() == NAME_EXPR).then(|| target(&object)).flatten();
        let same = |c: &SyntaxNode| match list_target {
            Some(t) => c.kind() == NAME_EXPR && target(c) == Some(t),
            None => self.text[c.text_range()].trim() == name,
        };
        // `value`: a length (`#rows`, `n` of `local n = #rows`), a test only
        // in a comparison (`#rows == 0`, `(#rows) > 0`), guarded from there.
        let guarded = |n: &SyntaxNode, value: bool| {
            let top = if value {
                match self.length_value(n).parent().filter(|p| p.kind() == BINARY_EXPR && has_op(p, &[EQ2, NEQ, LT, LTEQ, GT, GTEQ])) {
                    Some(cmp) => cmp,
                    None => return false,
                }
            } else {
                n.clone()
            };
            top.ancestors().take_while(|a| a != &home).any(|a| {
                let p = a.parent();
                let cond = p.as_ref().is_some_and(|p| match p.kind() {
                    IF_STAT | ELSEIF_CLAUSE | WHILE_STAT => p.first_child().as_ref() == Some(&a),
                    // `repeat ... until cond`: the condition comes last.
                    REPEAT_STAT => p.last_child().as_ref() == Some(&a),
                    _ => false,
                });
                let joined = a.kind() == BINARY_EXPR && has_op(&a, &[AND_KW, OR_KW]);
                let not = a.kind() == UNARY_EXPR && a.first_token().is_some_and(|t| t.kind() == NOT_KW);
                let assert = a.kind() == CALL_EXPR && a.first_child().is_some_and(|c| self.builtin(&c) == "assert");
                // The index itself written (`map[k] = map[k] or {}`).
                let written = &a == n && p.is_some_and(|p| p.kind() == VAR_LIST);
                cond || joined || not || assert || written
            })
        };
        let is_len = |n: &SyntaxNode| n.first_token().is_some_and(|t| t.kind() == HASH) && n.first_child().is_some_and(|c| same(&c));
        // Locals set to the length (`local n = #rows`).
        let mut lens: Vec<usize> = Vec::new();
        let mut walk = home.preorder();
        while let Some(event) = walk.next() {
            let rowan::WalkEvent::Enter(n) = event else { continue };
            let r = n.text_range();
            if r.end() <= start || r.start() >= end {
                walk.skip_subtree();
                continue;
            }
            if r.start() < start || r.end() > end {
                continue;
            }
            let (hit, value) = match n.kind() {
                INDEX_EXPR => (self.text[r].split_whitespace().collect::<String>() == me && n.first_child().is_some_and(|c| same(&c)), false),
                UNARY_EXPR if list && is_len(&n) => {
                    if let Some(d) = self.length_local(&n) {
                        lens.push(d);
                    }
                    (true, true)
                }
                // Still the length: not written between the two.
                NAME_EXPR if list => {
                    let to = target(&n);
                    let held = lens.iter().any(|&d| {
                        to == Some(Target::Decl(d))
                            && !self.names.refs.iter().any(|w| {
                                w.target == Target::Decl(d)
                                    && matches!(w.access, Access::Write | Access::ReadWrite)
                                    // Before the use, or in a loop around it: the next turn.
                                    && (w.range.start() < r.start() || n.ancestors().take_while(|a| a != &home).any(|a| matches!(a.kind(), WHILE_STAT | REPEAT_STAT | NUMERIC_FOR_STAT | GENERIC_FOR_STAT) && a.text_range().contains_range(w.range)))
                            })
                    });
                    (held, true)
                }
                CALL_EXPR if list => (n.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.first_child()).is_some_and(|a| same(&a)), false),
                _ => (false, false),
            };
            if hit && guarded(&n, value) {
                return true;
            }
        }
        false
    }

    /// The outermost expression whose value is still the length `len` (or 0 /
    /// nil when the list is missing): through `(...)`, `x and #rows`,
    /// `#rows or e` (a number is never false) and `(x and #rows) or 0`.
    fn length_value(&self, len: &SyntaxNode) -> SyntaxNode {
        let zero = |e: Option<SyntaxNode>| e.is_some_and(|e| e.kind() == LITERAL_EXPR && self.text[e.text_range()].trim() == "0");
        let (mut v, mut pure) = (len.clone(), true);
        while let Some(p) = v.parent() {
            let first = p.first_child().as_ref() == Some(&v);
            if p.kind() == PAREN_EXPR {
            } else if p.kind() == BINARY_EXPR && has_op(&p, &[AND_KW]) && !first {
                pure = false;
            } else if p.kind() == BINARY_EXPR && has_op(&p, &[OR_KW]) && first && (pure || zero(p.last_child())) {
                pure = true;
            } else {
                break;
            }
            v = p;
        }
        v
    }

    /// The local `#rows` is the value of (`local a, n = x, #rows`: `n`; also
    /// `(#rows)` and `rows and #rows or 0`).
    fn length_local(&self, len: &SyntaxNode) -> Option<usize> {
        let value = self.length_value(len);
        let list = value.parent().filter(|l| l.kind() == EXPR_LIST)?;
        let stat = list.parent().filter(|l| l.kind() == LOCAL_STAT)?;
        let i = list.children().position(|c| c == value)?;
        let local = stat.children().filter(|c| c.kind() == LOCAL_NAME).nth(i)?;
        // The name, not one of its attribute (`local <const> n`).
        let name = local.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME)?;
        self.decl_at(name.text_range())
    }

    /// `cfx.strict`: `rows[1]` of a local holding a list of rows that may be
    /// empty (a plugin's `SELECT` call), never written again and read in the
    /// function that declares it, which no earlier condition tests after the
    /// call (see `index_tested`).
    fn rows_index(&self, e: &SyntaxNode) -> bool {
        if !self.ts_strict.get() || e.kind() != INDEX_EXPR || !e.children_with_tokens().any(|c| c.kind() == L_BRACK) {
            return false;
        }
        let (Some(object), Some(key)) = (e.first_child(), e.children().nth(1)) else { return false };
        if key.kind() != LITERAL_EXPR || key.first_token().is_none_or(|t| t.kind() != NUMBER) {
            return false;
        }
        let call = match object.kind() {
            // `MySQL.query.await(q)[1]`: straight from the call.
            CALL_EXPR => object,
            NAME_EXPR => {
                let Some(Target::Decl(d)) = object.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target) else { return false };
                // An upvalue: the code between the call and this function's calls is
                // not followed (as `need-check-nil`). Written again: another value.
                let home = e.ancestors().find(|a| a.kind() == FUNC_BODY).map(|b| b.text_range());
                if home.is_some_and(|b| !b.contains_range(self.names.decls[d].range))
                    || self.names.refs.iter().any(|r| r.target == Target::Decl(d) && matches!(r.access, Access::Write | Access::ReadWrite))
                {
                    return false;
                }
                let Some(call) = call_of(self, d).filter(|c| c.kind() == CALL_EXPR) else { return false };
                call
            }
            _ => return false,
        };
        let Some(callee) = call.first_child().filter(|c| c.kind() == INDEX_EXPR) else { return false };
        // The system's own table, not a local of the same name.
        let root = callee.first_token().and_then(|t| self.ref_at(t.text_range()));
        if root.is_some_and(|r| r.target != Target::Global) {
            return false;
        }
        let path: String = self.text[callee.text_range()].split_whitespace().collect();
        if !crate::plugins::ALL.iter().any(|p| p.rows_may_be_empty(&path, &call, self.text)) {
            return false;
        }
        !self.index_tested(e, call.text_range().end(), true)
    }

    /// `map[k]` with a key that is not a literal, on a `table<K, V>`, a
    /// `{ [K]: V }` or a class with `---@field [K] V` (not an array: `t[i]`
    /// in `for i = 1, #t` is set).
    fn map_read(&self, e: &SyntaxNode) -> bool {
        if e.kind() != INDEX_EXPR || !e.children_with_tokens().any(|c| c.kind() == L_BRACK) {
            return false;
        }
        let (Some(object), Some(key)) = (e.first_child(), e.children().nth(1)) else { return false };
        if key.kind() == LITERAL_EXPR || self.own_pairs_key(&object, &key) {
            return false;
        }
        match non_nil(self.expr_type(&object)) {
            T::Generic(g, args) => g == "table" && args.len() == 2,
            T::Table(fields) => fields.iter().any(|f| matches!(f.key, Key::Index(_))),
            T::Name(c) => self.class_def(&c).is_some_and(|d| !d.indexes.is_empty()),
            _ => false,
        }
    }

    /// `for k in pairs(t) do ... t[k] ... end`: a key of the table itself
    /// (`k` not written in the loop; `t` the same text).
    fn own_pairs_key(&self, object: &SyntaxNode, key: &SyntaxNode) -> bool {
        if key.kind() != NAME_EXPR {
            return false;
        }
        let Some(Target::Decl(d)) = key.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target) else { return false };
        let decl = &self.names.decls[d];
        let Some(tok) = crate::util::token_at(&self.root, decl.range.start()) else { return false };
        let Some(lp) = tok.parent_ancestors().find(|a| a.kind() == GENERIC_FOR_STAT) else { return false };
        // The first name of the loop.
        if lp.descendants_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).map(|t| t.text_range()) != Some(decl.range) {
            return false;
        }
        let Some(iter) = lp.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()) else { return false };
        let Some(callee) = iter.first_child().filter(|_| iter.kind() == CALL_EXPR) else { return false };
        if !matches!(self.builtin(&callee).as_ref(), "pairs" | "ipairs") {
            return false;
        }
        let Some(over) = iter.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.first_child()) else { return false };
        let text = |n: &SyntaxNode| self.text[n.text_range()].split_whitespace().collect::<String>();
        let written = self.names.refs.iter().any(|r| r.target == Target::Decl(d) && matches!(r.access, Access::Write | Access::ReadWrite));
        text(&over) == text(object) && !written
    }

    /// A value that is never nil or false: a string or number literal, or
    /// a value whose known type has neither.
    /// For `a and b or ...` with `b` always truthy: what `a` being false says
    /// of local `d` (a type test only).
    fn and_test_false(&self, l: &SyntaxNode, d: usize) -> Option<Effect> {
        if l.kind() != BINARY_EXPR || !has_op(l, &[AND_KW]) {
            return None;
        }
        let (a, b) = (l.first_child()?, l.last_child()?);
        let truthy = self.surely_truthy(&b)
            || (matches!(b.kind(), CALL_EXPR | METHOD_CALL_EXPR) && {
                let t = self.expr_type(&b);
                !has_unknown(&t) && !mentions_any(&t) && always_truthy(&t)
            });
        if !truthy {
            return None;
        }
        self.type_effect(&a, d, false)
    }

    fn surely_truthy(&self, e: &SyntaxNode) -> bool {
        if e.kind() == LITERAL_EXPR {
            return e.first_token().is_some_and(|t| matches!(t.kind(), STRING | NUMBER | TRUE_KW));
        }
        if !matches!(e.kind(), NAME_EXPR | INDEX_EXPR | PAREN_EXPR) {
            return false;
        }
        let t = self.expr_type(e);
        !has_unknown(&t) && !mentions_any(&t) && members_of(&t).iter().all(|m| !is(m, "nil") && !is(m, "boolean") && !matches!(m, T::Bool(false)))
    }

    /// What `cond` having the value `truth` says of local `d` being falsy:
    /// `Falsy` (`x` false, `not x` true), `Nil` (`x == nil` true).
    fn falsy_when(&self, cond: &SyntaxNode, d: usize, truth: bool) -> Option<Effect> {
        let is_d = |n: &SyntaxNode| {
            n.kind() == NAME_EXPR && n.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Decl(d))
        };
        match cond.kind() {
            PAREN_EXPR => self.falsy_when(&cond.first_child()?, d, truth),
            NAME_EXPR if is_d(cond) => (!truth).then_some(Effect::Falsy),
            NAME_EXPR => self.falsy_when(&self.condition_alias(cond, d)?, d, truth),
            UNARY_EXPR if cond.first_token().is_some_and(|t| t.kind() == NOT_KW) => self.falsy_when(&cond.first_child()?, d, !truth),
            BINARY_EXPR => {
                let mut kids = cond.children();
                let (l, r) = (kids.next()?, kids.next()?);
                let op = cond.children_with_tokens().filter_map(|x| x.into_token()).find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))?.kind();
                let nil_side = |a: &SyntaxNode, b: &SyntaxNode| is_d(a) && b.kind() == LITERAL_EXPR && b.first_token().is_some_and(|t| t.kind() == NIL_KW);
                match op {
                    // Both sides true, or both false.
                    AND_KW if truth => self.falsy_when(&l, d, true).or_else(|| self.falsy_when(&r, d, true)),
                    OR_KW if !truth => self.falsy_when(&l, d, false).or_else(|| self.falsy_when(&r, d, false)),
                    EQ2 if truth && (nil_side(&l, &r) || nil_side(&r, &l)) => Some(Effect::Nil),
                    NEQ if !truth && (nil_side(&l, &r) || nil_side(&r, &l)) => Some(Effect::Nil),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// What a condition that `checks` local `d` guarantees: truthiness, or
    /// only not-nil when it compares with nil (`x ~= nil` keeps `false`).
    fn guard(&self, cond: &SyntaxNode, d: usize) -> Effect {
        fn by_truth(inf: &Infer, c: &SyntaxNode, d: usize) -> bool {
            match c.kind() {
                PAREN_EXPR | UNARY_EXPR => c.first_child().is_some_and(|i| by_truth(inf, &i, d)),
                NAME_EXPR => inf.condition_alias(c, d).is_none_or(|e| by_truth(inf, &e, d)),
                // `x == nil` says nothing of `false`; `a and b` / `a or b` as their sides.
                BINARY_EXPR => {
                    c.children_with_tokens().filter_map(|x| x.into_token()).any(|t| matches!(t.kind(), AND_KW | OR_KW))
                        && c.children().any(|k| inf.checks(&k, d).is_some() && by_truth(inf, &k, d))
                }
                _ => false,
            }
        }
        if by_truth(self, cond, d) { Effect::Truthy } else { Effect::NonNil }
    }

    /// `---@cast` of local `d` in the comments `s` starts with.
    fn cast_of(&self, s: &SyntaxNode, d: usize) -> Option<Effect> {
        self.cast_in(stat_tags(self.text, s), d)
    }

    /// `---@cast` lines standing alone (blank lines around them) right before
    /// the statement `s`.
    fn detached_cast(&self, s: &SyntaxNode, d: usize) -> Option<Effect> {
        self.cast_in(self.detached_tags(s), d)
    }

    /// The doc tags of comment lines standing alone right before `s`.
    fn detached_tags(&self, s: &SyntaxNode) -> Vec<Tag> {
        let mut lines = Vec::new();
        let mut at = s.prev_sibling_or_token();
        while let Some(rowan::NodeOrToken::Token(t)) = at {
            match t.kind() {
                COMMENT => {
                    if let Some(rest) = self.text[t.text_range()].strip_prefix("--") {
                        lines.push((t.text_range().start() + TextSize::from(2), rest));
                    }
                }
                WHITESPACE => {}
                _ => break,
            }
            at = t.prev_sibling_or_token();
        }
        if !lines.iter().any(|(_, l)| l.contains("@cast")) {
            return Vec::new();
        }
        lines.reverse();
        crate::luacats::parse_lines(lines).0.into_iter().map(|t| t.tag).collect()
    }

    fn cast_in(&self, tags: Vec<Tag>, d: usize) -> Option<Effect> {
        let decl = &self.names.decls[d];
        let n = &self.text[decl.range];
        let ops: Vec<(char, T)> = tags
            .into_iter()
            .filter_map(|t| match t {
                Tag::Cast { name, ops } if name == n => Some(ops),
                _ => None,
            })
            .flatten()
            .collect();
        (!ops.is_empty()).then_some(Effect::Cast(ops))
    }

    /// `type(x) == 'string'` (either side): the type named.
    /// `type(x)` compared with the string `lit`: that string.
    fn type_test(&self, call: &SyntaxNode, lit: &SyntaxNode, d: usize) -> Option<String> {
        if call.kind() != CALL_EXPR || self.builtin(&call.first_child()?) != "type" {
            return None;
        }
        let arg = call.children().find(|c| c.kind() == ARG_LIST)?.first_child()?;
        let is_d = arg.kind() == NAME_EXPR && arg.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Decl(d));
        if !is_d || lit.kind() != LITERAL_EXPR {
            return None;
        }
        crate::util::unquote(&self.text[lit.text_range()]).map(str::to_string)
    }

    /// `not x and x`: both that `x` is nil and that it is set.
    fn contradicts(&self, cond: &SyntaxNode, d: usize) -> bool {
        let mut c = cond.clone();
        while c.kind() == PAREN_EXPR && let Some(i) = c.first_child() {
            c = i;
        }
        if c.kind() != BINARY_EXPR || !c.children_with_tokens().filter_map(|x| x.into_token()).any(|t| t.kind() == AND_KW) {
            return false;
        }
        let sides: Vec<Option<bool>> = c.children().map(|k| self.checks(&k, d)).collect();
        sides.contains(&Some(true)) && sides.contains(&Some(false))
    }

    /// `obj.type == 'a'` (`truth`: the condition held) where exactly one class
    /// of `obj`'s type has a `type` field taking `'a'`: that class, or not it
    /// (LuaLS keeps it when the field takes other values too).
    fn field_effect(&self, cond: &SyntaxNode, d: usize, truth: bool) -> Option<Effect> {
        match cond.kind() {
            PAREN_EXPR => return self.field_effect(&cond.first_child()?, d, truth),
            UNARY_EXPR if cond.first_token().is_some_and(|t| t.kind() == NOT_KW) => return self.field_effect(&cond.first_child()?, d, !truth),
            INDEX_EXPR if self.ts_strict.get() => return self.field_truth_effect(cond, d, truth),
            BINARY_EXPR => {}
            _ => return None,
        }
        let mut kids = cond.children();
        let (l, r) = (kids.next()?, kids.next()?);
        let op = cond.children_with_tokens().filter_map(|x| x.into_token()).find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))?.kind();
        if op == AND_KW {
            return if truth { self.field_effect(&l, d, true).or_else(|| self.field_effect(&r, d, true)) } else { None };
        }
        if !matches!(op, EQ2 | NEQ) {
            return None;
        }
        let (field, lit) = if l.kind() == LITERAL_EXPR { (r, l) } else { (l, r) };
        let lit = literal_type(&lit)?;
        if field.kind() != INDEX_EXPR {
            return None;
        }
        let object = field.first_child().filter(|o| o.kind() == NAME_EXPR)?;
        if object.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target) != Some(Target::Decl(d)) {
            return None;
        }
        let key = field.children_with_tokens().filter_map(|x| x.into_token()).filter(|t| t.kind() == NAME).last()?;
        let mut hits = Vec::new();
        for m in members_of(&self.decl_type(d)).iter().flat_map(|m| members_of(&self.expand(m))) {
            let T::Name(c) = &m else { continue };
            let Some(f) = self.class_def(c).and_then(|def| def.fields.iter().find(|f| f.name == key.text()).cloned()) else { continue };
            let vals = members_of(&self.expand(&f.ty));
            if vals.contains(&lit) {
                hits.push((m.clone(), vals.len() > 1));
            }
        }
        let [(class, in_union)] = hits.as_slice() else { return None };
        if (op == EQ2) == truth {
            Some(Effect::Narrow(class.clone()))
        } else {
            (!in_union).then(|| Effect::Drop(class.clone()))
        }
    }

    /// `if obj.show then` (`cfx.strict`, as TypeScript narrows on a truthy
    /// discriminant): the classes of `obj`'s type whose `show` can be truthy
    /// (`truth`) or falsy; the one class left, or the one class ruled out.
    /// Every class must declare the field.
    fn field_truth_effect(&self, field: &SyntaxNode, d: usize, truth: bool) -> Option<Effect> {
        let object = field.first_child().filter(|o| o.kind() == NAME_EXPR)?;
        if object.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target) != Some(Target::Decl(d)) {
            return None;
        }
        let key = crate::lint::field_name(field)?;
        let mut kept = Vec::new();
        let mut dropped = Vec::new();
        let members: Vec<T> = members_of(&self.decl_type(d)).iter().flat_map(|m| members_of(&self.expand(m))).filter(|m| !is(m, "nil")).collect();
        if members.len() < 2 {
            return None;
        }
        for m in members {
            let T::Name(c) = &m else { return None };
            let f = self.class_def(c)?.fields.iter().find(|f| f.name == key.text()).cloned()?;
            let vals = members_of(&self.expand(&f.ty));
            let falsy = |v: &T| matches!(v, T::Bool(false)) || is(v, "nil") || is(v, "boolean") || is(v, "any") || is(v, "unknown");
            let fits = if truth { vals.iter().any(|v| !matches!(v, T::Bool(false)) && !is(v, "nil")) } else { vals.iter().any(falsy) };
            if fits { kept.push(m) } else { dropped.push(m) }
        }
        match (kept.as_slice(), dropped.as_slice()) {
            ([one], [_, ..]) => Some(Effect::Narrow(one.clone())),
            ([_, _, ..], [one]) => Some(Effect::Drop(one.clone())),
            _ => None,
        }
    }

    fn type_check(&self, cond: &SyntaxNode, d: usize) -> Option<T> {
        if cond.kind() == PAREN_EXPR {
            return self.type_check(&cond.first_child()?, d);
        }
        if cond.kind() == NAME_EXPR {
            return self.type_check(&self.condition_alias(cond, d)?, d);
        }
        if cond.kind() != BINARY_EXPR {
            return None;
        }
        let mut kids = cond.children();
        let (l, r) = (kids.next()?, kids.next()?);
        let op = cond.children_with_tokens().filter_map(|x| x.into_token()).find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))?.kind();
        // `x ~= nil and type(x) == 'number'`: both sides hold.
        if op == AND_KW {
            return self.type_check(&l, d).or_else(|| self.type_check(&r, d));
        }
        // `type(x) == 'integer' or type(x) == 'boolean'`: either.
        if op == OR_KW {
            return Some(union(vec![self.type_check(&l, d)?, self.type_check(&r, d)?]));
        }
        if op != EQ2 {
            return None;
        }
        let is_d = |n: &SyntaxNode| n.kind() == NAME_EXPR && n.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Decl(d));
        // `x == 1`: the literal (LuaLS narrows to its name; a union of literals,
        // `'a'|'b'|'c'`, keeps the one tested, see `Effect::Narrow`).
        for (a, b) in [(&l, &r), (&r, &l)] {
            if is_d(a)
                && let Some(t) = literal_type(b)
            {
                return Some(t);
            }
        }
        let side = |call: &SyntaxNode, lit: &SyntaxNode| -> Option<T> {
            // `local tp = type(x)`, then `tp == 'integer'`.
            let call = if call.kind() == NAME_EXPR { self.local_value(call)? } else { call.clone() };
            let call = &call;
            if call.kind() != CALL_EXPR || self.builtin(&call.first_child()?) != "type" {
                return None;
            }
            let arg = call.children().find(|c| c.kind() == ARG_LIST)?.first_child()?;
            let is_d = arg.kind() == NAME_EXPR && arg.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Decl(d));
            if !is_d {
                return None;
            }
            crate::util::unquote(&self.text[lit.text_range()]).map(name)
        };
        side(&l, &r).or_else(|| side(&r, &l))
    }

    /// What a `type(x)` test, or a comparison of `x` with a literal, having the
    /// value `truth` says of local `d`: `Narrow` (`type(x) ~= 'string'` false,
    /// `x ~= 'a'` false), `Exclude` (`type(x) == 'table'` false, `x == 'a'`
    /// false: `'a'|'b'` is `'b'`); `nil` tests are left to `checks`.
    fn type_effect(&self, cond: &SyntaxNode, d: usize, truth: bool) -> Option<Effect> {
        // Both sides hold: what each says, in turn.
        let both = |a: Option<Effect>, b: Option<Effect>| match (a, b) {
            (Some(a), Some(b)) => Some(Effect::Then(vec![a, b])),
            (a, b) => a.or(b),
        };
        match cond.kind() {
            PAREN_EXPR => self.type_effect(&cond.first_child()?, d, truth),
            NAME_EXPR => match self.condition_alias(cond, d) {
                Some(a) => self.type_effect(&a, d, truth),
                None => self.sibling_effect(cond, d, truth),
            },
            UNARY_EXPR if cond.first_token().is_some_and(|t| t.kind() == NOT_KW) => self.type_effect(&cond.first_child()?, d, !truth),
            BINARY_EXPR => {
                let mut kids = cond.children();
                let (l, r) = (kids.next()?, kids.next()?);
                let op = cond.children_with_tokens().filter_map(|x| x.into_token()).find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))?.kind();
                // `err == nil` / `err ~= nil`: as `not err` / `err` for a
                // sibling whose values are never `false`.
                if matches!(op, EQ2 | NEQ) {
                    let nil = |n: &SyntaxNode| n.kind() == LITERAL_EXPR && n.first_token().is_some_and(|t| t.kind() == NIL_KW);
                    let other = if nil(&r) { Some(&l) } else if nil(&l) { Some(&r) } else { None };
                    if let Some(o) = other.filter(|o| o.kind() == NAME_EXPR)
                        && let Some(f) = self.sibling_effect_nil(o, d, (op == NEQ) == truth)
                    {
                        return Some(f);
                    }
                }
                // Both sides true, or both false: what each says, a nil test
                // included (`not x or x == ''` false: set, and not `''`).
                let sides = |v: bool| {
                    let (a, b) = (self.type_effect(&l, d, v), self.type_effect(&r, d, v));
                    if a.is_none() && b.is_none() {
                        return None;
                    }
                    let nil = |s: &SyntaxNode| (self.checks(s, d) == Some(v)).then(|| self.guard(s, d));
                    both(a.or_else(|| nil(&l)), b.or_else(|| nil(&r)))
                };
                match op {
                    AND_KW if truth => sides(true),
                    OR_KW if !truth => sides(false),
                    // `x == 'a' or x == K` true: one side held, each says x is set.
                    OR_KW => match (self.type_effect(&l, d, true)?, self.type_effect(&r, d, true)?) {
                        (a @ (Effect::Narrow(_) | Effect::Truthy), b @ (Effect::Narrow(_) | Effect::Truthy)) => Some(Effect::Any(vec![a, b])),
                        _ => None,
                    },
                    EQ2 | NEQ => {
                        let is_d = |n: &SyntaxNode| {
                            n.kind() == NAME_EXPR && n.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Decl(d))
                        };
                        if let Some(lit) = [(&l, &r), (&r, &l)].into_iter().find(|(a, _)| is_d(a)).and_then(|(_, b)| literal_type(b)) {
                            return Some(if (op == EQ2) == truth { Effect::Narrow(lit) } else { Effect::Exclude(lit) });
                        }
                        // `x == K` true, with `K` never nil or false: x is set (only
                        // that way round: `x ~= K` says nothing of x being nil).
                        if (op == EQ2) == truth && [(&l, &r), (&r, &l)].into_iter().any(|(a, b)| is_d(a) && !is_d(b) && self.surely_truthy(b)) {
                            return Some(Effect::Truthy);
                        }
                        let lit = self.type_name_test(&l, &r, d).or_else(|| self.type_name_test(&r, &l, d))?;
                        if lit == "nil" {
                            return None;
                        }
                        Some(if (op == EQ2) == truth { Effect::Narrow(name(&lit)) } else { Effect::Exclude(name(&lit)) })
                    }
                    _ => None,
                }
            }
            CALL_EXPR => self.guard_effect(cond, d, truth),
            _ => None,
        }
    }

    /// `isNumber(x)` with `local function isNumber(v) return type(v) ==
    /// 'number' and v == v end`: what the function's one `return` says of
    /// the parameter `x` is given as, said of `x` (a type guard).
    fn guard_effect(&self, call: &SyntaxNode, d: usize, truth: bool) -> Option<Effect> {
        let depth = self.depth.get();
        if depth >= MAX_DEPTH {
            self.guess();
            return None;
        }
        let args: Vec<SyntaxNode> = call.children().find(|c| c.kind() == ARG_LIST)?.children().collect();
        let k = args.iter().position(|a| a.kind() == NAME_EXPR && a.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Decl(d)))?;
        let callee = call.first_child()?;
        // A declared predicate: `T` when true; when false, not `T` for
        // `.tlua` `v is T` (TypeScript) and nothing for `TypeGuard<T>`
        // (EmmyLua narrows only the true branch).
        if let Some(r) = self.callee_info(&callee).and_then(|c| c.rets.into_iter().next())
            && let Some((i, t)) = self.predicate(&r)
        {
            let exact = matches!(&r, T::Generic(n, _) if n == crate::luacats::OP_IS);
            return (i == k && (truth || exact)).then_some(if truth { Effect::Narrow(t) } else { Effect::Exclude(t) });
        }
        // A function of another file: the guard its summary holds.
        let Some(body) = self.function_body(&callee) else {
            let key = format!("{} guard", ext_call_key(self.text, self.names, call)?);
            let g = self.ext_funs_at(&callee, &key, None)?;
            let p = g.first()?.params.first()?;
            return (truth && p.name.parse::<usize>().ok()? == k).then(|| p.ty.clone().map(Effect::Narrow)).flatten();
        };
        let stats: Vec<SyntaxNode> = body.children().find(|c| c.kind() == BLOCK)?.children().collect();
        let [ret] = stats.as_slice() else { return None };
        let values: Vec<SyntaxNode> = ret.children().find(|c| c.kind() == EXPR_LIST).filter(|_| ret.kind() == RETURN_STAT)?.children().collect();
        let [e] = values.as_slice() else { return None };
        let param = body.children().find(|c| c.kind() == PARAM_LIST)?.children().filter(|p| p.kind() == PARAM).nth(k)?;
        let pd = self.decl_at(param.first_token().filter(|t| t.kind() == NAME)?.text_range())?;
        self.depth.set(depth + 1);
        let effect = self.type_effect(e, pd, truth);
        self.depth.set(depth);
        // Only what holds of any value: a type, truthiness.
        effect.filter(|f| matches!(f, Effect::Narrow(_) | Effect::Exclude(_) | Effect::Truthy | Effect::NonNil | Effect::Then(_) | Effect::Any(_)))
    }

    /// The type of the value a `typeof x` names: a local of the file's top
    /// level (its doc type, else its value's), else a global. None when unknown.
    fn value_type_by_name(&self, x: &str) -> Option<T> {
        let block = self.root.children().find(|c| c.kind() == BLOCK)?;
        for stat in block.children().filter(|s| matches!(s.kind(), LOCAL_STAT | LOCAL_FUNCTION_STAT)) {
            // `local function f()`: its signature.
            if stat.kind() == LOCAL_FUNCTION_STAT {
                if stat.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME).is_some_and(|t| t.text() == x) {
                    return self.body_fun(&stat.children().find(|c| c.kind() == FUNC_BODY)?);
                }
                continue;
            }
            let names: Vec<SyntaxNode> = stat.children().filter(|c| c.kind() == LOCAL_NAME).collect();
            let Some(i) = names.iter().position(|n| self.text[n.text_range()].split_whitespace().next() == Some(x)) else { continue };
            if let Some(t) = match crate::luacats::own(&stat_tags(self.text, &stat)) {
                Some(crate::luacats::Own::Type(tys)) => tys.get(i).cloned(),
                Some(crate::luacats::Own::Class(c)) if i == 0 => Some(name(c)),
                _ => None,
            } && !is(&t, "const")
                && !matches!(&t, T::Generic(n, a) if n == crate::luacats::OP_TYPEOF && a.first().is_some_and(|p| matches!(p, T::Name(p) if p.split('.').next() == Some(x))))
            {
                return Some(t);
            }
            let value = stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i)?;
            let shape = self.value_shape(&value, 0);
            // A table no code assigns again, built in steps: the fields the
            // file writes on it by name too (`M.x = v`, `function M.f()`,
            // `function M:m()`), as its own reads see them.
            return match (shape, self.decl_at(names[i].first_token()?.text_range())) {
                (Some(T::Table(fields)), Some(d)) if value.kind() == TABLE_EXPR && !self.written_decls().contains(&d) => {
                    let mut fields = self.written_fields(d, fields);
                    // Keys the code cannot name (`M[k] = v`, a metatable):
                    // any other key reads as `any`.
                    if self.keys_unnamed(d) {
                        fields.push(crate::luacats::TableField { key: Key::Index(name("string")), ty: name("any"), optional: false });
                    }
                    Some(T::Table(fields))
                }
                (shape, _) => shape,
            };
        }
        // `function F()` of this file: its signature.
        if let Some(body) = self.file_functions().get(x) {
            return self.body_fun(body);
        }
        // A global this file writes: its value; another file's: its type there.
        let write = self.names.refs.iter().find(|r| r.target == Target::Global && r.access == Access::Write && &self.text[r.range] == x);
        let e = write.and_then(|w| crate::util::token_at(&self.root, w.range.start())).and_then(|t| t.parent());
        match e.and_then(|e| self.write_value(&e)) {
            Some(value) => self.value_shape(&value, 0),
            None => Some(self.global_type(x)).filter(|t| !has_unknown(t)),
        }
    }

    /// Whether code may give local table `d` keys no name shows: a computed
    /// write (`M[k] = v`, `self[k] = v` in `function M:m()`), or `M` given to
    /// a call other than `KEY_SAFE_CALLS` (`setmetatable`, `rawset`, a mixin).
    fn keys_unnamed(&self, d: usize) -> bool {
        self.names.refs.iter().filter(|r| r.target == Target::Decl(d)).any(|r| {
            let Some(user) = crate::util::token_at(&self.root, r.range.start()).and_then(|t| t.parent()) else { return false };
            if user.kind() == FUNC_NAME {
                return self.self_keys(&user).is_none();
            }
            let Some(at) = user.parent() else { return false };
            match at.kind() {
                INDEX_EXPR => at.first_child().as_ref() == Some(&user) && at.parent().is_some_and(|p| p.kind() == VAR_LIST) && crate::lint::field_name(&at).is_none(),
                ARG_LIST => !self.arg_keeps_keys(&user, &at),
                _ => false,
            }
        })
    }

    /// Whether a table given as argument `arg` of the call `list` belongs to
    /// keeps its keys: `KEY_SAFE_CALLS`, and the metatable of
    /// `setmetatable(obj, M)` (only `obj` gets one); not a local of that name.
    fn arg_keeps_keys(&self, arg: &SyntaxNode, list: &SyntaxNode) -> bool {
        let Some(callee) = list.parent().and_then(|c| c.first_child()) else { return false };
        if callee.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| matches!(r.target, Target::Decl(_))) {
            return false;
        }
        let name = self.builtin(&callee);
        KEY_SAFE_CALLS.contains(&&*name) || (name == "setmetatable" && list.first_child().as_ref() != Some(arg))
    }

    /// The keys `function M:m()` (`fname`) writes on `self` by name; None
    /// when it may give it others (`self[k] = v`, `self` passed on, returned
    /// or stored). Empty for `function M.f()` and for `function M.sub:m()`,
    /// whose `self` is `M.sub`.
    fn self_keys(&self, fname: &SyntaxNode) -> Option<Vec<String>> {
        if fname.children_with_tokens().filter(|e| e.kind() == NAME).count() != 2 {
            return Some(Vec::new());
        }
        let Some(colon) = fname.children_with_tokens().find(|e| e.kind() == COLON) else { return Some(Vec::new()) };
        let Some(me) = self.names.decls.iter().position(|d| d.kind == DeclKind::SelfParam && d.range == colon.text_range()) else { return Some(Vec::new()) };
        let mut keys = Vec::new();
        for r in self.names.refs.iter().filter(|r| r.target == Target::Decl(me)) {
            let user = crate::util::token_at(&self.root, r.range.start())?.parent()?;
            let at = user.parent()?;
            match at.kind() {
                INDEX_EXPR if at.first_child().as_ref() == Some(&user) => {
                    if at.parent().is_some_and(|p| p.kind() == VAR_LIST) {
                        keys.push(crate::lint::field_name(&at)?.text().to_string());
                    }
                }
                METHOD_CALL_EXPR if at.first_child().as_ref() == Some(&user) => {}
                ARG_LIST if self.arg_keeps_keys(&user, &at) => {}
                _ => return None,
            }
        }
        Some(keys)
    }

    /// `fields` (a local table's constructor), then each field the file writes
    /// on local `d` by name, first write kept: `function M.f()` / `M:m()` as
    /// its signature (a method takes `self` first), `M.x = v` as `v`'s type.
    fn written_fields(&self, d: usize, mut fields: Vec<crate::luacats::TableField>) -> Vec<crate::luacats::TableField> {
        let mut writes: Vec<(TextSize, String, SyntaxNode)> = self
            .name_field_writes()
            .iter()
            .filter(|(k, _)| !k.is_empty())
            .flat_map(|(k, ws)| ws.iter().filter(|(r, _)| self.ref_at(*r).is_some_and(|r| r.target == Target::Decl(d))).map(move |(_, n)| (n.text_range().start(), k.clone(), n.clone())))
            .collect();
        writes.sort_by_key(|(at, ..)| *at);
        for (_, key, node) in writes {
            if fields.iter().any(|f| matches!(&f.key, Key::Name(k) if *k == key)) {
                continue;
            }
            let ty = if node.kind() == FUNC_NAME {
                let method = node.children_with_tokens().any(|e| e.kind() == COLON);
                let body = node.parent().and_then(|s| s.children().find(|c| c.kind() == FUNC_BODY));
                match body.and_then(|b| self.body_fun(&b)) {
                    Some(T::Fun(mut f)) if method => {
                        f.params.insert(0, crate::luacats::FunParam { name: "self".to_string(), ty: None, optional: false });
                        Some(T::Fun(f))
                    }
                    t => t,
                }
            } else {
                let list = node.parent();
                let i = list.as_ref().and_then(|l| l.children().position(|c| c == node));
                let value = list.and_then(|l| l.parent()).and_then(|s| s.children().find(|c| c.kind() == EXPR_LIST)).and_then(|e| e.children().nth(i?));
                value.and_then(|v| self.value_shape(&v, 1)).map(|t| widen_deep(&t))
            };
            fields.push(crate::luacats::TableField { key: Key::Name(key), ty: ty.unwrap_or_else(unknown), optional: false });
        }
        fields
    }

    /// A function's signature as a `fun(...)` type, from its docs or inline
    /// types (None for a generic one).
    fn body_fun(&self, body: &SyntaxNode) -> Option<T> {
        let info = self.body_info(body);
        if !info.generics.is_empty() {
            return None;
        }
        let names = body.children().find(|c| c.kind() == PARAM_LIST).map(|l| l.children().filter(|p| p.kind() == PARAM).filter_map(|p| p.first_token()).map(|t| t.text().to_string()).collect()).unwrap_or_else(Vec::new);
        let params = names
            .into_iter()
            .zip(info.params)
            .map(|(n, ty)| crate::luacats::FunParam { optional: matches!(ty, Some(T::Optional(_))), name: n, ty })
            .collect();
        let rets = info.rets.into_iter().map(|ty| crate::luacats::FunRet { ty, name: None, optional: false }).collect();
        Some(T::Fun(Box::new(FunType { params, rets, is_async: false })))
    }

    /// `v as const`: a table constructor as a shape of `readonly` fields that
    /// keep their literal types (`{ kind = 'car' }` is `{ readonly kind: 'car' }`),
    /// a list as a tuple; any other value as the engine types it.
    fn const_shape(&self, v: &SyntaxNode, depth: usize) -> T {
        let v = unwrap_value(v.clone());
        if v.kind() != TABLE_EXPR || depth > 8 {
            return const_literal(&v).unwrap_or_else(|| self.expr_type_inner(&v));
        }
        let fields: Vec<SyntaxNode> = v.children().collect();
        if !fields.is_empty() && fields.iter().all(|f| f.kind() == FIELD_POS) {
            return T::Tuple(fields.iter().filter_map(|f| f.first_child()).map(|x| self.const_shape(&x, depth + 1)).collect());
        }
        let mut out = Vec::new();
        let mut pos = 0;
        for f in &fields {
            let Some(key) = const_key(f, &mut pos) else { continue };
            let Some(value) = f.children().last() else { continue };
            out.push(crate::luacats::TableField { key, ty: readonly(self.const_shape(&value, depth + 1)), optional: false });
        }
        T::Table(out)
    }

    /// A list or record constructor as the type an importer reads it with
    /// (`{ 'a', 'b' }` is `string[]`, `{ a = true }` is `{ a: boolean }`): None
    /// for an empty or mixed one, or one with a value it cannot type.
    fn ctor_shape(&self, v: &SyntaxNode) -> Option<T> {
        let v = unwrap_value(v.clone());
        if v.kind() != TABLE_EXPR {
            return None;
        }
        let fields: Vec<SyntaxNode> = v.children().collect();
        if fields.is_empty() {
            return None;
        }
        if fields.iter().all(|f| f.kind() == FIELD_POS) {
            let items: Vec<T> = fields.iter().filter_map(|f| f.first_child()).filter_map(|x| self.value_shape(&x, 1)).map(|t| widen_deep(&t)).collect();
            return (items.len() == fields.len()).then(|| T::Array(Box::new(union(items))));
        }
        if fields.iter().all(|f| f.kind() == FIELD_NAMED) {
            return self.value_shape(&v, 0).filter(|t| !has_unknown(t));
        }
        None
    }

    /// A value's type as `typeof` gives it: a table constructor as its shape
    /// (field values widened, `{ n = 5 }` is `{ n: integer }`), anything else
    /// as the engine types it.
    fn value_shape(&self, v: &SyntaxNode, depth: usize) -> Option<T> {
        // `as const` keeps its literals.
        if v.kind() == CAST_EXPR || cast_after(v).is_some() {
            return Some(self.expr_type(v)).filter(|t| !has_unknown(t));
        }
        // A function, or a name of a local one (`{ add = add }`): its
        // signature.
        if matches!(v.kind(), FUNCTION_EXPR | NAME_EXPR)
            && let Some(t) = self.function_body(v).and_then(|b| self.body_fun(&b))
        {
            return Some(t);
        }
        if v.kind() != TABLE_EXPR || depth > 8 {
            let t = self.expr_type(v);
            // `true` / `false` as `boolean`, as the literals of a mutable field.
            let t = if is(&t, "true") || is(&t, "false") { name("boolean") } else { t };
            return Some(t).filter(|t| !has_unknown(t));
        }
        let mut fields = Vec::new();
        for f in v.children().filter(|f| f.kind() == FIELD_NAMED) {
            let Some(key) = f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME) else { continue };
            let Some(value) = f.children().last() else { continue };
            let ty = self.value_shape(&value, depth + 1).map_or_else(unknown, |t| widen_deep(&t));
            fields.push(crate::luacats::TableField { key: Key::Name(key.text().to_string()), ty, optional: false });
        }
        Some(T::Table(fields))
    }

    /// The parameter a return type says something of, and its type: `v is T`
    /// (`.tlua`), `TypeGuard<T>` (EmmyLua's, of the first parameter).
    fn predicate(&self, r: &T) -> Option<(usize, T)> {
        match r {
            T::Generic(n, args) if n == crate::luacats::OP_IS => match args.as_slice() {
                [T::Int(i), t] => Some((usize::try_from(*i).ok()?, t.clone())),
                _ => None,
            },
            T::Generic(n, args) if n == "TypeGuard" && self.is_type_op(n) => Some((0, args.first()?.clone())),
            _ => None,
        }
    }

    /// `type(x)` (or a local holding it) compared with a string: that string.
    fn type_name_test(&self, call: &SyntaxNode, lit: &SyntaxNode, d: usize) -> Option<String> {
        let call = if call.kind() == NAME_EXPR { self.local_value(call)? } else { call.clone() };
        if lit.kind() != LITERAL_EXPR {
            return None;
        }
        self.type_test(&call, lit, d)
    }

    /// `if c then x = f(); if not x then return end else ... end` where no
    /// condition tests `x`: what each branch that goes on past the `if` leaves
    /// at its end (its statements' effects in order), together; a branch that
    /// returns, breaks or raises adds nothing, a missing `else` the type before
    /// the `if`. None when no branch does anything to `x`, or `x` is an upvalue.
    fn branches_effect(&self, s: &SyntaxNode, d: usize) -> Option<Effect> {
        // An upvalue's type on entry leaves out what its own function writes:
        // only a local of the function the `if` is in.
        let home = s.ancestors().find(|a| a.kind() == FUNC_BODY);
        if crate::util::token_at(&self.root, self.names.decls[d].range.start()).and_then(|t| t.parent_ancestors().find(|a| a.kind() == FUNC_BODY)) != home {
            return None;
        }
        let conds: Vec<SyntaxNode> = std::iter::once(s.first_child()?).chain(s.children().filter(|c| c.kind() == ELSEIF_CLAUSE).filter_map(|c| c.first_child())).collect();
        if conds.iter().any(|c| self.checks(c, d).is_some() || self.type_effect(c, d, true).is_some() || self.field_effect(c, d, true).is_some()) {
            return None;
        }
        let blocks: Vec<SyntaxNode> = std::iter::once(s.children().find(|c| c.kind() == BLOCK)?)
            .chain(s.children().filter(|c| matches!(c.kind(), ELSEIF_CLAUSE | ELSE_CLAUSE)).filter_map(|c| c.children().find(|b| b.kind() == BLOCK)))
            .collect();
        let has_else = s.children().any(|c| c.kind() == ELSE_CLAUSE);
        let mut any = false;
        let mut kept: Vec<Effect> = Vec::new();
        for block in &blocks {
            let stats: Vec<SyntaxNode> = block.children().collect();
            let leaves = stats.last().is_some_and(|l| {
                matches!(l.kind(), RETURN_STAT | BREAK_STAT | GOTO_STAT)
                    || l.kind() == CALL_STAT && l.first_child().and_then(|c| c.first_child()).is_some_and(|c| matches!(self.builtin(&c).as_ref(), "error" | "os.exit"))
            });
            // Casts are left out: a cast in a branch may name a local of the
            // branch that hides `x`.
            let effects: Vec<Effect> = stats.iter().filter_map(|st| self.stat_effect(st, d)).collect();
            any |= !effects.is_empty();
            if !leaves {
                kept.push(Effect::Then(effects));
            }
        }
        if !has_else {
            kept.push(Effect::Then(Vec::new()));
        }
        (any && !kept.is_empty()).then_some(Effect::Any(kept))
    }

    /// What a condition tells of local `d` where it held (`truth`) or did
    /// not: a type or field test, a truthiness test (`x`, `not x`, `x ~=
    /// nil`); None when it tells nothing.
    fn cond_effect(&self, cond: &SyntaxNode, d: usize, truth: bool) -> Option<Effect> {
        if let Some(f) = self.type_effect(cond, d, truth).or_else(|| self.field_effect(cond, d, truth)) {
            return Some(f);
        }
        match (self.checks(cond, d)?, truth) {
            // Held: `x` / `x ~= nil` set it; not held: `not x` / `x == nil` did.
            (true, true) | (false, false) => Some(self.guard(cond, d)),
            // `x` alone not held: falsy.
            (true, false) if cond.kind() == NAME_EXPR && self.condition_alias(cond, d).is_none() => Some(Effect::Falsy),
            _ => None,
        }
    }

    /// `if` / `elseif` / `else` with a branch that never falls through, or
    /// with branches that write `d`: after it, one of the branches that fall
    /// through ran, each entered with the conditions before it not held and
    /// its own held, then its own statements (`if name then ... else return
    /// end` leaves `name` set, `if ok then err = 'x' else err = 'y' end` the
    /// two writes). `writes`: the branches write `d`, followed only for a
    /// local of the function the `if` is in.
    fn falling_branches_effect(&self, s: &SyntaxNode, d: usize, writes: bool) -> Option<Effect> {
        let leaves = |block: &SyntaxNode| {
            block.children().last().is_some_and(|l| {
                matches!(l.kind(), RETURN_STAT | BREAK_STAT | GOTO_STAT)
                    || l.kind() == CALL_STAT && l.first_child().and_then(|c| c.first_child()).is_some_and(|c| matches!(self.builtin(&c).as_ref(), "error" | "os.exit"))
            })
        };
        let block_of = |c: &SyntaxNode| c.children().find(|b| b.kind() == BLOCK);
        // (condition, block) of `if` and each `elseif`, then the `else` block.
        let mut arms: Vec<(SyntaxNode, SyntaxNode)> = vec![(s.first_child()?, block_of(s)?)];
        for c in s.children().filter(|c| c.kind() == ELSEIF_CLAUSE) {
            arms.push((c.first_child()?, block_of(&c)?));
        }
        let else_block = s.children().find(|c| c.kind() == ELSE_CLAUSE).and_then(|c| block_of(&c));
        if !writes && !arms.iter().map(|(_, b)| b).chain(else_block.as_ref()).any(leaves) {
            return None;
        }
        // Conditions that say nothing of `d`: `branches_effect`.
        if !arms.iter().any(|(c, _)| self.cond_effect(c, d, true).is_some() || self.cond_effect(c, d, false).is_some()) {
            return None;
        }
        // What a branch's statements do, as `branches_effect` takes them:
        // only for a local of the function the `if` is in.
        let home = s.ancestors().find(|a| a.kind() == FUNC_BODY);
        let own = crate::util::token_at(&self.root, self.names.decls[d].range.start()).and_then(|t| t.parent_ancestors().find(|a| a.kind() == FUNC_BODY)) == home;
        if writes && !own {
            return None;
        }
        let inner = |block: &SyntaxNode| -> Vec<Effect> { if own { block.children().filter_map(|st| self.stat_effect(&st, d)).collect() } else { Vec::new() } };
        let mut kept = Vec::new();
        let mut before: Vec<Effect> = Vec::new();
        for (cond, block) in &arms {
            if !leaves(block) {
                let mut steps = before.clone();
                steps.extend(self.cond_effect(cond, d, true));
                steps.extend(inner(block));
                kept.push(Effect::Then(steps));
            }
            before.extend(self.cond_effect(cond, d, false));
        }
        match &else_block {
            Some(block) if leaves(block) => {}
            Some(block) => {
                before.extend(inner(block));
                kept.push(Effect::Then(before));
            }
            None => kept.push(Effect::Then(before)),
        }
        (!kept.is_empty()).then_some(Effect::Any(kept))
    }

    /// What `if cond then <block> end` with a `block` that never falls
    /// through tells of local `d` after it: Some(None) when nothing, None when
    /// the block falls through.
    fn leaving_effect(&self, cond: &SyntaxNode, block: &SyntaxNode, d: usize) -> Option<Option<Effect>> {
        let last = block.children().last()?;
        let jumps = matches!(last.kind(), RETURN_STAT | BREAK_STAT | GOTO_STAT);
        let stops = last.kind() == CALL_STAT && last.first_child().and_then(|c| c.first_child()).is_some_and(|c| matches!(self.builtin(&c).as_ref(), "error" | "os.exit"));
        if !jumps && !stops {
            return None;
        }
        if let Some(f) = self.type_effect(cond, d, false).or_else(|| self.field_effect(cond, d, false)) {
            return Some(Some(f));
        }
        match self.checks(cond, d) {
            Some(false) => Some(Some(self.guard(cond, d))),
            Some(true) if jumps && cond.kind() == NAME_EXPR && self.condition_alias(cond, d).is_none() => Some(Some(Effect::Falsy)),
            _ => Some(None),
        }
    }

    /// What statement `s` does to local `d` (see [`Effect`]).
    fn stat_effect(&self, s: &SyntaxNode, d: usize) -> Option<Effect> {
        let r = s.text_range();
        let from = self.names.refs.partition_point(|x| x.range.start() < r.start());
        let home = s.ancestors().find(|a| a.kind() == FUNC_BODY);
        let writes: Vec<&crate::names::NameRef> = self.names.refs[from..]
            .iter()
            .take_while(|x| x.range.end() <= r.end())
            .filter(|x| x.target == Target::Decl(d) && x.access == Access::Write)
            // A write inside a function defined here runs later, if at all.
            .filter(|x| {
                crate::util::token_at(&self.root, x.range.start()).and_then(|t| t.parent_ancestors().find(|a| a.kind() == FUNC_BODY)) == home
            })
            .collect();
        let declares = self.names.decls[d].range;
        // `.tlua` `import { x }`: the type the module exports.
        if s.kind() == IMPORT_STAT && r.contains_range(declares) {
            return Some(Effect::Set(self.decl_type(d)));
        }
        // `local function f`: the function; nothing before it can set `f`.
        if s.kind() == LOCAL_FUNCTION_STAT && r.contains_range(declares) {
            return Some(Effect::Set(self.decl_type(d)));
        }
        if s.kind() == LOCAL_STAT && r.contains_range(declares) {
            // `local x` with no value and no type: nothing is known yet.
            if s.children().all(|c| c.kind() != EXPR_LIST) && !stat_tags(self.text, s).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. })) {
                return Some(Effect::Set(name(UNSET)));
            }
            return Some(Effect::Set(self.decl_type(d)));
        }
        // A local with a declared type (`---@type Sh[]?`, `local s: Sh[]?`).
        let typed = self.names.decls[d].kind == DeclKind::Local
            && self.decl_stat(d).is_some_and(|st| stat_tags(self.text, &st).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. })));
        let value_of = |w: &crate::names::NameRef| {
            let e = crate::util::token_at(&self.root, w.range.start()).and_then(|t| t.parent())?;
            // Given a table constructor (`shares = {}`): the declared type
            // without nil, as LuaLS keeps it, not the constructor's `table`.
            if typed && self.write_value(&e).is_some_and(|v| v.kind() == TABLE_EXPR) {
                let want = self.decl_type(d);
                if !has_unknown(&want) {
                    return Some(non_nil(want));
                }
            }
            let t = self.assigned_value(&e)?;
            // `x = false` leaves `false`, not `boolean`: `if x then` after it
            // does not run (as in LuaLS, which still shows `x = true` as `boolean`).
            if is(&t, "boolean") && self.write_value(&e).as_ref().and_then(literal_type) == Some(T::Bool(false)) {
                return Some(T::Bool(false));
            }
            Some(t)
        };
        match s.kind() {
            // `do ... end` runs straight through: its statements in turn (not when a
            // `goto` may skip some of them).
            DO_STAT if !s.descendants().any(|n| matches!(n.kind(), GOTO_STAT | LABEL_STAT)) => {
                let block = s.children().find(|c| c.kind() == BLOCK)?;
                let effects: Vec<Effect> = block.children().filter_map(|st| self.stat_effect(&st, d)).collect();
                (!effects.is_empty()).then_some(Effect::Then(effects))
            }
            FUNCTION_STAT if !writes.is_empty() => Some(Effect::Set(name("function"))),
            ASSIGN_STAT => {
                // The last write of the statement is what stays.
                let w = writes.last()?;
                Some(value_of(w).map_or_else(|| Effect::Set(unknown()), Effect::Set))
            }
            IF_STAT => {
                let cond = s.first_child()?;
                let then = s.children().find(|c| c.kind() == BLOCK)?;
                let simple = !s.children().any(|c| matches!(c.kind(), ELSEIF_CLAUSE | ELSE_CLAUSE));
                // `else` without writes to it: after the `if`, only the else ran.
                let plain_else = !s.children().any(|c| c.kind() == ELSEIF_CLAUSE) && writes.is_empty();
                // The branch never falls through: it returns, breaks, or stops
                // the script (`error()`).
                let then_leaves = then.children().last().is_some_and(|l| {
                    matches!(l.kind(), RETURN_STAT | BREAK_STAT | GOTO_STAT)
                        || l.kind() == CALL_STAT && l.first_child().and_then(|c| c.first_child()).is_some_and(|c| matches!(self.builtin(&c).as_ref(), "error" | "os.exit"))
                });
                // `if c1 then return elseif c2 then return end` with no `else`:
                // after it, as after `if c1 then return end if c2 then return end`.
                if !simple
                    && writes.is_empty()
                    && !s.children().any(|c| c.kind() == ELSE_CLAUSE)
                    && let Some(steps) = std::iter::once(Some(s.clone()))
                        .chain(s.children().filter(|c| c.kind() == ELSEIF_CLAUSE).map(Some))
                        .map(|clause| {
                            let clause = clause?;
                            let block = clause.children().find(|c| c.kind() == BLOCK)?;
                            self.leaving_effect(&clause.first_child()?, &block, d)
                        })
                        .collect::<Option<Vec<_>>>()
                {
                    return Some(Effect::Then(steps.into_iter().flatten().collect()));
                }
                // `if type(x) ~= 'string' then return end`: a string after it
                // (`if not name then error() end`: `key` of `local name, key = f()`).
                if simple
                    && writes.is_empty()
                    && then_leaves
                    && let Some(f) = self.type_effect(&cond, d, false)
                {
                    return Some(f);
                }
                // `if sh.kind == 'circle' then return end`: not the circle after it.
                if simple
                    && writes.is_empty()
                    && then_leaves
                    && let Some(f) = self.field_effect(&cond, d, false)
                {
                    return Some(f);
                }
                // `if type(x) == 'string' then x = joaat(x) end`: the branch ends with
                // its last write (a statement of the branch itself, not a nested one).
                if simple
                    && let Some(last) = writes.last()
                    && writes.iter().all(|w| crate::util::token_at(&self.root, w.range.start()).and_then(|t| t.parent_ancestors().find(|a| a.kind() == ASSIGN_STAT)).and_then(|a| a.parent()).as_ref() == Some(&then))
                    && let Some(f) = self.type_effect(&cond, d, false)
                    && let Some(v) = value_of(last)
                {
                    return Some(Effect::Either(Box::new(f), vec![v]));
                }
                // Every write in the branch that saw nil: the other branches saw it
                // set and leave it so (`if x == nil then x = f() elseif x > 3 then ... end`).
                let fills_then = !writes.is_empty() && writes.iter().all(|w| then.text_range().contains_range(w.range));
                if (simple || plain_else || fills_then) && self.checks(&cond, d) == Some(false) {
                    let last = then.children().last();
                    let leaves = last.as_ref().is_some_and(|l| {
                        matches!(l.kind(), RETURN_STAT | BREAK_STAT | GOTO_STAT)
                            || l.kind() == CALL_STAT
                                && l.first_child().and_then(|c| c.first_child()).is_some_and(|c| matches!(self.builtin(&c).as_ref(), "error" | "os.exit"))
                    });
                    if leaves {
                        return Some(self.guard(&cond, d));
                    }
                    if fills_then {
                        // `if not x then x = f(); if not x then return end end`: what
                        // the branch's own statements after its last write say.
                        let last = writes.last().and_then(|w| crate::util::token_at(&self.root, w.range.start())?.parent_ancestors().find(|a| a.kind() == ASSIGN_STAT));
                        if let Some(last) = last.filter(|a| a.parent().as_ref() == Some(&then))
                            && let Some(mut t) = writes.last().and_then(|w| value_of(w))
                        {
                            for st in last.siblings(rowan::Direction::Next).skip(1) {
                                match self.stat_effect(&st, d) {
                                    Some(Effect::Set(x)) => t = x,
                                    Some(e) => t = self.apply_effect(t, e),
                                    None => {}
                                }
                            }
                            return Some(Effect::Fill(vec![t]));
                        }
                        // The last write sits in a nested block (`if c then x = a else x = b
                        // end`): filled when the branch's statements, run from nil, leave
                        // no nil.
                        let mut t = name("nil");
                        for st in then.children() {
                            match self.stat_effect(&st, d) {
                                Some(Effect::Set(x)) => t = x,
                                Some(e) => t = self.apply_effect(t, e),
                                None => {}
                            }
                        }
                        if !nil_able(&t) && !is(&t, UNSET) {
                            return Some(Effect::Fill(vec![t]));
                        }
                    }
                }
                // `if x then ... else x = V end`, `if not x then x = V else ... end`:
                // set either way, by the branch where it was nil writing it last.
                if let Some(else_block) = s.children().find(|c| c.kind() == ELSE_CLAUSE).and_then(|e| e.children().find(|c| c.kind() == BLOCK))
                    && !s.children().any(|c| c.kind() == ELSEIF_CLAUSE)
                    && !writes.is_empty()
                    && let Some(filled) = match self.checks(&cond, d) {
                        Some(true) => Some(&else_block),
                        Some(false) => Some(&then),
                        None => None,
                    }
                    && writes.iter().all(|w| {
                        crate::util::token_at(&self.root, w.range.start()).and_then(|t| t.parent_ancestors().find(|a| a.kind() == ASSIGN_STAT)).and_then(|a| a.parent()).as_ref()
                            == Some(filled)
                    })
                {
                    return Some(Effect::Fill(writes.iter().filter_map(|w| value_of(w)).collect()));
                }
                // `if t then return end` with `t` itself: falsy after it. Not
                // through `local v = t and t.x` (`v` false leaves `t` open).
                let joined = |c: &SyntaxNode| {
                    let mut c = c.clone();
                    while c.kind() == PAREN_EXPR && let Some(inner) = c.first_child() {
                        c = inner;
                    }
                    c.kind() == BINARY_EXPR && c.children_with_tokens().filter_map(|x| x.into_token()).any(|t| matches!(t.kind(), AND_KW | OR_KW))
                };
                if simple
                    && writes.is_empty()
                    && cond.kind() == NAME_EXPR
                    && self.checks(&cond, d) == Some(true)
                    && !self.condition_alias(&cond, d).is_some_and(|a| joined(&a))
                    && then.children().last().is_some_and(|l| matches!(l.kind(), RETURN_STAT | BREAK_STAT | GOTO_STAT))
                {
                    return Some(Effect::Falsy);
                }
                // `x ~= nil` / `x == nil` (a truthiness test keeps `T?`).
                let mut c = cond.clone();
                while c.kind() == PAREN_EXPR && let Some(inner) = c.first_child() {
                    c = inner;
                }
                let nil_compare = c.kind() == BINARY_EXPR
                    && c.children_with_tokens().filter_map(|x| x.into_token()).any(|t| matches!(t.kind(), EQ2 | NEQ))
                    && c.children().any(|k| k.kind() == LITERAL_EXPR && k.first_token().is_some_and(|t| t.kind() == NIL_KW))
                    && self.checks(&c, d).is_some();
                if writes.is_empty() && nil_compare {
                    return Some(Effect::Split);
                }
                if let Some(f) = self.falling_branches_effect(s, d, !writes.is_empty()) {
                    return Some(f);
                }
                if let Some(f) = self.branches_effect(s, d) {
                    return Some(f);
                }
                (!writes.is_empty()).then(|| Effect::Also(writes.iter().filter_map(|w| value_of(w)).collect()))
            }
            CALL_STAT => {
                let call = s.first_child()?;
                let callee = call.first_child()?;
                // `assertItem(x)` with `asserts v is Item`: `x` is one after it.
                // The callee is read only for a call `x` is given to.
                let given = call.children().find(|c| c.kind() == ARG_LIST).and_then(|l| {
                    l.children().position(|a| a.kind() == NAME_EXPR && a.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Decl(d)))
                });
                if let Some(k) = given
                    && let Some(T::Generic(n, args)) = self.callee_info(&callee).and_then(|c| c.rets.into_iter().next())
                    && n == crate::luacats::OP_ASSERTS
                    && let [T::Int(i), t] = args.as_slice()
                    && usize::try_from(*i).ok() == Some(k)
                {
                    return Some(Effect::Narrow(t.clone()));
                }
                if self.builtin(&callee) == "assert"
                    && let Some(a) = call.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.first_child())
                {
                    // `assert(type(x) == 'string')` first: it is a check of x too.
                    if let Some(t) = self.type_check(&a, d) {
                        return Some(Effect::Narrow(t));
                    }
                    if self.checks(&a, d) == Some(true) {
                        return Some(self.guard(&a, d));
                    }
                    // `assert(name)`: `key` of `local name, key = f()` too.
                    if let Some(f) = self.type_effect(&a, d, true) {
                        return Some(f);
                    }
                }
                None
            }
            // `while x == nil do ... end`: the loop ends when its condition is
            // false (no `break` in it, writes of nil only).
            WHILE_STAT
                if s.first_child().is_some_and(|c| self.checks(&c, d) == Some(false))
                    && !s.descendants().any(|n| n.kind() == BREAK_STAT)
                    && writes.iter().all(|w| value_of(w).is_some_and(|v| is(&v, "nil"))) =>
            {
                Some(self.guard(&s.first_child()?, d))
            }
            // `while not name do name, key = f() end` after `local name, key =
            // f()`: the loop only runs the declaration's call again, so when it
            // ends the pairing holds as after the declaration.
            WHILE_STAT
                if !s.descendants().any(|n| matches!(n.kind(), BREAK_STAT | GOTO_STAT))
                    && !writes.is_empty()
                    && self.reruns_declaration(s, d, &writes)
                    && let Some(f) = s.first_child().and_then(|c| self.type_effect(&c, d, false)) =>
            {
                Some(Effect::Then(vec![Effect::Also(writes.iter().filter_map(|w| value_of(w)).collect()), f]))
            }
            // `while not x do x = f() end`, `repeat x = f() until x`: what the
            // loop writes, then set (no `break`, every value written known).
            WHILE_STAT | REPEAT_STAT
                if !s.descendants().any(|n| n.kind() == BREAK_STAT) && !writes.is_empty() && writes.iter().all(|w| value_of(w).is_some()) =>
            {
                let cond = if s.kind() == WHILE_STAT { s.first_child()? } else { s.children().last()? };
                let wanted = if s.kind() == WHILE_STAT { Some(false) } else { Some(true) };
                if cond.kind() == BLOCK || self.checks(&cond, d) != wanted {
                    return Some(Effect::Also(writes.iter().filter_map(|w| value_of(w)).collect()));
                }
                Some(Effect::Then(vec![Effect::Also(writes.iter().filter_map(|w| value_of(w)).collect()), self.guard(&cond, d)]))
            }
            _ => (!writes.is_empty()).then(|| Effect::Also(writes.iter().filter_map(|w| value_of(w)).collect())),
        }
    }

    /// `self` in `function obj:m()`: the type of `obj`.
    fn self_type(&self, colon: &SyntaxToken) -> T {
        let Some(func_name) = colon.parent().filter(|p| p.kind() == FUNC_NAME) else { return unknown() };
        // `---@param self list<T>` above `function list:foo()`: the function's
        // own generics stay open (`<T>`); a bare generic says nothing.
        if let Some(stat) = func_name.parent() {
            let tags = stat_tags(self.text, &stat);
            let gens = generics(&tags);
            if let Some(t) = tags.into_iter().find_map(|t| match t {
                Tag::Param { name, ty: Some(ty), .. } if name == "self" => Some(ty),
                _ => None,
            }) && !matches!(&t, T::Name(n) if gens.contains(n))
            {
                let open: HashMap<String, T> = gens.iter().map(|g| (g.clone(), name(&format!("<{g}>")))).collect();
                return subst(&t, &open, &gens, false);
            }
        }
        let parts: Vec<SyntaxToken> = func_name.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
        let Some(first) = parts.first() else { return unknown() };
        if parts.len() > 2 {
            return unknown();
        }
        match self.ref_at(first.text_range()).map(|r| r.target) {
            Some(Target::Decl(d)) => self.decl_type(d),
            Some(Target::Global) => self.global_type(first.text()),
            None => unknown(),
        }
    }

    /// A parameter: its `---@param` type, else `any`.
    fn param_type(&self, tok: &SyntaxToken) -> T {
        self.given_param_type(tok).unwrap_or_else(|| name("any"))
    }

    /// A parameter's type, when something gives one: its own, else the
    /// `fun(...)` the function is passed as.
    fn given_param_type(&self, tok: &SyntaxToken) -> Option<T> {
        self.own_param_type(tok).or_else(|| self.context_param_type(tok))
    }

    /// The type the parameter's own doc or annotation gives (or the parent
    /// class's method it overrides): the one LuaLS holds a reassignment to.
    fn own_param_type(&self, tok: &SyntaxToken) -> Option<T> {
        // Lua 5.5's named varargs `...args`: a table of them.
        if tok.kind() == NAME && tok.parent().is_some_and(|p| p.kind() == PARAM && p.first_token().is_some_and(|t| t.kind() == DOT3)) {
            return Some(name("table"));
        }
        // `.tlua`: `x: T` on the parameter itself, in any function.
        if let Some((t, optional)) = tok.parent().filter(|p| p.kind() == PARAM).and_then(|p| crate::tlua::annotation(&p)) {
            return Some(if optional { T::Optional(Box::new(t)) } else { t });
        }
        let body = tok.parent_ancestors().find(|a| a.kind() == FUNC_BODY)?;
        let holder = body.parent()?;
        let stat = match holder.kind() {
            FUNCTION_STAT | LOCAL_FUNCTION_STAT => Some(holder.clone()),
            FUNCTION_EXPR => holder.ancestors().find(|a| matches!(a.kind(), LOCAL_STAT | ASSIGN_STAT)).filter(|s| {
                s.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()).is_some_and(|f| f == holder)
            }),
            _ => None,
        };
        let pname = tok.text();
        let index = body
            .children()
            .find(|c| c.kind() == PARAM_LIST)
            .and_then(|l| l.children().filter(|p| p.kind() == PARAM).position(|p| p.first_token().as_ref() == Some(tok)));
        // The `---@param` LuaLS binds to this function: the block above the
        // line its `function` starts on (a statement, a table field, a call
        // argument), the first function there with this parameter. It wins
        // over the type a table's class gives the field.
        for tag in crate::docbind::function_tags(&self.root, self.text, &body) {
            match tag {
                Tag::Param { name: n, ty: Some(t), optional, .. } if n == pname => {
                    return Some(if optional { T::Optional(Box::new(t)) } else { t });
                }
                // `---@vararg T` for `...`.
                Tag::Vararg(t) if pname == "..." => return Some(t),
                _ => {}
            }
        }
        if let Some(stat) = &stat {
            let tags = stat_tags(self.text, stat);
            // `---@type fun(x: number)` on the function.
            for tag in &tags {
                if let Tag::Type { tys } = tag
                    && let (Some(T::Fun(f)), Some(i)) = (tys.first(), index)
                    && let Some(t) = f.params.get(i).and_then(|p| p.ty.clone())
                {
                    return Some(t);
                }
            }
            // `---@overload fun(a: string)` / `fun(a: number)`: any of them. A
            // method's (`function C:m(a)`) may start with `self` (LuaLS skips it).
            if let Some(i) = index {
                let method = holder.kind() == FUNCTION_STAT
                    && holder.children().find(|c| c.kind() == FUNC_NAME).is_some_and(|n| n.children_with_tokens().any(|t| t.kind() == COLON));
                let from: Vec<T> = tags
                    .iter()
                    .filter_map(|t| match t {
                        Tag::Overload(T::Fun(f)) => {
                            let skip = usize::from(method && f.params.first().is_some_and(|p| p.name == "self"));
                            f.params.get(i + skip).and_then(|p| p.ty.clone())
                        }
                        _ => None,
                    })
                    .collect();
                if !from.is_empty() {
                    return Some(union(from));
                }
            }
        }
        // An override: `function B:f(x)` takes `x` from a parent class's `A:f`.
        if holder.kind() == FUNCTION_STAT
            && let Some(i) = index
            && let Some(t) = self.inherited_param(&holder, &body, i)
        {
            return Some(t);
        }
        None
    }

    /// The `fun(...)` types a function is passed or put as: a function
    /// expression's expected type; for a local function, the ones where it
    /// is passed by name (`work(cb)`).
    pub(crate) fn context_funs(&self, holder: &SyntaxNode) -> Vec<FunType> {
        match holder.kind() {
            FUNCTION_EXPR => self.expected_type(holder).and_then(one_fun).map(|f| *f).into_iter().collect(),
            LOCAL_FUNCTION_STAT => {
                let Some(d) = holder.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME).and_then(|t| self.decl_at(t.text_range())) else {
                    return Vec::new();
                };
                let args = self.local_args.get_or_init(|| {
                    let mut out: HashMap<usize, Vec<SyntaxNode>> = HashMap::default();
                    for r in &self.names.refs {
                        if let Target::Decl(d) = r.target
                            && let Some(e) = self.root.covering_element(r.range).ancestors().find(|a| a.kind() == NAME_EXPR)
                            && e.parent().is_some_and(|p| p.kind() == ARG_LIST)
                        {
                            out.entry(d).or_default().push(e);
                        }
                    }
                    out
                });
                args.get(&d).into_iter().flatten().filter_map(|e| self.expected_type(e).and_then(one_fun).map(|f| *f)).collect()
            }
            _ => Vec::new(),
        }
    }

    /// The type a parameter takes from where its function is passed or put
    /// (`f(function(x) end)` with `f` taking a `fun(x: integer)`).
    fn context_param_type(&self, tok: &SyntaxToken) -> Option<T> {
        let body = tok.parent_ancestors().find(|a| a.kind() == FUNC_BODY)?;
        let holder = body.parent()?;
        let index = body
            .children()
            .find(|c| c.kind() == PARAM_LIST)
            .and_then(|l| l.children().filter(|p| p.kind() == PARAM).position(|p| p.first_token().as_ref() == Some(tok)));
        if let Some(i) = index
            && let Some(t) = self.context_funs(&holder).iter().find_map(|f| context_param(f, i))
        {
            return Some(t);
        }
        None
    }

    /// The type a function of the library asks for at a function or table
    /// argument (`setmetatable(t, { __index = function(t, k) end })`):
    /// its `---@param`, or the `---@overload` the arguments pick (by the event
    /// name of `AddEventHandler`).
    fn library_callback_type(&self, e: &SyntaxNode, parent: &SyntaxNode) -> Option<T> {
        let call = parent.parent().filter(|c| c.kind() == CALL_EXPR)?;
        let callee = call.first_child()?;
        let mut root = callee.clone();
        while root.kind() == INDEX_EXPR && root.children_with_tokens().any(|c| c.kind() == DOT) {
            root = root.first_child()?;
        }
        if root.kind() != NAME_EXPR || !root.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Global) {
            return None;
        }
        let path: String = self.text[callee.text_range()].split_whitespace().collect();
        let item = crate::library::function_for(&path, self.game.get(), self.side.get()).map(crate::library::resolved)?;
        let doc = item.doc?;
        let args: Vec<SyntaxNode> = parent.children().collect();
        let i = args.iter().position(|a| a == e)?;
        // `table.sort(xs, function(a, b) end)`: the other arguments bind `T`.
        if crate::library::file_text(item.file)[doc].contains("@generic") {
            return self.library_arg_type(&callee, &args, i);
        }
        let (tags, _) = crate::luacats::parse_block(&crate::library::file_text(item.file)[doc], TextSize::from(0));
        let mut own = FunType { params: Vec::new(), rets: Vec::new(), is_async: false };
        let mut funs = Vec::new();
        for t in tags.into_iter().map(|t| t.tag) {
            match t {
                Tag::Param { name, optional, ty, .. } => own.params.push(crate::luacats::FunParam { name, ty, optional }),
                Tag::Overload(T::Fun(f)) => funs.push(*f),
                _ => {}
            }
        }
        funs.push(own);
        let (kept, _) = self.choose_overload(funs, Vec::new(), true, &args, None)?;
        agreed(kept.iter().map(|f| f.params.get(i).and_then(fun_param_type)))
    }

    /// `expected_type` of an argument (`parent`: its `ARG_LIST`).
    fn expected_arg(&self, e: &SyntaxNode, parent: &SyntaxNode) -> Option<T> {
        let call = parent.parent()?;
        let mut i = parent.children().position(|c| c == *e)?;
        let mut callee = call.first_child()?;
        // `RegisterNetEvent('shop:buy', function(item, amount) end)` with
        // `declare event 'shop:buy'(item: string, amount: integer)`.
        if i == 1
            && e.kind() == FUNCTION_EXPR
            && let Some(f) = self.declared_event(&call)
        {
            return Some(T::Fun(Box::new(f.clone())));
        }
        // `RegisterNUICallback('buy', function(data, cb) end)`: what the NUI
        // page sends and waits for.
        if i == 1
            && e.kind() == FUNCTION_EXPR
            && let Some(f) = self.declared_nui_callback(&call)
        {
            return Some(T::Fun(Box::new(f.clone())));
        }
        // `Player(src).state:set('job', v, true)` with `declare state player.job: T`.
        if i == 1
            && let Some(t) = self.declared_state_set(&call)
        {
            return Some(t.clone());
        }
        // `TriggerServerEvent('shop:buy', item, 2)` with `declare event`.
        if let Some(t) = self.declared_event_arg(&call, i) {
            return Some(t);
        }
        // `pcall(work, fn)`, `xpcall(work, handler, fn)`.
        let args: Vec<SyntaxNode> = parent.children().collect();
        let mut shift = 0;
        match self.builtin(&callee).as_ref() {
            "pcall" if i >= 1 => {
                callee = args[0].clone();
                i -= 1;
                shift = 1;
            }
            "xpcall" if i >= 2 => {
                callee = args[0].clone();
                i -= 2;
                shift = 2;
            }
            _ => {}
        }
        // `pcall(F, a)` with `F` a documented function of another file.
        if shift > 0
            && let Some((fs, _)) = self.pcall_funs(&call)
        {
            let (kept, _) = self.choose_overload(fs, Vec::new(), true, &args[shift..], None)?;
            return agreed(kept.iter().map(|f| f.params.get(i).and_then(fun_param_type)));
        }
        // `f(1, function(a) end)` with `---@overload fun(a: 1, c: fun(x: number))`;
        // `send('open', { ... })` with `---@overload fun(a: 'open', d: Open)`.
        if call.kind() == CALL_EXPR
            && matches!(e.kind(), FUNCTION_EXPR | TABLE_EXPR)
            && let Some((kept, _)) = self.overloads_kept(&callee, &args)
            && let [only] = kept.as_slice()
            && let Some(t) = only.params.get(i).and_then(|p| p.ty.clone())
        {
            return Some(t);
        }
        // `obj:on('died', function(i) end)` with `on` declared several times.
        if call.kind() == METHOD_CALL_EXPR
            && e.kind() == FUNCTION_EXPR
            && let Some(m) = crate::api::method_name(&call)
            && let Some(fs) = field_funs(&self.index_type(&callee, &Key::Name(m.text().to_string())))
            && let Some((kept, _)) = self.choose_overload(fs, Vec::new(), false, &args, Some(self.expr_type(&callee)))
            && let [only] = kept.as_slice()
            && let Some(t) = only.params.get(i + 1).and_then(|p| p.ty.clone())
        {
            return Some(t);
        }
        // A function of another file: the overload the arguments pick; its
        // `---@generic` names (`<T>` here) bound by the other arguments, as
        // for this file's own.
        if let Some(fs) = self.ext_funs(&call) {
            let (kept, _) = self.choose_overload(fs, Vec::new(), true, &args, None)?;
            return agreed(kept.iter().map(|f| {
                let want = f.params.get(i).and_then(fun_param_type)?;
                let mut gens = Vec::new();
                open_generics(&T::Fun(Box::new(f.clone())), &mut gens);
                if gens.is_empty() || !matches!(e.kind(), FUNCTION_EXPR | NAME_EXPR) {
                    return Some(want);
                }
                let mut map = HashMap::default();
                for (j, a) in args.iter().enumerate() {
                    if j != i
                        && a.kind() != FUNCTION_EXPR
                        && let Some(p) = f.params.get(j).and_then(|p| p.ty.as_ref())
                    {
                        bind(p, &self.bound_arg_type(a), &gens, &mut map);
                    }
                }
                for g in &gens {
                    map.entry(g.clone()).or_insert_with(unknown);
                }
                Some(subst(&want, &map, &gens, true))
            }));
        }
        let info = if call.kind() == METHOD_CALL_EXPR {
            let m = crate::api::method_name(&call)?;
            // `function C.f(a, b)` called as `C:f(b)`: the object is `a`.
            if self.method_body(&callee, m.text()).is_some_and(|b| self.dot_defined(&b)) {
                i += 1;
            }
            match self.method_info(&callee, m.text()) {
                Some(info) => info,
                // No body here (an interface's member, a `---@field`): its
                // `fun(...)`, the object taking the first parameter.
                None => {
                    let T::Fun(f) = non_nil(self.index_type(&callee, &Key::Name(m.text().to_string()))) else { return None };
                    return f.params.get(i + 1).and_then(fun_param_type);
                }
            }
        } else {
            match self.callee_info(&callee) {
                Some(info) => info,
                None => self.class_overload_info(&callee)?,
            }
        };
        // Past the listed parameters: the `...` one, for the rest.
        let vararg = || {
            let body = self.function_body(&callee)?;
            let last = body.children().find(|c| c.kind() == PARAM_LIST)?.children().filter(|p| p.kind() == PARAM).last()?;
            (last.first_token()?.text() == "...").then(|| info.params.last().cloned().flatten())?
        };
        let want = match info.params.get(i) {
            Some(p) => p.clone(),
            None => vararg(),
        }?;
        // `---@generic T`, `f(t, function(v) end)` with `t: T[]`: the other
        // arguments bind it (and the object of `obj:f(cb)` a `self: T`);
        // one left unbound is `unknown`.
        if !info.generics.is_empty() && matches!(e.kind(), FUNCTION_EXPR | NAME_EXPR) {
            let mut map = HashMap::default();
            if call.kind() == METHOD_CALL_EXPR
                && let Some(Some(sp)) = &info.self_param
            {
                bind(sp, &self.expr_type(&callee), &info.generics, &mut map);
            }
            for (j, a) in args.iter().enumerate() {
                if j != i
                    && a.kind() != FUNCTION_EXPR
                    && let Some(Some(p)) = info.params.get(j)
                {
                    bind(p, &self.bound_arg_type(a), &info.generics, &mut map);
                }
            }
            for g in &info.generics {
                map.entry(g.clone()).or_insert_with(unknown);
            }
            return Some(subst(&want, &map, &info.generics, true));
        }
        Some(want)
    }

    /// The type the position of an expression asks for: a `fun(...)`
    /// parameter of the function called, the value type of a `---@type`
    /// table, the declared type of the local.
    fn expected_type(&self, e: &SyntaxNode) -> Option<T> {
        let parent = e.parent()?;
        match parent.kind() {
            // `{ ... } satisfies T`, `function(x) end satisfies T`: `T`.
            SATISFIES_EXPR => satisfies_type(&parent),
            ARG_LIST => {
                let found = self.expected_arg(e, &parent);
                // A callback of a system's function whose code says only
                // `function` (`lib.callback.register(name, cb)`): the plugin's
                // `fun(...)`; also for a local function given by name.
                if matches!(e.kind(), FUNCTION_EXPR | NAME_EXPR)
                    && !matches!(found, Some(T::Fun(_)))
                    && let Some(call) = parent.parent().filter(|c| c.kind() == CALL_EXPR)
                    && let Some(callee) = call.first_child()
                    && let Some(i) = parent.children().position(|c| c == *e)
                    && let Some(t) = crate::plugins::ALL.iter().find_map(|p| p.callback_type(&self.text[callee.text_range()], i, self.side.get()))
                {
                    return Some(t);
                }
                // A function of the library (`RegisterNUICallback`, a native,
                // `AddEventHandler('onResourceStop', ...)` by its overload).
                if matches!(e.kind(), FUNCTION_EXPR | TABLE_EXPR | NAME_EXPR)
                    && found.is_none()
                    && let Some(t) = self.library_callback_type(e, &parent)
                {
                    return Some(t);
                }
                found
            }
            FIELD_NAMED | FIELD_INDEXED | FIELD_POS => {
                let ctor = parent.parent()?;
                let outer = self.expected_type(&ctor)?;
                let key = match parent.kind() {
                    FIELD_NAMED => Key::Name(parent.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME)?.text().to_string()),
                    // `{ f }` is `[1] = f`.
                    FIELD_POS => Key::Index(name("integer")),
                    _ => Key::Index(parent.first_child().map_or_else(unknown, |k| self.expr_type(&k))),
                };
                self.member_of_type(&outer, &key)
            }
            EXPR_LIST => {
                let stat = parent.parent()?;
                // `return function(x) end` under `---@return fun(x: integer)`.
                if stat.kind() == RETURN_STAT {
                    let i = parent.children().position(|c| c == *e)?;
                    if let Some(t) = stat_tags(self.text, &stat).into_iter().find_map(|t| match t {
                        Tag::Type { tys } => tys.into_iter().nth(i),
                        _ => None,
                    }) {
                        return Some(t);
                    }
                    let body = stat.ancestors().find(|a| a.kind() == FUNC_BODY)?;
                    // `.tlua`: the function's own `): R`, wherever it stands
                    // (a call argument has no doc statement).
                    if let Some(Tag::Return { rets, .. }) = crate::tlua::function_tags(&body).into_iter().find(|t| matches!(t, Tag::Return { .. })) {
                        return rets.into_iter().nth(i).map(|r| r.ty);
                    }
                    let holder = self.doc_stat_of(&body)?;
                    return stat_tags(self.text, &holder)
                        .into_iter()
                        .filter_map(|t| match t {
                            Tag::Return { rets, .. } => Some(rets),
                            _ => None,
                        })
                        .flatten()
                        .nth(i)
                        .map(|r| r.ty);
                }
                if !matches!(stat.kind(), LOCAL_STAT | ASSIGN_STAT) {
                    return None;
                }
                if parent.first_child().as_ref() == Some(e)
                    && let Some(t) = stat_tags(self.text, &stat).into_iter().find_map(|t| match t {
                        Tag::Type { tys } => tys.into_iter().next(),
                        _ => None,
                    })
                {
                    return Some(t);
                }
                // `X.f = function(a) end`: the type of the field written, as
                // LuaLS types `a` from `---@field f fun(a: string)`.
                if stat.kind() != ASSIGN_STAT || e.kind() != FUNCTION_EXPR {
                    return None;
                }
                let i = parent.children().position(|c| c == *e)?;
                let var = stat.children().find(|c| c.kind() == VAR_LIST)?.children().nth(i).filter(|v| v.kind() == INDEX_EXPR)?;
                let field = crate::lint::field_name(&var)?;
                self.member_of_type(&self.expr_type(&var.first_child()?), &Key::Name(field.text().to_string()))
            }
            _ => None,
        }
    }

    /// A value of a class called: the first `---@overload fun(...)` written in
    /// the class's doc block (`---@class A` / `---@overload fun(x: T)`).
    fn class_overload_info(&self, callee: &SyntaxNode) -> Option<Callee> {
        if !self.text.contains("@overload") {
            return None;
        }
        let T::Name(class) = non_nil(self.expr_type(callee)) else { return None };
        if !self.classes.contains_key(&class) {
            return None;
        }
        let mut lines = self.text.lines().map(str::trim_start).skip_while(|l| {
            l.strip_prefix("---@class").map(str::trim_start).and_then(|r| r.split(|c: char| c.is_whitespace() || c == ':').next()) != Some(class.as_str())
        });
        lines.next()?;
        for l in lines.take_while(|l| l.starts_with("---")) {
            if let Some(rest) = l.strip_prefix("---@overload") {
                let (tags, _) = crate::luacats::parse_block(&format!("---@overload {}", rest.trim()), TextSize::from(0));
                if let Some(T::Fun(f)) = tags.into_iter().find_map(|t| match t.tag {
                    Tag::Overload(t) => Some(t),
                    _ => None,
                }) {
                    return Some(Callee { params: f.params.iter().map(|p| p.ty.clone()).collect(), rets: Vec::new(), generics: Vec::new(), self_param: None });
                }
            }
        }
        None
    }

    /// A call of a function of the file with `---@overload`s: the returns of
    /// the first overload, then the function itself, that the arguments fit
    /// (count and types). None without overloads or when none fits.
    fn overload_returns(&self, callee: &SyntaxNode, args: &[SyntaxNode]) -> Option<Vec<T>> {
        let (kept, gens) = self.overloads_kept(callee, args)?;
        Some(self.kept_returns(&kept, gens, args))
    }

    /// What a call gives when it may reach any of `kept`: each one's
    /// returns, a position the union of theirs.
    fn kept_returns(&self, kept: &[FunType], gens: Vec<String>, args: &[SyntaxNode]) -> Vec<T> {
        let all: Vec<Vec<T>> = kept
            .iter()
            .map(|f| self.apply(&Callee { params: f.params.iter().map(|p| p.ty.clone()).collect(), rets: fun_rets(f), generics: gens.clone(), self_param: None }, args))
            .collect();
        if let [one] = all.as_slice() {
            return one.clone();
        }
        let n = all.iter().map(Vec::len).max().unwrap_or(0);
        (0..n).map(|i| union(all.iter().filter_map(|r| r.get(i).cloned()).collect())).collect()
    }

    /// `A()` on a `---@class A` local or global with `---@overload`s: the first
    /// overload's returns, `self` as the class.
    fn class_call_returns(&self, callee: &SyntaxNode) -> Option<Vec<T>> {
        if callee.kind() != NAME_EXPR {
            return None;
        }
        let stat = match self.ref_at(callee.first_token()?.text_range())?.target {
            Target::Decl(d) => self.decl_stat(d)?,
            Target::Global => self
                .class_globals
                .get_or_init(|| {
                    let mut out = HashMap::default();
                    for s in self.root.descendants().filter(|s| s.kind() == ASSIGN_STAT) {
                        if let Some(v) = s.children().find(|c| c.kind() == VAR_LIST).and_then(|l| l.first_child())
                            && class_tag(self.text, &s).is_some()
                        {
                            out.entry(self.text[v.text_range()].to_string()).or_insert(s);
                        }
                    }
                    out
                })
                .get(&self.text[callee.text_range()])?
                .clone(),
        };
        let tags = stat_tags(self.text, &stat);
        let Some(crate::luacats::Own::Class(class)) = crate::luacats::own(&tags) else { return None };
        let class = class.to_string();
        let f = tags.iter().find_map(|t| match t {
            Tag::Overload(T::Fun(f)) => Some(f.clone()),
            _ => None,
        })?;
        Some(fun_rets(&f).into_iter().map(|r| if is(&r, "self") { name(&class) } else { r }).collect())
    }

    /// The `fun`s of a function with `---@overload`s (itself included) that a
    /// call with these arguments may reach, and the function's generics.
    fn overloads_kept(&self, callee: &SyntaxNode, args: &[SyntaxNode]) -> Option<(Vec<FunType>, Vec<String>)> {
        let Some(body) = self.function_body(callee) else {
            // A field declared several times (`---@field on fun(...)` lines).
            return self.choose_overload(field_funs(&self.expr_type(callee))?, Vec::new(), false, args, None);
        };
        self.body_overloads_kept(&body, args, false)
    }

    /// `overloads_kept` of a function body. `receiver`: a `:` call of a
    /// `function C:m()`, whose overloads' leading `self` is the object.
    fn body_overloads_kept(&self, body: &SyntaxNode, args: &[SyntaxNode], receiver: bool) -> Option<(Vec<FunType>, Vec<String>)> {
        let stat = self.doc_stat_of(body)?;
        let tags = stat_tags(self.text, &stat);
        let mut candidates: Vec<FunType> = tags
            .iter()
            .filter_map(|t| match t {
                Tag::Overload(T::Fun(f)) => {
                    let mut f = (**f).clone();
                    if receiver && f.params.first().is_some_and(|p| p.name == "self") {
                        f.params.remove(0);
                    }
                    Some(f)
                }
                _ => None,
            })
            .collect();
        if candidates.is_empty() {
            return None;
        }
        // The function itself, as a `fun` of its parameters and returns.
        let info = self.body_info(body);
        let names: Vec<(String, bool)> = body
            .children()
            .find(|c| c.kind() == PARAM_LIST)
            .map(|l| {
                l.children()
                    .filter(|p| p.kind() == PARAM)
                    .filter_map(|p| p.first_token())
                    .map(|t| {
                        let optional = tags.iter().any(|g| matches!(g, Tag::Param { name, optional: true, .. } if name == t.text()));
                        (t.text().to_string(), optional)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let own = FunType {
            params: names
                .into_iter()
                .zip(info.params.iter())
                .map(|((n, optional), ty)| crate::luacats::FunParam { name: n, ty: ty.clone(), optional })
                .collect(),
            rets: info.rets.iter().map(|t| crate::luacats::FunRet { ty: t.clone(), name: None, optional: false }).collect(),
            is_async: false,
        };
        candidates.push(own);
        self.choose_overload(candidates, generics(&tags), true, args, None)
    }

    /// LuaLS's choice among the overloads of a call. `own`: the last candidate
    /// is the function itself; `object`: the value `obj:f()` passes first.
    fn choose_overload(&self, mut candidates: Vec<FunType>, gens: Vec<String>, own: bool, args: &[SyntaxNode], object: Option<T>) -> Option<(Vec<FunType>, Vec<String>)> {
        // `'"died"'`: a string type written with its quotes inside is the literal.
        for f in &mut candidates {
            for p in &mut f.params {
                if let Some(T::Str(s, _)) = &mut p.ty
                    && s.len() >= 2
                    && (s.starts_with('"') && s.ends_with('"') || s.starts_with('\'') && s.ends_with('\''))
                {
                    *s = s[1..s.len() - 1].to_string();
                }
            }
        }
        // A literal argument as its literal type: `'y'` does not fit `a: 'x'`.
        let literal = |a: &SyntaxNode| -> Option<T> {
            let tok = a.first_token().filter(|_| a.kind() == LITERAL_EXPR)?;
            match tok.kind() {
                STRING => Some(T::Str(crate::util::unquote(tok.text())?.to_string(), Default::default())),
                NUMBER => tok.text().parse::<i64>().ok().map(T::Int),
                TRUE_KW => Some(T::Bool(true)),
                FALSE_KW => Some(T::Bool(false)),
                _ => None,
            }
        };
        let mut arg_types: Vec<T> = object.into_iter().chain(args.iter().map(|a| literal(a).or_else(|| self.const_literal(a)).unwrap_or_else(|| self.expr_type(a)))).collect();
        // A call last gives all its values (none at all for `f(g())` when `g`
        // returns nothing).
        if let Some(last) = args.last()
            && let inner = crate::util::erased_inner(last)
            && matches!(inner.kind(), CALL_EXPR | METHOD_CALL_EXPR)
        {
            // A wrapper (`f()!`) types the first value, as already pushed.
            let first = arg_types.pop().filter(|_| inner != *last);
            let rets = self.call_returns(&inner);
            if !(rets.len() == 1 && has_unknown(&rets[0])) {
                let skip = usize::from(first.is_some() && !rets.is_empty());
                arg_types.extend(first.filter(|_| skip == 1));
                arg_types.extend(rets.into_iter().skip(skip));
            } else {
                arg_types.push(unknown());
            }
        }
        let literal_mismatch = |a: &T, p: &T| match (a, p) {
            (T::Str(x, _), T::Str(y, _)) => x != y,
            (T::Int(x), T::Int(y)) => x != y,
            (T::Bool(x), T::Bool(y)) => x != y,
            (T::Str(..) | T::Int(_) | T::Bool(_), T::Union(parts)) => {
                parts.iter().all(|q| matches!(q, T::Str(..) | T::Int(_) | T::Bool(_)) && *q != *a)
            }
            _ => false,
        };
        // LuaLS: the overloads the argument count fits; among several, those
        // whose parameters all take the arguments, the ones matching a literal
        // argument exactly (`a: 'y'` for `'y'`) first; the returns of every
        // overload left.
        let counts = |f: &FunType| {
            let vararg = f.params.last().is_some_and(|p| p.name == "...");
            let fixed = f.params.len() - usize::from(vararg);
            let required = f.params.iter().filter(|p| p.name != "..." && !p.optional && !p.ty.as_ref().is_some_and(|t| matches!(t, T::Optional(_)))).count();
            arg_types.len() >= required && (vararg || arg_types.len() <= fixed)
        };
        let takes = |f: &FunType| {
            arg_types.iter().zip(&f.params).all(|(a, p)| match &p.ty {
                // A generic takes anything.
                Some(T::Name(g)) if gens.contains(g) => true,
                // `nil` for an optional one (`data?: table`) is leaving it out.
                Some(pt) if p.name != "..." => (p.optional && is(a, "nil")) || (!literal_mismatch(a, pt) && self.cast(&widen(a), pt, 0) != Some(false)),
                _ => true,
            })
        };
        let score = |f: &FunType| -> f64 {
            let mut score = 0.0;
            for (a, p) in arg_types.iter().zip(&f.params) {
                let lits: Vec<&T> = match &p.ty {
                    Some(T::Union(ps)) => ps.iter().filter(|q| matches!(q, T::Str(..) | T::Int(_) | T::Bool(_))).collect(),
                    Some(q @ (T::Str(..) | T::Int(_) | T::Bool(_))) => vec![q],
                    _ => Vec::new(),
                };
                if !lits.is_empty() && lits.contains(&a) {
                    score += 1.0 / lits.len() as f64;
                }
            }
            score
        };
        let own_vararg = own && candidates.last().is_some_and(|f| f.params.last().is_some_and(|p| p.name == "..."));
        let last = candidates.len() - 1;
        let counted: Vec<(usize, &FunType)> = candidates.iter().enumerate().filter(|(_, f)| counts(f)).collect();
        let kept: Vec<&FunType> = match counted.as_slice() {
            [] => return None,
            [(_, f)] => vec![*f],
            many => {
                let scores: Vec<Option<f64>> = many.iter().map(|(i, f)| ((*i != last || !own_vararg) && takes(f)).then(|| score(f))).collect();
                match scores.iter().flatten().cloned().reduce(f64::max) {
                    // None takes them: the first the count fits.
                    None => vec![many[0].1],
                    Some(max) => many.iter().zip(&scores).filter(|(_, s)| **s == Some(max)).map(|((_, f), _)| *f).collect(),
                }
            }
        };
        let kept: Vec<FunType> = kept.into_iter().cloned().collect();
        Some((kept, gens))
    }

    /// The classes `function B:f()` takes its method from, nearest first: the
    /// class of `B` (its declared type, else its name: `---@type A` on `a`
    /// and `function a:f(x)`) and the parents; with the method's name.
    fn method_classes(&self, stat: &SyntaxNode) -> Option<(Vec<String>, String)> {
        let fname = stat.children().find(|c| c.kind() == FUNC_NAME)?;
        let parts: Vec<SyntaxToken> = fname.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
        let [object, method] = parts.as_slice() else { return None };
        let class = match self.ref_at(object.text_range()).map(|r| r.target) {
            Some(Target::Decl(d)) => match non_nil(self.decl_type(d)) {
                T::Name(c) => c,
                _ => return None,
            },
            _ => object.text().to_string(),
        };
        self.class_def(&class)?;
        let mut todo = vec![class];
        let mut seen: Vec<String> = Vec::new();
        while let Some(p) = todo.pop() {
            if seen.contains(&p) || seen.len() > 16 {
                continue;
            }
            if let Some(def) = self.class_def(&p) {
                todo.extend(def.parents.iter().cloned());
            }
            seen.push(p);
        }
        Some((seen, method.text().to_string()))
    }

    /// `function B:f()` whose returns its class gives: the same method of a
    /// parent that declares them (`): T`, `---@return`), or a declared field
    /// of the class or a parent typed as a `fun` with returns.
    pub(crate) fn inherited_return(&self, stat: &SyntaxNode, body: &SyntaxNode) -> bool {
        let Some((classes, method)) = self.method_classes(stat) else { return false };
        classes.iter().any(|p| {
            self.file_functions().get(&format!("{p}.{method}")).filter(|b| *b != body).is_some_and(|other| {
                other.children().any(|c| c.kind() == TYPE_ANNOT)
                    || crate::docbind::function_tags(&self.root, self.text, other).iter().any(|t| matches!(t, Tag::Return { .. }))
            }) || self.class_def(p).is_some_and(|d| d.fields.iter().any(|f| f.name == method && matches!(non_nil(f.ty.clone()), T::Fun(g) if !g.rets.is_empty())))
        })
    }

    /// Parameter `i` of the same method on the class of `function B:f()` or a
    /// parent of it (`function A:f(x)` with `---@param x number`), when typed.
    fn inherited_param(&self, stat: &SyntaxNode, body: &SyntaxNode, i: usize) -> Option<T> {
        let (classes, method) = self.method_classes(stat)?;
        let colon = stat.children().find(|c| c.kind() == FUNC_NAME).is_some_and(|n| n.children_with_tokens().any(|e| e.kind() == COLON));
        for p in &classes {
            if let Some(other) = self.file_functions().get(&format!("{p}.{method}")).filter(|b| *b != body)
                && let Some(tok) = other
                    .children()
                    .find(|c| c.kind() == PARAM_LIST)
                    .and_then(|l| l.children().filter(|c| c.kind() == PARAM).nth(i))
                    .and_then(|p| p.first_token())
                && tok.kind() == NAME
            {
                // Bounded: classes that inherit each other lead back here.
                let t = self.deeper(|| self.param_type(&tok));
                if !is(&t, "any") && !is(&t, "unknown") {
                    return Some(t);
                }
            }
            // A field of the class typed as a `fun` (`---@field f fun(self: A, x: string)`,
            // `---@type fun(...)` above `A.f = nil`).
            if let Some(T::Fun(f)) = self.member_of_type(&name(p), &Key::Name(method.clone())).map(non_nil) {
                let skip = usize::from(colon && f.params.first().is_some_and(|q| q.name == "self"));
                if let Some(t) = f.params.get(i + skip).and_then(|q| q.ty.clone())
                    && !is(&t, "any")
                {
                    return Some(t);
                }
            }
        }
        None
    }

    /// The statement whose doc comment a function body takes: its own
    /// `function` statement, or the `local f = function` holding it.
    fn doc_stat_of(&self, body: &SyntaxNode) -> Option<SyntaxNode> {
        let h = body.parent()?;
        match h.kind() {
            FUNCTION_STAT | LOCAL_FUNCTION_STAT => Some(h),
            // `{ f = function() end }` with the doc above the field.
            FUNCTION_EXPR if h.parent().is_some_and(|f| f.kind() == FIELD_NAMED) => h.parent(),
            FUNCTION_EXPR => h.ancestors().find(|a| matches!(a.kind(), LOCAL_STAT | ASSIGN_STAT)).filter(|s| {
                s.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()).is_some_and(|f| f == h)
            }),
            _ => None,
        }
    }

    /// An argument's type for binding generics: a list constructor
    /// (`{ 'a', 'b' }`) is a list of its items (LuaLS), where its own type is
    /// only `table`.
    fn bound_arg_type(&self, a: &SyntaxNode) -> T {
        if a.kind() == TABLE_EXPR {
            let fields: Vec<SyntaxNode> = a.children().collect();
            if !fields.is_empty() && fields.iter().all(|f| f.kind() == FIELD_POS && f.first_child().is_some_and(|v| v.kind() != VARARG_EXPR)) {
                let items: Vec<T> = fields.iter().filter_map(|f| f.first_child()).map(|v| self.expr_type(&v)).collect();
                return T::Array(Box::new(union(items)));
            }
        }
        self.expr_type(a)
    }

    /// `...` inside a function whose doc says `---@param ... T` (or
    /// `---@vararg T`): `T`.
    fn vararg_type(&self, e: &SyntaxNode) -> T {
        let Some(body) = e.ancestors().find(|a| a.kind() == FUNC_BODY) else { return unknown() };
        let tags = self.doc_stat_of(&body).map(|s| stat_tags(self.text, &s)).unwrap_or_default();
        crate::tlua::with_body(tags, &body)
            .into_iter()
            .find_map(|t| match t {
                Tag::Param { name, ty: Some(ty), .. } if name == "..." => Some(ty),
                Tag::Vararg(ty) => Some(ty),
                _ => None,
            })
            .unwrap_or_else(unknown)
    }

    /// Numeric `for` variables are integers; `pairs` / `ipairs` give the
    /// table's keys and values.
    fn for_var_type(&self, tok: &SyntaxToken) -> T {
        let Some(stat) = tok.parent() else { return unknown() };
        if stat.kind() == NUMERIC_FOR_STAT {
            // `---@type integerA` above the loop.
            if let Some(t) = stat_tags(self.text, &stat).into_iter().find_map(|t| match t {
                Tag::Type { tys } => tys.into_iter().next(),
                _ => None,
            }) {
                return t;
            }
            return name("integer");
        }
        if stat.kind() != GENERIC_FOR_STAT {
            return unknown();
        }
        // `---@param k T` above the loop types its variable.
        if let Some(t) = stat_tags(self.text, &stat).into_iter().find_map(|t| match t {
            Tag::Param { name, ty: Some(ty), .. } if name == tok.text() => Some(ty),
            _ => None,
        }) {
            return t;
        }
        let vars: Vec<SyntaxToken> =
            stat.children_with_tokens().filter_map(|e| e.into_token()).take_while(|t| t.kind() != IN_KW).filter(|t| t.kind() == NAME).collect();
        let i = vars.iter().position(|t| t == tok).unwrap_or(0);
        let exprs: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
        // `f()!`, `f() satisfies T`: the iterator call itself; `f() as T` gives
        // the iterator the cast's type, so it is not looked through.
        let Some(call) = exprs.first().map(crate::util::type_kept) else { return unknown() };
        // `for k, v in f, t`: the iterator and its state given directly.
        if exprs.len() >= 2 {
            let Some(info) = self.callee_info(&call) else { return unknown() };
            return self.iterate(&info, &self.expr_type(&exprs[1]), i);
        }
        if call.kind() != CALL_EXPR {
            let Some(info) = self.callee_info(&call) else { return unknown() };
            return self.iterate(&info, &unknown(), i);
        }
        let callee = call.first_child().map(|c| self.text[c.text_range()].to_string()).unwrap_or_default();
        // An iterator factory of the file (`---@return fun(...)`).
        if let Some(c) = call.first_child()
            && let Some(info) = self.callee_info(&c)
        {
            let args: Vec<SyntaxNode> = call.children().find(|c| c.kind() == ARG_LIST).map(|a| a.children().collect()).unwrap_or_default();
            let rets = self.bound_returns(&info, &args, false);
            if let Some(iter) = rets.first().and_then(fun_info) {
                let state = rets.get(1).cloned().unwrap_or_else(unknown);
                let mut iter = iter;
                iter.generics = info.generics.clone();
                return self.iterate(&iter, &state, i);
            }
        }
        // One whose returns are known otherwise (Lua's `utf8.codes`, another
        // file's documented function).
        if !matches!(callee.as_str(), "pairs" | "ipairs") {
            let rets = self.call_returns(&call);
            if let Some(iter) = rets.first().and_then(fun_info) {
                return self.iterate(&iter, &rets.get(1).cloned().unwrap_or_else(unknown), i);
            }
        }
        let Some(arg) = call.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.first_child()) else { return unknown() };
        let (k, v) = self.key_value_types(&arg);
        match (callee.as_str(), i) {
            ("ipairs", 0) => name("integer"),
            ("ipairs", 1) => v.1,
            ("pairs", 0) => k,
            ("pairs", 1) => v.0,
            _ => unknown(),
        }
    }

    /// The `i`th value an iterator gives over `state`.
    fn iterate(&self, iter: &Callee, state: &T, i: usize) -> T {
        let mut map = HashMap::default();
        // Names the iterator's own types leave open bind from the state.
        let mut gens = iter.generics.clone();
        if gens.is_empty() {
            for p in iter.params.iter().flatten() {
                open_names(p, &mut gens, self);
            }
        }
        if let Some(Some(p)) = iter.params.first() {
            bind(p, &self.expand(state), &gens, &mut map);
            // `fun(t: V[])` over a class with a `[integer]` field.
            if let T::Array(e) = p
                && let Some(item) = self.member_of_type(state, &Key::Index(name("integer")))
            {
                bind(e, &item, &gens, &mut map);
            }
        }
        // LuaLS drops nil from every loop variable.
        non_nil(iter.rets.get(i).map_or_else(|| name("nil"), |t| subst(t, &map, &gens, true)))
    }

    /// A table's key type and value types (`(all values, positional values)`).
    fn key_value_types(&self, e: &SyntaxNode) -> (T, (T, T)) {
        // `x or {}`: the empty table adds no keys or values.
        if e.kind() == BINARY_EXPR
            && has_op(e, &[OR_KW])
            && let [l, r] = e.children().collect::<Vec<_>>().as_slice()
            && r.kind() == TABLE_EXPR
            && r.children().next().is_none()
        {
            // `T[]|nil` too: what `x` is when it is there.
            match self.expand(&non_nil(self.expr_type(l))) {
                T::Generic(n, args) if n == "table" && args.len() == 2 => return (args[0].clone(), (args[1].clone(), args[1].clone())),
                T::Array(inner) => return (name("integer"), ((*inner).clone(), (*inner).clone())),
                _ => return self.key_value_types(l),
            }
        }
        let t = self.expr_type(e);
        match self.expand(&t) {
            T::Generic(n, args) if n == "table" && args.len() == 2 => return (args[0].clone(), (args[1].clone(), args[1].clone())),
            T::Array(inner) => return (name("integer"), ((*inner).clone(), (*inner).clone())),
            // A shape (a field another statement or module set to a constructor:
            // `M.LIST = { 'a' }`): its keys and values.
            T::Table(fields) if !fields.is_empty() && self.constructor(e).is_none() => {
                let mut keys = Vec::new();
                let (mut all, mut pos) = (Vec::new(), Vec::new());
                for f in fields {
                    match &f.key {
                        Key::Name(_) => keys.push(name("string")),
                        Key::Index(k) => {
                            let int = matches!(k, T::Int(_)) || is(k, "integer");
                            keys.push(if int { name("integer") } else { k.clone() });
                            if int {
                                pos.push(f.ty.clone());
                            }
                        }
                    }
                    all.push(f.ty.clone());
                }
                let opt = |v: Vec<T>| if v.is_empty() { unknown() } else { union(v) };
                return (opt(keys), (opt(all), opt(pos)));
            }
            _ => {}
        }
        let Some(ctor) = self.constructor(e) else { return (unknown(), (unknown(), unknown())) };
        // A list written in the loop (`ipairs({ 'a', 'b' })`) never changes:
        // its strings keep their literal types.
        let inline = e.kind() == TABLE_EXPR;
        let mut keys = Vec::new();
        let (mut all, mut pos) = (Vec::new(), Vec::new());
        for f in ctor.children() {
            let v = f
                .children()
                .last()
                .map(|v| literal_type(&v).filter(|t| inline && matches!(t, T::Str(..))).unwrap_or_else(|| self.expr_type(&v)))
                .unwrap_or_else(unknown);
            match f.kind() {
                FIELD_NAMED => keys.push(name("string")),
                FIELD_POS => {
                    keys.push(name("integer"));
                    pos.push(v.clone());
                }
                FIELD_INDEXED => keys.push(f.first_child().map(|k| self.expr_type(&k)).unwrap_or_else(unknown)),
                _ => continue,
            }
            all.push(v);
        }
        for (k, v) in self.table_writes(e) {
            match k {
                Some(Key::Name(_)) => keys.push(name("string")),
                Some(Key::Index(k)) => {
                    if numeric(&k).is_some() {
                        pos.push(v.clone());
                    }
                    keys.push(widen(&k));
                }
                // A key it already has: any of its values.
                None => pos.push(v.clone()),
            }
            all.push(v);
        }
        let opt = |v: Vec<T>| if v.is_empty() { unknown() } else { union(v) };
        (opt(keys), (opt(all), opt(pos)))
    }

    /// What the file writes into the table the name `holder` holds besides
    /// its constructor (`t.x = v`, `t[k] = v`, `function t.f() end`), in file
    /// order: each write's key and value type, for reads that stand for any of
    /// the table's values. A `nil` write removes, it adds no value (nor does
    /// the nil of `t[k] = c and v or nil`). The key is None for one the table
    /// already has (`for k in pairs(t) do t[k] = v end`). Only a plain name
    /// (`M.LIST[k] = v` is not followed).
    fn table_writes(&self, holder: &SyntaxNode) -> TableWrites {
        let Some(tok) = holder.first_token().filter(|_| holder.kind() == NAME_EXPR) else { return Vec::new() };
        let Some(target) = self.ref_at(tok.text_range()).map(|r| r.target) else { return Vec::new() };
        // A global's references carry no name: the write's must match.
        let id = match target {
            Target::Decl(d) => (Some(d), String::new()),
            Target::Global => (None, tok.text().to_string()),
        };
        if let Some(w) = self.table_writes.borrow().get(&id) {
            if self.collecting.borrow().contains(&id) {
                self.guess();
            }
            return w.clone();
        }
        // A write whose value reads the table being collected (`local v =
        // t[a]` then `t[b] = f(v)`) sees an unknown value of it, as an
        // expression inside its own typing does: not the constructor's alone,
        // which would depend on which read came first.
        self.table_writes.borrow_mut().insert(id.clone(), vec![(None, unknown())]);
        self.collecting.borrow_mut().insert(id.clone());
        let same = |r: &TextRange| self.ref_at(*r).is_some_and(|x| x.target == target) && (id.0.is_some() || self.text[*r] == id.1);
        let mut found: Vec<(TextRange, &SyntaxNode)> = self.name_field_writes().values().flatten().filter(|(r, _)| same(r)).map(|(r, v)| (*r, v)).collect();
        found.sort_by_key(|(r, _)| r.start());
        let mut out = Vec::new();
        for (_, var) in found {
            if var.kind() == FUNC_NAME {
                if let Some(f) = var.children_with_tokens().filter_map(|x| x.into_token()).filter(|t| t.kind() == NAME).last() {
                    out.push((Some(Key::Name(f.text().to_string())), name("function")));
                }
                continue;
            }
            // The value first: a removal (`t[k] = nil`) is passed over before
            // its key, often the loop's own variable, is typed. What the table
            // already holds adds nothing (`added_value`).
            let v = match self.write_value(var).map(|w| self.added_value(&w, &same, 0)) {
                Some(Added::Own) => continue,
                Some(Added::Part(t)) => Some(t),
                Some(Added::Whole) | None => self.assigned_value(var),
            };
            let Some(v) = v.map(non_nil).filter(|v| !is(v, "nil")) else { continue };
            let key = match crate::lint::field_name(var) {
                Some(f) => Some(Key::Name(f.text().to_string())),
                None => {
                    let Some(k) = var.children().nth(1) else { continue };
                    match crate::util::unquote(&self.text[k.text_range()]).filter(|_| k.kind() == LITERAL_EXPR) {
                        Some(n) => Some(Key::Name(n.to_string())),
                        // Typing it would read the table being collected.
                        None if self.own_loop_key(&k, &same) => None,
                        None => Some(Key::Index(self.expr_type(&k))),
                    }
                }
            };
            out.push((key, v));
        }
        self.collecting.borrow_mut().remove(&id);
        if self.exhausted.get() {
            self.table_writes.borrow_mut().remove(&id);
        } else {
            self.table_writes.borrow_mut().insert(id, out.clone());
        }
        out
    }

    /// The table constructor an expression holds (a literal, or a local or
    /// global set to one).
    fn constructor(&self, e: &SyntaxNode) -> Option<SyntaxNode> {
        match e.kind() {
            TABLE_EXPR => Some(e.clone()),
            PAREN_EXPR | NON_NULL_EXPR | SATISFIES_EXPR => self.constructor(&e.first_child()?),
            NAME_EXPR => {
                let tok = e.first_token()?;
                let d = match self.ref_at(tok.text_range())?.target {
                    Target::Decl(d) => d,
                    Target::Global => return self.global_ctor(tok.text()),
                };
                let decl = &self.names.decls[d];
                if decl.kind != DeclKind::Local {
                    return None;
                }
                let dt = crate::util::token_at(&self.root, decl.range.start())?;
                let stat = dt.parent_ancestors().find(|a| a.kind() == LOCAL_STAT)?;
                let i = stat.children().filter(|c| c.kind() == LOCAL_NAME).position(|c| c.text_range().start() == decl.range.start())?;
                let v = stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i)?;
                match v.kind() {
                    TABLE_EXPR => Some(v),
                    // `local area = AREA`: the table the other local holds (always
                    // declared before this one, so the chain ends).
                    NAME_EXPR => self.constructor(&v),
                    _ => None,
                }
            }
            INDEX_EXPR => self.written_ctor(e),
            _ => None,
        }
    }

    /// The constructor a global holds when the file sets it once, to a
    /// constructor with no `---@type` or `---@class` over it (`KIND = { ... }`):
    /// read as a local's. Only when no other file writes it or a field of it
    /// (`globals_only_here`): their values would be missing. Its type stays
    /// what the global is given (`global_type`), only loops and reads take this.
    fn global_ctor(&self, g: &str) -> Option<SyntaxNode> {
        if !self.globals_only_here.contains(g) {
            return None;
        }
        let mut writes = self.names.refs.iter().filter(|r| r.target == Target::Global && r.access == Access::Write && &self.text[r.range] == g);
        let w = writes.next()?;
        if writes.next().is_some() {
            return None;
        }
        let target = crate::util::token_at(&self.root, w.range.start())?.parent().filter(|t| t.kind() == NAME_EXPR)?;
        let list = target.parent().filter(|l| l.kind() == VAR_LIST)?;
        let stat = list.parent().filter(|s| s.kind() == ASSIGN_STAT)?;
        if stat_tags(self.text, &stat).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. })) {
            return None;
        }
        let i = list.children().position(|c| c == target)?;
        stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i).filter(|v| v.kind() == TABLE_EXPR)
    }

    /// `M.LIST` where the file writes `M.LIST = { ... }` once, on the same
    /// local or global `M`, and nowhere else: that constructor.
    fn written_ctor(&self, e: &SyntaxNode) -> Option<SyntaxNode> {
        let field = crate::lint::field_name(e)?;
        let object = e.first_child().filter(|o| o.kind() == NAME_EXPR)?;
        let target = self.ref_at(object.first_token()?.text_range())?.target;
        let mut found = None;
        for (r, var) in self.name_field_writes().get(field.text()).into_iter().flatten() {
            if var.kind() != INDEX_EXPR || self.ref_at(*r).is_none_or(|r| r.target != target) {
                continue;
            }
            if found.is_some() {
                return None;
            }
            let list = var.parent()?;
            let i = list.children().position(|c| c == *var)?;
            found = Some(list.parent()?.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i)?);
        }
        found.filter(|v| v.kind() == TABLE_EXPR)
    }

    /// Aliases replaced by what they name (once).
    /// Whether a value of type `c` fits where `p` is declared, in LuaLS's order
    /// (`vm.isSubType`, default settings): `None` when it cannot be told here
    /// (a type declared in another file, a generic, an alias, `fun` shapes).
    /// LuaLS `vm.canCastType`, what the type mismatch rules ask: `cast`, and
    /// a declaration that is only `nil` takes any value.
    fn can_cast(&self, c: &T, p: &T) -> Option<bool> {
        if members_of(p).iter().all(|m| is(m, "nil")) {
            return Some(true);
        }
        self.cast(c, p, 0)
    }

    fn cast(&self, c: &T, p: &T, depth: usize) -> Option<bool> {
        if depth > 8 {
            self.fit_cut.set(true);
            return None;
        }
        // `Partial<T>`, `A & B`, `keyof T`: what they stand for.
        if let T::Generic(n, args) = c
            && self.is_type_op(n)
        {
            return self.cast(&self.type_op(n, args, depth + 1)?, p, depth + 1);
        }
        if let T::Generic(n, args) = p
            && self.is_type_op(n)
        {
            return self.cast(c, &self.type_op(n, args, depth + 1)?, depth + 1);
        }
        // `---@alias`, `---@enum`: their members.
        if let T::Name(n) = c
            && let Some(a) = self.aliases.get(n)
        {
            return self.cast(a, p, depth + 1);
        }
        if let T::Name(n) = p
            && let Some(a) = self.aliases.get(n)
        {
            if matches!(a, T::Generic(g, _) if g == OPAQUE_ENUM) {
                return None;
            }
            return self.cast(c, a, depth + 1);
        }
        // Every member of the value must fit.
        let all = |parts: &[T]| {
            let mut unsure = false;
            // `Lua.type.weakUnionCheck`: one member that fits is enough.
            let weak = self.weak_union.get() && parts.len() > 1;
            let mut any = false;
            for m in parts {
                match self.cast(m, p, depth + 1) {
                    Some(false) if !weak => return Some(false),
                    Some(false) => {}
                    None => unsure = true,
                    Some(true) => any = true,
                }
            }
            if weak && any {
                return Some(true);
            }
            if weak && !unsure {
                return Some(false);
            }
            if unsure { None } else { Some(true) }
        };
        // A value the inference could not fully tell.
        if depth == 0 && has_unknown(c) {
            return None;
        }
        // nil is not checked (LuaLS's `Lua.type.weakNilCheck`): the code may
        // test for it where the inference does not see.
        match c {
            T::Union(ms) => return all(ms),
            T::Optional(inner) if self.strict_nil.get() => return all(&[(**inner).clone(), name("nil")]),
            T::Optional(inner) => return self.cast(inner, p, depth + 1),
            _ => {}
        }
        if is(c, "nil") && self.strict_nil.get() {
            return self.takes_nil(p, depth);
        }
        if is(c, "nil") || is(c, "any") {
            return Some(true);
        }
        // What the inference could not tell.
        if is(c, "unknown") {
            return None;
        }
        // One member of the declaration is enough.
        let any = |parts: &[T]| {
            let mut unsure = false;
            for m in parts {
                match self.cast(c, m, depth + 1) {
                    Some(true) => return Some(true),
                    None => unsure = true,
                    Some(false) => {}
                }
            }
            if unsure { None } else { Some(false) }
        };
        match p {
            T::Union(ms) => return any(ms),
            T::Optional(inner) => return any(&[(**inner).clone(), name("nil")]),
            _ => {}
        }
        if is(p, "any") || is(p, "unknown") {
            return Some(true);
        }
        // `never` fits everything and takes only itself (what an exhaustive
        // check leaves is unknown here, so it is not reported); `void` takes
        // no value.
        if is(c, "never") {
            return Some(true);
        }
        if is(p, "never") || is(p, "void") {
            return Some(is(c, "void"));
        }
        match (c, p) {
            (T::Str(a, _), T::Str(b, _)) => return Some(a == b),
            (T::Int(a), T::Int(b)) => return Some(a == b),
            (T::Bool(a), T::Bool(b)) => return Some(a == b),
            _ => {}
        }
        if let (T::Generic(a, x), T::Generic(b, y)) = (c, p)
            && a == "table"
            && b == "table"
            && x.len() == 2
            && y.len() == 2
        {
            let mut unsure = false;
            for (m, w) in x.iter().zip(y) {
                match self.cast(m, w, depth + 1) {
                    Some(false) => return Some(false),
                    None => unsure = true,
                    Some(true) => {}
                }
            }
            return if unsure { None } else { Some(true) };
        }
        // `{ x: number }` where `{ x: number, y: number }` is declared: every
        // field the declaration needs must be there and fit.
        if let (T::Table(have), T::Table(want)) = (c, p) {
            let mut unsure = false;
            for w in want.iter().filter(|w| !w.optional && !maybe_nil(&w.ty)) {
                // `[1]` is one of `[number]`; a name is one of `[string]`.
                let same = |h: &crate::luacats::TableField| match (&h.key, &w.key) {
                    (a, b) if a == b => true,
                    (Key::Index(a), Key::Index(b)) => numeric(a).is_some() && numeric(b).is_some(),
                    (Key::Name(_), Key::Index(b)) => is(b, "string"),
                    _ => false,
                };
                let Some(h) = have.iter().find(|h| same(h)) else { return Some(false) };
                match self.cast(&h.ty, &w.ty, depth + 1) {
                    Some(false) => return Some(false),
                    None => unsure = true,
                    Some(true) => {}
                }
            }
            return if unsure { None } else { Some(true) };
        }
        let (ck, pk) = (self.cast_kind(c), self.cast_kind(p));
        // A literal declaration (`'a'|'b'`) takes a value of its base type only
        // when the value's literal is known.
        if matches!(p, T::Str(..) | T::Int(_) | T::Bool(_)) {
            return match (&ck, &pk) {
                (Kind::Basic(a), Kind::Basic(b)) if a == b || matches!((*a, *b), ("integer", "number") | ("number", "integer")) => None,
                (Kind::Basic(_), Kind::Basic(_)) => Some(false),
                _ => None,
            };
        }
        match (ck, pk) {
            (Kind::Unknown, _) | (_, Kind::Unknown) => None,
            // A table with `__call` is callable.
            (Kind::Basic("table"), Kind::Basic("function")) => None,
            (Kind::Basic(a), Kind::Basic(b)) => Some(a == b || matches!((a, b), ("integer", "number") | ("number", "integer"))),
            (Kind::Class(_), Kind::Basic("table")) | (Kind::Basic("table"), Kind::Class(_)) => Some(true),
            (Kind::Class(x), Kind::Class(y)) => {
                if x == y {
                    return Some(true);
                }
                match self.class_extends(&x, &|n| n == y, 0) {
                    // An `interface` is a shape (TypeScript): a class that has
                    // every field it needs fits it.
                    Some(false) if self.declared_class(&y).is_some_and(|d| d.interface) => self.fits_interface(&x, &y, depth),
                    found => found,
                }
            }
            (Kind::Class(x), Kind::Basic(b)) => self.class_extends(&x, &|n| n == b, 0),
            // `---@class A: string` takes a string.
            (Kind::Basic(a), Kind::Class(y)) => self.class_extends(&y, &|n| n == a, 0),
        }
    }

    /// Whether class `x` fits `interface` `y` (with its parents) as TypeScript
    /// checks a shape: every field `y` needs, and every optional one `x` has,
    /// of a type that fits; an all-optional `y` shares at least one field
    /// with `x` (the weak type check). `None` when it cannot be told.
    /// A pair reached again while it is being checked fits (TypeScript's
    /// "maybe" for recursive types); a result is kept once it does not lean on
    /// an outer pair, so a recursive interface is walked once per pair.
    fn fits_interface(&self, x: &str, y: &str, depth: usize) -> Option<bool> {
        let key = (x.to_string(), y.to_string());
        if let Some(r) = self.fits.borrow().get(&key) {
            return *r;
        }
        if let Some(i) = self.fitting.borrow().iter().position(|k| *k == key) {
            self.guess();
            self.fit_low.set(self.fit_low.get().min(i));
            return Some(true);
        }
        let at = self.fitting.borrow().len();
        self.fitting.borrow_mut().push(key.clone());
        let outer = self.fit_low.replace(usize::MAX);
        let outer_cut = self.fit_cut.replace(false);
        let r = self.fits_interface_walk(x, y, depth);
        self.fitting.borrow_mut().pop();
        let low = self.fit_low.get();
        self.fit_low.set(outer.min(low));
        let cut = self.fit_cut.get();
        self.fit_cut.set(outer_cut || cut);
        if low >= at && !cut {
            self.fits.borrow_mut().insert(key, r);
        }
        r
    }

    fn fits_interface_walk(&self, x: &str, y: &str, depth: usize) -> Option<bool> {
        let mut unsure = false;
        let mut stack = vec![y.to_string()];
        let mut seen = crate::fx::HashSet::default();
        let (mut fields, mut shared, mut required) = (0, false, false);
        while let Some(c) = stack.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            let def = self.declared_class(&c)?;
            if !def.indexes.is_empty() {
                return None;
            }
            for f in &def.fields {
                fields += 1;
                let optional = nil_able(&f.ty);
                required |= !optional;
                let Some(have) = self.member_of_type(&name(x), &Key::Name(f.name.clone())) else {
                    if optional {
                        continue;
                    }
                    return Some(false);
                };
                shared = true;
                match self.cast(&have, &f.ty, depth + 1) {
                    Some(false) => return Some(false),
                    None => unsure = true,
                    Some(true) => {}
                }
            }
            stack.extend(def.parents.iter().cloned());
        }
        // A class value has its methods even with no field declared, so an
        // empty class is no `{}` here.
        if fields > 0 && !required && !shared {
            return Some(false);
        }
        if unsure { None } else { Some(true) }
    }

    /// Whether a declared type takes nil (`T?`, `T|nil`, `any`); `None` when
    /// it cannot be told.
    fn takes_nil(&self, p: &T, depth: usize) -> Option<bool> {
        if depth > 8 {
            return None;
        }
        match p {
            T::Optional(_) => Some(true),
            T::Union(ps) => {
                let mut unsure = false;
                for m in ps {
                    match self.takes_nil(m, depth + 1) {
                        Some(true) => return Some(true),
                        None => unsure = true,
                        Some(false) => {}
                    }
                }
                if unsure { None } else { Some(false) }
            }
            T::Name(n) if matches!(n.as_str(), "nil" | "any" | "unknown") => Some(true),
            T::Name(n) if let Some(a) = self.aliases.get(n) => self.takes_nil(a, depth + 1),
            T::Name(n) if BASIC.contains(&n.as_str()) || self.declared_class(n).is_some() => Some(false),
            T::Table(_) | T::Array(_) | T::Tuple(_) | T::Fun(_) | T::Str(..) | T::Int(_) | T::Bool(_) => Some(false),
            T::Generic(n, _) if n == "table" => Some(false),
            _ => None,
        }
    }

    /// Whether a class of this file has a parent `want` (at any depth): `None`
    /// when a parent is not a class of this file or a basic type.
    fn class_extends(&self, class: &str, want: &dyn Fn(&str) -> bool, depth: usize) -> Option<bool> {
        if depth > 8 {
            return None;
        }
        let def = self.declared_class(class)?;
        let mut unsure = false;
        for parent in &def.parents {
            if want(parent) {
                return Some(true);
            }
            if BASIC.contains(&parent.as_str()) {
                continue;
            }
            match self.class_extends(parent, want, depth + 1) {
                Some(true) => return Some(true),
                None => unsure = true,
                Some(false) => {}
            }
        }
        if unsure { None } else { Some(false) }
    }

    fn cast_kind(&self, t: &T) -> Kind {
        match t {
            T::Name(n) => match BASIC.iter().find(|b| **b == n) {
                Some(b) => Kind::Basic(b),
                None if self.declared_class(n).is_some() && !self.aliases.contains_key(n) => Kind::Class(n.clone()),
                None => Kind::Unknown,
            },
            T::Str(..) => Kind::Basic("string"),
            T::Int(_) => Kind::Basic("integer"),
            T::Bool(_) => Kind::Basic("boolean"),
            T::Table(_) | T::Array(_) | T::Tuple(_) => Kind::Basic("table"),
            T::Generic(n, _) if n == "table" => Kind::Basic("table"),
            T::Fun(_) => Kind::Basic("function"),
            _ => Kind::Unknown,
        }
    }

    /// Whether a type names a literal (`1`, `'a'`, `true`) among its members,
    /// through aliases and enums.
    fn wants_literal(&self, t: &T, depth: usize) -> bool {
        match t {
            T::Str(..) | T::Int(_) | T::Bool(_) => true,
            T::Optional(i) => self.wants_literal(i, depth),
            T::Union(ps) => ps.iter().any(|p| self.wants_literal(p, depth)),
            T::Name(n) if depth < 8 => self.aliases.get(n).is_some_and(|a| self.wants_literal(a, depth + 1)),
            T::Generic(n, args) if depth < 8 && self.is_type_op(n) => self.type_op(n, args, 0).is_some_and(|a| self.wants_literal(&a, depth + 1)),
            _ => false,
        }
    }

    /// Members that name a union alias (`---@alias L string|table`) become
    /// its members, for a type test to keep or drop each.
    fn open_aliases(&self, parts: Vec<T>) -> Vec<T> {
        parts
            .into_iter()
            .flat_map(|m| match &m {
                T::Name(n) if matches!(self.aliases.get(n), Some(T::Union(_) | T::Optional(_))) => members_of(&self.expand(&m)),
                _ => vec![m],
            })
            .collect()
    }

    fn expand(&self, t: &T) -> T {
        match t {
            // An alias of an operator (`type MT = typeof M`): what it stands for.
            T::Name(n) => match self.aliases.get(n) {
                Some(body @ T::Generic(op, _)) if self.is_type_op(op) => self.expand(body),
                Some(body) => body.clone(),
                None => t.clone(),
            },
            T::Optional(inner) => self.expand(inner),
            // What the operator stands for, expanded under the same depth
            // guard (`---@type typeof x` above `local x` names itself).
            T::Generic(n, args) if self.is_type_op(n) => {
                let d = self.depth.get();
                if d >= MAX_DEPTH {
                    self.guess();
                    return t.clone();
                }
                self.depth.set(d + 1);
                let found = self.type_op(n, args, 0).map(|r| self.expand(&r));
                self.depth.set(d);
                found.unwrap_or_else(|| t.clone())
            }
            _ => t.clone(),
        }
    }

    /// `A & B`, `keyof T`, `T['k']` and TypeScript's utility types
    /// (`Partial<T>`), unless a class or alias of that name is declared.
    fn is_type_op(&self, n: &str) -> bool {
        n.starts_with('@') || (crate::luacats::UTILITY_TYPES.contains(&n) && self.class_def(n).is_none() && !self.aliases.contains_key(n))
    }

    /// A type operator as the type it stands for, in the forms the engine
    /// knows (a table shape, a union, a field's type); None when an operand
    /// is not known here.
    /// `depth`: the cast depth of the caller, which the casts inside go on
    /// from (they never restart at 0).
    fn type_op(&self, n: &str, args: &[T], depth: usize) -> Option<T> {
        let d = self.depth.get();
        if d >= MAX_DEPTH || depth > 8 {
            self.guess();
            return None;
        }
        self.depth.set(d + 1);
        let found = self.type_op_inner(n, args, depth);
        self.depth.set(d);
        found
    }

    fn type_op_inner(&self, n: &str, args: &[T], depth: usize) -> Option<T> {
        use crate::luacats::{OP_AND, OP_ASSERTS, OP_INDEX, OP_IS, OP_KEYOF, OP_READONLY, OP_TYPEOF, TableField};
        let first = args.first()?;
        // The string literals of a key type (`'a'|'b'`).
        let names = |k: &T| -> Option<Vec<String>> {
            members_of(&self.expand(k))
                .into_iter()
                .map(|m| match m {
                    T::Str(s, _) => Some(s),
                    _ => None,
                })
                .collect()
        };
        let shape = |fields: Vec<TableField>| Some(T::Table(fields));
        let nonempty = |parts: Vec<T>| if parts.is_empty() { name("never") } else { union(parts) };
        Some(match n {
            OP_KEYOF => nonempty(
                self.type_fields(first)?
                    .into_iter()
                    .filter_map(|f| match f.key {
                        Key::Name(k) => Some(T::Str(k, crate::luacats::Quote(false))),
                        _ => None,
                    })
                    .collect(),
            ),
            OP_INDEX => {
                let mut found = Vec::new();
                for k in members_of(&self.expand(args.get(1)?)) {
                    let key = match k {
                        T::Str(s, _) => Key::Name(s),
                        k => Key::Index(k),
                    };
                    // `Api['f']` of another file's class: also what that file writes on it.
                    let ext = || match (first, &key) {
                        (T::Name(c), Key::Name(k)) => self.ext_written_member(c, k),
                        _ => None,
                    };
                    found.push(self.member_of_type(first, &key).or_else(ext)?);
                }
                nonempty(found)
            }
            OP_AND => {
                let mut out: Vec<TableField> = Vec::new();
                for a in args {
                    for f in self.type_fields(a)? {
                        match out.iter_mut().find(|o| o.key == f.key) {
                            // Both have it: the narrower type (`string & 'a'` is `'a'`).
                            Some(o) => {
                                if self.cast(&f.ty, &o.ty, depth + 1) == Some(true) {
                                    o.ty = f.ty;
                                }
                                o.optional &= f.optional;
                            }
                            None => out.push(f),
                        }
                    }
                }
                return shape(out);
            }
            "Partial" => return shape(self.type_fields(first)?.into_iter().map(|f| TableField { optional: true, ..f }).collect()),
            "Required" => return shape(self.type_fields(first)?.into_iter().map(|f| TableField { optional: false, ty: non_nil(f.ty), ..f }).collect()),
            OP_READONLY => first.clone(),
            OP_TYPEOF => {
                let T::Name(path) = first else { return None };
                let mut parts = path.split('.');
                let mut t = self.value_type_by_name(parts.next()?)?;
                for p in parts {
                    t = self.member_of_type(&t, &Key::Name(p.to_string()))?;
                }
                t
            }
            // A type predicate is the `boolean` the function returns.
            OP_IS | "TypeGuard" => name("boolean"),
            OP_ASSERTS => name("nil"),
            "Readonly" => match self.type_fields(first) {
                Some(fields) => return shape(fields.into_iter().map(|f| TableField { ty: readonly(f.ty), ..f }).collect()),
                None => first.clone(),
            },
            "Pick" | "Omit" => {
                let keep = names(args.get(1)?)?;
                let pick = n == "Pick";
                return shape(self.type_fields(first)?.into_iter().filter(|f| matches!(&f.key, Key::Name(k) if keep.contains(k)) == pick).collect());
            }
            "Record" => match names(first) {
                Some(keys) => {
                    let v = args.get(1)?.clone();
                    return shape(keys.into_iter().map(|k| TableField { key: Key::Name(k), ty: v.clone(), optional: false }).collect());
                }
                None => T::Generic("table".to_string(), vec![first.clone(), args.get(1)?.clone()]),
            },
            "Exclude" | "Extract" => {
                let e = args.get(1)?;
                let keep = n == "Extract";
                nonempty(members_of(&self.expand(first)).into_iter().filter(|m| (self.cast(m, e, depth + 1) == Some(true)) == keep).collect())
            }
            "NonNullable" => non_nil(self.expand(first)),
            "ReturnType" => match self.expand(first) {
                T::Fun(f) => f.rets.first().map(|r| r.ty.clone()).unwrap_or_else(|| name("nil")),
                _ => return None,
            },
            "Parameters" => match self.expand(first) {
                T::Fun(f) => T::Tuple(f.params.iter().map(|p| p.ty.clone().unwrap_or_else(|| name("any"))).collect()),
                _ => return None,
            },
            _ => return None,
        })
    }

    /// The named fields of a table shape or a class (parents included, the
    /// nearest first), for the type operators.
    fn type_fields(&self, t: &T) -> Option<Vec<crate::luacats::TableField>> {
        use crate::luacats::TableField;
        match self.expand(t) {
            T::Table(fields) => Some(fields),
            T::Name(c) => {
                self.class_def(&c)?;
                let mut out: Vec<TableField> = Vec::new();
                let mut todo = vec![c];
                let mut seen = crate::fx::HashSet::default();
                while let Some(c) = todo.pop() {
                    if !seen.insert(c.clone()) || seen.len() > 16 {
                        continue;
                    }
                    let Some(def) = self.class_def(&c) else { continue };
                    for f in &def.fields {
                        if out.iter().any(|o| matches!(&o.key, Key::Name(k) if *k == f.name)) {
                            continue;
                        }
                        let (ty, optional) = match &f.ty {
                            T::Optional(inner) => ((**inner).clone(), true),
                            ty => (ty.clone(), false),
                        };
                        out.push(TableField { key: Key::Name(f.name.clone()), ty, optional });
                    }
                    todo.extend(def.parents.iter().rev().cloned());
                }
                Some(out)
            }
            _ => None,
        }
    }

    fn global_type(&self, global: &str) -> T {
        if let Some(known) = self.globals.borrow().get(global) {
            if known.is_none() {
                self.met_open(&MemoKey::Global(global.to_string()));
            }
            return known.clone().unwrap_or_else(unknown);
        }
        self.globals.borrow_mut().insert(global.to_string(), None);
        let (k, saved) = self.open_memo(MemoKey::Global(global.to_string()));
        let t = self.global_type_inner(global);
        if self.exhausted.get() {
            self.globals.borrow_mut().remove(global);
        } else {
            self.globals.borrow_mut().insert(global.to_string(), Some(t.clone()));
        }
        self.close_memo(&MemoKey::Global(global.to_string()), k, saved);
        t
    }

    fn global_type_inner(&self, global: &str) -> T {
        if let Some(t) = self.ext_globals.get(global) {
            return t.clone();
        }
        self.deeper(|| {
            let mut parts = Vec::new();
            for r in self.names.refs.iter().filter(|r| r.target == Target::Global && r.access == Access::Write && &self.text[r.range] == global) {
                let Some(e) = crate::util::token_at(&self.root, r.range.start()).and_then(|t| t.parent()) else { continue };
                if let Some(v) = self.assigned_value(&e) {
                    parts.push(v);
                } else if e.kind() == FUNC_NAME {
                    // `function Y() end`, wherever it is in the file.
                    parts.push(name("function"));
                }
            }
            // `rawset(_G, 'Name', value)`.
            for call in self.root.descendants().filter(|n| n.kind() == CALL_EXPR) {
                let Some(callee) = call.first_child() else { continue };
                if self.builtin(&callee) != "rawset" {
                    continue;
                }
                let args: Vec<SyntaxNode> = call.children().find(|c| c.kind() == ARG_LIST).map(|a| a.children().collect()).unwrap_or_default();
                if args.len() == 3
                    && &self.text[args[0].text_range()] == "_G"
                    && crate::util::unquote(&self.text[args[1].text_range()]) == Some(global)
                {
                    let tags = call.ancestors().find(|a| a.kind() == CALL_STAT).map(|s| stat_tags(self.text, &s)).unwrap_or_default();
                    match tags.into_iter().find_map(|t| match t {
                        Tag::Class { name: c, .. } => Some(c),
                        _ => None,
                    }) {
                        Some(c) => parts.push(name(&c)),
                        None => parts.push(self.expr_type(&args[2])),
                    }
                }
            }
            if parts.is_empty() {
                // The library's declared type for a global it defines.
                if let Some(item) = crate::library::library().get(global).iter().find(|i| i.function) {
                    let _ = item;
                    return name("function");
                }
                // A table global of the library (`math`): its class (`mathlib`).
                // Not `_G`: its fields are every global, set in any file.
                if global != "_G"
                    && let Some(c) = crate::library::global_class(global)
                {
                    return name(&c);
                }
                return unknown();
            }
            union(parts)
        })
    }

    fn expr_type(&self, e: &SyntaxNode) -> T {
        let key = (e.text_range(), e.kind());
        if let Some(known) = self.exprs.borrow().get(&key) {
            if known.is_none() {
                self.met_open(&MemoKey::Expr(key));
            }
            return known.clone().unwrap_or_else(unknown);
        }
        self.exprs.borrow_mut().insert(key, None);
        let (k, saved) = self.open_memo(MemoKey::Expr(key));
        let t = match self.cast_after(e) {
            // `--[[@as const]]`: the value's literal shape.
            Some(t) if is(&t, "const") => self.deeper(|| self.const_shape(e, 0)),
            Some(t) => t,
            None => self.deeper(|| self.expr_type_inner(e)),
        };
        self.exprs.borrow_mut().insert(key, Some(t.clone()));
        self.close_memo(&MemoKey::Expr(key), k, saved);
        t
    }

    fn cast_after(&self, e: &SyntaxNode) -> Option<T> {
        cast_after(e)
    }

    fn expr_type_inner(&self, e: &SyntaxNode) -> T {
        match e.kind() {
            LITERAL_EXPR => e.first_token().and_then(|t| token_kind_type(&t)).unwrap_or_else(unknown),
            // `{...}` alone is an array of what `...` holds.
            TABLE_EXPR => match e.children().collect::<Vec<_>>().as_slice() {
                [f] if f.kind() == FIELD_POS && f.first_child().is_some_and(|v| v.kind() == VARARG_EXPR) => T::Array(Box::new(self.vararg_type(f))),
                _ => name("table"),
            },
            FUNCTION_EXPR => name("function"),
            VARARG_EXPR => self.vararg_type(e),
            PAREN_EXPR => e.first_child().map_or_else(unknown, |c| self.expr_type(&c)),
            // `.tlua` `x!`: nil taken away.
            NON_NULL_EXPR => e.first_child().map_or_else(unknown, |c| non_nil(self.expr_type(&c))),
            // `v satisfies T`: `v`'s own type.
            SATISFIES_EXPR => e.first_child().map_or_else(unknown, |c| self.expr_type(&c)),
            // `.tlua`: `x as T` is a `T`, as `x --[[@as T]]`.
            CAST_EXPR => match e.children().find(|c| c.kind() == AS_TYPE).and_then(|a| a.children().find_map(|c| crate::tlua::doc_type(&c))) {
                // `v as const`: `v`'s literal shape.
                Some(t) if is(&t, "const") => e.first_child().map_or_else(unknown, |c| self.const_shape(&c, 0)),
                Some(t) => t,
                None => e.first_child().map_or_else(unknown, |c| self.expr_type(&c)),
            },
            NAME_EXPR => {
                let Some(tok) = e.first_token() else { return unknown() };
                match self.ref_at(tok.text_range()).map(|r| r.target) {
                    Some(Target::Decl(d)) => self.read_type(e, d),
                    Some(Target::Global) => self.global_read(e, tok.text()),
                    None => unknown(),
                }
            }
            UNARY_EXPR => {
                let op = e.first_token().map(|t| t.kind());
                let operand = e.first_child().map(|c| self.expr_type(&c));
                let op_name = match op {
                    Some(MINUS) => "unm",
                    Some(HASH) => "len",
                    Some(TILDE) => "bnot",
                    _ => "",
                };
                if let Some(t) = operand.as_ref().and_then(|o| self.operator(o, op_name, None)) {
                    return t;
                }
                match op {
                    Some(NOT_KW) => name("boolean"),
                    Some(HASH) => name("integer"),
                    Some(TILDE) => name("integer"),
                    Some(MINUS) => match operand.as_ref().and_then(numeric) {
                        Some(true) => name("integer"),
                        _ => name("number"),
                    },
                    _ => unknown(),
                }
            }
            BINARY_EXPR => self.binary_type(e),
            CALL_EXPR | METHOD_CALL_EXPR => self.call_returns(e).into_iter().next().unwrap_or_else(|| name("nil")),
            INDEX_EXPR => {
                let Some(object) = e.first_child() else { return unknown() };
                // `exports['res']` / `exports.res`: the resource's export proxy, a
                // table its calls are typed through.
                if crate::api::exports_key(self.text, self.names, e).is_some() {
                    return name("table");
                }
                let key = match crate::lint::field_name(e) {
                    Some(f) => Key::Name(f.text().to_string()),
                    None => match e.children().nth(1) {
                        Some(k) if k.kind() == LITERAL_EXPR => {
                            let s = &self.text[k.text_range()];
                            match crate::util::unquote(s) {
                                Some(v) => Key::Name(v.to_string()),
                                None => Key::Index(s.parse::<i64>().map(T::Int).unwrap_or_else(|_| self.expr_type(&k))),
                            }
                        }
                        Some(k) => Key::Index(self.expr_type(&k)),
                        None => return unknown(),
                    },
                };
                let t = self.index_type(&object, &key);
                if has_unknown(&t)
                    && let Some(w) = self.path_write(e)
                {
                    return w;
                }
                // A field a system's code sets under a computed key.
                if has_unknown(&t)
                    && let Key::Name(field) = &key
                    && let Some(f) = self.system_field(&object, field)
                {
                    return self.global_field_guarded(e, &object, field, f, true);
                }
                // A field other files set to literals (`Workspace::ext_global_fields`).
                if has_unknown(&t)
                    && let Some(f) = global_field_path(self.text, self.names, e).and_then(|p| self.ext_globals.get(&p))
                {
                    return match &key {
                        Key::Name(field) if object.kind() == NAME_EXPR => self.global_field_guarded(e, &object, field, f.clone(), false),
                        _ => f.clone(),
                    };
                }
                // A function another file writes on a global table, read as a
                // value (`local f = Ed.find`): its one signature.
                if has_unknown(&t)
                    && !self.ext_calls.is_empty()
                    && is_value_read(e)
                    && let Some(key) = callee_key(self.text, self.names, e)
                    && let Some([f]) = self.ext_funs_at(e, &key, None).as_deref()
                {
                    return T::Fun(Box::new(f.clone()));
                }
                // A function of a library table read as a value (`math.floor`).
                if has_unknown(&t)
                    && let Some(path) = global_field_path(self.text, self.names, e)
                    && crate::library::library().get(&path).iter().any(|i| i.function)
                {
                    return name("function");
                }
                match self.field_guard(e).or_else(|| self.field_flow(e, &t)) {
                    Some(f) if !has_unknown(&t) => self.apply_effect(t, f),
                    _ => t,
                }
            }
            _ => unknown(),
        }
    }

    /// `if type(t.v) == 'string' then ... t.v ... end`, `type(t.v) == 'string'
    /// and t.v`: what the test says of the field read `e` (`local.field`), when
    /// neither the local nor the field is written between the test and the read.
    fn field_guard(&self, e: &SyntaxNode) -> Option<Effect> {
        let object = e.first_child().filter(|o| o.kind() == NAME_EXPR)?;
        let field = crate::lint::field_name(e)?;
        let target = self.ref_at(object.first_token()?.text_range())?.target;
        let Target::Decl(d) = target else { return None };
        // A condition can only test the field if its text names it.
        let may_test = |c: &SyntaxNode| self.text[c.text_range()].contains(field.text());
        let same = |x: &SyntaxNode| {
            x.kind() == INDEX_EXPR
                && crate::lint::field_name(x).is_some_and(|f| f.text() == field.text())
                && x.first_child().filter(|o| o.kind() == NAME_EXPR).and_then(|o| o.first_token()).and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == target)
        };
        let mut node = e.clone();
        let mut found = None;
        while let Some(parent) = node.parent() {
            match parent.kind() {
                FUNC_BODY => break,
                // `t.v and t.v.x`, `not t.v or #t.v`.
                BINARY_EXPR if parent.first_child().as_ref() != Some(&node) => {
                    let op = parent.children_with_tokens().filter_map(|x| x.into_token()).find(|t| matches!(t.kind(), AND_KW | OR_KW)).map(|t| t.kind());
                    if let Some(op) = op
                        && let Some(f) = parent.first_child().filter(may_test).and_then(|l| self.field_type_effect(&l, &same, op == AND_KW))
                    {
                        found = Some((f, parent.first_child()?));
                        break;
                    }
                }
                BLOCK if let Some(owner) = parent.parent().filter(|o| matches!(o.kind(), IF_STAT | ELSEIF_CLAUSE)) => {
                    if let Some(cond) = owner.first_child().filter(may_test)
                        && let Some(f) = self.field_type_effect(&cond, &same, true)
                    {
                        found = Some((f, cond));
                        break;
                    }
                }
                _ => {}
            }
            node = parent;
        }
        let (f, cond) = found?;
        let between = TextRange::new(cond.text_range().end(), e.text_range().start());
        let local_written = self.names.refs.iter().any(|r| r.target == Target::Decl(d) && r.access == Access::Write && between.contains_range(r.range));
        let field_written = self.root.covering_element(between).as_node().into_iter().flat_map(|n| n.descendants()).filter(|n| n.kind() == VAR_LIST).flat_map(|l| l.children().collect::<Vec<_>>()).any(|v| between.contains_range(v.text_range()) && same(&v));
        (!local_written && !field_written).then_some(f)
    }

    /// What the statements before the field read `e` (`local.field`) in its
    /// block and the blocks around it, up to its function or a loop, do to
    /// the field its type declares (`declared`, a `---@field` or a shape's):
    /// a write gives its value, when it may be one; an `if` whose test or
    /// branches touch it gives, for each branch that falls through, what the
    /// tests passed leave and what the branch writes. None when nothing
    /// before says anything, or when the walk meets what it cannot follow
    /// (the local written again, the field written in a loop or a `do`
    /// block). A field no doc declares keeps its type (LuaLS's: the
    /// constructor's, the `---@type` write's).
    fn field_flow(&self, e: &SyntaxNode, declared: &T) -> Option<Effect> {
        let object = e.first_child().filter(|o| o.kind() == NAME_EXPR)?;
        let field = crate::lint::field_name(e)?;
        let Target::Decl(d) = self.ref_at(object.first_token()?.text_range())?.target else { return None };
        if !self.declares_field(&non_nil(self.expr_type(&object)), field.text()) {
            return None;
        }
        // Only a field the function writes on the local before the read.
        let home = e.ancestors().find(|a| a.kind() == FUNC_BODY);
        let written = self.name_field_writes().get(field.text())?.iter().any(|(o, w)| {
            o.end() <= e.text_range().start() && self.ref_at(*o).is_some_and(|r| r.target == Target::Decl(d)) && w.ancestors().find(|a| a.kind() == FUNC_BODY) == home
        });
        if !written {
            return None;
        }
        let same = |x: &SyntaxNode| {
            x.kind() == INDEX_EXPR
                && crate::lint::field_name(x).is_some_and(|f| f.text() == field.text())
                && x.first_child().filter(|o| o.kind() == NAME_EXPR).and_then(|o| o.first_token()).and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Decl(d))
        };
        let flow = FieldFlow { inf: self, d, field: field.text(), same: &same, reachable: self.reachable_table(d, field.text()), declared };
        // The latest first.
        let mut steps: Vec<Effect> = Vec::new();
        let mut node = e.clone();
        'walk: while let Some(parent) = node.parent() {
            match parent.kind() {
                FUNC_BODY => break,
                BLOCK => {
                    let before: Vec<SyntaxNode> = parent.children().take_while(|s| *s != node).collect();
                    for s in before.iter().rev() {
                        match flow.stat(s)? {
                            Some(Effect::Set(t)) => {
                                steps.push(Effect::Set(t));
                                break 'walk;
                            }
                            Some(f) => steps.push(f),
                            None => {}
                        }
                    }
                    let owner = parent.parent()?;
                    match owner.kind() {
                        WHILE_STAT | REPEAT_STAT | NUMERIC_FOR_STAT | GENERIC_FOR_STAT | FUNC_BODY => break,
                        ELSEIF_CLAUSE | ELSE_CLAUSE => node = owner.parent()?,
                        _ => node = owner,
                    }
                }
                // A loop's condition runs again after its body and after
                // whatever else ran meanwhile (a polling loop waits for
                // another thread or a callback to set the field): the writes
                // before the loop do not settle it.
                WHILE_STAT | REPEAT_STAT => return None,
                _ => node = parent,
            }
        }
        steps.reverse();
        (!steps.is_empty()).then_some(Effect::Then(steps))
    }

    /// Whether code a call runs may reach local `d` to set its `field`: it is
    /// stored somewhere else (`G = t`, `x.t = t`, `{ t }`, `return t`), or a
    /// function that captures it writes the field (`t.field = v`, `t[k] =
    /// v`), stores it or hands it on. One pass over the file's names, kept.
    fn reachable_table(&self, d: usize, field: &str) -> bool {
        let reach = self.reach.get_or_init(|| {
            let at = |r: TextRange| crate::util::token_at(&self.root, r.start()).and_then(|t| t.parent());
            let fun = |n: &SyntaxNode| n.ancestors().find(|a| a.kind() == FUNC_BODY);
            let mut out: HashMap<usize, Reach> = HashMap::default();
            for r in self.names.refs.iter().filter(|r| matches!(r.access, Access::Read | Access::FieldSet)) {
                let Target::Decl(d) = r.target else { continue };
                let Some(e) = at(r.range).filter(|e| e.kind() == NAME_EXPR) else { continue };
                let Some(p) = e.parent() else { continue };
                if matches!(p.kind(), EXPR_LIST | FIELD_NAMED | FIELD_POS | FIELD_INDEXED) {
                    out.entry(d).or_default().anywhere = true;
                    continue;
                }
                let home = at(self.names.decls[d].range).and_then(|n| fun(&n));
                if fun(&e) == home {
                    continue;
                }
                let handed = p.kind() == ARG_LIST || (p.kind() == METHOD_CALL_EXPR && p.first_child().as_ref() == Some(&e));
                if handed {
                    out.entry(d).or_default().anywhere = true;
                } else if p.kind() == INDEX_EXPR && p.first_child().as_ref() == Some(&e) && p.parent().is_some_and(|l| l.kind() == VAR_LIST) {
                    let f = crate::lint::field_name(&p).map(|f| f.text().to_string());
                    out.entry(d).or_default().fields.push(f);
                }
            }
            out
        });
        reach.get(&d).is_some_and(|r| r.anywhere || r.fields.iter().any(|f| f.as_deref().is_none_or(|f| f == field)))
    }

    /// Whether a doc gives type `t` a field `field`: a `---@field` of its
    /// class or a parent, a key of its `{ a: T }` shape.
    fn declares_field(&self, t: &T, field: &str) -> bool {
        match self.expand_aliases(t, 0) {
            T::Name(c) | T::Generic(c, _) => {
                let mut stack = vec![c];
                let mut seen = crate::fx::HashSet::default();
                while let Some(c) = stack.pop() {
                    if !seen.insert(c.clone()) || seen.len() > 16 {
                        continue;
                    }
                    let Some(def) = self.class_def(&c) else { continue };
                    if def.fields.iter().any(|f| f.name == field) {
                        return true;
                    }
                    stack.extend(def.parents.iter().cloned());
                }
                false
            }
            T::Table(fields) => fields.iter().any(|f| matches!(&f.key, Key::Name(n) if n == field)),
            _ => false,
        }
    }

    /// [`Self::type_effect`] for a field: `type(t.v) == 'string'` where `same(t.v)`.
    fn field_type_effect(&self, cond: &SyntaxNode, same: &dyn Fn(&SyntaxNode) -> bool, truth: bool) -> Option<Effect> {
        // `if t.v then`: set and not false.
        if same(cond) {
            return truth.then_some(Effect::Truthy);
        }
        match cond.kind() {
            PAREN_EXPR => self.field_type_effect(&cond.first_child()?, same, truth),
            UNARY_EXPR if cond.first_token().is_some_and(|t| t.kind() == NOT_KW) => self.field_type_effect(&cond.first_child()?, same, !truth),
            BINARY_EXPR => {
                let mut kids = cond.children();
                let (l, r) = (kids.next()?, kids.next()?);
                let op = cond.children_with_tokens().filter_map(|x| x.into_token()).find(|t| !matches!(t.kind(), WHITESPACE | COMMENT))?.kind();
                match op {
                    AND_KW if truth => self.field_type_effect(&l, same, true).or_else(|| self.field_type_effect(&r, same, true)),
                    OR_KW if !truth => self.field_type_effect(&l, same, false).or_else(|| self.field_type_effect(&r, same, false)),
                    // `t.v == nil`, `t.v ~= nil`.
                    EQ2 | NEQ if (same(&l) && is_nil_literal(&r)) || (same(&r) && is_nil_literal(&l)) => Some(if (op == EQ2) == truth { Effect::Nil } else { Effect::NonNil }),
                    EQ2 | NEQ => {
                        let test = |call: &SyntaxNode, lit: &SyntaxNode| -> Option<String> {
                            if call.kind() != CALL_EXPR || self.builtin(&call.first_child()?) != "type" || lit.kind() != LITERAL_EXPR {
                                return None;
                            }
                            let arg = call.children().find(|c| c.kind() == ARG_LIST)?.first_child()?;
                            same(&arg).then(|| crate::util::unquote(&self.text[lit.text_range()]).map(str::to_string))?
                        };
                        let lit = test(&l, &r).or_else(|| test(&r, &l))?;
                        if lit == "nil" {
                            return None;
                        }
                        Some(if (op == EQ2) == truth { Effect::Narrow(name(&lit)) } else { Effect::Exclude(name(&lit)) })
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The `---@class` on an `a.b = v` of the file.
    fn path_class(&self, path: &str) -> Option<String> {
        self.path_writes_map().get(path)?.iter().find_map(|w| match crate::luacats::own(&stat_tags(self.text, &w.parent()?.parent()?))? {
            crate::luacats::Own::Class(c) => Some(c.to_string()),
            crate::luacats::Own::Type(_) => None,
        })
    }

    fn name_field_writes(&self) -> &HashMap<String, Vec<(TextRange, SyntaxNode)>> {
        self.name_field_writes.get_or_init(|| {
            let mut out: HashMap<String, Vec<(TextRange, SyntaxNode)>> = HashMap::default();
            for list in self.root.descendants().filter(|n| n.kind() == VAR_LIST) {
                for v in list.children().filter(|v| v.kind() == INDEX_EXPR) {
                    let Some(object) = v.first_child().filter(|o| o.kind() == NAME_EXPR).and_then(|o| o.first_token()) else { continue };
                    let field = crate::lint::field_name(&v).map(|f| f.text().to_string()).unwrap_or_default();
                    out.entry(field).or_default().push((object.text_range(), v));
                }
            }
            // `function M.f()` / `function M:f()`; `function M.a.b()` writes
            // on `M.a`, not `a` on `M`.
            for f in self.root.descendants().filter(|n| n.kind() == FUNC_NAME) {
                let names: Vec<SyntaxToken> = f.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).collect();
                if let [object, field] = names.as_slice() {
                    out.entry(field.text().to_string()).or_default().push((object.text_range(), f));
                }
            }
            out
        })
    }

    fn path_writes_map(&self) -> &HashMap<String, Vec<SyntaxNode>> {
        self.path_writes.get_or_init(|| {
            let mut out: HashMap<String, Vec<SyntaxNode>> = HashMap::default();
            for list in self.root.descendants().filter(|n| n.kind() == VAR_LIST) {
                for v in list.children().filter(|v| v.kind() == INDEX_EXPR) {
                    if let Some(p) = name_path(self.text, &v) {
                        out.entry(p).or_default().push(v);
                    }
                }
            }
            // `function a.b.c() end`.
            for f in self.root.descendants().filter(|n| n.kind() == FUNC_NAME) {
                if f.children_with_tokens().any(|e| e.kind() == COLON) {
                    continue;
                }
                let parts: Vec<String> = f.children_with_tokens().filter_map(|e| e.into_token()).filter(|t| t.kind() == NAME).map(|t| t.text().to_string()).collect();
                if parts.len() > 1 {
                    out.entry(parts.join(".")).or_default().push(f);
                }
            }
            out
        })
    }

    /// `a.b` read where nothing else types it: what every `a.b = v` of the
    /// file writes (a `---@class` on one names it), `nil` writes left out;
    /// none when a write's value is not known.
    fn path_write(&self, e: &SyntaxNode) -> Option<T> {
        let path = name_path(self.text, e)?;
        let writes = match self.path_writes_map().get(&path) {
            Some(w) => w,
            // `class.has.nested.fn` with `class: myClass`: written as `myClass.has.nested.fn`.
            None => {
                let mut root = e.clone();
                while let Some(o) = root.first_child().filter(|_| root.kind() == INDEX_EXPR) {
                    root = o;
                }
                let T::Name(c) = non_nil(self.expr_type(&root)) else { return None };
                let var = self.class_var(&c)?;
                let rest = path.strip_prefix(&self.text[root.text_range()])?;
                self.path_writes_map().get(&format!("{var}{rest}"))?
            }
        };
        // The last write that always runs before the read (a statement of a
        // block holding the read, in the same function) and the writes
        // between it and the read: what the field holds there (G8).
        let start = e.text_range().start();
        let dominates = |w: &SyntaxNode| {
            let Some(stat) = w.ancestors().find(|a| a.parent().is_some_and(|p| p.kind() == BLOCK)) else { return false };
            let Some(block) = stat.parent() else { return false };
            stat.text_range().end() <= start
                && block.text_range().contains_range(e.text_range())
                && !e.ancestors().take_while(|a| *a != block).any(|a| a.kind() == FUNC_BODY)
        };
        let flow = writes.iter().any(dominates);
        let reaching: Vec<SyntaxNode> = match writes.iter().filter(|w| dominates(w)).max_by_key(|w| w.text_range().start()) {
            Some(last) => {
                let from = last.text_range().start();
                writes
                    .iter()
                    .filter(|w| {
                        let at = w.text_range().start();
                        at >= from && at < start && w.ancestors().find(|a| a.parent().is_some_and(|p| p.kind() == BLOCK)).is_some_and(|s| s.text_range().end() <= start)
                    })
                    .cloned()
                    .collect()
            }
            None => writes.clone(),
        };
        // Nothing known from those: every write of the file, as LuaLS reads a
        // field (`integer|unknown`).
        let t = match self.writes_type(&reaching) {
            Some(t) if !has_unknown(&t) => Some(t),
            _ => self.writes_type(writes),
        };
        // No write of the file reaches the read: what other files write or
        // declare there too (`---@type L1` on the field in one file, `A1`
        // written in this one: `A1|L1`, as LuaLS).
        if !flow
            && let Some(t) = &t
            && let Some(f) = global_field_path(self.text, self.names, e).and_then(|p| self.ext_globals.get(&p))
        {
            return Some(union(vec![t.clone(), f.clone()]));
        }
        t
    }

    /// The union of the values `path_write`'s writes give, `nil` left out.
    fn writes_type(&self, writes: &[SyntaxNode]) -> Option<T> {
        let mut parts = Vec::new();
        for w in writes {
            let stat = w.parent()?.parent()?;
            if let Some(crate::luacats::Own::Class(c)) = crate::luacats::own(&stat_tags(self.text, &stat)) {
                return Some(name(c));
            }
            let v = if w.kind() == FUNC_NAME { name("function") } else { self.assigned_value(w)? };
            if !is(&v, "nil") {
                parts.push(widen(&v));
            }
        }
        (!parts.is_empty()).then(|| union(parts))
    }

    /// The variable a class sits on (`---@class myClass` / `local myClass = {}`).
    fn class_var(&self, c: &str) -> Option<String> {
        self.class_vars
            .get_or_init(|| {
                let mut out = HashMap::default();
                for st in self.root.descendants().filter(|n| matches!(n.kind(), LOCAL_STAT | ASSIGN_STAT)) {
                    let Some(class) = class_tag(self.text, &st) else { continue };
                    let Some(first) = st.children().find(|k| matches!(k.kind(), LOCAL_NAME | VAR_LIST)) else { continue };
                    let Some(n) = (if first.kind() == VAR_LIST { first.first_child() } else { Some(first) }) else { continue };
                    out.entry(class).or_insert_with(|| self.text[n.text_range()].trim().to_string());
                }
                out
            })
            .get(c)
            .cloned()
    }

    /// The class (or one of its parents) declaring `---@operator op`.
    fn class_def(&self, c: &str) -> Option<&crate::api::ClassDef> {
        self.declared_class(c).or_else(|| crate::library::classes().get(c).and_then(|v| v.first()))
    }

    /// A `---@class` of this file, else one of the resource's other files or
    /// the resources it names (`ext_classes`).
    fn declared_class(&self, c: &str) -> Option<&crate::api::ClassDef> {
        self.classes.get(c).or_else(|| self.ext_classes.get(c))
    }

    /// `---@operator` of the operand's class: its result.
    fn operator(&self, t: &T, op: &str, other: Option<&T>) -> Option<T> {
        // `Box<string>`: the class's `T` is `string` in its operators.
        let (c, map) = match self.expand(t) {
            // A generic class named bare (`---@type Box`): its `T` stays open (`<T>`).
            T::Name(c) => {
                let gens = self.class_def(&c).map(|d| d.generics.clone()).unwrap_or_default();
                let map: HashMap<String, T> = gens.into_iter().map(|g| (g.clone(), name(&format!("<{g}>")))).collect();
                (c, map)
            }
            T::Generic(c, args) => {
                let gens = self.class_def(&c).map(|d| d.generics.clone()).unwrap_or_default();
                let map: HashMap<String, T> = gens.into_iter().zip(args).collect();
                (c, map)
            }
            _ => return None,
        };
        let gens: Vec<String> = map.keys().cloned().collect();
        let mut todo = vec![c];
        let mut seen = crate::fx::HashSet::default();
        while let Some(c) = todo.pop() {
            if !seen.insert(c.clone()) || seen.len() > 32 {
                continue;
            }
            let Some(def) = self.class_def(&c) else { continue };
            let ops: Vec<&(String, Option<T>, T)> = def.operators.iter().filter(|(o, _, _)| o == op).collect();
            // The overload whose operand fits, else the first.
            let fits = |p: &Option<T>| match (p, other) {
                (Some(p), Some(o)) => {
                    let parts: Vec<&T> = match p {
                        T::Union(v) => v.iter().collect(),
                        p => vec![p],
                    };
                    // `vec3: number` fits a `number` operand (LuaLS `vm.isSubType`).
                    parts.iter().any(|p| **p == *o || (numeric(p).is_some() && numeric(o).is_some()) || self.cast(o, p, 0) == Some(true))
                }
                _ => true,
            };
            if let Some((_, _, r)) = ops.iter().find(|(_, p, _)| fits(p)).or(ops.first()) {
                return Some(if gens.is_empty() { r.clone() } else { subst(r, &map, &gens, true) });
            }
            todo.extend(def.parents.iter().cloned());
        }
        None
    }

    fn binary_type(&self, e: &SyntaxNode) -> T {
        let mut kids = e.children();
        let (Some(l), Some(r)) = (kids.next(), kids.next()) else { return unknown() };
        let Some(op) = e.children_with_tokens().filter_map(|x| x.into_token()).find(|t| !matches!(t.kind(), WHITESPACE | COMMENT)) else {
            return unknown();
        };
        let op_name = match op.kind() {
            PLUS => Some("add"),
            MINUS => Some("sub"),
            STAR => Some("mul"),
            SLASH => Some("div"),
            PERCENT => Some("mod"),
            CARET => Some("pow"),
            SLASH2 => Some("idiv"),
            AMP => Some("band"),
            PIPE => Some("bor"),
            TILDE => Some("bxor"),
            SHL => Some("shl"),
            SHR => Some("shr"),
            DOT2 => Some("concat"),
            _ => None,
        };
        if let Some(name) = op_name {
            let (lt, rt) = (self.expr_type(&l), self.expr_type(&r));
            if let Some(t) = self.operator(&lt, name, Some(&rt)).or_else(|| self.operator(&rt, name, Some(&lt))) {
                return t;
            }
        }
        match op.kind() {
            EQ2 | NEQ | LT | GT | LTEQ | GTEQ => name("boolean"),
            // `a and b`: `b`, or what of `a` is falsy (`nil`, `false`).
            AND_KW => {
                let lt = self.bool_const(&l).map_or_else(|| self.expr_type(&l), T::Bool);
                if lt == T::Bool(true) {
                    return self.expr_type(&r);
                }
                if is(&lt, "nil") {
                    return lt;
                }
                let rt = self.expr_type(&r);
                if has_unknown(&lt) || mentions_any(&lt) {
                    return rt;
                }
                // `t and t[i]` with `t: T[]?`: LuaLS keeps the optional mark (`number?`).
                if let T::Optional(inner) = &lt
                    && !members_of(inner).iter().any(|m| is(m, "boolean") || matches!(m, T::Bool(false)) || is(m, "nil"))
                    && !matches!(rt, T::Optional(_) | T::Union(_))
                    && !is(&rt, "nil")
                {
                    return T::Optional(Box::new(rt));
                }
                let falsy: Vec<T> = members_of(&lt)
                    .into_iter()
                    .filter_map(|m| match m {
                        T::Name(n) if n == "nil" => Some(name("nil")),
                        T::Name(n) if n == "boolean" => Some(T::Bool(false)),
                        T::Bool(false) => Some(T::Bool(false)),
                        _ => None,
                    })
                    .collect();
                bool_union(std::iter::once(rt).chain(falsy).collect())
            }
            // `a or b`: what of `a` is truthy, and `b` when `a` may be falsy.
            OR_KW => {
                let lt = self.bool_const(&l).map_or_else(|| self.expr_type(&l), T::Bool);
                // `x or false` is `x` when truthy, else `false` (not `true`): a later
                // `y or d` drops it, as in LuaLS.
                let literal_false = r.kind() == LITERAL_EXPR && r.first_token().is_some_and(|t| t.kind() == FALSE_KW);
                let rt = if literal_false { T::Bool(false) } else { self.expr_type(&r) };
                if lt == T::Bool(false) {
                    return rt;
                }
                // `x or y` with `y` an undefined global: only what `x` is when truthy.
                if self.empty_value(&r) && !has_unknown(&lt) {
                    let ms: Vec<T> = members_of(&lt).into_iter().filter(|m| !is(m, "nil") && !matches!(m, T::Bool(false))).collect();
                    if !ms.is_empty() {
                        return bool_union(ms);
                    }
                }
                if matches!(&lt, T::Name(n) if n == "nil" || n == "boolean" && self.text[l.text_range()].trim() == "false") {
                    return rt;
                }
                let ms = members_of(&lt);
                let falsy = |m: &T| is(m, "nil") || matches!(m, T::Bool(false));
                if has_unknown(&lt) || !ms.iter().any(|m| falsy(m) || is(m, "boolean")) {
                    return lt;
                }
                // `list or {}` with `list: T[]?`: the empty table adds no keys or
                // values (LuaLS merges it into the table type).
                let truthy: Vec<T> = ms.iter().filter(|m| !falsy(m)).cloned().collect();
                if r.kind() == TABLE_EXPR && r.children().next().is_none() && !truthy.is_empty() && truthy.iter().all(|m| table_like(&self.expand(m))) {
                    return bool_union(truthy);
                }
                // `n or error('')`: a call that gives no value adds nothing.
                if matches!(r.kind(), CALL_EXPR | METHOD_CALL_EXPR) && self.call_returns(&r).is_empty() {
                    return bool_union(ms.into_iter().filter(|m| !falsy(m)).collect());
                }
                bool_union(ms.into_iter().filter(|m| !falsy(m)).chain(std::iter::once(rt)).collect())
            }
            DOT2 => {
                // A string or a number, or a union of them (`"a"|"b"`).
                let ok = |t: &T| members_of(&self.expand_aliases(t, 0)).iter().all(|m| is(m, "string") || matches!(m, T::Str(..)) || numeric(m).is_some());
                if ok(&self.expr_type(&l)) && ok(&self.expr_type(&r)) { name("string") } else { unknown() }
            }
            PLUS | MINUS | STAR | PERCENT => match (numeric_member(&self.expr_type(&l)), numeric_member(&self.expr_type(&r))) {
                (Some(true), Some(true)) => name("integer"),
                (Some(_), Some(_)) => name("number"),
                _ => unknown(),
            },
            // LuaLS: floor division of two numbers is an integer (`7 // 2.0`
            // too, though Lua gives `3.0`).
            SLASH2 => match (numeric_member(&self.expr_type(&l)), numeric_member(&self.expr_type(&r))) {
                (Some(_), Some(_)) => name("integer"),
                _ => unknown(),
            },
            SLASH | CARET => match (numeric_member(&self.expr_type(&l)), numeric_member(&self.expr_type(&r))) {
                (Some(_), Some(_)) => name("number"),
                _ => unknown(),
            },
            AMP | PIPE | TILDE | SHL | SHR => match (numeric(&self.expr_type(&l)), numeric(&self.expr_type(&r))) {
                (Some(_), Some(_)) => name("integer"),
                _ => unknown(),
            },
            _ => unknown(),
        }
    }

    /// The declared type of the key a state bag's `:set('key', v)` sets.
    fn declared_state_set(&self, call: &SyntaxNode) -> Option<&T> {
        if self.decl_states.is_empty() || call.kind() != METHOD_CALL_EXPR || crate::api::method_name(call)?.text() != "set" {
            return None;
        }
        let bag = crate::api::state_family(self.text, &call.first_child()?)?;
        let key = call.children().find(|c| c.kind() == ARG_LIST)?.first_child().filter(|k| k.kind() == LITERAL_EXPR)?;
        self.decl_states.get(&(bag.to_string(), crate::util::unquote(self.text[key.text_range()].trim())?.to_string()))
    }

    /// The `declare event` a call registers a handler for
    /// (`RegisterNetEvent('x', fn)`, `AddEventHandler`, `RegisterServerEvent`).
    pub(crate) fn declared_event(&self, call: &SyntaxNode) -> Option<&FunType> {
        if self.decl_events.is_empty() || call.kind() != CALL_EXPR {
            return None;
        }
        let callee = call.first_child().filter(|c| c.kind() == NAME_EXPR)?;
        if !matches!(&self.text[callee.text_range()], "RegisterNetEvent" | "AddEventHandler" | "RegisterServerEvent")
            || matches!(self.ref_at(callee.first_token()?.text_range()).map(|r| r.target), Some(Target::Decl(_)))
        {
            return None;
        }
        let name = call.children().find(|c| c.kind() == ARG_LIST)?.first_child()?;
        self.decl_events.get(&crate::consts::fixed_string(&self.root, self.names, self.text, &name)?)
    }

    /// The parameter of a `RegisterNUICallback` handler the page types that
    /// `e` names (0 `data`, 1 `cb`): `fivem/nui-callback-field` and
    /// `fivem/nui-callback-reply` report its uses there, naming the request.
    pub(crate) fn nui_handler_param(&self, e: &SyntaxNode) -> Option<usize> {
        if self.decl_nui.is_empty() || e.kind() != NAME_EXPR {
            return None;
        }
        let Target::Decl(d) = self.ref_at(e.first_token()?.text_range())?.target else { return None };
        let decl = &self.names.decls[d];
        if decl.kind != DeclKind::Param {
            return None;
        }
        let param = crate::util::token_at(&self.root, decl.range.start())?.parent()?;
        let list = param.parent().filter(|l| l.kind() == PARAM_LIST)?;
        let func = list.parent()?.parent().filter(|f| f.kind() == FUNCTION_EXPR)?;
        let args = func.parent().filter(|a| a.kind() == ARG_LIST)?;
        if args.children().position(|c| c == func) != Some(1) {
            return None;
        }
        self.declared_nui_callback(&args.parent()?)?;
        // The rules read a parameter the handler never sets.
        if self.names.refs.iter().any(|r| r.target == Target::Decl(d) && r.access != Access::Read) {
            return None;
        }
        list.children().filter(|p| p.kind() == PARAM).position(|p| p == param)
    }

    /// A table constructor given to a typed `cb(...)` of a NUI handler, or
    /// inside one (`nui_handler_param`).
    fn nui_reply_value(&self, table: &SyntaxNode) -> bool {
        if self.decl_nui.is_empty() {
            return false;
        }
        let mut v = table.clone();
        while let Some(f) = v.parent().filter(|f| matches!(f.kind(), FIELD_NAMED | FIELD_POS | FIELD_INDEXED))
            && let Some(t) = f.parent().filter(|t| t.kind() == TABLE_EXPR)
        {
            v = t;
        }
        v.parent()
            .filter(|a| a.kind() == ARG_LIST && a.children().next().as_ref() == Some(&v))
            .and_then(|a| a.parent())
            .filter(|c| c.kind() == CALL_EXPR)
            .and_then(|c| c.first_child())
            .is_some_and(|callee| self.nui_handler_param(&callee) == Some(1))
    }

    /// The signature the resource's NUI page gives a `RegisterNUICallback`
    /// handler, by the callback's name.
    pub(crate) fn declared_nui_callback(&self, call: &SyntaxNode) -> Option<&FunType> {
        if self.decl_nui.is_empty() || call.kind() != CALL_EXPR {
            return None;
        }
        let callee = call.first_child().filter(|c| c.kind() == NAME_EXPR)?;
        if !matches!(&self.text[callee.text_range()], "RegisterNUICallback" | "RegisterNuiCallback")
            || matches!(self.ref_at(callee.first_token()?.text_range()).map(|r| r.target), Some(Target::Decl(_)))
        {
            return None;
        }
        let name = call.children().find(|c| c.kind() == ARG_LIST)?.first_child()?;
        self.decl_nui.get(&crate::consts::fixed_string(&self.root, self.names, self.text, &name)?)
    }

    /// A `TriggerServerEvent` / `TriggerClientEvent` of a `declare event`
    /// (`TriggerServerEvent('shop:buy', item, 2)`): the declaration, and the
    /// count of arguments before the values (the name, the target).
    pub(crate) fn declared_send(&self, call: &SyntaxNode) -> Option<(&FunType, usize)> {
        if self.decl_events.is_empty() || call.kind() != CALL_EXPR {
            return None;
        }
        let callee = call.first_child().filter(|c| c.kind() == NAME_EXPR)?;
        let skip = match &self.text[callee.text_range()] {
            "TriggerServerEvent" | "TriggerEvent" => 1,
            "TriggerClientEvent" | "TriggerLatentServerEvent" => 2,
            "TriggerLatentClientEvent" => 3,
            _ => return None,
        };
        if matches!(self.ref_at(callee.first_token()?.text_range()).map(|r| r.target), Some(Target::Decl(_))) {
            return None;
        }
        let name = call.children().find(|c| c.kind() == ARG_LIST)?.first_child()?;
        Some((self.decl_events.get(&crate::consts::fixed_string(&self.root, self.names, self.text, &name)?)?, skip))
    }

    /// The parameter type the `i`-th argument of a `declared_send` takes.
    fn declared_event_arg(&self, call: &SyntaxNode, i: usize) -> Option<T> {
        let (f, skip) = self.declared_send(call)?;
        let k = i.checked_sub(skip)?;
        let p = f.params.get(k).or_else(|| f.params.last().filter(|p| p.name == "..."))?;
        let t = p.ty.clone()?;
        Some(if p.optional { T::Optional(Box::new(t)) } else { t })
    }

    /// What `object[key]` / `object.key` holds.
    fn index_type(&self, object: &SyntaxNode, key: &Key) -> T {
        // `Player(src).state.job` with `declare state player.job: T`.
        if !self.decl_states.is_empty()
            && let Some(bag) = crate::api::state_family(self.text, object)
            && let Some(k) = match key {
                Key::Name(n) => Some(n.as_str()),
                Key::Index(T::Str(s, _)) => Some(s.as_str()),
                _ => None,
            }
            && let Some(t) = self.decl_states.get(&(bag.to_string(), k.to_string()))
        {
            return t.clone();
        }
        self.deeper(|| {
            let ot = self.expr_type(object);
            if let Some(t) = self.member_of_type(&ot, key) {
                return t;
            }
            // A table constructor's field.
            if let Some(ctor) = self.constructor(object) {
                // `t[#t]`, `t[i]`: any of its integer-keyed values.
                if let Key::Index(k) = key
                    && !matches!(k, T::Int(_))
                    && numeric(k).is_some()
                {
                    let mut vals: Vec<T> = ctor
                        .children()
                        .filter(|f| {
                            f.kind() == FIELD_POS
                                || (f.kind() == FIELD_INDEXED
                                    && f.first_child().and_then(|k| k.first_token()).is_some_and(|t| t.kind() == NUMBER))
                        })
                        .filter_map(|f| f.children().last())
                        .map(|v| self.expr_type(&v))
                        .collect();
                    // and those the file writes under a number (`t[#t + 1] = v`).
                    vals.extend(self.table_writes(object).iter().filter(|(wk, _)| match wk {
                        Some(Key::Index(w)) => numeric(w).is_some() || has_unknown(w) || mentions_any(w),
                        Some(Key::Name(_)) => false,
                        None => true,
                    }).map(|(_, v)| v.clone()));
                    if !vals.is_empty() {
                        return union(vals);
                    }
                }
                if let Key::Index(k) = key
                    && !matches!(k, T::Int(_))
                    && numeric(k).is_none()
                    && let Some(t) = self.keyed_values(&ctor, &self.table_writes(object), k)
                {
                    return t;
                }
                let mut pos = 0i64;
                for f in ctor.children() {
                    let value = f.children().last();
                    let hit = match (f.kind(), key) {
                        (FIELD_NAMED, Key::Name(k)) => {
                            f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).is_some_and(|t| t.text() == k)
                        }
                        (FIELD_POS, Key::Index(T::Int(i))) => {
                            pos += 1;
                            pos == *i
                        }
                        (FIELD_INDEXED, Key::Name(k)) => {
                            f.first_child().and_then(|k2| crate::util::unquote(&self.text[k2.text_range()]).map(str::to_string)).as_deref() == Some(k)
                        }
                        _ => false,
                    };
                    if hit && let Some(t) = field_doc_type(self.text, &f) {
                        return t;
                    }
                    if hit && let Some(v) = value {
                        return self.expr_type(&v);
                    }
                }
            }
            // `local m = setmetatable(t, { __index = x })`: the fields of `t`,
            // then those of `x` (LuaLS treats any global `setmetatable` so).
            if let Some(call) = self.local_value(object).filter(|c| c.kind() == CALL_EXPR)
                && let Some(callee) = call.first_child().filter(|c| c.kind() == NAME_EXPR && self.builtin(c) == "setmetatable")
                && callee.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Global)
            {
                let args: Vec<SyntaxNode> = call.children().find(|c| c.kind() == ARG_LIST).map(|a| a.children().collect()).unwrap_or_default();
                if let Some(t) = args.first().map(|a| self.index_type(a, key)).filter(|t| !has_unknown(t)) {
                    return t;
                }
                if let Some(meta) = args.get(1).filter(|m| m.kind() == TABLE_EXPR)
                    && let Some(index) = meta
                        .children()
                        .filter(|f| f.kind() == FIELD_NAMED)
                        .find(|f| f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).is_some_and(|t| t.text() == "__index"))
                        .and_then(|f| f.children().last())
                {
                    return self.index_type(&index, key);
                }
            }
            unknown()
        })
    }

    /// A global the file never sets and the library does not know: LuaLS
    /// gives it no type at all, so it adds nothing to a union.
    fn empty_value(&self, e: &SyntaxNode) -> bool {
        e.kind() == NAME_EXPR
            && e.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Global)
            && has_unknown(&self.global_type(&self.text[e.text_range()]))
            && crate::library::library().get(&self.text[e.text_range()]).is_empty()
    }

    /// The type of the value the last write of the global `g` before `e` in
    /// its flow gives it, when that write has no `---@type`, `---@class` or
    /// cast of its own (`G = {}`, `G = require 'x'`): a statement before `e`
    /// in its block or a block around it, inside a `do` / `repeat` / `for`
    /// body, or in the branches of an `if` that go on to `e` (a branch that
    /// returns or raises does not; a branch that leaves it, or no `else`, adds
    /// what came before the `if`). Inside a function the flow goes on where
    /// the function is written (a handler sees `G = {}` above it). A write in
    /// an earlier `while` loop is passed over, and `G = nil` gives back the
    /// declared type, as LuaLS does. The statements are found from the writes,
    /// so a read costs what the writes before it do, not the file's length.
    fn flow_value(&self, e: &SyntaxNode, g: &str) -> Option<T> {
        let writes = self.global_writes.get_or_init(|| {
            let mut m: HashMap<String, Vec<TextRange>> = HashMap::default();
            for r in self.names.refs.iter().filter(|r| r.target == Target::Global && r.access == Access::Write) {
                m.entry(self.text[r.range].to_string()).or_default().push(r.range);
            }
            m
        });
        let writes = writes.get(g)?;
        if writes.first().is_none_or(|w| w.start() >= e.text_range().start()) {
            return None;
        }
        let mut inner = e.clone();
        let mut pending: Vec<T> = Vec::new();
        for n in e.ancestors().skip(1) {
            let flow = match n.kind() {
                BLOCK => self.stats_flow(self.writing_stats(&n, inner.text_range().start(), writes), g, writes),
                // `repeat G = {} until G.x`: the body runs before its condition.
                REPEAT_STAT if inner.kind() != BLOCK => match n.children().find(|c| c.kind() == BLOCK) {
                    Some(b) => self.stats_flow(self.writing_stats(&b, b.text_range().end(), writes), g, writes),
                    None => Flow::None,
                },
                _ => Flow::None,
            };
            match flow {
                Flow::None => {}
                Flow::Typed => return None,
                Flow::Partial(t) => pending.push(t),
                Flow::Value(t) => {
                    pending.push(t);
                    return Some(union(pending));
                }
            }
            inner = n;
        }
        None
    }

    /// The statements of `block` before `end` that hold a write of `g`, the
    /// last first: found from the writes, so a read near many earlier writes
    /// stops at the last one instead of walking them all.
    fn writing_stats<'s>(&'s self, block: &'s SyntaxNode, end: TextSize, writes: &'s [TextRange]) -> impl Iterator<Item = SyntaxNode> + 's {
        let lo = writes.partition_point(|w| w.start() < block.text_range().start());
        let hi = writes.partition_point(|w| w.start() < end);
        let mut last: Option<SyntaxNode> = None;
        writes[lo..hi].iter().rev().filter_map(move |w| {
            let s = crate::util::token_at(&self.root, w.start()).and_then(|t| t.parent_ancestors().find(|a| a.parent().as_ref() == Some(block)))?;
            if last.as_ref() == Some(&s) {
                return None;
            }
            last = Some(s.clone());
            Some(s)
        })
    }

    /// The last write of `g` in `stats`, given the last first (see `flow_value`).
    fn stats_flow(&self, stats: impl Iterator<Item = SyntaxNode>, g: &str, writes: &[TextRange]) -> Flow {
        let mut pending: Vec<T> = Vec::new();
        for stat in stats {
            let stat = &stat;
            let r = stat.text_range();
            // Most statements hold no write of `g`.
            let i = writes.partition_point(|w| w.start() < r.start());
            if writes.get(i).is_none_or(|w| w.start() >= r.end()) {
                continue;
            }
            let flow = match stat.kind() {
                ASSIGN_STAT | GLOBAL_STAT => self.write_flow(stat, &writes[i..]),
                FUNCTION_STAT => match stat.children().find(|c| c.kind() != FUNC_BODY) {
                    Some(n) if n.text() == g => Flow::Typed,
                    _ => Flow::None,
                },
                // A `for` body counts as run (LuaLS); a `while` one does not.
                DO_STAT | REPEAT_STAT | NUMERIC_FOR_STAT | GENERIC_FOR_STAT => match stat.children().find(|c| c.kind() == BLOCK) {
                    Some(b) => self.stats_flow(self.writing_stats(&b, b.text_range().end(), writes), g, writes),
                    None => Flow::None,
                },
                IF_STAT => self.if_flow(stat, g, writes),
                _ => Flow::None,
            };
            match flow {
                Flow::None => {}
                Flow::Typed => return Flow::Typed,
                Flow::Partial(t) => pending.push(t),
                Flow::Value(t) => {
                    pending.push(t);
                    return Flow::Value(union(pending));
                }
            }
        }
        if pending.is_empty() { Flow::None } else { Flow::Partial(union(pending)) }
    }

    /// The values the branches of an `if` that go on give `g`: all of it when
    /// each of them sets it, else a part (what came before adds to it).
    fn if_flow(&self, stat: &SyntaxNode, g: &str, writes: &[TextRange]) -> Flow {
        // No `else`: an empty branch that goes on.
        let mut partial = !stat.children().any(|c| c.kind() == ELSE_CLAUSE);
        let blocks = std::iter::once(stat.clone())
            .chain(stat.children().filter(|c| matches!(c.kind(), ELSEIF_CLAUSE | ELSE_CLAUSE)))
            .filter_map(|c| c.children().find(|b| b.kind() == BLOCK));
        let mut values = Vec::new();
        for b in blocks {
            if crate::lint::block_exits(&b) {
                continue;
            }
            match self.stats_flow(self.writing_stats(&b, b.text_range().end(), writes), g, writes) {
                Flow::None => partial = true,
                Flow::Typed => return Flow::Typed,
                Flow::Partial(t) => {
                    partial = true;
                    values.push(t);
                }
                Flow::Value(t) => values.push(t),
            }
        }
        match (values.is_empty(), partial) {
            (true, _) => Flow::None,
            (false, true) => Flow::Partial(union(values)),
            (false, false) => Flow::Value(union(values)),
        }
    }

    /// The value an assignment gives `g`, the first of its targets named `g`.
    fn write_flow(&self, stat: &SyntaxNode, writes: &[TextRange]) -> Flow {
        let Some(target) = writes
            .iter()
            .take_while(|w| w.start() < stat.text_range().end())
            .filter_map(|w| crate::util::token_at(&self.root, w.start()).and_then(|t| t.parent()))
            .find(|t| t.parent().and_then(|l| l.parent()).as_ref() == Some(stat) || t.parent().as_ref() == Some(stat))
        else {
            return Flow::None;
        };
        let i = target.parent().map_or(0, |l| l.children().position(|c| c == target).unwrap_or(0));
        if i == 0 && stat_tags(self.text, stat).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. })) {
            return Flow::Typed;
        }
        let values: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
        if values.get(i).is_some_and(|v| v.kind() == CAST_EXPR || cast_after(v).is_some()) {
            return Flow::Typed;
        }
        // `G = nil`: the declared type again.
        let t = self.value_at(&values, i);
        if is(&t, "nil") { Flow::Typed } else { Flow::Value(t) }
    }

    /// A global read inside `if X then` / `if type(X) == 'number' then`
    /// (`~=` too): its type narrowed by the conditions around it, when the
    /// block does not set it before the read.
    fn global_read(&self, e: &SyntaxNode, g: &str) -> T {
        let mut t = self.global_type(g);
        // Set earlier in the flow to a value with no type of its own (`G =
        // {}`): that value's type too (LuaLS: a `table` takes any field).
        if let Some(v) = self.flow_value(e, g) {
            t = union(vec![t, v]);
        }
        // The runtime sets `source` to a net event's sender (a number) while a
        // handler runs; the library leaves it unknown.
        if g == "source" && has_unknown(&t) && self.in_event_handler(e) {
            t = name("integer");
        }
        // The last `---@cast X ...` above the read, in its block or around it,
        // with no write to it after.
        let cast_names = self.cast_names.get_or_init(|| {
            self.text
                .match_indices("@cast")
                .filter_map(|(i, m)| {
                    let after = &self.text[i + m.len()..];
                    let rest = after.trim_start_matches([' ', '\t']);
                    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || !c.is_ascii())).unwrap_or(rest.len());
                    (rest.len() < after.len() && end > 0).then(|| rest[..end].to_string())
                })
                .collect()
        });
        if cast_names.contains(g) {
            'up: for n in e.ancestors() {
                let Some(b) = n.parent().filter(|b| b.kind() == BLOCK) else { continue };
                let _ = b;
                let mut cur = Some(n.clone());
                while let Some(st) = cur {
                    if let Some(ops) = stat_tags(self.text, &st).into_iter().chain(self.detached_tags(&st)).find_map(|t| match t {
                        Tag::Cast { name: c, ops } if c == g => Some(ops),
                        _ => None,
                    }) {
                        for (op, c) in ops {
                            t = match op {
                                '+' => union(vec![t, c]),
                                '-' => union(members_of(&t).into_iter().filter(|m| *m != c).collect()),
                                '?' => T::Optional(Box::new(t)),
                                _ => c,
                            };
                        }
                        break 'up;
                    }
                    if st != n && st.kind() == ASSIGN_STAT && st.children().find(|c| c.kind() == VAR_LIST).is_some_and(|l| l.children().any(|v| v.kind() == NAME_EXPR && &self.text[v.text_range()] == g)) {
                        break 'up;
                    }
                    cur = st.prev_sibling();
                }
            }
        }
        let is_g = |n: &SyntaxNode| {
            n.kind() == NAME_EXPR && &self.text[n.text_range()] == g && n.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Global)
        };
        let changes = self.global_changes(g, None);
        let t = self.global_branches(e, t, &is_g, &|r| changed_in(&changes, r));
        self.global_guarded(e, g, t, &is_g, false)
    }

    /// `t`, the type of a global (or a global's field) read at `e`, in the
    /// `if` branches and right sides of `and` around it whose condition
    /// reads it (`is_g`): what the condition holding leaves. Not past a write
    /// between the condition and the read, nor out of a loop that writes it
    /// (`written`, over a range), nor out of the function the read is in (it
    /// may run later).
    fn global_branches(&self, e: &SyntaxNode, mut t: T, is_g: &dyn Fn(&SyntaxNode) -> bool, written: &dyn Fn(TextRange) -> bool) -> T {
        for n in e.ancestors() {
            if n.kind() == FUNC_BODY {
                break;
            }
            if matches!(n.kind(), WHILE_STAT | REPEAT_STAT | NUMERIC_FOR_STAT | GENERIC_FOR_STAT) && written(n.text_range()) {
                break;
            }
            let Some(p) = n.parent() else { break };
            let (test, from) = if p.kind() == BINARY_EXPR && p.children().nth(1).as_ref() == Some(&n) && bin_op(&p) == Some(AND_KW) {
                (p.first_child(), p.text_range().start())
            } else if n.kind() == BLOCK && matches!(p.kind(), IF_STAT | ELSEIF_CLAUSE) {
                (p.first_child(), n.text_range().start())
            } else {
                continue;
            };
            let Some(cond) = test else { continue };
            // Only a condition that names it costs the scan for writes.
            if !cond.descendants().any(|n| is_g(&n)) {
                continue;
            }
            if written(TextRange::new(from, e.text_range().start())) {
                break;
            }
            let mut tests = Vec::new();
            conjuncts(&cond, &mut tests);
            for test in &tests {
                t = self.global_test(t, test, is_g, true);
            }
        }
        t
    }

    /// `t`, the type of `G.field` read at `e` (`G` the global `object`),
    /// narrowed by the conditions around it and the guards and writes before
    /// it as a global is. A field the runtime sets (`runtime`, a system's)
    /// may change wherever the script yields.
    fn global_field_guarded(&self, e: &SyntaxNode, object: &SyntaxNode, field: &str, t: T, runtime: bool) -> T {
        let g = &self.text[object.text_range()];
        let is_f = |n: &SyntaxNode| {
            n.kind() == INDEX_EXPR
                && crate::lint::field_name(n).is_some_and(|f| f.text() == field)
                && n.first_child().is_some_and(|o| {
                    o.kind() == NAME_EXPR && &self.text[o.text_range()] == g && o.first_token().and_then(|tk| self.ref_at(tk.text_range())).is_some_and(|r| r.target == Target::Global)
                })
        };
        let key = format!("{g}.{field}");
        let changes = self.global_changes(&key, runtime.then_some(e));
        let t = self.global_branches(e, t, &is_f, &|r| changed_in(&changes, r));
        self.global_guarded(e, &key, t, &is_f, runtime)
    }

    /// Per global, in order: where the file writes it (`G = v`, `G ..= v`)
    /// and where an `if` condition reads it, the statements that may narrow
    /// a later read (`global_guarded`); per field of a global (`G.f`) the
    /// same for the field (`G.f = v`, `if not G.f`); under `YIELDS` the
    /// calls that let the runtime run (`Wait`, `Citizen.Wait`,
    /// `Citizen.Await`).
    fn global_marks(&self) -> &HashMap<String, GlobalMarks> {
        self.global_marks.get_or_init(|| {
            let mut m: HashMap<String, GlobalMarks> = HashMap::default();
            for r in self.names.refs.iter().filter(|r| r.target == Target::Global) {
                let at = r.range.start();
                let name = &self.text[r.range];
                // `G.f`: the field the reference is the object of.
                let field = |tk: &Option<SyntaxToken>| {
                    let n = tk.as_ref()?.parent()?;
                    let p = n.parent().filter(|p| p.kind() == INDEX_EXPR && p.first_child().as_ref() == Some(&n))?;
                    crate::lint::field_name(&p).map(|f| format!("{name}.{}", f.text()))
                };
                match r.access {
                    Access::Write | Access::ReadWrite => m.entry(name.to_string()).or_default().0.push(at),
                    Access::FieldSet => {
                        if let Some(k) = field(&crate::util::token_at(&self.root, at)) {
                            m.entry(k).or_default().0.push(at);
                        }
                    }
                    Access::Read => {
                        let tk = crate::util::token_at(&self.root, at);
                        if name == "Wait" || (name == "Citizen" && matches!(field(&tk).as_deref(), Some("Citizen.Wait" | "Citizen.Await"))) {
                            m.entry(YIELDS.to_string()).or_default().0.push(at);
                        }
                        if tk.as_ref().is_some_and(|tk| tk.parent_ancestors().any(|a| a.kind() == IF_STAT && a.first_child().is_some_and(|c| c.text_range().contains(at)))) {
                            m.entry(name.to_string()).or_default().1.push(at);
                            if let Some(k) = field(&tk) {
                                m.entry(k).or_default().1.push(at);
                            }
                        }
                    }
                }
            }
            m
        })
    }

    /// Where `g` may change, in order: its writes, the writes of the global
    /// a field `g` is on, and for a field the runtime sets read at `runtime`
    /// the yields in the read's own function (a function made there runs
    /// later, in its own thread).
    fn global_changes(&self, g: &str, runtime: Option<&SyntaxNode>) -> std::borrow::Cow<'_, [TextSize]> {
        use std::borrow::Cow;
        let marks = self.global_marks();
        let mut parts: Vec<Cow<[TextSize]>> = [Some(g), g.split_once('.').map(|(h, _)| h)].into_iter().flatten().filter_map(|k| marks.get(k)).map(|o| Cow::Borrowed(o.0.as_slice())).collect();
        if let Some(e) = runtime {
            let yields = self.yields.get_or_init(|| {
                let mut m: HashMap<Option<TextSize>, Vec<TextSize>> = HashMap::default();
                for p in marks.get(YIELDS).map_or(&[][..], |o| &o.0) {
                    let home = crate::util::token_at(&self.root, *p).and_then(|tk| tk.parent()).and_then(|n| home_of(&n));
                    m.entry(home).or_default().push(*p);
                }
                m
            });
            if let Some(own) = yields.get(&home_of(e)) {
                parts.push(Cow::Borrowed(own));
            }
        }
        match parts.len() {
            0 => Cow::Borrowed(&[]),
            1 => parts.pop().unwrap_or(Cow::Borrowed(&[])),
            _ => {
                let mut w: Vec<TextSize> = parts.iter().flat_map(|p| p.iter().copied()).collect();
                w.sort_unstable();
                Cow::Owned(w)
            }
        }
    }

    /// `t`, the type of the global `g` read at `e`, narrowed by the statements
    /// before the read in its function, as TypeScript narrows a module
    /// variable (a call between does not undo it): an `if` whose branch leaves
    /// (`if not G then return end`) where its condition fails, or the last
    /// write of a value the declared type holds (`G = 1`). Not across a
    /// function made after them, nor in a loop that writes the global. `g`
    /// may be a field of a global (`cache.vehicle`), with `is_g` its reads;
    /// one the runtime sets (`runtime`) also changes where the script yields.
    fn global_guarded(&self, e: &SyntaxNode, g: &str, mut t: T, is_g: &dyn Fn(&SyntaxNode) -> bool, runtime: bool) -> T {
        let writes = self.global_changes(g, runtime.then_some(e));
        let tests: &[TextSize] = self.global_marks().get(g).map_or(&[], |o| &o.1);
        if writes.is_empty() && tests.is_empty() {
            return t;
        }
        let writes_in = |n: &SyntaxNode| changed_in(&writes, n.text_range());
        for n in e.ancestors() {
            match n.kind() {
                FUNC_BODY => break,
                WHILE_STAT | REPEAT_STAT | NUMERIC_FOR_STAT | GENERIC_FOR_STAT if writes_in(&n) => break,
                _ => {}
            }
            let Some(block) = n.parent().filter(|b| b.kind() == BLOCK) else { continue };
            // The statements before `n` that write `g` or test it, the last
            // first: found from the marks, not by walking every statement.
            let (from, to) = (block.text_range().start(), n.text_range().start());
            let span = |v: &[TextSize]| v[v.partition_point(|p| *p < from)..v.partition_point(|p| *p < to)].to_vec();
            let mut at = span(&writes);
            at.extend(span(tests));
            at.sort_unstable_by(|a, b| b.cmp(a));
            let mut last: Option<SyntaxNode> = None;
            for p in at {
                let Some(st) = crate::util::token_at(&self.root, p).and_then(|tk| tk.parent_ancestors().find(|a| a.parent().as_ref() == Some(&block))) else { continue };
                if last.as_ref() == Some(&st) {
                    continue;
                }
                last = Some(st.clone());
                if st.kind() == IF_STAT
                    && !st.children().any(|c| c.kind() == ELSEIF_CLAUSE)
                    && let Some(exit) = st.children().find(|c| c.kind() == BLOCK).filter(crate::lint::block_exits)
                    && let Some(cond) = st.first_child()
                {
                    // What the branch that leaves does (a write, a `Wait`) never
                    // reaches the read.
                    let (r, x) = (st.text_range(), exit.text_range());
                    if writes[writes.partition_point(|w| *w < r.start())..writes.partition_point(|w| *w < r.end())].iter().any(|w| !x.contains(*w)) {
                        return t;
                    }
                    t = self.global_test(t, &cond, is_g, false);
                    continue;
                }
                if writes_in(&st) {
                    return if st.kind() == ASSIGN_STAT { self.global_written(&st, g, t) } else { t };
                }
            }
        }
        t
    }

    /// `t`, the declared type of `g`, after `stat` writes it: the members a
    /// value of a known type may be (`G = 1` in `integer?` leaves `integer`);
    /// `t` for `nil`, a value of no known type, or a write with a doc of its own.
    fn global_written(&self, stat: &SyntaxNode, g: &str, t: T) -> T {
        if !stat_tags(self.text, stat).is_empty() {
            return t;
        }
        let vars: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == VAR_LIST).map(|l| l.children().collect()).unwrap_or_default();
        let Some(i) = vars.iter().rposition(|v| v.kind() == NAME_EXPR && &self.text[v.text_range()] == g) else { return t };
        let values: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
        let Some(v) = values.get(i).filter(|v| i + 1 < values.len() || !matches!(v.kind(), CALL_EXPR | METHOD_CALL_EXPR | VARARG_EXPR)) else { return t };
        let vt = self.expr_type(v);
        if has_unknown(&vt) || mentions_any(&vt) || is(&vt, "nil") {
            return t;
        }
        let vals = members_of(&vt);
        let kept: Vec<T> = self.open_aliases(members_of(&t)).into_iter().filter(|m| vals.iter().any(|v| self.cast(v, m, 0) != Some(false))).collect();
        if kept.is_empty() { t } else { union(kept) }
    }

    /// `t`, the type of a global, where `test` holds (`holds`) or fails: `X`
    /// and `X ~= nil` leave out `nil` (and `false` for `X`), `type(X) ==
    /// 'number'` keeps the members of that type (`~=` the others); `not`,
    /// `and` and `or` join them.
    fn global_test(&self, t: T, test: &SyntaxNode, is_g: &dyn Fn(&SyntaxNode) -> bool, holds: bool) -> T {
        if is_g(test) {
            return if holds { truthy(t) } else { t };
        }
        match test.kind() {
            PAREN_EXPR => return test.first_child().map_or(t.clone(), |inner| self.global_test(t, &inner, is_g, holds)),
            UNARY_EXPR if test.first_token().is_some_and(|k| k.kind() == NOT_KW) => {
                return test.first_child().map_or(t.clone(), |inner| self.global_test(t, &inner, is_g, !holds));
            }
            // Every side holds (`and`) or fails (`or`).
            BINARY_EXPR if bin_op(test) == Some(if holds { AND_KW } else { OR_KW }) => {
                let mut sides = Vec::new();
                let mut stack = vec![test.clone()];
                while let Some(c) = stack.pop() {
                    match c.kind() {
                        BINARY_EXPR if bin_op(&c) == bin_op(test) => stack.extend(c.children()),
                        _ => sides.push(c),
                    }
                }
                return sides.iter().fold(t, |t, side| self.global_test(t, side, is_g, holds));
            }
            BINARY_EXPR => {}
            _ => return t,
        }
        let op = bin_op(test);
        let (Some(l), Some(r)) = (test.first_child(), test.children().nth(1)) else { return t };
        // `X ~= nil` holds, or `X == nil` fails.
        if matches!(op, Some(EQ2 | NEQ))
            && (op == Some(NEQ)) == holds
            && ((is_g(&l) && self.text[r.text_range()].trim() == "nil") || (is_g(&r) && self.text[l.text_range()].trim() == "nil"))
        {
            return non_nil(t);
        }
        let (call, lit) = if l.kind() == CALL_EXPR { (l, r) } else { (r, l) };
        if !matches!(op, Some(EQ2 | NEQ)) || call.kind() != CALL_EXPR || call.first_child().is_none_or(|c| self.builtin(&c) != "type") {
            return t;
        }
        if call.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.first_child()).is_none_or(|a| !is_g(&a)) {
            return t;
        }
        let Some(want) = crate::util::unquote(&self.text[lit.text_range()]).map(str::to_string) else { return t };
        let fits = |m: &T| {
            is(m, &want)
                || (want == "number" && numeric(m).is_some())
                || (want == "boolean" && matches!(m, T::Bool(_)))
                || (want == "string" && matches!(m, T::Str(..)))
                || (want == "table" && matches!(m, T::Table(_) | T::Array(_) | T::Tuple(_)))
                || (want == "function" && matches!(m, T::Fun(_)))
        };
        let kept: Vec<T> = members_of(&t).into_iter().filter(|m| fits(m) == ((op == Some(EQ2)) == holds)).collect();
        if kept.is_empty() { t } else { union(kept) }
    }

    /// `self` in a doc comment (`---@field x self`, `---@return self`): the
    /// class the comment declares, else the object of the `function obj:m()`
    /// it documents.
    fn doc_self_type(&self, tok: &SyntaxToken, offset: TextSize) -> Option<T> {
        let at = usize::from(offset);
        let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
        let b = self.text.as_bytes();
        let start = (0..at).rev().take_while(|i| word(b[*i])).last().unwrap_or(at);
        let end = (at..b.len()).take_while(|i| word(b[*i])).last().map_or(at, |i| i + 1);
        if &self.text[start..end] != "self" {
            return None;
        }
        // The doc lines above, up to the first that is not one.
        let line_start = self.text[..start].rfind('\n').map_or(0, |i| i + 1);
        for line in self.text[..line_start].lines().rev().take_while(|l| l.trim_start().starts_with("---")) {
            if let Some(rest) = line.trim_start().trim_start_matches('-').trim_start().strip_prefix("@class") {
                let n: String = rest.trim_start().chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '.').collect();
                if !n.is_empty() {
                    return Some(name(&n));
                }
            }
        }
        // The comment leads the statement it documents.
        let stat = tok.parent_ancestors().find(|n| n.kind() == FUNCTION_STAT)?;
        let colon = stat.children().find(|c| c.kind() == FUNC_NAME)?.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == COLON)?;
        Some(self.self_type(&colon))
    }

    /// The builtin a callee stands for: its own text, or what
    /// `runtime.special` maps it to (`xx.assert` -> `assert`).
    /// Whether `e` is read in the body of a function given to
    /// `RegisterNetEvent` / `AddEventHandler` / `RegisterServerEvent` (not in
    /// a function nested in it).
    fn in_event_handler(&self, e: &SyntaxNode) -> bool {
        let Some(func) = e.ancestors().find(|a| a.kind() == FUNCTION_EXPR) else { return false };
        let Some(call) = func.parent().filter(|p| p.kind() == ARG_LIST).and_then(|a| a.parent()).filter(|c| c.kind() == CALL_EXPR) else { return false };
        let Some(callee) = call.first_child().filter(|c| c.kind() == NAME_EXPR) else { return false };
        matches!(&self.text[callee.text_range()], "RegisterNetEvent" | "AddEventHandler" | "RegisterServerEvent")
            && callee.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Global)
    }

    fn builtin(&self, callee: &SyntaxNode) -> std::borrow::Cow<'a, str> {
        let raw = &self.text[callee.text_range()];
        let special = self.special.borrow();
        if special.is_empty() {
            return std::borrow::Cow::Borrowed(raw);
        }
        let text: String = raw.split_whitespace().collect();
        std::borrow::Cow::Owned(special.iter().find(|(k, _)| *k == text).map_or(text, |(_, v)| v.clone()))
    }

    /// The value a local is declared with (`local m = <value>`).
    /// `local ok = x ~= nil` read as a condition (`if not ok then return end`):
    /// the test it holds, when it is about local `d`, `ok` is never written
    /// again and `d` is not written between the two.
    /// `local v, err = f()` and a test of `err` (or `ok` of `local ok, v`):
    /// what `f`'s own `return` statements say of `v` when the test holds as
    /// `truth`: nil in every return that fits, or set in every one.
    fn sibling_effect(&self, cond: &SyntaxNode, d: usize, truth: bool) -> Option<Effect> {
        self.sibling_pick(cond, d, false, |(sib, _, _)| sib.is_none_or(|t| t == truth))
    }

    /// As `sibling_effect` for `err ~= nil` (`set`) / `err == nil`: a return
    /// giving `false` there leaves the pairing unknown.
    fn sibling_effect_nil(&self, cond: &SyntaxNode, d: usize, set: bool) -> Option<Effect> {
        self.sibling_pick(cond, d, true, |(sib, _, _)| sib.is_none_or(|t| t == set))
    }

    fn sibling_pick(&self, cond: &SyntaxNode, d: usize, nil_test: bool, fits: impl Fn(&Pair) -> bool) -> Option<Effect> {
        let Target::Decl(s) = self.ref_at(cond.first_token()?.text_range())?.target else { return None };
        if s == d {
            return None;
        }
        let stat = self.decl_stat(d)?;
        if stat.kind() != LOCAL_STAT || self.decl_stat(s).as_ref() != Some(&stat) {
            return None;
        }
        let names: Vec<TextRange> = stat.children().filter(|c| c.kind() == LOCAL_NAME).map(|c| c.text_range()).collect();
        let pos = |x: usize| names.iter().position(|r| r.contains_range(self.names.decls[x].range));
        let (i, j) = (pos(d)?, pos(s)?);
        let values: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST)?.children().collect();
        let [call] = values.as_slice() else { return None };
        // Neither name written between the declaration and the test.
        let (from, to) = (stat.text_range().end(), cond.text_range().start());
        let written = self.names.refs.iter().any(|r| {
            r.range.start() >= from
                && r.range.end() <= to
                && matches!(r.target, Target::Decl(x) if x == d || x == s)
                && matches!(r.access, crate::names::Access::Write | crate::names::Access::ReadWrite)
        });
        if written {
            return None;
        }
        // `local ok, res = pcall(f)` (`cfx.strict`): `ok` true leaves what `f`
        // returns, false the error, which may be any value `error()` was given.
        if (i, j) == (1, 0)
            && !nil_test
            && let Some(rs) = self.pcall_rets(call)
        {
            let r = rs.first().cloned().unwrap_or_else(|| name("nil"));
            let stringy = members_of(&r).iter().any(|m| is(m, "string") || matches!(m, T::Str(..)) || has_unknown(m) || mentions_any(m));
            return match (fits(&(Some(true), None, false)), fits(&(Some(false), None, false))) {
                (true, false) if !stringy && self.ts_strict.get() => Some(Effect::Exclude(name("string"))),
                (false, true) => Some(Effect::Also(vec![unknown()])),
                _ => None,
            };
        }
        // `local from, to = s:find(p)`: every value is set when it matched,
        // nil when not (and every later write is such a call too).
        let together = self.matched_together(call);
        let rows = if together
            && self.names.refs.iter().filter(|r| r.range.start() >= from && matches!(r.target, Target::Decl(x) if x == d || x == s) && r.access != crate::names::Access::Read).all(|r| {
                self.root
                    .covering_element(r.range)
                    .ancestors()
                    .find(|a| a.kind() == ASSIGN_STAT)
                    .and_then(|a| a.children().filter(|c| c.kind() == EXPR_LIST).last())
                    .is_some_and(|l| matches!(l.children().collect::<Vec<_>>().as_slice(), [c] if self.matched_together(c)))
            }) {
            vec![(Some(true), Some(true), false), (Some(false), Some(false), false)]
        } else {
            self.call_pairs(call, i, j)?
        };
        // `err ~= nil` holds for a `false` too: no pairing then.
        if nil_test && rows.iter().any(|r| r.2) {
            return None;
        }
        let picked: Vec<Option<bool>> = rows.iter().filter(|r| fits(r)).map(|r| r.1).collect();
        if picked.is_empty() {
            return None;
        }
        if picked.iter().all(|v| *v == Some(false)) {
            return Some(Effect::Nil);
        }
        let set = picked.iter().all(|v| *v == Some(true)).then_some(Effect::NonNil);
        // `return nil, 'ERR'` / `return owned, info`: what the fitting returns give.
        let within = if together { None } else { self.call_body(call).and_then(|b| self.fitting_returns(&b, i, &rows, &fits)) };
        match (set, within) {
            (Some(s), Some(w)) => Some(Effect::Then(vec![s, Effect::Within(w)])),
            (s, w) => s.or(w.map(Effect::Within)),
        }
    }

    /// The kind of value a member is, as `type()` tells it apart (a class is
    /// a table, an integer a number); None when not known.
    fn value_kind(&self, m: &T) -> Option<&'static str> {
        let k = match m {
            T::Name(c) if self.table_class(c) => "table",
            m => type_kind(m)?,
        };
        Some(match k {
            "integer" | "number" => "number",
            "string" => "string",
            "boolean" => "boolean",
            "table" => "table",
            "function" => "function",
            "nil" => "nil",
            "thread" => "thread",
            _ => "userdata",
        })
    }

    /// A `---@class` whose values are tables: not one over a basic type
    /// (`---@class Handle : integer`), the runtime's vectors and matrices
    /// (`type()` gives `vector3`, `matrix`) or `io.open`'s userdata `file*`,
    /// nor one that extends them.
    fn table_class(&self, c: &str) -> bool {
        let mut todo = vec![c.to_string()];
        let mut seen: Vec<String> = Vec::new();
        while let Some(c) = todo.pop() {
            if c == "table" || seen.contains(&c) {
                continue;
            }
            if BASIC.contains(&c.as_str()) || matches!(c.as_str(), "any" | "unknown" | "vector2" | "vector3" | "vector4" | "quat" | "matrix" | "file*") {
                return false;
            }
            // A parent this workspace does not declare says nothing.
            let Some(def) = self.class_def(&c) else {
                if seen.is_empty() {
                    return false;
                }
                continue;
            };
            todo.extend(def.parents.iter().cloned());
            seen.push(c);
        }
        true
    }

    /// The function a call runs, when its body is in the workspace.
    fn call_body(&self, call: &SyntaxNode) -> Option<SyntaxNode> {
        match call.kind() {
            CALL_EXPR => call.first_child().and_then(|c| self.function_body(&c)),
            METHOD_CALL_EXPR => call.first_child().and_then(|c| self.method_body(&c, crate::api::method_name(call)?.text())),
            _ => None,
        }
    }

    /// What the returns of `body` that `fits` (by their `rows`, as
    /// [`Self::return_pairs`] gives them) put at position `i`; None when one
    /// of them is not known.
    fn fitting_returns(&self, body: &SyntaxNode, i: usize, rows: &[Pair], fits: &impl Fn(&Pair) -> bool) -> Option<T> {
        let returns: Vec<SyntaxNode> = body.descendants().filter(|n| n.kind() == RETURN_STAT && n.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() == Some(body)).collect();
        let mut vals = Vec::new();
        // The rows past the returns: the end, which gives nil.
        for (k, row) in rows.iter().enumerate() {
            if !fits(row) {
                continue;
            }
            let v = match returns.get(k) {
                Some(r) => match r.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.children().nth(i)) {
                    Some(v) => self.expr_type(&v),
                    None => name("nil"),
                },
                None => name("nil"),
            };
            if has_unknown(&v) || mentions_any(&v) {
                return None;
            }
            vals.push(v);
        }
        (!vals.is_empty()).then(|| union(vals))
    }

    /// `string.find(s, p)`, `s:match(p)`: its values are all set (it
    /// matched) or all nil.
    fn matched_together(&self, call: &SyntaxNode) -> bool {
        match call.kind() {
            CALL_EXPR => call.first_child().filter(|c| c.kind() == INDEX_EXPR).is_some_and(|c| {
                let path: String = self.text[c.text_range()].split_whitespace().collect();
                matches!(path.as_str(), "string.find" | "string.match") && c.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Global)
            }),
            METHOD_CALL_EXPR => {
                crate::api::method_name(call).is_some_and(|m| matches!(m.text(), "find" | "match"))
                    && call.first_child().is_some_and(|o| {
                        let ms = members_of(&non_nil(self.expr_type(&o)));
                        !ms.is_empty() && ms.iter().all(|m| is(m, "string") || matches!(m, T::Str(..)))
                    })
            }
            _ => false,
        }
    }

    /// For each `return` of `body` (and the end, when it can be reached):
    /// whether position `j` is truthy and position `i` set.
    fn return_pairs(&self, body: &SyntaxNode, i: usize, j: usize) -> Option<Vec<Pair>> {
        let mut rows = Vec::new();
        for r in body.descendants().filter(|n| n.kind() == RETURN_STAT) {
            if r.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() != Some(body) {
                continue;
            }
            let values: Vec<SyntaxNode> = r.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
            // `return g()` / `return ...` as the last value: the count is open.
            if values.last().is_some_and(crate::util::multi_value) && values.len() <= i.max(j) {
                return None;
            }
            let at = |k: usize| values.get(k);
            let literal_false = at(j).is_some_and(|v| v.kind() == LITERAL_EXPR && v.first_token().is_some_and(|t| t.kind() == FALSE_KW));
            rows.push((at(j).map_or(Some(false), |v| self.truthy_value(v)), at(i).map_or(Some(false), |v| self.truthy_value(v).filter(|t| *t).or_else(|| self.set_value(v))), literal_false));
        }
        // No `return` at all: a stub its doc speaks for, not known.
        if rows.is_empty() {
            return None;
        }
        // The end, when it may be reached, returns nothing: no value set. A
        // row for an end never reached only makes the answer more careful.
        if !body.children().find(|c| c.kind() == BLOCK).is_some_and(|b| self.block_ends(&b)) {
            rows.push((Some(false), Some(false), false));
        }
        Some(rows)
    }

    /// Whether a block surely leaves before its end: a `return`, `error()`,
    /// or an `if` with an `else` whose branches all do.
    fn block_ends(&self, block: &SyntaxNode) -> bool {
        let Some(last) = block.children().last() else { return false };
        match last.kind() {
            RETURN_STAT => true,
            CALL_STAT => last.first_child().and_then(|c| c.first_child()).is_some_and(|c| matches!(self.builtin(&c).as_ref(), "error" | "os.exit")),
            DO_STAT => last.children().find(|c| c.kind() == BLOCK).is_some_and(|b| self.block_ends(&b)),
            IF_STAT => {
                let blocks: Vec<SyntaxNode> = last
                    .children()
                    .flat_map(|c| match c.kind() {
                        BLOCK => vec![c],
                        ELSEIF_CLAUSE | ELSE_CLAUSE => c.children().filter(|b| b.kind() == BLOCK).collect(),
                        _ => Vec::new(),
                    })
                    .collect();
                last.children().any(|c| c.kind() == ELSE_CLAUSE) && blocks.iter().all(|b| self.block_ends(b))
            }
            _ => false,
        }
    }

    /// Whether a returned value is truthy: None when not known; falsy only
    /// as a literal.
    fn truthy_value(&self, v: &SyntaxNode) -> Option<bool> {
        match v.kind() {
            PAREN_EXPR => self.truthy_value(&v.first_child()?),
            LITERAL_EXPR => match v.first_token()?.kind() {
                NIL_KW | FALSE_KW => Some(false),
                _ => Some(true),
            },
            TABLE_EXPR | FUNCTION_EXPR => Some(true),
            _ if matches!(self.guarded(v), Some(Effect::Truthy)) => Some(true),
            _ => {
                let t = self.expr_type(v);
                let parts = members_of(&t);
                // Nil only from a literal: an inferred nil may be a guess (the
                // second value of a call not known).
                if has_unknown(&t) || mentions_any(&t) || parts.is_empty() {
                    None
                } else if parts.iter().all(|m| !is(m, "nil") && !is(m, "boolean") && !matches!(m, T::Bool(false))) {
                    Some(true)
                } else {
                    None
                }
            }
        }
    }

    /// Whether a returned value is set (not nil): None when not known; nil
    /// only as a literal.
    fn set_value(&self, v: &SyntaxNode) -> Option<bool> {
        if v.kind() == LITERAL_EXPR {
            return Some(v.first_token()?.kind() != NIL_KW);
        }
        if matches!(self.guarded(v), Some(Effect::Truthy | Effect::NonNil)) {
            return Some(true);
        }
        let t = self.expr_type(v);
        if has_unknown(&t) || mentions_any(&t) || members_of(&t).iter().all(|m| is(m, "nil")) {
            None
        } else if !maybe_nil(&t) {
            Some(true)
        } else {
            None
        }
    }

    /// A local returned after a check that leaves the function otherwise
    /// (`if not m then return nil end ... return acc, m`), its type unknown:
    /// `Truthy` or `NonNil`. Only statements before the `return` in its own
    /// and enclosing blocks of the same function, none writing it.
    fn guarded(&self, v: &SyntaxNode) -> Option<Effect> {
        if v.kind() != NAME_EXPR {
            return None;
        }
        let Target::Decl(d) = self.ref_at(v.first_token()?.text_range())?.target else { return None };
        let mut node = v.ancestors().find(|a| a.parent().is_some_and(|p| p.kind() == BLOCK))?;
        loop {
            let mut prev = node.prev_sibling();
            while let Some(s) = prev {
                match self.stat_effect(&s, d) {
                    Some(e @ (Effect::Truthy | Effect::NonNil)) => return Some(e),
                    // A statement that only narrows it leaves the value as it was.
                    Some(e) if writes_in(&e) => return None,
                    _ => {}
                }
                prev = s.prev_sibling();
            }
            let owner = node.parent()?.parent()?;
            node = match owner.kind() {
                FUNC_BODY | SOURCE_FILE => return None,
                // In a branch: its condition may say it (`if m then return acc, m end`).
                IF_STAT | ELSEIF_CLAUSE if owner.first_child().is_some_and(|c| self.checks(&c, d) == Some(true)) => return Some(self.guard(&owner.first_child()?, d)),
                ELSEIF_CLAUSE | ELSE_CLAUSE => owner.parent()?,
                _ => owner,
            };
        }
    }

    /// Whether every write of `d` in `stat` is the declaration of `d` again:
    /// `name, key = f(a)` for `local name, key = f(a)` (the same names, one
    /// call of the same text).
    fn reruns_declaration(&self, stat: &SyntaxNode, d: usize, writes: &[&crate::names::NameRef]) -> bool {
        let Some(decl) = self.decl_stat(d).filter(|s| s.kind() == LOCAL_STAT) else { return false };
        let text = |n: &SyntaxNode| self.text[n.text_range()].split_whitespace().collect::<String>();
        let names: Vec<String> = decl.children().filter(|c| c.kind() == LOCAL_NAME).map(|c| text(&c)).collect();
        let Some(call) = decl.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()).filter(|c| matches!(c.kind(), CALL_EXPR | METHOD_CALL_EXPR)) else {
            return false;
        };
        let call = text(&call);
        writes.iter().all(|w| {
            let Some(assign) = crate::util::token_at(&self.root, w.range.start()).and_then(|t| t.parent_ancestors().find(|a| a.kind() == ASSIGN_STAT)) else { return false };
            if !stat.text_range().contains_range(assign.text_range()) {
                return false;
            }
            let targets = assign.children().find(|c| c.kind() == VAR_LIST);
            let values = assign.children().find(|c| c.kind() == EXPR_LIST);
            let (Some(targets), Some(values)) = (targets, values) else { return false };
            let values: Vec<SyntaxNode> = values.children().collect();
            targets.children().map(|c| text(&c)).collect::<Vec<_>>() == names && values.len() == 1 && text(&values[0]) == call
        })
    }

    /// Whether `d` of `local v, err = f()` has a sibling whose `return`
    /// pairing with it is known (see `sibling_effect`).
    fn paired(&self, d: usize) -> bool {
        let Some(stat) = self.decl_stat(d).filter(|s| s.kind() == LOCAL_STAT) else { return false };
        let names: Vec<TextRange> = stat.children().filter(|c| c.kind() == LOCAL_NAME).map(|c| c.text_range()).collect();
        let Some(i) = names.iter().position(|r| r.contains_range(self.names.decls[d].range)) else { return false };
        let Some(call) = stat.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()) else { return false };
        (0..names.len()).filter(|j| *j != i).all(|j| {
            // Known when no row leaves the test or the value open.
            self.call_pairs(&call, i, j).is_some_and(|rows| rows.iter().all(|(a, b, _)| a.is_some() && b.is_some()))
        })
    }

    /// The rows pairing positions `j` (tested) and `i` of what `call`
    /// returns: from its body's `return` statements, else from another
    /// file's signatures (`---@return true, T` with `---@overload fun():
    /// false, nil`), one row each.
    fn call_pairs(&self, call: &SyntaxNode, i: usize, j: usize) -> Pairs {
        let Some(body) = self.call_body(call) else {
            let fs = self.ext_funs(call).filter(|fs| fs.len() > 1)?;
            let at = |g: &FunType, k: usize| g.rets.get(k).map_or_else(|| name("nil"), |r| r.ty.clone());
            return Some(
                fs.iter()
                    .map(|g| {
                        let (tested, value) = (at(g, j), at(g, i));
                        (doc_truthy(self, &tested), doc_set(self, &value), matches!(tested, T::Bool(false)))
                    })
                    .collect(),
            );
        };
        let key = (body.text_range(), i, j);
        let known = self.pairs.borrow().get(&key).cloned();
        if known.as_ref().is_some_and(Option::is_none) {
            self.met_open(&MemoKey::Pair(key));
        }
        known.unwrap_or_else(|| {
            self.pairs.borrow_mut().insert(key, None);
            let (k, saved) = self.open_memo(MemoKey::Pair(key));
            let r = self.return_pairs(&body, i, j);
            self.pairs.borrow_mut().insert(key, r.clone());
            self.close_memo(&MemoKey::Pair(key), k, saved);
            r
        })
    }

    fn condition_alias(&self, cond: &SyntaxNode, d: usize) -> Option<SyntaxNode> {
        let Target::Decl(a) = self.ref_at(cond.first_token()?.text_range())?.target else { return None };
        if a == d || self.written_decls().contains(&a) {
            return None;
        }
        let value = self.local_value(cond)?;
        if !matches!(value.kind(), BINARY_EXPR | UNARY_EXPR | PAREN_EXPR | NAME_EXPR) {
            return None;
        }
        // From the test to its use, or over the whole of a loop the use is in
        // and the test is not: `d` written late in the loop reaches the next turn.
        let outer = cond
            .ancestors()
            .filter(|n| matches!(n.kind(), WHILE_STAT | REPEAT_STAT | NUMERIC_FOR_STAT | GENERIC_FOR_STAT))
            .filter(|n| !n.text_range().contains_range(value.text_range()))
            .last();
        let from = value.text_range().end();
        let to = outer.map_or(cond.text_range().start(), |l| l.text_range().end());
        let refs = &self.names.refs;
        let start = refs.partition_point(|r| r.range.start() < from);
        let written = refs[start..].iter().take_while(|r| r.range.start() < to).any(|r| r.target == Target::Decl(d) && r.access == Access::Write);
        // Both in one function: a closure may run after `d` changed.
        let home = |n: &SyntaxNode| n.ancestors().find(|x| x.kind() == FUNC_BODY);
        (!written && home(&value) == home(cond)).then(|| Self::truth_of(value))
    }

    /// The part of `e` its truthiness comes from: `x or nil` and `x or false`
    /// are truthy just when `x` is (`key and f(key) or nil`).
    fn truth_of(mut e: SyntaxNode) -> SyntaxNode {
        loop {
            while e.kind() == PAREN_EXPR && let Some(inner) = e.first_child() {
                e = inner;
            }
            let falsy = |n: &SyntaxNode| n.kind() == LITERAL_EXPR && n.first_token().is_some_and(|t| matches!(t.kind(), NIL_KW | FALSE_KW));
            let or = e.kind() == BINARY_EXPR && e.children_with_tokens().filter_map(|x| x.into_token()).find(|t| !matches!(t.kind(), WHITESPACE | COMMENT)).is_some_and(|t| t.kind() == OR_KW);
            match (or, e.first_child(), e.children().nth(1)) {
                (true, Some(l), Some(r)) if falsy(&r) => e = l,
                _ => return e,
            }
        }
    }

    /// The library function a local holds when its only value is the global
    /// (`local M = GetEntityMatrix`), for calls through it.
    fn held_library_function(&self, e: &SyntaxNode) -> Option<String> {
        let v = self.local_value(e)?;
        let Target::Decl(d) = self.ref_at(e.first_token()?.text_range())?.target else { return None };
        if v.kind() != NAME_EXPR
            || self.ref_at(v.first_token()?.text_range())?.target != Target::Global
            || self.names.refs.iter().any(|r| r.target == Target::Decl(d) && matches!(r.access, Access::Write | Access::ReadWrite))
        {
            return None;
        }
        let g = &self.text[v.text_range()];
        crate::library::library().get(g).iter().any(|i| i.function).then(|| g.to_string())
    }

    fn local_value(&self, e: &SyntaxNode) -> Option<SyntaxNode> {
        if e.kind() != NAME_EXPR {
            return None;
        }
        let Target::Decl(d) = self.ref_at(e.first_token()?.text_range())?.target else { return None };
        let decl = &self.names.decls[d];
        if decl.kind != DeclKind::Local {
            return None;
        }
        let stat = crate::util::token_at(&self.root, decl.range.start())?.parent_ancestors().find(|a| a.kind() == LOCAL_STAT)?;
        let i = stat.children().filter(|c| c.kind() == LOCAL_NAME).position(|c| c.text_range().start() == decl.range.start())?;
        stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i)
    }

    /// A field of a type: class `---@field`s (parents too), `table<K, V>`,
    /// `T[]`, `{ k: T }`.
    fn member_of_type(&self, t: &T, key: &Key) -> Option<T> {
        // Aliases may name themselves (`---@alias A A|nil`).
        let d = self.depth.get();
        if d >= MAX_DEPTH {
            self.guess();
            return None;
        }
        self.depth.set(d + 1);
        let found = self.member_of_type_inner(t, key);
        self.depth.set(d);
        // A `readonly` field reads as its type.
        found.map(|f| match f {
            T::Generic(n, mut args) if n == crate::luacats::OP_READONLY && args.len() == 1 => args.remove(0),
            T::Optional(inner) => match *inner {
                T::Generic(n, mut args) if n == crate::luacats::OP_READONLY && args.len() == 1 => T::Optional(Box::new(args.remove(0))),
                inner => T::Optional(Box::new(inner)),
            },
            f => f,
        })
    }

    /// Whether `key` of a `t` is a `readonly` field (of a table shape, a
    /// class or its parents, any member of a union).
    pub(crate) fn readonly_member(&self, t: &T, key: &Key) -> bool {
        let d = self.depth.get();
        if d >= MAX_DEPTH {
            self.guess();
            return false;
        }
        self.depth.set(d + 1);
        let found = match t {
            T::Generic(n, args) if self.is_type_op(n) => self.type_op(n, args, 0).is_some_and(|t| self.readonly_member(&t, key)),
            T::Optional(inner) => self.readonly_member(inner, key),
            T::Union(parts) => parts.iter().any(|p| self.readonly_member(p, key)),
            _ => self.type_fields(t).is_some_and(|fields| fields.iter().any(|f| f.key == *key && is_readonly(&f.ty))),
        };
        self.depth.set(d);
        found
    }

    fn member_of_type_inner(&self, t: &T, key: &Key) -> Option<T> {
        match t {
            T::Generic(n, args) if self.is_type_op(n) => self.member_of_type(&self.type_op(n, args, 0)?, key),
            T::Optional(inner) => self.member_of_type(inner, key),
            T::Union(parts) => {
                let found: Vec<T> = parts.iter().filter_map(|p| self.member_of_type(p, key)).collect();
                (!found.is_empty()).then(|| union(found))
            }
            T::Array(inner) => matches!(key, Key::Index(_)).then(|| (**inner).clone()),
            // `[A, B]`: `[2]` is `B`.
            T::Tuple(items) => match key {
                Key::Index(T::Int(i)) if *i >= 1 => items.get(*i as usize - 1).cloned(),
                _ => None,
            },
            T::Generic(n, args) if n == "table" && args.len() == 2 => Some(args[1].clone()),
            T::Str(..) => self.member_of_type(&name("string"), key),
            T::Table(fields) => fields
                .iter()
                .find(|f| &f.key == key)
                .or_else(|| {
                    let Key::Index(k) = key else { return None };
                    fields.iter().find(|f| matches!(&f.key, Key::Index(w) if numeric(w).is_some() && numeric(k).is_some()))
                })
                // `{ [string]: T }`: `t.x` and `t['x']`.
                .or_else(|| {
                    matches!(key, Key::Name(_) | Key::Index(T::Str(..))).then(|| fields.iter().find(|f| matches!(&f.key, Key::Index(w) if is(w, "string")))).flatten()
                })
                // `{ x?: integer }`: `t.x` is `integer?`.
                .map(|f| if f.optional && !matches!(f.ty, T::Optional(_)) { T::Optional(Box::new(f.ty.clone())) } else { f.ty.clone() }),
            T::Generic(n, args) if self.class_def(n).is_some_and(|c| !c.generics.is_empty()) => {
                let c = self.class_def(n)?;
                let map: HashMap<String, T> = c.generics.iter().cloned().zip(args.iter().cloned()).collect();
                let outer = self.generic_args.replace(true);
                let t = self.member_of_type(&name(n), key);
                self.generic_args.set(outer);
                match t {
                    Some(t) => Some(subst(&t, &map, &c.generics, true)),
                    // `---@class Wrap<K, V>: { [K]: V }`: the parent with the
                    // arguments put in (`{ [string]: boolean }`), then the key.
                    None => c.parent_types.iter().filter(|p| table_like(p)).find_map(|p| self.member_of_type(&subst(p, &map, &c.generics, true), key)),
                }
            }
            T::Name(n) => {
                if let Some(a) = self.aliases.get(n) {
                    return self.member_of_type(&a.clone(), key);
                }
                let k = match key {
                    Key::Name(k) => k.clone(),
                    Key::Index(kt) => {
                        let def = self.class_def(n)?;
                        let fits = |want: &T| match (want, kt) {
                            (w, k) if w == k => true,
                            (w, k) => numeric(w).is_some() && numeric(k).is_some() || is(w, "any"),
                        };
                        // `[2]` before any numeric key.
                        if let Some(v) = def.indexes.iter().find(|(want, _)| want == kt).or_else(|| def.indexes.iter().find(|(want, _)| fits(want))).map(|(_, v)| v.clone()) {
                            return Some(v);
                        }
                        // `---@class listB<T>: { [integer]: T }`, `: T[]`, `: table<K, V>`; a
                        // generic class named bare has `any` for its generics.
                        let (parents, generics) = (def.parent_types.clone(), def.generics.clone());
                        let found = parents.iter().filter(|p| table_like(p)).find_map(|p| self.member_of_type(p, key))?;
                        if !generics.is_empty() && !self.generic_args.get() {
                            let map: HashMap<String, T> = generics.iter().map(|g| (g.clone(), name("any"))).collect();
                            return Some(subst(&found, &map, &generics, true));
                        }
                        return Some(found);
                    }
                };
                let k = &k;
                // Each class with what its generics stand for (`Bar: Foo<integer>`).
                let mut todo: Vec<(String, HashMap<String, T>)> = vec![(n.clone(), HashMap::default())];
                // A string's members: `---@class stringlib` of this file too.
                if n == "string" {
                    todo.push(("stringlib".to_string(), HashMap::default()));
                }
                let mut seen = crate::fx::HashSet::default();
                let mut chain = Vec::new();
                // `---@class Wrap<K, V>: { [K]: V }`: what a table type among the
                // parents gives, when no class on the way declares the field.
                let mut from_table: Option<T> = None;
                while let Some((c, bound)) = todo.pop() {
                    if !seen.insert(c.clone()) || seen.len() > 32 {
                        continue;
                    }
                    chain.push(c.clone());
                    let lib;
                    let def = match self.declared_class(&c) {
                        Some(d) => d,
                        None => {
                            lib = crate::library::classes().get(&c).and_then(|v| v.first());
                            match lib {
                                Some(d) => d,
                                None => continue,
                            }
                        }
                    };
                    // What the class's generics stand for here.
                    let bind = |ty: T| {
                        // A generic class named bare (`---@type Storage`): its `T` is `any`.
                        if c == *n && !def.generics.is_empty() && !self.generic_args.get() {
                            let map: HashMap<String, T> = def.generics.iter().map(|g| (g.clone(), name("any"))).collect();
                            return subst(&ty, &map, &def.generics, true);
                        }
                        if !bound.is_empty() {
                            let gens: Vec<String> = bound.keys().cloned().collect();
                            return subst(&ty, &bound, &gens, true);
                        }
                        ty
                    };
                    let same: Vec<&T> = def.fields.iter().filter(|f| &f.name == k).map(|f| &f.ty).collect();
                    if let Some(first) = same.first() {
                        // A function field declared on several lines is each of them.
                        let ty = if same.len() > 1 && same.iter().all(|t| matches!(t, T::Fun(_))) { T::Union(same.iter().map(|t| (*t).clone()).collect()) } else { (*first).clone() };
                        // `---@field x self`: the class itself.
                        let ty = if is(&ty, "self") { name(n) } else { ty };
                        return Some(bind(ty));
                    }
                    if from_table.is_none() {
                        from_table = def
                            .parent_types
                            .iter()
                            .filter(|p| table_like(p))
                            .find_map(|p| self.member_of_type(&bind(p.clone()), &Key::Name(k.clone())));
                    }
                    for p in &def.parent_types {
                        match p {
                            T::Generic(pn, args) => {
                                let pg = self.class_def(pn).map(|d| d.generics.clone()).unwrap_or_default();
                                let outer: Vec<String> = bound.keys().cloned().collect();
                                let map: HashMap<String, T> = pg.into_iter().zip(args.iter().map(|a| subst(a, &bound, &outer, false))).collect();
                                todo.push((pn.clone(), map));
                            }
                            T::Name(pn) => todo.push((pn.clone(), HashMap::default())),
                            _ => {}
                        }
                    }
                    if def.parent_types.is_empty() {
                        todo.extend(def.parents.iter().map(|p| (p.clone(), HashMap::default())));
                    }
                }
                // Written on the class's variable, seen through any value of it;
                // else a `---@field [string] T` of the class.
                chain
                    .iter()
                    .find_map(|c| self.written_member(c, k))
                    // or, for another file's class, what that file writes on it.
                    .or_else(|| chain.iter().find_map(|c| self.ext_written_member(c, k)))
                    .or_else(|| chain.iter().find_map(|c| self.class_def(c).and_then(|def| def.indexes.iter().find(|(kt, _)| is(kt, "string")).map(|(_, v)| v.clone()))))
                    .or(from_table)
            }
            _ => None,
        }
    }

    /// Every value a call returns.
    fn call_returns(&self, call: &SyntaxNode) -> Vec<T> {
        let Some(callee) = call.first_child() else { return Vec::new() };
        let args: Vec<SyntaxNode> = call.children().find(|c| c.kind() == ARG_LIST).map(|a| a.children().collect()).unwrap_or_default();
        if call.kind() == METHOD_CALL_EXPR {
            let Some(m) = crate::api::method_name(call) else { return vec![unknown()] };
            let object = self.expr_type(&callee);
            let own = self.method_info(&callee, m.text()).or_else(|| self.method_by_args(&object, m.text(), &args));
            // A documented method of another file: its signature, with a
            // `---@generic` bound from the receiver, before the member's bare type.
            if own.is_none()
                && let Some(rs) = self.ext_returns(call, &args)
            {
                return rs.into_iter().map(|t| if is(&t, "self") { object.clone() } else { t }).collect();
            }
            // `---@overload fun(self: C, ...)` of a `function C:m()` of this
            // file: the returns of the ones the arguments fit (LuaLS).
            if own.is_some()
                && let Some(body) = self.method_body(&callee, m.text())
                && body.parent().and_then(|s| s.children().find(|c| c.kind() == FUNC_NAME)).is_some_and(|f| f.children_with_tokens().any(|e| e.kind() == COLON))
                && let Some((kept, gens)) = self.body_overloads_kept(&body, &args, true)
            {
                return self.kept_returns(&kept, gens, &args).into_iter().map(|t| if is(&t, "self") { object.clone() } else { t }).collect();
            }
            let info = own.or_else(|| {
                let ft = self.index_type(&callee, &Key::Name(m.text().to_string()));
                fun_info(&ft)
            });
            // `s:upper()` on a string: Lua's `string.upper`.
            if info.is_none() {
                let ms = members_of(&non_nil(object.clone()));
                if !ms.is_empty()
                    && ms.iter().all(|t| is(t, "string") || matches!(t, T::Str(..)))
                    && let Some(item) = crate::library::library().get(&format!("string.{}", m.text())).iter().find(|i| i.function).map(crate::library::resolved)
                {
                    return crate::library::returns(item);
                }
            }
            // `exports.res:f()`: what the export's `---@return` says; `self`
            // (the receiver, as `shift_self` names it) is the object.
            let Some(mut info) = info else {
                return self.ext_returns(call, &args).map_or_else(|| vec![unknown()], |rs| rs.into_iter().map(|t| if is(&t, "self") { object.clone() } else { t }).collect());
            };
            // `function C.new(class)` called as `C:new()` (or on a subclass):
            // the object is the first argument, and a `---@generic T` its
            // parameter names (`class: T | OxClass`) binds to its type.
            if let Some(body) = self.method_body(&callee, m.text())
                && body.parent().and_then(|s| s.children().find(|c| c.kind() == FUNC_NAME)).is_some_and(|f| !f.children_with_tokens().any(|e| e.kind() == COLON))
                && body.children().find(|c| c.kind() == PARAM_LIST).and_then(|l| l.children().find(|c| c.kind() == PARAM)).and_then(|p| p.first_token()).is_some_and(|t| t.kind() == NAME)
                && !info.params.is_empty()
            {
                let first = info.params.remove(0);
                let mut map = HashMap::default();
                if let Some(p) = &first {
                    let mut tops = Vec::new();
                    match p {
                        T::Union(ms) => tops.extend(ms.iter().cloned()),
                        t => tops.push(t.clone()),
                    }
                    for g in tops.iter().filter_map(|t| if let T::Name(g) = t { Some(g) } else { None }).filter(|g| info.generics.contains(g)) {
                        map.insert(g.clone(), object.clone());
                    }
                }
                if !map.is_empty() {
                    let only: Vec<String> = map.keys().cloned().collect();
                    info.rets = info.rets.iter().map(|r| subst(r, &map, &only, true)).collect();
                    info.generics.retain(|x| !map.contains_key(x));
                }
            }
            // `b:getValue()` on a `Box<string>`: `---@return T` is `string`.
            if let T::Generic(c, args) = non_nil(object.clone())
                && let Some(def) = self.class_def(&c)
                && !def.generics.is_empty()
            {
                let map: HashMap<String, T> = def.generics.iter().cloned().zip(args).collect();
                let gens = def.generics.clone();
                info.rets = info.rets.iter().map(|r| subst(r, &map, &gens, true)).collect();
            }
            // `function C:f()` with `---@generic T` / `---@param self T`.
            if let Some(Some(T::Name(g))) = info.self_param.take()
                && info.generics.contains(&g)
            {
                let map: HashMap<String, T> = HashMap::from_iter([(g.clone(), object.clone())]);
                let only = [g.clone()];
                info.rets = info.rets.iter().map(|r| subst(r, &map, &only, true)).collect();
                info.generics.retain(|x| *x != g);
            }
            return self.apply(&info, &args).into_iter().map(|t| if is(&t, "self") { object.clone() } else { t }).collect();
        }
        // `os.date('%H')`: a literal format gives a string, `'*t'` the table.
        if callee.kind() == INDEX_EXPR
            && self.text[callee.text_range()].split_whitespace().collect::<String>() == "os.date"
            && callee.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Global)
        {
            let format = args.first().map(|a| (a.kind() == LITERAL_EXPR).then(|| crate::util::unquote(&self.text[a.text_range()]).map(str::to_string)).flatten());
            match format {
                None => return vec![name("string")],
                Some(Some(f)) => return vec![name(if f.trim_start_matches('!').starts_with("*t") { "osdate" } else { "string" })],
                Some(None) => {}
            }
        }
        // `runtime.special` names (`xx.require`) count as the builtin they stand for.
        let mapped = self.builtin(&callee);
        let special = !self.special.borrow().is_empty() && mapped != self.text[callee.text_range()].split_whitespace().collect::<String>();
        // `local M = GetEntityMatrix`, never written again: `M()` is that call.
        let held = self.held_library_function(&callee);
        let callee_name = held.clone().or_else(|| (callee.kind() == NAME_EXPR || special).then(|| mapped.into_owned()));
        let global = special || held.is_some() || callee.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target == Target::Global);
        if global && let Some(n) = callee_name.as_deref() {
            match n {
                "setmetatable" => return vec![args.first().map_or_else(unknown, |a| self.expr_type(a))],
                // `require 'utf8'`: the library module's table.
                "require"
                    if let Some(c) = callee
                        .parent()
                        .and_then(|c| c.children().find(|a| a.kind() == ARG_LIST))
                        .and_then(|a| a.descendants_with_tokens().filter_map(|e| e.into_token()).find(|t| !matches!(t.kind(), L_PAREN | WHITESPACE)))
                        .filter(|t| t.kind() == STRING)
                        .and_then(|t| crate::util::unquote(t.text()).map(str::to_string))
                        .and_then(|m| crate::library::global_class(&m)) =>
                {
                    return vec![name(&c)];
                }
                "pcall" | "xpcall" => {
                    if args.is_empty() {
                        return vec![name("boolean")];
                    }
                    let mut out = vec![name("boolean")];
                    let inner = self.pcall_rets(call);
                    // `cfx.strict`: the second value is the error when `ok` is false
                    // (a message, or what `error()` was given); `if ok` takes it out.
                    if self.ts_strict.get()
                        // Not for a function that gives nothing (or only nil) first.
                        && let Some(rs) = inner.as_ref().filter(|rs| {
                            !rs.iter().any(has_unknown) && !rs.iter().any(mentions_any) && rs.first().is_some_and(|r| !members_of(r).iter().all(|m| is(m, "nil")))
                        })
                    {
                        let first = rs.first().cloned().unwrap_or_else(|| name("nil"));
                        out.push(union(vec![first, name("string")]));
                        out.extend(rs.iter().skip(1).cloned());
                        return out;
                    }
                    let inner = inner.unwrap_or_else(|| vec![name("any")]);
                    out.extend(if inner.is_empty() { vec![name("any")] } else { inner });
                    return out;
                }
                _ => {}
            }
        }
        if let Some(rets) = self.overload_returns(&callee, &args) {
            return rets;
        }
        // `cfx.strict`: a system's function whose code does not say (a plugin's).
        if self.ts_strict.get() && global && callee.kind() == INDEX_EXPR {
            let path: String = self.text[callee.text_range()].split_whitespace().collect();
            if let Some(rets) = crate::plugins::ALL.iter().find_map(|p| p.call_returns(&path, call, self.text)) {
                return rets;
            }
            // The first column of the first row: nil when no row matched.
            match crate::plugins::ALL.iter().find_map(|p| p.scalar(&path, call, self.text)) {
                Some(crate::plugin::Scalar::Type(t)) => return vec![t],
                Some(crate::plugin::Scalar::Column(table, column)) => {
                    // A column the workspace's `.sql` files do not create: any value.
                    let t = self.sql_column.and_then(|f| f(&table, &column)).unwrap_or_else(|| name("any"));
                    return vec![if matches!(t, T::Optional(_)) || is(&t, "any") { t } else { T::Optional(Box::new(t)) }];
                }
                None => {}
            }
        }
        // `---@class A` / `---@overload fun(): self` on the local `A`, called.
        if let Some(rets) = self.class_call_returns(&callee) {
            return rets;
        }
        // A documented function of another file (`GetCfg()`).
        if let Some(rets) = self.ext_returns(call, &args) {
            return rets;
        }
        if let Some(info) = self.callee_info(&callee) {
            // `f 'A'` for `---@param t `T``: the bare string names the type.
            if args.is_empty()
                && !info.generics.is_empty()
                && let Some(Some(T::Code(c))) = info.params.first()
                && let Some(t) = call.children().find(|c| c.kind() == ARG_LIST).and_then(|l| l.first_token()).filter(|t| t.kind() == STRING)
            {
                let (prefix, g) = c.rsplit_once('`').unwrap_or(("", c.as_str()));
                let map: HashMap<String, T> = HashMap::from_iter([(g.to_string(), name(&format!("{prefix}{}", crate::util::lua_string(t.text()))))]);
                return info.rets.iter().map(|r| subst(r, &map, &info.generics, true)).collect();
            }
            return self.apply(&info, &args);
        }
        // `---@operator call: A`.
        if let Some(t) = self.operator(&self.expr_type(&callee), "call", None) {
            return vec![t];
        }
        // A function of the library: `print`, or a module's `io.open`.
        let lib_name = callee_name.or_else(|| {
            let t: String = self.text[callee.text_range()].split_whitespace().collect();
            (callee.kind() == INDEX_EXPR && t.split('.').all(|w| !w.is_empty() && w.chars().all(|c| c.is_alphanumeric() || c == '_'))).then_some(t)
        });
        if global
            && let Some(n) = lib_name
            && let Some(item) = crate::library::function_for(&n, self.game.get(), self.side.get()).map(crate::library::resolved)
        {
            // `---@generic K, V` (`next`): the arguments bind them, an unbound
            // one is nil.
            if let Some(doc) = item.doc
                && crate::library::file_text(item.file)[doc].contains("@generic")
            {
                let (tags, _) = crate::luacats::parse_block(&crate::library::file_text(item.file)[doc], TextSize::from(0));
                let tags: Vec<Tag> = tags.into_iter().map(|t| t.tag).collect();
                let gens = generics(&tags);
                if !gens.is_empty() {
                    let params = tags
                        .iter()
                        .filter_map(|t| match t {
                            Tag::Param { ty, optional, .. } => Some(ty.clone().map(|t| if *optional { T::Optional(Box::new(t)) } else { t })),
                            _ => None,
                        })
                        .collect();
                    let rets = crate::library::returns(item).into_iter().map(|r| if matches!(r, T::Dots) { unknown() } else { r }).collect();
                    let info = Callee { params, rets, generics: gens.clone(), self_param: None };
                    // `apply` writes an unbound one inside another type as `<K>`:
                    // nil when no argument or only table constructors were given
                    // (`next()`, `next({})`), else unknown (`next(t)`, `t` untyped).
                    let open: Vec<String> = gens.iter().map(|g| format!("<{g}>")).collect();
                    let empty = args.iter().all(|a| a.kind() == TABLE_EXPR);
                    let fill = if empty { name("nil") } else { unknown() };
                    let map: HashMap<String, T> = open.iter().map(|g| (g.clone(), fill.clone())).collect();
                    return self
                        .apply(&info, &args)
                        .into_iter()
                        .map(|r| match subst(&r, &map, &open, true) {
                            T::Optional(i) if is(&i, "nil") || has_unknown(&i) => *i,
                            t => t,
                        })
                        .collect();
                }
            }
            // `---@overload`s (`vector(x, y, z)` is a `vector3`): what the one
            // the arguments pick returns, when those kept agree.
            if let Some(doc) = item.doc
                && crate::library::file_text(item.file)[doc].contains("@overload")
            {
                let (tags, _) = crate::luacats::parse_block(&crate::library::file_text(item.file)[doc], TextSize::from(0));
                let mut own = FunType { params: Vec::new(), rets: Vec::new(), is_async: false };
                let mut funs = Vec::new();
                for t in tags.into_iter().map(|t| t.tag) {
                    match t {
                        Tag::Param { name, optional, ty, .. } => own.params.push(crate::luacats::FunParam { name, ty, optional }),
                        Tag::Return { rets, .. } => own.rets.extend(rets),
                        Tag::Overload(T::Fun(f)) => funs.push(*f),
                        _ => {}
                    }
                }
                funs.push(own);
                if let Some((kept, _)) = self.choose_overload(funs, Vec::new(), true, &args, None) {
                    let all: Vec<Vec<T>> = kept.iter().map(fun_rets).collect();
                    if let Some(first) = all.first().filter(|r| !r.is_empty())
                        && all.iter().all(|r| r == first)
                    {
                        return first.clone();
                    }
                }
            }
            return crate::library::returns_for(&n, self.game.get(), self.side.get(), || self.bridge.get());
        }
        vec![unknown()]
    }

    /// What a documented function of another file returns (`ext_calls`): its
    /// `---@return`s, by the overload the arguments pick when they all agree.
    /// None without a `---@return` (not documented is not "returns nothing");
    /// a return naming a type this file cannot resolve (a `---@generic T`, a
    /// class no resource it sees declares) is unknown.
    fn ext_returns(&self, call: &SyntaxNode, args: &[SyntaxNode]) -> Option<Vec<T>> {
        let fs = self.ext_funs(call)?;
        let (kept, _) = self.choose_overload(fs, Vec::new(), true, args, None)?;
        // Another file's `---@generic T` reaches here as `<T>`: the arguments
        // bind it (`Ident(5)` is an integer).
        let all: Vec<Vec<T>> = kept
            .iter()
            .map(|f| {
                let mut gens = Vec::new();
                open_generics(&T::Fun(Box::new(f.clone())), &mut gens);
                if gens.is_empty() {
                    return fun_rets(f);
                }
                let info = Callee { params: f.params.iter().map(|p| p.ty.clone()).collect(), rets: fun_rets(f), generics: gens, self_param: None };
                self.apply(&info, args)
            })
            .collect();
        all.first().filter(|r| !r.is_empty())?;
        // `self` of a `:` call is the receiver (the caller maps it).
        let method = call.kind() == METHOD_CALL_EXPR;
        let resolved = |t: &T| {
            let mut open = Vec::new();
            open_names(t, &mut open, self);
            open.retain(|n| !(method && n == "self"));
            if open.is_empty() { t.clone() } else { unknown() }
        };
        // Several signatures fit (`---@return true, T` and `---@overload fun():
        // false, nil`): each position any of theirs, nil where one gives less.
        let len = all.iter().map(Vec::len).max().unwrap_or(0);
        if all.iter().any(|r| r.is_empty()) {
            return None;
        }
        Some(
            (0..len)
                .map(|k| union(all.iter().map(|r| r.get(k).map_or_else(|| name("nil"), resolved)).collect()))
                .collect(),
        )
    }

    /// What `f` of `pcall(f, ...)` / `xpcall(f, h, ...)` returns: a function
    /// of this file, or another file's documented one.
    fn pcall_rets(&self, call: &SyntaxNode) -> Option<Vec<T>> {
        if !matches!(self.builtin(&call.first_child()?).as_ref(), "pcall" | "xpcall") {
            return None;
        }
        let f = call.children().find(|c| c.kind() == ARG_LIST)?.first_child()?;
        // A `---@generic` function's returns depend on the arguments.
        if let Some(info) = self.callee_info(&f) {
            return info.generics.is_empty().then_some(info.rets);
        }
        self.callable_returns(&f).or_else(|| {
            let (fs, _) = self.pcall_funs(call)?;
            let first = fs.last()?.rets.iter().map(|r| r.ty.clone()).collect::<Vec<T>>();
            // No returns kept: not known (`ext_calls` drops them when the
            // value may be another function), not "returns nothing".
            if first.is_empty() || !fs.iter().all(|g| g.rets.iter().map(|r| r.ty.clone()).collect::<Vec<T>>() == first) {
                return None;
            }
            // A name this file cannot resolve (a `---@generic T` the arguments
            // bind, which `pcall` does not pass on): not known, as for this
            // file's own generic functions.
            let mut open = Vec::new();
            for t in &first {
                open_names(t, &mut open, self);
            }
            open.is_empty().then_some(first)
        })
    }

    /// What calling the value of `f` returns, arguments not considered.
    fn callable_returns(&self, f: &SyntaxNode) -> Option<Vec<T>> {
        self.callee_info(f).map(|i| i.rets)
    }

    /// A callee's parameter types, returns and generic names: a function of the
    /// file (its `---@param` / `---@return`, else its `return` statements) or a
    /// `fun(...)` type.
    /// The signatures `ext_calls` holds for a call, unless the file defines
    /// the callee itself.
    fn ext_funs(&self, call: &SyntaxNode) -> Option<Vec<FunType>> {
        let callee = call.first_child()?;
        if !self.ext_calls.is_empty()
            && let Some(key) = ext_call_key(self.text, self.names, call)
            && let Some(funs) = self.ext_funs_at(&callee, &key, callback_key(self.text, call))
        {
            return Some(funs);
        }
        self.ext_method_funs(call, &callee)
    }

    /// `v:m()` or `v.f()` on a value of one class another file declares and
    /// writes `m` / `f` on (or on a parent), which the file neither declares
    /// nor gives the function itself.
    fn ext_method_funs(&self, call: &SyntaxNode, callee: &SyntaxNode) -> Option<Vec<FunType>> {
        let lookup = self.class_method?;
        let method_call = call.kind() == METHOD_CALL_EXPR;
        let (object, m) = if method_call {
            (callee.clone(), crate::api::method_name(call)?)
        } else if callee.kind() == INDEX_EXPR {
            (callee.first_child()?, crate::lint::field_name(callee)?)
        } else {
            return None;
        };
        let object = &object;
        let T::Name(class) = non_nil(self.expr_type(object)) else { return None };
        // A class of this file goes on to its parents of other files
        // (`---@class Mgr : OxClass` and `Mgr:new()`).
        if !(self.ext_classes.contains_key(&class) || self.classes.contains_key(&class)) || self.method_body(object, m.text()).is_some() {
            return None;
        }
        // The class's own method first, then its parents'.
        let mut todo = vec![class];
        let mut seen = crate::fx::HashSet::default();
        while let Some(c) = todo.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            if let Some(funs) = lookup(&c, m.text(), method_call) {
                return Some(funs);
            }
            if let Some(def) = self.classes.get(&c).or_else(|| self.ext_classes.get(&c)) {
                todo.extend(def.parents.iter().rev().cloned());
            }
        }
        None
    }

    /// The signatures `ext_calls` holds for `f` of `pcall(f, ...)`, and the
    /// arguments before `f`'s own.
    fn pcall_funs(&self, call: &SyntaxNode) -> Option<(Vec<FunType>, usize)> {
        if self.ext_calls.is_empty() {
            return None;
        }
        let (f, key, shift) = pcall_target(self.text, call)?;
        if !matches!(self.builtin(&call.first_child()?).as_ref(), "pcall" | "xpcall") {
            return None;
        }
        Some((self.ext_funs_at(&f, &key, None)?, shift))
    }

    fn ext_funs_at(&self, callee: &SyntaxNode, key: &str, cb: Option<String>) -> Option<Vec<FunType>> {
        if self.function_body(callee).is_some() || self.file_functions().contains_key(&key.replace(':', ".")) {
            return None;
        }
        // The root name is the global here, or the file's one local of that name
        // (`local send = NuiSend`), not a local shadowing either.
        let funs = cb.and_then(|k| self.ext_calls.get(&k)).or_else(|| self.ext_calls.get(key))?;
        let root = callee.descendants_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME)?;
        match self.ref_at(root.text_range()).map(|r| r.target) {
            Some(Target::Decl(d)) if !keyed_local(self.names, d, key) => None,
            _ => Some(funs.clone()),
        }
    }

    fn callee_info(&self, f: &SyntaxNode) -> Option<Callee> {
        if let Some(body) = self.function_body(f) {
            let mut info = self.body_info(&body);
            if let Some(sp) = info.self_param.take() {
                info.params.insert(0, sp);
            }
            // `---@type fun(x: integer)` above `local f = function(x) end`:
            // the declared parameters, where the function's own say nothing
            // (LuaLS).
            if info.params.iter().all(Option::is_none)
                && f.kind() == NAME_EXPR
                && let Some(declared) = fun_info(&non_nil(self.expr_type(f))).filter(|d| d.params.iter().any(Option::is_some))
            {
                return Some(declared);
            }
            return Some(info);
        }
        let ft = self.fun_value_type(f);
        let mut info = fun_info(&ft)?;
        // `---@generic K` on the local holding the `fun` type.
        if f.kind() == NAME_EXPR
            && let Some(Target::Decl(d)) = f.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target)
            && let Some(stat) = self.decl_stat(d)
        {
            info.generics = generics(&stat_tags(self.text, &stat));
        }
        // A `fun` a generic call returned with its generics unbound (`<K>`):
        // this call binds them.
        if info.generics.is_empty() {
            let mut open = Vec::new();
            open_generics(&ft, &mut open);
            info.generics = open;
        }
        Some(info)
    }

    /// The type of a called value, a type operator put out (`local f:
    /// Api['clip']`: the `fun` it stands for).
    fn fun_value_type(&self, f: &SyntaxNode) -> T {
        let ft = self.expr_type(f);
        match non_nil(ft.clone()) {
            T::Generic(n, _) if self.is_type_op(&n) => self.expand(&ft),
            _ => ft,
        }
    }

    /// `obj:m()` where the file has `function obj:m()` / `function obj.m()`.
    fn method_info(&self, object: &SyntaxNode, m: &str) -> Option<Callee> {
        let body = self.method_body(object, m)?;
        Some(self.body_info(&body))
    }

    /// `Scan` of the statements from `last` back to its block's start for
    /// local `d`. Kept per statement: the reads down a long run of statements
    /// each stop where the scan of the read before it ended, instead of
    /// walking back to the top again. Not kept when a read inside it ran out
    /// of flow budget: that answer is cut short and dropped with its item,
    /// the next item reads again with a budget of its own.
    /// Err: the flow budget ran out, with what the statements scanned so far do.
    fn scan_back(&self, last: SyntaxNode, d: usize) -> Result<Scan, Vec<Effect>> {
        let key = (last.text_range(), d);
        let guesses = self.guesses.get();
        let mut effects = Vec::new();
        let mut prev = Some(last);
        let scan = 'scan: loop {
            let Some(s) = prev else { break (None, effects) };
            if let Some((set, more)) = self.scans.borrow().get(&(s.text_range(), d)) {
                effects.extend(more.iter().cloned());
                break (set.clone(), effects);
            }
            let (b, total) = (self.flow_budget.get(), self.flow_total.get());
            if b == 0 || total == 0 {
                self.exhausted.set(true);
                return Err(effects);
            }
            self.flow_budget.set(b - 1);
            self.flow_total.set(total - 1);
            // A `do ... end` block runs straight through: its statements, last first.
            let mut stats = vec![s.clone()];
            while let Some(i) = stats.iter().position(|x| x.kind() == DO_STAT) {
                let inner: Vec<SyntaxNode> = stats[i].children().find(|c| c.kind() == BLOCK).map(|b| b.children().collect()).unwrap_or_default();
                stats.splice(i..=i, inner.into_iter().rev());
            }
            for st in &stats {
                match self.stat_effect(st, d) {
                    Some(Effect::Set(t)) => break 'scan (Some((t, self.decl_stat(d).as_ref() == Some(st))), effects),
                    Some(x) => effects.push(x),
                    None => {}
                }
                for c in [self.cast_of(st, d), self.detached_cast(st, d)].into_iter().flatten() {
                    effects.push(c);
                }
            }
            prev = s.prev_sibling();
        };
        // Kept only when all it read was final: another read would see the
        // answers then known.
        if !self.exhausted.get() && self.guesses.get() == guesses {
            self.scans.borrow_mut().insert(key, scan.clone());
        }
        Ok(scan)
    }

    /// The body of `function O.m()` / `function O:m()` of this file, for `O:m()`.
    fn method_body(&self, object: &SyntaxNode, m: &str) -> Option<SyntaxNode> {
        if object.kind() == NAME_EXPR {
            let obj = &self.text[object.text_range()];
            if let Some(b) = self.file_functions().get(&format!("{obj}.{m}")) {
                return Some(b.clone());
            }
        }
        let class = match non_nil(self.expr_type(object)) {
            T::Name(c) | T::Generic(c, _) => c,
            _ => return None,
        };
        self.class_member_body(&class, m)
    }

    /// `function A:f(s)` written more than once on a class (or a parent):
    /// the first whose documented parameters take the arguments.
    fn method_by_args(&self, object: &T, m: &str, args: &[SyntaxNode]) -> Option<Callee> {
        let (T::Name(class) | T::Generic(class, _)) = non_nil(object.clone()) else { return None };
        let mut todo = vec![class];
        let mut seen = crate::fx::HashSet::default();
        while let Some(c) = todo.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            if let Some(vs) = self.class_members().get(&c).and_then(|f| f.get(m)).filter(|vs| vs.len() > 1) {
                return vs.iter().filter(|v| v.kind() == FUNC_NAME).filter_map(|v| v.parent()?.children().find(|c| c.kind() == FUNC_BODY)).map(|b| self.body_info(&b)).find(|info| {
                    args.iter().zip(&info.params).all(|(a, p)| match p {
                        Some(p) if !info.generics.iter().any(|g| is(p, g)) => self.cast(&widen(&self.expr_type(a)), p, 0) != Some(false),
                        _ => true,
                    })
                });
            }
            if let Some(def) = self.classes.get(&c) {
                todo.extend(def.parents.iter().cloned());
            }
        }
        None
    }

    /// The function a class member's written value is: `function A.f()`, a
    /// `function` in the constructor, a local or global function it names
    /// (`{ f = f }`) or a `function M.f()` of this file (`{ f = M.f }`; only
    /// by its name, a member of a class is not followed again).
    fn written_body(&self, v: &SyntaxNode) -> Option<SyntaxNode> {
        match v.kind() {
            FUNC_NAME => v.parent()?.children().find(|c| c.kind() == FUNC_BODY),
            FUNCTION_EXPR => v.children().find(|c| c.kind() == FUNC_BODY),
            NAME_EXPR => self.function_body(v),
            INDEX_EXPR => {
                let key: String = self.text[v.text_range()].split_whitespace().collect();
                self.file_functions().get(&key).cloned()
            }
            _ => None,
        }
    }

    /// The function written on the variable of a class (or a parent) as `m`.
    fn class_member_body(&self, class: &str, m: &str) -> Option<SyntaxNode> {
        let mut todo = vec![class.to_string()];
        let mut seen = crate::fx::HashSet::default();
        while let Some(c) = todo.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            if let Some(vs) = self.class_members().get(&c).and_then(|f| f.get(m))
                && let [v] = vs.as_slice()
            {
                return self.written_body(v);
            }
            if let Some(def) = self.classes.get(&c) {
                todo.extend(def.parents.iter().cloned());
            }
        }
        None
    }

    /// `function C.f()` (not `function C:f()`).
    fn dot_defined(&self, body: &SyntaxNode) -> bool {
        body.parent()
            .filter(|s| s.kind() == FUNCTION_STAT)
            .and_then(|s| s.children().find(|c| c.kind() == FUNC_NAME))
            .is_some_and(|f| !f.children_with_tokens().any(|e| e.kind() == COLON))
    }

    /// A name of a local that a `---@type` / `---@class` declares and nothing
    /// writes again: its type does not depend on the flow.
    /// The locals written after their declaration.
    fn written_decls(&self) -> &crate::fx::HashSet<usize> {
        self.written.get_or_init(|| {
            self.names
                .refs
                .iter()
                .filter(|r| matches!(r.access, Access::Write | Access::ReadWrite))
                .filter_map(|r| match r.target {
                    Target::Decl(d) => Some(d),
                    Target::Global => None,
                })
                .collect()
        })
    }

    fn fixed_doc_local(&self, e: &SyntaxNode) -> bool {
        if e.kind() != NAME_EXPR {
            return false;
        }
        let Some(Target::Decl(d)) = e.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target) else { return false };
        // A `.tlua` import: the type its module declares, never assigned here.
        if self.ext_imports.contains_key(&self.names.decls[d].range.start()) {
            return true;
        }
        let written = self.written_decls();
        self.names.decls[d].kind == DeclKind::Local
            && !written.contains(&d)
            && self.decl_stat(d).is_some_and(|st| stat_tags(self.text, &st).iter().any(|t| matches!(t, Tag::Type { .. } | Tag::Class { .. })))
    }

    /// The type a value written at `e` should have, for `value_choices`.
    fn value_want(&self, e: &SyntaxNode) -> Option<T> {
        let parent = e.parent()?;
        match parent.kind() {
            BINARY_EXPR => {
                let op = parent.children_with_tokens().filter_map(|x| x.into_token()).find(|t| matches!(t.kind(), EQ2 | NEQ))?;
                let lhs = parent.first_child().filter(|l| l != e && l.text_range().end() <= op.text_range().start())?;
                Some(self.held_type(&lhs))
            }
            EXPR_LIST if parent.parent().is_some_and(|s| s.kind() == ASSIGN_STAT) => {
                let i = parent.children().position(|c| c == *e)?;
                let var = parent.parent()?.children().find(|c| c.kind() == VAR_LIST)?.children().nth(i)?;
                Some(self.held_type(&var))
            }
            ARG_LIST => {
                let call = parent.parent()?;
                let i = parent.children().position(|c| c == *e)?;
                let callee = call.first_child()?;
                if call.kind() == CALL_EXPR
                    && self.function_body(&callee).is_none()
                    && let Some(t) = self.library_param(&callee, i)
                {
                    return Some(t);
                }
                let method = call.kind() == METHOD_CALL_EXPR;
                let body = if method {
                    crate::api::method_name(&call).and_then(|m| self.method_body(&callee, m.text()))
                } else {
                    self.function_body(&callee)
                };
                let mut all: Vec<T> = self.expected_type(e).into_iter().collect();
                // `obj:m(|)` with a `fun(self, x: T)` field: its parameter.
                if all.is_empty()
                    && method
                    && body.is_none()
                    && let Some(m) = crate::api::method_name(&call)
                    && let Some(T::Fun(f)) = self.member_of_type(&non_nil(self.expr_type(&callee)), &Key::Name(m.text().to_string()))
                    && let Some(t) = f.params.get(i + 1).and_then(|p| p.ty.clone())
                {
                    all.push(t);
                }
                // The `---@overload`s of the function: theirs too.
                if let Some(stat) = body.as_ref().and_then(|b| self.doc_stat_of(b)) {
                    for t in stat_tags(self.text, &stat) {
                        if let Tag::Overload(T::Fun(f)) = t {
                            let skip = usize::from(method && f.params.first().is_some_and(|p| p.name == "self"));
                            if let Some(ty) = f.params.get(i + skip).and_then(|p| p.ty.clone()) {
                                all.push(ty);
                            }
                        }
                    }
                }
                (!all.is_empty()).then(|| union(all))
            }
            _ => self.expected_type(e),
        }
    }

    /// The type a variable holds by its declaration (`---@type` on a local),
    /// else by what reads it here.
    fn held_type(&self, v: &SyntaxNode) -> T {
        if v.kind() == NAME_EXPR
            && let Some(Target::Decl(d)) = v.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target)
        {
            let t = self.decl_type(d);
            if !has_unknown(&t) {
                return t;
            }
        }
        self.expr_type(v)
    }

    /// The type a library function takes for argument `i` of this call: its
    /// `---@param` lines and each `---@overload` the number of arguments fits,
    /// joined (`table.insert(t, v)` takes the two-parameter overload). A
    /// generic is bound by the other arguments (`table.insert(names, v)` with
    /// `names: string[]` takes a string), else stands for its bound (`ipairs`
    /// takes a table). None when one of them leaves it untyped or unbound.
    fn library_arg_type(&self, callee: &SyntaxNode, args: &[SyntaxNode], i: usize) -> Option<T> {
        let path = dotted(callee)?;
        let lib = crate::library::library();
        let item = lib.get(&path).iter().map(crate::library::resolved).find(|i| i.doc.is_some())?;
        let (tags, _) = crate::luacats::parse_block(&crate::library::file_text(item.file)[item.doc?], TextSize::from(0));
        let tags: Vec<Tag> = tags.into_iter().map(|t| t.tag).collect();
        let bounds: Vec<(String, Option<T>)> = tags
            .iter()
            .filter_map(|t| match t {
                Tag::Generic { names } => Some(names.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        let gens: Vec<String> = bounds.iter().map(|(g, _)| g.clone()).collect();
        let generic = |ty: T, sig: &[(String, Option<T>, bool)]| -> Option<T> {
            if gens.is_empty() || subst(&ty, &HashMap::default(), &gens, false) == ty {
                return Some(ty);
            }
            let mut map = HashMap::default();
            for (j, a) in args.iter().enumerate() {
                if j != i
                    && let Some((_, Some(p), _)) = sig.get(j)
                {
                    // An argument outside a generic's bound binds nothing
                    // (`math.max(s, 1)` with a string `s`: `Number` is the
                    // `1`'s, and `s` is the one that does not fit).
                    let got = self.expr_type(a);
                    let mut one = HashMap::default();
                    bind(p, &got, &gens, &mut one);
                    let fits = one.iter().all(|(g, t)| bounds.iter().find(|(b, _)| b == g).and_then(|(_, b)| b.as_ref()).is_none_or(|b| self.cast(t, b, 0) != Some(false)));
                    if fits {
                        bind(p, &got, &gens, &mut map);
                    }
                }
            }
            match &ty {
                T::Name(g) if !map.contains_key(g) => bounds.iter().find(|(b, _)| b == g).and_then(|(_, b)| b.clone()),
                _ => {
                    // Every generic it names bound (`table.unpack(t)` binds none).
                    let unbound = gens.iter().any(|g| !map.contains_key(g) && subst(&ty, &HashMap::default(), std::slice::from_ref(g), false) != ty);
                    let t = subst(&ty, &map, &gens, true);
                    (!unbound && !has_unknown(&t)).then_some(t)
                }
            }
        };
        // (name, type, optional) per parameter, for the main signature and each overload.
        let mut sigs: Vec<Vec<(String, Option<T>, bool)>> = vec![tags
            .iter()
            .filter_map(|t| match t {
                Tag::Param { name, ty, optional, .. } => Some((name.clone(), ty.clone(), *optional)),
                _ => None,
            })
            .collect()];
        for t in &tags {
            if let Tag::Overload(T::Fun(f)) = t {
                sigs.push(f.params.iter().map(|p| (p.name.clone(), p.ty.clone(), p.optional)).collect());
            }
        }
        // A call or `...` last gives any number of values.
        let open = args.last().is_some_and(crate::util::multi_value);
        let n = args.len();
        let mut found = Vec::new();
        for sig in sigs {
            let vararg = sig.last().is_some_and(|(name, _, _)| name == "...");
            let fixed = sig.len() - usize::from(vararg);
            let required = sig.iter().take(fixed).rposition(|(_, t, o)| !o && !t.as_ref().is_some_and(maybe_nil)).map_or(0, |p| p + 1);
            let fits = (n <= fixed || vararg || (open && n - 1 <= fixed)) && (n >= required || open);
            if !fits {
                continue;
            }
            let ty = if i < fixed { sig[i].1.clone() } else if vararg { sig.last()?.1.clone() } else { None };
            found.push(generic(ty?, &sig)?);
        }
        (!found.is_empty()).then(|| union(found))
    }

    /// The `---@param` type of a library function's `i`th argument (`...` for
    /// the rest).
    fn library_param(&self, callee: &SyntaxNode, i: usize) -> Option<T> {
        let path = dotted(callee)?;
        if callee.first_token().and_then(|t| self.ref_at(t.text_range())).is_some_and(|r| r.target != Target::Global) {
            return None;
        }
        let lib = crate::library::library();
        let item = lib.get(&path).iter().map(crate::library::resolved).find(|i| i.doc.is_some())?;
        let r = item.doc?;
        let (tags, _) = crate::luacats::parse_block(&crate::library::file_text(item.file)[r], TextSize::from(0));
        let tags: Vec<Tag> = tags.into_iter().map(|t| t.tag).collect();
        // `---@overload fun(opt: "collect")` lines only (`collectgarbage`): theirs.
        let overloads: Vec<T> = tags
            .iter()
            .filter_map(|t| match t {
                Tag::Overload(T::Fun(f)) => f.params.get(i).and_then(|p| p.ty.clone()),
                _ => None,
            })
            .collect();
        let params: Vec<(String, Option<T>)> = tags
            .into_iter()
            .filter_map(|t| match t {
                Tag::Param { name, ty, .. } => Some((name, ty)),
                _ => None,
            })
            .collect();
        if params.is_empty() && !overloads.is_empty() {
            return Some(union(overloads));
        }
        match params.get(i) {
            Some((n, t)) if n != "..." => t.clone(),
            _ => params.last().filter(|(n, _)| n == "...").and_then(|(_, t)| t.clone()),
        }
    }

    /// The literal values of a type, for `value_choices`.
    fn choices(&self, t: &T, out: &mut Vec<Choice>, depth: usize) {
        if depth > 8 {
            return;
        }
        match t {
            T::Str(s, _) => {
                // `'"aaa"'`: LuaLS reads the inner quotes as the string's.
                let s = crate::util::unquote(s).unwrap_or(s);
                out.push(Choice::Str(s.to_string()));
            }
            T::Int(i) => out.push(Choice::Code(i.to_string())),
            T::Bool(b) => out.push(Choice::Code(b.to_string())),
            T::Code(c) => out.push(Choice::Code(c.clone())),
            // A function: one written out (`function (a, b) end`).
            T::Fun(f) => {
                let params: Vec<String> = f.params.iter().map(|p| p.name.clone()).collect();
                out.push(Choice::Fun { label: crate::luacats::view(t), params });
            }
            T::Union(ps) => ps.iter().for_each(|p| self.choices(p, out, depth + 1)),
            T::Optional(x) => self.choices(x, out, depth + 1),
            T::Name(n) => {
                if let Some(a) = self.aliases.get(n) {
                    if !matches!(a, T::Generic(g, _) if g == OPAQUE_ENUM) {
                        self.choices(a, out, depth + 1);
                    }
                } else if let Some(a) = crate::library::aliases().get(n) {
                    self.choices(a, out, depth + 1);
                }
                self.enum_choices(n, out);
            }
            _ => {}
        }
    }

    /// An `---@enum` of the file: `T.x` and the values, or the keys.
    fn enum_choices(&self, name: &str, out: &mut Vec<Choice>) {
        if !self.text.contains("@enum") {
            return;
        }
        for st in self.root.descendants().filter(|s| matches!(s.kind(), LOCAL_STAT | ASSIGN_STAT)) {
            let Some(key) = stat_tags(self.text, &st).into_iter().find_map(|t| match t {
                Tag::Enum { name: n, key } if n == name => Some(key),
                _ => None,
            }) else {
                continue;
            };
            let Some(table) = st.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()).filter(|t| t.kind() == TABLE_EXPR) else { continue };
            let holder = st.children().find(|c| matches!(c.kind(), LOCAL_NAME | VAR_LIST)).and_then(|h| match h.kind() {
                LOCAL_NAME => h.first_token().map(|t| t.text().to_string()),
                _ => h.first_child().map(|v| self.text[v.text_range()].trim().to_string()),
            });
            let mut values = Vec::new();
            for f in table.children().filter(|f| matches!(f.kind(), FIELD_NAMED | FIELD_INDEXED)) {
                let k = match f.kind() {
                    FIELD_NAMED => f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).map(|t| t.text().to_string()),
                    _ => f.first_child().filter(|k| k.kind() == LITERAL_EXPR).and_then(|k| k.first_token()).filter(|t| t.kind() == STRING).map(|t| crate::util::lua_string(t.text())),
                };
                let (Some(k), Some(v)) = (k, f.children().last()) else { continue };
                if key {
                    out.push(Choice::Str(k));
                    continue;
                }
                if let Some(h) = &holder {
                    out.push(Choice::Code(format!("{h}.{k}")));
                }
                if let Some(c) = self.literal_choice(&v) {
                    values.push(c);
                }
            }
            out.extend(values);
        }
    }

    /// The literal a value is, through a local holding one (`x = x`).
    fn literal_choice(&self, v: &SyntaxNode) -> Option<Choice> {
        let v = if v.kind() == NAME_EXPR
            && let Some(Target::Decl(d)) = v.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target)
        {
            self.decl_stat(d)?.children().find(|c| c.kind() == EXPR_LIST)?.first_child()?
        } else {
            v.clone()
        };
        if v.kind() != LITERAL_EXPR {
            return None;
        }
        let t = v.first_token()?;
        Some(match t.kind() {
            STRING => Choice::Str(crate::util::lua_string(t.text())),
            _ => Choice::Code(t.text().to_string()),
        })
    }

    /// Aliases replaced by what they stand for, members too (`A|B`).
    /// Aliases expanded for a view, as LuaLS does: the declared alias resolves
    /// to its value, whose aliases expand once more; an alias met again
    /// inside itself stays a name, or leaves a union (`---@alias A 'x' | A`).
    fn view_aliases(&self, t: &T) -> T {
        let alias = |n: &str| self.aliases.get(n).filter(|a| !matches!(a, T::Generic(g, _) if g == OPAQUE_ENUM)).cloned();
        match t {
            T::Name(n) if let Some(a) = alias(n) => {
                let mut stack = Vec::new();
                let out = self.view_aliases_in(&a, &mut stack, 0);
                // A union naming itself: its own name leaves too.
                match out {
                    T::Union(ps) => union(ps.into_iter().filter(|p| !matches!(p, T::Name(m) if m == n)).collect()),
                    x => x,
                }
            }
            t => self.view_aliases_in(t, &mut Vec::new(), 0),
        }
    }

    fn view_aliases_in(&self, t: &T, stack: &mut Vec<String>, depth: usize) -> T {
        if depth > 8 {
            return t.clone();
        }
        match t {
            T::Name(n) => match self.aliases.get(n) {
                Some(a) if !stack.contains(n) && !matches!(a, T::Generic(g, _) if g == OPAQUE_ENUM) => {
                    stack.push(n.clone());
                    let out = self.view_aliases_in(&a.clone(), stack, depth + 1);
                    stack.pop();
                    out
                }
                _ => t.clone(),
            },
            T::Union(ps) => {
                let mut out = Vec::new();
                for p in ps {
                    if matches!(p, T::Name(m) if stack.contains(m)) {
                        continue;
                    }
                    match self.view_aliases_in(p, stack, depth + 1) {
                        T::Union(inner) => out.extend(inner),
                        x => out.push(x),
                    }
                }
                T::Union(out)
            }
            T::Optional(inner) => T::Optional(Box::new(self.view_aliases_in(inner, stack, depth + 1))),
            // `---@alias xxx xxx[]`, `---@alias f fun(x: f)`: the name inside expands once.
            T::Array(e) if matches!(&**e, T::Name(m) if self.aliases.contains_key(m)) => T::Array(Box::new(self.view_aliases_in(e, stack, depth + 1))),
            T::Fun(f) if f.params.iter().any(|p| matches!(&p.ty, Some(T::Name(m)) if self.aliases.get(m).is_some_and(|a| matches!(a, T::Fun(_) | T::Array(_))))) => {
                let mut f = (**f).clone();
                for p in &mut f.params {
                    if let Some(ty @ T::Name(_)) = &p.ty {
                        p.ty = Some(self.view_aliases_in(&ty.clone(), stack, depth + 1));
                    }
                }
                T::Fun(Box::new(f))
            }
            t => t.clone(),
        }
    }

    fn expand_aliases(&self, t: &T, depth: usize) -> T {
        if depth > 8 {
            return t.clone();
        }
        match t {
            T::Name(n) => match self.aliases.get(n) {
                Some(a) if !matches!(a, T::Generic(g, _) if g == OPAQUE_ENUM) => self.expand_aliases(a, depth + 1),
                _ => t.clone(),
            },
            T::Union(ps) => {
                let mut out = Vec::new();
                for p in ps {
                    match self.expand_aliases(p, depth + 1) {
                        T::Union(inner) => out.extend(inner),
                        x => out.push(x),
                    }
                }
                T::Union(out)
            }
            T::Optional(inner) => T::Optional(Box::new(self.expand_aliases(inner, depth + 1))),
            t => t.clone(),
        }
    }

    fn class_members(&self) -> &HashMap<String, HashMap<String, Vec<SyntaxNode>>> {
        self.class_members.get_or_init(|| {
            let mut out: HashMap<String, HashMap<String, Vec<SyntaxNode>>> = HashMap::default();
            // The variables: a local's declaration, a global's name, or a field
            // of one (`self.Functions = {}`), by `var_path`. A global another
            // file binds to a class (`---@class M` / `M = {}` there) is that
            // class's table here too: `function M:f()` of this file is M's.
            let mut vars: HashMap<String, String> = HashMap::default();
            for (g, t) in &self.ext_globals {
                if let T::Name(c) = t
                    && (self.ext_classes.contains_key(c) || self.classes.contains_key(c))
                {
                    vars.insert(g.clone(), c.clone());
                }
            }
            if vars.is_empty() && !self.text.contains("@class") {
                return out;
            }
            for st in self.root.descendants().filter(|n| matches!(n.kind(), LOCAL_STAT | ASSIGN_STAT)) {
                let Some(class) = class_tag(self.text, &st) else { continue };
                match st.kind() {
                    LOCAL_STAT => {
                        let Some(t) = st.children().find(|c| c.kind() == LOCAL_NAME).and_then(|n| n.first_token()) else { continue };
                        let Some(d) = self.decl_at(t.text_range()) else { continue };
                        vars.insert(format!("#{d}"), class.clone());
                    }
                    _ => {
                        let Some(v) = st.children().find(|c| c.kind() == VAR_LIST).and_then(|l| l.first_child()) else { continue };
                        let Some(path) = self.var_path(&v) else { continue };
                        vars.insert(path, class.clone());
                    }
                }
                // `---@class A local m = { x = 1 }`.
                if let Some(table) = st.children().find(|c| c.kind() == EXPR_LIST).and_then(|l| l.first_child()).filter(|t| t.kind() == TABLE_EXPR) {
                    for f in table.children().filter(|f| f.kind() == FIELD_NAMED) {
                        let (Some(k), Some(v)) = (f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME), f.first_child()) else { continue };
                        out.entry(class.clone()).or_default().entry(k.text().to_string()).or_default().push(v);
                    }
                }
            }
            if vars.is_empty() {
                return out;
            }
            for n in self.root.descendants() {
                match n.kind() {
                    ASSIGN_STAT => {
                        let targets: Vec<SyntaxNode> = n.children().find(|c| c.kind() == VAR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                        let values: Vec<SyntaxNode> = n.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
                        for (i, var) in targets.iter().enumerate() {
                            let (Some(object), Some(field)) = (var.first_child(), crate::lint::field_name(var)) else { continue };
                            let Some(class) = self.var_path(&object).and_then(|p| vars.get(&p)) else { continue };
                            let Some(v) = values.get(i) else { continue };
                            out.entry(class.clone()).or_default().entry(field.text().to_string()).or_default().push(v.clone());
                        }
                    }
                    FUNC_NAME => {
                        let parts: Vec<SyntaxToken> = n.children_with_tokens().filter_map(|x| x.into_token()).filter(|t| t.kind() == NAME).collect();
                        if let [root, middle @ .., field] = parts.as_slice()
                            && let Some(path) = self.root_path(root)
                            && let Some(class) = vars.get(&middle.iter().fold(path, |p, m| format!("{p}.{}", m.text())))
                        {
                            out.entry(class.clone()).or_default().entry(field.text().to_string()).or_default().push(n.clone());
                        }
                    }
                    _ => {}
                }
            }
            out
        })
    }

    /// A variable a `---@class` may be put on, as `class_members` keys it: a
    /// local (`#<decl>`), a global's name, and `.field`s after either
    /// (`self.Functions`).
    fn var_path(&self, e: &SyntaxNode) -> Option<String> {
        match e.kind() {
            NAME_EXPR => self.root_path(&e.first_token()?),
            INDEX_EXPR => Some(format!("{}.{}", self.var_path(&e.first_child()?)?, crate::lint::field_name(e)?.text())),
            _ => None,
        }
    }

    fn root_path(&self, t: &SyntaxToken) -> Option<String> {
        match self.ref_at(t.text_range())?.target {
            Target::Decl(d) => Some(format!("#{d}")),
            Target::Global => Some(t.text().to_string()),
        }
    }

    /// `obj.f` where `f` is a function written on the variable of `obj`'s class
    /// or a parent's (`function Parent.f()`, `Parent.f = function() end`).
    fn member_body(&self, e: &SyntaxNode) -> Option<SyntaxNode> {
        let object = e.first_child()?;
        let field = crate::lint::field_name(e)?;
        let T::Name(class) = non_nil(self.expr_type(&object)) else { return None };
        let mut todo = vec![class];
        let mut seen = crate::fx::HashSet::default();
        while let Some(c) = todo.pop() {
            if !seen.insert(c.clone()) || seen.len() > 16 {
                continue;
            }
            if let Some(vs) = self.class_members().get(&c).and_then(|m| m.get(field.text()))
                && let [v] = vs.as_slice()
            {
                return self.written_body(v);
            }
            if let Some(def) = self.classes.get(&c) {
                todo.extend(def.parents.iter().cloned());
            }
        }
        None
    }

    /// A function another file writes on a class it declares (`function A.f()`,
    /// `local a = { f = f }` under `---@class A`), as `ext_method_funs` finds it
    /// for a call, else the value it writes there (`A.SELECT = SELECT_POST`):
    /// the member `A["f"]` names.
    fn ext_written_member(&self, class: &str, field: &str) -> Option<T> {
        if self.classes.contains_key(class) || !self.ext_classes.contains_key(class) {
            return None;
        }
        let funs = self.class_method.and_then(|lookup| lookup(class, field, false)).unwrap_or_default();
        let mut types: Vec<T> = funs.into_iter().map(|f| T::Fun(Box::new(f))).collect();
        match types.len() {
            0 => self.class_field.and_then(|lookup| lookup(class, field)),
            1 => types.pop(),
            _ => Some(T::Union(types)),
        }
    }

    /// The type of a field written on a class's variable (`function A.f()`,
    /// `A.x = 1`): the union of what is written.
    fn written_member(&self, class: &str, field: &str) -> Option<T> {
        let values = self.class_members().get(class)?.get(field)?;
        // The constructor's value wins, then a write under `---@type`, then the rest.
        let ctor: Vec<&SyntaxNode> = values.iter().filter(|v| v.parent().is_some_and(|p| p.kind() == FIELD_NAMED)).collect();
        if !ctor.is_empty() {
            return Some(union(ctor.iter().map(|v| self.expr_type(v)).collect()));
        }
        // `---@class B` on the write (`self.Functions = {}`) types it as `B`;
        // a `.tlua` cast (`self.list = {} as T`) as `T`.
        let typed: Vec<T> = values
            .iter()
            .filter_map(|v| {
                if v.kind() == CAST_EXPR {
                    return Some(self.expr_type(v));
                }
                let st = v.parent()?.parent().filter(|s| s.kind() == ASSIGN_STAT)?;
                match crate::luacats::own(&stat_tags(self.text, &st))? {
                    crate::luacats::Own::Type(tys) => tys.first().cloned(),
                    crate::luacats::Own::Class(c) => Some(name(c)),
                }
            })
            .collect();
        if !typed.is_empty() {
            return Some(union(typed));
        }
        let types: Vec<T> = values
            .iter()
            .map(|v| if v.kind() == FUNC_NAME { self.function_name_type(v) } else { self.expr_type(v) })
            .filter(|t| !is(t, "nil"))
            .collect();
        (!types.is_empty()).then(|| union(types))
    }

    fn file_functions(&self) -> &HashMap<String, SyntaxNode> {
        self.functions.get_or_init(|| {
            let mut out = HashMap::default();
            for s in self.root.descendants().filter(|s| s.kind() == FUNCTION_STAT) {
                let (Some(fname), Some(body)) = (s.children().find(|c| c.kind() == FUNC_NAME), s.children().find(|c| c.kind() == FUNC_BODY)) else { continue };
                let key: String = self.text[fname.text_range()].split_whitespace().collect::<String>().replace(':', ".");
                out.entry(key).or_insert(body);
            }
            out
        })
    }

    /// The statement declaring a local.
    /// `true` / `false`, or a local given one of them and never written again.
    fn bool_const(&self, e: &SyntaxNode) -> Option<bool> {
        let lit = |v: &SyntaxNode| match v.first_token().filter(|_| v.kind() == LITERAL_EXPR).map(|t| t.kind()) {
            Some(TRUE_KW) => Some(true),
            Some(FALSE_KW) => Some(false),
            _ => None,
        };
        match e.kind() {
            LITERAL_EXPR => lit(e),
            PAREN_EXPR => self.bool_const(&e.first_child()?),
            NAME_EXPR => {
                let Target::Decl(d) = self.ref_at(e.first_token()?.text_range())?.target else { return None };
                if self.names.refs.iter().any(|r| r.target == Target::Decl(d) && r.access == Access::Write) {
                    return None;
                }
                let stat = self.decl_stat(d).filter(|s| s.kind() == LOCAL_STAT)?;
                let range = self.names.decls[d].range;
                let i = stat.children().filter(|c| c.kind() == LOCAL_NAME).position(|n| n.text_range().contains_range(range))?;
                lit(&stat.children().find(|c| c.kind() == EXPR_LIST)?.children().nth(i)?)
            }
            _ => None,
        }
    }

    /// A local given a literal and never written again: that literal (`'x'`).
    fn const_literal(&self, e: &SyntaxNode) -> Option<T> {
        if e.kind() != NAME_EXPR {
            return None;
        }
        let Target::Decl(d) = self.ref_at(e.first_token()?.text_range())?.target else { return None };
        if self.names.refs.iter().any(|r| r.target == Target::Decl(d) && r.access == Access::Write) {
            return None;
        }
        let v = first_value_of(self, d)?;
        literal_type(&v)
    }

    fn decl_stat(&self, d: usize) -> Option<SyntaxNode> {
        // Finding the token walks the tree from the top, linear in a long block.
        if let Some(known) = self.decl_stats.borrow().get(&d) {
            return known.clone();
        }
        let decl = &self.names.decls[d];
        let tok = crate::util::token_at(&self.root, decl.range.start());
        let st = tok.and_then(|t| t.parent_ancestors().find(|a| matches!(a.kind(), LOCAL_STAT | LOCAL_FUNCTION_STAT)));
        self.decl_stats.borrow_mut().insert(d, st.clone());
        st
    }

    fn body_info(&self, body: &SyntaxNode) -> Callee {
        let holder = body.parent();
        let stat = holder.as_ref().and_then(|h| match h.kind() {
            FUNCTION_STAT | LOCAL_FUNCTION_STAT => Some(h.clone()),
            // `{ f = function() end }` with the doc above the field.
            FUNCTION_EXPR if h.parent().is_some_and(|f| f.kind() == FIELD_NAMED) => h.parent(),
            FUNCTION_EXPR => h.ancestors().find(|a| matches!(a.kind(), LOCAL_STAT | ASSIGN_STAT)),
            _ => None,
        });
        let tags = crate::tlua::with_body(stat.as_ref().map(|s| stat_tags(self.text, s)).unwrap_or_default(), body);
        let params: Vec<Option<T>> = body
            .children()
            .find(|c| c.kind() == PARAM_LIST)
            .map(|l| {
                l.children()
                    .filter(|p| p.kind() == PARAM)
                    .map(|p| {
                        let n = p.first_token().map(|t| t.text().to_string()).unwrap_or_default();
                        // `---@param x? T`: takes nil too (and an argument's nil
                        // does not bind a generic `T`).
                        let optional = tags.iter().any(|t| matches!(t, Tag::Param { name, optional: true, ty: Some(_), .. } if *name == n));
                        if optional {
                            return param_doc_type(&tags, &n).map(|t| T::Optional(Box::new(t)));
                        }
                        // `...` under `---@vararg T`.
                        param_doc_type(&tags, &n).or_else(|| {
                            (n == "...").then(|| tags.iter().find_map(|t| match t {
                                Tag::Vararg(ty) => Some(ty.clone()),
                                _ => None,
                            }))?
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let colon = holder.as_ref().filter(|h| h.kind() == FUNCTION_STAT).is_some_and(|_| !self.dot_defined(body));
        let self_param = colon.then(|| {
            tags.iter().find_map(|t| match t {
                Tag::Param { name: pn, ty: Some(ty), .. } if pn == "self" => Some(ty.clone()),
                _ => None,
            })
        });
        Callee { params, rets: self.body_returns(body), generics: generics(&tags), self_param }
    }

    /// The returns of a call with these arguments: generics bound from the
    /// arguments' types.
    fn apply(&self, info: &Callee, args: &[SyntaxNode]) -> Vec<T> {
        self.bound_returns(info, args, true)
    }

    /// The returns with the generics the arguments bind; `shown` writes the
    /// unbound ones as LuaLS shows them, else they keep their names for a later
    /// binding (an iterator's state).
    fn bound_returns(&self, info: &Callee, args: &[SyntaxNode], shown: bool) -> Vec<T> {
        if info.generics.is_empty() {
            return info.rets.clone();
        }
        let mut map = HashMap::default();
        let mut callbacks = Vec::new();
        for (i, a) in args.iter().enumerate() {
            if let Some(Some(p)) = info.params.get(i) {
                let p = self.generic_alias(p).unwrap_or_else(|| p.clone());
                if a.kind() == FUNCTION_EXPR && matches!(non_nil(p.clone()), T::Fun(_)) {
                    callbacks.push((p, a));
                    continue;
                }
                // `{1, 2}` for a `table<K, V>`: its key and value types.
                if a.kind() == TABLE_EXPR
                    && let T::Generic(n, kv) = non_nil(p.clone())
                    && n == "table"
                    && let [k, v] = kv.as_slice()
                {
                    let (keys, vals) = self.constructor_kv(a);
                    bind(k, &keys, &info.generics, &mut map);
                    bind(v, &vals, &info.generics, &mut map);
                    continue;
                }
                // `` `T` `` given `'A'`: the type named by the string (`prefix.A`
                // for ``prefix.`T` ``).
                if let T::Code(c) = non_nil(p.clone())
                    && a.kind() == LITERAL_EXPR
                    && let Some(t) = a.first_token().filter(|t| t.kind() == STRING)
                {
                    let (prefix, g) = c.rsplit_once('`').unwrap_or(("", c.as_str()));
                    if info.generics.iter().any(|x| x == g) {
                        map.entry(g.to_string()).or_insert_with(|| name(&format!("{prefix}{}", crate::util::lua_string(t.text()))));
                    }
                    continue;
                }
                bind(&p, &self.bound_arg_type(a), &info.generics, &mut map);
            }
        }
        // A function given for a `fun(x: T): U`: its documented parameters and
        // what its body returns bind `T` and `U` (after the other arguments,
        // which type its parameters).
        for (p, a) in callbacks {
            if let T::Fun(pf) = non_nil(p)
                && let Some(body) = a.children().find(|c| c.kind() == FUNC_BODY)
            {
                let toks: Vec<SyntaxToken> = body
                    .children()
                    .filter(|c| c.kind() == PARAM_LIST)
                    .flat_map(|l| l.children().filter(|p| p.kind() == PARAM).filter_map(|p| p.first_token()).collect::<Vec<_>>())
                    .collect();
                for (pp, tok) in pf.params.iter().zip(&toks) {
                    if let Some(pt) = &pp.ty
                        && tok.kind() == NAME
                    {
                        bind(pt, &self.param_type(tok), &info.generics, &mut map);
                    }
                }
                let rets = self.body_returns(&body);
                for (pr, r) in pf.rets.iter().zip(&rets) {
                    bind(&pr.ty, r, &info.generics, &mut map);
                }
            }
        }
        if !shown {
            let open: Vec<String> = info.generics.iter().filter(|g| map.contains_key(*g)).cloned().collect();
            return info.rets.iter().map(|t| subst(t, &map, &open, true)).collect();
        }
        info.rets
            .iter()
            .map(|t| {
                let r = subst(t, &map, &info.generics, true);
                // `---@return list<T>` with `---@class list<T>: {[integer]: T}`:
                // LuaLS's resolved sign carries the parent table too.
                if let T::Generic(c, args) = &r
                    && matches!(t, T::Generic(..))
                    && let Some(def) = self.class_def(c)
                    && let Some(table) = def.parent_types.iter().find(|p| matches!(p, T::Table(_)))
                {
                    let cmap: HashMap<String, T> = def.generics.iter().cloned().zip(args.iter().cloned()).collect();
                    return union(vec![r.clone(), subst(table, &cmap, &def.generics, false)]);
                }
                r
            })
            .collect()
    }

    /// What a value written into the table `same` names adds to it: nothing
    /// for one read from it (`t[new] = t[old]`, a local holding only that),
    /// the rest of `t[k] or v` (get-or-create: `local e = t[k] or {}`, later
    /// `t[k] = e`), else the whole value.
    fn added_value(&self, v: &SyntaxNode, same: &dyn Fn(&TextRange) -> bool, depth: u8) -> Added {
        if depth > 4 {
            return Added::Whole;
        }
        match v.kind() {
            INDEX_EXPR if v.first_child().filter(|o| o.kind() == NAME_EXPR).and_then(|o| o.first_token()).is_some_and(|t| same(&t.text_range())) => Added::Own,
            PAREN_EXPR => v.first_child().map_or(Added::Whole, |c| self.added_value(&c, same, depth + 1)),
            BINARY_EXPR if has_op(v, &[OR_KW]) => {
                let [l, r] = v.children().collect::<Vec<_>>().try_into().unwrap_or_else(|_| [v.clone(), v.clone()]);
                match (self.added_value(&l, same, depth + 1), self.added_value(&r, same, depth + 1)) {
                    (Added::Own, Added::Own) => Added::Own,
                    (Added::Own, Added::Whole) => Added::Part(self.expr_type(&r)),
                    (Added::Own, part) => part,
                    _ => Added::Whole,
                }
            }
            NAME_EXPR => {
                let Some(Target::Decl(d)) = v.first_token().and_then(|t| self.ref_at(t.text_range())).map(|r| r.target) else { return Added::Whole };
                // A local set again (`=`, `+=`) may hold anything by the write.
                if self.written_decls().contains(&d) {
                    return Added::Whole;
                }
                match self.local_value(v).map(|l| self.added_value(&l, same, depth + 1)) {
                    Some(Added::Whole) | None => Added::Whole,
                    Some(a) => a,
                }
            }
            _ => Added::Whole,
        }
    }

    /// `k` is the key of a `pairs` / `next` loop over the table `same` names (`for k in pairs(t)`,
    /// `for k in next, t`): a key the table already has.
    fn own_loop_key(&self, k: &SyntaxNode, same: &dyn Fn(&TextRange) -> bool) -> bool {
        let Some(Target::Decl(d)) = k.first_token().filter(|_| k.kind() == NAME_EXPR).and_then(|t| self.ref_at(t.text_range())).map(|r| r.target) else {
            return false;
        };
        let Some(tok) = crate::util::token_at(&self.root, self.names.decls[d].range.start()) else { return false };
        let Some(stat) = tok.parent().filter(|p| p.kind() == GENERIC_FOR_STAT) else { return false };
        let first = stat.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME);
        if first.as_ref() != Some(&tok) {
            return false;
        }
        let exprs: Vec<SyntaxNode> = stat.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
        // Only `pairs` and `next` give the keys it has; another iterator may make new ones.
        let iterator = |f: &SyntaxNode| matches!(self.builtin(f).as_ref(), "pairs" | "next");
        let table = match exprs.as_slice() {
            [call] if call.kind() == CALL_EXPR && call.first_child().is_some_and(|f| iterator(&f)) => call.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.first_child()),
            [f, t, ..] if iterator(f) => Some(t.clone()),
            _ => None,
        };
        table.filter(|t| t.kind() == NAME_EXPR).and_then(|t| t.first_token()).is_some_and(|t| same(&t.text_range()))
    }

    /// `t[k]` on a table constructor with a key the code computes: the values
    /// of its string keys (named and `['x'] =` fields) for a `string` key, of
    /// the named ones for literal keys (`k: 'a'|'b'`), every value for an
    /// `any` key, as LuaLS. None for any other key (one of unknown type
    /// too: `local k` with no value), or when no field fits.
    /// `writes` are the file's later writes into the table (`table_writes`).
    fn keyed_values(&self, ctor: &SyntaxNode, writes: &TableWrites, k: &T) -> Option<T> {
        let open = mentions_any(k);
        let members = members_of(&non_nil(k.clone()));
        let lits: Vec<&str> = members.iter().filter_map(|m| if let T::Str(s, _) = m { Some(s.as_str()) } else { None }).collect();
        if !open && !members.iter().all(|m| is(m, "string") || matches!(m, T::Str(..))) {
            return None;
        }
        let only_lits = !open && lits.len() == members.len();
        let mut vals = Vec::new();
        for f in ctor.children() {
            let Some(v) = f.children().last() else { continue };
            let field = match f.kind() {
                FIELD_NAMED => f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).map(|t| t.text().to_string()),
                FIELD_INDEXED => f.first_child().and_then(|k2| crate::util::unquote(&self.text[k2.text_range()]).map(str::to_string)),
                FIELD_POS => None,
                _ => continue,
            };
            let take = match &field {
                Some(n) => open || !only_lits || lits.contains(&n.as_str()),
                None => open,
            };
            if take {
                vals.push(field_doc_type(self.text, &f).unwrap_or_else(|| self.expr_type(&v)));
            }
        }
        for (wk, v) in writes {
            let take = match wk {
                Some(Key::Name(n)) => open || !only_lits || lits.contains(&n.as_str()),
                // A number key only for an `any` read; a computed one may be any name.
                Some(Key::Index(w)) => open || numeric(w).is_none(),
                None => true,
            };
            if take {
                vals.push(v.clone());
            }
        }
        (!vals.is_empty()).then(|| union(vals))
    }

    /// The key and value types of a table constructor's fields (`nil` for `{}`).
    fn constructor_kv(&self, ctor: &SyntaxNode) -> (T, T) {
        let mut keys = Vec::new();
        let mut vals = Vec::new();
        for f in ctor.children() {
            let Some(v) = f.children().last() else { continue };
            match f.kind() {
                FIELD_POS => keys.push(name("integer")),
                FIELD_NAMED => keys.push(name("string")),
                FIELD_INDEXED => keys.push(f.first_child().map_or_else(unknown, |k| widen(&self.expr_type(&k)))),
                _ => continue,
            }
            vals.push(self.expr_type(&v));
        }
        if keys.is_empty() {
            return (name("nil"), name("nil"));
        }
        (union(keys), union(vals))
    }

    /// `Callback<string>` of `---@alias Callback<T> fun(): T`: `fun(): string`.
    fn generic_alias(&self, t: &T) -> Option<T> {
        let T::Generic(n, args) = t else { return None };
        let gens = self.alias_generics.get(n)?;
        let body = self.aliases.get(n)?;
        let map: HashMap<String, T> = gens.iter().cloned().zip(args.iter().cloned()).collect();
        Some(subst(body, &map, gens, false))
    }

    /// The function body a name or expression refers to, in this file.
    /// Whether what a call returns comes from a doc (`---@return`, the
    /// library, another file's documented function, a `fun()` type), not from
    /// the body of an undocumented function of this file.
    fn documented_call(&self, call: &SyntaxNode) -> bool {
        let Some(callee) = call.first_child() else { return false };
        let body = if call.kind() == METHOD_CALL_EXPR {
            crate::api::method_name(call).and_then(|m| self.method_body(&callee, m.text()))
        } else {
            self.function_body(&callee)
        };
        let Some(body) = body else { return true };
        // The statement the function's doc sits on: `function f()`, `local
        // function f()`, `local f = function()`, `t.f = function()`.
        let stat = body.ancestors().skip(1).find(|a| matches!(a.kind(), FUNCTION_STAT | LOCAL_FUNCTION_STAT | LOCAL_STAT | ASSIGN_STAT | FIELD_NAMED));
        stat.is_some_and(|st| stat_tags(self.text, &st).iter().any(|t| matches!(t, Tag::Return { .. })))
    }

    fn function_body(&self, e: &SyntaxNode) -> Option<SyntaxNode> {
        match e.kind() {
            FUNCTION_EXPR => e.children().find(|c| c.kind() == FUNC_BODY),
            PAREN_EXPR | NON_NULL_EXPR | SATISFIES_EXPR => self.function_body(&e.first_child()?),
            NAME_EXPR => {
                let tok = e.first_token()?;
                match self.ref_at(tok.text_range())?.target {
                    Target::Decl(d) => {
                        let decl = &self.names.decls[d];
                        let dt = crate::util::token_at(&self.root, decl.range.start())?;
                        match decl.kind {
                            // `local function f` or a `.tlua` `export function f`.
                            DeclKind::LocalFunction => dt
                                .parent_ancestors()
                                .find(|a| matches!(a.kind(), LOCAL_FUNCTION_STAT | FUNCTION_STAT))?
                                .children()
                                .find(|c| c.kind() == FUNC_BODY),
                            DeclKind::Local => {
                                let f = decl.function?;
                                let fe = self.root.covering_element(f);
                                let fe = fe.as_node()?.ancestors().find(|a| a.kind() == FUNCTION_EXPR)?;
                                fe.children().find(|c| c.kind() == FUNC_BODY)
                            }
                            _ => None,
                        }
                    }
                    // `function n()` in the file.
                    Target::Global => self.file_functions().get(tok.text()).cloned(),
                }
            }
            // `C.f(...)` on `function C.f()` / `function C:f()` of this file.
            INDEX_EXPR => {
                let key: String = self.text[e.text_range()].split_whitespace().collect();
                self.file_functions().get(&key).cloned().or_else(|| self.member_body(e)).or_else(|| self.local_member_body(e))
            }
            _ => None,
        }
    }

    /// `t.f` on a local table never assigned again, whose only write of `f`
    /// is a function: in its constructor (`local t = { f = function() end }`)
    /// or `t.f = function() end`.
    fn local_member_body(&self, e: &SyntaxNode) -> Option<SyntaxNode> {
        let object = e.first_child().filter(|o| o.kind() == NAME_EXPR)?;
        let field = crate::lint::field_name(e)?;
        let Target::Decl(d) = self.ref_at(object.first_token()?.text_range())?.target else { return None };
        if self.names.refs.iter().any(|r| r.target == Target::Decl(d) && r.access == Access::Write) {
            return None;
        }
        let mut values: Vec<Option<SyntaxNode>> = Vec::new();
        if let Some(table) = self.local_value(&object).filter(|t| t.kind() == TABLE_EXPR) {
            for f in table.children().filter(|f| f.kind() == FIELD_NAMED) {
                if f.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME).is_some_and(|n| n.text() == field.text()) {
                    values.push(f.children().last());
                }
            }
        }
        for r in self.names.refs.iter().filter(|r| r.target == Target::Decl(d)) {
            let Some(var) = crate::util::token_at(&self.root, r.range.start()).and_then(|t| t.parent()).and_then(|n| n.parent()) else { continue };
            if var.kind() != INDEX_EXPR || var.parent().is_none_or(|l| l.kind() != VAR_LIST) || crate::lint::field_name(&var).is_none_or(|f| f.text() != field.text()) {
                continue;
            }
            let i = var.parent().and_then(|l| l.children().position(|c| c == var)).unwrap_or(0);
            values.push(var.parent().and_then(|l| l.parent()).and_then(|s| s.children().find(|c| c.kind() == EXPR_LIST)).and_then(|l| l.children().nth(i)));
        }
        match values.as_slice() {
            [Some(f)] if f.kind() == FUNCTION_EXPR => f.children().find(|c| c.kind() == FUNC_BODY),
            // `{ f = f }` with `local function f`.
            [Some(f)] if f.kind() == NAME_EXPR => self.function_body(f),
            _ => None,
        }
    }

    /// A function's `---@return` types, else the union of its `return`
    /// statements by position.
    fn body_returns(&self, body: &SyntaxNode) -> Vec<T> {
        let key = body.text_range();
        if let Some(known) = self.bodies.borrow().get(&key) {
            if known.is_none() {
                self.met_open(&MemoKey::Body(key));
            }
            return known.clone().unwrap_or_else(|| vec![unknown()]);
        }
        self.bodies.borrow_mut().insert(key, None);
        let (k, saved) = self.open_memo(MemoKey::Body(key));
        let d = self.depth.get();
        let t = if d >= MAX_DEPTH {
            self.guess();
            vec![unknown()]
        } else {
            self.depth.set(d + 1);
            let t = self.body_returns_inner(body);
            self.depth.set(d);
            t
        };
        if self.exhausted.get() {
            self.bodies.borrow_mut().remove(&key);
        } else {
            self.bodies.borrow_mut().insert(key, Some(t.clone()));
        }
        self.close_memo(&MemoKey::Body(key), k, saved);
        t
    }

    fn body_returns_inner(&self, body: &SyntaxNode) -> Vec<T> {
        let holder = body.parent();
        let stat = holder.as_ref().and_then(|h| match h.kind() {
            FUNCTION_STAT | LOCAL_FUNCTION_STAT => Some(h.clone()),
            // `{ f = function() end }` with the doc above the field.
            FUNCTION_EXPR if h.parent().is_some_and(|f| f.kind() == FIELD_NAMED) => h.parent(),
            FUNCTION_EXPR => h.ancestors().find(|a| matches!(a.kind(), LOCAL_STAT | ASSIGN_STAT)),
            _ => None,
        });
        if let Some(stat) = stat {
            let rets: Vec<T> = stat_tags(self.text, &stat)
                .into_iter()
                .filter_map(|t| match t {
                    Tag::Return { rets, .. } => Some(rets),
                    _ => None,
                })
                .flatten()
                .map(|r| if matches!(r.ty, T::Dots) { unknown() } else { r.ty })
                .collect();
            if !rets.is_empty() {
                return rets;
            }
        }
        let mut cols: Vec<Vec<T>> = Vec::new();
        let mut empties: Vec<bool> = Vec::new();
        let mut returns = 0;
        for r in body.descendants().filter(|n| n.kind() == RETURN_STAT) {
            // Only the function's own returns.
            if r.ancestors().find(|a| a.kind() == FUNC_BODY).as_ref() != Some(body) {
                continue;
            }
            returns += 1;
            // `---@type A` above `return {}`.
            if let Some(Tag::Type { tys }) = stat_tags(self.text, &r).into_iter().find(|t| matches!(t, Tag::Type { .. })) {
                for (i, t) in tys.into_iter().enumerate() {
                    if cols.len() <= i {
                        cols.push(if returns > 1 { vec![name("nil")] } else { Vec::new() });
                    }
                    cols[i].push(t);
                }
                continue;
            }
            let values: Vec<SyntaxNode> = r.children().find(|c| c.kind() == EXPR_LIST).map(|l| l.children().collect()).unwrap_or_default();
            let last = values.last().map(crate::util::erased_inner);
            let n = match last.as_ref().map(|v| v.kind()) {
                Some(CALL_EXPR | METHOD_CALL_EXPR) => values.len() - 1 + last.as_ref().map_or(0, |v| self.call_returns(v).len()).max(1),
                _ => values.len(),
            };
            for i in 0..n.max(cols.len()) {
                if cols.len() <= i {
                    // Earlier returns gave nothing here.
                    cols.push(if returns > 1 { vec![name("nil")] } else { Vec::new() });
                }
                // An undefined global adds nothing (LuaLS: an empty node), but
                // `unknown` when nothing else but nil comes back.
                if values.get(i).is_some_and(|v| self.empty_value(v)) {
                    if empties.len() <= i {
                        empties.resize(i + 1, false);
                    }
                    empties[i] = true;
                    continue;
                }
                let t = if i < n { self.value_at(&values, i) } else { name("nil") };
                cols[i].push(t);
            }
        }
        for (i, col) in cols.iter_mut().enumerate() {
            if empties.get(i) == Some(&true) && col.iter().all(|t| is(t, "nil")) {
                col.insert(0, unknown());
            }
        }
        cols.into_iter().map(union).collect()
    }
}

fn fun_rets(f: &FunType) -> Vec<T> {
    f.rets.iter().map(|r| if matches!(r.ty, T::Dots) { unknown() } else { r.ty.clone() }).collect()
}

/// Type names in `t` that are neither builtin nor a known class or alias:
/// generics of a `fun` type without `---@generic`.
fn open_names(t: &T, out: &mut Vec<String>, inf: &Infer) {
    match t {
        T::Name(n) => {
            let builtin = matches!(n.as_str(), "nil" | "any" | "unknown" | "boolean" | "number" | "integer" | "string" | "table" | "function" | "thread" | "userdata");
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
const BASIC: &[&str] = &["nil", "boolean", "number", "integer", "string", "table", "function", "thread", "userdata", "lightuserdata"];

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
        T::Name(n) if matches!(n.as_str(), "string" | "number" | "integer" | "boolean" | "table" | "function" | "nil" | "thread" | "userdata") => Some(n),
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
    names.decls[d].kind == DeclKind::Local && !names.refs.iter().any(|r| r.target == Target::Decl(d) && r.access == Access::Write)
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
    if !key.replace("[GetCurrentResourceName()]", "").chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '[' | ']' | '\'' | '"' | '-')) || key.is_empty() {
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
    let f = call.children().find(|c| c.kind() == ARG_LIST)?.first_child().filter(|f| matches!(f.kind(), NAME_EXPR | INDEX_EXPR))?;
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
        T::Fun(f) => Some(Callee { params: f.params.iter().map(fun_param_type).collect(), rets: fun_rets(f), generics: Vec::new(), self_param: None }),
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
    has_op(op, &[PLUS, MINUS, STAR, SLASH, SLASH2, PERCENT, CARET, AMP, TILDE, PIPE, SHL, SHR, DOT2, LT, LTEQ, GT, GTEQ, HASH])
}

/// A binary expression whose operator is one of `ops`.
fn has_op(e: &SyntaxNode, ops: &[cfx_lua_syntax::SyntaxKind]) -> bool {
    e.children_with_tokens().filter_map(|x| x.into_token()).any(|t| ops.contains(&t.kind()))
}

#[cfg(test)]
mod tests {
    fn ty(t: &str) -> String {
        let o = t.find("<?").unwrap();
        let text = t.replacen("<?", "", 1).replacen("?>", "", 1);
        let p = crate::parse(&text);
        let n = crate::names(&p, &text);
        super::type_at(&p, &n, &text, crate::TextSize::from(o as u32)).unwrap_or_default()
    }

    /// `ty`, with `globals` written by no other file (as a workspace tells).
    fn ty_own(t: &str, globals: &[&str]) -> String {
        let o = t.find("<?").unwrap();
        let text = t.replacen("<?", "", 1).replacen("?>", "", 1);
        let p = crate::parse(&text);
        let n = crate::names(&p, &text);
        let mut inf = super::Infer::new(p.syntax(), &n, &text);
        inf.globals_only_here.extend(globals.iter().map(|g| g.to_string()));
        let tok = crate::util::token_at(&p.syntax(), crate::TextSize::from(o as u32)).unwrap();
        inf.token_type(&tok).map(|t| super::infer_view(&t, super::TypeSettings::default().enums_limit)).unwrap_or_default()
    }

    /// Each name's type is the same whichever was asked before it: an
    /// answer worked out while one it read was still being worked out (a
    /// cycle through a local, a function's returns, a local's unseen
    /// writes) is not kept for later reads.
    #[test]
    fn answers_do_not_depend_on_the_order_they_are_asked() {
        let progs = [
            "local mode = Load()\nlocal function current() return mode end\nfunction Load() local prev = current() return 'idle', prev end\nlocal j = current()\nlocal k = mode\n",
            "local mode = 'a'\nlocal function current() return mode end\nlocal function set() mode = 1 end\nlocal function bump() mode = current() end\nlocal j = current()\nprint(set, bump, j)\n",
            "local mode\nlocal function current() return mode end\nlocal function load() mode = current() or 1 end\nmode = 'x'\nlocal j = current()\nprint(load, j)\n",
            "local a = 1\nlocal b = 'x'\nlocal function fa() return b end\nlocal function fb() return a end\nlocal function w1() a = fa() end\nlocal function w2() b = fb() end\nlocal j = fa()\nlocal k = fb()\nprint(w1, w2, j, k)\n",
            "local cfg = {}\nlocal function get() return cfg.v end\nlocal function init() cfg = { v = get() or 2 } end\ncfg = { v = 'a' }\nlocal j = get()\nprint(init, j)\n",
            "local n = 0\nlocal function inc() n = n + 1 end\nlocal function setS() n = 'x' end\nlocal function get() return n end\nlocal j = get()\nprint(inc, setS, j)\n",
        ];
        let mut differ = Vec::new();
        // Strict mode: a closure's read also takes the writes of other
        // functions (`unseen_writes`), another way round to the same local.
        for (text, strict) in progs.iter().flat_map(|t| [(*t, false), (*t, true)]) {
            let p = crate::parse(text);
            let n = crate::names(&p, text);
            let toks: Vec<_> = p.syntax().descendants_with_tokens().filter_map(|x| x.into_token()).filter(|t| t.kind() == cfx_lua_syntax::SyntaxKind::NAME).collect();
            let fresh = |at: &cfx_lua_syntax::SyntaxToken| {
                let inf = super::Infer::new(p.syntax(), &n, text);
                inf.ts_strict.set(strict);
                inf.token_type(at).map(|t| super::infer_view(&t, 10)).unwrap_or_default()
            };
            for a in &toks {
                for bt in &toks {
                    if a == bt { continue; }
                    let inf = super::Infer::new(p.syntax(), &n, text);
                    inf.ts_strict.set(strict);
                    let _ = inf.token_type(a);
                    let after = inf.token_type(bt).map(|t| super::infer_view(&t, 10)).unwrap_or_default();
                    let f = fresh(bt);
                    if after != f {
                        differ.push(format!("{:?} strict {strict} after {}@{:?}: {}@{:?} {after}, alone {f}", &text[..20], a.text(), a.text_range(), bt.text(), bt.text_range()));
                    }
                }
            }
        }
        assert!(differ.is_empty(), "{differ:#?}");
    }

    /// A class-to-interface fit cut by the depth limit is not kept: the same
    /// pair asked near the top is told.
    #[test]
    fn interface_fit_cut_by_depth_is_not_kept() {
        let text = "interface Y { n: number }\n---@class X\n---@field n string\n\n---@class C\n---@field x X\n\ninterface L { x: Y }\n";
        let p = cfx_lua_syntax::parse_tlua(text);
        let n = crate::names(&p, text);
        let ft = super::FileTypes::from_root(p.syntax(), &n, text);
        assert_eq!(ft.inf.cast(&super::name("C"), &super::name("L"), 8), None);
        assert_eq!(ft.inf.cast(&super::name("C"), &super::name("L"), 0), Some(false));
    }

    #[test]
    fn constructor_read_with_a_computed_key() {
        // A string key reads the values its string keys hold, an `any` key
        // (an undocumented parameter) any value, as LuaLS; a literal key only
        // its own field.
        let pre = "local M = { a = 1, b = 'x', ['c'] = true, 9 }\n";
        assert_eq!(ty(&format!("{pre}---@param k string\nlocal function f(k) local <?v?> = M[k] end\n")), "boolean|string|integer");
        assert_eq!(ty(&format!("{pre}local function f(k) local <?v?> = M[k] end\n")), "boolean|string|integer");
        assert_eq!(ty(&format!("{pre}---@param k 'b'|'c'\nlocal function f(k) local <?v?> = M[k] end\n")), "boolean|string");
        // A number key reads only the integer keys, a table with no string key
        // gives nothing to a string key.
        assert_eq!(ty(&format!("{pre}---@param i integer\nlocal function f(i) local <?v?> = M[i] end\n")), "integer");
        assert_eq!(ty("local L = { 1, 2 }\n---@param k string\nlocal function f(k) local <?v?> = L[k] end\n"), "unknown");
    }

    #[test]
    fn inline_literal_list_gives_its_strings() {
        // A list written in the loop cannot change: each value is one of its
        // strings, and a read with it takes only those fields. A list a local
        // holds may be added to, so it gives `string`.
        assert_eq!(ty("for _, g in ipairs({ 'day', 'night' }) do local <?x?> = g end\n"), "'day'|'night'");
        assert_eq!(ty("local L = { 'a', 'b' }\nfor _, g in ipairs(L) do local <?x?> = g end\n"), "string");
        let src = "local M = { enabled = false, day = {}, night = {} }\nfor _, g in ipairs({ 'day', 'night' }) do local <?x?> = M[g] end\n";
        assert_eq!(ty(src), "table");
    }

    #[test]
    fn global_constructor_of_the_file_is_read_as_a_local_one() {
        // A global the file sets once to a constructor, and no other file
        // writes: its loops and reads, as a local's. Written twice, with a doc
        // type, or possibly by another file (not known here), it is not.
        let own = |t: &str, g: &str| ty_own(t, &[g]);
        assert_eq!(own("KIND = { A = 1, B = 2 }\nfor k, <?v?> in pairs(KIND) do end\n", "KIND"), "integer");
        assert_eq!(own("NAMES = { 'a', 'b' }\nfor _, <?v?> in ipairs(NAMES) do end\n", "NAMES"), "string");
        assert_eq!(own("NAMES = { 'a', 'b' }\n---@param i integer\nlocal function f(i) local <?v?> = NAMES[i] end\n", "NAMES"), "string");
        assert_eq!(own("NAMES = { 'a', 'b' }\nNAMES = { 1 }\nfor _, <?v?> in ipairs(NAMES) do end\n", "NAMES"), "unknown");
        assert_eq!(ty("KIND = { A = 1, B = 2 }\nfor k, <?v?> in pairs(KIND) do end\n"), "unknown");
    }

    #[test]
    fn constructor_reads_take_the_fields_written_later() {
        // A table the file writes into after its constructor (`t.x = v`,
        // `t[k] = v`): a read that stands for any of its values takes those
        // writes too.
        let pre = "local cache = { default = 1 }\ncache.extra = 'x'\n";
        assert_eq!(ty(&format!("{pre}---@param k string\nlocal function f(k) local <?v?> = cache[k] end\n")), "string|integer");
        assert_eq!(ty(&format!("{pre}for _, <?v?> in pairs(cache) do end\n")), "string|integer");
        let pre = "local L = { 'a' }\nL[#L + 1] = 5\n";
        assert_eq!(ty(&format!("{pre}---@param i integer\nlocal function f(i) local <?v?> = L[i] end\n")), "string|integer");
        assert_eq!(ty(&format!("{pre}for _, <?v?> in ipairs(L) do end\n")), "string|integer");
        let pre = "Items = { bread = 1 }\nItems.water = 'x'\nConfig = {}\nConfig.label = false\n";
        assert_eq!(ty_own(&format!("{pre}for _, <?v?> in pairs(Items) do end\n"), &["Items", "Config"]), "string|integer");
        let pre = "local S = {}\n---@param k string\n---@param v string[]\nlocal function set(k, v) S[k] = #v > 0 and v or nil end\n";
        assert_eq!(ty(&format!("{pre}for _, <?v?> in pairs(S) do end\n")), "string[]");
        // A write in a loop over the table keeps its keys: the loop's key is
        // typed from the other writes, whatever is typed first.
        let pre = "local W = {}\n---@param src integer\nlocal function watch(src) W[src] = 'job' end\nlocal function move() for src, job in pairs(W) do if job == 'a' then W[src] = 'b' end end end\n";
        assert_eq!(ty(&format!("{pre}for <?k?> in pairs(W) do end\n")), "integer");
        // A read inside a write's value, while the writes are collected, is
        // the full type or one with an unknown part, never the constructor's
        // alone (which order gives which is not fixed, as for an expression
        // inside its own typing).
        let text = "local c = { d = 1 }\nc.e = 'x'\nfor _, x in pairs(c) do end\n---@param a string\n---@param b string\nlocal function f(a, b) local v = c[a] c[b] = v and 'y' or 'z' end\n";
        let at = |inf: &super::Infer, p: &crate::Parse, word: &str| {
            let tok = crate::util::token_at(&p.syntax(), crate::TextSize::from(text.find(word).unwrap() as u32)).unwrap();
            inf.token_type(&tok).map(|t| super::infer_view(&t, super::TypeSettings::default().enums_limit)).unwrap_or_default()
        };
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let v_first = at(&super::Infer::new(p.syntax(), &n, text), &p, "v = c");
        let inf = super::Infer::new(p.syntax(), &n, text);
        at(&inf, &p, "x in");
        let v_after = at(&inf, &p, "v = c");
        for v in [v_first, v_after] {
            assert!(v == "string|integer" || v.contains("unknown"), "{v}");
        }
        // Moving an entry (`t[new] = t[old]`) adds no value; a local set again
        // before the write (`local e = t[k]; if not e then e = {} end`) does.
        let pre = "local P = {}\n---@param k string\nlocal function add(k) P[k] = 5 end\n---@param a string\n---@param b string\nlocal function move(a, b) local data = P[a] P[b] = data P[a] = nil end\n";
        assert_eq!(ty(&format!("{pre}---@param k string\nlocal function f(k) local <?v?> = P[k] end\n")), "integer");
        let pre = "local C = {}\n---@param k string\nlocal function add(k) local list = C[k] or {} list[#list + 1] = 1 C[k] = list end\n";
        assert_eq!(ty(&format!("{pre}for _, <?v?> in pairs(C) do end\n")), "table");
        let pre = "local G = {}\n---@param k string\nlocal function get(k) local e = G[k] if not e then e = 5 G[k] = e end return e end\n";
        assert_eq!(ty(&format!("{pre}---@param k string\nlocal function f(k) local <?v?> = G[k] end\n")), "integer");
        // A local changed by `+=` holds a new value (here one read from the
        // table being collected: not known, rather than the `0` alone); a loop
        // over another iterator of the table may give new keys.
        let pre = "local N = {}\n---@param a string\n---@param b string\nlocal function bump(a, b) local n = N[a] or 0 n += 1.5 N[b] = n end\n";
        assert_eq!(ty(&format!("{pre}for _, <?v?> in pairs(N) do end\n")), "unknown");
        let pre = "local K = {}\n---@param t table\n---@return fun(): string\nlocal function names(t) return function() return 'x' end end\nfor k in names(K) do K[k] = 1 end\n";
        assert_eq!(ty(&format!("{pre}for <?k?> in pairs(K) do end\n")), "string");
        let pre = "local M = { a = 1 }\n---@param k string\n---@param v boolean\nlocal function set(k, v) M[k] = v end\n";
        assert_eq!(ty(&format!("{pre}---@param k string\nlocal function f(k) local <?v?> = M[k] end\n")), "boolean|integer");
    }

    #[test]
    fn strsplit_gives_strings() {
        assert_eq!(ty("local <?a?> = string.strsplit(':', 'a:b')\n"), "string");
        assert_eq!(ty("local a, <?b?> = string.strsplit(':', 'a:b')\n"), "string");
    }

    #[test]
    fn library_return_tail_types_later_values() {
        // `---@return any ...` of the library: every value past the listed
        // ones, as LuaLS (not nil: `local a, b = s:match('(x)(y)')`).
        assert_eq!(ty("local s = 'xy'\nlocal a, <?b?> = s:match('(x)(y)')\n"), "any");
        assert_eq!(ty("local a, <?b?> = string.match('xy', '(x)(y)')\n"), "any");
        assert_eq!(ty("local a, b, <?c?> = string.find('xy', '(x)')\n"), "any|nil");
    }

    #[test]
    fn type_guard_false_branch() {
        // EmmyLua's `TypeGuard<T>` narrows only the true branch; `.tlua`
        // `v is T` narrows both (see the lint test `type_predicates`).
        let src = "---@param v any\n---@return TypeGuard<number>\nlocal function isNum(v) return v ~= nil end\n---@param x number|string\nlocal function f(x)\n    if isNum(x) then print(<?x?>) else print(x) end\nend\n";
        assert_eq!(ty(src), "number");
        let src = "---@param v any\n---@return TypeGuard<number>\nlocal function isNum(v) return v ~= nil end\n---@param x number|string\nlocal function f(x)\n    if isNum(x) then print(x) else print(<?x?>) end\nend\n";
        assert_eq!(ty(src), "string|number");
    }

    #[test]
    fn runtime_special() {
        let special = |t: &str| {
            let o = t.find("<?").unwrap();
            let text = t.replacen("<?", "", 1).replacen("?>", "", 1);
            let p = crate::parse(&text);
            let n = crate::names(&p, &text);
            let pairs = [("lib.type", "type"), ("lib.assert", "assert"), ("mt.set", "setmetatable"), ("try", "pcall")];
            let settings = super::TypeSettings { special: pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(), ..Default::default() };
            super::type_at_with(&p, &n, &text, crate::TextSize::from(o as u32), &settings).unwrap_or_default()
        };
        assert_eq!(special("---@type string|number
local x
if lib.type(x) == 'string' then print(<?x?>) end
"), "string");
        assert_eq!(special("---@type string?
local x
lib.assert(x)
print(<?x?>)
"), "string");
        assert_eq!(special("local <?t?> = mt.set({ a = 1 }, {})
"), "table");
        assert_eq!(special("local ok, <?r?> = try(function() return 1 end)
"), ty("local ok, <?r?> = pcall(function() return 1 end)
"));
        // Without the setting the names are plain globals.
        assert_eq!(ty("---@type string?
local x
lib.assert(x)
print(<?x?>)
"), "string?");
    }

    #[test]
    fn global_tests_joined_by_and_narrow() {
        let f = |body: &str| ty(&format!("---@type integer?\nG = nil\nlocal function f()\n{body}\nend\n"));
        assert_eq!(f("if G then print(<?G?>) end"), "integer");
        assert_eq!(f("if G and Ok() then print(<?G?>) end"), "integer");
        assert_eq!(f("if (Ok() and G) and Ok() then print(<?G?>) end"), "integer");
        assert_eq!(f("if G ~= nil and Ok() then print(<?G?>) end"), "integer");
        assert_eq!(f("if Ok() and type(G) == 'number' then print(<?G?>) end"), "integer");
        assert_eq!(f("if G and Ok(<?G?>) then end"), "integer");
        // `or` joins nothing that holds in the branch.
        assert_eq!(f("if G or Ok() then print(<?G?>) end"), "integer?");
        assert_eq!(f("if Ok() or G and Ok(<?G?>) then end"), "integer");
        // A write between the test and the read.
        assert_eq!(f("if G and Ok() then G = nil print(<?G?>) end"), "integer?");
        // A generated chain thousands of tests long does not overflow the stack.
        let long = format!("if G{} then print(<?G?>) end", " and Ok()".repeat(20_000));
        let deep = std::thread::Builder::new().stack_size(2 << 20).spawn(move || f(&long)).unwrap().join();
        assert_eq!(deep.ok().as_deref(), Some("integer"));
    }

    #[test]
    fn global_field_guards_narrow() {
        // A field of a global a library types (ox_lib's `cache.vehicle`) is
        // narrowed by a guard before its read as the global itself is.
        let f = |body: &str| ty(&format!("local function f()\n{body}\nend\n"));
        assert_eq!(f("print(cache.<?vehicle?>)"), "integer|false");
        assert_eq!(f("if not cache.vehicle then return end\nOk()\nprint(cache.<?vehicle?>)"), "integer");
        assert_eq!(f("if not cache.vehicle then Ok() end\nprint(cache.<?vehicle?>)"), "integer|false");
        assert_eq!(f("if not cache.vehicle then return end\ncache = {}\nprint(cache.<?vehicle?>)"), "integer|false");
        assert_eq!(f("if not cache.seat then return end\nprint(cache.<?vehicle?>)"), "integer|false");
        // The branch a condition guards, the right side of `and`.
        assert_eq!(f("if cache.vehicle then print(cache.<?vehicle?>) end"), "integer");
        assert_eq!(f("if cache.vehicle and Ok() then print(cache.<?vehicle?>) end"), "integer");
        assert_eq!(f("local x = cache.vehicle and Use(cache.<?vehicle?>)"), "integer");
        assert_eq!(f("if cache.vehicle then cache = {} print(cache.<?vehicle?>) end"), "integer|false");
        // The runtime sets it while the script waits.
        assert_eq!(f("if not cache.vehicle then return end\nWait(500)\nprint(cache.<?vehicle?>)"), "integer|false");
        assert_eq!(f("if cache.vehicle then Citizen.Wait(0) print(cache.<?vehicle?>) end"), "integer|false");
        assert_eq!(f("if not cache.vehicle then return end\nwhile true do print(cache.<?vehicle?>) Wait(500) end"), "integer|false");
        assert_eq!(f("if cache.vehicle then while true do print(cache.<?vehicle?>) Wait(500) end end"), "integer|false");
        assert_eq!(f("if not cache.vehicle then return end\nfor i = 1, 3 do print(i, cache.<?vehicle?>) end"), "integer");
        // A wait in the branch that leaves, or in a function made between,
        // does not reach the read.
        assert_eq!(f("if not cache.vehicle then Wait(500) return end\nprint(cache.<?vehicle?>)"), "integer");
        assert_eq!(f("if not cache.vehicle then return end\nCreateThread(function() Wait(100) end)\nprint(cache.<?vehicle?>)"), "integer");
        assert_eq!(f("if not cache.vehicle then return end\nwhile Ok() do CreateThread(function() Wait(0) end) print(cache.<?vehicle?>) end"), "integer");
        // A function made in the branch runs later.
        assert_eq!(f("if cache.vehicle then SetTimeout(1000, function() print(cache.<?vehicle?>) end) end"), "integer|false");
    }

    #[test]
    fn a_cast_global_whatever_the_spacing() {
        assert_eq!(ty("---@type integer?\nG = nil\n---@cast G string\nprint(<?G?>)\n"), "string");
        assert_eq!(ty("---@type integer?\nG = nil\n---@cast  G string\nprint(<?G?>)\n"), "string");
        assert_eq!(ty("---@type integer?\nG = nil\n---@cast\tG string\nprint(<?G?>)\n"), "string");
        // A cast of another name that starts the same is not this one's.
        assert_eq!(ty("---@type integer?\nG = nil\n---@type integer?\nGx = nil\n---@cast Gx string\nprint(<?G?>)\n"), "integer?");
    }

    #[test]
    fn global_guards_and_writes_narrow() {
        let f = |body: &str| ty(&format!("---@type integer?\nG = nil\nlocal function f()\n{body}\nend\n"));
        // A guard that leaves the function, as TypeScript narrows a module variable.
        assert_eq!(f("if not G then return end\nOk()\nprint(<?G?>)"), "integer");
        assert_eq!(f("if G == nil then error('x') end\nprint(<?G?>)"), "integer");
        assert_eq!(f("if not G or Ok() then return end\nprint(<?G?>)"), "integer");
        assert_eq!(f("if type(G) ~= 'number' then return end\nprint(<?G?>)"), "integer");
        assert_eq!(f("do\nif not G then return end\nend\nprint(<?G?>)"), "integer?");
        assert_eq!(f("if not G then return end\nif Ok() then\nprint(<?G?>)\nend"), "integer");
        // A guard that goes on, or a write after it.
        assert_eq!(f("if not G then Ok() end\nprint(<?G?>)"), "integer?");
        assert_eq!(f("if not G then return end\nG = nil\nprint(<?G?>)"), "integer?");
        assert_eq!(f("if not G then return end\nif Ok() then G = nil end\nprint(<?G?>)"), "integer?");
        assert_eq!(f("if not G then return end\nG += 1\nprint(<?G?>)"), "integer?");
        // Not in a function made after it, nor in a loop that writes it.
        assert_eq!(f("if not G then return end\nlocal function h() print(<?G?>) end\nh()"), "integer?");
        assert_eq!(f("if not G then return end\nwhile Ok() do\nprint(<?G?>)\nG = nil\nend"), "integer?");
        assert_eq!(f("if not G then return end\nwhile Ok() do\nprint(<?G?>)\nG += 1\nend"), "integer?");
        assert_eq!(f("if not G then return end\nwhile Ok() do\nprint(<?G?>)\nend"), "integer");
        // A branch its condition guards: not past a compound write, not in a
        // function made there; a write in the branch that leaves never reaches.
        assert_eq!(f("if G then print(<?G?>) end"), "integer");
        assert_eq!(f("if type(G) == 'number' then G += 1 print(<?G?>) end"), "integer?");
        assert_eq!(f("if G then local function h() print(<?G?>) end h() end"), "integer?");
        assert_eq!(f("if not G then G = nil return end\nprint(<?G?>)"), "integer");
        assert_eq!(f("if not G then return else G = nil end\nprint(<?G?>)"), "integer?");
        // A write of a value of the declared type.
        assert_eq!(f("G = 1\nOk()\nprint(<?G?>)"), "integer");
        // A value of no known type: as before (`flow_value`).
        assert_eq!(f("G = Ok()\nprint(<?G?>)"), "integer|unknown|nil");
    }

    #[test]
    fn literal_comparisons_narrow() {
        let f = |body: &str| ty(&format!("---@param k 'a'|'b'|'c'\nlocal function f(k)\n{body}\nend\n"));
        assert_eq!(f("if k == 'a' then else print(<?k?>) end"), "'b'|'c'");
        assert_eq!(f("if k ~= 'a' then print(<?k?>) end"), "'b'|'c'");
        assert_eq!(f("if k == 'a' then return end\nprint(<?k?>)"), "'b'|'c'");
        assert_eq!(f("if k == 'a' or k == 'b' then return end\nprint(<?k?>)"), "'c'");
        assert_eq!(f("if 'c' ~= k then return end\nprint(<?k?>)"), "'c'");
        // Every member tested: nothing is left (TypeScript's `never`).
        assert_eq!(f("if k == 'a' or k == 'b' or k == 'c' then return end\nprint(<?k?>)"), "unknown");
        // A literal out of a wider type leaves the type.
        assert_eq!(ty("---@param s string\nlocal function f(s)\nif s == 'a' then return end\nprint(<?s?>)\nend\n"), "string");
        assert_eq!(ty("---@param n 1|2|string\nlocal function f(n)\nif n == 1 then return end\nprint(<?n?>)\nend\n"), "string|2");
        // A nil test beside the literal still counts.
        assert_eq!(ty("---@param s string|nil\nlocal function f(s)\nif not s or s == '' then return end\nprint(<?s?>)\nend\n"), "string");
        assert_eq!(ty("---@param s? 'a'|'b'\nlocal function f(s)\nif s and s ~= 'a' then print(<?s?>) end\nend\n"), "'b'");
    }

    #[test]
    fn narrowing_by_equality_refill_and_alias_members() {
        let head = "---@return string|nil
local function key() end
local K = { A = 'a' }
local v = key()
";
        // `x == K` (K never nil or false), `or` of two such tests.
        assert_eq!(ty(&format!("{head}if v == K.A then local <?w?> = v end
")), "string");
        assert_eq!(ty(&format!("{head}if v == 'a' or v == 'b' then local <?w?> = v end
")), "string");
        assert_eq!(ty(&format!("{head}if v == K.A or v == 'b' then local <?w?> = v end
")), "string");
        // `x ~= K` says nothing of nil.
        assert_eq!(ty(&format!("{head}if v ~= K.A then local <?w?> = v end
")), "string|nil");
        // Set again in the branch where it was nil.
        assert_eq!(ty(&format!("{head}if v then print(1) else v = 'x' end
local <?w?> = v
")), "string");
        assert_eq!(ty(&format!("{head}if not v then v = key(); if not v then return end end
local <?w?> = v
")), "string");
        // The other branches saw it set and do not write it.
        assert_eq!(ty(&format!("{head}if v == nil then v = key(); if not v then return end elseif v == 'b' then return end
local <?w?> = v
")), "string");
        assert_eq!(ty(&format!("{head}if not v then v = 'x' elseif #v > 2 then print(1) else print(2) end
local <?w?> = v
")), "string");
        // A branch that writes it too is not this case.
        assert_eq!(ty(&format!("{head}if not v then v = 'x' elseif #v > 2 then v = key() end
local <?w?> = v
")), "string|nil");
        // A write in a nested block of the branch may not run.
        assert_eq!(ty(&format!("{head}if not v then if Ok() then v = 'x' end elseif #v > 2 then print(1) end
local <?w?> = v
")), "string|nil");
        assert_eq!(ty(&format!("{head}if not v then if Ok() then v = 'x' end else print(2) end
local <?w?> = v
")), "string|nil");
        assert_eq!(ty(&format!("{head}if not v then if Ok() then v = 'x' end end
local <?w?> = v
")), "string|nil");
        // A nested if that writes it on every path fills it.
        assert_eq!(ty(&format!("{head}if not v then if Ok() then v = 'x' else v = 'y' end end
local <?w?> = v
")), "string");
        assert_eq!(ty(&format!("{head}if not v then if Ok() then v = 'x' else v = 'y' end elseif #v > 2 then print(1) end
local <?w?> = v
")), "string");
        // A `do ... end` block runs straight through.
        assert_eq!(ty(&format!("{head}if not v then do v = 'x' end end
local <?w?> = v
")), "string");
        assert_eq!(ty(&format!("{head}if not v then v = key(); do if not v then return end end end
local <?w?> = v
")), "string");
        // One of the branch's own statements wrote it first.
        assert_eq!(ty(&format!("{head}if not v then v = 'x'; if Ok() then v = 'y' end elseif #v > 2 then print(1) end
local <?w?> = v
")), "string");
        // Each test of an `or` keeps its own members.
        assert_eq!(ty("---@class Foo
---@param x Foo|string|integer|nil
local function f(x)
    if type(x) == 'table' or type(x) == 'string' then local <?w?> = x end
end
"), "string|Foo");
        // `type(x)` tests reach into a union alias.
        assert_eq!(ty("---@alias L string|{ en: string }
---@param l L
local function f(l)
    if type(l) ~= 'table' then local <?w?> = l end
end
"), "string");
    }

    #[test]
    fn a_field_read_follows_the_ifs_before_it() {
        let head = "---@class Snd
---@field name string
---@class Alert
---@field sound boolean|Snd|nil
---@field n integer
---@param data Alert
local function f(data)
";
        // Each branch that falls through writes it or leaves what its test
        // leaves: a table set back to `true`, a nil filled.
        assert_eq!(ty(&format!("{head}    if type(data.sound) == 'table' then data.sound = true end
    if data.sound == nil then data.sound = true end
    local <?w?> = data.sound
end
")), "boolean");
        // A plain write before the read.
        assert_eq!(ty(&format!("{head}    data.sound = false
    local <?w?> = data.sound
end
")), "boolean");
        // A branch that leaves (`return`) adds nothing.
        assert_eq!(ty(&format!("{head}    if data.sound == nil then return end
    if type(data.sound) == 'table' then data.sound = true end
    local <?w?> = data.sound
end
")), "boolean");
        // A write the walk cannot follow (in a loop) keeps the declared type.
        assert_eq!(ty(&format!("{head}    for i = 1, 2 do data.sound = i end
    local <?w?> = data.sound
end
")), "boolean|Snd|nil");
        // The local itself written again: its new value is another table.
        assert_eq!(ty(&format!("{head}    data.sound = true
    data = {{}} --[[@as Alert]]
    local <?w?> = data.sound
end
")), "boolean|Snd|nil");
        // A value the field cannot hold leaves its declared type: the write
        // is the mismatch.
        assert_eq!(ty(&format!("{head}    data.n = 'x'
    local <?w?> = data.n
end
")), "integer");
        // Another field's write says nothing of this one.
        assert_eq!(ty(&format!("{head}    if data.sound == nil then data.n = 1 end
    local <?w?> = data.sound
end
")), "boolean|Snd|nil");
    }

    #[test]
    fn a_failed_table_test_drops_classes_but_not_vectors() {
        assert_eq!(ty("---@class Foo
---@param x Foo|string
local function f(x)
    if type(x) ~= 'table' then local <?w?> = x end
end
"), "string");
        // A vector's `type()` is `vector3`: it may still be one.
        assert_eq!(ty("---@param x vector3|string
local function f(x)
    if type(x) ~= 'table' then local <?w?> = x end
end
"), "string|vector3");
        // `io.open`'s file is userdata; a class over a basic type is that type.
        assert_eq!(ty("---@param f file*|string
local function f(f)
    if type(f) ~= 'table' then local <?w?> = f end
end
"), "string|file*");
        assert_eq!(ty("---@class Handle : integer
---@class Wrapped : Handle
---@param h Wrapped|string
local function f(h)
    if type(h) ~= 'table' then local <?w?> = h end
end
"), "string|Wrapped");
        assert_eq!(ty("---@class Snd
---@param s? boolean|Snd
local function f(s)
    if type(s) == 'table' then s = true end
    if s == nil then s = true end
    local <?w?> = s
end
"), "boolean");
    }

    #[test]
    fn a_sibling_return_of_an_alias_type_is_kept() {
        assert_eq!(ty("---@class Info
---@field perms table
---@alias ErrCode 'NOT_FOUND'|'DENIED'
---@return Info?
local function getInfo() return nil end
---@return table? owned
---@return Info|string access
local function need(a)
    ---@type ErrCode
    local c = a
    if a then return nil, c end
    local info = getInfo()
    if not info then return nil, info end
    return {}, info
end
local owned, access = need(1)
if not owned then local <?w?> = access end
"), "string|nil");
    }

    #[test]
    fn library_overloads_by_arguments() {
        assert_eq!(ty("local <?v?> = vector(1.0, 2.0, 3.0)
"), "vector3");
        assert_eq!(ty("local <?v?> = vec(1.0, 2.0)
"), "vector2");
        assert_eq!(ty("local <?v?> = vector(1.0)
"), "number");
    }

    #[test]
    fn library_aliases_return_what_they_name() {
        // `vec3 = vector3`, and a native's old name: the function they name.
        assert_eq!(ty("local <?v?> = vec3(1, 2, 3)
"), "vector3");
        assert_eq!(ty("local <?v?> = GetObjectOffsetFromCoords(0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0)
"), "vector3");
        assert_eq!(ty("local function dir(z) return vec3(-math.sin(z), math.cos(z), 0.0) end
local <?d?> = dir(1)
"), "vector3");
    }

    #[test]
    fn classes_on_table_types() {
        let classes = "---@class Arr<T>: T[]\n---@class Wrap<K, V>: { [K]: V }\n---@class Map2<V>: table<string, V>\n---@class Plain: { [string]: boolean }\n---@class Sub: Wrap<string, integer>\n\n";
        let f = |param: &str, read: &str| ty(&format!("{classes}---@param p {param}\nlocal function f(p)\nlocal <?x?> = {read}\nend\n"));
        assert_eq!(f("Arr<number>", "p[1]"), "number");
        assert_eq!(f("Wrap<string, boolean>", "p.k"), "boolean");
        assert_eq!(f("Wrap<string, boolean>", "p['k']"), "boolean");
        assert_eq!(f("Map2<integer>", "p.k"), "integer");
        assert_eq!(f("Plain", "p.k"), "boolean");
        assert_eq!(f("Sub", "p.k"), "integer");
        assert_eq!(f("{ [string]: number }", "p.k"), "number");
        // A declared field still wins over the table type.
        assert_eq!(ty("---@class P2: { [string]: boolean }\n---@field n integer\n\n---@param p P2\nlocal function f(p)\nlocal <?x?> = p.n\nend\n"), "integer");
    }

    #[test]
    fn overrides_and_overloads() {
        // A parent's `---@param`, and classes that inherit each other: bounded.
        assert_eq!(ty("---@class A\nlocal A = {}\n---@param x number\nfunction A:f(x) end\n---@class B: A\nlocal B = {}\nfunction B:f(<?x?>) end\n"), "number");
        assert_eq!(ty("---@class A: B\nlocal A = {}\n---@class B: A\nlocal B = {}\nfunction A:f(x) end\nfunction B:f(<?x?>) end\n"), "any");
        assert_eq!(ty("---@overload fun(a: 'x'): 1\n---@overload fun(a: 'y'): 2\nlocal function f(...) end\nlocal <?r?> = f('y')\n"), "2");
    }

    #[test]
    fn library_generics() {
        assert_eq!(ty("local <?k?> = next()"), "nil");
        assert_eq!(ty("local <?k?> = next({ 'a' })"), "integer?");
        assert_eq!(ty("local function f(t)
    local <?k?> = next(t)
end"), "unknown");
        assert_eq!(ty("local function f(t)
    for <?k?>, v in pairs(t) do end
end"), "unknown");
        assert_eq!(ty("---@type table<string, number>
local t
for <?k?> in pairs(t) do end"), "string");
        assert_eq!(ty("---@type table<string, number>
local t
local _, <?v?> = next(t)"), "number?");
    }

    #[test]
    fn basics() {
        assert_eq!(ty("local <?x?> = 1"), "integer");
        assert_eq!(ty("local <?x?> = 1.5"), "number");
        assert_eq!(ty("local <?x?> = 'a' .. 1"), "string");
        assert_eq!(ty("local x\nx = 'a'\nprint(<?x?>)"), "string");
        assert_eq!(ty("---@type xPlayer\nlocal <?p?>"), "xPlayer");
        assert_eq!(ty("local function f() return 1 end\nlocal <?y?> = f()"), "integer");
        assert_eq!(ty("local t = { a = 1 }\nprint(t.<?a?>)"), "integer");
        assert_eq!(ty("for <?i?> = 1, 2 do end"), "integer");
        assert_eq!(ty("local c = GetEntityCoords(1)\nprint(c.<?x?>)"), "number");
        // Cycles end.
        assert_eq!(ty("local function f() return f() end\nlocal <?y?> = f()"), "unknown");
        let started = std::time::Instant::now();
        for t in [
            "---@alias A A|nil\n---@type A\nlocal x\nprint(x.<?y?>)",
            "---@alias A B\n---@alias B A\n---@type A\nlocal x\nlocal <?z?> = x + 1",
            "---@class C: D\n---@class D: C\n---@type C\nlocal x\nprint(x.<?y?>, -x)",
            "---@alias A {f: A}\n---@type A\nlocal x\nfor k, <?v?> in pairs(x) do end",
            "local a = b\nlocal b = a\nprint(<?a?>)",
            // Branching cycles: each level doubles without a guard.
            "---@alias A A|A\n---@type A\nlocal x\nprint(x.<?y?>, x + 1, -x)\nfor k, v in pairs(x) do end",
            "---@alias A A|B\n---@alias B A|B\n---@type A\nlocal x\nprint(x.<?y?>, x + 1, -x)\nfor k, v in pairs(x) do end",
            "---@alias A A|B\n---@alias B A|B\n---@type A\nlocal x\nlocal <?z?> = -x",
            "---@alias A A|B\n---@alias B A|B\n---@type A\nlocal x\nfor k, <?v?> in pairs(x) do end",
            "---@alias A A|B\n---@alias B A|B\n---@type A\nlocal <?x?>",
        ] {
            ty(t);
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());
    }
}
