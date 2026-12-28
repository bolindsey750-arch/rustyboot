//! Inspects disk images and opens compressed ones for streaming.

use crate::iso::{self, Reader, Tree};
use crate::util::read_at;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const EXTENSIONS: &[&str] = &["iso", "img", "bin", "raw", "dd", "vhd", "gz", "xz", "zst", "bz2", "zip"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Compression {
    None,
    Gzip,
    Xz,
    Zstd,
    Bzip2,
    Zip,
}

impl Compression {
    pub fn label(self) -> &'static str {
        match self {
            Compression::None => "",
            Compression::Gzip => "gzip",
            Compression::Xz => "xz",
            Compression::Zstd => "zstd",
            Compression::Bzip2 => "bzip2",
            Compression::Zip => "zip",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// A hybrid ISO or raw disk image that is copied byte for byte.
    Raw,
    /// A Windows installation ISO that is laid out on FAT32.
    Windows,
    /// A non-hybrid ISO with UEFI boot files.
    Uefi,
}

#[derive(Clone, Debug)]
pub struct Image {
    pub path: PathBuf,
    pub file_size: u64,
    /// Size once decompressed, when known.
    pub size: Option<u64>,
    pub compression: Compression,
    pub kind: Kind,
    pub label: String,
    pub windows: Option<WindowsInfo>,
    pub efi: bool,
}

#[derive(Clone, Debug)]
pub struct WindowsInfo {
    pub arch: String,
    pub build: u32,
    pub editions: Vec<String>,
    pub install_size: u64,
    pub esd: bool,
}

pub fn compression(f: &File) -> Compression {
    let mut m = [0u8; 6];
    let n = read_at(f, &mut m, 0).unwrap_or(0);
    let m = &m[..n];
    if m.starts_with(&[0x1f, 0x8b]) {
        Compression::Gzip
    } else if m.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0]) {
        Compression::Xz
    } else if m.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        Compression::Zstd
    } else if m.starts_with(b"BZh") {
        Compression::Bzip2
    } else if m.starts_with(b"PK\x03\x04") {
        Compression::Zip
    } else {
        Compression::None
    }
}

fn zip_entry(f: File) -> Result<(usize, u64)> {
    let mut z = zip::ZipArchive::new(f)?;
    let mut best: Option<(usize, u64)> = None;
    for i in 0..z.len() {
        let e = z.by_index(i)?;
        if e.is_dir() {
            continue;
        }
        let name = e.name().map(|n| n.to_lowercase()).unwrap_or_default();
        let likely = [".img", ".iso", ".bin", ".raw"].iter().any(|x| name.ends_with(x));
        if likely && best.is_none_or(|b| e.size() > b.1) {
            best = Some((i, e.size()));
        }
    }
    best.context("The zip file does not contain a disk image")
}

/// A fixed VHD ends with a 512-byte footer that should not be written.
fn raw_len(f: &File, len: u64) -> u64 {
    let mut m = [0u8; 8];
    if len > 512 && read_at(f, &mut m, len - 512).is_ok_and(|n| n == 8) && &m == b"conectix" { len - 512 } else { len }
}

pub fn inspect(path: &Path) -> Result<Image> {
    let f = Arc::new(File::open(path).with_context(|| format!("Could not open {}", path.display()))?);
    let file_size = f.metadata()?.len();
    if file_size == 0 {
        bail!("The file is empty");
    }
    let compression = compression(&f);
    let stem = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut img = Image { path: path.to_path_buf(), file_size, size: None, compression, kind: Kind::Raw, label: stem, windows: None, efi: false };
    match compression {
        Compression::Xz => img.size = lzma_rust2::xz_uncompressed_size(File::open(path)?).ok(),
        Compression::Zip => img.size = Some(zip_entry(File::open(path)?)?.1),
        Compression::None => {
            img.size = Some(raw_len(&f, file_size));
            if iso::is_iso(&f) {
                let mut mbr = [0u8; 512];
                crate::util::read_exact_at(&f, &mut mbr, 0)?;
                let hybrid = mbr[510] == 0x55 && mbr[511] == 0xaa && (0..4).any(|i| mbr[446 + i * 16 + 4] != 0);
                if let Ok(t) = iso::read(&f) {
                    if !t.label.is_empty() {
                        img.label = t.label.clone();
                    }
                    img.efi = t.entries.iter().any(|e| {
                        let p = e.path.to_lowercase();
                        p.starts_with("efi/boot/boot") && p.ends_with(".efi")
                    });
                    if let Some(w) = windows_info(&f, &t) {
                        img.kind = Kind::Windows;
                        img.windows = Some(w);
                    } else if !hybrid && img.efi {
                        img.kind = Kind::Uefi;
                    }
                }
            }
        }
        _ => {}
    }
    Ok(img)
}

fn windows_info(f: &Arc<File>, t: &Tree) -> Option<WindowsInfo> {
    let boot = t.find("sources/boot.wim")?;
    let (inst, esd) = match (t.find("sources/install.wim"), t.find("sources/install.esd"), t.find("sources/install.swm")) {
        (Some(e), _, _) => (e, false),
        (_, Some(e), _) => (e, true),
        (_, _, Some(e)) => (e, false),
        _ => return None,
    };
    let xml = crate::wim::xml(&Reader::new(f.clone(), inst)).or_else(|_| crate::wim::xml(&Reader::new(f.clone(), boot))).unwrap_or_default();
    let tag = |k| crate::wim::xml_tag(&xml, k).unwrap_or("");
    let arch = match tag("ARCH") {
        "0" => "x86",
        "5" => "arm",
        "12" => "arm64",
        "9" => "amd64",
        _ if t.find("efi/boot/bootaa64.efi").is_some() => "arm64",
        _ if t.find("efi/boot/bootia32.efi").is_some() && t.find("efi/boot/bootx64.efi").is_none() => "x86",
        _ => "amd64",
    };
    let editions = xml.split("<NAME>").skip(1).filter_map(|s| s.split("</NAME>").next()).map(str::to_string).collect();
    Some(WindowsInfo { arch: arch.into(), build: tag("BUILD").parse().unwrap_or(0), editions, install_size: inst.size, esd })
}

struct Zstd {
    cur: Option<ruzstd::decoding::StreamingDecoder<BufReader<File>, ruzstd::decoding::FrameDecoder>>,
}

impl Read for Zstd {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let Some(c) = self.cur.as_mut() else { return Ok(0) };
            let n = c.read(buf)?;
            if n > 0 || buf.is_empty() {
                return Ok(n);
            }
            let mut src = self.cur.take().unwrap().into_inner();
            if src.fill_buf()?.is_empty() {
                return Ok(0);
            }
            self.cur = Some(ruzstd::decoding::StreamingDecoder::new(src).map_err(std::io::Error::other)?);
        }
    }
}

/// Calls `f` with a reader over the decompressed image.
pub trait Stream: Read + Send {}
impl<T: Read + Send> Stream for T {}

pub fn with_send_stream<T>(path: &Path, c: Compression, f: impl FnOnce(&mut dyn Stream) -> Result<T>) -> Result<T> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    let buf = |file| BufReader::with_capacity(1 << 20, file);
    match c {
        Compression::None => {
            let n = raw_len(&file, len);
            let mut file = file;
            std::io::Seek::rewind(&mut file)?;
            f(&mut file.take(n))
        }
        Compression::Gzip => f(&mut flate2::bufread::MultiGzDecoder::new(buf(file))),
        Compression::Bzip2 => f(&mut bzip2::bufread::MultiBzDecoder::new(buf(file))),
        Compression::Zstd => f(&mut Zstd { cur: Some(ruzstd::decoding::StreamingDecoder::new(buf(file)).map_err(|e| anyhow::anyhow!("{e}"))?) }),
        Compression::Xz => {
            let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8) as u32;
            match lzma_rust2::XzReaderMt::new(buf(file), true, workers) {
                Ok(mut r) => f(&mut r),
                Err(_) => f(&mut lzma_rust2::XzReader::new(buf(File::open(path)?), true)),
            }
        }
        Compression::Zip => {
            let (i, _) = zip_entry(File::open(path)?)?;
            let mut z = zip::ZipArchive::new(file)?;
            let mut e = z.by_index(i)?;
            f(&mut e)
        }
    }
}
