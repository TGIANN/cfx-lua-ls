//! tgiann-core / tgiann-lib rules from the file alone. `getPlayer` and
//! `getPlayerById` hand back the framework's getter (ESX / QBCore / Qbox),
//! which returns `nil` for a player who is not loaded or has left (v5's
//! `tgiLib.getPlayer` gives `nil` when the server id has no character).
//! tgiann-core v4's `tgiCore.*` player functions index the player they are
//! given (29 of the 30 of 4.115.4's ESX and QB bridges); tgiann-lib v5's
//! `tgiLib.*` return `nil` for a `nil` player.

use crate::lint::Linter;
use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::SyntaxNode;

pub(super) fn node(l: &mut Linter, n: &SyntaxNode) {
    if n.kind() == LOCAL_STAT {
        unchecked_player(l, n);
    }
}

/// `tgiCore.f` / `tgiLib.f`: the object's name and `f` when the callee is one.
fn lib_function(call: &SyntaxNode) -> Option<(String, String)> {
    let callee = call.first_child().filter(|c| c.kind() == INDEX_EXPR)?;
    let object = callee.first_child().filter(|o| o.kind() == NAME_EXPR)?;
    let name = object.first_token()?;
    let field = crate::lint::field_name(&callee)?;
    matches!(name.text(), "tgiCore" | "tgiLib").then(|| (name.text().to_string(), field.text().to_string()))
}

/// `local xPlayer = tgiCore.getPlayer(src)` whose first use indexes it or
/// gives it to another `tgiCore.*` function (not `tgiLib.*`).
fn unchecked_player(l: &mut Linter, stat: &SyntaxNode) {
    let getter = |v: &SyntaxNode| {
        v.kind() == CALL_EXPR
            && lib_function(v).is_some_and(|(_, f)| matches!(f.as_str(), "getPlayer" | "getPlayerById"))
    };
    let passed = |c: &SyntaxNode| c.kind() == CALL_EXPR && lib_function(c).is_some_and(|(o, _)| o == "tgiCore");
    let Some((tok, range)) = crate::lint::getter_local_used(l, stat, getter, passed) else { return };
    l.push(
        "tgiann/unchecked-player",
        range,
        format!(
            "`{}` is `nil` when the player is not loaded or has left; check it first (`if not {} then return end`).",
            tok.text(),
            tok.text()
        ),
    );
}
