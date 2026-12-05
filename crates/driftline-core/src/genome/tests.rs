use super::*;
use crate::gene::{Condition, GeneKind, HomologyId};
use crate::rng::{ChaCha8, Draws, Key};
use std::error::Error;

fn gene(id: u64, params: u64) -> Gene {
    Gene::new(HomologyId(id), GeneKind::Uptake, Condition::Always, params).unwrap()
}

fn sample() -> Genome {
    Genome::new(vec![gene(30, 1), gene(10, 2), gene(20, 3)]).unwrap()
}

#[test]
fn constructor_sorts_by_homology_id() {
    let ids: Vec<u64> = sample().genes().iter().map(|g| g.homology_id.0).collect();
    assert_eq!(ids, [10, 20, 30]);
}

#[test]
fn constructor_rejects_duplicate_ids() {
    let err = Genome::new(vec![gene(5, 1), gene(7, 1), gene(5, 2)]).unwrap_err();
    assert_eq!(err, GenomeError::DuplicateId(5));
}

#[test]
fn encoding_round_trips_and_has_a_length_prefix() {
    let g = sample();
    let bytes = g.encode();
    assert_eq!(bytes.len(), 4 + 3 * 16);
    assert_eq!(bytes[..4], 3u32.to_le_bytes());
    assert_eq!(Genome::decode(&bytes), Ok(g));
    assert_eq!(
        Genome::decode(&Genome::new(vec![]).unwrap().encode())
            .unwrap()
            .genes(),
        []
    );
}

#[test]
fn decode_rejects_truncated_and_over_long_input() {
    let bytes = sample().encode();
    assert_eq!(Genome::decode(&bytes[..2]), Err(GenomeError::Truncated));
    assert_eq!(
        Genome::decode(&bytes[..bytes.len() - 1]),
        Err(GenomeError::Truncated)
    );
    let mut long = bytes;
    long.push(0);
    assert_eq!(Genome::decode(&long), Err(GenomeError::TrailingBytes));
}

#[test]
fn decode_rejects_a_forged_huge_count_without_allocating() {
    assert_eq!(
        Genome::decode(&u32::MAX.to_le_bytes()),
        Err(GenomeError::Truncated)
    );
}

#[test]
fn decode_rejects_unsorted_and_duplicate_ids() {
    let encode = |genes: [Gene; 2]| {
        let mut b = 2u32.to_le_bytes().to_vec();
        for g in genes {
            b.extend_from_slice(&g.encode());
        }
        b
    };
    assert_eq!(
        Genome::decode(&encode([gene(2, 0), gene(1, 0)])),
        Err(GenomeError::Unsorted)
    );
    assert_eq!(
        Genome::decode(&encode([gene(1, 0), gene(1, 1)])),
        Err(GenomeError::DuplicateId(1))
    );
}

#[test]
fn decode_reports_a_bad_gene() {
    let mut bytes = sample().encode();
    bytes[4 + 8] = 200; // kind byte of the first gene
    let err = Genome::decode(&bytes).unwrap_err();
    assert_eq!(err, GenomeError::Gene(GeneError::UnknownKind(200)));
    assert!(Error::source(&err).is_some());
}

#[test]
fn errors_display() {
    assert!(
        GenomeError::DuplicateId(1)
            .to_string()
            .contains("duplicate")
    );
    assert!(GenomeError::Unsorted.to_string().contains("sorted"));
    assert!(GenomeError::Truncated.to_string().contains("truncated"));
    assert!(GenomeError::TrailingBytes.to_string().contains("trailing"));
    assert!(
        GenomeError::Gene(GeneError::UnknownKind(1))
            .to_string()
            .contains("kind")
    );
    assert!(Error::source(&GenomeError::Unsorted).is_none());
}

#[test]
fn equal_genomes_hash_equal_whatever_the_input_order() {
    let genes: Vec<Gene> = (0..12).map(|i| gene(i * 7 + 1, i)).collect();
    let want = Genome::new(genes.clone()).unwrap().hash();
    for seed in 0..50 {
        let mut shuffled = genes.clone();
        let mut draws = Draws::new::<ChaCha8>(&Key::world(seed, 0, 0));
        // Fisher-Yates driven by the kernel's own generator.
        for i in (1..12u32).rev() {
            let j = draws.below(i + 1);
            shuffled.swap(crate::index::idx(i), crate::index::idx(j));
        }
        assert_eq!(Genome::new(shuffled).unwrap().hash(), want);
    }
}

#[test]
fn a_one_bit_change_changes_the_hash() {
    let a = Genome::new(vec![gene(1, 0), gene(2, 0)]).unwrap();
    let b = Genome::new(vec![gene(1, 0), gene(2, 1)]).unwrap();
    assert_ne!(a.hash(), b.hash());
}
