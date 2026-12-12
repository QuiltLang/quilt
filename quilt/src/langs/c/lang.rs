//! The C language.
//!
//! C is both a quotable *target* (`c↖ … ↗` inside Rust, Python, …) and a
//! *host* that drives generation itself (see [`super::meta`]). This module is
//! the `Language` half, over the vendored `tree-sitter-c` (the `QuiltLang`
//! fork, unpatched) — the grammar tree-sitter-cpp is built on, so almost
//! everything here is shared with C++ ([`crate::langs::clike`]).
//!
//! The hole needs no grammar patch: `__QUILT_HOLE__` is a valid C identifier
//! (reserved for the implementation, so it cannot collide with a user's
//! name). A hole alone on its line stands for a statement or definition (the
//! shared retry in [`crate::langs::clike::lang`]); a bare expression is
//! retried as the argument of a call, `q(…);` ([`CProvider::fragment_wrappers`]).

use crate::{
    lang::{Arity, InnerKind},
    langs::clike::lang::{CLikeLanguage, DynCLikeLanguage, ITEM_PARENTS},
    qterm::{QTerm, QTermTag},
    term::Term,
    treesitter::{FragmentWrapper, TSProvider},
};
use miette::Result;
use tree_sitter::Parser;

/**************************************************************/

pub struct CProvider(tree_sitter::Parser);

impl Default for CProvider {
    fn default() -> Self {
        let mut parser = Parser::new();
        parser
            .set_language(&crate::grammars::c::LANGUAGE.into())
            .expect("Error loading C parser");
        Self(parser)
    }
}

/// The node kinds of the grammar's `expression` supertype (from its
/// `node-types.json`), and the hole itself, which the parse has already retagged
/// when the `q(…);` wrapper looks for it (a quote that is nothing but a
/// splice, `c↖↙x↘↗`).
const EXPRESSIONS: &[&str] = &[
    "__QUILT_HOLE__",
    "alignof_expression",
    "assignment_expression",
    "binary_expression",
    "call_expression",
    "cast_expression",
    "char_literal",
    "compound_literal_expression",
    "concatenated_string",
    "conditional_expression",
    "extension_expression",
    "false",
    "field_expression",
    "generic_expression",
    "gnu_asm_expression",
    "identifier",
    "null",
    "number_literal",
    "offsetof_expression",
    "parenthesized_expression",
    "pointer_expression",
    "sizeof_expression",
    "string_literal",
    "subscript_expression",
    "true",
    "unary_expression",
    "update_expression",
];

/// Definitions that only make sense at file scope or in a struct body — what
/// a C file is a sequence of. (`declaration` is absent: `int x = 1;` is as much
/// a statement in a function body as a definition outside one.)
fn is_item_tag(tag: &str) -> bool {
    tag.starts_with("preproc_")
        || matches!(
            tag,
            "function_definition"
                | "struct_specifier"
                | "union_specifier"
                | "enum_specifier"
                | "type_definition"
                | "linkage_specification"
                | "field_declaration"
        )
}

impl TSProvider for CProvider {
    fn parser(&mut self) -> &mut tree_sitter::Parser {
        &mut self.0
    }

    fn hole_str(&self) -> &'static str {
        // Also the first entry of `EXPRESSIONS`.
        "__QUILT_HOLE__"
    }

    /// Derived from the grammar's `REPEAT` rules by `bin/gen-arity`, not
    /// hand-curated — see `quilt/src/langs/arity.rs` (#202).
    fn arity(&self, tag: &str) -> Arity {
        Arity::from_table(crate::langs::arity::C, tag)
    }

    /// `,` for the kinds `bin/gen-arity` finds comma-separated (#293).
    fn separator(&self, tag: &str) -> Option<&'static str> {
        crate::lang::comma_separator(crate::langs::arity::C_COMMA_SEPARATED, tag)
    }

    fn typ(&self, tag: &str) -> InnerKind {
        match tag {
            "translation_unit" => InnerKind::File,
            t if is_item_tag(t) => InnerKind::Item,
            t if t.ends_with("_statement") || t == "declaration" => InnerKind::Stmt,
            _ => InnerKind::Expr,
        }
    }

    /// The kind a hole's *position* demands, read off its parent: directly in
    /// a function body, a statement; directly in a file or struct body, a
    /// definition.
    fn hole_kind(&self, node: tree_sitter::Node) -> InnerKind {
        match node.parent().map(|p| p.kind()) {
            Some("compound_statement") => InnerKind::Stmt,
            Some(p) if ITEM_PARENTS.contains(&p) => InnerKind::Item,
            _ => InnerKind::Expr,
        }
    }

    /// Squash the `translation_unit` around a fragment of one top-level node;
    /// several nodes (or none) stay a whole file. An expression statement
    /// keeps its `;`, which is part of the code.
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

    /// A bare expression (the argument of a call) or a parameter.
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
                fragments: &["parameter_declaration", "variadic_parameter"],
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

/// The C `Language`: [`CProvider`] plus the statement-hole retry the C family
/// shares ([`CLikeLanguage`]).
pub type CLanguage = CLikeLanguage<CProvider>;

/// Boxed-`Post` form of [`CLanguage`], for the dynamic registry.
pub type DynCLanguage = DynCLikeLanguage<CProvider>;
