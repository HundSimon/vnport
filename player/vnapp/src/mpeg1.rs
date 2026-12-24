// SPDX-License-Identifier: GPL-3.0-or-later
//! MPEG-1 video (ISO/IEC 11172-2): I, P and B pictures of an elementary
//! stream. Small enough for old devices, and nothing to license or link.

use std::sync::{Arc, OnceLock};

/// A decoded picture, planar 4:2:0. The planes are whole macroblocks in size.
#[derive(Clone)]
pub struct Frame {
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
    /// Bytes per row of `y`; `u` and `v` have half.
    pub stride: usize,
}

const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51,
    58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

const INTRA_MATRIX: [u8; 64] = [
    8, 16, 19, 22, 26, 27, 29, 34, 16, 16, 22, 24, 27, 29, 34, 37, 19, 22, 26, 27, 29, 34, 34, 38, 22, 22, 26, 27, 29, 34, 37, 40, 22, 26, 27, 29, 32, 35, 40, 48, 26, 27, 29, 32, 35, 40,
    48, 58, 26, 27, 29, 34, 38, 46, 56, 69, 27, 29, 35, 38, 46, 56, 69, 83,
];

/// (code, bits, value) lists; the value of a coefficient is run * 64 + level.
type Codes = &'static [(u16, u8, u16)];

const MB_STEP: Codes = &[
    (1, 1, 1), (3, 3, 2), (2, 3, 3), (3, 4, 4), (2, 4, 5), (3, 5, 6), (2, 5, 7), (7, 7, 8), (6, 7, 9), (11, 8, 10), (10, 8, 11), (9, 8, 12), (8, 8, 13), (7, 8, 14), (6, 8, 15),
    (23, 10, 16), (22, 10, 17), (21, 10, 18), (20, 10, 19), (19, 10, 20), (18, 10, 21), (35, 11, 22), (34, 11, 23), (33, 11, 24), (32, 11, 25), (31, 11, 26), (30, 11, 27), (29, 11, 28),
    (28, 11, 29), (27, 11, 30), (26, 11, 31), (25, 11, 32), (24, 11, 33), (15, 11, STUFFING), (8, 11, ESCAPE),
];
const STUFFING: u16 = 34;
const ESCAPE: u16 = 35;

// Macroblock type bits.
const QUANT: u16 = 16;
const FORWARD: u16 = 8;
const BACKWARD: u16 = 4;
const CODED: u16 = 2;
const INTRA: u16 = 1;

const TYPE_I: Codes = &[(1, 1, INTRA), (1, 2, INTRA | QUANT)];
const TYPE_P: Codes = &[
    (1, 1, FORWARD | CODED),
    (1, 2, CODED),
    (1, 3, FORWARD),
    (3, 5, INTRA),
    (2, 5, FORWARD | CODED | QUANT),
    (1, 5, CODED | QUANT),
    (1, 6, INTRA | QUANT),
];
const TYPE_B: Codes = &[
    (2, 2, FORWARD | BACKWARD),
    (3, 2, FORWARD | BACKWARD | CODED),
    (2, 3, BACKWARD),
    (3, 3, BACKWARD | CODED),
    (2, 4, FORWARD),
    (3, 4, FORWARD | CODED),
    (3, 5, INTRA),
    (2, 5, FORWARD | BACKWARD | CODED | QUANT),
    (3, 6, FORWARD | CODED | QUANT),
    (2, 6, BACKWARD | CODED | QUANT),
    (1, 6, INTRA | QUANT),
];

const PATTERN: Codes = &[
    (7, 3, 60), (13, 4, 4), (12, 4, 8), (11, 4, 16), (10, 4, 32), (19, 5, 12), (18, 5, 48), (17, 5, 20), (16, 5, 40), (15, 5, 28), (14, 5, 44), (13, 5, 52), (12, 5, 56), (11, 5, 1),
    (10, 5, 61), (9, 5, 2), (8, 5, 62), (15, 6, 24), (14, 6, 36), (13, 6, 3), (12, 6, 63), (23, 7, 5), (22, 7, 9), (21, 7, 17), (20, 7, 33), (19, 7, 6), (18, 7, 10), (17, 7, 18),
    (16, 7, 34), (31, 8, 7), (30, 8, 11), (29, 8, 19), (28, 8, 35), (27, 8, 13), (26, 8, 49), (25, 8, 21), (24, 8, 41), (23, 8, 14), (22, 8, 50), (21, 8, 22), (20, 8, 42), (19, 8, 15),
    (18, 8, 51), (17, 8, 23), (16, 8, 43), (15, 8, 25), (14, 8, 37), (13, 8, 26), (12, 8, 38), (11, 8, 29), (10, 8, 45), (9, 8, 53), (8, 8, 57), (7, 8, 30), (6, 8, 46), (5, 8, 54),
    (4, 8, 58), (7, 9, 31), (6, 9, 47), (5, 9, 55), (4, 9, 59), (3, 9, 27), (2, 9, 39),
];

/// Motion code magnitudes; a sign follows all but 0.
const MOTION: Codes = &[
    (1, 1, 0), (1, 2, 1), (1, 3, 2), (1, 4, 3), (3, 6, 4), (5, 7, 5), (4, 7, 6), (3, 7, 7), (11, 9, 8), (10, 9, 9), (9, 9, 10), (17, 10, 11), (16, 10, 12), (15, 10, 13), (14, 10, 14),
    (13, 10, 15), (12, 10, 16),
];

const DC_LUMA: Codes = &[(4, 3, 0), (0, 2, 1), (1, 2, 2), (5, 3, 3), (6, 3, 4), (14, 4, 5), (30, 5, 6), (62, 6, 7), (126, 7, 8)];
const DC_CHROMA: Codes = &[(0, 2, 0), (1, 2, 1), (2, 2, 2), (6, 3, 3), (14, 4, 4), (30, 5, 5), (62, 6, 6), (126, 7, 7), (254, 8, 8)];

const fn rl(run: u16, level: u16) -> u16 {
    run * 64 + level
}
const COEF_ESCAPE: u16 = u16::MAX;
const COEF_END: u16 = 0;

/// Coefficients; the one for run 0, level 1 is that of later positions.
const COEF: Codes = &[
    (2, 2, COEF_END), (3, 2, rl(0, 1)), (3, 3, rl(1, 1)), (4, 4, rl(0, 2)), (5, 4, rl(2, 1)), (5, 5, rl(0, 3)), (7, 5, rl(3, 1)), (6, 5, rl(4, 1)), (6, 6, rl(1, 2)), (7, 6, rl(5, 1)),
    (5, 6, rl(6, 1)), (4, 6, rl(7, 1)), (6, 7, rl(0, 4)), (4, 7, rl(2, 2)), (7, 7, rl(8, 1)), (5, 7, rl(9, 1)), (1, 6, COEF_ESCAPE), (38, 8, rl(0, 5)), (33, 8, rl(0, 6)),
    (37, 8, rl(1, 3)), (36, 8, rl(3, 2)), (39, 8, rl(10, 1)), (35, 8, rl(11, 1)), (34, 8, rl(12, 1)), (32, 8, rl(13, 1)), (10, 10, rl(0, 7)), (12, 10, rl(1, 4)), (11, 10, rl(2, 3)),
    (15, 10, rl(4, 2)), (9, 10, rl(5, 2)), (14, 10, rl(14, 1)), (13, 10, rl(15, 1)), (8, 10, rl(16, 1)), (29, 12, rl(0, 8)), (24, 12, rl(0, 9)), (19, 12, rl(0, 10)), (16, 12, rl(0, 11)),
    (27, 12, rl(1, 5)), (20, 12, rl(2, 4)), (28, 12, rl(3, 3)), (18, 12, rl(4, 3)), (30, 12, rl(6, 2)), (21, 12, rl(7, 2)), (17, 12, rl(8, 2)), (31, 12, rl(17, 1)), (26, 12, rl(18, 1)),
    (25, 12, rl(19, 1)), (23, 12, rl(20, 1)), (22, 12, rl(21, 1)), (26, 13, rl(0, 12)), (25, 13, rl(0, 13)), (24, 13, rl(0, 14)), (23, 13, rl(0, 15)), (22, 13, rl(1, 6)), (21, 13, rl(1, 7)),
    (20, 13, rl(2, 5)), (19, 13, rl(3, 4)), (18, 13, rl(5, 3)), (17, 13, rl(9, 2)), (16, 13, rl(10, 2)), (31, 13, rl(22, 1)), (30, 13, rl(23, 1)), (29, 13, rl(24, 1)), (28, 13, rl(25, 1)),
    (27, 13, rl(26, 1)), (31, 14, rl(0, 16)), (30, 14, rl(0, 17)), (29, 14, rl(0, 18)), (28, 14, rl(0, 19)), (27, 14, rl(0, 20)), (26, 14, rl(0, 21)), (25, 14, rl(0, 22)),
    (24, 14, rl(0, 23)), (23, 14, rl(0, 24)), (22, 14, rl(0, 25)), (21, 14, rl(0, 26)), (20, 14, rl(0, 27)), (19, 14, rl(0, 28)), (18, 14, rl(0, 29)), (17, 14, rl(0, 30)),
    (16, 14, rl(0, 31)), (24, 15, rl(0, 32)), (23, 15, rl(0, 33)), (22, 15, rl(0, 34)), (21, 15, rl(0, 35)), (20, 15, rl(0, 36)), (19, 15, rl(0, 37)), (18, 15, rl(0, 38)),
    (17, 15, rl(0, 39)), (16, 15, rl(0, 40)), (31, 15, rl(1, 8)), (30, 15, rl(1, 9)), (29, 15, rl(1, 10)), (28, 15, rl(1, 11)), (27, 15, rl(1, 12)), (26, 15, rl(1, 13)), (25, 15, rl(1, 14)),
    (19, 16, rl(1, 15)), (18, 16, rl(1, 16)), (17, 16, rl(1, 17)), (16, 16, rl(1, 18)), (20, 16, rl(6, 3)), (26, 16, rl(11, 2)), (25, 16, rl(12, 2)), (24, 16, rl(13, 2)), (23, 16, rl(14, 2)),
    (22, 16, rl(15, 2)), (21, 16, rl(16, 2)), (31, 16, rl(27, 1)), (30, 16, rl(28, 1)), (29, 16, rl(29, 1)), (28, 16, rl(30, 1)), (27, 16, rl(31, 1)),
];

/// A code table indexed by the next `bits` bits: (value, length), 0 for no code.
struct Vlc {
    bits: u32,
    t: Vec<(u16, u8)>,
}

fn vlc(codes: Codes, bits: u32) -> Vlc {
    let mut t = vec![(0, 0); 1 << bits];
    for &(code, len, v) in codes {
        if len as u32 <= bits {
            let shift = bits - len as u32;
            let from = (code as usize) << shift;
            t[from..from + (1 << shift)].fill((v, len));
        }
    }
    Vlc { bits, t }
}

struct Tables {
    step: Vlc,
    kind: [Vlc; 3],
    pattern: Vlc,
    motion: Vlc,
    dc: [Vlc; 2],
    /// Codes of up to 8 bits by their first 8, and the longer ones, which
    /// all begin with six zeros, by all 16.
    coef: Vlc,
    coef_long: Vec<(u16, u8)>,
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let mut long = vlc(COEF, 16).t;
        long.truncate(1 << 10);
        Tables {
            step: vlc(MB_STEP, 11),
            kind: [vlc(TYPE_I, 2), vlc(TYPE_P, 6), vlc(TYPE_B, 6)],
            pattern: vlc(PATTERN, 9),
            motion: vlc(MOTION, 10),
            dc: [vlc(DC_LUMA, 7), vlc(DC_CHROMA, 8)],
            coef: vlc(COEF, 8),
            coef_long: long,
        }
    })
}

struct Bits<'a> {
    d: &'a [u8],
    /// Position in bits.
    pos: usize,
}

impl Bits<'_> {
    /// The next 32 bits (zeros past the end).
    #[inline(always)]
    fn peek32(&self) -> u32 {
        let i = self.pos >> 3;
        let w = match self.d.get(i..i + 8) {
            Some(b) => u64::from_be_bytes(b.try_into().unwrap()),
            None => {
                let mut b = [0u8; 8];
                if let Some(rest) = self.d.get(i..) {
                    b[..rest.len()].copy_from_slice(rest);
                }
                u64::from_be_bytes(b)
            }
        };
        ((w << (self.pos & 7)) >> 32) as u32
    }
    #[inline(always)]
    fn peek(&self, n: u32) -> u32 {
        self.peek32() >> (32 - n)
    }
    #[inline(always)]
    fn get(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        let v = self.peek(n);
        self.pos += n as usize;
        v
    }
    #[inline(always)]
    fn code(&mut self, t: &Vlc) -> Option<u16> {
        let (v, len) = t.t[self.peek(t.bits) as usize];
        self.pos += len as usize;
        (len > 0).then_some(v)
    }
}

/// The start codes of the stream: position after `00 00 01 xx`, and xx.
fn next_start(d: &[u8], mut i: usize) -> Option<(usize, u8)> {
    while i + 3 < d.len() {
        // The third byte tells how far the next code can be.
        match d[i + 2] {
            0 => i += 1,
            1 if d[i] == 0 && d[i + 1] == 0 => return Some((i + 4, d[i + 3])),
            _ => i += 3,
        }
    }
    None
}

#[derive(Clone, Copy, Default)]
struct Motion {
    full: bool,
    /// f_code - 1.
    size: u32,
}

struct Picture {
    kind: u32,
    fwd: Motion,
    bwd: Motion,
}

pub struct Decoder {
    pos: usize,
    mbw: usize,
    mbh: usize,
    intra: [u8; 64],
    inter: [u8; 64],
    /// The two latest I or P pictures; `next` is still to be shown.
    prev: Option<Arc<Frame>>,
    next: Option<Arc<Frame>>,
    pending: bool,
    pool: Vec<Arc<Frame>>,
}

/// What one call of `Decoder::next` came to.
pub enum Step {
    Picture(Arc<Frame>),
    /// A picture left out to save time.
    Skipped,
    End,
}

impl Decoder {
    pub fn new() -> Decoder {
        Decoder { pos: 0, mbw: 0, mbh: 0, intra: INTRA_MATRIX, inter: [16; 64], prev: None, next: None, pending: false, pool: Vec::new() }
    }

    pub fn rewind(&mut self) {
        self.pos = 0;
        self.prev = None;
        self.next = None;
        self.pending = false;
    }

    fn sequence(&mut self, d: &[u8], at: usize) {
        let mut b = Bits { d, pos: at * 8 };
        let (w, h) = (b.get(12) as usize, b.get(12) as usize);
        (self.mbw, self.mbh) = (w.div_ceil(16), h.div_ceil(16));
        // Aspect, rate, bit rate, marker, buffer size, constrained flag.
        b.pos += 4 + 4 + 18 + 1 + 10 + 1;
        self.intra = INTRA_MATRIX;
        self.inter = [16; 64];
        for i in 0..2 {
            if b.get(1) == 1 {
                let m = if i == 0 { &mut self.intra } else { &mut self.inter };
                for z in ZIGZAG {
                    m[z as usize] = b.get(8) as u8;
                }
            }
        }
    }

    fn blank(&mut self) -> Arc<Frame> {
        let stride = self.mbw * 16;
        let size = stride * self.mbh * 16;
        self.pool.retain(|f| f.y.len() == size);
        match self.pool.iter().position(|f| Arc::strong_count(f) == 1) {
            Some(i) => self.pool.swap_remove(i),
            None => Arc::new(Frame { y: vec![16; size], u: vec![128; size / 4], v: vec![128; size / 4], stride }),
        }
    }

    /// The next picture in display order. With `hurry`, pictures nothing else
    /// depends on are left out.
    pub fn next(&mut self, d: &[u8], hurry: bool) -> Step {
        while let Some((at, code)) = next_start(d, self.pos) {
            self.pos = at;
            match code {
                0xB3 => self.sequence(d, at),
                0x00 if self.mbw > 0 => {
                    let mut b = Bits { d, pos: at * 8 };
                    b.get(10);
                    let kind = b.get(3);
                    b.get(16);
                    let mut motion = || Motion { full: b.get(1) == 1, size: b.get(3).saturating_sub(1) };
                    let fwd = if kind >= 2 { motion() } else { Motion::default() };
                    let bwd = if kind == 3 { motion() } else { Motion::default() };
                    if !(1..=3).contains(&kind) || (kind == 2 && self.next.is_none()) || (kind == 3 && self.prev.is_none()) {
                        continue;
                    }
                    if kind == 3 && hurry {
                        self.slices(d, None, &Picture { kind, fwd, bwd });
                        return Step::Skipped;
                    }
                    let mut f = self.blank();
                    self.slices(d, Arc::get_mut(&mut f), &Picture { kind, fwd, bwd });
                    self.pool.push(f.clone());
                    if kind == 3 {
                        return Step::Picture(f);
                    }
                    self.prev = self.next.replace(f);
                    // A new reference sends the one before it to the screen.
                    if std::mem::replace(&mut self.pending, true) {
                        if let Some(p) = &self.prev {
                            return Step::Picture(p.clone());
                        }
                    }
                }
                _ => {}
            }
        }
        self.pos = d.len();
        if std::mem::take(&mut self.pending) {
            if let Some(f) = &self.next {
                return Step::Picture(f.clone());
            }
        }
        Step::End
    }

    /// Decode (or pass over) the slices of a picture.
    fn slices(&mut self, d: &[u8], mut out: Option<&mut Frame>, pic: &Picture) {
        while let Some((at, code)) = next_start(d, self.pos) {
            if !(0x01..=0xAF).contains(&code) && !matches!(code, 0xB2 | 0xB5) {
                // Whatever comes next belongs to the caller.
                self.pos = at - 4;
                return;
            }
            self.pos = at;
            if let (Some(f), 0x01..=0xAF) = (&mut out, code) {
                let end = next_start(d, at).map_or(d.len(), |(p, _)| p - 4);
                self.slice(&d[at..end], code as usize - 1, f, pic);
                self.pos = end;
            }
        }
        self.pos = d.len();
    }

    /// Returns None where the data is broken; the rest of the slice is lost.
    fn slice(&self, d: &[u8], row: usize, out: &mut Frame, pic: &Picture) -> Option<()> {
        let t = tables();
        let mut b = Bits { d, pos: 0 };
        let mut quant = b.get(5) as i32;
        while b.get(1) == 1 {
            b.get(8);
        }
        // For P pictures the reference is the latest one.
        let (fref, bref) = if pic.kind == 3 { (self.prev.as_deref(), self.next.as_deref()) } else { (self.next.as_deref(), None) };
        let mut addr = (row * self.mbw) as isize - 1;
        let last = (self.mbw * self.mbh) as isize;
        let mut dc = [1024i32; 3];
        // Motion vectors in half pixels: forward, backward.
        let mut mv = [[0i32; 2]; 2];
        let mut kind = 0u16;
        let mut first = true;
        let mut block = [0i32; 64];
        let bits = d.len() * 8;
        while b.pos + 1 < bits && (b.pos + 23 >= bits && b.peek(16) != 0 || b.peek(23) != 0) {
            let mut step = 0isize;
            loop {
                match b.code(&t.step)? {
                    STUFFING => {}
                    ESCAPE => step += 33,
                    n => {
                        step += n as isize;
                        break;
                    }
                }
            }
            if first {
                addr += step;
                first = false;
            } else {
                for _ in 1..step {
                    addr += 1;
                    if addr >= last {
                        return None;
                    }
                    dc = [1024; 3];
                    if pic.kind == 2 {
                        mv = [[0; 2]; 2];
                        self.predict(out, addr as usize, FORWARD, &mv, fref, bref);
                    } else {
                        self.predict(out, addr as usize, kind, &mv, fref, bref);
                    }
                }
                addr += 1;
            }
            if addr < 0 || addr >= last {
                return None;
            }
            let at = addr as usize;
            kind = b.code(&t.kind[pic.kind as usize - 1])?;
            if kind & QUANT != 0 {
                quant = b.get(5) as i32;
            }
            for (bit, i, m) in [(FORWARD, 0, pic.fwd), (BACKWARD, 1, pic.bwd)] {
                if kind & bit != 0 {
                    for c in 0..2 {
                        let v = b.code(&t.motion)? as i32;
                        if v == 0 {
                            continue;
                        }
                        let neg = b.get(1) == 1;
                        let delta = ((v - 1) << m.size) + b.get(m.size) as i32 + 1;
                        let range = 16 << m.size;
                        let full = m.full as i32;
                        let mut p = (mv[i][c] >> full) + if neg { -delta } else { delta };
                        if p >= range {
                            p -= 2 * range;
                        } else if p < -range {
                            p += 2 * range;
                        }
                        mv[i][c] = p << full;
                    }
                }
            }
            let coded = if kind & INTRA != 0 {
                mv = [[0; 2]; 2];
                63
            } else {
                dc = [1024; 3];
                if pic.kind == 2 && kind & FORWARD == 0 {
                    mv = [[0; 2]; 2];
                    self.predict(out, at, FORWARD, &mv, fref, bref);
                } else {
                    self.predict(out, at, kind, &mv, fref, bref);
                }
                if kind & CODED != 0 { b.code(&t.pattern)? } else { 0 }
            };
            let (mx, my) = (at % self.mbw, at / self.mbw);
            for i in 0..6 {
                if coded & (32 >> i) == 0 {
                    continue;
                }
                let intra = kind & INTRA != 0;
                let only_dc = if intra {
                    let c = if i < 4 { 0 } else { i - 3 };
                    self.intra_block(&mut b, t, &mut dc[c], c > 0, quant, &mut block)?
                } else {
                    self.inter_block(&mut b, t, quant, &mut block)?
                };
                let (plane, stride, off) = match i {
                    0..=3 => (&mut out.y, out.stride, (my * 16 + (i >> 1) * 8) * out.stride + mx * 16 + (i & 1) * 8),
                    4 => (&mut out.u, out.stride / 2, my * 8 * (out.stride / 2) + mx * 8),
                    _ => (&mut out.v, out.stride / 2, my * 8 * (out.stride / 2) + mx * 8),
                };
                put(&mut block, only_dc, plane, stride, off, !intra);
            }
        }
        Some(())
    }

    /// Reads a coefficient: (run, level), or None at the end of the block.
    #[inline(always)]
    fn coef(b: &mut Bits, t: &Tables) -> Option<Option<(usize, i32)>> {
        let w = b.peek32();
        let top = w >> 16;
        let (v, len) = if top >= 1 << 10 { t.coef.t[(top >> 8) as usize] } else { t.coef_long[top as usize] };
        if len == 0 {
            return None;
        }
        if v == COEF_END {
            b.pos += len as usize;
            return Some(None);
        }
        if v == COEF_ESCAPE {
            let run = (w >> 20) & 63;
            let l = ((w >> 12) & 255) as u8;
            let level = match l {
                0 => (w >> 4 & 255) as i32,
                128 => (w >> 4 & 255) as i32 - 256,
                l => l as i8 as i32,
            };
            b.pos += if l & 127 == 0 { 28 } else { 20 };
            return Some(Some((run as usize, level)));
        }
        let neg = (w >> (31 - len as u32)) & 1 == 1;
        b.pos += len as usize + 1;
        let l = (v & 63) as i32;
        Some(Some(((v >> 6) as usize, if neg { -l } else { l })))
    }

    fn intra_block(&self, b: &mut Bits, t: &Tables, dc: &mut i32, chroma: bool, quant: i32, out: &mut [i32; 64]) -> Option<bool> {
        let size = b.code(&t.dc[chroma as usize])? as u32;
        if size > 0 {
            let v = b.get(size) as i32;
            *dc += 8 * if v < 1 << (size - 1) { v - (1 << size) + 1 } else { v };
        }
        out[0] = *dc;
        let mut n = 0;
        while let Some((run, level)) = Self::coef(b, t)? {
            n += run + 1;
            let z = *ZIGZAG.get(n)? as usize;
            out[z] = dequant(2 * level.abs(), quant * self.intra[z] as i32, level < 0);
        }
        Some(n == 0)
    }

    fn inter_block(&self, b: &mut Bits, t: &Tables, quant: i32, out: &mut [i32; 64]) -> Option<bool> {
        let mut n = 0;
        // At the start a single 1 is run 0, level 1: no block is empty.
        let mut next = if b.peek(1) == 1 {
            let neg = b.get(2) & 1 == 1;
            Some((0, if neg { -1 } else { 1 }))
        } else {
            Self::coef(b, t)?
        };
        let mut last = 0;
        while let Some((run, level)) = next {
            n += run;
            let z = *ZIGZAG.get(n)? as usize;
            out[z] = dequant(2 * level.abs() + 1, quant * self.inter[z] as i32, level < 0);
            last = n;
            n += 1;
            next = Self::coef(b, t)?;
        }
        Some(last == 0)
    }

    /// Copy a macroblock from the reference pictures.
    fn predict(&self, out: &mut Frame, at: usize, kind: u16, mv: &[[i32; 2]; 2], fref: Option<&Frame>, bref: Option<&Frame>) {
        let (mx, my) = (at % self.mbw, at / self.mbw);
        let stride = out.stride;
        let mut second = false;
        for (bit, v, from) in [(FORWARD, mv[0], fref), (BACKWARD, mv[1], bref)] {
            let (true, Some(from)) = (kind & bit != 0, from) else { continue };
            let half = [v[0] / 2, v[1] / 2];
            copy::<16>(&mut out.y, &from.y, stride, mx * 16, my * 16, v, second);
            copy::<8>(&mut out.u, &from.u, stride / 2, mx * 8, my * 8, half, second);
            copy::<8>(&mut out.v, &from.v, stride / 2, mx * 8, my * 8, half, second);
            second = true;
        }
    }
}

#[inline(always)]
fn dequant(level2: i32, scale: i32, neg: bool) -> i32 {
    let v = (level2 * scale) >> 4;
    // Made odd, towards zero.
    let v = if v == 0 { 0 } else { (v - 1) | 1 };
    if neg { -v.min(2048) } else { v.min(2047) }
}

/// Copy an N x N square displaced by `v` half pixels; `mix` averages it with
/// what is there (the second of two predictions).
#[inline(always)]
fn copy<const N: usize>(dst: &mut [u8], src: &[u8], stride: usize, x: usize, y: usize, v: [i32; 2], mix: bool) {
    let rows = src.len() / stride;
    let (hx, hy) = ((v[0] & 1) as usize, (v[1] & 1) as usize);
    // Broken data could point outside the picture.
    let sx = (x as i32 + (v[0] >> 1)).clamp(0, (stride - N - hx) as i32) as usize;
    let sy = (y as i32 + (v[1] >> 1)).clamp(0, (rows - N - hy) as i32) as usize;
    let mut row = [0u8; N];
    for j in 0..N {
        let a = &src[(sy + j) * stride + sx..][..N + hx];
        let b = &src[(sy + j + hy) * stride + sx..][..N + hx];
        match (hx, hy) {
            (0, 0) => row.copy_from_slice(a),
            (0, _) => {
                for i in 0..N {
                    row[i] = ((a[i] as u16 + b[i] as u16 + 1) >> 1) as u8;
                }
            }
            (_, 0) => {
                let (l, r) = (&a[..N], &a[1..][..N]);
                for i in 0..N {
                    row[i] = ((l[i] as u16 + r[i] as u16 + 1) >> 1) as u8;
                }
            }
            _ => {
                let (l, r, m, o) = (&a[..N], &a[1..][..N], &b[..N], &b[1..][..N]);
                for i in 0..N {
                    row[i] = ((l[i] as u16 + r[i] as u16 + m[i] as u16 + o[i] as u16 + 2) >> 2) as u8;
                }
            }
        }
        let d = &mut dst[(y + j) * stride + x..][..N];
        if mix {
            for i in 0..N {
                d[i] = ((d[i] as u16 + row[i] as u16 + 1) >> 1) as u8;
            }
        } else {
            d.copy_from_slice(&row);
        }
    }
}

/// Transform a block and write it (or add it) to the plane; the block is
/// cleared for the next one.
fn put(b: &mut [i32; 64], only_dc: bool, plane: &mut [u8], stride: usize, off: usize, add: bool) {
    if only_dc {
        let v = (b[0] + 4) >> 3;
        b[0] = 0;
        for j in 0..8 {
            for p in &mut plane[off + j * stride..][..8] {
                *p = (v + if add { *p as i32 } else { 0 }).clamp(0, 255) as u8;
            }
        }
        return;
    }
    idct(b);
    for j in 0..8 {
        let row = &mut plane[off + j * stride..][..8];
        let s = &b[j * 8..][..8];
        if add {
            for i in 0..8 {
                row[i] = (row[i] as i32 + s[i]).clamp(0, 255) as u8;
            }
        } else {
            for i in 0..8 {
                row[i] = s[i].clamp(0, 255) as u8;
            }
        }
    }
    b.fill(0);
}

/// Inverse DCT in integers: rows, then columns, by the even/odd split.
/// The constants are 2048 * sqrt(2) * cos(k * pi / 16).
fn idct(b: &mut [i32; 64]) {
    const W: [i32; 8] = [2048, 2841, 2676, 2408, 2048, 1609, 1108, 565];
    #[inline(always)]
    fn line(s: [i32; 8], round: i32, shift: u32) -> [i32; 8] {
        let (a, c) = ((s[0] + s[4]) * W[0] + round, (s[0] - s[4]) * W[0] + round);
        let (d, e) = (s[2] * W[2] + s[6] * W[6], s[2] * W[6] - s[6] * W[2]);
        let even = [a + d, c + e, c - e, a - d];
        let odd = [
            s[1] * W[1] + s[3] * W[3] + s[5] * W[5] + s[7] * W[7],
            s[1] * W[3] - s[3] * W[7] - s[5] * W[1] - s[7] * W[5],
            s[1] * W[5] - s[3] * W[1] + s[5] * W[7] + s[7] * W[3],
            s[1] * W[7] - s[3] * W[5] + s[5] * W[3] - s[7] * W[1],
        ];
        std::array::from_fn(|i| if i < 4 { (even[i] + odd[i]) >> shift } else { (even[7 - i] - odd[7 - i]) >> shift })
    }
    for r in b.chunks_exact_mut(8) {
        if r[1..].iter().all(|&v| v == 0) {
            r.fill(r[0] << 3);
            continue;
        }
        let s: [i32; 8] = std::array::from_fn(|i| r[i]);
        r.copy_from_slice(&line(s, 128, 8));
    }
    for i in 0..8 {
        let s: [i32; 8] = std::array::from_fn(|j| b[j * 8 + i]);
        for (j, v) in line(s, 1 << 16, 17).into_iter().enumerate() {
            b[j * 8 + i] = v;
        }
    }
}
