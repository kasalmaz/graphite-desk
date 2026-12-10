use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;
use std::sync::Mutex;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{SIZE, S_FALSE, S_OK};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
    SIIGBF_RESIZETOFIT,
};

pub struct IconCache {
    cache: Mutex<HashMap<String, Vec<u8>>>,
}

impl IconCache {
    pub fn new() -> Self {
        Self {
            cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn get_icon_png(&self, path: &str) -> Option<Vec<u8>> {
        let key = path.trim().to_lowercase();
        if key.is_empty() {
            return None;
        }

        if let Ok(guard) = self.cache.lock() {
            if let Some(bytes) = guard.get(&key) {
                return Some(bytes.clone());
            }
        }

        let png = extract_icon_png_win32(path)?;
        if let Ok(mut guard) = self.cache.lock() {
            if guard.len() > 512 {
                guard.clear();
            }
            guard.insert(key, png.clone());
        }
        Some(png)
    }
}

fn is_image_ext(path: &str) -> bool {
    let Some(ext) = Path::new(path).extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "ico"
    )
}

fn extract_icon_png_win32(path: &str) -> Option<Vec<u8>> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return None;
    }

    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let did_init = hr == S_OK || hr == S_FALSE;

        let wide: Vec<u16> = trimmed.encode_utf16().chain(std::iter::once(0)).collect();
        let factory_res: windows::core::Result<IShellItemImageFactory> =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None);

        let png = if let Ok(factory) = factory_res {
            let size = SIZE { cx: 64, cy: 64 };
            let primary_flags = if is_image_ext(trimmed) {
                SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK
            } else {
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK
            };

            let hbmp = factory
                .GetImage(size, primary_flags)
                .or_else(|_| factory.GetImage(size, SIIGBF_ICONONLY))
                .ok();

            hbmp.and_then(|bmp| {
                let res = hbitmap_to_png(bmp);
                let _ = DeleteObject(HGDIOBJ(bmp.0));
                res
            })
        } else {
            None
        };

        if did_init {
            CoUninitialize();
        }

        png
    }
}

unsafe fn hbitmap_to_png(hbmp: HBITMAP) -> Option<Vec<u8>> {
    let mut bmp_info = BITMAP::default();
    if GetObjectW(
        HGDIOBJ(hbmp.0),
        size_of::<BITMAP>() as i32,
        Some(&mut bmp_info as *mut _ as *mut c_void),
    ) == 0
    {
        return None;
    }

    let width = bmp_info.bmWidth.max(1) as u32;
    let height = bmp_info.bmHeight.unsigned_abs().max(1);
    if width > 512 || height > 512 {
        return None;
    }

    let hdc = CreateCompatibleDC(None);
    if hdc.0.is_null() {
        return None;
    }

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bgra = vec![0u8; (width * height * 4) as usize];
    let lines = GetDIBits(
        hdc,
        hbmp,
        0,
        height,
        Some(bgra.as_mut_ptr() as *mut c_void),
        &mut bmi,
        DIB_RGB_COLORS,
    );
    let _ = DeleteDC(hdc);

    if lines == 0 {
        return None;
    }

    let any_alpha = bgra.chunks_exact(4).any(|px| px[3] != 0);
    let mut rgba = Vec::with_capacity(bgra.len());
    for px in bgra.chunks_exact(4) {
        rgba.push(px[2]);
        rgba.push(px[1]);
        rgba.push(px[0]);
        rgba.push(if any_alpha { px[3] } else { 255 });
    }

    Some(encode_rgba_png(width, height, &rgba))
}

pub(crate) fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let row_bytes = (width as usize) * 4;
    let mut raw = Vec::with_capacity((row_bytes + 1) * (height as usize));
    for y in 0..(height as usize) {
        raw.push(0); // PNG filter type 0 (None)
        let start = y * row_bytes;
        raw.extend_from_slice(&rgba[start..start + row_bytes]);
    }

    // Zlib uncompressed deflate stream (stored blocks <= 65535 bytes)
    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.push(0x78);
    zlib.push(0x01);

    let mut offset = 0usize;
    while offset < raw.len() {
        let remain = raw.len() - offset;
        let chunk_len = remain.min(65535);
        let is_final = if offset + chunk_len >= raw.len() { 1u8 } else { 0u8 };
        zlib.push(is_final);
        let len_u16 = chunk_len as u16;
        let nlen_u16 = !len_u16;
        zlib.extend_from_slice(&len_u16.to_le_bytes());
        zlib.extend_from_slice(&nlen_u16.to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + chunk_len]);
        offset += chunk_len;
    }

    let adler = adler32(&raw);
    zlib.extend_from_slice(&adler.to_be_bytes());

    let mut out = Vec::with_capacity(zlib.len() + 64);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // RGBA
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(0);
    write_png_chunk(&mut out, b"IHDR", &ihdr);
    write_png_chunk(&mut out, b"IDAT", &zlib);
    write_png_chunk(&mut out, b"IEND", &[]);
    out
}

fn write_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_buf = Vec::with_capacity(4 + data.len());
    crc_buf.extend_from_slice(kind);
    crc_buf.extend_from_slice(data);
    let crc = crc32(&crc_buf);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65521;
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + byte as u32) % MOD_ADLER;
        b = (b + a) % MOD_ADLER;
    }
    (b << 16) | a
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_explorer_icon_to_valid_png() {
        let cache = IconCache::new();
        let png = cache.get_icon_png(r"C:\Windows\explorer.exe");
        assert!(png.is_some());
        let bytes = png.unwrap();
        assert!(bytes.len() > 64);
        assert_eq!(&bytes[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    }
}
