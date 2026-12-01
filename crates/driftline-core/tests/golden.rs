//! Golden values for the activation clamp and table lookup. Every expected
//! number is worked out by hand; none is produced by the code under test.

use driftline_core::{Fx, Table, activation};

fn fx(raw: i32) -> Fx {
    Fx::from_raw(raw)
}

#[test]
fn activation_golden_values() {
    // (input raw, output raw): breakpoints at +-65536, one unit either side, extremes.
    let cases = [
        (0, 0),
        (1, 1),
        (-1, -1),
        (32_768, 32_768),
        (65_535, 65_535),
        (65_536, 65_536),
        (65_537, 65_536),
        (-65_535, -65_535),
        (-65_536, -65_536),
        (-65_537, -65_536),
        (i32::MAX, 65_536),
        (i32::MIN, -65_536),
    ];
    for (input, expected) in cases {
        assert_eq!(activation(fx(input)), fx(expected), "input raw {input}");
    }
}

// Inputs 0, 16384, 32768, 49152, 65536 raw (step 2^14).
const SAMPLES: [Fx; 5] = [
    Fx::from_raw(0),
    Fx::from_raw(10_000),
    Fx::from_raw(30_001),
    Fx::from_raw(20_000),
    Fx::from_raw(65_536),
];

#[test]
fn table_golden_values() {
    let table = Table::new(fx(0), 14, &SAMPLES);
    // (input raw, output raw)
    let cases = [
        // Exact sample inputs.
        (0, 0),
        (16_384, 10_000),
        (32_768, 30_001),
        (49_152, 20_000),
        (65_536, 65_536),
        // Midpoints: 0+10000/2, 10000+20001/2 (20000.5 -> 20000), 30001-10001/2
        // (25000.5 -> 25000), 20000+45536/2. The value rounds toward zero, falling or rising.
        (8_192, 5_000),
        (24_576, 20_000),
        (40_960, 25_000),
        (57_344, 42_768),
        // One raw unit past a sample, rounded toward zero on rising and falling segments.
        // 32769: 30001 - 10001/16384 = 30000.39 -> 30000.
        (1, 0),
        (16_385, 10_001),
        (32_769, 30_000),
        (32_767, 29_999),
        // Outside the table: the nearest end sample.
        (-1, 0),
        (i32::MIN, 0),
        (65_537, 65_536),
        (i32::MAX, 65_536),
    ];
    for (input, expected) in cases {
        assert_eq!(table.lookup(fx(input)), fx(expected), "input raw {input}");
    }
}

#[test]
fn table_with_negative_start() {
    // Inputs -1.0, 0.0, 1.0 (step 2^16); samples -2.0, 0.0, 4.0.
    let samples = [fx(-131_072), fx(0), fx(262_144)];
    let table = Table::new(fx(-65_536), 16, &samples);
    assert_eq!(table.lookup(fx(-65_536)), fx(-131_072));
    assert_eq!(table.lookup(fx(-32_768)), fx(-65_536)); // midpoint, -1.0
    assert_eq!(table.lookup(fx(32_768)), fx(131_072)); // midpoint, 2.0
    assert_eq!(table.lookup(fx(65_536)), fx(262_144));
}

#[test]
fn table_with_widest_step_does_not_overflow() {
    // Step 2^30 with samples spanning the whole Fx range: the largest product the lookup forms.
    let samples = [Fx::MIN, Fx::MAX];
    let table = Table::new(fx(-(1 << 30)), 30, &samples);
    assert_eq!(table.lookup(fx(-(1 << 30))), Fx::MIN);
    // Midpoint: (-2^31 * 2^30 + (2^32 - 1) * 2^29) / 2^30 = -0.5 -> 0.
    assert_eq!(table.lookup(fx(-(1 << 29))), fx(0));
}

#[test]
fn table_rounds_value_toward_zero_whatever_the_slope_or_sign() {
    // Two-sample tables with step 2 raw, queried at the midpoint (true value x.5).
    for (low, high, expected) in [
        (0, 1, 0),
        (1, 0, 0),
        (-1, 0, 0),
        (0, -1, 0),
        (3, 6, 4),
        (6, 3, 4),
        (-3, -6, -4),
        (-6, -3, -4),
    ] {
        let samples = [fx(low), fx(high)];
        let table = Table::new(fx(0), 1, &samples);
        assert_eq!(table.lookup(fx(1)), fx(expected), "samples [{low}, {high}]");
    }
}

#[test]
fn mirrored_table_gives_mirrored_values() {
    let rising = [fx(0), fx(3)];
    let falling = [fx(3), fx(0)];
    let (forward, mirrored) = (
        Table::new(fx(0), 2, &rising),
        Table::new(fx(-4), 2, &falling),
    );
    for x in 0..=4 {
        assert_eq!(forward.lookup(fx(x)), mirrored.lookup(fx(-x)), "x = {x}");
    }
}

#[test]
#[should_panic(expected = "at least two samples")]
fn table_needs_two_samples() {
    let _ = Table::new(fx(0), 0, &[Fx::ONE]);
}

#[test]
#[should_panic(expected = "step_shift is at most 30")]
fn table_rejects_wide_step() {
    let _ = Table::new(fx(0), 31, &SAMPLES[..2]);
}

#[test]
#[should_panic(expected = "table extends past Fx::MAX")]
fn table_rejects_range_past_fx_max() {
    let _ = Table::new(fx(0), 30, &SAMPLES);
}
