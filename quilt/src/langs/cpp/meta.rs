//! The C++ meta-language: C++ as a *host* that drives generation.
//!
//! A `.cpp.quilt` file is a C++ metaprogram. Like the Nix and Lean hosts it
//! has **no runtime library**: generated code is a plain `std::string` (see
//! [`super::ops`]). A quote `↖ … ↗` expands to a `std::string` expression and a
//! host unquote `↙x↘` to an operand of its `+`, so compiling and running the
//! expanded program yields the generated code as a string. The only thing it
//! needs is `<string>`, which [`CppMetaLanguage::prelude`] includes.
//!
//! Because everything is a string, a C++ host can generate *any* target
//! language — `cpp↖…↗`, `py↖…↗`, `wgsl↖…↗` all reconstruct the same way.
//!
//! The operator spellings are function-like, applied to a parenthesised
//! operand the author writes: `↑(n)` is `std::to_string(n)`, `←(lines)` joins a
//! sequence of fragments.

use miette::Result;

use super::ops::{build_quote_str, build_str_code, build_unquote_str};
use crate::lang::Arity;
use crate::meta::{OuterKind, Prelude};
use crate::prelude::{Index, *};
use crate::{meta::MetaLanguage, qterm::QTerm, term::CmdOrHole};

/**************************************************************/

#[derive(Default)]
pub struct CppMetaLanguage;

impl MetaLanguage for CppMetaLanguage {
    fn expand_tuple(
        &self,
        _lang1: &str,
        _tag: &str,
        qterms: &[Arc<QTerm>],
        cmds: &[CmdOrHole],
        _arity: Arity,
    ) -> Result<Arc<QTerm>> {
        // Strings have no builder/accumulator, so variadic and fixed nodes
        // reconstruct identically: literal text plus spliced children.
        Ok(build_str_code(cmds, qterms))
    }

    fn expand_quote(
        &self,
        _lang1: &str,
        _tag: &str,
        _i: Index,
        lang2: &str,
        qterm: &Arc<QTerm>,
        _cmds: &[CmdOrHole],
    ) -> Result<Arc<QTerm>> {
        Ok(build_quote_str(lang2, qterm))
    }

    fn expand_unquote(
        &self,
        _lang1: &str,
        _tag: &str,
        _i: Index,
        lang2: &str,
        qterm: &Arc<QTerm>,
        _cmds: &[CmdOrHole],
    ) -> Result<Arc<QTerm>> {
        Ok(build_unquote_str(lang2, qterm))
    }

    /// Identity: the string model has no `b_` accumulator to emit/splice into,
    /// so a child is woven into its parent purely by `expand_tuple`'s
    /// concatenation. A child that is itself a sequence goes through `←`
    /// instead — see [`Self::emit_str`].
    fn wrap_child(&self, qterm: Arc<QTerm>, _okind: OuterKind) -> Result<Arc<QTerm>> {
        Ok(qterm)
    }

    /// `↑(x)` renders a host number as text for a splice: `std::to_string`.
    /// There is no runtime `QTerm`, so cross-language lifts have no spelling.
    /// (A `std::string` needs no lift at all — splice it directly.)
    fn lift_str(&self, target: &str) -> Result<&'static str> {
        match target {
            // Every alias `langs/omni.rs` registers for C++, so the lift works
            // in a `cxx↖…↗` quote as well as a `cpp↖…↗` one.
            "" | "cpp" | "cxx" | "cc" | "hpp" => Ok("std::to_string"),
            _ => miette::bail!(
                "cpp can't lift into {target:?}: only homogeneous `std::to_string` — the \
                 string-based meta has no `QTerm` runtime to build a {target} literal with"
            ),
        }
    }

    /// `←(items)` joins a sequence of fragments into the surrounding
    /// container, one per line — the functional reading of emit, since there
    /// is no `b_` accumulator to append to. `items` is anything a range-`for`
    /// can walk whose elements concatenate onto a `std::string` (a
    /// `std::vector<std::string>`, typically, built in an ordinary loop).
    ///
    /// The spelling is an immediately-invoked generic lambda, so it needs no
    /// runtime library and nothing beyond `<string>`. A newline is the one
    /// separator that is right for every container a sequence goes in —
    /// statements, members, definitions — and C++ is whitespace-insensitive
    /// elsewhere; for any other separator, join the strings yourself.
    fn emit_str(&self) -> Result<&'static str> {
        Ok("[](const auto& items) { std::string s; bool first = true; \
            for (const auto& item : items) { if (!first) s += '\\n'; first = false; s += item; } \
            return s; }")
    }

    /// No spelling: `↓` compiles a term and deserializes the result back, which
    /// needs the `QTerm` runtime this host doesn't have. Generation-time
    /// evaluation is ordinary C++ — compute the value outside the quote and
    /// splice it with `↙…↘`.
    fn reduce_str(&self, target: &str) -> Result<&'static str> {
        miette::bail!(
            "cpp can't reduce `{target}↓`: the string-based meta has no `QTerm` runtime to \
             evaluate a fragment — compute the value in ordinary C++ and splice it with `↙…↘`"
        )
    }

    /// A generated fragment *is* a `std::string`, so that is the type `⟨T⟩`
    /// names.
    fn type_str(&self) -> Result<&'static str> {
        Ok("std::string")
    }

    /// In the string model a name is its own text, so `⟨N⟩(x)` is the identity
    /// on strings — `std::string`'s converting constructor, which also accepts
    /// a `const char*`.
    fn name_str(&self) -> Result<&'static str> {
        Ok("std::string")
    }

    /// Every fragment is a `std::string`, so an expanded file opens with
    /// `<string>` unless it already includes it.
    fn prelude(&self, _targets: &[&str]) -> Option<Prelude> {
        Some(Prelude::new("#include <string>", ["#include <string>"]))
    }
}
