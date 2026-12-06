//! Declarations, imports and identifiers of a source file, from tree-sitter.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use tree_sitter::{Language, Node, Parser};

/// A declaration that can enclose a hunk. Lines are 1-based and inclusive.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Symbol {
    /// Display name, qualified by its container (`Class.method`, `Type::method`).
    pub name: String,
    /// The bare identifier, for name matching.
    pub ident: String,
    pub kind: &'static str,
    pub start: usize,
    pub end: usize,
    pub exported: bool,
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub symbols: Vec<Symbol>,
    /// Line ranges of inline test modules (`mod tests`); hunks there are tests.
    pub test_ranges: Vec<(usize, usize)>,
    /// Names brought in by `import` / `use`, including names accessed through them.
    pub imports: HashSet<String>,
    /// Every identifier with its line and role.
    pub identifiers: Vec<Ident>,
    /// Local variable and parameter bindings with end-exclusive byte ranges for their scope.
    /// Top-level bindings are not locals.
    pub locals: Vec<(String, usize, usize)>,
    /// Where each imported name comes from, by local name (TypeScript and JavaScript).
    pub import_from: HashMap<String, Import>,
    /// `export … from` statements (TypeScript and JavaScript).
    pub reexports: Vec<ReExport>,
    /// Test declarations: `test(`/`it(`/`describe(` calls, or `#[test]` functions.
    pub tests: Vec<TestDecl>,
    /// Comment nodes as (start row, start byte, end row, end byte), 0-based, end exclusive.
    /// In document order and non-overlapping: collection skips children of each comment.
    pub comments: Vec<(usize, usize, usize, usize)>,
}

/// An identifier in the code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ident {
    pub name: String,
    pub line: usize,
    pub byte: usize,
    pub role: Role,
}

/// How an identifier is used, which decides whether it can name a top-level symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Role {
    /// A name on its own: `f` in `f(x)` or `{ f }`.
    Name,
    /// The property of a member access, with the object when it is a plain name (`referral`
    /// for `referral.table`), or empty (`this.x`, `a.b.c`).
    Member(String),
    /// A key, field, method or attribute name: `get` in `{ get: h }`. Never a reference.
    Key,
    /// A name in a type annotation: `Thing` in `x: Thing`. A reference, but not a call.
    Type,
    /// A name read through an imported Go package: `Helper` in `util.Helper`.
    Package,
}

/// One imported name: `import { name as local } from 'module'`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Import {
    /// The module specifier as written: `./schema.js`, `@scope/pkg/sub`.
    pub module: String,
    /// The name in that module: `Some("default")` for a default import, `None` for `* as ns`.
    pub name: Option<String>,
}

/// One `export … from 'module'` statement entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReExport {
    /// The name this file exports; `None` for `export * from`.
    pub exported: Option<String>,
    /// The name in `module`; `None` for `export *` and `export * as ns`.
    pub name: Option<String>,
    pub module: String,
}

/// A test declaration: its name and the line of `test(` or `#[test]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestDecl {
    pub name: String,
    pub line: usize,
}

impl Parsed {
    /// The innermost symbol that contains `line`.
    pub fn symbol_at(&self, line: usize) -> Option<&Symbol> {
        symbol_at(&self.symbols, line)
    }

    /// Whether a line (1-based) holds only comment text: every non-blank byte lies inside a
    /// comment node. Blank lines count as comment-only.
    pub fn is_comment_line(&self, line: usize, text: &str) -> bool {
        let row = line.saturating_sub(1);
        let covered = |col: usize| {
            let point = (row, col);
            let next = self
                .comments
                .partition_point(|&(_, _, er, ec)| (er, ec) <= point);
            self.comments
                .get(next)
                .is_some_and(|&(sr, sc, _, _)| (sr, sc) <= point)
        };
        // Every non-blank byte must be comment text: `/* a */ run() /* b */` is code.
        text.char_indices()
            .filter(|(_, c)| !c.is_whitespace())
            .all(|(i, _)| covered(i))
    }

    /// Whether `r` names a local variable or parameter, not a top-level or imported name.
    pub fn shadowed(&self, r: &Ident) -> bool {
        r.role == Role::Name
            && self
                .locals
                .iter()
                .any(|(name, a, b)| *name == r.name && *a <= r.byte && r.byte < *b)
    }

    pub fn in_tests(&self, line: usize) -> bool {
        self.test_ranges
            .iter()
            .any(|&(a, b)| a <= line && line <= b)
    }
}

pub(crate) fn symbol_at<'a>(
    symbols: impl IntoIterator<Item = &'a Symbol>,
    line: usize,
) -> Option<&'a Symbol> {
    symbols
        .into_iter()
        .filter(|s| s.start <= line && line <= s.end)
        .min_by_key(|s| s.end - s.start)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Lang {
    TypeScript,
    Tsx,
    Rust,
    Python,
    Go,
}

const CODE_GLOBS: &[(&str, Lang)] = &[
    ("*.ts", Lang::TypeScript),
    ("*.mts", Lang::TypeScript),
    ("*.cts", Lang::TypeScript),
    ("*.js", Lang::Tsx),
    ("*.mjs", Lang::Tsx),
    ("*.cjs", Lang::Tsx),
    ("*.tsx", Lang::Tsx),
    ("*.jsx", Lang::Tsx),
    ("*.rs", Lang::Rust),
    ("*.py", Lang::Python),
    ("*.pyi", Lang::Python),
    ("*.go", Lang::Go),
];

pub(crate) fn code_globs<'a>() -> impl Iterator<Item = &'a str> {
    CODE_GLOBS.iter().map(|&(glob, _)| glob)
}

impl Lang {
    pub(crate) fn of(path: &str) -> Option<Self> {
        let ext = path.rsplit_once('.').map(|(_, e)| e)?;
        CODE_GLOBS
            .iter()
            .find_map(|&(glob, lang)| (glob.strip_prefix("*.") == Some(ext)).then_some(lang))
    }

    pub(crate) fn language(self) -> Language {
        match self {
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
        }
    }

    /// Whether `path` is a file whose tests the language's runner collects: pytest reads
    /// `test_*.py` and `*_test.py`, `go test` reads `*_test.go`. Other languages mark tests in code.
    fn collects_tests(self, path: &str) -> bool {
        let file = file_name(path);
        let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
        match self {
            Self::Python => stem.starts_with("test_") || stem.ends_with("_test"),
            Self::Go => stem.ends_with("_test"),
            _ => true,
        }
    }

    fn separator(self) -> &'static str {
        if self == Self::Rust { "::" } else { "." }
    }
}

/// Whether an ordinary source file can hold inline test modules.
pub(crate) fn holds_inline_tests(path: &str) -> bool {
    Lang::of(path) == Some(Lang::Rust)
}

/// Whether `path` is in a language this tool can parse.
pub fn is_code(path: &str) -> bool {
    Lang::of(path).is_some()
}

/// Whether imports in `path` are recorded with their module (TypeScript and JavaScript).
pub fn tracks_imports(path: &str) -> bool {
    matches!(Lang::of(path), Some(Lang::TypeScript | Lang::Tsx))
}

/// Two Go files in one directory share a package: they use each other's names without imports.
pub fn same_go_package(a: &str, b: &str) -> bool {
    Lang::of(a) == Some(Lang::Go) && Lang::of(b) == Some(Lang::Go) && dir(a) == dir(b)
}

pub(crate) fn dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// The last segment of a `/` path.
pub(crate) fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, f)| f)
}

/// Parses `source`; `None` for languages without a grammar here (they map to whole-file nodes).
///
/// # Errors
/// When the grammar cannot be loaded or tree-sitter returns no tree.
pub fn parse(path: &str, source: &str) -> Result<Option<Parsed>> {
    let Some(lang) = Lang::of(path) else {
        return Ok(None);
    };
    let mut parser = Parser::new();
    parser
        .set_language(&lang.language())
        .context("loading tree-sitter grammar")?;
    let tree = parser
        .parse(source, None)
        .with_context(|| format!("parsing {path}"))?;
    let src = source.as_bytes();
    let mut parsed = Parsed::default();
    collect_symbols(lang, tree.root_node(), src, "", &mut parsed);
    collect_identifiers(lang, tree.root_node(), src, false, &mut parsed);
    if matches!(lang, Lang::TypeScript | Lang::Tsx) {
        collect_module_links(tree.root_node(), src, &mut parsed);
    }
    if lang == Lang::Go {
        collect_go_package_refs(tree.root_node(), src, &mut parsed);
    } else {
        collect_qualified_refs(lang, tree.root_node(), src, &mut parsed.imports);
    }
    if lang.collects_tests(path) {
        collect_tests(lang, tree.root_node(), src, &mut parsed.tests);
    }
    collect_comments(lang, tree.root_node(), &mut parsed.comments);
    Ok(Some(parsed))
}

fn text(node: Node<'_>, src: &[u8]) -> String {
    node.utf8_text(src).unwrap_or_default().to_owned()
}

fn line(row: usize) -> usize {
    row + 1
}

/// A declaration's (name, kind, body to descend into).
fn declaration<'t>(
    lang: Lang,
    node: Node<'t>,
    src: &[u8],
) -> Option<(String, &'static str, Option<Node<'t>>)> {
    let name = |field: &str| node.child_by_field_name(field).map(|n| text(n, src));
    let body = node.child_by_field_name("body");
    let found = match (lang, node.kind()) {
        (Lang::Rust, "function_item" | "function_signature_item") => (name("name")?, "fn", None),
        (Lang::Rust, "struct_item" | "enum_item" | "union_item" | "type_item") => {
            (name("name")?, "type", None)
        }
        (Lang::Rust, "const_item" | "static_item") => (name("name")?, "const", None),
        (Lang::Rust, "macro_definition") => (name("name")?, "macro", None),
        (Lang::Rust, "trait_item") => (name("name")?, "trait", body),
        (Lang::Rust, "mod_item") => (name("name")?, "mod", body),
        (Lang::Rust, "impl_item") => (name("type")?, "impl", body),
        (Lang::Rust, _) => return None,
        (Lang::Python, "function_definition") => {
            let kind = if in_python_class(node) {
                "method"
            } else {
                "function"
            };
            (name("name")?, kind, None)
        }
        (Lang::Python, "class_definition") => (name("name")?, "class", body),
        (Lang::Python, "decorated_definition") => {
            return declaration(lang, node.child_by_field_name("definition")?, src);
        }
        (Lang::Python, "expression_statement") => {
            let assignment = node.named_child(0).filter(|n| n.kind() == "assignment")?;
            let target = assignment
                .child_by_field_name("left")
                .filter(|n| n.kind() == "identifier")?;
            (text(target, src), "const", None)
        }
        (Lang::Python, _) => return None,
        (Lang::Go, "function_declaration") => (name("name")?, "function", None),
        (Lang::Go, "method_declaration") => (name("name")?, "method", None),
        (Lang::Go, "type_declaration") => {
            let spec = first_go_spec(node, &["type_spec", "type_alias"])?;
            (text(spec.child_by_field_name("name")?, src), "type", None)
        }
        (Lang::Go, "const_declaration" | "var_declaration") => {
            let spec = first_go_spec(node, &["const_spec", "var_spec"])?;
            (text(spec.child_by_field_name("name")?, src), "const", None)
        }
        (Lang::Go, _) => return None,
        (_, "function_declaration" | "generator_function_declaration") => {
            (name("name")?, "function", None)
        }
        (_, "class_declaration" | "abstract_class_declaration") => (name("name")?, "class", body),
        (_, "interface_declaration" | "type_alias_declaration" | "enum_declaration") => {
            (name("name")?, "type", None)
        }
        (_, "method_definition") => (name("name")?, "method", None),
        (_, "function_expression" | "arrow_function" | "generator_function") => {
            ("default".to_owned(), "function", None)
        }
        (_, "class") => ("default".to_owned(), "class", body),
        (_, "internal_module" | "module") => (name("name")?, "mod", body),
        (_, "lexical_declaration" | "variable_declaration") => {
            let mut cursor = node.walk();
            let declarator = node
                .named_children(&mut cursor)
                .find(|c| c.kind() == "variable_declarator")?;
            (
                text(declarator.child_by_field_name("name")?, src),
                "const",
                None,
            )
        }
        _ => return None,
    };
    Some(found)
}

/// A `def` directly in a class body, decorated or not.
fn in_python_class(def: Node<'_>) -> bool {
    let mut parent = def.parent();
    if parent.is_some_and(|p| p.kind() == "decorated_definition") {
        parent = parent.and_then(|p| p.parent());
    }
    parent
        .filter(|b| b.kind() == "block")
        .and_then(|b| b.parent())
        .is_some_and(|c| c.kind() == "class_definition")
}

/// The first `kinds` child of a Go declaration, looking inside `( … )` spec lists.
fn first_go_spec<'t>(node: Node<'t>, kinds: &[&str]) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    let children: Vec<_> = node.named_children(&mut cursor).collect();
    children.into_iter().find_map(|c| {
        if kinds.contains(&c.kind()) {
            Some(c)
        } else if c.kind().ends_with("_spec_list") {
            first_go_spec(c, kinds)
        } else {
            None
        }
    })
}

/// The receiver type of a Go method: `T` for `func (t *T[K]) m()`.
fn go_receiver(method: Node<'_>, src: &[u8]) -> Option<String> {
    let receiver = method.child_by_field_name("receiver")?.named_child(0)?;
    let mut ty = receiver.child_by_field_name("type")?;
    loop {
        ty = match ty.kind() {
            "pointer_type" => ty.named_child(0)?,
            "generic_type" => ty.child_by_field_name("type")?,
            "type_identifier" => return Some(text(ty, src)),
            _ => return None,
        };
    }
}

fn walk<'t>(node: Node<'t>, visit: &mut impl FnMut(Node<'t>)) {
    visit(node);
    let mut cursor = node.walk();
    let children: Vec<_> = node.named_children(&mut cursor).collect();
    for child in children {
        walk(child, visit);
    }
}

/// Adds names accessed through imported qualifiers or explicit Rust module paths.
fn collect_qualified_refs(lang: Lang, root: Node<'_>, src: &[u8], imports: &mut HashSet<String>) {
    let imported = imports.clone();
    walk(root, &mut |n| {
        let (qualifier, name) = match (lang, n.kind()) {
            (Lang::Rust, "scoped_identifier" | "scoped_type_identifier") => ("path", "name"),
            (Lang::Python, "attribute") => ("object", "attribute"),
            (Lang::TypeScript | Lang::Tsx, "member_expression") => ("object", "property"),
            (Lang::TypeScript | Lang::Tsx, "nested_type_identifier") => ("module", "name"),
            _ => return,
        };
        let (Some(q), Some(name)) = (
            n.child_by_field_name(qualifier),
            n.child_by_field_name(name),
        ) else {
            return;
        };
        let qualifier = text(q, src);
        let in_scope = if lang == Lang::Rust {
            let last = qualifier.rsplit("::").next().unwrap_or_default().trim();
            let first = qualifier.split("::").next().unwrap_or_default().trim();
            imported.contains(last) || matches!(first, "crate" | "self" | "super")
        } else {
            q.kind() == "identifier" && imported.contains(&qualifier)
        };
        if in_scope {
            imports.insert(text(name, src));
        }
    });
}

/// Go calls another package's names as `pkg.Name`, and imports the package, not the name.
/// Adds each `Name` used through an imported package to `imports`, with the role `Package`.
fn collect_go_package_refs(root: Node<'_>, src: &[u8], out: &mut Parsed) {
    let mut packages = HashSet::new();
    walk(root, &mut |n| {
        if n.kind() != "import_spec" {
            return;
        }
        if let Some(alias) = n.child_by_field_name("name") {
            packages.insert(text(alias, src));
        } else if let Some(path) = n.child_by_field_name("path") {
            let path = text(path, src);
            let mut segments = path.trim_matches(['"', '`']).rsplit('/');
            let last = segments.next().unwrap_or_default();
            // `example.com/mod/v2` is package `mod`.
            let is_version = last.len() > 1
                && last.starts_with('v')
                && last[1..].bytes().all(|b| b.is_ascii_digit());
            let name = if is_version {
                segments.next().unwrap_or(last)
            } else {
                last
            };
            packages.insert(name.to_owned());
        }
    });
    walk(root, &mut |n| {
        let (package, name) = match n.kind() {
            "selector_expression" => ("operand", "field"),
            "qualified_type" => ("package", "name"),
            _ => return,
        };
        if let (Some(p), Some(m)) = (n.child_by_field_name(package), n.child_by_field_name(name))
            && packages.contains(&text(p, src))
            && !go_local_before(p, src)
        {
            out.imports.insert(text(m, src));
            if let Some(i) = out
                .identifiers
                .iter_mut()
                .find(|i| i.byte == m.start_byte())
            {
                i.role = Role::Package;
            }
        }
    });
}

fn go_local_before(name: Node<'_>, src: &[u8]) -> bool {
    let wanted = text(name, src);
    std::iter::successors(name.parent(), Node::parent)
        .filter(|f| {
            matches!(
                f.kind(),
                "function_declaration" | "method_declaration" | "func_literal"
            )
        })
        .any(|function| {
            let mut found = false;
            walk(function, &mut |n| {
                found |= n.kind() == "identifier"
                    && n.start_byte() < name.start_byte()
                    && text(n, src) == wanted
                    && n.parent().is_some_and(|b| {
                        matches!(
                            b.kind(),
                            "parameter_declaration"
                                | "variadic_parameter_declaration"
                                | "var_spec"
                                | "const_spec"
                        ) || (b.kind() == "expression_list"
                            && b.parent().is_some_and(|d| {
                                matches!(d.kind(), "short_var_declaration" | "range_clause")
                                    && d.child_by_field_name("left") == Some(b)
                            }))
                    });
            });
            found
        })
}

fn collect_symbols(lang: Lang, container: Node<'_>, src: &[u8], prefix: &str, out: &mut Parsed) {
    let mut cursor = container.walk();
    for child in container.named_children(&mut cursor) {
        let (decl, exported) = if child.kind() == "export_statement" {
            let anonymous = child
                .child_by_field_name("value")
                .map(|v| {
                    std::iter::successors(Some(v), |e| {
                        let mut cursor = e.walk();
                        (e.kind() == "parenthesized_expression")
                            .then(|| {
                                e.named_children(&mut cursor)
                                    .find(|c| !c.kind().ends_with("comment"))
                            })
                            .flatten()
                    })
                    .last()
                    .unwrap_or(v)
                })
                .filter(|v| {
                    matches!(
                        v.kind(),
                        "function_expression" | "arrow_function" | "generator_function" | "class"
                    )
                });
            match child.child_by_field_name("declaration").or(anonymous) {
                Some(d) => (d, true),
                None => continue,
            }
        } else if child.kind() == "expression_statement"
            && let Some(m) = child
                .named_child(0)
                .filter(|m| m.kind() == "internal_module")
        {
            (m, false)
        } else {
            let mut c = child.walk();
            let public = child
                .children(&mut c)
                .any(|n| n.kind() == "visibility_modifier");
            (child, public)
        };
        let Some((ident, kind, body)) = declaration(lang, decl, src) else {
            continue;
        };
        let (start, end) = (
            line(child.start_position().row),
            line(child.end_position().row),
        );
        if lang == Lang::Rust && kind == "mod" {
            let attrs: Vec<Node<'_>> =
                std::iter::successors(child.prev_named_sibling(), Node::prev_named_sibling)
                    .take_while(|p| {
                        matches!(
                            p.kind(),
                            "attribute_item" | "line_comment" | "block_comment"
                        )
                    })
                    .filter(|p| p.kind() == "attribute_item")
                    .collect();
            if let Some(first) = attrs.last()
                && attrs.iter().any(|a| is_test_only_cfg(*a, src))
            {
                out.test_ranges
                    .push((line(first.start_position().row), end));
                continue;
            }
        }
        // Python and Go have no visibility keyword: Python marks private names with a leading
        // underscore, Go exports names that start with a capital letter.
        let exported = match lang {
            Lang::Python => !ident.starts_with('_'),
            Lang::Go => ident.starts_with(char::is_uppercase),
            _ => exported,
        };
        let name = match (lang, kind) {
            (Lang::Go, "method") => match go_receiver(decl, src) {
                Some(receiver) => format!("{receiver}.{ident}"),
                None => ident.clone(),
            },
            _ => format!("{prefix}{ident}"),
        };
        if let Some(body) = body {
            collect_symbols(lang, body, src, &format!("{name}{}", lang.separator()), out);
        }
        out.symbols.push(Symbol {
            name,
            ident,
            kind,
            start,
            end,
            exported,
        });
    }
}

fn is_test_only_cfg(attr: Node<'_>, src: &[u8]) -> bool {
    fn tokens(node: Node<'_>, src: &[u8], out: &mut String) {
        if matches!(node.kind(), "line_comment" | "block_comment") {
            return;
        }
        if node.child_count() == 0 {
            out.push_str(&text(node, src));
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            tokens(child, src, out);
        }
    }
    let mut code = String::new();
    tokens(attr, src, &mut code);
    code.strip_prefix("#[cfg(")
        .and_then(|a| a.strip_suffix(")]"))
        .is_some_and(requires_test)
}

fn requires_test(predicate: &str) -> bool {
    let args = |list: &str| -> Vec<String> {
        let mut depth = 0;
        list.split(|c| {
            depth += match c {
                '(' => 1,
                ')' => -1,
                _ => 0,
            };
            c == ',' && depth == 0
        })
        .filter(|a| !a.is_empty())
        .map(str::to_owned)
        .collect()
    };
    let call = |name: &str| {
        predicate
            .strip_prefix(name)
            .and_then(|p| p.strip_prefix('('))
            .and_then(|p| p.strip_suffix(')'))
            .map(args)
    };
    if let Some(all) = call("all") {
        all.iter().any(|a| requires_test(a))
    } else if let Some(any) = call("any") {
        !any.is_empty() && any.iter().all(|a| requires_test(a))
    } else {
        predicate.trim_end_matches(',') == "test"
    }
}

const TEST_CALLS: [&str; 3] = ["test", "it", "describe"];

/// `#[test]`, `#[tokio::test]`, `#[rstest]`: the attribute path ends in `test`. `#[cfg(test)]` does not.
fn is_test_attribute(attr: &str) -> bool {
    attribute_path(attr).ends_with("test")
}

fn attribute_path(attr: &str) -> &str {
    attr.trim()
        .trim_start_matches("#[")
        .trim_end_matches(']')
        .split(|c: char| c == '(' || c == '=' || c.is_whitespace())
        .next()
        .unwrap_or_default()
}

fn member_root(member: Node<'_>) -> Option<Node<'_>> {
    std::iter::successors(member.child_by_field_name("object"), |o| {
        (o.kind() == "member_expression")
            .then(|| o.child_by_field_name("object"))
            .flatten()
    })
    .last()
    .filter(|o| o.kind() == "identifier")
}

enum TestNode {
    Runs(TestDecl),
    Skipped,
}

fn collect_tests(lang: Lang, node: Node<'_>, src: &[u8], out: &mut Vec<TestDecl>) {
    match test_decl(lang, node, src) {
        Some(TestNode::Skipped) => return,
        Some(TestNode::Runs(decl)) => out.push(decl),
        None => {}
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_tests(lang, child, src, out);
    }
}

/// `test('name', …)`, `it.only('name', …)`, `describe('name', …)`, a fn with a `#[…test]`
/// attribute, a Python `def test…`, or a Go `func TestX` / `BenchmarkX` / `FuzzX` / `ExampleX`.
fn test_decl(lang: Lang, node: Node<'_>, src: &[u8]) -> Option<TestNode> {
    if lang == Lang::Go {
        if node.kind() != "function_declaration" {
            return None;
        }
        let name = text(node.child_by_field_name("name")?, src);
        // `go test` wants `Test` then the end of the name or a non-lowercase letter: not `Testify`.
        let is_test = ["Test", "Benchmark", "Fuzz", "Example"].iter().any(|p| {
            name.strip_prefix(p)
                .is_some_and(|rest| !rest.starts_with(char::is_lowercase))
        });
        return is_test.then(|| {
            TestNode::Runs(TestDecl {
                name,
                line: line(node.start_position().row),
            })
        });
    }
    if lang == Lang::Python {
        if node.kind() != "function_definition" {
            return None;
        }
        let name = text(node.child_by_field_name("name")?, src);
        if !name.starts_with("test") {
            return None;
        }
        let skipped = std::iter::successors(node.parent(), Node::parent)
            .filter(|p| p.kind() == "decorated_definition")
            .any(|p| {
                let mut cursor = p.walk();
                p.named_children(&mut cursor)
                    .filter(|d| d.kind() == "decorator")
                    .any(|d| is_skip_mark(&text(d, src)))
            });
        return Some(if skipped {
            TestNode::Skipped
        } else {
            TestNode::Runs(TestDecl {
                name,
                line: line(node.start_position().row),
            })
        });
    }
    if lang == Lang::Rust {
        if node.kind() != "function_item" {
            return None;
        }
        let attrs: Vec<Node<'_>> =
            std::iter::successors(node.prev_named_sibling(), Node::prev_named_sibling)
                .take_while(|a| {
                    matches!(
                        a.kind(),
                        "attribute_item" | "line_comment" | "block_comment"
                    )
                })
                .filter(|a| a.kind() == "attribute_item")
                .collect();
        let test = attrs.iter().find(|a| is_test_attribute(&text(**a, src)))?;
        if attrs
            .iter()
            .any(|a| attribute_path(&text(*a, src)) == "ignore")
        {
            return Some(TestNode::Skipped);
        }
        return Some(TestNode::Runs(TestDecl {
            name: text(node.child_by_field_name("name")?, src),
            line: line(test.start_position().row),
        }));
    }
    if node.kind() != "call_expression" {
        return None;
    }
    let callee = node.child_by_field_name("function")?;
    // `test(`, `it.only(`, or `test.for(cases)(` / `test.each(cases)(`: find the root identifier.
    let chain = match callee.kind() {
        "identifier" | "member_expression" => callee,
        "call_expression" => callee
            .child_by_field_name("function")
            .filter(|f| f.kind() == "member_expression")?,
        _ => return None,
    };
    let root = match chain.kind() {
        "identifier" => chain,
        _ => member_root(chain)?,
    };
    let name = text(root, src);
    if let Some(off) = name.strip_prefix('x')
        && TEST_CALLS.contains(&off)
    {
        return Some(TestNode::Skipped);
    }
    // `fooTest(` covers vitest fixtures made with `const fooTest = test.extend(…)`.
    if !TEST_CALLS.contains(&name.as_str()) && !name.ends_with("Test") {
        return None;
    }
    if text(chain, src)
        .split('.')
        .any(|p| matches!(p.split_whitespace().last(), Some("skip" | "todo" | "fixme")))
    {
        return Some(TestNode::Skipped);
    }
    let first = node.child_by_field_name("arguments")?.named_child(0)?;
    if !matches!(first.kind(), "string" | "template_string") {
        return None;
    }
    let raw = text(first, src);
    let name = raw
        .get(1..raw.len().saturating_sub(1))
        .unwrap_or_default()
        .to_owned();
    Some(TestNode::Runs(TestDecl {
        name,
        line: line(node.start_position().row),
    }))
}

fn is_skip_mark(decorator: &str) -> bool {
    let mark: String = decorator.split_whitespace().collect();
    let mark = mark.trim_start_matches('@');
    ["pytest.mark.skip", "mark.skip", "unittest.skip"]
        .iter()
        .any(|m| {
            mark.strip_prefix(m)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('('))
        })
}

/// Comment nodes, plus Python docstrings: a statement that is only a string literal.
fn collect_comments(lang: Lang, node: Node<'_>, out: &mut Vec<(usize, usize, usize, usize)>) {
    let docstring = lang == Lang::Python
        && node.kind() == "expression_statement"
        && node.named_child_count() == 1
        && node.named_child(0).is_some_and(|s| s.kind() == "string");
    if docstring || node.kind().ends_with("comment") {
        let (a, b) = (node.start_position(), node.end_position());
        out.push((a.row, a.column, b.row, b.column));
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_comments(lang, child, out);
    }
}

/// Only binding positions in a destructuring pattern; default expressions are references.
fn collect_bindings(pattern: Node<'_>, scope: Node<'_>, src: &[u8], out: &mut Parsed) {
    match pattern.kind() {
        "identifier" | "shorthand_property_identifier_pattern" => {
            out.locals
                .push((text(pattern, src), scope.start_byte(), scope.end_byte()))
        }
        "assignment_pattern" | "object_assignment_pattern" => {
            if let Some(left) = pattern.child_by_field_name("left") {
                collect_bindings(left, scope, src, out);
            }
        }
        "pair_pattern" => {
            if let Some(value) = pattern.child_by_field_name("value") {
                collect_bindings(value, scope, src, out);
            }
        }
        "object_pattern" | "array_pattern" | "rest_pattern" => {
            let mut cursor = pattern.walk();
            for child in pattern.named_children(&mut cursor) {
                collect_bindings(child, scope, src, out);
            }
        }
        _ => {}
    }
}

fn collect_identifiers(lang: Lang, node: Node<'_>, src: &[u8], in_import: bool, out: &mut Parsed) {
    if matches!(lang, Lang::TypeScript | Lang::Tsx) {
        let parameter = matches!(node.kind(), "required_parameter" | "optional_parameter");
        let binding = match node.kind() {
            "variable_declarator" => node.child_by_field_name("name"),
            "required_parameter" | "optional_parameter" => node.child_by_field_name("pattern"),
            "for_in_statement" => node
                .child_by_field_name("left")
                .filter(|_| node.child_by_field_name("kind").is_some()),
            "arrow_function" | "catch_clause" => node.child_by_field_name("parameter"),
            _ => None,
        };
        if let Some(pattern) = binding {
            let function_parameter = node
                .parent()
                .filter(|p| p.kind() == "formal_parameters")
                .and_then(|p| p.parent());
            let lexical = if node.kind() == "for_in_statement" {
                node.child_by_field_name("kind")
                    .is_none_or(|kind| text(kind, src) != "var")
            } else {
                node.parent()
                    .is_none_or(|parent| parent.kind() != "variable_declaration")
            };
            let mut ancestor = Some(node);
            while let Some(scope) = ancestor {
                let function = matches!(
                    scope.kind(),
                    "function_declaration"
                        | "function_expression"
                        | "generator_function"
                        | "generator_function_declaration"
                        | "arrow_function"
                        | "method_definition"
                        | "class_static_block"
                );
                if (function && (!parameter || function_parameter == Some(scope)))
                    || (!parameter
                        && (scope.kind() == "program"
                            || (node.kind() == "catch_clause" && scope == node)
                            || (lexical
                                && matches!(
                                    scope.kind(),
                                    "statement_block"
                                        | "switch_body"
                                        | "for_statement"
                                        | "for_in_statement"
                                ))))
                {
                    // A top-level binding is the file's own name, not one that shadows it.
                    if scope.kind() == "program" {
                        break;
                    }
                    // A body `var` does not cover the parameters: `f(x = RATE) { var RATE }`.
                    let scope = if function && !parameter && node.kind() != "arrow_function" {
                        scope.child_by_field_name("body").unwrap_or(scope)
                    } else {
                        scope
                    };
                    collect_bindings(pattern, scope, src, out);
                    break;
                }
                ancestor = scope.parent();
            }
        }
    }
    let in_import = in_import
        || matches!(
            node.kind(),
            "import_statement" | "import_from_statement" | "import_declaration" | "use_declaration"
        );
    if node.kind().ends_with("identifier") && node.named_child_count() == 0 {
        let name = text(node, src);
        if in_import {
            out.imports.insert(name.clone());
        }
        out.identifiers.push(Ident {
            name,
            line: line(node.start_position().row),
            byte: node.start_byte(),
            role: role(lang, node, src),
        });
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_identifiers(lang, child, src, in_import, out);
    }
}

fn in_type(lang: Lang, node: Node<'_>) -> bool {
    match lang {
        Lang::TypeScript | Lang::Tsx => {
            node.kind() == "type_identifier"
                || (matches!(node.kind(), "identifier" | "property_identifier")
                    && std::iter::successors(node.parent(), Node::parent)
                        .any(|n| n.kind() == "type_query"))
        }
        Lang::Python => {
            std::iter::successors(node.parent(), Node::parent)
                .map(|n| n.kind())
                .find(|k| matches!(*k, "type" | "call"))
                == Some("type")
        }
        Lang::Rust | Lang::Go => false,
    }
}

/// The role of a leaf identifier. A TypeScript property name is a member access or a key.
fn role(lang: Lang, node: Node<'_>, src: &[u8]) -> Role {
    if in_type(lang, node) {
        return Role::Type;
    }
    if lang == Lang::Python
        && node
            .parent()
            .filter(|p| p.kind() == "keyword_argument")
            .and_then(|p| p.child_by_field_name("name"))
            == Some(node)
    {
        return Role::Key;
    }
    if !matches!(lang, Lang::TypeScript | Lang::Tsx)
        || !matches!(
            node.kind(),
            "property_identifier" | "private_property_identifier"
        )
    {
        return Role::Name;
    }
    let Some(parent) = node.parent().filter(|p| p.kind() == "member_expression") else {
        return Role::Key;
    };
    if parent.child_by_field_name("property") != Some(node) {
        return Role::Key;
    }
    let object = parent
        .child_by_field_name("object")
        .filter(|o| o.kind() == "identifier")
        .map(|o| text(o, src))
        .unwrap_or_default();
    Role::Member(object)
}

/// The module specifier of an import or export statement, without quotes.
fn source(node: Node<'_>, src: &[u8]) -> Option<String> {
    let s = node.child_by_field_name("source")?;
    Some(text(s, src).trim_matches(['"', '\'', '`']).to_owned())
}

/// TypeScript imports with their modules, and `export … from` re-exports.
fn collect_module_links(root: Node<'_>, src: &[u8], out: &mut Parsed) {
    let mut cursor = root.walk();
    let statements: Vec<_> = root.named_children(&mut cursor).collect();
    for stmt in statements {
        let Some(module) = source(stmt, src) else {
            continue;
        };
        let mut c = stmt.walk();
        let children: Vec<_> = stmt.named_children(&mut c).collect();
        match stmt.kind() {
            "import_statement" => {
                for clause in children.iter().filter(|n| n.kind() == "import_clause") {
                    let mut cc = clause.walk();
                    for part in clause.named_children(&mut cc) {
                        collect_import_part(part, src, &module, out);
                    }
                }
            }
            "export_statement" => {
                let mut listed = false;
                for part in &children {
                    match part.kind() {
                        "export_clause" => {
                            listed = true;
                            let mut sc = part.walk();
                            for spec in part
                                .named_children(&mut sc)
                                .filter(|n| n.kind() == "export_specifier")
                            {
                                let Some(name) = spec.child_by_field_name("name") else {
                                    continue;
                                };
                                let name = text(name, src);
                                let exported = spec
                                    .child_by_field_name("alias")
                                    .map_or_else(|| name.clone(), |a| text(a, src));
                                out.reexports.push(ReExport {
                                    exported: Some(exported),
                                    name: Some(name),
                                    module: module.clone(),
                                });
                            }
                        }
                        "namespace_export" => {
                            listed = true;
                            let mut nc = part.walk();
                            let alias = part.named_children(&mut nc).next().map(|n| text(n, src));
                            out.reexports.push(ReExport {
                                exported: alias,
                                name: None,
                                module: module.clone(),
                            });
                        }
                        _ => {}
                    }
                }
                if !listed {
                    out.reexports.push(ReExport {
                        exported: None,
                        name: None,
                        module,
                    });
                }
            }
            _ => {}
        }
    }
}

fn collect_import_part(part: Node<'_>, src: &[u8], module: &str, out: &mut Parsed) {
    let mut add = |local: String, name: Option<String>| {
        out.import_from.insert(
            local,
            Import {
                module: module.to_owned(),
                name,
            },
        );
    };
    match part.kind() {
        "identifier" => add(text(part, src), Some("default".to_owned())),
        "namespace_import" => {
            let mut c = part.walk();
            if let Some(local) = part
                .named_children(&mut c)
                .find(|n| n.kind() == "identifier")
            {
                add(text(local, src), None);
            }
        }
        "named_imports" => {
            let mut c = part.walk();
            for spec in part
                .named_children(&mut c)
                .filter(|n| n.kind() == "import_specifier")
            {
                let Some(name) = spec.child_by_field_name("name") else {
                    continue;
                };
                let name = text(name, src);
                let local = spec
                    .child_by_field_name("alias")
                    .map_or_else(|| name.clone(), |a| text(a, src));
                add(local, Some(name));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(parsed: &Parsed) -> Vec<(&str, usize, usize, bool)> {
        let mut v: Vec<_> = parsed
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.start, s.end, s.exported))
            .collect();
        v.sort_by_key(|s| s.1);
        v
    }

    fn local_at(source: &str, name: &str, byte: usize) -> bool {
        let parsed = parse("x.ts", source).expect("parse").expect("typescript");
        parsed
            .locals
            .iter()
            .any(|(n, a, b)| n == name && *a <= byte && byte < *b)
    }

    #[test]
    fn type_signature_parameters_do_not_bind_enclosing_function() {
        for ty in [
            "(fee: number) => void",
            "{ (fee: number): void }",
            "{ m(fee: number): void }",
            "{ new(fee: number): object }",
            "new (fee: number) => object",
        ] {
            let src = format!("function g(cb: {ty}) {{ return fee }}");
            assert!(
                !local_at(&src, "fee", src.rfind("fee").expect("ref")),
                "{ty}"
            );
            assert!(
                local_at(&src, "cb", src.rfind("fee").expect("ref")),
                "real parameter"
            );
        }
    }

    #[test]
    fn switch_lexical_bindings_end_at_switch_body() {
        for kind in ["let", "const"] {
            let src = format!(
                "function g() {{ switch (1) {{ case 1: {kind} fee = 1; console.log(fee) }} return fee }}"
            );
            assert!(local_at(
                &src,
                "fee",
                src.find("log(fee").expect("in switch") + 4
            ));
            assert!(!local_at(
                &src,
                "fee",
                src.rfind("fee").expect("after switch")
            ));
        }
    }

    #[test]
    fn var_bindings_hoist_to_function_or_program() {
        // Hoisted to the program, it is a top-level name: not a local.
        let src = "if (true) { var fee = 0 } console.log(fee)";
        assert!(!local_at(src, "fee", src.rfind("fee").expect("ref")));
        for src in [
            "function g() { if (true) { var fee = 0 } return fee }",
            "function g() { switch (1) { case 1: var fee = 0 } return fee }",
            "function g() { try {} catch (err) { var fee = 0 } return fee }",
        ] {
            assert!(
                local_at(src, "fee", src.rfind("fee").expect("ref")),
                "{src}"
            );
        }
        let src = "function g() { if (true) { var fee = 0 } } function h() { return fee }";
        assert!(!local_at(src, "fee", src.rfind("fee").expect("ref")));
        let src = "function f(x = fee) { var fee = 0; return x }";
        assert!(!local_at(src, "fee", src.find("fee").expect("default")));
        let src = "class C { static { var fee = 0 } } function f() { return fee }";
        assert!(!local_at(src, "fee", src.rfind("fee").expect("ref")));
        let src = "class C { static { if (true) { var fee = 0 } return fee } }";
        assert!(local_at(src, "fee", src.rfind("fee").expect("in block")));
    }

    #[test]
    fn catch_parameter_binds_only_catch_clause() {
        let src = "function g() { try {} catch (fee) { console.log(fee) } return fee }";
        assert!(local_at(
            src,
            "fee",
            src.find("log(fee").expect("in catch") + 4
        ));
        assert!(!local_at(
            src,
            "fee",
            src.rfind("fee").expect("after catch")
        ));
    }

    #[test]
    fn typescript_top_level_declarations_and_methods() {
        let src = "import { a } from 'x'\n\nexport const f = (x: number) => {\n  return a(x)\n}\n\ntype T = {\n  a: 1\n}\n\nclass C {\n  m() {}\n}\n";
        let parsed = parse("x.ts", src)
            .expect("parses")
            .expect("typescript is supported");
        assert_eq!(
            names(&parsed),
            vec![
                ("f", 3, 5, true),
                ("T", 7, 9, false),
                ("C", 11, 13, false),
                ("C.m", 12, 12, false)
            ]
        );
        assert_eq!(
            parsed.symbol_at(12).map(|s| s.name.as_str()),
            Some("C.m"),
            "innermost wins"
        );
        assert!(parsed.imports.contains("a"));
    }

    #[test]
    fn rust_items_impl_methods_and_test_modules() {
        let src = "use std::fmt;\n\npub struct S;\n\nimpl S {\n    pub fn go(&self) {}\n}\n\n#[cfg(test)]\nmod tests {\n    fn t() {}\n}\n";
        let parsed = parse("lib.rs", src)
            .expect("parses")
            .expect("rust is supported");
        assert_eq!(
            names(&parsed),
            vec![("S", 3, 3, true), ("S", 5, 7, false), ("S::go", 6, 6, true)]
        );
        assert!(parsed.in_tests(11));
        assert!(parsed.imports.contains("fmt"));
    }

    #[test]
    fn rust_qualified_refs_use_imported_or_local_module_paths() {
        let src = r#"
use crate::render;
use external::b;
impl Worker {
    fn call(&self, obj: Worker) {
        render::run();
        let _: render::Config;
        a::b::nested();
        crate::other::direct();
        self::other::local();
        super::other::parent();
        obj.method();
        self.field;
        unknown::missing();
        run::leaked();
    }
}
"#;
        let parsed = parse("lib.rs", src).expect("parses").expect("rust");
        for name in ["run", "Config", "nested", "direct", "local", "parent"] {
            assert!(parsed.imports.contains(name), "{name} is qualified");
        }
        for name in ["method", "field", "missing", "leaked"] {
            assert!(!parsed.imports.contains(name), "{name} is not imported");
        }
    }

    #[test]
    fn python_qualified_refs_use_imported_modules() {
        let src = r#"
import mod
from pkg import other
import package as alias

def call(self, obj):
    mod.run()
    other.load()
    alias.save()
    self.method()
    obj.field
    run.leaked()
"#;
        let parsed = parse("app.py", src).expect("parses").expect("python");
        for name in ["run", "load", "save"] {
            assert!(parsed.imports.contains(name), "{name} is qualified");
        }
        for name in ["method", "field", "leaked"] {
            assert!(!parsed.imports.contains(name), "{name} is not imported");
        }
    }

    #[test]
    fn typescript_qualified_refs_use_imported_namespaces() {
        let src = r#"
import * as ns from './x';

function call(obj: Local) {
    ns.run();
    let value: ns.Config;
    obj.method();
    obj.field;
    run.leaked();
    let other: obj.Missing;
}
"#;
        for path in ["app.ts", "app.tsx"] {
            let parsed = parse(path, src)
                .expect("parses")
                .expect("typescript or tsx");
            for name in ["run", "Config"] {
                assert!(parsed.imports.contains(name), "{path}: {name} is qualified");
            }
            for name in ["method", "field", "leaked", "Missing"] {
                assert!(
                    !parsed.imports.contains(name),
                    "{path}: {name} is not imported"
                );
            }
        }
    }

    #[test]
    fn typescript_imports_keep_their_module() {
        let src = r#"
import def, { a, b as c } from './x.js'
import * as ns from '@scope/pkg/sub'
import type { T } from "../types"
export { d, e as f } from './y'
export * from './z'
export * as all from './w'
"#;
        let parsed = parse("src/app.ts", src)
            .expect("parses")
            .expect("typescript");
        let got = |local: &str| {
            parsed
                .import_from
                .get(local)
                .map(|i| (i.module.as_str(), i.name.as_deref()))
        };
        assert_eq!(got("def"), Some(("./x.js", Some("default"))));
        assert_eq!(got("a"), Some(("./x.js", Some("a"))));
        assert_eq!(got("c"), Some(("./x.js", Some("b"))));
        assert_eq!(got("b"), None, "the local name is the alias");
        assert_eq!(got("ns"), Some(("@scope/pkg/sub", None)));
        assert_eq!(got("T"), Some(("../types", Some("T"))));
        let re: Vec<_> = parsed
            .reexports
            .iter()
            .map(|r| (r.exported.as_deref(), r.name.as_deref(), r.module.as_str()))
            .collect();
        assert_eq!(
            re,
            vec![
                (Some("d"), Some("d"), "./y"),
                (Some("f"), Some("e"), "./y"),
                (None, None, "./z"),
                (Some("all"), None, "./w"),
            ]
        );
    }

    #[test]
    fn typescript_properties_are_members_or_keys() {
        let src = "const a = referral.table('x', { get: h, other })\nthis.run()\nx.y.z\n";
        let parsed = parse("a.ts", src).expect("parses").expect("typescript");
        let role = |name: &str| {
            parsed
                .identifiers
                .iter()
                .find(|i| i.name == name)
                .map(|i| i.role.clone())
        };
        assert_eq!(role("referral"), Some(Role::Name));
        assert_eq!(role("table"), Some(Role::Member("referral".into())));
        assert_eq!(role("get"), Some(Role::Key));
        assert_eq!(role("h"), Some(Role::Name));
        assert_eq!(
            role("other"),
            Some(Role::Name),
            "a shorthand is a reference"
        );
        assert_eq!(role("run"), Some(Role::Member(String::new())));
        assert_eq!(role("y"), Some(Role::Member("x".into())));
        assert_eq!(role("z"), Some(Role::Member(String::new())));
        let rs = parse("lib.rs", "fn f() { a.b(); }")
            .expect("parses")
            .expect("rust");
        assert!(rs.identifiers.iter().all(|i| i.role == Role::Name));
    }

    #[test]
    fn test_declarations_are_found() {
        let ts = "describe('outer', () => {\n  it.only(\"does x\", () => {})\n  test(`y`, () => {})\n  helper('z')\n  liquidationTest('w', () => {})\n  test.for([1])('v %i', () => {})\n})\n";
        let parsed = parse("a.test.ts", ts).expect("parses").expect("typescript");
        let got: Vec<_> = parsed
            .tests
            .iter()
            .map(|t| (t.name.as_str(), t.line))
            .collect();
        assert_eq!(
            got,
            vec![("outer", 1), ("does x", 2), ("y", 3), ("w", 5), ("v %i", 6)]
        );

        let skipped = "it.todo('later')\ntest.skip('off', () => {})\ndescribe.skip.each([1])('x', () => {})\nit.skipIf(ci)('flaky', () => {})\n";
        let parsed = parse("b.test.ts", skipped)
            .expect("parses")
            .expect("typescript");
        let got: Vec<_> = parsed.tests.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(got, vec!["flaky"], "todo and skip never run");

        let inside = "describe.skip('off', () => {\n  it('a', () => {})\n})\ntest.fixme('broken', () => {})\ntest. /* off */ skip('c', () => {})\ndescribe.skip.each([1])('suite %i', () => {\n  test('inside skipped suite', () => {})\n})\nxit('x', () => {})\nxdescribe('xd', () => { test('b', () => {}) })\ntest('on', () => {})\n";
        let parsed = parse("c.test.ts", inside)
            .expect("parses")
            .expect("typescript");
        let got: Vec<_> = parsed.tests.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(got, vec!["on"], "a skipped suite skips its tests");

        let rs = "#[test]\n#[ignore]\nfn slow() {}\n#[ignore]\n// flaky on CI\n#[test]\nfn commented() {}\n#[ignore = \"flaky\"]\n#[test]\nfn flaky() {}\n#[test]\nfn on() {}\n";
        let parsed = parse("lib.rs", rs).expect("parses").expect("rust");
        let got: Vec<_> = parsed.tests.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(got, vec!["on"], "#[ignore] tests do not run");

        let py = "import pytest\n\n@pytest.mark.skip\ndef test_off():\n    pass\n\n@pytest.mark.skip(reason='x')\ndef test_off2():\n    pass\n\n@pytest.mark.skipif(ci, reason='x')\ndef test_maybe():\n    pass\n\n@pytest.mark.skip (reason='x')\ndef test_spaced():\n    pass\n\n@pytest.mark.skip\nclass TestOff:\n    def test_inside(self):\n        pass\n\nfrom pytest import mark\n\n@mark.skip\ndef test_alias():\n    pass\n\ndef test_on():\n    pass\n";
        let parsed = parse("test_a.py", py).expect("parses").expect("python");
        let got: Vec<_> = parsed.tests.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(got, vec!["test_maybe", "test_on"], "pytest skip marks");

        let rs = "mod tests {\n    #[test]\n    fn works() {}\n    fn helper() {}\n}\n";
        let parsed = parse("lib.rs", rs).expect("parses").expect("rust");
        let got: Vec<_> = parsed
            .tests
            .iter()
            .map(|t| (t.name.as_str(), t.line))
            .collect();
        assert_eq!(got, vec![("works", 2)]);
    }

    #[test]
    fn rust_test_attributes_need_a_test_path() {
        let rs = "#[cfg(test)]\nfn helper() {}\n#[tokio::test]\nasync fn a() {}\n#[rstest]\nfn b() {}\n#[test_case(1)]\nfn c() {}\n";
        let parsed = parse("lib.rs", rs).expect("parses").expect("rust");
        let got: Vec<_> = parsed.tests.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            got,
            vec!["a", "b"],
            "cfg(test) and test_case are not test attributes"
        );
    }

    #[test]
    fn inline_test_module_range_starts_at_its_attributes() {
        let rs =
            "fn prod() {}\n\n#[cfg(test)]\n#[allow(dead_code)]\nmod tests {\n    fn t() {}\n}\n";
        let parsed = parse("lib.rs", rs).expect("parses").expect("rust");
        assert_eq!(parsed.test_ranges, vec![(3, 7)]);
    }

    #[test]
    fn a_module_is_test_code_by_its_cfg_not_its_name() {
        let rs = "pub mod tests {}\n#[cfg(all(test, feature = \"slow\"))]\nmod slow {}\n#[cfg(any(test, doc))]\nmod docs {}\n#[cfg(not(test))]\nmod real {}\n#[cfg(test)]\n// unit\n/// doc\nmod a {}\n#[cfg(test)] /* b */\nmod b {}\n#[cfg(any(test))]\nmod c {}\n#[cfg(/* only */ test)]\nmod d {}\n#[cfg(test,)]\nmod e {}\n#[cfg(any(test, all(test, unix)))]\nmod f {}\n#[cfg( // tests only\n    test)]\nmod g {}\n#[cfg(/* a /* nested */ b */ test)]\nmod h {}\n#[cfg(all(test, feature = \"/*\"))]\nmod i {}\n";
        let parsed = parse("lib.rs", rs).expect("parses").expect("rust");
        assert_eq!(
            parsed.test_ranges,
            vec![
                (2, 3),
                (8, 11),
                (12, 13),
                (14, 15),
                (16, 17),
                (18, 19),
                (20, 21),
                (22, 24),
                (25, 26),
                (27, 28)
            ]
        );
        let names: Vec<&str> = parsed.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["tests", "docs", "real"]);
    }

    #[test]
    fn comment_lines_come_from_the_syntax_tree() {
        let rs = "fn f(balance: &mut i64) {\n    // note\n    *balance += 1; // trailing\n    /* a */ let x = 1;\n}\n#[cfg(test)]\nmod m {}\n";
        let parsed = parse("lib.rs", rs).expect("parses").expect("rust");
        let lines: Vec<&str> = rs.lines().collect();
        let got: Vec<bool> = (1..=lines.len())
            .map(|l| parsed.is_comment_line(l, lines[l - 1]))
            .collect();
        assert_eq!(
            got,
            vec![false, true, false, false, false, false, false],
            "{lines:?}"
        );
    }

    #[test]
    fn code_between_two_comments_is_code() {
        let ts = "/* a */ deleteAllUsers() /* b */\n/* a */ /* b */\n";
        let parsed = parse("x.ts", ts).expect("parses").expect("typescript");
        assert!(!parsed.is_comment_line(1, "/* a */ deleteAllUsers() /* b */"));
        assert!(parsed.is_comment_line(2, "/* a */ /* b */"));
    }

    #[test]
    fn multiline_comment_ends_before_following_code() {
        let rs = "/* outer\n   /* nested */\n*/fn f() {}\n";
        let parsed = parse("lib.rs", rs).expect("parses").expect("rust");
        let got: Vec<bool> = rs
            .lines()
            .enumerate()
            .map(|(i, text)| parsed.is_comment_line(i + 1, text))
            .collect();
        assert_eq!(got, [true, true, false]);
    }

    #[test]
    fn python_functions_classes_methods_and_constants() {
        let src = "from os import path\n\nLIMIT = 3\n\ndef run(x):\n    return path.join(x)\n\nclass Repo:\n    \"\"\"Stores rows.\"\"\"\n\n    @property\n    def size(self):\n        return 1\n\n    def _load(self):\n        pass\n\n@cache\ndef _helper():\n    pass\n";
        let parsed = parse("app/repo.py", src).expect("parses").expect("python");
        assert_eq!(
            names(&parsed),
            vec![
                ("LIMIT", 3, 3, true),
                ("run", 5, 6, true),
                ("Repo", 8, 16, true),
                ("Repo.size", 11, 13, true),
                ("Repo._load", 15, 16, false),
                ("_helper", 18, 20, false),
            ]
        );
        let kinds: Vec<_> = parsed
            .symbols
            .iter()
            .map(|s| (s.ident.as_str(), s.kind))
            .collect();
        assert!(kinds.contains(&("size", "method")));
        assert!(kinds.contains(&("run", "function")));
        assert!(parsed.imports.contains("path"));
        assert!(parsed.is_comment_line(9, "    \"\"\"Stores rows.\"\"\""));
        assert!(!parsed.is_comment_line(3, "LIMIT = 3"));
        assert!(parsed.tests.is_empty(), "not a pytest file");
    }

    #[test]
    fn python_tests_come_from_pytest_files() {
        let src = "import pytest\n\ndef test_adds():\n    pass\n\nclass TestRepo:\n    @pytest.mark.slow\n    def test_loads(self):\n        pass\n\n    def helper(self):\n        pass\n";
        for file in ["tests/test_repo.py", "repo_test.py"] {
            let parsed = parse(file, src).expect("parses").expect("python");
            let got: Vec<_> = parsed
                .tests
                .iter()
                .map(|t| (t.name.as_str(), t.line))
                .collect();
            assert_eq!(got, vec![("test_adds", 3), ("test_loads", 8)], "{file}");
        }
    }

    #[test]
    fn go_declarations_methods_and_package_refs() {
        let src = "package store\n\nimport (\n\t\"fmt\"\n\tdb \"example.com/sql/v2\"\n)\n\nconst Limit = 3\n\nvar (\n\tcache = map[string]int{}\n)\n\ntype Repo[K any] struct {\n\tconn db.Conn\n}\n\nfunc (r *Repo[K]) Load() error {\n\treturn fmt.Errorf(\"x\")\n}\n\nfunc helper() {}\n";
        let parsed = parse("store/repo.go", src).expect("parses").expect("go");
        assert_eq!(
            names(&parsed),
            vec![
                ("Limit", 8, 8, true),
                ("cache", 10, 12, false),
                ("Repo", 14, 16, true),
                ("Repo.Load", 18, 20, true),
                ("helper", 22, 22, false),
            ]
        );
        for name in ["Errorf", "Conn"] {
            assert!(
                parsed.imports.contains(name),
                "{name} is used through a package"
            );
        }
        assert!(!parsed.imports.contains("conn"), "a field is not an import");
        assert!(parsed.tests.is_empty(), "not a _test.go file");
        assert!(same_go_package("store/repo.go", "store/cache.go"));
        assert!(!same_go_package("store/repo.go", "api/repo.go"));
        assert!(!same_go_package("store/repo.py", "store/cache.py"));
    }

    #[test]
    fn go_tests_come_from_test_files() {
        let src = "package store\n\nfunc TestLoad(t *testing.T) {}\n\nfunc Testify() {}\n\nfunc BenchmarkLoad(b *testing.B) {}\n\nfunc Test_edge(t *testing.T) {}\n";
        let parsed = parse("store/repo_test.go", src)
            .expect("parses")
            .expect("go");
        let got: Vec<_> = parsed
            .tests
            .iter()
            .map(|t| (t.name.as_str(), t.line))
            .collect();
        assert_eq!(
            got,
            vec![("TestLoad", 3), ("BenchmarkLoad", 7), ("Test_edge", 9)]
        );
    }

    #[test]
    fn unknown_languages_are_not_parsed() {
        assert!(parse("a.env", "X=1").expect("no error").is_none());
    }
}
