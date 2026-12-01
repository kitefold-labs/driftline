// expect: clippy::cast_sign_loss
pub fn unsigned(x: i32) -> u32 {
    x as u32
}
