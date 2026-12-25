// SPDX-License-Identifier: GPL-3.0-or-later
//! Gets pictures and characters ready on another thread before the story
//! shows them.

use std::collections::HashSet;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use vnhost::image::{decode_png, Pixels};
use vnpak::Pak;
use vnspine::Rig;

enum Job {
    Picture(String, Vec<u8>),
    Rig(String, Vec<u8>, Vec<u8>),
}

pub enum Made {
    Picture(String, Option<Pixels>),
    Rig(String, Option<Arc<Rig>>),
}

/// Pictures are large once unpacked, so only a few wait at a time.
const MOST: usize = 2;

pub struct Ahead {
    jobs: Sender<Job>,
    made: Receiver<Made>,
    /// What was asked for and has not come.
    open: HashSet<String>,
}

pub fn read_rig(json: &[u8], atlas: &[u8], file: &str) -> Option<Arc<Rig>> {
    Rig::read(json, &String::from_utf8_lossy(atlas)).map_err(|e| vnhost::log(&format!("no character {file}: {e}"))).ok().map(Arc::new)
}

impl Ahead {
    pub fn new() -> Ahead {
        let (jobs, todo) = channel::<Job>();
        let (done, made) = channel();
        std::thread::spawn(move || {
            for j in todo {
                let m = match j {
                    Job::Picture(name, data) => Made::Picture(name, decode_png(&data)),
                    Job::Rig(file, json, atlas) => {
                        let r = read_rig(&json, &atlas, &file);
                        Made::Rig(file, r)
                    }
                };
                if done.send(m).is_err() {
                    break;
                }
            }
        });
        Ahead { jobs, made, open: HashSet::new() }
    }

    pub fn full(&self) -> bool {
        self.open.len() >= MOST
    }

    pub fn picture(&mut self, pak: &mut Pak, name: &str) {
        if !self.full() && !self.open.contains(name) {
            if let Some(data) = pak.read(name) {
                self.open.insert(name.to_string());
                let _ = self.jobs.send(Job::Picture(name.to_string(), data));
            }
        }
    }

    pub fn rig(&mut self, pak: &mut Pak, file: &str) {
        if !self.full() && !self.open.contains(file) {
            if let (Some(json), Some(atlas)) = (pak.read(&format!("spine/{file}.json")), pak.read(&format!("spine/{file}.atlas"))) {
                self.open.insert(file.to_string());
                let _ = self.jobs.send(Job::Rig(file.to_string(), json, atlas));
            }
        }
    }

    /// The next thing that is ready.
    pub fn take(&mut self) -> Option<Made> {
        let m = self.made.try_recv().ok()?;
        let (Made::Picture(name, _) | Made::Rig(name, _)) = &m;
        self.open.remove(name);
        Some(m)
    }
}
