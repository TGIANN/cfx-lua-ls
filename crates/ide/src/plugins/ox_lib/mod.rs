//! The `ox_lib` plugin: the globals of its `init.lua` (its start modules, such as
//! `Class`, are read from ox_lib's own `require.lua`).

use crate::plugin::Plugin;

pub(crate) struct OxLib;

impl Plugin for OxLib {
    fn name(&self) -> &'static str {
        "ox_lib"
    }

    fn data(&self) -> &'static str {
        include_str!("plugin.json")
    }
}
