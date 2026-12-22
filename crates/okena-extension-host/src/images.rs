//! Images an extension's view shows by path.
//!
//! The view carries a revision for each; clients ask for the bytes when they
//! draw one they do not have, so a snapshot stays small.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use okena_core::extension::{MAX_VIEW_IMAGE_BYTES, encode_file_input, is_image_filename_or_mime};

use crate::permissions::{Denied, Guard};

fn resolve(guard: &Guard, path: &str, config: &serde_json::Value) -> Result<(PathBuf, std::fs::Metadata), Denied> {
    let resolved = guard.path(path, config)?;
    // The resolved name: a link called `a.png` can lead to any other file.
    if !is_image_filename_or_mime(&resolved.to_string_lossy(), "") {
        return Err(Denied::Failed(format!("`{path}` is not an image")));
    }
    let meta = std::fs::metadata(&resolved)
        .map_err(|e| Denied::Failed(format!("cannot read `{path}`: {e}")))?;
    if !meta.is_file() {
        return Err(Denied::Failed(format!("`{path}` is not a file")));
    }
    if meta.len() > MAX_VIEW_IMAGE_BYTES {
        return Err(Denied::Failed(format!(
            "`{path}` is larger than {} MB",
            MAX_VIEW_IMAGE_BYTES / (1024 * 1024)
        )));
    }
    Ok((resolved, meta))
}

/// Changes when the image at `path` does.
pub fn revision(guard: &Guard, path: &str, config: &serde_json::Value) -> Result<String, Denied> {
    let (_, meta) = resolve(guard, path, config)?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis());
    Ok(format!("{modified}-{}", meta.len()))
}

/// The image at `path` as a `data:` URI.
pub fn read(guard: &Guard, path: &str, config: &serde_json::Value) -> Result<String, String> {
    let (resolved, _) = resolve(guard, path, config).map_err(|d| d.message().to_string())?;
    let bytes = std::fs::read(&resolved).map_err(|e| format!("cannot read `{path}`: {e}"))?;
    let name = resolved.file_name().unwrap_or_default().to_string_lossy();
    encode_file_input(mime(&resolved), &name, &bytes)
}

fn mime(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "ico" => "image/x-icon",
        _ => "image/png",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::SearchPath;
    use okena_core::extension::{ExtPermissions, decode_file_input};
    use serde_json::json;

    fn guard(root: &Path) -> Guard {
        let approved = ExtPermissions {
            paths: vec![root.to_string_lossy().into_owned()],
            ..Default::default()
        };
        Guard::new(approved, SearchPath::from_env())
    }

    #[test]
    fn reads_images_under_approved_paths_only() {
        let dir = tempfile::tempdir().expect("tempdir");
        let outside = tempfile::tempdir().expect("tempdir");
        let guard = guard(dir.path());
        let at = |root: &Path, name: &str| {
            let path = root.join(name);
            std::fs::write(&path, b"\x89PNG").expect("write");
            path.to_string_lossy().into_owned()
        };

        let shot = at(dir.path(), "shot.png");
        let encoded = read(&guard, &shot, &json!({})).expect("reads");
        let decoded = decode_file_input(&encoded).expect("decodes").expect("a data URI");
        assert_eq!((decoded.mime.as_str(), decoded.bytes.as_slice()), ("image/png", &b"\x89PNG"[..]));

        let secret = at(outside.path(), "secret.png");
        assert!(matches!(revision(&guard, &secret, &json!({})), Err(Denied::Refused(_))));
        let notes = at(dir.path(), "notes.txt");
        assert!(matches!(revision(&guard, &notes, &json!({})), Err(Denied::Failed(_))));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_named_like_an_image_does_not_open_other_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let key = dir.path().join("key.txt");
        std::fs::write(&key, "secret").expect("write");
        let link = dir.path().join("a.png");
        std::os::unix::fs::symlink(&key, &link).expect("link");
        assert!(read(&guard(dir.path()), &link.to_string_lossy(), &json!({})).is_err());
    }

    #[test]
    fn the_revision_follows_the_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("a.png");
        std::fs::write(&path, "one").expect("write");
        let shown = path.to_string_lossy().into_owned();
        let first = revision(&guard(dir.path()), &shown, &json!({})).expect("rev");
        assert_eq!(revision(&guard(dir.path()), &shown, &json!({})).expect("rev"), first);
        std::fs::write(&path, "longer").expect("write");
        assert_ne!(revision(&guard(dir.path()), &shown, &json!({})).expect("rev"), first);
    }
}
