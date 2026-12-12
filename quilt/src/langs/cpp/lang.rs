//! The C++ language.
//!
//! C++ is both a quotable *target* (`cpp↖ … ↗` inside Rust, Python, …) and a
//! *host* that drives generation itself (see [`super::meta`]). This module is
//! the `Language` half — parsing C++ fragments into a `QTerm` — built on the
//! shared tree-sitter helper over the vendored upstream `tree-sitter-cpp`.
//!
//! The hole needs no grammar patch: `__QUILT_HOLE__` is a valid C++
//! identifier, so it parses in expression, type, declarator and name position,
//! and `treesitter.rs` recognises it by byte range whatever node kind it lands
//! in. Two shapes need help on top of the plain parse, which [`CppLanguage`]
//! gives them:
//!
//! 1. **A hole standing for a whole statement or definition** — alone on its
//!    line, in a function body, a namespace or a class. An identifier alone
//!    is not a statement until it has a `;`, so each such hole gets one, and
//!    the `;` is taken back out of the tree afterwards
//!    ([`strip_line_hole_semis`]) so the spliced statement brings its own.
//!    This is tried *before* the plain parse, because without the `;` the
//!    plain parse can succeed by misreading the hole (as the type of the
//!    declaration on the next line), and is kept only if it gives back
//!    exactly the author's text.
//! 2. **A bare expression** — `cpp↖a + ↙b↘↗`. The grammar's root holds
//!    declarations and statements, and an expression is only a statement with
//!    its `;`, so on its own it is a parse error. It is retried as the argument
//!    of a call, `q(…);` ([`CppProvider::fragment_wrappers`]), alongside the
//!    other piece that only exists inside a construct: a parameter.
//!
use crate::{
    lang::{Arity, Comments, FlatNode, InnerKind, Language, LanguagePost},
    prelude::*,
    qterm::{QTerm, QTermTag},
    term::{CmdOrHole, Term},
    treesitter::{FragmentWrapper, TSLanguage, TSLanguagePost, TSProvider},
};
use miette::Result;
use tree_sitter::Parser;

/**************************************************************/

pub struct CppProvider(tree_sitter::Parser);

impl Default for CppProvider {
    fn default() -> Self {
        let mut parser = Parser::new();
        parser
            .set_language(&crate::grammars::cpp::LANGUAGE.into())
            .expect("Error loading C++ parser");
        Self(parser)
    }
}

/// The node kinds of the grammar's `expression` supertype (from its
/// `node-types.json`), plus the brace-enclosed `initializer_list`, which is an
/// expression wherever an argument is. These are what a bare-expression
/// fragment may come back as from the `q(…);` wrapper — and so is the hole
/// itself, which the parse has already retagged by the time the wrapper looks
/// for it: a quote that is nothing but a splice, `cpp↖↙x↘↗`.
const EXPRESSIONS: &[&str] = &[
    "__QUILT_HOLE__",
    "alignof_expression",
    "assignment_expression",
    "binary_expression",
    "call_expression",
    "cast_expression",
    "char_literal",
    "co_await_expression",
    "compound_literal_expression",
    "concatenated_string",
    "conditional_expression",
    "delete_expression",
    "extension_expression",
    "false",
    "field_expression",
    "fold_expression",
    "generic_expression",
    "identifier",
    "initializer_list",
    "lambda_expression",
    "new_expression",
    "null",
    "number_literal",
    "offsetof_expression",
    "parameter_pack_expansion",
    "parenthesized_expression",
    "pointer_expression",
    "qualified_identifier",
    "raw_string_literal",
    "requires_expression",
    "sizeof_expression",
    "string_literal",
    "subscript_expression",
    "template_function",
    "this",
    "true",
    "unary_expression",
    "update_expression",
    "user_defined_literal",
];

/// Definitions that only make sense at namespace or class scope — the things
/// a C++ file is a sequence of. (`declaration` is deliberately absent: `int x
/// = 1;` is as much a statement inside a function body as a definition
/// outside one, and a statement is what it is classified as.)
fn is_item_tag(tag: &str) -> bool {
    tag.starts_with("preproc_")
        || matches!(
            tag,
            "function_definition"
                | "template_declaration"
                | "template_instantiation"
                | "namespace_definition"
                | "namespace_alias_definition"
                | "class_specifier"
                | "struct_specifier"
                | "union_specifier"
                | "enum_specifier"
                | "alias_declaration"
                | "using_declaration"
                | "type_definition"
                | "linkage_specification"
                | "concept_definition"
                | "static_assert_declaration"
                | "field_declaration"
                | "access_specifier"
                | "friend_declaration"
                | "module_declaration"
                | "import_declaration"
                | "export_declaration"
        )
}

impl TSProvider for CppProvider {
    fn parser(&mut self) -> &mut tree_sitter::Parser {
        &mut self.0
    }

    fn hole_str(&self) -> &'static str {
        // Also the first entry of `EXPRESSIONS`.
        //
        // A valid C++ identifier (reserved for the implementation, since it
        // begins with a double underscore, so it cannot collide with a name a
        // user means), and the same spelling nix, lean and sql use.
        "__QUILT_HOLE__"
    }

    /// Derived from the grammar's `REPEAT` rules by `bin/gen-arity`, not
    /// hand-curated — see `quilt/src/langs/arity.rs` (#202).
    fn arity(&self, tag: &str) -> Arity {
        Arity::from_table(crate::langs::arity::CPP, tag)
    }

    /// `,` for the kinds `bin/gen-arity` finds comma-separated (#293).
    fn separator(&self, tag: &str) -> Option<&'static str> {
        crate::lang::comma_separator(crate::langs::arity::CPP_COMMA_SEPARATED, tag)
    }

    fn typ(&self, tag: &str) -> InnerKind {
        match tag {
            "translation_unit" => InnerKind::File,
            t if is_item_tag(t) => InnerKind::Item,
            t if t.ends_with("_statement")
                || matches!(t, "declaration" | "for_range_loop" | "co_return_statement") =>
            {
                InnerKind::Stmt
            }
            _ => InnerKind::Expr,
        }
    }

    /// The kind a hole's *position* demands. The hole is an identifier (or a
    /// type identifier) wherever it stands, so its tag says little — its
    /// parent says where it is. A hole directly in a function body is a
    /// statement; directly in a file, a namespace or a class body, a
    /// definition. (A hole written alone on its line arrives here wrapped in
    /// the `;` [`CppLanguage`] gave it; that retry sets those holes' kinds
    /// itself.)
    fn hole_kind(&self, node: tree_sitter::Node) -> InnerKind {
        match node.parent().map(|p| p.kind()) {
            Some("compound_statement") => InnerKind::Stmt,
            Some("translation_unit" | "declaration_list" | "field_declaration_list") => {
                InnerKind::Item
            }
            _ => InnerKind::Expr,
        }
    }

    /// Squash the `translation_unit` around a fragment of one top-level node,
    /// so the term is the declaration or statement itself; several nodes (or
    /// none) stay a whole file. Unlike TypeScript's, an expression statement
    /// keeps its `;` — C++ has no automatic semicolon insertion, so dropping it
    /// would change the code — and a bare expression reaches a `QTerm` through
    /// the `q(…);` wrapper instead, never through here.
    fn unwrap(&self, qterm: QTerm, ikind: Option<InnerKind>) -> Result<(QTerm, InnerKind)> {
        if qterm.tag() != QTermTag::tuple("translation_unit") || qterm.len() != 1 {
            return Ok((qterm, InnerKind::File));
        }
        let squashed = qterm.squash();
        let kind = match &squashed {
            QTerm::Tuple { tag, .. } => self.typ(tag),
            _ => InnerKind::Stmt,
        };
        Ok((squashed, ikind.unwrap_or(kind)))
    }

    /// A fragment that only exists inside a construct: a bare expression (the
    /// argument of a call) or a parameter. Expressions come first, since they
    /// are by far the commonest fragment. (There is no enumerator wrapper: an
    /// enumerator, `RED = 1`, is also an assignment expression, so it would
    /// never be reached — and a class member, `int x = 0;`, already parses as
    /// a declaration.)
    fn fragment_wrappers(&self) -> &'static [FragmentWrapper] {
        &[
            FragmentWrapper {
                before: "q(",
                after: ");",
                container: "argument_list",
                fragments: EXPRESSIONS,
                leading: &[],
            },
            FragmentWrapper {
                before: "void q(",
                after: ");",
                container: "parameter_list",
                fragments: &[
                    "parameter_declaration",
                    "optional_parameter_declaration",
                    "variadic_parameter_declaration",
                ],
                leading: &[],
            },
        ]
    }

    /// Classify a whole parsed fragment: a file of one node is that node.
    fn classify_term(&self, term: &QTerm) -> InnerKind {
        match term {
            QTerm::Tuple { tag, terms, .. } if &**tag == "translation_unit" => match terms.len() {
                1 => self.classify_term(&terms[0]),
                _ => InnerKind::File,
            },
            QTerm::Tuple { tag, .. } => self.typ(tag),
            _ => InnerKind::default(),
        }
    }
}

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

/// The C++ `Language`: [`TSLanguage<CppProvider>`] plus the statement-hole
/// retry described on [`strip_line_hole_semis`].
#[derive(Default)]
pub struct CppLanguage(TSLanguage<CppProvider>);

impl CppLanguage {
    /// The statement-hole parse: each hole alone on its line gets a `;`, which
    /// is taken out of the tree again ([`strip_line_hole_semis`]). Used only
    /// if that leaves exactly the author's text — a hole alone on a line can
    /// also be the middle of a multi-line expression, where a `;` either
    /// fails to parse or stays stuck in the tree — and never for a fragment
    /// that is nothing but a hole (`cpp↖↙x↘↗`), which is an expression.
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
                h.ikind = Some(match &**parent {
                    "translation_unit" | "declaration_list" | "field_declaration_list" => {
                        InnerKind::Item
                    }
                    _ => InnerKind::Stmt,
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

impl Language for CppLanguage {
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

impl Comments for CppLanguage {}

/// Boxed-`Post` form of [`CppLanguage`], for the dynamic registry.
#[derive(Default)]
pub struct DynCppLanguage(CppLanguage);

impl Language for DynCppLanguage {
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
