//! Fallbacks for minimal Linux desktops that have no XDG file-chooser portal.
//! The remote transfer picker uses them when the platform file chooser is unavailable.

#[cfg(target_os = "linux")]
pub fn choose_directory_with_zenity() -> Result<Option<std::path::PathBuf>, String> {
    // Zenity 4's GTK file picker no longer accepts --filename or --title on all builds.
    let output = std::process::Command::new("zenity")
        .args(["--file-selection", "--directory"])
        .output()
        .map_err(|_| "Install zenity or enable the desktop file chooser".to_string())?;
    if output.status.success() {
        let value = String::from_utf8(output.stdout)
            .map_err(|_| "The chosen path is not valid UTF-8".to_string())?;
        let value = value.trim_end_matches(['\r', '\n']);
        if value.is_empty() {
            return Err("Directory picker returned no path".into());
        }
        Ok(Some(std::path::PathBuf::from(value)))
    } else if output.status.code() == Some(1) {
        Ok(None)
    } else {
        Err("System directory picker failed to start; check the desktop environment or install zenity".into())
    }
}

#[cfg(target_os = "linux")]
pub fn choose_upload_with_zenity() -> Result<Option<Vec<std::path::PathBuf>>, String> {
    let output = std::process::Command::new("zenity")
        .arg("--file-selection")
        .output()
        .map_err(|_| "Could not open the system file picker".to_string())?;
    if output.status.success() {
        let value = String::from_utf8(output.stdout)
            .map_err(|_| "The selected path is not valid UTF-8".to_string())?;
        let value = value.trim_end_matches(['\r', '\n']);
        if value.is_empty() {
            Err("The file picker returned no path".to_string())
        } else {
            Ok(Some(vec![std::path::PathBuf::from(value)]))
        }
    } else if output.status.code() == Some(1) {
        Ok(None)
    } else {
        Err("Could not open the system file picker".to_string())
    }
}
