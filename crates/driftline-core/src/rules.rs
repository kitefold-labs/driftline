//! Loading and validating `rules.toml`.
//!
//! A rules file is rejected if it has an unknown key, or a configured maximum
//! that the fixed-point types could not hold.

use std::fmt;
use std::str::FromStr;

use serde::Deserialize;

use crate::micro::{CELLS, MAX_DIFFUSION_RATE};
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
    /// What an organism needs before it can divide.
    pub division: Division,
    /// Mutation rates at replication.
    pub mutation: Mutation,
    /// Species and crossover thresholds.
    pub speciation: Speciation,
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

/// Rates for the Micro chemical fields, as raw `Fx` values (`fraction * 65536`), and the
/// energy density of organic carbon.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chemistry {
    /// Fraction of a cell-to-cell difference moved per tick, 0 to 8192 (1/8).
    pub diffusion_rate: i64,
    /// Fraction of detritus converted to inorganic per tick, 0 to 65536 (1).
    pub decomposition_rate: i64,
    /// Energy held by one unit of organic carbon (design doc section 4.2), in whole units.
    pub e_c: i64,
}

/// What an organism needs before it can divide, in whole units.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Division {
    /// Least energy a parent must hold. Compared as `Fx`.
    pub min_energy: i64,
    /// Least carbon, nitrogen and phosphorus a parent must hold, each. Compared as `Fx`.
    pub min_store: i64,
}

/// Parts per million in a probability of 1.
pub const PPM: u32 = 1_000_000;

/// Mutation rates at replication (design doc section 4.3), in parts per million per
/// division at a radiation flux of 1. Each operator is rolled once per division.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mutation {
    /// Payload point mutation: one parameter bit of one gene flips.
    pub point_ppm: i64,
    /// Weight perturbation: one connection weight moves by a small amount.
    pub weight_ppm: i64,
    /// Gene duplication: one gene is copied under a new homology id.
    pub duplication_ppm: i64,
    /// Gene deletion: one gene is removed.
    pub deletion_ppm: i64,
    /// New connection: a random connection gene is added.
    pub connection_ppm: i64,
    /// Expression-condition change: one gene gets a different condition.
    pub condition_ppm: i64,
    /// Cap on each operator's rate after the radiation flux and repair genes are applied.
    pub max_ppm: i64,
}

/// Species and crossover (design doc section 4.3).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Speciation {
    /// Genetic-distance threshold, as raw `Fx` bits, 0 to 131072 (2, the largest distance).
    /// Mating needs a distance below it, and a genotype farther than it from its species'
    /// representative founds a new species.
    pub tau_speciation: i64,
    /// Probability, in parts per million, that crossover keeps one of the fitter parent's
    /// unshared genes.
    pub unshared_take_ppm: i64,
}

impl Speciation {
    /// The species threshold as an `Fx`.
    ///
    /// # Panics
    /// If the rules were not validated.
    #[must_use]
    pub fn tau(&self) -> Fx {
        Fx::from_raw(i32::try_from(self.tau_speciation).expect("validated tau fits Fx"))
    }

    fn validate(&self) -> Result<(), RulesError> {
        in_range(
            "speciation.tau_speciation",
            self.tau_speciation,
            i64::from(Fx::ONE.to_raw()) * 2,
        )?;
        in_range(
            "speciation.unshared_take_ppm",
            self.unshared_take_ppm,
            i64::from(PPM),
        )
    }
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
    /// The energy a tile can hold does not fit in `Wide`: its organisms' energy plus `e_c`
    /// times its organic carbon, the left side of the energy equation.
    EnergyOverflow {
        /// The largest sum allowed, in whole units.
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
            Self::EnergyOverflow { max } => write!(
                f,
                "the energy a tile can hold overflows: limits.max_energy x \
                 limits.max_organisms_per_tile plus chemistry.e_c x the organic carbon a tile \
                 can hold must be at most {max}"
            ),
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
        rules.division.validate(&rules.limits)?;
        rules.mutation.validate()?;
        rules.speciation.validate()?;
        rules.validate_carbon_energy()?;
        Ok(rules)
    }
}

impl Rules {
    /// The energy budget holds `e_c` times a tile's organic carbon in one `Wide`, and then
    /// adds the organisms' energy to it. Organic carbon is at most every organism's full
    /// store plus every cell's full detritus pool. Both the product and the sum must fit.
    fn validate_carbon_energy(&self) -> Result<(), RulesError> {
        let max = Wide::MAX.to_int();
        let carbon_energy = Wide::checked_from_int(self.limits.max_store)
            .and_then(|store| store.checked_mul_int(self.limits.max_organisms_per_tile))
            .and_then(|biomass| biomass.checked_add(Fx::MAX.widen().mul_int(i64::from(CELLS))))
            .and_then(|carbon| carbon.checked_mul_int(self.chemistry.e_c))
            .ok_or(RulesError::ProductOverflow {
                a: "chemistry.e_c",
                b: "the organic carbon a tile can hold",
                max,
            })?;
        // `Limits::validate` has already checked that this product fits.
        Wide::from_int(self.limits.max_energy)
            .mul_int(self.limits.max_organisms_per_tile)
            .checked_add(carbon_energy)
            .map(|_| ())
            .ok_or(RulesError::EnergyOverflow { max })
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
        )?;
        in_range("chemistry.e_c", self.e_c, Wide::MAX.to_int())
    }
}

impl Division {
    /// A threshold above what an organism can hold would make division impossible. `limits`
    /// must already be validated, so both maxima fit `Fx`.
    fn validate(&self, limits: &Limits) -> Result<(), RulesError> {
        in_range("division.min_energy", self.min_energy, limits.max_energy)?;
        in_range("division.min_store", self.min_store, limits.max_store)
    }
}

impl Mutation {
    fn validate(&self) -> Result<(), RulesError> {
        for (key, value) in [
            ("mutation.point_ppm", self.point_ppm),
            ("mutation.weight_ppm", self.weight_ppm),
            ("mutation.duplication_ppm", self.duplication_ppm),
            ("mutation.deletion_ppm", self.deletion_ppm),
            ("mutation.connection_ppm", self.connection_ppm),
            ("mutation.condition_ppm", self.condition_ppm),
            ("mutation.max_ppm", self.max_ppm),
        ] {
            in_range(key, value, i64::from(PPM))?;
        }
        Ok(())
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
mod tests;
