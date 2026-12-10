// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

use std::collections::BTreeMap;

use proptest::prelude::*;

use super::*;
use crate::lha::tests::{Stored, archive};

/// A fresh, empty directory under the system's temporary one.
fn scratch(name: &str) -> PathBuf {
    let directory =
        std::env::temp_dir().join(format!("uade-rs-collection-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

/// Serves bytes from memory and counts the fetches.
#[derive(Default)]
struct Memory {
    files: BTreeMap<String, Vec<u8>>,
    fetches: usize,
}

impl Collection for Memory {
    fn fetch(&mut self, entry: &Entry) -> io::Result<Vec<u8>> {
        self.fetches += 1;
        self.files
            .get(entry.path.as_str())
            .cloned()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }
}

fn entry(path: &str) -> Entry {
    Entry {
        path: RelPath::new(path).unwrap(),
        size: None,
    }
}

/// Files, and directories that aren't bare parents, left below `root`.
fn leftovers(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for item in std::fs::read_dir(root).unwrap() {
        let path = item.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !path.is_dir() || name.starts_with('.') || name.contains(".lha") {
            found.push(path);
        } else {
            found.extend(leftovers(&path));
        }
    }
    found
}

fn relative(root: &Path, files: &[PathBuf]) -> Vec<String> {
    files
        .iter()
        .map(|file| {
            file.strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect()
}

#[test]
fn rel_path_normalises() {
    let path = |text| RelPath::new(text).map(|path| path.to_string());
    assert_eq!(path("Game/A_B/x.lha").as_deref(), Some("Game/A_B/x.lha"));
    assert_eq!(path("./Game//x.lha").as_deref(), Some("Game/x.lha"));
    assert_eq!(path("/abs\\x").as_deref(), Some("abs/x"));
}

// Invariant: a relative path never climbs out or names nothing.
#[test]
fn rel_path_refuses_escapes_and_nothing() {
    for text in [
        "..",
        "a/../b",
        "a\\..\\..\\b",
        "",
        "/",
        "./.",
        "DH0:",
        "DH0:music/x",
        "Game/Foo:Bar/x.lha",
        "what?.lha",
        "a*b",
        "Game/foo./x.lha",
        "Game/x.lha ",
        "CON",
        "Game/nul.txt/x.lha",
        "lpt9.lha",
        "a\nb",
        "a\tb",
    ] {
        assert_eq!(RelPath::new(text), None, "{text:?}");
    }
}

#[test]
fn rel_path_parts() {
    let path = RelPath::new("Game/Fulton_Douglas/Immortal.lha").unwrap();
    assert_eq!(path.file_name(), "Immortal.lha");
    assert_eq!(
        path.under(Path::new("root")),
        Path::new("root")
            .join("Game")
            .join("Fulton_Douglas")
            .join("Immortal.lha")
    );
}

proptest! {
    // Invariant: whatever the text, a RelPath stays below its root.
    #[test]
    fn rel_path_stays_below_root(text in "[a-zA-Z0-9./\\\\:_ -]{0,40}") {
        if let Some(path) = RelPath::new(&text) {
            let root = Path::new("root");
            let joined = path.under(root);
            let below = joined.strip_prefix(root).unwrap();
            prop_assert!(below.components().all(|part| matches!(part, std::path::Component::Normal(_))));
            prop_assert!(!path.as_str().split('/').any(|part| part.is_empty() || part == "." || part == ".."));
            prop_assert_eq!(RelPath::new(path.as_str()), Some(path.clone()));
        }
    }
}

#[test]
fn archives_are_known_by_extension() {
    assert!(entry("Game/A/x.lha").is_archive());
    assert!(entry("Game/A/x.LZH").is_archive());
    assert!(!entry("MUSICIANS/H/Commando.sid").is_archive());
}

#[test]
fn open_unpacks_an_archive() {
    let root = scratch("unpacks");
    let mut source = Memory::default();
    source.files.insert(
        "Game/A/x.lha".to_owned(),
        archive(&[
            Stored::file("mdat.x", b"music"),
            Stored::file("instruments\\p.ss", b"p"),
        ]),
    );
    let cache = Cache::new(root.clone());
    let files = cache.open(&mut source, &entry("Game/A/x.lha")).unwrap();
    let directory = cache.directory(&entry("Game/A/x.lha"));
    assert!(directory.starts_with(root.join("Game").join("A")));
    // Invariant: members keep their relative layout.
    assert_eq!(relative(&directory, &files), ["instruments/p.ss", "mdat.x"]);
    assert_eq!(std::fs::read(&files[1]).unwrap(), b"music");
    std::fs::remove_dir_all(root).unwrap();
}

// Invariant: an entry is fetched at most once.
#[test]
fn open_twice_fetches_once() {
    let root = scratch("once");
    let mut source = Memory::default();
    source.files.insert(
        "Game/A/x.lha".to_owned(),
        archive(&[Stored::file("mdat.x", b"music")]),
    );
    let cache = Cache::new(root.clone());
    let first = cache.open(&mut source, &entry("Game/A/x.lha")).unwrap();
    source.files.clear();
    let second = cache.open(&mut source, &entry("Game/A/x.lha")).unwrap();
    assert_eq!(source.fetches, 1);
    assert_eq!(first, second);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn open_stores_a_lone_tune() {
    let root = scratch("lone");
    let mut source = Memory::default();
    source
        .files
        .insert("MUSICIANS/H/Commando.sid".to_owned(), b"PSID".to_vec());
    let cache = Cache::new(root.clone());
    let files = cache
        .open(&mut source, &entry("MUSICIANS/H/Commando.sid"))
        .unwrap();
    let directory = cache.directory(&entry("MUSICIANS/H/Commando.sid"));
    assert_eq!(relative(&directory, &files), ["Commando.sid"]);
    std::fs::remove_dir_all(root).unwrap();
}

// Invariant: a failed open leaves nothing cached, so the next one retries.
#[test]
fn failed_unpack_leaves_nothing() {
    let root = scratch("failed");
    let mut source = Memory::default();
    let mut corrupt = archive(&[Stored::file("mdat.x", b"music")]);
    let last = corrupt.len() - 2;
    corrupt[last] ^= 0xFF;
    source.files.insert("Game/A/x.lha".to_owned(), corrupt);
    let cache = Cache::new(root.clone());
    assert!(cache.open(&mut source, &entry("Game/A/x.lha")).is_err());
    assert_eq!(leftovers(&root), Vec::<PathBuf>::new());
    source.files.insert(
        "Game/A/x.lha".to_owned(),
        archive(&[Stored::file("mdat.x", b"music")]),
    );
    assert!(cache.open(&mut source, &entry("Game/A/x.lha")).is_ok());
    assert_eq!(source.fetches, 2);
    std::fs::remove_dir_all(root).unwrap();
}

// Invariant: a failed open leaves nothing cached.
#[test]
fn failed_write_leaves_nothing() {
    let root = scratch("clash");
    let mut source = Memory::default();
    // A file and a directory of the same name can't both be written.
    source.files.insert(
        "Game/A/x.lha".to_owned(),
        archive(&[Stored::file("a", b"file"), Stored::file("a\\b", b"child")]),
    );
    let cache = Cache::new(root.clone());
    assert!(cache.open(&mut source, &entry("Game/A/x.lha")).is_err());
    assert_eq!(leftovers(&root), Vec::<PathBuf>::new());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_fetch_leaves_nothing() {
    let root = scratch("missing");
    let mut source = Memory::default();
    assert!(
        Cache::new(root.clone())
            .open(&mut source, &entry("Game/A/x.lha"))
            .is_err()
    );
    assert_eq!(leftovers(&root), Vec::<PathBuf>::new());
    std::fs::remove_dir_all(root).unwrap();
}

// Invariant: the default cache is the user's alone.
#[cfg(unix)]
#[test]
fn shared_cache_folders_are_refused() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("uade-rs-private-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    private_directory(&root).unwrap();
    assert_eq!(
        std::fs::metadata(&root).unwrap().permissions().mode() & 0o777,
        0o700
    );
    // Reuse is fine while it stays private.
    private_directory(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(private_directory(&root).is_err());
    std::fs::remove_dir_all(&root).unwrap();
    let target = std::env::temp_dir();
    std::os::unix::fs::symlink(&target, &root).unwrap();
    assert!(private_directory(&root).is_err());
    std::fs::remove_file(&root).unwrap();
}

// Invariant: sanitising never climbs out, and its result is storable.
#[test]
fn sanitized_makes_amiga_names_storable() {
    let path = |text| RelPath::sanitized(text).map(|path| path.to_string());
    assert_eq!(path("DH0:music/x").as_deref(), Some("music/x"));
    assert_eq!(path("what?.mod").as_deref(), Some("what_.mod"));
    assert_eq!(path("dots... /aux.mod").as_deref(), Some("dots/_aux.mod"));
    assert_eq!(path("com10.mod").as_deref(), Some("com10.mod"));
    assert_eq!(path("../x").as_deref(), None);
    assert_eq!(path("...").as_deref(), None);
}

proptest! {
    // Invariant: whatever the name, a sanitized path is a valid RelPath.
    #[test]
    fn sanitized_is_always_valid(text in "[a-zA-Z0-9./\\\\:_ ?*<>|\"-]{0,30}") {
        if let Some(path) = RelPath::sanitized(&text) {
            prop_assert_eq!(RelPath::new(path.as_str()), Some(path));
        }
    }
}

#[test]
fn replace_atomically_swaps_a_file_whole() {
    let root = scratch("atomic");
    let target = root.join("deep").join("index.txt");
    replace_atomically(&target, |staging| std::fs::write(staging, "one")).unwrap();
    replace_atomically(&target, |staging| std::fs::write(staging, "two")).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "two");
    // A failed write keeps the old file and leaves no staging behind.
    assert!(
        replace_atomically(&target, |staging| {
            std::fs::write(staging, "half")?;
            Err(io::Error::other("crawl failed"))
        })
        .is_err()
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "two");
    assert_eq!(std::fs::read_dir(root.join("deep")).unwrap().count(), 1);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn replace_atomically_keeps_a_folder_another_filled() {
    let root = scratch("kept");
    let target = root.join("x.lha");
    std::fs::create_dir_all(target.join("theirs")).unwrap();
    replace_atomically(&target, |staging| {
        std::fs::create_dir(staging)?;
        std::fs::write(staging.join("ours"), "x")
    })
    .unwrap();
    assert!(target.join("theirs").exists());
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
    std::fs::remove_dir_all(root).unwrap();
}

// Adversarial: entries differing only in case are distinct archives, but a
// case-insensitive file system (macOS, Windows) gives them one directory.
#[test]
fn entries_differing_in_case_are_cached_apart() {
    let root = scratch("case");
    let mut source = Memory::default();
    source.files.insert(
        "Game/A/Foo.lha".to_owned(),
        archive(&[Stored::file("mdat.foo", b"upper")]),
    );
    source.files.insert(
        "Game/A/foo.lha".to_owned(),
        archive(&[Stored::file("mdat.foo", b"lower")]),
    );
    let cache = Cache::new(root.clone());
    let upper = cache.open(&mut source, &entry("Game/A/Foo.lha")).unwrap();
    let lower = cache.open(&mut source, &entry("Game/A/foo.lha")).unwrap();
    assert_eq!(std::fs::read(&upper[0]).unwrap(), b"upper");
    assert_eq!(std::fs::read(&lower[0]).unwrap(), b"lower");
    std::fs::remove_dir_all(root).unwrap();
}

// Adversarial: sanitizing can map two members to one name; the later one
// must not silently replace the earlier.
#[test]
fn members_sanitized_to_one_name_are_not_lost() {
    let root = scratch("sanitized-clash");
    let mut source = Memory::default();
    source.files.insert(
        "Game/A/x.lha".to_owned(),
        archive(&[
            Stored::file("smp.a?", b"first"),
            Stored::file("smp.a_", b"second"),
        ]),
    );
    let opened = Cache::new(root.clone()).open(&mut source, &entry("Game/A/x.lha"));
    let kept = opened.as_ref().map(|files| {
        files
            .iter()
            .map(|file| std::fs::read(file).unwrap())
            .collect::<Vec<_>>()
    });
    let _ = std::fs::remove_dir_all(&root);
    // Either both survive or the open fails; never one silently gone.
    if let Ok(kept) = kept {
        assert_eq!(kept.len(), 2, "a member was overwritten");
    }
}

// Invariant: no member overwrites another, even where case is ignored.
#[test]
fn members_differing_in_case_are_kept_apart() {
    let mut members = vec![
        lha::Member {
            path: RelPath::new("smp.x").unwrap(),
            data: b"a".to_vec(),
        },
        lha::Member {
            path: RelPath::new("SMP.x").unwrap(),
            data: b"b".to_vec(),
        },
        lha::Member {
            path: RelPath::new("Smp.X").unwrap(),
            data: b"c".to_vec(),
        },
    ];
    keep_apart(&mut members);
    let names: Vec<_> = members.iter().map(|member| member.path.as_str()).collect();
    assert_eq!(names, ["smp.x", "SMP.x~2", "Smp.X~3"]);
}

// Invariant: a member keeps its own name; only clashing copies are renamed.
#[test]
fn a_member_keeps_its_own_name() {
    let mut members: Vec<lha::Member> = ["a", "A", "a~2"]
        .into_iter()
        .map(|name| lha::Member {
            path: RelPath::new(name).unwrap(),
            data: name.as_bytes().to_vec(),
        })
        .collect();
    keep_apart(&mut members);
    let names: Vec<_> = members.iter().map(|member| member.path.as_str()).collect();
    assert_eq!(names, ["a", "A~3", "a~2"]);
}

/// A collection that answers only when the test lets it.
struct Gated {
    inner: Memory,
    gate: std::sync::mpsc::Receiver<()>,
}

impl Collection for Gated {
    fn fetch(&mut self, entry: &Entry) -> io::Result<Vec<u8>> {
        self.gate
            .recv()
            .map_err(|_| io::Error::other("gate closed"))?;
        self.inner.fetch(entry)
    }
}

/// Polls until `fetcher` answers, or a few seconds pass.
fn answer(fetcher: &mut Fetcher) -> (Entry, io::Result<Unpacked>) {
    for _ in 0..500 {
        if let Some(answer) = fetcher.poll() {
            return answer;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("no answer");
}

// Invariant: the caller never waits on the server.
#[test]
fn fetcher_never_blocks_and_answers_the_latest() {
    let root = scratch("fetcher");
    let mut inner = Memory::default();
    for name in ["Game/A/old.lha", "Game/A/new.lha"] {
        inner.files.insert(
            name.to_owned(),
            archive(&[Stored::file("mdat.x", name.as_bytes())]),
        );
    }
    let (open, gate) = std::sync::mpsc::channel();
    let mut fetcher = Fetcher::spawn(Gated { inner, gate }, Cache::new(root.clone()));
    fetcher.request(entry("Game/A/old.lha")).unwrap();
    fetcher.request(entry("Game/A/new.lha")).unwrap();
    // The server hasn't answered: nothing yet, and no wait for it.
    assert!(fetcher.poll().is_none());
    open.send(()).unwrap();
    open.send(()).unwrap();
    let (opened, result) = answer(&mut fetcher);
    // The superseded request is dropped, not shown.
    assert_eq!(opened, entry("Game/A/new.lha"));
    let unpacked = result.unwrap();
    assert_eq!(unpacked.files.len(), 1);
    assert_eq!(
        std::fs::read(&unpacked.files[0]).unwrap(),
        b"Game/A/new.lha"
    );
    assert!(unpacked.files[0].starts_with(&unpacked.directory));
    assert!(fetcher.poll().is_none());
    // The superseded one was still cached.
    assert!(cache_holds(&root, "Game/A/old.lha"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn fetcher_reports_failures() {
    let root = scratch("fetcher-fails");
    let mut fetcher = Fetcher::spawn(Memory::default(), Cache::new(root.clone()));
    fetcher.request(entry("Game/A/missing.lha")).unwrap();
    let (opened, result) = answer(&mut fetcher);
    assert_eq!(opened, entry("Game/A/missing.lha"));
    assert_eq!(result.err().unwrap().kind(), io::ErrorKind::NotFound);
    std::fs::remove_dir_all(root).unwrap();
}

/// A gated collection whose first fetch fails, as a dropped connection does.
struct FailsFirst {
    gated: Gated,
    failed: bool,
}

impl Collection for FailsFirst {
    fn fetch(&mut self, entry: &Entry) -> io::Result<Vec<u8>> {
        let result = self.gated.fetch(entry);
        if self.failed {
            return result;
        }
        self.failed = true;
        Err(io::Error::from(io::ErrorKind::ConnectionReset))
    }
}

// Invariant: the latest request is answered, even when an earlier one was
// for the same entry.
#[test]
fn fetcher_answers_a_repeated_request_not_its_predecessor() {
    let root = scratch("fetcher-repeat");
    let mut inner = Memory::default();
    inner.files.insert(
        "Game/A/song.lha".to_owned(),
        archive(&[Stored::file("mdat.x", b"tune")]),
    );
    let (open, gate) = std::sync::mpsc::channel();
    let source = FailsFirst {
        gated: Gated { inner, gate },
        failed: false,
    };
    let mut fetcher = Fetcher::spawn(source, Cache::new(root.clone()));
    fetcher.request(entry("Game/A/song.lha")).unwrap();
    fetcher.request(entry("Game/A/song.lha")).unwrap();
    open.send(()).unwrap();
    open.send(()).unwrap();
    let (opened, result) = answer(&mut fetcher);
    assert_eq!(opened, entry("Game/A/song.lha"));
    assert_eq!(result.unwrap().files.len(), 1);
    assert!(fetcher.poll().is_none());
    std::fs::remove_dir_all(root).unwrap();
}

fn cache_holds(root: &Path, path: &str) -> bool {
    Cache::new(root.to_path_buf())
        .directory(&entry(path))
        .is_dir()
}

// Invariant: cache folder names stay the same across versions, or every
// cached archive would be fetched again.
#[test]
fn cache_hash_is_standard_fnv1a() {
    assert_eq!(fnv1a(""), 0x811c_9dc5);
    assert_eq!(fnv1a("a"), 0xe40c_292c);
    assert_eq!(fnv1a("foobar"), 0xbf9c_f968);
}
