//! The `qb-core` plugin: its locale and item calls.

mod lint;

use crate::lint::{Linter, Severity};
use crate::plugin::{Plugin, Rule};

pub(crate) struct QbCore;

impl Plugin for QbCore {
    fn name(&self) -> &'static str {
        "qb-core"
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
    Rule { code: "qb/missing-locale", severity: Some(Severity::Warning), doc: "`Lang:t('key')` with a key none of the resource's `Locale:new` phrases has: qb-core prints a warning and returns the key itself." },
    Rule { code: "qb/unchecked-player", severity: Some(Severity::Information), doc: "A QBCore / Qbox player from `Functions.GetPlayer`, `GetPlayerByCitizenId` or the qbx_core exports, used before a nil check: both return `nil` for a player who is not loaded or has left." },
    Rule { code: "qb/core-object-event", severity: Some(Severity::Warning), doc: "`TriggerEvent('QBCore:GetObject', cb)` where the workspace's `qb-core` (qbx_core on Qbox) is fully known and no file handles the event: the callback never runs." },
];
