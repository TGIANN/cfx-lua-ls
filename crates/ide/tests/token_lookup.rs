//! Finding a token by offset goes through `util::token_at`, which picks each
//! level by binary search. rowan's `token_at_offset` scans every child of
//! every level, so called once per doc group, declaration or reference it made
//! a long file quadratic. Its `right_biased()` form is what `token_at` returns;
//! the other forms (`left_biased`, both sides) stay for single lookups.

use std::path::Path;

fn scan(dir: &Path, base: &Path, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        let rel = path.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
        if path.is_dir() {
            scan(&path, base, out);
        } else if rel.ends_with(".rs") && rel != "ide/src/util.rs" {
            let code: String = std::fs::read_to_string(&path).unwrap().split_whitespace().collect();
            let mut rest = code.as_str();
            while let Some(i) = rest.find(".token_at_offset(") {
                rest = &rest[i + 1..];
                let mut depth = 0;
                let close = rest.char_indices().find(|&(_, c)| {
                    match c {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    c == ')' && depth == 0
                });
                if close.is_some_and(|(j, _)| rest[j + 1..].starts_with(".right_biased()")) {
                    out.push(rel.clone());
                }
            }
        }
    }
}

#[test]
fn tokens_are_found_by_binary_search() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut found = Vec::new();
    for krate in ["ide/src", "cfx-lua-ls/src"] {
        scan(&crates.join(krate), crates, &mut found);
    }
    assert!(found.is_empty(), "`token_at_offset(..).right_biased()` in {found:?}: use `crate::util::token_at`");
}
