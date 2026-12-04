//! The `tgiann-inventory` plugin: tgiann-inventory exports that take an item name.

use crate::plugin::Plugin;

pub(crate) struct TgiannInventory;

impl Plugin for TgiannInventory {
    fn name(&self) -> &'static str {
        "tgiann-inventory"
    }

    fn data(&self) -> &'static str {
        include_str!("plugin.json")
    }
}
