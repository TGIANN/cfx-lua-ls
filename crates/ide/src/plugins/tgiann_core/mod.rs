//! The `tgiann-core` plugin: tgiann-core item calls.

use crate::plugin::Plugin;

pub(crate) struct TgiannCore;

impl Plugin for TgiannCore {
    fn name(&self) -> &'static str {
        "tgiann-core"
    }

    fn data(&self) -> &'static str {
        include_str!("plugin.json")
    }
}
