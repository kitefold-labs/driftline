use super::*;
use crate::gene::{Gene, GeneKind, HomologyId};
use crate::organisms::Organism;

/// 1.0 as a gene's raw Q8.8 weight or bias.
const ONE: i16 = 256;

fn genome(genes: Vec<Gene>) -> Genome {
    Genome::new(genes).unwrap()
}

fn connection(id: u64, source: u8, target: u8, weight: i16) -> Gene {
    Gene::connection(HomologyId(id), Condition::Always, source, target, weight)
}

fn bias(id: u64, node: u8, value: i16) -> Gene {
    Gene::node_bias(HomologyId(id), Condition::Always, node, value)
}

fn at(nodes: &[Fx], node: u8) -> i32 {
    nodes[idx(u32::from(node))].to_raw()
}

#[test]
fn node_layout_is_pinned() {
    // Frozen like the gene encoding: these ids are what stored genomes refer to.
    let ids = [
        node::GRADIENT_C_X,
        node::GRADIENT_C_Y,
        node::GRADIENT_N_X,
        node::GRADIENT_N_Y,
        node::GRADIENT_P_X,
        node::GRADIENT_P_Y,
        node::ENERGY,
        node::STORE_C,
        node::STORE_N,
        node::STORE_P,
        node::CONTACT,
        node::NEIGHBOUR_X,
        node::NEIGHBOUR_Y,
        node::NEIGHBOUR_DISTANCE,
        node::LIGHT,
        node::TEMPERATURE,
        node::NEIGHBOUR_SIMILARITY,
        node::SIGNAL_IN,
        node::BOND_COUNT,
        node::THRUST,
        node::TURN,
        node::INGEST,
        node::DIVIDE,
        node::BOND,
        node::RELEASE_BOND,
        node::PROPAGULE,
        node::SIGNAL_OUT,
        node::MATE,
        node::FIRST_HIDDEN,
    ];
    let expected: Vec<u8> = (0..=28).collect();
    assert_eq!(ids[..], expected[..]);
    assert_eq!((INPUTS, MAX_NODES), (19, 64));
}

#[test]
fn weights_and_biases_are_q8_8() {
    // Raw 256 is 1.0, which is raw 65536 in Fx.
    assert_eq!(q8_8(ONE), Fx::ONE);
    assert_eq!(q8_8(-128), Fx::from_raw(-32_768));
    assert_eq!(q8_8(i16::MAX).to_raw(), 32_767 * 256);
    assert_eq!(q8_8(i16::MIN), Fx::from_int(-128));
}

#[test]
fn a_genome_with_no_neural_genes_ingests_and_divides() {
    let structural = Gene::new(HomologyId(1), GeneKind::Uptake, Condition::Always, 7).unwrap();
    for genes in [vec![], vec![structural]] {
        let controller = Controller::compile(&genome(genes));
        assert_eq!(controller, Controller::compile(&genome(vec![])));
        let mut nodes = [Fx::ZERO; 64];
        controller.step(&mut nodes);
        assert_eq!(at(&nodes, node::INGEST), 65_536);
        assert_eq!(at(&nodes, node::DIVIDE), 65_536);
        assert_eq!(at(&nodes, node::THRUST), 0);
        assert_eq!(at(&nodes, node::TURN), 0);
    }
}

#[test]
fn a_bias_gene_can_switch_a_default_action_off() {
    let controller = Controller::compile(&genome(vec![bias(1, node::DIVIDE, -2 * ONE)]));
    let mut nodes = [Fx::ZERO; 64];
    controller.step(&mut nodes);
    assert_eq!(at(&nodes, node::DIVIDE), -65_536);
    assert_eq!(at(&nodes, node::INGEST), 65_536);
}

#[test]
fn two_node_recurrent_graph_over_three_ticks() {
    // a = 28, b = 29. a has bias 0.25 and reads -1 * b; b reads 2 * a.
    let (a, b) = (node::FIRST_HIDDEN, node::FIRST_HIDDEN + 1);
    let controller = Controller::compile(&genome(vec![
        bias(1, a, 64),
        connection(2, a, b, 2 * ONE),
        connection(3, b, a, -ONE),
    ]));
    let mut nodes = [Fx::ZERO; 64];
    // Each node is computed from the values of the tick before, worked out by hand:
    // tick 1: a = 0.25 - 0 = 0.25,     b = 2 * 0 = 0
    // tick 2: a = 0.25 - 0 = 0.25,     b = 2 * 0.25 = 0.5
    // tick 3: a = 0.25 - 0.5 = -0.25,  b = 2 * 0.25 = 0.5
    for (expect_a, expect_b) in [(16_384, 0), (16_384, 32_768), (-16_384, 32_768)] {
        controller.step(&mut nodes);
        assert_eq!((at(&nodes, a), at(&nodes, b)), (expect_a, expect_b));
    }
}

#[test]
fn inputs_are_clamped_and_reach_outputs_in_the_same_step() {
    let controller = Controller::compile(&genome(vec![
        connection(1, node::ENERGY, node::THRUST, ONE / 2),
        connection(2, node::STORE_C, node::TURN, -ONE),
    ]));
    let mut nodes = [Fx::ZERO; 64];
    nodes[idx(u32::from(node::ENERGY))] = Fx::from_int(5);
    nodes[idx(u32::from(node::STORE_C))] = Fx::from_raw(100);
    controller.step(&mut nodes);
    assert_eq!(at(&nodes, node::ENERGY), 65_536, "clamped to 1");
    assert_eq!(at(&nodes, node::THRUST), 32_768);
    assert_eq!(at(&nodes, node::TURN), -100);
}

#[test]
fn every_node_is_clamped_on_entry() {
    // A caller may hand `step` any values; a hidden node far outside -1..=1 is read as 1,
    // so even the largest weight cannot overflow.
    let (a, b) = (node::FIRST_HIDDEN, node::FIRST_HIDDEN + 1);
    let controller = Controller::compile(&genome(vec![
        connection(1, a, b, i16::MAX),
        connection(2, a, node::THRUST, -ONE),
    ]));
    let mut nodes = [Fx::ZERO; 64];
    nodes[idx(u32::from(a))] = Fx::from_int(30_000);
    controller.step(&mut nodes);
    assert_eq!(at(&nodes, b), 65_536);
    assert_eq!(at(&nodes, node::THRUST), -65_536);
    assert_eq!(at(&nodes, a), 0, "a has no inputs, so it is replaced by 0");
}

#[test]
fn invalid_and_unexpressed_genes_are_dropped() {
    let hidden = node::FIRST_HIDDEN;
    let unexpressed = [Condition::Bonded, Condition::Surface, Condition::Interior];
    let mut genes = vec![
        // Source or target at or past 64.
        connection(1, 64, node::THRUST, ONE),
        connection(2, hidden, 64, ONE),
        connection(3, 255, 255, ONE),
        // Targets an input, which is overwritten every tick.
        connection(4, hidden, node::NEIGHBOUR_DISTANCE, ONE),
        bias(5, 64, ONE),
        bias(6, node::ENERGY, ONE),
    ];
    for (id, condition) in (7..).zip(unexpressed) {
        genes.push(Gene::connection(
            HomologyId(id),
            condition,
            hidden,
            node::THRUST,
            ONE,
        ));
        genes.push(Gene::node_bias(
            HomologyId(id + 10),
            condition,
            node::THRUST,
            ONE,
        ));
    }
    assert_eq!(
        Controller::compile(&genome(genes)),
        Controller::compile(&genome(vec![]))
    );
}

#[test]
fn the_last_node_and_an_input_source_are_kept() {
    let controller = Controller::compile(&genome(vec![
        connection(1, 63, node::THRUST, ONE),
        connection(2, 0, 63, ONE),
        bias(3, 63, ONE),
    ]));
    let mut nodes = [Fx::ZERO; 64];
    controller.step(&mut nodes);
    assert_eq!(at(&nodes, 63), 65_536);
    controller.step(&mut nodes);
    assert_eq!(at(&nodes, node::THRUST), 65_536);
}

#[test]
fn any_number_of_genes_on_one_node_cannot_overflow() {
    // 600 parallel connections and 600 biases at the largest weight: each sum is about
    // 76,800, past what Fx holds. The step must clamp, not panic.
    for weight in [i16::MAX, i16::MIN] {
        let mut genes = vec![bias(0, node::FIRST_HIDDEN, ONE)];
        for id in 1..=600 {
            genes.push(connection(id, node::FIRST_HIDDEN, node::THRUST, weight));
            genes.push(bias(id + 1_000, node::TURN, weight));
        }
        let controller = Controller::compile(&genome(genes));
        let mut nodes = [Fx::ZERO; 64];
        controller.step(&mut nodes);
        controller.step(&mut nodes);
        let limit = if weight > 0 { 65_536 } else { -65_536 };
        assert_eq!(at(&nodes, node::THRUST), limit);
        assert_eq!(at(&nodes, node::TURN), limit);
    }
}

fn organisms(capacity: u32) -> Organisms {
    Organisms::with_capacity(capacity)
}

fn born(ids: &[u64]) -> Vec<Organism> {
    ids.iter()
        .map(|id| Organism {
            id: *id,
            ..Organism::default()
        })
        .collect()
}

/// The species threshold; no test here depends on it.
const TAU: Fx = Fx::from_raw(1 << 14);

/// A hidden node that counts up by 1/64 per tick, so a row's value shows how many ticks
/// its organism has lived.
fn counting_table() -> GenotypeTable {
    let mut table = GenotypeTable::new();
    let counter = node::FIRST_HIDDEN;
    table.intern(
        genome(vec![
            bias(1, counter, 4),
            connection(2, counter, counter, ONE),
        ]),
        TAU,
    );
    table
}

fn tick(state: &mut ControllerState, o: &Organisms, table: &GenotypeTable) -> Vec<i32> {
    state.sync(o, table);
    (0..o.len())
        .map(|i| at(state.step(i, GenotypeId(0)), node::FIRST_HIDDEN) / 1_024)
        .collect()
}

#[test]
fn rows_follow_their_organism_through_commits() {
    let table = counting_table();
    let mut o = organisms(8);
    let mut state = ControllerState::with_capacity(8);

    o.commit(&[], &born(&[10, 20, 30, 40]));
    assert_eq!(tick(&mut state, &o, &table), [1, 1, 1, 1]);
    assert_eq!(tick(&mut state, &o, &table), [2, 2, 2, 2]);

    // 10 and 30 die; 5, 25 and 50 arrive before, between and after the survivors.
    o.commit(&[0, 2], &born(&[5, 25, 50]));
    assert_eq!(o.ids(), [5, 20, 25, 40, 50]);
    assert_eq!(tick(&mut state, &o, &table), [1, 3, 1, 3, 1]);

    // Everyone but 25 dies, and it moves to the front.
    o.commit(&[0, 1, 3, 4], &[]);
    assert_eq!(tick(&mut state, &o, &table), [2]);

    // A full replacement: no survivor, so every row starts again from zero.
    o.commit(&[0], &born(&[1, 2, 3]));
    assert_eq!(tick(&mut state, &o, &table), [1, 1, 1]);
    assert_eq!(state.nodes(2).len(), 64);
}

#[test]
fn new_genotypes_are_compiled_on_sync() {
    let mut table = counting_table();
    let mut o = organisms(2);
    o.commit(&[], &born(&[1]));
    let mut state = ControllerState::with_capacity(2);
    state.sync(&o, &table);
    let second = table.intern(genome(vec![bias(1, node::THRUST, ONE)]), TAU);
    state.sync(&o, &table);
    assert_eq!(at(state.step(0, second), node::THRUST), 65_536);
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "genotype table it was not built from")]
fn syncing_with_another_table_panics_in_debug() {
    let table = counting_table();
    let mut other = GenotypeTable::new();
    other.intern(genome(vec![bias(1, node::THRUST, ONE)]), TAU);
    let o = organisms(1);
    let mut state = ControllerState::with_capacity(1);
    state.sync(&o, &table);
    state.sync(&o, &other);
}

#[test]
fn syncing_with_the_same_table_after_it_grew_is_fine() {
    let mut table = counting_table();
    let o = organisms(1);
    let mut state = ControllerState::with_capacity(1);
    state.sync(&o, &GenotypeTable::new());
    state.sync(&o, &table);
    table.intern(genome(vec![bias(1, node::THRUST, ONE)]), TAU);
    state.sync(&o, &table);
    state.sync(&o, &table);
}

#[test]
#[should_panic(expected = "unknown genotype id")]
fn stepping_an_unknown_genotype_panics() {
    let mut state = ControllerState::with_capacity(1);
    let _ = state.step(0, GenotypeId(0));
}

#[test]
#[should_panic(expected = "controller state capacity exceeded")]
fn more_organisms_than_capacity_panics() {
    let mut o = organisms(2);
    o.commit(&[], &born(&[1, 2]));
    ControllerState::with_capacity(1).sync(&o, &GenotypeTable::new());
}

#[test]
#[should_panic(expected = "controller state capacity overflow")]
fn a_capacity_too_large_to_index_panics() {
    let _ = ControllerState::with_capacity(1 << 26);
}
