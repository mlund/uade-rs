// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

use proptest::prelude::*;

use super::*;

fn entry(path: &str, size: Option<u64>) -> Entry {
    Entry {
        path: RelPath::new(path).unwrap(),
        size,
    }
}

#[test]
fn reads_its_own_format() {
    let text = "# comment\nGame/Fulton_Douglas/Immortal.lha\t53672\nDemo/Aho_Mika/x.lha\n";
    assert_eq!(
        parse_index(text),
        [
            entry("Game/Fulton_Douglas/Immortal.lha", Some(53672)),
            entry("Demo/Aho_Mika/x.lha", None),
        ]
    );
}

#[test]
fn reads_lftp_find_output() {
    let text = "pub/exotica/media/audio/UnExoticA/\n\
                pub/exotica/media/audio/UnExoticA/Game/\n\
                pub/exotica/media/audio/UnExoticA/Game/Fulton_Douglas/\n\
                pub/exotica/media/audio/UnExoticA/Game/Fulton_Douglas/Immortal.lha\n\
                pub/exotica/media/audio/UnExoticA/Game/Fulton_Douglas/Immortal.txt\n\
                pub/exotica/media/audio/UnExoticA/formats.txt\r\n\
                ./Demo/Aho_Mika/x.LHA\r\n";
    assert_eq!(
        parse_index(text),
        [
            entry("Game/Fulton_Douglas/Immortal.lha", None),
            entry("Demo/Aho_Mika/x.LHA", None),
        ]
    );
}

// Invariant: index paths never climb out of the cache.
#[test]
fn skips_unsafe_paths() {
    assert_eq!(parse_index("../../etc/x.lha\nGame/../../x.lha\n"), []);
}

#[test]
fn bad_sizes_are_unknown() {
    assert_eq!(
        parse_index("Game/A/x.lha\tbig\n"),
        [entry("Game/A/x.lha", None)]
    );
}

#[test]
fn labels_read_like_names() {
    assert_eq!(
        label(&entry(
            "Game/Fulton_Douglas/Will_Harveys_Zany_Golf.lha",
            None
        )),
        "Game · Fulton Douglas · Will Harveys Zany Golf"
    );
    assert_eq!(label(&entry("odd_one.lha", None)), "odd one.lha");
    assert_eq!(
        label(&entry("Game/A_B/Title.lha", Some(46641))),
        "Game · A B · Title (46 KiB)"
    );
}

fn archive_entry() -> impl Strategy<Value = Entry> {
    // `#` and the server's root name trip comment and prefix handling.
    let part = prop_oneof![
        "[A-Za-z0-9_ .#-]{1,12}",
        Just("UnExoticA".to_owned()),
        Just("pub".to_owned())
    ];
    (
        prop::collection::vec(part, 0..3),
        "[A-Za-z0-9_ -]{1,12}",
        prop::option::of(any::<u64>()),
    )
        .prop_filter_map("unsafe path", |(folders, stem, size)| {
            let mut parts = folders;
            parts.push(format!("{stem}.lha"));
            let path = RelPath::new(&parts.join("/"))?;
            // Only parts RelPath kept as given round-trip.
            (path.as_str() == parts.join("/")).then_some(Entry { path, size })
        })
}

proptest! {
    // Invariant: the index round-trips.
    #[test]
    fn index_round_trips(entries in prop::collection::vec(archive_entry(), 0..20)) {
        prop_assert_eq!(parse_index(&format_index(&entries)), entries);
    }
}

/// Talks to the real server; run by hand with `--ignored`.
#[test]
#[ignore = "network"]
fn fetches_and_unpacks_a_real_archive() {
    let mut ftp = Ftp::new(HOST);
    let bytes = ftp
        .fetch(&entry("Game/Fulton_Douglas/Immortal.lha", None))
        .unwrap();
    let members = crate::lha::unpack(&bytes).unwrap();
    assert!(!members.is_empty());
}

#[test]
fn commented_out_archives_are_skipped() {
    assert_eq!(parse_index("# Game/A/old.lha\nGame/A/new.lha\n").len(), 1);
}

#[test]
fn join_treats_empty_as_the_top() {
    assert_eq!(join("", "Game"), "Game");
    assert_eq!(join("/root", ""), "/root");
    assert_eq!(join("/root", "Game/x.lha"), "/root/Game/x.lha");
}

// Invariant: a download never exceeds its cap.
#[test]
fn downloads_are_capped() {
    assert_eq!(read_capped(&mut &b"abcd"[..], 4).unwrap(), b"abcd");
    let error = read_capped(&mut &b"abcde"[..], 4).err().unwrap();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn refusals_are_final_and_stalls_are_retried() {
    let reply = |code| {
        ftp_error(suppaftp::FtpError::UnexpectedResponse(
            suppaftp::types::Response::new(
                suppaftp::Status::from(code),
                b"550 No such file".to_vec(),
            ),
        ))
    };
    assert!(!transient(&reply(550)));
    assert!(transient(&reply(421)));
    assert!(transient(&io::Error::from(io::ErrorKind::TimedOut)));
    assert!(transient(&io::Error::from(io::ErrorKind::ConnectionReset)));
    assert!(!transient(&io::Error::from(
        io::ErrorKind::PermissionDenied
    )));
}

// Adversarial: folders the proptest never generates, one naming the
// archive itself and one starting like a comment.
#[test]
fn index_round_trips_awkward_folders() {
    let entries = vec![
        entry("Demo/Not_UnExoticA/x.lha", Some(1)),
        entry("#Hits/y.lha", Some(2)),
    ];
    assert_eq!(parse_index(&format_index(&entries)), entries);
}

#[test]
fn cd_audio_is_skipped() {
    let text = "Game/Avery_John/Legends_CD32_CDDA.lha\t90611616\n\
                Game/Unknown/Video_Creator_cdda.LZH\n\
                Game/Fulton_Douglas/Immortal.lha\t53672\n\
                Game/A/CDDA_Tools.lha\n";
    let paths: Vec<_> = parse_index(text)
        .into_iter()
        .map(|entry| entry.path.to_string())
        .collect();
    assert_eq!(
        paths,
        ["Game/Fulton_Douglas/Immortal.lha", "Game/A/CDDA_Tools.lha"]
    );
}

#[test]
fn bundled_index_lists_archives() {
    let entries = parse_index(BUNDLED);
    assert!(entries.len() > 1000, "{}", entries.len());
    assert!(entries.iter().all(|entry| !is_cd_audio(entry)));
}

#[test]
fn a_named_index_wins() {
    let named = PathBuf::from("named.txt");
    let source = IndexSource::choose(Some(named.clone()), Some(std::env::temp_dir()));
    assert!(matches!(source, IndexSource::File(path) if path == named));
}

#[test]
fn a_saved_index_beats_the_bundled_one() {
    let saved = std::env::temp_dir();
    let source = IndexSource::choose(None, Some(saved.clone()));
    assert!(matches!(source, IndexSource::File(path) if path == saved));
}

#[test]
fn without_a_saved_index_the_bundled_one_is_read() {
    let missing = std::env::temp_dir().join("uade-rs-no-such-index.txt");
    let source = IndexSource::choose(None, Some(missing));
    assert!(matches!(source, IndexSource::Bundled));
    assert_eq!(source.read().unwrap(), BUNDLED);
    assert!(matches!(
        IndexSource::choose(None, None),
        IndexSource::Bundled
    ));
}

#[test]
fn a_missing_named_index_is_an_error() {
    let missing = std::env::temp_dir().join("uade-rs-no-such-index.txt");
    let source = IndexSource::choose(Some(missing), None);
    assert_eq!(source.read().unwrap_err().kind(), io::ErrorKind::NotFound);
}
