//! The `ox_lib` plugin: the globals of its `init.lua` (its start modules, such as
//! `Class`, are read from ox_lib's own `require.lua`).

mod lint;
mod locale;
mod modules;

use crate::fx::HashSet;
use crate::lint::{Context, Linter, Severity};
use crate::manifest::FileSide;
use crate::plugin::{Plugin, Rule};
use crate::workspace::query::{Cx, FileCx, Q};
use crate::workspace::{FileInfo, Workspace};
use std::path::Path;

pub(crate) struct OxLib;

impl Plugin for OxLib {
    fn name(&self) -> &'static str {
        "ox_lib"
    }

    fn data(&self) -> &'static str {
        include_str!("plugin.json")
    }

    fn rules(&self) -> &'static [Rule] {
        RULES
    }

    /// `lib.callback.register(name, fn)` / `lib.callback.await(name, ...)` /
    /// `lib.callback(name, delay, function(result) end, ...)`: ox_lib sends
    /// the call as the net event `__ox_cb_<name>`.
    fn callback_call(&self, callee: &str) -> Option<crate::plugin::CallbackCall> {
        let (register, skip, result_arg) = match callee {
            "lib.callback.register" => (true, 2, None),
            "lib.callback.await" => (false, 2, None),
            "lib.callback" => (false, 3, Some(2)),
            _ => return None,
        };
        Some(crate::plugin::CallbackCall {
            register,
            prefix: "__ox_cb_",
            skip,
            shift: (1, Some(0)),
            returns: true,
            optional_cb: false,
            result_arg,
        })
    }

    fn lint_node(&self, l: &mut Linter<'_>, n: &cfx_lua_syntax::SyntaxNode) {
        lint::node(l, n);
    }

    fn member_globals(&self) -> &'static [&'static str] {
        &["lib"]
    }

    /// What ox_lib sets on its own `lib` (`resource/**`) is exported, and an
    /// importer's `lib.x` falls back to that export; `lib.<module>` is also its
    /// module's files.
    fn global_files<'a>(
        &self,
        q: &Q<'a>,
        path: &[String],
        res: Option<usize>,
        side: FileSide,
        files: &[&'a str],
        out: &mut Vec<(&'a str, Cx)>,
    ) {
        let Some(ox) = modules::ox_lib(q, files) else { return };
        if Some(ox) != res {
            let module = |f: &&str| q.file_place(f).is_some_and(|(_, rel)| rel.starts_with("imports/"));
            for f in q.state_files(Some(ox), side).iter().copied().filter(|f| !module(f)) {
                out.push((f, Cx { file: f.to_string(), res: Some(ox), side }));
            }
        }
        if let Some(module) = path.first() {
            for f in modules::module_files(q, ox, module, side) {
                out.push((f, Cx { file: f.to_string(), res, side }));
            }
        }
    }

    /// ox_lib's lazily loaded modules.
    fn lazy_fields<'a>(&self, q: &Q<'a>, side: FileSide, files: &[&'a str]) -> Vec<(&'a str, &'a str)> {
        modules::ox_lib(q, files).map(|ox| modules::modules(q, ox, side)).unwrap_or_default()
    }

    /// ox_lib's start modules (`Class`) in every state that loads it. A
    /// module's file of the other side is not one: `lib.<name>` loads
    /// `imports/<name>/<lib.context>.lua`, though its manifest lists the client
    /// files under `files`, which every side would otherwise see.
    fn state_files<'a>(&self, q: &Q<'a>, side: FileSide, files: &mut Vec<&'a str>) {
        if let Some(ox) = modules::ox_lib(q, files) {
            files.retain(|f| modules::runs_on(q, ox, f, side));
            files.extend(modules::startup_modules(q, ox));
        }
    }

    fn init_runs(&self, root: &Path, entry: &str, _side: crate::manifest::FileSide) -> Vec<String> {
        if entry.eq_ignore_ascii_case("init.lua") { modules::startup_paths(root) } else { Vec::new() }
    }

    /// `ox/missing-locale`: `locale('key')` with a key none of the
    /// resource's `locales/*.json` has.
    fn file_lints(&self, f: &FileCx<'_>, push: &mut dyn FnMut(&'static str, crate::TextRange, String)) {
        use cfx_lua_syntax::SyntaxKind::*;
        let mut locale_keys: Option<Option<HashSet<String>>> = None;
        for n in f.parse.syntax().descendants().filter(|n| n.kind() == CALL_EXPR) {
            if let Some(callee) = n.first_child().filter(|c| c.kind() == NAME_EXPR)
                && &f.text[callee.text_range()] == "locale"
                && callee.first_token().is_some_and(|t| crate::api::is_global(f.names, t.text_range()))
                && let Some(first) = n.children().find(|c| c.kind() == ARG_LIST).and_then(|a| a.children().next())
                && first.kind() == LITERAL_EXPR
                && let Some(key) = crate::util::unquote(f.text[first.text_range()].trim())
                && let Some(keys) = locale_keys.get_or_insert_with(|| locale::locale_keys(f.ws, f.cx)).as_ref()
                && !keys.contains(key)
            {
                push(
                    "ox/missing-locale",
                    first.text_range(),
                    format!("No locale file of the resource has `{key}`: `locale` returns the key itself."),
                );
            }
        }
    }

    /// The manifest loads `@ox_lib/init.lua` for the file's side, or the file is
    /// ox_lib's own.
    fn active(&self, ws: &Workspace, path: &Path, info: &FileInfo) -> bool {
        ws.loads_import(path, "@ox_lib/init.lua")
            || info.resource.as_deref().is_some_and(|r| r.eq_ignore_ascii_case("ox_lib"))
    }

    fn local_ped(&self, ctx: &Context<'_>) -> Option<&'static str> {
        (ctx.side == FileSide::Client).then_some("cache.ped")
    }

    /// The values `resource/cache/client.lua` keeps with `cache:set(key, v)`:
    /// a handle, or `false` when there is none.
    fn global_field(&self, path: &str) -> Option<crate::luacats::DocType> {
        use crate::luacats::DocType;
        let int = || DocType::Name("integer".into());
        match path {
            "cache.ped" | "cache.playerId" | "cache.serverId" => Some(int()),
            "cache.vehicle" | "cache.seat" | "cache.weapon" | "cache.mount" => {
                Some(DocType::Union(vec![int(), DocType::Bool(false)]))
            }
            _ => None,
        }
    }

    /// The callbacks ox_lib's code types only as `function` (`lib.callback.register`)
    /// or not at all (`lib.onCache`), as its documentation gives them.
    fn callback_type(&self, callee: &str, arg: usize, side: FileSide) -> Option<crate::luacats::DocType> {
        let ty = match (callee, arg) {
            // What the other side sends: typed by hand, as a net event's.
            ("lib.callback.register", 1) => match side {
                FileSide::Server => "fun(source: integer, ...): ...",
                _ => "fun(...): ...",
            },
            ("lib.onCache", 1) => "fun(value: any, oldValue: any)",
            _ => return None,
        };
        crate::luacats::parse_type(ty)
    }

    /// `lib.raycast.*`: its docs give `hit` as `boolean`, but it returns the
    /// shape test's `hit`, which FiveM gives Lua as `0` or `1`.
    fn fixed_returns(&self, callee: &str) -> Option<Vec<crate::luacats::DocType>> {
        use crate::luacats::DocType;
        if !matches!(callee, "lib.raycast.fromCoords" | "lib.raycast.fromCamera" | "lib.raycast.cam") {
            return None;
        }
        let name = |n: &str| DocType::Name(n.to_string());
        Some(vec![name("integer"), name("integer"), name("vector3"), name("vector3"), name("integer")])
    }

    /// `ox/cache-ped` and `ox/cache-playerid` report these.
    fn covers_native(&self, name: &str) -> bool {
        matches!(name, "PlayerPedId" | "PlayerId")
    }

    /// `lib.load` / `lib.require`.
    fn loads_code(&self, text: &str) -> bool {
        text.contains("lib.load(") || text.contains("lib.require(")
    }

    /// `Zones`: `imports/zones/shared.lua` sets `_ENV.Zones` once `lib.zones`
    /// is first used, so code reads it as `if Zones then`.
    fn defines_global(&self, name: &str) -> bool {
        matches!(name, "lib" | "cache" | "Zones")
    }

    fn missing_global_hint(&self, name: &str) -> Option<&'static str> {
        matches!(name, "lib" | "cache").then_some(
            " ox_lib is not loaded for this file: add '@ox_lib/init.lua' to shared_scripts in fxmanifest.lua.",
        )
    }

    /// `cache.resource`: ox_lib's `GetCurrentResourceName()`.
    fn own_resource_name(&self, expr: &str) -> bool {
        expr == "cache.resource"
    }
}

const RULES: &[Rule] = &[
    Rule {
        code: "ox/missing-locale",
        severity: Some(Severity::Warning),
        doc: "`locale('key')` with a key none of the resource's `locales/*.json` files has: ox_lib returns the key itself.",
    },
    Rule {
        code: "ox/cache-ped",
        severity: Some(Severity::Information),
        doc: "ox_lib keeps the local ped in `cache.ped`.",
    },
    Rule {
        code: "ox/cache-playerid",
        severity: Some(Severity::Information),
        doc: "ox_lib keeps the local player id in `cache.playerId`.",
    },
    Rule {
        code: "ox/cache-serverid",
        severity: Some(Severity::Information),
        doc: "ox_lib keeps the local player's server id in `cache.serverId`.",
    },
    Rule {
        code: "ox/cache-vehicle",
        severity: Some(Severity::Information),
        doc: "ox_lib keeps the local player's vehicle in `cache.vehicle` (`false` on foot, not `0`).",
    },
    Rule {
        code: "ox/cache-weapon",
        severity: Some(Severity::Hint),
        doc: "ox_lib keeps the current weapon in `cache.weapon` (`false` when unarmed).",
    },
    Rule {
        code: "ox/cache-resource",
        severity: Some(Severity::Information),
        doc: "ox_lib keeps the resource name in `cache.resource`.",
    },
    Rule {
        code: "ox/request-asset",
        severity: Some(Severity::Information),
        doc: "A request-and-wait loop for a model / dict / asset that does nothing else: `lib.requestModel` and friends do it with a timeout.",
    },
    Rule {
        code: "ox/callback",
        severity: Some(Severity::Hint),
        doc: "Framework callbacks (ESX / QBCore): `lib.callback` / `lib.callback.register`.",
    },
    Rule { code: "ox/notify", severity: Some(Severity::Hint), doc: "Native or framework notifications: `lib.notify`." },
    Rule {
        code: "ox/text-ui",
        severity: Some(Severity::Hint),
        doc: "Per-frame help text: `lib.showTextUI` / `lib.hideTextUI`.",
    },
    Rule {
        code: "ox/progress",
        severity: Some(Severity::Hint),
        doc: "Framework progress bars: `lib.progressBar` / `lib.progressCircle`.",
    },
    Rule {
        code: "ox/closest",
        severity: Some(Severity::Hint),
        doc: "Entity pool scans that measure distances (`#(a - b)`, `GetDistanceBetweenCoords`, `Vdist` in the function after the scan; not a pool filtered by owner or class) and framework closest-entity helpers: `lib.getClosest*` / `lib.getNearby*`.",
    },
    Rule {
        code: "ox/keybind",
        severity: Some(Severity::Hint),
        doc: "Key polling in a loop or `RegisterKeyMapping`: `lib.addKeybind`; not in a loop that draws, blocks controls or calls a `*ThisFrame` native every frame anyway.",
    },
    Rule {
        code: "ox/add-command",
        severity: Some(Severity::Hint),
        doc: "Manual `chat:addSuggestion` in a server file that does not use `lib.addCommand` (server only), which registers the command with its suggestion and permissions.",
    },
    Rule {
        code: "ox/raycast",
        severity: Some(Severity::Hint),
        doc: "Hand-rolled asynchronous shape tests: `lib.raycast.fromCoords` / `lib.raycast.cam`.",
    },
];
