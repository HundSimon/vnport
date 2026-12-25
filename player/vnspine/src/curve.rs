// SPDX-License-Identifier: GPL-3.0-or-later
//! A number that changes over time.

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ease {
    Line,
    Hold,
    /// Two control points of a Bézier curve: time, value, time, value.
    Bend([f32; 4]),
}

#[derive(Debug, Clone, Copy)]
pub struct Key {
    pub time: f32,
    pub value: f32,
    /// The way to the next key.
    pub ease: Ease,
}

#[derive(Debug, Clone, Default)]
pub struct Curve(pub Vec<Key>);

fn bezier(a: f32, b: f32, c: f32, d: f32, k: f32) -> f32 {
    let r = 1.0 - k;
    r * r * r * a + 3.0 * r * r * k * b + 3.0 * r * k * k * c + k * k * k * d
}

impl Curve {
    /// Nothing before the first key.
    pub fn at(&self, time: f32) -> Option<f32> {
        let next = self.0.partition_point(|k| k.time <= time);
        let a = self.0.get(next.checked_sub(1)?)?;
        let Some(b) = self.0.get(next) else { return Some(a.value) };
        Some(match a.ease {
            Ease::Hold => a.value,
            Ease::Line => a.value + (b.value - a.value) * (time - a.time) / (b.time - a.time),
            Ease::Bend([t1, v1, t2, v2]) => {
                // Time only grows along the curve, so halving finds the place.
                let (mut low, mut high) = (0.0f32, 1.0f32);
                for _ in 0..18 {
                    let mid = (low + high) / 2.0;
                    if bezier(a.time, t1, t2, b.time, mid) < time {
                        low = mid;
                    } else {
                        high = mid;
                    }
                }
                bezier(a.value, v1, v2, b.value, (low + high) / 2.0)
            }
        })
    }

    pub fn end(&self) -> f32 {
        self.0.last().map_or(0.0, |k| k.time)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eases() {
        let k = |time, value, ease| Key { time, value, ease };
        let c = Curve(vec![
            k(1.0, 0.0, Ease::Line),
            k(2.0, 10.0, Ease::Hold),
            k(3.0, 20.0, Ease::Bend([3.5, 20.0, 3.5, 30.0])),
            k(4.0, 30.0, Ease::Line),
        ]);
        assert_eq!(c.at(0.5), None);
        assert_eq!(c.at(1.5), Some(5.0));
        assert_eq!(c.at(2.9), Some(10.0));
        assert!((c.at(3.5).unwrap() - 25.0).abs() < 1e-3);
        assert!(c.at(3.1).unwrap() < 21.0);
        assert_eq!(c.at(9.0), Some(30.0));
    }
}
