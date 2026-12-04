//! The `es_extended` (ESX) plugin: its imports, locale and usable items.

use crate::plugin::Plugin;

pub(crate) struct EsExtended;

impl Plugin for EsExtended {
    fn name(&self) -> &'static str {
        "es_extended"
    }

    fn data(&self) -> &'static str {
        include_str!("plugin.json")
    }
}
