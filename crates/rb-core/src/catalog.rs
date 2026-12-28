//! Operating system images available from their official download servers.

use crate::download::client;
use anyhow::{Context, Result, bail};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Windows,
    Linux,
    Server,
    Other,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::Windows, Group::Linux, Group::Server, Group::Other];
    pub fn label(self) -> &'static str {
        match self {
            Group::Windows => "Windows",
            Group::Linux => "Linux",
            Group::Server => "Server",
            Group::Other => "Other",
        }
    }
}

pub struct Os {
    pub id: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    pub group: Group,
    pub color: [u8; 3],
    pub site: &'static str,
    src: Source,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Release {
    pub name: String,
    pub file: String,
    pub url: String,
    pub arch: String,
    pub size: Option<u64>,
    pub sha256: Option<String>,
}

#[derive(Clone, Copy)]
enum Source {
    Windows(&'static [(&'static str, u32)]),
    Dir(&'static [Dir]),
    Fedora,
    Pop,
    RaspberryPi,
    Nix,
    Suse,
    Github(&'static str),
}

/// A mirror directory. `{v}` in `path` is replaced by the newest version folders found in `base`.
#[derive(Clone, Copy)]
struct Dir {
    base: &'static str,
    path: &'static str,
    versions: usize,
    include: &'static [&'static str],
    exclude: &'static [&'static str],
    limit: usize,
}

const fn dir(base: &'static str) -> Dir {
    Dir { base, path: "", versions: 0, include: &[], exclude: &[], limit: 12 }
}
const fn latest(base: &'static str, path: &'static str, versions: usize) -> Dir {
    Dir { base, path, versions, include: &[], exclude: &[], limit: 12 }
}
impl Dir {
    const fn only(mut self, i: &'static [&'static str]) -> Dir {
        self.include = i;
        self
    }
    const fn skip(mut self, e: &'static [&'static str]) -> Dir {
        self.exclude = e;
        self
    }
    const fn max(mut self, n: usize) -> Dir {
        self.limit = n;
        self
    }
}

macro_rules! os {
    ($id:literal, $name:literal, $group:ident, $color:expr, $site:literal, $desc:literal, $src:expr) => {
        Os { id: $id, name: $name, desc: $desc, group: Group::$group, color: $color, site: $site, src: $src }
    };
}

use Source::Dir as D;

pub static CATALOG: &[Os] = &[
    os!("windows11", "Windows 11", Windows, [0, 120, 212], "https://www.microsoft.com/software-download/windows11", "Microsoft's current desktop system", Source::Windows(&[("windows11", 3813), ("windows11arm64", 3816)])),
    os!("windows10", "Windows 10", Windows, [0, 164, 239], "https://www.microsoft.com/software-download/windows10ISO", "The previous Windows release", Source::Windows(&[("windows10ISO", 2618)])),
    os!("ubuntu", "Ubuntu", Linux, [233, 84, 32], "https://ubuntu.com/download", "Popular, beginner-friendly Linux", D(&[
        latest("https://releases.ubuntu.com/", "{v}/", 3),
        latest("https://cdimage.ubuntu.com/releases/", "{v}/release/", 1).only(&["arm64.iso"]),
    ])),
    os!("mint", "Linux Mint", Linux, [135, 207, 62], "https://linuxmint.com/download.php", "Familiar desktop for Windows switchers", D(&[latest("https://mirrors.kernel.org/linuxmint/stable/", "{v}/", 1)])),
    os!("fedora", "Fedora", Linux, [81, 162, 218], "https://fedoraproject.org/", "Up-to-date Linux with many desktops", Source::Fedora),
    os!("debian", "Debian", Linux, [215, 10, 83], "https://www.debian.org/distrib/", "Stable, universal Linux", D(&[
        dir("https://cdimage.debian.org/debian-cd/current/amd64/iso-cd/").skip(&["edu", "mac"]),
        dir("https://cdimage.debian.org/debian-cd/current-live/amd64/iso-hybrid/"),
        dir("https://cdimage.debian.org/debian-cd/current/arm64/iso-cd/").skip(&["edu"]),
    ])),
    os!("arch", "Arch Linux", Linux, [23, 147, 209], "https://archlinux.org/download/", "Lightweight rolling release", D(&[dir("https://geo.mirror.pkgbuild.com/iso/latest/").max(1)])),
    os!("popos", "Pop!_OS", Linux, [72, 185, 199], "https://system76.com/pop/download/", "Ubuntu-based with the COSMIC desktop", Source::Pop),
    os!("zorin", "Zorin OS", Linux, [21, 166, 240], "https://zorin.com/os/download/", "Polished desktop for newcomers", D(&[latest("https://mirrors.kernel.org/zorinos-isos/", "{v}/", 1).skip(&["Beta"]).max(3)])),
    os!("cachyos", "CachyOS", Linux, [0, 170, 136], "https://cachyos.org/download/", "Performance-tuned Arch derivative", D(&[
        latest("https://mirror.cachyos.org/ISO/desktop/", "{v}/", 1),
        latest("https://mirror.cachyos.org/ISO/handheld/", "{v}/", 1),
    ])),
    os!("endeavouros", "EndeavourOS", Linux, [127, 63, 191], "https://endeavouros.com/", "Approachable Arch-based system", D(&[dir("https://mirror.alpix.eu/endeavouros/iso/").max(2)])),
    os!("opensuse", "openSUSE", Linux, [115, 186, 37], "https://get.opensuse.org/", "Tumbleweed rolling and Leap stable", Source::Suse),
    os!("kali", "Kali Linux", Linux, [54, 123, 240], "https://www.kali.org/get-kali/", "Security testing toolkit", D(&[dir("https://cdimage.kali.org/current/").only(&[".iso"])])),
    os!("mx", "MX Linux", Linux, [80, 80, 90], "https://mxlinux.org/download-links/", "Midweight Debian-based desktop", D(&[
        dir("https://mirrors.ocf.berkeley.edu/mx-linux/MX/Final/Xfce/").only(&[".iso"]),
        dir("https://mirrors.ocf.berkeley.edu/mx-linux/MX/Final/KDE/").only(&[".iso"]),
        dir("https://mirrors.ocf.berkeley.edu/mx-linux/MX/Final/Fluxbox/").only(&[".iso"]),
    ])),
    os!("kubuntu", "Kubuntu", Linux, [0, 121, 193], "https://kubuntu.org/getkubuntu/", "Ubuntu with KDE Plasma", D(&[latest("https://cdimage.ubuntu.com/kubuntu/releases/", "{v}/release/", 2).max(1)])),
    os!("xubuntu", "Xubuntu", Linux, [0, 68, 170], "https://xubuntu.org/download/", "Ubuntu with Xfce", D(&[latest("https://cdimage.ubuntu.com/xubuntu/releases/", "{v}/release/", 2).max(2)])),
    os!("lubuntu", "Lubuntu", Linux, [0, 104, 200], "https://lubuntu.me/downloads/", "Lightweight Ubuntu with LXQt", D(&[latest("https://cdimage.ubuntu.com/lubuntu/releases/", "{v}/release/", 2).max(1)])),
    os!("nixos", "NixOS", Linux, [126, 186, 228], "https://nixos.org/download/", "Declarative Linux", Source::Nix),
    os!("deepin", "deepin", Linux, [0, 129, 255], "https://www.deepin.org/en/download/", "Elegant desktop Linux", D(&[latest("https://mirrors.kernel.org/deepin-cd/", "{v}/amd64/", 1)])),
    os!("artix", "Artix Linux", Linux, [16, 160, 204], "https://artixlinux.org/download.php", "Arch without systemd", D(&[dir("https://mirrors.ocf.berkeley.edu/artix-iso/").only(&["openrc"])])),
    os!("void", "Void Linux", Linux, [71, 128, 97], "https://voidlinux.org/download/", "Independent rolling release", D(&[dir("https://repo-default.voidlinux.org/live/current/").only(&["x86_64", "aarch64"])])),
    os!("gentoo", "Gentoo", Linux, [84, 72, 122], "https://www.gentoo.org/downloads/", "Source-based Linux", D(&[
        dir("https://mirrors.kernel.org/gentoo/releases/amd64/autobuilds/current-install-amd64-minimal/"),
        dir("https://mirrors.kernel.org/gentoo/releases/amd64/autobuilds/current-livegui-amd64/"),
    ])),
    os!("tails", "Tails", Linux, [86, 50, 120], "https://tails.net/install/", "Private, amnesic live system", D(&[latest("https://mirrors.kernel.org/tails/stable/", "{v}/", 1).only(&[".img"])])),
    os!("qubes", "Qubes OS", Linux, [99, 144, 246], "https://www.qubes-os.org/downloads/", "Security through isolation", D(&[dir("https://mirrors.kernel.org/qubes/iso/").skip(&["-rc", "beta"]).max(1)])),
    os!("alpine", "Alpine Linux", Server, [13, 89, 127], "https://alpinelinux.org/downloads/", "Tiny, security-oriented Linux", D(&[
        dir("https://dl-cdn.alpinelinux.org/alpine/latest-stable/releases/x86_64/").only(&[".iso"]),
        dir("https://dl-cdn.alpinelinux.org/alpine/latest-stable/releases/aarch64/").only(&["alpine-standard"]),
    ])),
    os!("rocky", "Rocky Linux", Server, [16, 185, 129], "https://rockylinux.org/download", "Enterprise Linux", D(&[latest("https://download.rockylinux.org/pub/rocky/", "{v}/isos/x86_64/", 2).only(&["-latest-"])])),
    os!("alma", "AlmaLinux", Server, [0, 0, 0], "https://almalinux.org/get-almalinux/", "RHEL-compatible server Linux", D(&[latest("https://repo.almalinux.org/almalinux/", "{v}/isos/x86_64/", 2).only(&["-latest-"])])),
    os!("centos", "CentOS Stream", Server, [147, 34, 121], "https://www.centos.org/download/", "Upstream of Red Hat Enterprise Linux", D(&[dir("https://mirror.stream.centos.org/10-stream/BaseOS/x86_64/iso/").only(&["latest"])])),
    os!("proxmox", "Proxmox VE", Server, [229, 112, 0], "https://www.proxmox.com/en/downloads", "Virtualization platform", D(&[dir("https://enterprise.proxmox.com/iso/").only(&["proxmox-ve"]).max(3)])),
    os!("opnsense", "OPNsense", Server, [233, 74, 32], "https://opnsense.org/download/", "Firewall and router", D(&[latest("https://mirrors.ocf.berkeley.edu/opnsense/releases/", "{v}/", 1).only(&["vga", "dvd"])])),
    os!("freebsd", "FreeBSD", Other, [171, 43, 40], "https://www.freebsd.org/where/", "Unix-like operating system", D(&[latest("https://download.freebsd.org/releases/ISO-IMAGES/", "{v}/", 2).only(&["amd64-memstick.img", "amd64-mini-memstick.img", "aarch64-memstick.img"]).skip(&[".xz"])])),
    os!("openbsd", "OpenBSD", Other, [242, 202, 48], "https://www.openbsd.org/faq/faq4.html", "Security-focused Unix-like system", D(&[latest("https://ftp.openbsd.org/pub/OpenBSD/", "{v}/amd64/", 1).only(&["install"]).skip(&[".iso"])])),
    os!("rpi", "Raspberry Pi OS", Other, [197, 26, 74], "https://www.raspberrypi.com/software/operating-systems/", "Images for Raspberry Pi boards", Source::RaspberryPi),
    os!("uefishell", "UEFI Shell", Other, [100, 110, 130], "https://github.com/pbatard/UEFI-Shell", "Command shell for UEFI firmware", Source::Github("pbatard/UEFI-Shell")),
];

pub fn find(id: &str) -> Option<&'static Os> {
    CATALOG.iter().find(|o| o.id == id)
}

impl Os {
    pub fn is_windows(&self) -> bool {
        matches!(self.src, Source::Windows(_))
    }
}

fn get(c: &Client, url: &str) -> Result<String> {
    let mut r = c.get(url);
    if url.contains("opensuse.org") {
        // openSUSE only serves plain directory listings to non-browser clients.
        r = r.header(reqwest::header::USER_AGENT, concat!("rustyboot/", env!("CARGO_PKG_VERSION")));
    }
    Ok(r.send()?.error_for_status()?.text()?)
}

fn json(c: &Client, url: &str) -> Result<Value> {
    Ok(serde_json::from_str(&get(c, url)?)?)
}

pub fn links(html: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut rest = html;
    while let Some(i) = rest.find("href=\"") {
        rest = &rest[i + 6..];
        let Some(e) = rest.find('"') else { break };
        let l = rest[..e].trim_start_matches("./");
        rest = &rest[e..];
        if l.is_empty() || l.starts_with(['/', '?', '#', '.']) || l.contains(':') {
            continue;
        }
        let body = l.trim_end_matches('/');
        if body.contains('/') {
            continue;
        }
        let l = percent_encoding::percent_decode_str(l).decode_utf8_lossy().into_owned();
        if !out.contains(&l) {
            out.push(l);
        }
    }
    out
}

/// Numbers found in a name, for natural sorting. The first dotted version comes first.
pub fn version_key(s: &str) -> Vec<u64> {
    let Some(start) = s.find(|c: char| c.is_ascii_digit()) else { return vec![] };
    let r = &s[start..];
    let end = r.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(r.len());
    let mut v: Vec<u64> = r[..end].split('.').filter(|p| !p.is_empty()).map(|p| p.parse().unwrap_or(0)).collect();
    v.resize(v.len().max(4), 0);
    v.extend(r[end..].split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).map(|p| p.parse().unwrap_or(0)));
    v
}

fn is_image(n: &str) -> bool {
    let l = n.to_lowercase();
    [".iso", ".img", ".img.xz", ".iso.xz", ".img.gz", ".iso.gz", ".img.bz2", ".iso.bz2", ".img.zst"].iter().any(|e| l.ends_with(e))
}

pub fn arch_of(n: &str) -> String {
    let l = n.to_lowercase();
    if l.contains("aarch64") || l.contains("arm64") || l.contains("aa64") {
        "ARM64"
    } else if l.contains("riscv") {
        "RISC-V"
    } else if l.contains("i386") || l.contains("i686") || l.contains("x86.") || l.contains("-x86-") || l.contains("_x86_") {
        "x86"
    } else if l.contains("ppc64") || l.contains("s390x") || l.contains("loong") {
        "Other"
    } else {
        "x64"
    }
    .into()
}

/// Parses common SHA-256 checksum file formats into name -> hash.
pub fn parse_sums(text: &str) -> HashMap<String, String> {
    let hex64 = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    let mut m = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(r) = line.strip_prefix("SHA256 (").or_else(|| line.strip_prefix("SHA256(")) {
            if let Some((n, h)) = r.split_once(')') {
                let h = h.trim_start_matches([' ', '=']).trim();
                if hex64(h) {
                    m.insert(n.to_string(), h.to_lowercase());
                }
            }
            continue;
        }
        let mut it = line.split_whitespace();
        if let (Some(h), Some(n)) = (it.next(), it.next()) {
            if hex64(h) {
                let n = n.trim_start_matches('*').trim_start_matches("./");
                m.insert(n.rsplit('/').next().unwrap_or(n).to_string(), h.to_lowercase());
            }
        }
    }
    m
}

fn release(base: &str, file: &str, sums: &HashMap<String, String>) -> Release {
    let enc = file.replace(' ', "%20").replace('+', "%2B");
    Release { name: file.to_string(), file: file.to_string(), url: format!("{base}{enc}"), arch: arch_of(file), size: None, sha256: sums.get(file).cloned() }
}

fn scan(c: &Client, base: &str, d: &Dir) -> Result<Vec<Release>> {
    let all = links(&get(c, base)?);
    let mut files: Vec<&String> = all
        .iter()
        .filter(|n| is_image(n))
        .filter(|n| !n.to_lowercase().contains("beta"))
        .filter(|n| d.include.is_empty() || d.include.iter().any(|i| n.contains(i)))
        .filter(|n| !d.exclude.iter().any(|e| n.contains(e)))
        .filter(|n| arch_of(n) != "Other" && arch_of(n) != "RISC-V")
        .collect();
    if files.is_empty() {
        return Ok(vec![]);
    }
    files.sort_by_key(|n| std::cmp::Reverse(version_key(n)));
    // Keep only the newest point release of each variant.
    let mut seen = std::collections::HashSet::new();
    files.retain(|n| seen.insert(variant(n)));
    files.truncate(d.limit);

    let mut sums = HashMap::new();
    let is_sum = |n: &str| {
        let l = n.to_lowercase();
        (l.contains("sha256") || l == "checksum" || l.ends_with(".digests")) && ![".sig", ".asc", ".gpg", ".sign", ".mirrorlist"].iter().any(|e| l.ends_with(e))
    };
    for s in all.iter().filter(|n| is_sum(n)) {
        let per_file = files.iter().any(|f| s.starts_with(f.as_str()));
        let other_file = !per_file && (s.contains(".iso") || s.contains(".img") || s.contains(".torrent"));
        if other_file || (s.contains("CHECKSUM.SHA256-") && !s.ends_with("amd64") && !s.ends_with("aarch64")) {
            continue;
        }
        if let Ok(t) = get(c, &format!("{base}{s}")) {
            let mut m = parse_sums(&t);
            if m.is_empty() && per_file {
                if let Some(h) = t.split_whitespace().find(|w| w.len() == 64 && w.bytes().all(|b| b.is_ascii_hexdigit())) {
                    let f = files.iter().find(|f| s.starts_with(f.as_str())).unwrap();
                    m.insert(f.to_string(), h.to_lowercase());
                }
            }
            sums.extend(m);
        }
    }
    Ok(files.into_iter().map(|f| release(base, f, &sums)).collect())
}

fn variant(n: &str) -> String {
    let mut out = String::new();
    let mut digits = false;
    for ch in n.chars() {
        if ch.is_ascii_digit() || (digits && ch == '.') {
            if !digits {
                out.push('#');
            }
            digits = true;
        } else {
            digits = false;
            out.push(ch);
        }
    }
    out.replace("-r#.", ".")
}

fn versions(c: &Client, base: &str) -> Result<Vec<String>> {
    let mut v: Vec<String> = links(&get(c, base)?)
        .into_iter()
        .filter_map(|l| l.strip_suffix('/').map(str::to_string))
        .filter(|l| l.chars().any(|c| c.is_ascii_digit()) && !l.contains("beta") && !l.contains("rc"))
        .collect();
    // Prefer the plain release folders over point releases when both exist.
    let plain: Vec<String> = v.iter().filter(|x| x.matches('.').count() == 1).cloned().collect();
    if base.contains("ubuntu.com") {
        v = plain;
    } else if base.contains("rocky") || base.contains("alma") {
        v.retain(|x| !x.contains('.'));
    } else if base.contains("opensuse") {
        v.retain(|x| !x.starts_with("42"));
    }
    v.sort_by_key(|x| std::cmp::Reverse(version_key(x)));
    Ok(v)
}

fn dirs(c: &Client, ds: &[Dir]) -> Result<Vec<Release>> {
    let mut out = vec![];
    let mut last = None;
    for d in ds {
        let r = (|| -> Result<Vec<Release>> {
            if d.versions == 0 {
                return scan(c, d.base, d);
            }
            let mut found = vec![];
            let mut used = 0;
            for v in versions(c, d.base)?.into_iter().take(d.versions + 3) {
                let url = format!("{}{}", d.base, d.path.replace("{v}", &v));
                if let Ok(r) = scan(c, &url, d) {
                    if !r.is_empty() {
                        found.extend(r);
                        used += 1;
                        if used == d.versions {
                            break;
                        }
                    }
                }
            }
            Ok(found)
        })();
        match r {
            Ok(r) => out.extend(r),
            Err(e) => last = Some(e),
        }
    }
    if out.is_empty() {
        if let Some(e) = last {
            return Err(e);
        }
    }
    Ok(out)
}

fn from_url(url: &str, name: String, size: Option<u64>, sha: Option<String>) -> Release {
    let file = url.split('?').next().unwrap_or(url).rsplit('/').next().unwrap_or("image.iso").to_string();
    Release { name, arch: arch_of(&file), file, url: url.into(), size, sha256: sha }
}

fn s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}
fn num(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

pub fn releases(os: &Os) -> Result<Vec<Release>> {
    let c = client();
    let mut out = match os.src {
        Source::Windows(_) => bail!("Choose a language first"),
        Source::Dir(d) => dirs(&c, d)?,
        Source::Fedora => {
            let v = json(&c, "https://fedoraproject.org/releases.json")?;
            let all: Vec<&Value> = v.as_array().context("Unexpected Fedora response")?.iter().filter(|r| s(&r["link"]).ends_with(".iso") && s(&r["version"]).parse::<u32>().is_ok()).collect();
            let top = all.iter().filter_map(|r| s(&r["version"]).parse::<u32>().ok()).max().unwrap_or(0);
            let mut list: Vec<Release> = all
                .into_iter()
                .filter(|r| s(&r["version"]) == top.to_string() && matches!(s(&r["arch"]).as_str(), "x86_64" | "aarch64"))
                .map(|r| {
                    let mut x = from_url(&s(&r["link"]), format!("Fedora {top} {}", s(&r["subvariant"])), num(&r["size"]), Some(s(&r["sha256"])).filter(|h| h.len() == 64));
                    if s(&r["arch"]) == "aarch64" {
                        x.arch = "ARM64".into();
                    }
                    x
                })
                .collect();
            let rank = |r: &Release| {
                let sub = r.name.splitn(3, ' ').nth(2).unwrap_or("");
                ["Workstation", "KDE", "Server", "Silverblue", "Kinoite", "Xfce"].iter().position(|k| sub == *k || sub.starts_with(&format!("{k}_"))).unwrap_or(9)
            };
            list.sort_by(|a, b| (a.arch != "x64", rank(a), &a.name).cmp(&(b.arch != "x64", rank(b), &b.name)));
            list.dedup_by(|a, b| a.url == b.url);
            list
        }
        Source::Pop => {
            let mut v = vec![];
            for ver in ["26.04", "24.04"] {
                for ch in ["generic", "nvidia"] {
                    if let Ok(r) = json(&c, &format!("https://api.pop-os.org/builds/{ver}/{ch}")) {
                        let label = if ch == "nvidia" { "NVIDIA" } else { "Intel/AMD" };
                        v.push(from_url(&s(&r["url"]), format!("Pop!_OS {ver} ({label})"), num(&r["size"]), Some(s(&r["sha_sum"]))));
                    }
                }
                if !v.is_empty() {
                    break;
                }
            }
            v
        }
        Source::RaspberryPi => {
            let v = json(&c, "https://downloads.raspberrypi.com/os_list_imagingutility_v4.json")?;
            let mut list = vec![];
            fn walk(v: &Value, list: &mut Vec<Release>) {
                for e in v.as_array().into_iter().flatten() {
                    let url = s(&e["url"]);
                    if is_image(&url) && !list.iter().any(|r| r.url == url) {
                        let mut r = from_url(&url, s(&e["name"]), num(&e["image_download_size"]), None);
                        r.arch = "ARM".into();
                        list.push(r);
                    }
                    walk(&e["subitems"], list);
                }
            }
            walk(&v["os_list"], &mut list);
            list.sort_by_key(|r| !r.file.contains("raspios"));
            list.truncate(30);
            list
        }
        Source::Nix => {
            let page = get(&c, "https://nixos.org/download/")?;
            let mut list: Vec<Release> = vec![];
            for part in page.split("https://channels.nixos.org/").skip(1) {
                let path = part.split(['"', '\'', '<', ' ']).next().unwrap_or("");
                if !path.ends_with(".iso") {
                    continue;
                }
                let url = format!("https://channels.nixos.org/{path}");
                if list.iter().any(|r| r.url == url) {
                    continue;
                }
                let mut r = from_url(&url, path.replace('/', " "), None, None);
                if let Ok(t) = get(&c, &format!("{url}.sha256")) {
                    if let Some((n, h)) = parse_sums(&t).into_iter().next() {
                        r.file = n;
                        r.sha256 = Some(h);
                    }
                }
                list.push(r);
            }
            list
        }
        Source::Suse => {
            let mut list = vec![];
            for (kind, arch) in [("DVD", "x86_64"), ("KDE-Live", "x86_64"), ("GNOME-Live", "x86_64"), ("DVD", "aarch64")] {
                let url = format!("https://download.opensuse.org/tumbleweed/iso/openSUSE-Tumbleweed-{kind}-{arch}-Current.iso");
                if let Ok(t) = get(&c, &format!("{url}.sha256")) {
                    if let Some((n, h)) = parse_sums(&t).into_iter().next() {
                        let mut r = from_url(&url, format!("openSUSE Tumbleweed {kind}"), None, Some(h));
                        r.file = n;
                        list.push(r);
                    }
                }
            }
            list.extend(dirs(&c, &[latest("https://download.opensuse.org/distribution/leap/", "{v}/offline/", 1).only(&["x86_64.install.iso", "aarch64.install.iso"])]).unwrap_or_default());
            list
        }
        Source::Github(repo) => {
            let v = json(&c, &format!("https://api.github.com/repos/{repo}/releases/latest"))?;
            v["assets"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|a| {
                    let n = s(&a["name"]);
                    is_image(&n) && !n.contains("DEBUG") && !n.contains("Original")
                })
                .map(|a| {
                    let sha = s(&a["digest"]).strip_prefix("sha256:").map(str::to_string);
                    let mut r = from_url(&s(&a["browser_download_url"]), s(&a["name"]), num(&a["size"]), sha);
                    r.arch = "Multi".into();
                    r
                })
                .collect()
        }
    };
    if out.is_empty() {
        bail!("No images were found on the download server");
    }
    out.sort_by_key(|r| r.arch == "ARM64");
    Ok(out)
}

// Windows images come from Microsoft's download service, following the flow used by Fido.

const ORG: &str = "y6jn8c31";
const PROFILE: &str = "606624d44113";
const INSTANCE: &str = "560dc9f3-1aa5-4a2f-b63c-9e18f8d0e175";

#[derive(Clone)]
pub struct WindowsSession {
    client: Client,
    pub languages: Vec<WindowsLanguage>,
}

#[derive(Clone, Debug)]
pub struct WindowsLanguage {
    pub name: String,
    pub display: String,
    skus: Vec<(String, String)>,
}

fn uuid() -> String {
    let mut b: [u8; 16] = rand::random();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = crate::util::hex(&b);
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

fn after<'a>(s: &'a str, key: &str, ok: impl Fn(char) -> bool) -> Option<&'a str> {
    let i = s.find(key)? + key.len();
    let r = &s[i..];
    let e = r.find(|c: char| !ok(c)).unwrap_or(r.len());
    (e > 0).then(|| &r[..e])
}

fn edition(c: &Client, page: &str, fallback: u32) -> u32 {
    get(c, &format!("https://www.microsoft.com/en-us/software-download/{page}"))
        .ok()
        .and_then(|h| {
            let i = h.find("<select id=\"product-edition\"")?;
            h[i..].split("<option value=\"").skip(1).find_map(|o| o.split('"').next()?.parse().ok())
        })
        .unwrap_or(fallback)
}

fn ms_error(v: &Value) -> Option<String> {
    let e = v["Errors"].as_array()?.first()?;
    if e["Type"].as_i64() == Some(9) || s(&e["Value"]).contains("Sentinel") {
        return Some("Microsoft is limiting downloads from this network right now. Try again later or use the Microsoft website.".into());
    }
    Some(format!("Microsoft returned an error: {}", s(&e["Value"])))
}

pub fn windows_session(os: &Os) -> Result<WindowsSession> {
    let Source::Windows(eds) = os.src else { bail!("Not a Windows image") };
    let c = client();
    let mut languages: Vec<WindowsLanguage> = vec![];
    let mut err = None;
    for (page, fallback) in eds {
        let r = (|| -> Result<()> {
            let id = edition(&c, page, *fallback);
            let sid = uuid();
            get(&c, &format!("https://vlscppe.microsoft.com/tags?org_id={ORG}&session_id={sid}"))?;
            let js = get(&c, &format!("https://ov-df.microsoft.com/mdt.js?instanceId={INSTANCE}&PageId=si&session_id={sid}"))?;
            let w = after(&js, "w=", |c| c.is_ascii_hexdigit()).context("Unexpected response from Microsoft")?;
            let ticks = after(&js, "rticks=\"", |c| c.is_ascii_digit() || c == '+').map(|t| t.trim_start_matches('+')).context("Unexpected response from Microsoft")?;
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis();
            get(&c, &format!("https://ov-df.microsoft.com/?session_id={sid}&CustomerId={INSTANCE}&PageId=si&w={w}&mdt={now}&rticks={ticks}"))?;
            let url = format!("https://www.microsoft.com/software-download-connector/api/getskuinformationbyproductedition?profile={PROFILE}&productEditionId={id}&SKU=undefined&friendlyFileName=undefined&Locale=en-US&sessionID={sid}");
            let mut v = json(&c, &url)?;
            if ms_error(&v).is_some() {
                std::thread::sleep(std::time::Duration::from_secs(2));
                v = json(&c, &url)?;
            }
            if let Some(e) = ms_error(&v) {
                bail!(e);
            }
            for sku in v["Skus"].as_array().into_iter().flatten() {
                let name = s(&sku["Language"]);
                let entry = (sid.clone(), s(&sku["Id"]));
                match languages.iter_mut().find(|l| l.name == name) {
                    Some(l) => l.skus.push(entry),
                    None => languages.push(WindowsLanguage { display: s(&sku["LocalizedLanguage"]), name, skus: vec![entry] }),
                }
            }
            Ok(())
        })();
        if let Err(e) = r {
            err = Some(e);
        }
    }
    if languages.is_empty() {
        return Err(err.unwrap_or_else(|| anyhow::anyhow!("Microsoft did not return any languages")));
    }
    Ok(WindowsSession { client: c, languages })
}

impl WindowsSession {
    pub fn links(&self, os: &Os, lang: &WindowsLanguage) -> Result<Vec<Release>> {
        let mut out = vec![];
        for (sid, sku) in &lang.skus {
            let url = format!("https://www.microsoft.com/software-download-connector/api/GetProductDownloadLinksBySku?profile={PROFILE}&productEditionId=undefined&SKU={sku}&friendlyFileName=undefined&Locale=en-US&sessionID={sid}");
            let t = self.client.get(url).header("Referer", "https://www.microsoft.com/software-download/windows11").send()?.error_for_status()?.text()?;
            let v: Value = serde_json::from_str(&t)?;
            if let Some(e) = ms_error(&v) {
                bail!(e);
            }
            for o in v["ProductDownloadOptions"].as_array().into_iter().flatten() {
                let arch = match o["DownloadType"].as_i64() {
                    Some(0) => "x86",
                    Some(2) => "ARM64",
                    _ => "x64",
                };
                let mut r = from_url(&s(&o["Uri"]), format!("{} ({})", os.name, lang.display), None, None);
                r.arch = arch.into();
                out.push(r);
            }
        }
        if out.is_empty() {
            bail!("Microsoft did not return a download link");
        }
        Ok(out)
    }
}
