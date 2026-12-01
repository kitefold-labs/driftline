//! Integer lookup tables with linear interpolation, for curves such as insolation.

use crate::fx::Fx;

/// Largest `step_shift`: keeps `delta * remainder` inside i64.
const MAX_STEP_SHIFT: u32 = 30;

/// Samples of a curve at evenly spaced inputs `start + i * 2^step_shift` (raw units).
/// Inputs outside the table return the nearest end sample.
#[derive(Debug, Clone, Copy)]
pub struct Table<'a> {
    start: i64,
    step_shift: u32,
    samples: &'a [Fx],
}

impl<'a> Table<'a> {
    /// # Panics
    /// If there are fewer than two samples, `step_shift` is above 30, or the last
    /// input is above `Fx::MAX`.
    #[must_use]
    pub fn new(start: Fx, step_shift: u32, samples: &'a [Fx]) -> Self {
        assert!(samples.len() >= 2, "a table needs at least two samples");
        assert!(step_shift <= MAX_STEP_SHIFT, "step_shift is at most 30");
        let table = Self {
            start: i64::from(start.to_raw()),
            step_shift,
            samples,
        };
        assert!(
            table.end() <= i64::from(i32::MAX),
            "table extends past Fx::MAX"
        );
        table
    }

    /// Raw input of the last sample. The constructor bounds it, so it cannot overflow.
    fn end(&self) -> i64 {
        let intervals = i64::try_from(self.samples.len() - 1).expect("slice length fits in i64");
        self.start + (intervals << self.step_shift)
    }

    /// Value at `x`: exact at sample inputs, linear between them, rounded toward zero.
    #[allow(
        clippy::missing_panics_doc,
        reason = "cannot panic: the bounds checked in `new` keep every step in range"
    )]
    #[must_use]
    pub fn lookup(&self, x: Fx) -> Fx {
        let x = i64::from(x.to_raw());
        let step = 1_i64 << self.step_shift;
        if x <= self.start {
            return self.samples[0];
        }
        if x >= self.end() {
            return self.samples[self.samples.len() - 1];
        }
        let offset = x - self.start;
        let i = crate::index::idx(u32::try_from(offset >> self.step_shift).expect("below u32"));
        let low = i64::from(self.samples[i].to_raw());
        let high = i64::from(self.samples[i + 1].to_raw());
        // |high - low| < 2^32 and remainder < 2^30, so the product fits in i64. Wrapping avoids
        // the overflow-checked i64 multiply, which wasm32 compiles to a 128-bit call.
        let delta = (high - low).wrapping_mul(offset % step);
        // Divide the whole scaled value, not just `delta`, so the result rounds toward zero
        // rather than toward `low`. |low << step_shift| <= 2^61 and |delta| < 2^62, so the
        // sum fits in i64.
        let scaled = (low << self.step_shift) + delta;
        // The interpolated value lies between two Fx samples.
        Fx::from_raw(i32::try_from(scaled / step).expect("between two Fx samples"))
    }
}
