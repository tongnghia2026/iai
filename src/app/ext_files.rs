// The browser extension's files, kept current beside the program. The app
// updates only its own executable and library, while the extension has to follow
// every change of the Gemini and ChatGPT pages; a copy the user unpacked with an
// older iAi is therefore rewritten in place. The browser reads the new files when
// it next starts, or on "reload" in its extensions page.

use std::path::Path;

const MANIFEST: &str = "manifest.json";

/// Every file a new version may change (the icons stay as they are), the
/// manifest last: a copy interrupted halfway still reads as the old version and
/// is written again.
const FILES: [(&str, &str); 7] = [
    (
        "background.js",
        include_str!("../../extension/background.js"),
    ),
    (
        "content-web.js",
        include_str!("../../extension/content-web.js"),
    ),
    (
        "offscreen.html",
        include_str!("../../extension/offscreen.html"),
    ),
    ("offscreen.js", include_str!("../../extension/offscreen.js")),
    ("popup.html", include_str!("../../extension/popup.html")),
    ("popup.js", include_str!("../../extension/popup.js")),
    (MANIFEST, include_str!("../../extension/manifest.json")),
];

/// Bring `extension/` beside the running program up to this build, off this
/// thread. Nothing happens where there is no such folder.
pub fn refresh_at_startup() {
    if cfg!(test) {
        return;
    }
    std::thread::spawn(|| {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let Some(dir) = exe.parent().map(|d| d.join("extension")) else {
            return;
        };
        match refresh(&dir) {
            Ok(true) => crate::diag::note("ext", "extension files brought up to this build"),
            Ok(false) => {}
            Err(e) => crate::diag::note("ext", &format!("extension files not refreshed: {e}")),
        }
    });
}

/// Whether the files were rewritten.
fn refresh(dir: &Path) -> std::io::Result<bool> {
    let Ok(there) = std::fs::read_to_string(dir.join(MANIFEST)) else {
        return Ok(false);
    };
    let ours = FILES[FILES.len() - 1].1;
    match (version_of(&there), version_of(ours)) {
        (Some(there), Some(ours)) if there < ours => {}
        _ => return Ok(false),
    }
    for (name, text) in FILES {
        std::fs::write(dir.join(name), text)?;
    }
    Ok(true)
}

/// The version an iAi Bridge manifest states; none for any other extension.
fn version_of(manifest: &str) -> Option<Vec<u32>> {
    let json: serde_json::Value = serde_json::from_str(manifest).ok()?;
    if json.get("name")?.as_str()? != "iAi Bridge" {
        return None;
    }
    json.get("version")?
        .as_str()?
        .split('.')
        .map(|part| part.parse().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, manifest: Option<&str>) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("iai-ext-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        if let Some(text) = manifest {
            std::fs::write(dir.join(MANIFEST), text).unwrap();
        }
        dir
    }

    #[test]
    fn an_older_copy_is_rewritten_once() {
        let dir = folder("old", Some(r#"{"name":"iAi Bridge","version":"0.4.8"}"#));
        assert!(refresh(&dir).unwrap());
        for (name, text) in FILES {
            assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), text);
        }
        assert!(!refresh(&dir).unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_newer_copy_another_extension_and_an_empty_folder_are_left_alone() {
        for (name, manifest) in [
            ("new", Some(r#"{"name":"iAi Bridge","version":"99.0"}"#)),
            ("other", Some(r#"{"name":"Other","version":"0.1"}"#)),
            ("none", None),
        ] {
            let dir = folder(name, manifest);
            assert!(!refresh(&dir).unwrap(), "{name}");
            assert!(!dir.join("background.js").exists(), "{name}");
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}
