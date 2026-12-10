// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Online music collections, fetched an entry at a time into a local cache.
//! Nothing here knows UnExoticA, so a SID player's HVSC could plug in too.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::lha;

/// A relative path that stays inside whatever directory it is joined to,
/// and that any system can store: no `..`, no root, no volume, no
/// characters Windows refuses. Paths in indexes and archives come from
/// strangers, and become paths on disk.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct RelPath(String);

impl RelPath {
    /// `text` as a path, or `None` if it climbs out (`..`), names nothing,
    /// or has a part some system can't store as given. Roots and `.` are
    /// dropped; `\` separates too.
    pub(crate) fn new(text: &str) -> Option<Self> {
        let mut parts = Vec::new();
        for part in text.split(['/', '\\']) {
            match part {
                "" | "." => {}
                part if storable(part) => parts.push(part),
                _ => return None,
            }
        }
        (!parts.is_empty()).then(|| Self(parts.join("/")))
    }

    /// `text`, an Amiga name, made storable: the volume (`DH0:`) dropped,
    /// refused characters replaced, trailing dots and spaces trimmed and
    /// reserved names escaped. `None` only if it climbs out or names nothing.
    pub(crate) fn sanitized(text: &str) -> Option<Self> {
        let local = text.rsplit_once(':').map_or(text, |(_, rest)| rest);
        let parts: Vec<String> = local
            .split(['/', '\\'])
            .map(|part| match part {
                "." | ".." => part.to_owned(),
                _ => {
                    let part = part.replace(refused, "_");
                    let part = part.trim_end_matches(['.', ' ']);
                    if reserved(part) {
                        format!("_{part}")
                    } else {
                        part.to_owned()
                    }
                }
            })
            .collect();
        Self::new(&parts.join("/"))
    }

    /// `/`-separated, as written in indexes.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// The last part.
    pub(crate) fn file_name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or(&self.0)
    }

    /// `root` with this path below it.
    pub(crate) fn under(&self, root: &Path) -> PathBuf {
        self.0
            .split('/')
            .fold(root.to_path_buf(), |path, part| path.join(part))
    }
}

/// Whether every system stores `part` as itself. Windows refuses some
/// characters, drops trailing dots and spaces, and keeps device names.
fn storable(part: &str) -> bool {
    part != ".." && !part.contains(refused) && !part.ends_with(['.', ' ']) && !reserved(part)
}

/// Characters some file system refuses in a name. `:` also ends an Amiga
/// volume.
fn refused(character: char) -> bool {
    character.is_control() || matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*')
}

/// Windows device names, which stay devices whatever the extension.
fn reserved(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part).to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|device| {
            stem.strip_prefix(device).is_some_and(|digit| {
                matches!(digit, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
            })
        })
}

impl fmt::Display for RelPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// One downloadable item of a collection: an archive or a lone tune.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    /// Where it lives, relative to the collection's root.
    pub(crate) path: RelPath,
    /// Bytes, if the index knows.
    pub(crate) size: Option<u64>,
}

impl Entry {
    /// Whether this is an LHA archive, to be unpacked, rather than a tune.
    pub(crate) fn is_archive(&self) -> bool {
        let name = self.path.file_name().to_ascii_lowercase();
        name.ends_with(".lha") || name.ends_with(".lzh")
    }
}

/// Where entries come from.
pub(crate) trait Collection {
    /// The bytes of `entry`.
    ///
    /// # Errors
    /// When the entry can't be fetched.
    fn fetch(&mut self, entry: &Entry) -> io::Result<Vec<u8>>;
}

/// Entries already fetched, unpacked on disk. An entry's directory is
/// complete or absent: it is filled beside, then renamed into place.
#[derive(Clone)]
pub(crate) struct Cache {
    root: PathBuf,
}

impl Cache {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// A cache named `name` in a folder of the user's own in the temporary
    /// directory: anything in it is quick to fetch again.
    ///
    /// # Errors
    /// When the folder can't be made, or others could write to it: on a
    /// shared `/tmp` they could otherwise plant files for us to play.
    pub(crate) fn temporary(name: &str) -> io::Result<Self> {
        let user = std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_default();
        let root = std::env::temp_dir().join(format!("uade-rs-{user}"));
        private_directory(&root)?;
        Ok(Self::new(root.join(name)))
    }

    /// Where `entry`'s files go.
    ///
    /// The name carries a hash of the exact path, so entries differing only
    /// in case stay apart where file names ignore case (macOS, Windows).
    pub(crate) fn directory(&self, entry: &Entry) -> PathBuf {
        let path = entry.path.under(&self.root);
        let name = format!(
            "{}-{:08x}",
            entry.path.file_name(),
            fnv1a(entry.path.as_str())
        );
        path.with_file_name(name)
    }

    /// The playable files of `entry`, sorted, fetching and unpacking it
    /// first unless an earlier call already did.
    ///
    /// # Errors
    /// When fetching, unpacking or writing fails; nothing is left cached.
    pub(crate) fn open(
        &self,
        source: &mut impl Collection,
        entry: &Entry,
    ) -> io::Result<Vec<PathBuf>> {
        let directory = self.directory(entry);
        if !directory.is_dir() {
            let bytes = source.fetch(entry)?;
            let mut members = if entry.is_archive() {
                lha::unpack(&bytes)?
            } else {
                // A part of a RelPath is a RelPath.
                let path = RelPath(entry.path.file_name().to_owned());
                vec![lha::Member { path, data: bytes }]
            };
            keep_apart(&mut members);
            replace_atomically(&directory, |staging| {
                std::fs::create_dir(staging)?;
                for member in &members {
                    let path = member.path.under(staging);
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::write(path, &member.data)?;
                }
                Ok(())
            })?;
        }
        let mut files = Vec::new();
        list(&directory, &mut files)?;
        files.sort();
        Ok(files)
    }
}

/// An entry's files on disk.
pub(crate) struct Unpacked {
    /// Where they are; they keep their layout below it.
    pub(crate) directory: PathBuf,
    pub(crate) files: Vec<PathBuf>,
}

/// Opens entries through a [`Cache`] on a thread of its own, so a slow
/// server never stalls the caller. Requests queue; only the latest is
/// answered, the rest are cached and dropped.
pub(crate) struct Fetcher {
    requests: Sender<Entry>,
    results: Receiver<(Entry, io::Result<Unpacked>)>,
    /// Answers still to come. One thread answers in order, so the latest
    /// request's is the last; counting, not matching entries, since one
    /// entry may be asked for twice.
    pending: usize,
}

impl Fetcher {
    pub(crate) fn spawn(mut source: impl Collection + Send + 'static, cache: Cache) -> Self {
        let (requests, queue) = channel::<Entry>();
        let (answers, results) = channel();
        // Ends when the Fetcher, and so `requests`, is dropped.
        std::thread::spawn(move || {
            for entry in queue {
                let result = cache.open(&mut source, &entry).map(|files| Unpacked {
                    directory: cache.directory(&entry),
                    files,
                });
                if answers.send((entry, result)).is_err() {
                    return;
                }
            }
        });
        Self {
            requests,
            results,
            pending: 0,
        }
    }

    /// Starts opening `entry`, superseding any earlier request.
    ///
    /// # Errors
    /// When the fetching thread is gone.
    pub(crate) fn request(&mut self, entry: Entry) -> io::Result<()> {
        self.requests
            .send(entry)
            .map_err(|_| io::Error::other("fetching stopped"))?;
        self.pending += 1;
        Ok(())
    }

    /// The latest request's outcome, once it is in; never waits.
    pub(crate) fn poll(&mut self) -> Option<(Entry, io::Result<Unpacked>)> {
        while let Ok(answer) = self.results.try_recv() {
            self.pending = self.pending.saturating_sub(1);
            if self.pending == 0 {
                return Some(answer);
            }
        }
        None
    }
}

/// Renames members whose paths match an earlier one's but for case, which
/// sanitising or the archive itself can produce, so none overwrites another
/// where file names ignore case. Copies get the first free `~2`, `~3`…; a
/// member really named so keeps its name. Unicode case, as file systems
/// fold it.
fn keep_apart(members: &mut [lha::Member]) {
    let originals: std::collections::HashSet<String> = members
        .iter()
        .map(|member| member.path.as_str().to_lowercase())
        .collect();
    let mut taken = std::collections::HashSet::new();
    for member in members {
        if taken.insert(member.path.as_str().to_lowercase()) {
            continue;
        }
        let mut copy = 1;
        member.path = loop {
            copy += 1;
            // `~` and digits are storable, so this stays a RelPath.
            let path = RelPath(format!("{}~{copy}", member.path));
            let key = path.as_str().to_lowercase();
            if !originals.contains(&key) && taken.insert(key) {
                break path;
            }
        };
    }
}

/// A 32-bit FNV-1a hash: short, stable across runs and versions.
fn fnv1a(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

/// Where a user's settings file `name` goes.
pub(crate) fn config_file(name: &str) -> Option<PathBuf> {
    dirs::config_dir().map(|directory| directory.join("uade-rs").join(name))
}

/// Makes `target`, a file or folder, by `write` filling a staging path
/// beside it and renaming that into place, so `target` is never seen
/// half-written. An existing target is replaced if it is a file, kept if
/// it is a folder: another process filled it first.
///
/// # Errors
/// When `write` or the rename fails; the staging path is then removed.
pub(crate) fn replace_atomically(
    target: &Path,
    write: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "nothing to name"))?;
    let parent = target.parent().unwrap_or(Path::new(""));
    std::fs::create_dir_all(parent)?;
    let staging = Staging(parent.join(format!(
        ".{}.partial-{}",
        name.to_string_lossy(),
        std::process::id()
    )));
    // A crash may have left one behind.
    staging.remove();
    write(&staging.0)?;
    match std::fs::rename(&staging.0, target) {
        Err(_) if target.is_dir() => Ok(()),
        result => result,
    }
}

/// A half-written file or folder, removed unless renamed away.
struct Staging(PathBuf);

impl Staging {
    fn remove(&self) {
        let _ = std::fs::remove_dir_all(&self.0).or_else(|_| std::fs::remove_file(&self.0));
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        self.remove();
    }
}

#[cfg(unix)]
fn private_directory(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    match std::fs::DirBuilder::new().mode(0o700).create(path) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    use std::os::unix::fs::MetadataExt;
    // Not followed: a link could point anywhere.
    let metadata = std::fs::symlink_metadata(path)?;
    if metadata.is_dir()
        && metadata.uid() == own_uid(path)?
        && metadata.permissions().mode() & 0o022 == 0
    {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{}: not a private directory", path.display()),
        ))
    }
}

/// Our user id, read off a file we make beside `path`: std has no getuid.
#[cfg(unix)]
fn own_uid(path: &Path) -> io::Result<u32> {
    use std::os::unix::fs::MetadataExt;
    let probe = Staging(path.with_extension(format!("probe-{}", std::process::id())));
    std::fs::File::create_new(&probe.0)?;
    Ok(std::fs::metadata(&probe.0)?.uid())
}

/// Temporary directories are per user on other systems.
#[cfg(not(unix))]
fn private_directory(path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path)
}

/// Every file below `directory`.
fn list(directory: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for item in std::fs::read_dir(directory)? {
        let item = item?;
        if item.file_type()?.is_dir() {
            list(&item.path(), files)?;
        } else {
            files.push(item.path());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
