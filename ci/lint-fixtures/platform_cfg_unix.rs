// expect: ci/check-no-platform-cfg.sh
#[cfg(unix)]
pub fn f() {}
