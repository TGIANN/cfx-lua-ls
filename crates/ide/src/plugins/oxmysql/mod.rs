//! The `oxmysql` plugin: oxmysql's MySQL wrapper.

use crate::plugin::Plugin;

pub(crate) struct Oxmysql;

impl Plugin for Oxmysql {
    fn name(&self) -> &'static str {
        "oxmysql"
    }

    fn data(&self) -> &'static str {
        include_str!("plugin.json")
    }
}
