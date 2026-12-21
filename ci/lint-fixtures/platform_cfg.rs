// expect: ci/check-no-platform-cfg.sh
#[cfg(target_arch = "x86_64")]
pub fn fast_path() {}
