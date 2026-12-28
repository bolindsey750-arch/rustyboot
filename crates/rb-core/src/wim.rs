//! Splits a Windows image (install.wim) into parts small enough for FAT32.

use crate::iso::Reader;
use crate::util::{put16, put32, put64, u16le, u32le, u64le};
use anyhow::{Result, bail};

const HEADER: usize = 208;
const ENTRY: usize = 50;
const METADATA: u8 = 0x02;
const COMPRESSED: u8 = 0x04;
const SOLID: u8 = 0x10;

#[derive(Clone, Debug)]
pub enum Piece {
    Bytes(Vec<u8>),
    /// A range of the original WIM.
    Copy(u64, u64),
}

#[derive(Clone, Debug)]
pub struct Part {
    pub pieces: Vec<Piece>,
    pub size: u64,
}

fn res_size(b: &[u8], o: usize) -> u64 {
    u64le(b, o) & 0x00ff_ffff_ffff_ffff
}

fn put_res(b: &mut [u8], o: usize, size: u64, flags: u8, off: u64, usize_: u64) {
    put64(b, o, size);
    b[o + 7] = flags;
    put64(b, o + 8, off);
    put64(b, o + 16, usize_);
}

/// Returns the XML description stored in a WIM.
pub fn xml(r: &Reader) -> Result<String> {
    let h = r.bytes(0, HEADER)?;
    if &h[0..8] != b"MSWIM\0\0\0" {
        bail!("Not a WIM file");
    }
    let len = res_size(&h, 0x48);
    if len > 16 << 20 || h[0x48 + 7] & COMPRESSED != 0 {
        bail!("Unreadable WIM description");
    }
    let b = r.bytes(u64le(&h, 0x50), len as usize)?;
    let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    Ok(String::from_utf16_lossy(&u))
}

pub fn xml_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let s = xml.find(&open)? + open.len();
    let e = xml[s..].find(&format!("</{tag}>"))?;
    Some(&xml[s..s + e])
}

pub fn split(r: &Reader, limit: u64) -> Result<Vec<Part>> {
    let h = r.bytes(0, HEADER)?;
    if &h[0..8] != b"MSWIM\0\0\0" || u32le(&h, 8) as usize != HEADER {
        bail!("The Windows image is not a standard WIM file");
    }
    if u32le(&h, 12) != 0x10d00 {
        bail!("This Windows image uses solid compression and cannot be split");
    }
    if u16le(&h, 0x2a) != 1 {
        bail!("The Windows image is already split");
    }
    let tflags = h[0x30 + 7];
    let tlen = res_size(&h, 0x30);
    if tflags & COMPRESSED != 0 || tlen % ENTRY as u64 != 0 || tlen > 512 << 20 {
        bail!("The Windows image has an unsupported file table");
    }
    let table = r.bytes(u64le(&h, 0x38), tlen as usize)?;
    let xlen = res_size(&h, 0x48);
    let xml = r.bytes(u64le(&h, 0x50), xlen as usize)?;

    let mut meta = vec![];
    let mut blobs = vec![];
    for e in table.chunks_exact(ENTRY) {
        let flags = e[7];
        if flags & SOLID != 0 {
            bail!("This Windows image uses solid compression and cannot be split");
        }
        if flags & 1 != 0 || res_size(e, 0) == 0 {
            continue;
        }
        if u64le(e, 8) + res_size(e, 0) > r.size {
            bail!("The Windows image is damaged");
        }
        if flags & METADATA != 0 { meta.push(e) } else { blobs.push(e) }
    }
    blobs.sort_by_key(|e| u64le(e, 8));

    let overhead = (HEADER + xml.len()) as u64;
    let mut groups: Vec<Vec<&[u8]>> = vec![meta.clone()];
    let mut used = overhead + meta.iter().map(|e| res_size(e, 0) + ENTRY as u64).sum::<u64>();
    for e in blobs {
        let need = res_size(e, 0) + ENTRY as u64;
        if need + overhead > limit {
            bail!("A single file inside the Windows image is too large for FAT32");
        }
        if used + need > limit {
            groups.push(vec![]);
            used = overhead;
        }
        groups.last_mut().unwrap().push(e);
        used += need;
    }

    let total = groups.len() as u16;
    let guid: [u8; 16] = rand::random();
    let mut parts = vec![];
    for (i, g) in groups.iter().enumerate() {
        let n = i as u16 + 1;
        let mut pieces = vec![Piece::Bytes(vec![])];
        let mut off = HEADER as u64;
        let mut t = Vec::with_capacity(g.len() * ENTRY);
        for e in g {
            let size = res_size(e, 0);
            let src = u64le(e, 8);
            let mut ne = e.to_vec();
            put64(&mut ne, 8, off);
            put16(&mut ne, 24, n);
            t.extend_from_slice(&ne);
            match pieces.last_mut() {
                Some(Piece::Copy(s, l)) if *s + *l == src => *l += size,
                _ => pieces.push(Piece::Copy(src, size)),
            }
            off += size;
        }
        let mut hd = h.clone();
        let flags = (u32le(&h, 0x10) & !0x70) | 0x08;
        put32(&mut hd, 0x10, flags);
        hd[0x18..0x28].copy_from_slice(&guid);
        put16(&mut hd, 0x28, n);
        put16(&mut hd, 0x2a, total);
        put_res(&mut hd, 0x30, t.len() as u64, METADATA, off, t.len() as u64);
        off += t.len() as u64;
        put_res(&mut hd, 0x48, xlen, h[0x48 + 7], off, u64le(&h, 0x58));
        off += xlen;
        hd[0x60..0x94].fill(0);
        pieces[0] = Piece::Bytes(hd);
        t.extend_from_slice(&xml);
        pieces.push(Piece::Bytes(t));
        parts.push(Part { pieces, size: off });
    }
    Ok(parts)
}
