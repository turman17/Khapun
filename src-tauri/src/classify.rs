//! Classify clipboard text as a single URL, a list of existing files, or text.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Classification {
    Text,
    Link(String),
    File(Vec<PathBuf>),
    /// Every path has an image extension: one `Image` entry per file rather
    /// than a single `File` entry with the joined paths.
    ImageFiles(Vec<PathBuf>),
}

/// Extensions the `image` crate may be able to decode, plus HEIC/HEIF (which
/// it cannot: those fall back to a `File` entry when decoding fails).
const IMAGE_EXTENSIONS: [&str; 10] = [
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "heic", "heif",
];

fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| IMAGE_EXTENSIONS.contains(&ext.to_lowercase().as_str()))
}

/// `File(paths)`, or `ImageFiles(paths)` when every path has an image extension.
pub fn classify_paths(paths: Vec<PathBuf>) -> Classification {
    if !paths.is_empty() && paths.iter().all(|p| is_image_path(p)) {
        Classification::ImageFiles(paths)
    } else {
        Classification::File(paths)
    }
}

pub fn classify(text: &str) -> Classification {
    let trimmed = text.trim();
    if is_single_url(trimmed) {
        return Classification::Link(trimmed.to_owned());
    }
    let lines: Vec<_> = trimmed.lines().map(str::trim).collect();
    if !lines.is_empty() {
        let paths: Option<Vec<_>> = lines.iter().map(|line| parse_existing_path(line)).collect();
        if let Some(paths) = paths {
            return classify_paths(paths);
        }
    }
    Classification::Text
}

fn is_single_url(text: &str) -> bool {
    if text.chars().any(char::is_whitespace) {
        return false;
    }
    if let Some(rest) = text
        .strip_prefix("http://")
        .or_else(|| text.strip_prefix("https://"))
    {
        let host = rest
            .split('/')
            .next()
            .unwrap_or_default()
            .split('?')
            .next()
            .unwrap_or_default();
        return !host.is_empty() && host.contains('.') || host == "localhost";
    }
    text.strip_prefix("mailto:")
        .is_some_and(|address| address.contains('@') && address.len() > 2)
}

fn parse_existing_path(text: &str) -> Option<PathBuf> {
    file_path(text).filter(|path| path.exists())
}

/// The absolute path a line names: a plain path or a `file://` URL
/// (percent-decoded). The file need not exist.
pub fn file_path(line: &str) -> Option<PathBuf> {
    let line = line.trim();
    let path = if let Some(value) = line.strip_prefix("file://") {
        let value = value.strip_prefix("localhost").unwrap_or(value);
        let value = percent_decode(value)?;
        // file:///C:/dir → C:/dir
        #[cfg(target_os = "windows")]
        let value = if value.starts_with('/') && value.get(2..3) == Some(":") {
            value[1..].to_owned()
        } else {
            value
        };
        PathBuf::from(value)
    } else {
        PathBuf::from(line)
    };
    path.is_absolute().then_some(path)
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_only_one_url() {
        assert_eq!(
            classify("  https://example.com/a  "),
            Classification::Link("https://example.com/a".into())
        );
        assert_eq!(
            classify("mailto:person@example.com"),
            Classification::Link("mailto:person@example.com".into())
        );
        assert_eq!(
            classify("see https://example.com and https://other.test"),
            Classification::Text
        );
    }

    #[test]
    fn detects_only_lists_of_existing_absolute_paths() {
        let current = std::env::current_dir().unwrap();
        let input = format!("{}\nfile://{}", current.display(), current.display());
        assert!(matches!(classify(&input), Classification::File(paths) if paths.len() == 2));
        assert_eq!(classify("relative/path"), Classification::Text);
        assert_eq!(classify("/path/that/does/not/exist"), Classification::Text);
    }

    #[test]
    fn classify_paths_detects_all_image_extensions_case_insensitively() {
        let images = vec![PathBuf::from("/a/one.JPG"), PathBuf::from("/b/two.png")];
        assert_eq!(
            classify_paths(images.clone()),
            Classification::ImageFiles(images)
        );
        assert_eq!(
            classify_paths(vec![
                PathBuf::from("/a/one.png"),
                PathBuf::from("/b/two.txt")
            ]),
            Classification::File(vec![
                PathBuf::from("/a/one.png"),
                PathBuf::from("/b/two.txt")
            ])
        );
        assert_eq!(classify_paths(vec![]), Classification::File(vec![]));
        assert_eq!(
            classify_paths(vec![PathBuf::from("/a/photo.heic")]),
            Classification::ImageFiles(vec![PathBuf::from("/a/photo.heic")])
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn file_urls_become_decoded_paths() {
        assert_eq!(
            file_path("file:///Users/x/a%20b.pdf"),
            Some(PathBuf::from("/Users/x/a b.pdf"))
        );
        assert_eq!(
            file_path("file://localhost/tmp/x"),
            Some(PathBuf::from("/tmp/x"))
        );
        assert_eq!(file_path(" /tmp/x "), Some(PathBuf::from("/tmp/x")));
        assert_eq!(file_path("relative"), None);
    }
}
