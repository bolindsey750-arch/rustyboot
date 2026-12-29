//! The write pipeline: one thread prepares data while another writes it to the drive.

use crate::disk::{Aligned, Disk};
use crate::fat32::{self, Content, Item, Segment};
use crate::image::{self, Image, Kind};
use crate::iso::{self, Reader};
use crate::job::{Job, Mode, Op, Progress};
use crate::util::fmt_size;
use crate::{unattend, wim};
use anyhow::{Context, Result, bail};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::sync_channel;
use std::time::Instant;
use xxhash_rust::xxh3::xxh3_64;

const CHUNK: usize = 4 << 20;
const DEPTH: usize = 6;
const SWM_LIMIT: u64 = 3_900 << 20;

struct Chunk {
    off: u64,
    len: usize,
    buf: Aligned,
    hash: u64,
}

/// Source of sequential drive contents.
trait Source: Send {
    /// Fills `buf` and returns the offset and length, or None at the end.
    fn next(&mut self, buf: &mut [u8]) -> Result<Option<(u64, usize)>>;
}

struct Stream<'a> {
    r: &'a mut (dyn Read + Send),
    off: u64,
}

impl Source for Stream<'_> {
    fn next(&mut self, buf: &mut [u8]) -> Result<Option<(u64, usize)>> {
        let mut n = 0;
        while n < buf.len() {
            match self.r.read(&mut buf[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e).context("Could not read the image"),
            }
        }
        if n == 0 {
            return Ok(None);
        }
        let off = self.off;
        self.off += n as u64;
        Ok(Some((off, n)))
    }
}

/// Walks a layout of segments, merging nearby ones into large writes.
pub struct Layout {
    segs: Vec<Segment>,
    idx: usize,
    pos: u64,
    align: u64,
}

impl Layout {
    pub fn new(segs: Vec<Segment>, align: u64) -> Layout {
        Layout { segs, idx: 0, pos: 0, align }
    }

    pub fn total(&self) -> u64 {
        self.segs.iter().map(|s| s.len).sum()
    }
}

impl Source for Layout {
    fn next(&mut self, buf: &mut [u8]) -> Result<Option<(u64, usize)>> {
        while self.idx < self.segs.len() && self.segs[self.idx].off + self.segs[self.idx].len <= self.pos {
            self.idx += 1;
        }
        let Some(first) = self.segs.get(self.idx) else { return Ok(None) };
        let start = first.off.max(self.pos) / self.align * self.align;
        let start = start.max(self.pos);
        let end = start + buf.len() as u64;
        let mut cur = start;
        let mut i = self.idx;
        while let Some(s) = self.segs.get(i) {
            if s.off >= end {
                break;
            }
            // Stop early at a large gap so free space is skipped.
            if s.off > cur + (1 << 20) && cur > start {
                break;
            }
            let from = s.off.max(cur);
            if from > cur {
                buf[(cur - start) as usize..(from - start) as usize].fill(0);
            }
            let to = (s.off + s.len).min(end);
            if to > from {
                s.read(from - s.off, &mut buf[(from - start) as usize..(to - start) as usize])?;
                cur = to;
            }
            if to < s.off + s.len {
                break;
            }
            i += 1;
        }
        let len = (cur - start).div_ceil(self.align) * self.align;
        buf[(cur - start) as usize..len as usize].fill(0);
        self.idx = i;
        self.pos = start + len;
        Ok(Some((start, len as usize)))
    }
}

fn pipeline(disk: &Disk, src: &mut dyn Source, total: u64, verify: bool, p: &Progress) -> Result<u64> {
    let sector = disk.sector as usize;
    let mut hashes = vec![];
    let mut written = 0u64;
    // The start of the drive holds the partition table. Writing it last keeps the system
    // from mounting the new partitions while they are still being written.
    let mut head: Option<Chunk> = None;
    std::thread::scope(|scope| -> Result<()> {
        let (free_tx, free_rx) = sync_channel::<Aligned>(DEPTH);
        for _ in 0..DEPTH {
            free_tx.send(Aligned::new(CHUNK)).unwrap();
        }
        let (tx, rx) = sync_channel::<Result<Chunk>>(DEPTH);
        scope.spawn(move || {
            while let Ok(mut buf) = free_rx.recv() {
                match src.next(buf.as_mut()) {
                    Ok(Some((off, mut len))) => {
                        let padded = len.div_ceil(sector) * sector;
                        buf.as_mut()[len..padded].fill(0);
                        len = padded;
                        let hash = if verify { xxh3_64(&buf.as_slice()[..len]) } else { 0 };
                        if tx.send(Ok(Chunk { off, len, buf, hash })).is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        break;
                    }
                }
            }
        });
        let rx = rx;
        let free_tx = free_tx;
        for c in rx.iter() {
            p.check()?;
            let c = c?;
            if c.off == 0 && head.is_none() {
                let mut copy = Aligned::new(c.len);
                copy.as_mut().copy_from_slice(&c.buf.as_slice()[..c.len]);
                written += c.len as u64;
                head = Some(Chunk { off: 0, len: c.len, buf: copy, hash: c.hash });
                p.set(written, total.max(written));
                let _ = free_tx.send(c.buf);
                continue;
            }
            disk.write_at(&c.buf.as_slice()[..c.len], c.off)?;
            written += c.len as u64;
            if verify {
                hashes.push((c.off, c.len, c.hash));
            }
            p.set(written, total.max(written));
            let _ = free_tx.send(c.buf);
        }
        Ok(())
    })?;
    if let Some(c) = head {
        p.check()?;
        disk.write_at(c.buf.as_slice(), 0)?;
        if verify {
            hashes.insert(0, (0, c.len, c.hash));
        }
    }
    disk.flush()?;
    if verify {
        p.stage("Verifying");
        let mut buf = Aligned::new(CHUNK);
        let mut done = 0;
        for (off, len, h) in hashes {
            p.check()?;
            disk.read_at(&mut buf.as_mut()[..len], off)?;
            if xxh3_64(&buf.as_slice()[..len]) != h {
                bail!("Verification failed at {}. The drive may be faulty.", fmt_size(off));
            }
            done += len as u64;
            p.set(done, written);
        }
    }
    Ok(written)
}

fn files_layout(img: &Image, disk: &Disk, scheme: fat32::Scheme, label: &str, win: &unattend::Options, p: &Progress) -> Result<Layout> {
    let f = Arc::new(File::open(&img.path)?);
    let tree = iso::read(&f)?;
    let mut items = vec![];
    for e in &tree.entries {
        if e.dir {
            items.push(Item { path: e.path.clone(), size: 0, content: None });
            continue;
        }
        let r = Reader::new(f.clone(), e);
        if e.size > fat32::MAX_FILE && e.path.eq_ignore_ascii_case("sources/install.wim") {
            let parts = wim::split(&r, SWM_LIMIT)?;
            p.log(format!("Splitting install.wim into {} parts for FAT32", parts.len()));
            let dir = &e.path[..e.path.rfind('/').unwrap_or(0)];
            for (i, part) in parts.into_iter().enumerate() {
                let name = if i == 0 { "install.swm".to_string() } else { format!("install{}.swm", i + 1) };
                items.push(Item { path: format!("{dir}/{name}"), size: part.size, content: Some(Content::Split(r.clone(), Arc::new(part.pieces))) });
            }
            continue;
        }
        if e.size > fat32::MAX_FILE {
            bail!("{} is larger than 4 GB and cannot be stored on FAT32", e.path);
        }
        items.push(Item { path: e.path.clone(), size: e.size, content: Some(Content::File(r)) });
    }
    if let Some(w) = &img.windows {
        let mut add = |path: &str, data: Vec<u8>| items.push(Item { path: path.into(), size: data.len() as u64, content: Some(Content::Bytes(Arc::new(data))) });
        if let Some(x) = win.setup_xml(&w.arch) {
            add("autounattend.xml", x.into_bytes());
            p.log("Added Windows Setup requirement bypass");
        }
        if let Some(x) = win.oobe_xml(&w.arch) {
            add("sources/$OEM$/$$/Panther/unattend.xml", x.into_bytes());
            p.log("Added Windows setup customization");
        }
    }
    p.log(format!("Building a FAT32 drive with {} files", items.iter().filter(|i| i.content.is_some()).count()));
    let segs = fat32::build(disk.size, disk.sector, scheme, label, items, true)?;
    Ok(Layout::new(segs, disk.sector))
}

pub fn uses_files(img: &Image, mode: Mode) -> bool {
    img.compression == image::Compression::None
        && match mode {
            Mode::Raw => false,
            Mode::Files => true,
            Mode::Auto => img.kind != Kind::Raw,
        }
}

pub fn execute(job: &Job, p: &Progress) -> Result<String> {
    let t0 = Instant::now();
    let d = &job.drive;
    p.log(format!("Drive: {} ({}, {})", d.title(), fmt_size(d.size), d.id));
    if let Some(l) = d.usb {
        p.log(format!("Connected at {}, drive supports {}", crate::usb::label(l.current), crate::usb::label(l.device)));
    }
    let msg = match &job.op {
        Op::Write { image: path, mode, scheme, label, verify, windows } => {
            p.stage("Preparing");
            let img = image::inspect(path)?;
            let files = uses_files(&img, *mode);
            if !files && img.size.is_some_and(|s| s > d.size) {
                bail!("The image ({}) is larger than the drive ({})", fmt_size(img.size.unwrap()), fmt_size(d.size));
            }
            if d.file && Path::new(&d.id) == path {
                bail!("The output cannot be the image itself");
            }
            if crate::disk::holds(d, path) {
                bail!("The image is stored on this drive. Copy it to your computer first.");
            }
            let disk = Disk::open(d, true)?;
            let r = (|| {
                if files {
                    let label = if label.trim().is_empty() { &img.label } else { label };
                    let mut l = files_layout(&img, &disk, *scheme, label, windows, p)?;
                    let total = l.total();
                    p.stage("Writing");
                    pipeline(&disk, &mut l, total, *verify, p)
                } else {
                    if img.compression != image::Compression::None {
                        p.log(format!("Decompressing {} while writing", img.compression.label()));
                    }
                    let total = img.size.unwrap_or(0);
                    // Clear any old backup partition table at the end of the drive.
                    let tail = (1u64 << 20).min(disk.size) / disk.sector * disk.sector;
                    let end = disk.size / disk.sector * disk.sector;
                    if let Err(e) = disk.write_at(Aligned::new(tail as usize).as_slice(), end - tail) {
                        p.log(format!("Could not clear the end of the drive: {e:#}"));
                    }
                    p.stage("Writing");
                    image::with_send_stream(path, img.compression, |r| pipeline(&disk, &mut Stream { r, off: 0 }, total, *verify, p))
                }
            })();
            disk.finish();
            r?;
            format!("{} is ready", d.name)
        }
        Op::Format { scheme, label } => {
            p.stage("Formatting");
            let disk = Disk::open(d, true)?;
            let r = (|| {
                let mut l = Layout::new(fat32::build(disk.size, disk.sector, *scheme, label, vec![], false)?, disk.sector);
                let total = l.total();
                pipeline(&disk, &mut l, total, false, p)
            })();
            disk.finish();
            r?;
            format!("{} was formatted", d.name)
        }
        Op::Backup { dest } => {
            p.stage("Saving drive");
            if crate::disk::holds(d, dest) {
                bail!("Save the backup on a different drive");
            }
            let disk = Disk::open(d, false)?;
            let mut out = File::create(dest).with_context(|| format!("Could not create {}", dest.display()))?;
            let r = (|| {
                let mut buf = Aligned::new(CHUNK);
                let mut off = 0;
                while off < disk.size {
                    p.check()?;
                    let n = ((disk.size - off) as usize).min(CHUNK);
                    disk.read_at(&mut buf.as_mut()[..n], off)?;
                    out.write_all(&buf.as_slice()[..n])?;
                    off += n as u64;
                    p.set(off, disk.size);
                }
                out.sync_all()?;
                Ok(())
            })();
            disk.finish();
            if let Err(e) = r {
                drop(out);
                let _ = std::fs::remove_file(dest);
                return Err(e);
            }
            format!("Saved {}", dest.display())
        }
        Op::Check => {
            let disk = Disk::open(d, true)?;
            let r = check(&disk, p);
            disk.finish();
            r?
        }
    };
    Ok(format!("{msg} in {}", crate::util::fmt_duration(t0.elapsed().as_secs())))
}

fn pattern(buf: &mut [u8], off: u64) {
    for (i, c) in buf.chunks_exact_mut(8).enumerate() {
        let mut x = off.wrapping_add(i as u64 * 8) ^ 0x9e37_79b9_7f4a_7c15;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        c.copy_from_slice(&(x ^ (x >> 31)).to_le_bytes());
    }
}

fn check(disk: &Disk, p: &Progress) -> Result<String> {
    let mut a = Aligned::new(CHUNK);
    let mut b = Aligned::new(CHUNK);
    p.stage("Writing test pattern");
    let mut off = 0;
    while off < disk.size {
        p.check()?;
        let n = ((disk.size - off) as usize).min(CHUNK);
        pattern(&mut a.as_mut()[..n], off);
        disk.write_at(&a.as_slice()[..n], off)?;
        off += n as u64;
        p.set(off, disk.size);
    }
    disk.flush()?;
    p.stage("Reading test pattern");
    let mut bad = 0u64;
    let mut first = None;
    off = 0;
    while off < disk.size {
        p.check()?;
        let n = ((disk.size - off) as usize).min(CHUNK);
        pattern(&mut a.as_mut()[..n], off);
        let ok = disk.read_once(&mut b.as_mut()[..n], off).is_ok() && a.as_slice()[..n] == b.as_slice()[..n];
        if !ok {
            bad += n as u64;
            first.get_or_insert(off);
        }
        off += n as u64;
        p.set(off, disk.size);
    }
    match first {
        None => Ok("No errors found".into()),
        Some(f) => bail!("Found {} of bad data, starting at {}. The drive may be faulty or have a fake capacity.", fmt_size(bad), fmt_size(f)),
    }
}
