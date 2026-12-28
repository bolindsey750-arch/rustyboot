use crate::job::Progress;
use crate::util::hex;
use anyhow::Result;
use sha2::Digest;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::sync_channel;

fn hasher<D: Digest + Default + Send + 'static>(name: &'static str) -> (std::sync::mpsc::SyncSender<Arc<Vec<u8>>>, std::thread::JoinHandle<(&'static str, String)>) {
    let (tx, rx) = sync_channel::<Arc<Vec<u8>>>(8);
    let h = std::thread::spawn(move || {
        let mut d = D::default();
        for c in rx {
            d.update(&c[..]);
        }
        (name, hex(&d.finalize()))
    });
    (tx, h)
}

/// Computes MD5, SHA-1, SHA-256 and SHA-512 in one pass, each on its own thread.
pub fn all(path: &Path, p: &Progress) -> Result<Vec<(String, String)>> {
    let mut f = File::open(path)?;
    let total = f.metadata()?.len();
    let (txs, hs): (Vec<_>, Vec<_>) = [hasher::<md5::Md5>("MD5"), hasher::<sha1::Sha1>("SHA-1"), hasher::<sha2::Sha256>("SHA-256"), hasher::<sha2::Sha512>("SHA-512")].into_iter().unzip();
    let mut done = 0;
    loop {
        p.check()?;
        let mut buf = vec![0; 2 << 20];
        let mut n = 0;
        while n < buf.len() {
            let k = f.read(&mut buf[n..])?;
            if k == 0 {
                break;
            }
            n += k;
        }
        if n == 0 {
            break;
        }
        buf.truncate(n);
        let c = Arc::new(buf);
        for t in &txs {
            let _ = t.send(c.clone());
        }
        done += n as u64;
        p.set(done, total);
    }
    drop(txs);
    Ok(hs.into_iter().filter_map(|h| h.join().ok()).map(|(n, v)| (n.to_string(), v)).collect())
}

pub fn sha256(path: &Path, p: &Progress) -> Result<String> {
    let mut f = File::open(path)?;
    let total = f.metadata()?.len();
    let mut d = sha2::Sha256::new();
    let mut buf = vec![0; 2 << 20];
    let mut done = 0;
    loop {
        p.check()?;
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        d.update(&buf[..n]);
        done += n as u64;
        p.set(done, total);
    }
    Ok(hex(&d.finalize()))
}
