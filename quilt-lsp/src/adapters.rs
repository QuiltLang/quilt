//! Language adapters: the only language-specific surface of the server.
//!
//! Mirroring quilt's own `Language` / `MetaLanguage` split:
//!
//! * [`LanguageAdapter`] — a language that can appear as a **quoted fragment /
//!   downstream target** (every supported language, including weak ones like
//!   WGSL). It knows how to wrap a fragment so its server can parse it, what
//!   server to talk to, and how to mask holes inside a fragment.
//! * [`MetaLanguageAdapter`] — a language strong enough to be the **ground /
//!   host** that drives a whole `.quilt` file (Rust, Python, Lean — *not*
//!   WGSL). It knows how to reabsorb stage-0 splices as ground code and where
//!   the project root is.
//!
//! A host language (Rust) implements both and is registered in both registries;
//! a target-only language (WGSL) implements only [`LanguageAdapter`]. A file's
//! ground language must resolve a [`MetaLanguageAdapter`] to get full support;
//! otherwise it degrades to quilt-only (syntactic) features.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tower_lsp::lsp_types::Url;

/// How a host language reabsorbs inlined stage-0 `↙…↘` splices as a single
/// ground expression: `open` + each body + `terminator`, then `close`. For Rust
/// this is a block expression `{ a; b; }`.
pub struct SpliceBlock {
    pub open: &'static str,
    pub terminator: &'static str,
    pub close: &'static str,
}

/// How a language spells comments, so the projection can translate quilt's
/// `⟨//⟩` / `⟨/*⟩…⟨*/⟩` comment glyphs into delimiters the host parser accepts.
///
/// [`line`](CommentSyntax::line) is *taken from quilt* — `quilt::langs::line_comment`,
/// which resolves the language's own `Comments::LINE` through the registry —
/// rather than declared here a second time. It is the same fact quilt needs to
/// write the `DO NOT EDIT` header onto a generated file, and two copies of a
/// per-language fact is how the two come to disagree (issue #194). The one
/// adapter that still declares its own is [`HtmlAdapter`], because quilt
/// correctly has no line comment for a language whose comments are delimited.
///
/// The block delimiters stay here. They are not purely a language fact: for
/// Python and the shells there *is* no block comment, and what these fields
/// hold is the projection's choice of a syntactically-inert delimiter that will
/// do instead. Encoding those in quilt would put an LSP workaround in the
/// language registry.
#[derive(Debug, Clone, Copy)]
pub struct CommentSyntax {
    /// Line-comment introducer, e.g. `//`.
    pub line: &'static str,
    /// Block-comment open/close, e.g. `/*` and `*/`.
    pub block_open: &'static str,
    pub block_close: &'static str,
}

/// The line-comment introducer quilt's language registry declares for `lang`,
/// for [`CommentSyntax::line`].
///
/// Panics if quilt has no line comment for `lang`. That is a static fact about
/// a name written in this file, and `comment_syntax_comes_from_quilt` calls
/// every adapter here, so a wrong name fails the test suite rather than a
/// running server. The languages quilt answers `None` for — HTML, plain text —
/// do not call this.
#[cfg(any(
    feature = "rust",
    feature = "python",
    feature = "wgsl",
    feature = "bash",
    feature = "zsh",
    feature = "lean",
    feature = "nix",
    feature = "sql",
    feature = "c",
    feature = "cpp",
))]
fn line_comment(lang: &str) -> &'static str {
    quilt::langs::line_comment(lang)
        .unwrap_or_else(|| panic!("quilt's language registry has no line comment for {lang:?}"))
}

/// A language that can be analyzed as an embedded fragment / downstream target.
pub trait LanguageAdapter: Send + Sync {
    /// LSP `languageId` for documents of this language (e.g. `"rust"`).
    fn language_id(&self) -> &'static str;
    /// File extension for this language's virtual documents (e.g. `"rs"`).
    fn virtual_extension(&self) -> &'static str;
    /// Downstream LSP server command, or `None` for highlight-only languages.
    fn server_command(&self) -> Option<(String, Vec<String>)>;
    /// Identifier used to mask holes (nested unquotes/glyphs) inside a fragment
    /// of this language, keeping it parseable (e.g. `"__q__"`).
    fn splice_placeholder(&self) -> &'static str;
    /// Wrap a quoted fragment body so the server parses it; returns
    /// `(prologue, epilogue)`. `n` disambiguates multiple fragments.
    fn wrap_fragment(&self, n: usize) -> (String, String);
    /// How this language spells comments, used to translate quilt's `⟨//⟩` /
    /// `⟨/*⟩…⟨*/⟩` glyphs into something the downstream parser accepts.
    fn comment_syntax(&self) -> CommentSyntax;
    /// Whether downstream diagnostics for this language should be surfaced —
    /// consulted both for a ground projection (keyed on the file's ground
    /// language) and for each per-fragment embedded document.
    ///
    /// Default `true`. A language opts out when its projection cannot be made
    /// faithful enough for the downstream server's errors to mean anything. The
    /// bar is deliberately high: placeholders that merely *mistype* are fixable
    /// with [`MetaLanguageAdapter::ground_prologue`] (see [`PythonAdapter`]),
    /// so the remaining honest reason to opt out is a projection whose missing
    /// context cannot be reconstructed statically at all (see [`LeanAdapter`]).
    fn publishes_diagnostics(&self) -> bool {
        true
    }
}

/// A language strong enough to be the ground/host of a `.quilt` file.
pub trait MetaLanguageAdapter: Send + Sync {
    /// Placeholder for a ground-level glyph operator (`↑↓←⟨T⟩⟨N⟩`).
    fn glyph_placeholder(&self) -> &'static str;
    /// How to wrap inlined stage-0 splice bodies as one ground expression.
    fn splice_block(&self) -> SpliceBlock;
    /// Discover the project root for the overlay (e.g. nearest `Cargo.toml`).
    fn find_root(&self, file: &Path) -> Option<PathBuf>;
    /// Synthetic text prepended to the ground projection, declaring whatever the
    /// projection's placeholders need in order to *typecheck* rather than merely
    /// parse. Default empty (Rust needs nothing: `__q__` is an unresolved name,
    /// and any diagnostic on it lands on synthetic text and is dropped).
    ///
    /// This is the general answer to "the placeholder mistypes the ground line
    /// that consumes it": give the placeholder a type the downstream server
    /// accepts everywhere. Python binds `__q__` to `Any`, so that `q.coparse()`,
    /// `q.↓` and `↑(x)` all check out.
    ///
    /// The prologue occupies leading lines of the virtual document with no quilt
    /// counterpart. Positions map correctly by construction (it is emitted as one
    /// synthetic span), and diagnostics landing inside it are dropped — see
    /// [`crate::projection::Projection::is_in_prologue`]. Must end in a newline
    /// when non-empty.
    fn ground_prologue(&self) -> &'static str {
        ""
    }
    /// Downstream initialization options for a freshly-spawned server rooted at a
    /// project. `file` is the de-quilted overlay path; `detached` is true when the
    /// root has no project manifest and the file is analyzed standalone — in which
    /// case rust-analyzer must be told to treat it as a *detached file*, or its
    /// semantic features (hover/definition/completion) return nothing.
    fn server_init_options(&self, file: &Path, detached: bool) -> Value {
        let _ = (file, detached);
        json!({})
    }
    /// Whether `root` (the result of [`Self::find_root`]) lacks a project manifest
    /// so the file must be analyzed as a standalone/detached file. Default `false`
    /// (the server roots anywhere, like pyright). Rust overrides this to detect a
    /// manifest-less directory (a workspace orphan), which it then names in
    /// [`Self::server_init_options`].
    fn is_detached_root(&self, root: &Path) -> bool {
        let _ = root;
        false
    }
}

/// Whether `key` names a language this server recognizes as a filename
/// extension (mirroring the keys registered in quilt's `Omni`). Distinct from
/// having an adapter: a key can be known without one compiled in.
pub fn is_known_lang(key: &str) -> bool {
    matches!(
        key,
        "rs" | "rust"
            | "py"
            | "python"
            | "txt"
            | "text"
            | "wgsl"
            | "html"
            | "bash"
            | "zsh"
            | "lean"
            | "lean4"
            | "nix"
            | "sql"
            | "mysql"
            | "mariadb"
            | "c"
            | "h"
            | "cpp"
            | "cxx"
            | "cc"
            | "hpp"
    )
}

/// Language-extension chain from a `.quilt` URL, ground (host) language first,
/// mirroring `lang_chain` in quilt's `bin.rs`: peel known-language extensions
/// off the stem right-to-left — the rightmost is the ground language and the
/// rest are the default languages for successively deeper un-annotated quotes.
/// `shaders.wgsl.rs.quilt` → `["rs", "wgsl"]`, `foo.rs.quilt` → `["rs"]`,
/// `foo.quilt` → `[]`. The basename never counts, even when it looks like a
/// language; an unknown rightmost extension is kept (`a.b.quilt` → `["b"]`) so
/// callers discover it resolves no adapter.
pub fn lang_chain(uri: &Url) -> Vec<String> {
    let Some(seg) = uri.path_segments().and_then(|mut s| s.next_back()) else {
        return Vec::new();
    };
    let name = seg.replace("%20", " ");
    let Some(stem) = name.strip_suffix(".quilt") else {
        return Vec::new();
    };
    let parts: Vec<&str> = stem.split('.').collect();
    let exts = &parts[1..];
    let mut chain: Vec<String> = exts
        .iter()
        .rev()
        .take_while(|part| is_known_lang(part))
        .map(|s| (*s).to_string())
        .collect();
    if chain.is_empty() {
        chain.extend(exts.last().map(|s| (*s).to_string()));
    }
    chain
}

/// Extract the ground-language key from a `.quilt` URL.
/// `foo.rs.quilt` → `Some("rs")`, `foo.quilt` → `None` (no inner extension).
pub fn ground_lang(uri: &Url) -> Option<String> {
    lang_chain(uri).into_iter().next()
}

/// Resolve the [`LanguageAdapter`] for a language key, if one is compiled in.
pub fn language_adapter(key: &str) -> Option<&'static dyn LanguageAdapter> {
    match key {
        #[cfg(feature = "rust")]
        "rs" | "rust" => Some(&RUST),
        #[cfg(feature = "python")]
        "py" | "python" => Some(&PYTHON),
        #[cfg(feature = "wgsl")]
        "wgsl" => Some(&WGSL),
        #[cfg(feature = "html")]
        "html" => Some(&HTML),
        #[cfg(feature = "bash")]
        "bash" => Some(&BASH),
        #[cfg(feature = "zsh")]
        "zsh" => Some(&ZSH),
        #[cfg(feature = "lean")]
        "lean" | "lean4" => Some(&LEAN),
        #[cfg(feature = "nix")]
        "nix" => Some(&NIX),
        #[cfg(feature = "sql")]
        "sql" | "mysql" | "mariadb" => Some(&SQL),
        #[cfg(feature = "c")]
        "c" | "h" => Some(&C),
        #[cfg(feature = "cpp")]
        "cpp" | "cxx" | "cc" | "hpp" => Some(&CPP),
        _ => None,
    }
}

/// Resolve the [`MetaLanguageAdapter`] (host capability) for a language key.
pub fn meta_adapter(key: &str) -> Option<&'static dyn MetaLanguageAdapter> {
    match key {
        #[cfg(feature = "rust")]
        "rs" | "rust" => Some(&RUST),
        #[cfg(feature = "python")]
        "py" | "python" => Some(&PYTHON),
        #[cfg(feature = "lean")]
        "lean" | "lean4" => Some(&LEAN),
        #[cfg(feature = "c")]
        "c" | "h" => Some(&C),
        #[cfg(feature = "cpp")]
        "cpp" | "cxx" | "cc" | "hpp" => Some(&CPP),
        _ => None,
    }
}

/// Target-only languages dispatched **per-fragment** to their own downstream
/// server — each quoted fragment is analyzed as a standalone unit (e.g. a WGSL
/// `wgsl↖…↗` quote is a complete shader module sent to wgsl-analyzer), rather
/// than merged into the ground projection. Host languages (Rust, Python) are
/// *not* here: their same-language quotes ride the merged ground projection.
/// Languages with no downstream server (html, bash, zsh, nix, sql) are still listed:
/// their fragments are projected so the in-process tree-sitter highlighter
/// ([`crate::tshl`]) can produce semantic tokens, but nothing is `didOpen`ed.
///
/// Lean, C and C++ are listed *despite* being hosts, because `lean↖…↗` most often appears
/// inside a Rust or Python ground file, where it is a genuine embedded target.
/// When Lean is itself the ground language the caller skips it here, so its
/// quotes ride the merged ground projection like any other host's.
pub fn embedded_adapters() -> Vec<&'static dyn LanguageAdapter> {
    let adapters: &[&'static dyn LanguageAdapter] = &[
        #[cfg(feature = "wgsl")]
        &WGSL,
        #[cfg(feature = "html")]
        &HTML,
        #[cfg(feature = "bash")]
        &BASH,
        #[cfg(feature = "zsh")]
        &ZSH,
        #[cfg(feature = "lean")]
        &LEAN,
        #[cfg(feature = "nix")]
        &NIX,
        #[cfg(feature = "sql")]
        &SQL,
        #[cfg(feature = "c")]
        &C,
        #[cfg(feature = "cpp")]
        &CPP,
    ];
    adapters.to_vec()
}

/* --------------------------------- Rust --------------------------------- */

#[cfg(feature = "rust")]
static RUST: RustAdapter = RustAdapter;

/// The Rust adapter — a host language, so it implements both traits.
#[cfg(feature = "rust")]
pub struct RustAdapter;

#[cfg(feature = "rust")]
impl LanguageAdapter for RustAdapter {
    fn language_id(&self) -> &'static str {
        "rust"
    }
    fn virtual_extension(&self) -> &'static str {
        "rs"
    }
    fn server_command(&self) -> Option<(String, Vec<String>)> {
        // Overridable via `QUILT_LSP_RUST_ANALYZER` (whitespace-separated, e.g.
        // a custom path or a test mock); defaults to `rust-analyzer` on `PATH`.
        let cmd = match std::env::var("QUILT_LSP_RUST_ANALYZER") {
            Ok(s) if !s.trim().is_empty() => {
                let mut parts = s.split_whitespace().map(str::to_string);
                let program = parts.next().unwrap_or_else(|| "rust-analyzer".to_string());
                (program, parts.collect())
            }
            _ => ("rust-analyzer".to_string(), Vec::new()),
        };
        Some(cmd)
    }
    fn splice_placeholder(&self) -> &'static str {
        "__q__"
    }
    fn wrap_fragment(&self, n: usize) -> (String, String) {
        (format!("\nfn _quilt_q{n}() {{\n"), "\n}\n".to_string())
    }
    fn comment_syntax(&self) -> CommentSyntax {
        CommentSyntax {
            line: line_comment("rust"),
            block_open: "/*",
            block_close: "*/",
        }
    }
}

#[cfg(feature = "rust")]
impl MetaLanguageAdapter for RustAdapter {
    fn glyph_placeholder(&self) -> &'static str {
        "__q__"
    }
    fn ground_prologue(&self) -> &'static str {
        // The runtime import `quilt expand` now injects for this host (issue
        // #274), so that a source which no longer writes it by hand still
        // typechecks in the editor. Without it, deleting `use
        // quilt::prelude::*;` from a `.rs.quilt` file left rust-analyzer unable
        // to resolve the `qlift()`, `tb(..)` and `Result` the *source itself*
        // uses: the file would go red while expanding and compiling fine.
        //
        // Doubling it is harmless — a repeated glob import is not even a
        // warning in Rust — so this is emitted unconditionally rather than
        // conditioned on what the buffer happens to contain. Kept in agreement
        // with the expander by `ground_prologue_carries_the_quilt_prelude`.
        //
        // In a project that does not depend on quilt this is an unresolved
        // import, which is exactly the case the prologue exists to absorb:
        // diagnostics landing in it are dropped.
        "use quilt::prelude::*;\n"
    }
    fn splice_block(&self) -> SpliceBlock {
        // A block expression: valid in expression position, and `{ }` for a
        // quote with no ground splices.
        SpliceBlock {
            open: "{ ",
            terminator: "; ",
            close: "}",
        }
    }
    fn find_root(&self, file: &Path) -> Option<PathBuf> {
        let mut dir = file.parent()?.to_path_buf();
        let fallback = dir.clone();
        let mut nearest: Option<PathBuf> = None;
        loop {
            let cargo_toml = dir.join("Cargo.toml");
            if cargo_toml.exists() {
                let content = std::fs::read_to_string(&cargo_toml).unwrap_or_default();
                if content.contains("[workspace]") {
                    // A workspace root only anchors rust-analyzer when this file is
                    // actually owned by one of its crates: either we passed a member
                    // package on the way up (`nearest`), or the workspace root is
                    // itself a package (`[package]`) that could own a file beneath it.
                    if nearest.is_some() || content.contains("[package]") {
                        return Some(dir);
                    }
                    // A pure virtual workspace that does *not* own this file — e.g. a
                    // standalone `examples/*.rs.quilt` script sitting under the
                    // repo-root workspace. Rooting rust-analyzer at the workspace
                    // would make it reject the file as "not in the module tree"; root
                    // at the file's own directory instead so it is analyzed as a
                    // detached single file (standalone inference).
                    return Some(fallback);
                }
                // Package that uses workspace inheritance (e.g. `edition.workspace =
                // true`) cannot compile without its workspace Cargo.toml, so keep
                // walking up to find the workspace root.
                if !content.contains(".workspace = true") {
                    // Self-contained package — use it directly.
                    return Some(dir);
                }
                if nearest.is_none() {
                    nearest = Some(dir.clone());
                }
            }
            if !dir.pop() {
                break;
            }
        }
        // No workspace root found above a workspace-inheritance package: use the
        // nearest package dir, or the file's own directory as last resort.
        nearest.or(Some(fallback))
    }

    fn server_init_options(&self, file: &Path, detached: bool) -> Value {
        if detached {
            // Tell rust-analyzer to analyze this standalone `.rs` as a detached
            // file so hover/definition/completion work (otherwise it is "not in
            // the module tree" and only syntactic features respond).
            json!({ "detachedFiles": [file.to_string_lossy()] })
        } else {
            json!({})
        }
    }

    fn is_detached_root(&self, root: &Path) -> bool {
        // `find_root` only returns a directory with no `Cargo.toml` when the file
        // is a workspace orphan (e.g. a standalone `examples/*.rs.quilt` script).
        !root.join("Cargo.toml").exists()
    }
}

/* -------------------------------- Python -------------------------------- */

#[cfg(feature = "python")]
static PYTHON: PythonAdapter = PythonAdapter;

/// The Python adapter — both a host (drives a `.py.quilt` file) and a target
/// (its quoted fragments are Python), so it implements both traits. It dispatches
/// to a standalone Python language server (pyright), which analyzes a single file
/// regardless of project layout — matching how `.py.quilt` scripts live anywhere.
///
/// The ground projection replaces each quote with a call to `__q__`, which
/// [`MetaLanguageAdapter::ground_prologue`] binds to `Any`. That is what lets
/// diagnostics stay on: an earlier version used a bare `()` tuple, which parsed
/// but *mistyped* every ground line consuming a quoted value (pyright:
/// `Cannot access attribute "coparse" for class "tuple[()]"`), so diagnostics had
/// to be suppressed wholesale. `Any` is the honest type — a quote's value is a
/// `QTerm` the projection cannot model — and it silences exactly the lines that
/// touch a quote while leaving the rest of the file checked.
///
/// Semantic tokens come from the server's in-process tree-sitter highlighter
/// ([`crate::tshl`]), since pyright provides no semantic tokens (a Pylance-only
/// feature).
#[cfg(feature = "python")]
pub struct PythonAdapter;

#[cfg(feature = "python")]
impl LanguageAdapter for PythonAdapter {
    fn language_id(&self) -> &'static str {
        "python"
    }
    fn virtual_extension(&self) -> &'static str {
        "py"
    }
    fn server_command(&self) -> Option<(String, Vec<String>)> {
        // Overridable via `QUILT_LSP_PYTHON_SERVER` (whitespace-separated, e.g. a
        // custom path or a different server); defaults to `pyright-langserver
        // --stdio` on `PATH`.
        let cmd = match std::env::var("QUILT_LSP_PYTHON_SERVER") {
            Ok(s) if !s.trim().is_empty() => {
                let mut parts = s.split_whitespace().map(str::to_string);
                let program = parts
                    .next()
                    .unwrap_or_else(|| "pyright-langserver".to_string());
                (program, parts.collect())
            }
            _ => (
                "pyright-langserver".to_string(),
                vec!["--stdio".to_string()],
            ),
        };
        Some(cmd)
    }
    fn splice_placeholder(&self) -> &'static str {
        "__q__"
    }
    fn wrap_fragment(&self, n: usize) -> (String, String) {
        // A parenthesized assignment: inside `( … )` Python ignores newlines and
        // indentation, so a multi-line quoted *expression* tokenizes without the
        // fragment carrying its own indentation. (Quoted statements are rare in
        // metaprogramming; at worst one fails to tokenize, and fragment
        // diagnostics are suppressed anyway.)
        (format!("\n_quilt_q{n} = (\n"), "\n)\n".to_string())
    }
    fn comment_syntax(&self) -> CommentSyntax {
        // Python has no block comments; the closest syntactically-inert delimiter
        // is a triple-quoted string. Block-comment glyphs are rare in `.py.quilt`.
        CommentSyntax {
            line: line_comment("python"),
            block_open: "\"\"\"",
            block_close: "\"\"\"",
        }
    }
}

#[cfg(feature = "python")]
impl MetaLanguageAdapter for PythonAdapter {
    fn glyph_placeholder(&self) -> &'static str {
        // The same `__q__` the prologue binds to `Any`. Python spells `↑` and
        // `⟨N⟩` prefix (`↙↑(x)↘` → `__q__(x)`) and `↓` postfix (`t.↓` →
        // `t.__q__`), so one `Any` name covers every glyph position.
        "__q__"
    }
    fn splice_block(&self) -> SpliceBlock {
        // A call to the prologue's `__q__`, valid in expression position:
        // `__q__()` for a quote with no ground splices, `__q__(a, b, )` when
        // stage-0 `↙…↘` splices are reabsorbed (so pyright resolves the ground
        // names they reference). `__q__` is `Any`, so calling it accepts any
        // spliced body and mistypes no line that consumes the result.
        SpliceBlock {
            open: "__q__(",
            terminator: ", ",
            close: ")",
        }
    }
    fn ground_prologue(&self) -> &'static str {
        // Declares the one name every Python placeholder resolves to, bound to
        // `Any`. The binding must be *assigned* (`= ...`), not merely annotated:
        // a bare `__q__: Any` leaves pyright treating every use as `Unbound`,
        // which is worse than the tuple it replaced. `Any` also has to carry all
        // four positions the placeholder appears in — called (`↑(x)`, `⟨N⟩(…)`,
        // and the `__q__(…)` splice block), attribute base (`t.↓`), operand
        // (a masked construct inside a fragment), and bare name — which `Any`
        // does and a `def` does not (a function object rejects `x * __q__`).
        //
        // The `# pyright:` line turns off one check the *projection* provokes
        // rather than the user: `.py.quilt` files import the runtime with
        // `from quilt import *`, which is the documented idiom, but
        // `quilt._quilt` is a stub-less native module so pyright flags the
        // wildcard. Left on, it warned on line 1 of every `.py.quilt` file.
        //
        // The `from quilt import *` is the second half: it is the import
        // `quilt expand` injects for this host (issue #274), carried here so a
        // source that no longer writes it by hand still resolves the `tb(..)`
        // and `qlift(..)` the *source itself* uses. A repeated glob import is
        // harmless in Python, so it is emitted unconditionally.
        "# pyright: reportWildcardImportFromLibrary=false\n\
         from quilt import *\n\
         import typing as _quilt_typing\n\
         __q__: _quilt_typing.Any = ...\n"
    }
    fn find_root(&self, file: &Path) -> Option<PathBuf> {
        // pyright analyzes a file standalone; root at its own directory so several
        // `.py.quilt` scripts in one folder share a single server.
        file.parent().map(Path::to_path_buf)
    }
}

/* --------------------------------- WGSL --------------------------------- */

#[cfg(feature = "wgsl")]
static WGSL: WgslAdapter = WgslAdapter;

/// The WGSL adapter — a *target-only* language: it can appear as a quoted
/// fragment (`wgsl↖…↗`) inside a host like Rust, but it never drives a `.quilt`
/// file, so it implements only [`LanguageAdapter`] (no [`MetaLanguageAdapter`]).
/// Each WGSL quote is a complete shader module, dispatched per-fragment to
/// wgsl-analyzer (see [`embedded_adapters`]).
#[cfg(feature = "wgsl")]
pub struct WgslAdapter;

#[cfg(feature = "wgsl")]
impl LanguageAdapter for WgslAdapter {
    fn language_id(&self) -> &'static str {
        "wgsl"
    }
    fn virtual_extension(&self) -> &'static str {
        "wgsl"
    }
    fn server_command(&self) -> Option<(String, Vec<String>)> {
        // Overridable via `QUILT_LSP_WGSL_SERVER` (whitespace-separated); defaults
        // to `wgsl-analyzer` on `PATH`.
        let cmd = match std::env::var("QUILT_LSP_WGSL_SERVER") {
            Ok(s) if !s.trim().is_empty() => {
                let mut parts = s.split_whitespace().map(str::to_string);
                let program = parts.next().unwrap_or_else(|| "wgsl-analyzer".to_string());
                (program, parts.collect())
            }
            _ => ("wgsl-analyzer".to_string(), Vec::new()),
        };
        Some(cmd)
    }
    fn splice_placeholder(&self) -> &'static str {
        // A bare `↙…↘` Rust splice (e.g. `= ↙width.↑↘;`) sits in value position in
        // these shaders; `0` is a valid WGSL expression there.
        "0"
    }
    fn wrap_fragment(&self, _n: usize) -> (String, String) {
        // A WGSL quote is already a complete module; no wrapper is needed (and one
        // would be wrong — there is no enclosing function to put it in).
        (String::new(), String::new())
    }
    fn comment_syntax(&self) -> CommentSyntax {
        CommentSyntax {
            line: line_comment("wgsl"),
            block_open: "/*",
            block_close: "*/",
        }
    }
}

/* --------------------------------- HTML --------------------------------- */

#[cfg(feature = "html")]
static HTML: HtmlAdapter = HtmlAdapter;

/// The HTML adapter — target-only like WGSL, but with no downstream server at
/// all: [`LanguageAdapter::server_command`] is `None`, so `html↖…↗` quotes are
/// never `didOpen`ed anywhere. Their fragments exist purely for the in-process
/// tree-sitter highlighter ([`crate::tshl`]).
#[cfg(feature = "html")]
pub struct HtmlAdapter;

#[cfg(feature = "html")]
impl LanguageAdapter for HtmlAdapter {
    fn language_id(&self) -> &'static str {
        "html"
    }
    fn virtual_extension(&self) -> &'static str {
        "html"
    }
    fn server_command(&self) -> Option<(String, Vec<String>)> {
        None // highlight-only: no downstream HTML server
    }
    fn splice_placeholder(&self) -> &'static str {
        // A nested `↙…↘` splice sits in text or attribute-value position when
        // templating a page; a bare word is valid in both.
        "__q__"
    }
    fn wrap_fragment(&self, _n: usize) -> (String, String) {
        // An HTML quote is already a complete document or fragment.
        (String::new(), String::new())
    }
    fn comment_syntax(&self) -> CommentSyntax {
        // HTML has only `<!-- … -->`, so a `⟨//⟩` line-comment glyph opens a
        // comment that never closes. Tolerable: these fragments are
        // highlight-only, so the worst case is over-colored trailing text.
        CommentSyntax {
            line: "<!--",
            block_open: "<!--",
            block_close: "-->",
        }
    }
}

/* ------------------------------ Bash / Zsh ------------------------------- */

#[cfg(feature = "bash")]
static BASH: ShellAdapter = ShellAdapter { id: "bash" };

#[cfg(feature = "zsh")]
static ZSH: ShellAdapter = ShellAdapter { id: "zsh" };

/// The Bash and Zsh adapters — target-only and highlight-only, like
/// [`HtmlAdapter`]: `bash↖…↗` / `zsh↖…↗` quotes are projected for the
/// in-process tree-sitter highlighter and dispatched to no downstream server.
/// The two shells differ only in name (separate grammars, same adapter shape),
/// so they share one struct.
#[cfg(any(feature = "bash", feature = "zsh"))]
pub struct ShellAdapter {
    id: &'static str,
}

#[cfg(any(feature = "bash", feature = "zsh"))]
impl LanguageAdapter for ShellAdapter {
    fn language_id(&self) -> &'static str {
        self.id
    }
    fn virtual_extension(&self) -> &'static str {
        self.id
    }
    fn server_command(&self) -> Option<(String, Vec<String>)> {
        None // highlight-only: no downstream shell server
    }
    fn splice_placeholder(&self) -> &'static str {
        // A nested `↙…↘` splice sits in word/argument position; `__q__` is a
        // plain word there.
        "__q__"
    }
    fn wrap_fragment(&self, _n: usize) -> (String, String) {
        // A shell quote is already a complete script or command sequence.
        (String::new(), String::new())
    }
    fn comment_syntax(&self) -> CommentSyntax {
        // Shells have no block comments; the closest syntactically-inert
        // delimiter is a single-quoted string (it spans newlines). Same
        // pragmatic trade as Python's triple-quoted string: block-comment
        // glyphs are rare in shell quotes, and fragments are highlight-only.
        CommentSyntax {
            line: line_comment(self.id),
            block_open: "'",
            block_close: "'",
        }
    }
}

/* ------------------------------- Nix / SQL ------------------------------- */

#[cfg(feature = "nix")]
static NIX: HighlightOnlyAdapter = HighlightOnlyAdapter { id: "nix" };

#[cfg(feature = "sql")]
static SQL: HighlightOnlyAdapter = HighlightOnlyAdapter { id: "sql" };

/// The Nix and SQL adapters — target-only and highlight-only, like
/// [`ShellAdapter`]: `nix↖…↗` / `sql↖…↗` quotes are projected for the
/// in-process tree-sitter highlighter ([`crate::tshl`]) and dispatched to no
/// downstream server. Both quote whole expressions/statements, mask holes with
/// quilt's own `__QUILT_HOLE__` (an identifier in both grammars), and have
/// `/* … */` block comments, so they share one struct.
#[cfg(any(feature = "nix", feature = "sql"))]
pub struct HighlightOnlyAdapter {
    id: &'static str,
}

#[cfg(any(feature = "nix", feature = "sql"))]
impl LanguageAdapter for HighlightOnlyAdapter {
    fn language_id(&self) -> &'static str {
        self.id
    }
    fn virtual_extension(&self) -> &'static str {
        self.id
    }
    fn server_command(&self) -> Option<(String, Vec<String>)> {
        None // highlight-only: no downstream server
    }
    fn splice_placeholder(&self) -> &'static str {
        // The same identifier quilt's own Nix/SQL providers fill holes with.
        "__QUILT_HOLE__"
    }
    fn wrap_fragment(&self, _n: usize) -> (String, String) {
        // A Nix or SQL quote is already a complete expression / statement list.
        (String::new(), String::new())
    }
    fn comment_syntax(&self) -> CommentSyntax {
        CommentSyntax {
            line: line_comment(self.id),
            block_open: "/*",
            block_close: "*/",
        }
    }
}

/* --------------------------------- Lean --------------------------------- */

#[cfg(feature = "lean")]
static LEAN: LeanAdapter = LeanAdapter;

/// The Lean 4 adapter — a *host* language like Rust and Python, so it
/// implements both traits: `lean↖…↗` quotes are analyzed as embedded
/// fragments, and a `.lean.quilt` file gets a ground projection driven by
/// `langs::lean::meta`.
#[cfg(feature = "lean")]
pub struct LeanAdapter;

#[cfg(feature = "lean")]
impl LanguageAdapter for LeanAdapter {
    fn language_id(&self) -> &'static str {
        "lean4"
    }
    fn virtual_extension(&self) -> &'static str {
        "lean"
    }
    fn server_command(&self) -> Option<(String, Vec<String>)> {
        // Overridable via `QUILT_LSP_LEAN_SERVER` (whitespace-separated).
        // Defaults to `lean --server`; inside a Lake package `lake serve` is
        // usually the better choice, which is what the override is for.
        let cmd = match std::env::var("QUILT_LSP_LEAN_SERVER") {
            Ok(s) if !s.trim().is_empty() => {
                let mut parts = s.split_whitespace().map(str::to_string);
                let program = parts.next().unwrap_or_else(|| "lean".to_string());
                (program, parts.collect())
            }
            _ => ("lean".to_string(), vec!["--server".to_string()]),
        };
        Some(cmd)
    }
    fn splice_placeholder(&self) -> &'static str {
        // A nested `↙…↘` splice sits in term position. Lean's own `_`
        // placeholder is the natural fit: it elaborates anywhere a term is
        // expected, so the fragment stays parseable (and usually typeable).
        "_"
    }
    fn wrap_fragment(&self, _n: usize) -> (String, String) {
        // A Lean quote is already a sequence of commands or a term, and there is
        // no enclosing declaration to place it in — but a *separator* is still
        // required. In a `.lean.quilt` ground projection Lean is the host, so its
        // quotes are appended into the one virtual document; with an empty
        // wrapper two adjacent fragments ran together (`by\n  simp` followed by
        // `instance : …` tokenized as the single identifier `simpinstance`),
        // corrupting the highlighting of both. Newlines keep them distinct
        // without claiming to know their syntactic category.
        ("\n".to_string(), "\n".to_string())
    }
    fn comment_syntax(&self) -> CommentSyntax {
        CommentSyntax {
            line: line_comment("lean"),
            block_open: "/-",
            block_close: "-/",
        }
    }
    fn publishes_diagnostics(&self) -> bool {
        // Lean stays opted out, but *not* for the reason first assumed (missing
        // `import`s / `variable`s, which a synthetic prologue could supply).
        // Measured against `examples/lean_specialize.rs.quilt` — 6 Lean quotes,
        // Lean 4.32.1 — all 6 fragments error and **none** of the errors is an
        // unresolved import. They split into three causes:
        //
        //  1. A quoted *term* is not a valid Lean file (`x` → "unexpected
        //     identifier; expected command"). Fixable: wrap by syntactic
        //     category, as `langs::lean::LeanLanguage::parse_pre` already does
        //     with its `#check …` retry.
        //  2. `_` as the splice placeholder is illegal in name position
        //     ("expected identifier") and unsolvable in term position ("don't
        //     know how to synthesize placeholder"). Fixable: a fresh identifier
        //     for names, `sorry` for terms (it elaborates to anything, costing
        //     only a "declaration uses `sorry`" warning).
        //  3. The two that are *not* fixable, and which decide this:
        //     - **Free variables bound by the generated context.** `body()`
        //       returns `lean↖x↗`; `x` is bound by the `def ↙name↘ (x : Nat)`
        //       built in a *different* function. Nothing in the file says the
        //       fragment lands inside that binder — Rust control flow decides it
        //       at generation time. A `variable (x : Nat)` prologue does fix it
        //       (verified), but deriving one requires running the metaprogram.
        //     - **Spliced names in applied-head position.** `↙name↘ x` needs a
        //       placeholder Lean will apply. No type-agnostic term works:
        //       `sorry`, `axiom q : ∀ {α : Sort u}, α` and an `opaque` all give
        //       "Function expected at q but this term has type ?m". Only
        //       declaring the *exact* arrow type (`variable {q : Nat → Nat}`)
        //       works — and that type is produced by the host program, not the
        //       source.
        //
        // Fixing 1 and 2 alone leaves 4 of the 6 fragments spuriously red, so
        // the placeholder-typing route that re-enabled Python's diagnostics
        // (`PythonAdapter::ground_prologue`) does not carry over here.
        // Highlighting, hover and go-to-definition are unaffected.
        false
    }
}

#[cfg(feature = "lean")]
impl MetaLanguageAdapter for LeanAdapter {
    fn glyph_placeholder(&self) -> &'static str {
        // A ground-level `↑ ↓ ← ⟨T⟩ ⟨N⟩` is masked by this identifier, which is
        // a plain Lean identifier and so parses in any term position.
        "__q__"
    }

    fn splice_block(&self) -> SpliceBlock {
        // A list literal, valid in term position: `[]` for a quote with no
        // ground splices, `[a, b, ]` when stage-0 `↙…↘` splices are reabsorbed
        // (so the Lean server resolves the ground names they reference). Lean
        // accepts the trailing comma.
        //
        // A list is also the honest shape for this meta-language: the string
        // model makes every spliced body a `String`, so what the expander
        // really builds is a `List String` joined by `String.intercalate` —
        // unlike Rust, whose splices are statements in a block.
        SpliceBlock {
            open: "[",
            terminator: ", ",
            close: "]",
        }
    }

    fn find_root(&self, file: &Path) -> Option<PathBuf> {
        // Root at the enclosing Lake package so the server picks up the
        // package's `lakefile` and build environment; otherwise at the file's
        // own directory, which `is_detached_root` then reports as detached.
        let mut dir = file.parent()?.to_path_buf();
        let fallback = dir.clone();
        loop {
            if is_lake_package(&dir) {
                return Some(dir);
            }
            if !dir.pop() {
                return Some(fallback);
            }
        }
    }

    fn is_detached_root(&self, root: &Path) -> bool {
        // No lakefile: the file is analyzed standalone. `lean --server` copes,
        // but only Lean's own core library will resolve — no Mathlib, no
        // package deps.
        !is_lake_package(root)
    }
}

/* -------------------------------- C and C++ ------------------------------- */

#[cfg(feature = "c")]
static C: ClangdAdapter = ClangdAdapter {
    lang: "c",
    // What `quilt expand` puts in front of a C metaprogram is a page of
    // helpers the projection never calls (every glyph is projected to the
    // placeholder), so only what the placeholder needs: one name that is a
    // `const char *` when written bare — closing a splice block — and the same
    // `const char *` when called, as every C glyph is (`↑(n)`, `←(items, n)`,
    // `⟨N⟩(s)`). A function-like macro does the second without hiding the
    // object: a macro name not followed by `(` is not expanded, and its
    // expansion is not re-expanded.
    prologue: "#include <stdbool.h>\n\
               #include <stddef.h>\n\
               static const char *const __q__ = \"\";\n\
               #define __q__(...) __q__\n",
};

#[cfg(feature = "cpp")]
static CPP: ClangdAdapter = ClangdAdapter {
    lang: "cpp",
    // The `<string>` include `quilt expand` injects for this host (every
    // fragment is a `std::string`), and the one name every placeholder
    // resolves to: an object that can be called with anything and converts to
    // a `std::string`, so `↑(n)`, `←(items)` and a reabsorbed quote all have
    // the type the ground line consuming them expects.
    prologue: "#include <string>\n\
               inline struct { template <class... A> std::string operator()(A&&...) const { return {}; } \
               operator std::string() const { return {}; } } __q__;\n",
};

/// The C and C++ adapter — each language is a host (`langs::c::meta`,
/// `langs::cpp::meta`, string-based like Lean's) and a target, so it
/// implements both traits. Both proxy to clangd, which analyzes a file
/// standalone with fallback flags when there is no `compile_commands.json`,
/// and differ only in the language and in what the ground projection declares.
#[cfg(any(feature = "c", feature = "cpp"))]
pub struct ClangdAdapter {
    /// `"c"` or `"cpp"`: quilt's name, the LSP language id and the extension
    /// of the virtual document (from which clangd infers the language).
    lang: &'static str,
    /// [`MetaLanguageAdapter::ground_prologue`].
    prologue: &'static str,
}

#[cfg(any(feature = "c", feature = "cpp"))]
impl LanguageAdapter for ClangdAdapter {
    fn language_id(&self) -> &'static str {
        self.lang
    }
    fn virtual_extension(&self) -> &'static str {
        self.lang
    }
    fn server_command(&self) -> Option<(String, Vec<String>)> {
        // Overridable via `QUILT_LSP_CLANGD` (whitespace-separated, e.g. a
        // versioned binary or extra flags); defaults to `clangd` on `PATH`.
        let cmd = match std::env::var("QUILT_LSP_CLANGD") {
            Ok(s) if !s.trim().is_empty() => {
                let mut parts = s.split_whitespace().map(str::to_string);
                let program = parts.next().unwrap_or_else(|| "clangd".to_string());
                (program, parts.collect())
            }
            _ => ("clangd".to_string(), Vec::new()),
        };
        Some(cmd)
    }
    fn splice_placeholder(&self) -> &'static str {
        // An identifier, so it parses wherever the hole does — which is the
        // same reason quilt's own C and C++ hole is an identifier.
        "__q__"
    }
    fn wrap_fragment(&self, _n: usize) -> (String, String) {
        // A C/C++ quote is an expression, a statement or a definition, and no
        // one wrapper holds all three (a function body rejects a definition, a
        // file rejects a bare expression), so — as for Lean — fragments are
        // only kept apart, not placed in a context they might not fit.
        ("\n".to_string(), "\n".to_string())
    }
    fn comment_syntax(&self) -> CommentSyntax {
        CommentSyntax {
            line: line_comment(self.lang),
            block_open: "/*",
            block_close: "*/",
        }
    }
    fn publishes_diagnostics(&self) -> bool {
        // Off, for the reason [`Self::wrap_fragment`] gives: a fragment is
        // rarely a valid translation unit on its own (`a + ↙b↘` is an
        // expression with no statement around it, `return x;` is a statement
        // with no function), so clangd would mark most quotes red for being
        // quotes. Highlighting, hover and go-to-definition are unaffected.
        false
    }
}

#[cfg(any(feature = "c", feature = "cpp"))]
impl MetaLanguageAdapter for ClangdAdapter {
    fn glyph_placeholder(&self) -> &'static str {
        // The same `__q__` the prologue declares. Both hosts spell every glyph
        // as a call — `↑(n)`, `←(items)`, `⟨N⟩(s)` — so the placeholder is
        // called.
        "__q__"
    }
    fn ground_prologue(&self) -> &'static str {
        self.prologue
    }
    fn splice_block(&self) -> SpliceBlock {
        // A parenthesized comma expression ending in the placeholder: `(__q__)`
        // for a quote with no ground splices, `(a, b, __q__)` when stage-0
        // `↙…↘` splices are reabsorbed (so clangd resolves the names they
        // reference). Neither language allows a trailing comma there, which is
        // why the list ends in `__q__` rather than in the last terminator — and
        // the value of the whole is `__q__`, the host's string.
        SpliceBlock {
            open: "(",
            terminator: ", ",
            close: "__q__)",
        }
    }
    fn find_root(&self, file: &Path) -> Option<PathBuf> {
        // Root at the nearest directory clangd would take its flags from —
        // `compile_commands.json` or `compile_flags.txt` — else at the file's
        // own directory (standalone, with clangd's fallback flags).
        let mut dir = file.parent()?.to_path_buf();
        let fallback = dir.clone();
        loop {
            if has_compile_db(&dir) {
                return Some(dir);
            }
            if !dir.pop() {
                return Some(fallback);
            }
        }
    }
    fn is_detached_root(&self, root: &Path) -> bool {
        !has_compile_db(root)
    }
}

/// Whether `dir` holds a clangd compilation database.
#[cfg(any(feature = "c", feature = "cpp"))]
fn has_compile_db(dir: &Path) -> bool {
    dir.join("compile_commands.json").exists() || dir.join("compile_flags.txt").exists()
}

/// Whether `dir` is the root of a Lake package (Lean's build tool). Lake
/// accepts either the TOML or the Lean-DSL spelling of its manifest.
#[cfg(feature = "lean")]
fn is_lake_package(dir: &Path) -> bool {
    dir.join("lakefile.toml").exists() || dir.join("lakefile.lean").exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    /// Every adapter's line comment is quilt's, not a second declaration of it
    /// (issue #194) — and the one exception is the one quilt has no answer for.
    ///
    /// This is also what makes the `panic!` in [`line_comment`] unreachable:
    /// each adapter is called here, so a name quilt does not register fails the
    /// suite instead of the server.
    #[test]
    fn comment_syntax_comes_from_quilt() {
        // (adapter key, quilt's name for it). They differ only where an adapter
        // is keyed by an alias.
        for (key, lang) in [
            ("rust", "rust"),
            ("python", "python"),
            ("wgsl", "wgsl"),
            ("bash", "bash"),
            ("zsh", "zsh"),
            ("lean", "lean"),
            ("nix", "nix"),
            ("sql", "sql"),
            ("mysql", "sql"),
            ("c", "c"),
            ("h", "c"),
            ("cpp", "cpp"),
            ("cxx", "cpp"),
        ] {
            let Some(adapter) = language_adapter(key) else {
                continue; // this language is not compiled in
            };
            assert_eq!(
                Some(adapter.comment_syntax().line),
                quilt::langs::line_comment(lang),
                "{key}: the adapter's line comment is not the one quilt declares"
            );
        }

        // HTML is the deliberate exception: its comments are delimited, quilt
        // declines to answer, and the adapter projects `<!--` anyway. If quilt
        // ever gains an answer, this fails and the adapter should take it.
        #[cfg(feature = "html")]
        {
            assert_eq!(quilt::langs::line_comment("html"), None);
            assert_eq!(
                language_adapter("html").unwrap().comment_syntax().line,
                "<!--"
            );
        }
    }

    #[test]
    #[cfg(feature = "lean")]
    fn lean_is_an_embedded_target() {
        // Both spellings resolve, and the chain parser accepts them so
        // `thm.lean.rs.quilt` projects its Lean quotes.
        assert!(language_adapter("lean").is_some());
        assert!(language_adapter("lean4").is_some());
        assert_eq!(language_adapter("lean").unwrap().language_id(), "lean4");
        assert_eq!(
            language_adapter("lean").unwrap().virtual_extension(),
            "lean"
        );
        assert!(embedded_adapters()
            .iter()
            .any(|a| a.language_id() == "lean4"));
        assert_eq!(
            lang_chain(&url("file:///x/thm.lean.rs.quilt")),
            ["rs", "lean"]
        );
    }

    #[test]
    #[cfg(feature = "cpp")]
    fn cpp_is_a_target_and_a_host() {
        for key in ["cpp", "cxx", "cc", "hpp"] {
            assert_eq!(language_adapter(key).unwrap().language_id(), "cpp");
            assert!(meta_adapter(key).is_some());
        }
        assert!(embedded_adapters().iter().any(|a| a.language_id() == "cpp"));
        assert_eq!(lang_chain(&url("file:///x/gen.cpp.quilt")), ["cpp"]);
        assert_eq!(
            lang_chain(&url("file:///x/gen.cpp.rs.quilt")),
            ["rs", "cpp"]
        );
        // The splice block is a valid comma expression with no ground splices
        // and with some, and the prologue declares what it ends in.
        let b = meta_adapter("cpp").unwrap().splice_block();
        assert_eq!(format!("{}{}", b.open, b.close), "(__q__)");
        assert_eq!(
            format!("{}a{}b{}{}", b.open, b.terminator, b.terminator, b.close),
            "(a, b, __q__)"
        );
        assert!(meta_adapter("cpp")
            .unwrap()
            .ground_prologue()
            .contains("__q__;"));
    }

    #[test]
    #[cfg(feature = "c")]
    fn c_is_a_target_and_a_host() {
        for key in ["c", "h"] {
            assert_eq!(language_adapter(key).unwrap().language_id(), "c");
            assert!(meta_adapter(key).is_some());
        }
        assert!(embedded_adapters().iter().any(|a| a.language_id() == "c"));
        assert_eq!(lang_chain(&url("file:///x/gen.c.quilt")), ["c"]);
        assert_eq!(lang_chain(&url("file:///x/gen.c.rs.quilt")), ["rs", "c"]);
        // The placeholder is both an object (closing a splice block) and a
        // call (a glyph), so the prologue declares both.
        let prologue = meta_adapter("c").unwrap().ground_prologue();
        assert!(prologue.contains("static const char *const __q__"));
        assert!(prologue.contains("#define __q__(...) __q__"));
    }

    /// Lean is also a *host*: a `.lean.quilt` file resolves a
    /// `MetaLanguageAdapter`, so it gets a ground projection rather than
    /// degrading to quilt-only syntactic features.
    #[test]
    #[cfg(feature = "lean")]
    fn lean_is_a_host() {
        assert!(meta_adapter("lean").is_some());
        assert!(meta_adapter("lean4").is_some());
        assert_eq!(
            ground_lang(&url("file:///x/gen.lean.quilt")).as_deref(),
            Some("lean")
        );

        // The splice block is a Lean list literal — the honest shape for a
        // string-based meta, and valid in term position both empty and filled.
        let b = meta_adapter("lean").unwrap().splice_block();
        assert_eq!((b.open, b.terminator, b.close), ("[", ", ", "]"));
    }

    /// `find_root` walks up to the enclosing Lake package, and reports a
    /// directory without a lakefile as detached.
    #[test]
    #[cfg(feature = "lean")]
    fn lean_roots_at_the_lake_package() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("pkg");
        let nested = pkg.join("Pkg").join("Sub");
        std::fs::create_dir_all(&nested).unwrap();

        let adapter = meta_adapter("lean").unwrap();
        let file = nested.join("Thing.lean.quilt");

        // No lakefile anywhere: root at the file's own directory, detached.
        let root = adapter.find_root(&file).unwrap();
        assert_eq!(root, nested);
        assert!(adapter.is_detached_root(&root));

        // With a lakefile at the package root, root there and not detached.
        std::fs::write(pkg.join("lakefile.toml"), "name = \"pkg\"\n").unwrap();
        let root = adapter.find_root(&file).unwrap();
        assert_eq!(root, pkg);
        assert!(!adapter.is_detached_root(&root));
    }

    #[test]
    fn detects_ground_lang() {
        assert_eq!(
            ground_lang(&url("file:///x/foo.rs.quilt")).as_deref(),
            Some("rs")
        );
        assert_eq!(
            ground_lang(&url("file:///x/a.b.wgsl.quilt")).as_deref(),
            Some("wgsl")
        );
        assert_eq!(ground_lang(&url("file:///x/foo.quilt")), None);
        assert_eq!(ground_lang(&url("file:///x/foo.rs")), None);
    }

    #[test]
    fn detects_extension_chains() {
        assert_eq!(
            lang_chain(&url("file:///x/shaders.wgsl.rs.quilt")),
            ["rs", "wgsl"]
        );
        assert_eq!(lang_chain(&url("file:///x/foo.rs.quilt")), ["rs"]);
        assert!(lang_chain(&url("file:///x/foo.quilt")).is_empty());
        // The basename never counts as a language, even when it looks like one.
        assert_eq!(lang_chain(&url("file:///x/text.rs.quilt")), ["rs"]);
        // An unknown extension stops the chain but is kept as the ground key.
        assert_eq!(lang_chain(&url("file:///x/a.b.quilt")), ["b"]);
        assert_eq!(
            ground_lang(&url("file:///x/shaders.wgsl.rs.quilt")).as_deref(),
            Some("rs")
        );
    }

    /// The ground prologue carries the runtime import the *expander* injects
    /// (issue #274), and stays in agreement with it. Two copies of a string,
    /// pinned by a test rather than by a shared constant: `ground_prologue`
    /// returns `&'static str`, while `MetaLanguage::prelude` is computed (it
    /// takes the file's lift targets), so there is nothing to share directly.
    ///
    /// If this fails, the expander changed how a host imports its runtime and
    /// the editor projection has not been told.
    #[test]
    fn ground_prologue_carries_the_quilt_prelude() {
        use quilt::meta::MetaLanguage as _;
        let cases: Vec<(&str, Option<quilt::meta::Prelude>)> = vec![
            #[cfg(feature = "rust")]
            (
                "rs",
                quilt::langs::rust::meta::RustMetaLanguage.prelude(&["rust"]),
            ),
            #[cfg(feature = "python")]
            (
                "py",
                quilt::langs::python::meta::PythonMetaLanguage.prelude(&["python"]),
            ),
        ];
        for (lang, prelude) in cases {
            let prelude = prelude.expect("this host injects a prelude");
            let prologue = meta_adapter(lang).unwrap().ground_prologue();
            assert!(
                prologue.contains(&*prelude.text),
                "{lang}: prologue {prologue:?} does not carry the injected prelude {:?}",
                prelude.text
            );
        }
    }

    #[test]
    #[cfg(feature = "rust")]
    fn rust_is_host_and_target() {
        assert!(language_adapter("rs").is_some());
        assert!(meta_adapter("rust").is_some());
        assert_eq!(language_adapter("rs").unwrap().language_id(), "rust");
    }

    /// Python publishes diagnostics: its placeholder is `Any`-typed via the
    /// prologue, so ground lines that consume a quote no longer mistype.
    #[test]
    #[cfg(feature = "python")]
    fn python_publishes_diagnostics_via_a_typed_placeholder() {
        let lang = language_adapter("py").unwrap();
        assert!(lang.publishes_diagnostics());

        let meta = meta_adapter("py").unwrap();
        // The splice block is a call to the declared name, not a bare tuple.
        let b = meta.splice_block();
        assert_eq!((b.open, b.terminator, b.close), ("__q__(", ", ", ")"));
        // …and the prologue declares exactly that name.
        assert!(meta.ground_prologue().contains("__q__"));
        assert!(meta.ground_prologue().ends_with('\n'));
    }

    /// Lean stays opted out — see `LeanAdapter::publishes_diagnostics` for the
    /// measurements. The opt-out has to hold for the *fragment* language too,
    /// which is how `lean↖…↗` inside a `.rs.quilt` file is analyzed.
    #[test]
    #[cfg(feature = "lean")]
    fn lean_opts_out_of_diagnostics() {
        assert!(!language_adapter("lean").unwrap().publishes_diagnostics());
        assert!(!language_adapter("lean4").unwrap().publishes_diagnostics());
        // It is reachable as an embedded target, which is the path that needs to
        // honour the opt-out.
        assert!(embedded_adapters()
            .iter()
            .any(|a| a.language_id() == "lean4" && !a.publishes_diagnostics()));
    }

    /// Lean quotes ride the merged ground projection in a `.lean.quilt` file, so
    /// adjacent fragments must not run together (`by simp` + `instance : …` once
    /// tokenized as `simpinstance`).
    #[test]
    #[cfg(feature = "lean")]
    fn lean_fragments_are_separated() {
        let (pre, post) = language_adapter("lean").unwrap().wrap_fragment(0);
        assert!(pre.starts_with('\n'), "pre: {pre:?}");
        assert!(post.ends_with('\n'), "post: {post:?}");
    }

    #[test]
    #[cfg(feature = "python")]
    fn python_is_host_and_target() {
        assert!(language_adapter("py").is_some());
        assert!(meta_adapter("python").is_some());
        assert_eq!(language_adapter("py").unwrap().language_id(), "python");
        // Python is a host: its same-language quotes ride the merged ground
        // projection, so it is *not* a per-fragment embedded target.
        assert!(!embedded_adapters()
            .iter()
            .any(|a| a.language_id() == "python"));
    }

    #[test]
    fn unknown_language_has_no_adapter() {
        assert!(language_adapter("cobol").is_none());
        assert!(meta_adapter("cobol").is_none());
    }

    #[test]
    #[cfg(feature = "rust")]
    fn rust_find_root_detaches_workspace_orphans() {
        use std::fs;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        // A pure virtual workspace at the root.
        fs::write(root.join("Cargo.toml"), "[workspace]\nmembers = [\"a\"]\n").unwrap();
        // A real member package (uses workspace inheritance).
        fs::create_dir_all(root.join("a/src")).unwrap();
        fs::write(
            root.join("a/Cargo.toml"),
            "[package]\nname = \"a\"\nedition.workspace = true\n",
        )
        .unwrap();
        // A standalone script dir owned by no crate.
        fs::create_dir_all(root.join("examples")).unwrap();

        let adapter = RustAdapter;
        // A member file anchors at the workspace root.
        assert_eq!(
            adapter.find_root(&root.join("a/src/lib.rs")).as_deref(),
            Some(root)
        );
        // An orphan under the virtual workspace detaches to its own directory,
        // instead of returning the workspace (which RA would reject).
        assert_eq!(
            adapter.find_root(&root.join("examples/foo.rs")).as_deref(),
            Some(root.join("examples").as_path())
        );
    }

    #[test]
    fn wgsl_is_not_a_host() {
        // WGSL is a target-only language: it never resolves a MetaLanguageAdapter
        // (it cannot be the ground/host of a `.quilt` file), even though it now
        // has a LanguageAdapter so its quoted fragments can reach wgsl-analyzer.
        assert!(meta_adapter("wgsl").is_none());
    }

    #[test]
    fn shell_and_html_keys_are_known() {
        // `lang_chain` / quote annotations must recognize the highlight-only
        // languages, mirroring quilt's `Omni` registry keys.
        for key in ["html", "bash", "zsh", "nix", "sql"] {
            assert!(is_known_lang(key), "{key}");
        }
    }

    #[test]
    #[cfg(all(
        feature = "html",
        feature = "bash",
        feature = "zsh",
        feature = "nix",
        feature = "sql"
    ))]
    fn highlight_only_targets_are_embedded_without_a_server() {
        // html/bash/zsh are per-fragment embedded targets so their quotes get
        // FragmentDoc projections to highlight, but they are never hosts and
        // have no downstream server (`embedded_sync` must skip `didOpen`).
        for key in ["html", "bash", "zsh", "nix", "sql"] {
            let adapter = language_adapter(key).unwrap_or_else(|| panic!("{key} adapter"));
            assert_eq!(adapter.language_id(), key);
            assert!(adapter.server_command().is_none(), "{key}");
            assert!(meta_adapter(key).is_none(), "{key}");
            assert!(
                embedded_adapters().iter().any(|a| a.language_id() == key),
                "{key}"
            );
        }
    }

    #[test]
    #[cfg(feature = "wgsl")]
    fn wgsl_is_an_embedded_target() {
        // WGSL has a LanguageAdapter (so its quotes reach wgsl-analyzer) and is
        // listed as a per-fragment embedded target.
        assert!(language_adapter("wgsl").is_some());
        assert_eq!(language_adapter("wgsl").unwrap().language_id(), "wgsl");
        assert!(embedded_adapters()
            .iter()
            .any(|a| a.language_id() == "wgsl"));
    }
}
