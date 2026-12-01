//! `Fx`: the 32-bit hot-path fixed-point value (16 integer bits, 16 fractional).
//!
//! Overflow is a bug: operators panic and `checked_*` return `None`. Nothing
//! wraps or saturates, whatever the build profile. Products and quotients round
//! toward zero. The product's 64-bit intermediate is exact, and Rust's integer
//! `/` truncates toward zero, unlike `>>`, which rounds toward negative infinity.

use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

use crate::wide::Wide;

/// Fractional bits, shared by `Fx` and `Wide` so widening is exact.
pub(crate) const FRAC_BITS: u32 = 16;
/// Raw units per whole unit.
pub(crate) const SCALE: i64 = 1 << FRAC_BITS;

/// Signed 32-bit fixed point with 16 fractional bits. Range is -32768 to 32767.99998.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Fx(i32);

impl Fx {
    /// Zero.
    pub const ZERO: Self = Self(0);
    /// One whole unit (raw 65536).
    pub const ONE: Self = Self(1 << FRAC_BITS);
    /// The most negative value.
    pub const MIN: Self = Self(i32::MIN);
    /// The largest value.
    pub const MAX: Self = Self(i32::MAX);

    /// Builds a value from its raw representation (`value * 65536`).
    #[must_use]
    pub const fn from_raw(raw: i32) -> Self {
        Self(raw)
    }

    /// The raw representation (`value * 65536`).
    #[must_use]
    pub const fn to_raw(self) -> i32 {
        self.0
    }

    /// `None` if `n` is outside -32768..=32767.
    #[must_use]
    pub fn checked_from_int(n: i32) -> Option<Self> {
        i64::from(n)
            .checked_mul(SCALE)
            .and_then(|raw| i32::try_from(raw).ok())
            .map(Self)
    }

    /// # Panics
    /// If `n` is outside -32768..=32767.
    #[must_use]
    pub fn from_int(n: i32) -> Self {
        Self::checked_from_int(n).expect("Fx::from_int overflow")
    }

    /// The whole part, rounded toward zero.
    #[allow(
        clippy::missing_panics_doc,
        reason = "cannot panic: a quotient by 65536 always fits in i32"
    )]
    #[must_use]
    pub fn to_int(self) -> i32 {
        i32::try_from(i64::from(self.0) / SCALE).expect("a quotient by 65536 fits in i32")
    }

    /// Exact conversion to `Wide`.
    #[must_use]
    pub fn widen(self) -> Wide {
        Wide::from_raw(i64::from(self.0))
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

    /// `None` for `Fx::MIN`.
    #[must_use]
    pub fn checked_neg(self) -> Option<Self> {
        self.0.checked_neg().map(Self)
    }

    /// `None` for `Fx::MIN`.
    #[must_use]
    pub fn checked_abs(self) -> Option<Self> {
        self.0.checked_abs().map(Self)
    }

    /// Product rounded toward zero. `None` if it does not fit.
    #[must_use]
    pub fn checked_mul(self, rhs: Self) -> Option<Self> {
        // |product| <= 2^62, so the i64 intermediate is exact.
        let product = i64::from(self.0) * i64::from(rhs.0);
        i32::try_from(product / SCALE).ok().map(Self)
    }

    /// Quotient rounded toward zero. `None` on division by zero or overflow.
    #[must_use]
    pub fn checked_div(self, rhs: Self) -> Option<Self> {
        // |numerator| <= 2^47, so the shift cannot overflow i64.
        let numerator = i64::from(self.0) * SCALE;
        numerator
            .checked_div(i64::from(rhs.0))
            .and_then(|q| i32::try_from(q).ok())
            .map(Self)
    }

    /// # Panics
    /// On overflow.
    #[must_use]
    pub fn abs(self) -> Self {
        self.checked_abs().expect("Fx abs overflow")
    }
}

impl Add for Fx {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        self.checked_add(rhs).expect("Fx add overflow")
    }
}

impl Sub for Fx {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        self.checked_sub(rhs).expect("Fx sub overflow")
    }
}

impl Neg for Fx {
    type Output = Self;
    fn neg(self) -> Self {
        self.checked_neg().expect("Fx neg overflow")
    }
}

impl Mul for Fx {
    type Output = Self;
    fn mul(self, rhs: Self) -> Self {
        self.checked_mul(rhs).expect("Fx mul overflow")
    }
}

impl Div for Fx {
    type Output = Self;
    fn div(self, rhs: Self) -> Self {
        self.checked_div(rhs)
            .expect("Fx div overflow or division by zero")
    }
}

impl AddAssign for Fx {
    fn add_assign(&mut self, rhs: Self) {
        *self = *self + rhs;
    }
}

impl SubAssign for Fx {
    fn sub_assign(&mut self, rhs: Self) {
        *self = *self - rhs;
    }
}
