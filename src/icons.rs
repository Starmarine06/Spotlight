//! Shell icons as raw pixels. Extracted on a worker thread and cached by file type where possible.

use windows::core::PCWSTR;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY};

use crate::index::wide;

pub const SIZE_PX: i32 = 48;

/// Premultiplied BGRA, top-down.
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Files of one type share an icon; programs, shortcuts and folders have their own.
pub fn cache_key(source: &str) -> String {
    if source.starts_with("shell:") {
        return source.to_string();
    }
    let leaf = source.rsplit('\\').next().unwrap_or(source);
    match leaf.rfind('.') {
        Some(i) if i > 0 => {
            let ext = leaf[i..].to_lowercase();
            if matches!(ext.as_str(), ".exe" | ".lnk" | ".ico" | ".url" | ".msc" | ".appref-ms") || std::path::Path::new(source).is_dir() {
                source.to_string()
            } else {
                format!("ext:{ext}")
            }
        }
        _ => source.to_string(),
    }
}

/// Must run on a COM initialised thread.
pub fn extract(source: &str) -> Option<Pixels> {
    unsafe {
        let name = wide(source);
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None).ok()?;
        let bitmap = factory.GetImage(SIZE { cx: SIZE_PX, cy: SIZE_PX }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK).ok()?;
        let pixels = read(bitmap);
        let _ = DeleteObject(bitmap);
        pixels
    }
}

unsafe fn read(bitmap: HBITMAP) -> Option<Pixels> {
    let mut info = BITMAP::default();
    if GetObjectW(bitmap, std::mem::size_of::<BITMAP>() as i32, Some(&mut info as *mut _ as *mut _)) == 0 {
        return None;
    }
    let (w, h) = (info.bmWidth, info.bmHeight.abs());
    if w <= 0 || h <= 0 || w > 512 || h > 512 {
        return None;
    }
    let mut header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut data = vec![0u8; (w * h * 4) as usize];
    let dc = GetDC(None);
    let copied = GetDIBits(dc, bitmap, 0, h as u32, Some(data.as_mut_ptr() as *mut _), &mut header, DIB_RGB_COLORS);
    ReleaseDC(None, dc);
    if copied == 0 {
        return None;
    }
    // Some old icons carry no alpha at all.
    if data.chunks_exact(4).all(|p| p[3] == 0) {
        data.chunks_exact_mut(4).for_each(|p| p[3] = 255);
    }
    for p in data.chunks_exact_mut(4) {
        let a = p[3];
        p[0] = p[0].min(a);
        p[1] = p[1].min(a);
        p[2] = p[2].min(a);
    }
    Some(Pixels { width: w as u32, height: h as u32, data })
}
