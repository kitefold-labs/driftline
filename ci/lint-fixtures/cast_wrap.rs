// expect: clippy::cast_possible_wrap
pub fn signed(x: u32) -> i32 {
    x as i32
}
