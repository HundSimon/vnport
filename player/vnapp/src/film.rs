// SPDX-License-Identifier: GPL-3.0-or-later
//! Videos on the stage: "vid/<name>" is an MPEG-1 stream (.m1v), its sound
//! (.ogg, if any) and a small .json with its size and speed.
//!
//! A thread per video reads and decodes; the main loop shows the picture that
//! is due and starts the sound with the first one.

use crate::audio;
use crate::mpeg1::{Decoder, Frame, Step};
use sdl2::pixels::PixelFormatEnum;
use sdl2::render::{Texture, TextureCreator};
use sdl2::video::WindowContext;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::sync::Arc;
use utcore::engine::Res;

pub type Opener = Arc<dyn Fn() -> Option<lmcore::Pak> + Send + Sync>;

struct Shot {
    /// Its number since the start, counting through repeats.
    at: u64,
    frame: Arc<Frame>,
    /// The first picture of a round.
    first: bool,
}

struct Film {
    rx: Receiver<Shot>,
    due: Arc<AtomicU64>,
    ahead: Option<Shot>,
    fps: f64,
    clock: f64,
    started: bool,
    tex: Option<(Texture, u32, u32)>,
    size: (u32, u32),
    sound: Option<Arc<Vec<u8>>>,
}

pub struct Films {
    open: Opener,
    playing: HashMap<String, Film>,
}

impl Films {
    pub fn new(open: Opener) -> Films {
        Films { open, playing: HashMap::new() }
    }

    /// Start, advance and stop videos to match what is on the stage: (key, plays once).
    pub fn update(&mut self, on_stage: &[(String, bool)], dt: f32, volume: f32, res: &mut dyn Res, tc: &TextureCreator<WindowContext>, mixer: &audio::Shared) {
        self.playing.retain(|k, f| {
            let stay = on_stage.iter().any(|(s, _)| s == k);
            if !stay {
                audio::stop(mixer, k, 0);
                if let Some((t, _, _)) = f.tex.take() {
                    unsafe { t.destroy() };
                }
            }
            stay
        });
        for (key, once) in on_stage {
            if !self.playing.contains_key(key) {
                if let Some(f) = self.start(key, *once, res) {
                    self.playing.insert(key.clone(), f);
                }
            }
        }
        for (key, f) in &mut self.playing {
            f.step(key, dt, volume, tc, mixer);
        }
    }

    fn start(&self, key: &str, once: bool, res: &mut dyn Res) -> Option<Film> {
        let info: serde_json::Value = serde_json::from_slice(&res.read(&format!("{key}.json"))?).ok()?;
        let (tx, rx) = sync_channel::<Shot>(4);
        let due = Arc::new(AtomicU64::new(0));
        let (open, target, name) = (self.open.clone(), due.clone(), format!("{key}.m1v"));
        std::thread::Builder::new()
            .name("video".into())
            .spawn(move || {
                let Some(data) = open().and_then(|mut p| p.read(&name)) else { return };
                let mut dec = Decoder::new();
                let mut at = 0u64;
                loop {
                    let begin = at;
                    let mut first = true;
                    loop {
                        // Behind by more than what is queued: leave pictures out.
                        let hurry = !first && target.load(Ordering::Relaxed) > at + 1;
                        match dec.next(&data, hurry) {
                            Step::Picture(frame) => {
                                if tx.send(Shot { at, frame, first }).is_err() {
                                    return;
                                }
                                first = false;
                                at += 1;
                            }
                            Step::Skipped => at += 1,
                            Step::End => break,
                        }
                    }
                    if once || at == begin {
                        return;
                    }
                    dec.rewind();
                }
            })
            .ok()?;
        let n = |k: &str, d: u32| info[k].as_u64().map_or(d, |v| v as u32);
        Some(Film {
            rx,
            due,
            ahead: None,
            fps: info["fps"].as_f64().unwrap_or(30.0),
            clock: 0.0,
            started: false,
            tex: None,
            size: (n("coded_width", 1280), n("coded_height", 720)),
            sound: res.read(&format!("{key}.ogg")).map(Arc::new),
        })
    }

    pub fn texture(&mut self, key: &str) -> Option<&mut Texture> {
        self.playing.get_mut(key)?.tex.as_mut().map(|t| &mut t.0)
    }
}

impl Film {
    fn step(&mut self, key: &str, dt: f32, volume: f32, tc: &TextureCreator<WindowContext>, mixer: &audio::Shared) {
        // The clock starts with the first picture.
        if self.started {
            self.clock += dt as f64;
        }
        let now = (self.clock * self.fps) as u64;
        self.due.store(now, Ordering::Relaxed);
        let mut show = None;
        loop {
            if self.ahead.is_none() {
                self.ahead = match self.rx.try_recv() {
                    Ok(s) => Some(s),
                    Err(TryRecvError::Empty | TryRecvError::Disconnected) => None,
                };
            }
            match self.ahead.take_if(|s| s.at <= now) {
                Some(s) => {
                    self.started = true;
                    if s.first {
                        if let Some(d) = &self.sound {
                            audio::play(mixer, key, d.clone(), volume, 0.0, false, 0);
                        }
                    }
                    show = Some(s.frame);
                }
                None => break,
            }
        }
        audio::set_volume(mixer, key, volume);
        let Some(f) = show else { return };
        if self.tex.is_none() {
            let (w, h) = self.size;
            let Ok(t) = tc.create_texture_streaming(PixelFormatEnum::IYUV, w, h) else { return };
            self.tex = Some((t, w, h));
        }
        if let Some((t, w, h)) = &mut self.tex {
            // The planes may be larger than the picture (whole macroblocks).
            if f.stride >= *w as usize && f.y.len() / f.stride >= *h as usize {
                let _ = t.update_yuv(None, &f.y, f.stride, &f.u, f.stride / 2, &f.v, f.stride / 2);
            }
        }
    }
}
