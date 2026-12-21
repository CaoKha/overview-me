//! The line that Read order sends a reader to for each stop.

use std::collections::HashMap;

use crate::facts::to_u32;
use crate::highlight;
use crate::map::Node;
use crate::symbols::{self, Symbol};

/// Syntax nodes that are not the code a stop is about: comments, package lines, imports and
/// attributes.
const ASIDES: &[&str] = &[
    "comment",
    "line_comment",
    "block_comment",
    "html_comment",
    "hash_bang_line",
    "package_clause",
    "package_declaration",
    "use_declaration",
    "extern_crate_declaration",
    "import_statement",
    "import_from_statement",
    "future_import_statement",
    "import_declaration",
    "attribute_item",
    "inner_attribute_item",
    "decorator",
    "annotation",
    "marker_annotation",
];

/// What a file declares and where its code is.
pub struct Source {
    symbols: Vec<Symbol>,
    /// Lines that hold more than blanks, punctuation and `ASIDES`.
    code_lines: Vec<u32>,
}

impl Source {
    pub fn parse(path: &str, text: &str) -> Self {
        let parsed = symbols::parse(path, text).ok().flatten();
        Self {
            symbols: parsed.map(|parsed| parsed.symbols).unwrap_or_default(),
            code_lines: code_lines(path, text),
        }
    }
}

/// The file and line to open for `node`: where one of its sites declares its symbol, else the
/// first line of code in its main site, else the start of that site. `None` without sites.
pub fn stop_line<'n>(node: &'n Node, sources: &HashMap<&str, Source>) -> Option<(&'n str, u32)> {
    let main = node.sites.first()?;
    Some(declaration(node, sources).unwrap_or_else(|| {
        let line = sources.get(main.file.as_str()).and_then(|source| {
            let mut lines = source.code_lines.iter().copied();
            lines.find(|line| (main.start..=main.end).contains(line))
        });
        (&main.file, line.unwrap_or(main.start))
    }))
}

/// The declaration that fits the node's symbol best among those its sites touch, if a site holds
/// its line. A change inside a body has none: its declaration is above the site. Past the main
/// site only the full name fits: a shorter or longer one there is often another symbol.
fn declaration<'n>(node: &'n Node, sources: &HashMap<&str, Source>) -> Option<(&'n str, u32)> {
    let wanted = &without_generics(&node.symbol);
    let (_, i, line) = node
        .sites
        .iter()
        .enumerate()
        .filter_map(|(i, site)| Some((i, site, sources.get(site.file.as_str())?)))
        .flat_map(|(i, site, source)| {
            source.symbols.iter().filter_map(move |symbol| {
                let line = to_u32(symbol.line?);
                if to_u32(symbol.end) < site.start || site.end < to_u32(symbol.start) {
                    return None;
                }
                let extra = extra_qualifiers(&without_generics(&symbol.name), wanted, source)?;
                (extra == 0 || i == 0).then_some((extra, i, line))
            })
        })
        .min()?;
    let file = node.sites[i].file.as_str();
    node.sites
        .iter()
        .any(|site| site.file == file && (site.start..=site.end).contains(&line))
        .then_some((file, line))
}

/// How many qualifiers `name` and `wanted` differ by, or `None` when they name different things:
/// `S::go` is 1 from `go` and from `api::S.go`, and does not match `T::go`. A bare `go` is not
/// `S::go` in a file that declares `S`.
fn extra_qualifiers(name: &str, wanted: &str, source: &Source) -> Option<usize> {
    let name: Vec<&str> = segments(name).collect();
    let wanted: Vec<&str> = segments(wanted).collect();
    let shared = name.len().min(wanted.len());
    let declared = |container: &&str| source.symbols.iter().any(|s| s.ident == *container);
    if shared == 0
        || name[..shared] != wanted[..shared]
        || wanted.get(name.len()).is_some_and(declared)
    {
        return None;
    }
    Some(name.len().abs_diff(wanted.len()))
}

/// The parts of a qualified name, last first. Go writes a method as `(*T).Load`.
fn segments(name: &str) -> impl Iterator<Item = &str> {
    name.rsplit(['.', ':', '/'])
        .map(|segment| segment.trim_matches(['(', ')', '*', ' ']))
        .filter(|segment| !segment.is_empty())
}

/// Drops type parameters: `<T>`, and `[T]` in Go.
fn without_generics(name: &str) -> String {
    let mut depth = 0_usize;
    name.chars()
        .filter(|&c| {
            match c {
                '<' | '[' => depth += 1,
                '>' | ']' => {
                    depth = depth.saturating_sub(1);
                    return false;
                }
                _ => {}
            }
            depth == 0
        })
        .collect()
}

/// Whether `line` is more than blanks and punctuation.
pub(crate) fn has_name(line: &str) -> bool {
    line.chars().any(char::is_alphanumeric)
}

fn code_lines(path: &str, text: &str) -> Vec<u32> {
    let mut code = text.as_bytes().to_vec();
    if let Some(tree) =
        highlight::language(path).and_then(|language| symbols::tree(&language, text).ok())
    {
        symbols::walk(tree.root_node(), &mut |n| {
            if ASIDES.contains(&n.kind()) {
                for byte in &mut code[n.byte_range()] {
                    if *byte != b'\n' {
                        *byte = b' ';
                    }
                }
            }
        });
    }
    String::from_utf8_lossy(&code)
        .lines()
        .zip(1..)
        .filter(|(code, _)| has_name(code))
        .map(|(_, line)| line)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::Site;

    /// The line `stop_line` picks for `symbol`, where `sites` are `(file, start, end)` in `files`.
    fn picked(symbol: &str, sites: &[(&str, u32, u32)], files: &[(&str, &str)]) -> String {
        let node = Node {
            symbol: symbol.into(),
            sites: sites
                .iter()
                .map(|&(file, start, end)| Site {
                    file: file.into(),
                    start,
                    end,
                })
                .collect(),
            ..Node::default()
        };
        let sources = files
            .iter()
            .map(|&(file, text)| (file, Source::parse(file, text)))
            .collect();
        let (file, line) = stop_line(&node, &sources).expect("a node with sites");
        format!("{file}:{line}")
    }

    #[test]
    fn the_declaration_wins_in_any_site() {
        let import = ("x.rs", "use std::fmt;\n");
        let body = ("y.rs", "fn c() {\n    1;\n}\n");
        let sites = [("x.rs", 1, 1), ("y.rs", 1, 3)];
        assert_eq!(picked("c", &sites, &[import, body]), "y.rs:1");
    }

    #[test]
    fn the_declaration_is_the_line_of_the_name() {
        let python = "import functools\n\n@functools.cache\ndef d():\n    return 1\n";
        assert_eq!(
            picked("d", &[("z.py", 1, 5)], &[("z.py", python)]),
            "z.py:4"
        );
        let ts = "@Injectable()\nexport class Api {\n  @Get()\n  list() {}\n}\n";
        assert_eq!(picked("Api", &[("a.ts", 1, 5)], &[("a.ts", ts)]), "a.ts:2");
        assert_eq!(
            picked("Api.list", &[("a.ts", 1, 5)], &[("a.ts", ts)]),
            "a.ts:4"
        );
    }

    #[test]
    fn qualifiers_pick_between_declarations_of_the_same_name() {
        let rust = "impl<T> A<T> {\n    fn new() {}\n}\nimpl B {\n    fn new() {}\n}\nstruct B;\n";
        for (symbol, want) in [
            ("A::new", 2),
            ("B::new", 5),
            ("app/db::B::new", 5),
            ("B.new", 5),
            ("new", 2),
            ("B", 7),
            // No declaration: the first line of code.
            ("C::new", 1),
        ] {
            let got = picked(symbol, &[("lib.rs", 1, 7)], &[("lib.rs", rust)]);
            assert_eq!(got, format!("lib.rs:{want}"), "{symbol}");
        }
    }

    #[test]
    fn the_name_with_the_same_qualifiers_wins() {
        let ts = "class Api {\n  list() {}\n}\nfunction list() {}\n";
        assert_eq!(picked("list", &[("a.ts", 1, 4)], &[("a.ts", ts)]), "a.ts:4");
        assert_eq!(
            picked("Api.list", &[("a.ts", 1, 4)], &[("a.ts", ts)]),
            "a.ts:2"
        );
        let go = "package a\n\nfunc (t *T) Load() {}\n";
        for symbol in ["(*T).Load", "(*T[K]).Load", "T.Load", "Load"] {
            assert_eq!(picked(symbol, &[("a.go", 1, 3)], &[("a.go", go)]), "a.go:3");
        }
    }

    #[test]
    fn a_namesake_does_not_stand_in_for_a_declaration_the_parser_misses() {
        let class = "class A {\n  handle = () => {}\n}\nfunction handle() {}\n";
        let other = "function handle() {}\nclass Q {\n  b() {}\n}\n";
        let two = "let a = 1,\n  b = 2\n";
        let files = [("a.ts", class), ("b.ts", other), ("c.ts", two)];
        for (symbol, sites, want) in [
            ("A.handle", [("a.ts", 2, 2), ("b.ts", 1, 1)], "a.ts:2"),
            ("A.handle", [("a.ts", 2, 2), ("a.ts", 4, 4)], "a.ts:2"),
            ("A.handle", [("a.ts", 2, 4), ("b.ts", 1, 1)], "a.ts:2"),
            ("b", [("c.ts", 2, 2), ("b.ts", 3, 3)], "c.ts:2"),
        ] {
            assert_eq!(picked(symbol, &sites, &files), want, "{symbol} {sites:?}");
        }
    }

    #[test]
    fn a_module_stop_cites_its_code_not_the_mod_line() {
        let files = [("a.rs", "//! A.\n\nfn b() {}\n"), ("main.rs", "mod a;\n")];
        let sites = [("a.rs", 1, 3), ("main.rs", 1, 1)];
        assert_eq!(picked("a", &sites, &files), "a.rs:3");
    }

    #[test]
    fn a_body_change_wins_over_the_same_name_in_another_site() {
        let api = "impl Api {\n    fn list() {\n        1;\n    }\n}\n";
        let files = [("a.rs", api), ("z.rs", "fn list() {}\n")];
        let sites = [("a.rs", 3, 3), ("z.rs", 1, 1)];
        for symbol in ["Api::list", "api::Api::list"] {
            assert_eq!(picked(symbol, &sites, &files), "a.rs:3", "{symbol}");
        }
        // The declaration may be in a later site of the same file.
        let sites = [("a.rs", 3, 3), ("a.rs", 2, 2)];
        assert_eq!(picked("Api::list", &sites, &files), "a.rs:2");
    }

    #[test]
    fn a_body_change_cites_the_change_not_the_declaration_outside_the_site() {
        let rust = "fn c() {\n    0;\n    // Why.\n    1;\n}\n";
        assert_eq!(picked("c", &[("y.rs", 3, 4)], &[("y.rs", rust)]), "y.rs:4");
    }

    #[test]
    fn without_a_declaration_the_first_line_of_code_wins() {
        for (file, text, want) in [
            (
                "a.rs",
                "\n/* a\n b */\nuse a::{\n    b,\n};\n#[test]\n}\nx(); // c\n",
                9,
            ),
            ("a.py", "# a\nfrom a import (\n    b,\n)\n@c\nx()\n", 6),
            ("a.ts", "// a\nimport {\n  b,\n} from 'b'\n\nx()\n", 6),
            ("a.go", "package a\n\nimport (\n\t\"b\"\n)\nvar x = 1\n", 6),
            (
                "A.java",
                "/** a */\npackage a;\nimport a.B;\n@C(1)\n@D\nclass X {}\n",
                6,
            ),
            ("a.yaml", "# a\n---\nx: 1 # b\n", 3),
            ("a.toml", "# a\n\nx = 1\n", 3),
            ("a.sh", "#!/bin/sh\n# a\nx\n", 3),
            ("a.css", "\n}\n#x {}\n", 3),
        ] {
            assert_eq!(
                picked("other", &[(file, 1, 9)], &[(file, text)]),
                format!("{file}:{want}")
            );
        }
    }

    #[test]
    fn a_site_without_code_cites_its_start() {
        let rust = "fn a() {}\n\n// Why.\n}\nfn b() {}\n";
        assert_eq!(picked("x", &[("a.rs", 2, 4)], &[("a.rs", rust)]), "a.rs:2");
        assert_eq!(picked("x", &[("gone.rs", 2, 4)], &[]), "gone.rs:2");
    }
}
