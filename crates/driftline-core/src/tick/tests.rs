use super::*;
use crate::genome::Genome;
use crate::genotypes::GenotypeId;
use crate::micro::{Element, Pool};
use crate::organisms::Organism;

const SEED: u64 = 0x71C4;

fn rules(max_per_tile: u32, ppm: u32) -> Rules {
    format!(
        "[limits]\nmax_energy = 1024\nmax_store = 512\nmax_organisms_per_tile = {max_per_tile}\n\
         [chemistry]\ndiffusion_rate = 0\ndecomposition_rate = 0\ne_c = 4\n\
         [division]\nmin_energy = 8\nmin_store = 2\n\
         [mutation]\npoint_ppm = {ppm}\nweight_ppm = {ppm}\nduplication_ppm = {ppm}\n\
         deletion_ppm = {ppm}\nconnection_ppm = {ppm}\ncondition_ppm = {ppm}\nmax_ppm = 1000000\n"
    )
    .parse()
    .unwrap()
}

struct World {
    tiles: Vec<Tile>,
    genotypes: GenotypeTable,
    rules: Rules,
    next_entity_id: u64,
}

impl World {
    /// `tiles` tiles of `capacity`, each seeded with `founders` organisms that have no
    /// genes, so they ask to divide every tick, and a nutrient gradient to sense.
    fn new(tiles: u32, capacity: u32, founders: u32, rules: Rules) -> Self {
        let mut genotypes = GenotypeTable::new();
        let mut next_entity_id = 0;
        let tiles = (0..tiles)
            .map(|t| {
                let mut tile = Tile::with_capacity(capacity);
                for x in 0..16 {
                    let amount = Fx::from_int(i32::try_from(x + t).unwrap());
                    tile.patch
                        .set(Pool::Inorganic, Element::Carbon, x, 5, amount)
                        .unwrap();
                }
                let rows: Vec<Organism> = (0..founders)
                    .map(|i| {
                        let id = next_entity_id;
                        next_entity_id += 1;
                        Organism {
                            id,
                            genotype: genotypes.intern(Genome::new(vec![]).unwrap()).0,
                            x: Fx::from_int(i32::try_from(2 * i + t).unwrap()),
                            y: Fx::from_int(5),
                            energy: Fx::from_int(1_000),
                            c: Fx::from_int(300),
                            n: Fx::from_int(200),
                            p: Fx::from_int(100),
                            ..Organism::default()
                        }
                    })
                    .collect();
                tile.organisms.commit(&[], &rows);
                tile
            })
            .collect();
        Self {
            tiles,
            genotypes,
            rules,
            next_entity_id,
        }
    }

    /// One whole tick: every tile, then the serial commit.
    fn step(&mut self, tick_number: u64) {
        let ctx = TickContext {
            genotypes: &self.genotypes,
            rules: &self.rules,
            world_seed: SEED,
            tick: tick_number,
        };
        for tile in &mut self.tiles {
            tick(tile, &ctx);
        }
        serial_commit(
            &mut self.tiles,
            &mut self.genotypes,
            &mut self.next_entity_id,
        );
    }

    /// Everything that makes up the world's state.
    fn state(&self) -> impl PartialEq + std::fmt::Debug + use<> {
        let rows: Vec<_> = self.tiles.iter().map(|t| rows(&t.organisms)).collect();
        let patches: Vec<_> = self.tiles.iter().map(|t| bytes(&t.patch)).collect();
        let genotypes: Vec<_> = self
            .genotypes
            .iter()
            .map(|(_, g)| (g.hash, g.live_count))
            .collect();
        (rows, patches, genotypes, self.next_entity_id)
    }
}

fn rows(organisms: &Organisms) -> Vec<Organism> {
    (0..organisms.len()).map(|i| organisms.get(i)).collect()
}

fn bytes(patch: &MicroPatch) -> Vec<u8> {
    let mut out = Vec::new();
    patch.encode(&mut out);
    out
}

#[test]
fn a_multi_tick_run_grows_the_population() {
    let mut w = World::new(1, 256, 3, rules(256, 0));
    let mut sizes = vec![w.tiles[0].organisms.len()];
    for t in 1..=4 {
        w.step(t);
        sizes.push(w.tiles[0].organisms.len());
    }
    // Everybody is rich enough to divide in each of these ticks.
    assert_eq!(sizes, [3, 6, 12, 24, 48]);
    assert_eq!(w.next_entity_id, 48);
    assert_eq!(w.genotypes.count(GenotypeId(0)), 48);
    // Division moves stores between organisms; it creates and destroys none.
    let total: i64 = rows(&w.tiles[0].organisms)
        .iter()
        .map(|o| i64::from(o.c.to_raw()))
        .sum();
    assert_eq!(total, 3 * i64::from(Fx::from_int(300).to_raw()));
}

#[test]
fn division_stops_once_the_stores_run_out() {
    // Phosphorus starts at 100 and halves at each division: 100, 50, ..., 3.125, 1.5625.
    // The threshold is 2, so a line divides six times and no more.
    let mut w = World::new(1, 256, 1, rules(256, 0));
    for t in 1..=10 {
        w.step(t);
    }
    assert_eq!(w.tiles[0].organisms.len(), 64);
}

#[test]
fn rerunning_from_the_same_state_gives_the_same_state() {
    let run = || {
        let mut w = World::new(3, 128, 4, rules(100, 300_000));
        for t in 1..=8 {
            w.step(t);
        }
        w
    };
    let (a, b) = (run(), run());
    assert_eq!(a.state(), b.state());
    // The run did real work: tiles filled up and genomes changed.
    assert!(a.tiles.iter().all(|t| t.organisms.len() > 50));
    assert!(a.genotypes.len() > 10, "{} genotypes", a.genotypes.len());
}

#[test]
fn a_tick_leaves_the_organisms_and_the_patch_as_they_were() {
    let mut w = World::new(1, 64, 5, rules(64, 300_000));
    w.step(1);
    let tile = &w.tiles[0];
    let before = (rows(&tile.organisms), bytes(&tile.patch));
    let generation = tile.organisms.generation();

    let ctx = TickContext {
        genotypes: &w.genotypes,
        rules: &w.rules,
        world_seed: SEED,
        tick: 2,
    };
    let births = tick(&mut w.tiles[0], &ctx).len();
    let tile = &w.tiles[0];
    assert_eq!((rows(&tile.organisms), bytes(&tile.patch)), before);
    assert_eq!(tile.organisms.generation(), generation);
    // The phases ran: they wrote the action buffer and the birth buffer, and only those.
    assert_eq!(tile.actions.divide().len(), 10);
    assert_eq!(births, 10);
    assert_eq!(tile.births.len(), 10);
}

#[test]
fn serial_commit_numbers_tiles_in_slice_order() {
    let mut w = World::new(3, 64, 2, rules(64, 0));
    w.step(1);
    // Founders are 0..6; children are numbered tile by tile, parent by parent.
    let ids: Vec<&[u64]> = w.tiles.iter().map(|t| t.organisms.ids()).collect();
    assert_eq!(ids, [[0, 1, 6, 7], [2, 3, 8, 9], [4, 5, 10, 11]]);
}

#[test]
fn a_tile_at_its_maximum_keeps_ticking() {
    let mut w = World::new(1, 16, 3, rules(10, 0));
    for t in 1..=5 {
        w.step(t);
    }
    assert_eq!(w.tiles[0].organisms.len(), 10);
}

/// A tile encodes as its patch, then its organisms, then the radiation flux, and nothing
/// else: the buffers a tick reuses are not state.
#[test]
fn tile_encoding_is_patch_then_organisms_then_flux() {
    let mut world = World::new(1, 8, 3, rules(8, 0));
    world.tiles[0].radiation_flux = Fx::from_raw(0x0102_0304);
    let tile = &world.tiles[0];
    let mut expected = Vec::new();
    tile.patch.encode(&mut expected);
    tile.organisms.encode(&mut expected);
    expected.extend_from_slice(&[0x04, 0x03, 0x02, 0x01]);
    let mut bytes = Vec::new();
    tile.encode(&mut bytes);
    assert_eq!(bytes, expected);

    // A tick with no room to divide fills the grid, the controller state and the actions,
    // and leaves the encoding alone.
    let mut full = World::new(1, 3, 3, rules(3, 0));
    let mut before = Vec::new();
    full.tiles[0].encode(&mut before);
    full.step(1);
    let mut after = Vec::new();
    full.tiles[0].encode(&mut after);
    assert_eq!(after, before);
}
