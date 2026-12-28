//! Runs drive operations in an elevated copy of rustyboot, so the window itself needs no admin rights.

use anyhow::{Context, Result, bail};
use rb_core::job::{self, Event, Job, Progress};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;
use std::time::{Duration, Instant};

fn elevated() -> bool {
    #[cfg(windows)]
    {
        unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
    }
    #[cfg(unix)]
    {
        std::process::Command::new("id").arg("-u").output().is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
    }
}

/// Starts a job and returns its progress.
pub fn start(job: Job, wake: impl Fn() + Send + Sync + 'static) -> Progress {
    let p = Progress::with_sink(move |_| wake());
    let q = p.clone();
    std::thread::spawn(move || {
        if job.drive.file || elevated() {
            job::run(&job, &q);
        } else if let Err(e) = remote(&job, &q) {
            if let job::Op::Backup { dest } = &job.op {
                if std::fs::metadata(dest).is_ok_and(|m| m.len() == 0) {
                    let _ = std::fs::remove_file(dest);
                }
            }
            q.apply(Event::Done(Err(format!("{e:#}"))));
        }
    });
    p
}

fn remote(job: &Job, p: &Progress) -> Result<()> {
    p.stage("Waiting for permission");
    let l = TcpListener::bind("127.0.0.1:0")?;
    let port = l.local_addr()?.port();
    let token = rb_core::util::random_id();
    if let job::Op::Backup { dest } = &job.op {
        if rb_core::disk::holds(&job.drive, dest) {
            bail!("Save the backup on a different drive");
        }
        // Create the file as the current user so it stays theirs.
        std::fs::File::create(dest).with_context(|| format!("Could not create {}", dest.display()))?;
    }
    let mut child = launch(port, &token)?;
    l.set_nonblocking(true)?;
    let t0 = Instant::now();
    let stream = loop {
        match l.accept() {
            Ok((s, _)) => break s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if child.exited() {
                    bail!("Permission to write to the drive was not granted");
                }
                if t0.elapsed() > Duration::from_secs(300) {
                    bail!("Timed out waiting for permission");
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(e.into()),
        }
    };
    stream.set_nonblocking(false)?;
    let mut r = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    r.read_line(&mut line)?;
    if line.trim() != token {
        bail!("Unexpected connection");
    }
    let mut w = stream.try_clone()?;
    writeln!(w, "{}", serde_json::to_string(job)?)?;
    let q = p.clone();
    std::thread::spawn(move || {
        while q.status().result.is_none() {
            if q.cancelled() {
                let _ = writeln!(w, "cancel");
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    loop {
        line.clear();
        if r.read_line(&mut line)? == 0 {
            bail!("The drive writer stopped unexpectedly");
        }
        let e: Event = serde_json::from_str(&line)?;
        let done = matches!(e, Event::Done(_));
        p.apply(e);
        if done {
            return Ok(());
        }
    }
}

struct Child(Box<dyn FnMut() -> bool>);
impl Child {
    fn exited(&mut self) -> bool {
        (self.0)()
    }
}

#[cfg(windows)]
fn launch(port: u16, token: &str) -> Result<Child> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let exe = wide(&std::env::current_exe()?.display().to_string());
    let verb = wide("runas");
    let args = wide(&format!("--helper {port} {token}"));
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = verb.as_ptr();
    info.lpFile = exe.as_ptr();
    info.lpParameters = args.as_ptr();
    info.nShow = 0;
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        bail!("Administrator permission is needed to write to a drive");
    }
    struct H(isize);
    impl Drop for H {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0 as _) };
        }
    }
    let h = H(info.hProcess as isize);
    Ok(Child(Box::new(move || {
        let h = &h;
        unsafe { WaitForSingleObject(h.0 as _, 0) == 0 }
    })))
}

#[cfg(unix)]
fn launch(port: u16, token: &str) -> Result<Child> {
    let exe = std::env::current_exe()?;
    #[cfg(target_os = "macos")]
    let mut c = {
        let q = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
        let cmd = format!("{} --helper {port} {token}", q(&exe.display().to_string()));
        let script = format!("do shell script \"{}\" with administrator privileges", cmd.replace('\\', "\\\\").replace('"', "\\\""));
        let mut c = std::process::Command::new("osascript");
        c.args(["-e", &script]);
        c
    };
    #[cfg(not(target_os = "macos"))]
    let mut c = {
        let mut c = std::process::Command::new("pkexec");
        c.arg(&exe).args(["--helper", &port.to_string(), token]);
        c
    };
    let mut child = c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().context("Could not ask for permission to write to the drive")?;
    Ok(Child(Box::new(move || child.try_wait().is_ok_and(|s| s.is_some()))))
}

/// Entry point of the elevated helper.
pub fn serve(port: &str, token: &str) -> Result<()> {
    let port: u16 = port.parse()?;
    let mut s = TcpStream::connect(("127.0.0.1", port))?;
    writeln!(s, "{token}")?;
    let mut r = BufReader::new(s.try_clone()?);
    let mut line = String::new();
    r.read_line(&mut line)?;
    let job: Job = serde_json::from_str(&line)?;
    if job.drive.file {
        bail!("The helper only writes to drives");
    }
    let out = Mutex::new(s);
    let p = Progress::with_sink(move |e| {
        if let Ok(j) = serde_json::to_string(e) {
            let _ = writeln!(out.lock().unwrap(), "{j}");
        }
    });
    let q = p.clone();
    std::thread::spawn(move || {
        let mut l = String::new();
        let _ = r.read_line(&mut l);
        q.cancel();
    });
    job::run(&job, &p);
    Ok(())
}
