use gpui::RenderImage;
use image::{Frame, RgbaImage};
use std::{path::Path, sync::Arc};
use windows::{
    Win32::{
        Foundation::SIZE,
        Graphics::Gdi::*,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
        UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY},
    },
    core::HSTRING,
};

pub fn thumbnail(path: &Path) -> Option<Arc<RenderImage>> {
    unsafe {
        // A GPUI worker may already belong to a COM apartment.
        let initialized = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = bitmap(path);
        if initialized {
            CoUninitialize();
        }
        result.map(Arc::new)
    }
}

unsafe fn bitmap(path: &Path) -> Option<RenderImage> {
    unsafe {
        let item: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).ok()?;
        let handle = item
            .GetImage(SIZE { cx: 512, cy: 320 }, SIIGBF_THUMBNAILONLY)
            .ok()?;
        let result = read_pixels(handle);
        let _ = DeleteObject(handle.into());
        result
    }
}

unsafe fn read_pixels(handle: HBITMAP) -> Option<RenderImage> {
    let mut bm = BITMAP::default();
    unsafe {
        if GetObjectW(
            handle.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut bm).cast()),
        ) == 0
        {
            return None;
        }
        let (w, h) = (bm.bmWidth, bm.bmHeight);
        if !(1..=4096).contains(&w) || !(1..=4096).contains(&h) {
            return None;
        }
        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        if dc.is_invalid() {
            return None;
        }
        let lines = GetDIBits(
            dc,
            handle,
            0,
            h as u32,
            Some(pixels.as_mut_ptr().cast()),
            &raw mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        if lines != h {
            return None;
        }
        // GPUI consumes BGRA directly. GDI leaves the high byte undefined.
        for a in pixels.iter_mut().skip(3).step_by(4) {
            *a = 255;
        }
        let image = RgbaImage::from_raw(w as u32, h as u32, pixels)?;
        Some(RenderImage::new([Frame::new(image)]))
    }
}
