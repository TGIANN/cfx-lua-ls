//! `.tlua` syntax (`docs/TLUA.md`): types written inline in CfxLua. The type
//! expressions are LuaCATS's (`luacats.rs` in the ide crate): names, `A.B`,
//! `T[]`, `A | B`, `T?`, `table<K, V>`, `{ a: T }`, `[A, B]`, `fun(a: T): R`,
//! literals. Every node here that `SyntaxKind::is_erased` names is deleted by
//! the build; the rest of the file is CfxLua.

use crate::SyntaxKind::{self, *};
use crate::parser::{CompletedMarker, Parser, Word};

/// `: T`, or `?: T` for an optional parameter.
pub(crate) fn type_annot(p: &mut Parser) {
    let m = p.start();
    p.eat(QUESTION);
    p.expect(COLON);
    ty(p);
    m.complete(p, TYPE_ANNOT);
}

/// `: R1, R2?` after a parameter list. A function body never starts with `,`.
/// The first may be a type predicate, `v is T` or `asserts v is T` on one
/// line (`T is(x)` stays a return type and a call of `is`).
pub(crate) fn return_annot(p: &mut Parser) {
    let m = p.start();
    p.bump();
    let predicate = |p: &Parser, at: usize| {
        p.nth(at) == NAME && p.nth_word(at + 1, Word::Is) && !p.nth_newline(at + 1) && !p.nth_newline(at + 2) && p.nth(at + 2) != L_PAREN && starts_type(p.nth(at + 2))
    };
    let asserts = p.at_word(Word::Asserts) && !p.nth_newline(1) && predicate(p, 1);
    if asserts || predicate(p, 0) {
        let pm = p.start();
        if asserts {
            p.bump();
        }
        p.bump();
        p.bump();
        ty(p);
        pm.complete(p, TYPE_PREDICATE);
    } else {
        ty(p);
    }
    while p.eat(COMMA) {
        ty(p);
    }
    m.complete(p, TYPE_ANNOT);
}

/// `<T, K: Base>`.
pub(crate) fn generic_params(p: &mut Parser) {
    let m = p.start();
    p.bump();
    loop {
        let g = p.start();
        p.expect_name();
        if p.eat(COLON) {
            union(p, false);
        }
        g.complete(p, GENERIC_PARAM);
        if !p.eat(COMMA) {
            break;
        }
    }
    close_angle(p);
    m.complete(p, GENERIC_PARAMS);
}

/// `export` before a statement the statement dispatch found exported: the
/// `EXPORT_KW` goes inside that statement's node, so every reader of a
/// `FUNCTION_STAT` or `LOCAL_STAT` still finds it as one.
pub(crate) fn export_prefix(p: &mut Parser) {
    if p.at_word(Word::Export) {
        p.bump_as(EXPORT_KW);
    }
}

/// `import { a, b as c } from 'x'` or `import * as m from 'x'` ahead, with
/// `from` and the string on the line the list ends. Otherwise the words are
/// Lua: `import {a}` and `from 'x'` are two calls.
pub(crate) fn at_import(p: &Parser) -> bool {
    let tail = |i: usize| p.nth_word(i, Word::From) && !p.nth_newline(i) && p.nth(i + 1) == STRING && !p.nth_newline(i + 1);
    match p.nth(1) {
        STAR => p.nth_word(2, Word::As) && p.nth(3) == NAME && tail(4),
        L_CURLY => {
            let mut i = 2;
            loop {
                match p.nth(i) {
                    NAME | COMMA => i += 1,
                    R_CURLY => return tail(i + 1),
                    _ => return false,
                }
            }
        }
        _ => false,
    }
}

/// `import { a, b as c } from 'x'` / `import * as m from 'x'` (`at_import`).
pub(crate) fn import_stat(p: &mut Parser) {
    let m = p.start();
    p.bump_as(IMPORT_KW);
    if p.at(STAR) {
        let item = p.start();
        p.bump();
        p.bump_as(AS_KW);
        p.expect_name();
        item.complete(p, IMPORT_ITEM);
    } else {
        p.expect(L_CURLY);
        while p.at(NAME) {
            let item = p.start();
            p.bump();
            if p.at_word(Word::As) {
                p.bump_as(AS_KW);
                p.expect_name();
            }
            item.complete(p, IMPORT_ITEM);
            if !p.eat(COMMA) {
                break;
            }
        }
        p.expect(R_CURLY);
    }
    p.bump_as(FROM_KW);
    p.expect(STRING);
    m.complete(p, IMPORT_STAT);
}

/// `declare event 'name'(`, `declare state bag.key`, `declare export 'res'.name`,
/// `declare global name:`.
pub(crate) fn at_declare(p: &Parser) -> bool {
    if p.nth_word(1, Word::Global) {
        p.nth(2) == NAME && p.nth(3) == COLON
    } else if p.nth_word(1, Word::Event) {
        p.nth(2) == STRING && p.nth(3) == L_PAREN
    } else if p.nth_word(1, Word::State) || p.nth_word(1, Word::Export) {
        p.nth(2) == if p.nth_word(1, Word::State) { NAME } else { STRING } && p.nth(3) == DOT && p.nth(4) == NAME
    } else {
        false
    }
}

/// `declare event 'name'(a: T, b?: U)`, `declare state player.key: T`,
/// `declare export 'res'.name(a: T): R`, `declare global name: T` (`at_declare`,
/// `DECLARE_STAT`).
pub(crate) fn declare_stat(p: &mut Parser) {
    let m = p.start();
    p.bump_as(DECLARE_KW);
    if p.at_word(Word::Global) {
        p.bump_as(GLOBAL_KW);
        p.bump();
        type_annot(p);
    } else if p.at_word(Word::State) {
        p.bump_as(STATE_KW);
        if !p.at_word(Word::Bag) && !p.at_word(Word::Global) {
            p.error("BAD_STATE_BAG", "expected `player`, `entity` or `global`");
        }
        p.bump();
        p.bump();
        p.bump();
        if p.at(COLON) {
            type_annot(p);
        } else {
            p.expect(COLON);
        }
    } else {
        let event = p.at_word(Word::Event);
        p.bump_as(if event { EVENT_KW } else { EXPORT_KW });
        p.bump();
        if !event {
            p.bump();
            p.bump();
        }
        let f = p.start();
        fun_rest(p, true);
        f.complete(p, TYPE_FUN);
    }
    m.complete(p, DECLARE_STAT);
}

/// `type Name<T> = T`.
pub(crate) fn type_alias_stat(p: &mut Parser) {
    let m = p.start();
    export_prefix(p);
    p.bump_as(TYPE_KW);
    p.expect_name();
    if p.at(LT) {
        generic_params(p);
    }
    p.expect(EQ);
    ty(p);
    m.complete(p, TYPE_ALIAS_STAT);
}

/// `interface Name<T> extends A, B { members }`.
pub(crate) fn interface_stat(p: &mut Parser) {
    let m = p.start();
    export_prefix(p);
    p.bump_as(INTERFACE_KW);
    p.expect_name();
    if p.at(LT) {
        generic_params(p);
    }
    if p.at_word(Word::Extends) {
        let e = p.start();
        p.bump_as(EXTENDS_KW);
        union(p, false);
        while p.eat(COMMA) {
            union(p, false);
        }
        e.complete(p, INTERFACE_EXTENDS);
    }
    if p.at(L_CURLY) {
        table_type(p, true);
    } else {
        p.expect(L_CURLY);
    }
    m.complete(p, INTERFACE_STAT);
}

/// `expr as T` and `expr satisfies T`, any number of times. The cast binds
/// looser than any operator and is read only when `as` is on the line the
/// expression ends on and a type follows it: `x` / newline / `as(y)` stays a
/// call of `as`, as in Lua.
pub(crate) fn casts(p: &mut Parser, mut e: Option<CompletedMarker>) -> Option<CompletedMarker> {
    while let Some(lhs) = e
        && (p.at_word(Word::As) || p.at_word(Word::Satisfies))
        && !p.newline_before()
        && ((!p.nth_newline(1) && starts_type(p.nth(1))) || unfinished_cast(p))
    {
        // The type follows `as` on its line: `x as` ending the line has none.
        let unfinished = p.nth(1) == EOF || p.nth_newline(1);
        let kind = if p.at_word(Word::As) { CAST_EXPR } else { SATISFIES_EXPR };
        let m = lhs.precede(p);
        let a = p.start();
        p.bump_as(AS_KW);
        if unfinished {
            p.error("MISS_TYPE", "expected a type");
        } else {
            ty(p);
        }
        a.complete(p, AS_TYPE);
        e = Some(m.complete(p, kind));
    }
    e
}

/// `x as` with its type not written yet (the line ends there): a cast with the
/// type missing, as `as` there cannot be Lua (a name standing alone, or before
/// a name or keyword of the next line), so completion offers types after it.
fn unfinished_cast(p: &Parser) -> bool {
    p.nth(1) == EOF || (p.nth_newline(1) && (p.nth(1) == NAME || p.nth(1).is_keyword()))
}

fn starts_type(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        NAME | NIL_KW
            | FUNCTION_KW
            | STRING
            | NUMBER
            | MINUS
            | HASH_STRING
            | TRUE_KW
            | FALSE_KW
            | DOT3
            | L_CURLY
            | L_BRACK
            | L_PAREN
            | PIPE
    )
}

/// A whole type: the entry from CfxLua positions.
fn ty(p: &mut Parser) {
    union(p, false);
}

/// `A | B | C?` (a leading `|` is allowed). `multi_return`: the type is the
/// content of `( ... )`, where a `fun` may return several values.
fn union(p: &mut Parser, multi_return: bool) -> Option<CompletedMarker> {
    if !p.enter() {
        return None;
    }
    let r = union_inner(p, multi_return);
    p.leave();
    r
}

fn union_inner(p: &mut Parser, multi_return: bool) -> Option<CompletedMarker> {
    let mut t = if p.at(PIPE) {
        let m = p.start();
        p.bump();
        intersection(p, false);
        while p.eat(PIPE) {
            intersection(p, false);
        }
        m.complete(p, TYPE_UNION)
    } else {
        let first = intersection(p, multi_return)?;
        if p.at(PIPE) {
            let m = first.precede(p);
            while p.eat(PIPE) {
                intersection(p, false);
            }
            m.complete(p, TYPE_UNION)
        } else {
            first
        }
    };
    if p.at(QUESTION) {
        let m = t.precede(p);
        p.bump();
        t = m.complete(p, TYPE_OPTIONAL);
    }
    Some(t)
}

/// `A & B & C`: tighter than `|`, as in TypeScript.
fn intersection(p: &mut Parser, multi_return: bool) -> Option<CompletedMarker> {
    let first = unit(p, multi_return)?;
    if !(p.at(AMP) && starts_type(p.nth(1))) {
        return Some(first);
    }
    let m = first.precede(p);
    while p.at(AMP) && starts_type(p.nth(1)) {
        p.bump();
        unit(p, false);
    }
    Some(m.complete(p, TYPE_INTERSECTION))
}

fn unit(p: &mut Parser, multi_return: bool) -> Option<CompletedMarker> {
    let m = p.start();
    let kind = match p.current() {
        // `typeof x.y`: a value's type, by its name (on one line).
        NAME if p.at_word(Word::Typeof) && p.nth(1) == NAME && !p.nth_newline(1) => {
            p.bump();
            p.bump();
            while p.at(DOT) && p.nth(1) == NAME && !p.newline_before() {
                p.bump();
                p.bump();
            }
            TYPE_TYPEOF
        }
        // `keyof T`: the names of `T`'s fields.
        NAME if p.at_word(Word::Keyof) && matches!(p.nth(1), NAME | L_CURLY | L_PAREN) => {
            p.bump();
            // Under the depth guard: `keyof keyof ...` nests.
            if p.enter() {
                unit(p, false);
                p.leave();
            }
            TYPE_KEYOF
        }
        NAME if p.at_word(Word::Fun) && matches!(p.nth(1), L_PAREN | LT) => {
            p.bump();
            fun_rest(p, multi_return);
            TYPE_FUN
        }
        NAME if p.at_word(Word::Async) && p.nth_word(1, Word::Fun) && matches!(p.nth(2), L_PAREN | LT) => {
            p.bump();
            p.bump();
            fun_rest(p, multi_return);
            TYPE_FUN
        }
        NAME | NIL_KW | FUNCTION_KW => {
            p.bump();
            while p.at(DOT) && p.nth(1) == NAME {
                p.bump();
                p.bump();
            }
            if p.at(LT) {
                type_args(p);
            }
            TYPE_NAME
        }
        STRING | NUMBER | HASH_STRING | TRUE_KW | FALSE_KW | DOT3 => {
            p.bump();
            TYPE_LITERAL
        }
        MINUS if p.nth(1) == NUMBER => {
            p.bump();
            p.bump();
            TYPE_LITERAL
        }
        L_CURLY => {
            m.abandon(p);
            let t = table_type(p, false);
            return Some(array_suffix(p, t));
        }
        L_BRACK => {
            p.bump();
            if !p.at(R_BRACK) {
                union(p, false);
                while p.eat(COMMA) {
                    union(p, false);
                }
            }
            p.expect(R_BRACK);
            TYPE_TUPLE
        }
        L_PAREN => {
            p.bump();
            union(p, true);
            p.expect(R_PAREN);
            TYPE_PAREN
        }
        _ => {
            m.abandon(p);
            p.error("MISS_TYPE", "expected a type");
            return None;
        }
    };
    let t = m.complete(p, kind);
    Some(array_suffix(p, t))
}

/// `T[]`, `T[][]`, and `T['k']` / `T[K]` (the type of that field) with `[`
/// on the line the type ends on.
fn array_suffix(p: &mut Parser, mut t: CompletedMarker) -> CompletedMarker {
    while p.at(L_BRACK) {
        if p.nth(1) == R_BRACK {
            let m = t.precede(p);
            p.bump();
            p.bump();
            t = m.complete(p, TYPE_ARRAY);
        } else if !p.newline_before() {
            let m = t.precede(p);
            p.bump();
            union(p, false);
            p.expect(R_BRACK);
            t = m.complete(p, TYPE_INDEX);
        } else {
            break;
        }
    }
    t
}

/// `<A, B>` after a type name.
fn type_args(p: &mut Parser) {
    let m = p.start();
    p.bump();
    union(p, false);
    while p.eat(COMMA) {
        union(p, false);
    }
    close_angle(p);
    m.complete(p, TYPE_ARGS);
}

/// The `>` closing a generic list. `>>`, `>=` and `>>=` are one token to the
/// lexer (`table<K, list<V>>`, `local m: Map<T>= v`): the `>` is cut off them.
fn close_angle(p: &mut Parser) {
    if matches!(p.current(), SHR | GTEQ | SHR_EQ) {
        p.split_current();
    }
    p.expect(GT);
}

/// After `fun`: `<T>(a: T, b?: U, ...: V): R`. Without `multi_return` the `fun`
/// returns one value, so `fun(): A, b: B` in a list does not read `b` as a
/// second return; `(fun(): A, B)` returns two.
fn fun_rest(p: &mut Parser, multi_return: bool) {
    if p.at(LT) {
        generic_params(p);
    }
    if !p.expect(L_PAREN) {
        return;
    }
    if !p.at(R_PAREN) {
        loop {
            let a = p.start();
            if p.at(NAME) || p.at(DOT3) || p.current().is_keyword() {
                p.bump();
            } else {
                a.abandon(p);
                p.error("MISS_NAME", "expected a parameter name");
                break;
            }
            p.eat(QUESTION);
            if p.eat(COLON) {
                union(p, false);
            }
            a.complete(p, TYPE_FUN_PARAM);
            if !p.eat(COMMA) {
                break;
            }
        }
    }
    p.expect(R_PAREN);
    if p.at(COLON) {
        let r = p.start();
        p.bump();
        union(p, false);
        while multi_return && p.eat(COMMA) {
            union(p, false);
        }
        r.complete(p, TYPE_RETURNS);
    }
}

/// `{ a: T, b?: U, [K]: V, 'key': W }`; `,` or `;` between fields, or nothing (one
/// per line, as in a TypeScript interface). In an interface body a field may
/// start with `private`, `protected` or `package`.
fn table_type(p: &mut Parser, interface: bool) -> CompletedMarker {
    let m = p.start();
    p.bump();
    while !p.at(R_CURLY) && !p.at(EOF) {
        // A token that starts no field ends the body (an unclosed `{` reports once).
        if !type_field(p, interface) {
            break;
        }
        if !p.eat(COMMA) {
            p.eat(SEMICOLON);
        }
    }
    p.expect(R_CURLY);
    m.complete(p, TYPE_TABLE)
}

/// One member; false (nothing read) when the current token starts none.
fn type_field(p: &mut Parser, interface: bool) -> bool {
    let key_follows = |p: &Parser, n: usize| matches!(p.nth(n), COLON | QUESTION);
    let m = p.start();
    let visibility = interface && p.at_word(Word::Visibility) && !key_follows(p, 1);
    // `readonly x: T` (after the visibility); `readonly: T` names a field.
    let readonly = p.nth_word(usize::from(visibility), Word::Readonly) && !key_follows(p, usize::from(visibility) + 1);
    let at = usize::from(visibility) + usize::from(readonly);
    let key = match p.nth(at) {
        NAME | STRING | NUMBER | L_BRACK => true,
        // A keyword names a field only right before its `:` (`end: number`).
        kind => kind.is_keyword() && key_follows(p, at + 1),
    };
    if !key {
        // The caller's `expect('}')` reports it.
        m.abandon(p);
        return false;
    }
    if visibility {
        p.bump();
    }
    if readonly {
        p.bump();
    }
    if p.eat(L_BRACK) {
        union(p, false);
        p.expect(R_BRACK);
    } else {
        p.bump();
    }
    p.eat(QUESTION);
    p.expect(COLON);
    union(p, false);
    m.complete(p, TYPE_FIELD);
    true
}
