//! `kbi server reset <server> [--agent <user>]`: clear a server's failed
//! units, so systemd starts it again on the next connection (ADR-0017 d11).
//!
//! Runs as root: `systemctl reset-failed` on the server's socket and
//! service, then `systemctl start` on the socket. A socket-activated server
//! that hits its start limit leaves its socket failed and not listening, so
//! clearing the failure alone would not make it reachable again. The kernel
//! names this command in its error when a server has hit its start limit.

use std::process::{Command, ExitCode};

/// The units to reset, or why the arguments are wrong.
pub fn reset_units(server: &str, agent: Option<&str>) -> Result<Vec<String>, String> {
    kbi_names::validate_server_name(server).map_err(|e| format!("server {server:?}: {e}"))?;
    if let Some(user) = agent {
        kbi_names::validate_username(user).map_err(|e| format!("agent {user:?}: {e}"))?;
    }
    let base = kbi_names::derived::server_unit(server, agent)
        .ok_or_else(|| format!("{server} runs one instance per agent: add --agent <user>"))?;
    Ok(vec![format!("{base}.socket"), format!("{base}.service")])
}

/// Parse `reset <server> [--agent <user>]`.
pub fn parse_reset(args: &[String]) -> Result<(String, Option<String>), String> {
    match args {
        [server] => Ok((server.clone(), None)),
        [server, flag, user] if flag == "--agent" => Ok((server.clone(), Some(user.clone()))),
        _ => Err("usage: kbi server reset <server> [--agent <user>]".into()),
    }
}

pub fn run(args: &[String]) -> ExitCode {
    let parsed = match args {
        [verb, rest @ ..] if verb == "reset" => parse_reset(rest),
        _ => Err("usage: kbi server reset <server> [--agent <user>]".into()),
    };
    let units = parsed.and_then(|(server, agent)| reset_units(&server, agent.as_deref()));
    let units = match units {
        Ok(units) => units,
        Err(e) => {
            eprintln!("kbi server: {e}");
            return ExitCode::from(2);
        }
    };
    // SAFETY: geteuid cannot fail.
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("kbi server reset: must be run as root");
        return ExitCode::FAILURE;
    }
    let socket = &units[0];
    let steps: [(&str, &[String]); 2] = [
        ("reset-failed", &units[..]),
        ("start", std::slice::from_ref(socket)),
    ];
    for (verb, targets) in steps {
        match Command::new("systemctl").arg(verb).args(targets).status() {
            Ok(status) if status.success() => {}
            Ok(status) => {
                eprintln!("kbi server reset: systemctl {verb} exited with {status}");
                return ExitCode::FAILURE;
            }
            Err(e) => {
                eprintln!("kbi server reset: cannot run systemctl: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    println!("reset {}; started {socket}", units.join(" "));
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn units_for_each_kind_of_server() {
        assert_eq!(
            reset_units("postgres", None).unwrap(),
            ["kbi-mcp-postgres.socket", "kbi-mcp-postgres.service"]
        );
        assert_eq!(
            reset_units("core-fs", Some("alice")).unwrap(),
            ["kbi-core-fs@alice.socket", "kbi-core-fs@alice.service"]
        );
        assert_eq!(
            reset_units("agent-gw", None).unwrap()[1],
            "kbi-agent-gw.service"
        );
        assert!(reset_units("core-fs", None)
            .unwrap_err()
            .contains("--agent"));
        assert!(reset_units("Bad_Name", None).is_err());
        assert!(reset_units("core-fs", Some("../x")).is_err());
    }

    #[test]
    fn arguments() {
        assert_eq!(
            parse_reset(&args(&["postgres"])).unwrap(),
            ("postgres".into(), None)
        );
        assert_eq!(
            parse_reset(&args(&["core-fs", "--agent", "alice"])).unwrap(),
            ("core-fs".into(), Some("alice".into()))
        );
        assert!(parse_reset(&args(&[])).is_err());
        assert!(parse_reset(&args(&["a", "--user", "b"])).is_err());
    }
}
