//! The line that Read order sends a reader to for each stop.

use std::cmp::Reverse;
use std::collections::HashMap;

use crate::facts::to_u32;
use crate::highlight;
use crate::map::Node;
use crate::symbols::{self, Symbol};

/// Syntax nodes that are not the code a stop is about: comments, imports and attributes.
const ASIDES: &[&str] = &[
    "comment",
    "line_comment",
    "block_comment",
    "html_comment",
    "hash_bang_line",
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

fn declaration<'n>(node: &'n Node, sources: &HashMap<&str, Source>) -> Option<(&'n str, u32)> {
    let wanted = &without_generics(&node.symbol);
    node.sites
        .iter()
        .enumerate()
        .filter_map(|(i, site)| Some((i, site, sources.get(site.file.as_str())?)))
        .flat_map(|(i, site, source)| {
            source.symbols.iter().filter_map(move |symbol| {
                let line = to_u32(symbol.line?);
                if !(site.start..=site.end).contains(&line) {
                    return None;
                }
                let shared = shared_segments(&without_generics(&symbol.name), wanted)?;
                Some((Reverse(shared), i, line))
            })
        })
        .min()
        .map(|(_, i, line)| (node.sites[i].file.as_str(), line))
}

/// How many trailing segments two names share, when one is the other with more qualifiers:
/// `S::go` matches `go` and `api::S.go`, not `T::go`.
fn shared_segments(a: &str, b: &str) -> Option<usize> {
    segments(a)
        .zip(segments(b))
        .try_fold(0, |shared, (a, b)| (a == b).then_some(shared + 1))
        .filter(|&shared| shared > 0)
}

/// The parts of a qualified name, last first.
fn segments(name: &str) -> impl Iterator<Item = &str> {
    name.rsplit(['.', ':', '/'])
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
}

fn without_generics(name: &str) -> String {
    let mut depth = 0_usize;
    name.chars()
        .filter(|&c| {
            match c {
                '<' => depth += 1,
                '>' => {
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
            ("a.go", "// a\nimport (\n\t\"b\"\n)\n\nvar x = 1\n", 6),
            ("A.java", "/** a */\nimport a.B;\n@C\nclass X {}\n", 4),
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
