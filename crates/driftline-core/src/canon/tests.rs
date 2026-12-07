use super::*;
use crate::genome::Genome;

#[test]
fn every_primitive_is_little_endian_and_fixed_width() {
    let mut out = Vec::new();
    let mut w = Writer::new(&mut out);
    w.u8(0x01);
    w.u16(0x0302);
    w.u32(0x0706_0504);
    w.u64(0x0F0E_0D0C_0B0A_0908);
    w.i32(-2);
    w.i64(-3);
    let mut want: Vec<u8> = (1..=15).collect();
    want.extend([0xFE, 0xFF, 0xFF, 0xFF]);
    want.extend([0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    assert_eq!(out, want);

    let mut r = Reader::new(&out);
    assert_eq!(r.u8(), Ok(0x01));
    assert_eq!(r.u16(), Ok(0x0302));
    assert_eq!(r.u32(), Ok(0x0706_0504));
    assert_eq!(r.u64(), Ok(0x0F0E_0D0C_0B0A_0908));
    assert_eq!(r.i32(), Ok(-2));
    assert_eq!(r.i64(), Ok(-3));
    assert_eq!(r.finish(), Ok(()));
}

#[test]
fn a_byte_string_has_a_u32_length_and_no_padding() {
    let mut out = Vec::new();
    let mut w = Writer::new(&mut out);
    w.bytes(b"abc");
    w.bytes(b"");
    assert_eq!(out, [3, 0, 0, 0, b'a', b'b', b'c', 0, 0, 0, 0]);

    let mut r = Reader::new(&out);
    assert_eq!(r.bytes(), Ok(&b"abc"[..]));
    assert_eq!(r.bytes(), Ok(&b""[..]));
    assert_eq!(r.finish(), Ok(()));
}

#[test]
fn a_short_read_is_truncated_and_consumes_nothing() {
    let bytes = [1, 2, 3];
    let mut r = Reader::new(&bytes);
    assert_eq!(r.u32(), Err(CanonError::Truncated));
    assert_eq!(r.u64(), Err(CanonError::Truncated));
    assert_eq!(r.i32(), Err(CanonError::Truncated));
    assert_eq!(r.i64(), Err(CanonError::Truncated));
    assert_eq!(r.take(4), Err(CanonError::Truncated));
    assert_eq!(r.u16(), Ok(0x0201));
    assert_eq!(r.u8(), Ok(3));
    assert_eq!(r.u8(), Err(CanonError::Truncated));
    assert_eq!(r.u16(), Err(CanonError::Truncated));
    assert_eq!(r.bytes(), Err(CanonError::Truncated));
    assert_eq!(r.count(1), Err(CanonError::Truncated));
}

#[test]
fn a_forged_length_is_rejected() {
    // Declares u32::MAX bytes and holds two.
    let bytes = [0xFF, 0xFF, 0xFF, 0xFF, 1, 2];
    assert_eq!(Reader::new(&bytes).bytes(), Err(CanonError::Truncated));
    assert_eq!(
        Reader::new(&bytes).take(u32::MAX),
        Err(CanonError::Truncated)
    );
    // u32::MAX items of u32::MAX bytes: the product is compared without overflowing.
    assert_eq!(
        Reader::new(&bytes).count(u32::MAX),
        Err(CanonError::Truncated)
    );
}

#[test]
fn a_count_must_fit_the_remaining_bytes() {
    // Three items, six bytes left.
    let bytes = [3, 0, 0, 0, 1, 2, 3, 4, 5, 6];
    assert_eq!(Reader::new(&bytes).count(2), Ok(3));
    assert_eq!(Reader::new(&bytes).count(0), Ok(3));
    assert_eq!(Reader::new(&bytes).count(3), Err(CanonError::Truncated));
}

#[test]
fn finish_rejects_unread_bytes() {
    let mut r = Reader::new(&[1, 2]);
    assert_eq!(r.u8(), Ok(1));
    assert_eq!(r.finish(), Err(CanonError::TrailingBytes));
}

#[test]
fn errors_describe_themselves() {
    let genome = Genome::decode(&[]).unwrap_err();
    let patch = micro::MicroPatch::decode(&[]).unwrap_err();
    for (error, text) in [
        (CanonError::Truncated, "truncated"),
        (CanonError::TrailingBytes, "trailing"),
        (CanonError::Magic, "magic"),
        (CanonError::Version(7), "version 7"),
        (CanonError::Genome(genome), "genome"),
        (CanonError::DuplicateGenome, "same genome"),
        (CanonError::Patch(patch), "patch"),
        (CanonError::OrganismIds, "ids"),
        (CanonError::Capacity, "allowed"),
        (CanonError::Position, "off its patch"),
        (CanonError::RadiationFlux, "flux"),
        (CanonError::UnknownGenotype, "unknown genotype"),
        (CanonError::LiveCount, "live count"),
        (CanonError::NextEntityId, "next entity id"),
        (CanonError::Compression, "zstd"),
        (CanonError::TooLarge, "allowed size"),
    ] {
        assert!(error.to_string().contains(text), "{error}");
        let nested = matches!(error, CanonError::Genome(_) | CanonError::Patch(_));
        assert_eq!(error.source().is_some(), nested, "{error}");
    }
}
