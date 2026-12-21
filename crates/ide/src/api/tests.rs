use super::*;

fn api(text: &str) -> FileApi {
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    file_api(&p, text, &n)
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
    let a = api(
        "local M = {}\nM.lib = require 'mod.a' --[[@as Narrow]]\nM.t = { x = 1 } --[[@as table]]\nA, B = 1, {} --[[@as State]]\nreturn M\n",
    );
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
    assert_eq!(
        (d.owner.clone(), d.path.clone()),
        (Owner::Global("Core".into()), vec!["Functions".into(), "AddMoney".into()])
    );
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
    assert!(
        a.defs.iter().any(|d| d.value == Ref::Call(Box::new(Ref::Export("qb-core".into(), "GetCoreObject".into()))))
    );
    assert_eq!(a.events_triggered[0].0, "a:b");
    assert_eq!(a.events_handled[0].0, "c:d");
    let a = api(
        "TriggerEvent('a:b')\nTriggerServerEvent('c:d', 1)\nTriggerServerEvent('c:d', 2)\nlocal names = { buy = 'res:buy', url = 'https://x.y', sql = 'a: b' }\nRegisterNetEvent('e:f')\n",
    );
    assert_eq!(
        (a.fired_locally.as_slice(), a.server_bound.as_slice(), a.event_strings.as_slice()),
        (&["a:b".to_string()][..], &["c:d".to_string()][..], &["res:buy".to_string()][..])
    );
    let a = api(
        "function Export(name, fn)\n  local upper = name:sub(1, 1):upper() .. name:sub(2)\n  exports(upper, fn)\nend\n",
    );
    assert_eq!(a.funcs[0].wrapper, Some(Wrapper { resource: None, derived: true }));
    let a = api("for i = 1, #names do Export(names[i], fn) end\n");
    assert_eq!(a.dynamic_export_calls, [Ref::Global("Export".into())]);
    let a =
        api("local createExport = require 'export-function'\ncreateExport('GetCoreObject', function() return 1 end)\n");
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
