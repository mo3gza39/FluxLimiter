//! Taskbar dock — REBUILT FROM SCRATCH (2026-11-15).
//!
//! The previous implementation grew by accretion (child
//! window, then popup, then layered rendering, then dynamic
//! width, then a native tooltip, then a custom balloon) and
//! after the last round the dock stopped appearing on the
//! user's machine entirely. This rewrite keeps only what was
//! proven on real hardware and structures it defensively:
//!
//! * Windows 11 (registry build >= 22000): the dock
//!   follows TrafficMonitor's proven recipe exactly
//!   (dissected from its source, CWin11TaskbarDlg +
//!   CTaskBarDlg::OnInitDialog): a plain WS_POPUP window
//!   with WS_EX_TOOLWINDOW, SetParent'd to Shell_TrayWnd
//!   WITHOUT flipping the style to WS_CHILD, painted
//!   classically with GDI, positioned in parent coords
//!   at notify.left - width + 2. Two earlier attempts
//!   failed on the user's 25H2 machine: a topmost layered
//!   popup (verified geometrically, ULW Ok, even a fully
//!   opaque surface — never composited), and a true
//!   WS_CHILD of the tray (renders into the tray's own
//!   surface, under the XAML content bridge). The
//!   parented-but-still-POPUP window keeps its own DWM
//!   surface while following the tray — that hybrid is
//!   the whole trick.
//! * Windows 10 and earlier: a child of ReBarWindow32, with
//!   room made by shrinking MSTaskSwWClass (restored on
//!   hide/exit), painted classically.
//! * The width is DYNAMIC: the two speed lines are measured
//!   with GDI in the dock's own font and the window reserves
//!   exactly that much room, so at idle it hugs the tray.
//! * The hover balloon is a SEPARATE window class with its
//!   own trivial window procedure (the shared-proc design
//!   was a hazard: one class serving two windows with
//!   different create parameters). It is a layered,
//!   click-through popup showing today's / this month's
//!   usage after ~0.6 s of hovering.
//! * The whole dock thread runs under catch_unwind: a panic
//!   can never take the app down, and it leaves a line in
//!   dock.log instead of failing silently. The dock only
//!   reports `active` after it is verifiably on the bar, so
//!   any failure degrades to the floating egui strip.

use crate::StripAction;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{HWND, RECT};

pub struct DockShared {
    pub down: Mutex<String>,
    pub up: Mutex<String>,
    pub hover: Mutex<String>,
    pub visible: AtomicBool,
    pub active: AtomicBool,
    pub use_bits: AtomicBool,
    /// The app's light mode; the hover balloon follows it.
    pub light: AtomicBool,
    /// Strip text style (Settings): size 0 = small, 1 = medium,
    /// 2 = large; bold and italic flags. No colour options: the
    /// text stays black/white to match the taskbar theme.
    pub font_size: AtomicU8,
    pub font_bold: AtomicBool,
    pub font_italic: AtomicBool,
    /// Limiter queue pressure for the 6 px dot: 0 = none,
    /// 1 = packets are being held (amber), 2 = packets were
    /// just dropped (pulsing red-amber).
    pub pressure: AtomicU8,
    pub action: Arc<Mutex<Option<StripAction>>>,
}

impl DockShared {
    pub fn new(action: Arc<Mutex<Option<StripAction>>>) -> Self {
        Self {
            down: Mutex::new(String::new()),
            up: Mutex::new(String::new()),
            hover: Mutex::new(String::new()),
            visible: AtomicBool::new(true),
            active: AtomicBool::new(false),
            use_bits: AtomicBool::new(false),
            light: AtomicBool::new(false),
            font_size: AtomicU8::new(1),
            font_bold: AtomicBool::new(true),
            font_italic: AtomicBool::new(false),
            pressure: AtomicU8::new(0),
            action,
        }
    }

    fn set_action(&self, a: StripAction) {
        if let Ok(mut slot) = self.action.lock() {
            *slot = Some(a);
        }
    }
}

const MENU_OPEN: u32 = 1;
const MENU_BITS: u32 = 2;
const MENU_HIDE: u32 = 3;
const MENU_EXIT: u32 = 4;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Append one line to dock.log in the app's data directory.
fn log_line(msg: &str) {
    let dir = fluxlimiter::rules::user_data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("dock.log"))
    {
        use std::io::Write;
        let _ = writeln!(f, "[{secs}] {msg}");
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    None,
    Classical,
    Win11,
}

/// Runtime state; only ever touched on the dock thread.
/// Borrows are always short and never nested: read the
/// values, drop the borrow, then act.
struct DockRt {
    mode: Mode,
    parent: HWND,
    is_popup: bool,
    balloon: HWND,
    tasklist: HWND,
    tasklist_orig: Option<RECT>,
    tasklist_shrunk: bool,
    docked: bool,
    /// (notify_left, notify_width, tasklist_width, dock_width)
    last_sig: (i32, i32, i32, i32),
    verified_ticks: u32,
    logged_waiting: bool,
    /// GetTickCount64 when the mouse entered; 0 = not hovering.
    hover_since: u64,
    hover_shown: bool,
    /// Widest text width seen recently and when it was set: the
    /// dock grows at once but only shrinks after a few quiet
    /// seconds, so it does not jitter as the digits change.
    sticky_w: i32,
    sticky_at: u64,
    /// Font parameters the sticky width was measured with.
    sticky_key: i32,
}

impl DockRt {
    fn new() -> Self {
        Self {
            mode: Mode::None,
            parent: HWND::default(),
            is_popup: false,
            balloon: HWND::default(),
            tasklist: HWND::default(),
            tasklist_orig: None,
            tasklist_shrunk: false,
            docked: false,
            last_sig: (0, 0, 0, 0),
            verified_ticks: 0,
            logged_waiting: false,
            hover_since: 0,
            hover_shown: false,
            sticky_w: 0,
            sticky_at: 0,
            sticky_key: 0,
        }
    }
}

thread_local! {
    static RT: RefCell<DockRt> = RefCell::new(DockRt::new());
}

pub fn spawn(shared: Arc<DockShared>) {
    std::thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            run(shared);
        }));
        if result.is_err() {
            log_line("dock thread panicked; dock disabled for this session");
        }
    });
}

unsafe fn run(shared: Arc<DockShared>) {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DispatchMessageW, GetMessageW, LoadCursorW, RegisterClassExW,
        SetTimer, TranslateMessage, IDC_ARROW, MSG, WINDOW_EX_STYLE, WNDCLASSEXW, WS_POPUP,
        WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    };
    // (WS_EX_TOOLWINDOW is used for the dock window itself.)

    // Stash the shared state where the dock's window procedure
    // can reach it (the dock lives for the process lifetime).
    let state: &'static DockShared = &*Arc::into_raw(shared);
    let hinstance = GetModuleHandleW(None).unwrap_or_default();

    extern "system" fn dock_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe { dock_wnd_proc(hwnd, msg, wparam, lparam) }
    }
    extern "system" fn balloon_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }

    let dock_class = w!("FluxLimiterDock");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(dock_proc),
        hInstance: hinstance.into(),
        lpszClassName: dock_class,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        ..Default::default()
    };
    if RegisterClassExW(&wc) == 0 {
        log_line("RegisterClassExW (dock) failed");
        return;
    }
    let balloon_class = w!("FluxLimiterBalloon");
    let wc2 = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(balloon_proc),
        hInstance: hinstance.into(),
        lpszClassName: balloon_class,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        ..Default::default()
    };
    if RegisterClassExW(&wc2) == 0 {
        log_line("RegisterClassExW (balloon) failed");
        return;
    }

    // The dock: created hidden as a popup; the timer cycle
    // docks it (Win11: it stays a popup; classical: it is
    // reparented into the rebar on the first tick).
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0),
        dock_class,
        PCWSTR::null(),
        WS_POPUP,
        -100,
        -100,
        10,
        10,
        HWND::default(),
        None,
        hinstance,
        Some(state as *const DockShared as *const std::ffi::c_void),
    );
    let Ok(hwnd) = hwnd else {
        log_line("CreateWindowExW (dock) failed");
        return;
    };

    // The hover balloon: its own class and procedure, layered,
    // topmost, click-through, never activates. Created hidden;
    // shown only by the hover logic.
    let balloon = CreateWindowExW(
        WINDOW_EX_STYLE(
            WS_EX_LAYERED.0
                | WS_EX_TOOLWINDOW.0
                | WS_EX_NOACTIVATE.0
                | WS_EX_TRANSPARENT.0
                | WS_EX_TOPMOST.0,
        ),
        balloon_class,
        PCWSTR::null(),
        WS_POPUP,
        -100,
        -100,
        10,
        10,
        HWND::default(),
        None,
        hinstance,
        None,
    );
    match balloon {
        Ok(b) => RT.with(|rt| rt.borrow_mut().balloon = b),
        Err(_) => log_line("CreateWindowExW (balloon) failed; hover balloon unavailable"),
    }

    SetTimer(hwnd, 1, 500, None);
    log_line("dock thread started (rebuilt dock)");

    let mut msg = MSG::default();
    loop {
        let r = GetMessageW(&mut msg, HWND::default(), 0, 0);
        if r.0 <= 0 {
            break;
        }
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    state.active.store(false, Ordering::Relaxed);
    log_line("dock thread exiting");
}

unsafe fn shared_of(hwnd: HWND) -> Option<&'static DockShared> {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, GWLP_USERDATA};
    let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    if p == 0 {
        None
    } else {
        Some(&*(p as *const DockShared))
    }
}

/// Is the taskbar using the light theme? Read live from the
/// registry so the dock's colors adapt like the taskbar
/// itself: dark bar -> white text; light bar -> black text.
unsafe fn taskbar_light_theme() -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    for value_name in ["SystemUsesLightTheme", "AppsUseLightTheme"] {
        let subkey = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        let value = wide(value_name);
        let mut data: u32 = 0;
        let mut size = 4u32;
        let status = RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut std::ffi::c_void),
            Some(&mut size),
        );
        if status.0 == 0 {
            return data != 0;
        }
    }
    false
}

unsafe fn win_rect(hwnd: HWND) -> Option<RECT> {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
    let mut r = RECT::default();
    GetWindowRect(hwnd, &mut r).ok().map(|_| r)
}

/// Windows 11 or later, by the OS build number from the
/// registry (>= 22000) — the same way TrafficMonitor picks
/// its implementation by Windows version.
unsafe fn is_windows_11() -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let subkey = wide("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let value = wide("CurrentBuildNumber");
    let mut buf = [0u16; 32];
    let mut size = (buf.len() * 2) as u32;
    let status = RegGetValueW(
        HKEY_LOCAL_MACHINE,
        PCWSTR(subkey.as_ptr()),
        PCWSTR(value.as_ptr()),
        RRF_RT_REG_SZ,
        None,
        Some(buf.as_mut_ptr() as *mut std::ffi::c_void),
        Some(&mut size),
    );
    if status.0 != 0 {
        log_line("CurrentBuildNumber read failed; assuming Windows 11");
        return true;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let text = String::from_utf16_lossy(&buf[..len]);
    let build: u32 = text.trim().parse().unwrap_or(0);
    log_line(&format!("OS build {build}"));
    build >= 22000
}

unsafe fn find_child(parent: HWND, class: &str) -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::FindWindowExW;
    let cls = wide(class);
    FindWindowExW(parent, HWND::default(), windows::core::PCWSTR(cls.as_ptr()), None)
        .ok()
        .filter(|h| !h.0.is_null())
}

unsafe fn find_tray() -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    let cls = wide("Shell_TrayWnd");
    FindWindowW(windows::core::PCWSTR(cls.as_ptr()), None)
        .ok()
        .filter(|h| !h.0.is_null())
}

/// Strip font parameters for a bar of `bar_h` pixels from the
/// Settings: (negative pixel height, GDI weight, italic flag).
/// Size steps are 0.85x / 1x / 1.15x of the base height; the
/// largest still fits two lines (0.28 * 1.15 * 1.22 * 2 < 0.8).
fn strip_font_params(bar_h: i32, shared: &DockShared) -> (i32, i32, u32) {
    let k = match shared.font_size.load(Ordering::Relaxed) {
        0 => 0.85f32,
        2 => 1.15,
        _ => 1.0,
    };
    let h = -(((bar_h / 2) as f32 * 0.56 * k) as i32).max(8);
    let weight = if shared.font_bold.load(Ordering::Relaxed) { 700 } else { 400 };
    let italic = u32::from(shared.font_italic.load(Ordering::Relaxed));
    (h, weight, italic)
}

/// Pixel width of the widest of two text lines in the dock's
/// font (Segoe UI bold at the given height), measured with
/// GDI so the dock reserves exactly the room its text needs.
unsafe fn measure_lines(a: &str, b: &str, font_h: i32, weight: i32, italic: u32) -> i32 {
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        CreateFontW, DeleteObject, GetDC, GetTextExtentPoint32W, ReleaseDC, SelectObject,
    };
    let dc = GetDC(None);
    if dc.is_invalid() {
        return 0;
    }
    let face = wide("Segoe UI");
    let font = CreateFontW(
        font_h, 0, 0, 0, weight, italic, 0, 0, 0, 0, 0, 0, 0,
        windows::core::PCWSTR(face.as_ptr()),
    );
    let old = SelectObject(dc, font);
    let mut widest = 0;
    for text in [a, b] {
        let w = wide(text);
        let mut sz = SIZE::default();
        if GetTextExtentPoint32W(dc, &w[..w.len().saturating_sub(1)], &mut sz).as_bool() {
            widest = widest.max(sz.cx);
        }
    }
    let _ = SelectObject(dc, old);
    let _ = DeleteObject(font);
    let _ = ReleaseDC(None, dc);
    widest
}

/// Attempt the full docking once. Logs every step; false
/// keeps the caller retrying on later ticks (Explorer may
/// still be starting) without ever marking the dock active.
unsafe fn try_dock(hwnd: HWND) -> bool {
    let Some(tray) = find_tray() else {
        log_line("Shell_TrayWnd not found");
        return false;
    };
    let Some(tray_rect) = win_rect(tray) else {
        log_line("tray rect failed");
        return false;
    };
    let (bar_w, bar_h) = (tray_rect.right - tray_rect.left, tray_rect.bottom - tray_rect.top);
    if bar_w <= bar_h {
        log_line(&format!("vertical taskbar ({bar_w}x{bar_h}); not docking"));
        return false;
    }
    if find_child(tray, "TrayNotifyWnd").is_none() {
        log_line("TrayNotifyWnd not found");
        return false;
    }

    log_line(&format!(
        "tray rect: ({},{}) {}x{}",
        tray_rect.left, tray_rect.top, bar_w, bar_h
    ));
    {
        use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
        let cls = wide("Shell_SecondaryTrayWnd");
        if let Ok(sec) = FindWindowW(windows::core::PCWSTR(cls.as_ptr()), None) {
            if !sec.0.is_null() {
                if let Some(r) = win_rect(sec) {
                    log_line(&format!(
                        "secondary tray rect: ({},{}) {}x{}",
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top
                    ));
                }
            }
        }
    }
    let (mode, parent) = if is_windows_11() {
        (Mode::Win11, tray)
    } else {
        match find_child(tray, "ReBarWindow32") {
            Some(bar) => (Mode::Classical, bar),
            None => {
                log_line("classical taskbar but ReBarWindow32 not found");
                return false;
            }
        }
    };
    let is_popup = false;
    if mode == Mode::Win11 {
        // TrafficMonitor's recipe, in TM's order: first make
        // the window layered with a color key (its background
        // is painted with the key color, RGB(1,1,1), so only
        // the text remains visible — and layered windows
        // composite above the tray's XAML bridge instead of
        // being buried under it), then SetParent to the tray
        // leaving the style ALONE — it stays WS_POPUP.
        // Flipping it to WS_CHILD (tried in ea19b73) makes it
        // render into the tray's own surface, underneath the
        // bridge, and it never appears.
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetLayeredWindowAttributes, SetParent, SetWindowLongPtrW,
            GWL_EXSTYLE, LWA_COLORKEY, WS_EX_LAYERED,
        };
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_LAYERED.0 as isize);
        let key = windows::Win32::Foundation::COLORREF(0x0001_0101);
        match SetLayeredWindowAttributes(hwnd, key, 0, LWA_COLORKEY) {
            Ok(()) => log_line("win11: layered color-key set (RGB 1,1,1)"),
            Err(e) => log_line(&format!("win11: SetLayeredWindowAttributes failed: {e}")),
        }
        match SetParent(hwnd, parent) {
            Ok(prev) => log_line(&format!(
                "win11: SetParent to Shell_TrayWnd ok (prev parent null={})",
                prev.0.is_null()
            )),
            Err(e) => {
                log_line(&format!("win11: SetParent failed: {e}"));
                return false;
            }
        }
    } else {
        // Classical (Win10-): a true child of the rebar,
        // with the style flipped to WS_CHILD.
        use windows::Win32::UI::WindowsAndMessaging::SetParent;
        if SetParent(hwnd, parent).is_err() {
            log_line("SetParent failed");
            return false;
        }
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetWindowLongPtrW, GWL_STYLE, WS_CHILD, WS_POPUP,
        };
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let child_style = (style & !(WS_POPUP.0 as isize)) | WS_CHILD.0 as isize;
        SetWindowLongPtrW(hwnd, GWL_STYLE, child_style);
    }

    let mut tasklist = HWND::default();
    if mode == Mode::Classical {
        tasklist = find_child(parent, "MSTaskSwWClass")
            .or_else(|| find_child(parent, "MSTaskListWClass"))
            .unwrap_or_default();
        if tasklist.0.is_null() {
            log_line("classical taskbar but no task-list window found");
            return false;
        }
    }
    RT.with(|rt| {
        let mut rt = rt.borrow_mut();
        rt.mode = mode;
        rt.parent = parent;
        rt.is_popup = is_popup;
        rt.tasklist = tasklist;
        rt.docked = true;
        rt.last_sig = (0, 0, 0, 0);
        rt.verified_ticks = 0;
    });
    log_line(&format!(
        "docked: mode={} bar={bar_w}x{bar_h}",
        if mode == Mode::Classical { "classical" } else { "win11" }
    ));
    position(hwnd, true);
    if let Some(r) = win_rect(hwnd) {
        log_line(&format!(
            "dock rect after positioning: ({},{}) {}x{}",
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top
        ));
    }
    true
}

/// (Re)position the dock. `force` repositions even when the
/// tray signature looks unchanged. The width is dynamic: it
/// fits the current speed text (measured, plus padding), so
/// the dock hugs the tray at idle and widens on its own when
/// the numbers grow.
unsafe fn position(hwnd: HWND, force: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{MoveWindow, ShowWindow, SW_SHOW};
    let Some(tray) = find_tray() else { return };
    let Some(tray_rect) = win_rect(tray) else { return };
    let Some(notify) = find_child(tray, "TrayNotifyWnd") else {
        return;
    };
    let Some(notify_rect) = win_rect(notify) else {
        return;
    };
    let bar_h = tray_rect.bottom - tray_rect.top;

    let (down_s, up_s) = shared_of(hwnd)
        .map(|s| {
            (
                s.down.lock().map(|v| v.clone()).unwrap_or_default(),
                s.up.lock().map(|v| v.clone()).unwrap_or_default(),
            )
        })
        .unwrap_or_default();
    let (font_h, weight, italic) = match shared_of(hwnd) {
        Some(s) => strip_font_params(bar_h, s),
        None => (-((bar_h / 2) as f32 * 0.56) as i32, 700, 0),
    };
    let measured = measure_lines(
        &format!("\u{2193} {down_s}"),
        &format!("\u{2191} {up_s}"),
        font_h,
        weight,
        italic,
    );
    let text_w = {
        let now = windows::Win32::System::SystemInformation::GetTickCount64();
        RT.with(|rt| {
            let mut rt = rt.borrow_mut();
            let key = font_h * 8 + weight / 100 + italic as i32;
            if key != rt.sticky_key
                || measured >= rt.sticky_w
                || now.saturating_sub(rt.sticky_at) > 6000
            {
                rt.sticky_key = key;
                rt.sticky_w = measured;
                rt.sticky_at = now;
            }
            rt.sticky_w
        })
    };
    // Room for the pressure dot when it is showing.
    let dot_pad = shared_of(hwnd)
        .map(|s| if s.pressure.load(Ordering::Relaxed) > 0 { 8 } else { 0 })
        .unwrap_or(0);
    // Italic glyphs lean past their advance width; give them room.
    let italic_pad = if italic != 0 { font_h.abs() / 4 } else { 0 };
    let width = (text_w + 12 + dot_pad + italic_pad).clamp(56, 220);

    let (mode, is_popup, tasklist) = RT.with(|rt| {
        let rt = rt.borrow();
        (rt.mode, rt.is_popup, rt.tasklist)
    });
    let tasklist_w = if mode == Mode::Classical {
        win_rect(tasklist).map(|r| r.right - r.left).unwrap_or(0)
    } else {
        0
    };
    let sig = (notify_rect.left, notify_rect.right - notify_rect.left, tasklist_w, width);
    let need = RT.with(|rt| {
        let rt = rt.borrow();
        force || rt.last_sig != sig || !rt.docked
    });
    if !need {
        let _ = ShowWindow(hwnd, SW_SHOW);
        return;
    }

    // GA_PARENT, not GetParent: for a WS_POPUP window that
    // was SetParent'd (the TrafficMonitor recipe), GetParent
    // returns the OWNER (usually null), not the tree parent.
    // Using GetParent here made position() bail out silently
    // and the watchdog below re-dock forever.
    let parent = windows::Win32::UI::WindowsAndMessaging::GetAncestor(
        hwnd,
        windows::Win32::UI::WindowsAndMessaging::GA_PARENT,
    );
    let parent_rect = if is_popup {
        RECT::default()
    } else {
        match win_rect(parent) {
            Some(r) => r,
            None => return,
        }
    };
    let (x, y, height) = RT.with(|rt| {
        let mut rt = rt.borrow_mut();
        match rt.mode {
            Mode::Classical => {
                let Some(min_rect) = win_rect(rt.tasklist) else {
                    return (0, 0, 0);
                };
                let left_space = min_rect.left - parent_rect.left;
                let top_space = min_rect.top - parent_rect.top;
                let (min_w, min_h) = if rt.tasklist_shrunk {
                    rt.tasklist_orig
                        .map(|o| (o.right - o.left, o.bottom - o.top))
                        .unwrap_or((min_rect.right - min_rect.left, min_rect.bottom - min_rect.top))
                } else {
                    (min_rect.right - min_rect.left, min_rect.bottom - min_rect.top)
                };
                if rt.tasklist_orig.is_none() {
                    rt.tasklist_orig = Some(RECT {
                        left: left_space,
                        top: top_space,
                        right: left_space + min_w,
                        bottom: top_space + min_h,
                    });
                }
                if rt.tasklist_shrunk && min_rect.right - min_rect.left >= min_w {
                    rt.tasklist_shrunk = false;
                }
                if !rt.tasklist_shrunk {
                    let _ = MoveWindow(
                        rt.tasklist,
                        left_space,
                        top_space,
                        (min_w - width).max(0),
                        min_h,
                        true,
                    );
                    rt.tasklist_shrunk = true;
                }
                (left_space + min_w - width + 2, 0, parent_rect.bottom - parent_rect.top)
            }
            _ => {
                // Windows 11: next to the notification area,
                // vertically centered on the Start button.
                let start_h = find_child(tray, "Start")
                    .and_then(|h| win_rect(h))
                    .map(|r| r.bottom - r.top)
                    .unwrap_or(bar_h);
                let h = start_h;
                if rt.is_popup {
                    let x = notify_rect.left - width + 2;
                    let y = tray_rect.top + (start_h - h) / 2 + (bar_h - start_h);
                    (x, y, h)
                } else {
                    let x = (notify_rect.left - parent_rect.left) - width + 2;
                    let y = (start_h - h) / 2 + (bar_h - start_h);
                    (x, y, h)
                }
            }
        }
    });
    if height == 0 {
        return;
    }
    if is_popup {
        use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE};
        let _ = SetWindowPos(
            hwnd,
            HWND(-1 as isize as *mut std::ffi::c_void),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE,
        );
    } else {
        let _ = MoveWindow(hwnd, x, y, width, height, true);
    }
    let _ = ShowWindow(hwnd, SW_SHOW);
    RT.with(|rt| {
        rt.borrow_mut().last_sig = sig;
    });
}

/// Restore the task list's original size (classical mode).
unsafe fn restore_tasklist() {
    use windows::Win32::UI::WindowsAndMessaging::MoveWindow;
    RT.with(|rt| {
        let mut rt = rt.borrow_mut();
        if rt.mode == Mode::Classical && rt.tasklist_shrunk {
            if let Some(o) = rt.tasklist_orig {
                let _ = MoveWindow(
                    rt.tasklist,
                    o.left,
                    o.top,
                    o.right - o.left,
                    o.bottom - o.top,
                    true,
                );
            }
            rt.tasklist_shrunk = false;
        }
    });
}

unsafe fn hide_balloon() {
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
    let b = RT.with(|rt| rt.borrow().balloon);
    if !b.0.is_null() {
        let _ = ShowWindow(b, SW_HIDE);
    }
    RT.with(|rt| {
        let mut rt = rt.borrow_mut();
        rt.hover_shown = false;
        rt.hover_since = 0;
    });
}

/// Per-tick maintenance: dock if needed, follow tray changes,
/// and only mark `active` once the window is verifiably on
/// the taskbar (visible + intersecting it).
unsafe fn adjust(hwnd: HWND, shared: &DockShared) {
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, IsWindowVisible, ShowWindow, SW_HIDE,
    };
    if !shared.visible.load(Ordering::Relaxed) {
        if shared.active.swap(false, Ordering::Relaxed) {
            log_line("dock deactivated: strip toggled off");
            restore_tasklist();
            RT.with(|rt| rt.borrow_mut().docked = false);
        }
        hide_balloon();
        let _ = ShowWindow(hwnd, SW_HIDE);
        return;
    }
    let docked = RT.with(|rt| rt.borrow().docked);
    if !docked {
        try_dock(hwnd);
        return;
    }
    let is_popup = RT.with(|rt| rt.borrow().is_popup);
    if is_popup {
        match find_tray() {
            None => {
                RT.with(|rt| {
                    let mut rt = rt.borrow_mut();
                    rt.docked = false;
                    rt.mode = Mode::None;
                    rt.is_popup = false;
                });
                shared.active.store(false, Ordering::Relaxed);
                hide_balloon();
                log_line("tray lost (Explorer restart?); will re-dock");
                return;
            }
            Some(t) if !IsWindowVisible(t).as_bool() => {
                let _ = ShowWindow(hwnd, SW_HIDE);
                shared.active.store(false, Ordering::Relaxed);
                hide_balloon();
                return;
            }
            _ => {}
        }
    } else {
        use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GA_PARENT};
        let parent_ok = RT.with(|rt| {
            let rt = rt.borrow();
            GetAncestor(hwnd, GA_PARENT) == rt.parent
        });
        if !parent_ok {
            restore_tasklist();
            RT.with(|rt| {
                let mut rt = rt.borrow_mut();
                rt.docked = false;
                rt.mode = Mode::None;
            });
            shared.active.store(false, Ordering::Relaxed);
            hide_balloon();
            log_line("parent lost (Explorer restart?); will re-dock");
            return;
        }
    }
    position(hwnd, false);
    if is_popup {
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        };
        let _ = SetWindowPos(
            hwnd,
            HWND(-1 as isize as *mut std::ffi::c_void),
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
        );
    } else if RT.with(|rt| rt.borrow().mode) == Mode::Classical {
        let _ = BringWindowToTop(hwnd);
    }

    // Verification gate: believe "active" only when the
    // window really is on the bar.
    let on_bar = (|| {
        let mine = win_rect(hwnd)?;
        let tray = find_tray()?;
        let t = win_rect(tray)?;
        let intersects = mine.left < t.right
            && mine.right > t.left
            && mine.top < t.bottom
            && mine.bottom > t.top
            && mine.right - mine.left >= 50;
        Some(intersects && IsWindowVisible(hwnd).as_bool())
    })()
    .unwrap_or(false);
    RT.with(|rt| {
        let mut rt = rt.borrow_mut();
        if on_bar {
            rt.verified_ticks = rt.verified_ticks.saturating_add(1);
            if rt.verified_ticks >= 2 && !shared.active.load(Ordering::Relaxed) {
                shared.active.store(true, Ordering::Relaxed);
                log_line("dock verified visible on the taskbar");
            }
        } else {
            rt.verified_ticks = 0;
            if !rt.logged_waiting {
                rt.logged_waiting = true;
                log_line("docked but not yet visible on the taskbar");
            }
            if shared.active.load(Ordering::Relaxed) {
                shared.active.store(false, Ordering::Relaxed);
            }
        }
    });
}

unsafe fn paint(hwnd: HWND) {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, FillRect, SelectObject,
        SetBkMode, SetTextColor, TextOutW, PAINTSTRUCT, TRANSPARENT,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let Some(shared) = shared_of(hwnd) else { return };
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    if hdc.is_invalid() {
        return;
    }
    let mut rect = RECT::default();
    let _ = GetClientRect(hwnd, &mut rect);
    let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
    // In Win11 (TrafficMonitor) mode the background is the
    // color key RGB(1,1,1): the layered window keys it out,
    // so the bar shows through and only the text remains.
    // The classical mode paints a solid theme-matched color.
    let light = taskbar_light_theme();
    let win11_mode = RT.with(|rt| rt.borrow().mode) == Mode::Win11;
    let (bg, fg) = if win11_mode {
        (
            COLORREF(0x0001_0101),
            if light { COLORREF(0x00141414) } else { COLORREF(0x00FFFFFF) },
        )
    } else if light {
        (COLORREF(0x00F2F2F2), COLORREF(0x00141414))
    } else {
        (COLORREF(0x001F1F1F), COLORREF(0x00FFFFFF))
    };
    let brush = CreateSolidBrush(bg);
    let _ = FillRect(hdc, &rect, brush);
    let _ = DeleteObject(brush);

    let down = shared.down.lock().map(|s| s.clone()).unwrap_or_default();
    let up = shared.up.lock().map(|s| s.clone()).unwrap_or_default();
    let (font_h, weight, italic) = strip_font_params(height, shared);
    let face = wide("Segoe UI");
    let font = CreateFontW(
        font_h, 0, 0, 0, weight, italic, 0, 0, 0, 0, 0, 0, 0,
        windows::core::PCWSTR(face.as_ptr()),
    );
    let old_font = SelectObject(hdc, font);
    let _ = SetBkMode(hdc, TRANSPARENT);
    // Tight line spacing: the two lines form one block
    // centered in the bar (splitting the height in half
    // spread them uncomfortably far apart).
    let fh = -font_h;
    let step = (fh as f32 * 1.22) as i32;
    let block_top = (height - step * 2) / 2;
    let ty = |slot: i32| block_top + slot * step + (step - fh) / 2;
    // Pressure dot (6 px) at the left edge; the text shifts right.
    let pressure = shared.pressure.load(Ordering::Relaxed);
    let text_x: i32 = if pressure > 0 { 14 } else { 6 };
    if pressure > 0 {
        let pulse = (windows::Win32::System::SystemInformation::GetTickCount64() / 500) % 2 == 0;
        let dot_col = if pressure >= 2 && pulse {
            COLORREF(0x0071_71F8) // red-amber, BGR
        } else {
            COLORREF(0x000B_9EF5) // amber, BGR
        };
        let dot_brush = CreateSolidBrush(dot_col);
        let dot_rect = RECT {
            left: 4,
            top: height / 2 - 3,
            right: 10,
            bottom: height / 2 + 3,
        };
        let _ = FillRect(hdc, &dot_rect, dot_brush);
        let _ = DeleteObject(dot_brush);
    }
    let line = |text: &str, y: i32| {
        let wtext = wide(text);
        let _ = SetTextColor(hdc, fg);
        let _ = TextOutW(hdc, text_x, y, &wtext[..wtext.len().saturating_sub(1)]);
    };
    line(&format!("\u{2193} {down}"), ty(1));
    line(&format!("\u{2191} {up}"), ty(0));
    let _ = SelectObject(hdc, old_font);
    let _ = DeleteObject(font);
    let _ = EndPaint(hwnd, &ps);
    let _ = width;
}

/// Windows 11 rendering: the dock is a per-pixel-alpha
/// layered window, so only the text glyphs are drawn — no
/// background at all, and the real taskbar (dark, light, or
/// translucent acrylic) shows through around the letters.
unsafe fn render_layered(hwnd: HWND) {
    use windows::Win32::Foundation::{COLORREF, POINT, SIZE};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, GetDC,
        ReleaseDC, SelectObject, SetBkMode, SetTextColor, TextOutW, BITMAPINFO, BITMAPINFOHEADER,
        BI_RGB, BLENDFUNCTION, AC_SRC_ALPHA, AC_SRC_OVER, DIB_RGB_COLORS, TRANSPARENT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};
    let Some(shared) = shared_of(hwnd) else { return };
    let Some(rect) = win_rect(hwnd) else { return };
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    if w <= 0 || h <= 0 {
        return;
    }
    let down = shared.down.lock().map(|s| s.clone()).unwrap_or_default();
    let up = shared.up.lock().map(|s| s.clone()).unwrap_or_default();

    let screen = GetDC(None);
    if screen.is_invalid() {
        return;
    }
    let mem = CreateCompatibleDC(screen);
    if mem.is_invalid() {
        let _ = ReleaseDC(None, screen);
        return;
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let Ok(dib) = CreateDIBSection(mem, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
        let _ = DeleteDC(mem);
        let _ = ReleaseDC(None, screen);
        return;
    };
    if bits.is_null() {
        let _ = DeleteObject(dib);
        let _ = DeleteDC(mem);
        let _ = ReleaseDC(None, screen);
        return;
    }
    // Fully transparent start: the surface is cleared so the
    // old (possibly wider) text cannot linger.
    let px = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
    px.fill(0);
    let old_bmp = SelectObject(mem, dib);

    let (font_h, weight, italic) = strip_font_params(h, shared);
    let face = wide("Segoe UI");
    let font = CreateFontW(
        font_h, 0, 0, 0, weight, italic, 0, 0, 0, 0, 0, 0, 0,
        windows::core::PCWSTR(face.as_ptr()),
    );
    let old_font = SelectObject(mem, font);
    let _ = SetBkMode(mem, TRANSPARENT);
    let _ = SetTextColor(mem, COLORREF(0x00FFFFFF));
    let fh = -font_h;
    let step = (fh as f32 * 1.22) as i32;
    let block_top = (h - step * 2) / 2;
    let ty = |slot: i32| block_top + slot * step + (step - fh) / 2;
    let pressure = shared.pressure.load(Ordering::Relaxed);
    let text_x: i32 = if pressure > 0 { 14 } else { 6 };
    for (slot, text) in [(0, format!("\u{2193} {down}")), (1, format!("\u{2191} {up}"))] {
        let wtext = wide(&text);
        let _ = TextOutW(mem, text_x, ty(slot), &wtext[..wtext.len().saturating_sub(1)]);
    }
    let _ = SelectObject(mem, old_font);
    let _ = DeleteObject(font);

    // GDI drew grayscale-antialiased white text: RGB=white and
    // the AA coverage sits in each pixel's luminance. Convert
    // that to a proper alpha mask and premultiply by the
    // theme text color.
    let light = taskbar_light_theme();
    let (tr, tg, tb): (u32, u32, u32) = if light { (0, 0, 0) } else { (255, 255, 255) };
    for p in px.iter_mut() {
        let v = *p & 0x00FF_FFFF;
        if v != 0 {
            let lum = v & 0xFF;
            let a = lum;
            let r = (tr * a) / 255;
            let g = (tg * a) / 255;
            let b = (tb * a) / 255;
            *p = (a << 24) | (r << 16) | (g << 8) | b;
        }
    }
    // Pressure dot, drawn AFTER the alpha conversion above (that
    // pass derives alpha from the glyph luminance and would erase it).
    if pressure > 0 {
        let pulse = (windows::Win32::System::SystemInformation::GetTickCount64() / 500) % 2 == 0;
        let (dr, dg, db): (u32, u32, u32) = if pressure >= 2 && pulse {
            (248, 113, 113)
        } else {
            (245, 158, 11)
        };
        let (cx, cy) = (7_i32, h / 2);
        for yy in (cy - 3).max(0)..=(cy + 3).min(h - 1) {
            for xx in (cx - 3).max(0)..=(cx + 3).min(w - 1) {
                let (dx, dy) = (xx - cx, yy - cy);
                if dx * dx + dy * dy <= 9 {
                    px[(yy * w + xx) as usize] = (255u32 << 24) | (dr << 16) | (dg << 8) | db;
                }
            }
        }
    }

    let dst = POINT { x: rect.left, y: rect.top };
    let size = SIZE { cx: w, cy: h };
    let src_pt = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let _ = UpdateLayeredWindow(
        hwnd,
        screen,
        Some(&dst),
        Some(&size),
        mem,
        Some(&src_pt),
        COLORREF(0),
        Some(&blend),
        ULW_ALPHA,
    );
    let _ = SelectObject(mem, old_bmp);
    let _ = DeleteObject(dib);
    let _ = DeleteDC(mem);
    let _ = ReleaseDC(None, screen);
}

/// Draw and show the hover balloon above the dock: a small
/// rounded card carrying today's and this month's usage.
/// (The standard tooltip control never appeared on the
/// layered dock, so the balloon is drawn with the same
/// layered-window technique as the dock itself.)
unsafe fn render_balloon(dock: HWND, shared: &DockShared) {
    use windows::Win32::Foundation::{COLORREF, POINT, SIZE};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, GetDC,
        GetTextExtentPoint32W, ReleaseDC, SelectObject, SetBkMode, SetTextColor, TextOutW,
        BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, AC_SRC_ALPHA, AC_SRC_OVER,
        DIB_RGB_COLORS, TRANSPARENT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        ShowWindow, UpdateLayeredWindow, SW_SHOWNOACTIVATE, ULW_ALPHA,
    };
    let b = RT.with(|rt| rt.borrow().balloon);
    if b.0.is_null() {
        return;
    }
    let text = shared.hover.lock().map(|s| s.clone()).unwrap_or_default();
    if text.is_empty() {
        return;
    }
    let Some(dock_rect) = win_rect(dock) else { return };
    let Some(tray) = find_tray() else { return };
    let Some(tray_rect) = win_rect(tray) else { return };

    let lines: Vec<&str> = text.lines().collect();
    let title = "FluxLimiter";
    let screen = GetDC(None);
    if screen.is_invalid() {
        return;
    }
    let mem = CreateCompatibleDC(screen);
    if mem.is_invalid() {
        let _ = ReleaseDC(None, screen);
        return;
    }
    let face = wide("Segoe UI");
    // Scale with the display (bar height) and the strip's size
    // setting, so the balloon matches the strip's text.
    let dpi_k = (((tray_rect.bottom - tray_rect.top) as f32) / 48.0).clamp(1.0, 3.0);
    let size_k = match shared.font_size.load(Ordering::Relaxed) {
        0 => 0.9f32,
        2 => 1.12,
        _ => 1.0,
    };
    let k = dpi_k * size_k;
    let sc = |v: i32| ((v as f32) * k).round() as i32;
    let italic = u32::from(shared.font_italic.load(Ordering::Relaxed));
    let mk_font = |hgt: i32, wgt: i32, it: u32| {
        CreateFontW(
            hgt, 0, 0, 0, wgt, it, 0, 0, 0, 0, 0, 0, 0,
            windows::core::PCWSTR(face.as_ptr()),
        )
    };
    let title_font = mk_font(-sc(17), 600, 0);
    let body_font = mk_font(-sc(15), 400, italic);
    let measure = |font: windows::Win32::Graphics::Gdi::HFONT, s: &str| -> i32 {
        let old = SelectObject(mem, font);
        let wtext = wide(s);
        let mut sz = SIZE::default();
        let _ = GetTextExtentPoint32W(mem, &wtext[..wtext.len().saturating_sub(1)], &mut sz);
        let _ = SelectObject(mem, old);
        sz.cx
    };
    let mut content_w = measure(title_font, title);
    for l in &lines {
        content_w = content_w.max(measure(body_font, l));
    }
    let (pad_x, title_y, body_y, line_step) = (sc(13), sc(9), sc(9 + 23), sc(20));
    let (w, h) = (content_w + pad_x * 2, sc(12 + 21 + 10) + lines.len() as i32 * line_step);

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let dib = match CreateDIBSection(mem, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
        Ok(d) if !bits.is_null() => d,
        Ok(d) => {
            let _ = DeleteObject(d);
            let _ = DeleteObject(title_font);
            let _ = DeleteObject(body_font);
            let _ = DeleteDC(mem);
            let _ = ReleaseDC(None, screen);
            return;
        }
        Err(_) => {
            let _ = DeleteObject(title_font);
            let _ = DeleteObject(body_font);
            let _ = DeleteDC(mem);
            let _ = ReleaseDC(None, screen);
            return;
        }
    };
    let px = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
    // The balloon follows the app's own theme toggle.
    let light = shared.light.load(Ordering::Relaxed);
    let (bg, fg): ([u8; 3], COLORREF) = if light {
        ([255, 255, 255], COLORREF(0x0019_1B1C))
    } else {
        ([22, 28, 36], COLORREF(0x00F0_EAE6))
    };
    // DIB pixels are BGRA; the fill is opaque (alpha 255).
    for chunk in px.chunks_exact_mut(4) {
        chunk[0] = bg[2];
        chunk[1] = bg[1];
        chunk[2] = bg[0];
        chunk[3] = 255;
    }
    let old_bmp = SelectObject(mem, dib);
    let _ = SetBkMode(mem, TRANSPARENT);
    let _ = SetTextColor(mem, fg);
    let old_font = SelectObject(mem, title_font);
    let wt = wide(title);
    let _ = TextOutW(mem, pad_x, title_y, &wt[..wt.len().saturating_sub(1)]);
    let _ = SelectObject(mem, body_font);
    for (i, l) in lines.iter().enumerate() {
        let wl = wide(l);
        let _ = TextOutW(mem, pad_x, body_y + i as i32 * line_step, &wl[..wl.len().saturating_sub(1)]);
    }
    let _ = SelectObject(mem, old_font);
    // Rounded-corner cut: fade the alpha across the corner
    // radius using the rounded-box distance field.
    let radius = 9.0f32;
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    for yy in 0..h {
        for xx in 0..w {
            let qx = (xx as f32 + 0.5 - cx).abs() - (cx - radius);
            let qy = (yy as f32 + 0.5 - cy).abs() - (cy - radius);
            let dx = qx.max(0.0);
            let dy = qy.max(0.0);
            let dist = (dx * dx + dy * dy).sqrt() + qx.max(qy).min(0.0) - radius;
            let a = (-dist + 0.5).clamp(0.0, 1.0);
            if a < 1.0 {
                let idx = ((yy * w + xx) * 4) as usize;
                px[idx] = (px[idx] as f32 * a) as u8;
                px[idx + 1] = (px[idx + 1] as f32 * a) as u8;
                px[idx + 2] = (px[idx + 2] as f32 * a) as u8;
                px[idx + 3] = (px[idx + 3] as f32 * a) as u8;
            }
        }
    }
    let dst = POINT { x: dock_rect.right - w, y: tray_rect.top - h - 4 };
    let size = SIZE { cx: w, cy: h };
    let src_pt = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let _ = UpdateLayeredWindow(
        b,
        screen,
        Some(&dst),
        Some(&size),
        mem,
        Some(&src_pt),
        COLORREF(0),
        Some(&blend),
        ULW_ALPHA,
    );
    let first_show = RT.with(|rt| !rt.borrow().hover_shown);
    if first_show {
        log_line("hover balloon shown");
    }
    let _ = ShowWindow(b, SW_SHOWNOACTIVATE);
    let _ = SelectObject(mem, old_bmp);
    let _ = DeleteObject(title_font);
    let _ = DeleteObject(body_font);
    let _ = DeleteObject(dib);
    let _ = DeleteDC(mem);
    let _ = ReleaseDC(None, screen);
}

unsafe fn show_menu(hwnd: HWND, shared: &DockShared) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, SetForegroundWindow,
        TrackPopupMenu, MF_CHECKED, MF_STRING, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD,
        TPM_RIGHTBUTTON,
    };
    let menu = CreatePopupMenu().unwrap_or_default();
    if menu.is_invalid() {
        return;
    }
    let bits_on = shared.use_bits.load(Ordering::Relaxed);
    let items: [(u32, &str, bool); 4] = [
        (MENU_OPEN, "Open FluxLimiter", false),
        (MENU_BITS, "Show speeds in bits", bits_on),
        (MENU_HIDE, "Hide taskbar strip", false),
        (MENU_EXIT, "Exit FluxLimiter", false),
    ];
    for (id, label, checked) in items {
        let flags = if checked { MF_STRING | MF_CHECKED } else { MF_STRING };
        let w = wide(label);
        let _ = AppendMenuW(menu, flags, id as usize, windows::core::PCWSTR(w.as_ptr()));
    }
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(
        menu,
        TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_RIGHTBUTTON,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    );
    let _ = DestroyMenu(menu);
    match cmd.0 as u32 {
        MENU_OPEN => shared.set_action(StripAction::FocusMain),
        MENU_BITS => shared.set_action(StripAction::ToggleBits),
        MENU_HIDE => shared.set_action(StripAction::HideStrip),
        MENU_EXIT => shared.set_action(StripAction::Exit),
        _ => {}
    }
}

unsafe fn dock_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::Controls::WM_MOUSELEAVE;
    use windows::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, PostQuitMessage, WM_CREATE, WM_DESTROY, WM_MOUSEMOVE, WM_PAINT,
        WM_RBUTTONUP, WM_TIMER,
    };
    match msg {
        x if x == WM_CREATE => {
            use windows::Win32::UI::WindowsAndMessaging::{
                SetWindowLongPtrW, CREATESTRUCTW, GWLP_USERDATA,
            };
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            if cs.lpCreateParams.is_null() {
                return LRESULT(0);
            }
            let shared = &*(cs.lpCreateParams as *const DockShared);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, shared as *const DockShared as isize);
            LRESULT(0)
        }
        x if x == WM_TIMER => {
            if let Some(shared) = shared_of(hwnd) {
                adjust(hwnd, shared);
                if shared.visible.load(Ordering::Relaxed) {
                    // Hover balloon, tracked by POLLING the
                    // cursor against the dock's rect. Message-
                    // based tracking (WM_MOUSEMOVE/LEAVE) is
                    // unreliable here by design: in Win11 mode
                    // the dock's background is the layered
                    // color key, and keyed-out pixels are
                    // transparent to mouse hit-testing — mouse
                    // messages only ever fire over the text
                    // glyphs themselves, so hovering the gaps
                    // between the lines looked like "not
                    // hovering" and the balloon came and went.
                    // The poll treats the whole rect as the
                    // hover zone and self-heals every tick.
                    use windows::Win32::Foundation::POINT;
                    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
                    let mut cursor = POINT::default();
                    let inside = unsafe { GetCursorPos(&mut cursor).is_ok() }
                        && win_rect(hwnd).is_some_and(|r| {
                            cursor.x >= r.left
                                && cursor.x < r.right
                                && cursor.y >= r.top
                                && cursor.y < r.bottom
                        });
                    let now = windows::Win32::System::SystemInformation::GetTickCount64();
                    let (since, shown) = RT.with(|rt| {
                        let rt = rt.borrow();
                        (rt.hover_since, rt.hover_shown)
                    });
                    if inside {
                        if since == 0 {
                            RT.with(|rt| rt.borrow_mut().hover_since = now);
                        } else if !shown && now >= since + 600 {
                            RT.with(|rt| rt.borrow_mut().hover_shown = true);
                            render_balloon(hwnd, shared);
                        } else if shown {
                            render_balloon(hwnd, shared);
                        }
                    } else if since != 0 || shown {
                        hide_balloon();
                    }
                    if RT.with(|rt| rt.borrow().is_popup) {
                        render_layered(hwnd);
                    } else {
                        use windows::Win32::Graphics::Gdi::InvalidateRect;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        x if x == WM_PAINT => {
            if RT.with(|rt| rt.borrow().is_popup) {
                // A layered window's pixels come from
                // UpdateLayeredWindow; painting here would
                // only fight it. Validate and re-render.
                use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                if !hdc.is_invalid() {
                    let _ = EndPaint(hwnd, &ps);
                }
                render_layered(hwnd);
            } else {
                paint(hwnd);
            }
            LRESULT(0)
        }
        x if x == WM_MOUSEMOVE => {
            use windows::Win32::UI::Input::KeyboardAndMouse::{
                TrackMouseEvent, TRACKMOUSEEVENT, TME_LEAVE,
            };
            let hovering = RT.with(|rt| rt.borrow().hover_since != 0);
            if !hovering {
                RT.with(|rt| {
                    rt.borrow_mut().hover_since =
                        windows::Win32::System::SystemInformation::GetTickCount64()
                });
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            LRESULT(0)
        }
        x if x == WM_MOUSELEAVE => {
            hide_balloon();
            LRESULT(0)
        }
        x if x == WM_RBUTTONUP => {
            if let Some(shared) = shared_of(hwnd) {
                show_menu(hwnd, shared);
            }
            LRESULT(0)
        }
        x if x == WM_DESTROY => {
            restore_tasklist();
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
