//! Symbol names qualified by their containers.

/// The type a method is reached through: `Git` for `Git::new`, `C` for `C.m`; `None` for a
/// top-level symbol.
pub fn container<'n>(name: &'n str, ident: &str) -> Option<&'n str> {
    let rest = name.strip_suffix(ident)?.trim_end_matches([':', '.']);
    (!rest.is_empty()).then(|| rest.rsplit([':', '.']).next().unwrap_or(rest))
}
