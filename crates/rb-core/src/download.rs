//! Downloads ISOs over several connections and resumes interrupted ones.

use crate::job::Progress;
use crate::util::{set_sparse, write_all_at};
use anyhow::{Context, Result, bail};
use reqwest::blocking::Client;
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, RANGE};
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

pub const AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36";

pub fn client() -> Client {
    Client::builder().user_agent(AGENT).connect_timeout(Duration::from_secs(15)).timeout(Duration::from_secs(60)).cookie_store(true).build().expect("HTTP client")
}

#[derive(Serialize, Deserialize, Clone, Copy)]
struct Part {
    pos: u64,
    end: u64,
}

#[derive(Serialize, Deserialize)]
struct State {
    size: u64,
    parts: Vec<Part>,
}

fn sidecar(dest: &Path, ext: &str) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(ext);
    PathBuf::from(s)
}

pub fn size_of(c: &Client, url: &str) -> Option<u64> {
    let r = c.head(url).send().ok()?;
    if !r.status().is_success() {
        return None;
    }
    r.headers().get(CONTENT_LENGTH)?.to_str().ok()?.parse().ok().filter(|n| *n > 0)
}

/// Downloads `url` to `dest`. A partial download is kept so it can be resumed.
pub fn fetch(url: &str, dest: &Path, connections: usize, p: &Progress) -> Result<()> {
    // Separate HTTP/1.1 connections download in parallel more reliably than one shared HTTP/2 connection.
    let c = Client::builder().user_agent(AGENT).connect_timeout(Duration::from_secs(15)).timeout(Duration::from_secs(60)).http1_only().no_gzip().build()?;
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d)?;
    }
    let part = sidecar(dest, ".rbpart");
    let meta = sidecar(dest, ".rbpart.json");

    let probe = c.get(url).header(RANGE, "bytes=0-0").send().context("Could not reach the download server")?;
    if !probe.status().is_success() {
        bail!("The server answered {}", probe.status());
    }
    let ranged = probe.status().as_u16() == 206;
    let size = if ranged {
        probe.headers().get(CONTENT_RANGE).and_then(|v| v.to_str().ok()).and_then(|v| v.rsplit('/').next()).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0)
    } else {
        probe.content_length().unwrap_or(0)
    };
    let final_url = probe.url().to_string();
    drop(probe);

    if !ranged || size == 0 {
        single(&c, &final_url, &part, size, p)?;
    } else {
        let saved = std::fs::read(&meta).ok().and_then(|b| serde_json::from_slice::<State>(&b).ok()).filter(|s| s.size == size && part.exists());
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(saved.is_none()).open(&part)?;
        set_sparse(&file, true);
        file.set_len(size)?;
        let mut parts = saved.map(|s| s.parts).unwrap_or_else(|| {
            let piece = (size / (connections.max(1) as u64 * 4)).clamp(8 << 20, 64 << 20);
            (0..size.div_ceil(piece)).map(|i| Part { pos: i * piece, end: ((i + 1) * piece).min(size) }).collect()
        });
        parts.sort_by_key(|x| x.pos);
        let done = AtomicU64::new(size - parts.iter().map(|x| x.end - x.pos).sum::<u64>());
        let queue = Mutex::new(parts.into_iter().filter(|x| x.pos < x.end).rev().collect::<Vec<_>>());
        let active: Vec<Mutex<Option<Part>>> = (0..connections.clamp(1, 16)).map(|_| Mutex::new(None)).collect();
        let error: Mutex<Option<anyhow::Error>> = Mutex::new(None);
        let save = || {
            let mut parts = queue.lock().unwrap().clone();
            parts.extend(active.iter().filter_map(|a| *a.lock().unwrap()));
            if let Ok(b) = serde_json::to_vec(&State { size, parts }) {
                let _ = std::fs::write(&meta, b);
            }
        };
        std::thread::scope(|s| {
            let mut hs = vec![];
            for slot in &active {
                let (c, file, queue, done, error, url) = (&c, &file, &queue, &done, &error, &final_url);
                hs.push(s.spawn(move || {
                    let mut buf = vec![0u8; 1 << 20];
                    loop {
                        {
                            let mut q = queue.lock().unwrap();
                            let Some(next) = q.pop() else { break };
                            *slot.lock().unwrap() = Some(next);
                        }
                        let mut tries = 0;
                        loop {
                            let cur = slot.lock().unwrap().unwrap();
                            if cur.pos >= cur.end {
                                break;
                            }
                            if p.cancelled() || error.lock().unwrap().is_some() {
                                return;
                            }
                            let r = (|| -> Result<()> {
                                let mut resp = c.get(url).header(RANGE, format!("bytes={}-{}", cur.pos, cur.end - 1)).send()?;
                                if resp.status().as_u16() != 206 {
                                    bail!("The server answered {}", resp.status());
                                }
                                let mut pos = cur.pos;
                                while pos < cur.end {
                                    p.check()?;
                                    let want = ((cur.end - pos) as usize).min(buf.len());
                                    let mut n = 0;
                                    let mut failed = None;
                                    while n < want {
                                        match resp.read(&mut buf[n..want]) {
                                            Ok(0) => {
                                                failed = Some(anyhow::anyhow!("The connection closed early"));
                                                break;
                                            }
                                            Ok(k) => n += k,
                                            Err(e) => {
                                                failed = Some(e.into());
                                                break;
                                            }
                                        }
                                    }
                                    write_all_at(file, &buf[..n], pos)?;
                                    pos += n as u64;
                                    slot.lock().unwrap().as_mut().unwrap().pos = pos;
                                    let d = done.fetch_add(n as u64, Ordering::Relaxed) + n as u64;
                                    p.set(d, size);
                                    if let Some(e) = failed {
                                        return Err(e);
                                    }
                                }
                                Ok(())
                            })();
                            match r {
                                Ok(()) => break,
                                Err(e) => {
                                    if p.cancelled() {
                                        return;
                                    }
                                    tries += 1;
                                    if tries > 6 {
                                        *error.lock().unwrap() = Some(e);
                                        return;
                                    }
                                    std::thread::sleep(Duration::from_secs(tries));
                                }
                            }
                        }
                        *slot.lock().unwrap() = None;
                    }
                }));
            }
            let mut tick = 0;
            while hs.iter().any(|h| !h.is_finished()) {
                std::thread::sleep(Duration::from_millis(200));
                tick += 1;
                if tick % 10 == 0 {
                    save();
                }
            }
        });
        save();
        file.sync_all()?;
        p.check()?;
        if let Some(e) = error.into_inner().unwrap() {
            return Err(e);
        }
        set_sparse(&file, false);
    }
    let _ = std::fs::remove_file(dest);
    std::fs::rename(&part, dest)?;
    let _ = std::fs::remove_file(&meta);
    Ok(())
}

fn single(c: &Client, url: &str, part: &Path, size: u64, p: &Progress) -> Result<()> {
    use std::io::Write;
    let mut r = c.get(url).send()?.error_for_status()?;
    let mut f = std::fs::File::create(part)?;
    let mut buf = vec![0u8; 256 << 10];
    let mut done = 0;
    loop {
        p.check()?;
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n])?;
        done += n as u64;
        p.set(done, size.max(done));
    }
    if size > 0 && done != size {
        bail!("The download ended early");
    }
    Ok(())
}

pub fn discard(dest: &Path) {
    let _ = std::fs::remove_file(sidecar(dest, ".rbpart"));
    let _ = std::fs::remove_file(sidecar(dest, ".rbpart.json"));
}
