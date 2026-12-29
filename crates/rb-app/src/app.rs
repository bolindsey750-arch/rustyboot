use crate::browse::Browse;
use crate::pages::Tools;
use crate::theme::*;
use crate::{helper, platform};
use eframe::egui::{self, Align, Align2, Color32, FontId, Layout, Margin, Rect, RichText, Sense, Stroke, StrokeKind, Ui, ViewportCommand, pos2, vec2};
use rb_core::disk::{self, Drive};
use rb_core::fat32::Scheme;
use rb_core::image::{self as disk_image, Image, Kind};
use rb_core::job::{Job, Mode, Op, Progress};
use rb_core::settings::{Settings, ThemeChoice};
use rb_core::usb::{self, Advice};
use rb_core::util::{fmt_duration, fmt_size, fmt_speed};
use rb_core::write::uses_files;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Launch {
    pub image: Option<PathBuf>,
    pub shot: Option<String>,
    pub page: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Create,
    Browse,
    Library,
    Tools,
    Log,
    Settings,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Page::Create => "Create drive",
            Page::Browse => "Browse ISOs",
            Page::Library => "My ISOs",
            Page::Tools => "Drive tools",
            Page::Log => "Log",
            Page::Settings => "Settings",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Page::Create => "usb",
            Page::Browse => "globe",
            Page::Library => "disc",
            Page::Tools => "wrench",
            Page::Log => "scroll-text",
            Page::Settings => "settings",
        }
    }
}

pub type Task = Box<dyn FnOnce(&mut App) + Send>;

struct Toast {
    text: String,
    error: bool,
    at: Instant,
}

pub struct Running {
    pub p: Progress,
    speed_key: Option<String>,
    measured: f64,
    pub title: String,
    pub finished: bool,
}

pub struct App {
    pub ctx: egui::Context,
    pub t: Theme,
    pub s: Settings,
    saved: Settings,
    pub page: Page,
    pub drives: Vec<Drive>,
    pub drive: Option<String>,
    drive_rx: Receiver<Vec<Drive>>,
    drive_tx: Sender<bool>,
    pub image: Option<Image>,
    pub loading_image: bool,
    pub mode: Mode,
    pub scheme: Scheme,
    pub label: String,
    pub job: Option<Running>,
    pub confirm: Option<(Job, String)>,
    pub log: Vec<String>,
    pub browse: Browse,
    pub tools: Tools,
    toasts: Vec<Toast>,
    tx: Sender<Task>,
    rx: Receiver<Task>,
    awake: Option<keepawake::KeepAwake>,
    glass_ok: bool,
    applied: Option<(bool, [u8; 3], bool, u32)>,
    shot: Option<(String, u32)>,
    logo: egui::TextureHandle,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, launch: Launch) -> App {
        let ctx = cc.egui_ctx.clone();
        egui_extras::install_image_loaders(&ctx);
        load_fonts(&ctx);
        let s = Settings::load();
        let (tx, rx) = channel();

        #[cfg(windows)]
        let glass_ok = {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let ok = window_vibrancy::apply_mica(cc, Some(true)).is_ok();
            if let Ok(RawWindowHandle::Win32(h)) = cc.window_handle().map(|h| h.as_raw()) {
                platform::frame::apply(h.hwnd.get());
            }
            ok
        };
        #[cfg(not(windows))]
        let glass_ok = false;

        let (dtx, drive_rx) = channel();
        let (drive_tx, crx) = channel::<bool>();
        let c = ctx.clone();
        let mut ext = s.show_external;
        std::thread::spawn(move || {
            let mut last = None;
            loop {
                let v = disk::list(ext);
                if last.as_ref() != Some(&v) {
                    last = Some(v.clone());
                    if dtx.send(v).is_err() {
                        return;
                    }
                    c.request_repaint();
                }
                match crx.recv_timeout(Duration::from_secs(2)) {
                    Ok(e) => ext = e,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => return,
                }
            }
        });

        let logo = ctx.load_texture("logo", egui::ColorImage::from_rgba_unmultiplied([64, 64], &platform::app_icon(64)), egui::TextureOptions::LINEAR);
        let page = match launch.page.as_deref() {
            Some("browse") => Page::Browse,
            Some("library") => Page::Library,
            Some("tools") => Page::Tools,
            Some("settings") => Page::Settings,
            _ => Page::Create,
        };
        let mut app = App {
            ctx,
            t: Theme::new(true, s.accent, false),
            saved: s.clone(),
            s,
            page,
            drives: vec![],
            drive: None,
            drive_rx,
            drive_tx,
            image: None,
            loading_image: false,
            mode: Mode::Auto,
            scheme: Scheme::Gpt,
            label: String::new(),
            job: None,
            confirm: None,
            log: vec![format!("rustyboot {}", env!("CARGO_PKG_VERSION"))],
            browse: Browse::default(),
            tools: Tools::default(),
            toasts: vec![],
            tx,
            rx,
            awake: None,
            glass_ok,
            applied: None,
            shot: launch.shot.map(|p| (p, 0)),
            logo,
        };
        if let Some(p) = launch.image {
            app.load_image(p);
        }
        app.browse.refresh_library(&app.s.iso_dir);
        if app.shot.is_some() && app.page == Page::Browse {
            app.open_os("ubuntu");
        }
        app
    }

    pub fn spawn(&self, f: impl FnOnce() -> Task + Send + 'static) {
        let (tx, c) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(f());
            c.request_repaint();
        });
    }

    pub fn toast(&mut self, text: impl Into<String>, error: bool) {
        let text = text.into();
        self.log.push(text.clone());
        self.toasts.push(Toast { text, error, at: Instant::now() });
    }

    pub fn load_image(&mut self, p: PathBuf) {
        self.loading_image = true;
        self.spawn(move || {
            let r = disk_image::inspect(&p);
            Box::new(move |a: &mut App| {
                a.loading_image = false;
                match r {
                    Ok(i) => {
                        a.log.push(format!("Opened {} ({})", i.path.display(), fmt_size(i.file_size)));
                        a.label = rb_core::fat32::clean_label(&i.label);
                        a.mode = Mode::Auto;
                        a.image = Some(i);
                    }
                    Err(e) => a.toast(format!("{e:#}"), true),
                }
            })
        });
    }

    pub fn pick_image(&mut self) {
        let mut d = rfd::FileDialog::new().add_filter("Disk images", disk_image::EXTENSIONS).add_filter("All files", &["*"]);
        if self.s.iso_dir.is_dir() {
            d = d.set_directory(&self.s.iso_dir);
        }
        if let Some(p) = d.pick_file() {
            self.load_image(p);
        }
    }

    pub fn selected(&self) -> Option<&Drive> {
        let id = self.drive.as_ref()?;
        self.drives.iter().find(|d| &d.id == id)
    }

    pub fn busy(&self) -> bool {
        self.job.as_ref().is_some_and(|j| !j.finished)
    }

    pub fn ask(&mut self, op: Op, title: &str) {
        let Some(d) = self.selected().cloned() else {
            self.toast("Choose a drive first", true);
            return;
        };
        let job = Job { drive: d, op };
        if matches!(job.op, Op::Backup { .. }) {
            self.start(job, title.into());
        } else {
            self.confirm = Some((job, title.into()));
        }
    }

    fn start(&mut self, job: Job, title: String) {
        let c = self.ctx.clone();
        let speed_key = if matches!(job.op, Op::Write { .. }) { usb::speed_key(&job.drive) } else { None };
        let p = helper::start(job, move || c.request_repaint());
        self.job = Some(Running { p, title, finished: false, speed_key, measured: 0.0 });
    }

    fn poll(&mut self) {
        while let Ok(t) = self.rx.try_recv() {
            t(self);
        }
        while let Ok(mut v) = self.drive_rx.try_recv() {
            if self.shot.is_some() && v.is_empty() {
                // Screenshots for the README show a sample drive.
                v.push(Drive { id: "demo".into(), name: "SanDisk Ultra".into(), serial: String::new(), size: 32_000_000_000, sector: 512, bus: "USB".into(), removable: true, volumes: vec!["USB E:".into()], file: false, usb: Some(usb::Link { current: 5000, device: 5000, port: 5000, best: 5000 }) });
            }
            self.drives = v;
            if self.selected().is_none() {
                self.drive = self.drives.first().map(|d| d.id.clone());
            }
        }
        if let Some(j) = &mut self.job {
            if !j.finished {
                let st = j.p.status();
                if st.stage == "Writing" && st.speed > 0.0 && st.done > 64 << 20 {
                    j.measured = st.speed;
                }
                if let Some(r) = st.result {
                    j.finished = true;
                    if let (Some(k), Ok(_)) = (j.speed_key.take(), &r) {
                        if j.measured > 0.0 {
                            self.s.speeds.insert(k, j.measured as u64);
                        }
                    }
                    self.log.extend(st.log);
                    match r {
                        Ok(m) => {
                            if self.s.notifications {
                                platform::notify("rustyboot", &m);
                            }
                            self.toast(m, false);
                        }
                        Err(m) => self.toast(m, true),
                    }
                    let _ = self.drive_tx.send(self.s.show_external);
                }
            }
        }
        self.poll_downloads();
    }

    fn apply_theme(&mut self, frame: &eframe::Frame) {
        let dark = match self.s.theme {
            ThemeChoice::Dark => true,
            ThemeChoice::Light => false,
            ThemeChoice::System => self.ctx.system_theme().is_none_or(|t| t == egui::Theme::Dark),
        };
        let glass = self.glass_ok && self.s.glass;
        let key = (dark, self.s.accent, glass, (self.s.ui_scale * 100.0) as u32);
        if self.applied == Some(key) {
            return;
        }
        #[cfg(windows)]
        {
            if self.glass_ok {
                let _ = if glass { window_vibrancy::apply_mica(frame, Some(dark)) } else { window_vibrancy::clear_mica(frame) };
            }
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(RawWindowHandle::Win32(h)) = frame.window_handle().map(|h| h.as_raw()) {
                platform::frame::theme(h.hwnd.get(), dark);
            }
        }
        #[cfg(not(windows))]
        let _ = frame;
        self.t = Theme::new(dark, self.s.accent, glass);
        self.t.apply(&self.ctx);
        self.ctx.set_zoom_factor(self.s.ui_scale.clamp(0.75, 1.6));
        self.applied = Some(key);
    }

    fn titlebar(&mut self, ui: &mut Ui) {
        let t = self.t;
        let full = ui.max_rect();
        let drag = ui.interact(full, ui.id().with("drag"), Sense::click_and_drag());
        if cfg!(windows) {
            if drag.drag_started() {
                self.ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            if drag.double_clicked() {
                let m = self.ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                self.ctx.send_viewport_cmd(ViewportCommand::Maximized(!m));
            }
        }
        ui.horizontal_centered(|ui| {
            ui.add_space(14.0);
            ui.add(egui::Image::new(&self.logo).fit_to_exact_size(vec2(18.0, 18.0)));
            ui.label(RichText::new("rustyboot").family(strong()).color(t.text));
            if cfg!(windows) {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let max = self.ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                    for (k, ic) in [(0, "x"), (1, if max { "copy" } else { "square" }), (2, "minus")] {
                        let (r, resp) = ui.allocate_exact_size(vec2(42.0, 40.0), Sense::click());
                        let mut c = t.text;
                        if resp.hovered() {
                            if k == 0 {
                                ui.painter().rect_filled(r, 0.0, Color32::from_rgb(0xC4, 0x2B, 0x1C));
                                c = Color32::WHITE;
                            } else {
                                ui.painter().rect_filled(r, 0.0, t.hover);
                            }
                        }
                        paint_icon(ui, ic, r.center(), if k == 1 { 11.0 } else { 14.0 }, c);
                        if resp.clicked() {
                            self.ctx.send_viewport_cmd(match k {
                                0 => ViewportCommand::Close,
                                1 => ViewportCommand::Maximized(!max),
                                _ => ViewportCommand::Minimized(true),
                            });
                        }
                    }
                });
            }
        });
    }

    fn side_item(&mut self, ui: &mut Ui, p: Page, color: Color32, count: usize) {
        let t = self.t;
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
        if self.page == p {
            ui.painter().rect(r, 8.0, t.selected, Stroke::new(1.0_f32, t.border), StrokeKind::Inside);
        } else if resp.hovered() {
            ui.painter().rect_filled(r, 8.0, t.hover);
        }
        paint_icon(ui, p.icon(), pos2(r.left() + 18.0, r.center().y), 16.0, color);
        text_at(ui, pos2(r.left() + 36.0, r.center().y), Align2::LEFT_CENTER, p.title(), r.width() - 70.0, FontId::proportional(13.5), t.text);
        if count > 0 {
            text_at(ui, pos2(r.right() - 10.0, r.center().y), Align2::RIGHT_CENTER, &count.to_string(), 40.0, FontId::proportional(12.0), t.faint);
        }
        if resp.clicked() {
            self.page = p;
            if p == Page::Library {
                self.browse.refresh_library(&self.s.iso_dir);
            }
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let t = self.t;
        ui.spacing_mut().item_spacing.y = 2.0;
        let head = |ui: &mut Ui, s: &str| {
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.label(RichText::new(s).size(11.5).color(t.faint));
            });
            ui.add_space(2.0);
        };
        self.side_item(ui, Page::Create, t.accent, 0);
        head(ui, "Images");
        self.side_item(ui, Page::Browse, t.accent, self.browse.active());
        self.side_item(ui, Page::Library, t.accent, self.browse.library.len());
        head(ui, "Drive");
        self.side_item(ui, Page::Tools, t.muted, 0);
        self.side_item(ui, Page::Log, t.muted, 0);

        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            self.side_item(ui, Page::Settings, t.muted, 0);
            ui.add_space(6.0);
            if let Some(j) = &self.job {
                if !j.finished && self.page != Page::Create {
                    let st = j.p.status();
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
                    ui.painter().rect(r, 8.0, t.card, Stroke::new(1.0_f32, t.border), StrokeKind::Inside);
                    text_at(ui, pos2(r.left() + 10.0, r.top() + 15.0), Align2::LEFT_CENTER, &format!("{}  {:.0}%", st.stage, st.frac() * 100.0), r.width() - 20.0, FontId::proportional(12.0), t.text);
                    bar(ui, &t, Rect::from_min_size(pos2(r.left() + 10.0, r.bottom() - 14.0), vec2(r.width() - 20.0, 4.0)), st.frac(), t.accent);
                    if resp.clicked() {
                        self.page = Page::Create;
                    }
                }
            }
        });
    }

    pub fn drive_picker(&mut self, ui: &mut Ui) {
        let t = self.t;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Drive").family(strong()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, &t, "refresh-cw", "Refresh drives", true).clicked() {
                    let _ = self.drive_tx.send(self.s.show_external);
                }
            });
        });
        if self.drives.is_empty() {
            card(ui, &t, |ui| {
                icon_row(ui, "usb", 22.0, t.faint, |ui| {
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.label("No USB drive found");
                        muted(ui, &t, "Plug in a USB flash drive or SD card. Internal drives are never shown.");
                    });
                });
            });
            return;
        }
        let busy = self.busy();
        for d in self.drives.clone() {
            let on = self.drive.as_ref() == Some(&d.id);
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
            let stroke = if on { Stroke::new(1.5_f32, t.accent) } else { Stroke::new(1.0_f32, t.border) };
            ui.painter().rect(r, 8.0, if on { t.accent.gamma_multiply(0.12) } else if resp.hovered() { t.hover } else { t.card }, stroke, StrokeKind::Inside);
            paint_icon(ui, if d.removable { "usb" } else { "hard-drive" }, pos2(r.left() + 24.0, r.center().y), 20.0, if on { t.accent } else { t.muted });
            text_at(ui, pos2(r.left() + 46.0, r.top() + 17.0), Align2::LEFT_CENTER, &d.name, r.width() - 160.0, FontId::new(13.5, strong()), t.text);
            let bus = match d.usb {
                Some(l) if l.device > l.current => format!("{}  ·  supports {}", usb::label(l.current), usb::name(l.device)),
                Some(l) => usb::label(l.current),
                None => d.bus.clone(),
            };
            let sub = if d.volumes.is_empty() { bus } else { format!("{bus}  ·  {}", d.volumes.join(", ")) };
            text_at(ui, pos2(r.left() + 46.0, r.top() + 35.0), Align2::LEFT_CENTER, &sub, r.width() - 160.0, FontId::proportional(12.0), t.muted);
            text_at(ui, pos2(r.right() - 14.0, r.center().y), Align2::RIGHT_CENTER, &fmt_size(d.size), 100.0, FontId::proportional(13.0), t.muted);
            if resp.clicked() && !busy {
                self.drive = Some(d.id);
            }
        }
        if self.page == Page::Create && !busy {
            self.usb_advice(ui);
        }
    }

    fn usb_advice(&self, ui: &mut Ui) {
        let t = self.t;
        let Some(d) = self.selected() else { return };
        let Some(l) = d.usb else { return };
        let Some(a) = l.advice() else { return };
        let now = usb::throughput(l.current);
        let then = usb::throughput(a.target());
        let measured = usb::speed_key(d).and_then(|k| self.s.speeds.get(&k)).map(|s| *s as f32 / 1e6);
        let gain = if a.gain() >= 10.0 { format!("{:.0}×", a.gain()) } else { format!("{:.1}×", a.gain()) };
        let title = match a {
            Advice::Port { .. } => format!("A faster USB port could speed this up by up to {gain}"),
            Advice::Cable { .. } => format!("This drive is running slower than its port allows"),
        };
        let how = match a {
            Advice::Port { speed, .. } => format!(
                "This drive supports {} but is connected at {}. Plug it into a {} port on this computer to raise the limit from about {now:.0} MB/s to {then:.0} MB/s.",
                usb::name(l.device),
                usb::label(l.current),
                usb::name(speed)
            ),
            Advice::Cable { speed, .. } => format!(
                "The drive and this port both support {}, but they connected at {}. Try another cable or remove any adapter to reach up to {then:.0} MB/s.",
                usb::name(speed),
                usb::label(l.current)
            ),
        };
        let note = match measured {
            Some(m) if m < now * 0.6 => format!("Last time this drive wrote at {m:.0} MB/s, below this connection's limit, so a faster link may not help much."),
            Some(m) => format!("Last time this drive wrote at {m:.0} MB/s on this connection."),
            None => "The actual speed also depends on the drive's memory.".into(),
        };
        ui.add_space(6.0);
        egui::Frame::new().fill(t.warn.gamma_multiply(0.1)).stroke(Stroke::new(1.0_f32, t.warn.gamma_multiply(0.5))).corner_radius(8).inner_margin(12).show(ui, |ui| {
            ui.set_width(ui.available_width());
            icon_row(ui, "triangle-alert", 18.0, t.warn, |ui| {
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(title).family(strong()).color(t.text));
                    muted(ui, &t, how);
                    muted(ui, &t, note);
                });
            });
        });
    }

    fn create_page(&mut self, ui: &mut Ui) {
        let t = self.t;
        let full = ui.max_rect();
        let footer = Rect::from_min_max(pos2(full.left(), full.bottom() - if self.job.is_some() { 112.0 } else { 64.0 }), full.max);
        let body = Rect::from_min_max(full.min, pos2(full.right(), footer.top()));
        ui.painter().hline(full.x_range(), footer.top(), Stroke::new(1.0_f32, t.border));

        ui.scope_builder(egui::UiBuilder::new().id_salt("create").max_rect(body.shrink2(vec2(24.0, 16.0))), |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.heading("Create a bootable drive");
                muted(ui, &t, "Pick a drive and an operating system image.");
                ui.add_space(10.0);
                let busy = self.busy();
                ui.add_enabled_ui(!busy, |ui| {
                    self.drive_picker(ui);
                    ui.add_space(12.0);
                    ui.label(RichText::new("Image").family(strong()));
                    ui.add_space(4.0);
                    self.image_card(ui);
                    if self.image.is_some() {
                        ui.add_space(12.0);
                        self.options(ui);
                    }
                });
                ui.add_space(8.0);
            });
        });
        ui.scope_builder(egui::UiBuilder::new().id_salt("footer").max_rect(footer.shrink2(vec2(24.0, 12.0))), |ui| self.footer(ui));
    }

    fn image_card(&mut self, ui: &mut Ui) {
        let t = self.t;
        if self.loading_image {
            card(ui, &t, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading image…");
                });
            });
            return;
        }
        let Some(img) = self.image.clone() else {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 150.0), Sense::click());
            ui.painter().rect(r, 10.0, if resp.hovered() { t.hover } else { t.card }, Stroke::new(1.0_f32, if resp.hovered() { t.accent } else { t.border }), StrokeKind::Inside);
            paint_icon(ui, "disc", pos2(r.center().x, r.top() + 38.0), 30.0, t.accent);
            text_at(ui, pos2(r.center().x, r.top() + 72.0), Align2::CENTER_CENTER, "Drop an ISO here or click to choose one", r.width() - 20.0, FontId::new(14.0, strong()), t.text);
            let b = Rect::from_center_size(pos2(r.center().x, r.top() + 112.0), vec2(170.0, 30.0));
            let br = ui.put(b, egui::Button::new("Browse ISOs online").fill(t.field).stroke(Stroke::new(1.0_f32, t.border)).corner_radius(6));
            if br.clicked() {
                self.page = Page::Browse;
            } else if resp.clicked() {
                self.pick_image();
            }
            return;
        };
        card(ui, &t, |ui| {
            icon_row(ui, "disc", 24.0, t.accent, |ui| {
                ui.add_space(6.0);
                let w = ui.available_width() - 140.0;
                ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let name = img.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    ui.add(egui::Label::new(RichText::new(name).family(strong())).truncate());
                    let kind = match img.kind {
                        Kind::Windows => "Windows installer",
                        Kind::Uefi => "UEFI boot image",
                        Kind::Raw => "Disk image",
                    };
                    let mut sub = format!("{kind}  ·  {}", fmt_size(img.file_size));
                    if img.compression != disk_image::Compression::None {
                        sub += &format!("  ·  {} compressed", img.compression.label());
                        if let Some(s) = img.size {
                            sub += &format!(", {} unpacked", fmt_size(s));
                        }
                    }
                    if let Some(w) = &img.windows {
                        sub += &format!("  ·  {}", w.arch);
                        if w.build > 0 {
                            sub += &format!("  ·  build {}", w.build);
                        }
                    }
                    muted(ui, &t, sub);
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, &t, "x", "Remove image", true).clicked() {
                        self.image = None;
                    }
                    if button(ui, &t, "Change").clicked() {
                        self.pick_image();
                    }
                });
            });
        });
    }

    fn options(&mut self, ui: &mut Ui) {
        let t = self.t;
        let Some(img) = self.image.clone() else { return };
        let files = uses_files(&img, self.mode);
        ui.label(RichText::new("Options").family(strong()));
        ui.add_space(4.0);
        card(ui, &t, |ui| {
            let wide = files && ui.available_width() >= 760.0;
            let mut n = 0;
            let mut next = |ui: &mut Ui| {
                n += 1;
                if !wide || n % 2 == 0 {
                    ui.end_row();
                }
            };
            egui::Grid::new("opts").num_columns(if wide { 4 } else { 2 }).spacing(vec2(18.0, 10.0)).show(ui, |ui| {
                if img.compression == disk_image::Compression::None {
                    ui.label("Write mode");
                    let auto = if img.kind == Kind::Raw { "Automatic (exact copy)" } else { "Automatic (FAT32 files)" };
                    let name = |m| match m {
                        Mode::Auto => auto,
                        Mode::Raw => "Exact copy (DD)",
                        Mode::Files => "Copy files to FAT32",
                    };
                    egui::ComboBox::from_id_salt("mode").width(220.0).selected_text(name(self.mode)).show_ui(ui, |ui| {
                        for m in [Mode::Auto, Mode::Raw, Mode::Files] {
                            ui.selectable_value(&mut self.mode, m, name(m));
                        }
                    });
                    next(ui);
                }
                if files {
                    ui.label("Partition scheme");
                    scheme_picker(ui, "scheme", &mut self.scheme);
                    next(ui);
                    ui.label("Volume label");
                    field(ui, &mut self.label, "RUSTYBOOT", 220.0);
                    next(ui);
                }
                ui.label("Verify after writing");
                toggle(ui, &t, &mut self.s.verify);
                ui.end_row();
            });
        });
        if files && img.windows.is_some() {
            ui.add_space(12.0);
            ui.label(RichText::new("Windows setup").family(strong()));
            ui.add_space(4.0);
            card(ui, &t, |ui| {
                let w = &mut self.s.windows;
                let row = |ui: &mut Ui, v: &mut bool, title: &str| {
                    ui.horizontal(|ui| {
                        toggle(ui, &t, v);
                        ui.label(title);
                    });
                };
                let cols = if ui.available_width() >= 720.0 { 2 } else { 1 };
                ui.columns(cols, |c| {
                    let last = cols - 1;
                    row(&mut c[0], &mut w.bypass_checks, "Skip TPM, Secure Boot and RAM checks");
                    row(&mut c[0], &mut w.no_online_account, "Skip the online Microsoft account");
                    row(&mut c[0], &mut w.no_telemetry, "Skip privacy questions");
                    row(&mut c[last], &mut w.no_bitlocker, "Turn off automatic BitLocker encryption");
                    row(&mut c[last], &mut w.debloat, "Turn off Copilot, ads and bundled extras");
                    c[last].horizontal(|ui| {
                        toggle(ui, &t, &mut w.local_user);
                        ui.label("Create a local account");
                        if w.local_user {
                            field(ui, &mut w.username, "Username", 120.0);
                        }
                    });
                });
                if w.local_user && !w.username.is_empty() && rb_core::unattend::clean_user(&w.username).is_none() {
                    ui.label(RichText::new("Windows does not allow that account name").size(12.0).color(t.warn));
                }
            });
        }
    }

    fn footer(&mut self, ui: &mut Ui) {
        let t = self.t;
        if let Some(j) = &self.job {
            let st = j.p.status();
            let mut close = false;
            ui.horizontal(|ui| {
                match &st.result {
                    Some(Ok(m)) => {
                        icon(ui, "circle-check", 16.0, t.good);
                        ui.label(RichText::new(m).family(strong()));
                    }
                    Some(Err(m)) => {
                        icon(ui, "circle-alert", 16.0, t.bad);
                        ui.add(egui::Label::new(RichText::new(m).color(t.bad)).truncate());
                    }
                    None => {
                        ui.label(RichText::new(format!("{}  ·  {}", j.title, st.stage)).family(strong()));
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if st.result.is_some() {
                        close = button(ui, &t, "Done").clicked();
                    } else if button(ui, &t, "Cancel").clicked() {
                        j.p.cancel();
                    }
                });
            });
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
            let (frac, color) = match &st.result {
                Some(Ok(_)) => (1.0, t.good),
                Some(Err(_)) => (st.frac(), t.bad),
                None => (st.frac(), t.accent),
            };
            bar(ui, &t, r, frac, color);
            ui.horizontal(|ui| {
                if st.result.is_none() {
                    let mut s = if st.total > 0 { format!("{} of {}", fmt_size(st.done), fmt_size(st.total)) } else { "Preparing…".into() };
                    if st.speed > 0.0 {
                        s += &format!("  ·  {}", fmt_speed(st.speed));
                    }
                    if let Some(e) = st.eta() {
                        s += &format!("  ·  {} left", fmt_duration(e));
                    }
                    muted(ui, &t, s);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(180.0, 22.0), Sense::hover());
                        sparkline(ui, r, &st.history, t.accent);
                    });
                }
            });
            if close {
                self.job = None;
            }
            return;
        }
        ui.horizontal_centered(|ui| {
            let d = self.selected().cloned();
            let img = self.image.clone();
            let mut problem = None;
            if let (Some(d), Some(i)) = (&d, &img) {
                let need = i.size.unwrap_or(i.file_size);
                if need > d.size {
                    problem = Some(format!("This image needs {} but the drive holds {}", fmt_size(need), fmt_size(d.size)));
                }
            }
            let ready = d.is_some() && img.is_some() && problem.is_none();
            match (&problem, &d, &img) {
                (Some(p), ..) => {
                    ui.label(RichText::new(p).color(t.bad));
                }
                (None, Some(d), Some(_)) => muted(ui, &t, format!("Everything on {} will be erased.", d.name)),
                (None, None, _) => muted(ui, &t, "Connect a drive to continue."),
                _ => muted(ui, &t, "Choose an image to continue."),
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(ready, |ui| {
                    if primary(ui, &t, "  Create drive  ").clicked() {
                        if let Some(i) = img {
                            let op = Op::Write { image: i.path, mode: self.mode, scheme: self.scheme, label: self.label.clone(), verify: self.s.verify, windows: self.s.windows.clone() };
                            self.ask(op, "Creating drive");
                        }
                    }
                });
            });
        });
    }

    fn confirm_ui(&mut self, ctx: &egui::Context) {
        let Some((job, title)) = self.confirm.clone() else { return };
        let t = self.t;
        let mut go = false;
        let mut cancel = false;
        let m = egui::Modal::new(egui::Id::new("confirm")).frame(egui::Frame::new().fill(t.popup).stroke(Stroke::new(1.0_f32, t.border)).corner_radius(12).inner_margin(20)).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.horizontal(|ui| {
                icon(ui, "triangle-alert", 20.0, t.warn);
                ui.label(RichText::new("Erase this drive?").family(strong()).size(16.0));
            });
            ui.add_space(8.0);
            ui.label(format!("All data on {} ({}) will be permanently deleted.", job.drive.title(), fmt_size(job.drive.size)));
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                go = primary(ui, &t, "Erase and continue").clicked();
                cancel = button(ui, &t, "Cancel").clicked();
            });
        });
        if go {
            self.confirm = None;
            self.page = Page::Create;
            self.start(job, title);
        } else if cancel || m.should_close() {
            self.confirm = None;
        }
    }

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        let t = self.t;
        self.toasts.retain(|x| x.at.elapsed() < Duration::from_secs(if x.error { 7 } else { 4 }));
        if self.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        egui::Area::new(egui::Id::new("toasts")).anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, -16.0)).order(egui::Order::Foreground).show(ctx, |ui| {
            for x in &self.toasts {
                egui::Frame::new().fill(t.popup).stroke(Stroke::new(1.0_f32, t.border)).corner_radius(10).inner_margin(12).shadow(ctx.style().visuals.popup_shadow).show(ui, |ui| {
                    ui.set_width(300.0);
                    ui.horizontal(|ui| {
                        icon(ui, if x.error { "circle-alert" } else { "circle-check" }, 16.0, if x.error { t.bad } else { t.accent });
                        ui.add(egui::Label::new(RichText::new(&x.text).size(13.0)).wrap());
                    });
                });
            }
        });
    }

    fn resize_edges(&self, ctx: &egui::Context) {
        if !cfg!(windows) || ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let Some(p) = ctx.input(|i| i.pointer.hover_pos()) else { return };
        let r = ctx.screen_rect();
        let m = 5.0;
        let (l, rt, tp, b) = (p.x < r.left() + m, p.x > r.right() - m, p.y < r.top() + m, p.y > r.bottom() - m);
        use egui::{CursorIcon as C, ResizeDirection as D};
        let dir = match (l, rt, tp, b) {
            (true, _, true, _) => (D::NorthWest, C::ResizeNwSe),
            (_, true, true, _) => (D::NorthEast, C::ResizeNeSw),
            (true, _, _, true) => (D::SouthWest, C::ResizeNeSw),
            (_, true, _, true) => (D::SouthEast, C::ResizeNwSe),
            (true, ..) => (D::West, C::ResizeHorizontal),
            (_, true, ..) => (D::East, C::ResizeHorizontal),
            (_, _, true, _) => (D::North, C::ResizeVertical),
            (_, _, _, true) => (D::South, C::ResizeVertical),
            _ => return,
        };
        ctx.set_cursor_icon(dir.1);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir.0));
        }
    }

    fn screenshot(&mut self, ctx: &egui::Context) {
        let waiting = self.loading_image || self.browse.loading();
        let Some((path, n)) = &mut self.shot else { return };
        ctx.request_repaint_after(Duration::from_millis(30));
        if !waiting || *n >= 40 {
            *n += 1;
        }
        if *n == 40 {
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));
        }
        let img = ctx.input(|i| i.events.iter().find_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }));
        if let Some(img) = img {
            let raw: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
            let _ = image::save_buffer(&*path, &raw, img.size[0] as u32, img.size[1] as u32, image::ColorType::Rgba8);
            self.shot = None;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

pub fn scheme_picker(ui: &mut Ui, id: &str, s: &mut Scheme) {
    let name = |s: Scheme| match s {
        Scheme::Gpt => "GPT (UEFI)",
        Scheme::Mbr => "MBR",
    };
    egui::ComboBox::from_id_salt(id).width(220.0).selected_text(name(*s)).show_ui(ui, |ui| {
        for v in [Scheme::Gpt, Scheme::Mbr] {
            ui.selectable_value(s, v, name(v));
        }
    });
}

impl eframe::App for App {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        if self.glass_ok && self.s.glass { [0.0; 4] } else { self.t.window.to_normalized_gamma_f32() }
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.poll();
        self.apply_theme(frame);
        let busy = self.busy() || self.browse.active() > 0;
        platform::awake(busy && self.s.prevent_sleep, &mut self.awake);

        if ctx.input(|i| i.viewport().close_requested()) && self.busy() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.toast("Cancel the current drive operation before closing", true);
        }
        if !self.busy() {
            if let Some(p) = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone())) {
                self.page = Page::Create;
                self.load_image(p);
            }
        }

        let t = self.t;
        ctx.layer_painter(egui::LayerId::background()).rect_filled(ctx.screen_rect(), 0.0, t.window);
        egui::TopBottomPanel::top("title").exact_height(42.0).frame(egui::Frame::new()).show_separator_line(false).show(ctx, |ui| self.titlebar(ui));
        egui::SidePanel::left("side")
            .exact_width(200.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().inner_margin(Margin { left: 8, right: 8, top: 4, bottom: 8 }))
            .show(ctx, |ui| self.sidebar(ui));
        egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(Margin { left: 0, right: 8, top: 0, bottom: 8 })).show(ctx, |ui| {
            let r = ui.max_rect();
            ui.painter().rect(r, 10.0, t.panel, Stroke::new(1.0_f32, t.border), StrokeKind::Inside);
            let inner = r.shrink(1.0);
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(inner));
            ui.set_clip_rect(inner);
            let ui = &mut ui;
            match self.page {
                Page::Create => self.create_page(ui),
                Page::Browse => self.browse_page(ui),
                p => {
                    ui.scope_builder(egui::UiBuilder::new().id_salt(p.title()).max_rect(inner.shrink2(vec2(24.0, 16.0))), |ui| match p {
                        Page::Library => self.library_page(ui),
                        Page::Tools => self.tools_page(ui),
                        Page::Log => self.log_page(ui),
                        _ => self.settings_page(ui),
                    });
                }
            }
        });

        self.confirm_ui(ctx);
        self.toasts_ui(ctx);
        self.resize_edges(ctx);
        self.screenshot(ctx);

        if self.s != self.saved {
            if self.s.show_external != self.saved.show_external {
                let _ = self.drive_tx.send(self.s.show_external);
            }
            self.s.save();
            self.saved = self.s.clone();
        }
        if busy || self.tools.running() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}
