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
        let toks: Vec<_> = p
            .syntax()
            .descendants_with_tokens()
            .filter_map(|x| x.into_token())
            .filter(|t| t.kind() == cfx_lua_syntax::SyntaxKind::NAME)
            .collect();
        let fresh = |at: &cfx_lua_syntax::SyntaxToken| {
            let inf = super::Infer::new(p.syntax(), &n, text);
            inf.ts_strict.set(strict);
            inf.token_type(at).map(|t| super::infer_view(&t, 10)).unwrap_or_default()
        };
        for a in &toks {
            for bt in &toks {
                if a == bt {
                    continue;
                }
                let inf = super::Infer::new(p.syntax(), &n, text);
                inf.ts_strict.set(strict);
                let _ = inf.token_type(a);
                let after = inf.token_type(bt).map(|t| super::infer_view(&t, 10)).unwrap_or_default();
                let f = fresh(bt);
                if after != f {
                    differ.push(format!(
                        "{:?} strict {strict} after {}@{:?}: {}@{:?} {after}, alone {f}",
                        &text[..20],
                        a.text(),
                        a.text_range(),
                        bt.text(),
                        bt.text_range()
                    ));
                }
            }
        }
    }
    assert!(differ.is_empty(), "{differ:#?}");
}

#[test]
fn constructor_read_with_a_computed_key() {
    // A string key reads the values its string keys hold, an `any` key
    // (an undocumented parameter) any value, as LuaLS; a literal key only
    // its own field.
    let pre = "local M = { a = 1, b = 'x', ['c'] = true, 9 }\n";
    assert_eq!(
        ty(&format!("{pre}---@param k string\nlocal function f(k) local <?v?> = M[k] end\n")),
        "boolean|string|integer"
    );
    assert_eq!(ty(&format!("{pre}local function f(k) local <?v?> = M[k] end\n")), "boolean|string|integer");
    assert_eq!(
        ty(&format!("{pre}---@param k 'b'|'c'\nlocal function f(k) local <?v?> = M[k] end\n")),
        "boolean|string"
    );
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
    assert_eq!(
        own("NAMES = { 'a', 'b' }\n---@param i integer\nlocal function f(i) local <?v?> = NAMES[i] end\n", "NAMES"),
        "string"
    );
    assert_eq!(own("NAMES = { 'a', 'b' }\nNAMES = { 1 }\nfor _, <?v?> in ipairs(NAMES) do end\n", "NAMES"), "unknown");
    assert_eq!(ty("KIND = { A = 1, B = 2 }\nfor k, <?v?> in pairs(KIND) do end\n"), "unknown");
}

#[test]
fn constructor_reads_take_the_fields_written_later() {
    // A table the file writes into after its constructor (`t.x = v`,
    // `t[k] = v`): a read that stands for any of its values takes those
    // writes too.
    let pre = "local cache = { default = 1 }\ncache.extra = 'x'\n";
    assert_eq!(
        ty(&format!("{pre}---@param k string\nlocal function f(k) local <?v?> = cache[k] end\n")),
        "string|integer"
    );
    assert_eq!(ty(&format!("{pre}for _, <?v?> in pairs(cache) do end\n")), "string|integer");
    let pre = "local L = { 'a' }\nL[#L + 1] = 5\n";
    assert_eq!(
        ty(&format!("{pre}---@param i integer\nlocal function f(i) local <?v?> = L[i] end\n")),
        "string|integer"
    );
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
        inf.token_type(&tok)
            .map(|t| super::infer_view(&t, super::TypeSettings::default().enums_limit))
            .unwrap_or_default()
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
    assert_eq!(
        ty(&format!("{pre}---@param k string\nlocal function f(k) local <?v?> = M[k] end\n")),
        "boolean|integer"
    );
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
    // EmmyLua's `TypeGuard<T>` narrows only the true branch.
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
        let settings = super::TypeSettings {
            special: pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
            ..Default::default()
        };
        super::type_at_with(&p, &n, &text, crate::TextSize::from(o as u32), &settings).unwrap_or_default()
    };
    assert_eq!(
        special(
            "---@type string|number
local x
if lib.type(x) == 'string' then print(<?x?>) end
"
        ),
        "string"
    );
    assert_eq!(
        special(
            "---@type string?
local x
lib.assert(x)
print(<?x?>)
"
        ),
        "string"
    );
    assert_eq!(
        special(
            "local <?t?> = mt.set({ a = 1 }, {})
"
        ),
        "table"
    );
    assert_eq!(
        special(
            "local ok, <?r?> = try(function() return 1 end)
"
        ),
        ty("local ok, <?r?> = pcall(function() return 1 end)
")
    );
    // Without the setting the names are plain globals.
    assert_eq!(
        ty("---@type string?
local x
lib.assert(x)
print(<?x?>)
"),
        "string?"
    );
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
    assert_eq!(
        f("if not cache.vehicle then return end\nwhile true do print(cache.<?vehicle?>) Wait(500) end"),
        "integer|false"
    );
    assert_eq!(f("if cache.vehicle then while true do print(cache.<?vehicle?>) Wait(500) end end"), "integer|false");
    assert_eq!(f("if not cache.vehicle then return end\nfor i = 1, 3 do print(i, cache.<?vehicle?>) end"), "integer");
    // A wait in the branch that leaves, or in a function made between,
    // does not reach the read.
    assert_eq!(f("if not cache.vehicle then Wait(500) return end\nprint(cache.<?vehicle?>)"), "integer");
    assert_eq!(
        f("if not cache.vehicle then return end\nCreateThread(function() Wait(100) end)\nprint(cache.<?vehicle?>)"),
        "integer"
    );
    assert_eq!(
        f(
            "if not cache.vehicle then return end\nwhile Ok() do CreateThread(function() Wait(0) end) print(cache.<?vehicle?>) end"
        ),
        "integer"
    );
    // A function made in the branch runs later.
    assert_eq!(
        f("if cache.vehicle then SetTimeout(1000, function() print(cache.<?vehicle?>) end) end"),
        "integer|false"
    );
}

#[test]
fn a_cast_global_whatever_the_spacing() {
    assert_eq!(ty("---@type integer?\nG = nil\n---@cast G string\nprint(<?G?>)\n"), "string");
    assert_eq!(ty("---@type integer?\nG = nil\n---@cast  G string\nprint(<?G?>)\n"), "string");
    assert_eq!(ty("---@type integer?\nG = nil\n---@cast\tG string\nprint(<?G?>)\n"), "string");
    // A cast of another name that starts the same is not this one's.
    assert_eq!(
        ty("---@type integer?\nG = nil\n---@type integer?\nGx = nil\n---@cast Gx string\nprint(<?G?>)\n"),
        "integer?"
    );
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
    assert_eq!(
        ty("---@param s string\nlocal function f(s)\nif s == 'a' then return end\nprint(<?s?>)\nend\n"),
        "string"
    );
    assert_eq!(
        ty("---@param n 1|2|string\nlocal function f(n)\nif n == 1 then return end\nprint(<?n?>)\nend\n"),
        "string|2"
    );
    // A nil test beside the literal still counts.
    assert_eq!(
        ty("---@param s string|nil\nlocal function f(s)\nif not s or s == '' then return end\nprint(<?s?>)\nend\n"),
        "string"
    );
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
    assert_eq!(
        ty(&format!(
            "{head}if v == K.A then local <?w?> = v end
"
        )),
        "string"
    );
    assert_eq!(
        ty(&format!(
            "{head}if v == 'a' or v == 'b' then local <?w?> = v end
"
        )),
        "string"
    );
    assert_eq!(
        ty(&format!(
            "{head}if v == K.A or v == 'b' then local <?w?> = v end
"
        )),
        "string"
    );
    // `x ~= K` says nothing of nil.
    assert_eq!(
        ty(&format!(
            "{head}if v ~= K.A then local <?w?> = v end
"
        )),
        "string|nil"
    );
    // Set again in the branch where it was nil.
    assert_eq!(
        ty(&format!(
            "{head}if v then print(1) else v = 'x' end
local <?w?> = v
"
        )),
        "string"
    );
    assert_eq!(
        ty(&format!(
            "{head}if not v then v = key(); if not v then return end end
local <?w?> = v
"
        )),
        "string"
    );
    // The other branches saw it set and do not write it.
    assert_eq!(
        ty(&format!(
            "{head}if v == nil then v = key(); if not v then return end elseif v == 'b' then return end
local <?w?> = v
"
        )),
        "string"
    );
    assert_eq!(
        ty(&format!(
            "{head}if not v then v = 'x' elseif #v > 2 then print(1) else print(2) end
local <?w?> = v
"
        )),
        "string"
    );
    // A branch that writes it too is not this case.
    assert_eq!(
        ty(&format!(
            "{head}if not v then v = 'x' elseif #v > 2 then v = key() end
local <?w?> = v
"
        )),
        "string|nil"
    );
    // A write in a nested block of the branch may not run.
    assert_eq!(
        ty(&format!(
            "{head}if not v then if Ok() then v = 'x' end elseif #v > 2 then print(1) end
local <?w?> = v
"
        )),
        "string|nil"
    );
    assert_eq!(
        ty(&format!(
            "{head}if not v then if Ok() then v = 'x' end else print(2) end
local <?w?> = v
"
        )),
        "string|nil"
    );
    assert_eq!(
        ty(&format!(
            "{head}if not v then if Ok() then v = 'x' end end
local <?w?> = v
"
        )),
        "string|nil"
    );
    // A nested if that writes it on every path fills it.
    assert_eq!(
        ty(&format!(
            "{head}if not v then if Ok() then v = 'x' else v = 'y' end end
local <?w?> = v
"
        )),
        "string"
    );
    assert_eq!(
        ty(&format!(
            "{head}if not v then if Ok() then v = 'x' else v = 'y' end elseif #v > 2 then print(1) end
local <?w?> = v
"
        )),
        "string"
    );
    // A `do ... end` block runs straight through.
    assert_eq!(
        ty(&format!(
            "{head}if not v then do v = 'x' end end
local <?w?> = v
"
        )),
        "string"
    );
    assert_eq!(
        ty(&format!(
            "{head}if not v then v = key(); do if not v then return end end end
local <?w?> = v
"
        )),
        "string"
    );
    // One of the branch's own statements wrote it first.
    assert_eq!(
        ty(&format!(
            "{head}if not v then v = 'x'; if Ok() then v = 'y' end elseif #v > 2 then print(1) end
local <?w?> = v
"
        )),
        "string"
    );
    // Each test of an `or` keeps its own members.
    assert_eq!(
        ty("---@class Foo
---@param x Foo|string|integer|nil
local function f(x)
    if type(x) == 'table' or type(x) == 'string' then local <?w?> = x end
end
"),
        "string|Foo"
    );
    // `type(x)` tests reach into a union alias.
    assert_eq!(
        ty("---@alias L string|{ en: string }
---@param l L
local function f(l)
    if type(l) ~= 'table' then local <?w?> = l end
end
"),
        "string"
    );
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
    assert_eq!(
        ty(&format!(
            "{head}    if type(data.sound) == 'table' then data.sound = true end
    if data.sound == nil then data.sound = true end
    local <?w?> = data.sound
end
"
        )),
        "boolean"
    );
    // A plain write before the read.
    assert_eq!(
        ty(&format!(
            "{head}    data.sound = false
    local <?w?> = data.sound
end
"
        )),
        "boolean"
    );
    // A branch that leaves (`return`) adds nothing.
    assert_eq!(
        ty(&format!(
            "{head}    if data.sound == nil then return end
    if type(data.sound) == 'table' then data.sound = true end
    local <?w?> = data.sound
end
"
        )),
        "boolean"
    );
    // A write the walk cannot follow (in a loop) keeps the declared type.
    assert_eq!(
        ty(&format!(
            "{head}    for i = 1, 2 do data.sound = i end
    local <?w?> = data.sound
end
"
        )),
        "boolean|Snd|nil"
    );
    // The local itself written again: its new value is another table.
    assert_eq!(
        ty(&format!(
            "{head}    data.sound = true
    data = {{}} --[[@as Alert]]
    local <?w?> = data.sound
end
"
        )),
        "boolean|Snd|nil"
    );
    // A value the field cannot hold leaves its declared type: the write
    // is the mismatch.
    assert_eq!(
        ty(&format!(
            "{head}    data.n = 'x'
    local <?w?> = data.n
end
"
        )),
        "integer"
    );
    // Another field's write says nothing of this one.
    assert_eq!(
        ty(&format!(
            "{head}    if data.sound == nil then data.n = 1 end
    local <?w?> = data.sound
end
"
        )),
        "boolean|Snd|nil"
    );
}

#[test]
fn a_failed_table_test_drops_classes_but_not_vectors() {
    assert_eq!(
        ty("---@class Foo
---@param x Foo|string
local function f(x)
    if type(x) ~= 'table' then local <?w?> = x end
end
"),
        "string"
    );
    // A vector's `type()` is `vector3`: it may still be one.
    assert_eq!(
        ty("---@param x vector3|string
local function f(x)
    if type(x) ~= 'table' then local <?w?> = x end
end
"),
        "string|vector3"
    );
    // `io.open`'s file is userdata; a class over a basic type is that type.
    assert_eq!(
        ty("---@param f file*|string
local function f(f)
    if type(f) ~= 'table' then local <?w?> = f end
end
"),
        "string|file*"
    );
    assert_eq!(
        ty("---@class Handle : integer
---@class Wrapped : Handle
---@param h Wrapped|string
local function f(h)
    if type(h) ~= 'table' then local <?w?> = h end
end
"),
        "string|Wrapped"
    );
    assert_eq!(
        ty("---@class Snd
---@param s? boolean|Snd
local function f(s)
    if type(s) == 'table' then s = true end
    if s == nil then s = true end
    local <?w?> = s
end
"),
        "boolean"
    );
}

#[test]
fn a_sibling_return_of_an_alias_type_is_kept() {
    assert_eq!(
        ty("---@class Info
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
"),
        "string|nil"
    );
}

#[test]
fn library_overloads_by_arguments() {
    assert_eq!(
        ty("local <?v?> = vector(1.0, 2.0, 3.0)
"),
        "vector3"
    );
    assert_eq!(
        ty("local <?v?> = vec(1.0, 2.0)
"),
        "vector2"
    );
    assert_eq!(
        ty("local <?v?> = vector(1.0)
"),
        "number"
    );
}

#[test]
fn library_aliases_return_what_they_name() {
    // `vec3 = vector3`, and a native's old name: the function they name.
    assert_eq!(
        ty("local <?v?> = vec3(1, 2, 3)
"),
        "vector3"
    );
    assert_eq!(
        ty("local <?v?> = GetObjectOffsetFromCoords(0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0)
"),
        "vector3"
    );
    assert_eq!(
        ty("local function dir(z) return vec3(-math.sin(z), math.cos(z), 0.0) end
local <?d?> = dir(1)
"),
        "vector3"
    );
}

#[test]
fn classes_on_table_types() {
    let classes = "---@class Arr<T>: T[]\n---@class Wrap<K, V>: { [K]: V }\n---@class Map2<V>: table<string, V>\n---@class Plain: { [string]: boolean }\n---@class Sub: Wrap<string, integer>\n\n";
    let f = |param: &str, read: &str| {
        ty(&format!("{classes}---@param p {param}\nlocal function f(p)\nlocal <?x?> = {read}\nend\n"))
    };
    assert_eq!(f("Arr<number>", "p[1]"), "number");
    assert_eq!(f("Wrap<string, boolean>", "p.k"), "boolean");
    assert_eq!(f("Wrap<string, boolean>", "p['k']"), "boolean");
    assert_eq!(f("Map2<integer>", "p.k"), "integer");
    assert_eq!(f("Plain", "p.k"), "boolean");
    assert_eq!(f("Sub", "p.k"), "integer");
    assert_eq!(f("{ [string]: number }", "p.k"), "number");
    // A declared field still wins over the table type.
    assert_eq!(
        ty(
            "---@class P2: { [string]: boolean }\n---@field n integer\n\n---@param p P2\nlocal function f(p)\nlocal <?x?> = p.n\nend\n"
        ),
        "integer"
    );
}

#[test]
fn overrides_and_overloads() {
    // A parent's `---@param`, and classes that inherit each other: bounded.
    assert_eq!(
        ty(
            "---@class A\nlocal A = {}\n---@param x number\nfunction A:f(x) end\n---@class B: A\nlocal B = {}\nfunction B:f(<?x?>) end\n"
        ),
        "number"
    );
    assert_eq!(
        ty(
            "---@class A: B\nlocal A = {}\n---@class B: A\nlocal B = {}\nfunction A:f(x) end\nfunction B:f(<?x?>) end\n"
        ),
        "any"
    );
    assert_eq!(
        ty(
            "---@overload fun(a: 'x'): 1\n---@overload fun(a: 'y'): 2\nlocal function f(...) end\nlocal <?r?> = f('y')\n"
        ),
        "2"
    );
}

#[test]
fn library_generics() {
    assert_eq!(ty("local <?k?> = next()"), "nil");
    assert_eq!(ty("local <?k?> = next({ 'a' })"), "integer?");
    assert_eq!(
        ty("local function f(t)
    local <?k?> = next(t)
end"),
        "unknown"
    );
    assert_eq!(
        ty("local function f(t)
    for <?k?>, v in pairs(t) do end
end"),
        "unknown"
    );
    assert_eq!(
        ty("---@type table<string, number>
local t
for <?k?> in pairs(t) do end"),
        "string"
    );
    assert_eq!(
        ty("---@type table<string, number>
local t
local _, <?v?> = next(t)"),
        "number?"
    );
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
