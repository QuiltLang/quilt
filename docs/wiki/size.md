# Size

`quilt size` says how big a piece of code is, in bits, whatever its names are spelled like.

```sh
quilt size gcd.py                    # 265	gcd.py
quilt size src/*.rs gen.rs.quilt     # one line per file, then a total
quilt size --names spelled gcd.py    # names cost their spelling too
quilt size --json gcd.py             # the breakdown
```

It is for the places where size is part of a score: code golf, program synthesis, a search over programs, comparing two programs by description length. The usual counts each reward the wrong thing. Bytes and tokens reward one-letter names. Syntax nodes let one enormous literal carry any amount of data for the price of a node. Quilt already holds code in any of its languages as a tree of terms ([QTerm](qterm.md)), so it can count something better:

- a consistent renaming of identifiers changes nothing;
- a literal costs what it holds;
- comments and layout cost nothing;
- a `.quilt` metaprogram is measured as written, not as expanded: a generator is charged for the generator, not for what it generates;
- the answer is a whole number, with no floating point anywhere, so it is the same on every machine.

```python
def greatest_common_divisor(first, second):      def g(a, b):
    # Euclid's algorithm                             while b:
    while second:                                        a, b = b, a % b
        first, second = second, first % second       return a
    return first
```

Both are 265 bits. Add `BANNER = "…"` holding a hundred bytes and either is 1147: 800 bits for the hundred bytes, and 82 for the statement around them.

## The four rules

Size is the sum, over the term tree, of:

**1. Structure.** Every node costs `ceil(log2(K))` bits, where `K` is the number of kinds of node its language's grammar can put in a tree: named kinds and tokens alike, since in a term each token is a node. `K` is read from the vendored grammar, so it is fixed for a given Quilt: today a node is 6 bits in HTML, 7 in Nix, 8 in Python, Bash and WGSL, 9 in Rust, TypeScript, C, C++, Lean and Zsh, 10 in SQL. Text has no grammar and one kind, so its nodes are free and its bytes are all literal.

A quote or an unquote is one node of the language it is written in, and what is inside is measured in its own language.

A node that only wraps one other node and writes nothing of its own is free. Quilt drops such wrappers itself at the top of a fragment (a file of one statement is that statement, not a `module` holding it), so charging them would make a comment beside that statement cost a node.

**2. Names.** An identifier costs an index, not its spelling. Reading the file in order, with `n` different names seen so far, an occurrence costs `ceil(log2(n + 1))` bits: it picks one of the `n`, or says "a new one". So the first name in a file is free, the second costs a bit, and a name in a file that already has a hundred costs seven. Swap every name for another, one for one, and every occurrence costs what it did.

Which leaves are names goes by their kind: `identifier`, anything ending in `_identifier` (`type_identifier`, `field_identifier`, `property_identifier`, …), and a short list per language: HTML's `tag_name` and `attribute_name`, the shells' `variable_name` (and Zsh's `simple_variable_name`), TypeScript's `shorthand_property_identifier_pattern`. A kind that is on no list is a literal, which is the safe side: a shell `word` is charged by the byte, because it is as likely an argument as a command.

**3. Literals.** Any other text the author chose costs 8 bits a byte of UTF-8: numbers, the contents of strings, and every leaf that is neither a name nor a comment (`True`, `u32`, `mut`). A string over several lines pays for its line breaks and for the indentation its later lines are written at, since both are in the string.

**4. Free.** Comments. Spaces, line breaks and indentation between nodes. And the tokens the grammar fixes, keywords and punctuation: the node already paid for its kind, and the kind of a token is its spelling.

The rule that keeps the last one honest: a leaf is free only when it is spelled exactly as its kind *and* the grammar has a token of that spelling. Everything else is charged as a name or a literal. So the keyword `def` is free and the string `"def"` is five bytes; there is no kind of text that is both chosen by the author and unpaid.

## Two ways to count names

`--names index` (the default, `Names::Index`) is rule 2 as above.

`--names spelled` (`Names::Spelled`) adds 8 bits a byte of the spelling the first time each name appears; later occurrences cost the index as before. Under it the long-named `gcd` above is 537 bits and the short one 289.

**`index` is only safe where the running program cannot read its own names.** If it can, a name is a place to keep data, and `index` gives that data away: a program could carry a table in the spellings of a hundred variables and read it back. Reflection does this (`getattr`, `globals()`, `Object.keys`), so do stringifying macros (`stringify!`, `#x`), and so does anything whose names reach its output: a SQL column alias, a JSON field, an HTML attribute. When in doubt, use `spelled`.

## How it reads the tree

The measure works from the `QTerm` alone (`quilt::size::of_term`), so it measures anything Quilt can hold, parsed or built. A term keeps every token of the source as a node, tagged with its kind, and the text of each node in its `cmds`. The one thing the tree does not say is whether a leaf is a token the grammar fixed or text the author wrote, and for that the measure asks the grammar, as above.

Two details follow from how grammars are written:

- Some grammars read the inside of a string with tokens they never show as nodes, so the string's text sits *between* its children, where in any other node there is only layout. Those kinds are listed per language (`verbatim_kinds` in `quilt/src/size.rs`: Python's `string`, Lean's `str_lit`, a shell's `heredoc_body`, …) and every byte in them is charged, spaces included. Any node with a quote mark for a token is treated the same way, as a net under the lists.
- Text between the children of any other node is layout when it is blank, and a literal when it is not.

In a `.quilt` file, the arrows of a quote or unquote are free and its annotation (`py` in `py↖…↗`) is a literal. The operators `↑ ↓ ←` are charged as the host code they stand for, which is what the term holds.

## What it is not

**It is not Kolmogorov complexity.** It is an upper bound on one particular encoding, and a crude one: it does not notice that two functions are the same but for a constant, or that a literal is a thousand zeros. A generator that makes the repetition explicit is smaller, and that is the only compression there is.

**It does not know scopes.** Names are spellings. Two different variables called `i` are one name, and share an index; a variable and a field of the same spelling do too. This can only make a program look smaller than a scope-aware count would, and never breaks renaming, provided the renaming is one for one across the whole file.

**Sizes compare within one language.** Grammars differ in how many kinds of node they have and in how much they spell out: one language's `expression_statement` is another's nothing. A Python program of 300 bits and a Rust program of 400 say nothing about each other.

**It is not proof against a program that reads its own source.** Comments and layout are free because a program cannot see them. One that opens its own file can.

Two places are known where a language keeps spaces that the term tree treats as layout, and so does the measure:

- In HTML, the spaces between tags are text nodes a script in the page can read.
- In a shell here-document, lines of nothing but spaces and tabs before its first visible character.

Both are pinned by a test (`known_holes_are_the_documented_ones`), so closing either is noticed.

It is also only as good as its parser. A file that does not parse is an error, never a zero.

## The library

```rust
use quilt::size::{of_plain_source, of_source, of_term, Names, Options};

let size = of_plain_source("x = 1\n", "py", &Options::default())?;
assert_eq!(size.bits, size.structure_bits + size.name_bits + size.literal_bits);

// Quilt source, with the language chain of its file name
let size = of_source(src, &["rs", "wgsl"], &Options { names: Names::Spelled })?;

// any term, in its outermost language
let size = of_term(&term, "rust", &Options::default())?;
```

`Size` carries the total and what it is made of: `bits`, `structure_bits`, `name_bits`, `literal_bits`, and the counts `nodes`, `name_occurrences`, `distinct_names`, `literal_bytes`. The module is behind the `parse` feature, since it asks the grammars.
