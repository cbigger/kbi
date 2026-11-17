//! Sampling and elicitation profiles, `/etc/kbi/sampling/<server>.json`
//! (architecture.md section 5; ADR-0010 d3, d17).
//!
//! The profile is the checked request without its `type`: the request was
//! parsed strictly, so it holds only the profile's own fields. It is
//! readable by the kernel through the `kbi-kernel` group.

use serde_json::Value;

use crate::layout::Layout;
use crate::outputs::FileSpec;

/// 0640 root:kbi-kernel.
const PROFILE_MODE: u32 = 0o640;

/// Render the profile of a checked `profile` request.
pub fn render(
    server: &str,
    request: &Value,
    layout: &Layout,
) -> Result<Vec<FileSpec>, Vec<String>> {
    kbi_names::validate_package_server_name(server)
        .map_err(|e| vec![format!("server {server:?}: {e}")])?;
    let Some(gid) = layout.kernel_gid else {
        return Err(vec![
            "the kbi-kernel group does not exist, and profiles are readable only through it; platform install creates it"
                .into(),
        ]);
    };
    let mut profile = request
        .as_object()
        .cloned()
        .ok_or_else(|| vec!["a profile request must be an object".to_string()])?;
    profile.remove("type");
    let mut contents = serde_json::to_vec_pretty(&Value::Object(profile))
        .map_err(|e| vec![format!("cannot write the profile: {e}")])?;
    contents.push(b'\n');
    let mut spec = FileSpec::new(
        layout.sampling_dir.join(format!("{server}.json")),
        contents,
        PROFILE_MODE,
    );
    spec.group = Some(gid);
    Ok(vec![spec])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_profile_is_the_request_without_its_type() {
        let dir = tempfile::tempdir().unwrap();
        let mut layout = Layout::under(dir.path());
        layout.kernel_gid = Some(4242);
        let req = json!({"type": "profile", "server": "sketchybot", "ring": 2,
                         "sampling_enabled": false, "elicitation_enabled": false});
        let files = render("sketchybot", &req, &layout).unwrap();
        assert_eq!(files.len(), 1);
        let f = &files[0];
        assert_eq!(f.path, dir.path().join("sampling/sketchybot.json"));
        assert_eq!((f.mode, f.group), (0o640, Some(4242)));
        let written: Value = serde_json::from_slice(&f.contents).unwrap();
        assert_eq!(
            written,
            json!({"server": "sketchybot", "ring": 2, "sampling_enabled": false, "elicitation_enabled": false})
        );
    }

    #[test]
    fn without_the_kernel_group_nothing_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::under(dir.path());
        let req = json!({"type": "profile", "server": "x"});
        let err = render("sketchybot", &req, &layout).unwrap_err();
        assert!(
            err[0].contains("kbi-kernel group does not exist"),
            "{err:?}"
        );
    }
}
