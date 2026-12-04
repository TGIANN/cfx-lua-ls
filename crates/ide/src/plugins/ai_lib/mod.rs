//! The `ai-lib` plugin: ai-lib's init.lua global.

mod lint;

use crate::lint::{Linter, Severity};
use crate::workspace::{FileInfo, Workspace};
use std::path::Path;
use crate::plugin::{Plugin, Rule};

pub(crate) struct AiLib;

impl Plugin for AiLib {
    fn name(&self) -> &'static str {
        "ai-lib"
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

    /// `aiLib` is ai-lib's in the file's state (`@ai-lib/init.lua` or a copy).
    fn active(&self, ws: &Workspace, path: &Path, info: &FileInfo) -> bool {
        !info.manifest && ws.uses_ai_lib(path)
    }
}

const RULES: &[Rule] = &[
    Rule { code: "ai/wrong-side", severity: Some(Severity::Error), doc: "`aiLib.<name>` in a client file where ai-lib has the module only for the server (`lua/server/<name>.lua`, no `lua/client/` or `lua/shared/` file), or the reverse: ai-lib raises an error on first use." },
    Rule { code: "ai/cache-ped", severity: Some(Severity::Information), doc: "`PlayerPedId()` where ai-lib keeps the ped in `aiLib.cache.ped`." },
    Rule { code: "ai/cache-playerid", severity: Some(Severity::Information), doc: "`PlayerId()` where ai-lib keeps it in `aiLib.cache.playerId`." },
    Rule { code: "ai/cache-serverid", severity: Some(Severity::Information), doc: "`GetPlayerServerId(PlayerId())` where ai-lib keeps it in `aiLib.cache.serverId`." },
    Rule { code: "ai/cache-vehicle", severity: Some(Severity::Information), doc: "`GetVehiclePedIsIn(<own ped>, false)` where ai-lib keeps it in `aiLib.cache.vehicle` (`false` on foot, not `0`)." },
    Rule { code: "ai/cache-weapon", severity: Some(Severity::Hint), doc: "`GetSelectedPedWeapon(<own ped>)` where ai-lib keeps it in `aiLib.cache.weapon` (`false` when unarmed)." },
];
