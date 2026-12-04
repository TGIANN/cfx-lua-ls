//! The `ai-lib` plugin: ai-lib's init.lua global.

use crate::plugin::Plugin;

pub(crate) struct AiLib;

impl Plugin for AiLib {
    fn name(&self) -> &'static str {
        "ai-lib"
    }

    fn data(&self) -> &'static str {
        include_str!("plugin.json")
    }
}
