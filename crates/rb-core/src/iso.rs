//! Reads the file tree of ISO 9660 and UDF disc images.

use crate::util::{read_exact_at, u16le, u32le, u64le};
use anyhow::{Result, bail};
use std::fs::File;
use std::sync::Arc;

const SECTOR: u64 = 2048;

#[derive(Clone, Debug)]
pub enum Data {
    /// Byte ranges in the source file.
    Extents(Vec<(u64, u64)>),
    Inline(Arc<Vec<u8>>),
}

#[derive(Clone, Debug)]
pub struct Entry {
    /// Slash-separated path without a leading slash.
    pub path: String,
    pub dir: bool,
    pub size: u64,
    pub data: Data,
}

#[derive(Clone, Debug)]
pub struct Tree {
    pub label: String,
    pub entries: Vec<Entry>,
}

impl Tree {
    pub fn find(&self, path: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.path.eq_ignore_ascii_case(path))
    }
}

/// Reads from a byte range made of several extents.
#[derive(Clone)]
pub struct Reader {
    pub file: Arc<File>,
    pub data: Data,
    pub size: u64,
}

impl Reader {
    pub fn new(file: Arc<File>, e: &Entry) -> Reader {
        Reader { file, data: e.data.clone(), size: e.size }
    }

    pub fn read(&self, mut off: u64, mut buf: &mut [u8]) -> Result<()> {
        if off + buf.len() as u64 > self.size {
            bail!("Read past the end of a file inside the image");
        }
        match &self.data {
            Data::Inline(v) => buf.copy_from_slice(&v[off as usize..off as usize + buf.len()]),
            Data::Extents(ex) => {
                for &(start, len) in ex {
                    if buf.is_empty() {
                        break;
                    }
                    if off >= len {
                        off -= len;
                        continue;
                    }
                    let n = ((len - off) as usize).min(buf.len());
                    let (a, b) = buf.split_at_mut(n);
                    read_exact_at(&self.file, a, start + off)?;
                    buf = b;
                    off = 0;
                }
                if !buf.is_empty() {
                    bail!("A file inside the image is truncated");
                }
            }
        }
        Ok(())
    }

    pub fn bytes(&self, off: u64, len: usize) -> Result<Vec<u8>> {
        let mut v = vec![0; len];
        self.read(off, &mut v)?;
        Ok(v)
    }
}

fn sector(f: &File, n: u64) -> Result<Vec<u8>> {
    let mut b = vec![0; SECTOR as usize];
    read_exact_at(f, &mut b, n * SECTOR)?;
    Ok(b)
}

pub fn is_iso(f: &File) -> bool {
    sector(f, 16).is_ok_and(|s| matches!(&s[1..6], b"CD001" | b"BEA01" | b"NSR02" | b"NSR03"))
}

pub fn read(f: &File) -> Result<Tree> {
    if let Ok(t) = udf(f) {
        if !t.entries.is_empty() {
            return Ok(t);
        }
    }
    iso9660(f)
}

fn iso9660(f: &File) -> Result<Tree> {
    let mut primary = None;
    let mut joliet = None;
    for i in 16..64 {
        let s = sector(f, i)?;
        if &s[1..6] != b"CD001" || s[0] == 255 {
            break;
        }
        match s[0] {
            1 => primary = Some(s),
            2 if s[88] == b'%' && s[89] == b'/' && matches!(s[90], b'@' | b'C' | b'E') => joliet = Some(s),
            _ => {}
        }
    }
    let Some(p) = primary else { bail!("Not an ISO 9660 image") };
    let label = String::from_utf8_lossy(&p[40..72]).trim().to_string();
    let root = &p[156..190];
    let rock = has_rock_ridge(f, u32le(root, 2) as u64);
    let (vd, wide) = match (&joliet, rock) {
        (Some(j), false) => (j, true),
        _ => (&p, false),
    };
    let r = &vd[156..190];
    let mut entries = vec![];
    walk_iso(f, u32le(r, 2) as u64, u32le(r, 10) as u64, "", wide, rock, 0, &mut entries)?;
    Ok(Tree { label, entries })
}

fn has_rock_ridge(f: &File, lba: u64) -> bool {
    let Ok(s) = sector(f, lba) else { return false };
    s.len() > 40 && s[0] > 40 && &s[34..36] == b"SP"
}

fn rock_name(mut su: Vec<u8>, f: &File) -> (Option<String>, bool) {
    let mut name = Vec::new();
    let mut link = false;
    let mut hops = 0;
    loop {
        let mut i = 0;
        let mut next = None;
        while i + 4 <= su.len() {
            let len = su[i + 2] as usize;
            if len < 4 || i + len > su.len() {
                break;
            }
            let e = &su[i..i + len];
            match &e[0..2] {
                b"NM" if len > 5 && e[4] & 6 == 0 => name.extend_from_slice(&e[5..]),
                b"SL" => link = true,
                b"CE" if len >= 28 => next = Some((u32le(e, 4) as u64 * SECTOR + u32le(e, 12) as u64, u32le(e, 20) as usize)),
                b"ST" => break,
                _ => {}
            }
            i += len;
        }
        match next {
            Some((off, len)) if hops < 8 && len <= 4096 => {
                hops += 1;
                su = vec![0; len];
                if read_exact_at(f, &mut su, off).is_err() {
                    break;
                }
            }
            _ => break,
        }
    }
    ((!name.is_empty()).then(|| String::from_utf8_lossy(&name).into_owned()), link)
}

#[allow(clippy::too_many_arguments)]
fn walk_iso(f: &File, lba: u64, size: u64, prefix: &str, wide: bool, rock: bool, depth: u32, out: &mut Vec<Entry>) -> Result<()> {
    if depth > 64 || size > 64 << 20 {
        bail!("The ISO directory tree is invalid");
    }
    let mut buf = vec![0; size as usize];
    read_exact_at(f, &mut buf, lba * SECTOR)?;
    let mut i = 0;
    let mut pending: Option<Entry> = None;
    while i < buf.len() {
        let len = buf[i] as usize;
        if len == 0 {
            i = (i / 2048 + 1) * 2048;
            continue;
        }
        if len < 34 || i + len > buf.len() {
            break;
        }
        let r = &buf[i..i + len];
        i += len;
        let nl = r[32] as usize;
        if 33 + nl > len {
            break;
        }
        let raw = &r[33..33 + nl];
        if nl == 1 && raw[0] <= 1 {
            continue;
        }
        let mut name = if wide {
            let u: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
            String::from_utf16_lossy(&u)
        } else {
            String::from_utf8_lossy(raw).into_owned()
        };
        if let Some(p) = name.rfind(';') {
            name.truncate(p);
        }
        if name.ends_with('.') {
            name.pop();
        }
        if rock {
            let start = 33 + nl + (1 - nl % 2);
            if start < len {
                let (n, link) = rock_name(r[start..].to_vec(), f);
                if link {
                    continue;
                }
                if let Some(n) = n {
                    name = n;
                }
            }
        }
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            continue;
        }
        let ext = u32le(r, 2) as u64;
        let sz = u32le(r, 10) as u64;
        let flags = r[25];
        let path = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
        if flags & 2 != 0 {
            out.push(Entry { path: path.clone(), dir: true, size: 0, data: Data::Extents(vec![]) });
            walk_iso(f, ext, sz, &path, wide, rock, depth + 1, out)?;
            continue;
        }
        let mut e = pending.take().unwrap_or(Entry { path, dir: false, size: 0, data: Data::Extents(vec![]) });
        e.size += sz;
        if let Data::Extents(v) = &mut e.data {
            v.push((ext * SECTOR, sz));
        }
        if flags & 0x80 != 0 {
            pending = Some(e);
        } else {
            out.push(e);
        }
    }
    Ok(())
}

fn dstring(b: &[u8]) -> String {
    let Some((&kind, rest)) = b.split_first() else { return String::new() };
    match kind {
        8 => rest.iter().map(|&c| c as char).collect(),
        16 => {
            let u: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
            String::from_utf16_lossy(&u)
        }
        _ => String::new(),
    }
}

fn fixed_dstring(b: &[u8]) -> String {
    let n = *b.last().unwrap_or(&0) as usize;
    if n == 0 || n >= b.len() { String::new() } else { dstring(&b[..n]).trim().to_string() }
}

struct Udf<'a> {
    f: &'a File,
    part: u64,
}

fn udf(f: &File) -> Result<Tree> {
    let anchor = sector(f, 256)?;
    if u16le(&anchor, 0) != 2 {
        bail!("No UDF anchor");
    }
    let vlen = u32le(&anchor, 16) as u64;
    let vloc = u32le(&anchor, 20) as u64;
    let mut part = None;
    let mut lvd = None;
    let mut label = String::new();
    for i in 0..(vlen / SECTOR).min(64) {
        let s = sector(f, vloc + i)?;
        match u16le(&s, 0) {
            1 => label = fixed_dstring(&s[24..56]),
            5 => part = Some(u32le(&s, 188) as u64),
            6 => lvd = Some(s),
            8 => break,
            _ => {}
        }
    }
    let (Some(part), Some(lvd)) = (part, lvd) else { bail!("Incomplete UDF descriptors") };
    if u32le(&lvd, 212) != 2048 || lvd[440] != 1 {
        bail!("Unsupported UDF layout");
    }
    let l = fixed_dstring(&lvd[84..212]);
    if !l.is_empty() {
        label = l;
    }
    let u = Udf { f, part };
    let fsd = sector(f, part + u32le(&lvd, 252) as u64)?;
    if u16le(&fsd, 0) != 256 {
        bail!("Missing UDF file set");
    }
    let mut entries = vec![];
    u.walk(u32le(&fsd, 404) as u64, "", 0, &mut entries)?;
    Ok(Tree { label, entries })
}

impl Udf<'_> {
    fn entry(&self, lba: u64) -> Result<(bool, u64, Data)> {
        let s = sector(self.f, self.part + lba)?;
        let (ea_at, ad_at) = match u16le(&s, 0) {
            261 => (168, 176),
            266 => (208, 216),
            _ => bail!("Invalid UDF file entry"),
        };
        let dir = s[27] == 4;
        let kind = u16le(&s, 34) & 7;
        let size = u64le(&s, 56);
        let ea = u32le(&s, ea_at) as usize;
        let ad = u32le(&s, ea_at + 4) as usize;
        let start = ad_at + ea;
        if start + ad > s.len() {
            bail!("Invalid UDF allocation descriptors");
        }
        let ads = s[start..start + ad].to_vec();
        if kind == 3 {
            let mut v = ads;
            v.truncate(size as usize);
            return Ok((dir, size, Data::Inline(Arc::new(v))));
        }
        let step = match kind {
            0 => 8,
            1 => 16,
            _ => bail!("Unsupported UDF allocation type"),
        };
        let mut ex = vec![];
        let mut cur = ads;
        let mut hops = 0;
        'outer: loop {
            for a in cur.chunks_exact(step) {
                let raw = u32le(a, 0);
                let len = (raw & 0x3fff_ffff) as u64;
                if len == 0 {
                    break 'outer;
                }
                let loc = (self.part + u32le(a, 4) as u64) * SECTOR;
                match raw >> 30 {
                    0 => ex.push((loc, len)),
                    3 => {
                        hops += 1;
                        if hops > 1024 {
                            bail!("Invalid UDF extent chain");
                        }
                        let mut b = vec![0; len.min(1 << 20) as usize];
                        read_exact_at(self.f, &mut b, loc)?;
                        if b.len() < 24 || u16le(&b, 0) != 258 {
                            bail!("Invalid UDF extent descriptor");
                        }
                        let n = (u32le(&b, 20) as usize).min(b.len() - 24);
                        cur = b[24..24 + n].to_vec();
                        continue 'outer;
                    }
                    _ => bail!("Sparse UDF files are not supported"),
                }
            }
            break;
        }
        Ok((dir, size, Data::Extents(ex)))
    }

    fn walk(&self, lba: u64, prefix: &str, depth: u32, out: &mut Vec<Entry>) -> Result<()> {
        if depth > 64 {
            bail!("The UDF directory tree is too deep");
        }
        let (_, size, data) = self.entry(lba)?;
        if size > 64 << 20 {
            bail!("UDF directory is too large");
        }
        let buf = match data {
            Data::Inline(v) => (*v).clone(),
            Data::Extents(ex) => {
                let mut b = vec![0; size as usize];
                let mut o = 0usize;
                for (s, l) in ex {
                    let n = (l as usize).min(b.len() - o);
                    read_exact_at(self.f, &mut b[o..o + n], s)?;
                    o += n;
                }
                b
            }
        };
        let mut i = 0;
        while i + 38 <= buf.len() {
            let r = &buf[i..];
            if u16le(r, 0) != 257 {
                break;
            }
            let chars = r[18];
            let nl = r[19] as usize;
            let child = u32le(r, 24) as u64;
            let iu = u16le(r, 36) as usize;
            let total = (38 + iu + nl + 3) & !3;
            if i + 38 + iu + nl > buf.len() {
                break;
            }
            i += total;
            if chars & 0x0c != 0 || nl == 0 {
                continue;
            }
            let name = dstring(&r[38 + iu..38 + iu + nl]);
            if name.is_empty() || name.contains('/') || name == "." || name == ".." {
                continue;
            }
            let path = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            let (dir, size, data) = self.entry(child)?;
            if dir {
                out.push(Entry { path: path.clone(), dir: true, size: 0, data: Data::Extents(vec![]) });
                self.walk(child, &path, depth + 1, out)?;
            } else {
                out.push(Entry { path, dir: false, size, data });
            }
        }
        Ok(())
    }
}
