//! Declarations and identifiers of a source file, from tree-sitter.

use std::collections::HashSet;

use anyhow::{Context, Result};
use tree_sitter::{Language, Node, Parser, Tree};

/// A declaration that can enclose a hunk. Lines are 1-based and inclusive.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Symbol {
    /// Display name, qualified by its container (`Class.method`, `Type::method`).
    pub name: String,
    /// The bare identifier, for name matching.
    pub ident: String,
    /// The line of the identifier, below any decorator; `None` for a Rust `impl` block or
    /// `mod x;`, whose type or module is written elsewhere.
    pub line: Option<usize>,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub symbols: Vec<Symbol>,
    /// Line ranges of inline test modules (`mod tests`); hunks there are tests.
    pub test_ranges: Vec<(usize, usize)>,
    /// Every identifier with its line and role.
    pub identifiers: Vec<Ident>,
    /// Local variable and parameter bindings with end-exclusive byte ranges for their scope.
    /// Top-level bindings are not locals.
    pub locals: Vec<(String, usize, usize)>,
    /// Local names from TypeScript and JavaScript namespace imports.
    pub namespaces: HashSet<String>,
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

impl Parsed {
    /// The innermost symbol that contains `line`.
    pub fn symbol_at(&self, line: usize) -> Option<&Symbol> {
        symbol_at(&self.symbols, line)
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

    fn separator(self) -> &'static str {
        if self == Self::Rust { "::" } else { "." }
    }
}

/// Whether `path` is in a language this tool can parse.
pub fn is_code(path: &str) -> bool {
    Lang::of(path).is_some()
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
    let tree = tree(&lang.language(), source).with_context(|| format!("parsing {path}"))?;
    let src = source.as_bytes();
    let mut parsed = Parsed::default();
    collect_symbols(lang, tree.root_node(), src, "", &mut parsed);
    collect_identifiers(lang, tree.root_node(), src, &mut parsed);
    if matches!(lang, Lang::TypeScript | Lang::Tsx) {
        collect_namespace_imports(tree.root_node(), src, &mut parsed);
    }
    if lang == Lang::Go {
        collect_go_package_refs(tree.root_node(), src, &mut parsed);
    }
    Ok(Some(parsed))
}

pub(crate) fn tree(language: &Language, source: &str) -> Result<Tree> {
    let mut parser = Parser::new();
    parser
        .set_language(language)
        .context("loading tree-sitter grammar")?;
    parser
        .parse(source, None)
        .context("tree-sitter returned no tree")
}

fn text(node: Node<'_>, src: &[u8]) -> String {
    node.utf8_text(src).unwrap_or_default().to_owned()
}

fn line(row: usize) -> usize {
    row + 1
}

/// A declaration's ((name, line of the name), kind, body to descend into).
fn declaration<'t>(
    lang: Lang,
    node: Node<'t>,
    src: &[u8],
) -> Option<((String, usize), &'static str, Option<Node<'t>>)> {
    let named = |n: Node<'_>| (text(n, src), line(n.start_position().row));
    let name = |field: &str| node.child_by_field_name(field).map(named);
    let default = || ("default".to_owned(), line(node.start_position().row));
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
        (Lang::Python, "function_definition") => (name("name")?, "function", None),
        (Lang::Python, "class_definition") => (name("name")?, "class", body),
        (Lang::Python, "decorated_definition") => {
            return declaration(lang, node.child_by_field_name("definition")?, src);
        }
        (Lang::Python, "expression_statement") => {
            let assignment = node.named_child(0).filter(|n| n.kind() == "assignment")?;
            let target = assignment
                .child_by_field_name("left")
                .filter(|n| n.kind() == "identifier")?;
            (named(target), "const", None)
        }
        (Lang::Python, _) => return None,
        (Lang::Go, "function_declaration") => (name("name")?, "function", None),
        (Lang::Go, "method_declaration") => (name("name")?, "method", None),
        (Lang::Go, "type_declaration") => {
            let spec = first_go_spec(node, &["type_spec", "type_alias"])?;
            (named(spec.child_by_field_name("name")?), "type", None)
        }
        (Lang::Go, "const_declaration" | "var_declaration") => {
            let spec = first_go_spec(node, &["const_spec", "var_spec"])?;
            (named(spec.child_by_field_name("name")?), "const", None)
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
            (default(), "function", None)
        }
        (_, "class") => (default(), "class", body),
        (_, "internal_module" | "module") => (name("name")?, "mod", body),
        (_, "lexical_declaration" | "variable_declaration") => {
            let mut cursor = node.walk();
            let declarator = node
                .named_children(&mut cursor)
                .find(|c| c.kind() == "variable_declarator")?;
            (
                named(declarator.child_by_field_name("name")?),
                "const",
                None,
            )
        }
        _ => return None,
    };
    Some(found)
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

pub(crate) fn walk<'t>(node: Node<'t>, visit: &mut impl FnMut(Node<'t>)) {
    visit(node);
    let mut cursor = node.walk();
    let children: Vec<_> = node.named_children(&mut cursor).collect();
    for child in children {
        walk(child, visit);
    }
}

/// Go calls another package's names as `pkg.Name`, and imports the package, not the name.
/// Marks each `Name` used through an imported package with the role `Package`.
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
            && let Some(i) = out
                .identifiers
                .iter_mut()
                .find(|i| i.byte == m.start_byte())
        {
            i.role = Role::Package;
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
        let decl = if child.kind() == "export_statement" {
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
                Some(d) => d,
                None => continue,
            }
        } else if child.kind() == "expression_statement"
            && let Some(m) = child
                .named_child(0)
                .filter(|m| m.kind() == "internal_module")
        {
            m
        } else {
            child
        };
        let Some(((ident, declared_at), kind, body)) = declaration(lang, decl, src) else {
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
            line: (kind != "impl" && (kind != "mod" || body.is_some())).then_some(declared_at),
            start,
            end,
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

fn collect_identifiers(lang: Lang, node: Node<'_>, src: &[u8], out: &mut Parsed) {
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
    if node.kind().ends_with("identifier") && node.named_child_count() == 0 {
        out.identifiers.push(Ident {
            name: text(node, src),
            line: line(node.start_position().row),
            byte: node.start_byte(),
            role: role(lang, node, src),
        });
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_identifiers(lang, child, src, out);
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
/// TypeScript and JavaScript imports whose local names can qualify a reference.
fn collect_namespace_imports(root: Node<'_>, src: &[u8], out: &mut Parsed) {
    let mut cursor = root.walk();
    for stmt in root.named_children(&mut cursor) {
        if stmt.kind() != "import_statement" || stmt.child_by_field_name("source").is_none() {
            continue;
        }
        let mut children = stmt.walk();
        for clause in stmt
            .named_children(&mut children)
            .filter(|n| n.kind() == "import_clause")
        {
            let mut parts = clause.walk();
            for part in clause.named_children(&mut parts) {
                collect_import_part(part, src, out);
            }
        }
    }
}

fn collect_import_part(part: Node<'_>, src: &[u8], out: &mut Parsed) {
    match part.kind() {
        "identifier" => {
            out.namespaces.remove(&text(part, src));
        }
        "namespace_import" => {
            let mut c = part.walk();
            if let Some(local) = part
                .named_children(&mut c)
                .find(|n| n.kind() == "identifier")
            {
                out.namespaces.insert(text(local, src));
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
                out.namespaces.remove(&local);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(parsed: &Parsed) -> Vec<(&str, usize, usize)> {
        let mut v: Vec<_> = parsed
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.start, s.end))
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
            vec![("f", 3, 5), ("T", 7, 9), ("C", 11, 13), ("C.m", 12, 12)]
        );
        assert_eq!(
            parsed.symbol_at(12).map(|s| s.name.as_str()),
            Some("C.m"),
            "innermost wins"
        );
    }

    #[test]
    fn rust_items_impl_methods_and_test_modules() {
        let src = "use std::fmt;\n\npub struct S;\n\nimpl S {\n    pub fn go(&self) {}\n}\n\n#[cfg(test)]\nmod tests {\n    fn t() {}\n}\n";
        let parsed = parse("lib.rs", src)
            .expect("parses")
            .expect("rust is supported");
        assert_eq!(
            names(&parsed),
            vec![("S", 3, 3), ("S", 5, 7), ("S::go", 6, 6)]
        );
        assert!(parsed.in_tests(11));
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
            assert_eq!(
                parsed.namespaces,
                HashSet::from(["ns".to_owned()]),
                "{path}"
            );

            for replacement in [
                "import { ns } from './y';",
                "import { other as ns } from './y';",
                "import ns from './y';",
            ] {
                let src = format!("{src}\n{replacement}");
                let parsed = parse(path, &src)
                    .expect("parses")
                    .expect("typescript or tsx");
                assert!(parsed.namespaces.is_empty(), "{path}: {replacement}");
            }
        }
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
    fn python_functions_classes_methods_and_constants() {
        let src = "from os import path\n\nLIMIT = 3\n\ndef run(x):\n    return path.join(x)\n\nclass Repo:\n    \"\"\"Stores rows.\"\"\"\n\n    @property\n    def size(self):\n        return 1\n\n    def _load(self):\n        pass\n\n@cache\ndef _helper():\n    pass\n";
        let parsed = parse("app/repo.py", src).expect("parses").expect("python");
        assert_eq!(
            names(&parsed),
            vec![
                ("LIMIT", 3, 3),
                ("run", 5, 6),
                ("Repo", 8, 16),
                ("Repo.size", 11, 13),
                ("Repo._load", 15, 16),
                ("_helper", 18, 20),
            ]
        );
    }

    #[test]
    fn go_declarations_methods_and_package_refs() {
        let src = "package store\n\nimport (\n\t\"fmt\"\n\tdb \"example.com/sql/v2\"\n)\n\nconst Limit = 3\n\nvar (\n\tcache = map[string]int{}\n)\n\ntype Repo[K any] struct {\n\tconn db.Conn\n}\n\nfunc (r *Repo[K]) Load() error {\n\treturn fmt.Errorf(\"x\")\n}\n\nfunc helper() {}\n";
        let parsed = parse("store/repo.go", src).expect("parses").expect("go");
        assert_eq!(
            names(&parsed),
            vec![
                ("Limit", 8, 8),
                ("cache", 10, 12),
                ("Repo", 14, 16),
                ("Repo.Load", 18, 20),
                ("helper", 22, 22),
            ]
        );
        for name in ["Errorf", "Conn"] {
            assert!(
                parsed
                    .identifiers
                    .iter()
                    .any(|i| i.name == name && i.role == Role::Package)
            );
        }
        assert!(
            !parsed
                .identifiers
                .iter()
                .any(|i| i.name == "conn" && i.role == Role::Package)
        );
    }

    #[test]
    fn unknown_languages_are_not_parsed() {
        assert!(parse("a.env", "X=1").expect("no error").is_none());
    }
}
