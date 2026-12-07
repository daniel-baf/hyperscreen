//! Colour maths: kelvin → RGB gains, brightness, and the 3x3 CTM handed to the compositor.

pub const NEUTRAL_K: u32 = 6500;
pub const MIN_TEMP: u32 = 1000;
pub const MAX_TEMP: u32 = 10000;
/// Never allow a black screen by accident.
pub const MIN_BRIGHTNESS: u8 = 10;
pub const MAX_BRIGHTNESS: u8 = 100;

/// A target appearance: colour temperature (K) and brightness (%).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Look {
    pub temperature: u32,
    pub brightness: u8,
}

impl Look {
    pub const IDENTITY: Look = Look {
        temperature: NEUTRAL_K,
        brightness: MAX_BRIGHTNESS,
    };

    pub fn new(temperature: i64, brightness: i64) -> Look {
        Look {
            temperature: temperature.clamp(MIN_TEMP as i64, MAX_TEMP as i64) as u32,
            brightness: brightness.clamp(MIN_BRIGHTNESS as i64, MAX_BRIGHTNESS as i64) as u8,
        }
    }

    pub fn is_identity(&self) -> bool {
        *self == Look::IDENTITY
    }

    pub fn frame(&self) -> Frame {
        Frame {
            temperature: self.temperature as f64,
            brightness: self.brightness as f64,
        }
    }
}

/// Continuous version of [`Look`], used while fading between two looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub temperature: f64,
    pub brightness: f64,
}

impl Frame {
    pub fn lerp(a: Frame, b: Frame, t: f64) -> Frame {
        let t = t.clamp(0.0, 1.0);
        Frame {
            temperature: a.temperature + (b.temperature - a.temperature) * t,
            brightness: a.brightness + (b.brightness - a.brightness) * t,
        }
    }

    /// Row-major 3x3 colour transform: a diagonal of per-channel gains in [0, 1].
    pub fn matrix(&self) -> [f64; 9] {
        let [r, g, b] = kelvin_gains(self.temperature);
        let k = (self.brightness / 100.0).clamp(0.0, 1.0);
        [r * k, 0.0, 0.0, 0.0, g * k, 0.0, 0.0, 0.0, b * k]
    }
}

/// Raw black-body approximation (Tanner Helland), channels in 0..=255.
fn raw_rgb(kelvin: f64) -> [f64; 3] {
    let t = kelvin.clamp(MIN_TEMP as f64, MAX_TEMP as f64) / 100.0;
    let r = if t <= 66.0 {
        255.0
    } else {
        329.698_727_446 * (t - 60.0).powf(-0.133_204_759_2)
    };
    let g = if t <= 66.0 {
        99.470_802_586_1 * t.ln() - 161.119_568_166_1
    } else {
        288.122_169_528_3 * (t - 60.0).powf(-0.075_514_849_2)
    };
    let b = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7
    };
    [
        r.clamp(0.0, 255.0),
        g.clamp(0.0, 255.0),
        b.clamp(0.0, 255.0),
    ]
}

/// Per-channel gains for a temperature, normalised so 6500 K is exactly neutral.
pub fn kelvin_gains(kelvin: f64) -> [f64; 3] {
    let reference = raw_rgb(NEUTRAL_K as f64);
    let c = raw_rgb(kelvin);
    [0, 1, 2]
        .map(|i| (c[i] / reference[i]).clamp(0.0, 1.0))
        .map(|v| if v.is_nan() { 1.0 } else { v })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_is_identity_matrix() {
        let m = Look::IDENTITY.frame().matrix();
        assert_eq!(m, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn warmer_cuts_blue_most_then_green_keeps_red() {
        let [r, g, b] = kelvin_gains(3000.0);
        assert_eq!(r, 1.0);
        assert!(g < r && b < g, "expected r>g>b, got {r} {g} {b}");
    }

    #[test]
    fn colder_than_neutral_cuts_red() {
        let [r, g, b] = kelvin_gains(9000.0);
        assert!(r < 1.0 && g <= 1.0 && b == 1.0);
    }

    #[test]
    fn blue_gain_is_monotonic_with_temperature() {
        let mut last = -1.0;
        for k in (1000..=6500).step_by(250) {
            let b = kelvin_gains(k as f64)[2];
            assert!(b >= last, "blue not monotonic at {k}K");
            last = b;
        }
    }

    #[test]
    fn brightness_scales_every_channel() {
        let m = Look::new(6500, 50).frame().matrix();
        assert_eq!((m[0], m[4], m[8]), (0.5, 0.5, 0.5));
    }

    #[test]
    fn matrix_values_stay_in_range() {
        for k in [500, 1000, 4000, 6500, 12000] {
            for b in [0, 10, 55, 100, 200] {
                for v in (Frame {
                    temperature: k as f64,
                    brightness: b as f64,
                })
                .matrix()
                {
                    assert!((0.0..=1.0).contains(&v));
                }
            }
        }
    }

    #[test]
    fn look_new_clamps_to_safe_ranges() {
        assert_eq!(
            Look::new(10, 0),
            Look {
                temperature: MIN_TEMP,
                brightness: MIN_BRIGHTNESS
            }
        );
        assert_eq!(
            Look::new(99999, 500),
            Look {
                temperature: MAX_TEMP,
                brightness: MAX_BRIGHTNESS
            }
        );
    }

    #[test]
    fn lerp_endpoints_and_midpoint() {
        let a = Look::IDENTITY.frame();
        let b = Look::new(4000, 60).frame();
        assert_eq!(Frame::lerp(a, b, 0.0), a);
        assert_eq!(Frame::lerp(a, b, 1.0), b);
        assert_eq!(Frame::lerp(a, b, 0.5).brightness, 80.0);
    }
}
