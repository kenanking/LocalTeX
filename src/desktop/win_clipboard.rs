//! Native image clipboard support. GPUI writes only PNG and reads at most one format.

use std::mem::size_of;
use std::time::Duration;

use anyhow::{Context, Result};
use image::RgbaImage;
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, GetDC,
    GetDIBits, HBITMAP, ReleaseDC,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::core::{Owned, w};

use crate::identity::APP_SLUG;

const CF_BITMAP: u32 = 2;
const CF_DIB: u32 = 8;
const CF_DIBV5: u32 = 17;

pub(crate) fn write_image(png: &[u8], pixels: Option<&RgbaImage>) -> Result<()> {
    let formats = image_formats(png, pixels)?;
    let owner = super::win::main_window().context("missing clipboard owner")?;
    with_clipboard(Some(owner), || unsafe {
        EmptyClipboard()?;
        for (format, data) in formats {
            SetClipboardData(format, Some(HANDLE(data.0)))?;
            // Windows owns each allocation only after SetClipboardData succeeds.
            std::mem::forget(data);
        }
        Ok(())
    })
}

fn image_formats(png: &[u8], pixels: Option<&RgbaImage>) -> Result<[(u32, Owned<HGLOBAL>); 2]> {
    let png_format = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    anyhow::ensure!(png_format != 0, "could not register PNG clipboard format");
    let decoded;
    let image = match pixels {
        Some(image) => image,
        None => {
            decoded =
                image::load_from_memory_with_format(png, image::ImageFormat::Png)?.into_rgba8();
            &decoded
        }
    };
    Ok([
        (png_format, global_bytes(png)?),
        (CF_DIB, global_bytes(&encode_dib(image))?),
    ])
}

fn global_bytes(bytes: &[u8]) -> Result<Owned<HGLOBAL>> {
    unsafe {
        let data = Owned::new(GlobalAlloc(GMEM_MOVEABLE, bytes.len())?);
        let ptr = GlobalLock(*data);
        anyhow::ensure!(!ptr.is_null(), "GlobalLock failed");
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast(), bytes.len());
        let _ = GlobalUnlock(*data);
        Ok(data)
    }
}

fn encode_dib(image: &RgbaImage) -> Vec<u8> {
    let mut dib = dib32(
        image.width() as i32,
        image.height() as i32,
        image.as_raw().len(),
    );
    let (pixels, _) = dib[40..].as_chunks_mut::<4>();
    for (dest, pixel) in pixels.iter_mut().zip(image.pixels()) {
        let [r, g, b, a] = pixel.0;
        *dest = [b, g, r, a];
    }
    dib
}

pub fn read() -> Option<RgbaImage> {
    with_clipboard(None, || {
        for name in [w!("PNG"), w!("image/png"), w!("JFIF"), w!("GIF")] {
            let format = unsafe { RegisterClipboardFormatW(name) };
            if format == 0 {
                continue;
            }
            if let Some(bytes) = clipboard_bytes(format)
                && (is_png(&bytes) || is_jpeg(&bytes) || is_gif(&bytes))
                && let Ok(image) = super::decode_clipboard_image(bytes)
            {
                return Ok(Some(image));
            }
        }
        for format in [CF_DIB, CF_DIBV5] {
            if let Some(bytes) = clipboard_bytes(format)
                && let Ok(image) = super::decode_clipboard_image(bytes)
            {
                return Ok(Some(image));
            }
        }
        Ok(dib_from_cf_bitmap().and_then(|bytes| super::decode_clipboard_image(bytes).ok()))
    })
    .unwrap_or_else(|err| {
        eprintln!("{APP_SLUG}: read clipboard: {err}");
        None
    })
}

fn clipboard_bytes(format: u32) -> Option<Vec<u8>> {
    if unsafe { IsClipboardFormatAvailable(format) }.is_err() {
        return None;
    }
    let handle = unsafe { GetClipboardData(format) }.ok()?;
    copy_hglobal(handle)
}

fn copy_hglobal(handle: HANDLE) -> Option<Vec<u8>> {
    let global = HGLOBAL(handle.0);
    let size = unsafe { GlobalSize(global) };
    if size == 0 {
        return None;
    }
    let ptr = unsafe { GlobalLock(global) };
    if ptr.is_null() {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), size) }.to_vec();
    let _ = unsafe { GlobalUnlock(global) };
    Some(bytes)
}

/// CF_BITMAP is an HBITMAP, not an HGLOBAL. Must convert before CloseClipboard.
fn dib_from_cf_bitmap() -> Option<Vec<u8>> {
    if unsafe { IsClipboardFormatAvailable(CF_BITMAP) }.is_err() {
        return None;
    }
    let handle = unsafe { GetClipboardData(CF_BITMAP) }.ok()?;
    let hbmp = HBITMAP(handle.0);
    if hbmp.is_invalid() {
        return None;
    }
    unsafe { hbitmap_to_dib32(hbmp) }
}

unsafe fn hbitmap_to_dib32(hbmp: HBITMAP) -> Option<Vec<u8>> {
    let screen = unsafe { GetDC(None) };
    if screen.is_invalid() {
        return None;
    }
    let hdc = unsafe { CreateCompatibleDC(Some(screen)) };
    if hdc.is_invalid() {
        unsafe { ReleaseDC(None, screen) };
        return None;
    }
    let mut info = BITMAPINFO::default();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    let header_ok = unsafe { GetDIBits(hdc, hbmp, 0, 0, None, &mut info, DIB_RGB_COLORS) } != 0;
    if !header_ok || info.bmiHeader.biWidth <= 0 || info.bmiHeader.biHeight == 0 {
        let _ = unsafe { DeleteDC(hdc) };
        unsafe { ReleaseDC(None, screen) };
        return None;
    }
    let width = info.bmiHeader.biWidth;
    let Some((height, bits_len)) = dib32_layout(width, info.bmiHeader.biHeight) else {
        let _ = unsafe { DeleteDC(hdc) };
        unsafe { ReleaseDC(None, screen) };
        return None;
    };
    info.bmiHeader.biHeight = -(height as i32);
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB.0;
    info.bmiHeader.biSizeImage = 0;
    let mut dib = dib32(width, height as i32, bits_len);
    let rows = unsafe {
        GetDIBits(
            hdc,
            hbmp,
            0,
            height,
            Some(dib[40..].as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        )
    };
    let _ = unsafe { DeleteDC(hdc) };
    unsafe { ReleaseDC(None, screen) };
    (rows == height as i32).then_some(dib)
}

fn dib32(width: i32, height: i32, bits_len: usize) -> Vec<u8> {
    let mut out = vec![0u8; 40 + bits_len];
    out[0..4].copy_from_slice(&40u32.to_le_bytes());
    out[4..8].copy_from_slice(&width.to_le_bytes());
    out[8..12].copy_from_slice(&(-height).to_le_bytes());
    out[12..14].copy_from_slice(&1u16.to_le_bytes());
    out[14..16].copy_from_slice(&32u16.to_le_bytes());
    out
}

fn dib32_layout(width: i32, height: i32) -> Option<(u32, usize)> {
    let width = usize::try_from(width).ok()?;
    let height = height.checked_abs()? as u32;
    if width == 0 || height == 0 {
        return None;
    }
    let len = width.checked_mul(height as usize)?.checked_mul(4)?;
    Some((height, len))
}

fn with_clipboard<T>(owner: Option<HWND>, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let mut retries = 4;
    while let Err(err) = unsafe { OpenClipboard(owner) } {
        if retries == 0 {
            return Err(err.into());
        }
        retries -= 1;
        std::thread::sleep(Duration::from_millis(10));
    }
    let result = f();
    unsafe { CloseClipboard()? };
    result
}

fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x89, b'P', b'N', b'G'])
}

fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF
}

fn is_gif(bytes: &[u8]) -> bool {
    bytes.starts_with(b"GIF8")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic_bytes() {
        assert!(is_png(&[0x89, b'P', b'N', b'G', 0x0D]));
        assert!(is_jpeg(&[0xFF, 0xD8, 0xFF, 0xE0]));
        assert!(is_gif(b"GIF89a"));
        assert!(!is_png(&[0, 1, 2, 3, 4]));
    }

    #[test]
    fn clipboard_offers_original_png_and_matching_dib_with_or_without_cached_pixels() {
        let image = RgbaImage::from_raw(1, 2, vec![255, 0, 0, 255, 0, 128, 255, 255]).unwrap();
        let png = crate::imgutil::encode_png_fast(&image).unwrap();
        for pixels in [Some(&image), None] {
            let [(format, original), (bitmap, dib)] = image_formats(&png, pixels).unwrap();
            assert_eq!(format, unsafe { RegisterClipboardFormatW(w!("PNG")) });
            assert_eq!(bitmap, CF_DIB);
            assert!(copy_hglobal(HANDLE(original.0)).unwrap().starts_with(&png));
            let bytes = copy_hglobal(HANDLE(dib.0)).unwrap();
            assert_eq!(crate::imgutil::decode_dib(&bytes).unwrap(), image);
        }
    }

    #[test]
    fn dib32_layout_rejects_invalid_dimensions() {
        assert_eq!(dib32_layout(1920, -1080), Some((1080, 1920 * 1080 * 4)));
        assert_eq!(dib32_layout(1920, 1080), Some((1080, 1920 * 1080 * 4)));
        assert_eq!(dib32_layout(0, 1080), None);
        assert_eq!(dib32_layout(-1, 1080), None);
        assert_eq!(dib32_layout(1920, 0), None);
        assert_eq!(dib32_layout(1920, i32::MIN), None);
    }
}
