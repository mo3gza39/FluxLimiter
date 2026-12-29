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
//!   usage after ~0.4 s of hovering.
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

#[derive(Clone, Default)]
pub struct HoverCard {
    pub status_text: String,
    /// 0 = muted (ready), 1 = green (limits running), 2 = amber (limits not running)
    pub status_tone: u8,
    pub down_val: String,
    pub down_unit: String,
    pub up_val: String,
    pub up_unit: String,
    pub today_str: String,
    pub month_used_str: String,
    pub month_cap_str: String,
    pub quota_frac: f32,
}

pub struct DockShared {
    pub down: Mutex<String>,
    pub up: Mutex<String>,
    pub card: Mutex<HoverCard>,
    pub visible: AtomicBool,
    pub active: AtomicBool,
    pub use_bits: AtomicBool,
    /// The app's light mode; the hover balloon follows it.
    pub light: AtomicBool,
    /// Limiter queue pressure for the 6 px dot: 0 = none,
    /// 1 = packets are being held (amber), 2 = packets were
    /// just dropped (pulsing red-amber).
    pub pressure: AtomicU8,
    /// The speed text's font, set from Options: the face, the
    /// size as a percentage of half the bar's height, bold
    /// and italic.
    pub font_face: Mutex<String>,
    pub font_pct: AtomicU8,
    pub font_bold: AtomicBool,
    pub font_italic: AtomicBool,
    pub action: Arc<Mutex<Option<StripAction>>>,
}

impl DockShared {
    pub fn new(action: Arc<Mutex<Option<StripAction>>>) -> Self {
        Self {
            down: Mutex::new(String::new()),
            up: Mutex::new(String::new()),
            card: Mutex::new(HoverCard::default()),
            visible: AtomicBool::new(true),
            active: AtomicBool::new(false),
            use_bits: AtomicBool::new(false),
            light: AtomicBool::new(false),
            pressure: AtomicU8::new(0),
            font_face: Mutex::new("Segoe UI".to_string()),
            font_pct: AtomicU8::new(56),
            font_bold: AtomicBool::new(true),
            font_italic: AtomicBool::new(false),
            action,
        }
    }

    fn set_action(&self, a: StripAction) {
        if let Ok(mut slot) = self.action.lock() {
            *slot = Some(a);
        }
    }
}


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
    /// GetTickCount64 when the balloon was last drawn.
    hover_drawn: u64,
    menu_open: bool,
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
            hover_drawn: 0,
            menu_open: false,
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
    SetTimer(hwnd, HOVER_TIMER, 100, None);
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

/// The dock's speed font for a box `box_h` pixels tall, from
/// the user's Options (face, size, bold, italic). Returns the
/// font and its (negative, GDI em) height. The caller deletes
/// the font.
unsafe fn make_font(shared: Option<&DockShared>, box_h: i32) -> (windows::Win32::Graphics::Gdi::HFONT, i32) {
    use windows::Win32::Graphics::Gdi::{CreateFontW, FW_BOLD, FW_NORMAL};
    let (face, pct, bold, italic) = match shared {
        Some(s) => (
            s.font_face.lock().map(|f| f.clone()).unwrap_or_default(),
            s.font_pct.load(Ordering::Relaxed),
            s.font_bold.load(Ordering::Relaxed),
            s.font_italic.load(Ordering::Relaxed),
        ),
        None => (String::new(), 56, true, false),
    };
    let face = if face.trim().is_empty() { "Segoe UI".to_string() } else { face };
    let pct = pct.clamp(40, 80) as f32 / 100.0;
    let font_h = -((box_h / 2) as f32 * pct) as i32;
    let weight = if bold { FW_BOLD.0 } else { FW_NORMAL.0 } as i32;
    let wface = wide(&face);
    let font = CreateFontW(
        font_h, 0, 0, 0, weight, italic as u32, 0, 0, 0, 0, 0, 0, 0,
        windows::core::PCWSTR(wface.as_ptr()),
    );
    (font, font_h)
}

/// Where the two speed lines sit in a box `h` pixels tall,
/// for the font selected into `hdc`: the y of the first
/// line's text cell and the pitch to the second.
///
/// GDI's TextOut places the top of the CELL at y, and the
/// cell starts with the font's internal leading (empty
/// space above the glyphs). The old layout treated the em
/// height as the whole cell, which both packed the lines
/// too tightly (a 1.22 em pitch, about 2 px of air between
/// the digits) and pushed the block down by the leading.
/// The block is now centered on the glyphs themselves, with
/// a real gap between the lines that still fits the bar at
/// the largest font size.
unsafe fn line_layout(hdc: windows::Win32::Graphics::Gdi::HDC, h: i32) -> (i32, i32) {
    use windows::Win32::Graphics::Gdi::{GetTextMetricsW, TEXTMETRICW};
    let mut tm = TEXTMETRICW::default();
    let (lead, ink) = if GetTextMetricsW(hdc, &mut tm).as_bool() && tm.tmHeight > 0 {
        (tm.tmInternalLeading, tm.tmHeight - tm.tmInternalLeading)
    } else {
        (0, (h / 3).max(1))
    };
    let gap = (ink * 45 / 100).max(3);
    // Shrink the gap first if the bar is too short for it.
    let pitch = (ink + gap).min(h - 2 - ink).max(ink);
    let block = pitch + ink;
    ((h - block) / 2 - lead, pitch)
}

/// Pixel width of the widest of two text lines in the dock's
/// font, measured with GDI so the dock reserves exactly the
/// room its text needs.
unsafe fn measure_lines(a: &str, b: &str, shared: Option<&DockShared>, box_h: i32) -> i32 {
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetTextExtentPoint32W, ReleaseDC, SelectObject,
    };
    let dc = GetDC(None);
    if dc.is_invalid() {
        return 0;
    }
    let (font, _) = make_font(shared, box_h);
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

    let (mode, is_popup, tasklist) = RT.with(|rt| {
        let rt = rt.borrow();
        (rt.mode, rt.is_popup, rt.tasklist)
    });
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
    // The height the dock is drawn at, so the text is measured
    // in the same font size paint() will use. (It used to be
    // measured at the whole bar's height while Windows 11
    // draws it at the Start button's, so the reserved width
    // was off whenever the two differ.)
    let start_h = find_child(tray, "Start")
        .and_then(|h| win_rect(h))
        .map(|r| r.bottom - r.top)
        .unwrap_or(bar_h);
    let box_h = if mode == Mode::Classical {
        parent_rect.bottom - parent_rect.top
    } else {
        start_h
    };
    let text_w = measure_lines(&format!("\u{2193} {down_s}"), &format!("\u{2191} {up_s}"), shared_of(hwnd), box_h);
    // Room for the pressure dot when it is showing.
    let dot_pad = shared_of(hwnd)
        .map(|s| if s.pressure.load(Ordering::Relaxed) > 0 { 8 } else { 0 })
        .unwrap_or(0);
    let width = (text_w + 12 + dot_pad).clamp(56, 220);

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
            HWND(-1_isize as *mut std::ffi::c_void),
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

/// The timer that watches the mouse (the other one, id 1, keeps
/// the dock in place twice a second).
const HOVER_TIMER: usize = 2;
/// How long the mouse rests on the dock before the balloon shows.
const HOVER_DELAY_MS: u64 = 400;
/// How often a shown balloon is redrawn with fresh numbers.
const HOVER_REDRAW_MS: u64 = 500;

/// The hover balloon, driven ONLY by polling the cursor against
/// the dock's rect. Mouse messages are not used at all: on
/// Windows 11 the dock's background is keyed out, and keyed-out
/// pixels are transparent to the mouse, so Windows reports "the
/// mouse left" whenever it crosses from a letter to the gap next
/// to it. Listening to that restarted the delay again and again,
/// and the balloon often never came.
unsafe fn hover_tick(hwnd: HWND, shared: &DockShared) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, IsWindowVisible};
    let mut cursor = POINT::default();
    let (since, shown, drawn, menu_open) = RT.with(|rt| {
        let rt = rt.borrow();
        (rt.hover_since, rt.hover_shown, rt.hover_drawn, rt.menu_open)
    });
    let inside = shared.visible.load(Ordering::Relaxed)
        && !menu_open
        && IsWindowVisible(hwnd).as_bool()
        && GetCursorPos(&mut cursor).is_ok()
        && win_rect(hwnd).is_some_and(|r| {
            cursor.x >= r.left && cursor.x < r.right && cursor.y >= r.top && cursor.y < r.bottom
        });
    let now = windows::Win32::System::SystemInformation::GetTickCount64();
    if !inside {
        if since != 0 || shown {
            hide_balloon();
        }
    } else if since == 0 {
        RT.with(|rt| rt.borrow_mut().hover_since = now);
    } else if now >= since + HOVER_DELAY_MS && (!shown || now >= drawn + HOVER_REDRAW_MS) {
        // `hover_shown` is set by render_balloon once it is
        // really up, so a failed try is repeated next tick.
        RT.with(|rt| rt.borrow_mut().hover_drawn = now);
        render_balloon(hwnd, shared);
    }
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
            HWND(-1_isize as *mut std::ffi::c_void),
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
        BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, SelectObject,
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
    let (font, _) = make_font(Some(shared), height);
    let old_font = SelectObject(hdc, font);
    let _ = SetBkMode(hdc, TRANSPARENT);
    // The two lines form one block centered in the bar.
    let (first_y, pitch) = line_layout(hdc, height);
    let ty = |slot: i32| first_y + slot * pitch;
    // Pressure dot (6 px) at the left edge; the text shifts right.
    let pressure = shared.pressure.load(Ordering::Relaxed);
    let text_x: i32 = if pressure > 0 { 14 } else { 6 };
    if pressure > 0 {
        let pulse = (windows::Win32::System::SystemInformation::GetTickCount64() / 500).is_multiple_of(2);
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
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC,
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

    let (font, _) = make_font(Some(shared), h);
    let old_font = SelectObject(mem, font);
    let _ = SetBkMode(mem, TRANSPARENT);
    let _ = SetTextColor(mem, COLORREF(0x00FFFFFF));
    let (first_y, pitch) = line_layout(mem, h);
    let ty = |slot: i32| first_y + slot * pitch;
    let pressure = shared.pressure.load(Ordering::Relaxed);
    let text_x: i32 = if pressure > 0 { 14 } else { 6 };
    // Same order as paint(): upload on top, download below.
    for (slot, text) in [(0, format!("\u{2191} {up}")), (1, format!("\u{2193} {down}"))] {
        let wtext = wide(&text);
        let _ = TextOutW(mem, text_x, ty(slot), &wtext[..wtext.len().saturating_sub(1)]);
    }
    let _ = SelectObject(mem, old_font);
    let _ = DeleteObject(font);
    let _ = GdiFlush();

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
        let pulse = (windows::Win32::System::SystemInformation::GetTickCount64() / 500).is_multiple_of(2);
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
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, GdiFlush, GetDC,
        GetDeviceCaps, GetTextExtentPoint32W, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
        TextOutW, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, AC_SRC_ALPHA, AC_SRC_OVER,
        DIB_RGB_COLORS, FW_BOLD, LOGPIXELSY, TRANSPARENT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, UpdateLayeredWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SWP_SHOWWINDOW, ULW_ALPHA,
    };
    let b = RT.with(|rt| rt.borrow().balloon);
    if b.0.is_null() {
        return;
    }
    let card = shared.card.lock().map(|c| c.clone()).unwrap_or_default();
    if card.down_val.is_empty() && card.today_str.is_empty() {
        return;
    }
    let Some(dock_rect) = win_rect(dock) else { return };
    let Some(tray) = find_tray() else { return };
    let Some(tray_rect) = win_rect(tray) else { return };

    let screen = GetDC(None);
    if screen.is_invalid() {
        return;
    }
    let mem = CreateCompatibleDC(screen);
    if mem.is_invalid() {
        let _ = ReleaseDC(None, screen);
        return;
    }

    let dpi = GetDeviceCaps(screen, LOGPIXELSY).clamp(96, 288);
    let scale = dpi as f32 / 96.0;
    let sc = |v: i32| (v as f32 * scale).round() as i32;

    let pad = sc(18);
    let face = wide("Segoe UI");
    // Quality 4 = ANTIALIASED_QUALITY (clean grayscale AA without ClearType fringes on dark cards)
    let mk_font = |hgt: i32, wgt: i32| {
        CreateFontW(
            -sc(hgt), 0, 0, 0, wgt, 0, 0, 0, 0, 0, 0, 4, 0,
            windows::core::PCWSTR(face.as_ptr()),
        )
    };
    let f_title = mk_font(16, FW_BOLD.0 as i32);
    let f_small = mk_font(13, 400);
    let f_body = mk_font(14, 400);
    let f_body_b = mk_font(14, FW_BOLD.0 as i32);
    let f_speed = mk_font(22, FW_BOLD.0 as i32);

    let measure = |font: windows::Win32::Graphics::Gdi::HFONT, s: &str| -> i32 {
        let old = SelectObject(mem, font);
        let wtext = wide(s);
        let mut sz = SIZE::default();
        let _ = GetTextExtentPoint32W(mem, &wtext[..wtext.len().saturating_sub(1)], &mut sz);
        let _ = SelectObject(mem, old);
        sz.cx
    };

    // Measure speed columns so large values never collide between Download and Upload.
    let arrow_slot = sc(18);
    let val_gap = sc(5);
    let down_val_w = measure(f_speed, &card.down_val);
    let down_unit_w = measure(f_small, &card.down_unit);
    let down_total_w = arrow_slot + down_val_w + val_gap + down_unit_w;
    let up_val_w = measure(f_speed, &card.up_val);
    let up_unit_w = measure(f_small, &card.up_unit);
    let up_total_w = arrow_slot + up_val_w + val_gap + up_unit_w;

    let col2 = (pad + sc(136)).max(pad + down_total_w + sc(16));
    let w = sc(298).max(col2 + up_total_w + pad);
    let h = sc(222);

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
            for f in [f_title, f_small, f_body, f_body_b, f_speed] {
                let _ = DeleteObject(f);
            }
            let _ = DeleteDC(mem);
            let _ = ReleaseDC(None, screen);
            return;
        }
        Err(_) => {
            for f in [f_title, f_small, f_body, f_body_b, f_speed] {
                let _ = DeleteObject(f);
            }
            let _ = DeleteDC(mem);
            let _ = ReleaseDC(None, screen);
            return;
        }
    };

    let px = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
    let light = shared.light.load(Ordering::Relaxed);
    let rgb = |r: u8, g: u8, b: u8| -> COLORREF {
        COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
    };
    let (
        bg,
        border,
        divider,
        track,
        bar_blue,
        bar_warn,
        bar_red,
        arrow_down,
        arrow_up,
        fg,
        fg2,
        muted,
        c_down,
        c_up,
    ) = if light {
        (
            [255u8, 255, 255],
            [205u8, 210, 216],
            [225u8, 228, 232],
            [232u8, 234, 237],
            [26u8, 98, 186],
            [180u8, 100, 12],
            [183u8, 47, 40],
            [25u8, 115, 62],
            [154u8, 82, 8],
            rgb(29, 32, 37),
            rgb(61, 67, 75),
            rgb(95, 102, 112),
            rgb(25, 115, 62),
            rgb(154, 82, 8),
        )
    } else {
        (
            [20u8, 22, 25],
            [48u8, 53, 60],
            [36u8, 40, 46],
            [44u8, 48, 56],
            [90u8, 165, 255],
            [232u8, 154, 70],
            [240u8, 113, 106],
            [76u8, 196, 122],
            [232u8, 154, 70],
            rgb(235, 237, 240),
            rgb(201, 205, 211),
            rgb(141, 147, 155),
            rgb(76, 196, 122),
            rgb(232, 154, 70),
        )
    };

    // 1. Fill opaque card background
    for chunk in px.chunks_exact_mut(4) {
        chunk[0] = bg[2];
        chunk[1] = bg[1];
        chunk[2] = bg[0];
        chunk[3] = 255;
    }

    // Helper: fill a pill-rounded rectangle directly into BGRA buffer
    let fill_pill = |px: &mut [u8], x0: i32, y0: i32, rw: i32, rh: i32, col: [u8; 3]| {
        if rw <= 0 || rh <= 0 {
            return;
        }
        let rad = (rh as f32) / 2.0;
        let cx0 = x0 as f32 + rad;
        let cx1 = (x0 + rw) as f32 - rad;
        let cy = y0 as f32 + rad;
        for yy in y0.max(0)..(y0 + rh).min(h) {
            for xx in x0.max(0)..(x0 + rw).min(w) {
                let fx = xx as f32 + 0.5;
                let fy = yy as f32 + 0.5;
                let inside = if fx >= cx0 && fx <= cx1 {
                    true
                } else {
                    let cx = if fx < cx0 { cx0 } else { cx1 };
                    let dx = fx - cx;
                    let dy = fy - cy;
                    dx * dx + dy * dy <= rad * rad
                };
                if inside {
                    let idx = ((yy * w + xx) * 4) as usize;
                    px[idx] = col[2];
                    px[idx + 1] = col[1];
                    px[idx + 2] = col[0];
                    px[idx + 3] = 255;
                }
            }
        }
    };

    // Helper: draw an anti-aliased line segment into the BGRA buffer
    let draw_seg = |px: &mut [u8], x0: f32, y0: f32, x1: f32, y1: f32, thick: f32, col: [u8; 3]| {
        let half = thick * 0.5;
        let min_x = (x0.min(x1) - half - 1.5).floor().max(0.0) as i32;
        let max_x = (x0.max(x1) + half + 1.5).ceil().min((w - 1) as f32) as i32;
        let min_y = (y0.min(y1) - half - 1.5).floor().max(0.0) as i32;
        let max_y = (y0.max(y1) + half + 1.5).ceil().min((h - 1) as f32) as i32;
        let vx = x1 - x0;
        let vy = y1 - y0;
        let len2 = vx * vx + vy * vy;
        for yy in min_y..=max_y {
            for xx in min_x..=max_x {
                let fx = xx as f32 + 0.5;
                let fy = yy as f32 + 0.5;
                let t = if len2 > 0.0 {
                    (((fx - x0) * vx + (fy - y0) * vy) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let dx = fx - (x0 + t * vx);
                let dy = fy - (y0 + t * vy);
                let d = (dx * dx + dy * dy).sqrt();
                let a = (half + 0.6 - d).clamp(0.0, 1.0);
                if a > 0.0 {
                    let idx = ((yy * w + xx) * 4) as usize;
                    px[idx] = (px[idx] as f32 * (1.0 - a) + col[2] as f32 * a) as u8;
                    px[idx + 1] = (px[idx + 1] as f32 * (1.0 - a) + col[1] as f32 * a) as u8;
                    px[idx + 2] = (px[idx + 2] as f32 * (1.0 - a) + col[0] as f32 * a) as u8;
                }
            }
        }
    };

    // Crisp geometric ↓ and ↑ arrows aligned vertically with the bold speed numbers
    let arrow_cy = sc(78) as f32;
    let arrow_half = 6.2 * scale;
    let arrow_wing = 4.6 * scale;
    let arrow_thick = 1.9 * scale;
    // Down arrow (green)
    let dax = (pad + sc(6)) as f32;
    draw_seg(px, dax, arrow_cy - arrow_half, dax, arrow_cy + arrow_half, arrow_thick, arrow_down);
    draw_seg(px, dax - arrow_wing, arrow_cy + arrow_half - arrow_wing, dax, arrow_cy + arrow_half, arrow_thick, arrow_down);
    draw_seg(px, dax + arrow_wing, arrow_cy + arrow_half - arrow_wing, dax, arrow_cy + arrow_half, arrow_thick, arrow_down);
    // Up arrow (orange)
    let uax = (col2 + sc(6)) as f32;
    draw_seg(px, uax, arrow_cy - arrow_half, uax, arrow_cy + arrow_half, arrow_thick, arrow_up);
    draw_seg(px, uax - arrow_wing, arrow_cy - arrow_half + arrow_wing, uax, arrow_cy - arrow_half, arrow_thick, arrow_up);
    draw_seg(px, uax + arrow_wing, arrow_cy - arrow_half + arrow_wing, uax, arrow_cy - arrow_half, arrow_thick, arrow_up);

    // 2. Progress bar (6px tall)
    let bar_w = (w - pad * 2).max(1);
    let bar_y = sc(150);
    let bar_h = sc(6).clamp(4, bar_w);
    fill_pill(px, pad, bar_y, bar_w, bar_h, track);
    let frac = card.quota_frac.clamp(0.0, 1.0);
    if frac > 0.0 {
        let fill_w = ((bar_w as f32 * frac).round() as i32).clamp(bar_h, bar_w);
        let bar_col = if card.quota_frac >= 1.0 {
            bar_red
        } else if card.quota_frac >= 0.8 {
            bar_warn
        } else {
            bar_blue
        };
        fill_pill(px, pad, bar_y, fill_w, bar_h, bar_col);
    }

    // 3. 1px horizontal divider
    let div_y = sc(168);
    if (0..h).contains(&div_y) {
        for xx in pad..(w - pad) {
            let idx = ((div_y * w + xx) * 4) as usize;
            px[idx] = divider[2];
            px[idx + 1] = divider[1];
            px[idx + 2] = divider[0];
            px[idx + 3] = 255;
        }
    }

    // 4. Draw all text with GDI
    let old_bmp = SelectObject(mem, dib);
    let _ = SetBkMode(mem, TRANSPARENT);
    let draw = |font: windows::Win32::Graphics::Gdi::HFONT, x: i32, y: i32, col: COLORREF, s: &str| {
        let old = SelectObject(mem, font);
        let _ = SetTextColor(mem, col);
        let wt = wide(s);
        let _ = TextOutW(mem, x, y, &wt[..wt.len().saturating_sub(1)]);
        let _ = SelectObject(mem, old);
    };

    // Header row: "FluxLimiter" left, status right
    draw(f_title, pad, sc(16), fg, "FluxLimiter");
    if !card.status_text.is_empty() {
        let st_col = match card.status_tone {
            1 => c_down,
            2 => c_up,
            _ => muted,
        };
        let sw = measure(f_small, &card.status_text);
        draw(f_small, (w - pad - sw).max(pad + sc(96)), sc(18), st_col, &card.status_text);
    }

    // Speed labels row
    draw(f_small, pad, sc(47), muted, "Download");
    draw(f_small, col2, sc(47), muted, "Upload");

    // Download value row: [vector ↓] + value + unit
    draw(f_speed, pad + arrow_slot, sc(64), fg, &card.down_val);
    draw(f_small, pad + arrow_slot + down_val_w + val_gap, sc(71), muted, &card.down_unit);

    // Upload value row: [vector ↑] + value + unit
    draw(f_speed, col2 + arrow_slot, sc(64), fg, &card.up_val);
    draw(f_small, col2 + arrow_slot + up_val_w + val_gap, sc(71), muted, &card.up_unit);

    // Today row
    draw(f_body, pad, sc(102), fg2, "Today");
    let tw = measure(f_body_b, &card.today_str);
    draw(f_body_b, w - pad - tw, sc(102), fg, &card.today_str);

    // This month row
    draw(f_body, pad, sc(124), fg2, "This month");
    let cap_txt = format!(" of {}", card.month_cap_str);
    let cap_w = measure(f_body, &cap_txt);
    let used_w = measure(f_body_b, &card.month_used_str);
    draw(f_body_b, w - pad - cap_w - used_w, sc(124), fg, &card.month_used_str);
    draw(f_body, w - pad - cap_w, sc(124), muted, &cap_txt);

    // Footer hints
    draw(f_small, pad, sc(177), muted, "Click: open FluxLimiter");
    draw(f_small, pad, sc(195), muted, "Right-click: quick panel");

    // GDI TextOutW zeroes alpha on 32bpp DIBs: flush and restore alpha=255
    // BEFORE the rounded-corner & rounded-border pass.
    let _ = GdiFlush();
    for chunk in px.chunks_exact_mut(4) {
        chunk[3] = 255;
    }

    // 5. Rounded-corner cut + crisp 1px rounded border using signed distance field
    let radius = 10.0 * scale;
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    for yy in 0..h {
        for xx in 0..w {
            let qx = (xx as f32 + 0.5 - cx).abs() - (cx - radius);
            let qy = (yy as f32 + 0.5 - cy).abs() - (cy - radius);
            let dx = qx.max(0.0);
            let dy = qy.max(0.0);
            let dist = (dx * dx + dy * dy).sqrt() + qx.max(qy).min(0.0) - radius;
            let idx = ((yy * w + xx) * 4) as usize;
            // Crisp 1px border inside the rounded edge
            if dist > -1.35 && dist <= 0.5 {
                let b_blend = ((dist + 1.35) / 0.85).clamp(0.0, 1.0);
                px[idx] = (px[idx] as f32 * (1.0 - b_blend) + border[2] as f32 * b_blend) as u8;
                px[idx + 1] = (px[idx + 1] as f32 * (1.0 - b_blend) + border[1] as f32 * b_blend) as u8;
                px[idx + 2] = (px[idx + 2] as f32 * (1.0 - b_blend) + border[0] as f32 * b_blend) as u8;
            }
            let a = (-dist + 0.5).clamp(0.0, 1.0);
            if a < 1.0 {
                px[idx] = (px[idx] as f32 * a) as u8;
                px[idx + 1] = (px[idx + 1] as f32 * a) as u8;
                px[idx + 2] = (px[idx + 2] as f32 * a) as u8;
                px[idx + 3] = (px[idx + 3] as f32 * a) as u8;
            }
        }
    }

    let min_x = tray_rect.left + sc(4);
    let max_x = (tray_rect.right - w - sc(4)).max(min_x);
    let x = (dock_rect.right - w).clamp(min_x, max_x);
    let y = if tray_rect.top < h + sc(12) {
        tray_rect.bottom + sc(6)
    } else {
        tray_rect.top - h - sc(6)
    };
    let dst = POINT { x, y };
    let size = SIZE { cx: w, cy: h };
    let src_pt = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let drawn = UpdateLayeredWindow(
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
    let up = drawn.is_ok()
        && SetWindowPos(b, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW).is_ok();
    if up && RT.with(|rt| !std::mem::replace(&mut rt.borrow_mut().hover_shown, true)) {
        log_line("hover balloon shown");
    }
    let _ = SelectObject(mem, old_bmp);
    for f in [f_title, f_small, f_body, f_body_b, f_speed] {
        let _ = DeleteObject(f);
    }
    let _ = DeleteObject(dib);
    let _ = DeleteDC(mem);
    let _ = ReleaseDC(None, screen);
}

unsafe fn dock_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, PostQuitMessage, WM_CREATE, WM_DESTROY, WM_LBUTTONUP, WM_PAINT,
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
        x if x == WM_TIMER && wparam.0 == HOVER_TIMER => {
            if let Some(shared) = shared_of(hwnd) {
                hover_tick(hwnd, shared);
            }
            LRESULT(0)
        }
        x if x == WM_TIMER => {
            if let Some(shared) = shared_of(hwnd) {
                adjust(hwnd, shared);
                if shared.visible.load(Ordering::Relaxed) {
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
        x if x == WM_LBUTTONUP => {
            if let Some(shared) = shared_of(hwnd) {
                hide_balloon();
                shared.set_action(StripAction::FocusMain);
            }
            LRESULT(0)
        }
        x if x == WM_RBUTTONUP => {
            if let Some(shared) = shared_of(hwnd) {
                hide_balloon();
                shared.set_action(StripAction::ToggleQuickPanel);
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
