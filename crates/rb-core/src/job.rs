//! Drive operations and the progress they report.

use crate::disk::Drive;
use crate::fat32::Scheme;
use crate::unattend;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Auto,
    Raw,
    Files,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Op {
    Write { image: PathBuf, mode: Mode, scheme: Scheme, label: String, verify: bool, windows: unattend::Options },
    Format { scheme: Scheme, label: String },
    Backup { dest: PathBuf },
    Check,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    pub drive: Drive,
    pub op: Op,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Event {
    Stage(String),
    Progress { done: u64, total: u64 },
    Log(String),
    Done(Result<String, String>),
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub stage: String,
    pub done: u64,
    pub total: u64,
    pub speed: f64,
    pub history: Vec<f32>,
    pub log: Vec<String>,
    pub result: Option<Result<String, String>>,
}

impl Status {
    pub fn frac(&self) -> f32 {
        if self.total == 0 { 0.0 } else { (self.done as f64 / self.total as f64).min(1.0) as f32 }
    }
    pub fn eta(&self) -> Option<u64> {
        (self.speed > 1.0 && self.total > self.done).then(|| ((self.total - self.done) as f64 / self.speed) as u64)
    }
}

/// Shared progress for a running operation.
#[derive(Clone)]
pub struct Progress {
    inner: Arc<Mutex<Inner>>,
    cancel: Arc<AtomicBool>,
    sink: Option<Arc<dyn Fn(&Event) + Send + Sync>>,
}

struct Inner {
    s: Status,
    mark: Instant,
    mark_done: u64,
    sent: Instant,
}

impl Default for Progress {
    fn default() -> Self {
        Progress { inner: Arc::new(Mutex::new(Inner { s: Status::default(), mark: Instant::now(), mark_done: 0, sent: Instant::now() })), cancel: Default::default(), sink: None }
    }
}

impl Progress {
    pub fn with_sink(sink: impl Fn(&Event) + Send + Sync + 'static) -> Progress {
        Progress { sink: Some(Arc::new(sink)), ..Default::default() }
    }

    pub fn status(&self) -> Status {
        self.inner.lock().unwrap().s.clone()
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn check(&self) -> anyhow::Result<()> {
        if self.cancelled() { Err(anyhow::anyhow!("Cancelled")) } else { Ok(()) }
    }

    pub fn stage(&self, s: &str) {
        self.apply(Event::Stage(s.into()));
    }

    pub fn log(&self, s: impl Into<String>) {
        self.apply(Event::Log(s.into()));
    }

    pub fn set(&self, done: u64, total: u64) {
        if self.sink.is_some() {
            let mut i = self.inner.lock().unwrap();
            if i.sent.elapsed().as_millis() < 100 && done != total {
                return;
            }
            i.sent = Instant::now();
        }
        self.apply(Event::Progress { done, total });
    }

    pub fn apply(&self, e: Event) {
        if let Some(s) = &self.sink {
            s(&e);
        }
        let mut i = self.inner.lock().unwrap();
        match e {
            Event::Stage(s) => {
                i.s.log.push(s.clone());
                i.s.stage = s;
                i.s.done = 0;
                i.s.total = 0;
                i.s.speed = 0.0;
                i.mark = Instant::now();
                i.mark_done = 0;
            }
            Event::Progress { done, total } => {
                i.s.done = done;
                i.s.total = total;
                let dt = i.mark.elapsed().as_secs_f64();
                if dt >= 0.5 {
                    let now = done.saturating_sub(i.mark_done) as f64 / dt;
                    i.s.speed = if i.s.speed == 0.0 { now } else { i.s.speed * 0.6 + now * 0.4 };
                    i.s.history.push(now as f32);
                    if i.s.history.len() > 120 {
                        i.s.history.remove(0);
                    }
                    i.mark = Instant::now();
                    i.mark_done = done;
                }
            }
            Event::Log(s) => i.s.log.push(s),
            Event::Done(r) => {
                i.s.log.push(match &r {
                    Ok(m) => m.clone(),
                    Err(m) => format!("Error: {m}"),
                });
                i.s.result = Some(r);
            }
        }
    }
}

pub fn run(job: &Job, p: &Progress) {
    let r = crate::write::execute(job, p).map_err(|e| format!("{e:#}"));
    p.apply(Event::Done(r));
}
