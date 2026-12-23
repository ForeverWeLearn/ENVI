use crate::config::to_wide_null;
use std::ptr;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    HICON, ICONINFO, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, SW_SHOWNORMAL,
    SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP,
};
use windows::core::PCWSTR;

pub const WM_APP_TRAY: u32 = WM_APP + 1;

pub const MENU_PAUSE: usize = 1001;
pub const MENU_START_WITH_WINDOWS: usize = 1002;
pub const MENU_OPEN_CONFIG: usize = 1003;
pub const MENU_ABOUT: usize = 1004;
pub const MENU_EXIT: usize = 1005;

pub struct TrayIcon {
    hwnd: HWND,
    hicon: HICON,
    uid: u32,
}

impl TrayIcon {
    pub fn new(hwnd: HWND, tooltip: &str) -> Result<Self, String> {
        let hicon = create_badge_icon()?;
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: hicon,
            ..Default::default()
        };
        write_utf16_fixed(&mut nid.szTip, tooltip);

        unsafe {
            if !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                let _ = DestroyIcon(hicon);
                return Err("Shell_NotifyIconW(NIM_ADD) failed".to_string());
            }
        }
        Ok(Self {
            hwnd,
            hicon,
            uid: 1,
        })
    }

    pub fn set_tooltip(&self, tooltip: &str) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: self.uid,
            uFlags: NIF_TIP,
            ..Default::default()
        };
        write_utf16_fixed(&mut nid.szTip, tooltip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn show_balloon(&self, title: &str, msg: &str, warning: bool) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: self.uid,
            uFlags: NIF_INFO,
            dwInfoFlags: if warning { NIIF_WARNING } else { NIIF_INFO },
            ..Default::default()
        };
        write_utf16_fixed(&mut nid.szInfoTitle, title);
        write_utf16_fixed(&mut nid.szInfo, msg);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn show_context_menu(&self, paused: bool, start_with_windows: bool) {
        unsafe {
            let Ok(hmenu) = CreatePopupMenu() else {
                return;
            };
            let pause_flags = MF_STRING | if paused { MF_CHECKED } else { MF_UNCHECKED };
            let start_flags = MF_STRING
                | if start_with_windows {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };

            let lbl_pause = to_wide_null("Pause");
            let lbl_start = to_wide_null("Start with Windows");
            let lbl_cfg = to_wide_null("Config");
            let lbl_about = to_wide_null("About");
            let lbl_exit = to_wide_null("Exit");

            let _ = AppendMenuW(hmenu, pause_flags, MENU_PAUSE, PCWSTR(lbl_pause.as_ptr()));
            let _ = AppendMenuW(
                hmenu,
                start_flags,
                MENU_START_WITH_WINDOWS,
                PCWSTR(lbl_start.as_ptr()),
            );
            let _ = AppendMenuW(hmenu, MF_STRING, MENU_OPEN_CONFIG, PCWSTR(lbl_cfg.as_ptr()));
            let _ = AppendMenuW(hmenu, MF_STRING, MENU_ABOUT, PCWSTR(lbl_about.as_ptr()));
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(hmenu, MF_STRING, MENU_EXIT, PCWSTR(lbl_exit.as_ptr()));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = TrackPopupMenu(
                hmenu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(hmenu);
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: self.uid,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            let _ = DestroyIcon(self.hicon);
        }
    }
}

pub fn open_path_with_shell(path: &std::path::Path) {
    let verb = to_wide_null("open");
    let target = to_wide_null(&path.to_string_lossy());
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(target.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

fn write_utf16_fixed<const N: usize>(dst: &mut [u16; N], text: &str) {
    dst.fill(0);
    for (i, unit) in text.encode_utf16().take(N.saturating_sub(1)).enumerate() {
        dst[i] = unit;
    }
}

/// Draw a crisp 32x32 ARGB tray icon ("EV" teal badge) via CreateDIBSection + CreateIconIndirect.
fn create_badge_icon() -> Result<HICON, String> {
    const W: i32 = 32;
    const H: i32 = 32;
    const RADIUS: f32 = 6.0;

    // 7x5 bitmap glyphs (rows = 7, cols = 5) for crisp integer scaling at 32x32.
    let glyph_e: [[u8; 5]; 7] = [
        [1, 1, 1, 1, 1],
        [1, 0, 0, 0, 0],
        [1, 0, 0, 0, 0],
        [1, 1, 1, 1, 0],
        [1, 0, 0, 0, 0],
        [1, 0, 0, 0, 0],
        [1, 1, 1, 1, 1],
    ];
    let glyph_v: [[u8; 5]; 7] = [
        [1, 0, 0, 0, 1],
        [1, 0, 0, 0, 1],
        [1, 0, 0, 0, 1],
        [1, 0, 0, 0, 1],
        [0, 1, 0, 1, 0],
        [0, 1, 0, 1, 0],
        [0, 0, 1, 0, 0],
    ];

    // Each glyph cell -> 2x2 px (10px wide, 14px tall), 2px gap -> total glyph width = 22px.
    // Centered on 32px: left/right margin = (32 - 22) / 2 = 5px.
    const SCALE: i32 = 2;
    const GLYPH_W: i32 = 5 * SCALE;
    const GLYPH_H: i32 = 7 * SCALE;
    const GAP: i32 = 2;
    const TOTAL_W: i32 = GLYPH_W * 2 + GAP;
    let start_x = (W - TOTAL_W) / 2;
    let start_y = (H - GLYPH_H) / 2;
    let v_start_x = start_x + GLYPH_W + GAP;

    // Dark #111111
    let bg_b: f32 = 0x11 as f32;
    let bg_g: f32 = 0x11 as f32;
    let bg_r: f32 = 0x11 as f32;

    let mut pixels = vec![0u32; (W * H) as usize];

    for y in 0..H {
        for x in 0..W {
            let coverage =
                rounded_rect_coverage(x as f32 + 0.5, y as f32 + 0.5, W as f32, H as f32, RADIUS);
            if coverage <= 0.0 {
                continue;
            }

            let mut is_fg = false;
            if (start_y..start_y + GLYPH_H).contains(&y) {
                let gy = ((y - start_y) / SCALE) as usize;
                if (start_x..start_x + GLYPH_W).contains(&x) {
                    let gx = ((x - start_x) / SCALE) as usize;
                    is_fg = glyph_e[gy][gx] == 1;
                } else if (v_start_x..v_start_x + GLYPH_W).contains(&x) {
                    let gx = ((x - v_start_x) / SCALE) as usize;
                    is_fg = glyph_v[gy][gx] == 1;
                }
            }

            let (r, g, b, a) = if is_fg {
                // Crisp white glyph, antialiased against badge coverage
                let a = (coverage * 255.0).round();
                (a, a, a, a)
            } else {
                let a = coverage;
                (
                    (bg_r * a).round(),
                    (bg_g * a).round(),
                    (bg_b * a).round(),
                    (a * 255.0).round(),
                )
            };

            let bgra = ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
            pixels[(y * W + x) as usize] = bgra;
        }
    }

    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: W,
                biHeight: -H, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            bmiColors: [Default::default(); 1],
        };

        let mut bits_ptr: *mut core::ffi::c_void = ptr::null_mut();
        let hbm_color = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
            .map_err(|e| format!("CreateDIBSection failed: {e}"))?;

        if hbm_color.is_invalid() || bits_ptr.is_null() {
            if !hbm_color.is_invalid() {
                let _ = DeleteObject(hbm_color);
            }
            return Err("CreateDIBSection returned invalid handle".to_string());
        }

        ptr::copy_nonoverlapping(
            pixels.as_ptr() as *const u8,
            bits_ptr as *mut u8,
            (W * H * 4) as usize,
        );

        // 1-bit mask bitmap (all 0s; alpha channel in 32-bit DIB handles transparency).
        let mask_bytes = vec![0u8; (W * H / 8) as usize];
        let hbm_mask = CreateBitmap(W, H, 1, 1, Some(mask_bytes.as_ptr() as *const _));
        if hbm_mask.is_invalid() {
            let _ = DeleteObject(hbm_color);
            return Err("CreateBitmap mask failed".to_string());
        }

        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };

        let icon = CreateIconIndirect(&info).map_err(|e| format!("CreateIconIndirect: {e}"));
        let _ = DeleteObject(hbm_color);
        let _ = DeleteObject(hbm_mask);
        icon
    }
}

/// Approximate 0.0..=1.0 coverage of a centered rounded rectangle at point (px, py).
fn rounded_rect_coverage(px: f32, py: f32, w: f32, h: f32, r: f32) -> f32 {
    let half_w = w * 0.5;
    let half_h = h * 0.5;
    let cx = (px - half_w).abs() - (half_w - r);
    let cy = (py - half_h).abs() - (half_h - r);

    let outside_x = cx.max(0.0);
    let outside_y = cy.max(0.0);
    let dist = if cx > 0.0 && cy > 0.0 {
        outside_x.hypot(outside_y) - r
    } else {
        cx.max(cy) - r
    };

    // 1px feathering around the edge
    (0.5 - dist).clamp(0.0, 1.0)
}
