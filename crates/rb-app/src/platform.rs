use std::path::Path;

pub fn open(path: impl AsRef<std::ffi::OsStr>) {
    let _ = open::that_detached(path);
}

pub fn reveal(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if path.exists() {
            let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
            return;
        }
    }
    #[cfg(target_os = "macos")]
    if path.exists() {
        let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
        return;
    }
    if let Some(p) = path.parent() {
        open(p);
    }
}

pub fn notify(title: &str, body: &str) {
    let (title, body) = (title.to_string(), body.to_string());
    std::thread::spawn(move || {
        let _ = notify_rust::Notification::new().appname("rustyboot").summary(&title).body(&body).show();
    });
}

pub fn awake(on: bool, slot: &mut Option<keepawake::KeepAwake>) {
    if on && slot.is_none() {
        *slot = keepawake::Builder::default().idle(true).reason("Writing a drive").app_name("rustyboot").app_reverse_domain("app.rustyboot").create().ok();
    } else if !on {
        *slot = None;
    }
}

/// The app icon, drawn in code: an orange rounded square with a USB stick.
pub fn app_icon(size: u32) -> Vec<u8> {
    let mut px = vec![0u8; (size * size * 4) as usize];
    let s = size as f32;
    let rbox = |fx: f32, fy: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32| {
        let dx = (fx - cx).abs() - (hw - r);
        let dy = (fy - cy).abs() - (hh - r);
        dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r
    };
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = ((x as f32 + 0.5) / s, (y as f32 + 0.5) / s);
            let d = rbox(fx, fy, 0.5, 0.5, 0.5, 0.5, 0.22);
            let a = (0.5 - d * s).clamp(0.0, 1.0);
            let body = rbox(fx, fy, 0.5, 0.6, 0.17, 0.22, 0.06).abs() - 0.04;
            let plug = rbox(fx, fy, 0.5, 0.27, 0.1, 0.09, 0.02).abs() - 0.035;
            let bolt = {
                let seg = |ax: f32, ay: f32, bx: f32, by: f32| {
                    let (vx, vy) = (bx - ax, by - ay);
                    let t = (((fx - ax) * vx + (fy - ay) * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
                    (fx - ax - vx * t).hypot(fy - ay - vy * t)
                };
                [seg(0.53, 0.49, 0.46, 0.6), seg(0.46, 0.6, 0.54, 0.6), seg(0.54, 0.6, 0.47, 0.71)].into_iter().fold(1.0f32, f32::min) - 0.028
            };
            let g = body.min(plug).min(bolt);
            let w = (0.5 - g * s).clamp(0.0, 1.0);
            let base = [255.0 - fy * 30.0, 120.0 - fy * 40.0, 40.0 - fy * 20.0];
            let i = ((y * size + x) * 4) as usize;
            for c in 0..3 {
                px[i + c] = (base[c] + (255.0 - base[c]) * w) as u8;
            }
            px[i + 3] = (a * 255.0) as u8;
        }
    }
    px
}

/// Gives the frameless window the system's rounded corners, border and shadow.
#[cfg(windows)]
pub mod frame {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{DefWindowProcW, IsZoomed, NCCALCSIZE_PARAMS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, WM_NCCALCSIZE};

    fn set(hwnd: isize, attr: i32, v: u32) {
        unsafe { DwmSetWindowAttribute(hwnd as HWND, attr as _, (&v as *const u32).cast(), 4) };
    }

    unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
        unsafe {
            if msg == WM_NCCALCSIZE && w != 0 && IsZoomed(h) == 0 {
                let p = &mut *(l as *mut NCCALCSIZE_PARAMS);
                let top = p.rgrc[0].top;
                // Keep the system's side and bottom frame, and draw over the caption.
                DefWindowProcW(h, msg, w, l);
                p.rgrc[0].top = top;
                return 0;
            }
            DefSubclassProc(h, msg, w, l)
        }
    }

    pub fn apply(hwnd: isize) {
        unsafe {
            SetWindowSubclass(hwnd as HWND, Some(proc), 1, 0);
            SetWindowPos(hwnd as HWND, std::ptr::null_mut(), 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
        style(hwnd);
    }

    fn style(hwnd: isize) {
        set(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND as u32);
        set(hwnd, DWMWA_BORDER_COLOR, DWMWA_COLOR_DEFAULT);
    }

    pub fn theme(hwnd: isize, dark: bool) {
        set(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, dark as u32);
        style(hwnd);
    }
}
