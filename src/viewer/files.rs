//! Which files count as images, and in what order they are browsed.

use super::*;

pub(super) const SUPPORTED_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "bmp", "gif", "webp", "ico", "tif", "tiff",
];

pub(super) fn is_supported_image(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|s| s.to_str())
            .map(|ext| SUPPORTED_EXTS.contains(&ext.to_ascii_lowercase().as_str()))
            .unwrap_or(false)
}

pub(super) fn list_images_in_dir(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_supported_image(p))
        .collect();
    sort_naturally(files)
}

/// Explorer-style ordering (`2.jpg` before `10.jpg`).
pub(super) fn sort_naturally(files: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut keyed: Vec<(Vec<u16>, PathBuf)> = files
        .into_iter()
        .map(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            (to_wide(&name), p)
        })
        .collect();
    keyed.sort_by(|a, b| {
        unsafe { StrCmpLogicalW(a.0.as_ptr(), b.0.as_ptr()) }
            .cmp(&0)
            .then_with(|| a.1.cmp(&b.1))
    });
    keyed.into_iter().map(|(_, p)| p).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::scratch;

    fn names(files: Vec<PathBuf>) -> Vec<String> {
        files.iter().map(|p| p.display().to_string()).collect()
    }

    #[test]
    fn numbers_sort_by_value() {
        let files = ["10.jpg", "2.jpg", "img12.png", "img3.png", "1.jpg"];
        let sorted = sort_naturally(files.iter().map(PathBuf::from).collect());
        assert_eq!(
            names(sorted),
            ["1.jpg", "2.jpg", "10.jpg", "img3.png", "img12.png"]
        );
    }

    #[test]
    fn only_existing_files_with_image_extensions_count() {
        let upper = scratch("A.JPG");
        let text = scratch("c.txt");
        std::fs::write(&upper, b"").unwrap();
        std::fs::write(&text, b"").unwrap();
        assert!(is_supported_image(&upper));
        assert!(!is_supported_image(&text));
        assert!(!is_supported_image(&scratch("missing.png")));
        let _ = std::fs::remove_file(upper);
        let _ = std::fs::remove_file(text);
    }
}
