//! High-DPI (256x256) application icon extraction via `IShellItemImageFactory`,
//! with automatic `SearchPathW` resolution for relative executable names (`wt.exe`, `msedge.exe`).

use dock_core::IconBitmap;

/// Resolves a relative executable name via Windows `SearchPathW` if needed.
#[cfg(windows)]
fn resolve_executable_wide(executable_path: &str) -> Vec<u16> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::SearchPathW;

    let raw_wide: Vec<u16> = OsStr::new(executable_path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    if executable_path.contains('\\') || executable_path.contains('/') {
        return raw_wide;
    }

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
        if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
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

        if lines == 0 {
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

