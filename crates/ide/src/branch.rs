//! `if IsDuplicityVersion() then` (`not`, `else`, and an early `return`): the
//! code of a shared file that runs on one side only.

use cfx_lua_syntax::SyntaxKind::*;
use cfx_lua_syntax::{SyntaxNode, TextRange, TextSize};

use crate::manifest::FileSide;

/// The parts of a file one side runs: the blocks of `if IsDuplicityVersion()`
/// (server) and `if not IsDuplicityVersion()` (client), their `else` (the
/// other side; not after an `elseif`), and the rest of the block after
/// `if IsDuplicityVersion() then return end` (client) or its `not` form.
pub(crate) fn side_regions(text: &str, root: &SyntaxNode) -> Vec<(TextRange, FileSide)> {
    let mut out = Vec::new();
    if !text.contains("IsDuplicityVersion") {
        return out;
    }
    for stat in root.descendants().filter(|n| n.kind() == IF_STAT) {
        let Some(server) = stat.first_child().and_then(|c| condition(text, &c)) else { continue };
        let (then_side, else_side) =
            if server { (FileSide::Server, FileSide::Client) } else { (FileSide::Client, FileSide::Server) };
        let Some(block) = stat.children().find(|c| c.kind() == BLOCK) else { continue };
        out.push((block.text_range(), then_side));
        if stat.children().any(|c| c.kind() == ELSEIF_CLAUSE) {
            continue;
        }
        match stat.children().find(|c| c.kind() == ELSE_CLAUSE) {
            Some(e) => out.push((e.text_range(), else_side)),
            None if only_return(&block) => {
                if let Some(outer) = stat.parent().filter(|p| p.kind() == BLOCK) {
                    out.push((TextRange::new(stat.text_range().end(), outer.text_range().end()), else_side));
                }
            }
            None => {}
        }
    }
    out
}

/// The side the innermost region around `at` runs on.
pub(crate) fn side_at(regions: &[(TextRange, FileSide)], at: TextSize) -> Option<FileSide> {
    regions.iter().filter(|(r, _)| r.contains(at)).min_by_key(|(r, _)| r.len()).map(|&(_, s)| s)
}

/// `IsDuplicityVersion()`: true; `not IsDuplicityVersion()`: false.
fn condition(text: &str, cond: &SyntaxNode) -> Option<bool> {
    let (call, server) = match cond.kind() {
        UNARY_EXPR if cond.children_with_tokens().any(|t| t.kind() == NOT_KW) => (cond.first_child()?, false),
        _ => (cond.clone(), true),
    };
    let call = strip_parens(call);
    if call.kind() != CALL_EXPR {
        return None;
    }
    let callee = call.first_child()?;
    let args = call.children().find(|c| c.kind() == ARG_LIST)?;
    (callee.kind() == NAME_EXPR
        && text[callee.text_range()].trim() == "IsDuplicityVersion"
        && args.children().next().is_none())
    .then_some(server)
}

fn strip_parens(mut n: SyntaxNode) -> SyntaxNode {
    while n.kind() == PAREN_EXPR {
        let Some(inner) = n.first_child() else { break };
        n = inner;
    }
    n
}

/// A block holding nothing but a bare `return`.
fn only_return(block: &SyntaxNode) -> bool {
    let mut stats = block.children();
    matches!((stats.next(), stats.next()), (Some(r), None) if r.kind() == RETURN_STAT && r.children().next().is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sides(src: &str, marks: &[&str]) -> Vec<Option<FileSide>> {
        let p = crate::parse(src);
        let regions = side_regions(src, &p.syntax());
        marks.iter().map(|m| side_at(&regions, TextSize::from(src.find(m).unwrap() as u32))).collect()
    }

    #[test]
    fn branches_give_their_side() {
        let src = "top()\nif not IsDuplicityVersion() then\n  c1()\nend\nif IsDuplicityVersion() then\n  s1()\nelse\n  c2()\nend\nif (IsDuplicityVersion()) then s2() elseif x then e1() else e2() end\n";
        use FileSide::*;
        assert_eq!(
            sides(src, &["top", "c1", "s1", "c2", "s2", "e1", "e2"]),
            [None, Some(Client), Some(Server), Some(Client), Some(Server), None, None]
        );
    }

    #[test]
    fn an_early_return_gives_the_rest_of_its_block() {
        let src = "local function f()\n  if IsDuplicityVersion() then return end\n  c1()\nend\nmid()\nif not IsDuplicityVersion() then return end\nlast()\n";
        use FileSide::*;
        assert_eq!(sides(src, &["c1", "mid", "last"]), [Some(Client), None, Some(Server)]);
    }

    #[test]
    fn other_conditions_give_none() {
        let src = "if IsDuplicityVersion() and x then a() end\nif IsDuplicityVersion(1) then b() end\nif IsDuplicityVersion() then return 1 end\nc()\n";
        assert_eq!(sides(src, &["a()", "b()", "c()"]), [None, None, None]);
    }
}
