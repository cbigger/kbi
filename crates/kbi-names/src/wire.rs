//! Wire names for tools and prompts (ADR-0013 d1 to d11).
//!
//! A name that is valid on the wire and fits the budget passes through as
//! `<server>__<name>`. Any other name is mapped deterministically: characters
//! outside `[A-Za-z0-9_-]` become `_`, a suffix `_<h>` is appended (the first
//! hex characters of SHA-256 of the original name), and the readable part is
//! truncated to fit. The mapping depends only on the server and original name.

use sha2::{Digest, Sha256};
use thiserror::Error;

/// Separator between server and tool or prompt name.
pub const SEPARATOR: &str = "__";
/// Default wire-name budget (ADR-0013 d8).
pub const DEFAULT_MAX_WIRE_NAME: usize = 64;
/// Smallest budget the kernel accepts: room for the longest server name and the
/// 12-character collision hash (ADR-0013 d8 as amended by ADR-0022 d8).
pub const MIN_WIRE_NAME: usize = 34;
/// Hash length for mapped names.
pub const HASH_LEN: usize = 6;
/// Hash length used when a mapped name collides (ADR-0013 d5).
pub const COLLISION_HASH_LEN: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WireError {
    #[error("wire-name budget {max} is below the minimum {MIN_WIRE_NAME}")]
    BudgetTooSmall { max: usize },
    #[error("a mapped name for server {server:?} cannot fit a budget of {max}")]
    DoesNotFit { server: String, max: usize },
}

/// Whether `c` may appear in a wire name.
fn is_wire_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// Whether `original` passes through unchanged under `server` and `max`.
pub fn passes_through(server: &str, original: &str, max: usize) -> bool {
    !original.is_empty()
        && original.chars().all(is_wire_char)
        && server.len() + SEPARATOR.len() + original.len() <= max
}

/// The first `len` lowercase hex characters of SHA-256 of `original`.
fn hash_prefix(original: &str, len: usize) -> String {
    let digest = Sha256::digest(original.as_bytes());
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    hex.truncate(len);
    hex
}

/// Wire name for a tool or prompt with the default hash length.
pub fn wire_name(server: &str, original: &str, max: usize) -> Result<String, WireError> {
    wire_name_with_hash(server, original, max, HASH_LEN)
}

/// Wire name with an explicit hash length, used for the collision fallback.
/// Names that pass through are returned unchanged regardless of `hash_len`.
pub fn wire_name_with_hash(
    server: &str,
    original: &str,
    max: usize,
    hash_len: usize,
) -> Result<String, WireError> {
    if max < MIN_WIRE_NAME {
        return Err(WireError::BudgetTooSmall { max });
    }
    if passes_through(server, original, max) {
        return Ok(format!("{server}{SEPARATOR}{original}"));
    }
    mapped(server, original, max, hash_len)
}

/// The mapped form, ignoring the pass-through rule. Used for collisions where
/// a name that would pass through must be distinguished (ADR-0013 d5).
pub fn mapped(
    server: &str,
    original: &str,
    max: usize,
    hash_len: usize,
) -> Result<String, WireError> {
    let hash = hash_prefix(original, hash_len);
    let readable: String = original
        .chars()
        .map(|c| if is_wire_char(c) { c } else { '_' })
        .collect();

    let prefix_len = server.len() + SEPARATOR.len();
    if prefix_len + hash.len() > max {
        return Err(WireError::DoesNotFit {
            server: server.to_string(),
            max,
        });
    }
    // Room for "<readable>_" before the hash.
    let room = max - prefix_len - hash.len();
    if readable.is_empty() || room < 2 {
        // Empty name, or no room for a readable part: the hash alone.
        return Ok(format!("{server}{SEPARATOR}{hash}"));
    }
    let keep = readable.len().min(room - 1);
    Ok(format!("{server}{SEPARATOR}{}_{hash}", &readable[..keep]))
}

/// Readable display form used in logs, audit records and CLI output.
pub fn display_name(server: &str, original: &str) -> String {
    format!("{server}/{original}")
}

/// Fallback split of a wire name on the first separator, used only when the
/// routing table has no entry (ADR-0013 d10). Server names contain no
/// underscore, so the server part is unambiguous.
pub fn split_fallback(wire: &str) -> Option<(&str, &str)> {
    wire.split_once(SEPARATOR)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX: usize = DEFAULT_MAX_WIRE_NAME;

    #[test]
    fn valid_names_pass_through() {
        assert_eq!(
            wire_name("postgres", "query", MAX).unwrap(),
            "postgres__query"
        );
        assert_eq!(
            wire_name("pg", "list_tables", MAX).unwrap(),
            "pg__list_tables"
        );
        assert_eq!(
            wire_name("pg", "_private-x", MAX).unwrap(),
            "pg___private-x"
        );
    }

    #[test]
    fn dotted_names_are_mapped() {
        let w = wire_name("myserver", "admin.tools.list", MAX).unwrap();
        let h = hash_prefix("admin.tools.list", HASH_LEN);
        assert_eq!(w, format!("myserver__admin_tools_list_{h}"));
        assert!(w.len() <= MAX);
        assert!(w.chars().all(is_wire_char));
    }

    #[test]
    fn mapping_is_deterministic_and_distinguishes_originals() {
        let a = wire_name("s", "a.b", MAX).unwrap();
        let b = wire_name("s", "a.b", MAX).unwrap();
        let c = wire_name("s", "a/b", MAX).unwrap();
        assert_eq!(a, b);
        // Same readable form, different originals, different hashes.
        assert_ne!(a, c);
        // A valid name "a_b" passes through and differs from both.
        assert_eq!(wire_name("s", "a_b", MAX).unwrap(), "s__a_b");
    }

    #[test]
    fn long_names_are_truncated_to_fit() {
        let long = "x".repeat(100);
        let w = wire_name("postgres", &long, MAX).unwrap();
        assert_eq!(w.len(), MAX);
        assert!(w.starts_with("postgres__xxx"));
        assert!(w.ends_with(&format!("_{}", hash_prefix(&long, HASH_LEN))));
    }

    #[test]
    fn non_ascii_characters_become_single_underscores() {
        let w = wire_name("s", "café", MAX).unwrap();
        assert!(w.starts_with("s__caf__") || w.starts_with("s__caf_"));
        assert!(w.is_ascii());
        // One code point, one underscore.
        assert_eq!(w, format!("s__caf__{}", hash_prefix("café", HASH_LEN)));
    }

    #[test]
    fn empty_name_maps_to_hash_alone() {
        assert_eq!(
            wire_name("s", "", MAX).unwrap(),
            format!("s__{}", hash_prefix("", HASH_LEN))
        );
    }

    #[test]
    fn budget_rules() {
        assert_eq!(
            wire_name("s", "x", 33),
            Err(WireError::BudgetTooSmall { max: 33 })
        );
        // Longest server at the minimum budget still maps with the default hash.
        let server = "a".repeat(crate::SERVER_NAME_MAX);
        let w = wire_name(&server, "some.tool.name", MIN_WIRE_NAME).unwrap();
        assert!(w.len() <= MIN_WIRE_NAME);
        // The 12-character collision hash also fits a 20-character server at the minimum.
        let c = wire_name_with_hash(&server, "some.tool.name", MIN_WIRE_NAME, COLLISION_HASH_LEN)
            .unwrap();
        assert!(c.len() <= MIN_WIRE_NAME, "{c}");
        let c = mapped(&server, "query", MIN_WIRE_NAME, COLLISION_HASH_LEN).unwrap();
        assert!(c.len() <= MIN_WIRE_NAME, "{c}");
    }

    #[test]
    fn collision_fallback_uses_longer_hash() {
        let w = mapped("s", "query", MAX, COLLISION_HASH_LEN).unwrap();
        assert_eq!(
            w,
            format!("s__query_{}", hash_prefix("query", COLLISION_HASH_LEN))
        );
    }

    #[test]
    fn split_and_display() {
        assert_eq!(
            split_fallback("postgres__query"),
            Some(("postgres", "query"))
        );
        assert_eq!(split_fallback("pg___private"), Some(("pg", "_private")));
        assert_eq!(split_fallback("nosep"), None);
        assert_eq!(display_name("postgres", "query"), "postgres/query");
    }

    #[test]
    fn known_hash_value() {
        // SHA-256("abc") = ba7816bf...
        assert_eq!(hash_prefix("abc", 6), "ba7816");
    }
}
