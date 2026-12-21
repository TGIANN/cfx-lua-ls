//! The `tgiann-core` plugin: tgiann-core item calls.

use crate::lint::Severity;
use crate::plugin::{Plugin, Rule, TranslationCall};
use crate::workspace::Workspace;
use crate::workspace::locale::lacking_message;
use locale::OwnLang;
use std::any::Any;

mod admin;
mod lint;
mod locale;

pub(crate) struct TgiannCore;

impl Plugin for TgiannCore {
    fn name(&self) -> &'static str {
        "tgiann-core"
    }

    fn data(&self) -> &'static str {
        include_str!("plugin.json")
    }

    /// tgiann-lib's player object (`TgiPlayer:addItem`).
    fn item_methods(&self) -> &'static [&'static str] {
        &["addItem", "removeItem", "getItemByName", "search"]
    }

    fn file_facts(
        &self,
        text: &str,
        root: &cfx_lua_syntax::SyntaxNode,
        out: &mut Vec<Box<dyn crate::plugin::FileFacts>>,
    ) {
        if let Some(f) = locale::Facts::read(text, root) {
            out.push(Box::new(f));
        }
    }

    fn rules(&self) -> &'static [Rule] {
        RULES
    }

    /// The admin lib's modules in every state that loads
    /// `@tgiann-lib/adminPanel/init.lua`.
    fn state_files<'a>(
        &self,
        q: &crate::workspace::query::Q<'a>,
        side: crate::manifest::FileSide,
        files: &mut Vec<&'a str>,
    ) {
        admin::state_files(q, side, files);
    }

    /// The admin lib's modules of the importer's side.
    fn init_runs(&self, root: &std::path::Path, entry: &str, side: crate::manifest::FileSide) -> Vec<String> {
        admin::init_runs(root, entry, side)
    }

    /// The admin lib's side modules, which `AdminPanel.Define` loads.
    fn init_defers(
        &self,
        root: &std::path::Path,
        entry: &str,
        side: crate::manifest::FileSide,
    ) -> Option<(&'static str, Vec<String>)> {
        admin::init_defers(root, entry, side)
    }

    fn lint_node(&self, l: &mut crate::lint::Linter<'_>, n: &cfx_lua_syntax::SyntaxNode) {
        lint::node(l, n);
    }

    /// The resource's own `t('key')` (or a wrapper of it) over its
    /// `<config>.langs.<lang>` tables.
    fn translation(
        &self,
        ws: &Workspace,
        call: &TranslationCall<'_>,
        state: &mut Option<Box<dyn Any>>,
    ) -> Option<Option<(&'static str, String)>> {
        if call.method_call {
            return None;
        }
        let own = state.get_or_insert_with(|| Box::new(locale::own_lang(ws, call.res)));
        let own = own.downcast_ref::<Option<OwnLang>>()?.as_ref().filter(|own| own.takes_key(call.name, call.side))?;
        let key = call.key;
        Some(if own.keys.contains(key) {
            lacking_message(
                &own.by_lang,
                key,
                "fivem/incomplete-translation",
                &format!("`[{key}] Missing translation`"),
            )
        } else {
            Some((
                "fivem/missing-translation",
                format!("No language table of the resource (`<config>.langs.<lang>`) has `{key}`."),
            ))
        })
    }
}

const RULES: &[Rule] = &[Rule {
    code: "tgiann/unchecked-player",
    severity: Some(Severity::Information),
    doc: "A player from `tgiCore.getPlayer` / `getPlayerById` (or `tgiLib.*`) indexed, or given to another `tgiCore.*` function (tgiann-core v4 indexes it; tgiann-lib v5's `tgiLib.*` return nil instead), before a nil check: the framework's getter behind them returns `nil` for a player who is not loaded or has left.",
}];
