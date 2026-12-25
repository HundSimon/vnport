// SPDX-License-Identifier: GPL-3.0-or-later
//! Values that move over time, with the curves the game's tween library uses.

use std::f32::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ease {
    Linear,
    InOutSine,
    /// The game's default.
    OutQuad,
    InOutBack(f32),
}

impl Ease {
    pub fn at(self, k: f32) -> f32 {
        match self {
            Ease::Linear => k,
            Ease::InOutSine => -((PI * k).cos() - 1.0) / 2.0,
            Ease::OutQuad => k * (2.0 - k),
            Ease::InOutBack(over) => {
                let s = over * 1.525;
                let k = k * 2.0;
                if k < 1.0 {
                    0.5 * k * k * ((s + 1.0) * k - s)
                } else {
                    let k = k - 2.0;
                    0.5 * (k * k * ((s + 1.0) * k + s) + 2.0)
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Path {
    Ease(Ease),
    /// A character walks: this many steps, slowing down at each, with a bob.
    Walk(f32),
}

impl From<Ease> for Path {
    fn from(e: Ease) -> Path {
        Path::Ease(e)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Run<const N: usize> {
    from: [f32; N],
    at: f32,
    len: f32,
    path: Path,
}

/// Some numbers that can be on their way to others.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moving<const N: usize> {
    now: [f32; N],
    to: [f32; N],
    run: Option<Run<N>>,
}

impl<const N: usize> Moving<N> {
    pub fn new(v: [f32; N]) -> Moving<N> {
        Moving { now: v, to: v, run: None }
    }
    pub fn now(&self) -> [f32; N] {
        self.now
    }
    /// Where it stands when it has arrived.
    pub fn target(&self) -> [f32; N] {
        self.to
    }
    pub fn busy(&self) -> bool {
        self.run.is_some()
    }
    pub fn set(&mut self, v: [f32; N]) {
        *self = Moving::new(v);
    }
    /// Move from here; without a time, at once.
    pub fn go(&mut self, to: [f32; N], secs: f32, path: impl Into<Path>) {
        if secs <= 0.0 {
            return self.set(to);
        }
        self.to = to;
        self.run = Some(Run { from: self.now, at: 0.0, len: secs, path: path.into() });
    }
    pub fn settle(&mut self) {
        self.set(self.to);
    }
    pub fn step(&mut self, dt: f32) {
        let Some(r) = &mut self.run else { return };
        r.at += dt;
        if r.at >= r.len {
            return self.settle();
        }
        let k = r.at / r.len;
        let (f, up) = match r.path {
            Path::Ease(e) => (e.at(k), 0.0),
            Path::Walk(steps) => {
                let all = steps * PI;
                let f = k - (2.0 * k * all).sin() * 0.6 / (2.0 * all);
                (f.clamp(0.0, 1.0), (k * all).sin().abs() * 0.1)
            }
        };
        for i in 0..N {
            self.now[i] = r.from[i] + (self.to[i] - r.from[i]) * f;
        }
        if N > 1 {
            self.now[1] += up;
        }
    }
}

/// How a character gets from one place to another.
pub fn stride(from: [f32; 3], to: [f32; 3], secs: f32) -> Path {
    const GROUND: f32 = -20.0;
    let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let far = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    let stands = |y: f32| (y - GROUND).abs() < 0.8;
    if secs > 5.0 {
        Ease::OutQuad.into()
    } else if d[1].abs() >= 0.8 {
        Ease::InOutBack(0.7).into()
    } else if far >= 0.8 && stands(from[1]) && stands(to[1]) {
        Path::Walk(far.min(secs * 2.0).round().max(1.0))
    } else {
        Ease::InOutSine.into()
    }
}

/// Unity's AnimationCurve: [time, value, slope in, slope out] keys.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(transparent)]
pub struct Curve(pub Vec<[f32; 4]>);

impl Curve {
    pub fn at(&self, t: f32) -> f32 {
        let (Some(first), Some(last)) = (self.0.first(), self.0.last()) else { return 0.0 };
        if t <= first[0] {
            return first[1];
        }
        for w in self.0.windows(2) {
            let ([t0, v0, _, out], [t1, v1, into, _]) = (w[0], w[1]);
            if t < t1 {
                let len = t1 - t0;
                let k = (t - t0) / len;
                let (k2, k3) = (k * k, k * k * k);
                return (2.0 * k3 - 3.0 * k2 + 1.0) * v0 + (k3 - 2.0 * k2 + k) * len * out + (3.0 * k2 - 2.0 * k3) * v1 + (k3 - k2) * len * into;
            }
        }
        last[1]
    }
}

/// Smooth noise between 0 and 1, about 0.5 on average.
pub fn noise(x: f32, y: f32) -> f32 {
    let hash = |ix: i32, iy: i32| {
        let mut h = (ix as u32).wrapping_mul(0x9E37_79B9) ^ (iy as u32).wrapping_mul(0x85EB_CA6B);
        h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
        h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
        (h ^ (h >> 15)) as f32 / u32::MAX as f32 * 2.0 * PI
    };
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let corner = |dx: i32, dy: i32| {
        let (s, c) = hash(x0 as i32 + dx, y0 as i32 + dy).sin_cos();
        c * (fx - dx as f32) + s * (fy - dy as f32)
    };
    let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let mix = |a: f32, b: f32, k: f32| a + (b - a) * k;
    let v = mix(mix(corner(0, 0), corner(1, 0), fade(fx)), mix(corner(0, 1), corner(1, 1), fade(fx)), fade(fy));
    (v * 0.7 + 0.5).clamp(0.0, 1.0)
}

/// The angle in degrees nearest to `from` that points the same way as `to`.
pub fn near_angle(from: f32, to: f32) -> f32 {
    from + (to - from + 180.0).rem_euclid(360.0) - 180.0
}



#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_start_and_end_in_place() {
        for e in [Ease::Linear, Ease::InOutSine, Ease::OutQuad, Ease::InOutBack(0.7)] {
            assert!(e.at(0.0).abs() < 1e-5 && (e.at(1.0) - 1.0).abs() < 1e-5, "{e:?}");
        }
        // Halfway through, the default is three quarters there.
        assert_eq!(Ease::OutQuad.at(0.5), 0.75);
    }

    #[test]
    fn a_walk_bobs_and_arrives() {
        let (a, b) = ([0.0, -20.0, 10.0], [4.0, -20.0, 10.0]);
        let mut m = Moving::new(a);
        m.go(b, 2.0, stride(a, b, 2.0));
        // Four steps in two seconds: the middle of the first is an eighth of the way in time.
        m.step(0.25);
        assert!((m.now()[1] + 19.9).abs() < 1e-3, "{:?}", m.now());
        m.step(2.0);
        assert_eq!(m.now(), b);
        assert!(!m.busy());
    }

    #[test]
    fn a_curve_passes_its_keys() {
        let c = Curve(vec![[0.0, 0.0, 0.0, 0.0], [0.5, 1.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0]]);
        assert_eq!((c.at(-1.0), c.at(0.5), c.at(2.0)), (0.0, 1.0, 0.0));
        assert!((c.at(0.25) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn turns_take_the_short_way() {
        assert_eq!(near_angle(350.0, 10.0), 370.0);
        assert_eq!(near_angle(0.0, 270.0), -90.0);
    }
}
