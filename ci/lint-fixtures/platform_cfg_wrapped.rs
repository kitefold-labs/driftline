// expect: ci/check-no-platform-cfg.sh
// rustfmt wraps a long cfg like this, so the scan must match parentheses across lines.
#[cfg(all(
    not(debug_assertions),
    any(feature = "some-long-feature-name", windows)
))]
pub fn f() {}
