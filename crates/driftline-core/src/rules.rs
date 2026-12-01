//! Loading and validating `rules.toml`.
//!
//! A rules file is rejected if it has an unknown key, or a configured maximum
//! that the fixed-point types could not hold.

use std::fmt;
use std::str::FromStr;

use serde::Deserialize;

use crate::micro::MAX_DIFFUSION_RATE;
use crate::{Fx, Wide};

/// A validated rules file. Build one with `str::parse`.
///
/// The keys are placeholders; the real ones arrive with the kernel.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    /// Configured maxima.
    pub limits: Limits,
    /// Rates for the Micro chemical fields.
    pub chemistry: Chemistry,
}

/// Configured maxima, in whole units.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// Most energy one organism can hold. Stored as `Fx`.
    pub max_energy: i64,
    /// Most of one element one organism can store. Stored as `Fx`.
    pub max_store: i64,
    /// Most organisms on one tile.
    pub max_organisms_per_tile: i64,
}

/// Rates for the Micro chemical fields, as raw `Fx` values (`fraction * 65536`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chemistry {
    /// Fraction of a cell-to-cell difference moved per tick, 0 to 8192 (1/8).
    pub diffusion_rate: i64,
    /// Fraction of detritus converted to inorganic per tick, 0 to 65536 (1).
    pub decomposition_rate: i64,
}

/// Why a rules file was rejected.
#[derive(Debug)]
pub enum RulesError {
    /// Not valid TOML, or a key is unknown, missing or of the wrong type.
    Parse(toml::de::Error),
    /// A value is negative or above what its fixed-point type can hold.
    OutOfRange {
        /// The offending key, as `section.key`.
        key: &'static str,
        /// The value in the file.
        value: i64,
        /// The largest value allowed.
        max: i64,
    },
    /// The product of two maxima does not fit in `Wide`.
    ProductOverflow {
        /// The first key of the product.
        a: &'static str,
        /// The second key of the product.
        b: &'static str,
        /// The largest product allowed, in whole units.
        max: i64,
    },
}

impl fmt::Display for RulesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(e) => write!(f, "{e}"),
            Self::OutOfRange { key, value, max } => {
                write!(f, "{key} = {value} is out of range: must be 0 to {max}")
            }
            Self::ProductOverflow { a, b, max } => {
                write!(f, "{a} x {b} overflows: the product must be at most {max}")
            }
        }
    }
}

impl std::error::Error for RulesError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Parse(e) => Some(e),
            _ => None,
        }
    }
}

impl FromStr for Rules {
    type Err = RulesError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let rules: Rules = toml::from_str(s).map_err(RulesError::Parse)?;
        rules.limits.validate()?;
        rules.chemistry.validate()?;
        Ok(rules)
    }
}

impl Limits {
    fn validate(&self) -> Result<(), RulesError> {
        let fx_max = i64::from(Fx::MAX.to_int());
        let wide_max = Wide::MAX.to_int();
        in_range("limits.max_energy", self.max_energy, fx_max)?;
        in_range("limits.max_store", self.max_store, fx_max)?;
        in_range(
            "limits.max_organisms_per_tile",
            self.max_organisms_per_tile,
            wide_max,
        )?;

        // A tile's summed energy and summed stores are each held in one `Wide`.
        let per_tile = ("limits.max_organisms_per_tile", self.max_organisms_per_tile);
        fits_in_wide(("limits.max_energy", self.max_energy), per_tile)?;
        fits_in_wide(("limits.max_store", self.max_store), per_tile)?;
        Ok(())
    }
}

impl Chemistry {
    fn validate(&self) -> Result<(), RulesError> {
        in_range(
            "chemistry.diffusion_rate",
            self.diffusion_rate,
            i64::from(MAX_DIFFUSION_RATE.to_raw()),
        )?;
        in_range(
            "chemistry.decomposition_rate",
            self.decomposition_rate,
            i64::from(Fx::ONE.to_raw()),
        )
    }
}

/// Checks that `a × b` fits in `Wide`. `a` must already fit in `Fx`.
fn fits_in_wide(
    (a, a_value): (&'static str, i64),
    (b, b_value): (&'static str, i64),
) -> Result<(), RulesError> {
    Wide::checked_from_int(a_value)
        .and_then(|a| a.checked_mul_int(b_value))
        .map(|_| ())
        .ok_or(RulesError::ProductOverflow {
            a,
            b,
            max: Wide::MAX.to_int(),
        })
}

fn in_range(key: &'static str, value: i64, max: i64) -> Result<(), RulesError> {
    if (0..=max).contains(&value) {
        Ok(())
    } else {
        Err(RulesError::OutOfRange { key, value, max })
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;

    #[test]
    fn only_parse_errors_have_a_source() {
        let parse = "not toml".parse::<Rules>().unwrap_err();
        assert!(matches!(parse, RulesError::Parse(_)));
        assert!(parse.source().is_some());
        let range = RulesError::OutOfRange {
            key: "limits.max_store",
            value: -1,
            max: 1,
        };
        assert!(range.source().is_none());
    }

    const VALID: &str = "[limits]\nmax_energy = 1024\nmax_store = 512\nmax_organisms_per_tile = 65536\n\
         [chemistry]\ndiffusion_rate = 8192\ndecomposition_rate = 3277\n";

    #[test]
    fn valid_file_loads() {
        let rules: Rules = VALID.parse().unwrap();
        assert_eq!(
            rules.limits,
            Limits {
                max_energy: 1024,
                max_store: 512,
                max_organisms_per_tile: 65536
            }
        );
        assert_eq!(
            rules.chemistry,
            Chemistry {
                diffusion_rate: 8192,
                decomposition_rate: 3277
            }
        );
    }

    #[test]
    fn chemistry_rate_bounds_are_accepted() {
        // VALID already has diffusion_rate at its maximum, 8192.
        let text = VALID.replace("decomposition_rate = 3277", "decomposition_rate = 65536");
        assert!(text.parse::<Rules>().is_ok());
    }

    #[test]
    fn diffusion_rate_above_an_eighth_is_rejected_and_named() {
        let text = VALID.replace("diffusion_rate = 8192", "diffusion_rate = 8193");
        let err = text.parse::<Rules>().unwrap_err();
        assert_eq!(
            err.to_string(),
            "chemistry.diffusion_rate = 8193 is out of range: must be 0 to 8192"
        );
    }

    #[test]
    fn decomposition_rate_above_one_or_negative_is_rejected_and_named() {
        for bad in ["65537", "-1"] {
            let text = VALID.replace(
                "decomposition_rate = 3277",
                &format!("decomposition_rate = {bad}"),
            );
            let err = text.parse::<Rules>().unwrap_err();
            assert!(
                err.to_string().starts_with(&format!(
                    "chemistry.decomposition_rate = {bad} is out of range"
                )),
                "{err}"
            );
        }
    }

    #[test]
    fn missing_chemistry_section_is_rejected() {
        let text = VALID.split("[chemistry]").next().unwrap();
        let err = text.parse::<Rules>().unwrap_err();
        assert!(err.to_string().contains("chemistry"), "{err}");
    }

    #[test]
    fn largest_fx_value_is_accepted() {
        let text = VALID.replace("max_energy = 1024", "max_energy = 32767");
        assert!(text.parse::<Rules>().is_ok());
    }

    #[test]
    fn unknown_key_is_rejected_and_named() {
        let text = format!("{VALID}max_enrgy = 1\n");
        let err = text.parse::<Rules>().unwrap_err();
        assert!(matches!(err, RulesError::Parse(_)), "{err:?}");
        assert!(
            err.to_string().contains("unknown field `max_enrgy`"),
            "{err}"
        );
    }

    #[test]
    fn unknown_table_is_rejected_and_named() {
        let text = format!("{VALID}[extras]\n");
        let err = text.parse::<Rules>().unwrap_err();
        assert!(err.to_string().contains("unknown field `extras`"), "{err}");
    }

    #[test]
    fn value_over_fx_max_is_rejected_and_named() {
        let text = VALID.replace("max_energy = 1024", "max_energy = 32768");
        let err = text.parse::<Rules>().unwrap_err();
        assert!(
            matches!(
                err,
                RulesError::OutOfRange {
                    key: "limits.max_energy",
                    value: 32768,
                    max: 32767
                }
            ),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            "limits.max_energy = 32768 is out of range: must be 0 to 32767"
        );
    }

    #[test]
    fn negative_value_is_rejected() {
        let text = VALID.replace("max_store = 512", "max_store = -1");
        let err = text.parse::<Rules>().unwrap_err();
        assert!(
            matches!(
                err,
                RulesError::OutOfRange {
                    key: "limits.max_store",
                    value: -1,
                    ..
                }
            ),
            "{err:?}"
        );
    }

    #[test]
    fn energy_product_overflow_is_rejected_and_named() {
        // Each value fits on its own; 32767 x 2^33 does not fit in Wide.
        let text = VALID
            .replace("max_energy = 1024", "max_energy = 32767")
            .replace("= 65536", "= 8589934592");
        let err = text.parse::<Rules>().unwrap_err();
        assert!(
            matches!(
                err,
                RulesError::ProductOverflow {
                    a: "limits.max_energy",
                    b: "limits.max_organisms_per_tile",
                    ..
                }
            ),
            "{err:?}"
        );
    }

    #[test]
    fn product_overflow_is_rejected_and_named() {
        // Each value fits on its own; 32767 x 2^33 does not fit in Wide.
        let text = VALID
            .replace("max_store = 512", "max_store = 32767")
            .replace("= 65536", "= 8589934592");
        let err = text.parse::<Rules>().unwrap_err();
        assert!(
            matches!(
                err,
                RulesError::ProductOverflow {
                    a: "limits.max_store",
                    b: "limits.max_organisms_per_tile",
                    ..
                }
            ),
            "{err:?}"
        );
        assert!(
            err.to_string()
                .contains("limits.max_store x limits.max_organisms_per_tile overflows"),
            "{err}"
        );
    }
}
