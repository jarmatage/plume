//! Helpers shared by the integration tests of `plume`, and by the unit tests
//! of `src/host.rs`, which includes this file by its path.

/// Writes an executable script at `path`, and waits until it can run: a
/// file another thread's child still holds open for writing fails with
/// "text file busy". The probing run passes `--probe`, on which a script
/// that mustn't act exits at once; any other script runs once here.
#[cfg(unix)]
pub(crate) fn executable(path: &std::path::Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    for _ in 0..100 {
        match std::process::Command::new(path).arg("--probe").output() {
            Err(e) if e.raw_os_error() == Some(26) => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            _ => return,
        }
    }
    panic!("{} stays busy", path.display());
}

/// `text` as one word of a `sh` script, whatever characters a temp
/// directory's path holds.
#[cfg(unix)]
pub(crate) fn quoted(text: impl std::fmt::Display) -> String {
    format!("'{}'", text.to_string().replace('\'', r"'\''"))
}
