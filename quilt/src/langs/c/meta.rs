//! The C meta-language: C as a *host* that drives generation.
//!
//! A `.c.quilt` file is a C metaprogram. Like the other string hosts it has no
//! `QTerm` runtime: generated code is a `const char *` (see [`super::ops`]).
//! What it does need — concatenating, joining and lifting strings, which C has
//! no expression for — is a few `static inline` helpers, put at the top of the
//! expanded file by [`CMetaLanguage::prelude`] ([`PRELUDE`]). The expanded file
//! is then plain C11: compile it and run it, and it prints the code it
//! generated.
//!
//! Fragments are heap strings that are never freed. A metaprogram runs once
//! and exits, and freeing would mean tracking which fragment is a literal and
//! which an allocation — for nothing.
//!
//! The operator spellings are function-like, applied to a parenthesised
//! operand the author writes:
//!
//! | glyph | spelling | |
//! |---|---|---|
//! | `↑(x)` | `quilt_lift(x)` | a `_Generic` over integers, floating types, `bool` and strings: each becomes the C literal for its value (before C23 `true` is the *int* `1`, so `↑(true)` is `1`; a `bool` variable lifts as `true`) |
//! | `←(items, n)` | `quilt_join(items, n)` | `n` fragments, one per line |
//! | `⟨T⟩` | `const char *` | |
//! | `⟨N⟩(s)` | `(const char *)(s)` | the identity on strings |
//! | `↓` | — | refused: there is no runtime to evaluate a fragment |

use miette::Result;

use super::ops::{build_quote_str, build_str_code, build_unquote_str};
use crate::lang::Arity;
use crate::meta::{OuterKind, Prelude};
use crate::prelude::{Index, *};
use crate::{meta::MetaLanguage, qterm::QTerm, term::CmdOrHole};

/**************************************************************/

/// The helpers every expanded `.c.quilt` file opens with. Its first line is
/// also the marker that suppresses it, for a file that includes its own copy.
pub const PRELUDE: &str = r#"/* quilt: the string helpers a C metaprogram expands to calls of. */
#include <stdarg.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if defined(__GNUC__) || defined(__clang__)
#define QUILT_FN static inline __attribute__((unused))
#else
#define QUILT_FN static inline
#endif

QUILT_FN const char *quilt_cat(const char *const *parts, size_t n) {
    size_t len = 0;
    for (size_t i = 0; i < n; i++) len += strlen(parts[i]);
    char *s = malloc(len + 1), *p = s;
    if (!s) abort();
    for (size_t i = 0; i < n; i++) {
        size_t k = strlen(parts[i]);
        memcpy(p, parts[i], k);
        p += k;
    }
    *p = '\0';
    return s;
}

QUILT_FN const char *quilt_join(const char *const *items, size_t n) {
    size_t len = n;
    for (size_t i = 0; i < n; i++) len += strlen(items[i]);
    char *s = malloc(len + 1), *p = s;
    if (!s) abort();
    for (size_t i = 0; i < n; i++) {
        size_t k = strlen(items[i]);
        if (i > 0) *p++ = '\n';
        memcpy(p, items[i], k);
        p += k;
    }
    *p = '\0';
    return s;
}

QUILT_FN const char *quilt_fmt(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    int len = vsnprintf(NULL, 0, fmt, ap);
    va_end(ap);
    char *s = malloc((size_t)len + 1);
    if (!s) abort();
    va_start(ap, fmt);
    vsnprintf(s, (size_t)len + 1, fmt, ap);
    va_end(ap);
    return s;
}

QUILT_FN const char *quilt_lift_ll(long long v) { return quilt_fmt("%lld", v); }

QUILT_FN const char *quilt_lift_ull(unsigned long long v) {
    return quilt_fmt(v > 9223372036854775807ull ? "%lluu" : "%llu", v);
}

QUILT_FN const char *quilt_lift_bool(bool v) { return v ? "true" : "false"; }

/* The shortest text that reads back as the same double, always with a `.` or
   an exponent so it stays a floating literal. */
QUILT_FN const char *quilt_lift_dbl(double v) {
    char buf[32];
    for (int prec = 1; prec <= 17; prec++) {
        snprintf(buf, sizeof buf, "%.*g", prec, v);
        if (strtod(buf, NULL) == v) break;
    }
    return strpbrk(buf, ".eEn") ? quilt_fmt("%s", buf) : quilt_fmt("%s.0", buf);
}

/* A double-quoted C literal: `"` and `\` escaped, `??` broken up so no
   trigraph forms, control characters (UTF-8's included) as octal escapes. */
QUILT_FN const char *quilt_lift_str(const char *s) {
    char *out = malloc(strlen(s) * 8 + 3), *p = out;
    if (!out) abort();
    const unsigned char *u = (const unsigned char *)s;
    *p++ = '"';
    for (size_t i = 0; u[i]; i++) {
        unsigned char c = u[i];
        if (c == '"' || c == '\\') { *p++ = '\\'; *p++ = (char)c; }
        else if (c == '\n') { *p++ = '\\'; *p++ = 'n'; }
        else if (c == '\r') { *p++ = '\\'; *p++ = 'r'; }
        else if (c == '\t') { *p++ = '\\'; *p++ = 't'; }
        else if (c == '?' && p[-1] == '?') { *p++ = '\\'; *p++ = '?'; }
        else if (c < 0x20 || c == 0x7f) p += sprintf(p, "\\%03o", c);
        else if (c == 0xc2 && u[i + 1] >= 0x80 && u[i + 1] <= 0x9f) {
            p += sprintf(p, "\\%03o\\%03o", c, u[i + 1]);
            i++;
        } else *p++ = (char)c;
    }
    *p++ = '"';
    *p = '\0';
    return out;
}

#define quilt_lift(x) _Generic((x), \
    bool: quilt_lift_bool, \
    char *: quilt_lift_str, \
    const char *: quilt_lift_str, \
    float: quilt_lift_dbl, \
    double: quilt_lift_dbl, \
    long double: quilt_lift_dbl, \
    unsigned char: quilt_lift_ull, \
    unsigned short: quilt_lift_ull, \
    unsigned int: quilt_lift_ull, \
    unsigned long: quilt_lift_ull, \
    unsigned long long: quilt_lift_ull, \
    default: quilt_lift_ll)(x)"#;

#[derive(Default)]
pub struct CMetaLanguage;

impl MetaLanguage for CMetaLanguage {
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

    /// Identity: there is no accumulator; a sequence goes through `←`.
    fn wrap_child(&self, qterm: Arc<QTerm>, _okind: OuterKind) -> Result<Arc<QTerm>> {
        Ok(qterm)
    }

    /// `↑(x)` is `quilt_lift(x)`: the C literal for a host value, chosen by
    /// its type. C's literals are also C++'s, so the lift works into a C++
    /// quote too; any other target would need a runtime to build its literal.
    fn lift_str(&self, target: &str) -> Result<&'static str> {
        match target {
            "" | "c" | "h" | "cpp" | "cxx" | "cc" | "hpp" => Ok("quilt_lift"),
            _ => miette::bail!(
                "c can't lift into {target:?}: `quilt_lift` spells only C literals (valid in \
                 C++ too) — the string-based meta has no `QTerm` runtime to build a {target} \
                 literal with"
            ),
        }
    }

    /// `←(items, n)` joins `n` fragments, one per line. A C array does not
    /// know its length, so the author passes it — the operand is theirs.
    fn emit_str(&self) -> Result<&'static str> {
        Ok("quilt_join")
    }

    fn reduce_str(&self, target: &str) -> Result<&'static str> {
        miette::bail!(
            "c can't reduce `{target}↓`: the string-based meta has no `QTerm` runtime to \
             evaluate a fragment — compute the value in ordinary C and splice it with `↙…↘`"
        )
    }

    /// A generated fragment is a `const char *`.
    fn type_str(&self) -> Result<&'static str> {
        Ok("const char *")
    }

    /// A name is its own text: `⟨N⟩(s)` is a cast to `const char *`, the
    /// identity on strings.
    fn name_str(&self) -> Result<&'static str> {
        Ok("(const char *)")
    }

    fn prelude(&self, _targets: &[&str]) -> Option<Prelude> {
        let marker = PRELUDE.lines().next().unwrap_or(PRELUDE);
        Some(Prelude {
            text: PRELUDE.into(),
            markers: vec![marker.into()],
        })
    }
}
