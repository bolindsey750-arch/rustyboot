use crate::app::{App, Page};
use crate::platform;
use crate::theme::*;
use eframe::egui::{self, Align, Align2, Color32, FontId, Layout, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use rb_core::catalog::{self, CATALOG, Group, Os, Release, WindowsSession};
use rb_core::download;
use rb_core::job::{Event, Progress};
use rb_core::util::{fmt_duration, fmt_size, fmt_speed, sanitize_filename};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

enum List {
    Loading,
    Ready(Vec<Release>),
    Failed(String),
}

pub struct Download {
    pub rel: Release,
    pub dest: PathBuf,
    pub p: Progress,
    pub done: bool,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct Browse {
    query: String,
    group: Option<Group>,
    open: Option<&'static str>,
    lists: HashMap<&'static str, List>,
    windows: HashMap<&'static str, WindowsSession>,
    lang: HashMap<&'static str, usize>,
    arch: Option<String>,
    custom: String,
    pub downloads: Vec<Download>,
    pub library: Vec<(PathBuf, u64)>,
}

impl Browse {
    pub fn active(&self) -> usize {
        self.downloads.iter().filter(|d| !d.done).count()
    }

    pub fn loading(&self) -> bool {
        self.open.and_then(|o| self.lists.get(o)).is_some_and(|l| matches!(l, List::Loading))
    }

    pub fn refresh_library(&mut self, dir: &Path) {
        let mut v: Vec<_> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                let ext = p.extension()?.to_string_lossy().to_lowercase();
                if !rb_core::image::EXTENSIONS.contains(&ext.as_str()) {
                    return None;
                }
                let m = e.metadata().ok()?;
                m.is_file().then(|| (m.modified().ok(), p, m.len()))
            })
            .collect();
        v.sort_by(|a, b| b.0.cmp(&a.0));
        self.library = v.into_iter().map(|(_, p, s)| (p, s)).collect();
    }
}

fn badge(ui: &Ui, os: &Os, center: egui::Pos2, size: f32) {
    let [r, g, b] = os.color;
    let c = Color32::from_rgb(r, g, b);
    let rect = Rect::from_center_size(center, vec2(size, size));
    ui.painter().rect_filled(rect, size * 0.26, c);
    let light = (r as u32 * 3 + g as u32 * 6 + b as u32) / 10 > 170;
    let fg = if light { Color32::from_rgb(30, 30, 30) } else { Color32::WHITE };
    if os.group == Group::Windows {
        let q = size * 0.2;
        let gap = size * 0.05;
        for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
            let o = center + vec2(x * (q / 2.0 + gap / 2.0), y * (q / 2.0 + gap / 2.0));
            ui.painter().rect_filled(Rect::from_center_size(o, vec2(q, q)), 1.0, fg);
        }
        return;
    }
    let letters: String = os.name.split([' ', '!', '_']).filter_map(|w| w.chars().next()).take(2).collect::<String>().to_uppercase();
    ui.painter().text(center, Align2::CENTER_CENTER, letters, FontId::new(size * 0.38, strong()), fg);
}

impl App {
    pub fn open_os(&mut self, id: &'static str) {
        self.browse.open = Some(id);
        self.browse.arch = None;
        if matches!(self.browse.lists.get(id), Some(List::Ready(_) | List::Loading)) {
            return;
        }
        self.fetch_os(id);
    }

    fn fetch_os(&mut self, id: &'static str) {
        let Some(os) = catalog::find(id) else { return };
        self.browse.lists.insert(id, List::Loading);
        if os.is_windows() {
            self.spawn(move || {
                let r = catalog::windows_session(os);
                Box::new(move |a: &mut App| match r {
                    Ok(s) => {
                        let i = s.languages.iter().position(|l| l.name == "English").unwrap_or(0);
                        a.browse.windows.insert(id, s);
                        a.pick_language(id, i);
                    }
                    Err(e) => {
                        a.browse.lists.insert(id, List::Failed(format!("{e:#}")));
                    }
                })
            });
        } else {
            self.spawn(move || {
                let r = catalog::releases(os);
                Box::new(move |a: &mut App| a.set_list(id, r))
            });
        }
    }

    fn pick_language(&mut self, id: &'static str, i: usize) {
        let (Some(os), Some(s)) = (catalog::find(id), self.browse.windows.get(id).cloned()) else { return };
        self.browse.lang.insert(id, i);
        self.browse.lists.insert(id, List::Loading);
        self.spawn(move || {
            let r = s.links(os, &s.languages[i]);
            Box::new(move |a: &mut App| a.set_list(id, r))
        });
    }

    fn set_list(&mut self, id: &'static str, r: anyhow::Result<Vec<Release>>) {
        match r {
            Ok(v) => {
                let missing: Vec<String> = v.iter().filter(|r| r.size.is_none()).take(16).map(|r| r.url.clone()).collect();
                self.browse.lists.insert(id, List::Ready(v));
                for url in missing {
                    self.spawn(move || {
                        let size = download::size_of(&download::client(), &url);
                        Box::new(move |a: &mut App| {
                            if let Some(List::Ready(v)) = a.browse.lists.get_mut(id) {
                                if let Some(r) = v.iter_mut().find(|r| r.url == url) {
                                    r.size = size;
                                }
                            }
                        })
                    });
                }
            }
            Err(e) => {
                self.browse.lists.insert(id, List::Failed(format!("{e:#}")));
            }
        }
    }

    fn download(&mut self, rel: Release) {
        let dest = self.s.iso_dir.join(sanitize_filename(&rel.file));
        if self.browse.downloads.iter().any(|d| d.dest == dest && !d.done) {
            return;
        }
        self.browse.downloads.retain(|d| d.dest != dest);
        let c = self.ctx.clone();
        let p = Progress::with_sink(move |_| c.request_repaint());
        let (q, r, d) = (p.clone(), rel.clone(), dest.clone());
        let (conns, check) = (self.s.connections, self.s.check_downloads);
        std::thread::spawn(move || {
            q.stage("Downloading");
            let res = (|| -> anyhow::Result<String> {
                download::fetch(&r.url, &d, conns, &q)?;
                if let (true, Some(want)) = (check, &r.sha256) {
                    q.stage("Checking download");
                    let got = rb_core::checksum::sha256(&d, &q)?;
                    if !got.eq_ignore_ascii_case(want) {
                        let _ = std::fs::remove_file(&d);
                        anyhow::bail!("The downloaded file did not match its official checksum");
                    }
                }
                Ok(r.file.clone())
            })();
            q.apply(Event::Done(res.map_err(|e| format!("{e:#}"))));
        });
        self.log.push(format!("Downloading {}", rel.file));
        self.browse.downloads.insert(0, Download { rel, dest, p, done: false, error: None });
    }

    pub fn poll_downloads(&mut self) {
        let mut finished = vec![];
        for d in &mut self.browse.downloads {
            if d.done {
                continue;
            }
            if let Some(r) = d.p.status().result {
                d.done = true;
                d.error = r.as_ref().err().cloned();
                finished.push((d.rel.file.clone(), r));
            }
        }
        if finished.is_empty() {
            return;
        }
        self.browse.refresh_library(&self.s.iso_dir);
        for (name, r) in finished {
            match r {
                Ok(_) => {
                    if self.s.notifications {
                        platform::notify("ISO downloaded", &name);
                    }
                    self.toast(format!("Downloaded {name}"), false);
                }
                Err(e) if e == "Cancelled" => {}
                Err(e) => self.toast(format!("{name}: {e}"), true),
            }
        }
    }

    fn use_iso(&mut self, p: PathBuf) {
        if self.busy() {
            self.toast("Wait for the current drive operation to finish", true);
            return;
        }
        self.load_image(p);
        self.page = Page::Create;
    }

    pub fn browse_page(&mut self, ui: &mut Ui) {
        let t = self.t;
        let full = ui.max_rect();
        let open = self.browse.open.and_then(catalog::find);
        let side = if open.is_some() { (full.width() * 0.42).clamp(320.0, 420.0) } else { 0.0 };
        let left = Rect::from_min_max(full.min, pos2(full.right() - side, full.bottom()));

        ui.scope_builder(egui::UiBuilder::new().id_salt("browse").max_rect(left.shrink2(vec2(20.0, 16.0))), |ui| {
            ui.horizontal(|ui| {
                ui.heading("Browse ISOs");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    field(ui, &mut self.browse.query, "Search operating systems", 220.0);
                });
            });
            muted(ui, &t, "Download the latest official images straight from their publishers.");
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let chip = |ui: &mut Ui, label: &str, on: bool| {
                    ui.add(egui::Button::new(RichText::new(label).color(if on { Color32::WHITE } else { t.text })).fill(if on { t.accent } else { t.field }).stroke(Stroke::NONE).corner_radius(14)).clicked()
                };
                if chip(ui, "All", self.browse.group.is_none()) {
                    self.browse.group = None;
                }
                for g in Group::ALL {
                    if chip(ui, g.label(), self.browse.group == Some(g)) {
                        self.browse.group = Some(g);
                    }
                }
            });
            ui.add_space(8.0);
            let q = self.browse.query.to_lowercase();
            let list: Vec<&'static Os> = CATALOG.iter().filter(|o| self.browse.group.is_none_or(|g| g == o.group) && (q.is_empty() || o.name.to_lowercase().contains(&q) || o.desc.to_lowercase().contains(&q))).collect();
            let dl_h = if self.browse.downloads.is_empty() { 0.0 } else { (self.browse.downloads.len().min(3) as f32) * 58.0 + 8.0 };
            let h = ui.available_height() - dl_h - 44.0;
            egui::ScrollArea::vertical().id_salt("grid").max_height(h).auto_shrink([false, false]).show(ui, |ui| {
                if list.is_empty() {
                    muted(ui, &t, "Nothing matches. You can paste a direct download link below.");
                }
                let w = ui.available_width();
                let cols = ((w + 10.0) / 230.0).floor().max(1.0) as usize;
                let cw = (w - 10.0 * (cols - 1) as f32) / cols as f32;
                for row in list.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        for os in row {
                            let (r, resp) = ui.allocate_exact_size(vec2(cw, 68.0), Sense::click());
                            let on = self.browse.open == Some(os.id);
                            let stroke = if on { Stroke::new(1.5_f32, t.accent) } else { Stroke::new(1.0_f32, t.border) };
                            ui.painter().rect(r, 10.0, if resp.hovered() || on { t.hover } else { t.card }, stroke, StrokeKind::Inside);
                            badge(ui, os, pos2(r.left() + 32.0, r.center().y), 38.0);
                            text_at(ui, pos2(r.left() + 62.0, r.top() + 24.0), Align2::LEFT_CENTER, os.name, cw - 72.0, FontId::new(14.0, strong()), t.text);
                            text_at(ui, pos2(r.left() + 62.0, r.top() + 44.0), Align2::LEFT_CENTER, os.desc, cw - 72.0, FontId::proportional(12.0), t.muted);
                            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                self.open_os(os.id);
                            }
                        }
                    });
                    ui.add_space(4.0);
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let w = ui.available_width() - 110.0;
                let r = field(ui, &mut self.browse.custom, "Or paste a direct link to any ISO", w);
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if button(ui, &t, "Download").clicked() || enter {
                    let url = self.browse.custom.trim().to_string();
                    if url.starts_with("http://") || url.starts_with("https://") {
                        let file = url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("image.iso").to_string();
                        self.download(Release { name: file.clone(), arch: catalog::arch_of(&file), file, url, size: None, sha256: None });
                        self.browse.custom.clear();
                    } else {
                        self.toast("Enter a link that starts with https://", true);
                    }
                }
            });
            if dl_h > 0.0 {
                ui.add_space(6.0);
                egui::ScrollArea::vertical().id_salt("dls").max_height(dl_h).show(ui, |ui| self.downloads_ui(ui));
            }
        });

        if let Some(os) = open {
            let r = Rect::from_min_max(pos2(left.right(), full.top()), full.max);
            ui.painter().vline(r.left(), r.y_range(), Stroke::new(1.0_f32, t.border));
            ui.scope_builder(egui::UiBuilder::new().id_salt("detail").max_rect(r.shrink(18.0)), |ui| {
                ui.set_clip_rect(r);
                self.os_detail(ui, os);
            });
        }
    }

    fn os_detail(&mut self, ui: &mut Ui, os: &'static Os) {
        let t = self.t;
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
            badge(ui, os, r.center(), 44.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new(os.name).family(strong()).size(17.0));
                if ui.link(RichText::new("Official website").size(12.0)).clicked() {
                    platform::open(os.site);
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                if icon_button(ui, &t, "x", "Close", true).clicked() {
                    self.browse.open = None;
                }
                if icon_button(ui, &t, "refresh-cw", "Reload", true).clicked() {
                    self.fetch_os(os.id);
                }
            });
        });
        ui.add_space(10.0);
        if let Some(s) = self.browse.windows.get(os.id) {
            let cur = *self.browse.lang.get(os.id).unwrap_or(&0);
            let names: Vec<String> = s.languages.iter().map(|l| l.display.clone()).collect();
            let mut pick = cur;
            ui.horizontal(|ui| {
                ui.label("Language");
                egui::ComboBox::from_id_salt("lang").width(200.0).selected_text(names.get(cur).cloned().unwrap_or_default()).show_ui(ui, |ui| {
                    for (i, n) in names.iter().enumerate() {
                        ui.selectable_value(&mut pick, i, n);
                    }
                });
            });
            if pick != cur {
                self.pick_language(os.id, pick);
            }
            ui.add_space(6.0);
        }
        let list = match self.browse.lists.get(os.id) {
            Some(List::Ready(v)) => v.clone(),
            Some(List::Failed(e)) => {
                let e = e.clone();
                ui.label(RichText::new(e).color(t.bad));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if button(ui, &t, "Try again").clicked() {
                        self.fetch_os(os.id);
                    }
                    if button(ui, &t, "Open website").clicked() {
                        platform::open(os.site);
                    }
                });
                return;
            }
            _ => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    muted(ui, &t, "Finding the latest images…");
                });
                return;
            }
        };
        let mut archs: Vec<String> = vec![];
        for r in &list {
            if !archs.contains(&r.arch) {
                archs.push(r.arch.clone());
            }
        }
        if archs.len() > 1 {
            let cur = self.browse.arch.get_or_insert_with(|| archs[0].clone()).clone();
            ui.horizontal(|ui| {
                for a in &archs {
                    if ui.selectable_label(&cur == a, a).clicked() {
                        self.browse.arch = Some(a.clone());
                    }
                }
            });
            ui.add_space(4.0);
        }
        let filter = if archs.len() > 1 { self.browse.arch.clone() } else { None };
        egui::ScrollArea::vertical().id_salt("rels").auto_shrink([false, false]).show(ui, |ui| {
            for r in list.into_iter().filter(|r| filter.as_ref().is_none_or(|f| &r.arch == f)) {
                let dest = self.s.iso_dir.join(sanitize_filename(&r.file));
                let have = dest.is_file();
                let active = self.browse.downloads.iter().any(|d| d.dest == dest && !d.done);
                card(ui, &t, |ui| {
                    ui.add(egui::Label::new(RichText::new(&r.name).family(strong())).wrap());
                    let mut meta = r.arch.clone();
                    if let Some(s) = r.size {
                        meta += &format!("  ·  {}", fmt_size(s));
                    }
                    if r.sha256.is_some() {
                        meta += "  ·  SHA-256";
                    }
                    ui.horizontal(|ui| {
                        muted(ui, &t, meta);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if have {
                                if button(ui, &t, "Use").clicked() {
                                    self.use_iso(dest.clone());
                                }
                            } else if active {
                                muted(ui, &t, "Downloading");
                            } else if button(ui, &t, "Download").clicked() {
                                self.download(r.clone());
                            }
                        });
                    });
                });
            }
        });
    }

    fn downloads_ui(&mut self, ui: &mut Ui) {
        let t = self.t;
        let mut remove = None;
        let mut retry = None;
        let mut use_it = None;
        for (i, d) in self.browse.downloads.iter().enumerate() {
            let st = d.p.status();
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
            ui.painter().rect(r, 8.0, t.card, Stroke::new(1.0_f32, t.border), StrokeKind::Inside);
            text_at(ui, pos2(r.left() + 12.0, r.top() + 14.0), Align2::LEFT_CENTER, &d.rel.file, r.width() - 140.0, FontId::proportional(13.0), t.text);
            let (line, color) = match (&d.error, d.done) {
                (Some(e), _) => (if e == "Cancelled" { "Paused".to_string() } else { e.clone() }, t.bad),
                (None, true) => ("Ready to use".to_string(), t.good),
                _ => {
                    let mut s = format!("{}  ·  {} of {}", st.stage, fmt_size(st.done), fmt_size(st.total));
                    if st.speed > 0.0 {
                        s += &format!("  ·  {}", fmt_speed(st.speed));
                    }
                    if let Some(e) = st.eta() {
                        s += &format!("  ·  {} left", fmt_duration(e));
                    }
                    (s, t.muted)
                }
            };
            text_at(ui, pos2(r.left() + 12.0, r.top() + 32.0), Align2::LEFT_CENTER, &line, r.width() - 140.0, FontId::proportional(12.0), color);
            if !d.done {
                bar(ui, &t, Rect::from_min_size(pos2(r.left() + 12.0, r.bottom() - 7.0), vec2(r.width() - 24.0, 3.0)), st.frac(), t.accent);
            }
            let br = Rect::from_min_max(pos2(r.right() - 130.0, r.top()), pos2(r.right() - 8.0, r.bottom()));
            let mut c = ui.new_child(egui::UiBuilder::new().id_salt(("dl", i)).max_rect(br).layout(Layout::right_to_left(Align::Center)));
            if d.done {
                if icon_button(&mut c, &t, "x", "Dismiss", true).clicked() {
                    remove = Some(i);
                }
                if d.error.is_some() {
                    if button(&mut c, &t, "Resume").clicked() {
                        retry = Some(d.rel.clone());
                    }
                } else if button(&mut c, &t, "Use").clicked() {
                    use_it = Some(d.dest.clone());
                }
            } else if icon_button(&mut c, &t, "pause", "Pause", true).clicked() {
                d.p.cancel();
            }
        }
        if let Some(i) = remove {
            let d = self.browse.downloads.remove(i);
            if d.error.is_some() {
                download::discard(&d.dest);
            }
        }
        if let Some(r) = retry {
            self.download(r);
        }
        if let Some(p) = use_it {
            self.use_iso(p);
        }
    }

    pub fn library_page(&mut self, ui: &mut Ui) {
        let t = self.t;
        ui.horizontal(|ui| {
            ui.heading("My ISOs");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, &t, "refresh-cw", "Refresh", true).clicked() {
                    self.browse.refresh_library(&self.s.iso_dir);
                }
                if button(ui, &t, "Open folder").clicked() {
                    let _ = std::fs::create_dir_all(&self.s.iso_dir);
                    platform::open(&self.s.iso_dir);
                }
            });
        });
        muted(ui, &t, self.s.iso_dir.display().to_string());
        ui.add_space(10.0);
        if self.browse.library.is_empty() {
            card(ui, &t, |ui| {
                ui.label("No ISOs downloaded yet.");
                if button(ui, &t, "Browse ISOs").clicked() {
                    self.page = Page::Browse;
                }
            });
            return;
        }
        let mut del = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (p, size) in self.browse.library.clone() {
                card(ui, &t, |ui| {
                    icon_row(ui, "disc", 20.0, t.accent, |ui| {
                        let w = ui.available_width() - 200.0;
                        ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.add(egui::Label::new(p.file_name().unwrap_or_default().to_string_lossy()).truncate());
                            muted(ui, &t, fmt_size(size));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_button(ui, &t, "trash", "Delete file", true).clicked() {
                                del = Some(p.clone());
                            }
                            if icon_button(ui, &t, "folder-open", "Show in folder", true).clicked() {
                                platform::reveal(&p);
                            }
                            if button(ui, &t, "Use").clicked() {
                                self.use_iso(p.clone());
                            }
                        });
                    });
                });
            }
        });
        if let Some(p) = del {
            let ok = rfd::MessageDialog::new().set_title("Delete ISO").set_description(format!("Delete {}?", p.display())).set_buttons(rfd::MessageButtons::YesNo).show() == rfd::MessageDialogResult::Yes;
            if ok {
                if let Err(e) = std::fs::remove_file(&p) {
                    self.toast(e.to_string(), true);
                }
                self.browse.refresh_library(&self.s.iso_dir);
            }
        }
    }
}
