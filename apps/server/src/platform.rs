//! Platform paths and process launchers. Account data never lives beside the binary.
use std::{
    ffi::OsString,
    fs::OpenOptions,
    io,
    path::PathBuf,
    process::{Command, Stdio},
    sync::OnceLock,
};

static REVIEW_DATA_ROOT: OnceLock<PathBuf> = OnceLock::new();

fn selected_data_root(os: &str, get: impl Fn(&str) -> Option<OsString>) -> io::Result<PathBuf> {
    if let Some(root) = get("RALLYSMITH_DATA_DIR") {
        return Ok(PathBuf::from(root));
    }
    // Keep explicit legacy environments working on every platform, including test sandboxes.
    if let Some(base) = get("LOCALAPPDATA") {
        return Ok(PathBuf::from(base).join("Rallysmith"));
    }
    let home = || {
        get(if os == "windows" {
            "USERPROFILE"
        } else {
            "HOME"
        })
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("the account home directory is required"))
    };
    match os {
        "windows" => Err(io::Error::other("LOCALAPPDATA is required")),
        "macos" => Ok(home()?.join("Library/Application Support/Rallysmith")),
        "linux" => Ok(match get("XDG_DATA_HOME") {
            Some(base) => PathBuf::from(base),
            None => home()?.join(".local/share"),
        }
        .join("Rallysmith")),
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "unsupported operating system",
        )),
    }
}

pub(crate) fn data_root() -> io::Result<PathBuf> {
    if let Some(path) = REVIEW_DATA_ROOT.get() {
        return Ok(path.clone());
    }
    if let Some(path) = std::env::var_os("RALLYSMITH_DATA_DIR") {
        return absolute_data_root(PathBuf::from(path));
    }
    let default = default_data_root()?;
    Ok(saved_data_root(&default)?.unwrap_or(default))
}

pub(crate) fn set_review_data_root(path: PathBuf) -> io::Result<()> {
    REVIEW_DATA_ROOT
        .set(absolute_data_root(path)?)
        .map_err(|_| io::Error::other("the review mailbox is already set"))
}

/// Independent of setup and its receipt: normal commands retain the selected database.
pub(crate) fn default_data_root() -> io::Result<PathBuf> {
    absolute_data_root(selected_data_root(std::env::consts::OS, |name| {
        (name != "RALLYSMITH_DATA_DIR")
            .then(|| std::env::var_os(name))
            .flatten()
    })?)
}

pub(crate) fn saved_data_root(default: &std::path::Path) -> io::Result<Option<PathBuf>> {
    let path = default.join("setup/data-root.json");
    if !path.try_exists()? {
        // symlink_metadata also detects a dangling link, which must fail closed.
        if std::fs::symlink_metadata(&path).is_ok() {
            return Err(io::Error::other("unsafe saved data-root selection"));
        }
        return Ok(None);
    }
    crate::private_storage::check_host_parents(path.parent().unwrap())?;
    crate::private_storage::check(default)?;
    crate::private_storage::check(path.parent().unwrap())?;
    crate::private_storage::check(&path)?;
    let bytes = std::fs::read(&path)?;
    if bytes.len() > 16384 {
        return Err(io::Error::other("invalid saved data-root selection"));
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Selection {
        schema: u32,
        data_dir: PathBuf,
    }
    let selection: Selection = serde_json::from_slice(&bytes)
        .map_err(|_| io::Error::other("invalid saved data-root selection"))?;
    if selection.schema != 1 {
        return Err(io::Error::other("unsupported saved data-root selection"));
    }
    absolute_data_root(selection.data_dir).map(Some)
}

fn absolute_data_root(path: PathBuf) -> io::Result<PathBuf> {
    if !path.is_absolute() {
        return Err(io::Error::other(
            "the Rallysmith data directory must be absolute",
        ));
    }
    Ok(path)
}

pub(crate) fn user_home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

pub(crate) fn claude_desktop_sessions() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .map(|path| path.join("Claude/claude-code-sessions"))
    }
    #[cfg(target_os = "macos")]
    {
        Some(user_home()?.join("Library/Application Support/Claude/claude-code-sessions"))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        // A guessed directory must never qualify a Desktop chat binding.
        None
    }
}

/// Set the creation mode before opening; checking permissions afterwards is too late.
pub(crate) fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    // Windows files inherit the protected ACL of their checked private parent.
    #[cfg(not(unix))]
    let _ = &mut options;
    options
}

pub(crate) fn open_browser(url: &str) -> io::Result<()> {
    #[cfg(windows)]
    let mut command = {
        let mut command = Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler");
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = Command::new("open");
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut command = Command::new("xdg-open");
    command
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command.spawn()?;
    // The dashboard is long-lived; reap the short-lived opener without blocking it.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(os: &str, vars: &[(&str, &str)]) -> PathBuf {
        selected_data_root(os, |key| {
            vars.iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| OsString::from(v))
        })
        .unwrap()
    }

    #[test]
    fn platform_defaults_and_overrides_preserve_existing_roots() {
        assert_eq!(
            root("windows", &[("LOCALAPPDATA", "account")]),
            PathBuf::from("account/Rallysmith")
        );
        assert_eq!(
            root("macos", &[("HOME", "home")]),
            PathBuf::from("home/Library/Application Support/Rallysmith")
        );
        assert_eq!(
            root("linux", &[("HOME", "home")]),
            PathBuf::from("home/.local/share/Rallysmith")
        );
        assert_eq!(
            root("linux", &[("HOME", "home"), ("XDG_DATA_HOME", "xdg")]),
            PathBuf::from("xdg/Rallysmith")
        );
        assert_eq!(
            root("linux", &[("XDG_DATA_HOME", "xdg")]),
            PathBuf::from("xdg/Rallysmith")
        );
        assert_eq!(
            root("linux", &[("LOCALAPPDATA", "legacy")]),
            PathBuf::from("legacy/Rallysmith")
        );
        assert_eq!(
            root(
                "macos",
                &[
                    ("RALLYSMITH_DATA_DIR", "explicit"),
                    ("LOCALAPPDATA", "legacy")
                ]
            ),
            PathBuf::from("explicit")
        );
    }

    #[test]
    fn missing_platform_requirements_fail_closed() {
        assert!(selected_data_root("windows", |_| None).is_err());
        assert!(selected_data_root("linux", |_| None).is_err());
        assert!(selected_data_root("other", |_| None).is_err());
        assert!(absolute_data_root(PathBuf::new()).is_err());
        assert!(absolute_data_root(PathBuf::from("relative/Rallysmith")).is_err());
        let absolute = std::env::temp_dir().join("Rallysmith");
        assert_eq!(absolute_data_root(absolute.clone()).unwrap(), absolute);
    }
}
