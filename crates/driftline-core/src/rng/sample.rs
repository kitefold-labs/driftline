//! Range and probability sampling over a [`Draws`] cursor. Integer-only and implemented
//! here, because library distributions can change their output between versions.

use super::Draws;

impl Draws {
    /// Uniform in `[0, n)`, with no modulo bias (Lemire's multiply-and-reject). Takes one
    /// word, plus a retry with probability under `n / 2^32` each time. `n == 1` takes none.
    /// Retries can carry the draw into the key's next block.
    ///
    /// # Panics
    /// If `n` is 0.
    pub fn below(&mut self, n: u32) -> u32 {
        assert!(n > 0, "empty range");
        if n == 1 {
            return 0;
        }
        let mut m = u64::from(self.next_u32()) * u64::from(n);
        let mut low = u32::try_from(m & 0xFFFF_FFFF).expect("masked to 32 bits");
        if low < n {
            // Reject the 2^32 mod n low products that would over-represent small results.
            let threshold = n.wrapping_neg() % n;
            while low < threshold {
                m = u64::from(self.next_u32()) * u64::from(n);
                low = u32::try_from(m & 0xFFFF_FFFF).expect("masked to 32 bits");
            }
        }
        u32::try_from(m >> 32).expect("below n")
    }

    /// True with probability exactly `numerator / denominator`. Takes the words of one
    /// [`below(denominator)`](Self::below) call, even when `numerator` is 0 or equal to
    /// `denominator`, so the word count never depends on the numerator. It still depends
    /// on the words drawn, through `below`'s rare retries.
    ///
    /// # Panics
    /// If `denominator` is 0 or below `numerator`.
    pub fn chance(&mut self, numerator: u32, denominator: u32) -> bool {
        assert!(numerator <= denominator, "probability above 1");
        self.below(denominator) < numerator
    }
}

#[cfg(test)]
mod tests;
