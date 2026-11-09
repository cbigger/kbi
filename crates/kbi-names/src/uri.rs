//! Resource URIs on the wire (ADR-0013 d12 to d14).
//!
//! The kernel's form is `<scheme>://<server>/<original URI, verbatim>`, with
//! the scheme from kernel.toml (`kbi` by default). Reversal is textual: the
//! server name runs to the first `/` after `<scheme>://`, and the rest is the
//! original, passed through unchanged.

/// Default resource scheme.
pub const DEFAULT_SCHEME: &str = "kbi";

/// Check a resource scheme: a lowercase letter, then lowercase letters,
/// digits, '+', '-' or '.' (RFC 3986 section 3.1, lowercase form).
pub fn validate_scheme(scheme: &str) -> Result<(), &'static str> {
    let mut chars = scheme.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() => {}
        Some(_) => return Err("must start with a lowercase letter"),
        None => return Err("must not be empty"),
    }
    if chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '+' | '-' | '.')) {
        Ok(())
    } else {
        Err("may use only lowercase letters, digits, '+', '-' and '.'")
    }
}

/// Prefix an original URI (or URI template) with its server.
pub fn to_wire(scheme: &str, server: &str, original: &str) -> String {
    format!("{scheme}://{server}/{original}")
}

/// Split a wire URI into (server, original). Returns `None` if the URI does
/// not use `scheme`, or has no server part.
pub fn from_wire<'a>(scheme: &str, uri: &'a str) -> Option<(&'a str, &'a str)> {
    let rest = uri.strip_prefix(scheme)?.strip_prefix("://")?;
    let (server, original) = rest.split_once('/')?;
    if server.is_empty() {
        return None;
    }
    Some((server, original))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let w = to_wire(DEFAULT_SCHEME, "notes", "file:///home/u/notes.md");
        assert_eq!(w, "kbi://notes/file:///home/u/notes.md");
        assert_eq!(
            from_wire(DEFAULT_SCHEME, &w),
            Some(("notes", "file:///home/u/notes.md"))
        );
    }

    #[test]
    fn templates_survive() {
        let w = to_wire(DEFAULT_SCHEME, "notes", "file:///{path}");
        assert_eq!(w, "kbi://notes/file:///{path}");
        // A client expands the template; the expansion reverses to the server's form.
        let expanded = w.replace("{path}", "a/b.md");
        assert_eq!(
            from_wire(DEFAULT_SCHEME, &expanded),
            Some(("notes", "file:///a/b.md"))
        );
    }

    #[test]
    fn query_and_fragment_are_carried_as_text() {
        let w = to_wire(DEFAULT_SCHEME, "db", "pg://schema/t?x=1#frag");
        assert_eq!(
            from_wire(DEFAULT_SCHEME, &w),
            Some(("db", "pg://schema/t?x=1#frag"))
        );
    }

    #[test]
    fn rejects_foreign_or_malformed() {
        assert_eq!(from_wire(DEFAULT_SCHEME, "file:///x"), None);
        assert_eq!(from_wire(DEFAULT_SCHEME, "kbi://noslash"), None);
        assert_eq!(from_wire(DEFAULT_SCHEME, "kbi:///x"), None);
        assert_eq!(from_wire(DEFAULT_SCHEME, "kbix://s/x"), None);
    }

    #[test]
    fn schemes() {
        for ok in ["kbi", "kbi+x", "k1.a-b"] {
            assert!(validate_scheme(ok).is_ok(), "{ok}");
        }
        for bad in ["", "1kbi", "KBI", "kbi:", "k b", "kbi/"] {
            assert!(validate_scheme(bad).is_err(), "{bad}");
        }
    }
}
