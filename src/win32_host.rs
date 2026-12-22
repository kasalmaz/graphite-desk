use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::mem::size_of;
use std::num::NonZeroIsize;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Mutex;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmEnableBlurBehindWindow, DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_DONOTROUND, DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND,
    DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateEllipticRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, GetMonitorInfoW,
    MonitorFromPoint, MonitorFromWindow, RedrawWindow, SetWindowRgn, HBRUSH, HGDIOBJ, HRGN,
    MONITORINFO, MONITOR_DEFAULTTOPRIMARY, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE,
    RDW_UPDATENOW, RGN_OR,
};
use windows::Win32::System::Diagnostics::Debug::{
    SetUnhandledExceptionFilter, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, EnumWindows, FindWindowExW, FindWindowW, GetClassNameW,
    GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, IsWindow, IsWindowVisible, IsZoomed,
    LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassExW, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, CS_HREDRAW, CS_VREDRAW, GWL_EXSTYLE, GWLP_HWNDPARENT, HWND_BOTTOM, IDC_ARROW,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, WINDOWPOS, WM_ACTIVATE, WM_APP, WM_CLOSE, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND, WM_NCCALCSIZE, WM_SETFOCUS, WM_SETTINGCHANGE,
    WM_WINDOWPOSCHANGING, WNDCLASSEXW, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};
use wry::raw_window_handle::{
    HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
};

pub const WM_APP_WAKE: u32 = WM_APP + 1;
const WM_POWERBROADCAST: u32 = 0x0218;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;

static GLOBAL_LISTVIEW: AtomicIsize = AtomicIsize::new(0);
static SHOULD_RESTORE_ON_CRASH: AtomicBool = AtomicBool::new(false);
static GEOMETRY_DIRTY: AtomicBool = AtomicBool::new(false);
static RESUME_DIRTY: AtomicBool = AtomicBool::new(false);

pub fn enable_per_monitor_dpi() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn restore_global_icons() {
    let raw = GLOBAL_LISTVIEW.load(Ordering::SeqCst);
    if raw != 0 && SHOULD_RESTORE_ON_CRASH.load(Ordering::SeqCst) {
        let lv = HWND(raw as *mut c_void);
        unsafe {
            if IsWindow(lv).as_bool() {
                let _ = ShowWindow(lv, SW_SHOW);
            }
        }
    }
}

unsafe extern "system" fn unhandled_exception_filter(_info: *const EXCEPTION_POINTERS) -> i32 {
    restore_global_icons();
    EXCEPTION_CONTINUE_SEARCH
}

pub fn install_crash_restore_hooks() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_global_icons();
        prev(info);
    }));
    unsafe {
        SetUnhandledExceptionFilter(Some(unhandled_exception_filter));
    }
}

pub fn take_geometry_dirty() -> bool {
    GEOMETRY_DIRTY.swap(false, Ordering::SeqCst)
}

pub fn take_resume_dirty() -> bool {
    RESUME_DIRTY.swap(false, Ordering::SeqCst)
}

pub fn wait_for_desktop_shell(max_wait_ms: u64) {
    let steps = (max_wait_ms / 250).max(1);
    for _ in 0..steps {
        let handles = find_desktop_handles();
        if handles.progman.is_some() && handles.listview.is_some() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MonitorGeometry {
    pub mon_x: i32,
    pub mon_y: i32,
    pub mon_w: i32,
    pub mon_h: i32,
    pub inset_top: i32,
    pub inset_right: i32,
    pub inset_bottom: i32,
    pub inset_left: i32,
    pub dpi: u32,
    pub scale_factor: f64,
}

pub fn query_primary_geometry(hwnd: Option<HWND>) -> MonitorGeometry {
    unsafe {
        let hmon = match hwnd {
            Some(h) if !h.0.is_null() => MonitorFromWindow(h, MONITOR_DEFAULTTOPRIMARY),
            _ => MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY),
        };

        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };

        let (mon, work) = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            (mi.rcMonitor, mi.rcWork)
        } else {
            (
                RECT {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1080,
                },
                RECT {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1032,
                },
            )
        };

        let dpi = match hwnd {
            Some(h) if !h.0.is_null() => {
                let d = GetDpiForWindow(h);
                if d >= 72 { d } else { 96 }
            }
            _ => 96,
        };

        MonitorGeometry {
            mon_x: mon.left,
            mon_y: mon.top,
            mon_w: (mon.right - mon.left).max(640),
            mon_h: (mon.bottom - mon.top).max(480),
            inset_top: (work.top - mon.top).max(0),
            inset_right: (mon.right - work.right).max(0),
            inset_bottom: (mon.bottom - work.bottom).max(0),
            inset_left: (work.left - mon.left).max(0),
            dpi,
            scale_factor: (dpi as f64 / 96.0).max(1.0),
        }
    }
}

pub struct DesktopHandles {
    pub progman: Option<HWND>,
    pub defview: Option<HWND>,
    pub listview: Option<HWND>,
}

fn find_defview_in_workerw() -> Option<HWND> {
    struct SearchState {
        defview: Option<HWND>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = &mut *(lparam.0 as *mut SearchState);
        let mut buf = [0u16; 64];
        let len = GetClassNameW(hwnd, &mut buf);
        if len > 0 {
            let cls = String::from_utf16_lossy(&buf[..len as usize]);
            if cls == "WorkerW" {
                if let Ok(def) =
                    FindWindowExW(hwnd, HWND::default(), w!("SHELLDLL_DefView"), PCWSTR::null())
                {
                    if !def.is_invalid() && !def.0.is_null() {
                        state.defview = Some(def);
                        return BOOL(0);
                    }
                }
            }
        }
        BOOL(1)
    }

    let mut state = SearchState { defview: None };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut state as *mut _ as isize));
    }
    state.defview
}

pub fn find_desktop_handles() -> DesktopHandles {
    unsafe {
        let progman = FindWindowW(w!("Progman"), PCWSTR::null())
            .ok()
            .filter(|h| !h.is_invalid() && !h.0.is_null());

        let mut defview = None;
        if let Some(pm) = progman {
            defview = FindWindowExW(pm, HWND::default(), w!("SHELLDLL_DefView"), PCWSTR::null())
                .ok()
                .filter(|h| !h.is_invalid() && !h.0.is_null());
        }
        if defview.is_none() {
            defview = find_defview_in_workerw();
        }

        let listview = defview.and_then(|dv| {
            FindWindowExW(dv, HWND::default(), w!("SysListView32"), PCWSTR::null())
                .ok()
                .filter(|h| !h.is_invalid() && !h.0.is_null())
        });

        DesktopHandles {
            progman,
            defview,
            listview,
        }
    }
}

pub fn force_restore_desktop_icons() -> bool {
    let handles = find_desktop_handles();
    if let Some(lv) = handles.listview {
        unsafe {
            let _ = ShowWindow(lv, SW_SHOW);
            let _ = RedrawWindow(
                lv,
                None,
                HRGN::default(),
                RDW_INVALIDATE | RDW_ERASE | RDW_UPDATENOW,
            );
            if let Some(dv) = handles.defview {
                let _ = RedrawWindow(
                    dv,
                    None,
                    HRGN::default(),
                    RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
                );
            }
        }
        return true;
    }
    false
}

pub fn close_existing_instance() {
    unsafe {
        if let Ok(hwnd) = FindWindowW(w!("GraphiteDeskHostWindow"), PCWSTR::null()) {
            if !hwnd.is_invalid() && !hwnd.0.is_null() {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                for _ in 0..10 {
                    std::thread::sleep(std::time::Duration::from_millis(60));
                    if !IsWindow(hwnd).as_bool() {
                        break;
                    }
                }
            }
        }
    }
}

struct DesktopGuardInner {
    defview: Option<HWND>,
    listview: Option<HWND>,
    was_visible: bool,
}

pub struct DesktopGuard {
    inner: Mutex<DesktopGuardInner>,
    hidden_by_us: AtomicBool,
}

unsafe impl Send for DesktopGuard {}
unsafe impl Sync for DesktopGuard {}

impl DesktopGuard {
    pub fn new() -> Self {
        let handles = find_desktop_handles();
        let was_visible = handles
            .listview
            .map(|lv| unsafe { IsWindowVisible(lv).as_bool() })
            .unwrap_or(false);

        if let Some(lv) = handles.listview {
            GLOBAL_LISTVIEW.store(lv.0 as isize, Ordering::SeqCst);
            SHOULD_RESTORE_ON_CRASH.store(was_visible, Ordering::SeqCst);
        }

        Self {
            inner: Mutex::new(DesktopGuardInner {
                defview: handles.defview,
                listview: handles.listview,
                was_visible,
            }),
            hidden_by_us: AtomicBool::new(false),
        }
    }

    fn apply_show_state(lv: HWND, dv: Option<HWND>, show: bool) {
        unsafe {
            let _ = ShowWindow(lv, if show { SW_SHOW } else { SW_HIDE });
            let _ = RedrawWindow(
                lv,
                None,
                HRGN::default(),
                RDW_INVALIDATE | RDW_ERASE | RDW_UPDATENOW,
            );
            if let Some(d) = dv {
                let _ = RedrawWindow(
                    d,
                    None,
                    HRGN::default(),
                    RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
                );
            }
        }
    }

    pub fn ensure_synced(&self, should_hide: bool) {
        let Ok(mut g) = self.inner.lock() else { return };
        let valid = g
            .listview
            .map(|lv| unsafe { IsWindow(lv).as_bool() })
            .unwrap_or(false);

        if !valid {
            let handles = find_desktop_handles();
            if let Some(lv) = handles.listview {
                let vis = unsafe { IsWindowVisible(lv).as_bool() };
                g.defview = handles.defview;
                g.listview = Some(lv);
                if !g.was_visible {
                    g.was_visible = vis;
                }
                GLOBAL_LISTVIEW.store(lv.0 as isize, Ordering::SeqCst);
                SHOULD_RESTORE_ON_CRASH.store(g.was_visible, Ordering::SeqCst);
            }
        }

        if let Some(lv) = g.listview {
            let is_vis = unsafe { IsWindowVisible(lv).as_bool() };
            if should_hide && is_vis {
                Self::apply_show_state(lv, g.defview, false);
                self.hidden_by_us.store(true, Ordering::SeqCst);
            } else if !should_hide && !is_vis && self.hidden_by_us.load(Ordering::SeqCst) {
                Self::apply_show_state(lv, g.defview, true);
                self.hidden_by_us.store(false, Ordering::SeqCst);
            }
        }
    }

    pub fn hide_icons(&self) -> bool {
        self.ensure_synced(true);
        let Ok(g) = self.inner.lock() else { return false };
        if let Some(lv) = g.listview {
            Self::apply_show_state(lv, g.defview, false);
            self.hidden_by_us.store(true, Ordering::SeqCst);
            return true;
        }
        false
    }

    pub fn show_icons(&self) -> bool {
        let Ok(g) = self.inner.lock() else { return false };
        if let Some(lv) = g.listview {
            Self::apply_show_state(lv, g.defview, true);
            self.hidden_by_us.store(false, Ordering::SeqCst);
            return true;
        }
        false
    }

    pub fn is_icons_hidden(&self) -> bool {
        if let Ok(g) = self.inner.lock() {
            if let Some(lv) = g.listview {
                return unsafe { !IsWindowVisible(lv).as_bool() };
            }
        }
        self.hidden_by_us.load(Ordering::SeqCst)
    }

    pub fn toggle_icons(&self) -> bool {
        if self.is_icons_hidden() {
            self.show_icons();
        } else {
            self.hide_icons();
        }
        self.is_icons_hidden()
    }
}

impl Drop for DesktopGuard {
    fn drop(&mut self) {
        let was_visible = self.inner.lock().map(|g| g.was_visible).unwrap_or(false);
        if was_visible {
            let _ = self.show_icons();
        }
        SHOULD_RESTORE_ON_CRASH.store(false, Ordering::SeqCst);
    }
}

pub struct NativeWindow {
    pub hwnd: HWND,
    hinstance: isize,
}

unsafe impl Send for NativeWindow {}
unsafe impl Sync for NativeWindow {}

impl NativeWindow {
    pub fn create(geom: &MonitorGeometry) -> Result<Self, String> {
        unsafe {
            let hmod = GetModuleHandleW(PCWSTR::null()).map_err(|e| e.to_string())?;
            let class_name = w!("GraphiteDeskHostWindow");

            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(host_wnd_proc),
                hInstance: hmod.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hbrBackground: HBRUSH::default(),
                lpszClassName: class_name,
                ..Default::default()
            };

            RegisterClassExW(&wc);

            let style = WS_POPUP | WS_VISIBLE | WS_CLIPCHILDREN | WS_CLIPSIBLINGS;
            let ex_style = WS_EX_TOOLWINDOW;

            let hwnd = CreateWindowExW(
                ex_style,
                class_name,
                w!("Graphite Desk"),
                style,
                geom.mon_x,
                geom.mon_y,
                geom.mon_w,
                geom.mon_h,
                None,
                None,
                hmod,
                None,
            )
            .map_err(|e| format!("CreateWindowExW failed: {e}"))?;

            let corner_pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner_pref as *const _ as *const c_void,
                size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );
            enable_dwm_transparency(hwnd);

            let handles = find_desktop_handles();
            if let Some(pm) = handles.progman {
                SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, pm.0 as isize);
            } else {
                let cur_ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, cur_ex | WS_EX_TOOLWINDOW.0 as isize);
            }

            let _ = SetWindowPos(
                hwnd,
                HWND_BOTTOM,
                geom.mon_x,
                geom.mon_y,
                geom.mon_w,
                geom.mon_h,
                SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );

            Ok(Self {
                hwnd,
                hinstance: hmod.0 as isize,
            })
        }
    }

    pub fn wake(&self) {
        unsafe {
            let _ = PostMessageW(self.hwnd, WM_APP_WAKE, WPARAM(0), LPARAM(0));
        }
    }

    pub fn reposition(&self, geom: &MonitorGeometry) {
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_BOTTOM,
                geom.mon_x,
                geom.mon_y,
                geom.mon_w,
                geom.mon_h,
                SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    pub fn reattach_desktop(&self, geom: &MonitorGeometry) {
        unsafe {
            let handles = find_desktop_handles();
            if let Some(pm) = handles.progman {
                SetWindowLongPtrW(self.hwnd, GWLP_HWNDPARENT, pm.0 as isize);
            }
            enable_dwm_transparency(self.hwnd);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            self.reposition(geom);
            let _ = RedrawWindow(
                self.hwnd,
                None,
                HRGN::default(),
                RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN | RDW_UPDATENOW,
            );
        }
    }
}

impl HasWindowHandle for NativeWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let raw_hwnd = NonZeroIsize::new(self.hwnd.0 as isize).ok_or(HandleError::Unavailable)?;
        let mut handle = Win32WindowHandle::new(raw_hwnd);
        handle.hinstance = NonZeroIsize::new(self.hinstance);
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(handle)) })
    }
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_NCCALCSIZE => {
            if w_param.0 != 0 {
                return LRESULT(0);
            }
        }
        WM_WINDOWPOSCHANGING => {
            let wp = l_param.0 as *mut WINDOWPOS;
            if !wp.is_null() {
                (*wp).flags &= !SWP_NOZORDER;
                (*wp).flags |= SWP_NOACTIVATE;
                (*wp).hwndInsertAfter = HWND_BOTTOM;
            }
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE => {
            GEOMETRY_DIRTY.store(true, Ordering::SeqCst);
            let _ = PostMessageW(hwnd, WM_APP_WAKE, WPARAM(0), LPARAM(0));
        }
        WM_POWERBROADCAST => {
            if w_param.0 == PBT_APMRESUMESUSPEND || w_param.0 == PBT_APMRESUMEAUTOMATIC {
                RESUME_DIRTY.store(true, Ordering::SeqCst);
                GEOMETRY_DIRTY.store(true, Ordering::SeqCst);
                let _ = PostMessageW(hwnd, WM_APP_WAKE, WPARAM(0), LPARAM(0));
            }
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        _ => {}
    }

    let res = DefWindowProcW(hwnd, msg, w_param, l_param);

    if msg == WM_ACTIVATE || msg == WM_SETFOCUS {
        let _ = SetWindowPos(
            hwnd,
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }

    res
}

#[derive(Debug, Clone, Deserialize)]
pub struct RegionShape {
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default)]
    pub r: f64,
}

fn build_combined_rgn(shapes: &[RegionShape], scale: f64) -> Option<HRGN> {
    unsafe {
        let total = CreateRectRgn(0, 0, 0, 0);
        if total.0.is_null() {
            return None;
        }

        let mut added = 0usize;
        for s in shapes {
            if s.w <= 1.0 || s.h <= 1.0 {
                continue;
            }
            let left = (s.x * scale).round() as i32;
            let top = (s.y * scale).round() as i32;
            let right = ((s.x + s.w) * scale).round() as i32;
            let bottom = ((s.y + s.h) * scale).round() as i32;

            let part = if s.kind == "ellipse" {
                CreateEllipticRgn(left, top, right, bottom)
            } else {
                let d = (s.r.max(0.0) * 2.0 * scale).round() as i32;
                CreateRoundRectRgn(left, top, right, bottom, d, d)
            };

            if !part.0.is_null() {
                CombineRgn(total, total, part, RGN_OR);
                let _ = DeleteObject(HGDIOBJ(part.0));
                added += 1;
            }
        }

        if added == 0 {
            let _ = DeleteObject(HGDIOBJ(total.0));
            return None;
        }
        Some(total)
    }
}

pub fn enable_dwm_transparency(hwnd: HWND) {
    unsafe {
        let region = CreateRectRgn(0, 0, -1, -1);
        let bb = DWM_BLURBEHIND {
            dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
            fEnable: BOOL(1),
            hRgnBlur: region,
            fTransitionOnMaximized: BOOL(0),
        };
        let _ = DwmEnableBlurBehindWindow(hwnd, &bb);
        if !region.0.is_null() {
            let _ = DeleteObject(HGDIOBJ(region.0));
        }
    }
}

pub fn apply_window_regions(hwnd: HWND, shapes: &[RegionShape], scale: f64, full_screen: bool) {
    unsafe {
        if full_screen {
            let _ = SetWindowRgn(hwnd, HRGN::default(), true);
            enable_dwm_transparency(hwnd);
        } else if let Some(rgn) = build_combined_rgn(shapes, scale) {
            if SetWindowRgn(hwnd, rgn, true) == 0 {
                let _ = DeleteObject(HGDIOBJ(rgn.0));
            }
        } else {
            // Если виджеты ещё загружаются, оставляем 1px регион, чтобы не моргал фон
            let tiny = CreateRectRgn(0, 0, 1, 1);
            if SetWindowRgn(hwnd, tiny, true) == 0 {
                let _ = DeleteObject(HGDIOBJ(tiny.0));
            }
        }

        let _ = RedrawWindow(
            hwnd,
            None,
            HRGN::default(),
            RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN | RDW_UPDATENOW,
        );
    }
}

pub fn is_desktop_occluded(our_hwnd: HWND, mon: &MonitorGeometry) -> bool {
    unsafe {
        if let Ok(state) = SHQueryUserNotificationState() {
            if state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE {
                return true;
            }
        }

        let fg = GetForegroundWindow();
        if fg.0.is_null() || fg == our_hwnd || !IsWindowVisible(fg).as_bool() {
            return false;
        }

        let ex_style = GetWindowLongPtrW(fg, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TRANSPARENT.0) != 0 {
            return false;
        }

        let mut buf = [0u16; 64];
        let len = GetClassNameW(fg, &mut buf);
        if len > 0 {
            let cls = String::from_utf16_lossy(&buf[..len as usize]);
            if matches!(
                cls.as_str(),
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "XamlExplorerHostIslandWindow"
                    | "MultitaskingViewFrame"
                    | "TaskSwitcherWnd"
                    | "TaskSwitcherOverlayWnd"
                    | "ForegroundStaging"
                    | "Windows.UI.Core.CoreWindow"
            ) {
                return false;
            }
        }

        let mut rect = RECT::default();
        if GetWindowRect(fg, &mut rect).is_ok() {
            let inter_l = rect.left.max(mon.mon_x);
            let inter_t = rect.top.max(mon.mon_y);
            let inter_r = rect.right.min(mon.mon_x + mon.mon_w);
            let inter_b = rect.bottom.min(mon.mon_y + mon.mon_h);
            let iw = (inter_r - inter_l).max(0) as i64;
            let ih = (inter_b - inter_t).max(0) as i64;
            let mon_area = (mon.mon_w as i64) * (mon.mon_h as i64);
            if mon_area > 0 {
                let coverage_pct = (iw * ih * 100) / mon_area;
                if coverage_pct >= 92 {
                    return true;
                }
                if IsZoomed(fg).as_bool() && coverage_pct >= 70 {
                    return true;
                }
            }
        }

        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_and_rgn_sanity() {
        let geom = query_primary_geometry(None);
        assert!(geom.mon_w >= 640);
        assert!(geom.mon_h >= 480);
        assert!(geom.scale_factor >= 1.0);

        let shapes = vec![
            RegionShape {
                kind: "roundrect".into(),
                x: 24.0,
                y: 24.0,
                w: 400.0,
                h: 110.0,
                r: 14.0,
            },
            RegionShape {
                kind: "ellipse".into(),
                x: 700.0,
                y: 200.0,
                w: 280.0,
                h: 280.0,
                r: 0.0,
            },
        ];
        let rgn = build_combined_rgn(&shapes, geom.scale_factor);
        assert!(rgn.is_some());
        if let Some(h) = rgn {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(h.0));
            }
        }
    }
}
