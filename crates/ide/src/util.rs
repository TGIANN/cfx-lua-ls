//! Tree helpers shared by the features.

use crate::{TextRange, TextSize};
use cfx_lua_syntax::SyntaxKind::{self, *};
use cfx_lua_syntax::{CfxLua, SyntaxNode, SyntaxToken};
use rowan::{GreenNodeData, Language, NodeOrToken};

/// The token at `at`, the one starting there when two meet (as
/// `token_at_offset(at).right_biased()`). Each level is found by binary search:
/// rowan's `token_at_offset` scans every child of every level, so a file with
/// thousands of top-level statements made each lookup cost thousands of steps.
pub(crate) fn token_at(root: &SyntaxNode, at: TextSize) -> Option<SyntaxToken> {
    if at >= root.text_range().end() {
        return root.token_at_offset(at).right_biased();
    }
    let byte = TextRange::at(at, TextSize::from(1));
    let mut node = root.clone();
    loop {
        match node.child_or_token_at_range(byte)? {
            NodeOrToken::Node(n) => node = n,
            NodeOrToken::Token(t) => return Some(t),
        }
    }
}

/// Whether a word character comes before the token on its line: LuaLS takes a
/// comment as trailing only then (`isTailComment`), so `}, ---@type T` after a
/// constructor that spans lines types nothing.
fn word_before_on_line(t: &SyntaxToken) -> bool {
    let mut at = t.prev_token();
    while let Some(p) = at {
        let text = p.text();
        let line = text.rfind('\n').map_or(text, |i| &text[i + 1..]);
        if line.chars().any(|c| c.is_alphanumeric() || c == '_') {
            return true;
        }
        if text.contains('\n') {
            return false;
        }
        at = p.prev_token();
    }
    false
}

/// A loop can be left: a `break` of its own (not of a loop inside it, nor in
/// a function in it), or a `goto` in it whose label is outside it.
fn leaves(lp: &SyntaxNode) -> bool {
    let name = |n: &SyntaxNode| n.children_with_tokens().filter_map(|e| e.into_token()).find(|t| t.kind() == NAME).map(|t| t.text().to_string());
    lp.descendants().any(|n| match n.kind() {
        BREAK_STAT => n
            .ancestors()
            .find(|a| matches!(a.kind(), WHILE_STAT | REPEAT_STAT | NUMERIC_FOR_STAT | GENERIC_FOR_STAT | FUNC_BODY))
            .is_some_and(|a| a == *lp),
        GOTO_STAT => {
            // The blocks from the `goto` up to the loop, unless a function comes
            // first; Lua jumps to a label of one of them (a visible label).
            let mut blocks = Vec::new();
            for a in n.ancestors() {
                if a.kind() == FUNC_BODY {
                    return false;
                }
                if a == *lp {
                    break;
                }
                if a.kind() == BLOCK {
                    blocks.push(a);
                }
            }
            let g = name(&n);
            !blocks.iter().any(|b| b.children().any(|l| l.kind() == LABEL_STAT && name(&l) == g))
        }
        _ => false,
    })
}

/// The end of `block` cannot be reached: every path returns, raises
/// (`error`, `os.exit`), stays in a `while true` it never leaves, or a
/// `repeat` body that cannot finish. A loop that may run no time does not
/// count, unlike the looser check `missing-return` keeps for LuaLS
/// (`lint::luadoc::returns_always`).
pub(crate) fn end_unreachable(block: &SyntaxNode) -> bool {
    block.children().any(|s| match s.kind() {
        RETURN_STAT => true,
        CALL_STAT => s.first_child().and_then(|c| c.first_child()).is_some_and(|callee| {
            let t = callee.text().to_string();
            t == "error" || t == "os.exit"
        }),
        IF_STAT => {
            let blocks: Vec<SyntaxNode> = std::iter::once(s.clone())
                .chain(s.children().filter(|c| matches!(c.kind(), ELSEIF_CLAUSE | ELSE_CLAUSE)))
                .filter_map(|c| c.children().find(|b| b.kind() == BLOCK))
                .collect();
            s.children().any(|c| c.kind() == ELSE_CLAUSE) && blocks.iter().all(end_unreachable)
        }
        DO_STAT => s.children().find(|b| b.kind() == BLOCK).is_some_and(|b| end_unreachable(&b)),
        // The body runs at least once: it ends the function when it cannot
        // finish and the loop is not left.
        REPEAT_STAT => s.children().find(|b| b.kind() == BLOCK).is_some_and(|b| end_unreachable(&b)) && !leaves(&s),
        WHILE_STAT => {
            let forever = s.children().find(|c| c.kind() != BLOCK).is_some_and(|c| {
                c.kind() == LITERAL_EXPR && c.first_token().is_some_and(|t| !matches!(t.kind(), FALSE_KW | NIL_KW))
            });
            forever && !leaves(&s)
        }
        _ => false,
    })
}

/// The `---@type` comment after a statement or a table field on its own line
/// (`local x ---@type T`, `a = {}, ---@type T`): the parser leaves a comment
/// that does not start its line outside the node, after the field's `,` or
/// `;`. The last statement of a block leaves it to the block's parent.
pub(crate) fn trailing_type_comment(n: &SyntaxNode) -> Option<SyntaxToken> {
    let mut at = n.next_sibling_or_token();
    let mut up = n.clone();
    while at.is_none()
        && let Some(p) = up.parent().filter(|p| p.kind() == BLOCK)
    {
        at = p.next_sibling_or_token();
        up = p;
    }
    let field = matches!(n.kind(), FIELD_NAMED | FIELD_INDEXED | FIELD_POS);
    let mut separator = false;
    while let Some(NodeOrToken::Token(t)) = at {
        match t.kind() {
            WHITESPACE if !t.text().contains('\n') => {}
            COMMA | SEMICOLON if field && !separator => separator = true,
            COMMENT => return (t.text().starts_with("---") && t.text().contains("@type") && word_before_on_line(&t)).then_some(t),
            _ => return None,
        }
        at = t.next_sibling_or_token();
    }
    None
}

/// A value that passes on every value it gives (`f()`, `...`), also through
/// the `.tlua` forms the build erases (`f()!`, `f() satisfies T`, `f() as T`);
/// parentheses keep one value.
pub(crate) fn multi_value(e: &SyntaxNode) -> bool {
    matches!(erased_inner(e).kind(), CALL_EXPR | METHOD_CALL_EXPR | VARARG_EXPR)
}

/// What `!`, `satisfies T` and `as T` wrap: they are erased, so a call or `...`
/// inside still gives all its values; only the first takes the wrapper's type.
pub(crate) fn erased_inner(e: &SyntaxNode) -> SyntaxNode {
    match e.kind() {
        NON_NULL_EXPR | SATISFIES_EXPR | CAST_EXPR => e.first_child().map_or_else(|| e.clone(), |i| erased_inner(&i)),
        _ => e.clone(),
    }
}

/// What `!` and `satisfies T` wrap: they keep the value's own type (`!` only
/// drops `nil`), so a check that trusts a call's type trusts it through them;
/// `as T` gives another type and is not looked through.
pub(crate) fn type_kept(e: &SyntaxNode) -> SyntaxNode {
    match e.kind() {
        NON_NULL_EXPR | SATISFIES_EXPR => e.first_child().map_or_else(|| e.clone(), |i| type_kept(&i)),
        _ => e.clone(),
    }
}

/// From the first to the last non-trivia token: a statement's node starts at the
/// comments above it, and a node can end in trivia before an empty child node
/// (`local function` with no body). Walks the green tree: no red nodes are allocated.
///
/// Only nodes that take comments can start with trivia; the others skip that walk,
/// which would follow the whole left spine of a chain like `f(...)(...)...` and
/// make the chain quadratic.
pub(crate) fn trimmed(node: &SyntaxNode) -> Option<TextRange> {
    let r = node.text_range();
    let green = node.green();
    let trail = trivia_len(green, true)?;
    let kind = node.kind();
    let lead = if kind.attaches_comments() || matches!(kind, BLOCK | SOURCE_FILE) {
        trivia_len(green, false)?
    } else {
        TextSize::from(0)
    };
    Some(TextRange::new(r.start() + lead, r.end() - trail))
}

/// Length of the trivia before the first real token (or after the last one, `from_end`);
/// `None` when the node holds no real token. Iterative: chains nest without limit.
fn trivia_len(green: &GreenNodeData, from_end: bool) -> Option<TextSize> {
    let mut skipped = TextSize::from(0);
    let mut stack = vec![green.children()];
    while let Some(children) = stack.last_mut() {
        let next = if from_end { children.next_back() } else { children.next() };
        match next {
            None => {
                stack.pop();
            }
            Some(NodeOrToken::Token(t)) if CfxLua::kind_from_raw(t.kind()).is_trivia() => skipped += t.text_len(),
            Some(NodeOrToken::Token(_)) => return Some(skipped),
            Some(NodeOrToken::Node(n)) => stack.push(n.children()),
        }
    }
    None
}

/// The `k = v` fields of a table constructor: each key with its value.
pub(crate) fn named_fields(table: &SyntaxNode) -> Vec<(String, SyntaxNode)> {
    if table.kind() != TABLE_EXPR {
        return Vec::new();
    }
    table
        .children()
        .filter(|f| f.kind() == FIELD_NAMED)
        .filter_map(|field| {
            let key = field.children_with_tokens().filter_map(|x| x.into_token()).find(|t| t.kind() == NAME)?;
            Some((key.text().to_string(), field.children().last()?))
        })
        .collect()
}

/// Whether Lua reads `s` as a number where a library function takes one
/// (`tonumber`'s grammar): decimal or hexadecimal (`0x10`, `0x1p4`), blanks
/// around it, never `inf` or `nan`.
pub(crate) fn lua_number(s: &str) -> bool {
    let t = s.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c'));
    // One sign at most.
    let t = t.strip_prefix(['-', '+']).unwrap_or(t);
    if t.starts_with(['-', '+']) || t.contains(['n', 'N']) {
        return false;
    }
    let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) else { return t.parse::<f64>().is_ok() };
    let (mantissa, exp) = hex.split_once(['p', 'P']).map_or((hex, None), |(m, e)| (m, Some(e)));
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |d: &str| d.chars().all(|c| c.is_ascii_hexdigit());
    digits(int)
        && digits(frac)
        && !(int.is_empty() && frac.is_empty())
        && exp.is_none_or(|e| {
            let e = e.strip_prefix(['-', '+']).unwrap_or(e);
            !e.is_empty() && e.chars().all(|c| c.is_ascii_digit())
        })
}

/// A quoted string's contents, `None` when it is not closed by the same quote
/// (an unterminated string the parser recovered).
pub(crate) fn unquote(s: &str) -> Option<&str> {
    let q = s.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    s[1..].strip_suffix(q).filter(|_| s.len() >= 2)
}

/// A long bracket string's contents (`[==[ ... ]==]`) without the line break
/// right after the opening, `None` when it is not closed.
pub(crate) fn long_body(s: &str) -> Option<&str> {
    let level = s.strip_prefix('[')?.bytes().take_while(|&b| b == b'=').count();
    let body = s.get(level + 1..)?.strip_prefix('[')?.strip_suffix(format!("]{}]", "=".repeat(level)).as_str())?;
    Some(["\r\n", "\n\r", "\n", "\r"].iter().find_map(|nl| body.strip_prefix(nl)).unwrap_or(body))
}

/// The value of a quoted Lua string literal, escapes decoded; bytes that are
/// not UTF-8 are kept as `\ddd`.
pub(crate) fn lua_string(lit: &str) -> String {
    let body = unquote(lit).unwrap_or_else(|| lit.trim_start_matches(['"', '\'']));
    let mut bytes = Vec::new();
    let mut it = body.bytes().peekable();
    while let Some(b) = it.next() {
        if b != b'\\' {
            bytes.push(b);
            continue;
        }
        let Some(e) = it.next() else { break };
        match e {
            b'n' => bytes.push(b'\n'),
            b't' => bytes.push(b'\t'),
            b'r' => bytes.push(b'\r'),
            b'a' => bytes.push(7),
            b'b' => bytes.push(8),
            b'f' => bytes.push(12),
            b'v' => bytes.push(11),
            b'x' => {
                let h: String = (0..2).filter_map(|_| it.next_if(u8::is_ascii_hexdigit)).map(char::from).collect();
                bytes.push(u8::from_str_radix(&h, 16).unwrap_or(0));
            }
            // `\z` skips the white space after it, line breaks too.
            b'z' => while it.next_if(|b| b.is_ascii_whitespace() || *b == 0x0B).is_some() {},
            b'u' if it.next_if_eq(&b'{').is_some() => {
                let h: String = std::iter::from_fn(|| it.next_if(u8::is_ascii_hexdigit)).map(char::from).collect();
                it.next_if_eq(&b'}');
                let c = u32::from_str_radix(&h, 16).ok().and_then(char::from_u32).unwrap_or('\u{FFFD}');
                bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            }
            b'0'..=b'9' => {
                let mut d = String::from(char::from(e));
                while d.len() < 3 && let Some(n) = it.next_if(u8::is_ascii_digit) {
                    d.push(char::from(n));
                }
                bytes.push(d.parse::<u16>().ok().and_then(|n| u8::try_from(n).ok()).unwrap_or(0));
            }
            other => bytes.push(other),
        }
    }
    match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => e.into_bytes().iter().map(|&b| if b < 0x80 { char::from(b).to_string() } else { format!("\\{b}") }).collect(),
    }
}

/// A `PARAM`'s name as written (`x`, `...`, `...args`), without a `.tlua`
/// annotation.
pub(crate) fn param_name(param: &SyntaxNode) -> String {
    tokens(param).filter(|t| !t.kind().is_trivia()).map(|t| t.text().to_string()).collect()
}

pub(crate) fn token(node: &SyntaxNode, kind: SyntaxKind) -> Option<SyntaxToken> {
    tokens(node).find(|t| t.kind() == kind)
}

pub(crate) fn tokens(node: &SyntaxNode) -> impl Iterator<Item = SyntaxToken> + use<> {
    node.children_with_tokens().filter_map(|e| e.into_token())
}

/// The function of a `function` / `local function` statement: from the `function`
/// keyword to the end, and its body.
pub(crate) fn statement_function(stat: &SyntaxNode) -> Option<(TextRange, Option<SyntaxNode>)> {
    let kw = token(stat, FUNCTION_KW)?.text_range();
    let end = trimmed(stat)?.end();
    Some((TextRange::new(kw.start(), end.max(kw.end())), stat.children().find(|c| c.kind() == FUNC_BODY)))
}

/// One clause of an `if` statement: `if`, each `elseif` and `else`, from its keyword
/// to the next clause's keyword or to `end` (LuaLS block ranges).
pub(crate) struct IfClause {
    pub(crate) keyword: SyntaxToken,
    /// The `ELSEIF_CLAUSE` / `ELSE_CLAUSE` node; the `IF_STAT` for the first clause.
    pub(crate) owner: SyntaxNode,
    pub(crate) range: TextRange,
}

pub(crate) fn if_clauses(stat: &SyntaxNode) -> Vec<IfClause> {
    let Some(whole) = trimmed(stat) else { return Vec::new() };
    let mut heads: Vec<(SyntaxToken, SyntaxNode)> = Vec::new();
    if let Some(kw) = token(stat, IF_KW) {
        heads.push((kw, stat.clone()));
    }
    for clause in stat.children().filter(|c| matches!(c.kind(), ELSEIF_CLAUSE | ELSE_CLAUSE)) {
        if let Some(kw) = tokens(&clause).find(|t| matches!(t.kind(), ELSEIF_KW | ELSE_KW)) {
            heads.push((kw, clause));
        }
    }
    let end = token(stat, END_KW).map_or(whole.end(), |t| t.text_range().start());
    let starts: Vec<TextSize> = heads.iter().map(|(kw, _)| kw.text_range().start()).collect();
    heads
        .into_iter()
        .enumerate()
        .map(|(i, (keyword, owner))| {
            let start = starts[i];
            let finish = starts.get(i + 1).copied().unwrap_or(end);
            IfClause { keyword, owner, range: TextRange::new(start, finish.max(start)) }
        })
        .collect()
}
