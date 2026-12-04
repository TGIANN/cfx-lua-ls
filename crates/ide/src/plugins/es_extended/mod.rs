//! The `es_extended` (ESX) plugin: its imports, locale and usable items.

use crate::lint::Severity;
use crate::plugin::{Plugin, Rule};

pub(crate) struct EsExtended;

impl Plugin for EsExtended {
    fn name(&self) -> &'static str {
        "es_extended"
    }

    fn data(&self) -> &'static str {
        include_str!("plugin.json")
    }

    fn rules(&self) -> &'static [Rule] {
        RULES
    }
}

const RULES: &[Rule] = &[
    Rule { code: "esx/missing-locale", severity: Some(Severity::Warning), doc: "`_U('key')` / `TranslateCap('key')` with a key none of the resource's ESX locale tables has: ESX shows `Translation [<lang>][key] does not exist`." },
    Rule { code: "esx/incomplete-locale", severity: Some(Severity::Hint), doc: "`_U('key')` with a key one ESX locale of the resource has and another lacks: with that language ESX shows `Translation [<lang>][key] does not exist`. Only keys the code asks for count." },
    Rule { code: "esx/shared-object-event", severity: Some(Severity::Information), doc: "`TriggerEvent('esx:getSharedObject', cb)` where the workspace's `es_extended` exports `getSharedObject`: ESX Legacy imports ESX with the export or `@es_extended/imports.lua`; the event is kept for old scripts and 1.12 prints a warning on every use." },
];
