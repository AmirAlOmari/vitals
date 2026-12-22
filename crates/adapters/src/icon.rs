//! The program's icon: three rising bars on a dark tile.

pub const SIZE: usize = 32;

/// Red, green, blue and opacity, row by row.
pub fn pixels() -> Vec<[u8; 4]> {
    let n = SIZE as i32;
    let pixel = |x: i32, y: i32| {
        // Rounded corners, radius 6.
        let (dx, dy) = ((6 - x).max(x - 25).max(0), (6 - y).max(y - 25).max(0));
        if dx * dx + dy * dy > 40 {
            return [0; 4];
        }
        let bar = [(6, 18), (13, 12), (20, 6)]
            .iter()
            .any(|&(left, top)| (left..left + 6).contains(&x) && (top..26).contains(&y));
        if bar { [0x5a, 0xa2, 0xf5, 255] } else { [0x1d, 0x20, 0x27, 255] }
    };
    (0..n).flat_map(|y| (0..n).map(move |x| pixel(x, y))).collect()
}
