//! The file summaries that `plume check` and the language server keep on disk
//! between runs, when the config says `cache = true`.
//!
//! There is one cache file for each workspace root. Its first line names the
//! format, the program that wrote it and the root; every other line is one
//! summary, with what it was made of. The cache is only ever a saving of time:
//! whatever is wrong with it, a run goes on as if there were none.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, BufWriter, Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use plume_analysis::{FileSummary, Source};
use serde::{Deserialize, Serialize};

/// What the first line of a cache file begins with. The number changes with
/// the format of the lines, though the program's own identity covers that.
const MAGIC: &str = "plume-cache 1";

/// The extension of the cache files.
const EXTENSION: &str = "summaries";

/// How many days a summary, or a whole cache file, is kept without being used.
const DAYS_KEPT: u64 = 30;

/// The largest cache file read or written; the summaries used longest ago are
/// left out of one that would be larger.
const LARGEST: usize = 256 << 20;

const DAY: Duration = Duration::from_hours(24);

/// Where the cache files are: `$XDG_CACHE_HOME/plume`, else
/// `$HOME/.cache/plume`. A variable that is empty or relative counts as unset
/// (XDG Base Directory spec).
fn cache_dir(xdg_cache_home: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    let set = |v: Option<&OsStr>| v.map(PathBuf::from).filter(|p| p.is_absolute());
    set(xdg_cache_home)
        .or_else(|| Some(set(home)?.join(".cache")))
        .map(|dir| dir.join("plume"))
}

fn hash_of(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// The largest program that is read to tell it from others.
const READ_WHOLE: u64 = 64 << 20;

/// What tells this build of plume from any other. A development build changes
/// and keeps its version. `/proc/self/exe` is the program that runs, even when
/// another has taken its path since.
fn identity() -> Option<u64> {
    let program = Path::new("/proc/self/exe");
    if program.exists() {
        identity_of(program)
    } else {
        identity_of(&std::env::current_exe().ok()?)
    }
}

/// A hash of the program at `path`: a copy installed elsewhere, as each CI run
/// does, is the same program. A debug build, which has hundreds of MB, is told
/// by its size and by when it was written.
fn identity_of(path: &Path) -> Option<u64> {
    let mut file = File::open(path).ok()?;
    let found = file.metadata().ok()?;
    if found.len() > READ_WHOLE {
        return Some(hash_of((found.len(), found.modified().ok()?)));
    }
    let mut program = Vec::new();
    file.read_to_end(&mut program).ok()?;
    Some(hash_of(program))
}

/// The day it is, counted from 1970.
fn today() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() / DAY.as_secs())
}

/// Which summary a line holds: a file has one for each set of signature files
/// and variables it is checked with.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
struct Key {
    path: String,
    /// The hash of the texts of the signature files, in load order.
    signatures: u64,
    /// The hash of `[project.env]`.
    env: u64,
}

/// What identifies the text a summary was made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Text {
    hash: u64,
    length: usize,
}

impl Text {
    fn of(text: &str) -> Text {
        Text {
            hash: hash_of(text),
            length: text.len(),
        }
    }
}

/// One line of a cache file: `CHECKSUM DAY KEY<tab>SUMMARY`, where the
/// checksum is that of all that follows the day, and the key and the summary
/// are JSON, which holds no raw tab or line break.
struct Entry {
    text: Text,
    /// The day of its last use.
    used: u64,
    checksum: u64,
    /// This run read its file.
    read_now: bool,
    body: Body,
}

/// What follows the day in an entry's line.
enum Body {
    /// Where it is in [`Cache::read`].
    Read(Range<usize>),
    New(String),
}

/// The summaries kept for one workspace root.
struct Cache {
    root: PathBuf,
    file: PathBuf,
    /// The file as it was read.
    read: Vec<u8>,
    entries: HashMap<Key, Entry>,
    /// The file has to be written again.
    changed: bool,
}

impl Cache {
    /// The cache of `root` in `dir`: empty when its file isn't there, isn't
    /// this program's or can't be read.
    fn open(dir: &Path, root: &Path, identity: u64, today: u64) -> Cache {
        let mut cache = Cache {
            root: root.to_owned(),
            file: dir.join(file_name(root)),
            read: Vec::new(),
            entries: HashMap::new(),
            changed: false,
        };
        let header = header(root, identity);
        cache.read = read_file(&cache.file)
            .filter(|read| read.starts_with(header.as_bytes()))
            .unwrap_or_default();
        let lines = cache.read.get(header.len()..).unwrap_or_default();
        let mut at = header.len();
        for line in lines.split_inclusive(|&b| b == b'\n') {
            let start = at;
            at += line.len();
            // A line that was cut short, or that can't be read, is dropped.
            let Some((key, entry)) = parse_line(line, start) else {
                cache.changed = true;
                continue;
            };
            cache.changed |= expired(entry.used, today);
            cache.entries.insert(key, entry);
        }
        cache
    }

    fn body<'a>(&'a self, entry: &'a Entry) -> &'a [u8] {
        match &entry.body {
            Body::Read(range) => self.read.get(range.clone()).unwrap_or_default(),
            Body::New(body) => body.as_bytes(),
        }
    }

    /// The summary kept for this key and text, which is noted as used.
    fn find(&mut self, key: &Key, text: Text, today: u64) -> Option<FileSummary> {
        let entry = self.entries.get(key).filter(|entry| entry.text == text)?;
        let body = self.body(entry);
        let summary = (hash_of(body) == entry.checksum)
            .then(|| body.iter().position(|&b| b == b'\t'))
            .flatten()
            .and_then(|tab| serde_json::from_slice(&body[tab + 1..]).ok());
        if summary.is_none() {
            self.entries.remove(key);
            self.changed = true;
            return None;
        }
        if let Some(entry) = self.entries.get_mut(key) {
            entry.read_now = true;
            self.changed |= entry.used != today;
            entry.used = today;
        }
        summary
    }

    fn keep(&mut self, key: Key, text: Text, summary: &FileSummary, today: u64) {
        let (Ok(head), Ok(summary)) = (
            serde_json::to_string(&(&key, text)),
            serde_json::to_string(summary),
        ) else {
            return;
        };
        let body = format!("{head}\t{summary}");
        let entry = Entry {
            text,
            used: today,
            checksum: hash_of(body.as_bytes()),
            read_now: true,
            body: Body::New(body),
        };
        self.entries.insert(key, entry);
        self.changed = true;
    }

    /// Writes the file anew when it has to be, without the summaries that
    /// weren't used for long or whose files are gone.
    fn save(&self, identity: u64, today: u64) -> io::Result<()> {
        if !self.changed {
            return Ok(());
        }
        let kept = |key: &Key, entry: &Entry| {
            entry.read_now || (!expired(entry.used, today) && !gone(Path::new(&key.path)))
        };
        let mut entries: Vec<&Entry> = self
            .entries
            .iter()
            .filter(|(key, entry)| kept(key, entry))
            .map(|(_, entry)| entry)
            .collect();
        entries.sort_by_key(|entry| (std::cmp::Reverse(entry.used), entry.text.hash));
        let header = header(&self.root, identity);
        replace(&self.file, |out| {
            out.write_all(header.as_bytes())?;
            let mut room = LARGEST.saturating_sub(header.len());
            for entry in entries {
                let start = format!("{:016x} {} ", entry.checksum, entry.used);
                let body = self.body(entry);
                let length = start.len() + body.len() + 1;
                if length > room {
                    break;
                }
                room -= length;
                out.write_all(start.as_bytes())?;
                out.write_all(body)?;
                out.write_all(b"\n")?;
            }
            Ok(())
        })
    }
}

/// The first line of the cache file of `root`.
fn header(root: &Path, identity: u64) -> String {
    let root = root.to_string_lossy();
    format!("{MAGIC} {identity:016x} {}\n", root.escape_debug())
}

/// The name of the cache file of `root`: the root's own, for whoever looks
/// into the directory, and a hash of its path. Two roots whose hashes are the
/// same take the file from each other, since its first line has the path.
fn file_name(root: &Path) -> String {
    let name = root.file_name().unwrap_or_default().to_string_lossy();
    let name: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(40)
        .collect();
    format!("{name}-{:016x}.{EXTENSION}", hash_of(root.as_os_str()))
}

/// The entry in `line`, which begins at `start` in the file.
fn parse_line(line: &[u8], start: usize) -> Option<(Key, Entry)> {
    let text = std::str::from_utf8(line.strip_suffix(b"\n")?).ok()?;
    let mut parts = text.splitn(3, ' ');
    let checksum = u64::from_str_radix(parts.next()?, 16).ok()?;
    let used = parts.next()?.parse().ok()?;
    let body = parts.next()?;
    let (head, _) = body.split_once('\t')?;
    let (key, of): (Key, Text) = serde_json::from_str(head).ok()?;
    let end = start + text.len();
    let entry = Entry {
        text: of,
        used,
        checksum,
        read_now: false,
        body: Body::Read(end - body.len()..end),
    };
    Some((key, entry))
}

/// Whether what was last used on the day `used` is too old to keep. A day to
/// come, from a clock that was wrong, would keep it for ever; tomorrow may be
/// a clock set back a little.
fn expired(used: u64, today: u64) -> bool {
    today.saturating_sub(used) > DAYS_KEPT || used > today + 1
}

/// Whether there is no file at `path`; one plume can't look at may be there.
fn gone(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| {
        matches!(
            e.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        )
    })
}

/// The bytes of the regular file at `path`; a symlink isn't followed.
fn read_file(path: &Path) -> Option<Vec<u8>> {
    let named = fs::symlink_metadata(path).ok()?;
    if !named.is_file() {
        return None;
    }
    let file = File::open(path).ok()?;
    let opened = file.metadata().ok()?;
    let length = usize::try_from(opened.len()).ok()?;
    if !same_file(&named, &opened) || length > LARGEST {
        return None;
    }
    let mut bytes = Vec::with_capacity(length);
    file.take(LARGEST as u64).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

#[cfg(unix)]
fn same_file(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

#[cfg(not(unix))]
fn same_file(_: &fs::Metadata, _: &fs::Metadata) -> bool {
    true
}

/// Puts what `write` writes at `path`, whole or not at all: into a new file
/// beside it, which takes its place. A symlink there is replaced, not written
/// through.
fn replace(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>,
) -> io::Result<()> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let new = path.with_extension(format!("{}-{now}.tmp", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut out = BufWriter::new(options.open(&new)?);
    let written = write(&mut out)
        .and_then(|()| out.flush())
        .and_then(|()| fs::rename(&new, path));
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}

/// Makes `dir` a directory that only its owner can enter; an error when it is
/// a symlink or somebody else's.
fn private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)?;
    let found = fs::symlink_metadata(dir)?;
    if !found.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Only the owner may do this, and nobody else can use a directory
        // that has the mode already.
        if found.permissions().mode() & 0o777 != 0o700 {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

/// Removes the cache files in `dir` that weren't written for long, which one in
/// use is at least once a day, and what runs that were stopped left.
fn sweep(dir: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let days = match path.extension().and_then(OsStr::to_str) {
            Some(EXTENSION) => DAYS_KEPT + 1,
            Some("tmp") => 1,
            _ => continue,
        };
        let age = entry
            .metadata()
            .ok()
            .filter(fs::Metadata::is_file)
            .and_then(|m| m.modified().ok()?.elapsed().ok());
        if age.is_some_and(|age| age > DAY * u32::try_from(days).unwrap_or(u32::MAX)) {
            let _ = fs::remove_file(path);
        }
    }
}

/// The caches of one run.
pub struct Store {
    dir: PathBuf,
    identity: u64,
    today: u64,
    /// One for each root whose settings ask for it, as the layout has them.
    caches: Vec<Cache>,
}

impl Store {
    /// The caches of `roots`, in the directory the environment names; `None`
    /// when there are no roots or there can be no cache.
    pub fn open(roots: &[PathBuf]) -> Option<Store> {
        let dir = cache_dir(
            std::env::var_os("XDG_CACHE_HOME").as_deref(),
            std::env::var_os("HOME").as_deref(),
        )?;
        Store::open_in(dir, roots)
    }

    fn open_in(dir: PathBuf, roots: &[PathBuf]) -> Option<Store> {
        if roots.is_empty() {
            return None;
        }
        private_dir(&dir).ok()?;
        let (identity, today) = (identity()?, today());
        let caches = roots
            .iter()
            .map(|root| Cache::open(&dir, root, identity, today))
            .collect();
        Some(Store {
            dir,
            identity,
            today,
            caches,
        })
    }

    /// The cache that has the file at `path`: that of the innermost root it is
    /// under, and of the first for a file outside all of them.
    fn cache_of(&mut self, path: &Path) -> Option<&mut Cache> {
        let at = self
            .caches
            .iter()
            .enumerate()
            .filter(|(_, cache)| path.starts_with(&cache.root))
            .max_by_key(|(_, cache)| cache.root.as_os_str().len())
            .map_or(0, |(at, _)| at);
        self.caches.get_mut(at)
    }

    /// The summary kept of `source`, whose registry was loaded from signature
    /// files with the hash `signatures`.
    pub fn find(&mut self, source: &Source<'_>, signatures: u64) -> Option<FileSummary> {
        let today = self.today;
        let key = key(source, signatures)?;
        self.cache_of(source.path)?
            .find(&key, Text::of(source.text), today)
    }

    /// Keeps the `summary` of `source`.
    pub fn keep(&mut self, source: &Source<'_>, signatures: u64, summary: &FileSummary) {
        let today = self.today;
        if let Some(key) = key(source, signatures)
            && let Some(cache) = self.cache_of(source.path)
        {
            cache.keep(key, Text::of(source.text), summary, today);
        }
    }

    /// Writes the caches that changed.
    pub fn save(&self) {
        for cache in &self.caches {
            // A cache that can't be written costs only time.
            let _ = cache.save(self.identity, self.today);
        }
        if self.caches.iter().any(|cache| cache.changed) {
            sweep(&self.dir);
        }
    }
}

/// The key of `source`; `None` for a path that isn't UTF-8, which JSON can't
/// hold.
fn key(source: &Source<'_>, signatures: u64) -> Option<Key> {
    Some(Key {
        path: source.path.to_str()?.to_owned(),
        signatures,
        env: env_hash(source.env),
    })
}

fn env_hash(env: &BTreeMap<String, String>) -> u64 {
    hash_of(env)
}

/// What tells the signature files with these texts, in load order, from any
/// others.
pub fn signatures_hash<'a>(texts: impl Iterator<Item = &'a str>) -> u64 {
    hash_of(texts.collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use plume_analysis::testing::MemoryHost;
    use plume_analysis::{Workspace, WorkspaceOptions};
    use plume_signatures::Registry;

    use super::*;

    const ID: u64 = 7;
    const NOW: u64 = 20_000;

    fn summary(text: &str) -> FileSummary {
        let path = PathBuf::from("/w/a.tcl");
        let mut host = MemoryHost::new(&[("/w/a.tcl", text)]);
        let options = WorkspaceOptions::default();
        let workspace = Workspace::build(&mut host, std::slice::from_ref(&path), &options);
        plume_analysis::testing::summary_of(&workspace, &path)
            .unwrap()
            .clone()
    }

    fn key(path: &Path) -> Key {
        Key {
            path: path.to_str().unwrap().to_owned(),
            signatures: 1,
            env: 2,
        }
    }

    /// A directory with the sources `a.tcl` and `b.tcl` in `src`, and a cache
    /// in `cache` that keeps both, used on the days given.
    fn kept(used: [u64; 2]) -> (tempfile::TempDir, PathBuf, [PathBuf; 2]) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("src");
        fs::create_dir(&root).unwrap();
        private_dir(&dir.path().join("cache")).unwrap();
        let files = ["a.tcl", "b.tcl"].map(|name| root.join(name));
        let mut cache = open(&dir, &root);
        for (file, used) in files.iter().zip(used) {
            fs::write(file, "").unwrap();
            cache.keep(key(file), Text::of(TEXT), &summary(TEXT), used);
        }
        // Everything is kept as it is when the day is that of the first use.
        cache.save(ID, used[0].min(used[1])).unwrap();
        (dir, root, files)
    }

    const TEXT: &str = "# doc\nproc f {a {b \"\\t\\n\u{e9}\"}} {}\nsource /w/x.tcl\nset ::v 1\n";

    fn open(dir: &tempfile::TempDir, root: &Path) -> Cache {
        Cache::open(&dir.path().join("cache"), root, ID, NOW)
    }

    #[test]
    fn a_kept_summary_is_found_again_and_equal() {
        let (dir, root, files) = kept([NOW, NOW]);
        let mut cache = open(&dir, &root);
        let found = cache.find(&key(&files[0]), Text::of(TEXT), NOW);
        assert_eq!(found, Some(summary(TEXT)));
        assert!(!cache.changed);
        // Another text, signature file or environment is another source.
        assert_eq!(cache.find(&key(&files[0]), Text::of("x"), NOW), None);
        let signatures = Key {
            signatures: 0,
            ..key(&files[0])
        };
        assert_eq!(cache.find(&signatures, Text::of(TEXT), NOW), None);
        let env = Key {
            env: 0,
            ..key(&files[0])
        };
        assert_eq!(cache.find(&env, Text::of(TEXT), NOW), None);
        // None of them is a reason to write.
        assert!(!cache.changed);
    }

    #[test]
    fn another_program_or_root_finds_nothing() {
        let (dir, root, files) = kept([NOW, NOW]);
        let at = dir.path().join("cache");
        let mut other = Cache::open(&at, &root, ID + 1, NOW);
        assert!(other.entries.is_empty() && other.read.is_empty());
        assert_eq!(other.find(&key(&files[0]), Text::of(TEXT), NOW), None);
        // A root whose hash is that of `root` would find its file.
        let twin = dir.path().join("twin");
        fs::copy(at.join(file_name(&root)), at.join(file_name(&twin))).unwrap();
        assert!(Cache::open(&at, &twin, ID, NOW).entries.is_empty());
    }

    #[test]
    fn roots_with_one_name_have_files_of_their_own() {
        assert_ne!(
            file_name(Path::new("/a/proj")),
            file_name(Path::new("/b/proj"))
        );
        let name = file_name(Path::new("/a/my proj\n\u{e9}"));
        assert!(name.starts_with("my_proj__-"), "{name}");
        assert!(file_name(Path::new("/")).starts_with('-'));
    }

    #[test]
    fn what_was_not_used_for_long_or_is_gone_is_left_out() {
        let old = NOW - DAYS_KEPT - 1;
        let (dir, root, files) = kept([NOW, old]);
        // Opening is enough to notice: a run that finds everything it asks
        // for writes the file without the old summary.
        let cache = open(&dir, &root);
        assert!(cache.changed);
        assert_eq!(cache.entries.len(), 2);
        cache.save(ID, NOW).unwrap();
        let cache = open(&dir, &root);
        assert!(!cache.changed);
        let keys: Vec<&Key> = cache.entries.keys().collect();
        assert_eq!(keys, [&key(&files[0])]);

        // One day less is not long, and a check of one file keeps the other.
        let (dir, root, files) = kept([NOW - 1, NOW - DAYS_KEPT]);
        let mut cache = open(&dir, &root);
        assert!(!cache.changed);
        assert!(cache.find(&key(&files[0]), Text::of(TEXT), NOW).is_some());
        // The first use of the day is noted, so that the summary doesn't age.
        assert!(cache.changed);
        cache.save(ID, NOW).unwrap();
        let cache = open(&dir, &root);
        assert_eq!(cache.entries[&key(&files[0])].used, NOW);
        assert_eq!(cache.entries[&key(&files[1])].used, NOW - DAYS_KEPT);

        assert!(expired(NOW + 2, NOW) && !expired(NOW + 1, NOW));

        // A file that is gone goes when the cache is next written.
        fs::remove_file(&files[1]).unwrap();
        let mut cache = open(&dir, &root);
        cache.changed = true;
        cache.save(ID, NOW).unwrap();
        assert_eq!(open(&dir, &root).entries.len(), 1);
    }

    #[test]
    fn whatever_is_damaged_is_not_found() {
        let (dir, root, files) = kept([NOW, NOW]);
        let file = dir.path().join("cache").join(file_name(&root));
        let whole = fs::read(&file).unwrap();
        let header = whole.iter().position(|&b| b == b'\n').unwrap() + 1;
        let good = Some(summary(TEXT));
        let check = |bytes: &[u8], what: &str| {
            fs::write(&file, bytes).unwrap();
            let mut cache = open(&dir, &root);
            let found = files
                .iter()
                .map(|f| cache.find(&key(f), Text::of(TEXT), NOW))
                .collect::<Vec<_>>();
            assert!(found.iter().all(|f| f.is_none() || *f == good), "{what}");
            // What isn't found is written again.
            for (file, found) in files.iter().zip(&found) {
                if found.is_none() {
                    cache.keep(key(file), Text::of(TEXT), good.as_ref().unwrap(), NOW);
                }
            }
            cache.save(ID, NOW).unwrap();
            let mut cache = open(&dir, &root);
            for file in &files {
                assert_eq!(cache.find(&key(file), Text::of(TEXT), NOW), good, "{what}");
            }
            found.iter().flatten().count()
        };
        assert_eq!(check(&whole, "whole"), 2);
        for end in 0..whole.len() {
            let found = check(&whole[..end], &format!("cut at {end}"));
            assert!(found < 2);
        }
        for at in 0..whole.len() {
            let mut bytes = whole.clone();
            // Another character, no character, or the end of the line.
            let flip = [1, 0x80, b'\n' ^ whole[at]][at % 3];
            bytes[at] = whole[at] ^ flip;
            let found = check(&bytes, &format!("{at} ^ {flip}"));
            assert!(at >= header || found == 0 || flip == 0, "{at}");
        }
        check(b"", "empty");
        check(&[0xff; 4096], "noise");
        check(&b"[".repeat(100_000), "nested");
        let lines = [&whole[..header], &whole[header..], &whole[header..]].concat();
        assert_eq!(check(&lines, "twice"), 2);
    }

    #[test]
    fn a_file_that_is_too_large_is_not_read() {
        let (dir, root, _) = kept([NOW, NOW]);
        let file = dir.path().join("cache").join(file_name(&root));
        // A hole: the file takes no room on disk.
        let out = OpenOptions::new().write(true).open(&file).unwrap();
        out.set_len(LARGEST as u64 + 1).unwrap();
        assert!(read_file(&file).is_none());
        assert!(open(&dir, &root).entries.is_empty());
    }

    #[test]
    fn a_file_is_kept_with_the_innermost_root() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        let roots = [at("w"), at("w/sub")];
        let mut store = Store::open_in(at("cache"), &roots).unwrap();
        for (path, root) in [("w/a", "w"), ("w/sub/a", "w/sub"), ("lib/a", "w")] {
            assert_eq!(store.cache_of(&at(path)).unwrap().root, at(root), "{path}");
        }
        let registry = Arc::new(Registry::bundled());
        let (path, env) = (at("w/sub/a.tcl"), BTreeMap::new());
        let source = Source {
            path: &path,
            text: TEXT,
            registry: &registry,
            env: &env,
        };
        store.keep(&source, 1, &summary(TEXT));
        store.save();
        // The root alone, as a check of one file has it.
        let mut store = Store::open_in(at("cache"), &roots[1..]).unwrap();
        assert_eq!(store.find(&source, 1), Some(summary(TEXT)));
        assert_eq!(store.find(&source, 2), None);
        assert!(Store::open_in(at("cache"), &[]).is_none());
    }

    #[test]
    fn the_directory_follows_the_environment() {
        let dir = |xdg: &str, home: &str| {
            cache_dir(Some(OsStr::new(xdg)), Some(OsStr::new(home)))
                .map(|dir| dir.to_str().unwrap().to_owned())
        };
        assert_eq!(dir("/x", "/h").as_deref(), Some("/x/plume"));
        assert_eq!(dir("", "/h").as_deref(), Some("/h/.cache/plume"));
        assert_eq!(dir("x", "/h").as_deref(), Some("/h/.cache/plume"));
        assert_eq!(dir("/x", "").as_deref(), Some("/x/plume"));
        assert_eq!(dir("", ""), None);
        assert_eq!(dir("x", "h"), None);
        assert_eq!(cache_dir(None, None), None);
    }

    #[test]
    fn a_changed_program_is_another_one() {
        assert!(identity().is_some());
        let dir = tempfile::tempdir().unwrap();
        let [a, b] = ["a", "b"].map(|name| dir.path().join(name));
        fs::write(&a, "one").unwrap();
        fs::copy(&a, &b).unwrap();
        assert_eq!(identity_of(&a), identity_of(&b));
        fs::write(&b, "two").unwrap();
        assert_ne!(identity_of(&a), identity_of(&b));
        // One that is too large to read goes by when it was written.
        let file = OpenOptions::new().write(true).open(&a).unwrap();
        file.set_len(READ_WHOLE + 1).unwrap();
        let large = identity_of(&a);
        assert_eq!(large, identity_of(&a));
        file.set_modified(SystemTime::UNIX_EPOCH).unwrap();
        assert_ne!(large, identity_of(&a));
    }

    #[test]
    fn signature_files_count_in_order() {
        let hash = |texts: &[&str]| signatures_hash(texts.iter().copied());
        assert_eq!(hash(&["a", "b"]), hash(&["a", "b"]));
        assert_ne!(hash(&["a", "b"]), hash(&["b", "a"]));
        assert_ne!(hash(&["ab"]), hash(&["a", "b"]));
        assert_ne!(hash(&[]), hash(&[""]));
    }

    #[cfg(unix)]
    #[test]
    fn a_planted_symlink_is_neither_read_nor_written_through() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let (dir, root, files) = kept([NOW, NOW]);
        let file = dir.path().join("cache").join(file_name(&root));
        let elsewhere = dir.path().join("elsewhere");
        fs::rename(&file, &elsewhere).unwrap();
        symlink(&elsewhere, &file).unwrap();
        let before = fs::read(&elsewhere).unwrap();
        let mut cache = open(&dir, &root);
        assert!(cache.entries.is_empty());
        cache.keep(key(&files[0]), Text::of("x"), &summary("x"), NOW);
        cache.save(ID, NOW).unwrap();
        assert_eq!(fs::read(&elsewhere).unwrap(), before);
        assert!(fs::symlink_metadata(&file).unwrap().is_file());
        // Nor is a directory that is one.
        let linked = dir.path().join("linked");
        symlink(dir.path().join("cache"), &linked).unwrap();
        assert!(private_dir(&linked).is_err());
        // One that others can enter is closed to them.
        let loose = dir.path().join("loose");
        fs::create_dir(&loose).unwrap();
        fs::set_permissions(&loose, fs::Permissions::from_mode(0o777)).unwrap();
        private_dir(&loose).unwrap();
        let mode = fs::metadata(&loose).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn a_sweep_removes_only_old_files_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let days = |n: u32| SystemTime::now() - DAY * n;
        for (name, age) in [
            ("old.summaries", 32),
            ("new.summaries", 30),
            ("old.tmp", 2),
            ("new.tmp", 0),
            ("other", 99),
        ] {
            let file = File::create(dir.path().join(name)).unwrap();
            file.set_modified(days(age)).unwrap();
        }
        fs::create_dir(dir.path().join("dir.summaries")).unwrap();
        sweep(dir.path());
        let mut left: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["dir.summaries", "new.summaries", "new.tmp", "other"]);
    }
}
