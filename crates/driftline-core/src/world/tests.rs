use super::*;
use crate::genotypes::GenotypeId;
use crate::micro::CELLS;

const SEED: u64 = 0x0D21_F71E_5EED_0007;

/// Rules with room for `max_per_tile` organisms and mutation rates high enough that a few
/// ticks of division add genotypes.
fn rules(max_per_tile: i64) -> Rules {
    format!(
        "[limits]\nmax_energy = 1024\nmax_store = 512\nmax_organisms_per_tile = {max_per_tile}\n\
         [chemistry]\ndiffusion_rate = 8192\ndecomposition_rate = 3277\ne_c = 4\n\
         [division]\nmin_energy = 8\nmin_store = 2\n\
         [mutation]\npoint_ppm = 150000\nweight_ppm = 200000\nduplication_ppm = 100000\n\
         deletion_ppm = 50000\nconnection_ppm = 150000\ncondition_ppm = 50000\nmax_ppm = 600000\n"
    )
    .parse()
    .unwrap()
}

fn hex(hash: [u8; 32]) -> String {
    blake3::Hash::from(hash).to_hex().to_string()
}

/// Pins the hash format, the seeded setup and the tick together. Update these only for an
/// intended change to one of them: every stored hash changes with it.
#[test]
fn hashes_match_committed_values() {
    let mut world = World::new(SEED, &rules(200), 2, 50).unwrap();
    assert_eq!(
        hex(world.hash()),
        "29565a8d4006778b85d6ec2e3685e76bc14ffe18efd4506eb4c01136e6dd0da3"
    );
    world.step(3);
    assert_eq!(
        hex(world.hash()),
        "8e0dda820950857d28e6ea2a7be9a3615872e0e72890d42a234d9f6b254f5dee"
    );
}

/// The hash is BLAKE3 over exactly the bytes the module docs list, in that order.
#[test]
fn hash_covers_the_documented_bytes() {
    let mut world = World::new(SEED, &rules(200), 2, 50).unwrap();
    world.step(2);
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&SEED.to_le_bytes());
    bytes.extend_from_slice(&2_u64.to_le_bytes());
    bytes.extend_from_slice(&2_u32.to_le_bytes());
    for tile in &world.tiles {
        tile.encode(&mut bytes);
    }
    bytes.extend_from_slice(&world.genotypes.len().to_le_bytes());
    for (_, genotype) in world.genotypes.iter() {
        bytes.extend_from_slice(&genotype.hash);
        bytes.extend_from_slice(&genotype.live_count.to_le_bytes());
    }
    bytes.extend_from_slice(&world.next_entity_id.to_le_bytes());
    assert_eq!(world.hash(), *blake3::hash(&bytes).as_bytes());
}

/// Changing any one piece of state by the smallest step changes the hash.
#[test]
fn a_one_field_change_changes_the_hash() {
    type Change = fn(&mut World);
    let changes: [(&str, Change); 9] = [
        ("seed", |w| w.seed += 1),
        ("tick", |w| w.tick += 1),
        ("next entity id", |w| w.next_entity_id += 1),
        ("live count", |w| w.genotypes.retain(GenotypeId(0))),
        ("radiation flux", |w| {
            w.tiles[1].radiation_flux += Fx::from_raw(1);
        }),
        ("patch cell", |w| {
            let patch = &mut w.tiles[1].patch;
            let old = patch.get(Pool::Detritus, Element::Phosphorus, 127, 127);
            let new = old.unwrap() + Fx::from_raw(1);
            patch
                .set(Pool::Detritus, Element::Phosphorus, 127, 127, new)
                .unwrap();
        }),
        ("organism store", |w| {
            let organisms = &mut w.tiles[0].organisms;
            let o = organisms.get(49);
            organisms.set_stores(49, o.energy, o.c, o.n, o.p + Fx::from_raw(1));
        }),
        ("organism removed", |w| {
            w.tiles[1].organisms.commit(&[0], &[]);
        }),
        ("tile removed", |w| {
            w.tiles.pop();
        }),
    ];
    let base = World::new(SEED, &rules(200), 2, 50).unwrap().hash();
    for (what, change) in changes {
        let mut world = World::new(SEED, &rules(200), 2, 50).unwrap();
        change(&mut world);
        assert_ne!(world.hash(), base, "{what}");
    }
}

/// Founders are on the patch, within the rules' limits, and numbered through the tiles;
/// each tile's patch and founders are its own.
#[test]
fn new_world_is_seeded_within_the_rules() {
    let rules = rules(200);
    let world = World::new(SEED, &rules, 3, 50).unwrap();
    assert_eq!(world.tick, 0);
    assert_eq!(world.next_entity_id, 150);
    assert_eq!(world.genotypes.len(), FOUNDER_GENOTYPES);
    // Each tile deals its 50 founders over the four genotypes in turn: 13, 13, 12, 12.
    let counts: Vec<u32> = world.genotypes.iter().map(|(_, g)| g.live_count).collect();
    assert_eq!(counts, [39, 39, 36, 36]);

    let side = Fx::from_int(i32::try_from(SIDE).unwrap());
    let (max_energy, max_store) = (Fx::from_int(1024), Fx::from_int(512));
    let mut next_id = 0;
    for tile in &world.tiles {
        assert_eq!(tile.organisms.len(), 50);
        assert_eq!(tile.organisms.capacity(), 200);
        for index in 0..50 {
            let o = tile.organisms.get(index);
            assert_eq!(o.id, next_id);
            next_id += 1;
            assert_eq!(o.genotype, index % FOUNDER_GENOTYPES);
            assert!((Fx::ZERO..side).contains(&o.x) && (Fx::ZERO..side).contains(&o.y));
            assert!((Fx::ZERO..=max_energy).contains(&o.energy));
            for store in [o.c, o.n, o.p] {
                assert!((Fx::ZERO..=max_store).contains(&store));
            }
        }
        for element in Element::ALL {
            // 16384 cells, each below 4 units and not all empty.
            let total = tile.patch.pool_total(Pool::Inorganic, element);
            assert!(total > crate::Wide::ZERO);
            assert!(total < crate::Wide::from_int(4 * i64::from(CELLS)));
            assert_eq!(
                tile.patch.pool_total(Pool::Detritus, element),
                crate::Wide::ZERO
            );
        }
    }
    let encoded = |tile: &Tile| {
        let mut bytes = Vec::new();
        tile.encode(&mut bytes);
        bytes
    };
    assert_ne!(encoded(&world.tiles[0]), encoded(&world.tiles[1]));
}

/// `step` runs whole ticks: founders divide until the tile is full, children get new ids
/// and mutated genomes get new genotypes.
#[test]
fn step_divides_until_the_tile_is_full() {
    let mut world = World::new(SEED, &rules(200), 2, 50).unwrap();
    world.step(1);
    assert_eq!(world.tick, 1);
    let after_one = world.tiles[0].organisms.len();
    assert!(after_one > 50, "{after_one}");
    world.step(7);
    assert_eq!(world.tick, 8);
    for tile in &world.tiles {
        assert_eq!(tile.organisms.len(), 200);
    }
    assert_eq!(world.next_entity_id, 400);
    assert!(world.genotypes.len() > FOUNDER_GENOTYPES);
}

#[test]
fn more_founders_than_the_rules_allow_is_an_error() {
    let err = World::new(SEED, &rules(49), 1, 50).unwrap_err();
    assert_eq!(
        err,
        WorldError::TooManyOrganisms {
            organisms: 50,
            max: 49
        }
    );
    assert_eq!(
        err.to_string(),
        "50 organisms per tile is above limits.max_organisms_per_tile = 49"
    );
    assert!(World::new(SEED, &rules(50), 1, 50).is_ok());
}

#[test]
fn a_rules_maximum_past_tile_storage_is_an_error() {
    let err = World::new(SEED, &rules(67_108_864), 1, 50).unwrap_err();
    assert_eq!(
        err,
        WorldError::TileTooLarge {
            max_organisms_per_tile: 67_108_864,
            max: 67_108_863
        }
    );
    assert_eq!(
        err.to_string(),
        "limits.max_organisms_per_tile = 67108864 is more than a tile can store: at most \
         67108863"
    );
}

#[test]
fn a_world_with_no_tiles_or_no_founders_still_steps_and_hashes() {
    let mut empty = World::new(SEED, &rules(200), 0, 50).unwrap();
    let mut sterile = World::new(SEED, &rules(200), 1, 0).unwrap();
    empty.step(2);
    sterile.step(2);
    assert_eq!(empty.next_entity_id, 0);
    assert!(sterile.tiles[0].organisms.is_empty());
    assert_ne!(empty.hash(), sterile.hash());
}
