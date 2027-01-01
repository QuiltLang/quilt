//! How big a piece of code is, whatever its names (`quilt size`,
//! `docs/wiki/size.md`).
//!
//! When size is part of a score — code golf, program synthesis, a search over
//! programs, a minimum-description-length comparison — counting bytes or
//! tokens rewards one-letter names, and counting syntax nodes lets one huge
//! literal carry any amount of data for the price of a node. This measure is a
//! whole number of bits, the sum over the term tree of:
//!
//! 1. **Structure**: every node costs `ceil(log2(K))` bits, `K` being the
//!    number of node kinds its language's grammar can put in a tree.
//! 2. **Names**: an identifier costs an index into the names seen so far, not
//!    its spelling, so a consistent renaming changes nothing.
//! 3. **Literals**: any other text the author chose costs 8 bits a byte.
//! 4. **Free**: comments, whitespace, and the tokens the grammar fixes
//!    (keywords, punctuation), which the node's kind already paid for.
//!
//! It works from the [`QTerm`] alone. A term keeps every token of the source
//! as a node of its own, tagged with its kind, so the one thing the tree does
//! not say — whether a leaf is a token the grammar fixed or text the author
//! wrote — is asked of the language's grammar: a leaf is free only when the
//! grammar has an anonymous token spelled exactly as the leaf is. Everything
//! else is charged, as a name or as a literal.
//!
//! No floating point is used, so a size is the same number everywhere.

use crate::prelude::*;
use crate::strcmd::StrCmd;
use crate::term::CmdOrHole;
use std::collections::{HashMap, HashSet};

/**************************************************************/

/// What a name costs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Names {
    /// An index into the names seen so far: with `n` distinct spellings
    /// already seen, an occurrence costs `ceil(log2(n + 1))` bits (one of the
    /// `n`, or "a new one"). Any injective renaming leaves the size unchanged.
    ///
    /// Only sound where the running program cannot read its own names back.
    /// Where it can (reflection, `getattr`, stringifying macros, field names
    /// that reach serialized output), a name is data, and this mode gives that
    /// data away for free: use [`Names::Spelled`].
    #[default]
    Index,
    /// As [`Names::Index`], and the first occurrence of each spelling also
    /// costs 8 bits a byte of the spelling.
    Spelled,
}

/// How to measure.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    pub names: Names,
}

/// A size and what it is made of. `bits` is the sum of the three `*_bits`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Size {
    /// The size: a whole number of bits.
    pub bits: u64,
    /// Bits paid for nodes.
    pub structure_bits: u64,
    /// Bits paid for names.
    pub name_bits: u64,
    /// Bits paid for literal text.
    pub literal_bits: u64,
    /// Nodes charged (comments are not).
    pub nodes: u64,
    /// Occurrences of names.
    pub name_occurrences: u64,
    /// Distinct spellings among them.
    pub distinct_names: u64,
    /// Bytes of literal text.
    pub literal_bytes: u64,
}

impl Size {
    /// The breakdown as one JSON object, its keys the field names.
    #[must_use]
    pub fn to_json(&self) -> String {
        format!(
            "{{\"bits\":{},\"structure_bits\":{},\"name_bits\":{},\"literal_bits\":{},\
             \"nodes\":{},\"name_occurrences\":{},\"distinct_names\":{},\"literal_bytes\":{}}}",
            self.bits,
            self.structure_bits,
            self.name_bits,
            self.literal_bits,
            self.nodes,
            self.name_occurrences,
            self.distinct_names,
            self.literal_bytes
        )
    }
}

/// `ceil(log2(n))`, and 0 for `n` of 0 or 1: the bits it takes to pick one of
/// `n` things.
#[must_use]
pub fn bits_to_pick(n: u64) -> u64 {
    if n <= 1 {
        0
    } else {
        u64::from(64 - (n - 1).leading_zeros())
    }
}

/**************************************************************/

/// The vendored grammar `lang` is parsed with, or `None` for a language
/// without one (text). The names are the registry's
/// ([`crate::langs::omni`]): canonical names and aliases.
fn grammar(lang: &str) -> Result<Option<tree_sitter::Language>> {
    use crate::grammars;
    Ok(Some(match lang {
        "rust" | "rs" => grammars::rust::LANGUAGE.into(),
        "python" | "py" => grammars::python::LANGUAGE.into(),
        #[cfg(feature = "typescript")]
        "typescript" | "ts" => grammars::typescript::LANGUAGE_TYPESCRIPT.into(),
        #[cfg(feature = "bash")]
        "bash" => grammars::bash::LANGUAGE.into(),
        #[cfg(feature = "c")]
        "c" | "h" => grammars::c::LANGUAGE.into(),
        #[cfg(feature = "cpp")]
        "cpp" | "cxx" | "cc" | "hpp" => grammars::cpp::LANGUAGE.into(),
        #[cfg(feature = "html")]
        "html" => grammars::html::LANGUAGE.into(),
        #[cfg(feature = "lean")]
        "lean" | "lean4" => grammars::lean::LANGUAGE.into(),
        #[cfg(feature = "nix")]
        "nix" => grammars::nix::LANGUAGE.into(),
        #[cfg(feature = "sql")]
        "sql" | "mysql" | "mariadb" => grammars::sql::LANGUAGE.into(),
        #[cfg(feature = "wgsl")]
        "wgsl" => grammars::wgsl::LANGUAGE.into(),
        #[cfg(feature = "zsh")]
        "zsh" => grammars::zsh::LANGUAGE.into(),
        "text" | "txt" => return Ok(None),
        _ => miette::bail!("no size for language {lang:?}: it has no grammar here"),
    }))
}

/// Kinds of leaf that are names, beyond `identifier` and whatever ends in
/// `_identifier`, which are names in every language. Kept small and explicit:
/// a kind missing from here is charged as a literal, which is the safe side.
fn extra_name_kinds(lang: &str) -> &'static [&'static str] {
    match lang {
        "typescript" | "ts" => &["shorthand_property_identifier_pattern"],
        "html" => &["attribute_name", "tag_name"],
        "bash" => &["variable_name"],
        "zsh" => &["simple_variable_name", "variable_name"],
        _ => &[],
    }
}

/// Kinds of node whose contents the grammar may read with tokens it does not
/// show as nodes: strings, mostly. What is written between the children of
/// one is text the author chose, spaces included, where between the children
/// of any other node spaces are layout.
fn verbatim_kinds(lang: &str) -> &'static [&'static str] {
    match lang {
        "rust" | "rs" => &["raw_string_literal", "string_literal"],
        "python" | "py" => &["format_specifier", "string", "string_content"],
        "typescript" | "ts" => &["regex", "string", "template_string"],
        "html" => &["quoted_attribute_value"],
        // `heredoc_redirect`: the grammar starts a here-document's body at
        // its first visible character, so the indentation of its first line
        // is written by the node around it.
        "bash" | "zsh" => &[
            "ansi_c_string",
            "heredoc_body",
            "heredoc_redirect",
            "string",
            "translated_string",
        ],
        "nix" => &["indented_string_expression", "string_expression"],
        "lean" | "lean4" => &["char_lit", "interpolated_str", "str_lit"],
        "c" | "h" => &["char_literal", "string_literal"],
        "cpp" | "cxx" | "cc" | "hpp" => &["char_literal", "raw_string_literal", "string_literal"],
        _ => &[],
    }
}

/// Kinds of comment beyond `comment` and whatever ends in `_comment`.
fn extra_comment_kinds(lang: &str) -> &'static [&'static str] {
    match lang {
        "sql" | "mysql" | "mariadb" => &["marginalia"],
        _ => &[],
    }
}

/// What the measure needs to know of one language.
struct Lang {
    /// `ceil(log2(K))`: what a node costs.
    node_bits: u64,
    grammar: Option<tree_sitter::Language>,
    names: &'static [&'static str],
    verbatim: &'static [&'static str],
    comments: &'static [&'static str],
    /// Whether `keyword_x` is the kind of `x` in any casing.
    keywords_any_case: bool,
}

impl Lang {
    fn new(lang: &str) -> Result<Self> {
        let grammar = grammar(lang)?;
        // K: the kinds a tree of this grammar can hold, named and anonymous
        // alike, since each token is a node. Hidden rules never show up as
        // nodes and are not counted. Text has the one kind.
        let kinds = grammar.as_ref().map_or(1, |g| {
            let count = u16::try_from(g.node_kind_count()).unwrap_or(u16::MAX);
            (0..count).filter(|&id| g.node_kind_is_visible(id)).count() as u64
        });
        Ok(Self {
            node_bits: bits_to_pick(kinds),
            grammar,
            names: extra_name_kinds(lang),
            verbatim: verbatim_kinds(lang),
            comments: extra_comment_kinds(lang),
            keywords_any_case: matches!(lang, "sql" | "mysql" | "mariadb"),
        })
    }

    fn is_name(&self, tag: &str) -> bool {
        self.grammar.is_some()
            && (tag == "identifier" || tag.ends_with("_identifier") || self.names.contains(&tag))
    }

    fn is_comment(&self, tag: &str) -> bool {
        self.grammar.is_some()
            && (tag == "comment" || tag.ends_with("_comment") || self.comments.contains(&tag))
    }

    /// Whether a leaf tagged `tag` and spelled `text` is a token the grammar
    /// fixes. A token's kind is its spelling (`"fn"`, `"("`), so a leaf
    /// spelled exactly as its kind says nothing its kind did not.
    ///
    /// A grammar that ignores the case of its keywords names their kinds
    /// `keyword_select` for any casing of `SELECT`. Those are fixed too: the
    /// language does not tell the casings apart, so no program can.
    fn is_fixed_token(&self, tag: &str, text: &str) -> bool {
        let Some(grammar) = &self.grammar else {
            return false;
        };
        let any_case = || tag.strip_prefix("keyword_");
        (tag == text && grammar.id_for_node_kind(tag, false) != 0)
            || (self.keywords_any_case
                && any_case().is_some_and(|word| word.eq_ignore_ascii_case(text)))
    }
}

/// How the text written directly in a node is charged.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Text {
    /// Not at all: a comment, a fixed token, a name (charged by itself).
    Free,
    /// A quote's or unquote's own text: the brackets are free and what is
    /// written before them, the annotation, is charged.
    Brackets,
    /// Every byte: a literal leaf, a verbatim node, text.
    All,
    /// What is not whitespace: the gaps between a node's children, which are
    /// layout — unless the grammar read something there without showing it.
    Solid,
}

struct Walker<'a> {
    options: &'a Options,
    size: Size,
    names: HashSet<Box<str>>,
    langs: HashMap<Box<str>, Lang>,
    /// The languages of the quotes around the current node, innermost last;
    /// the first is the ground language. An unquote's body is in the language
    /// its quote was written in: the one below the top.
    stack: Vec<Box<str>>,
    /// Byte lengths of the indentation prefixes pushed so far, as
    /// [`crate::strcmd::PrefixWriter`] would hold them.
    prefix: Vec<u64>,
}

impl Walker<'_> {
    fn lang(&mut self) -> Result<&Lang> {
        let name = self.stack.last().expect("a ground language");
        if !self.langs.contains_key(name) {
            self.langs.insert(name.clone(), Lang::new(name)?);
        }
        Ok(&self.langs[name])
    }

    fn node(&mut self) -> Result<()> {
        self.size.nodes += 1;
        self.size.structure_bits += self.lang()?.node_bits;
        Ok(())
    }

    fn literal(&mut self, bytes: u64) {
        self.size.literal_bytes += bytes;
        self.size.literal_bits += 8 * bytes;
    }

    fn name(&mut self, spelling: &str) {
        self.size.name_occurrences += 1;
        self.size.name_bits += bits_to_pick(self.names.len() as u64 + 1);
        if self.names.insert(spelling.into()) {
            self.size.distinct_names += 1;
            if self.options.names == Names::Spelled {
                self.size.name_bits += 8 * spelling.len() as u64;
            }
        }
    }

    /// Follow a node's `cmds` in the order they are written out, charging its
    /// own text as `text` says and walking each child where its hole is.
    fn cmds(
        &mut self,
        cmds: &[CmdOrHole],
        terms: &[&QTerm],
        text: Text,
        in_comment: bool,
    ) -> Result<()> {
        let mut terms = terms.iter();
        for c in cmds {
            match c {
                CmdOrHole::Hole => {
                    if let Some(term) = terms.next() {
                        self.walk(term, in_comment)?;
                    }
                }
                CmdOrHole::Cmd(StrCmd::Push(s)) => self.prefix.push(s.len() as u64),
                CmdOrHole::Cmd(StrCmd::Pop) => {
                    self.prefix.pop();
                }
                CmdOrHole::Cmd(StrCmd::Write(s)) => match text {
                    Text::Free => {}
                    Text::All => self.literal(s.len() as u64),
                    Text::Brackets => {
                        let annotation = s
                            .chars()
                            .filter(|c| !c.is_whitespace() && !"↖↗↙↘".contains(*c))
                            .map(char::len_utf8)
                            .sum::<usize>();
                        self.literal(annotation as u64);
                    }
                    Text::Solid => {
                        if !s.trim().is_empty() {
                            self.literal(s.len() as u64);
                        }
                    }
                },
                // A line break inside a token is part of it, and so is the
                // indentation the writer puts after it: both are bytes of,
                // say, a string that runs over several lines.
                CmdOrHole::Cmd(StrCmd::NewLine) => {
                    if text == Text::All {
                        self.literal(1 + self.prefix.iter().sum::<u64>());
                    }
                }
            }
        }
        // A child with no hole of its own is still part of the term.
        for term in terms {
            self.walk(term, in_comment)?;
        }
        Ok(())
    }

    fn walk(&mut self, term: &QTerm, in_comment: bool) -> Result<()> {
        match term {
            QTerm::Tuple { tag, terms, cmds } => {
                let terms: Vec<&QTerm> = terms.iter().map(|t| &**t).collect();
                let lang = self.lang()?;
                // A comment is free, all of it — but not a quote or unquote
                // written inside one, which is code whatever surrounds it.
                if in_comment || lang.is_comment(tag) {
                    return self.cmds(cmds, &terms, Text::Free, true);
                }
                // Besides the kinds listed, a node with a quote mark for a
                // token is taken to be a string of some sort.
                let quoted = terms.iter().any(|t| match t {
                    QTerm::Tuple { tag, terms, cmds } if terms.is_empty() => {
                        tag.contains(['"', '\'', '`'])
                            && matches!(&**cmds, [CmdOrHole::Cmd(StrCmd::Write(s))] if s == tag)
                    }
                    _ => false,
                });
                let text = if lang.grammar.is_none() || quoted || lang.verbatim.contains(&&**tag) {
                    Text::All
                } else if terms.is_empty() {
                    let spelling: String = cmds
                        .iter()
                        .filter_map(|c| match c {
                            CmdOrHole::Cmd(StrCmd::Write(s)) => Some(&**s),
                            _ => None,
                        })
                        .collect();
                    let one_line = !cmds
                        .iter()
                        .any(|c| matches!(c, CmdOrHole::Cmd(StrCmd::NewLine)));
                    if one_line && lang.is_name(tag) {
                        self.name(&spelling);
                        Text::Free
                    } else if one_line && lang.is_fixed_token(tag, &spelling) {
                        Text::Free
                    } else {
                        Text::All
                    }
                } else {
                    // A node that only wraps one other and writes nothing of
                    // its own is free. Quilt drops such wrappers itself at the
                    // top of a fragment with one thing in it (a file of one
                    // statement is that statement, not a `module` holding
                    // it), so charging them would make a comment beside that
                    // statement cost a node.
                    let wrapped = terms
                        .iter()
                        .filter(|t| !matches!(t, QTerm::Tuple { tag, .. } if lang.is_comment(tag)))
                        .count();
                    let silent = cmds.iter().all(|c| match c {
                        CmdOrHole::Cmd(StrCmd::Write(s)) => s.trim().is_empty(),
                        _ => true,
                    });
                    if wrapped == 1 && silent {
                        return self.cmds(cmds, &terms, Text::Solid, false);
                    }
                    Text::Solid
                };
                self.node()?;
                self.cmds(cmds, &terms, text, false)
            }
            // A quote is one node of the language it is written in, and its
            // contents are measured in their own. Its own text is Quilt's
            // brackets and the annotation, which the author chose.
            QTerm::Quote {
                lang, term, cmds, ..
            } => {
                self.node()?;
                self.stack.push(lang.clone());
                let result = self.cmds(cmds, &[term], Text::Brackets, false);
                self.stack.pop();
                result
            }
            // An unquote is one node of the quoted language around it, and its
            // contents are in the language that quote was written in.
            QTerm::Unquote { term, cmds, .. } => {
                self.node()?;
                if self.stack.len() < 2 {
                    miette::bail!("an unquote outside any quote has no language to be measured in");
                }
                let quoted = self.stack.pop().expect("checked above");
                let result = self.cmds(cmds, &[term], Text::Brackets, false);
                self.stack.push(quoted);
                result
            }
        }
    }
}

/// The size of `term`, whose outermost language is `lang` (a registry name or
/// alias: `rust`, `py`, …). Names are counted over the whole term.
pub fn of_term(term: &QTerm, lang: &str, options: &Options) -> Result<Size> {
    let mut walker = Walker {
        options,
        size: Size::default(),
        names: HashSet::new(),
        langs: HashMap::new(),
        stack: vec![lang.into()],
        prefix: Vec::new(),
    };
    walker.walk(term, false)?;
    let mut size = walker.size;
    size.bits = size.structure_bits + size.name_bits + size.literal_bits;
    Ok(size)
}

/// The size of Quilt source, as written and not as expanded: a quote that
/// generates a hundred items is charged for the quote. `chain` is the
/// language chain of the file's name (`["rs", "wgsl"]` for
/// `shaders.wgsl.rs.quilt`), ground language first.
///
/// Source that does not parse is an error.
pub fn of_source(source: &str, chain: &[&str], options: &Options) -> Result<Size> {
    let Some(ground) = chain.first() else {
        miette::bail!("an empty language chain");
    };
    let mut multi = crate::langs::omni::Omni::default();
    let term = multi.parse_chain(chain, source)?;
    of_term(&term, ground, options)
}

/// The size of source in one language with no Quilt in it (`foo.py`): an
/// arrow in one of its strings is a character, not an operator.
///
/// Source that does not parse is an error.
pub fn of_plain_source(source: &str, lang: &str, options: &Options) -> Result<Size> {
    use crate::lang::{FlatNode, Language, LanguagePost};
    let mut multi = crate::langs::omni::Omni::default();
    let post = multi
        .get_lang_mut(lang)?
        .parse_pre(None, &[FlatNode::Str(source)])?;
    let term = post.parse_post(&[])?;
    of_term(&term, lang, options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picking() {
        let want = [0, 0, 1, 2, 2, 3, 3, 3, 3, 4];
        for (n, want) in want.into_iter().enumerate() {
            assert_eq!(bits_to_pick(n as u64), want, "n = {n}");
        }
        assert_eq!(bits_to_pick(256), 8);
        assert_eq!(bits_to_pick(257), 9);
        assert_eq!(bits_to_pick(u64::MAX), 64);
    }
}
