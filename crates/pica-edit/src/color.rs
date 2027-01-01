//! Color math for the CPU. Pictures are Display P3 with sRGB's transfer curve.

pub type Matrix = [[f32; 3]; 3];

/// How much each linear Display P3 channel adds to luminance.
pub const LUMA: [f32; 3] = [0.228_974_6, 0.691_738_5, 0.079_286_9];

const P3_TO_XYZ: Matrix = [
    [0.486_570_9, 0.265_667_7, 0.198_217_3],
    LUMA,
    [0.0, 0.045_113_4, 1.043_944_4],
];
/// To the cone responses in which Bradford's method adapts to another light.
const BRADFORD: Matrix = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];
const P3_TO_LMS: Matrix = [
    [0.481_379_9, 0.462_118_4, 0.056_501_8],
    [0.228_831_9, 0.653_216_8, 0.117_951_2],
    [0.083_945_8, 0.224_165_3, 0.691_889],
];
const LMS_TO_LAB: Matrix = [
    [0.210_454_3, 0.793_617_8, -0.004_072],
    [1.977_998_5, -2.428_592_2, 0.450_593_7],
    [0.025_904, 0.782_771_8, -0.808_675_8],
];

pub fn decode(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn encode(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

pub fn luma(c: [f32; 3]) -> f32 {
    c[0] * LUMA[0] + c[1] * LUMA[1] + c[2] * LUMA[2]
}

pub fn apply(m: &Matrix, v: [f32; 3]) -> [f32; 3] {
    m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    a.map(|row| std::array::from_fn(|j| (0..3).map(|k| row[k] * b[k][j]).sum()))
}

fn invert(m: &Matrix) -> Matrix {
    let minor = |r: usize, c: usize| {
        let (r1, r2) = ((r + 1) % 3, (r + 2) % 3);
        let (c1, c2) = ((c + 1) % 3, (c + 2) % 3);
        m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1]
    };
    let whole: f32 = (0..3).map(|c| m[0][c] * minor(0, c)).sum();
    std::array::from_fn(|r| std::array::from_fn(|c| minor(c, r) / whole))
}

/// Oklab: lightness, green to red, blue to yellow. From linear Display P3.
pub fn oklab(c: [f32; 3]) -> [f32; 3] {
    apply(&LMS_TO_LAB, apply(&P3_TO_LMS, c).map(f32::cbrt))
}

/// The color of light from something this hot, in kelvin. A fit by Kim et al.
fn glow(kelvin: f32) -> (f32, f32) {
    let t = 1e3 / kelvin;
    let x = if kelvin < 4000.0 {
        ((-0.266_123_9 * t - 0.234_358_9) * t + 0.877_695_6) * t + 0.179_91
    } else {
        ((-3.025_847 * t + 2.107_037_9) * t + 0.222_634_7) * t + 0.240_39
    };
    let y = if kelvin < 2222.0 {
        ((-1.106_381_4 * x - 1.348_110_2) * x + 2.185_558_3) * x - 0.202_196_8
    } else if kelvin < 4000.0 {
        ((-0.954_947_6 * x - 1.374_185_9) * x + 2.091_37) * x - 0.167_488_7
    } else {
        ((3.081_758 * x - 5.873_387) * x + 3.751_13) * x - 0.370_014_8
    };
    (x, y)
}

/// Makes a photo look as if lit by another light, given two sliders from -1 to 1.
/// Warmer means taking the light for bluer than daylight, and undoing that.
pub fn white_balance(temperature: f32, tint: f32) -> Matrix {
    // Equal steps in mireds look equally large.
    const DAYLIGHT: f32 = 1e6 / 6504.0;
    let uv = |mired: f32| {
        let (x, y) = glow(1e6 / mired);
        let whole = -2.0 * x + 12.0 * y + 3.0;
        [4.0 * x / whole, 6.0 * y / whole]
    };
    let mired = DAYLIGHT - 100.0 * temperature;
    let (here, beside) = (uv(mired), uv(mired - 1.0));
    // Tint goes across the line of glowing colors, towards green.
    let along = [beside[0] - here[0], beside[1] - here[1]];
    let length = along[0].hypot(along[1]);
    let across = [-along[1] / length, along[0] / length].map(|v| v * -0.025 * tint);
    let xyz = |uv: [f32; 2]| {
        // Luminance is 1.
        let (x, y) = (3.0 * uv[0], 2.0 * uv[1]);
        let whole = 2.0 * uv[0] - 8.0 * uv[1] + 4.0;
        [x / y, 1.0, (whole - x - y) / y]
    };
    let light = apply(&BRADFORD, xyz([here[0] + across[0], here[1] + across[1]]));
    let daylight = apply(&BRADFORD, xyz(uv(DAYLIGHT)));
    let mut scale = [[0.0; 3]; 3];
    for i in 0..3 {
        scale[i][i] = daylight[i] / light[i];
    }
    let to_cones = multiply(&BRADFORD, &P3_TO_XYZ);
    multiply(&invert(&to_cones), &multiply(&scale, &to_cones))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_balance_moves_gray_the_right_way() {
        let gray = [0.2; 3];
        for (i, row) in white_balance(0.0, 0.0).iter().enumerate() {
            for (j, value) in row.iter().enumerate() {
                assert!((value - (i == j) as u8 as f32).abs() < 1e-5);
            }
        }
        let change = |temperature, tint| {
            let c = apply(&white_balance(temperature, tint), gray);
            (c[0] / c[1], c[2] / c[1])
        };
        let (warm, cool) = (change(1.0, 0.0), change(-1.0, 0.0));
        assert!(warm.0 > 1.1 && warm.1 < 0.7, "{warm:?}");
        assert!(cool.0 < 0.95 && cool.1 > 1.3, "{cool:?}");
        let (magenta, green) = (change(0.0, 1.0), change(0.0, -1.0));
        assert!(magenta.0 > 1.05 && magenta.1 > 1.05, "{magenta:?}");
        assert!(green.0 < 0.95 && green.1 < 0.95, "{green:?}");
        // Brightness stays about the same.
        for (a, b) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
            let y = luma(apply(&white_balance(a, b), gray));
            assert!((y / 0.2 - 1.0).abs() < 0.1, "{a} {b}: {y}");
        }
    }

    #[test]
    fn grays_have_no_color() {
        for level in [0.01, 0.2, 1.0] {
            let [l, a, b] = oklab([level; 3]);
            assert!(a.abs() < 1e-3 && b.abs() < 1e-3 && (l - level.cbrt()).abs() < 1e-3);
            assert!((encode(decode(level)) - level).abs() < 1e-5);
        }
    }
}
