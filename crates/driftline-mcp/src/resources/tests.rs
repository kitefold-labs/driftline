use super::*;

const HASH: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

#[test]
fn hex_is_lowercase_and_two_digits_per_byte() {
    assert_eq!(hex(&[0x00, 0x0a, 0xff]), "000aff");
    assert_eq!(hex(&[]), "");
}

#[test]
fn a_hash_is_64_hex_digits_in_either_case() {
    let lower = parse_hash(HASH).expect("hash");
    assert_eq!(lower[0], 0x00);
    assert_eq!(lower[1], 0x11);
    assert_eq!(lower[31], 0xff);
    assert_eq!(parse_hash(&HASH.to_uppercase()), Some(lower));
    for bad in [
        "",
        "ab",
        &HASH[1..],
        &format!("{HASH}0"),
        &HASH.replace('0', "g"),
    ] {
        assert_eq!(parse_hash(bad), None, "{bad}");
    }
}

#[test]
fn uris_name_the_epoch_health_and_genome_resources() {
    assert_eq!(parse_uri(EPOCH_URI), Ok(Target::Epoch));
    assert_eq!(parse_uri(HEALTH_URI), Ok(Target::Health));
    let Ok(Target::Genome(hash)) = parse_uri(&format!("driftline://genome/{HASH}")) else {
        panic!("a genome target");
    };
    assert_eq!(hex(&hash), HASH);
}

#[test]
fn other_uris_are_not_found_and_a_bad_hash_is_its_own_error() {
    for uri in [
        "driftline://world/default/ledger",
        "driftline://world/default/atmosphere",
        "driftline://world/default/epoch/extra",
        "driftline://world/default",
        "driftline://world/",
        "driftline://world/other/epoch",
        "driftline://other",
        "http://example.com/",
        "",
    ] {
        assert!(
            matches!(parse_uri(uri), Err(UriError::NotFound(_))),
            "{uri}"
        );
    }
    assert!(matches!(
        parse_uri("driftline://genome/xyz"),
        Err(UriError::BadHash(_))
    ));
}

#[test]
fn the_ledger_error_says_it_is_not_served_yet() {
    let Err(UriError::NotFound(message)) = parse_uri("driftline://world/default/ledger") else {
        panic!("not found");
    };
    assert!(message.contains("ledger is not served yet"), "{message}");
}
