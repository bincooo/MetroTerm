//! Format file manager drops without interpreting paths as shell commands.
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathDropError {
    InvalidCount,
    InvalidPath,
    TooLong,
}

/// This is a paste, not a command: no trailing newline is added. POSIX quoting
/// is used for SSH and other remote transports because their shell is unknown;
/// local Windows cmd has a narrower accepted character set to avoid expansion.
pub fn format_paths(paths: &[PathBuf], windows_local: bool) -> Result<String, PathDropError> {
    if paths.is_empty() || paths.len() > 250 {
        return Err(PathDropError::InvalidCount);
    }
    let mut result = String::new();
    for path in paths {
        if !path.is_absolute() {
            return Err(PathDropError::InvalidPath);
        }
        let text = path.to_str().ok_or(PathDropError::InvalidPath)?;
        if text.chars().any(char::is_control)
            || windows_local && text.chars().any(|c| matches!(c, '%' | '!' | '^' | '"'))
        {
            return Err(PathDropError::InvalidPath);
        }
        let quoted = metroterm_sender::shell_quote_path(text, windows_local);
        // Count the separator too. Session input reserves at most 64 KiB.
        if result.len().saturating_add(quoted.len()).saturating_add(1) > 64 * 1024 {
            return Err(PathDropError::TooLong);
        }
        result.push_str(&quoted);
        result.push(' ');
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn preserves_paths_as_single_posix_arguments() {
        let input: Vec<_> = [
            "/tmp/simple",
            "/tmp/a b",
            "/tmp/o'brien",
            "/tmp/a\\b",
            "/tmp/$(touch nope)",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect();
        let formatted = format_paths(&input, false).unwrap();
        let command = format!("set -- {formatted}; printf '%s\\0' \"$@\"");
        let output = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(command)
            .output()
            .unwrap();
        assert!(output.status.success());
        let got: Vec<_> = output
            .stdout
            .split(|b| *b == 0)
            .filter(|x| !x.is_empty())
            .collect();
        let expected: Vec<_> = input
            .iter()
            .map(|p| p.to_str().unwrap().as_bytes())
            .collect();
        assert_eq!(got, expected);
    }

    #[test]
    fn rejects_entire_unsafe_or_oversized_batch() {
        assert!(format_paths(&[], false).is_err());
        assert!(format_paths(&[PathBuf::from("/tmp/%PATH%")], true).is_err());
        assert!(format_paths(&[PathBuf::from("/tmp/!name!")], true).is_err());
        assert!(format_paths(&[PathBuf::from("relative")], false).is_err());
        assert!(
            format_paths(
                &[PathBuf::from("/tmp/ok"), PathBuf::from("/tmp/\nescape")],
                false
            )
            .is_err()
        );
        assert!(format_paths(&vec![PathBuf::from("/tmp/ok"); 251], false).is_err());
        assert!(
            format_paths(
                &[PathBuf::from(format!("/tmp/{}", "x".repeat(65536)))],
                false
            )
            .is_err()
        );
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            assert!(
                format_paths(
                    &[PathBuf::from(std::ffi::OsString::from_vec(
                        b"/tmp/\xff".to_vec()
                    ))],
                    false
                )
                .is_err()
            );
        }
    }
}
