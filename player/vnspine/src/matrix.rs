// SPDX-License-Identifier: GPL-3.0-or-later
//! Places in the plane.

use std::f32::consts::{PI, TAU};

/// A frame of reference: where its x axis, y axis and origin are in the frame around it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub x: [f32; 2],
    pub y: [f32; 2],
    pub o: [f32; 2],
}

/// The same angle, between half a turn back and half a turn forward.
pub fn near(a: f32) -> f32 {
    (a + PI).rem_euclid(TAU) - PI
}

impl Frame {
    pub const HOME: Frame = Frame { x: [1.0, 0.0], y: [0.0, 1.0], o: [0.0, 0.0] };

    /// A direction, without the origin.
    pub fn along(&self, p: [f32; 2]) -> [f32; 2] {
        [self.x[0] * p[0] + self.y[0] * p[1], self.x[1] * p[0] + self.y[1] * p[1]]
    }

    pub fn point(&self, p: [f32; 2]) -> [f32; 2] {
        let q = self.along(p);
        [q[0] + self.o[0], q[1] + self.o[1]]
    }

    /// `inner`, which is given in this frame, seen from outside.
    pub fn around(&self, inner: &Frame) -> Frame {
        Frame { x: self.along(inner.x), y: self.along(inner.y), o: self.point(inner.o) }
    }

    pub fn area(&self) -> f32 {
        self.x[0] * self.y[1] - self.y[0] * self.x[1]
    }

    /// The way back in. A frame squashed flat has none.
    pub fn inverse(&self) -> Option<Frame> {
        let d = self.area();
        if d.abs() < 1e-9 {
            return None;
        }
        let mut f = Frame { x: [self.y[1] / d, -self.x[1] / d], y: [-self.y[0] / d, self.x[0] / d], o: [0.0; 2] };
        let o = f.along(self.o);
        f.o = [-o[0], -o[1]];
        Some(f)
    }

    /// Turn the axes about the origin.
    pub fn turn(&mut self, angle: f32) {
        let (s, c) = angle.sin_cos();
        for v in [&mut self.x, &mut self.y] {
            *v = [v[0] * c - v[1] * s, v[0] * s + v[1] * c];
        }
    }

    /// Which way the x axis points.
    pub fn angle(&self) -> f32 {
        self.x[1].atan2(self.x[0])
    }

    /// The frame that keeps this one's sizes along its own axes, but neither turns nor mirrors.
    // Inlined into its callers, this crashes LLVM 23.1 at the highest optimization level.
    #[inline(never)]
    pub fn upright(&self) -> Frame {
        let wide = self.x[0].hypot(self.x[1]);
        if wide < 1e-6 {
            return Frame { o: self.o, ..Frame::HOME };
        }
        let tall = self.area().abs() / wide;
        let (c, s) = (self.x[0] / wide, self.x[1] / wide);
        let mixed = (wide - tall) * c * s;
        Frame { x: [wide * c * c + tall * s * s, mixed], y: [mixed, wide * s * s + tall * c * c], o: self.o }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(a: &Frame, b: &Frame) -> bool {
        let list = |f: &Frame| [f.x, f.y, f.o].concat();
        list(a).iter().zip(list(b)).all(|(a, b)| (a - b).abs() < 1e-4)
    }

    #[test]
    fn there_and_back() {
        let f = Frame { x: [2.0, 1.0], y: [-0.5, 3.0], o: [7.0, -4.0] };
        assert!(same(&f.around(&f.inverse().unwrap()), &Frame::HOME));
        assert!(Frame { x: [1.0, 1.0], y: [2.0, 2.0], o: [0.0; 2] }.inverse().is_none());
    }

    #[test]
    fn upright_keeps_size_only() {
        let mut f = Frame { x: [2.0, 0.0], y: [0.0, -2.0], o: [1.0, 1.0] };
        f.turn(0.7);
        assert!(same(&f.upright(), &Frame { x: [2.0, 0.0], y: [0.0, 2.0], o: [1.0, 1.0] }));
    }

    #[test]
    fn angles_stay_near() {
        assert!((near(3.5 * PI) + 0.5 * PI).abs() < 1e-5);
        assert!((near(-1.25 * PI) - 0.75 * PI).abs() < 1e-5);
    }
}
