//! `quilt::size`: how big a piece of code is, whatever its names
//! (docs/wiki/size.md).
//!
//! What is held to here is what the measure is for: a renaming costs nothing,
//! a literal costs what it holds, comments and layout cost nothing, and there
//! is nowhere to put bytes that is both free and readable by the program.

use quilt::prelude::*;
use quilt::size::{of_plain_source, of_source, of_term, Names, Options, Size};

const INDEX: Options = Options {
    names: Names::Index,
};
const SPELLED: Options = Options {
    names: Names::Spelled,
};

// By reference, as the library takes them.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn measure(lang: &str, src: &str, options: &Options) -> Size {
    of_source(src, &[lang], options).unwrap_or_else(|e| panic!("{lang}: {src:?}: {e:?}"))
}

fn bits(lang: &str, src: &str) -> u64 {
    measure(lang, src, &INDEX).bits
}

/* ── the result adds up ────────────────────────────────────────────────── */

#[test]
fn the_total_is_the_sum_of_its_parts() {
    for options in [INDEX, SPELLED] {
        let s = measure("py", "def f(x):\n    return x + 1 + len('abc')\n", &options);
        assert_eq!(s.bits, s.structure_bits + s.name_bits + s.literal_bits);
        assert_eq!(s.literal_bits, 8 * s.literal_bytes);
        assert_eq!(s.name_occurrences, 4, "f, x, x, len");
        assert_eq!(s.distinct_names, 3);
        assert!(s.nodes > 0 && s.structure_bits > 0);
    }
}

/// With `n` names seen an occurrence costs `ceil(log2(n + 1))`: 0 for the
/// first name of a file, 1 for the second, 2 for the third and fourth.
#[test]
fn a_name_costs_its_index() {
    let one = measure("py", "a\n", &INDEX);
    assert_eq!(one.name_bits, 0);
    assert_eq!(measure("py", "a\nb\n", &INDEX).name_bits, 1);
    assert_eq!(measure("py", "a\nb\nc\n", &INDEX).name_bits, 1 + 2);
    assert_eq!(measure("py", "a\nb\nc\nd\n", &INDEX).name_bits, 1 + 2 + 2);
    assert_eq!(
        measure("py", "a\nb\nc\nd\na\n", &INDEX).name_bits,
        1 + 2 + 2 + 3
    );
    // Spelled: the same, and 8 bits a byte the first time each is seen.
    assert_eq!(
        measure("py", "ab\ncde\nab\n", &SPELLED).name_bits,
        40 + 1 + 2
    );
}

/* ── renaming ──────────────────────────────────────────────────────────── */

/// A program, and the same program with every name replaced one for one.
const RENAMED: &[(&str, &str, &str)] = &[
    (
        "py",
        "def accumulate(values, initial):\n    total = initial\n    for value in values:\n        total = total + value * value\n    return total\n\nprint(accumulate([1, 2, 3], 0))\n",
        "def a(b, c):\n    d = c\n    for e in b:\n        d = d + e * e\n    return d\n\nf(a([1, 2, 3], 0))\n",
    ),
    (
        "rs",
        "struct Counter { count: u32 }\nimpl Counter {\n    fn bump(&mut self, amount: u32) -> u32 {\n        self.count += amount;\n        self.count\n    }\n}\nfn main() {\n    let mut counter = Counter { count: 0 };\n    counter.bump(2);\n}\n",
        "struct A { b: u32 }\nimpl A {\n    fn c(&mut self, d: u32) -> u32 {\n        self.b += d;\n        self.b\n    }\n}\nfn e() {\n    let mut f = A { b: 0 };\n    f.c(2);\n}\n",
    ),
    (
        "ts",
        "class Stack<Item> {\n  private items: Item[] = [];\n  push(item: Item): void { this.items.push(item); }\n}\nconst stack = new Stack<number>();\nconst { items, push: pushIt } = stack;\nouter: for (const item of items) { break outer; }\n",
        "class A<B> {\n  private c: B[] = [];\n  d(e: B): void { this.c.d(e); }\n}\nconst f = new A<number>();\nconst { c, d: g } = f;\nh: for (const e of c) { break h; }\n",
    ),
    (
        "c",
        "struct point { int x; };\nint get(struct point *where) { again: if (where->x) goto again; return where->x; }\n",
        "struct a { int b; };\nint c(struct a *d) { e: if (d->b) goto e; return d->b; }\n",
    ),
    (
        "nix",
        "{ pkgs, lib }: let name = pkgs.hello; in { inherit name; other = lib.id name; }\n",
        "{ a, b }: let c = a.d; in { inherit c; e = b.f c; }\n",
    ),
    (
        "lean",
        "def double (value : Nat) : Nat := value + value\n",
        "def a (b : c) : c := b + b\n",
    ),
];

#[test]
fn renaming_is_free_when_names_cost_an_index() {
    for (lang, long, short) in RENAMED {
        assert_eq!(
            measure(lang, long, &INDEX),
            measure(lang, short, &INDEX),
            "{lang}: a consistent renaming changed the size"
        );
    }
}

#[test]
fn renaming_is_not_free_when_names_are_spelled() {
    for (lang, long, short) in RENAMED {
        let (long, short) = (
            measure(lang, long, &SPELLED),
            measure(lang, short, &SPELLED),
        );
        assert!(
            long.bits > short.bits,
            "{lang}: long names should cost more when spelled"
        );
        // …and only the names differ.
        assert_eq!(long.structure_bits, short.structure_bits, "{lang}");
        assert_eq!(long.literal_bits, short.literal_bits, "{lang}");
        assert_eq!(long.distinct_names, short.distinct_names, "{lang}");
    }
}

/// Renaming must be one for one: merging two names into one is a different
/// program, and a smaller one.
#[test]
fn merging_two_names_is_not_a_renaming() {
    assert!(bits("py", "a = 1\nb = 2\nc = a + b\n") > bits("py", "a = 1\na = 2\na = a + a\n"));
}

/* ── no free data ──────────────────────────────────────────────────────── */

/// Where an author can put bytes of their choosing, per language: source with
/// an `@` where the bytes go, and what kind of bytes fit there. Every one
/// must cost exactly 8 bits a byte — spaces too, where the place is inside a
/// string, since a string of spaces and tabs holds a bit a byte.
const PLACES: &[(&str, &str, &str)] = &[
    ("py", "s = \"@\"\n", "xs"),
    ("py", "s = '''@'''\n", "xs"),
    ("py", "s = f\"{a}@{b}\"\n", "xs"),
    ("py", "s = b'@'\n", "xs"),
    ("py", "s = 'a\\q@\\qb'\n", "xs"),
    ("py", "s = 'a\\n@\\nb'\n", "xs"),
    ("py", "n = 1@\n", "d"),
    ("py", "n = 1.5@\n", "d"),
    ("py", "s = f\"{a:@}\"\n", "xs"),
    ("py", "s = f\"{a!r:>@}\"\n", "xs"),
    ("rs", "const S: &str = \"@\";\n", "xs"),
    ("rs", "const S: &str = r#\"@\"#;\n", "xs"),
    ("rs", "const S: &[u8] = b\"@\";\n", "xs"),
    ("rs", "const S: &str = \"a\\n@\\nb\";\n", "xs"),
    ("rs", "const N: u128 = 1@;\n", "d"),
    ("rs", "fn f() { g!(\"@\"); }\n", "xs"),
    ("rs", "fn f() { g!(h 1@ h); }\n", "d"),
    ("rs", "#[doc = \"@\"]\nfn f() {}\n", "xs"),
    ("ts", "const s = \"@\";\n", "xs"),
    ("ts", "const s = '@';\n", "xs"),
    ("ts", "const s = 'a\\n@\\nb';\n", "xs"),
    ("ts", "const s = `a\\n@\\n${b}`;\n", "xs"),
    ("ts", "const s = `@`;\n", "xs"),
    ("ts", "const s = `${a}@${b}`;\n", "xs"),
    ("ts", "const r = /a@b/;\n", "xs"),
    ("ts", "const n = 1@;\n", "d"),
    ("ts", "type T = \"@\";\n", "xs"),
    ("ts", "import x from \"@\";\n", "xs"),
    ("html", "<p title=\"@\">t</p>\n", "xs"),
    ("html", "<p title='@'>t</p>\n", "xs"),
    ("html", "<p>a@b</p>\n", "xs"),
    ("html", "<p data-k=v@>t</p>\n", "x"),
    ("html", "<script>a@b</script>\n", "xs"),
    ("bash", "echo \"@\"\n", "xs"),
    ("bash", "echo '@'\n", "xs"),
    ("bash", "echo \"a\\n@\\nb\"\n", "xs"),
    ("bash", "echo \"${a}@${b}\"\n", "xs"),
    ("bash", "echo $'@'\n", "xs"),
    ("bash", "echo a@\n", "x"),
    ("bash", "cat <<EOF\na@b\nEOF\n", "xs"),
    ("bash", "cat <<EOF\n@b\nEOF\n", "xs"),
    ("bash", "cat <<EOF\na\n@b\nEOF\n", "xs"),
    ("bash", "cat <<EOF\na\n@\nb\nEOF\n", "xs"),
    ("zsh", "cat <<EOF\na@b\nEOF\n", "xs"),
    ("zsh", "cat <<EOF\n@b\nEOF\n", "xs"),
    ("bash", "cat <<EOF\n${a}@${b}\nEOF\n", "xs"),
    ("zsh", "echo \"@\"\n", "xs"),
    ("zsh", "echo '@'\n", "xs"),
    ("zsh", "echo \"${a}@${b}\"\n", "xs"),
    ("zsh", "echo $'@'\n", "xs"),
    ("zsh", "echo a@\n", "x"),
    ("nix", "{ s = \"@\"; }\n", "xs"),
    ("nix", "{ s = ''@''; }\n", "xs"),
    ("nix", "{ s = \"a\\n@\\nb\"; }\n", "xs"),
    ("nix", "{ s = \"${a}@${b}\"; }\n", "xs"),
    ("nix", "{ n = 1@; }\n", "d"),
    ("lean", "def s := \"@\"\n", "xs"),
    ("lean", "def s := \"a\\n@\\nb\"\n", "xs"),
    ("lean", "def s := s!\"{a}@{b}\"\n", "xs"),
    ("lean", "def n := 1@\n", "d"),
    ("lean", "def c := [' ', '@']\n", "s"),
    ("sql", "SELECT '@';\n", "xs"),
    ("sql", "SELECT 1@;\n", "d"),
    ("sql", "SELECT \"@\" FROM t;\n", "xs"),
    ("c", "char *s = \"@\";\n", "xs"),
    ("c", "char *s = \"a\\n@\\nb\";\n", "xs"),
    ("c", "int n = 1@;\n", "d"),
    ("c", "#define S @\n", "x"),
    ("c", "#define S a@b\n", "xs"),
    ("c", "#include \"@\"\n", "xs"),
    ("c", "#include <a@b>\n", "xs"),
    ("cpp", "auto s = \"@\";\n", "xs"),
    ("cpp", "auto s = R\"d(@)d\";\n", "xs"),
    ("cpp", "auto n = 1@;\n", "d"),
    ("wgsl", "const n = 1@;\n", "d"),
    ("text", "a@b\n", "xs"),
];

#[test]
fn bytes_an_author_chooses_cost_eight_bits_each() {
    for (lang, template, kinds) in PLACES {
        for kind in kinds.chars() {
            let fill = match kind {
                'x' => "x",
                's' => " ",
                'd' => "7",
                _ => unreachable!(),
            };
            let at = |n: usize| bits(lang, &template.replace('@', &fill.repeat(n)));
            let (short, long) = (at(1), at(41));
            assert_eq!(
                long,
                short + 8 * 40,
                "{lang}: 40 more {fill:?} in {template:?} should cost 320 bits"
            );
        }
    }
}

/// A string's line breaks, and the indentation its continuation lines are
/// written at, are bytes of the string.
#[test]
fn a_string_over_several_lines_pays_for_all_of_them() {
    let at = |body: &str| bits("py", &format!("def f():\n    s = '''a{body}b'''\n"));
    assert_eq!(at("\n    "), at("") + 8 * 5);
    assert_eq!(at("\n    \n    "), at("") + 8 * 10);
    assert_eq!(at("\n\t\t    "), at("") + 8 * 7);
    let at = |body: &str| bits("rs", &format!("fn f() {{\n    let s = \"a{body}b\";\n}}\n"));
    assert_eq!(at("\n    "), at("") + 8 * 5);
    assert_eq!(at("\n      \n    "), at("") + 8 * 12);
}

/// The other place bytes can go is a name, and there they are charged when
/// names are spelled. When they are not, the bytes are not there to be read:
/// that is what `Index` assumes, and `Spelled` is for when it is false.
#[test]
fn a_long_name_is_charged_when_spelled() {
    for (lang, template) in [
        ("py", "@ = 1\n"),
        ("py", "o.@ = 1\n"),
        ("py", "def f(@=1): pass\n"),
        ("rs", "fn @() {}\n"),
        ("rs", "struct S { @: u8 }\n"),
        ("rs", "fn f<'@>() {}\n"),
        ("ts", "const @ = 1;\n"),
        ("ts", "const o = { @: 1 };\n"),
        ("ts", "class C { #@ = 1 }\n"),
        ("html", "<p data-@=v>t</p>\n"),
        ("html", "<x-@>t</x-@>\n"),
        ("bash", "@=1\n"),
        ("zsh", "echo $@\n"),
        ("nix", "{ @ = 1; }\n"),
        ("lean", "def @ := 1\n"),
        ("sql", "SELECT @ FROM t;\n"),
        // A quoted identifier is a name like any other — and one that
        // reaches the output, which is what `Spelled` is for.
        ("sql", "SELECT 1 AS \"@\";\n"),
        ("c", "int @;\n"),
        ("cpp", "namespace @ {}\n"),
        ("wgsl", "const @ = 1;\n"),
    ] {
        let at = |n: usize, options| measure(lang, &template.replace('@', &"q".repeat(n)), options);
        assert_eq!(
            at(41, &SPELLED).bits,
            at(1, &SPELLED).bits + 8 * 40,
            "{lang}: {template:?} spelled"
        );
        assert_eq!(
            at(41, &INDEX),
            at(1, &INDEX),
            "{lang}: {template:?} by index"
        );
    }
}

/// A kind that is not known to be a name is a literal: charged by the byte in
/// either mode, so a word that is really data (a shell argument) is paid for.
#[test]
fn a_word_that_is_not_a_name_is_a_literal() {
    for options in [INDEX, SPELLED] {
        let at = |n: usize| measure("bash", &format!("echo {}\n", "w".repeat(n)), &options);
        assert_eq!(at(41).bits, at(1).bits + 8 * 40);
        assert_eq!(at(41).name_bits, at(1).name_bits);
    }
}

/// Known and documented: two places where the text of a file is not in its
/// term, so nothing that reads the term can charge for it. Both are runs of
/// spaces and tabs that the language keeps and Quilt's tree treats as layout.
/// If either assertion fails the hole has closed: update docs/wiki/size.md.
#[test]
fn known_holes_are_the_documented_ones() {
    // A here-document's lines of nothing but spaces, before its first
    // visible character.
    let at = |n: usize| bits("bash", &format!("cat <<EOF\n{}\nb\nEOF\n", " ".repeat(n)));
    assert_eq!(at(1), at(41));
    // HTML's spaces between tags, which the page's scripts can read.
    let at = |n: usize| {
        bits(
            "html",
            &format!("<p><b>a</b>{}<b>b</b></p>\n", " ".repeat(n)),
        )
    };
    assert_eq!(at(1), at(41));
}

/* ── comments and layout ───────────────────────────────────────────────── */

/// A program, and the same program with comments and layout added.
const DRESSED: &[(&str, &str, &str)] = &[
    (
        "py",
        "def f(x):\n    return g(x, 1)\n",
        "# leading\ndef f( x ):  # why\n\n        # more\n        return g( x,   1 )  # end\n\n\n",
    ),
    (
        "rs",
        "fn f(x: u32) -> u32 { g(x, 1) }\n",
        "// leading\n/// a doc comment\nfn f( x : u32 ) -> u32 {\n    /* block\n       comment */\n    g( x,\n       1 ) // trailing\n}\n\n",
    ),
    (
        "ts",
        "function f(x: number): number { return g(x, 1); }\n",
        "// leading\n/** doc */\nfunction f( x : number ) : number {\n    /* block\n       comment */\n    return g( x,\n              1 ); // trailing\n}\n\n",
    ),
    (
        "html",
        "<div><p id=\"a\">t</p></div>\n",
        "<!-- leading -->\n<div>\n    <p   id=\"a\" >t</p>\n    <!-- more\n         lines -->\n</div>\n\n",
    ),
    (
        "bash",
        "f() { echo a; }\n",
        "# leading\nf() {\n    echo   a;   # why\n}\n\n",
    ),
    ("zsh", "f() { echo a; }\n", "# leading\nf() {\n    echo   a;   # why\n}\n\n"),
    (
        "nix",
        "{ a = 1; b = [ 1 2 ]; }\n",
        "# leading\n{\n  a   =   1; /* block\n  comment */\n  b = [ 1\n        2 ];\n}\n\n",
    ),
    (
        "lean",
        "def f (n : Nat) : Nat := n + 1\n",
        "-- leading\n/- block\n   comment -/\ndef f ( n : Nat ) : Nat :=\n    n  +  1 -- trailing\n\n",
    ),
    (
        "sql",
        "SELECT a FROM t WHERE a = 1;\n",
        "-- leading\nSELECT a   /* block\n comment */\n  FROM t\n  WHERE a  =  1; -- trailing\n\n",
    ),
    (
        "c",
        "int f(int x) { return g(x, 1); }\n",
        "// leading\nint f( int x )\n{\n    /* block\n       comment */\n    return g( x,\n              1 ); // trailing\n}\n\n",
    ),
    (
        "cpp",
        "int f(int x) { return g(x, 1); }\n",
        "// leading\nint f( int x )\n{\n    /* block\n       comment */\n    return g( x,\n              1 ); // trailing\n}\n\n",
    ),
    (
        "wgsl",
        "fn f(x: u32) -> u32 { return g(x, 1); }\n",
        "// leading\nfn f( x : u32 ) -> u32 {\n    return g( x,\n              1 ); // trailing\n}\n\n",
    ),
];

#[test]
fn comments_and_layout_are_free() {
    for (lang, bare, dressed) in DRESSED {
        for options in [INDEX, SPELLED] {
            assert_eq!(
                measure(lang, bare, &options),
                measure(lang, dressed, &options),
                "{lang}: comments or layout changed the size"
            );
        }
    }
}

/// A comment cannot grow into something that costs nothing and is read: code
/// commented out is as free as any comment, whatever it holds.
#[test]
fn a_comment_of_any_length_is_free() {
    for (lang, open, close) in [
        ("py", "# ", ""),
        ("rs", "// ", ""),
        ("rs", "/* ", " */"),
        ("rs", "/// ", ""),
        ("ts", "// ", ""),
        ("ts", "/* ", " */"),
        ("html", "<!-- ", " -->"),
        ("bash", "# ", ""),
        ("zsh", "# ", ""),
        ("nix", "# ", ""),
        ("lean", "-- ", ""),
        ("lean", "/- ", " -/"),
        ("sql", "-- ", ""),
        ("sql", "/* ", " */"),
        ("c", "// ", ""),
        ("cpp", "/* ", " */"),
        ("wgsl", "// ", ""),
    ] {
        let code = DRESSED.iter().find(|(l, ..)| l == &lang).unwrap().1;
        let with = |body: &str| bits(lang, &format!("{open}{body}{close}\n{code}"));
        assert_eq!(with("x"), bits(lang, code), "{lang}: {open:?}");
        assert_eq!(
            with("x"),
            with(&"f(1) + \"data\" ".repeat(20)),
            "{lang}: {open:?}"
        );
    }
}

/// …but Quilt code inside a comment is not a comment. A term can hold an
/// unquote where a comment's text is, and that unquote runs.
#[test]
fn a_splice_inside_a_comment_is_charged() {
    let comment = |child: Option<Arc<QTerm>>| {
        let comment = match child {
            Some(child) => tb("comment").w("# ").c(&child).b(),
            None => tb("comment").w("# ").b(),
        };
        let body = tb("module").c(&comment).b();
        qb("block", 1, "py").w("py↖").c(&body).w("↗").b()
    };
    let splice = ub("comment", 1, "py")
        .w("↙")
        .c(&leaf("identifier", "secret"))
        .w("↘")
        .b();
    let plain = of_term(&comment(None), "rs", &INDEX).unwrap();
    let spliced = of_term(&comment(Some(splice)), "rs", &INDEX).unwrap();
    assert_eq!(plain.name_occurrences, 0);
    assert_eq!(spliced.name_occurrences, 1);
    assert_eq!(spliced.nodes, plain.nodes + 2, "the unquote and its name");
    assert!(spliced.bits > plain.bits);
}

/// A fixed token is free because its text is its kind. Text that merely
/// looks like one is not: the keyword `def` costs a node, the string "def"
/// costs a node and three bytes.
#[test]
fn text_that_looks_like_a_token_is_still_text() {
    let s = measure("py", "s = \"def\"\n", &INDEX);
    assert_eq!(s.literal_bytes, 1 + 3 + 1, "both quotes and the contents");
    // Nor is text spelled as the name of its own kind: only a token the
    // grammar has under that spelling is fixed.
    for (lang, src, kind) in [
        ("py", "s = \"string_content\"\n", "string_content"),
        (
            "rs",
            "const S: &str = \"string_content\";\n",
            "string_content",
        ),
        ("ts", "const s = \"string_fragment\";\n", "string_fragment"),
        ("bash", "echo word\n", "word"),
    ] {
        let s = measure(lang, src, &INDEX);
        assert!(s.literal_bytes >= kind.len() as u64, "{lang}: {s:?}");
    }
}

/* ── literals ──────────────────────────────────────────────────────────── */

#[test]
fn a_longer_literal_costs_eight_bits_a_byte() {
    for (lang, short, long, added) in [
        ("py", "x = 'ab'\n", "x = 'abcdefgh'\n", 6),
        ("py", "x = 12\n", "x = 1234567\n", 5),
        ("py", "x = 'é'\n", "x = 'éé'\n", 2),
        (
            "rs",
            "const X: &str = \"ab\";\n",
            "const X: &str = \"abcdefgh\";\n",
            6,
        ),
        ("rs", "const X: u64 = 12;\n", "const X: u64 = 1234567;\n", 5),
        ("ts", "const x = \"ab\";\n", "const x = \"abcdefgh\";\n", 6),
        ("ts", "const x = 12;\n", "const x = 1234567;\n", 5),
    ] {
        let (short, long) = (measure(lang, short, &INDEX), measure(lang, long, &INDEX));
        assert_eq!(long.bits, short.bits + 8 * added, "{lang}");
        assert_eq!(long.literal_bytes, short.literal_bytes + added, "{lang}");
        assert_eq!(long.nodes, short.nodes, "{lang}");
    }
}

/// The point of charging literals: a table of data is not one cheap node.
#[test]
fn a_big_literal_is_not_one_cheap_node() {
    let data = "0123456789abcdef".repeat(64);
    let small = bits("py", "x = 'a'\n");
    let big = bits("py", &format!("x = '{data}'\n"));
    assert_eq!(big - small, 8 * (1024 - 1));
}

/* ── metaprograms ──────────────────────────────────────────────────────── */

/// A generator is charged for the generator: a quote that makes a hundred
/// items is far smaller than the hundred items written out.
#[test]
fn a_generator_is_smaller_than_what_it_generates() {
    let generator = "fn main() {\n    for i in 0..100u32 {\n        let item = ↖pub const ↙name(i)↘: u32 = ↙i.↑↘ * 3 + 1;↗;\n        println!(\"{}\", item.coparse());\n    }\n}\n";
    let expansion = (0..100)
        .map(|i| format!("pub const ITEM_{i}: u32 = {i} * 3 + 1;"))
        .collect::<Vec<_>>()
        .join("\n");
    let generator = measure("rs", generator, &INDEX);
    let expansion = measure("rs", &expansion, &INDEX);
    assert!(
        generator.bits * 10 < expansion.bits,
        "generator {} bits, expansion {} bits",
        generator.bits,
        expansion.bits
    );
}

/// A quote is one node where it is written, and its contents are measured in
/// their own language: the same Python costs the same inside a Rust quote
/// (less what the first names of a file save) as it does alone.
#[test]
fn a_quote_is_measured_in_its_own_language() {
    let python = "def f():\n    return [1, 2, 3]\n";
    let alone = measure("py", python, &INDEX);
    let empty = of_source("fn main() {\n    let p = 1;\n}\n", &["rs"], &INDEX).unwrap();
    let quoting = of_source(
        "fn main() {\n    let p = py↖\n        def f():\n            return [1, 2, 3]\n    ↗;\n}\n",
        &["rs"],
        &INDEX,
    )
    .unwrap();
    // The quote replaces the `1`: one node for one node, a byte of literal
    // less, and the Python inside at Python's price.
    assert_eq!(quoting.nodes, empty.nodes + alone.nodes);
    assert_eq!(
        quoting.literal_bytes + 1,
        empty.literal_bytes + alone.literal_bytes + "py".len() as u64
    );
    assert_eq!(
        quoting.structure_bits,
        empty.structure_bits + alone.structure_bits
    );
    // The chain's default language is the same quote without its annotation,
    // which is two bytes the author did not write.
    let chained = of_source(
        "fn main() {\n    let p = ↖\n        def f():\n            return [1, 2, 3]\n    ↗;\n}\n",
        &["rs", "py"],
        &INDEX,
    )
    .unwrap();
    assert_eq!(chained.bits + 16, quoting.bits);
    assert_eq!(chained.nodes, quoting.nodes);
}

/// An unquote's contents are in the language around the quote, not the
/// quote's: here Rust inside Python inside Rust.
#[test]
fn an_unquote_goes_back_to_the_language_outside() {
    let src = "fn main() {\n    let p = py↖f(↙g::<u8>(1)↘)↗;\n}\n";
    // Rust has more kinds of node than Python, so its nodes cost more, and
    // the structure says which language each part was measured in.
    let node = |lang: &str, src: &str| {
        let s = measure(lang, src, &INDEX);
        s.structure_bits / s.nodes
    };
    let (rust_node, python_node) = (node("rs", "fn f() { 1 }\n"), node("py", "f(1)\n"));
    assert!(rust_node > python_node);
    let whole = of_source(src, &["rs"], &INDEX).unwrap();
    let outer = measure("rs", "fn main() {\n    let p = 1;\n}\n", &INDEX);
    let call = measure("py", "f(1)\n", &INDEX);
    let inner = measure("rs", "fn f() { g::<u8>(1) }\n", &INDEX);
    let body = measure("rs", "fn f() { 1 }\n", &INDEX);
    // The quote stands where the outer `1` did and the unquote where the
    // Python `1` did, node for node; what is new is the Rust call.
    assert_eq!(
        whole.structure_bits,
        outer.structure_bits
            + call.structure_bits
            + (inner.structure_bits - body.structure_bits)
            + rust_node
    );
}

/// Plain source is the same program as the Quilt source that spells it, and
/// a glyph in it is text: in Quilt source it must be escaped to be that.
#[test]
fn plain_source_has_no_quilt_in_it() {
    for (lang, bare, dressed) in DRESSED {
        for src in [bare, dressed] {
            assert_eq!(
                of_plain_source(src, lang, &INDEX).unwrap(),
                measure(lang, src, &INDEX),
                "{lang}"
            );
        }
    }
    let text = "↖x↗ ↑ ← ↙y↘";
    let plain = of_plain_source(&format!("s = '{text}'\n"), "py", &INDEX).unwrap();
    assert_eq!(plain.literal_bytes, 2 + text.len() as u64);
    assert_eq!(plain.name_occurrences, 1);
    assert!(of_plain_source("def f(:\n", "py", &INDEX).is_err());
    assert!(of_plain_source("x\n", "nosuchlanguage", &INDEX).is_err());
}

/* ── determinism, monotonicity, errors ─────────────────────────────────── */

#[test]
fn the_same_source_has_the_same_size() {
    for (lang, bare, dressed) in DRESSED {
        for src in [bare, dressed] {
            assert_eq!(measure(lang, src, &INDEX), measure(lang, src, &INDEX));
            assert_eq!(measure(lang, src, &SPELLED), measure(lang, src, &SPELLED));
        }
    }
}

#[test]
fn one_more_statement_is_strictly_bigger() {
    for (lang, program, more) in [
        ("py", "x = 1\ny = x\n", "print(x)\n"),
        ("py", "x = 1\ny = x\n", "x\n"),
        ("py", "x = 1\ny = x\n", "pass\n"),
        ("rs", "fn f() {}\nfn g() {}\n", "fn h() {}\n"),
        ("ts", "let x = 1;\nlet y = x;\n", "x;\n"),
        ("ts", "let x = 1;\nlet y = x;\n", ";\n"),
        ("bash", "a=1\nb=2\n", "true\n"),
        ("c", "int a;\nint b;\n", "int c;\n"),
        ("sql", "SELECT 1;\nSELECT 2;\n", "SELECT 3;\n"),
    ] {
        for options in [INDEX, SPELLED] {
            let (small, big) = (
                measure(lang, program, &options),
                measure(lang, &format!("{program}{more}"), &options),
            );
            assert!(big.bits > small.bits, "{lang}: adding {more:?}");
            assert!(big.nodes > small.nodes, "{lang}: adding {more:?}");
        }
    }
}

#[test]
fn source_that_does_not_parse_is_an_error() {
    assert!(of_source("def f(:\n", &["py"], &INDEX).is_err());
    assert!(of_source("fn f( {", &["rs"], &INDEX).is_err());
    assert!(of_source("x = 1\n", &["nosuchlanguage"], &INDEX).is_err());
    assert!(of_source("x = 1\n", &[], &INDEX).is_err());
    // An unquote with no quote around it has no language.
    assert!(of_source("x = ↙y↘\n", &["py"], &INDEX).is_err());
}

/// Every language the registry has can be measured, under each of its names.
#[test]
fn every_registered_language_has_a_size() {
    for lang in [
        "bash",
        "c",
        "h",
        "cpp",
        "cxx",
        "cc",
        "hpp",
        "html",
        "lean",
        "lean4",
        "nix",
        "python",
        "py",
        "rust",
        "rs",
        "sql",
        "mysql",
        "mariadb",
        "text",
        "txt",
        "typescript",
        "ts",
        "wgsl",
        "zsh",
    ] {
        let term = leaf("identifier", "x");
        let size = of_term(&term, lang, &INDEX).unwrap_or_else(|e| panic!("{lang}: {e:?}"));
        assert_eq!(size.nodes, 1, "{lang}");
    }
}
