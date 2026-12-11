//! String-style term reconstruction for the C++ meta-language.
//!
//! Like the Nix and Lean hosts, a C++ host has no `QTerm` runtime: it
//! represents generated code as plain **`std::string`s**. Each helper builds an
//! `Arc<QTerm>` whose `.coparse()` is a C++ expression of type `std::string`
//! that, evaluated, is the fragment's text.
//!
//! C++ has no string interpolation, so a fragment is a *concatenation*: its
//! literal runs are raw string literals and each host unquote `↙x↘` is an
//! operand of `+`:
//!
//! ```cpp
//! (std::string(R"cpp(int )cpp") + (name) + R"cpp( = 0;)cpp")
//! ```
//!
//! * **Raw string literals** (`R"cpp(…)cpp"`) because generated code is full
//!   of `"` and `\`, and because a raw literal may span lines: the fragment's
//!   newlines stay real newlines in the expanded source, with the fragment's
//!   own indentation written out inside the literal and the host's kept out
//!   of it (see [`render`]). The one sequence a raw literal cannot hold, its
//!   own terminator `)cpp"`, is split across two adjacent literals
//!   ([`raw_escape`]).
//! * **The first operand is always a `std::string`**, so every `+` is
//!   `std::string + …`. A spliced `std::string` or `const char*` concatenates;
//!   a spliced `int` is a compile error instead of the pointer arithmetic
//!   `"lit" + n` would silently be. Lift numbers with `↑`
//!   (`std::to_string`).
//!
//! Static sub-structure is flattened: a child these helpers built (tagged
//! [`CPPSTR`]) is decoded back into its segments and inlined, so a fully
//! literal fragment is one literal, not a tower of concatenations, and a
//! literal run is never emitted empty.

use crate::prelude::*;
use crate::term::CmdOrHole;

/**************************************************************/

/// Tag marking a `QTerm` these helpers built as a C++ string expression.
/// [`segments_of`] decodes such a child back into segments instead of
/// splicing it as an opaque operand.
pub const CPPSTR: &str = "_cppstr";

/// The raw-string delimiter. Short, and readable as what the literal holds.
const DELIM: &str = "cpp";
/// The first literal of a concatenation is a `std::string`, so that every `+`
/// after it is `std::string + …`.
const OPEN_FIRST: &str = "std::string(R\"cpp(";
const CLOSE_FIRST: &str = ")cpp\")";
const OPEN: &str = "R\"cpp(";
const CLOSE: &str = ")cpp\"";
/// The first operand when the fragment *begins* with a splice.
const EMPTY: &str = "std::string()";
const PLUS: &str = " + ";
const LPAREN: &str = "(";
const RPAREN: &str = ")";

/// The terminator a raw literal cannot contain, and what it is rewritten to:
/// end the literal after `)cpp`, and open an adjacent one starting with `"`.
/// C++ concatenates adjacent literals, so the value is unchanged.
const TERMINATOR: &str = ")cpp\"";
const TERMINATOR_SPLIT: &str = ")cpp)cpp\" R\"cpp(\"";

/// Make `s` safe inside `R"cpp(…)cpp"`.
fn raw_escape(s: &str) -> String {
    debug_assert_eq!(TERMINATOR, format!("){DELIM}\""));
    s.replace(TERMINATOR, TERMINATOR_SPLIT)
}

/// Inverse of [`raw_escape`], for decoding a [`CPPSTR`] child.
fn raw_unescape(s: &str) -> String {
    s.replace(TERMINATOR_SPLIT, TERMINATOR)
}

/// One piece of a fragment: literal text (and the line structure around it),
/// or a host expression spliced in.
enum Seg {
    /// Unescaped literal text. May hold newlines (from a decoded child), which
    /// get the current indentation prefix like a [`Seg::NewLine`].
    Text(String),
    NewLine,
    Push(String),
    Pop,
    /// A host expression of type `std::string`.
    Dyn(Arc<QTerm>),
}

/// Decode a [`CPPSTR`] child back into segments (see [`render`] for the shape
/// it was written in), or treat any other term as a host expression.
fn segments_of(child: &Arc<QTerm>, out: &mut Vec<Seg>) {
    let QTerm::Tuple { tag, terms, cmds } = &**child else {
        out.push(Seg::Dyn(child.clone()));
        return;
    };
    if &**tag != CPPSTR {
        out.push(Seg::Dyn(child.clone()));
        return;
    }
    let mut it = terms.iter();
    let mut inside = false;
    for c in cmds {
        match c {
            CmdOrHole::Cmd(StrCmd::Write(s)) if !inside => {
                if matches!(&**s, OPEN_FIRST | OPEN) {
                    inside = true;
                }
                // Anything else outside a literal is our own punctuation:
                // `std::string()`, ` + `, and the parentheses.
            }
            CmdOrHole::Cmd(StrCmd::Write(s)) if matches!(&**s, CLOSE_FIRST | CLOSE) => {
                inside = false;
            }
            CmdOrHole::Cmd(StrCmd::Write(s)) => out.push(Seg::Text(raw_unescape(s))),
            // `render` writes no line structure of its own (it materializes
            // it into the text), so there is none to decode.
            CmdOrHole::Cmd(_) => {}
            CmdOrHole::Hole => out.push(Seg::Dyn(
                it.next().expect("segments_of: one term per hole").clone(),
            )),
        }
    }
}

/// Write `segs` as one `std::string` expression, tagged [`CPPSTR`].
///
/// Each run of literal segments becomes one raw literal — none at all if the
/// run holds no text — and each splice becomes `(expr)`. The pieces are
/// joined with ` + `, and the whole is parenthesised when it is a
/// concatenation rather than a single literal.
///
/// The fragment's line structure is *materialized* here: a newline is written
/// as `\n` followed by the fragment's own indentation prefix, as text inside
/// the literal, instead of as a [`StrCmd::NewLine`]. A `NewLine` would be
/// re-indented by the *host's* prefix wherever the expression ends up — a
/// quote inside a function body would generate every line after the first
/// four spaces deeper, which for a Python target is an `IndentationError`.
/// A decoded child's text already holds its own newlines, so they get this
/// fragment's prefix on top, the order the prefix writer would have applied.
fn render(segs: &[Seg]) -> Arc<QTerm> {
    // Materialize the line structure: one string per literal run, one term
    // per splice.
    enum Item {
        Lit(String),
        Dyn(Arc<QTerm>),
    }
    let mut items: Vec<Item> = Vec::new();
    let mut prefix: Vec<&str> = Vec::new();
    let mut lit = String::new();
    for s in segs {
        match s {
            Seg::Text(t) => {
                let indent = prefix.concat();
                lit.push_str(&t.replace('\n', &format!("\n{indent}")));
            }
            Seg::NewLine => {
                lit.push('\n');
                lit.push_str(&prefix.concat());
            }
            Seg::Push(p) => prefix.push(p),
            Seg::Pop => {
                prefix.pop();
            }
            Seg::Dyn(t) => {
                if !lit.is_empty() {
                    items.push(Item::Lit(std::mem::take(&mut lit)));
                }
                items.push(Item::Dyn(t.clone()));
            }
        }
    }
    if !lit.is_empty() {
        items.push(Item::Lit(lit));
    }
    let concat = items.iter().any(|i| matches!(i, Item::Dyn(_)));

    let mut b = tb(CPPSTR);
    if concat {
        b.write(LPAREN);
    }
    for (i, item) in items.iter().enumerate() {
        let first = i == 0;
        match item {
            Item::Lit(text) => {
                if !first {
                    b.write(PLUS);
                }
                b.write(if first { OPEN_FIRST } else { OPEN });
                // Escaped as a whole, so a terminator split across two of the
                // fragment's writes is still caught.
                b.write(&raw_escape(text));
                b.write(if first { CLOSE_FIRST } else { CLOSE });
            }
            Item::Dyn(t) => {
                if first {
                    b.write(EMPTY);
                }
                b.write(PLUS);
                b.write(LPAREN);
                b.child(t);
                b.write(RPAREN);
            }
        }
    }
    if items.is_empty() {
        // No text and no splice: the empty fragment.
        b.write(EMPTY);
    }
    if concat {
        b.write(RPAREN);
    }
    b.b()
}

/// Segments for a tuple's `cmds`, with its children spliced at its holes.
fn content_segs(cmds: &[CmdOrHole], children: &[Arc<QTerm>], out: &mut Vec<Seg>) {
    let mut it = children.iter();
    for c in cmds {
        match c {
            CmdOrHole::Cmd(StrCmd::Write(s)) => out.push(Seg::Text(s.to_string())),
            CmdOrHole::Cmd(StrCmd::NewLine) => out.push(Seg::NewLine),
            CmdOrHole::Cmd(StrCmd::Push(s)) => out.push(Seg::Push(s.to_string())),
            CmdOrHole::Cmd(StrCmd::Pop) => out.push(Seg::Pop),
            CmdOrHole::Hole => {
                segments_of(it.next().expect("build_str_code: not enough children"), out);
            }
        }
    }
}

/// The `std::string` expression for a tuple: its text, with children spliced at
/// holes. This is the core of `expand_tuple`.
pub fn build_str_code(cmds: &[CmdOrHole], children: &[Arc<QTerm>]) -> Arc<QTerm> {
    let mut segs = Vec::new();
    content_segs(cmds, children, &mut segs);
    render(&segs)
}

/// Reconstruct a *nested* quote `lang↖<body>↗` (quote depth > 0) as text, so a
/// later stage expands it. Best-effort: the glyphs are kept literally around
/// the expanded body, as the other string hosts do.
pub fn build_quote_str(lang: &str, body: &Arc<QTerm>) -> Arc<QTerm> {
    let mut segs = vec![Seg::Text(format!("{lang}↖"))];
    segments_of(body, &mut segs);
    segs.push(Seg::Text("↗".into()));
    render(&segs)
}

/// Reconstruct a *nested* unquote `lang↙<body>↘` (one that does not reach
/// ground) as text. Best-effort, as [`build_quote_str`].
pub fn build_unquote_str(lang: &str, body: &Arc<QTerm>) -> Arc<QTerm> {
    let mut segs = vec![Seg::Text(format!("{lang}↙"))];
    segments_of(body, &mut segs);
    segs.push(Seg::Text("↘".into()));
    render(&segs)
}

/**************************************************************/

#[cfg(test)]
mod tests {
    use super::*;

    fn lit(s: &str) -> Arc<QTerm> {
        build_str_code(&[CmdOrHole::Cmd(StrCmd::Write(s.into()))], &[])
    }

    fn host(s: &str) -> Arc<QTerm> {
        leaf("identifier", s)
    }

    #[test]
    fn a_literal_fragment_is_one_std_string() {
        assert_eq!(
            lit(r#"puts("hi\n");"#).coparse(),
            r#"std::string(R"cpp(puts("hi\n");)cpp")"#
        );
    }

    #[test]
    fn a_splice_is_an_operand_of_plus() {
        let t = build_str_code(
            &[
                CmdOrHole::Cmd(StrCmd::Write("int ".into())),
                CmdOrHole::Hole,
                CmdOrHole::Cmd(StrCmd::Write(" = 0;".into())),
            ],
            &[host("name")],
        );
        assert_eq!(
            t.coparse(),
            r#"(std::string(R"cpp(int )cpp") + (name) + R"cpp( = 0;)cpp")"#
        );
    }

    #[test]
    fn a_leading_splice_starts_from_an_empty_std_string() {
        let t = build_str_code(
            &[CmdOrHole::Hole, CmdOrHole::Cmd(StrCmd::Write(";".into()))],
            &[host("stmt")],
        );
        assert_eq!(t.coparse(), r#"(std::string() + (stmt) + R"cpp(;)cpp")"#);
        let alone = build_str_code(&[CmdOrHole::Hole], &[host("x")]);
        assert_eq!(alone.coparse(), "(std::string() + (x))");
    }

    #[test]
    fn static_children_are_flattened() {
        // `f(` <literal child `1 + 2`> `)` is one literal, not a concatenation.
        let t = build_str_code(
            &[
                CmdOrHole::Cmd(StrCmd::Write("f(".into())),
                CmdOrHole::Hole,
                CmdOrHole::Cmd(StrCmd::Write(")".into())),
            ],
            &[lit("1 + 2")],
        );
        assert_eq!(t.coparse(), r#"std::string(R"cpp(f(1 + 2))cpp")"#);
        // And a child that is itself a concatenation keeps its splice.
        let inner = build_str_code(
            &[
                CmdOrHole::Hole,
                CmdOrHole::Cmd(StrCmd::Write(" * 2".into())),
            ],
            &[host("n")],
        );
        let t = build_str_code(
            &[
                CmdOrHole::Cmd(StrCmd::Write("f(".into())),
                CmdOrHole::Hole,
                CmdOrHole::Cmd(StrCmd::Write(")".into())),
            ],
            &[inner],
        );
        assert_eq!(
            t.coparse(),
            r#"(std::string(R"cpp(f()cpp") + (n) + R"cpp( * 2))cpp")"#
        );
    }

    #[test]
    fn the_terminator_is_split_and_survives_flattening() {
        let tricky = r#"R"cpp(x)cpp" and )cpp)cpp" R"cpp(" too"#;
        assert_eq!(raw_unescape(&raw_escape(tricky)), tricky);
        // Built, decoded and rebuilt: the text is unchanged.
        let t = build_str_code(&[CmdOrHole::Hole], &[lit(tricky)]);
        assert_eq!(t, lit(tricky));
        // Split across two writes, it is still caught.
        let split = build_str_code(
            &[
                CmdOrHole::Cmd(StrCmd::Write("a)cp".into())),
                CmdOrHole::Cmd(StrCmd::Write("p\"b".into())),
            ],
            &[],
        );
        assert_eq!(
            split.coparse(),
            r#"std::string(R"cpp(a)cpp)cpp" R"cpp("b)cpp")"#
        );
    }

    #[test]
    fn the_fragment_indents_itself_and_the_host_cannot() {
        let block = build_str_code(
            &[
                CmdOrHole::Cmd(StrCmd::Write("{".into())),
                CmdOrHole::Cmd(StrCmd::Push("  ".into())),
                CmdOrHole::Cmd(StrCmd::NewLine),
                CmdOrHole::Cmd(StrCmd::Write("x;".into())),
                CmdOrHole::Cmd(StrCmd::Pop),
                CmdOrHole::Cmd(StrCmd::NewLine),
                CmdOrHole::Cmd(StrCmd::Write("}".into())),
            ],
            &[],
        );
        let want = "std::string(R\"cpp({\n  x;\n})cpp\")";
        assert_eq!(block.coparse(), want);
        // The host's indentation, around the expression, stays out of it.
        let host = tb("host").p("        ").n().c(&block).x().b();
        assert_eq!(host.coparse(), format!("\n        {want}"));
        // Nested in an indented parent, a child's lines get the parent's
        // indentation too.
        let parent = build_str_code(
            &[
                CmdOrHole::Cmd(StrCmd::Write("if (c)".into())),
                CmdOrHole::Cmd(StrCmd::Push("    ".into())),
                CmdOrHole::Cmd(StrCmd::NewLine),
                CmdOrHole::Hole,
                CmdOrHole::Cmd(StrCmd::Pop),
            ],
            &[block],
        );
        assert_eq!(
            parent.coparse(),
            "std::string(R\"cpp(if (c)\n    {\n      x;\n    })cpp\")"
        );
    }
}
