use gpui_kit::{Hsla, Rgba};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Oklch {
    pub l: f32,
    pub c: f32,
    pub h: f32,
    pub alpha: f32,
}

impl Oklch {
    pub const fn new(l: f32, c: f32, h: f32) -> Self {
        Self {
            l,
            c,
            h,
            alpha: 1.0,
        }
    }

    pub const fn with_alpha(self, alpha: f32) -> Self {
        Self { alpha, ..self }
    }

    pub fn mix(self, other: Oklch, other_weight: f32) -> Oklch {
        let t = other_weight.clamp(0.0, 1.0);
        let (h_a, h_b) = if self.c < 1e-4 {
            (other.h, other.h)
        } else if other.c < 1e-4 {
            (self.h, self.h)
        } else {
            (self.h, other.h)
        };
        let mut delta = h_b - h_a;
        if delta > 180.0 {
            delta -= 360.0;
        } else if delta < -180.0 {
            delta += 360.0;
        }
        let premultiplied = |a: f32, b: f32| a * self.alpha * (1.0 - t) + b * other.alpha * t;
        let alpha = self.alpha * (1.0 - t) + other.alpha * t;
        let unpremultiply = |value: f32| if alpha > 0.0 { value / alpha } else { 0.0 };
        Oklch {
            l: unpremultiply(premultiplied(self.l, other.l)),
            c: unpremultiply(premultiplied(self.c, other.c)),
            h: (h_a + delta * t).rem_euclid(360.0),
            alpha,
        }
    }

    pub fn to_rgba(self) -> Rgba {
        let hue = self.h.to_radians();
        let a = self.c * hue.cos();
        let b = self.c * hue.sin();
        let l_ = self.l + 0.396_337_78 * a + 0.215_803_76 * b;
        let m_ = self.l - 0.105_561_346 * a - 0.063_854_17 * b;
        let s_ = self.l - 0.089_484_18 * a - 1.291_485_5 * b;
        let l = l_ * l_ * l_;
        let m = m_ * m_ * m_;
        let s = s_ * s_ * s_;
        let r = 4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s;
        let g = -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s;
        let bl = -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s;
        Rgba {
            r: srgb_encode(r),
            g: srgb_encode(g),
            b: srgb_encode(bl),
            a: self.alpha.clamp(0.0, 1.0),
        }
    }

    pub fn to_hsla(self) -> Hsla {
        self.to_rgba().into()
    }

    pub fn from_rgba(color: Rgba) -> Oklch {
        let r = srgb_decode(color.r);
        let g = srgb_decode(color.g);
        let b = srgb_decode(color.b);
        let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        let lightness = 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s;
        let a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
        let bb = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;
        let chroma = (a * a + bb * bb).sqrt();
        let hue = if chroma < 1e-5 {
            0.0
        } else {
            bb.atan2(a).to_degrees().rem_euclid(360.0)
        };
        Oklch {
            l: lightness,
            c: chroma,
            h: hue,
            alpha: color.a,
        }
    }
}

fn srgb_encode(linear: f32) -> f32 {
    let value = if linear <= 0.003_130_8 {
        12.92 * linear
    } else {
        1.055 * linear.max(0.0).powf(1.0 / 2.4) - 0.055
    };
    value.clamp(0.0, 1.0)
}

fn srgb_decode(encoded: f32) -> f32 {
    if encoded <= 0.040_45 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

pub fn parse_hex_color(value: &str) -> Option<Rgba> {
    let hex = value.trim().strip_prefix('#')?;
    let expand = |digit: u8| digit * 17;
    let parse = |range: std::ops::Range<usize>| u8::from_str_radix(hex.get(range)?, 16).ok();
    let (r, g, b, a) = match hex.len() {
        3 => (
            expand(parse(0..1)?),
            expand(parse(1..2)?),
            expand(parse(2..3)?),
            255,
        ),
        6 => (parse(0..2)?, parse(2..4)?, parse(4..6)?, 255),
        8 => (parse(0..2)?, parse(2..4)?, parse(4..6)?, parse(6..8)?),
        _ => return None,
    };
    Some(Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: a as f32 / 255.0,
    })
}

pub fn format_hex_color(color: Hsla) -> String {
    let color = Rgba::from(color);
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    let (r, g, b, a) = (
        channel(color.r),
        channel(color.g),
        channel(color.b),
        channel(color.a),
    );
    if a == u8::MAX {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn converts_white_black_and_primaries() {
        let white = Oklch::new(1.0, 0.0, 0.0).to_rgba();
        assert!(close(white.r, 1.0) && close(white.g, 1.0) && close(white.b, 1.0));
        let black = Oklch::new(0.0, 0.0, 0.0).to_rgba();
        assert!(close(black.r, 0.0) && close(black.g, 0.0) && close(black.b, 0.0));
        let red = Oklch::new(0.627_955, 0.257_683, 29.233_885).to_rgba();
        assert!(close(red.r, 1.0) && close(red.g, 0.0) && close(red.b, 0.0));
    }

    #[test]
    fn round_trips_through_rgba() {
        let source = parse_hex_color("#9146ff").unwrap();
        let back = Oklch::from_rgba(source).to_rgba();
        assert!(close(source.r, back.r) && close(source.g, back.g) && close(source.b, back.b));
    }

    #[test]
    fn parses_hex_forms() {
        assert!(parse_hex_color("#fff").is_some());
        assert!(parse_hex_color("#FF00AA").is_some());
        assert!(parse_hex_color("#ff00aa80").is_some());
        assert!(parse_hex_color("ff00aa").is_none());
        assert!(parse_hex_color("#ff00a").is_none());
        assert!(parse_hex_color("#gg0000").is_none());
        assert!(parse_hex_color("#ééé").is_none());
    }

    #[test]
    fn mixing_is_linear_in_lightness() {
        let mixed = Oklch::new(0.2, 0.0, 0.0).mix(Oklch::new(0.8, 0.0, 0.0), 0.5);
        assert!(close(mixed.l, 0.5));
    }
}
