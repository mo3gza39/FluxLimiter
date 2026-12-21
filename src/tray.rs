//! The notification-area (tray) icon, single-instance guard
//! and "minimize to tray".
//!
//! The icon lives on its own thread with a small hidden
//! window that receives its clicks. Left click opens the
//! window; right click shows Open / Check for updates / Exit.
//! "Hidden in the tray" means minimized with no taskbar button
//! (ITaskbarList::DeleteTab), so the app keeps running its
//! once-a-second work exactly as when minimized.

use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use eframe::egui;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::*;

/// What a tray click asks the app to do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TrayAction {
    /// The window was brought back (already done here).
    Opened,
    /// Open the window and the update dialog.
    CheckUpdates,
    /// Quit FluxLimiter for real.
    Exit,
}

pub type Shared = Arc<Mutex<Option<TrayAction>>>;

const WM_TRAY: u32 = WM_APP + 1;
const NIN_BALLOONUSERCLICK: u32 = WM_USER + 5;
const ID_OPEN: usize = 1;
const ID_UPDATES: usize = 2;
const ID_EXIT: usize = 3;

static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static ICON: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static LINK: OnceLock<(Shared, egui::Context)> = OnceLock::new();
static TIP: Mutex<String> = Mutex::new(String::new());

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn copy_into(dst: &mut [u16], text: &str) {
    let src: Vec<u16> = text.encode_utf16().take(dst.len() - 1).collect();
    dst[..src.len()].copy_from_slice(&src);
    dst[src.len()] = 0;
}

// -----------------------------------------------------------
// Single instance
// -----------------------------------------------------------

/// Take the app's single-instance mutex. With `wait` (a start
/// right after an update, while the old version is closing)
/// keep trying for up to 15 s. False means another FluxLimiter
/// window is already running.
pub fn claim_single_instance(wait: bool) -> bool {
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    let tries = if wait { 60 } else { 1 };
    for i in 0..tries {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        let handle = unsafe { CreateMutexW(None, true, w!("Local\\FluxLimiter.Window")) };
        let h = match handle {
            Ok(h) => h,
            // Held by an elevated FluxLimiter: it exists.
            Err(e) if e.code() == windows::Win32::Foundation::ERROR_ACCESS_DENIED.to_hresult() => continue,
            // No mutex at all: do not block the app over it.
            Err(_) => return true,
        };
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                let _ = CloseHandle(h);
            }
            continue;
        }
        // Never closed: held for the rest of the process's life.
        let _ = h;
        return true;
    }
    false
}

/// The FluxLimiter main window: titled "FluxLimiter" and
/// owned by `pid` (or, when `pid` is None, by any process
/// other than this one running an exe of the same file name).
fn find_main(pid: Option<u32>) -> Option<HWND> {
    struct Search {
        pid: Option<u32>,
        own: u32,
        exe_name: String,
        found: Option<HWND>,
    }
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        let s = &mut *(lp.0 as *mut Search);
        let mut buf = [0u16; 64];
        let n = GetWindowTextW(hwnd, &mut buf);
        if String::from_utf16_lossy(&buf[..n.max(0) as usize]) != "FluxLimiter" {
            return true.into();
        }
        let mut owner = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut owner));
        let hit = match s.pid {
            Some(p) => owner == p,
            None => {
                owner != s.own && {
                    let path = fluxlimiter::win_tables::pid_path(owner).to_ascii_lowercase();
                    path.rsplit('\\').next().map(|f| f == s.exe_name).unwrap_or(false)
                }
            }
        };
        if hit {
            s.found = Some(hwnd);
            return false.into();
        }
        true.into()
    }
    let exe_name = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|f| f.to_string_lossy().to_ascii_lowercase()))
        .unwrap_or_default();
    let mut s = Search { pid, own: std::process::id(), exe_name, found: None };
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut s as *mut Search as isize));
    }
    s.found
}

pub fn own_main() -> Option<HWND> {
    find_main(Some(std::process::id()))
}

/// A second start: bring the running window forward.
pub fn show_existing_window() {
    if let Some(h) = find_main(None) {
        restore(h);
    }
}

// -----------------------------------------------------------
// Taskbar button
// -----------------------------------------------------------

fn taskbar_tab(hwnd: HWND, add: bool) {
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if let Ok(list) = CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER) {
            if list.HrInit().is_ok() {
                let _ = if add { list.AddTab(hwnd) } else { list.DeleteTab(hwnd) };
            }
        }
    }
}

fn restore(hwnd: HWND) {
    unsafe {
        // SW_RESTORE also shrinks a maximized window that is
        // already on screen, so use it only on a minimized one.
        let _ = ShowWindow(hwnd, if IsIconic(hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
        taskbar_tab(hwnd, true);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Minimize the main window and take its taskbar button
/// away: FluxLimiter keeps running behind the tray icon.
pub fn hide_main() -> bool {
    let Some(h) = own_main() else {
        return false;
    };
    unsafe {
        let _ = ShowWindow(h, SW_MINIMIZE);
    }
    taskbar_tab(h, false);
    true
}

/// Bring the main window back from the tray.
pub fn show_main() {
    if let Some(h) = own_main() {
        restore(h);
    }
}

/// Whether the main window is currently minimized.
pub fn main_minimized() -> bool {
    own_main().map(|h| unsafe { IsIconic(h).as_bool() }).unwrap_or(false)
}

// -----------------------------------------------------------
// The icon
// -----------------------------------------------------------

/// Start the tray icon (once).
pub fn spawn(ctx: egui::Context, shared: Shared) {
    if LINK.set((shared, ctx)).is_err() {
        return;
    }
    std::thread::spawn(run);
}

/// Update the icon's hover text (e.g. the live speeds).
pub fn set_tip(text: &str) {
    if let Ok(mut t) = TIP.lock() {
        if *t == text {
            return;
        }
        *t = text.to_string();
    }
    let mut nid = base_data();
    if nid.hWnd.0.is_null() {
        return;
    }
    nid.uFlags = NIF_TIP | NIF_SHOWTIP;
    copy_into(&mut nid.szTip, text);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// Show a Windows notification from the tray icon. Clicking
/// it opens the update dialog.
pub fn notify(title: &str, body: &str) {
    let mut nid = base_data();
    if nid.hWnd.0.is_null() {
        return;
    }
    nid.uFlags = NIF_INFO;
    copy_into(&mut nid.szInfoTitle, title);
    copy_into(&mut nid.szInfo, body);
    nid.dwInfoFlags = NIIF_INFO;
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn base_data() -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: HWND(TRAY_HWND.load(Ordering::SeqCst) as *mut _),
        uID: 1,
        ..Default::default()
    }
}

fn add_icon() {
    let mut nid = base_data();
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = HICON(ICON.load(Ordering::SeqCst) as *mut _);
    let tip = TIP.lock().map(|t| t.clone()).unwrap_or_default();
    copy_into(&mut nid.szTip, if tip.is_empty() { "FluxLimiter" } else { &tip });
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

/// The app icon (64 px RGBA) reduced to 32 px for the tray.
fn make_icon() -> HICON {
    let rgba = crate::b85_decode(include_str!("../assets/icon_rgba.b85"));
    if rgba.len() != 64 * 64 * 4 {
        return unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() };
    }
    // 2x2 box filter, alpha-weighted, into BGRA.
    let mut bgra = vec![0u8; 32 * 32 * 4];
    for y in 0..32 {
        for x in 0..32 {
            let (mut r, mut g, mut b, mut a) = (0u32, 0u32, 0u32, 0u32);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let i = ((y * 2 + dy) * 64 + (x * 2 + dx)) * 4;
                let pa = rgba[i + 3] as u32;
                r += rgba[i] as u32 * pa;
                g += rgba[i + 1] as u32 * pa;
                b += rgba[i + 2] as u32 * pa;
                a += pa;
            }
            let o = (y * 32 + x) * 4;
            if let (Some(b), Some(g), Some(r)) = (b.checked_div(a), g.checked_div(a), r.checked_div(a)) {
                bgra[o] = b as u8;
                bgra[o + 1] = g as u8;
                bgra[o + 2] = r as u8;
            }
            bgra[o + 3] = (a / 4) as u8;
        }
    }
    let mask = [0u8; 32 * 32 / 8];
    unsafe {
        CreateIcon(None, 32, 32, 1, 32, mask.as_ptr(), bgra.as_ptr())
            .unwrap_or_else(|_| LoadIconW(None, IDI_APPLICATION).unwrap_or_default())
    }
}

fn push(action: TrayAction) {
    if let Some((shared, ctx)) = LINK.get() {
        if let Ok(mut a) = shared.lock() {
            *a = Some(action);
        }
        ctx.request_repaint();
    }
}

fn show_menu(hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let _ = AppendMenuW(menu, MF_STRING, ID_OPEN, w!("Open FluxLimiter"));
        let _ = AppendMenuW(menu, MF_STRING, ID_UPDATES, w!("Check for updates"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, ID_EXIT, w!("Exit FluxLimiter"));
        let _ = SetMenuDefaultItem(menu, ID_OPEN as u32, 0);
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // Needed so the menu closes when clicking elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        );
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        match cmd.0 as usize {
            ID_OPEN => {
                show_main();
                push(TrayAction::Opened);
            }
            ID_UPDATES => {
                show_main();
                push(TrayAction::CheckUpdates);
            }
            ID_EXIT => push(TrayAction::Exit),
            _ => {}
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_TRAY {
        match lp.0 as u32 & 0xFFFF {
            WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                show_main();
                push(TrayAction::Opened);
            }
            WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
            NIN_BALLOONUSERCLICK => {
                show_main();
                push(TrayAction::CheckUpdates);
            }
            _ => {}
        }
        return LRESULT(0);
    }
    let tc = TASKBAR_CREATED.load(Ordering::SeqCst);
    if tc != 0 && msg == tc {
        // Explorer restarted: put the icon back.
        add_icon();
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

fn run() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return;
        };
        let class = w!("FluxLimiterTray");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: module.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::SeqCst);
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("FluxLimiter tray"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            module,
            None,
        ) else {
            return;
        };
        TRAY_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
        ICON.store(make_icon().0 as isize, Ordering::SeqCst);
        add_icon();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let nid = base_data();
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

/// Take the icon away (on exit), so no ghost stays behind.
pub fn remove() {
    let nid = base_data();
    if nid.hWnd.0.is_null() {
        return;
    }
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

// -----------------------------------------------------------
// Start with Windows (the per-user Run entry)
// -----------------------------------------------------------

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("FluxLimiter");

/// Whether FluxLimiter is set to open at sign-in.
pub fn autostart_enabled() -> bool {
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let mut size = 0u32;
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, RRF_RT_REG_SZ, None, None, Some(&mut size)) }.is_ok()
}

/// Add or remove the Run entry. It points at this exe and
/// opens hidden in the tray when `minimized`. No admin rights
/// are needed: the service does the privileged work.
pub fn set_autostart(on: bool, minimized: bool) -> bool {
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, REG_SZ,
    };
    unsafe {
        let mut key = HKEY::default();
        if RegCreateKeyW(HKEY_CURRENT_USER, RUN_KEY, &mut key).is_err() {
            return false;
        }
        let ok = if on {
            let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
            let cmd = if minimized { format!("\"{exe}\" --minimized") } else { format!("\"{exe}\"") };
            let data = wide(&cmd);
            let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
            RegSetValueExW(key, RUN_VALUE, 0, REG_SZ, Some(bytes)).is_ok()
        } else {
            let r = RegDeleteValueW(key, RUN_VALUE);
            r.is_ok() || r == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND
        };
        let _ = RegCloseKey(key);
        ok
    }
}
