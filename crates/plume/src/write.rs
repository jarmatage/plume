//! Writing files whole or not at all: a full disk, a quota or a killed run
//! leaves what was there.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Puts what `write` writes at `path`, whole or not at all: into a new file
/// beside it, which only its owner can read, and which takes its place. A
/// symlink there is replaced, not written through.
pub fn replace(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let (new, mut out) = new_beside(path)?;
    let written = write(&mut out).and_then(|()| fs::rename(&new, path));
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}

/// A new file beside `path`, and its path.
fn new_beside(path: &Path) -> io::Result<(PathBuf, File)> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let new = path.with_extension(format!("{}-{now}.tmp", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let out = options.open(&new)?;
    Ok((new, out))
}

/// Puts `text` into the source file at `path`, or where it links to, whole or
/// not at all. The file keeps its mode and its owner.
///
/// Where a new file can't take the old one's place (see [`Unlike`]), the old
/// one is written over, and gets its text back after an error; only a run that
/// is killed meanwhile leaves it cut off.
///
/// # Errors
///
/// The file can't be written, also when only its own mode forbids it.
pub fn write_source(path: &Path, text: &str) -> io::Result<()> {
    let path = fs::canonicalize(path)?;
    let mut old = OpenOptions::new().read(true).write(true).open(&path)?;
    let meta = old.metadata()?;
    match new_source(&path, &meta) {
        Ok((new, mut out)) => {
            drop(old);
            // A quota on a network drive may show only once it is synced.
            let written = out
                .write_all(text.as_bytes())
                .and_then(|()| out.sync_all())
                .and_then(|()| fs::rename(&new, &path));
            if written.is_err() {
                let _ = fs::remove_file(&new);
            }
            written
        }
        Err(Unlike::Kept) => write_over(&mut old, text.as_bytes()),
        Err(Unlike::Failed(e)) => Err(e),
    }
}

/// Why there is no new file to take an old one's place.
enum Unlike {
    /// The old file has other names, its directory takes no new file, or one
    /// there can't have its owner: the old one has to stay.
    Kept,
    Failed(io::Error),
}

/// A new, empty file beside `path` with the mode and the owner of `meta`.
fn new_source(path: &Path, meta: &Metadata) -> Result<(PathBuf, File), Unlike> {
    if has_other_names(meta) {
        return Err(Unlike::Kept);
    }
    let (new, out) = new_beside(path).map_err(|e| match e.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidFilename => Unlike::Kept,
        _ => Unlike::Failed(e),
    })?;
    // The mode comes last: a new owner clears some of its bits.
    if own_like(&new, &out, meta).is_err() || out.set_permissions(meta.permissions()).is_err() {
        let _ = fs::remove_file(&new);
        return Err(Unlike::Kept);
    }
    Ok((new, out))
}

#[cfg(unix)]
fn has_other_names(meta: &Metadata) -> bool {
    std::os::unix::fs::MetadataExt::nlink(meta) > 1
}

#[cfg(not(unix))]
fn has_other_names(_: &Metadata) -> bool {
    false
}

/// Gives the file `out` at `new` the owner and the group of `meta`.
#[cfg(unix)]
fn own_like(new: &Path, out: &File, meta: &Metadata) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let is = out.metadata()?;
    if (is.uid(), is.gid()) == (meta.uid(), meta.gid()) {
        return Ok(());
    }
    std::os::unix::fs::chown(new, Some(meta.uid()), Some(meta.gid()))
}

#[cfg(not(unix))]
fn own_like(_: &Path, _: &File, _: &Metadata) -> io::Result<()> {
    Ok(())
}

/// Writes `text` over what `file` holds. After an error the old text is put
/// back: the file isn't cut first, so its place on the disk is still there.
fn write_over(file: &mut File, text: &[u8]) -> io::Result<()> {
    let mut old = Vec::new();
    io::Read::read_to_end(file, &mut old)?;
    let mut put = |text: &[u8]| {
        file.seek(SeekFrom::Start(0))?;
        file.write_all(text)?;
        file.set_len(text.len() as u64)?;
        file.sync_all()
    };
    put(text).inspect_err(|_| {
        let _ = put(&old);
    })
}
