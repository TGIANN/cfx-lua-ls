use super::*;

fn write(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

#[test]
fn global_constructor_another_file_writes_is_not_read_as_a_local_one() {
    // `Items = { ... }` looped in its file: its values are the
    // constructor's only while no other file writes the global or a field.
    let root = std::env::temp_dir().join(format!("cfx-ws-gctor-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "server_scripts { 'items.lua', 'more.lua' }\n");
    let text = "Items = { bread = 'b' }\nfor _, it in pairs(Items) do\n    local n = it + 1\n    print(n)\nend\n";
    write(&root, "app/items.lua", text);
    let path = root.join("app/items.lua");
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let codes = |ws: &Workspace| -> Vec<String> {
        lint_file(ws, &path, &p, text, &n, &LintConfig { strict: true, ..LintConfig::default() })
            .into_iter()
            .map(|l| l.code.to_string())
            .filter(|c| c == "type/bad-operand")
            .collect()
    };
    write(&root, "app/more.lua", "print(Items)\n");
    assert_eq!(codes(&Workspace::scan(std::slice::from_ref(&root))), ["type/bad-operand"]);
    write(&root, "app/more.lua", "Items.water = 5\n");
    assert!(codes(&Workspace::scan(std::slice::from_ref(&root))).is_empty());
    write(&root, "app/more.lua", "---@param k string\nlocal function add(k) Items[k] = 5 end\nadd('x')\n");
    assert!(codes(&Workspace::scan(std::slice::from_ref(&root))).is_empty());
    // An escrowed file may write it.
    write(&root, "app/more.lua", "FXAP\u{1}\u{2}");
    assert!(codes(&Workspace::scan(std::slice::from_ref(&root))).is_empty());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn method_overload_of_another_file_takes_the_receiver_as_self() {
    let root = std::env::temp_dir().join(format!("cfx-ws-ovl-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "server_scripts { 'reg.lua', 'use.lua' }\n");
    write(
        &root,
        "app/reg.lua",
        "---@alias InvId number|string\n---@class Inv\n---@field invId InvId\n---@class ClotheInv : Inv\n---@field invId number\n\n---@class Registry\nlocal Registry = {}\nRegistry.__index = Registry\n---@overload fun(self: Registry, id: InvId, kind: \"clothe\"): ClotheInv?\n---@param id InvId\n---@param kind? string\n---@return Inv?\nfunction Registry:get(id, kind) return nil end\n---@return Registry\nfunction Registry:new() return setmetatable({}, self) end\nInvs = Registry:new()\n",
    );
    // `Invs:get(1, 'clothe')` picks the overload (its `self` is the
    // receiver), as LuaLS does; `Invs:get(1)` the function itself.
    let text = "---@param src number\nlocal function sync(src) print(src) end\nlocal a = Invs:get(1, 'clothe')\nif a then sync(a.invId) end\nlocal b = Invs:get(1)\nif b then sync(b.invId) end\n";
    write(&root, "app/use.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/use.lua");
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let lines: Vec<usize> = lint_file(&ws, &path, &p, text, &n, &LintConfig::default())
        .into_iter()
        .filter(|l| l.code == "param-type-mismatch")
        .map(|l| text[..usize::from(l.range.start())].matches('\n').count() + 1)
        .collect();
    assert_eq!(lines, [6], "{lines:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

/// `(line, code, text)` of a file's diagnostics of `codes`.
fn coded(root: &Path, rel: &str, codes: &[&str]) -> Vec<(usize, String, String)> {
    let ws = Workspace::scan(&[root.to_path_buf()]);
    let path = root.join(rel);
    let text = std::fs::read_to_string(&path).unwrap();
    let p = crate::parse(&text);
    let n = crate::names(&p, &text);
    let base = LintConfig::default();
    let config = base.for_file();
    lint_file(&ws, &path, &p, &text, &n, &config)
        .into_iter()
        .filter(|l| codes.contains(&l.code))
        .map(|l| {
            (
                text[..usize::from(l.range.start())].matches('\n').count() + 1,
                l.code.to_string(),
                text[l.range].to_string(),
            )
        })
        .collect()
}

#[test]
fn field_written_on_a_class_global_elsewhere_is_no_injection() {
    let root = std::env::temp_dir().join(format!("cfx-ws-clsglobal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_script 'player.lua'\nclient_script 'client.lua'\nserver_script 'server.lua'\n",
    );
    write(&root, "app/player.lua", "Framework = {}\n---@class Player\nFramework.Player = { Name = '' }\n");
    write(&root, "app/client.lua", "Framework.Player.Identifier = 'x'\n");
    // `Identifier` is written on `Framework.Player` (the class's own table)
    // in another file: defined, as LuaLS says; `source` is not.
    let text =
        "---@param p Player\nlocal function fill(p)\n    p.Identifier = 'y'\n    p.source = 1\nend\nreturn fill\n";
    write(&root, "app/server.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/server.lua");
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let found: Vec<&str> = lint_file(&ws, &path, &p, text, &n, &LintConfig::default())
        .into_iter()
        .filter(|l| l.code == "inject-field")
        .map(|l| &text[l.range])
        .collect();
    assert_eq!(found, ["source"], "{found:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn flow_budget_is_per_check() {
    let root = std::env::temp_dir().join(format!("cfx-ws-budget-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "client_scripts { 'x.lua' }\n");
    let head = "---@class P\n---@field a integer\n\n---@param p P\nlocal function f(p)\n    local v\n";
    let ws_lints = |text: &str| {
        write(&root, "app/x.lua", text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        lint_file(&ws, &root.join("app/x.lua"), &p, text, &n, &LintConfig::default())
            .into_iter()
            .filter(|l| matches!(l.code, "undefined-field" | "flow-budget"))
            .map(|l| (l.code, text[..l.range.start().into()].lines().count()))
            .collect::<Vec<_>>()
    };
    // 400 reads, each walking back over the ones before it: more than one
    // budget in all, each within its own. The typo at the end is found.
    let many = format!("{head}{}    return p.lable\nend\nreturn f\n", "    v = p.a\n".repeat(400));
    assert_eq!(ws_lints(&many), [("undefined-field", 407)]);
    // One read walking back over more than a budget: no answer from a
    // half-followed flow, a notice there instead.
    let long = format!("{head}{}    return p.lable\nend\nreturn f\n", "    v = 1\n".repeat(25_000));
    assert_eq!(ws_lints(&long), [("flow-budget", 25_007)]);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn need_check_nil_on_each_local_of_a_list() {
    let root = std::env::temp_dir().join(format!("cfx-ws-ncnlist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "client_scripts { 'set.lua', 'a.lua' }\n");
    write(
        &root,
        "app/set.lua",
        "---@class Slot\n---@field h integer\n\n---@class Set\nlocal Set = {}\nSet.__index = Set\n---@return Set\nfunction Set:new() return setmetatable({}, self) end\n---@param hand integer\n---@return Slot|nil\nfunction Set:mySlot(hand) return nil end\n\nLinks = Set:new()\n",
    );
    // Both locals of one statement, the second read on the right of `or`
    // (LuaLS reports both).
    let text = "local r, l = Links:mySlot(1), Links:mySlot(2)\nlocal x = r.h ~= 1 or l.h ~= 2\nprint(x)\n";
    write(&root, "app/a.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/a.lua");
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let found: Vec<&str> = lint_file(&ws, &path, &p, text, &n, &LintConfig::default())
        .into_iter()
        .filter(|l| l.code == "need-check-nil")
        .map(|l| &text[l.range])
        .collect();
    assert_eq!(found, ["r", "l"], "{found:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

/// A documented method of another file without `---@return` whose
/// `return` gives a value no type is read from (`return count`) gives
/// something unknown, not nothing; one that returns nothing still gives nil.
#[test]
fn method_returning_a_local_without_return_doc() {
    let root = std::env::temp_dir().join(format!("cfx-ws-method-local-return-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "server_scripts { 'c.lua', 'm.lua', 'u.lua' }\n");
    write(&root, "app/c.lua", "---@class Shelf\nShelf = {}\n");
    write(
        &root,
        "app/m.lua",
        "---@param kind string\nfunction Shelf:stock(kind)\n    local count = #kind\n    return count\nend\n\n---@param kind string\nfunction Shelf:show(kind)\n    print(kind)\nend\n",
    );
    write(
        &root,
        "app/u.lua",
        "---@param n number\n---@return number\nlocal function take(n) return n end\n\n---@type Shelf\nlocal q = Shelf\ntake(q:stock('a'))\ntake(q:show('a'))\n",
    );
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let mut config = LintConfig { strict: true, ..LintConfig::default() };
    config.make_strict(false);
    let path = root.join("app/u.lua");
    let text = std::fs::read_to_string(&path).unwrap();
    let p = crate::parse(&text);
    let n = crate::names(&p, &text);
    let config = config.for_file();
    let found: Vec<String> = lint_file(&ws, &path, &p, &text, &n, &config)
        .into_iter()
        .filter(|l| l.code == "param-type-mismatch")
        .map(|l| text[l.range].to_string())
        .collect();
    assert_eq!(found, ["q:show('a')"]);
    std::fs::remove_dir_all(&root).unwrap();
}

/// `io.readdir` is CfxLua's, and `_G.X` reads a global another file sets:
/// neither is an undefined field of the library's `iolib` / `_G`.
#[test]
fn cfxlua_io_readdir_and_g_fields() {
    let root = std::env::temp_dir().join(format!("cfx-ws-readdir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "client_scripts { 'a.lua', 'b.lua' }\n");
    write(&root, "app/a.lua", "_G.SOME_SETTINGS = { KEY = 1 }\n");
    let text = "---@param path string\nlocal function list(path)\n    local dir = io.readdir(path)\n    if dir then\n        for line in dir:lines() do print(line) end\n        dir:close()\n    end\n    print(_G.SOME_SETTINGS.KEY)\nend\nlist('x')\n";
    write(&root, "app/b.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/b.lua");
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let config = LintConfig::default();
    let config = config.for_file();
    let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
        .into_iter()
        .filter(|l| l.code == "undefined-field")
        .map(|l| (l.code, &text[l.range]))
        .collect();
    assert_eq!(found, []);
    std::fs::remove_dir_all(&root).unwrap();
}

/// A `---@class` on a table built inside a function: its members are the
/// functions it holds, as with one at the top of the file.
#[test]
fn class_on_a_table_built_in_a_function() {
    let root = std::env::temp_dir().join(format!("cfx-ws-inner-class-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\n");
    let text = "---@param n integer\n---@return InnerApi\nlocal function build(n)\n    ---@param x integer\n    ---@return integer\n    local function f(x) return x + n end\n    ---@class InnerApi\n    local api = { f = f }\n    return api\nend\n---@class Holder\n---@field api InnerApi\n---@type Holder\nlocal h = { api = build(1) }\n---@type string\nlocal r = h.api.f(2)\nlocal M = {}\n---@return integer\nfunction M.g() return 1 end\n---@class TopApi\nlocal top = { g = M.g }\n---@type string\nlocal s = top.g()\nprint(r, s)\n";
    write(&root, "app/a.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/a.lua");
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let mut config = LintConfig { strict: true, ..LintConfig::default() };
    config.make_strict(false);
    let config = config.for_file();
    let found: Vec<(&str, &str)> = lint_file(&ws, &path, &p, text, &n, &config)
        .into_iter()
        .filter(|l| matches!(l.code, "assign-type-mismatch" | "no-unknown"))
        .map(|l| (l.code, &text[l.range]))
        .collect();
    assert_eq!(found, [("assign-type-mismatch", "r"), ("assign-type-mismatch", "s")]);
    std::fs::remove_dir_all(&root).unwrap();
}

/// Another file's function with `---@overload`s: a call picks by the
/// documented parameters, as in the function's own file; the body testing
/// a parameter for nil does not make the function itself fit fewer
/// arguments.
#[test]
fn another_files_overload_is_picked_by_documented_parameters() {
    let root = std::env::temp_dir().join(format!("cfx-ws-ext-overload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "server_scripts { 'a.lua', 'b.lua' }\n");
    write(
        &root,
        "app/a.lua",
        "---@overload fun(s: string): string[]\n---@param s string\n---@param id integer\n---@return integer?\nfunction Find22(s, id)\n    if id then return id end\n    return { s }\nend\n",
    );
    let text =
        "---@type string[]\nlocal all = Find22('x')\n---@type integer?\nlocal one = Find22('x', 1)\nprint(all, one)\n";
    write(&root, "app/b.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/b.lua");
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let mut config = LintConfig { strict: true, ..LintConfig::default() };
    config.make_strict(false);
    let found: Vec<String> = lint_file(&ws, &path, &p, text, &n, &config)
        .into_iter()
        .map(|l| format!("{} {}", l.code, &text[l.range]))
        .collect();
    assert!(found.is_empty(), "{found:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

/// `---@class (exact)` stays nominal: only an `interface` is a shape.
#[test]
fn exact_class_is_not_structural() {
    let root = std::env::temp_dir().join(format!("cfx-ws-exact-nominal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\n");
    let text = "---@class (exact) Box13\n---@field id number\n\n---@class Tag13\n---@field id number\n\n---@param b Box13\nlocal function take(b) print(b) end\n---@type Tag13\nlocal t = { id = 1 }\ntake(t)\n";
    write(&root, "app/a.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/a.lua");
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let config = LintConfig::default();
    let config = config.for_file();
    let found: Vec<&str> = lint_file(&ws, &path, &p, text, &n, &config)
        .into_iter()
        .filter(|l| l.code == "param-type-mismatch")
        .map(|l| &text[l.range])
        .collect();
    assert_eq!(found, ["t"]);
    std::fs::remove_dir_all(&root).unwrap();
}

/// A folder's files are taken in name order, as Windows lists them.
#[test]
fn files_are_walked_in_name_order() {
    let root = std::env::temp_dir().join(format!("cfx-ws-walk-order-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for f in [
        "r/B.lua",
        "r/a_b.lua",
        "r/sub/x.lua",
        "r/ab.lua",
        "r/fxmanifest.lua",
        "r/a.lua",
        "r/sub-a/y.lua",
        "r/straße.lua",
        "r/strasse2.lua",
    ] {
        write(&root, f, "");
    }
    let (mut manifests, mut lua, mut sql, mut pages) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    walk(&root, &mut manifests, &mut lua, &mut sql, &mut pages);
    let got: Vec<String> =
        lua.iter().map(|p| p.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/")).collect();
    // `ß` has no one-letter upper case: it stays, after the ASCII letters.
    assert_eq!(
        got,
        [
            "r/a.lua",
            "r/ab.lua",
            "r/a_b.lua",
            "r/B.lua",
            "r/fxmanifest.lua",
            "r/strasse2.lua",
            "r/straße.lua",
            "r/sub/x.lua",
            "r/sub-a/y.lua"
        ]
    );
    std::fs::remove_dir_all(&root).unwrap();
}

/// A global another file sets from a call (`G5 = mk()`, an export
/// `exports.lib:Social()`, through a global holding the exports `Lib =
/// exports.lib`): every write gives a class, so other files read it as
/// that class (LuaLS for the local function; it does not know exports).
/// A global some write gives another value stays untyped.
#[test]
fn global_set_from_a_call_in_another_file() {
    let root = std::env::temp_dir().join(format!("cfx-ws-call-global-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "lib/fxmanifest.lua", "server_scripts { 's.lua' }\n");
    write(
        &root,
        "lib/s.lua",
        "---@class SocialApi\n---@field count integer\nlocal api = { count = 1 }\n---@return SocialApi\nlocal function Social() return api end\nexports('Social', Social)\n",
    );
    write(
        &root,
        "app/fxmanifest.lua",
        "dependency 'lib'\nserver_scripts { 'a.lua', 'c.lua', 'b.lua', 'e.lua', 'f.lua' }\n",
    );
    write(
        &root,
        "app/a.lua",
        "---@return SocialApi\nlocal function mk() return { count = 1 } end\nG5 = mk()\nMixed = mk()\nSocial3 = exports.lib:Social()\nLib = exports.lib\nSocial = Lib:Social()\nOpen = mk()\nUnknown = mk()\n",
    );
    write(&root, "app/c.lua", "Mixed = 5\nOpen = {}\nUnknown = Lib:Other()\n");
    let b = "print(G5.nope, Social3.nope, Social.nope, Mixed.nope, G5.count)\n";
    write(&root, "app/b.lua", b);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/b.lua");
    let p = crate::parse(b);
    let n = crate::names(&p, b);
    let got: Vec<String> = lint_file(&ws, &path, &p, b, &n, &LintConfig::default())
        .into_iter()
        .filter(|l| l.code == "undefined-field")
        .map(|l| {
            b[..usize::from(l.range.start())]
                .rsplit(['(', ' '])
                .next()
                .unwrap_or_default()
                .trim_end_matches('.')
                .to_string()
        })
        .collect();
    // `Mixed` is `SocialApi|integer`: no field on either.
    assert_eq!(got, ["G5", "Social3", "Social", "Mixed"]);
    let overlay = crate::api::file_api(&p, b, &n);
    // `Open` and `Unknown` have one write that gives no class (a table,
    // an unknown export): untyped.
    let globals = ws.ext_globals(
        &path,
        None,
        &overlay,
        &["G5".to_string(), "Mixed".to_string(), "Lib".to_string(), "Open".to_string(), "Unknown".to_string()],
    );
    let view: Vec<(String, String)> = globals.iter().map(|(g, t)| (g.clone(), crate::luacats::view(t))).collect();
    assert_eq!(
        view,
        [("G5".to_string(), "SocialApi".to_string()), ("Mixed".to_string(), "SocialApi|integer".to_string())]
    );
    // A file that writes the global itself reads its own value (one
    // bridge file of several loaded at run time): no other file's call
    // joins it, under `cfx.strict` either.
    write(
        &root,
        "app/f.lua",
        "---@class BrB\n---@field items table\nlocal BrB = {}\n---@return BrB\nfunction BrB.new() return setmetatable({}, { __index = BrB }) end\nActive = BrB.new()\n",
    );
    let e = "---@class BrA\n---@field inventories table\nlocal BrA = {}\n---@return BrA\nfunction BrA.new() return setmetatable({}, { __index = BrA }) end\nActive = BrA.new()\nRegisterNetEvent('x', function() Active.inventories.x = 1 end)\n";
    write(&root, "app/e.lua", e);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/e.lua");
    let p = crate::parse(e);
    let n = crate::names(&p, e);
    let strict = LintConfig { strict: true, ..LintConfig::default() };
    let got: Vec<String> = lint_file(&ws, &path, &p, e, &n, &strict)
        .into_iter()
        .filter(|l| l.code == "undefined-field")
        .map(|l| l.message)
        .collect();
    assert!(got.is_empty(), "{got:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

/// inject-field on a union of classes: a field no member has, unless a
/// member is `table` / `any` (LuaLS's `skipCheckClass`); a primitive
/// member has no fields. The message names the union, as LuaLS.
#[test]
fn inject_field_on_a_union_of_classes() {
    let root = std::env::temp_dir().join(format!("cfx-ws-union-inject-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "server_scripts { 'a.lua' }\n");
    let src = "---@class A1\n---@field x integer\n---@class L1\n---@field y integer\n\n---@param a A1|L1\n---@param b A1|L1\n---@param c A1|table\n---@param d A1|any\n---@param s A1|string\n---@param n A1|L1|nil\nlocal function f(a, b, c, d, s, n)\n    a.za = 1\n    b.x = 2\n    c.zc = 1\n    d.zd = 1\n    s.zs = 1\n    n.zn = 1\nend\nf({ x = 1 }, { x = 1 }, {}, 1, 's', nil)\n";
    write(&root, "app/a.lua", src);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/a.lua");
    let p = crate::parse(src);
    let n = crate::names(&p, src);
    let got: Vec<(String, String)> = lint_file(&ws, &path, &p, src, &n, &LintConfig::default())
        .into_iter()
        .filter(|l| l.code == "inject-field")
        .map(|l| (src[l.range].to_string(), l.message))
        .collect();
    let names: Vec<&str> = got.iter().map(|(f, _)| f.as_str()).collect();
    assert_eq!(names, ["za", "zs", "zn"], "{got:?}");
    assert_eq!(
        got[0].1,
        "Fields cannot be injected into the reference of `A1|L1` for `za`. To do so, use `---@class` for `a`."
    );
    std::fs::remove_dir_all(&root).unwrap();
}

/// A class table on a path (`lib.ped = lib.class('Ped')` under `---@class
/// Ped : OxClass`): its own code reads the parent's protected members
/// (`lib.ped.__name`), as LuaLS's `getDefinedClass` on the path; a value
/// only typed as the class does not.
#[test]
fn protected_field_on_path_class_tables() {
    let root = std::env::temp_dir().join(format!("cfx-ws-invisible-paths-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "shared_scripts { 'class.lua', 'cls.lua' }\nclient_scripts { 'foo.lua' }\n");
    write(
        &root,
        "app/class.lua",
        "---@class OxClass\n---@field protected __name string\n---@field protected super? fun(self: OxClass, ...: any)\nlocal mixins = {}\nlib = {}\n---@return OxClass\nfunction lib.class(name, parent) return mixins end\n",
    );
    let cls = "---@class Ped : OxClass\nlib.ped = lib.class('Ped')\nlib.ped.type = lib.ped.__name\n";
    write(&root, "app/cls.lua", cls);
    let foo = "---@type Ped\nlocal x\nprint(x.__name)\n";
    write(&root, "app/foo.lua", foo);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let found = |file: &str, text: &str| -> Vec<String> {
        let path = root.join("app").join(file);
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        lint_file(&ws, &path, &p, text, &n, &LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "invisible")
            .map(|l| text[l.range].to_string())
            .collect()
    };
    assert_eq!(found("cls.lua", cls), Vec::<String>::new());
    assert_eq!(found("foo.lua", foo), ["__name"]);
    std::fs::remove_dir_all(&root).unwrap();
}

/// A value of a class another file binds to a local takes the class's
/// functions written there with `.` as well as its `:` methods.
#[test]
fn dot_functions_of_a_class_of_another_file() {
    let root = std::env::temp_dir().join(format!("cfx-ws-dot-class-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "server_script 'a.lua'\nserver_script 'b.lua'\n");
    write(
        &root,
        "app/a.lua",
        "---@class C\nlocal C = {}\n---@return number\nfunction C.get() return 1 end\n---@return number\nfunction C:name() return 2 end\nreturn C\n",
    );
    let text = "---@param x C\nlocal function f(x)\n    ---@type string\n    local s = x.get()\n    ---@type string\n    local t = x:name()\n    print(s, t)\nend\nprint(f)\n";
    write(&root, "app/b.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/b.lua");
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let found: Vec<&str> = lint_file(&ws, &path, &p, text, &n, &LintConfig::default())
        .into_iter()
        .filter(|l| l.code == "assign-type-mismatch")
        .map(|l| &text[l.range])
        .collect();
    assert_eq!(found.len(), 2, "{found:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

/// A global's fields come from the files that define them, kept up to
/// date as a file changes or goes.
#[test]
fn global_fields_follow_the_files_that_define_them() {
    let root = std::env::temp_dir().join(format!("cfx-ws-owners-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_script 'a.lua'\nshared_script 'b.lua'\nshared_script 'c.lua'\nshared_script 'd.lua'\n",
    );
    write(&root, "app/a.lua", "Shop = {}\nfunction Shop.buy() return 1 end\n");
    write(&root, "app/b.lua", "function Shop.sell() return 2 end\n");
    write(&root, "app/c.lua", "print(Shop)\n");
    write(&root, "app/d.lua", "print(1)\n");
    let mut ws = Workspace::scan(std::slice::from_ref(&root));
    let c = root.join("app/c.lua");
    let fields = |ws: &Workspace| -> Vec<String> {
        ws.api_members(&c, None, &crate::api::Ref::Global("Shop".into()), &[]).into_iter().map(|m| m.name).collect()
    };
    assert_eq!(fields(&ws), ["buy", "sell"]);
    ws.update(&root.join("app/a.lua"), "Shop = {}\nfunction Shop.rent() return 1 end\n");
    assert_eq!(fields(&ws), ["rent", "sell"]);
    ws.remove(&root.join("app/b.lua"));
    assert_eq!(fields(&ws), ["rent"]);
    // A file that starts to define one.
    ws.update(&root.join("app/d.lua"), "function Shop.lend() return 3 end\n");
    assert_eq!(fields(&ws), ["lend", "rent"]);
    std::fs::remove_dir_all(&root).unwrap();
}

/// G9: a shape a `---@return` gives, read through `pcall` and `ipairs`,
/// takes no new field, from this file or another; a constructor's table
/// takes any.
#[test]
fn inject_field_on_a_returned_shape() {
    let root = std::env::temp_dir().join(format!("cfx-ws-g9-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "org/fxmanifest.lua", "server_script 'a.lua'\nserver_script 'b.lua'\nserver_script 'c.lua'\n");
    write(&root, "org/a.lua", "---@return { id: string }[]\nfunction GetOrgs() return {} end\n");
    let read = "local ok, orgs = pcall(GetOrgs)\nif ok then\n    for _, org in ipairs(orgs) do\n        org.circles = 1\n    end\nend\nlocal t = { id = 'a' }\nt.circles = 1\n";
    write(&root, "org/b.lua", read);
    let own = read.replace("circles", "rings").replace("GetOrgs", "getOrgs");
    write(
        &root,
        "org/c.lua",
        &format!("---@return {{ id: string }}[]\nlocal function getOrgs() return {{}} end\n{own}"),
    );
    let codes = ["inject-field"];
    let at = |l: usize, c: &str, s: &str| (l, c.to_string(), s.to_string());
    assert_eq!(coded(&root, "org/b.lua", &codes), [at(4, "inject-field", "circles")]);
    assert_eq!(coded(&root, "org/c.lua", &codes), [at(6, "inject-field", "rings")]);
    let _ = std::fs::remove_dir_all(&root);
}

/// G2: a class whose parent another file declares is checked against a
/// basic type; with a parent declared nowhere it is left alone (the
/// parent is `undefined-doc-class` already).
#[test]
fn class_with_a_parent_of_another_file() {
    let base = std::env::temp_dir().join(format!("cfx-ws-g2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let main = "---@class Mgr : OxClass\n---@field name string\n\n---@param m Mgr\nlocal function f(m)\n    ---@type integer\n    local i = m\n    print(i)\nend\nreturn f\n";
    for (dir, parent) in [("a", "---@class OxClass\n---@field id integer\nOxBase = {}\n"), ("b", "")] {
        write(&base, &format!("{dir}/app/fxmanifest.lua"), "shared_script 'base.lua'\nserver_script 'main.lua'\n");
        write(&base, &format!("{dir}/app/base.lua"), parent);
        write(&base, &format!("{dir}/app/main.lua"), main);
    }
    let codes = |dir: &str| -> Vec<&'static str> {
        let root = base.join(dir);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join("app/main.lua");
        let p = crate::parse(main);
        let n = crate::names(&p, main);
        lint_file(&ws, &path, &p, main, &n, &LintConfig::default()).into_iter().map(|l| l.code).collect()
    };
    assert!(codes("a").contains(&"assign-type-mismatch"), "{:?}", codes("a"));
    let b = codes("b");
    assert!(b.contains(&"undefined-doc-class") && !b.contains(&"assign-type-mismatch"), "{b:?}");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn class_fields_across_files() {
    let root = std::env::temp_dir().join(format!("cfx-ws-fields-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "r/fxmanifest.lua", "server_scripts { 'type.lua', 'class.lua', 'use.lua', 'set.lua' }\n");
    write(&root, "r/type.lua", "---@class Rec\n---@field gen integer\n---@class Other\n---@field gen integer\n");
    write(
        &root,
        "r/class.lua",
        "---@class Game\nGame = {}\nfunction Game:leave()\n    self.emptySince = os.time()\nend\n",
    );
    write(
        &root,
        "r/use.lua",
        "---@return Rec\nlocal function get() return { gen = 1 } end\n\
             ---@param rec Rec\n---@param u Rec|Other\n---@param g Game\nlocal function f(rec, u, g)\n\
             print(rec.ceil, u.stat, get().tone4, g.emptySince)\n\
             rec.gen = 'new'\n\
             local t = {}\nt[1] = {}\nend\nreturn f\n",
    );
    write(
        &root,
        "r/set.lua",
        "---@param rec Rec\nlocal function h(rec, k)\n    rec[k] = 1\n    print(rec.any)\nend\nreturn h\n",
    );
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let found = |rel: &str| {
        let path = root.join(rel);
        let text = std::fs::read_to_string(&path).unwrap();
        let p = crate::parse(&text);
        let n = crate::names(&p, &text);
        lint_file(&ws, &path, &p, &text, &n, &LintConfig::default())
            .iter()
            .filter(|l| matches!(l.code, "undefined-field" | "assign-type-mismatch"))
            .map(|l| {
                (text[..usize::from(l.range.start())].matches('\n').count() + 1, l.code, text[l.range].to_string())
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(found("r/set.lua"), []);
    let found = found("r/use.lua");
    // A computed write on another table hides nothing; `rec[k] = v` may set
    // any field of `Rec`. A union none of whose classes has the field, a
    // documented call's result, a field of a class of another file written
    // wrong, a field a method of another file writes on `self` (known).
    assert_eq!(
        found,
        [
            (7, "undefined-field", "ceil".to_string()),
            (7, "undefined-field", "stat".to_string()),
            (7, "undefined-field", "tone4".to_string()),
            (8, "assign-type-mismatch", "rec.gen".to_string()),
        ],
        "{found:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn branches_of_a_shared_file_read_their_side() {
    // `Api` declares `notif` per side: a field on the server, a documented
    // function the client writes. A shared file's `if not
    // IsDuplicityVersion()` branch runs on the client, its `else` and a
    // function after an early `return` on the server.
    let root = std::env::temp_dir().join(format!("cfx-ws-branch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "r/fxmanifest.lua",
        "shared_scripts { 'import.lua', 'sh.lua' }\nclient_scripts { 'c_types.lua', 'c_notif.lua' }\nserver_scripts { 's_types.lua' }\n",
    );
    write(&root, "r/import.lua", "---@class Api\nApi = {}\n");
    write(&root, "r/c_types.lua", "---@class Api\n---@field get fun(): string?\n");
    write(
        &root,
        "r/c_notif.lua",
        "---@param msg string\n---@param kind? string\n---@param time? number\nApi.notif = function(msg, kind, time) print(msg, kind, time) end\n",
    );
    write(
        &root,
        "r/s_types.lua",
        "---@class Player\n\n---@class Api\n---@field notif fun(player: Player|integer, text: string, kind?: string, time?: integer)\n",
    );
    let text = "if not IsDuplicityVersion() then\n    ---@param msg string\n    ---@param kind? string\n    ---@param time? integer\n    function Notify(msg, kind, time)\n        Api.notif(msg, kind, time)\n    end\nelse\n    ---@param src integer\n    ---@param msg string\n    function NotifyPlayer(src, msg)\n        Api.notif(src, msg)\n    end\nend\n\nlocal function wrong()\n    if IsDuplicityVersion() then return end\n    Api.notif(1, 'x')\nend\nreturn wrong\n";
    write(&root, "r/sh.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("r/sh.lua");
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let strict = LintConfig { strict: true, ..Default::default() };
    let found: Vec<(usize, &str)> = lint_file(&ws, &path, &p, text, &n, &strict)
        .iter()
        .filter(|l| l.code == "param-type-mismatch")
        .map(|l| (text[..l.range.start().into()].lines().count(), l.code))
        .collect();
    // Only the call after the early return is wrong: it runs on the
    // client, whose `msg` gets an integer.
    assert_eq!(found, [(18, "param-type-mismatch")], "{found:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn class_fields_follow_the_side() {
    // `Api` types each side's functions in its own file: the client file
    // does not take the server's `notif`. `Def` only the server declares:
    // the client file that receives one still reads it.
    let root = std::env::temp_dir().join(format!("cfx-ws-side-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "r/fxmanifest.lua", "client_scripts { 'c_types.lua', 'c.lua' }\nserver_scripts { 's_types.lua' }\n");
    write(
        &root,
        "r/s_types.lua",
        "---@class Api\n---@field notif fun(player: integer, text: string)\n---@class Def\n---@field x integer\n",
    );
    write(&root, "r/c_types.lua", "---@class Api\n---@field get fun(): integer\n");
    write(
        &root,
        "r/c.lua",
        "---@param a Api\n---@param d Def\nlocal function f(a, d)\n    ---@param msg string\n    a.notif = function(msg) print(msg) end\n    print(d.x, d.y)\nend\nreturn f\n",
    );
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("r/c.lua");
    let text = std::fs::read_to_string(&path).unwrap();
    let p = crate::parse(&text);
    let n = crate::names(&p, &text);
    let strict = LintConfig { strict: true, ..Default::default() };
    let found: Vec<(&str, String)> = lint_file(&ws, &path, &p, &text, &n, &strict)
        .iter()
        .filter(|l| matches!(l.code, "undefined-field" | "assign-type-mismatch"))
        .map(|l| (l.code, text[l.range].to_string()))
        .collect();
    assert_eq!(found, [("undefined-field", "y".to_string())], "{found:?}");
    let _ = std::fs::remove_dir_all(&root);
}

/// The admin lib's side modules load at the script's `AdminPanel.Define`
/// call: their globals are nil in code that runs before it.
#[test]
fn load_order_admin_lib_side_modules_wait_for_define() {
    let root = std::env::temp_dir().join(format!("cfx-ws-order-admin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "tgiann-lib/fxmanifest.lua", "files { 'adminPanel/**.lua' }\n");
    write(
        &root,
        "tgiann-lib/adminPanel/init.lua",
        "AdminPanel = {}\nlocal MODULES = {\n    shared = { \"shared/main.lua\" },\n    server = { \"server/budget.lua\" },\n}\nprint(MODULES)\n",
    );
    write(&root, "tgiann-lib/adminPanel/shared/main.lua", "AdminShared = {}\n");
    write(&root, "tgiann-lib/adminPanel/server/budget.lua", "AdminBudget = {}\n");
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_scripts { '@tgiann-lib/adminPanel/init.lua', 'early.lua', 'schema.lua' }\nserver_script 'server.lua'\n",
    );
    write(&root, "app/early.lua", "print(AdminShared.a, AdminBudget.b)\n");
    write(&root, "app/schema.lua", "print(AdminBudget.c)\nAdminPanel.Define({})\nprint(AdminBudget.d)\n");
    write(&root, "app/server.lua", "print(AdminBudget.e)\n");
    // No load-time `AdminPanel.Define` call: the order is not known, nothing is reported.
    write(&root, "other/fxmanifest.lua", "shared_scripts { '@tgiann-lib/adminPanel/init.lua', 'early.lua' }\n");
    write(&root, "other/early.lua", "print(AdminBudget.b)\nCreateThread(function() AdminPanel.Define({}) end)\n");
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let at = |rel: &str| {
        let path = root.join(rel);
        let text = std::fs::read_to_string(&path).unwrap();
        ws.load_order_lints(&path)
            .into_iter()
            .map(|(r, m)| (text[..r.start().into()].lines().count().max(1), text[r].to_string(), m))
            .collect::<Vec<_>>()
    };
    let early = at("app/early.lua");
    assert_eq!(early.iter().map(|(_, n, _)| n.as_str()).collect::<Vec<_>>(), ["AdminBudget"], "{early:?}");
    assert!(early[0].2.contains("AdminPanel.Define") && early[0].2.contains("schema.lua"), "{}", early[0].2);
    let schema: Vec<usize> = at("app/schema.lua").into_iter().map(|(l, _, _)| l).collect();
    assert_eq!(schema, [1]);
    assert!(at("app/server.lua").is_empty());
    assert!(at("other/early.lua").is_empty());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn load_order_reports_globals_defined_later() {
    let root = std::env::temp_dir().join(format!("cfx-ws-order-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_scripts { 'fields.lua', 'tabs/*.lua', 'main.lua' }\nclient_script 'client.lua'\nserver_scripts { 'server/b.lua', 'server/a.lua' }\n",
    );
    // fields.lua: a helper that, through a local function, reads `t`.
    write(
        &root,
        "app/fields.lua",
        "Fields = {}\nlocal A = Fields\nlocal function unit(k) return t(k) end\nfunction A.number(k) return { unit = unit(k) } end\nfunction A.later() return t('x') end\n",
    );
    // A tab file calls it while loading: `t` (main.lua) is not there yet.
    write(
        &root,
        "app/tabs/one.lua",
        "local A = Fields\nTabs = Tabs or {}\nTabs.one = { A.number('k') }\nCreateThread(function() print(t('y')) end)\nif Main then Main.go() end\n",
    );
    write(&root, "app/main.lua", "function t(k) return k end\nMain = {}\n");
    write(&root, "app/client.lua", "print(t('ok'), A_LATER)\n");
    // server/b.lua loads before server/a.lua (manifest order, not names).
    write(&root, "app/server/b.lua", "ServerA.run()\nEarly()\nfunction Early() end\n");
    write(
        &root,
        "app/server/a.lua",
        "ServerA = { run = function() end }\nlocal function load() Save() end\nfunction Save() end\nload()\n",
    );
    let mut ws = Workspace::scan(std::slice::from_ref(&root));
    let at = |rel: &str| {
        let path = root.join(rel);
        let text = std::fs::read_to_string(&path).unwrap();
        ws.load_order_lints(&path).into_iter().map(|(r, m)| (text[r].to_string(), m)).collect::<Vec<_>>()
    };
    let fields = at("app/fields.lua");
    // Reported once, at the read inside the local function, naming the tab file; `A.later` is never called.
    assert_eq!(fields.len(), 1, "{fields:?}");
    assert_eq!(fields[0].0, "t");
    assert!(
        fields[0].1.contains("tabs/one.lua")
            && fields[0].1.contains("Fields.number")
            && fields[0].1.contains("main.lua"),
        "{}",
        fields[0].1
    );
    // Guarded, run later, or defined earlier in the file: silent.
    assert!(at("app/tabs/one.lua").is_empty(), "{:?}", at("app/tabs/one.lua"));
    assert!(at("app/client.lua").is_empty());
    let b: Vec<String> = at("app/server/b.lua").into_iter().map(|(n, _)| n).collect();
    assert_eq!(b, ["ServerA", "Early"]);
    // A local function runs when it is called, not where it is written.
    assert!(at("app/server/a.lua").is_empty(), "{:?}", at("app/server/a.lua"));
    // Moving code does not change other files' findings; a new call does.
    let main = root.join("app/main.lua");
    assert!(!ws.update(
        &main,
        "

function t(k) return k end
Main = {}
"
    ));
    assert!(ws.update(
        &main,
        "function t(k) return k end
Main = {}
Fields.number('z')
"
    ));
    std::fs::remove_dir_all(&root).unwrap();
}

/// A class one imported resource declares and another imported resource
/// adds fields to: a file that sees both sees every field.
#[test]
fn class_fields_of_several_imported_resources_merge() {
    let root = std::env::temp_dir().join(format!("cfx-ws-class-merge-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "liba/fxmanifest.lua", "shared_script 'init.lua'\n");
    write(&root, "liba/init.lua", "---@class Lib\nLib = {}\n");
    write(&root, "libb/fxmanifest.lua", "shared_script 'x.lua'\n");
    write(
        &root,
        "libb/x.lua",
        "---@class Lib\n---@field Tools ToolsApi\n\n---@class ToolsApi\n---@field Round fun(): integer\n",
    );
    write(&root, "app/fxmanifest.lua", "shared_scripts { '@liba/init.lua', '@libb/x.lua' }\nclient_script 'c.lua'\n");
    let text = "---@type string\nlocal s = Lib.Tools.Round()\nprint(s)\n";
    write(&root, "app/c.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/c.lua");
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let base = LintConfig::default();
    let config = base.for_file();
    let found: Vec<(&str, &str)> =
        lint_file(&ws, &path, &p, text, &n, &config).into_iter().map(|l| (l.code, &text[l.range])).collect();
    assert_eq!(found, [("assign-type-mismatch", "s")]);
    std::fs::remove_dir_all(&root).unwrap();
}

/// tgiann-lib's admin lib: `@tgiann-lib/adminPanel/init.lua` loads the
/// modules its `MODULES` table lists, the shared ones and those of the
/// importer's side, so their `AdminPanel.*` functions are typed.
#[test]
fn tgiann_admin_lib_modules_are_seen() {
    let root = std::env::temp_dir().join(format!("cfx-ws-admin-lib-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "tgiann-lib/fxmanifest.lua", "files { 'adminPanel/**.lua' }\n");
    write(
        &root,
        "tgiann-lib/adminPanel/init.lua",
        "AdminPanel = {}\nlocal MODULES = {\n    shared = { \"shared/main.lua\" },\n    server = {\n        \"server/main.lua\",\n    },\n    client = { \"client/tools.lua\" },\n}\nprint(MODULES)\n",
    );
    write(
        &root,
        "tgiann-lib/adminPanel/shared/main.lua",
        "---@return integer\nfunction AdminPanel.Count() return 1 end\n",
    );
    write(
        &root,
        "tgiann-lib/adminPanel/server/main.lua",
        "---@return integer\nfunction AdminPanel.ServerCount() return 1 end\n",
    );
    write(
        &root,
        "tgiann-lib/adminPanel/client/tools.lua",
        "---@return integer\nfunction AdminPanel.ClientCount() return 1 end\n",
    );
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_script '@tgiann-lib/adminPanel/init.lua'\nserver_script 'server.lua'\nclient_script 'client.lua'\n",
    );
    let body = "---@type string\nlocal a = AdminPanel.Count()\n---@type string\nlocal b = AdminPanel.ServerCount()\n---@type string\nlocal c = AdminPanel.ClientCount()\nprint(a, b, c)\n";
    write(&root, "app/server.lua", body);
    write(&root, "app/client.lua", body);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let found = |file: &str| -> Vec<String> {
        let path = root.join(file);
        let p = crate::parse(body);
        let n = crate::names(&p, body);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        let config = config.for_file();
        lint_file(&ws, &path, &p, body, &n, &config)
            .into_iter()
            .filter(|l| l.code == "assign-type-mismatch")
            .map(|l| body[l.range].to_string())
            .collect()
    };
    assert_eq!(found("app/server.lua"), ["a", "b"]);
    assert_eq!(found("app/client.lua"), ["a", "c"]);
    std::fs::remove_dir_all(&root).unwrap();
}

/// ox_lib loads `lib.<name>` from `imports/<name>/<side>.lua` by
/// `lib.context`, through a `load` of a path it builds: a module's client
/// file is not a definition on the server, so a server call gets the
/// server file's signature even where the client's differs.
#[test]
fn ox_lib_module_of_the_other_side_is_not_a_definition() {
    let root = std::env::temp_dir().join(format!("cfx-ws-ox-side-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "ox_lib/fxmanifest.lua",
        "shared_script 'resource/init.lua'\nfiles { 'init.lua', 'imports/**/client.lua', 'imports/**/shared.lua' }\n",
    );
    write(&root, "ox_lib/init.lua", "lib = {}\n");
    // Its own `lib.x = fn` is also exported (`__newindex`), so an importer's
    // `lib.x` reaches its state's definitions.
    write(
        &root,
        "ox_lib/resource/init.lua",
        "lib = { context = IsDuplicityVersion() and 'server' or 'client' }\nlib = setmetatable(lib, {\n    __newindex = function(self, key, fn)\n        rawset(self, key, fn)\n        AddEventHandler(('__cfx_export_ox_lib_%s'):format(key), function(setCB) setCB(fn) end)\n    end,\n    __index = function(self, key)\n        local chunk = LoadResourceFile(GetCurrentResourceName(), ('imports/%s/%s.lua'):format(key, self.context))\n        return chunk and load(chunk)()\n    end,\n})\n",
    );
    write(
        &root,
        "ox_lib/imports/near/client.lua",
        "---@param x number\n---@param mine? boolean\n---@return { id: number }[]\nfunction lib.near(x, mine) return {} end\n\nreturn lib.near\n",
    );
    write(
        &root,
        "ox_lib/imports/near/server.lua",
        "---@param x number\n---@return { id: number }[]\nfunction lib.near(x) return {} end\n\nreturn lib.near\n",
    );
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_script '@ox_lib/init.lua'\nserver_script 'server.lua'\nclient_script 'client.lua'\n",
    );
    let found = |file: &str, body: &str| -> Vec<String> {
        write(&root, file, body);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let path = root.join(file);
        let p = crate::parse(body);
        let n = crate::names(&p, body);
        let mut config = LintConfig { strict: true, ..LintConfig::default() };
        config.make_strict(false);
        config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        let config = config.for_file();
        lint_file(&ws, &path, &p, body, &n, &config)
            .into_iter()
            .filter(|l| l.code == "no-unknown")
            .map(|l| body[l.range].to_string())
            .collect()
    };
    let body = "local list = lib.near(1)\nfor _, v in ipairs(list) do print(v.id) end\n";
    assert_eq!(found("app/server.lua", body), Vec::<String>::new());
    assert_eq!(found("app/client.lua", body), Vec::<String>::new());
    std::fs::remove_dir_all(&root).unwrap();
}

/// `lib.raycast.fromCoords` documents `hit` as `boolean` but returns the
/// shape test's integer: callers get `integer` (`Plugin::fixed_returns`).
#[test]
fn ox_lib_raycast_hit_is_an_integer() {
    let root = std::env::temp_dir().join(format!("cfx-ws-ox-raycast-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "ox_lib/fxmanifest.lua",
        "shared_script 'resource/init.lua'\nfiles { 'init.lua', 'imports/**/client.lua' }\n",
    );
    write(&root, "ox_lib/init.lua", "lib = {}\n");
    write(&root, "ox_lib/resource/init.lua", "lib = {}\n");
    write(
        &root,
        "ox_lib/imports/raycast/client.lua",
        "lib.raycast = {}\n---@param coords vector3\n---@param destination vector3\n---@return boolean hit\n---@return number entityHit\nfunction lib.raycast.fromCoords(coords, destination)\n    local _, hit, _, _, entity = GetShapeTestResult(1)\n    return hit, entity\nend\n\nreturn lib.raycast\n",
    );
    write(&root, "app/fxmanifest.lua", "shared_script '@ox_lib/init.lua'\nclient_script 'client.lua'\n");
    let body = "local hit = lib.raycast.fromCoords(vector3(0, 0, 0), vector3(1, 1, 1))\nprint(hit == 1, hit == true)\n";
    write(&root, "app/client.lua", body);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/client.lua");
    let p = crate::parse(body);
    let n = crate::names(&p, body);
    let found: Vec<String> = lint_file(&ws, &path, &p, body, &n, &LintConfig::default())
        .into_iter()
        .filter(|l| l.code == "type/no-overlap")
        .map(|l| body[l.range].to_string())
        .collect();
    assert_eq!(found, ["hit == true"]);
    std::fs::remove_dir_all(&root).unwrap();
}

/// The globals the admin lib's modules define are defined in a script
/// that loads `@tgiann-lib/adminPanel/init.lua`, on the modules' side.
#[test]
fn tgiann_admin_lib_module_globals_are_defined() {
    let root = std::env::temp_dir().join(format!("cfx-ws-admin-globals-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "tgiann-lib/fxmanifest.lua", "files { 'adminPanel/**.lua' }\n");
    write(
        &root,
        "tgiann-lib/adminPanel/init.lua",
        "AdminPanel = {}\nlocal MODULES = {\n    shared = { \"shared/main.lua\" },\n    server = {\n        \"server/budget.lua\",\n    },\n}\nprint(MODULES)\n",
    );
    write(&root, "tgiann-lib/adminPanel/shared/main.lua", "AdminShared = 1\n");
    write(&root, "tgiann-lib/adminPanel/server/budget.lua", "AdminBudget = {}\n");
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_script '@tgiann-lib/adminPanel/init.lua'\nserver_script 'server.lua'\nclient_script 'client.lua'\n",
    );
    let body = "print(AdminShared, AdminBudget)\n";
    write(&root, "app/server.lua", body);
    write(&root, "app/client.lua", body);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let found = |file: &str| -> Vec<String> {
        let path = root.join(file);
        let p = crate::parse(body);
        let n = crate::names(&p, body);
        let config = LintConfig::default();
        let config = config.for_file();
        lint_file(&ws, &path, &p, body, &n, &config)
            .into_iter()
            .filter(|l| l.code == "undefined-global")
            .map(|l| body[l.range].to_string())
            .collect()
    };
    assert!(found("app/server.lua").is_empty(), "{:?}", found("app/server.lua"));
    assert_eq!(found("app/client.lua"), ["AdminBudget"]);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn ox_lib_startup_modules_define_globals() {
    let root = std::env::temp_dir().join(format!("cfx-ws-ox-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "ox_lib/fxmanifest.lua",
        "shared_script 'init.lua'\nfiles { 'init.lua', 'require.lua', 'imports/**', 'modules/*.lua' }\n",
    );
    write(
        &root,
        "ox_lib/init.lua",
        "lib = {}\nload(LoadResourceFile('ox_lib', 'require.lua'), '@@ox_lib/require.lua')()\n",
    );
    write(&root, "ox_lib/imports/array/shared.lua", "lib.array = Class('Array')\n");
    write(&root, "ox_lib/require.lua", "-- require 'Ox.Commented'\nrequire 'Ox.Class'\nreturn require\n");
    write(
        &root,
        "ox_lib/modules/Class.lua",
        "local function Class(name) return {} end\n_ENV.Class = Class\nreturn Class\n",
    );
    write(&root, "ox_lib/modules/Other.lua", "Other = 1\n");
    write(&root, "app/fxmanifest.lua", "shared_script '@ox_lib/init.lua'\nclient_script 'client.lua'\n");
    write(&root, "app/client.lua", "local Thing = Class('Thing')\nprint(Thing, Other)\n");
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let client = root.join("app/client.lua");
    assert!(ws.defined_elsewhere(&client, "Class"));
    // Only what require.lua requires at start: modules/Other.lua is not loaded.
    assert!(!ws.defined_elsewhere(&client, "Other"));
    // An ox_lib without the module (before 3.43): Class stays undefined.
    write(&root, "ox_lib/require.lua", "return require\n");
    let ws = Workspace::scan(std::slice::from_ref(&root));
    assert!(!ws.defined_elsewhere(&client, "Class"));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn sides_globals_and_imports() {
    let root = std::env::temp_dir().join(format!("cfx-ws-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "lib_res/shared/util.lua", "Util = {}\n");
    write(&root, "lib_res/fxmanifest.lua", "shared_script 'shared/util.lua'\n");
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_scripts { '@ox_lib/init.lua', '@lib_res/shared/util.lua', 'config.lua' }\nclient_script 'client.lua'\nserver_script 'server.lua'\n",
    );
    write(&root, "app/config.lua", "Config = {}\n_G.Shared = 1\n");
    write(&root, "app/client.lua", "ClientOnly = 1\nprint(Config, Util, Shared, lib)\n");
    write(&root, "app/server.lua", "print(ClientOnly)\nlocal function f() return helper end\nprint(f)\n");
    write(&root, "app/s2.lua", "function helper() end\nfunction alone() end\n");
    write(&root, "loose/a.lua", "Loose = 1\n");
    let ws = Workspace::scan(std::slice::from_ref(&root));
    assert_eq!(ws.resource_count(), 2);
    let client = root.join("app/client.lua");
    let server = root.join("app/server.lua");
    let info = ws.info(&client);
    assert_eq!(
        (info.side, ws.active_plugins(&client).has("ox_lib"), info.globals_unknown),
        (FileSide::Client, true, false)
    );
    assert_eq!(info.resource.as_deref(), Some("app"));
    assert!(ws.defined_elsewhere(&client, "Config"));
    assert!(ws.defined_elsewhere(&client, "Shared"));
    assert!(ws.defined_elsewhere(&client, "Util"));
    assert!(ws.defined_elsewhere(&client, "lib"));
    // A client global is not visible on the server.
    assert!(!ws.defined_elsewhere(&server, "ClientOnly"));
    let text = std::fs::read_to_string(&server).unwrap();
    let p = crate::parse(&text);
    let n = crate::names(&p, &text);
    let lints = lint_file(&ws, &server, &p, &text, &n, &LintConfig::default());
    assert!(lints.iter().any(|l| l.code == "undefined-global" && &text[l.range] == "ClientOnly"));
    // `helper` is read by server.lua: global on purpose; `alone` is not.
    let s2 = root.join("app/s2.lua");
    let text = std::fs::read_to_string(&s2).unwrap();
    let p = crate::parse(&text);
    let n = crate::names(&p, &text);
    let lints = lint_file(&ws, &s2, &p, &text, &n, &LintConfig::default());
    let lower: Vec<&str> = lints.iter().filter(|l| l.code == "lowercase-global").map(|l| &text[l.range]).collect();
    assert_eq!(lower, ["alone"]);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn global_from_a_file_no_script_list_loads() {
    let root = std::env::temp_dir().join(format!("cfx-wsunl-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_scripts { 'shared/main.lua', 'shared/other.lua' }\nserver_script 'server.lua'\nfiles { 'lib/*.lua' }\n",
    );
    write(&root, "app/lib/helpers.lua", "function IsReady() return true end\nfunction Both() end\n");
    write(&root, "app/shared/main.lua", "function Both() end\n");
    write(&root, "app/shared/other.lua", "print(1)\n");
    write(&root, "app/server.lua", "print(IsReady(), Both())\n");
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let server = root.join("app/server.lua");
    let text = std::fs::read_to_string(&server).unwrap();
    let p = crate::parse(&text);
    let n = crate::names(&p, &text);
    let lints = lint_file(&ws, &server, &p, &text, &n, &LintConfig::default());
    let hits: Vec<&str> = lints.iter().filter(|l| l.code == "fivem/unloaded-global").map(|l| &text[l.range]).collect();
    assert_eq!(hits, ["IsReady"]);
    assert!(lints.iter().any(|l| l.message.contains("lib/helpers.lua")));
    // A `---@meta` file is definitions only: what it declares is set by
    // other means, so it is never a file the manifest forgot.
    write(&root, "app/meta/sign.lua", "---@meta\n---@type string\nSign = ''\n");
    let ws = Workspace::scan(std::slice::from_ref(&root));
    assert_eq!(ws.unloaded_definer(&server, "Sign"), None);
    std::fs::remove_file(root.join("app/meta/sign.lua")).unwrap();
    // The unloaded file itself is not checked against the manifest.
    assert_eq!(ws.unloaded_definer(&root.join("app/lib/helpers.lua"), "Both"), None);
    // Code read from another resource does not load the resource's own files...
    write(
        &root,
        "app/shared/other.lua",
        "local c = LoadResourceFile('other_res', 'init.lua')\nlocal f = c and load(c)\n",
    );
    let ws = Workspace::scan(std::slice::from_ref(&root));
    assert_eq!(ws.unloaded_definer(&server, "IsReady").as_deref(), Some("lib/helpers.lua"));
    // ...code read from its own folder may.
    write(
        &root,
        "app/shared/other.lua",
        "local c = LoadResourceFile(GetCurrentResourceName(), 'lib/helpers.lua')\nlocal f = c and load(c)\n",
    );
    let ws = Workspace::scan(std::slice::from_ref(&root));
    assert_eq!(ws.unloaded_definer(&server, "IsReady"), None);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn returns_of_other_files() {
    let root = std::env::temp_dir().join(format!("cfx-wsret-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    // An export of a resource the caller does not name, with a class only
    // it declares; a generic and an unresolved return.
    write(&root, "lib/fxmanifest.lua", "server_script 'server.lua'\n");
    write(
        &root,
        "lib/server.lua",
        "---@class LibItem\n---@field name string\n---@return LibItem\nlocal function getItem() return { name = 'a' } end\nexports('getItem', getItem)\n---@generic T\n---@param v T\n---@return T\nlocal function echo(v) return v end\nexports('echo', echo)\n---@return Missing\nlocal function odd() return {} end\nexports('odd', odd)\n",
    );
    // Escrow files: its classes may hold anything.
    write(&root, "locked/fxmanifest.lua", "server_scripts { 'server.lua', 'x.lua' }\n");
    write(
        &root,
        "locked/server.lua",
        "---@class Thing\n---@field a integer\n---@return Thing\nlocal function getThing() return { a = 1 } end\nexports('getThing', getThing)\n",
    );
    write(&root, "locked/x.lua", "FXAP\u{1}\u{2}");
    std::fs::write(root.join("locked/.fxap"), "x").unwrap();
    // A global function of another file, and one a second file sets to a
    // value not followed: what that one returns is not known.
    write(&root, "app/fxmanifest.lua", "server_scripts { 'shared.lua', 'other.lua', 'main.lua' }\n");
    write(
        &root,
        "app/shared.lua",
        "---@class AppCfg\n---@field debug boolean\n---@return AppCfg\nfunction GetCfg() return { debug = false } end\n---@return AppCfg\nfunction GetMixed() return { debug = true } end\n",
    );
    write(&root, "app/other.lua", "GetMixed = SomeFramework.Get\n");
    let text = "local it = exports.lib:getItem()\nprint(it.nme)\nlocal e = exports.lib:echo(5)\nprint(e.zz)\nlocal o = exports.lib:odd()\nprint(o.zz)\nlocal c = GetCfg()\nprint(c.debugg)\nlocal l = exports.locked:getThing()\nprint(l.zz)\nlocal m = GetMixed()\nprint(m.zz, it.name)\n";
    write(&root, "app/main.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let found: Vec<&str> = lint_file(&ws, &root.join("app/main.lua"), &p, text, &n, &LintConfig::default())
        .into_iter()
        .filter(|l| l.code == "undefined-field")
        .map(|l| &text[l.range])
        .collect();
    // `e` is never assigned again: it holds the `5` the generic export returns.
    assert_eq!(found, ["nme", "zz", "debugg"]);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn returns_of_global_table_functions() {
    let root = std::env::temp_dir().join(format!("cfx-wstabret-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    // Functions on a global table another file of the resource defines; a
    // table whose constructor sets the field to a value not followed: what
    // it returns is not known. A generic one through `pcall` gives `any`.
    write(&root, "app/fxmanifest.lua", "shared_script 'shared.lua'\nclient_script 'main.lua'\n");
    write(
        &root,
        "app/shared.lua",
        "Meter = {}\n---@return number\nfunction Meter.level() return 4 end\n---@param n number\n---@return number\nfunction Meter.twice(n) return n * 2 end\nGauge = { level = SomeFramework.Get }\n---@return number\nfunction Gauge.level() return 4 end\n---@generic T\n---@param cb fun(): T?\n---@return T\nfunction Meter.waitFor(cb) return cb() end\n",
    );
    let text = "local a = Meter.level()\nlocal b = Meter.twice(2)\nlocal c = Gauge.level()\nlocal ok, d = pcall(Meter.waitFor, function() return 1 end)\nprint(a, b, c, ok, d)\n";
    write(&root, "app/main.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let mut config = LintConfig::default();
    config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
    let found: Vec<&str> = lint_file(&ws, &root.join("app/main.lua"), &p, text, &n, &config)
        .into_iter()
        .filter(|l| l.code == "no-unknown")
        .map(|l| &text[l.range])
        .collect();
    assert_eq!(found, ["c"]);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn narrowing_inside_every_branch_holds_after_the_if() {
    let root = std::env::temp_dir().join(format!("cfx-wsbranches-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "server_script 'main.lua'\n");
    let head = "---@class Acc\nlocal Acc = {}\n---@return Acc?\nlocal function find() return nil end\n---@return Acc\nlocal function make() return Acc end\n---@param a Acc\nlocal function use(a) return a end\n";
    // Each branch that goes on rules nil out; one that returns or raises adds
    // nothing. Without an `else` the value from before the `if` gets through.
    let text = format!(
        "{head}---@param login boolean\nlocal function setup(login)\n    local account\n    if login then\n        account = find()\n        if not account then return end\n    else\n        account = find()\n        if not account then error('no') end\n    end\n    use(account)\n    local other = find()\n    if login then\n        if not other then return end\n    else\n        return\n    end\n    use(other)\n    local open = find()\n    if login then\n        if not open then return end\n    end\n    use(open)\n    local q\n    if login then\n        q = find()\n        if not q then return end\n    elseif Acc then\n        q = find()\n        if not q then return end\n    else\n        q = make()\n    end\n    use(q)\n    local p\n    if login then\n        p = make()\n    elseif Acc then\n        p = make()\n    end\n    use(p)\n    local r\n    if login then\n        r = find()\n    elseif Acc then\n        r = find()\n    end\n    use(r)\nend\n\n---@class Spot\n---@field z number\n\nlocal last\n---@param pos Spot\n---@param dead boolean\nlocal function tick(pos, dead)\n    if dead then\n        last = pos\n        return\n    end\n    if last then\n        local rise = pos.z - last.z\n        print(rise)\n    end\n    last = pos\nend\nreturn setup, tick\n"
    );
    write(&root, "app/main.lua", &text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(&text);
    let n = crate::names(&p, &text);
    let mut config = LintConfig { strict: true, weak_nil_check: Some(false), ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
    let lints = lint_file(&ws, &root.join("app/main.lua"), &p, &text, &n, &config);
    // An `elseif` chain every branch sets; one without `else` whose unset
    // way adds nothing (no `<unset>`, no nil); an upvalue a returning branch
    // writes keeps that value for the read below it.
    let mismatches: Vec<_> = lints.iter().filter(|l| l.code == "param-type-mismatch").collect();
    assert_eq!(mismatches.iter().map(|l| &text[l.range]).collect::<Vec<_>>(), ["open", "r"]);
    assert!(mismatches.iter().all(|l| !l.message.contains("<unset>")), "{mismatches:?}");
    assert!(!lints.iter().any(|l| l.code == "no-unknown" && &text[l.range] == "rise"), "{lints:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_false_written_in_a_branch_stays_false() {
    let root = std::env::temp_dir().join(format!("cfx-wsfalse-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "server_script 'main.lua'\n");
    // `id = false` in a branch: `if id then` below gets only the number.
    let text = "---@param n number\nlocal function use(n) print(n) end\n---@param on boolean\n---@param x integer|false\nlocal function t(on, x)\n    local id = x\n    if not on then id = false end\n    if id then use(id) end\n    local flag = x and true\n    if on then flag = true end\n    if not flag then print(flag) end\nend\nprint(t)\n";
    write(&root, "app/main.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let config = LintConfig { strict: true, weak_nil_check: Some(false), ..Default::default() };
    let lints = lint_file(&ws, &root.join("app/main.lua"), &p, text, &n, &config);
    assert!(!lints.iter().any(|l| l.code == "param-type-mismatch"), "{lints:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn methods_of_other_files_classes_on_any_value() {
    let root = std::env::temp_dir().join(format!("cfx-wsmethods-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    // A class with methods in a file another resource imports.
    write(&root, "lib/fxmanifest.lua", "files { 'p.lua' }\n");
    write(
        &root,
        "lib/p.lua",
        "---@class Acct\n---@field id integer\nlocal Acct = {}\n\n---@param account string\n---@return number\nfunction Acct:balance(account) return 0 end\n\n---@return string\nfunction Acct.label(self) return '' end\n\n---@return Acct?\nfunction FindAcct() return nil end\n\n---@class Vip : Acct\nlocal Vip = setmetatable({}, { __index = Acct })\n\n---@return boolean\nfunction Vip:perk() return true end\n",
    );
    write(&root, "app/fxmanifest.lua", "server_scripts { '@lib/p.lua', 'main.lua' }\n");
    // Values of the class a text key cannot name: a `---@type` local inside a
    // function (the same name in two functions), a parameter, a narrowed
    // `Acct?`, and a `.`-written method called with `:`.
    let text = "local function a()\n    ---@type Acct\n    local acc = {}\n    local x = acc:balance('cash')\n    local y = acc:label()\n    print(x, y)\nend\nlocal function b()\n    ---@type Acct\n    local acc = {}\n    local z = acc:balance('bank')\n    print(z)\nend\n---@param p Acct\nlocal function c(p)\n    local w = p:balance('cash')\n    print(w)\nend\nlocal function d()\n    local f = FindAcct()\n    if not f then return end\n    local v = f:balance('cash')\n    local bad = f:balance(5)\n    print(v, bad)\nend\nlocal function e()\n    ---@type Vip\n    local vip = {}\n    local u = vip:perk()\n    local s = vip:balance('cash')\n    print(u, s)\nend\nprint(a, b, c, d, e)\n";
    write(&root, "app/main.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let mut config = LintConfig { strict: true, ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
    let lints = lint_file(&ws, &root.join("app/main.lua"), &p, text, &n, &config);
    let of = |code: &str| lints.iter().filter(|l| l.code == code).map(|l| &text[l.range]).collect::<Vec<_>>();
    assert_eq!(of("no-unknown"), Vec::<&str>::new());
    assert_eq!(of("param-type-mismatch"), ["5"]);
    // A file declaring the class itself keeps its own view.
    let text = "---@class Acct\nlocal Mine = {}\nlocal function g()\n    ---@type Acct\n    local acc = {}\n    local x = acc:balance('cash')\n    print(x)\nend\nprint(Mine, g)\n";
    write(&root, "app/main.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let lints = lint_file(&ws, &root.join("app/main.lua"), &p, text, &n, &config);
    assert_eq!(lints.iter().filter(|l| l.code == "no-unknown").map(|l| &text[l.range]).collect::<Vec<_>>(), ["x"]);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn class_field_functions_of_a_table_another_file_or_resource_fills() {
    let root = std::env::temp_dir().join(format!("cfx-wsfieldfuns-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    // A library whose table is filled at run time: its functions are only
    // `---@field`s, one name typed differently on each side.
    write(&root, "lib/fxmanifest.lua", "shared_script 'shared.lua'\nserver_script 'sv.lua'\nclient_script 'cl.lua'\n");
    write(
        &root,
        "lib/shared.lua",
        "---@class Api\n---@field label fun(id: integer): string\n---@field obj fun(self: Api, n: integer): boolean\nApi = {}\nexports('get', function() return Api end)\n",
    );
    write(&root, "lib/sv.lua", "---@class Api\n---@field job fun(player: integer): string\n");
    write(&root, "lib/cl.lua", "---@class Api\n---@field job fun(): boolean\n");
    // A script holding the library's table under its own global.
    write(&root, "app/fxmanifest.lua", "shared_script 'init.lua'\nserver_script 'sv.lua'\nclient_script 'cl.lua'\n");
    write(&root, "app/init.lua", "L = exports.lib:get()\n");
    let lint = |file: &str, text: &str| {
        write(&root, file, text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let mut config = LintConfig { strict: true, weak_nil_check: Some(false), ..Default::default() };
        config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
        let lints = lint_file(&ws, &root.join(file), &p, text, &n, &config);
        lints.iter().map(|l| (l.code.to_string(), text[l.range].to_string())).collect::<Vec<_>>()
    };
    let pair = |c: &str, s: &str| (c.to_string(), s.to_string());
    let sv = "local a = L.job(1)\nlocal b = L.label(2)\nlocal c = L:obj(3)\nlocal bad = L:obj('x')\nlocal n = a + b\nprint(c, bad, n)\n";
    assert_eq!(
        lint("app/sv.lua", sv),
        [
            pair("param-type-mismatch", "'x'"),
            pair("no-unknown", "n"),
            pair("type/bad-operand", "a"),
            pair("type/bad-operand", "b")
        ]
    );
    let cl = "local a = L.job()\nlocal n = a + 1\nprint(n)\n";
    assert_eq!(lint("app/cl.lua", cl), [pair("no-unknown", "n"), pair("type/bad-operand", "a")]);
    // Completion on each side: that side's fields and the shared ones.
    write(
        &root,
        "lib/sv.lua",
        "---@class Api\n---@field job fun(player: integer): string\n---@field pay fun(player: integer)\n",
    );
    write(&root, "lib/cl.lua", "---@class Api\n---@field job fun(): boolean\n---@field hud fun()\n");
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let complete = |file: &str| {
        let mut items: Vec<(String, String)> = ws
            .members_of_expression(&root.join(file), "", "L")
            .unwrap_or_default()
            .into_iter()
            .map(|i| (i.name, i.params.unwrap_or_default().join(",")))
            .collect();
        items.sort();
        items
    };
    let names = |items: &[(String, String)]| items.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    let sv = complete("app/sv.lua");
    assert_eq!(names(&sv), ["job", "label", "obj", "pay"], "{sv:?}");
    assert!(sv[0].1.contains("player"), "{sv:?}");
    let cl = complete("app/cl.lua");
    assert_eq!(names(&cl), ["hud", "job", "label", "obj"], "{cl:?}");
    assert!(!cl[1].1.contains("player"), "{cl:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_shared_file_calls_a_function_each_side_types_apart() {
    let root = std::env::temp_dir().join(format!("cfx-wssplitsig-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    // The client defines the function; the server has only a `---@field`
    // with another first parameter. The script imports the library's table
    // under the library's own name.
    write(
        &root,
        "lib/fxmanifest.lua",
        "shared_script 'shared.lua'\nserver_script 'classes/sv.lua'\nclient_scripts { 'classes/cl.lua', 'cl.lua' }\nfiles { 'init.lua' }\n",
    );
    write(
        &root,
        "lib/shared.lua",
        "---@class Api\nApi = {}\n---@return table?\nlocal function get() return next(Api) and Api or nil end\nexports('get', get)\n",
    );
    write(&root, "lib/classes/cl.lua", "---@class Api\n---@field job fun(): boolean\n");
    write(
        &root,
        "lib/classes/sv.lua",
        "---@class Api\n---@field job fun(player: integer): string\n---@field say fun(player: integer, msg: string, kind?: string)\n",
    );
    write(
        &root,
        "lib/cl.lua",
        "---@param msg string\n---@param kind? 'info'|'error'\n---@param ms? number\nApi.say = function(msg, kind, ms)\n    print(msg, kind, ms)\nend\n",
    );
    write(&root, "lib/init.lua", "Api = exports['lib']:get()\n");
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_scripts { '@lib/init.lua', 'sh.lua' }\nclient_script 'cl.lua'\nserver_script 'sv.lua'\n",
    );
    let lint = |file: &str, text: &str| {
        write(&root, file, text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let config = LintConfig::default();
        let lints = lint_file(&ws, &root.join(file), &p, text, &n, &config);
        lints.iter().filter(|l| l.code == "param-type-mismatch").map(|l| text[l.range].to_string()).collect::<Vec<_>>()
    };
    // A shared file may run on either side: neither signature is checked.
    assert_eq!(lint("app/sh.lua", "Api.say(1, 'a', 'error')\n"), Vec::<String>::new());
    // The client's own.
    assert_eq!(lint("app/cl.lua", "Api.say('a', 'error', 'x')\n"), ["'x'"]);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_module_the_resource_loads_has_its_shared_imports() {
    let root = std::env::temp_dir().join(format!("cfx-wsmodimport-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_scripts { '@ox_lib/init.lua' }\nclient_script 'client/main.lua'\nfiles { 'client/api.lua' }\n",
    );
    write(&root, "app/client/main.lua", "local api = lib.load('client.api')\nprint(api)\n");
    let text = "if Zones then print(Zones[1]) end\nreturn {}\n";
    write(&root, "app/client/api.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let lints = lint_file(&ws, &root.join("app/client/api.lua"), &p, text, &n, &LintConfig::default());
    assert!(!lints.iter().any(|l| l.code == "undefined-global"), "{lints:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn inject_field_follows_the_flow_of_a_typed_global() {
    // A typed global's field writes are checked where the global is a
    // `State` at that point: `G = {}` earlier in the same flow makes it a
    // `table` (LuaLS), a write later or in another function does not; an
    // earlier `if` does when each branch that goes on sets it; `G = nil`
    // gives back `State`; a handler sees the flow where it is written; a
    // `for` body counts as run, a `while` one does not. `G = G or {}`
    // (b1) is reported: LuaLS 3.19.2 gives no stable answer there.
    let root = std::env::temp_dir().join(format!("cfx-ws-globalflow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_scripts { 'a.lua', 'b.lua', 'c.lua', 'd.lua', 'e.lua', 'f.lua', 'g.lua', 'h.lua', 'i.lua', 'j.lua', 'k.lua', 'l.lua', 'm.lua', 'n.lua', 'o.lua' }\n",
    );
    write(
        &root,
        "app/a.lua",
        "---@class State\n---@field count integer\n\n---@type State\nTyped = { count = 0 }\n\nA1, B1 = 1, {} --[[@as State]]\n---@alias Al State\n\n---@type Al\nAli = { count = 0 }\n",
    );
    let files = [
        ("b.lua", "Typed = Typed or {}\nTyped.b1 = 1\n"),
        ("c.lua", "B1.c1 = 1\n"),
        ("d.lua", "Typed.d1 = 1\nTyped = {}\n"),
        ("e.lua", "Typed = {}\nTyped.e1 = 1\nif Typed then Typed.e2 = 1 end\n"),
        ("f.lua", "function F()\n    Typed.f1 = 1\nend\nTyped = {}\n"),
        ("g.lua", "if X then Typed = {} end\nTyped.g1 = 1\n"),
        (
            "h.lua",
            "Typed = {}\nRegisterNetEvent('e', function() Typed.h1 = 1 end)\nlocal function f() Typed.h2 = 1 end\n",
        ),
        ("i.lua", "Typed = {}\nTyped = require 'x'\nTyped.i1 = 1\nTyped = nil\nTyped.i2 = 1\n"),
        ("j.lua", "Ali.j1 = 1\nrepeat Typed = {} until Typed.j2\ndo Typed = {} end\nTyped.j3 = 1\n"),
        (
            "k.lua",
            "if X then Typed = {} elseif Y then error('y') else Typed = {} end\nTyped.k1 = 1\nif X then Typed = nil else Typed = {} end\nTyped.k2 = 1\n",
        ),
        (
            "l.lua",
            "Typed = {}\nif X then Typed = require 'x' end\nTyped.l1 = 1\nlocal function f()\n    if X then Typed = {} end\n    Typed.l2 = 1\nend\n",
        ),
        // An alias of the class types its reads too.
        ("m.lua", "---@type string\nlocal m1 = Ali.count\nprint(m1)\n"),
        ("n.lua", "for _ = 1, 3 do Typed = {} end\nTyped.n1 = 1\n"),
        ("o.lua", "while X do Typed = {} end\nTyped.o1 = 1\n"),
    ];
    for (f, t) in files {
        write(&root, &format!("app/{f}"), t);
    }
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let mut found = Vec::new();
    for (f, text) in files {
        let path = root.join("app").join(f);
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        found.extend(
            lint_file(&ws, &path, &p, text, &n, &LintConfig::default())
                .into_iter()
                .filter(|l| l.code == "inject-field" || l.code == "assign-type-mismatch")
                .map(|l| text[l.range].to_string()),
        );
    }
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(found, ["b1", "c1", "d1", "f1", "g1", "i2", "j1", "k2", "m1", "o1"]);
}

#[test]
fn unknown_callee_returns_unknown_past_the_first() {
    // A function nothing types (a field copied in a loop, an untyped
    // table's) may give any number of values: the second is `unknown`, not
    // nil (LuaLS). A known function's missing values stay nil.
    let root = std::env::temp_dir().join(format!("cfx-ws-unknowncallee-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "shared_scripts { 'a.lua' }\n");
    let a = "local M = {}\n---@return number x, number y\nfunction M.f() return 1, 2 end\nlocal api = {}\nfor k, v in pairs(M) do api[k] = v end\n---@param s number\nlocal function use(s) return s end\nlocal a, b = api.f()\nlocal t = {}\nlocal c, d = t.g()\nlocal function one() return 1 end\nlocal j, k = one()\n---@type function\nlocal fn\nlocal m, o = fn()\nprint(use(a), use(b), use(c), use(d), use(k), j, m, use(o))\n-- A comment after a constructor's closing line is not its field's type (LuaLS).\nlocal L = {\n    one = 'x', ---@type number\n    multi = {\n        1,\n    }, ---@type number\n}\nprint(use(L.one), use(L.multi))\n";
    write(&root, "app/a.lua", a);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/a.lua");
    let p = crate::parse(a);
    let n = crate::names(&p, a);
    let mut config = LintConfig::default();
    config.make_strict(false);
    let found: Vec<&str> = lint_file(&ws, &path, &p, a, &n, &config)
        .into_iter()
        .filter(|l| l.code == "param-type-mismatch")
        .map(|l| &a[l.range])
        .collect();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(found, ["k", "L.multi"]);
}

#[test]
fn global_fields_other_files_set_to_literals() {
    let root = std::env::temp_dir().join(format!("cfx-wsglobalfields-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "shared_script 'config.lua'\nclient_script 'main.lua'\n");
    write(
        &root,
        "app/config.lua",
        "Cfg = LoadCfg()\nCfg.distance = 15.0\nCfg.count = 3\nCfg.mixed = 1\nCfg.mixed = 2.5\nCfg.text = { title = 'Shop', deep = { on = true } }\nCfg.convar = GetConvar('a', 'b')\nCfg.mode = {\n    ---@type 'day'|'night'|false\n    forced = false,\n}\nfunction SetDynamic(v) Cfg.dynamic = v end\nCfg.mine = 1\n",
    );
    // Literal fields, nested ones, a library function's result, a field's
    // own `---@type`, a field a parameter is written to, a field this file
    // writes too, and one nobody sets.
    let text = "local function f()\n    local a = Cfg.distance\n    local b = Cfg.count\n    local c = Cfg.mixed\n    local d = Cfg.text.title\n    local e = Cfg.text.deep.on\n    local g = Cfg.dynamic\n    local h = Cfg.mine\n    local i = Cfg.missing\n    local j = Cfg.convar\n    local m = Cfg.mode.forced\n    if m then UseMode(m) end\n    return a + b + c, d .. j, e, g, h, i\nend\nCfg.mine = {}\n---@param mode 'day'|'night'\nfunction UseMode(mode) print(mode) end\nprint(f)\n";
    write(&root, "app/main.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let mut config = LintConfig { strict: true, weak_nil_check: Some(false), ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
    let lints = lint_file(&ws, &root.join("app/main.lua"), &p, text, &n, &config);
    let codes = lints.iter().map(|l| (l.code.to_string(), text[l.range].to_string())).collect::<Vec<_>>();
    let pair = |c: &str, s: &str| (c.to_string(), s.to_string());
    // `h`: the file's own write (`Cfg.mine = {}`) types it, not the literal.
    assert_eq!(codes, [pair("no-unknown", "g"), pair("no-unknown", "i")]);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn declared_types_of_other_files_globals() {
    let root = std::env::temp_dir().join(format!("cfx-wsglobals-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    // Globals another file of the resource declares with `---@type`; one
    // only the server sees; one only another resource declares.
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_script 'shared.lua'\nserver_scripts { 'server.lua', 'srv.lua' }\nclient_script 'main.lua'\n",
    );
    write(
        &root,
        "app/shared.lua",
        "---@class AppSettings\n---@field debug boolean\n\n---@type AppSettings\nSettings = LoadSettings()\n---@type table<string, boolean>\nSpeaking = {}\n",
    );
    write(
        &root,
        "app/server.lua",
        "---@type AppSettings\nServerOnly = LoadSettings()\n---@param s string\nfunction SetPicked(s) Picked = s end\nPicked = nil\n",
    );
    write(&root, "other/fxmanifest.lua", "client_script 'c.lua'\n");
    write(&root, "other/c.lua", "---@type AppSettings\nForeign = LoadSettings()\n");
    // A read, a misspelled field, a local of the same name, and a write
    // after the read: the declared type stays the global's type.
    let text = "local a = Settings.debug\nlocal b = Settings.debugg\nlocal c = Speaking['x']\nlocal d = ServerOnly.debugg\nlocal e = Foreign.debugg\nlocal function f()\n    local Settings = {}\n    return Settings.zz\nend\nSettings = Settings\nprint(a, b, c, d, e, f())\n";
    write(&root, "app/main.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let mut config = LintConfig { strict: true, ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(crate::lint::Severity::Information));
    let lints = lint_file(&ws, &root.join("app/main.lua"), &p, text, &n, &config);
    let of = |code: &str| lints.iter().filter(|l| l.code == code).map(|l| &text[l.range]).collect::<Vec<_>>();
    assert_eq!(of("undefined-field"), ["debugg"]);
    assert_eq!(of("no-unknown"), ["b", "d", "e"]);
    // A global given a documented value (`Picked = s`) and nil elsewhere:
    // not declared, so not typed by that value.
    let text = "local p = Picked\nprint(p)\n";
    write(&root, "app/srv.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let lints = lint_file(&ws, &root.join("app/srv.lua"), &p, text, &n, &config);
    assert_eq!(lints.iter().filter(|l| l.code == "no-unknown").map(|l| &text[l.range]).collect::<Vec<_>>(), ["p"]);
    // A resource with escrow files: its classes may hold anything.
    write(&root, "locked/fxmanifest.lua", "shared_scripts { 'shared.lua', 'x.lua' }\nclient_script 'main.lua'\n");
    write(
        &root,
        "locked/shared.lua",
        "---@class LockedCfg\n---@field debug boolean\n\n---@type LockedCfg\nLockedSettings = LoadSettings()\n",
    );
    write(&root, "locked/x.lua", "FXAP\u{1}\u{2}");
    std::fs::write(root.join("locked/.fxap"), "x").unwrap();
    let text = "print(LockedSettings.debugg)\n";
    write(&root, "locked/main.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let lints = lint_file(&ws, &root.join("locked/main.lua"), &p, text, &n, &config);
    assert!(!lints.iter().any(|l| l.code == "undefined-field"), "{lints:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn callback_result_functions() {
    let root = std::env::temp_dir().join(format!("cfx-cbresult-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "shop/fxmanifest.lua", "client_script 'c.lua'\nserver_script 's.lua'\n");
    write(
        &root,
        "shop/s.lua",
        "lib.callback.register('shop:ox', function(source) return { name = 'a' } end)\nESX.RegisterServerCallback('shop:esx', function(source, cb)\n  local data = { plate = 'X' }\n  cb(data)\nend)\nQBCore.Functions.CreateCallback('shop:qb', function(source, cb)\n  cb({ level = 1 })\nend)\nESX.RegisterServerCallback('shop:mix', function(source, cb, x)\n  if x then cb({ amount = 1 }) else cb(GetOther()) end\nend)\nESX.RegisterServerCallback('shop:nil', function(source, cb, x)\n  if x then cb(false) end\n  cb({ total = 1 })\nend)\n",
    );
    let text = "lib.callback('shop:ox', false, function(res) print(res.nmae, res.name) end)\nESX.TriggerServerCallback('shop:esx', function(res) print(res.plaet, res.plate) end)\nQBCore.Functions.TriggerCallback('shop:qb', function(r) print(r.levle, r.level) end)\nESX.TriggerServerCallback('shop:mix', function(m) print(m.amont) end, 1)\nESX.TriggerServerCallback('shop:nil', function(m) print(m.totl) end, 1)\n";
    write(&root, "shop/c.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let found: Vec<&str> = lint_file(&ws, &root.join("shop/c.lua"), &p, text, &n, &LintConfig::default())
        .into_iter()
        .filter(|l| l.code == "undefined-field")
        .map(|l| &text[l.range])
        .collect();
    let s_api = ws
        .files
        .values()
        .find(|f| f.path.ends_with("s.lua"))
        .map(|f| format!("{:?}", f.api.callback_sent))
        .unwrap_or_default();
    assert_eq!(found, ["nmae", "plaet", "levle", "totl"], "{s_api}");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn callback_results_and_arguments() {
    let root = std::env::temp_dir().join(format!("cfx-wscb-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    // ox_lib: what the server's handler returns is what the client waits
    // for; the arguments sent against the handler's after `source`.
    // ESX: the arguments only (the result goes to `cb`).
    write(&root, "shop/fxmanifest.lua", "client_script 'c.lua'\nserver_script 's.lua'\n");
    write(
        &root,
        "shop/s.lua",
        "lib.callback.register('shop:data', function(source, id)\n  return { price = 10, stock = 2 }\nend)\nlib.callback.register('shop:mixed', function(source)\n  if source then return GetOther() end\n  return { amount = 1 }\nend)\n---@param source number\n---@param amount integer\nlib.callback.register('shop:buy', function(source, amount) return true end)\nlocal ESX = exports.es_extended:getSharedObject()\n---@param source number\n---@param cb function\n---@param amount integer\nESX.RegisterServerCallback('shop:sell', function(source, cb, amount) cb(true) end)\n---@class ShopItem\n---@field price integer\n---@param source number\n---@return ShopItem\nlib.callback.register('shop:item', function(source) return { price = 1 } end)\n---@param source number\n---@param cb function\n---@param amount integer\nQBCore.Functions.CreateCallback('shop:qb', function(source, cb, amount) cb(true) end)\n",
    );
    // A documented handler: its `---@return` reaches the type inference.
    let text = "local d = lib.callback.await('shop:data', false, 1)\nprint(d.prce, d.stock)\nlocal m = lib.callback.await('shop:mixed', false)\nprint(m.amont)\nlib.callback.await('shop:buy', false, 1, 2)\nlib.callback.await('shop:buy', false, 'x')\nlocal ESX = exports.es_extended:getSharedObject()\nESX.TriggerServerCallback('shop:sell', function() end, 1, 2)\nESX.TriggerServerCallback('shop:sell', function() end, 1)\n---@param x string\nlocal function g(x) end\nlocal it = lib.callback.await('shop:item', false)\ng(it.price)\nQBCore.Functions.TriggerCallback('shop:qb', function() end, 1)\nQBCore.Functions.TriggerCallback('shop:qb', 1)\nQBCore.Functions.TriggerCallback('shop:qb', 'x')\nQBCore.Functions.TriggerCallback('shop:qb', g, 'y')\nCreateThread(function()\n  local d2 = lib.callback.await('shop:data', false, 1)\n  print(d2.prce)\n  local d3 = lib.callback.await('shop:data', false, 1)\n  d3 = {}\n  print(d3.prce)\nend)\n";
    write(&root, "shop/c.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let found: Vec<(&str, &str)> = lint_file(&ws, &root.join("shop/c.lua"), &p, text, &n, &LintConfig::default())
        .into_iter()
        .filter(|l| {
            l.code == "undefined-field" || l.code == "param-type-mismatch" || l.code.starts_with("fivem/event-argument")
        })
        .map(|l| (l.code, &text[l.range]))
        .collect();
    let want = [
        ("undefined-field", "prce"),
        ("fivem/event-argument-count", "2"),
        ("fivem/event-argument-type", "'x'"),
        ("fivem/event-argument-count", "2"),
        ("param-type-mismatch", "it.price"),
        // QBCore without the result function: what follows the name is sent;
        // a name there may be the function (not checked).
        ("fivem/event-argument-type", "'x'"),
        // Inside a function too, unless the local is written again.
        ("undefined-field", "prce"),
    ];
    assert_eq!(found, want);
    // Completion on what is waited for.
    let items = ws.members_of_expression(&root.join("shop/c.lua"), text, "d").unwrap_or_default();
    let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["price", "stock"]);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn misspelt_table_fields() {
    let root = std::env::temp_dir().join(format!("cfx-wsshape-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    // A config without docs: a field one typo away from one it has is
    // flagged with the fix. Not a field set elsewhere, through a string key,
    // on a global also set from a call, a local set again, nor far names.
    write(&root, "app/fxmanifest.lua", "shared_scripts { 'config.lua', 'other.lua', 'main.lua' }\n");
    write(
        &root,
        "app/config.lua",
        "Config = {}\nConfig.Items = { water = 1 }\nConfig.Locale = 'en'\nConfig.Language = { idrr = 'a', err = 'b' }\nPlayer = { job = 1 }\ncache = {}\nfunction cache:set(k, v) self[k] = v end\nA = { water = 1 }\nB = { water = 1 }\nC = { water = 1 }\nD = { water = 1 }\nE = { water = 1 }\nfunction E:put(k, v) self[k] = v end\nF = { water = 1 }\nfunction F:put(k, v) rawset(self, k, v) end\nH = { water = 1 }\n",
    );
    // Filled some other way: a computed key, a metatable, a function given
    // it, a computed key through a local, or through `self` in a method.
    write(
        &root,
        "app/other.lua",
        "Config.Extra = 1\nPlayer = GetIt()\ncache:set('seat', 1)\nfor k, v in pairs(GetData()) do A[k] = v end\nsetmetatable(B, mt)\nMerge(C, GetData())\nlocal d = D\nd[GetKey()] = 1\nlocal o = setmetatable({}, H)\nprint(o)\n",
    );
    let text = "print(Config.Itmes, Config.Language.iderr, Config.Items.watr, Config.Extr)\nprint(Config.Extra, Config.Other, Player.jobs, cache.seat)\nprint(A.watr, B.watr, C.watr, D.watr, E.watr, F.watr, cache.sat, H.watr)\nlocal t = {}\nt = GetT()\nt.speed = 1\nprint(t.sped)\n";
    write(&root, "app/main.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let found: Vec<(&str, String)> = lint_file(&ws, &root.join("app/main.lua"), &p, text, &n, &LintConfig::default())
        .into_iter()
        .filter(|l| l.code == "undefined-field")
        .map(|l| (&text[l.range], l.fix.map(|f| f.edits[0].1.clone()).unwrap_or_default()))
        .collect();
    // `H` is only the metatable of `setmetatable({}, H)`: still checked.
    let want = [("Itmes", "Items"), ("iderr", "idrr"), ("watr", "water"), ("Extr", "Extra"), ("watr", "water")];
    assert_eq!(found, want.map(|(a, b)| (a, b.to_string())));
    // Outside a resource: nothing.
    write(&root, "loose/main.lua", text);
    let loose = lint_file(&ws, &root.join("loose/main.lua"), &p, text, &n, &LintConfig::default());
    assert!(loose.iter().all(|l| l.code != "undefined-field"), "{loose:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn classes_of_other_files() {
    let root = std::env::temp_dir().join(format!("cfx-wscls-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "lib/fxmanifest.lua", "shared_script 'types.lua'\n");
    write(&root, "lib/types.lua", "---@class Theme\n---@field color string\n---@class Opts\n---@field other number\n");
    write(
        &root,
        "app/fxmanifest.lua",
        "dependency 'lib'\nshared_scripts { 'shared/type.lua', 'shared/more.lua' }\nclient_script 'client.lua'\n",
    );
    write(
        &root,
        "app/shared/type.lua",
        "---@class Opts\n---@field id integer\n---@field inner Inner\n---@class Inner\n---@field on boolean\n---@class (partial) Part: Opts\n---@field extra? string\n",
    );
    // A class declared in two files of the resource is one class.
    write(&root, "app/shared/more.lua", "---@class Opts\n---@field name string\n");
    let text = "---@type Opts\nlocal a = { id = 1, name = 'x', inner = { on = true } }\n---@type Opts\nlocal b = { id = 1 }\n---@type Opts\nlocal c = { id = 'x', name = 'n', inner = { on = true } }\n---@type Part\nlocal d = { extra = 'e' }\n---@type Opts\nlocal e = { id = 1, name = 'n', inner = { on = 5 } }\n---@type Theme\nlocal f = {}\na.later = 1\nprint(a, b, c, d, e, f, a.method)\n";
    write(&root, "app/client.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/client.lua");
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let all = lint_file(&ws, &path, &p, text, &n, &LintConfig::default());
    let line = |l: &crate::lint::Lint| text[..usize::from(l.range.start())].matches('\n').count() + 1;
    let found: Vec<(usize, &str)> = all
        .iter()
        .filter(|l| !matches!(l.code, "unused-local" | "lowercase-global"))
        .map(|l| (line(l), l.code))
        .collect();
    // The resource's own `Opts` wins over lib's; lib's `Theme` is known too;
    // `a.later` (written here) is not undefined, but injected into `Opts`
    // (LuaLS says so too: `a` is a reference, not the class's own table);
    // `a.method`, which no declaration of `Opts` has and no file writes, is undefined.
    assert_eq!(
        found,
        [
            (4, "missing-fields"),
            (6, "assign-type-mismatch"),
            (10, "assign-type-mismatch"),
            (12, "missing-fields"),
            (13, "inject-field"),
            (14, "undefined-field")
        ],
        "{found:?}"
    );
    let b = all.iter().find(|l| line(l) == 4).map(|l| l.message.as_str()).unwrap_or_default();
    assert!(b.contains("`name`") && b.contains("`inner`") && !b.contains("`other`"), "{b}");
    // A field of a class another file declares: undefined unless a file of
    // the resource (or one it names) writes it; `assert(type(x) == ...)`
    // narrows.
    write(
        &root,
        "app/shared/more.lua",
        "---@class Opts\n---@field name string\nOpts = {}\nfunction Opts:added() end\n---@class Cfg\nCfg = { debug = true }\n",
    );
    let text = "---@param o Opts\nlocal function f(o)\n    print(o.name, o:added(), o.nope, o.other)\n    assert(type(o) == 'string')\n    return o:upper()\nend\n---@param o Opts\nlocal function g(o)\n    assert(type(o) == 'table')\n    return o.name, o.gone\nend\n---@type Cfg\nlocal c = Cfg\nprint(f, g, c.debug)\n";
    write(&root, "app/client.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let all = lint_file(&ws, &path, &p, text, &n, &LintConfig::default());
    let undefined: Vec<&str> = all.iter().filter(|l| l.code == "undefined-field").map(|l| &text[l.range]).collect();
    // `type(o) == 'table'` keeps the class.
    assert_eq!(undefined, ["nope", "other", "gone"], "{all:?}");
    // A class of a resource with a file that cannot be read: it may add fields.
    write(&root, "lib/fxmanifest.lua", "shared_scripts { 'types.lua', 'locked.lua' }\n");
    write(&root, "lib/locked.lua", "FXAP\u{1}\u{2}");
    let text = "---@type Theme\nlocal t = GetTheme()\nprint(t.color, t.size)\n";
    write(&root, "app/client.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let all = lint_file(&ws, &path, &p, text, &n, &LintConfig::default());
    assert!(all.iter().all(|l| l.code != "undefined-field"), "{all:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn calls_to_functions_of_other_files() {
    let root = std::env::temp_dir().join(format!("cfx-wscall-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "client_scripts { 'contract.lua', 'ui.lua', 'main.lua' }\n");
    write(
        &root,
        "app/contract.lua",
        "---@class Msg.Open\n---@field id integer\n---@field name string\n---@alias Action 'open'|'hide'\n---@overload fun(action: 'open', data: Msg.Open)\n---@overload fun(action: 'hide')\n---@param action Action\n---@param data? any\nfunction NuiSend(action, data) end\n---@param o Msg.Open\nfunction SendOpts(o) end\nObj = {}\n---@param n integer\nfunction Obj:add(n) end\nfunction Loose(a) end\n",
    );
    // The NUI contract pattern: the function reaches the callers through a field.
    write(&root, "app/ui.lua", "UiUtility = {}\nUiUtility.sendNui = NuiSend\n");
    let text = "UiUtility.sendNui('open', { id = 1 })\nUiUtility.sendNui('open', { id = 'x', name = 'n' })\nUiUtility.sendNui('bad')\nNuiSend('open', { id = 1, name = 'n' })\nNuiSend('hide')\nSendOpts({ id = 2 })\nObj:add('x')\nObj.add(Obj, 3)\nLoose({})\n";
    write(&root, "app/main.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/main.lua");
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let all = lint_file(&ws, &path, &p, text, &n, &LintConfig::default());
    let line = |l: &crate::lint::Lint| text[..usize::from(l.range.start())].matches('\n').count() + 1;
    let found: Vec<(usize, &str)> = all.iter().map(|l| (line(l), l.code)).collect();
    assert_eq!(
        found,
        [
            (1, "missing-fields"),
            (2, "assign-type-mismatch"),
            (3, "param-type-mismatch"),
            (6, "missing-fields"),
            (7, "param-type-mismatch")
        ],
        "{all:?}"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn calls_through_an_exports_alias() {
    let root = std::env::temp_dir().join(format!("cfx-wsexp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "core/fxmanifest.lua",
        "shared_script 'import.lua'
client_script 'client.lua'
server_script 'server.lua'
",
    );
    write(
        &root,
        "core/import.lua",
        "Core = {}
local function getCore()
    return next(Core) and Core or nil
end
exports('getCore', getCore)
---@param n integer
local function thing(n) return n end
exports('Thing', thing)
",
    );
    write(
        &root,
        "core/client.lua",
        "---@param msg string
Core.notif = function(msg) print(msg) end
",
    );
    write(
        &root,
        "core/server.lua",
        "---@param src number
---@param msg string
Core.notif = function(src, msg) print(src, msg) end
",
    );
    write(
        &root,
        "app/fxmanifest.lua",
        "dependency 'core'
shared_script 'config.lua'
client_script 'c.lua'
server_script 's.lua'
",
    );
    write(
        &root,
        "app/config.lua",
        "CoreExports = exports['core']
",
    );
    let lints = |file: &str, text: &str| {
        write(&root, &format!("app/{file}"), text);
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let p = crate::parse(text);
        let n = crate::names(&p, text);
        let all = lint_file(&ws, &root.join("app").join(file), &p, text, &n, &LintConfig::default());
        all.iter()
            .filter(|l| l.code == "param-type-mismatch")
            .map(|l| text[..usize::from(l.range.start())].matches('\n').count() + 1)
            .collect::<Vec<_>>()
    };
    // The `:` of an export call passes the proxy, not a parameter; a shared
    // file's export returns the caller's side of `Core`.
    assert_eq!(
        lints(
            "c.lua",
            "Core = CoreExports:getCore()
Core.notif(1)
Core.notif('a')
CoreExports:Thing('x')
CoreExports:Thing(2)
"
        ),
        [2, 4]
    );
    assert_eq!(
        lints(
            "s.lua",
            "Core = CoreExports:getCore()
Core.notif(1, 2)
Core.notif(1, 'a')
"
        ),
        [2]
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn calls_through_a_lone_local_and_repeated_definitions() {
    let root = std::env::temp_dir().join(format!("cfx-wsrep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "app/fxmanifest.lua", "client_scripts { 'a.lua', 'b.lua', 'main.lua' }\n");
    // `Twice` twice with one signature; `Apart` with two.
    write(
        &root,
        "app/a.lua",
        "---@param n integer\nfunction Twice(n) end\n---@param n integer\nfunction Apart(n) end\n",
    );
    write(
        &root,
        "app/b.lua",
        "---@param n integer\nfunction Twice(n) end\n---@param s string\nfunction Apart(s) end\n",
    );
    let text = "Twice('x')\nApart('x')\nlocal send = Twice\nsend('y')\nlocal function f()\n    local g = Twice\n    g('z')\nend\nlocal function h()\n    local g = Apart\n    g('w')\nend\nprint(f, h)\n";
    write(&root, "app/main.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/main.lua");
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let all = lint_file(&ws, &path, &p, text, &n, &LintConfig::default());
    let line = |l: &crate::lint::Lint| text[..usize::from(l.range.start())].matches('\n').count() + 1;
    let found: Vec<(usize, &str)> =
        all.iter().filter(|l| l.code == "param-type-mismatch").map(|l| (line(l), l.code)).collect();
    // `g` is declared twice in the file: each call is keyed by its own
    // declaration; `Apart`'s two signatures disagree, so none is used.
    assert_eq!(found, [(1, "param-type-mismatch"), (4, "param-type-mismatch"), (7, "param-type-mismatch")], "{all:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn calls_to_other_files_keep_their_own_names() {
    let root = std::env::temp_dir().join(format!("cfx-wscall2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    // `Opts` of lib is not the app's `Opts`.
    write(&root, "lib/fxmanifest.lua", "shared_script 'types.lua'\n");
    write(
        &root,
        "lib/types.lua",
        "---@class Opts\n---@field other number\n---@param o Opts\nfunction LibSend(o) end\n",
    );
    // The file runs in app too (`@lib/types.lua`).
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_scripts { '@lib/types.lua', 'shared.lua' }\nclient_script 'client.lua'\n",
    );
    // A doc block above a blank line is not the function's.
    write(
        &root,
        "app/shared.lua",
        "---@class Opts\n---@field id integer\n---@param a string\n\nfunction Loose(a) end\n---@param n integer\nfunction Num(n) end\n",
    );
    let text = "LibSend({ other = 1 })\nLoose(1)\nlocal function f(Num) Num('x') end\nf(print)\nNum('y')\n";
    write(&root, "app/client.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/client.lua");
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let all = lint_file(&ws, &path, &p, text, &n, &LintConfig::default());
    let line = |l: &crate::lint::Lint| text[..usize::from(l.range.start())].matches('\n').count() + 1;
    let found: Vec<(usize, &str)> = all.iter().map(|l| (line(l), l.code)).collect();
    // Only the global `Num` (line 5); the parameter `Num` shadows it on line 3.
    assert_eq!(found, [(5, "param-type-mismatch")], "{all:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

/// declaration-conflict: a `---@event` / `---@state` / `---@export` another
/// tag gives another type is reported at each; the same type twice (other
/// parameter names, `T?` against `nil|T`) is fine.
#[test]
fn declaration_tags_with_two_types_conflict() {
    let root = std::env::temp_dir().join(format!("cfx-ws-declconflict-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(&root, "shop/fxmanifest.lua", "shared_scripts { 'a.lua', 'b.lua' }\n");
    write(
        &root,
        "shop/a.lua",
        "---@event shop:buy fun(item: string)\n---@event shop:sell fun(item: string)\n---@state player.job string\n---@export shop.price fun(item: string): integer\n---@state player.rank integer?\n---@export shop.find fun(a?: integer): string?\n---@export shop.all fun(): string\n",
    );
    write(
        &root,
        "shop/b.lua",
        "---@event 'shop:buy' fun(item: integer)\n---@event shop:sell fun(name: string)\n---@state player.job integer\n---@export shop.price fun(id: string): integer\n---@state player.rank nil|integer\n---@export shop.find fun(a: integer?): nil|string\n---@export shop.all fun(): ...: string\n",
    );
    let codes = ["declaration-conflict"];
    assert_eq!(
        coded(&root, "shop/a.lua", &codes),
        [
            (1, "declaration-conflict".to_string(), "shop:buy".to_string()),
            (3, "declaration-conflict".to_string(), "player.job".to_string()),
            (7, "declaration-conflict".to_string(), "shop.all".to_string()),
        ]
    );
    assert_eq!(
        coded(&root, "shop/b.lua", &codes),
        [
            (1, "declaration-conflict".to_string(), "shop:buy".to_string()),
            (3, "declaration-conflict".to_string(), "player.job".to_string()),
            (7, "declaration-conflict".to_string(), "shop.all".to_string()),
        ]
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn js_exports_under_another_name() {
    // Literal names are known; `exports` held in a variable (a minified bundle) registers names nobody can read.
    let known = |text: &str| (super::js_exports(text).0.len(), super::js_exports(text).1);
    assert_eq!(known("exports('a', f); globalThis.exports(\"b\", f)"), (2, false));
    assert_eq!(known("var e=globalThis.exports;e(`a`,f)"), (0, true));
    assert_eq!(known("const e = global.exports\ne('a', f)"), (0, true));
    assert_eq!(known("var e=module.exports;e.a=1"), (0, false));
    // Comments do not hold it; code after one does.
    assert_eq!(known("// define __esModule on exports\nexports('a', f)"), (1, false));
    assert_eq!(
        known("  // Public API: exports\n/* (see exports)\n * usage, exports;\n */\nexports('a', f)"),
        (1, false)
    );
    assert_eq!(known("/* x */ e(exports)\n"), (0, true));
    assert_eq!(known("function f() {\n  return exports\n}"), (0, true));
}
