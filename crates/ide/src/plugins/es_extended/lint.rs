//! ESX rules from the file alone. Facts checked against es_extended in the
//! test servers (`ESX.GetPlayerFromId` returns `ESX.Players[id]`).

use crate::lint::Linter;
use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::SyntaxNode;

pub(super) fn node(l: &mut Linter, n: &SyntaxNode) {
    if n.kind() == LOCAL_STAT {
        unchecked_player(l, n);
    }
}

/// `X.GetPlayerFromId(...)` / `X.GetPlayerFromIdentifier(...)`: `nil` for a
/// player who is not loaded or has left.
fn is_player_getter(e: &SyntaxNode) -> bool {
    e.kind() == CALL_EXPR
        && e.first_child()
            .filter(|c| c.kind() == INDEX_EXPR)
            .and_then(|c| crate::lint::field_name(&c))
            .is_some_and(|n| matches!(n.text(), "GetPlayerFromId" | "GetPlayerFromIdentifier"))
}

/// `local xPlayer = ESX.GetPlayerFromId(src)` whose first use indexes it.
fn unchecked_player(l: &mut Linter, stat: &SyntaxNode) {
    let Some((tok, range)) = crate::lint::getter_local_used(l, stat, is_player_getter, |_| false) else { return };
    l.push(
        "esx/unchecked-player",
        range,
        format!(
            "`{}` is `nil` when the player is not loaded or has left; check it first (`if not {} then return end`).",
            tok.text(),
            tok.text()
        ),
    );
}
