//! Finding removable drives and reading and writing them directly.

use crate::util::{read_exact_at, write_all_at};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drive {
    /// Device path, such as `\\.\PhysicalDrive2` or `/dev/sdb`.
    pub id: String,
    pub name: String,
    pub serial: String,
    pub size: u64,
    pub sector: u32,
    pub bus: String,
    pub removable: bool,
    pub volumes: Vec<String>,
    /// A plain file standing in for a drive. Used for tests and for writing to an image file.
    #[serde(default)]
    pub file: bool,
    #[serde(default)]
    pub usb: Option<crate::usb::Link>,
}

impl Drive {
    pub fn title(&self) -> String {
        match self.volumes.first() {
            Some(v) => format!("{} ({v})", self.name),
            None => self.name.clone(),
        }
    }

    pub fn image_file(path: &Path, size: u64) -> Drive {
        Drive {
            id: path.display().to_string(),
            name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            serial: String::new(),
            size,
            sector: 512,
            bus: "File".into(),
            removable: true,
            volumes: vec![],
            file: true,
            usb: None,
        }
    }

    pub fn same(&self, o: &Drive) -> bool {
        self.id == o.id && self.size == o.size && self.serial == o.serial && self.name == o.name
    }
}

/// Lists drives that are safe to erase. The system drive is never included.
pub fn list(show_external: bool) -> Vec<Drive> {
    let mut v = imp::list();
    v.retain(|d| d.size > 0 && (d.removable || show_external));
    v.sort_by(|a, b| a.id.cmp(&b.id));
    v
}

/// Whether `path` is stored on this drive.
pub fn holds(d: &Drive, path: &Path) -> bool {
    if d.file {
        return false;
    }
    let abs = std::fs::canonicalize(path).or_else(|_| path.parent().map_or_else(|| std::path::absolute(path), std::fs::canonicalize)).unwrap_or_else(|_| path.to_path_buf());
    imp::holds(d, &abs)
}

/// Confirms the drive is still the one the user picked.
pub fn recheck(d: &Drive) -> Result<()> {
    if d.file {
        return Ok(());
    }
    match imp::list().into_iter().find(|x| x.id == d.id) {
        Some(x) if x.same(d) => Ok(()),
        Some(_) => bail!("The selected drive changed. Pick it again."),
        None => bail!("The selected drive is no longer connected."),
    }
}

pub struct Disk {
    file: File,
    pub size: u64,
    pub sector: u64,
    guard: Option<imp::Guard>,
}

impl Disk {
    pub fn open(d: &Drive, write: bool) -> Result<Disk> {
        recheck(d)?;
        if d.file {
            let file = std::fs::OpenOptions::new().read(true).write(write).create(write).truncate(false).open(&d.id).with_context(|| format!("Could not open {}", d.id))?;
            if write {
                file.set_len(d.size)?;
            }
            return Ok(Disk { file, size: d.size, sector: 512, guard: None });
        }
        let (file, guard) = imp::open(d, write)?;
        Ok(Disk { file, size: d.size, sector: d.sector.max(512) as u64, guard: Some(guard) })
    }

    pub fn write_at(&self, buf: &[u8], off: u64) -> Result<()> {
        if off + buf.len() as u64 > self.size {
            bail!("The image is larger than the drive");
        }
        self.retry(|| write_all_at(&self.file, buf, off)).with_context(|| format!("Writing to the drive failed at {}", crate::util::fmt_size(off)))
    }

    pub fn read_at(&self, buf: &mut [u8], off: u64) -> Result<()> {
        self.retry(|| read_exact_at(&self.file, buf, off)).with_context(|| format!("Reading from the drive failed at {}", crate::util::fmt_size(off)))
    }

    /// Reads once without retrying, for scanning a drive for bad areas.
    pub fn read_once(&self, buf: &mut [u8], off: u64) -> Result<()> {
        Ok(read_exact_at(&self.file, buf, off)?)
    }

    /// USB drives can briefly report that they are not ready, so failed access is tried again.
    fn retry(&self, mut f: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
        if self.guard.is_none() {
            return f();
        }
        let mut tries = 0;
        loop {
            match f() {
                Ok(()) => return Ok(()),
                Err(e) => {
                    let fatal = matches!(e.kind(), std::io::ErrorKind::StorageFull | std::io::ErrorKind::ReadOnlyFilesystem | std::io::ErrorKind::InvalidInput | std::io::ErrorKind::UnexpectedEof);
                    if fatal || tries >= 4 {
                        return Err(e);
                    }
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(1000 * tries));
                }
            }
        }
    }

    pub fn flush(&self) -> Result<()> {
        match &self.guard {
            Some(g) => g.flush(&self.file),
            None => Ok(self.file.sync_all()?),
        }
    }

    pub fn finish(mut self) {
        let _ = self.flush();
        if let Some(g) = self.guard.take() {
            g.finish(&self.file);
            drop(self.file);
            g.release();
        }
    }
}

/// A byte buffer aligned for unbuffered disk access.
pub struct Aligned {
    ptr: *mut u8,
    len: usize,
}

unsafe impl Send for Aligned {}

impl Aligned {
    pub fn new(len: usize) -> Aligned {
        let layout = std::alloc::Layout::from_size_align(len.max(1), 4096).unwrap();
        let ptr = unsafe { std::alloc::alloc_zeroed(layout) };
        if ptr.is_null() {
            std::alloc::handle_alloc_error(layout);
        }
        Aligned { ptr, len }
    }
    pub fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
    pub fn as_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}

impl Drop for Aligned {
    fn drop(&mut self) {
        let layout = std::alloc::Layout::from_size_align(self.len.max(1), 4096).unwrap();
        unsafe { std::alloc::dealloc(self.ptr, layout) };
    }
}

#[cfg(windows)]
mod imp {
    use super::Drive;
    use crate::util::{u32le, u64le};
    use anyhow::{Context, Result, bail};
    use std::fs::{File, OpenOptions};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::*;
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::*;

    fn ioctl(f: &File, code: u32, input: &[u8], out: &mut [u8]) -> Option<usize> {
        let mut n = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                f.as_raw_handle() as _,
                code,
                if input.is_empty() { null() } else { input.as_ptr().cast() },
                input.len() as u32,
                if out.is_empty() { null_mut() } else { out.as_mut_ptr().cast() },
                out.len() as u32,
                &mut n,
                null_mut(),
            )
        };
        (ok != 0).then_some(n as usize)
    }

    fn query(path: &str) -> Option<File> {
        OpenOptions::new().access_mode(0).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(path).ok()
    }

    fn wstr(b: &[u16]) -> String {
        let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        String::from_utf16_lossy(&b[..end])
    }

    struct Volume {
        path: String,
        disks: Vec<u32>,
        mount: String,
        label: String,
    }

    /// Volume labels are cached because reading them repeatedly keeps poking the drive.
    fn label_of(path: &str, name: &[u16]) -> String {
        use std::collections::HashMap;
        use std::sync::{Mutex, OnceLock};
        use std::time::Instant;
        static CACHE: OnceLock<Mutex<HashMap<String, (String, Instant)>>> = OnceLock::new();
        let mut cache = CACHE.get_or_init(Default::default).lock().unwrap();
        cache.retain(|_, v| v.1.elapsed().as_secs() < 60);
        if let Some((l, _)) = cache.get(path) {
            return l.clone();
        }
        let mut label = [0u16; 261];
        unsafe { GetVolumeInformationW(name.as_ptr(), label.as_mut_ptr(), label.len() as u32, null_mut(), null_mut(), null_mut(), null_mut(), 0) };
        let l = wstr(&label);
        cache.insert(path.to_string(), (l.clone(), Instant::now()));
        l
    }

    fn volumes() -> Vec<Volume> {
        let mut out = vec![];
        let mut buf = [0u16; 512];
        let h = unsafe { FindFirstVolumeW(buf.as_mut_ptr(), buf.len() as u32) };
        if h == INVALID_HANDLE_VALUE {
            return out;
        }
        loop {
            let name = wstr(&buf);
            let path = name.trim_end_matches('\\').to_string();
            if let Some(f) = query(&path) {
                let mut ext = [0u8; 8 + 24 * 16];
                if ioctl(&f, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &[], &mut ext).is_some() {
                    let n = (u32le(&ext, 0) as usize).min(16);
                    let disks = (0..n).map(|i| u32le(&ext, 8 + i * 24)).collect();
                    let mut paths = [0u16; 1024];
                    let mut len = 0;
                    let mount = if unsafe { GetVolumePathNamesForVolumeNameW(buf.as_ptr(), paths.as_mut_ptr(), paths.len() as u32, &mut len) } != 0 { wstr(&paths) } else { String::new() };
                    let label = if mount.is_empty() { String::new() } else { label_of(&path, &buf) };
                    out.push(Volume { path, disks, mount, label });
                }
            }
            if unsafe { FindNextVolumeW(h, buf.as_mut_ptr(), buf.len() as u32) } == 0 {
                break;
            }
        }
        unsafe { FindVolumeClose(h) };
        out
    }

    fn system_disks(vols: &[Volume]) -> Vec<u32> {
        let mut b = [0u16; 260];
        unsafe { windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW(b.as_mut_ptr(), 260) };
        let win = wstr(&b).to_lowercase();
        let exe = std::env::current_exe().map(|p| p.display().to_string().to_lowercase()).unwrap_or_default();
        let mut out = vec![];
        for v in vols {
            let m = v.mount.to_lowercase();
            if !m.is_empty() && (win.starts_with(&m) || exe.starts_with(&m)) {
                out.extend(&v.disks);
            }
        }
        out
    }

    fn cstr(b: &[u8], off: u32) -> String {
        let off = off as usize;
        if off == 0 || off >= b.len() {
            return String::new();
        }
        let end = b[off..].iter().position(|&c| c == 0).map_or(b.len(), |e| off + e);
        String::from_utf8_lossy(&b[off..end]).trim().to_string()
    }

    pub fn list() -> Vec<Drive> {
        let mut out = disks();
        // USB link details rarely change while a drive stays connected, so they are cached.
        static CACHE: std::sync::Mutex<Vec<(String, String, Option<crate::usb::Link>, std::time::Instant)>> = std::sync::Mutex::new(vec![]);
        let mut cache = CACHE.lock().unwrap();
        cache.retain(|c| out.iter().any(|d| c.0 == d.id));
        if !out.is_empty() {
            let fresh = out.iter().all(|d| cache.iter().any(|c| c.0 == d.id && c.1 == d.serial && c.3.elapsed().as_secs() < 30));
            if !fresh {
                let links = crate::usb::win::links();
                *cache = out
                    .iter()
                    .map(|d| {
                        let n = d.id.trim_start_matches(r"\\.\PhysicalDrive").parse::<u32>().unwrap_or(u32::MAX);
                        (d.id.clone(), d.serial.clone(), links.get(&n).copied(), std::time::Instant::now())
                    })
                    .collect();
            }
            for d in &mut out {
                d.usb = cache.iter().find(|c| c.0 == d.id).and_then(|c| c.2);
            }
        }
        out
    }

    fn disks() -> Vec<Drive> {
        let vols = volumes();
        let sys = system_disks(&vols);
        let mut out = vec![];
        for i in 0..64u32 {
            let id = format!(r"\\.\PhysicalDrive{i}");
            let Some(f) = query(&id) else { continue };
            if sys.contains(&i) {
                continue;
            }
            let q = [0u8; 12];
            let mut d = [0u8; 1024];
            let Some(n) = ioctl(&f, IOCTL_STORAGE_QUERY_PROPERTY, &q, &mut d) else { continue };
            let d = &d[..n.max(36).min(1024)];
            let removable = d[10] != 0;
            let bus = u32le(d, 28) as i32;
            let bus_name = if bus == BusTypeUsb {
                "USB"
            } else if bus == BusTypeSd {
                "SD"
            } else if bus == BusTypeMmc {
                "MMC"
            } else {
                continue;
            };
            let mut g = [0u8; 256];
            if ioctl(&f, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[], &mut g).is_none() {
                continue;
            }
            let sector = u32le(&g, 20);
            let size = u64le(&g, 24);
            let vendor = cstr(d, u32le(d, 12));
            let product = cstr(d, u32le(d, 16));
            let mut name = format!("{vendor} {product}").trim().to_string();
            if name.is_empty() {
                name = format!("{bus_name} drive {i}");
            }
            let volumes = vols
                .iter()
                .filter(|v| v.disks.contains(&i) && !v.mount.is_empty())
                .map(|v| {
                    let m = v.mount.trim_end_matches('\\');
                    if v.label.is_empty() { m.to_string() } else { format!("{} {m}", v.label) }
                })
                .collect();
            out.push(Drive {
                id,
                name,
                serial: cstr(d, u32le(d, 24)),
                size,
                sector,
                bus: bus_name.into(),
                removable: removable || bus != BusTypeUsb,
                volumes,
                file: false,
                usb: None,
            });
        }
        out
    }

    pub fn holds(d: &Drive, path: &std::path::Path) -> bool {
        let Ok(num) = d.id.trim_start_matches(r"\\.\PhysicalDrive").parse::<u32>() else { return false };
        let p = path.display().to_string().to_lowercase();
        let p = p.strip_prefix(r"\\?\").unwrap_or(&p);
        volumes().iter().any(|v| v.disks.contains(&num) && !v.mount.is_empty() && p.starts_with(&v.mount.to_lowercase()))
    }

    pub struct Guard {
        locks: Vec<File>,
        write: bool,
    }

    fn lock_volume(path: &str, tries: u32) -> Option<Option<File>> {
        let f = OpenOptions::new().read(true).write(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(path).ok()?;
        for _ in 0..tries {
            if ioctl(&f, FSCTL_LOCK_VOLUME, &[], &mut []).is_some() {
                ioctl(&f, FSCTL_DISMOUNT_VOLUME, &[], &mut []);
                return Some(Some(f));
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        Some(None)
    }

    impl Guard {
        pub fn flush(&self, f: &File) -> Result<()> {
            if self.write {
                f.sync_all()?;
            }
            Ok(())
        }
        pub fn finish(&self, f: &File) {
            if self.write {
                ioctl(f, IOCTL_DISK_UPDATE_PROPERTIES, &[], &mut []);
            }
        }
        pub fn release(self) {
            drop(self.locks);
        }
    }

    pub fn open(d: &Drive, write: bool) -> Result<(File, Guard)> {
        let num: u32 = d.id.trim_start_matches(r"\\.\PhysicalDrive").parse()?;
        let mut locks = vec![];
        if write {
            for v in volumes().into_iter().filter(|v| v.disks.contains(&num)) {
                match lock_volume(&v.path, 20) {
                    Some(Some(f)) => locks.push(f),
                    Some(None) => bail!("The drive is in use. Close any windows or apps using it and try again."),
                    None => {}
                }
            }
        }
        let open = || {
            OpenOptions::new()
                .read(true)
                .write(write)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(FILE_FLAG_NO_BUFFERING | if write { FILE_FLAG_WRITE_THROUGH } else { 0 })
                .open(&d.id)
                .context("Could not open the drive. Administrator access is required.")
        };
        let f = open()?;
        if !write {
            return Ok((f, Guard { locks, write }));
        }
        if ioctl(&f, IOCTL_DISK_IS_WRITABLE, &[], &mut []).is_none() {
            bail!("The drive is write-protected");
        }
        // Wipe the start of the drive first. Removing only the partition table can leave boot
        // code behind that Windows mistakes for a broken volume, which then blocks all writes.
        let head = super::Aligned::new((1usize << 20).min(d.size as usize));
        let wiped = crate::util::write_all_at(&f, head.as_slice(), 0);
        if wiped.is_err() {
            ioctl(&f, IOCTL_DISK_DELETE_DRIVE_LAYOUT, &[], &mut []);
            ioctl(&f, IOCTL_DISK_UPDATE_PROPERTIES, &[], &mut []);
            drop(f);
            std::thread::sleep(std::time::Duration::from_millis(500));
            let f = open()?;
            crate::util::write_all_at(&f, head.as_slice(), 0)
                .context("Windows is not letting rustyboot write to this drive. Unplug it, plug it back in and try again")?;
            ioctl(&f, IOCTL_DISK_UPDATE_PROPERTIES, &[], &mut []);
            return Ok((f, Guard { locks, write }));
        }
        ioctl(&f, IOCTL_DISK_UPDATE_PROPERTIES, &[], &mut []);
        Ok((f, Guard { locks, write }))
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::Drive;
    use crate::util::command;
    use anyhow::{Context, Result, bail};
    use serde_json::Value;
    use std::fs::{File, OpenOptions};
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;

    fn flag(v: &Value) -> bool {
        v.as_bool().unwrap_or_else(|| v.as_str() == Some("1") || v.as_u64() == Some(1))
    }
    fn num(v: &Value) -> u64 {
        v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0)
    }
    fn text(v: &Value) -> String {
        v.as_str().unwrap_or("").trim().to_string()
    }

    fn mounts(v: &Value, out: &mut Vec<(String, String, String)>) {
        let m = text(&v["mountpoint"]);
        let label = text(&v["label"]);
        if !m.is_empty() || !label.is_empty() {
            out.push((text(&v["path"]), m, label));
        }
        if let Some(c) = v["children"].as_array() {
            for c in c {
                mounts(c, out);
            }
        }
    }

    fn tree() -> Vec<Value> {
        let Ok(o) = command("lsblk").args(["-J", "-b", "-o", "PATH,TYPE,SIZE,RM,HOTPLUG,TRAN,VENDOR,MODEL,SERIAL,LOG-SEC,MOUNTPOINT,LABEL"]).output() else { return vec![] };
        serde_json::from_slice::<Value>(&o.stdout).ok().and_then(|v| v["blockdevices"].as_array().cloned()).unwrap_or_default()
    }

    pub fn list() -> Vec<Drive> {
        let mut out = vec![];
        for d in tree() {
            if text(&d["type"]) != "disk" {
                continue;
            }
            let tran = text(&d["tran"]);
            let rm = flag(&d["rm"]);
            let hot = flag(&d["hotplug"]);
            let bus = match tran.as_str() {
                "usb" => "USB",
                "mmc" => "SD",
                _ if rm => "Removable",
                _ if hot => "External",
                _ => continue,
            };
            let mut ms = vec![];
            mounts(&d, &mut ms);
            if ms.iter().any(|(_, m, _)| matches!(m.as_str(), "/" | "/boot" | "/boot/efi" | "/home" | "/usr" | "/var" | "[SWAP]")) {
                continue;
            }
            let id = text(&d["path"]);
            let mut name = format!("{} {}", text(&d["vendor"]), text(&d["model"])).trim().to_string();
            if name.is_empty() {
                name = id.clone();
            }
            let usb = crate::usb::linux::link_of(&id);
            out.push(Drive {
                id,
                name,
                serial: text(&d["serial"]),
                size: num(&d["size"]),
                sector: num(&d["log-sec"]).max(512) as u32,
                bus: bus.into(),
                removable: rm || tran == "mmc",
                volumes: ms.into_iter().map(|(_, m, l)| if l.is_empty() { m } else { l }).collect(),
                file: false,
                usb,
            });
        }
        out
    }

    pub fn holds(d: &Drive, path: &std::path::Path) -> bool {
        let Some(t) = tree().into_iter().find(|t| text(&t["path"]) == d.id) else { return false };
        let mut ms = vec![];
        mounts(&t, &mut ms);
        ms.iter().any(|(_, m, _)| m.starts_with('/') && path.starts_with(m))
    }

    pub struct Guard {
        write: bool,
    }

    impl Guard {
        pub fn flush(&self, f: &File) -> Result<()> {
            if self.write {
                f.sync_all()?;
            }
            Ok(())
        }
        pub fn finish(&self, f: &File) {
            if self.write {
                const BLKRRPART: libc::c_ulong = 0x125f;
                unsafe { libc::ioctl(f.as_raw_fd(), BLKRRPART as _) };
            }
        }
        pub fn release(self) {}
    }

    pub fn open(d: &Drive, write: bool) -> Result<(File, Guard)> {
        if write {
            if let Some(t) = tree().into_iter().find(|t| text(&t["path"]) == d.id) {
                let mut ms = vec![];
                mounts(&t, &mut ms);
                for (p, m, _) in ms.into_iter().rev() {
                    if m.is_empty() {
                        continue;
                    }
                    let ok = command("umount").arg(&p).status().map(|s| s.success()).unwrap_or(false);
                    if !ok {
                        bail!("Could not unmount {m}. Close anything using the drive and try again.");
                    }
                }
            }
        }
        let flags = libc::O_DIRECT | if write { libc::O_EXCL } else { 0 };
        let f = OpenOptions::new().read(true).write(write).custom_flags(flags).open(&d.id).context("Could not open the drive")?;
        Ok((f, Guard { write }))
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::Drive;
    use crate::util::command;
    use anyhow::{Context, Result, bail};
    use std::fs::{File, OpenOptions};
    use std::os::unix::io::AsRawFd;

    fn plist(args: &[&str]) -> Option<plist::Dictionary> {
        let o = command("diskutil").args(args).output().ok()?;
        plist::Value::from_reader_xml(&o.stdout[..]).ok()?.into_dictionary()
    }
    fn s(d: &plist::Dictionary, k: &str) -> String {
        d.get(k).and_then(|v| v.as_string()).unwrap_or("").to_string()
    }
    fn b(d: &plist::Dictionary, k: &str) -> bool {
        d.get(k).and_then(|v| v.as_boolean()).unwrap_or(false)
    }
    fn n(d: &plist::Dictionary, k: &str) -> u64 {
        d.get(k).and_then(|v| v.as_unsigned_integer()).unwrap_or(0)
    }

    pub fn list() -> Vec<Drive> {
        let Some(l) = plist(&["list", "-plist", "physical"]) else { return vec![] };
        let Some(all) = l.get("AllDisksAndPartitions").and_then(|v| v.as_array()) else { return vec![] };
        let root = plist(&["info", "-plist", "/"]).map(|d| {
            let mut v = vec![s(&d, "ParentWholeDisk")];
            if let Some(st) = d.get("APFSPhysicalStores").and_then(|x| x.as_array()) {
                for x in st {
                    if let Some(x) = x.as_dictionary() {
                        let p = s(x, "APFSPhysicalStore");
                        v.push(p.split('s').take(2).collect::<Vec<_>>().join("s"));
                    }
                }
            }
            v
        });
        let root = root.unwrap_or_default();
        let mut out = vec![];
        for e in all {
            let Some(e) = e.as_dictionary() else { continue };
            let dev = s(e, "DeviceIdentifier");
            if dev == "disk0" || root.contains(&dev) {
                continue;
            }
            let Some(i) = plist(&["info", "-plist", &dev]) else { continue };
            let proto = s(&i, "BusProtocol");
            let internal = b(&i, "Internal");
            let removable = b(&i, "RemovableMedia") || b(&i, "Removable") || b(&i, "Ejectable") && !internal;
            if internal && !(b(&i, "RemovableMedia") || proto == "Secure Digital") {
                continue;
            }
            let volumes = e
                .get("Partitions")
                .and_then(|v| v.as_array())
                .map(|p| p.iter().filter_map(|p| p.as_dictionary()).map(|p| s(p, "VolumeName")).filter(|v| !v.is_empty()).collect())
                .unwrap_or_default();
            let mut name = s(&i, "MediaName");
            if name.is_empty() {
                name = dev.clone();
            }
            out.push(Drive {
                id: format!("/dev/{dev}"),
                name,
                serial: s(&i, "DeviceTreePath"),
                size: n(&i, "TotalSize").max(n(&i, "Size")),
                sector: n(&i, "DeviceBlockSize").max(512) as u32,
                bus: if proto.is_empty() { "External".into() } else { proto },
                removable: removable || b(&i, "RemovableMediaOrExternalDevice") && n(&i, "TotalSize") < 300_000_000_000,
                volumes,
                file: false,
                usb: None,
            });
        }
        if !out.is_empty() {
            let links = crate::usb::mac::links();
            for d in &mut out {
                d.usb = links.get(d.id.trim_start_matches("/dev/")).copied();
            }
        }
        out
    }

    pub fn holds(d: &Drive, path: &std::path::Path) -> bool {
        let Some(l) = plist(&["list", "-plist", &d.id]) else { return false };
        let Some(all) = l.get("AllDisksAndPartitions").and_then(|v| v.as_array()) else { return false };
        all.iter().filter_map(|e| e.as_dictionary()).any(|e| {
            let mut ms = vec![s(e, "MountPoint")];
            if let Some(ps) = e.get("Partitions").and_then(|v| v.as_array()) {
                ms.extend(ps.iter().filter_map(|p| p.as_dictionary()).map(|p| s(p, "MountPoint")));
            }
            ms.iter().any(|m| !m.is_empty() && path.starts_with(m))
        })
    }

    pub struct Guard {
        write: bool,
    }

    impl Guard {
        pub fn flush(&self, f: &File) -> Result<()> {
            if self.write {
                // DKIOCSYNCHRONIZECACHE
                unsafe { libc::ioctl(f.as_raw_fd(), 0x2000_6416) };
            }
            Ok(())
        }
        pub fn finish(&self, _: &File) {}
        pub fn release(self) {}
    }

    pub fn open(d: &Drive, write: bool) -> Result<(File, Guard)> {
        if write {
            let ok = command("diskutil").args(["unmountDisk", "force", &d.id]).status().map(|s| s.success()).unwrap_or(false);
            if !ok {
                bail!("Could not unmount the drive");
            }
        }
        let raw = d.id.replace("/dev/disk", "/dev/rdisk");
        let f = OpenOptions::new().read(true).write(write).open(&raw).context("Could not open the drive")?;
        unsafe { libc::fcntl(f.as_raw_fd(), libc::F_NOCACHE, 1) };
        Ok((f, Guard { write }))
    }
}
