//! The `fivem-nui-react-lib` plugin: its NUI page hooks (`useNuiEvent(app,
//! method, handler)`, `useNuiRequest().send`), for the NUI contract rules.

use crate::plugin::Plugin;

pub(crate) struct NuiReactLib;

impl Plugin for NuiReactLib {
    fn name(&self) -> &'static str {
        "fivem-nui-react-lib"
    }

    fn data(&self) -> &'static str {
        include_str!("plugin.json")
    }
}
