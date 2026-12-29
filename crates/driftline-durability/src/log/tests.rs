use super::*;

fn bytes(payloads: &[&[u8]]) -> Vec<u8> {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("log");
    let mut log = LogFile::open(&path, 0).expect("opens");
    for p in payloads {
        log.append(p).expect("appends");
    }
    std::fs::read(path).expect("reads")
}

#[test]
fn records_round_trip_through_a_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("log");
    let mut log = LogFile::open(&path, 0).expect("opens");
    log.append(b"one").expect("appends");
    log.append(b"").expect("appends");
    drop(log);
    let found = scan(&path).expect("reads");
    assert_eq!(found.records, [b"one".to_vec(), Vec::new()]);
    assert!(!found.torn);
    // Appending after a reopen continues the file.
    let mut log = LogFile::open(&path, found.valid_len).expect("opens");
    log.append(b"three").expect("appends");
    assert_eq!(scan(&path).expect("reads").records.len(), 3);
}

#[test]
fn a_missing_file_is_an_empty_log() {
    let dir = tempfile::tempdir().expect("temp dir");
    let found = scan(&dir.path().join("nothing")).expect("reads");
    assert_eq!(
        (found.records.len(), found.valid_len, found.torn),
        (0, 0, false)
    );
}

#[test]
fn a_cut_at_every_byte_of_the_last_record_drops_only_that_record() {
    let full = bytes(&[b"first", b"second", b"third"]);
    let last_start = bytes(&[b"first", b"second"]).len();
    for cut in last_start..full.len() {
        let found = parse(&full[..cut]).expect("a torn tail is not an error");
        assert_eq!(
            found.records,
            [b"first".to_vec(), b"second".to_vec()],
            "cut {cut}"
        );
        assert_eq!(found.valid_len, u64::try_from(last_start).expect("small"));
        assert_eq!(found.torn, cut > last_start, "cut {cut}");
    }
    assert_eq!(parse(&full).expect("whole").records.len(), 3);
}

#[test]
fn a_bad_checksum_on_the_last_record_is_a_torn_tail() {
    let mut full = bytes(&[b"first", b"second"]);
    *full.last_mut().expect("bytes") ^= 1;
    let found = parse(&full).expect("torn");
    assert_eq!(found.records, [b"first".to_vec()]);
    assert!(found.torn);
}

#[test]
fn a_bad_record_before_the_tail_is_corruption() {
    let mut full = bytes(&[b"first", b"second", b"third"]);
    full[5] ^= 1; // inside the first record's payload
    let err = parse(&full).expect_err("corrupt");
    assert!(matches!(err, LogError::Corrupt { offset: 0 }));
    assert!(err.to_string().contains("corrupt"));
    assert!(std::error::Error::source(&err).is_none());
}

#[test]
fn opening_with_a_valid_length_cuts_the_torn_tail() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("log");
    let full = bytes(&[b"first", b"second"]);
    std::fs::write(&path, &full[..full.len() - 3]).expect("writes");
    let found = scan(&path).expect("reads");
    assert!(found.torn);
    let mut log = LogFile::open(&path, found.valid_len).expect("opens");
    log.append(b"again").expect("appends");
    let after = scan(&path).expect("reads");
    assert_eq!(after.records, [b"first".to_vec(), b"again".to_vec()]);
    assert!(!after.torn);
}

#[test]
fn a_directory_is_an_io_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    let err = scan(dir.path()).expect_err("a directory is not a log");
    assert!(matches!(err, LogError::Io(_)));
    assert!(std::error::Error::source(&err).is_some());
}
