//! Packs: what the linter knows about a framework or library as plain data, so a
//! system can be taught without changing the server. A pack is a JSON file
//! (`docs/PACKS.md`); the built-in ones (`crates/ide/packs`) go through the same
//! reader as the ones a `.luarc.json` names in `cfx.packs`. A pack is data only:
//! it never runs code. Rules that need logic stay in the server.

use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock, RwLock};

/// The pack format this build reads.
pub const FORMAT: u64 = 1;

const BUILTIN: &[(&str, &str)] = &[
    ("ox_lib", include_str!("../packs/ox_lib.json")),
    ("ai-lib", include_str!("../packs/ai-lib.json")),
    ("oxmysql", include_str!("../packs/oxmysql.json")),
    ("es_extended", include_str!("../packs/es_extended.json")),
    ("qb-core", include_str!("../packs/qb-core.json")),
    ("qbx_core", include_str!("../packs/qbx_core.json")),
    ("tgiann-core", include_str!("../packs/tgiann-core.json")),
    ("ox_inventory", include_str!("../packs/ox_inventory.json")),
    ("tgiann-inventory", include_str!("../packs/tgiann-inventory.json")),
    ("qb-inventory", include_str!("../packs/qb-inventory.json")),
    ("common", include_str!("../packs/common.json")),
];

/// An inventory export that takes an item name: its argument on each side, and
/// whether a table of names is accepted too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemExport {
    pub server: Option<usize>,
    pub client: Option<usize>,
    pub list: bool,
}

/// Every pack in force, merged.
#[derive(Debug, Default)]
pub struct Packs {
    /// `@res/file` (lowercase) -> the globals it defines.
    pub imports: HashMap<String, HashSet<String>>,
    /// `A.b` -> the item name's argument, and whether a table of names is accepted.
    pub item_calls: HashMap<String, (usize, bool)>,
    /// Inventory resource (lowercase) -> export -> its item argument.
    pub inventories: HashMap<String, HashMap<String, ItemExport>>,
    /// Method names (lowercase) a server net event must not pass a client value to.
    pub net_arg_sinks: HashSet<String>,
}

fn builtin() -> &'static Vec<(String, Value)> {
    static B: OnceLock<Vec<(String, Value)>> = OnceLock::new();
    B.get_or_init(|| {
        BUILTIN
            .iter()
            .map(|(name, text)| (format!("built-in {name}"), serde_json::from_str(text).unwrap_or(Value::Null)))
            .collect()
    })
}

static CURRENT: RwLock<Option<Arc<Packs>>> = RwLock::new(None);

/// The packs in force: the built-in ones and the ones [`set_user`] gave last.
pub fn current() -> Arc<Packs> {
    if let Some(p) = CURRENT.read().ok().and_then(|c| c.clone()) {
        return p;
    }
    let p = Arc::new(merge(builtin().iter(), &mut Vec::new()));
    if let Ok(mut c) = CURRENT.write() {
        c.get_or_insert_with(|| p.clone());
    }
    p
}

/// Puts the user's packs (a label for messages, the JSON text) in force next to
/// the built-in ones; returns what was wrong with them (a broken pack is left
/// out, a wrong entry skipped).
pub fn set_user(packs: &[(String, String)]) -> Vec<String> {
    let mut errors = Vec::new();
    let user: Vec<(String, Value)> = packs
        .iter()
        .filter_map(|(label, text)| match serde_json::from_str::<Value>(text) {
            Ok(v) => Some((label.clone(), v)),
            Err(e) => {
                errors.push(format!("{label}: not JSON: {e}"));
                None
            }
        })
        .collect();
    let merged = merge(builtin().iter().chain(user.iter()), &mut errors);
    if let Ok(mut c) = CURRENT.write() {
        *c = Some(Arc::new(merged));
    }
    errors
}

fn merge<'a>(packs: impl Iterator<Item = &'a (String, Value)>, errors: &mut Vec<String>) -> Packs {
    let mut out = Packs::default();
    for (label, v) in packs {
        read(&mut out, label, v, errors);
    }
    out
}

fn arg(v: &Value) -> Option<usize> {
    v.as_u64().and_then(|n| usize::try_from(n).ok())
}

fn read(out: &mut Packs, label: &str, v: &Value, errors: &mut Vec<String>) {
    let Some(obj) = v.as_object() else {
        errors.push(format!("{label}: a pack is a JSON object"));
        return;
    };
    match obj.get("format").and_then(Value::as_u64) {
        Some(FORMAT) => {}
        Some(n) => {
            errors.push(format!("{label}: format {n}, this build reads format {FORMAT}"));
            return;
        }
        None => {
            errors.push(format!("{label}: \"format\": {FORMAT} is missing"));
            return;
        }
    }
    let mut bad = |what: String| errors.push(format!("{label}: {what}"));
    for (key, value) in obj {
        match key.as_str() {
            "format" | "name" | "description" | "$schema" => {}
            "imports" => {
                for (entry, names) in value.as_object().into_iter().flatten() {
                    let Some(list) = names.as_array().filter(|l| l.iter().all(Value::is_string)) else {
                        bad(format!("imports.{entry}: a list of global names"));
                        continue;
                    };
                    if !entry.starts_with('@') {
                        bad(format!("imports.{entry}: an entry is `@resource/file.lua`"));
                        continue;
                    }
                    out.imports.entry(entry.to_lowercase()).or_default().extend(list.iter().filter_map(Value::as_str).map(str::to_string));
                }
            }
            "itemCalls" => {
                for (path, spec) in value.as_object().into_iter().flatten() {
                    let parsed = match spec {
                        Value::Object(o) => o.get("arg").and_then(arg).map(|a| (a, o.get("list").and_then(Value::as_bool).unwrap_or(false))),
                        other => arg(other).map(|a| (a, false)),
                    };
                    match parsed {
                        Some(p) => {
                            out.item_calls.insert(path.clone(), p);
                        }
                        None => bad(format!("itemCalls.{path}: an argument index (0 = first) or {{ \"arg\": n, \"list\": true }}")),
                    }
                }
            }
            "inventories" => {
                for (resource, exports) in value.as_object().into_iter().flatten() {
                    let table = out.inventories.entry(resource.to_lowercase()).or_default();
                    for (name, spec) in exports.as_object().into_iter().flatten() {
                        let Some(o) = spec.as_object() else {
                            bad(format!("inventories.{resource}.{name}: {{ \"server\": n, \"client\": n, \"list\": true }}"));
                            continue;
                        };
                        let e = ItemExport {
                            server: o.get("server").and_then(arg),
                            client: o.get("client").and_then(arg),
                            list: o.get("list").and_then(Value::as_bool).unwrap_or(false),
                        };
                        if e.server.is_none() && e.client.is_none() {
                            bad(format!("inventories.{resource}.{name}: needs \"server\" or \"client\""));
                            continue;
                        }
                        table.insert(name.clone(), e);
                    }
                }
            }
            "netArgSinks" => match value.as_array() {
                Some(list) => out.net_arg_sinks.extend(list.iter().filter_map(Value::as_str).map(str::to_ascii_lowercase)),
                None => bad("netArgSinks: a list of method names".to_string()),
            },
            other => bad(format!("unknown key `{other}`")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_packs_read_cleanly() {
        let mut errors = Vec::new();
        let p = merge(builtin().iter(), &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
        assert!(builtin().iter().all(|(_, v)| v.is_object()));
        assert!(p.imports["@ox_lib/init.lua"].contains("lib"));
        assert_eq!(p.item_calls["QBCore.Functions.HasItem"], (0, true));
        assert_eq!(p.inventories["ox_inventory"]["Search"], ItemExport { server: Some(2), client: Some(1), list: true });
        assert!(p.net_arg_sinks.contains("additem"));
    }

    #[test]
    fn broken_packs_are_reported() {
        let mut errors = Vec::new();
        let packs = [
            ("a".to_string(), serde_json::json!({ "format": 2 })),
            ("b".to_string(), serde_json::json!({ "format": 1, "imports": { "x.lua": ["X"] }, "itemCalls": { "f": "one" }, "extra": 1 })),
        ];
        merge(packs.iter(), &mut errors);
        assert_eq!(errors.len(), 4, "{errors:?}");
    }
}
