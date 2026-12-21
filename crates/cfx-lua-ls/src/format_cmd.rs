//! `cfx-lua-ls format <file.lua>...`: formats Lua files in place with the style
//! the editor gives them: the nearest `.editorconfig` (looked for up to the
//! disk root), else `.luarc.json` `format.defaultConfig`, else LuaLS's defaults.
//!
//! `cfx-lua-ls format --hook`: a Claude Code `PostToolUse` hook. It reads the
//! hook's JSON on stdin and formats only the lines the edit wrote (a `Write`:
//! the whole file), so the agent's code takes the project's style without the
//! rest of the file moving. It never fails the tool call: a file that does not
//! parse is left as it is.

use cfx_lua_fmt::{EditorConfig, Style};
use serde_json::Value;
use std::path::Path;

/// The exit code: 2 for a usage error, 1 when a file could not be formatted.
pub(crate) fn format_cmd(args: &[String]) -> i32 {
    if args.first().map(String::as_str) == Some("--hook") {
        let mut input = String::new();
        if std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).is_ok()
            && let Ok(v) = serde_json::from_str::<Value>(&input)
        {
            hook(&v);
        }
        return 0;
    }
    if args.is_empty() {
        eprintln!("usage: cfx-lua-ls format <file.lua>... | --hook");
        return 2;
    }
    let mut failed = false;
    for f in args {
        let path = Path::new(f);
        match std::fs::read_to_string(path) {
            Ok(text) => match cfx_lua_fmt::format(&text, &style(path)) {
                Some(out) if out != text => {
                    if let Err(e) = std::fs::write(path, out) {
                        eprintln!("{f}: {e}");
                        failed = true;
                    }
                }
                Some(_) => {}
                None => {
                    eprintln!("{f}: does not parse, left as it is");
                    failed = true;
                }
            },
            Err(e) => {
                eprintln!("{f}: {e}");
                failed = true;
            }
        }
    }
    i32::from(failed)
}

/// The style of a file, as the editor finds it.
fn style(path: &Path) -> Style {
    let dir = path.parent().unwrap_or(Path::new("."));
    if let Some(text) = dir.ancestors().find_map(|d| std::fs::read_to_string(d.join(".editorconfig")).ok()) {
        return EditorConfig::parse(&text).style(&path.to_string_lossy());
    }
    let mut style = Style::default();
    style.apply(&crate::config::load_for(path).format_default);
    style
}

/// `Edit` / `MultiEdit` / `Write` of a `.lua` file: the written lines formatted.
fn hook(v: &Value) {
    let input = &v["tool_input"];
    let Some(file) = input["file_path"].as_str() else { return };
    let path = Path::new(file);
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lua")) {
        return;
    }
    let Ok(text) = std::fs::read_to_string(path) else { return };
    let style = style(path);
    let out = if v["tool_name"].as_str() == Some("Write") {
        cfx_lua_fmt::format(&text, &style)
    } else {
        let written: Vec<&str> = match input["edits"].as_array() {
            Some(edits) => edits.iter().filter_map(|e| e["new_string"].as_str()).collect(),
            None => input["new_string"].as_str().into_iter().collect(),
        };
        let mut text = text.clone();
        for w in written.iter().filter(|w| !w.trim().is_empty()) {
            let Some(at) = text.find(w) else { continue };
            let start = text[..at].matches('\n').count();
            let end = start + w.trim_end_matches(['\r', '\n']).matches('\n').count();
            let Some(edit) = cfx_lua_fmt::format_range(&text, &style, start, end) else { return };
            text = replace_lines(&text, edit.start_line, edit.end_line, &edit.text);
        }
        Some(text)
    };
    if let Some(out) = out.filter(|o| *o != text) {
        let _ = std::fs::write(path, out);
    }
}

/// `text` with its lines `start..=end` (whole, line breaks included) replaced.
fn replace_lines(text: &str, start: usize, end: usize, with: &str) -> String {
    let offset = |line: usize| {
        if line == 0 { 0 } else { text.match_indices('\n').nth(line - 1).map_or(text.len(), |(i, _)| i + 1) }
    };
    let (s, e) = (offset(start), offset(end + 1));
    format!("{}{with}{}", &text[..s], &text[e..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hook_formats_only_the_lines_the_edit_wrote() {
        let dir = std::env::temp_dir().join(format!("cfx-lua-ls-format-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.lua");
        let untouched = "local  a  =  1\n";
        let written = "if a then\nprint( a )\n  end\n";
        std::fs::write(&file, format!("{untouched}{written}return a\n")).unwrap();
        let v = serde_json::json!({ "tool_name": "Edit", "tool_input": { "file_path": file.to_string_lossy(), "old_string": "x", "new_string": written } });
        hook(&v);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("{untouched}if a then\n    print(a)\nend\nreturn a\n")
        );
        // Not Lua: nothing happens.
        let other = dir.join("b.txt");
        std::fs::write(&other, written).unwrap();
        hook(&serde_json::json!({ "tool_name": "Write", "tool_input": { "file_path": other.to_string_lossy() } }));
        assert_eq!(std::fs::read_to_string(&other).unwrap(), written);
        std::fs::remove_dir_all(&dir).ok();
    }
}
