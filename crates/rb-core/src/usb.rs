//! USB link speeds of drives and the ports of this computer.

use crate::util::{u16le, u32le};
use serde::{Deserialize, Serialize};

/// Speeds are in megabits per second.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// Speed the drive is connected at now.
    pub current: u32,
    /// Fastest speed the drive supports.
    pub device: u32,
    /// Fastest speed the port in use supports.
    pub port: u32,
    /// Fastest USB port on this computer.
    pub best: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Advice {
    /// A faster port on this computer would speed up the drive.
    Port { speed: u32, gain: f32 },
    /// The port already supports the drive's speed, so a cable or adapter is holding it back.
    Cable { speed: u32, gain: f32 },
}

/// Typical real throughput for each USB generation, in MB/s.
pub fn throughput(mbps: u32) -> f32 {
    match mbps {
        0..=1 => 0.1,
        2..=12 => 1.0,
        13..=480 => 40.0,
        481..=5000 => 400.0,
        5001..=10_000 => 900.0,
        10_001..=20_000 => 1800.0,
        20_001..=40_000 => 3200.0,
        _ => 6000.0,
    }
}

pub fn name(mbps: u32) -> &'static str {
    match mbps {
        0..=12 => "USB 1.1",
        13..=480 => "USB 2.0",
        481..=5000 => "USB 3.0",
        5001..=10_000 => "USB 3.1",
        10_001..=20_000 => "USB 3.2",
        20_001..=40_000 => "USB4",
        _ => "USB4 2.0",
    }
}

pub fn rate(mbps: u32) -> String {
    if mbps >= 1000 { format!("{} Gbps", mbps / 1000) } else { format!("{mbps} Mbps") }
}

pub fn label(mbps: u32) -> String {
    format!("{} ({})", name(mbps), rate(mbps))
}

impl Link {
    pub fn advice(&self) -> Option<Advice> {
        if self.current == 0 || self.device <= self.current {
            return None;
        }
        let gain = |to: u32| throughput(to) / throughput(self.current);
        if self.port > self.current {
            let speed = self.port.min(self.device);
            return Some(Advice::Cable { speed, gain: gain(speed) });
        }
        let speed = self.best.min(self.device);
        (speed > self.current).then(|| Advice::Port { speed, gain: gain(speed) })
    }
}

impl Advice {
    pub fn target(self) -> u32 {
        match self {
            Advice::Port { speed, .. } | Advice::Cable { speed, .. } => speed,
        }
    }

    pub fn gain(self) -> f32 {
        match self {
            Advice::Port { gain, .. } | Advice::Cable { gain, .. } => gain,
        }
    }
}

/// Key used to remember how fast a drive writes over a given link.
pub fn speed_key(d: &crate::disk::Drive) -> Option<String> {
    let l = d.usb?;
    Some(format!("{}|{}|{}|{}", d.name, d.serial, d.size, l.current))
}

#[allow(dead_code)]
fn from_version(bcd: u16) -> u32 {
    match bcd {
        0x0100..=0x0110 => 12,
        0x0200..=0x02ff => 480,
        0x0300.. => 5000,
        _ => 0,
    }
}

#[allow(dead_code)]
fn sublink(v: u32) -> u32 {
    let mant = (v >> 16) as u64;
    let bps = mant * [1u64, 1000, 1_000_000, 1_000_000_000][((v >> 4) & 3) as usize];
    (bps / 1_000_000) as u32
}

/// Highest speed advertised in a BOS descriptor.
#[allow(dead_code)]
pub(crate) fn bos_speed(b: &[u8]) -> u32 {
    if b.len() < 5 || b[1] != 0x0f {
        return 0;
    }
    let mut off = b[0] as usize;
    let mut max = 0;
    while off + 3 <= b.len() {
        let l = b[off] as usize;
        if l < 3 || off + l > b.len() {
            break;
        }
        let c = &b[off..off + l];
        if c[1] == 0x10 {
            match c[2] {
                0x03 if l >= 6 => {
                    let s = u16le(c, 4);
                    if s & 8 != 0 {
                        max = max.max(5000);
                    } else if s & 4 != 0 {
                        max = max.max(480);
                    }
                }
                0x0a if l >= 12 => {
                    let n = ((u32le(c, 4) & 0x1f) + 1) as usize;
                    let (rx, tx) = ((c[9] & 0x0f).max(1) as u32, (c[9] >> 4).max(1) as u32);
                    for i in 0..n.min((l - 12) / 4) {
                        let v = u32le(c, 12 + i * 4);
                        max = max.max(sublink(v) * if v & 0x80 != 0 { tx } else { rx });
                    }
                }
                _ => {}
            }
        }
        off += l;
    }
    max
}

#[cfg(windows)]
pub(crate) mod win {
    use super::*;
    use crate::util::put32;
    use std::collections::HashMap;
    use std::fs::{File, OpenOptions};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
    use windows_sys::Win32::Devices::Properties::DEVPKEY_Device_InstanceId;
    use windows_sys::Win32::Devices::Usb::*;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{GUID_DEVINTERFACE_DISK, IOCTL_STORAGE_GET_DEVICE_NUMBER};
    use windows_sys::core::GUID;

    const SUPERSPEEDPLUS: u32 = 0x0022_0484;

    fn ioctl(f: &File, code: u32, b: &mut [u8]) -> Option<usize> {
        let mut n = 0u32;
        let p = b.as_mut_ptr();
        let ok = unsafe { DeviceIoControl(f.as_raw_handle() as _, code, p.cast(), b.len() as u32, p.cast(), b.len() as u32, &mut n, null_mut()) };
        (ok != 0).then_some(n as usize)
    }

    fn interfaces(g: &GUID, dev: Option<&str>) -> Vec<String> {
        let id: Option<Vec<u16>> = dev.map(|d| d.encode_utf16().chain([0]).collect());
        let idp = id.as_ref().map_or(null(), |v| v.as_ptr());
        let mut len = 0u32;
        if unsafe { CM_Get_Device_Interface_List_SizeW(&mut len, g, idp, 0) } != 0 || len < 2 {
            return vec![];
        }
        let mut buf = vec![0u16; len as usize];
        if unsafe { CM_Get_Device_Interface_ListW(g, idp, buf.as_mut_ptr(), len, 0) } != 0 {
            return vec![];
        }
        buf.split(|&c| c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
    }

    fn instance_id(path: &str) -> Option<String> {
        let w: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut buf = [0u16; 512];
        let mut size = 1024u32;
        let mut ty = 0;
        let r = unsafe { CM_Get_Device_Interface_PropertyW(w.as_ptr(), &DEVPKEY_Device_InstanceId, &mut ty, buf.as_mut_ptr().cast(), &mut size, 0) };
        (r == 0).then(|| String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]))
    }

    fn node(id: &str) -> Option<u32> {
        let w: Vec<u16> = id.encode_utf16().chain([0]).collect();
        let mut n = 0u32;
        (unsafe { CM_Locate_DevNodeW(&mut n, w.as_ptr(), 0) } == 0).then_some(n)
    }

    fn parent(n: u32) -> Option<u32> {
        let mut p = 0u32;
        (unsafe { CM_Get_Parent(&mut p, n, 0) } == 0).then_some(p)
    }

    fn node_id(n: u32) -> Option<String> {
        let mut buf = [0u16; 512];
        (unsafe { CM_Get_Device_IDW(n, buf.as_mut_ptr(), 512, 0) } == 0).then(|| String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)]))
    }

    fn address(n: u32) -> Option<u32> {
        let mut a = 0u32;
        let mut len = 4u32;
        (unsafe { CM_Get_DevNode_Registry_PropertyW(n, CM_DRP_ADDRESS, null_mut(), (&mut a as *mut u32).cast(), &mut len, 0) } == 0).then_some(a)
    }

    fn hub(path: &str) -> Option<File> {
        OpenOptions::new().write(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(path).ok()
    }

    /// (supported protocols, flags)
    fn v2(h: &File, port: u32) -> Option<(u32, u32)> {
        let mut b = [0u8; 16];
        put32(&mut b, 0, port);
        put32(&mut b, 4, 16);
        put32(&mut b, 8, 7);
        ioctl(h, IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX_V2, &mut b)?;
        Some((u32le(&b, 8), u32le(&b, 12)))
    }

    fn protocol_speed(p: u32) -> u32 {
        if p & 4 != 0 {
            5000
        } else if p & 2 != 0 {
            480
        } else if p & 1 != 0 {
            12
        } else {
            0
        }
    }

    /// Whether a port is reachable by the user and whether it has a companion port.
    fn connector(h: &File, port: u32) -> Option<(bool, bool)> {
        let mut b = [0u8; 1024];
        put32(&mut b, 0, port);
        ioctl(h, IOCTL_USB_GET_PORT_CONNECTOR_PROPERTIES, &mut b)?;
        Some((u32le(&b, 8) & 1 != 0, u16le(&b, 14) != 0))
    }

    fn port_speed(h: &File, port: u32, protocols: u32) -> u32 {
        let s = protocol_speed(protocols);
        // A USB 3 connector shows up as a pair of USB 2 and USB 3 ports.
        if s == 480 && connector(h, port).is_some_and(|c| c.1) { 5000 } else { s }
    }

    fn best_port() -> u32 {
        let mut best = 0;
        for path in interfaces(&GUID_DEVINTERFACE_USB_HUB, None) {
            let Some(h) = hub(&path) else { continue };
            let mut info = [0u8; 76];
            if ioctl(&h, IOCTL_USB_GET_NODE_INFORMATION, &mut info).is_none() {
                continue;
            }
            let upstream = instance_id(&path).and_then(|i| node(&i)).and_then(upstream_speed).unwrap_or(u32::MAX);
            for port in 1..=info[6] as u32 {
                let Some((p, _)) = v2(&h, port) else { continue };
                if connector(&h, port).is_some_and(|c| !c.0) {
                    continue;
                }
                best = best.max(protocol_speed(p).min(upstream));
            }
        }
        best
    }

    /// Speed available to an external hub's ports.
    fn upstream_speed(hub_node: u32) -> Option<u32> {
        let up = parent(hub_node)?;
        let path = interfaces(&GUID_DEVINTERFACE_USB_HUB, Some(&node_id(up)?)).into_iter().next()?;
        let h = hub(&path)?;
        Some(link_speed(&h, address(hub_node)?)?.0)
    }

    /// (current speed, bcdUSB)
    fn link_speed(h: &File, port: u32) -> Option<(u32, u16)> {
        let mut b = [0u8; 512];
        put32(&mut b, 0, port);
        ioctl(h, IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX, &mut b)?;
        let bcd = u16le(&b, 6);
        let mut cur = match b[23] {
            0 => 1,
            1 => 12,
            2 => 480,
            _ => 5000,
        };
        if let Some((_, f)) = v2(h, port) {
            if f & 4 != 0 {
                cur = 10_000;
            } else if f & 1 != 0 {
                cur = 5000;
            }
        }
        if cur >= 5000 {
            let mut s = [0u8; 24];
            put32(&mut s, 0, port);
            put32(&mut s, 4, 24);
            if ioctl(h, SUPERSPEEDPLUS, &mut s).is_some() {
                let rx = sublink(u32le(&s, 8)) * (u32le(&s, 12) + 1);
                let tx = sublink(u32le(&s, 16)) * (u32le(&s, 20) + 1);
                cur = cur.max(rx.max(tx));
            }
        }
        Some((cur, bcd))
    }

    fn bos(h: &File, port: u32) -> Vec<u8> {
        let get = |len: usize| -> Option<Vec<u8>> {
            let mut b = vec![0u8; 12 + len];
            put32(&mut b, 0, port);
            b[4] = 0x80;
            b[5] = 6;
            crate::util::put16(&mut b, 6, 0x0f00);
            crate::util::put16(&mut b, 10, len as u16);
            let n = ioctl(h, IOCTL_USB_GET_DESCRIPTOR_FROM_NODE_CONNECTION, &mut b)?;
            (n > 12).then(|| b[12..n].to_vec())
        };
        let Some(head) = get(5).filter(|b| b.len() >= 5) else { return vec![] };
        let len = u16le(&head, 2) as usize;
        if !(5..=512).contains(&len) {
            return vec![];
        }
        get(len).unwrap_or_default()
    }

    fn link_of(disk: u32, best: u32) -> Option<Link> {
        let mut n = disk;
        for _ in 0..6 {
            let up = parent(n)?;
            if let Some(path) = node_id(up).and_then(|i| interfaces(&GUID_DEVINTERFACE_USB_HUB, Some(&i)).into_iter().next()) {
                let h = hub(&path)?;
                let port = address(n)?;
                let (current, bcd) = link_speed(&h, port)?;
                let (protocols, flags) = v2(&h, port).unwrap_or((0, 0));
                let mut device = current;
                if flags & 2 != 0 {
                    device = device.max(5000);
                }
                if flags & 8 != 0 {
                    device = device.max(10_000);
                }
                if bcd >= 0x0201 {
                    device = device.max(bos_speed(&bos(&h, port)));
                }
                let mut ps = port_speed(&h, port, protocols).max(current);
                if let Some(u) = upstream_speed(up) {
                    ps = ps.min(u).max(current);
                }
                return Some(Link { current, device, port: ps, best: best.max(ps) });
            }
            n = up;
        }
        None
    }

    /// Link information for every disk, keyed by its disk number.
    pub fn links() -> HashMap<u32, Link> {
        let best = best_port();
        let mut out = HashMap::new();
        for path in interfaces(&GUID_DEVINTERFACE_DISK, None) {
            let Ok(f) = OpenOptions::new().access_mode(0).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(&path) else { continue };
            let mut b = [0u8; 12];
            if ioctl(&f, IOCTL_STORAGE_GET_DEVICE_NUMBER, &mut b).is_none() {
                continue;
            }
            if let Some(l) = instance_id(&path).and_then(|i| node(&i)).and_then(|n| link_of(n, best)) {
                out.insert(u32le(&b, 4), l);
            }
        }
        out
    }
}

#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use super::*;
    use std::path::Path;

    fn read(p: &Path, f: &str) -> String {
        std::fs::read_to_string(p.join(f)).map(|s| s.trim().to_string()).unwrap_or_default()
    }

    fn speed(p: &Path) -> u32 {
        read(p, "speed").parse::<f32>().map_or(0, |s| s as u32)
    }

    fn version(p: &Path) -> u32 {
        let v = read(p, "version");
        let (a, b) = v.split_once('.').unwrap_or((&v, "0"));
        u16::from_str_radix(&format!("{a}{b:0<2}"), 16).map_or(0, from_version)
    }

    fn port_of(dev: &Path) -> u32 {
        let Some(hub) = dev.parent() else { return 0 };
        let mut s = speed(hub);
        let name = dev.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let num = name.rsplit(['-', '.']).next().unwrap_or("");
        let hub_name = hub.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let iface = match hub_name.strip_prefix("usb") {
            Some(bus) => hub.join(format!("{bus}-0:1.0")).join(format!("{hub_name}-port{num}")),
            None => hub.join(format!("{hub_name}:1.0")).join(format!("{hub_name}-port{num}")),
        };
        if let Ok(peer) = std::fs::canonicalize(iface.join("peer")) {
            if let Some(other) = peer.parent().and_then(|p| p.parent()) {
                s = s.max(speed(other));
            }
        }
        s
    }

    pub fn link_of(block: &str) -> Option<Link> {
        let name = Path::new(block).file_name()?;
        let path = std::fs::canonicalize(Path::new("/sys/class/block").join(name)).ok()?;
        let dev = path.ancestors().find(|p| p.join("speed").is_file() && p.join("idVendor").is_file())?;
        let current = speed(dev);
        let bos = std::fs::read(dev.join("bos_descriptors")).unwrap_or_default();
        let device = bos_speed(&bos).max(version(dev)).max(current);
        let port = port_of(dev).max(current);
        let best = std::fs::read_dir("/sys/bus/usb/devices")
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("usb"))
            .map(|e| speed(&e.path()))
            .max()
            .unwrap_or(0);
        (current > 0).then_some(Link { current, device, port, best: best.max(port) })
    }
}

#[cfg(target_os = "macos")]
pub(crate) mod mac {
    use super::*;
    use crate::util::command;
    use plist::Value;
    use std::collections::HashMap;

    fn speed(v: Option<&Value>) -> u32 {
        match v.and_then(Value::as_unsigned_integer) {
            Some(0) => 1,
            Some(1) => 12,
            Some(2) => 480,
            Some(3) => 5000,
            Some(4) => 10_000,
            Some(5) => 20_000,
            _ => 0,
        }
    }

    fn ioreg(args: &[&str]) -> Option<Value> {
        let o = command("ioreg").arg("-a").args(args).output().ok()?;
        Value::from_reader_xml(&o.stdout[..]).ok()
    }

    fn walk<'a>(v: &'a Value, f: &mut dyn FnMut(&'a plist::Dictionary)) {
        match v {
            Value::Array(a) => a.iter().for_each(|x| walk(x, f)),
            Value::Dictionary(d) => {
                f(d);
                if let Some(c) = d.get("IORegistryEntryChildren") {
                    walk(c, f);
                }
            }
            _ => {}
        }
    }

    fn controller_speed(d: &plist::Dictionary) -> u32 {
        let class = d.get("IOObjectClass").and_then(Value::as_string).unwrap_or("");
        if class.contains("USB4") || class.contains("T8112USBXHCI") || class.contains("AppleT") && class.contains("USBXHCI") {
            10_000
        } else if class.contains("XHCI") {
            5000
        } else if class.contains("EHCI") {
            480
        } else {
            0
        }
    }

    /// Link information keyed by BSD disk name, such as `disk4`.
    pub fn links() -> HashMap<String, Link> {
        let mut out = HashMap::new();
        let Some(root) = ioreg(&["-r", "-l", "-c", "IOUSBHostController"]) else { return out };
        let controllers: Vec<&plist::Dictionary> = match &root {
            Value::Array(a) => a.iter().filter_map(Value::as_dictionary).collect(),
            Value::Dictionary(d) => vec![d],
            _ => vec![],
        };
        let best = controllers.iter().map(|c| controller_speed(c)).max().unwrap_or(0);
        for c in controllers {
            let host = controller_speed(c);
            walk_ports(c.get("IORegistryEntryChildren"), host, best, &mut out);
        }
        out
    }

    fn walk_ports(children: Option<&Value>, upstream: u32, best: u32, out: &mut HashMap<String, Link>) {
        let Some(list) = children.and_then(Value::as_array) else { return };
        for c in list {
            let Some(d) = c.as_dictionary() else { continue };
            let class = d.get("IOObjectClass").and_then(Value::as_string).unwrap_or("");
            if d.get("Device Speed").is_some() || d.get("USBSpeed").is_some() {
                let current = match d.get("USBSpeed").and_then(Value::as_unsigned_integer) {
                    Some(1) => 12,
                    Some(2) => 1,
                    Some(3) => 480,
                    Some(4) => 5000,
                    Some(5) => 10_000,
                    Some(6) => 20_000,
                    _ => speed(d.get("Device Speed")),
                };
                let bcd = d.get("bcdUSB").and_then(Value::as_unsigned_integer).unwrap_or(0) as u16;
                // macOS only exposes the negotiated speed, so the drive's maximum is not known here.
                let device = from_version(bcd).max(current);
                let port = upstream.max(current);
                let link = Link { current, device, port, best: best.max(port) };
                let mut hubs = false;
                if let Some(kids) = d.get("IORegistryEntryChildren") {
                    walk(kids, &mut |k| {
                        if k.get("Device Speed").is_some() {
                            hubs = true;
                        }
                    });
                }
                if hubs {
                    walk_ports(d.get("IORegistryEntryChildren"), current, best, out);
                    continue;
                }
                if current > 0 {
                    walk(c, &mut |k| {
                        if let Some(n) = k.get("BSD Name").and_then(Value::as_string) {
                            out.entry(n.to_string()).or_insert(link);
                        }
                    });
                }
                continue;
            }
            let limit = if class.contains("USB2") || class.contains("USB20") { upstream.min(480) } else { upstream };
            walk_ports(d.get("IORegistryEntryChildren"), limit, best, out);
        }
    }
}
