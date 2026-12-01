use super::*;

/// draft-strombergson-chacha-test-vectors, TC1, 8 rounds: all-zero key, counter and
/// nonce, first 32 keystream bytes.
#[test]
fn matches_published_chacha8_vector() {
    let mut state = [0_u32; 16];
    state[..4].copy_from_slice(&CONSTANTS);
    let out = chacha8_block(&state);
    let bytes: Vec<u8> = out[..8].iter().flat_map(|w| w.to_le_bytes()).collect();
    let expected: [u8; 32] = [
        0x3e, 0x00, 0xef, 0x2f, 0x89, 0x5f, 0x40, 0xd6, 0x7f, 0x5b, 0xb8, 0xe8, 0x1f, 0x09, 0xa5,
        0xa1, 0x2c, 0x84, 0x0e, 0xc3, 0xce, 0x9a, 0x7f, 0x3b, 0x18, 0x1b, 0xe1, 0x88, 0xef, 0x71,
        0x1a, 0x1e,
    ];
    assert_eq!(bytes, expected.to_vec());
}
