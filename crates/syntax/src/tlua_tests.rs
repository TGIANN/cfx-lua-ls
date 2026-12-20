//! `.tlua` syntax and the build (`docs/TLUA.md`).

use crate::SyntaxKind::{self, *};
use crate::{SyntaxNode, erase, parse, parse_tlua};

/// Parses as `.tlua` without errors, losslessly, and checks the build: the output
/// parses as CfxLua without errors, keeps the line of every token it keeps, and
/// its tree is the source's without the type nodes. Returns the output.
fn build(src: &str) -> String {
    let p = parse_tlua(src);
    assert!(p.errors().is_empty(), "unexpected errors for {src:?}: {:?}\n{}", p.errors(), p.debug_tree());
    assert_eq!(p.syntax().text().to_string(), src, "tree is not lossless");
    let out = erase(&p);
    let q = parse(&out);
    assert!(q.errors().is_empty(), "the build of {src:?} is not CfxLua: {:?}\n{out}", q.errors());
    let (a, b) = (shape(&p.syntax(), src, true), shape(&q.syntax(), &out, false));
    assert_eq!(a, b, "the build of {src:?} parses differently:\n{out}");
    out
}

/// The tree as (depth-first) node kinds and (kind, text, line) tokens, trivia and
/// `;` statements left out. With `strip`, the type nodes are skipped and a cast
/// (and `x!`) is replaced by its expression.
fn shape(root: &SyntaxNode, text: &str, strip: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut skip_until = None;
    for e in root.preorder_with_tokens() {
        let rowan::WalkEvent::Enter(e) = e else { continue };
        let range = e.text_range();
        if let Some(end) = skip_until {
            if range.start() < end {
                continue;
            }
            skip_until = None;
        }
        let kind = e.kind();
        if kind == EMPTY_STAT || (strip && kind.is_erased()) {
            skip_until = Some(range.end());
            continue;
        }
        if kind.is_trivia() || (strip && matches!(kind, CAST_EXPR | SATISFIES_EXPR | NON_NULL_EXPR | BANG)) {
            continue;
        }
        match e {
            rowan::NodeOrToken::Node(_) => out.push(format!("{kind:?}")),
            rowan::NodeOrToken::Token(t) => {
                let line = text[..usize::from(range.start())].matches('\n').count();
                out.push(format!("{kind:?} {:?} @{line}", t.text()));
            }
        }
    }
    out
}

fn err(src: &str) {
    let p = parse_tlua(src);
    assert!(!p.errors().is_empty(), "expected an error for {src:?}\n{}", p.debug_tree());
    assert_eq!(p.syntax().text().to_string(), src, "tree is not lossless");
}

fn kinds(src: &str) -> Vec<SyntaxKind> {
    parse_tlua(src).syntax().descendants().map(|n| n.kind()).collect()
}

#[test]
fn locals_and_parameters() {
    assert_eq!(build("local x: number = 1"), "local x = 1");
    assert_eq!(build("local a: A, b: B? = f()"), "local a, b = f()");
    assert_eq!(build("local x <const>: string = 'a'"), "local x <const> = 'a'");
    let p = parse_tlua("local <const> x: string = 'a'");
    assert!(p.errors_in(crate::LuaVersion::Lua55).is_empty());
    assert_eq!(erase(&p), "local <const> x = 'a'");
    assert_eq!(build("local t: { a: integer }"), "local t");
    assert_eq!(build("local function f(a: T, b?: U, ...: V) end"), "local function f(a, b, ...) end");
    assert_eq!(build("function M.x:y(a: string): boolean return true end"), "function M.x:y(a) return true end");
    assert_eq!(build("local f = function(a: T): R, S? return a end"), "local f = function(a) return a end");
    assert_eq!(build("local function f<T, K: Base>(x: T): K end"), "local function f(x) end");
    assert_eq!(build("function f<T>(x: T) end"), "function f(x) end");
    assert_eq!(build("local g = function<T>(x: T) end"), "local g = function(x) end");
}

#[test]
fn type_expressions() {
    build("local a: A.B.C, b: string[][], c: 'x' | 'y' | 1 | -1 | true | nil");
    build("local a: table<string, list<integer>>, b: { [string]: number, x?: T, 'k': V, [1]: W }");
    build("local a: [string, number], b: (A | B)[], c: fun(a: T, b?: U, ...: V): R");
    build("local a: async fun(): R, b: fun<T>(x: T): T, c: (fun(): A, B), d: `T`, e: ...");
    build("local a: | 'x' | 'y', b: A?, c: fun(cb: fun(): A, b: B)");
    // `fun(): A, b: B` in a list: `b` is the next parameter, not a second return.
    let k = kinds("local c: fun(cb: fun(): A, b: B)");
    assert_eq!(k.iter().filter(|&&k| k == TYPE_FUN_PARAM).count(), 2);
    assert_eq!(k.iter().filter(|&&k| k == TYPE_RETURNS).count(), 1);
}

#[test]
fn type_operators() {
    // `&` tighter than `|`, `keyof T`, `T['k']` on the line the type ends on.
    assert_eq!(build("local a: A & B | C, b: keyof Item, c: Item['count'][] = 1"), "local a, b, c = 1");
    let k = kinds("local a: A & { x: B } & C");
    assert_eq!(k.iter().filter(|&&k| k == TYPE_INTERSECTION).count(), 1);
    assert_eq!(kinds("local a: keyof Item").iter().filter(|&&k| k == TYPE_KEYOF).count(), 1);
    assert_eq!(kinds("local a: Item[K]").iter().filter(|&&k| k == TYPE_INDEX).count(), 1);
    // A parenthesised cast keeps a bitwise `&` after it.
    assert_eq!(build("local x = (5 as integer) & mask"), "local x = (5) & mask");
    // `typeof x.y`; `typeof` alone stays a name.
    assert_eq!(build("local c: typeof Config.sub = v\nlocal typeof = 1"), "local c = v\nlocal typeof = 1");
    assert_eq!(kinds("local c: typeof Config.sub").iter().filter(|&&k| k == TYPE_TYPEOF).count(), 1);
    // `v is T` as a return type; `T is(x)` and `T is = 1` stay Lua after the type.
    assert_eq!(build("local function f(v: any): v is Item return v end"), "local function f(v) return v end");
    assert_eq!(kinds("local function f(v: any): v is Item return v end").iter().filter(|&&k| k == TYPE_PREDICATE).count(), 1);
    assert!(kinds("local function f(): T is(x) end").iter().all(|&k| k != TYPE_PREDICATE));
    assert_eq!(build("local function f(v: any): asserts v is Item end"), "local function f(v) end");
    assert_eq!(build("local function f(): asserts x = 1 end"), "local function f() x = 1 end");
    assert_eq!(build("local function f(): T is = 1 end"), "local function f() is = 1 end");
    // `readonly x: T`, after a visibility too; `readonly: T` names a field.
    assert_eq!(build("interface A {\n    readonly id: integer\n    private readonly s: string\n    readonly: boolean\n}\nlocal t: { readonly x: number } = v"), "\n\n\n\n\nlocal t = v");
    // `v satisfies T`: the type goes; `satisfies` alone stays a name.
    assert_eq!(build("local c = { a = 1 } satisfies Conf\nlocal satisfies = 1"), "local c = { a = 1 }\nlocal satisfies = 1");
    assert_eq!(kinds("local c = v satisfies T").iter().filter(|&&k| k == SATISFIES_EXPR).count(), 1);
    // `x!`: the `!` goes, the value stays.
    assert_eq!(build("local n = t.a!.b + f()! + x!"), "local n = t.a.b + f() + x");
    assert_eq!(build("f(x)!()"), "f(x)()");
    assert_eq!(kinds("local n = x!").iter().filter(|&&k| k == NON_NULL_EXPR).count(), 1);
    // A `!` anywhere else is an error, never dropped quietly by the build.
    for src in ["local a = !x", "if !ok then end", "local c = a != b", "a.b != c", "x = a\n!b"] {
        err(src);
    }
    // A long `keyof` chain stops at the depth guard, not the stack.
    let _ = parse_tlua(&format!("local a: {}T", "keyof ".repeat(100_000)));
}

#[test]
fn closing_angles_split() {
    // `>>`, `>=`, `>>=` are one lexer token: the generic list takes the `>`.
    assert_eq!(build("local m: Map<T>= v"), "local m= v");
    assert_eq!(build("local m: A<B<T>>= v"), "local m= v");
    assert_eq!(build("local m: A<B<C<T>>> = v"), "local m = v");
    assert_eq!(build("local function f<K: A<B>>(x: K) end"), "local function f(x) end");
    // A shift elsewhere stays a shift.
    assert_eq!(build("local x: A<B> = 1 >> 2"), "local x = 1 >> 2");
}

#[test]
fn type_statements() {
    assert_eq!(build("type Side = 'client' | 'server'\nprint(1)"), "\nprint(1)");
    assert_eq!(build("type Map<V> = table<string, V>"), "");
    let src = "interface Item {\n    name: string,\n    price: number\n    count?: integer;\n    [string]: any\n}\nprint(1)";
    assert_eq!(build(src), "\n\n\n\n\n\nprint(1)");
    let src = "interface Shop<T> extends Base, Other<T> {\n    private items: table<string, T>,\n    buy: fun(self: Shop, name: string): boolean,\n    protected: boolean,\n}";
    assert_eq!(build(src), "\n\n\n\n");
    // Comments above a type statement stay; comments inside it go with it.
    assert_eq!(build("-- licence\n---@deprecated\ntype A = B -- note\nprint(1)"), "-- licence\n---@deprecated\n -- note\nprint(1)");
    assert_eq!(build("interface A {\n    -- inside\n    a: T\n}"), "\n\n\n");
    // Members need no separator; an optional type may come before an index member.
    build("interface A {\n    a: T?\n    [string]: V\n    b?: fun(): R\n    end: number\n}");
}

#[test]
fn casts() {
    assert_eq!(build("local x = y as string"), "local x = y");
    assert_eq!(build("local x = a + b as number"), "local x = a + b");
    assert_eq!(build("f(x as T, (y as U).z)"), "f(x, (y).z)");
    assert_eq!(build("local x = y as A as B"), "local x = y");
    assert!(kinds("local x = a + b as number").contains(&CAST_EXPR));
    // `as` on the next line, or not followed by a type, is a name, as in Lua.
    assert!(!kinds("local x = y\nas(z)").contains(&CAST_EXPR));
    assert!(!kinds("local as = 1; as = as + 1").contains(&CAST_EXPR));
    // `as` ending the line: a call of `as` on the next line stays Lua; before
    // the end of the file or a name or keyword (no Lua either) it is a cast
    // with its type missing, reported at `as`.
    assert!(!kinds("local x = y as\n(z)").contains(&CAST_EXPR));
    for src in ["local x = y as", "local x = y as\nprint(x)", "local x = y as\nlocal z = 1"] {
        err(src);
        let p = parse_tlua(src);
        assert!(kinds(src).contains(&CAST_EXPR), "{src:?}");
        let at = usize::from(p.errors()[0].range.start());
        assert_eq!(&src[..at].lines().count(), &1, "{src:?}: {:?}", p.errors());
        assert_eq!(p.errors()[0].code, "MISS_TYPE", "{src:?}");
    }
}

#[test]
fn newline_call_is_kept_apart() {
    // Lua reads `v` newline `(g)(x)` as one call: a `;` keeps the statements apart.
    assert_eq!(build("local x = v as T\n(g)(x)"), "local x = v;\n(g)(x)");
    assert_eq!(build("x = y\ntype A = B\n(g)(x)"), "x = y\n;\n(g)(x)");
    assert_eq!(build("x = y\ninterface A { a: B }\n(g)(x)"), "x = y\n;\n(g)(x)");
    // A return type ends at the `(`: the body starts there.
    assert_eq!(build("function f(): T\n(g)(x) end"), "function f()\n(g)(x) end");
    // No `;` where nothing follows that could continue the expression.
    assert_eq!(build("local x = v as T\nprint(x)"), "local x = v\nprint(x)");
}

#[test]
fn lines_and_spaces() {
    let src = "local function f(\n    a: {\n        x: T,\n    },\n    b: U\n): R\nend";
    assert_eq!(build(src), "local function f(\n    a\n\n,\n    b\n)\nend");
    assert_eq!(build("local x = (y as T)or z"), "local x = (y)or z");
    assert_eq!(build("local x: T--c\n= 1"), "local x--c\n= 1");
    // CRLF input keeps its line breaks.
    assert_eq!(build("type A = {\r\n  a: B\r\n}\r\nprint(1)"), "\r\n\r\n\r\nprint(1)");
}

/// The example of `docs/TLUA.md`, input and output verbatim.
#[test]
fn spec_example() {
    let src = "-- shop.tlua\ninterface Item {\n    name: string,\n    price: number,\n    count?: integer,\n}\n\nlocal function buy(src: integer, item: Item, amount: integer): boolean\n    local money <const>: number = GetMoney(src)\n    return money >= item.price * amount\nend\n";
    let out = "-- shop.tlua\n\n\n\n\n\n\nlocal function buy(src, item, amount)\n    local money <const> = GetMoney(src)\n    return money >= item.price * amount\nend\n";
    assert_eq!(build(src), out);
}

#[test]
fn lua_stays_lua() {
    // Every `.lua` reads the same as `.tlua`: no word of `.tlua` is reserved.
    for src in [
        "local type = type(x); type = 1; local interface, extends, as, fun = 1, 2, 3, 4",
        "print(type, interface)",
        "x = type\ninterface = 1",
        "local x = y\nas(z)",
        "f(as, fun)",
        "local t = { type = 1, as = 2 }",
        "return as",
        "local a = b < c and d > e",
        "local x = a >> 2 >= b",
        "x = t?.a?[b]",
        // `import {a}` / `from 'x'` on two lines are two calls, as in Lua.
        "import {a}\nfrom 'x'",
        "import(x) from(y)",
        "local import, export, from = 1, 2, 3\nexport = import",
        "from 'x'",
        "local declare, event, state = 1, 2, 3\ndeclare = event\nprint(state.x)",
        "declare(event)",
    ] {
        let (l, t) = (parse(src), parse_tlua(src));
        assert_eq!(l.green(), t.green(), "{src:?} parses differently as .tlua");
        assert_eq!(l.errors(), t.errors(), "{src:?}");
        assert_eq!(erase(&t), src);
    }
}

#[test]
fn declarations() {
    for (src, kw) in [
        ("declare event 'shop:buy'(item: string, amount?: integer)", EVENT_KW),
        ("declare event 'shop:open'()", EVENT_KW),
        ("declare state player.job: { name: string, grade: integer }", STATE_KW),
        ("declare export 'tgiann-shop'.getPrice(item: string): number", EXPORT_KW),
        ("declare global config: { lang: string }", GLOBAL_KW),
    ] {
        let p = parse_tlua(src);
        assert!(p.errors().is_empty(), "{src:?}: {:?}", p.errors());
        let stat = p.syntax().descendants().find(|n| n.kind() == DECLARE_STAT).unwrap_or_else(|| panic!("{src:?}\n{}", p.debug_tree()));
        let toks: Vec<SyntaxKind> = stat.children_with_tokens().filter_map(|x| x.into_token()).filter(|t| !t.kind().is_trivia()).map(|t| t.kind()).take(2).collect();
        assert_eq!(toks, [DECLARE_KW, kw], "{src:?}");
        assert_eq!(build(src), "", "{src:?}");
    }
    // Erased whole, the lines kept.
    let src = "declare event 'a:b'(\n    a: string,\n    b: integer\n)\ndeclare state global.weather: string\nprint(1)";
    assert_eq!(build(src), "\n\n\n\n\nprint(1)");
    // Without the shape after it, `declare` is a name.
    for src in ["declare 'x'", "declare event", "declare state = 1", "declare(x)", "declare.event = 1", "declare global = 1", "declare global x = 1"] {
        assert!(!kinds(src).contains(&DECLARE_STAT), "{src:?}");
    }
    err("declare state player.job");
    err("declare state vehicle.fuel: number");
    build("declare state entity.fuel: number\ndeclare state global.weather: string");
    err("declare event 'x'(a: )");
}

#[test]
fn modules() {
    let k = kinds("import { a, b as c } from './x'");
    assert_eq!((k.iter().filter(|&&k| k == IMPORT_STAT).count(), k.iter().filter(|&&k| k == IMPORT_ITEM).count()), (1, 2));
    let k = kinds("import * as m from '../shared/x'");
    assert!(k.contains(&IMPORT_STAT) && k.contains(&IMPORT_ITEM));
    // `export` is a token inside the statement it exports.
    for (src, stat) in [
        ("export function f(a: integer): integer return a end", FUNCTION_STAT),
        ("export local x: integer, y = 1, 2", LOCAL_STAT),
        ("export type A = string", TYPE_ALIAS_STAT),
        ("export interface I { a: string }", INTERFACE_STAT),
    ] {
        let p = parse_tlua(src);
        assert!(p.errors().is_empty(), "{src:?}: {:?}", p.errors());
        let node = p.syntax().descendants().find(|n| n.kind() == stat).unwrap_or_else(|| panic!("{src:?}\n{}", p.debug_tree()));
        assert_eq!(node.first_token().map(|t| t.kind()), Some(EXPORT_KW), "{src:?}");
    }
    // Exported types are erased whole.
    assert_eq!(build("export type A = string\nexport interface I { a: A }\nprint(1)"), "\n\nprint(1)");
    err("import { a } from x");
    err("import * as from './x'");
}

#[test]
fn edits_keep_lines() {
    let src = "export local x = 1\nprint(x)\n";
    let p = parse_tlua(src);
    let kw = p.syntax().descendants_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == EXPORT_KW).unwrap();
    let end = kw.text_range().end() + rowan::TextSize::from(1);
    let edits = vec![
        (rowan::TextRange::empty(0.into()), "local m = {} ".to_string()),
        (rowan::TextRange::new(kw.text_range().start(), end), String::new()),
        (rowan::TextRange::empty(rowan::TextSize::from(18)), " m.x = x;".to_string()),
    ];
    assert_eq!(crate::erase_with(&p, &edits), "local m = {} local x = 1 m.x = x;\nprint(x)\n");
}

#[test]
fn errors() {
    err("local x: = 1");
    err("local x: A<B = 1");
    err("type = 1 type A");
    // Without parentheses a `fun` returns one value: `B` is a second local here.
    assert_eq!(kinds("local f: fun(): A, B = g").iter().filter(|&&k| k == LOCAL_NAME).count(), 2);
    err("local function f(a: ) end");
    err("interface A extends B");
    // An unclosed body reports once and the statements after it still parse.
    let p = parse_tlua("interface A {\n    a: T\nlocal x = 1\nprint(x)");
    assert_eq!(p.errors().len(), 1, "{:?}", p.errors());
    assert!(p.syntax().descendants().any(|n| n.kind() == LOCAL_STAT));
    // Types are `.tlua` only.
    assert!(!parse("local x: number = 1").errors().is_empty());
}
