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
    write(
        &root,
        "qbx/s.lua",
        "local function createQbExport(name, cb)\n  AddEventHandler(('__cfx_export_qb-core_%s'):format(name), function(set) set(cb) end)\nend\ncreateQbExport('GetCoreObject', function() return {} end)\n",
    );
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
    let got: Vec<(&str, &str)> =
        crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.ends_with("-parameter"))
            .map(|l| (l.code, &text[l.range]))
            .collect();
    // Left alone: `...` forwarded, a `...` export, an escrow resource.
    assert_eq!(
        got,
        [("missing-parameter", "exports.lib:give()"), ("redundant-parameter", "3"), ("redundant-parameter", "1")],
        "{got:?}"
    );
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
TriggerServerEvent('myres:signal', { to = 'a', type = 'offer' })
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
RegisterNetEvent('myres:signal', function(data)
    print(data.to, data.tpye)
    TriggerClientEvent('myres:signal', -1, { from = 'b', type = data.type })
end)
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
            // The relay back to the clients under the same name is not a trigger of this handler.
            "tpye | The triggers of `myres:signal` send `to`, `type` here: no `tpye`. Did you mean `type`?",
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
    write(
        &root,
        "shop/s.lua",
        "---@class Item\n---@field name string\n---@field count integer\n\n---@param data { items: Item[] }\nRegisterNetEvent('shop:buy', function(data) print(data.items) end)\n---@param data { rows: { id: integer }[] }\nRegisterNetEvent('shop:rows', function(data) print(data.rows) end)\n",
    );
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
    write(
        &root,
        "app/fxmanifest.lua",
        "server_script 's.lua'
client_script 'c.lua'
",
    );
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
    assert_eq!(
        found,
        ["{ id = 1 } `amount`.", "price `price`.", "{ name = 'a' } `count`.", "extra `extra`."],
        "{found:?}"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn nui_page_contract() {
    let root = std::env::temp_dir().join(format!("cfx-nui-ws-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "app/fxmanifest.lua",
        "ui_page 'web/build/index.html'\nclient_scripts { 'client/nui.lua', 'client/main.lua' }\nfiles { 'web/build/index.html' }\n",
    );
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
    write(
        &root,
        "app/web/src/Alias.tsx",
        "import {\n  type Mode as M,\n  OpenData as Data,\n} from './types';\nuseNuiEvent<M>('mode2', () => {});\nuseNuiEvent('data2', (d: Data) => {});\n",
    );
    write(
        &root,
        "app/client/nui.lua",
        "function SendNui(method, data)\n    SendNUIMessage({ action = method, data = data })\nend\n",
    );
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
    assert!(
        name.items.iter().any(|(l, d)| l == "open" && d == "OpenData") && name.sites.is_empty() && name.hover.is_none(),
        "{name:?}"
    );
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
    write(
        &root,
        "app/fxmanifest.lua",
        "ui_page 'web/dist/index.html'\nshared_script 'config.lua'\nclient_script 'c.lua'\n",
    );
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
    write(
        &root,
        "app/fxmanifest.lua",
        "ui_page 'web/dist/index.html'\nshared_scripts { 'config.lua', 'more.lua' }\nclient_script 'c.lua'\n",
    );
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
    write(
        &root,
        "app/web/src/types/nui.ts",
        "export interface NuiMessages {\n  init: { box: { n: number }; pair: { n: number } };\n}\n",
    );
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
    write(
        &root,
        "app/fxmanifest.lua",
        "ui_page 'web/dist/index.html'\nshared_script 'config.lua'\nclient_script 'c.lua'\n",
    );
    write(&root, "app/web/package.json", "{}");
    write(
        &root,
        "app/web/src/types/nui.ts",
        "export interface NuiMessages {\n  init: { vol: string; lvl: number };\n  more: { name: string; plain: number };\n}\n",
    );
    write(
        &root,
        "app/web/src/nui.ts",
        "import type { NuiMessages } from './types/nui';\nexport function useNuiEvent<K extends keyof NuiMessages>(action: K, handler: (data: NuiMessages[K]) => void) {}\n",
    );
    write(
        &root,
        "app/config.lua",
        "---@type table<string, number>\nVolume = {}\n---@type integer\nLabel = 1\nPlain = {}\n",
    );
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
    assert_eq!(
        found,
        ["fivem/nui-message-type vol", "fivem/nui-message-type name", "fivem/nui-payload-unchecked plain"],
        "{found:?}"
    );
}

#[test]
fn native_bridge_follows_the_manifests_that_load_a_file() {
    // `use_experimental_fxv2_oal` counts in `fxmanifest.lua` whatever its
    // value (FiveM counts the entries), never in `__resource.lua`; a file
    // two resources load takes both bridges.
    let root = std::env::temp_dir().join(format!("cfx-oal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let text =
        "local _, hit = GetShapeTestResult(1)\nif hit == true then print(1) end\nif hit == 1 then print(2) end\n";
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
        crate::workspace::lint_file(
            &ws,
            &root.join(res).join("c.lua"),
            &p,
            text,
            &n,
            &crate::lint::LintConfig::default(),
        )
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
        write(
            &root,
            &format!("{res}/fxmanifest.lua"),
            &format!("{oal}ui_page 'web/dist/index.html'\nclient_script 'c.lua'\n"),
        );
        write(&root, &format!("{res}/web/package.json"), "{}");
        write(
            &root,
            &format!("{res}/web/src/types/nui.ts"),
            "export interface NuiMessages {\n  init: { male: boolean };\n}\n",
        );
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
        crate::workspace::lint_file(
            &ws,
            &root.join(res).join("c.lua"),
            &p,
            text,
            &n,
            &crate::lint::LintConfig::default(),
        )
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
    let sig = crate::signature_help(&p, &n, text, at("1)"), cx)
        .map(|s| s.signatures.iter().map(|s| s.doc.clone()).collect::<Vec<_>>().join("|"))
        .unwrap_or_default();
    let hints: Vec<String> = crate::inlay_hints(&p, &n, text, crate::TextRange::up_to(crate::TextSize::of(text)), cx)
        .into_iter()
        .map(|h| h.label)
        .collect();
    let _ = std::fs::remove_dir_all(&root);
    assert!(local.contains("boolean") && !local.contains("integer"), "{local}");
    assert!(
        native.contains("-> boolean") && native.contains("returns `boolean`") && !native.contains("false | integer"),
        "{native}"
    );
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
    let text =
        "local _, hit = GetShapeTestResult(1)\nif hit == true then print(1) end\nif hit == 1 then print(2) end\n";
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
    let text =
        "CreateThread(function()\n    if Male == true then print(1) end\n    if Male == 1 then print(2) end\nend)\n";
    write(&root, "typed/b.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let found: Vec<String> =
        crate::workspace::lint_file(&ws, &root.join("typed/b.lua"), &p, text, &n, &crate::lint::LintConfig::default())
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
    write(
        &root,
        "app/fxmanifest.lua",
        "ui_page 'web/dist/index.html'\nshared_script '@ox_lib/init.lua'\nclient_script 'c.lua'\n",
    );
    write(&root, "app/web/package.json", "{}");
    write(
        &root,
        "app/web/src/types/nui.ts",
        "export interface NuiMessages {\n  init: { id: boolean; veh: number | false };\n  seat: { n: string };\n  inside: { veh: number };\n}\n",
    );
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
    let text =
        "cache = {}\ncache.vehicle = false\nSendNUIMessage({ action = 'init', data = { veh = cache.vehicle } })\n";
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
    write(
        &root,
        "app/web/src/types/nui.ts",
        "export interface NuiMessages {\n  init: { n: boolean };\n  more: { m: number };\n  str: { s: string };\n}\n",
    );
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
    assert_eq!(
        found,
        ["fivem/nui-message-type n", "fivem/nui-payload-unchecked m", "fivem/nui-payload-unchecked s"],
        "{found:?}"
    );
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
    write(
        &root,
        "app/web/src/types/nui.ts",
        "export interface NuiMessages {\n  open: { x: number; y: number; z: string; w: string };\n  state: { v: string; u: string };\n}\n",
    );
    write(
        &root,
        "app/web/src/nui.ts",
        "import type { NuiMessages } from './types/nui';\nexport function useNuiEvent<K extends keyof NuiMessages>(action: K, handler: (data: NuiMessages[K]) => void) {}\n",
    );
    write(
        &root,
        "app/e.lua",
        "Editable = {}\n\n---@return { a: number, b: number }\nfunction Editable.get()\n    return { a = 1, b = 2 }\nend\n",
    );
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
        [
            "fivem/nui-message-type z",
            "fivem/nui-payload-unchecked w",
            "fivem/nui-payload-unchecked v",
            "fivem/nui-payload-unchecked u"
        ],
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
    write(
        &root,
        "app/fxmanifest.lua",
        "ui_page 'web/dist/index.html'\nshared_scripts { 'config.lua', 'data.lua' }\nclient_script 'c.lua'\n",
    );
    write(&root, "app/web/package.json", "{}");
    write(
        &root,
        "app/web/src/types/nui.ts",
        "export interface NuiMessages {\n  open: { list: Record<string, number>; plain: boolean };\n  bar: { t: string; u: string };\n}\n",
    );
    write(
        &root,
        "app/web/src/nui.ts",
        "import type { NuiMessages } from './types/nui';\nexport function useNuiEvent<K extends keyof NuiMessages>(action: K, handler: (data: NuiMessages[K]) => void) {}\n",
    );
    write(&root, "app/config.lua", "config = {}\nconfig.debug = false\n");
    write(
        &root,
        "app/data.lua",
        "---@type table<string, boolean>\nconfig.blacklist = {}\nconfig.other = {}\n---@type { time: number, name: string }\nconfig.bar = { time = 1, name = 'a' }\n",
    );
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
    assert_eq!(
        found,
        [
            "fivem/nui-message-type list",
            "fivem/nui-payload-unchecked plain",
            "fivem/nui-message-type t",
            "fivem/nui-payload-unchecked u"
        ],
        "{found:?}"
    );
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
        .filter(|l| {
            matches!(l.code, "assign-type-mismatch" | "param-type-mismatch") || l.code.starts_with("fivem/nui-")
        })
        .map(|l| format!("{} {}", l.code, &text[l.range]))
        .collect();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        found,
        [
            "fivem/nui-message-unhandled 'opne'",
            "fivem/nui-message-type five()",
            "fivem/nui-message-type id",
            "fivem/nui-message-type payload",
            "assign-type-mismatch c",
            "fivem/nui-callback-reply 'no'"
        ]
    );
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
    write(
        &root,
        "src/app-ui/vite.config.ts",
        "// the script's own code goes to index.js\nexport default { build: { outDir: \"../../res/app/ui/build\" } };\n",
    );
    write(
        &root,
        "src/app-ui/src/App.tsx",
        "import { fetchNui } from 'fivem-nui-react';\nfetchNui<boolean, { count: number }>('buy', data);\n",
    );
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
        write(
            &root,
            &format!("{app}/web/src/App.tsx"),
            "import { fetchNui, useNuiEvent } from 'fivem-nui-react';\nuseNuiEvent('open', () => {});\nfetchNui('toggle', { enabled: 0 < count, parts: 'a,b'.split(','), n: 3 });\n",
        );
    }
    // `void` asks nothing; a quoted name is read whole.
    write(
        &root,
        "app/web/src/types.ts",
        "export interface NuiCallbacks {\n  close: { data: void; reply: void };\n  load: { data: { id: number }; reply: { ok: boolean; items: string[] } };\n}\nexport interface NuiMessages {\n  'hud:update': { hp: number };\n  open: { id: number };\n  quiet: void;\n}\n",
    );
    // An index signature lets other messages through (a page with hooks
    // of its own: the contract alone lists the messages).
    write(
        &root,
        "open/web/src/App.tsx",
        "import type { NuiMessages } from './types';\nexport function onMsg<K extends keyof NuiMessages>(name: K, fn: (d: NuiMessages[K]) => void) {\n  window.addEventListener('message', (e) => { if (e.data.action === name) fn(e.data.data); });\n}\n",
    );
    write(
        &root,
        "open/web/src/types.ts",
        "export interface NuiMessages {\n  open: { id: number };\n  [action: string]: unknown;\n}\n",
    );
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
    let names = |ws: &Workspace| {
        ws.exports_of(&root.join("app/c.lua"), "core").unwrap().items.into_iter().map(|i| i.name).collect::<Vec<_>>()
    };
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
            .map(|l| {
                format!(
                    "L{} {} {}",
                    text[..usize::from(l.range.start())].matches('\n').count() + 1,
                    &text[l.range],
                    l.message
                )
            })
            .collect()
    };
    // The built-in library is not this page's: nothing is checked.
    assert!(found(&ws).is_empty(), "{:?}", found(&ws));
    // A plugin naming the page's library and keys: the page is read again.
    let plugin = r#"{ "format": 1, "nuiPages": [ { "listen": "onNui", "request": "callNui", "action": "type", "data": "payload", "package": "my-nui" } ] }"#;
    assert!(ws.set_plugins(&[("my-nui.json".into(), plugin.into())]).is_empty());
    let got = found(&ws);
    assert_eq!(got.len(), 3, "{got:?}");
    assert!(
        got[0].starts_with("L1 'opne' The NUI page has no `onNui('opne')`") && got[0].ends_with("Did you mean `open`?"),
        "{got:?}"
    );
    assert!(
        got[1].starts_with("L2 {} The NUI page's `onNui('open')` reads `Open` here, but the table lacks `id`."),
        "{got:?}"
    );
    assert!(got[2].starts_with("L4 'raedy' The NUI page never calls `callNui('raedy')`"), "{got:?}");
    // Keys left out are `action` and `data`.
    let plugin = r#"{ "format": 1, "nuiPages": [ { "listen": "onNui", "request": "callNui" } ] }"#;
    assert!(ws.set_plugins(&[("my-nui.json".into(), plugin.into())]).is_empty());
    let got = found(&ws);
    // Only the `action` line is an action now; the callback is still uncalled.
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(
        got[0].starts_with("L3 'opne' The NUI page has no `onNui('opne')`") && got[1].starts_with("L4 'raedy'"),
        "{got:?}"
    );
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
    assert_eq!(
        found,
        ["fivem/nui-message-unhandled 'opne'", "fivem/nui-callback-field idd", "fivem/nui-callback-uncalled 'clsoe'"],
        "{found:?}"
    );
    // A catch-all `tsconfig` alias whose target has no such file, or only a
    // `.d.ts` typing the package: the hooks still come from the package.
    write(&root, "app/ui/tsconfig.json", "{ \"compilerOptions\": { \"paths\": { \"*\": [\"src/types/*\"] } } }\n");
    write(&root, "app/ui/src/types/fivem-nui-react-lib.d.ts", "declare module 'fivem-nui-react-lib';\n");
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let again: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
        .into_iter()
        .filter(|l| l.code.starts_with("fivem/nui-"))
        .map(|l| format!("{} {}", l.code, &text[l.range]))
        .collect();
    assert_eq!(again, found);
    // Through the catch-all, a listener of the same name from another
    // package is still another package's: the page is not trusted.
    write(
        &root,
        "app/ui/src/Other.jsx",
        "import { useNuiEvent } from 'other-hooks';\nuseNuiEvent('app-main', 'x', (d) => {});\n",
    );
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let mixed = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default());
    assert!(!mixed.iter().any(|l| l.code.starts_with("fivem/nui-")), "{mixed:?}");
    std::fs::remove_file(root.join("app/ui/src/Other.jsx")).unwrap();
    std::fs::remove_file(root.join("app/ui/src/types/fivem-nui-react-lib.d.ts")).unwrap();
    // An alias of the library's own name to a folder the page does not
    // read (a typings override, `node_modules`): still the library.
    write(
        &root,
        "app/ui/tsconfig.json",
        "{ \"compilerOptions\": { \"paths\": { \"fivem-nui-react-lib\": [\"node_modules/fivem-nui-react-lib\"] } } }\n",
    );
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let again: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
        .into_iter()
        .filter(|l| l.code.starts_with("fivem/nui-"))
        .map(|l| format!("{} {}", l.code, &text[l.range]))
        .collect();
    assert_eq!(again, found);
    // The page's own wrapper through an alias, imported by its ESM `.js`
    // name: a file of the page, not another package.
    write(
        &root,
        "app/ui/tsconfig.json",
        "{ \"compilerOptions\": { \"paths\": { \"@hooks/*\": [\"./src/hooks/*\"] } } }\n",
    );
    write(&root, "app/ui/src/hooks/useNuiEvent.ts", "export { useNuiEvent } from 'fivem-nui-react-lib';\n");
    write(
        &root,
        "app/ui/src/Other.jsx",
        "import { useNuiEvent } from '@hooks/useNuiEvent.js';\nuseNuiEvent('app-main', 'open', (d) => {});\n",
    );
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let again: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
        .into_iter()
        .filter(|l| l.code.starts_with("fivem/nui-"))
        .map(|l| format!("{} {}", l.code, &text[l.range]))
        .collect();
    assert_eq!(again, found);
    // A named alias to a folder the page does not read (outside it): still
    // the page's own import.
    write(
        &root,
        "app/ui/tsconfig.json",
        "{ \"compilerOptions\": { \"paths\": { \"@shared/*\": [\"../shared/*\"] } } }\n",
    );
    write(
        &root,
        "app/ui/src/Other.jsx",
        "import { useNuiEvent } from '@shared/hooks';\nuseNuiEvent('app-main', 'open', (d) => {});\n",
    );
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let again: Vec<String> = crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
        .into_iter()
        .filter(|l| l.code.starts_with("fivem/nui-"))
        .map(|l| format!("{} {}", l.code, &text[l.range]))
        .collect();
    assert_eq!(again, found);
    std::fs::remove_file(root.join("app/ui/src/Other.jsx")).unwrap();
    std::fs::remove_file(root.join("app/ui/src/hooks/useNuiEvent.ts")).unwrap();
    std::fs::remove_file(root.join("app/ui/tsconfig.json")).unwrap();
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
    write(
        &root,
        "app/web/src/mock/transport.ts",
        "export const sendNui = (action: string, data?: unknown) => window.dispatchEvent(new MessageEvent('message', { data: { action, data } }));\n",
    );
    write(
        &root,
        "app/web/src/App.tsx",
        "import { useNuiEvent } from 'fivem-nui-react';\nimport { sendNui } from './mock/transport';\nuseNuiEvent('open', () => {});\nsendNui('open', {});\n",
    );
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
    write(
        &root,
        "app/web/src/lib/nui.ts",
        "import { fetchNuiRetry as retryFromPackage } from 'fivem-nui-react';\nexport function fetchNuiRetry(name: string): void {\n  void retryFromPackage(name);\n}\n",
    );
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
    write(
        &root,
        "app/web/src/mock/emit.ts",
        "export default function sendNui(action: string): void {\n  window.dispatchEvent(new MessageEvent('message', { data: { action } }));\n}\n",
    );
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
    write(
        &root,
        "app/web/tsconfig.base.json",
        "{\n  // aliases\n  \"compilerOptions\": {\n    \"baseUrl\": \".\",\n    \"paths\": { \"@mock/*\": [\"src/mock/*\"], },\n  },\n}\n",
    );
    assert_eq!(uncalled(), ["'loadRows'", "'saveRow'", "'ping'", "'retry'", "'nobody'"]);
    // An exact alias, without `*`, through a barrel it names.
    write(
        &root,
        "app/web/tsconfig.base.json",
        "{ \"compilerOptions\": { \"paths\": { \"@send\": [\"./src/lib/send.ts\"] } } }\n",
    );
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
    write(
        &root,
        "app/web/src/Ping.tsx",
        "import { sendNui } from 'fivem-nui-react';\nexport * from '@mock/transport';\nsendNui('ping');\n",
    );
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
        let hits =
            crate::workspace::lint_file(&ws, &root.join(file), &p, &text, &n, &crate::lint::LintConfig::default())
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
    let found: Vec<&str> =
        crate::workspace::lint_file(&ws, &root.join("app/c.lua"), &p, text, &n, &crate::lint::LintConfig::default())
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
    let found: Vec<(usize, &str)> =
        crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/event-"))
            .map(|l| (text[..usize::from(l.range.start())].matches('\n').count() + 1, l.code))
            .collect();
    assert_eq!(
        found,
        [(1, "fivem/event-argument-count"), (3, "fivem/event-missing-arguments"), (8, "fivem/event-argument-count")]
    );
    // A server `TriggerEvent` may be a hook other resources read more of;
    // a missing required argument still counts.
    let text = "TriggerEvent('app:local', 1)\nTriggerEvent('app:need')\n";
    let path = root.join("app/s2.lua");
    write(&root, "app/fxmanifest.lua", "client_script 'c.lua'\nserver_scripts { 's.lua', 's2.lua' }\n");
    write(&root, "app/s2.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let found: Vec<(usize, &str)> =
        crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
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
    write(
        &root,
        "ox_inventory/data/weapons.lua",
        "return { Weapons = { ['WEAPON_PISTOL'] = { label = 'Pistol' } } }\n",
    );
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
    ws.update(
        &locale,
        "Locales['en'] = { hello = 'Hello' }
",
    );
    ws.update(
        &locale,
        "Locales['en'] = { hello = 'Hello', bye = 'Bye' }
",
    );
    assert!(std::sync::Arc::ptr_eq(&before, &ws.item_index().unwrap()));
    ws.update(
        &root.join("qb-core/shared/items.lua"),
        "QBShared = {}
QBShared.Items = { ['phonee'] = {} }
",
    );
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
    write(
        &root,
        "shop/fxmanifest.lua",
        "server_scripts { '@my-core/import.lua', 's.lua' }
",
    );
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
    write(
        &root,
        "my-inv/fxmanifest.lua",
        "server_script 'x.lua'
",
    );
    write(
        &root,
        "qb-core/fxmanifest.lua",
        "shared_script 'shared/items.lua'
",
    );
    write(
        &root,
        "qb-core/shared/items.lua",
        "QBShared = {}
QBShared.Items = { ['fish'] = { label = 'Fish' } }
",
    );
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
    write(
        &root,
        "my-inv/data/items.json",
        r#"{ "data": { "items": { "fish": { "label": { "en": "Fish" }, "weight": 100 } } } }"#,
    );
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
    ws.update(
        &root.join("my-inv/shared/list.lua"),
        "Shared = {}
Shared.Items = {}
Shared.Items['bread'] = {}
",
    );
    assert!(hits(&ws).is_empty());
    ws.update(
        &root.join("my-inv/shared/list.lua"),
        "Shared = {}
Shared.Items = { bread = {} }
",
    );
    // A manifest deleted rescans the workspace; the plugin's lists stay.
    write(
        &root,
        "other/fxmanifest.lua",
        "server_script 'x.lua'
",
    );
    ws.update(
        &root.join("other/fxmanifest.lua"),
        "server_script 'x.lua'
",
    );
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
    let errors = ws.set_plugins(&[(
        "bad.json".into(),
        r#"{ "format": 1, "itemLists": { "x": [ { "file": "a.lua", "json": "k" } ] } }"#.into(),
    )]);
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
    write(&root, "own/languages/en.lua", "config.langs.en = { HELLO = 'Hi', company = { noMoney = 'No money' } }\n");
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
    write(
        &root,
        "lib/fxmanifest.lua",
        "files { 'lib/lang.lua' }
",
    );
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
    write(
        &root,
        "user/languages/en.lua",
        "config.langs.en = { HELLO = 'Hi', ONLY_EN = 'x' }
",
    );
    write(
        &root,
        "user/languages/tr.lua",
        "config.langs.tr = { HELLO = 'Selam' }
",
    );
    write(
        &root,
        "user/c.lua",
        "print(t('HELLO'), t('NOPE'))
Notify('MISSING')
Notify(ONLY_EN_LOCAL)
Notify('ONLY_EN')
",
    );
    write(
        &root,
        "user/s.lua",
        "print(t('NOPE_S'))
Notify(1, 'not checked on the server')
",
    );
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
    let text =
        "ESX = nil\nTriggerEvent('esx:getSharedObject', function(obj) ESX = obj end)\nTriggerEvent('other:event')\n";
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
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_scripts { 'types.lua', 's.lua' }
",
    );
    write(
        &root,
        "app/types.lua",
        "---@alias Mode 'on'|'off'
---@alias Own 'x'
",
    );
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
    let found: Vec<String> =
        crate::workspace::lint_file(&ws, &root.join("app/s.lua"), &p, text, &n, &crate::lint::LintConfig::default())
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
    write(
        &root,
        "app/lib.lua",
        "---@param id integer\n---@param label? string\n---@return string\nfunction GetItem(id, label) return tostring(id) .. (label or '') end\n",
    );
    let text = "local ok, v = pcall(GetItem, 'x')\nlocal ok2, v2 = pcall(GetItem, 1, nil)\nlocal ok3 = xpcall(GetItem, print, 2, 3)\nprint(ok, v, ok2, v2, ok3)\n";
    write(&root, "app/s.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let found: Vec<String> =
        crate::workspace::lint_file(&ws, &root.join("app/s.lua"), &p, text, &n, &crate::lint::LintConfig::default())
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
        crate::workspace::lint_file(
            &ws,
            &root.join(res).join("s.lua"),
            &p,
            text,
            &n,
            &crate::lint::LintConfig::default(),
        )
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
    write(
        &root,
        "user/fxmanifest.lua",
        "dependency 'locked'
server_script 's.lua'
",
    );
    write(&root, "user/s.lua", text);
    write(
        &root,
        "plain/fxmanifest.lua",
        "dependency 'app'
server_script 's.lua'
",
    );
    write(&root, "plain/s.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let found = |res: &str| -> usize {
        crate::workspace::lint_file(
            &ws,
            &root.join(res).join("s.lua"),
            &p,
            text,
            &n,
            &crate::lint::LintConfig::default(),
        )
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
    let hits =
        crate::workspace::lint_file(&ws, &root.join("app/s.lua"), &p, fresh, &n, &crate::lint::LintConfig::default())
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
        crate::workspace::lint_file(
            &ws,
            &root.join(res).join("s.lua"),
            &p,
            typo,
            &n,
            &crate::lint::LintConfig::default(),
        )
        .into_iter()
        .filter(|l| l.code.starts_with("undefined-doc"))
        .map(|l| format!("{} -> {}", &typo[l.range], l.fix.map_or(String::new(), |f| f.edits[0].1.clone())))
        .collect()
    };
    assert_eq!(
        fixes("app"),
        [
            "Knwn -> Known",
            "Kindd -> Kind",
            "String -> string",
            "Colours -> Colour",
            "vectr3 -> vector3",
            "Object -> table"
        ]
    );
    assert_eq!(fixes("locked"), Vec::<String>::new());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn inlay_parameter_names_line_up() {
    let root = std::env::temp_dir().join(format!("cfx-inlay-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "app/fxmanifest.lua",
        "client_scripts { 'm.lua', 'use.lua' }
",
    );
    write(
        &root,
        "app/m.lua",
        "M = {}
function M.f(self, a) end
function M:g(b) end
exports('Ex', function(x) end)
",
    );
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
    let cx = crate::FileCtx {
        game: crate::library::Game::Gta5,
        bridge: Default::default(),
        side: FileSide::Client,
        ws: Some((&ws, path.as_path())),
    };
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
    write(
        &root,
        "esx12/fxmanifest.lua",
        "server_scripts { 'player.lua', 'functions.lua', 'main.lua', 'use.lua' }\nclient_script 'client.lua'\n",
    );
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
        let mut v: Vec<String> = ws
            .members_of_expression(&root.join(file), text, expr)
            .unwrap_or_default()
            .into_iter()
            .map(|i| i.name)
            .collect();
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
    let get =
        ws.api_item(&root.join("esx13/functions.lua"), None, &Ref::Global("ESX13".into()), &["Get".into()]).unwrap();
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
        let cx = crate::FileCtx {
            game: crate::library::Game::Gta5,
            bridge: Default::default(),
            side,
            ws: Some((&ws, &path)),
        };
        let p = crate::parse(&text);
        let n = crate::names(&p, &text);
        let mut v: Vec<String> = crate::complete(&p, &n, &text, o, cx)
            .map(|c| c.items)
            .unwrap_or_default()
            .into_iter()
            .map(|i| i.label)
            .collect();
        v.sort();
        v
    };
    let hover = |file: &str, side: FileSide, t: &str| -> String {
        let (path, side, text, o) = at(file, side, t);
        let cx = crate::FileCtx {
            game: crate::library::Game::Gta5,
            bridge: Default::default(),
            side,
            ws: Some((&ws, &path)),
        };
        let p = crate::parse(&text);
        let n = crate::names(&p, &text);
        crate::hover(&p, &n, &text, o, cx).map(|h| h.markdown).unwrap_or_default()
    };
    let body = "local function f(src)\n    local xPlayer = ESX.GetPlayerFromId(src)\n    xPlayer.$\nend\n";
    let l = labels("esx12/use.lua", FileSide::Server, body);
    assert!(["getMoney", "identifier", "source"].iter().all(|n| l.iter().any(|x| x == n)), "{l:?}");
    let l = labels("esx12/use.lua", FileSide::Server, &body.replace("xPlayer.$", "xPlayer:$"));
    assert_eq!(l, ["getMoney"]);
    let h = hover(
        "esx12/use.lua",
        FileSide::Server,
        "local function f(src)\n    local x$Player = ESX.GetPlayerFromId(src)\nend\n",
    );
    assert!(h.contains("local xPlayer: xPlayer"), "{h}");
    let l = labels(
        "esx12/client.lua",
        FileSide::Client,
        "local c = GetEntityCoords(PlayerPedId())\nprint(GetEntityCoords(PlayerPedId()).$)\n",
    );
    assert!(["x", "y", "z"].iter().all(|n| l.iter().any(|x| x == n)), "{l:?}");
    let l = labels("esx12/client.lua", FileSide::Client, "local c = GetEntityCoords(PlayerPedId())\nprint(c.$)\n");
    assert!(["x", "y", "z"].iter().all(|n| l.iter().any(|x| x == n)), "{l:?}");
    let typed = "---@param p xPlayer\nlocal function g(p)\n    p.$\nend\n";
    assert_eq!(labels("esx13/functions.lua", FileSide::Server, typed), ["getAccounts", "job", "name"]);
    let h = hover("esx13/functions.lua", FileSide::Server, "---@param p xPlayer\nlocal function g($p)\nend\n");
    assert!(h.contains("(parameter) p: xPlayer"), "{h}");
    let h = hover(
        "esx13/functions.lua",
        FileSide::Server,
        "---@param p xPlayer\nlocal function g(p)\n    p.getAcc$ounts()\nend\n",
    );
    assert!(h.contains("function getAccounts(minimal?: boolean):table"), "{h}");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn type_guards_of_other_files() {
    let root = std::env::temp_dir().join(format!("cfx-guards-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "g/fxmanifest.lua",
        "shared_script 'util.lua'
server_script 'server.lua'
",
    );
    write(
        &root,
        "g/util.lua",
        "function IsFiniteNumber(v)
    return type(v) == 'number' and v == v and v ~= math.huge
end
function Loud(v)
    print(v)
    return type(v) == 'number'
end
",
    );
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
    let found: Vec<String> = crate::workspace::lint_file(&ws, &file, &p, src, &n, &config)
        .iter()
        .filter(|l| l.code == "need-check-nil")
        .map(|l| src[l.range].to_string())
        .collect();
    // `Loud` does more than return a test: no guard.
    assert_eq!(found, ["c"]);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn misspelt_state_keys() {
    let root = std::env::temp_dir().join(format!("cfx-statekeys-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "a/fxmanifest.lua",
        "server_script 'server.lua'
",
    );
    write(
        &root,
        "a/server.lua",
        "Entity(1).state:set('fuelLevel', 1, true)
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
",
    );
    // What is no state bag writes no key and leaves the rule on: a table
    // named `...State`, a `:set` with no flag, a JavaScript `Map`, scripts
    // that cannot be read.
    write(
        &root,
        "c/fxmanifest.lua",
        "server_scripts { 'server.lua', 'server.js', 'Server.net.dll' }
client_scripts { 'client/*.js' }
",
    );
    write(
        &root,
        "c/server.lua",
        "local PlayerState = {}
PlayerState[id] = true
cache:set(k, v)
local state = {}
state[src] = true
print('vehicleLocker')
",
    );
    write(
        &root,
        "c/server.js",
        "const state = new Map();
state.set(id, 1);
",
    );
    // Keys a JavaScript script sets count too.
    write(
        &root,
        "js/fxmanifest.lua",
        "server_script 'server.js'
",
    );
    write(
        &root,
        "js/server.js",
        "Player(1).state.set('cuffed', true, true);
GlobalState.radioOn = true;
",
    );
    write(
        &root,
        "b/fxmanifest.lua",
        "client_script 'client.lua'
",
    );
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
    assert_eq!(
        found,
        [
            "fuelLevle",
            "'wether'",
            "carKeys",
            "isDaed",
            "cuffd",
            "engineOn",
            "status_hunger",
            "lightsOn",
            "hasBag",
            "vehicleLocker"
        ]
    );
    // A key set by a name (`bag:set(name, ...)`) is one of the strings
    // the writing resource holds, on that kind of bag only.
    let rescan = |extra: &str| {
        write(&root, "a/extra.lua", extra);
        write(
            &root,
            "a/fxmanifest.lua",
            "server_scripts { 'server.lua', 'extra.lua' }
",
        );
        let ws = Workspace::scan(std::slice::from_ref(&root));
        let lints = crate::workspace::lint_file(&ws, &file, &p, src, &n, &crate::lint::LintConfig::default());
        lints
            .iter()
            .filter(|l| l.code == "fivem/unknown-state-key")
            .map(|l| src[l.range].to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        rescan(
            "Entity(1).state:set(name, 1, true)
"
        ),
        [
            "fuelLevle",
            "'wether'",
            "carKeys",
            "isDaed",
            "cuffd",
            "engineOn",
            "status_hunger",
            "lightsOn",
            "hasBag",
            "vehicleLocker"
        ]
    );
    assert_eq!(
        rescan(
            "local KEY = 'fuelLevle'
Entity(1).state:set(KEY, 1, true)
local names = { a = 'isDaed' }
local state = Player(src).state
state[names[k]] = amount
print('wether')
"
        ),
        ["'wether'", "carKeys", "cuffd", "engineOn", "status_hunger", "lightsOn", "hasBag", "vehicleLocker"]
    );
    // A name another resource passes (an event's argument), a key built
    // from a literal start, a bag held in a variable or reached through a
    // nested call in JavaScript.
    write(
        &root,
        "setter/fxmanifest.lua",
        "server_script 'server.lua'
",
    );
    write(
        &root,
        "setter/server.lua",
        "RegisterNetEvent('setter:set', function(k, v) Player(source).state:set(k, v, true) end)
",
    );
    write(
        &root,
        "rd/fxmanifest.lua",
        "client_script 'client.lua'
",
    );
    write(
        &root,
        "rd/client.lua",
        "TriggerServerEvent('setter:set', 'hasBag', true)
",
    );
    write(
        &root,
        "jsn/fxmanifest.lua",
        "server_script 'server.js'
",
    );
    write(
        &root,
        "jsn/server.js",
        "const KEYS = ['lightsOn'];
Entity(NetworkGetEntityFromNetworkId(netId)).state.set(KEYS[i], true, true);
",
    );
    assert_eq!(
        rescan(
            "local KEYS = { 'engineOn' }
local ent = Entity(5)
ent.state:set(KEYS[1], true, true)
Player(1).state['status_' .. n] = 1
local function put(ent, k) ent.state:set(k, 1, true) end
put(nil, 'wether')
"
        ),
        ["fuelLevle", "carKeys", "isDaed", "cuffd"]
    );
    // A name held only by a JavaScript script that writes no key itself,
    // or only as a long string.
    write(
        &root,
        "rd/fxmanifest.lua",
        "client_scripts { 'client.lua', 'client.js' }
",
    );
    write(
        &root,
        "rd/client.js",
        "emitNet('setter:set', 'isDaed', true);
",
    );
    write(
        &root,
        "rd/client.lua",
        "TriggerServerEvent('setter:set', 'hasBag', true)
local LONG = { [[cuffd]] }
",
    );
    assert_eq!(
        rescan(
            "local KEYS = { 'engineOn' }
local ent = Entity(5)
ent.state:set(KEYS[1], true, true)
Player(1).state['status_' .. n] = 1
local function put(ent, k) ent.state:set(k, 1, true) end
put(nil, 'wether')
"
        ),
        ["fuelLevle", "carKeys"]
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn closed_table_fields_once() {
    let root = std::env::temp_dir().join(format!("cfx-closedonce-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "r/fxmanifest.lua",
        "server_script 'a.lua'
",
    );
    let src = "local Cfg = { shops = { items = 1, price = 2 }, jobs = 2 }
print(Cfg.shopz, Cfg.jobs, Cfg.shops.itmes)
";
    write(&root, "r/a.lua", src);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let file = root.join("r/a.lua");
    let p = crate::parse(src);
    let n = crate::names(&p, src);
    let found = |config: &crate::lint::LintConfig| {
        crate::workspace::lint_file(&ws, &file, &p, src, &n, config)
            .iter()
            .filter(|l| l.code == "undefined-field")
            .map(|l| src[l.range].to_string())
            .collect::<Vec<_>>()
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
    write(
        &root,
        "db/fxmanifest.lua",
        "server_script 'server.lua'
",
    );
    write(&root, "db/install.sql", "CREATE TABLE `shops` (`id` INT NOT NULL, `name` VARCHAR(50) NOT NULL, `price` INT NOT NULL, `slot1` INT NULL, PRIMARY KEY (`id`));
");
    // A column another file adds when the server starts, and the names
    // `CHANGE` gives in a `.sql` file.
    write(
        &root,
        "db/migrate.lua",
        "MySQL.query([[Alter Table shops ADD COLUMN IF NOT EXISTS `prices` LONGTEXT]])
",
    );
    write(
        &root,
        "db/fxmanifest.lua",
        "server_scripts { 'migrate.lua', 'server.lua' }
",
    );
    write(
        &root,
        "db/update.sql",
        "ALTER TABLE shops CHANGE name names VARCHAR(50);
",
    );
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
    write(
        &root,
        "db/install.sql",
        "CREATE TABLE IF NOT EXISTS `shop_items` (\n  `name` VARCHAR(50) NOT NULL,\n  `price` DECIMAL(10,2) NOT NULL,\n  `stock` INT NULL,\n  `added` DATETIME NOT NULL,\n  PRIMARY KEY (`name`)\n);\nCREATE TABLE `wide` (`c1` INT, `c2` INT, `c3` INT, `c4` INT, `c5` INT, `c6` INT, `c7` INT, `c8` INT, `c9` INT, `last one` INT NOT NULL);\n",
    );
    let src = "local all = MySQL.single.await('SELECT * FROM shop_items WHERE name = ?', { 'a' })\nlocal some = MySQL.single.await('SELECT name, stock AS left, COUNT(*) AS n FROM shop_items', {})\nlocal other = MySQL.single.await('SELECT a FROM unknown_table', {})\nlocal joined = MySQL.single.await('SELECT s.name FROM shop_items s JOIN x ON 1', {})\nlocal nowhere = MySQL.single.await('SELECT * FROM players', {})\nlocal wide = MySQL.single.await('SELECT * FROM wide', {})\nprint(wide.c1, wide.zz)\nlocal rows = MySQL.query.await('SELECT * FROM shop_items', {})\nlocal first = rows[1]\nfor _, r in ipairs(rows) do print(r.price) end\n";
    write(&root, "db/server.lua", src);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let server = root.join("db/server.lua");
    let view_in = |ws: &Workspace, n: &str| {
        ws.api_members(&server, None, &local(&server, n), &[])
            .into_iter()
            .map(|i| format!("{} {}", i.name, i.ty.unwrap_or_default()))
            .collect::<Vec<_>>()
    };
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
    let text = format!(
        "{src}print(all.)
print(all.price)
all.note = 'sold out'
for _, row in ipairs(MySQL.query.await('SELECT * FROM shop_items', {{}})) do print(row.price, row.zzz) end
"
    );
    let p = crate::parse(&text);
    let n = crate::names(&p, &text);
    let cx = || crate::FileCtx {
        game: crate::library::Game::Gta5,
        bridge: Default::default(),
        side: FileSide::Server,
        ws: Some((&ws, &server)),
    };
    let o = crate::TextSize::from((text.find("all.)").unwrap() + 4) as u32);
    let mut labels: Vec<String> = crate::complete(&p, &n, &text, o, cx())
        .map(|c| c.items)
        .unwrap_or_default()
        .into_iter()
        .map(|i| i.label)
        .collect();
    labels.sort();
    assert_eq!(labels, ["added", "name", "note", "price", "stock"]);
    let hover = |at: usize| {
        crate::hover(&p, &n, &text, crate::TextSize::from(at as u32), cx()).map(|h| h.markdown).unwrap_or_default()
    };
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
    write(
        &root,
        "db/fxmanifest.lua",
        "server_script 'server.lua'
",
    );
    write(
        &root,
        "db/install.sql",
        "CREATE TABLE IF NOT EXISTS `shop_items` (
  `name` VARCHAR(50) NOT NULL,
  `price` DECIMAL(10,2) NOT NULL,
  `stock` INT NULL,
  PRIMARY KEY (`name`)
);
",
    );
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
    let fields: Vec<&str> = crate::workspace::lint_file(&ws, &server, &p, src, &names, &strict)
        .into_iter()
        .filter(|l| l.code == "undefined-field")
        .map(|l| &src[l.range])
        .collect();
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
    write(
        &root,
        "app/c.lua",
        "RegisterNetEvent('app:openShop', function() end)\nRegisterNetEvent('app:Ready')\nAddEventHandler('app:Ready', function() end)\n",
    );
    let text = "TriggerClientEvent('app:OpenShop', -1)\nTriggerClientEvent('\"app:openShop', -1)\nTriggerClientEvent('app:openShop', -1)\nTriggerEvent('app:onReady')\nTriggerEvent('app:READY')\nTriggerEvent('app:nothing')\nlocal TriggerEvent = print\nTriggerEvent('app:ready')\n";
    write(&root, "app/s.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let path = root.join("app/s.lua");
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let found: Vec<(usize, String)> =
        crate::workspace::lint_file(&ws, &path, &p, text, &n, &crate::lint::LintConfig::default())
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
    write(
        &root,
        "db/install.sql",
        "CREATE TABLE `shop_items` (`name` VARCHAR(50) NOT NULL, `price` DECIMAL(10,2) NOT NULL, PRIMARY KEY (`name`));\n",
    );
    let text = "RegisterNetEvent('x', function()\n    local rows = MySQL.query.await('SELECT name, price FROM shop_items', {})\n    for _, row in ipairs(rows) do\n        print(row.A)\n    end\n    print(rows[1].B)\n    local first = rows[1]\n    print(first.C)\n    print(rows.D)\n    for k, v in pairs(rows) do print(v.E, k) end\nend)\n";
    write(&root, "db/server.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let server = root.join("db/server.lua");
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let cx = || crate::FileCtx {
        game: crate::library::Game::Gta5,
        bridge: Default::default(),
        side: FileSide::Server,
        ws: Some((&ws, &server)),
    };
    let labels = |mark: &str| {
        let o = crate::TextSize::from(text.find(mark).unwrap() as u32);
        let mut l: Vec<String> = crate::complete(&p, &n, text, o, cx())
            .map(|c| c.items)
            .unwrap_or_default()
            .into_iter()
            .map(|i| i.label)
            .collect();
        l.sort();
        l
    };
    for mark in ["A)", "B)", "C)", "E,"] {
        assert_eq!(labels(mark), ["name", "price"], "{mark}");
    }
    assert!(!labels("D)").iter().any(|l| l == "[]"));
    let hover = |at: usize| {
        crate::hover(&p, &n, text, crate::TextSize::from(at as u32), cx()).map(|h| h.markdown).unwrap_or_default()
    };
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
    let found: Vec<(&str, &str)> =
        crate::workspace::lint_file(&ws, &path, &p, manifest, &n, &crate::lint::LintConfig::default())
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
    write(
        &root,
        "mycore/fxmanifest.lua",
        "server_scripts { 'server/main.lua', 'server/functions.lua' }\nclient_script 'client/main.lua'\n",
    );
    write(
        &root,
        "mycore/server/main.lua",
        "Core = {}\nCore.Functions = {}\nCore.Players = {}\nexports('GetCoreObject', function() return Core end)\n",
    );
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
    write(
        &root,
        "newcore/bridge/functions.lua",
        "local functions = {}\n---@deprecated use lib.notify\nfunction functions.Notify(text) end\nreturn functions\n",
    );
    write(
        &root,
        "newcore/bridge/main.lua",
        "local compat = {}\ncompat.Functions = require 'bridge.functions'\nlocal createExport = require 'bridge.export'\ncreateExport('GetCoreObject', function() return compat end)\n",
    );
    write(&root, "oxl/fxmanifest.lua", "shared_script 'resource/init.lua'\nfiles { 'init.lua', 'imports/**' }\n");
    write(&root, "oxl/init.lua", "lib = setmetatable({ name = 'oxl' }, {})\n");
    write(
        &root,
        "oxl/imports/notify/client.lua",
        "---Shows a notification.\nfunction lib.notify(data) end\nreturn lib.notify\n",
    );
    write(
        &root,
        "oxl/imports/callback/server.lua",
        "lib.callback = {}\nfunction lib.callback.register(name, cb) end\n",
    );
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_script '@oxl/init.lua'\nclient_script 'client.lua'\nserver_script 'server.lua'\n",
    );
    write(&root, "app/client.lua", "lib.notify({})\n");
    write(
        &root,
        "app/server.lua",
        "local C = exports.mycore:GetCoreObject()\nlocal Q = exports['oldcore']:GetCoreObject()\n",
    );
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
    assert_eq!(
        (s[0].name.as_str(), s[0].container.as_str(), s[0].kind),
        ("GetPlayer", "Core.Functions", WsSymbolKind::Function),
        "{s:?}"
    );
    assert!(
        ws.symbols("GetCoreObject", 10)
            .iter()
            .any(|s| s.kind == WsSymbolKind::Export && s.container == "exports.mycore")
    );
    assert!(ws.symbols("", 10).is_empty());
    let r = ws.export_resources();
    assert!(["mycore", "newcore", "oldcore"].iter().all(|n| r.contains(&n.to_string())), "{r:?}");
    assert!(ws.has_deprecated("OldGet") && ws.has_deprecated("Notify"));

    // The editor features over the same workspace, on unsaved text (`$`: cursor).
    let cx = crate::FileCtx {
        game: crate::library::Game::Gta5,
        bridge: Default::default(),
        side: FileSide::Server,
        ws: Some((&ws, &server)),
    };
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
    assert!(
        h.markdown.contains("function GetPlayer(source)")
            && h.markdown.contains("Gets a player.")
            && h.markdown.contains("mycore/server/functions.lua:2"),
        "{}",
        h.markdown
    );
    let (file, _) = crate::api_definition(&p, &n, &text, o, &ws, &server).unwrap();
    assert!(file.ends_with("functions.lua"));
    let o = crate::TextSize::from(text.rfind("GetCoreObject").unwrap() as u32);
    let h = crate::hover(&p, &n, &text, o, cx).unwrap();
    assert!(h.markdown.contains("exports['mycore']:GetCoreObject()"), "{}", h.markdown);

    // The workspace rules.
    let text = "local C = exports.mycore:GetCoreObject()\nC.Functions.OldGet(1)\nexports.mycore:GetPlayr(1)\nexports.mycore:ClientOnly()\nexports.oldcore:GetCoreObject()\nexports.newcore:GetCoreObject()\nexports.nowhere:Anything()\n";
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let found: Vec<(&str, &str, String)> =
        crate::workspace::lint_file(&ws, &server, &p, text, &n, &crate::lint::LintConfig::default())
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
    write(
        &root,
        "core/fxmanifest.lua",
        "server_script 's.lua'
",
    );
    let mut text = String::from(
        "local core = exports['core']
",
    );
    for i in 0..20 {
        text.push_str(&format!(
            "core.registerExport('E{i}', function(a) end)
exports('D{i}', function(a) end)
"
        ));
    }
    write(&root, "core/s.lua", &text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let q = Q::new(&ws, None);
    let raw = q.exports_raw("core").unwrap();
    let used = BUDGET - q.budget.get();
    assert!(used < 200, "budget used: {used}");
    assert!(
        (0..20).all(|i| raw.1.iter().any(|m| m.name == format!("D{i}"))),
        "{:?}",
        raw.1.iter().map(|m| &m.name).collect::<Vec<_>>()
    );
    std::fs::remove_dir_all(&root).unwrap();
}

/// What a resource deprecates for others is a hint inside it (ox_lib's
/// `lib.vehicle`), still struck through; other resources get the warning.
#[test]
fn deprecated_inside_its_own_resource() {
    let root = std::env::temp_dir().join(format!("cfx-owndep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "lib/fxmanifest.lua",
        "shared_scripts { 'defs.lua', 'use.lua' }
",
    );
    write(
        &root,
        "lib/defs.lua",
        "Lib = {}
---@deprecated
Lib.old = {}
---@deprecated
function OldThing() end
",
    );
    let text = "local a = Lib.old
OldThing()
";
    write(&root, "lib/use.lua", text);
    let ws = Workspace::scan(std::slice::from_ref(&root));
    let p = crate::parse(text);
    let n = crate::names(&p, text);
    let found: Vec<(&str, crate::lint::Severity)> =
        crate::workspace::lint_file(&ws, &root.join("lib/use.lua"), &p, text, &n, &crate::lint::LintConfig::default())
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
    write(
        &root,
        "core/src/server/types.ts",
        "export interface Item { name: string; count: number }\nexport type Mode = 'add' | 'remove';\nexport interface Opts { a: number }\n",
    );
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
    write(
        &root,
        "core/src/server/alias.ts",
        "import { type Mode as M } from './types';\nexports('Named', (m: M) => {});\n",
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
    write(
        &root,
        "core/fxmanifest.lua",
        "client_script 'dist/client.js'
server_script 'dist/server.js'
",
    );
    write(&root, "core/tsconfig.json", "{}");
    write(
        &root,
        "core/dist/server.js",
        "(()=>{var e=n=>exports(n,()=>1)})();
",
    );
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
    write(
        &root,
        "core/node_modules/x/index.ts",
        "registerExport('Hidden', () => 1);
",
    );
    write(
        &root,
        "app/fxmanifest.lua",
        "client_script 'c.lua'
server_script 's.lua'
",
    );
    write(
        &root,
        "app/s.lua",
        "RegisterNetEvent('core:pay', function(a) end)
",
    );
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
    let found: Vec<&str> =
        crate::workspace::lint_file(&ws, &root.join("app/c.lua"), &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code.starts_with("fivem/event-") || l.code.contains("export"))
            .map(|l| l.code)
            .collect();
    assert!(found.is_empty(), "{found:?}");
    // An edited, a new and a deleted TypeScript file are read again; a
    // file `index` skips changes nothing.
    let mut ws = ws;
    let money = root.join("core/resource/server/money.ts");
    std::fs::write(
        &money,
        "registerExport('Pay', (n: number) => 1);
",
    )
    .unwrap();
    assert!(ws.update_ts(&money));
    let names = |ws: &Workspace| {
        let mut v: Vec<String> =
            ws.exports_of(&root.join("app/s2.lua"), "core").unwrap().items.into_iter().map(|i| i.name).collect();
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
    write(
        &root,
        "core/resource/client/x.ts",
        "registerExport('Show', () => 1);
",
    );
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
    // An escrow file's text is never parsed: its locals are not seen, the
    // workspace's globals still are.
    let local = "local t = { b = 1 }\n";
    assert_eq!(names(&ws.members_of_expression(&file, local, "t").unwrap_or_default()), ["b"]);
    let escrow = format!("FXAP\u{1}{local}");
    assert!(ws.members_of_expression(&file, &escrow, "t").is_none());
    assert_eq!(names(&ws.members_of_expression(&file, &escrow, "A1").unwrap_or_default()), ["a"]);
    let overview = ws.globals_overview(&file, &escrow, &["A1".to_string()]);
    assert_eq!(names(&overview[0].1), ["a"]);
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
    let got: Vec<(&str, &str)> =
        lints.iter().filter(|l| l.code.ends_with("-parameter")).map(|l| (l.code, &text[l.range])).collect();
    // `@lib/l.lua` in the manifest makes `Lib.one` part of the resource.
    assert_eq!(got, [("missing-parameter", "both(1)"), ("redundant-parameter", "3"), ("redundant-parameter", "2")]);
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
    write(
        &root,
        "lib/e.lua",
        "---@class LibApi\n---@field listed fun(): string\nlocal Api = {}\n---@return string\nfunction Api.written() return '' end\nApi.listed = function() return '' end\n---@return LibApi\nlocal function get() return Api end\nexports('Api', get)\n",
    );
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
        crate::workspace::lint_file(&ws, &file, &p, text, &n, config)
            .iter()
            .filter(|l| l.code == "invisible")
            .map(|l| &text[l.range])
            .collect()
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
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_scripts { 'a.lua', 'b.lua' }
",
    );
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
        crate::workspace::lint_file(&ws, &root.join(file), &p, text, &n, config)
            .iter()
            .filter(|l| l.code == "invisible")
            .map(|l| text[l.range].to_string())
            .collect()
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
    let config = crate::lint::LintConfig {
        private_names: vec!["_i*".into(), "_c*".into(), "_n*".into(), "_u*".into()],
        ..Default::default()
    };
    let got: Vec<&str> = crate::workspace::lint_file(&ws, &file, &p, text, &n, &config)
        .iter()
        .filter(|l| l.code == "invisible")
        .map(|l| &text[l.range])
        .collect();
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
    let got: Vec<(&str, &str)> = lints
        .iter()
        .filter(|l| matches!(l.code, "different-requires" | "inject-field"))
        .map(|l| (l.code, &text[l.range]))
        .collect();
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
    let unknown: Vec<&str> = crate::workspace::lint_file(&ws, &file, &p, text, &n, &strict)
        .into_iter()
        .filter(|l| l.code == "no-unknown")
        .map(|l| &text[l.range])
        .collect();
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
        crate::workspace::lint_file(&ws, &file, &p, text, &n, &crate::lint::LintConfig::default())
            .iter()
            .filter(|l| l.code == "inject-field")
            .map(|l| text[l.range].to_string())
            .collect()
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
    let codes: Vec<(&str, &str, &str)> = found
        .iter()
        .filter(|l| matches!(l.code, "param-type-mismatch" | "assign-type-mismatch"))
        .map(|l| (l.code, &b[l.range], l.message.as_str()))
        .collect();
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
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_script 'a.lua'
",
    );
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
        crate::workspace::lint_file(&ws, &file, &p, text, &n, config)
            .iter()
            .filter(|l| l.code == "undefined-field")
            .map(|l| text[l.range].to_string())
            .collect()
    };
    assert_eq!(undefined(&crate::lint::LintConfig::default()), ["upper", "nope", "nmae", "b"]);
    // LuaLS's own switches (nil checked) do not turn these on: `cfx.strict` does.
    assert_eq!(
        undefined(&crate::lint::LintConfig { weak_nil_check: Some(false), luals_compat: true, ..Default::default() }),
        ["upper", "nope", "nmae", "b"]
    );
    // `t.b`: with `cfx.strict` a table built from named fields is closed.
    assert_eq!(
        undefined(&crate::lint::LintConfig { strict: true, ..Default::default() }),
        ["r", "secs", "upper", "nope", "nmae", "b", "b"]
    );
    // The union's classes declared in another file of the resource.
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_scripts { 't.lua', 'u.lua' }
",
    );
    write(
        &root,
        "app/t.lua",
        "---@class UA
---@field kind 'a'
---@field r number

---@class UB
---@field kind 'b'
---@field s number
",
    );
    let other = "---@param x UA|UB
local function h(x) return x.r end
print(h)
";
    write(&root, "app/u.lua", other);
    let ws2 = Workspace::scan(std::slice::from_ref(&root));
    let (p2, n2) = (crate::parse(other), crate::names(&crate::parse(other), other));
    let found: Vec<&str> = crate::workspace::lint_file(
        &ws2,
        &root.join("app/u.lua"),
        &p2,
        other,
        &n2,
        &crate::lint::LintConfig { strict: true, ..Default::default() },
    )
    .iter()
    .filter(|l| l.code == "undefined-field")
    .map(|l| &other[l.range])
    .collect();
    assert_eq!(found, ["r"]);
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_script 'a.lua'
",
    );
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
    let got: Vec<&str> = crate::workspace::lint_file(&ws, &file, &p, text, &n, &crate::lint::LintConfig::default())
        .iter()
        .filter(|l| l.code == "undefined-field")
        .map(|l| &text[l.range])
        .collect();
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
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_script 'a.lua'
",
    );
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
        crate::workspace::lint_file(&ws, &file, &p, text, &n, config)
            .iter()
            .filter(|l| l.code == "inject-field")
            .map(|l| text[l.range].to_string())
            .collect()
    };
    assert!(excess(&crate::lint::LintConfig::default()).is_empty());
    assert!(
        excess(&crate::lint::LintConfig { check_table_shape: true, luals_compat: true, ..Default::default() })
            .is_empty()
    );
    assert_eq!(
        excess(&crate::lint::LintConfig { strict: true, ..Default::default() }),
        ["extra", "other", "typo", "bad", "color"]
    );
    // A class of another file of the resource.
    write(
        &root,
        "app/fxmanifest.lua",
        "shared_scripts { 't.lua', 'b.lua' }
",
    );
    write(
        &root,
        "app/t.lua",
        "---@class EOther
---@field id number
",
    );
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
    let found: Vec<&str> = crate::workspace::lint_file(
        &ws,
        &file2,
        &p2,
        other,
        &n2,
        &crate::lint::LintConfig { strict: true, ..Default::default() },
    )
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
    let found: Vec<&str> =
        crate::workspace::lint_file(&ws, &root.join("app/a.lua"), &p, text, &n, &crate::lint::LintConfig::default())
            .into_iter()
            .filter(|l| l.code == "assign-type-mismatch")
            .map(|l| &text[l.range])
            .collect();
    assert_eq!(found, ["s", "t"]);
    std::fs::remove_dir_all(&root).unwrap();
}
