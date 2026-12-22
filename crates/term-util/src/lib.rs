//! Shared low-level helpers with no domain dependencies.

pub mod path_drop;

/// POSIX / Windows shell path quoting matching `MetroTerm/src/lib/ui/fileDrop.ts`.
#[must_use]
pub fn shell_quote_path(path: &str, windows_target: bool) -> String {
    if path.is_empty() {
        return "''".to_owned();
    }
    let safe = path.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(c, '/' | '.' | '_' | '-' | ':')
            || windows_target && c == '\\'
    });
    if safe {
        return path.to_owned();
    }
    if windows_target {
        format!("\"{}\"", path.replace('"', "\"\""))
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_paths_for_posix_and_windows() {
        assert_eq!(
            shell_quote_path("/tmp/my file.txt", false),
            "'/tmp/my file.txt'"
        );
        assert_eq!(shell_quote_path("/usr/bin/env", false), "/usr/bin/env");
        assert_eq!(shell_quote_path(r"/tmp/a\b", false), r"'/tmp/a\b'");
        assert_eq!(shell_quote_path("/tmp/it's", false), "'/tmp/it'\\''s'");
        assert_eq!(shell_quote_path("", false), "''");
        assert_eq!(shell_quote_path(r"C:\a b", true), "\"C:\\a b\"");
        assert_eq!(shell_quote_path(r"C:\a", true), r"C:\a");
    }
}
