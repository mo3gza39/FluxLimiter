//! Runtime-loaded WinDivert 2.2 bindings.
//!
//! The engine loads WinDivert.dll itself (`LoadLibraryW`)
//! instead of linking its import library, so no binary that
//! uses the engine carries a load-time dependency on the DLL:
//! the GUI embeds the driver files, extracts them on first
//! use, and points the loader at that folder through
//! [`set_driver_dir`]. When no folder is set, the plain DLL
//! name is used and the standard Windows search order applies
//! (the executable's own folder first), which is how the
//! service and the probe find the DLL shipped next to them.
//!
//! Handles stay plain values that any thread can close —
//! closing a handle is what makes a blocked recv fail, which
//! is how the engine stops cleanly inside a long-lived
//! process. Only the engine's stop sequence closes handles,
//! and only once.
//!
//! [`WinDivertAddress`] mirrors the C `WINDIVERT_ADDRESS`
//! ABI exactly (80 bytes): timestamp, a 4-byte bitfield block
//! (layer, event, flag bits), a reserved word, and the
//! 64-byte data union.

#[cfg(windows)]
use std::ffi::CString;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::OnceLock;

#[cfg(windows)]
use windows::core::{PCSTR, PCWSTR};
#[cfg(windows)]
use windows::Win32::Foundation::{GetLastError, HMODULE};
#[cfg(windows)]
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

/// `WINDIVERT_LAYER_NETWORK`.
pub const LAYER_NETWORK: u32 = 0;
/// `WINDIVERT_LAYER_FLOW`.
pub const LAYER_FLOW: u32 = 2;

/// `WINDIVERT_EVENT_FLOW_ESTABLISHED`.
pub const EVENT_FLOW_ESTABLISHED: u8 = 1;
/// `WINDIVERT_EVENT_FLOW_DELETED`.
pub const EVENT_FLOW_DELETED: u8 = 2;

/// `WINDIVERT_FLAG_SNIFF`.
pub const FLAG_SNIFF: u64 = 0x0001;
/// `WINDIVERT_FLAG_RECV_ONLY`.
pub const FLAG_RECV_ONLY: u64 = 0x0004;

/// The FLOW-layer payload of the address union.
#[repr(C)]
#[derive(Debug, Default, Copy, Clone)]
pub struct WinDivertDataFlow {
    pub endpoint_id: u64,
    pub parent_endpoint_id: u64,
    pub process_id: u32,
    pub local_addr: [u32; 4],
    pub remote_addr: [u32; 4],
    pub local_port: u16,
    pub remote_port: u16,
    pub protocol: u8,
}

/// The address data union (64 bytes, the largest member is
/// the FLOW/SOCKET payload).
#[repr(C)]
#[derive(Copy, Clone)]
pub union WinDivertAddressUnion {
    pub flow: WinDivertDataFlow,
    _bytes: [u64; 8],
}

impl Default for WinDivertAddressUnion {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

/// `WINDIVERT_ADDRESS`: the metadata WinDivert attaches to
/// every packet and flow event, and that send takes back.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct WinDivertAddress {
    pub timestamp: i64,
    bitfield: [u8; 4],
    _reserved: u32,
    pub data: WinDivertAddressUnion,
}

impl Default for WinDivertAddress {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

impl WinDivertAddress {
    /// The event kind (byte 1 of the bitfield block).
    pub fn event(&self) -> u8 {
        self.bitfield[1]
    }

    /// Outbound flag (bitfield byte 2, bit 1).
    pub fn outbound(&self) -> bool {
        self.bitfield[2] & 0x02 != 0
    }

    /// Loopback flag (bitfield byte 2, bit 2).
    pub fn loopback(&self) -> bool {
        self.bitfield[2] & 0x04 != 0
    }

    /// IPv6 flag (bitfield byte 2, bit 4).
    pub fn ipv6(&self) -> bool {
        self.bitfield[2] & 0x10 != 0
    }
}

const _: () = assert!(std::mem::size_of::<WinDivertAddress>() == 80);
const _: () = assert!(std::mem::size_of::<WinDivertDataFlow>() == 64);

#[cfg(windows)]
type OpenFn = unsafe extern "system" fn(*const u8, u32, i16, u64) -> isize;
#[cfg(windows)]
type RecvFn =
    unsafe extern "system" fn(isize, *mut c_void, u32, *mut u32, *mut WinDivertAddress) -> i32;
#[cfg(windows)]
type SendFn =
    unsafe extern "system" fn(isize, *const c_void, u32, *mut u32, *const WinDivertAddress) -> i32;
#[cfg(windows)]
type CloseFn = unsafe extern "system" fn(isize) -> i32;

#[cfg(windows)]
struct Api {
    open: OpenFn,
    recv: RecvFn,
    send: SendFn,
    close: CloseFn,
    /// Kept so the DLL stays loaded for the process lifetime.
    _module: HMODULE,
}

#[cfg(windows)]
// The function pointers are plain addresses into the loaded
// DLL; calling them is thread-safe by WinDivert's own design.
unsafe impl Send for Api {}
#[cfg(windows)]
unsafe impl Sync for Api {}

#[cfg(windows)]
static API: OnceLock<Api> = OnceLock::new();
static DRIVER_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Point the loader at the folder holding `WinDivert.dll`
/// and `WinDivert64.sys`. Must be called before the engine
/// first starts; once the DLL is loaded the folder is fixed
/// and later calls are ignored.
pub fn set_driver_dir(dir: PathBuf) {
    let _ = DRIVER_DIR.set(dir);
}

#[cfg(windows)]
/// Only a successful load is cached: a failure (the driver
/// files not extracted yet, a scanner holding them) is retried
/// on the next start instead of sticking for the whole process.
fn api() -> Result<&'static Api, String> {
    if let Some(api) = API.get() {
        return Ok(api);
    }
    let loaded = load_api()?;
    let _ = API.set(loaded);
    API.get()
        .ok_or_else(|| "WinDivert API initialization failed".to_string())
}

#[cfg(windows)]
fn load_api() -> Result<Api, String> {
    // Always an absolute path: a bare "WinDivert.dll" would search
    // the working directory and PATH, which a non-admin user can
    // write to while this runs elevated (service / probe).
    let dll = match DRIVER_DIR.get() {
        Some(dir) => dir.join("WinDivert.dll"),
        None => std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("WinDivert.dll")))
            .ok_or_else(|| "cannot resolve the executable folder to load WinDivert.dll".to_string())?,
    };
    let path: Vec<u16> = dll
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let module = unsafe { LoadLibraryW(PCWSTR(path.as_ptr())) }
        .map_err(|e| format!("cannot load WinDivert.dll: {e}"))?;
    if module.is_invalid() {
        return Err("cannot load WinDivert.dll: not found".to_string());
    }
    let proc = |name: &str| -> Result<usize, String> {
        let cname = CString::new(name).unwrap();
        unsafe { GetProcAddress(module, PCSTR(cname.as_ptr() as *const u8)) }
            .map(|f| f as usize)
            .ok_or_else(|| format!("WinDivert.dll is missing its {name} export"))
    };
    Ok(Api {
        open: unsafe { std::mem::transmute::<usize, OpenFn>(proc("WinDivertOpen")?) },
        recv: unsafe { std::mem::transmute::<usize, RecvFn>(proc("WinDivertRecv")?) },
        send: unsafe { std::mem::transmute::<usize, SendFn>(proc("WinDivertSend")?) },
        close: unsafe { std::mem::transmute::<usize, CloseFn>(proc("WinDivertClose")?) },
        _module: module,
    })
}

/// `WinDivertOpen`. On failure the error carries the Win32
/// code and the usual causes.
#[cfg(windows)]
pub fn open(filter: &str, layer: u32, flags: u64) -> Result<isize, String> {
    let api = api()?;
    let c_filter =
        CString::new(filter).map_err(|_| "invalid filter string (contains NUL)".to_string())?;
    let handle = unsafe { (api.open)(c_filter.as_ptr() as *const u8, layer, 0, flags) };
    if handle == -1 || handle == 0 {
        let code = unsafe { GetLastError().0 };
        return Err(format!(
            "WinDivertOpen failed (error {code}); run as Administrator, with WinDivert.dll + WinDivert64.sys available"
        ));
    }
    Ok(handle)
}

#[cfg(not(windows))]
pub fn open(_filter: &str, _layer: u32, _flags: u64) -> Result<isize, String> {
    Err("WinDivert is only available on Windows".to_string())
}

/// `WinDivertRecv`. Returns false when the call fails (a
/// closed handle during shutdown is the expected case).
///
/// # Safety
/// `buf` must be writable for `len` bytes, `out_len` and
/// `addr` must be valid writable pointers, and `handle` must
/// be a live WinDivert handle (or one whose close races this
/// call during shutdown, which WinDivert tolerates by
/// failing the call).
#[cfg(windows)]
pub unsafe fn recv(
    handle: isize,
    buf: *mut c_void,
    len: u32,
    out_len: *mut u32,
    addr: *mut WinDivertAddress,
) -> bool {
    match api() {
        Ok(api) => (unsafe { (api.recv)(handle, buf, len, out_len, addr) }) != 0,
        Err(_) => false,
    }
}

#[cfg(not(windows))]
#[allow(clippy::missing_safety_doc)]
pub unsafe fn recv(
    _handle: isize,
    _buf: *mut c_void,
    _len: u32,
    _out_len: *mut u32,
    _addr: *mut WinDivertAddress,
) -> bool {
    false
}

/// `WinDivertSend`.
///
/// # Safety
/// `data` must be readable for `len` bytes, `out_len` must be
/// a valid writable pointer, `addr` a valid address struct,
/// and `handle` a live WinDivert handle.
#[cfg(windows)]
pub unsafe fn send(
    handle: isize,
    data: *const c_void,
    len: u32,
    out_len: *mut u32,
    addr: *const WinDivertAddress,
) -> bool {
    match api() {
        Ok(api) => (unsafe { (api.send)(handle, data, len, out_len, addr) }) != 0,
        Err(_) => false,
    }
}

#[cfg(not(windows))]
#[allow(clippy::missing_safety_doc)]
pub unsafe fn send(
    _handle: isize,
    _data: *const c_void,
    _len: u32,
    _out_len: *mut u32,
    _addr: *const WinDivertAddress,
) -> bool {
    false
}

/// `WinDivertClose`. The result is ignored: callers close
/// during shutdown, where a failure has no remedy.
pub fn close(handle: isize) {
    #[cfg(windows)]
    if let Ok(api) = api() {
        unsafe { (api.close)(handle) };
    }
    #[cfg(not(windows))]
    let _ = handle;
}
