//! KBI naming rules, shared by the kernel, kbi-apply, the CLI and the system servers.
//!
//! - Server names and the shipped-name list (ADR-0004 d2, ADR-0011 d3 and d4).
//! - Username acceptance for agents (ADR-0011 d7).
//! - Names and paths derived from server and agent names (ADR-0011 d1, ADR-0020).
//! - Wire names for tools and prompts, and resource URIs (ADR-0013).

pub mod derived;
pub mod uri;
pub mod wire;

use thiserror::Error;

/// Maximum length of a server name (ADR-0004 d4, ADR-0013 d9).
pub const SERVER_NAME_MAX: usize = 20;

/// Names occupied by the shipped system servers (ADR-0011 d4).
pub const SHIPPED_SERVER_NAMES: &[&str] =
    &["policy", "registry", "sampling", "agent-gw", "core-fs"];

/// Maximum username length accepted for agents. Conservative: fits utmp and
/// common `useradd` limits. The system remains the final authority when an
/// account is created.
pub const USERNAME_MAX: usize = 31;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NameError {
    #[error("name is empty")]
    Empty,
    #[error("name is longer than {max} characters")]
    TooLong { max: usize },
    #[error("name contains invalid character {0:?}")]
    InvalidChar(char),
    #[error("name must start with {0}")]
    InvalidStart(&'static str),
    #[error("name must not end with {0:?}")]
    InvalidEnd(char),
    #[error("name contains consecutive hyphens")]
    DoubleHyphen,
    #[error("name {0:?} belongs to a shipped server")]
    Shipped(String),
}

/// Validate a server name: lowercase letters and digits with single internal
/// hyphens, starting with a letter, at most 20 characters, no underscores.
pub fn validate_server_name(name: &str) -> Result<(), NameError> {
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.len() > SERVER_NAME_MAX {
        return Err(NameError::TooLong {
            max: SERVER_NAME_MAX,
        });
    }
    let first = name.chars().next().unwrap_or_default();
    if !first.is_ascii_lowercase() {
        return Err(NameError::InvalidStart("a lowercase letter"));
    }
    for c in name.chars() {
        if !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
            return Err(NameError::InvalidChar(c));
        }
    }
    if name.ends_with('-') {
        return Err(NameError::InvalidEnd('-'));
    }
    if name.contains("--") {
        return Err(NameError::DoubleHyphen);
    }
    Ok(())
}

/// Whether `name` is one of the shipped server names.
pub fn is_shipped_server_name(name: &str) -> bool {
    SHIPPED_SERVER_NAMES.contains(&name)
}

/// Validate a server name for an installed package: the grammar, and not a
/// shipped name. Uniqueness among installed servers is checked by the caller,
/// which knows what is installed.
pub fn validate_package_server_name(name: &str) -> Result<(), NameError> {
    validate_server_name(name)?;
    if is_shipped_server_name(name) {
        return Err(NameError::Shipped(name.to_string()));
    }
    Ok(())
}

/// Validate a username for use as an agent.
///
/// KBI defines no agent grammar of its own (ADR-0011 d7). This check accepts
/// the portable form usable as a systemd `User=` value, a unit instance name
/// and a path component: a letter or underscore, then letters, digits,
/// underscores, hyphens and dots, at most 31 characters, not ending in a dot.
/// The system remains the authority when an account is created.
pub fn validate_username(name: &str) -> Result<(), NameError> {
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.len() > USERNAME_MAX {
        return Err(NameError::TooLong { max: USERNAME_MAX });
    }
    let first = name.chars().next().unwrap_or_default();
    if !(first.is_ascii_alphabetic() || first == '_') {
        return Err(NameError::InvalidStart("a letter or underscore"));
    }
    for c in name.chars() {
        if !(c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.') {
            return Err(NameError::InvalidChar(c));
        }
    }
    if name.ends_with('.') {
        return Err(NameError::InvalidEnd('.'));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_names_valid() {
        for n in [
            "postgres",
            "a",
            "github2",
            "my-server",
            "a1-b2-c3",
            "abcdefghijklmnopqrst",
        ] {
            assert_eq!(validate_server_name(n), Ok(()), "{n}");
        }
    }

    #[test]
    fn server_names_invalid() {
        assert_eq!(validate_server_name(""), Err(NameError::Empty));
        assert_eq!(
            validate_server_name("abcdefghijklmnopqrstu"),
            Err(NameError::TooLong { max: 20 })
        );
        assert!(matches!(
            validate_server_name("1abc"),
            Err(NameError::InvalidStart(_))
        ));
        assert!(matches!(
            validate_server_name("-abc"),
            Err(NameError::InvalidStart(_))
        ));
        assert_eq!(
            validate_server_name("Abc"),
            Err(NameError::InvalidStart("a lowercase letter"))
        );
        assert_eq!(
            validate_server_name("my_server"),
            Err(NameError::InvalidChar('_'))
        );
        assert_eq!(
            validate_server_name("a.b"),
            Err(NameError::InvalidChar('.'))
        );
        assert_eq!(
            validate_server_name("a/b"),
            Err(NameError::InvalidChar('/'))
        );
        assert_eq!(
            validate_server_name("../x"),
            Err(NameError::InvalidStart("a lowercase letter"))
        );
        assert_eq!(
            validate_server_name("a\nb"),
            Err(NameError::InvalidChar('\n'))
        );
        assert_eq!(
            validate_server_name("abc-"),
            Err(NameError::InvalidEnd('-'))
        );
        assert_eq!(validate_server_name("a--b"), Err(NameError::DoubleHyphen));
    }

    #[test]
    fn shipped_names() {
        for n in SHIPPED_SERVER_NAMES {
            assert_eq!(validate_server_name(n), Ok(()));
            assert_eq!(
                validate_package_server_name(n),
                Err(NameError::Shipped(n.to_string()))
            );
        }
        assert_eq!(validate_package_server_name("core-fs-alice"), Ok(()));
        assert_eq!(validate_package_server_name("kernel"), Ok(()));
    }

    #[test]
    fn usernames() {
        for n in ["alice", "claude", "root", "_svc", "a.b", "my-agent_2", "A"] {
            assert_eq!(validate_username(n), Ok(()), "{n}");
        }
        assert_eq!(validate_username(""), Err(NameError::Empty));
        assert!(matches!(
            validate_username("1abc"),
            Err(NameError::InvalidStart(_))
        ));
        assert!(matches!(
            validate_username("-abc"),
            Err(NameError::InvalidStart(_))
        ));
        assert!(matches!(
            validate_username(".hidden"),
            Err(NameError::InvalidStart(_))
        ));
        assert_eq!(validate_username("a/b"), Err(NameError::InvalidChar('/')));
        assert_eq!(validate_username("a b"), Err(NameError::InvalidChar(' ')));
        assert_eq!(validate_username("a@b"), Err(NameError::InvalidChar('@')));
        assert_eq!(
            validate_username("machine$"),
            Err(NameError::InvalidChar('$'))
        );
        assert_eq!(validate_username("abc."), Err(NameError::InvalidEnd('.')));
        assert_eq!(
            validate_username(&"a".repeat(32)),
            Err(NameError::TooLong { max: 31 })
        );
    }
}
