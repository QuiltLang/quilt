//! What the C and C++ `Language`s share: the tree-sitter parse plus a retry
//! for holes that stand for whole statements or definitions.
//!
//! Both grammars' roots hold declarations and statements, and in both a hole
//! — `__QUILT_HOLE__`, an identifier — is not a statement until it has a `;`.
//! So each hole alone on its line gets one, and the `;` is taken back out of
//! the tree afterwards ([`strip_line_hole_semis`]) so the spliced statement
//! brings its own. This is tried *before* the plain parse, because without the
//! `;` the plain parse can succeed by misreading the hole (as the type of the
//! declaration on the next line), and is kept only if it gives back exactly
//! the author's text. A bare expression is the provider's business: its
//! [`TSProvider::fragment_wrappers`].

use crate::{
    lang::{Arity, Comments, FlatNode, InnerKind, Language, LanguagePost},
    prelude::*,
    qterm::QTerm,
    term::CmdOrHole,
    treesitter::{TSLanguage, TSLanguagePost, TSProvider},
};
use miette::Result;

/**************************************************************/

/// Ordinals (into the fragment's hole sequence) of holes that sit **alone on
/// their own line**, the shape a hole standing for a whole statement or
/// definition takes:
///
/// ```text
/// void main() {
///   ↙setup↘
///   run();
/// }
/// ```
fn line_hole_ordinals(code: &[FlatNode]) -> Vec<usize> {
    let blank = |n: &FlatNode| match n {
        FlatNode::Str(s) => s.trim().is_empty(),
        _ => false,
    };
    let mut out = Vec::new();
    let mut ordinal = 0usize;
    for (i, node) in code.iter().enumerate() {
        if !node.is_hole() {
            continue;
        }
        let alone_before = code[..i]
            .iter()
            .rev()
            .take_while(|n| !matches!(n, FlatNode::NewLine))
            .all(blank);
        let alone_after = code[i + 1..]
            .iter()
            .take_while(|n| !matches!(n, FlatNode::NewLine))
            .all(blank);
        if alone_before && alone_after {
            out.push(ordinal);
        }
        ordinal += 1;
    }
    out
}

/// Rebuild `code` with a `;` after each hole whose ordinal is in `targets`,
/// which turns the identifier into a statement (or, in a class body, a
/// member).
fn add_line_hole_semis<'a>(code: &[FlatNode<'a>], targets: &[usize]) -> Vec<FlatNode<'a>> {
    let mut out = Vec::with_capacity(code.len() + targets.len());
    let mut ordinal = 0usize;
    for node in code {
        out.push(node.clone());
        if node.is_hole() {
            if targets.contains(&ordinal) {
                out.push(FlatNode::Str(";"));
            }
            ordinal += 1;
        }
    }
    out
}

/// Undo [`add_line_hole_semis`] in the parsed tree. The `;` is an anonymous
/// `";"` token, and it lands in one of two places, depending on what the
/// grammar made of `__QUILT_HOLE__;`:
///
/// * a node of its own — an `expression_statement`, or in a class body a
///   `field_declaration` — holding just the hole and the `;`. That node is
///   replaced by the hole.
/// * the parent, as the hole's next sibling (where a hidden rule was
///   inlined). The `;` is dropped from the parent.
///
/// Only the `;`s *we* added are removed — holes are counted in tree order and
/// matched against `targets` — so an author's own `↙x↘;` keeps its `;`.
fn strip_line_hole_semis(term: &Arc<QTerm>, hole_str: &str, targets: &[usize]) -> Arc<QTerm> {
    fn is_hole(t: &QTerm, hole_str: &str) -> bool {
        matches!(t, QTerm::Tuple { tag, .. } if &**tag == hole_str)
    }
    fn is_semi(t: &QTerm) -> bool {
        matches!(t, QTerm::Tuple { tag, terms, .. } if &**tag == ";" && terms.is_empty())
    }
    /// Nothing but holes and blank writes: no text of the node's own.
    fn only_holes(cmds: &[CmdOrHole]) -> bool {
        cmds.iter().all(|c| match c {
            CmdOrHole::Hole => true,
            CmdOrHole::Cmd(StrCmd::Write(s)) => s.trim().is_empty(),
            CmdOrHole::Cmd(_) => false,
        })
    }
    fn walk(
        term: &Arc<QTerm>,
        hole_str: &str,
        targets: &[usize],
        ordinal: &mut usize,
    ) -> Arc<QTerm> {
        let QTerm::Tuple { tag, terms, cmds } = &**term else {
            return term.clone();
        };
        if &**tag == hole_str {
            *ordinal += 1;
            return term.clone();
        }
        // A node of our making: `__QUILT_HOLE__;` and nothing else.
        if terms.len() == 2
            && is_hole(&terms[0], hole_str)
            && is_semi(&terms[1])
            && only_holes(cmds)
            && targets.contains(ordinal)
        {
            *ordinal += 1;
            return terms[0].clone();
        }
        let mut children = Vec::with_capacity(terms.len());
        let mut new_cmds = Vec::with_capacity(cmds.len());
        let mut it = terms.iter();
        // Set when the child just written was a hole we gave a `;`.
        let mut cut_semi = false;
        for c in cmds {
            if let CmdOrHole::Hole = c {
                let child = it.next().expect("one term per hole");
                if cut_semi && is_semi(child) {
                    cut_semi = false;
                    continue;
                }
                cut_semi = is_hole(child, hole_str) && targets.contains(ordinal);
                children.push(walk(child, hole_str, targets, ordinal));
            } else {
                cut_semi = false;
            }
            new_cmds.push(c.clone());
        }
        tuple(tag, &children, &new_cmds)
    }
    let mut ordinal = 0usize;
    walk(term, hole_str, targets, &mut ordinal)
}

/// Parents whose children are definitions rather than statements: a file, a
/// namespace or `extern "C"` body, a struct/class body. The same node kinds
/// in tree-sitter-c and tree-sitter-cpp.
pub const ITEM_PARENTS: &[&str] = &[
    "translation_unit",
    "declaration_list",
    "field_declaration_list",
];

/// A C-family `Language`: [`TSLanguage<P>`] plus the statement-hole retry
/// described on [`strip_line_hole_semis`]. C and C++ differ only in their
/// provider.
#[derive(Default)]
pub struct CLikeLanguage<P: TSProvider + Default>(TSLanguage<P>);

impl<P: TSProvider + Default> CLikeLanguage<P> {
    /// The statement-hole parse: each hole alone on its line gets a `;`, which
    /// is taken out of the tree again ([`strip_line_hole_semis`]). Used only
    /// if that leaves exactly the author's text — a hole alone on a line can
    /// also be the middle of a multi-line expression, where a `;` either
    /// fails to parse or stays stuck in the tree — and never for a fragment
    /// that is nothing but a hole (`c↖↙x↘↗`), which is an expression.
    fn parse_line_holes(
        &mut self,
        ikind: Option<InnerKind>,
        code: &[FlatNode],
    ) -> Option<TSLanguagePost> {
        let targets = line_hole_ordinals(code);
        let only_a_hole = code.iter().filter(|c| c.is_hole()).count() == 1
            && code.iter().all(|c| match c {
                FlatNode::Str(s) => s.trim().is_empty(),
                _ => true,
            });
        if targets.is_empty() || only_a_hole {
            return None;
        }
        let post = self
            .0
            .parse_plain(ikind, &add_line_hole_semis(code, &targets))
            .ok()?;
        let hole_str = post.hole_str;
        let qterm = strip_line_hole_semis(&arc(post.qterm.clone()), hole_str, &targets);
        let squeeze = |s: &str| s.split_whitespace().collect::<String>();
        let text: String = code
            .iter()
            .map(|c| match c {
                FlatNode::Hole | FlatNode::Splice => hole_str,
                FlatNode::Str(s) => s,
                FlatNode::NewLine => "\n",
            })
            .collect();
        if squeeze(&qterm.coparse()) != squeeze(&text) {
            return None;
        }
        // Each targeted hole's position, read off the tree it now sits in: a
        // definition directly in a file, namespace or class; a statement
        // anywhere else (a function body, a `case`).
        let parents = hole_parents(&qterm, hole_str);
        let mut holes = post.holes.to_vec();
        for &t in &targets {
            if let (Some(h), Some(parent)) = (holes.get_mut(t), parents.get(t)) {
                h.ikind = Some(if ITEM_PARENTS.contains(&&**parent) {
                    InnerKind::Item
                } else {
                    InnerKind::Stmt
                });
            }
        }
        Some(TSLanguagePost {
            qterm: (*qterm).clone(),
            holes: holes.into(),
            hole_str,
        })
    }
}

/// The tag of each hole's parent, holes in tree (= source) order.
fn hole_parents(term: &QTerm, hole_str: &str) -> Vec<Box<str>> {
    fn walk(term: &QTerm, hole_str: &str, out: &mut Vec<Box<str>>) {
        let QTerm::Tuple { tag, terms, .. } = term else {
            return;
        };
        for t in terms {
            match &**t {
                QTerm::Tuple { tag: child, .. } if &**child == hole_str => out.push(tag.clone()),
                _ => walk(t, hole_str, out),
            }
        }
    }
    let mut out = Vec::new();
    walk(term, hole_str, &mut out);
    out
}

impl<P: TSProvider + Default> Language for CLikeLanguage<P> {
    type Post = TSLanguagePost;

    fn parse_pre(&mut self, ikind: Option<InnerKind>, code: &[FlatNode]) -> Result<Self::Post> {
        // Holes standing for whole statements or definitions, first: without
        // their `;` the plain parse can still *succeed*, wrongly — a hole
        // before `x = 1;` reads as the type of a declaration of `x` — and
        // then the hole would be classified by that misreading.
        if let Some(post) = self.parse_line_holes(ikind, code) {
            return Ok(post);
        }

        let err = match self.0.parse_plain(ikind, code) {
            Ok(post) => return Ok(post),
            Err(e) => e,
        };

        // A preprocessor directive on the last line: the grammar ends one with
        // a newline, which the Quilt scanner has already trimmed from before
        // the closing bracket (`c↖#define N 16↗`). A directive needs its
        // newline in the generated code too, so it keeps the one given here.
        if code
            .iter()
            .any(|c| matches!(c, FlatNode::Str(s) if s.trim_start().starts_with('#')))
        {
            let mut with_nl = code.to_vec();
            with_nl.push(FlatNode::Str("\n"));
            if let Ok(post) = self.0.parse_plain(ikind, &with_nl) {
                return Ok(post);
            }
        }

        // A bare expression, parameter, enumerator: a piece of a file rather
        // than a file.
        self.0.parse_fragment(code).ok_or(err)
    }

    fn arity(&self, tag: &str) -> Arity {
        self.0.arity(tag)
    }

    fn separator(&self, tag: &str) -> Option<&'static str> {
        self.0.separator(tag)
    }

    fn typ(&self, tag: &str) -> InnerKind {
        self.0.typ(tag)
    }

    fn classify_term(&self, term: &QTerm) -> InnerKind {
        self.0.classify_term(term)
    }

    fn hashbang(&self) -> Option<&'static str> {
        self.0.hashbang()
    }
}

/// Both languages comment with `//` (and `/* … */`), the default.
impl<P: TSProvider + Default> Comments for CLikeLanguage<P> {}

/// Boxed-`Post` form of [`CLikeLanguage`], for the dynamic registry.
#[derive(Default)]
pub struct DynCLikeLanguage<P: TSProvider + Default>(CLikeLanguage<P>);

impl<P: TSProvider + Default + 'static> Language for DynCLikeLanguage<P> {
    type Post = Box<dyn LanguagePost>;

    fn parse_pre(&mut self, ikind: Option<InnerKind>, code: &[FlatNode]) -> Result<Self::Post> {
        Ok(bx(self.0.parse_pre(ikind, code)?) as Self::Post)
    }

    fn arity(&self, tag: &str) -> Arity {
        self.0.arity(tag)
    }

    fn separator(&self, tag: &str) -> Option<&'static str> {
        self.0.separator(tag)
    }

    fn typ(&self, tag: &str) -> InnerKind {
        self.0.typ(tag)
    }

    fn classify_term(&self, term: &QTerm) -> InnerKind {
        self.0.classify_term(term)
    }

    fn hashbang(&self) -> Option<&'static str> {
        self.0.hashbang()
    }
}
