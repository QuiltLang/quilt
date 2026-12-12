//! The string-host machinery C and C++ share.
//!
//! Like the Nix and Lean hosts, a C or C++ host has no `QTerm` runtime: a
//! generated fragment is a plain string, and each quote expands to a host
//! expression that, evaluated, is the fragment's text. Neither language has
//! string interpolation, so that expression is a *concatenation* of literal
//! runs and spliced host expressions. Everything up to the concatenation is
//! the same for both; only how it is spelled differs, which is a
//! [`Spelling`]: `std::string` and raw literals for C++, a `quilt_cat` call
//! over an array of `const char *` for C.
//!
//! Two things are decided here rather than per spelling:
//!
//! * **The fragment's line structure is materialized** into its text: a
//!   newline is a `\n` followed by the fragment's own indentation, never a
//!   [`StrCmd::NewLine`] the *host's* indentation would be added to wherever
//!   the expression ends up. (A quote inside a function body would otherwise
//!   generate every line after the first four spaces deeper, which for a
//!   Python target is an `IndentationError`.)
//! * **Static sub-structure is flattened**: a child a spelling built is
//!   decoded back into segments ([`Spelling::decode`]) and inlined, so a fully
//!   literal fragment is one literal rather than a tower of concatenations,
//!   and a literal run is never emitted empty.

use crate::prelude::*;
use crate::term::CmdOrHole;

/**************************************************************/

/// One piece of a fragment: literal text (and the line structure around it),
/// or a host expression spliced in.
pub enum Seg {
    /// Unescaped literal text. May hold newlines (from a decoded child), which
    /// get the current indentation prefix like a [`Seg::NewLine`].
    Text(String),
    NewLine,
    Push(String),
    Pop,
    /// A host expression whose value is a string.
    Dyn(Arc<QTerm>),
}

/// A fragment after its line structure is materialized: literal runs and the
/// splices between them. Adjacent literal text is one [`Item::Lit`], and none
/// is empty.
pub enum Item {
    Lit(String),
    Dyn(Arc<QTerm>),
}

/// How a host language spells a concatenation of [`Item`]s as one string
/// expression, and how it reads one of its own back.
pub trait Spelling {
    /// The tag of every term [`Spelling::write`] builds, which is how
    /// [`segments_of`] recognises a child it can decode.
    const TAG: &'static str;

    /// The string expression for `items`, a `Tuple` tagged [`Self::TAG`] with
    /// one child per [`Item::Dyn`], in order. `items` may be empty: the empty
    /// fragment.
    fn write(items: &[Item]) -> Arc<QTerm>;

    /// Read back a term [`Self::write`] built, from its `cmds` and children,
    /// pushing [`Seg::Text`] for literal text and [`Seg::Dyn`] for each child.
    fn decode(cmds: &[CmdOrHole], terms: &[Arc<QTerm>], out: &mut Vec<Seg>);
}

/// Decode a child this spelling built back into segments, or treat any other
/// term as a host expression.
fn segments_of<S: Spelling>(child: &Arc<QTerm>, out: &mut Vec<Seg>) {
    match &**child {
        QTerm::Tuple { tag, terms, cmds } if &**tag == S::TAG => S::decode(cmds, terms, out),
        _ => out.push(Seg::Dyn(child.clone())),
    }
}

/// Materialize `segs`' line structure: one string per literal run, one term
/// per splice.
fn items(segs: &[Seg]) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    let mut prefix: Vec<&str> = Vec::new();
    let mut lit = String::new();
    for s in segs {
        match s {
            Seg::Text(t) => {
                // A decoded child's text already holds its own newlines, so
                // they get this fragment's prefix on top — the order the
                // prefix writer would have applied.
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
    items
}

/// Segments for a tuple's `cmds`, with its children spliced at its holes.
fn content_segs<S: Spelling>(cmds: &[CmdOrHole], children: &[Arc<QTerm>], out: &mut Vec<Seg>) {
    let mut it = children.iter();
    for c in cmds {
        match c {
            CmdOrHole::Cmd(StrCmd::Write(s)) => out.push(Seg::Text(s.to_string())),
            CmdOrHole::Cmd(StrCmd::NewLine) => out.push(Seg::NewLine),
            CmdOrHole::Cmd(StrCmd::Push(s)) => out.push(Seg::Push(s.to_string())),
            CmdOrHole::Cmd(StrCmd::Pop) => out.push(Seg::Pop),
            CmdOrHole::Hole => {
                segments_of::<S>(it.next().expect("build_str_code: not enough children"), out);
            }
        }
    }
}

/// The string expression for a tuple: its text, with children spliced at
/// holes. This is the core of `expand_tuple`.
pub fn build_str_code<S: Spelling>(cmds: &[CmdOrHole], children: &[Arc<QTerm>]) -> Arc<QTerm> {
    let mut segs = Vec::new();
    content_segs::<S>(cmds, children, &mut segs);
    S::write(&items(&segs))
}

/// Reconstruct a *nested* quote `lang↖<body>↗` (quote depth > 0) as text, so a
/// later stage expands it. Best-effort: the glyphs are kept literally around
/// the expanded body, as the other string hosts do.
pub fn build_quote_str<S: Spelling>(lang: &str, body: &Arc<QTerm>) -> Arc<QTerm> {
    let mut segs = vec![Seg::Text(format!("{lang}↖"))];
    segments_of::<S>(body, &mut segs);
    segs.push(Seg::Text("↗".into()));
    S::write(&items(&segs))
}

/// Reconstruct a *nested* unquote `lang↙<body>↘` (one that does not reach
/// ground) as text. Best-effort, as [`build_quote_str`].
pub fn build_unquote_str<S: Spelling>(lang: &str, body: &Arc<QTerm>) -> Arc<QTerm> {
    let mut segs = vec![Seg::Text(format!("{lang}↙"))];
    segments_of::<S>(body, &mut segs);
    segs.push(Seg::Text("↘".into()));
    S::write(&items(&segs))
}
