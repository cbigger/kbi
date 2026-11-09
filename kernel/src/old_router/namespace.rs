/// Prefix a tool/resource/prompt name with a server namespace.
///
/// Example: `prefix("postgres", "query", "/")` → `"postgres/query"`
pub fn prefix(server: &str, name: &str, separator: &str) -> String {
    format!("{server}{separator}{name}")
}

/// Strip the namespace prefix from a name, returning `(server, local_name)`.
///
/// Example: `strip("postgres/query", "/")` → `Some(("postgres", "query"))`
pub fn strip<'a>(namespaced: &'a str, separator: &str) -> Option<(&'a str, &'a str)> {
    namespaced.split_once(separator)
}

/// Extract just the server namespace from a namespaced name.
///
/// Example: `server_of("postgres/query", "/")` → `Some("postgres")`
pub fn server_of<'a>(namespaced: &'a str, separator: &str) -> Option<&'a str> {
    strip(namespaced, separator).map(|(server, _)| server)
}

/// Extract just the local name from a namespaced name.
///
/// Example: `local_name("postgres/query", "/")` → `Some("query")`
pub fn local_name<'a>(namespaced: &'a str, separator: &str) -> Option<&'a str> {
    strip(namespaced, separator).map(|(_, name)| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_and_strip_roundtrip() {
        let namespaced = prefix("postgres", "query", "/");
        assert_eq!(namespaced, "postgres/query");

        let (server, name) = strip(&namespaced, "/").unwrap();
        assert_eq!(server, "postgres");
        assert_eq!(name, "query");
    }

    #[test]
    fn strip_no_separator() {
        assert_eq!(strip("plain_name", "/"), None);
    }

    #[test]
    fn nested_separator() {
        // Only splits on first occurrence.
        let (server, name) = strip("github/repos/list", "/").unwrap();
        assert_eq!(server, "github");
        assert_eq!(name, "repos/list");
    }

    #[test]
    fn server_of_and_local_name() {
        assert_eq!(server_of("postgres/query", "/"), Some("postgres"));
        assert_eq!(local_name("postgres/query", "/"), Some("query"));
        assert_eq!(server_of("no_namespace", "/"), None);
    }
}
