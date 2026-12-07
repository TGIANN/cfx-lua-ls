//! The `fivem-nui-react` plugin: the NUI page hooks of `fivem-nui-react` and
//! the FiveM React boilerplate (`useNuiEvent`, `fetchNui`), for the NUI
//! contract rules.

use crate::plugin::Plugin;

pub(crate) struct NuiReact;

impl Plugin for NuiReact {
    fn name(&self) -> &'static str {
        "fivem-nui-react"
    }

    fn data(&self) -> &'static str {
        include_str!("plugin.json")
    }
}
