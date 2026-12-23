use crate::config::to_wide_null;
use windows::Win32::Foundation::{HINSTANCE, HMODULE};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos, HICON, MF_CHECKED,
    MF_SEPARATOR, MF_STRING, MF_UNCHECKED, SW_SHOWNORMAL, SetForegroundWindow, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN, TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP,
};
use windows::Win32::UI::WindowsAndMessaging::{IMAGE_ICON, LR_DEFAULTSIZE, LR_SHARED, LoadImageW};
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
        let hicon = load_tray_icon()?;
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

fn load_tray_icon() -> Result<HICON, String> {
    unsafe {
        let hmod: HMODULE = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let hinst = HINSTANCE(hmod.0);

        #[allow(clippy::manual_dangling_ptr)]
        let handle = LoadImageW(
            hinst,
            PCWSTR(1 as *const u16),
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTSIZE | LR_SHARED,
        )
        .map_err(|e| format!("LoadImageW: {e}"))?;

        Ok(HICON(handle.0))
    }
}
