//! Rule tests: each case lists `(code, flagged text)` pairs.

use super::*;
use crate::{names, parse};

/// The context of a file outside any resource, for the code-writing helpers.
fn cx() -> crate::FileCtx<'static> {
    crate::FileCtx::plain(crate::library::Game::Gta5, crate::manifest::FileSide::Unknown)
}

fn run(text: &str, ctx: &Context) -> Vec<(&'static str, String)> {
    let p = parse(text);
    let n = names(&p, text);
    lint(&p, text, &n, ctx).into_iter().map(|d| (d.code, text[d.range].to_string())).collect()
}

fn codes(text: &str) -> Vec<(&'static str, String)> {
    run(text, &Context::default())
}

fn has(found: &[(&'static str, String)], code: &str, at: &str) -> bool {
    found.iter().any(|(c, t)| *c == code && t == at)
}

fn only(found: &[(&'static str, String)], code: &str) -> Vec<String> {
    found.iter().filter(|(c, _)| *c == code).map(|(_, t)| t.clone()).collect()
}

fn client_ox() -> Context<'static> {
    Context { side: FileSide::Client, active: crate::plugin::Active::named(&["ox_lib"]), ..Context::default() }
}

#[test]
fn undefined_global_names_the_closest_and_never_auto_fixes() {
    let text = "local p = GetPlayerPedd(-1)\nif p == null then print(this, playerPed) end\n";
    let p = parse(text);
    let n = names(&p, text);
    let lints: Vec<Lint> = lint(&p, text, &n, &Context::default()).into_iter().filter(|l| l.code == "undefined-global").collect();
    let msgs: Vec<&str> = lints.iter().map(|l| l.message.as_str()).collect();
    assert_eq!(
        msgs,
        [
            "Undefined global `GetPlayerPedd`. Did you mean `GetPlayerPed`?",
            "Undefined global `null`. Did you mean `nil`?",
            "Undefined global `this`. Did you mean `self`?",
            // A lowercase name is a missing `local`, not the native `PlayerId`.
            "Undefined global `playerPed`.",
        ]
    );
    assert!(lints[..3].iter().all(|l| l.fix.is_some()));
    // A guess: the editor offers it, `apply_fixes` leaves it.
    assert_eq!(apply_fixes(text, &lints), (text.to_string(), 0));
}

#[test]
fn documented_functions_of_a_long_file_stay_linear() {
    // Each doc group finds its comment and the code under it by offset: a
    // scan of every statement of the file each time made a file of
    // documented functions quadratic (3,000 took 2 s in release). Four times
    // the functions must cost about four times as much, not sixteen.
    let time = |n: usize| {
        let text: String = (0..n).map(|i| format!("---@param x number\n---@return number\nlocal function f{i}(x)\n    return x\nend\n")).collect();
        (0..2)
            .map(|_| {
                let start = std::time::Instant::now();
                codes(&text);
                start.elapsed()
            })
            .min()
            .unwrap()
    };
    let (small, large) = (time(400), time(1_600));
    let ratio = large.as_secs_f64() / small.as_secs_f64();
    assert!(ratio < 7.0, "4x functions took {ratio:.1}x the time ({small:?} -> {large:?})");
}

#[test]
fn calls_of_local_functions_stay_linear() {
    // A read of a local function looks back for what set it: the walk stops
    // at its `local function` statement, not at the top of the file.
    let time = |n: usize| {
        let text: String = (0..n).map(|i| format!("local function f{i}(x)\n    return x\nend\nlocal v{i} = f{i}({i})\n")).collect();
        (0..2)
            .map(|_| {
                let start = std::time::Instant::now();
                codes(&text);
                start.elapsed()
            })
            .min()
            .unwrap()
    };
    let (small, large) = (time(300), time(1_200));
    let ratio = large.as_secs_f64() / small.as_secs_f64();
    assert!(ratio < 7.0, "4x functions took {ratio:.1}x the time ({small:?} -> {large:?})");
}

#[test]
fn a_table_filled_field_by_field_stays_linear() {
    // Each `M.kN = ...` reads `M`: the look back for what set it reuses the
    // look back of the statement before, not the whole file again.
    let time = |n: usize| {
        let text: String = std::iter::once("local M = {}\n".to_string())
            .chain((0..n).map(|i| format!("local function f{i}(x)\n    return x\nend\nM.k{i} = f{i}({i})\n")))
            .collect();
        (0..2)
            .map(|_| {
                let start = std::time::Instant::now();
                codes(&text);
                start.elapsed()
            })
            .min()
            .unwrap()
    };
    let (small, large) = (time(300), time(1_200));
    let ratio = large.as_secs_f64() / small.as_secs_f64();
    assert!(ratio < 7.0, "4x statements took {ratio:.1}x the time ({small:?} -> {large:?})");
}

#[test]
fn reads_of_a_global_stay_linear() {
    // A read of a global looks back for the guards and writes that narrow it:
    // the look back starts from them, not from every statement above.
    let time = |n: usize| {
        let text: String = std::iter::once("---@type table<string, integer>\nConfig = {}\n".to_string())
            .chain((0..n).map(|i| format!("print(Config.k{i}, Config[\"v{i}\"])\n")))
            .collect();
        (0..2)
            .map(|_| {
                let start = std::time::Instant::now();
                codes(&text);
                start.elapsed()
            })
            .min()
            .unwrap()
    };
    let (small, large) = (time(1_000), time(4_000));
    let ratio = large.as_secs_f64() / small.as_secs_f64();
    assert!(ratio < 7.0, "4x reads took {ratio:.1}x the time ({small:?} -> {large:?})");
}

#[test]
fn meta_file_declarations_keep_their_parameters() {
    // LuaLS: in a `---@meta` file an empty function only declares a signature.
    let f = codes("---@meta\n\n---@param a number\nlocal function f(a, ...) end\nlocal function g(b) print(1) end\nreturn f, g\n");
    assert_eq!(only(&f, "unused-local"), ["b"], "{f:?}");
    assert!(only(&f, "unused-vararg").is_empty(), "{f:?}");
    let f = codes("local function f(a, ...) end\nreturn f\n");
    assert_eq!(only(&f, "unused-local"), ["a"], "{f:?}");
    assert_eq!(only(&f, "unused-vararg"), ["..."], "{f:?}");
}

#[test]
fn unused_locals_as_luals() {
    let f = codes("local a = 1\nlocal t = {}\nt.x = 1\nlocal u = get()\nu.x = 1\nlocal _ = 2\nlocal function f(p) end\nprint(xx)\n");
    assert_eq!(only(&f, "unused-local"), ["a", "t", "t", "f", "p"], "{f:?}");
    // `xx` and `get` are undefined; `print` is in the library.
    assert_eq!(only(&f, "undefined-global"), ["get", "xx"]);
    let f = codes("local x <close> = nil\nlocal function g(...) end\ng()\n::top::\n");
    assert!(only(&f, "unused-local").is_empty());
    assert_eq!(only(&f, "unused-vararg"), ["..."]);
    assert_eq!(only(&f, "unused-label"), ["top"]);
}

#[test]
fn globals() {
    let f = codes("count = 1\nCount = 2\nprint(count, Count, Undefined)\nfunction helper() end\n");
    assert_eq!(only(&f, "lowercase-global"), ["count", "helper"]);
    assert_eq!(only(&f, "undefined-global"), ["Undefined"]);
    // ox_lib's globals: defined when the manifest loads it, explained when not.
    let f = codes("print(lib.x, cache.ped)\n");
    assert_eq!(only(&f, "undefined-global"), ["lib", "cache"]);
    assert!(run("print(lib.x, cache.ped)\n", &client_ox()).iter().all(|(c, _)| *c != "undefined-global"));
    let defined = |n: &str| n == "Shared";
    let ctx = Context { defined_elsewhere: &defined, ..Context::default() };
    assert!(run("print(Shared)\n", &ctx).is_empty());
    let ctx = Context { globals_unknown: true, ..Context::default() };
    assert!(run("print(Anything)\n", &ctx).is_empty());
    // A RedM-only CFX native: undefined for GTA V, defined for a `common` resource.
    assert_eq!(only(&codes("RegisterRawKeymap('a', print, print, 1, true)\n"), "undefined-global"), ["RegisterRawKeymap"]);
    let common = Context { both_games: true, ..Context::default() };
    assert!(only(&run("RegisterRawKeymap('a', print, print, 1, true)\n", &common), "undefined-global").is_empty());
}

#[test]
fn luals_shape_rules() {
    let f = codes("local x = 1\ndo local x = 2 print(x) end print(x)\nif x then end\nfor i = 10, 1 do print(i) end\nfor i = #t, 1 do print(i) end\nlocal a, b = 1\nlocal c = 1, 2\nprint(a, b, c)\n");
    assert_eq!(only(&f, "redefined-local"), ["x"]);
    assert_eq!(only(&f, "empty-block"), ["if x then end"]);
    assert_eq!(only(&f, "count-down-loop"), ["10, 1", "#t, 1"]);
    let g = codes("for dx = -1, 1 do print(dx) end\nfor i = 1, -1 do print(i) end\nwhile true do break; end\n");
    assert_eq!(only(&g, "count-down-loop"), ["1, -1"]);
    assert!(only(&g, "code-after-break").is_empty());
    assert_eq!(only(&f, "unbalanced-assignments"), ["b"]);
    assert_eq!(only(&f, "redundant-value"), ["2"]);
    let f = codes("t = { a = 1, a = 2, [1] = 'x', 'y' }\nwhile true do break print(1) end\nf\n(g)()\nx = 1 \n");
    assert_eq!(only(&f, "duplicate-index"), ["a", "a", "1", "'y'"]);
    assert!(has(&f, "code-after-break", "print(1)"));
    assert!(has(&f, "newline-call", "f\n(g)"));
    assert!(has(&f, "trailing-space", " "));
}

#[test]
fn suppression_comments() {
    let text = "---@diagnostic disable-next-line: undefined-global\nprint(A)\nprint(B) ---@diagnostic disable-line\n---@diagnostic disable: undefined-global\nprint(C)\n---@diagnostic enable: undefined-global\nprint(D)\n";
    assert_eq!(only(&codes(text), "undefined-global"), ["D"]);
    // A note after the directive is not part of it.
    let f = codes("---@diagnostic disable-next-line: undefined-global -- why\nprint(B)\n---@diagnostic disable -- vendored, kept unchanged\nprint(A)\n");
    assert!(only(&f, "undefined-global").is_empty(), "{f:?}");
    let mut config = LintConfig::default();
    config.disable.insert("undefined-global".into());
    let ctx = Context { config: &config, ..Context::default() };
    assert!(run("print(X)\n", &ctx).is_empty());
    let mut config = LintConfig::default();
    config.severity.insert("undefined-global".into(), Some(Severity::Error));
    let ctx = Context { config: &config, ..Context::default() };
    let p = parse("print(X)\n");
    let n = names(&p, "print(X)\n");
    assert_eq!(lint(&p, "print(X)\n", &n, &ctx)[0].severity, Severity::Error);
}

#[test]
fn fivem_rules() {
    let f = codes("local h = `adder`\nlocal g = GetHashKey('x')\nCitizen.Wait(0)\nlocal d = Vdist(1,2,3,4,5,6)\nlocal p = GetPlayerPed(-1)\nprint(h, g, d, p)\n");
    assert!(has(&f, "fivem/backtick-hash", "`adder`"));
    assert!(has(&f, "fivem/gethashkey", "GetHashKey"));
    assert!(has(&f, "fivem/citizen-prefix", "Citizen.Wait"));
    assert!(has(&f, "fivem/native-distance", "Vdist"));
    assert!(has(&f, "fivem/getplayerped-self", "GetPlayerPed(-1)"));
    // A local named like a native is not the native.
    assert!(only(&codes("local function GetHashKey(x) return x end\nprint(GetHashKey('a'))\n"), "fivem/gethashkey").is_empty());
}

#[test]
fn loops_and_handlers() {
    let f = codes("CreateThread(function()\n  while true do\n    local p = PlayerPedId()\n    SetEntityHealth(p, 200)\n  end\nend)\n");
    assert_eq!(only(&f, "fivem/loop-without-wait"), ["while"]);
    // Waits, breaks or calls into unknown code (which may wait) are fine.
    for body in ["Wait(0)", "if x then break end", "Process()", "obj:step()"] {
        let text = format!("while true do\n  {body}\nend\n");
        assert!(only(&codes(&text), "fivem/loop-without-wait").is_empty(), "{body}");
    }
    let f = codes("for i = 1, 10 do print(PlayerPedId()) end\nwhile true do local p = PlayerPedId() Wait(0) end\nfor _, v in ipairs(GetNearby(PlayerPedId())) do print(v) end\n");
    assert_eq!(only(&f, "fivem/invariant-native-in-loop"), ["PlayerPedId()"]);
    // A `for` header runs once.
    let f = codes("for _, k in ipairs({ 'a', 'b' }) do print(k) end\nfor i = 1, 2 do print(table.concat({ 'a', 'b' })) end\n");
    assert_eq!(only(&f, "perf/constant-table-in-loop"), ["{ 'a', 'b' }"]);
    let f = codes(
        "RegisterNetEvent('a', function()\n  local src = source\n  Wait(100)\n  print(source)\n  local r = MySQL.query.await('x', { source })\nend)\n",
    );
    assert_eq!(only(&f, "fivem/source-after-wait"), ["source", "source"]);
    let f = codes("RegisterNetEvent('a', function()\n  local r = MySQL.query.await('x', { source })\nend)\n");
    assert!(only(&f, "fivem/source-after-wait").is_empty());
}

#[test]
fn hashes_and_sides() {
    let f = codes("if model == 2971866336 then end\nlocal t = { [3000000000] = 1 }\nprint(t)\n");
    assert_eq!(only(&f, "fivem/unsigned-hash"), ["2971866336", "3000000000"]);
    // The server's `weaponDamageEvent` sends `weaponType` unsigned; `giveWeaponEvent` signed.
    let f = codes("AddEventHandler('weaponDamageEvent', function(sender, data)
  if data.weaponType == 2725352035 then print(sender) end
end)
AddEventHandler('giveWeaponEvent', function(sender, data)
  if data.weaponType == 2725352035 then print(sender) end
end)
");
    assert_eq!(only(&f, "fivem/unsigned-hash"), ["2725352035"]);
    let server = Context { side: FileSide::Server, ..Context::default() };
    let f = run("local p = PlayerPedId()\nprint(p, GetPlayerName(1))\n", &server);
    assert_eq!(only(&f, "fivem/wrong-side-native"), ["PlayerPedId"]);
    let client = Context { side: FileSide::Client, ..Context::default() };
    let f = run("print(GetPlayerName(1))\nDropPlayer(1, 'x')\n", &client);
    assert_eq!(only(&f, "fivem/wrong-side-native"), ["DropPlayer"]);
    // A global the file defines itself is not the native.
    let f = run("function DropPlayer(id) print(id) end\nDropPlayer(1)\n", &client);
    assert!(only(&f, "fivem/wrong-side-native").is_empty());
}

#[test]
fn type_tests_narrow() {
    // `type(x) ~= 'table'` then return, and `assert(type(x) == 'table')`: a
    // value of unknown type is a table after either.
    let src = "local store = {}\n---@param layout string\nfunction store.set(layout) print(layout) end\nlocal function f(source, data)\n    if not source or type(data) ~= 'table' then return false end\n    store.set(data)\nend\nlocal function g(data)\n    assert(type(data) == 'table')\n    store.set(data)\nend\nprint(f, g)\n";
    assert_eq!(only(&codes(src), "param-type-mismatch"), ["data", "data"]);
}

#[test]
fn native_handle_kinds() {
    // A handle of another kind: a native's call or a local set once from one.
    // A ped fits an entity, an entity may be a ped; a local written again, an
    // unknown side, a wrapper of the same name are left alone.
    let client = Context { side: FileSide::Client, ..Context::default() };
    let server = Context { side: FileSide::Server, ..Context::default() };
    let text = "local ped = PlayerPedId()\nlocal veh = GetVehiclePedIsIn(ped, false)\nSetPedArmour(veh, 100)\nSetPedArmour(ped, 100)\nDisablePlayerFiring(PlayerPedId(), true)\nprint(GetEntityCoords(PlayerId()), GetEntityCoords(veh))\nlocal e = GetEntityAttachedTo(veh)\nSetPedArmour(e, 1)\nlocal moved = PlayerPedId()\nmoved = GetVehiclePedIsIn(moved, false)\nSetPedArmour(moved, 1)\nDoesEntityExist(AddBlipForEntity(veh))\n";
    let f = run(text, &client);
    assert_eq!(only(&f, "param-type-mismatch"), ["veh", "PlayerPedId()", "PlayerId()", "AddBlipForEntity(veh)"]);
    assert!(only(&run(text, &Context::default()), "param-type-mismatch").is_empty());
    assert!(only(&run(&format!("function SetPedArmour(a, b) end\n{text}"), &client), "param-type-mismatch").iter().all(|s| *s != "veh"));
    // On the server a player is a source: not a handle kind.
    let f = run("local ped = GetPlayerPed(source)\nlocal v = GetVehiclePedIsIn(ped, false)\nSetPedArmour(v, 100)\nSetPedArmour(ped, 1)\n", &server);
    assert_eq!(only(&f, "param-type-mismatch"), ["v"]);
    // Network and server ids.
    let f = run("local veh = GetVehiclePedIsIn(PlayerPedId(), false)\nlocal net = VehToNet(veh)\nIsVehicleDamaged(net)\nIsVehicleDamaged(NetToVeh(net))\nNetworkGetEntityFromNetworkId(veh)\nNetworkGetEntityFromNetworkId(net)\nGetPlayerPed(GetPlayerServerId(PlayerId()))\nGetPlayerFromServerId(PlayerId())\nGetPlayerFromServerId(GetPlayerServerId(PlayerId()))\nlocal function f(vehicle) local vehicle = NetworkGetEntityFromNetworkId(vehicle) return vehicle end\n", &client);
    assert_eq!(only(&f, "param-type-mismatch"), ["net", "veh", "GetPlayerServerId(PlayerId())", "PlayerId()"], "{f:?}");
}

/// `local owned, access = need(k)`: where `owned` is tested, `access` holds
/// only what the function's returns that fit the test give in its place
/// (`return nil, "ERR"` / `return owned, info`).
#[test]
fn a_sibling_return_holds_what_the_fitting_returns_give() {
    let src = "---@class Info\n---@field perms table\n\n---@return Info?\nlocal function getInfo() return nil end\n\n---@param key any\n---@return table? owned\n---@return Info|string access or errKey\nlocal function need(key)\n    if type(key) ~= 'string' then return nil, 'ERR_A' end\n    local info = getInfo()\n    if not info then return nil, 'ERR_B' end\n    return {}, info\nend\n\nlocal function use()\n    local owned, access = need('k')\n    if not owned then\n        ---@type string\n        local e = access\n        print(e)\n        return\n    end\n    ---@type Info\n    local i = access\n    print(i)\nend\n\n---@param key any\n---@return table? owned\n---@return Info|string access\nlocal function loose(key)\n    if key then return {}, 'kept' end\n    return nil, 'ERR'\nend\n\nlocal function use2()\n    local owned, access = loose('k')\n    if owned then\n        ---@type Info\n        local j = access\n        print(j)\n    end\nend\nuse() use2()\n";
    let config = crate::lint::LintConfig { weak_nil_check: Some(false), ..Default::default() };
    let found = run(src, &Context { config: &config, ..Context::default() });
    // `loose` gives a string with a set `owned`: `j` stays a mismatch.
    assert_eq!(only(&found, "assign-type-mismatch"), ["j"], "{found:?}");
}

/// An `if` whose every branch writes the local ends with those writes, also
/// when its conditions test a sibling of it (`if owned then err = 'x' else
/// err = 'y' end` after `local owned, err = f()`).
#[test]
fn an_if_writing_every_branch_ends_with_its_writes() {
    let src = "---@return table? owned\n---@return string? err\nlocal function maybe(a)\n    if a == 1 then return nil, 'e' end\n    if a == 2 then return {}, nil end\n    return {}, 'z'\nend\nlocal function use(q)\n    local owned, err = maybe(1)\n    if owned then err = 'x' else err = 'y' end\n    print(err:upper())\n    local owned2, err2 = maybe(q)\n    if owned2 then err2 = 'x' elseif q then err2 = 'y' else err2 = 'w' end\n    print(err2:upper())\n    local owned3, err3 = maybe(q)\n    if owned3 then print(1) else err3 = 'y' end\n    print(err3:upper())\nend\nuse(1)\n";
    let config = crate::lint::LintConfig { weak_nil_check: Some(false), ..Default::default() };
    let found = run(src, &Context { config: &config, ..Context::default() });
    // `err3`: `owned3` set leaves `err3` as `maybe` gave it, nil or 'z'.
    assert_eq!(only(&found, "need-check-nil"), ["err3"], "{found:?}");
}

/// A returned local stays guarded past an `if` that only narrows it (`if m
/// and m.ready then ... else return end`).
#[test]
fn a_guard_holds_past_an_if_that_only_narrows() {
    let src = "Cache = {}\n---@param id string\n---@return table? v\n---@return string? err\nlocal function find(id)\n    local m = Cache[id]\n    if not m then return nil, 'x' end\n    if m and m.ready then print(1) else return nil, 'y' end\n    return m, nil\nend\nlocal function use()\n    local v, err = find('a')\n    if err then return end\n    print(v.x)\nend\n---@param id string\n---@return table? v\n---@return string? err\nlocal function lose(id)\n    local m = Cache[id]\n    if not m then return nil, 'x' end\n    if id == '' then m = nil end\n    return m, nil\nend\nlocal function use2()\n    local w, err = lose('a')\n    if err then return end\n    print(w.x)\nend\nuse() use2()\n";
    let config = crate::lint::LintConfig { weak_nil_check: Some(false), ..Default::default() };
    let found = run(src, &Context { config: &config, ..Context::default() });
    // `lose`: the `if` writes `m`, so the guard above it no longer holds.
    assert_eq!(only(&found, "need-check-nil"), ["w"], "{found:?}");
}

/// `local name = key and f(key) or nil`: `name` is truthy just when `key and
/// f(key)` is, so a test of `name` narrows `key` as a test of `key and f(key)`.
#[test]
fn a_local_ending_in_or_nil_is_tested_as_its_left_side() {
    let src = "---@param id string\n---@param key string|false|nil\nlocal function f(id, key)\n    local name = key and (id .. key) or nil\n    if not name then return end\n    ---@type string\n    local a = key\n    print(a)\nend\n---@param key string|false|nil\nlocal function g(key)\n    local on = (key and true) or false\n    if on then\n        ---@type string\n        local b = key\n        print(b)\n    end\nend\n---@param key string|false|nil\nlocal function h(key)\n    local name = key or nil\n    if name == nil then return end\n    ---@type string\n    local c = key\n    print(c)\nend\nf('a', 'b') g('b') h('b')\n";
    let config = crate::lint::LintConfig { weak_nil_check: Some(false), ..Default::default() };
    let found = run(src, &Context { config: &config, ..Context::default() });
    // `h`: `key` false leaves `name` nil too, so `name == nil` does not tell
    // `key` is not `false` (the alias is only for truthiness tests).
    assert_eq!(only(&found, "assign-type-mismatch"), ["c"], "{found:?}");
}

/// After an `if` whose other branches leave, only the branches that fall
/// through ran, each with its own condition held: `if name then ... else
/// return end` leaves `name` set, as `if not name then return end` does.
#[test]
fn an_if_narrows_by_the_branches_that_fall_through() {
    let src = "---@param name? string\n---@param src? number\nlocal function f(name, src)\n    if name then\n        print(1)\n    else\n        return\n    end\n    ---@type string\n    local a = name\n    print(a)\nend\n---@param name? string\n---@param src? number\nlocal function g(name, src)\n    if src then\n        return\n    elseif name then\n        print(src)\n    else\n        return\n    end\n    ---@type string\n    local b = name\n    print(b)\nend\n---@param name? string\nlocal function h(name)\n    if name == 'z' then\n        print(1)\n    elseif not name then\n        return\n    end\n    ---@type string\n    local c = name\n    print(c)\nend\n---@param name? string\nlocal function k(name)\n    if name then\n        print(1)\n    else\n        print(2)\n    end\n    ---@type string\n    local e = name\n    print(e)\nend\n---@return string\nlocal function look() return 'x' end\n---@param name? string\n---@param src? number\nlocal function m(name, src)\n    if src then\n        name = name or look()\n    elseif name then\n        print(src)\n    else\n        return\n    end\n    ---@type string\n    local q = name\n    print(q)\nend\nf('a', 1) g('a', 1) h('a') k('a') m('a', 1)\n";
    let config = crate::lint::LintConfig { weak_nil_check: Some(false), ..Default::default() };
    let found = run(src, &Context { config: &config, ..Context::default() });
    // `k`: both branches fall through, so `name` may still be nil.
    assert_eq!(only(&found, "assign-type-mismatch"), ["e"], "{found:?}");
}

/// A documented parameter no code writes is weighed in a constructor as a
/// documented local is: its `---@param` type holds throughout.
#[test]
fn documented_parameters_are_weighed_in_constructors() {
    let src = "---@param s string\n---@param n number\nlocal function f(s, n)\n    ---@type { a: number }\n    local t = { a = s }\n    ---@type { a: number }\n    local u = { a = n }\n    n = 'x'\n    ---@type { a: string }\n    local w = { a = n }\n    print(t, u, w)\nend\nf('a', 1)\n";
    assert_eq!(only(&codes(src), "assign-type-mismatch"), ["a"]);
}

/// A look back that met an answer still being worked out (`mode` read
/// inside the call that sets it) is not kept for later reads: the last
/// `mode` is the string `Load` returns.
#[test]
fn a_look_back_through_an_unfinished_answer_is_not_reused() {
    let src = "local mode = Load()\nlocal n = 0\nlocal function current() return mode end\nfunction Load() local prev = current() return 'idle', prev end\n---@type number\nlocal k = mode\nprint(n, k)\n";
    assert_eq!(only(&codes(src), "assign-type-mismatch"), ["k"]);
}

/// A call given the table (an argument, a method's receiver) may set its
/// fields: a write before it does not settle a read after it.
#[test]
fn a_field_handed_to_a_call_is_not_settled_by_writes_before() {
    let text = "---@class Job\n---@field value integer|string\n---@param j Job\nlocal function fill(j) j.value = 'done' end\n---@param job Job\nlocal function run(job)\n    job.value = 0\n    fill(job)\n    if job.value == 'done' then return end\nend\nrun({ value = 1 })\n";
    assert_eq!(only(&codes(text), "type/no-overlap"), Vec::<String>::new());
    let method = "---@class Obj\n---@field x integer|string\nlocal Obj = {}\nfunction Obj:load() self.x = 'done' end\nfunction Obj:run()\n    self.x = 0\n    self:load()\n    if self.x == 'done' then return end\nend\n";
    assert_eq!(only(&codes(method), "type/no-overlap"), Vec::<String>::new());
    // A call given only a field of it: the write holds.
    let field = text.replace("    fill(job)\n", "    print(job.value)\n");
    assert_eq!(only(&codes(&field), "type/no-overlap"), ["job.value == 'done'"]);
    // Writes after the call still count.
    let after = text.replace("    fill(job)\n", "    fill(job)\n    job.value = 1\n");
    assert_eq!(only(&codes(&after), "type/no-overlap"), ["job.value == 'done'"]);
}

/// A field read in a `repeat ... until` condition comes after the loop's
/// body: the writes before the loop do not settle it.
#[test]
fn a_loop_condition_reads_the_fields_its_body_writes() {
    let text = "---@class Job\n---@field value integer|string\n---@return string\nlocal function poll() return 'x' end\n---@param job Job\nlocal function run(job)\n    job.value = 0\n    repeat job.value = poll() until job.value == 'done'\nend\nrun({ value = 1 })\n";
    assert_eq!(only(&codes(text), "type/no-overlap"), Vec::<String>::new());
    let while_loop = text.replace("    repeat job.value = poll() until job.value == 'done'\n", "    while job.value ~= 'done' do job.value = poll() end\n");
    assert_eq!(only(&codes(&while_loop), "type/no-overlap"), Vec::<String>::new());
    // A polling loop: something else sets the field while it waits.
    let polling = text.replace("    repeat job.value = poll() until job.value == 'done'\n", "    while job.value ~= 'done' do poll() end\n");
    assert_eq!(only(&codes(&polling), "type/no-overlap"), Vec::<String>::new());
    // After the loop, the walk still reads the statements before it.
    let after = text.replace("    repeat job.value = poll() until job.value == 'done'\n", "    if job.value == 'done' then return end\n");
    assert_eq!(only(&codes(&after), "type/no-overlap"), ["job.value == 'done'"]);
}

/// A constructor field no code writes again is read as LuaLS reads it: its
/// value's type is checked where a typed local takes it; a field written
/// again (`w.n = 's'`, `x[k] = v`) is not.
#[test]
fn settled_constructor_fields_are_checked() {
    let src = "---@return number\nlocal function now() return 1 end\n---@class A2\nlocal a = { now = now, n = 1 }\nlocal plain = { now = now }\n---@class B2\nlocal b = { app = a }\nlocal w = { n = 1 }\nw.n = 's'\nlocal x = { n = 1 }\nlocal k = 'n'\nx[k] = 's'\n---@type string\nlocal s1 = a.now()\n---@type string\nlocal s2 = a.n\n---@type string\nlocal s3 = a.now\n---@type string\nlocal s4 = plain.now()\n---@type string\nlocal s5 = b.app.now()\n---@type string\nlocal s6 = b.app\n---@type string\nlocal s7 = w.n\n---@type string\nlocal s8 = x.n\nprint(s1, s2, s3, s4, s5, s6, s7, s8)\n";
    assert_eq!(only(&codes(src), "assign-type-mismatch"), ["s1", "s2", "s3", "s4", "s5", "s6"]);
}

/// A documented function written as a field of a local table, in its
/// constructor or by `t.f = function`, checks its arguments as `function t.f`
/// does (LuaLS).
#[test]
fn table_field_functions_check_their_arguments() {
    let src = "local t = {\n    ---@param p number\n    fn = function(p) return p end,\n}\nt.fn('s')\nlocal u = {}\n---@param p number\nfunction u.fn(p) return p end\nu.fn('s')\nlocal v = {}\n---@param p number\nv.fn = function(p) return p end\nv.fn('s')\nlocal w = { fn = function(p) return p end }\nw.fn = 1\nreturn t, u, v, w\n";
    assert_eq!(only(&codes(src), "param-type-mismatch"), ["'s'", "'s'", "'s'"]);
}

/// `type(x) == 'string' and f(x) or x` with `f(x)` never falsy: the `or` side
/// runs only when the test was false, so `x` is not a string there.
#[test]
fn or_after_an_always_truthy_and_narrows() {
    let src = "---@param model string|number\n---@return integer\nlocal function f(model)\n    local hash = type(model) == 'string' and joaat(model) or model\n    return hash % 2\nend\n---@param m string|number\n---@param s string\n---@return integer\nlocal function g(m, s)\n    local x = type(m) == 'string' and s or m\n    return x % 2\nend\nreturn f, g\n";
    let config = crate::lint::LintConfig { strict: true, ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert_eq!(only(&f, "type/bad-operand"), ["x"], "{f:?}");
}

/// A `BOOL*` out argument comes back from FiveM's Lua as an integer
/// (`PointerValueInt`), the native's own `BOOL` result as `false` or that
/// integer (`ReturnResultAnyway`), never `true`; a `BOOL` argument takes
/// either back.
#[test]
fn native_bool_results_are_false_or_an_integer() {
    let src = "---@param b boolean\nlocal function f(b) return b end\n---@param n integer\nlocal function g(n) return n end\nlocal _, hit = GetShapeTestResult(1)\nlocal on, lights = GetVehicleLightsState(1)\nprint(f(hit), g(hit), f(on), g(lights))\nSetEntityVisible(1, IsEntityVisible(2), false)\nSetEntityVisible(1, hit, false)\n";
    assert_eq!(only(&codes(src), "param-type-mismatch"), ["hit", "on"]);
    let male = "local male = IsPedMale(1)\nif male == true then print(male) end\nif IsPedMale(2) == 1 then print(2) end\n";
    assert_eq!(only(&codes(male), "type/no-overlap"), ["male == true"]);
}

/// With `use_experimental_fxv2_oal` FiveM's typed bridge returns a native's
/// `BOOL` and its `BOOL*` outs as booleans; a native it leaves to the old
/// bridge keeps `false` or an integer, and a file resources of both kinds load
/// may get either.
#[test]
fn native_bool_results_follow_the_bridge() {
    use crate::manifest::NativeBridge;
    let src = "local _, hit = GetShapeTestResult(1)\nlocal male = IsPedMale(2)\nlocal intact = IsVehicleWindowIntact(3, 0)\nif hit == true or hit == 1 then print(1) end\nif male == true or male == 1 then print(2) end\nif intact == true or intact == 1 then print(3) end\n";
    let with = |bridge| only(&run(src, &Context { bridge, ..Context::default() }), "type/no-overlap");
    assert_eq!(with(NativeBridge::Old), ["hit == true", "male == true", "intact == true"]);
    assert_eq!(with(NativeBridge::Typed), ["hit == 1", "male == 1", "intact == true"]);
    assert_eq!(with(NativeBridge::Both), ["intact == true"]);
    // `GetCurrentPedWeapon`: a client BOOL, a server Hash of the same name.
    let armed = "local armed = GetCurrentPedWeapon(1, true)\nif armed == true or armed == 1 then print(1) end\n";
    let found = only(&run(armed, &Context { bridge: NativeBridge::Typed, side: crate::manifest::FileSide::Client, ..Context::default() }), "type/no-overlap");
    assert_eq!(found, ["armed == 1"]);
    let found = only(&run(armed, &Context { bridge: NativeBridge::Typed, side: crate::manifest::FileSide::Server, ..Context::default() }), "type/no-overlap");
    assert_eq!(found, ["armed == true"]);
    // A shared file runs on both: a boolean on the client, a Hash on the server.
    for side in [crate::manifest::FileSide::Shared, crate::manifest::FileSide::Unknown] {
        let found = only(&run(armed, &Context { bridge: NativeBridge::Typed, side, ..Context::default() }), "type/no-overlap");
        assert!(found.is_empty(), "{side:?}: {found:?}");
    }
    // RedM: its own natives' facts (`natives_rdr3.lua`).
    let redm = "local mounted = IsPedOnMount(1)\nif mounted == true or mounted == 1 then print(1) end\n";
    let found = only(&run(redm, &Context { bridge: NativeBridge::Typed, game: crate::library::Game::Rdr3, ..Context::default() }), "type/no-overlap");
    assert_eq!(found, ["mounted == 1"]);
    // A native only RedM has: `IsPedOpeningDoor` (a `BOOL`).
    let tied = "local tied = IsPedOpeningDoor(1)\nif tied == true or tied == 1 then print(1) end\n";
    let found = only(&run(tied, &Context { bridge: NativeBridge::Typed, game: crate::library::Game::Rdr3, ..Context::default() }), "type/no-overlap");
    assert_eq!(found, ["tied == 1"]);
}

/// A native whose client and server functions give different values
/// (`GetCurrentPedWeapon`: client a `BOOL` and a Hash, server a Hash): a
/// shared file runs on both, so the second value may be nil; a file of
/// unknown side runs on one of them, which is not known, so it is not.
#[test]
fn a_native_of_both_sides_in_a_file_of_unknown_side() {
    use crate::manifest::FileSide;
    let src = "local ok, hash = GetCurrentPedWeapon(1, true)\nprint(ok, hash + 1)\n";
    let config = crate::lint::LintConfig { strict: true, ..Default::default() };
    let with = |side| only(&run(src, &Context { config: &config, side, ..Context::default() }), "need-check-nil");
    assert_eq!(with(FileSide::Shared), ["hash"]);
    assert!(with(FileSide::Unknown).is_empty());
    assert!(with(FileSide::Client).is_empty());
}

/// What the code-writing helpers write (a function's doc, a class's
/// fields) follows the file's native bridge as its checks do.
#[test]
fn written_types_follow_the_bridge() {
    use crate::manifest::NativeBridge;
    let src = "local function male()\n    return IsPedMale(1)\nend\nlocal shop = { open = IsPedMale(1) }\nprint(male(), shop)\n";
    let p = parse(src);
    let n = names(&p, src);
    let at = |s: &str| TextSize::from(src.find(s).unwrap() as u32);
    let written = |fix: Option<super::Fix>| fix.expect("a fix").edits.into_iter().map(|(_, t)| t).collect::<String>();
    let typed = crate::FileCtx { bridge: NativeBridge::Typed, ..cx() };
    let doc = written(super::generate_doc(&p, &n, src, at("local function"), &typed));
    assert!(doc.contains("---@return boolean") && !doc.contains("integer"), "{doc}");
    let class = written(super::generate_class(&p, &n, src, at("shop"), &typed));
    assert!(class.contains("---@field open boolean"), "{class}");
    let doc = written(super::generate_doc(&p, &n, src, at("local function"), &cx()));
    assert!(doc.contains("integer"), "{doc}");
    // An injected field's `---@field`, from the value written.
    let src = "---@class Shop\nlocal Shop = {}\nShop.open = IsPedMale(1)\nprint(Shop)\n";
    let p = parse(src);
    let n = names(&p, src);
    let open = TextRange::at(TextSize::from(src.find("open").unwrap() as u32), TextSize::from(4));
    let lint = crate::lint::Lint { range: open, code: "inject-field", message: "`Shop` has no field `open`: declare it in `Shop`.".into(), severity: Severity::Error, tag: None, fix: None };
    let field = super::suggestions(&p, &n, src, &lint, &typed).into_iter().flat_map(|f| f.edits).map(|(_, t)| t).collect::<String>();
    assert!(field.contains("---@field open boolean"), "{field}");
    // A value that is only nil: `any`.
    for value in ["local v\nShop.open = v", "local v = nil\nShop.open = v", "---@return nil\nlocal function none() end\nShop.open = none()"] {
        let src = format!("---@class Shop\nlocal Shop = {{}}\n{value}\nprint(Shop)\n");
        let p = parse(&src);
        let n = names(&p, &src);
        let open = TextRange::at(TextSize::from(src.find("open").unwrap() as u32), TextSize::from(4));
        let lint = crate::lint::Lint { range: open, code: "inject-field", message: "`Shop` has no field `open`: declare it in `Shop`.".into(), severity: Severity::Error, tag: None, fix: None };
        let field = super::suggestions(&p, &n, &src, &lint, &typed).into_iter().flat_map(|f| f.edits).map(|(_, t)| t).collect::<String>();
        assert!(field.contains("---@field open any"), "{value}: {field}");
    }
}

/// The typed bridge passes each argument to one parameter: a vector given
/// for coordinates is not spread over them (each becomes 0). A native the
/// typed bridge leaves to the old one still spreads it.
#[test]
fn a_vector_is_not_spread_under_the_typed_bridge() {
    use crate::manifest::{FileSide, NativeBridge};
    let src = "local coords = vector3(1.0, 2.0, 3.0)\nSetEntityCoords(1, coords, false, false, false, false)\nlocal ok = FindSpawnPointInDirection(coords, coords, 10.0)\nprint(ok)\n";
    let with = |bridge| only(&run(src, &Context { bridge, side: FileSide::Client, ..Context::default() }), "param-type-mismatch");
    assert_eq!(with(NativeBridge::Typed), ["coords"]);
    assert!(with(NativeBridge::Old).is_empty());
    assert!(with(NativeBridge::Both).is_empty());
    let typed = |src: &str| only(&run(src, &Context { bridge: NativeBridge::Typed, side: FileSide::Client, ..Context::default() }), "param-type-mismatch");
    // A local rewritten later, or one that may be no vector: not sure.
    assert!(typed("local c = vector3(1.0, 2.0, 3.0)\nc = 5.0\nSetEntityCoords(1, c, 0.0, 0.0, false, false, false, false)\n").is_empty());
    assert!(typed("local c = math.random() > 0.5 and vector3(1.0, 2.0, 3.0) or 1.0\nSetEntityCoords(1, c, 0.0, 0.0, false, false, false, false)\n").is_empty());
    // Coordinates given one by one.
    assert!(typed("local c = vector3(1.0, 2.0, 3.0)\nSetEntityCoords(1, c.x, c.y, c.z, false, false, false, false)\n").is_empty());
    // A native of one name on the client and the server is checked by the
    // file's side (`GetCurrentPedWeapon`).
    let wrong = "GetCurrentPedWeapon('ped', true)\n";
    for side in [FileSide::Client, FileSide::Server] {
        assert_eq!(only(&run(wrong, &Context { side, ..Context::default() }), "param-type-mismatch"), ["'ped'"]);
    }
}

#[test]
fn native_argument_types() {
    let bad = |src: &str| only(&codes(src), "param-type-mismatch");
    // A string or a function for a number or boolean parameter.
    assert_eq!(bad("SetEntityHealth(1, '100')\n"), ["'100'"]);
    assert_eq!(bad("local h = 'x'\nlocal function cb() end\nSetEntityHealth(h, cb)\nSetEntityHealth(1, function() end)\n"), ["h", "cb", "function() end"]);
    assert_eq!(bad("SetEntityVisible(1, 'false', false)\n"), ["'false'"]);
    // Left alone: a hash, nil and booleans (0 / 1), a table (`__data`), an
    // unknown value, numbers.
    assert!(bad("RequestModel('adder')\nSetEntityHealth(1, nil)\nSetEntityHealth(1, true)\n").is_empty());
    assert!(bad("SetEntityHealth({}, 100)\nSetEntityHealth(Ped, X)\nSetEntityHealth(1, 1.5)\n").is_empty());
    // A vector fills three parameters: the ones after it are not checked, nor
    // after a value that may be one.
    assert!(bad("SetEntityCoords(1, vector3(1, 2, 3), 'a', false, false, false)\n").is_empty());
    assert!(bad("GetInteriorAtCoordsWithType(V.coords, 'mxc')\n").is_empty());
    // An unknown value on a parameter that is not a number is not a vector.
    assert_eq!(bad("local function f(ped) SetEntityHealth(ped, '100') end\nf(1)\n"), ["'100'"]);
    // A local typed by its first value and changed later.
    assert!(bad("local h = ''\nCreateThread(function() h = 1 end)\nSetEntityHealth(1, h)\n").is_empty());
    assert_eq!(bad("AddExplosion(C.x, C.y, C.z, 'EXPLOSION_TANKER', 2.0, true, false, 2.0)\n"), ["'EXPLOSION_TANKER'"]);
    // A global the file defines itself is not the native.
    assert!(bad("function SetEntityHealth(a, b) print(a, b) end\nSetEntityHealth(1, 'x')\n").is_empty());
}

#[test]
fn renamed_natives() {
    let f = codes("local v = 1\nprint(GetVehicleCurrentAcceleration(v), N_0x153973ab99fe8980(v, 1), GetVehicleThrottleOffset(v))\n");
    assert_eq!(only(&f, "fivem/renamed-native"), ["GetVehicleCurrentAcceleration", "N_0x153973ab99fe8980"]);
    // FiveM defines the hash name too.
    assert!(only(&f, "undefined-global").is_empty(), "{f:?}");
    // The file's own global of that name; RedM.
    assert!(only(&codes("function SetPedDecoration() end\nSetPedDecoration()\n"), "fivem/renamed-native").is_empty());
    let redm = Context { game: Game::Rdr3, ..Context::default() };
    assert!(only(&run("SetPedDecoration(1, 2, 3)\n", &redm), "fivem/renamed-native").is_empty());
}

#[test]
fn enhanced_only_natives() {
    use crate::manifest::GtaBuilds;
    let both = Context { side: FileSide::Client, gta_builds: Some(GtaBuilds { legacy: true, enhanced: true }), ..Context::default() };
    let legacy = Context { side: FileSide::Client, gta_builds: Some(GtaBuilds { legacy: true, enhanced: false }), ..Context::default() };
    let enhanced = Context { side: FileSide::Client, gta_builds: Some(GtaBuilds { legacy: false, enhanced: true }), ..Context::default() };
    let text = "local v = 1
print(CreateColshapeCircle(v))
if IsGameEnhancedVersion() then print(CreateColshapeCircle(v)) end
local gen9 = GetConvar('gamename', '') == 'gta5enhanced'
print(gen9 and CreateColshapeCircle(v))
local function f()
    if not gen9 then return end
    print(CreateColshapeCircle(v))
end
f()
if v then print(CreateColshapeCircle(v)) end
";
    assert_eq!(only(&run(text, &both), "fivem/enhanced-only-native").len(), 2);
    assert_eq!(only(&run(text, &legacy), "fivem/enhanced-only-native").len(), 5);
    assert!(only(&run(text, &enhanced), "fivem/enhanced-only-native").is_empty());
    // Outside a resource: silent.
    assert!(only(&run(text, &Context::default()), "fivem/enhanced-only-native").is_empty());
    // A server one sharing its name with a GTA V client native that works everywhere.
    let text = "SetVehicleEngineHealth(1, 100.0)\n";
    assert!(only(&run(text, &both), "fivem/enhanced-only-native").is_empty());
    let both_server = Context { side: FileSide::Server, ..both };
    assert_eq!(only(&run(text, &both_server), "fivem/enhanced-only-native"), ["SetVehicleEngineHealth"]);
    // A client native Enhanced also has on the server.
    let server = |legacy: bool, enhanced: bool| Context { side: FileSide::Server, gta_builds: Some(GtaBuilds { legacy, enhanced }), ..Context::default() };
    let text = "print(GetVehicleNumberOfWheels(1))\n";
    assert_eq!(only(&run(text, &server(true, false)), "fivem/wrong-side-native"), ["GetVehicleNumberOfWheels"]);
    assert_eq!(only(&run(text, &server(true, true)), "fivem/enhanced-only-native"), ["GetVehicleNumberOfWheels"]);
    let f = run(text, &server(false, true));
    assert!(only(&f, "fivem/wrong-side-native").is_empty() && only(&f, "fivem/enhanced-only-native").is_empty());
}

#[test]
fn sql_concatenation() {
    let f = codes(
        "MySQL.query('SELECT * FROM users WHERE id = ' .. id)
MySQL.single.await(\"SELECT * FROM t WHERE name = '\" .. name .. \"'\")
MySQL.Async.fetchAll('INSERT INTO t (a, b) VALUES (' .. a .. ', ?)', { b })
exports.oxmysql:execute('SELECT 1 FROM t WHERE x LIKE ' .. pat)
MySQL.query('SELECT * FROM ' .. tableName .. ' WHERE id = ?', { id })
MySQL.query('INSERT INTO t (' .. cols .. ') VALUES (?)', { v })
MySQL.query('SELECT a, ' .. col .. ' FROM t')
MySQL.query('SELECT * FROM t WHERE id IN (' .. placeholders .. ')', ids)
MySQL.query('SELECT * FROM t WHERE id = ' .. tonumber(x) .. ' AND n > ' .. #list)
MySQL.update('UPDATE t SET ' .. col .. ' = ' .. col .. ' + 1 WHERE id = ?', { id })
local MySQL = {}
MySQL.query('SELECT * FROM t WHERE id = ' .. id)
",
    );
    assert_eq!(only(&f, "security/sql-concatenation"), ["id", "name", "a", "pat"]);
}

#[test]
fn sql_parameter_count() {
    let f = codes(
        "MySQL.query('SELECT a FROM t WHERE b = ? AND c = ?', { b })
MySQL.update.await('UPDATE t SET a = ? WHERE id = ?', { a, id, extra })
MySQL.query('UPDATE t SET ?? = ? WHERE id = ?', { col, v, id })
MySQL.query('SELECT * FROM t', { 1 })
MySQL.query('SELECT a FROM t WHERE b = ? AND c = ?', { b, c })
MySQL.query('SELECT a FROM t WHERE b = :b', { b = 1 })
MySQL.query('SELECT a FROM t WHERE b = ? AND c = ?', { table.unpack(v) })
MySQL.prepare('INSERT INTO t (a) VALUES (?)', { { 1 }, { 2 } })
MySQL.prepare.await('SELECT a FROM t WHERE b = ? AND c = ?', { b })
MySQL.rawExecute.await('SELECT a FROM t WHERE b = ?', { b, c })
exports.oxmysql:prepare('SELECT a FROM t WHERE b = ?', { b, c })
exports.oxmysql:execute('SELECT a FROM t WHERE b = ? AND c = ?', { b })
",
    );
    assert_eq!(only(&f, "fivem/sql-parameter-count"), ["{ b }", "{ a, id, extra }", "{ b }", "{ b }"], "{f:?}");
}

#[test]
fn sandbox() {
    let ctx = Context { resource: Some("myres"), ..Context::default() };
    let f = run(
        "os.execute('rm -rf /')\nlocal h = io.popen('curl x')\nlocal ok = io.popen('dir')\nlocal f = io.open('@myres/../x.txt')\nlocal w = io.open('@other/data.json', 'w')\nlocal own = io.open('@myres/data.json', 'w')\nSaveResourceFile('other', 'a.json', '{}', -1)\nfor k in pairs(io.readdir('@myres')) do print(k) end\nos.setlocale('C')\nprint(h, ok, f, w, own)\n",
        &ctx,
    );
    assert_eq!(only(&f, "fivem/sandbox-blocked"), ["os.execute('rm -rf /')", "io.popen('curl x')"]);
    assert_eq!(only(&f, "fivem/sandbox-path"), ["io.open('@myres/../x.txt')"]);
    assert_eq!(only(&f, "fivem/sandbox-write"), ["io.open('@other/data.json', 'w')", "SaveResourceFile('other', 'a.json', '{}', -1)"]);
    assert_eq!(only(&f, "fivem/readdir-pairs"), ["pairs(io.readdir('@myres'))"]);
    assert_eq!(only(&f, "fivem/sandbox-setlocale"), ["os.setlocale('C')"]);
}

#[test]
fn exports_nui_and_framework_rules() {
    let client = Context { side: FileSide::Client, ..Context::default() };
    let text = "exports.res.Get(1)\nexports['res'].Get(exports['res'])\nexports.res.Get()\nexports.res:Get(1)\nSendNUIMessage(json.encode({ a = 1 }))\nSendNUIMessage({ a = 1 })\n";
    let f = run(text, &client);
    assert_eq!(only(&f, "fivem/export-dot-call"), ["exports.res.Get"]);
    assert_eq!(only(&f, "fivem/nui-message-encoded"), ["json.encode({ a = 1 })"]);
    // A module's own `exports` table is not FiveM's; one set from the global is.
    let f = run("local exports = {}\nexports.util.fn(1)\n", &client);
    assert!(only(&f, "fivem/export-dot-call").is_empty(), "{f:?}");
    let f = run("local exports = assert(exports)\nexports.res.Get(1)\n", &client);
    assert_eq!(only(&f, "fivem/export-dot-call"), ["exports.res.Get"]);
    let p = parse(text);
    let n = names(&p, text);
    let (fixed, _) = apply_fixes(text, &lint(&p, text, &n, &client));
    assert!(fixed.starts_with("exports.res:Get(1)\n"), "{fixed}");

    let server = Context { side: FileSide::Server, ..Context::default() };
    let text = "local QBCore = {}\nlocal a = QBCore.Functions.GetPlayer(1)\nprint(a.PlayerData)\nlocal b = exports.qbx_core:GetPlayerByCitizenId('x')\nb.Functions.Save()\nlocal c = QBCore.Functions.GetPlayer(2)\nif not c then return end\nprint(c.PlayerData)\nlocal d = exports.qbx_core:GetPlayer(3)\nif d then print(d.PlayerData) end\n";
    let f = run(text, &server);
    assert_eq!(only(&f, "qb/unchecked-player"), ["a", "b"]);
}

#[test]
fn ox_lib_rules() {
    let text = "local ped = PlayerPedId()\nlocal id = GetPlayerServerId(PlayerId())\nlocal me = PlayerId()\nlocal veh = GetVehiclePedIsIn(PlayerPedId(), false)\nlocal res = GetCurrentResourceName()\nwhile not HasModelLoaded(m) do Wait(0) end\nQBCore.Functions.TriggerCallback('x', function() end)\nprint(ped, id, me, veh, res)\n";
    let f = run(text, &client_ox());
    assert_eq!(only(&f, "ox/cache-ped"), ["PlayerPedId()", "PlayerPedId()"]);
    assert_eq!(only(&f, "ox/cache-serverid"), ["GetPlayerServerId(PlayerId())"]);
    assert_eq!(only(&f, "ox/cache-playerid"), ["PlayerId()"]);
    assert_eq!(only(&f, "ox/cache-vehicle"), ["GetVehiclePedIsIn(PlayerPedId(), false)"]);
    assert_eq!(only(&f, "ox/cache-resource"), ["GetCurrentResourceName()"]);
    assert_eq!(only(&f, "ox/request-asset"), ["while"]);
    // A loop with a timeout still; not one that also polls a cancel key.
    let more = "local t = GetGameTimer()
while not HasModelLoaded(m) do RequestModel(m) if GetGameTimer() - t > 5000 then break end Wait(0) end
while not HasModelLoaded(n) do DisableControlAction(0, 73, true) if IsDisabledControlJustPressed(0, 73) then break end Wait(0) end
";
    assert_eq!(only(&run(more, &client_ox()), "ox/request-asset"), ["while"]);
    assert_eq!(only(&f, "ox/callback"), ["QBCore.Functions.TriggerCallback('x', function() end)"]);
    // Without ox_lib in the manifest: none of them.
    assert!(codes(text).iter().all(|(c, _)| !c.starts_with("ox/")));
    // The fix replaces the call.
    let text = "local ped = PlayerPedId()\nprint(ped)\n";
    let p = parse(text);
    let n = names(&p, text);
    let d = lint(&p, text, &n, &client_ox());
    let fix = d.iter().find(|d| d.code == "ox/cache-ped").and_then(|d| d.fix.clone()).unwrap();
    assert_eq!(fix.edits[0].1, "cache.ped");
}

#[test]
fn ox_lib_replacements() {
    let text = "\
local w = GetSelectedPedWeapon(PlayerPedId())
local other = GetSelectedPedWeapon(target)
BeginTextCommandThefeedPost('STRING')
ESX.ShowNotification('hi')
DisplayHelpTextThisFrame('x', false)
QBCore.Functions.Progressbar('a', 'b', 1000)
for _, v in ipairs(GetGamePool('CVehicle')) do print(#(GetEntityCoords(v) - vec3(0, 0, 0)) < 5) end
CreateThread(function() for _, o in ipairs(GetGamePool('CVehicle')) do if GetVehicleClass(o) == 18 then print(o) end end end)
local players = GetGamePool('CPlayer')
local pedCount = #GetGamePool('CPed')
ESX.Game.GetClosestPlayer()
RegisterKeyMapping('cmd', 'desc', 'keyboard', 'e')
if IsControlJustPressed(0, 38) then print(1) end
CreateThread(function() while true do if IsControlJustPressed(0, 38) then print(2) end Wait(0) end end)
TriggerEvent('chat:addSuggestion', '/cmd', 'help')
TriggerEvent('other:event')
local h = StartShapeTestLosProbe(0, 0, 0, 1, 1, 1, -1, 0, 4)
print(w, other, players, pedCount, h)
";
    let f = run(text, &client_ox());
    assert_eq!(only(&f, "ox/cache-weapon"), ["GetSelectedPedWeapon(PlayerPedId())"]);
    assert_eq!(only(&f, "ox/notify"), ["BeginTextCommandThefeedPost('STRING')", "ESX.ShowNotification('hi')"]);
    assert_eq!(only(&f, "ox/text-ui"), ["DisplayHelpTextThisFrame('x', false)"]);
    assert_eq!(only(&f, "ox/progress"), ["QBCore.Functions.Progressbar('a', 'b', 1000)"]);
    // A pool searched by distance, not one filtered by class.
    assert_eq!(only(&f, "ox/closest"), ["GetGamePool('CVehicle')", "ESX.Game.GetClosestPlayer()"]);
    // A key mapping, and a control polled in a loop; not a single test outside one.
    assert_eq!(only(&f, "ox/keybind"), ["RegisterKeyMapping('cmd', 'desc', 'keyboard', 'e')", "IsControlJustPressed(0, 38)"]);
    // `lib.addCommand` exists on the server only: a client command's suggestion is not reported.
    assert!(only(&f, "ox/add-command").is_empty());
    assert_eq!(only(&f, "ox/raycast"), ["StartShapeTestLosProbe(0, 0, 0, 1, 1, 1, -1, 0, 4)"]);
    // The synchronous probe is read in the same frame: ox_lib has none.
    let sync = "local h = StartExpensiveSynchronousShapeTestLosProbe(0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 17, obj, 4)
print(GetShapeTestResult(h))
";
    assert!(only(&run(sync, &client_ox()), "ox/raycast").is_empty());
    // Client natives in a server file: none of the client suggestions.
    let server = Context { side: FileSide::Server, active: crate::plugin::Active::named(&["ox_lib"]), ..Context::default() };
    let f = run(text, &server);
    for code in ["ox/cache-weapon", "ox/text-ui", "ox/keybind", "ox/raycast"] {
        assert!(only(&f, code).is_empty(), "{code}: {f:?}");
    }
    assert_eq!(only(&f, "ox/add-command"), ["TriggerEvent('chat:addSuggestion', '/cmd', 'help')"]);
    let f = run("TriggerClientEvent('chat:addSuggestion', -1, '/cmd', 'help')", &server);
    assert_eq!(only(&f, "ox/add-command"), ["TriggerClientEvent('chat:addSuggestion', -1, '/cmd', 'help')"]);
    // A command registered with `lib.addCommand` and turned back on sends its suggestion again: not reported.
    let f = run("lib.addCommand('cmd', { help = 'help' }, function() end)\nTriggerClientEvent('chat:addSuggestion', -1, '/cmd', 'help')", &server);
    assert!(only(&f, "ox/add-command").is_empty());
    // Without ox_lib: nothing.
    assert!(codes(text).iter().all(|(c, _)| !c.starts_with("ox/")));
}

/// ai-lib's `aiLib.cache`, on the client only; with ox_lib loaded too, the
/// ai-lib suggestion replaces ox_lib's.
#[test]
fn ai_lib_cache() {
    let text = "local ped = PlayerPedId()
local id = PlayerId()
local sid = GetPlayerServerId(PlayerId())
local sid2 = GetPlayerServerId(aiLib.cache.playerId)
local veh = GetVehiclePedIsIn(aiLib.cache.ped, false)
local w = GetSelectedPedWeapon(ped)
local w2 = GetSelectedPedWeapon(PlayerPedId())
print(ped, id, sid, sid2, veh, w, w2)
";
    let client = Context { side: FileSide::Client, active: crate::plugin::Active::named(&["ox_lib", "ai-lib"]), ..Context::default() };
    let f = run(text, &client);
    assert_eq!(only(&f, "ai/cache-ped"), ["PlayerPedId()", "PlayerPedId()"]);
    assert_eq!(only(&f, "ai/cache-playerid"), ["PlayerId()"]);
    assert_eq!(only(&f, "ai/cache-serverid"), ["GetPlayerServerId(PlayerId())", "GetPlayerServerId(aiLib.cache.playerId)"]);
    assert_eq!(only(&f, "ai/cache-vehicle"), ["GetVehiclePedIsIn(aiLib.cache.ped, false)"]);
    assert_eq!(only(&f, "ai/cache-weapon"), ["GetSelectedPedWeapon(PlayerPedId())"]);
    assert!(f.iter().all(|(c, _)| !c.starts_with("ox/cache-")), "{f:?}");
    let p = parse("local ped = PlayerPedId()
print(ped)
");
    let n = names(&p, "local ped = PlayerPedId()
print(ped)
");
    let fixed = lint(&p, "local ped = PlayerPedId()
print(ped)
", &n, &client);
    assert_eq!(apply_fixes("local ped = PlayerPedId()
print(ped)
", &fixed).0, "local ped = aiLib.cache.ped
print(ped)
");
    let server = Context { side: FileSide::Server, active: crate::plugin::Active::named(&["ai-lib"]), ..Context::default() };
    assert!(run(text, &server).iter().all(|(c, _)| !c.starts_with("ai/")));
    assert!(codes(text).iter().all(|(c, _)| !c.starts_with("ai/")));
}

#[test]
fn perf_and_style() {
    let f = codes("local s = ''\nfor i = 1, 3 do s = s .. i end\ntable.insert(list, 1)\nlocal t = { [1] = 'a', [2] = 'b' }\nlocal u = data[\"name\"]\nlocal fn = load(code)\nprint(s, t, u, fn)\n");
    assert!(has(&f, "perf/concat-in-loop", "s = s .. i"));
    assert!(has(&f, "perf/table-insert-append", "table.insert(list, 1)"));
    assert!(has(&f, "perf/sequential-index-keys", "{ [1] = 'a', [2] = 'b' }"));
    assert!(has(&f, "style/string-key-access", "[\"name\"]"));
    assert!(only(&codes("local e = exports[\"qb_core\"]\nprint(e)\n"), "style/string-key-access").is_empty());
    assert!(has(&f, "perf/runtime-load", "load(code)"));
    let f = codes("local a = load(code, ('@%s/x.lua'):format(r), 't', {})
local b = load(code, '@@res/y.lua')
local c = load(LoadResourceFile('res', 'z.lua'))
local d = load(code, 'name')
print(a, b, c, d)
");
    assert_eq!(only(&f, "perf/runtime-load"), ["load(code, 'name')"]);
    let f = codes("local function f(a)\n  if a > 1 then return true else return false end\nend\nprint(f)\n");
    assert_eq!(only(&f, "style/redundant-boolean-return").len(), 1);
    let f = codes("local my_value = 1\nlocal MAX <const> = 3\nlocal limit <const> = 5\nlocal GetEntityCoords <const> = GetEntityCoords\nlocal HTTP_OK = 200\nprint(my_value, MAX, limit, GetEntityCoords, HTTP_OK)\n");
    assert_eq!(only(&f, "naming/local"), ["my_value"]);
    assert_eq!(only(&f, "naming/const"), ["limit"]);
    // The rename is camelCase: a capitalized first part goes lower-case, an all-caps one stays.
    for (from, to) in [("my_value", "myValue"), ("Bad_Name", "badName"), ("ESX_data", "ESXData"), ("_private_x", "_privateX")] {
        let text = format!("local {from} = 1\nprint({from})\n");
        let p = parse(&text);
        let n = names(&p, &text);
        let d = lint(&p, &text, &n, &Context::default());
        let fix = d.iter().find(|d| d.code == "naming/local").and_then(|d| d.fix.clone()).unwrap();
        assert_eq!(fix.edits[0].1, to, "{from}");
    }
}

#[test]
fn flow_rules_beyond_luals() {
    // A `return` inside a loop does not make the rest unreachable: the loop may not run.
    let f = codes("local function f(t)\n    for _, v in pairs(t) do\n        return v\n    end\n    return nil\nend\nf({})\n");
    assert!(only(&f, "unreachable-code").is_empty(), "{f:?}");
    // `error()` in every branch does.
    let f = codes("local function f(x)\n    if x then error('a') else error('b') end\n    print(1)\nend\nf(1)\n");
    assert_eq!(only(&f, "unreachable-code"), ["print(1)"]);
    // A `goto` out of an inner loop leaves `while true` too.
    let f = codes("while true do\n    for i = 1, 2 do goto out end\nend\n::out::\nprint(1)\n");
    assert!(only(&f, "unreachable-code").is_empty(), "{f:?}");
    // A label after a returning `if` is reached by `goto`; only what comes before it is dead.
    let f = codes("local function f(x)
    if x then goto done end
    if x then return 1 else return 2 end
    print(0)
    ::done::
    print(1)
end
f(1)
");
    assert_eq!(only(&f, "unreachable-code"), ["print(0)"]);
    // A fallback message is not ambiguous; a fallback number is.
    let f = codes("local t, k = {}, 1\nprint(t[k] or 'Missing: ' .. k, t[k] or 0 + 1)\n");
    assert_eq!(only(&f, "ambiguity-1"), ["t[k] or 0 + 1"]);
    // Called from an anonymous callback: used.
    let f = codes("local function g() end\nCreateThread(function() g() end)\n");
    assert!(only(&f, "unused-function").is_empty(), "{f:?}");
}

#[test]
fn doc_rules_beyond_luals() {
    // Codes of other linters are left alone; a typo of a known one is not.
    let f = codes("---@diagnostic disable-next-line: unused-argument, qbox/prefer-cache, undefined-globl -- why\nprint(1)\n");
    assert_eq!(only(&f, "unknown-diag-code"), ["undefined-globl"], "{f:?}");
    // Docs on a table field's function, and across a plain comment line.
    let f = codes("Config = {\n    ---@param a integer\n    f = function(a) end,\n    ---@param b integer\n    -- note\n    g = function(b) end,\n}\n");
    assert!(only(&f, "undefined-doc-param").is_empty(), "{f:?}");
    // Docs that slid above the wrong function.
    let f = codes("---@param id string\n---@param note string\nlocal function clean(note) return note end\nclean('x')\n");
    assert_eq!(only(&f, "undefined-doc-param"), ["id"]);
    // `---` lines inside a long string are text (they once built a reversed range).
    let f = codes("local s = [[\n---@param x integer\n---@field y integer\n]]\nprint(s)\n");
    assert!(f.iter().all(|(c, _)| !c.contains("doc")), "{f:?}");
    // `self` of a method, `...`; another name on a vararg function names
    // nothing (LuaLS).
    let f = codes("T = {}\n---@param self table\n---@param x integer\nfunction T:m(x) end\n---@param ... string\nlocal function v(...) end\nv()\n---@param any string\nlocal function w(...) end\nw()\n");
    assert_eq!(only(&f, "undefined-doc-param"), ["any"], "{f:?}");
}

#[test]
fn return_rules_beyond_luals() {
    // An empty body is a declaration (ox_lib's `cache` stub), outside meta files too.
    let f = codes("---@return integer\nfunction cache() end\n");
    assert!(only(&f, "missing-return").is_empty(), "{f:?}");
    // A loop body that returns does not cover the end.
    let f = codes("---@return integer\nlocal function f(t)\n    for _ = 1, #t do\n        if t then return 1 end\n    end\nend\nf({})\n");
    assert_eq!(only(&f, "missing-return").len(), 1, "{f:?}");
    // A call last may give the rest.
    let f = codes("local function g() return 1, 2 end\n---@return integer, integer\nlocal function f() return g() end\nf()\n");
    assert!(only(&f, "missing-return-value").is_empty(), "{f:?}");
    // `---@return ...` takes any number.
    let f = codes("---@return ...\nlocal function f() return 1, 2, 3 end\nf()\n");
    assert!(only(&f, "redundant-return-value").is_empty(), "{f:?}");
}

#[test]
fn type_rules_beyond_luals() {
    // nil is not checked; a hash string is an integer; a truthy test drops `false`.
    let text = "---@param x number
local function f(x) end
f(nil)
f(`WEAPON_PISTOL`)
local v = GetVehicle() or false
if v then f(v) end
f('s')
";
    let f = codes(text);
    let hits = only(&f, "param-type-mismatch");
    assert_eq!(hits.len(), 1, "{f:?}");
    // A local typed by its first value is reused freely; a `---@type` one is not.
    let f = codes("local found = false
found = 1
---@type integer
local n = 1
n = 'a'
print(found, n)
");
    assert_eq!(only(&f, "cast-local-type"), ["n"], "{f:?}");
    // need-check-nil: checks before the use, `x?.f`, upvalues.
    let src = "---@param a? table
---@param b? table
---@param c? table
local function f(a, b, c)
    if type(a) ~= 'table' then return end
    print(a.x, b?.x, c.x)
    while type(b) == 'table' do b = b.next end
end
---@type table?
local u
local function g() return u.x end
f(); g()
";
    let f = codes(src);
    assert_eq!(only(&f, "need-check-nil"), ["c"], "{f:?}");
    // An `elseif` after `not x`, and `type(x) == 'a' or type(x) == 'b'`.
    let src = "---@param a? table\n---@param b? vector3\nlocal function f(a, b)\n    if not a then return 1 elseif a.on then return 2 end\n    return (type(b) == 'vector3' or type(b) == 'vector4') and b.xyz\nend\nf()\n";
    let f = codes(src);
    assert_eq!(only(&f, "need-check-nil"), Vec::<&str>::new(), "{f:?}");
    // After a loop that ends only once it is set (`while not x`, `repeat ...
    // until x`), not with a `break` that may leave it nil.
    let src = "---@param a? table\n---@param b? table\n---@param c? table\nlocal function f(a, b, c)\n    while not a do a = {} end\n    repeat b = {} until b\n    while not c do\n        if a.stop then break end\n        c = {}\n    end\n    print(a.x, b.x, c.x)\nend\nf()\n";
    let f = codes(src);
    assert_eq!(only(&f, "need-check-nil"), ["c"], "{f:?}");
    // A test kept in a local (`local ok = a ~= nil`): not when the local is
    // written again, the tested one is written in between, or it is read in
    // a closure.
    let src = "---@param a? table\n---@param b? table\n---@param c? table\n---@param e? table\nlocal function f(a, b, c, e)\n    local ok = a ~= nil\n    if not ok then return end\n    local has = b and b.on\n    if has then print(b.x) end\n    local okc = c ~= nil\n    okc = true\n    if okc then print(c.x) end\n    local oke = e ~= nil\n    e = nil\n    if oke then print(e.x) end\n    print(a.x)\nend\nf()\n";
    let f = codes(src);
    assert_eq!(only(&f, "need-check-nil"), ["c", "e"], "{f:?}");
    // Nor when the tested one is written later in a loop the test is outside
    // of: the next turn reads it.
    let src = "---@param a? table\n---@param b? table\nlocal function f(a, b)\n    local ok = a ~= nil\n    local okb = b ~= nil\n    for _ = 1, 2 do\n        if ok then print(a.x) end\n        a = nil\n        if okb then print(b.x) end\n    end\nend\nf()\n";
    let f = codes(src);
    assert_eq!(only(&f, "need-check-nil"), ["a"], "{f:?}");
    // `x.f = v` as LuaLS: not checked (`t[x] = v` and `x.a.b = v` are);
    // `cfx.strict` checks it.
    let src = "---@param a? table\n---@param b? table\n---@param c? table\nlocal function f(a, b, c)\n    a.x = 1\n    local t = {}\n    t[b] = 1\n    c.y.z = 1\nend\nf()\n";
    let f = codes(src);
    assert_eq!(only(&f, "need-check-nil"), ["b", "c"], "{f:?}");
    let strict = LintConfig { strict: true, ..Default::default() };
    let f = checked_as("a.lua", src, &strict, FileSide::Shared);
    assert_eq!(codes_of(&f, "need-check-nil"), ["a", "b", "c"], "{f:?}");
    // `.tlua`: its strict profile checks it, `---@tlua nostrict` does not.
    let tsrc = "local function f(a: table?)\n    a.x = 1\nend\nf()\n";
    assert_eq!(codes_of(&checked_as("a.tlua", tsrc, &LintConfig::default(), FileSide::Shared), "need-check-nil"), ["a"]);
    let off = format!("---@tlua nostrict\n{tsrc}");
    assert!(codes_of(&checked_as("a.tlua", &off, &LintConfig::default(), FileSide::Shared), "need-check-nil").is_empty());
}

#[test]
fn library_function_kept_in_a_local_calls_like_it() {
    // `local M = GetEntityMatrix`: the local holds the native's signature, so a
    // call through it returns what the native does (LuaLS), and a branch that
    // writes one of its values does not leave a nil behind.
    let src = "local GetEntityMatrix = GetEntityMatrix\nlocal f, right = GetEntityMatrix(1)\nif f then right = vector3(1.0, 0.0, 0.0) end\nlocal r = norm(right) * 2.0\nprint(r)\n";
    let strict = LintConfig { strict: true, ..Default::default() };
    let f = checked_as("a.lua", src, &strict, FileSide::Client);
    assert!(codes_of(&f, "need-check-nil").is_empty(), "{f:?}");
    let src = "local M = GetEntityMatrix\nlocal f, right = M(1)\n";
    let p = parse(src);
    let n = names(&p, src);
    let at = |s: &str| crate::types::type_at(&p, &n, src, crate::TextSize::from(src.find(s).unwrap() as u32));
    assert_eq!(at("right =").as_deref(), Some("vector3"));
}

#[test]
fn off_by_default_rules_turn_on() {
    let text = "---@async\nlocal function wait() end\nlocal function f()\n    wait()\nend\nlocal u\nfor i = 1, 2 do print(i) end\nf()\nprint(u)\n";
    let f = codes(text);
    assert!(only(&f, "await-in-sync").is_empty() && only(&f, "no-unknown").is_empty(), "{f:?}");
    let mut config = LintConfig::default();
    config.severity.insert("await-in-sync".into(), Some(Severity::Warning));
    config.severity.insert("no-unknown".into(), Some(Severity::Information));
    let ctx = Context { config: &config, ..Context::default() };
    let f = run(text, &ctx);
    assert_eq!(only(&f, "await-in-sync"), ["wait"], "{f:?}");
    assert_eq!(only(&f, "no-unknown"), ["u"], "{f:?}");
}

#[test]
fn unchecked_net_args() {
    let server = Context { side: FileSide::Server, ..Context::default() };
    // `item` and `amount` reach AddItem unread; `count` is checked first; a
    // local event (`playerDropped`) and the client side are trusted.
    let text = "RegisterNetEvent('a:give')\nAddEventHandler('a:give', function(item, amount)\n  local p = QBCore.Functions.GetPlayer(source)\n  p.Functions.AddItem(item, amount)\nend)\nRegisterNetEvent('a:pay', function(count)\n  if type(count) ~= 'number' or count < 1 then return end\n  xPlayer.addMoney(count)\nend)\nAddEventHandler('playerDropped', function(reason)\n  xPlayer.addMoney(reason)\nend)\nRegisterNetEvent('a:duty', function(onDuty)\n  xPlayer.setJob(xPlayer.job.name, xPlayer.job.grade, onDuty)\nend)\n";
    let f = run(text, &server);
    assert_eq!(only(&f, "fivem/unchecked-net-arg"), ["item", "amount"], "{f:?}");
    assert!(only(&codes(text), "fivem/unchecked-net-arg").is_empty());
    // ai-lib's handlers: the first parameter is the sender's id, the rest come
    // from the client (the options gate the rate and an ace, not the values).
    let text = "aiLib.onClientEvent('a:pay', function(src, amount)
  exports['ai-core']:AddMoney(src, 'cash', amount)
end, { rate = { count = 1, windowMs = 1000 } })
aiLib.onClientCallback('a:buy', function(src, item)
  return exports.inv:AddItem(src, item, 1)
end)
aiLib.onClientEvent('a:ok', function(src, n)
  if type(n) ~= 'number' then return end
  exports['ai-core']:AddMoney(src, 'cash', n)
end)
";
    assert_eq!(only(&run(text, &server), "fivem/unchecked-net-arg"), ["amount", "item"]);
}

#[test]
fn closures_and_globals_in_loops() {
    // The comparator uses nothing of the loop; the second captures `k`, the
    // third goes to an event, the fourth loop waits.
    let text = "local lists = {}\nfor _, l in pairs(lists) do\n  table.sort(l, function(a, b) return a < b end)\nend\nfor k in pairs(lists) do\n  table.sort(lists[k], function(a, b) return a[k] < b[k] end)\n  AddEventHandler('x', function() print(1) end)\nend\nwhile true do\n  pcall(function() print(1) end)\n  Wait(0)\nend\n";
    let f = codes(text);
    assert_eq!(only(&f, "perf/closure-in-loop"), ["function"], "{f:?}");
    assert!(only(&f, "perf/global-in-loop").is_empty(), "{f:?}");
    let mut config = LintConfig::default();
    config.severity.insert("perf/global-in-loop".into(), Some(Severity::Hint));
    let ctx = Context { config: &config, ..Context::default() };
    // Once per name and loop; not in a loop that waits.
    let f = run("for i = 1, 9 do\n  print(math.floor(i), math.floor(i / 2), math.max(i, 1))\nend\nfor i = 1, 9 do\n  print(math.floor(i))\n  Wait(0)\nend\n", &ctx);
    assert_eq!(only(&f, "perf/global-in-loop"), ["math.floor", "math.max"], "{f:?}");
}

#[test]
fn name_style_check() {
    let text = "local Mod = {}\nlocal a, B = 1, 2\nlocal C <const> = 3\nlocal Json = require 'json'\nGlobalX = 1\nMod.FieldY = 2\nfunction Mod.DoIt(Param, ...)\n    local Inner = Param\n    for K, v in pairs(Inner) do end\n    for I = 1, 2 do end\n    return function(Arg) end\nend\nlocal function __index() end\nlocal function LocalF() end\nreturn Mod\n";
    assert!(only(&codes(text), "name-style-check").is_empty(), "off by default");
    let mut config = LintConfig::default();
    config.severity.insert("name-style-check".into(), Some(Severity::Warning));
    let ctx = Context { config: &config, ..Context::default() };
    let found = run(text, &ctx);
    // `Mod` is the module (snake_case), only the first name of a top-level
    // `local a, B` is checked, `Json` passes as a required module and the `for`
    // index is never checked, as in EmmyLuaCodeStyle.
    assert_eq!(only(&found, "name-style-check"), ["Mod", "GlobalX", "FieldY", "DoIt", "Param", "Inner", "K", "Arg", "LocalF"]);
    let p = parse(text);
    let n = names(&p, text);
    let first = lint(&p, text, &n, &ctx).into_iter().find(|d| d.code == "name-style-check").unwrap();
    assert_eq!(first.message, "Name 'Mod' does not match rule 'ModuleName', which require 'snake-case'");
    config.name_style = name_style::NameStyleConfig::parse(&serde_json::json!({ "module_name_style": "pascal_case", "global_variable_name_style": ["pascal_case"] }));
    let ctx = Context { config: &config, ..Context::default() };
    let found = only(&run(text, &ctx), "name-style-check");
    assert!(!found.contains(&"Mod".to_string()) && !found.contains(&"GlobalX".to_string()));
}

#[test]
fn spell_check() {
    let text = "local plyerName = 'helo wrld here'\nlocal ok_name = \"x\tvalue\"\nprint(plyerName, ok_name)\n";
    assert!(only(&codes(text), "spell-check").is_empty(), "off by default");
    let mut config = LintConfig::default();
    config.severity.insert("spell-check".into(), Some(Severity::Information));
    let ctx = Context { config: &config, ..Context::default() };
    assert_eq!(only(&run(text, &ctx), "spell-check"), ["plyer", "helo", "wrld", "plyer"]);
    config.spell_dict = vec!["plyer".into()];
    let ctx = Context { config: &config, ..Context::default() };
    assert_eq!(only(&run(text, &ctx), "spell-check"), ["helo", "wrld"]);
    assert_eq!(spell_suggest("Plyer").first().map(String::as_str), Some("Player"));
}

#[test]
fn unnecessary_assert() {
    // LuaLS's disabled positive case and its negatives (test/diagnostics/unnecessary-assert.lua).
    let text = "assert(true)\nassert({})\nassert('x')\nlocal a\nassert(a)\n---@type boolean\nlocal b\nassert(b)\n---@type number?\nlocal f\nassert(f)\nassert(false)\nassert(nil and 5)\n---@type string\nlocal s = g()\nassert(s, 'msg')\nlocal lower = assert(string.lower)\nassert(function() end)\n---@type string[]\nlocal arr = {}\nassert(arr[1])\nassert(tostring)\nlocal t = { f = print }\nassert(t.f)\n";
    assert!(only(&codes(text), "unnecessary-assert").is_empty(), "off by default");
    let mut config = LintConfig::default();
    config.severity.insert("unnecessary-assert".into(), Some(Severity::Warning));
    let ctx = Context { config: &config, ..Context::default() };
    let p = parse(text);
    let n = names(&p, text);
    let lines: Vec<usize> =
        lint(&p, text, &n, &ctx).into_iter().filter(|d| d.code == "unnecessary-assert").map(|d| text[..usize::from(d.range.start())].matches('\n').count() + 1).collect();
    // Narrower than LuaLS: a typed local (16), an index (21) and a field of a
    // local table (24) are left alone.
    assert_eq!(lines, [1, 2, 3, 17, 18, 22]);

    // Library functions only where they surely exist: not other Lua versions'
    // (nil in CfxLua), not a native of the other side, not one the file replaces.
    let text = "assert(unpack)\nassert(loadstring)\nassert(setfenv)\nassert(GetNumPlayerIdentifiers)\nassert(PlayerPedId)\nassert(GetHashKey)\nassert(table.unpack)\n";
    let side_lines = |side: FileSide, text: &str| -> Vec<usize> {
        let ctx = Context { config: &config, side, ..Context::default() };
        let p = parse(text);
        let n = names(&p, text);
        lint(&p, text, &n, &ctx)
            .into_iter()
            .filter(|d| d.code == "unnecessary-assert")
            .map(|d| text[..usize::from(d.range.start())].matches('\n').count() + 1)
            .collect()
    };
    assert_eq!(side_lines(FileSide::Client, text), [5, 6, 7]);
    assert_eq!(side_lines(FileSide::Server, text), [4, 6, 7]);
    assert_eq!(side_lines(FileSide::Shared, text), [6, 7]);
    assert_eq!(side_lines(FileSide::Client, "GetHashKey = nil\nassert(GetHashKey)\n"), Vec::<usize>::new());
}

#[test]
fn codestyle_check_first_per_start() {
    let mut config = LintConfig::default();
    config.severity.insert("codestyle-check".into(), Some(Severity::Warning));
    let mut style = cfx_lua_fmt::Style::default();
    style.apply(&[("call_arg_parentheses".to_string(), "always".to_string()), ("quote_style".to_string(), "double".to_string())].into_iter().collect());
    let text = "local m = require 'x'\n";
    let p = parse(text);
    let got: Vec<String> = codestyle(&p, text, &style, &config).into_iter().map(|l| l.message).collect();
    // LuaLS keeps the first result of a code at one place: "expected (" hides
    // the quote and ")" findings on the same string; the space before it stays.
    assert_eq!(got, ["expected (", "unnecessary whitespace "]);
}

#[test]
fn missing_fields_child_overrides_parent() {
    // The child's own optional `image` hides the parent's required one.
    let f = codes("---@class Base
---@field id string
---@field image string
---@class Item: Base
---@field image? string
---@type Item
local a = { id = 'x' }
---@type Base
local b = { id = 'y' }
print(a, b)
");
    assert_eq!(only(&f, "missing-fields"), ["{ id = 'y' }"], "{f:?}");
}

#[test]
fn or_drops_false_of_an_optional_union() {
    // `x or nil` with `x: (string|false)?` is `string?` (LuaLS): no mismatch.
    let f = codes("---@param s? string
local function open(s) print(s) end
---@param list? string|false
local function shop(list)
    open(list or nil)
end
shop()
");
    assert!(only(&f, "param-type-mismatch").is_empty(), "{f:?}");
}

#[test]
fn missing_fields_under_a_cast() {
    // A cast is an assertion, as TypeScript's `{} as T`: the table is filled
    // later, so its fields are not checked (LuaLS checks them like `---@type T`).
    let f = codes("---@class State
---@field n integer
local s = {} --[[@as State]]
local t = { n = 1 } --[[@as State]]
local u = f({}) --[[@as State]]
local v = {} --@as State
---@type State
local w = {}
print(s, t, u, v, w)
");
    // Only `w`, typed by `---@type`.
    assert_eq!(only(&f, "missing-fields"), ["{}"], "{f:?}");
}

#[test]
fn or_false_then_or_default() {
    // `c and v or false` is `v|false`; `s or d()` then drops the `false` (LuaLS gives no warning).
    let f = codes("---@class St
---@field a integer
---@return St
local function def() return { a = 1 } end
---@param s St
local function use(s) print(s) end
local function h(v)
    local s = type(v) == 'table' and v or false
    use(s or def())
end
h({})
");
    assert!(only(&f, "param-type-mismatch").is_empty(), "{f:?}");
}

#[test]
fn concat_in_loop_skips_locals_of_the_loop() {
    let f = codes("local out = {}\nfor i = 1, 3 do\n    local line = tostring(i)\n    if i > 1 then\n        line = line .. ' (b)'\n    end\n    out[#out + 1] = line\n    for j = 1, 2 do line = line .. j end\nend\nprint(out)\n");
    // The inner loop still grows `line` on every one of its iterations.
    assert_eq!(only(&f, "perf/concat-in-loop").len(), 1, "{f:?}");
    assert!(has(&f, "perf/concat-in-loop", "line = line .. j"));
}

#[test]
fn type_tests_narrow_when_false() {
    let f = codes("---@param s string
local function S(s) return s end
---@param x string|number
local function f1(x)
    if type(x) ~= 'string' then return nil end
    return S(x)
end
---@param x string|number
local function f2(x)
    if type(x) ~= 'string' or x == '' then return nil end
    return S(x)
end
---@param x string|string[]
local function f3(x)
    if type(x) == 'table' then return nil else return S(x) end
end
---@param x string|number
local function f4(x)
    if type(x) == 'number' then return nil end
    return S(x)
end
---@param x string|number
local function f5(x)
    if type(x) ~= 'number' then return S(x) end
end
---@param x string|number
local function f6(x)
    if type(x) == 'string' then return nil end
    return S(x)
end
print(f1, f2, f3, f4, f5, f6)
");
    // Only `f6`: there `x` is a number.
    assert_eq!(only(&f, "param-type-mismatch").len(), 1, "{f:?}");
}

#[test]
fn type_test_with_a_write_in_the_branch_narrows_after_it() {
    let f = codes("---@param n integer
local function I(n) return n end
---@param s string
---@return integer
local function H(s) return #s end
---@param m integer|string
local function f1(m)
    if type(m) == 'string' then m = H(m) end
    return I(m)
end
---@param m integer|string
local function f2(m)
    if type(m) == 'string' then
        if m == '' then m = H(m) end
    end
    return I(m)
end
---@param m integer|string
local function f3(m)
    if type(m) ~= 'number' then m = H(m) end
    return I(m)
end
print(f1, f2, f3)
");
    // Only `f2`: its write is not on every path of the branch.
    assert_eq!(only(&f, "param-type-mismatch").len(), 1, "{f:?}");
}

#[test]
fn nil_from_a_documented_call() {
    // `---@return T?` (the library's `io.open` too): the local may be nil; a
    // check, a refill in the branch that saw nil, or `x == K` clears it.
    let src = "---@class R
---@field n integer
---@return R|nil
local function find() end
---@return R
local function make() end
local K = { A = 'a' }
---@return string|nil
local function key() end
local function undocumented() if K.A then return nil end return {} end
local function f()
    local a = find()
    local b = find()
    if not b then return end
    local c = find()
    if c then print(1) else c = make() end
    local d = find()
    if not d then
        d = find()
        if not d then return end
    end
    local e = io.open('x')
    local g = key()
    if g == K.A or g == 'b' then print(#g) end
    local u = undocumented()
    local h, err = find()
    if err then return end
    print(a.n, b.n, c.n, d.n, e:read(), u.x, h.n)
end
f()
";
    let f = codes(src);
    assert_eq!(only(&f, "need-check-nil"), ["a", "e"], "{f:?}");
    // With `cfx.strict`, the inferred returns of the file's functions too.
    let config = crate::lint::LintConfig { weak_nil_check: Some(false), ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert_eq!(only(&f, "need-check-nil"), ["a", "e", "u", "h"], "{f:?}");
}

#[test]
fn generate_class_from_a_constructor() {
    let src = "local shopItem = { name = 'water', price = 10, weight = 0.5, tags = { 'a' }, onBuy = function() end, extra = GetThing() }
---@class Done
local done = { a = 1 }
local mixed = { 1, a = 2 }
local function f()
    Settings = { debug = false }
end
local a, b = { x = 1 }, {}
local locale = { lang = 'en' }
local cfg <const> = { on = true }
";
    let p = parse(src);
    let n = names(&p, src);
    let at = |s: &str| TextSize::from(src.find(s).unwrap() as u32);
    let fix = super::generate_class(&p, &n, src, at("shopItem"), &cx()).expect("a class for shopItem");
    assert_eq!(fix.title, "Generate class ShopItem");
    assert_eq!(fix.edits[0].1, "---@class ShopItem\n---@field name string\n---@field price integer\n---@field weight number\n---@field tags table\n---@field onBuy function\n---@field extra any\n");
    // Not on the value, a documented table, positional fields, several names.
    assert!(super::generate_class(&p, &n, src, at("price"), &cx()).is_none());
    assert!(super::generate_class(&p, &n, src, at("done ="), &cx()).is_none());
    assert!(super::generate_class(&p, &n, src, at("mixed"), &cx()).is_none());
    assert!(super::generate_class(&p, &n, src, at("a, b"), &cx()).is_none());
    // A global, indented.
    assert_eq!(super::generate_class(&p, &n, src, at("locale"), &cx()).expect("locale").title, "Generate class Locale");
    assert_eq!(super::generate_class(&p, &n, src, at("cfg"), &cx()).expect("cfg").title, "Generate class Cfg");
    let fix = super::generate_class(&p, &n, src, at("Settings"), &cx()).expect("a class for Settings");
    assert_eq!(fix.edits[0].1, "    ---@class Settings\n    ---@field debug boolean\n");
}

/// `.tlua`: a method or field the interface lacks is added to it; a cast or
/// typed constructor gets the members it lacks.
#[test]
fn tlua_interface_quick_fixes() {
    let src = "interface Shop {
    id: integer,
}
interface Item { name: string, price: number, tag?: string }
interface Base { kind: 'a' | 'b' }
interface Car extends Base { wheels: integer }
local shop: Shop = { id = 1 }
function shop:buy(n: integer, note?: string): boolean return n > 0 end
shop.count = 3
local a = {} as Item
local b = { name = 'x' } as Item
local c: Item = {
    name = 'x'
}
local d = {} as Car
print(shop, a, b, c, d)
";
    let p = crate::parse_dialect(src, true);
    assert!(p.errors().is_empty(), "{:?}", p.errors());
    let n = names(&p, src);
    let apply = |fix: crate::lint::Fix| {
        let mut out = src.to_string();
        let mut edits = fix.edits.clone();
        edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start()));
        for (r, t) in edits {
            out.replace_range(usize::from(r.start())..usize::from(r.end()), &t);
        }
        assert!(crate::parse_dialect(&out, true).errors().is_empty(), "{out}");
        out
    };
    let at = |s: &str| TextSize::from(src.find(s).unwrap() as u32);
    let lint = |code: &'static str, range: TextRange, message: &str| crate::lint::Lint { range, code, message: message.into(), severity: Severity::Error, tag: None, fix: None };
    // The method, typed from its header; the field, from its value.
    let buy = TextRange::at(at("buy("), TextSize::from(3));
    let fixes = super::suggestions(&p, &n, src, &lint("inject-field", buy, "`Shop` has no field `buy`: declare it in `Shop`."), &cx());
    assert_eq!(fixes[0].title, "Add `buy` to interface `Shop`");
    assert!(apply(fixes[0].clone()).starts_with("interface Shop {\n    id: integer,\n    buy: fun(self: Shop, n: integer, note?: string): boolean,\n}\n"));
    let count = TextRange::at(at("count"), TextSize::from(5));
    let fixes = super::suggestions(&p, &n, src, &lint("inject-field", count, "`Shop` has no field `count`: declare it in `Shop`."), &cx());
    assert!(apply(fixes[0].clone()).contains("    count: integer,\n}"), "{fixes:?}");
    // Casts and a typed local: the required members it lacks, in order.
    let fix = super::add_missing_members(&p, src, at("{} as Item")).expect("a");
    assert_eq!(fix.title, "Add the missing members of `Item`");
    assert!(apply(fix).contains("local a = { name = '', price = 0 } as Item"));
    assert!(apply(super::add_missing_members(&p, src, at("{ name = 'x' } as")).expect("b")).contains("local b = { name = 'x', price = 0 } as Item"));
    let missing = TextRange::at(at("{\n    name = 'x'"), TextSize::from(1));
    let fixes = super::suggestions(&p, &n, src, &lint("missing-fields", missing, "Missing required fields in type `Item`: `price`"), &cx());
    assert!(apply(fixes[0].clone()).contains("local c: Item = {\n    name = 'x',\n    price = 0,\n}"), "{fixes:?}");
    // A parent's members too; a literal type's value.
    assert!(apply(super::add_missing_members(&p, src, at("{} as Car")).expect("d")).contains("local d = { wheels = 0, kind = 'a' } as Car"));
    // Nothing to add, or not on a cast.
    assert!(super::add_missing_members(&p, src, at("{ id = 1 }")).is_none());
    assert!(super::add_missing_members(&p, src, at("print")).is_none());
}

/// `.tlua`: the types go inline; an `interface` in place of a `---@class`.
#[test]
fn tlua_generates_inline_types() {
    let src = "local shopItem = { name = 'water', price = 10 }
local typed: Shop = { a = 1 }
local function add(a, b) return a + b end
print(add(1, 2))
local function half(a: number, b) return a end
print(half(1, 'x'))
local function done(a: number): number return a end
function f()
    Settings = { debug = false }
end
";
    let p = crate::parse_dialect(src, true);
    assert!(p.errors().is_empty(), "{:?}", p.errors());
    let n = names(&p, src);
    let at = |s: &str| TextSize::from(src.find(s).unwrap() as u32);
    let apply = |fix: crate::lint::Fix| {
        let mut out = src.to_string();
        let mut edits = fix.edits.clone();
        edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start()));
        for (r, t) in edits {
            out.replace_range(usize::from(r.start())..usize::from(r.end()), &t);
        }
        out
    };
    let fix = super::generate_class(&p, &n, src, at("shopItem"), &cx()).expect("an interface for shopItem");
    assert_eq!(fix.title, "Generate interface ShopItem");
    assert!(apply(fix).starts_with("interface ShopItem {\n    name: string\n    price: integer\n}\nlocal shopItem: ShopItem = {"));
    assert!(super::generate_class(&p, &n, src, at("typed"), &cx()).is_none());
    let fix = super::generate_class(&p, &n, src, at("Settings"), &cx()).expect("Settings");
    assert!(apply(fix).contains("    interface Settings {\n        debug: boolean\n    }\n    Settings = { debug = false } as Settings\n"));
    let fix = super::generate_doc(&p, &n, src, at("add(a"), &cx()).expect("types for add");
    assert_eq!(fix.title, "Add types");
    assert!(apply(fix).contains("local function add(a: integer, b: integer): integer return"));
    let fix = super::generate_doc(&p, &n, src, at("half(a"), &cx()).expect("types for half");
    assert!(apply(fix).contains("local function half(a: number, b: string): number return"));
    assert!(super::generate_doc(&p, &n, src, at("done(a"), &cx()).is_none());
    // What it writes is `.tlua` without errors.
    let out = apply(super::generate_doc(&p, &n, src, at("add(a"), &cx()).unwrap());
    assert!(crate::parse_dialect(&out, true).errors().is_empty());
}

#[test]
fn unchecked_framework_players() {
    let src = "RegisterNetEvent('a', function()
    local src = source
    local xPlayer = ESX.GetPlayerFromId(src)
    xPlayer.addMoney(1)
    local ok = ESX.GetPlayerFromId(src)
    if not ok then return end
    ok.addMoney(1)
    local p = tgiCore.getPlayer(src)
    print(tgiCore.getCid(p))
    local q = tgiLib.getPlayerById('x')
    q.save()
    local r = tgiCore.getPlayer(src)
    if r then tgiCore.addMoney(r, 'bank', 1) end
    local s = tgiCore.getPlayer(src)
    print(s)
    local v = tgiLib.getPlayer(src)
    print(tgiLib.getCid(v))
end)
";
    let f = codes(src);
    assert_eq!(only(&f, "esx/unchecked-player"), ["xPlayer"]);
    assert_eq!(only(&f, "tgiann/unchecked-player"), ["p", "q"]);
}

#[test]
fn single_row_may_be_nil() {
    // With `cfx.strict`: `MySQL.single.await` gives nil when no row matched;
    // a query of aggregates only gives a row always.
    let src = "local row = MySQL.single.await('SELECT name FROM users WHERE id = ?', { 1 })
print(row.name)
local ok = MySQL.single.await('SELECT name FROM users WHERE id = ?', { 1 })
if ok then print(ok.name) end
local c = MySQL.single.await('SELECT COUNT(*) AS n, IFNULL(SUM(x), 0) AS s FROM t WHERE a = ?', { 1 })
print(c.n)
local g = MySQL.single.await('SELECT COUNT(*) AS n FROM t GROUP BY a', {})
print(g.n)
local f = MySQL.single.await(('SELECT COUNT(*) FROM %s'):format('t'))
print(f.n)
local h = MySQL.single.await('SELECT COUNT(*) AS n FROM t HAVING n > 1', {})
print(h.n)
local e = MySQL.single.await('SELECT EXISTS(SELECT 1 FROM t WHERE a = ?) AS e', { 1 })
print(e.e)
local x = MySQL.single.await('SELECT a, (SELECT COUNT(*) FROM u) AS n FROM t', {})
print(x.a)
local c = MySQL.single.await('SELECT COUNT(*) AS n FROM t WHERE ' .. col .. ' = ?', { 1 })
print(c.n)
local d = MySQL.single.await('SELECT COUNT(*) AS n' .. rest, { 1 })
print(d.n)
";
    assert!(only(&codes(src), "need-check-nil").is_empty());
    let config = crate::lint::LintConfig { strict: true, ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert_eq!(only(&f, "need-check-nil"), ["row", "g", "h", "x", "d"], "{f:?}");
}

#[test]
fn first_row_may_be_nil() {
    // With `cfx.strict`: a `SELECT` list may be empty, so `rows[1]` may be
    // nil, unless tested (`if rows[1]`, `#rows`, `next(rows)`, a call given
    // the list) or the query selects aggregates only.
    let src = "local rows = MySQL.query.await('SELECT name FROM users WHERE id = ?', { 1 })
print(rows[1].name)
local a = MySQL.query.await('SELECT name FROM users', {})
if a[1] then print(a[1].name) end
local b = MySQL.query.await('SELECT name FROM users', {})
if #b == 0 then return end
print(b[1].name)
local c = MySQL.query.await('SELECT name FROM users', {})
if next(c) then print(c[1].name) end
local d = MySQL.query.await('SELECT COUNT(*) AS n FROM users', {})
print(d[1].n)
local e = MySQL.query.await('SELECT name FROM users', {})
for i = 1, #e do print(e[i].name) end
local f = MySQL.query.await('SELECT name FROM users', {})
local first = f[1]
print(first.name)
local g = MySQL.query.await('UPDATE users SET a = 1', {})
print(g.affectedRows)
local h = MySQL.query.await(q, {})
print(h[1].name)
local k = MySQL.query.await('SELECT name FROM users', {})
if k and #k > 0 then print(k[1].name) end
local m = MySQL.query.await('SELECT name FROM users', {})
if not m or #m == 0 then return end
local top = m[1]
print(top.name)
local n = MySQL.Sync.fetchAll('SELECT name FROM users', {})
print(n[1].name)
local o = MySQL.query.await('SELECT name FROM users', {})
if table.empty(o) then return end
print(o[1].name)
local p = MySQL.query.await('SELECT name FROM users', {})
if p[1] then
    local r = p[1]
    print(r.name)
end
local q2 = MySQL.query.await('SELECT name FROM users', {})
if not q2 or not q2[1] then return end
local d2 = q2[1]
print(d2.name)
local s = MySQL.query.await('SELECT name FROM users', {})
assert(s[1])
local d3 = s[1]
print(d3.name)
local t = MySQL.query.await('SELECT name FROM users', {})
if #t == 0 then return end
CreateThread(function() print(t[1].name) end)
local u = MySQL.query.await('SELECT name FROM users', {})
u = { { name = 'x' } }
print(u[1].name)
local w = MySQL.query.await('SELECT name FROM users', {})
repeat print(#w) until true
print(w[1].name)
print(MySQL.query.await('SELECT name FROM users', {})[1].name)
local x = MySQL.query.await([[
    SELECT name FROM users
]], {})
print(x[1].name)
local y = MySQL.query.await('SELECT name FROM users', {})
local count = #y
if count == 0 then return end
print(y[1].name)
local z = MySQL.query.await('SELECT name FROM users', {})
local cz = #z
print(cz, z[1].name)
local n1 = MySQL.query.await('SELECT name FROM users', {})
local l1 = #n1
l1 = l1 + 1
print(n1[1].name)
local s1 = MySQL.query.await('SELECT name FROM users', {})
local l2 = #s1
do
    local l2 = 5
    if l2 == 0 then return end
end
print(l2, s1[1].name)
local c3 = MySQL.query.await('SELECT name FROM users', {})
local <const> l3 = #c3
if l3 == 0 then return end
print(c3[1].name)
local c4 = MySQL.query.await('SELECT name FROM users', {})
local a4, l4 = 1, #c4
if l4 == 0 then return end
print(a4, c4[1].name)
local k1 = MySQL.query.await([[
    SELECT
    -- total
    COUNT(*) AS n
    FROM users
]], {})
print(k1[1].n)
local k2 = MySQL.query.await([[ -- list
    SELECT name FROM users ]], {})
print(k2[1].name)
local k3 = MySQL.query.await('SELECT COUNT(*) AS n FROM users /* GROUP BY name */', {})
print(k3[1].n)
local k4 = MySQL.query.await('SELECT COUNT(*) AS n -- per job\\nFROM users GROUP BY job', {})
print(k4[1].n)
local k5 = MySQL.query.await('SELECT COUNT(*) AS n FROM t WHERE a = \\'it\\\\\\'s #1\\' GROUP BY b', {})
print(k5[1].n)
local t1 = MySQL.query.await('SELECT name FROM users', {})
local seen = {}
seen[#t1] = true
print(t1[1].name)
local t2 = MySQL.query.await('SELECT name FROM users', {})
do
    local t2 = { 1 }
    if #t2 == 0 then return end
end
print(t2[1].name)
local t3 = MySQL.query.await('SELECT name FROM users', {})
local c3b = t3 and #t3 or 0
print(c3b, t3[1].name)
local t4 = MySQL.query.await('SELECT name FROM users', {})
local c4b = t4 and #t4 or 0
if c4b == 0 then return end
print(t4[1].name)
local t5 = MySQL.query.await('SELECT name FROM users', {})
local c5b = (#t5)
if c5b == 0 then return end
print(t5[1].name)
local t6 = MySQL.query.await('SELECT name FROM users', {})
if #t6 then print(t6[1].name) end
local t7 = MySQL.query.await('SELECT name FROM users', {})
local c7 = t7 and #t7 or 0
if c7 == 0 then return end
c7 = c7 - 1
print(c7, t7[1].name)
local t8 = MySQL.query.await('SELECT name FROM users', {})
local c8 = #t8
c8 = 1
if c8 == 0 then return end
print(t8[1].name)
local t9 = MySQL.query.await('SELECT name FROM users', {})
local c9 = flag and #t9 or 1
if c9 > 0 then print(t9[1].name) end
local k6 = MySQL.query.await('SELECT \\z   COUNT(*) AS n FROM users', {})
print(k6[1].n)
local u1 = MySQL.query.await('SELECT name FROM users', {})
if (u1 and #u1 or 0) > 0 then print(u1[1].name) end
local u2 = MySQL.query.await('SELECT name FROM users', {})
if (#u2 or 0) > 0 then print(u2[1].name) end
local u3 = MySQL.query.await('SELECT name FROM users', {})
local c13 = #u3 or 0
if c13 == 0 then return end
print(u3[1].name)
local u4 = MySQL.query.await('SELECT name FROM users', {})
local c14 = u4 and #u4
if c14 and c14 > 0 then print(u4[1].name) end
local u5 = MySQL.query.await('SELECT name FROM users', {})
local c15 = #u5
for _ = 1, 2 do
    if c15 > 0 then print(u5[1].name) end
    c15 = c15 + 1
end
";
    assert!(only(&codes(src), "need-check-nil").is_empty());
    let config = crate::lint::LintConfig { strict: true, ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert_eq!(only(&f, "need-check-nil"), ["rows[1]", "first", "n[1]", "w[1]", "MySQL.query.await('SELECT name FROM users', {})[1]", "x[1]", "z[1]", "n1[1]", "s1[1]", "k2[1]", "k4[1]", "k5[1]", "t1[1]", "t2[1]", "t3[1]", "t6[1]", "t8[1]", "t9[1]", "u5[1]"], "{f:?}");
    // A local table of the same name is not the system's.
    let src = "local MySQL = { query = {} }\nlocal rows = MySQL.query.await('SELECT name FROM users', {})\nprint(rows[1].name)\n";
    assert!(only(&run(src, &Context { config: &config, ..Context::default() }), "need-check-nil").is_empty());
}

#[test]
fn shape_fields_given() {
    // With `cfx.strict` a constructor lacking a required field of a shape
    // (LuaLS: none).
    let src = "---@alias Opts { name: string, count: number, tag?: string, note: string? }
---@type { a: number }
local x = { a = 1 }
---@param o Opts
---@param m { [string]: number }
local function g(o, m) return o.nmae, o.name, m.any end
local t = { a = 1 }
g({ name = 'a' }, {})
g({ name = 'a', count = 1 }, {})
g({}, {})
print(x.b, t.b, x.a)
";
    let f = codes(src);
    assert!(only(&f, "missing-fields").is_empty(), "{f:?}");
    let config = crate::lint::LintConfig { strict: true, ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert_eq!(only(&f, "missing-fields"), ["{ name = 'a' }"], "{f:?}");
}

#[test]
fn safe_navigation_checks_its_object() {
    // `p?.job` true: `p` is set, as with `p and p.job`; false says nothing.
    let src = "---@class PD
---@field job { name: string }
---@return PD?
local function get() end
local p = get()
local a = p?.job and p.job.name
if p?.job then print(p.job) end
if not p?.job then print(p.job) end
print(a)
";
    let f = codes(src);
    assert_eq!(only(&f, "need-check-nil"), ["p"], "{f:?}");
}

#[test]
fn suggestions_for_the_editor_only() {
    let apply = |text: &str, fix: &Fix| {
        let mut out = text.to_string();
        for (r, t) in fix.edits.iter().rev() {
            out.replace_range(std::ops::Range::<usize>::from(*r), t);
        }
        out
    };
    let src = "---@return table?
local function find() end

---@param n number
local function want(n) return n end

local function f(s)
    local t = find()
    print(t.x)
    ---@type string
    local v = s
    want(v)
end
f('a')
";
    let p = parse(src);
    let n = names(&p, src);
    let lints = lint(&p, src, &n, &Context::default());
    // None of them is a fix `check --fix` applies.
    assert_eq!(apply_fixes(src, &lints).0, src);
    let nil = lints.iter().find(|l| l.code == "need-check-nil").expect("need-check-nil");
    let fixes = super::suggestions(&p, &n, src, nil, &cx());
    assert!(apply(src, &fixes[0]).contains("    local t = find()
    if not t then return end
    print(t.x)"), "{fixes:?}");
    let mismatch = lints.iter().find(|l| l.code == "param-type-mismatch").expect("param-type-mismatch");
    let fixes = super::suggestions(&p, &n, src, mismatch, &cx());
    assert!(apply(src, &fixes[0]).contains("    local v = s
    ---@cast v number
    want(v)"), "{fixes:?}");
    // inject-field (a workspace rule): the field joins the file's class.
    let src = "---@class Car
---@field speed number

---@type Car
local car = { speed = 1 }
car.color = 'red'
";
    let p = parse(src);
    let n = names(&p, src);
    let at = src.find("color").unwrap() as u32;
    let l = Lint {
        range: TextRange::new(at.into(), (at + 5).into()),
        code: "inject-field",
        message: "Fields cannot be injected into the reference of `Car` for `color`.".into(),
        severity: Severity::Warning,
        tag: None,
        fix: None,
    };
    let fixes = super::suggestions(&p, &n, src, &l, &cx());
    assert!(apply(src, &fixes[0]).starts_with("---@class Car
---@field speed number
---@field color string

"), "{fixes:?}");
    // undefined-field: a field the class of the value read lacks.
    let src = "---@class Car
---@field speed number

---@param car Car
local function drive(car)
    print(car.colour)
    car:honk()
end
drive({ speed = 1 })
";
    let p = parse(src);
    let n = names(&p, src);
    let field = |name: &str, len: u32| {
        let at = src.find(name).unwrap() as u32;
        Lint { range: TextRange::new(at.into(), (at + len).into()), code: "undefined-field", message: "Undefined field.".into(), severity: Severity::Warning, tag: None, fix: None }
    };
    let fixes = super::suggestions(&p, &n, src, &field("colour", 6), &cx());
    assert!(apply(src, &fixes[0]).starts_with("---@class Car\n---@field speed number\n---@field colour any\n"), "{fixes:?}");
    let fixes = super::suggestions(&p, &n, src, &field("honk", 4), &cx());
    assert!(apply(src, &fixes[0]).starts_with("---@class Car\n---@field speed number\n---@field honk function\n"), "{fixes:?}");
    // assign-type-mismatch: a cast of the local assigned.
    let src = "---@param s string|number
local function f(s)
    ---@type string
    local v = s
    return v
end
f(1)
";
    let p = parse(src);
    let n = names(&p, src);
    let config = crate::lint::LintConfig { weak_nil_check: Some(false), ..Default::default() };
    let lints = lint(&p, src, &n, &Context { config: &config, ..Context::default() });
    let mismatch = lints.iter().find(|l| l.code == "assign-type-mismatch").expect("assign-type-mismatch");
    let fixes = super::suggestions(&p, &n, src, mismatch, &cx());
    assert!(apply(src, &fixes[0]).contains("    ---@cast s string\n    ---@type string\n    local v = s"), "{fixes:?} {mismatch:?}");
}

#[test]
fn doc_generated_from_the_file() {
    let src = "---@class Car
---@field speed number

local function price(car, tax, label)
    if not label then return nil end
    return car.speed * tax
end

---@type Car
local car = { speed = 1 }
price(car, 2, 'a')
price(car, 0.5)

function Log(...)
    print(...)
end

---@param x number
local function done(x) return x end
print(done(1))
";
    let p = parse(src);
    let n = names(&p, src);
    let at = |s: &str| TextSize::from(src.find(s).unwrap() as u32);
    let fix = super::generate_doc(&p, &n, src, at("local function price"), &cx()).expect("a doc for price");
    assert_eq!(fix.edits[0].1, "---@param car Car\n---@param tax number\n---@param label? string\n---@return number?\n");
    // Not inside the body, not on a documented function.
    assert!(super::generate_doc(&p, &n, src, at("return car.speed"), &cx()).is_none());
    assert!(super::generate_doc(&p, &n, src, at("local function done"), &cx()).is_none());
    let fix = super::generate_doc(&p, &n, src, at("Log"), &cx()).expect("a doc for Log");
    assert_eq!(fix.edits[0].1, "---@param ... any\n");
    assert_eq!(fix.edits[0].0, TextRange::empty(at("function Log")));
    // Indented, below a plain comment: at the code's line, with its indent.
    let src = "local function outer()\n    -- adds\n    local function add(a, b)\n        return a + b\n    end\n    return add(1, 2)\nend\n";
    let p = parse(src);
    let n = names(&p, src);
    let fix = super::generate_doc(&p, &n, src, TextSize::from(src.find("add(a").unwrap() as u32), &cx()).expect("a doc for add");
    assert_eq!(fix.edits[0].1, "    ---@param a integer\n    ---@param b integer\n    ---@return integer\n");
    assert_eq!(fix.edits[0].0, TextRange::empty(TextSize::from(src.find("    local function add").unwrap() as u32)));
}

#[test]
fn callbacks_held_to_the_function_type() {
    let src = "---@param cb fun(id: number, name: string): boolean
local function each(cb) return cb(1, 'a') end

---@param id string
---@return boolean
local function byString(id) return id == 'x' end

---@param id number
---@param name string
---@param extra table
---@return boolean
local function threeParams(id, name, extra) return extra ~= nil end

---@param id number
---@return string
local function wrongReturn(id) return tostring(id) end

---@param id number
---@param name? string
---@param extra? table
---@return boolean
local function fits(id, name, extra) return id > 0 and name ~= nil and extra == nil end

local function undocumented(id) return id end

---@param ... any
local function open(cb) return cb end

each(byString)
each(threeParams)
each(wrongReturn)
each(fits)
each(undocumented)
each(function(id, name) return #name > id end)
open(byString)
";
    let f = codes(src);
    assert_eq!(only(&f, "param-type-mismatch"), ["byString", "threeParams", "wrongReturn"], "{f:?}");
}

#[test]
fn later_names_of_a_call() {
    // `local ok, v = f()`: `v` from the call's second `---@return`.
    let src = "---@class Item
---@field name string

---@return boolean
---@return Item?
local function probe(id)
    if id == 0 then return false, nil end
    return true, { name = 'b' }
end

local function use(id)
    local ok, w = probe(id)
    if ok then print(w.name) end
    local ok2, w2 = probe(id)
    print(w2.name, ok2)
    local ok3, w3 = probe(id)
    if not ok3 then return end
    print(w3.name)
    local hit, w4 = probe(id)
    return hit and w4.name
end
use(1)
";
    assert_eq!(only(&codes(src), "need-check-nil"), ["w2"]);
}

#[test]
fn values_paired_by_their_returns() {
    let src = "---@class Item
---@field name string

---@return Item?
---@return string? err
local function find(id)
    if id == 0 then return nil, 'none' end
    return { name = 'a' }, nil
end

---@return table? state
local function G(e)
    return e and e.state
end

---@return Item?
---@return string? err
local function find2(id)
    if id == 0 then
        return nil, 'none'
    else
        return { name = 'a' }, nil
    end
end

---@return Item?
---@return boolean
local function probe(id)
    if id == 0 then return nil, false end
    return { name = 'b' }, true
end

local function lookup(id) return id end

---@return table|nil acc
---@return table|nil m
local function memberOf(id)
    local acc = lookup(id)
    if not acc then return nil end
    local m = lookup(id)
    if not m or m.a ~= acc.u then return nil end
    return acc, m
end

local function use(id)
    local it, err = find(id)
    if err then return end
    print(it.name)
    local acc, m = memberOf(id)
    if not acc then return end
    print(m.id)
    local i2, e5 = find2(id)
    if e5 then return end
    print(i2.name)
    local w, ok = probe(id)
    if ok ~= nil then print(w.name) end
    local a, e2 = find(id)
    if not e2 then return end
    print(a.name)
    local b, e3 = find(id)
    if e3 ~= nil then print(b.name) end
    local c, e4 = find(id)
    if e4 == nil then print(c.name) end
    local s = G(id)
    local stored = s and s.x
    if stored then return stored end
    if s and id then s:set() end
end
use(1)
";
    let f = codes(src);
    // The test of `err` says `it` is set (`find2` returns in both branches);
    // `not e2` false and `e3 ~= nil` say nil; `ok ~= nil` holds for `false` too.
    // `memberOf` returns `acc, m` after checks that leave otherwise.
    assert_eq!(only(&f, "need-check-nil"), ["w", "a", "b"], "{f:?}");
    // Strict, where only the pairing can tell.
    let config = crate::lint::LintConfig { weak_nil_check: Some(false), ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert!(!only(&f, "need-check-nil").contains(&"m".to_string()), "{f:?}");
}

#[test]
fn comparisons_that_never_hold() {
    let src = "---@class V1
---@field kind 'car'|'boat'

---@param kind 'car'|'boat'
---@param n number
---@param s string
---@param v V1
---@param o 'a'|'b'|nil
local function f(kind, n, s, v, o)
    if kind == 'bike' then return end
    if kind == 'car' then return end
    if n == 'x' then return end
    if s == 1 then return end
    if s == 'any' then return end
    if v.kind ~= 'plane' then return end
    if o == nil or o == 'c' then return end
    if type(n) == 'tabel' or type(n) == 'vector3' then return end
    local busy = false
    if busy == 'yes' then return end
end
f('car', 1, '', { kind = 'car' })
";
    let f = codes(src);
    // `busy` is never assigned again: it holds `false`.
    assert_eq!(only(&f, "type/no-overlap"), ["kind == 'bike'", "n == 'x'", "s == 1", "v.kind ~= 'plane'", "o == 'c'", "type(n) == 'tabel'", "busy == 'yes'"], "{f:?}");
    // An earlier test of the same unwritten local ruled the value out; a
    // written one, a closure and a loop that may break are left alone.
    let src = "---@param kind 'car'|'boat'|'bike'
---@param n integer
---@param ms number|false|nil
local function h(kind, n, ms)
    if kind == 'car' then
        print(1)
    elseif kind == 'car' then
        print(2)
    end
    if kind == 'boat' then return end
    if kind == 'boat' or kind == 'bike' then print(3) end
    for _ = 1, n do
        if kind == 'bike' then break end
    end
    local cb = function() return kind == 'boat' end
    if ms == nil then return cb end
    if ms == false then return cb end
end

---@param mode 'a'|'b'
local function g(mode)
    if mode ~= 'a' then mode = 'a' end
    if mode == 'b' then return end
end
h('car', 1, false)
g('a')
";
    assert_eq!(only(&codes(src), "type/no-overlap"), ["kind == 'car'", "kind == 'boat'"]);
    // EmmyLua's name for the check silences it.
    let src = "---@param n number
local function g(n)
    ---@diagnostic disable-next-line: impossible-comparison
    return n == ''
end
g(1)
";
    assert!(only(&codes(src), "type/no-overlap").is_empty());
}

#[test]
fn unchecked_indexed_access() {
    // `cfx.noUncheckedIndexedAccess`: a map read by a computed key may find
    // no entry; arrays and literal keys are left alone.
    let src = "---@class MI
---@field n number

---@type table<string, MI>
local byName = {}
---@type MI[]
local list = {}
---@param k string
local function f(k)
    local a = byName[k]
    local b = byName[k]
    if not b then return end
    local c = list[1]
    for i = 1, #list do local d = list[i]; print(d.n) end
    local e = byName.fixed
    print(a.n, b.n, c.n, e.n)
    print(byName[k].n)
    if byName[k] then print(byName[k].n) end
    for name in pairs(byName) do print(byName[name].n) end
    local g
    g = byName[k]
    print(g.n)
end
f('x')
";
    assert_eq!(only(&codes(src), "need-check-nil"), Vec::<&str>::new());
    let config = crate::lint::LintConfig { unchecked_index: true, ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    // `g = byName[k]` follows a test of the same text (`if byName[k] then`):
    // a local copy counts it as a direct use does.
    assert_eq!(only(&f, "need-check-nil"), ["a", "byName[k]"], "{f:?}");
}

#[test]
fn doc_typed_names_are_checked_when_no_member_fits() {
    let src = "---@class GA
---@field n number
---@field s string
---@class GB
---@field s string
---@param n number
---@return string
local function f(n) return n end
---@param a GA
---@param v string|number
---@param o string?
---@return GB
local function g(a, v, o)
    ---@type string
    local x = a.n
    ---@type string
    local y = v
    ---@type string
    local z = o
    a.s = a.n
    print(x, y, z)
    return a
end
f(1); g({ n = 1, s = '' }, 1)
";
    let f = codes(src);
    // `string|number` and `string?` may be a string: only with nil checked.
    assert_eq!(only(&f, "return-type-mismatch"), ["n"], "{f:?}");
    assert_eq!(only(&f, "assign-type-mismatch"), ["x", "a.s"], "{f:?}");
    let config = crate::lint::LintConfig { weak_nil_check: Some(false), ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert_eq!(only(&f, "assign-type-mismatch"), ["x", "y", "z", "a.s"], "{f:?}");
    assert_eq!(only(&f, "return-type-mismatch"), ["n", "a"], "{f:?}");
}

#[test]
fn and_value_that_may_be_nil_does_not_fit_a_parameter() {
    // LuaLS (nil checked): `n and tostring(n)` is `string?`, the parameter takes no nil.
    let config = crate::lint::LintConfig { weak_nil_check: Some(false), ..Default::default() };
    let ctx = Context { config: &config, ..Context::default() };
    let f = run("---@param x string|number
---@param n number?
local function f(x, n)
    x = n and tostring(n)
    return x
end
---@param x string?
---@param n number?
local function g(x, n)
    x = n and tostring(n)
    return x
end
print(f, g)
", &ctx);
    assert_eq!(only(&f, "cast-local-type"), ["x"], "{f:?}");
}

#[test]
fn optional_parameters_and_pcall_arguments() {
    // Nil checked: `x?` takes nil; `pcall(f, a)` checks `a` against `f`.
    let config = crate::lint::LintConfig { weak_nil_check: Some(false), ..Default::default() };
    let ctx = Context { config: &config, ..Context::default() };
    let f = run("---@param job string
---@param before? number
local function page(job, before) return job, before end
---@param x any
local function use(x)
    page('a', tonumber(x))
    page(tonumber(x), 1)
    pcall(page, 'a', tonumber(x))
    pcall(page, 1)
    xpcall(page, print, 'a', 'b')
end
use(1)
", &ctx);
    assert_eq!(only(&f, "param-type-mismatch"), ["tonumber(x)", "1", "'b'"], "{f:?}");
}

#[test]
fn type_test_of_a_field_narrows_the_field() {
    let f = codes("---@param s string
local function S(s) return s end
---@param t { kind: string, value: string|number }
local function f(t)
    if t.kind == 'cid' and type(t.value) == 'string' then
        S(t.value)
    end
    local ok = type(t.value) == 'string' and S(t.value)
    if type(t.value) == 'string' then
        t.value = 1
        S(t.value)
    end
    if type(t.value) == 'string' then
        CreateThread(function() S(t.value) end)
    end
    return ok
end
print(f)
");
    // The write and the closure: the field may be anything there.
    assert_eq!(only(&f, "param-type-mismatch").len(), 2, "{f:?}");
}

#[test]
fn doc_above_blank_line_is_not_bound() {
    // LuaLS: the `---@class` above the blank line does not type `Api`.
    let f = codes("---@class Res\n---@field ok boolean\n\nApi = {}\n\n---@param a string\n---@return boolean\nfunction Api.F(a) return a ~= '' end\n\n---@param name string\n---@param fn function\nlocal function Exp(name, fn) print(name, fn) end\nExp('F', Api.F)\nprint(Api.G)\n");
    assert!(only(&f, "param-type-mismatch").is_empty(), "{f:?}");
    assert!(only(&f, "undefined-field").is_empty(), "{f:?}");
}

#[test]
fn literal_tests_narrow_a_literal_union() {
    let f = codes("---@param p 'premium'|'verified'
local function plan(p) return p end
---@param n integer
local function num(n) return n end
---@param badge 'government'|'business'|'verified'|'premium'
---@param id integer|string
local function set(badge, id)
    if badge == 'verified' or badge == 'premium' then plan(badge) end
    if id == 1 then num(id) end
    if badge == 'government' then plan(badge) end
end
set('verified', 1)
");
    // Only the last call: `'government'` is no plan.
    assert_eq!(only(&f, "param-type-mismatch").len(), 1, "{f:?}");
}

#[test]
fn lua55_incompatibilities() {
    // `global` in every name position, not in a string key.
    let src = "local global = 1\nlocal t = { global = 2, ['global'] = 3 }\nprint(t.global, t['global'])\nfunction t:global() end\nlocal function f(global) return global end\n";
    let f = codes(src);
    assert_eq!(only(&f, "fivem/lua55-global-name").len(), 6, "{f:?}");
    // `t['global']` is the fix, not a string key to shorten.
    assert!(!has(&f, "style/string-key-access", "['global']"));
    let p = parse(src);
    let n = names(&p, src);
    let d = lint(&p, src, &n, &Context::default());
    let fixed: Vec<_> = d.iter().filter_map(|d| d.fix.as_ref()).map(|f| (src[f.edits[0].0].to_string(), f.edits[0].1.clone())).collect();
    assert_eq!(fixed, [("global".to_string(), "[\"global\"]".to_string()), (".global".to_string(), "[\"global\"]".to_string())]);

    // Only the control variable is read only, also from a closure; a shadowing local is the fix.
    let f = codes("for i = 1, 3 do i = i + 1 end\nfor k, v in pairs({}) do v = 1 k = nil end\nfor i = 1, 3 do local i = i i = 2 end\nfor j = 1, 3 do local g = function() j += 1 end end\n");
    assert_eq!(only(&f, "fivem/lua55-for-variable"), ["i", "k", "j"]);

    let f = codes("error()\nerror(nil)\nerror('x')\nerror(nil, 2)\n");
    assert_eq!(only(&f, "fivem/lua55-nil-error"), ["error()", "error(nil)"]);
    let f = codes("local function error() end\nerror()\n");
    assert!(only(&f, "fivem/lua55-nil-error").is_empty());

    // RedM stays on Lua 5.4.
    let rdr = Context { game: crate::library::Game::Rdr3, ..Context::default() };
    assert!(run("local global = 1\nfor i = 1, 2 do i = 3 end\n", &rdr).iter().all(|(c, _)| !c.starts_with("fivem/lua55")));

    // `runtime.version: "Lua 5.5"`: the file does not compile, so an error; a configured level stands.
    let src = "local global = 1\nfor i = 1, 2 do i = 3 end\nerror()\n";
    let p = parse(src);
    let n = names(&p, src);
    let level = |config: &LintConfig, code: &str| {
        let ctx = Context { config, ..Context::default() };
        lint(&p, src, &n, &ctx).into_iter().find(|d| d.code == code).map(|d| d.severity)
    };
    let config = LintConfig { lua_version: crate::LuaVersion::Lua55, ..Default::default() };
    assert_eq!(level(&config, "fivem/lua55-global-name"), Some(Severity::Error));
    assert_eq!(level(&config, "fivem/lua55-for-variable"), Some(Severity::Error));
    assert_eq!(level(&config, "fivem/lua55-nil-error"), Some(Severity::Hint));
    let mut quiet = LintConfig { lua_version: crate::LuaVersion::Lua55, ..Default::default() };
    quiet.severity.insert("fivem/lua55-global-name".into(), Some(Severity::Information));
    assert_eq!(level(&quiet, "fivem/lua55-global-name"), Some(Severity::Information));
}

#[test]
fn lua55_global_declarations() {
    // A declared global is meant: no lowercase-global, and it defines the name for the file.
    let f = codes("global x, y = 1, 2\nglobal function f() end\nprint(x, y, f)\n");
    assert!(only(&f, "lowercase-global").is_empty(), "{f:?}");
    assert!(only(&f, "undefined-global").is_empty(), "{f:?}");
    // `global x` puts the global back in scope over a local of the same name.
    let f = codes("local x = 1\nprint(x)\nglobal x\nx = 2\n");
    assert!(only(&f, "unused-local").is_empty() && only(&f, "lowercase-global").is_empty(), "{f:?}");
    // `local <const> a, b = 1, 2`: both are constants.
    assert_eq!(only(&codes("local <const> a, b = 1, 2\nprint(a, b)\n"), "naming/const"), ["a", "b"]);
}

#[test]
fn strict_nil_operands_and_call_results() {
    // With `cfx.strict`, a value that may be nil fails as an operand of
    // arithmetic, `..`, an ordering comparison and `#`, and a call whose
    // return may be nil fails when its result is used straight away.
    let src = "local a = tonumber(GetConvar('x', '1'))
print(a + 1)
---@type string?
local s
print('x' .. s)
---@type number?
local c
if c > 3 then end
---@type table?
local t
print(#t)
if c == 3 or c ~= 2 then end
---@return table?
local function find() end
print(find().x)
local b = tonumber('1')
if b then print(b + 1) end
print((tonumber('2') or 0) + 1)
print(tonumber('3') + 1)
local str, from = tostring(a), 1
local first, last = string.find(str, ',', from)
while first do
    print(last + 1)
    first, last = str:find(',', last + 1)
end
local k, v = str:match('(%w+)=(%w+)')
if k then print(v .. '') end
local p, q = str:find('=')
if q then print(p + 1) end
local _, r = str:find('=')
print(r + 1)
local function isNumber(v) return type(v) == 'number' and v == v end
local function noGuard(v) print(v) return type(v) == 'number' end
local m = tonumber('5')
if isNumber(m) then print(m + 1) end
if not isNumber(m) or m < 0 then print(1) end
if noGuard(m) then print(m + 2) end
";
    assert!(only(&codes(src), "need-check-nil").is_empty());
    let config = crate::lint::LintConfig { strict: true, ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert_eq!(only(&f, "need-check-nil"), ["a", "s", "c", "t", "find()", "tonumber('3')", "r", "m"], "{f:?}");
}

#[test]
fn missing_return_knows_exhaustive_chains() {
    // An `if` chain ending the body that tests every literal of the value's
    // type cannot fall through; one that leaves a member out names it.
    let src = "---@param k 'car'|'boat'
---@return number
local function all(k)
    if k == 'car' then return 1 elseif k == 'boat' then return 2 end
end
---@param k 'car'|'boat'|'bike'
---@return number
local function some(k)
    if k == 'car' or k == 'boat' then return 1 end
end
---@param k 'car'|'boat'
---@return number
local function split(k)
    if k == 'car' then return 1 end
    if k == 'boat' then return 2 end
end
---@param k? 'car'|'boat'
---@return number
local function optional(k)
    if k == 'car' then return 1 elseif k == 'boat' then return 2 end
end
---@param on boolean
---@return number
local function flag(on)
    if on == true then return 1 elseif on == false then return 0 end
end
print(all, some, split, optional, flag)
";
    let f = run(src, &Context::default());
    let msgs: Vec<String> = {
        let p = parse(src);
        let n = names(&p, src);
        lint(&p, src, &n, &Context::default()).into_iter().filter(|d| d.code == "missing-return").map(|d| d.message).collect()
    };
    assert_eq!(only(&f, "missing-return").len(), 2, "{f:?}");
    assert!(msgs.iter().any(|m| m.contains("`'bike'` reaches the end")), "{msgs:?}");
    assert!(msgs.iter().any(|m| m.contains("`nil` reaches the end")), "{msgs:?}");
}
#[test]
fn library_argument_types() {
    // Lua's own functions check their arguments: the overload the argument
    // count picks, a generic bound by the other arguments or else its bound.
    let src = "print(math.floor('x'))
ipairs(5)
---@type string[]
local a = {}
table.insert(a, 5)
table.insert(a, 'ok')
table.insert(a, 1, 'ok')
local u = {}
table.insert(u, 5)
pairs({})
print(math.floor(1.5), string.rep('x', 3))
local v = 0
print(table.unpack(v))
print(math.ceil(os.date('%H')), math.random(0, '99'))
print(os.date('*t').hour + 1, #os.date('%Y'), os.date('!*t').min)
local hour = os.date('%H')
print(math.max(hour, 1))
---@param n string|number
local function floor(n) return math.floor(n) end
print(floor)
print(math.floor([[ab]]), math.floor([==[12]==]))
---@type string|boolean
local sb = ''
print(math.floor(sb))
print(math.floor('0x10'), math.floor([=[ 0x10 ]=]), math.floor('inf'), math.floor('--5'))
";
    // A string where a number is taken counts as that number by default,
    // also in a union and when it would bind a generic (`math.max`).
    assert_eq!(only(&codes(src), "param-type-mismatch"), ["'x'", "5", "5", "[[ab]]", "sb", "'inf'", "'--5'"]);
    // The message names the argument's own type, not the number it counts as.
    let (p, n) = (crate::parse(src), crate::names(&crate::parse(src), src));
    let d = lint(&p, src, &n, &Context::default());
    let sb = d.iter().find(|l| l.code == "param-type-mismatch" && &src[l.range] == "sb").unwrap();
    assert!(sb.message.contains("string|boolean") || sb.message.contains("boolean|string"), "{}", sb.message);
    let config = crate::lint::LintConfig { strict: true, ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    // With `cfx.strict` the string itself is the argument that does not fit.
    assert_eq!(only(&f, "param-type-mismatch"), ["'x'", "5", "5", "os.date('%H')", "'99'", "hour", "n", "[[ab]]", "[==[12]==]", "sb", "'0x10'", "[=[ 0x10 ]=]", "'inf'", "'--5'"], "{f:?}");
}

#[test]
fn strict_closures_see_other_writes() {
    // With `cfx.strict` a closure sees what other functions write to an
    // upvalue (and its own function after it), not only the first value.
    let src = "local pos = 0
---@param n integer
local function use(n) end
CreateThread(function() use(pos) end)
function Move() pos = 'x' end
local count = 0
CreateThread(function() count = count + 1 use(count) end)
local last = 1
CreateThread(function() use(last) end)
last = 2
";
    assert!(only(&codes(src), "param-type-mismatch").is_empty());
    let config = crate::lint::LintConfig { strict: true, ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert_eq!(only(&f, "param-type-mismatch"), ["pos"], "{f:?}");
}

#[test]
fn strict_narrowed_nil_leaves_no_value() {
    // A local that is only nil there, tested (`if x`, `x ~= nil`, `if not x
    // then return end`): no value gets past the test (LuaLS reports nothing).
    let src = "---@param t table
local function use(t) end
local last = nil
---@return table<string, integer>
local function build() return {} end
function Diff()
    local counts = build()
    local prev = last
    last = counts
    if not prev then return end
    use(prev)
end
local x = nil
if x then use(x) end
local v = nil
if v ~= nil then use(v) end
";
    let config = crate::lint::LintConfig { strict: true, ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert!(only(&f, "param-type-mismatch").is_empty(), "{f:?}");
}

#[test]
fn strict_arithmetic_on_a_union_of_numbers() {
    // LuaLS's `hasType`: an `integer|number` or `integer?` operand gives a number.
    let src = "---@type integer|number
local u = 1
local r = 1 - u
---@type integer?
local o
local p = o and o * 2
print(r, p)
";
    let config = crate::lint::LintConfig { strict: true, ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert!(!only(&f, "no-unknown").iter().any(|n| *n == "r" || *n == "p"), "{f:?}");
}

#[test]
fn sibling_set_after_assert_error_and_a_rerun_loop() {
    // `f` falls off its end (both nil) or gives both: wherever `name` is
    // set, `key` is too. Only the use after a test that lets both through
    // is reported.
    let src = "---@return string|nil name, string|nil key
local function f(a)
    if a then return 'p', 'k' end
end
local function g1(a)
    local name, key = f(a)
    assert(name)
    print(key:upper())
end
local function g3(a)
    local name, key = f(a)
    if not name then error('x') end
    print(key:upper())
end
local function g4(a)
    local name, key = f(a)
    if name then print('has') end
    print(key:len())
end
local function g6(a)
    local name, key = f(a)
    while not name do name, key = f(a) end
    print(key:upper())
end
local function g7(a)
    local name, key = f(a)
    while not name do
        if a then goto out end
        name, key = f(a)
    end
    ::out::
    print(key:lower())
end
print(g1, g3, g4, g6, g7)
";
    for strict in [false, true] {
        let config = crate::lint::LintConfig { strict, ..Default::default() };
        let f = run(src, &Context { config: &config, ..Context::default() });
        // `g4`'s `key:len()` and `g7`'s `key:lower()` (the `goto` leaves the loop with `name` nil).
        assert_eq!(only(&f, "need-check-nil"), vec!["key".to_string(), "key".to_string()], "strict {strict}: {f:?}");
    }
}

#[test]
fn arithmetic_types_as_luals_gives_them() {
    // The type each operand mix gives, read from the mismatch message as
    // LuaLS 3.19.2 prints it; `None`: unknown, no report.
    let cases: &[(&str, &str, Option<&str>)] = &[
        ("integer|number", "+ 1", Some("number")),
        ("integer?", "+ 1", Some("integer")),
        ("integer?", "+ 2.0", Some("number")),
        ("integer|string", "* 1", Some("integer")),
        ("number?", "// 1", Some("integer")),
        ("integer", "// 2.0", Some("integer")),
        ("integer|number", "/ 1", Some("number")),
        ("1|2", "+ 1", None),
        ("1", "+ 1", None),
        ("1.5|2", "// 1", None),
    ];
    for (ty, op, want) in cases {
        let src = format!("---@param b boolean\nlocal function needBool(b) end\n---@type {ty}\nlocal v\nneedBool(v {op})\n");
        let p = parse(&src);
        let n = names(&p, &src);
        let got: Vec<String> = lint(&p, &src, &n, &Context::default()).into_iter().filter(|d| d.code == "param-type-mismatch").map(|d| d.message).collect();
        match want {
            Some(w) => assert!(got.len() == 1 && got[0].contains(&format!("Cannot assign `{w}`")), "{ty} {op}: {got:?}"),
            None => assert!(got.is_empty(), "{ty} {op}: {got:?}"),
        }
    }
}

#[test]
fn strict_pcall_ok_tested_in_an_or_chain() {
    // `not ok or not res or res.x`: past `not ok`, `res` is what the function
    // returns, not the error text.
    let src = "---@class GR
---@field success boolean?
---@return GR?
local function use() return nil end
local ok, result = pcall(function() return use() end)
if not ok or not result or not result.success then return nil end
";
    let config = crate::lint::LintConfig { strict: true, ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert!(only(&f, "undefined-field").is_empty(), "{f:?}");
}

#[test]
fn strict_sibling_of_a_function_that_falls_off_its_end() {
    // The end of `f` returns nothing: `name` tested set leaves `key` set too.
    let src = "---@param account string
---@return string|nil name, string|nil key
local function f(account)
    if Fw == 'qb' then return 'players', account end
end
local function change(account)
    local name, key = f(account)
    if not name then return false end
    local money = {}
    money[key] = 1
    return money
end
print(change)
";
    let config = crate::lint::LintConfig { strict: true, ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert!(only(&f, "need-check-nil").is_empty(), "{f:?}");
}

#[test]
fn bad_operands() {
    // An operand Lua raises an error on, when its type is sure.
    let src = "print(true + 1)
---@type number
local n = 3
print(#n)
---@type boolean
local ok = true
print('x' .. ok)
print(n < '3')
print(n .. 'x', #'abc', -n, 'a' < 'b', n + 1)
---@type string
local s = '1'
print(s + 1)
---@type boolean|string
local mixed = 'a'
print('x' .. mixed)
local guess = false
print('x' .. guess)
print(1 + '2')
---@class F
---@field s? number|number[]
---@param f F
local function a(f)
    if type(f.s) ~= 'table' then f.s = { f.s } end
    print(#f.s)
end
---@param ... number|table
local function b(...)
    local k = type(...) == 'table' and ... or { ... }
    print(#k)
end
print(a, b)
---@class G
---@field since number|false
---@field l string[]|false
---@param g G
local function c(g)
    print(g.since and os.time() - g.since)
    if g.l then print(#g.l) end
    if not g.l or #g.l == 0 then end
    print(#g.l)
end
---@return string[]|false
local function rows() return false end
local r = rows()
if type(r) ~= 'table' or #r == 0 then end
print(c)
";
    assert_eq!(only(&codes(src), "type/bad-operand"), ["true", "n", "ok", "n < '3'", "guess"]);
    let config = crate::lint::LintConfig { strict: true, ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert_eq!(only(&f, "type/bad-operand"), ["true", "n", "ok", "n < '3'", "s", "mixed", "guess", "'2'", "g.l"], "{f:?}");
}

#[test]
fn format_arguments() {
    // `string.format` with a literal format.
    let src = "print(string.format('%s %s', 'a'))
print(string.format('%d', true))
print(string.format('%d', 1.5))
print(('%s'):format('a', 'b'))
print(string.format('%y', 1))
print(string.format('%d%%', 5), string.format('%5.2f', 1.5), string.format('%s', {}))
print(string.format('%s %s', ...))
---@type string
local s = '1'
print(string.format('%d', s))
";
    assert_eq!(only(&codes(src), "type/format-argument"), ["string.format('%s %s', 'a')", "true", "1.5", "'b'", "'%y'"]);
    let config = crate::lint::LintConfig { strict: true, ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert_eq!(only(&f, "type/format-argument"), ["string.format('%s %s', 'a')", "true", "1.5", "'b'", "'%y'", "s"], "{f:?}");
}

#[test]
fn vector_fields() {
    // A swizzle naming a component the vector lacks.
    let src = "local p = vector3(1, 2, 3)
print(p.w, p.xy, p.xyz, p.x, p.rgb, p.a)
local c = GetEntityCoords(PlayerPedId())
print(c.w, c.xy)
local v2 = vector2(1, 2)
print(v2.z)
---@type vector4
local q = vector4(1, 2, 3, 4)
print(q.w, q.xyzw)
---@type vector3
local d = vector3(0, 0, 0)
print(d.w)
print(d.w or 0.0, d.w and 1, not d.w)
if d.w then end
---@type vector3|vector4
local u = vector3(0, 0, 0)
print(u.w)
";
    assert_eq!(only(&codes(src), "undefined-field"), ["w", "a", "w", "z", "w"]);
}

#[test]
fn closed_table_keys() {
    // With `cfx.strict`, a local built from named fields, used only by name:
    // a key it never gets.
    let src = "local Cfg = { shops = { a = 1 }, jobs = {} }
print(Cfg.shopz, Cfg['shopz'], Cfg.shops, Cfg.jobs)
Cfg.extra = 1
print(Cfg.extra)
function Cfg.run() end
Cfg.run()
for k in pairs(Cfg) do print(k) end
local Map = { a = 1 }
Map[GetPlayerName(1)] = 2
print(Map.b)
local Passed = { a = 1 }
Setup(Passed)
print(Passed.b)
local Back = { a = 1 }
print(Back.b)
Back = {}
";
    assert!(only(&codes(src), "undefined-field").is_empty());
    let config = crate::lint::LintConfig { strict: true, ..Default::default() };
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert_eq!(only(&f, "undefined-field"), ["shopz", "'shopz'"], "{f:?}");
}

#[test]
fn and_falsy_or() {
    let src = "local c = tostring(1)
local a = c:find('x') and nil or c
local b = (c == 'y') and false or true
local d = c and 1 or 2
local e = c and nil
print(a, b, d, e)
";
    assert_eq!(only(&codes(src), "type/and-falsy-or"), ["c:find('x') and nil or c", "(c == 'y') and false or true"]);
}

#[test]
fn client_state_bag_writes() {
    let client = Context { side: FileSide::Client, ..Context::default() };
    let text = "local veh = 1
LocalPlayer.state:set('busy', true, true)
Entity(veh).state:set('fuel', 50.0, true)
local bag = LocalPlayer.state
bag:set('talking', true, true)
SetStateBagValue('player:1', 'busy', 'x', 1, true)
LocalPlayer.state:set('local', true, false)
LocalPlayer.state.seat = 2
local replicate = true
LocalPlayer.state:set('flag', true, replicate)
SetStateBagValue('player:1', 'busy', 'x', 1, false)
";
    assert_eq!(
        only(&run(text, &client), "fivem/client-state-bag-write"),
        [
            "LocalPlayer.state:set('busy', true, true)",
            "Entity(veh).state:set('fuel', 50.0, true)",
            "bag:set('talking', true, true)",
            "SetStateBagValue('player:1', 'busy', 'x', 1, true)",
        ]
    );
    // The server sets bags; a shared file may run there.
    for side in [FileSide::Server, FileSide::Shared] {
        assert!(only(&run(text, &Context { side, ..Context::default() }), "fivem/client-state-bag-write").is_empty());
    }
    // `cfx.stateBagStrictMode: false`: the server takes client writes.
    let config = LintConfig { state_bag_strict_mode: Some(false), ..LintConfig::default() };
    let lenient = Context { side: FileSide::Client, config: &config, ..Context::default() };
    assert!(only(&run(text, &lenient), "fivem/client-state-bag-write").is_empty());
}

#[test]
fn keybind_poll_in_a_frame_loop() {
    // The loop draws or blocks controls every frame anyway: reading a key there costs nothing more.
    let text = "local open, near = true, true
CreateThread(function()
    while open do
        DisableControlAction(0, 1, true)
        if IsControlJustReleased(0, 200) then open = false end
        Wait(0)
    end
end)
CreateThread(function()
    while near do
        DrawMarker(1, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 255, 255, 255, 100, false, false, 2, false, nil, nil, false)
        if IsControlJustPressed(0, 38) then near = false end
        Wait(0)
    end
end)
CreateThread(function()
    while near do
        if IsControlJustPressed(0, 38) then print('pressed') end
        Wait(0)
    end
end)
";
    assert_eq!(only(&run(text, &client_ox()), "ox/keybind"), ["IsControlJustPressed(0, 38)"]);
}

#[test]
fn class_on_a_field_holds_its_functions() {
    // `---@class` on a field (`self.Functions = {}`): functions written on that
    // field are the class's members.
    let src = "---@class Seat
---@field n number

function MakeRoom()
    ---@class Room
    local self = {}
    ---@class RoomFns
    self.Functions = {}
    ---@param id number
    ---@return Seat?
    self.Functions.GetSeat = function(id) return { n = id } end
    ---@param id number
    ---@return string
    self.Functions.GetName = function(id) return tostring(id) end
    self.Functions.Use = function(id)
        local a = self.Functions.GetSeat(id)
        local b = self.Functions.GetName(id)
        return a, b
    end
    ---@return integer
    function self.Functions.Count() return 1 end
    return self
end
local room = MakeRoom()
local c = room.Functions.GetName(1)
local d = room.Functions.Count()
print(c, d)
";
    let mut config = crate::lint::LintConfig { strict: true, ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(Severity::Information));
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert!(only(&f, "no-unknown").is_empty(), "{f:?}");
}

#[test]
fn loops_over_a_table_or_an_empty_one() {
    // `pairs(x or {})`: the empty table adds nothing, the loop variables are
    // the table's keys and values.
    let src = "---@param x table<string, number>?
---@param y string[]?
local function f(x, y)
    for k, v in pairs(x or {}) do print(k, v) end
    for i, s in ipairs(y or {}) do print(i, s) end
    for k2, v2 in pairs(x) do print(k2, v2) end
end
f()
";
    let mut config = crate::lint::LintConfig { strict: true, ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(Severity::Information));
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert!(only(&f, "no-unknown").is_empty(), "{f:?}");
}

#[test]
fn source_in_an_event_handler_is_the_sender() {
    // In a handler `source` is the sender's id; outside one, and in a function
    // nested in it, it stays unknown as in LuaLS.
    let src = "RegisterNetEvent('a', function()\n    local src = source\n    CreateThread(function() local late = source end)\nend)\n\
AddEventHandler('b', function() local other = source end)\n\
local outside = source\n";
    let mut config = crate::lint::LintConfig { strict: true, ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(Severity::Information));
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert_eq!(only(&f, "no-unknown"), ["late", "outside"], "{f:?}");
}

#[test]
fn ox_lib_cache_fields_have_their_types() {
    // ox_lib sets these with `cache:set(key, value)`: a handle, or false.
    let src = "local ped = cache.ped\nlocal veh = cache.vehicle\nif veh then SetVehicleEngineOn(veh, true, true, false) end\nprint(ped)\n";
    let mut config = crate::lint::LintConfig { strict: true, ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(Severity::Information));
    let f = run(src, &Context { config: &config, ..client_ox() });
    assert!(only(&f, "no-unknown").is_empty(), "{f:?}");
    assert!(only(&f, "param-type-mismatch").is_empty(), "{f:?}");
    // Without ox_lib there is no `cache` to type.
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert!(only(&f, "undefined-global").contains(&"cache".to_string()), "{f:?}");
}

#[test]
fn method_overload_naming_self_types_the_next_parameter() {
    // `---@overload fun(self: C, id: number)` on `function C:new(id)`: `id`
    // is a number, as LuaLS reads it.
    let src = "---@class C\n---@field id number\nlocal C = {}\n\n---@overload fun(self: C, id: number): C\nfunction C:new(id)\n    ---@type integer\n    local given = 5\n    if id == -1 then id = given end\n    self.id = id\n    return self\nend\n";
    let f = codes(src);
    assert!(only(&f, "assign-type-mismatch").is_empty() && only(&f, "cast-local-type").is_empty(), "{f:?}");
}

#[test]
fn ox_lib_zones_global_is_defined() {
    // `lib.zones` sets `_ENV.Zones` when it loads.
    let src = "if Zones then for _, z in pairs(Zones) do print(z) end end\n";
    assert!(run(src, &client_ox()).iter().all(|(c, _)| *c != "undefined-global"));
    assert!(codes(src).iter().any(|(c, _)| *c == "undefined-global"));
}

#[test]
fn natives_return_the_list_their_docs_describe() {
    // An object result the docs lay out is that list, not a bare table: its
    // loop variables and elements are known.
    let src = "for _, key in pairs(GetStateBagKeys('global') or {}) do print(key) end\n\
for _, veh in ipairs(GetGamePool('CVehicle')) do print(veh) end\n\
local first = GetActivePlayers()[1]\n\
for _, cmd in ipairs(GetRegisteredCommands()) do print(cmd.name, cmd.arity) end\n";
    let mut config = crate::lint::LintConfig { strict: true, ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(Severity::Information));
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert!(only(&f, "no-unknown").is_empty(), "{f:?}");
    // A state bag value can be anything, a string included.
    let f = run("local v = GetStateBagValue('global', 'k')\nprint(v:upper())\n", &Context::default());
    assert!(f.iter().all(|(c, _)| *c != "undefined-field"), "{f:?}");
}

#[test]
fn loops_over_a_library_iterator() {
    // `utf8.codes` returns its iterator by its doc: the loop variables are
    // its values.
    let src = "for p, c in utf8.codes('abc') do print(p, c) end\n";
    let mut config = crate::lint::LintConfig { strict: true, ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(Severity::Information));
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert!(only(&f, "no-unknown").is_empty(), "{f:?}");
}

/// A file named `a.tlua` (or `a.lua`), checked with the configuration
/// `for_file` gives it.
fn checked_as(file: &str, text: &str, base: &LintConfig, side: FileSide) -> Vec<(&'static str, String, Severity)> {
    let p = crate::parse_file(std::path::Path::new(file), text);
    let n = names(&p, text);
    let config = base.for_file(&p, text);
    let ctx = Context { side, config: &config, ..Context::default() };
    lint(&p, text, &n, &ctx).into_iter().map(|d| (d.code, text[d.range].to_string(), d.severity)).collect()
}

/// `.tlua` strict profile: every function that returns a value declares
/// its returns, unless a `fun(...)` type where it is passed or put does; the
/// fix writes the inferred list when it is fully known.
#[test]
fn tlua_missing_return_type() {
    let base = LintConfig::default();
    let src = "local function a()\n    return 1\nend\nlocal function b(x: number)\n    return x\nend\nlocal function c(...)\n    return ...\nend\nlocal M = {}\nfunction M.d(x: string)\n    return x\nend\nfunction M:e()\n    return self\nend\nlocal f = function(x: number)\n    return x > 1\nend\nlocal t = { g = function() return 'x' end }\nlocal function typed(): number\n    return 1\nend\n---@return number\nlocal function doc()\n    return 1\nend\nlocal function silent(x: number)\n    print(x)\n    return\nend\nlocal cb: fun(): number = function() return 1 end\nlocal s: string[] = {}\ntable.sort(s, function(p, q) return p < q end)\nprint(a, b, c, M, f, t, typed, doc, silent, cb)\n";
    let f = checked_as("a.tlua", src, &base, FileSide::Shared);
    assert_eq!(codes_of(&f, "missing-return-type"), ["a", "b", "c", "M.d", "M:e", "function", "function"], "{f:?}");
    let msgs: Vec<String> = {
        let p = crate::parse_file(std::path::Path::new("a.tlua"), src);
        let n = names(&p, src);
        let config = base.for_file(&p, src);
        let ctx = Context { side: FileSide::Shared, config: &config, ..Context::default() };
        lint(&p, src, &n, &ctx).into_iter().filter(|l| l.code == "missing-return-type").map(|l| l.message).collect()
    };
    assert!(msgs[5].starts_with("Function `f` ") && msgs[6].starts_with("Function `g` "), "{msgs:?}");
    assert!(f.iter().filter(|(c, _, _)| *c == "missing-return-type").all(|(_, _, s)| *s == Severity::Error));
    // Plain `.lua` and a file out of the profile are not asked.
    assert!(codes_of(&checked_as("a.lua", src.split("local function typed").next().unwrap(), &base, FileSide::Shared), "missing-return-type").is_empty());
    // In the profile this rule and `implicit-any` own a signature: LuaLS's
    // `incomplete-signature-doc` would report the same functions again, and
    // `return log(x)` of a function that returns nothing as a value.
    let mut docs = base.clone();
    docs.severity.insert("incomplete-signature-doc".into(), Some(Severity::Warning));
    let early = "local function log(x: string)\n    print(x)\nend\nlocal function f(x: number)\n    if x > 1 then return log('x') end\n    print(x)\nend\nprint(f)\n";
    assert!(codes_of(&checked_as("a.tlua", early, &docs, FileSide::Shared), "incomplete-signature-doc").is_empty());
    assert!(codes_of(&checked_as("a.tlua", early, &docs, FileSide::Shared), "missing-return-type").is_empty());
    assert!(codes_of(&checked_as("a.tlua", &format!("---@tlua nostrict\n{src}"), &base, FileSide::Shared), "missing-return-type").is_empty());
    // The fix: the inferred list, literals widened; none for `...`.
    let p = crate::parse_file(std::path::Path::new("a.tlua"), src);
    let n = names(&p, src);
    let config = base.for_file(&p, src);
    let ctx = Context { side: FileSide::Shared, config: &config, ..Context::default() };
    let fixes: Vec<Lint> = lint(&p, src, &n, &ctx).into_iter().filter(|l| l.code == "missing-return-type").collect();
    let fixed = apply_fixes(src, &fixes).0;
    for line in ["local function a(): integer", "local function b(x: number): number", "local function c(...)\n", "function M.d(x: string): string", "local f = function(x: number): boolean", "g = function(): string return"] {
        assert!(fixed.contains(line), "{line}\n{fixed}");
    }
}

/// What else gives a signature its types: `---@vararg`, the class field or
/// parent method a method fills, the `fun(...)` a local function is passed
/// as by name. The fix counts the end of the body (nil) and leaves `...`.
#[test]
fn tlua_missing_return_type_given_elsewhere() {
    let base = LintConfig::default();
    let src = "---@vararg number\nlocal function v(...)\n    print(...)\nend\n---@class Base\n---@field size fun(self: Base): number\nlocal Base = {}\nfunction Base:size()\n    return 1\nend\n---@class Shape\nlocal Shape = {}\n---@return string\nfunction Shape:name() return 'shape' end\n---@class Box : Shape\nlocal Box = {}\nfunction Box:name() return 'box' end\nlocal function work(cb: fun(p: string, q: string): boolean)\n    print(cb)\nend\nlocal function less(p: string, q: string)\n    return p < q\nend\nwork(less)\nlocal function m(x: number)\n    if x > 1 then return x end\nend\nlocal function r(...: number)\n    return ...\nend\nprint(v, Base, Box, m, r)\n";
    let f = checked_as("a.tlua", src, &base, FileSide::Shared);
    assert!(codes_of(&f, "implicit-any").is_empty(), "{f:?}");
    assert_eq!(codes_of(&f, "missing-return-type"), ["m", "r"], "{f:?}");
    let p = crate::parse_file(std::path::Path::new("a.tlua"), src);
    let n = names(&p, src);
    let config = base.for_file(&p, src);
    let ctx = Context { side: FileSide::Shared, config: &config, ..Context::default() };
    let fixes: Vec<Lint> = lint(&p, src, &n, &ctx).into_iter().filter(|l| l.code == "missing-return-type").collect();
    let fixed = apply_fixes(src, &fixes).0;
    assert!(fixed.contains("local function m(x: number): number?\n") && fixed.contains("local function r(...: number)\n"), "{fixed}");
    // The end of the body is reached only when nothing returns before it: a
    // loop may run no time, a `while true` may break.
    let ends = "local function two(): (integer, string)\n    return 1, 'a'\nend\nlocal function p(x: boolean)\n    if x then return two() end\nend\nlocal function q(t: number[])\n    for _, v in ipairs(t) do\n        return v\n    end\nend\nlocal function w(ready: boolean)\n    while true do\n        if ready then break end\n        return 1\n    end\nend\nlocal function e(x: boolean)\n    if x then return 1 end\n    error('no')\nend\nlocal function r(t: number[])\n    repeat\n        return t[1]\n    until true\nend\nlocal function rb(t: number[])\n    repeat\n        if #t == 0 then break end\n        return t[1]\n    until true\nend\nlocal function g(t: number[])\n    while true do\n        if #t == 0 then goto out end\n        return t[1]\n    end\n    ::out::\nend\nlocal function c(t: number[])\n    while true do\n        if #t == 0 then goto continue end\n        do return t[1] end\n        ::continue::\n    end\nend\nlocal function o(t: number[])\n    while true do\n        for _ = 1, 2 do\n            ::out::\n        end\n        if #t == 0 then goto out end\n        do return t[1] end\n    end\n    ::out::\nend\nprint(p, q, w, e, r, rb, g, c, o)\n";
    let p = crate::parse_file(std::path::Path::new("a.tlua"), ends);
    let n = names(&p, ends);
    let config = base.for_file(&p, ends);
    let ctx = Context { side: FileSide::Shared, config: &config, ..Context::default() };
    let fixes: Vec<Lint> = lint(&p, ends, &n, &ctx).into_iter().filter(|l| l.code == "missing-return-type").collect();
    let fixed = apply_fixes(ends, &fixes).0;
    for line in [
        "local function p(x: boolean): integer?, string?\n",
        "local function q(t: number[]): number?\n",
        "local function w(ready: boolean): integer?\n",
        "local function e(x: boolean): integer\n",
        "local function r(t: number[]): number\n",
        "local function rb(t: number[]): number?\n",
        "local function g(t: number[]): number?\n",
        "local function c(t: number[]): number\n",
        "local function o(t: number[]): number?\n",
    ] {
        assert!(fixed.contains(line), "{line}\n{fixed}");
    }
}

fn codes_of(f: &[(&'static str, String, Severity)], code: &str) -> Vec<String> {
    f.iter().filter(|(c, _, _)| *c == code).map(|(_, t, _)| t.clone()).collect()
}

#[test]
fn tlua_strict_profile() {
    let base = LintConfig::default();
    let src = "local n: integer = tonumber('1')\n";
    // `.tlua`: strict, the profile's codes are errors.
    let f = checked_as("a.tlua", src, &base, FileSide::Shared);
    assert!(f.iter().any(|(c, _, s)| *c == "assign-type-mismatch" && *s == Severity::Error), "{f:?}");
    // Off per file, per project, and never on `.lua`.
    let off = format!("---@tlua nostrict\n{src}");
    assert!(codes_of(&checked_as("a.tlua", &off, &base, FileSide::Shared), "assign-type-mismatch").is_empty());
    let project = LintConfig { tlua_nostrict: true, ..Default::default() };
    assert!(codes_of(&checked_as("a.tlua", src, &project, FileSide::Shared), "assign-type-mismatch").is_empty());
    let lua = "---@type integer\nlocal n = tonumber('1')\nlocal function f(x) return x end\n";
    let f = checked_as("a.lua", lua, &base, FileSide::Shared);
    assert!(codes_of(&f, "implicit-any").is_empty() && f.iter().all(|(_, _, s)| *s != Severity::Error), "{f:?}");
    // A code the project turns off stays off.
    let mut quiet = LintConfig::default();
    quiet.disable.insert("assign-type-mismatch".into());
    assert!(codes_of(&checked_as("a.tlua", src, &quiet, FileSide::Shared), "assign-type-mismatch").is_empty());
}

/// `.tlua`: an inline type documents its parameter or return, beside the
/// `---@param` lines a description keeps as comments.
#[test]
fn tlua_inline_types_complete_the_signature() {
    let mut base = LintConfig::default();
    base.severity.insert("incomplete-signature-doc".into(), Some(Severity::Warning));
    base.severity.insert("missing-global-doc".into(), Some(Severity::Warning));
    let src = "---@tlua nostrict\n---@param a number the first\nlocal function f(a, b: string): number, string?\n    return a, b\nend\n---@param a number the first\nlocal function g(a, b)\n    return a\nend\nlocal function h(n: number)\n    return n\nend\nprint(f(1, 'x'), g(1, 2), h(1), function(a, b: number) return a end)\nfunction G(): number\n    error('x')\nend\n";
    let f = checked_as("a.tlua", src, &base, FileSide::Shared);
    // A function with inline types and no `---` line is checked as a documented
    // one; a callback, which `.lua` cannot document, is not checked.
    assert_eq!(codes_of(&f, "incomplete-signature-doc"), ["b", "a", "n"], "{f:?}");
    // An inline return type is its comment.
    assert!(codes_of(&f, "missing-global-doc").is_empty(), "{f:?}");
}

/// `.tlua`: a function given as an argument checks its returns against its
/// own `): R`, as a `local function` does.
#[test]
fn tlua_callback_return_type_is_checked() {
    let src = "interface Page {\n    hasMore: boolean\n}\nlocal function reg(name: string, cb: fun(source: integer, raw: any): any) end\nreg('x', function(source: integer, raw: any): Page\n    return { hasMore = 1 }\nend)\n";
    let f = checked_as("a.tlua", src, &LintConfig::default(), FileSide::Shared);
    assert_eq!(codes_of(&f, "assign-type-mismatch"), ["hasMore"], "{f:?}");
}

/// `v as T` where neither fits the other is an error (TypeScript's 2352), a
/// constructor's entries each against `T`'s member; a literal outside a
/// literal union too, which TypeScript lets through. A missing field is not
/// (a cast may start a table filled later).
#[test]
fn tlua_cast_of_an_unrelated_value_is_an_error() {
    let src = "type Plan = 'premium'|'verified'
interface Meta { category: string, size: number }
local a = 5 as string
local b = 'nonee' as Plan
local c = { 'premium', 'verifed' } as Plan[]
local d = { phone = 5 } as table<string, string>
local e = { phone = { category = 'x', size = 'big' } } as table<string, Meta>
local s: string = tostring(a)
local ok1 = s as Plan
local ok2 = { category = 'x' } as Meta
local ok3 = nil as string?
local ok4 = {} as Meta
local ok5 = { 'premium' } as Plan[]
print(a, b, c, d, e, ok1, ok2, ok3, ok4, ok5)
";
    let f = checked_as("a.tlua", src, &LintConfig::default(), FileSide::Shared);
    assert_eq!(codes_of(&f, "cast-type-mismatch"), ["5", "'nonee'", "'verifed'", "5", "'big'"], "{f:?}");
}

/// A name declared both as a `---@class` and an `interface` in one file is
/// an interface: a value of another class with its fields fits it.
#[test]
fn tlua_class_and_interface_of_one_name_merge_as_an_interface() {
    let src = "---@class Item\n---@field name string\n\ninterface Item { price: number }\ninterface Other { name: string, price: number }\nlocal o: Other = { name = 'a', price = 1 }\nlocal i: Item = o\nprint(i)\n";
    let f = checked_as("a.tlua", src, &LintConfig::default(), FileSide::Shared);
    assert!(codes_of(&f, "assign-type-mismatch").is_empty(), "{f:?}");
}

/// `function M.a.b()` writes `b` on `M.a`, not `a` on `M`: `typeof M`
/// does not make `a` that function.
#[test]
fn tlua_typeof_skips_a_function_named_deeper() {
    let src = "local M = { n = 1 }\nfunction M.a.b(x: number): number return x end\ntype MT = typeof M\nlocal m: MT = M\nlocal q: string = m.a\nprint(q)\n";
    let f = checked_as("a.tlua", src, &LintConfig::default(), FileSide::Shared);
    assert!(codes_of(&f, "assign-type-mismatch").is_empty(), "{f:?}");
}

/// A map's value read by a name (`t.a`) is checked as `t["a"]` is.
#[test]
fn map_value_read_by_name_is_checked() {
    let src = "---@type table<string, number>\nlocal t = {}\nlocal a = t.a\n---@type string\nlocal b = t.b\n---@type string\nlocal c = t['c']\nprint(a, b, c)\n";
    let f = checked_as("a.lua", src, &LintConfig::default(), FileSide::Shared);
    assert_eq!(codes_of(&f, "assign-type-mismatch"), ["b", "c"], "{f:?}");
}

/// A field written with a cast (`M.list = {} as T`) takes only `T` later,
/// as one with a `---@type` above it does.
#[test]
fn tlua_field_typed_by_a_cast_checks_later_writes() {
    let src = "---@class Plans\nlocal Plans = {}\nPlans.list = {} as string[]\n---@type string[]\nPlans.tags = {}\nlocal function reset()\n    Plans.list = 5\n    Plans.tags = 5\nend\nreset()\n";
    let f = checked_as("a.tlua", src, &LintConfig::default(), FileSide::Shared);
    assert_eq!(codes_of(&f, "assign-type-mismatch"), ["Plans.list", "Plans.tags"], "{f:?}");
    // A read elsewhere keeps the declared type, the bad write left out.
    let src = "---@class Plans\nlocal Plans = {}\nPlans.list = {} as string[]\nAddEventHandler('x', function()\n    for _, p in ipairs(Plans.list) do\n        print(p)\n    end\nend)\nPlans.list = 5\n";
    let f = checked_as("a.tlua", src, &LintConfig::default(), FileSide::Server);
    assert!(codes_of(&f, "param-type-mismatch").is_empty(), "{f:?}");
    // `as const`: the literal it holds, as TypeScript gives it.
    let src = "---@class Plans\nlocal Plans = {}\nPlans.k = 1 as const\nlocal function reset()\n    Plans.k = 2\nend\nreset()\n";
    let f = checked_as("a.tlua", src, &LintConfig::default(), FileSide::Shared);
    assert_eq!(codes_of(&f, "assign-type-mismatch"), ["Plans.k"], "{f:?}");
}

#[test]
fn tlua_non_null_assertion() {
    let base = LintConfig::default();
    let src = "local function find(): string?\n    return nil\nend\nlocal a: string = find()\nlocal b: string = find()!\nlocal c = find()!:upper()\nlocal d = find():upper()\nprint(a, b, c, d)\n";
    let f = checked_as("a.tlua", src, &base, FileSide::Shared);
    // `x!` takes nil away, as `---@cast x -?` does: only `a` and `d` stay.
    assert_eq!(f.iter().filter(|(c, _, _)| *c == "assign-type-mismatch").count(), 1, "{f:?}");
    assert_eq!(codes_of(&f, "need-check-nil").len(), 1, "{f:?}");
}

#[test]
fn tlua_satisfies() {
    let base = LintConfig::default();
    let src = "interface Conf {\n    name: string\n    count: integer\n}\nlocal ok = { name = 'a', count = 1 } satisfies Conf\nlocal bad = { name = 'a', count = 'x' } satisfies Conf\nlocal short = { name = 'a' } satisfies Conf\nlocal n = 5 satisfies string\nlocal cb = function(c) return c.name end satisfies fun(c: Conf): string\nprint(ok.count, bad, short, n, cb)\n";
    let f = checked_as("a.tlua", src, &base, FileSide::Shared);
    assert_eq!(codes_of(&f, "assign-type-mismatch").len(), 2, "{f:?}");
    assert_eq!(codes_of(&f, "missing-fields").len(), 1, "{f:?}");
    // The callback's `c` is a `Conf`: no implicit any, no unknown field.
    assert!(codes_of(&f, "implicit-any").is_empty() && codes_of(&f, "undefined-field").is_empty(), "{f:?}");
}

#[test]
fn type_predicates() {
    let tlua = "---@tlua nostrict\ninterface Item {\n    name: string\n}\nlocal function isItem(v: any): v is Item\n    return type(v) == 'table'\nend\nlocal function second(a: any, v: string | integer): v is integer\n    return a ~= nil and math.type(v) == 'integer'\nend\nlocal function use(x: Item | string, y: string | integer)\n    if isItem(x) then\n        local n: integer = x.name\n        print(n)\n    else\n        local s: integer = x\n        print(s)\n    end\n    if second(1, y) then\n        local z: string = y\n        print(z)\n    end\nend\nprint(use)\n";
    // `string` in both branches of `x`, `integer` for `y`: each narrowed.
    let p = crate::parse_file(std::path::Path::new("a.tlua"), tlua);
    let base = LintConfig::default();
    let config = base.for_file(&p, tlua);
    let ctx = Context { side: FileSide::Shared, config: &config, ..Context::default() };
    let got: Vec<String> = lint(&p, tlua, &names(&p, tlua), &ctx).into_iter().filter(|d| d.code == "assign-type-mismatch").map(|d| d.message).collect();
    assert_eq!(got, ["Cannot assign `string` to `integer`.", "Cannot assign `string` to `integer`.", "Cannot assign `integer` to `string`."]);
    // `asserts v is T`: the argument after the call; no return needed.
    let asserts = "---@tlua nostrict\ninterface Item {\n    name: string\n}\nlocal function assertItem(v: any): asserts v is Item\n    if type(v) ~= 'table' then error('no') end\nend\nlocal function use(x: Item | string)\n    assertItem(x)\n    local n: integer = x.name\n    print(n)\nend\nprint(use)\n";
    let f = checked_as("a.tlua", asserts, &LintConfig::default(), FileSide::Shared);
    assert_eq!(codes_of(&f, "assign-type-mismatch"), ["n: integer"], "{f:?}");
    assert!(codes_of(&f, "missing-return").is_empty(), "{f:?}");
    // EmmyLua's `TypeGuard<T>`, of the first parameter.
    let lua = codes("---@class Car\n---@field speed number\n\n---@param v any\n---@return TypeGuard<Car>\nlocal function isCar(v)\n    return type(v) == 'table'\nend\n---@param x Car|string\nlocal function drive(x)\n    if isCar(x) then\n        ---@type string\n        local s = x.speed\n        print(s)\n    end\nend\nprint(drive)\n");
    assert_eq!(only(&lua, "assign-type-mismatch"), ["s"]);
    // `v is T` takes `T` away in the false branch, as TypeScript does.
    let tlua = "---@tlua nostrict\nlocal function isA(v: any): v is 'a'\n    return v == 'a'\nend\nlocal function f(x: 'a' | 'b')\n    if not isA(x) then\n        local t: 'b' = x\n        print(t)\n    end\nend\nprint(f)\n";
    let f = checked_as("a.tlua", tlua, &LintConfig::default(), FileSide::Shared);
    assert!(codes_of(&f, "assign-type-mismatch").is_empty(), "{f:?}");
    assert!(only(&lua, "undefined-doc-name").is_empty());
}

#[test]
fn typeof_types() {
    let tlua = "---@tlua nostrict\nlocal Defaults = { name = 'shop', price = 5, sub = { deep = true } }\nConfig = { radius = 2.5 }\nlocal function apply(c: typeof Defaults)\n    local n: boolean = c.price\n    print(n)\nend\nlocal s: typeof Defaults.sub = { deep = 1 }\nlocal g: typeof Config = { radius = 'far' }\nprint(apply, s, g)\n";
    let f = checked_as("a.tlua", tlua, &LintConfig::default(), FileSide::Shared);
    assert_eq!(codes_of(&f, "assign-type-mismatch").len(), 3, "{f:?}");
    // Read by the type: not unused.
    assert!(codes_of(&f, "unused-local").is_empty(), "{f:?}");
    let lua = codes("local Shop = { open = true, slots = 4 }\n---@param s typeof Shop\nlocal function f(s)\n    ---@type string\n    local x = s.slots\n    print(x)\nend\nprint(f)\n");
    assert_eq!(only(&lua, "assign-type-mismatch"), ["x"]);
    assert!(only(&lua, "undefined-doc-name").is_empty() && only(&lua, "unused-local").is_empty());
}

#[test]
fn never_and_void() {
    // What an exhaustive check leaves is `never`; a member it misses is not.
    let tlua = "---@tlua nostrict\nlocal function all(v: 'a' | 'b'): number\n    if v == 'a' then return 1 elseif v == 'b' then return 2 end\n    local n: never = v\n    return n\nend\nlocal function some(v: 'a' | 'b'): number\n    if v == 'a' then return 1 end\n    local n: never = v\n    return n\nend\nlocal function fail(msg: string): never\n    error(msg)\nend\nlocal function done(): void\n    return 1\nend\nlocal x: string = fail('x')\nprint(all, some, done, x)\n";
    let f = checked_as("a.tlua", tlua, &LintConfig::default(), FileSide::Shared);
    assert_eq!(codes_of(&f, "assign-type-mismatch").len(), 1, "{f:?}");
    assert_eq!(codes_of(&f, "return-type-mismatch").len(), 1, "{f:?}");
}

#[test]
fn as_const() {
    // A literal, readonly shape: the `keyof typeof` enum of TypeScript.
    let tlua = "---@tlua nostrict\nlocal Kinds = { car = 'car', boat = 'boat' } as const\nlocal k: typeof Kinds.car = 'bike'\nlocal all: (typeof Kinds)[keyof typeof Kinds] = 'plane'\nlocal ok: (typeof Kinds)[keyof typeof Kinds] = 'boat'\nKinds.car = 'x'\nlocal Pair = { 1, 'a' } as const\nlocal p: typeof Pair = { 1, 'b' }\nprint(k, all, ok, p)\n";
    let f = checked_as("a.tlua", tlua, &LintConfig::default(), FileSide::Shared);
    assert_eq!(codes_of(&f, "assign-type-mismatch").len(), 3, "{f:?}");
    assert_eq!(codes_of(&f, "type/readonly-write").len(), 1, "{f:?}");
    assert!(codes_of(&f, "undefined-doc-name").is_empty(), "{f:?}");
    let lua = codes("local Modes = { fast = 1, slow = 2 } --[[@as const]]\n---@type typeof Modes.fast\nlocal m = 3\nModes.slow = 5\nprint(m)\n");
    assert_eq!(only(&lua, "assign-type-mismatch"), ["m"]);
    assert_eq!(only(&lua, "type/readonly-write"), ["Modes.slow"]);
}

#[test]
fn readonly_fields() {
    let tlua = "interface Account {\n    readonly id: integer\n    balance: number\n}\nlocal Account = {}\nAccount.__index = Account\nfunction Account.new(id: integer): Account\n    local self = setmetatable({}, Account) as Account\n    self.id = id\n    self.balance = 0\n    return self\nend\nfunction Account.make(id: integer): Account\n    local self: Account = setmetatable({}, Account)\n    self.id = id\n    return self\nend\nlocal a = Account.new(1)\na.balance = 5\na.id = 2\nlocal p: { readonly x: number, y: number } = { x = 1, y = 2 }\np.x = 3\np.y = 4\nlocal cfg: { readonly: boolean } = { readonly = true }\ncfg.readonly = false\nprint(a, p, cfg)\n";
    let f = checked_as("a.tlua", tlua, &LintConfig::default(), FileSide::Shared);
    // The constructors fill `id` (typed or not); `a.id` and `p.x` are
    // writes, errors under the strict profile.
    let ro: Vec<_> = f.iter().filter(|(c, _, _)| *c == "type/readonly-write").collect();
    assert_eq!(ro.len(), 2, "{f:?}");
    assert!(ro.iter().all(|(_, _, s)| *s == Severity::Error), "{f:?}");
    let lua = codes("---@class Item\n---@field count integer\n\n---@param it Readonly<Item>\nlocal function use(it)\n    it.count = 1\nend\n---@type { readonly id: integer, n: integer }\nlocal t = { id = 1, n = 1 }\nt.id = 2\nt.n = 2\nprint(use, t)\n");
    assert_eq!(only(&lua, "type/readonly-write"), ["it.count", "t.id"]);
}

#[test]
fn tlua_implicit_any() {
    let base = LintConfig::default();
    let src = r#"local function f(x, _, ...) return x end
---@param y integer
local function g(y) return y end
local function h(z: any) return z end
AddEventHandler('onResourceStop', function(res) end)
AddEventHandler('my:event', function(a) end)
RegisterNetEvent('my:net', function(b) end)
RegisterNUICallback('ui', function(body, cb) end)
local t = setmetatable({}, { __index = function(o, k) return rawget(o, k) end })
local function r(...: string) return ... end
local function u(_: any, ...: any) end
---@param ... number
local function v(...) end
---@type fun(_, ...)
local w = function(_, ...) end
"#;
    let f = checked_as("a.tlua", src, &base, FileSide::Client);
    // The event names no type: what arrives is typed by hand. `_` and `...`
    // are parameters too (TypeScript's 7006 and 7019); a `fun(...)` type
    // gives an untyped `...` nothing, as a native's callback does.
    assert_eq!(codes_of(&f, "implicit-any"), ["x", "_", "...", "a", "b", "..."], "{f:?}");
}

#[test]
fn tlua_context_types_callbacks() {
    let base = LintConfig::default();
    let src = r#"interface Foo { n: integer }
local xs: Foo[] = {}
table.sort(xs, function(a, b)
    local s: string = a.n
    return a.n < b.n
end)
AddEventHandler('onResourceStop', function(res)
    local n: integer = res
end)
lib.callback.register('cb', function(source, id: number)
    local s: string = source
end)
"#;
    let f = checked_as("a.tlua", src, &base, FileSide::Server);
    // `a` is a `Foo`, `res` a string, `source` an integer.
    assert_eq!(codes_of(&f, "assign-type-mismatch"), ["s: string", "n: integer", "s: string"], "{f:?}");
    assert!(codes_of(&f, "implicit-any").is_empty(), "{f:?}");
    // On the client the handler takes only what the server sends.
    let f = checked_as("a.tlua", "lib.callback.register('cb', function(v) end)\n", &base, FileSide::Client);
    assert_eq!(codes_of(&f, "implicit-any"), ["v"], "{f:?}");
}

#[test]
fn tlua_library_types_a_callback_given_by_name() {
    // A local function given by name to a library function (`table.sort`)
    // or a system's (`lib.callback.register`) takes the callback type as
    // one written in place does.
    let src = r#"interface Foo { n: integer }
local xs: Foo[] = {}
local function less(a, b)
    local s: string = a.n
    return a.n < b.n
end
table.sort(xs, less)
local function onStop(res)
    local n: integer = res
end
AddEventHandler('onResourceStop', onStop)
local function handle(source, id: number)
    local s: string = source
end
lib.callback.register('cb', handle)
"#;
    let f = checked_as("a.tlua", src, &LintConfig::default(), FileSide::Server);
    assert!(codes_of(&f, "implicit-any").is_empty() && codes_of(&f, "missing-return-type").is_empty(), "{f:?}");
    assert_eq!(codes_of(&f, "assign-type-mismatch"), ["s: string", "n: integer", "s: string"], "{f:?}");
}

#[test]
fn tlua_method_member_types_a_callback() {
    // `obj:m(cb)` on a value of an interface whose member is a `fun(self, ...)`
    // and whose methods are written in another file: the member types `cb`
    // past the object, as `obj.m(obj, cb)` does.
    let src = r#"interface Mgr { track: fun(self: Mgr, key: string, onChange?: fun(veh: integer, value: any)) }
local m = {} as Mgr
m:track("a", function(veh, value)
    local s: string = veh
    print(value)
end)
"#;
    let f = checked_as("a.tlua", src, &LintConfig::default(), FileSide::Client);
    assert!(codes_of(&f, "implicit-any").is_empty(), "{f:?}");
    assert_eq!(codes_of(&f, "assign-type-mismatch"), ["s: string"], "{f:?}");
}

#[test]
fn field_param_doc_wins_over_the_class() {
    let src = r#"---@class Base
---@class Sub : Base
---@field extra integer
---@class Handler
---@field hud? fun(st: Base): string[]
---@field go fun(st: Base)

---@type Handler
local h = {
    ---@param st Sub
    hud = function(st) return { tostring(st.extra) } end,
    ---@param st Sub
    go = function(st) return st.extra end,
}
"#;
    let f = codes(src);
    assert!(only(&f, "undefined-field").is_empty(), "{f:?}");
}

#[test]
fn exported_locals_are_used() {
    // An export is for the importers: not unused in its own module.
    // Only the names the `export` statement declares: a parameter or loop
    // variable inside an exported function is still unused.
    let src = "export local Db = {}\nfunction Db.save() end\nexport function double(n: integer): integer return n * 2 end\nlocal kept = {}\nfunction kept.f() end\nexport function g(unused: integer) for i = 1, 2 do print(1) end end\nexport local h = function(b: integer) end\n";
    let f = checked_as("a.tlua", src, &LintConfig::default(), FileSide::Server);
    assert_eq!(codes_of(&f, "unused-local"), ["kept", "kept", "unused", "i", "b"], "{f:?}");
    assert!(codes_of(&f, "unused-function").is_empty(), "{f:?}");
}

#[test]
fn method_overload_of_the_file_picks_the_return() {
    // `reg:get(1, 'special')` on a `function Reg:get()` of this file with an
    // `---@overload fun(self: Reg, id, kind: 'special'): Special?`.
    let src = "---@class Base\n---@class Special : Base\n\n---@class Reg\nlocal Reg = {}\n\n---@overload fun(self: Reg, id: number, kind: 'special'): Special?\n---@param id number\n---@param kind? string\n---@return Base?\nfunction Reg:get(id, kind) return nil end\n\n---@param s Special\nlocal function use(s) return s end\n\nlocal function f()\n    local a = Reg:get(1, 'special')\n    if a then use(a) end\n    local b = Reg:get(1, 'other')\n    if b then use(b) end\nend\nreturn f\n";
    let mut config = LintConfig { strict: true, ..LintConfig::default() };
    config.make_strict(false);
    let f = checked_as("a.lua", src, &config, FileSide::Shared);
    assert_eq!(codes_of(&f, "param-type-mismatch"), ["b"], "{f:?}");
}

#[test]
fn table_built_in_steps_fits_a_class() {
    // A local table given to a class parameter is checked with the fields
    // its function writes by name after the constructor, before the call.
    let src = "---@class Entry\n---@field id number\n---@field name string\n\n---@param e Entry\nlocal function use(e) return e.id end\n\nlocal function a()\n    local ea = { name = 'x' }\n    ea.id = 5\n    use(ea)\nend\n\nlocal function b()\n    local eb = { name = 'x' }\n    use(eb)\n    eb.id = 5\nend\n\nlocal function c()\n    local ec = { name = 'x' }\n    ec.id = 'five'\n    use(ec)\nend\n\nlocal function d()\n    local ed = { name = 'x' }\n    local function later() ed.id = 5 end\n    later()\n    use(ed)\nend\n\nlocal function e(ok)\n    local ee = { name = 'x' }\n    if ok then ee.id = 5 end\n    use(ee)\nend\n\nlocal function g(ok)\n    local eg = { name = 'x' }\n    if ok then eg.id = 5 else use(eg) end\nend\n\nlocal function h(ok)\n    local eh = { name = 'x' }\n    eh.id = 5\n    if ok then use(eh) end\nend\n\nlocal function i()\n    local ei = { name = 'x' }\n    do ei.id = 5 end\n    use(ei)\nend\n\nlocal function j()\n    local ej = { name = 'x' }\n    repeat ej.id = 5 until use(ej)\nend\n\nlocal function k(skip)\n    local ek = { name = 'x' }\n    repeat\n        if skip then goto continue end\n        ek.id = 5\n        ::continue::\n    until use(ek)\nend\n\nlocal function l(list)\n    local el = { name = 'x' }\n    for _, v in ipairs(list) do\n        if not v then goto continue end\n        print(v)\n        ::continue::\n    end\n    el.id = 5\n    use(el)\nend\n\nlocal function m()\n    local em = { name = 'x' }\n    local f = function(list) for _, v in ipairs(list) do if not v then goto skip end ::skip:: end end\n    em.id = 5\n    use(em)\n    return f\nend\n\nlocal function n(list)\n    local en = { name = 'x' }\n    for _, v in ipairs(list) do\n        if not v then goto continue end\n        ::continue::\n    end\n    en.id = 5\n    for _, v in ipairs(list) do\n        if not v then goto continue end\n        ::continue::\n    end\n    use(en)\nend\nreturn a, b, c, d, e, g, h, i, j, k, l, m, n\n";
    let mut config = LintConfig { strict: true, ..LintConfig::default() };
    config.make_strict(false);
    let f = checked_as("a.lua", src, &config, FileSide::Shared);
    // `b` writes it after the call, `c` a string, `d` in another function, `e`
    // in a branch that may not run, `g` in another branch; `h` before a branch,
    // `i` in a `do` block and `j` in a `repeat` body before its `until` fit; in
    // `k` a `goto` may skip the write; in `l` the `goto` lands before the
    // write, in `m` it is in another function, in `n` it goes to its own
    // loop's label (another loop after the write has one of the same name),
    // so they fit.
    assert_eq!(codes_of(&f, "param-type-mismatch"), ["eb", "ec", "ed", "ee", "eg", "ek"], "{f:?}");
}

#[test]
fn exported_function_returns_in_its_own_module() {
    // `export function f(): T` called in its own module returns `T`, as a
    // `local function` does.
    let src = "export function get(name: string): integer return #name end\nlocal function use()\n    local n: string = get('x')\n    return n\nend\nuse()\n";
    let mut config = LintConfig { strict: true, ..LintConfig::default() };
    config.make_strict(false);
    let f = checked_as("a.tlua", src, &config, FileSide::Shared);
    assert_eq!(codes_of(&f, "assign-type-mismatch"), ["n: string"], "{f:?}");
    assert!(codes_of(&f, "no-unknown").is_empty(), "{f:?}");
}

#[test]
fn tlua_local_lists() {
    let src = "local a: string, b, c: number = 'x', 1, 2\nlocal f: fun(): string, Item = print, 1\nlocal g: (fun(): string, number) = print\nlocal h: fun(): string, count = print, 1\nlocal i: string, j: number = 'x', 1\nprint(a, b, c, f, Item, g, h, count, i, j)\n";
    let f = checked_as("a.tlua", src, &LintConfig::default(), FileSide::Shared);
    // The type after an untyped local; a capitalised local after a `fun`
    // type (a lower-case one is a plain second local); parentheses and
    // fully typed lists are fine.
    assert_eq!(codes_of(&f, "typed-after-untyped"), [": number"], "{f:?}");
    assert_eq!(codes_of(&f, "fun-return-local"), ["Item"], "{f:?}");
    // `.lua` has no inline types.
    assert!(codes_of(&checked_as("a.lua", "local a, B = 1, 2\nprint(a, B)\n", &LintConfig::default(), FileSide::Shared), "fun-return-local").is_empty());
}

#[test]
fn typed_callback_argument_against_its_parameter() {
    let src = r#"interface Foo { n: integer }
local xs: Foo[] = {}
table.sort(xs, function(a: string, b: string): boolean return a < b end)
table.sort(xs, function(a: Foo, b: Foo): boolean return a.n < b.n end)
---@generic Item
---@param list Item[]
---@param each fun(item: Item): boolean
local function every(list, each) for _, v in ipairs(list) do if not each(v) then return false end end return true end
every(xs, function(item: Foo): boolean return item.n > 0 end)
every(xs, function(item: string): boolean return item ~= '' end)
"#;
    let f = checked_as("a.tlua", src, &LintConfig::default(), FileSide::Shared);
    // An inline callback that takes what the call passes is fine; one that does
    // not is a wrong argument, as a named function there is.
    assert_eq!(codes_of(&f, "param-type-mismatch"), ["function", "function"], "{f:?}");
    assert!(codes_of(&f, "assign-type-mismatch").is_empty(), "{f:?}");
}

#[test]
fn function_signature_against_its_target() {
    let src = r#"interface Shop { buy: fun(self: Shop, name: string): boolean }
local Shop = {} as Shop
function Shop:buy(name: integer): boolean return name > 0 end
function Shop.buy(self, name: string): string return name end
Shop.buy = function(self, n: integer): boolean return n > 0 end
local a: Shop = { buy = function(self, n: string): string return n end }
local f: fun(a: string): boolean = function(a: integer): boolean return a > 0 end
local k: fun(a: string) = function(a: string, b: integer) print(a, b) end
function Shop:buy(name: string): boolean return name ~= '' end
function Shop:buy(name: string | integer): boolean return name ~= '' end
function Shop:buy(): boolean return true end
function Shop:buy(name?: string): boolean return name ~= nil end
local g: fun(a: string, ...: any) = function(a: string, b: integer) print(a, b) end
local h: fun(a: string) = function(a: string, b?: integer) print(a, b) end
print(a, f, k, g, h)
"#;
    let base = LintConfig::default();
    let f = checked_as("a.tlua", src, &base, FileSide::Shared);
    // Wrong parameter, wrong return, a parameter the target never passes;
    // fewer parameters, a wider or optional one, `...` in the target are fine.
    assert_eq!(codes_of(&f, "assign-type-mismatch"), ["Shop:buy", "Shop.buy", "function", "function", "function", "function"], "{f:?}");
    // `.lua`: LuaLS checks none of them; with `cfx.strict` they are checked,
    // `x?: T` taking the `T?` its field passes.
    let lua = r#"---@class Lang
---@field t fun(self: Lang, key: string, subs: table<string, any>?): string
local Lang = {}
---@param key integer
---@param subs? table<string, any>
---@return string
function Lang:t(key, subs) return tostring(key) .. tostring(subs) end
---@param key string
---@param subs? table<string, any>
---@return string
function Lang:t(key, subs) return key .. tostring(subs) end
"#;
    assert!(codes_of(&checked_as("a.lua", lua, &base, FileSide::Shared), "assign-type-mismatch").is_empty());
    let strict = LintConfig { strict: true, ..Default::default() };
    assert_eq!(codes_of(&checked_as("a.lua", lua, &strict, FileSide::Shared), "assign-type-mismatch"), ["Lang:t"]);
}

#[test]
fn field_written_with_a_function_types_its_parameters() {
    // LuaLS types `n` and `self` from the field's `fun`.
    let src = r#"---@class Shop3
---@field buy fun(self: Shop3, name: string): boolean
local Shop3 = {}
Shop3.buy = function(self, n)
    ---@type integer
    local x = n
    ---@type integer
    local y = self
    return x > 0 and y > 0
end
"#;
    let f = checked_as("a.lua", src, &LintConfig::default(), FileSide::Shared);
    assert_eq!(codes_of(&f, "assign-type-mismatch"), ["x", "y"], "{f:?}");
}

#[test]
fn context_typed_parameter_reassigned() {
    let src = r#"---@param handler fun(source: integer, args: string[])
local function reg(handler) end
reg(function(source, args)
    args = table.concat(args, ' ')
end)
"#;
    // LuaLS: the parameter takes any value, with `cfx.strict` too; `.tlua` holds it to `string[]`.
    let base = LintConfig::default();
    assert!(codes_of(&checked_as("a.lua", src, &base, FileSide::Shared), "cast-local-type").is_empty());
    let strict = LintConfig { strict: true, ..Default::default() };
    assert!(codes_of(&checked_as("a.lua", src, &strict, FileSide::Shared), "cast-local-type").is_empty());
    assert_eq!(codes_of(&checked_as("a.tlua", src, &base, FileSide::Shared), "cast-local-type"), ["args"]);
}

#[test]
fn receiver_binds_an_inherited_generic() {
    // `function B.make(class)` called as `S:make()` on a subclass: `T` is `Sub`.
    let src = r#"---@class Base
local B = {}
---@generic T
---@param class T | Base
---@return T
function B.make(class) return class end
---@class Sub : Base
local S = {}
---@type integer
local r = S:make()
---@type integer
local q = B.make(S)
"#;
    assert_eq!(only(&codes(src), "assign-type-mismatch"), ["r", "q"]);
}

/// A field read's mismatch message shows the field's type without nil and
/// `false`: `boolean`, where LuaLS 3.19.2 shows `true`.
#[test]
fn field_read_mismatch_shows_boolean() {
    let src = "---@class F\n---@field a boolean\n---@field b boolean?\n\n---@param s string\nlocal function f(s) return s end\n\n---@type F\nlocal x = { a = false }\n---@type string\nlocal p = x.a\n---@type string\nlocal q = x.b\nprint(p, q, f(x.a))\n";
    let p = parse(src);
    let n = names(&p, src);
    let got: Vec<String> = lint(&p, src, &n, &Context::default()).into_iter().filter(|d| d.code.ends_with("type-mismatch")).map(|d| d.message).collect();
    assert_eq!(got.len(), 3, "{got:?}");
    assert!(got.iter().all(|m| m.contains("`boolean`") && !m.contains("`true`")), "{got:?}");
}

/// G8: a field read after a write in the same block holds that write's value
/// (and those between them), not every value the file writes to it.
#[test]
fn field_read_after_a_write_in_its_block() {
    let src = "---@param n integer?\nlocal function f(n) return n end\n\n---@param d any\n---@param k string\nlocal function g(d, k)\n    if k == 'a' then d.v = true end\n    if k == 'b' then\n        d.v = tonumber(d.v)\n        f(d.v)\n    end\n    d.w = 1\n    if k == 'c' then d.w = true end\n    f(d.w)\nend\nreturn g\n";
    let found: Vec<(&str, String)> = codes(src).into_iter().filter(|(c, _)| *c == "param-type-mismatch").collect();
    // `d.v` is `number?` there; `d.w` may still be `true`.
    assert_eq!(found, [("param-type-mismatch", "d.w".to_string())]);
}

/// A call between the write and the read may set the field when other code
/// holds the table: a closure that writes it, a global or a field set to it.
/// A table no other code reaches keeps the write across a call.
#[test]
fn field_read_after_a_call_that_may_set_it() {
    let head = "---@class Box\n---@field v integer|string\n\n---@param n integer\nlocal function need(n) return n end\nlocal function other() end\n";
    let found = |body: &str| -> Vec<String> {
        codes(&format!("{head}{body}")).into_iter().filter(|(c, _)| *c == "param-type-mismatch").map(|(_, t)| t).collect()
    };
    // No other code reaches it: the write holds.
    assert_eq!(found("---@type Box\nlocal t = {}\nt.v = 1\nother()\nneed(t.v)\n"), Vec::<String>::new());
    // A closure that writes it: the call may have.
    assert_eq!(found("---@type Box\nlocal t = {}\nlocal function reset() t.v = 'x' end\nt.v = 1\nreset()\nneed(t.v)\n"), ["t.v"]);
    // One that only reads it changes nothing.
    assert_eq!(found("---@type Box\nlocal t = {}\nlocal function show() print(t.v) end\nt.v = 1\nshow()\nneed(t.v)\n"), Vec::<String>::new());
    // Stored in a global: any call may reach it.
    assert_eq!(found("---@type Box\nlocal t = {}\nShared = t\nt.v = 1\nother()\nneed(t.v)\n"), ["t.v"]);
    // The write after its own call still gives its value.
    assert_eq!(found("---@type Box\nlocal t = {}\nShared = t\nt.v = 1 + need(1)\nneed(t.v)\n"), Vec::<String>::new());
}

#[test]
fn parent_fields_overloads_and_list_generics_are_checked() {
    // LuaLS: a field of a parent class read through a child keeps its type,
    // a list constructor binds `T[]`, and an argument an `---@overload` takes
    // is no mismatch.
    let f = codes(
        "---@class Base\n---@field id integer\n\n---@class Item: Base\n---@field name string\n\n---@type Item\nlocal i = { id = 1, name = 'x' }\n---@type string\nlocal p1 = i.id\n---@param it Item\nlocal function rd(it)\n    ---@type string\n    local p2 = it.id\n    return p2\nend\n---@generic T\n---@param list T[]\n---@return T\nlocal function first(list) return list[1] end\n---@type integer\nlocal g1 = first({ 'a' })\n---@type string\nlocal g2 = first({ 'a' })\n---@overload fun(a: string): string\n---@param a integer\n---@return integer\nlocal function f(a) return a end\nprint(p1, rd, g1, g2, f('x'), f(true))\n",
    );
    assert_eq!(only(&f, "assign-type-mismatch"), ["p1", "p2", "g1"]);
    assert_eq!(only(&f, "param-type-mismatch"), ["true"]);
}

#[test]
fn calls_through_a_typed_function_value_are_checked() {
    // LuaLS: a parameter typed `fun(...)` and a local `---@type fun(...)` with
    // an untyped function value check their arguments; an optional parameter
    // shows as such.
    let f = codes(
        "---@param cb fun(reply?: boolean)\nlocal function run(cb)\n    cb('no')\n    cb(true)\nend\n---@type fun(x: integer)\nlocal g = function(x) print(x) end\ng('s')\ng(1)\nprint(run)\n",
    );
    assert_eq!(only(&f, "param-type-mismatch"), ["'no'", "'s'"]);
}

#[test]
fn type_operators_and_utility_types() {
    // What each stands for: a field's type, a union of names, a merged shape,
    // a table shape, a filtered union, a function's first return.
    let f = codes(
        "---@class Item\n---@field name string\n---@field count integer\n\n---@param p Partial<Item>\nlocal function f(p)\n    ---@type boolean\n    local p1 = p.count\n    print(p1)\nend\n---@type keyof Item\nlocal k1 = 'nmae'\n---@type keyof Item\nlocal k2 = 'name'\n---@type Item['count']\nlocal i1 = 'x'\n---@type Item & { extra: boolean }\nlocal a1 = { name = 'a', count = 1, extra = 1 }\n---@type Record<'a'|'b', number>\nlocal r1 = { a = 1, b = 'x' }\n---@type Exclude<'a'|'b', 'a'>\nlocal e1 = 'a'\n---@type ReturnType<fun(): integer>\nlocal t1 = 'x'\nprint(f, k1, k2, i1, a1, r1, e1, t1)\n",
    );
    assert_eq!(only(&f, "assign-type-mismatch"), ["p1", "k1", "i1", "extra", "b", "e1", "t1"]);
    assert!(only(&f, "undefined-doc-name").is_empty());
}

#[test]
fn tlua_type_operators_match_doc_types() {
    // The `.tlua` spellings give the same findings, at the same values.
    let src = "---@tlua nostrict\ninterface Item {\n    name: string\n    count: integer\n}\nlocal function f(p: Partial<Item>)\n    local p1: boolean = p.count\n    print(p1)\nend\nlocal k1: keyof Item = 'nmae'\nlocal k2: keyof Item = 'name'\nlocal i1: Item['count'] = 'x'\nlocal a1: Item & { extra: boolean } = { name = 'a', count = 1, extra = 1 }\nlocal r1: Record<'a' | 'b', number> = { a = 1, b = 'x' }\nlocal e1: Exclude<'a' | 'b', 'a'> = 'a'\nlocal t1: ReturnType<fun(): integer> = 'x'\nprint(f, k1, k2, i1, a1, r1, e1, t1)\n";
    let f = checked_as("a.tlua", src, &LintConfig::default(), FileSide::Shared);
    let at = |code: &str| f.iter().filter(|(c, _, _)| *c == code).count();
    assert_eq!(at("assign-type-mismatch"), 7, "{f:?}");
    assert_eq!(at("undefined-doc-name"), 0, "{f:?}");
}

#[test]
fn typeof_cycles_end() {
    // A doc `typeof` of the local it types, and two locals naming each other.
    let f = codes("---@type typeof x\nlocal x = {}\nprint(x.y)\n---@type typeof b\nlocal a = {}\n---@type typeof a\nlocal b = {}\nprint(a.z, b.z)\n");
    assert!(only(&f, "undefined-field").is_empty(), "{f:?}");
    let tlua = "---@tlua nostrict\n---@type typeof Cfg\nlocal Cfg = { a = 1 }\nlocal y: typeof Cfg = { a = 2 }\nprint(Cfg, y)\n";
    let f = checked_as("a.tlua", tlua, &LintConfig::default(), FileSide::Shared);
    assert!(codes_of(&f, "assign-type-mismatch").is_empty(), "{f:?}");
}

#[test]
fn erased_wrappers_pass_every_value() {
    // `f()!`, `f() satisfies T`: the build writes `f()`, every value goes on.
    let tlua = "---@tlua nostrict\nlocal function f(): string?, integer\n    return 'a', 1\nend\nlocal a, b = f()!\nlocal function h(x: string, y: integer) print(x, y) end\nh(f()!)\nlocal function r(): string, integer\n    return f()!\nend\nprint(a, b, r)\n";
    let f = checked_as("a.tlua", tlua, &LintConfig::default(), FileSide::Shared);
    for code in ["unbalanced-assignments", "missing-parameter", "missing-return-value"] {
        assert!(codes_of(&f, code).is_empty(), "{code}: {f:?}");
    }
    // The wrapper types the first value; the others keep the call's types.
    let typed = "---@tlua nostrict\nlocal function f(): string?, integer\n    return 'a', 1\nend\nlocal function t(x: string, y: integer) print(x, y) end\nlocal a, b = f()!\nlocal c, d = f() satisfies string?\nlocal e, g = f() as string\nt(a, b)\nt(e, d)\nt(e, g)\nt(f()!)\nt(f() as string)\nlocal function u(y: string) print(y) end\nu(b)\nprint(c)\nlocal function it(): (fun(): integer) return function() return 1 end end\nfor q in it() as any do u(q) end\nfor q in it()! do u(q) end\n";
    let f = checked_as("a.tlua", typed, &LintConfig::default(), FileSide::Shared);
    // `u(b)` and the `!` loop; `as any` gives the iterator its own type.
    assert_eq!(codes_of(&f, "param-type-mismatch").len(), 2, "{f:?}");
    // Assigned: `!` and `satisfies` keep the call's type (`!` without `nil`).
    let assigned = "local function g(): integer return 1 end\nlocal function m(): string? return nil end\nlocal a: string = g()!\nlocal b: string = g() satisfies integer\nlocal c: string = m()!\nprint(a, b, c)\n";
    let f = checked_as("a.tlua", assigned, &LintConfig::default(), FileSide::Shared);
    assert_eq!(codes_of(&f, "assign-type-mismatch").len(), 2, "{f:?}");
}

#[test]
fn void_function_types_take_any_return() {
    // TypeScript: a `void` function type takes a function returning a value;
    // a function declared `void` itself may not return one.
    let f = codes("---@param cb fun(): void\nlocal function run(cb) cb() end\n---@return boolean\nlocal function rb() return true end\nrun(rb)\n---@type fun(a: integer): void\nlocal f2 = function(a) return a end\n---@return void\nlocal function own() return 1 end\nprint(f2, own)\n");
    assert!(only(&f, "param-type-mismatch").is_empty(), "{f:?}");
    assert_eq!(only(&f, "return-type-mismatch"), ["1"], "{f:?}");
}

#[test]
fn typeof_a_function_is_its_signature() {
    let tlua = "---@tlua nostrict\nlocal function rt(): integer return 1 end\nlocal rt2 = function(): integer return 1 end\nfunction Grt(): integer return 1 end\nlocal a: ReturnType<typeof rt> = 'x'\nlocal b: ReturnType<typeof rt2> = 'x'\nlocal c: ReturnType<typeof Grt> = 'x'\nlocal d: ReturnType<typeof rt> = 2\nprint(a, b, c, d)\n";
    let f = checked_as("a.tlua", tlua, &LintConfig::default(), FileSide::Shared);
    assert_eq!(codes_of(&f, "assign-type-mismatch").len(), 3, "{f:?}");
    // Read only by `typeof`: used.
    let lua = codes("---@return integer\nlocal function rt() return 1 end\n---@type ReturnType<typeof rt>\nlocal a = 2\nprint(a)\n");
    assert!(only(&lua, "unused-local").is_empty() && only(&lua, "unused-function").is_empty(), "{lua:?}");
    // A plain comment is not a type: its `typeof` reads nothing.
    let plain = codes("-- port of: typeof data === 'object'\nlocal data = 1\n");
    assert_eq!(only(&plain, "unused-local"), ["data"], "{plain:?}");
}

#[test]
fn nil_declarations_and_method_overloads() {
    // LuaLS `canCastType`: a declaration that is only `nil` takes any value.
    let f = codes("---@param x nil\nlocal function f(x) print(x) end\nf('a')\n");
    assert!(only(&f, "param-type-mismatch").is_empty(), "{f:?}");
    // A `:` call passes the object as an overload's `self`.
    let m = codes("local M = {}\n---@overload fun(self: table, a: string): string\n---@param a integer\n---@return integer\nfunction M:get(a) return a end\nprint(M:get('x'), M:get(true))\n");
    assert_eq!(only(&m, "param-type-mismatch"), ["true"], "{m:?}");
}

#[test]
fn typed_local_given_an_empty_table_keeps_its_type() {
    // `---@type Sh[]?` then `shares = {}`: the declared array, as in LuaLS.
    let src = "---@class Sh
---@field id integer

---@param k integer
---@param cache table<integer, Sh[]>
local function f(k, cache)
    ---@type Sh[]?
    local shares = cache[k]
    if not shares then
        shares = {}
    end
    for _, s in ipairs(shares) do
        ---@type string
        local x = s.id
        print(x)
    end
end
f(1, {})
";
    let mut config = crate::lint::LintConfig { strict: true, ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(Severity::Information));
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert!(only(&f, "no-unknown").is_empty(), "{f:?}");
    assert_eq!(only(&f, "assign-type-mismatch"), ["x"], "{f:?}");
}

#[test]
fn optional_list_or_an_empty_table_keeps_its_items() {
    // `local list = faces or {}`: the empty table adds nothing, as in LuaLS.
    let src = "---@class Face
---@field id integer

---@param faces Face[]?
---@param names table<string, integer>?
local function f(faces, names)
    local list = faces or {}
    for _, face in ipairs(list) do
        ---@type string
        local x = face.id
        print(x)
    end
    local byName = names or {}
    for k, v in pairs(byName) do print(k, v) end
end
f(nil, nil)
";
    let mut config = crate::lint::LintConfig { strict: true, ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(Severity::Information));
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert!(only(&f, "no-unknown").is_empty(), "{f:?}");
    assert_eq!(only(&f, "assign-type-mismatch"), ["x"], "{f:?}");
}

#[test]
fn library_tables_and_their_fields_have_types() {
    // `math`, `math.pi`, `math.floor` as values: the library's class, its
    // field types and `function`, as in LuaLS.
    let src = "local m = math
local p = math.pi
local h = 2.0 * math.huge
local fl = math.floor
local c = table.concat
---@type string
local s = math.maxinteger
print(m, p, h, fl, c, s)
";
    let mut config = crate::lint::LintConfig { strict: true, ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(Severity::Information));
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert!(only(&f, "no-unknown").is_empty(), "{f:?}");
    assert_eq!(only(&f, "assign-type-mismatch"), ["s"], "{f:?}");
}

#[test]
fn loop_over_a_list_or_nil_or_an_empty_table() {
    // `ipairs(a or {})` with `a: Face[]|nil`: the faces, as with `Face[]?`.
    let src = "---@class Face
---@field id integer

---@param a Face[]|nil
---@param m table<string, Face>|nil
local function f(a, m)
    for _, x in ipairs(a or {}) do
        ---@type string
        local s = x.id
        print(s)
    end
    for k, v in pairs(m or {}) do print(k, v) end
end
f(nil, nil)
";
    let mut config = crate::lint::LintConfig { strict: true, ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(Severity::Information));
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert!(only(&f, "no-unknown").is_empty(), "{f:?}");
    assert_eq!(only(&f, "assign-type-mismatch"), ["s"], "{f:?}");
}

#[test]
fn field_of_a_local_naming_a_table_local() {
    // `local area = AREA` with `AREA = { minX = 1.0 }`: `area.minX` is a number, as in LuaLS.
    let src = "local AREA = { minX = -4000.0, maxX = 4600.0 }
---@param n integer
local function f(n)
    local area = AREA
    local a = area.minX
    for col = 1, n do
        local x = area.minX + col
        print(x)
    end
    print(a)
end
f(1)
";
    let mut config = crate::lint::LintConfig { strict: true, ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(Severity::Information));
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert!(only(&f, "no-unknown").is_empty(), "{f:?}");
}

#[test]
fn query_of_a_built_statement_is_a_table() {
    // A query whose text starts with a value, not a literal: `MySQL.query.await`
    // gives rows or a result header, a table either way; `MySQL.scalar.await`
    // the first column, any value.
    let src = "---@param sql string
local function f(sql)
    local rows = MySQL.query.await(sql .. ' LIMIT ?', { 1 }) or {}
    for _, row in ipairs(rows) do print(row.id) end
    local n = MySQL.scalar.await(sql, { 1 })
    local u = MySQL.query.await('UPDATE t SET a = 1', {})
    print(n, u)
end
f('x')
";
    let mut config = crate::lint::LintConfig { strict: true, ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(Severity::Information));
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert_eq!(only(&f, "no-unknown"), ["u"], "{f:?}");
}

#[test]
fn scalar_of_a_column_the_schema_does_not_give_is_any() {
    // `MySQL.scalar.await`: the first column of the first row. A column the
    // workspace's `.sql` files do not give (an aggregate other than COUNT, a
    // joined table, a column filled in by `format`) is any value.
    let src = "local a = MySQL.scalar.await('SELECT MIN(x) FROM t WHERE id = ?', { 1 })
local b = MySQL.scalar.await('SELECT m.sender FROM m JOIN c ON c.id = m.c WHERE m.id = ?', { 1 })
local c = MySQL.scalar.await(('SELECT %s FROM t WHERE id = ?'):format('x'), { 1 })
local d = MySQL.scalar.await('SELECT COUNT(*) FROM t', {})
print(a, b, c, d)
";
    let mut config = crate::lint::LintConfig { strict: true, ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(Severity::Information));
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert!(only(&f, "no-unknown").is_empty(), "{f:?}");
}

#[test]
fn concat_of_a_string_literal_union_is_a_string() {
    // `..` of a `"a"|"b"` alias is a string (LuaLS leaves it unknown); a
    // value that may be nil stays unknown.
    let src = "---@alias Plan \"premium\" | \"verified\"
---@param plan Plan
---@param alias string
---@param maybe string?
local function f(plan, alias, maybe)
    local p = alias .. '.' .. plan
    local q = maybe .. 'x'
    print(p, q)
end
f('premium', 'a', nil)
";
    let mut config = crate::lint::LintConfig { strict: true, ..Default::default() };
    config.severity.insert("no-unknown".into(), Some(Severity::Information));
    let f = run(src, &Context { config: &config, ..Context::default() });
    assert_eq!(only(&f, "no-unknown"), ["q"], "{f:?}");
}

/// `function u() end` writes a function to `u`: on a local declared another
/// type it is `cast-local-type`, on a class field `assign-type-mismatch`, as
/// LuaLS; a global, a `:` method and a field of a `fun` type are left alone.
#[test]
fn function_statement_on_a_typed_name() {
    let f = codes(
        "---@type string
local u = 'a'
function u() end
---@type string
Gs = 'a'
function Gs() end
---@class Hold
---@field name string
---@field cb fun(): integer
local h = { name = 'a', cb = function() return 1 end }
function h.name() end
function h.cb() return 1 end
function h:name() end
---@type fun(): integer
local g = function() return 1 end
function g() return 2 end
print(u, Gs, h, g)
",
    );
    assert_eq!(only(&f, "cast-local-type"), ["u"], "{f:?}");
    assert_eq!(only(&f, "assign-type-mismatch"), ["h.name"], "{f:?}");
}

/// A table built in steps from `{}` is closed like a constructor of named
/// fields: its keys are the names written. A computed write, a call that may
/// add keys, or no named key at all leaves it open.
#[test]
fn table_built_in_steps_is_closed() {
    let src = "local M = {}\nM.x = 1\nfunction M.f(): integer return 1 end\nlocal k = 'z'\nlocal T = {}\nT.a = 1\nT[k] = 1\nlocal U = {}\nU.a = 1\ntable.insert(U, 1)\nlocal V = {}\nprint(M.nope, M.x, T.z, U.z, V.z)\n";
    let f = checked_as("a.tlua", src, &LintConfig::default(), FileSide::Shared);
    assert_eq!(codes_of(&f, "undefined-field"), ["nope"], "{f:?}");
}

/// What `function M:m()` writes on `self` by name is a key of `M`; a
/// computed write on `self`, or `self` passed on, leaves `M` open.
#[test]
fn self_writes_in_methods_are_keys() {
    let src = "local M = {}\nfunction M:start() self.running = true end\nlocal N = { a = 1 }\nfunction N:start() self.on = true end\nlocal k = 'z'\nlocal O = { a = 1 }\nfunction O:set() self[k] = 1 end\nlocal P = { a = 1 }\nfunction P:go() return self end\nlocal Q = { sub = {} }\nfunction Q.sub:go() self.shadow = 1 end\nlocal R = { a = 1 }\nprint(setmetatable({}, R), json.encode(R), msgpack.pack(R))\nTriggerEvent('e', R)\nTriggerClientEvent('e', -1, R)\nTriggerServerEvent('e', R)\nlocal T = { a = 1 }\nsetmetatable(T, {})\nlocal U = { a = 1 }\nlocal function TriggerEvent2(t: table): nil print(t) end\nlocal tostring = TriggerEvent2\ntostring(U)\nprint(M.running, N.on, N.off, O.z, P.z, Q.shadow, R.z, T.z, U.z)\n";
    let f = checked_as("a.tlua", src, &LintConfig::default(), FileSide::Shared);
    // `self` of `Q.sub:go` is `Q.sub`; `R` only read or sent; `T` gets a
    // metatable; `U` given to a local named `tostring`.
    assert_eq!(codes_of(&f, "undefined-field"), ["off", "shadow", "z"], "{f:?}");
}

/// A field write with its own `---@type` declares the field: it is not
/// checked against another declaration of it.
#[test]
fn a_typed_field_write_declares_itself() {
    let src = "local S = {}\n---@type string\nS.mode = 'a'\n---@type integer\nS.mode = 1\nS.mode = true\nprint(S)\n";
    let f = checked_as("a.lua", src, &LintConfig::default(), FileSide::Shared);
    assert_eq!(codes_of(&f, "assign-type-mismatch"), ["S.mode"], "{f:?}");
}

/// `function p() end` on a parameter typed only by the `fun(...)` its
/// function is passed as is silent in `.lua`, as `p = function() end` is.
#[test]
fn function_statement_on_a_callback_parameter() {
    let src = "---@param f fun(name: string)\nlocal function on(f) f('x') end\non(function(name) function name() end end)\n---@param s string\nlocal function g(s) function s() end end\nprint(g)\n";
    let f = checked_as("a.lua", src, &LintConfig::default(), FileSide::Shared);
    assert_eq!(codes_of(&f, "cast-local-type"), ["s"], "{f:?}");
}

/// An alias naming itself through `typeof` ends (`type A = typeof a` with
/// `local a: A`) and says nothing.
#[test]
fn typeof_alias_cycle_ends() {
    let src = "type A = typeof a\nlocal a: A = {}\nprint(a.x)\n";
    let f = checked_as("a.tlua", src, &LintConfig::default(), FileSide::Shared);
    assert!(codes_of(&f, "undefined-field").is_empty(), "{f:?}");
}

/// A `.tlua` file is a module: every global it sets is `module-global`, the
/// first write of a name offers `local`, `_G.x = v` is one too; plain `.lua`
/// is left alone.
#[test]
fn tlua_sets_no_globals() {
    let src = "Config = {}\nfunction Helper() end\nfunction Helper2.x() end\nConfig = 2\nA, B = 1, 2\n_G.Shared = 1\nlocal function f() Inner = 1 end\nprint(f)\n";
    let p = crate::parse_dialect(src, true);
    assert!(p.errors().is_empty(), "{:?}", p.errors());
    let n = names(&p, src);
    let found = lint(&p, src, &n, &Context::default());
    let hits: Vec<(&str, bool)> = found.iter().filter(|d| d.code == "module-global").map(|d| (&src[d.range], d.fix.is_some())).collect();
    assert_eq!(hits, [("Config", true), ("Helper", true), ("Config", false), ("A", false), ("B", false), ("_G.Shared", false), ("Inner", true)]);
    assert!(!found.iter().any(|d| d.code == "lowercase-global"));
    let fixed: Vec<String> = found
        .iter()
        .filter(|d| d.code == "module-global")
        .filter_map(|d| d.fix.as_ref())
        .map(|f| {
            let mut out = src.to_string();
            let (r, t) = &f.edits[0];
            out.replace_range(usize::from(r.start())..usize::from(r.end()), t);
            out.lines().find(|l| l.starts_with("local ") && !l.starts_with("local function f")).unwrap_or_else(|| out.lines().nth(6).unwrap()).to_string()
        })
        .collect();
    assert_eq!(fixed, ["local Config = {}", "local function Helper() end", "local function f() local Inner = 1 end"]);
    assert!(!has(&codes(src), "module-global", "Config"));
}

/// `.tlua` strict profile: a table local's type is fixed where it is made;
/// functions put in it stay allowed; the fix writes what the writes give.
#[test]
fn tlua_table_shape() {
    let src = r#"local t = {}
t.x = 1
t.y = 'a'
local o = {
    -- a comment above the field
    a = 1,
}
o.a = 2
o.b = true
local list = {}
list[#list + 1] = 1
table.insert(list, 2)
local m = {}
m['k' .. 1] = 2
local arr = { 1, 2 }
arr[#arr + 1] = 3
local typed: { x: integer } = { x = 1 }
local M = {}
function M.f() end
local function g() end
M.g = g
M.h = function() end
M.i = M.f
local unknown = {}
unknown[#unknown + 1] = { a = 1 }
print(t, o, list, m, arr, typed, M, unknown)
"#;
    let base = LintConfig::default();
    let f = checked_as("a.tlua", src, &base, FileSide::Shared);
    // `list` and `unknown`, only appended to, are TypeScript's evolving arrays.
    assert_eq!(codes_of(&f, "table-shape"), ["x", "y", "b", "m['k' .. 1]"], "{f:?}");
    assert!(f.iter().filter(|(c, ..)| *c == "table-shape").all(|(_, _, s)| *s == Severity::Error));
    // The fixes, once per local.
    let p = crate::parse_file(std::path::Path::new("a.tlua"), src);
    let n = names(&p, src);
    let config = base.for_file(&p, src);
    let ctx = Context { config: &config, ..Context::default() };
    let fixes: Vec<String> = lint(&p, src, &n, &ctx).into_iter().filter(|d| d.code == "table-shape").filter_map(|d| d.fix).map(|f| f.edits[0].1.clone()).collect();
    assert_eq!(fixes, [": { x?: integer, y?: string }", ": { a: integer, b?: boolean }", ": table<string, integer>"]);
    // An evolving array is `E[]`, E what its appends give; written another
    // way too, it is reported.
    let evolving = "local list = {}\nlist[#list + 1] = 1\ntable.insert(list, 2.5)\nlocal function f(s: string): string return s end\nprint(f(list[1]))\nlocal mixed = {}\nmixed[#mixed + 1] = 1\nmixed.n = 2\nprint(mixed)\nlocal byIndex = {}\nfor i = 1, 3 do byIndex[i] = tostring(i) end\nprint(f(byIndex[1]))\nlocal byName = {}\nbyName['a' .. 1] = 1\nprint(byName)\nlocal first: string[], second = {}, {}\nsecond[#second + 1] = 1\nprint(first, second)\n";
    let f = checked_as("a.tlua", evolving, &base, FileSide::Shared);
    assert_eq!(codes_of(&f, "param-type-mismatch"), ["list[1]"], "{f:?}");
    assert_eq!(codes_of(&f, "table-shape"), ["mixed[#mixed + 1]", "n", "byName['a' .. 1]"], "{f:?}");
    // No fix where the type would break other code: after an untyped local
    // of its list (`typed-after-untyped`), or for a table its functions are
    // put in (the type would have to list them).
    let src2 = "local a, b = 1, {}\nb.x = 1\nlocal M = { n = 1 }\nM.k = 2\nfunction M.f() end\nprint(a, b, M)\n";
    let p = crate::parse_file(std::path::Path::new("a.tlua"), src2);
    let n = names(&p, src2);
    let config = base.for_file(&p, src2);
    let ctx = Context { config: &config, ..Context::default() };
    let found: Vec<(String, bool)> = lint(&p, src2, &n, &ctx).into_iter().filter(|d| d.code == "table-shape").map(|d| (src2[d.range].to_string(), d.fix.is_some())).collect();
    assert_eq!(found, [("x".to_string(), false), ("k".to_string(), false)]);
    // Off without the profile, and in `.lua`.
    assert!(codes_of(&checked_as("a.tlua", &format!("---@tlua nostrict\n{src}"), &base, FileSide::Shared), "table-shape").is_empty());
    assert!(codes_of(&checked_as("a.lua", "local t = {}\nt.x = 1\nprint(t)\n", &base, FileSide::Shared), "table-shape").is_empty());
}

#[test]
fn line_cast_comment_casts_the_value_before_it() {
    // `--@as T` ending a line casts the value before it, as `--[[@as T]]` does;
    // on the next line it casts nothing.
    let text = "---@param v any\nlocal function f(v)\n    local a = v --@as integer\n    local b = v --[=[@as string]=]\n    local c = v\n    --@as integer\n    ---@type boolean\n    local x = a\n    ---@type boolean\n    local y = b\n    return x, y, c\nend\nreturn f\n";
    let found: Vec<String> = codes(text).into_iter().filter(|(c, _)| *c == "assign-type-mismatch").map(|(_, m)| m).collect();
    assert_eq!(found, ["x", "y"]);
}
