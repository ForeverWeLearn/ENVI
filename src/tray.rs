use crate::config::to_wide_null;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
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
            let lbl_cfg = to_wide_null("Open config");
            let lbl_about = to_wide_null("About and licences");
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

/// Draw a crisp 16x16 RGBA tray icon ("EV" teal badge) in memory via GDI CreateIconIndirect.
fn create_badge_icon() -> Result<HICON, String> {
    const W: i32 = 16;
    const H: i32 = 16;
    // 16x16 BGRA pixels (bottom-up or top-down doesn't matter for symmetric badge, using top-down layout)
    let mut bgra = vec![0u8; (W * H * 4) as usize];

    // Simple 3x5 pixel bitmap glyphs for 'E' and 'V'
    let glyph_e: [[u8; 4]; 7] = [
        [1, 1, 1, 1],
        [1, 0, 0, 0],
        [1, 0, 0, 0],
        [1, 1, 1, 0],
        [1, 0, 0, 0],
        [1, 0, 0, 0],
        [1, 1, 1, 1],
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

    for y in 0..H {
        for x in 0..W {
            let corner = (x == 0 || x == 15) && (y == 0 || y == 15);
            if corner {
                continue;
            }
            let idx = ((y * W + x) * 4) as usize;
            let mut is_fg = false;
            if (4..=10).contains(&y) {
                let gy = (y - 4) as usize;
                if (2..=5).contains(&x) && glyph_e[gy][(x - 2) as usize] == 1 {
                    is_fg = true;
                }
                if (8..=12).contains(&x) && glyph_v[gy][(x - 8) as usize] == 1 {
                    is_fg = true;
                }
            }
            if is_fg {
                // White glyph
                bgra[idx] = 255;
                bgra[idx + 1] = 255;
                bgra[idx + 2] = 255;
                bgra[idx + 3] = 255;
            } else {
                // Teal badge (#0284C7)
                bgra[idx] = 0xC7;
                bgra[idx + 1] = 0x84;
                bgra[idx + 2] = 0x02;
                bgra[idx + 3] = 255;
            }
        }
    }

    unsafe {
        let hbm_color = CreateBitmap(W, H, 1, 32, Some(bgra.as_ptr() as *const _));
        if hbm_color.is_invalid() {
            return Err("CreateBitmap color failed".to_string());
        }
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
