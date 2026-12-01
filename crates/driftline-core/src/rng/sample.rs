//! Range and probability sampling over a [`Draws`] cursor. Integer-only and implemented
//! here, because library distributions can change their output between versions.

use super::Draws;

impl Draws {
    /// Uniform in `[0, n)`, with no modulo bias (Lemire's multiply-and-reject). Takes one
    /// word, plus a rare retry with probability under `n / 2^32`. `n == 1` takes none.
    ///
    /// # Panics
    /// If `n` is 0, or the block runs out.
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
    /// [`below`](Self::below) call, even for 0 or 1, so a draw's cost does not depend on
    /// its outcome.
    ///
    /// # Panics
    /// If `denominator` is 0 or below `numerator`, or the block runs out.
    pub fn chance(&mut self, numerator: u32, denominator: u32) -> bool {
        assert!(numerator <= denominator, "probability above 1");
        self.below(denominator) < numerator
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draws(words: &[u32]) -> Draws {
        let mut block = [0_u32; 16];
        block[..words.len()].copy_from_slice(words);
        Draws::from_block(block)
    }

    /// For n = 3 * 2^30, a word of 0 gives a low product of 0, below the rejection
    /// threshold 2^30, so it must be skipped and the next word used.
    #[test]
    fn below_rejects_a_biased_word_and_takes_the_next() {
        let n = 3 << 30;
        let mut d = draws(&[0, 7]);
        // 7 * n = 21 * 2^30: high half 5, low half 2^30, which is not below the threshold.
        assert_eq!(d.below(n), 5);
        assert_eq!(d.remaining(), 14);
    }

    #[test]
    fn below_one_consumes_nothing() {
        let mut d = draws(&[]);
        assert_eq!(d.below(1), 0);
        assert_eq!(d.remaining(), 16);
    }

    /// For n = 2^k nothing is rejected and the result is the top k bits of the word.
    #[test]
    fn below_power_of_two_is_the_top_bits() {
        let word = 0xDEAD_BEEF_u32;
        for k in 1..32 {
            let mut d = draws(&[word]);
            assert_eq!(d.below(1 << k), word >> (32 - k), "k = {k}");
            assert_eq!(d.remaining(), 15);
        }
    }

    #[test]
    #[should_panic(expected = "empty range")]
    fn below_zero_panics() {
        draws(&[]).below(0);
    }

    /// `chance` takes the same words as `below`, whatever the outcome.
    #[test]
    fn chance_cost_does_not_depend_on_outcome() {
        for (num, den) in [(0, 5), (5, 5), (2, 5)] {
            let mut d = draws(&[1 << 30]);
            d.chance(num, den);
            assert_eq!(d.remaining(), 15, "{num}/{den}");
        }
    }

    #[test]
    #[should_panic(expected = "probability above 1")]
    fn chance_above_one_panics() {
        draws(&[]).chance(6, 5);
    }
}
