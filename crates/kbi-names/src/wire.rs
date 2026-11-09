//! Wire names for tools and prompts (ADR-0013 d1 to d11).
//!
//! A name that is valid on the wire and fits the budget passes through as
//! `<server>__<name>`. Any other name is mapped deterministically: characters
//! outside `[A-Za-z0-9_-]` become `_`, a suffix `_<h>` is appended (the first
//! hex characters of SHA-256 of the original name), and the readable part is
//! truncated to fit. The mapping depends only on the server and original name.

use sha2::{Digest, Sha256};
use thiserror::Error;

/// Default separator between server and tool or prompt name (ADR-0004 d6).
pub const SEPARATOR: &str = "__";
/// Default wire-name budget (ADR-0013 d8).
pub const DEFAULT_MAX_WIRE_NAME: usize = 64;
/// Hash length for mapped names.
pub const HASH_LEN: usize = 6;
/// Hash length used when a mapped name collides (ADR-0013 d5).
pub const COLLISION_HASH_LEN: usize = 12;
/// Smallest budget accepted with the default separator: room for the longest
/// server name and the 12-character collision hash (ADR-0013 d8 as amended by
/// ADR-0022 d8). See [`min_wire_name`] for other separators.
pub const MIN_WIRE_NAME: usize = crate::SERVER_NAME_MAX + SEPARATOR.len() + COLLISION_HASH_LEN;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WireError {
    #[error("wire-name budget {max} is below the minimum {min}")]
    BudgetTooSmall { max: usize, min: usize },
    #[error("a mapped name for server {server:?} cannot fit a budget of {max}")]
    DoesNotFit { server: String, max: usize },
    #[error("invalid separator {separator:?}: {reason}")]
    InvalidSeparator {
        separator: String,
        reason: &'static str,
    },
}

/// Whether `c` may appear in a wire name.
fn is_wire_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// Whether `c` may appear in a server name (ADR-0004 d2).
fn is_server_name_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'
}

/// Check a separator (ADR-0004 d6): wire characters only, and at least one
/// character that cannot appear in a server name, so that the server part of a
/// wire name is unambiguous.
pub fn validate_separator(separator: &str) -> Result<(), WireError> {
    let invalid = |reason| {
        Err(WireError::InvalidSeparator {
            separator: separator.to_string(),
            reason,
        })
    };
    if separator.is_empty() {
        return invalid("must not be empty");
    }
    if !separator.chars().all(is_wire_char) {
        return invalid("may use only letters, digits, '_' and '-'");
    }
    if separator.chars().all(is_server_name_char) {
        return invalid(
            "must contain a character that cannot appear in a server name, such as '_'",
        );
    }
    Ok(())
}

/// The smallest budget that fits every server name with `separator` and the
/// collision hash.
pub fn min_wire_name(separator: &str) -> usize {
    crate::SERVER_NAME_MAX + separator.len() + COLLISION_HASH_LEN
}

/// A validated separator and budget, as configured in kernel.toml.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireFormat {
    separator: String,
    max: usize,
}

impl Default for WireFormat {
    fn default() -> Self {
        WireFormat {
            separator: SEPARATOR.to_string(),
            max: DEFAULT_MAX_WIRE_NAME,
        }
    }
}

impl WireFormat {
    pub fn new(separator: impl Into<String>, max: usize) -> Result<Self, WireError> {
        let separator = separator.into();
        validate_separator(&separator)?;
        let min = min_wire_name(&separator);
        if max < min {
            return Err(WireError::BudgetTooSmall { max, min });
        }
        Ok(WireFormat { separator, max })
    }

    pub fn separator(&self) -> &str {
        &self.separator
    }

    pub fn max(&self) -> usize {
        self.max
    }

    /// Whether `original` passes through unchanged.
    pub fn passes_through(&self, server: &str, original: &str) -> bool {
        !original.is_empty()
            && original.chars().all(is_wire_char)
            && server.len() + self.separator.len() + original.len() <= self.max
    }

    /// Wire name with the default hash length.
    pub fn name(&self, server: &str, original: &str) -> Result<String, WireError> {
        self.name_with_hash(server, original, HASH_LEN)
    }

    /// Wire name with an explicit hash length, used for the collision
    /// fallback. Names that pass through are unchanged whatever `hash_len` is.
    pub fn name_with_hash(
        &self,
        server: &str,
        original: &str,
        hash_len: usize,
    ) -> Result<String, WireError> {
        if self.passes_through(server, original) {
            return Ok(format!("{server}{}{original}", self.separator));
        }
        self.mapped(server, original, hash_len)
    }

    /// The mapped form, ignoring the pass-through rule. Used for collisions
    /// where a name that would pass through must be distinguished (ADR-0013 d5).
    pub fn mapped(
        &self,
        server: &str,
        original: &str,
        hash_len: usize,
    ) -> Result<String, WireError> {
        let sep = &self.separator;
        let hash = hash_prefix(original, hash_len);
        let readable: String = original
            .chars()
            .map(|c| if is_wire_char(c) { c } else { '_' })
            .collect();

        let prefix_len = server.len() + sep.len();
        if prefix_len + hash.len() > self.max {
            return Err(WireError::DoesNotFit {
                server: server.to_string(),
                max: self.max,
            });
        }
        // Room for "<readable>_" before the hash.
        let room = self.max - prefix_len - hash.len();
        if readable.is_empty() || room < 2 {
            // Empty name, or no room for a readable part: the hash alone.
            return Ok(format!("{server}{sep}{hash}"));
        }
        let keep = readable.len().min(room - 1);
        Ok(format!("{server}{sep}{}_{hash}", &readable[..keep]))
    }

    /// Fallback split on the first separator, used only when the routing
    /// table has no entry (ADR-0013 d10).
    pub fn split_fallback<'a>(&self, wire: &'a str) -> Option<(&'a str, &'a str)> {
        wire.split_once(self.separator.as_str())
    }
}

/// The default-separator format with budget `max`, or `BudgetTooSmall`.
fn default_format(max: usize) -> Result<WireFormat, WireError> {
    WireFormat::new(SEPARATOR, max)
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

/// Whether `original` passes through unchanged with the default separator.
pub fn passes_through(server: &str, original: &str, max: usize) -> bool {
    WireFormat {
        separator: SEPARATOR.to_string(),
        max,
    }
    .passes_through(server, original)
}

/// Wire name with the default separator and hash length.
pub fn wire_name(server: &str, original: &str, max: usize) -> Result<String, WireError> {
    default_format(max)?.name(server, original)
}

/// Wire name with the default separator and an explicit hash length.
pub fn wire_name_with_hash(
    server: &str,
    original: &str,
    max: usize,
    hash_len: usize,
) -> Result<String, WireError> {
    default_format(max)?.name_with_hash(server, original, hash_len)
}

/// The mapped form with the default separator.
pub fn mapped(
    server: &str,
    original: &str,
    max: usize,
    hash_len: usize,
) -> Result<String, WireError> {
    WireFormat {
        separator: SEPARATOR.to_string(),
        max,
    }
    .mapped(server, original, hash_len)
}

/// Readable display form used in logs, audit records and CLI output.
pub fn display_name(server: &str, original: &str) -> String {
    format!("{server}/{original}")
}

/// Fallback split on the default separator (ADR-0013 d10).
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
            Err(WireError::BudgetTooSmall { max: 33, min: 34 })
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

    #[test]
    fn minimum_matches_adr_0022() {
        assert_eq!(MIN_WIRE_NAME, 34);
        assert_eq!(min_wire_name("__"), 34);
        assert_eq!(min_wire_name("___"), 35);
    }

    #[test]
    fn separators() {
        assert!(validate_separator("__").is_ok());
        assert!(validate_separator("_").is_ok());
        assert!(validate_separator("-X-").is_ok());
        for bad in ["", "/", ".", "--", "-", "a", "a_b c"] {
            assert!(validate_separator(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn custom_separator_format() {
        let f = WireFormat::new("___", 64).unwrap();
        assert_eq!(f.name("pg", "query").unwrap(), "pg___query");
        assert_eq!(f.split_fallback("pg___query"), Some(("pg", "query")));
        let mapped = f.name("pg", "a.b").unwrap();
        assert!(mapped.starts_with("pg___a_b_"));
        assert!(WireFormat::new("___", 34).is_err());
        assert!(WireFormat::new("/", 64).is_err());
        // The default format matches the free functions.
        let d = WireFormat::default();
        assert_eq!(
            d.name("pg", "a.b").unwrap(),
            wire_name("pg", "a.b", 64).unwrap()
        );
    }
}
