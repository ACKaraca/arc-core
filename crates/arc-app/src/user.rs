//! The operating system user: their name, for the owner of an edit lock, and the folder an
//! application keeps their data in.

use std::path::PathBuf;

/// The user name from `USER`, `LOGNAME` or `USERNAME`, else (on Unix) the password database entry
/// of the user id that owns this process. `None` when neither names the user; a lock then shows
/// no name (the banner reads "another user") instead of a made-up one.
#[must_use]
pub fn system_user_name() -> Option<String> {
    ["USER", "LOGNAME", "USERNAME"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.trim().is_empty()))
        .or_else(passwd_name)
}

/// The per-user data directory of `app`: the environment variable `variable` when it is set, else
/// the platform's application data directory with `app` appended. An application and its
/// command-line program call it with the same names, so they work on the same folder.
#[must_use]
pub fn data_dir(app: &str, variable: &str) -> PathBuf {
    let folder = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = folder(variable) {
        return dir;
    }
    let home = || folder("HOME").unwrap_or_else(|| PathBuf::from("."));
    let base = if cfg!(target_os = "windows") {
        folder("APPDATA").unwrap_or_else(|| PathBuf::from("."))
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support")
    } else {
        folder("XDG_DATA_HOME").unwrap_or_else(|| home().join(".local/share"))
    };
    base.join(app)
}

#[cfg(unix)]
fn passwd_name() -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    // The owner of the process's own proc entry is its user id; `/proc` is Linux, and other Unix
    // systems fall back to their home directory's owner only if the variables above are missing.
    let uid = std::fs::metadata("/proc/self").ok()?.uid();
    name_in_passwd(&std::fs::read_to_string("/etc/passwd").ok()?, uid)
}

#[cfg(not(unix))]
fn passwd_name() -> Option<String> {
    None
}

/// The first user name in `passwd` (`name:password:uid:...` lines) whose user id is `uid`.
#[cfg_attr(not(unix), allow(dead_code, reason = "used on Unix only"))]
fn name_in_passwd(passwd: &str, uid: u32) -> Option<String> {
    passwd.lines().find_map(|line| {
        let mut fields = line.split(':');
        let name = fields.next()?;
        let id: u32 = fields.nth(1)?.parse().ok()?;
        (id == uid && !name.is_empty()).then(|| name.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_password_database_names_the_user_id() {
        let passwd =
            "root:x:0:0:root:/root:/bin/bash\n# note\nada:x:1000:1000::/home/ada:/bin/sh\n";
        assert_eq!(name_in_passwd(passwd, 1000).as_deref(), Some("ada"));
        assert_eq!(name_in_passwd(passwd, 0).as_deref(), Some("root"));
        assert_eq!(name_in_passwd(passwd, 7), None);
        assert_eq!(name_in_passwd("garbage", 0), None);
    }
}
