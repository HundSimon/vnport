// SPDX-License-Identifier: GPL-3.0-or-later
//! Reader for the flat game.pak container written by tools/pack.py.

use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};

pub trait Source: Read + Seek {}
impl<T: Read + Seek> Source for T {}

pub struct Pak {
    src: Box<dyn Source>,
    index: HashMap<String, (u64, u64)>,
}

fn rd_u16(r: &mut dyn Read) -> io::Result<u16> {
    let mut b = [0u8; 2];
    r.read_exact(&mut b)?;
    Ok(u16::from_le_bytes(b))
}
fn rd_u32(r: &mut dyn Read) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}
fn rd_u64(r: &mut dyn Read) -> io::Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

/// Normalize a resource name the way the pack tool does.
pub fn norm(name: &str) -> String {
    name.replace('\\', "/").to_lowercase()
}

impl Pak {
    pub fn open(mut src: Box<dyn Source>) -> io::Result<Pak> {
        src.seek(SeekFrom::Start(0))?;
        let mut magic = [0u8; 4];
        src.read_exact(&mut magic)?;
        if &magic != b"LMPK" {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a game pack"));
        }
        let _ver = rd_u32(&mut src)?;
        let count = rd_u32(&mut src)?;
        // Read the whole index in one go: on Android assets every read is a call.
        let mut index = HashMap::with_capacity(count as usize);
        let mut hdr = Vec::new();
        {
            let pos = src.stream_position()?;
            let mut first = vec![0u8; 1 << 20];
            let n = src.read(&mut first)?;
            first.truncate(n);
            hdr.extend_from_slice(&first);
            src.seek(SeekFrom::Start(pos))?;
        }
        let mut cur = io::Cursor::new(hdr);
        let mut need_slow = false;
        for _ in 0..count {
            let r: io::Result<()> = (|| {
                let n = rd_u16(&mut cur)? as usize;
                let mut name = vec![0u8; n];
                cur.read_exact(&mut name)?;
                let off = rd_u64(&mut cur)?;
                let len = rd_u64(&mut cur)?;
                index.insert(String::from_utf8_lossy(&name).into_owned(), (off, len));
                Ok(())
            })();
            if r.is_err() {
                need_slow = true;
                break;
            }
        }
        if need_slow {
            index.clear();
            src.seek(SeekFrom::Start(12))?;
            for _ in 0..count {
                let n = rd_u16(&mut src)? as usize;
                let mut name = vec![0u8; n];
                src.read_exact(&mut name)?;
                let off = rd_u64(&mut src)?;
                let len = rd_u64(&mut src)?;
                index.insert(String::from_utf8_lossy(&name).into_owned(), (off, len));
            }
        }
        Ok(Pak { src, index })
    }

    pub fn open_file(path: &str) -> io::Result<Pak> {
        let f = std::fs::File::open(path)?;
        Pak::open(Box::new(io::BufReader::new(f)))
    }

    pub fn contains(&self, name: &str) -> bool {
        self.index.contains_key(name)
    }

    pub fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        let (off, len) = *self.index.get(name)?;
        let mut buf = vec![0u8; len as usize];
        self.src.seek(SeekFrom::Start(off)).ok()?;
        self.src.read_exact(&mut buf).ok()?;
        Some(buf)
    }

    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.index.keys()
    }
}
