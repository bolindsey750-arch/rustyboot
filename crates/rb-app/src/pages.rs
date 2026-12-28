use crate::app::{App, scheme_picker};
use crate::platform;
use crate::theme::*;
use eframe::egui::{self, Align, Color32, Layout, RichText, Sense, Ui, vec2};
use rb_core::fat32::Scheme;
use rb_core::job::{Event, Op, Progress};
use rb_core::settings::ThemeChoice;
use std::path::PathBuf;

pub struct Tools {
    label: String,
    scheme: Scheme,
    file: Option<PathBuf>,
    hash: Option<Progress>,
    sums: Vec<(String, String)>,
    expect: String,
}

impl Default for Tools {
    fn default() -> Self {
        Tools { label: "USB".into(), scheme: Scheme::Mbr, file: None, hash: None, sums: vec![], expect: String::new() }
    }
}

impl Tools {
    pub fn running(&self) -> bool {
        self.hash.is_some()
    }
}

const ACCENTS: [[u8; 3]; 7] = [[255, 106, 26], [232, 72, 85], [214, 84, 180], [140, 100, 240], [60, 130, 240], [30, 170, 170], [70, 170, 90]];

impl App {
    fn hash_file(&mut self, p: PathBuf) {
        let c = self.ctx.clone();
        let prog = Progress::with_sink(move |_| c.request_repaint());
        self.tools.file = Some(p.clone());
        self.tools.sums.clear();
        self.tools.hash = Some(prog.clone());
        self.spawn(move || {
            let r = rb_core::checksum::all(&p, &prog);
            prog.apply(Event::Done(Ok(String::new())));
            Box::new(move |a: &mut App| {
                a.tools.hash = None;
                match r {
                    Ok(s) => a.tools.sums = s,
                    Err(e) if e.to_string() == "Cancelled" => {}
                    Err(e) => a.toast(format!("{e:#}"), true),
                }
            })
        });
    }

    pub fn tools_page(&mut self, ui: &mut Ui) {
        let t = self.t;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.heading("Drive tools");
            ui.add_space(8.0);
            self.drive_picker(ui);
            let can = self.selected().is_some() && !self.busy();
            section(ui, &t, "Maintenance");
            card(ui, &t, |ui| {
                icon_row(ui, "eraser", 18.0, t.muted, |ui| {
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label("Format as FAT32");
                        muted(ui, &t, "Erase the drive and make it a regular storage drive again.");
                    });
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    field(ui, &mut self.tools.label, "Label", 140.0);
                    scheme_picker(ui, "fmt-scheme", &mut self.tools.scheme);
                    ui.add_enabled_ui(can, |ui| {
                        if button(ui, &t, "Format").clicked() {
                            self.ask(Op::Format { scheme: self.tools.scheme, label: self.tools.label.clone() }, "Formatting");
                        }
                    });
                });
            });
            let mut backup = false;
            let mut check = false;
            setting_row(ui, &t, "file-down", "Back up drive", "Save the whole drive as an image file.", |ui| {
                ui.add_enabled_ui(can, |ui| backup = button(ui, &t, "Save image").clicked());
            });
            setting_row(ui, &t, "shield-check", "Check for bad blocks", "Writes and reads back the whole drive to find faults and fake capacities. Erases the drive.", |ui| {
                ui.add_enabled_ui(can, |ui| check = button(ui, &t, "Check").clicked());
            });
            if backup {
                if let Some(dest) = rfd::FileDialog::new().set_file_name("drive.img").add_filter("Disk image", &["img"]).save_file() {
                    self.ask(Op::Backup { dest }, "Backing up");
                    self.page = crate::app::Page::Create;
                }
            }
            if check {
                self.ask(Op::Check, "Checking drive");
            }

            section(ui, &t, "Checksums");
            card(ui, &t, |ui| {
                ui.horizontal(|ui| {
                    icon(ui, "hash", 18.0, t.muted);
                    let name = self.tools.file.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Compute MD5, SHA-1, SHA-256 and SHA-512 of a file".into());
                    ui.label(name);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(h) = &self.tools.hash {
                            if button(ui, &t, "Cancel").clicked() {
                                h.cancel();
                            }
                        } else {
                            if button(ui, &t, "Choose file").clicked() {
                                if let Some(p) = rfd::FileDialog::new().pick_file() {
                                    self.hash_file(p);
                                }
                            }
                            if let Some(i) = &self.image {
                                let p = i.path.clone();
                                if button(ui, &t, "Current image").clicked() {
                                    self.hash_file(p);
                                }
                            }
                        }
                    });
                });
                if let Some(h) = &self.tools.hash {
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
                    bar(ui, &t, r, h.status().frac(), t.accent);
                }
                if !self.tools.sums.is_empty() {
                    ui.add_space(4.0);
                    let want = self.tools.expect.trim().to_lowercase();
                    for (k, v) in &self.tools.sums {
                        ui.horizontal(|ui| {
                            ui.add_sized(vec2(64.0, 20.0), egui::Label::new(RichText::new(k).color(t.muted)));
                            let hit = !want.is_empty() && *v == want;
                            ui.add(egui::Label::new(RichText::new(v).monospace().color(if hit { t.good } else { t.text })).truncate());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if icon_button(ui, &t, "copy", "Copy", true).clicked() {
                                    ui.ctx().copy_text(v.clone());
                                }
                            });
                        });
                    }
                    field(ui, &mut self.tools.expect, "Paste the expected checksum to compare", ui.available_width());
                    if !want.is_empty() {
                        let ok = self.tools.sums.iter().any(|(_, v)| *v == want);
                        ui.label(RichText::new(if ok { "Checksum matches" } else { "Checksum does not match" }).color(if ok { t.good } else { t.bad }));
                    }
                }
            });
        });
    }

    pub fn log_page(&mut self, ui: &mut Ui) {
        let t = self.t;
        let mut lines = self.log.clone();
        if let Some(j) = &self.job {
            if !j.finished {
                lines.extend(j.p.status().log);
            }
        }
        ui.horizontal(|ui| {
            ui.heading("Log");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, &t, "Clear").clicked() {
                    self.log.clear();
                }
                if button(ui, &t, "Copy").clicked() {
                    ui.ctx().copy_text(lines.join("\n"));
                }
            });
        });
        ui.add_space(8.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
            for l in lines {
                ui.label(RichText::new(l).monospace().color(t.muted));
            }
        });
    }

    pub fn settings_page(&mut self, ui: &mut Ui) {
        let t = self.t;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.heading("Settings");
            section(ui, &t, "Appearance");
            let s = &mut self.s;
            setting_row(ui, &t, "moon", "Theme", "", |ui| {
                for (v, n) in [(ThemeChoice::System, "System"), (ThemeChoice::Light, "Light"), (ThemeChoice::Dark, "Dark")] {
                    ui.selectable_value(&mut s.theme, v, n);
                }
            });
            setting_row(ui, &t, "palette", "Accent color", "", |ui| {
                for c in ACCENTS.iter().rev() {
                    let (r, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                    ui.painter().circle_filled(r.center(), 9.0, Color32::from_rgb(c[0], c[1], c[2]));
                    if s.accent == *c {
                        ui.painter().circle_stroke(r.center(), 11.0, egui::Stroke::new(1.5_f32, t.text));
                    }
                    if resp.clicked() {
                        s.accent = *c;
                    }
                }
            });
            if cfg!(windows) {
                setting_row(ui, &t, "layers", "Translucent background", "Use the Windows Mica effect.", |ui| {
                    toggle(ui, &t, &mut s.glass);
                });
            }
            setting_row(ui, &t, "monitor", "Interface size", "", |ui| {
                ui.add(egui::Slider::new(&mut s.ui_scale, 0.8..=1.4).step_by(0.05).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
            });

            section(ui, &t, "Drives");
            setting_row(ui, &t, "shield-check", "Verify after writing", "Read the drive back to confirm the data was written correctly.", |ui| {
                toggle(ui, &t, &mut s.verify);
            });
            setting_row(ui, &t, "hard-drive", "Show external hard drives", "Also list USB hard drives and SSDs. Internal drives stay hidden.", |ui| {
                toggle(ui, &t, &mut s.show_external);
            });
            setting_row(ui, &t, "power", "Keep the computer awake", "While writing a drive or downloading.", |ui| {
                toggle(ui, &t, &mut s.prevent_sleep);
            });
            setting_row(ui, &t, "bell", "Notifications", "", |ui| {
                toggle(ui, &t, &mut s.notifications);
            });

            section(ui, &t, "ISO downloads");
            let dir = s.iso_dir.display().to_string();
            let mut changed = false;
            setting_row(ui, &t, "folder", "Download folder", &dir, |ui| {
                if button(ui, &t, "Change").clicked() {
                    if let Some(d) = rfd::FileDialog::new().set_directory(&s.iso_dir).pick_folder() {
                        s.iso_dir = d;
                        changed = true;
                    }
                }
            });
            setting_row(ui, &t, "network", "Connections per download", "", |ui| {
                ui.add(egui::Slider::new(&mut s.connections, 1..=16));
            });
            setting_row(ui, &t, "hash", "Check downloads", "Compare finished downloads with the publisher's SHA-256 checksum.", |ui| {
                toggle(ui, &t, &mut s.check_downloads);
            });
            if changed {
                self.browse.refresh_library(&self.s.iso_dir);
            }

            section(ui, &t, "About");
            setting_row(ui, &t, "info", &format!("rustyboot {}", env!("CARGO_PKG_VERSION")), "Free and open source under the GPL-3.0 license.", |ui| {
                if button(ui, &t, "GitHub").clicked() {
                    platform::open("https://github.com/bolindsey750-arch/rustyboot");
                }
            });
        });
    }
}
