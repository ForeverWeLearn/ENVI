#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use envi::capture::{
    CapturedCrop, capture_crop_around_cursor, current_cursor_pos, set_per_monitor_dpi_awareness,
};
use envi::config::{
    AppConfig, append_log, config_path, crash_marker_path, gpu_cache_dir, load_or_create_config,
    resolve_asset_path, save_config, set_start_with_windows, to_wide_null,
};
use envi::dict::{Dictionary, LookupResult};
use envi::hotkey::{parse_hotkey, register_lookup_hotkey, unregister_lookup_hotkey};
use envi::ocr::{BackendChoice, OcrPipeline, OcrPipelineConfig, PickOutcome};
use envi::popup::{PopupWindow, WM_APP_CLOSE_POPUP, WM_APP_SCROLL_POPUP};
use envi::tray::{
    MENU_ABOUT, MENU_EXIT, MENU_OPEN_CONFIG, MENU_PAUSE, MENU_START_WITH_WINDOWS, TrayIcon,
    WM_APP_TRAY, open_path_with_shell,
};
use ocr_rs::Backend;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, HWND_MESSAGE, MB_ICONERROR,
    MB_ICONINFORMATION, MB_OK, MSG, MessageBoxW, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND,
    PostMessageW, PostQuitMessage, RegisterClassExW, TranslateMessage, WM_APP, WM_COMMAND,
    WM_DESTROY, WM_DEVICECHANGE, WM_DISPLAYCHANGE, WM_HOTKEY, WM_LBUTTONDBLCLK, WM_POWERBROADCAST,
    WM_RBUTTONUP, WNDCLASSEXW,
};
use windows::core::{PCWSTR, w};

const WM_APP_LOOKUP_DONE: u32 = WM_APP + 20;
const WM_APP_WORKER_NOTICE: u32 = WM_APP + 21;

struct LookupJob {
    seq: u64,
    cursor_x: i32,
    cursor_y: i32,
    crop: CapturedCrop,
}

struct LookupOutput {
    seq: u64,
    cursor_pos: (i32, i32),
    word_rect: Option<RECT>,
    monitor: envi::capture::MonitorMetrics,
    result: LookupResult,
}

enum WorkerMsg {
    Lookup(LookupJob),
    RecreateSession,
    Shutdown,
}

#[derive(Clone)]
struct NoticePayload {
    title: String,
    body: String,
    is_warning: bool,
    active_backend: Option<String>,
}

struct AppState {
    config: AppConfig,
    paused: bool,
    active_backend_label: String,
    latest_seq: Arc<AtomicU64>,
    worker_tx: mpsc::Sender<WorkerMsg>,
    results_rx: Arc<Mutex<VecDeque<LookupOutput>>>,
    notices_rx: Arc<Mutex<VecDeque<NoticePayload>>>,
    popup: PopupWindow,
    tray: TrayIcon,
}

thread_local! {
    static APP_STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

fn main() {
    set_per_monitor_dpi_awareness();

    // Enforce single instance via named mutex
    let mutex_name = to_wide_null(r"Local\ENVI_SingleInstance_Mutex");
    let _instance_mutex = unsafe {
        match CreateMutexW(None, true, PCWSTR(mutex_name.as_ptr())) {
            Ok(h) => {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    return;
                }
                h
            }
            Err(_) => return,
        }
    };

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let cfg_path = config_path();
    let cfg = load_or_create_config(&cfg_path);
    if cfg.start_with_windows {
        let _ = set_start_with_windows(true);
    }

    let dict_path = resolve_asset_path("data/dict.envi");
    let models_dir = resolve_asset_path("models");

    if !dict_path.exists() {
        show_fatal_error(&format!(
            "Dictionary file not found:\n{}\n\nRun build_dict or place dict.envi in data/.",
            dict_path.display()
        ));
        unsafe {
            CoUninitialize();
        }
        return;
    }

    let host_hwnd = match create_host_window() {
        Ok(h) => h,
        Err(e) => {
            show_fatal_error(&format!("Failed to create window: {e}"));
            unsafe {
                CoUninitialize();
            }
            return;
        }
    };

    let popup = match PopupWindow::create(host_hwnd, cfg.clamped_font_size()) {
        Ok(p) => p,
        Err(e) => {
            show_fatal_error(&format!("Failed to create Direct2D popup: {e}"));
            unsafe {
                CoUninitialize();
            }
            return;
        }
    };

    let tray = match TrayIcon::new(host_hwnd, "ENVI (Alt+Q)") {
        Ok(t) => t,
        Err(e) => {
            show_fatal_error(&format!("Failed to create tray icon: {e}"));
            unsafe {
                CoUninitialize();
            }
            return;
        }
    };

    match parse_hotkey(&cfg.hotkey).and_then(|spec| register_lookup_hotkey(host_hwnd, spec)) {
        Ok(()) => {}
        Err(err) => {
            append_log(&format!("Hotkey registration failed: {err}"));
            tray.show_balloon(
                "ENVI",
                &format!(
                    "Could not register hotkey {}. Update config.toml.",
                    cfg.hotkey
                ),
                true,
            );
        }
    }

    let latest_seq = Arc::new(AtomicU64::new(0));
    let results_queue = Arc::new(Mutex::new(VecDeque::new()));
    let notices_queue = Arc::new(Mutex::new(VecDeque::new()));
    let (worker_tx, worker_rx) = mpsc::channel::<WorkerMsg>();

    APP_STATE.with(|cell| {
        *cell.borrow_mut() = Some(AppState {
            config: cfg.clone(),
            paused: false,
            active_backend_label: cfg.backend.clone(),
            latest_seq: Arc::clone(&latest_seq),
            worker_tx: worker_tx.clone(),
            results_rx: Arc::clone(&results_queue),
            notices_rx: Arc::clone(&notices_queue),
            popup,
            tray,
        });
    });

    let host_hwnd_raw = host_hwnd.0 as isize;
    let worker_cfg = cfg.clone();
    let worker_seq = Arc::clone(&latest_seq);
    let worker_results = Arc::clone(&results_queue);
    let worker_notices = Arc::clone(&notices_queue);

    let worker_handle = thread::spawn(move || {
        worker_loop(
            host_hwnd_raw,
            worker_rx,
            worker_cfg,
            models_dir,
            dict_path,
            worker_seq,
            worker_results,
            worker_notices,
        );
    });

    // Standard Win32 message loop
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    let _ = worker_tx.send(WorkerMsg::Shutdown);
    let _ = worker_handle.join();

    APP_STATE.with(|cell| {
        *cell.borrow_mut() = None;
    });
    unsafe {
        CoUninitialize();
    }
}

#[allow(clippy::too_many_arguments)]
fn worker_loop(
    host_hwnd_raw: isize,
    rx: mpsc::Receiver<WorkerMsg>,
    cfg: AppConfig,
    models_dir: std::path::PathBuf,
    dict_path: std::path::PathBuf,
    latest_seq: Arc<AtomicU64>,
    results_queue: Arc<Mutex<VecDeque<LookupOutput>>>,
    notices_queue: Arc<Mutex<VecDeque<NoticePayload>>>,
) {
    let push_notice =
        |title: &str, body: &str, is_warning: bool, active_backend: Option<String>| {
            notices_queue.lock().unwrap().push_back(NoticePayload {
                title: title.to_string(),
                body: body.to_string(),
                is_warning,
                active_backend,
            });
            unsafe {
                let _ = PostMessageW(
                    HWND(host_hwnd_raw as *mut _),
                    WM_APP_WORKER_NOTICE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        };

    let dict = match Dictionary::open(&dict_path) {
        Ok(d) => d,
        Err(e) => {
            append_log(&format!("Failed to open dictionary: {e}"));
            push_notice(
                "ENVI",
                &format!("Failed to open dictionary: {e}"),
                true,
                None,
            );
            return;
        }
    };

    let build_ocr_cfg = |backend_override: Option<BackendChoice>| {
        let mut ocr_cfg = OcrPipelineConfig::with_defaults(&models_dir);
        ocr_cfg.backend = backend_override.unwrap_or_else(|| cfg.backend_choice());
        ocr_cfg.gpu_cache_dir = Some(gpu_cache_dir());
        ocr_cfg.crash_marker_path = Some(crash_marker_path());
        ocr_cfg
    };

    let mut pipeline = match OcrPipeline::load(build_ocr_cfg(None)) {
        Ok(p) => {
            let backend_name = p.active_backend().as_str().to_string();
            if cfg.backend_choice() != BackendChoice::Cpu && p.active_backend() == Backend::CPU {
                append_log("GPU OCR unavailable at startup; using CPU fallback.");
                push_notice(
                    "ENVI",
                    "GPU OCR unavailable; running on CPU fallback.",
                    true,
                    Some(backend_name),
                );
            } else {
                push_notice(
                    "ENVI",
                    &format!("Ready ({}, {}).", cfg.hotkey, backend_name),
                    false,
                    Some(backend_name),
                );
            }
            p
        }
        Err(e) => {
            append_log(&format!("OCR init failed: {e}"));
            push_notice(
                "ENVI",
                &format!("Failed to load OCR models: {e}"),
                true,
                None,
            );
            return;
        }
    };

    let mut cpu_fallback_logged = pipeline.active_backend() == Backend::CPU;

    while let Ok(msg) = rx.recv() {
        match msg {
            WorkerMsg::Shutdown => break,
            WorkerMsg::RecreateSession => {
                let target_choice = if cpu_fallback_logged {
                    Some(BackendChoice::Cpu)
                } else {
                    None
                };
                match OcrPipeline::load(build_ocr_cfg(target_choice)) {
                    Ok(p) => {
                        let name = p.active_backend().as_str().to_string();
                        pipeline = p;
                        push_notice(
                            "ENVI",
                            &format!("OCR session refreshed ({name})."),
                            false,
                            Some(name),
                        );
                    }
                    Err(e) => {
                        append_log(&format!("Session refresh failed, falling back to CPU: {e}"));
                        if let Ok(p) = OcrPipeline::load(build_ocr_cfg(Some(BackendChoice::Cpu))) {
                            pipeline = p;
                            cpu_fallback_logged = true;
                            push_notice(
                                "ENVI",
                                "GPU session lost; switched to CPU fallback.",
                                true,
                                Some("cpu".to_string()),
                            );
                        }
                    }
                }
            }
            WorkerMsg::Lookup(job) => {
                if job.seq != latest_seq.load(Ordering::Acquire) {
                    continue;
                }

                let mut active_crop = job.crop;
                let mut picked = run_pick_with_fallback(
                    &mut pipeline,
                    &build_ocr_cfg,
                    &mut cpu_fallback_logged,
                    &push_notice,
                    &active_crop,
                    true,
                );

                // If the detected line touches the left/right crop edge, widen and retry once.
                if matches!(picked, Ok(PickOutcome::NeedsWiderCapture)) {
                    if let Ok(wider) =
                        capture_crop_around_cursor(job.cursor_x, job.cursor_y, 900, 140)
                    {
                        active_crop = wider;
                        picked = run_pick_with_fallback(
                            &mut pipeline,
                            &build_ocr_cfg,
                            &mut cpu_fallback_logged,
                            &push_notice,
                            &active_crop,
                            false,
                        );
                    }
                }

                if job.seq != latest_seq.load(Ordering::Acquire) {
                    continue;
                }

                let scale = if pipeline.config().upscale_2x {
                    2.0
                } else {
                    1.0
                };
                let output = match picked {
                    Ok(PickOutcome::Word(pw)) => {
                        let token_refs: Vec<&str> = pw.tokens.iter().map(|s| s.as_str()).collect();
                        let lookup = dict.lookup_in_line(&token_refs, pw.hovered_index);
                        let word_rect = RECT {
                            left: active_crop.screen_rect.left
                                + (pw.word_rect.left() as f32 / scale).round() as i32,
                            top: active_crop.screen_rect.top
                                + (pw.word_rect.top() as f32 / scale).round() as i32,
                            right: active_crop.screen_rect.left
                                + (pw.word_rect.right() as f32 / scale).round() as i32,
                            bottom: active_crop.screen_rect.top
                                + (pw.word_rect.bottom() as f32 / scale).round() as i32,
                        };
                        Some(LookupOutput {
                            seq: job.seq,
                            cursor_pos: (job.cursor_x, job.cursor_y),
                            word_rect: Some(word_rect),
                            monitor: active_crop.monitor,
                            result: lookup,
                        })
                    }
                    Ok(PickOutcome::NoText) | Ok(PickOutcome::NeedsWiderCapture) => None,
                    Err(_) => None,
                };

                drop(active_crop);

                if let Some(out) = output {
                    results_queue.lock().unwrap().push_back(out);
                    unsafe {
                        let _ = PostMessageW(
                            HWND(host_hwnd_raw as *mut _),
                            WM_APP_LOOKUP_DONE,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            }
        }
    }
}

fn run_pick_with_fallback<F, N>(
    pipeline: &mut OcrPipeline,
    build_ocr_cfg: &F,
    cpu_fallback_logged: &mut bool,
    push_notice: &N,
    crop: &CapturedCrop,
    allow_edge_retry: bool,
) -> Result<PickOutcome, ocr_rs::OcrError>
where
    F: Fn(Option<BackendChoice>) -> OcrPipelineConfig,
    N: Fn(&str, &str, bool, Option<String>),
{
    let res = pipeline.pick_word(
        &crop.image,
        crop.cursor_in_crop_x,
        crop.cursor_in_crop_y,
        allow_edge_retry,
    );
    match res {
        Ok(outcome) => Ok(outcome),
        Err(err) if pipeline.active_backend() != Backend::CPU => {
            if !*cpu_fallback_logged {
                append_log(&format!(
                    "GPU OCR inference failed ({err}); switching to CPU."
                ));
                *cpu_fallback_logged = true;
                push_notice(
                    "ENVI",
                    "GPU OCR failed; switched to CPU fallback.",
                    true,
                    Some("cpu".to_string()),
                );
            }
            if let Ok(cpu_pipe) = OcrPipeline::load(build_ocr_cfg(Some(BackendChoice::Cpu))) {
                *pipeline = cpu_pipe;
                return pipeline.pick_word(
                    &crop.image,
                    crop.cursor_in_crop_x,
                    crop.cursor_in_crop_y,
                    allow_edge_retry,
                );
            }
            Err(err)
        }
        Err(err) => Err(err),
    }
}

fn create_host_window() -> Result<HWND, String> {
    unsafe {
        let hinst = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let class_name = w!("ENVI_Host_Wnd");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(host_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassExW(&wc);

        // Regular hidden top-level window (not HWND_MESSAGE) so it receives WM_POWERBROADCAST and WM_DISPLAYCHANGE.
        let _ = HWND_MESSAGE;
        CreateWindowExW(
            Default::default(),
            class_name,
            w!("ENVI Host"),
            Default::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            None,
        )
        .map_err(|e| format!("CreateWindowExW host: {e}"))
    }
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            APP_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    if !st.paused {
                        st.popup.hide();
                        if let Ok((cx, cy)) = current_cursor_pos() {
                            if let Ok(crop) = capture_crop_around_cursor(cx, cy, 500, 120) {
                                let seq = st.latest_seq.fetch_add(1, Ordering::AcqRel) + 1;
                                let _ = st.worker_tx.send(WorkerMsg::Lookup(LookupJob {
                                    seq,
                                    cursor_x: cx,
                                    cursor_y: cy,
                                    crop,
                                }));
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_APP_LOOKUP_DONE => {
            APP_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    let latest = st.latest_seq.load(Ordering::Acquire);
                    let mut final_out = None;
                    {
                        let mut q = st.results_rx.lock().unwrap();
                        while let Some(item) = q.pop_front() {
                            if item.seq == latest {
                                final_out = Some(item);
                            }
                        }
                    }
                    if let Some(out) = final_out {
                        st.popup
                            .show(out.result, out.cursor_pos, out.word_rect, out.monitor);
                    }
                }
            });
            LRESULT(0)
        }
        WM_APP_CLOSE_POPUP => {
            APP_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.popup.hide();
                }
            });
            LRESULT(0)
        }
        WM_APP_SCROLL_POPUP => {
            APP_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.popup.scroll_by_wheel(wparam.0 as isize as i16);
                }
            });
            LRESULT(0)
        }
        WM_APP_WORKER_NOTICE => {
            let notices: Vec<NoticePayload> = APP_STATE.with(|cell| {
                if let Some(st) = cell.borrow().as_ref() {
                    let mut q = st.notices_rx.lock().unwrap();
                    q.drain(..).collect()
                } else {
                    Vec::new()
                }
            });
            APP_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    for n in notices {
                        if let Some(b) = n.active_backend {
                            st.active_backend_label = b;
                        }
                        if n.is_warning {
                            st.tray.show_balloon(&n.title, &n.body, true);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_APP_TRAY => {
            let event = (lparam.0 as u32) & 0xFFFF;
            if event == WM_RBUTTONUP || event == WM_LBUTTONDBLCLK {
                APP_STATE.with(|cell| {
                    if let Some(st) = cell.borrow().as_ref() {
                        st.tray
                            .show_context_menu(st.paused, st.config.start_with_windows);
                    }
                });
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd = (wparam.0 & 0xFFFF) as usize;
            handle_menu_command(hwnd, cmd);
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            let ev = wparam.0 as u32;
            if ev == PBT_APMRESUMESUSPEND || ev == PBT_APMRESUMEAUTOMATIC {
                APP_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        st.popup.hide();
                        let _ = st.worker_tx.send(WorkerMsg::RecreateSession);
                    }
                });
            }
            LRESULT(1)
        }
        WM_DISPLAYCHANGE | WM_DEVICECHANGE => {
            APP_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.popup.hide();
                    if msg == WM_DEVICECHANGE {
                        let _ = st.worker_tx.send(WorkerMsg::RecreateSession);
                    }
                }
            });
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_DESTROY => {
            unregister_lookup_hotkey(hwnd);
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn handle_menu_command(hwnd: HWND, cmd: usize) {
    let about_info: Option<(String, String)> = APP_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else {
            return None;
        };

        match cmd {
            MENU_PAUSE => {
                st.paused = !st.paused;
                if st.paused {
                    st.popup.hide();
                    st.tray.set_tooltip("ENVI (Paused)");
                } else {
                    st.tray
                        .set_tooltip(&format!("ENVI ({})", st.config.hotkey));
                }
                None
            }
            MENU_START_WITH_WINDOWS => {
                let next = !st.config.start_with_windows;
                if set_start_with_windows(next).is_ok() {
                    st.config.start_with_windows = next;
                    let _ = save_config(&config_path(), &st.config);
                }
                None
            }
            MENU_OPEN_CONFIG => {
                let p = config_path();
                if !p.exists() {
                    let _ = save_config(&p, &st.config);
                }
                open_path_with_shell(&p);
                None
            }
            MENU_ABOUT => {
                let text = format!(
                    "ENVI v{}\n\
                     Offline English → Vietnamese hover dictionary\n\n\
                     Hotkey: {}\n\
                     Active OCR backend: {}\n\n\
                     Licences:\n\
                     • ENVI: GPL-3.0-or-later\n\
                     • Dictionary: Free Vietnamese Dictionary Project (Hồ Ngọc Đức, GPL-2.0-or-later)\n\
                     • PP-OCRv6 models, MNN, ocr-rs: Apache-2.0",
                    env!("CARGO_PKG_VERSION"),
                    st.config.hotkey,
                    st.active_backend_label
                );
                Some(("About ENVI".to_string(), text))
            }
            MENU_EXIT => {
                st.popup.hide();
                unsafe {
                    let _ = PostMessageW(
                        hwnd,
                        windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
                None
            }
            _ => None,
        }
    });

    if let Some((title, body)) = about_info {
        let wtitle = to_wide_null(&title);
        let wbody = to_wide_null(&body);
        unsafe {
            MessageBoxW(
                hwnd,
                PCWSTR(wbody.as_ptr()),
                PCWSTR(wtitle.as_ptr()),
                MB_OK | MB_ICONINFORMATION,
            );
        }
    }
}

fn show_fatal_error(msg: &str) {
    let wtitle = to_wide_null("ENVI — Error");
    let wbody = to_wide_null(msg);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(wbody.as_ptr()),
            PCWSTR(wtitle.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}
