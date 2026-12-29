//! The perturbation log: torn tails, corruption and sequence checks.

use driftline_core::micro::Element;
use driftline_core::{Fx, Perturbation, PerturbationKind};
use driftline_durability::log::{LogError, LogFile};
use driftline_durability::{Wal, WalError};

fn p(seq: u64) -> Perturbation {
    Perturbation {
        seq,
        apply_tick: 10 + seq,
        kind: PerturbationKind::AddInorganic,
        tile: 0,
        x: 0,
        y: 0,
        element: Element::Phosphorus,
        amount: Fx::from_raw(3),
    }
}

fn write(path: &std::path::Path, entries: &[Perturbation]) {
    let (mut wal, ..) = Wal::open(path).expect("opens");
    for e in entries {
        wal.append(e).expect("appends");
    }
}

#[test]
fn entries_survive_a_reopen_and_seq_continues() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("wal.log");
    write(&path, &[p(0), p(1)]);
    let (mut wal, entries, torn) = Wal::open(&path).expect("opens");
    assert_eq!(entries, [p(0), p(1)]);
    assert!(!torn);
    assert_eq!(wal.next_seq(), 2);
    assert!(matches!(
        wal.append(&p(5)),
        Err(WalError::Sequence {
            expected: 2,
            found: 5
        })
    ));
    wal.append(&p(2)).expect("appends");
}

#[test]
fn a_cut_at_every_byte_of_the_last_entry_drops_it_and_says_so() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("wal.log");
    write(&path, &[p(0), p(1), p(2)]);
    let full = std::fs::read(&path).expect("reads");
    let last_start = {
        write(&dir.path().join("two"), &[p(0), p(1)]);
        std::fs::read(dir.path().join("two")).expect("reads").len()
    };
    for cut in last_start..full.len() {
        std::fs::write(&path, &full[..cut]).expect("writes");
        let (mut wal, entries, torn) = Wal::open(&path).expect("a torn tail is not an error");
        assert_eq!(entries, [p(0), p(1)], "cut {cut}");
        assert_eq!(torn, cut > last_start, "cut {cut}");
        // The torn bytes are gone from the file, so the next append is clean.
        wal.append(&p(2)).expect("appends");
        drop(wal);
        let (_, again, torn) = Wal::open(&path).expect("opens");
        assert_eq!(again, [p(0), p(1), p(2)], "cut {cut}");
        assert!(!torn);
    }
}

#[test]
fn a_corrupt_middle_record_is_an_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("wal.log");
    write(&path, &[p(0), p(1), p(2)]);
    let mut bytes = std::fs::read(&path).expect("reads");
    bytes[10] ^= 1;
    std::fs::write(&path, bytes).expect("writes");
    let err = Wal::open(&path).expect_err("corrupt");
    assert!(matches!(
        err,
        WalError::Log(LogError::Corrupt { offset: 0 })
    ));
    assert!(err.to_string().contains("corrupt"));
    assert!(std::error::Error::source(&err).is_some());
}

#[test]
fn a_seq_gap_a_foreign_record_and_trailing_bytes_are_errors() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("wal.log");
    let record = |entry: &Perturbation, extra: &[u8]| {
        let mut payload = Vec::new();
        entry.encode(&mut payload);
        payload.extend_from_slice(extra);
        payload
    };
    let build = |payloads: &[Vec<u8>]| {
        std::fs::write(&path, []).expect("clears");
        let mut log = LogFile::open(&path, 0).expect("opens");
        for payload in payloads {
            log.append(payload).expect("appends");
        }
    };
    build(&[record(&p(0), &[]), record(&p(2), &[])]);
    let err = Wal::open(&path).expect_err("gap");
    assert!(matches!(
        err,
        WalError::Sequence {
            expected: 1,
            found: 2
        }
    ));
    assert!(err.to_string().contains("expected seq 1"));
    assert!(std::error::Error::source(&err).is_none());

    build(&[b"not a perturbation".to_vec()]);
    assert!(matches!(Wal::open(&path), Err(WalError::Decode(_))));

    build(&[record(&p(0), &[0])]);
    assert!(matches!(Wal::open(&path), Err(WalError::Decode(_))));
}

#[test]
fn an_unreadable_path_is_an_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    assert!(matches!(Wal::open(dir.path()), Err(WalError::Log(_))));
    let err = Wal::open(&dir.path().join("missing").join("wal.log")).expect_err("no directory");
    assert!(matches!(err, WalError::Io(_)));
    assert!(err.to_string().contains("perturbation log"));
}
