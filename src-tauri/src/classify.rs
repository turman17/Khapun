//! Classify clipboard text as a single URL, a list of existing files, or text.

use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Classification {
    Text,
    Link(String),
    File(Vec<PathBuf>),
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
            return Classification::File(paths);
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
    let path = if let Some(value) = text.strip_prefix("file://") {
        PathBuf::from(percent_decode(value)?)
    } else {
        PathBuf::from(text)
    };
    (path.is_absolute() && path.exists()).then_some(path)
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
}
