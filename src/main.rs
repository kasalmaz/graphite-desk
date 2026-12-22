#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio_viz;
mod config;
mod icons;
mod media;
mod system_ext;
mod telemetry;
mod widgets;
mod win32_host;

use audio_viz::{AudioFrame, AudioVisualizer};
use config::AppConfig;
use icons::IconCache;
use media::{MediaCommand, MediaController};
use serde::Deserialize;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime};
use system_ext::{ClipboardTracker, ShelfManager};
use telemetry::TelemetryState;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder};
use widgets::WidgetEngine;
use win32_host::{DesktopGuard, MonitorGeometry, NativeWindow, RegionShape};
use windows::core::w;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MessageBoxW, PostQuitMessage, TranslateMessage, MB_ICONERROR,
    MB_OK, MSG,
};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::http::{header, Response};
use wry::{Rect, WebContext, WebViewBuilder};

#[derive(Debug)]
enum AppEvent {
    Tick,
    CheckWake,
    SystemResume,
    WidgetsChanged,
    DesktopItemsChanged,
    ShelfChanged,
    AudioFrame(AudioFrame),
    IpcMessage(String),
    MenuCommand(String),
    ResolveAsync(String, Value),
}

#[derive(Deserialize)]
struct IpcPacket {
    #[serde(rename = "reqId")]
    req_id: Option<String>,
    #[serde(rename = "widgetId")]
    widget_id: Option<String>,
    action: String,
    #[serde(default)]
    payload: Value,
}

fn create_tray_icon() -> Icon {
    let size = 32u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let idx = ((y * size + x) * 4) as usize;
            let dx = x as f32 - 15.5;
            let dy = y as f32 - 15.5;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= 14.0 {
                let is_ring = dist >= 11.8 || (dist >= 4.0 && dist <= 5.2);
                if is_ring {
                    rgba[idx] = 225;
                    rgba[idx + 1] = 228;
                    rgba[idx + 2] = 232;
                    rgba[idx + 3] = 255;
                } else {
                    rgba[idx] = 30;
                    rgba[idx + 1] = 32;
                    rgba[idx + 2] = 36;
                    rgba[idx + 3] = 255;
                }
            }
        }
    }
    Icon::from_rgba(rgba, size, size).expect("valid tray icon rgba")
}

fn respond_with(status: u16, mime: &str, body: Cow<'static, [u8]>) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "no-store")
        .body(body)
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(&[] as &[u8])))
}

fn push_event(queue: &Arc<Mutex<VecDeque<AppEvent>>>, win: &NativeWindow, ev: AppEvent) {
    if let Ok(mut q) = queue.lock() {
        q.push_back(ev);
    }
    win.wake();
}

fn push_audio_frame(queue: &Arc<Mutex<VecDeque<AppEvent>>>, win: &NativeWindow, frame: AudioFrame) {
    if let Ok(mut q) = queue.lock() {
        if let Some(existing) = q.iter_mut().find(|ev| matches!(ev, AppEvent::AudioFrame(_))) {
            *existing = AppEvent::AudioFrame(frame);
            return;
        }
        q.push_back(AppEvent::AudioFrame(frame));
    }
    win.wake();
}

fn audio_viz_needed(cfg: &AppConfig) -> bool {
    let Some(w) = cfg.widgets.get("spotify-vinyl") else {
        return true;
    };
    if !w.enabled {
        return false;
    }
    let glow = w
        .settings
        .get("eq_glow")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let waves = w
        .settings
        .get("eq_waves")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    glow || waves
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn extract_query_param(query: Option<&str>, key: &str) -> Option<String> {
    let q = query?;
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(percent_decode(v));
            }
        }
    }
    None
}

fn main() {
    win32_host::enable_per_monitor_dpi();

    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--restore-icons" || a == "--quit") {
        win32_host::close_existing_instance();
        win32_host::force_restore_desktop_icons();
        return;
    }

    win32_host::close_existing_instance();
    win32_host::install_crash_restore_hooks();

    unsafe {
        let _ = OleInitialize(None);
    }

    let engine = Arc::new(WidgetEngine::discover());
    let _ = std::env::set_current_dir(&engine.root_dir);
    if args.iter().any(|a| a == "--autostart") {
        win32_host::wait_for_desktop_shell(8000);
    }

    let icon_cache = Arc::new(IconCache::new());
    let shelf_mgr = Arc::new(ShelfManager::new(&engine.root_dir));
    let mut loaded_cfg = AppConfig::load(&engine.root_dir);
    loaded_cfg.autostart = system_ext::is_autostart_enabled();
    let app_config = Arc::new(Mutex::new(loaded_cfg));

    let desktop_guard = Arc::new(DesktopGuard::new());
    let media_ctrl = Arc::new(MediaController::start());
    let audio_viz = AudioVisualizer::start();
    let mut telemetry = TelemetryState::new();
    let mut clip_tracker = ClipboardTracker::new();

    if let Ok(cfg) = app_config.lock() {
        audio_viz.set_enabled(audio_viz_needed(&cfg));
    }

    let mut geom: MonitorGeometry = win32_host::query_primary_geometry(None);
    let native_win = Arc::new(NativeWindow::create(&geom).expect("failed to create Win32 desktop host"));
    geom = win32_host::query_primary_geometry(Some(native_win.hwnd));
    native_win.reposition(&geom);

    {
        let cfg = app_config.lock().unwrap();
        if cfg.hide_windows_icons {
            let _ = desktop_guard.hide_icons();
        }
    }

    // Меню системного трея
    let tray_menu = Menu::new();
    let item_settings = MenuItem::with_id("open_settings", "Настроить рабочий стол...", true, None);
    let item_edit_layout = MenuItem::with_id("edit_layout", "Изменить расположение виджетов", true, None);
    let item_cutout = MenuItem::with_id("mode:cutout", "Оформление: Парящие виджеты", true, None);
    let item_acrylic = MenuItem::with_id("mode:acrylic_full", "Оформление: Дымчатое стекло", true, None);
    let item_matte = MenuItem::with_id("mode:matte_full", "Оформление: Матовый графит", true, None);
    let item_reload = MenuItem::with_id("reload", "Обновить виджеты", true, None);
    let item_quit = MenuItem::with_id("quit", "Выйти и вернуть обычный стол", true, None);

    let _ = tray_menu.append_items(&[
        &item_settings,
        &item_edit_layout,
        &PredefinedMenuItem::separator(),
        &item_cutout,
        &item_acrylic,
        &item_matte,
        &PredefinedMenuItem::separator(),
        &item_reload,
        &PredefinedMenuItem::separator(),
        &item_quit,
    ]);

    let _tray = TrayIconBuilder::new()
        .with_menu(Box::new(tray_menu))
        .with_tooltip("Graphite Desk — рабочий стол")
        .with_icon(create_tray_icon())
        .build()
        .ok();

    let queue: Arc<Mutex<VecDeque<AppEvent>>> = Arc::new(Mutex::new(VecDeque::new()));
    let occluded_flag = Arc::new(AtomicBool::new(false));

    let menu_q = Arc::clone(&queue);
    let menu_win = Arc::clone(&native_win);
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        push_event(&menu_q, &menu_win, AppEvent::MenuCommand(event.id.0));
    })));

    // Фоновый тик телеметрии / медиа / буфера обмена + детектор пробуждения после сна
    let tick_q = Arc::clone(&queue);
    let tick_win = Arc::clone(&native_win);
    let tick_occ = Arc::clone(&occluded_flag);
    thread::spawn(move || {
        let mut last_wall = SystemTime::now();
        let mut elapsed_ms: u64 = 0;
        loop {
            let is_occ = tick_occ.load(Ordering::Relaxed);
            let step_ms: u64 = if is_occ { 300 } else { 1000 };
            thread::sleep(Duration::from_millis(step_ms));
            elapsed_ms = elapsed_ms.saturating_add(step_ms);

            let now = SystemTime::now();
            let gap_sec = now.duration_since(last_wall).map(|d| d.as_secs()).unwrap_or(1);
            last_wall = now;
            if gap_sec > 4 {
                push_event(&tick_q, &tick_win, AppEvent::SystemResume);
                let q2 = Arc::clone(&tick_q);
                let w2 = Arc::clone(&tick_win);
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(1500));
                    push_event(&q2, &w2, AppEvent::SystemResume);
                });
            }

            if elapsed_ms >= 1000 {
                elapsed_ms = 0;
                push_event(&tick_q, &tick_win, AppEvent::Tick);
            } else if is_occ {
                push_event(&tick_q, &tick_win, AppEvent::CheckWake);
            }
        }
    });

    // Фоновый Hot Reload для папки widgets/, Desktop и storage/shelf/
    let watch_eng = Arc::clone(&engine);
    let watch_shelf = Arc::clone(&shelf_mgr);
    let watch_q = Arc::clone(&queue);
    let watch_win = Arc::clone(&native_win);
    let watch_occ = Arc::clone(&occluded_flag);
    thread::spawn(move || {
        let mut last_w = watch_eng.widgets_fingerprint();
        let mut last_d = watch_eng.desktop_fingerprint();
        let mut last_s = watch_shelf.shelf_fingerprint();
        loop {
            thread::sleep(Duration::from_secs(3));
            if watch_occ.load(Ordering::Relaxed) {
                continue;
            }
            let cur_w = watch_eng.widgets_fingerprint();
            if cur_w != last_w {
                last_w = cur_w;
                push_event(&watch_q, &watch_win, AppEvent::WidgetsChanged);
            }
            let cur_d = watch_eng.desktop_fingerprint();
            if cur_d != last_d {
                last_d = cur_d;
                push_event(&watch_q, &watch_win, AppEvent::DesktopItemsChanged);
            }
            let cur_s = watch_shelf.shelf_fingerprint();
            if cur_s != last_s {
                last_s = cur_s;
                push_event(&watch_q, &watch_win, AppEvent::ShelfChanged);
            }
        }
    });

    // Поток отправки спектра звука для эквалайзера (~25 FPS только пока включён и играет музыка)
    let viz_ref = Arc::clone(&audio_viz);
    let viz_q = Arc::clone(&queue);
    let viz_win = Arc::clone(&native_win);
    thread::spawn(move || {
        let mut prev_active = false;
        loop {
            if !viz_ref.is_enabled() {
                if prev_active {
                    prev_active = false;
                    push_audio_frame(&viz_q, &viz_win, AudioFrame::default());
                }
                thread::sleep(Duration::from_millis(250));
                continue;
            }
            thread::sleep(Duration::from_millis(40));
            let frame = viz_ref.snapshot();
            if frame.active || prev_active {
                prev_active = frame.active;
                push_audio_frame(&viz_q, &viz_win, frame);
            }
        }
    });

    // Сборка WebView2 поверх чистого Win32 окна
    let proto_engine = Arc::clone(&engine);
    let proto_cfg = Arc::clone(&app_config);
    let proto_icons = Arc::clone(&icon_cache);
    let proto_shelf = Arc::clone(&shelf_mgr);
    let proto_media = Arc::clone(&media_ctrl);
    let proto_hwnd_raw = native_win.hwnd.0 as isize;

    let ipc_q = Arc::clone(&queue);
    let ipc_win = Arc::clone(&native_win);

    let webview_data_dir = engine.root_dir.join("storage").join("webview2");
    let _ = std::fs::create_dir_all(&webview_data_dir);
    let mut web_context = WebContext::new(Some(webview_data_dir));

    let webview = match WebViewBuilder::new_with_web_context(&mut web_context)
        .with_transparent(true)
        .with_bounds(Rect {
            position: PhysicalPosition::new(0, 0).into(),
            size: PhysicalSize::new(geom.mon_w as u32, geom.mon_h as u32).into(),
        })
        .with_custom_protocol("desk".into(), move |_id, request| {
            let uri = request.uri();
            let raw_path = uri.path();
            let path = if raw_path == "/" || raw_path.is_empty() {
                "/shell/index.html"
            } else {
                raw_path
            };

            if path == "/api/widgets" {
                let list = proto_engine.scan_widgets();
                let json_bytes = serde_json::to_vec(&list).unwrap_or_else(|_| b"[]".to_vec());
                return respond_with(200, "application/json; charset=utf-8", Cow::Owned(json_bytes));
            }

            if path == "/api/config" {
                let cfg = proto_cfg.lock().map(|g| g.clone()).unwrap_or_default();
                let json_bytes = serde_json::to_vec(&cfg).unwrap_or_else(|_| b"{}".to_vec());
                return respond_with(200, "application/json; charset=utf-8", Cow::Owned(json_bytes));
            }

            if path == "/api/geometry" {
                let h = windows::Win32::Foundation::HWND(proto_hwnd_raw as *mut std::ffi::c_void);
                let g = win32_host::query_primary_geometry(Some(h));
                let json_bytes = serde_json::to_vec(&g).unwrap_or_else(|_| b"{}".to_vec());
                return respond_with(200, "application/json; charset=utf-8", Cow::Owned(json_bytes));
            }

            if path == "/api/wallpaper" {
                if let Some((bytes, mime)) = proto_engine.read_current_wallpaper() {
                    return respond_with(200, mime, Cow::Owned(bytes));
                }
                return respond_with(404, "text/plain; charset=utf-8", Cow::Borrowed(b"Wallpaper not found"));
            }

            if path == "/api/desktop-items" {
                let cfg = proto_cfg.lock().map(|g| g.clone()).unwrap_or_default();
                let items = proto_engine.list_desktop_items(&cfg);
                let json_bytes = serde_json::to_vec(&items).unwrap_or_else(|_| b"[]".to_vec());
                return respond_with(200, "application/json; charset=utf-8", Cow::Owned(json_bytes));
            }

            if path == "/api/icon" {
                if let Some(target_path) = extract_query_param(uri.query(), "path") {
                    if let Some(png) = proto_icons.get_icon_png(&target_path) {
                        return respond_with(200, "image/png", Cow::Owned(png));
                    }
                }
                return respond_with(404, "text/plain; charset=utf-8", Cow::Borrowed(b"Icon not found"));
            }

            if path == "/api/shelf" {
                let list = proto_shelf.list();
                let json_bytes = serde_json::to_vec(&list).unwrap_or_else(|_| b"[]".to_vec());
                return respond_with(200, "application/json; charset=utf-8", Cow::Owned(json_bytes));
            }

            if path == "/api/media/cover" {
                if let Some((bytes, mime)) = proto_media.current_cover() {
                    return Response::builder()
                        .status(200)
                        .header(header::CONTENT_TYPE, mime)
                        .header(header::CACHE_CONTROL, "public, max-age=3600")
                        .body(Cow::Owned(bytes))
                        .unwrap_or_else(|_| Response::new(Cow::Borrowed(&[] as &[u8])));
                }
                return respond_with(404, "text/plain; charset=utf-8", Cow::Borrowed(b"Cover not found"));
            }

            if let Some(rel) = path.strip_prefix("/shell/") {
                if let Some((bytes, mime)) = proto_engine.read_asset("shell", rel) {
                    return respond_with(200, mime, Cow::Owned(bytes));
                }
            } else if let Some(rel) = path.strip_prefix("/widgets/") {
                if let Some((bytes, mime)) = proto_engine.read_asset("widgets", rel) {
                    return respond_with(200, mime, Cow::Owned(bytes));
                }
            }

            respond_with(404, "text/plain; charset=utf-8", Cow::Borrowed(b"Not Found"))
        })
        .with_ipc_handler(move |request| {
            push_event(&ipc_q, &ipc_win, AppEvent::IpcMessage(request.body().clone()));
        })
        .with_url("http://desk.localhost/shell/index.html")
        .build(native_win.as_ref())
    {
        Ok(wv) => wv,
        Err(_) => {
            let _ = desktop_guard.show_icons();
            unsafe {
                MessageBoxW(
                    None,
                    w!("Не удалось запустить движок интерфейса (WebView2).\n\nУбедитесь, что файл WebView2Loader.dll лежит рядом с GraphiteDesk.exe и в Windows установлен Microsoft Edge WebView2 Runtime."),
                    w!("Graphite Desk — ошибка запуска"),
                    MB_OK | MB_ICONERROR,
                );
                OleUninitialize();
            }
            return;
        }
    };

    // Стартовый тик
    push_event(&queue, &native_win, AppEvent::Tick);

    let mut was_paused = false;
    let mut occluded_streak: u8 = 0;
    let mut webview_hidden = false;
    let mut tick_count: u64 = 0;
    let mut msg = MSG::default();

    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);

            if win32_host::take_resume_dirty() {
                push_event(&queue, &native_win, AppEvent::SystemResume);
            }

            if win32_host::take_geometry_dirty() {
                geom = win32_host::query_primary_geometry(Some(native_win.hwnd));
                native_win.reposition(&geom);
                let _ = webview.set_bounds(Rect {
                    position: PhysicalPosition::new(0, 0).into(),
                    size: PhysicalSize::new(geom.mon_w as u32, geom.mon_h as u32).into(),
                });
                if let Ok(g_str) = serde_json::to_string(&geom) {
                    let script = format!("window.__deskDispatch && window.__deskDispatch('geometry', {g_str});");
                    let _ = webview.evaluate_script(&script);
                }
            }

            loop {
                let ev = {
                    let Ok(mut q) = queue.lock() else { break };
                    q.pop_front()
                };
                let Some(ev) = ev else { break };

                match ev {
                    AppEvent::SystemResume => {
                        occluded_streak = 0;
                        occluded_flag.store(false, Ordering::Relaxed);
                        media_ctrl.set_paused(false);
                        if webview_hidden {
                            let _ = webview.set_visible(true);
                            webview_hidden = false;
                        }
                        geom = win32_host::query_primary_geometry(Some(native_win.hwnd));
                        native_win.reattach_desktop(&geom);
                        let hide_icons = app_config
                            .lock()
                            .map(|c| c.hide_windows_icons)
                            .unwrap_or(true);
                        desktop_guard.ensure_synced(hide_icons);
                        let _ = webview.set_bounds(Rect {
                            position: PhysicalPosition::new(0, 0).into(),
                            size: PhysicalSize::new(geom.mon_w as u32, geom.mon_h as u32).into(),
                        });
                        was_paused = false;
                        if let Ok(g_str) = serde_json::to_string(&geom) {
                            let script = format!("window.__deskDispatch && window.__deskDispatch('resume', {g_str});");
                            let _ = webview.evaluate_script(&script);
                        }
                    }
                    AppEvent::CheckWake => {
                        if !webview_hidden && !was_paused {
                            continue;
                        }
                        let pause_enabled = app_config
                            .lock()
                            .map(|c| c.pause_on_fullscreen)
                            .unwrap_or(true);
                        let occluded = pause_enabled && win32_host::is_desktop_occluded(native_win.hwnd, &geom);
                        if !occluded {
                            occluded_streak = 0;
                            occluded_flag.store(false, Ordering::Relaxed);
                            media_ctrl.set_paused(false);
                            if webview_hidden {
                                let _ = webview.set_visible(true);
                                webview_hidden = false;
                            }
                            push_event(&queue, &native_win, AppEvent::Tick);
                        }
                    }
                    AppEvent::Tick => {
                        tick_count = tick_count.wrapping_add(1);
                        let (pause_enabled, hide_icons, need_viz) = app_config
                            .lock()
                            .map(|c| (c.pause_on_fullscreen, c.hide_windows_icons, audio_viz_needed(&c)))
                            .unwrap_or((true, true, true));
                        if tick_count % 5 == 0 {
                            desktop_guard.ensure_synced(hide_icons);
                        }
                        let occluded = pause_enabled && win32_host::is_desktop_occluded(native_win.hwnd, &geom);
                        audio_viz.set_enabled(!occluded && need_viz);

                        if occluded {
                            occluded_streak = occluded_streak.saturating_add(1);
                            occluded_flag.store(true, Ordering::Relaxed);
                            media_ctrl.set_paused(true);
                            if !was_paused {
                                was_paused = true;
                                let _ = webview.evaluate_script(
                                    "window.__deskDispatch && window.__deskDispatch('tick', {\"paused\": true});",
                                );
                            }
                            if !webview_hidden && occluded_streak >= 2 {
                                let _ = webview.set_visible(false);
                                webview_hidden = true;
                            }
                            continue;
                        }

                        occluded_streak = 0;
                        occluded_flag.store(false, Ordering::Relaxed);
                        media_ctrl.set_paused(false);
                        if webview_hidden {
                            let _ = webview.set_visible(true);
                            webview_hidden = false;
                        }
                        was_paused = false;
                        let media_snap = media_ctrl.snapshot();
                        let sys_snap = telemetry.snapshot();
                        let clip_snap = clip_tracker.poll();
                        let icons_hidden = desktop_guard.is_icons_hidden();

                        let payload = json!({
                            "paused": false,
                            "media": media_snap,
                            "system": sys_snap,
                            "clipboard": clip_snap,
                            "iconsHidden": icons_hidden
                        });

                        if let Ok(json_str) = serde_json::to_string(&payload) {
                            let script = format!("window.__deskDispatch && window.__deskDispatch('tick', {json_str});");
                            let _ = webview.evaluate_script(&script);
                        }
                    }
                    AppEvent::WidgetsChanged => {
                        let _ = webview.evaluate_script(
                            "window.__deskDispatch && window.__deskDispatch('reload', {});",
                        );
                    }
                    AppEvent::DesktopItemsChanged => {
                        let _ = webview.evaluate_script(
                            "window.__deskDispatch && window.__deskDispatch('desktop_items_changed', {});",
                        );
                    }
                    AppEvent::ShelfChanged => {
                        let _ = webview.evaluate_script(
                            "window.__deskDispatch && window.__deskDispatch('shelf_changed', {});",
                        );
                    }
                    AppEvent::AudioFrame(frame) => {
                        if !was_paused && !webview_hidden {
                            if let Ok(json_str) = serde_json::to_string(&frame) {
                                let script = format!(
                                    "window.__deskDispatch && window.__deskDispatch('audio', {json_str});"
                                );
                                let _ = webview.evaluate_script(&script);
                            }
                        }
                    }
                    AppEvent::MenuCommand(id) => match id.as_str() {
                        "quit" => {
                            let _ = desktop_guard.show_icons();
                            PostQuitMessage(0);
                        }
                        "open_settings" => {
                            occluded_streak = 0;
                            occluded_flag.store(false, Ordering::Relaxed);
                            media_ctrl.set_paused(false);
                            if webview_hidden {
                                let _ = webview.set_visible(true);
                                webview_hidden = false;
                            }
                            let _ = webview.evaluate_script(
                                "window.__deskDispatch && window.__deskDispatch('open_settings', {});",
                            );
                        }
                        "edit_layout" => {
                            occluded_streak = 0;
                            occluded_flag.store(false, Ordering::Relaxed);
                            media_ctrl.set_paused(false);
                            if webview_hidden {
                                let _ = webview.set_visible(true);
                                webview_hidden = false;
                            }
                            win32_host::apply_window_regions(native_win.hwnd, &[], geom.scale_factor, true);
                            let _ = webview.evaluate_script(
                                "window.__deskDispatch && window.__deskDispatch('edit_layout', {});",
                            );
                        }
                        "reload" => {
                            let _ = webview.evaluate_script(
                                "window.__deskDispatch && window.__deskDispatch('reload', {});",
                            );
                        }
                        "mode:cutout" | "mode:matte_full" | "mode:acrylic_full" => {
                            let mode = id.strip_prefix("mode:").unwrap_or("cutout").to_string();
                            if let Ok(mut cfg) = app_config.lock() {
                                cfg.desktop_mode = mode.clone();
                                let _ = cfg.save(&engine.root_dir);
                            }
                            if mode != "cutout" {
                                win32_host::apply_window_regions(native_win.hwnd, &[], geom.scale_factor, true);
                            }
                            let script = format!(
                                "window.__deskDispatch && window.__deskDispatch('surface', {{\"mode\": \"{}\"}});",
                                mode
                            );
                            let _ = webview.evaluate_script(&script);
                        }
                        _ => {}
                    },
                    AppEvent::ResolveAsync(rid, data) => {
                        if let (Ok(rid_json), Ok(data_json)) =
                            (serde_json::to_string(&rid), serde_json::to_string(&data))
                        {
                            let script = format!(
                                "window.__deskResolve && window.__deskResolve({rid_json}, {data_json});"
                            );
                            let _ = webview.evaluate_script(&script);
                        }
                    }
                    AppEvent::IpcMessage(raw) => {
                        let Ok(pkt) = serde_json::from_str::<IpcPacket>(&raw) else {
                            continue;
                        };
                        let widget_id = pkt.widget_id.unwrap_or_default();
                        let req_id = pkt.req_id;

                        if pkt.action == "shell.run" {
                            let eng = Arc::clone(&engine);
                            let q_bg = Arc::clone(&queue);
                            let win_bg = Arc::clone(&native_win);
                            let wid = widget_id.clone();
                            let rid = req_id.clone();
                            let payload = pkt.payload.clone();
                            thread::spawn(move || {
                                let cmd = payload.get("cmd").and_then(|v| v.as_str()).unwrap_or("");
                                let args: Vec<String> = payload
                                    .get("args")
                                    .and_then(|v| v.as_array())
                                    .map(|arr| {
                                        arr.iter()
                                            .filter_map(|x| x.as_str().map(|s| s.to_string()))
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                let res = eng.run_command(&wid, cmd, args);
                                if let Some(id) = rid {
                                    push_event(&q_bg, &win_bg, AppEvent::ResolveAsync(id, res));
                                }
                            });
                            continue;
                        }

                        if pkt.action == "shelf.addFile" {
                            let sm = Arc::clone(&shelf_mgr);
                            let q_bg = Arc::clone(&queue);
                            let win_bg = Arc::clone(&native_win);
                            let rid = req_id.clone();
                            let payload = pkt.payload.clone();
                            thread::spawn(move || {
                                let name = payload.get("name").and_then(|v| v.as_str()).unwrap_or("file.bin");
                                let data_b64 = payload.get("dataBase64").and_then(|v| v.as_str()).unwrap_or("");
                                let res = match sm.add_file_base64(name, data_b64) {
                                    Ok(item) => json!({ "ok": true, "item": item, "items": sm.list() }),
                                    Err(e) => json!({ "ok": false, "error": e }),
                                };
                                if let Some(id) = rid {
                                    push_event(&q_bg, &win_bg, AppEvent::ResolveAsync(id, res));
                                }
                            });
                            continue;
                        }

                        if pkt.action == "shelf.paste" {
                            let sm = Arc::clone(&shelf_mgr);
                            let q_bg = Arc::clone(&queue);
                            let win_bg = Arc::clone(&native_win);
                            let rid = req_id.clone();
                            thread::spawn(move || {
                                let res = match sm.paste_from_clipboard() {
                                    Ok((added, message)) => json!({
                                        "ok": true,
                                        "added": added,
                                        "message": message,
                                        "items": sm.list()
                                    }),
                                    Err(e) => json!({ "ok": false, "error": e }),
                                };
                                if let Some(id) = rid {
                                    push_event(&q_bg, &win_bg, AppEvent::ResolveAsync(id, res));
                                }
                            });
                            continue;
                        }

                        let response_data: Value = match pkt.action.as_str() {
                            "desktop.setRegions" => {
                                let full_screen = pkt
                                    .payload
                                    .get("fullScreen")
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false);
                                let shapes: Vec<RegionShape> = pkt
                                    .payload
                                    .get("shapes")
                                    .cloned()
                                    .and_then(|v| serde_json::from_value(v).ok())
                                    .unwrap_or_default();
                                win32_host::apply_window_regions(
                                    native_win.hwnd,
                                    &shapes,
                                    geom.scale_factor,
                                    full_screen,
                                );
                                json!({ "ok": true, "count": shapes.len() })
                            }
                            "config.get" => {
                                let cfg = app_config.lock().map(|g| g.clone()).unwrap_or_default();
                                json!({ "config": cfg, "geometry": geom })
                            }
                            "config.save" => {
                                if let Some(cfg_val) = pkt.payload.get("config") {
                                    if let Ok(mut new_cfg) = serde_json::from_value::<AppConfig>(cfg_val.clone()) {
                                        new_cfg.sanitize();
                                        let save_res = new_cfg.save(&engine.root_dir);
                                        if new_cfg.hide_windows_icons {
                                            let _ = desktop_guard.hide_icons();
                                        } else {
                                            let _ = desktop_guard.show_icons();
                                        }
                                        let _ = system_ext::set_autostart(new_cfg.autostart);

                                        let mode = new_cfg.desktop_mode.clone();
                                        if mode != "cutout" {
                                            win32_host::apply_window_regions(
                                                native_win.hwnd,
                                                &[],
                                                geom.scale_factor,
                                                true,
                                            );
                                        }
                                        audio_viz.set_enabled(audio_viz_needed(&new_cfg));
                                        if let Ok(mut guard) = app_config.lock() {
                                            *guard = new_cfg.clone();
                                        }
                                        if let Ok(cfg_str) = serde_json::to_string(&new_cfg) {
                                            let script = format!(
                                                "window.__deskDispatch && window.__deskDispatch('config', {cfg_str});"
                                            );
                                            let _ = webview.evaluate_script(&script);
                                        }
                                        let script_s = format!(
                                            "window.__deskDispatch && window.__deskDispatch('surface', {{\"mode\": \"{}\"}});",
                                            mode
                                        );
                                        let _ = webview.evaluate_script(&script_s);
                                        match save_res {
                                            Ok(()) => json!({ "ok": true, "config": new_cfg }),
                                            Err(e) => json!({ "ok": false, "error": e }),
                                        }
                                    } else {
                                        json!({ "ok": false, "error": "Неверный формат настроек" })
                                    }
                                } else {
                                    json!({ "ok": false, "error": "Нет объекта config" })
                                }
                            }
                            "config.reset" => {
                                let mut fresh = AppConfig::default();
                                fresh.sanitize();
                                let _ = fresh.save(&engine.root_dir);
                                let _ = system_ext::set_autostart(false);
                                let _ = desktop_guard.hide_icons();
                                audio_viz.set_enabled(audio_viz_needed(&fresh));
                                if let Ok(mut guard) = app_config.lock() {
                                    *guard = fresh.clone();
                                }
                                if let Ok(cfg_str) = serde_json::to_string(&fresh) {
                                    let script = format!(
                                        "window.__deskDispatch && window.__deskDispatch('config', {cfg_str});"
                                    );
                                    let _ = webview.evaluate_script(&script);
                                }
                                json!({ "ok": true, "config": fresh })
                            }
                            "media.playPause" => {
                                media_ctrl.send(MediaCommand::PlayPause);
                                json!({ "ok": true })
                            }
                            "media.next" => {
                                media_ctrl.send(MediaCommand::Next);
                                json!({ "ok": true })
                            }
                            "media.prev" => {
                                media_ctrl.send(MediaCommand::Prev);
                                json!({ "ok": true })
                            }
                            "media.seek" => {
                                let sec = pkt
                                    .payload
                                    .get("positionSec")
                                    .and_then(|v| v.as_f64())
                                    .unwrap_or(0.0);
                                media_ctrl.send(MediaCommand::Seek(sec));
                                json!({ "ok": true })
                            }
                            "system.toggleMute" => {
                                let muted = telemetry.toggle_mute();
                                json!({ "is_muted": muted })
                            }
                            "system.setVolume" => {
                                let vol = pkt
                                    .payload
                                    .get("volume")
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(50) as u8;
                                let applied = telemetry.set_volume(vol);
                                json!({ "volume_percent": applied })
                            }
                            "clipboard.copy" => {
                                let txt = pkt.payload.get("text").and_then(|v| v.as_str()).unwrap_or("");
                                match system_ext::write_clipboard_text(txt) {
                                    Ok(()) => json!({ "ok": true }),
                                    Err(e) => json!({ "ok": false, "error": e }),
                                }
                            }
                            "shelf.list" => {
                                json!({ "ok": true, "items": shelf_mgr.list() })
                            }
                            "shelf.addText" => {
                                let txt = pkt.payload.get("text").and_then(|v| v.as_str()).unwrap_or("");
                                match shelf_mgr.add_text(txt) {
                                    Ok(item) => json!({ "ok": true, "item": item, "items": shelf_mgr.list() }),
                                    Err(e) => json!({ "ok": false, "error": e }),
                                }
                            }
                            "shelf.copy" => {
                                let id = pkt.payload.get("id").and_then(|v| v.as_str()).unwrap_or("");
                                match shelf_mgr.copy_to_clipboard(id) {
                                    Ok(msg_txt) => json!({ "ok": true, "message": msg_txt }),
                                    Err(e) => json!({ "ok": false, "error": e }),
                                }
                            }
                            "shelf.cut" => {
                                let id = pkt.payload.get("id").and_then(|v| v.as_str()).unwrap_or("");
                                match shelf_mgr.cut_to_clipboard(id) {
                                    Ok((msg_txt, removed)) => json!({
                                        "ok": true,
                                        "message": msg_txt,
                                        "cut": !removed,
                                        "items": shelf_mgr.list()
                                    }),
                                    Err(e) => json!({ "ok": false, "error": e }),
                                }
                            }
                            "shelf.rename" => {
                                let id = pkt.payload.get("id").and_then(|v| v.as_str()).unwrap_or("");
                                let name = pkt.payload.get("name").and_then(|v| v.as_str()).unwrap_or("");
                                match shelf_mgr.rename_item(id, name) {
                                    Ok(item) => json!({
                                        "ok": true,
                                        "item": item,
                                        "items": shelf_mgr.list()
                                    }),
                                    Err(e) => json!({ "ok": false, "error": e }),
                                }
                            }
                            "shelf.open" => {
                                let id = pkt.payload.get("id").and_then(|v| v.as_str()).unwrap_or("");
                                match shelf_mgr.open_item(id) {
                                    Ok(()) => json!({ "ok": true }),
                                    Err(e) => json!({ "ok": false, "error": e }),
                                }
                            }
                            "shelf.reveal" => {
                                let id = pkt.payload.get("id").and_then(|v| v.as_str()).unwrap_or("");
                                match shelf_mgr.reveal_item(id) {
                                    Ok(()) => json!({ "ok": true }),
                                    Err(e) => json!({ "ok": false, "error": e }),
                                }
                            }
                            "shelf.remove" => {
                                let id = pkt.payload.get("id").and_then(|v| v.as_str()).unwrap_or("");
                                match shelf_mgr.remove_item(id) {
                                    Ok(()) => json!({ "ok": true, "items": shelf_mgr.list() }),
                                    Err(e) => json!({ "ok": false, "error": e }),
                                }
                            }
                            "shelf.clear" => {
                                match shelf_mgr.clear() {
                                    Ok(()) => json!({ "ok": true, "items": [] }),
                                    Err(e) => json!({ "ok": false, "error": e }),
                                }
                            }
                            "explorer.reveal" => {
                                let p = pkt.payload.get("path").and_then(|v| v.as_str()).unwrap_or("");
                                if !p.is_empty() {
                                    system_ext::reveal_in_explorer(Path::new(p));
                                }
                                json!({ "ok": true })
                            }
                            "explorer.openWidgetsDir" => {
                                system_ext::open_folder_in_explorer(&engine.root_dir.join("widgets"));
                                json!({ "ok": true })
                            }
                            "desktop.toggleIcons" => {
                                let hidden = desktop_guard.toggle_icons();
                                json!({ "iconsHidden": hidden })
                            }
                            "desktop.setSurface" => {
                                let mode = pkt
                                    .payload
                                    .get("mode")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("cutout")
                                    .to_string();
                                if let Ok(mut cfg) = app_config.lock() {
                                    cfg.desktop_mode = mode.clone();
                                    let _ = cfg.save(&engine.root_dir);
                                }
                                if mode != "cutout" {
                                    win32_host::apply_window_regions(
                                        native_win.hwnd,
                                        &[],
                                        geom.scale_factor,
                                        true,
                                    );
                                }
                                let script = format!(
                                    "window.__deskDispatch && window.__deskDispatch('surface', {{\"mode\": \"{}\"}});",
                                    mode
                                );
                                let _ = webview.evaluate_script(&script);
                                json!({ "mode": mode })
                            }
                            "desktop.quit" => {
                                let _ = desktop_guard.show_icons();
                                PostQuitMessage(0);
                                json!({ "ok": true })
                            }
                            "storage.get" => {
                                let data = engine.storage_get(&widget_id);
                                json!({ "data": data })
                            }
                            "storage.set" => {
                                let data = pkt.payload.get("data").cloned().unwrap_or_else(|| json!({}));
                                match engine.storage_set(&widget_id, data) {
                                    Ok(()) => json!({ "ok": true }),
                                    Err(e) => json!({ "ok": false, "error": e }),
                                }
                            }
                            "shell.open" => {
                                let target = pkt
                                    .payload
                                    .get("target")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                match engine.open_target(&widget_id, target) {
                                    Ok(()) => json!({ "ok": true }),
                                    Err(e) => json!({ "ok": false, "error": e }),
                                }
                            }
                            "widgets.list" => {
                                json!({ "widgets": engine.scan_widgets() })
                            }
                            "widgets.reload" => {
                                let _ = webview.evaluate_script(
                                    "window.__deskDispatch && window.__deskDispatch('reload', {});",
                                );
                                json!({ "ok": true })
                            }
                            _ => json!({ "ok": false, "error": "Unknown action" }),
                        };

                        if let Some(rid) = req_id {
                            if let (Ok(rid_json), Ok(data_json)) =
                                (serde_json::to_string(&rid), serde_json::to_string(&response_data))
                            {
                                let script = format!(
                                    "window.__deskResolve && window.__deskResolve({rid_json}, {data_json});"
                                );
                                let _ = webview.evaluate_script(&script);
                            }
                        }
                    }
                }
            }
        }
    }

    drop(desktop_guard);
    unsafe {
        OleUninitialize();
    }
}
