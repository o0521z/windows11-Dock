//! High-DPI (256x256) application icon extraction via `IShellItemImageFactory`,
//! with full Windows 11 path resolution (`App Paths` registry, Start Menu `.lnk` shortcuts,
//! `SearchPathW`) and `HICON` fallback for running UWP / Store / App Execution Alias windows.

use dock_core::IconBitmap;

/// Looks up an executable in Windows `App Paths` registry (`HKCU` then `HKLM`),
/// resolving names like `msedge.exe` or `chrome.exe` that are not on `%PATH%`.
#[cfg(windows)]
fn resolve_from_app_paths_registry(exe_name: &str) -> Option<String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
        KEY_READ, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
    };

    let subkey = format!(
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{}",
        exe_name
    );
    let wide_subkey: Vec<u16> = OsStr::new(&subkey)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let mut hkey = HKEY::default();
        let open_res = unsafe {
            RegOpenKeyExW(
                root,
                PCWSTR(wide_subkey.as_ptr()),
                Some(0),
                KEY_READ,
                &mut hkey,
            )
        };
        if open_res.is_err() {
            continue;
        }

        let mut val_type = REG_VALUE_TYPE(0);
        let mut byte_len: u32 = 0;
        let query_len = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR::null(),
                None,
                Some(&mut val_type),
                None,
                Some(&mut byte_len),
            )
        };
        if query_len.is_ok()
            && byte_len >= 2
            && byte_len <= 4096
            && (val_type == REG_SZ || val_type == REG_EXPAND_SZ)
        {
            let mut raw = vec![0u8; byte_len as usize];
            let query_val = unsafe {
                RegQueryValueExW(
                    hkey,
                    PCWSTR::null(),
                    None,
                    Some(&mut val_type),
                    Some(raw.as_mut_ptr()),
                    Some(&mut byte_len),
                )
            };
            let _ = unsafe { RegCloseKey(hkey) };
            if query_val.is_ok() {
                let u16s: Vec<u16> = raw[..byte_len as usize]
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .take_while(|&w| w != 0)
                    .collect();
                let candidate = String::from_utf16_lossy(&u16s)
                    .trim()
                    .trim_matches('"')
                    .to_string();
                if !candidate.is_empty() && std::path::Path::new(&candidate).exists() {
                    return Some(candidate);
                }
            }
        } else {
            let _ = unsafe { RegCloseKey(hkey) };
        }
    }
    None
}

/// Resolves a relative executable name (`msedge.exe`, `wt.exe`, etc.) to an existing
/// file path suitable for `SHCreateItemFromParsingName`.
#[cfg(windows)]
fn resolve_executable_wide(executable_path: &str) -> Vec<u16> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::SearchPathW;

    let to_wide = |s: &str| -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };

    if executable_path.contains('\\') || executable_path.contains('/') {
        if Path::new(executable_path).exists() {
            return to_wide(executable_path);
        }
    }

    let base_name = executable_path
        .rsplit(|c| c == '\\' || c == '/')
        .next()
        .unwrap_or(executable_path);

    // 1. Registry App Paths (resolves msedge.exe, chrome.exe, etc.)
    if let Some(found) = resolve_from_app_paths_registry(base_name) {
        return to_wide(&found);
    }

    // 2. Common Windows 11 locations for Edge & Windows Terminal
    let lower = base_name.to_ascii_lowercase();
    if lower == "msedge.exe" {
        for cand in [
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        ] {
            if Path::new(cand).exists() {
                return to_wide(cand);
            }
        }
    } else if lower == "wt.exe" {
        // Prefer the real WindowsTerminal.exe inside Program Files\WindowsApps or Start Menu .lnk
        // because %LOCALAPPDATA%\Microsoft\WindowsApps\wt.exe is a 0-byte reparse alias with a stub icon.
        if let Ok(entries) = std::fs::read_dir(r"C:\Program Files\WindowsApps") {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if name.starts_with("microsoft.windowsterminal_") {
                    let exe = entry.path().join("WindowsTerminal.exe");
                    if exe.exists() {
                        return to_wide(&exe.to_string_lossy());
                    }
                }
            }
        }
        if let Ok(appdata) = std::env::var("APPDATA") {
            let lnk = Path::new(&appdata)
                .join(r"Microsoft\Windows\Start Menu\Programs\Windows Terminal.lnk");
            if lnk.exists() {
                return to_wide(&lnk.to_string_lossy());
            }
        }
    }

    // 3. Standard PATH search
    let raw_wide = to_wide(executable_path);
    let mut resolved = vec![0u16; 1024];
    let len = unsafe {
        SearchPathW(
            PCWSTR::null(),
            PCWSTR(raw_wide.as_ptr()),
            PCWSTR::null(),
            Some(&mut resolved),
            None,
        )
    };
    if len > 0 && (len as usize) < resolved.len() {
        resolved.truncate((len as usize) + 1);
        resolved
    } else {
        raw_wide
    }
}

/// Extract at the true native bitmap resolution before filtering.
#[cfg(windows)]
pub(crate) unsafe fn hicon_to_bitmap_native(
    hicon: windows::Win32::UI::WindowsAndMessaging::HICON,
) -> Option<IconBitmap> {
    use windows::Win32::Graphics::Gdi::{DeleteObject, GetObjectW, BITMAP, HGDIOBJ};
    use windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, ICONINFO};
    let mut info = ICONINFO::default();
    GetIconInfo(hicon, &mut info).ok()?;
    let mut native_dim = 0;
    {
        let color = !info.hbmColor.is_invalid();
        let src = if color { info.hbmColor } else { info.hbmMask };
        let mut bm = BITMAP::default();
        if !src.is_invalid()
            && GetObjectW(
                HGDIOBJ(src.0),
                std::mem::size_of::<BITMAP>() as i32,
                Some((&mut bm as *mut BITMAP).cast()),
            ) > 0
            && bm.bmWidth > 0
        {
            native_dim = if color {
                bm.bmWidth.max(bm.bmHeight.saturating_abs())
            } else {
                bm.bmWidth
            };
        }
        for h in [info.hbmColor, info.hbmMask] {
            if !h.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(h.0));
            }
        }
    }
    if native_dim <= 0 {
        return None;
    }
    hicon_to_bitmap(hicon, native_dim.clamp(16, 128))
}

/// Converts a Win32 `HICON` into a premultiplied `IconBitmap` of `size x size`.
#[cfg(windows)]
pub(crate) unsafe fn hicon_to_bitmap(
    hicon: windows::Win32::UI::WindowsAndMessaging::HICON,
    size: i32,
) -> Option<IconBitmap> {
    use std::ffi::c_void;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
    };
    use windows::Win32::UI::WindowsAndMessaging::{DrawIconEx, DI_NORMAL};

    let dim = size.clamp(16, 256);
    let byte_len = (dim as usize).checked_mul(dim as usize)?.checked_mul(4)?;

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: dim,
            biHeight: -dim,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let hdc = CreateCompatibleDC(None);
    if hdc.is_invalid() {
        return None;
    }

    let mut bits_ptr: *mut c_void = std::ptr::null_mut();
    let Ok(hbm) = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) else {
        let _ = DeleteDC(hdc);
        return None;
    };
    if bits_ptr.is_null() {
        let _ = DeleteObject(HGDIOBJ(hbm.0));
        let _ = DeleteDC(hdc);
        return None;
    }

    std::ptr::write_bytes(bits_ptr as *mut u8, 0, byte_len);
    let old = SelectObject(hdc, HGDIOBJ(hbm.0));
    let drawn =
        !old.is_invalid() && DrawIconEx(hdc, 0, 0, hicon, dim, dim, 0, None, DI_NORMAL).is_ok();
    if !old.is_invalid() {
        let _ = SelectObject(hdc, old);
    }

    let result = if drawn && windows::Win32::Graphics::Gdi::GdiFlush().as_bool() {
        let mut pixels = std::slice::from_raw_parts(bits_ptr as *const u8, byte_len).to_vec();
        // Legacy icons carry transparency in a separate AND mask.
        if pixels.chunks_exact(4).all(|px| px[3] == 0) {
            use windows::Win32::UI::WindowsAndMessaging::DI_MASK;
            let prev = SelectObject(hdc, HGDIOBJ(hbm.0));
            if !prev.is_invalid() {
                let ok = DrawIconEx(hdc, 0, 0, hicon, dim, dim, 0, None, DI_MASK).is_ok();
                let _ = SelectObject(hdc, prev);
                if ok && windows::Win32::Graphics::Gdi::GdiFlush().as_bool() {
                    let mask = std::slice::from_raw_parts(bits_ptr.cast::<u8>(), byte_len);
                    for (px, m) in pixels.chunks_exact_mut(4).zip(mask.chunks_exact(4)) {
                        if m[0] == 0 {
                            px[3] = 255;
                        } else {
                            px.fill(0);
                        }
                    }
                }
            }
        }
        // DrawIconEx blends an alpha icon onto transparent black, which already
        // produces premultiplied pixels. Avoid darkening antialiased edges twice.
        pixels
            .chunks_exact(4)
            .any(|px| px[3] != 0)
            .then_some(IconBitmap {
                width: dim as u32,
                height: dim as u32,
                premultiplied_bgra: pixels,
            })
    } else {
        None
    };

    let _ = DeleteDC(hdc);
    let _ = DeleteObject(HGDIOBJ(hbm.0));
    result
}

/// Extracts an icon directly from a running top-level window (`WM_GETICON` / `GCLP_HICON`).
/// Useful for UWP / Store / App Execution Alias apps whose stub `.exe` lacks an embedded icon.
pub fn extract_window_icon(raw_hwnd: u64, size: i32) -> Option<IconBitmap> {
    #[cfg(windows)]
    unsafe {
        use std::ffi::c_void;
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetClassLongPtrW, SendMessageTimeoutW, GCLP_HICON, HICON, ICON_BIG, ICON_SMALL2,
            SMTO_ABORTIFHUNG, WM_GETICON,
        };

        let hwnd = HWND(raw_hwnd as *mut c_void);
        let mut hicon_raw: usize = 0;

        for kind in [ICON_BIG as usize, ICON_SMALL2 as usize] {
            let mut res: usize = 0;
            if SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                WPARAM(kind),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                120,
                Some(&mut res),
            )
            .0 != 0
                && res != 0
            {
                hicon_raw = res;
                break;
            }
        }

        if hicon_raw == 0 {
            hicon_raw = GetClassLongPtrW(hwnd, GCLP_HICON);
        }
        if hicon_raw == 0 {
            return None;
        }

        hicon_to_bitmap(HICON(hicon_raw as *mut c_void), size)
    }

    #[cfg(not(windows))]
    {
        let _ = (raw_hwnd, size);
        None
    }
}

/// Extracts a high-resolution icon bitmap (up to `size x size`) for a Windows executable or `.lnk`.
///
/// Falls back cleanly to `None` on non-Windows platforms or unresolved paths.
pub fn extract_app_icon(executable_path: &str, size: i32) -> Option<IconBitmap> {
    #[cfg(windows)]
    unsafe {
        use std::ffi::c_void;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::SIZE;
        use windows::Win32::Graphics::Gdi::{
            CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
        };
        use windows::Win32::UI::Shell::{
            IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK,
            SIIGBF_ICONONLY,
        };

        let wide = resolve_executable_wide(executable_path);
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;

        let hbitmap = factory
            .GetImage(
                SIZE {
                    cx: size.max(32),
                    cy: size.max(32),
                },
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
            )
            .ok()?;

        let mut bmp = BITMAP::default();
        let got = GetObjectW(
            HGDIOBJ(hbitmap.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bmp as *mut BITMAP as *mut c_void),
        );
        if got == 0 || !(1..=4096).contains(&bmp.bmWidth) || !(1..=4096).contains(&bmp.bmHeight) {
            let _ = DeleteObject(HGDIOBJ(hbitmap.0));
            return None;
        }

        let w = bmp.bmWidth as u32;
        let h = bmp.bmHeight as u32;
        let Some(byte_len) = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
        else {
            let _ = DeleteObject(HGDIOBJ(hbitmap.0));
            return None;
        };

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: bmp.bmWidth,
                biHeight: -bmp.bmHeight,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut pixels = vec![0u8; byte_len];
        let hdc = CreateCompatibleDC(None);
        if hdc.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(hbitmap.0));
            return None;
        }
        let lines = GetDIBits(
            hdc,
            hbitmap,
            0,
            h,
            Some(pixels.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(hdc);
        let _ = DeleteObject(HGDIOBJ(hbitmap.0));

        if lines != h as i32 {
            return None;
        }

        IconBitmap::from_straight_bgra(w, h, pixels)
    }

    #[cfg(not(windows))]
    {
        let _ = (executable_path, size);
        None
    }
}
