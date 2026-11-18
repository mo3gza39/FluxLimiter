//! Real program icons for the GUI tables, extracted from each
//! executable the way Explorer shows them (SHGetFileInfo) and
//! converted to straight RGBA pixels for egui textures.
//! Windows-only; other platforms simply get no icon.

/// Load the icon Windows Explorer would show for `exe_path`,
/// as `(rgba_bytes, width, height)`. Returns `None` when the
/// file has no icon or anything along the way fails — callers
/// fall back to an empty slot so rows stay aligned.
#[cfg(windows)]
pub fn load_icon_rgba(exe_path: &str) -> Option<(Vec<u8>, u32, u32)> {
    if !exe_path.is_empty() {
        if let Some(icon) = load_icon_inner(exe_path, false) {
            return Some(icon);
        }
    }
    // No path (a protected system process) or no icon of its
    // own: use the standard executable icon Explorer shows for
    // unknown programs. An empty path must never reach
    // SHGetFileInfo directly — it answers with the FOLDER icon,
    // which is how system rows ended up looking like folders.
    load_icon_inner("app.exe", true)
}

#[cfg(windows)]
fn load_icon_inner(exe_path: &str, use_attributes: bool) -> Option<(Vec<u8>, u32, u32)> {
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::{
        DeleteObject, GetDIBits, GetDC, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
    use windows::Win32::UI::Shell::{
        SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES,
    };
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};

    unsafe {
        let wpath: Vec<u16> = exe_path.encode_utf16().chain(std::iter::once(0)).collect();
        let mut info = SHFILEINFOW::default();
        let (attrs, flags) = if use_attributes {
            (FILE_ATTRIBUTE_NORMAL, SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES)
        } else {
            (Default::default(), SHGFI_ICON | SHGFI_LARGEICON)
        };
        let res = SHGetFileInfoW(
            PCWSTR(wpath.as_ptr()),
            attrs,
            Some(&mut info as *mut SHFILEINFOW),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        );
        if res == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let result = (|| {
            let mut ii = ICONINFO::default();
            GetIconInfo(info.hIcon, &mut ii).ok()?;
            let mut out = None;
            if !ii.hbmColor.is_invalid() {
                let mut bm = BITMAP::default();
                let got = GetObjectW(
                    ii.hbmColor,
                    std::mem::size_of::<BITMAP>() as i32,
                    Some(&mut bm as *mut BITMAP as *mut std::ffi::c_void),
                );
                if got != 0 && bm.bmWidth > 0 && bm.bmHeight > 0 {
                    let (w, h) = (bm.bmWidth as u32, bm.bmHeight as u32);
                    let dc = GetDC(None);
                    let read_bitmap = |hbm: windows::Win32::Graphics::Gdi::HBITMAP| -> Option<Vec<u8>> {
                        let mut bmi = BITMAPINFO {
                            bmiHeader: BITMAPINFOHEADER {
                                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                                biWidth: w as i32,
                                biHeight: -(h as i32),
                                biPlanes: 1,
                                biBitCount: 32,
                                biCompression: BI_RGB.0,
                                ..Default::default()
                            },
                            ..Default::default()
                        };
                        let mut buf = vec![0u8; (w * h * 4) as usize];
                        let lines = GetDIBits(
                            dc,
                            hbm,
                            0,
                            h,
                            Some(buf.as_mut_ptr() as *mut std::ffi::c_void),
                            &mut bmi,
                            DIB_RGB_COLORS,
                        );
                        if lines == 0 { None } else { Some(buf) }
                    };
                    if let Some(mut bgra) = read_bitmap(ii.hbmColor) {
                        // Icons from before the alpha era carry a
                        // zero alpha channel plus a separate AND
                        // mask: rebuild alpha from the mask (black
                        // = opaque, white = transparent). Without
                        // a mask, treat the icon as fully opaque.
                        if bgra.iter().skip(3).step_by(4).all(|&a| a == 0) {
                            let mask = if ii.hbmMask.is_invalid() {
                                None
                            } else {
                                read_bitmap(ii.hbmMask)
                            };
                            match mask {
                                Some(mask) => {
                                    for (px, m) in bgra.chunks_exact_mut(4).zip(mask.chunks_exact(4)) {
                                        px[3] = if m[0] > 127 { 0 } else { 255 };
                                    }
                                }
                                None => {
                                    for px in bgra.chunks_exact_mut(4) {
                                        px[3] = 255;
                                    }
                                }
                            }
                        }
                        // BGRA -> RGBA.
                        for px in bgra.chunks_exact_mut(4) {
                            px.swap(0, 2);
                        }
                        out = Some((bgra, w, h));
                    }
                    let _ = ReleaseDC(None, dc);
                }
            }
            if !ii.hbmColor.is_invalid() {
                let _ = DeleteObject(ii.hbmColor);
            }
            if !ii.hbmMask.is_invalid() {
                let _ = DeleteObject(ii.hbmMask);
            }
            out
        })();
        let _ = DestroyIcon(info.hIcon);
        result
    }
}

#[cfg(not(windows))]
pub fn load_icon_rgba(_exe_path: &str) -> Option<(Vec<u8>, u32, u32)> {
    None
}

/// The executable's file version from its version resource —
/// the same number Explorer's Properties sheet shows. Reads
/// the language-neutral VS_FIXEDFILEINFO and trims trailing
/// ".0" parts for display ("1.73.97" rather than
/// "1.73.97.0"); `None` when the file carries no version
/// resource or anything along the way fails.
#[cfg(windows)]
pub fn file_version(exe_path: &str) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO,
    };
    if exe_path.is_empty() {
        return None;
    }
    unsafe {
        let wpath: Vec<u16> = exe_path.encode_utf16().chain(std::iter::once(0)).collect();
        let mut handle = 0u32;
        let size = GetFileVersionInfoSizeW(PCWSTR(wpath.as_ptr()), Some(&mut handle));
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        if GetFileVersionInfoW(
            PCWSTR(wpath.as_ptr()),
            0,
            size,
            buf.as_mut_ptr() as *mut std::ffi::c_void,
        )
        .is_err()
        {
            return None;
        }
        let sub: Vec<u16> = "\\".encode_utf16().chain(std::iter::once(0)).collect();
        let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        if !VerQueryValueW(
            buf.as_ptr() as *const std::ffi::c_void,
            PCWSTR(sub.as_ptr()),
            &mut ptr,
            &mut len,
        )
        .as_bool()
            || ptr.is_null()
            || (len as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let ffi = &*(ptr as *const VS_FIXEDFILEINFO);
        if ffi.dwSignature != 0xFEEF_04BD {
            return None;
        }
        let parts = [
            (ffi.dwFileVersionMS >> 16) & 0xFFFF,
            ffi.dwFileVersionMS & 0xFFFF,
            (ffi.dwFileVersionLS >> 16) & 0xFFFF,
            ffi.dwFileVersionLS & 0xFFFF,
        ];
        let mut n = 4;
        while n > 2 && parts[n - 1] == 0 {
            n -= 1;
        }
        if parts[..n].iter().all(|&p| p == 0) {
            return None;
        }
        Some(
            parts[..n]
                .iter()
                .map(|p| p.to_string())
                .collect::<Vec<_>>()
                .join("."),
        )
    }
}

#[cfg(not(windows))]
pub fn file_version(_exe_path: &str) -> Option<String> {
    None
}
