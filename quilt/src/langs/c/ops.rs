//! String-style term reconstruction for the C meta-language.
//!
//! Like the C++ host, a C host builds generated code as plain strings — here
//! `const char *`, since C has no string type — and each quote expands to an
//! expression that evaluates to the fragment's text. The shared machinery
//! (segments, indentation, flattening) is [`strhost`]; this is the spelling:
//!
//! ```c
//! "int x = 0;"                                                 /* a literal fragment */
//! quilt_cat((const char *const[]){"int ", (name), " = 0;"}, 3)   /* with a splice */
//! ```
//!
//! * A fragment with no splice is a **string literal**, which needs no
//!   allocation and no runtime.
//! * One with splices is a call to `quilt_cat` (from the prelude
//!   [`super::meta::PRELUDE`] puts in the expanded file) over a compound
//!   literal array of its pieces and their count. Every element must convert
//!   to `const char *`, so splicing an `int` is a compile error — not the
//!   silent pointer arithmetic `"lit" + n` would be. Lift numbers with `↑`.
//! * A literal's text is escaped ([`c_dquote_escape`]) and broken after each
//!   newline into adjacent literals on lines of their own, which C
//!   concatenates — so a multi-line fragment reads as one in the expanded
//!   file, with the host's indentation outside the literals where it is
//!   harmless.

use crate::langs::clike::strhost::{self, Item, Seg, Spelling};
use crate::lift::c_dquote_escape;
use crate::prelude::*;
use crate::qterm::QTermBuilder;
use crate::term::CmdOrHole;

/**************************************************************/

/// Tag marking a `QTerm` these helpers built as a C string expression.
pub const CSTR: &str = "_cstr";

const QUOTE: &str = "\"";
const OPEN_CAT: &str = "quilt_cat((const char *const[]){";
const SEP: &str = ", ";
const LPAREN: &str = "(";
const RPAREN: &str = ")";
const EMPTY: &str = "\"\"";

/// Undo [`c_dquote_escape`], for decoding a [`CSTR`] child: the short escapes,
/// and octal escapes (three digits each), which are bytes of UTF-8.
fn c_unescape(s: &str) -> String {
    let mut bytes = Vec::with_capacity(s.len());
    let mut it = s.bytes().peekable();
    while let Some(b) = it.next() {
        if b != b'\\' {
            bytes.push(b);
            continue;
        }
        match it.next() {
            Some(b'n') => bytes.push(b'\n'),
            Some(b'r') => bytes.push(b'\r'),
            Some(b't') => bytes.push(b'\t'),
            Some(d @ b'0'..=b'7') => {
                let mut v = u32::from(d - b'0');
                for _ in 0..2 {
                    match it.peek() {
                        Some(&d @ b'0'..=b'7') => {
                            v = v * 8 + u32::from(d - b'0');
                            it.next();
                        }
                        _ => break,
                    }
                }
                bytes.push(u8::try_from(v).unwrap_or(u8::MAX));
            }
            // `\"`, `\\`, `\?` — and anything else we never write — is the
            // character itself.
            Some(c) => bytes.push(c),
            None => bytes.push(b'\\'),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Write one literal run: `"…"`, broken after each newline that has text
/// after it into a new literal on its own line.
fn write_lit(b: &mut QTermBuilder, text: &str) {
    let mut lines = text.split_inclusive('\n').peekable();
    while let Some(line) = lines.next() {
        b.write(QUOTE);
        b.write(&c_dquote_escape(line));
        b.write(QUOTE);
        if lines.peek().is_some() {
            b.nl();
        }
    }
}

/// The C [`Spelling`]: a literal, or `quilt_cat` over an array of pieces.
pub struct C;

impl Spelling for C {
    const TAG: &'static str = CSTR;

    fn write(items: &[Item]) -> Arc<QTerm> {
        let mut b = tb(CSTR);
        match items {
            [] => {
                b.write(EMPTY);
            }
            [Item::Lit(text)] => write_lit(&mut b, text),
            _ => {
                b.write(OPEN_CAT);
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        b.write(SEP);
                    }
                    match item {
                        Item::Lit(text) => write_lit(&mut b, text),
                        Item::Dyn(t) => {
                            b.write(LPAREN);
                            b.child(t);
                            b.write(RPAREN);
                        }
                    }
                }
                b.write(&format!("}}, {})", items.len()));
            }
        }
        b.b()
    }

    /// A literal's text is the one write between two `"` writes; every other
    /// write outside a literal is our own punctuation, and the newlines
    /// between adjacent literals are layout, not text.
    fn decode(cmds: &[CmdOrHole], terms: &[Arc<QTerm>], out: &mut Vec<Seg>) {
        let mut it = terms.iter();
        let mut inside = false;
        for c in cmds {
            match c {
                CmdOrHole::Cmd(StrCmd::Write(s)) if &**s == QUOTE => inside = !inside,
                CmdOrHole::Cmd(StrCmd::Write(s)) if inside => out.push(Seg::Text(c_unescape(s))),
                CmdOrHole::Cmd(_) => {}
                CmdOrHole::Hole => {
                    out.push(Seg::Dyn(
                        it.next().expect("decode: one term per hole").clone(),
                    ));
                }
            }
        }
    }
}

/// The `const char *` expression for a tuple: its text, with children spliced
/// at holes. This is the core of `expand_tuple`.
pub fn build_str_code(cmds: &[CmdOrHole], children: &[Arc<QTerm>]) -> Arc<QTerm> {
    strhost::build_str_code::<C>(cmds, children)
}

/// A nested quote, reconstructed as text for a later stage.
pub fn build_quote_str(lang: &str, body: &Arc<QTerm>) -> Arc<QTerm> {
    strhost::build_quote_str::<C>(lang, body)
}

/// A nested unquote, reconstructed as text for a later stage.
pub fn build_unquote_str(lang: &str, body: &Arc<QTerm>) -> Arc<QTerm> {
    strhost::build_unquote_str::<C>(lang, body)
}

/**************************************************************/

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> CmdOrHole {
        CmdOrHole::Cmd(StrCmd::Write(s.into()))
    }

    fn lit(s: &str) -> Arc<QTerm> {
        build_str_code(&[w(s)], &[])
    }

    fn host(s: &str) -> Arc<QTerm> {
        leaf("identifier", s)
    }

    #[test]
    fn a_literal_fragment_is_a_string_literal() {
        assert_eq!(lit(r#"puts("hi\n");"#).coparse(), r#""puts(\"hi\\n\");""#);
        assert_eq!(build_str_code(&[], &[]).coparse(), r#""""#);
    }

    #[test]
    fn a_splice_makes_a_quilt_cat_call() {
        let t = build_str_code(&[w("int "), CmdOrHole::Hole, w(" = 0;")], &[host("name")]);
        assert_eq!(
            t.coparse(),
            r#"quilt_cat((const char *const[]){"int ", (name), " = 0;"}, 3)"#
        );
        let alone = build_str_code(&[CmdOrHole::Hole], &[host("x")]);
        assert_eq!(alone.coparse(), "quilt_cat((const char *const[]){(x)}, 1)");
    }

    #[test]
    fn static_children_are_flattened() {
        let t = build_str_code(&[w("f("), CmdOrHole::Hole, w(")")], &[lit("1 + 2")]);
        assert_eq!(t.coparse(), r#""f(1 + 2)""#);
        let inner = build_str_code(&[CmdOrHole::Hole, w(" * 2")], &[host("n")]);
        let t = build_str_code(&[w("f("), CmdOrHole::Hole, w(")")], &[inner]);
        assert_eq!(
            t.coparse(),
            r#"quilt_cat((const char *const[]){"f(", (n), " * 2)"}, 3)"#
        );
    }

    #[test]
    fn escapes_survive_flattening() {
        for tricky in [
            "a\"b\\c",
            "??=",
            "\u{1}\u{85}x",
            "tab\there",
            "é ✓",
            "\\101",
        ] {
            let t = build_str_code(&[CmdOrHole::Hole], &[lit(tricky)]);
            assert_eq!(t, lit(tricky), "{tricky:?}");
            assert_eq!(c_unescape(&c_dquote_escape(tricky)), tricky);
        }
    }

    #[test]
    fn lines_are_adjacent_literals_and_the_host_cannot_indent_them() {
        let block = build_str_code(
            &[
                w("{"),
                CmdOrHole::Cmd(StrCmd::Push("  ".into())),
                CmdOrHole::Cmd(StrCmd::NewLine),
                w("x;"),
                CmdOrHole::Cmd(StrCmd::Pop),
                CmdOrHole::Cmd(StrCmd::NewLine),
                w("}"),
            ],
            &[],
        );
        assert_eq!(block.coparse(), "\"{\\n\"\n\"  x;\\n\"\n\"}\"");
        // The host's indentation lands between the literals, not in them.
        let host = tb("host").p("    ").n().c(&block).x().b();
        assert_eq!(host.coparse(), "\n    \"{\\n\"\n    \"  x;\\n\"\n    \"}\"");
        // And decoding a broken-up literal gives back the one text.
        let t = build_str_code(&[CmdOrHole::Hole], std::slice::from_ref(&block));
        assert_eq!(t, block);
    }
}
