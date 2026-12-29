use crate::disk::Drive;
use crate::fat32::{self, Content, Item, Scheme};
use crate::iso::{Data, Reader};
use crate::job::{Job, Mode, Op, Progress};
use crate::util::{put16, put32, put64, u16le, u32le};
use crate::*;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

struct Tmp(PathBuf);
impl Tmp {
    fn new() -> Tmp {
        let p = std::env::temp_dir().join(format!("rustyboot-test-{}", util::random_id()));
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    fn file(&self, n: &str, b: &[u8]) -> PathBuf {
        let p = self.0.join(n);
        std::fs::write(&p, b).unwrap();
        p
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sample(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 31 % 251) as u8).collect()
}

fn run(job: Job) -> Result<String, String> {
    let p = Progress::default();
    job::run(&job, &p);
    p.status().result.unwrap()
}

fn write_op(image: PathBuf) -> Op {
    Op::Write { image, mode: Mode::Auto, scheme: Scheme::Gpt, label: String::new(), verify: true, windows: Default::default() }
}

#[test]
fn raw_and_compressed_writes() {
    let t = Tmp::new();
    let data = sample(9_000_123);
    let raw = t.file("a.img", &data);
    let mut gz = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
    gz.write_all(&data).unwrap();
    let gz = t.file("a.img.gz", &gz.finish().unwrap());
    let mut xz = lzma_rust2::XzWriter::new(vec![], lzma_rust2::XzOptions::with_preset(1)).unwrap();
    xz.write_all(&data).unwrap();
    let xz = t.file("a.img.xz", &xz.finish().unwrap());
    for src in [raw, gz, xz] {
        let out = t.0.join("out.bin");
        let _ = std::fs::remove_file(&out);
        run(Job { drive: Drive::image_file(&out, 16 << 20), op: write_op(src.clone()) }).unwrap();
        let got = std::fs::read(&out).unwrap();
        let bad = got.iter().zip(&data).position(|(a, b)| a != b);
        assert!(bad.is_none(), "{} was written incorrectly at {bad:?}", src.display());
    }
}

#[test]
fn oversized_image_is_rejected() {
    let t = Tmp::new();
    let raw = t.file("a.img", &sample(2 << 20));
    let out = t.0.join("out.bin");
    assert!(run(Job { drive: Drive::image_file(&out, 1 << 20), op: write_op(raw) }).is_err());
}

/// Minimal ISO 9660 image with one directory and one file.
fn tiny_iso() -> Vec<u8> {
    let mut b = vec![0u8; 24 * 2048];
    let rec = |name: &[u8], lba: u32, size: u32, dir: bool| {
        let len = 33 + name.len() + (1 - name.len() % 2);
        let mut r = vec![0u8; len];
        r[0] = len as u8;
        put32(&mut r, 2, lba);
        put32(&mut r, 10, size);
        r[25] = if dir { 2 } else { 0 };
        r[32] = name.len() as u8;
        r[33..33 + name.len()].copy_from_slice(name);
        r
    };
    let p = 16 * 2048;
    b[p] = 1;
    b[p + 1..p + 6].copy_from_slice(b"CD001");
    b[p + 40..p + 72].fill(b' ');
    b[p + 40..p + 44].copy_from_slice(b"TEST");
    let root = rec(&[0], 18, 2048, true);
    b[p + 156..p + 190].copy_from_slice(&root);
    b[17 * 2048] = 255;
    b[17 * 2048 + 1..17 * 2048 + 6].copy_from_slice(b"CD001");
    let mut put = |lba: usize, recs: Vec<Vec<u8>>| {
        let mut o = lba * 2048;
        for r in recs {
            b[o..o + r.len()].copy_from_slice(&r);
            o += r.len();
        }
    };
    put(18, vec![rec(&[0], 18, 2048, true), rec(&[1], 18, 2048, true), rec(b"EFI", 19, 2048, true)]);
    put(19, vec![rec(&[0], 19, 2048, true), rec(&[1], 18, 2048, true), rec(b"BOOT", 20, 2048, true)]);
    put(20, vec![rec(&[0], 20, 2048, true), rec(&[1], 19, 2048, true), rec(b"BOOTX64.EFI;1", 21, 5, false)]);
    b[21 * 2048..21 * 2048 + 5].copy_from_slice(b"hello");
    b
}

#[test]
fn reads_iso_and_builds_fat32() {
    let t = Tmp::new();
    let p = t.file("t.iso", &tiny_iso());
    let img = image::inspect(&p).unwrap();
    assert_eq!(img.kind, image::Kind::Uefi);
    assert_eq!(img.label, "TEST");
    let f = Arc::new(File::open(&p).unwrap());
    let tree = iso::read(&f).unwrap();
    let e = tree.find("efi/boot/bootx64.efi").unwrap();
    assert_eq!(Reader::new(f.clone(), e).bytes(0, 5).unwrap(), b"hello");

    let out = t.0.join("out.bin");
    run(Job { drive: Drive::image_file(&out, 128 << 20), op: write_op(p) }).unwrap();
    let d = std::fs::read(&out).unwrap();
    assert_eq!(&d[512..520], b"EFI PART");
    let bs = &d[1 << 20..(1 << 20) + 512];
    assert_eq!(&bs[82..90], b"FAT32   ");
    let spc = bs[13] as usize;
    let res = u16le(bs, 14) as usize;
    let fatsz = u32le(bs, 36) as usize;
    let data = (1 << 20) + (res + 2 * fatsz) * 512;
    let cluster = |c: usize| &d[data + (c - 2) * spc * 512..data + (c - 1) * spc * 512];
    let root = cluster(2);
    assert_eq!(&root[32..35], b"EFI");
    let efi = cluster(u16le(root, 32 + 26) as usize);
    let boot = cluster(u16le(efi, 64 + 26) as usize);
    assert_eq!(&boot[64..75], b"BOOTX64 EFI");
    let file = cluster(u16le(boot, 64 + 26) as usize);
    assert_eq!(&file[..5], b"hello");
}

#[test]
fn fat32_rejects_too_much_data() {
    let big = Item { path: "a/long file name.bin".into(), size: 200 << 20, content: Some(Content::Bytes(Arc::new(vec![]))) };
    assert!(fat32::build(128 << 20, 512, Scheme::Mbr, "x", vec![big], false).is_err());
    assert!(fat32::build(128 << 20, 512, Scheme::Mbr, "x", vec![], false).is_ok());
}

#[test]
fn splits_wim() {
    let mut w = vec![0u8; 208];
    w[0..8].copy_from_slice(b"MSWIM\0\0\0");
    put32(&mut w, 8, 208);
    put32(&mut w, 12, 0x10d00);
    put16(&mut w, 0x28, 1);
    put16(&mut w, 0x2a, 1);
    put32(&mut w, 0x2c, 1);
    let mut table = vec![];
    for i in 0..10u8 {
        let off = w.len() as u64;
        w.extend(vec![i; 1000]);
        let mut e = vec![0u8; 50];
        put64(&mut e, 0, 1000);
        e[7] = if i == 0 { 2 } else { 0 };
        put64(&mut e, 8, off);
        put64(&mut e, 16, 1000);
        put16(&mut e, 24, 1);
        put32(&mut e, 26, 1);
        table.extend(e);
    }
    let toff = w.len() as u64;
    put64(&mut w, 0x30, table.len() as u64);
    put64(&mut w, 0x38, toff);
    w.extend(table);
    let xoff = w.len() as u64;
    put64(&mut w, 0x48, 4);
    put64(&mut w, 0x50, xoff);
    w.extend([0xff, 0xfe, b'<', 0]);
    let t = Tmp::new();
    let f = Arc::new(File::open(t.file("x.wim", &w)).unwrap());
    let r = Reader { file: f, data: Data::Extents(vec![(0, w.len() as u64)]), size: w.len() as u64 };
    let parts = wim::split(&r, 4000).unwrap();
    assert!(parts.len() >= 3);
    let mut blobs = 0;
    for (i, p) in parts.iter().enumerate() {
        let mut out = vec![];
        for piece in &p.pieces {
            match piece {
                wim::Piece::Bytes(b) => out.extend(b),
                wim::Piece::Copy(o, l) => out.extend(r.bytes(*o, *l as usize).unwrap()),
            }
        }
        assert_eq!(out.len() as u64, p.size);
        assert!(p.size <= 4000);
        assert_eq!(u16le(&out, 0x28) as usize, i + 1);
        let tl = (util::u64le(&out, 0x30) & 0xff_ffff_ffff_ffff) as usize;
        let to = util::u64le(&out, 0x38) as usize;
        for e in out[to..to + tl].chunks(50) {
            let o = util::u64le(e, 8) as usize;
            assert_eq!(out[o] as usize, blobs);
            blobs += 1;
        }
    }
    assert_eq!(blobs, 10);
}

#[test]
fn unattend_files() {
    let o = unattend::Options { bypass_checks: true, no_online_account: true, local_user: true, username: "Sam".into(), ..Default::default() };
    assert!(o.setup_xml("amd64").unwrap().contains("BypassTPMCheck"));
    let x = o.oobe_xml("amd64").unwrap();
    assert!(x.contains("<Name>Sam</Name>") && x.contains("BypassNRO"));
    assert!(unattend::clean_user("Administrator").is_none());
}

#[test]
fn catalog_parsing() {
    let h = "a".repeat(64);
    let m = catalog::parse_sums(&format!("{h} *one.iso\nSHA256 (two.iso) = {h}\n"));
    assert_eq!(m["one.iso"], h);
    assert_eq!(m["two.iso"], h);
    let l = catalog::links(r#"<a href="../">x</a><a href="./24.04/">a</a><a href="x.iso">b</a><a href="https://e.com">c</a>"#);
    assert_eq!(l, vec!["24.04/", "x.iso"]);
    assert_eq!(catalog::arch_of("ubuntu-26.04-desktop-arm64.iso"), "ARM64");
    assert_eq!(catalog::arch_of("ubuntu-26.04-desktop-amd64.iso"), "x64");
}

#[test]
fn checksums_match() {
    let t = Tmp::new();
    let p = t.file("abc", b"abc");
    let all = checksum::all(&p, &Progress::default()).unwrap();
    assert_eq!(all[0].1, "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(all[2].1, checksum::sha256(&p, &Progress::default()).unwrap());
}

#[test]
#[ignore]
fn live_catalog() {
    let hs: Vec<_> = catalog::CATALOG
        .iter()
        .filter(|o| !o.is_windows())
        .map(|o| std::thread::spawn(move || (o.id, catalog::releases(o))))
        .collect();
    let mut failed = vec![];
    for h in hs {
        let (id, r) = h.join().unwrap();
        match r {
            Ok(v) => {
                println!("{id}: {} images", v.len());
                for r in v.iter().take(4) {
                    println!("   {} [{}] sum={}", r.file, r.arch, r.sha256.is_some());
                }
            }
            Err(e) => {
                println!("{id}: FAILED {e:#}");
                failed.push(id);
            }
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}

#[test]
#[ignore]
fn live_windows() {
    let o = catalog::find("windows11").unwrap();
    let s = catalog::windows_session(o).unwrap();
    let l = s.languages.iter().find(|l| l.name == "English").unwrap_or(&s.languages[0]).clone();
    for r in s.links(o, &l).unwrap() {
        println!("{} {}", r.file, r.arch);
    }
}

#[test]
fn usb_advice() {
    use crate::usb::{Advice, Link, bos_speed};
    let slow = Link { current: 480, device: 5000, port: 480, best: 5000 };
    assert_eq!(slow.advice(), Some(Advice::Port { speed: 5000, gain: 10.0 }));
    assert_eq!(Link { best: 480, ..slow }.advice(), None);
    assert_eq!(Link { device: 480, ..slow }.advice(), None);
    assert!(matches!(Link { port: 5000, ..slow }.advice(), Some(Advice::Cable { .. })));
    let bos = [5, 0x0f, 15, 0, 1, 10, 0x10, 3, 0, 0x0e, 0, 1, 0, 0, 0];
    assert_eq!(bos_speed(&bos), 5000);
}
