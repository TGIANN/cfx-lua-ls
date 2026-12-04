//! The `qb-core` plugin: its locale and item calls.

use crate::plugin::Plugin;

pub(crate) struct QbCore;

impl Plugin for QbCore {
    fn name(&self) -> &'static str {
        "qb-core"
    }

    fn data(&self) -> &'static str {
        include_str!("plugin.json")
    }
}
