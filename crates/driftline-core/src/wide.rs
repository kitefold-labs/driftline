//! `Wide`: the 64-bit accumulator type, with the same 16 fractional bits as `Fx`.
//!
//! Add and subtract are exact because the fractional bits match. There is no
//! `Wide * Wide` or `Wide * Fx`: either needs a 128-bit intermediate. Scaling by
//! a whole number (`mul_int`) needs none. Overflow panics and `checked_*` return `None`.

use std::ops::{Add, AddAssign, Neg, Sub, SubAssign};

use crate::fx::{FRAC_BITS, Fx, SCALE};

/// Signed 64-bit fixed point with 16 fractional bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Wide(i64);

impl Wide {
    /// Zero.
    pub const ZERO: Self = Self(0);
    /// One whole unit (raw 65536).
    pub const ONE: Self = Self(1 << FRAC_BITS);
    /// The most negative value.
    pub const MIN: Self = Self(i64::MIN);
    /// The largest value.
    pub const MAX: Self = Self(i64::MAX);

    /// Builds a value from its raw representation (`value * 65536`).
    #[must_use]
    pub const fn from_raw(raw: i64) -> Self {
        Self(raw)
    }

    /// The raw representation (`value * 65536`).
    #[must_use]
    pub const fn to_raw(self) -> i64 {
        self.0
    }

    /// `None` if `n` is outside the whole-number range of `Wide`.
    #[must_use]
    pub fn checked_from_int(n: i64) -> Option<Self> {
        // A range test, not `checked_mul`: wasm32 compiles an i64 overflow-checked
        // multiply to a 128-bit `__multi3` call.
        (-(1_i64 << (63 - FRAC_BITS))..(1_i64 << (63 - FRAC_BITS)))
            .contains(&n)
            .then(|| Self(n * SCALE))
    }

    /// # Panics
    /// If `n` does not fit.
    #[must_use]
    pub fn from_int(n: i64) -> Self {
        Self::checked_from_int(n).expect("Wide::from_int overflow")
    }

    /// The whole part, rounded toward zero.
    #[must_use]
    pub fn to_int(self) -> i64 {
        self.0 / SCALE
    }

    /// Exact conversion to `Fx`. `None` if it is outside the `Fx` range.
    #[must_use]
    pub fn checked_narrow(self) -> Option<Fx> {
        i32::try_from(self.0).ok().map(Fx::from_raw)
    }

    /// # Panics
    /// If the value is outside the `Fx` range.
    #[must_use]
    pub fn narrow(self) -> Fx {
        self.checked_narrow().expect("Wide::narrow overflow")
    }

    /// Exact sum. `None` on overflow.
    #[must_use]
    pub fn checked_add(self, rhs: Self) -> Option<Self> {
        self.0.checked_add(rhs.0).map(Self)
    }

    /// Exact difference. `None` on overflow.
    #[must_use]
    pub fn checked_sub(self, rhs: Self) -> Option<Self> {
        self.0.checked_sub(rhs.0).map(Self)
    }

    /// `None` for `Wide::MIN`.
    #[must_use]
    pub fn checked_neg(self) -> Option<Self> {
        self.0.checked_neg().map(Self)
    }

    /// `None` for `Wide::MIN`.
    #[must_use]
    pub fn checked_abs(self) -> Option<Self> {
        self.0.checked_abs().map(Self)
    }

    /// Multiplies by a whole number. Exact; `None` on overflow.
    #[must_use]
    pub fn checked_mul_int(self, n: i64) -> Option<Self> {
        // Multiplies magnitudes in 32-bit halves. `checked_mul` on i64 (and the usual
        // wrapping-multiply-then-divide check, which LLVM rewrites to it) compiles to a
        // 128-bit `__multi3` call on wasm32.
        let (a, b) = (self.0.unsigned_abs(), n.unsigned_abs());
        let split = |v: u64| (v >> 32, v & u64::from(u32::MAX));
        let ((a_hi, a_lo), (b_hi, b_lo)) = (split(a), split(b));
        if a_hi != 0 && b_hi != 0 {
            return None;
        }
        // One of a_hi, b_hi is zero, so the cross term is a single product below 2^64.
        let cross = a_hi * b_lo + a_lo * b_hi;
        if cross >> 32 != 0 {
            return None;
        }
        let magnitude = (cross << 32).checked_add(a_lo * b_lo)?;
        let raw = if (self.0 < 0) == (n < 0) {
            i64::try_from(magnitude).ok()?
        } else if magnitude == 1 << 63 {
            i64::MIN
        } else {
            -i64::try_from(magnitude).ok()?
        };
        Some(Self(raw))
    }

    /// # Panics
    /// On overflow.
    #[must_use]
    pub fn mul_int(self, n: i64) -> Self {
        self.checked_mul_int(n).expect("Wide mul_int overflow")
    }

    /// # Panics
    /// On overflow.
    #[must_use]
    pub fn abs(self) -> Self {
        self.checked_abs().expect("Wide abs overflow")
    }
}

impl Add for Wide {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        self.checked_add(rhs).expect("Wide add overflow")
    }
}

impl Sub for Wide {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        self.checked_sub(rhs).expect("Wide sub overflow")
    }
}

impl Neg for Wide {
    type Output = Self;
    fn neg(self) -> Self {
        self.checked_neg().expect("Wide neg overflow")
    }
}

impl AddAssign for Wide {
    fn add_assign(&mut self, rhs: Self) {
        *self = *self + rhs;
    }
}

impl SubAssign for Wide {
    fn sub_assign(&mut self, rhs: Self) {
        *self = *self - rhs;
    }
}
