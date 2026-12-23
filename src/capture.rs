use image::{DynamicImage, RgbImage};
use std::ffi::c_void;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromPoint, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

#[derive(Debug, Clone, Copy)]
pub struct MonitorMetrics {
    pub monitor_rect: RECT,
    pub work_rect: RECT,
    pub dpi_x: u32,
    pub dpi_y: u32,
}

impl MonitorMetrics {
    pub fn scale_x(self) -> f32 {
        self.dpi_x as f32 / 96.0
    }

    pub fn scale_y(self) -> f32 {
        self.dpi_y as f32 / 96.0
    }
}

pub struct CapturedCrop {
    pub image: DynamicImage,
    pub cursor_in_crop_x: f32,
    pub cursor_in_crop_y: f32,
    pub screen_rect: RECT,
    pub monitor: MonitorMetrics,
}

pub fn set_per_monitor_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn current_cursor_pos() -> Result<(i32, i32), String> {
    let mut pt = POINT::default();
    unsafe {
        GetCursorPos(&mut pt).map_err(|e| format!("GetCursorPos failed: {e}"))?;
    }
    Ok((pt.x, pt.y))
}

pub fn monitor_at_point(x: i32, y: i32) -> MonitorMetrics {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut monitor_rect = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let mut work_rect = monitor_rect;
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            monitor_rect = mi.rcMonitor;
            work_rect = mi.rcWork;
        }
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_err() {
            dpi_x = 96;
            dpi_y = 96;
        }
        MonitorMetrics {
            monitor_rect,
            work_rect,
            dpi_x: dpi_x.max(96),
            dpi_y: dpi_y.max(96),
        }
    }
}

/// Capture `logical_w x logical_h` logical pixels centred on `(cursor_x, cursor_y)`,
/// clamped to the cursor's monitor bounds. Supports negative coordinates and mixed DPI.
pub fn capture_crop_around_cursor(
    cursor_x: i32,
    cursor_y: i32,
    logical_w: i32,
    logical_h: i32,
) -> Result<CapturedCrop, String> {
    let mon = monitor_at_point(cursor_x, cursor_y);
    let phys_w = ((logical_w as f32 * mon.scale_x()).round() as i32).max(64);
    let phys_h = ((logical_h as f32 * mon.scale_y()).round() as i32).max(48);

    let mon_w = (mon.monitor_rect.right - mon.monitor_rect.left).max(1);
    let mon_h = (mon.monitor_rect.bottom - mon.monitor_rect.top).max(1);
    let cap_w = phys_w.min(mon_w);
    let cap_h = phys_h.min(mon_h);

    let ideal_left = cursor_x - cap_w / 2;
    let ideal_top = cursor_y - cap_h / 2;
    let max_left = (mon.monitor_rect.right - cap_w).max(mon.monitor_rect.left);
    let max_top = (mon.monitor_rect.bottom - cap_h).max(mon.monitor_rect.top);

    let left = ideal_left.clamp(mon.monitor_rect.left, max_left);
    let top = ideal_top.clamp(mon.monitor_rect.top, max_top);
    let screen_rect = RECT {
        left,
        top,
        right: left + cap_w,
        bottom: top + cap_h,
    };

    let image = capture_screen_rect_bgra_to_rgb(left, top, cap_w, cap_h)?;

    Ok(CapturedCrop {
        image,
        cursor_in_crop_x: (cursor_x - left) as f32,
        cursor_in_crop_y: (cursor_y - top) as f32,
        screen_rect,
        monitor: mon,
    })
}

fn capture_screen_rect_bgra_to_rgb(
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> Result<DynamicImage, String> {
    if width <= 0 || height <= 0 {
        return Err("invalid capture dimensions".to_string());
    }
    unsafe {
        let hdc_screen = GetDC(None);
        if hdc_screen.is_invalid() {
            return Err("GetDC(screen) failed".to_string());
        }
        let hdc_mem = CreateCompatibleDC(hdc_screen);
        if hdc_mem.is_invalid() {
            let _ = ReleaseDC(None, hdc_screen);
            return Err("CreateCompatibleDC failed".to_string());
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits_ptr: *mut c_void = std::ptr::null_mut();
        let hbm = CreateDIBSection(hdc_screen, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
            .map_err(|e| {
                let _ = DeleteDC(hdc_mem);
                let _ = ReleaseDC(None, hdc_screen);
                format!("CreateDIBSection failed: {e}")
            })?;

        if bits_ptr.is_null() {
            let _ = DeleteObject(hbm);
            let _ = DeleteDC(hdc_mem);
            let _ = ReleaseDC(None, hdc_screen);
            return Err("CreateDIBSection returned null bits".to_string());
        }

        let old_obj = SelectObject(hdc_mem, hbm);
        let blt_res = BitBlt(
            hdc_mem,
            0,
            0,
            width,
            height,
            hdc_screen,
            left,
            top,
            SRCCOPY | CAPTUREBLT,
        );

        let rgb_img = if blt_res.is_ok() {
            let pixel_count = (width as usize) * (height as usize);
            let bgra = std::slice::from_raw_parts(bits_ptr as *const u8, pixel_count * 4);
            let mut rgb = Vec::with_capacity(pixel_count * 3);
            for chunk in bgra.as_chunks::<4>().0 {
                rgb.push(chunk[2]); // R
                rgb.push(chunk[1]); // G
                rgb.push(chunk[0]); // B
            }
            RgbImage::from_raw(width as u32, height as u32, rgb)
                .map(DynamicImage::ImageRgb8)
                .ok_or_else(|| "RgbImage buffer mismatch".to_string())
        } else {
            Err("BitBlt failed".to_string())
        };

        SelectObject(hdc_mem, old_obj);
        let _ = DeleteObject(hbm);
        let _ = DeleteDC(hdc_mem);
        let _ = ReleaseDC(None, hdc_screen);
        rgb_img
    }
}
