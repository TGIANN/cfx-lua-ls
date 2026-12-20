//! An open document: its text, version and tree. Escrow files keep no tree.

use super::convert::{self, Encoding};
use cfx_lua_ide::{Names, Parse, is_escrow, parse_dialect};
use std::cell::{OnceCell, RefCell};
use line_index::LineIndex;
use lsp_types::TextDocumentContentChangeEvent;

pub(crate) struct Document {
    pub(crate) text: String,
    pub(crate) version: i32,
    pub(crate) index: LineIndex,
    /// `None` for an escrow file. Only `Parse` is kept: it frees deep trees safely,
    /// a stored `SyntaxNode` would not.
    pub(crate) parse: Option<Parse>,
    /// Name resolution, made on the first request that needs it.
    names: OnceCell<Names>,
    /// A `.tlua` file.
    tlua: bool,
    /// The lints last published for this text: code actions read them instead
    /// of checking the file again on every cursor move.
    pub(crate) lints: RefCell<Option<Vec<cfx_lua_ide::lint::Lint>>>,
    /// What the editor shows: the syntax errors and the lints last sent.
    pub(crate) shown: RefCell<(Vec<lsp_types::Diagnostic>, Vec<lsp_types::Diagnostic>)>,
    /// Where the edits since the last full check start: lints after it may
    /// have moved.
    pub(crate) edited_from: std::cell::Cell<Option<lsp_types::Position>>,
}

impl Document {
    pub(crate) fn new(text: String, version: i32, tlua: bool) -> Self {
        let index = LineIndex::new(&text);
        let parse = (!is_escrow(&text)).then(|| parse_dialect(&text, tlua));
        Document { text, version, index, parse, names: OnceCell::new(), tlua, lints: RefCell::new(None), shown: RefCell::default(), edited_from: std::cell::Cell::new(None) }
    }

    /// A `.tlua` file: formatted by `cfx_lua_fmt::format_tlua`.
    pub(crate) fn is_tlua(&self) -> bool {
        self.tlua
    }

    /// `None` for an escrow file.
    pub(crate) fn names(&self) -> Option<&Names> {
        let parse = self.parse.as_ref()?;
        Some(self.names.get_or_init(|| cfx_lua_ide::names(parse, &self.text)))
    }

    /// Applies the changes in order, each to the text the previous one produced,
    /// then parses again.
    pub(crate) fn change(&mut self, changes: Vec<TextDocumentContentChangeEvent>, version: i32, enc: Encoding) {
        let mut from = self.edited_from.get();
        for change in changes {
            let start = change.range.map_or(lsp_types::Position::new(0, 0), |r| r.start);
            from = Some(from.map_or(start, |f| f.min(start)));
            match change.range {
                None => self.text = change.text,
                Some(range) => {
                    let index = LineIndex::new(&self.text);
                    let r = convert::text_range(&index, &self.text, range, enc);
                    self.text.replace_range(std::ops::Range::<usize>::from(r), &change.text);
                }
            }
        }
        let shown = std::mem::take(&mut self.shown);
        *self = Document::new(std::mem::take(&mut self.text), version, self.tlua);
        self.shown = shown;
        self.edited_from.set(from);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::{Position, Range};

    fn edit(sl: u32, sc: u32, el: u32, ec: u32, text: &str) -> TextDocumentContentChangeEvent {
        TextDocumentContentChangeEvent {
            range: Some(Range::new(Position::new(sl, sc), Position::new(el, ec))),
            range_length: None,
            text: text.into(),
        }
    }

    #[test]
    fn batched_edits_apply_in_order() {
        let mut doc = Document::new("local a😀 = 1\r\nprint(a)\r\n".into(), 1, false);
        doc.change(
            vec![
                edit(0, 6, 0, 9, "b"),     // "a😀" -> "b" (UTF-16: a + 2 units)
                edit(1, 6, 1, 7, "b"),     // on the text the first edit produced
                edit(5, 0, 5, 0, "-- x"), // past the end: appended
            ],
            2,
            Encoding::Utf16,
        );
        assert_eq!(doc.text, "local b = 1\r\nprint(b)\r\n-- x");
        assert_eq!(doc.version, 2);
        assert!(doc.parse.as_ref().is_some_and(|p| p.errors().is_empty()));
    }

    #[test]
    fn escrow_files_get_no_tree() {
        let doc = Document::new("FXAP\u{1}\u{2}garbage".into(), 1, false);
        assert!(doc.parse.is_none());
    }
}
