//! The C++ language.
//!
//! C++ is both a quotable *target* (`cpp↖ … ↗` inside Rust, Python, …) and a
//! *host* that drives generation itself (see [`super::meta`]). This module is
//! the `Language` half — parsing C++ fragments into a `QTerm` — built on the
//! shared tree-sitter helper over the vendored `tree-sitter-cpp` (the
//! `QuiltLang` fork, unpatched).
//!
//! The hole needs no grammar patch: `__QUILT_HOLE__` is a valid C++
//! identifier, so it parses in expression, type, declarator and name position,
//! and `treesitter.rs` recognises it by byte range whatever node kind it lands
//! in. Two shapes need help on top of the plain parse:
//!
//! 1. **A hole standing for a whole statement or definition** — alone on its
//!    line, in a function body, a namespace or a class. That retry is shared
//!    with C: see [`crate::langs::clike::lang`].
//! 2. **A bare expression** — `cpp↖a + ↙b↘↗`. The grammar's root holds
//!    declarations and statements, and an expression is only a statement with
//!    its `;`, so on its own it is a parse error. It is retried as the argument
//!    of a call, `q(…);` ([`CppProvider::fragment_wrappers`]), alongside the
//!    other piece that only exists inside a construct: a parameter.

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
            Some(p) if ITEM_PARENTS.contains(&p) => InnerKind::Item,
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

/// The C++ `Language`: [`CppProvider`] plus the statement-hole retry the C
/// family shares ([`CLikeLanguage`]).
pub type CppLanguage = CLikeLanguage<CppProvider>;

/// Boxed-`Post` form of [`CppLanguage`], for the dynamic registry.
pub type DynCppLanguage = DynCLikeLanguage<CppProvider>;
