// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! UnExoticA, the Amiga game and demo music archive, over anonymous FTP.
//! It publishes no index, so `index` crawls one; `browse` reads it back.

use std::borrow::Cow;
use std::fmt;
use std::io;
use std::io::Read;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use suppaftp::FtpStream;
use suppaftp::list::File;
use suppaftp::types::FileType;

use crate::collection::{Collection, Entry, RelPath};

/// The archive's FTP server.
pub(crate) const HOST: &str = "ftp.exotica.org.uk";
/// Where the archive starts on the server; index paths are relative to it.
const ROOT: &str = "/pub/exotica/media/audio/UnExoticA";
/// The server stalls now and then; waiting longer rarely helps.
const TIMEOUT: Duration = Duration::from_secs(30);
/// Tries per request, reconnecting between them.
const TRIES: usize = 3;
/// The most one download may be. The largest archive of modules is about
/// 15 MB; this stops a misbehaving server from filling memory.
const MAX_DOWNLOAD: u64 = 64 << 20;

/// The index's file name in the config directory.
pub(crate) const INDEX: &str = "unexotica.txt";

/// A crawl shipped with the binary, so browsing works before any `index`.
const BUNDLED: &str = include_str!("unexotica/index.txt");

/// Where the index to browse comes from.
pub(crate) enum IndexSource {
    File(PathBuf),
    Bundled,
}

impl IndexSource {
    /// `named` if given, else `saved` if it exists, else the bundled crawl.
    pub(crate) fn choose(named: Option<PathBuf>, saved: Option<PathBuf>) -> Self {
        match named.or_else(|| saved.filter(|path| path.exists())) {
            Some(path) => Self::File(path),
            None => Self::Bundled,
        }
    }

    /// # Errors
    /// The file's, if reading it fails.
    pub(crate) fn read(&self) -> io::Result<Cow<'static, str>> {
        match self {
            Self::File(path) => std::fs::read_to_string(path).map(Cow::Owned),
            Self::Bundled => Ok(Cow::Borrowed(BUNDLED)),
        }
    }
}

impl fmt::Display for IndexSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(path) => write!(f, "{}", path.display()),
            Self::Bundled => f.write_str("bundled index"),
        }
    }
}

/// The archives listed in `text`: lines of `path`, or `path<TAB>size`,
/// from [`format_index`] or a plain `lftp find`. Comments (`#`), folders,
/// other files, CD audio and unsafe paths are skipped.
pub(crate) fn parse_index(text: &str) -> Vec<Entry> {
    text.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| {
            let (path, size) = line.split_once('\t').map_or((line, None), |(path, size)| {
                (path, size.trim().parse().ok())
            });
            // A path from the server's root, as `lftp find` gives, still
            // names the same archive.
            let path = path.trim_start_matches('/');
            let path = path
                .strip_prefix(ROOT.trim_start_matches('/'))
                .filter(|rest| rest.starts_with('/'))
                .unwrap_or(path);
            let entry = Entry {
                path: RelPath::new(path)?,
                size,
            };
            (entry.is_archive() && !is_cd_audio(&entry)).then_some(entry)
        })
        .collect()
}

/// Whether `entry` holds CD32 audio tracks, ripped to Ogg Vorbis: no
/// player plays them, and they are most of the archive's bytes.
fn is_cd_audio(entry: &Entry) -> bool {
    let name = entry.path.file_name().to_ascii_lowercase();
    name.strip_suffix(".lha")
        .or_else(|| name.strip_suffix(".lzh"))
        .is_some_and(|stem| stem.ends_with("_cdda"))
}

/// `entries` as [`parse_index`] reads them.
pub(crate) fn format_index(entries: &[Entry]) -> String {
    let mut text = String::from("# UnExoticA archives: path, tab, bytes\n");
    for entry in entries {
        let path = entry.path.as_str();
        // Read back as a comment otherwise; RelPath drops the `.`.
        if path.starts_with('#') {
            text.push_str("./");
        }
        text.push_str(path);
        if let Some(size) = entry.size {
            text.push('\t');
            text.push_str(&size.to_string());
        }
        text.push('\n');
    }
    text
}

/// What a browser shows for `entry`: `Game/Fulton_Douglas/Zany_Golf.lha`
/// of 46641 bytes reads "Game · Fulton Douglas · Zany Golf (46 KiB)".
pub(crate) fn label(entry: &Entry) -> String {
    let words = |text: &str| text.replace('_', " ");
    let path = entry.path.as_str();
    let name = match path.split('/').collect::<Vec<_>>().as_slice() {
        [kind, composer, title] => {
            let stem = title.rsplit_once('.').map_or(*title, |(stem, _)| stem);
            format!("{kind} · {} · {}", words(composer), words(stem))
        }
        _ => words(path),
    };
    match entry.size {
        Some(size) => format!("{name} ({} KiB)", size.div_ceil(1024)),
        None => name,
    }
}

/// An anonymous FTP session with the archive, reconnected when it stalls.
pub(crate) struct Ftp {
    host: String,
    stream: Option<FtpStream>,
}

impl Ftp {
    pub(crate) fn new(host: &str) -> Self {
        Self {
            host: host.to_owned(),
            stream: None,
        }
    }

    /// Runs `request` on a live session, reconnecting and retrying on failure.
    fn with<T>(
        &mut self,
        mut request: impl FnMut(&mut FtpStream) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut last = io::Error::other("no attempt made");
        for _ in 0..TRIES {
            // A failed session is dropped, so the next try starts afresh.
            let attempt = self
                .stream
                .take()
                .map_or_else(|| connect(&self.host), Ok)
                .and_then(|mut stream| request(&mut stream).map(|value| (stream, value)));
            match attempt {
                Ok((stream, value)) => {
                    self.stream = Some(stream);
                    return Ok(value);
                }
                Err(error) if transient(&error) => last = error,
                Err(error) => return Err(error),
            }
        }
        Err(last)
    }

    /// Every archive below the root, sorted, with its size. Progress goes
    /// to `progress`, one call per folder.
    ///
    /// # Errors
    /// When a folder can't be listed even after retrying.
    pub(crate) fn crawl(&mut self, mut progress: impl FnMut(&str)) -> io::Result<Vec<Entry>> {
        let mut entries = Vec::new();
        let mut folders = vec![String::new()];
        while let Some(folder) = folders.pop() {
            progress(&folder);
            let remote = join(ROOT, &folder);
            let lines = self.with(|stream| stream.list(Some(&remote)).map_err(ftp_error))?;
            for file in lines.iter().filter_map(|line| File::from_str(line).ok()) {
                let path = join(&folder, file.name());
                if file.is_directory() {
                    if !matches!(file.name(), "." | "..") {
                        folders.push(path);
                    }
                } else if let Some(path) = RelPath::new(&path) {
                    let entry = Entry {
                        path,
                        size: u64::try_from(file.size()).ok(),
                    };
                    if entry.is_archive() {
                        entries.push(entry);
                    }
                }
            }
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(entries)
    }
}

impl Collection for Ftp {
    fn fetch(&mut self, entry: &Entry) -> io::Result<Vec<u8>> {
        let remote = join(ROOT, entry.path.as_str());
        self.with(|stream| {
            stream
                .retr(&remote, |reader| {
                    read_capped(reader, MAX_DOWNLOAD).map_err(suppaftp::FtpError::ConnectionError)
                })
                .map_err(ftp_error)
        })
    }
}

/// All of `reader`, unless it holds more than `max` bytes.
fn read_capped(reader: &mut dyn Read, max: u64) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    // One byte over tells too big from just right.
    reader.take(max.saturating_add(1)).read_to_end(&mut data)?;
    if data.len() as u64 > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("larger than {max} bytes"),
        ));
    }
    Ok(data)
}

/// `name` in `folder`, where an empty folder is the top.
fn join(folder: &str, name: &str) -> String {
    match (folder.is_empty(), name.is_empty()) {
        (true, _) => name.to_owned(),
        (_, true) => folder.to_owned(),
        _ => format!("{folder}/{name}"),
    }
}

/// A logged-in session with `host`, trying each of its addresses.
fn connect(host: &str) -> io::Result<FtpStream> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, format!("{host}: no address"));
    for address in (host, 21).to_socket_addrs()? {
        match FtpStream::connect_timeout(address, TIMEOUT) {
            Ok(stream) => return log_in(stream),
            Err(error) => last = ftp_error(error),
        }
    }
    Err(last)
}

fn log_in(stream: FtpStream) -> io::Result<FtpStream> {
    // Transfers get their own connections, which would otherwise wait forever.
    let mut stream = stream.passive_stream_builder(|address| {
        let data = TcpStream::connect_timeout(&address, TIMEOUT)
            .and_then(|data| {
                data.set_read_timeout(Some(TIMEOUT))?;
                data.set_write_timeout(Some(TIMEOUT))?;
                Ok(data)
            })
            .map_err(suppaftp::FtpError::ConnectionError)?;
        Ok(data)
    });
    stream.get_ref().set_read_timeout(Some(TIMEOUT))?;
    stream.login("anonymous", "anonymous").map_err(ftp_error)?;
    stream.transfer_type(FileType::Binary).map_err(ftp_error)?;
    Ok(stream)
}

fn ftp_error(error: suppaftp::FtpError) -> io::Error {
    match error {
        suppaftp::FtpError::ConnectionError(error) => error,
        // 5xx: the server refuses for good, so retrying is pointless.
        suppaftp::FtpError::UnexpectedResponse(response) if response.status.code() >= 500 => {
            io::Error::new(
                io::ErrorKind::NotFound,
                String::from_utf8_lossy(&response.body).trim().to_owned(),
            )
        }
        other => io::Error::other(other.to_string()),
    }
}

/// Whether trying again might work.
fn transient(error: &io::Error) -> bool {
    !matches!(
        error.kind(),
        io::ErrorKind::NotFound
            | io::ErrorKind::PermissionDenied
            | io::ErrorKind::InvalidInput
            | io::ErrorKind::InvalidData
    )
}

#[cfg(test)]
mod tests;
