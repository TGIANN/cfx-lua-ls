//! `cfx-lua-ls agents <folder>`: writes the FiveM Lua guide for AI
//! agents into the folder's `AGENTS.md` (read by Codex, Cursor, Copilot and
//! others) and points `CLAUDE.md` at it. The guide is the Claude Code plugin's
//! skill, so both say the same.

use std::path::Path;

const GUIDE: &str = include_str!("../../../editors/claude-code/skills/fivem-lua/SKILL.md");
const START: &str = "<!-- cfx-lua-ls:start (written by `cfx-lua-ls agents`; edits inside are replaced) -->";
const END: &str = "<!-- cfx-lua-ls:end -->";
const IMPORT: &str = "@AGENTS.md";

/// The guide without the skill's front matter.
fn guide() -> &'static str {
    let body = GUIDE.strip_prefix("---").and_then(|r| r.split_once("\n---").map(|(_, rest)| rest)).unwrap_or(GUIDE);
    body.trim_start_matches(['\r', '\n'])
}

/// `text` with the guide's section put in place of the old one, or added at the end.
fn with_section(text: &str) -> String {
    let section = format!("{START}\n{}{END}\n", guide().replace("\r\n", "\n"));
    if let (Some(a), Some(b)) = (text.find(START), text.find(END))
        && a < b
    {
        let after = text[b + END.len()..].strip_prefix('\n').unwrap_or(&text[b + END.len()..]);
        return format!("{}{section}{after}", &text[..a]);
    }
    if text.trim().is_empty() {
        return section;
    }
    format!("{}\n\n{section}", text.trim_end())
}

pub(crate) fn agents_cmd(args: &[String]) {
    let [folder] = args else {
        eprintln!("usage: cfx-lua-ls agents <folder>");
        std::process::exit(2);
    };
    let folder = Path::new(folder);
    if !folder.is_dir() {
        eprintln!("cfx-lua-ls: {} is not a folder", folder.display());
        std::process::exit(2);
    }
    let write = |name: &str, text: &str| {
        let path = folder.join(name);
        if let Err(e) = std::fs::write(&path, text) {
            eprintln!("cfx-lua-ls: {}: {e}", path.display());
            std::process::exit(1);
        }
    };
    let agents = std::fs::read_to_string(folder.join("AGENTS.md")).unwrap_or_default();
    write("AGENTS.md", &with_section(&agents));
    eprintln!("wrote the cfx-lua-ls section of {}", folder.join("AGENTS.md").display());
    // Claude Code reads CLAUDE.md: it imports AGENTS.md.
    let claude = std::fs::read_to_string(folder.join("CLAUDE.md")).unwrap_or_default();
    if !claude.lines().any(|l| l.trim() == IMPORT) {
        let text = if claude.trim().is_empty() {
            format!("{IMPORT}\n")
        } else {
            format!("{}\n\n{IMPORT}\n", claude.trim_end())
        };
        write("CLAUDE.md", &text);
        eprintln!("{} now imports AGENTS.md", folder.join("CLAUDE.md").display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_is_added_then_replaced() {
        assert!(guide().starts_with("# FiveM Lua"), "{}", &guide()[..40]);
        let first = with_section("# My server\n");
        assert!(first.starts_with("# My server\n\n<!-- cfx-lua-ls:start"), "{first}");
        assert!(first.ends_with("<!-- cfx-lua-ls:end -->\n"));
        // Run again, with text after the section: one section, the rest kept.
        let edited = first.replace("## Work loop", "## Old loop") + "\n## Mine\n";
        let second = with_section(&edited);
        assert_eq!(second.matches("cfx-lua-ls:start").count(), 1);
        assert!(second.contains("## Work loop") && !second.contains("## Old loop"));
        assert!(second.ends_with("<!-- cfx-lua-ls:end -->\n\n## Mine\n"), "{second}");
    }
}
