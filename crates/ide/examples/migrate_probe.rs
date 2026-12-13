//! `migrate` on one file, printed with the `.tlua` parse errors of the result
//! (the "not valid .tlua" cases of `cfx-lua-ls migrate`).
//! `cargo run --release -p cfx-lua-ide --example migrate_probe -- <file.lua>`
fn main() {
    let path = std::env::args().nth(1).expect("file");
    let text = std::fs::read_to_string(&path).expect("read");
    let out = cfx_lua_ide::tlua_migrate::migrate_unchecked(&text);
    for e in cfx_lua_syntax::parse_tlua(&out).errors() {
        let at = usize::from(e.range.start());
        let line = out[..at].matches('\n').count() + 1;
        println!("{line}: [{}] {}", e.code, e.message);
        for (i, l) in out.lines().enumerate().skip(line.saturating_sub(4)).take(4) {
            println!("    {}| {l}", i + 1);
        }
    }
}
