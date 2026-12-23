use crate::capture::MonitorMetrics;
use crate::config::{Spacing, system_uses_dark_theme, to_wide_null};
use crate::dict::{DictEntry, LookupMatch, LookupResult, MatchKind};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_ROUNDED_RECT,
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_WRAP,
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, HHOOK,
    HWND_TOPMOST, IDC_ARROW, KBDLLHOOKSTRUCT, LoadCursorW, MSLLHOOKSTRUCT, PostMessageW,
    RegisterClassExW, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos, SetWindowsHookExW,
    ShowWindow, ULW_ALPHA, UnhookWindowsHookEx, UpdateLayeredWindow, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WM_APP, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEWHEEL, WM_RBUTTONDOWN,
    WM_SYSKEYDOWN, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

pub const WM_APP_CLOSE_POPUP: u32 = WM_APP + 10;
pub const WM_APP_SCROLL_POPUP: u32 = WM_APP + 11;

const LOGICAL_POPUP_WIDTH: f32 = 380.0;
const LOGICAL_MIN_HEIGHT: f32 = 72.0;
const LOGICAL_MAX_HEIGHT: f32 = 430.0;
const HIGHLIGHT_PADDING: f32 = 2.0;
const HIGHLIGHT_BORDER_WIDTH: f32 = 1.5;

#[derive(Debug, Clone, Copy)]
struct SpacingMetrics {
    padding: f32,
    headword_gap: f32,
    pronunciation_gap: f32,
    pos_gap: f32,
    sense_gap: f32,
    example_gap: f32,
    note_gap: f32,
    divider_gap: f32,
}

impl SpacingMetrics {
    fn from_spacing(spacing: Spacing) -> Self {
        match spacing {
            Spacing::Compact => Self {
                padding: 10.0,
                headword_gap: 2.0,
                pronunciation_gap: 3.0,
                pos_gap: 2.0,
                sense_gap: 2.0,
                example_gap: 2.0,
                note_gap: 2.0,
                divider_gap: 6.0,
            },
            Spacing::Comfortable => Self {
                padding: 16.0,
                headword_gap: 4.0,
                pronunciation_gap: 9.0,
                pos_gap: 6.0,
                sense_gap: 6.0,
                example_gap: 6.0,
                note_gap: 6.0,
                divider_gap: 12.0,
            },
            Spacing::Spacious => Self {
                padding: 24.0,
                headword_gap: 6.0,
                pronunciation_gap: 16.0,
                pos_gap: 9.0,
                sense_gap: 9.0,
                example_gap: 9.0,
                note_gap: 9.0,
                divider_gap: 18.0,
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PopupOptions {
    pub font_size: f32,
    pub show_pronunciation: bool,
    pub show_examples: bool,
    pub spacing: Spacing,
}

/// Colors for the semi-transparent word highlight overlay.
/// Defaults to green; structured for future TOML configuration.
#[derive(Debug, Clone, Copy)]
struct HighlightStyle {
    bg: D2D1_COLOR_F,
    border: D2D1_COLOR_F,
}

impl Default for HighlightStyle {
    fn default() -> Self {
        Self {
            bg: rgba(0xCB, 0xA6, 0xF7, 0.22),
            border: rgba(0xCB, 0xA6, 0xF7, 0.85),
        }
    }
}

#[derive(Default)]
struct HookSharedState {
    host_hwnd: isize,
    popup_rect: RECT,
    visible: bool,
}

static HOOK_STATE: OnceLock<Mutex<HookSharedState>> = OnceLock::new();

fn hook_state() -> &'static Mutex<HookSharedState> {
    HOOK_STATE.get_or_init(|| Mutex::new(HookSharedState::default()))
}

unsafe extern "system" fn kb_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code >= 0 {
            let msg = wparam.0 as u32;
            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
                if kb.vkCode == VK_ESCAPE.0 as u32 {
                    let st = hook_state().lock().unwrap();
                    if st.visible && st.host_hwnd != 0 {
                        let _ = PostMessageW(
                            HWND(st.host_hwnd as *mut _),
                            WM_APP_CLOSE_POPUP,
                            WPARAM(0),
                            LPARAM(0),
                        );
                        return LRESULT(1);
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

unsafe extern "system" fn mouse_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code >= 0 {
            let msg = wparam.0 as u32;
            let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            let st = hook_state().lock().unwrap();
            if st.visible && st.host_hwnd != 0 {
                let pt = ms.pt;
                let r = st.popup_rect;
                let inside = pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom;

                if msg == WM_LBUTTONDOWN || msg == WM_RBUTTONDOWN || msg == WM_MBUTTONDOWN {
                    if !inside {
                        let _ = PostMessageW(
                            HWND(st.host_hwnd as *mut _),
                            WM_APP_CLOSE_POPUP,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                } else if msg == WM_MOUSEWHEEL && inside {
                    let delta = ((ms.mouseData >> 16) & 0xFFFF) as u16 as i16;
                    let _ = PostMessageW(
                        HWND(st.host_hwnd as *mut _),
                        WM_APP_SCROLL_POPUP,
                        WPARAM(delta as isize as usize),
                        LPARAM(0),
                    );
                    return LRESULT(1);
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

struct ThemePalette {
    bg: D2D1_COLOR_F,
    border: D2D1_COLOR_F,
    divider: D2D1_COLOR_F,
    text_primary: D2D1_COLOR_F,
    text_muted: D2D1_COLOR_F,
    accent: D2D1_COLOR_F,
    pos_text: D2D1_COLOR_F,
    example_text: D2D1_COLOR_F,
    scrollbar: D2D1_COLOR_F,
}

impl ThemePalette {
    fn current() -> Self {
        if system_uses_dark_theme() {
            Self {
                bg: rgba(0x1E, 0x1E, 0x2E, 0.97),          // Base
                border: rgba(0x45, 0x47, 0x5A, 1.0),       // Surface 1
                divider: rgba(0x31, 0x32, 0x44, 1.0),      // Surface 0
                text_primary: rgba(0xCD, 0xD6, 0xF4, 1.0), // Text
                text_muted: rgba(0xA6, 0xAD, 0xC8, 1.0),   // Subtext 0
                accent: rgba(0xCB, 0xA6, 0xF7, 1.0),       // Mauve
                pos_text: rgba(0xA6, 0xE3, 0xA1, 1.0),     // Green
                example_text: rgba(0xBA, 0xC2, 0xDE, 1.0), // Subtext 1
                scrollbar: rgba(0x58, 0x5B, 0x70, 0.65),   // Surface 2
            }
        } else {
            Self {
                bg: rgba(0xEF, 0xF1, 0xF5, 0.98),          // Base
                border: rgba(0xBC, 0xC0, 0xCC, 1.0),       // Surface 1
                divider: rgba(0xCC, 0xD0, 0xDA, 1.0),      // Surface 0
                text_primary: rgba(0x4C, 0x4F, 0x69, 1.0), // Text
                text_muted: rgba(0x6C, 0x6F, 0x85, 1.0),   // Subtext 0
                accent: rgba(0x88, 0x39, 0xEF, 1.0),       // Mauve
                pos_text: rgba(0x40, 0xA0, 0x2B, 1.0),     // Green
                example_text: rgba(0x5C, 0x5F, 0x77, 1.0), // Subtext 1
                scrollbar: rgba(0xAC, 0xB0, 0xBE, 0.65),   // Surface 2
            }
        }
    }
}

fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

enum BlockStyle {
    Headword,
    Pronunciation,
    Pos,
    Sense,
    Example,
    Note,
    Divider,
}

struct RenderBlock {
    style: BlockStyle,
    text: String,
}

struct MeasuredBlock {
    style: BlockStyle,
    layout: Option<IDWriteTextLayout>,
    height: f32,
    gap_after: f32,
}

pub struct PopupWindow {
    hwnd: HWND,
    highlight_hwnd: HWND,
    host_hwnd: HWND,
    _d2d_factory: ID2D1Factory,
    dwrite_factory: IDWriteFactory,
    dc_rt: ID2D1DCRenderTarget,
    kb_hook: Option<HHOOK>,
    mouse_hook: Option<HHOOK>,
    current_result: Option<LookupResult>,
    current_monitor: Option<MonitorMetrics>,
    cursor_pos: (i32, i32),
    word_rect: Option<RECT>,
    font_size: f32,
    show_pronunciation: bool,
    show_examples: bool,
    spacing: Spacing,
    scroll_y: f32,
    max_scroll_y: f32,
    popup_rect: RECT,
    highlight_style: HighlightStyle,
}

impl PopupWindow {
    pub fn create(host_hwnd: HWND, options: PopupOptions) -> Result<Self, String> {
        unsafe {
            let hinst = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
            let class_name = w!("ENVI_Popup_Wnd");

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(popup_wnd_proc),
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: class_name,
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                class_name,
                w!("ENVI"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                hinst,
                None,
            )
            .map_err(|e| format!("CreateWindowExW popup: {e}"))?;

            let highlight_hwnd = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                class_name,
                w!("ENVI Highlight"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                hinst,
                None,
            )
            .map_err(|e| format!("CreateWindowExW highlight: {e}"))?;

            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|e| format!("D2D1CreateFactory: {e}"))?;
            let dwrite_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("DWriteCreateFactory: {e}"))?;

            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let dc_rt = d2d_factory
                .CreateDCRenderTarget(&rt_props)
                .map_err(|e| format!("CreateDCRenderTarget: {e}"))?;
            dc_rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

            {
                let mut st = hook_state().lock().unwrap();
                st.host_hwnd = host_hwnd.0 as isize;
                st.visible = false;
            }

            Ok(Self {
                hwnd,
                highlight_hwnd,
                host_hwnd,
                _d2d_factory: d2d_factory,
                dwrite_factory,
                dc_rt,
                kb_hook: None,
                mouse_hook: None,
                current_result: None,
                current_monitor: None,
                cursor_pos: (0, 0),
                word_rect: None,
                font_size: options.font_size.clamp(10.0, 24.0),
                show_pronunciation: options.show_pronunciation,
                show_examples: options.show_examples,
                spacing: options.spacing,
                scroll_y: 0.0,
                max_scroll_y: 0.0,
                popup_rect: RECT::default(),
                highlight_style: HighlightStyle::default(),
            })
        }
    }

    pub fn set_font_size(&mut self, font_size: f32) {
        self.font_size = font_size.clamp(10.0, 24.0);
    }

    pub fn show(
        &mut self,
        result: LookupResult,
        cursor_pos: (i32, i32),
        word_rect: Option<RECT>,
        monitor: MonitorMetrics,
    ) {
        self.current_result = Some(result);
        self.current_monitor = Some(monitor);
        self.cursor_pos = cursor_pos;
        self.word_rect = word_rect;
        self.scroll_y = 0.0;
        self.show_highlight(word_rect, monitor);
        self.redraw_and_position(true);
        self.install_hooks();
    }

    pub fn scroll_by_wheel(&mut self, wheel_delta: i16) {
        if self.max_scroll_y <= 0.0 {
            return;
        }
        let step = (self.font_size * 2.5) * (wheel_delta as f32 / 120.0);
        let new_scroll = (self.scroll_y - step).clamp(0.0, self.max_scroll_y);
        if (new_scroll - self.scroll_y).abs() > 0.5 {
            self.scroll_y = new_scroll;
            self.redraw_and_position(false);
        }
    }

    pub fn hide(&mut self) {
        self.uninstall_hooks();
        {
            let mut st = hook_state().lock().unwrap();
            st.visible = false;
        }
        unsafe {
            let _ = ShowWindow(self.highlight_hwnd, SW_HIDE);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    fn show_highlight(&self, word_rect: Option<RECT>, monitor: MonitorMetrics) {
        let Some(rect) = word_rect else {
            unsafe {
                let _ = ShowWindow(self.highlight_hwnd, SW_HIDE);
            }
            return;
        };

        let scale = monitor.scale_x().max(1.0);
        let pad = (HIGHLIGHT_PADDING * scale).round() as i32;
        let x = rect.left - pad;
        let y = rect.top - pad;
        let phys_w = (rect.right - rect.left + pad * 2).max(4);
        let phys_h = (rect.bottom - rect.top + pad * 2).max(4);
        let logical_w = phys_w as f32 / scale;
        let logical_h = phys_h as f32 / scale;

        unsafe {
            let hdc_mem = CreateCompatibleDC(None);
            if hdc_mem.is_invalid() {
                return;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: phys_w,
                    biHeight: -phys_h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let Ok(hbm) = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(hdc_mem);
                return;
            };
            let old_obj = SelectObject(hdc_mem, hbm);

            let bind_rect = RECT {
                left: 0,
                top: 0,
                right: phys_w,
                bottom: phys_h,
            };
            self.dc_rt.SetDpi(96.0 * scale, 96.0 * scale);
            if self.dc_rt.BindDC(hdc_mem, &bind_rect).is_ok() {
                self.dc_rt.BeginDraw();
                self.dc_rt.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));

                let half_stroke = HIGHLIGHT_BORDER_WIDTH * 0.5;
                let draw_rect = D2D_RECT_F {
                    left: half_stroke,
                    top: half_stroke,
                    right: (logical_w - half_stroke).max(half_stroke),
                    bottom: (logical_h - half_stroke).max(half_stroke),
                };

                if let (Ok(bg_brush), Ok(border_brush)) = (
                    self.dc_rt
                        .CreateSolidColorBrush(&self.highlight_style.bg, None),
                    self.dc_rt
                        .CreateSolidColorBrush(&self.highlight_style.border, None),
                ) {
                    self.dc_rt.FillRectangle(&draw_rect, &bg_brush);
                    self.dc_rt.DrawRectangle(
                        &draw_rect,
                        &border_brush,
                        HIGHLIGHT_BORDER_WIDTH,
                        None,
                    );
                }

                let _ = self.dc_rt.EndDraw(None, None);

                let pt_dst = POINT { x, y };
                let size = SIZE {
                    cx: phys_w,
                    cy: phys_h,
                };
                let pt_src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };

                let _ = UpdateLayeredWindow(
                    self.highlight_hwnd,
                    None,
                    Some(&pt_dst),
                    Some(&size),
                    hdc_mem,
                    Some(&pt_src),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
                let _ = SetWindowPos(
                    self.highlight_hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    phys_w,
                    phys_h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }

            SelectObject(hdc_mem, old_obj);
            let _ = DeleteObject(hbm);
            let _ = DeleteDC(hdc_mem);
        }
    }

    fn install_hooks(&mut self) {
        unsafe {
            if self.kb_hook.is_none()
                && let Ok(h) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_hook_proc), None, 0)
            {
                self.kb_hook = Some(h);
            }
            if self.mouse_hook.is_none()
                && let Ok(h) = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), None, 0)
            {
                self.mouse_hook = Some(h);
            }
        }
    }

    fn uninstall_hooks(&mut self) {
        unsafe {
            if let Some(h) = self.kb_hook.take() {
                let _ = UnhookWindowsHookEx(h);
            }
            if let Some(h) = self.mouse_hook.take() {
                let _ = UnhookWindowsHookEx(h);
            }
        }
    }

    fn redraw_and_position(&mut self, reposition: bool) {
        let Some(result) = self.current_result.as_ref() else {
            return;
        };
        let Some(mon) = self.current_monitor else {
            return;
        };

        let blocks = build_render_blocks(result, self.show_pronunciation, self.show_examples);
        let sp = SpacingMetrics::from_spacing(self.spacing);
        let scale = mon.scale_x().max(1.0);
        let logical_w = LOGICAL_POPUP_WIDTH;
        let text_w = logical_w - sp.padding * 2.0 - 8.0;

        let Ok((measured, content_h)) = self.measure_blocks(&blocks, text_w, sp) else {
            return;
        };

        let logical_h =
            (content_h + sp.padding * 2.0).clamp(LOGICAL_MIN_HEIGHT, LOGICAL_MAX_HEIGHT);
        let viewport_h = logical_h - sp.padding * 2.0;
        self.max_scroll_y = (content_h - viewport_h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y);

        let phys_w = (logical_w * scale).round() as i32;
        let phys_h = (logical_h * scale).round() as i32;

        if reposition || self.popup_rect.right == 0 {
            let work = mon.work_rect;
            let margin = (10.0 * scale).round() as i32;
            let anchor_bottom = self
                .word_rect
                .map(|r| r.bottom)
                .unwrap_or(self.cursor_pos.1 + (10.0 * scale) as i32);
            let anchor_top = self
                .word_rect
                .map(|r| r.top)
                .unwrap_or(self.cursor_pos.1 - (10.0 * scale) as i32);
            let anchor_left = self.word_rect.map(|r| r.left).unwrap_or(self.cursor_pos.0);

            let x = anchor_left.clamp(
                work.left + margin,
                (work.right - phys_w - margin).max(work.left + margin),
            );
            let below_y = anchor_bottom + margin;
            let above_y = anchor_top - phys_h - margin;
            let y = if below_y + phys_h <= work.bottom - margin {
                below_y
            } else if above_y >= work.top + margin {
                above_y
            } else {
                (work.bottom - phys_h - margin).max(work.top + margin)
            };

            self.popup_rect = RECT {
                left: x,
                top: y,
                right: x + phys_w,
                bottom: y + phys_h,
            };
        }

        let _ = self.paint_layered(
            &measured, logical_w, logical_h, content_h, phys_w, phys_h, scale, sp,
        );

        {
            let mut st = hook_state().lock().unwrap();
            st.host_hwnd = self.host_hwnd.0 as isize;
            st.popup_rect = self.popup_rect;
            st.visible = true;
        }
    }

    fn measure_blocks(
        &self,
        blocks: &[RenderBlock],
        max_w: f32,
        sp: SpacingMetrics,
    ) -> Result<(Vec<MeasuredBlock>, f32), String> {
        let fmt_head =
            self.create_text_format(self.font_size + 2.5, DWRITE_FONT_WEIGHT_BOLD, false)?;
        let fmt_pron =
            self.create_text_format(self.font_size - 0.5, DWRITE_FONT_WEIGHT_NORMAL, false)?;
        let fmt_pos =
            self.create_text_format(self.font_size - 0.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, true)?;
        let fmt_sense =
            self.create_text_format(self.font_size, DWRITE_FONT_WEIGHT_NORMAL, false)?;
        let fmt_ex =
            self.create_text_format(self.font_size - 1.0, DWRITE_FONT_WEIGHT_NORMAL, true)?;
        let fmt_note =
            self.create_text_format(self.font_size - 1.0, DWRITE_FONT_WEIGHT_NORMAL, false)?;

        let mut out = Vec::with_capacity(blocks.len());
        let mut total_h = 0.0f32;

        for blk in blocks {
            match blk.style {
                BlockStyle::Divider => {
                    let h = 1.0;
                    let gap = sp.divider_gap;
                    out.push(MeasuredBlock {
                        style: BlockStyle::Divider,
                        layout: None,
                        height: h,
                        gap_after: gap,
                    });
                    total_h += h + gap;
                }
                _ => {
                    let fmt = match blk.style {
                        BlockStyle::Headword => &fmt_head,
                        BlockStyle::Pronunciation => &fmt_pron,
                        BlockStyle::Pos => &fmt_pos,
                        BlockStyle::Sense => &fmt_sense,
                        BlockStyle::Example => &fmt_ex,
                        BlockStyle::Note => &fmt_note,
                        BlockStyle::Divider => unreachable!(),
                    };
                    let wide: Vec<u16> = blk.text.encode_utf16().collect();
                    let layout = unsafe {
                        self.dwrite_factory
                            .CreateTextLayout(&wide, fmt, max_w, 4000.0)
                            .map_err(|e| format!("CreateTextLayout: {e}"))?
                    };
                    let mut metrics = DWRITE_TEXT_METRICS::default();
                    unsafe {
                        layout
                            .GetMetrics(&mut metrics)
                            .map_err(|e| format!("GetMetrics: {e}"))?;
                    }
                    let gap = match blk.style {
                        BlockStyle::Headword => sp.headword_gap,
                        BlockStyle::Pronunciation => sp.pronunciation_gap,
                        BlockStyle::Pos => sp.pos_gap,
                        BlockStyle::Sense => sp.sense_gap,
                        BlockStyle::Example => sp.example_gap,
                        BlockStyle::Note => sp.note_gap,
                        BlockStyle::Divider => sp.divider_gap,
                    };
                    out.push(MeasuredBlock {
                        style: match blk.style {
                            BlockStyle::Headword => BlockStyle::Headword,
                            BlockStyle::Pronunciation => BlockStyle::Pronunciation,
                            BlockStyle::Pos => BlockStyle::Pos,
                            BlockStyle::Sense => BlockStyle::Sense,
                            BlockStyle::Example => BlockStyle::Example,
                            BlockStyle::Note => BlockStyle::Note,
                            BlockStyle::Divider => BlockStyle::Divider,
                        },
                        layout: Some(layout),
                        height: metrics.height,
                        gap_after: gap,
                    });
                    total_h += metrics.height + gap;
                }
            }
        }
        Ok((out, total_h))
    }

    fn create_text_format(
        &self,
        size: f32,
        weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
        italic: bool,
    ) -> Result<IDWriteTextFormat, String> {
        let family = to_wide_null("Segoe UI");
        let locale = to_wide_null("vi-VN");
        let style = if italic {
            DWRITE_FONT_STYLE_ITALIC
        } else {
            DWRITE_FONT_STYLE_NORMAL
        };
        unsafe {
            let fmt = self
                .dwrite_factory
                .CreateTextFormat(
                    PCWSTR(family.as_ptr()),
                    None,
                    weight,
                    style,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    PCWSTR(locale.as_ptr()),
                )
                .map_err(|e| format!("CreateTextFormat: {e}"))?;
            let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            Ok(fmt)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_layered(
        &self,
        measured: &[MeasuredBlock],
        logical_w: f32,
        logical_h: f32,
        content_h: f32,
        phys_w: i32,
        phys_h: i32,
        scale: f32,
        sp: SpacingMetrics,
    ) -> Result<(), String> {
        let palette = ThemePalette::current();

        unsafe {
            let hdc_mem = CreateCompatibleDC(None);
            if hdc_mem.is_invalid() {
                return Err("CreateCompatibleDC failed".to_string());
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: phys_w,
                    biHeight: -phys_h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let hbm =
                CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).map_err(|e| {
                    let _ = DeleteDC(hdc_mem);
                    format!("CreateDIBSection popup: {e}")
                })?;
            let old_obj = SelectObject(hdc_mem, hbm);

            let bind_rect = RECT {
                left: 0,
                top: 0,
                right: phys_w,
                bottom: phys_h,
            };
            self.dc_rt.SetDpi(96.0 * scale, 96.0 * scale);
            self.dc_rt
                .BindDC(hdc_mem, &bind_rect)
                .map_err(|e| format!("BindDC: {e}"))?;

            self.dc_rt.BeginDraw();
            self.dc_rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            let bg_brush = self.dc_rt.CreateSolidColorBrush(&palette.bg, None).unwrap();
            let border_brush = self
                .dc_rt
                .CreateSolidColorBrush(&palette.border, None)
                .unwrap();
            let div_brush = self
                .dc_rt
                .CreateSolidColorBrush(&palette.divider, None)
                .unwrap();
            let primary_brush = self
                .dc_rt
                .CreateSolidColorBrush(&palette.text_primary, None)
                .unwrap();
            let muted_brush = self
                .dc_rt
                .CreateSolidColorBrush(&palette.text_muted, None)
                .unwrap();
            let accent_brush = self
                .dc_rt
                .CreateSolidColorBrush(&palette.accent, None)
                .unwrap();
            let pos_brush = self
                .dc_rt
                .CreateSolidColorBrush(&palette.pos_text, None)
                .unwrap();
            let ex_brush = self
                .dc_rt
                .CreateSolidColorBrush(&palette.example_text, None)
                .unwrap();
            let scroll_brush = self
                .dc_rt
                .CreateSolidColorBrush(&palette.scrollbar, None)
                .unwrap();

            let card_rect = D2D_RECT_F {
                left: 1.0,
                top: 1.0,
                right: logical_w - 1.0,
                bottom: logical_h - 1.0,
            };
            let rounded = D2D1_ROUNDED_RECT {
                rect: card_rect,
                radiusX: 6.0,
                radiusY: 6.0,
            };
            self.dc_rt.FillRoundedRectangle(&rounded, &bg_brush);
            self.dc_rt
                .DrawRoundedRectangle(&rounded, &border_brush, 1.0, None);

            let clip_rect = D2D_RECT_F {
                left: sp.padding,
                top: sp.padding,
                right: logical_w - sp.padding,
                bottom: logical_h - sp.padding,
            };
            self.dc_rt
                .PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

            let mut y = sp.padding - self.scroll_y;
            for blk in measured {
                match blk.style {
                    BlockStyle::Divider => {
                        let line_rect = D2D_RECT_F {
                            left: sp.padding,
                            top: y,
                            right: logical_w - sp.padding - 8.0,
                            bottom: y + 1.0,
                        };
                        self.dc_rt.FillRectangle(&line_rect, &div_brush);
                    }
                    _ => {
                        if let Some(layout) = &blk.layout {
                            let brush: &ID2D1SolidColorBrush = match blk.style {
                                BlockStyle::Headword => &accent_brush,
                                BlockStyle::Pronunciation => &muted_brush,
                                BlockStyle::Pos => &pos_brush,
                                BlockStyle::Sense => &primary_brush,
                                BlockStyle::Example => &ex_brush,
                                BlockStyle::Note => &muted_brush,
                                BlockStyle::Divider => unreachable!(),
                            };
                            let origin = windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F {
                                x: sp.padding,
                                y,
                            };
                            self.dc_rt.DrawTextLayout(
                                origin,
                                layout,
                                brush,
                                windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                            );
                        }
                    }
                }
                y += blk.height + blk.gap_after;
            }

            self.dc_rt.PopAxisAlignedClip();

            // Slim scrollbar thumb if scrollable
            let viewport_h = logical_h - sp.padding * 2.0;
            if content_h > viewport_h + 1.0 && self.max_scroll_y > 0.0 {
                let track_h = viewport_h;
                let thumb_h = ((viewport_h / content_h) * track_h).max(20.0);
                let ratio = self.scroll_y / self.max_scroll_y;
                let thumb_y = sp.padding + ratio * (track_h - thumb_h);
                let sb = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: logical_w - 7.0,
                        top: thumb_y,
                        right: logical_w - 3.5,
                        bottom: thumb_y + thumb_h,
                    },
                    radiusX: 1.75,
                    radiusY: 1.75,
                };
                self.dc_rt.FillRoundedRectangle(&sb, &scroll_brush);
            }

            let _ = self.dc_rt.EndDraw(None, None);

            let pt_dst = POINT {
                x: self.popup_rect.left,
                y: self.popup_rect.top,
            };
            let size = SIZE {
                cx: phys_w,
                cy: phys_h,
            };
            let pt_src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };

            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&pt_dst),
                Some(&size),
                hdc_mem,
                Some(&pt_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                self.popup_rect.left,
                self.popup_rect.top,
                phys_w,
                phys_h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );

            SelectObject(hdc_mem, old_obj);
            let _ = DeleteObject(hbm);
            let _ = DeleteDC(hdc_mem);
        }
        Ok(())
    }
}

impl Drop for PopupWindow {
    fn drop(&mut self) {
        self.uninstall_hooks();
        unsafe {
            let _ = DestroyWindow(self.highlight_hwnd);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn build_render_blocks(
    result: &LookupResult,
    show_pronunciation: bool,
    show_examples: bool,
) -> Vec<RenderBlock> {
    let mut blocks = Vec::new();

    if let Some(phrase) = &result.phrase_match {
        push_match_blocks(
            &mut blocks,
            phrase,
            Some("Cụm từ"),
            show_pronunciation,
            show_examples,
        );
        if result.word_match.is_some() {
            blocks.push(RenderBlock {
                style: BlockStyle::Divider,
                text: String::new(),
            });
        }
    }

    if let Some(word) = &result.word_match {
        let badge = match word.kind {
            MatchKind::Lemma => Some(format!("từ gốc của \"{}\"", result.recognized_word)),
            MatchKind::OcrCorrection => Some(format!("gợi ý cho \"{}\"", result.recognized_word)),
            MatchKind::Subword => Some(format!("thành phần của \"{}\"", result.recognized_word)),
            _ => None,
        };
        push_match_blocks(
            &mut blocks,
            word,
            badge.as_deref(),
            show_pronunciation,
            show_examples,
        );
    }

    for sub in &result.subword_matches {
        blocks.push(RenderBlock {
            style: BlockStyle::Divider,
            text: String::new(),
        });
        push_match_blocks(&mut blocks, sub, None, show_pronunciation, show_examples);
    }

    if result.phrase_match.is_none() && result.word_match.is_none() {
        blocks.push(RenderBlock {
            style: BlockStyle::Headword,
            text: result.recognized_word.clone(),
        });
        blocks.push(RenderBlock {
            style: BlockStyle::Note,
            text: "Không tìm thấy mục từ phù hợp trong từ điển.".to_string(),
        });
    }

    blocks
}

fn push_match_blocks(
    blocks: &mut Vec<RenderBlock>,
    m: &LookupMatch,
    badge: Option<&str>,
    show_pronunciation: bool,
    show_examples: bool,
) {
    let entry: &DictEntry = &m.entry;
    let header = match badge {
        Some(b) => format!("{}  ({b})", entry.headword),
        None => entry.headword.clone(),
    };
    blocks.push(RenderBlock {
        style: BlockStyle::Headword,
        text: header,
    });
    if show_pronunciation && let Some(pron) = &entry.pronunciation {
        blocks.push(RenderBlock {
            style: BlockStyle::Pronunciation,
            text: pron.clone(),
        });
    }
    let max_sections = 6;
    for sec in entry.sections.iter().take(max_sections) {
        if let Some(pos) = &sec.pos {
            blocks.push(RenderBlock {
                style: BlockStyle::Pos,
                text: pos.clone(),
            });
        }
        for sense in sec.senses.iter().take(8) {
            if !sense.meaning.is_empty() {
                blocks.push(RenderBlock {
                    style: BlockStyle::Sense,
                    text: format!("• {}", sense.meaning),
                });
            }
            if show_examples {
                for ex in sense.examples.iter().take(2) {
                    let text = if ex.vietnamese.is_empty() {
                        format!("  {}", ex.english)
                    } else {
                        format!("  {} → {}", ex.english, ex.vietnamese)
                    };
                    blocks.push(RenderBlock {
                        style: BlockStyle::Example,
                        text,
                    });
                }
            }
        }
    }
    for note in entry.notes.iter().take(3) {
        blocks.push(RenderBlock {
            style: BlockStyle::Note,
            text: format!("! {note}"),
        });
    }
}

unsafe extern "system" fn popup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let _ = wparam;
    let _ = lparam;
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
