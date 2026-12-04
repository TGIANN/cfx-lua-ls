//! The `ox_lib` plugin: the globals of its `init.lua` (its start modules, such as
//! `Class`, are read from ox_lib's own `require.lua`).

mod lint;

use crate::lint::{Linter, Severity};
use crate::plugin::{Plugin, Rule};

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

    fn lint_node(&self, l: &mut Linter<'_>, n: &cfx_lua_syntax::SyntaxNode) {
        lint::node(l, n);
    }
}

const RULES: &[Rule] = &[
    Rule { code: "ox/missing-locale", severity: Some(Severity::Warning), doc: "`locale('key')` with a key none of the resource's `locales/*.json` files has: ox_lib returns the key itself." },
    Rule { code: "ox/cache-ped", severity: Some(Severity::Information), doc: "ox_lib keeps the local ped in `cache.ped`." },
    Rule { code: "ox/cache-playerid", severity: Some(Severity::Information), doc: "ox_lib keeps the local player id in `cache.playerId`." },
    Rule { code: "ox/cache-serverid", severity: Some(Severity::Information), doc: "ox_lib keeps the local player's server id in `cache.serverId`." },
    Rule { code: "ox/cache-vehicle", severity: Some(Severity::Information), doc: "ox_lib keeps the local player's vehicle in `cache.vehicle` (`false` on foot, not `0`)." },
    Rule { code: "ox/cache-weapon", severity: Some(Severity::Hint), doc: "ox_lib keeps the current weapon in `cache.weapon` (`false` when unarmed)." },
    Rule { code: "ox/cache-resource", severity: Some(Severity::Information), doc: "ox_lib keeps the resource name in `cache.resource`." },
    Rule { code: "ox/request-asset", severity: Some(Severity::Information), doc: "A request-and-wait loop for a model / dict / asset: `lib.requestModel` and friends do it with a timeout." },
    Rule { code: "ox/callback", severity: Some(Severity::Hint), doc: "Framework callbacks (ESX / QBCore): `lib.callback` / `lib.callback.register`." },
    Rule { code: "ox/notify", severity: Some(Severity::Hint), doc: "Native or framework notifications: `lib.notify`." },
    Rule { code: "ox/text-ui", severity: Some(Severity::Hint), doc: "Per-frame help text: `lib.showTextUI` / `lib.hideTextUI`." },
    Rule { code: "ox/progress", severity: Some(Severity::Hint), doc: "Framework progress bars: `lib.progressBar` / `lib.progressCircle`." },
    Rule { code: "ox/closest", severity: Some(Severity::Hint), doc: "Entity pool scans and framework closest-entity helpers: `lib.getClosest*` / `lib.getNearby*`." },
    Rule { code: "ox/keybind", severity: Some(Severity::Hint), doc: "Key polling in a loop or `RegisterKeyMapping`: `lib.addKeybind`." },
    Rule { code: "ox/add-command", severity: Some(Severity::Hint), doc: "Manual `chat:addSuggestion`: `lib.addCommand` registers the command with its suggestion and permissions." },
    Rule { code: "ox/raycast", severity: Some(Severity::Hint), doc: "Hand-rolled shape tests: `lib.raycast.fromCoords` / `lib.raycast.cam`." },
];
