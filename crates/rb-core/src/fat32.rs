//! Builds a complete FAT32 drive in one sequential pass.

use crate::iso::Reader;
use crate::util::{put16, put32, put64};
use crate::wim::Piece;
use anyhow::{Result, bail};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

pub const MAX_FILE: u64 = u32::MAX as u64;

#[derive(Clone)]
pub enum Content {
    File(Reader),
    Bytes(Arc<Vec<u8>>),
    Split(Reader, Arc<Vec<Piece>>),
}

#[derive(Clone)]
pub struct Item {
    pub path: String,
    pub size: u64,
    pub content: Option<Content>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Scheme {
    Gpt,
    Mbr,
}

/// One contiguous range of the output drive.
#[derive(Clone)]
pub struct Segment {
    pub off: u64,
    pub len: u64,
    pub src: Src,
}

#[derive(Clone)]
pub enum Src {
    Zero,
    Bytes(Arc<Vec<u8>>, u64),
    File(Reader, u64),
}

impl Segment {
    pub fn read(&self, at: u64, buf: &mut [u8]) -> Result<()> {
        match &self.src {
            Src::Zero => buf.fill(0),
            Src::Bytes(v, o) => {
                let s = (o + at) as usize;
                buf.copy_from_slice(&v[s..s + buf.len()]);
            }
            Src::File(r, o) => r.read(o + at, buf)?,
        }
        Ok(())
    }
}

#[derive(Default)]
struct Dir {
    dirs: BTreeMap<String, Dir>,
    files: Vec<(String, Item)>,
}

impl Dir {
    fn insert(&mut self, item: Item) {
        let parts: Vec<&str> = item.path.split('/').filter(|p| !p.is_empty()).collect();
        let Some((last, parents)) = parts.split_last() else { return };
        let mut d = self;
        for p in parents {
            let key = d.dirs.keys().find(|k| k.eq_ignore_ascii_case(p)).cloned().unwrap_or_else(|| p.to_string());
            d = d.dirs.entry(key).or_default();
        }
        if item.content.is_none() {
            if !d.dirs.keys().any(|k| k.eq_ignore_ascii_case(last)) {
                d.dirs.insert(last.to_string(), Dir::default());
            }
        } else {
            let name = last.to_string();
            d.files.retain(|(n, _)| !n.eq_ignore_ascii_case(&name));
            d.files.push((name, item));
        }
    }
}

pub fn clean_label(s: &str) -> String {
    let l: String = s.to_uppercase().chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == ' ' { c } else { '_' }).take(11).collect();
    let l = l.trim().to_string();
    if l.is_empty() { "RUSTYBOOT".into() } else { l }
}

fn short_char(c: char) -> Option<u8> {
    let c = c.to_ascii_uppercase();
    if c.is_ascii_alphanumeric() || "!#$%&'()-@^_`{}~".contains(c) { Some(c as u8) } else { None }
}

/// Returns the 8.3 name and whether a long-name entry is needed.
fn short_name(name: &str, used: &mut HashSet<[u8; 11]>) -> ([u8; 11], bool) {
    let (base, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i + 1..]),
        _ => (name, ""),
    };
    let conv = |s: &str| -> Vec<u8> { s.chars().filter(|c| *c != ' ' && *c != '.').map(|c| short_char(c).unwrap_or(b'_')).collect() };
    let b = conv(base);
    let e = conv(ext);
    let exact = !base.is_empty() && base.len() <= 8 && ext.len() <= 3 && base.chars().chain(ext.chars()).all(|c| short_char(c).is_some() && !c.is_ascii_lowercase());
    let mut out = [b' '; 11];
    for (i, c) in e.iter().take(3).enumerate() {
        out[8 + i] = *c;
    }
    if exact {
        out[..b.len()].copy_from_slice(&b);
        if used.insert(out) {
            return (out, false);
        }
    }
    for n in 1.. {
        let tail = format!("~{n}");
        let keep = b.len().min(8 - tail.len());
        out[..8].fill(b' ');
        out[..keep].copy_from_slice(&b[..keep]);
        out[keep..keep + tail.len()].copy_from_slice(tail.as_bytes());
        if used.insert(out) {
            return (out, true);
        }
    }
    unreachable!()
}

fn entry_count(name: &str) -> usize {
    1 + name.encode_utf16().count().div_ceil(13)
}

fn push_entry(buf: &mut Vec<u8>, name: &str, used: &mut HashSet<[u8; 11]>, attr: u8, cluster: u32, size: u32) {
    let (short, long) = short_name(name, used);
    if long {
        let sum = short.iter().fold(0u8, |s, &c| s.rotate_right(1).wrapping_add(c));
        let mut u: Vec<u16> = name.encode_utf16().collect();
        let n = u.len().div_ceil(13);
        if u.len() % 13 != 0 {
            u.push(0);
            u.resize(n * 13, 0xffff);
        }
        const POS: [usize; 13] = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
        for i in (0..n).rev() {
            let mut e = [0u8; 32];
            e[0] = (i + 1) as u8 | if i == n - 1 { 0x40 } else { 0 };
            e[11] = 0x0f;
            e[13] = sum;
            for (k, p) in POS.iter().enumerate() {
                put16(&mut e, *p, u[i * 13 + k]);
            }
            buf.extend_from_slice(&e);
        }
    }
    buf.extend_from_slice(&raw_entry(&short, attr, cluster, size));
}

fn raw_entry(name: &[u8; 11], attr: u8, cluster: u32, size: u32) -> [u8; 32] {
    let mut e = [0u8; 32];
    e[..11].copy_from_slice(name);
    e[11] = attr;
    let date: u16 = (46 << 9) | (1 << 5) | 1;
    put16(&mut e, 16, date);
    put16(&mut e, 18, date);
    put16(&mut e, 20, (cluster >> 16) as u16);
    put16(&mut e, 24, date);
    put16(&mut e, 26, cluster as u16);
    put32(&mut e, 28, size);
    e
}

struct Builder {
    cluster: u64,
    data: u64,
    next: u32,
    fat: Vec<u32>,
    limit: u32,
    segs: Vec<Segment>,
}

impl Builder {
    fn alloc(&mut self, bytes: u64) -> Result<u32> {
        if bytes == 0 {
            return Ok(0);
        }
        let n = bytes.div_ceil(self.cluster);
        let start = self.next;
        if start as u64 + n > self.limit as u64 {
            bail!("The files do not fit on this drive");
        }
        for i in 0..n as u32 {
            self.fat.push(if i + 1 == n as u32 { 0x0fff_ffff } else { start + i + 1 });
        }
        self.next += n as u32;
        Ok(start)
    }

    fn at(&self, c: u32) -> u64 {
        self.data + (c as u64 - 2) * self.cluster
    }

    fn pad(&mut self, c: u32, len: u64) {
        let full = len.div_ceil(self.cluster) * self.cluster;
        if full > len {
            self.segs.push(Segment { off: self.at(c) + len, len: full - len, src: Src::Zero });
        }
    }

    fn dir(&mut self, d: &Dir, parent: Option<u32>, label: Option<&[u8; 11]>) -> Result<u32> {
        let count = 2 + d.dirs.keys().map(|n| entry_count(n)).sum::<usize>() + d.files.iter().map(|(n, _)| entry_count(n)).sum::<usize>();
        let bytes = (count * 32) as u64;
        let me = self.alloc(bytes)?;
        let mut buf = Vec::with_capacity(bytes as usize);
        if let Some(p) = parent {
            buf.extend_from_slice(&raw_entry(b".          ", 0x10, me, 0));
            buf.extend_from_slice(&raw_entry(b"..         ", 0x10, p, 0));
        } else if let Some(l) = label {
            buf.extend_from_slice(&raw_entry(l, 0x08, 0, 0));
        }
        let mut used = HashSet::new();
        let mut children = vec![];
        // Reserve space for this directory's entries now; fill them in after children are placed.
        let slot = self.segs.len();
        self.segs.push(Segment { off: self.at(me), len: 0, src: Src::Zero });
        self.pad(me, bytes);
        for (name, child) in &d.dirs {
            let c = self.dir(child, Some(if parent.is_none() { 0 } else { me }), None)?;
            children.push((name, c));
        }
        for (name, c) in children {
            push_entry(&mut buf, name, &mut used, 0x10, c, 0);
        }
        for (name, item) in &d.files {
            if item.size > MAX_FILE {
                bail!("{} is larger than 4 GB and cannot go on a FAT32 drive", item.path);
            }
            let c = self.alloc(item.size)?;
            push_entry(&mut buf, name, &mut used, 0x20, c, item.size as u32);
            if item.size == 0 {
                continue;
            }
            let off = self.at(c);
            match item.content.as_ref().unwrap() {
                Content::File(r) => self.segs.push(Segment { off, len: item.size, src: Src::File(r.clone(), 0) }),
                Content::Bytes(v) => self.segs.push(Segment { off, len: item.size, src: Src::Bytes(v.clone(), 0) }),
                Content::Split(r, pieces) => {
                    let mut o = off;
                    for p in pieces.iter() {
                        let (len, src) = match p {
                            Piece::Bytes(b) => (b.len() as u64, Src::Bytes(Arc::new(b.clone()), 0)),
                            Piece::Copy(s, l) => (*l, Src::File(r.clone(), *s)),
                        };
                        self.segs.push(Segment { off: o, len, src });
                        o += len;
                    }
                }
            }
            self.pad(c, item.size);
        }
        buf.resize(bytes as usize, 0);
        self.segs[slot] = Segment { off: self.at(me), len: bytes, src: Src::Bytes(Arc::new(buf), 0) };
        Ok(me)
    }
}

fn bytes(off: u64, v: Vec<u8>) -> Segment {
    Segment { off, len: v.len() as u64, src: Src::Bytes(Arc::new(v), 0) }
}

/// Lays out a whole drive with a single FAT32 partition holding `items`.
pub fn build(disk: u64, sector: u64, scheme: Scheme, label: &str, items: Vec<Item>, bootable: bool) -> Result<Vec<Segment>> {
    let mut root = Dir::default();
    for i in items {
        root.insert(i);
    }
    let label = clean_label(label);
    let mut lab = [b' '; 11];
    lab[..label.len()].copy_from_slice(label.as_bytes());

    let start = 1 << 20;
    let tail = 1 << 20;
    if disk < 64 << 20 {
        bail!("The drive is too small for FAT32");
    }
    let mut part = (disk - start - tail) / sector * sector;
    part = part.min(u32::MAX as u64 * sector);
    let sectors = part / sector;

    let mut cluster: u64 = match part {
        0..=0x1000_0000 => 512,
        0x1000_0001..=0x2_0000_0000 => 4096,
        0x2_0000_0001..=0x4_0000_0000 => 8192,
        0x4_0000_0001..=0x8_0000_0000 => 16384,
        _ => 32768,
    }
    .max(sector);
    while part / cluster < 70_000 && cluster > sector {
        cluster /= 2;
    }
    let spc = cluster / sector;
    let reserved = 32u64.max(4096 / sector);
    let fat_sectors = ((sectors - reserved) / spc + 2) * 4;
    let fat_sectors = fat_sectors.div_ceil(sector);
    let clusters = (sectors - reserved - 2 * fat_sectors) / spc;
    if clusters < 65_525 {
        bail!("The drive is too small for FAT32");
    }
    if clusters > 0x0fff_fff0 {
        bail!("The drive is too large for FAT32");
    }

    let data = start + (reserved + 2 * fat_sectors) * sector;
    let mut b = Builder { cluster, data, next: 2, fat: vec![0x0fff_fff8, 0x0fff_ffff], limit: clusters as u32 + 2, segs: vec![] };
    b.dir(&root, None, Some(&lab))?;

    let mut segs = partition_table(disk, sector, scheme, start, part, bootable, &label);

    let mut boot = vec![0u8; (reserved * sector) as usize];
    let s = &mut boot[..sector as usize];
    s[0..3].copy_from_slice(&[0xeb, 0x58, 0x90]);
    s[3..11].copy_from_slice(b"MSWIN4.1");
    put16(s, 11, sector as u16);
    s[13] = spc as u8;
    put16(s, 14, reserved as u16);
    s[16] = 2;
    s[21] = 0xf8;
    put16(s, 24, 63);
    put16(s, 26, 255);
    put32(s, 28, (start / sector) as u32);
    put32(s, 32, sectors as u32);
    put32(s, 36, fat_sectors as u32);
    put32(s, 44, 2);
    put16(s, 48, 1);
    put16(s, 50, 6);
    s[64] = 0x80;
    s[66] = 0x29;
    put32(s, 67, rand::random());
    s[71..82].copy_from_slice(&lab);
    s[82..90].copy_from_slice(b"FAT32   ");
    // Legacy BIOS: hand control back to the firmware.
    s[90..93].copy_from_slice(&[0xcd, 0x18, 0xf4]);
    s[510] = 0x55;
    s[511] = 0xaa;
    let sec = sector as usize;
    let info = &mut boot[sec..2 * sec];
    put32(info, 0, 0x4161_5252);
    put32(info, 484, 0x6141_7272);
    put32(info, 488, b.limit - b.next);
    put32(info, 492, b.next);
    put32(info, 508, 0xaa55_0000);
    boot.copy_within(0..2 * sec, 6 * sec);
    segs.push(bytes(start, boot));

    let fat_len = fat_sectors * sector;
    let mut fat = vec![0u8; fat_len as usize];
    for (i, v) in b.fat.iter().enumerate() {
        put32(&mut fat, i * 4, *v);
    }
    let fat = Arc::new(fat);
    let fat_at = start + reserved * sector;
    segs.push(Segment { off: fat_at, len: fat_len, src: Src::Bytes(fat.clone(), 0) });
    segs.push(Segment { off: fat_at + fat_len, len: fat_len, src: Src::Bytes(fat, 0) });
    segs.extend(b.segs);
    segs.retain(|s| s.len > 0);
    segs.sort_by_key(|s| s.off);
    Ok(segs)
}

fn mbr_entry(m: &mut [u8], active: bool, kind: u8, start: u64, len: u64) {
    let e = &mut m[446..462];
    e[0] = if active { 0x80 } else { 0 };
    e[1..4].copy_from_slice(&[0xfe, 0xff, 0xff]);
    e[4] = kind;
    e[5..8].copy_from_slice(&[0xfe, 0xff, 0xff]);
    put32(e, 8, start.min(u32::MAX as u64) as u32);
    put32(e, 12, len.min(u32::MAX as u64) as u32);
}

fn guid(s: &str) -> [u8; 16] {
    let h: Vec<u8> = s.replace('-', "").as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap()).collect();
    let mut g = [0u8; 16];
    g.copy_from_slice(&h);
    g[0..4].reverse();
    g[4..6].reverse();
    g[6..8].reverse();
    g
}

fn partition_table(disk: u64, sector: u64, scheme: Scheme, start: u64, len: u64, bootable: bool, label: &str) -> Vec<Segment> {
    let total = disk / sector;
    let sec = sector as usize;
    let mut head = vec![0u8; start as usize];
    let first = start / sector;
    let count = len / sector;
    head[510] = 0x55;
    head[511] = 0xaa;
    if scheme == Scheme::Mbr {
        put32(&mut head, 440, rand::random());
        mbr_entry(&mut head, bootable, 0x0c, first, count);
        // Clear any old backup GPT at the end of the drive.
        let end = (start + len).max(disk.saturating_sub(1 << 20));
        let mut v = vec![bytes(0, head)];
        if end < total * sector {
            v.push(Segment { off: end, len: total * sector - end, src: Src::Zero });
        }
        return v;
    }
    mbr_entry(&mut head, false, 0xee, 1, total - 1);
    let mut table = vec![0u8; 128 * 128];
    let tsize = (table.len() as u64).div_ceil(sector);
    table.resize((tsize * sector) as usize, 0);
    table[0..16].copy_from_slice(&guid("EBD0A0A2-B9E5-4433-87C0-68B6B72699C7"));
    let mut id: [u8; 16] = rand::random();
    id[7] = (id[7] & 0x0f) | 0x40;
    id[8] = (id[8] & 0x3f) | 0x80;
    table[16..32].copy_from_slice(&id);
    put64(&mut table, 32, first);
    put64(&mut table, 40, first + count - 1);
    for (i, c) in label.encode_utf16().take(36).enumerate() {
        put16(&mut table, 56 + i * 2, c);
    }
    let tcrc = crc32fast::hash(&table[..128 * 128]);
    let disk_id: [u8; 16] = rand::random();
    let header = |me: u64, other: u64, at: u64| {
        let mut h = vec![0u8; sec];
        h[0..8].copy_from_slice(b"EFI PART");
        put32(&mut h, 8, 0x0001_0000);
        put32(&mut h, 12, 92);
        put64(&mut h, 24, me);
        put64(&mut h, 32, other);
        put64(&mut h, 40, 2 + tsize);
        put64(&mut h, 48, total - 2 - tsize);
        h[56..72].copy_from_slice(&disk_id);
        put64(&mut h, 72, at);
        put32(&mut h, 80, 128);
        put32(&mut h, 84, 128);
        put32(&mut h, 88, tcrc);
        let c = crc32fast::hash(&h[..92]);
        put32(&mut h, 16, c);
        h
    };
    head[sec..2 * sec].copy_from_slice(&header(1, total - 1, 2));
    head[2 * sec..2 * sec + table.len()].copy_from_slice(&table);
    let back = total - 1 - tsize;
    let mut tail = table;
    tail.extend(header(total - 1, 1, back));
    vec![bytes(0, head), bytes(back * sector, tail)]
}
