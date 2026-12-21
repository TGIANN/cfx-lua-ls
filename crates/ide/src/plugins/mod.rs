//! The built-in plugins: one module per library, framework, core or inventory.
//! The core (everything outside this folder) knows FiveM and Lua only.

use crate::plugin::Plugin;

mod ox_lib;

/// The text of a file plugins read from disk while a file is checked (ox_lib's
/// `require.lua`, tgiann-lib's admin `init.lua`), read once until the
/// workspace hears it changed (`forget_text`) or scans again.
pub(crate) fn read_text(path: &std::path::Path) -> Option<std::sync::Arc<str>> {
    let mut texts = TEXTS.lock().unwrap();
    texts
        .get_or_insert_with(Default::default)
        .entry(path.to_path_buf())
        .or_insert_with(|| std::fs::read_to_string(path).ok().map(Into::into))
        .clone()
}

/// Drops the text `read_text` kept of a file, or of every file.
pub(crate) fn forget_text(path: Option<&std::path::Path>) {
    let mut texts = TEXTS.lock().unwrap();
    match (path, texts.as_mut()) {
        (Some(p), Some(t)) => {
            t.remove(p);
        }
        (None, _) => *texts = None,
        _ => {}
    }
}

static TEXTS: std::sync::Mutex<Option<crate::fx::HashMap<std::path::PathBuf, Option<std::sync::Arc<str>>>>> =
    std::sync::Mutex::new(None);
mod ai_lib;
mod common_setters;
mod es_extended;
mod nui_react;
mod nui_react_lib;
mod ox_inventory;
mod oxmysql;
mod qb_core;
mod qb_inventory;
mod qbx_core;
mod tgiann_core;
mod tgiann_inventory;

/// Every built-in plugin.
pub(crate) static ALL: &[&dyn Plugin] = &[
    &ox_lib::OxLib,
    &ai_lib::AiLib,
    &oxmysql::Oxmysql,
    &es_extended::EsExtended,
    &qb_core::QbCore,
    &qbx_core::QbxCore,
    &tgiann_core::TgiannCore,
    &ox_inventory::OxInventory,
    &tgiann_inventory::TgiannInventory,
    &qb_inventory::QbInventory,
    &common_setters::CommonSetters,
    &nui_react::NuiReact,
    &nui_react_lib::NuiReactLib,
];
