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
    let product = RulesError::ProductOverflow {
        a: "limits.max_store",
        b: "limits.max_organisms_per_tile",
        max: 1,
    };
    assert!(range.source().is_none());
    assert!(product.source().is_none());
}

const VALID: &str = "[limits]\nmax_energy = 1024\nmax_store = 512\nmax_organisms_per_tile = 65536\n\
     [chemistry]\ndiffusion_rate = 8192\ndecomposition_rate = 3277\ne_c = 4\n";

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
            decomposition_rate: 3277,
            e_c: 4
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

#[test]
fn negative_carbon_energy_density_is_rejected_and_named() {
    let text = VALID.replace("e_c = 4", "e_c = -1");
    let err = text.parse::<Rules>().unwrap_err();
    assert!(
        err.to_string()
            .starts_with("chemistry.e_c = -1 is out of range"),
        "{err}"
    );
}

#[test]
fn carbon_energy_density_is_bounded_by_the_organic_carbon_a_tile_can_hold() {
    // VALID holds at most 512 x 65536 biomass carbon plus almost 32768 x 16384 detritus
    // carbon: just under 2^25 + 2^29 whole units. Wide holds just under 2^47, so
    // e_c = 2^17 fits and 2^18 does not.
    let fits = VALID.replace("e_c = 4", "e_c = 131072");
    assert!(fits.parse::<Rules>().is_ok());
    let text = VALID.replace("e_c = 4", "e_c = 262144");
    let err = text.parse::<Rules>().unwrap_err();
    assert!(
        matches!(
            err,
            RulesError::ProductOverflow {
                a: "chemistry.e_c",
                ..
            }
        ),
        "{err:?}"
    );
    assert!(
        err.to_string()
            .starts_with("chemistry.e_c x the organic carbon a tile can hold overflows"),
        "{err}"
    );
}

#[test]
fn carbon_energy_check_rejects_a_carbon_maximum_that_itself_overflows() {
    // The biomass maximum alone is at the top of Wide, so adding detritus overflows.
    let text = VALID
        .replace("max_energy = 1024", "max_energy = 1")
        .replace("max_store = 512", "max_store = 1")
        .replace("= 65536", "= 140737488355327");
    let err = text.parse::<Rules>().unwrap_err();
    assert!(
        matches!(
            err,
            RulesError::ProductOverflow {
                a: "chemistry.e_c",
                ..
            }
        ),
        "{err:?}"
    );
}
