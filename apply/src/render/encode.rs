//! Per-directive encoders (ADR-0008 d7, d8).
//!
//! A unit file is built from directives whose names are compile-time
//! constants chosen by the templates in [`super::unit`]. Values reach a unit
//! only as [`Encoded`], and an [`Encoded`] can only be made here:
//!
//! - **template text**, composed from constants and already-validated names,
//!   checked once more for anything systemd would read specially;
//! - **numbers, sizes and percentages**, formatted from their typed form;
//! - **address ranges and capabilities**, formatted from their parsed form;
//! - **quoted strings**: command-line words, `Environment=` assignments and
//!   paths. Each is double-quoted, with `\` and `"` escaped, `%` written as
//!   `%%`, `$` as `$$` on command lines, and `:` as `\:` in bind paths.
//!
//! A control character, which systemd would read as the end of a line or as
//! an escape, is never written: the value is refused instead. Requests with
//! control characters are already refused by the envelope check; the
//! encoders do not rely on it.

use std::fmt::Write as _;
use std::net::IpAddr;
use std::path::Path;

use crate::requests::{parse_range, valid_abs_path, valid_env_key, CAPABILITIES};

/// A value ready to be written after `Key=`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encoded(String);

impl Encoded {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn refuse_control(what: &str, s: &str) -> Result<(), String> {
    match s.chars().find(|c| c.is_control()) {
        Some(c) => Err(format!(
            "{what} contains the control character U+{:04X}, which cannot be written into a unit",
            u32::from(c)
        )),
        None => Ok(()),
    }
}

/// Text from a template: constants and validated names only. Checked again:
/// only plain characters, and `%` only as the specifiers `%i` (instance) and
/// `%d` (credentials directory), which the templates use deliberately.
pub fn template(text: impl Into<String>) -> Result<Encoded, String> {
    let text = text.into();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let plain = c.is_ascii_alphanumeric() || " _./:@=,~-".contains(c);
        if c == '%' {
            match chars.next() {
                Some('i' | 'd') => {}
                _ => {
                    return Err(format!(
                        "template text {text:?} has an unexpected specifier"
                    ))
                }
            }
        } else if !plain {
            return Err(format!(
                "template text {text:?} has the character {c:?}, which templates never use"
            ));
        }
    }
    Ok(Encoded(text))
}

/// The fixed text of a template.
pub fn fixed(text: &'static str) -> Encoded {
    // Constants in this crate; a bad one is a programming error, caught by
    // the tests, which render every template.
    template(text).expect("a template constant is plain text")
}

pub fn number(n: impl Into<u64>) -> Encoded {
    Encoded(n.into().to_string())
}

/// A size in bytes, with a `K`, `M`, `G` or `T` suffix when it is an exact
/// multiple.
pub fn size(bytes: u64) -> Encoded {
    for (suffix, unit) in [
        ('T', 1u64 << 40),
        ('G', 1 << 30),
        ('M', 1 << 20),
        ('K', 1 << 10),
    ] {
        if bytes >= unit && bytes % unit == 0 {
            return Encoded(format!("{}{suffix}", bytes / unit));
        }
    }
    Encoded(bytes.to_string())
}

pub fn percent(n: u32) -> Encoded {
    Encoded(format!("{n}%"))
}

/// Address ranges, each re-parsed and written in canonical form.
pub fn ranges<'a>(ranges: impl IntoIterator<Item = &'a str>) -> Result<Encoded, String> {
    let mut out = Vec::new();
    for r in ranges {
        let (addr, prefix): (IpAddr, u8) =
            parse_range(r).ok_or_else(|| format!("range {r:?} is not address/prefix"))?;
        out.push(format!("{addr}/{prefix}"));
    }
    Ok(Encoded(out.join(" ")))
}

/// Capabilities from the closed set; empty for none.
pub fn capabilities(caps: &[String]) -> Result<Encoded, String> {
    for c in caps {
        if !CAPABILITIES.contains(&c.as_str()) {
            return Err(format!("capability {c} is not one kbi-apply allows"));
        }
    }
    Ok(Encoded(caps.join(" ")))
}

/// What is special inside a quoted value, by directive.
#[derive(Clone, Copy)]
struct Escapes {
    /// `$` is expanded on command lines.
    dollar: bool,
    /// `:` separates source and destination in bind directives.
    colon: bool,
}

fn quote_into(out: &mut String, s: &str, e: Escapes) {
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '%' => out.push_str("%%"),
            '$' if e.dollar => out.push_str("$$"),
            ':' if e.colon => out.push_str("\\:"),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Characters systemd refuses in an executable path, whatever the quoting
/// ("Executable path contains special characters", systemd 257).
pub const EXEC_PATH_REFUSED: [char; 3] = ['\\', '"', '\''];

/// A command line: an absolute executable path, then its arguments, each a
/// quoted word. The executable is a path, so no word can be read as one of
/// systemd's command prefixes (`-`, `@`, `+`, `!`, `:`).
pub fn command(executable: &Path, args: &[impl AsRef<str>]) -> Result<Encoded, String> {
    let exe = executable
        .to_str()
        .ok_or_else(|| format!("{} is not UTF-8", executable.display()))?;
    if !valid_abs_path(exe) {
        return Err(format!("{exe:?} is not an absolute, normalized path"));
    }
    refuse_control("the executable path", exe)?;
    if exe.contains(EXEC_PATH_REFUSED) {
        return Err(format!(
            "the executable path {exe:?} contains a quote or backslash, which systemd refuses"
        ));
    }
    let words = Escapes {
        dollar: true,
        colon: false,
    };
    let mut out = String::new();
    quote_into(&mut out, exe, words);
    for a in args {
        let a = a.as_ref();
        refuse_control("an argument", a)?;
        out.push(' ');
        quote_into(&mut out, a, words);
    }
    Ok(Encoded(out))
}

/// One `Environment=` assignment, `"KEY=value"`. The key is checked against
/// its grammar again.
pub fn environment(key: &str, value: &str) -> Result<Encoded, String> {
    if !valid_env_key(key) {
        return Err(format!(
            "environment key {key:?} must match [A-Z_][A-Z0-9_]*"
        ));
    }
    refuse_control(&format!("the value of {key}"), value)?;
    let mut out = String::new();
    quote_into(
        &mut out,
        &format!("{key}={value}"),
        Escapes {
            dollar: false,
            colon: false,
        },
    );
    Ok(Encoded(out))
}

/// A path for `BindPaths=` or `BindReadOnlyPaths=`, bound onto itself.
/// Re-checked against the path grammar before it is written.
pub fn bind_path(path: &str) -> Result<Encoded, String> {
    if !valid_abs_path(path) {
        return Err(format!("path {path:?} must be absolute and normalized"));
    }
    refuse_control("a path", path)?;
    let mut out = String::new();
    quote_into(
        &mut out,
        path,
        Escapes {
            dollar: false,
            colon: true,
        },
    );
    Ok(Encoded(out))
}

/// A comment line's text. Comments carry only template text and validated
/// request values, but a line break would end the comment, so control
/// characters are refused here too.
pub fn comment(text: &str) -> Result<String, String> {
    refuse_control("a comment", text)?;
    Ok(format!("# {text}"))
}

enum Line {
    Comment(String),
    Directive(&'static str, Encoded),
}

/// A unit file: sections of directives, in template order.
#[derive(Default)]
pub struct UnitFile {
    header: Vec<String>,
    sections: Vec<(&'static str, Vec<Line>)>,
}

impl UnitFile {
    /// Comment lines at the top of the file.
    pub fn header(&mut self, text: &str) -> Result<(), String> {
        self.header.push(comment(text)?);
        Ok(())
    }

    /// Start a section, such as `Unit` or `Service`.
    pub fn section(&mut self, name: &'static str) {
        self.sections.push((name, Vec::new()));
    }

    fn lines(&mut self) -> &mut Vec<Line> {
        &mut self
            .sections
            .last_mut()
            .expect("a directive belongs to a section")
            .1
    }

    pub fn set(&mut self, key: &'static str, value: Encoded) {
        self.lines().push(Line::Directive(key, value));
    }

    /// A comment inside the current section.
    pub fn note(&mut self, text: &'static str) {
        let line = comment(text).expect("a template constant is plain text");
        self.lines().push(Line::Comment(line));
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        for h in &self.header {
            let _ = writeln!(out, "{h}");
        }
        for (i, (name, lines)) in self.sections.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            let _ = writeln!(out, "[{name}]");
            for line in lines {
                match line {
                    Line::Comment(c) => {
                        let _ = writeln!(out, "{c}");
                    }
                    Line::Directive(k, v) => {
                        let _ = writeln!(out, "{k}={}", v.as_str());
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_escapes_what_systemd_reads_specially() {
        let c = command(
            Path::new("/opt/x y/bin"),
            &[
                "a b",
                "100%",
                "$HOME",
                "q\"q",
                "back\\slash",
                ";",
                "-x",
                "@y",
                "+z",
                "!w",
            ],
        )
        .unwrap();
        assert_eq!(
            c.as_str(),
            r#""/opt/x y/bin" "a b" "100%%" "$$HOME" "q\"q" "back\\slash" ";" "-x" "@y" "+z" "!w""#
        );
        let e = environment("GREETING", "50% of $USER: \"hi\" \\o/").unwrap();
        assert_eq!(
            e.as_str(),
            r#""GREETING=50%% of $USER: \"hi\" \\o/""#,
            "no $ expansion in Environment="
        );
        assert_eq!(
            bind_path("/srv/a:b %x").unwrap().as_str(),
            r#""/srv/a\:b %%x""#
        );
    }

    #[test]
    fn control_characters_and_bad_values_are_refused() {
        for bad in ["a\nb", "a\rb", "a\tb", "a\u{0}b", "a\u{85}b", "a\u{7f}b"] {
            assert!(command(Path::new("/bin/x"), &[bad]).is_err(), "{bad:?}");
            assert!(environment("K", bad).is_err(), "{bad:?}");
            assert!(bind_path(&format!("/srv/{bad}")).is_err(), "{bad:?}");
            assert!(comment(bad).is_err(), "{bad:?}");
        }
        for bad in ["/opt/a\\b", "/opt/\"q\"", "/opt/'s'"] {
            assert!(command(Path::new(bad), &[] as &[&str]).is_err(), "{bad}");
        }
        assert!(command(Path::new("relative/x"), &[] as &[&str]).is_err());
        assert!(command(Path::new("/srv/../bin/sh"), &[] as &[&str]).is_err());
        assert!(environment("lower", "x").is_err());
        assert!(environment("A\nExecStartPre", "x").is_err());
        assert!(bind_path("/srv/../etc").is_err() && bind_path("srv").is_err());
        assert!(capabilities(&["CAP_SYS_ADMIN".into()]).is_err());
        assert!(ranges(["10.0.0.0/33"]).is_err());
    }

    #[test]
    fn template_text_allows_only_the_specifiers_templates_use() {
        assert!(template("/run/kbi/agents/%i/notes.sock").is_ok());
        assert!(template("KBI_CONFIG=%d/config").is_ok());
        for bad in ["%h", "50%", "a\"b", "a\\b", "a\nb", "a b$c", "x;y", "%"] {
            assert!(template(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn typed_values_are_formatted_from_their_typed_form() {
        assert_eq!(size(1 << 30).as_str(), "1G");
        assert_eq!(size(768 << 20).as_str(), "768M");
        assert_eq!(size(1 << 40).as_str(), "1T");
        assert_eq!(size(16 * 1024 * 1024 + 1).as_str(), "16777217");
        assert_eq!(percent(50).as_str(), "50%");
        assert_eq!(
            ranges(["127.0.0.1/32", "::1/128", "fd00:0::0/8"])
                .unwrap()
                .as_str(),
            "127.0.0.1/32 ::1/128 fd00::/8"
        );
    }

    #[test]
    fn units_are_written_section_by_section() {
        let mut u = UnitFile::default();
        u.header("GENERATED BY kbi-apply").unwrap();
        u.section("Unit");
        u.set("Description", fixed("KBI"));
        u.section("Service");
        u.note("--- Limits ---");
        u.set("TasksMax", number(64u32));
        assert_eq!(
            u.text(),
            "# GENERATED BY kbi-apply\n[Unit]\nDescription=KBI\n\n[Service]\n# --- Limits ---\nTasksMax=64\n"
        );
    }
}
