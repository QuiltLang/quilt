# Quilt LSP

**Crate:** `quilt-lsp/`

`quilt-lsp` is a multiplexing Language Server for `.quilt` files. It sits between the editor and the language-specific downstream servers (`rust-analyzer` for Rust, pyright for Python, wgsl-analyzer for WGSL, `lean --server` for Lean, clangd for C and C++), handling:

1. Quilt-level syntax diagnostics (bracket errors, structure problems).
2. Ground-language features (hover, go-to-definition, completion, document symbols, diagnostics) by projecting the `.quilt` file into a virtual plain-language document and proxying to the downstream server.
3. Semantic token highlighting inside `↖…↗` quote fragments.
4. Folding ranges for quilt regions.
5. Quilt-specific code actions (wrap in `↖…↗`, extract an unquote or a quote to a named binding).

## Architecture

```
Editor (VS Code)
    │
    │  LSP over stdio
    ▼
quilt-lsp  (server.rs)
    │
    ├─ quilt::node::scan            → syntax diagnostics + regions (regions.rs)
    │
    ├─ Projection                   → virtual document (projection.rs)
    │   ├─ ground text (verbatim, with quilt constructs replaced by placeholders)
    │   └─ appended quote fragments (wrapped in fn _quilt_qN)
    │
    ├─ SourceMap                    → bidirectional byte-position mapping (srcmap.rs)
    │
    ├─ ChildServer (ground)         → rust-analyzer / pyright / lean, one per workspace root (child.rs)
    │   │  LSP over stdio
    │   └─ proxied requests/responses, positions remapped via LineIndex + translate.rs
    │
    └─ ChildServer (embedded)       → one per fragment language (wgsl-analyzer, lean)
```

### Module responsibilities

| Module          | Responsibility                                                                |
|-----------------|-------------------------------------------------------------------------------|
| `lineindex.rs`  | Byte ↔ UTF-16/UTF-8 ↔ `Position` conversion. One place for all encoding math. |
| `document.rs`   | Per-document state: text, tokens, region tree, syntax errors (re-scanned from scratch on every edit) |
| `regions.rs`    | `quilt::node::scan` tokens → region tree + syntax errors                      |
| `srcmap.rs`     | Bidirectional byte map between quilt and a virtual document                   |
| `projection.rs` | Build the ground virtual document + its source map                            |
| `child.rs`      | Spawn, frame, and route a downstream LSP server                               |
| `translate.rs`  | Remap downstream results (ranges, URIs) back to quilt coordinates             |
| `server.rs`     | The editor-facing server, LSP method handlers, merged diagnostics             |
| `adapters.rs`   | Language adapters (`LanguageAdapter` / `MetaLanguageAdapter`): server commands, placeholders, fragment wrappers, comment syntax, ground prologues |
| `code_actions.rs` | Quilt code actions, computed from the region tree alone                     |
| `semtok.rs`     | Semantic token merging and remap                                              |
| `tshl.rs`       | Tree-sitter semantic tokens for embedded fragments (WGSL, HTML, bash, zsh, Lean, Nix, SQL, C, C++) and the Python ground fallback |

The Quilt bracket syntax is read with `quilt::node::scan`, the same hand-written scanner the compiler uses (issue #254), so the server and compiler cannot disagree about where a bracket is. There is no `tree-sitter-quilt` grammar any more (#255).

## The projection

The **ground projection** copies every ground-language byte verbatim and replaces each quilt construct (`↖…↗`, `↙…↘`, `↑↓←⟨T⟩⟨N⟩`) with a small placeholder that keeps the host language roughly parseable: glyphs become `__q__`, and a quote becomes the host's splice block (`{ }` in Rust, `__q__()` in Python, a list literal in Lean, a comma expression ending in `__q__` in C++). Stage-0 `↙…↘` splices nested inside a quote are copied verbatim into that block (`{ a; b; }`), so the ground server resolves the names they reference and hover/go-to-definition work on spliced ground code.

A host can also prepend a synthetic **ground prologue** so placeholders typecheck rather than merely parse: Rust adds `use quilt::prelude::*;` (the import `quilt expand` injects), Python binds `__q__` to `Any`. It is only added to files that contain quilt constructs; diagnostics landing in it, or on any other synthetic span, are dropped.

A file with no quilt constructs (e.g. `examples/hello.rs.quilt`) projects byte-for-byte to itself — `rust-analyzer` sees ordinary Rust.

Quote fragments in the ground language are **appended** to the virtual document, each wrapped (in Rust, in a `fn _quilt_qN() { … }`) so the ground server tokenizes them for highlighting. Quotes in other languages (e.g. `wgsl↖…↗` in a Rust host) get their own per-fragment virtual documents instead. Diagnostics from appended fragments are suppressed (their wrapping makes positions unreliable); only their semantic tokens are kept.

The `SourceMap` records the mapping between quilt byte positions and virtual document byte positions, and `LineIndex` converts between bytes and `Position` for LSP messages.

## Downstream server lifecycle

A ground server is spawned lazily when the first file of its host language (`.rs.quilt`, `.py.quilt`, `.lean.quilt`) is opened, one per workspace root (`MetaLanguageAdapter::find_root`; for Rust, the owning Cargo workspace or package, so separate projects resolve their crate graphs independently, and a file no crate owns is handed to rust-analyzer as a detached file). A per-root lock stops the burst of requests on file open from spawning duplicates. Servers are kept alive for the session; the projected virtual document is synced with `textDocument/didOpen` / `textDocument/didChange` overlay updates.

The downstream server is sent the de-quilted URI (`foo.rs`, not `foo.rs.quilt`) so it resolves the file inside the real project.

Embedded fragment languages get one standalone server per language (a single wgsl-analyzer serves every `wgsl↖…↗` quote across all files). Each fragment is opened as its own virtual document (`foo.rs.q0.wgsl`, …) and closed when its quote disappears.

## Implemented features

- **Syntax diagnostics** — bracket/structure errors on every `.quilt` file.
- **Rust ground language** via rust-analyzer:
  - Hover, go-to-definition, completion, document symbols, diagnostics.
  - Positions mapped between `.quilt` and the projected `.rs`, including
    ground code spliced into quotes via `↙…↘`.
- **Python ground language** via pyright (`pyright-langserver --stdio` by
  default; override with `QUILT_LSP_PYTHON_SERVER`):
  - Hover, go-to-definition, completion and diagnostics for `.py.quilt` files.
  - Semantic highlighting from the in-process tree-sitter highlighter
    (`tshl.rs`): pyright provides no semantic tokens (a Pylance-only
    feature), so the whole ground projection is highlighted as a fallback —
    which also works when pyright isn't installed at all.
  - Diagnostics are on (#145): each quote projects to a call to `__q__`, which
    the ground prologue binds to `Any`, so ground lines consuming a quoted
    value (`q.coparse()`, `q.↓`, `↑(x)`) typecheck instead of being mistyped,
    as they were under the old `()` placeholder.
- **Lean** via `lean --server` (override with `QUILT_LSP_LEAN_SERVER`), on both
  sides: a `.lean.quilt` file gets a ground projection, and `lean↖…↗` quotes in
  another host are analyzed as embedded fragments. Hover, go-to-definition and
  highlighting work; Lean diagnostics stay suppressed
  (`LeanAdapter::publishes_diagnostics` is `false`), because quoted fragments
  depend on binders and types that only the running metaprogram supplies.
- **C and C++** via clangd (override with `QUILT_LSP_CLANGD`, or the
  `quilt-lsp.clangdPath` setting), on both sides: a `.c.quilt` / `.cpp.quilt`
  file gets a ground projection, and `c↖…↗` / `cpp↖…↗` quotes are analyzed as
  embedded fragments. One `ClangdAdapter` serves both, differing only in the
  prologue the ground projection declares its placeholder in: for C++ a
  `__q__` object that can be called with anything and converts to
  `std::string`; for C a `static const char *const __q__` plus a
  function-like macro `__q__(...)` expanding to it, so the placeholder is the
  host's string both bare (closing a splice block) and called (every glyph).
  Diagnostics are suppressed, as for Lean: a quoted fragment is rarely a
  complete translation unit, and `⟨T⟩` projects to the placeholder, which is
  not a type.
- **WGSL** fragments (`wgsl↖…↗`) via wgsl-analyzer: hover, go-to-definition,
  diagnostics.
- **Semantic tokens** — including inside `↖…↗` quotes. Embedded-language
  quotes (`wgsl↖…↗`, `html↖…↗`, `bash↖…↗`, `zsh↖…↗`, `lean↖…↗`) are highlighted
  by the server itself with tree-sitter highlight queries (`tshl.rs`), since
  their downstream servers may provide no semantic tokens (wgsl-analyzer
  advertises none) or not exist at all (html/bash/zsh are highlight-only:
  `server_command` is `None`, so their fragments are projected but never
  opened downstream); the downstream legend is advertised with the
  tree-sitter token types appended. A *ground* server with the same gap
  (pyright) gets the same treatment: the ground projection is highlighted
  in-process whenever the downstream server can't answer
  `semanticTokens/full`.
- **Folding** — quilt regions + ground server folds.
- **Code actions** (`code_actions.rs`, quilt-only, no downstream server):
  *Wrap in `↖…↗`* for a non-empty selection; *Inline unquote* moves the
  expression in a stage-0 `↙…↘` to a local binding before the enclosing quote;
  *Extract to named fragment* moves a whole stage-1 quote into a binding and
  leaves `↙name↘` in its place.

### Design notes — semantic tokens

Constraints learned while building the token pipeline (June 2026):

- **Positional and whole-document features degrade differently.** Hover and
  go-to-definition route one cursor position to the right server (ground
  projection, or a per-fragment `FragmentDoc` for embedded languages), so they
  work for embedded quotes "for free". Semantic tokens are whole-document:
  every contributing source must merge into one stream under one legend.
- **wgsl-analyzer provides no semantic tokens at all** (`semanticTokensProvider`
  is `None` upstream — wgsl-analyzer/wgsl-analyzer#342; its own VS Code
  extension highlights via a static TextMate grammar). Embedded-fragment
  tokens therefore come from in-process tree-sitter highlighting (`tshl.rs`),
  which also works when no WGSL server is installed.
- **A fragment language needs no server at all.** html/bash/zsh adapters
  return `None` from `server_command`: `embedded_sync` skips their `didOpen`
  (`ensure_embedded_child` bails before spawning), and the fragments exist
  purely so `tshl.rs` can highlight them. Their grammars and queries come from
  `quiltlang`'s vendored `quilt::grammars::<lang>` (`LANGUAGE`,
  `HIGHLIGHTS_QUERY`), so only WGSL's query is vendored in quilt-lsp itself.
- **Legends merge by appending.** The editor accepts one legend per
  registration. Advertising the downstream server's legend with our
  tree-sitter token-type names appended — never reordered — lets downstream
  `data` arrays pass through untouched while fragment tokens resolve by name
  (`SemtokRegistration::type_index`, set together with the registered legend).
- **A legend-less ground server still needs a registration.** pyright never
  supplies a legend, so waiting for one would leave `.py.quilt` files with no
  semantic tokens at all (the editor only requests them after we register).
  Opening a host document whose language has a tree-sitter highlighter
  therefore registers a *fallback* legend (the tree-sitter token types alone),
  which is upgraded — unregister, re-register, refresh — when the first real
  downstream legend arrives, so opening a `.py.quilt` before a `.rs.quilt`
  doesn't pin a legend that would mis-index rust-analyzer's pass-through
  token data.
- **Highlight-query conventions vary** — in two ways. Naming: the forks'
  queries use nvim capture names (`@conditional`, `@storageclass`). Ordering:
  the vendored WGSL query is nvim-flavored (specific patterns first, catch-all
  `(identifier) @variable` last — first pattern wins), while the Python fork's
  own query is upstream-flavored (catch-all first, later patterns override —
  last wins); each `Highlighter` declares its `Order`. Nested ranges resolve
  to the *narrowest* span either way, so emitted tokens never overlap. The
  WGSL query is vendored under `quilt-lsp/queries/` because
  `quilt::grammars::wgsl` exposes no `HIGHLIGHTS_QUERY`; the others do.
- **Downstream capability gaps are harmless for rust-analyzer.** quilt-lsp
  advertises no `semanticTokens` client capability to children; rust-analyzer
  returns identical tokens and legend either way (verified empirically).
- **TextMate stays as the base layer.** The VS Code extension injects
  `source.wgsl` / `source.rust` / … into annotated quotes; semantic tokens
  override where they exist, and the static grammar fills the gaps (including
  the warm-up window before a downstream server first responds).

## Not yet implemented

- Lean diagnostics (see above).
- Nix and SQL quotes: `tshl.rs` has highlighter arms for `nix` and `sql`, but
  no adapter projects `nix↖…↗` / `sql↖…↗` fragments yet, so they get no
  semantic tokens (the VS Code TextMate grammar still colors SQL quotes), and
  `.nix.quilt` files get quilt-only features.
- Template awareness: `*.tmpl.quilt` files are not projected specially.

## Configuration

### Environment variables

| Variable                  | Description                                                                                             |
|---------------------------|---------------------------------------------------------------------------------------------------------|
| `QUILT_LSP_RUST_ANALYZER` | Override the downstream Rust server command (whitespace-separated). Default: `rust-analyzer` on `PATH`. |
| `QUILT_LSP_PYTHON_SERVER` | Override the downstream Python server command. Default: `pyright-langserver --stdio` on `PATH`.         |
| `QUILT_LSP_WGSL_SERVER`   | Override the downstream WGSL server command. Default: `wgsl-analyzer` on `PATH`.                        |
| `QUILT_LSP_LEAN_SERVER`   | Override the downstream Lean server command. Default: `lean --server` on `PATH` (use `lake serve` inside a Lake package). |
| `QUILT_LSP_CLANGD`        | Override the downstream C and C++ server command. Default: `clangd` on `PATH`. It needs a `compile_commands.json` or `compile_flags.txt` above the file to resolve a project; without one the file is opened detached. |
| `RUST_LOG`                | `tracing` log filter; logs go to stderr.                                                                |

### VS Code settings

Set via `quilt-lsp.*` extension settings (see [Editor Setup](editor-setup.md)):

| Setting                      | Description                                             |
|------------------------------|---------------------------------------------------------|
| `quilt-lsp.serverPath`       | Path to the `quilt-lsp` binary                          |
| `quilt-lsp.rustAnalyzerPath` | Override rust-analyzer (sets `QUILT_LSP_RUST_ANALYZER`) |
| `quilt-lsp.pythonServerPath` | Override the Python server (sets `QUILT_LSP_PYTHON_SERVER`) |
| `quilt-lsp.wgslServerPath`   | Override the WGSL server (sets `QUILT_LSP_WGSL_SERVER`) |
| `quilt-lsp.leanServerPath`   | Override the Lean server (sets `QUILT_LSP_LEAN_SERVER`) |
| `quilt-lsp.clangdPath`       | Override clangd, for C and C++ (sets `QUILT_LSP_CLANGD`) |
| `quilt-lsp.trace.server`     | `off` \| `messages` \| `verbose`                        |

## Building and testing

```sh
# Build
cargo build -p quilt-lsp

# Unit tests (position maps, projection, translate)
cargo test -p quilt-lsp

# End-to-end tests (drive the server over stdio):
python3 quilt-lsp/tests/smoke_lsp.py        target/debug/quilt-lsp
python3 quilt-lsp/tests/integration_mock.py target/debug/quilt-lsp
python3 quilt-lsp/tests/integration_ra.py   target/debug/quilt-lsp

# Integration tests for specific features:
python3 quilt-lsp/tests/integration_gotodef.py target/debug/quilt-lsp
python3 quilt-lsp/tests/integration_semtok.py  target/debug/quilt-lsp
python3 quilt-lsp/tests/integration_python.py  target/debug/quilt-lsp  # .py.quilt ground (mock + pyright)

# Ad-hoc diagnostic: dump rust-analyzer's documentSymbol + hover for one file
python3 quilt-lsp/tests/diag_examples.py target/debug/quilt-lsp examples/hello.rs.quilt
```

## Installing

```sh
cargo install --path quilt-lsp
# or, without a checkout:
cargo install --git https://github.com/QuiltLang/quilt quilt-lsp
# puts `quilt-lsp` on your PATH
```

Prebuilt `quilt-lsp` binaries (macOS Apple silicon, Linux x86_64/aarch64) are attached to each [GitHub release](https://github.com/QuiltLang/quilt/releases).

Or run `bin/install_tools`, which installs the LSP and the VS Code extension together (see [Editor Setup](editor-setup.md)).
