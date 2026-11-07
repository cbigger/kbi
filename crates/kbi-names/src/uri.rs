//! Resource URIs on the wire (ADR-0013 d12 to d14).
//!
//! The kernel's form is `<scheme>://<server>/<original URI, verbatim>`, with
//! the scheme from kernel.toml (`kbi` by default). Reversal is textual: the
//! server name runs to the first `/` after `<scheme>://`, and the rest is the
//! original, passed through unchanged.

/// Default resource scheme.
pub const DEFAULT_SCHEME: &str = "kbi";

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
}
