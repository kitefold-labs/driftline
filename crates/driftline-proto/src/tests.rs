//! The generated types encode and decode, and keep fixed-point fields as integers.

use buffa::Message;

use crate::v1::{Element, PerturbationKind, QueuePerturbationRequest};

#[test]
fn an_sfixed32_amount_round_trips_as_raw_bits() {
    let request = QueuePerturbationRequest {
        kind: PerturbationKind::PERTURBATION_KIND_ADD_INORGANIC.into(),
        tile_id: 3,
        x: 127,
        y: 0,
        element: Element::ELEMENT_PHOSPHORUS.into(),
        // 1.5 in I16F16.
        amount: 98_304,
        ..Default::default()
    };
    let bytes = request.encode_to_vec();
    let back = QueuePerturbationRequest::decode_from_slice(&bytes).expect("decode");
    assert_eq!(back, request);
    assert_eq!(back.amount, 98_304);
}
