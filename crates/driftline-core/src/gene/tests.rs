use super::*;

const ID: HomologyId = HomologyId(0x0102_0304_0506_0708);

#[test]
fn golden_bytes_pin_the_layout() {
    let g = Gene::connection(ID, Condition::Surface, 0xAA, 0xBB, -2);
    assert_eq!(
        g.encode(),
        [
            0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, // id, LE
            13, 2, 0xAA, 0xBB, 0xFE, 0xFF, 0, 0, // kind, condition, params
        ]
    );
}

#[test]
fn every_kind_and_condition_round_trips() {
    for kind in GeneKind::ALL {
        for condition in Condition::ALL {
            let g = Gene::new(ID, kind, condition, 0xABCD_EF01_2345).unwrap();
            assert_eq!(Gene::decode(g.encode()), Ok(g));
        }
    }
}

#[test]
fn connection_round_trips_including_extreme_weights() {
    for weight in [i16::MIN, -1, 0, 1, i16::MAX] {
        let g = Gene::connection(ID, Condition::Bonded, 7, 255, weight);
        let back = Gene::decode(g.encode()).unwrap();
        assert_eq!(back.connection_params(), Some((7, 255, weight)));
        assert_eq!(back.node_bias_params(), None);
    }
}

#[test]
fn node_bias_round_trips_including_extreme_values() {
    for bias in [i16::MIN, 0, i16::MAX] {
        let g = Gene::node_bias(ID, Condition::Interior, 9, bias);
        let back = Gene::decode(g.encode()).unwrap();
        assert_eq!(back.node_bias_params(), Some((9, bias)));
        assert_eq!(back.connection_params(), None);
    }
}

#[test]
fn unknown_kind_and_condition_are_errors() {
    let mut bytes = Gene::new(ID, GeneKind::Armor, Condition::Always, 0)
        .unwrap()
        .encode();
    bytes[8] = 15;
    assert_eq!(Gene::decode(bytes), Err(GeneError::UnknownKind(15)));
    bytes[8] = 0;
    bytes[9] = 4;
    assert_eq!(Gene::decode(bytes), Err(GeneError::UnknownCondition(4)));
}

#[test]
fn params_wider_than_48_bits_are_rejected() {
    let err = Gene::new(ID, GeneKind::Armor, Condition::Always, 1 << 48).unwrap_err();
    assert_eq!(err, GeneError::ParamsTooWide(1 << 48));
    assert!(Gene::new(ID, GeneKind::Armor, Condition::Always, (1 << 48) - 1).is_ok());
}

#[test]
fn errors_display() {
    assert!(GeneError::UnknownKind(9).to_string().contains("kind 9"));
    assert!(
        GeneError::UnknownCondition(9)
            .to_string()
            .contains("condition 9")
    );
    assert!(GeneError::ParamsTooWide(1).to_string().contains("48 bits"));
}

#[test]
fn homology_id_is_a_pure_function_of_the_event() {
    let key = Key::entity(1, 2, 3, 0);
    assert_eq!(HomologyId::from_event(&key), HomologyId::from_event(&key));
    // Pinned so a change to the stream or the word order is visible.
    assert_eq!(
        HomologyId::from_event(&key),
        HomologyId(EXPECTED_KEY_1_2_3_0)
    );
}

#[test]
fn homology_id_differs_across_seed_tick_entity_and_salt() {
    let base = HomologyId::from_event(&Key::entity(1, 2, 3, 0));
    for key in [
        Key::entity(9, 2, 3, 0),
        Key::entity(1, 9, 3, 0),
        Key::entity(1, 2, 9, 0),
        Key::entity(1, 2, 3, 1),
    ] {
        assert_ne!(HomologyId::from_event(&key), base);
    }
}
const EXPECTED_KEY_1_2_3_0: u64 = 14_783_065_802_544_476_936;
