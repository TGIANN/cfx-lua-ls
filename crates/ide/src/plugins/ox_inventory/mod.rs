//! The `ox_inventory` plugin: ox_inventory exports that take an item name.

use crate::plugin::Plugin;

pub(crate) struct OxInventory;

impl Plugin for OxInventory {
    fn name(&self) -> &'static str {
        "ox_inventory"
    }

    fn data(&self) -> &'static str {
        include_str!("plugin.json")
    }
}
