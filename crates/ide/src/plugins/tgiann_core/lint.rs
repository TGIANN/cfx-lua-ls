//! tgiann-core / tgiann-lib rules from the file alone. `getPlayer` and
//! `getPlayerById` hand back the framework's getter (ESX / QBCore / Qbox),
//! which returns `nil` for a player who is not loaded or has left.

use crate::lint::Linter;
use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::SyntaxNode;

pub(super) fn node(l: &mut Linter, n: &SyntaxNode) {
    if n.kind() == LOCAL_STAT {
        unchecked_player(l, n);
    }
}

/// `tgiCore.f` / `tgiLib.f`: the name `f` when the callee is one.
fn lib_function(call: &SyntaxNode) -> Option<String> {
    let callee = call.first_child().filter(|c| c.kind() == INDEX_EXPR)?;
    let object = callee.first_child().filter(|o| o.kind() == NAME_EXPR)?;
    let name = object.first_token()?;
    matches!(name.text(), "tgiCore" | "tgiLib").then(|| crate::lint::field_name(&callee).map(|f| f.text().to_string()))?
}

/// `local xPlayer = tgiCore.getPlayer(src)` whose first use indexes it or
/// gives it to another `tgiCore.*` function.
fn unchecked_player(l: &mut Linter, stat: &SyntaxNode) {
    let getter = |v: &SyntaxNode| v.kind() == CALL_EXPR && lib_function(v).is_some_and(|f| matches!(f.as_str(), "getPlayer" | "getPlayerById"));
    let passed = |c: &SyntaxNode| c.kind() == CALL_EXPR && lib_function(c).is_some();
    let Some((tok, range)) = crate::lint::getter_local_used(l, stat, getter, passed) else { return };
    l.push(
        "tgiann/unchecked-player",
        range,
        format!("`{}` is `nil` when the player is not loaded or has left; check it first (`if not {} then return end`).", tok.text(), tok.text()),
    );
}
