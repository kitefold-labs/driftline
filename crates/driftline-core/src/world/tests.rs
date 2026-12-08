use super::*;
use crate::genotypes::GenotypeId;

const SEED: u64 = 0x5EED;

fn rules(max_per_tile: i64) -> Rules {
    format!(
        "[limits]\nmax_energy = 1024\nmax_store = 512\nmax_organisms_per_tile = {max_per_tile}\n\
         [chemistry]\ndiffusion_rate = 0\ndecomposition_rate = 0\ne_c = 4\n\
         [division]\nmin_energy = 8\nmin_store = 2\n\
         [mutation]\npoint_ppm = 200000\nweight_ppm = 200000\nduplication_ppm = 200000\n\
         deletion_ppm = 200000\nconnection_ppm = 200000\ncondition_ppm = 200000\n\
         max_ppm = 1000000\n"
    )
    .parse()
    .unwrap()
}

fn world() -> World {
    World::new(SEED, &rules(64), 2, 6).unwrap()
}

#[test]
fn a_new_world_is_within_the_rules() {
    let w = world();
    assert_eq!(w.tick, 0);
    assert_eq!(w.next_entity_id, 12);
    let ids: Vec<&[u64]> = w.tiles().iter().map(|t| t.organisms.ids()).collect();
    assert_eq!(ids, [[0, 1, 2, 3, 4, 5], [6, 7, 8, 9, 10, 11]]);
    // Three founder genomes, each carried by a third of the founders.
    assert_eq!(w.genotypes.len(), 3);
    for g in 0..3 {
        assert_eq!(w.genotypes.count(GenotypeId(g)), 4);
    }
    let side = Fx::from_int(128);
    for tile in w.tiles() {
        assert_eq!(tile.organisms.capacity(), 64);
        for i in 0..tile.organisms.len() {
            let o = tile.organisms.get(i);
            assert_eq!(o.genotype, i % 3);
            assert!((Fx::ZERO..side).contains(&o.x) && (Fx::ZERO..side).contains(&o.y));
            assert!((Fx::ZERO..=Fx::from_int(1024)).contains(&o.energy));
            for store in [o.c, o.n, o.p] {
                assert!((Fx::ZERO..=Fx::from_int(512)).contains(&store));
            }
        }
        for element in Element::ALL {
            let cell = tile.patch.get(Pool::Inorganic, element, 127, 127).unwrap();
            assert!((Fx::ZERO..Fx::from_int(4)).contains(&cell));
            assert_eq!(
                tile.patch.pool_total(Pool::Detritus, element),
                Fx::ZERO.widen()
            );
        }
    }
}

#[test]
fn founder_genomes_are_empty_neural_and_neural_with_repair() {
    let w = world();
    let genes = |g: u32| w.genotypes.get(GenotypeId(g)).unwrap().genome.genes();
    let repair = |g: u32| {
        genes(g)
            .iter()
            .filter(|gene| gene.kind == GeneKind::RadiationRepair)
            .count()
    };
    assert_eq!(genes(0), []);
    assert_eq!((genes(1).len(), repair(1)), (24, 0));
    assert_eq!((genes(2).len(), repair(2)), (24, 1));
}

#[test]
fn tiles_of_one_world_differ() {
    let w = world();
    let encode = |tile: &Tile| {
        let mut out = Vec::new();
        tile.encode(&mut out);
        out
    };
    let (a, b) = (&w.tiles()[0], &w.tiles()[1]);
    assert_ne!(a.patch, b.patch);
    assert_ne!(a.organisms.get(0).x, b.organisms.get(0).x);
    assert_ne!(encode(a), encode(b));
}

#[test]
fn step_runs_whole_ticks_and_counts_them() {
    let mut w = world();
    w.step(2);
    w.step(1);
    assert_eq!(w.tick, 3);
    // Founders divided, and their children were born in the ticks that ran.
    let tile = &w.tiles()[0];
    assert!(tile.organisms.len() > 6, "{}", tile.organisms.len());
    let newest = tile.organisms.get(tile.organisms.len() - 1);
    assert!((1..=3).contains(&newest.birth_tick));
    assert!(w.genotypes.len() > 3, "no genome mutated");
}

#[test]
fn too_many_founders_is_an_error() {
    let err = World::new(SEED, &rules(5), 1, 6).unwrap_err();
    assert_eq!(
        err,
        WorldError::TooManyFounders {
            organisms: 6,
            max: 5
        }
    );
    assert_eq!(
        err.to_string(),
        "6 founders per tile do not fit limits.max_organisms_per_tile = 5"
    );
    assert!(World::new(SEED, &rules(6), 1, 6).is_ok());
}

#[test]
fn a_tile_limit_past_the_storage_is_an_error() {
    let err = World::new(SEED, &rules(67_108_864), 1, 6).unwrap_err();
    assert_eq!(
        err,
        WorldError::TileTooLarge {
            max: 67_108_864,
            limit: 67_108_863
        }
    );
    assert_eq!(
        err.to_string(),
        "limits.max_organisms_per_tile = 67108864 is more than a tile can store: \
         at most 67108863"
    );
}

/// The hash covers every part of the state: changing any one of them changes it.
#[test]
fn a_one_field_change_changes_the_hash() {
    type Change = fn(&mut World);
    let base = world().state_hash();
    let changes: [(&str, Change); 8] = [
        ("tick", |w| w.tick += 1),
        ("next entity id", |w| w.next_entity_id += 1),
        ("live count", |w| w.genotypes.retain(GenotypeId(0))),
        ("genotype table", |w| {
            let gene = Gene::node_bias(HomologyId(7), Condition::Always, 30, 1);
            w.genotypes.intern(Genome::new(vec![gene]).unwrap());
        }),
        ("radiation flux", |w| {
            w.tiles[1].radiation_flux = Fx::from_raw(Fx::ONE.to_raw() + 1);
        }),
        ("patch", |w| {
            let patch = &mut w.tiles[1].patch;
            let cell = patch.get(Pool::Detritus, Element::Phosphorus, 127, 127);
            assert_eq!(cell, Some(Fx::ZERO));
            patch
                .set(
                    Pool::Detritus,
                    Element::Phosphorus,
                    127,
                    127,
                    Fx::from_raw(1),
                )
                .unwrap();
        }),
        ("organism store", |w| {
            let organisms = &mut w.tiles[1].organisms;
            let o = organisms.get(5);
            organisms.set_stores(5, o.energy, o.c, o.n, Fx::from_raw(o.p.to_raw() ^ 1));
        }),
        ("organism count", |w| w.tiles[0].organisms.commit(&[5], &[])),
    ];
    for (what, change) in changes {
        let mut w = world();
        change(&mut w);
        assert_ne!(w.state_hash(), base, "{what}");
    }
}

/// The capacity and the per-tick buffers are not state.
#[test]
fn the_hash_ignores_the_capacity() {
    let roomy = World::new(SEED, &rules(4_096), 2, 6).unwrap();
    assert_eq!(roomy.state_hash(), world().state_hash());
}

/// The hash is exactly BLAKE3 of the documented bytes.
#[test]
fn the_hash_is_blake3_of_the_documented_layout() {
    let mut w = world();
    w.step(2);
    let mut bytes = w.tick.to_le_bytes().to_vec();
    bytes.extend_from_slice(&2_u32.to_le_bytes());
    for tile in w.tiles() {
        tile.encode(&mut bytes);
    }
    bytes.extend_from_slice(&w.genotypes.len().to_le_bytes());
    for (_, genotype) in w.genotypes.iter() {
        bytes.extend_from_slice(&genotype.hash);
        bytes.extend_from_slice(&genotype.live_count.to_le_bytes());
    }
    bytes.extend_from_slice(&w.next_entity_id.to_le_bytes());
    assert_eq!(w.state_hash(), *blake3::hash(&bytes).as_bytes());
}
